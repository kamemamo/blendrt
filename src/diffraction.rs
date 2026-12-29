//! 絞りの回折（段階 24。Cycles にない機能）。
//!
//! 点光源の像（点像分布、PSF）は、絞りの形 P のフーリエ変換の 2 乗 |P̂|² になる（フラウンホーファー回折）。
//! フィルムの上の位置 x では、u = x / (2Nλ)（N は F 値、絞りの半径を 1 とした単位）として
//! PSF(x) = |P̂(u)|² / ((2Nλ)² A)（A は絞りの面積。全体の和が 1）。
//!
//! - 多角形の絞りの P̂ は辺ごとの式の和（発散定理）。辺に垂直な向きに長い光の筋（光芒）ができる
//! - 画素は PSF の中心の山（数 µm）よりずっと大きいので、画素で積分した値を求める:
//!   - 中心の近く（u ≲ 6 まで、12 画素以上）: そのままの式を、画素の中の細かい点と波長で平均する
//!   - それより外: P̂ を絞りの頂点ごとの波の和に書き直すと、頂点どうしの干渉は画素の中と波長で平均して消えるので、
//!     頂点ごとの |…|² の和にする（far_pixel）。光の筋の上は筋を横切る向きに sinc² を解析的に積分する（Si 関数）
//!   - 中心の画素 = 1 − ほかの画素の和 − 核の外へ出る光（解析的な見積もり）
//! - 波長は 380〜720 nm を等分し、`spectral_weight` で RGB にする（チャンネルごとに重みの和を 1 に）
//! - できた核で絵をたたみ込む（FFT。f64 で、太陽のように明るい所の誤差が暗い所に出ないようにする）

use rayon::prelude::*;
use std::f64::consts::PI;
use std::sync::{Arc, Mutex};

/// 回折に使う絞りとフィルムの画素の大きさ
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aperture {
    /// F 値
    pub fstop: f32,
    /// 羽根の数（3 未満は円）
    pub blades: u32,
    /// 羽根の回転（ラジアン。pathtrace.metal の sample_aperture と同じ）
    pub rotation: f32,
    /// 1 / 縦横比（絞りの x に掛ける）
    pub inv_ratio: f32,
    /// フィルムの画素の大きさ（mm）
    pub pixel_mm: f32,
}

impl Aperture {
    /// シーンのカメラから（透視投影だけ）
    pub fn from_camera(cam: &crate::scene::Camera, width: u32, height: u32) -> Option<Aperture> {
        if cam.ortho || cam.fstop <= 0.0 {
            return None;
        }
        let (hw, _, _) = cam.half_extent(width.max(1), height.max(1));
        // half_extent は tan（半幅 / 焦点距離）。フィルムの幅 = 2 × hw × 焦点距離
        let pixel_mm = 2.0 * hw * cam.focal_mm / width.max(1) as f32;
        Some(Aperture {
            fstop: cam.fstop,
            blades: if cam.blades >= 3 && !cam.lens_gpu.as_ref().is_some_and(|g| g.round) { cam.blades } else { 0 },
            rotation: cam.blade_rotation,
            // アナモルフィック（段階 114）では、横の瞳が圧縮の倍率だけ狭いので、光芒は横に伸びる
            inv_ratio: 1.0 / cam.aperture_ratio.max(1e-3) / cam.lens_gpu.as_ref().map_or(1.0, |g| g.squeeze),
            pixel_mm,
        })
    }
}

// ---------------------------------------------------------------------------
// 特殊関数
// ---------------------------------------------------------------------------

/// 正弦積分 Si(x) = ∫0^x sin t / t dt
pub fn si(x: f64) -> f64 {
    let ax = x.abs();
    let v = if ax < 4.0 {
        // 級数
        let x2 = ax * ax;
        let mut term = ax;
        let mut sum = ax;
        let mut k = 0.0;
        loop {
            k += 1.0;
            term *= -x2 / ((2.0 * k) * (2.0 * k + 1.0));
            let t = term / (2.0 * k + 1.0);
            sum += t;
            if t.abs() < 1e-16 * sum.abs() {
                break;
            }
        }
        sum
    } else {
        // Abramowitz & Stegun 5.2.38, 5.2.39（x ≥ 1 で誤差 5e-7 未満）
        let x2 = ax * ax;
        let r = |a: [f64; 4], b: [f64; 4]| {
            let p = ((((x2 + a[0]) * x2 + a[1]) * x2 + a[2]) * x2) + a[3];
            let q = ((((x2 + b[0]) * x2 + b[1]) * x2 + b[2]) * x2) + b[3];
            p / q
        };
        let f = r([38.027264, 265.187033, 335.677320, 38.102495], [40.021433, 322.624911, 570.236280, 157.105423]) / ax;
        let g = r([42.242855, 302.757865, 352.018498, 21.821899], [48.196927, 482.485984, 1114.978885, 449.690326]) / x2;
        PI * 0.5 - f * ax.cos() - g * ax.sin()
    };
    v.copysign(x)
}

/// ∫0^x sin² t / t² dt = Si(2x) − sin² x / x
fn sinc2_int(x: f64) -> f64 {
    if x.abs() < 1e-6 {
        return x;
    }
    si(2.0 * x) - x.sin().powi(2) / x
}

/// 第 1 種ベッセル関数 J1（Numerical Recipes の bessj1）
pub fn bessel_j1(x: f64) -> f64 {
    let ax = x.abs();
    if ax < 8.0 {
        let y = x * x;
        let a1 = x * (72362614232.0 + y * (-7895059235.0 + y * (242396853.1 + y * (-2972611.439 + y * (15704.48260 + y * (-30.16036606))))));
        let a2 = 144725228442.0 + y * (2300535178.0 + y * (18583304.74 + y * (99447.43394 + y * (376.9991397 + y))));
        a1 / a2
    } else {
        let z = 8.0 / ax;
        let y = z * z;
        let xx = ax - 0.75 * PI;
        let a1 = 1.0 + y * (0.183105e-2 + y * (-0.3516396496e-4 + y * (0.2457520174e-5 + y * (-0.240337019e-6))));
        let a2 = 0.04687499995 + y * (-0.2002690873e-3 + y * (0.8449199096e-5 + y * (-0.88228987e-6 + y * 0.105787412e-6)));
        let a = (std::f64::consts::FRAC_2_PI / ax).sqrt() * (xx.cos() * a1 - z * xx.sin() * a2);
        if x < 0.0 { -a } else { a }
    }
}

// ---------------------------------------------------------------------------
// 絞りの形とフーリエ変換
// ---------------------------------------------------------------------------

/// 多角形の辺（中点・接線・外向きの法線・長さ）
#[derive(Clone, Copy, Debug)]
struct Edge {
    m: [f64; 2],
    t: [f64; 2],
    n: [f64; 2],
    len: f64,
}

/// 絞りの形（半径 1 の円か正多角形を、x だけ inv_ratio 倍にしたもの）
#[derive(Clone, Debug)]
pub struct Pupil {
    edges: Vec<Edge>,
    /// 円（楕円）のときの x の倍率
    disk_k: Option<f64>,
    pub area: f64,
}

impl Pupil {
    pub fn new(blades: u32, rotation: f64, inv_ratio: f64) -> Pupil {
        let k = inv_ratio;
        if blades < 3 {
            return Pupil { edges: Vec::new(), disk_k: Some(k), area: PI * k };
        }
        // sample_aperture と同じ: 頂点は rotation + π/n + 2πi/n（半径 1）
        let n = blades as usize;
        let v: Vec<[f64; 2]> = (0..n)
            .map(|i| {
                let a = rotation + PI / n as f64 + 2.0 * PI * i as f64 / n as f64;
                [k * a.cos(), a.sin()]
            })
            .collect();
        let mut edges = Vec::new();
        let mut area = 0.0;
        for i in 0..n {
            let (a, b) = (v[i], v[(i + 1) % n]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
            let t = [d[0] / len, d[1] / len];
            // 反時計回りなので外向きの法線は (t.y, −t.x)
            edges.push(Edge { m: [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5], t, n: [t[1], -t[0]], len });
            area += a[0] * b[1] - a[1] * b[0];
        }
        Pupil { edges, disk_k: None, area: area * 0.5 }
    }

    /// |P̂(u)|²（辺どうしの干渉を入れたそのままの値）
    pub fn intensity(&self, u: [f64; 2]) -> f64 {
        if let Some(k) = self.disk_k {
            let q = [k * u[0], u[1]];
            let r = (q[0] * q[0] + q[1] * q[1]).sqrt();
            let a = if r < 1e-9 { k * PI } else { k * bessel_j1(2.0 * PI * r) / r };
            return a * a;
        }
        let u2 = u[0] * u[0] + u[1] * u[1];
        if u2 < 1e-18 {
            return self.area * self.area;
        }
        // P̂(u) = i / (2π|u|²) Σ (u·n) L sinc(π u·t L) e^{−2πi u·m}
        let (mut re, mut im) = (0.0, 0.0);
        for e in &self.edges {
            let un = u[0] * e.n[0] + u[1] * e.n[1];
            let x = PI * (u[0] * e.t[0] + u[1] * e.t[1]) * e.len;
            let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
            let a = un * e.len * sinc;
            let ph = -2.0 * PI * (u[0] * e.m[0] + u[1] * e.m[1]);
            re += a * ph.cos();
            im += a * ph.sin();
        }
        let s = 1.0 / (2.0 * PI * u2);
        (re * re + im * im) * s * s
    }
}

// ---------------------------------------------------------------------------
// 核（画素で積分した PSF）
// ---------------------------------------------------------------------------

/// 波長の数
const NLAM: usize = 16;

/// 波長（nm）と、チャンネルごとに和が 1 になる重み
fn wavelengths() -> Vec<(f64, [f64; 3])> {
    let lams: Vec<f64> = (0..NLAM).map(|i| 380.0 + 340.0 * (i as f64 + 0.5) / NLAM as f64).collect();
    let ws: Vec<[f32; 3]> = lams.iter().map(|&l| crate::effects::spectral_weight(l as f32)).collect();
    let sum: [f64; 3] = std::array::from_fn(|c| ws.iter().map(|w| w[c] as f64).sum::<f64>().max(1e-12));
    lams.iter().zip(&ws).map(|(&l, w)| (l, std::array::from_fn(|c| w[c] as f64 / sum[c]))).collect()
}

/// 回折の核。中心 (rx, ry) の (2rx+1) × (2ry+1) 画素、RGB。y は絵の下向き
pub struct Kernel {
    pub rx: usize,
    pub ry: usize,
    pub k: Vec<[f64; 3]>,
}

impl Kernel {
    pub fn at(&self, dx: i64, dy: i64) -> [f64; 3] {
        self.k[(dy + self.ry as i64) as usize * (2 * self.rx + 1) + (dx + self.rx as i64) as usize]
    }
}

/// 画素 (dx, dy)（絵の下向き y）の中を、絞りの座標（y 上向き）の u = x / σ で
fn near_pixel(p: &Pupil, dx: i64, dy: i64, lams: &[(f64, [f64; 3])], sig: &[f64], n: usize) -> [f64; 3] {
    let mut acc = [0.0; 3];
    for j in 0..n {
        for i in 0..n {
            // 波長は点ごとに順に変える（ずらして縞と揃わないように）
            let li = (i * 7 + j * 3) % NLAM;
            let x = dx as f64 - 0.5 + (i as f64 + 0.5) / n as f64;
            let y = -(dy as f64 - 0.5 + (j as f64 + 0.5) / n as f64);
            let s = sig[li];
            let v = p.intensity([x / s, y / s]) / (s * s * p.area);
            for (a, w) in acc.iter_mut().zip(lams[li].1) {
                *a += v * w;
            }
        }
    }
    let norm = NLAM as f64 / (n * n) as f64;
    acc.map(|a| a * norm)
}

/// 遠くの画素。σ = 2Nλ / 画素の大きさ（絞りの単位 1 の、画素での長さ）。
///
/// P̂(u) = −1 / (4π²|u|²) Σ_e A_e (e^{−2πi u·v_end} − e^{−2πi u·v_start})、A_e = (u·n_e) / (u·t_e) と、頂点ごとの
/// 和に書き直せる。頂点どうしの干渉は画素の中と波長で平均すると消えるので、平均は
/// |P̂|² = Σ_v (A_in − A_out)² / (16π⁴|u|⁴)（v に入る辺と出る辺）。これは u の −4 次なので、画素の値は σ² に比例する。
/// 辺 e の筋の近く（A_e が大きい所）だけは、辺 e の 2 乗の項を sinc² のまま筋を横切る向きに解析的に積分し、
/// 隣の辺との積の項は 1 / (u·t) の積分（対数）にする
fn far_pixel(p: &Pupil, dx: i64, dy: i64, lams: &[(f64, [f64; 3])], sig: &[f64], band: f64) -> [f64; 3] {
    let (cx, cy) = (dx as f64, -(dy as f64));
    let mut acc = [0.0; 3];
    let s2w: [f64; 3] = std::array::from_fn(|c| lams.iter().zip(sig).map(|(l, s)| s * s * l.1[c]).sum());
    let s1w: [f64; 3] = std::array::from_fn(|c| lams.iter().zip(sig).map(|(l, s)| s * l.1[c]).sum());
    if let Some(k) = p.disk_k {
        // 円: |P̂|² の平均 = k² / (2π² |(k u_x, u_y)|³)。画素の値 = σ k² / (2π² |(k x, y)|³) / A
        let mut sum = 0.0;
        for j in 0..2 {
            for i in 0..2 {
                let x = cx - 0.25 + 0.5 * i as f64;
                let y = cy - 0.25 + 0.5 * j as f64;
                let r = ((k * x).powi(2) + y * y).sqrt();
                sum += 0.25 * k * k / (2.0 * PI * PI * r.powi(3) * p.area);
            }
        }
        return s1w.map(|w| w * sum);
    }
    let ne = p.edges.len();
    // 筋の近くの辺（b = x·t が小さい）
    let in_band: Vec<bool> = p.edges.iter().map(|e| (cx * e.t[0] + cy * e.t[1]).abs() <= band).collect();
    let a_of = |e: &Edge, x: f64, y: f64| (x * e.n[0] + y * e.n[1]) / (x * e.t[0] + y * e.t[1]);
    // 筋から離れた項（筋の近くの辺の A は 0 として）。2×2 点で
    let mut smooth = 0.0;
    for j in 0..2 {
        for i in 0..2 {
            let x = cx - 0.25 + 0.5 * i as f64;
            let y = cy - 0.25 + 0.5 * j as f64;
            let r2 = x * x + y * y;
            let mut sum = 0.0;
            for v in 0..ne {
                let (ei, eo) = ((v + ne - 1) % ne, v);
                let ai = if in_band[ei] { 0.0 } else { a_of(&p.edges[ei], x, y) };
                let ao = if in_band[eo] { 0.0 } else { a_of(&p.edges[eo], x, y) };
                sum += (ai - ao).powi(2);
            }
            smooth += 0.25 * sum / (16.0 * PI.powi(4) * r2 * r2);
        }
    }
    for c in 0..3 {
        acc[c] += smooth * s2w[c] / p.area;
    }
    for (ei, e) in p.edges.iter().enumerate() {
        if !in_band[ei] {
            continue;
        }
        let (prev, next) = (&p.edges[(ei + ne - 1) % ne], &p.edges[(ei + 1) % ne]);
        let (pb, nb) = (in_band[(ei + ne - 1) % ne], in_band[(ei + 1) % ne]);
        // a の向きに薄切りにし、それぞれの b の範囲で積分する
        let corners = [(cx - 0.5, cy - 0.5), (cx + 0.5, cy - 0.5), (cx - 0.5, cy + 0.5), (cx + 0.5, cy + 0.5)];
        let amin = corners.iter().map(|c| c.0 * e.n[0] + c.1 * e.n[1]).fold(f64::INFINITY, f64::min);
        let amax = corners.iter().map(|c| c.0 * e.n[0] + c.1 * e.n[1]).fold(f64::NEG_INFINITY, f64::max);
        const M: usize = 24;
        const Q: usize = 2;
        let da = (amax - amin) / M as f64;
        for sl in 0..M {
            let a = amin + (sl as f64 + 0.5) * da;
            // 画素の正方形と直線 a·n + b·t の交わり
            let (mut blo, mut bhi) = (f64::NEG_INFINITY, f64::INFINITY);
            for (lo, hi, nn, tt) in [(cx - 0.5, cx + 0.5, e.n[0], e.t[0]), (cy - 0.5, cy + 0.5, e.n[1], e.t[1])] {
                let base = a * nn;
                if tt.abs() < 1e-12 {
                    if base < lo || base > hi {
                        blo = 1.0;
                        bhi = 0.0;
                    }
                } else {
                    let (b1, b2) = ((lo - base) / tt, (hi - base) / tt);
                    blo = blo.max(b1.min(b2));
                    bhi = bhi.min(b1.max(b2));
                }
            }
            if bhi <= blo {
                continue;
            }
            let db = (bhi - blo) / Q as f64;
            for q in 0..Q {
                let (b1, b2) = (blo + q as f64 * db, blo + (q as f64 + 1.0) * db);
                let bm = 0.5 * (b1 + b2);
                let r2 = a * a + bm * bm;
                // 2 乗の項: a² L² sinc²(π L b / σ) / (4π² r⁴)。∫ sinc²(π L b / σ) db = σ / (π L) [G(π L b2 / σ) − G(π L b1 / σ)]
                let pre = a * a * e.len * e.len / (4.0 * PI * PI * r2 * r2) * da / p.area;
                for (l, s) in lams.iter().zip(sig) {
                    let f = PI * e.len / s;
                    let v = pre * (sinc2_int(f * b2) - sinc2_int(f * b1)) / f;
                    for (a, w) in acc.iter_mut().zip(l.1) {
                        *a += v * w;
                    }
                }
                // 隣の辺との積: −2 A_e (A_prev + A_next) / (16π⁴ r⁴)、A_e = a / b。∫ db / b = ln|b2 / b1|（0 をまたぐなら主値）
                let (x, y) = (a * e.n[0] + bm * e.t[0], a * e.n[1] + bm * e.t[1]);
                let other = if pb { 0.0 } else { a_of(prev, x, y) } + if nb { 0.0 } else { a_of(next, x, y) };
                if b1.abs() > 1e-12 && b2.abs() > 1e-12 {
                    let v = -2.0 * a * other * (b2.abs() / b1.abs()).ln() / (16.0 * PI.powi(4) * r2 * r2) * da / p.area;
                    for c in 0..3 {
                        acc[c] += v * s2w[c];
                    }
                }
            }
        }
    }
    acc
}

/// 核の外へ出る光（チャンネルごと）。筋は筋を横切って積分すると u の向きに L / (4π² u²) / A なので、
/// 核の端（距離 U）より先は L / (4π² U) / A。円は 1 / (π² U)（面積の同じ円で）
fn beyond(p: &Pupil, rx: usize, ry: usize, lams: &[(f64, [f64; 3])], sig: &[f64]) -> [f64; 3] {
    let mut per_sigma = 0.0;
    if let Some(k) = p.disk_k {
        let r = (4.0 * (rx as f64 + 0.5) * (ry as f64 + 0.5) / PI).sqrt();
        per_sigma = k / (PI * PI * r) * (PI / p.area);
    } else {
        for e in &p.edges {
            let (ax, ay) = (e.n[0].abs(), e.n[1].abs());
            let t = ((rx as f64 + 0.5) / ax.max(1e-12)).min((ry as f64 + 0.5) / ay.max(1e-12));
            per_sigma += 2.0 * e.len / (4.0 * PI * PI * t) / p.area;
        }
    }
    std::array::from_fn(|c| lams.iter().zip(sig).map(|(l, s)| per_sigma * s * l.1[c]).sum())
}

/// 核を作る。gain は中心の外の光に掛ける（1 で物理的）
pub fn kernel(ap: &Aperture, rx: usize, ry: usize, gain: f64) -> Kernel {
    let p = Pupil::new(ap.blades, ap.rotation as f64, ap.inv_ratio as f64);
    let lams = wavelengths();
    let pix_nm = ap.pixel_mm as f64 * 1e6;
    let sig: Vec<f64> = lams.iter().map(|(l, _)| 2.0 * ap.fstop as f64 * l / pix_nm).collect();
    // 中心の近く（そのままの式）は u ≲ 6 まで。画素の中の点は、筋の幅（u で 1 ほど）を分けられるだけ
    let (smin, smax) = (sig[0], sig[NLAM - 1]);
    let r0 = ((6.0 * smax).ceil() as i64).clamp(12, 96);
    let ss = ((24.0 / smin).ceil() as usize).clamp(16, 64);
    let band = (3.0 * smax).max(2.5);
    let wk = 2 * rx + 1;
    let mut k = vec![[0.0f64; 3]; wk * (2 * ry + 1)];
    k.par_chunks_mut(wk).enumerate().for_each(|(row, line)| {
        let dy = row as i64 - ry as i64;
        for (col, v) in line.iter_mut().enumerate() {
            let dx = col as i64 - rx as i64;
            if dx == 0 && dy == 0 {
                continue;
            }
            *v = if dx.abs() <= r0 && dy.abs() <= r0 { near_pixel(&p, dx, dy, &lams, &sig, ss) } else { far_pixel(&p, dx, dy, &lams, &sig, band) };
        }
    });
    let mut total = beyond(&p, rx, ry, &lams, &sig).map(|t| t * gain);
    for v in &mut k {
        for c in 0..3 {
            v[c] *= gain;
            total[c] += v[c];
        }
    }
    let ci = ry * wk + rx;
    k[ci] = total.map(|t| 1.0 - t);
    Kernel { rx, ry, k }
}

// ---------------------------------------------------------------------------
// FFT（2 の累乗の長さ、f64）
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default, Debug)]
struct C {
    re: f64,
    im: f64,
}

impl C {
    fn mul(self, o: C) -> C {
        C { re: self.re * o.re - self.im * o.im, im: self.re * o.im + self.im * o.re }
    }
}

/// 長さ n の FFT の回転因子とビット反転
struct Plan {
    n: usize,
    tw: Vec<C>,
    rev: Vec<usize>,
}

impl Plan {
    fn new(n: usize) -> Plan {
        let bits = n.trailing_zeros();
        let tw = (0..n / 2).map(|k| {
            let a = -2.0 * PI * k as f64 / n as f64;
            C { re: a.cos(), im: a.sin() }
        });
        let rev = (0..n).map(|i| if bits == 0 { 0 } else { i.reverse_bits() >> (usize::BITS - bits) }).collect();
        Plan { n, tw: tw.collect(), rev }
    }

    /// その場で変換する（inverse なら共役の回転。1/n は掛けない）
    fn run(&self, a: &mut [C], inverse: bool) {
        let n = self.n;
        for i in 0..n {
            let j = self.rev[i];
            if i < j {
                a.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let step = n / len;
            for s in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let mut w = self.tw[k * step];
                    if inverse {
                        w.im = -w.im;
                    }
                    let u = a[s + k];
                    let v = a[s + k + len / 2].mul(w);
                    a[s + k] = C { re: u.re + v.re, im: u.im + v.im };
                    a[s + k + len / 2] = C { re: u.re - v.re, im: u.im - v.im };
                }
            }
            len <<= 1;
        }
    }
}

/// 2 次元の FFT（行ごと → 転置 → 行ごと）。結果は転置したまま（w × h → h × w の並び）
fn fft2(a: &[C], w: usize, h: usize, pw: &Plan, ph: &Plan, inverse: bool) -> Vec<C> {
    let mut rows = a.to_vec();
    rows.par_chunks_mut(w).for_each(|r| pw.run(r, inverse));
    let mut t = vec![C::default(); w * h];
    t.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
        for (y, v) in col.iter_mut().enumerate() {
            *v = rows[y * w + x];
        }
    });
    t.par_chunks_mut(h).for_each(|r| ph.run(r, inverse));
    t
}

/// 実数の 2 つを 1 つの複素数の FFT で変換した結果 Z から、それぞれの変換を取り出す（Z(k) と Z(−k) から）
fn split(z: &[C], w: usize, h: usize) -> (Vec<C>, Vec<C>) {
    // z は転置した並び: z[x * h + y]
    let mut a = vec![C::default(); w * h];
    let mut b = vec![C::default(); w * h];
    a.par_chunks_mut(h).zip(b.par_chunks_mut(h)).enumerate().for_each(|(x, (ar, br))| {
        let xm = (w - x) % w;
        for y in 0..h {
            let ym = (h - y) % h;
            let p = z[x * h + y];
            let q = z[xm * h + ym];
            // A = (p + conj q) / 2, B = (p − conj q) / (2i)
            ar[y] = C { re: 0.5 * (p.re + q.re), im: 0.5 * (p.im - q.im) };
            br[y] = C { re: 0.5 * (p.im + q.im), im: -0.5 * (p.re - q.re) };
        }
    });
    (a, b)
}

/// 核の変換（大きさ・核の設定ごとに使い回す）
struct KernelSpec {
    key: (usize, usize, Aperture, u64),
    pw: usize,
    ph: usize,
    /// RGB の核の変換（転置した並び）
    k: [Vec<C>; 3],
}

static CACHE: Mutex<Option<Arc<KernelSpec>>> = Mutex::new(None);

fn kernel_spectrum(w: usize, h: usize, ap: &Aperture, gain: f64) -> Arc<KernelSpec> {
    let key = (w, h, *ap, gain.to_bits());
    if let Some(c) = CACHE.lock().unwrap().as_ref()
        && c.key == key
    {
        return c.clone();
    }
    // 大きさ: 核の半径 r が r ≤ P − N なら、折り返しが絵の中に入らない。核は絵の大きさまで、P は N の 1.5 倍以上
    let pw = (w + w / 2).next_power_of_two().max(2);
    let ph = (h + h / 2).next_power_of_two().max(2);
    let rx = (w - 1).min(pw - w);
    let ry = (h - 1).min(ph - h);
    let ker = kernel(ap, rx, ry, gain);
    // 核を折り返して置く（中心が (0, 0)）。R + iG と B の 2 つ
    let mut rg = vec![C::default(); pw * ph];
    let mut bb = vec![C::default(); pw * ph];
    for dy in -(ry as i64)..=ry as i64 {
        for dx in -(rx as i64)..=rx as i64 {
            let v = ker.at(dx, dy);
            let i = (dy.rem_euclid(ph as i64) as usize) * pw + dx.rem_euclid(pw as i64) as usize;
            rg[i] = C { re: v[0], im: v[1] };
            bb[i] = C { re: v[2], im: 0.0 };
        }
    }
    let (plw, plh) = (Plan::new(pw), Plan::new(ph));
    let zrg = fft2(&rg, pw, ph, &plw, &plh, false);
    let zb = fft2(&bb, pw, ph, &plw, &plh, false);
    let (kr, kg) = split(&zrg, pw, ph);
    let spec = Arc::new(KernelSpec { key, pw, ph, k: [kr, kg, zb] });
    *CACHE.lock().unwrap() = Some(spec.clone());
    spec
}

/// リニア RGBA（上の行から）に回折をかける。アルファは変えない
pub fn apply(w: usize, h: usize, rgba: &mut [[f32; 4]], ap: &Aperture, gain: f32) {
    if w == 0 || h == 0 || gain <= 0.0 || ap.fstop <= 0.0 || ap.pixel_mm <= 0.0 {
        return;
    }
    let ks = kernel_spectrum(w, h, ap, gain as f64);
    let (pw, ph) = (ks.pw, ks.ph);
    let (plw, plh) = (Plan::new(pw), Plan::new(ph));
    let clean = |v: f32| if v.is_finite() { v as f64 } else { 0.0 };
    let mut rg = vec![C::default(); pw * ph];
    let mut bb = vec![C::default(); pw * ph];
    for y in 0..h {
        for x in 0..w {
            let p = rgba[y * w + x];
            rg[y * pw + x] = C { re: clean(p[0]), im: clean(p[1]) };
            bb[y * pw + x] = C { re: clean(p[2]), im: 0.0 };
        }
    }
    let zrg = fft2(&rg, pw, ph, &plw, &plh, false);
    let mut zb = fft2(&bb, pw, ph, &plw, &plh, false);
    let (r, g) = split(&zrg, pw, ph);
    // 出力 R + iG = IFFT(R̂ K̂r + i Ĝ K̂g)、B = IFFT(B̂ K̂b)
    let mut out = r;
    out.par_iter_mut().zip(&g).enumerate().for_each(|(i, (o, gv))| {
        let a = o.mul(ks.k[0][i]);
        let b = gv.mul(ks.k[1][i]);
        *o = C { re: a.re - b.im, im: a.im + b.re };
    });
    zb.par_iter_mut().enumerate().for_each(|(i, v)| *v = v.mul(ks.k[2][i]));
    // 逆変換（転置した並びから: 列ごと → 転置 → 行ごと で元の並びに戻る）
    let ofrg = fft2(&out, ph, pw, &plh, &plw, true);
    let ofb = fft2(&zb, ph, pw, &plh, &plw, true);
    let s = 1.0 / (pw * ph) as f64;
    for y in 0..h {
        for x in 0..w {
            let i = y * pw + x;
            let o = &mut rgba[y * w + x];
            o[0] = (ofrg[i].re * s) as f32;
            o[1] = (ofrg[i].im * s) as f32;
            o[2] = (ofb[i].re * s) as f32;
        }
    }
}

// ---------------------------------------------------------------------------
// 確かめる用（examples/diffraction_ref.rs）
// ---------------------------------------------------------------------------

/// 画素 (dx, dy) の値を、辺どうしの干渉を入れたそのままの式で、画素の中の ss × ss 点 × すべての波長で求める
pub fn exact_pixel(ap: &Aperture, dx: i64, dy: i64, ss: usize) -> [f64; 3] {
    let p = Pupil::new(ap.blades, ap.rotation as f64, ap.inv_ratio as f64);
    let lams = wavelengths();
    let pix_nm = ap.pixel_mm as f64 * 1e6;
    let rows: Vec<[f64; 3]> = (0..ss)
        .into_par_iter()
        .map(|j| {
            let mut acc = [0.0; 3];
            for i in 0..ss {
                let x = dx as f64 - 0.5 + (i as f64 + 0.5) / ss as f64;
                let y = -(dy as f64 - 0.5 + (j as f64 + 0.5) / ss as f64);
                for (l, w) in &lams {
                    let s = 2.0 * ap.fstop as f64 * l / pix_nm;
                    let v = p.intensity([x / s, y / s]) / (s * s * p.area);
                    for c in 0..3 {
                        acc[c] += v * w[c];
                    }
                }
            }
            acc
        })
        .collect();
    let mut acc = [0.0; 3];
    for r in rows {
        for c in 0..3 {
            acc[c] += r[c];
        }
    }
    acc.map(|a| a / (ss * ss) as f64)
}

/// 絞りを m × m の格子（絞りの単位で幅 g）に置いて FFT し、|P̂|² を波長ごとに画素へ集めた核（中心 ±r 画素）。
/// 絞りは格子の 1 つずつを 8 × 8 点で覆う割合にし、その箱のぼけは割って戻す。式の P̂ も平均の近似も使わない
pub fn reference_kernel(ap: &Aperture, r: usize, m: usize, g: f64) -> Kernel {
    let shape = crate::lens::StopShape { blades: ap.blades, rotation: ap.rotation, inv_ratio: ap.inv_ratio };
    let dx = g / m as f64;
    let mut a = vec![C::default(); m * m];
    a.par_chunks_mut(m).enumerate().for_each(|(j, row)| {
        for (i, v) in row.iter_mut().enumerate() {
            let (x0, y0) = ((i as f64 - m as f64 * 0.5) * dx, (j as f64 - m as f64 * 0.5) * dx);
            if x0.abs() > 1.5 || y0.abs() > 1.5 {
                continue;
            }
            let mut c = 0;
            for q in 0..64 {
                if shape.inside(x0 + ((q % 8) as f64 + 0.5) / 8.0 * dx, y0 + ((q / 8) as f64 + 0.5) / 8.0 * dx) {
                    c += 1;
                }
            }
            v.re = c as f64 / 64.0 * dx * dx;
        }
    });
    let pl = Plan::new(m);
    let z = fft2(&a, m, m, &pl, &pl, false);
    let area: f64 = a.iter().map(|v| v.re).sum();
    let du = 1.0 / g;
    let lams = wavelengths();
    let pix_nm = ap.pixel_mm as f64 * 1e6;
    let wk = 2 * r + 1;
    let mut k = vec![[0.0f64; 3]; wk * wk];
    for (l, w) in &lams {
        let s = 2.0 * ap.fstop as f64 * l / pix_nm;
        for ky in 0..m {
            let uy = if ky < m / 2 { ky as f64 } else { ky as f64 - m as f64 } * du;
            for kx in 0..m {
                let ux = if kx < m / 2 { kx as f64 } else { kx as f64 - m as f64 } * du;
                // 画素（絵の下向き y）
                let px = (ux * s).round() as i64;
                let py = (-uy * s).round() as i64;
                if px.unsigned_abs() as usize > r || py.unsigned_abs() as usize > r {
                    continue;
                }
                let sx = if ux == 0.0 { 1.0 } else { (PI * ux * dx).sin() / (PI * ux * dx) };
                let sy = if uy == 0.0 { 1.0 } else { (PI * uy * dx).sin() / (PI * uy * dx) };
                // z は転置した並び（z[kx * m + ky]）
                let v = z[kx * m + ky];
                let pw = (v.re * v.re + v.im * v.im) / (sx * sx * sy * sy) * du * du / area;
                let i = (py + r as i64) as usize * wk + (px + r as i64) as usize;
                for c in 0..3 {
                    k[i][c] += pw * w[c];
                }
            }
        }
    }
    Kernel { rx: r, ry: r, k }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_functions() {
        // Si を台形公式と比べる
        for &x in &[0.3, 1.0, 3.9, 4.1, 7.0, 20.0, 100.0] {
            let n = 200000;
            let h = x / n as f64;
            let mut s = 0.0;
            for i in 0..n {
                let t = (i as f64 + 0.5) * h;
                s += t.sin() / t * h;
            }
            assert!((si(x) - s).abs() < 2e-6, "Si({x}) {} {}", si(x), s);
        }
        assert!((si(1e6) - PI / 2.0).abs() < 1e-5);
        // J1 の級数と
        for &x in &[0.5, 2.0, 7.9, 8.1, 15.0] {
            let mut s = 0.0;
            let mut term = x / 2.0;
            for k in 0..60 {
                if k > 0 {
                    term *= -(x * x / 4.0) / (k as f64 * (k as f64 + 1.0));
                }
                s += term;
            }
            assert!((bessel_j1(x) - s).abs() < 1e-7, "J1({x})");
        }
    }

    #[test]
    fn fourier_of_polygon() {
        // 多角形の P̂ を、絞りの上の細かい格子での和と比べる
        let p = Pupil::new(6, 0.3, 0.8);
        let shape = crate::lens::StopShape { blades: 6, rotation: 0.3, inv_ratio: 0.8 };
        let n = 1200;
        for u in [[0.0, 0.0], [0.7, 0.2], [-1.3, 2.1], [3.0, -0.4]] {
            let (mut re, mut im) = (0.0, 0.0);
            let h = 2.0 / n as f64;
            for j in 0..n {
                for i in 0..n {
                    let x = -1.0 + (i as f64 + 0.5) * h;
                    let y = -1.0 + (j as f64 + 0.5) * h;
                    if shape.inside(x, y) {
                        let ph = -2.0 * PI * (u[0] * x + u[1] * y);
                        re += ph.cos() * h * h;
                        im += ph.sin() * h * h;
                    }
                }
            }
            let num = re * re + im * im;
            let ana = p.intensity(u);
            assert!((num - ana).abs() < 2e-3 * p.area * p.area, "u {u:?}: {num} {ana}");
        }
    }

    #[test]
    fn fft_roundtrip_and_convolution() {
        // 小さな絵を核でたたみ込み、直接の和と比べる
        let (w, h) = (13usize, 9usize);
        let img: Vec<[f32; 4]> = (0..w * h).map(|i| [((i * 37) % 11) as f32, ((i * 13) % 7) as f32, (i % 5) as f32, 1.0]).collect();
        let ap = Aperture { fstop: 16.0, blades: 5, rotation: 0.1, inv_ratio: 1.0, pixel_mm: 0.004 };
        let mut out = img.clone();
        apply(w, h, &mut out, &ap, 1.0);
        let ks = kernel_spectrum(w, h, &ap, 1.0);
        let ker = kernel(&ap, (w - 1).min(ks.pw - w), (h - 1).min(ks.ph - h), 1.0);
        for y in 0..h {
            for x in 0..w {
                let mut d = [0.0f64; 3];
                for sy in 0..h {
                    for sx in 0..w {
                        let (dx, dy) = (x as i64 - sx as i64, y as i64 - sy as i64);
                        if dx.unsigned_abs() as usize > ker.rx || dy.unsigned_abs() as usize > ker.ry {
                            continue;
                        }
                        let k = ker.at(dx, dy);
                        for c in 0..3 {
                            d[c] += k[c] * img[sy * w + sx][c] as f64;
                        }
                    }
                }
                for c in 0..3 {
                    assert!((d[c] - out[y * w + x][c] as f64).abs() < 1e-4, "({x},{y}) {c}: {} {}", d[c], out[y * w + x][c]);
                }
                assert_eq!(out[y * w + x][3], 1.0);
            }
        }
    }
}
