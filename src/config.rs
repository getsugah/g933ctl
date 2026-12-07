//! User settings, saved in ~/.config/g933ctl/config.json and re-applied whenever the headset
//! turns on (the headset forgets some settings when powered off).

use crate::g933::Light;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// None = leave the headset's own value.
    pub sidetone: Option<u8>,
    pub eq: Option<Vec<i8>>,
    /// Name of the selected preset (display only).
    pub eq_preset: Option<String>,
    /// Lighting per zone key ("logo", "strips").
    pub lights: BTreeMap<String, Light>,
    pub gkeys: GKeys,
    /// Keep running in the background when the window is closed (needed for G-key actions).
    pub background: bool,
    /// Desktop notification below this battery percentage (0 = off).
    pub low_battery: u8,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GKeys {
    /// Send G-key presses to g933ctl instead of the headset's default behaviour.
    pub divert: bool,
    /// Shell command run on each key (G1, G2, G3).
    pub commands: Vec<String>,
}

pub fn dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("g933ctl")
}

pub fn path() -> PathBuf {
    dir().join("config.json")
}

impl Config {
    pub fn load() -> Self {
        let mut c: Config =
            std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Config { low_battery: 15, ..Default::default() });
        c.gkeys.commands.resize(3, String::new());
        c
    }

    pub fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(dir())?;
        let tmp = path().with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap())?;
        std::fs::rename(tmp, path())
    }
}

/// Built-in equalizer presets (10 bands: 32 Hz … 16 kHz, dB).
pub const PRESETS: &[(&str, [i8; 10])] = &[
    ("Plat", [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
    ("Basses+", [6, 5, 4, 2, 0, 0, 0, 0, 0, 0]),
    ("FPS", [-4, -3, -2, 0, 1, 3, 5, 5, 3, 0]),
    ("Musique", [4, 3, 2, 1, 1, 2, 1, 0, 0, 0]),
    ("Films", [5, 4, 2, 0, 0, 1, 2, 3, 2, 1]),
    ("Voix", [-3, -2, -1, 1, 3, 4, 4, 2, 0, -1]),
];
