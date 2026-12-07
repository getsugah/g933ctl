//! Notification-area icon (StatusNotifierItem; on GNOME it needs the AppIndicator extension).

use g933ctl::service::{Cmd, Link, Snapshot};
use ksni::blocking::TrayMethods;
use std::sync::mpsc::Sender;

/// Requests the tray makes to the GTK side.
pub enum TrayEvent {
    Show,
    Quit,
}

#[derive(Clone, PartialEq, Default)]
pub struct State {
    pub link: String,
    pub battery: Option<(u8, bool)>,
    pub surround: bool,
    pub profiles: Vec<String>,
    pub active: Option<String>,
}

impl State {
    pub fn from(s: &Snapshot) -> Self {
        Self {
            link: match s.link {
                Link::NoDongle => "dongle non branché".into(),
                Link::Off => "casque éteint".into(),
                Link::On => "connecté".into(),
            },
            battery: s.battery.map(|b| (b.percent, b.charging)),
            surround: s.audio.surround_running,
            profiles: s.cfg.profiles.iter().map(|p| p.name.clone()).collect(),
            active: s.cfg.active_profile.clone(),
        }
    }
}

pub struct Tray {
    cmd: Sender<Cmd>,
    ui: Sender<TrayEvent>,
    pub state: State,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "g933ctl".into()
    }
    fn title(&self) -> String {
        "G933".into()
    }
    fn icon_name(&self) -> String {
        match self.state.battery {
            Some((_, true)) => "battery-good-charging-symbolic".into(),
            Some((p, _)) if p <= 15 => "battery-caution-symbolic".into(),
            _ => "audio-headset-symbolic".into(),
        }
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        let bat = match self.state.battery {
            Some((p, c)) => format!("Batterie {p} %{}", if c { " (en charge)" } else { "" }),
            None => format!("Casque {}", self.state.link),
        };
        ksni::ToolTip { title: "G933".into(), description: bat, icon_name: "audio-headset".into(), icon_pixmap: Vec::new() }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.ui.send(TrayEvent::Show);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let status = match self.state.battery {
            Some((p, c)) => format!("Batterie : {p} %{}", if c { " (en charge)" } else { "" }),
            None => format!("Casque : {}", self.state.link),
        };
        let mut items: Vec<ksni::MenuItem<Self>> = vec![
            StandardItem { label: status, enabled: false, ..Default::default() }.into(),
            MenuItem::Separator,
            StandardItem { label: "Afficher".into(), activate: Box::new(|t: &mut Self| drop(t.ui.send(TrayEvent::Show))), ..Default::default() }
                .into(),
            CheckmarkItem {
                label: "Surround 7.1".into(),
                checked: self.state.surround,
                activate: Box::new(|t: &mut Self| drop(t.cmd.send(Cmd::Action("@surround".into())))),
                ..Default::default()
            }
            .into(),
        ];
        let names: Vec<Option<String>> = std::iter::once(None).chain(self.state.profiles.iter().cloned().map(Some)).collect();
        if names.len() > 1 {
            let selected = names.iter().position(|n| *n == self.state.active).unwrap_or(0);
            let options = names.iter().map(|n| RadioItem { label: n.clone().unwrap_or_else(|| "Défaut".into()), ..Default::default() }).collect();
            items.push(
                SubMenu {
                    label: "Profil".into(),
                    submenu: vec![RadioGroup {
                        selected,
                        select: Box::new(move |t: &mut Self, i| drop(t.cmd.send(Cmd::UseProfile(names.get(i).cloned().flatten())))),
                        options,
                    }
                    .into()],
                    ..Default::default()
                }
                .into(),
            );
        }
        items.push(MenuItem::Separator);
        items.push(StandardItem { label: "Quitter".into(), icon_name: "application-exit".into(), activate: Box::new(|t: &mut Self| drop(t.ui.send(TrayEvent::Quit))), ..Default::default() }.into());
        items
    }
}

/// Start the icon; None when no tray host is reachable (the app still works without it).
pub fn spawn(cmd: Sender<Cmd>, ui: Sender<TrayEvent>) -> Option<ksni::blocking::Handle<Tray>> {
    match (Tray { cmd, ui, state: State::default() }).assume_sni_available(true).spawn() {
        Ok(h) => Some(h),
        Err(e) => {
            eprintln!("icône de notification indisponible : {e}");
            None
        }
    }
}
