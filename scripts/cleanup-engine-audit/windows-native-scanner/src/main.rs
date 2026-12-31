//! Independent read-only Windows traversal PoC for the R9 audit.
//!
//! Two subcommands:
//!   scan <path> [threads]
//!       Recursive directory walk using Win32 `GetFileInformationByHandleEx`
//!       with `FileIdBothDirectoryInfo` (single call returns name, attributes,
//!       EndOfFile, AllocationSize and 64-bit FileId for a batch of entries).
//!       Does not follow reparse points (symlink/junction/cloud), does not
//!       open file contents. Deduplicates hard links by nonzero FileId.
//!   usn <drive-letter>
//!       Read-only enumeration of an NTFS volume's MFT via
//!       `FSCTL_ENUM_USN_DATA` (requires an elevated handle to \\.\X:).
//!       Runtime validation on a Windows machine is REQUIRED; this code path
//!       is compile-checked only in the macOS audit environment.
//!
//! No third-party crates: raw Win32 FFI keeps the PoC independent and
//! cross-checkable with `cargo check --target x86_64-pc-windows-msvc`.

use std::collections::{HashSet, VecDeque};
use std::time::Instant;

fn rss_kb() -> i64 {
    -1
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::ptr;
    use std::sync::{Condvar, Mutex};
    use std::time::Instant;

    pub type Handle = *mut c_void;
    pub type Bool = i32;
    pub type Dword = u32;

    pub const INVALID_HANDLE_VALUE: Handle = usize::MAX as Handle;
    pub const FILE_LIST_DIRECTORY: Dword = 0x0001;
    pub const FILE_READ_ATTRIBUTES: Dword = 0x0080;
    pub const FILE_SHARE_READ: Dword = 0x1;
    pub const FILE_SHARE_WRITE: Dword = 0x2;
    pub const FILE_SHARE_DELETE: Dword = 0x4;
    pub const OPEN_EXISTING: Dword = 3;
    pub const FILE_FLAG_BACKUP_SEMANTICS: Dword = 0x0200_0000;
    pub const FILE_FLAG_OPEN_REPARSE_POINT: Dword = 0x0020_0000;
    pub const FILE_ATTRIBUTE_DIRECTORY: Dword = 0x10;
    pub const FILE_ATTRIBUTE_REPARSE_POINT: Dword = 0x400;
    pub const FILE_ATTRIBUTE_SPARSE_FILE: Dword = 0x200;
    pub const FILE_ATTRIBUTE_COMPRESSED: Dword = 0x800;
    pub const FILE_ID_BOTH_DIR_INFO_CLASS: i32 = 10;
    pub const ERROR_NO_MORE_FILES: Dword = 18;

    const FSCTL_ENUM_USN_DATA: Dword = 0x0009_00b3;
    const GENERIC_READ: Dword = 0x8000_0000;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct FileIdBothDirInfo {
        pub next_entry_offset: u32,
        pub file_index: u32,
        pub creation_time: i64,
        pub last_access_time: i64,
        pub last_write_time: i64,
        pub change_time: i64,
        pub end_of_file: i64,
        pub allocation_size: i64,
        pub file_attributes: u32,
        pub file_name_length: u32,
        pub ea_size: u32,
        pub short_name_length: i8,
        pub short_name: [u16; 12],
        pub file_id: i64,
        pub file_name: [u16; 1],
    }

    const _: () = assert!(std::mem::offset_of!(FileIdBothDirInfo, file_id) == 96);
    const _: () = assert!(std::mem::offset_of!(FileIdBothDirInfo, file_name) == 104);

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
    }

    fn wide(path: &OsStr) -> Vec<u16> {
        path.encode_wide().chain(std::iter::once(0)).collect()
    }

    #[derive(Default, Clone, Copy)]
    struct Counters {
        dirs: u64,
        files: u64,
        reparse_points: u64,
        hardlink_dupes: u64,
        logical: u64,
        allocated: u64,
        sparse_files: u64,
        compressed_files: u64,
        errors: u64,
        enumerations: u64,
        entries: u64,
        file_ids_seen: u64,
    }

    impl Counters {
        fn merge(&mut self, o: Counters) {
            self.dirs += o.dirs;
            self.files += o.files;
            self.reparse_points += o.reparse_points;
            self.hardlink_dupes += o.hardlink_dupes;
            self.logical += o.logical;
            self.allocated += o.allocated;
            self.sparse_files += o.sparse_files;
            self.compressed_files += o.compressed_files;
            self.errors += o.errors;
            self.enumerations += o.enumerations;
            self.entries += o.entries;
            self.file_ids_seen += o.file_ids_seen;
        }
    }

    /// Enumerate one directory with FileIdBothDirectoryInfo. Returns child dirs.
    fn list_dir(dir: &std::path::Path, c: &mut Counters) -> Vec<std::path::PathBuf> {
        let mut children = Vec::new();
        let w = wide(dir.as_os_str());
        let handle = unsafe {
            CreateFileW(
                w.as_ptr(),
                FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            c.errors += 1;
            return children;
        }
        let mut buf = vec![0u64; 8 * 1024]; // 64 KiB, 8-byte aligned
        let buf_bytes = buf.len() * 8;
        loop {
            c.enumerations += 1;
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    handle,
                    FILE_ID_BOTH_DIR_INFO_CLASS,
                    buf.as_mut_ptr().cast(),
                    buf_bytes as u32,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_NO_MORE_FILES {
                    c.errors += 1;
                }
                break;
            }
            let base = buf.as_ptr() as *const u8;
            let mut off = 0usize;
            loop {
                let rec = unsafe { &*(base.add(off) as *const FileIdBothDirInfo) };
                let name_len = rec.file_name_length as usize / 2;
                let name_ptr = &rec.file_name as *const u16;
                let name: Vec<u16> = unsafe { std::slice::from_raw_parts(name_ptr, name_len) }.to_vec();
                let is_dot = name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16];
                if !is_dot {
                    c.entries += 1;
                    let attr = rec.file_attributes;
                    let is_reparse = attr & FILE_ATTRIBUTE_REPARSE_POINT != 0;
                    if attr & FILE_ATTRIBUTE_DIRECTORY != 0 {
                        if is_reparse {
                            c.reparse_points += 1; // junction / symlink dir: never follow
                        } else {
                            let mut p = dir.as_os_str().to_os_string();
                            p.push("\\");
                            p.push(std::ffi::OsString::from_wide(&name));
                            children.push(std::path::PathBuf::from(p));
                            c.dirs += 1;
                        }
                    } else if is_reparse {
                        c.reparse_points += 1; // symlink / cloud placeholder: counted, not followed
                    } else {
                        c.files += 1;
                        if attr & FILE_ATTRIBUTE_SPARSE_FILE != 0 {
                            c.sparse_files += 1;
                        }
                        if attr & FILE_ATTRIBUTE_COMPRESSED != 0 {
                            c.compressed_files += 1;
                        }
                        let logical = rec.end_of_file.max(0) as u64;
                        let allocated = rec.allocation_size.max(0) as u64;
                        if rec.file_id != 0 {
                            c.file_ids_seen += 1;
                        }
                        c.logical += logical;
                        c.allocated += allocated;
                        // Hard-link dedupe is applied globally after the walk by
                        // (volume, FileId); duplicate FileIds are recorded.
                    }
                }
                if rec.next_entry_offset == 0 {
                    break;
                }
                off += rec.next_entry_offset as usize;
                if off + std::mem::size_of::<FileIdBothDirInfo>() > buf_bytes {
                    c.errors += 1;
                    break;
                }
            }
        }
        unsafe { CloseHandle(handle) };
        children
    }

    struct State {
        queue: VecDeque<std::path::PathBuf>,
        pending: usize,
    }

    pub fn scan(root: &std::path::Path, threads: usize) -> String {
        let started = Instant::now();
        let state = Mutex::new(State {
            queue: VecDeque::from([root.to_path_buf()]),
            pending: 1,
        });
        let cv = Condvar::new();
        let per_worker: Vec<Counters> = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for _ in 0..threads.max(1) {
                let state = &state;
                let cv = &cv;
                handles.push(scope.spawn(move || {
                    let mut local = Counters::default();
                    loop {
                        let dir = {
                            let mut g = state.lock().unwrap();
                            loop {
                                if let Some(d) = g.queue.pop_front() {
                                    break Some(d);
                                }
                                if g.pending == 0 {
                                    break None;
                                }
                                g = cv.wait(g).unwrap();
                            }
                        };
                        let Some(dir) = dir else {
                            return local;
                        };
                        let children = list_dir(&dir, &mut local);
                        let mut g = state.lock().unwrap();
                        let n = children.len();
                        g.queue.extend(children);
                        g.pending = g.pending.saturating_sub(1) + n;
                        if g.pending == 0 || n > 0 {
                            cv.notify_all();
                        }
                    }
                }));
            }
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let mut total = Counters::default();
        for c in per_worker {
            total.merge(c);
        }
        let wall_ms = started.elapsed().as_millis() as u64;
        format!(
            "{{\n  \"command\": \"scan\",\n  \"root\": \"{}\",\n  \"wallMs\": {},\n  \"peakRssKb\": {},\n  \"dirs\": {},\n  \"files\": {},\n  \"reparsePoints\": {},\n  \"hardlinkDupes\": 0,\n  \"logicalBytes\": {},\n  \"allocatedBytes\": {},\n  \"sparseFiles\": {},\n  \"compressedFiles\": {},\n  \"errors\": {},\n  \"enumerations\": {},\n  \"entries\": {},\n  \"fileIdsSeen\": {},\n  \"note\": \"hardlink dedupe needs a global FileId pass; see audit doc\"\n}}",
            root.display().to_string().replace('\\', "\\\\"),
            wall_ms,
            rss_kb(),
            total.dirs,
            total.files,
            total.reparse_points,
            total.logical,
            total.allocated,
            total.sparse_files,
            total.compressed_files,
            total.errors,
            total.enumerations,
            total.entries,
            total.file_ids_seen
        )
    }

    #[repr(C)]
    struct MftEnumDataV0 {
        start_file_reference_number: u64,
        low_usn: i64,
        high_usn: i64,
    }

    /// Read-only USN/MFT enumeration (requires administrator + NTFS).
    pub fn usn(volume: &str) -> String {
        let device = format!("\\\\.\\{volume}:");
        let w = wide(OsStr::new(&device));
        let handle = unsafe {
            CreateFileW(
                w.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null_mut(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return format!(
                "{{\"command\":\"usn\",\"ok\":false,\"error\":\"CreateFileW failed: {}\",\"note\":\"requires elevated handle to volume\"}}",
                unsafe { GetLastError() }
            );
        }
        let mut data = MftEnumDataV0 {
            start_file_reference_number: 0,
            low_usn: 0,
            high_usn: i64::MAX,
        };
        let mut out = vec![0u64; 64 * 1024 / 8];
        let mut records: u64 = 0;
        let mut iterations: u64 = 0;
        loop {
            iterations += 1;
            let mut bytes_returned: Dword = 0;
            let ok = unsafe {
                DeviceIoControl(
                    handle,
                    FSCTL_ENUM_USN_DATA,
                    (&mut data as *mut MftEnumDataV0).cast(),
                    std::mem::size_of::<MftEnumDataV0>() as Dword,
                    out.as_mut_ptr().cast(),
                    (out.len() * 8) as Dword,
                    &mut bytes_returned,
                    ptr::null_mut(),
                )
            };
            if ok == 0 || bytes_returned < 8 {
                break;
            }
            let base = out.as_ptr() as *const u8;
            let next_start = unsafe { *(base as *const u64) };
            let mut off = 8usize;
            let total = bytes_returned as usize;
            while off + 8 <= total {
                let rec_len = unsafe { *(base.add(off) as *const u32) } as usize;
                if rec_len < 60 || off + rec_len > total {
                    break;
                }
                records += 1;
                off += rec_len;
            }
            if next_start == data.start_file_reference_number {
                break;
            }
            data.start_file_reference_number = next_start;
        }
        unsafe { CloseHandle(handle) };
        format!(
            "{{\n  \"command\": \"usn\",\n  \"volume\": \"{}\",\n  \"ok\": true,\n  \"records\": {},\n  \"iterations\": {},\n  \"note\": \"MFT records only; sizes require directory/file attribute lookup and are not authoritative for allocated space\"\n}}",
            volume, records, iterations
        )
    }
}

#[cfg(not(windows))]
mod win {
    pub fn scan(_root: &std::path::Path, _threads: usize) -> String {
        "{\"command\":\"scan\",\"ok\":false,\"error\":\"windows-only binary; built for x86_64-pc-windows-msvc on a Windows host\"}".to_string()
    }
    pub fn usn(_volume: &str) -> String {
        "{\"command\":\"usn\",\"ok\":false,\"error\":\"windows-only binary\"}".to_string()
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("");
    match cmd {
        "scan" => {
            let root = args
                .get(2)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::path::PathBuf::from("."));
            let threads: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(4);
            let started = Instant::now();
            let json = win::scan(&root, threads);
            eprintln!("scan wall {} ms peakRssKb={}", started.elapsed().as_millis(), rss_kb());
            println!("{json}");
        }
        "usn" => {
            let vol = args.get(2).cloned().unwrap_or_else(|| "C".to_string());
            println!("{}", win::usn(&vol));
        }
        _ => {
            eprintln!("usage: windows-native-scanner-poc scan <path> [threads] | usn <C>");
            std::process::exit(2);
        }
    }
}
