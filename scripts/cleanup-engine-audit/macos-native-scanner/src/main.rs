//! Independent read-only macOS traversal PoC for the R9 audit.
//!
//! Implements four extractors with identical counting semantics:
//!   - std-serial:    read_dir + lstat (`std::fs::symlink_metadata`) per entry
//!   - std-parallel:  same, bounded worker pool over directories
//!   - bulk-serial:   getattrlistbulk(2) with a 256 KiB buffer
//!   - bulk-parallel: getattrlistbulk(2) + bounded worker pool
//!
//! Semantics match `muxlayer-cleanup` accounting: symlinks are counted and
//! contribute 0 bytes; regular files contribute allocated size (st_blocks*512
//! equivalent) + logical length; multi-link files are deduplicated globally by
//! (dev, ino). It never follows symlinks, never writes, never reads file
//! contents, never crosses filesystem boundaries, and disables dataless file
//! materialization via setiopolicy_np.

use std::collections::{HashMap, VecDeque};
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Instant;

use serde_json::json;

const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
const ATTR_CMN_NAME: u32 = 0x0000_0001;
const ATTR_CMN_DEVID: u32 = 0x0000_0002;
const ATTR_CMN_OBJTYPE: u32 = 0x0000_0008;
const ATTR_CMN_MODTIME: u32 = 0x0000_0400;
const ATTR_CMN_FILEID: u32 = 0x0200_0000;
const ATTR_FILE_LINKCOUNT: u32 = 0x0000_0001;
const ATTR_FILE_ALLOCSIZE: u32 = 0x0000_0004;
const ATTR_FILE_DATALENGTH: u32 = 0x0000_0200;
const ATTR_BIT_MAP_COUNT: u16 = 5;
const VREG: u32 = 1;
const VDIR: u32 = 2;
const VLNK: u32 = 5;
const HEADER_LEN: usize = 24;

extern "C" {
    fn setiopolicy_np(iotype: libc::c_int, scope: libc::c_int, policy: libc::c_int) -> libc::c_int;
}

const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: libc::c_int = 3;
const IOPOL_SCOPE_PROCESS: libc::c_int = 0;
const IOPOL_MATERIALIZE_DATALESS_FILES_OFF: libc::c_int = 1;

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

#[repr(align(8))]
struct AlignedBuf([u8; 256 * 1024]);

#[derive(Default)]
struct Counters {
    dirs: u64,
    files: u64,
    hardlink_dupes: u64,
    symlinks: u64,
    other: u64,
    logical: u64,
    allocated: u64,
    errors: u64,
    dirs_enumerated: u64,
    metadata_calls: u64,
    bulk_calls: u64,
    /// (dev, ino, logical, allocated) for every multi-link regular file seen.
    hardlink_records: Vec<(u64, u64, u64, u64)>,
}

impl Counters {
    fn merge(&mut self, o: Counters) {
        self.dirs += o.dirs;
        self.files += o.files;
        self.hardlink_dupes += o.hardlink_dupes;
        self.symlinks += o.symlinks;
        self.other += o.other;
        self.logical += o.logical;
        self.allocated += o.allocated;
        self.errors += o.errors;
        self.dirs_enumerated += o.dirs_enumerated;
        self.metadata_calls += o.metadata_calls;
        self.bulk_calls += o.bulk_calls;
        if !o.hardlink_records.is_empty() {
            if self.hardlink_records.is_empty() {
                self.hardlink_records = o.hardlink_records;
            } else {
                self.hardlink_records.extend(o.hardlink_records);
            }
        }
    }

    fn add_regular(&mut self, dev: u64, ino: u64, nlink: u64, size: u64, alloc: u64) {
        if nlink > 1 {
            self.hardlink_records.push((dev, ino, size, alloc));
        }
        self.files += 1;
        self.logical = self.logical.saturating_add(size);
        self.allocated = self.allocated.saturating_add(alloc);
    }

    /// Deduplicate multi-link files globally by (dev, ino): only the first
    /// occurrence contributes files/logical/allocated (muxlayer semantics).
    fn finalize(mut self) -> Self {
        if !self.hardlink_records.is_empty() {
            let mut seen: HashMap<(u64, u64), ()> =
                HashMap::with_capacity(self.hardlink_records.len());
            for (dev, ino, size, alloc) in self.hardlink_records.drain(..) {
                if seen.insert((dev, ino), ()).is_some() {
                    self.hardlink_dupes += 1;
                    self.files = self.files.saturating_sub(1);
                    self.logical = self.logical.saturating_sub(size);
                    self.allocated = self.allocated.saturating_sub(alloc);
                }
            }
        }
        self
    }
}

fn rusage_cpu_ms() -> (f64, f64) {
    unsafe {
        let mut ru: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut ru) == 0 {
            let u = ru.ru_utime.tv_sec as f64 * 1000.0 + ru.ru_utime.tv_usec as f64 / 1000.0;
            let s = ru.ru_stime.tv_sec as f64 * 1000.0 + ru.ru_stime.tv_usec as f64 / 1000.0;
            return (u, s);
        }
    }
    (0.0, 0.0)
}

fn rusage_rss_kb() -> i64 {
    unsafe {
        let mut ru: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut ru) == 0 {
            ru.ru_maxrss / 1024
        } else {
            -1
        }
    }
}

fn enumerate_std_dir(dir: &Path, root_dev: u64, c: &mut Counters) -> Vec<PathBuf> {
    let mut children = Vec::new();
    c.dirs_enumerated += 1;
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => {
            c.errors += 1;
            return children;
        }
    };
    for entry in rd {
        let Ok(entry) = entry else {
            c.errors += 1;
            continue;
        };
        let p = entry.path();
        c.metadata_calls += 1;
        let meta = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(_) => {
                c.errors += 1;
                continue;
            }
        };
        if meta.dev() != root_dev {
            continue;
        }
        let ft = meta.file_type();
        if ft.is_symlink() {
            c.symlinks += 1;
        } else if ft.is_dir() {
            c.dirs += 1;
            children.push(p);
        } else if ft.is_file() {
            c.add_regular(
                meta.dev(),
                meta.ino(),
                meta.nlink(),
                meta.len(),
                meta.blocks().saturating_mul(512),
            );
        } else {
            c.other += 1;
        }
    }
    children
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

/// Returns Err(errno) for unsupported bulk enumeration on this directory.
fn enumerate_bulk_dir(
    dir: &Path,
    root_dev: u64,
    buf: &mut AlignedBuf,
    c: &mut Counters,
) -> Result<Vec<PathBuf>, i32> {
    let mut children = Vec::new();
    let c_path = CString::new(dir.as_os_str().as_bytes()).map_err(|_| libc::EINVAL)?;
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        c.errors += 1;
        return Ok(children);
    }
    c.dirs_enumerated += 1;
    let mut attrs = AttrList {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: ATTR_CMN_RETURNED_ATTRS
            | ATTR_CMN_NAME
            | ATTR_CMN_DEVID
            | ATTR_CMN_OBJTYPE
            | ATTR_CMN_MODTIME
            | ATTR_CMN_FILEID,
        volattr: 0,
        dirattr: 0,
        fileattr: ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE | ATTR_FILE_DATALENGTH,
        forkattr: 0,
    };
    let mut unsupported_err: Option<i32> = None;
    loop {
        let count = unsafe {
            c.bulk_calls += 1;
            libc::getattrlistbulk(
                fd,
                (&mut attrs as *mut AttrList).cast(),
                buf.0.as_mut_ptr().cast(),
                buf.0.len(),
                0,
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
                unsupported_err = Some(err);
                break;
            }
            c.errors += 1;
            break;
        }
        if count == 0 {
            break;
        }
        let mut off = 0usize;
        for _ in 0..count {
            let Some(len) = u32_at(&buf.0, off).map(|v| v as usize) else {
                c.errors += 1;
                break;
            };
            if len < HEADER_LEN || off + len > buf.0.len() {
                c.errors += 1;
                break;
            }
            parse_bulk_entry(&buf.0[off..off + len], dir, root_dev, &mut children, c);
            off += len;
        }
    }
    unsafe { libc::close(fd) };
    if let Some(err) = unsupported_err {
        return Err(err);
    }
    Ok(children)
}

fn parse_bulk_entry(
    e: &[u8],
    dir: &Path,
    root_dev: u64,
    children: &mut Vec<PathBuf>,
    c: &mut Counters,
) {
    let Some(common) = u32_at(e, 4) else {
        c.errors += 1;
        return;
    };
    let Some(file_bits) = u32_at(e, 16) else {
        c.errors += 1;
        return;
    };
    let mut pos = HEADER_LEN;
    let mut name: Option<(&[u8], bool)> = None;
    if common & ATTR_CMN_NAME != 0 {
        let (Some(off), Some(len)) = (i32_at(e, pos), u32_at(e, pos + 4)) else {
            c.errors += 1;
            return;
        };
        let start = (pos as isize + off as isize) as usize;
        let end = start.saturating_add(len as usize);
        if start >= e.len() || end > e.len() || len == 0 {
            c.errors += 1;
            return;
        }
        let raw = &e[start..end];
        name = Some((raw, raw.last() == Some(&0)));
        pos += 8;
    }
    let mut dev = 0u64;
    if common & ATTR_CMN_DEVID != 0 {
        let Some(v) = i32_at(e, pos) else {
            c.errors += 1;
            return;
        };
        dev = v as i64 as u64;
        pos += 4;
    }
    let mut objtype = 0u32;
    if common & ATTR_CMN_OBJTYPE != 0 {
        let Some(v) = u32_at(e, pos) else {
            c.errors += 1;
            return;
        };
        objtype = v;
        pos += 4;
    }
    if common & ATTR_CMN_MODTIME != 0 {
        pos += 16;
    }
    let mut ino = 0u64;
    if common & ATTR_CMN_FILEID != 0 {
        let Some(v) = u64_at(e, pos) else {
            c.errors += 1;
            return;
        };
        ino = v;
        pos += 8;
    }
    if pos > e.len() {
        c.errors += 1;
        return;
    }
    let mut nlink = 1u64;
    let mut alloc = 0u64;
    let mut logical = 0u64;
    if file_bits & ATTR_FILE_LINKCOUNT != 0 {
        let Some(v) = u32_at(e, pos) else {
            c.errors += 1;
            return;
        };
        nlink = v as u64;
        pos += 4;
    }
    if file_bits & ATTR_FILE_ALLOCSIZE != 0 {
        let Some(v) = i64_at(e, pos) else {
            c.errors += 1;
            return;
        };
        alloc = v.max(0) as u64;
        pos += 8;
    }
    if file_bits & ATTR_FILE_DATALENGTH != 0 {
        let Some(v) = u64_at(e, pos) else {
            c.errors += 1;
            return;
        };
        logical = v;
        pos += 8;
    }
    if dev != root_dev {
        return;
    }
    let name_bytes = name.map(|(raw, has_nul)| {
        if has_nul {
            &raw[..raw.len() - 1]
        } else {
            raw
        }
    });
    match objtype {
        VDIR => {
            if let Some(nb) = name_bytes {
                if nb != b"." && nb != b".." {
                    children.push(dir.join(std::ffi::OsStr::from_bytes(nb)));
                }
            }
            c.dirs += 1;
        }
        VREG => c.add_regular(dev, ino, nlink, logical, alloc),
        VLNK => c.symlinks += 1,
        _ => c.other += 1,
    }
}

fn process_dir(dir: &Path, root_dev: u64, use_bulk: bool, buf: &mut AlignedBuf) -> (Counters, Vec<PathBuf>) {
    let mut local = Counters::default();
    let children = if use_bulk {
        match enumerate_bulk_dir(dir, root_dev, buf, &mut local) {
            Ok(children) => children,
            Err(_) => enumerate_std_dir(dir, root_dev, &mut local),
        }
    } else {
        enumerate_std_dir(dir, root_dev, &mut local)
    };
    (local, children)
}

fn scan_serial(root: &Path, use_bulk: bool) -> Counters {
    let Ok(root_meta) = fs::symlink_metadata(root) else {
        return Counters {
            errors: 1,
            ..Default::default()
        };
    };
    let root_dev = root_meta.dev();
    let mut total = Counters::default();
    let mut queue: VecDeque<PathBuf> = VecDeque::new();
    queue.push_back(root.to_path_buf());
    let mut buf = Box::new(AlignedBuf([0u8; 256 * 1024]));
    while let Some(dir) = queue.pop_front() {
        let (c, children) = process_dir(&dir, root_dev, use_bulk, &mut buf);
        total.merge(c);
        queue.extend(children);
    }
    total.finalize()
}

struct SharedQueue {
    queue: VecDeque<PathBuf>,
    pending: usize,
}

fn scan_parallel(root: &Path, threads: usize, use_bulk: bool) -> Counters {
    let Ok(root_meta) = fs::symlink_metadata(root) else {
        return Counters {
            errors: 1,
            ..Default::default()
        };
    };
    let root_dev = root_meta.dev();
    let state = Mutex::new(SharedQueue {
        queue: VecDeque::from([root.to_path_buf()]),
        pending: 1,
    });
    let cv = Condvar::new();
    let per_worker: Vec<Counters> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..threads {
            let state = &state;
            let cv = &cv;
            handles.push(scope.spawn(move || {
                let mut local_total = Counters::default();
                let mut buf = Box::new(AlignedBuf([0u8; 256 * 1024]));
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
                        return local_total;
                    };
                    let (c, children) = process_dir(&dir, root_dev, use_bulk, &mut buf);
                    local_total.merge(c);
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
    total.finalize()
}

fn main() {
    unsafe {
        setiopolicy_np(
            IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
            IOPOL_SCOPE_PROCESS,
            IOPOL_MATERIALIZE_DATALESS_FILES_OFF,
        );
    }
    let args: Vec<String> = std::env::args().collect();
    let mut imp = "bulk-serial".to_string();
    let mut root = PathBuf::from(".");
    let mut threads = 4usize;
    let mut out: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--impl" if i + 1 < args.len() => {
                imp = args[i + 1].clone();
                i += 2;
            }
            "--root" if i + 1 < args.len() => {
                root = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--threads" if i + 1 < args.len() => {
                threads = args[i + 1].parse().unwrap_or(4).max(1);
                i += 2;
            }
            "--json" if i + 1 < args.len() => {
                out = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            _ => i += 1,
        }
    }
    let (cpu_u0, cpu_s0) = rusage_cpu_ms();
    let started = Instant::now();
    let (result, mode) = match imp.as_str() {
        "std-serial" => (scan_serial(&root, false), "serial"),
        "bulk-serial" => (scan_serial(&root, true), "serial"),
        "std-parallel" => (scan_parallel(&root, threads, false), "parallel"),
        "bulk-parallel" => (scan_parallel(&root, threads, true), "parallel"),
        other => {
            eprintln!("unknown impl {other}");
            std::process::exit(2);
        }
    };
    let wall_ms = started.elapsed().as_millis() as u64;
    let (cpu_u1, cpu_s1) = rusage_cpu_ms();
    let value = json!({
        "impl": imp,
        "mode": mode,
        "root": root,
        "threads": if mode == "parallel" { threads } else { 1 },
        "wallMs": wall_ms,
        "cpuUserMs": (cpu_u1 - cpu_u0).round(),
        "cpuSysMs": (cpu_s1 - cpu_s0).round(),
        "peakRssKb": rusage_rss_kb(),
        "dirs": result.dirs,
        "dirsEnumerated": result.dirs_enumerated,
        "files": result.files,
        "hardlinkDupes": result.hardlink_dupes,
        "symlinks": result.symlinks,
        "other": result.other,
        "logicalBytes": result.logical,
        "allocatedBytes": result.allocated,
        "errors": result.errors,
        "metadataCalls": result.metadata_calls,
        "bulkCalls": result.bulk_calls,
    });
    let text = serde_json::to_string_pretty(&value).unwrap();
    if let Some(p) = out {
        let _ = std::fs::write(p, &text);
    }
    println!("{text}");
}
