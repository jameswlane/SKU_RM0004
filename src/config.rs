//! Settings from `/etc/pirack.toml`. Every field is optional.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::{panel::MAX_QUIET, screens::Page};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// I2C bus the display is on.
    pub i2c_device: PathBuf,
    /// Rotate the picture 180 degrees.
    pub flip: bool,
    /// Pages to cycle through, in order.
    pub pages: Vec<Page>,
    /// How long each page stays up.
    pub page_seconds: u64,
    /// How often metrics are read.
    pub refresh_seconds: u64,
    /// Mount points to watch. The storage page shows three, the overview the first.
    pub disks: Vec<PathBuf>,
    pub fahrenheit: bool,
    pub alerts: Alerts,
    pub button: Button,
}

/// Levels at which a value turns red and raises the alert page.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Alerts {
    /// Always in Celsius.
    pub temperature: f32,
    pub memory_percent: f32,
    pub disk_percent: f32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Button {
    /// Whether the button opens the power menu.
    pub enabled: bool,
    pub gpio_chip: PathBuf,
    pub gpio_line: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            i2c_device: "/dev/i2c-1".into(),
            flip: false,
            pages: Page::ALL.to_vec(),
            page_seconds: 8,
            refresh_seconds: 2,
            disks: vec!["/".into()],
            fahrenheit: false,
            alerts: Alerts::default(),
            button: Button::default(),
        }
    }
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            temperature: 75.0,
            memory_percent: 90.0,
            disk_percent: 90.0,
        }
    }
}

impl Default for Button {
    fn default() -> Self {
        Self {
            enabled: true,
            gpio_chip: "/dev/gpiochip0".into(),
            gpio_line: 4,
        }
    }
}

impl Config {
    /// Reads `path`, or returns the defaults if it does not exist.
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).with_context(|| format!("in {}", path.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text)?;
        ensure!(
            !config.pages.is_empty(),
            "`pages` must list at least one page"
        );
        ensure!(config.page_seconds > 0, "`page_seconds` must be at least 1");
        ensure!(
            // The display must hear from us more often than its five-second timeout.
            (1..=MAX_QUIET.as_secs()).contains(&config.refresh_seconds),
            "`refresh_seconds` must be from 1 to {}",
            MAX_QUIET.as_secs()
        );
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_config_matches_the_defaults() {
        let shipped = Config::parse(include_str!("../deploy/pirack.toml")).unwrap();
        assert_eq!(shipped, Config::default());
    }

    #[test]
    fn partial_files_keep_other_defaults() {
        let config = Config::parse("pages = [\"network\"]\n[alerts]\ntemperature = 60").unwrap();
        assert_eq!(config.pages, [Page::Network]);
        assert_eq!(config.alerts.temperature, 60.0);
        assert_eq!(config.alerts.disk_percent, 90.0);
    }

    #[test]
    fn rejects_mistakes() {
        for bad in [
            "pages = []",
            "page_seconds = 0",
            "refresh_seconds = 0",
            "refresh_seconds = 4",
            "pages = [\"weather\"]",
            "colour = 1",
            "[button]\nenabled = 2",
        ] {
            assert!(Config::parse(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn missing_file_means_defaults() {
        let config = Config::load(Path::new("/nonexistent/pirack.toml")).unwrap();
        assert_eq!(config, Config::default());
    }
}
