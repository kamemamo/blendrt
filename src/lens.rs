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
    /// 非球面（段階 112）か円柱面（段階 114）
    pub asph: Option<Asph>,
    /// 次の面までの間隔を動かして、横と縦のピントをそろえる（段階 114）
    pub slide: bool,
    /// 鏡（段階 117）。光は折り返して同じ側へ戻るが、折り返した先の空間を裏返して、いつも +z へ進むように並べる（unfold）。n は鏡の後の媒質
    pub mirror: bool,
    /// 中央の、光を通さない（鏡なら映さない）円の半径（m。段階 117）。0 = なし
    pub hole: f64,
    /// 後ろの媒質が光を吸う濃さ（1/m。段階 117）。長さ d を通ると exp(−absorb d) になる
    pub absorb: f64,
    /// 開け閉めできない絞り（段階 117）
    pub fixed: bool,
    /// ピントを合わせるときに、次の面までの間隔が動く割合（段階 117）。どの面も 0 なら、フィルム（レンズ全体）を動かして合わせる
    pub focus: f64,
    /// ピントを合わせるときに使う光の範囲（絞りの行だけ。絞りの有効径に対する割合で、0 なら絞りいっぱい。段階 119）
    pub core: f64,
}

/// 非球面の形（段階 112）: 高さ = 円錐曲面（円錐定数 k）+ Σ a[j] ρ^(2j+4)、ρ = 光軸からの距離 / 有効径の半径
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Asph {
    pub k: f64,
    /// 4・6・…・16 次の項の、有効径の縁での高さ（m）
    pub a: [f64; 7],
    /// 型の削り跡（玉ねぎボケ）: 輪の間隔と深さ（m）。0 = なし。曲がりへの影響は GPU だけで足す（ピントや焦点距離には効かない小ささ）
    pub turn: [f64; 2],
    /// 横だけに曲がった円柱面（段階 114。アナモルフィック）。ρ を横の距離だけで測る。有効径は円のまま
    pub cyl: bool,
}

impl Asph {
    /// 点 p の ρ
    fn rho(&self, p: &V3) -> f64 {
        if self.cyl { p[0].abs() } else { p[0].hypot(p[1]) }
    }
    /// ρ を測る向きだけを残した位置
    fn arm(&self, p: &V3) -> [f64; 2] {
        [p[0], if self.cyl { 0.0 } else { p[1] }]
    }

    /// 頂点からの高さと傾き dz/dr。有効径の外は、縁の少し先から直線で延ばす（交点を探す途中で外れても飛ばないように）
    fn sag(&self, radius: f64, ap: f64, r: f64) -> (f64, f64) {
        let c = if radius == 0.0 { 0.0 } else { 1.0 / radius };
        let rc = r.min(1.05 * ap);
        let s = (1.0 - (1.0 + self.k) * c * c * rc * rc).max(1e-4).sqrt();
        let (mut z, mut g) = (c * rc * rc / (1.0 + s), c * rc / s);
        let q = rc / ap;
        for (j, a) in self.a.iter().enumerate() {
            let n = 2 * j as i32 + 4;
            z += a * q.powi(n);
            g += n as f64 * a / ap * q.powi(n - 1);
        }
        (z + g * (r - rc), g)
    }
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
const PRESETS: [(u32, &str, &str); 15] = [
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
        "# 貼り合わせ 1 組（ベス単と同じ形）。F9 で収差がおさまるように設計し、F4 まで開けて球面収差をわざと残す。ピントは、絞った光（有効径の 60%）で芯に合わせる
0 14.0018 0 18.8 core=0.6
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
    (
        10,
        "非球面 50mm F1.2",
        "# 5 枚玉。いちばん前と後ろの面が非球面（k・a4〜 は mm の単位の係数、turn は型の削り跡の輪の間隔 mm と深さ nm）
# tools/lens_asph.py で設計した（製品の写しではない）
-53.0327 13.0025 N-LASF31A 52.53 a4=-2.747261e-06 a6=-1.437281e-09 a8=9.475751e-13 a10=-1.379506e-15 turn=2.8,350
-41.5343 0.3944 1 57.44
31.3683 11.984 N-LASF31A 43.95
-956.6632 3.2994 SF6 40.92
28.2524 6.2503 1 32.46
0 2.0256 0 29.18
-83.2605 10.0804 SF6 31.19
56.2924 13.0001 N-LASF31A 28.69
-48.8129 0.0 1 27.84 a4=5.131078e-06 a6=-3.890660e-09 a8=1.121420e-11 a10=7.514423e-15 turn=2.2,300
",
    ),
    (
        11,
        "アナモルフィック 50mm F2（2 倍）",
        "# 前の 6 面が、横だけに曲がった円柱面（cyl=x）。横の画角を 2 倍に広げて、横だけを半分に縮めて写す
# tools/lens_ana.py で設計した（製品の写しではない）。slide=1 の間隔を動かして、近くでも縦と横のピントをそろえる
-85.1831 2.9998 N-LAK14 51.52 cyl=x
43.7575 6.02039 SF57 49.48 cyl=x
85.9935 59.3439 1 48.27 cyl=x slide=1
-1831.44 4.15494 N-LASF44 30.67 cyl=x
-48.8768 2.99998 SF6 30.02 cyl=x
-101.229 3 1 29.53 cyl=x
# ここから後ろは、1 番のダブルガウス 50mm F2 と同じ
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
        12,
        "反射望遠 500mm F6.7",
        "# US patent 4,666,259（日本光学、1984 年出願。期限切れ）の実施例 2。有効径と中央の遮りは、光の通る所を調べて決めた
# 曲率半径と間隔は特許の表のまま（鏡の後は、光が戻るので間隔が負になる）
405.4 9.5 1.5168 77 64.1
# ピントは、前の玉と副鏡を一緒に前へ出して合わせる（focus=1 の 3 つの間隔が、同じだけ広がる）
-405.4 2.95 1 77
# 副鏡の裏: ここで中央が遮られて、輪のボケになる。絞りは開け閉めできない
0 44.2 0 73.47 hole=36 fixed=1 focus=1
# 主鏡（裏面鏡）
-103.6 11 1.5168 77 64.1
-165.4 -11 1.5168 77 64.1 mirror=1 hole=31
-103.6 -41.2 1 77 focus=1
# 副鏡（裏面鏡）
-59.5 -3 1.5168 33.4 64.1
-93.99 3 1.5168 33.4 64.1 mirror=1
-59.5 24.6 1 33.4 focus=1
45.92 1.8 1.7552 25 27.5
20.5 9.2 1 23
-41.819 0.95 1.77279 24 49.4
32.2 4.65 1.7847 26 26.1
# 主鏡の中央の、銀のない所を通り抜ける
-103.6 11 1.5168 27 64.1
-165.4 0.3 1 30
42.2 5.6 1.5168 31 64.1
83.265 0 1 31
",
    ),
    (
        13,
        "STF 135mm F2.8",
        "# 特開 2012-128151（キヤノン。取り下げ）の実施例 1。有効径は、光の通る所を調べて決めた
65.559 11.5 1.4875 58 70.3
-2649.673 0.15 1 57
45.1 4.81 1.8373 52 36.6
27.2 22.1 1.6477 44 56.7
120.278 1.7 1 36
-7574.62 5 1.5528 35 45.6
26.193 6.87 1 27.5
0 1.5 0 24.98
# 黒い液体と透明な液体。境目が丸いので、黒い液体は縁ほど厚く、ボケの縁が溶ける
0 1.3 1.4309 27 52.0 absorb=0.40
20.5 9.3 1.4070 27.6 57.0
0 1 1 29
0 13 1.4220 29.6 49.5
-20.5 4.6 1.4097 31 50.7
0 2.78 1 34
211.282 9.95 1.6375 35 42.7
-36.143 2.01 1 36
-39.375 5 1.6391 36 33.7
-160.498 0 1 37
",
    ),
    (
        14,
        "広角 35mm F1.4",
        "# US patent 3,576,360（日本光学・清水義之、1967 年出願。期限切れ）の実施例 1（焦点距離 100 の表のまま）
# 有効径と、7 番目の面の後ろの絞りの位置は、光の通る所を調べて決めた
129.722 5.833 1.56883 132 56.0
71.111 12.222 1 100
138.889 5.833 1.54814 104 45.9
73.333 24.444 1 100
107.778 23.611 1.80411 96 46.4
-116.667 44.444 1.50137 94 56.5
432.031 8 1 84
0 14.222 0 71.4
-74.194 12.222 1.80411 78 46.4
-52.778 2.778 1.78470 82 26.1
515.056 4.722 1 88
-314.667 11.111 1.77250 92 49.5
-87.5 0.139 1 94
-2777.778 10.556 1.77250 94 49.5
-151.25 0.139 1 100
291.669 9.444 1.71300 100 53.9
-304.097 0 1 100
",
    ),
    (
        15,
        "ゾナー型 50mm F2",
        "# 独特許 570,983（Zeiss Ikon・Bertele、1931 年。期限切れ）の実施例 1（焦点距離 100 の表のまま）
# 6 枚を 3 組に貼り合わせて、空気に触れる面を 6 つに減らした標準レンズ。有効径と絞りの位置は、光の通る所を調べて決めた
57 8 1.6185 54 60.5
146.3 0.4 1 53
36.2 10 1.6711 50 47.3
110 6 1.4645 47 65.7
-300 6.8 1.6890 43 31.2
23.7 7.5 1 31.6
0 7.5 0 29.04
200 2 1.5647 34 55.8
30.7 12 1.6711 37 47.3
-152.14 0 1 37
",
    ),
    (
        16,
        "マクロ 100mm F2.8",
        "# US patent 4,653,876（旭光学、1984 年出願。期限切れ）の実施例 1。有効径と絞りの位置は、光の通る所を調べて決めた
# 前の組（1〜9 番目の面）だけを前へ出してピントを合わせ、後ろの組は動かない。間隔が 7.85 から 64.46 まで広がると等倍になる
0 5 1.8061 42 40.9
-131.03 0.1 1 42
32.996 6.74 1.691 38 54.8
102.824 6.66 1 36
-99.32 2 1.69895 31 30.1
30.282 6.6 1 28
0 6.6 0 26.41
189.195 3 1.5927 31 35.3
37.149 7.8 1.67003 33 47.3
-46.681 7.85 1 33 focus=1
2379.272 5 1.6393 35 44.9
-50.723 6.02 1 35
-39.034 2.3 1.79952 31 42.2
60.801 5.93 1 32
48.573 5.13 1.5927 37 35.3
382.221 0 1 37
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
/// 曲率半径 0・屈折率 0 の行が絞り。屈折率の代わりに GLASS の名前も書ける（アッベ数は要らない）。
/// 行の後ろに書ける欄（段階 117）: mirror=1（鏡。屈折率は鏡の後の媒質、鏡の後の間隔は光が戻るなら負）、hole=直径（中央の遮り）、
/// absorb=濃さ（後ろの媒質が光を吸う。1/mm）、fixed=1（開け閉めできない絞り）、core=割合（絞りの行。有効径のこの割合に絞った光でピントを合わせる）、
/// focus=割合（ピントを合わせるときに、この間隔をその割合で広げる）
pub fn parse(text: &str) -> Result<LensDesign> {
    let mut surf = Vec::new();
    for (ln, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("");
        let mut disp = [0.0; 2];
        let mut asph: Option<Vec<(String, String)>> = None;
        let mut slide = false;
        let (mut mirror, mut hole, mut absorb, mut fixed, mut focus, mut core) = (false, "0", "0", false, "0", "0");
        let v: Vec<f64> = line
            .split_whitespace()
            .filter(|t| match t.split_once('=') {
                Some((k, v)) if k.eq_ignore_ascii_case("slide") => {
                    slide = v != "0";
                    false
                }
                Some((k, v)) if ["mirror", "hole", "absorb", "fixed", "focus", "core"].contains(&k.to_ascii_lowercase().as_str()) => {
                    match k.to_ascii_lowercase().as_str() {
                        "mirror" => mirror = v != "0",
                        "hole" => hole = v,
                        "absorb" => absorb = v,
                        "focus" => focus = v,
                        "core" => core = v,
                        _ => fixed = v != "0",
                    }
                    false
                }
                Some((k, v)) => {
                    asph.get_or_insert_default().push((k.to_ascii_lowercase(), v.to_string()));
                    false
                }
                None => true,
            })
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
        let asph = match asph {
            Some(_) if n == 0.0 => bail!("{} 行目: 絞りは非球面にできません", ln + 1),
            Some(kv) => Some(parse_asph(&kv, v[3] * 0.5).with_context(|| format!("{} 行目", ln + 1))?),
            None => None,
        };
        let num = |t: &str| t.parse::<f64>().ok().filter(|v| *v >= 0.0).with_context(|| format!("{} 行目: 「{t}」は 0 以上の数ではありません", ln + 1));
        let (hole, absorb) = (num(hole)?, num(absorb)?);
        if asph.is_some() && (mirror || hole > 0.0 || absorb > 0.0) {
            bail!("{} 行目: 非球面と円柱面には、mirror・hole・absorb を使えません", ln + 1);
        }
        if absorb > 0.0 && (mirror || n == 0.0) || n == 0.0 && mirror {
            bail!("{} 行目: mirror・absorb・絞りは、同じ行に書けません", ln + 1);
        }
        if hole >= v[3] {
            bail!("{} 行目: hole（中央の遮り）が有効径より大きいです", ln + 1);
        }
        if fixed && n != 0.0 {
            bail!("{} 行目: fixed は絞りの行だけに使えます", ln + 1);
        }
        let focus = focus.parse::<f64>().with_context(|| format!("{} 行目: 「{focus}」を数として読めません", ln + 1))?;
        let core = core.parse::<f64>().with_context(|| format!("{} 行目: 「{core}」を数として読めません", ln + 1))?;
        if !(0.0..=1.0).contains(&core) || core > 0.0 && n != 0.0 {
            bail!("{} 行目: core は絞りの行に、0〜1 で書いてください", ln + 1);
        }
        surf.push(Surface {
            focus,
            core,
            mirror,
            hole: hole * 0.5e-3,
            absorb: absorb * 1e3,
            fixed,
            asph,
            slide,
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
    if surf.iter().filter(|s| s.slide).count() > 1 {
        bail!("slide（動かす間隔）が 2 つ以上あります");
    }
    if surf.iter().filter(|s| s.is_stop()).count() > 1 {
        bail!("絞り（屈折率 0 の行）が 2 つ以上あります");
    }
    if surf.last().is_some_and(|s| s.n > 1.0) {
        bail!("最後の面の後ろ（フィルム側）がガラスになっています");
    }
    unfold(&mut surf)?;
    Ok(LensDesign { name: String::new(), surf })
}

/// 鏡で折り返した先を裏返して、光がいつも +z へ進む並びにする（段階 117）。鏡を通るたびに z の向きが逆になるので、
/// 奇数回折り返した所の曲率半径と間隔の符号を変える。こうすると、射出瞳や灯の側の表も、鏡のないレンズと同じに作れる
fn unfold(surf: &mut [Surface]) -> Result<()> {
    if !surf.iter().any(|s| s.mirror) {
        return Ok(());
    }
    if surf.windows(2).any(|w| w[1].mirror && w[0].absorb > 0.0) {
        bail!("鏡のすぐ前の媒質には、absorb を使えません");
    }
    let mut sign = 1.0;
    for (i, s) in surf.iter_mut().enumerate() {
        s.radius *= sign;
        if sign < 0.0 && s.asph.is_some() {
            bail!("鏡で折り返している間には、非球面と円柱面を置けません");
        }
        if s.mirror {
            sign = -sign;
        }
        s.thick *= sign;
        if s.thick < 0.0 {
            bail!("{} 番目の面: 間隔の向きが、光の進む向きと逆です（鏡で折り返すたびに符号が変わります）", i + 1);
        }
    }
    if sign < 0.0 {
        bail!("鏡が奇数枚で、光がシーンの側へ戻ってしまいます");
    }
    Ok(())
}

/// 非球面の欄: cyl=x（横だけに曲がった円柱面。段階 114）、k=円錐定数、a4=〜a16=（mm の単位の係数。ふつうの非球面の式と同じ）、turn=輪の間隔 mm,深さ nm
fn parse_asph(kv: &[(String, String)], ap_mm: f64) -> Result<Asph> {
    let num = |t: &str| t.parse::<f64>().with_context(|| format!("「{t}」を数として読めません"));
    let mut a = Asph::default();
    for (k, v) in kv {
        match k.as_str() {
            "k" => a.k = num(v)?,
            "cyl" if v.eq_ignore_ascii_case("x") => a.cyl = true,
            "cyl" => bail!("cyl は「cyl=x」（横だけに曲がった円柱面）です"),
            "turn" => {
                let (p, d) = v.split_once(',').context("turn は「輪の間隔 mm,深さ nm」です")?;
                a.turn = [num(p)? * 1e-3, num(d)? * 1e-9];
                if a.turn[0] <= 0.0 {
                    bail!("turn の輪の間隔が 0 以下です");
                }
            }
            _ => match k.strip_prefix('a').and_then(|n| n.parse::<i32>().ok()) {
                Some(n) if (4..=16).contains(&n) && n % 2 == 0 => a.a[(n / 2 - 2) as usize] = num(v)? * ap_mm.powi(n) * 1e-3,
                _ => bail!("「{k}=」は分かりません（k・a4〜a16・turn・cyl が使えます）"),
            },
        }
    }
    Ok(a)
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
        if s.mirror {
            return self.mirror_at(i, o, d, check);
        }
        // 中央の遮り（段階 117）
        let blocked = |p: &V3| check && s.hole > 0.0 && p[0] * p[0] + p[1] * p[1] < s.hole * s.hole;
        if s.asph.is_some() {
            let (p, nrm) = self.hit_asph(i, o, d)?;
            if check && p[0] * p[0] + p[1] * p[1] > s.ap * s.ap {
                return None;
            }
            let (n1, n2) = if d[2] < 0.0 { (self.n_after(i, lam), self.n_before(i, lam)) } else { (self.n_before(i, lam), self.n_after(i, lam)) };
            return refract(d, nrm, n1 / n2).map(|d2| (p, d2));
        }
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
            if blocked(&p) {
                return None;
            }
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
        if blocked(&p) || check && p[0] * p[0] + p[1] * p[1] > s.ap * s.ap {
            return None;
        }
        let mut nrm = norm(add(p, scale(c, -1.0)));
        if dot(nrm, d) > 0.0 {
            nrm = scale(nrm, -1.0);
        }
        let (n1, n2) = if d[2] < 0.0 { (self.n_after(i, lam), self.n_before(i, lam)) } else { (self.n_before(i, lam), self.n_after(i, lam)) };
        refract(d, nrm, n1 / n2).map(|d2| (p, d2))
    }

    /// 鏡 i で反射させ、折り返した先の空間を裏返す（段階 117。pathtrace.metal の lens_mirror と同じ）。
    /// フィルムの側から来る光線には、鏡も裏返って見えるので、曲率半径の符号が逆になる
    fn mirror_at(&self, i: usize, o: V3, d: V3, check: bool) -> Option<(V3, V3)> {
        let (s, zi) = (&self.surf[i], self.z[i]);
        let r = if d[2] < 0.0 { -s.radius } else { s.radius };
        let (p, nrm) = if r == 0.0 {
            let t = (zi - o[2]) / d[2];
            (add(o, scale(d, (t > 0.0).then_some(t)?)), [0.0, 0.0, -d[2].signum()])
        } else {
            let c = [0.0, 0.0, zi + r];
            let oc = add(o, scale(c, -1.0));
            let b = dot(oc, d);
            let disc = b * b - (dot(oc, oc) - r * r);
            if disc < 0.0 {
                return None;
            }
            let t = if (d[2] > 0.0) == (r > 0.0) { -b - disc.sqrt() } else { -b + disc.sqrt() };
            let p = add(o, scale(d, (t > 0.0).then_some(t)?));
            let n = norm(add(p, scale(c, -1.0)));
            (p, if dot(n, d) > 0.0 { scale(n, -1.0) } else { n })
        };
        let r2 = p[0] * p[0] + p[1] * p[1];
        if check && (r2 > s.ap * s.ap || r2 < s.hole * s.hole) {
            return None;
        }
        let e = add(d, scale(nrm, -2.0 * dot(nrm, d)));
        // 折り返さなかった（すれすれの）光線は捨てる
        (e[2] * d[2] < 0.0).then(|| ([p[0], p[1], 2.0 * zi - p[2]], [e[0], e[1], -e[2]]))
    }

    /// 非球面の面 i との交点と、光線に向き合う法線（頂点の平面から始めるニュートン法。pathtrace.metal の lens_hit_asph と同じ）
    fn hit_asph(&self, i: usize, o: V3, d: V3) -> Option<(V3, V3)> {
        let s = &self.surf[i];
        let a = s.asph.as_ref()?;
        let mut t = (self.z[i] - o[2]) / d[2];
        for _ in 0..20 {
            let p = add(o, scale(d, t));
            let (r, m) = (a.rho(&p), a.arm(&p));
            let (z, g) = a.sag(s.radius, s.ap, r);
            let gr = if r > 0.0 { g / r } else { 0.0 };
            let dt = (p[2] - self.z[i] - z) / (d[2] - gr * (m[0] * d[0] + m[1] * d[1]));
            t -= dt;
            if !t.is_finite() {
                return None;
            }
            if dt.abs() < 1e-13 {
                break;
            }
        }
        if t <= 0.0 {
            return None;
        }
        let p = add(o, scale(d, t));
        let (r, m) = (a.rho(&p), a.arm(&p));
        let (z, g) = a.sag(s.radius, s.ap, r);
        if (p[2] - self.z[i] - z).abs() > 1e-9 {
            return None; // 当たらない
        }
        let gr = if r > 0.0 { g / r } else { 0.0 };
        let n = norm([-gr * m[0], -gr * m[1], 1.0]);
        Some((p, if dot(n, d) > 0.0 { scale(n, -1.0) } else { n }))
    }

    /// フィルム側からシーン側へ、面 [from, 0] をたどる
    fn trace_back(&self, mut o: V3, mut d: V3, from: usize, lam: f64, check: bool) -> Option<(V3, V3)> {
        for i in (0..=from).rev() {
            (o, d) = self.refract_at(i, o, d, lam, check)?;
        }
        Some((o, d))
    }

    /// trace_back と同じにたどり、途中の媒質を通り抜けた光の割合を返す（段階 117）
    fn transmit_back(&self, mut o: V3, mut d: V3, lam: f64) -> Option<(V3, f64)> {
        let mut a = 0.0;
        for i in (0..self.surf.len()).rev() {
            let (p, e) = self.refract_at(i, o, d, lam, true)?;
            // 鏡では p が裏返っているが、鏡の後の媒質は吸わない（parse で確かめる）
            a += self.surf[i].absorb * dot(add(p, scale(o, -1.0)), add(p, scale(o, -1.0))).sqrt();
            (o, d) = (p, e);
        }
        Some((d, (-a).exp()))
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

    /// 横だけに曲がった面があるか（段階 114）
    fn anamorphic(&self) -> bool {
        self.surf.iter().any(|s| s.asph.is_some_and(|a| a.cyl))
    }

    /// 横の圧縮の倍率（縦の焦点距離 / 横の焦点距離。段階 114）
    fn squeeze(&self) -> f64 {
        if !self.anamorphic() {
            return 1.0;
        }
        let h = 1e-6 * self.surf[0].ap.max(1e-3);
        let run = |o: V3| self.trace_fwd(o, [0.0, 0.0, 1.0], 587.6, false).map(|(_, d)| d);
        match (run([h, 0.0, -1.0]), run([0.0, h, -1.0])) {
            (Some(x), Some(y)) if x[0] < 0.0 && y[1] < 0.0 => (x[0] / x[2]) / (y[1] / y[2]),
            _ => 1.0,
        }
    }

    /// slide の間隔を動かして、入射瞳から focus の距離の点の、横のピントと縦のピントをそろえる（段階 114）。
    /// 円柱面の組は、近くの物では横と縦のピントがずれる。実物も、組の間隔を動かすなどして合わせている。そろえられなければ false
    fn align_axes(&mut self, focus: f64) -> bool {
        let Some(k) = self.surf.iter().position(|s| s.slide) else { return !self.anamorphic() };
        let t0 = self.surf[k].thick;
        // 隣の面とぶつからない、いちばん狭い間隔
        let edge = |s: &Surface, r: f64| match &s.asph {
            Some(a) => a.sag(s.radius, s.ap, r).0,
            None if s.radius != 0.0 => s.radius - s.radius.signum() * (s.radius * s.radius - r * r).max(0.0).sqrt(),
            None => 0.0,
        };
        let (a, b) = (self.surf[k].clone(), self.surf.get(k + 1).cloned().unwrap_or_else(|| self.surf[k].clone()));
        let tight = (0..=16).map(|i| i as f64 / 16.0).fold(0.0, |m: f64, u| m.max(edge(&a, u * a.ap) - edge(&b, u * b.ap))) + 0.01 * t0;
        let (lo, hi) = (tight, 2.0 * t0);
        // 横のピントの z − 縦のピントの z
        let gap = |l: &mut Lens, t: f64| -> Option<f64> {
            l.surf[k].thick = t;
            for i in 1..l.surf.len() {
                l.z[i] = l.z[i - 1] + l.surf[i - 1].thick;
            }
            let z = l.entrance_pupil().0 - focus;
            let q = l.axis_foci(z)?;
            Some(q[0] - q[1])
        };
        let (mut t_a, Some(mut g_a)) = (t0, gap(self, t0)) else { return false };
        let mut t_b = 0.98 * t0;
        for _ in 0..30 {
            let Some(g_b) = gap(self, t_b) else { break };
            if g_b.abs() < 1e-8 {
                return true;
            }
            if g_b == g_a {
                break;
            }
            let t = (t_b - g_b * (t_b - t_a) / (g_b - g_a)).clamp(lo, hi);
            if t == t_b {
                break; // 端に着いた
            }
            (t_a, g_a, t_b) = (t_b, g_b, t);
        }
        gap(self, t_b).is_some_and(|g| g.abs() < 2e-6)
    }

    /// focus の付いた間隔を動かして、入射瞳から dist の距離の点の像を、無限遠に合わせたときのフィルムの位置に結ばせる（段階 117）。
    /// 狭くなる間隔は、もとの 4 割までしか縮めない（面がぶつからないように）。広がる向きは焦点距離の 2 倍まで。合わせられなければ false
    fn slide_focus(&mut self, dist: f64) -> bool {
        let t0: Vec<f64> = self.surf.iter().map(|s| s.thick).collect();
        let set = |l: &mut Lens, x: f64| {
            for (s, t) in l.surf.iter_mut().zip(&t0) {
                s.thick = t + x * s.focus;
            }
            for i in 1..l.surf.len() {
                l.z[i] = l.z[i - 1] + l.surf[i - 1].thick;
            }
        };
        // 最後の面からフィルムまで
        let back = |l: &Lens, d: f64| l.image_of(l.entrance_pupil().0 - d).map(|v| v.1 - l.z[l.rear()]);
        let Some(want) = back(self, 1e5) else { return false };
        let far = 2.0 * self.paraxial_focal().map_or(0.1, |v| v.0);
        let (mut lo, mut hi) = (-far, far);
        for s in self.surf.iter().filter(|s| s.focus != 0.0) {
            let q = 0.4 * s.thick / s.focus.abs();
            if s.focus > 0.0 { lo = lo.max(-q) } else { hi = hi.min(q) }
        }
        let (mut a, mut b) = (0.0, 1e-3 * hi.min(-lo));
        let Some(mut ga) = back(self, dist).map(|v| v - want) else { return false };
        for _ in 0..30 {
            set(self, b);
            let Some(gb) = back(self, dist).map(|v| v - want) else { break };
            if gb.abs() < 1e-8 {
                return true;
            }
            if gb == ga {
                break;
            }
            let c = (b - gb * (b - a) / (gb - ga)).clamp(lo, hi);
            if c == b {
                return false; // 端に着いた
            }
            (a, ga, b) = (b, gb, c);
        }
        set(self, a);
        back(self, dist).is_some_and(|v| (v - want).abs() < 1e-6)
    }

    /// 物体の z の点から入射瞳の中へ向けた光が、横と縦それぞれで最も小さく集まる z。
    /// 絞りの縁で光線が出入りすると値が跳ぶので、入射瞳（横は圧縮の分だけ狭い）の中だけをねらい、縁では切らない
    fn axis_foci(&self, z_obj: f64) -> Option<[f64; 2]> {
        let (z_ep, m) = self.entrance_pupil();
        let (r, n, sq) = (self.stop_r * m, 24, self.squeeze());
        let (mut ab, mut bb) = ([0.0; 2], [0.0; 2]);
        for j in 0..n * n {
            let [x, y] = [j % n, j / n].map(|v| (v as f64 + 0.5) / n as f64 * 2.0 - 1.0);
            if x * x + y * y > 1.0 {
                continue;
            }
            let aim = norm([x * r / sq, y * r, z_ep - z_obj]);
            // 遠くの点は、レンズの近くまで進めてからたどる（桁落ちを避ける）
            let near = scale(aim, ((-0.05 - z_obj) / aim[2]).max(0.0));
            let (o, d) = self.trace_fwd([near[0], near[1], z_obj + near[2]], aim, 587.6, false)?;
            for i in 0..2 {
                let b = d[i] / d[2];
                ab[i] += (o[i] - b * o[2]) * b;
                bb[i] += b * b;
            }
        }
        (bb[0] > 0.0 && bb[1] > 0.0).then(|| [-ab[0] / bb[0], -ab[1] / bb[1]])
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

    /// ピントを合わせるときに使う光の範囲（今の絞りに対する割合。1 なら絞りいっぱい）
    fn core_ratio(&self) -> f64 {
        match self.stop.map(|i| &self.surf[i]) {
            Some(x) if x.core > 0.0 && self.stop_r > 0.0 => (x.core * x.ap / self.stop_r).min(1.0),
            _ => 1.0,
        }
    }

    /// 物体の z（シーン側）の点の像の z: 近軸と、絞りいっぱい（core があれば、その範囲）の光線の二乗平均が最小になる z
    fn image_of(&self, z_obj: f64) -> Option<(f64, f64)> {
        let q = self.core_ratio();
        if q < 1.0 - 1e-9 {
            let mut l = self.clone();
            l.stop_r *= q;
            return l.image_of(z_obj);
        }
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
        let r = r * self.core_ratio();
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
fn solve_pose(lens: &Lens, p: &LensParams, fx: FocusFx, efl: f64, fstop: f64, z_ep: f64, z_film: f64, warnings: &mut Vec<String>) -> Option<Pose> {
    if fx == FocusFx::default() || fstop <= 0.0 {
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
    let tn = (fx.tilt[0] as f64).hypot(fx.tilt[1] as f64);
    let mut a = [0.0; 2];
    if tn > 0.0 {
        let u = fx.tilt.map(|v| v as f64 / tn);
        let axis = [-u[1], u[0]];
        // 傾きの tan が t の面の上の 2 点の像が、フィルム（z が同じ）に乗るレンズの角度
        let solve = |t: f64| -> Option<f64> {
            // 写る範囲の中の点で合わせる（反射望遠のような狭い画角では、0.12 は外になる。段階 117）
            let h = 0.12f64.min(0.5 / t).min(0.5 * p.film_half[0].max(p.film_half[1]) as f64 / efl);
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
    let f1 = match fx.pull {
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
    /// 玉ねぎボケの強さ（非球面の削り跡の深さの倍率。1 = 設計データの値。段階 112）
    pub onion: f32,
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
    /// 面ごとに (頂点の z, 曲率半径, 有効径の半径, d 線の屈折率)（絞りは 半径 0・屈折率 0、鏡は屈折率が負）
    pub surf: Vec<[f32; 4]>,
    /// 面ごとの分散の係数 (b, c)（分散を使わないなら 0）
    pub disp: Vec<[f32; 2]>,
    /// 面ごとの非球面の形
    pub asph: Vec<Option<Asph>>,
    /// x フィルムの半幅, y 半高, z 瞳の表の半径の上限, w フィルムの z
    pub film: [f32; 4],
    /// x 面の数, y 絞りの半径, z 後ろの面の頂点の z, w 明るさの正規化（中心の画素が 1 になる倍率）
    pub info: [f32; 4],
    /// x 入射瞳の z（カメラの位置）, y 1 = 波長を選ぶ, z front の sin の上限, w front が使える、灯までの最短の距離
    pub info2: [f32; 4],
    /// フィルムの中心からの距離ごとの、後ろの面の頂点の平面での射出瞳の範囲 (x0, y0, x1, y1)
    pub pupil: Vec<[f32; 4]>,
    /// 灯の側から光線を出すときの的（段階 113）: 灯の見える向きの sin（0〜info2.z）ごとの、入射瞳の平面での範囲
    /// (x0, y0, x1, y1)。灯の向きを +x に回した座標
    pub front: Vec<[f32; 4]>,
    /// 横と縦で違うレンズ（段階 114）の表の範囲: xy フィルムの右上の 1/4 の広がり（m。pupil を 8×8 の升に分ける）、
    /// zw 灯の見える向き（横・縦の sin）の広がり（front を 8×6 の升に分ける）。0 = 丸いレンズ
    pub cell: [f32; 4],
    /// 横の圧縮の倍率（丸いレンズでは 1）
    pub squeeze: f32,
    /// 面ごとの (中央の遮りの半径（m）, 後ろの媒質の濃さ（1/m）)（段階 117）
    pub extra: Vec<[f32; 2]>,
    /// 絞りが動かないので、羽根の形は使わない（段階 117）
    pub round: bool,
    /// 本当に通る光の量で表した F 値（段階 117。中央の遮りと、黒い媒質の分だけ F 値より大きい）
    pub tstop: f32,
    /// アオリとピント送り（Uniforms の lens_pose）と、レンズの傾き（度）
    pub pose: [[f32; 4]; 2],
    pub tilt_deg: f32,
    /// 決めた値（README・ログ用）: 実効 F 値、焦点距離（m）、近軸のピント位置と使ったピント位置の差（m）
    pub fstop: f32,
    pub efl: f32,
    pub focus_shift: f32,
    pub warnings: Vec<String>,
}

/// front の数
pub const FRONT_N: usize = 48;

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
    // ゴーストと玉ねぎボケの設定は用意する値に関係しないので、比べる前に除く
    let mut key = p.clone();
    key.spec.ghost = Ghost::default();
    key.spec.onion = 1.0;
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
        .map(|x| {
            let asph = x.asph.map(|a| Asph { a: a.a.map(|v| v * s), turn: a.turn.map(|v| v * s), ..a });
            Surface { radius: x.radius * s, thick: x.thick * s, ap: x.ap * s, hole: x.hole * s, absorb: x.absorb / s, asph, ..x.clone() }
        })
        .collect();
    let mut lens = Lens::new(surf);
    let fixed = lens.stop.is_some_and(|i| lens.surf[i].fixed);
    let p_shape = if fixed { StopShape::ROUND } else { p.shape };
    lens.shape = p_shape;
    let dispersion = p.spec.dispersion && lens.surf.iter().any(|x| x.disp != [0.0; 2]);
    if !p.spec.dispersion {
        for x in &mut lens.surf {
            x.disp = [0.0; 2];
        }
    }
    let (efl, _) = lens.paraxial_focal().context("焦点距離が求まりません")?;

    // 2. 絞り: F 値 = 焦点距離 / 入射瞳の直径
    let (mut z_ep, m_ep) = lens.entrance_pupil();
    let max_r = lens.stop_r;
    let mut fstop_eff = 0.0;
    if lens.stop.is_some() {
        let want = p.fstop.unwrap_or(64.0).max(0.1) as f64;
        let r = efl / (2.0 * want * m_ep);
        let open = efl / (2.0 * max_r * m_ep);
        if fixed {
            // 反射望遠: 絞りを開け閉めできない
            if p.fstop.is_none() || (open / want - 1.0).abs() > 0.03 {
                warnings.push(format!("レンズ「{}」は絞りを変えられないので、いつも F{open:.1} で描きます", design.name));
            }
        } else if r > max_r * 1.001 {
            warnings.push(format!("レンズ「{}」は F{:.2} より明るくできないので、F{:.2} で描きます", design.name, open, open));
            lens.stop_r = max_r;
        } else {
            lens.stop_r = r.min(max_r);
        }
        fstop_eff = efl / (2.0 * lens.stop_r * m_ep);
    } else {
        warnings.push(format!("レンズ「{}」に絞り（屈折率 0 の行）が無いので、F 値は効きません", design.name));
    }

    // アナモルフィック（段階 114）: フィルムの横幅は、圧縮の倍率で割る（仕上げの絵では横に伸ばしたことになる）
    let ana = lens.anamorphic();
    let sq = lens.squeeze();
    let (film_half, film_extent) = ([p.film_half[0] / sq as f32, p.film_half[1]], [p.film_extent[0] / sq as f32, p.film_extent[1]]);
    let mut fx = p.fx;
    if ana {
        if fx != FocusFx::default() {
            warnings.push(format!("レンズ「{}」では、アオリとピント送りは使えません", design.name));
            fx = FocusFx::default();
        }
        if !lens.align_axes(p.focus.max(1e-3) as f64) {
            warnings.push(format!("レンズ「{}」は、この距離（{:.3} m）では横と縦のピントがそろいません", design.name, p.focus));
        }
        z_ep = lens.entrance_pupil().0;
    }

    // 組を動かしてピントを合わせるレンズ（段階 117）
    if lens.surf.iter().any(|x| x.focus != 0.0) {
        if !lens.slide_focus(p.focus.max(1e-3) as f64) {
            warnings.push(format!("レンズ「{}」は、組を動かしても {:.3} m に合わないので、残りはフィルムを動かして合わせます", design.name, p.focus));
        }
        z_ep = lens.entrance_pupil().0;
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
    let pose = solve_pose(&lens, p, fx, efl, fstop_eff, z_ep, z_film, &mut warnings);
    let ext = film_extent.map(|v| v as f64);
    // フィルムの上の点の、光軸からの距離 r とレンズ座標の z
    let mut r_max = ext[0].hypot(ext[1]) * 1.001;
    let mut zr = vec![[f64::INFINITY, f64::NEG_INFINITY]; PUPIL_N];
    if let Some(po) = &pose {
        let mut pts = Vec::new();
        // ピント送りの途中のフィルムも入れる（始めと終わりだけでは、大きく傾けて大きく送るときに、途中でだけ通る所がもれる。段階 117）
        let nt = if po.film[0] == po.film[1] { 0 } else { 8 };
        for it in 0..=nt {
            let t = it as f64 / nt.max(1) as f64;
            let f = add(scale(po.film[0], 1.0 - t), scale(po.film[1], t));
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
    wide.stop_r = lens.stop_r * p_shape.inv_ratio.max(1.0) as f64;
    // 範囲 [x0, y0, x1, y1] を n×n の格子で調べ、光が抜けた点の範囲を返す（バケツの中の 8 つ（粗いときは 3 つ）のフィルムの点の合わせ）
    let nf = if p.draft { 3 } else { 8 };
    // フィルムの点は、丸いレンズでは半径 r0〜r1 の +x 軸の上。横と縦で違うレンズでは、升 [x0, y0, x1, y1] の中の格子
    #[derive(Clone, Copy)]
    enum Spot {
        Ring(f64, f64),
        Cell([f64; 4]),
    }
    let scan = |z_film: f64, at: Spot, reg: [f64; 4], n: usize| -> Option<[f64; 4]> {
        let mut bx = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        let (cw, ch) = ((reg[2] - reg[0]) / n as f64, (reg[3] - reg[1]) / n as f64);
        let m = if p.draft { 2 } else { 3 };
        for k in 0..if matches!(at, Spot::Ring(..)) { nf } else { m * m } {
            let [fx, fy] = match at {
                Spot::Ring(r0, r1) => [r0 + (r1 - r0) * (k as f64 + 0.5) / nf as f64, 0.0],
                Spot::Cell(c) => {
                    let [u, v] = [k % m, k / m].map(|v| v as f64 / (m - 1) as f64);
                    [c[0] + (c[2] - c[0]) * u, c[1] + (c[3] - c[1]) * v]
                }
            };
            let o = [fx, fy, z_film];
            for iy in 0..n {
                for ix in 0..n {
                    let x = reg[0] + cw * (ix as f64 + 0.5);
                    let y = reg[1] + ch * (iy as f64 + 0.5);
                    let d = norm([x - fx, y - fy, z_rear - z_film]);
                    if wide.trace_back(o, d, rear, 587.6, true).is_some() {
                        bx = [bx[0].min(x), bx[1].min(y), bx[2].max(x), bx[3].max(y)];
                    }
                }
            }
        }
        (bx[0] <= bx[2]).then_some(bx)
    };
    // 面は曲がっているので、斜めの光は、頂点の平面で有効径の円の外を通っても面の中に当たる。面の縁の深さの分だけ広く探す（段階 113。
    // 円の中に限っていたときは、画面の端が暗くなりすぎていた）
    let rs = &lens.surf[rear];
    let sag = match &rs.asph {
        Some(a) => a.sag(rs.radius, rs.ap, rs.ap).0,
        None if rs.radius != 0.0 => rs.radius.abs() - (rs.radius * rs.radius - rs.ap * rs.ap).max(0.0).sqrt(),
        None => 0.0,
    };
    let lim = ap_r + sag.abs() * (r_max + ap_r) / (dz - sag.abs()).max(0.2 * dz);
    let full = [-lim, -lim, lim, lim];
    let boxes = |z: f64, at: Spot| -> [f32; 4] {
        // 粗い格子で探し（絞りを小さくして見つからなければ細かくして）、見つけた範囲の中を 2 回測り直して詰める
        let n0 = if p.draft { 40 } else { 96 };
        let (mut bx, mut cell) = match scan(z, at, full, n0) {
            Some(bx) => (bx, 2.0 * lim / n0 as f64),
            None => match scan(z, at, full, 384) {
                Some(bx) => (bx, 2.0 * lim / 384.0),
                None => return [0.0, 0.0, -1.0, -1.0],
            },
        };
        for _ in 0..if p.draft { 1 } else { 2 } {
            let reg = [bx[0] - 2.0 * cell, bx[1] - 2.0 * cell, bx[2] + 2.0 * cell, bx[3] + 2.0 * cell];
            let n = if p.draft { 24 } else { 64 };
            if let Some(b2) = scan(z, at, reg, n) {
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
            if ana {
                // 横と縦で違うので、フィルムの右上の 1/4 を 8×8 の升に分ける（ほかの 3 つは折り返し）
                let [w, h] = ext.map(|v| v * 1.001 / 8.0);
                let (i, j) = ((b % 8) as f64, (b / 8) as f64);
                return boxes(z_film, Spot::Cell([i * w, j * h, (i + 1.0) * w, (j + 1.0) * h]));
            }
            if pose.is_none() || zr[b][0] > zr[b][1] {
                return boxes(z_film, Spot::Ring(r0, r1));
            }
            // 傾いた・動くフィルムでは、同じ r でも z が変わるので、両端の範囲を合わせる
            let (p, q) = (boxes(zr[b][0], Spot::Ring(r0, r1)), boxes(zr[b][1], Spot::Ring(r0, r1)));
            match (p[2] > p[0], q[2] > q[0]) {
                (true, true) => [p[0].min(q[0]), p[1].min(q[1]), p[2].max(q[2]), p[3].max(q[3])],
                (true, false) => p,
                _ => q,
            }
        })
        .collect();

    // 灯の側から光線を出すときの的（段階 113）: フィルムから瞳の範囲を通してシーンへ出した光線をすべて調べ、近い灯から遠い灯までの、
    // どの距離の点から来た光にも足りる範囲にする
    // マクロ（段階 117）では、ピントの距離の少し手前からの灯も受け持つ
    let mut near = 6.0 * efl;
    if lens.surf.iter().any(|x| x.focus != 0.0) {
        near = near.min(0.8 * p.focus.max(1e-3) as f64);
    }
    let (front, front_s, cell) = if ana { ana_front(&wide, &pupil, ext, z_film, z_ep, near, p.draft) } else {
    let front_hits: Vec<(f64, f64, f64)> = {
        let (nr, ng) = if p.draft { (48, 20) } else { (128, 40) };
        (0..nr)
            .into_par_iter()
            .flat_map_iter(|k| {
                let r = r_max * k as f64 / (nr - 1) as f64;
                let b = ((r / r_max * PUPIL_N as f64) as usize).min(PUPIL_N - 1);
                let bx = pupil[b].map(|v| v as f64);
                let zs = if pose.is_none() || zr[b][0] > zr[b][1] { [z_film; 2] } else { zr[b] };
                let mut out = Vec::new();
                for z in if zs[0] == zs[1] { &zs[..1] } else { &zs[..] } {
                    for j in 0..ng * ng {
                        let (ix, iy) = ((j % ng) as f64 / (ng - 1) as f64, (j / ng) as f64 / (ng - 1) as f64);
                        let (x, y) = (bx[0] + (bx[2] - bx[0]) * ix, bx[1] + (bx[3] - bx[1]) * iy);
                        let Some((o, d)) = wide.trace_back([r, 0.0, *z], norm([x - r, y, z_rear - z]), rear, 587.6, true) else { continue };
                        if d[2] >= -1e-3 {
                            continue;
                        }
                        let t = (z_ep - o[2]) / d[2];
                        let q = [o[0] + t * d[0], o[1] + t * d[1]];
                        for dist in [near, 2.0 * near, 6.0 * near, 1e4 * near] {
                            let v = [q[0] + d[0] * dist, q[1] + d[1] * dist, d[2] * dist];
                            let rv = v[0].hypot(v[1]);
                            let (c, s) = if rv > 1e-9 * dist { (v[0] / rv, v[1] / rv) } else { (1.0, 0.0) };
                            out.push((rv / dot(v, v).sqrt(), c * q[0] + s * q[1], (c * q[1] - s * q[0]).abs()));
                        }
                    }
                }
                out
            })
            .collect()
    };
    let front_s = front_hits.iter().fold(0.0, |m: f64, h| m.max(h.0)) * 1.001;
    let mut fb = vec![[f64::INFINITY, f64::NEG_INFINITY, 0.0]; FRONT_N];
    for (s, x, y) in front_hits {
        let b = &mut fb[((s / front_s * FRONT_N as f64) as usize).min(FRONT_N - 1)];
        *b = [b[0].min(x), b[1].max(x), b[2].max(y)];
    }
    // 格子の間の分は、隣の区切りと合わせて、少し広げて補う
    let front = (0..FRONT_N)
        .map(|i| {
            let mut b = fb[i.saturating_sub(1)..(i + 2).min(FRONT_N)]
                .iter()
                .fold([f64::INFINITY, f64::NEG_INFINITY, 0.0], |a: [f64; 3], b| [a[0].min(b[0]), a[1].max(b[1]), a[2].max(b[2])]);
            if b[0] > b[1] {
                return [0.0, 0.0, -1.0, -1.0];
            }
            if i < 2 {
                // 光軸の近くは向きが定まらないので、丸く覆う
                let m = b[0].abs().max(b[1].abs()).max(b[2]);
                b = [-m, m, m];
            }
            let e = if p.draft { 0.1 } else { 0.04 } * (b[1] - b[0]).max(2.0 * b[2]);
            [b[0] - e, -b[2] - e, b[1] + e, b[2] + e].map(|v| v as f32)
        })
        .collect();
    (front, front_s, [0.0; 4])
    };

    // 5. 明るさの正規化: 一様な明るさの空を見たとき、フィルムの中心の値が 1 になるように
    //    （1 サンプルの重み = cos⁴θ × 範囲の面積 / dz²。周辺減光はこの比として残る）
    //    傾けたときも、まっすぐなレンズの中心を 1 とする
    let b0 = if pose.is_some() || ana { boxes(z_film, Spot::Ring(0.0, 1e-9)) } else { pupil[0] };
    if b0[2] <= b0[0] {
        bail!("レンズ「{}」はフィルムの中心に光が届きません", design.name);
    }
    let area0 = (b0[2] - b0[0]) as f64 * (b0[3] - b0[1]) as f64;
    let n = 512;
    let gather = |lens: &Lens| -> f64 { (0..n)
        .into_par_iter()
        .map(|iy| {
            let mut acc = 0.0;
            for ix in 0..n {
                let x = b0[0] as f64 + (b0[2] - b0[0]) as f64 * (ix as f64 + 0.5) / n as f64;
                let y = b0[1] as f64 + (b0[3] - b0[1]) as f64 * (iy as f64 + 0.5) / n as f64;
                let d = norm([x, y, -dz]);
                if let Some((_, t)) = lens.transmit_back([0.0, 0.0, z_film], d, 587.6) {
                    acc += d[2].powi(4) * t;
                }
            }
            acc
        })
        .sum() };
    let sum = gather(&lens);
    // 遮りも吸収もないときとの比から、本当の明るさ（T 値）を求める
    let tstop = if lens.surf.iter().any(|x| x.hole > 0.0 || x.absorb > 0.0) {
        let mut clear = lens.clone();
        for x in &mut clear.surf {
            (x.hole, x.absorb) = (0.0, 0.0);
        }
        fstop_eff * (gather(&clear) / sum).sqrt()
    } else {
        fstop_eff
    };
    let c0 = sum / (n * n) as f64 * area0 / (dz * dz);
    if c0.is_nan() || c0 <= 0.0 {
        bail!("レンズ「{}」はフィルムの中心に光が届きません", design.name);
    }

    let surf_gpu = lens
        .surf
        .iter()
        .zip(&lens.z)
        .map(|(x, &z)| [z as f32, x.radius as f32, x.ap as f32, if x.mirror { -x.n.max(1.0) } else { x.n } as f32])
        .collect();
    let disp = lens.surf.iter().map(|x| if dispersion { x.disp.map(|v| v as f32) } else { [0.0; 2] }).collect();
    Ok(LensGpu {
        surf: surf_gpu,
        disp,
        asph: lens.surf.iter().map(|x| x.asph).collect(),
        film: [film_half[0], film_half[1], r_max as f32, pose.as_ref().map_or(z_film, |q| q.film[0][2] + z_ep) as f32],
        info: [lens.surf.len() as f32, lens.stop_r as f32, z_rear as f32, (1.0 / c0) as f32],
        info2: [z_ep as f32, if dispersion { 1.0 } else { 0.0 }, front_s as f32, near as f32],
        pupil,
        front,
        cell,
        squeeze: sq as f32,
        extra: lens.surf.iter().map(|x| [x.hole as f32, x.absorb as f32]).collect(),
        round: fixed,
        tstop: tstop as f32,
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

/// 横と縦で違うレンズの front（段階 114）: 灯の見える向きの右上の 1/4 を 8×6 の升に分け、升ごとに入射瞳の平面での範囲を求める。
/// 戻り値は (表, sin の上限, LensGpu::cell)
fn ana_front(wide: &Lens, pupil: &[[f32; 4]], ext: [f64; 2], z_film: f64, z_ep: f64, near: f64, draft: bool) -> (Vec<[f32; 4]>, f64, [f32; 4]) {
    use rayon::prelude::*;
    let (nr, ng) = if draft { (12, 12) } else { (32, 24) };
    let (rear, z_rear) = (wide.rear(), wide.z[wide.rear()]);
    let ext = ext.map(|v| v * 1.001);
    let hits: Vec<[f64; 4]> = (0..nr * nr)
        .into_par_iter()
        .flat_map_iter(|k| {
            let [u, v] = [k % nr, k / nr].map(|v| v as f64 / (nr - 1) as f64);
            let bx = pupil[((v * 8.0) as usize).min(7) * 8 + ((u * 8.0) as usize).min(7)].map(|v| v as f64);
            // 像は倒立するので、フィルムの左下から出すと、灯の向きが右上になる
            let f = [-u * ext[0], -v * ext[1], z_film];
            let mut out = Vec::new();
            for j in 0..ng * ng {
                let [a, b] = [j % ng, j / ng].map(|v| v as f64 / (ng - 1) as f64);
                let (x, y) = (-bx[0] - (bx[2] - bx[0]) * a, -bx[1] - (bx[3] - bx[1]) * b);
                let Some((o, d)) = wide.trace_back(f, norm([x - f[0], y - f[1], z_rear - z_film]), rear, 587.6, true) else { continue };
                if d[2] >= -1e-3 {
                    continue;
                }
                let t = (z_ep - o[2]) / d[2];
                let q = [o[0] + t * d[0], o[1] + t * d[1]];
                for dist in [near, 2.0 * near, 6.0 * near, 1e4 * near] {
                    let v = [q[0] + d[0] * dist, q[1] + d[1] * dist, d[2] * dist];
                    let l = dot(v, v).sqrt();
                    let g = [v[0], v[1]].map(|c| if c < 0.0 { -1.0 } else { 1.0 });
                    out.push([v[0].abs() / l, v[1].abs() / l, q[0] * g[0], q[1] * g[1]]);
                }
            }
            out
        })
        .collect();
    let mx = hits.iter().fold([0.0f64; 3], |m, h| [m[0].max(h[0]), m[1].max(h[1]), m[2].max(h[0].hypot(h[1]))]).map(|v| v * 1.001);
    let none = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let join = |a: [f64; 4], b: [f64; 4]| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
    let mut fb = [none; FRONT_N];
    for h in &hits {
        let b = &mut fb[((h[1] / mx[1] * 6.0) as usize).min(5) * 8 + ((h[0] / mx[0] * 8.0) as usize).min(7)];
        *b = join(*b, [h[2], h[3], h[2], h[3]]);
    }
    let front = (0..FRONT_N as i32)
        .map(|k| {
            let mut b = none;
            for (dx, dy) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (x, y) = (k % 8 + dx, k / 8 + dy);
                if (0..8).contains(&x) && (0..6).contains(&y) {
                    b = join(b, fb[(y * 8 + x) as usize]);
                }
            }
            // 軸の上では符号が定まらないので、軸に接する升は、その向きに対称にする
            for i in 0..2 {
                if [k % 8, k / 8][i] == 0 {
                    let m = b[i].abs().max(b[i + 2].abs());
                    (b[i], b[i + 2]) = (-m, m);
                }
            }
            if b[0] > b[2] {
                return [0.0, 0.0, -1.0, -1.0];
            }
            let e = if draft { 0.12 } else { 0.05 };
            let (ex, ey) = (e * (b[2] - b[0]), e * (b[3] - b[1]));
            [b[0] - ex, b[1] - ey, b[2] + ex, b[3] + ey].map(|v| v as f32)
        })
        .collect();
    (front, mx[2], [ext[0], ext[1], mx[0], mx[1]].map(|v| v as f32))
}

impl Lens {
    /// 面 i に当てて屈折（refl なら反射）させ、透過率か反射率を返す（pathtrace.metal の lens_step と同じ）
    fn ghost_step(&self, i: usize, o: V3, d: V3, lam: f64, refl: bool, coat: u32) -> Option<(V3, V3, f64)> {
        let s = &self.surf[i];
        let zi = self.z[i];
        if s.mirror {
            return if refl { None } else { self.mirror_at(i, o, d, true).map(|(p, d)| (p, d, 1.0)) };
        }
        // 来た側の媒質が光を吸う分と、中央の遮り（段階 117）
        let k = if d[2] < 0.0 { s.absorb } else { i.checked_sub(1).map_or(0.0, |j| self.surf[j].absorb) };
        let fade = |p: &V3| if k > 0.0 { (-k * dot(add(*p, scale(o, -1.0)), add(*p, scale(o, -1.0))).sqrt()).exp() } else { 1.0 };
        let (p, nrm) = if s.asph.is_some() {
            let h = self.hit_asph(i, o, d)?;
            if h.0[0] * h.0[0] + h.0[1] * h.0[1] > s.ap * s.ap {
                return None;
            }
            h
        } else if s.radius == 0.0 {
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
                return (p[0].hypot(p[1]) >= s.hole).then_some((p, d, fade(&p)));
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
        if s.hole > 0.0 && p[0].hypot(p[1]) < s.hole {
            return None;
        }
        let t = fade(&p);
        let (n1, n2) = if d[2] > 0.0 { (self.n_before(i, lam), self.n_after(i, lam)) } else { (self.n_after(i, lam), self.n_before(i, lam)) };
        let cosi = -dot(d, nrm);
        let r = fresnel_coated(n1, n2, cosi, lam, if (n1 == 1.0) != (n2 == 1.0) { coat } else { 0 });
        if refl {
            return Some((p, add(d, scale(nrm, 2.0 * cosi)), r * t));
        }
        refract(d, nrm, n1 / n2).map(|d2| (p, d2, (1.0 - r) * t))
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
            let [hole, absorb] = g.extra[i].map(|v| v as f64);
            Surface { radius: r, thick: next - z, n: ior.abs(), disp: [0.0; 2], ap, asph: g.asph[i], slide: false, mirror: ior < 0.0, hole, absorb, fixed: false, focus: 0.0, core: 0.0 }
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
        .filter(|&(a, b)| (a == m || !lens.surf[a].is_stop() && !lens.surf[a].mirror) && !lens.surf[b].is_stop() && !lens.surf[b].mirror)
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
            assert!(efl > 0.005 && efl < 0.51, "{} {efl}", d.name);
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
    fn mirror_and_stf() {
        // 段階 117: 焦点距離と、最後の面から焦点までの距離が特許の値になる
        for (id, f, bf) in [(12, 500.006, 57.457), (13, 135.0, 47.4)] {
            let l = Lens::new(preset(id).unwrap().surf);
            let (efl, zf) = l.paraxial_focal().unwrap();
            assert!((efl * 1e3 - f).abs() < 0.06 && ((zf - l.z[l.rear()]) * 1e3 - bf).abs() < 0.02, "{id} {} {}", efl * 1e3, zf);
        }
        // 逆にたどると元の光線に戻る（鏡の裏返しが、両方の向きでそろっている）
        let l = Lens::new(preset(12).unwrap().surf);
        for (h, a) in [([0.02, 0.01], [0.0, 0.0]), ([-0.012, 0.026], [0.02, -0.01]), ([0.03, -0.015], [-0.01, 0.03])] {
            let d = norm([a[0], a[1], 1.0]);
            let (o, e) = l.trace_fwd([h[0], h[1], -0.01], d, 587.6, true).unwrap();
            assert!(e[2] > 0.0);
            let (p, q) = l.trace_back(add(o, scale(e, 0.05)), scale(e, -1.0), l.rear(), 587.6, true).unwrap();
            let t = (-0.01 - p[2]) / q[2];
            for i in 0..2 {
                assert!((p[i] + t * q[i] - h[i]).abs() < 1e-9 && (q[i] + d[i]).abs() < 1e-9);
            }
        }
        // 中央は副鏡に遮られ、縁は通る
        assert!(l.trace_fwd([0.0, 0.015, -0.01], [0.0, 0.0, 1.0], 587.6, true).is_none());
        assert!(l.trace_fwd([0.0, 0.035, -0.01], [0.0, 0.0, 1.0], 587.6, true).is_some());
        // 用意した値: 輪の分と、黒い液体の分だけ暗い。絞りは変えられない
        let run = |id: u32, fstop: f32| {
            let design = preset(id).unwrap();
            let efl = Lens::new(design.surf.clone()).paraxial_focal().unwrap().0 as f32;
            let half = [0.018, 0.012];
            let spec = LensSpec { design, dispersion: false, focal_mm: efl * 1e3, ghost: Ghost::default(), onion: 1.0 };
            let shape = StopShape { blades: if id == 12 { 6 } else { 0 }, rotation: 0.0, inv_ratio: 1.0 };
            prepare_uncached(&LensParams { spec, fstop: Some(fstop), focus: 10.0, fx: FocusFx::default(), shape, film_half: half, film_extent: half, draft: false }).unwrap()
        };
        let m = run(12, 16.0);
        assert!((m.fstop - 6.7).abs() < 0.02 && m.round && m.warnings.len() == 1, "{} {:?}", m.fstop, m.warnings);
        assert!((m.tstop - 6.7 / (1.0f32 - (36.0f32 / 73.47).powi(2)).sqrt()).abs() < 0.1, "T{}", m.tstop);
        // ピントを合わせても、像の大きさは大きく変わらない（フィルムを動かすだけなら、6.5 m で 1.5 倍になる）
        let mut n = l.clone();
        assert!(n.slide_focus(6.5));
        let (z_ep, _) = n.entrance_pupil();
        let z = z_ep - 6.5;
        let (_, film) = n.image_of(z).unwrap();
        let (o, d) = n.trace_back([0.0, 0.005, film], norm([0.0, -0.005, n.z[n.rear()] - film]), n.rear(), 587.6, false).unwrap();
        let y = (o[1] + d[1] / d[2] * (z - o[2])).abs() / 6.5;
        eprintln!("6.5 m の実効の焦点距離 {:.1} mm、動かした量 {:.2} mm", 5.0 / y, (n.surf[2].thick - l.surf[2].thick) * 1e3);
        assert!((5.0 / y - 500.0).abs() < 60.0, "{}", 5.0 / y);
        let s = run(13, 2.83);
        assert!((s.fstop - 2.8).abs() < 0.04 && (s.tstop - 5.1).abs() < 0.15 && !s.round, "F{} T{}", s.fstop, s.tstop);
        // 絞ると、液体の薄い所だけを通るので、T 値との開きが減る（中心でも 6 割しか通らない）
        let c = run(13, 8.0);
        assert!(c.tstop / c.fstop < 1.38, "F{} T{}", c.fstop, c.tstop);
        // 書き間違い
        for t in ["100 1 1.5 20 mirror=1\n0 1 1 20", "0 1 0 20 absorb=1\n50 0 1 20", "50 1 1.5 20 hole=20\n-50 0 1 20", "50 1 1.5 20 fixed=1\n-50 0 1 20"] {
            assert!(parse(t).is_err(), "{t}");
        }
    }

    #[test]
    fn patent_lenses_and_macro() {
        // 段階 117: 焦点距離と、最後の面から焦点までの距離が特許の値になる（ゾナー型は、特許に後ろの距離が無い）
        for (id, bf) in [(14, 106.44), (15, 48.33), (16, 37.9)] {
            let l = Lens::new(preset(id).unwrap().surf);
            let (efl, zf) = l.paraxial_focal().unwrap();
            assert!((efl * 1e3 - 100.0).abs() < 0.05 && ((zf - l.z[l.rear()]) * 1e3 - bf).abs() < 0.02, "{id} {} {}", efl * 1e3, zf);
        }
        // 開放の明るさ
        for (id, want) in [(14, 1.4), (15, 2.0), (16, 2.8)] {
            let l = Lens::new(preset(id).unwrap().surf);
            let f = l.paraxial_focal().unwrap().0 / (2.0 * l.stop_r * l.entrance_pupil().1);
            assert!((f - want).abs() < 0.02 * want, "{id} F{f}");
        }
        // マクロ: 前の面から 147.35 mm の物に合わせると、特許の等倍の間隔（64.46 mm）になり、同じ大きさに写る
        let base = Lens::new(preset(16).unwrap().surf);
        let k = base.surf.iter().position(|s| s.focus != 0.0).unwrap();
        for dist in [0.17, 0.179, 0.2, 0.3, 0.5, 1.0, 5.0, 100.0] {
            let mut l = base.clone();
            assert!(l.slide_focus(dist), "{dist}");
            let (z_ep, _) = l.entrance_pupil();
            let z = z_ep - dist;
            let film = l.image_of(z).unwrap().1;
            let (o, d) = l.trace_fwd([0.0, 0.001, z], norm([0.0, -0.001, dist]), 587.6, false).unwrap();
            let m = (o[1] + d[1] / d[2] * (film - o[2])).abs() / 0.001;
            eprintln!("マクロ {dist} m: 間隔 {:.2} mm、前の面から物まで {:.1} mm、倍率 {m:.3}", l.surf[k].thick * 1e3, -z * 1e3);
            assert!(((film - l.z[l.rear()]) * 1e3 - 37.9).abs() < 0.1);
            if (l.surf[k].thick * 1e3 - 64.46).abs() < 3.0 {
                assert!((m - 1.0).abs() < 0.06, "{m}");
            }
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
    fn asphere_shapes() {
        // 係数が 0 の非球面は球面と同じ道になる
        let mut a = preset(1).unwrap().surf;
        let b = Lens::new(a.clone());
        a.iter_mut().filter(|s| !s.is_stop()).for_each(|s| s.asph = Some(Asph::default()));
        let a = Lens::new(a);
        let mut n = 0;
        for i in 0..200 {
            let (x, y) = ((i % 20) as f64 / 10.0 - 1.0, (i / 20) as f64 / 5.0 - 1.0);
            let (o, d) = ([x * 0.012, y * 0.012, -0.02], norm([0.1 * y, -0.15 * x, 1.0]));
            match (a.trace_fwd(o, d, 550.0, true), b.trace_fwd(o, d, 550.0, true)) {
                (Some(p), Some(q)) => {
                    n += 1;
                    assert!((0..3).all(|k| (p.0[k] - q.0[k]).abs() < 1e-11 && (p.1[k] - q.1[k]).abs() < 1e-10));
                }
                (None, None) => {}
                _ => panic!("片方だけ通る: {x} {y}"),
            }
        }
        assert!(n > 80);
        // 平らな面から入り、円錐定数 −n² の双曲面から出る平行光は、1 点に集まる（球面なら大きくずれる）
        let miss = |k: &str| {
            let l = Lens::new(parse(&format!("0 8 1.5 40\n-25 0 1 40 {k}")).unwrap().surf);
            let (_, zf) = l.paraxial_focal().unwrap();
            let (o, d) = l.trace_fwd([0.0, 0.012, -0.01], [0.0, 0.0, 1.0], 587.5618, true).unwrap();
            (o[1] + d[1] * (zf - o[2]) / d[2]).abs()
        };
        assert!(miss("k=-2.25") < 1e-8 && miss("k=0") > 1e-3, "{} {}", miss("k=-2.25"), miss("k=0"));
        // 次数ごとの係数は mm の単位で読む: 高さ 1e-5 r⁴ mm
        let a = parse("0 1 1.5 20 a4=1e-5 turn=0.5,10\n0 0 1 20").unwrap().surf[0].asph.unwrap();
        let (z, g) = a.sag(0.0, 0.01, 0.005);
        assert!((z - 6.25e-6).abs() < 1e-12 && (g - 5e-3).abs() < 1e-9 && a.turn == [0.5e-3, 10.0 * 1e-9], "{z} {g} {:?}", a.turn);
        assert!(parse("0 1 1.5 20 a5=1").is_err() && parse("0 1 0 20 k=1").is_err());
    }

    #[test]
    fn asph50_is_sharp() {
        // 段階 112: F1.2 まで開き、軸上の光は瞳いっぱいで 0.05 mm 以内に集まる。非球面の係数を消すと大きくずれる
        let mut l = Lens::new(preset(10).unwrap().surf);
        let (efl, _) = l.paraxial_focal().unwrap();
        let (z_ep, m) = l.entrance_pupil();
        assert!((efl * 1e3 - 50.0).abs() < 0.1, "{}", efl * 1e3);
        assert!((efl / (2.0 * l.stop_r * m) - 1.2).abs() < 0.02, "F{}", efl / (2.0 * l.stop_r * m));
        let miss = |l: &Lens| {
            let (_, film) = l.image_of(z_ep - 100.0).unwrap();
            [0.3, 0.6, 0.8, 0.95, 1.0].iter().fold(0.0f64, |m, h| {
                let (o, d) = l.trace_fwd([0.0, h * efl / 2.4, -0.05], [0.0, 0.0, 1.0], 587.5618, false).unwrap();
                m.max((o[1] + d[1] * (film - o[2]) / d[2]).abs())
            })
        };
        let a = miss(&l);
        l.surf.iter_mut().for_each(|s| s.asph = None);
        let b = miss(&l);
        assert!(a < 5e-5 && b > 10.0 * a, "{a} {b}");
    }

    #[test]
    fn anamorphic_aligns_everywhere() {
        // 焦点距離・F 値・距離をいろいろ変えても、横と縦のピントがそろう（ずれによるぼけが、横でも縦でも十分に小さい）
        let d = preset(11).unwrap();
        for f in [35.0, 50.0, 85.0, 135.0] {
            for fno in [2.1, 4.0, 16.0, 64.0] {
                for dist in [0.8, 1.0, 1.5, 2.0, 3.0, 3.97, 5.0, 10.0, 100.0, 1e4] {
                    let s = f / 50.36;
                    let surf = d.surf.iter().map(|x| Surface { radius: x.radius * s, thick: x.thick * s, ap: x.ap * s, ..x.clone() });
                    let mut l = Lens::new(surf.collect());
                    let (efl, m) = (l.paraxial_focal().unwrap().0, l.entrance_pupil().1);
                    l.stop_r = efl / (2.0 * fno * m);
                    let (dist, ok) = (dist * f / 50.0, l.align_axes(dist * f / 50.0));
                    let q = l.axis_foci(l.entrance_pupil().0 - dist).unwrap();
                    assert!(ok && (q[0] - q[1]).abs() < 2e-6, "{f} mm F{fno} {dist} m: {ok} ずれ {:.2} µm", (q[0] - q[1]) * 1e6);
                }
            }
        }
    }

    #[test]
    fn anamorphic_squeezes_and_catches() {
        // 段階 114: 横を 2 倍に縮める。距離を変えても横と縦のピントがそろう。灯の側の表も、フィルムの側の表も、届く光を取りこぼさない
        let design = preset(11).unwrap();
        let base = Lens::new(design.surf.clone());
        let efl = base.paraxial_focal().unwrap().0;
        assert!((efl * 1e3 - 50.36).abs() < 0.1 && (base.squeeze() - 1.97).abs() < 0.01, "{} {}", efl * 1e3, base.squeeze());
        let half = [0.36 * efl as f32, 0.2 * efl as f32];
        let mut seed = 1u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        for (draft, fstop, focus) in [(false, 2.1, 1000.0), (false, 2.1, 1.0), (true, 2.1, 2.0), (false, 5.6, 3.0)] {
            let p = LensParams {
                spec: LensSpec { design: design.clone(), dispersion: false, focal_mm: efl as f32 * 1e3, ghost: Ghost::default(), onion: 1.0 },
                fstop: Some(fstop),
                focus,
                fx: FocusFx::default(),
                shape: StopShape::ROUND,
                film_half: half,
                film_extent: half,
                draft,
            };
            let g = prepare_uncached(&p).unwrap();
            assert!(g.warnings.is_empty(), "{:?}", g.warnings);
            let mut lens = base.clone();
            lens.stop_r = g.info[1] as f64;
            lens.z = g.surf.iter().map(|v| v[0] as f64).collect();
            let [z_ep, _, smax, near] = g.info2.map(|v| v as f64);
            // 横と縦のピント
            let f = lens.axis_foci(z_ep - focus as f64).unwrap();
            assert!((f[0] - f[1]).abs() < 5e-6 && (f[0] - g.film[3] as f64).abs() < 2e-5, "{focus} m: {f:?} {}", g.film[3]);
            let cell = g.cell.map(|v| v as f64);
            let ap = lens.surf[0].ap;
            let (mut hit, mut out, mut out_p) = (0, 0, 0);
            for _ in 0..600_000 {
                let dist = near * (1.0 + 20.0 * rnd() * rnd());
                let (s, h) = (smax * rnd().sqrt() * 1.02, 2.0 * std::f64::consts::PI * rnd());
                let (sx, sy) = (s * h.cos(), s * h.sin());
                let y = [sx * dist, sy * dist, z_ep - dist * (1.0 - s * s).sqrt()];
                let q = [ap * (2.0 * rnd() - 1.0), ap * (2.0 * rnd() - 1.0), z_ep];
                let d = norm(add(q, scale(y, -1.0)));
                let Some((o, e)) = lens.trace_fwd(y, d, 587.6, true) else { continue };
                let at = |z: f64| [o[0] + (z - o[2]) / e[2] * e[0], o[1] + (z - o[2]) / e[2] * e[1]];
                let f = at(g.film[3] as f64);
                if e[2] <= 0.0 || f[0].abs() > g.film[0] as f64 || f[1].abs() > g.film[1] as f64 {
                    continue;
                }
                hit += 1;
                // 折り返した座標で、範囲の外にあるか
                let miss = |b: [f32; 4], p: [f64; 2], g: [f64; 2]| {
                    let p = [0, 1].map(|i| if g[i] < 0.0 { -p[i] } else { p[i] });
                    p[0] < b[0] as f64 || p[0] > b[2] as f64 || p[1] < b[1] as f64 || p[1] > b[3] as f64
                };
                let (u, v) = (sx.abs() / cell[2], sy.abs() / cell[3]);
                out += (u >= 1.0 || v >= 1.0 || miss(g.front[(v * 6.0) as usize * 8 + (u * 8.0) as usize], [q[0], q[1]], [sx, sy])) as i32;
                let (u, v) = ((f[0].abs() / cell[0] * 8.0) as usize, (f[1].abs() / cell[1] * 8.0) as usize);
                out_p += miss(g.pupil[v * 8 + u], at(g.info[2] as f64), f) as i32;
            }
            eprintln!("F{fstop} {focus} m 粗い {draft}: 届いた {hit} 表の外 {out} 射出瞳の外 {out_p}");
            assert!(hit > 300 && (out.max(out_p) as f64) < 5e-4 * hit as f64 + 0.5, "{hit} {out} {out_p}");
        }
    }

    #[test]
    fn front_box_catches_lamps() {
        // 段階 113: 灯の点からレンズへ向けたでたらめな光線のうち、フィルムの範囲に届くものは、すべて瞳の表の範囲を通る。
        // そのフィルムの点から逆にねらう範囲（pupil）にも入る（両側で数える光がそろう）
        let mut seed = 1u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        for id in [1, 2, 3, 4, 6, 7, 8, 9, 10, 12, 13, 14, 15, 16] {
            let design = preset(id).unwrap();
            let (base, name) = (Lens::new(design.surf.clone()), design.name.clone());
            let efl = base.paraxial_focal().unwrap().0;
            // 望遠とマクロの 3 本（段階 117）は、36×24 mm のフィルムが写る画角で確かめる
            let k = if [12, 13, 16].contains(&id) { 0.05 / efl as f32 } else { 1.0 };
            let half = [0.36 * k * efl as f32, 0.24 * k * efl as f32];
            for (draft, fstop) in [(false, 1.0), (true, 1.0), (false, 5.6)] {
                let p = LensParams {
                    spec: LensSpec { design: design.clone(), dispersion: false, focal_mm: efl as f32 * 1e3, ghost: Ghost::default(), onion: 1.0 },
                    fstop: Some(fstop),
                    focus: if id == 16 { 0.2 } else { 30.0 * efl as f32 },
                    fx: FocusFx { tilt: [0.0; 2], pull: None },
                    shape: StopShape::ROUND,
                    film_half: half,
                    film_extent: half,
                    draft,
                };
                let g = prepare_uncached(&p).unwrap();
                let mut lens = base.clone();
                lens.stop_r = g.info[1] as f64;
                if lens.surf.iter().any(|x| x.focus != 0.0) {
                    assert!(lens.slide_focus(p.focus as f64));
                }
                let [z_ep, _, smax, near] = g.info2.map(|v| v as f64);
                let ap = lens.surf[0].ap;
                let (mut hit, mut out, mut out_p) = (0, 0, 0);
                for _ in 0..400_000 {
                    let dist = near * (1.0 + 20.0 * rnd() * rnd());
                    let s = smax * rnd().sqrt() * 1.02;
                    if s >= 0.999 {
                        continue;
                    }
                    let y = [s * dist, 0.0, z_ep - dist * (1.0 - s * s).sqrt()];
                    let q = [ap * (2.0 * rnd() - 1.0), ap * (2.0 * rnd() - 1.0), z_ep];
                    let d = norm([q[0] - y[0], q[1] - y[1], q[2] - y[2]]);
                    let Some((o, e)) = lens.trace_fwd(y, d, 587.6, true) else { continue };
                    let t = (g.film[3] as f64 - o[2]) / e[2];
                    let f = [o[0] + t * e[0], o[1] + t * e[1]];
                    let r = f[0].hypot(f[1]);
                    if e[2] <= 0.0 || r > g.film[2] as f64 * 0.999 {
                        continue;
                    }
                    hit += 1;
                    let b = g.front.get((s / smax * FRONT_N as f64) as usize).copied().unwrap_or([0.0, 0.0, -1.0, -1.0]).map(|v| v as f64);
                    out += (q[0] < b[0] || q[0] > b[2] || q[1] < b[1] || q[1] > b[3]) as i32;
                    let t = (g.info[2] as f64 - o[2]) / e[2];
                    let v = [o[0] + t * e[0], o[1] + t * e[1]];
                    let c = if r > 0.0 { [f[0] / r, f[1] / r] } else { [1.0, 0.0] };
                    let v = [c[0] * v[0] + c[1] * v[1], c[0] * v[1] - c[1] * v[0]];
                    let b = g.pupil[((r / g.film[2] as f64 * PUPIL_N as f64) as usize).min(PUPIL_N - 1)].map(|v| v as f64);
                    out_p += (v[0] < b[0] || v[0] > b[2] || v[1] < b[1] || v[1] > b[3]) as i32;
                }
                assert!(hit > 300 && (out.max(out_p) as f64) < 5e-4 * hit as f64 + 0.5, "{name}: {hit} {out} {out_p}");
            }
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
