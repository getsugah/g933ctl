//! « Niveaux » card: vu-meters of the surround inputs and of the headset output.

use super::{card, label, Ui};
use adw::prelude::*;
use g933ctl::meter::{Chan, Meter, FLOOR_DB};
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

const TOP_DB: f32 = 3.0;
const BOTTOM_DB: f32 = -60.0;
const IN_NAMES: [&str; 8] = ["FL", "FR", "FC", "LFE", "RL", "RR", "SL", "SR"];
const OUT_NAMES: [&str; 2] = ["G", "D"];

pub struct MeterUi {
    pub card: gtk::Box,
    area: gtk::DrawingArea,
    info: gtk::Label,
    reset: gtk::Button,
    meter: RefCell<Option<Meter>>,
}

impl MeterUi {
    pub fn new() -> Self {
        let (c, head) = card("Niveaux", "");
        let reset = gtk::Button::with_label("Remettre à zéro");
        reset.add_css_class("tile");
        reset.set_hexpand(true);
        reset.set_halign(gtk::Align::End);
        head.append(&reset);
        let info = label("", "muted");
        c.append(&info);
        let area = gtk::DrawingArea::new();
        area.set_content_height(250);
        area.set_hexpand(true);
        c.append(&area);
        c.append(&label(
            "Entrées : les 8 canaux reçus par « G933 Surround 7.1 ». Sortie : ce qui part vers le casque. Barre = niveau moyen, trait = crête, repère = crête maintenue. Sortie au-dessus de 0 dBFS = saturation réelle (rouge) : baissez la préamplification du surround. Entrée au-dessus de 0 dBFS = simple dépassement (orange), sans conséquence.",
            "muted wrap",
        ));
        Self { card: c, area, info, reset, meter: RefCell::new(None) }
    }

    pub fn connect(ui: &Rc<Ui>) {
        let u = ui.clone();
        ui.meter.reset.connect_clicked(move |_| {
            if let Some(m) = u.meter.meter.borrow().as_ref() {
                m.reset_clips();
            }
        });
        let u = ui.clone();
        ui.meter.area.set_draw_func(move |_, cr, w, h| {
            let m = u.meter.meter.borrow();
            let (ins, outs) = match m.as_ref() {
                Some(m) => (m.inputs.lock().unwrap().clone(), m.outputs.lock().unwrap().clone()),
                None => (Vec::new(), Vec::new()),
            };
            draw(cr, w as f64, h as f64, &ins, &outs);
        });
        // redraw at ~25 fps while measuring
        let u = ui.clone();
        glib::timeout_add_local(Duration::from_millis(40), move || {
            if u.meter.meter.borrow().is_some() {
                u.meter.area.queue_draw();
            }
            glib::ControlFlow::Continue
        });
    }

    /// Start / stop / retarget the capture (called from the UI refresh).
    pub fn update(&self, visible: bool, surround_loaded: bool, headset: Option<String>) {
        let want = visible.then(|| (surround_loaded.then(|| g933ctl::audio::SURROUND_NODE.to_string()), headset));
        let mut cur = self.meter.borrow_mut();
        match (&want, cur.as_ref()) {
            (None, Some(_)) => *cur = None,
            (Some(t), Some(m)) if m.targets() != t => *cur = Some(Meter::start(t.0.clone(), t.1.clone())),
            (Some(t), None) if t.0.is_some() || t.1.is_some() => *cur = Some(Meter::start(t.0.clone(), t.1.clone())),
            _ => {}
        }
        // summary line
        let txt = match cur.as_ref() {
            None => "Mesure arrêtée (fenêtre cachée ou casque absent de PipeWire)".to_string(),
            Some(m) => {
                let outs = m.outputs.lock().unwrap().clone();
                // only the headset output really clips (float -> 16-bit); input overs are
                // absorbed by the float filter
                let events: u64 = outs.iter().map(|c| c.clip_events).sum();
                let worst = outs.iter().map(|c| c.max_db).fold(FLOOR_DB, f32::max);
                let hold = outs.iter().map(|c| c.hold_db).fold(FLOOR_DB, f32::max);
                let marge = if hold <= FLOOR_DB { "—".to_string() } else { format!("{:.1} dB", -hold) };
                let sat = if events == 0 {
                    "aucune saturation casque".to_string()
                } else {
                    format!("{events} saturation{} casque (max {worst:+.1} dBFS)", if events > 1 { "s" } else { "" })
                };
                let src = if m.targets().0.is_some() { "" } else { " · surround non chargé : entrées non mesurées" };
                format!("Marge : {marge} · {sat}{src}")
            }
        };
        self.info.set_text(&txt);
    }
}

fn y_of(db: f32, top: f64, height: f64) -> f64 {
    let t = ((db.clamp(BOTTOM_DB, TOP_DB) - BOTTOM_DB) / (TOP_DB - BOTTOM_DB)) as f64;
    top + height * (1.0 - t)
}

fn color(db: f32) -> (f64, f64, f64) {
    if db >= 0.0 {
        (1.0, 0.23, 0.19)
    } else if db >= -6.0 {
        (1.0, 0.54, 0.16)
    } else {
        (0.10, 0.84, 0.82)
    }
}

fn draw(cr: &gtk::cairo::Context, w: f64, h: f64, ins: &[Chan], outs: &[Chan]) {
    let (top, bottom_pad, left_pad) = (8.0, 46.0, 34.0);
    let height = h - top - bottom_pad;
    // scale
    cr.set_font_size(10.0);
    for db in [0.0f32, -6.0, -12.0, -24.0, -40.0, -60.0] {
        let y = y_of(db, top, height);
        cr.set_source_rgba(1.0, 1.0, 1.0, if db == 0.0 { 0.35 } else { 0.10 });
        cr.rectangle(left_pad, y, w - left_pad, 1.0);
        let _ = cr.fill();
        cr.set_source_rgba(0.72, 0.77, 0.80, 1.0);
        cr.move_to(2.0, y + 3.5);
        let _ = cr.show_text(&format!("{db:.0}"));
    }
    // 8 inputs, a gap, 2 outputs
    let slots = 8.0 + 1.5 + 2.0;
    let slot = (w - left_pad) / slots;
    let bar = (slot * 0.55).min(34.0);
    let draw_one = |i: f64, name: &str, c: Option<&Chan>, output: bool| {
        // input overs are harmless (float filter): orange; output clipping is real: red
        let (lr, lg, lb) = if output { (1.0, 0.23, 0.19) } else { (1.0, 0.54, 0.16) };
        let x = left_pad + slot * i + (slot - bar) / 2.0;
        // trough
        cr.set_source_rgba(0.14, 0.20, 0.24, 1.0);
        cr.rectangle(x, top, bar, height);
        let _ = cr.fill();
        if let Some(c) = c {
            let (r, g, b) = color(c.peak_db);
            // rms fill
            let y = y_of(c.rms_db, top, height);
            cr.set_source_rgba(r, g, b, 0.85);
            cr.rectangle(x, y, bar, top + height - y);
            let _ = cr.fill();
            // peak line
            if c.peak_db > BOTTOM_DB {
                let y = y_of(c.peak_db, top, height);
                cr.set_source_rgba(0.93, 0.96, 0.97, 0.9);
                cr.rectangle(x, y, bar, 2.0);
                let _ = cr.fill();
            }
            // hold tick
            if c.hold_db > BOTTOM_DB {
                let (r, g, b) = color(c.hold_db);
                let y = y_of(c.hold_db, top, height);
                cr.set_source_rgba(r, g, b, 1.0);
                cr.rectangle(x - 2.0, y - 1.0, bar + 4.0, 3.0);
                let _ = cr.fill();
            }
            // clip lamp
            if c.clips > 0 {
                cr.set_source_rgba(lr, lg, lb, 1.0);
                cr.rectangle(x, top - 6.0, bar, 5.0);
                let _ = cr.fill();
            }
        }
        // label
        cr.set_source_rgba(0.93, 0.96, 0.97, 1.0);
        cr.set_font_size(11.0);
        let ext = cr.text_extents(name).ok().map_or(0.0, |e| e.width());
        cr.move_to(x + bar / 2.0 - ext / 2.0, top + height + 14.0);
        let _ = cr.show_text(name);
        if let Some(c) = c {
            let sub = if c.clips > 0 {
                if output { format!("{} sat.", c.clip_events) } else { format!("{} dépass.", c.clip_events) }
            } else if c.silent {
                "silence".into()
            } else {
                format!("{:.0}", c.peak_db)
            };
            cr.set_font_size(9.0);
            if c.clips > 0 {
                cr.set_source_rgba(lr, lg + 0.12, lb + 0.11, 1.0);
            } else {
                cr.set_source_rgba(0.72, 0.77, 0.80, 0.9);
            }
            let ext = cr.text_extents(&sub).ok().map_or(0.0, |e| e.width());
            cr.move_to(x + bar / 2.0 - ext / 2.0, top + height + 27.0);
            let _ = cr.show_text(&sub);
        }
    };
    for (i, n) in IN_NAMES.iter().enumerate() {
        draw_one(i as f64, n, ins.get(i), false);
    }
    for (i, n) in OUT_NAMES.iter().enumerate() {
        draw_one(9.5 + i as f64, n, outs.get(i), true);
    }
    // group captions
    cr.set_font_size(10.0);
    cr.set_source_rgba(0.72, 0.77, 0.80, 0.8);
    cr.move_to(left_pad + 4.0, h - 1.0);
    let _ = cr.show_text("ENTRÉES SURROUND");
    cr.move_to(left_pad + slot * 9.5 + 4.0, h - 1.0);
    let _ = cr.show_text("SORTIE CASQUE");
}
