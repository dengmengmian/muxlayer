//! Small shared helpers for the R3–R6 cleanup modules.

use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Stable 64-bit FNV-1a hash rendered as 16 lowercase hex chars.
pub fn fnv1a_hex(parts: &[&str]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            hash ^= 0xffu64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        for b in part.as_bytes() {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    format!("{hash:016x}")
}

/// True when `name` looks like a reverse-DNS identifier (`com.example.app`).
pub fn is_reverse_dns(name: &str) -> bool {
    if name.len() < 4 || name.len() > 200 {
        return false;
    }
    let mut parts = 0;
    for part in name.split('.') {
        if part.is_empty() {
            return false;
        }
        parts += 1;
        if !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return false;
        }
    }
    parts >= 2
}

/// Lowercase, ASCII-alphanumeric slug separated by single dashes.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for c in name.to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Lowercase alphanumeric-only form (used for loose name matching).
pub fn compact_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_dns_and_slugs() {
        assert!(is_reverse_dns("com.example.app"));
        assert!(is_reverse_dns("group.com.example.shared"));
        assert!(is_reverse_dns("io.github.clash-verge-rev.clash-verge-rev"));
        assert!(!is_reverse_dns("com"));
        assert!(!is_reverse_dns("com..app"));
        assert!(!is_reverse_dns("com.example app"));
        assert!(!is_reverse_dns("../etc"));
        assert_eq!(slugify("Google Chrome"), "google-chrome");
        assert_eq!(slugify("Clash Verge!"), "clash-verge");
        assert_eq!(slugify("  --X-- "), "x");
        assert_eq!(compact_name("My App 2"), "myapp2");
        assert_eq!(fnv1a_hex(&["a", "b"]), fnv1a_hex(&["a", "b"]));
        assert_ne!(fnv1a_hex(&["a", "b"]), fnv1a_hex(&["ab"]));
    }
}
