#[path = "../asio.rs"]
mod asio;

use std::ffi::{c_float, c_int, c_void};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

static PEAK_BITS: AtomicU32 = AtomicU32::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

extern "C" fn silent_probe_cb(
    in_mono: *const c_float,
    out_l: *mut c_float,
    out_r: *mut c_float,
    frames: c_int,
    _user: *mut c_void,
) {
    let n = frames.max(0) as usize;
    let inp = unsafe { std::slice::from_raw_parts(in_mono, n) };
    let ol = unsafe { std::slice::from_raw_parts_mut(out_l, n) };
    let or = unsafe { std::slice::from_raw_parts_mut(out_r, n) };
    let mut pk = 0.0f32;
    for &s in inp {
        let a = s.abs();
        if a > pk {
            pk = a;
        }
    }
    let prev = f32::from_bits(PEAK_BITS.load(Ordering::Relaxed));
    if pk > prev {
        PEAK_BITS.store(pk.to_bits(), Ordering::Relaxed);
    }
    FRAMES.fetch_add(n as u64, Ordering::Relaxed);
    ol.fill(0.0);
    or.fill(0.0);
}

fn main() {
    let drivers = asio::list_drivers();
    println!("ASIO drivers ({}):", drivers.len());
    for d in &drivers {
        println!("  - {d}");
    }
    let volt = drivers
        .iter()
        .find(|d| d.to_lowercase().contains("volt"))
        .cloned()
        .unwrap_or_else(|| "Universal Audio Volt".to_string());
    println!("\nOpening '{volt}' (Input 2 [idx 1] -> Output 1/2 [idx 0,1], 48000 Hz)...");
    match asio::open(&volt, std::ptr::null_mut(), 1, 0, 1, 48000.0, 0, silent_probe_cb, std::ptr::null_mut()) {
        Ok(st) => {
            println!("Opened OK!");
            println!(
                "  Rate: {:.0} Hz | Block: {} (pref {}) | Latency: in={} out={} ({:.2} ms RT)",
                st.sample_rate,
                st.active_block,
                st.pref_block,
                st.in_latency,
                st.out_latency,
                st.roundtrip_ms()
            );
            println!("  Inputs ({}):", st.num_inputs);
            for (i, n) in st.in_names.iter().enumerate() {
                println!("    [{i}] {n}");
            }
            println!("  Outputs ({}):", st.num_outputs);
            for (i, n) in st.out_names.iter().enumerate() {
                println!("    [{i}] {n}");
            }
            std::thread::sleep(Duration::from_millis(500));
            let st2 = asio::status();
            let peak = f32::from_bits(PEAK_BITS.load(Ordering::Relaxed));
            let frames = FRAMES.load(Ordering::Relaxed);
            println!(
                "  After 500 ms: callbacks={} frames={} in2_peak={:.6} ({:.1} dBFS)",
                st2.callbacks,
                frames,
                peak,
                if peak > 1e-6 { 20.0 * peak.log10() } else { -120.0 }
            );
            asio::close();
            println!("Closed cleanly.");
        }
        Err(e) => {
            eprintln!("ERROR opening '{volt}': {e}");
            std::process::exit(1);
        }
    }
}
