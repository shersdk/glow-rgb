//! glow's modern UI.
//!
//! Run with no arguments for the window; run with `--apply` to re-apply the
//! saved colour headlessly (that is what the logon entry calls).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use eframe::egui;
use glow::openrgb::{self, Kind};
use glow::{Board, protocol};

const ACCENT: egui::Color32 = egui::Color32::from_rgb(124, 92, 255);
const CARD: egui::Color32 = egui::Color32::from_rgb(24, 26, 34);
const MUTED: egui::Color32 = egui::Color32::from_rgb(148, 153, 168);
const PAGE: egui::Color32 = egui::Color32::from_rgb(13, 14, 19);

const PRESETS: &[(&str, (u8, u8, u8))] = &[
    ("Warm", (255, 150, 60)),
    ("Sunset", (255, 60, 90)),
    ("Magenta", (255, 40, 200)),
    ("Violet", (140, 70, 255)),
    ("Ice", (60, 160, 255)),
    ("Teal", (0, 220, 200)),
    ("Lime", (150, 255, 60)),
    ("White", (255, 245, 230)),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    Solid,
    Rainbow,
    Breathing,
}

impl Effect {
    fn label(self) -> &'static str {
        match self {
            Effect::Solid => "Solid",
            Effect::Rainbow => "Rainbow",
            Effect::Breathing => "Breathing",
        }
    }
}

struct Detection {
    client: Option<openrgb::Client>,
    devices: Vec<openrgb::Device>,
    status: String,
}

struct App {
    board: Option<Board>,
    board_note: String,
    board_on: bool,

    color: [u8; 3],
    brightness: u8,
    effect: Effect,
    leds: u16,

    devices: Vec<openrgb::Device>,
    enabled: Vec<bool>,
    client: Option<openrgb::Client>,
    detecting: bool,
    rx: Option<Receiver<Detection>>,
    signalrgb: bool,

    started: Instant,
    last_push: Option<Instant>,
    last_key: Option<(u8, u8, u8, u8, Effect, bool, Vec<bool>)>,
    status: String,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> App {
        style(&cc.egui_ctx);
        let (board, board_note) = match Board::open() {
            Some(b) => (
                Some(b),
                "MSI PRO X670-P WIFI · 2 ARGB + 2 RGB headers".to_string(),
            ),
            None => (
                None,
                "no MYSTIC LIGHT controller found (is SignalRGB hogging it?)".to_string(),
            ),
        };

        let mut app = App {
            board,
            board_note,
            board_on: true,
            color: [255, 150, 60],
            brightness: 70,
            effect: Effect::Solid,
            leds: 60,
            devices: Vec::new(),
            enabled: Vec::new(),
            client: None,
            detecting: false,
            rx: None,
            signalrgb: glow::signalrgb_running(),
            started: Instant::now(),
            last_push: None,
            last_key: None,
            status: "ready".into(),
        };
        app.load_saved();
        app.detect_openrgb();
        app
    }

    fn load_saved(&mut self) {
        if let Some((rgb, brightness, leds)) = read_settings() {
            self.color = [rgb.0, rgb.1, rgb.2];
            self.brightness = brightness;
            self.leds = leds;
        }
    }

    fn detect_openrgb(&mut self) {
        if self.detecting {
            return;
        }
        self.detecting = true;
        self.status = "starting OpenRGB and detecting RAM/GPU lighting...".into();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut log: Vec<String> = Vec::new();
            let mut sink = |m: &str| log.push(m.to_string());
            let mut client = openrgb::ensure_server(&mut sink);
            let devices = match client.as_mut() {
                Some(c) => c.devices().unwrap_or_default(),
                None => Vec::new(),
            };
            let status = log.join(" · ");
            let _ = tx.send(Detection {
                client,
                devices,
                status,
            });
        });
        self.rx = Some(rx);
    }

    fn poll_detection(&mut self) {
        let Some(rx) = &self.rx else { return };
        if let Ok(d) = rx.try_recv() {
            self.detecting = false;
            self.rx = None;
            self.client = d.client;
            // The motherboard is driven natively; OpenRGB also exposes it, so
            // drop it here rather than offering the same LEDs twice.
            self.devices = d
                .devices
                .into_iter()
                .filter(|dev| dev.kind != Kind::Motherboard)
                .filter(|dev| !dev.description.contains("Mystic Light"))
                .filter(|dev| dev.driveable())
                .collect();
            self.enabled = vec![true; self.devices.len()];
            self.status = if self.devices.is_empty() {
                format!("{} — no memory or GPU lighting exposed", d.status)
            } else {
                format!("{} extra device(s) through OpenRGB", self.devices.len())
            };
            self.last_key = None;
        }
    }

    fn animated(&self) -> bool {
        self.effect != Effect::Solid
    }

    /// Push one frame to every enabled target, throttled while animating.
    fn tick(&mut self) {
        let t = self.started.elapsed().as_secs_f32();
        let key = (
            self.color[0],
            self.color[1],
            self.color[2],
            self.brightness,
            self.effect,
            self.board_on,
            self.enabled.clone(),
        );
        let changed = self.last_key.as_ref() != Some(&key);
        let due = self
            .last_push
            .map(|l| l.elapsed() >= Duration::from_millis(40))
            .unwrap_or(true);
        if !(changed || (self.animated() && due)) {
            return;
        }
        self.last_push = Some(Instant::now());
        self.last_key = Some(key);

        let look = Look {
            color: self.color,
            brightness: self.brightness,
            effect: self.effect,
        };

        if self.board_on {
            if let Some(board) = &self.board {
                let n = self.leds.max(1) as usize;
                let pixels: Vec<u8> = (0..n)
                    .flat_map(|i| {
                        let c = look.sample(i, n, t);
                        [c.0, c.1, c.2]
                    })
                    .collect();
                let solid_12v = look.sample(0, 1, t);
                if let Err(e) = board.set_frame(self.leds, &pixels, &pixels, solid_12v) {
                    self.status = format!("controller error: {e}");
                }
            }
        }

        if let Some(client) = self.client.as_mut() {
            for (i, dev) in self.devices.iter().enumerate() {
                if !self.enabled.get(i).copied().unwrap_or(false) || dev.leds == 0 {
                    continue;
                }
                let n = dev.leds as usize;
                let colors: Vec<(u8, u8, u8)> = (0..n).map(|k| look.sample(k, n, t)).collect();
                if let Err(e) = client.set_colors(dev, &colors) {
                    self.status = format!("OpenRGB error: {e}");
                    self.client = None;
                    break;
                }
            }
        }
    }

    fn save(&mut self) {
        let rgb = (self.color[0], self.color[1], self.color[2]);
        match write_settings(rgb, self.brightness, self.leds) {
            Ok(path) => self.status = format!("saved to {path}"),
            Err(e) => self.status = e,
        }
    }
}

#[derive(Clone, Copy)]
struct Look {
    color: [u8; 3],
    brightness: u8,
    effect: Effect,
}

impl Look {
    fn sample(&self, index: usize, total: usize, t: f32) -> (u8, u8, u8) {
        let base = (self.color[0], self.color[1], self.color[2]);
        let level = self.brightness as f32 / 100.0;
        let rgb = match self.effect {
            Effect::Solid => base,
            Effect::Rainbow => {
                let hue = (index as f32 / total.max(1) as f32 + t * 0.12) % 1.0;
                protocol::hue_to_rgb(hue)
            }
            Effect::Breathing => {
                let pulse = 0.45 + 0.55 * (0.5 + 0.5 * (t * 2.0).sin());
                scale(base, pulse)
            }
        };
        scale(rgb, level)
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(Duration::from_millis(33));
        self.poll_detection();

        egui::Frame::NONE
            .fill(PAGE)
            .inner_margin(egui::Margin::symmetric(20, 16))
            .show(ui, |ui| {
                self.header(ui);

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);

                let height = ui.available_height() - 30.0;
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(270.0, height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| self.device_column(ui),
                    );
                    ui.add_space(6.0);
                    ui.vertical(|ui| self.controls(ui));
                });

                ui.add_space(6.0);
                ui.label(egui::RichText::new(&self.status).size(11.0).color(MUTED));
            });

        self.tick();
    }
}

impl App {
    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("glow").size(28.0).strong());
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("motherboard, memory and GPU lighting")
                        .size(11.0)
                        .color(MUTED),
                );
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Rescan").clicked() {
                    self.board = Board::open();
                    self.detect_openrgb();
                }
                if self.detecting {
                    ui.spinner();
                }
                status_chip(ui, "controller", self.board.is_some());
                status_chip(ui, "clear of SignalRGB", !self.signalrgb);
            });
        });
    }

    fn device_column(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("DEVICES").size(11.0).color(MUTED));
        ui.add_space(6.0);

        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.board_on, "");
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Motherboard headers").strong());
                    ui.label(
                        egui::RichText::new(&self.board_note)
                            .size(11.0)
                            .color(MUTED),
                    );
                });
            });
        });

        for i in 0..self.devices.len() {
            let label = self.devices[i].label();
            let kind = self.devices[i].kind.label();
            let leds = self.devices[i].leds;
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(flag) = self.enabled.get_mut(i) {
                        ui.checkbox(flag, "");
                    }
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(label).strong());
                        ui.label(
                            egui::RichText::new(format!("{kind} · {leds} LEDs"))
                                .size(11.0)
                                .color(MUTED),
                        );
                    });
                });
            });
        }

        if self.devices.is_empty() && !self.detecting {
            card(ui, |ui| {
                ui.label(egui::RichText::new("No RAM / GPU lighting").strong());
                ui.label(
                    egui::RichText::new(
                        "Memory and graphics-card LEDs live on the SMBus. OpenRGB reaches them \
                         only with the PawnIO driver installed and admin rights.",
                    )
                    .size(11.0)
                    .color(MUTED),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("install:").size(11.0).color(MUTED));
                    ui.hyperlink_to(
                        egui::RichText::new("pawnio.eu").size(11.0),
                        "https://pawnio.eu",
                    );
                });
            });
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(egui::RichText::new("COLOUR").size(11.0).color(MUTED));
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    let rgb = self.color;
                    let fill = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    let lum = rgb[0] as u16 + rgb[1] as u16 + rgb[2] as u16;
                    let text = if lum > 380 {
                        egui::Color32::BLACK
                    } else {
                        egui::Color32::WHITE
                    };
                    egui::Frame::NONE
                        .fill(fill)
                        .corner_radius(egui::CornerRadius::same(12))
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(168.0, 42.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "#{:02X}{:02X}{:02X}",
                                            rgb[0], rgb[1], rgb[2]
                                        ))
                                        .size(19.0)
                                        .strong()
                                        .color(text),
                                    );
                                    ui.label(
                                        egui::RichText::new("or fine-tune with R/G/B below")
                                            .size(10.0)
                                            .color(text.gamma_multiply(0.75)),
                                    );
                                },
                            );
                        });
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().slider_width = 80.0;
                    for (idx, name) in ["R", "G", "B"].iter().enumerate() {
                        ui.label(egui::RichText::new(*name).size(11.0).color(MUTED));
                        ui.add(egui::Slider::new(&mut self.color[idx], 0..=255));
                    }
                });

                ui.add_space(12.0);
                ui.label(egui::RichText::new("PRESETS").size(11.0).color(MUTED));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for (name, rgb) in PRESETS {
                        let selected = self.color == [rgb.0, rgb.1, rgb.2];
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(42.0, 42.0), egui::Sense::click());
                        let color = egui::Color32::from_rgb(rgb.0, rgb.1, rgb.2);
                        ui.painter().rect_filled(
                            rect.shrink(2.0),
                            egui::CornerRadius::same(10),
                            color,
                        );
                        if selected {
                            ui.painter().rect_stroke(
                                rect,
                                egui::CornerRadius::same(10),
                                egui::Stroke::new(2.0, egui::Color32::WHITE),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if resp.clicked() {
                            self.color = [rgb.0, rgb.1, rgb.2];
                        }
                        resp.on_hover_text(*name);
                    }
                });

                ui.add_space(12.0);
                ui.label(egui::RichText::new("EFFECT").size(11.0).color(MUTED));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    for e in [Effect::Solid, Effect::Rainbow, Effect::Breathing] {
                        if ui
                            .selectable_label(self.effect == e, egui::RichText::new(e.label()))
                            .clicked()
                        {
                            self.effect = e;
                        }
                    }
                    ui.add_space(8.0);
                    if ui
                        .selectable_label(false, egui::RichText::new("All off"))
                        .clicked()
                    {
                        self.color = [0, 0, 0];
                        self.effect = Effect::Solid;
                    }
                });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(230.0, 44.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.label(egui::RichText::new("BRIGHTNESS").size(11.0).color(MUTED));
                            ui.add(egui::Slider::new(&mut self.brightness, 0..=100).suffix("%"));
                        },
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(230.0, 44.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.label(
                                egui::RichText::new("LEDS PER HEADER")
                                    .size(11.0)
                                    .color(MUTED),
                            );
                            ui.add(
                                egui::Slider::new(&mut self.leds, 1..=protocol::MAX_COMBINED_LEDS)
                                    .suffix(""),
                            );
                        },
                    );
                });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new("Save").strong())
                                .fill(ACCENT)
                                .min_size(egui::vec2(110.0, 32.0)),
                        )
                        .clicked()
                    {
                        self.save();
                    }
                    if ui.button("Close").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.button("Turn LEDs off").clicked() {
                        self.color = [0, 0, 0];
                        self.effect = Effect::Solid;
                    }
                });
            });
    }
}

fn style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PAGE;
    visuals.window_fill = CARD;
    visuals.extreme_bg_color = egui::Color32::from_rgb(9, 10, 14);
    visuals.faint_bg_color = CARD;
    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(32, 35, 45);
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(46, 50, 64);
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.selection.bg_fill = ACCENT;
    visuals.hyperlink_color = ACCENT;
    ctx.set_visuals(visuals);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(10.0, 6.0);
    });
}

fn status_chip(ui: &mut egui::Ui, label: &str, ok: bool) {
    let color = if ok {
        egui::Color32::from_rgb(60, 200, 140)
    } else {
        egui::Color32::from_rgb(220, 100, 90)
    };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.5, color);
    ui.label(egui::RichText::new(label).size(11.0).color(MUTED));
    ui.add_space(6.0);
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE
        .fill(CARD)
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, add);
    ui.add_space(6.0);
}

fn scale(c: (u8, u8, u8), f: f32) -> (u8, u8, u8) {
    let f = f.clamp(0.0, 1.0);
    (
        (c.0 as f32 * f) as u8,
        (c.1 as f32 * f) as u8,
        (c.2 as f32 * f) as u8,
    )
}

// ---- settings --------------------------------------------------------------

fn settings_path() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(|b| {
        std::path::PathBuf::from(b)
            .join("glow")
            .join("settings.txt")
    })
}

fn read_settings() -> Option<((u8, u8, u8), u8, u16)> {
    let text = std::fs::read_to_string(settings_path()?).ok()?;
    Some(parse_settings(&text))
}

fn parse_settings(text: &str) -> ((u8, u8, u8), u8, u16) {
    let mut rgb = (255, 150, 60);
    let mut brightness = 70u8;
    let mut leds = protocol::MAX_LEDS_PER_HEADER;
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "color" => {
                let v = v.trim();
                if v.len() == 6 {
                    if let Ok(n) = u32::from_str_radix(v, 16) {
                        rgb = ((n >> 16) as u8, (n >> 8) as u8, n as u8);
                    }
                }
            }
            "brightness" => {
                if let Ok(n) = v.trim().parse() {
                    brightness = n;
                }
            }
            "leds" => {
                if let Ok(n) = v.trim().parse() {
                    leds = n;
                }
            }
            _ => {}
        }
    }
    (rgb, brightness, leds)
}

fn write_settings(rgb: (u8, u8, u8), brightness: u8, leds: u16) -> Result<String, String> {
    let path = settings_path().ok_or("APPDATA is not set")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let text = format!(
        "# written by glow\ncolor={:02x}{:02x}{:02x}\nbrightness={}\nleds={}\n",
        rgb.0, rgb.1, rgb.2, brightness, leds
    );
    std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

// ---- headless --------------------------------------------------------------

/// `glow-ui --apply`: set the saved colour without opening a window.
fn apply_headless() {
    let Some((rgb, brightness, leds)) = read_settings() else {
        return;
    };
    let f = brightness as u32;
    let scaled = (
        (rgb.0 as u32 * f / 100) as u8,
        (rgb.1 as u32 * f / 100) as u8,
        (rgb.2 as u32 * f / 100) as u8,
    );
    if let Some(board) = Board::open() {
        let _ = board.solid(scaled, leds);
    }
}

/// Window/taskbar icon, generated by `tools/make_icon.py`.
///
/// The asset is raw RGBA with an 8-byte header (width, height) so egui's
/// `IconData` can be filled without pulling in a PNG decoder.
fn window_icon() -> egui::IconData {
    let bytes = include_bytes!("../../assets/glow-128.rgba");
    let width = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
    let height = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    egui::IconData {
        rgba: bytes[8..].to_vec(),
        width,
        height,
    }
}

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--apply") {
        apply_headless();
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 780.0])
            .with_min_inner_size([840.0, 620.0])
            .with_title("glow")
            .with_icon(window_icon()),
        ..Default::default()
    };

    eframe::run_native("glow", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_settings_written_by_the_cli() {
        let (rgb, brightness, leds) =
            parse_settings("# written by glow\ncolor=ff8800\nbrightness=100\nleds=60\n");
        assert_eq!(rgb, (255, 136, 0));
        assert_eq!(brightness, 100);
        assert_eq!(leds, 60);
    }

    #[test]
    fn falls_back_to_defaults() {
        let (rgb, brightness, leds) = parse_settings("");
        assert_eq!(rgb, (255, 150, 60));
        assert_eq!(brightness, 70);
        assert_eq!(leds, protocol::MAX_LEDS_PER_HEADER);
    }
}
