use crate::fw::PedalModel;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub model: PedalModel,
    pub driver_name: String,
    pub in_ch: usize,
    pub out_l_ch: usize,
    pub out_r_ch: usize,
    pub req_block: i64,
    pub input_gain_db: f32,
    pub master_knob: f32,
    pub exp_pedal: f32,
    pub uncapped_dsp: bool,
    pub show_key_hints: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            model: PedalModel::DualStomp,
            driver_name: "Universal Audio Volt".to_string(),
            in_ch: 1, // Volt Input 2 (0-indexed: 0 = Input 1, 1 = Input 2)
            out_l_ch: 0,
            out_r_ch: 1,
            req_block: 0, // 0 = driver preferred buffer size
            input_gain_db: 0.0,
            master_knob: 0.76,
            exp_pedal: 1.0,
            uncapped_dsp: false,
            show_key_hints: true,
        }
    }
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("OpenStompDesktop");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn flash_path() -> PathBuf {
    data_dir().join("flash.bin")
}

impl AppConfig {
    pub fn load() -> Self {
        let p = config_path();
        std::fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = config_path();
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }
}
