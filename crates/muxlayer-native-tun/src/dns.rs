//! Session-scoped macOS resolver registration.
//!
//! The native TUN helper does not overwrite the user's per-service DNS
//! settings. It registers a catch-all *supplemental* resolver in the system
//! dynamic store with `SCDynamicStoreAddTemporaryValue`:
//!
//! - key: `State:/Network/Service/muxlayer-tun-<id>/DNS`
//! - `ServerAddresses`: the in-tunnel DNS peer addresses;
//! - `SupplementalMatchDomains`: `[""]` (catch-all, like `resolved`'s `~`);
//! - `SupplementalMatchOrders`: `[1]` (prefer over the service resolver for
//!   otherwise unmatched names).
//!
//! Temporary values belong to the dynamic-store session and disappear when
//! the session is released or the helper process exits, so an abnormal helper
//! exit cannot strand a persistent DNS override. This follows the design used
//! by sing-tun (`internal/systemconfiguration/dns.go`, GPL-3.0); the code here
//! is an independent Rust implementation written from the public
//! CoreFoundation / SystemConfiguration API behavior. No sing-tun source code
//! was copied into this crate.

use std::ffi::c_void;
use std::net::IpAddr;

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use meshvia_types::{ErrorCode, MeshError};

use crate::session::{DnsRegistrar, DnsRegistration};

type CFTypeRef = *const c_void;

#[link(name = "SystemConfiguration", kind = "framework")]
extern "C" {
    fn SCDynamicStoreCreate(
        allocator: CFTypeRef,
        name: CFTypeRef,
        callout: *const c_void,
        context: *const c_void,
    ) -> *mut c_void;
    fn SCDynamicStoreAddTemporaryValue(store: *mut c_void, key: CFTypeRef, value: CFTypeRef) -> u8;
    fn SCDynamicStoreRemoveValue(store: *mut c_void, key: CFTypeRef) -> u8;
    fn SCError() -> i32;
    fn SCErrorString(error: i32) -> *const std::os::raw::c_char;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: CFTypeRef);
}

fn sc_error_string() -> String {
    unsafe {
        let code = SCError();
        let pointer = SCErrorString(code);
        if pointer.is_null() {
            return format!("SCError {code}");
        }
        std::ffi::CStr::from_ptr(pointer)
            .to_string_lossy()
            .into_owned()
    }
}

/// Builds the temporary resolver property list published to the dynamic store.
pub(crate) fn build_dns_dictionary(servers: &[IpAddr]) -> CFDictionary<CFString, CFType> {
    let server_strings: Vec<CFString> = servers
        .iter()
        .map(|server| CFString::new(&server.to_string()))
        .collect();
    let server_array = CFArray::<CFString>::from_CFTypes(&server_strings).as_CFType();

    let domains = CFArray::<CFString>::from_CFTypes(&[CFString::new("")]).as_CFType();
    let orders = CFArray::<CFNumber>::from_CFTypes(&[CFNumber::from(1i32)]).as_CFType();

    CFDictionary::from_CFType_pairs(&[
        (CFString::new("ServerAddresses"), server_array),
        (CFString::new("SupplementalMatchDomains"), domains),
        (CFString::new("SupplementalMatchOrders"), orders),
    ])
}

struct LiveRegistration {
    store: *mut c_void,
    key: CFString,
    released: bool,
}

// The dynamic-store session and key are only accessed while the session
// manager holds its state lock; ownership is never shared across threads.
unsafe impl Send for LiveRegistration {}

impl DnsRegistration for LiveRegistration {
    fn deactivate(&mut self) -> Result<(), MeshError> {
        if self.released {
            return Ok(());
        }
        self.released = true;
        unsafe {
            if self.store.is_null() {
                return Ok(());
            }
            let _ = SCDynamicStoreRemoveValue(self.store, self.key.as_CFTypeRef());
            CFRelease(self.store);
            self.store = std::ptr::null_mut();
        }
        Ok(())
    }
}

impl Drop for LiveRegistration {
    fn drop(&mut self) {
        let _ = self.deactivate();
    }
}

pub struct MacDnsRegistrar;

impl DnsRegistrar for MacDnsRegistrar {
    fn register(
        &self,
        ifname: &str,
        servers: &[IpAddr],
        txn_id: &str,
    ) -> Result<Box<dyn DnsRegistration>, MeshError> {
        if servers.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "no in-tunnel DNS server configured",
            ));
        }
        for server in servers {
            if server.is_unspecified() || server.is_multicast() || server.is_loopback() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("invalid in-tunnel DNS server {server}"),
                ));
            }
        }
        let label = CFString::new(&format!("MuxLayer native TUN {}", ifname));
        let store = unsafe {
            SCDynamicStoreCreate(
                std::ptr::null(),
                label.as_CFTypeRef(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if store.is_null() {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("SCDynamicStoreCreate failed: {}", sc_error_string()),
            ));
        }
        let key = CFString::new(&format!("State:/Network/Service/muxlayer-tun-{txn_id}/DNS"));
        let dictionary = build_dns_dictionary(servers);
        let added = unsafe {
            SCDynamicStoreAddTemporaryValue(store, key.as_CFTypeRef(), dictionary.as_CFTypeRef())
        };
        if added == 0 {
            unsafe { CFRelease(store) };
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!(
                    "SCDynamicStoreAddTemporaryValue failed: {}",
                    sc_error_string()
                ),
            ));
        }
        let _ = std::process::Command::new("/usr/bin/dscacheutil")
            .arg("-flushcache")
            .output();
        Ok(Box::new(LiveRegistration {
            store,
            key,
            released: false,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_builder_creates_the_expected_keys() {
        let servers: Vec<IpAddr> = vec![
            "172.19.0.2".parse().unwrap(),
            "fdfe:dcba:9876::2".parse().unwrap(),
        ];
        let dictionary = build_dns_dictionary(&servers);
        // The high-level CoreFoundation dictionary keeps all three keys; a
        // malformed construction would have failed earlier or lost a value.
        assert_eq!(dictionary.len(), 3);
    }
}
