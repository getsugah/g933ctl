//! Level meters: the 8 inputs of « G933 Surround 7.1 » and the 2 channels sent to the headset,
//! read from the PipeWire monitors (float, so overs above 0 dBFS are visible). Runs only while
//! the window shows it. RMS, peak, peak hold, clipped samples and digital silence per channel.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RATE: usize = 48000;
const BLOCK: usize = 2400; // 50 ms
const HOLD: Duration = Duration::from_millis(1500);
const SILENCE: Duration = Duration::from_secs(1);
pub const FLOOR_DB: f32 = -90.0;

#[derive(Clone, Copy, Debug)]
pub struct Chan {
    pub rms_db: f32,
    pub peak_db: f32,
    /// Highest peak of the last 1.5 s, then falling 20 dB/s.
    pub hold_db: f32,
    hold_at: Instant,
    /// Samples at or above full scale since the last reset.
    pub clips: u64,
    /// Clipping episodes (runs of 50 ms blocks with overs) since the last reset.
    pub clip_events: u64,
    /// Highest peak since the last reset (dBFS), to show how far above 0 dBFS it went.
    pub max_db: f32,
    clipping: bool,
    /// Nothing but exact zeros for more than a second.
    pub silent: bool,
    last_signal: Instant,
}

impl Default for Chan {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            rms_db: FLOOR_DB,
            peak_db: FLOOR_DB,
            hold_db: FLOOR_DB,
            hold_at: now,
            clips: 0,
            clip_events: 0,
            max_db: FLOOR_DB,
            clipping: false,
            silent: true,
            last_signal: now,
        }
    }
}

fn db(x: f32) -> f32 {
    if x <= 0.0 {
        FLOOR_DB
    } else {
        (20.0 * x.log10()).max(FLOOR_DB)
    }
}

/// One running capture (a pw-record child and its reader thread).
struct Capture {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Capture {
    fn start(target: String, channels: usize, out: Arc<Mutex<Vec<Chan>>>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(None));
        let (s, c) = (stop.clone(), child.clone());
        *out.lock().unwrap() = vec![Chan::default(); channels];
        std::thread::Builder::new()
            .name("g933-meter".into())
            .spawn(move || {
                while !s.load(Ordering::Relaxed) {
                    let spawned = Command::new("pw-record")
                        .args(["--target", &target, "--rate", &RATE.to_string(), "--channels", &channels.to_string()])
                        .args(["--format", "f32", "--latency", "50ms", "--raw"])
                        .args(["-P", "{ stream.capture.sink = true node.name = g933ctl_meter media.role = DSP }", "-"])
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn();
                    let Ok(mut ch) = spawned else {
                        std::thread::sleep(Duration::from_secs(5));
                        continue;
                    };
                    let mut stdout = ch.stdout.take().unwrap();
                    *c.lock().unwrap() = Some(ch);
                    let mut buf = vec![0u8; BLOCK * channels * 4];
                    while !s.load(Ordering::Relaxed) && stdout.read_exact(&mut buf).is_ok() {
                        analyse(&buf, channels, &out);
                    }
                    if let Some(mut ch) = c.lock().unwrap().take() {
                        let _ = ch.kill();
                        let _ = ch.wait();
                    }
                    if !s.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
            })
            .unwrap();
        Self { stop, child }
    }
}

fn analyse(buf: &[u8], channels: usize, out: &Mutex<Vec<Chan>>) {
    let now = Instant::now();
    let mut sum = vec![0f64; channels];
    let mut peak = vec![0f32; channels];
    let mut clips = vec![0u64; channels];
    let mut nonzero = vec![false; channels];
    for (i, b) in buf.chunks_exact(4).enumerate() {
        let x = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let c = i % channels;
        let a = x.abs();
        sum[c] += (x as f64) * (x as f64);
        peak[c] = peak[c].max(a);
        if a >= 1.0 {
            clips[c] += 1;
        }
        if x != 0.0 {
            nonzero[c] = true;
        }
    }
    let n = (buf.len() / 4 / channels) as f64;
    let mut v = out.lock().unwrap();
    for (c, ch) in v.iter_mut().enumerate() {
        ch.rms_db = db((sum[c] / n).sqrt() as f32);
        ch.peak_db = db(peak[c]);
        if ch.peak_db >= ch.hold_db {
            ch.hold_db = ch.peak_db;
            ch.hold_at = now;
        } else if now.duration_since(ch.hold_at) > HOLD {
            ch.hold_db = (ch.hold_db - 20.0 * BLOCK as f32 / RATE as f32).max(ch.peak_db);
        }
        ch.clips += clips[c];
        if clips[c] > 0 && !ch.clipping {
            ch.clip_events += 1;
        }
        ch.clipping = clips[c] > 0;
        ch.max_db = ch.max_db.max(ch.peak_db);
        if nonzero[c] {
            ch.last_signal = now;
        }
        ch.silent = now.duration_since(ch.last_signal) > SILENCE;
    }
}

/// Both meters. `None` targets are not measured.
pub struct Meter {
    pub inputs: Arc<Mutex<Vec<Chan>>>,
    pub outputs: Arc<Mutex<Vec<Chan>>>,
    targets: (Option<String>, Option<String>),
    _caps: Vec<Capture>,
}

impl Meter {
    /// `input`: the surround sink (8 ch), `output`: the headset's sink (2 ch).
    pub fn start(input: Option<String>, output: Option<String>) -> Self {
        let inputs = Arc::new(Mutex::new(Vec::new()));
        let outputs = Arc::new(Mutex::new(Vec::new()));
        let mut caps = Vec::new();
        if let Some(t) = &input {
            caps.push(Capture::start(t.clone(), 8, inputs.clone()));
        }
        if let Some(t) = &output {
            caps.push(Capture::start(t.clone(), 2, outputs.clone()));
        }
        Self { inputs, outputs, targets: (input, output), _caps: caps }
    }

    pub fn targets(&self) -> &(Option<String>, Option<String>) {
        &self.targets
    }

    pub fn reset_clips(&self) {
        for m in [&self.inputs, &self.outputs] {
            for c in m.lock().unwrap().iter_mut() {
                c.clips = 0;
                c.clip_events = 0;
                c.max_db = FLOOR_DB;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(v: f32) -> Vec<u8> {
        // 2 channels: left = v, right = silence
        (0..BLOCK).flat_map(|_| [v.to_le_bytes(), 0f32.to_le_bytes()]).flatten().collect()
    }

    #[test]
    fn consecutive_clipping_blocks_are_one_episode() {
        let out = Mutex::new(vec![Chan::default(); 2]);
        for v in [0.5, 1.25, 1.1, 0.5, 1.02, 0.3] {
            analyse(&block(v), 2, &out);
        }
        let c = out.lock().unwrap()[0];
        assert_eq!(c.clip_events, 2); // 1.25+1.1 = one episode, 1.02 = another
        assert_eq!(c.clips, 3 * BLOCK as u64);
        assert!((c.max_db - 20.0 * 1.25f32.log10()).abs() < 1e-3);
        assert_eq!(out.lock().unwrap()[1].clip_events, 0);
    }
}
