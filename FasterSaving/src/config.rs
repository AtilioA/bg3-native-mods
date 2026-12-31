//! INI settings, kept in sync with `FasterSaving.ini` by a test.

#![forbid(unsafe_code)]

use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Config {
    pub(crate) enabled: bool,
    /// `0` keeps the game's encoder.
    pub(crate) zstd_level: i32,
    pub(crate) instant_fade: bool,
    pub(crate) repack: bool,
    pub(crate) repack_level: i32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            zstd_level: 3,
            instant_fade: true,
            repack: false,
            repack_level: 22,
        }
    }
}

impl Config {
    /// Keeps the default for each missing or invalid setting and lists the invalid ones in `report`.
    pub(crate) fn parse(text: &str, report: &mut String) -> Self {
        let mut cfg = Self::default();
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if line.is_empty() || line.starts_with([';', '#', '[']) {
                continue;
            }
            let (name, value) = line.split_once('=').unwrap_or((line, ""));
            let value = value.trim();
            let ok = match name.trim() {
                "enabled" => set(&mut cfg.enabled, parse_bool(value)),
                "zstd_level" => set(&mut cfg.zstd_level, parse_level(value, -5)),
                "instant_fade" => set(&mut cfg.instant_fade, parse_bool(value)),
                "repack" => set(&mut cfg.repack, parse_bool(value)),
                "repack_level" => set(&mut cfg.repack_level, parse_level(value, 1)),
                _ => false,
            };
            if !ok {
                let _ = writeln!(report, "invalid setting: {line}");
            }
        }
        cfg
    }
}

fn set<T>(field: &mut T, value: Option<T>) -> bool {
    value.map(|value| *field = value).is_some()
}

fn parse_level(value: &str, min: i32) -> Option<i32> {
    value.parse().ok().filter(|level| (min..=22).contains(level))
}

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_values_without_discarding_other_settings() {
        let mut report = String::new();
        let cfg = Config::parse(
            "\u{feff}enabled = 0\r\nzstd_level = -5\r\nrepack_level = 0\r\nrepack\r\n",
            &mut report,
        );
        assert_eq!(
            cfg,
            Config {
                enabled: false,
                zstd_level: -5,
                ..Config::default()
            }
        );
        assert_eq!(report, "invalid setting: repack_level = 0\ninvalid setting: repack\n");
    }

    #[test]
    fn shipped_ini_matches_defaults() {
        let mut report = String::new();
        let cfg = Config::parse(include_str!("../FasterSaving.ini"), &mut report);
        assert_eq!((cfg, report.as_str()), (Config::default(), ""));
    }
}
