//! 表示変換（AgX / Standard / Khronos PBR Neutral など）と画像の保存

use crate::scene::Settings;
use anyhow::Result;
use std::path::Path;

fn srgb_oetf(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

fn mat3_mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    // m は列ごと（GLSL の mat3 と同じ並び）
    [
        m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2],
        m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2],
        m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2],
    ]
}

/// AgX（Troy Sobotka の AgX を多項式で近似したもの）。出力はディスプレイ値（sRGB エンコード済み）
fn agx(rgb: [f32; 3], punchy: bool) -> [f32; 3] {
    const AGX: [[f32; 3]; 3] = [
        [0.842479062253094, 0.0423282422610123, 0.0423756549057051],
        [0.0784335999999992, 0.878468636469772, 0.0784336],
        [0.0792237451477643, 0.0791661274605434, 0.879142973793104],
    ];
    const AGX_INV: [[f32; 3]; 3] = [
        [1.19687900512017, -0.0528968517574562, -0.0529716355144438],
        [-0.0980208811401368, 1.15190312990417, -0.0980434501171241],
        [-0.0990297440797205, -0.0989611768448433, 1.15107367264116],
    ];
    const MIN_EV: f32 = -12.47393;
    const MAX_EV: f32 = 4.026069;
    let v = mat3_mul(&AGX, [rgb[0].max(1e-10), rgb[1].max(1e-10), rgb[2].max(1e-10)]);
    let curve = |x: f32| {
        let x = ((x.log2().clamp(MIN_EV, MAX_EV)) - MIN_EV) / (MAX_EV - MIN_EV);
        let x2 = x * x;
        let x4 = x2 * x2;
        15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232
    };
    let mut c = [curve(v[0]), curve(v[1]), curve(v[2])];
    if punchy {
        // Punchy ルック: 彩度とコントラストを少し上げる
        let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        for x in c.iter_mut() {
            *x = (luma + 1.4 * (*x - luma)).max(0.0).powf(1.35);
        }
    }
    let lin = mat3_mul(&AGX_INV, c);
    // AGX_INV の後は「ガンマ 2.2 でエンコードされた値」なので、そのままディスプレイ値として使う
    [lin[0].clamp(0.0, 1.0), lin[1].clamp(0.0, 1.0), lin[2].clamp(0.0, 1.0)]
}

/// Khronos PBR Neutral トーンマッパー
fn pbr_neutral(c: [f32; 3]) -> [f32; 3] {
    let start = 0.8 - 0.04;
    let desat = 0.15;
    let x = c[0].min(c[1]).min(c[2]);
    let offset = if x < 0.08 { x - 6.25 * x * x } else { 0.04 };
    let mut c = [c[0] - offset, c[1] - offset, c[2] - offset];
    let peak = c[0].max(c[1]).max(c[2]);
    if peak >= start {
        let d = 1.0 - start;
        let np = 1.0 - d * d / (peak + d - start);
        for v in c.iter_mut() {
            *v *= np / peak;
        }
        let g = 1.0 - 1.0 / (desat * (peak - np) + 1.0);
        for v in c.iter_mut() {
            *v = *v * (1.0 - g) + np * g;
        }
    }
    [srgb_oetf(c[0]), srgb_oetf(c[1]), srgb_oetf(c[2])]
}

// ----------------------------------------------------------------------------
// Blender 同梱の AgX LUT（あれば Blender とまったく同じ AgX になる）
// ----------------------------------------------------------------------------
pub struct Lut3d {
    n: usize,
    data: Vec<[f32; 3]>,
}

impl Lut3d {
    pub fn load(path: &Path) -> Option<Lut3d> {
        let text = std::fs::read_to_string(path).ok()?;
        let mut n = 0;
        let mut data = Vec::new();
        for line in text.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') || l.starts_with("TITLE") || l.starts_with("DOMAIN") {
                continue;
            }
            if let Some(v) = l.strip_prefix("LUT_3D_SIZE") {
                n = v.trim().parse().ok()?;
                continue;
            }
            let v: Vec<f32> = l.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            if v.len() == 3 {
                data.push([v[0], v[1], v[2]]);
            }
        }
        if n < 2 || data.len() != n * n * n {
            return None;
        }
        Some(Lut3d { n, data })
    }

    fn at(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        // .cube は R が最も速く変わる
        self.data[r + self.n * (g + self.n * b)]
    }

    /// 四面体補間
    pub fn sample(&self, c: [f32; 3]) -> [f32; 3] {
        let m = (self.n - 1) as f32;
        let f = c.map(|v| v.clamp(0.0, 1.0) * m);
        let i = f.map(|v| (v.floor() as usize).min(self.n - 2));
        let d = [f[0] - i[0] as f32, f[1] - i[1] as f32, f[2] - i[2] as f32];
        let p = |a: usize, b: usize, c: usize| self.at(i[0] + a, i[1] + b, i[2] + c);
        let c000 = p(0, 0, 0);
        let c111 = p(1, 1, 1);
        let (fx, fy, fz) = (d[0], d[1], d[2]);
        let mut out = [0f32; 3];
        let (a, b, w0, w1, w2, w3);
        if fx > fy {
            if fy > fz {
                a = p(1, 0, 0); b = p(1, 1, 0); w0 = 1.0 - fx; w1 = fx - fy; w2 = fy - fz; w3 = fz;
            } else if fx > fz {
                a = p(1, 0, 0); b = p(1, 0, 1); w0 = 1.0 - fx; w1 = fx - fz; w2 = fz - fy; w3 = fy;
            } else {
                a = p(0, 0, 1); b = p(1, 0, 1); w0 = 1.0 - fz; w1 = fz - fx; w2 = fx - fy; w3 = fy;
            }
        } else if fz > fy {
            a = p(0, 0, 1); b = p(0, 1, 1); w0 = 1.0 - fz; w1 = fz - fy; w2 = fy - fx; w3 = fx;
        } else if fz > fx {
            a = p(0, 1, 0); b = p(0, 1, 1); w0 = 1.0 - fy; w1 = fy - fz; w2 = fz - fx; w3 = fx;
        } else {
            a = p(0, 1, 0); b = p(1, 1, 0); w0 = 1.0 - fy; w1 = fy - fx; w2 = fx - fz; w3 = fz;
        }
        for k in 0..3 {
            out[k] = w0 * c000[k] + w1 * a[k] + w2 * b[k] + w3 * c111[k];
        }
        out
    }
}

fn find_blender_lut(name: &str) -> Option<std::path::PathBuf> {
    if let Ok(d) = std::env::var("BLENDRT_OCIO_LUTS") {
        let p = Path::new(&d).join(name);
        if p.exists() {
            return Some(p);
        }
    }
    let mut roots = vec![std::path::PathBuf::from("/Applications/Blender.app/Contents/Resources")];
    if let Ok(rd) = std::fs::read_dir("/Applications") {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("Blender") && n.ends_with(".app") && n != "Blender.app" {
                roots.push(e.path().join("Contents/Resources"));
            }
        }
    }
    for r in roots {
        let Ok(rd) = std::fs::read_dir(&r) else { continue };
        let mut vers: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        vers.sort();
        for v in vers.into_iter().rev() {
            let p = v.join("datafiles/colormanagement/luts").join(name);
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

/// Blender の AgX（sRGB ディスプレイ）:
/// Rec.709 → E-Gamut → log2 割り当て [-12.47393, 12.52607] → AgX_Base_sRGB.cube → Rec.1886 デコード → sRGB
fn agx_blender(lut: &Lut3d, c: [f32; 3]) -> [f32; 3] {
    // Rec.709 → XYZ(D65) → E-Gamut
    const M: [[f32; 3]; 3] = [
        [0.5593711, 0.3047833, 0.1358456],
        [0.0762207, 0.7879718, 0.1358075],
        [0.0655267, 0.1645468, 0.7699265],
    ];
    const MIN: f32 = -12.47393;
    const MAX: f32 = 12.5260688117;
    let e = [
        M[0][0] * c[0] + M[0][1] * c[1] + M[0][2] * c[2],
        M[1][0] * c[0] + M[1][1] * c[1] + M[1][2] * c[2],
        M[2][0] * c[0] + M[2][1] * c[1] + M[2][2] * c[2],
    ];
    let lg = e.map(|v| ((v.max(2f32.powf(MIN)).log2() - MIN) / (MAX - MIN)).clamp(0.0, 1.0));
    let o = lut.sample(lg);
    o.map(|v| srgb_oetf(v.max(0.0).powf(2.4)))
}

pub fn to_display(px: &[[f32; 4]], s: &Settings) -> Vec<u8> {
    let vt = s.view_transform.as_str();
    let ex = 2f32.powf(s.exposure);
    let ig = 1.0 / s.gamma.max(1e-3);
    let punchy = s.look.contains("Punchy");
    let agx_lut = if vt == "AgX" || vt == "Filmic" { find_blender_lut("AgX_Base_sRGB.cube").and_then(|p| Lut3d::load(&p)) } else { None };
    if (vt == "AgX" || vt == "Filmic") && agx_lut.is_none() {
        eprintln!("Blender の AgX LUT が見つからないので近似式を使います（BLENDRT_OCIO_LUTS で指定できます）");
    }
    if vt == "Filmic" {
        eprintln!("表示変換 Filmic は AgX で代用します");
    }
    if !s.look.is_empty() && s.look != "None" && !(agx_lut.is_none() && punchy) {
        eprintln!("ルック「{}」は未対応です", s.look);
    }
    let mut out = Vec::with_capacity(px.len() * 3);
    for p in px {
        let c = [p[0] * ex, p[1] * ex, p[2] * ex];
        let d = match vt {
            "Standard" | "Display Native" => [srgb_oetf(c[0]), srgb_oetf(c[1]), srgb_oetf(c[2])],
            "Raw" => [c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0)],
            "Khronos PBR Neutral" => pbr_neutral(c),
            _ => match &agx_lut {
                Some(l) => agx_blender(l, c),
                None => agx(c, punchy),
            },
        };
        for v in d {
            let v = if ig != 1.0 { v.max(0.0).powf(ig) } else { v };
            out.push((v * 255.0 + 0.5).clamp(0.0, 255.0) as u8);
        }
    }
    out
}

pub fn save_png(path: &Path, w: usize, h: usize, px: &[[f32; 4]], s: &Settings) -> Result<()> {
    let bytes = to_display(px, s);
    image::save_buffer(path, &bytes, w as u32, h as u32, image::ExtendedColorType::Rgb8)?;
    Ok(())
}

pub fn save_exr(path: &Path, w: usize, h: usize, px: &[[f32; 4]]) -> Result<()> {
    let mut img = image::Rgba32FImage::new(w as u32, h as u32);
    for (i, p) in img.pixels_mut().enumerate() {
        p.0 = [px[i][0], px[i][1], px[i][2], 1.0];
    }
    img.save(path)?;
    Ok(())
}

/// リニア画像を float32 RGBA（リトルエンディアン、上の行から）でそのまま書く。アドオンのビューポート用
pub fn save_raw(path: &Path, px: &[[f32; 4]]) -> Result<()> {
    let mut buf = Vec::with_capacity(px.len() * 16);
    for p in px {
        for v in [p[0], p[1], p[2], 1.0f32] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    }
    // 読む側が書きかけを読まないよう、別名で書いてから置き換える
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, &buf)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}
