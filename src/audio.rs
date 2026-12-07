//! PC-side audio features, done with PipeWire (the headset itself only does stereo):
//! virtual 7.1 surround (HRIR convolution, like G HUB's DTS Headphone:X) and microphone
//! noise reduction (WebRTC). Both run in the user's `filter-chain.service`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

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
pub const MIC_NODE: &str = "g933ctl_mic";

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
}

impl Default for Surround {
    fn default() -> Self {
        // 0.7: stereo through the virtual front speakers is about as loud as plain stereo
        Self { enabled: false, gains: [0.7; 8], hrir: None, music: false }
    }
}

/// Number of channels of a WAV file (reads the "fmt " chunk).
pub fn wav_channels(path: &std::path::Path) -> Result<u16, String> {
    let b = std::fs::read(path).map_err(|e| format!("{} : {e}", path.display()))?;
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("ce n'est pas un fichier WAV".into());
    }
    let mut i = 12;
    while i + 8 <= b.len() {
        let size = u32::from_le_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        if &b[i..i + 4] == b"fmt " && i + 12 <= b.len() {
            return Ok(u16::from_le_bytes([b[i + 10], b[i + 11]]));
        }
        i += 8 + size + (size & 1);
    }
    Err("en-tête WAV sans bloc « fmt »".into())
}

/// Channel of the HRIR file for (speaker index in SPEAKERS order, ear 0 = left / 1 = right).
fn hrir_channel(channels: u16, speaker: usize, ear: usize) -> usize {
    if channels == 14 {
        // HeSuVi layout (see PipeWire's sink-virtual-surround-7.1-hesuvi.conf); LFE uses FC.
        const T: [[usize; 2]; 8] = [[0, 1], [8, 7], [6, 13], [6, 13], [4, 5], [12, 11], [2, 3], [10, 9]];
        T[speaker][ear]
    } else {
        2 * speaker + ear
    }
}

/// Validate a user HRIR file and copy it into ~/.config/g933ctl/hrir/. Returns the copy's path.
pub fn import_hrir(src: &std::path::Path) -> Result<String, String> {
    let ch = wav_channels(src)?;
    if ch != 14 && ch != 16 {
        return Err(format!("{ch} canaux : il faut un fichier HeSuVi à 14 canaux (ex. dtshx.wav)"));
    }
    let dir = crate::config::dir().join("hrir");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = src.file_name().ok_or("nom de fichier invalide")?;
    let dst = dir.join(name);
    if src != dst {
        std::fs::copy(src, &dst).map_err(|e| format!("copie : {e}"))?;
    }
    Ok(dst.display().to_string())
}

/// HRIR file in use and its channel count.
fn hrir_in_use(s: &Surround) -> Result<(String, u16), String> {
    let path = match &s.hrir {
        Some(p) => PathBuf::from(p),
        None => hrir_path(),
    };
    let ch = wav_channels(&path)?;
    Ok((path.display().to_string(), ch))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MicFx {
    pub noise_reduction: bool,
    pub auto_gain: bool,
}

/// Where the HRIR file is: next to the binary in a dev tree, else the installed copy.
pub fn hrir_path() -> PathBuf {
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/hrir-kemar-7.1.wav");
    let sys = PathBuf::from("/usr/share/g933ctl/hrir-kemar-7.1.wav");
    if sys.exists() || !dev.exists() {
        sys
    } else {
        dev
    }
}

fn conf_dir() -> PathBuf {
    crate::config::dir().parent().unwrap_or(std::path::Path::new(".")).join("pipewire/filter-chain.conf.d")
}

fn surround_conf() -> PathBuf {
    conf_dir().join("g933ctl-surround.conf")
}

fn mic_conf() -> PathBuf {
    conf_dir().join("g933ctl-mic.conf")
}

// ── PipeWire graph lookups ────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct Node {
    pub id: u64,
    pub name: String,
    pub class: String,
    pub props: Value,
}

pub fn nodes() -> Vec<Node> {
    let Ok(out) = Command::new("pw-dump").arg("-N").output() else { return Vec::new() };
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else { return Vec::new() };
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["type"] == "PipeWire:Interface:Node")
        .filter_map(|o| {
            let p = &o["info"]["props"];
            Some(Node {
                id: o["id"].as_u64()?,
                name: p["node.name"].as_str()?.to_string(),
                class: p["media.class"].as_str().unwrap_or("").to_string(),
                props: p.clone(),
            })
        })
        .collect()
}

fn is_g933(n: &Node) -> bool {
    // test aid: treat another device as the headset (e.g. G933CTL_FAKE_HEADSET=iec958)
    if let Ok(fake) = std::env::var("G933CTL_FAKE_HEADSET") {
        return !fake.is_empty() && n.name.contains(&fake);
    }
    let s = |k: &str| n.props[k].as_str().unwrap_or("").to_ascii_lowercase();
    (s("device.vendor.id") == "0x046d" && matches!(s("device.product.id").as_str(), "0x0a5b" | "0x0a87"))
        || n.name.contains("G933")
        || n.name.contains("G935")
}

/// The headset's own ALSA sink / source.
pub fn headset_node(class: &str) -> Option<Node> {
    nodes().into_iter().find(|n| n.class == class && is_g933(n) && !n.name.starts_with("g933ctl"))
}

pub fn node_by_name(name: &str) -> Option<Node> {
    nodes().into_iter().find(|n| n.name == name)
}

fn wpctl(args: &[&str]) -> Result<String, String> {
    let o = Command::new("wpctl").args(args).output().map_err(|e| format!("wpctl : {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

/// Wait (up to ~4 s) for a node to show up, then make it the default.
fn set_default_when_ready(name: &str) -> Result<(), String> {
    for _ in 0..20 {
        if let Some(n) = node_by_name(name) {
            return wpctl(&["set-default", &n.id.to_string()]).map(drop);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err(format!("le nœud {name} n'est pas apparu"))
}

fn set_default_headset(class: &str) {
    if let Some(n) = headset_node(class) {
        let _ = wpctl(&["set-default", &n.id.to_string()]);
    }
}

// ── filter-chain service ─────────────────────────────────────────────

fn systemctl(args: &[&str]) -> Result<(), String> {
    let o = Command::new("systemctl").arg("--user").args(args).output().map_err(|e| format!("systemctl : {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

/// Restart filter-chain.service so it reloads its config directory. It is left enabled:
/// some distributions enable it by default, and with no config it does nothing.
fn reload_service() -> Result<(), String> {
    systemctl(&["enable", "filter-chain.service"])?;
    systemctl(&["restart", "filter-chain.service"])
}

fn write(path: &PathBuf, text: &str) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| format!("{} : {e}", path.display()))
}

fn remove(path: &PathBuf) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

// ── Surround ─────────────────────────────────────────────────────────

/// Mixer gains of the surround graph: (mixer, input number, gain).
/// - mixL / mixR: the 8 HRIR-convolved speakers (fronts muted in music mode)
/// - dirL / dirR: direct path for music mode (input 1 = same-side front, 2 = centre at -3 dB)
fn mixer_gains(s: &Surround) -> Vec<(String, usize, f32)> {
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
    v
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
        nodes += &format!("            {{ type = builtin label = mixer name = out{ear} control = {{ \"Gain 1\" = 1.0 \"Gain 2\" = 1.0 }} }}\n");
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

/// Surround on/off. The filter is installed once and stays loaded; switching only changes
/// the default output, so PipeWire moves playing streams over without cutting them
/// (restarting the filter made players lose their output and pause). The service is only
/// restarted when the filter itself changes (first use, other HRIR file).
pub fn apply_surround(s: &Surround) -> Result<(), String> {
    if !s.enabled {
        if node_by_name(SURROUND_NODE).is_some() {
            set_default_headset("Audio/Sink");
        }
        return Ok(());
    }
    // Without the headset's sink the filter could end up playing into itself.
    let target = headset_node("Audio/Sink").map(|n| n.name).ok_or("sortie audio du casque introuvable : branchez le dongle")?;
    let (hrir, ch) = hrir_in_use(s)?;
    let text = surround_config(s, &hrir, ch, Some(&target));
    let installed = std::fs::read_to_string(surround_conf()).ok();
    // gains are changed live, so compare the configs without them
    let same = installed.as_deref().map(strip_gains) == Some(strip_gains(&text));
    if !same || node_by_name(SURROUND_NODE).is_none() {
        write(&surround_conf(), &text)?;
        reload_service()?;
    }
    set_default_when_ready(SURROUND_NODE)
}

fn strip_gains(conf: &str) -> String {
    conf.lines().filter(|l| !l.contains("label = mixer")).collect::<Vec<_>>().join("\n")
}

/// Remove the surround filter completely (CLI `surround remove`).
pub fn remove_surround() -> Result<(), String> {
    if surround_conf().exists() {
        set_default_headset("Audio/Sink");
        remove(&surround_conf())?;
        reload_service()?;
    }
    Ok(())
}

/// Name of the current default sink / source ("Audio/Sink" or "Audio/Source").
pub fn default_node(class: &str) -> Option<String> {
    let which = if class == "Audio/Sink" { "@DEFAULT_AUDIO_SINK@" } else { "@DEFAULT_AUDIO_SOURCE@" };
    let out = wpctl(&["inspect", which]).ok()?;
    out.lines().find_map(|l| {
        let l = l.trim().trim_start_matches('*').trim();
        l.strip_prefix("node.name = ").map(|v| v.trim_matches('"').to_string())
    })
}

/// Change speaker levels on the running filter without restarting it (and save them in the
/// config file for next time).
pub fn set_surround_gains(s: &Surround) -> Result<(), String> {
    let Some(n) = node_by_name(SURROUND_NODE) else { return apply_surround(s) };
    let params: String = mixer_gains(s).iter().map(|(m, i, g)| format!(" \"{m}:Gain {i}\" {g:.3}")).collect();
    let o = Command::new("pw-cli")
        .args(["set-param", &n.id.to_string(), "Props", &format!("{{ params = [{params} ] }}")])
        .output()
        .map_err(|e| format!("pw-cli : {e}"))?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
    }
    let target = headset_node("Audio/Sink").map(|n| n.name);
    let (hrir, ch) = hrir_in_use(s)?;
    write(&surround_conf(), &surround_config(s, &hrir, ch, target.as_deref()))
}

// ── Microphone ───────────────────────────────────────────────────────

pub fn mic_config(m: &MicFx, target: Option<&str>) -> String {
    let target = target.map(|t| format!("        target.object = \"{t}\"\n")).unwrap_or_default();
    format!(
        r#"# Généré par g933ctl — micro avec réduction de bruit (WebRTC). Ne pas modifier à la main.
context.modules = [
{{ name = libpipewire-module-echo-cancel
  args = {{
    library.name = aec/libspa-aec-webrtc
    monitor.mode = true
    aec.args = {{
        webrtc.noise_suppression = {ns}
        webrtc.transient_suppression = {ns}
        webrtc.high_pass_filter = true
        webrtc.gain_control = {agc}
        webrtc.voice_detection = false
    }}
    capture.props = {{
        node.name = "{MIC_NODE}.capture"
        node.passive = true
{target}    }}
    source.props = {{
        node.name = "{MIC_NODE}"
        node.description = "G933 Micro (réduction de bruit)"
        device.icon-name = "audio-headset"
    }}
  }}
}}
]
"#,
        ns = m.noise_reduction,
        agc = m.auto_gain
    )
}

/// Same idea as the surround: turning processing off only switches the default source back
/// to the raw microphone; the filter is rebuilt only when its options change.
pub fn apply_mic(m: &MicFx) -> Result<(), String> {
    if !m.noise_reduction && !m.auto_gain {
        if node_by_name(MIC_NODE).is_some() {
            set_default_headset("Audio/Source");
        }
        return Ok(());
    }
    let target = headset_node("Audio/Source").map(|n| n.name).ok_or("micro du casque introuvable : branchez le dongle")?;
    let text = mic_config(m, Some(&target));
    if std::fs::read_to_string(mic_conf()).ok().as_deref() != Some(text.as_str()) || node_by_name(MIC_NODE).is_none() {
        write(&mic_conf(), &text)?;
        reload_service()?;
    }
    set_default_when_ready(MIC_NODE)
}

/// Microphone volume of the headset's source, 0..=150 %.
pub fn mic_volume() -> Option<u32> {
    let n = headset_node("Audio/Source")?;
    let out = wpctl(&["get-volume", &n.id.to_string()]).ok()?;
    let v: f64 = out.split_whitespace().nth(1)?.parse().ok()?;
    Some((v * 100.0).round() as u32)
}

pub fn set_mic_volume(pct: u32) -> Result<(), String> {
    let n = headset_node("Audio/Source").ok_or("micro du casque introuvable dans PipeWire")?;
    wpctl(&["set-volume", &n.id.to_string(), &format!("{:.2}", pct.min(150) as f64 / 100.0)]).map(drop)
}

/// What the audio side looks like right now (polled by the app).
#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    /// PipeWire reachable.
    pub pipewire: bool,
    /// The headset's sink is in the graph.
    pub headset: bool,
    pub surround_running: bool,
    pub mic_running: bool,
    pub mic_volume: Option<u32>,
}

pub fn status() -> Status {
    let ns = nodes();
    let mut s = Status { pipewire: !ns.is_empty(), ..Default::default() };
    s.headset = ns.iter().any(|n| n.class == "Audio/Sink" && is_g933(n) && !n.name.starts_with("g933ctl"));
    // "running" = in use as the default device, not merely loaded
    s.surround_running = ns.iter().any(|n| n.name == SURROUND_NODE) && default_node("Audio/Sink").as_deref() == Some(SURROUND_NODE);
    s.mic_running = ns.iter().any(|n| n.name == MIC_NODE) && default_node("Audio/Source").as_deref() == Some(MIC_NODE);
    if let Some(src) = ns.iter().find(|n| n.class == "Audio/Source" && is_g933(n) && !n.name.starts_with("g933ctl")) {
        s.mic_volume = wpctl(&["get-volume", &src.id.to_string()])
            .ok()
            .and_then(|o| o.split_whitespace().nth(1)?.parse::<f64>().ok())
            .map(|v| (v * 100.0).round() as u32);
    }
    s
}

/// Toggle surround (used by the G-key action "surround").
pub fn toggle_surround(s: &mut Surround) -> Result<(), String> {
    s.enabled = default_node("Audio/Sink").as_deref() != Some(SURROUND_NODE);
    apply_surround(s)
}
