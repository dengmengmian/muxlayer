//! macOS `getattrlistbulk(2)` enumerator. Keeps the unsafe FFI isolated here;
//! callers fall back to `read_dir` + `lstat` on unsupported filesystems.

use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Once;

use super::{AlignedBuf, EntryKind, InventoryErrorKind, RawEntry};

const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
const ATTR_CMN_NAME: u32 = 0x0000_0001;
const ATTR_CMN_DEVID: u32 = 0x0000_0002;
const ATTR_CMN_OBJTYPE: u32 = 0x0000_0008;
const ATTR_CMN_MODTIME: u32 = 0x0000_0400;
const ATTR_CMN_CHGTIME: u32 = 0x0000_0800;
const ATTR_CMN_FLAGS: u32 = 0x0004_0000;
const ATTR_CMN_FILEID: u32 = 0x0200_0000;
const ATTR_FILE_LINKCOUNT: u32 = 0x0000_0001;
const ATTR_FILE_ALLOCSIZE: u32 = 0x0000_0004;
const ATTR_FILE_DATALENGTH: u32 = 0x0000_0200;
const ATTR_CMNEXT_CLONEID: u32 = 0x0000_0100;
const ATTR_CMNEXT_EXT_FLAGS: u32 = 0x0000_0200;
const ATTR_CMNEXT_CLONE_REFCNT: u32 = 0x0000_1000;
const ATTR_BIT_MAP_COUNT: u16 = 5;
const FSOPT_ATTR_CMN_EXTENDED: u32 = 0x0000_0020;
const FSOPT_NOFOLLOW: u32 = 0x0000_0001;
const VDIR: u32 = 2;
const VREG: u32 = 1;
const VLNK: u32 = 5;
const HEADER_LEN: usize = 24;

const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: i32 = 3;
const IOPOL_SCOPE_PROCESS: i32 = 0;
const IOPOL_MATERIALIZE_DATALESS_FILES_OFF: i32 = 1;

static DATALESS_ONCE: Once = Once::new();

extern "C" {
    fn setiopolicy_np(iotype: i32, scope: i32, policy: i32) -> i32;
    #[cfg(test)]
    #[link_name = "clonefile"]
    fn clonefile_sys(src: *const i8, dst: *const i8, flags: u32) -> i32;
}

pub(super) fn disable_dataless_materialization() {
    DATALESS_ONCE.call_once(|| unsafe {
        let _ = setiopolicy_np(
            IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
            IOPOL_SCOPE_PROCESS,
            IOPOL_MATERIALIZE_DATALESS_FILES_OFF,
        );
    });
}

/// Test helper: create an APFS clone copy using `clonefile(2)`.
#[cfg(test)]
pub(super) fn clonefile_test(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    let c_src = CString::new(src.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let c_dst = CString::new(dst.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let rc = unsafe { clonefile_sys(c_src.as_ptr(), c_dst.as_ptr(), 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[repr(C)]
struct AttrList {
    bitmapcount: u16,
    reserved: u16,
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
}

#[inline]
fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_ne_bytes(s.try_into().unwrap()))
}
#[inline]
fn i32_at(b: &[u8], off: usize) -> Option<i32> {
    b.get(off..off + 4)
        .map(|s| i32::from_ne_bytes(s.try_into().unwrap()))
}
#[inline]
fn u64_at(b: &[u8], off: usize) -> Option<u64> {
    b.get(off..off + 8)
        .map(|s| u64::from_ne_bytes(s.try_into().unwrap()))
}
#[inline]
fn i64_at(b: &[u8], off: usize) -> Option<i64> {
    b.get(off..off + 8)
        .map(|s| i64::from_ne_bytes(s.try_into().unwrap()))
}

fn attr_list(extended: bool) -> AttrList {
    let mut al = AttrList {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: ATTR_CMN_RETURNED_ATTRS
            | ATTR_CMN_NAME
            | ATTR_CMN_DEVID
            | ATTR_CMN_OBJTYPE
            | ATTR_CMN_MODTIME
            | ATTR_CMN_CHGTIME
            | ATTR_CMN_FLAGS
            | ATTR_CMN_FILEID,
        volattr: 0,
        dirattr: 0,
        fileattr: ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE | ATTR_FILE_DATALENGTH,
        forkattr: 0,
    };
    if extended {
        al.forkattr =
            ATTR_CMNEXT_CLONEID | ATTR_CMNEXT_EXT_FLAGS | ATTR_CMNEXT_CLONE_REFCNT;
    }
    al
}

/// Enumerate one directory using `getattrlistbulk`.
///
/// Tries the extended attribute list (APFS clone id / refcount / ext flags)
/// first; falls back to the base attribute list when the filesystem rejects
/// fork attributes. Returns `Err(errno)` only when no records were emitted and
/// bulk enumeration is unusable for this directory, so the caller can fall back
/// to `read_dir` + `lstat`.
pub(super) fn enumerate_bulk(
    dir: &Path,
    buf: &mut AlignedBuf,
    cancel: Option<&dyn Fn() -> bool>,
    out: &mut Vec<(OsString, RawEntry)>,
    errors: &mut Vec<(PathBuf, InventoryErrorKind, String)>,
    bulk_calls: &mut u64,
    clone_attrs: &mut bool,
) -> Result<(), i32> {
    let c_path = match CString::new(dir.as_os_str().as_bytes()) {
        Ok(p) => p,
        Err(_) => return Err(libc::EINVAL),
    };
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO));
    }
    let mut extended = true;
    let result = loop {
        let mut attrs = attr_list(extended);
        let options = if extended {
            FSOPT_ATTR_CMN_EXTENDED | FSOPT_NOFOLLOW
        } else {
            FSOPT_NOFOLLOW
        };
        let mut emitted = 0usize;
        let mut fatal: Option<i32> = None;
        let mut unsupported_extended = false;
        loop {
            if cancel.map(|f| f()).unwrap_or(false) {
                break;
            }
            let count = unsafe {
                *bulk_calls += 1;
                libc::getattrlistbulk(
                    fd,
                    (&mut attrs as *mut AttrList).cast(),
                    buf.0.as_mut_ptr().cast(),
                    buf.0.len(),
                    options as u64,
                )
            };
            if count < 0 {
                let err = std::io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or(libc::EIO);
                if err == libc::EINTR {
                    continue;
                }
                if matches!(
                    err,
                    libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL | libc::ENOSYS
                ) {
                    if emitted == 0 {
                        fatal = Some(err);
                        unsupported_extended = extended;
                    } else {
                        errors.push((
                            dir.to_path_buf(),
                            InventoryErrorKind::Other,
                            format!("getattrlistbulk 提前停止: {err}"),
                        ));
                    }
                    break;
                }
                let io = std::io::Error::from_raw_os_error(err);
                errors.push((
                    dir.to_path_buf(),
                    super::map_io_error(&io),
                    io.to_string(),
                ));
                break;
            }
            if count == 0 {
                break;
            }
            let mut off = 0usize;
            let mut record_bad = false;
            for _ in 0..count {
                let Some(len) = u32_at(&buf.0, off).map(|v| v as usize) else {
                    errors.push((
                        dir.to_path_buf(),
                        InventoryErrorKind::Other,
                        "getattrlistbulk 返回长度损坏".to_string(),
                    ));
                    record_bad = true;
                    break;
                };
                if len < HEADER_LEN || off + len > buf.0.len() {
                    errors.push((
                        dir.to_path_buf(),
                        InventoryErrorKind::Other,
                        "getattrlistbulk 记录越界".to_string(),
                    ));
                    record_bad = true;
                    break;
                }
                if let Some((name, raw)) = parse_bulk_entry(&buf.0[off..off + len]) {
                    if name != "." && name != ".." {
                        out.push((name, raw));
                        emitted += 1;
                    }
                } else {
                    errors.push((
                        dir.to_path_buf(),
                        InventoryErrorKind::Other,
                        "getattrlistbulk 属性解析失败".to_string(),
                    ));
                    record_bad = true;
                    break;
                }
                off += len;
            }
            if record_bad {
                break;
            }
        }
        // Retry with the base attribute list if the volume rejected the
        // extended (clone) attributes before emitting any record.
        if unsupported_extended && emitted == 0 && extended {
            extended = false;
            // Remove any pre-existing output from earlier calls on this dir?
            // emitted==0 for this call; earlier loop iterations only happen on
            // EINTR/partial success which never sets unsupported_extended.
            errors.clear();
            continue;
        }
        *clone_attrs |= extended;
        break fatal;
    };
    unsafe { libc::close(fd) };
    match result {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn parse_time_pair(e: &[u8], pos: usize) -> Option<i64> {
    let sec = i64_at(e, pos)?;
    let nsec = i64_at(e, pos + 8)?;
    sec.checked_mul(1_000_000_000)
        .and_then(|v| v.checked_add(nsec))
}

fn parse_bulk_entry(e: &[u8]) -> Option<(OsString, RawEntry)> {
    let returned_common = u32_at(e, 4)?;
    let returned_file = u32_at(e, 16)?;
    let returned_fork = u32_at(e, 20)?;
    let mut pos = HEADER_LEN;
    let mut name: Option<OsString> = None;
    if returned_common & ATTR_CMN_NAME != 0 {
        let off = i32_at(e, pos)?;
        let len = u32_at(e, pos + 4)? as usize;
        let start = (pos as isize).checked_add(off as isize)?;
        if start < 0 {
            return None;
        }
        let start = start as usize;
        let end = start.checked_add(len)?;
        if start >= e.len() || end > e.len() || len == 0 {
            return None;
        }
        let raw = &e[start..end];
        let raw = raw.strip_suffix(&[0]).unwrap_or(raw);
        name = Some(OsString::from(std::ffi::OsStr::from_bytes(raw)));
        pos += 8;
    }
    let mut dev = 0u64;
    let mut has_dev = false;
    if returned_common & ATTR_CMN_DEVID != 0 {
        dev = i32_at(e, pos)? as i64 as u64;
        has_dev = true;
        pos += 4;
    }
    let mut objtype = None;
    if returned_common & ATTR_CMN_OBJTYPE != 0 {
        objtype = Some(u32_at(e, pos)?);
        pos += 4;
    }
    let mut mtime_ns = None;
    if returned_common & ATTR_CMN_MODTIME != 0 {
        mtime_ns = parse_time_pair(e, pos);
        if mtime_ns.is_none() {
            return None;
        }
        pos += 16;
    }
    let mut ctime_ns = None;
    if returned_common & ATTR_CMN_CHGTIME != 0 {
        ctime_ns = parse_time_pair(e, pos);
        if ctime_ns.is_none() {
            return None;
        }
        pos += 16;
    }
    let mut flags = 0u32;
    let mut has_flags = false;
    if returned_common & ATTR_CMN_FLAGS != 0 {
        flags = u32_at(e, pos)?;
        has_flags = true;
        pos += 4;
    }
    let mut ino = 0u64;
    let mut has_fileid = false;
    if returned_common & ATTR_CMN_FILEID != 0 {
        ino = u64_at(e, pos)?;
        has_fileid = true;
        pos += 8;
    }
    if pos > e.len() {
        return None;
    }
    let mut nlink = 0u64;
    let mut has_nlink = false;
    let mut alloc = 0u64;
    let mut has_alloc = false;
    let mut logical = 0u64;
    let mut has_logical = false;
    if returned_file & ATTR_FILE_LINKCOUNT != 0 {
        nlink = u32_at(e, pos)? as u64;
        has_nlink = true;
        pos += 4;
    }
    if returned_file & ATTR_FILE_ALLOCSIZE != 0 {
        alloc = i64_at(e, pos)?.max(0) as u64;
        has_alloc = true;
        pos += 8;
    }
    if returned_file & ATTR_FILE_DATALENGTH != 0 {
        logical = u64_at(e, pos)?;
        has_logical = true;
        pos += 8;
    }
    if pos > e.len() {
        return None;
    }
    let mut clone_id = 0u64;
    let mut clone_known = false;
    let mut ext_flags = 0u64;
    let mut clone_ref_count = 0u32;
    if returned_fork & ATTR_CMNEXT_CLONEID != 0 {
        clone_id = u64_at(e, pos)?;
        pos += 8;
    }
    if returned_fork & ATTR_CMNEXT_EXT_FLAGS != 0 {
        ext_flags = u64_at(e, pos)?;
        pos += 8;
    }
    if returned_fork & ATTR_CMNEXT_CLONE_REFCNT != 0 {
        clone_ref_count = u32_at(e, pos)?;
        pos += 4;
    }
    if pos > e.len() {
        return None;
    }
    if returned_fork & (ATTR_CMNEXT_CLONEID | ATTR_CMNEXT_EXT_FLAGS | ATTR_CMNEXT_CLONE_REFCNT) != 0
    {
        clone_known = true;
    }
    let kind = match objtype {
        Some(VREG) => Some(EntryKind::File),
        Some(VDIR) => Some(EntryKind::Dir),
        Some(VLNK) => Some(EntryKind::Symlink),
        Some(_) => Some(EntryKind::Other),
        None => None,
    };
    let name = name?;
    let (logical_bytes, allocated_bytes, allocated_known) = match kind {
        Some(EntryKind::File) => (logical, alloc, has_alloc && has_logical && has_nlink),
        _ => (0, 0, true),
    };
    let dataless = flags & 0x4000_0000 != 0;
    Some((
        name,
        RawEntry {
            kind,
            dev,
            ino,
            ino_hi: 0,
            identity_known: has_fileid && ino != 0 && has_dev,
            nlink: if has_nlink { nlink } else { 0 },
            nlink_known: has_nlink,
            logical_bytes,
            allocated_bytes,
            allocated_known,
            mtime_ns,
            ctime_ns,
            flags: if has_flags { flags } else { 0 },
            dataless,
            clone_id,
            clone_known,
            clone_ref_count,
            ext_flags,
        },
    ))
}
