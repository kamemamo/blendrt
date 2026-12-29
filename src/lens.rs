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
    /// 分散の係数 (b, c)。n(λ) = n + b (x − x_d) + c (x² − x_d²)、x = 1/λ²（µm⁻²）。0 = 分散なし
    pub disp: [f64; 2],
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
/// 6〜8 本目（段階 108）は、特許の写しではなく tools/lens_design.py で設計した形（ガラスは Schott の実在のもの）
const PRESETS: [(u32, &str, &str); 8] = [
    (
        1,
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
        2,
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
        3,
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
        4,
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
    (
        6,
        "トリプレット 100mm F2.8",
        "# 3 枚玉。瞳の縁の球面収差が +1.2 mm（過剰補正）なので、後ろの玉ボケの縁が光る
42.4379 11.0016 N-SK16 37
-2057.6489 7.4739 1 35
-76.3233 3.005 F2 31
35.2446 4.5581 1 29.6
0 9.2721 0 28.8
92.6891 10.0026 N-SK16 34
-55.3172 0 1 36
",
    ),
    (
        7,
        "ペッツバール型 85mm F2",
        "# 貼り合わせ 2 組。中央だけが鋭く、像面が大きく曲がり、前後の玉の縁が斜めの光を削る
64.7438 15.0001 N-BK7 43
-60.6379 4.0001 F2 42
-1159.8055 24.0001 1 41
0 34.0002 0 32.3
54.1222 13.0002 N-BK7 32
-32.1774 2.5 F2 32
-179.5215 0 1 32
",
    ),
    (
        8,
        "単玉ソフト 75mm F4",
        "# 貼り合わせ 1 組（ベス単と同じ形）。F9 で収差がおさまるように設計し、F4 まで開けて球面収差をわざと残す
0 14.0018 0 18.8
-95.2772 2.5012 F2 27
38.3634 6.0011 N-SK16 27
-32.3556 0 1 27
",
    ),
    (
        9,
        "プラナー型 50mm F0.7",
        "# 8 枚玉。F0.7・イメージサークル 27 mm・フィルムまで 5.3 mm の仕様だけを実物（1966 年の Planar 50mm f/0.7）に合わせ、
# 形とガラスは tools/lens_planar.py で設計した（実物の設計値ではない）
115.4614 6.7766 N-LASF31A 78.20
1236.7054 0.3998 1 77.67
33.9337 11.4186 N-LASF31A 64.35
31.3061 2.4997 SF6 54.12
23.5511 18.7957 1 45.69
0 12.5954 0 45.55
-28.9872 2.7748 SF6 44.98
117.7135 17.1085 N-LAK14 57.33
-42.4979 0.3997 1 60.08
209.7887 13.9055 N-LAK14 65.74
-64.4039 4.5833 1 66.27
42.32 22.4861 N-LASF44 57.09
74.5184 0.8475 1 43.84
100.313 21.5718 N-LASF31A 43.76
81.059 0 1 28.41
",
    ),
];

/// 名前で書けるガラス（Schott のカタログの Sellmeier の係数。λ は µm）
const GLASS: [(&str, [f64; 3], [f64; 3]); 11] = [
    ("N-BK7", [1.03961212, 0.231792344, 1.01046945], [0.00600069867, 0.0200179144, 103.560653]),
    ("N-K5", [1.08511833, 0.199562005, 0.930511663], [0.00661099503, 0.024110866, 111.982777]),
    ("N-SK16", [1.34317774, 0.241144399, 0.994317969], [0.00704687339, 0.0229005, 92.7508526]),
    ("N-BAK4", [1.28834642, 0.132817724, 0.945395373], [0.00779980626, 0.0315631177, 105.965875]),
    ("F2", [1.34533359, 0.209073176, 0.937357162], [0.00997743871, 0.0470450767, 111.886764]),
    ("SF2", [1.40301821, 0.231767504, 0.939056586], [0.0105795466, 0.0493226978, 112.405955]),
    ("N-LAK14", [1.50781212, 0.318866829, 1.14287213], [0.00746098727, 0.0242024834, 80.9565165]),
    ("N-LASF44", [1.78897105, 0.38675867, 1.30506243], [0.00872506277, 0.0308085023, 92.7743824]),
    ("N-LASF31A", [1.96485075, 0.475231259, 1.48360109], [0.00982060155, 0.0344713438, 110.739863]),
    ("SF6", [1.72448482, 0.390104889, 1.04572858], [0.0134871947, 0.0569318095, 118.557185]),
    ("SF57", [1.81651371, 0.428893641, 1.07186278], [0.0143704198, 0.0592801172, 121.419942]),
];

/// ガラスの名前と波長（nm）→ 屈折率（Sellmeier の式）
fn glass_index(name: &str, lam_nm: f64) -> Option<f64> {
    let (_, b, c) = GLASS.iter().find(|g| g.0.eq_ignore_ascii_case(name))?;
    let l2 = (lam_nm * 1e-3).powi(2);
    Some((1.0 + (0..3).map(|i| b[i] * l2 / (l2 - c[i])).sum::<f64>()).sqrt())
}

/// フラウンホーファー線の波長（nm）: d・F・C・g
const LINES: [f64; 4] = [587.5618, 486.1327, 656.2725, 435.8343];

/// n_F − n_C と n_g − n_F から分散の係数 (b, c) を決める
fn disp_coef(nf_nc: f64, ng_nf: f64) -> [f64; 2] {
    let x = LINES.map(|l| (l * 1e-3).powi(-2));
    let (a1, b1) = (x[1] - x[2], x[1] * x[1] - x[2] * x[2]);
    let (a2, b2) = (x[3] - x[1], x[3] * x[3] - x[1] * x[1]);
    let det = a1 * b2 - a2 * b1;
    [(nf_nc * b2 - ng_nf * b1) / det, (a1 * ng_nf - a2 * nf_nc) / det]
}

/// アッベ数だけが分かるガラス: 青の側の曲がり P_gF は、ふつうのガラスが並ぶ標準線（Schott の K7 と F2 を結ぶ線）の値とする
fn disp_from_abbe(n: f64, abbe: f64) -> [f64; 2] {
    let d = (n - 1.0) / abbe;
    disp_coef(d, d * (0.6438 - 0.001682 * abbe))
}

/// 組み込みのレンズ（番号はアドオンの選択肢・.blend に残る値と同じ。5 はファイル）
pub fn preset(id: u32) -> Option<LensDesign> {
    let (_, name, text) = PRESETS.iter().find(|p| p.0 == id)?;
    let mut d = parse(text).expect("組み込みのレンズ");
    d.name = name.to_string();
    Some(d)
}

/// pbrt の .dat と同じ形の表を読む: 1 行に「曲率半径 間隔 屈折率 有効径 [アッベ数]」（mm、空白区切り、# から後は注釈）。
/// 曲率半径 0・屈折率 0 の行が絞り。屈折率の代わりに GLASS の名前も書ける（アッベ数は要らない）
pub fn parse(text: &str) -> Result<LensDesign> {
    let mut surf = Vec::new();
    for (ln, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("");
        let mut disp = [0.0; 2];
        let v: Vec<f64> = line
            .split_whitespace()
            .enumerate()
            .map(|(i, t)| {
                let t = t.trim_matches('"');
                // 3 列目はガラスの名前でもよい
                if i == 2
                    && let Some(n) = glass_index(t, LINES[0])
                {
                    let [_, nf, nc, ng] = LINES.map(|l| glass_index(t, l).unwrap());
                    disp = disp_coef(nf - nc, ng - nf);
                    return Ok(n);
                }
                t.parse::<f64>()
            })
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
        if n > 1.0 && abbe > 0.0 && disp == [0.0; 2] {
            disp = disp_from_abbe(n, abbe);
        }
        surf.push(Surface {
            radius: v[0] * 1e-3,
            thick: v[1] * 1e-3,
            n,
            disp,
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

/// 波長 lam_nm での屈折率（pathtrace.metal の lens_ior と同じ）
fn ior_at(n: f64, disp: [f64; 2], lam_nm: f64) -> f64 {
    let (x, xd) = ((lam_nm * 1e-3).powi(-2), (LINES[0] * 1e-3).powi(-2));
    n.max(1.0) + disp[0] * (x - xd) + disp[1] * (x * x - xd * xd)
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
    pub(crate) fn inside(&self, x: f64, y: f64) -> bool {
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
        if s.n <= 1.0 { 1.0 } else { ior_at(s.n, s.disp, lam) }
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

/// カメラ座標（原点は入射瞳、x 右・y 上・z フィルム側）→ レンズの軸に合わせた座標。a = 回す軸 × sin（逆向きは −a。シェーダーの lens_rot と同じ）
fn rot(a: [f64; 2], v: V3) -> V3 {
    let c = (1.0 - a[0] * a[0] - a[1] * a[1]).sqrt();
    let k = (a[0] * v[0] + a[1] * v[1]) / (1.0 + c);
    [v[0] * c + a[1] * v[2] + a[0] * k, v[1] * c - a[0] * v[2] + a[1] * k, v[2] * c + a[0] * v[1] - a[1] * v[0]]
}

/// レンズの傾きと、フィルムの中心の位置（カメラ座標。[0] はじめのピント、[1] 送った先）
struct Pose {
    a: [f64; 2],
    film: [V3; 2],
}

/// レンズを傾けられる角度の上限（度）。実物のアオリレンズはふつう 8 度ほど
const TILT_MAX: f64 = 12.0;

impl Lens {
    /// レンズ座標の点 q から出て入射瞳（半径 r）を通る光線の束が、最も細く集まる点（光線までの距離の二乗和が最小の点）
    fn focus_point(&self, q: V3, z_ep: f64, r: f64, check: bool) -> Option<V3> {
        let (mut m, mut b) = ([[0.0; 3]; 3], [0.0; 3]);
        let n = 24;
        for iy in 0..n {
            for ix in 0..n {
                let (x, y) = ((ix as f64 + 0.5) / n as f64 * 2.0 - 1.0, (iy as f64 + 0.5) / n as f64 * 2.0 - 1.0);
                if x * x + y * y > 1.0 {
                    continue;
                }
                let d = norm(add([x * r, y * r, z_ep], scale(q, -1.0)));
                // 遠くの点は、レンズの近くまで進めてからたどる（桁落ちを避ける）
                let o = add([x * r, y * r, z_ep], scale(d, -(z_ep + 0.05) / d[2]));
                if let Some((o, d)) = self.trace_fwd(o, d, 587.6, check) {
                    let k = dot(o, d);
                    for i in 0..3 {
                        for j in 0..3 {
                            m[i][j] += if i == j { 1.0 } else { 0.0 } - d[i] * d[j];
                        }
                        b[i] += o[i] - d[i] * k;
                    }
                }
            }
        }
        let det = |m: &[[f64; 3]; 3]| {
            m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
        };
        let d0 = det(&m);
        let x = [0, 1, 2].map(|i| {
            let mut t = m;
            for j in 0..3 {
                t[j][i] = b[j];
            }
            det(&t) / d0
        });
        x.iter().all(|v| v.is_finite()).then_some(x)
    }
}

/// アオリ（段階 109）: フィルムは正面を向いたまま、入射瞳を中心にレンズを傾け、傾いた面の点がフィルムの上に像を結ぶ角度を探す
/// （シャインプルーフの条件を、近軸の式でなく実際の光線で解く）。ピント送りは、同じ傾きのままフィルムを動かす
fn solve_pose(lens: &Lens, p: &LensParams, efl: f64, fstop: f64, z_ep: f64, z_film: f64, warnings: &mut Vec<String>) -> Option<Pose> {
    if p.fx == FocusFx::default() || fstop <= 0.0 {
        return None;
    }
    let d = p.focus.max(1e-3) as f64;
    let r = efl / (2.0 * fstop);
    let z_last = *lens.z.last().unwrap();
    // カメラ座標の点の像（カメラ座標）
    let image = |a: [f64; 2], c: V3, full: bool| -> Option<V3> {
        let q = add(rot(a, c), [0.0, 0.0, z_ep]);
        let x = lens.focus_point(q, z_ep, if full { r } else { (0.5 * r).min(efl / 11.0) }, full)?;
        (x[2] > z_last).then(|| rot(a.map(|v| -v), add(x, [0.0, 0.0, -z_ep])))
    };
    let tn = (p.fx.tilt[0] as f64).hypot(p.fx.tilt[1] as f64);
    let mut a = [0.0; 2];
    if tn > 0.0 {
        let u = p.fx.tilt.map(|v| v as f64 / tn);
        let axis = [-u[1], u[0]];
        // 傾きの tan が t の面の上の 2 点の像が、フィルム（z が同じ）に乗るレンズの角度
        let solve = |t: f64| -> Option<f64> {
            let h = 0.12f64.min(0.5 / t);
            let g = |th: f64| -> Option<f64> {
                let aa = axis.map(|v| v * th.sin());
                let pt = |s: f64| {
                    let z = 1.0 / (1.0 / d - s * t / d);
                    [u[0] * s * z, u[1] * s * z, -z]
                };
                Some(image(aa, pt(h), false)?[2] - image(aa, pt(-h), false)?[2])
            };
            let (mut t0, mut g0) = (0.0, g(0.0)?);
            let mut t1 = 0.01;
            for _ in 0..20 {
                let g1 = g(t1)?;
                if (g1 - g0).abs() < 1e-14 {
                    break;
                }
                let t2 = (t1 - g1 * (t1 - t0) / (g1 - g0)).clamp(-0.5, 0.5);
                (t0, g0, t1) = (t1, g1, t2);
                if (t1 - t0).abs() < 1e-7 {
                    return Some(t1);
                }
            }
            None
        };
        let lim = TILT_MAX.to_radians();
        let ok = |t: f64| solve(t).filter(|v| v.abs() <= lim);
        let mut th = ok(tn);
        if th.is_none() {
            let (mut lo, mut hi) = (0.0, tn.atan());
            for _ in 0..14 {
                let m = 0.5 * (lo + hi);
                match ok(m.tan()) {
                    Some(v) => (lo, th) = (m, Some(v)),
                    None => hi = m,
                }
            }
            warnings.push(format!(
                "レンズ「{}」は {TILT_MAX:.0} 度より大きく傾けられないので、ピント面の傾きは {:.0} 度にします（指定は {:.0} 度）",
                p.spec.design.name,
                lo.to_degrees(),
                tn.atan().to_degrees()
            ));
        }
        a = axis.map(|v| v * th.unwrap_or(0.0).sin());
    }
    let film = |dist: f64| -> Option<V3> {
        if a == [0.0; 2] {
            let z = lens.image_of(z_ep - dist)?.1;
            return (z > z_last).then_some([0.0, 0.0, z - z_ep]);
        }
        image(a, [0.0, 0.0, -dist], true)
    };
    let f0 = film(d).unwrap_or([0.0, 0.0, z_film - z_ep]);
    let f1 = match p.fx.pull {
        Some(to) => film(to.max(1e-3) as f64).unwrap_or_else(|| {
            warnings.push(format!("レンズ「{}」は {to:.3} m にピントを送れないので、送りません", p.spec.design.name));
            f0
        }),
        None => f0,
    };
    Some(Pose { a, film: [f0, f1] })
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
    /// ゴースト（段階 23）
    pub ghost: Ghost,
}

/// レンズのゴースト（面で 2 回反射した光）の設定（段階 23）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ghost {
    /// 1 サンプルごとに光源から飛ばす光線の数（0 = 描かない）
    pub rays: u32,
    /// 0 = コーティングなし（ガラスのまま）, 1 = 単層の反射防止膜（MgF2 を 550 nm の 1/4 波長）,
    /// 2 = 3 層の反射防止膜（COAT_MULTI。段階 24）
    pub coating: u32,
    /// 明るさの倍率（物理的には 1）
    pub gain: f32,
    /// センサーの反射率（0 = センサーで反射するゴーストを描かない。段階 24）
    pub sensor: f32,
}

pub const GHOST_RAYS_DEFAULT: u32 = 1 << 14;

impl Default for Ghost {
    fn default() -> Self {
        Ghost { rays: 0, coating: 1, gain: 1.0, sensor: 0.0 }
    }
}

/// 反射防止膜の屈折率（MgF2）と、1/4 波長にする波長（nm）
pub const COAT_N: f64 = 1.38;
pub const COAT_LAMBDA: f64 = 550.0;
/// 3 層の反射防止膜（空気の側から）: (屈折率, 光学的な厚さ（COAT_LAMBDA の何波長分）)。
/// 1/4 波長の MgF2（1.38）・1/2 波長の ZrO2（2.05）・1/4 波長の中くらいの屈折率の膜（1.70。Al2O3 など）。広い波長で
/// 反射を減らす古典的な組み合わせ（1/2 波長の層は λ0 では無いのと同じになり、ほかの波長で反射の谷を広げる）。
/// 1.70 は屈折率 1.5〜1.6 のガラスで λ0 の反射がほぼ 0 になる値（1.38 √n）
pub const COAT_MULTI: [(f64, f64); 3] = [(1.38, 0.25), (2.05, 0.5), (1.70, 0.25)];

/// 多層膜の反射率（s と p の平均）を特性行列で求める。光は屈折率 na（空気）の側から cos ca で入り、膜を通って
/// 屈折率 ns の基板へ。損失がないので、基板の側から入っても（対応する角度で）同じ反射率になる
pub fn multilayer(na: f64, ns: f64, ca: f64, lam: f64, layers: &[(f64, f64)]) -> f64 {
    let sa2 = (1.0 - ca * ca).max(0.0) * na * na;
    let cos_in = |n: f64| (1.0 - sa2 / (n * n)).max(0.0).sqrt();
    let cs = cos_in(ns);
    let mut r = 0.0;
    for p in [false, true] {
        let eta = |n: f64, c: f64| if p { n / c } else { n * c };
        // 行列 [[a, i b], [i c, d]] の積（実数の a, b, c, d のままでいられる）
        let (mut a, mut b, mut c, mut d) = (1.0, 0.0, 0.0, 1.0);
        for &(nj, q) in layers {
            let cj = cos_in(nj);
            let e = eta(nj, cj);
            let del = 2.0 * std::f64::consts::PI * q * COAT_LAMBDA / lam * cj;
            let (cd, sd) = (del.cos(), del.sin());
            let (e2, f2, g2, h2) = (cd, sd / e, e * sd, cd);
            (a, b, c, d) = (a * e2 - b * g2, a * f2 + b * h2, c * e2 + d * g2, -c * f2 + d * h2);
        }
        let (e0, es) = (eta(na, ca), eta(ns, cs));
        let num = (e0 * a - d * es).powi(2) + (e0 * b * es - c).powi(2);
        let den = (e0 * a + d * es).powi(2) + (e0 * b * es + c).powi(2);
        r += 0.5 * num / den;
    }
    r
}

/// 境界面の反射率（s 偏光と p 偏光の平均）。n0 は光が来る側、n2 は反対側、c0 は入射角の cos。
/// coat なら境界に単層の反射防止膜（屈折率 COAT_N、厚さ COAT_LAMBDA / (4 COAT_N)）があり、膜の中の多重反射の
/// 干渉（Airy の式）を含めて波長 lam（nm）ごとに求める。全反射なら 1。pathtrace.metal の lens_fresnel と同じ式
pub fn fresnel_coated(n0: f64, n2: f64, c0: f64, lam: f64, coat: u32) -> f64 {
    let s0 = (1.0 - c0 * c0).max(0.0).sqrt();
    let s2 = n0 * s0 / n2;
    if s2 >= 1.0 {
        return 1.0;
    }
    let c2 = (1.0 - s2 * s2).sqrt();
    if coat == 2 {
        // 空気の側から入るとして求める（ガラスの側からなら、空気の中の角度で）
        return if n0 <= n2 { multilayer(n0, n2, c0, lam, &COAT_MULTI) } else { multilayer(n2, n0, c2, lam, &COAT_MULTI) };
    }
    let n1 = COAT_N;
    let s1 = n0 * s0 / n1;
    if coat == 0 || s1 >= 1.0 {
        let rs = (n0 * c0 - n2 * c2) / (n0 * c0 + n2 * c2);
        let rp = (n2 * c0 - n0 * c2) / (n2 * c0 + n0 * c2);
        return 0.5 * (rs * rs + rp * rp);
    }
    let c1 = (1.0 - s1 * s1).sqrt();
    let r01s = (n0 * c0 - n1 * c1) / (n0 * c0 + n1 * c1);
    let r12s = (n1 * c1 - n2 * c2) / (n1 * c1 + n2 * c2);
    let r01p = (n1 * c0 - n0 * c1) / (n1 * c0 + n0 * c1);
    let r12p = (n2 * c1 - n1 * c2) / (n2 * c1 + n1 * c2);
    // 膜を往復する位相 2δ = 4π n1 d cos θ1 / λ = π (λ0 / λ) cos θ1
    let cp = (std::f64::consts::PI * COAT_LAMBDA / lam * c1).cos();
    let airy = |a: f64, b: f64| (a * a + b * b + 2.0 * a * b * cp) / (1.0 + a * a * b * b + 2.0 * a * b * cp);
    0.5 * (airy(r01s, r12s) + airy(r01p, r12p))
}

/// GPU に送る値（Uniforms の lens_*）
#[derive(Clone, Debug)]
pub struct LensGpu {
    /// 面ごとに (頂点の z, 曲率半径, 有効径の半径, d 線の屈折率)（絞りは 半径 0・屈折率 0）
    pub surf: Vec<[f32; 4]>,
    /// 面ごとの分散の係数 (b, c)（分散を使わないなら 0）
    pub disp: Vec<[f32; 2]>,
    /// x フィルムの半幅, y 半高, z 瞳の表の半径の上限, w フィルムの z
    pub film: [f32; 4],
    /// x 面の数, y 絞りの半径, z 後ろの面の頂点の z, w 明るさの正規化（中心の画素が 1 になる倍率）
    pub info: [f32; 4],
    /// x 入射瞳の z（カメラの位置）, y 1 = 波長を選ぶ
    pub info2: [f32; 4],
    /// フィルムの中心からの距離ごとの、後ろの面の頂点の平面での射出瞳の範囲 (x0, y0, x1, y1)
    pub pupil: Vec<[f32; 4]>,
    /// アオリとピント送り（Uniforms の lens_pose）と、レンズの傾き（度）
    pub pose: [[f32; 4]; 2],
    pub tilt_deg: f32,
    /// 決めた値（README・ログ用）: 実効 F 値、焦点距離（m）、近軸のピント位置と使ったピント位置の差（m）
    pub fstop: f32,
    pub efl: f32,
    pub focus_shift: f32,
    pub warnings: Vec<String>,
}

/// アオリとピント送り（段階 109）
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct FocusFx {
    /// ピントの合う面の傾き（tan。右・上ほど遠くに合う）
    pub tilt: [f32; 2],
    /// 露光中に送る先の距離（m）
    pub pull: Option<f32>,
}

/// prepare の入力（同じなら前の結果を使う）
#[derive(Clone, Debug, PartialEq)]
pub struct LensParams {
    pub spec: LensSpec,
    /// F 値（None = 被写界深度を切ってある。ほぼ針穴の F64 にする）
    pub fstop: Option<f32>,
    /// ピントを合わせる距離（カメラの位置 = 入射瞳から、m）
    pub focus: f32,
    pub fx: FocusFx,
    pub shape: StopShape,
    /// フィルムの半幅・半高（m）
    pub film_half: [f32; 2],
    /// シフトを入れたフィルムの広がり（m。射出瞳の表をここまで作る）
    pub film_extent: [f32; 2],
    /// 射出瞳の範囲を粗く調べて速く用意する（ビューポートの操作中。範囲を広めに取るのでノイズは少し増えるが、偏らない。段階 110）
    pub draft: bool,
}

/// 前に用意したレンズ（新しい順）。ビューポートは、操作中に下げた解像度と元の解像度を行き来するので、いくつか取っておく
static CACHE: Mutex<Vec<(LensParams, LensGpu)>> = Mutex::new(Vec::new());
const CACHE_N: usize = 8;

/// レンズを用意する: 倍率を合わせ、絞り・ピント・射出瞳の範囲・明るさの正規化を求める
pub fn prepare(p: &LensParams) -> Result<LensGpu> {
    // ゴーストの設定は用意する値に関係しないので、比べる前に除く
    let mut key = p.clone();
    key.spec.ghost = Ghost::default();
    // 粗くてよいときは、細かく用意したものがあればそれを使う
    let fine = LensParams { draft: false, ..key.clone() };
    if let Ok(mut c) = CACHE.lock()
        && let Some(i) = c.iter().position(|e| e.0 == key || e.0 == fine)
    {
        c[..=i].rotate_right(1);
        return Ok(c[0].1.clone());
    }
    let g = prepare_uncached(p)?;
    if let Ok(mut c) = CACHE.lock() {
        c.insert(0, (key, g.clone()));
        c.truncate(CACHE_N);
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
    let dispersion = p.spec.dispersion && lens.surf.iter().any(|x| x.disp != [0.0; 2]);
    if !p.spec.dispersion {
        for x in &mut lens.surf {
            x.disp = [0.0; 2];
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
    let dz = z_film - z_rear;
    let pose = solve_pose(&lens, p, efl, fstop_eff, z_ep, z_film, &mut warnings);
    let ext = [p.film_extent[0] as f64, p.film_extent[1] as f64];
    // フィルムの上の点の、光軸からの距離 r とレンズ座標の z
    let mut r_max = ext[0].hypot(ext[1]) * 1.001;
    let mut zr = vec![[f64::INFINITY, f64::NEG_INFINITY]; PUPIL_N];
    if let Some(po) = &pose {
        let mut pts = Vec::new();
        for f in &po.film {
            for iy in 0..=48 {
                for ix in 0..=48 {
                    let c = [ext[0] * (ix as f64 / 24.0 - 1.0) + f[0], ext[1] * (iy as f64 / 24.0 - 1.0) + f[1], f[2]];
                    let q = rot(po.a, c);
                    pts.push((q[0].hypot(q[1]), q[2] + z_ep));
                }
            }
        }
        r_max = pts.iter().fold(0.0, |m: f64, q| m.max(q.0)) * 1.001;
        for (r, z) in pts {
            let b = r / r_max * PUPIL_N as f64;
            for k in [b - 1.0, b, b + 1.0] {
                let e = &mut zr[(k.max(0.0) as usize).min(PUPIL_N - 1)];
                *e = [e[0].min(z), e[1].max(z)];
            }
        }
    }
    // 範囲を調べるときは絞りを丸くする（羽根の形は、フィルムの点の向きに回した範囲とは一緒に回らないため）
    let mut wide = lens.clone();
    wide.shape = StopShape::ROUND;
    wide.stop_r = lens.stop_r * p.shape.inv_ratio.max(1.0) as f64;
    // 範囲 [x0, y0, x1, y1] を n×n の格子で調べ、光が抜けた点の範囲を返す（バケツの中の 8 つ（粗いときは 3 つ）のフィルムの点の合わせ）
    let nf = if p.draft { 3 } else { 8 };
    let scan = |z_film: f64, r0: f64, r1: f64, reg: [f64; 4], n: usize| -> Option<[f64; 4]> {
        let mut bx = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        let (cw, ch) = ((reg[2] - reg[0]) / n as f64, (reg[3] - reg[1]) / n as f64);
        for k in 0..nf {
            let fx = r0 + (r1 - r0) * (k as f64 + 0.5) / nf as f64;
            let o = [fx, 0.0, z_film];
            for iy in 0..n {
                for ix in 0..n {
                    let x = reg[0] + cw * (ix as f64 + 0.5);
                    let y = reg[1] + ch * (iy as f64 + 0.5);
                    if x * x + y * y > ap_r * ap_r {
                        continue;
                    }
                    let d = norm([x - fx, y, z_rear - z_film]);
                    if wide.trace_back(o, d, rear, 587.6, true).is_some() {
                        bx = [bx[0].min(x), bx[1].min(y), bx[2].max(x), bx[3].max(y)];
                    }
                }
            }
        }
        (bx[0] <= bx[2]).then_some(bx)
    };
    let full = [-ap_r, -ap_r, ap_r, ap_r];
    let boxes = |z: f64, r0: f64, r1: f64| -> [f32; 4] {
        // 粗い格子で探し（絞りを小さくして見つからなければ細かくして）、見つけた範囲の中を 2 回測り直して詰める
        let n0 = if p.draft { 40 } else { 96 };
        let (mut bx, mut cell) = match scan(z, r0, r1, full, n0) {
            Some(bx) => (bx, 2.0 * ap_r / n0 as f64),
            None => match scan(z, r0, r1, full, 384) {
                Some(bx) => (bx, 2.0 * ap_r / 384.0),
                None => return [0.0, 0.0, -1.0, -1.0],
            },
        };
        for _ in 0..if p.draft { 1 } else { 2 } {
            let reg = [bx[0] - 2.0 * cell, bx[1] - 2.0 * cell, bx[2] + 2.0 * cell, bx[3] + 2.0 * cell];
            let n = if p.draft { 24 } else { 64 };
            if let Some(b2) = scan(z, r0, r1, reg, n) {
                bx = b2;
                cell = (reg[2] - reg[0]).max(reg[3] - reg[1]) / n as f64;
            }
        }
        // 格子の間と、分散で少しずれる分だけ広げる
        let e = cell * 1.5 + 0.02 * (bx[2] - bx[0]).max(bx[3] - bx[1]);
        [(bx[0] - e) as f32, (bx[1] - e) as f32, (bx[2] + e) as f32, (bx[3] + e) as f32]
    };
    let pupil: Vec<[f32; 4]> = (0..PUPIL_N)
        .into_par_iter()
        .map(|b| {
            let r0 = r_max * b as f64 / PUPIL_N as f64;
            let r1 = r_max * (b + 1) as f64 / PUPIL_N as f64;
            if pose.is_none() || zr[b][0] > zr[b][1] {
                return boxes(z_film, r0, r1);
            }
            // 傾いた・動くフィルムでは、同じ r でも z が変わるので、両端の範囲を合わせる
            let (p, q) = (boxes(zr[b][0], r0, r1), boxes(zr[b][1], r0, r1));
            match (p[2] > p[0], q[2] > q[0]) {
                (true, true) => [p[0].min(q[0]), p[1].min(q[1]), p[2].max(q[2]), p[3].max(q[3])],
                (true, false) => p,
                _ => q,
            }
        })
        .collect();

    // 5. 明るさの正規化: 一様な明るさの空を見たとき、フィルムの中心の値が 1 になるように
    //    （1 サンプルの重み = cos⁴θ × 範囲の面積 / dz²。周辺減光はこの比として残る）
    //    傾けたときも、まっすぐなレンズの中心を 1 とする
    let b0 = if pose.is_some() { boxes(z_film, 0.0, 1e-9) } else { pupil[0] };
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
    let disp = lens.surf.iter().map(|x| if dispersion { x.disp.map(|v| v as f32) } else { [0.0; 2] }).collect();
    Ok(LensGpu {
        surf: surf_gpu,
        disp,
        film: [p.film_half[0], p.film_half[1], r_max as f32, pose.as_ref().map_or(z_film, |q| q.film[0][2] + z_ep) as f32],
        info: [lens.surf.len() as f32, lens.stop_r as f32, z_rear as f32, (1.0 / c0) as f32],
        info2: [z_ep as f32, if dispersion { 1.0 } else { 0.0 }, 0.0, 0.0],
        pupil,
        pose: pose.as_ref().map_or([[0.0; 4]; 2], |q| {
            let [f0, f1] = q.film;
            [[q.a[0], q.a[1], f0[0], f0[1]], [f1[2] + z_ep, f1[0], f1[1], 1.0]].map(|v| v.map(|x| x as f32))
        }),
        tilt_deg: pose.as_ref().map_or(0.0, |q| q.a[0].hypot(q.a[1]).asin().to_degrees()) as f32,
        fstop: fstop_eff as f32,
        efl: efl as f32,
        focus_shift: (z_film - z_par) as f32,
        warnings,
    })
}

impl Lens {
    /// 面 i に当てて屈折（refl なら反射）させ、透過率か反射率を返す（pathtrace.metal の lens_step と同じ）
    fn ghost_step(&self, i: usize, o: V3, d: V3, lam: f64, refl: bool, coat: u32) -> Option<(V3, V3, f64)> {
        let s = &self.surf[i];
        let zi = self.z[i];
        let (p, nrm) = if s.radius == 0.0 {
            if d[2] == 0.0 {
                return None;
            }
            let t = (zi - o[2]) / d[2];
            if t <= 0.0 {
                return None;
            }
            let p = add(o, scale(d, t));
            if s.is_stop() {
                if refl || !self.shape.inside(p[0] / self.stop_r, p[1] / self.stop_r) {
                    return None;
                }
                return Some((p, d, 1.0));
            }
            if p[0] * p[0] + p[1] * p[1] > s.ap * s.ap {
                return None;
            }
            (p, [0.0, 0.0, if d[2] < 0.0 { 1.0 } else { -1.0 }])
        } else {
            let c = [0.0, 0.0, zi + s.radius];
            let oc = add(o, scale(c, -1.0));
            let b = dot(oc, d);
            let cc = dot(oc, oc) - s.radius * s.radius;
            let disc = b * b - cc;
            if disc < 0.0 {
                return None;
            }
            let sq = disc.sqrt();
            let closer = (d[2] > 0.0) == (s.radius > 0.0);
            let t = if closer { -b - sq } else { -b + sq };
            if t <= 0.0 {
                return None;
            }
            let p = add(o, scale(d, t));
            if p[0] * p[0] + p[1] * p[1] > s.ap * s.ap {
                return None;
            }
            let mut nrm = norm(add(p, scale(c, -1.0)));
            if dot(nrm, d) > 0.0 {
                nrm = scale(nrm, -1.0);
            }
            (p, nrm)
        };
        let (n1, n2) = if d[2] > 0.0 { (self.n_before(i, lam), self.n_after(i, lam)) } else { (self.n_after(i, lam), self.n_before(i, lam)) };
        let cosi = -dot(d, nrm);
        let r = fresnel_coated(n1, n2, cosi, lam, if (n1 == 1.0) != (n2 == 1.0) { coat } else { 0 });
        if refl {
            return Some((p, add(d, scale(nrm, 2.0 * cosi)), r));
        }
        refract(d, nrm, n1 / n2).map(|d2| (p, d2, 1.0 - r))
    }
}

/// 確かめる用（段階 23）: 角度のある太陽（レンズ座標で太陽の向き to_sun、円盤の cos の下限 cos_max、放射輝度 1）を見たときの、
/// フィルムの点ごとのゴーストの明るさ（画素の値。ふだんの像と同じ正規化）。GPU は光源から光線を出してフィルムに足すが、
/// こちらはフィルムの点から後ろの面の頂点の平面を n×n の格子で狙い、2 回反射する道を逆にたどって太陽に当たる光を足す。
/// 波長は d 線だけ（分散なしで比べる）。spectral > 0 なら 380〜720 nm の spectral 個の波長を、GPU と同じ色の重み（spectral_weight の G）で
/// 平均する（コーティングの色を比べる。値は G チャンネル）。sensor > 0 なら、センサー（フィルムの平面。フィルムの範囲の中）で
/// 反射して面 b でもう一度反射する道も足す（段階 24。シフトはないものとする）
#[allow(clippy::too_many_arguments)]
pub fn ghost_reference(
    g: &LensGpu,
    shape: StopShape,
    coating: u32,
    sensor: f64,
    spectral: usize,
    to_sun: [f64; 3],
    cos_max: f64,
    film_pts: &[[f64; 2]],
    n: usize,
) -> Vec<f64> {
    use rayon::prelude::*;
    let m = g.surf.len();
    let surf: Vec<Surface> = (0..m)
        .map(|i| {
            let [z, r, ap, ior] = g.surf[i].map(|v| v as f64);
            let next = if i + 1 < m { g.surf[i + 1][0] as f64 } else { z };
            Surface { radius: r, thick: next - z, n: ior, disp: [0.0; 2], ap }
        })
        .collect();
    let mut lens = Lens::new(surf);
    lens.stop_r = g.info[1] as f64;
    lens.shape = shape;
    let coat = coating;
    let lams: Vec<(f64, f64)> = if spectral > 0 {
        let k = spectral as f64;
        (0..spectral)
            .map(|i| {
                let l = 380.0 + 340.0 * (i as f64 + 0.5) / k;
                // シェーダーの spectral_weight は平均で白になるよう G に 2.94690356 を掛けている
                (l, crate::effects::spectral_weight(l as f32)[1] as f64 * 2.94690356 / k)
            })
            .collect()
    } else {
        vec![(587.6, 1.0)]
    };
    let z_film = g.film[3] as f64;
    let rear = m - 1;
    let z_rear = lens.z[rear];
    let ap_r = lens.surf[rear].ap;
    let dz = z_film - z_rear;
    let cell = (2.0 * ap_r / n as f64).powi(2);
    // ふだんの像の透過率（垂直に通るとき）
    let t0 = |lam: f64| {
        let mut t0 = 1.0;
        for i in 0..m {
            let (n1, n2) = (lens.n_before(i, lam), lens.n_after(i, lam));
            if !lens.surf[i].is_stop() && n1 != n2 {
                t0 *= 1.0 - fresnel_coated(n1, n2, 1.0, lam, if (n1 == 1.0) != (n2 == 1.0) { coat } else { 0 });
            }
        }
        t0
    };
    // a = m はセンサー
    let amax = if sensor > 0.0 { m } else { m - 1 };
    let pairs: Vec<(usize, usize)> = (1..=amax)
        .flat_map(|a| (0..a).map(move |b| (a, b)))
        .filter(|&(a, b)| (a == m || !lens.surf[a].is_stop()) && !lens.surf[b].is_stop())
        .collect();
    let (fw, fh) = (g.film[0] as f64, g.film[1] as f64);
    film_pts
        .par_iter()
        .map(|fp| {
            let o0 = [fp[0], fp[1], z_film];
            let mut total = 0.0;
            for &(lam, lw) in &lams {
                let mut sum = 0.0;
                for iy in 0..n {
                    for ix in 0..n {
                        let x = -ap_r + 2.0 * ap_r * (ix as f64 + 0.5) / n as f64;
                        let y = -ap_r + 2.0 * ap_r * (iy as f64 + 0.5) / n as f64;
                        if x * x + y * y > ap_r * ap_r {
                            continue;
                        }
                        let d0 = norm([x - fp[0], y - fp[1], -dz]);
                        let geo = d0[2].powi(4) / (dz * dz) * cell;
                        'pair: for &(a, b) in &pairs {
                            let (mut o, mut d, mut w) = (o0, d0, 1.0);
                            let go = |i: usize, refl: bool, o: &mut V3, d: &mut V3, w: &mut f64| -> bool {
                                match lens.ghost_step(i, *o, *d, lam, refl, coat) {
                                    Some((p, d2, f)) => {
                                        *o = p;
                                        *d = d2;
                                        *w *= f;
                                        true
                                    }
                                    None => false,
                                }
                            };
                            for i in (b + 1..m).rev() {
                                if !go(i, false, &mut o, &mut d, &mut w) {
                                    continue 'pair;
                                }
                            }
                            if !go(b, true, &mut o, &mut d, &mut w) {
                                continue;
                            }
                            for i in b + 1..a.min(m) {
                                if !go(i, false, &mut o, &mut d, &mut w) {
                                    continue 'pair;
                                }
                            }
                            if a == m {
                                // センサーで反射する（フィルムの範囲の中だけ）
                                if d[2] <= 0.0 {
                                    continue;
                                }
                                let t = (z_film - o[2]) / d[2];
                                let p = add(o, scale(d, t));
                                if p[0].abs() > fw || p[1].abs() > fh {
                                    continue;
                                }
                                o = p;
                                d[2] = -d[2];
                                w *= sensor;
                            } else if !go(a, true, &mut o, &mut d, &mut w) {
                                continue;
                            }
                            for i in (0..a).rev() {
                                if !go(i, false, &mut o, &mut d, &mut w) {
                                    continue 'pair;
                                }
                            }
                            if d[2] < 0.0 && dot(d, to_sun) >= cos_max {
                                sum += geo * w;
                            }
                        }
                    }
                }
                total += sum / t0(lam) * lw;
            }
            total * g.info[3] as f64
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_parse_and_focus() {
        for (id, ..) in PRESETS {
            let d = preset(id).unwrap();
            let l = Lens::new(d.surf.clone());
            let (efl, _) = l.paraxial_focal().unwrap();
            assert!(efl > 0.005 && efl < 0.3, "{} {efl}", d.name);
        }
    }

    #[test]
    fn glass_matches_catalog() {
        // カタログの nd・アッベ数になり、2 つの係数の式が 400〜700 nm で Sellmeier の式と合う
        for (name, nd, v) in [("N-BK7", 1.51680, 64.17), ("N-SK16", 1.62041, 60.32), ("F2", 1.62004, 36.37), ("SF2", 1.64769, 33.85)] {
            let [d, f, c, g] = LINES.map(|l| glass_index(name, l).unwrap());
            assert!((d - nd).abs() < 1e-5 && ((d - 1.0) / (f - c) - v).abs() < 0.01, "{name}");
            let co = disp_coef(f - c, g - f);
            let ab = disp_from_abbe(nd, v);
            for l in (400..=700).step_by(20) {
                let want = glass_index(name, l as f64).unwrap();
                assert!((ior_at(d, co, l as f64) - want).abs() < 2e-4, "{name} {l} {} {want}", ior_at(d, co, l as f64));
                assert!((ior_at(d, ab, l as f64) - want).abs() < 4e-4, "{name} アッベ数から {l} {} {want}", ior_at(d, ab, l as f64));
            }
        }
        // 段階 111 で足したガラス（分散の強いものは、2 つの係数の式の誤差も大きい）
        for (name, nd, v) in [("N-LAK14", 1.69680, 55.41), ("N-LASF44", 1.80420, 46.50), ("N-LASF31A", 1.88300, 40.76), ("SF6", 1.80518, 25.43), ("SF57", 1.84666, 23.83)] {
            let [d, f, c, g] = LINES.map(|l| glass_index(name, l).unwrap());
            assert!((d - nd).abs() < 1e-5 && ((d - 1.0) / (f - c) - v).abs() < 0.01, "{name}");
            let co = disp_coef(f - c, g - f);
            for l in (400..=700).step_by(20) {
                let want = glass_index(name, l as f64).unwrap();
                assert!((ior_at(d, co, l as f64) - want).abs() < 2e-3, "{name} {l} {} {want}", ior_at(d, co, l as f64));
            }
        }
    }

    #[test]
    fn planar_opens_to_f07() {
        // 段階 111: F0.7 まで開く
        let l = Lens::new(preset(9).unwrap().surf);
        let (efl, _) = l.paraxial_focal().unwrap();
        let (_, m) = l.entrance_pupil();
        assert!((efl * 1e3 - 50.0).abs() < 0.1, "{}", efl * 1e3);
        assert!((efl / (2.0 * l.stop_r * m) - 0.7).abs() < 0.01, "F{}", efl / (2.0 * l.stop_r * m));
        // 1.5 m の点から瞳いっぱいに入れた光が、いちばんよい位置のフィルムで 0.12 mm 以内に集まる（映画のロウソクの場面の距離）
        let (z_ep, _) = l.entrance_pupil();
        let z_obj = z_ep - 1.5;
        let (_, film) = l.image_of(z_obj).unwrap();
        for h in [0.3, 0.6, 0.8, 0.95] {
            let d = norm([0.0, h * efl / 1.4, 1.5]);
            let (o, d) = l.trace_fwd([0.0, 0.0, z_obj], d, 587.5618, false).unwrap();
            let y = o[1] + d[1] * (film - o[2]) / d[2];
            assert!(y.abs() < 1.2e-4, "{h} {y}");
        }
    }

    #[test]
    fn designed_lenses_have_character() {
        // 段階 108 の 3 本: 焦点距離と、瞳の縁の球面収差（正 = 過剰補正）
        for (id, f, fno, sa) in [(6, 100.42, 2.8, 1.21), (7, 85.0, 2.0, -0.19), (8, 75.01, 4.0, -8.4)] {
            let l = Lens::new(preset(id).unwrap().surf);
            let (efl, zf) = l.paraxial_focal().unwrap();
            assert!((efl * 1e3 - f).abs() < 0.02, "{id} {}", efl * 1e3);
            let (o, d) = l.trace_fwd([0.0, efl / (2.0 * fno), -0.1], [0.0, 0.0, 1.0], 587.5618, false).unwrap();
            let got = (o[2] - o[1] * d[2] / d[1] - zf) * 1e3;
            assert!((got - sa).abs() < 0.15, "{id} {got}");
        }
    }

    #[test]
    fn coating_reflectance() {
        // 膜なし: 垂直入射で ((n−1)/(n+1))²、両側から同じ
        let r = fresnel_coated(1.0, 1.5, 1.0, 550.0, 0);
        assert!((r - 0.04).abs() < 1e-9, "{r}");
        assert!((fresnel_coated(1.5, 1.0, 1.0, 550.0, 0) - r).abs() < 1e-12);
        // 1/4 波長の膜: λ0 で ((n0 n2 − n1²)/(n0 n2 + n1²))² まで下がり、波長がずれると上がる
        let want = ((1.5 - COAT_N * COAT_N) / (1.5 + COAT_N * COAT_N)).powi(2);
        let rc = fresnel_coated(1.0, 1.5, 1.0, COAT_LAMBDA, 1);
        assert!((rc - want).abs() < 1e-9, "{rc} {want}");
        assert!(fresnel_coated(1.0, 1.5, 1.0, 420.0, 1) > rc && fresnel_coated(1.0, 1.5, 1.0, 700.0, 1) > rc);
        // 膜の側から入っても同じ（吸収がないので往復で反射率が同じ）
        let rb = fresnel_coated(1.5, 1.0, 1.0, 480.0, 1);
        let rf = fresnel_coated(1.0, 1.5, 1.0, 480.0, 1);
        assert!((rb - rf).abs() < 1e-9, "{rb} {rf}");
        // 膜の厚さが 1/2 波長（λ = λ0/2）では膜が無いのと同じ
        let rh = fresnel_coated(1.0, 1.5, 1.0, COAT_LAMBDA / 2.0, 1);
        assert!((rh - r).abs() < 1e-9, "{rh} {r}");
        // 全反射
        assert_eq!(fresnel_coated(1.5, 1.0, 0.5, 550.0, 1), 1.0);
        // 3 層: 単層の膜を特性行列で求めると Airy の式と同じ
        for &(c, l) in &[(1.0, 550.0), (0.7, 450.0), (0.3, 680.0)] {
            let a = fresnel_coated(1.0, 1.62, c, l, 1);
            let m = multilayer(1.0, 1.62, c, l, &[(COAT_N, 0.25)]);
            assert!((a - m).abs() < 1e-12, "{a} {m}");
        }
        // 3 層は可視の広い範囲で単層より反射が少なく、両側から同じ
        for &l in &[450.0, 500.0, 550.0, 600.0, 650.0] {
            let m = fresnel_coated(1.0, 1.62, 1.0, l, 2);
            assert!(m < 0.006 && m < fresnel_coated(1.0, 1.62, 1.0, l, 1), "{l}: {m}");
            let (c0, n2): (f64, f64) = (0.8, 1.62);
            let c2 = (1.0 - (1.0 - c0 * c0) / (n2 * n2)).sqrt();
            assert!((fresnel_coated(1.0, n2, c0, l, 2) - fresnel_coated(n2, 1.0, c2, l, 2)).abs() < 1e-12);
        }
        assert_eq!(fresnel_coated(1.5, 1.0, 0.5, 550.0, 2), 1.0);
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
