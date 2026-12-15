//! Native Rust converters for Open Stomp NAM A2-Lite models (.nam) and cab IRs (.wav)
//! into the firmware's OSSB flash slot format (matching tools/nam2os.py and tools/ir2os.py).

use serde_json::Value;

pub const SLOT_KIND_NAM: i32 = 1;
pub const SLOT_KIND_IR: i32 = 2;
const SLOT_MAGIC: &[u8; 4] = b"OSSB";
const IR_MAX: usize = 4096;
const FS: f64 = 48000.0;
const FADE: usize = 240;

pub fn wrap_slot_image(kind: i32, payload: &[u8], name: &str, loudness: f32) -> Vec<u8> {
    let crc = crc32fast::hash(payload);
    let mut out = Vec::with_capacity(72 + payload.len());
    out.extend_from_slice(SLOT_MAGIC);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(kind as u32).to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&loudness.to_le_bytes());
    let mut name_buf = [0u8; 48];
    let mut idx = 0usize;
    for ch in name.chars() {
        if idx >= 47 {
            break;
        }
        let b = if ch.is_ascii() && (ch as u32) >= 0x20 && (ch as u32) < 0x7F {
            ch as u8
        } else {
            b'?'
        };
        name_buf[idx] = b;
        idx += 1;
    }
    out.extend_from_slice(&name_buf);
    debug_assert_eq!(out.len(), 72);
    out.extend_from_slice(payload);
    out
}

pub struct ConvertedSlot {
    pub image: Vec<u8>,
    pub name: String,
    pub summary: String,
}

fn per_layer_u32(v: Option<&Value>, n: usize, default: u32) -> Result<Vec<u32>, String> {
    match v {
        None | Some(Value::Null) => Ok(vec![default; n]),
        Some(Value::Number(num)) => {
            let x = num.as_u64().ok_or("invalid integer parameter")? as u32;
            Ok(vec![x; n])
        }
        Some(Value::Array(arr)) => {
            if arr.len() != n {
                return Err(format!("per-layer array length {} != {n}", arr.len()));
            }
            arr.iter()
                .map(|x| x.as_u64().map(|u| u as u32).ok_or_else(|| "invalid integer in array".to_string()))
                .collect()
        }
        _ => Err("unexpected parameter type".to_string()),
    }
}

fn pick_lite_wavenet(root: &Value) -> Result<&Value, String> {
    let arch = root.get("architecture").and_then(|v| v.as_str()).unwrap_or("");
    if arch == "WaveNet" {
        return Ok(root);
    }
    if arch != "SlimmableContainer" {
        return Err(format!(
            "Unsupported NAM architecture '{arch}'. Open Stomp runs NAM A2-Lite WaveNet or SlimmableContainer models."
        ));
    }
    let subs = root
        .get("config")
        .and_then(|c| c.get("submodels"))
        .and_then(|s| s.as_array())
        .ok_or("SlimmableContainer missing config.submodels")?;
    let mut best: Option<(&Value, usize)> = None;
    for s in subs {
        if let Some(m) = s.get("model") {
            if m.get("architecture").and_then(|v| v.as_str()) == Some("WaveNet") {
                let wlen = m.get("weights").and_then(|w| w.as_array()).map(|a| a.len()).unwrap_or(usize::MAX);
                if best.map(|(_, bl)| wlen < bl).unwrap_or(true) {
                    best = Some((m, wlen));
                }
            }
        }
    }
    best.map(|(m, _)| m).ok_or_else(|| "SlimmableContainer has no WaveNet submodel".to_string())
}

pub fn convert_nam_bytes(data: &[u8], fallback_name: &str) -> Result<ConvertedSlot, String> {
    let root: Value = serde_json::from_slice(data).map_err(|e| format!("Invalid .nam JSON: {e}"))?;
    let m = pick_lite_wavenet(&root)?;
    let cfg = m.get("config").ok_or("missing config")?;
    let layers = cfg.get("layers").and_then(|v| v.as_array()).ok_or("missing config.layers")?;
    if layers.len() != 1 {
        return Err(format!(
            "This model has {} layer arrays (likely Standard/Feather NAM). Open Stomp requires an A2-Lite model (1 layer array).",
            layers.len()
        ));
    }
    if let Some(h) = cfg.get("head") {
        if !h.is_null() && !h.as_object().map(|o| o.is_empty()).unwrap_or(false) {
            return Err("Post-stack head is not supported by Open Stomp A2-Lite".to_string());
        }
    }
    if cfg.get("condition_dsp").map(|v| !v.is_null()).unwrap_or(false) {
        return Err("condition_dsp is not supported by Open Stomp A2-Lite".to_string());
    }

    let la = &layers[0];
    let c = la.get("channels").and_then(|v| v.as_u64()).ok_or("missing channels")? as usize;
    let in_sz = la.get("input_size").and_then(|v| v.as_u64()).unwrap_or(0);
    let cond_sz = la.get("condition_size").and_then(|v| v.as_u64()).unwrap_or(0);
    if in_sz != 1 || cond_sz != 1 {
        return Err("input_size and condition_size must be 1".to_string());
    }
    let bottleneck = la.get("bottleneck").and_then(|v| v.as_u64()).unwrap_or(c as u64) as usize;
    if bottleneck != c {
        return Err(format!("bottleneck ({bottleneck}) != channels ({c})"));
    }
    let layer1x1_active = la
        .get("layer1x1")
        .and_then(|v| v.get("active"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if !layer1x1_active {
        return Err("layer1x1 must be active".to_string());
    }
    let head1x1_active = la
        .get("head1x1")
        .and_then(|v| v.get("active"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if head1x1_active {
        return Err("head1x1 is not supported by Open Stomp A2-Lite".to_string());
    }
    if la.get("groups_input").and_then(|v| v.as_u64()).unwrap_or(1) != 1
        || la.get("groups_input_mixin").and_then(|v| v.as_u64()).unwrap_or(1) != 1
    {
        return Err("grouped convolutions are not supported".to_string());
    }
    if let Some(obj) = la.as_object() {
        for (k, v) in obj {
            if k.ends_with("_film") && v.get("active").and_then(|a| a.as_bool()).unwrap_or(false) {
                return Err("FiLM layers are not supported".to_string());
            }
        }
    }

    let dil_arr = la.get("dilations").and_then(|v| v.as_array()).ok_or("missing dilations")?;
    let l_count = dil_arr.len();
    let dilations: Vec<u32> = dil_arr
        .iter()
        .map(|v| v.as_u64().map(|u| u as u32).ok_or_else(|| "invalid dilation".to_string()))
        .collect::<Result<_, _>>()?;
    let kernels = per_layer_u32(la.get("kernel_sizes").or_else(|| la.get("kernel_size")), l_count, 3)?;

    // Check gating
    if let Some(gm) = la.get("gating_mode") {
        let bad = match gm {
            Value::String(s) => s != "none",
            Value::Array(arr) => arr.iter().any(|x| x.as_str() != Some("none")),
            _ => false,
        };
        if bad {
            return Err("Gated WaveNet layers are not supported by Open Stomp A2-Lite".to_string());
        }
    } else if la.get("gated").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err("Gated WaveNet layers are not supported by Open Stomp A2-Lite".to_string());
    }

    // Activations (LeakyReLU or ReLU)
    let act_val = la.get("activation").ok_or("missing activation")?;
    let act_list: Vec<&Value> = match act_val {
        Value::Array(arr) => {
            if arr.len() != l_count {
                return Err("activation array length mismatch".to_string());
            }
            arr.iter().collect()
        }
        other => vec![other; l_count],
    };
    let mut slopes = Vec::with_capacity(l_count);
    for a in act_list {
        match a {
            Value::String(s) if s == "LeakyReLU" => slopes.push(0.01f32),
            Value::String(s) if s == "ReLU" => slopes.push(0.0f32),
            Value::Object(obj) => {
                let t = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if t == "LeakyReLU" {
                    slopes.push(obj.get("negative_slope").and_then(|v| v.as_f64()).unwrap_or(0.01) as f32);
                } else if t == "ReLU" {
                    slopes.push(0.0f32);
                } else {
                    return Err(format!("Unsupported activation '{t}' (Open Stomp supports LeakyReLU/ReLU)"));
                }
            }
            _ => return Err("Unsupported activation (Open Stomp supports LeakyReLU/ReLU)".to_string()),
        }
    }

    let (head_out, head_k, head_bias) = if let Some(h) = la.get("head").and_then(|v| v.as_object()) {
        if h.get("head_dilation").and_then(|v| v.as_u64()).unwrap_or(1) != 1 {
            return Err("head_dilation != 1 is not supported".to_string());
        }
        (
            h.get("out_channels").and_then(|v| v.as_u64()).unwrap_or(0),
            h.get("kernel_size").and_then(|v| v.as_u64()).unwrap_or(1) as usize,
            h.get("bias").and_then(|v| v.as_bool()).unwrap_or(false),
        )
    } else {
        (
            la.get("head_size").and_then(|v| v.as_u64()).unwrap_or(0),
            1usize,
            la.get("head_bias").and_then(|v| v.as_bool()).unwrap_or(false),
        )
    };
    if head_out != 1 {
        return Err(format!("Head must have 1 output channel (got {head_out})"));
    }

    let w_arr = m.get("weights").and_then(|v| v.as_array()).ok_or("missing weights array")?;
    let weights: Vec<f32> = w_arr
        .iter()
        .map(|v| v.as_f64().map(|f| f as f32).ok_or_else(|| "non-numeric weight".to_string()))
        .collect::<Result<_, _>>()?;
    let mut pos = 0usize;

    let mut take = |n: usize| -> Result<&[f32], String> {
        if pos + n > weights.len() {
            return Err("NAM weights array is shorter than config requires".to_string());
        }
        let s = &weights[pos..pos + n];
        pos += n;
        Ok(s)
    };

    let mut conv = |cout: usize, cin: usize, k: usize, bias: bool| -> Result<(Vec<f32>, Vec<f32>), String> {
        let src = take(cout * cin * k)?;
        let mut out = vec![0.0f32; k * cout * cin];
        let mut idx = 0usize;
        for o in 0..cout {
            for i in 0..cin {
                for t in 0..k {
                    out[(t * cout + o) * cin + i] = src[idx];
                    idx += 1;
                }
            }
        }
        let b = if bias { take(cout)?.to_vec() } else { vec![0.0f32; cout] };
        Ok((out, b))
    };

    let mut blob_w: Vec<f32> = Vec::with_capacity(weights.len());
    let (rech, _) = conv(c, 1, 1, false)?;
    blob_w.extend_from_slice(&rech);
    for &k in &kernels {
        let (cw, cb) = conv(c, c, k as usize, true)?;
        let (mw, _) = conv(c, 1, 1, false)?;
        let (lw, lb) = conv(c, c, 1, true)?;
        blob_w.extend_from_slice(&cw);
        blob_w.extend_from_slice(&cb);
        blob_w.extend_from_slice(&mw);
        blob_w.extend_from_slice(&lw);
        blob_w.extend_from_slice(&lb);
    }
    let (hw, hb) = conv(1, c, head_k, head_bias)?;
    blob_w.extend_from_slice(&hw);
    blob_w.extend_from_slice(&hb);
    let head_scale = take(1)?[0];
    if pos != weights.len() {
        return Err(format!("NAM weight count mismatch (consumed {pos} of {})", weights.len()));
    }

    let sr = m
        .get("sample_rate")
        .or_else(|| root.get("sample_rate"))
        .and_then(|v| v.as_f64())
        .unwrap_or(48000.0) as f32;
    let display_name = root
        .get("metadata")
        .and_then(|md| md.get("name"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback_name)
        .trim()
        .to_string();
    let loudness = root
        .get("metadata")
        .and_then(|md| md.get("loudness"))
        .and_then(|v| v.as_f64())
        .unwrap_or(-18.0) as f32;

    // Build OSNM payload
    let mut payload = Vec::with_capacity(60 + l_count * 12 + blob_w.len() * 4);
    payload.extend_from_slice(b"OSNM");
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.extend_from_slice(&(c as u32).to_le_bytes());
    payload.extend_from_slice(&(l_count as u32).to_le_bytes());
    payload.extend_from_slice(&(head_k as u32).to_le_bytes());
    payload.extend_from_slice(&head_scale.to_le_bytes());
    payload.extend_from_slice(&sr.to_le_bytes());
    let mut short_name = [0u8; 32];
    for (i, ch) in display_name.chars().take(31).enumerate() {
        short_name[i] = if ch.is_ascii() { ch as u8 } else { b'?' };
    }
    payload.extend_from_slice(&short_name);
    for i in 0..l_count {
        payload.extend_from_slice(&kernels[i].to_le_bytes());
        payload.extend_from_slice(&dilations[i].to_le_bytes());
        payload.extend_from_slice(&slopes[i].to_le_bytes());
    }
    for w in &blob_w {
        payload.extend_from_slice(&w.to_le_bytes());
    }

    if payload.len() + 72 > 0x4000 {
        return Err(format!(
            "Converted NAM model is too large for an Open Stomp slot ({} B > 16312 B; C={c}, L={l_count}).",
            payload.len()
        ));
    }

    let image = wrap_slot_image(SLOT_KIND_NAM, &payload, &display_name, loudness);
    let summary = format!("NAM A2-Lite (C={c}, L={l_count}, {} weights, {:.1} dB)", blob_w.len(), loudness);
    Ok(ConvertedSlot {
        image,
        name: display_name,
        summary,
    })
}

fn read_wav_mono(data: &[u8]) -> Result<(Vec<f64>, u32), String> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err("Not a valid RIFF/WAVE file".to_string());
    }
    let mut pos = 12usize;
    let mut fmt: Option<&[u8]> = None;
    let mut raw: Option<&[u8]> = None;
    while pos + 8 <= data.len() {
        let cid = &data[pos..pos + 4];
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]) as usize;
        let end = (pos + 8 + size).min(data.len());
        let body = &data[pos + 8..end];
        if cid == b"fmt " {
            fmt = Some(body);
        } else if cid == b"data" {
            raw = Some(body);
        }
        pos += 8 + size + (size & 1);
    }
    let fmt = fmt.ok_or("WAV missing fmt chunk")?;
    let raw = raw.ok_or("WAV missing data chunk")?;
    if fmt.len() < 16 {
        return Err("WAV fmt chunk too short".to_string());
    }
    let mut tag = u16::from_le_bytes([fmt[0], fmt[1]]);
    let ch = u16::from_le_bytes([fmt[2], fmt[3]]) as usize;
    let sr = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    let align = u16::from_le_bytes([fmt[12], fmt[13]]) as usize;
    let bits = u16::from_le_bytes([fmt[14], fmt[15]]) as usize;
    if tag == 0xFFFE && fmt.len() >= 26 {
        tag = u16::from_le_bytes([fmt[24], fmt[25]]);
    }
    let w = bits / 8;
    if ch < 1 || w == 0 || align < ch * w {
        return Err("Invalid WAV channel/alignment header".to_string());
    }
    let n = raw.len() / align;
    if n == 0 {
        return Err("WAV file contains no audio samples".to_string());
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let b = &raw[i * align..i * align + w];
        let v: f64 = match (tag, bits) {
            (1, 8) => (b[0] as f64 - 128.0) / 128.0,
            (1, 16) => i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0,
            (1, 24) => {
                let raw24 = (b[0] as i32) | ((b[1] as i32) << 8) | ((b[2] as i32) << 16);
                let signed = if (raw24 & 0x80_0000) != 0 { raw24 | !0xFF_FFFF } else { raw24 };
                signed as f64 / 8_388_608.0
            }
            (1, 32) => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64 / 2_147_483_648.0,
            (3, 32) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            (3, 64) => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
            _ => return Err(format!("Unsupported WAV format (tag={tag}, {bits}-bit)")),
        };
        out.push(v);
    }
    Ok((out, sr))
}

fn resample_blackman(x: &[f64], sr_in: u32) -> Vec<f64> {
    if sr_in == 48000 || sr_in == 0 {
        return x.to_vec();
    }
    let ratio = FS / (sr_in as f64);
    let cutoff = ratio.min(1.0);
    let n_out = ((x.len() as f64 * ratio).ceil() as usize).min(IR_MAX + 1);
    let width = 32.0 / cutoff;
    let w_int = width as isize;
    let mut y = Vec::with_capacity(n_out);
    for j in 0..n_out {
        let t = j as f64 / ratio;
        let c = t.floor() as isize;
        let mut acc = 0.0f64;
        for k in (c - w_int + 1)..=(c + w_int) {
            if k >= 0 && (k as usize) < x.len() {
                let d = t - k as f64;
                if d.abs() >= width {
                    continue;
                }
                let s = if d == 0.0 {
                    cutoff
                } else {
                    let arg = std::f64::consts::PI * cutoff * d;
                    cutoff * arg.sin() / arg
                };
                let win = 0.42
                    + 0.5 * (std::f64::consts::PI * d / width).cos()
                    + 0.08 * (2.0 * std::f64::consts::PI * d / width).cos();
                acc += x[k as usize] * s * win;
            }
        }
        y.push(acc);
    }
    y
}

fn band_gain_db(h: &[f64]) -> f64 {
    let lo = 60.0f64;
    let hi = 6000.0f64;
    let points = 96usize;
    let mut total = 0.0f64;
    for i in 0..points {
        let f = lo * (hi / lo).powf(i as f64 / (points - 1) as f64);
        let w = -2.0 * std::f64::consts::PI * f / FS;
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (k, &v) in h.iter().enumerate() {
            let ang = w * k as f64;
            re += v * ang.cos();
            im += v * ang.sin();
        }
        total += re * re + im * im;
    }
    10.0 * (total / points as f64 + 1e-30).log10()
}

pub fn convert_wav_ir_bytes(data: &[u8], display_name: &str) -> Result<ConvertedSlot, String> {
    let (x, sr_in) = read_wav_mono(data)?;
    let mut h = resample_blackman(&x, sr_in);
    let peak = h.iter().fold(0.0f64, |m, &v| m.max(v.abs()));
    let onset = h.iter().position(|&v| v.abs() >= peak * 0.01).unwrap_or(0);
    let skip = onset.saturating_sub(2);
    if skip > 0 && skip < h.len() {
        h.drain(0..skip);
    }
    if h.len() > IR_MAX {
        h.truncate(IR_MAX);
        for i in 0..FADE {
            h[IR_MAX - FADE + i] *= 0.5 * (1.0 + (std::f64::consts::PI * (i + 1) as f64 / FADE as f64).cos());
        }
    }
    while h.len() > 1 && h.last() == Some(&0.0) {
        h.pop();
    }
    let g = band_gain_db(&h);
    if g < -120.0 {
        return Err("IR WAV file is silent".to_string());
    }
    let scale = 10.0f64.powf(-g / 20.0);
    let mut payload = Vec::with_capacity(16 + h.len() * 4);
    payload.extend_from_slice(b"OSIR");
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.extend_from_slice(&(h.len() as u32).to_le_bytes());
    payload.extend_from_slice(&(FS as f32).to_le_bytes());
    for &v in &h {
        payload.extend_from_slice(&((v * scale) as f32).to_le_bytes());
    }
    let name = display_name.trim().to_string();
    let image = wrap_slot_image(SLOT_KIND_IR, &payload, &name, 0.0);
    let ms = h.len() as f64 / FS * 1000.0;
    let summary = format!("IR ({sr_in} Hz -> 48 kHz, {} samples / {ms:.1} ms, norm {:+.1} dB)", h.len(), -g);
    Ok(ConvertedSlot { image, name, summary })
}
