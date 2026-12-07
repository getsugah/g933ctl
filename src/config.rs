//! User settings, saved in ~/.config/g933ctl/config.json and re-applied whenever the headset
//! turns on (the headset forgets some settings when powered off).

use crate::audio::{MicFx, Surround};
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
    /// Virtual 7.1 surround (PipeWire).
    pub surround: Surround,
    /// Microphone processing (PipeWire).
    pub mic: MicFx,
    /// User-saved equalizer presets.
    pub eq_presets: Vec<EqPreset>,
    /// Named profiles, optionally switched on automatically when a game runs.
    pub profiles: Vec<Profile>,
    pub auto_profiles: bool,
    /// Audio visualizer on the LEDs (LIGHTSYNC-like).
    pub viz: crate::viz::VizConfig,
    /// Profile in use (None = the default settings).
    pub active_profile: Option<String>,
    /// The default settings, kept while a profile is active.
    pub base: Option<Settings>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct EqPreset {
    pub name: String,
    pub gains: Vec<i8>,
}

/// The headset settings a profile switches.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub sidetone: Option<u8>,
    pub eq: Option<Vec<i8>>,
    pub eq_preset: Option<String>,
    pub lights: BTreeMap<String, Light>,
    pub surround: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    /// Process names that activate this profile (matched case-insensitively against
    /// /proc/<pid>/comm and the executable's file name).
    pub processes: Vec<String>,
    pub settings: Settings,
}

impl Config {
    pub fn settings(&self) -> Settings {
        Settings {
            sidetone: self.sidetone,
            eq: self.eq.clone(),
            eq_preset: self.eq_preset.clone(),
            lights: self.lights.clone(),
            surround: self.surround.enabled,
        }
    }

    pub fn set_settings(&mut self, s: &Settings) {
        if s.sidetone.is_some() {
            self.sidetone = s.sidetone;
        }
        if s.eq.is_some() {
            self.eq = s.eq.clone();
            self.eq_preset = s.eq_preset.clone();
        }
        for (k, l) in &s.lights {
            self.lights.insert(k.clone(), *l);
        }
        self.surround.enabled = s.surround;
    }
}

/// Ready-made G-key actions: (label, command). Commands starting with '@' are handled by
/// g933ctl itself.
pub const GKEY_ACTIONS: &[(&str, &str)] = &[
    ("Aucune", ""),
    ("Lecture / pause", "playerctl play-pause"),
    ("Piste suivante", "playerctl next"),
    ("Piste précédente", "playerctl previous"),
    ("Couper / rétablir le micro", "wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle"),
    ("Volume +5 %", "wpctl set-volume -l 1.5 @DEFAULT_AUDIO_SINK@ 5%+"),
    ("Volume −5 %", "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-"),
    ("Surround 7.1 on/off", "@surround"),
    ("Profil suivant", "@profile-next"),
    ("Préréglage EQ suivant", "@eq-next"),
    ("Éclairage on/off", "@lights"),
];

/// Names of the running processes (comm + executable file name), lowercase.
pub fn running_processes() -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let Ok(dir) = std::fs::read_dir("/proc") else { return out };
    for e in dir.flatten() {
        let name = e.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Ok(c) = std::fs::read_to_string(e.path().join("comm")) {
            out.insert(c.trim().to_lowercase());
        }
        // Wine/Proton games: the .exe shows up in cmdline
        if let Ok(cmd) = std::fs::read(e.path().join("cmdline")) {
            if let Some(first) = cmd.split(|&b| b == 0).next() {
                let s = String::from_utf8_lossy(first).replace('\\', "/");
                if let Some(base) = s.rsplit('/').next() {
                    if !base.is_empty() {
                        out.insert(base.to_lowercase());
                    }
                }
            }
        }
    }
    out
}

impl Profile {
    pub fn matches(&self, running: &std::collections::HashSet<String>) -> bool {
        self.processes.iter().map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).any(|p| running.contains(&p))
    }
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
