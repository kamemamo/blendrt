//! レンズの設計データで描くカメラ（段階 21）。
//!
//! レンズの面の並び（曲率半径・次の面までの間隔・屈折率・アッベ数・有効径）を光線でたどって、
//! フィルムの点から出た光線がレンズを抜けてシーンへ向かう向きを決める。収差・周辺減光・玉ボケの形が
//! 物理的に出る。CPU では焦点合わせ・絞り・射出瞳の範囲・明るさの正規化を求め、GPU（pathtrace.metal）は
//! この表を使ってカメラの光線を作る。
//!
//! 座標（レンズ座標）: 光軸を z、シーン側から フィルム側へ向かう向きを +z とする。最初の面（いちばんシーン側）の
//! 頂点が z = 0。曲率半径は光学の普通の決まりで、正なら曲率の中心がフィルム側にある。
//! 単位はメートル（ファイルとプリセットは mm で書き、読むときに変える）。

use anyhow::{Context, Result, bail};
use std::sync::Mutex;

/// レンズの 1 つの面（ファイルの 1 行）
#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    /// 曲率半径（m）。0 は平面（絞りの行も 0）
    pub radius: f64,
    /// 次の面までの間隔（m）
    pub thick: f64,
    /// この面の後ろ（フィルム側）の媒質の d 線の屈折率。1 は空気、0 は絞りの行
    pub n: f64,
    /// 1 / アッベ数（0 = 分散なし）
    pub inv_v: f64,
    /// 有効径の半径（m）
    pub ap: f64,
}

impl Surface {
    pub fn is_stop(&self) -> bool {
        self.n == 0.0
    }
}

/// レンズの設計（並びはシーン側からフィルム側へ）
#[derive(Clone, Debug, PartialEq)]
pub struct LensDesign {
    pub name: String,
    pub surf: Vec<Surface>,
}

/// GPU に送れる面の数の上限（pathtrace.metal の LENS_MAX と同じ）
pub const LENS_MAX: usize = 24;
/// 射出瞳の範囲の表の段数（フィルムの中心からの距離で分ける）
pub const PUPIL_N: usize = 64;

/// 組み込みのレンズ（pbrt-v4-scenes の lenses/*.dat と同じ数値。元は Warren J. Smith『Modern Lens Design』に
/// 載っている特許の設計を pbrt の作者が mm に直したもの）。
/// ダブルガウスのアッベ数は元の特許（US 2,673,491、Tronnier）の値。ほかの 3 本はアッベ数が分からないので分散なし
const PRESETS: [(&str, &str); 4] = [
    (
        "ダブルガウス 50mm F2",
        "# D-GAUSS F/2 22deg HFOV, US patent 2,673,491 Tronnier, Modern Lens Design p.312, scaled to 50 mm
# radius thick n aperture abbe
29.475 3.76 1.67 25.2 47.1
84.83 0.12 1 25.2
19.275 4.025 1.67 23 47.1
40.77 3.275 1.699 23 30.1
12.75 5.705 1 18
0 4.5 0 17.1
-14.495 1.18 1.603 17 38.4
40.77 6.065 1.658 20 57.0
-20.385 0.19 1 20
437.065 3.22 1.717 20 48.1
-39.73 0 1 20
",
    ),
    (
        "広角 22mm",
        "# Wide-angle (38-degree) lens, Nakamura, Modern Lens Design p.360, scaled to 22 mm
35.98738 1.21638 1.54 23.716
11.69718 9.9957 1 17.996
13.08714 5.12622 1.772 12.364
-22.63294 1.76924 1.617 9.812
71.05802 0.8184 1 9.152
0 2.27766 0 8.756
-9.58584 2.43254 1.617 8.184
-11.28864 0.11506 1 9.152
-166.7765 3.09606 1.713 10.648
-7.5911 1.32682 1.805 11.44
-16.7662 3.98068 1 12.276
-7.70286 1.21638 1.617 13.42
-11.97328 0 1 17.996
",
    ),
    (
        "魚眼 10mm",
        "# Muller 16mm/f4 155.9FOV fisheye lens, Modern Lens Design p.164, scaled to 10 mm
30.2249 0.8335 1.62 30.34
11.3931 7.4136 1 20.68
75.2019 1.0654 1.639 17.8
8.3349 11.1549 1 13.42
9.5882 2.0054 1.654 9.02
43.8677 5.3895 1 8.14
0 1.4163 0 6.08
29.4541 2.1934 1.517 5.96
-5.2265 0.9714 1.805 5.84
-14.2884 0.0627 1 5.96
-22.3726 0.94 1.673 5.96
-15.0404 0 1 6.52
",
    ),
    (
        "望遠 250mm",
        "# SIGLER Super achromate telephoto, EFL=254mm, F/5.6, Modern Lens Design p.175, scaled to 250 mm
54.6275 12.52 1.529 47.5
-86.365 3.755 1.599 44.5
271.7625 2.8175 1 41.5
0 67.4125 0 40.5
-32.13 3.755 1.613 31.5
49.5325 12.52 1.603 33.5
-50.945 0 1 37
",
    ),
];

/// 組み込みのレンズ（1 始まり。アドオンの選択肢と同じ番号）
pub fn preset(id: u32) -> Option<LensDesign> {
    let (name, text) = PRESETS.get((id as usize).checked_sub(1)?)?;
    let mut d = parse(text).expect("組み込みのレンズ");
    d.name = name.to_string();
    Some(d)
}

/// pbrt の .dat と同じ形の表を読む: 1 行に「曲率半径 間隔 屈折率 有効径 [アッベ数]」（mm、空白区切り、# から後は注釈）。
/// 曲率半径 0・屈折率 0 の行が絞り
pub fn parse(text: &str) -> Result<LensDesign> {
    let mut surf = Vec::new();
    for (ln, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("");
        let v: Vec<f64> = line
            .split_whitespace()
            .map(|t| t.trim_matches('"').parse::<f64>())
            .collect::<std::result::Result<_, _>>()
            .with_context(|| format!("{} 行目: 数として読めません", ln + 1))?;
        if v.is_empty() {
            continue;
        }
        if v.len() < 4 {
            bail!("{} 行目: 曲率半径・間隔・屈折率・有効径の 4 つが要ります", ln + 1);
        }
        let n = if v[2] == 0.0 { 0.0 } else { v[2] };
        if n != 0.0 && n < 1.0 {
            bail!("{} 行目: 屈折率は 1 以上か、絞りなら 0 です", ln + 1);
        }
        if v[3] <= 0.0 {
            bail!("{} 行目: 有効径が 0 以下です", ln + 1);
        }
        let abbe = v.get(4).copied().unwrap_or(0.0);
        surf.push(Surface {
            radius: v[0] * 1e-3,
            thick: v[1] * 1e-3,
            n,
            inv_v: if n > 1.0 && abbe > 0.0 { 1.0 / abbe } else { 0.0 },
            ap: v[3] * 0.5e-3,
        });
    }
    if surf.is_empty() {
        bail!("面が 1 つもありません");
    }
    if surf.len() > LENS_MAX {
        bail!("面が多すぎます（{} 面。{LENS_MAX} 面まで）", surf.len());
    }
    if surf.iter().filter(|s| s.is_stop()).count() > 1 {
        bail!("絞り（屈折率 0 の行）が 2 つ以上あります");
    }
    if surf.last().is_some_and(|s| s.n > 1.0) {
        bail!("最後の面の後ろ（フィルム側）がガラスになっています");
    }
    Ok(LensDesign { name: String::new(), surf })
}

/// コーシーの式（pathtrace.metal の dispersive_ior と同じ）: d 線で n、分散 = 1/アッベ数
fn ior_at(n: f64, inv_v: f64, lam_nm: f64) -> f64 {
    if inv_v == 0.0 || n <= 1.0 {
        return n.max(1.0);
    }
    let l = lam_nm * 1e-3;
    let (lf, lc, ld) = (0.4861, 0.6563, 0.5876);
    let b = (n - 1.0) * inv_v / (1.0 / (lf * lf) - 1.0 / (lc * lc));
    n + b * (1.0 / (l * l) - 1.0 / (ld * ld))
}

type V3 = [f64; 3];
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: V3) -> V3 {
    scale(a, 1.0 / dot(a, a).sqrt())
}

/// 絞りの形（Blender の羽根の数・回転・縦横比。pathtrace.metal の sample_aperture と同じ形）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StopShape {
    pub blades: u32,
    pub rotation: f32,
    /// 1 / 縦横比（sample_aperture で x に掛ける値）
    pub inv_ratio: f32,
}

impl StopShape {
    pub const ROUND: StopShape = StopShape { blades: 0, rotation: 0.0, inv_ratio: 1.0 };

    /// 半径 1 の絞りの中か（pathtrace.metal の lens_in_stop と同じ）
    fn inside(&self, x: f64, y: f64) -> bool {
        let x = x / self.inv_ratio as f64;
        let r2 = x * x + y * y;
        if self.blades < 3 {
            return r2 <= 1.0;
        }
        let n = self.blades as f64;
        let sector = 2.0 * std::f64::consts::PI / n;
        let phi = y.atan2(x) - self.rotation as f64;
        let m = phi - sector * (phi / sector).round();
        r2.sqrt() * m.cos() <= (std::f64::consts::PI / n).cos()
    }
}

/// 倍率を合わせ、絞りを決めたレンズ（光線をたどれる形）
#[derive(Clone, Debug)]
struct Lens {
    surf: Vec<Surface>,
    /// 各面の頂点の z
    z: Vec<f64>,
    stop: Option<usize>,
    /// 絞りの半径（m）。絞りの行が無ければ 0
    stop_r: f64,
    shape: StopShape,
}

impl Lens {
    fn new(surf: Vec<Surface>) -> Self {
        let mut z = Vec::with_capacity(surf.len());
        let mut acc = 0.0;
        for s in &surf {
            z.push(acc);
            acc += s.thick;
        }
        let stop = surf.iter().position(|s| s.is_stop());
        let stop_r = stop.map_or(0.0, |i| surf[i].ap);
        Lens { surf, z, stop, stop_r, shape: StopShape::ROUND }
    }

    /// 面 i のフィルム側の媒質の屈折率
    fn n_after(&self, i: usize, lam: f64) -> f64 {
        let s = &self.surf[i];
        if s.n <= 1.0 { 1.0 } else { ior_at(s.n, s.inv_v, lam) }
    }
    /// 面 i のシーン側の媒質の屈折率
    fn n_before(&self, i: usize, lam: f64) -> f64 {
        if i == 0 { 1.0 } else { self.n_after(i - 1, lam) }
    }

    /// 面 i で光線を曲げる（当たらない・有効径の外・全反射なら None）。check で有効径と絞りを見る
    fn refract_at(&self, i: usize, o: V3, d: V3, lam: f64, check: bool) -> Option<(V3, V3)> {
        let s = &self.surf[i];
        let zi = self.z[i];
        if s.radius == 0.0 {
            // 平面（絞り）
            if d[2] == 0.0 {
                return None;
            }
            let t = (zi - o[2]) / d[2];
            if t < 0.0 {
                return None;
            }
            let p = add(o, scale(d, t));
            if check {
                if s.is_stop() {
                    if self.stop_r <= 0.0 || !self.shape.inside(p[0] / self.stop_r, p[1] / self.stop_r) {
                        return None;
                    }
                } else if p[0] * p[0] + p[1] * p[1] > s.ap * s.ap {
                    return None;
                }
            }
            if s.is_stop() {
                return Some((p, d));
            }
            let (n1, n2) = if d[2] < 0.0 { (self.n_after(i, lam), self.n_before(i, lam)) } else { (self.n_before(i, lam), self.n_after(i, lam)) };
            let nrm = [0.0, 0.0, if d[2] < 0.0 { 1.0 } else { -1.0 }];
            return refract(d, nrm, n1 / n2).map(|d2| (p, d2));
        }
        let c = [0.0, 0.0, zi + s.radius];
        let oc = add(o, scale(c, -1.0));
        let b = dot(oc, d);
        let cc = dot(oc, oc) - s.radius * s.radius;
        let disc = b * b - cc;
        if disc < 0.0 {
            return None;
        }
        let sq = disc.sqrt();
        // 頂点に近い方の交点: 進む向きと曲率の向きで決まる（pbrt の RealisticCamera と同じ考え）
        let closer = (d[2] > 0.0) == (s.radius > 0.0);
        let t = if closer { -b - sq } else { -b + sq };
        if t <= 0.0 {
            return None;
        }
        let p = add(o, scale(d, t));
        if check && p[0] * p[0] + p[1] * p[1] > s.ap * s.ap {
            return None;
        }
        let mut nrm = norm(add(p, scale(c, -1.0)));
        if dot(nrm, d) > 0.0 {
            nrm = scale(nrm, -1.0);
        }
        let (n1, n2) = if d[2] < 0.0 { (self.n_after(i, lam), self.n_before(i, lam)) } else { (self.n_before(i, lam), self.n_after(i, lam)) };
        refract(d, nrm, n1 / n2).map(|d2| (p, d2))
    }

    /// フィルム側からシーン側へ、面 [from, 0] をたどる
    fn trace_back(&self, mut o: V3, mut d: V3, from: usize, lam: f64, check: bool) -> Option<(V3, V3)> {
        for i in (0..=from).rev() {
            (o, d) = self.refract_at(i, o, d, lam, check)?;
        }
        Some((o, d))
    }

    /// シーン側からフィルム側へ、すべての面をたどる
    fn trace_fwd(&self, mut o: V3, mut d: V3, lam: f64, check: bool) -> Option<(V3, V3)> {
        for i in 0..self.surf.len() {
            (o, d) = self.refract_at(i, o, d, lam, check)?;
        }
        Some((o, d))
    }

    fn rear(&self) -> usize {
        self.surf.len() - 1
    }

    /// 近軸の焦点距離（m）と、平行光が集まる z（後ろ側の焦点）
    fn paraxial_focal(&self) -> Option<(f64, f64)> {
        let h = 1e-6 * self.surf[0].ap.max(1e-3);
        let (o, d) = self.trace_fwd([0.0, h, -1.0], [0.0, 0.0, 1.0], 587.6, false)?;
        if d[1] >= 0.0 {
            return None; // 集まらない
        }
        let efl = -h * d[2] / d[1];
        let zf = o[2] - o[1] * d[2] / d[1];
        Some((efl, zf))
    }

    /// 入射瞳（絞りをシーン側から見た像）の z と、絞りに対する倍率
    fn entrance_pupil(&self) -> (f64, f64) {
        let Some(si) = self.stop else { return (0.0, 1.0) };
        if si == 0 {
            return (self.z[0], 1.0);
        }
        let u = 1e-6;
        let d0 = norm([0.0, u, -1.0]);
        match self.trace_back([0.0, 0.0, self.z[si]], d0, si - 1, 587.6, false) {
            Some((o, d)) if d[1].abs() > 0.0 => {
                let zep = o[2] - o[1] * d[2] / d[1];
                let m = (d0[1] / d0[2]) / (d[1] / d[2]);
                (zep, m.abs())
            }
            _ => (self.z[si], 1.0),
        }
    }

    /// 物体の z（シーン側）の点の像の z: 近軸と、絞りいっぱいの光線の二乗平均が最小になる z
    fn image_of(&self, z_obj: f64) -> Option<(f64, f64)> {
        let h = 1e-6 * self.surf[0].ap.max(1e-3);
        let dz = -z_obj;
        let (o, d) = self.trace_fwd([0.0, 0.0, z_obj], norm([0.0, h, dz]), 587.6, false)?;
        if d[1] >= 0.0 {
            return None;
        }
        let z_par = o[2] - o[1] * d[2] / d[1];
        // 最初の面の有効径の中を格子で狙って、絞りを抜けた光線の集まりが最も小さい z
        let ap0 = self.surf[0].ap;
        let n = 64;
        let (mut sab, mut sbb) = (0.0, 0.0);
        for iy in 0..n {
            for ix in 0..n {
                let x = ((ix as f64 + 0.5) / n as f64 * 2.0 - 1.0) * ap0;
                let y = ((iy as f64 + 0.5) / n as f64 * 2.0 - 1.0) * ap0;
                if x * x + y * y > ap0 * ap0 {
                    continue;
                }
                let dd = norm([x, y, dz]);
                if let Some((o, d)) = self.trace_fwd([0.0, 0.0, z_obj], dd, 587.6, true) {
                    // フィルム側の位置 a + b z（xy）
                    let bx = d[0] / d[2];
                    let by = d[1] / d[2];
                    let ax = o[0] - bx * o[2];
                    let ay = o[1] - by * o[2];
                    sab += ax * bx + ay * by;
                    sbb += bx * bx + by * by;
                }
            }
        }
        let z_best = if sbb > 0.0 { -sab / sbb } else { z_par };
        Some((z_par, z_best))
    }
}

fn refract(d: V3, n: V3, eta: f64) -> Option<V3> {
    let cosi = -dot(d, n);
    let sin2t = eta * eta * (1.0 - cosi * cosi).max(0.0);
    if sin2t >= 1.0 {
        return None;
    }
    let cost = (1.0 - sin2t).sqrt();
    Some(norm(add(scale(d, eta), scale(n, eta * cosi - cost))))
}

/// カメラに付けたレンズの指定（.blend かアドオンから）
#[derive(Clone, Debug, PartialEq)]
pub struct LensSpec {
    pub design: LensDesign,
    /// アッベ数のある面で波長ごとに曲げる（色収差）
    pub dispersion: bool,
    /// Blender のカメラの焦点距離（mm）。設計をこの焦点距離に拡大・縮小する
    pub focal_mm: f32,
}

/// GPU に送る値（Uniforms の lens_*）
#[derive(Clone, Debug)]
pub struct LensGpu {
    /// 面ごとに (頂点の z, 曲率半径, 有効径の半径, d 線の屈折率)（絞りは 半径 0・屈折率 0）
    pub surf: Vec<[f32; 4]>,
    /// 面ごとの 1/アッベ数（分散を使わないなら 0）
    pub inv_v: Vec<f32>,
    /// x フィルムの半幅, y 半高, z 瞳の表の半径の上限, w フィルムの z
    pub film: [f32; 4],
    /// x 面の数, y 絞りの半径, z 後ろの面の頂点の z, w 明るさの正規化（中心の画素が 1 になる倍率）
    pub info: [f32; 4],
    /// x 入射瞳の z（カメラの位置）, y 1 = 波長を選ぶ
    pub info2: [f32; 4],
    /// フィルムの中心からの距離ごとの、後ろの面の頂点の平面での射出瞳の範囲 (x0, y0, x1, y1)
    pub pupil: Vec<[f32; 4]>,
    /// 決めた値（README・ログ用）: 実効 F 値、焦点距離（m）、近軸のピント位置と使ったピント位置の差（m）
    pub fstop: f32,
    pub efl: f32,
    pub focus_shift: f32,
    pub warnings: Vec<String>,
}

/// prepare の入力（同じなら前の結果を使う）
#[derive(Clone, Debug, PartialEq)]
pub struct LensParams {
    pub spec: LensSpec,
    /// F 値（None = 被写界深度を切ってある。ほぼ針穴の F64 にする）
    pub fstop: Option<f32>,
    /// ピントを合わせる距離（カメラの位置 = 入射瞳から、m）
    pub focus: f32,
    pub shape: StopShape,
    /// フィルムの半幅・半高（m）
    pub film_half: [f32; 2],
    /// シフトを入れたフィルムの広がり（m。射出瞳の表をここまで作る）
    pub film_extent: [f32; 2],
}

static CACHE: Mutex<Option<(LensParams, LensGpu)>> = Mutex::new(None);

/// レンズを用意する: 倍率を合わせ、絞り・ピント・射出瞳の範囲・明るさの正規化を求める
pub fn prepare(p: &LensParams) -> Result<LensGpu> {
    if let Ok(c) = CACHE.lock()
        && let Some((k, v)) = c.as_ref()
        && k == p
    {
        return Ok(v.clone());
    }
    let g = prepare_uncached(p)?;
    if let Ok(mut c) = CACHE.lock() {
        *c = Some((p.clone(), g.clone()));
    }
    Ok(g)
}

fn prepare_uncached(p: &LensParams) -> Result<LensGpu> {
    use rayon::prelude::*;
    let mut warnings = Vec::new();
    let design = &p.spec.design;
    // 1. 焦点距離を Blender のカメラに合わせる
    let base = Lens::new(design.surf.clone());
    let (efl0, _) = base.paraxial_focal().context("レンズが光を集めません（焦点距離が求まらない）")?;
    let s = p.spec.focal_mm as f64 * 1e-3 / efl0;
    let surf: Vec<Surface> = design
        .surf
        .iter()
        .map(|x| Surface { radius: x.radius * s, thick: x.thick * s, ap: x.ap * s, ..x.clone() })
        .collect();
    let mut lens = Lens::new(surf);
    lens.shape = p.shape;
    let dispersion = p.spec.dispersion && lens.surf.iter().any(|x| x.inv_v > 0.0);
    if !p.spec.dispersion {
        for x in &mut lens.surf {
            x.inv_v = 0.0;
        }
    }
    let (efl, _) = lens.paraxial_focal().context("焦点距離が求まりません")?;

    // 2. 絞り: F 値 = 焦点距離 / 入射瞳の直径
    let (z_ep, m_ep) = lens.entrance_pupil();
    let max_r = lens.stop_r;
    let mut fstop_eff = 0.0;
    if lens.stop.is_some() {
        let want = p.fstop.unwrap_or(64.0).max(0.1) as f64;
        let r = efl / (2.0 * want * m_ep);
        let open = efl / (2.0 * max_r * m_ep);
        if r > max_r * 1.001 {
            warnings.push(format!("レンズ「{}」は F{:.2} より明るくできないので、F{:.2} で描きます", design.name, open, open));
            lens.stop_r = max_r;
        } else {
            lens.stop_r = r.min(max_r);
        }
        fstop_eff = efl / (2.0 * lens.stop_r * m_ep);
    } else {
        warnings.push(format!("レンズ「{}」に絞り（屈折率 0 の行）が無いので、F 値は効きません", design.name));
    }

    // 3. ピント: 入射瞳から focus の距離の点が、絞りいっぱいの光で最も小さく集まるフィルムの位置
    let z_obj = z_ep - p.focus.max(1e-3) as f64;
    let z_last = *lens.z.last().unwrap();
    let (z_par, z_film) = lens.image_of(z_obj).context("ピントの位置が求まりません")?;
    if z_film.is_nan() || z_film <= z_last {
        bail!("レンズ「{}」はこの距離（{:.3} m）にピントを合わせられません", design.name, p.focus);
    }

    // 4. 射出瞳の範囲: フィルムの中心からの距離ごとに、後ろの面の頂点の平面のどこを狙えばシーンへ抜けるか
    let rear = lens.rear();
    let z_rear = lens.z[rear];
    let ap_r = lens.surf[rear].ap;
    let r_max = (p.film_extent[0] as f64).hypot(p.film_extent[1] as f64) * 1.001;
    let dz = z_film - z_rear;
    // 範囲 [x0, y0, x1, y1] を n×n の格子で調べ、光が抜けた点の範囲を返す（バケツの中の 8 つのフィルムの点の合わせ）
    let scan = |r0: f64, r1: f64, reg: [f64; 4], n: usize| -> Option<[f64; 4]> {
        let mut bx = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        let (cw, ch) = ((reg[2] - reg[0]) / n as f64, (reg[3] - reg[1]) / n as f64);
        for k in 0..8 {
            let fx = r0 + (r1 - r0) * (k as f64 + 0.5) / 8.0;
            let o = [fx, 0.0, z_film];
            for iy in 0..n {
                for ix in 0..n {
                    let x = reg[0] + cw * (ix as f64 + 0.5);
                    let y = reg[1] + ch * (iy as f64 + 0.5);
                    if x * x + y * y > ap_r * ap_r {
                        continue;
                    }
                    let d = norm([x - fx, y, z_rear - z_film]);
                    if lens.trace_back(o, d, rear, 587.6, true).is_some() {
                        bx = [bx[0].min(x), bx[1].min(y), bx[2].max(x), bx[3].max(y)];
                    }
                }
            }
        }
        (bx[0] <= bx[2]).then_some(bx)
    };
    let full = [-ap_r, -ap_r, ap_r, ap_r];
    let pupil: Vec<[f32; 4]> = (0..PUPIL_N)
        .into_par_iter()
        .map(|b| {
            let r0 = r_max * b as f64 / PUPIL_N as f64;
            let r1 = r_max * (b + 1) as f64 / PUPIL_N as f64;
            // 粗い格子で探し（絞りを小さくして見つからなければ細かくして）、見つけた範囲の中を 2 回測り直して詰める
            let (mut bx, mut cell) = match scan(r0, r1, full, 96) {
                Some(bx) => (bx, 2.0 * ap_r / 96.0),
                None => match scan(r0, r1, full, 384) {
                    Some(bx) => (bx, 2.0 * ap_r / 384.0),
                    None => return [0.0, 0.0, -1.0, -1.0],
                },
            };
            for _ in 0..2 {
                let reg = [bx[0] - 2.0 * cell, bx[1] - 2.0 * cell, bx[2] + 2.0 * cell, bx[3] + 2.0 * cell];
                let n = 64;
                if let Some(b2) = scan(r0, r1, reg, n) {
                    bx = b2;
                    cell = (reg[2] - reg[0]).max(reg[3] - reg[1]) / n as f64;
                }
            }
            // 格子の間と、分散で少しずれる分だけ広げる
            let e = cell * 1.5 + 0.02 * (bx[2] - bx[0]).max(bx[3] - bx[1]);
            [(bx[0] - e) as f32, (bx[1] - e) as f32, (bx[2] + e) as f32, (bx[3] + e) as f32]
        })
        .collect();

    // 5. 明るさの正規化: 一様な明るさの空を見たとき、フィルムの中心の値が 1 になるように
    //    （1 サンプルの重み = cos⁴θ × 範囲の面積 / dz²。周辺減光はこの比として残る）
    let b0 = pupil[0];
    if b0[2] <= b0[0] {
        bail!("レンズ「{}」はフィルムの中心に光が届きません", design.name);
    }
    let area0 = (b0[2] - b0[0]) as f64 * (b0[3] - b0[1]) as f64;
    let n = 512;
    let sum: f64 = (0..n)
        .into_par_iter()
        .map(|iy| {
            let mut acc = 0.0;
            for ix in 0..n {
                let x = b0[0] as f64 + (b0[2] - b0[0]) as f64 * (ix as f64 + 0.5) / n as f64;
                let y = b0[1] as f64 + (b0[3] - b0[1]) as f64 * (iy as f64 + 0.5) / n as f64;
                let d = norm([x, y, -dz]);
                if lens.trace_back([0.0, 0.0, z_film], d, rear, 587.6, true).is_some() {
                    acc += d[2].powi(4);
                }
            }
            acc
        })
        .sum();
    let c0 = sum / (n * n) as f64 * area0 / (dz * dz);
    if c0.is_nan() || c0 <= 0.0 {
        bail!("レンズ「{}」はフィルムの中心に光が届きません", design.name);
    }

    let surf_gpu = lens
        .surf
        .iter()
        .zip(&lens.z)
        .map(|(x, &z)| [z as f32, x.radius as f32, x.ap as f32, x.n as f32])
        .collect();
    let inv_v = lens.surf.iter().map(|x| if dispersion { x.inv_v as f32 } else { 0.0 }).collect();
    Ok(LensGpu {
        surf: surf_gpu,
        inv_v,
        film: [p.film_half[0], p.film_half[1], r_max as f32, z_film as f32],
        info: [lens.surf.len() as f32, lens.stop_r as f32, z_rear as f32, (1.0 / c0) as f32],
        info2: [z_ep as f32, if dispersion { 1.0 } else { 0.0 }, 0.0, 0.0],
        pupil,
        fstop: fstop_eff as f32,
        efl: efl as f32,
        focus_shift: (z_film - z_par) as f32,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_parse_and_focus() {
        for id in 1..=4 {
            let d = preset(id).unwrap();
            let l = Lens::new(d.surf.clone());
            let (efl, _) = l.paraxial_focal().unwrap();
            assert!(efl > 0.005 && efl < 0.3, "{} {efl}", d.name);
        }
    }

    #[test]
    fn singlet_matches_lensmaker() {
        // 薄い両凸レンズ: 1/f = (n-1)(1/R1 - 1/R2)
        let d = parse("100 1 1.5 20\n-100 0 1 20\n").unwrap();
        let l = Lens::new(d.surf);
        let (efl, _) = l.paraxial_focal().unwrap();
        let thin = 1.0 / (0.5 * (1.0 / 0.1 + 1.0 / 0.1));
        assert!((efl - thin).abs() / thin < 0.01, "{efl} {thin}");
    }
}
