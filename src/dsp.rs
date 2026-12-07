//! Pure DSP description of the virtual-surround graph: the per-speaker gains and the
//! PipeWire filter-chain text. No I/O here, so it can be checked by unit tests.
//! The "Musique" mode output is frozen: see DSP_MUSIC.md and tests/golden.

use serde::{Deserialize, Serialize};

pub const SPEAKERS: [(&str, &str); 8] = [
    ("FL", "Avant gauche"),
    ("FR", "Avant droite"),
    ("FC", "Centre"),
    ("LFE", "Caisson"),
    ("RL", "Arrière gauche"),
    ("RR", "Arrière droite"),
    ("SL", "Côté gauche"),
    ("SR", "Côté droit"),
];

pub const SURROUND_NODE: &str = "g933ctl_surround";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Surround {
    pub enabled: bool,
    /// Linear gain per speaker, in SPEAKERS order.
    pub gains: [f32; 8],
    /// User HRIR file (HeSuVi 14-channel WAV, e.g. a DTS Headphone:X capture), copied into
    /// the config directory. None = the bundled KEMAR set.
    pub hrir: Option<String>,
    /// Music mode: front L/R/centre go straight to the ears, only the rear / side / LFE
    /// channels are spatialized.
    pub music: bool,
    /// Output pre-amplification in dB (0 = none). Applied on the final out mixers.
    pub preamp_db: f32,
    /// Compensate the level difference between the surround modes and plain stereo.
    pub level_match: bool,
    /// Level compensation in dB, computed at run time from the HRIR (not saved).
    #[serde(skip)]
    pub comp_db: f32,
}

impl Default for Surround {
    fn default() -> Self {
        // 0.7: stereo through the virtual front speakers is about as loud as plain stereo
        Self {
            enabled: false,
            gains: [0.7; 8],
            hrir: None,
            music: false,
            preamp_db: 0.0,
            level_match: false,
            comp_db: 0.0,
        }
    }
}

/// Linear gain of the final out mixers (pre-amplification + optional compensation).
pub fn out_gain(s: &Surround) -> f32 {
    let db = s.preamp_db + if s.level_match { s.comp_db } else { 0.0 };
    10f32.powf(db / 20.0)
}

/// Text of an out-mixer gain; exactly "1.0" at unity so default configs do not change.
fn out_text(g: f32) -> String {
    if g == 1.0 {
        "1.0".into()
    } else {
        format!("{g:.4}")
    }
}

/// Channel of the HRIR file for (speaker index in SPEAKERS order, ear 0 = left / 1 = right).
pub fn hrir_channel(channels: u16, speaker: usize, ear: usize) -> usize {
    if channels == 14 {
        // HeSuVi layout (see PipeWire's sink-virtual-surround-7.1-hesuvi.conf); LFE uses FC.
        const T: [[usize; 2]; 8] = [[0, 1], [8, 7], [6, 13], [6, 13], [4, 5], [12, 11], [2, 3], [10, 9]];
        T[speaker][ear]
    } else {
        2 * speaker + ear
    }
}

/// Mixer gains of the surround graph: (mixer, input number, gain).
/// - mixL / mixR: the 8 HRIR-convolved speakers (fronts muted in music mode)
/// - dirL / dirR: direct path for music mode (input 1 = same-side front, 2 = centre at -3 dB)
pub fn mixer_gains(s: &Surround) -> Vec<(String, usize, f32)> {
    let mut v = Vec::new();
    for ear in ["L", "R"] {
        for (i, g) in s.gains.iter().enumerate() {
            let front = i <= 2; // FL FR FC
            v.push((format!("mix{ear}"), i + 1, if s.music && front { 0.0 } else { *g }));
        }
        let side = if ear == "L" { s.gains[0] } else { s.gains[1] };
        v.push((format!("dir{ear}"), 1, if s.music { side } else { 0.0 }));
        v.push((format!("dir{ear}"), 2, if s.music { s.gains[2] * std::f32::consts::FRAC_1_SQRT_2 } else { 0.0 }));
    }
    push_out_gains(&mut v, s);
    v
}

/// Final out mixers (live pre-amplification / compensation).
fn push_out_gains(v: &mut Vec<(String, usize, f32)>, s: &Surround) {
    let og = out_gain(s);
    for m in ["outL", "outR"] {
        v.push((m.into(), 1, og));
        v.push((m.into(), 2, og));
    }
}

pub fn surround_config(s: &Surround, hrir: &str, channels: u16, target: Option<&str>) -> String {
    let mut nodes = String::new();
    let mut links = String::new();
    let mut inputs = Vec::new();
    for (i, (sp, _)) in SPEAKERS.iter().enumerate() {
        nodes += &format!("            {{ type = builtin label = copy name = copy{sp} }}\n");
        for (e, ear) in ["L", "R"].iter().enumerate() {
            nodes += &format!(
                "            {{ type = builtin label = convolver name = conv{sp}_{ear} config = {{ filename = \"{hrir}\" channel = {} }} }}\n",
                hrir_channel(channels, i, e)
            );
            links += &format!("            {{ output = \"copy{sp}:Out\" input = \"conv{sp}_{ear}:In\" }}\n");
            links += &format!("            {{ output = \"conv{sp}_{ear}:Out\" input = \"mix{ear}:In {}\" }}\n", i + 1);
        }
        inputs.push(format!("\"copy{sp}:In\""));
    }
    // direct path (music mode) and final per-ear sum
    for (ear, front) in [("L", "FL"), ("R", "FR")] {
        links += &format!("            {{ output = \"copy{front}:Out\" input = \"dir{ear}:In 1\" }}\n");
        links += &format!("            {{ output = \"copyFC:Out\" input = \"dir{ear}:In 2\" }}\n");
        links += &format!("            {{ output = \"mix{ear}:Out\" input = \"out{ear}:In 1\" }}\n");
        links += &format!("            {{ output = \"dir{ear}:Out\" input = \"out{ear}:In 2\" }}\n");
    }
    let gains = mixer_gains(s);
    for m in ["mixL", "mixR", "dirL", "dirR"] {
        let c: String = gains.iter().filter(|(n, _, _)| n == m).map(|(_, i, g)| format!(" \"Gain {i}\" = {g:.3}")).collect();
        nodes += &format!("            {{ type = builtin label = mixer name = {m} control = {{{c} }} }}\n");
    }
    for ear in ["L", "R"] {
        let og = out_text(out_gain(s));
        nodes += &format!("            {{ type = builtin label = mixer name = out{ear} control = {{ \"Gain 1\" = {og} \"Gain 2\" = {og} }} }}\n");
    }
    let target = target.map(|t| format!("            target.object = \"{t}\"\n")).unwrap_or_default();
    format!(
        r#"# Généré par g933ctl — surround virtuel 7.1 (HRIR MIT KEMAR). Ne pas modifier à la main.
context.modules = [
{{ name = libpipewire-module-filter-chain
  flags = [ nofail ]
  args = {{
    node.description = "G933 Surround 7.1"
    media.name = "G933 Surround 7.1"
    filter.graph = {{
        nodes = [
{nodes}        ]
        links = [
{links}        ]
        inputs = [ {inputs} ]
        outputs = [ "outL:Out" "outR:Out" ]
    }}
    capture.props = {{
        node.name = "{SURROUND_NODE}"
        media.class = Audio/Sink
        audio.channels = 8
        audio.position = [ FL FR FC LFE RL RR SL SR ]
        device.icon-name = "audio-headset"
    }}
    playback.props = {{
        node.name = "{SURROUND_NODE}.out"
        node.passive = true
        audio.channels = 2
        audio.position = [ FL FR ]
        stream.dont-remix = true
{target}    }}
  }}
}}
]
"#,
        inputs = inputs.join(" ")
    )
}

// ── Level compensation ───────────────────────────────────────────────

/// Level change (dB) of the current mode for uncorrelated, unit-power stereo (L/R only)
/// compared with plain stereo, from the HRIR samples: `ir(channel)` gives one channel of the
/// HRIR file (white-noise power gain; the 44.1→48 kHz resampling is ignored, < 0.4 dB).
/// The pre-amplification is not included. Returns the correction to apply (−change).
pub fn level_compensation_db(s: &Surround, channels: u16, ir: &dyn Fn(usize) -> Vec<f32>) -> f32 {
    let mut total = 0.0f64;
    for ear in 0..2 {
        // response of this ear to a unit impulse on L, then on R
        for src in 0..2 {
            let mut fir = vec![0f64; 1];
            let mut add = |h: &[f32], k: f64| {
                if fir.len() < h.len() {
                    fir.resize(h.len(), 0.0);
                }
                for (a, b) in fir.iter_mut().zip(h) {
                    *a += k * *b as f64;
                }
            };
            let own = src == ear;
            let front = if src == 0 { 0 } else { 1 }; // FL / FR channel carrying the source
            if s.music {
                if own {
                    add(&[1.0], s.gains[front] as f64);
                }
            } else {
                add(&ir(hrir_channel(channels, front, ear)), s.gains[front] as f64);
            }
            total += fir.iter().map(|x| x * x).sum::<f64>();
        }
    }
    // plain stereo: each ear gets its own channel at unit gain -> total = 2
    let change = 10.0 * (total / 2.0).log10();
    -(change as f32)
}

pub fn strip_gains(conf: &str) -> String {
    conf.lines().filter(|l| !l.contains("label = mixer")).collect::<Vec<_>>().join("\n")
}


#[cfg(test)]
mod tests {
    use super::*;

    const HRIR: &str = "/usr/share/g933ctl/hrir-kemar-7.1.wav";

    fn defaults(music: bool) -> Surround {
        Surround { enabled: true, music, ..Surround::default() }
    }

    /// The music mode must keep generating exactly the documented graph (DSP_MUSIC.md §9).
    #[test]
    fn music_mode_config_is_frozen() {
        let got = surround_config(&defaults(true), HRIR, 16, Some("TARGET"));
        assert_eq!(got, include_str!("../tests/golden/surround-music-default.conf"));
    }

    #[test]
    fn games_mode_config_unchanged() {
        let got = surround_config(&defaults(false), HRIR, 16, Some("TARGET"));
        assert_eq!(got, include_str!("../tests/golden/surround-games-default.conf"));
    }

    #[test]
    fn music_mode_gains() {
        let g = mixer_gains(&defaults(true));
        let get = |m: &str, i: usize| g.iter().find(|(n, k, _)| n == m && *k == i).unwrap().2;
        for ear in ["mixL", "mixR"] {
            for i in 1..=3 {
                assert_eq!(get(ear, i), 0.0, "{ear} {i}");
            }
            for i in 4..=8 {
                assert_eq!(get(ear, i), 0.7, "{ear} {i}");
            }
        }
        for d in ["dirL", "dirR"] {
            assert_eq!(get(d, 1), 0.7);
            assert!((get(d, 2) - 0.7 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        }
    }

    fn gain(v: &[(String, usize, f32)], m: &str, i: usize) -> f32 {
        v.iter().find(|(n, k, _)| n == m && *k == i).unwrap().2
    }

    #[test]
    fn preamp_changes_only_out_mixers() {
        let base = surround_config(&defaults(true), HRIR, 16, Some("TARGET"));
        let s = Surround { preamp_db: 6.0, ..defaults(true) };
        let boosted = surround_config(&s, HRIR, 16, Some("TARGET"));
        assert_ne!(base, boosted);
        assert_eq!(strip_gains(&base), strip_gains(&boosted));
        let g = mixer_gains(&s);
        assert!((gain(&g, "outL", 1) - 1.9953).abs() < 1e-3);
    }

    #[test]
    fn music_compensation_is_3_1_db() {
        let s = defaults(true);
        let c = level_compensation_db(&s, 16, &|_| vec![0.0]);
        assert!((c - 3.098).abs() < 0.01, "{c}");
    }

    /// The bundled HRIR file is part of the music-mode sound: it must not change either.
    #[test]
    fn hrir_file_is_frozen() {
        let b = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/data/hrir-kemar-7.1.wav")).unwrap();
        // FNV-1a 64
        let h = b.iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3));
        assert_eq!((b.len(), h), (HRIR_LEN, HRIR_FNV));
    }

    const HRIR_LEN: usize = 24644;
    const HRIR_FNV: u64 = 9329721536618022880;
}
