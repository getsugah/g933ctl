//! Cards added in 0.2: virtual surround, microphone, profiles, custom EQ presets.

use super::{card, label, tile, Debounce, Ui};
use adw::prelude::*;
use g933ctl::audio::{MicFx, Surround, SPEAKERS};
use g933ctl::config::PRESETS;
use g933ctl::service::{Cmd, Snapshot};
use g933ctl::viz::{VizConfig, VizMode};
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;

pub struct More {
    pub viz_card: gtk::Box,
    viz_tiles: Vec<(VizMode, gtk::Button)>,
    viz_color: gtk::ColorDialogButton,
    viz_sens: gtk::Scale,
    viz_deb: Debounce,
    pub surround_card: gtk::Box,
    pub mic_card: gtk::Box,
    pub profiles_card: gtk::Box,
    /// Row appended to the equalizer card.
    pub eq_row: gtk::Box,

    sur_on: gtk::Button,
    sur_off: gtk::Button,
    /// Always-visible surround button in the window header.
    pub header_toggle: gtk::Button,
    sur_games: gtk::Button,
    sur_music: gtk::Button,
    sur_spatial: gtk::Button,
    sp_box: gtk::Box,
    sp_width: gtk::Scale,
    sp_width_v: gtk::Label,
    sp_rear: gtk::Scale,
    sp_rear_v: gtk::Label,
    pre: gtk::Scale,
    pre_v: gtk::Label,
    comp: gtk::Switch,
    comp_v: gtk::Label,
    comp_cache: RefCell<(String, String)>,
    sur_kemar: gtk::Button,
    sur_file: gtk::Button,
    sur_file_label: gtk::Label,
    sur_status: gtk::Label,
    sur_scales: Vec<(gtk::Scale, gtk::Label)>,
    sur_reset: gtk::Button,
    sur_deb: Debounce,

    mic_vol: gtk::Scale,
    mic_vol_v: gtk::Label,
    mic_nr: gtk::Switch,
    mic_agc: gtk::Switch,
    mic_status: gtk::Label,
    mic_deb: Debounce,

    prof_tiles: gtk::Box,
    prof_sig: RefCell<String>,
    prof_name: gtk::Entry,
    prof_procs: gtk::Entry,
    prof_save: gtk::Button,
    prof_delete: gtk::Button,
    prof_auto: gtk::Switch,
    prof_deb: Debounce,

    pub eq_custom: gtk::Box,
    eq_sig: RefCell<String>,
    eq_name: gtk::Entry,
    eq_save: gtk::Button,
    eq_delete: gtk::Button,
}

fn switch_row(text: &str, sub: &str) -> (gtk::Box, gtk::Switch) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let t = gtk::Box::new(gtk::Orientation::Vertical, 2);
    t.set_hexpand(true);
    t.append(&label(text, "row-title"));
    if !sub.is_empty() {
        t.append(&label(sub, "muted wrap"));
    }
    let sw = gtk::Switch::new();
    sw.set_valign(gtk::Align::Center);
    row.append(&t);
    row.append(&sw);
    (row, sw)
}

fn csv(s: &str) -> Vec<String> {
    s.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

impl More {
    pub fn new() -> Self {
        // Audio visualizer
        let (vc, _) = card("Éclairage audio (LIGHTSYNC)", "accent-teal");
        vc.append(&label("Les LED suivent ce que joue la sortie audio : musique, jeux, films. Votre éclairage habituel revient quand c'est éteint.", "muted wrap"));
        let vt = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        vt.add_css_class("tiles");
        vt.set_homogeneous(true);
        let mut viz_tiles = Vec::new();
        for (m, l) in [(VizMode::Off, "Éteint"), (VizMode::Pulse, "Pulsation"), (VizMode::Spectrum, "Spectre")] {
            let t = tile(l);
            vt.append(&t);
            viz_tiles.push((m, t));
        }
        vc.append(&vt);
        vc.append(&label("Pulsation : tout bat au rythme, dans votre couleur. Spectre : le logo bat sur les basses, les bandes passent du rouge (graves) au vert (voix) et au bleu (aigus).", "muted wrap"));
        let crow = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let cl = label("Couleur", "row-title");
        cl.set_hexpand(true);
        let viz_color = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build()));
        crow.append(&cl);
        crow.append(&viz_color);
        vc.append(&crow);
        vc.append(&label("Sensibilité", "row-title"));
        let viz_sens = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.5, 2.0, 0.1);
        viz_sens.set_draw_value(false);
        vc.append(&viz_sens);

        // Surround
        let (sc, _) = card("Surround virtuel 7.1", "accent-orange");
        sc.append(&label(
            "Crée la sortie audio « G933 Surround 7.1 » : les jeux et films en 5.1 / 7.1 sont restitués en son binaural, comme le DTS Headphone:X de G HUB.",
            "muted wrap",
        ));
        let onoff = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        onoff.add_css_class("tiles");
        onoff.set_homogeneous(true);
        let sur_on = tile("Activé");
        let sur_off = tile("Désactivé");
        onoff.append(&sur_on);
        onoff.append(&sur_off);
        sc.append(&onoff);
        let header_toggle = gtk::Button::with_label("Surround 7.1");
        header_toggle.add_css_class("tile");
        header_toggle.set_valign(gtk::Align::Center);
        header_toggle.set_tooltip_text(Some("Activer / désactiver le surround virtuel 7.1"));
        let mode = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        mode.add_css_class("tiles");
        mode.set_homogeneous(true);
        let sur_games = tile("Jeux / films");
        let sur_music = tile("Musique");
        let sur_spatial = tile("Spatial (expérimental)");
        mode.append(&sur_games);
        mode.append(&sur_music);
        mode.append(&sur_spatial);
        sc.append(&label("Mode", "row-title"));
        sc.append(&mode);
        sc.append(&label("Musique : l'avant gauche / droite et le centre arrivent en direct (son « rond » de la stéréo), seuls l'arrière et les côtés sont spatialisés.", "muted wrap"));
        let sp_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        sp_box.append(&label("Spatial : le centre de la stéréo (voix) reste en direct, la différence gauche − droite part vers les enceintes virtuelles des côtés et de l'arrière.", "muted wrap"));
        let slider = |title: &str, max: f64| {
            let h = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let l = label(title, "row-title");
            l.set_hexpand(true);
            let v = label("", "value");
            h.append(&l);
            h.append(&v);
            let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, max, 5.0);
            s.set_draw_value(false);
            s.add_css_class("orange-scale");
            (h, s, v)
        };
        let (h1, sp_width, sp_width_v) = slider("Largeur (part spatialisée)", 100.0);
        let (h2, sp_rear, sp_rear_v) = slider("Vers l'arrière", 100.0);
        sp_box.append(&h1);
        sp_box.append(&sp_width);
        sp_box.append(&h2);
        sp_box.append(&sp_rear);
        sc.append(&sp_box);
        let sig = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        sig.add_css_class("tiles");
        sig.set_homogeneous(true);
        let sur_kemar = tile("KEMAR (inclus)");
        let sur_file = tile("Fichier HeSuVi…");
        sig.append(&sur_kemar);
        sig.append(&sur_file);
        sc.append(&label("Signature (réponse d'oreille)", "row-title"));
        sc.append(&sig);
        let sur_file_label = label("", "muted wrap");
        sc.append(&sur_file_label);
        let sur_status = label("", "value");
        sc.append(&sur_status);
        let grid = gtk::Grid::new();
        grid.set_column_spacing(16);
        grid.set_row_spacing(6);
        grid.set_column_homogeneous(true);
        let mut sur_scales = Vec::new();
        for (i, (_, name)) in SPEAKERS.iter().enumerate() {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let h = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let l = label(name, "muted");
            l.set_hexpand(true);
            let v = label("", "value");
            h.append(&l);
            h.append(&v);
            let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 150.0, 5.0);
            s.set_draw_value(false);
            s.add_css_class("orange-scale");
            b.append(&h);
            b.append(&s);
            grid.attach(&b, (i % 2) as i32, (i / 2) as i32, 1, 1);
            sur_scales.push((s, v));
        }
        sc.append(&grid);
        let sur_reset = gtk::Button::with_label("Niveaux par défaut");
        sur_reset.add_css_class("tile");
        sur_reset.set_halign(gtk::Align::Start);
        sc.append(&sur_reset);
        let ph = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let pl = label("Préamplification", "row-title");
        pl.set_hexpand(true);
        let pre_v = label("", "value");
        ph.append(&pl);
        ph.append(&pre_v);
        let pre = gtk::Scale::with_range(gtk::Orientation::Horizontal, -12.0, 12.0, 0.5);
        pre.set_draw_value(false);
        pre.add_mark(0.0, gtk::PositionType::Bottom, None);
        pre.add_css_class("orange-scale");
        sc.append(&ph);
        sc.append(&pre);
        let (crow, comp) = switch_row("Compenser le volume entre les modes", "Ramène chaque mode au niveau de la stéréo directe (surround coupé). Désactivé par défaut.");
        sc.append(&crow);
        let comp_v = label("", "muted");
        sc.append(&comp_v);

        // Microphone
        let (mc, _) = card("Micro", "accent-teal");
        let vh = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let vl = label("Volume du micro", "row-title");
        vl.set_hexpand(true);
        let mic_vol_v = label("--", "value");
        vh.append(&vl);
        vh.append(&mic_vol_v);
        let mic_vol = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 150.0, 1.0);
        mic_vol.set_draw_value(false);
        mc.append(&vh);
        mc.append(&mic_vol);
        let (r1, mic_nr) = switch_row("Réduction de bruit", "Filtre WebRTC : clavier, ventilateurs, souffle. Crée la source « G933 Micro (réduction de bruit) ».");
        let (r2, mic_agc) = switch_row("Gain automatique", "Égalise le niveau de la voix.");
        mc.append(&r1);
        mc.append(&r2);
        let mic_status = label("", "muted wrap");
        mc.append(&mic_status);

        // Profiles
        let (pc, ph) = card("Profils", "");
        let prof_auto = gtk::Switch::new();
        prof_auto.set_valign(gtk::Align::Center);
        let al = label("Bascule automatique", "muted");
        al.set_hexpand(true);
        al.set_halign(gtk::Align::End);
        ph.append(&al);
        ph.append(&prof_auto);
        pc.append(&label(
            "Un profil mémorise retour micro, égaliseur, éclairage et surround. Avec la bascule automatique, il s'active tout seul quand un de ses jeux tourne, puis les réglages par défaut reviennent.",
            "muted wrap",
        ));
        let prof_tiles = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        prof_tiles.add_css_class("tiles");
        pc.append(&prof_tiles);
        let form = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let prof_name = gtk::Entry::new();
        prof_name.set_placeholder_text(Some("Nom du profil"));
        let prof_procs = gtk::Entry::new();
        prof_procs.set_hexpand(true);
        prof_procs.set_placeholder_text(Some("Jeux qui l'activent : cs2, eldenring.exe, … (facultatif)"));
        let prof_save = gtk::Button::with_label("Enregistrer les réglages actuels");
        prof_save.add_css_class("tile");
        let prof_delete = gtk::Button::with_label("Supprimer");
        prof_delete.add_css_class("tile");
        form.append(&prof_name);
        form.append(&prof_procs);
        form.append(&prof_save);
        form.append(&prof_delete);
        pc.append(&form);

        // Custom EQ presets row
        let eq_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let eq_custom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        eq_custom.add_css_class("tiles");
        eq_custom.set_hexpand(true);
        let eq_name = gtk::Entry::new();
        eq_name.set_placeholder_text(Some("Nom du préréglage"));
        let eq_save = gtk::Button::with_label("Enregistrer");
        eq_save.add_css_class("tile");
        let eq_delete = gtk::Button::with_label("Supprimer");
        eq_delete.add_css_class("tile");
        eq_row.append(&eq_custom);
        eq_row.append(&eq_name);
        eq_row.append(&eq_save);
        eq_row.append(&eq_delete);

        Self {
            viz_card: vc,
            viz_tiles,
            viz_color,
            viz_sens,
            viz_deb: Debounce::default(),
            surround_card: sc,
            mic_card: mc,
            profiles_card: pc,
            eq_row,
            sur_on,
            sur_off,
            header_toggle,
            sur_games,
            sur_music,
            sur_spatial,
            sp_box,
            sp_width,
            sp_width_v,
            sp_rear,
            sp_rear_v,
            pre,
            pre_v,
            comp,
            comp_v,
            comp_cache: RefCell::new((String::new(), String::new())),
            sur_kemar,
            sur_file,
            sur_file_label,
            sur_status,
            sur_scales,
            sur_reset,
            sur_deb: Debounce::default(),
            mic_vol,
            mic_vol_v,
            mic_nr,
            mic_agc,
            mic_status,
            mic_deb: Debounce::default(),
            prof_tiles,
            prof_sig: RefCell::new(String::from("\u{0}")),
            prof_name,
            prof_procs,
            prof_save,
            prof_delete,
            prof_auto,
            prof_deb: Debounce::default(),
            eq_custom,
            eq_sig: RefCell::new(String::from("\u{0}")),
            eq_name,
            eq_save,
            eq_delete,
        }
    }

    fn cfg(ui: &Ui) -> g933ctl::config::Config {
        ui.shared.lock().unwrap().cfg.clone()
    }

    pub fn connect(ui: &Rc<Ui>) {
        let m = &ui.more;
        // Visualizer
        fn send_viz(u: &Rc<Ui>, f: impl FnOnce(&mut VizConfig)) {
            let mut v = More::cfg(u).viz;
            f(&mut v);
            u.send(Cmd::Viz(v));
        }
        for (mode, t) in &m.viz_tiles {
            let (u, mode) = (ui.clone(), *mode);
            t.connect_clicked(move |_| send_viz(&u, |v| v.mode = mode));
        }
        let u = ui.clone();
        m.viz_color.connect_rgba_notify(move |b| {
            if u.filling.get() {
                return;
            }
            let c = super::from_rgba(&b.rgba());
            let u2 = u.clone();
            u.more.viz_deb.run(150, move || send_viz(&u2, |v| v.color = c));
        });
        let u = ui.clone();
        m.viz_sens.connect_value_changed(move |s| {
            if u.filling.get() {
                return;
            }
            let x = s.value() as f32;
            let u2 = u.clone();
            u.more.viz_deb.run(300, move || send_viz(&u2, |v| v.sensitivity = x));
        });
        // Surround
        fn set_enabled(u: &Rc<Ui>, on: bool) {
            let mut sur: Surround = More::cfg(u).surround;
            sur.enabled = on;
            u.more.sur_status.set_text(if on { "Activation…" } else { "Désactivation…" });
            u.send(Cmd::Surround(sur));
        }
        fn set_hrir(u: &Rc<Ui>, hrir: Option<String>) {
            let mut sur: Surround = More::cfg(u).surround;
            sur.hrir = hrir;
            u.send(Cmd::Surround(sur));
        }
        let u = ui.clone();
        m.sur_on.connect_clicked(move |_| set_enabled(&u, true));
        let u = ui.clone();
        m.sur_off.connect_clicked(move |_| set_enabled(&u, false));
        let u = ui.clone();
        m.header_toggle.connect_clicked(move |_| {
            let on = Self::cfg(&u).surround.enabled;
            set_enabled(&u, !on);
        });
        let u = ui.clone();
        m.sur_spatial.connect_clicked(move |_| {
            let mut sur: Surround = More::cfg(&u).surround;
            sur.spatial = true;
            u.send(Cmd::Surround(sur));
        });
        // spatial width / rear share, pre-amplification: live changes
        for (sc, which) in [(&m.sp_width, 0), (&m.sp_rear, 1), (&m.pre, 2)] {
            let u = ui.clone();
            sc.connect_value_changed(move |s| {
                let v = s.value() as f32;
                match which {
                    0 => u.more.sp_width_v.set_text(&format!("{v:.0} %")),
                    1 => u.more.sp_rear_v.set_text(&format!("{v:.0} %")),
                    _ => u.more.pre_v.set_text(&format!("{v:+.1} dB")),
                }
                if u.filling.get() {
                    return;
                }
                let mut sur: Surround = More::cfg(&u).surround;
                match which {
                    0 => sur.ms_width = v / 100.0,
                    1 => sur.ms_rear = v / 100.0,
                    _ => sur.preamp_db = v,
                }
                let tx = u.tx.clone();
                u.more.sur_deb.run(200, move || drop(tx.send(Cmd::Surround(sur))));
            });
        }
        let u = ui.clone();
        m.comp.connect_active_notify(move |s| {
            if u.filling.get() {
                return;
            }
            let mut sur: Surround = More::cfg(&u).surround;
            sur.level_match = s.is_active();
            u.send(Cmd::Surround(sur));
        });
        for (b, music) in [(&m.sur_games, false), (&m.sur_music, true)] {
            let u = ui.clone();
            b.connect_clicked(move |_| {
                let mut sur: Surround = More::cfg(&u).surround;
                sur.spatial = false;
                sur.music = music;
                u.send(Cmd::Surround(sur));
            });
        }
        let u = ui.clone();
        m.sur_kemar.connect_clicked(move |_| set_hrir(&u, None));
        let u = ui.clone();
        m.sur_file.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Fichiers WAV"));
            filter.add_pattern("*.wav");
            filter.add_pattern("*.WAV");
            let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let dialog = gtk::FileDialog::builder().title("Fichier HRIR HeSuVi (14 canaux)").filters(&filters).build();
            let u2 = u.clone();
            dialog.open(Some(&u.window), None::<&gtk::gio::Cancellable>, move |r| {
                let Ok(file) = r else { return };
                let Some(path) = file.path() else { return };
                match g933ctl::audio::import_hrir(&path) {
                    Ok(p) => set_hrir(&u2, Some(p)),
                    Err(e) => u2.more.sur_file_label.set_text(&format!("Fichier refusé : {e}")),
                }
            });
        });
        for (i, (s, v)) in m.sur_scales.iter().enumerate() {
            let u = ui.clone();
            let v = v.clone();
            s.connect_value_changed(move |s| {
                v.set_text(&format!("{:.0} %", s.value()));
                if u.filling.get() {
                    return;
                }
                let gains: Vec<f32> = u.more.sur_scales.iter().map(|(s, _)| s.value() as f32 / 100.0).collect();
                let tx = u.tx.clone();
                let mut sur = Self::cfg(&u).surround;
                sur.gains.copy_from_slice(&gains);
                let _ = i;
                u.more.sur_deb.run(250, move || drop(tx.send(Cmd::Surround(sur))));
            });
        }
        let u = ui.clone();
        m.sur_reset.connect_clicked(move |_| {
            let mut sur = Self::cfg(&u).surround;
            sur.gains = Surround::default().gains;
            u.send(Cmd::Surround(sur));
        });

        // Microphone
        let u = ui.clone();
        m.mic_vol.connect_value_changed(move |s| {
            u.more.mic_vol_v.set_text(&format!("{:.0} %", s.value()));
            if u.filling.get() {
                return;
            }
            let v = s.value() as u32;
            let tx = u.tx.clone();
            u.more.mic_deb.run(150, move || drop(tx.send(Cmd::MicVolume(v))));
        });
        for sw in [&m.mic_nr, &m.mic_agc] {
            let u = ui.clone();
            sw.connect_active_notify(move |_| {
                if u.filling.get() {
                    return;
                }
                u.more.mic_status.set_text("Application…");
                u.send(Cmd::Mic(MicFx { noise_reduction: u.more.mic_nr.is_active(), auto_gain: u.more.mic_agc.is_active() }));
            });
        }

        // Profiles
        let u = ui.clone();
        m.prof_auto.connect_active_notify(move |s| {
            if !u.filling.get() {
                u.send(Cmd::AutoProfiles(s.is_active()));
            }
        });
        let u = ui.clone();
        m.prof_save.connect_clicked(move |_| {
            let name = u.more.prof_name.text().trim().to_string();
            if name.is_empty() {
                u.more.prof_name.grab_focus();
                return;
            }
            u.send(Cmd::SaveProfile(name, csv(&u.more.prof_procs.text())));
        });
        let u = ui.clone();
        m.prof_delete.connect_clicked(move |_| {
            if let Some(n) = Self::cfg(&u).active_profile {
                u.send(Cmd::DeleteProfile(n));
            }
        });
        let u = ui.clone();
        m.prof_procs.connect_changed(move |e| {
            if u.filling.get() {
                return;
            }
            // editing the processes of the active profile updates it
            if let Some(n) = Self::cfg(&u).active_profile {
                if u.more.prof_name.text() == n {
                    let tx = u.tx.clone();
                    let p = csv(&e.text());
                    u.more.prof_deb.run(600, move || drop(tx.send(Cmd::SetProfileProcesses(n, p))));
                }
            }
        });

        // Custom EQ presets
        let u = ui.clone();
        m.eq_save.connect_clicked(move |_| {
            let name = u.more.eq_name.text().trim().to_string();
            if name.is_empty() || PRESETS.iter().any(|(n, _)| n.eq_ignore_ascii_case(&name)) {
                u.more.eq_name.grab_focus();
                return;
            }
            u.send(Cmd::SaveEqPreset(name));
            u.more.eq_name.set_text("");
        });
        let u = ui.clone();
        m.eq_delete.connect_clicked(move |_| {
            let c = Self::cfg(&u);
            if let Some(p) = c.eq_preset.filter(|p| c.eq_presets.iter().any(|q| &q.name == p)) {
                u.send(Cmd::DeleteEqPreset(p));
            }
        });
    }

    pub fn refresh(ui: &Rc<Ui>, s: &Snapshot, first: bool, prev: Option<&Snapshot>) {
        let m = &ui.more;
        let c = &s.cfg;
        let a = &s.audio;
        let changed = |f: &dyn Fn(&Snapshot) -> String| first || prev.map_or(true, |p| f(p) != f(s));

        // Visualizer
        if changed(&|p| format!("{:?}", p.cfg.viz)) {
            for (mode, t) in &m.viz_tiles {
                if *mode == c.viz.mode {
                    t.add_css_class("on");
                } else {
                    t.remove_css_class("on");
                }
            }
            m.viz_color.set_rgba(&super::rgba(c.viz.color));
            m.viz_sens.set_value(c.viz.sensitivity as f64);
        }

        // Surround
        if changed(&|p| format!("{:?}{:?}", p.cfg.surround, p.audio.surround_running)) {
            let on = c.surround.enabled;
            for (b, active) in [(&m.sur_on, on), (&m.sur_off, !on), (&m.header_toggle, on), (&m.sur_games, !c.surround.music && !c.surround.spatial), (&m.sur_music, c.surround.music && !c.surround.spatial), (&m.sur_spatial, c.surround.spatial), (&m.sur_kemar, c.surround.hrir.is_none()), (&m.sur_file, c.surround.hrir.is_some())] {
                if active {
                    b.add_css_class("on");
                } else {
                    b.remove_css_class("on");
                }
            }
            m.header_toggle.set_label(if on { "Surround 7.1 : ON" } else { "Surround 7.1 : OFF" });
            m.sur_file_label.set_text(&match &c.surround.hrir {
                Some(p) => format!("Fichier : {}", std::path::Path::new(p).file_name().map_or(p.clone(), |n| n.to_string_lossy().into())),
                None => "Mesures du mannequin KEMAR (MIT), égalisées en champ diffus.".into(),
            });
            for ((sc, v), g) in m.sur_scales.iter().zip(c.surround.gains) {
                sc.set_value((g * 100.0) as f64);
                v.set_text(&format!("{:.0} %", g * 100.0));
            }
            m.sp_box.set_visible(c.surround.spatial);
            m.sp_width.set_value((c.surround.ms_width * 100.0) as f64);
            m.sp_width_v.set_text(&format!("{:.0} %", c.surround.ms_width * 100.0));
            m.sp_rear.set_value((c.surround.ms_rear * 100.0) as f64);
            m.sp_rear_v.set_text(&format!("{:.0} %", c.surround.ms_rear * 100.0));
            m.pre.set_value(c.surround.preamp_db as f64);
            m.pre_v.set_text(&format!("{:+.1} dB", c.surround.preamp_db));
            m.comp.set_active(c.surround.level_match);
        }
        // computed compensation (reads the HRIR file: only when the settings change)
        let key = format!("{:?}{:?}{}{}{}{}", c.surround.gains, c.surround.hrir, c.surround.music, c.surround.spatial, c.surround.ms_width, c.surround.ms_rear);
        if m.comp_cache.borrow().0 != key {
            let txt = match g933ctl::audio::compensation_db(&c.surround) {
                Some(db) => format!("Écart de ce mode avec la stéréo directe : {:+.1} dB (correction {db:+.1} dB)", -db),
                None => String::new(),
            };
            *m.comp_cache.borrow_mut() = (key, txt);
        }
        m.comp_v.set_text(&m.comp_cache.borrow().1);
        let st = if !a.pipewire {
            "PipeWire injoignable".to_string()
        } else if let Some(e) = s.audio_error.as_ref().filter(|_| c.surround.enabled != a.surround_running) {
            format!("Erreur : {e}")
        } else if a.surround_running && !c.surround.enabled {
            "Actif (lancé en dehors de l'application)".into()
        } else if a.surround_running {
            "Actif — sortie « G933 Surround 7.1 » sélectionnée".into()
        } else if c.surround.enabled {
            "Activation… (ou une autre sortie a été choisie dans les réglages du système)".into()
        } else {
            "Inactif — le son va directement au casque".into()
        };
        m.sur_status.set_text(&st);
        for (sc, _) in &m.sur_scales {
            sc.set_sensitive(c.surround.enabled);
        }

        // Microphone
        if let Some(v) = a.mic_volume {
            if changed(&|p| format!("{:?}", p.audio.mic_volume)) {
                m.mic_vol.set_value(v as f64);
                m.mic_vol_v.set_text(&format!("{v} %"));
            }
        }
        m.mic_vol.set_sensitive(a.mic_volume.is_some());
        if changed(&|p| format!("{:?}", p.cfg.mic)) {
            m.mic_nr.set_active(c.mic.noise_reduction);
            m.mic_agc.set_active(c.mic.auto_gain);
        }
        let want = c.mic.noise_reduction || c.mic.auto_gain;
        m.mic_status.set_text(&if !a.pipewire {
            "PipeWire injoignable".to_string()
        } else if !a.headset {
            "Casque absent de PipeWire".into()
        } else if let Some(e) = s.audio_error.as_ref().filter(|_| want != a.mic_running) {
            format!("Erreur : {e}")
        } else if a.mic_running {
            "Filtre actif — source « G933 Micro (réduction de bruit) » sélectionnée".into()
        } else {
            String::new()
        });

        // Profiles: rebuild tiles when the list or the active one changes
        let sig = format!("{:?}|{:?}", c.profiles.iter().map(|p| &p.name).collect::<Vec<_>>(), c.active_profile);
        if *m.prof_sig.borrow() != sig {
            *m.prof_sig.borrow_mut() = sig;
            while let Some(w) = m.prof_tiles.first_child() {
                m.prof_tiles.remove(&w);
            }
            let names = std::iter::once(None).chain(c.profiles.iter().map(|p| Some(p.name.clone())));
            for n in names {
                let t = tile(n.as_deref().unwrap_or("Défaut"));
                t.set_hexpand(false);
                if n == c.active_profile {
                    t.add_css_class("on");
                }
                let u = ui.clone();
                let nn = n.clone();
                t.connect_clicked(move |_| u.send(Cmd::UseProfile(nn.clone())));
                m.prof_tiles.append(&t);
            }
            // show the active profile in the form, ready to edit
            match c.profiles.iter().find(|p| Some(&p.name) == c.active_profile.as_ref()) {
                Some(p) => {
                    m.prof_name.set_text(&p.name);
                    m.prof_procs.set_text(&p.processes.join(", "));
                }
                None => {
                    m.prof_name.set_text("");
                    m.prof_procs.set_text("");
                }
            }
        }
        m.prof_delete.set_visible(c.active_profile.is_some());
        if changed(&|p| p.cfg.auto_profiles.to_string()) {
            m.prof_auto.set_active(c.auto_profiles);
        }

        // Custom EQ presets
        let sig = format!("{:?}|{:?}|{:?}", c.eq_presets, s.gains, c.eq_preset);
        if *m.eq_sig.borrow() != sig {
            *m.eq_sig.borrow_mut() = sig;
            while let Some(w) = m.eq_custom.first_child() {
                m.eq_custom.remove(&w);
            }
            for p in &c.eq_presets {
                let t = tile(&p.name);
                t.set_hexpand(false);
                if p.gains == s.gains {
                    t.add_css_class("on");
                }
                let u = ui.clone();
                let (n, g) = (p.name.clone(), p.gains.clone());
                t.connect_clicked(move |_| u.send(Cmd::Eq(g.clone(), Some(n.clone()))));
                m.eq_custom.append(&t);
            }
            let custom_active = c.eq_presets.iter().any(|p| p.gains == s.gains && Some(&p.name) == c.eq_preset.as_ref());
            m.eq_delete.set_visible(custom_active);
        }
        let _ = glib::ControlFlow::Continue;
    }
}
