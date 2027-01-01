//! Windows native directory enumeration and USN Journal support.
//!
//! Uses `GetFileInformationByHandleEx(FileIdExtdDirectoryInfo)` (128-bit file
//! ids for NTFS/ReFS) with `FileIdBothDirectoryInfo` fallback, real allocation
//! sizes, real change/modify times and never follows reparse points. No
//! administrator privilege is required; USN access failures degrade cleanly
//! to `None` so callers can use standard-user fallbacks.

use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use super::{EntryKind, InventoryErrorKind, RawEntry, EF_IS_SPARSE};

type Handle = *mut c_void;
type Bool = i32;
type Dword = u32;

const INVALID_HANDLE_VALUE: Handle = usize::MAX as Handle;
const FILE_LIST_DIRECTORY: Dword = 0x0001;
const FILE_READ_ATTRIBUTES: Dword = 0x0080;
const FILE_SHARE_READ: Dword = 0x1;
const FILE_SHARE_WRITE: Dword = 0x2;
const FILE_SHARE_DELETE: Dword = 0x4;
const OPEN_EXISTING: Dword = 3;
const FILE_FLAG_BACKUP_SEMANTICS: Dword = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: Dword = 0x0020_0000;
const FILE_ATTRIBUTE_DIRECTORY: Dword = 0x10;
const FILE_ATTRIBUTE_SPARSE_FILE: Dword = 0x200;
const FILE_ATTRIBUTE_REPARSE_POINT: Dword = 0x400;
const FILE_ATTRIBUTE_OFFLINE: Dword = 0x1000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN: Dword = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: Dword = 0x0040_0000;

const FILE_ID_BOTH_DIR_INFO_CLASS: i32 = 10;
const FILE_ID_EXTD_DIR_INFO_CLASS: i32 = 19;
const FILE_STANDARD_INFO_CLASS: i32 = 1;
const FILE_ID_INFO_CLASS: i32 = 18;

const ERROR_NO_MORE_FILES: Dword = 18;
const ERROR_INVALID_FUNCTION: Dword = 1;
const ERROR_NOT_SUPPORTED: Dword = 50;
const ERROR_INVALID_PARAMETER: Dword = 87;
const ERROR_ACCESS_DENIED: Dword = 5;
const ERROR_FILE_NOT_FOUND: Dword = 2;
const ERROR_PATH_NOT_FOUND: Dword = 3;

const GENERIC_READ: Dword = 0x8000_0000;
const FILE_FLAG_OVERLAPPED: Dword = 0x4000_0000;
const FSCTL_QUERY_USN_JOURNAL: Dword = 0x0009_00f4;
const FSCTL_READ_USN_JOURNAL: Dword = 0x0009_00bb;
const FSCTL_ENUM_USN_DATA: Dword = 0x0009_00b3;

extern "system" {
    fn CreateFileW(
        lp_file_name: *const u16,
        dw_desired_access: Dword,
        dw_share_mode: Dword,
        lp_security_attributes: *mut c_void,
        dw_creation_disposition: Dword,
        dw_flags_and_attributes: Dword,
        h_template_file: Handle,
    ) -> Handle;
    fn CloseHandle(h_object: Handle) -> Bool;
    fn GetFileInformationByHandleEx(
        h_file: Handle,
        file_information_class: i32,
        lp_file_information: *mut c_void,
        dw_buffer_size: Dword,
    ) -> Bool;
    fn DeviceIoControl(
        h_device: Handle,
        dw_io_control_code: Dword,
        lp_in_buffer: *mut c_void,
        n_in_buffer_size: Dword,
        lp_out_buffer: *mut c_void,
        n_out_buffer_size: Dword,
        lp_bytes_returned: *mut Dword,
        lp_overlapped: *mut c_void,
    ) -> Bool;
    fn GetLastError() -> Dword;
    fn GetVolumeInformationByHandleW(
        h_file: Handle,
        lp_volume_name_buffer: *mut u16,
        n_volume_name_size: Dword,
        lp_volume_serial_number: *mut Dword,
        lp_maximum_component_length: *mut Dword,
        lp_file_system_flags: *mut Dword,
        lp_file_system_name_buffer: *mut u16,
        n_file_system_name_size: Dword,
    ) -> Bool;
    fn GetVolumePathNameW(
        lpsz_file_name: *const u16,
        lpsz_volume_path_name: *mut u16,
        cch_buffer_length: Dword,
    ) -> Bool;
    fn ReadDirectoryChangesW(
        h_directory: Handle,
        lp_buffer: *mut c_void,
        n_buffer_length: Dword,
        b_watch_subtree: Bool,
        dw_notify_filter: Dword,
        lp_bytes_returned: *mut Dword,
        lp_overlapped: *mut c_void,
        lp_completion_routine: *mut c_void,
    ) -> Bool;
    fn CreateEventW(
        lp_event_attributes: *mut c_void,
        b_manual_reset: Bool,
        b_initial_state: Bool,
        lp_name: *const u16,
    ) -> Handle;
    fn WaitForSingleObject(h_handle: Handle, dw_milliseconds: Dword) -> Dword;
    fn GetOverlappedResult(
        h_file: Handle,
        lp_overlapped: *mut c_void,
        lp_number_of_bytes_transferred: *mut Dword,
        b_wait: Bool,
    ) -> Bool;
    fn CancelIoEx(h_file: Handle, lp_overlapped: *mut c_void) -> Bool;
}

fn wide_path(path: &Path) -> Vec<u16> {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut s = abs.as_os_str().to_os_string();
    let raw = s.encode_wide().collect::<Vec<u16>>();
    let needs_prefix = raw.len() >= 248 && !(raw.starts_with(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16]));
    if needs_prefix {
        let text = s.to_string_lossy();
        let prefixed = if let Some(rest) = text.strip_prefix(r"\\") {
            format!(r"\\?\UNC\{rest}")
        } else {
            format!(r"\\?\{text}")
        };
        s = OsString::from(prefixed);
    }
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn map_win_error(code: Dword) -> InventoryErrorKind {
    match code {
        ERROR_ACCESS_DENIED => InventoryErrorKind::PermissionDenied,
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => InventoryErrorKind::NotFound,
        _ => InventoryErrorKind::Other,
    }
}

fn error_message(code: Dword) -> String {
    format!("Windows error {code}")
}

/// Convert a Windows FILETIME (100 ns ticks since 1601-01-01) to Unix ns.
fn filetime_to_unix_ns(ft: i64) -> Option<i64> {
    if ft <= 0 {
        return None;
    }
    const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
    ft.checked_sub(EPOCH_DIFF_100NS)?.checked_mul(100)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FileIdExtdDirInfo {
    next_entry_offset: u32,
    file_index: u32,
    creation_time: i64,
    last_access_time: i64,
    last_write_time: i64,
    change_time: i64,
    end_of_file: i64,
    allocation_size: i64,
    file_attributes: u32,
    file_name_length: u32,
    ea_size: u32,
    reparse_point_tag: u32,
    file_id_low: u64,
    file_id_high: u64,
    file_name: [u16; 1],
}

const _: () = assert!(std::mem::offset_of!(FileIdExtdDirInfo, file_id_low) == 72);
const _: () = assert!(std::mem::offset_of!(FileIdExtdDirInfo, file_name) == 88);

#[repr(C)]
#[derive(Clone, Copy)]
struct FileIdBothDirInfo {
    next_entry_offset: u32,
    file_index: u32,
    creation_time: i64,
    last_access_time: i64,
    last_write_time: i64,
    change_time: i64,
    end_of_file: i64,
    allocation_size: i64,
    file_attributes: u32,
    file_name_length: u32,
    ea_size: u32,
    short_name_length: i8,
    short_name: [u16; 12],
    file_id: i64,
    file_name: [u16; 1],
}

const _: () = assert!(std::mem::offset_of!(FileIdBothDirInfo, file_id) == 96);
const _: () = assert!(std::mem::offset_of!(FileIdBothDirInfo, file_name) == 104);

#[repr(C)]
#[derive(Default)]
struct FileStandardInfo {
    allocation_size: i64,
    end_of_file: i64,
    number_of_links: u32,
    delete_pending: u8,
    directory: u8,
}

#[derive(Default)]
struct ParsedRecord {
    raw: RawEntry,
    name: OsString,
}

fn volume_serial_for(dir_wide: &[u16], handle: Handle) -> u64 {
    let mut serial: Dword = 0;
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            handle,
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 && serial != 0 {
        return serial as u64;
    }
    // Fallback: hash the volume mount path (still stable per volume).
    let mut buf = [0u16; 1024];
    let ok = unsafe { GetVolumePathNameW(dir_wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if ok == 0 {
        return 0;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for unit in buf.iter().copied().take_while(|c| *c != 0) {
        let bytes = unit.to_le_bytes();
        for b in bytes {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

fn raw_from_parts(
    dev: u64,
    ino_lo: u64,
    ino_hi: u64,
    attrs: Dword,
    reparse_tag: u32,
    eof: i64,
    alloc: i64,
    mtime: i64,
    ctime: i64,
) -> (EntryKind, RawEntry) {
    let is_reparse = attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    let kind = if is_reparse {
        // Symlinks, junctions, mount points and cloud placeholders are never
        // followed or descended.
        EntryKind::Symlink
    } else if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
        EntryKind::Dir
    } else {
        EntryKind::File
    };
    let cloud_tag = matches!(
        reparse_tag,
        0x9000_001A..=0x9000_0026 // IO_REPARSE_TAG_CLOUD family
    );
    let dataless = cloud_tag
        || attrs & (FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0
        || (is_reparse && attrs & FILE_ATTRIBUTE_OFFLINE != 0);
    let logical = if kind == EntryKind::File { eof.max(0) as u64 } else { 0 };
    let allocated = if kind == EntryKind::File { alloc.max(0) as u64 } else { 0 };
    let ext_flags = if attrs & FILE_ATTRIBUTE_SPARSE_FILE != 0 {
        EF_IS_SPARSE
    } else {
        0
    };
    let raw = RawEntry {
        kind: Some(kind),
        dev,
        ino: ino_lo,
        ino_hi,
        identity_known: dev != 0 && (ino_lo != 0 || ino_hi != 0),
        nlink: 0,
        nlink_known: false,
        logical_bytes: logical,
        allocated_bytes: allocated,
        allocated_known: true,
        mtime_ns: filetime_to_unix_ns(mtime),
        ctime_ns: filetime_to_unix_ns(ctime),
        flags: attrs,
        dataless,
        clone_id: 0,
        clone_known: false,
        clone_ref_count: 0,
        ext_flags,
    };
    (kind, raw)
}

struct EnumBuffer {
    words: Vec<u64>,
}

thread_local! {
    static ENUM_BUFFER: std::cell::RefCell<EnumBuffer> = std::cell::RefCell::new(EnumBuffer {
        words: vec![0u64; 8 * 1024],
    });
}

/// Dispatch wrapper mirroring the shared enumerator signature. Returns
/// `Ok(())` with records/errors filled, or `Err(win32_error)` when the
/// directory could not be opened/enumerated at all.
pub(super) fn enumerate_bulk_dispatch(
    dir: &Path,
    cancel: &dyn Fn() -> bool,
    out: &mut Vec<(OsString, RawEntry)>,
    errors: &mut Vec<(PathBuf, InventoryErrorKind, String)>,
    metadata_calls: &mut u64,
    used_extd: &mut bool,
) -> Result<(), Dword> {
    let _ = used_extd;
    enumerate_bulk(dir, cancel, out, errors, metadata_calls)
}

/// Enumerate one directory using native Windows APIs.
/// Returns `Err(win32_error)` only when no entries were emitted and the
/// directory could not be enumerated (caller falls back to read_dir+metadata,
/// which on Windows reports unknown identity/allocation rather than fake data).
pub(super) fn enumerate_bulk(
    dir: &Path,
    cancel: &dyn Fn() -> bool,
    out: &mut Vec<(OsString, RawEntry)>,
    errors: &mut Vec<(PathBuf, InventoryErrorKind, String)>,
    metadata_calls: &mut u64,
) -> Result<(), Dword> {
    let dir_w = wide_path(dir);
    let handle = unsafe {
        CreateFileW(
            dir_w.as_ptr(),
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(unsafe { GetLastError() });
    }
    let dev = volume_serial_for(&dir_w, handle);
    let result = ENUM_BUFFER.with(|cell| {
        let mut guard = cell.borrow_mut();
        let buf = &mut guard.words;
        let buf_bytes = buf.len() * 8;
        let mut class = FILE_ID_EXTD_DIR_INFO_CLASS;
        let mut emitted = 0usize;
        loop {
            if cancel() {
                break;
            }
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    handle,
                    class,
                    buf.as_mut_ptr().cast(),
                    buf_bytes as u32,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_NO_MORE_FILES {
                    break;
                }
                if emitted == 0
                    && class == FILE_ID_EXTD_DIR_INFO_CLASS
                    && matches!(
                        err,
                        ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED | ERROR_INVALID_FUNCTION
                    )
                {
                    class = FILE_ID_BOTH_DIR_INFO_CLASS;
                    continue;
                }
                if emitted == 0 {
                    return Err(err);
                }
                errors.push((
                    dir.to_path_buf(),
                    map_win_error(err),
                    error_message(err),
                ));
                break;
            }
            let mut off = 0usize;
            let mut bad = false;
            loop {
                let parsed = if class == FILE_ID_EXTD_DIR_INFO_CLASS {
                    parse_extd_record(buf, off, buf_bytes, dev)
                } else {
                    parse_both_record(buf, off, buf_bytes, dev)
                };
                match parsed {
                    Some((rec, next)) => {
                        if rec.name != "." && rec.name != ".." {
                            out.push((rec.name, rec.raw));
                            emitted += 1;
                        }
                        if next == 0 {
                            break;
                        }
                        off += next as usize;
                    }
                    None => {
                        errors.push((
                            dir.to_path_buf(),
                            InventoryErrorKind::Other,
                            "Windows 目录记录解析越界".to_string(),
                        ));
                        bad = true;
                        break;
                    }
                }
            }
            if bad {
                break;
            }
        }
        let _ = metadata_calls;
        Ok(())
    });
    unsafe { CloseHandle(handle) };
    result
}

fn parse_extd_record(
    buf: &[u64],
    off: usize,
    buf_bytes: usize,
    dev: u64,
) -> Option<(ParsedRecord, u32)> {
    let base = buf.as_ptr() as *const u8;
    let min_size = std::mem::offset_of!(FileIdExtdDirInfo, file_name);
    if off.checked_add(min_size)? > buf_bytes {
        return None;
    }
    let rec = unsafe { &*(base.add(off) as *const FileIdExtdDirInfo) };
    let name_len = rec.file_name_length as usize / 2;
    let total = min_size.checked_add(name_len.checked_mul(2)?)?;
    if off.checked_add(total)? > buf_bytes {
        return None;
    }
    let name_ptr = &rec.file_name as *const u16;
    let name: Vec<u16> = unsafe { std::slice::from_raw_parts(name_ptr, name_len) }.to_vec();
    let (_, raw) = raw_from_parts(
        dev,
        rec.file_id_low,
        rec.file_id_high,
        rec.file_attributes,
        rec.reparse_point_tag,
        rec.end_of_file,
        rec.allocation_size,
        rec.last_write_time,
        rec.change_time,
    );
    Some((
        ParsedRecord {
            raw,
            name: OsString::from_wide(&name),
        },
        rec.next_entry_offset,
    ))
}

fn parse_both_record(
    buf: &[u64],
    off: usize,
    buf_bytes: usize,
    dev: u64,
) -> Option<(ParsedRecord, u32)> {
    let base = buf.as_ptr() as *const u8;
    let min_size = std::mem::offset_of!(FileIdBothDirInfo, file_name);
    if off.checked_add(min_size)? > buf_bytes {
        return None;
    }
    let rec = unsafe { &*(base.add(off) as *const FileIdBothDirInfo) };
    let name_len = rec.file_name_length as usize / 2;
    let total = min_size.checked_add(name_len.checked_mul(2)?)?;
    if off.checked_add(total)? > buf_bytes {
        return None;
    }
    let name_ptr = &rec.file_name as *const u16;
    let name: Vec<u16> = unsafe { std::slice::from_raw_parts(name_ptr, name_len) }.to_vec();
    let (_, raw) = raw_from_parts(
        dev,
        rec.file_id as u64,
        0,
        rec.file_attributes,
        0,
        rec.end_of_file,
        rec.allocation_size,
        rec.last_write_time,
        rec.change_time,
    );
    Some((
        ParsedRecord {
            raw,
            name: OsString::from_wide(&name),
        },
        rec.next_entry_offset,
    ))
}

/// Native link count via `FileStandardInfo` (used lazily for duplicate file
/// identities or execution preflight; not called for every enumerated file).
pub fn file_link_count(path: &Path) -> Option<u64> {
    let w = wide_path(path);
    let handle = unsafe {
        CreateFileW(
            w.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut info = FileStandardInfo::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FILE_STANDARD_INFO_CLASS,
            (&mut info as *mut FileStandardInfo).cast(),
            std::mem::size_of::<FileStandardInfo>() as u32,
        )
    };
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        None
    } else {
        Some(info.number_of_links as u64)
    }
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct FileIdInfo {
    volume_serial_number: u64,
    file_id: [u8; 16],
}

/// Stable 128-bit identity for a file or directory via `FileIdInfo`:
/// returns `(volume_serial, file_id_low, file_id_high)`.
pub fn file_identity(path: &Path) -> Option<(u64, u64, u64)> {
    let w = wide_path(path);
    let handle = unsafe {
        CreateFileW(
            w.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut info = FileIdInfo::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FILE_ID_INFO_CLASS,
            (&mut info as *mut FileIdInfo).cast(),
            std::mem::size_of::<FileIdInfo>() as u32,
        )
    };
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        return None;
    }
    let lo = u64::from_le_bytes(info.file_id[0..8].try_into().ok()?);
    let hi = u64::from_le_bytes(info.file_id[8..16].try_into().ok()?);
    Some((info.volume_serial_number, lo, hi))
}

/// Volume serial number for `path` (0 when unavailable).
pub fn volume_serial(path: &Path) -> Option<u64> {
    let w = wide_path(path);
    let handle = unsafe {
        CreateFileW(
            w.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let serial = volume_serial_for(&w, handle);
    unsafe { CloseHandle(handle) };
    if serial == 0 {
        None
    } else {
        Some(serial)
    }
}

/// Read-only USN Journal access. Requires an elevated volume handle on some
/// Windows configurations; callers must fall back to standard-user change
/// notifications / directory reconciliation when any call fails.
pub mod usn {
    use super::*;

    #[derive(Debug, Clone, Copy)]
    pub struct JournalInfo {
        pub journal_id: u64,
        pub first_usn: i64,
        pub next_usn: i64,
        pub lowest_valid_usn: i64,
        pub max_usn: i64,
    }

    #[derive(Debug)]
    pub enum UsnError {
        AccessDenied,
        Unsupported,
        JournalIdMismatch { expected: u64, actual: u64 },
        JournalWrap { lowest_valid_usn: i64 },
        Io(u32),
    }

    impl UsnError {
        pub fn label(&self) -> &'static str {
            match self {
                UsnError::AccessDenied => "access_denied",
                UsnError::Unsupported => "unsupported",
                UsnError::JournalIdMismatch { .. } => "journal_id_mismatch",
                UsnError::JournalWrap { .. } => "journal_wrap",
                UsnError::Io(_) => "io",
            }
        }
    }

    #[derive(Debug, Clone)]
    pub struct UsnRecord {
        pub file_reference: u64,
        pub parent_reference: u64,
        pub usn: i64,
        pub timestamp: i64,
        pub reason: u32,
        pub attributes: u32,
        pub name: String,
    }

    #[derive(Debug, Clone)]
    pub struct ChangeBatch {
        pub next_usn: i64,
        pub records: Vec<UsnRecord>,
    }

    #[repr(C)]
    #[derive(Default)]
    struct UsnJournalDataV0 {
        journal_id: u64,
        first_usn: i64,
        next_usn: i64,
        lowest_valid_usn: i64,
        max_usn: i64,
        maximum_size: u64,
        allocation_delta: u64,
    }

    #[repr(C)]
    struct ReadUsnJournalDataV0 {
        start_usn: i64,
        reason_mask: u32,
        return_only_on_close: u32,
        timeout: u64,
        bytes_to_wait: u32,
        usn_journal_id: u64,
    }

    #[repr(C)]
    struct MftEnumDataV0 {
        start_file_reference_number: u64,
        low_usn: i64,
        high_usn: i64,
    }

    fn open_volume(volume: &str) -> Result<Handle, UsnError> {
        let dev = if volume.starts_with(r"\\.\") {
            volume.to_string()
        } else {
            let trimmed = volume.trim_end_matches(['\\', '/']);
            let letter = trimmed.trim_end_matches(':');
            format!(r"\\.\{letter}:")
        };
        let w = OsStr::new(&dev)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<u16>>();
        let handle = unsafe {
            CreateFileW(
                w.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let err = unsafe { GetLastError() };
            Err(match err {
                ERROR_ACCESS_DENIED => UsnError::AccessDenied,
                ERROR_NOT_SUPPORTED | ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER => {
                    UsnError::Unsupported
                }
                other => UsnError::Io(other),
            })
        } else {
            Ok(handle)
        }
    }

    /// Query the USN Journal cursor for a volume (e.g. `C:` or `\\.\C:`).
    pub fn query_journal(volume: &str) -> Result<JournalInfo, UsnError> {
        let handle = open_volume(volume)?;
        let mut data = UsnJournalDataV0::default();
        let mut returned: Dword = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle,
                FSCTL_QUERY_USN_JOURNAL,
                std::ptr::null_mut(),
                0,
                (&mut data as *mut UsnJournalDataV0).cast(),
                std::mem::size_of::<UsnJournalDataV0>() as Dword,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        let err = if ok == 0 { Some(unsafe { GetLastError() }) } else { None };
        unsafe { CloseHandle(handle) };
        if let Some(code) = err {
            return Err(match code {
                ERROR_ACCESS_DENIED => UsnError::AccessDenied,
                ERROR_NOT_SUPPORTED | ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER => {
                    UsnError::Unsupported
                }
                other => UsnError::Io(other),
            });
        }
        Ok(JournalInfo {
            journal_id: data.journal_id,
            first_usn: data.first_usn,
            next_usn: data.next_usn,
            lowest_valid_usn: data.lowest_valid_usn,
            max_usn: data.max_usn,
        })
    }

    /// Read USN records starting at `start_usn`. Returns a journal wrap / id
    /// mismatch / access error instead of silently skipping changes.
    pub fn read_changes(
        volume: &str,
        journal_id: u64,
        start_usn: i64,
        max_bytes: usize,
    ) -> Result<ChangeBatch, UsnError> {
        let info = query_journal(volume)?;
        if info.journal_id != journal_id {
            return Err(UsnError::JournalIdMismatch {
                expected: journal_id,
                actual: info.journal_id,
            });
        }
        if start_usn < info.lowest_valid_usn || start_usn < info.first_usn {
            return Err(UsnError::JournalWrap {
                lowest_valid_usn: info.lowest_valid_usn,
            });
        }
        let handle = open_volume(volume)?;
        let mut input = ReadUsnJournalDataV0 {
            start_usn,
            reason_mask: 0xFFFF_FFFF,
            return_only_on_close: 0,
            timeout: 0,
            bytes_to_wait: 0,
            usn_journal_id: journal_id,
        };
        let buf_bytes = max_bytes.clamp(4096, 8 * 1024 * 1024);
        let mut out = vec![0u64; buf_bytes / 8];
        let mut returned: Dword = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle,
                FSCTL_READ_USN_JOURNAL,
                (&mut input as *mut ReadUsnJournalDataV0).cast(),
                std::mem::size_of::<ReadUsnJournalDataV0>() as Dword,
                out.as_mut_ptr().cast(),
                buf_bytes as Dword,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        let err = if ok == 0 { Some(unsafe { GetLastError() }) } else { None };
        unsafe { CloseHandle(handle) };
        if let Some(code) = err {
            return Err(match code {
                ERROR_ACCESS_DENIED => UsnError::AccessDenied,
                ERROR_NOT_SUPPORTED | ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER => {
                    UsnError::Unsupported
                }
                other => UsnError::Io(other),
            });
        }
        let bytes = out.as_ptr() as *const u8;
        let len = (returned as usize).min(buf_bytes);
        if len < 8 {
            return Ok(ChangeBatch {
                next_usn: info.next_usn,
                records: Vec::new(),
            });
        }
        let mut next_usn = unsafe { *(bytes as *const i64) };
        if next_usn == 0 {
            next_usn = start_usn;
        }
        let mut records = Vec::new();
        let mut off = 8usize;
        while off + 60 <= len {
            let record_len = unsafe { *(bytes.add(off) as *const u32) } as usize;
            if record_len < 60 || off + record_len > len {
                break;
            }
            let major = unsafe { *(bytes.add(off + 4) as *const u16) };
            // USN_RECORD_V3 uses 128-bit file references and different
            // offsets after the common header; V2 uses 64-bit references.
            let (file_ref, parent_ref, usn, timestamp, reason, attrs, name_off, name_len) =
                if major >= 3 && record_len >= 76 {
                    (
                        // Low 64 bits of the 128-bit FILE_ID_128 reference.
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 8) as *const u64) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 24) as *const u64) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 40) as *const i64) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 48) as *const i64) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 56) as *const u32) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 68) as *const u32) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 74) as *const u16) } as usize,
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 72) as *const u16) } as usize,
                    )
                } else {
                    (
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 8) as *const u64) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 16) as *const u64) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 24) as *const i64) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 32) as *const i64) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 40) as *const u32) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 52) as *const u32) },
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 58) as *const u16) } as usize,
                        unsafe { std::ptr::read_unaligned(bytes.add(off + 56) as *const u16) } as usize,
                    )
                };
            if name_off + name_len <= record_len {
                let mut units = Vec::with_capacity(name_len / 2);
                for i in 0..name_len / 2 {
                    units.push(unsafe { *(bytes.add(off + name_off + i * 2) as *const u16) });
                }
                records.push(UsnRecord {
                    file_reference: file_ref,
                    parent_reference: parent_ref,
                    usn,
                    timestamp,
                    reason,
                    attributes: attrs,
                    name: String::from_utf16_lossy(&units),
                });
            }
            off += record_len;
        }
        Ok(ChangeBatch { next_usn, records })
    }

    /// Read-only MFT enumeration via `FSCTL_ENUM_USN_DATA` (requires elevated
    /// volume handle; this is an optional accelerator, never a base-scan
    /// dependency).
    pub fn enumerate_mft(volume: &str) -> Result<Vec<UsnRecord>, UsnError> {
        let handle = open_volume(volume)?;
        let mut data = MftEnumDataV0 {
            start_file_reference_number: 0,
            low_usn: 0,
            high_usn: i64::MAX,
        };
        let buf_bytes = 64 * 1024usize;
        let mut out = vec![0u64; buf_bytes / 8];
        let mut records = Vec::new();
        loop {
            let mut returned: Dword = 0;
            let ok = unsafe {
                DeviceIoControl(
                    handle,
                    FSCTL_ENUM_USN_DATA,
                    (&mut data as *mut MftEnumDataV0).cast(),
                    std::mem::size_of::<MftEnumDataV0>() as Dword,
                    out.as_mut_ptr().cast(),
                    buf_bytes as Dword,
                    &mut returned,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                break;
            }
            if returned < 8 {
                break;
            }
            let bytes = out.as_ptr() as *const u8;
            let len = returned as usize;
            let next_ref = unsafe { *(bytes as *const u64) };
            let mut off = 8usize;
            while off + 60 <= len {
                let record_len = unsafe { *(bytes.add(off) as *const u32) } as usize;
                if record_len < 60 || off + record_len > len {
                    break;
                }
                let mut units = Vec::new();
                let name_off = unsafe { *(bytes.add(off + 58) as *const u16) } as usize;
                let name_len = unsafe { *(bytes.add(off + 56) as *const u16) } as usize;
                if name_off + name_len <= record_len {
                    for i in 0..name_len / 2 {
                        units.push(unsafe { *(bytes.add(off + name_off + i * 2) as *const u16) });
                    }
                }
                records.push(UsnRecord {
                    file_reference: unsafe { *(bytes.add(off + 8) as *const u64) },
                    parent_reference: unsafe { *(bytes.add(off + 16) as *const u64) },
                    usn: unsafe { *(bytes.add(off + 24) as *const i64) },
                    timestamp: unsafe { *(bytes.add(off + 32) as *const i64) },
                    reason: unsafe { *(bytes.add(off + 40) as *const u32) },
                    attributes: unsafe { *(bytes.add(off + 52) as *const u32) },
                    name: String::from_utf16_lossy(&units),
                });
                off += record_len;
            }
            if next_ref <= data.start_file_reference_number {
                break;
            }
            data.start_file_reference_number = next_ref;
        }
        unsafe { CloseHandle(handle) };
        Ok(records)
    }
}


/// Standard-user directory change notifications (`ReadDirectoryChangesW`).
///
/// Used when USN Journal access is unavailable (non-NTFS, standard user, or
/// volume permission denied). It is not persistent across restarts; callers
/// must perform a full calibration after a gap, and must treat buffer
/// overflow (`ERROR_NOTIFY_ENUM_DIR`) as lost continuity.
pub mod notify {
    use super::*;

    pub const FILE_NOTIFY_CHANGE_FILE_NAME: Dword = 0x1;
    pub const FILE_NOTIFY_CHANGE_DIR_NAME: Dword = 0x2;
    pub const FILE_NOTIFY_CHANGE_ATTRIBUTES: Dword = 0x4;
    pub const FILE_NOTIFY_CHANGE_SIZE: Dword = 0x8;
    pub const FILE_NOTIFY_CHANGE_LAST_WRITE: Dword = 0x10;
    pub const FILE_NOTIFY_CHANGE_CREATION: Dword = 0x40;
    pub const FILE_NOTIFY_CHANGE_SECURITY: Dword = 0x100;
    const ERROR_NOTIFY_ENUM_DIR: Dword = 1022;
    const ERROR_IO_PENDING: Dword = 997;
    const WAIT_OBJECT_0: Dword = 0;
    const WAIT_TIMEOUT: Dword = 0x102;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NotifyAction {
        Added,
        Removed,
        Modified,
        RenamedOldName,
        RenamedNewName,
        Other(u32),
    }

    #[derive(Debug, Clone)]
    pub struct NotifyRecord {
        pub relative_name: String,
        pub action: NotifyAction,
    }

    #[derive(Debug, Clone, Default)]
    pub struct NotifyBatch {
        pub records: Vec<NotifyRecord>,
        /// Buffer overflow: changes were lost; caller must full-rescan.
        pub overflowed: bool,
    }

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: Dword,
        offset_high: Dword,
        h_event: Handle,
    }

    /// Block up to `timeout_ms` for changes under `dir` (recursive).
    /// Returns `Err(win32_error)` on failure; never fabricates an empty batch.
    pub fn wait_for_changes(
        dir: &Path,
        timeout_ms: u32,
        buffer_size: usize,
        filter: Dword,
    ) -> Result<NotifyBatch, Dword> {
        let w = wide_path(dir);
        let handle = unsafe {
            CreateFileW(
                w.as_ptr(),
                FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(unsafe { GetLastError() });
        }
        let event = unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            let err = unsafe { GetLastError() };
            unsafe { CloseHandle(handle) };
            return Err(err);
        }
        let mut ov = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: event,
        };
        let mut buffer = vec![0u8; buffer_size.max(4096)];
        let mut bytes_returned: Dword = 0;
        let ok = unsafe {
            ReadDirectoryChangesW(
                handle,
                buffer.as_mut_ptr().cast(),
                buffer.len() as Dword,
                1,
                filter,
                &mut bytes_returned,
                (&mut ov as *mut Overlapped).cast(),
                std::ptr::null_mut(),
            )
        };
        let wait = if ok != 0 {
            WAIT_OBJECT_0
        } else {
            let err = unsafe { GetLastError() };
            if err == ERROR_IO_PENDING {
                unsafe { WaitForSingleObject(event, timeout_ms) }
            } else {
                unsafe { CloseHandle(event) };
                unsafe { CloseHandle(handle) };
                return Err(err);
            }
        };
        if wait == WAIT_TIMEOUT {
            unsafe {
                CancelIoEx(handle, (&mut ov as *mut Overlapped).cast());
                let mut ignored: Dword = 0;
                GetOverlappedResult(
                    handle,
                    (&mut ov as *mut Overlapped).cast(),
                    &mut ignored,
                    1,
                );
                CloseHandle(event);
                CloseHandle(handle);
            }
            return Ok(NotifyBatch::default());
        }
        let mut transferred: Dword = bytes_returned;
        if wait != WAIT_OBJECT_0 {
            let err = unsafe { GetLastError() };
            unsafe {
                CloseHandle(event);
                CloseHandle(handle);
            }
            return Err(err);
        }
        let got = unsafe {
            GetOverlappedResult(
                handle,
                (&mut ov as *mut Overlapped).cast(),
                &mut transferred,
                0,
            )
        };
        let io_err = if got == 0 { Some(unsafe { GetLastError() }) } else { None };
        unsafe {
            CloseHandle(event);
            CloseHandle(handle);
        }
        if let Some(err) = io_err {
            if err == ERROR_NOTIFY_ENUM_DIR {
                return Ok(NotifyBatch {
                    records: Vec::new(),
                    overflowed: true,
                });
            }
            return Err(err);
        }
        let len = (transferred as usize).min(buffer.len());
        let mut records = Vec::new();
        let mut off = 0usize;
        while off + 12 <= len {
            let next = unsafe { *(buffer.as_ptr().add(off) as *const u32) } as usize;
            let action = unsafe { *(buffer.as_ptr().add(off + 4) as *const u32) };
            let name_len = unsafe { *(buffer.as_ptr().add(off + 8) as *const u32) } as usize;
            if off + 12 + name_len > len {
                break;
            }
            let mut units = Vec::with_capacity(name_len / 2);
            for i in 0..name_len / 2 {
                let lo = buffer[off + 12 + i * 2] as u16;
                let hi = buffer[off + 12 + i * 2 + 1] as u16;
                units.push(lo | (hi << 8));
            }
            let action = match action {
                1 => NotifyAction::Added,
                2 => NotifyAction::Removed,
                3 => NotifyAction::Modified,
                4 => NotifyAction::RenamedOldName,
                5 => NotifyAction::RenamedNewName,
                other => NotifyAction::Other(other),
            };
            records.push(NotifyRecord {
                relative_name: String::from_utf16_lossy(&units),
                action,
            });
            if next == 0 {
                break;
            }
            off += next;
        }
        Ok(NotifyBatch {
            records,
            overflowed: false,
        })
    }
}
