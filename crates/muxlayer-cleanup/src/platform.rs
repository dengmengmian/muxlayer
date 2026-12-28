//! Small metadata helpers that expose one cross-platform surface while keeping
//! the verified Unix accounting semantics unchanged.

use std::ffi::OsStr;
use std::fs::Metadata;

#[cfg(unix)]
pub fn os_bytes(s: &OsStr) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes()
}

#[cfg(not(unix))]
pub fn os_bytes(s: &OsStr) -> &[u8] {
    s.as_encoded_bytes()
}

#[cfg(unix)]
pub fn meta_dev(meta: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.dev()
}

#[cfg(not(unix))]
pub fn meta_dev(_meta: &Metadata) -> u64 {
    0
}

#[cfg(unix)]
pub fn meta_ino(meta: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.ino()
}

#[cfg(not(unix))]
pub fn meta_ino(_meta: &Metadata) -> u64 {
    0
}

#[cfg(unix)]
pub fn meta_nlink(meta: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.nlink()
}

#[cfg(not(unix))]
pub fn meta_nlink(_meta: &Metadata) -> u64 {
    1
}

#[cfg(unix)]
pub fn meta_blocks(meta: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks()
}

#[cfg(not(unix))]
pub fn meta_blocks(meta: &Metadata) -> u64 {
    use std::os::windows::fs::MetadataExt;
    meta.file_size().saturating_add(511) / 512
}

#[cfg(unix)]
pub fn meta_mtime_ms(meta: &Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt;
    meta.mtime()
        .saturating_mul(1000)
        .saturating_add(meta.mtime_nsec() / 1_000_000)
}

#[cfg(not(unix))]
pub fn meta_mtime_ms(meta: &Metadata) -> i64 {
    use std::os::windows::fs::MetadataExt;
    // FILETIME: 100ns ticks since 1601-01-01; convert to Unix milliseconds.
    const EPOCH_DIFF_MS: i64 = 11_644_473_600_000;
    ((meta.last_write_time() / 10_000) as i64).saturating_sub(EPOCH_DIFF_MS)
}
