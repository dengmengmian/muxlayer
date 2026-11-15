use std::path::Path;

pub struct FileFacts {
    pub fingerprint: String,
    pub inode: Option<String>,
    pub len: Option<i64>,
}

pub fn file_facts(path: &Path) -> FileFacts {
    let Ok(meta) = std::fs::metadata(path) else {
        return FileFacts {
            fingerprint: "missing".into(),
            inode: None,
            len: None,
        };
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|time| time.as_nanos())
        .unwrap_or(0);
    let inode = inode_of(&meta);
    FileFacts {
        fingerprint: format!("{inode}:{}:{modified}", meta.len()),
        inode: Some(inode.to_string()),
        len: Some(meta.len() as i64),
    }
}

fn inode_of(meta: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        std::os::unix::fs::MetadataExt::ino(meta)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}

pub fn canonical(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}
