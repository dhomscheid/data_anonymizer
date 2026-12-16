use std::fs;
use std::path::{Path, PathBuf};

use crate::anonymize::DEFAULT_TERMS;

const APP_DIR: &str = "data_anonymizer";
const TERMS_FILE: &str = "terms.txt";

pub fn load_terms() -> String {
    terms_config_path()
        .and_then(|path| load_terms_from_path(&path))
        .unwrap_or_else(|| DEFAULT_TERMS.to_owned())
}

pub fn save_terms(input: &str) -> Result<(), String> {
    let path = terms_config_path()
        .ok_or_else(|| "Could not determine a configuration directory.".to_owned())?;
    save_terms_to_path(&path, input)
}

fn load_terms_from_path(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|content| content.trim().to_owned())
}

fn save_terms_to_path(path: &Path, input: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "Could not create configuration folder \"{}\": {error}",
                parent.display()
            )
        })?;
    }
    fs::write(path, input.trim()).map_err(|error| {
        format!(
            "Could not write search terms to \"{}\": {error}",
            path.display()
        )
    })
}

fn terms_config_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(|base| PathBuf::from(base).join(APP_DIR).join(TERMS_FILE))
    }

    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join(APP_DIR)
                    .join(TERMS_FILE)
            })
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(config_home) =
            std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty())
        {
            Some(PathBuf::from(config_home).join(APP_DIR).join(TERMS_FILE))
        } else {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| {
                    PathBuf::from(home)
                        .join(".config")
                        .join(APP_DIR)
                        .join(TERMS_FILE)
                })
        }
    }

    #[cfg(not(any(unix, target_os = "windows")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "data_anonymizer_settings_{}_{}_{}",
            std::process::id(),
            nanos,
            name
        ))
    }

    #[test]
    fn saves_and_loads_terms() {
        let path = temp_path("terms.txt");

        save_terms_to_path(&path, "  name, phone\n").unwrap();

        assert_eq!(load_terms_from_path(&path).as_deref(), Some("name, phone"));
        fs::remove_file(&path).ok();
    }

    #[test]
    fn missing_terms_file_returns_none() {
        let path = temp_path("missing.txt");
        assert_eq!(load_terms_from_path(&path), None);
    }
}
