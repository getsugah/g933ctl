//! Command-line interface: `g933ctl <command>`.

use g933ctl::audio;
use g933ctl::config::{Config, PRESETS};
use g933ctl::g933::{EffectKind, Headset, Light};
use g933ctl::hidpp::{self, Result};
use std::time::Duration;

pub const HELP: &str = "\
g933ctl — casque Logitech G933 / G935

Sans argument : ouvre l'application.

Commandes :
  status                         état du casque (batterie, sidetone, égaliseur, éclairage)
  battery                        batterie seule (pour une barre d'état)
  sidetone <0-100>               retour du micro dans le casque
  eq <préréglage>                Plat, Basses+, FPS, Musique, Films, Voix
  eq <g1> … <g10>                gains en dB (32 Hz … 16 kHz), de -12 à +12
  light <logo|strips|all> off
  light <zone> static <#rrggbb>
  light <zone> breathe <#rrggbb> [période ms] [intensité %]
  light <zone> cycle [période ms] [intensité %]
  gkeys                          affiche les appuis sur G1-G3 (Ctrl+C pour quitter)
  surround on|off                surround virtuel 7.1 (sortie PipeWire « G933 Surround 7.1 »)
  surround levels <8 valeurs %>  niveaux FL FR FC LFE RL RR SL SR (défaut 70)
  surround hrir <fichier.wav|kemar>  signature : fichier HeSuVi 14 canaux, ou KEMAR inclus
  surround mode jeux|musique     musique : avant gauche/droite/centre en direct, seuls
                                 l'arrière et les côtés sont spatialisés
  surround preamp <dB>           préamplification de sortie, -12 à +12 (défaut 0)
  surround compensation on|off   compense l'écart de volume entre les modes
  surround remove                retire complètement le filtre  mic volume [0-150]             volume du micro
  mic denoise on|off             réduction de bruit (source « G933 Micro (réduction de bruit) »)
  mic agc on|off                 réglage automatique du gain du micro
  features                       liste brute des fonctions HID++

Les réglages passés ici sont aussi enregistrés et réappliqués à chaque allumage
quand l'application tourne.
";

fn open() -> Result<Headset> {
    let Some((path, pid)) = Headset::find() else {
        eprintln!("dongle G933/G935 introuvable");
        std::process::exit(1)
    };
    let mut h = Headset::open(&path, pid).map_err(|e| {
        if let hidpp::Error::Io(io) = &e {
            if io.kind() == std::io::ErrorKind::PermissionDenied {
                eprintln!(
                    "accès refusé à {} :\n  1. débranchez et rebranchez le dongle (la règle udev du paquet s'applique au branchement) ;\n  2. sinon : sudo udevadm trigger --subsystem-match=hidraw --action=change ;\n  3. Debian/Ubuntu : votre utilisateur doit être dans le groupe plugdev (id -nG), puis reconnectez-vous.",
                    path.display()
                );
                std::process::exit(1)
            }
        }
        e
    })?;
    h.dev.swid = hidpp::SWID_CLI;
    Ok(h)
}

fn audio_err(e: String) -> hidpp::Error {
    hidpp::Error::Io(std::io::Error::other(format!("PipeWire : {e}")))
}

fn color(s: &str) -> u32 {
    u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or_else(|_| die(&format!("couleur invalide : {s}")))
}

fn num<T: std::str::FromStr>(s: Option<&String>, d: T) -> T {
    s.map(|s| s.parse().unwrap_or_else(|_| die(&format!("nombre invalide : {s}")))).unwrap_or(d)
}

fn die(m: &str) -> ! {
    eprintln!("{m}");
    std::process::exit(2)
}

fn hex(c: u32) -> String {
    format!("#{c:06x}")
}

fn describe(l: &Light) -> String {
    match l.effect {
        EffectKind::Off => "éteint".into(),
        EffectKind::Static => format!("fixe {}", hex(l.color)),
        EffectKind::Breathe => format!("respiration {} {} ms {} %", hex(l.color), l.period_ms, l.intensity),
        EffectKind::Cycle => format!("arc-en-ciel {} ms {} %", l.period_ms, l.intensity),
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut cfg = Config::load();
    match a.as_slice() {
        ["help" | "-h" | "--help"] => print!("{HELP}"),
        ["--version" | "version"] => println!("g933ctl {}", env!("CARGO_PKG_VERSION")),
        ["features"] => {
            let mut h = open()?;
            for (i, f) in h.dev.features()? {
                println!("{i:2}  0x{f:04x}");
            }
        }
        ["battery"] => {
            let mut h = open()?;
            match h.battery()? {
                Some(b) => println!("{} %{}", b.percent, if b.charging { " (en charge)" } else { "" }),
                None => println!("inconnue"),
            }
        }
        ["status"] => {
            let mut h = open()?;
            println!("{} ({})", h.name()?, h.dev.path.display());
            match h.battery() {
                Err(e) if g933ctl::g933::is_headset_off(&e) => {
                    println!("casque éteint ou hors de portée");
                    return Ok(());
                }
                r => {
                    let b = r?;
                    if let Some(b) = b {
                        println!("batterie   {} % ({} mV){}", b.percent, b.millivolts, if b.charging { ", en charge" } else { "" });
                    }
                }
            }
            println!("sidetone   {}", h.sidetone()?);
            h.probe()?;
            let info = h.eq.clone().unwrap_or_default();
            let g = h.eq_gains()?;
            let bands: Vec<String> = info
                .bands
                .iter()
                .zip(&g)
                .map(|(f, g)| if *f >= 1000 { format!("{}k:{g:+}", f / 1000) } else { format!("{f}:{g:+}") })
                .collect();
            println!("égaliseur  {}", bands.join(" "));
            for z in h.zones.clone() {
                println!("{:<10} {}", z.key(), describe(&h.light(z.index)?));
            }
            println!("touches G  {}", h.gkey_count);
        }
        ["sidetone", v] => {
            let v: u8 = num(Some(&v.to_string()), 0).min(100);
            open()?.set_sidetone(v)?;
            cfg.sidetone = Some(v);
        }
        ["eq", rest @ ..] if !rest.is_empty() => {
            let (gains, preset) = if rest.len() == 1 {
                let p = PRESETS
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(rest[0]))
                    .unwrap_or_else(|| die(&format!("préréglage inconnu : {}", rest[0])));
                (p.1.to_vec(), Some(p.0.to_string()))
            } else {
                (rest.iter().map(|s| num(Some(&s.to_string()), 0i8)).collect(), None)
            };
            let mut h = open()?;
            h.set_eq_gains(&gains)?;
            cfg.eq = Some(h.eq_gains()?);
            cfg.eq_preset = preset;
        }
        ["light", zone, effect, rest @ ..] => {
            let kind = EffectKind::parse(effect).unwrap_or_else(|| die(&format!("effet inconnu : {effect}")));
            let rest: Vec<String> = rest.iter().map(|s| s.to_string()).collect();
            let d = Light::default();
            let l = match kind {
                EffectKind::Off => Light { effect: kind, ..d },
                EffectKind::Static => Light { effect: kind, color: color(rest.first().map_or("ffffff", |s| s)), ..d },
                EffectKind::Breathe => Light {
                    effect: kind,
                    color: color(rest.first().map_or("00b6ff", |s| s)),
                    period_ms: num(rest.get(1), 4000),
                    intensity: num(rest.get(2), 100),
                },
                EffectKind::Cycle => Light { effect: kind, period_ms: num(rest.first(), 10000), intensity: num(rest.get(1), 100), ..d },
            };
            let mut h = open()?;
            h.probe()?;
            let zones: Vec<_> = h.zones.iter().filter(|z| *zone == "all" || z.key() == *zone).cloned().collect();
            if zones.is_empty() {
                die(&format!("zone inconnue : {zone} (logo, strips ou all)"));
            }
            for z in zones {
                h.set_light(z.index, &l)?;
                cfg.lights.insert(z.key(), l);
            }
        }
        ["gkeys"] => {
            let mut h = open()?;
            h.divert_gkeys(true)?;
            println!("touches G détournées : appuyez sur G1-G3 (Ctrl+C pour quitter)");
            let mut held = 0u16;
            loop {
                for ev in h.events(Duration::from_secs(1))? {
                    match ev {
                        g933ctl::g933::Event::GKeys(m) => {
                            for k in 0..16 {
                                if m & !held & (1 << k) != 0 {
                                    println!("G{} pressée", k + 1);
                                }
                            }
                            held = m;
                        }
                        g933ctl::g933::Event::Other(m) => {
                            println!("événement fonction {} fn {} : {:02x?}", m.feature, m.function, &m.params[..6])
                        }
                        _ => {}
                    }
                }
            }
        }
        ["surround", v @ ("on" | "off")] => {
            cfg.surround.enabled = *v == "on";
            audio::apply_surround(&cfg.surround).map_err(audio_err)?;
        }
        ["surround", "mode", m @ ("musique" | "music" | "jeux" | "games")] => {
            cfg.surround.music = matches!(*m, "musique" | "music");
            if cfg.surround.enabled {
                audio::set_surround_gains(&cfg.surround).map_err(audio_err)?;
            }
        }
        ["surround", what @ ("preamp" | "compensation"), rest @ ..] => {
            match (*what, rest) {
                ("preamp", [db]) => cfg.surround.preamp_db = num::<f32>(Some(&db.to_string()), 0.0).clamp(-12.0, 12.0),
                ("compensation", [v @ ("on" | "off")]) => cfg.surround.level_match = *v == "on",
                _ => die(HELP),
            }
            if cfg.surround.enabled {
                audio::set_surround_gains(&cfg.surround).map_err(audio_err)?;
            }
        }
        ["debug-meter", secs] => {
            let input = audio::node_by_name(audio::SURROUND_NODE).map(|n| n.name);
            let output = audio::headset_node("Audio/Sink").map(|n| n.name);
            println!("entrées : {input:?}\nsortie  : {output:?}");
            let m = g933ctl::meter::Meter::start(input, output);
            let end = std::time::Instant::now() + Duration::from_secs(num(Some(&secs.to_string()), 5));
            while std::time::Instant::now() < end {
                std::thread::sleep(Duration::from_millis(1000));
                let fmt = |v: &[g933ctl::meter::Chan]| {
                    v.iter()
                        .map(|c| format!("{:5.1}/{:5.1}{}{}", c.rms_db, c.hold_db, if c.clips > 0 { format!(" SAT{}", c.clips) } else { String::new() }, if c.silent { " ·" } else { "" }))
                        .collect::<Vec<_>>()
                        .join(" | ")
                };
                println!("in  {}", fmt(&m.inputs.lock().unwrap()));
                println!("out {}", fmt(&m.outputs.lock().unwrap()));
            }
            return Ok(());
        }
        ["debug-viz-leds", secs, rest @ ..] => {
            let nowait = rest.first() == Some(&"nowait");
            // drives the real LEDs from the music for a while, measures the HID round-trips,
            // then restores the lighting found at start
            let mut h = open()?;
            h.probe()?;
            let zones = h.zones.clone();
            let saved: Vec<(u8, Light)> = zones.iter().map(|z| Ok((z.index, h.light(z.index)?))).collect::<Result<_>>()?;
            let a = g933ctl::viz::Analyzer::start(1.0);
            let vcfg = g933ctl::viz::VizConfig { mode: g933ctl::viz::VizMode::Spectrum, ..Default::default() };
            let start = std::time::Instant::now();
            let end = start + Duration::from_secs(num(Some(&secs.to_string()), 15));
            let (mut frames, mut writes, mut worst, mut total) = (0u32, 0u32, Duration::ZERO, Duration::ZERO);
            let mut last = (u32::MAX, u32::MAX);
            let (mut acks, mut errors, mut last_err) = (0u32, 0u32, Vec::new());
            let (mut inflight, mut skipped, mut traced) = (0u32, 0u32, 0u32);
            while std::time::Instant::now() < end {
                let t = std::time::Instant::now();
                let l = *a.levels.lock().unwrap();
                let (logo, strips) = g933ctl::viz::colors(&vcfg, &l);
                // strips first: when only one slot is free they get it
                let mut order: Vec<_> = zones.iter().collect();
                order.sort_by_key(|z| z.key() == "logo");
                for z in order {
                    let (c, prev) = if z.key() == "logo" { (logo, &mut last.0) } else { (strips, &mut last.1) };
                    if *prev != u32::MAX && g933ctl::viz::color_delta(c, *prev) < 6 {
                        continue;
                    }
                    if nowait && inflight >= 2 {
                        skipped += 1;
                        continue;
                    }
                    let w = std::time::Instant::now();
                    let l = Light { effect: EffectKind::Static, color: c, ..Light::default() };
                    if nowait {
                        h.set_light_nowait(z.index, &l)?;
                        inflight += 1;
                    } else {
                        h.set_light(z.index, &l)?;
                    }
                    let d = w.elapsed();
                    worst = worst.max(d);
                    total += d;
                    writes += 1;
                    *prev = c;
                }
                frames += 1;
                if nowait {
                    for ev in h.events(Duration::ZERO)? {
                        if let g933ctl::g933::Event::Other(m) = ev {
                            if std::env::var_os("G933CTL_TRACE").is_some() && traced < 25 {
                                traced += 1;
                                eprintln!("msg feat {} fn {} swid {:#x} {:02x?}", m.feature, m.function, m.swid, &m.params[..6]);
                            }
                            if Some(m.feature) == h.led_index() && m.function == 3 && m.swid == h.dev.swid {
                                acks += 1;
                                inflight = inflight.saturating_sub(1);
                            } else if m.feature == 0xff {
                                errors += 1;
                                inflight = inflight.saturating_sub(1);
                                last_err = m.params[0..3].to_vec();
                            }
                        }
                    }
                }
                let spent = t.elapsed();
                if spent < Duration::from_millis(40) {
                    std::thread::sleep(Duration::from_millis(40) - spent);
                }
            }
            let secs = start.elapsed().as_secs_f32();
            if nowait {
                // late replies
                for ev in h.events(Duration::from_millis(500))? {
                    if let g933ctl::g933::Event::Other(m) = ev {
                        if Some(m.feature) == h.led_index() && m.function == 3 && m.swid == h.dev.swid {
                            acks += 1;
                        } else if m.feature == 0xff {
                            errors += 1;
                        }
                    }
                }
                println!("sans attente (2 en vol max) : {acks} réponses OK, {errors} erreurs {last_err:02x?}, {skipped} mises à jour sautées (radio occupée)");
            }
            for (z, l) in &saved {
                h.set_light(*z, l)?;
            }
            println!(
                "{frames} images en {secs:.1} s ({:.1} img/s), {writes} écritures LED, durée moyenne {:.1} ms, pire {:.1} ms ; éclairage d'origine remis",
                frames as f32 / secs,
                if writes > 0 { total.as_secs_f32() * 1000.0 / writes as f32 } else { 0.0 },
                worst.as_secs_f32() * 1000.0
            );
            return Ok(());
        }
        ["debug-led-rate", secs] => {
            // passive, sends nothing: counts the headset's replies to the app's LED writes
            // (G933 LED feature index 4, function 3, GUI swid)
            let Some((path, _)) = Headset::find() else { die("dongle introuvable") };
            let mut d = hidpp::Device::open(&path).map_err(hidpp::Error::Io)?;
            let n = num(Some(&secs.to_string()), 10u64);
            let mut counts = Vec::new();
            for _ in 0..n {
                let end = std::time::Instant::now() + Duration::from_secs(1);
                let mut c = 0;
                while std::time::Instant::now() < end {
                    for m in d.poll_events(Duration::from_millis(50)).map_err(hidpp::Error::Io)? {
                        if m.feature == 4 && m.function == 3 && m.swid == hidpp::SWID_GUI {
                            c += 1;
                        }
                    }
                }
                counts.push(c);
            }
            let avg = counts.iter().sum::<u32>() as f32 / counts.len() as f32;
            println!("écritures LED de l'application par seconde : {counts:?} → moyenne {avg:.1}/s");
            return Ok(());
        }
        ["debug-viz", secs] => {
            let a = g933ctl::viz::Analyzer::start(1.0);
            let cfg = g933ctl::viz::VizConfig { mode: g933ctl::viz::VizMode::Spectrum, ..Default::default() };
            let end = std::time::Instant::now() + Duration::from_secs(num(Some(&secs.to_string()), 5));
            while std::time::Instant::now() < end {
                std::thread::sleep(Duration::from_millis(200));
                let l = *a.levels.lock().unwrap();
                let (logo, strips) = g933ctl::viz::colors(&cfg, &l);
                println!(
                    "niveau {:.2} graves {:.2} médiums {:.2} aigus {:.2} → logo #{logo:06x} bandes #{strips:06x}",
                    l.level, l.bass, l.mid, l.treble
                );
            }
            return Ok(());
        }
        ["surround", "remove"] => {
            cfg.surround.enabled = false;
            audio::remove_surround().map_err(audio_err)?;
        }
        ["surround", "hrir", f] => {
            cfg.surround.hrir = if *f == "kemar" { None } else { Some(audio::import_hrir(std::path::Path::new(f)).map_err(audio_err)?) };
            if cfg.surround.enabled {
                audio::apply_surround(&cfg.surround).map_err(audio_err)?;
            }
        }
        ["surround", "levels", rest @ ..] if rest.len() == 8 => {
            for (g, v) in cfg.surround.gains.iter_mut().zip(rest) {
                *g = num::<f32>(Some(&v.to_string()), 50.0).clamp(0.0, 200.0) / 100.0;
            }
            if cfg.surround.enabled {
                audio::set_surround_gains(&cfg.surround).map_err(audio_err)?;
            }
        }
        ["surround"] | ["surround", "status"] => {
            let on = audio::node_by_name(audio::SURROUND_NODE).is_some();
            println!("surround {}", if on { "actif" } else { "inactif" });
            let s = &cfg.surround;
            let mode: &str = if s.music {
                "Musique"
            } else {
                "Jeux / films"
            };
            println!("mode {mode}, préampli {:+.1} dB, compensation {}", s.preamp_db, if s.level_match { "oui" } else { "non" });
            if let Some(c) = audio::compensation_db(s) {
                println!("compensation calculée pour ce mode : {c:+.2} dB");
            }
            for ((sp, name), g) in audio::SPEAKERS.iter().zip(s.gains) {
                println!("  {sp:<4} {name:<15} {:.0} %", g * 100.0);
            }
        }
        ["debug-surround-conf", hrir, target @ ..] => {
            let ch = audio::wav_channels(std::path::Path::new(hrir)).unwrap_or(16);
            print!("{}", audio::surround_config(&cfg.surround, hrir, ch, target.first().copied()));
            return Ok(());
        }
        ["debug-mic-conf", target @ ..] => {
            let m = audio::MicFx { noise_reduction: true, auto_gain: false };
            print!("{}", audio::mic_config(&m, target.first().copied()));
            return Ok(());
        }
        ["mic", "volume", v] => audio::set_mic_volume(num(Some(&v.to_string()), 100)).map_err(audio_err)?,
        ["mic", "volume"] => println!("{} %", audio::mic_volume().map_or("?".into(), |v| v.to_string())),
        ["mic", what @ ("denoise" | "agc"), v @ ("on" | "off")] => {
            if *what == "denoise" {
                cfg.mic.noise_reduction = *v == "on";
            } else {
                cfg.mic.auto_gain = *v == "on";
            }
            audio::apply_mic(&cfg.mic).map_err(audio_err)?;
        }
        _ => die(HELP),
    }
    if cfg != Config::load() {
        if let Err(e) = cfg.save() {
            eprintln!("réglage appliqué mais non enregistré : {e}");
        }
    }
    Ok(())
}
