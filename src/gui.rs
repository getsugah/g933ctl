//! GTK4 / libadwaita application window.

#[path = "gui_more.rs"]
mod more;
#[path = "gui_meter.rs"]
mod meterui;
#[path = "gui_tray.rs"]
mod tray;

use adw::prelude::*;
use g933ctl::config::{GKEY_ACTIONS, PRESETS};
use more::More;
use g933ctl::g933::{EffectKind, Light};
use g933ctl::service::{self, Cmd, Link, Shared, Snapshot};
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::Duration;

pub const APP_ID: &str = "io.github.getsugah.g933ctl";
const CSS: &str = include_str!("../data/style.css");

pub fn run(background: bool) -> i32 {
    let app = adw::Application::builder().application_id(APP_ID).flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    let state: Rc<RefCell<Option<Rc<Ui>>>> = Rc::new(RefCell::new(None));
    let first = Rc::new(Cell::new(true));
    {
        let state = state.clone();
        app.connect_command_line(move |app, cl| {
            let bg = cl.arguments().iter().any(|a| a.to_str() == Some("--background"));
            let ui = state.borrow_mut().get_or_insert_with(|| Ui::build(app)).clone();
            // first instance started with --background: stay hidden
            if !(bg && first.replace(false)) {
                ui.window.present();
            }
            first.set(false);
            glib::ExitCode::SUCCESS
        });
    }
    let _ = background;
    let args: Vec<String> = std::env::args().collect();
    app.run_with_args(&args).into()
}

// ── Small helpers ─────────────────────────────────────────────────────

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    for c in class.split_whitespace() {
        l.add_css_class(c);
        if c == "wrap" {
            l.set_wrap(true);
            l.set_max_width_chars(40);
        }
    }
    l
}

fn card(title: &str, accent: &str) -> (gtk::Box, gtk::Box) {
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 12);
    outer.add_css_class("card-dash");
    if !accent.is_empty() {
        outer.add_css_class(accent);
    }
    outer.set_hexpand(true);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    head.append(&label(title, "card-title"));
    outer.append(&head);
    (outer, head)
}

fn tile(text: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("tile");
    b.set_hexpand(true);
    b
}

fn rgba(c: u32) -> gdk::RGBA {
    gdk::RGBA::new(((c >> 16) & 0xff) as f32 / 255.0, ((c >> 8) & 0xff) as f32 / 255.0, (c & 0xff) as f32 / 255.0, 1.0)
}

fn from_rgba(c: &gdk::RGBA) -> u32 {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (ch(c.red()) << 16) | (ch(c.green()) << 8) | ch(c.blue())
}

/// Delays a send until the control has been still for a moment (sliders, text fields).
#[derive(Default, Clone)]
struct Debounce(Rc<RefCell<Option<glib::SourceId>>>);

impl Debounce {
    fn run(&self, ms: u64, f: impl FnOnce() + 'static) {
        if let Some(id) = self.0.borrow_mut().take() {
            id.remove();
        }
        let me = self.0.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            me.borrow_mut().take();
            f();
        });
        *self.0.borrow_mut() = Some(id);
    }
}

// ── Window ────────────────────────────────────────────────────────────

struct ZoneUi {
    index: u8,
    tiles: Vec<(EffectKind, gtk::Button)>,
    color: gtk::ColorDialogButton,
    color_row: gtk::Box,
    speed: gtk::Scale,
    speed_row: gtk::Box,
    speed_v: gtk::Label,
    intensity: gtk::Scale,
    intensity_row: gtk::Box,
    intensity_v: gtk::Label,
    /// Last state shown or sent, the base for the next change.
    light: Cell<Light>,
    deb: Debounce,
}

/// The dashboard cards and how they are placed for 1, 2 or 3 columns.
struct Layout {
    grid: gtk::Grid,
    cols: Cell<u32>,
    /// Last measured minimum width of the grid for 1, 2 and 3 columns (index = columns).
    min_width: [Cell<i32>; 4],
    bat: gtk::Widget,
    side: gtk::Widget,
    profiles: gtk::Widget,
    eq: gtk::Widget,
    surround: gtk::Widget,
    mic: gtk::Widget,
    /// Holds the two lighting zone cards side by side (stacked in one column).
    zones: gtk::Box,
    gk: gtk::Widget,
    opt: gtk::Widget,
    meter: gtk::Widget,
}

impl Layout {
    /// Columns for a given content width.
    fn cols_for(width: i32) -> u32 {
        match width {
            w if w < 900 => 1,
            w if w < 1650 => 2,
            _ => 3,
        }
    }

    /// Pick the column count from the space available and the *measured* minimum width of
    /// each layout: with the headset connected the cards are wider than the fixed thresholds
    /// assume (a 3-column view could exceed a 1080p screen and lock the window's width).
    fn fit(&self, avail: i32) {
        let cur = self.cols.get();
        if cur == 0 {
            self.apply(Self::cols_for(avail));
            return;
        }
        let (min, _, _, _) = self.grid.measure(gtk::Orientation::Horizontal, -1);
        self.min_width[cur as usize].set(min);
        if std::env::var_os("G933CTL_TRACE").is_some() {
            eprintln!("disposition : {cur} colonnes, largeur minimale {min} px, disponible {avail} px");
        }
        if cur > 1 && min > avail {
            self.apply(cur - 1);
        } else if cur < 3 {
            let next = cur + 1;
            let threshold = if next == 2 { 900 } else { 1650 };
            if avail >= threshold.max(self.min_width[next as usize].get()) {
                self.apply(next);
            }
        }
    }

    fn apply(&self, cols: u32) {
        if self.cols.replace(cols) == cols {
            return;
        }
        while let Some(c) = self.grid.first_child() {
            self.grid.remove(&c);
        }
        let z: gtk::Widget = self.zones.clone().upcast();
        self.zones.set_orientation(if cols == 1 { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
        // (widget, column, row, width, height)
        let place: Vec<(&gtk::Widget, i32, i32, i32, i32)> = match cols {
            // (the lighting row `z` holds the two zone cards and the audio visualizer)
            1 => [&self.bat, &self.side, &self.mic, &self.eq, &self.meter, &self.profiles, &self.surround, &z, &self.gk, &self.opt]
                .into_iter()
                .enumerate()
                .map(|(i, w)| (w, 0, i as i32, 1, 1))
                .collect(),
            2 => vec![
                (&self.bat, 0, 0, 1, 1),
                (&self.side, 1, 0, 1, 1),
                (&self.eq, 0, 1, 2, 1),
                (&self.meter, 0, 2, 2, 1),
                (&self.mic, 0, 3, 1, 1),
                (&self.profiles, 0, 4, 1, 1),
                (&self.surround, 1, 3, 1, 2),
                (&z, 0, 5, 2, 1),
                (&self.gk, 0, 6, 1, 1),
                (&self.opt, 1, 6, 1, 1),
            ],
            // dashboard: small status cards on top, the sound block (equalizer + meters), then
            // the settings; the tall surround card spans three rows on the right
            _ => vec![
                (&self.bat, 0, 0, 1, 1),
                (&self.side, 1, 0, 1, 1),
                (&self.mic, 2, 0, 1, 1),
                (&self.eq, 0, 1, 2, 1),
                (&self.meter, 2, 1, 1, 1),
                (&self.profiles, 0, 2, 2, 1),
                (&self.surround, 2, 2, 1, 3),
                (&z, 0, 3, 2, 1),
                (&self.gk, 0, 4, 1, 1),
                (&self.opt, 1, 4, 1, 1),
            ],
        };
        for (w, c, r, span, h) in place {
            self.grid.attach(w, c, r, span, h);
        }
    }
}

struct Ui {
    window: adw::ApplicationWindow,
    layout: Layout,
    scroll: gtk::ScrolledWindow,
    tx: Sender<Cmd>,
    shared: Shared,
    /// True while the UI is being filled from a snapshot (signals must not send commands).
    filling: Cell<bool>,
    status: gtk::Box,
    status_text: gtk::Label,
    model: gtk::Label,
    bat_big: gtk::Label,
    bat_sub: gtk::Label,
    bat_bar: gtk::LevelBar,
    bat_tag: gtk::Label,
    side_big: gtk::Label,
    side: gtk::Scale,
    eq_box: gtk::Box,
    eq_presets: gtk::Box,
    eq_scales: RefCell<Vec<(gtk::Scale, gtk::Label)>>,
    eq_deb: Debounce,
    zones_box: gtk::Box,
    zones: RefCell<Vec<ZoneUi>>,
    controls: Vec<gtk::Widget>,
    gkey_leds: Vec<gtk::Label>,
    divert: gtk::Switch,
    cmds: Vec<gtk::Entry>,
    drops: Vec<gtk::DropDown>,
    cmd_deb: Debounce,
    more: More,
    meter: meterui::MeterUi,
    background: gtk::Switch,
    autostart: gtk::Switch,
    low: gtk::SpinButton,
    hold: RefCell<Option<gio::ApplicationHoldGuard>>,
    tray: Option<ksni::blocking::Handle<tray::Tray>>,
    tray_rx: std::sync::mpsc::Receiver<tray::TrayEvent>,
    tray_state: RefCell<tray::State>,
    prev: RefCell<Option<Snapshot>>,
    notified_low: Cell<bool>,
}

impl Ui {
    fn build(app: &adw::Application) -> Rc<Self> {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        let css = gtk::CssProvider::new();
        css.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(
            &gdk::Display::default().expect("pas d'affichage"),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let (shared, tx) = service::spawn();
        let (tray_tx, tray_rx) = std::sync::mpsc::channel();
        let tray = tray::spawn(tx.clone(), tray_tx);

        // Header
        let brand = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let model = label("LOGITECH G933", "brand-top");
        brand.append(&model);
        brand.append(&label("CASQUE SANS FIL", "brand-bottom"));
        let status = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        status.add_css_class("status-pill");
        status.set_valign(gtk::Align::Center);
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("dot");
        dot.set_valign(gtk::Align::Center);
        let status_text = label("Recherche du dongle…", "");
        status.append(&dot);
        status.append(&status_text);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        header.add_css_class("dash-header");
        brand.set_hexpand(true);
        header.append(&brand);
        header.append(&status);

        // Battery
        let (bat, bat_head) = card("Batterie", "accent-teal");
        let bat_tag = label("EN CHARGE", "live");
        bat_tag.set_hexpand(true);
        bat_tag.set_halign(gtk::Align::End);
        bat_tag.set_visible(false);
        bat_head.append(&bat_tag);
        let bat_big = label("--", "big teal");
        let bat_bar = gtk::LevelBar::for_interval(0.0, 100.0);
        bat_bar.add_css_class("dash-bar");
        bat_bar.set_mode(gtk::LevelBarMode::Continuous);
        let bat_sub = label("", "muted");
        bat.append(&bat_big);
        bat.append(&bat_bar);
        bat.append(&bat_sub);

        // Sidetone
        let (sidec, _) = card("Retour micro (sidetone)", "accent-orange");
        let side_big = label("--", "big orange");
        let side = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        side.set_draw_value(false);
        side.add_css_class("orange-scale");
        sidec.append(&side_big);
        sidec.append(&side);
        sidec.append(&label("Entendre sa propre voix dans le casque. 0 = coupé.", "muted"));

        // Equalizer
        let (eqc, _) = card("Égaliseur", "");
        let eq_presets = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        eq_presets.add_css_class("tiles");
        eq_presets.set_homogeneous(true);
        for (name, _) in PRESETS {
            eq_presets.append(&tile(name));
        }
        let eq_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        eq_box.set_homogeneous(true);
        eq_box.add_css_class("eq");
        eqc.append(&eq_presets);
        eqc.append(&eq_box);

        // Lighting
        let zones_box = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        zones_box.set_homogeneous(true);

        // G-keys
        let (gk, gk_head) = card("Touches G", "");
        let divert = gtk::Switch::new();
        divert.set_valign(gtk::Align::Center);
        divert.set_hexpand(true);
        divert.set_halign(gtk::Align::End);
        gk_head.append(&divert);
        gk.append(&label("Activées : les touches G1-G3 déclenchent les actions ci-dessous (l'application doit rester ouverte ou en arrière-plan).", "muted wrap"));
        let mut gkey_leds = Vec::new();
        let mut cmds = Vec::new();
        let mut drops = Vec::new();
        let mut choices: Vec<&str> = GKEY_ACTIONS.iter().map(|(l, _)| *l).collect();
        choices.push("Commande personnalisée…");
        for k in 0..3 {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let led = label(&format!("G{}", k + 1), "gkey");
            led.set_xalign(0.5);
            let dd = gtk::DropDown::from_strings(&choices);
            dd.set_hexpand(true);
            let e = gtk::Entry::new();
            e.set_hexpand(true);
            e.set_placeholder_text(Some("commande shell, ex. notify-send coucou"));
            e.set_visible(false);
            row.append(&led);
            row.append(&dd);
            gk.append(&row);
            gk.append(&e);
            gkey_leds.push(led);
            cmds.push(e);
            drops.push(dd);
        }

        // Options
        let (opt, _) = card("Application", "");
        let opt_row = |text: &str, sub: &str, w: &gtk::Widget| {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let t = gtk::Box::new(gtk::Orientation::Vertical, 2);
            t.set_hexpand(true);
            t.append(&label(text, "row-title"));
            t.append(&label(sub, "muted wrap"));
            w.set_valign(gtk::Align::Center);
            row.append(&t);
            row.append(w);
            row
        };
        let background = gtk::Switch::new();
        let autostart = gtk::Switch::new();
        let low = gtk::SpinButton::with_range(0.0, 50.0, 5.0);
        opt.append(&opt_row("Rester en arrière-plan", "Fermer la fenêtre ne quitte pas : touches G, réglages réappliqués à l'allumage, alerte batterie.", background.upcast_ref::<gtk::Widget>()));
        opt.append(&opt_row("Lancer à l'ouverture de session", "Démarre discrètement, sans fenêtre.", autostart.upcast_ref::<gtk::Widget>()));
        opt.append(&opt_row("Alerte batterie faible (%)", "Notification sous ce seuil. 0 = jamais.", low.upcast_ref::<gtk::Widget>()));

        // Surround, microphone, profiles, custom EQ presets
        let more = More::new();
        let meter = meterui::MeterUi::new();
        // the audio visualizer sits with the two lighting zones (zone cards are inserted before it)
        zones_box.append(&more.viz_card);
        eqc.append(&more.eq_row);
        header.insert_child_after(&more.header_toggle, Some(&brand));

        // Layout
        let grid = gtk::Grid::new();
        grid.set_row_spacing(16);
        grid.set_column_spacing(16);
        grid.set_column_homogeneous(true);
        let layout = Layout {
            grid: grid.clone(),
            cols: Cell::new(0),
            min_width: Default::default(),
            bat: bat.upcast(),
            side: sidec.clone().upcast(),
            profiles: more.profiles_card.clone().upcast(),
            eq: eqc.clone().upcast(),
            surround: more.surround_card.clone().upcast(),
            mic: more.mic_card.clone().upcast(),
            zones: zones_box.clone(),

            gk: gk.upcast(),
            opt: opt.upcast(),
            meter: meter.card.clone().upcast(),
        };
        layout.apply(2);
        let main = gtk::Box::new(gtk::Orientation::Vertical, 18);
        main.add_css_class("dash");
        main.append(&header);
        main.append(&grid);
        let clamp = adw::Clamp::builder().maximum_size(2200).child(&main).build();
        let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::External).child(&clamp).build();
        let tv = adw::ToolbarView::new();
        let hb = adw::HeaderBar::new();
        hb.add_css_class("flat");
        let quit_btn = gtk::Button::from_icon_name("application-exit-symbolic");
        quit_btn.set_tooltip_text(Some("Quitter complètement (arrête aussi l'arrière-plan)"));
        hb.pack_end(&quit_btn);
        tv.add_top_bar(&hb);
        tv.set_content(Some(&scroll));
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("G933")
            .default_width(1100)
            .default_height(1000)
            .content(&tv)
            .build();
        window.add_css_class("dash-window");
        // dev aid: G933CTL_GEOMETRY=1100x1600 (screenshots)
        if let Some((w, h)) = std::env::var("G933CTL_GEOMETRY").ok().and_then(|g| {
            let (w, h) = g.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        }) {
            window.set_default_size(w, h);
        }
        if std::env::var_os("G933CTL_MAXIMIZE").is_some() {
            window.maximize();
        }

        let ui = Rc::new(Ui {
            window,
            layout,
            scroll: scroll.clone(),
            tx,
            shared,
            filling: Cell::new(false),
            status,
            status_text,
            model,
            bat_big,
            bat_sub,
            bat_bar,
            bat_tag,
            side_big,
            side: side.clone(),
            eq_box,
            eq_presets: eq_presets.clone(),
            eq_scales: RefCell::new(Vec::new()),
            eq_deb: Debounce::default(),
            zones_box,
            zones: RefCell::new(Vec::new()),
            controls: vec![sidec.upcast(), eqc.upcast()],
            gkey_leds,
            divert: divert.clone(),
            cmds: cmds.clone(),
            drops: drops.clone(),
            cmd_deb: Debounce::default(),
            more,
            meter,
            background: background.clone(),
            autostart: autostart.clone(),
            low: low.clone(),
            hold: RefCell::new(None),
            tray,
            tray_rx,
            tray_state: RefCell::new(tray::State { link: "?".into(), ..Default::default() }),
            prev: RefCell::new(None),
            notified_low: Cell::new(false),
        });

        // Signals
        let deb = Debounce::default();
        let u = ui.clone();
        side.connect_value_changed(move |s| {
            let v = s.value() as u8;
            u.side_big.set_text(&format!("{v} %"));
            if u.filling.get() {
                return;
            }
            let tx = u.tx.clone();
            deb.run(120, move || drop(tx.send(Cmd::Sidetone(v))));
        });
        let mut child = eq_presets.first_child();
        let mut i = 0;
        while let Some(w) = child {
            let (name, gains) = PRESETS[i];
            let u = ui.clone();
            w.downcast_ref::<gtk::Button>().unwrap().connect_clicked(move |_| {
                u.send(Cmd::Eq(gains.to_vec(), Some(name.to_string())));
            });
            child = w.next_sibling();
            i += 1;
        }
        let u = ui.clone();
        divert.connect_active_notify(move |s| {
            if !u.filling.get() {
                u.send(Cmd::Divert(s.is_active()));
            }
        });
        for e in &cmds {
            let u = ui.clone();
            e.connect_changed(move |_| {
                if u.filling.get() {
                    return;
                }
                let v: Vec<String> = u.cmds.iter().map(|e| e.text().to_string()).collect();
                let tx = u.tx.clone();
                u.cmd_deb.run(500, move || drop(tx.send(Cmd::Commands(v))));
            });
        }
        for (k, dd) in drops.iter().enumerate() {
            let u = ui.clone();
            dd.connect_selected_notify(move |dd| {
                let i = dd.selected() as usize;
                let e = &u.cmds[k];
                e.set_visible(i >= GKEY_ACTIONS.len());
                if u.filling.get() {
                    return;
                }
                match GKEY_ACTIONS.get(i) {
                    Some((_, cmd)) => e.set_text(cmd),
                    None => {
                        if GKEY_ACTIONS.iter().any(|(_, c)| *c == e.text().as_str()) {
                            e.set_text("");
                        }
                        e.grab_focus();
                    }
                }
            });
        }
        More::connect(&ui);
        meterui::MeterUi::connect(&ui);
        let u = ui.clone();
        background.connect_active_notify(move |s| {
            u.set_background(s.is_active());
            if !u.filling.get() {
                u.send(Cmd::Background(s.is_active()));
            }
        });
        let u = ui.clone();
        autostart.connect_active_notify(move |s| {
            if !u.filling.get() {
                if let Err(e) = set_autostart(s.is_active()) {
                    eprintln!("démarrage automatique : {e}");
                }
            }
        });
        let u = ui.clone();
        low.connect_value_changed(move |s| {
            if !u.filling.get() {
                u.send(Cmd::LowBattery(s.value() as u8));
            }
        });

        // Initial config values
        ui.filling.set(true);
        let cfg = ui.shared.lock().unwrap().cfg.clone();
        ui.divert.set_active(cfg.gkeys.divert);
        for ((e, dd), c) in ui.cmds.iter().zip(&ui.drops).zip(&cfg.gkeys.commands) {
            e.set_text(c);
            let i = GKEY_ACTIONS.iter().position(|(_, a)| a == c).unwrap_or(GKEY_ACTIONS.len());
            dd.set_selected(i as u32);
            e.set_visible(i >= GKEY_ACTIONS.len());
        }
        ui.background.set_active(cfg.background);
        ui.autostart.set_active(autostart_path().exists());
        ui.low.set_value(cfg.low_battery as f64);
        ui.filling.set(false);
        ui.set_background(cfg.background);

        let u = ui.clone();
        glib::timeout_add_local(Duration::from_millis(200), move || {
            let w = u.scroll.width();
            if w > 0 {
                // content width = scroll width minus the dashboard side padding
                u.layout.fit(w - 36);
            }
            u.refresh();
            while let Ok(ev) = u.tray_rx.try_recv() {
                match ev {
                    tray::TrayEvent::Show => u.window.present(),
                    tray::TrayEvent::Quit => u.quit(),
                }
            }
            glib::ControlFlow::Continue
        });
        let u = ui.clone();
        quit_btn.connect_clicked(move |_| u.quit());
        // After a package upgrade the old instance would keep running (and keep answering
        // new launches, since the app is single-instance): restart on the new binary.
        let u = ui.clone();
        glib::timeout_add_local(Duration::from_secs(5), move || {
            if binary_replaced() {
                restart_on_new_binary(&u);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        ui.refresh();
        ui
    }

    fn quit(&self) {
        self.hold.borrow_mut().take();
        if let Some(t) = &self.tray {
            t.shutdown();
        }
        if let Some(app) = self.window.application() {
            app.quit();
        }
    }

    fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    fn set_background(&self, on: bool) {
        self.window.set_hide_on_close(on);
        let app = self.window.application().unwrap();
        *self.hold.borrow_mut() = on.then(|| app.hold());
    }

    fn refresh(self: &Rc<Self>) {
        let s = self.shared.lock().unwrap().clone();
        let prev = self.prev.borrow_mut().replace(s.clone());
        let first = prev.is_none();
        let changed = |f: &dyn Fn(&Snapshot) -> String| first || f(prev.as_ref().unwrap()) != f(&s);
        self.filling.set(true);

        // Status
        let (text, cls) = match s.link {
            Link::NoDongle => (s.error.clone().unwrap_or_else(|| "Dongle non branché".into()), "off"),
            Link::Off => ("Casque éteint ou hors de portée".into(), "idle"),
            Link::On => (s.error.as_ref().map_or("Casque connecté".into(), |e| format!("Erreur : {e}")), "on"),
        };
        self.status_text.set_text(&text);
        for c in ["off", "idle", "on"] {
            self.status.remove_css_class(c);
        }
        self.status.add_css_class(cls);
        if !s.model.is_empty() {
            self.model.set_text(&format!("LOGITECH {}", s.model));
        }
        let on = s.link == Link::On;
        for w in &self.controls {
            w.set_sensitive(on);
        }
        self.zones_box.set_sensitive(on);

        // Battery
        match s.battery {
            Some(b) => {
                self.bat_big.set_text(&format!("{} %", b.percent));
                self.bat_bar.set_value(b.percent as f64);
                self.bat_sub.set_text(&format!(
                    "{:.2} V{}",
                    b.millivolts as f64 / 1000.0,
                    if b.charging { " · en charge (le pourcentage est surestimé pendant la charge)" } else { "" }
                ));
                self.bat_tag.set_visible(b.charging);
                self.low_battery(b.percent, b.charging, s.cfg.low_battery);
            }
            None => {
                self.bat_big.set_text("--");
                self.bat_bar.set_value(0.0);
                self.bat_sub.set_text(if on { "" } else { "Allumez le casque" });
                self.bat_tag.set_visible(false);
            }
        }

        // Sidetone
        if on && changed(&|p| format!("{:?}{}", p.link, p.sidetone)) {
            self.side.set_value(s.sidetone as f64);
            self.side_big.set_text(&format!("{} %", s.sidetone));
        }

        // Equalizer
        if let Some(info) = &s.eq {
            if self.eq_scales.borrow().is_empty() {
                self.build_eq(&info.bands, info.min_db, info.max_db);
            }
            if changed(&|p| format!("{:?}{:?}", p.link, p.gains)) {
                for ((sc, v), g) in self.eq_scales.borrow().iter().zip(&s.gains) {
                    sc.set_value(*g as f64);
                    v.set_text(&format!("{g:+}"));
                }
                let mut child = self.eq_presets.first_child();
                let mut i = 0;
                while let Some(w) = child {
                    let active = PRESETS[i].1.iter().copied().eq(s.gains.iter().copied());
                    if active {
                        w.add_css_class("on");
                    } else {
                        w.remove_css_class("on");
                    }
                    child = w.next_sibling();
                    i += 1;
                }
            }
        }

        // Lighting
        if !s.zones.is_empty() && self.zones.borrow().is_empty() {
            for z in &s.zones {
                self.build_zone(z.index, &z.label, &z.effects);
            }
        }
        if changed(&|p| format!("{:?}{:?}", p.link, p.zones.iter().map(|z| z.light).collect::<Vec<_>>())) {
            for z in &s.zones {
                if let Some(zu) = self.zones.borrow().iter().find(|zu| zu.index == z.index) {
                    zu.show(&z.light);
                }
            }
        }

        // G-keys
        for (k, led) in self.gkey_leds.iter().enumerate() {
            if s.gkeys_held & (1 << k) != 0 {
                led.add_css_class("pressed");
            } else {
                led.remove_css_class("pressed");
            }
        }
        More::refresh(self, &s, first, prev.as_ref());
        self.meter.update(self.window.is_visible(), s.audio.surround_loaded, s.audio.headset_sink.clone());
        let ts = tray::State::from(&s);
        if *self.tray_state.borrow() != ts {
            if let Some(t) = &self.tray {
                let st = ts.clone();
                t.update(move |tr| tr.state = st);
            }
            *self.tray_state.borrow_mut() = ts;
        }
        self.filling.set(false);
    }

    fn low_battery(&self, pct: u8, charging: bool, threshold: u8) {
        if charging || pct > threshold.saturating_add(5) {
            self.notified_low.set(false);
            return;
        }
        if threshold > 0 && pct <= threshold && !self.notified_low.replace(true) {
            let n = gio::Notification::new("Casque G933 : batterie faible");
            n.set_body(Some(&format!("Il reste environ {pct} %. Pensez à le brancher.")));
            if let Some(app) = self.window.application() {
                app.send_notification(Some("low-battery"), &n);
            }
        }
    }

    fn build_eq(self: &Rc<Self>, bands: &[u16], min: i8, max: i8) {
        let me = self.clone();
        let mut v = Vec::new();
        for (i, f) in bands.iter().enumerate() {
            let col = gtk::Box::new(gtk::Orientation::Vertical, 6);
            let val = label("0", "eq-val");
            val.set_xalign(0.5);
            let sc = gtk::Scale::with_range(gtk::Orientation::Vertical, min as f64, max as f64, 1.0);
            sc.set_inverted(true);
            sc.set_draw_value(false);
            sc.set_size_request(-1, 190);
            sc.set_halign(gtk::Align::Center);
            let fl = label(&if *f >= 1000 { format!("{}k", f / 1000) } else { f.to_string() }, "muted eq-freq");
            fl.set_xalign(0.5);
            col.append(&val);
            col.append(&sc);
            col.append(&fl);
            self.eq_box.append(&col);
            let u = me.clone();
            let vl = val.clone();
            sc.connect_value_changed(move |s| {
                vl.set_text(&format!("{:+}", s.value() as i8));
                if u.filling.get() {
                    return;
                }
                let gains: Vec<i8> = u.eq_scales.borrow().iter().map(|(s, _)| s.value() as i8).collect();
                let tx = u.tx.clone();
                u.eq_deb.run(150, move || drop(tx.send(Cmd::Eq(gains, None))));
            });
            let _ = i;
            v.push((sc, val));
        }
        *self.eq_scales.borrow_mut() = v;
    }

    fn build_zone(self: &Rc<Self>, index: u8, title: &str, effects: &[EffectKind]) {
        let me = self.clone();
        let (c, _) = card(&format!("Éclairage — {title}"), if index == 0 { "accent-teal" } else { "accent-orange" });
        let tiles_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        tiles_box.add_css_class("tiles");
        tiles_box.set_homogeneous(true);
        let mut tiles = Vec::new();
        for k in EffectKind::ALL {
            if effects.contains(&k) {
                let t = tile(k.label());
                tiles_box.append(&t);
                tiles.push((k, t));
            }
        }
        c.append(&tiles_box);
        let row = |t: &str, w: &gtk::Widget, v: Option<&gtk::Label>| {
            let r = gtk::Box::new(gtk::Orientation::Vertical, 4);
            let h = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let l = label(t, "row-title");
            l.set_hexpand(true);
            h.append(&l);
            if let Some(v) = v {
                h.append(v);
            }
            r.append(&h);
            r.append(w);
            r
        };
        let color = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build()));
        color.set_halign(gtk::Align::Start);
        let color_row = row("Couleur", color.upcast_ref::<gtk::Widget>(), None);
        let speed = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, 20.0, 0.5);
        speed.set_draw_value(false);
        let speed_v = label("", "value");
        let speed_row = row("Durée d'un cycle", speed.upcast_ref::<gtk::Widget>(), Some(&speed_v));
        let intensity = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, 100.0, 1.0);
        intensity.set_draw_value(false);
        let intensity_v = label("", "value");
        let intensity_row = row("Luminosité", intensity.upcast_ref::<gtk::Widget>(), Some(&intensity_v));
        c.append(&color_row);
        c.append(&speed_row);
        c.append(&intensity_row);
        c.insert_before(&self.zones_box, Some(&self.more.viz_card));

        let zu = ZoneUi {
            index,
            tiles: tiles.clone(),
            color: color.clone(),
            color_row,
            speed: speed.clone(),
            speed_row,
            speed_v,
            intensity: intensity.clone(),
            intensity_row,
            intensity_v,
            light: Cell::new(Light::default()),
            deb: Debounce::default(),
        };
        self.zones.borrow_mut().push(zu);

        // Signals: each change edits the zone's current Light and sends it.
        let edit = move |u: &Rc<Ui>, delay: u64, f: &dyn Fn(&mut Light)| {
            if u.filling.get() {
                return;
            }
            let zones = u.zones.borrow();
            let Some(z) = zones.iter().find(|z| z.index == index) else { return };
            let mut l = z.light.get();
            f(&mut l);
            z.light.set(l);
            z.show_visibility(l.effect);
            let tx = u.tx.clone();
            z.deb.run(delay, move || drop(tx.send(Cmd::Light(index, l))));
        };
        for (k, t) in tiles {
            let u = me.clone();
            t.connect_clicked(move |_| {
                edit(&u, 0, &|l| l.effect = k);
                if let Some(z) = u.zones.borrow().iter().find(|z| z.index == index) {
                    let l = z.light.get();
                    u.filling.set(true);
                    z.show(&l);
                    u.filling.set(false);
                }
            });
        }
        let u = me.clone();
        color.connect_rgba_notify(move |b| {
            let c = from_rgba(&b.rgba());
            edit(&u, 100, &|l| l.color = c);
        });
        let u = me.clone();
        speed.connect_value_changed(move |s| {
            let ms = (s.value() * 1000.0) as u16;
            if let Some(z) = u.zones.borrow().iter().find(|z| z.index == index) {
                z.speed_v.set_text(&format!("{:.1} s", s.value()));
            }
            edit(&u, 150, &|l| l.period_ms = ms);
        });
        let u = me.clone();
        intensity.connect_value_changed(move |s| {
            let v = s.value() as u8;
            if let Some(z) = u.zones.borrow().iter().find(|z| z.index == index) {
                z.intensity_v.set_text(&format!("{v} %"));
            }
            edit(&u, 150, &|l| l.intensity = v);
        });
    }
}

impl ZoneUi {
    fn show_visibility(&self, e: EffectKind) {
        self.color_row.set_visible(matches!(e, EffectKind::Static | EffectKind::Breathe));
        self.speed_row.set_visible(matches!(e, EffectKind::Breathe | EffectKind::Cycle));
        self.intensity_row.set_visible(matches!(e, EffectKind::Breathe | EffectKind::Cycle));
        for (k, t) in &self.tiles {
            if *k == e {
                t.add_css_class("on");
            } else {
                t.remove_css_class("on");
            }
        }
    }

    fn show(&self, l: &Light) {
        self.light.set(*l);
        self.show_visibility(l.effect);
        self.color.set_rgba(&rgba(l.color));
        self.speed.set_value(l.period_ms as f64 / 1000.0);
        self.speed_v.set_text(&format!("{:.1} s", l.period_ms as f64 / 1000.0));
        self.intensity.set_value(l.intensity as f64);
        self.intensity_v.set_text(&format!("{} %", l.intensity));
    }
}

// ── Upgrade handling ──────────────────────────────────────────────────

/// True when the executable we run from was replaced or removed on disk.
fn binary_replaced() -> bool {
    std::fs::read_link("/proc/self/exe").is_ok_and(|p| p.to_string_lossy().ends_with(" (deleted)"))
}

fn restart_on_new_binary(ui: &Ui) {
    let exe = std::fs::read_link("/proc/self/exe")
        .map(|p| p.to_string_lossy().trim_end_matches(" (deleted)").to_string())
        .unwrap_or_else(|_| "g933ctl".into());
    if !std::path::Path::new(&exe).exists() {
        eprintln!("{exe} a été désinstallé : arrêt");
    } else {
        let bg = if ui.window.is_visible() { "" } else { " --background" };
        eprintln!("{exe} a été mis à jour : redémarrage");
        // start the new binary once this instance has released the application id
        let _ = std::process::Command::new("sh").arg("-c").arg(format!("sleep 1; exec '{exe}'{bg}")).spawn();
    }
    if let Some(app) = ui.window.application() {
        ui.hold.borrow_mut().take();
        app.quit();
    }
}

// ── Autostart ─────────────────────────────────────────────────────────

fn autostart_path() -> std::path::PathBuf {
    g933ctl::config::dir().parent().unwrap_or(std::path::Path::new(".")).join("autostart").join(format!("{APP_ID}.desktop"))
}

fn set_autostart(on: bool) -> std::io::Result<()> {
    let p = autostart_path();
    if !on {
        return match std::fs::remove_file(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
    }
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(
        &p,
        "[Desktop Entry]\nType=Application\nName=G933\nComment=Casque Logitech G933 en arrière-plan\nExec=g933ctl --background\nIcon=audio-headset\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n",
    )
}
