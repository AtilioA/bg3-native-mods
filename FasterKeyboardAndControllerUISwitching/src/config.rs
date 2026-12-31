//! Optional configuration file (`FasterKeyboardAndControllerUISwitching.toml`) next to the DLL.

#![forbid(unsafe_code)]

use std::{fs, path::Path};

/// User-configurable mod options. Missing files or keys use defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Pre-parse the inactive interface's style XML on a low-priority background thread once idle.
    pub preparse_other_mode: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            preparse_other_mode: true,
        }
    }
}

impl Config {
    /// Loads options from `path`, falling back to defaults if the file is absent or unreadable.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path).map_or_else(|_| Self::default(), |text| Self::parse(&text))
    }

    /// Parses simple `key = value` lines (ignoring `#` comments and `[section]` headers).
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut config = Self::default();
        for raw in text.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if key.trim().eq_ignore_ascii_case("preparse_other_mode")
                && let Some(enabled) = parse_bool(value.trim())
            {
                config.preparse_other_mode = enabled;
            }
        }
        config
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    if value.eq_ignore_ascii_case("true") || value == "1" {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") || value == "0" {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn defaults_and_overrides_work() {
        assert!(Config::default().preparse_other_mode);
        assert!(Config::parse("").preparse_other_mode);
        assert!(!Config::parse("# comment\npreparse_other_mode = false\n").preparse_other_mode);
        assert!(!Config::parse("[options]\npreparse_other_mode=0 # disable\n").preparse_other_mode);
        assert!(Config::parse("preparse_other_mode = 1\n").preparse_other_mode);
        assert!(Config::parse("preparse_other_mode = invalid\n").preparse_other_mode);
    }
}
