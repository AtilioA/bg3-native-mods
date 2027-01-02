//! Minimal INI configuration parser kept in sync with the shipped `.ini` file via unit test.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::path::Path;

/// Parsed mod settings.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Config {
    pub(crate) enabled: bool,
    /// Packs mod textures in 2D by default; set to false to use 1D merging only.
    pub(crate) compact_merging: bool,
    /// Names of hook groups to leave out.
    pub(crate) off: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            compact_merging: true,
            off: Vec::new(),
        }
    }
}

impl Config {
    /// Reads the `.ini` file at `path`; missing files keep defaults and malformed lines are recorded in `report`.
    pub(crate) fn read(path: &Path, report: &mut String) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        Self::parse(&text, report)
    }

    pub(crate) fn parse(text: &str, report: &mut String) -> Self {
        let mut cfg = Self::default();
        for line in text
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with([';', '#', '[']))
        {
            let (name, value) = line.split_once('=').map_or((line, ""), |(k, v)| (k.trim(), v.trim()));
            match (name, value) {
                ("enabled", "true" | "1") => cfg.enabled = true,
                ("enabled", "false" | "0") => cfg.enabled = false,
                ("compact_merging", "true" | "1") => cfg.compact_merging = true,
                ("compact_merging", "false" | "0") => cfg.compact_merging = false,
                ("off", names) => {
                    cfg.off = names
                        .split(',')
                        .map(|name| name.trim().to_owned())
                        .filter(|name| !name.is_empty())
                        .collect();
                }
                _ => {
                    let _ = writeln!(report, "unknown line: {line}");
                }
            }
        }
        cfg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_and_reports_invalid_lines() {
        let mut report = String::new();
        let cfg = Config::parse(
            "\u{feff}[general]\r\nenabled = false\r\ncompact_merging = false\r\noff = a, b\r\nbogus = 1\r\n",
            &mut report,
        );
        assert!(!cfg.enabled);
        assert!(!cfg.compact_merging);
        assert_eq!(cfg.off, ["a", "b"]);
        assert_eq!(report, "unknown line: bogus = 1\n");
    }

    #[test]
    fn shipped_ini_matches_defaults() {
        let text = include_str!(concat!("../", env!("CARGO_PKG_NAME"), ".ini"));
        let mut report = String::new();
        assert_eq!(Config::parse(text, &mut report), Config::default());
        assert_eq!(report, "");
        assert_eq!(text.lines().filter(|l| l.starts_with("enabled = ")).count(), 1);
        assert_eq!(text.lines().filter(|l| l.starts_with("compact_merging = ")).count(), 1);
    }
}
