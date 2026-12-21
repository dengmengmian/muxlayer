//! Raw macOS utun control socket and packet framing.
//!
//! The kernel control socket is created with `PF_SYSTEM`/`SYSPROTO_CONTROL`,
//! connected with `sc_unit = 0` so the kernel allocates a fresh `utunN` unit,
//! and its real name is read with `UTUN_OPT_IFNAME`. We never open an existing
//! unit by number, so an unrelated VPN's utun cannot be adopted.
//!
//! Each datagram carries a 4-byte address-family header in network byte order
//! (`AF_INET` or `AF_INET6`), followed by exactly one IP packet. The XNU
//! `if_utun.c` ABI converts `ntohl`/`htonl` at this boundary.

use async_trait::async_trait;
use libc::c_void;
use meshvia_platform::{PlatformResult, TunDevice};
use meshvia_types::{ErrorCode, IpFamily, MeshError};
use std::ffi::{CStr, CString};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::unix::AsyncFd;

pub const UTUN_HEADER_LEN: usize = 4;
const UTUN_CONTROL_NAME: &[u8] = b"com.apple.net.utun_control";
const MAX_IP_PACKET: usize = 65_535;

pub fn encode_header(family: IpFamily) -> [u8; UTUN_HEADER_LEN] {
    let family = match family {
        IpFamily::V4 => libc::AF_INET,
        IpFamily::V6 => libc::AF_INET6,
    };
    (family as u32).to_be_bytes()
}

pub fn decode_header(header: [u8; UTUN_HEADER_LEN]) -> Result<IpFamily, MeshError> {
    let family = u32::from_be_bytes(header) as i32;
    match family {
        libc::AF_INET => Ok(IpFamily::V4),
        libc::AF_INET6 => Ok(IpFamily::V6),
        other => Err(MeshError::with_context(
            ErrorCode::InvalidIpVersion,
            format!("utun packet has unsupported address family {other}"),
        )),
    }
}

fn validate_ifname(name: &str) -> Result<(), MeshError> {
    let Some(number) = name.strip_prefix("utun") else {
        return Err(MeshError::with_context(
            ErrorCode::TunOpenFailed,
            format!("kernel returned unexpected utun name {name:?}"),
        ));
    };
    if number.is_empty()
        || number.len() > 4
        || !number.chars().all(|character| character.is_ascii_digit())
        || name.len() >= libc::IFNAMSIZ
    {
        return Err(MeshError::with_context(
            ErrorCode::TunOpenFailed,
            format!("kernel returned invalid utun name {name:?}"),
        ));
    }
    Ok(())
}

pub struct OpenedUtun {
    pub fd: OwnedFd,
    pub ifname: String,
}

/// Creates a fresh utun unit. `sc_unit = 0` is the kernel's "allocate one"
/// request; the actual unit is returned by `UTUN_OPT_IFNAME`.
pub fn open_utun() -> Result<OpenedUtun, MeshError> {
    let name = CString::new(UTUN_CONTROL_NAME).expect("static control name");
    unsafe {
        let fd = libc::socket(libc::PF_SYSTEM, libc::SOCK_DGRAM, libc::SYSPROTO_CONTROL);
        if fd < 0 {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("socket(PF_SYSTEM) failed: {}", io::Error::last_os_error()),
            ));
        }
        // Own the descriptor immediately so every later error closes it.
        let owned = OwnedFd::from_raw_fd(fd);

        let mut info: libc::ctl_info = std::mem::zeroed();
        if name.as_bytes_with_nul().len() > info.ctl_name.len() {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                "utun control name does not fit ctl_info",
            ));
        }
        for (slot, byte) in info
            .ctl_name
            .iter_mut()
            .zip(name.as_bytes_with_nul().iter().copied())
        {
            *slot = byte as libc::c_char;
        }
        if libc::ioctl(fd, libc::CTLIOCGINFO, &mut info) < 0 {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("CTLIOCGINFO failed: {}", io::Error::last_os_error()),
            ));
        }

        let mut address: libc::sockaddr_ctl = std::mem::zeroed();
        address.sc_len = std::mem::size_of::<libc::sockaddr_ctl>() as u8;
        address.sc_family = libc::AF_SYSTEM as u8;
        address.ss_sysaddr = libc::AF_SYS_CONTROL as u16;
        address.sc_id = info.ctl_id;
        // Zero asks the kernel to allocate a new unit. Do not copy a unit from
        // another interface; that could attach to an unrelated VPN.
        address.sc_unit = 0;
        if libc::connect(
            fd,
            &address as *const libc::sockaddr_ctl as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_ctl>() as libc::socklen_t,
        ) < 0
        {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!(
                    "connect(utun control) failed: {}",
                    io::Error::last_os_error()
                ),
            ));
        }

        let mut ifname_buffer = [0i8; 64];
        let mut length = ifname_buffer.len() as libc::socklen_t;
        if libc::getsockopt(
            fd,
            libc::SYSPROTO_CONTROL,
            libc::UTUN_OPT_IFNAME,
            ifname_buffer.as_mut_ptr() as *mut c_void,
            &mut length,
        ) < 0
        {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("UTUN_OPT_IFNAME failed: {}", io::Error::last_os_error()),
            ));
        }
        let ifname = CStr::from_ptr(ifname_buffer.as_ptr())
            .to_string_lossy()
            .into_owned();
        validate_ifname(&ifname)?;
        Ok(OpenedUtun { fd: owned, ifname })
    }
}

pub fn interface_exists(name: &str) -> bool {
    let Ok(name) = CString::new(name) else {
        return false;
    };
    unsafe { libc::if_nametoindex(name.as_ptr()) > 0 }
}

/// Every address currently assigned to any interface. Used for conflict
/// preflight before MeshVia creates anything.
pub fn interface_addresses() -> Result<Vec<(String, IpAddr)>, MeshError> {
    let mut addresses = Vec::new();
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("getifaddrs failed: {}", io::Error::last_os_error()),
            ));
        }
        let mut cursor = list;
        while !cursor.is_null() {
            let entry = &*cursor;
            if !entry.ifa_addr.is_null() {
                let family = (*entry.ifa_addr).sa_family as i32;
                let name = CStr::from_ptr(entry.ifa_name)
                    .to_string_lossy()
                    .into_owned();
                if family == libc::AF_INET {
                    let address = &*(entry.ifa_addr as *const libc::sockaddr_in);
                    addresses.push((
                        name,
                        IpAddr::V4(Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr))),
                    ));
                } else if family == libc::AF_INET6 {
                    let address = &*(entry.ifa_addr as *const libc::sockaddr_in6);
                    addresses.push((name, IpAddr::V6(Ipv6Addr::from(address.sin6_addr.s6_addr))));
                }
            }
            cursor = entry.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    Ok(addresses)
}

pub struct UtunDevice {
    fd: Option<AsyncFd<OwnedFd>>,
    mtu: usize,
    ifname: String,
    state_path: PathBuf,
    interface_slot: Arc<Mutex<Option<String>>>,
    read_buffer: Vec<u8>,
    write_buffer: Vec<u8>,
    closed: bool,
    /// Only the original owner removes the interface slot and state file.
    /// Duplicates exist so one task can read while another writes without a
    /// blocking write stopping the read direction.
    cleanup: bool,
}

impl UtunDevice {
    pub fn new(
        fd: OwnedFd,
        ifname: String,
        mtu: usize,
        state_path: PathBuf,
        interface_slot: Arc<Mutex<Option<String>>>,
    ) -> PlatformResult<Self> {
        unsafe {
            let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
            if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) < 0
            {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!("fcntl(O_NONBLOCK) failed: {}", io::Error::last_os_error()),
                ));
            }
        }
        // SAFETY: the descriptor is owned by this object for the entire
        // lifetime of the AsyncFd and is never replaced.
        let async_fd = unsafe { AsyncFd::register(fd) }.map_err(|error| {
            MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("AsyncFd::register(utun) failed: {error}"),
            )
        })?;
        Ok(Self {
            fd: Some(async_fd),
            mtu,
            ifname,
            state_path,
            interface_slot,
            read_buffer: vec![0u8; MAX_IP_PACKET + UTUN_HEADER_LEN],
            write_buffer: Vec::with_capacity(MAX_IP_PACKET + UTUN_HEADER_LEN),
            closed: false,
            cleanup: true,
        })
    }

    /// Duplicates the utun descriptor for one independent direction.
    ///
    /// The helper runs its socket→utun and utun→socket directions in separate
    /// tasks. Sharing one `&mut UtunDevice` let a blocked write in one
    /// direction stop the read in the other, which produced a silent
    /// full-duplex stall under sustained load. A duplicated descriptor has its
    /// own readability/writability registration and buffers; only the original
    /// device owns interface cleanup.
    pub fn duplicate(&self) -> PlatformResult<Self> {
        let fd = self
            .fd
            .as_ref()
            .ok_or_else(|| MeshError::new(ErrorCode::PlatformClosed))?;
        let duplicated = unsafe { libc::dup(fd.as_raw_fd()) };
        if duplicated < 0 {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("dup(utun) failed: {}", io::Error::last_os_error()),
            ));
        }
        // SAFETY: `duplicated` is a fresh descriptor owned by the new device.
        let owned = unsafe { OwnedFd::from_raw_fd(duplicated) };
        let mut device = Self::new(
            owned,
            self.ifname.clone(),
            self.mtu,
            self.state_path.clone(),
            self.interface_slot.clone(),
        )?;
        device.cleanup = false;
        Ok(device)
    }

    pub fn ifname(&self) -> &str {
        &self.ifname
    }
}

fn read_once(fd: RawFd, buffer: &mut [u8]) -> io::Result<usize> {
    let count = unsafe { libc::read(fd, buffer.as_mut_ptr() as *mut c_void, buffer.len()) };
    if count < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(count as usize)
    }
}

fn write_once(fd: RawFd, buffer: &[u8]) -> io::Result<usize> {
    let count = unsafe { libc::write(fd, buffer.as_ptr() as *const c_void, buffer.len()) };
    if count < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(count as usize)
    }
}

#[async_trait]
impl TunDevice for UtunDevice {
    fn mtu(&self) -> usize {
        self.mtu
    }

    async fn duplicate(&mut self) -> PlatformResult<Box<dyn TunDevice>> {
        Ok(Box::new(UtunDevice::duplicate(self)?))
    }

    async fn read_packet(&mut self, buffer: &mut [u8]) -> PlatformResult<usize> {
        if self.closed {
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        }
        loop {
            let fd = self
                .fd
                .as_ref()
                .ok_or_else(|| MeshError::new(ErrorCode::PlatformClosed))?;
            let mut ready = fd.readable().await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("waiting for utun readability failed: {error}"),
                )
            })?;
            let read_buffer = &mut self.read_buffer;
            match ready.try_io(|inner| read_once(inner.as_raw_fd(), read_buffer)) {
                Ok(Ok(total)) => {
                    if total < UTUN_HEADER_LEN {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidLength,
                            "utun packet shorter than the 4-byte header",
                        ));
                    }
                    let mut header = [0u8; UTUN_HEADER_LEN];
                    header.copy_from_slice(&self.read_buffer[..UTUN_HEADER_LEN]);
                    let family = decode_header(header)?;
                    let packet = &self.read_buffer[UTUN_HEADER_LEN..total];
                    if packet.is_empty() {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidLength,
                            "utun packet has an empty IP payload",
                        ));
                    }
                    let expected_version = match family {
                        IpFamily::V4 => 4,
                        IpFamily::V6 => 6,
                    };
                    if packet[0] >> 4 != expected_version {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidIpVersion,
                            "utun header family does not match the IP packet version",
                        ));
                    }
                    if packet.len() > self.mtu {
                        return Err(MeshError::with_context(
                            ErrorCode::PacketTooLong,
                            format!("utun packet {} exceeds MTU {}", packet.len(), self.mtu),
                        ));
                    }
                    if buffer.len() < packet.len() {
                        return Err(MeshError::with_context(
                            ErrorCode::PacketTooLong,
                            "caller buffer is smaller than the utun packet",
                        ));
                    }
                    buffer[..packet.len()].copy_from_slice(packet);
                    return Ok(packet.len());
                }
                Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Ok(Err(error)) => {
                    return Err(MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("utun read failed: {error}"),
                    ));
                }
                Err(_would_block) => continue,
            }
        }
    }

    async fn write_packet(&mut self, packet: &[u8]) -> PlatformResult<()> {
        if self.closed {
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        }
        if packet.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidLength,
                "refusing to write an empty IP packet",
            ));
        }
        if packet.len() > self.mtu {
            return Err(MeshError::with_context(
                ErrorCode::PacketTooLong,
                format!("packet {} exceeds MTU {}", packet.len(), self.mtu),
            ));
        }
        let family = match packet[0] >> 4 {
            4 => IpFamily::V4,
            6 => IpFamily::V6,
            _ => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidIpVersion,
                    "refusing to write a non-IPv4/IPv6 packet",
                ));
            }
        };
        self.write_buffer.clear();
        self.write_buffer.extend_from_slice(&encode_header(family));
        self.write_buffer.extend_from_slice(packet);
        let total = self.write_buffer.len();
        loop {
            let fd = self
                .fd
                .as_ref()
                .ok_or_else(|| MeshError::new(ErrorCode::PlatformClosed))?;
            let mut ready = fd.writable().await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("waiting for utun writability failed: {error}"),
                )
            })?;
            let write_buffer = &self.write_buffer;
            match ready.try_io(|inner| write_once(inner.as_raw_fd(), write_buffer)) {
                Ok(Ok(count)) if count == total => return Ok(()),
                Ok(Ok(count)) => {
                    return Err(MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("short utun write: {count} of {total} bytes"),
                    ));
                }
                Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Ok(Err(error)) => {
                    return Err(MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("utun write failed: {error}"),
                    ));
                }
                Err(_would_block) => continue,
            }
        }
    }

    async fn close(&mut self) -> PlatformResult<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        // Closing the kernel-control socket destroys this utun unit and its
        // interface addresses/routes. Routes added explicitly are reverted by
        // the route lease before this method is called.
        self.fd.take();
        if self.cleanup {
            clear_interface_slot(&self.interface_slot, &self.ifname);
            let _ = std::fs::remove_file(&self.state_path);
        }
        Ok(())
    }
}

impl Drop for UtunDevice {
    fn drop(&mut self) {
        self.fd.take();
        if self.cleanup {
            clear_interface_slot(&self.interface_slot, &self.ifname);
            let _ = std::fs::remove_file(&self.state_path);
        }
    }
}

fn clear_interface_slot(slot: &Arc<Mutex<Option<String>>>, ifname: &str) {
    let mut current = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if current.as_deref() == Some(ifname) {
        *current = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trips_ipv4_and_ipv6() {
        assert_eq!(encode_header(IpFamily::V4), [0, 0, 0, 2]);
        assert_eq!(encode_header(IpFamily::V6), [0, 0, 0, 30]);
        assert_eq!(decode_header([0, 0, 0, 2]).unwrap(), IpFamily::V4);
        assert_eq!(decode_header([0, 0, 0, 30]).unwrap(), IpFamily::V6);
    }

    #[test]
    fn unknown_family_is_rejected() {
        let error = decode_header([0, 0, 0, 7]).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidIpVersion);
    }

    #[test]
    fn ifname_validation_accepts_only_utun_units() {
        assert!(validate_ifname("utun0").is_ok());
        assert!(validate_ifname("utun42").is_ok());
        assert!(validate_ifname("en0").is_err());
        assert!(validate_ifname("utun").is_err());
        assert!(validate_ifname("utun7x").is_err());
        assert!(validate_ifname("utun12345").is_err());
    }

    #[test]
    fn interface_addresses_can_be_enumerated() {
        let addresses = interface_addresses().expect("getifaddrs");
        assert!(addresses
            .iter()
            .any(|(name, address)| name == "lo0"
                && *address == "127.0.0.1".parse::<IpAddr>().unwrap()));
    }
}
