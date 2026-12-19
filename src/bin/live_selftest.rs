#[path = "../asio.rs"]
mod asio;
#[path = "../fw.rs"]
mod fw;
#[allow(dead_code)]
#[path = "../slots_convert.rs"]
mod slots_convert;

use std::time::Duration;

fn make_test_wav_ir() -> Vec<u8> {
    // 48 kHz 16-bit mono WAV: simple decaying impulse (cab-like)
    let n = 1024usize;
    let mut pcm = Vec::with_capacity(n * 2);
    for i in 0..n {
        let env = (-(i as f64) / 120.0).exp();
        let s = if i == 4 { 0.8 } else if i > 4 { 0.25 * env * ((i as f64) * 0.37).sin() } else { 0.0 };
        let q = (s * 32767.0).clamp(-32768.0, 32767.0) as i16;
        pcm.extend_from_slice(&q.to_le_bytes());
    }
    let data_len = pcm.len() as u32;
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVE");
    w.extend_from_slice(b"fmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&48000u32.to_le_bytes());
    w.extend_from_slice(&(48000u32 * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    w.extend_from_slice(&pcm);
    w
}

fn main() {
    let dll_path = fw::find_asset("openstomp_fw.dll").expect("openstomp_fw.dll next to live-selftest.exe");
    let demo_path = fw::find_asset("assets/demo-flash.bin").expect("assets/demo-flash.bin");
    println!("   DLL: {}\n   Demo flash: {}", dll_path.display(), demo_path.display());
    let dll = dll_path.as_path();
    let flash = fw::load_demo_flash_gz(&demo_path).expect("load demo flash");

    println!("1) Booting Dual Stomp firmware DLL...");
    let inst = fw::FirmwareInstance::start(dll, fw::PedalModel::DualStomp, &flash, 0.76, 1.0, false)
        .expect("start DualStomp");

    println!("2) Opening Universal Audio Volt ASIO (Input 2 -> Output 1/2, 48 kHz)...");
    let st = asio::open(
        "Universal Audio Volt",
        std::ptr::null_mut(),
        1,
        0,
        1,
        48000.0,
        0,
        fw::fw_audio_trampoline,
        std::ptr::null_mut(),
    )
    .expect("open Volt ASIO");
    println!(
        "   Streaming at {:.0} Hz, block={}, in={}, out={}/{}, RT={:.2} ms",
        st.sample_rate,
        st.active_block,
        st.in_names.get(st.in_ch).map(|s| s.as_str()).unwrap_or("?"),
        st.out_names.get(st.out_l_ch).map(|s| s.as_str()).unwrap_or("?"),
        st.out_names.get(st.out_r_ch).map(|s| s.as_str()).unwrap_or("?"),
        st.roundtrip_ms()
    );

    // Let real-time ASIO drive the firmware through boot splash -> Home screen
    std::thread::sleep(Duration::from_millis(1300));
    let m1 = inst.meters();
    let st2 = asio::status();
    println!(
        "   Live Dual Stomp: callbacks={} fw_blocks={} real_cpu={:.2}% est_pedal={:.1}%",
        st2.callbacks, m1.blocks, m1.real_cpu_pct, m1.est_pedal_pct
    );
    assert!(st2.callbacks > 100, "ASIO callbacks did not advance");
    assert!(m1.blocks > 50, "firmware DSP blocks did not advance");

    // 3) Test WAV IR converter + live slot import while ASIO is streaming!
    println!("3) Testing live .wav IR conversion + slot import into slot 20...");
    let wav = make_test_wav_ir();
    let conv = slots_convert::convert_wav_ir_bytes(&wav, "Selftest Cab").expect("convert wav");
    println!("   Converted: {}", conv.summary);
    inst.import_slot(slots_convert::SLOT_KIND_IR, 19, &conv.image, true).expect("import slot 20");
    let slots = inst.list_slots(slots_convert::SLOT_KIND_IR);
    assert_eq!(slots[19].as_deref(), Some("Selftest Cab"), "slot 20 name mismatch");
    println!("   Slot 20 verified in live firmware!");

    // 4) Test hot-swapping Dual Stomp -> Tiny Stomp while keeping Volt ASIO open!
    println!("4) Hot-swapping Dual Stomp -> Tiny Stomp while Volt ASIO stays open...");
    asio::pause_cb(true);
    let snap_flash = inst.snapshot_flash();
    drop(inst);
    let inst_tiny = fw::FirmwareInstance::start(dll, fw::PedalModel::TinyStomp, &snap_flash, 0.76, 1.0, false)
        .expect("start TinyStomp");
    asio::pause_cb(false);
    std::thread::sleep(Duration::from_millis(1200));
    let m2 = inst_tiny.meters();
    let mut fb = vec![0u8; 320 * 240 * 4];
    inst_tiny.copy_fb_rgba(&mut fb);
    let non_black = fb.chunks_exact(4).filter(|p| p[0] > 0 || p[1] > 0 || p[2] > 0).count();
    println!(
        "   Live Tiny Stomp: fw_blocks={} real_cpu={:.2}% non_black_px={}",
        m2.blocks, m2.real_cpu_pct, non_black
    );
    assert!(m2.blocks > 50, "Tiny Stomp DSP blocks did not advance");
    assert!(non_black > 5000, "Tiny Stomp LCD framebuffer looks blank");

    asio::close();
    drop(inst_tiny);
    println!("ALL LIVE END-TO-END CHECKS PASSED!");
}
