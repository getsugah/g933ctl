//! High-level G933 / G935 headset API on top of HID++ 2.0.

use crate::hidpp::{self, Device, Error, Message, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const PIDS: &[u16] = &[0x0a5b, 0x0a87];

pub const F_NAME: u16 = 0x0005;
pub const F_LED: u16 = 0x8070;
pub const F_GKEY: u16 = 0x8010;
pub const F_EQ: u16 = 0x8310;
pub const F_SIDETONE: u16 = 0x8300;
pub const F_ADC: u16 = 0x1f20;

pub fn model_name(pid: u16) -> &'static str {
    match pid {
        0x0a87 => "G935",
        _ => "G933",
    }
}

// ── Battery ────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq)]
pub struct Battery {
    pub millivolts: u16,
    pub percent: u8,
    pub charging: bool,
}

/// Li-ion curve for the G633/G933 cell (HeadsetControl calibration), linear in between.
const CURVE: &[(u16, u8)] = &[(4100, 100), (3950, 80), (3850, 60), (3750, 40), (3650, 20), (3500, 10), (3300, 5), (3150, 0)];

pub fn voltage_to_percent(mv: u16) -> u8 {
    if mv >= CURVE[0].0 {
        return 100;
    }
    for w in CURVE.windows(2) {
        let ((vh, ph), (vl, pl)) = (w[0], w[1]);
        if mv >= vl {
            let t = (mv - vl) as f32 / (vh - vl) as f32;
            return (pl as f32 + t * (ph - pl) as f32).round() as u8;
        }
    }
    0
}

impl Battery {
    /// Decode a 0x1F20 reply or event: voltage (BE mV), flags (bit1 = charging).
    pub fn decode(p: &[u8]) -> Option<Self> {
        let mv = u16::from_be_bytes([p[0], p[1]]);
        if mv == 0 {
            return None;
        }
        Some(Self { millivolts: mv, percent: voltage_to_percent(mv), charging: p[2] & 0x02 != 0 })
    }
}

// ── Equalizer ─────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, Serialize)]
pub struct EqInfo {
    pub bands: Vec<u16>,
    pub min_db: i8,
    pub max_db: i8,
}

// ── Lighting ──────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum EffectKind {
    Off,
    Static,
    Breathe,
    Cycle,
}

impl EffectKind {
    pub const ALL: [EffectKind; 4] = [EffectKind::Off, EffectKind::Static, EffectKind::Breathe, EffectKind::Cycle];
    fn from_id(id: u16) -> Option<Self> {
        Some(match id {
            0x00 => Self::Off,
            0x01 => Self::Static,
            0x0a => Self::Breathe,
            0x03 | 0x15 => Self::Cycle,
            _ => return None,
        })
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Éteint",
            Self::Static => "Fixe",
            Self::Breathe => "Respiration",
            Self::Cycle => "Arc-en-ciel",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "off" | "eteint" => Self::Off,
            "static" | "fixe" => Self::Static,
            "breathe" | "respiration" => Self::Breathe,
            "cycle" | "rainbow" => Self::Cycle,
            _ => return None,
        })
    }
}

/// One lighting setting for a zone.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub effect: EffectKind,
    /// 0xRRGGBB (static, breathe).
    pub color: u32,
    /// Cycle period in milliseconds (breathe, cycle).
    pub period_ms: u16,
    /// Brightness 1..=100 (breathe, cycle).
    pub intensity: u8,
}

impl Default for Light {
    fn default() -> Self {
        Self { effect: EffectKind::Breathe, color: 0x00b6ff, period_ms: 4000, intensity: 100 }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Zone {
    pub index: u8,
    pub location: u16,
    /// Effect index (in this zone's list) for each supported kind.
    pub effects: Vec<(EffectKind, u8)>,
}

impl Zone {
    pub fn label(&self) -> &'static str {
        match self.location {
            1 => "Bandes latérales",
            2 => "Logo G",
            3 => "Côté gauche",
            4 => "Côté droit",
            _ => "Zone",
        }
    }
    pub fn key(&self) -> String {
        match self.location {
            1 => "strips".into(),
            2 => "logo".into(),
            l => format!("zone{l}"),
        }
    }
}

// ── Headset ───────────────────────────────────────────────────────────

pub struct Headset {
    pub dev: Device,
    pub pid: u16,
    idx_name: Option<u8>,
    idx_led: Option<u8>,
    idx_gkey: Option<u8>,
    idx_eq: Option<u8>,
    idx_sidetone: Option<u8>,
    idx_adc: Option<u8>,
    pub zones: Vec<Zone>,
    pub eq: Option<EqInfo>,
    pub gkey_count: u8,
    probed: bool,
}

/// What a headset event means.
#[derive(Debug)]
pub enum Event {
    Battery(Battery),
    /// Bitmask of the G-keys currently held (bit 0 = G1).
    GKeys(u16),
    Other(Message),
}

impl Headset {
    pub fn find() -> Option<(PathBuf, u16)> {
        hidpp::find(PIDS)
    }

    /// Open the dongle and resolve feature indexes (works with the headset off).
    pub fn open(path: &std::path::Path, pid: u16) -> Result<Self> {
        let mut dev = Device::open(path)?;
        let mut idx = |id| dev.feature_index(id);
        Ok(Self {
            idx_name: idx(F_NAME)?,
            idx_led: idx(F_LED)?,
            idx_gkey: idx(F_GKEY)?,
            idx_eq: idx(F_EQ)?,
            idx_sidetone: idx(F_SIDETONE)?,
            idx_adc: idx(F_ADC)?,
            dev,
            pid,
            zones: Vec::new(),
            eq: None,
            gkey_count: 0,
            probed: false,
        })
    }

    fn idx(i: Option<u8>, id: u16) -> Result<u8> {
        i.ok_or(Error::Unsupported(id))
    }

    pub fn name(&mut self) -> Result<String> {
        let f = Self::idx(self.idx_name, F_NAME)?;
        let len = self.dev.request(f, 0, &[])?[0] as usize;
        let mut s = Vec::new();
        while s.len() < len {
            let r = self.dev.request(f, 1, &[s.len() as u8])?;
            s.extend_from_slice(&r[..(len - s.len()).min(16)]);
        }
        Ok(String::from_utf8_lossy(&s).trim_end_matches('\0').to_string())
    }

    /// Read zone/effect/EQ capabilities from the headset (needs it powered on). Cached.
    pub fn probe(&mut self) -> Result<()> {
        if self.probed {
            return Ok(());
        }
        if let Some(f) = self.idx_led {
            let count = self.dev.request(f, 0, &[])?[0];
            let mut zones = Vec::new();
            for z in 0..count {
                let r = self.dev.request(f, 1, &[z, 0xff, 0])?;
                // reply: zone, location (2 bytes, high byte echoed 0xff on the G933), effect count
                let location = r[2] as u16;
                let mut effects = Vec::new();
                for e in 0..r[3] {
                    let r = self.dev.request(f, 2, &[z, e, 0])?;
                    if let Some(k) = EffectKind::from_id(u16::from_be_bytes([r[2], r[3]])) {
                        if !effects.iter().any(|(kk, _)| *kk == k) {
                            effects.push((k, e));
                        }
                    }
                }
                zones.push(Zone { index: z, location, effects });
            }
            self.zones = zones;
        }
        if let Some(f) = self.idx_eq {
            let r = self.dev.request(f, 0, &[])?;
            let (count, range) = (r[0] as usize, r[1] as i8);
            let min_db = if r[3] == 0 { -range } else { r[3] as i8 };
            let max_db = if r[4] == 0 { range } else { r[4] as i8 };
            let mut bands = Vec::new();
            while bands.len() < count {
                let r = self.dev.request(f, 1, &[bands.len() as u8])?;
                for b in 0..7 {
                    if bands.len() >= count {
                        break;
                    }
                    bands.push(u16::from_be_bytes([r[1 + 2 * b], r[2 + 2 * b]]));
                }
            }
            self.eq = Some(EqInfo { bands, min_db, max_db });
        }
        if let Some(f) = self.idx_gkey {
            self.gkey_count = self.dev.request(f, 0, &[])?[0];
        }
        self.probed = true;
        Ok(())
    }

    pub fn battery(&mut self) -> Result<Option<Battery>> {
        let f = Self::idx(self.idx_adc, F_ADC)?;
        Ok(Battery::decode(&self.dev.request(f, 0, &[])?))
    }

    pub fn sidetone(&mut self) -> Result<u8> {
        let f = Self::idx(self.idx_sidetone, F_SIDETONE)?;
        Ok(self.dev.request(f, 0, &[])?[0])
    }

    pub fn set_sidetone(&mut self, level: u8) -> Result<()> {
        let f = Self::idx(self.idx_sidetone, F_SIDETONE)?;
        self.dev.request(f, 1, &[level.min(100)])?;
        Ok(())
    }

    pub fn eq_gains(&mut self) -> Result<Vec<i8>> {
        let f = Self::idx(self.idx_eq, F_EQ)?;
        self.probe()?;
        let n = self.eq.as_ref().map_or(0, |e| e.bands.len());
        let r = self.dev.request(f, 2, &[0])?;
        Ok(r[..n].iter().map(|&b| b as i8).collect())
    }

    pub fn set_eq_gains(&mut self, gains: &[i8]) -> Result<()> {
        let f = Self::idx(self.idx_eq, F_EQ)?;
        self.probe()?;
        let info = self.eq.clone().unwrap_or_default();
        // First byte, measured with the headset's mic: 0x00 = apply only, 0x01 = apply and
        // store, 0x02 = store only (no audible effect). fn2 reads back the stored gains only.
        let mut p = vec![0x01];
        for i in 0..info.bands.len() {
            p.push(gains.get(i).copied().unwrap_or(0).clamp(info.min_db, info.max_db) as u8);
        }
        self.dev.request(f, 3, &p)?;
        Ok(())
    }

    pub fn light(&mut self, zone: u8) -> Result<Light> {
        let f = Self::idx(self.idx_led, F_LED)?;
        self.probe()?;
        let r = self.dev.request(f, 14, &[zone])?;
        let z = self.zones.iter().find(|z| z.index == zone);
        let effect = z.and_then(|z| z.effects.iter().find(|(_, i)| *i == r[1])).map_or(EffectKind::Off, |(k, _)| *k);
        let p = &r[2..12];
        let rgb = |p: &[u8]| u32::from_be_bytes([0, p[0], p[1], p[2]]);
        let d = Light::default();
        Ok(match effect {
            EffectKind::Off => Light { effect, ..d },
            EffectKind::Static => Light { effect, color: rgb(p), ..d },
            EffectKind::Breathe => {
                Light { effect, color: rgb(p), period_ms: u16::from_be_bytes([p[3], p[4]]), intensity: p[6].max(1) }
            }
            EffectKind::Cycle => Light { effect, period_ms: u16::from_be_bytes([p[5], p[6]]), intensity: p[7].max(1), ..d },
        })
    }

    pub fn set_light(&mut self, zone: u8, l: &Light) -> Result<()> {
        let (f, p) = self.light_payload(zone, l)?;
        self.dev.request(f, 3, &p)?;
        Ok(())
    }

    /// Same as `set_light` but does not wait for the headset's reply (for fast animations:
    /// a wireless round-trip takes ~60 ms). The reply comes back later as an event.
    pub fn set_light_nowait(&mut self, zone: u8, l: &Light) -> Result<()> {
        let (f, p) = self.light_payload(zone, l)?;
        self.dev.send(f, 3, &p)
    }

    fn light_payload(&mut self, zone: u8, l: &Light) -> Result<(u8, [u8; 13])> {
        let f = Self::idx(self.idx_led, F_LED)?;
        self.probe()?;
        let z = self.zones.iter().find(|z| z.index == zone).ok_or(Error::Protocol(3))?;
        let eidx = z.effects.iter().find(|(k, _)| *k == l.effect).ok_or(Error::Protocol(3))?.1;
        let mut p = [0u8; 13];
        p[0] = zone;
        p[1] = eidx;
        let c = l.color.to_be_bytes();
        let per = l.period_ms.to_be_bytes();
        let q = &mut p[2..12];
        match l.effect {
            EffectKind::Off => {}
            EffectKind::Static => q[..3].copy_from_slice(&c[1..]),
            EffectKind::Breathe => {
                q[..3].copy_from_slice(&c[1..]);
                q[3..5].copy_from_slice(&per);
                q[6] = l.intensity.clamp(1, 100);
            }
            EffectKind::Cycle => {
                q[5..7].copy_from_slice(&per);
                q[7] = l.intensity.clamp(1, 100);
            }
        }
        Ok((f, p))
    }

    /// LED feature index (to recognise late replies / errors of `set_light_nowait`).
    pub fn led_index(&self) -> Option<u8> {
        self.idx_led
    }

    /// Divert G-keys to software (true) or let the headset handle them (false).
    pub fn divert_gkeys(&mut self, on: bool) -> Result<()> {
        let f = Self::idx(self.idx_gkey, F_GKEY)?;
        self.dev.request(f, 2, &[on as u8])?;
        Ok(())
    }

    /// Wait for events and decode them.
    pub fn events(&mut self, timeout: std::time::Duration) -> Result<Vec<Event>> {
        let msgs = self.dev.poll_events(timeout)?;
        Ok(msgs
            .into_iter()
            .map(|m| {
                if Some(m.feature) == self.idx_adc && m.swid == 0 {
                    if let Some(b) = Battery::decode(&m.params) {
                        return Event::Battery(b);
                    }
                }
                if Some(m.feature) == self.idx_gkey && m.swid == 0 {
                    return Event::GKeys(u16::from_le_bytes([m.params[0], m.params[1]]));
                }
                Event::Other(m)
            })
            .collect())
    }
}

/// True when the error means "dongle present but headset off / out of range".
pub fn is_headset_off(e: &Error) -> bool {
    matches!(e, Error::Protocol(5))
}
