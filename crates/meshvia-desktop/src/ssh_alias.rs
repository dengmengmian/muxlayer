//! Managed OpenSSH configuration for MeshVia terminal aliases.
//!
//! The GUI and the system `ssh` client must agree on the target user, the
//! identity file and the host-key trust record. This module renders a
//! MeshVia-owned config file (never the user's own hosts) and installs one
//! `Include` line at the top of `~/.ssh/config`, with an explicit marker so the
//! change can be found and removed again.
//!
//! Host keys are looked up under the MeshVia device label (`meshvia-<hex>`),
//! not the overlay IP. An address change therefore keeps the same trust
//! decision, while a different device id fails closed.

use std::path::{Path, PathBuf};

use meshvia_connect::identity::DeviceId;

pub const INCLUDE_BEGIN: &str = "# >>> MeshVia managed SSH include >>>";
pub const INCLUDE_END: &str = "# <<< MeshVia managed SSH include <<<";

#[derive(Debug, Clone)]
pub struct SshAliasEntry {
    pub alias: String,
    pub address: String,
    pub username: String,
    pub key_path: PathBuf,
    pub host_key_label: String,
    pub algorithms: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SshAliasConfig {
    home: PathBuf,
    known_hosts: PathBuf,
}

fn permission_error(path: &Path, error: std::io::Error) -> String {
    format!("{}: {error}", path.display())
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(permission_error(path, error)),
    }
}

/// Resolve a symlink so a dotfiles-managed `~/.ssh/config` keeps pointing at
/// its real file instead of being replaced by a regular file.
fn write_target(path: &Path) -> Result<PathBuf, String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            std::fs::canonicalize(path).map_err(|error| permission_error(path, error))
        }
        Ok(_) => Ok(path.to_path_buf()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(error) => Err(permission_error(path, error)),
    }
}

fn atomic_write(path: &Path, contents: &str, mode: u32) -> Result<(), String> {
    let target = write_target(path)?;
    let parent = target
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", target.display()))?;
    std::fs::create_dir_all(parent).map_err(|error| permission_error(parent, error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    let temporary = target.with_extension(format!("meshvia-tmp-{}", std::process::id()));
    std::fs::write(&temporary, contents).map_err(|error| permission_error(&temporary, error))?;
    #[cfg(not(unix))]
    let _ = mode;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode))
            .map_err(|error| permission_error(&temporary, error))?;
    }
    std::fs::rename(&temporary, &target).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        permission_error(&target, error)
    })
}

fn existing_mode(path: &Path, fallback: u32) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(path) {
            return metadata.permissions().mode() & 0o777;
        }
    }
    let _ = path;
    fallback
}

fn has_include_block(contents: &str) -> bool {
    contents.contains(INCLUDE_BEGIN) && contents.contains(INCLUDE_END)
}

fn strip_include_block(contents: &str) -> String {
    let mut kept = Vec::new();
    let mut inside = false;
    for line in contents.lines() {
        if line.trim() == INCLUDE_BEGIN {
            inside = true;
            continue;
        }
        if line.trim() == INCLUDE_END {
            inside = false;
            continue;
        }
        if !inside {
            kept.push(line);
        }
    }
    let mut result = kept.join("\n");
    if !result.is_empty() && !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

fn with_include_block(contents: &str) -> String {
    let block = format!("{INCLUDE_BEGIN}\nInclude ~/.ssh/meshvia/config\n{INCLUDE_END}\n");
    let stripped = strip_include_block(contents);
    if stripped.is_empty() {
        block
    } else {
        format!("{block}{stripped}")
    }
}

fn glob_matches(pattern: &str, value: &str) -> bool {
    // OpenSSH host patterns support `*` and `?`; case-insensitive on macOS.
    let pattern = pattern.to_ascii_lowercase();
    let value = value.to_ascii_lowercase();
    let (mut p, mut v) = (0usize, 0usize);
    let (mut star, mut matched) = (None, 0usize);
    let pbytes = pattern.as_bytes();
    let vbytes = value.as_bytes();
    while v < vbytes.len() {
        if p < pbytes.len() && (pbytes[p] == b'?' || pbytes[p] == vbytes[v]) {
            p += 1;
            v += 1;
        } else if p < pbytes.len() && pbytes[p] == b'*' {
            star = Some(p);
            matched = v;
            p += 1;
        } else if let Some(star_at) = star {
            p = star_at + 1;
            matched += 1;
            v = matched;
        } else {
            return false;
        }
    }
    while p < pbytes.len() && pbytes[p] == b'*' {
        p += 1;
    }
    p == pbytes.len()
}

fn config_host_patterns(contents: &str) -> Vec<String> {
    let mut patterns = Vec::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (keyword, rest) = match line
            .split_once(|character: char| character.is_whitespace() || character == '=')
        {
            Some((keyword, rest)) => (keyword, rest.trim_start_matches([' ', '\t', '='])),
            None => (line, ""),
        };
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        for pattern in rest.split_whitespace() {
            let pattern = pattern.trim_start_matches('!');
            if pattern.is_empty() || pattern == "*" {
                // A global `Host *` is not an alias collision; our Host block
                // is prepended so its values win first-match semantics.
                continue;
            }
            patterns.push(pattern.to_owned());
        }
    }
    patterns
}

fn slug(display_name: &str) -> Option<String> {
    let mut result = String::new();
    let mut last_hyphen = false;
    for character in display_name.chars() {
        let character = character.to_ascii_lowercase();
        if character.is_ascii_alphanumeric() {
            if result.len() >= 24 {
                break;
            }
            result.push(character);
            last_hyphen = false;
        } else if !result.is_empty() && !last_hyphen {
            result.push('-');
            last_hyphen = true;
        }
    }
    while result.ends_with('-') {
        result.pop();
    }
    if result.is_empty() {
        None
    } else {
        Some(result)
    }
}

fn quote(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

impl SshAliasConfig {
    pub fn new(home: impl Into<PathBuf>, known_hosts: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            known_hosts: known_hosts.into(),
        }
    }

    pub fn from_env(known_hosts: impl Into<PathBuf>) -> Option<Self> {
        std::env::var_os("HOME").map(|home| Self::new(PathBuf::from(home), known_hosts))
    }

    pub fn config_dir(&self) -> PathBuf {
        self.home.join(".ssh").join("meshvia")
    }

    pub fn config_path(&self) -> PathBuf {
        self.config_dir().join("config")
    }

    pub fn user_config_path(&self) -> PathBuf {
        self.home.join(".ssh").join("config")
    }

    pub fn known_hosts(&self) -> &Path {
        &self.known_hosts
    }

    pub fn include_installed(&self) -> bool {
        read_optional(&self.user_config_path())
            .map(|contents| {
                contents
                    .map(|contents| has_include_block(&contents))
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    }

    /// Install the `Include` line. Returns true when the file changed. The
    /// block is prepended so MeshVia's host-specific options win OpenSSH's
    /// first-obtained-value rules even when the user has a `Host *` block.
    pub fn install_include(&self) -> Result<bool, String> {
        let path = self.user_config_path();
        let existing = read_optional(&path)?.unwrap_or_default();
        if has_include_block(&existing) {
            return Ok(false);
        }
        let mode = existing_mode(&path, 0o600);
        atomic_write(&path, &with_include_block(&existing), mode)?;
        Ok(true)
    }

    /// Remove only the MeshVia include block; every other line is untouched.
    pub fn remove_include(&self) -> Result<bool, String> {
        let path = self.user_config_path();
        let Some(existing) = read_optional(&path)? else {
            return Ok(false);
        };
        if !has_include_block(&existing) {
            return Ok(false);
        }
        let mode = existing_mode(&path, 0o600);
        atomic_write(&path, &strip_include_block(&existing), mode)?;
        Ok(true)
    }

    pub fn choose_alias(&self, display_name: &str, device: DeviceId) -> String {
        let existing = read_optional(&self.user_config_path())
            .ok()
            .flatten()
            .unwrap_or_default();
        let patterns = config_host_patterns(&existing);
        let base = if !display_name.is_ascii() {
            // A mixed-script name would otherwise collapse to a short ASCII
            // fragment such as `mac`, which is both ambiguous and likely to
            // collide with another device.
            format!("device-{}", &device.to_hex()[..8])
        } else {
            slug(display_name).unwrap_or_else(|| format!("device-{}", &device.to_hex()[..8]))
        };
        let candidate = format!("{base}.meshvia");
        if !patterns
            .iter()
            .any(|pattern| glob_matches(pattern, &candidate))
        {
            return candidate;
        }
        let fallback = format!("{base}-{}.meshvia", &device.to_hex()[..8]);
        if !patterns
            .iter()
            .any(|pattern| glob_matches(pattern, &fallback))
        {
            return fallback;
        }
        format!("{}-{}.meshvia", base, &device.to_hex()[..16])
    }

    /// Rewrite the managed alias file. `include_required` reflects persisted
    /// user intent; it never installs the Include line by itself, because that
    /// changes the user's own config and requires explicit consent.
    pub fn sync(&self, entries: &[SshAliasEntry], include_required: bool) -> Result<bool, String> {
        let rendered = render_config(entries, &self.known_hosts);
        let path = self.config_path();
        let previous = read_optional(&path)?.unwrap_or_default();
        let mut changed = false;
        if previous != rendered {
            atomic_write(&path, &rendered, 0o600)?;
            changed = true;
        }
        if !include_required {
            changed |= self.remove_include()?;
        }
        Ok(changed)
    }
}

pub fn render_config(entries: &[SshAliasEntry], known_hosts: &Path) -> String {
    let mut output = String::from(
        "# Generated by MeshVia. Do not edit; this file is rewritten when devices change.\n",
    );
    let mut entries: Vec<&SshAliasEntry> = entries.iter().collect();
    entries.sort_by(|left, right| left.alias.cmp(&right.alias));
    for entry in entries {
        let algorithms = if entry.algorithms.is_empty() {
            "ssh-ed25519".to_owned()
        } else {
            entry.algorithms.join(",")
        };
        output.push_str(&format!(
            "\nHost {}\n\
             \x20   HostName {}\n\
             \x20   Port 22\n\
             \x20   User {}\n\
             \x20   IdentityFile {}\n\
             \x20   IdentitiesOnly yes\n\
             \x20   IdentityAgent none\n\
             \x20   StrictHostKeyChecking yes\n\
             \x20   UserKnownHostsFile {}\n\
             \x20   GlobalKnownHostsFile /dev/null\n\
             \x20   HostKeyAlias {}\n\
             \x20   HostKeyAlgorithms {}\n\
             \x20   CheckHostIP no\n\
             \x20   PasswordAuthentication no\n\
             \x20   KbdInteractiveAuthentication no\n\
             \x20   ConnectTimeout 10\n\
             \x20   ServerAliveInterval 30\n\
             \x20   ServerAliveCountMax 3\n",
            entry.alias,
            entry.address,
            entry.username,
            quote(&entry.key_path.display().to_string()),
            quote(&known_hosts.display().to_string()),
            entry.host_key_label,
            algorithms,
        ));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_connect::identity::DeviceIdentity;

    fn temp_home(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "meshvia-ssh-alias-{tag}-{}-{}",
            std::process::id(),
            meshvia_connect::wire::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".ssh")).unwrap();
        root
    }

    fn config(home: &Path) -> SshAliasConfig {
        SshAliasConfig::new(
            home,
            home.join("Library/Application Support/MeshVia/desktop/ssh_known_hosts"),
        )
    }

    #[test]
    fn alias_avoids_existing_specific_hosts() {
        let home = temp_home("conflict");
        let device = DeviceIdentity::generate().device_id();
        std::fs::write(
            home.join(".ssh/config"),
            "Host alice.meshvia\n    User root\n",
        )
        .unwrap();
        let alias = config(&home).choose_alias("Alice", device);
        assert_ne!(alias, "alice.meshvia");
        assert!(alias.starts_with("alice-"));
        assert!(alias.ends_with(".meshvia"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn non_ascii_display_name_gets_stable_device_alias() {
        let home = temp_home("nonascii");
        let device = DeviceIdentity::generate().device_id();
        let alias = config(&home).choose_alias("家里的 Mac", device);
        assert_eq!(alias, format!("device-{}.meshvia", &device.to_hex()[..8]));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn include_is_prepended_once_and_removed_without_touching_user_config() {
        let home = temp_home("include");
        let alias = config(&home);
        let original =
            "Host *\n    ServerAliveInterval 60\n\nHost workstation\n    HostName 203.0.113.10\n";
        std::fs::write(alias.user_config_path(), original).unwrap();

        assert!(alias.install_include().unwrap());
        assert!(!alias.install_include().unwrap());
        let installed = std::fs::read_to_string(alias.user_config_path()).unwrap();
        assert!(installed.starts_with(INCLUDE_BEGIN));
        assert_eq!(installed.matches(INCLUDE_BEGIN).count(), 1);
        assert!(installed.contains(original));

        assert!(alias.remove_include().unwrap());
        let restored = std::fs::read_to_string(alias.user_config_path()).unwrap();
        assert_eq!(restored, original);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn rendered_config_binds_the_device_label_and_never_allows_password() {
        let home = temp_home("render");
        let device = DeviceIdentity::generate().device_id();
        let entry = SshAliasEntry {
            alias: "home-mac.meshvia".to_owned(),
            address: "10.213.77.193".to_owned(),
            username: "alice".to_owned(),
            key_path: PathBuf::from("/Users/me/Library/Application Support/MeshVia/ssh/id"),
            host_key_label: format!("meshvia-{}", device.to_hex()),
            algorithms: vec!["ssh-ed25519".to_owned()],
        };
        let rendered = render_config(&[entry], &home.join("known hosts"));
        assert!(rendered.contains("Host home-mac.meshvia"));
        assert!(rendered.contains("HostKeyAlias meshvia-"));
        assert!(rendered.contains("StrictHostKeyChecking yes"));
        assert!(rendered.contains("PasswordAuthentication no"));
        assert!(rendered.contains("KbdInteractiveAuthentication no"));
        assert!(rendered.contains("HostKeyAlgorithms ssh-ed25519"));
        assert!(rendered.contains("GlobalKnownHostsFile /dev/null"));
        assert!(rendered.contains("UserKnownHostsFile \"/"));
        assert!(rendered
            .contains("IdentityFile \"/Users/me/Library/Application Support/MeshVia/ssh/id\""));
        let _ = std::fs::remove_dir_all(home);
    }

    #[cfg(unix)]
    #[test]
    fn managed_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let home = temp_home("mode");
        let alias = config(&home);
        let entry = SshAliasEntry {
            alias: "home-mac.meshvia".to_owned(),
            address: "10.213.77.193".to_owned(),
            username: "alice".to_owned(),
            key_path: home.join("key"),
            host_key_label: "meshvia-test".to_owned(),
            algorithms: vec!["ssh-ed25519".to_owned()],
        };
        alias.sync(&[entry], true).unwrap();
        assert!(alias.install_include().unwrap());
        for path in [alias.config_path(), alias.user_config_path()] {
            let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn wildcard_hosts_still_trigger_a_fallback_alias() {
        let home = temp_home("wildcard");
        let device = DeviceIdentity::generate().device_id();
        std::fs::write(home.join(".ssh/config"), "Host *.meshvia\n    User root\n").unwrap();
        let alias = config(&home).choose_alias("Alice", device);
        assert!(alias.starts_with("alice-"));
        let _ = std::fs::remove_dir_all(home);
    }
}
