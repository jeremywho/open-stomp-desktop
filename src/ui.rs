use crate::asio::{self, AsioStatus};
use crate::config::{self, AppConfig};
use crate::fw::{self, FirmwareInstance, MeterSnapshot, PedalModel};
use crate::slots_convert::{self, SLOT_KIND_IR, SLOT_KIND_NAM};
use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, FontId, Key, PointerButton, Pos2, Rect,
    Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct ModBtnSpec {
    id: &'static str,
    label: &'static str,
    key_hint: &'static str,
    led_port: i32,
    led_bit: i32,
    led_active_high: bool,
}

const MOD_BTNS: &[ModBtnSpec] = &[
    ModBtnSpec { id: "gate", label: "GATE", key_hint: "1", led_port: 2, led_bit: 26, led_active_high: false },
    ModBtnSpec { id: "od",   label: "OD/FX", key_hint: "2", led_port: 2, led_bit: 23, led_active_high: false },
    ModBtnSpec { id: "amp",  label: "AMP",  key_hint: "3", led_port: 1, led_bit: 21, led_active_high: false },
    ModBtnSpec { id: "cab",  label: "CAB",  key_hint: "4", led_port: 2, led_bit: 27, led_active_high: false },
    ModBtnSpec { id: "eq",   label: "EQ",   key_hint: "5", led_port: 3, led_bit: 17, led_active_high: false },
    ModBtnSpec { id: "mod",  label: "MOD",  key_hint: "6", led_port: 1, led_bit: 17, led_active_high: false },
    ModBtnSpec { id: "dly",  label: "DEL",  key_hint: "7", led_port: 1, led_bit: 11, led_active_high: false },
    ModBtnSpec { id: "rev",  label: "REV",  key_hint: "8", led_port: 2, led_bit: 14, led_active_high: true  },
];

const UTIL_BTNS: &[(&str, &str, &str)] = &[
    ("geq",  "G-EQ", "Q"),
    ("sys",  "SYS",  "W"),
    ("save", "SAVE", "E"),
    ("home", "HOME", "R"),
];

// Palette from DESIGN.md
const BG_WORKBENCH: Color32 = Color32::from_rgb(17, 19, 23);
const BG_BAR: Color32 = Color32::from_rgb(23, 26, 31);
const BG_CHASSIS: Color32 = Color32::from_rgb(30, 33, 39);
const BG_CHASSIS_INNER: Color32 = Color32::from_rgb(24, 27, 32);
const BG_BEZEL: Color32 = Color32::from_rgb(10, 12, 15);
const BG_BTN: Color32 = Color32::from_rgb(42, 46, 54);
const BG_BTN_HOVER: Color32 = Color32::from_rgb(52, 57, 67);
const BG_BTN_DOWN: Color32 = Color32::from_rgb(22, 25, 30);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(50, 56, 67);
const BORDER_STRONG: Color32 = Color32::from_rgb(76, 84, 98);
const TEXT_PRI: Color32 = Color32::from_rgb(236, 239, 244);
const TEXT_MUTED: Color32 = Color32::from_rgb(154, 163, 178);
const ACCENT_AMBER: Color32 = Color32::from_rgb(217, 155, 38);
const STATUS_OK: Color32 = Color32::from_rgb(54, 186, 118);
const STATUS_WARN: Color32 = Color32::from_rgb(224, 159, 62);
const STATUS_ERR: Color32 = Color32::from_rgb(224, 82, 82);

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotTab {
    Nam,
    Ir,
    Flash,
}

struct EditDrag {
    start_pos: Pos2,
    center: Pos2,
    last_angle: Option<f32>,
    acc_deg: f32,
    turned: bool,
    down_at: Instant,
    holding_pin: bool,
}

struct TimedRelease {
    pin: &'static str,
    release_at: Instant,
}

pub struct OpenStompApp {
    dll_path: PathBuf,
    demo_flash_path: Option<PathBuf>,
    cfg: AppConfig,

    fw: Option<FirmwareInstance>,
    fw_error: Option<String>,

    drivers: Vec<String>,
    asio_status: AsioStatus,
    asio_error: Option<String>,
    dry_bypass: bool,
    mute: bool,

    // LCD texture & LED state
    fb_rgba: Vec<u8>,
    lcd_tex: Option<TextureHandle>,
    last_fb_gen: u32,
    last_fb_change: Instant,
    last_audio_active: Instant,
    last_frame_at: Instant,
    mod_lit: [f32; 8],
    fs_color: [Color32; 2],
    fs_glow: [f32; 2],

    // Interactive pedal state
    edit_angle_deg: f32,
    edit_drag: Option<EditDrag>,
    pin_sources: HashMap<String, HashSet<String>>,
    timed_releases: Vec<TimedRelease>,
    exp_dragging: bool,
    exp_drag_moved: bool,
    exp_last_y: f32,

    // Meters (smoothed ballistic peaks)
    meters: MeterSnapshot,
    in_bar: f32,
    ol_bar: f32,
    or_bar: f32,
    in_clip_until: Option<Instant>,
    out_clip_until: Option<Instant>,

    // Flash auto-save tracking
    last_flash_beat: u32,
    flash_dirty_since: Option<Instant>,

    // Overlays / drawers
    show_slots_win: bool,
    slot_tab: SlotTab,
    selected_nam_slot: usize,
    selected_ir_slot: usize,
    nam_slots_cache: Vec<Option<String>>,
    ir_slots_cache: Vec<Option<String>>,
    slot_status_msg: Option<(String, bool)>,
    confirm_reset_flash: bool,
    show_keys_win: bool,
    gpu_info: String,
}

impl OpenStompApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_windows_fonts(&cc.egui_ctx);
        apply_visuals(&cc.egui_ctx);

        let gpu_info = cc
            .wgpu_render_state
            .as_ref()
            .map(|st| {
                let info = st.adapter.get_info();
                format!("{:?} - {}", info.backend, info.name)
            })
            .unwrap_or_else(|| "Unknown GPU".to_string());
        let _ = std::fs::write(config::data_dir().join("renderer.txt"), &gpu_info);

        let dll_path = fw::find_asset("openstomp_fw.dll")
            .or_else(|| fw::find_asset("build/fw_dll/openstomp_fw.dll"))
            .unwrap_or_else(|| PathBuf::from("build/fw_dll/openstomp_fw.dll"));
        let demo_flash_path = fw::find_asset("assets/demo-flash.bin");

        let mut cfg = AppConfig::load();
        let drivers = asio::list_drivers();
        if !drivers.is_empty() && !drivers.iter().any(|d| d == &cfg.driver_name) {
            if let Some(v) = drivers.iter().find(|d| d.to_lowercase().contains("volt")) {
                cfg.driver_name = v.clone();
            } else {
                cfg.driver_name = drivers[0].clone();
            }
        }

        let mut app = Self {
            dll_path,
            demo_flash_path,
            cfg,
            fw: None,
            fw_error: None,
            drivers,
            asio_status: AsioStatus::default(),
            asio_error: None,
            dry_bypass: false,
            mute: false,
            fb_rgba: vec![0u8; 320 * 240 * 4],
            lcd_tex: None,
            last_fb_gen: 0,
            last_fb_change: Instant::now(),
            last_audio_active: Instant::now() - Duration::from_secs(5),
            last_frame_at: Instant::now(),
            mod_lit: [0.0; 8],
            fs_color: [Color32::TRANSPARENT; 2],
            fs_glow: [0.0; 2],
            edit_angle_deg: 0.0,
            edit_drag: None,
            pin_sources: HashMap::new(),
            timed_releases: Vec::new(),
            exp_dragging: false,
            exp_drag_moved: false,
            exp_last_y: 0.0,
            meters: MeterSnapshot::default(),
            in_bar: 0.0,
            ol_bar: 0.0,
            or_bar: 0.0,
            in_clip_until: None,
            out_clip_until: None,
            last_flash_beat: 0,
            flash_dirty_since: None,
            show_slots_win: false,
            slot_tab: SlotTab::Nam,
            selected_nam_slot: 0,
            selected_ir_slot: 0,
            nam_slots_cache: vec![None; 100],
            ir_slots_cache: vec![None; 100],
            slot_status_msg: None,
            confirm_reset_flash: false,
            show_keys_win: false,
            gpu_info,
        };

        app.boot_firmware(app.cfg.model, None);
        app.open_asio_from_cfg();
        app
    }

    fn load_initial_flash(&self) -> Vec<u8> {
        let p = config::flash_path();
        if let Ok(bytes) = std::fs::read(&p) {
            if bytes.len() == fw::FLASH_SIZE {
                return bytes;
            }
        }
        if let Some(demo) = &self.demo_flash_path {
            if let Ok(bytes) = fw::load_demo_flash_gz(demo) {
                let _ = std::fs::write(&p, &bytes);
                return bytes;
            }
        }
        vec![0xFFu8; fw::FLASH_SIZE]
    }

    fn save_flash_now(&mut self) {
        if let Some(inst) = &self.fw {
            let data = inst.snapshot_flash();
            if data.len() == fw::FLASH_SIZE {
                let p = config::flash_path();
                let tmp = p.with_extension("bin.tmp");
                if std::fs::write(&tmp, &data).is_ok() {
                    let _ = std::fs::rename(&tmp, &p);
                }
            }
            self.last_flash_beat = inst.flash_beat();
            self.flash_dirty_since = None;
        }
    }

    fn boot_firmware(&mut self, model: PedalModel, override_flash: Option<Vec<u8>>) {
        // Pause ASIO callback cleanly while swapping DLL instance (keeps Volt stream open!).
        asio::pause_cb(true);
        let flash_bytes = if let Some(b) = override_flash {
            drop(self.fw.take());
            b
        } else if let Some(old) = self.fw.take() {
            let snap = old.snapshot_flash();
            drop(old);
            if snap.len() == fw::FLASH_SIZE {
                snap
            } else {
                self.load_initial_flash()
            }
        } else {
            self.load_initial_flash()
        };

        self.pin_sources.clear();
        self.timed_releases.clear();
        self.edit_drag = None;
        self.last_fb_gen = 0;
        self.last_fb_change = Instant::now();
        self.mod_lit = [0.0; 8];
        self.fs_color = [Color32::TRANSPARENT; 2];
        self.fs_glow = [0.0; 2];

        match FirmwareInstance::start(
            &self.dll_path,
            model,
            &flash_bytes,
            self.cfg.master_knob,
            self.cfg.exp_pedal,
            self.cfg.uncapped_dsp,
        ) {
            Ok(inst) => {
                self.last_flash_beat = inst.flash_beat();
                self.cfg.model = model;
                self.cfg.save();
                self.fw = Some(inst);
                self.fw_error = None;
                self.refresh_slot_lists();
            }
            Err(e) => {
                self.fw_error = Some(e);
            }
        }
        asio::pause_cb(false);
    }

    fn open_asio_from_cfg(&mut self) {
        if self.cfg.driver_name.is_empty() {
            self.asio_error = Some("No ASIO driver found on this PC.".to_string());
            return;
        }
        asio::set_input_gain_db(self.cfg.input_gain_db);
        asio::set_mute(self.mute);
        asio::set_dry_bypass(self.dry_bypass);
        match asio::open(
            &self.cfg.driver_name,
            std::ptr::null_mut(),
            self.cfg.in_ch,
            self.cfg.out_l_ch,
            self.cfg.out_r_ch,
            48000.0,
            self.cfg.req_block,
            fw::fw_audio_trampoline,
            std::ptr::null_mut(),
        ) {
            Ok(st) => {
                self.cfg.in_ch = st.in_ch;
                self.cfg.out_l_ch = st.out_l_ch;
                self.cfg.out_r_ch = st.out_r_ch;
                self.cfg.save();
                self.asio_status = st;
                self.asio_error = None;
            }
            Err(e) => {
                self.asio_status = AsioStatus::default();
                self.asio_error = Some(e);
            }
        }
    }

    fn refresh_slot_lists(&mut self) {
        if let Some(inst) = &self.fw {
            self.nam_slots_cache = inst.list_slots(SLOT_KIND_NAM);
            self.ir_slots_cache = inst.list_slots(SLOT_KIND_IR);
            if self.nam_slots_cache.get(self.selected_nam_slot).and_then(|s| s.as_ref()).is_some() {
                if let Some(empty) = self.nam_slots_cache.iter().position(|s| s.is_none()) {
                    self.selected_nam_slot = empty;
                }
            }
            if self.ir_slots_cache.get(self.selected_ir_slot).and_then(|s| s.as_ref()).is_some() {
                if let Some(empty) = self.ir_slots_cache.iter().position(|s| s.is_none()) {
                    self.selected_ir_slot = empty;
                }
            }
        }
    }

    fn import_file_into_slot(&mut self, path: &Path, explicit_slot: Option<usize>) {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Imported")
            .to_string();
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                self.slot_status_msg = Some((format!("Could not read file: {e}"), true));
                return;
            }
        };

        let (kind, conv_res, target_slot) = match ext.as_str() {
            "nam" => {
                let slot = explicit_slot.unwrap_or(self.selected_nam_slot);
                (SLOT_KIND_NAM, slots_convert::convert_nam_bytes(&data, &stem), slot)
            }
            "wav" => {
                let slot = explicit_slot.unwrap_or(self.selected_ir_slot);
                (SLOT_KIND_IR, slots_convert::convert_wav_ir_bytes(&data, &stem), slot)
            }
            _ => {
                self.slot_status_msg = Some((
                    "Unsupported file type. Drop or select a .nam (A2-Lite) or .wav (Cab IR) file.".to_string(),
                    true,
                ));
                return;
            }
        };

        match conv_res {
            Ok(conv) => {
                if let Some(inst) = &self.fw {
                    match inst.import_slot(kind, target_slot, &conv.image, true) {
                        Ok(()) => {
                            self.slot_status_msg = Some((
                                format!("Loaded '{}' into slot {} ({})", conv.name, target_slot + 1, conv.summary),
                                false,
                            ));
                            self.refresh_slot_lists();
                            self.save_flash_now();
                        }
                        Err(e) => {
                            self.slot_status_msg = Some((format!("Firmware rejected slot write: {e}"), true));
                        }
                    }
                }
            }
            Err(e) => {
                self.slot_status_msg = Some((e, true));
            }
        }
    }

    fn pin_is_down(&self, id: &str) -> bool {
        self.pin_sources.get(id).map(|s| !s.is_empty()).unwrap_or(false)
            || self.timed_releases.iter().any(|t| t.pin == id)
    }

    fn sync_pin(&self, id: &str) {
        if let Some(inst) = &self.fw {
            inst.set_pin(id, self.pin_is_down(id));
        }
    }

    fn set_pin_source(&mut self, id: &str, source: &str, down: bool) {
        let was_down = self.pin_is_down(id);
        let entry = self.pin_sources.entry(id.to_string()).or_default();
        if down {
            entry.insert(source.to_string());
        } else {
            entry.remove(source);
        }
        let now_down = self.pin_is_down(id);
        if was_down != now_down {
            self.sync_pin(id);
        }
    }

    fn tap_pin(&mut self, id: &'static str, ms: u64) {
        self.timed_releases.retain(|t| t.pin != id);
        self.timed_releases.push(TimedRelease {
            pin: id,
            release_at: Instant::now() + Duration::from_millis(ms),
        });
        self.sync_pin(id);
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let events: Vec<egui::Event> = ctx.input(|i| i.events.clone());
        let is_full = self.cfg.model == PedalModel::DualStomp;

        for ev in events {
            let egui::Event::Key {
                key,
                pressed,
                repeat,
                modifiers,
                ..
            } = ev
            else {
                continue;
            };
            if modifiers.ctrl || modifiers.alt || modifiers.mac_cmd {
                continue;
            }

            // Chord keys (press two pins simultaneously)
            let pair_pins: Option<(&str, &str)> = match key {
                Key::C => Some(("fsl", "fsr")),
                Key::L => Some(("eq", "mod")),
                Key::D => Some(("dly", "rev")),
                _ => None,
            };
            if let Some((a, b)) = pair_pins {
                if !repeat {
                    let src = format!("key_pair_{a}_{b}");
                    self.set_pin_source(a, &src, pressed);
                    self.set_pin_source(b, &src, pressed);
                }
                continue;
            }

            // Single button/footswitch keys
            let single_pin: Option<&str> = match key {
                Key::Enter => Some("edit"),
                Key::Q => Some("geq"),
                Key::W => Some("sys"),
                Key::E => Some("save"),
                Key::R | Key::Escape => Some("home"),
                Key::Z => Some("fsl"),
                Key::X => Some("fsr"),
                Key::T if is_full => Some("toe"),
                Key::Num1 => Some("gate"),
                Key::Num2 => Some("od"),
                Key::Num3 => Some("amp"),
                Key::Num4 => Some("cab"),
                Key::Num5 => Some("eq"),
                Key::Num6 => Some("mod"),
                Key::Num7 => Some("dly"),
                Key::Num8 => Some("rev"),
                _ => None,
            };
            if let Some(id) = single_pin {
                if !repeat {
                    self.set_pin_source(id, "key", pressed);
                }
                continue;
            }

            if !pressed {
                continue;
            }
            match key {
                Key::ArrowRight => {
                    if let Some(inst) = &self.fw {
                        inst.turn_edit(1);
                    }
                    self.edit_angle_deg += 15.0;
                }
                Key::ArrowLeft => {
                    if let Some(inst) = &self.fw {
                        inst.turn_edit(-1);
                    }
                    self.edit_angle_deg -= 15.0;
                }
                Key::Equals | Key::Plus => {
                    self.cfg.master_knob = (self.cfg.master_knob + 0.05).clamp(0.0, 1.0);
                    if let Some(inst) = &self.fw {
                        inst.set_master(self.cfg.master_knob);
                    }
                }
                Key::Minus => {
                    self.cfg.master_knob = (self.cfg.master_knob - 0.05).clamp(0.0, 1.0);
                    if let Some(inst) = &self.fw {
                        inst.set_master(self.cfg.master_knob);
                    }
                }
                Key::ArrowDown if is_full => {
                    self.cfg.exp_pedal = (self.cfg.exp_pedal + 0.08).clamp(0.0, 1.0);
                    if let Some(inst) = &self.fw {
                        inst.set_expression(self.cfg.exp_pedal);
                    }
                }
                Key::ArrowUp if is_full => {
                    self.cfg.exp_pedal = (self.cfg.exp_pedal - 0.08).clamp(0.0, 1.0);
                    if let Some(inst) = &self.fw {
                        inst.set_expression(self.cfg.exp_pedal);
                    }
                }
                _ => {}
            }
        }
    }

    fn poll_firmware_state(&mut self, ctx: &egui::Context, minimized: bool) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame_at).as_secs_f32().clamp(0.001, 0.5);
        self.last_frame_at = now;

        // Expire timed tap releases
        let mut released: Vec<&'static str> = Vec::new();
        self.timed_releases.retain(|t| {
            if now >= t.release_at {
                released.push(t.pin);
                false
            } else {
                true
            }
        });
        for id in released {
            self.sync_pin(id);
        }

        // Handle edit knob hold timer (hold still >= 350ms engages edit switch)
        if let Some(drag) = &mut self.edit_drag {
            if !drag.turned && !drag.holding_pin && now.duration_since(drag.down_at) >= Duration::from_millis(350) {
                drag.holding_pin = true;
                self.set_pin_source("edit", "edit_hold", true);
            }
        }

        // Zero-allocation check for ASIO driver reset requests (e.g. user changed Volt buffer size)
        if self.asio_status.streaming {
            let resets = asio::poll_reset_requests();
            if resets != self.asio_status.reset_requests {
                self.asio_status.reset_requests = resets;
                self.open_asio_from_cfg();
            }
        }

        let mut should_save_flash = false;
        if let Some(inst) = &self.fw {
            // Auto-persist flash.bin 1 second after any preset save / setting change (even while minimized)
            let beat = inst.flash_beat();
            if beat != self.last_flash_beat {
                self.last_flash_beat = beat;
                self.flash_dirty_since = Some(now);
            }
            if let Some(since) = self.flash_dirty_since {
                if now.duration_since(since) >= Duration::from_secs(1) {
                    should_save_flash = true;
                }
            }

            if !minimized {
                // Upload LCD texture ONLY when the firmware actually modified framebuffer pixels
                let gen = inst.fb_gen();
                if gen != self.last_fb_gen || self.lcd_tex.is_none() {
                    self.last_fb_gen = gen;
                    self.last_fb_change = now;
                    inst.copy_fb_rgba(&mut self.fb_rgba);
                    let img = ColorImage::from_rgba_unmultiplied([320, 240], &self.fb_rgba);
                    if let Some(tex) = &mut self.lcd_tex {
                        tex.set(img, TextureOptions::NEAREST);
                    } else {
                        self.lcd_tex = Some(ctx.load_texture("openstomp_lcd", img, TextureOptions::NEAREST));
                    }
                }

                // Update hardware LEDs from firmware PWM counters (after >= 24 ticks = 3 PWM cycles)
                if self.cfg.model != PedalModel::TinyStomp && inst.lit_ticks() >= 24 {
                    for (i, m) in MOD_BTNS.iter().enumerate() {
                        let duty = inst.lit(m.led_port, m.led_bit);
                        self.mod_lit[i] = if m.led_active_high { duty } else { 1.0 - duty };
                    }
                    let fs_pins = [((2, 7), (2, 4)), ((2, 9), (2, 11))];
                    for (i, (blue, yellow)) in fs_pins.iter().enumerate() {
                        let b = inst.lit(blue.0, blue.1);
                        let y = inst.lit(yellow.0, yellow.1);
                        let a = b.max(y);
                        self.fs_glow[i] = a;
                        if a <= 0.02 {
                            self.fs_color[i] = Color32::TRANSPARENT;
                        } else {
                            let r = (255.0 * y + 70.0 * b).min(255.0) as u8;
                            let g = (196.0 * y + 150.0 * b).min(255.0) as u8;
                            let bl = (30.0 * y + 255.0 * b).min(255.0) as u8;
                            self.fs_color[i] = Color32::from_rgb(r, g, bl);
                        }
                    }
                    inst.lit_reset();
                }

                // Update live meters with frame-rate-independent smooth decay
                let m = inst.meters();
                self.meters = m;
                if m.in_peak > 0.0018 || m.out_l_peak > 0.0018 || m.out_r_peak > 0.0018 {
                    self.last_audio_active = now;
                }
                let decay = (-dt / 0.14).exp();
                self.in_bar = m.in_peak.max(self.in_bar * decay);
                self.ol_bar = m.out_l_peak.max(self.ol_bar * decay);
                self.or_bar = m.out_r_peak.max(self.or_bar * decay);
                if self.in_bar < 0.0005 { self.in_bar = 0.0; }
                if self.ol_bar < 0.0005 { self.ol_bar = 0.0; }
                if self.or_bar < 0.0005 { self.or_bar = 0.0; }
                if m.in_peak >= 0.98 {
                    self.in_clip_until = Some(now + Duration::from_secs(2));
                }
                if m.out_l_peak >= 0.98 || m.out_r_peak >= 0.98 {
                    self.out_clip_until = Some(now + Duration::from_secs(2));
                }
            }
        }
        if should_save_flash {
            self.save_flash_now();
        }
    }

    fn next_repaint_interval(&self, ctx: &egui::Context, minimized: bool) -> Duration {
        if minimized {
            return Duration::from_millis(500);
        }
        let now = Instant::now();
        let any_pin_held = self.pin_sources.values().any(|s| !s.is_empty());
        let interacting = self.edit_drag.is_some()
            || self.exp_dragging
            || any_pin_held
            || !self.timed_releases.is_empty();
        if interacting {
            return Duration::from_millis(33); // 30 Hz during active control interaction
        }

        let lcd_recent = now.duration_since(self.last_fb_change) < Duration::from_millis(350);
        let audio_active = now.duration_since(self.last_audio_active) < Duration::from_millis(1200)
            || self.in_bar > 0.001
            || self.ol_bar > 0.001
            || self.or_bar > 0.001;
        if lcd_recent || audio_active {
            return Duration::from_millis(50); // 20 Hz matches firmware's own UI refresh rate
        }

        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(true);
        if focused {
            Duration::from_millis(250) // 4 Hz idle while visible & silent
        } else {
            Duration::from_millis(500) // 2 Hz idle while unfocused & silent
        }
    }

    fn draw_top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top_studio_bar")
            .exact_height(46.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_BAR)
                    .inner_margin(egui::Margin::symmetric(14, 7))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    // Pedal Model Selector
                    let models = [PedalModel::DualStomp, PedalModel::DualStompLite, PedalModel::TinyStomp];
                    for m in models {
                        let active = self.cfg.model == m;
                        let btn = egui::Button::new(
                            egui::RichText::new(m.label())
                                .size(13.5)
                                .color(if active { Color32::from_rgb(16, 18, 22) } else { TEXT_PRI }),
                        )
                        .fill(if active { ACCENT_AMBER } else { BG_BTN })
                        .stroke(Stroke::new(1.0_f32, if active { ACCENT_AMBER } else { BORDER_SUBTLE }))
                        .corner_radius(CornerRadius::same(6));
                        if ui.add_sized([0.0, 28.0], btn).clicked() && !active {
                            self.boot_firmware(m, None);
                        }
                    }

                    ui.separator();

                    // Audio status dot + Driver picker
                    let dot_col = if self.asio_status.streaming {
                        STATUS_OK
                    } else if self.asio_error.is_some() {
                        STATUS_ERR
                    } else {
                        STATUS_WARN
                    };
                    let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 4.5, dot_col);

                    let mut reopen = false;
                    let selected_drv = self.cfg.driver_name.clone();
                    egui::ComboBox::from_id_salt("asio_drv_combo")
                        .selected_text(egui::RichText::new(&selected_drv).size(13.0))
                        .width(175.0)
                        .show_ui(ui, |ui| {
                            for d in &self.drivers {
                                if ui.selectable_value(&mut self.cfg.driver_name, d.clone(), d).changed() {
                                    reopen = true;
                                }
                            }
                        });

                    // Input Channel Picker (defaults to Volt Input 2)
                    let in_label = self
                        .asio_status
                        .in_names
                        .get(self.cfg.in_ch)
                        .map(|n| format!("In {}: {n}", self.cfg.in_ch + 1))
                        .unwrap_or_else(|| format!("In {}", self.cfg.in_ch + 1));
                    egui::ComboBox::from_id_salt("asio_in_combo")
                        .selected_text(egui::RichText::new(in_label).size(13.0))
                        .width(155.0)
                        .show_ui(ui, |ui| {
                            let count = self.asio_status.in_names.len().max(2);
                            for i in 0..count {
                                let label = self
                                    .asio_status
                                    .in_names
                                    .get(i)
                                    .map(|n| format!("In {}: {n}", i + 1))
                                    .unwrap_or_else(|| format!("In {}", i + 1));
                                if ui.selectable_value(&mut self.cfg.in_ch, i, label).changed() {
                                    reopen = true;
                                }
                            }
                        });

                    // Stereo Output Pair Picker
                    let out_label = match (
                        self.asio_status.out_names.get(self.cfg.out_l_ch),
                        self.asio_status.out_names.get(self.cfg.out_r_ch),
                    ) {
                        (Some(l), Some(r)) => format!("Out: {l} / {r}"),
                        _ => format!("Out {}/{}", self.cfg.out_l_ch + 1, self.cfg.out_r_ch + 1),
                    };
                    egui::ComboBox::from_id_salt("asio_out_combo")
                        .selected_text(egui::RichText::new(out_label).size(13.0))
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            let count = self.asio_status.out_names.len().max(2);
                            let mut p = 0;
                            while p + 1 < count {
                                let l = self
                                    .asio_status
                                    .out_names
                                    .get(p)
                                    .cloned()
                                    .unwrap_or_else(|| format!("Out {}", p + 1));
                                let r = self
                                    .asio_status
                                    .out_names
                                    .get(p + 1)
                                    .cloned()
                                    .unwrap_or_else(|| format!("Out {}", p + 2));
                                let sel = self.cfg.out_l_ch == p && self.cfg.out_r_ch == p + 1;
                                if ui.selectable_label(sel, format!("{l} / {r}")).clicked() {
                                    self.cfg.out_l_ch = p;
                                    self.cfg.out_r_ch = p + 1;
                                    reopen = true;
                                }
                                p += 2;
                            }
                        });

                    if ui
                        .add_sized([0.0, 28.0], egui::Button::new(egui::RichText::new("ASIO Panel").size(13.0)))
                        .on_hover_text("Open the Volt ASIO control panel to change buffer size")
                        .clicked()
                    {
                        asio::control_panel();
                    }

                    if reopen {
                        self.open_asio_from_cfg();
                    }

                    // Right-aligned utilities
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        if ui
                            .add_sized(
                                [0.0, 28.0],
                                egui::Button::new(egui::RichText::new("NAM / IR").size(13.0))
                                    .fill(if self.show_slots_win { ACCENT_AMBER } else { BG_BTN }),
                            )
                            .clicked()
                        {
                            self.show_slots_win = !self.show_slots_win;
                            if self.show_slots_win {
                                self.refresh_slot_lists();
                            }
                        }

                        let mute_btn = egui::Button::new(
                            egui::RichText::new("Mute")
                                .size(13.0)
                                .color(if self.mute { Color32::WHITE } else { TEXT_PRI }),
                        )
                        .fill(if self.mute { STATUS_ERR } else { BG_BTN });
                        if ui.add_sized([0.0, 28.0], mute_btn).clicked() {
                            self.mute = !self.mute;
                            asio::set_mute(self.mute);
                        }

                        let dry_btn = egui::Button::new(
                            egui::RichText::new("Dry")
                                .size(13.0)
                                .color(if self.dry_bypass { Color32::from_rgb(16, 18, 22) } else { TEXT_PRI }),
                        )
                        .fill(if self.dry_bypass { STATUS_WARN } else { BG_BTN });
                        if ui
                            .add_sized([0.0, 28.0], dry_btn)
                            .on_hover_text("Bypass pedal DSP and listen to raw dry guitar input")
                            .clicked()
                        {
                            self.dry_bypass = !self.dry_bypass;
                            asio::set_dry_bypass(self.dry_bypass);
                        }
                    });
                });
            });
    }

    fn draw_bottom_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("bottom_telemetry_bar")
            .exact_height(36.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_BAR)
                    .inner_margin(egui::Margin::symmetric(14, 6))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;

                    let now = Instant::now();
                    let in_clip = self.in_clip_until.map(|t| now < t).unwrap_or(false);
                    let out_clip = self.out_clip_until.map(|t| now < t).unwrap_or(false);

                    // Input meter
                    ui.label(egui::RichText::new(format!("IN {}", self.cfg.in_ch + 1)).size(12.5).color(TEXT_MUTED));
                    draw_meter_bar(ui, self.in_bar, in_clip, 88.0);

                    // Input trim slider
                    ui.label(egui::RichText::new("Trim").size(12.5).color(TEXT_MUTED));
                    let trim_resp = ui.add(
                        egui::Slider::new(&mut self.cfg.input_gain_db, -18.0..=18.0)
                            .fixed_decimals(1)
                            .suffix(" dB")
                            .show_value(true),
                    );
                    if trim_resp.double_clicked() {
                        self.cfg.input_gain_db = 0.0;
                        asio::set_input_gain_db(0.0);
                        self.cfg.save();
                    } else if trim_resp.changed() {
                        asio::set_input_gain_db(self.cfg.input_gain_db);
                    }
                    if trim_resp.drag_stopped() {
                        self.cfg.save();
                    }

                    ui.separator();

                    // Stereo output meters
                    ui.label(egui::RichText::new("OUT L/R").size(12.5).color(TEXT_MUTED));
                    draw_stereo_meter(ui, self.ol_bar, self.or_bar, out_clip, 96.0);

                    ui.separator();

                    // Audio status text
                    if let Some(err) = &self.asio_error {
                        ui.label(egui::RichText::new(err).size(12.5).color(STATUS_ERR));
                        if ui.small_button("Retry ASIO").clicked() {
                            self.open_asio_from_cfg();
                        }
                    } else if self.asio_status.streaming {
                        ui.label(
                            egui::RichText::new(format!(
                                "{:.0} kHz   {} smp   {:.1} ms RT",
                                self.asio_status.sample_rate / 1000.0,
                                self.asio_status.active_block,
                                self.asio_status.roundtrip_ms()
                            ))
                            .size(12.5)
                            .color(TEXT_MUTED),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized([0.0, 24.0], egui::Button::new(egui::RichText::new("Keys").size(12.5)))
                            .clicked()
                        {
                            self.show_keys_win = !self.show_keys_win;
                        }

                        // DSP Load Mode toggle
                        let dsp_label = if self.cfg.uncapped_dsp {
                            format!("CPU {:.1}% (Uncapped)", self.meters.real_cpu_pct)
                        } else {
                            format!(
                                "Pedal {:.0}% (CPU {:.1}%)",
                                self.meters.est_pedal_pct, self.meters.real_cpu_pct
                            )
                        };
                        let dsp_tip = if self.cfg.uncapped_dsp {
                            format!(
                                "Uncapped desktop CPU mode: pedal overload guard sees real PC CPU load. Click to simulate real 600 MHz pedal limits.\nRenderer: {}",
                                self.gpu_info
                            )
                        } else {
                            format!(
                                "Simulating real 600 MHz pedal DSP headroom & overload guard. Click to switch to Uncapped Desktop CPU.\nRenderer: {}",
                                self.gpu_info
                            )
                        };
                        if ui
                            .add_sized([0.0, 24.0], egui::Button::new(egui::RichText::new(dsp_label).size(12.5)))
                            .on_hover_text(dsp_tip)
                            .clicked()
                        {
                            self.cfg.uncapped_dsp = !self.cfg.uncapped_dsp;
                            self.cfg.save();
                            if let Some(inst) = &self.fw {
                                inst.set_dsp_mode(self.cfg.uncapped_dsp);
                            }
                        }
                    });
                });
            });
    }

    fn draw_pedal_stage(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG_WORKBENCH).inner_margin(egui::Margin::same(16)))
            .show(ctx, |ui| {
                if let Some(err) = &self.fw_error {
                    ui.centered_and_justified(|ui| {
                        ui.label(egui::RichText::new(format!("Firmware load error: {err}")).color(STATUS_ERR).size(16.0));
                    });
                    return;
                }

                // Inline status toast for NAM/IR drag-and-drop or slot actions
                if let Some((msg, is_err)) = self.slot_status_msg.clone() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(msg)
                                .size(13.0)
                                .color(if is_err { STATUS_ERR } else { STATUS_OK }),
                        );
                        if ui.small_button("Dismiss").clicked() {
                            self.slot_status_msg = None;
                        }
                    });
                    ui.add_space(6.0);
                }

                let avail = ui.available_size();
                let (design_w, design_h) = match self.cfg.model {
                    PedalModel::DualStomp => (960.0f32, 512.0f32),
                    PedalModel::DualStompLite => (680.0f32, 512.0f32),
                    PedalModel::TinyStomp => (540.0f32, 460.0f32),
                };

                let scale = (avail.x / design_w).min(avail.y / design_h).clamp(0.65, 1.35);
                let stage_w = design_w * scale;
                let stage_h = design_h * scale;

                let pad_x = ((avail.x - stage_w) * 0.5).max(0.0);
                let pad_y = ((avail.y - stage_h) * 0.5).max(0.0);
                let origin = ui.min_rect().min + Vec2::new(pad_x, pad_y);
                let stage_rect = Rect::from_min_size(origin, Vec2::new(stage_w, stage_h));
                ui.allocate_rect(stage_rect, Sense::hover());

                match self.cfg.model {
                    PedalModel::DualStomp => self.draw_dual_chassis(ui, origin, scale, true),
                    PedalModel::DualStompLite => self.draw_dual_chassis(ui, origin, scale, false),
                    PedalModel::TinyStomp => self.draw_tiny_chassis(ui, origin, scale),
                }
            });
    }

    fn draw_dual_chassis(&mut self, ui: &mut egui::Ui, origin: Pos2, s: f32, with_exp: bool) {
        let p = ui.painter();
        let body_rect = Rect::from_min_size(origin, Vec2::new(680.0 * s, 512.0 * s));

        // Main anodized pedal body
        p.rect(
            body_rect,
            CornerRadius::same((14.0 * s) as u8),
            BG_CHASSIS,
            Stroke::new(1.5_f32, BORDER_STRONG),
            StrokeKind::Inside,
        );
        // Inner machined deck inset
        let deck_rect = body_rect.shrink(10.0 * s);
        p.rect(
            deck_rect,
            CornerRadius::same((8.0 * s) as u8),
            BG_CHASSIS_INNER,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            StrokeKind::Inside,
        );

        // Brand silkscreen
        p.text(
            origin + Vec2::new(24.0 * s, 18.0 * s),
            Align2::LEFT_TOP,
            if with_exp { "OPEN STOMP   DUAL STOMP" } else { "OPEN STOMP   DUAL STOMP LITE" },
            FontId::proportional(11.5 * s),
            TEXT_MUTED,
        );

        // Recessed 320x240 LCD Screen (exact 320x240 aspect, crisp clearance above module strip)
        let lcd_w = 320.0 * s;
        let lcd_h = 240.0 * s;
        let lcd_pos = origin + Vec2::new(28.0 * s, 40.0 * s);
        let lcd_rect = Rect::from_min_size(lcd_pos, Vec2::new(lcd_w, lcd_h));
        let bezel_rect = lcd_rect.expand(5.0 * s);
        p.rect(
            bezel_rect,
            CornerRadius::same((8.0 * s) as u8),
            BG_BEZEL,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            StrokeKind::Inside,
        );
        if let Some(tex) = &self.lcd_tex {
            p.image(
                tex.id(),
                lcd_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        // Right control bay (x = 374..656): Edit Knob, Master Knob, and 4 Utility Buttons
        let edit_center = origin + Vec2::new(446.0 * s, 108.0 * s);
        self.draw_edit_knob(ui, edit_center, 36.0 * s, s);

        let master_center = origin + Vec2::new(584.0 * s, 108.0 * s);
        self.draw_master_knob(ui, master_center, 32.0 * s, s);

        // 4 Utility buttons (G-EQ, SYS, SAVE, HOME) aligned cleanly across x = 374..656
        let util_y = 204.0 * s;
        let util_w = 64.0 * s;
        let util_h = 36.0 * s;
        for (i, &(id, label, key_hint)) in UTIL_BTNS.iter().enumerate() {
            let x = origin.x + (374.0 + i as f32 * 72.5) * s;
            let rect = Rect::from_min_size(Pos2::new(x, origin.y + util_y), Vec2::new(util_w, util_h));
            self.draw_tactile_button(ui, rect, id, label, key_hint, 0.0, false, s);
        }

        // 8 Module buttons mathematically centered inside deck (x = 23..657)
        let mod_x0 = 23.0;
        let mod_step = 80.0;
        let mod_w_u = 74.0;
        let mod_y = 324.0 * s;
        let mod_w = mod_w_u * s;
        let mod_h = 46.0 * s;

        // Chord shortcut pads centered exactly over EQ+MOD (i=4,5) and DEL+REV (i=6,7)
        let eq_mod_cx = mod_x0 + 4.5 * mod_step + mod_w_u * 0.5;
        let del_rev_cx = mod_x0 + 6.5 * mod_step + mod_w_u * 0.5;
        let loop_rect = Rect::from_center_size(
            origin + Vec2::new(eq_mod_cx * s, 305.0 * s),
            Vec2::new(112.0 * s, 22.0 * s),
        );
        self.draw_chord_button(ui, loop_rect, "LOOP", "L", ("eq", "mod"), s);

        let drum_rect = Rect::from_center_size(
            origin + Vec2::new(del_rev_cx * s, 305.0 * s),
            Vec2::new(112.0 * s, 22.0 * s),
        );
        self.draw_chord_button(ui, drum_rect, "DRUM", "D", ("dly", "rev"), s);

        for (i, m) in MOD_BTNS.iter().enumerate() {
            let x = origin.x + (mod_x0 + i as f32 * mod_step) * s;
            let rect = Rect::from_min_size(Pos2::new(x, origin.y + mod_y), Vec2::new(mod_w, mod_h));
            self.draw_tactile_button(ui, rect, m.id, m.label, m.key_hint, self.mod_lit[i], true, s);
        }

        // Footswitches + Press Both chord pad (comfortable clearance inside deck)
        let fs_y = 432.0 * s;
        self.draw_footswitch(ui, origin + Vec2::new(165.0 * s, fs_y), 35.0 * s, "fsl", "Z", 0, true, s);
        self.draw_footswitch(ui, origin + Vec2::new(515.0 * s, fs_y), 35.0 * s, "fsr", "X", 1, true, s);

        let both_rect = Rect::from_center_size(
            origin + Vec2::new(340.0 * s, fs_y),
            Vec2::new(152.0 * s, 34.0 * s),
        );
        self.draw_chord_button(ui, both_rect, "PRESS BOTH / TUNER", "C", ("fsl", "fsr"), s);

        // Expression Pedal Wing (Full Dual Stomp only)
        if with_exp {
            let wing_rect = Rect::from_min_size(
                origin + Vec2::new(694.0 * s, 0.0),
                Vec2::new(266.0 * s, 512.0 * s),
            );
            self.draw_expression_wing(ui, wing_rect, s);
        }
    }

    fn draw_tiny_chassis(&mut self, ui: &mut egui::Ui, origin: Pos2, s: f32) {
        let p = ui.painter();
        let body_rect = Rect::from_min_size(origin, Vec2::new(540.0 * s, 460.0 * s));

        p.rect(
            body_rect,
            CornerRadius::same((14.0 * s) as u8),
            BG_CHASSIS,
            Stroke::new(1.5_f32, BORDER_STRONG),
            StrokeKind::Inside,
        );
        p.rect(
            body_rect.shrink(10.0 * s),
            CornerRadius::same((8.0 * s) as u8),
            BG_CHASSIS_INNER,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            StrokeKind::Inside,
        );

        p.text(
            origin + Vec2::new(26.0 * s, 18.0 * s),
            Align2::LEFT_TOP,
            "OPEN STOMP   TINY STOMP",
            FontId::proportional(11.5 * s),
            TEXT_MUTED,
        );

        // 320x240 LCD Screen
        let lcd_rect = Rect::from_min_size(origin + Vec2::new(28.0 * s, 42.0 * s), Vec2::new(320.0 * s, 240.0 * s));
        p.rect(
            lcd_rect.expand(5.0 * s),
            CornerRadius::same((8.0 * s) as u8),
            BG_BEZEL,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            StrokeKind::Inside,
        );
        if let Some(tex) = &self.lcd_tex {
            p.image(
                tex.id(),
                lcd_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        // Right column: Edit Knob (primary control) + Master Knob
        self.draw_edit_knob(ui, origin + Vec2::new(444.0 * s, 108.0 * s), 38.0 * s, s);
        self.draw_master_knob(ui, origin + Vec2::new(444.0 * s, 234.0 * s), 32.0 * s, s);

        // Tiny hint
        ui.painter().text(
            origin + Vec2::new(444.0 * s, 290.0 * s),
            Align2::CENTER_TOP,
            "Hold Edit = Back",
            FontId::proportional(11.0 * s),
            TEXT_MUTED,
        );

        // Two footswitches + Press Both (no LED halos on Tiny Stomp)
        let fs_y = 378.0 * s;
        self.draw_footswitch(ui, origin + Vec2::new(118.0 * s, fs_y), 34.0 * s, "fsl", "Z", 0, false, s);
        self.draw_footswitch(ui, origin + Vec2::new(422.0 * s, fs_y), 34.0 * s, "fsr", "X", 1, false, s);
        let both_rect = Rect::from_center_size(
            origin + Vec2::new(270.0 * s, fs_y),
            Vec2::new(152.0 * s, 34.0 * s),
        );
        self.draw_chord_button(ui, both_rect, "PRESS BOTH / TUNER", "C", ("fsl", "fsr"), s);
    }

    fn draw_edit_knob(&mut self, ui: &mut egui::Ui, center: Pos2, radius: f32, s: f32) {
        let hit = Rect::from_center_size(center, Vec2::splat(radius * 2.2));
        let resp = ui.interact(hit, ui.id().with("edit_knob"), Sense::click_and_drag());

        // Mouse wheel stepping
        if resp.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy.abs() > 1.0 {
                let steps = if dy > 0.0 { 1 } else { -1 };
                if let Some(inst) = &self.fw {
                    inst.turn_edit(steps);
                }
                self.edit_angle_deg += steps as f32 * 15.0;
            }
        }

        // Pointer down / drag-around / tap / hold
        if resp.is_pointer_button_down_on() {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if self.edit_drag.is_none() {
                    let ang = pointer_angle_deg(center, pos, 8.0 * s);
                    self.edit_drag = Some(EditDrag {
                        start_pos: pos,
                        center,
                        last_angle: ang,
                        acc_deg: 0.0,
                        turned: false,
                        down_at: Instant::now(),
                        holding_pin: false,
                    });
                } else if let Some(drag) = &mut self.edit_drag {
                    if !drag.holding_pin {
                        if !drag.turned && (pos - drag.start_pos).length() >= 4.0 * s {
                            drag.turned = true;
                        }
                        if drag.turned {
                            if let Some(a) = pointer_angle_deg(drag.center, pos, 8.0 * s) {
                                if let Some(prev) = drag.last_angle {
                                    drag.acc_deg += angle_delta_deg(prev, a);
                                }
                                drag.last_angle = Some(a);
                                let steps = (drag.acc_deg / 15.0).trunc() as i32;
                                if steps != 0 {
                                    drag.acc_deg -= steps as f32 * 15.0;
                                    if let Some(inst) = &self.fw {
                                        inst.turn_edit(steps);
                                    }
                                    self.edit_angle_deg += steps as f32 * 15.0;
                                }
                            }
                        }
                    }
                }
            }
        } else if let Some(drag) = self.edit_drag.take() {
            if drag.holding_pin {
                self.set_pin_source("edit", "edit_hold", false);
            } else if !drag.turned {
                // Short click -> tap edit switch
                self.tap_pin("edit", 65);
            }
        }

        let pressed = self.pin_is_down("edit");
        let p = ui.painter();
        // Outer bezel ring
        p.circle(
            center,
            radius + 4.0 * s,
            BG_BEZEL,
            Stroke::new(1.5_f32, if pressed { ACCENT_AMBER } else { BORDER_STRONG }),
        );
        // Knurled aluminum cap
        p.circle(
            center,
            radius,
            if pressed { Color32::from_rgb(38, 42, 49) } else { Color32::from_rgb(54, 60, 70) },
            Stroke::new(1.5_f32, Color32::from_rgb(95, 103, 118)),
        );
        // Inner face
        p.circle_filled(center, radius * 0.74, Color32::from_rgb(34, 38, 45));

        // Pointer notch
        let rad = (self.edit_angle_deg - 90.0).to_radians();
        let dir = Vec2::new(rad.cos(), rad.sin());
        p.line_segment(
            [center + dir * (radius * 0.28), center + dir * (radius * 0.88)],
            Stroke::new(3.0 * s, if pressed { ACCENT_AMBER } else { TEXT_PRI }),
        );

        p.text(
            center + Vec2::new(0.0, radius + 11.0 * s),
            Align2::CENTER_TOP,
            if self.cfg.show_key_hints { "EDIT  [← → Enter]" } else { "EDIT" },
            FontId::proportional(11.5 * s),
            TEXT_MUTED,
        );
    }

    fn draw_master_knob(&mut self, ui: &mut egui::Ui, center: Pos2, radius: f32, s: f32) {
        let hit = Rect::from_center_size(center, Vec2::splat(radius * 2.2));
        let resp = ui.interact(hit, ui.id().with("master_knob"), Sense::drag());

        let mut changed = false;
        if resp.dragged_by(PointerButton::Primary) {
            let dy = -resp.drag_delta().y;
            let dx = resp.drag_delta().x;
            let delta = (dy + dx * 0.4) / (150.0 * s);
            if delta.abs() > 0.0 {
                self.cfg.master_knob = (self.cfg.master_knob + delta).clamp(0.0, 1.0);
                changed = true;
            }
        }
        if resp.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy.abs() > 1.0 {
                self.cfg.master_knob = (self.cfg.master_knob + if dy > 0.0 { 0.04 } else { -0.04 }).clamp(0.0, 1.0);
                changed = true;
            }
        }
        if changed {
            if let Some(inst) = &self.fw {
                inst.set_master(self.cfg.master_knob);
            }
        }
        if resp.drag_stopped() {
            self.cfg.save();
        }

        let p = ui.painter();
        p.circle(center, radius + 3.5 * s, BG_BEZEL, Stroke::new(1.0_f32, BORDER_SUBTLE));
        p.circle(
            center,
            radius,
            Color32::from_rgb(48, 53, 62),
            Stroke::new(1.5_f32, Color32::from_rgb(86, 94, 108)),
        );
        p.circle_filled(center, radius * 0.72, Color32::from_rgb(30, 34, 40));

        // 270 degree travel (-135 to +135 deg from top)
        let angle_deg = -135.0 + self.cfg.master_knob * 270.0;
        let rad = (angle_deg - 90.0).to_radians();
        let dir = Vec2::new(rad.cos(), rad.sin());
        p.line_segment(
            [center + dir * (radius * 0.25), center + dir * (radius * 0.86)],
            Stroke::new(3.0 * s, ACCENT_AMBER),
        );

        let pct = (self.cfg.master_knob * 100.0).round() as i32;
        p.text(
            center + Vec2::new(0.0, radius + 11.0 * s),
            Align2::CENTER_TOP,
            if self.cfg.show_key_hints {
                format!("MASTER {pct}%  [- =]")
            } else {
                format!("MASTER {pct}%")
            },
            FontId::proportional(11.5 * s),
            TEXT_MUTED,
        );
    }

    fn draw_tactile_button(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        id: &str,
        label: &str,
        key_hint: &str,
        led_level: f32,
        has_led: bool,
        s: f32,
    ) {
        let resp = ui.interact(rect, ui.id().with(("btn", id)), Sense::click_and_drag());
        self.set_pin_source(id, "mouse_btn", resp.is_pointer_button_down_on());
        let down = self.pin_is_down(id);

        let fill = if down {
            BG_BTN_DOWN
        } else if resp.hovered() {
            BG_BTN_HOVER
        } else {
            BG_BTN
        };

        let p = ui.painter();
        p.rect(
            rect,
            CornerRadius::same((5.0 * s) as u8),
            fill,
            Stroke::new(1.0_f32, if down { ACCENT_AMBER } else { BORDER_STRONG }),
            StrokeKind::Inside,
        );

        if has_led {
            let led_rect = Rect::from_min_size(
                Pos2::new(rect.center().x - 14.0 * s, rect.min.y + 6.0 * s),
                Vec2::new(28.0 * s, 4.5 * s),
            );
            let lit = led_level.clamp(0.0, 1.0);
            let led_col = if lit > 0.08 {
                lerp_color(Color32::from_rgb(45, 50, 58), Color32::from_rgb(80, 212, 255), lit)
            } else {
                Color32::from_rgb(20, 22, 26)
            };
            p.rect_filled(led_rect, CornerRadius::same(2), led_col);
        }

        let text_y = if has_led {
            rect.center().y + 3.5 * s
        } else {
            rect.center().y - (if self.cfg.show_key_hints { 3.5 * s } else { 0.0 })
        };
        p.text(
            Pos2::new(rect.center().x, text_y),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.5 * s),
            TEXT_PRI,
        );

        if self.cfg.show_key_hints {
            p.text(
                Pos2::new(rect.max.x - 5.0 * s, rect.max.y - 3.0 * s),
                Align2::RIGHT_BOTTOM,
                key_hint,
                FontId::proportional(9.5 * s),
                TEXT_MUTED,
            );
        }
    }

    fn draw_chord_button(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        label: &str,
        key_hint: &str,
        pins: (&str, &str),
        s: f32,
    ) {
        let resp = ui.interact(rect, ui.id().with(("chord", label)), Sense::click_and_drag());
        let pointer_down = resp.is_pointer_button_down_on();
        let src = format!("mouse_chord_{label}");
        self.set_pin_source(pins.0, &src, pointer_down);
        self.set_pin_source(pins.1, &src, pointer_down);
        let down = self.pin_is_down(pins.0) && self.pin_is_down(pins.1);
        let p = ui.painter();
        p.rect(
            rect,
            CornerRadius::same((5.0 * s) as u8),
            if down { BG_BTN_DOWN } else if resp.hovered() { BG_BTN_HOVER } else { Color32::from_rgb(33, 37, 44) },
            Stroke::new(1.0_f32, if down { ACCENT_AMBER } else { BORDER_SUBTLE }),
            StrokeKind::Inside,
        );
        let text = if self.cfg.show_key_hints {
            format!("{label}  [{key_hint}]")
        } else {
            label.to_string()
        };
        p.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(10.5 * s), TEXT_MUTED);
    }

    fn draw_footswitch(
        &mut self,
        ui: &mut egui::Ui,
        center: Pos2,
        radius: f32,
        id: &str,
        key_hint: &str,
        led_idx: usize,
        has_halo: bool,
        s: f32,
    ) {
        let hit = Rect::from_center_size(center, Vec2::splat(radius * 2.3));
        let resp = ui.interact(hit, ui.id().with(("fs", id)), Sense::click_and_drag());
        self.set_pin_source(id, "mouse_fs", resp.is_pointer_button_down_on());
        let down = self.pin_is_down(id);

        let p = ui.painter();
        // LED Halo Ring (actual firmware blue/yellow PWM state)
        let ring_r = radius + 6.0 * s;
        if has_halo {
            let glow = self.fs_glow[led_idx].clamp(0.0, 1.0);
            let col = if glow > 0.03 {
                self.fs_color[led_idx]
            } else {
                Color32::from_rgb(28, 32, 38)
            };
            p.circle(center, ring_r, Color32::TRANSPARENT, Stroke::new(4.5 * s, col));
        }

        // Hex/washer collar
        p.circle(
            center,
            radius,
            Color32::from_rgb(66, 72, 82),
            Stroke::new(1.5_f32, Color32::from_rgb(108, 116, 130)),
        );
        // Machined plunger cap (shrinks subtly when stomped)
        let cap_r = radius * if down { 0.62 } else { 0.70 };
        p.circle(
            center,
            cap_r,
            if down { Color32::from_rgb(142, 148, 158) } else { Color32::from_rgb(196, 202, 212) },
            Stroke::new(1.5_f32, Color32::from_rgb(228, 232, 238)),
        );
        p.circle_filled(center, cap_r * 0.55, Color32::from_rgb(172, 178, 188));

        if self.cfg.show_key_hints {
            p.text(
                center + Vec2::new(0.0, ring_r + 8.0 * s),
                Align2::CENTER_TOP,
                format!("[{key_hint}]"),
                FontId::proportional(11.0 * s),
                TEXT_MUTED,
            );
        }
    }

    fn draw_expression_wing(&mut self, ui: &mut egui::Ui, rect: Rect, s: f32) {
        let p = ui.painter();
        p.rect(
            rect,
            CornerRadius::same((14.0 * s) as u8),
            BG_CHASSIS,
            Stroke::new(1.5_f32, BORDER_STRONG),
            StrokeKind::Inside,
        );
        p.text(
            Pos2::new(rect.center().x, rect.min.y + 18.0 * s),
            Align2::CENTER_TOP,
            "EXPRESSION",
            FontId::proportional(11.5 * s),
            TEXT_MUTED,
        );

        // Treadle area
        let treadle = Rect::from_min_max(
            Pos2::new(rect.min.x + 34.0 * s, rect.min.y + 44.0 * s),
            Pos2::new(rect.max.x - 34.0 * s, rect.max.y - 60.0 * s),
        );
        let resp = ui.interact(treadle, ui.id().with("exp_treadle"), Sense::click_and_drag());

        if resp.is_pointer_button_down_on() {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if !self.exp_dragging {
                    self.exp_dragging = true;
                    self.exp_drag_moved = false;
                    self.exp_last_y = pos.y;
                } else {
                    let dy = (pos.y - self.exp_last_y) / s;
                    if dy.abs() > 2.5 {
                        self.exp_drag_moved = true;
                    }
                    if self.exp_drag_moved {
                        self.cfg.exp_pedal = (self.cfg.exp_pedal + dy / 280.0).clamp(0.0, 1.0);
                        self.exp_last_y = pos.y;
                        if let Some(inst) = &self.fw {
                            inst.set_expression(self.cfg.exp_pedal);
                        }
                    }
                }
            }
        } else if self.exp_dragging {
            if !self.exp_drag_moved {
                // Tap on treadle clicks the toe switch!
                self.tap_pin("toe", 80);
            } else {
                self.cfg.save();
            }
            self.exp_dragging = false;
        }

        if resp.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy.abs() > 1.0 {
                self.cfg.exp_pedal = (self.cfg.exp_pedal + if dy < 0.0 { 0.05 } else { -0.05 }).clamp(0.0, 1.0);
                if let Some(inst) = &self.fw {
                    inst.set_expression(self.cfg.exp_pedal);
                }
            }
        }

        // Well behind treadle
        let p = ui.painter();
        p.rect(
            treadle,
            CornerRadius::same((8.0 * s) as u8),
            BG_BEZEL,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            StrokeKind::Inside,
        );

        // Grip ribs
        let rib_inset = 12.0 * s;
        let rib_count = 14;
        for i in 0..rib_count {
            let t = i as f32 / (rib_count - 1) as f32;
            let y = egui::lerp(treadle.min.y + 18.0 * s..=treadle.max.y - 18.0 * s, t);
            p.line_segment(
                [Pos2::new(treadle.min.x + rib_inset, y), Pos2::new(treadle.max.x - rib_inset, y)],
                Stroke::new(2.0 * s, Color32::from_rgb(36, 40, 48)),
            );
        }

        // Position bar showing current Heel (top) -> Toe (bottom)
        let ind_y = egui::lerp(treadle.min.y + 14.0 * s..=treadle.max.y - 14.0 * s, self.cfg.exp_pedal);
        let bar = Rect::from_center_size(
            Pos2::new(treadle.center().x, ind_y),
            Vec2::new(treadle.width() - 16.0 * s, 12.0 * s),
        );
        p.rect_filled(bar, CornerRadius::same(3), ACCENT_AMBER);

        // Explicit Toe Switch button + readout below treadle
        let toe_rect = Rect::from_min_size(
            Pos2::new(rect.min.x + 34.0 * s, rect.max.y - 46.0 * s),
            Vec2::new(rect.width() - 68.0 * s, 30.0 * s),
        );
        let pct = (self.cfg.exp_pedal * 100.0).round() as i32;
        self.draw_tactile_button(ui, toe_rect, "toe", &format!("TOE SWITCH ({pct}%)"), "T", 0.0, false, s);
    }

    fn draw_slots_window(&mut self, ctx: &egui::Context) {
        if !self.show_slots_win {
            return;
        }
        let mut open = self.show_slots_win;
        egui::Window::new("NAM Models & Cab IRs")
            .open(&mut open)
            .default_size([540.0, 480.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.slot_tab, SlotTab::Nam, "Amp Models (NAM A2-Lite)");
                    ui.selectable_value(&mut self.slot_tab, SlotTab::Ir, "Cab IRs (.wav)");
                    ui.selectable_value(&mut self.slot_tab, SlotTab::Flash, "Virtual Flash");
                });
                ui.separator();

                if let Some((msg, is_err)) = &self.slot_status_msg {
                    ui.label(
                        egui::RichText::new(msg)
                            .size(13.0)
                            .color(if *is_err { STATUS_ERR } else { STATUS_OK }),
                    );
                    ui.add_space(4.0);
                }

                match self.slot_tab {
                    SlotTab::Nam => self.draw_slot_tab_body(ui, SLOT_KIND_NAM),
                    SlotTab::Ir => self.draw_slot_tab_body(ui, SLOT_KIND_IR),
                    SlotTab::Flash => {
                        ui.label(
                            egui::RichText::new(format!(
                                "Persisted 16 MB virtual flash: {}",
                                config::flash_path().display()
                            ))
                            .size(13.0)
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("Save Flash Now").clicked() {
                                self.save_flash_now();
                                self.slot_status_msg = Some(("Saved flash.bin to disk.".to_string(), false));
                            }
                            if !self.confirm_reset_flash {
                                if ui.button("Reset to Demo Flash...").clicked() {
                                    self.confirm_reset_flash = true;
                                }
                            } else {
                                ui.label(egui::RichText::new("Erase all presets & imported slots?").color(STATUS_WARN));
                                if ui.button("Confirm Reset").clicked() {
                                    self.confirm_reset_flash = false;
                                    if let Some(demo) = self.demo_flash_path.clone() {
                                        if let Ok(bytes) = fw::load_demo_flash_gz(&demo) {
                                            let _ = std::fs::write(config::flash_path(), &bytes);
                                            self.boot_firmware(self.cfg.model, Some(bytes));
                                            self.slot_status_msg = Some(("Reset virtual flash to factory demo image.".to_string(), false));
                                        }
                                    }
                                }
                                if ui.button("Cancel").clicked() {
                                    self.confirm_reset_flash = false;
                                }
                            }
                        });
                    }
                }
            });
        self.show_slots_win = open;
    }

    fn draw_slot_tab_body(&mut self, ui: &mut egui::Ui, kind: i32) {
        let is_nam = kind == SLOT_KIND_NAM;
        let sel = if is_nam { self.selected_nam_slot } else { self.selected_ir_slot };

        ui.horizontal(|ui| {
            let btn_txt = if is_nam {
                format!("Import .nam into Slot {}...", sel + 1)
            } else {
                format!("Import .wav IR into Slot {}...", sel + 1)
            };
            if ui.button(btn_txt).clicked() {
                let mut dlg = rfd::FileDialog::new();
                if is_nam {
                    let default_dir = Path::new(r"D:\data\music\NAM");
                    if default_dir.exists() {
                        dlg = dlg.set_directory(default_dir);
                    }
                    dlg = dlg.add_filter("NAM A2-Lite Model", &["nam"]);
                } else {
                    let default_dir = Path::new(r"D:\data\music\IRs");
                    if default_dir.exists() {
                        dlg = dlg.set_directory(default_dir);
                    }
                    dlg = dlg.add_filter("Cabinet IR WAV", &["wav"]);
                }
                if let Some(path) = dlg.pick_file() {
                    self.import_file_into_slot(&path, Some(sel));
                }
            }
            let occupied = if is_nam {
                self.nam_slots_cache.get(sel).and_then(|s| s.as_ref()).is_some()
            } else {
                self.ir_slots_cache.get(sel).and_then(|s| s.as_ref()).is_some()
            };
            if occupied && ui.button(format!("Delete Slot {}", sel + 1)).clicked() {
                if let Some(inst) = &self.fw {
                    match inst.delete_slot(kind, sel) {
                        Ok(()) => {
                            self.slot_status_msg = Some((format!("Deleted slot {}.", sel + 1), false));
                            self.refresh_slot_lists();
                            self.save_flash_now();
                        }
                        Err(e) => self.slot_status_msg = Some((e, true)),
                    }
                }
            }
        });

        ui.label(
            egui::RichText::new("Tip: you can also drag and drop a .nam or .wav file directly onto the pedal.")
                .size(12.0)
                .color(TEXT_MUTED),
        );
        ui.add_space(6.0);

        let list = if is_nam {
            self.nam_slots_cache.clone()
        } else {
            self.ir_slots_cache.clone()
        };
        egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
            for (i, item) in list.iter().enumerate() {
                let label = match item {
                    Some(name) => format!("{:>3}:  {}", i + 1, name),
                    None => format!("{:>3}:  (empty)", i + 1),
                };
                let is_sel = sel == i;
                let text = egui::RichText::new(label)
                    .size(13.0)
                    .color(if item.is_some() { TEXT_PRI } else { TEXT_MUTED });
                if ui.selectable_label(is_sel, text).clicked() {
                    if is_nam {
                        self.selected_nam_slot = i;
                    } else {
                        self.selected_ir_slot = i;
                    }
                }
            }
        });
    }

    fn draw_keys_window(&mut self, ctx: &egui::Context) {
        if !self.show_keys_win {
            return;
        }
        let mut open = self.show_keys_win;
        egui::Window::new("Keyboard & Controls")
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.checkbox(&mut self.cfg.show_key_hints, "Show key labels on pedal buttons");
                ui.add_space(6.0);
                egui::Grid::new("keys_grid").num_columns(2).spacing([20.0, 6.0]).show(ui, |ui| {
                    for (k, d) in [
                        ("Left / Right / Enter", "Turn & press (or hold) Edit knob"),
                        ("- / =", "Master volume down / up"),
                        ("Z / X / C", "Left / Right / Both footswitches (hold C for Tuner)"),
                        ("1 .. 8", "Gate, OD/FX, Amp, Cab, EQ, Mod, Delay, Reverb"),
                        ("Q / W / E / R (Esc)", "G-EQ, SYS, SAVE, HOME"),
                        ("L / D", "Looper (EQ+MOD) / Drums (DEL+REV)"),
                        ("Up / Down / T", "Expression pedal Heel / Toe / Toe switch"),
                    ] {
                        ui.label(egui::RichText::new(k).strong().size(13.0));
                        ui.label(egui::RichText::new(d).size(13.0).color(TEXT_MUTED));
                        ui.end_row();
                    }
                });
            });
        self.show_keys_win = open;
    }
}

impl eframe::App for OpenStompApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Handle file drag-and-drop (.nam / .wav)
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        for path in dropped {
            self.import_file_into_slot(&path, None);
        }

        let minimized = ctx.input(|i| i.viewport().minimized).unwrap_or(false);
        self.handle_keyboard(ctx);
        self.poll_firmware_state(ctx, minimized);

        if !minimized {
            self.draw_top_bar(ctx);
            self.draw_bottom_bar(ctx);
            self.draw_pedal_stage(ctx);
            self.draw_slots_window(ctx);
            self.draw_keys_window(ctx);
        }

        // Adaptive repaint cadence: 30 Hz interacting, 20 Hz playing/LCD change, 2-4 Hz idle
        ctx.request_repaint_after(self.next_repaint_interval(ctx, minimized));
    }

    fn on_exit(&mut self) {
        self.save_flash_now();
        self.cfg.save();
        asio::close();
        drop(self.fw.take());
    }
}

fn pointer_angle_deg(center: Pos2, pos: Pos2, deadzone: f32) -> Option<f32> {
    let dx = pos.x - center.x;
    let dy = pos.y - center.y;
    if (dx * dx + dy * dy).sqrt() < deadzone {
        None
    } else {
        Some(dx.atan2(-dy).to_degrees())
    }
}

fn angle_delta_deg(a: f32, b: f32) -> f32 {
    ((b - a + 540.0).rem_euclid(360.0)) - 180.0
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgb(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t) as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t) as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t) as u8,
    )
}

fn peak_to_meter_frac(peak: f32) -> f32 {
    if peak <= 1e-4 {
        0.0
    } else {
        let db = 20.0 * peak.log10();
        ((db + 60.0) / 60.0).clamp(0.0, 1.0)
    }
}

fn draw_meter_bar(ui: &mut egui::Ui, peak: f32, clip: bool, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 12.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(3), BG_BEZEL);
    let frac = peak_to_meter_frac(peak);
    if frac > 0.0 {
        let fill_w = (rect.width() - 6.0) * frac;
        let fill_rect = Rect::from_min_size(rect.min + Vec2::new(1.0, 1.0), Vec2::new(fill_w, rect.height() - 2.0));
        let col = if frac > 0.90 {
            STATUS_ERR
        } else if frac > 0.72 {
            STATUS_WARN
        } else {
            STATUS_OK
        };
        p.rect_filled(fill_rect, CornerRadius::same(2), col);
    }
    let clip_rect = Rect::from_min_max(Pos2::new(rect.max.x - 4.0, rect.min.y + 1.0), rect.max - Vec2::new(1.0, 1.0));
    p.rect_filled(clip_rect, CornerRadius::same(1), if clip { STATUS_ERR } else { Color32::from_rgb(30, 34, 40) });
}

fn draw_stereo_meter(ui: &mut egui::Ui, l: f32, r: f32, clip: bool, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 14.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(3), BG_BEZEL);
    for (idx, peak) in [l, r].iter().enumerate() {
        let frac = peak_to_meter_frac(*peak);
        let y0 = rect.min.y + 1.5 + idx as f32 * 6.0;
        let bar_h = 4.5;
        if frac > 0.0 {
            let fill_w = (rect.width() - 6.0) * frac;
            let col = if frac > 0.90 {
                STATUS_ERR
            } else if frac > 0.72 {
                STATUS_WARN
            } else {
                STATUS_OK
            };
            p.rect_filled(
                Rect::from_min_size(Pos2::new(rect.min.x + 1.0, y0), Vec2::new(fill_w, bar_h)),
                CornerRadius::same(1),
                col,
            );
        }
    }
    let clip_rect = Rect::from_min_max(Pos2::new(rect.max.x - 4.0, rect.min.y + 1.0), rect.max - Vec2::new(1.0, 1.0));
    p.rect_filled(clip_rect, CornerRadius::same(1), if clip { STATUS_ERR } else { Color32::from_rgb(30, 34, 40) });
}

fn install_windows_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe_ui".to_owned(), egui::FontData::from_owned(bytes).into());
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe_ui".to_owned());
    }
    ctx.set_fonts(fonts);
}

fn apply_visuals(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.window_fill = BG_BAR;
    v.panel_fill = BG_WORKBENCH;
    v.widgets.inactive.bg_fill = BG_BTN;
    v.widgets.inactive.weak_bg_fill = BG_BTN;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    v.widgets.hovered.bg_fill = BG_BTN_HOVER;
    v.widgets.hovered.weak_bg_fill = BG_BTN_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    v.widgets.active.bg_fill = BG_BTN_DOWN;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_AMBER);
    v.selection.bg_fill = ACCENT_AMBER;
    v.selection.stroke = Stroke::new(1.0_f32, Color32::from_rgb(16, 18, 22));
    v.override_text_color = Some(TEXT_PRI);
    ctx.set_visuals(v);
}
