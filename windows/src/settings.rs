//! Standalone settings editor for the Windows app.

use crate::config::{self, Codec, Config, DiscoveredMac, DisplayCfg, Monitor};
use crate::kvm::{self, KvmCfg, KvmState, Rect};
use eframe::egui;
use std::time::{Duration, Instant};

const DISCOVERY_INTERVAL: Duration = Duration::from_secs(2);
const RESOLUTIONS: [(u32, u32); 7] = [
    (1280, 720),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
    (2560, 1600),
    (3440, 1440),
    (3840, 2160),
];

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([640.0, 600.0])
            .with_resizable(true),
        ..Default::default()
    };
    eframe::run_native(
        "ScreenBridge Settings",
        options,
        Box::new(|_| Ok(Box::new(Settings::new()))),
    )
}

struct Settings {
    config: Config,
    saved: Config,
    monitors: Vec<Monitor>,
    macs: Vec<DiscoveredMac>,
    machines: Vec<config::Machine>,
    next_discovery: Instant,
    error: Option<String>,
    saved_notice: bool,
    confirm_close: bool,
    tab: Tab,
    kvm: KvmCfg,
    kvm_saved: KvmCfg,
    kvm_state: KvmState,
    /// Layout canvas: grab offset (world px) while dragging the Mac block, or a single Mac screen and its working layout.
    grab: Option<(i32, i32)>,
    arrange: bool,
    mac_edit: Option<(usize, Vec<Rect>)>,
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Displays,
    Layout,
    Keys,
    Clipboard,
    Machines,
}

impl Settings {
    fn new() -> Self {
        // The app creator runs after eframe establishes Windows DPI awareness.
        // Config::load may also enumerate monitors when creating defaults.
        let config = Config::load();
        let kvm = KvmCfg::load();
        Self {
            tab: Tab::Displays,
            kvm_saved: kvm.clone(),
            kvm,
            kvm_state: kvm::load_state(),
            grab: None,
            arrange: false,
            mac_edit: None,
            saved: config.clone(),
            config,
            monitors: config::monitors(),
            macs: config::load_discovered(),
            machines: config::load_machines(),
            next_discovery: Instant::now() + DISCOVERY_INTERVAL,
            error: None,
            saved_notice: false,
            confirm_close: false,
        }
    }

    fn save(&mut self) {
        let result = (|| {
            self.kvm.save().map_err(|error| format!("Could not save keyboard & mouse settings: {error}"))?;
            self.kvm_saved = self.kvm.clone();
            for (index, display) in self.config.displays.iter().enumerate() {
                if !(640..=7680).contains(&display.width)
                    || !(640..=7680).contains(&display.height)
                    || display.width % 2 != 0
                    || display.height % 2 != 0
                {
                    return Err(format!(
                        "Display {}: width and height must be even and between 640 and 7680 pixels.",
                        index + 1
                    ));
                }
            }
            if !self.config.displays.iter().any(|display| display.enabled) {
                return Err("Enable at least one display.".to_owned());
            }
            for (index, display) in self.config.displays.iter().enumerate() {
                if display.enabled
                    && self.config.displays[..index]
                        .iter()
                        .any(|other| other.enabled && other.monitor == display.monitor)
                {
                    return Err(format!(
                        "Display {}: two enabled displays cannot use the same monitor.",
                        index + 1
                    ));
                }
            }
            self.config
                .save()
                .map_err(|error| format!("Could not save settings: {error}"))
        })();

        match result {
            Ok(()) => {
                self.saved = self.config.clone();
                self.error = None;
                self.saved_notice = true;
                self.confirm_close = false;
            }
            Err(error) => {
                self.error = Some(error);
                self.saved_notice = false;
            }
        }
    }
}

impl eframe::App for Settings {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        if now >= self.next_discovery {
            self.macs = config::load_discovered();
            self.machines = config::load_machines();
            self.kvm_state = kvm::load_state();
            self.next_discovery = now + DISCOVERY_INTERVAL;
        }
        ctx.request_repaint_after(self.next_discovery.saturating_duration_since(now));

        if ctx.input(|input| input.viewport().close_requested())
            && self.dirty()
            && !self.confirm_close
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let before = (self.config.clone(), self.kvm.clone());
        let mut save_clicked = false;
        let mut close_clicked = false;

        egui::Panel::bottom("settings_actions").show(ui, |ui| {
            ui.horizontal(|ui| {
                save_clicked = ui.button("Save").clicked();
                close_clicked = ui.button("Close").clicked();
            });
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::RED, error);
            }
            if self.saved_notice {
                ui.label("Saved. Changes apply the next time you extend.");
            }
            if self.confirm_close {
                ui.label("Unsaved changes. Click Close again to discard them.");
            }
        });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                for (t, name) in [(Tab::Displays, "Displays"), (Tab::Layout, "Layout"), (Tab::Keys, "Keys"), (Tab::Clipboard, "Clipboard"), (Tab::Machines, "Machines")] {
                    ui.selectable_value(&mut self.tab, t, name);
                }
            });
            ui.separator();
            if self.tab != Tab::Displays {
                self.kvm_tab(ui);
                return;
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("Mac");
                let now = config::unix_now();
                let mac_label = |mac: &DiscoveredMac| {
                    let status = if now.saturating_sub(mac.last_seen) <= 10 {
                        "online"
                    } else {
                        "offline"
                    };
                    format!("{} ({status})", mac.name)
                };
                let selected_mac = if self.config.mac_name.is_empty() {
                    "Automatic (first Mac found)".to_owned()
                } else {
                    self.macs
                        .iter()
                        .find(|mac| mac.name == self.config.mac_name)
                        .map(&mac_label)
                        .unwrap_or_else(|| format!("{} (offline)", self.config.mac_name))
                };
                egui::ComboBox::from_id_salt("mac")
                    .selected_text(selected_mac)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.config.mac_name,
                            String::new(),
                            "Automatic (first Mac found)",
                        );
                        for mac in &self.macs {
                            ui.selectable_value(
                                &mut self.config.mac_name,
                                mac.name.clone(),
                                mac_label(mac),
                            );
                        }
                    });
                ui.label("Manual address (optional)");
                ui.add(
                    egui::TextEdit::singleline(&mut self.config.mac_address)
                        .hint_text("e.g. 192.168.1.104"),
                );
                ui.label(
                    egui::RichText::new(
                        "Use this if the Mac is on another network or not found automatically.",
                    )
                    .small()
                    .weak(),
                );

                ui.checkbox(&mut self.config.auto_connect, "Connect to the Mac in the background when ScreenBridge starts")
                    .on_hover_text("Keeps a tiny link to the Mac. No displays turn on until you toggle them (or mark them \"On at connect\").");

                ui.separator();
                ui.heading("Displays");
                let mut remove = None;
                egui::ScrollArea::horizontal()
                    .id_salt("display_scroll")
                    .show(ui, |ui| {
                        egui::Grid::new("displays")
                            .striped(true)
                            .min_col_width(0.0)
                            .show(ui, |ui| {
                                ui.label("Enabled");
                                ui.label("Resolution");
                                ui.label("Width × height");
                                ui.label("Monitor");
                                ui.label("Fullscreen");
                                ui.label("On at connect");
                                ui.label("");
                                ui.end_row();

                                for (index, display) in self.config.displays.iter_mut().enumerate()
                                {
                                    ui.checkbox(&mut display.enabled, "");
                                    let monitor = self
                                        .monitors
                                        .iter()
                                        .find(|monitor| monitor.device == display.monitor);
                                    let size = (display.width, display.height);
                                    let preset = RESOLUTIONS.contains(&size);
                                    let resolution = if preset {
                                        format!("{}x{}", size.0, size.1)
                                    } else {
                                        "Custom".to_owned()
                                    };
                                    egui::ComboBox::from_id_salt(("resolution", index))
                                        .width(110.0)
                                        .selected_text(resolution)
                                        .show_ui(ui, |ui| {
                                            for (width, height) in RESOLUTIONS {
                                                if ui
                                                    .selectable_label(
                                                        size == (width, height),
                                                        format!("{width}x{height}"),
                                                    )
                                                    .clicked()
                                                {
                                                    display.width = width;
                                                    display.height = height;
                                                }
                                            }
                                            if ui
                                                .add_enabled(
                                                    monitor.is_some(),
                                                    egui::Button::new("Match monitor"),
                                                )
                                                .clicked()
                                                && let Some(monitor) = monitor
                                            {
                                                display.width = monitor.width();
                                                display.height = monitor.height();
                                            }
                                            if !preset {
                                                let _ = ui.selectable_label(true, "Custom");
                                            }
                                        });
                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [52.0, ui.spacing().interact_size.y],
                                            egui::DragValue::new(&mut display.width),
                                        );
                                        ui.label("×");
                                        ui.add_sized(
                                            [52.0, ui.spacing().interact_size.y],
                                            egui::DragValue::new(&mut display.height),
                                        );
                                    });
                                    let monitor_label = self
                                        .monitors
                                        .iter()
                                        .enumerate()
                                        .find(|(_, monitor)| monitor.device == display.monitor)
                                        .map(|(index, monitor)| monitor.label(index))
                                        .unwrap_or_else(|| {
                                            format!("(disconnected) {}", display.monitor)
                                        });
                                    egui::ComboBox::from_id_salt(("monitor", index))
                                        .width(155.0)
                                        .wrap_mode(egui::TextWrapMode::Truncate)
                                        .selected_text(&monitor_label)
                                        .show_ui(ui, |ui| {
                                            for (index, monitor) in self.monitors.iter().enumerate()
                                            {
                                                ui.selectable_value(
                                                    &mut display.monitor,
                                                    monitor.device.clone(),
                                                    monitor.label(index),
                                                );
                                            }
                                        })
                                        .response
                                        .on_hover_text(monitor_label);
                                    ui.checkbox(&mut display.fullscreen, "");
                                    ui.checkbox(&mut display.auto_on, "");
                                    if ui.button("✕").on_hover_text("Remove display").clicked() {
                                        remove = Some(index);
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                if let Some(index) = remove {
                    self.config.displays.remove(index);
                }
                let unused_monitor = self.monitors.iter().find(|monitor| {
                    !self
                        .config
                        .displays
                        .iter()
                        .any(|display| display.enabled && display.monitor == monitor.device)
                });
                if ui
                    .add_enabled(
                        self.config.displays.len() < 4 && unused_monitor.is_some(),
                        egui::Button::new("Add display"),
                    )
                    .on_hover_text(
                        "Add up to four displays, using the first unused connected monitor.",
                    )
                    .clicked()
                    && let Some(monitor) = unused_monitor
                {
                    self.config.displays.push(DisplayCfg {
                        enabled: true,
                        width: monitor.width(),
                        height: monitor.height(),
                        monitor: monitor.device.clone(),
                        fullscreen: true,
                        auto_on: false,
                        fps: None,
                        mbps: None,
                        codec: None,
                    });
                }

                ui.separator();
                ui.heading("Stream");
                ui.horizontal(|ui| {
                    ui.label("Codec");
                    ui.radio_value(&mut self.config.codec, Codec::H264, "H.264")
                        .on_hover_text("Broad compatibility with hardware video decoders.");
                    ui.radio_value(&mut self.config.codec, Codec::Hevc, "HEVC")
                        .on_hover_text(
                            "More detail at the same bitrate; requires HEVC decoding support.",
                        );
                    ui.radio_value(&mut self.config.codec, Codec::Av1, "AV1")
                        .on_hover_text(
                            "Encoded on the Mac's CPU (SVT-AV1): better quality per Mbps, no limit from the single hardware encoder, uses about 2-3 Mac cores per 1440p display. Needs the AV1 Video Extension here.",
                        );
                    ui.radio_value(&mut self.config.codec, Codec::Vp9, "VP9")
                        .on_hover_text(
                            "Encoded on the Mac's CPU (libvpx): about 4 Mac cores per 1440p display. Needs the VP9 Video Extensions here.",
                        );
                });
                ui.add(egui::Slider::new(&mut self.config.mbps, 5..=100).text("Bitrate (Mbps)"))
                    .on_hover_text(
                        "Higher bitrate preserves more detail but uses more network bandwidth.",
                    );
                ui.horizontal(|ui| {
                    ui.label("Frame rate");
                    ui.radio_value(&mut self.config.fps, 60, "60")
                        .on_hover_text(
                            "60 frames per second uses less bandwidth and encoding work.",
                        );
                    ui.radio_value(&mut self.config.fps, 120, "120")
                        .on_hover_text(
                            "120 frames per second gives smoother motion with more encoding work.",
                        );
                });
                ui.label("Per display (blank = the settings above)");
                for (index, display) in self.config.displays.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("Display {}", index + 1));
                        egui::ComboBox::from_id_salt(("fps", index))
                            .width(60.0)
                            .selected_text(display.fps.map_or("fps".into(), |f| format!("{f} fps")))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut display.fps, None, "default");
                                ui.selectable_value(&mut display.fps, Some(60), "60 fps");
                                ui.selectable_value(&mut display.fps, Some(120), "120 fps");
                            });
                        egui::ComboBox::from_id_salt(("codec", index))
                            .width(70.0)
                            .selected_text(display.codec.map_or("codec", |c| c.label()))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut display.codec, None, "default");
                                for c in [Codec::H264, Codec::Hevc, Codec::Av1, Codec::Vp9] {
                                    ui.selectable_value(&mut display.codec, Some(c), c.label());
                                }
                            });
                        let mut own = display.mbps.is_some();
                        if ui.checkbox(&mut own, "").changed() {
                            display.mbps = own.then_some(self.config.mbps);
                        }
                        if let Some(m) = display.mbps.as_mut() {
                            ui.add(egui::DragValue::new(m).range(5..=100).suffix(" Mbps"));
                        } else {
                            ui.label("Mbps");
                        }
                    });
                }
                ui.checkbox(&mut self.config.speed, "Prioritize encoding speed")
                    .on_hover_text(
                        "Favor faster encoding over compression efficiency and image quality.",
                    );
                ui.checkbox(
                    &mut self.config.low_latency_rc,
                    "Apple low-latency rate control",
                )
                .on_hover_text(
                    "Ask the Mac encoder to minimize buffering while controlling the bitrate.",
                );
                ui.checkbox(
                    &mut self.config.cursor_overlay,
                    "Draw the cursor on the PC (lowest pointer lag)",
                )
                .on_hover_text(
                    "Draw the Mac pointer over the latest picture without waiting for a new video frame.",
                );
                ui.label(
                    egui::RichText::new(
                        "These are the starting values; change them live with F10 in a viewer.",
                    )
                    .small()
                    .weak(),
                );
            });
        });

        if (self.config.clone(), self.kvm.clone()) != before {
            self.error = None;
            self.saved_notice = false;
            self.confirm_close = false;
        }
        // Process buttons after the fields so a focus-losing edit is saved too.
        if save_clicked {
            self.save();
            ctx.request_repaint();
        }
        if close_clicked {
            if !self.dirty() || self.confirm_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                self.confirm_close = true;
                ctx.request_repaint();
            }
        }
    }
}

impl Settings {
    fn dirty(&self) -> bool {
        self.config != self.saved || self.kvm != self.kvm_saved
    }

    /// Layout, Keys and Clipboard: the PC -> Mac keyboard and mouse (KVM).
    fn kvm_tab(&mut self, ui: &mut egui::Ui) {
        match self.tab {
            Tab::Layout => self.layout(ui),
            Tab::Machines => self.machines_tab(ui),
            Tab::Keys => {
                const MAC: [&str; 3] = ["Control", "Option", "Command"];
                egui::Grid::new("kvm_mods").num_columns(2).show(ui, |ui| {
                    for (i, pc) in ["Ctrl", "Alt", "Win"].into_iter().enumerate() {
                        ui.label(format!("{pc} sends"));
                        egui::ComboBox::from_id_salt(pc).selected_text(MAC[self.kvm.mods[i].min(2)]).show_ui(ui, |ui| {
                            for (v, name) in MAC.into_iter().enumerate() {
                                ui.selectable_value(&mut self.kvm.mods[i], v, name);
                            }
                        });
                        ui.end_row();
                    }
                });
                ui.label("Pause/Break brings the keyboard and mouse back to the PC.");
                ui.horizontal(|ui| {
                    ui.label("Switch-computer hotkey");
                    ui.text_edit_singleline(&mut self.kvm.hotkey);
                });
                ui.label("Brings the Mac screens up and the keyboard and mouse to the Mac; press it again to come back. Like Ctrl+Shift+Alt+Home; empty turns it off.");
            }
            _ => {
                ui.checkbox(&mut self.kvm.clip, "Share the clipboard with the Mac");
                ui.label("Text, images (PNG) and files up to 8 MB.");
            }
        }
    }

    /// Linux machines heard on the network, and which of them the keyboard and mouse can switch to.
    fn machines_tab(&mut self, ui: &mut egui::Ui) {
        ui.label("Linux computers running ScreenBridge (like the Steam Deck) appear here on their own. Turn one on to move the keyboard and mouse to it with its hotkey; press the hotkey again, or Pause/Break, to come back.");
        ui.add_space(6.0);
        let now = config::unix_now();
        let host = |a: &str| a.rsplit_once(':').map_or(a, |(h, _)| h).to_string();
        // A machine saved by IP only (the old "deck" setting) takes its announced id; stored with the next Save.
        kvm::adopt(&mut self.kvm.machines, &self.machines);
        // One row per machine heard, then per saved one not heard (yet).
        let mut rows: Vec<(Option<config::Machine>, Option<usize>)> = self
            .machines
            .iter()
            .map(|m| (Some(m.clone()), self.kvm.machines.iter().position(|t| t.id == m.id || (t.id.is_empty() && host(&t.address) == m.ip))))
            .collect();
        for i in 0..self.kvm.machines.len() {
            if !rows.iter().any(|r| r.1 == Some(i)) {
                rows.push((None, Some(i)));
            }
        }
        if rows.is_empty() {
            ui.label("None found yet. Make sure ScreenBridge is running on the other computer and it is on this network.");
            return;
        }
        egui::Grid::new("machines").num_columns(5).striped(true).show(ui, |ui| {
            for h in ["Name", "Address", "Status", "Use", "Hotkey"] {
                ui.strong(h);
            }
            ui.end_row();
            let mut remove = None;
            for (m, used) in rows {
                let t = used.map(|i| self.kvm.machines[i].clone());
                ui.label(m.as_ref().map_or_else(|| t.as_ref().unwrap().name.clone(), |m| m.name.clone()));
                ui.label(m.as_ref().map_or_else(|| host(&t.as_ref().unwrap().address), |m| m.ip.clone()));
                let online = m.as_ref().is_some_and(|m| now.saturating_sub(m.last_seen) <= 10);
                let offers = m.as_ref().map(|m| [(m.input != 0, "keyboard and mouse"), (m.screen != 0, "screen")].iter().filter(|o| o.0).map(|o| o.1).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                ui.label(if online { "online" } else { "offline" }).on_hover_text(if offers.is_empty() { "Not heard on the network".to_string() } else { format!("Offers: {offers}") });
                let mut on = used.is_some();
                if ui.checkbox(&mut on, "").changed() {
                    match (on, used, &m) {
                        (true, None, Some(m)) => {
                            let hotkey = if self.kvm.machines.is_empty() { "Ctrl+Shift+Alt+End".into() } else { String::new() };
                            self.kvm.machines.push(kvm::Target { id: m.id.clone(), name: m.name.clone(), address: m.ip.clone(), hotkey });
                        }
                        (false, Some(i), _) => remove = Some(i),
                        _ => {}
                    }
                }
                match used {
                    Some(i) => {
                        ui.add(egui::TextEdit::singleline(&mut self.kvm.machines[i].hotkey).desired_width(160.0).hint_text("Ctrl+Shift+Alt+End"));
                    }
                    None => {
                        ui.label("");
                    }
                }
                ui.end_row();
            }
            if let Some(i) = remove {
                self.kvm.machines.remove(i);
            }
        });
        ui.add_space(6.0);
        ui.label("Showing a machine's screen on a PC monitor comes in a later version.");
    }

    fn layout(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.kvm.enabled, "Share this PC's keyboard and mouse with the Mac")
            .on_hover_text("Push the pointer through the linked edge to move to the Mac. Don't run KvmBridge at the same time.");
        ui.horizontal(|ui| {
            ui.label("Mac address");
            ui.text_edit_singleline(&mut self.kvm.host);
            ui.label("Port");
            ui.add(egui::DragValue::new(&mut self.kvm.port));
        });
        ui.horizontal(|ui| {
            ui.label("Pointer speed on the Mac");
            ui.add(egui::Slider::new(&mut self.kvm.gain, 0.25..=4.0).logarithmic(true));
        });
        ui.horizontal(|ui| {
            ui.label("Jump to the iPad from");
            let name = |s: Option<usize>| s.map_or("the main screen".to_string(), |i| format!("PC {}", i + 1));
            egui::ComboBox::from_id_salt("ipad_screen").selected_text(name(self.kvm.ipad_screen)).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.kvm.ipad_screen, None, name(None));
                for i in 0..kvm::pc_screens(&self.monitors).len() {
                    ui.selectable_value(&mut self.kvm.ipad_screen, Some(i), name(Some(i)));
                }
            });
            egui::ComboBox::from_id_salt("ipad_side").selected_text(&self.kvm.ipad_side).show_ui(ui, |ui| {
                for s in ["bottom", "top", "left", "right", "off"] {
                    ui.selectable_value(&mut self.kvm.ipad_side, s.to_string(), s);
                }
            });
        })
        .response
        .on_hover_text("Push that edge (purple) to go straight to the iPad through the Mac.");
        ui.checkbox(&mut self.kvm.edge_continuity, "Allow edge continuity")
            .on_hover_text("Move the pointer across the linked edge to switch computers. When off, only the hotkey switches.");
        ui.indent("ipad_without_edge", |ui| {
            ui.add_enabled(!self.kvm.edge_continuity, egui::Checkbox::new(&mut self.kvm.ipad_without_edge, "Keep iPad edge jump"))
                .on_hover_text("Still allow pushing the purple edge to jump straight to the iPad while edge continuity is off.");
        });
        ui.checkbox(&mut self.kvm.screen_change, "Allow screen change")
            .on_hover_text("Bring the Mac virtual screens to the front on edge crossing and minimize them on return. The hotkey always brings them up.");
        ui.horizontal(|ui| {
            ui.label("Mouse update rate");
            let name = |v: u64| match v { 2 => "500 Hz (2 ms)", 4 => "250 Hz (4 ms)", _ => "1000 Hz (1 ms)" };
            egui::ComboBox::from_id_salt("poll_ms").selected_text(name(self.kvm.poll_ms)).show_ui(ui, |ui| {
                for v in [1, 2, 4] {
                    ui.selectable_value(&mut self.kvm.poll_ms, v, name(v));
                }
            });
        })
        .response
        .on_hover_text("How often raw mouse movement is sent to the Mac. 1000 Hz is smoothest; try 500 Hz if Mac helper CPU is high.");
        ui.checkbox(&mut self.arrange, "Arrange the Mac's own screens (sent to the Mac)");

        let state = &self.kvm_state;
        let mons = kvm::pc_screens(&self.monitors);
        let pc = kvm::union(mons.iter().copied());
        let (screens, ids, origin) = kvm::mac_screens(&state.mac_geo);
        let macs = self.mac_edit.as_ref().map(|e| e.1.clone()).unwrap_or_else(|| screens.clone());
        let block = kvm::union(screens.iter().copied());
        let m = kvm::place(pc, block.w, block.h, &self.kvm.side, self.kvm.offset);

        let desc_h = 24.0;
        let size = ui.available_size() - egui::vec2(0.0, desc_h);
        let (resp, painter) = ui.allocate_painter(size.max(egui::vec2(100.0, 100.0)), egui::Sense::drag());
        let area = resp.rect;
        let pad = if state.ipad.is_empty() { 40 } else { 1220 };
        let (ww, wh) = ((pc.w + 2 * (block.w + pad)) as f32, (pc.h + 2 * (block.h + pad)) as f32);
        let scale = (area.width() / ww).min(area.height() / wh);
        let (cx, cy) = (pc.x as f32 + pc.w as f32 / 2.0, pc.y as f32 + pc.h as f32 / 2.0);
        let to_view = |r: Rect| {
            let p = |x: i32, y: i32| area.center() + egui::vec2((x as f32 - cx) * scale, (y as f32 - cy) * scale);
            egui::Rect::from_min_max(p(r.x, r.y), p(r.right(), r.bottom()))
        };
        let to_world = |p: egui::Pos2| (((p.x - area.center().x) / scale + cx) as i32, ((p.y - area.center().y) / scale + cy) as i32);
        let snap = (12.0 / scale) as i32;

        // Drag: the whole Mac block around the PC, or (arranging) one Mac screen around the others.
        if let Some(p) = resp.interact_pointer_pos() {
            let (wx, wy) = to_world(p);
            if resp.drag_started() {
                if self.arrange {
                    if macs.len() > 1
                        && let Some(i) = macs.iter().position(|s| Rect { x: s.x + m.x, y: s.y + m.y, ..*s }.contains(wx, wy))
                    {
                        self.grab = Some((wx - m.x - macs[i].x, wy - m.y - macs[i].y));
                        self.mac_edit = Some((i, macs.clone()));
                    }
                } else if m.contains(wx, wy) {
                    self.grab = Some((wx - m.x, wy - m.y));
                }
            } else if let Some((gx, gy)) = self.grab {
                if let Some((i, edit)) = &mut self.mac_edit {
                    let cur = edit[*i];
                    let rest = kvm::union(edit.iter().enumerate().filter(|(j, _)| j != i).map(|(_, r)| *r));
                    let (side, off) = kvm::snap(rest, cur.w, cur.h, wx - gx - m.x, wy - gy - m.y, snap);
                    edit[*i] = kvm::place(rest, cur.w, cur.h, side, Some(off));
                } else {
                    let (side, off) = kvm::snap(pc, block.w, block.h, wx - gx, wy - gy, snap);
                    self.kvm.side = side.to_owned();
                    self.kvm.offset = Some(off);
                }
            }
        }
        if resp.drag_stopped() {
            if let Some((_, edit)) = self.mac_edit.take()
                && !ids.contains(&0)
            {
                // New origins in Mac coordinates; Hammerspoon keeps the main display at 0,0.
                let parts: Vec<String> = edit.iter().zip(&ids).map(|(r, id)| format!("{id},{},{}", r.x + origin.0, r.y + origin.1)).collect();
                kvm::request(&format!("La {}", parts.join(";")));
            }
            self.grab = None;
        }

        let stroke = egui::Stroke::new(1.0, egui::Color32::from_gray(90));
        let font = egui::FontId::proportional(12.0);
        let text = egui::Color32::BLACK;
        for (i, r) in mons.iter().enumerate() {
            let v = to_view(*r);
            painter.rect(v, 0.0, egui::Color32::from_rgb(210, 214, 220), stroke, egui::StrokeKind::Inside);
            painter.text(v.center(), egui::Align2::CENTER_CENTER, format!("PC {}\n{}×{}", i + 1, r.w, r.h), font.clone(), text);
        }
        let dragging = self.mac_edit.as_ref().map(|e| e.0);
        let macs = self.mac_edit.as_ref().map(|e| e.1.clone()).unwrap_or(macs);
        for (i, s) in macs.iter().enumerate() {
            let v = to_view(Rect { x: m.x + s.x, y: m.y + s.y, ..*s });
            let hot = dragging == Some(i) || (self.grab.is_some() && dragging.is_none());
            let fill = if hot { egui::Color32::from_rgb(120, 170, 235) } else { egui::Color32::from_rgb(150, 190, 240) };
            painter.rect(v, 0.0, fill, stroke, egui::StrokeKind::Inside);
            let main = s.x + origin.0 == 0 && s.y + origin.1 == 0 && dragging.is_none();
            let name = if macs.len() > 1 { format!("Mac {}", i + 1) } else { "Mac".into() };
            painter.text(v.center(), egui::Align2::CENTER_CENTER, format!("{name}{}\n{}×{}", if main { " (main)" } else { "" }, s.w, s.h), font.clone(), text);
        }
        if dragging.is_none()
            && let Some(ip) = kvm::ipad_rect(state, m)
        {
            let v = to_view(ip);
            painter.rect(v, 0.0, egui::Color32::from_rgb(225, 210, 245), stroke, egui::StrokeKind::Inside);
            painter.text(v.center(), egui::Align2::CENTER_CENTER, "iPad\n(Universal Control)", font.clone(), text);
        }
        let link = kvm::build(&self.kvm, &state.mac_geo, &self.monitors);
        if link.ipad.w > 0 && !state.ipad.is_empty() && !self.arrange && link.ipad_edge_ok {
            let v = to_view(link.ipad);
            let (p, q) = match link.ipad_side.as_str() {
                "top" => (v.left_top(), v.right_top()),
                "left" => (v.left_top(), v.left_bottom()),
                "right" => (v.right_top(), v.right_bottom()),
                "bottom" => (v.left_bottom(), v.right_bottom()),
                _ => (v.center(), v.center()),
            };
            painter.line_segment([p, q], egui::Stroke::new(5.0, egui::Color32::from_rgb(150, 90, 220)));
        }
        if link.ok && !self.arrange && link.edge_continuity {
            let v = to_view(pc);
            let along = |o: i32| if kvm::hz(&self.kvm.side) { area.center().x + (o as f32 - cx) * scale } else { area.center().y + (o as f32 - cy) * scale };
            let (a, b) = (along(link.o0), along(link.o1));
            let (p, q) = match self.kvm.side.as_str() {
                "top" => (egui::pos2(a, v.top()), egui::pos2(b, v.top())),
                "left" => (egui::pos2(v.left(), a), egui::pos2(v.left(), b)),
                "right" => (egui::pos2(v.right(), a), egui::pos2(v.right(), b)),
                _ => (egui::pos2(a, v.bottom()), egui::pos2(b, v.bottom())),
            };
            painter.line_segment([p, q], egui::Stroke::new(5.0, egui::Color32::from_rgb(30, 170, 80)));
        }
        ui.label(link.desc);
    }
}
