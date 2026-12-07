//! Audio visualizer (like G HUB's LIGHTSYNC "audio visualizer"): listens to what the default
//! output plays (its monitor, through `pw-record`) and turns it into LED colours.

use serde::{Deserialize, Serialize};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VizMode {
    #[default]
    Off,
    /// Both zones pulse with the overall level, in the chosen colour.
    Pulse,
    /// Logo pulses with the bass in the chosen colour; strips take an RGB mix of
    /// bass / mid / treble.
    Spectrum,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VizConfig {
    pub mode: VizMode,
    pub color: u32,
    /// 0.5 (calm) .. 2.0 (nervous)
    pub sensitivity: f32,
}

impl Default for VizConfig {
    fn default() -> Self {
        Self { mode: VizMode::Off, color: 0x19d6d0, sensitivity: 1.0 }
    }
}

/// Normalized levels, 0..1.
#[derive(Clone, Copy, Debug, Default)]
pub struct Levels {
    pub level: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub at: Option<Instant>,
}

const RATE: u32 = 24000;
const BLOCK: usize = 480; // 20 ms

/// Running capture; dropping it stops `pw-record`.
pub struct Analyzer {
    pub levels: Arc<Mutex<Levels>>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Drop for Analyzer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn spawn_capture() -> std::io::Result<Child> {
    Command::new("pw-record")
        .args(["--raw", "--format", "s16", "--rate", &RATE.to_string(), "--channels", "1", "--latency", "20ms"])
        // capture the monitor of the default sink, and follow it when the default changes
        .args(["-P", "{ stream.capture.sink = true node.name = g933ctl_visualizer media.role = DSP }"])
        .arg("-")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
}

/// One-pole low-pass coefficient for a cutoff frequency.
fn alpha(fc: f32) -> f32 {
    1.0 - (-2.0 * std::f32::consts::PI * fc / RATE as f32).exp()
}

impl Analyzer {
    pub fn start(sensitivity: f32) -> Self {
        let levels = Arc::new(Mutex::new(Levels::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(None));
        let (l, s, c) = (levels.clone(), stop.clone(), child.clone());
        std::thread::Builder::new().name("g933-viz".into()).spawn(move || run(l, s, c, sensitivity)).unwrap();
        Self { levels, stop, child }
    }
}

fn run(levels: Arc<Mutex<Levels>>, stop: Arc<AtomicBool>, child: Arc<Mutex<Option<Child>>>, sens: f32) {
    let (a_lo, a_hi) = (alpha(180.0), alpha(2500.0));
    let (mut lp1, mut lp2) = (0f32, 0f32);
    // envelopes and slowly decaying peaks (auto gain) for level, bass, mid, treble
    let mut env = [0f32; 4];
    let mut peak = [1e-3f32; 1];
    while !stop.load(Ordering::Relaxed) {
        let mut c = match spawn_capture() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("visualiseur : pw-record introuvable ({e})");
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        let mut out = c.stdout.take().unwrap();
        *child.lock().unwrap() = Some(c);
        let mut buf = vec![0u8; BLOCK * 2];
        while !stop.load(Ordering::Relaxed) {
            if out.read_exact(&mut buf).is_err() {
                break; // pw-record ended: restart it
            }
            let mut e = [0f32; 4];
            for ch in buf.chunks_exact(2) {
                let x = i16::from_le_bytes([ch[0], ch[1]]) as f32 / 32768.0;
                lp1 += a_lo * (x - lp1); // < 180 Hz
                lp2 += a_hi * (x - lp2); // < 2.5 kHz
                let (bass, mid, treble) = (lp1, lp2 - lp1, x - lp2);
                e[0] += x * x;
                e[1] += bass * bass;
                e[2] += mid * mid;
                e[3] += treble * treble;
            }
            let mut out_lv = [0f32; 4];
            // bands are weighted (music has far less energy in the treble) and normalized
            // against one shared peak, so a band that is barely there stays dim
            const WEIGHT: [f32; 4] = [1.0, 1.2, 1.5, 3.5];
            for k in 0..4 {
                let v = (e[k] / BLOCK as f32).sqrt() * WEIGHT[k];
                // fast attack, slow release
                env[k] = if v > env[k] { env[k] + 0.6 * (v - env[k]) } else { env[k] * 0.86 };
            }
            let loudest = env[1].max(env[2]).max(env[3]).max(env[0]);
            peak[0] = (peak[0] * 0.997).max(loudest).max(1e-3);
            for k in 0..4 {
                out_lv[k] = ((env[k] / peak[0]).powf(1.0 / sens.clamp(0.3, 3.0))).clamp(0.0, 1.0);
                // silence stays dark
                if env[k] < 2e-4 {
                    out_lv[k] = 0.0;
                }
            }
            *levels.lock().unwrap() =
                Levels { level: out_lv[0], bass: out_lv[1], mid: out_lv[2], treble: out_lv[3], at: Some(Instant::now()) };
        }
        if let Some(mut c) = child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

fn scale(color: u32, k: f32) -> u32 {
    let k = k.clamp(0.0, 1.0);
    let c = |shift: u32| ((((color >> shift) & 0xff) as f32 * k).round() as u32) << shift;
    c(16) | c(8) | c(0)
}

/// Colours for (logo, strips) from the levels.
pub fn colors(cfg: &VizConfig, l: &Levels) -> (u32, u32) {
    let fresh = l.at.is_some_and(|t| t.elapsed() < Duration::from_millis(300));
    let lv = |v: f32| if fresh { 0.06 + 0.94 * v * v } else { 0.06 };
    match cfg.mode {
        VizMode::Off => (0, 0),
        VizMode::Pulse => {
            let c = scale(cfg.color, lv(l.level));
            (c, c)
        }
        VizMode::Spectrum => {
            let logo = scale(cfg.color, lv(l.bass));
            let (r, g, b) = if fresh { (l.bass, l.mid, l.treble) } else { (0.0, 0.0, 0.0) };
            let m = r.max(g).max(b).max(1e-3);
            let k = lv(m);
            let ch = |v: f32| ((v / m) * k * 255.0).round() as u32;
            (logo, (ch(r) << 16) | (ch(g) << 8) | ch(b))
        }
    }
}

/// Rough distance between two colours (to skip useless LED writes).
pub fn color_delta(a: u32, b: u32) -> u32 {
    let d = |s: u32| (((a >> s) & 0xff) as i32 - ((b >> s) & 0xff) as i32).unsigned_abs();
    d(16).max(d(8)).max(d(0))
}
