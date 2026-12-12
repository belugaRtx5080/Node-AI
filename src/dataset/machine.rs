//! Stable per-machine identity.
//!
//! The identifier is derived from the operating system when possible and is
//! stored outside the portable data directory, so moving `nodeai_data/` to
//! another computer does not relabel existing events.

use std::env;
use std::fs;
use std::io::Read;
use std::path::PathBuf;

use crate::dataset::model::exact_hash;

fn clean_id(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(24)
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn read_trimmed(path: &str) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn config_dir() -> Option<PathBuf> {
    if let Ok(dir) = env::var("XDG_CONFIG_HOME") {
        if !dir.trim().is_empty() {
            return Some(PathBuf::from(dir).join("nodeai"));
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return Some(PathBuf::from(home).join(".config").join("nodeai"));
        }
    }
    if let Ok(app_data) = env::var("APPDATA") {
        if !app_data.trim().is_empty() {
            return Some(PathBuf::from(app_data).join("NodeAI"));
        }
    }
    None
}

fn random_hex() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut file) = fs::File::open("/dev/urandom") {
        if file.read_exact(&mut bytes).is_ok() {
            return exact_hash(&[&hex(&bytes)]);
        }
    }
    let seed = format!(
        "{}:{}:{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
        env::var("HOSTNAME").unwrap_or_default()
    );
    exact_hash(&[&seed])
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Return a short, stable machine tag such as `m-4f2a91c0d3e5`.
pub fn machine_id() -> String {
    if let Ok(explicit) = env::var("NODEAI_MACHINE_ID") {
        if let Some(id) = clean_id(&explicit) {
            return id;
        }
    }

    for path in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Some(raw) = read_trimmed(path) {
            let digest = exact_hash(&["machine", &raw]);
            return format!("m-{}", &digest[..12]);
        }
    }

    if let Some(dir) = config_dir() {
        let path = dir.join("machine_id");
        if let Some(stored) = read_trimmed(path.to_string_lossy().as_ref()) {
            if let Some(id) = clean_id(&stored) {
                return id;
            }
        }
        let generated = format!("m-{}", &random_hex()[..12]);
        if fs::create_dir_all(&dir).is_ok() {
            let _ = fs::write(&path, format!("{generated}\n"));
        }
        return generated;
    }

    format!("m-{}", &random_hex()[..12])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_short_and_safe() {
        let id = machine_id();
        assert!(!id.is_empty());
        assert!(id.len() <= 24);
        assert!(id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'));
    }

    #[test]
    fn explicit_override_is_sanitized() {
        let cleaned = clean_id(" test machine! ").unwrap();
        assert_eq!(cleaned, "testmachine");
    }
}
