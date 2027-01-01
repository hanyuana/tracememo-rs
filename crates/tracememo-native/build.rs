use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    // 1) 生成 64x64 窗口/任务栏 RGBA 图标数据供 ViewportBuilder::with_icon 使用
    let rgba64 = render_squircle_icon_rgba(64);
    fs::write(out_dir.join("window_icon_64.rgba"), &rgba64).expect("write rgba64");

    // 2) 生成多尺寸高清 .res 资源并直接交给 rust-lld 嵌入 Windows EXE 文件图标
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let sizes = [16u32, 32, 48, 128];
        let dibs: Vec<(u32, Vec<u8>)> = sizes
            .iter()
            .map(|&sz| {
                let rgba = render_squircle_icon_rgba(sz);
                (sz, encode_ico_dib(sz, &rgba))
            })
            .collect();
        let res_bytes = build_win32_res_file(&dibs);
        let res_path = out_dir.join("tracememo_app_icon.res");
        fs::write(&res_path, res_bytes).expect("write .res");
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    }
}

/// 4x4 超采样抗锯齿绘制 Apple Sonoma 风格翡翠渐变圆角图标 + 双气泡星芒徽标
fn render_squircle_icon_rgba(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let n = size as f32;
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0.0_f32; 4];
            for sy in 0..4 {
                for sx in 0..4 {
                    let u = (x as f32 + (sx as f32 + 0.5) * 0.25) / n * 2.0 - 1.0;
                    let v = (y as f32 + (sy as f32 + 0.5) * 0.25) / n * 2.0 - 1.0;
                    let sample = sample_icon(u, v);
                    for i in 0..4 {
                        acc[i] += sample[i];
                    }
                }
            }
            let idx = ((y * size + x) * 4) as usize;
            for i in 0..4 {
                out[idx + i] = (acc[i] / 16.0 * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn sample_icon(u: f32, v: f32) -> [f32; 4] {
    // 超椭圆 Squircle (|u|^4.5 + |v|^4.5 <= 0.90^4.5)
    let r_sq = (u.abs() / 0.91).powf(4.6) + (v.abs() / 0.91).powf(4.6);
    if r_sq > 1.0 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    // 顶部亮翡翠 (#14D982) 到底部深松绿 (#047857) 立体渐变 + 顶部柔光
    let t = ((v + 0.9) / 1.8).clamp(0.0, 1.0);
    let glow = (1.0 - ((u + 0.28).powi(2) + (v + 0.42).powi(2)).sqrt()).clamp(0.0, 1.0) * 0.16;
    let mut r = lerp(0.08, 0.02, t) + glow;
    let mut g = lerp(0.85, 0.52, t) + glow * 0.8;
    let mut b = lerp(0.51, 0.36, t) + glow * 0.6;

    // 内部白色主对话气泡 + 左下小角标
    let d_main = ((u + 0.08) / 0.44).powi(2) + ((v + 0.04) / 0.36).powi(2);
    let tail = u < -0.14 && u > -0.44 && v > 0.12 && v < 0.39 && (u + v) < 0.08;
    if d_main <= 1.0 || tail {
        return [1.0, 1.0, 1.0, 1.0];
    }

    // 右下叠层半透明记忆副气泡
    let d_sub = ((u - 0.24) / 0.31).powi(2) + ((v - 0.18) / 0.25).powi(2);
    if d_sub <= 1.0 {
        r = lerp(r, 0.84, 0.86);
        g = lerp(g, 0.99, 0.86);
        b = lerp(b, 0.92, 0.86);
    }

    // 右上四角星芒 AI 记忆点缀
    let su = (u - 0.42).abs();
    let sv = (v + 0.40).abs();
    if su.powf(0.62) + sv.powf(0.62) <= 0.30_f32.powf(0.62) {
        return [1.0, 0.98, 0.82, 1.0];
    }

    [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), 1.0]
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn encode_ico_dib(size: u32, rgba: &[u8]) -> Vec<u8> {
    let and_row_bytes = ((size + 31) / 32 * 4) as usize;
    let xor_len = (size * size * 4) as usize;
    let and_len = and_row_bytes * size as usize;
    let mut dib = Vec::with_capacity(40 + xor_len + and_len);

    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression (BI_RGB)
    dib.extend_from_slice(&(xor_len as u32).to_le_bytes());
    dib.extend_from_slice(&[0u8; 16]);

    // Bottom-up BGRA pixels
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            dib.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    // AND mask (alpha == 0 -> bit 1)
    for y in (0..size).rev() {
        let mut row = vec![0u8; and_row_bytes];
        for x in 0..size {
            let a = rgba[((y * size + x) * 4 + 3) as usize];
            if a < 16 {
                row[(x / 8) as usize] |= 0x80 >> (x % 8);
            }
        }
        dib.extend_from_slice(&row);
    }
    dib
}

fn build_win32_res_file(dibs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut res = Vec::new();
    // 32-byte null preamble required by Win32 .res format
    res.extend_from_slice(&0u32.to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes());
    res.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00]);
    res.extend_from_slice(&[0u8; 16]);

    // RT_ICON = 3, IDs 1..=N
    for (idx, (_sz, dib)) in dibs.iter().enumerate() {
        append_res_record(&mut res, 3, (idx + 1) as u16, dib);
    }

    // RT_GROUP_ICON = 14, ID = 1 (GRPICONDIR + GRPICONDIRENTRY * N)
    let mut grp = Vec::with_capacity(6 + dibs.len() * 14);
    grp.extend_from_slice(&0u16.to_le_bytes());
    grp.extend_from_slice(&1u16.to_le_bytes());
    grp.extend_from_slice(&(dibs.len() as u16).to_le_bytes());
    for (idx, (sz, dib)) in dibs.iter().enumerate() {
        let b_sz = if *sz >= 256 { 0u8 } else { *sz as u8 };
        grp.push(b_sz);
        grp.push(b_sz);
        grp.push(0);
        grp.push(0);
        grp.extend_from_slice(&1u16.to_le_bytes());
        grp.extend_from_slice(&32u16.to_le_bytes());
        grp.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        grp.extend_from_slice(&((idx + 1) as u16).to_le_bytes());
    }
    append_res_record(&mut res, 14, 1, &grp);
    res
}

fn append_res_record(buf: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    let hdr_size = 32u32;
    buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
    buf.extend_from_slice(&hdr_size.to_le_bytes());
    buf.extend_from_slice(&[0xFF, 0xFF]);
    buf.extend_from_slice(&res_type.to_le_bytes());
    buf.extend_from_slice(&[0xFF, 0xFF]);
    buf.extend_from_slice(&res_id.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    buf.extend_from_slice(&0x1030u16.to_le_bytes()); // MemoryFlags
    buf.extend_from_slice(&0x0409u16.to_le_bytes()); // LanguageId
    buf.extend_from_slice(&0u32.to_le_bytes()); // Version
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    buf.extend_from_slice(data);
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}
