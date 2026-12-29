use std::fs;
use std::path::{Path, PathBuf};

use crate::anonymize::DEFAULT_TERMS;
use crate::word::{DEFAULT_WORD_REPLACEMENT, DEFAULT_WORD_TERMS};

const APP_DIR: &str = "data_anonymizer";
const TERMS_FILE: &str = "terms.txt";
const WORD_TERMS_FILE: &str = "word_terms.txt";
const WORD_REPLACEMENT_FILE: &str = "word_replacement.txt";

pub fn load_terms() -> String {
    config_path(TERMS_FILE)
        .and_then(|path| load_terms_from_path(&path))
        .unwrap_or_else(|| DEFAULT_TERMS.to_owned())
}

pub fn save_terms(input: &str) -> Result<(), String> {
    let path = config_path(TERMS_FILE)
        .ok_or_else(|| "Could not determine a configuration directory.".to_owned())?;
    save_terms_to_path(&path, input)
}

pub fn load_word_terms() -> String {
    config_path(WORD_TERMS_FILE)
        .and_then(|path| load_terms_from_path(&path))
        .filter(|content| !content.is_empty())
        .unwrap_or_else(|| DEFAULT_WORD_TERMS.to_owned())
}

pub fn save_word_terms(input: &str) -> Result<(), String> {
    let path = config_path(WORD_TERMS_FILE)
        .ok_or_else(|| "Could not determine a configuration directory.".to_owned())?;
    save_terms_to_path(&path, input)
}

pub fn load_word_replacement() -> String {
    config_path(WORD_REPLACEMENT_FILE)
        .and_then(|path| load_terms_from_path(&path))
        .unwrap_or_else(|| DEFAULT_WORD_REPLACEMENT.to_owned())
}

pub fn save_word_replacement(input: &str) -> Result<(), String> {
    let path = config_path(WORD_REPLACEMENT_FILE)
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
            "Could not write settings to \"{}\": {error}",
            path.display()
        )
    })
}

fn config_path(file_name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(|base| PathBuf::from(base).join(APP_DIR).join(file_name))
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
                    .join(file_name)
            })
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(config_home) =
            std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty())
        {
            Some(PathBuf::from(config_home).join(APP_DIR).join(file_name))
        } else {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| {
                    PathBuf::from(home)
                        .join(".config")
                        .join(APP_DIR)
                        .join(file_name)
                })
        }
    }

    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = file_name;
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
