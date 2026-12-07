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
    /// Experimental "Musique Spatial" mode (Mid/Side); takes precedence over `music`.
    pub spatial: bool,
    /// Spatial mode: share of the Side signal sent to the virtual speakers (0..1).
    pub ms_width: f32,
    /// Spatial mode: part of that share going to the rear speakers instead of the sides (0..1).
    pub ms_rear: f32,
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
            spatial: false,
            ms_width: 0.6,
            ms_rear: 0.4,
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
    if s.spatial {
        return spatial_gains(s);
    }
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
    if s.spatial {
        return spatial_config(s, hrir, channels, target);
    }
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

// ── Experimental "Musique Spatial" (Mid/Side) mode ───────────────────
//
// With L = FL, R = FR, M = (L+R)/2, S = (L-R)/2 and w = ms_width, r = ms_rear:
//   direct, left ear  = M + (1-w)·S = (1 - w/2)·L + (w/2)·R      (× FL level), + FC/√2
//   direct, right ear = M - (1-w)·S = (w/2)·L + (1 - w/2)·R      (× FR level), + FC/√2
//   w·S goes to the virtual side speakers (SL +, SR -) for (1-r), to the rear ones (RL +, RR -)
//   for r, added to the SL/SR/RL/RR channels themselves, then HRIR-convolved as usual.
// w = 0 gives the music mode's front behaviour. The front convolvers are not instantiated.

const SPATIAL_SPK: [&str; 5] = ["LFE", "RL", "RR", "SL", "SR"];

/// (input mixer, its source, sign of S) for the four surround speakers fed with the Side.
const SPATIAL_IN: [(&str, &str, f32, bool); 4] =
    [("inSL", "SL", 1.0, false), ("inSR", "SR", -1.0, false), ("inRL", "RL", 1.0, true), ("inRR", "RR", -1.0, true)];

fn spatial_gains(s: &Surround) -> Vec<(String, usize, f32)> {
    let w = s.ms_width.clamp(0.0, 1.0);
    let r = s.ms_rear.clamp(0.0, 1.0);
    let mut v = Vec::new();
    for ear in ["L", "R"] {
        for (k, sp) in SPATIAL_SPK.iter().enumerate() {
            let idx = SPEAKERS.iter().position(|(n, _)| n == sp).unwrap();
            v.push((format!("mix{ear}"), k + 1, s.gains[idx]));
        }
        let own = if ear == "L" { 0 } else { 1 };
        v.push((format!("dir{ear}"), 1, s.gains[own] * (1.0 - w / 2.0)));
        v.push((format!("dir{ear}"), 2, s.gains[own] * (w / 2.0)));
        v.push((format!("dir{ear}"), 3, s.gains[2] * std::f32::consts::FRAC_1_SQRT_2));
    }
    for (m, _, sign, rear) in SPATIAL_IN {
        let k = (w / 2.0) * if rear { r } else { 1.0 - r };
        v.push((m.into(), 1, 1.0));
        v.push((m.into(), 2, sign * k)); // from FL
        v.push((m.into(), 3, -sign * k)); // from FR
    }
    push_out_gains(&mut v, s);
    v
}

fn spatial_config(s: &Surround, hrir: &str, channels: u16, target: Option<&str>) -> String {
    let mut nodes = String::new();
    let mut links = String::new();
    let mut inputs = Vec::new();
    for (sp, _) in SPEAKERS.iter() {
        nodes += &format!("            {{ type = builtin label = copy name = copy{sp} }}\n");
        inputs.push(format!("\"copy{sp}:In\""));
    }
    for (m, sp, _, _) in SPATIAL_IN {
        links += &format!("            {{ output = \"copy{sp}:Out\" input = \"{m}:In 1\" }}\n");
        links += &format!("            {{ output = \"copyFL:Out\" input = \"{m}:In 2\" }}\n");
        links += &format!("            {{ output = \"copyFR:Out\" input = \"{m}:In 3\" }}\n");
    }
    for (k, sp) in SPATIAL_SPK.iter().enumerate() {
        let idx = SPEAKERS.iter().position(|(n, _)| n == sp).unwrap();
        let src = SPATIAL_IN.iter().find(|(_, s2, _, _)| s2 == sp).map_or(format!("copy{sp}"), |(m, ..)| m.to_string());
        for (e, ear) in ["L", "R"].iter().enumerate() {
            nodes += &format!(
                "            {{ type = builtin label = convolver name = conv{sp}_{ear} config = {{ filename = \"{hrir}\" channel = {} }} }}\n",
                hrir_channel(channels, idx, e)
            );
            links += &format!("            {{ output = \"{src}:Out\" input = \"conv{sp}_{ear}:In\" }}\n");
            links += &format!("            {{ output = \"conv{sp}_{ear}:Out\" input = \"mix{ear}:In {}\" }}\n", k + 1);
        }
    }
    for (ear, own, other) in [("L", "FL", "FR"), ("R", "FR", "FL")] {
        links += &format!("            {{ output = \"copy{own}:Out\" input = \"dir{ear}:In 1\" }}\n");
        links += &format!("            {{ output = \"copy{other}:Out\" input = \"dir{ear}:In 2\" }}\n");
        links += &format!("            {{ output = \"copyFC:Out\" input = \"dir{ear}:In 3\" }}\n");
        links += &format!("            {{ output = \"mix{ear}:Out\" input = \"out{ear}:In 1\" }}\n");
        links += &format!("            {{ output = \"dir{ear}:Out\" input = \"out{ear}:In 2\" }}\n");
    }
    let gains = spatial_gains(s);
    for m in ["inSL", "inSR", "inRL", "inRR", "mixL", "mixR", "dirL", "dirR", "outL", "outR"] {
        let c: String = gains.iter().filter(|(n, _, _)| n == m).map(|(_, i, g)| format!(" \"Gain {i}\" = {g:.4}")).collect();
        nodes += &format!("            {{ type = builtin label = mixer name = {m} control = {{{c} }} }}\n");
    }
    let target = target.map(|t| format!("            target.object = \"{t}\"\n")).unwrap_or_default();
    format!(
        r#"# Généré par g933ctl — surround virtuel 7.1, mode Musique Spatial (Mid/Side, expérimental). Ne pas modifier à la main.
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
    let w = s.ms_width.clamp(0.0, 1.0);
    let r = s.ms_rear.clamp(0.0, 1.0);
    let spk = |name: &str| SPEAKERS.iter().position(|(n, _)| *n == name).unwrap();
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
            if s.spatial {
                let g_own = s.gains[ear] as f64;
                add(&[1.0], g_own * if own { 1.0 - w as f64 / 2.0 } else { w as f64 / 2.0 });
                let sign = if src == 0 { 1.0 } else { -1.0 };
                for (name, sg, rear) in [("SL", 1.0, false), ("SR", -1.0, false), ("RL", 1.0, true), ("RR", -1.0, true)] {
                    let k = (w as f64 / 2.0) * if rear { r as f64 } else { 1.0 - r as f64 };
                    let i = spk(name);
                    add(&ir(hrir_channel(channels, i, ear)), sign * sg * k * s.gains[i] as f64);
                }
            } else if s.music {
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

    /// Spatial mode with width 0 must give the music mode's front behaviour.
    #[test]
    fn spatial_width_zero_matches_music_fronts() {
        let s = Surround { enabled: true, spatial: true, ms_width: 0.0, ..Surround::default() };
        let g = mixer_gains(&s);
        for d in ["dirL", "dirR"] {
            assert_eq!(gain(&g, d, 1), 0.7);
            assert_eq!(gain(&g, d, 2), 0.0);
            assert!((gain(&g, d, 3) - 0.7 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        }
        for m in ["inSL", "inSR", "inRL", "inRR"] {
            assert_eq!(gain(&g, m, 2), 0.0);
            assert_eq!(gain(&g, m, 3), 0.0);
        }
    }

    #[test]
    fn spatial_side_signs_and_split() {
        let s = Surround { enabled: true, spatial: true, ms_width: 0.6, ms_rear: 0.25, ..Surround::default() };
        let g = mixer_gains(&s);
        // w/2 = 0.3 ; sides get 75 %, rears 25 % ; S = (L-R)/2 positive on the left speakers
        assert!((gain(&g, "inSL", 2) - 0.225).abs() < 1e-6 && (gain(&g, "inSL", 3) + 0.225).abs() < 1e-6);
        assert!((gain(&g, "inSR", 2) + 0.225).abs() < 1e-6 && (gain(&g, "inSR", 3) - 0.225).abs() < 1e-6);
        assert!((gain(&g, "inRL", 2) - 0.075).abs() < 1e-6 && (gain(&g, "inRR", 2) + 0.075).abs() < 1e-6);
        assert!((gain(&g, "dirL", 1) - 0.7 * 0.7).abs() < 1e-6 && (gain(&g, "dirL", 2) - 0.7 * 0.3).abs() < 1e-6);
        let conf = surround_config(&s, HRIR, 16, Some("TARGET"));
        assert_eq!(conf.matches("label = convolver").count(), 10);
        assert!(!conf.contains("convFL_") && !conf.contains("convFC_"));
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
