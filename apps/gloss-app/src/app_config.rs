//! Lightweight application-level configuration (`app_config.json`) for remembering the last vault folder.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Application-level configuration persisted in the OS user data directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Most recently opened PDF vault folder, if any.
    #[serde(default)]
    pub last_vault_dir: Option<PathBuf>,
}

/// Returns the default OS-specific directory for storing `app_config.json`.
#[must_use]
pub fn default_app_config_dir() -> PathBuf {
    default_app_config_dir_with_env(|k| std::env::var_os(k))
}

/// Resolves the default OS-specific directory for storing `app_config.json` using `env_lookup`.
#[must_use]
pub fn default_app_config_dir_with_env<F>(env_lookup: F) -> PathBuf
where
    F: Fn(&str) -> Option<OsString>,
{
    default_app_config_dir_for_platform(
        cfg!(target_os = "windows"),
        cfg!(target_os = "macos"),
        env_lookup,
    )
}

/// Resolves the app config directory for an explicit platform configuration (testable across OSes).
#[must_use]
pub fn default_app_config_dir_for_platform<F>(
    is_windows: bool,
    is_macos: bool,
    env_lookup: F,
) -> PathBuf
where
    F: Fn(&str) -> Option<OsString>,
{
    if is_windows {
        if let Some(local_app_data) = env_lookup("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(local_app_data).join("glossgraph");
        }
        if let Some(user_profile) = env_lookup("USERPROFILE").filter(|v| !v.is_empty()) {
            return PathBuf::from(user_profile)
                .join(".local")
                .join("share")
                .join("glossgraph");
        }
    } else if is_macos {
        if let Some(home) = env_lookup("HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("glossgraph");
        }
    }

    if let Some(xdg) = env_lookup("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("glossgraph");
    }
    if let Some(local_app_data) = env_lookup("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(local_app_data).join("glossgraph");
    }
    if let Some(home) = env_lookup("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("glossgraph");
    }
    if let Some(user_profile) = env_lookup("USERPROFILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(user_profile)
            .join(".local")
            .join("share")
            .join("glossgraph");
    }

    PathBuf::from("glossgraph-data")
}

/// Returns the path to `app_config.json` inside `config_dir`.
#[must_use]
pub fn app_config_path(config_dir: &Path) -> PathBuf {
    config_dir.join("app_config.json")
}

/// Returns the self-contained workspace data directory `<vault_dir>/.glossgraph`.
#[must_use]
pub fn vault_data_dir(vault_dir: &Path) -> PathBuf {
    vault_dir.join(".glossgraph")
}

/// Loads [`AppConfig`] from `config_dir/app_config.json`, falling back to defaults if missing or invalid.
#[must_use]
pub fn load_app_config(config_dir: &Path) -> AppConfig {
    let path = app_config_path(config_dir);
    let Ok(raw) = fs::read_to_string(path) else {
        return AppConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Saves [`AppConfig`] to `config_dir/app_config.json`, creating `config_dir` if necessary.
pub fn save_app_config(config_dir: &Path, config: &AppConfig) -> io::Result<()> {
    fs::create_dir_all(config_dir)?;
    let serialized = serde_json::to_string_pretty(config)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    fs::write(app_config_path(config_dir), serialized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gloss_core::DocumentId;

    #[test]
    fn resolves_platform_config_dirs() {
        let win = default_app_config_dir_for_platform(true, false, |k| match k {
            "LOCALAPPDATA" => Some(OsString::from(r"C:\Users\alice\AppData\Local")),
            _ => None,
        });
        assert_eq!(
            win,
            PathBuf::from(r"C:\Users\alice\AppData\Local").join("glossgraph")
        );

        let mac = default_app_config_dir_for_platform(false, true, |k| match k {
            "HOME" => Some(OsString::from("/Users/alice")),
            _ => None,
        });
        assert_eq!(
            mac,
            PathBuf::from("/Users/alice/Library/Application Support/glossgraph")
        );

        let linux_xdg = default_app_config_dir_for_platform(false, false, |k| match k {
            "XDG_DATA_HOME" => Some(OsString::from("/xdg/data")),
            "HOME" => Some(OsString::from("/home/alice")),
            _ => None,
        });
        assert_eq!(linux_xdg, PathBuf::from("/xdg/data/glossgraph"));

        let linux_home = default_app_config_dir_for_platform(false, false, |k| match k {
            "HOME" => Some(OsString::from("/home/alice")),
            _ => None,
        });
        assert_eq!(
            linux_home,
            PathBuf::from("/home/alice/.local/share/glossgraph")
        );
    }

    #[test]
    fn saves_and_loads_app_config_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "gloss-app-config-{}-{}",
            std::process::id(),
            DocumentId::new()
        ));
        assert_eq!(load_app_config(&dir), AppConfig::default());

        let cfg = AppConfig {
            last_vault_dir: Some(PathBuf::from("/tmp/my-pdf-vault")),
        };
        save_app_config(&dir, &cfg).unwrap();
        assert_eq!(load_app_config(&dir), cfg);

        let _ = fs::remove_dir_all(&dir);
    }
}
