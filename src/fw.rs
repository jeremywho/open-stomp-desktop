#![allow(dead_code)]
use flate2::read::GzDecoder;
use libloading::{Library, Symbol};
use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_float, c_int, c_void, CStr, CString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicPtr, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PedalModel {
    DualStomp,
    DualStompLite,
    TinyStomp,
}

impl PedalModel {
    pub fn label(self) -> &'static str {
        match self {
            PedalModel::DualStomp => "Dual Stomp",
            PedalModel::DualStompLite => "Dual Stomp Lite",
            PedalModel::TinyStomp => "Tiny Stomp",
        }
    }

    pub fn jme_char(self) -> u8 {
        match self {
            PedalModel::DualStomp => b'1',
            PedalModel::DualStompLite => b'2',
            PedalModel::TinyStomp => b'3',
        }
    }

    pub fn master_adc_ch(self) -> i32 {
        match self {
            PedalModel::TinyStomp => 12,
            PedalModel::DualStomp | PedalModel::DualStompLite => 1,
        }
    }

    pub fn pin(self, id: &str) -> Option<(i32, i32)> {
        match self {
            PedalModel::TinyStomp => match id {
                "fsl" => Some((1, 14)),
                "fsr" => Some((1, 19)),
                "edit" => Some((1, 20)),
                _ => None,
            },
            PedalModel::DualStomp | PedalModel::DualStompLite => match id {
                "fsl" => Some((1, 20)),
                "fsr" => Some((1, 19)),
                "edit" => Some((2, 24)),
                "home" => Some((2, 2)),
                "sys" => Some((3, 26)),
                "save" => Some((2, 1)),
                "geq" => Some((2, 0)),
                "gate" => Some((2, 31)),
                "od" => Some((2, 22)),
                "amp" => Some((2, 25)),
                "cab" => Some((2, 21)),
                "eq" => Some((1, 18)),
                "mod" => Some((1, 22)),
                "dly" => Some((1, 16)),
                "rev" => Some((2, 30)),
                "toe" if self == PedalModel::DualStomp => Some((1, 15)),
                _ => None,
            },
        }
    }

    pub fn all_pins(self) -> &'static [(i32, i32)] {
        match self {
            PedalModel::TinyStomp => &[(1, 14), (1, 19), (1, 20)],
            PedalModel::DualStompLite => &[
                (1, 20), (1, 19), (2, 24), (2, 2), (3, 26), (2, 1), (2, 0),
                (2, 31), (2, 22), (2, 25), (2, 21), (1, 18), (1, 22), (1, 16), (2, 30),
            ],
            PedalModel::DualStomp => &[
                (1, 20), (1, 19), (2, 24), (2, 2), (3, 26), (2, 1), (2, 0),
                (2, 31), (2, 22), (2, 25), (2, 21), (1, 18), (1, 22), (1, 16), (2, 30),
                (1, 15),
            ],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MeterSnapshot {
    pub in_peak: f32,
    pub out_l_peak: f32,
    pub out_r_peak: f32,
    pub real_cpu_pct: f32,
    pub est_pedal_pct: f32,
    pub dsp_paused: i32,
    pub blocks: u64,
}

type FnFlashPtr = unsafe extern "C" fn() -> *mut u8;
type FnFlashSize = unsafe extern "C" fn() -> u32;
type FnFlashBeat = unsafe extern "C" fn() -> u32;
type FnSetEnc = unsafe extern "C" fn(c_int, c_int, c_int);
type FnStart = unsafe extern "C" fn() -> c_int;
type FnStop = unsafe extern "C" fn();
pub type FnProcessBlock = unsafe extern "C" fn(*const c_float, *mut c_float, *mut c_float, c_int);
type FnPin = unsafe extern "C" fn(c_int, c_int, c_int);
type FnTurn = unsafe extern "C" fn(c_int);
type FnAdc = unsafe extern "C" fn(c_int, c_int);
type FnSetDspMode = unsafe extern "C" fn(c_int);
type FnFbGen = unsafe extern "C" fn() -> u32;
type FnCopyFbRgba = unsafe extern "C" fn(*mut u8);
type FnLit = unsafe extern "C" fn(c_int, c_int) -> c_int;
type FnLitReset = unsafe extern "C" fn();
type FnLitTicks = unsafe extern "C" fn() -> c_int;
type FnSend = unsafe extern "C" fn(*const c_char);
type FnReadOut = unsafe extern "C" fn(*mut c_char, c_int) -> c_int;
type FnGetMeters = unsafe extern "C" fn(*mut MeterSnapshot);
type FnImportSlot = unsafe extern "C" fn(c_int, c_int, *const u8, u32, c_int, *mut c_char, c_int) -> c_int;
type FnDeleteSlot = unsafe extern "C" fn(c_int, c_int, *mut c_char, c_int) -> c_int;
type FnSlotName = unsafe extern "C" fn(c_int, c_int, *mut c_char, c_int) -> c_int;

/// Lock-free function pointer invoked directly by the ASIO audio callback thread.
static ACTIVE_PROC_FN: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

pub extern "C" fn fw_audio_trampoline(
    in_mono: *const c_float,
    out_l: *mut c_float,
    out_r: *mut c_float,
    frames: c_int,
    _user: *mut c_void,
) {
    let ptr = ACTIVE_PROC_FN.load(Ordering::Acquire);
    if !ptr.is_null() {
        let f: FnProcessBlock = unsafe { std::mem::transmute(ptr) };
        unsafe { f(in_mono, out_l, out_r, frames) };
    } else if frames > 0 && !out_l.is_null() && !out_r.is_null() {
        unsafe {
            std::ptr::write_bytes(out_l, 0, frames as usize);
            std::ptr::write_bytes(out_r, 0, frames as usize);
        }
    }
}

pub struct FirmwareInstance {
    _lib: Library,
    pub model: PedalModel,
    fn_flash_ptr: FnFlashPtr,
    fn_flash_size: FnFlashSize,
    fn_flash_beat: FnFlashBeat,
    fn_stop: FnStop,
    fn_pin: FnPin,
    fn_turn: FnTurn,
    fn_adc: FnAdc,
    fn_set_dsp_mode: FnSetDspMode,
    fn_fb_gen: FnFbGen,
    fn_copy_fb_rgba: FnCopyFbRgba,
    fn_lit: FnLit,
    fn_lit_reset: FnLitReset,
    fn_lit_ticks: FnLitTicks,
    fn_send: FnSend,
    fn_read_out: FnReadOut,
    fn_get_meters: FnGetMeters,
    fn_import_slot: FnImportSlot,
    fn_delete_slot: FnDeleteSlot,
    fn_slot_name: FnSlotName,
}

impl FirmwareInstance {
    pub fn start(
        dll_path: &Path,
        model: PedalModel,
        flash_bytes: &[u8],
        master_val: f32,
        exp_val: f32,
        uncapped_dsp: bool,
    ) -> Result<Self, String> {
        let lib = unsafe { Library::new(dll_path) }
            .map_err(|e| format!("failed to load {}: {e}", dll_path.display()))?;

        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let s: Symbol<$ty> = unsafe { lib.get($name) }
                    .map_err(|e| format!("missing symbol {:?}: {e}", String::from_utf8_lossy($name)))?;
                *s
            }};
        }

        let fn_flash_ptr = sym!(b"os_flash_ptr\0", FnFlashPtr);
        let fn_flash_size = sym!(b"os_flash_size\0", FnFlashSize);
        let fn_flash_beat = sym!(b"os_flash_beat\0", FnFlashBeat);
        let fn_set_enc = sym!(b"os_set_enc\0", FnSetEnc);
        let fn_start = sym!(b"os_start\0", FnStart);
        let fn_stop = sym!(b"os_stop\0", FnStop);
        let fn_process_block = sym!(b"os_process_block\0", FnProcessBlock);
        let fn_pin = sym!(b"os_pin\0", FnPin);
        let fn_turn = sym!(b"os_turn\0", FnTurn);
        let fn_adc = sym!(b"os_adc\0", FnAdc);
        let fn_set_dsp_mode = sym!(b"os_set_dsp_mode\0", FnSetDspMode);
        let fn_fb_gen = sym!(b"os_fb_gen\0", FnFbGen);
        let fn_copy_fb_rgba = sym!(b"os_copy_fb_rgba\0", FnCopyFbRgba);
        let fn_lit = sym!(b"os_lit\0", FnLit);
        let fn_lit_reset = sym!(b"os_lit_reset\0", FnLitReset);
        let fn_lit_ticks = sym!(b"os_lit_ticks\0", FnLitTicks);
        let fn_send = sym!(b"os_send\0", FnSend);
        let fn_read_out = sym!(b"os_read_out\0", FnReadOut);
        let fn_get_meters = sym!(b"os_get_meters\0", FnGetMeters);
        let fn_import_slot = sym!(b"os_import_slot\0", FnImportSlot);
        let fn_delete_slot = sym!(b"os_delete_slot\0", FnDeleteSlot);
        let fn_slot_name = sym!(b"os_slot_name\0", FnSlotName);

        unsafe {
            let fptr = fn_flash_ptr();
            let fsize = fn_flash_size() as usize;
            if fptr.is_null() || flash_bytes.len() != fsize {
                return Err(format!("flash size mismatch (expected {fsize}, got {})", flash_bytes.len()));
            }
            std::ptr::copy_nonoverlapping(flash_bytes.as_ptr(), fptr, fsize);
            // Set unit model identifier ("BOOT JME=n" at 0x10000)
            *fptr.add(0x10009) = model.jme_char();

            if model == PedalModel::TinyStomp {
                fn_set_enc(1, 21, 17);
            }
            for &(port, bit) in model.all_pins() {
                fn_pin(port, bit, 0);
            }
            fn_adc(model.master_adc_ch(), (master_val.clamp(0.0, 1.0) * 4095.0).round() as c_int);
            fn_adc(3, (960.0 + exp_val.clamp(0.0, 1.0) * (3376.0 - 960.0)).round() as c_int);
            fn_set_dsp_mode(if uncapped_dsp { 1 } else { 0 });

            let rc = fn_start();
            if rc != 0 {
                return Err(format!("os_start() returned {rc}"));
            }
        }

        ACTIVE_PROC_FN.store(fn_process_block as *mut c_void, Ordering::Release);

        Ok(Self {
            _lib: lib,
            model,
            fn_flash_ptr,
            fn_flash_size,
            fn_flash_beat,
            fn_stop,
            fn_pin,
            fn_turn,
            fn_adc,
            fn_set_dsp_mode,
            fn_fb_gen,
            fn_copy_fb_rgba,
            fn_lit,
            fn_lit_reset,
            fn_lit_ticks,
            fn_send,
            fn_read_out,
            fn_get_meters,
            fn_import_slot,
            fn_delete_slot,
            fn_slot_name,
        })
    }

    pub fn snapshot_flash(&self) -> Vec<u8> {
        unsafe {
            let ptr = (self.fn_flash_ptr)();
            let len = (self.fn_flash_size)() as usize;
            if ptr.is_null() || len == 0 {
                return Vec::new();
            }
            std::slice::from_raw_parts(ptr, len).to_vec()
        }
    }

    pub fn flash_beat(&self) -> u32 {
        unsafe { (self.fn_flash_beat)() }
    }

    pub fn set_pin(&self, id: &str, pressed: bool) {
        if let Some((port, bit)) = self.model.pin(id) {
            unsafe { (self.fn_pin)(port, bit, if pressed { 1 } else { 0 }) };
        }
    }

    pub fn turn_edit(&self, steps: i32) {
        if steps != 0 {
            unsafe { (self.fn_turn)(steps) };
        }
    }

    pub fn set_master(&self, v: f32) {
        let adc = (v.clamp(0.0, 1.0) * 4095.0).round() as c_int;
        unsafe { (self.fn_adc)(self.model.master_adc_ch(), adc) };
    }

    pub fn set_expression(&self, v: f32) {
        let adc = (960.0 + v.clamp(0.0, 1.0) * (3376.0 - 960.0)).round() as c_int;
        unsafe { (self.fn_adc)(3, adc) };
    }

    pub fn set_dsp_mode(&self, uncapped: bool) {
        unsafe { (self.fn_set_dsp_mode)(if uncapped { 1 } else { 0 }) };
    }

    pub fn fb_gen(&self) -> u32 {
        unsafe { (self.fn_fb_gen)() }
    }

    pub fn copy_fb_rgba(&self, dst: &mut [u8]) {
        debug_assert!(dst.len() >= 320 * 240 * 4);
        unsafe { (self.fn_copy_fb_rgba)(dst.as_mut_ptr()) };
    }

    pub fn lit_ticks(&self) -> i32 {
        unsafe { (self.fn_lit_ticks)() }
    }

    pub fn lit(&self, port: i32, bit: i32) -> f32 {
        unsafe { (self.fn_lit)(port, bit) as f32 / 1000.0 }
    }

    pub fn lit_reset(&self) {
        unsafe { (self.fn_lit_reset)() };
    }

    pub fn send_cmd(&self, cmd: &str) {
        if let Ok(c) = CString::new(cmd) {
            unsafe { (self.fn_send)(c.as_ptr()) };
        }
    }

    pub fn read_out(&self) -> String {
        let mut buf = vec![0i8; 4096];
        let n = unsafe { (self.fn_read_out)(buf.as_mut_ptr(), buf.len() as c_int) };
        if n <= 0 {
            return String::new();
        }
        unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
    }

    pub fn meters(&self) -> MeterSnapshot {
        let mut s = MeterSnapshot::default();
        unsafe { (self.fn_get_meters)(&mut s) };
        s
    }

    pub fn import_slot(&self, kind: i32, slot_idx: usize, image: &[u8], select_after: bool) -> Result<(), String> {
        let mut err = vec![0i8; 256];
        let rc = unsafe {
            (self.fn_import_slot)(
                kind,
                slot_idx as c_int,
                image.as_ptr(),
                image.len() as u32,
                if select_after { 1 } else { 0 },
                err.as_mut_ptr(),
                err.len() as c_int,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            let msg = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned();
            Err(if msg.is_empty() { format!("slot import error ({rc})") } else { msg })
        }
    }

    pub fn delete_slot(&self, kind: i32, slot_idx: usize) -> Result<(), String> {
        let mut err = vec![0i8; 256];
        let rc = unsafe { (self.fn_delete_slot)(kind, slot_idx as c_int, err.as_mut_ptr(), err.len() as c_int) };
        if rc == 0 {
            Ok(())
        } else {
            let msg = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned();
            Err(if msg.is_empty() { format!("slot delete error ({rc})") } else { msg })
        }
    }

    pub fn list_slots(&self, kind: i32) -> Vec<Option<String>> {
        let mut out = Vec::with_capacity(100);
        let mut buf = [0i8; 64];
        for i in 0..100 {
            let used = unsafe { (self.fn_slot_name)(kind, i as c_int, buf.as_mut_ptr(), buf.len() as c_int) };
            if used != 0 {
                let s = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned();
                out.push(Some(s));
            } else {
                out.push(None);
            }
        }
        out
    }
}

impl Drop for FirmwareInstance {
    fn drop(&mut self) {
        ACTIVE_PROC_FN.store(std::ptr::null_mut(), Ordering::SeqCst);
        unsafe { (self.fn_stop)() };
    }
}

pub const FLASH_SIZE: usize = 16 * 1024 * 1024;

/// Decodes Open Stomp's gzipped sparse flash image (`demo-flash.bin`) into a 16 MB buffer.
pub fn load_demo_flash_gz(path: &Path) -> Result<Vec<u8>, String> {
    let gz = std::fs::read(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let mut dec = GzDecoder::new(&gz[..]);
    let mut raw = Vec::new();
    dec.read_to_end(&mut raw).map_err(|e| format!("gzip decode failed: {e}"))?;
    if raw.len() < 4 || &raw[0..4] != b"OSDF" {
        return Err("invalid demo-flash.bin magic (expected OSDF)".to_string());
    }
    let mut flash = vec![0xFFu8; FLASH_SIZE];
    let mut i = 4usize;
    while i + 4100 <= raw.len() {
        let off = u32::from_le_bytes([raw[i], raw[i + 1], raw[i + 2], raw[i + 3]]) as usize;
        if off + 4096 <= FLASH_SIZE {
            flash[off..off + 4096].copy_from_slice(&raw[i + 4..i + 4100]);
        }
        i += 4100;
    }
    Ok(flash)
}

pub fn find_asset(rel: &str) -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p1 = dir.join(rel);
            if p1.exists() {
                return Some(p1);
            }
            // Walk up from target/release/ or target/debug/ to repo root
            for anc in dir.ancestors().take(4) {
                let p = anc.join(rel);
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    let cwd = PathBuf::from(rel);
    if cwd.exists() {
        return Some(cwd);
    }
    None
}
