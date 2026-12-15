#![allow(dead_code)]
use std::ffi::{c_char, c_double, c_float, c_int, c_long, c_void, CStr, CString};

pub type AudioCallback =
    extern "C" fn(in_mono: *const c_float, out_l: *mut c_float, out_r: *mut c_float, frames: c_int, user: *mut c_void);

#[repr(C)]
#[derive(Clone, Debug)]
pub struct RawAsioStatus {
    pub num_inputs: c_int,
    pub num_outputs: c_int,
    pub sample_rate: c_double,
    pub min_block: c_long,
    pub max_block: c_long,
    pub pref_block: c_long,
    pub granularity: c_long,
    pub active_block: c_long,
    pub in_latency: c_long,
    pub out_latency: c_long,
    pub in_ch: c_int,
    pub out_l_ch: c_int,
    pub out_r_ch: c_int,
    pub streaming: c_int,
    pub callbacks: u64,
    pub reset_requests: u32,
    pub driver_name: [c_char; 64],
}

impl Default for RawAsioStatus {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

extern "C" {
    fn os_asio_list_drivers(buf: *mut c_char, cap: c_int) -> c_int;
    fn os_asio_open(
        driver_name: *const c_char,
        hwnd: *mut c_void,
        in_ch: c_int,
        out_l_ch: c_int,
        out_r_ch: c_int,
        sample_rate: c_double,
        req_block: c_long,
        cb: Option<AudioCallback>,
        user: *mut c_void,
        err_buf: *mut c_char,
        err_cap: c_int,
    ) -> c_int;
    fn os_asio_close();
    fn os_asio_pause_cb(pause: c_int);
    fn os_asio_set_cb(cb: Option<AudioCallback>, user: *mut c_void);
    fn os_asio_set_input_gain(linear_gain: c_float);
    fn os_asio_set_mute(mute: c_int);
    fn os_asio_set_dry_bypass(dry_bypass: c_int);
    fn os_asio_control_panel();
    fn os_asio_get_status(out: *mut RawAsioStatus);
    fn os_asio_get_channel_name(is_input: c_int, ch: c_int, buf: *mut c_char, cap: c_int) -> c_int;
    fn os_asio_reset_requests() -> u32;
}

#[derive(Clone, Debug, Default)]
pub struct AsioStatus {
    pub driver_name: String,
    pub num_inputs: usize,
    pub num_outputs: usize,
    pub sample_rate: f64,
    pub active_block: i64,
    pub pref_block: i64,
    pub in_latency: i64,
    pub out_latency: i64,
    pub in_ch: usize,
    pub out_l_ch: usize,
    pub out_r_ch: usize,
    pub streaming: bool,
    pub callbacks: u64,
    pub reset_requests: u32,
    pub in_names: Vec<String>,
    pub out_names: Vec<String>,
}

impl AsioStatus {
    pub fn roundtrip_ms(&self) -> f64 {
        if self.sample_rate <= 0.0 {
            return 0.0;
        }
        (self.in_latency + self.out_latency) as f64 * 1000.0 / self.sample_rate
    }
}

pub fn list_drivers() -> Vec<String> {
    let mut buf = vec![0i8; 4096];
    let n = unsafe { os_asio_list_drivers(buf.as_mut_ptr(), buf.len() as c_int) };
    if n <= 0 {
        return Vec::new();
    }
    let s = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy();
    s.lines().filter(|l| !l.is_empty()).map(|l| l.to_string()).collect()
}

pub fn open(
    driver_name: &str,
    hwnd: *mut c_void,
    in_ch: usize,
    out_l_ch: usize,
    out_r_ch: usize,
    sample_rate: f64,
    req_block: i64,
    cb: AudioCallback,
    user: *mut c_void,
) -> Result<AsioStatus, String> {
    let c_drv = CString::new(driver_name).map_err(|_| "invalid driver name".to_string())?;
    let mut err_buf = vec![0i8; 512];
    let rc = unsafe {
        os_asio_open(
            c_drv.as_ptr(),
            hwnd,
            in_ch as c_int,
            out_l_ch as c_int,
            out_r_ch as c_int,
            sample_rate,
            req_block as c_long,
            Some(cb),
            user,
            err_buf.as_mut_ptr(),
            err_buf.len() as c_int,
        )
    };
    if rc != 0 {
        let msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }.to_string_lossy().into_owned();
        return Err(if msg.is_empty() { format!("ASIO open failed ({rc})") } else { msg });
    }
    Ok(status())
}

pub fn close() {
    unsafe { os_asio_close() };
}

pub fn pause_cb(pause: bool) {
    unsafe { os_asio_pause_cb(if pause { 1 } else { 0 }) };
}

pub fn set_cb(cb: AudioCallback, user: *mut c_void) {
    unsafe { os_asio_set_cb(Some(cb), user) };
}

pub fn set_input_gain_db(db: f32) {
    let lin = 10.0f32.powf(db / 20.0);
    unsafe { os_asio_set_input_gain(lin) };
}

pub fn set_mute(mute: bool) {
    unsafe { os_asio_set_mute(if mute { 1 } else { 0 }) };
}

pub fn set_dry_bypass(bypass: bool) {
    unsafe { os_asio_set_dry_bypass(if bypass { 1 } else { 0 }) };
}

pub fn control_panel() {
    unsafe { os_asio_control_panel() };
}

pub fn poll_reset_requests() -> u32 {
    unsafe { os_asio_reset_requests() }
}

pub fn status() -> AsioStatus {
    let mut raw = RawAsioStatus::default();
    unsafe { os_asio_get_status(&mut raw) };
    let drv = unsafe { CStr::from_ptr(raw.driver_name.as_ptr()) }.to_string_lossy().into_owned();
    let num_in = raw.num_inputs.max(0) as usize;
    let num_out = raw.num_outputs.max(0) as usize;
    let mut in_names = Vec::with_capacity(num_in);
    let mut out_names = Vec::with_capacity(num_out);
    let mut nbuf = [0i8; 64];
    for i in 0..num_in {
        let ok = unsafe { os_asio_get_channel_name(1, i as c_int, nbuf.as_mut_ptr(), nbuf.len() as c_int) };
        if ok == 0 {
            in_names.push(unsafe { CStr::from_ptr(nbuf.as_ptr()) }.to_string_lossy().into_owned());
        } else {
            in_names.push(format!("Input {}", i + 1));
        }
    }
    for i in 0..num_out {
        let ok = unsafe { os_asio_get_channel_name(0, i as c_int, nbuf.as_mut_ptr(), nbuf.len() as c_int) };
        if ok == 0 {
            out_names.push(unsafe { CStr::from_ptr(nbuf.as_ptr()) }.to_string_lossy().into_owned());
        } else {
            out_names.push(format!("Output {}", i + 1));
        }
    }
    AsioStatus {
        driver_name: drv,
        num_inputs: num_in,
        num_outputs: num_out,
        sample_rate: raw.sample_rate,
        active_block: raw.active_block as i64,
        pref_block: raw.pref_block as i64,
        in_latency: raw.in_latency as i64,
        out_latency: raw.out_latency as i64,
        in_ch: raw.in_ch.max(0) as usize,
        out_l_ch: raw.out_l_ch.max(0) as usize,
        out_r_ch: raw.out_r_ch.max(0) as usize,
        streaming: raw.streaming != 0,
        callbacks: raw.callbacks,
        reset_requests: raw.reset_requests,
        in_names,
        out_names,
    }
}
