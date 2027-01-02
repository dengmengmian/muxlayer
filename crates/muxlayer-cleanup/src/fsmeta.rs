//! Portable file metadata accessors for identity/accounting fields that exist
//! with different APIs on Unix and non-Unix targets.

#[cfg(unix)]
mod imp {
    use std::fs::Metadata;
    use std::os::unix::fs::MetadataExt;

    pub trait MetaExt {
        fn dev(&self) -> u64;
        fn ino(&self) -> u64;
        fn nlink(&self) -> u64;
        fn blocks(&self) -> u64;
        fn mtime(&self) -> i64;
        fn mtime_nsec(&self) -> i64;
        fn ctime_ms(&self) -> i64;
        /// Full nanosecond ctime (Unix). On non-Unix this is the best
        /// available millisecond value scaled, never finer than the source.
        fn ctime_ns(&self) -> i64;
        fn flags(&self) -> u32;
        fn is_dataless(&self) -> bool {
            self.flags() & 0x4000_0000 != 0
        }
    }

    impl MetaExt for Metadata {
        fn dev(&self) -> u64 {
            MetadataExt::dev(self)
        }
        fn ino(&self) -> u64 {
            MetadataExt::ino(self)
        }
        fn nlink(&self) -> u64 {
            MetadataExt::nlink(self)
        }
        fn blocks(&self) -> u64 {
            MetadataExt::blocks(self)
        }
        fn mtime(&self) -> i64 {
            MetadataExt::mtime(self)
        }
        fn mtime_nsec(&self) -> i64 {
            MetadataExt::mtime_nsec(self)
        }
        fn ctime_ms(&self) -> i64 {
            MetadataExt::ctime(self)
                .saturating_mul(1000)
                .saturating_add(MetadataExt::ctime_nsec(self) / 1_000_000)
        }
        fn ctime_ns(&self) -> i64 {
            MetadataExt::ctime(self)
                .saturating_mul(1_000_000_000)
                .saturating_add(MetadataExt::ctime_nsec(self))
        }
        fn flags(&self) -> u32 {
            #[cfg(target_os = "macos")]
            {
                use std::os::macos::fs::MetadataExt as MacMetadataExt;
                MacMetadataExt::st_flags(self)
            }
            #[cfg(not(target_os = "macos"))]
            {
                0
            }
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use std::fs::Metadata;

    pub trait MetaExt {
        fn dev(&self) -> u64;
        fn ino(&self) -> u64;
        fn nlink(&self) -> u64;
        fn blocks(&self) -> u64;
        fn mtime(&self) -> i64;
        fn mtime_nsec(&self) -> i64;
        fn ctime_ms(&self) -> i64;
        /// Full nanosecond ctime (Unix). On non-Unix this is the best
        /// available millisecond value scaled, never finer than the source.
        fn ctime_ns(&self) -> i64;
        fn flags(&self) -> u32;
        fn is_dataless(&self) -> bool {
            false
        }
    }

    impl MetaExt for Metadata {
        // `std::os::windows::fs::MetadataExt` file-index / link-count accessors
        // are still unstable (`windows_by_handle`) as of Rust 1.98, and the
        // trait impl here only receives `&Metadata` (no path/handle). Native
        // Windows identity/allocation is implemented in `platform::win` and
        // wired in at path-based call sites; these defaults remain
        // conservative (no fabricated link count or allocation size).
        fn dev(&self) -> u64 {
            0
        }
        fn ino(&self) -> u64 {
            0
        }
        fn nlink(&self) -> u64 {
            1
        }
        fn blocks(&self) -> u64 {
            0
        }
        fn mtime(&self) -> i64 {
            self.modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        }
        fn mtime_nsec(&self) -> i64 {
            self.modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.subsec_nanos() as i64)
                .unwrap_or(0)
        }
        fn ctime_ms(&self) -> i64 {
            self.mtime().saturating_mul(1000)
        }
        fn ctime_ns(&self) -> i64 {
            self.mtime()
                .saturating_mul(1_000_000_000)
                .saturating_add(self.mtime_nsec())
        }
        fn flags(&self) -> u32 {
            0
        }
    }
}

pub use imp::MetaExt;
