use std::path::{Path, PathBuf};

pub const TYPSASTRA_APP_IDENTIFIER: &str = "com.typsastra.editor";

/// Resolves Typsastra's local data directory (where installed Hunspell dictionaries live).
/// Checks `TYPSASTRA_DATA_DIR` first, then matches Tauri v2's `app_local_data_dir()` layout.
pub fn default_typsastra_data_dir() -> Option<PathBuf> {
    if let Some(override_dir) = std::env::var_os("TYPSASTRA_DATA_DIR") {
        let path = PathBuf::from(override_dir);
        if !path.as_os_str().is_empty() {
            return Some(path);
        }
    }
    #[cfg(windows)]
    {
        return std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|base| base.join(TYPSASTRA_APP_IDENTIFIER));
    }
    #[cfg(target_os = "macos")]
    {
        return std::env::var_os("HOME").map(PathBuf::from).map(|home| {
            home.join("Library")
                .join("Application Support")
                .join(TYPSASTRA_APP_IDENTIFIER)
        });
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            let path = PathBuf::from(xdg);
            if !path.as_os_str().is_empty() {
                return Some(path.join(TYPSASTRA_APP_IDENTIFIER));
            }
        }
        return std::env::var_os("HOME").map(PathBuf::from).map(|home| {
            home.join(".local")
                .join("share")
                .join(TYPSASTRA_APP_IDENTIFIER)
        });
    }
}

/// Resolves Typsastra's config directory (where `settings.json`, `user_dict.txt`, and
/// global `terminology.txt` live). Checks `TYPSASTRA_CONFIG_DIR` first, then matches
/// Tauri v2's `app_config_dir()` layout.
pub fn default_typsastra_config_dir() -> Option<PathBuf> {
    if let Some(override_dir) = std::env::var_os("TYPSASTRA_CONFIG_DIR") {
        let path = PathBuf::from(override_dir);
        if !path.as_os_str().is_empty() {
            return Some(path);
        }
    }
    #[cfg(windows)]
    {
        return std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|base| base.join(TYPSASTRA_APP_IDENTIFIER));
    }
    #[cfg(target_os = "macos")]
    {
        return std::env::var_os("HOME").map(PathBuf::from).map(|home| {
            home.join("Library")
                .join("Application Support")
                .join(TYPSASTRA_APP_IDENTIFIER)
        });
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            let path = PathBuf::from(xdg);
            if !path.as_os_str().is_empty() {
                return Some(path.join(TYPSASTRA_APP_IDENTIFIER));
            }
        }
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".config").join(TYPSASTRA_APP_IDENTIFIER));
    }
}

/// Finds the enclosing Typsastra workspace root (containing `.typsastra/`),
/// falling back to `start` (or its parent directory if `start` is a file).
pub fn resolve_workspace_root(start: &Path) -> Option<PathBuf> {
    let base = if start.is_file() {
        start.parent()?
    } else {
        start
    };
    for ancestor in base.ancestors() {
        if ancestor.join(".typsastra").is_dir() {
            return Some(ancestor.to_path_buf());
        }
    }
    base.is_dir().then(|| base.to_path_buf())
}
