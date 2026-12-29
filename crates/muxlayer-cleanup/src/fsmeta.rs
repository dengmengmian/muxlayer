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
    }

    impl MetaExt for Metadata {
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
            self.len().div_ceil(512)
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
    }
}

pub use imp::MetaExt;
