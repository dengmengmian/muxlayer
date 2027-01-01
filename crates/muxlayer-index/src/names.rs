//! Native name encoding for the index.
//!
//! Names are stored as opaque bytes that round-trip the platform's native
//! representation: raw bytes on Unix (supports non-UTF-8 names) and UTF-16LE
//! on Windows (supports full Unicode/long paths). Display strings are derived
//! from these bytes and are never used as execution identity.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

pub fn encode_name(name: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        name.as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = name.encode_wide().collect();
        let mut out = Vec::with_capacity(wide.len() * 2);
        for u in wide {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }
    #[cfg(not(any(unix, windows)))]
    {
        name.to_string_lossy().as_bytes().to_vec()
    }
}

pub fn decode_name(raw: &[u8]) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(raw.to_vec())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        OsString::from_wide(&units)
    }
    #[cfg(not(any(unix, windows)))]
    {
        OsString::from(String::from_utf8_lossy(raw).into_owned())
    }
}

pub fn display_name(raw: &[u8]) -> String {
    decode_name(raw).to_string_lossy().into_owned()
}

pub fn encode_path(path: &std::path::Path) -> Vec<u8> {
    encode_name(path.as_os_str())
}

pub fn decode_path(raw: &[u8]) -> PathBuf {
    PathBuf::from(decode_name(raw))
}

/// Stable FNV-1a hash used for scope fingerprints.
pub fn fnv1a_hex(parts: &[&[u8]]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in *part {
            hash ^= *byte as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}
