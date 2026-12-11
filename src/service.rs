//! Background workers. The device thread owns the dongle; the audio thread talks to
//! PipeWire (slow external commands). The GUI sends `Cmd`s and reads `Snapshot`s.

use crate::audio::{self, MicFx, Surround};
use crate::config::{Config, EqPreset, Profile, PRESETS};
use crate::g933::{self, Battery, EffectKind, EqInfo, Event, Headset, Light};
use crate::hidpp::Error;
use crate::viz::{Analyzer, VizMode};
use serde::Serialize;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub enum Link {
    /// No dongle found.
    #[default]
    NoDongle,
    /// Dongle present, headset off or out of range.
    Off,
    On,
}

#[derive(Clone, Debug, Serialize)]
pub struct ZoneState {
    pub index: u8,
    pub key: String,
    pub label: String,
    pub effects: Vec<EffectKind>,
    pub light: Light,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Snapshot {
    pub link: Link,
    pub model: String,
    pub name: String,
    pub path: String,
    pub battery: Option<Battery>,
    pub sidetone: u8,
    pub eq: Option<EqInfo>,
    pub gains: Vec<i8>,
    pub zones: Vec<ZoneState>,
    pub gkey_count: u8,
    /// Bitmask of G-keys held right now, and a counter of presses (to flash the UI).
    pub gkeys_held: u16,
    pub gkey_presses: u64,
    pub error: Option<String>,
    pub audio: audio::Status,
    pub audio_error: Option<String>,
    pub cfg: Config,
}

#[derive(Debug)]
pub enum Cmd {
    Sidetone(u8),
    Eq(Vec<i8>, Option<String>),
    Light(u8, Light),
    Divert(bool),
    Commands(Vec<String>),
    Background(bool),
    LowBattery(u8),
    Surround(Surround),
    Mic(MicFx),
    MicVolume(u32),
    SaveEqPreset(String),
    DeleteEqPreset(String),
    /// Save the current settings as a profile (name, processes).
    SaveProfile(String, Vec<String>),
    SetProfileProcesses(String, Vec<String>),
    DeleteProfile(String),
    /// Switch to a profile, or back to the default settings (None).
    UseProfile(Option<String>),
    AutoProfiles(bool),
    /// Audio visualizer settings.
    Viz(crate::viz::VizConfig),
    /// Run a G-key style action ("@surround", a shell command, …).
    Action(String),
}

enum AudioJob {
    Surround(Surround, bool),
    Mic(MicFx),
    MicVolume(u32),
}

pub type Shared = Arc<Mutex<Snapshot>>;

pub fn spawn() -> (Shared, Sender<Cmd>) {
    let cfg = Config::load();
    let shared: Shared = Arc::new(Mutex::new(Snapshot { cfg: cfg.clone(), ..Default::default() }));
    let (tx, rx) = std::sync::mpsc::channel();
    let (atx, arx) = std::sync::mpsc::channel();
    let s = shared.clone();
    std::thread::Builder::new().name("g933-audio".into()).spawn(move || audio_loop(s, arx)).unwrap();
    let s = shared.clone();
    std::thread::Builder::new()
        .name("g933-device".into())
        .spawn(move || {
            let viz = (cfg.viz.mode != VizMode::Off).then(|| Analyzer::start(cfg.viz.sensitivity));
            Worker {
                shared: s,
                rx,
                audio: atx,
                cfg,
                lights_off: None,
                last_proc_scan: Instant::now(),
                viz,
                viz_sent: (u32::MAX, u32::MAX),
                viz_next: Instant::now(),
                viz_inflight: 0,
                viz_last_send: Instant::now(),
            }
            .run()
        })
        .unwrap();
    (shared, tx)
}

fn audio_loop(shared: Shared, rx: Receiver<AudioJob>) {
    loop {
        let job = match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(j) => Some(j),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // coalesce bursts (sliders): keep only the latest job of each kind
        let mut jobs: Vec<AudioJob> = job.into_iter().collect();
        while let Ok(j) = rx.try_recv() {
            jobs.retain(|o| std::mem::discriminant(o) != std::mem::discriminant(&j));
            jobs.push(j);
        }
        for j in jobs {
            let r = match j {
                AudioJob::Surround(s, gains_only) => {
                    if gains_only {
                        audio::set_surround_gains(&s)
                    } else {
                        audio::apply_surround(&s)
                    }
                }
                AudioJob::Mic(m) => audio::apply_mic(&m),
                AudioJob::MicVolume(v) => audio::set_mic_volume(v),
            };
            shared.lock().unwrap().audio_error = r.err();
        }
        let st = audio::status();
        shared.lock().unwrap().audio = st;
    }
}

struct Worker {
    shared: Shared,
    rx: Receiver<Cmd>,
    audio: Sender<AudioJob>,
    cfg: Config,
    /// Lighting saved by the "@lights" action while the LEDs are switched off.
    lights_off: Option<Vec<(u8, Light)>>,
    last_proc_scan: Instant,
    /// Running audio analysis when the visualizer is on.
    viz: Option<Analyzer>,
    /// Last colours sent (logo, strips) and when the next frame is due.
    viz_sent: (u32, u32),
    viz_next: Instant,
    /// LED writes sent without waiting and not yet answered (flow control: the wireless
    /// link handles ~17 commands/s, ~60 ms round-trip), and when the last one was sent.
    viz_inflight: u32,
    viz_last_send: Instant,
}

const BATTERY_POLL: Duration = Duration::from_secs(30);
const OFF_POLL: Duration = Duration::from_secs(2);
const PROC_SCAN: Duration = Duration::from_secs(3);
/// At most 25 LED frames per second (each zone write is one HID++ request over the air).
const VIZ_FRAME: Duration = Duration::from_millis(40);
/// Unanswered LED writes allowed at once (measured: more makes a backlog build up).
const VIZ_MAX_INFLIGHT: u32 = 2;

impl Worker {
    fn snap(&self) -> std::sync::MutexGuard<'_, Snapshot> {
        self.shared.lock().unwrap()
    }

    fn save(&mut self) {
        if let Err(e) = self.cfg.save() {
            eprintln!("config non enregistrée : {e}");
        }
        self.snap().cfg = self.cfg.clone();
    }

    fn run(mut self) {
        loop {
            let Some((path, pid)) = Headset::find() else {
                self.set_link(Link::NoDongle, None);
                if self.idle() {
                    return;
                }
                continue;
            };
            match Headset::open(&path, pid) {
                Ok(h) => {
                    {
                        let mut s = self.snap();
                        s.path = path.display().to_string();
                        s.model = g933::model_name(pid).into();
                    }
                    if self.session(h) {
                        return;
                    }
                }
                Err(e) => {
                    let msg = match &e {
                        Error::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied => {
                            format!("Accès refusé à {} : débranchez et rebranchez le dongle", path.display())
                        }
                        _ => e.to_string(),
                    };
                    self.set_link(Link::NoDongle, Some(msg));
                    if self.idle() {
                        return;
                    }
                }
            }
        }
    }

    fn set_link(&self, link: Link, error: Option<String>) {
        let mut s = self.snap();
        if link != Link::On {
            s.battery = None;
        }
        s.link = link;
        s.error = error;
    }

    /// No dongle: handle commands for OFF_POLL (settings are saved and applied later).
    /// Returns true when the GUI is gone.
    fn idle(&mut self) -> bool {
        let end = Instant::now() + OFF_POLL;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            match self.rx.recv_timeout(left) {
                Ok(c) => self.command(None, c),
                Err(RecvTimeoutError::Timeout) => return false,
                Err(RecvTimeoutError::Disconnected) => return true,
            }
        }
    }

    /// One dongle session; returns true when the GUI is gone.
    fn session(&mut self, mut h: Headset) -> bool {
        let mut on = false;
        let mut next_check = Instant::now();
        let mut held: u16 = 0;
        loop {
            if Instant::now() >= next_check {
                match h.battery() {
                    Ok(b) => {
                        if !on {
                            on = true;
                            if let Err(e) = self.connected(&mut h) {
                                eprintln!("lecture du casque : {e}");
                            }
                        }
                        self.battery(b);
                        next_check = Instant::now() + BATTERY_POLL;
                    }
                    Err(e) if g933::is_headset_off(&e) => {
                        on = false;
                        self.set_link(Link::Off, None);
                        next_check = Instant::now() + OFF_POLL;
                    }
                    Err(Error::Io(e)) => {
                        self.set_link(Link::NoDongle, Some(format!("dongle perdu : {e}")));
                        return false;
                    }
                    Err(e) => {
                        self.snap().error = Some(e.to_string());
                        next_check = Instant::now() + OFF_POLL;
                    }
                }
            }
            loop {
                match self.rx.try_recv() {
                    Ok(c) => self.command(on.then_some(&mut h), c),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        let _ = h.divert_gkeys(false);
                        return true;
                    }
                }
            }
            if self.last_proc_scan.elapsed() >= PROC_SCAN {
                self.last_proc_scan = Instant::now();
                self.auto_profile(on.then_some(&mut h));
            }
            if on && self.viz.is_some() && Instant::now() >= self.viz_next {
                self.viz_next = Instant::now() + VIZ_FRAME;
                if let Err(e) = self.viz_frame(&mut h) {
                    self.snap().error = Some(e.to_string());
                }
            }
            let wait = if self.viz.is_some() { Duration::from_millis(10) } else { Duration::from_millis(100) };
            match h.events(wait) {
                Ok(evs) => {
                    for ev in evs {
                        match ev {
                            Event::Battery(b) => {
                                if !on {
                                    next_check = Instant::now();
                                } else {
                                    self.battery(Some(b));
                                }
                            }
                            Event::GKeys(mask) => {
                                let pressed = mask & !held;
                                held = mask;
                                self.gkeys(&mut h, on, mask, pressed);
                            }
                            Event::Other(m) => {
                                // late reply to a visualizer LED write
                                let ours = Some(m.feature) == h.led_index() && m.function == 3 && m.swid == crate::hidpp::SWID_GUI;
                                if ours || m.feature == 0xff {
                                    self.viz_inflight = self.viz_inflight.saturating_sub(1);
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    self.set_link(Link::NoDongle, Some(format!("dongle perdu : {e}")));
                    return false;
                }
            }
        }
    }

    /// Headset just turned on: read capabilities, apply saved settings, publish state.
    fn connected(&mut self, h: &mut Headset) -> crate::hidpp::Result<()> {
        h.probe()?;
        self.viz_sent = (u32::MAX, u32::MAX);
        let name = h.name().unwrap_or_default();
        if let Some(v) = self.cfg.sidetone {
            h.set_sidetone(v)?;
        }
        if let Some(g) = self.cfg.eq.clone() {
            h.set_eq_gains(&g)?;
        }
        let zones: Vec<_> = h.zones.clone();
        let mut zs = Vec::new();
        for z in &zones {
            if let Some(l) = self.cfg.lights.get(&z.key()) {
                h.set_light(z.index, l)?;
            }
            zs.push(ZoneState {
                index: z.index,
                key: z.key(),
                label: z.label().into(),
                effects: z.effects.iter().map(|(k, _)| *k).collect(),
                light: h.light(z.index)?,
            });
        }
        if h.gkey_count > 0 {
            h.divert_gkeys(self.cfg.gkeys.divert)?;
        }
        let sidetone = h.sidetone()?;
        let gains = h.eq_gains()?;
        let mut s = self.snap();
        s.link = Link::On;
        s.error = None;
        s.name = name;
        s.sidetone = sidetone;
        s.eq = h.eq.clone();
        s.gains = gains;
        s.zones = zs;
        s.gkey_count = h.gkey_count;
        Ok(())
    }

    fn zone_key(&self, index: u8) -> Option<String> {
        self.snap().zones.iter().find(|z| z.index == index).map(|z| z.key.clone())
    }

    /// Handle one command; `h` is Some when the headset is on.
    fn command(&mut self, h: Option<&mut Headset>, c: Cmd) {
        let r = self.command_inner(h, c);
        let mut s = self.snap();
        s.error = r.err().map(|e| e.to_string());
    }

    fn command_inner(&mut self, mut h: Option<&mut Headset>, c: Cmd) -> crate::hidpp::Result<()> {
        match c {
            Cmd::Sidetone(v) => {
                self.cfg.sidetone = Some(v);
                if let Some(h) = h.as_deref_mut() {
                    h.set_sidetone(v)?;
                    self.snap().sidetone = v;
                }
            }
            Cmd::Eq(g, p) => {
                self.cfg.eq = Some(g.clone());
                self.cfg.eq_preset = p;
                if let Some(h) = h.as_deref_mut() {
                    h.set_eq_gains(&g)?;
                    let g = h.eq_gains()?;
                    self.snap().gains = g;
                }
            }
            Cmd::Light(z, l) => {
                if let Some(k) = self.zone_key(z) {
                    self.cfg.lights.insert(k, l);
                }
                self.lights_off = None;
                if let Some(h) = h.as_deref_mut() {
                    h.set_light(z, &l)?;
                    if let Some(zs) = self.snap().zones.iter_mut().find(|zs| zs.index == z) {
                        zs.light = l;
                    }
                }
            }
            Cmd::Divert(on) => {
                self.cfg.gkeys.divert = on;
                if let Some(h) = h.as_deref_mut() {
                    h.divert_gkeys(on)?;
                }
            }
            Cmd::Commands(v) => self.cfg.gkeys.commands = v,
            Cmd::Background(b) => self.cfg.background = b,
            Cmd::LowBattery(p) => self.cfg.low_battery = p,
            Cmd::Surround(s) => {
                let gains_only = s.enabled == self.cfg.surround.enabled && s.enabled;
                self.cfg.surround = s.clone();
                let _ = self.audio.send(AudioJob::Surround(s, gains_only));
            }
            Cmd::Mic(m) => {
                self.cfg.mic = m.clone();
                let _ = self.audio.send(AudioJob::Mic(m));
            }
            Cmd::MicVolume(v) => {
                let _ = self.audio.send(AudioJob::MicVolume(v));
            }
            Cmd::SaveEqPreset(name) => {
                let gains = self.cfg.eq.clone().unwrap_or_else(|| self.snap().gains.clone());
                self.cfg.eq_presets.retain(|p| p.name != name);
                self.cfg.eq_presets.push(EqPreset { name: name.clone(), gains });
                self.cfg.eq_preset = Some(name);
            }
            Cmd::DeleteEqPreset(name) => self.cfg.eq_presets.retain(|p| p.name != name),
            Cmd::SaveProfile(name, processes) => {
                let settings = self.cfg.settings();
                self.cfg.profiles.retain(|p| p.name != name);
                self.cfg.profiles.push(Profile { name: name.clone(), processes, settings });
                if self.cfg.active_profile.is_none() {
                    self.cfg.base = Some(self.cfg.settings());
                }
                self.cfg.active_profile = Some(name);
            }
            Cmd::SetProfileProcesses(name, processes) => {
                if let Some(p) = self.cfg.profiles.iter_mut().find(|p| p.name == name) {
                    p.processes = processes;
                }
            }
            Cmd::DeleteProfile(name) => {
                if self.cfg.active_profile.as_deref() == Some(&name) {
                    self.use_profile(h.as_deref_mut(), None)?;
                }
                self.cfg.profiles.retain(|p| p.name != name);
            }
            Cmd::UseProfile(p) => self.use_profile(h.as_deref_mut(), p)?,
            Cmd::AutoProfiles(b) => self.cfg.auto_profiles = b,
            Cmd::Viz(v) => {
                let restart = v.mode == VizMode::Off || v.sensitivity != self.cfg.viz.sensitivity;
                self.cfg.viz = v;
                if restart {
                    self.viz = None;
                }
                if self.cfg.viz.mode != VizMode::Off && self.viz.is_none() {
                    self.viz = Some(Analyzer::start(self.cfg.viz.sensitivity));
                }
                self.viz_sent = (u32::MAX, u32::MAX);
                if self.cfg.viz.mode == VizMode::Off {
                    // give the LEDs their normal lighting back
                    if let Some(h) = h.as_deref_mut() {
                        self.push_settings(h)?;
                    }
                }
            }
            Cmd::Action(a) => {
                self.save();
                return self.action(h, &a);
            }
        }
        self.save();
        Ok(())
    }

    /// Before switching away from a profile, remember edits made while it was active.
    fn remember_active(&mut self) {
        if let Some(name) = self.cfg.active_profile.clone() {
            let s = self.cfg.settings();
            if let Some(p) = self.cfg.profiles.iter_mut().find(|p| p.name == name) {
                p.settings = s;
            }
        } else {
            self.cfg.base = Some(self.cfg.settings());
        }
    }

    fn use_profile(&mut self, h: Option<&mut Headset>, name: Option<String>) -> crate::hidpp::Result<()> {
        if name == self.cfg.active_profile {
            return Ok(());
        }
        self.remember_active();
        let settings = match &name {
            Some(n) => match self.cfg.profiles.iter().find(|p| &p.name == n) {
                Some(p) => p.settings.clone(),
                None => return Ok(()),
            },
            None => self.cfg.base.clone().unwrap_or_else(|| self.cfg.settings()),
        };
        let surround_before = self.cfg.surround.enabled;
        self.cfg.set_settings(&settings);
        self.cfg.active_profile = name;
        if self.cfg.active_profile.is_none() {
            self.cfg.base = None;
        }
        if self.cfg.surround.enabled != surround_before {
            let _ = self.audio.send(AudioJob::Surround(self.cfg.surround.clone(), false));
        }
        self.save();
        if let Some(h) = h {
            self.push_settings(h)?;
        }
        Ok(())
    }

    /// Send sidetone / EQ / lights from the config to the headset.
    fn push_settings(&mut self, h: &mut Headset) -> crate::hidpp::Result<()> {
        if let Some(v) = self.cfg.sidetone {
            h.set_sidetone(v)?;
            self.snap().sidetone = v;
        }
        if let Some(g) = self.cfg.eq.clone() {
            h.set_eq_gains(&g)?;
            let g = h.eq_gains()?;
            self.snap().gains = g;
        }
        let zones = self.snap().zones.clone();
        for z in zones {
            if let Some(l) = self.cfg.lights.get(&z.key).copied() {
                h.set_light(z.index, &l)?;
                if let Some(zs) = self.snap().zones.iter_mut().find(|zs| zs.index == z.index) {
                    zs.light = l;
                }
            }
        }
        Ok(())
    }

    fn auto_profile(&mut self, h: Option<&mut Headset>) {
        if !self.cfg.auto_profiles || self.cfg.profiles.iter().all(|p| p.processes.is_empty()) {
            return;
        }
        let running = crate::config::running_processes();
        let want = self.cfg.profiles.iter().find(|p| p.matches(&running)).map(|p| p.name.clone());
        // only switch back to default if the active profile was an automatic one
        let active_is_auto = self
            .cfg
            .active_profile
            .as_ref()
            .and_then(|n| self.cfg.profiles.iter().find(|p| &p.name == n))
            .is_some_and(|p| !p.processes.is_empty());
        if want.is_some() && want != self.cfg.active_profile || want.is_none() && active_is_auto {
            if let Err(e) = self.use_profile(h, want) {
                self.snap().error = Some(e.to_string());
            }
        }
    }

    fn action(&mut self, h: Option<&mut Headset>, a: &str) -> crate::hidpp::Result<()> {
        match a.trim() {
            "" => {}
            "@surround" => {
                let running = self.snap().audio.surround_running;
                self.cfg.surround.enabled = !running;
                let _ = self.audio.send(AudioJob::Surround(self.cfg.surround.clone(), false));
                self.save();
            }
            "@profile-next" => {
                let names: Vec<Option<String>> =
                    std::iter::once(None).chain(self.cfg.profiles.iter().map(|p| Some(p.name.clone()))).collect();
                let i = names.iter().position(|n| *n == self.cfg.active_profile).unwrap_or(0);
                let next = names[(i + 1) % names.len()].clone();
                self.use_profile(h, next)?;
            }
            "@eq-next" => {
                let all: Vec<(String, Vec<i8>)> = PRESETS
                    .iter()
                    .map(|(n, g)| (n.to_string(), g.to_vec()))
                    .chain(self.cfg.eq_presets.iter().map(|p| (p.name.clone(), p.gains.clone())))
                    .collect();
                let i = all.iter().position(|(n, _)| Some(n) == self.cfg.eq_preset.as_ref()).map_or(0, |i| i + 1);
                let (n, g) = all[i % all.len()].clone();
                return self.command_inner(h, Cmd::Eq(g, Some(n)));
            }
            "@lights" => {
                let Some(h) = h else { return Ok(()) };
                if let Some(saved) = self.lights_off.take() {
                    for (z, l) in saved {
                        h.set_light(z, &l)?;
                        if let Some(zs) = self.snap().zones.iter_mut().find(|zs| zs.index == z) {
                            zs.light = l;
                        }
                    }
                } else {
                    let zones = self.snap().zones.clone();
                    let off = Light { effect: EffectKind::Off, ..Light::default() };
                    for z in &zones {
                        h.set_light(z.index, &off)?;
                    }
                    let mut s = self.snap();
                    for zs in s.zones.iter_mut() {
                        zs.light = off;
                    }
                    drop(s);
                    self.lights_off = Some(zones.iter().map(|z| (z.index, z.light)).collect());
                }
            }
            cmd => match std::process::Command::new("sh").arg("-c").arg(cmd).spawn() {
                // reap in the background so no zombie is left behind
                Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
                Err(e) => eprintln!("« {cmd} » n'a pas pu être lancé : {e}"),
            },
        }
        Ok(())
    }

    /// One visualizer frame: compute the colours and send the zones that changed.
    fn viz_frame(&mut self, h: &mut Headset) -> crate::hidpp::Result<()> {
        let Some(a) = &self.viz else { return Ok(()) };
        let lv = *a.levels.lock().unwrap();
        let (logo, strips) = crate::viz::colors(&self.cfg.viz, &lv);
        let mut zones = self.snap().zones.clone();
        // strips first: when only one slot is free they get it
        zones.sort_by_key(|z| z.key == "logo");
        // replies lost (headset off…): do not stay blocked
        if self.viz_inflight > 0 && self.viz_last_send.elapsed() > Duration::from_millis(300) {
            self.viz_inflight = 0;
        }
        for z in zones {
            let (c, last) = match z.key.as_str() {
                "logo" => (logo, self.viz_sent.0),
                _ => (strips, self.viz_sent.1),
            };
            if last != u32::MAX && crate::viz::color_delta(c, last) < 6 {
                continue;
            }
            if self.viz_inflight >= VIZ_MAX_INFLIGHT {
                continue; // radio busy: the next frame sends the newest colour
            }
            h.set_light_nowait(z.index, &Light { effect: EffectKind::Static, color: c, ..Light::default() })?;
            self.viz_inflight += 1;
            self.viz_last_send = Instant::now();
            if z.key == "logo" {
                self.viz_sent.0 = c;
            } else {
                self.viz_sent.1 = c;
            }
        }
        Ok(())
    }

    fn battery(&self, b: Option<Battery>) {
        let mut s = self.snap();
        s.link = Link::On;
        if b.is_some() {
            s.battery = b;
        }
    }

    fn gkeys(&mut self, h: &mut Headset, on: bool, mask: u16, pressed: u16) {
        {
            let mut s = self.snap();
            s.gkeys_held = mask;
            s.gkey_presses += pressed.count_ones() as u64;
        }
        if !self.cfg.gkeys.divert {
            return;
        }
        for k in 0..16 {
            if pressed & (1 << k) == 0 {
                continue;
            }
            let cmd = self.cfg.gkeys.commands.get(k).cloned().unwrap_or_default();
            if let Err(e) = self.action(on.then_some(&mut *h), &cmd) {
                self.snap().error = Some(e.to_string());
            }
        }
    }
}
