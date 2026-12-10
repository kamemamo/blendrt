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

/// AgX（Troy Sobotka の AgX を多項式で近似したもの。Benjamin Wrensch の Minimal AgX Implementation から:
/// https://iolite-engine.com/blog_posts/minimal_agx_implementation 、MIT, Copyright (c) 2024 Missing Deadlines
/// (Benjamin Wrensch)）。出力はディスプレイ値（sRGB エンコード済み）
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

/// Khronos PBR Neutral トーンマッパー（https://github.com/KhronosGroup/ToneMapping 、Apache-2.0）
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

/// Blender のホワイトバランス（View の White Balance。段階 41）の白色点を、明るさ Y = 1 の線形 sRGB で求める。
/// 色温度（K）に合う黒体の色を、Robertson（1968）の等色温度線の表（Wyszecki & Stiles。逆色温度 MK⁻¹, CIE 1960 の u, v, 線の傾き）を
/// 補間して求め、tint / 3000 だけ線に沿って動かす
fn white_point(temperature: f32, tint: f32) -> [f64; 3] {
    const T: [[f64; 4]; 31] = [
        [0.0, 0.18006, 0.26352, -0.24341], [10.0, 0.18066, 0.26589, -0.25479], [20.0, 0.18133, 0.26846, -0.26876],
        [30.0, 0.18208, 0.27119, -0.28539], [40.0, 0.18293, 0.27407, -0.30470], [50.0, 0.18388, 0.27709, -0.32675],
        [60.0, 0.18494, 0.28021, -0.35156], [70.0, 0.18611, 0.28342, -0.37915], [80.0, 0.18740, 0.28668, -0.40955],
        [90.0, 0.18880, 0.28997, -0.44278], [100.0, 0.19032, 0.29326, -0.47888], [125.0, 0.19462, 0.30141, -0.58204],
        [150.0, 0.19962, 0.30921, -0.70471], [175.0, 0.20525, 0.31647, -0.84901], [200.0, 0.21142, 0.32312, -1.0182],
        [225.0, 0.21807, 0.32909, -1.2168], [250.0, 0.22511, 0.33439, -1.4512], [275.0, 0.23247, 0.33904, -1.7298],
        [300.0, 0.24010, 0.34308, -2.0637], [325.0, 0.24792, 0.34655, -2.4681], [350.0, 0.25591, 0.34951, -2.9641],
        [375.0, 0.26400, 0.35200, -3.5814], [400.0, 0.27218, 0.35407, -4.3633], [425.0, 0.28039, 0.35577, -5.3762],
        [450.0, 0.28863, 0.35714, -6.7262], [475.0, 0.29685, 0.35823, -8.5955], [500.0, 0.30505, 0.35907, -11.324],
        [525.0, 0.31320, 0.35968, -15.628], [550.0, 0.32129, 0.36011, -23.325], [575.0, 0.32931, 0.36038, -40.770],
        [600.0, 0.33724, 0.36051, -116.45],
    ];
    let m = (1e6 / temperature.max(1.0) as f64).clamp(0.0, 600.0);
    let i = (1..T.len()).find(|&i| T[i][0] >= m).unwrap_or(T.len() - 1);
    let (a, b) = (T[i - 1], T[i]);
    let f = (m - a[0]) / (b[0] - a[0]);
    let unit = |v: [f64; 2]| v.map(|x| x / v[0].hypot(v[1]));
    let (da, db) = (unit([1.0, a[3]]), unit([1.0, b[3]]));
    let d = unit([da[0] + (db[0] - da[0]) * f, da[1] + (db[1] - da[1]) * f]);
    let u = a[1] + (b[1] - a[1]) * f - d[0] * tint as f64 / 3000.0;
    let v = a[2] + (b[2] - a[2]) * f - d[1] * tint as f64 / 3000.0;
    let (x, y) = (3.0 * u / (2.0 * u - 8.0 * v + 4.0), 2.0 * v / (2.0 * u - 8.0 * v + 4.0));
    mul3(&inv3(&RGB_TO_XYZ), [x / y, 1.0, (1.0 - x - y) / y])
}

const RGB_TO_XYZ: [[f64; 3]; 3] = [[0.4123908, 0.3575843, 0.1804808], [0.2126390, 0.7151687, 0.0721923], [0.0193308, 0.1191948, 0.9505322]];

fn mul3(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

fn inv3(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let c = |i: usize, j: usize| {
        let (a, b, p, q) = ((i + 1) % 3, (i + 2) % 3, (j + 1) % 3, (j + 2) % 3);
        m[a][p] * m[b][q] - m[a][q] * m[b][p]
    };
    let det = m[0][0] * c(0, 0) + m[0][1] * c(0, 1) + m[0][2] * c(0, 2);
    std::array::from_fn(|i| std::array::from_fn(|j| c(j, i) / det))
}

/// ホワイトバランスの色の変換（線形 sRGB どうし。列ごとの並び）: 白色点を D65 の白へ移す、Bradford の色順応
fn white_balance_matrix(temperature: f32, tint: f32) -> [[f32; 3]; 3] {
    const BRADFORD: [[f64; 3]; 3] = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    let to_lms = |c: [f64; 3]| mul3(&BRADFORD, mul3(&RGB_TO_XYZ, c));
    let (from, to) = (to_lms(white_point(temperature, tint)), to_lms([1.0; 3]));
    // 列ごとに、基底の色を変換する
    let (ib, ix) = (inv3(&BRADFORD), inv3(&RGB_TO_XYZ));
    let cols: [[f64; 3]; 3] = std::array::from_fn(|j| {
        let mut e = [0.0; 3];
        e[j] = 1.0;
        let l = to_lms(e);
        mul3(&ix, mul3(&ib, std::array::from_fn(|k| l[k] * to[k] / from[k])))
    });
    cols.map(|c| c.map(|v| v as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blender 5.3 の view_settings.white_balance_whitepoint の値と比べる
    #[test]
    fn white_point_matches_blender() {
        for (t, n, w) in [
            (6500.0, 10.0, [0.999305, 1.000349, 0.998578]),
            (3000.0, 5.0, [1.758918, 0.850264, 0.247990]),
            (2000.0, 0.0, [2.520311, 0.646860, 0.020352]),
            (2600.0, 10.0, [1.977555, 0.798586, 0.115941]),
            (4500.0, -30.0, [1.411897, 0.898622, 0.791062]),
            (9000.0, 40.0, [0.707731, 1.064551, 1.221384]),
            (15000.0, 10.0, [0.729822, 1.011591, 1.680955]),
        ] {
            let p = white_point(t, n);
            for k in 0..3 {
                assert!((p[k] - w[k]).abs() < 2e-4, "{t} K, {n}: {p:?} {w:?}");
            }
            let m = white_balance_matrix(t, n);
            let o = mat3_mul(&m, p.map(|v| v as f32));
            assert!(o.iter().all(|v| (v - 1.0).abs() < 1e-4), "{o:?}");
        }
    }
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
    let wb = s.white_balance.map(|[t, n]| white_balance_matrix(t, n));
    let mut out = Vec::with_capacity(px.len() * 3);
    for p in px {
        let c = wb.map_or([p[0], p[1], p[2]], |m| mat3_mul(&m, [p[0], p[1], p[2]]));
        let c = c.map(|v| v * ex);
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
