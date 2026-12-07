//! Background worker that owns the dongle. The GUI sends `Cmd`s and reads `Snapshot`s.

use crate::config::Config;
use crate::g933::{self, Battery, EffectKind, EqInfo, Event, Headset, Light};
use crate::hidpp::Error;
use serde::Serialize;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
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
}

pub type Shared = Arc<Mutex<Snapshot>>;

pub fn spawn() -> (Shared, Sender<Cmd>) {
    let cfg = Config::load();
    let shared: Shared = Arc::new(Mutex::new(Snapshot { cfg: cfg.clone(), ..Default::default() }));
    let (tx, rx) = std::sync::mpsc::channel();
    let s = shared.clone();
    std::thread::Builder::new().name("g933-device".into()).spawn(move || Worker { shared: s, rx, cfg }.run()).unwrap();
    (shared, tx)
}

struct Worker {
    shared: Shared,
    rx: Receiver<Cmd>,
    cfg: Config,
}

const BATTERY_POLL: Duration = Duration::from_secs(30);
const OFF_POLL: Duration = Duration::from_secs(2);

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
                if self.drain_offline() {
                    return;
                }
                std::thread::sleep(OFF_POLL);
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
                            format!("accès refusé à {} — règle udev absente ?", path.display())
                        }
                        _ => e.to_string(),
                    };
                    self.set_link(Link::NoDongle, Some(msg));
                    if self.drain_offline() {
                        return;
                    }
                    std::thread::sleep(OFF_POLL);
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

    /// Handle commands while no headset is reachable (settings are saved and applied later).
    /// Returns true when the GUI is gone.
    fn drain_offline(&mut self) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(c) => self.store(&c),
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => return true,
            }
        }
    }

    /// Record a command in the config.
    fn store(&mut self, c: &Cmd) {
        match c {
            Cmd::Sidetone(v) => self.cfg.sidetone = Some(*v),
            Cmd::Eq(g, p) => {
                self.cfg.eq = Some(g.clone());
                self.cfg.eq_preset = p.clone();
            }
            Cmd::Light(z, l) => {
                let key = self.snap().zones.iter().find(|zz| zz.index == *z).map(|zz| zz.key.clone());
                if let Some(k) = key {
                    self.cfg.lights.insert(k, *l);
                }
            }
            Cmd::Divert(on) => self.cfg.gkeys.divert = *on,
            Cmd::Commands(v) => self.cfg.gkeys.commands = v.clone(),
            Cmd::Background(b) => self.cfg.background = *b,
            Cmd::LowBattery(p) => self.cfg.low_battery = *p,
        }
        self.save();
    }

    /// One dongle session; returns true when the GUI is gone.
    fn session(&mut self, mut h: Headset) -> bool {
        let mut on = false;
        let mut next_check = Instant::now();
        let mut held: u16 = 0;
        loop {
            // headset presence / battery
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
            // commands from the GUI
            loop {
                match self.rx.try_recv() {
                    Ok(c) => {
                        self.store(&c);
                        if on {
                            if let Err(e) = self.apply(&mut h, &c) {
                                self.snap().error = Some(e.to_string());
                            }
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        let _ = h.divert_gkeys(false);
                        return true;
                    }
                }
            }
            // events
            match h.events(Duration::from_millis(100)) {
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
                                self.gkeys(mask, pressed);
                            }
                            Event::Other(_) => {}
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

    fn apply(&mut self, h: &mut Headset, c: &Cmd) -> crate::hidpp::Result<()> {
        match c {
            Cmd::Sidetone(v) => {
                h.set_sidetone(*v)?;
                self.snap().sidetone = *v;
            }
            Cmd::Eq(g, _) => {
                h.set_eq_gains(g)?;
                let g = h.eq_gains()?;
                self.snap().gains = g;
            }
            Cmd::Light(z, l) => {
                h.set_light(*z, l)?;
                let mut s = self.snap();
                if let Some(zs) = s.zones.iter_mut().find(|zs| zs.index == *z) {
                    zs.light = *l;
                }
            }
            Cmd::Divert(on) => h.divert_gkeys(*on)?,
            _ => {}
        }
        self.snap().error = None;
        Ok(())
    }

    fn battery(&self, b: Option<Battery>) {
        let mut s = self.snap();
        s.link = Link::On;
        if b.is_some() {
            s.battery = b;
        }
    }

    fn gkeys(&self, mask: u16, pressed: u16) {
        {
            let mut s = self.snap();
            s.gkeys_held = mask;
            s.gkey_presses += pressed.count_ones() as u64;
        }
        for k in 0..16 {
            if pressed & (1 << k) == 0 {
                continue;
            }
            let cmd = self.cfg.gkeys.commands.get(k).cloned().unwrap_or_default();
            if self.cfg.gkeys.divert && !cmd.trim().is_empty() {
                match std::process::Command::new("sh").arg("-c").arg(&cmd).spawn() {
                    // reap in the background so no zombie is left behind
                    Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
                    Err(e) => eprintln!("G{} : « {cmd} » n'a pas pu être lancé : {e}", k + 1),
                }
            }
        }
    }
}
