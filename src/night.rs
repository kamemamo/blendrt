//! 月夜の空（段階 37）: 月の位置と欠け方・月の光・星・大気光を、日時と場所から求める。
//!
//! - 太陽と月の位置: Meeus「Astronomical Algorithms」25 章（低精度の太陽）と 47 章（ELP-2000/82 の大きい項だけ）。
//!   月の向きの誤差は 0.02° ほど。見る場所による視差（最大 1°）は入れ、大気による浮き上がり（地平線で 0.5°）は入れない
//! - 月の明るさ: Krisciunas & Schaefer 1991（PASP 103, 1033）の式 (8)・(9)。満月の前後 7° の衝効果（最大 1.35 倍）も
//! - 月の色と表面: Jensen ら 2001「A Physically-Based Night Sky Model」の反射率の傾き（340 nm で 70%、740 nm で 135%）と
//!   Lommel-Seeliger の式（満月で縁が暗くならない）。模様は NASA SVS の CGI Moon Kit（`tools/night_data.py`）
//! - 月に照らされた空: Sky Texture の Multiple Scattering の空（`sky.rs`）の太陽を、月の光に替えたもの
//! - 月のない空の明るさ: Krisciunas & Schaefer 1991 の式 (2)（天頂 79 nL、減光 0.172 等/大気量）。スペクトルは、大気光の
//!   輝線と連続光（Noll ら 2012、パラナル天文台の平均）と、残りを太陽の色の光（黄道光・暗い星）にする
//! - 星: Yale Bright Star Catalogue 第 5 版の 9096 個。色は B−V から温度（Jensen ら 2001 の式 (8)）にしてプランクの式
//!
//! シーンの値の 1 は輝度 683 cd/m²（照度なら 683 lx）で、昼の空と同じ単位。

use crate::math::V3;
use std::f64::consts::PI;
use std::sync::OnceLock;

/// 星の表: f32 赤経, f32 赤緯, i16 等級 × 100, i16 B−V × 100（明るい順）
const STARS: &[u8] = include_bytes!("data/stars.bin");
/// 月の表側（経度 −90〜90°、北が上）の反射率の比。512 × 512 の灰色
const MOON: &[u8] = include_bytes!("data/moon.png");
pub const MOON_N: usize = 512;
/// 大気光の表の数（380〜720 nm を 5 nm ごと）
pub const GLOW_N: usize = 69;
/// 星の升目（方位 × 高さ）。1 つの星は、ぼかしの届く升目のすべてに入れる
pub const GRID_W: usize = 180;
pub const GRID_H: usize = 90;
/// 星のぼかし（ガウス）の σ の上限と、切る所（σ の倍数）
pub const STAR_SIGMA_MAX: f32 = 0.0026;
pub const STAR_CUT: f32 = 3.5;

const LM: f64 = 683.0;
/// 大気の外の太陽の照度（lx）: スペクトルの表（`WL_SUN`）と、RGB の 4 波長の空
pub const SUN_LUX_SPEC: f64 = 135195.4;
pub const SUN_LUX_RGB: f64 = 208.68381 * LM;
/// 月の反射率の傾きを掛けた太陽の光を、明るさを変えずに RGB にしたときの、太陽の RGB との比
const MOON_TINT_RGB: [f64; 3] = [1.12423, 0.97693, 0.81781];
/// 月の反射率の傾き（340 nm で 0.70、740 nm で 1.35）の、太陽の光の明るさで重み付けした平均
const MOON_TINT_MEAN: f64 = 1.0545842;

/// 場所・日時と、足すものの強さ
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NightInput {
    /// 月夜（月・星・大気光）を描く
    pub moon: bool,
    /// 薄明の空（段階 39）で計算する。値は成層圏の塵の倍率（`twilight.rs`）
    pub twilight: Option<f64>,
    /// 月の位置と欠け方を日時から求める。切ると、向きは Sky Texture の太陽の向き、欠け方は月齢から
    pub auto: bool,
    pub year: i32,
    pub month: i32,
    pub day: i32,
    /// 地方時（時。小数）と、世界時との差（時）
    pub hour: f64,
    pub utc_offset: f64,
    /// 緯度・経度（度。北・東が正）
    pub latitude: f64,
    pub longitude: f64,
    /// シーンの北（ラジアン）: 0 なら +Y。上から見て時計回りに正
    pub north: f64,
    /// 月齢（日。auto を切ったとき）
    pub age: f64,
    /// 星・大気光の強さの倍率
    pub stars: f64,
    pub glow: f64,
    /// 月の見かけの大きさの倍率（届く光の量は変えない）
    pub size: f64,
    /// カメラから直接（か、鏡・水に映って）見える月の明るさの倍率（照らす光は変えない）
    pub seen: f64,
}

impl Default for NightInput {
    /// 2026 年の中秋の名月（9 月 25 日）の京都
    fn default() -> Self {
        NightInput {
            moon: true,
            twilight: None,
            auto: true,
            year: 2026,
            month: 9,
            day: 25,
            hour: 20.0,
            utc_offset: 9.0,
            latitude: 35.0,
            longitude: 135.7,
            north: 0.0,
            age: 14.8,
            stars: 1.0,
            glow: 1.0,
            size: 1.0,
            seen: 1.0,
        }
    }
}

/// 描くのに使う夜空
#[derive(Debug)]
pub struct Night {
    pub info: NightInfo,
    /// シェーダーの `U.night`:
    /// 0: 月の北の向き（月の向きに垂直）, 月の円盤の半径の sin
    /// 1: 月から見た太陽の向き, 1 / 円盤の重みの平均
    /// 2: 波長ごとの空の倍率（反射率の傾き込みの切片と傾き、1/nm）, 地球照の割合, 直接見える月の明るさの倍率
    /// 3: RGB の空の倍率, 星のぼかしの σ（レンダラーがカメラから入れる）
    /// 4: 大気光などの天頂の RGB, 減光（等/大気量）
    /// 5: 月の向き
    /// 6: 星の光の平均の RGB（星が見えない、ぼけた光線のとき）
    /// 7: 沈んだ太陽の空（段階 39）: 太陽の回転（`Sky::p` の 7 と同じ）, 表の始まり, 1 = あり
    pub uniform: [[f32; 4]; 8],
    /// シェーダーの `S.night`: 大気光のスペクトル | 月の模様 | 星の升目の始まり（u32 のビット）| 星（向き・RGB の 6 個ずつ）|
    /// 沈んだ太陽の空の RGB の表（256 × 256 × 3）| 波長ごとの表（256 × 256 × 18）
    pub table: Vec<f32>,
}

/// 求めた位置と明るさ（表示・確かめ用）
#[derive(Clone, Copy, Debug, Default)]
pub struct NightInfo {
    /// 月の向き（シーンの座標）
    pub dir: [f64; 3],
    /// 月の高さ・方位（ラジアン。方位は北から東回り）・視半径
    pub elevation: f64,
    pub azimuth: f64,
    pub radius: f64,
    /// 位相角（ラジアン。0 = 満月）と、満ちていく途中か
    pub phase: f64,
    pub waxing: bool,
    /// 大気の外での月の照度（lx）
    pub lux: f64,
    /// 太陽の高さ（ラジアン。月齢で決めるときは −90°）と、向き（シーンの座標）
    pub sun_elevation: f64,
    pub sun_dir: [f64; 3],
    /// 地平線より上の星の数
    pub stars: usize,
}

type D3 = [f64; 3];

fn dot(a: D3, b: D3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: D3, b: D3) -> D3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn axpy(a: D3, s: f64, b: D3) -> D3 {
    [a[0] + s * b[0], a[1] + s * b[1], a[2] + s * b[2]]
}
fn unit(a: D3) -> D3 {
    let l = dot(a, a).sqrt();
    a.map(|v| v / l)
}
/// 経度・緯度（ラジアン）→ 向き
fn sph(lon: f64, lat: f64) -> D3 {
    [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
}

/// ユリウス日（グレゴリオ暦の年月日と世界時の時）
pub fn julian_day(year: i32, month: i32, day: i32, hour: f64) -> f64 {
    let (y, m) = if month <= 2 { (year - 1, month + 12) } else { (year, month) };
    let a = y.div_euclid(100);
    let b = 2 - a + a.div_euclid(4);
    (365.25 * (y + 4716) as f64).floor() + (30.6001 * (m + 1) as f64).floor() + day as f64 + b as f64 - 1524.5 + hour / 24.0
}

/// 地心の太陽: (黄経（ラジアン）, 距離（km）)。Meeus 25 章
pub fn sun_position(t: f64) -> (f64, f64) {
    let l0 = 280.46646 + 36000.76983 * t + 0.0003032 * t * t;
    let m = (357.52911 + 35999.05029 * t - 0.0001537 * t * t).to_radians();
    let e = 0.016708634 - 0.000042037 * t;
    let c = (1.914602 - 0.004817 * t) * m.sin() + (0.019993 - 0.000101 * t) * (2.0 * m).sin() + 0.000289 * (3.0 * m).sin();
    let r = 1.000001018 * (1.0 - e * e) / (1.0 + e * (m + c.to_radians()).cos());
    ((l0 + c).to_radians().rem_euclid(2.0 * PI), r * 149597870.7)
}

/// 地心の月: (黄経, 黄緯（ラジアン）, 距離（km）)。Meeus 47 章の表の大きい項
pub fn moon_position(t: f64) -> (f64, f64, f64) {
    // D, M, M', F の倍数と、黄経（1e-6 度）・距離（1e-3 km）の係数
    const LR: [([i8; 4], f64, f64); 26] = [
        ([0, 0, 1, 0], 6288774.0, -20905355.0),
        ([2, 0, -1, 0], 1274027.0, -3699111.0),
        ([2, 0, 0, 0], 658314.0, -2955968.0),
        ([0, 0, 2, 0], 213618.0, -569925.0),
        ([0, 1, 0, 0], -185116.0, 48888.0),
        ([0, 0, 0, 2], -114332.0, -3149.0),
        ([2, 0, -2, 0], 58793.0, 246158.0),
        ([2, -1, -1, 0], 57066.0, -152138.0),
        ([2, 0, 1, 0], 53322.0, -170733.0),
        ([2, -1, 0, 0], 45758.0, -204586.0),
        ([0, 1, -1, 0], -40923.0, -129620.0),
        ([1, 0, 0, 0], -34720.0, 108743.0),
        ([0, 1, 1, 0], -30383.0, 104755.0),
        ([2, 0, 0, -2], 15327.0, 10321.0),
        ([0, 0, 1, 2], -12528.0, 0.0),
        ([0, 0, 1, -2], 10980.0, 79661.0),
        ([4, 0, -1, 0], 10675.0, -34782.0),
        ([0, 0, 3, 0], 10034.0, -23210.0),
        ([4, 0, -2, 0], 8548.0, -21636.0),
        ([2, 1, -1, 0], -7888.0, 24208.0),
        ([2, 1, 0, 0], -6766.0, 30824.0),
        ([1, 0, -1, 0], -5163.0, -8379.0),
        ([1, 1, 0, 0], 4987.0, -16675.0),
        ([2, -1, 1, 0], 4036.0, -12831.0),
        ([2, 0, 2, 0], 3994.0, -10445.0),
        ([4, 0, 0, 0], 3861.0, -11650.0),
    ];
    const B: [([i8; 4], f64); 13] = [
        ([0, 0, 0, 1], 5128122.0),
        ([0, 0, 1, 1], 280602.0),
        ([0, 0, 1, -1], 277693.0),
        ([2, 0, 0, -1], 173237.0),
        ([2, 0, -1, 1], 55413.0),
        ([2, 0, -1, -1], 46271.0),
        ([2, 0, 0, 1], 32573.0),
        ([0, 0, 2, 1], 17198.0),
        ([2, 0, 1, -1], 9266.0),
        ([0, 0, 2, -1], 8822.0),
        ([2, -1, 0, -1], 8216.0),
        ([2, 0, -2, -1], 4324.0),
        ([2, 0, 1, 1], 4200.0),
    ];
    let l = 218.3164477 + 481267.88123421 * t - 0.0015786 * t * t;
    let arg = [
        297.8501921 + 445267.1114034 * t - 0.0018819 * t * t,
        357.5291092 + 35999.0502909 * t - 0.0001536 * t * t,
        134.9633964 + 477198.8675055 * t + 0.0087414 * t * t,
        93.2720950 + 483202.0175233 * t - 0.0036539 * t * t,
    ];
    let e = 1.0 - 0.002516 * t - 0.0000074 * t * t;
    let eval = |k: &[i8; 4]| {
        let a: f64 = (0..4).map(|i| k[i] as f64 * arg[i]).sum::<f64>().to_radians();
        (a, e.powi(k[1].unsigned_abs() as i32))
    };
    let (mut lon, mut dist, mut lat) = (0.0, 0.0, 0.0);
    for (k, cl, cr) in &LR {
        let (a, e) = eval(k);
        lon += cl * e * a.sin();
        dist += cr * e * a.cos();
    }
    for (k, cb) in &B {
        let (a, e) = eval(k);
        lat += cb * e * a.sin();
    }
    ((l + lon * 1e-6).to_radians().rem_euclid(2.0 * PI), (lat * 1e-6).to_radians(), 385000.56 + dist * 1e-3)
}

/// 位相角（度）から、地球からの平均の距離での、大気の外の月の照度（lx）。Krisciunas & Schaefer 1991 の式 (8)・(9)
pub fn moon_lux(phase_deg: f64) -> f64 {
    let a = phase_deg.abs();
    let m = -12.73 + 0.026 * a + 4e-9 * a.powi(4);
    let opposition = 1.0 + 0.35 * (1.0 - a / 7.0).max(0.0);
    10f64.powf(-0.4 * (m + 16.57)) * 10.7639 * opposition
}

/// 月の位相の関数 B·S（Jensen ら 2001 の式 (3)・(4)、g = 0.6・t = 0.1）。地球照と日の当たる所の比に使う
fn phase_function(a: f64) -> f64 {
    let b = if a < 1e-4 {
        2.0
    } else if a < PI / 2.0 {
        let t = a.tan();
        let x = (-0.6 / t).exp();
        2.0 - t / 1.2 * (1.0 - x) * (3.0 - x)
    } else {
        1.0
    };
    b * ((a.sin() + (PI - a) * a.cos()) / PI + 0.1 * (1.0 - 0.5 * a.cos()).powi(2))
}

/// 地球照: 月から見た地球の光の、太陽の光に対する割合（Jensen ら 2001 の式 (1)。満ちた地球で 0.19 / 1905 W/m²）
fn earthshine(a: f64) -> f64 {
    let x = (PI - a).max(1e-6);
    let f = 1.0 - (x / 2.0).sin() * (x / 2.0).tan() * (1.0 / (x / 4.0).tan()).ln();
    0.5 * 0.19 / 1905.0 * f.clamp(0.0, 1.0)
}

/// 月の模様（512 × 512、上の行が北）
fn moon_map() -> &'static [f32] {
    static MAP: OnceLock<Vec<f32>> = OnceLock::new();
    MAP.get_or_init(|| {
        let im = image::load_from_memory(MOON).expect("月の模様").to_luma8();
        im.as_raw().iter().map(|&v| v as f32 / 255.0).collect()
    })
}

/// 円盤の中の点（月の半径を 1 とした、視線に垂直なずれ）の明るさの重み（模様 × Lommel-Seeliger）。シェーダーの `moon_weight` と同じ
pub fn moon_weight(x: D3, moon: D3, pole: D3, sun: D3, earth: f64) -> f64 {
    let r2 = dot(x, x);
    if r2 >= 1.0 {
        return 0.0;
    }
    let mu = (1.0 - r2).sqrt();
    let n = axpy(x, -mu, moon);
    let lat = dot(n, pole).clamp(-1.0, 1.0).asin();
    let lon = dot(n, cross(moon, pole)).atan2(-dot(n, moon));
    let (u, v) = ((lon / PI + 0.5) * MOON_N as f64 - 0.5, (0.5 - lat / PI) * MOON_N as f64 - 0.5);
    let c = |k: f64| k.clamp(0.0, (MOON_N - 1) as f64) as usize;
    let map = moon_map();
    let at = |i: f64, j: f64| map[c(j) * MOON_N + c(i)] as f64;
    let (fu, fv) = (u - u.floor(), v - v.floor());
    let (i, j) = (u.floor(), v.floor());
    let a = (at(i, j) * (1.0 - fu) + at(i + 1.0, j) * fu) * (1.0 - fv) + (at(i, j + 1.0) * (1.0 - fu) + at(i + 1.0, j + 1.0) * fu) * fv;
    let mu0 = dot(n, sun).max(0.0);
    a * (mu0 / (mu0 + mu).max(1e-6) + 0.5 * earth)
}

/// 星の色: B−V → 温度（Jensen ら 2001 の式 (8)）
fn star_temperature(bv: f64) -> f64 {
    7000.0 / (bv + 0.56).max(0.14)
}

/// 大気光の輝線（nm, 輝度の元の Rayleigh）と連続光（R/nm）。Noll ら 2012 のパラナルの平均（630 nm の組は 3 : 1）
const LINES: [(f64, f64); 4] = [(557.7, 190.0), (589.3, 43.0), (630.0, 142.5), (636.4, 47.5)];
const CONTINUUM: f64 = 4.3;

/// 月のない空の天頂の輝度（cd/m²）: 79 nL
pub const DARK_ZENITH: f64 = 79.0e-9 * 1e4 / PI;
const EXTINCTION: f64 = 0.172;

/// 天頂角の cos での、月のない空の明るさの、天頂との比（Krisciunas & Schaefer 1991 の式 (2)・(3)）
pub fn dark_sky_ratio(cos_z: f64) -> f64 {
    let x = 1.0 / (1.0 - 0.96 * (1.0 - cos_z * cos_z)).sqrt();
    10f64.powf(-0.4 * EXTINCTION * (x - 1.0)) * x
}

/// 5 nm ごとの台形則で、スペクトル（W/nm）を XYZ にする（明るさは W。683 を掛けない）
pub fn to_xyz(v: impl Fn(usize) -> f64) -> D3 {
    let mut o = [0.0; 3];
    for i in 0..GLOW_N {
        let w = if i == 0 || i == GLOW_N - 1 { 2.5 } else { 5.0 };
        let x = v(i) * w;
        for (k, o) in o.iter_mut().enumerate() {
            *o += x * crate::scene::cie_color_match(i)[k] as f64;
        }
    }
    o
}

fn to_rgb(xyz: D3) -> [f64; 3] {
    let m = &crate::scene::XYZ_TO_REC709;
    std::array::from_fn(|k| (0..3).map(|c| m[k][c] as f64 * xyz[c]).sum())
}

fn lambda(i: usize) -> f64 {
    380.0 + 5.0 * i as f64
}

/// 月のない空の天頂のスペクトル（W/(m²·sr·nm)）。合計の輝度は DARK_ZENITH
fn glow_spectrum() -> [f64; GLOW_N] {
    let sun = crate::sky::spectral_table("WL_SUN");
    let photon = |r: f64, nm: f64| r * 1e10 / (4.0 * PI) * 6.62607015e-34 * 2.99792458e8 / (nm * 1e-9);
    // 輝線は半値幅 10 nm の三角にする（5 nm の表と 3 本の波長で拾えるように）
    let air: [f64; GLOW_N] = std::array::from_fn(|i| {
        let l = lambda(i);
        photon(CONTINUUM, l) + LINES.iter().map(|&(c, r)| photon(r, c) * (1.0 - (l - c).abs() / 10.0).max(0.0) / 10.0).sum::<f64>()
    });
    let s: [f64; GLOW_N] = std::array::from_fn(|i| {
        let x = i as f64 * 0.5;
        let j = (x as usize).min(33);
        sun[j] * (1.0 - (x - j as f64)) + sun[j + 1] * (x - j as f64)
    });
    let rest = DARK_ZENITH / LM - to_xyz(|i| air[i])[1];
    let k = rest / to_xyz(|i| s[i])[1];
    std::array::from_fn(|i| air[i] + k * s[i])
}

/// 場所と日時の太陽の向き（シーンの座標。段階 92）
pub fn sun_dir(inp: &NightInput) -> D3 {
    let jd = julian_day(inp.year, inp.month, inp.day, inp.hour - inp.utc_offset);
    let t = (jd + 69.0 / 86400.0 - 2451545.0) / 36525.0;
    let tu = (jd - 2451545.0) / 36525.0;
    let eps = (23.439291 - 0.0130042 * t).to_radians();
    let lst = (280.46061837 + 360.98564736629 * (jd - 2451545.0) + 0.000387933 * tu * tu + inp.longitude).to_radians();
    let v = sph(sun_position(t).0, 0.0);
    let v = [v[0], v[1] * eps.cos(), v[1] * eps.sin()];
    let ((sl, cl), (sp, cp), (sn, cn)) = (lst.sin_cos(), inp.latitude.to_radians().sin_cos(), inp.north.sin_cos());
    let (x, e) = (v[0] * cl + v[1] * sl, -v[0] * sl + v[1] * cl);
    let n = v[2] * cp - x * sp;
    unit([e * cn + n * sn, -e * sn + n * cn, v[2] * sp + x * cp])
}

/// 場所・日時から夜空を作る。manual は、月の位置を日時で決めないときの月の高さ・方位（シーンの +Y から時計回り）。
/// trans は高さ（ラジアン）→ 20 nm ごとの大気の透過率
pub fn build(inp: &NightInput, manual: (f64, f64), trans: &dyn Fn(f32) -> [f32; crate::sky::SPEC_N]) -> Night {
    let jd = julian_day(inp.year, inp.month, inp.day, inp.hour - inp.utc_offset);
    let t = (jd + 69.0 / 86400.0 - 2451545.0) / 36525.0; // 地球時（ΔT = 69 秒）
    let tu = (jd - 2451545.0) / 36525.0;
    let eps = (23.439291 - 0.0130042 * t).to_radians();
    let phi = inp.latitude.to_radians();
    let lst = (280.46061837 + 360.98564736629 * (jd - 2451545.0) + 0.000387933 * tu * tu + inp.longitude).to_radians();
    // シーンの東・北（上から見て時計回りに north だけ回す）
    let (sn, cn) = inp.north.sin_cos();
    let (east, north) = ([cn, -sn, 0.0], [sn, cn, 0.0]);
    // 赤道座標（その日の分点）→ シーン
    let eq_to_scene = |v: D3| -> D3 {
        // 時角の向きに回す: x は子午線と赤道の交点（南）, y は東
        let (sl, cl) = lst.sin_cos();
        let (x, y, z) = (v[0] * cl + v[1] * sl, -v[0] * sl + v[1] * cl, v[2]);
        let (up, nn) = (z * phi.sin() + x * phi.cos(), z * phi.cos() - x * phi.sin());
        std::array::from_fn(|k| y * east[k] + nn * north[k] + if k == 2 { up } else { 0.0 })
    };
    let ecl_to_eq = |v: D3| -> D3 { [v[0], v[1] * eps.cos() - v[2] * eps.sin(), v[1] * eps.sin() + v[2] * eps.cos()] };

    let mut info = NightInfo { sun_elevation: -PI / 2.0, sun_dir: [0.0, 0.0, -1.0], ..Default::default() };
    let (moon, sun_from_moon, pole);
    if inp.auto {
        let (sl, sr) = sun_position(t);
        let (ml, mb, mr) = moon_position(t);
        let s = eq_to_scene(ecl_to_eq(sph(sl, 0.0))).map(|v| v * sr);
        // 見る場所（地心から 6378 km 上）からの位置
        let m = axpy(eq_to_scene(ecl_to_eq(sph(ml, mb))).map(|v| v * mr), -6378.14, [0.0, 0.0, 1.0]);
        let d = dot(m, m).sqrt();
        moon = unit(m);
        sun_from_moon = unit(axpy(s, -1.0, m));
        pole = eq_to_scene(ecl_to_eq([0.0, 0.0, 1.0]));
        info.radius = (1737.4 / d).asin();
        info.waxing = (ml - sl).rem_euclid(2.0 * PI) < PI;
        info.sun_dir = unit(s);
        info.sun_elevation = unit(s)[2].asin();
        info.phase = dot(sun_from_moon, moon.map(|v| -v)).clamp(-1.0, 1.0).acos();
        info.lux = moon_lux(info.phase.to_degrees()) * (384400.0 / d).powi(2) * (149597870.7 / sr).powi(2);
    } else {
        // 月の向きはそのまま使い、太陽は天の北極のまわりに月齢の分だけ西（欠けていくときは東）に離れた所に置く
        let (el, az) = manual;
        moon = [el.cos() * az.sin(), el.cos() * az.cos(), el.sin()];
        pole = eq_to_scene([0.0, 0.0, 1.0]);
        let age = inp.age.rem_euclid(29.530589);
        let elong = age / 29.530589 * 2.0 * PI;
        info.waxing = elong < PI;
        info.phase = (PI - elong).abs();
        info.radius = (1737.4f64 / 384400.0).asin();
        info.lux = moon_lux(info.phase.to_degrees());
        // pole のまわりに −elong（西 = 日周運動の向き）回す。月の赤緯の分だけ離角がずれないよう、月に垂直な軸を使う
        let ax = unit(axpy(pole, -dot(pole, moon), moon));
        let w = cross(ax, moon);
        sun_from_moon = std::array::from_fn(|k| moon[k] * elong.cos() - w[k] * elong.sin());
    }
    info.dir = moon;
    info.radius *= inp.size.max(0.01);
    info.elevation = moon[2].asin();
    info.azimuth = dot(moon, east).atan2(dot(moon, north)).rem_euclid(2.0 * PI);
    let pole = unit(axpy(pole, -dot(pole, moon), moon));

    // 円盤の重みの平均（日の当たる所だけ。256 × 256 の中点則）
    let side = cross(moon, pole);
    let n = 256;
    let mut sum = 0.0;
    for i in 0..n * n {
        let (a, b) = ((2 * (i % n) + 1) as f64 / n as f64 - 1.0, (2 * (i / n) + 1) as f64 / n as f64 - 1.0);
        let x: D3 = std::array::from_fn(|k| a * side[k] + b * pole[k]);
        sum += moon_weight(x, moon, pole, sun_from_moon, 0.0);
    }
    let mean = (sum / (n * n) as f64 / (PI / 4.0)).max(1e-9);
    let earth = earthshine(info.phase) * phase_function(0.0) / phase_function(info.phase).max(1e-3);

    // 大気光
    let spec = glow_spectrum();
    let d65 = crate::sky::spectral_table("WL_D65");
    let mut table: Vec<f32> = (0..GLOW_N)
        .map(|i| {
            let x = i as f64 * 0.5;
            let j = (x as usize).min(33);
            let d = d65[j] * (1.0 - (x - j as f64)) + d65[j + 1] * (x - j as f64);
            (spec[i] / d * inp.glow) as f32
        })
        .collect();
    let glow_rgb = to_rgb(to_xyz(|i| spec[i])).map(|v| v.max(0.0) * inp.glow);
    table.extend_from_slice(moon_map());

    // 星: 高さごとの大気の透過率の表（1° ごと）を引いて、地上での色にする
    let mut cells: Vec<Vec<u32>> = vec![Vec::new(); GRID_W * GRID_H];
    let mut stars: Vec<[f32; 6]> = Vec::new();
    if inp.stars > 0.0 {
        let tr: Vec<[f32; crate::sky::SPEC_N]> = (0..=90).map(|e| trans((e as f32).to_radians())).collect();
        let reach = (STAR_SIGMA_MAX * STAR_CUT) as f64 + 1e-4;
        for s in STARS.chunks_exact(12) {
            let f = |i: usize| f32::from_le_bytes(s[i..i + 4].try_into().unwrap()) as f64;
            let h = |i: usize| i16::from_le_bytes(s[i..i + 2].try_into().unwrap()) as f64 / 100.0;
            let dir = eq_to_scene(precess(sph(f(0), f(4)), t));
            if dir[2] <= 0.0 {
                continue;
            }
            let e = dir[2].clamp(-1.0, 1.0).asin();
            let x = e.to_degrees();
            let j = (x as usize).min(89);
            let kt = star_temperature(h(10));
            let planck = |i: usize| (560.0 / lambda(i)).powi(5) / (14387768.8 / (lambda(i) * kt)).exp_m1();
            let y0 = to_xyz(planck)[1];
            let rgb = to_rgb(to_xyz(|i| {
                let a = i as f64 * 0.25;
                let k = (a as usize).min(crate::sky::SPEC_N - 2);
                let at = |j: usize| tr[j][k] as f64 * (1.0 - (a - k as f64)) + tr[j][k + 1] as f64 * (a - k as f64);
                planck(i) * (at(j) * (1.0 - (x - j as f64)) + at(j + 1) * (x - j as f64))
            }));
            // 等級 → 照度（lx）→ シーンの値
            let lux = 10f64.powf(-0.4 * (h(8) + 16.57)) * 10.7639;
            let k = lux / LM / y0 * inp.stars;
            let id = stars.len() as u32;
            stars.push([
                dir[0] as f32,
                dir[1] as f32,
                dir[2] as f32,
                (rgb[0].max(0.0) * k) as f32,
                (rgb[1].max(0.0) * k) as f32,
                (rgb[2].max(0.0) * k) as f32,
            ]);
            // ぼかしの届く升目（高さ ± reach、方位はその高さでの幅。天頂の近くはすべて）
            let row = |v: f64| ((v / PI + 0.5) * GRID_H as f64).floor().clamp(0.0, (GRID_H - 1) as f64) as usize;
            let az = dir[1].atan2(dir[0]);
            let top = (e.abs() + reach).min(PI / 2.0);
            let dw = if top > PI / 2.0 - 2.0 * reach { PI } else { (reach.sin() / top.cos()).asin() };
            let col = |v: f64| ((v / (2.0 * PI) + 0.5) * GRID_W as f64).floor() as i64;
            let (c0, c1) = (col(az - dw), col(az + dw));
            for r in row(e - reach)..=row(e + reach) {
                for c in c0..=c1.min(c0 + GRID_W as i64 - 1) {
                    cells[r * GRID_W + c.rem_euclid(GRID_W as i64) as usize].push(id);
                }
            }
        }
    }
    info.stars = stars.len();
    let mut off = 0u32;
    for c in &cells {
        table.push(f32::from_bits(off));
        off += c.len() as u32;
    }
    table.push(f32::from_bits(off));
    for c in &cells {
        for &i in c {
            table.extend_from_slice(&stars[i as usize]);
        }
    }

    let f3 = |v: D3, w: f64| [v[0] as f32, v[1] as f32, v[2] as f32, w as f32];
    let mut mean_star = [0.0f64; 3];
    for s in &stars {
        for k in 0..3 {
            mean_star[k] += s[3 + k] as f64 / (2.0 * PI);
        }
    }
    let ks = info.lux / SUN_LUX_SPEC / MOON_TINT_MEAN;
    let slope = 0.65 / 400.0;
    let uniform = [
        f3(pole, info.radius.sin()),
        f3(sun_from_moon, 1.0 / mean),
        [(ks * (0.70 - 340.0 * slope)) as f32, (ks * slope) as f32, earth as f32, inp.seen as f32],
        f3(MOON_TINT_RGB.map(|v| v * info.lux / SUN_LUX_RGB), 1e-3),
        f3(glow_rgb, EXTINCTION),
        f3(moon, 0.0),
        f3(mean_star, 0.0),
        [0.0; 4],
    ];
    Night { info, uniform, table }
}

/// J2000 の赤道座標の向きを、その日の分点に直す（歳差。Meeus 21 章）
fn precess(v: D3, t: f64) -> D3 {
    let s = |a: f64, b: f64, c: f64| ((a * t + b * t * t + c * t * t * t) / 3600.0).to_radians();
    let (zeta, z, theta) = (s(2306.2181, 0.30188, 0.017998), s(2306.2181, 1.09468, 0.018203), s(2004.3109, -0.42665, -0.041833));
    let rz = |v: D3, a: f64| [v[0] * a.cos() - v[1] * a.sin(), v[0] * a.sin() + v[1] * a.cos(), v[2]];
    let v = rz(v, zeta);
    let v = [v[0] * theta.cos() - v[2] * theta.sin(), v[1], v[0] * theta.sin() + v[2] * theta.cos()];
    rz(v, z)
}

impl Night {
    /// 向き dir の、月の光の空以外（大気光）の RGB
    pub fn glow(&self, dir: V3) -> V3 {
        if dir[2] <= 0.0 {
            return [0.0; 3];
        }
        let r = dark_sky_ratio(dir[2] as f64) as f32;
        std::array::from_fn(|k| self.uniform[4][k] * r + self.uniform[6][k])
    }

    /// 沈んだ太陽の空（段階 39）を足す。rot は太陽の回転（`Sky::p` の 7）、rgb と spec は表の左半分
    pub fn add_dusk(&mut self, rot: f32, rgb: &[V3], spec: &[[f32; crate::sky::SPEC_N]]) {
        self.uniform[7] = [rot, self.table.len() as f32, 1.0, 0.0];
        self.table.extend(rgb.iter().flatten());
        self.table.extend(spec.iter().flatten());
    }

    /// 向き dir の、沈んだ太陽の空の RGB。シェーダーの `dusk_rgb` と同じ
    pub fn dusk(&self, dir: V3) -> V3 {
        let [rot, start, on, _] = self.uniform[7];
        if on == 0.0 {
            return [0.0; 3];
        }
        let (c, ax, ay) = crate::sky::half_lut_at(dir, rot);
        let at = |i: usize, k: usize| self.table[start as usize + c[i] * 3 + k];
        std::array::from_fn(|k| {
            let a = at(0, k) + (at(1, k) - at(0, k)) * ax;
            let b = at(2, k) + (at(3, k) - at(2, k)) * ax;
            a + (b - a) * ay
        })
    }

    /// RGB の空（太陽の照度のとき）に掛ける倍率
    pub fn scale(&self) -> V3 {
        std::array::from_fn(|k| self.uniform[3][k])
    }

    /// 円盤の明るさの重み（平均 1。地球照は除く）。dir は月の中心から半径の中の向き
    pub fn disc(&self, dir: V3) -> f32 {
        let u = &self.uniform;
        let d3 = |v: &[f32; 4]| [v[0] as f64, v[1] as f64, v[2] as f64];
        let (pole, sun) = (d3(&u[0]), d3(&u[1]));
        let (d, m) = (dir.map(|v| v as f64), self.info.dir);
        let x = axpy(d, -dot(d, m), m).map(|v| v / u[0][3] as f64);
        (moon_weight(x, m, pole, sun, u[2][2] as f64) * u[1][3] as f64) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Meeus の例題（7.a・25.a・47.a）と、K&S の満月
    #[test]
    fn positions() {
        assert!((julian_day(1957, 10, 4, 0.81 * 24.0) - 2436116.31).abs() < 1e-6);
        assert!((julian_day(2000, 1, 1, 12.0) - 2451545.0).abs() < 1e-9);
        let (l, r) = sun_position((julian_day(1992, 10, 13, 0.0) - 2451545.0) / 36525.0);
        assert!((l.to_degrees() - 199.90988).abs() < 1e-3, "{}", l.to_degrees());
        assert!((r / 149597870.7 - 0.99766).abs() < 1e-5);
        let (l, b, d) = moon_position((julian_day(1992, 4, 12, 0.0) - 2451545.0) / 36525.0);
        assert!((l.to_degrees() - 133.162655).abs() < 0.02, "{}", l.to_degrees());
        assert!((b.to_degrees() + 3.229126).abs() < 0.01, "{}", b.to_degrees());
        assert!((d - 368409.7).abs() < 60.0, "{d}");
        // 満月の前後（衝効果の前）で 0.31 lx ほど
        assert!((moon_lux(7.0) - 0.2634).abs() < 2e-3, "{}", moon_lux(7.0));
    }

    /// 北極星は緯度の高さの北、南中する星は子午線の上（シーンの北の向きを回しても同じ）
    #[test]
    fn stars_and_disc() {
        let full = |_: f32| [1f32; crate::sky::SPEC_N];
        for north in [0.0f64, 1.0] {
            let n = build(&NightInput { north, ..Default::default() }, (0.5, 0.3), &full);
            let at = MOON_N * MOON_N + GLOW_N;
            let k = GRID_W * GRID_H;
            let m = f32::to_bits(n.table[at + k]) as usize;
            let st = &n.table[at + k + 1..];
            assert_eq!(st.len(), m * 6);
            // 北極星: 緯度の高さから 1° 以内で、北の向き
            let lat = 35f64.to_radians();
            let want = [lat.cos() * north.sin(), lat.cos() * north.cos(), lat.sin()];
            let near = st
                .chunks(6)
                .filter(|s| (0..3).map(|i| s[i] as f64 * want[i]).sum::<f64>() > 0.8f64.to_radians().cos())
                .map(|s| s[4])
                .fold(0.0, f32::max);
            let polaris = 10f64.powf(-0.4 * (2.02 + 16.57)) * 10.7639 / LM;
            assert!((near as f64 / polaris - 1.0).abs() < 0.1, "{near} {polaris}");
            // 星の升目: どの星も、自分の向きの升目に入っている
            assert!(n.info.stars > 4000 && n.info.stars < 5000);
        }
        // 円盤の重みの平均は 1（地球照は除く。満月に近い夜）
        let n = build(&NightInput::default(), (0.5, 0.3), &full);
        let (m, p) = (n.info.dir, n.uniform[0]);
        let pole = [p[0] as f64, p[1] as f64, p[2] as f64];
        let side = cross(m, pole);
        let (mut sum, mut cnt) = (0.0, 0.0);
        for i in 0..200 * 200 {
            let (a, b) = ((2 * (i % 200) + 1) as f64 / 200.0 - 1.0, (2 * (i / 200) + 1) as f64 / 200.0 - 1.0);
            if a * a + b * b < 0.999 {
                let d = unit(std::array::from_fn(|k| {
                    m[k] * (1.0 - p[3] as f64 * p[3] as f64 * (a * a + b * b)).sqrt() + p[3] as f64 * (a * side[k] + b * pole[k])
                }));
                sum += n.disc(d.map(|v| v as f32)) as f64;
                cnt += 1.0;
            }
        }
        assert!((sum / cnt - 1.0).abs() < 0.01, "{}", sum / cnt);
    }

    /// 大気光の表: 天頂の輝度は 79 nL。月のない空の明るさは天頂から 60° で 1.75 倍ほど
    #[test]
    fn glow() {
        let y = to_xyz(|i| glow_spectrum()[i])[1] * LM;
        assert!((y / DARK_ZENITH - 1.0).abs() < 1e-9);
        assert!((DARK_ZENITH - 2.5146e-4).abs() < 1e-7);
        assert!((dark_sky_ratio(1.0) - 1.0).abs() < 1e-12);
        assert!(glow_spectrum().iter().all(|&v| v > 0.0));
    }
}
