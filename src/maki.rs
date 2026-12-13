//! 薪の火（段階 63）: 篝火・焚き火の炎を、燃えるガスの塊（パーティクル）の集まりで表す。
//!
//! 薪の炎は、割った薪の 1 本ずつから燃えるガスが立ち、浮力で加速しながら昇り、まわりの空気を引き込んで軸へ寄る。そのため、
//! 根元は別々でも上へ行くほどまとまり、先は出たり消えたりする（McCaffrey 1979 の 3 つの領域: いつも燃えている所・出たり消えたり
//! する所・熱い煙の柱）。ここでは、燃えるガスの小さな塊を、薪の何か所かから次々に出し、次の流れで動かす。
//!
//! - 上向きの速さ: いつも燃えている所では高さの平方根に比例し、出たり消えたりする所では一定（McCaffrey の式の形。係数は見積もり）
//! - 軸へ寄る流れ: 引き込まれる空気で、半径が高さとともに縮む（寄る速さは見積もり）
//! - 脈打ち: 根元にできる大きな渦が、f = 1.5 / √D（D は火床の径）で昇っていく（パフィング）。上向きの速さを波で変え、
//!   連続の式から決まる横向きの流れを足す
//! - 乱れ: 渦の大きさが火床の径の 1/4〜1.5 倍の、発散のない流れ（コルモゴロフの −5/3 乗のスペクトル）を、流れとともに上へ運ぶ
//! - 風: 部屋や庭の空気の流れ（honoo.rs の段階 44 と同じ）
//!
//! 塊は、燃え尽きる高さ（中央値が炎の高さ L = 50% の高さ。Heskestad の炎の高さの定義）まで昇ると暗くなって消える。温度は根元から
//! 先へ下がり、明るさは煤の量 × 煤の光（黒体 × 放射率 λ^−1.39、Hottel）で決める。シャッターが開いている間に動いた分は、
//! 塊を動いた向きに伸ばしたガウス形で表す（写真の上へ流れる筋）。
//!
//! 火の粉（段階 65）: 薪がはぜると、燃えている炭の小さなかけらが飛び出す。かけらは、炎と煙の柱の上向きの流れに引きずられ
//! （空気の抵抗。粒の重さと大きさで、流れについていける速さが決まる）、重さで落ちながら、外側から燃えて小さくなり（d² 則）、
//! 燃え尽きて消える。光は灰色体（黒体 × 放射率）で、光度は 放射率 × 粒の断面積 × 黒体の輝度 から、炎の光度に対する割合で決める。
use crate::math::V3;
use crate::scene::{Flame, XYZ_TO_REC709, cie_color_match};
use std::f64::consts::PI;

/// シェーダーで、まとめて箱を調べる塊の数
pub const CHUNK: usize = 32;
/// 煤の放射率の波長の指数（見える光の範囲。Hottel 1954）
pub const SOOT_ALPHA: f64 = 1.39;
/// 薪の置き方を書かないときの、燃えている所の数の既定
pub const SOURCES_DEFAULT: u32 = 7;
/// 薪の本数の上限
pub const MAX_LOGS: usize = 16;
/// 薪 1 本の上の、炎が立つ所の数
const SITES_PER_LOG: usize = 4;
/// 同時に光っている塊の数の目安
const ALIVE: f64 = 8000.0;
/// 塊を動かす時間の刻み（秒）
const DT: f64 = 1.0 / 500.0;
/// 塊が生きていられる時間の上限（秒）
const LIFE_MAX: f64 = 1.5;
/// いつも燃えている所の速さの係数（m/s を √m で割ったもの）と、出たり消えたりする所の速さの係数（m/s を kW^(1/5) で割ったもの）。
/// McCaffrey の相関の値（原典の PDF は読んでいないので、手元の値）
const K_CONT: f64 = 6.84;
const K_INT: f64 = 1.93;
/// 軸へ寄る速さ: 半径が e 分の 1 になる高さを、炎の高さのこの倍とする（見積もり）
const NECK: f64 = 1.6;
/// 脈打ちの、上向きの速さの変わる割合（見積もり）
const PUFF: f64 = 0.5;
/// 炎の上の首振りの、軸のずれの大きさ（火床の径に対する割合。見積もり）
const SWAY: f64 = 0.3;
/// 乱れの速さ（出たり消えたりする所の上向きの速さに対する標準偏差の割合。見積もり）
const TURB: f64 = 0.28;
/// 燃え尽きる高さのばらつき（ln の標準偏差。見積もり）
const BURN_SPREAD: f64 = 0.15;
/// 燃え尽きる高さが、脈打ちとともに変わる割合（見積もり）
const BURN_PUFF: f64 = 0.3;
/// 先の温度の、根元に対する割合（見積もり）
const TIP_COOL: f64 = 0.72;

/// 火の粉（段階 65）: 1 秒あたりに薪がはぜる回数と、1 回で飛ぶ火の粉の数の平均（見積もり。設定の maki_sparks を掛ける）
const SPARK_EVENTS: f64 = 6.0;
const SPARK_PER_EVENT: f64 = 5.0;
/// はぜる時刻を決める刻み（秒）
const SPARK_SLOT: f64 = 0.05;
/// 火の粉が飛んでいられる時間の上限（秒）
const SPARK_LIFE_MAX: f64 = 3.0;
/// 火の粉の直径の中央値（m）と、ln の標準偏差（見積もり）
const SPARK_D: f64 = 0.8e-3;
const SPARK_D_SPREAD: f64 = 0.5;
/// 炭の密度（kg/m³）
const SPARK_RHO: f64 = 200.0;
/// 燃え尽きる時間 = この値 × 直径²（d² 則。直径 0.8 mm で約 1.9 秒。見積もり）
const SPARK_BURN: f64 = 3.0e6;
/// 燃えている炭の温度の中央値（K。見積もり）と、ln の標準偏差
const SPARK_T: f64 = 1500.0;
const SPARK_T_SPREAD: f64 = 0.06;
/// 炭の放射率（灰色体）
const SPARK_EMIS: f64 = 0.9;
/// はぜて飛び出す速さの中央値（m/s。見積もり）
const SPARK_EJECT: f64 = 1.5;
/// 描くときの太さ（ガウスの標準偏差）の下限（m）: 本当の粒は画素より細く、光線がほとんど当たらないので、光度を保って太らせる
const SPARK_SIGMA: f64 = 1.0e-3;
/// 炎と煙の柱の空気の粘度（Pa·s）と密度（kg/m³）。600〜900 K ほどの空気の値
const GAS_MU: f64 = 3.5e-5;
const GAS_RHO: f64 = 0.45;
/// 重力の加速度（m/s²）
const GRAVITY: f64 = 9.81;

/// 煙（段階 66）: 薪 1 g が燃えて出る煙の粒（PM2.5）の量（g/g）。焚き火台の試験で 0.002、AP-42 の屋外の薪で 0.012（EPA）の間の見積もり
const SMOKE_YIELD: f64 = 0.008;
/// 薪の有効な燃焼熱（kJ/g。見積もり）
const WOOD_HEAT: f64 = 15.0;
/// 煙の粒 1 g あたりの、550 nm の光を弱める断面積（m²/g）。煤（全体の 1 割ほど）は 8.7（Mulholland）、残りの有機物の粒は 4 ほどとした見積もり
const SMOKE_MEE: f64 = 4.5;
/// 煙の粒の、散乱の割合（アルベド）と、前へ散らす度合い（HG の g）と、弱め方の波長の指数（オングストローム指数）。見積もり
pub const SMOKE_ALBEDO: f32 = 0.6;
pub const SMOKE_G: f32 = 0.6;
pub const SMOKE_ANGSTROM: f32 = 1.3;
/// 煙の塊を出す数（1 秒あたり）と、追う時間（秒）と、時間の刻み（秒）
const SMOKE_RATE: f64 = 400.0;
const SMOKE_LIFE: f64 = 2.0;
const SMOKE_DT: f64 = 0.01;

/// 塊 1 つ（ワールドの座標）
#[derive(Clone, Copy, Debug, Default)]
pub struct Blob {
    /// 露光の間の真ん中の位置
    pub c: V3,
    /// 動いた向き（単位ベクトル）
    pub a: V3,
    /// 向きに垂直な広がりと、向きに沿った広がり（ガウスの標準偏差、m）
    pub s_perp: f32,
    pub s_par: f32,
    /// 明るさ（Y）の割合（炎全体で 1）
    pub w: f32,
    /// 温度（K）
    pub t: f32,
    /// 灰色体の光（火の粉）。偽なら煤の光
    pub gray: bool,
}

/// 薪の火のライト 1 つ分の塊（CHUNK の倍数に、明るさ 0 の塊で埋めてある）と、CHUNK ごとの球（中心, 半径）
pub struct Fire {
    pub blobs: Vec<Blob>,
    pub chunks: Vec<[f32; 4]>,
    /// 全体を囲む球
    pub center: V3,
    pub radius: f32,
}

fn hash(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

/// 決まった乱数の列
struct Rng(u64);
impl Rng {
    fn new(a: u64, b: u64) -> Rng {
        Rng(hash(a.wrapping_mul(0x9e3779b97f4a7c15) ^ hash(b.wrapping_add(0x632be59bd9b4e019))))
    }
    fn u(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        (hash(self.0) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn n(&mut self) -> f64 {
        let (a, b) = (self.u().max(1e-300), self.u());
        (-2.0 * a.ln()).sqrt() * (2.0 * PI * b).cos()
    }
}

/// 煤の光の明るさ（Y）を 1 にする倍率。シェーダーの wl_soot と同じ式（560 nm の値を 1 にした放射率 × プランクの式）
pub fn soot_scale(t: f32) -> f32 {
    (1.0 / soot_xyz(t as f64, SOOT_ALPHA)[1]) as f32
}

/// 放射率 λ^−α の光（560 nm の値を 1 にした式）。α = 0 は灰色体
fn soot_spec(t: f64, nm: f64, alpha: f64) -> f64 {
    const C2: f64 = 14387768.8;
    let e0 = (C2 / (560.0 * t)).exp_m1();
    (560.0 / nm).powf(5.0 + alpha) * e0 / (C2 / (nm * t)).exp_m1()
}

fn soot_xyz(t: f64, alpha: f64) -> [f64; 3] {
    // 380〜720 nm の台形則（5 nm。planck_scale と同じ範囲と刻み）
    let mut xyz = [0.0; 3];
    for i in 0..69 {
        let nm = 380.0 + 5.0 * i as f64;
        let w = if i == 0 || i == 68 { 2.5 } else { 5.0 };
        let s = w * soot_spec(t, nm, alpha);
        let c = cie_color_match(i);
        for k in 0..3 {
            xyz[k] += s * c[k] as f64;
        }
    }
    xyz
}

/// 煤の光の明るさ（Y）の、温度による変わり方（倍率は任意。比だけを使う）。soot_spec は 560 nm の値を 1 にそろえてあるので、
/// そろえる前の プランクの式の 560 nm の値 1 / (exp(c₂ / 560T) − 1) を掛け戻す（段階 67。掛け戻すのを忘れていて、温度が下がっても
/// 塊が暗くならなかった。1900 K から 1368 K へ下がると 1/200 ほどになる）
pub fn soot_luminance(t: f64) -> f64 {
    const C2: f64 = 14387768.8;
    soot_xyz(t, SOOT_ALPHA)[1] / (C2 / (560.0 * t)).exp_m1()
}

/// 明るさ 1 の煤の光の色（リニアの Rec.709）
pub fn soot_rgb(t: f32) -> V3 {
    xyz_rgb(soot_xyz(t as f64, SOOT_ALPHA))
}

/// 明るさ 1 の灰色体の光の色（リニアの Rec.709。火の粉）
pub fn gray_rgb(t: f32) -> V3 {
    xyz_rgb(soot_xyz(t as f64, 0.0))
}

fn xyz_rgb(xyz: [f64; 3]) -> V3 {
    let k = 1.0 / xyz[1];
    std::array::from_fn(|r| (0..3).map(|c| XYZ_TO_REC709[r][c] as f64 * xyz[c] * k).sum::<f64>() as f32)
}

/// 黒体の輝度（cd/m²）: 683 lm/W × 視感度 × プランクの式（380〜720 nm の台形則）
pub fn blackbody_luminance(t: f64) -> f64 {
    const C1: f64 = 1.191042972e-16; // 2hc²（W·m²/sr）
    const C2: f64 = 1.438776877e-2; // hc/k（m·K）
    (0..69)
        .map(|i| {
            let lam = (380.0 + 5.0 * i as f64) * 1e-9;
            let w = if i == 0 || i == 68 { 2.5 } else { 5.0 };
            // 1 nm あたりの分光放射輝度
            let b = C1 / lam.powi(5) / (C2 / (lam * t)).exp_m1() * 1e-9;
            w * b * cie_color_match(i)[1] as f64
        })
        .sum::<f64>()
        * 683.0
}

/// 乱れの渦 1 つ: u = (k × a) cos(k·x' + φ)。x' は流れとともに上へ動く座標
struct Eddy {
    k: [f64; 3],
    ka: [f64; 3],
    ph: f64,
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// 薪の火の流れ（ライトのローカル座標。原点が火床の真ん中、+Z が上）
struct Flow {
    l: f64,
    u_int: f64,
    z_cont: f64,
    f_puff: f64,
    c_puff: f64,
    eddies: Vec<Eddy>,
    /// 風（時刻 t0 から DT ごと）
    wind: Vec<[f64; 2]>,
    /// 燃えている面の高さ（炎の高さと流れの高さはここから測る）
    z0: f64,
    /// 炎の上の首振り（x・y）: 軸のずれの振幅（火床の径に対する割合）, 周波数, 位相
    sway: [[f64; 3]; 2],
    /// 脈打ちの渦の輪の半径
    rv: f64,
    /// 煙の柱が始まる高さ（燃えている面から。McCaffrey の z/Q^(2/5) = 0.2）
    z_plume: f64,
    /// wind の最初の時刻
    t0: f64,
    /// 発熱（kW）
    q: f64,
}

impl Flow {
    fn new(f: &Flame, t0: f64, t1: f64) -> Flow {
        let (l, d) = (f.height as f64, f.width as f64);
        // 炎の高さから発熱（kW）: Heskestad の L = 0.235 Q^(2/5) − 1.02 D を逆に解く
        let q = ((l + 1.02 * d) / 0.235).powf(2.5);
        let u_int = K_INT * q.powf(0.2);
        let z_cont = (u_int / K_CONT).powi(2);
        let f_puff = 1.5 / d.max(0.02).sqrt();
        let mut r = Rng::new(f.seed as u64, 1);
        // 乱れ: 波長 D/4〜1.5D を対数で 16 本。1 本ずつの速さの振幅は k^(−1/3)（エネルギーのスペクトル k^(−5/3) の対数の刻み）
        let n = 16;
        let (k0, k1) = (2.0 * PI / (1.5 * d), 2.0 * PI / (0.25 * d));
        let mut eddies: Vec<Eddy> = (0..n)
            .map(|i| {
                let km = k0 * ((k1 / k0).ln() * (i as f64 + r.u()) / n as f64).exp();
                let dir = loop {
                    let v = [r.n(), r.n(), r.n()];
                    let s = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                    if s > 1e-6 {
                        break v.map(|x| x / s);
                    }
                };
                let a = [r.n(), r.n(), r.n()];
                let k = dir.map(|x| x * km);
                let ka = cross(k, a);
                let s = (ka[0] * ka[0] + ka[1] * ka[1] + ka[2] * ka[2]).sqrt().max(1e-12);
                let amp = km.powf(-1.0 / 3.0);
                Eddy { k, ka: ka.map(|x| x / s * amp), ph: 2.0 * PI * r.u() }
            })
            .collect();
        // 標準偏差を TURB × u_int にする（cos の 2 乗の平均は 1/2、3 方向の和を 1 方向あたりに直す）
        let var: f64 = eddies.iter().map(|e| 0.5 * (e.ka[0] * e.ka[0] + e.ka[1] * e.ka[1] + e.ka[2] * e.ka[2])).sum::<f64>() / 3.0;
        let k = TURB * u_int / var.sqrt().max(1e-12);
        eddies.iter_mut().for_each(|e| e.ka = e.ka.map(|x| x * k));
        let steps = ((t1 - t0) / DT).ceil() as usize + 2;
        let wind = (0..steps).map(|i| crate::honoo::air(f, t0 + i as f64 * DT)).collect();
        let sway = std::array::from_fn(|_| [SWAY * (0.6 + 0.8 * r.u()), f_puff * (0.35 + 0.3 * r.u()), 2.0 * PI * r.u()]);
        Flow { l, u_int, z_cont, f_puff, c_puff: 0.6 * u_int, eddies, wind, z0: 0.0, sway, rv: 0.5 * d, z_plume: 0.2 * q.powf(0.4), t0, q }
    }

    fn vel(&self, p: [f64; 3], t: f64, step: usize) -> [f64; 3] {
        let z = (p[2] - self.z0).max(0.0) + 0.02;
        let (w0, dw0) = if z < self.z_cont { (K_CONT * z.sqrt(), 0.5 * K_CONT / z.sqrt()) } else { (self.u_int, 0.0) };
        // 脈打ち: 上向きの速さを、上へ進む波で変える。横向きの流れは、軸対称の連続の式 u_r = −(r/2) ∂w/∂z から
        let kz = 2.0 * PI * self.f_puff / self.c_puff;
        let th = 2.0 * PI * self.f_puff * t - kz * z;
        // 脈打ちの渦は根元の近く（炎の高さの 3 割まで）ででき、上では消えていく。上まで同じ強さで掛けると、昇る塊が減速する所で
        // 縦に押し詰められ、炎の先が横に寝た帯になった。炎の先の出たり消えたりは、燃え尽きる高さをそろえることで出す
        let fade = 1.0 - smooth((z / self.l - 0.3) / 0.6);
        let pf = PUFF * fade;
        let m = 1.0 + pf * th.sin();
        let w = w0 * m;
        // 脈打ちの渦が横へ押す流れは、渦の輪（火床の半径ほど）の外では弱まる（式のままでは、軸から離れるほど強くなり、炎が横に
        // どこまでも広がってしまう）
        let r2 = p[0] * p[0] + p[1] * p[1];
        let ring = 1.0 / (1.0 + r2 / (self.rv * self.rv));
        let dw = dw0 * m - w0 * pf * kz * th.cos() * ring;
        // 軸へ寄る流れ: 引き込まれる空気が炎を細くするのは、いつも燃えている所（根元）だけ。その上の出たり消えたりする所では、
        // 上向きの速さが一定になり、炎は寄らずに、大きな渦で崩れて横へ広がる
        let neck = 1.0 - smooth((z / self.z_cont - 0.7) / 0.8);
        let inflow = w0 / (NECK * self.l) * neck;
        let ur = -0.5 * dw - inflow;
        let mut v = [p[0] * ur, p[1] * ur, w];
        // 炎の上の首振り: 炎の上半分の軸は、脈打ちの半分ほどの速さで横に振れる（火床の径ほどの渦が、流れとともに昇る）。
        // 速さとして足すと、昇る塊が同じ向きに押され続けて横へ流れ出す（炎の先が横に寝た帯になった）ので、軸のずれ
        // X(z, t) = A D up(z) sin(2π f (t − z/c) + φ) を決め、軸に乗って昇る塊の横の速さ ∂X/∂t + w ∂X/∂z を足す。ずれは A D を超えない
        let up = smooth(z / self.l);
        let dup = {
            let x = (z / self.l).clamp(0.0, 1.0);
            6.0 * x * (1.0 - x) / self.l
        };
        for (k, sw) in self.sway.iter().enumerate() {
            let om = 2.0 * PI * sw[1];
            let th = om * (t - z / self.c_puff) + sw[2];
            let amp = sw[0] * 2.0 * self.rv;
            v[k] += amp * (up * om * th.cos() + w * (dup * th.sin() - up * om / self.c_puff * th.cos()));
        }
        // 乱れ: 根元では弱く、上で強い
        let g = 0.3 + 0.6 * up;
        let zr = p[2] - self.z0 - 0.7 * self.u_int * t;
        for e in &self.eddies {
            let c = (e.k[0] * p[0] + e.k[1] * p[1] + e.k[2] * zr + e.ph).cos() * g;
            for i in 0..3 {
                v[i] += e.ka[i] * c;
            }
        }
        let wd = self.wind[step.min(self.wind.len() - 1)];
        v[0] += wd[0];
        v[1] += wd[1];
        v
    }

    /// 火の粉を運ぶ空気の速さ（段階 65）。炎の塊は炎の中だけを動くので vel のままでよいが、火の粉は炎の外へも飛ぶ。
    /// 炎と煙の柱の流れは、軸から離れるとガウス形で弱まり（柱の半径は火床の半径 + 高さの 0.12 倍。見積もり）、柱の外は
    /// まわりの空気（風）になる。炎より上の煙の柱では、上向きの速さが高さの −1/3 乗で弱まる（McCaffrey）
    fn gas(&self, p: [f64; 3], t: f64) -> [f64; 3] {
        let step = (((t - self.t0) / DT).max(0.0) as usize).min(self.wind.len() - 1);
        let wd = self.wind[step];
        let v = self.vel(p, t, step);
        let z = (p[2] - self.z0).max(0.0) + 0.02;
        let decay = if z > self.z_plume { (z / self.z_plume).powf(-1.0 / 3.0) } else { 1.0 };
        let b = self.rv + 0.12 * z;
        let k = decay * (-(p[0] * p[0] + p[1] * p[1]) / (b * b)).exp();
        [wd[0] + (v[0] - wd[0]) * k, wd[1] + (v[1] - wd[1]) * k, v[2] * k]
    }
}

/// 炎の立つ所
#[derive(Clone, Copy)]
struct Site {
    p: [f64; 3],
    w: f64,
    f: f64,
    ph: f64,
    along: [f64; 3],
}

/// 薪の置き方がないとき: 火床の径の 45% の円の中に n か所
fn disk_sites(n: u32, d: f64, r: &mut Rng) -> Vec<Site> {
    (0..n.max(1))
        .map(|_| {
            let (rr, a) = (0.45 * d * r.u().sqrt(), 2.0 * PI * r.u());
            Site { p: [rr * a.cos(), rr * a.sin(), 0.03], w: 0.3 + 0.7 * r.u(), f: 0.2 + 0.6 * r.u(), ph: 2.0 * PI * r.u(), along: [0.0; 3] }
        })
        .collect()
}

/// 薪の表面: 木は、熱を受けて分解したガスが表面から出て燃える。よく燃えるのは、上を向いた面（炎に照らされる）と、火床の
/// 真ん中に近い所（まわりの薪と炎から熱を受ける）。薪 1 本に SITES_PER_LOG か所、表面の点をこの重みで選ぶ
fn log_sites(f: &Flame, r: &mut Rng) -> Vec<Site> {
    let d = f.width as f64;
    let mut out = Vec::new();
    for lg in &f.logs[..f.n_logs as usize] {
        let p0 = [lg[0] as f64, lg[1] as f64, lg[2] as f64];
        let p1 = [lg[3] as f64, lg[4] as f64, lg[5] as f64];
        let rad = lg[6] as f64;
        let ax = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let len = (ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]).sqrt().max(1e-6);
        let a = ax.map(|x| x / len);
        // 軸に垂直な 2 つの向き
        let h = if a[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let e1 = {
            let c = cross(a, h);
            let n = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
            c.map(|x| x / n)
        };
        let e2 = cross(a, e1);
        let mut got = 0;
        for _ in 0..400 {
            if got == SITES_PER_LOG {
                break;
            }
            let (t, th) = (r.u(), 2.0 * PI * r.u());
            let n: [f64; 3] = std::array::from_fn(|i| e1[i] * th.cos() + e2[i] * th.sin());
            let p: [f64; 3] = std::array::from_fn(|i| p0[i] + ax[i] * t + n[i] * rad);
            let rho = (p[0] * p[0] + p[1] * p[1]).sqrt();
            let w = (0.25 + 0.75 * n[2]).max(0.0) * (-(rho / (0.7 * d)).powi(2)).exp();
            if r.u() < w {
                out.push(Site { p, w: 0.3 + 0.7 * r.u(), f: 0.2 + 0.6 * r.u(), ph: 2.0 * PI * r.u(), along: a });
                got += 1;
            }
        }
    }
    if out.is_empty() { disk_sites(SOURCES_DEFAULT, d, r) } else { out }
}

/// 0〜1 になめらかに上がる
fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// 煤の明るさの、燃え尽きる高さに対する割合 s での形: 根元の 15% で増え、70% から先は消えていく
fn glow(s: f64) -> f64 {
    if s <= 0.0 {
        0.0
    } else if s < 0.15 {
        let x = s / 0.15;
        x * x * (3.0 - 2.0 * x)
    } else if s < 0.5 {
        1.0
    } else if s < 1.05 {
        0.5 + 0.5 * (PI * (s - 0.5) / 0.55).cos()
    } else {
        0.0
    }
}

/// 時刻 time（秒）、露光時間 shutter（秒）の薪の火。base はライトの原点（火床の真ん中）、up・(eu, ev) は上と横の向き
/// 煙の塊 1 つ（ワールドの座標）。消散係数の場は e × 正規化した丸いガウス（1/m³）
#[derive(Clone, Copy, Debug, Default)]
pub struct Puff {
    pub c: V3,
    /// 広がり（ガウスの標準偏差、m）
    pub s: f32,
    /// 550 nm の光を弱める断面積（m²）
    pub e: f32,
}

/// 煙（段階 66、ライトのローカル座標からワールドへ）。炎の先が燃え尽きる所（炎の塊と同じ高さの分け方で、脈打ちとともに
/// 変わる）から煙の塊を出し、火の粉と同じ空気の流れ（炎と煙の柱・乱れ・風）で運ぶ。塊の広がりは煙の柱の半径とともに
/// 大きくなる（まわりの空気を引き込んで薄まる）。煙の量は 発熱 ÷ 燃焼熱 × 煙の粒の量 で、脈打ちとともに増減する
pub fn smoke(f: &Flame, sources: u32, time: f64, base: V3, up: V3, eu: V3, ev: V3) -> Vec<Puff> {
    let (l, d) = (f.height as f64, f.width as f64);
    if f.smoke <= 0.0 {
        return Vec::new();
    }
    let mut flow = Flow::new(f, time - SMOKE_LIFE, time);
    let mut r = Rng::new(f.seed as u64, 2);
    let src = if f.n_logs > 0 { log_sites(f, &mut r) } else { disk_sites(sources, d, &mut r) };
    flow.z0 = src.iter().map(|s| s.p[2]).sum::<f64>() / src.len() as f64;
    let z0 = flow.z0;
    // 1 秒あたりの煙の粒の量（g/s）を塊に分ける
    let per = SMOKE_YIELD * f.smoke as f64 * flow.q / WOOD_HEAT / SMOKE_RATE * SMOKE_MEE;
    let to_world =
        |p: [f64; 3]| -> V3 { std::array::from_fn(|i| base[i] + (eu[i] as f64 * p[0] + ev[i] as f64 * p[1] + up[i] as f64 * p[2]) as f32) };
    let (n0, n1) = (((time - SMOKE_LIFE) * SMOKE_RATE).floor() as i64, (time * SMOKE_RATE).floor() as i64);
    let mut out = Vec::new();
    for n in n0..=n1 {
        let tb = n as f64 / SMOKE_RATE;
        if tb > time {
            continue;
        }
        let mut r = Rng::new(f.seed as u64 ^ 0x7f4a7c159e3779b9, n as u64);
        // 燃え尽きる高さ（炎の塊と同じ分け方）の近く、軸のまわりから出る
        let zb = z0 + l * (1.0 + BURN_PUFF * (2.0 * PI * flow.f_puff * tb).sin()) * (BURN_SPREAD * r.n()).exp().clamp(0.4, 1.8);
        let mut p = [0.35 * flow.rv * r.n(), 0.35 * flow.rv * r.n(), zb];
        // 炎の先がちぎれて離れる時に多く出る
        let m = 1.0 + 0.5 * (2.0 * PI * flow.f_puff * tb).sin();
        let mut t = tb;
        while t < time {
            let h = SMOKE_DT.min(time - t);
            let v = flow.gas(p, t);
            for i in 0..3 {
                p[i] += v[i] * h;
            }
            t += h;
        }
        let age = (time - tb) / SMOKE_LIFE;
        // 追うのをやめる前の 3 割で薄めて消す（上の方ではもう十分に薄い）
        // 炎の先を離れてから 0.15 秒かけて濃くなる（炎の中の煤はまだ燃えていて、煙になるのは炎を出てから）
        let fade = (1.0 - smooth((age - 0.7) / 0.3)) * smooth((time - tb) / 0.15);
        let z = (p[2] - z0).max(0.0);
        let sg = 0.45 * (flow.rv + 0.12 * z);
        out.push(Puff { c: to_world(p), s: sg as f32, e: (per * m * fade) as f32 });
    }
    out
}

pub fn fire(f: &Flame, sources: u32, time: f64, shutter: f64, base: V3, up: V3, eu: V3, ev: V3) -> Fire {
    let (l, d) = (f.height as f64, f.width as f64);
    let t_end = time + 0.5 * shutter;
    let t_start = time - LIFE_MAX;
    // 風は、火の粉の生きていられる時間の分まで前から求める
    let flow = Flow::new(f, time - SPARK_LIFE_MAX, t_end);
    // 炎の立つ所（位置, 強さ, ゆっくり変わる速さ, 位相, 薪の軸の向き）。強さは時刻とともにゆっくり変わる
    let mut r = Rng::new(f.seed as u64, 2);
    let src = if f.n_logs > 0 { log_sites(f, &mut r) } else { disk_sites(sources, d, &mut r) };
    let mut flow = flow;
    // 燃えている面の高さ: 炎の立つ所の高さの平均（Heskestad の炎の高さは、燃えている面から測る）
    flow.z0 = src.iter().map(|s| s.p[2]).sum::<f64>() / src.len() as f64;
    let z0 = flow.z0;
    // 1 秒あたりに出す塊の数: 根元から炎の高さまで昇る時間 + 消えていく分を、生きている時間とする
    let t_up = 2.0 * (flow.z_cont.min(l)).sqrt() / K_CONT + (l - flow.z_cont).max(0.0) / flow.u_int;
    // 薪の強さで間引く割合の平均（強さ 0.3〜1 の平均 0.65 × ゆっくりした変化の平均 0.6）で割る
    let rate = ALIVE / (1.3 * t_up).max(0.05) / (0.65 * 0.6);
    let t0 = f.temperature as f64;
    let y0 = soot_luminance(t0);
    let (n0, n1) = ((t_start * rate).floor() as i64, (time * rate).floor() as i64);
    let to_world =
        |p: [f64; 3]| -> V3 { std::array::from_fn(|i| base[i] + (eu[i] as f64 * p[0] + ev[i] as f64 * p[1] + up[i] as f64 * p[2]) as f32) };
    let mut out = Vec::new();
    for n in n0..=n1 {
        let tb = n as f64 / rate;
        if tb > time {
            continue;
        }
        let mut r = Rng::new(f.seed as u64 ^ 0x5bd1e995, n as u64);
        let Site { p: sp0, w: sw, f: sf, ph: sp, along } = src[(r.u() * src.len() as f64) as usize % src.len()];
        // 薪の燃え方はゆっくり変わる（0.2〜0.8 Hz）
        let strength = sw * (0.6 + 0.4 * (2.0 * PI * sf * tb + sp).sin());
        if r.u() > strength {
            continue;
        }
        // 燃え尽きる高さは、生まれたときの脈打ちの向きでそろう（同じ時に出た塊はまとまって消え、炎の先がちぎれて離れる）
        let zb = z0 + l * (1.0 + BURN_PUFF * (2.0 * PI * flow.f_puff * tb).sin()) * (BURN_SPREAD * r.n()).exp().clamp(0.4, 1.8);
        // 炎の立つ所のまわり（薪の軸に沿って広く、横は狭く）から出る
        let (ja, jn) = (0.04 * r.n(), [0.01 * r.n(), 0.01 * r.n(), 0.01 * r.u()]);
        let mut p: [f64; 3] = std::array::from_fn(|i| sp0[i] + along[i] * ja + jn[i]);
        let z_birth = p[2];
        let s0 = 0.025 * d;
        let mut t = tb;
        let mut step = ((tb - flow.t0) / DT).max(0.0) as usize;
        let ta = time - 0.5 * shutter;
        let mut p_open = if tb >= ta { Some(p) } else { None };
        let mut p_now = None;
        let mut alive = true;
        while t < t_end {
            if p_open.is_none() && t >= ta {
                p_open = Some(p);
            }
            if p_now.is_none() && t >= time {
                p_now = Some(p);
            }
            let v = flow.vel(p, t, step);
            for i in 0..3 {
                p[i] += v[i] * DT;
            }
            t += DT;
            step += 1;
            if (p[2] - z_birth) / (zb - z_birth).max(1e-3) > 1.15 && t < time {
                alive = false;
                break;
            }
        }
        if !alive {
            continue;
        }
        let pn = p_now.unwrap_or(p);
        let po = p_open.unwrap_or(pn);
        let s = (pn[2] - z_birth).max(0.0) / (zb - z_birth).max(1e-3);
        let g = glow(s);
        if g <= 1e-4 {
            continue;
        }
        // 温度: 根元から 1/4 までは同じで、その上は先まで直線で下がる（出たり消えたりする所では、温度の上がり分が高さとともに
        // 直線で減る。McCaffrey）
        let temp = t0 * (1.0 - (1.0 - TIP_COOL) * ((s - 0.25) / 0.75).clamp(0.0, 1.15));
        let y = soot_luminance(temp) / y0;
        // 燃え尽きていく塊は、煤が外側から燃えて小さくなる（丸い玉のまま消えると、ちぎれた炎が浮いた玉に見えた）
        let sigma = (s0 + 0.02 * (pn[2] - z_birth).max(0.0)) * (1.0 - 0.5 * smooth((s - 0.5) / 0.5));
        // 露光の間に動いた分: 一様に動く線分を、分散が同じガウスにする
        let mv = [p[0] - po[0], p[1] - po[1], p[2] - po[2]];
        let ml = (mv[0] * mv[0] + mv[1] * mv[1] + mv[2] * mv[2]).sqrt();
        let a = if ml > 1e-9 { mv.map(|x| x / ml) } else { [0.0, 0.0, 1.0] };
        let mid = [0.5 * (p[0] + po[0]), 0.5 * (p[1] + po[1]), 0.5 * (p[2] + po[2])];
        let aw = to_world(a);
        let aw: V3 = std::array::from_fn(|i| aw[i] - base[i]);
        out.push(Blob {
            c: to_world(mid),
            a: aw,
            s_perp: sigma as f32,
            s_par: (sigma * sigma + ml * ml / 12.0).sqrt() as f32,
            w: (g * y) as f32,
            t: temp as f32,
            gray: false,
        });
    }
    // 火の粉（ローカル座標）をワールドへ
    let sparks = spark_blobs(f, &flow, &src, time, shutter)
        .into_iter()
        .map(|b| {
            let aw = to_world(b.a.map(|x| x as f64));
            Blob { c: to_world(b.c.map(|x| x as f64)), a: std::array::from_fn(|i| aw[i] - base[i]), ..b }
        })
        .collect();
    finish(out, sparks, base, f)
}

/// 火の粉（段階 65、ライトのローカル座標）。はぜる時刻は SPARK_SLOT ごとの乱数で決まるので、同じ時刻なら同じ火の粉になる。
/// 露光の間の通り道を、いくつかの伸ばしたガウスに分けて描く（曲がりと、回りながら光り方が変わるのが出る）
fn spark_blobs(f: &Flame, flow: &Flow, src: &[Site], time: f64, shutter: f64) -> Vec<Blob> {
    let mut out = Vec::new();
    let rate = SPARK_EVENTS * f.sparks.max(0.0) as f64 * SPARK_SLOT;
    if rate <= 0.0 || src.is_empty() {
        return out;
    }
    let (ta, te) = (time - 0.5 * shutter, time + 0.5 * shutter);
    let cd = (f.candela as f64).max(1e-9);
    let n0 = ((time - SPARK_LIFE_MAX) / SPARK_SLOT).floor() as i64;
    let n1 = (te / SPARK_SLOT).floor() as i64;
    for ns in n0..=n1 {
        let mut r = Rng::new(f.seed as u64 ^ 0x2545f4914f6cdd1d, ns as u64);
        // その刻みにはぜる回数（ポアソン分布）
        let mut k = 0;
        let (mut acc, lim) = (r.u(), (-rate).exp());
        while acc > lim && k < 20 {
            acc *= r.u();
            k += 1;
        }
        for _ in 0..k {
            let te_ev = (ns as f64 + r.u()) * SPARK_SLOT;
            let site = src[(r.u() * src.len() as f64) as usize % src.len()];
            // 1 回のはぜで飛ぶ数: 1 + ポアソン
            let mut m = 1;
            let (mut a2, l2) = (r.u(), (-(SPARK_PER_EVENT - 1.0)).exp());
            while a2 > l2 && m < 30 {
                a2 *= r.u();
                m += 1;
            }
            for _ in 0..m {
                let d0 = (SPARK_D * (SPARK_D_SPREAD * r.n()).exp()).clamp(0.15e-3, 2.5e-3);
                let temp = SPARK_T * (SPARK_T_SPREAD * r.n()).exp();
                let t_burn = (SPARK_BURN * d0 * d0 * (0.3 * r.n()).exp()).min(SPARK_LIFE_MAX);
                let (rot_f, rot_ph) = (4.0 + 8.0 * r.u(), 2.0 * PI * r.u());
                let dir = {
                    let v = [r.n(), r.n(), r.n() + 1.5];
                    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-9);
                    v.map(|x| x / n)
                };
                let sp = SPARK_EJECT * (0.4 * r.n()).exp();
                let jit = [0.01 * r.n(), 0.01 * r.n(), 0.01 * r.u()];
                if te_ev > te || te_ev + t_burn < ta {
                    continue;
                }
                let mut p: [f64; 3] = std::array::from_fn(|i| site.p[i] + jit[i]);
                let mut v: [f64; 3] = dir.map(|x| x * sp);
                let mut t = te_ev;
                // 露光の間の (時刻, 位置, 直径)
                let mut path: Vec<(f64, [f64; 3], f64)> = Vec::new();
                let t_die = (te_ev + t_burn).min(te);
                loop {
                    let d = d0 * (1.0 - (t - te_ev) / t_burn).max(0.0).sqrt();
                    if t >= ta {
                        path.push((t, p, d));
                    }
                    // 燃え尽きたか、火床（ライトの原点の高さ）まで落ちた
                    if t >= t_die || d <= 0.0 || p[2] < -0.02 {
                        break;
                    }
                    let h = DT.min(t_die - t).max(1e-6);
                    // 空気の抵抗（Schiller–Naumann）: 粒は、流れの速さ + 落ちる速さ（g τ）へ、時定数 τ で近づく
                    let u = flow.gas(p, t);
                    let rel = ((u[0] - v[0]).powi(2) + (u[1] - v[1]).powi(2) + (u[2] - v[2]).powi(2)).sqrt();
                    let re = GAS_RHO * rel * d / GAS_MU;
                    let tau = SPARK_RHO * d * d / (18.0 * GAS_MU * (1.0 + 0.15 * re.powf(0.687)));
                    let e = (-h / tau.max(1e-9)).exp();
                    let target = [u[0], u[1], u[2] - GRAVITY * tau];
                    for i in 0..3 {
                        let v1 = target[i] + (v[i] - target[i]) * e;
                        p[i] += 0.5 * (v[i] + v1) * h;
                        v[i] = v1;
                    }
                    t += h;
                }
                if path.len() < 2 {
                    continue;
                }
                // 通り道を、長さ 8 mm ほどの区切りに分ける（2〜8 個）
                let len: f64 = path.windows(2).map(|w| dist3(w[0].1, w[1].1)).sum();
                let segs = ((len / 0.008).ceil() as usize).clamp(1, 8).min(path.len() - 1);
                for sgi in 0..segs {
                    let i0 = sgi * (path.len() - 1) / segs;
                    let i1 = (sgi + 1) * (path.len() - 1) / segs;
                    let (ta0, pa, _) = path[i0];
                    let (tb1, pb, _) = path[i1];
                    let dm = path[(i0 + i1) / 2].2;
                    let tm = 0.5 * (ta0 + tb1);
                    let mv = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
                    let ml = (mv[0] * mv[0] + mv[1] * mv[1] + mv[2] * mv[2]).sqrt();
                    let a = if ml > 1e-9 { mv.map(|x| x / ml) } else { [0.0, 0.0, 1.0] };
                    // 光度（cd）: 放射率 × 断面積 × 黒体の輝度。回りながら（平たいかけら）光り方が変わる。露光の中で光っていた時間の割合を掛ける
                    let iv = SPARK_EMIS * PI * 0.25 * dm * dm * blackbody_luminance(temp) * (1.0 + 0.5 * (2.0 * PI * rot_f * tm + rot_ph).sin());
                    let frac = (tb1 - ta0) / shutter.max(1e-6);
                    let sg = SPARK_SIGMA.max(0.5 * dm);
                    // 区切りの間隔の半分を広がりにすると、つないだ筋の明るさがほぼ一様になる
                    let spar = if segs == 1 { (sg * sg + ml * ml / 12.0).sqrt() } else { (sg * sg + 0.25 * ml * ml).sqrt() };
                    out.push(Blob {
                        c: std::array::from_fn(|i| (0.5 * (pa[i] + pb[i])) as f32),
                        a: a.map(|x| x as f32),
                        s_perp: sg as f32,
                        s_par: spar as f32,
                        w: (iv * frac / cd) as f32,
                        t: temp as f32,
                        gray: true,
                    });
                }
            }
        }
    }
    out
}

fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// 炎の塊の明るさを合わせて 1 にし（火の粉は炎の光度に対する割合のまま足す）、近い塊が同じ CHUNK に入るように並べ、
/// CHUNK ごとの球を作る
fn finish(mut b: Vec<Blob>, sparks: Vec<Blob>, base: V3, f: &Flame) -> Fire {
    let sum: f64 = b.iter().map(|x| x.w as f64).sum();
    if b.is_empty() || sum <= 0.0 {
        // 何も光っていない時刻: 真ん中に小さな塊を 1 つ置く（光度は保つ）
        b = vec![Blob { c: base, a: [0.0, 0.0, 1.0], s_perp: 0.02, s_par: 0.02, w: 1.0, t: f.temperature, gray: false }];
    } else {
        b.iter_mut().for_each(|x| x.w = (x.w as f64 / sum) as f32);
    }
    b.extend(sparks.into_iter().filter(|x| x.w > 0.0));
    // モートン順
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for x in &b {
        for i in 0..3 {
            lo[i] = lo[i].min(x.c[i]);
            hi[i] = hi[i].max(x.c[i]);
        }
    }
    let key = |c: V3| -> u64 {
        let q = |i: usize| (((c[i] - lo[i]) / (hi[i] - lo[i]).max(1e-6)) * 1023.0).clamp(0.0, 1023.0) as u64;
        let spread = |mut v: u64| {
            v = (v | (v << 16)) & 0x0300_00ff;
            v = (v | (v << 8)) & 0x0300_f00f;
            v = (v | (v << 4)) & 0x030c_30c3;
            (v | (v << 2)) & 0x0924_9249
        };
        spread(q(0)) | spread(q(1)) << 1 | spread(q(2)) << 2
    };
    b.sort_by_key(|x| key(x.c));
    while b.len() % CHUNK != 0 {
        b.push(Blob { c: b[b.len() - 1].c, a: [0.0, 0.0, 1.0], s_perp: 1e-3, s_par: 1e-3, w: 0.0, t: f.temperature, gray: false });
    }
    let reach = |x: &Blob| 5.0 * x.s_perp.max(x.s_par);
    let dist = |a: V3, c: V3| ((a[0] - c[0]).powi(2) + (a[1] - c[1]).powi(2) + (a[2] - c[2]).powi(2)).sqrt();
    let chunks: Vec<[f32; 4]> = b
        .chunks(CHUNK)
        .map(|ch| {
            let live: Vec<&Blob> = ch.iter().filter(|x| x.w > 0.0).collect();
            let n = live.len().max(1) as f32;
            let c: V3 = std::array::from_fn(|i| live.iter().map(|x| x.c[i]).sum::<f32>() / n);
            let r = live.iter().map(|x| dist(x.c, c) + reach(x)).fold(0.0f32, f32::max);
            [c[0], c[1], c[2], r]
        })
        .collect();
    let live: Vec<&Blob> = b.iter().filter(|x| x.w > 0.0).collect();
    let n = live.len() as f32;
    let center: V3 = std::array::from_fn(|i| live.iter().map(|x| x.c[i]).sum::<f32>() / n);
    let radius = live.iter().map(|x| dist(x.c, center) + reach(x)).fold(0.0f32, f32::max);
    Fire { blobs: b, chunks, center, radius }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flame() -> Flame {
        Flame { height: 0.6, width: 0.3, candela: 450.0, temperature: 1900.0, seed: crate::honoo::seed("Kagaribi"), ..Default::default() }
    }

    /// 煤の光の明るさが 1 で、黒体より少し青い（同じ温度で赤と青の比が小さい）
    #[test]
    fn soot_color() {
        for t in [1200.0f32, 1500.0, 1900.0] {
            let c = soot_rgb(t);
            let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            assert!((y - 1.0).abs() < 2e-3, "{t} K の明るさ {y}");
            let bb = crate::scene::blackbody_rec709(t);
            eprintln!("{t} K 煤 {c:?} 黒体 {bb:?}");
            assert!(c[0] / c[1].max(1e-6) < bb[0] / bb[1].max(1e-6));
        }
    }

    /// 塊の数・明るさの和・形（上へ行くほど軸に寄る）
    #[test]
    fn fire_shape() {
        let f = flame();
        let fi = fire(&f, 7, 3.0, 1.0 / 48.0, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let live: Vec<&Blob> = fi.blobs.iter().filter(|b| b.w > 0.0).collect();
        let sum: f32 = live.iter().map(|b| b.w).sum();
        eprintln!("塊 {} 個, 球 {:?} 半径 {}", live.len(), fi.center, fi.radius);
        assert!(live.len() > 1000 && live.len() < 15000);
        assert!((sum - 1.0).abs() < 1e-3);
        assert_eq!(fi.blobs.len() % CHUNK, 0);
        // 明るさで重みを付けた高さの平均は、炎の高さの 2〜7 割
        let zm: f32 = live.iter().map(|b| b.w * b.c[2]).sum();
        eprintln!("明るさの高さの平均 {zm}");
        assert!(zm > 0.12 && zm < 0.42);
        // 上の出たり消えたりする所では、炎は寄らずに崩れて広がるが、横へ流れ出してはいない（根元の 3 倍まで）
        let rad = |lo: f32, hi: f32| {
            let s: Vec<&&Blob> = live.iter().filter(|b| b.c[2] >= lo && b.c[2] < hi).collect();
            let w: f32 = s.iter().map(|b| b.w).sum();
            s.iter().map(|b| b.w * (b.c[0] * b.c[0] + b.c[1] * b.c[1]).sqrt()).sum::<f32>() / w.max(1e-9)
        };
        let (r0, r1) = (rad(0.0, 0.15), rad(0.35, 0.7));
        // 炎の先（燃えている面から 0.45 m より上）の、軸からの距離の明るさの重み付き平均を、いくつかの時刻で見る
        for t in [2.0, 2.3, 2.6, 2.9, 3.2] {
            let fi = fire(&f, 7, t, 1.0 / 48.0, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
            let s: Vec<&Blob> = fi.blobs.iter().filter(|b| b.w > 0.0 && b.c[2] > 0.48).collect();
            let w: f32 = s.iter().map(|b| b.w).sum();
            let rm = s.iter().map(|b| b.w * (b.c[0] * b.c[0] + b.c[1] * b.c[1]).sqrt()).sum::<f32>() / w.max(1e-9);
            eprintln!("時刻 {t}: 先の明るさ {w:.3}, 軸からの距離 {rm:.3}");
            assert!(rm < 0.25);
        }
        eprintln!("軸からの距離 根元 {r0} 上 {r1}");
        assert!(r1 < 3.0 * r0);
    }

    /// 炎の見える高さ（段階 67）: 横から見た明るさ（塊の光を視線に沿って積分したもの）が、決めた明るさを超える所がある高さを、
    /// 多くの時刻で数え、見えている割合が 50% になる高さを Heskestad の炎の高さと比べる。決める明るさは、時刻で平均した
    /// 一番明るい所に対する割合で、いくつか試す。温度で暗くならなかった段階 66 の明るさも、重みを付け直して並べる
    #[test]
    #[ignore]
    fn flame_height() {
        const C2: f64 = 14387768.8;
        let f = flame();
        let b560 = |t: f64| 1.0 / (C2 / (560.0 * t)).exp_m1();
        let t0 = f.temperature as f64;
        let (nx, nz, h) = (121usize, 251usize, 0.01f64);
        let frames: Vec<Vec<f64>> = (0..160)
            .map(|k| 2.0 + 0.1371 * k as f64)
            .flat_map(|t| {
                let fi = fire(&f, 7, t, 1.0 / 48.0, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
                let live: Vec<Blob> = fi.blobs.into_iter().filter(|b| b.w > 0.0 && !b.gray).collect();
                // 0: 今の明るさ、1: 段階 66 の明るさ（560 nm のプランクの式の比で割り戻す）
                [0, 1].map(|v| {
                    let ws: Vec<f64> = live.iter().map(|b| if v == 0 { b.w as f64 } else { b.w as f64 * b560(t0) / b560(b.t as f64) }).collect();
                    let sum: f64 = ws.iter().sum();
                    let mut img = vec![0.0f64; nx * nz];
                    for (b, w) in live.iter().zip(&ws) {
                        // 視線（y）に沿って積分した 2 次元のガウス: x・z の共分散
                        let (sp, sa) = ((b.s_perp as f64).powi(2), (b.s_par as f64).powi(2));
                        let a = b.a.map(|x| x as f64);
                        let (cxx, czz, cxz) = (sp + (sa - sp) * a[0] * a[0], sp + (sa - sp) * a[2] * a[2], (sa - sp) * a[0] * a[2]);
                        let det = (cxx * czz - cxz * cxz).max(1e-12);
                        let k = w / sum / (2.0 * PI * det.sqrt());
                        let r = 4.0 * cxx.max(czz).sqrt();
                        let (bx, bz) = (b.c[0] as f64, b.c[2] as f64);
                        let ix0 = (((bx - r) / h + 60.0).floor().max(0.0)) as usize;
                        let ix1 = (((bx + r) / h + 60.0).ceil().min(nx as f64 - 1.0)) as usize;
                        let iz0 = (((bz - r) / h).floor().max(0.0)) as usize;
                        let iz1 = (((bz + r) / h).ceil().min(nz as f64 - 1.0)) as usize;
                        for iz in iz0..=iz1.max(iz0) {
                            for ix in ix0..=ix1.max(ix0) {
                                let (dx, dz) = ((ix as f64 - 60.0) * h - bx, iz as f64 * h - bz);
                                let q = (czz * dx * dx - 2.0 * cxz * dx * dz + cxx * dz * dz) / det;
                                if q < 32.0 {
                                    img[iz * nx + ix] += k * (-0.5 * q).exp();
                                }
                            }
                        }
                    }
                    img
                })
            })
            .collect();
        let l = f.height as f64;
        for v in 0..2 {
            let fr: Vec<&Vec<f64>> = frames.iter().skip(v).step_by(2).collect();
            let peak = fr.iter().map(|im| im.iter().cloned().fold(0.0, f64::max)).sum::<f64>() / fr.len() as f64;
            let mut line = format!("{}: ", if v == 0 { "温度で暗くなる（今）" } else { "暗くならない（段階 66）" });
            for th in [3e-5, 1e-4, 1e-3, 0.01, 0.1] {
                // 高さごとの、見えている時刻の割合
                let frac: Vec<f64> = (0..nz)
                    .map(|iz| fr.iter().filter(|im| im[iz * nx..(iz + 1) * nx].iter().any(|&x| x > th * peak)).count() as f64 / fr.len() as f64)
                    .collect();
                let z50 = (0..nz).rev().find(|&iz| frac[iz] >= 0.5).map_or(0.0, |iz| iz as f64 * h);
                line += &format!("{th:.0e} → {:.2} m（L の {:.2} 倍）  ", z50, z50 / l);
            }
            eprintln!("{line}");
        }
    }

    /// 黒体の輝度: 白金の凝固点（2042 K）の黒体は 60 cd/cm²（カンデラの旧定義）
    #[test]
    fn soot_dims() {
        // 煤の光の明るさの比を、放射率 λ^−α × プランクの式を そろえずに積分したものと比べる
        let abs = |t: f64| -> f64 {
            (0..69)
                .map(|i| {
                    let nm = 380.0 + 5.0 * i as f64;
                    let w = if i == 0 || i == 68 { 2.5 } else { 5.0 };
                    w * nm.powf(-5.0 - SOOT_ALPHA) / (14387768.8 / (nm * t)).exp_m1() * cie_color_match(i)[1] as f64
                })
                .sum()
        };
        for t in [1000.0, 1368.0, 1600.0] {
            let (a, b) = (soot_luminance(t) / soot_luminance(1900.0), abs(t) / abs(1900.0));
            eprintln!("{t} K の明るさ / 1900 K: {a:.3e}");
            assert!((a / b - 1.0).abs() < 1e-9, "{t} K: {a} と {b}");
            assert!(a < 0.1);
        }
    }

    #[test]
    fn luminance() {
        let l = blackbody_luminance(2042.0);
        eprintln!("2042 K の黒体の輝度 {l:.0} cd/m², 1500 K {:.0}", blackbody_luminance(1500.0));
        assert!((l / 6.0e5 - 1.0).abs() < 0.05);
    }

    /// 火の粉: いくつか飛んでいて、炎よりずっと暗く（1 つの光度は炎の 1 万分の 1 未満）、根元より上にある。0 にすると出ない
    #[test]
    fn sparks() {
        let f = flame();
        let mut n = 0;
        for t in [2.0, 2.5, 3.0, 3.5] {
            let fi = fire(&f, 7, t, 1.0 / 48.0, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
            let sp: Vec<&Blob> = fi.blobs.iter().filter(|b| b.gray && b.w > 0.0).collect();
            let zmax = sp.iter().map(|b| b.c[2]).fold(0.0f32, f32::max);
            let wmax = sp.iter().map(|b| b.w).fold(0.0f32, f32::max);
            eprintln!("時刻 {t}: 火の粉の塊 {} 個, 一番高い所 {zmax:.2} m, 一番明るい塊 {wmax:.2e}, 球の半径 {:.2}", sp.len(), fi.radius);
            assert!(wmax < 1e-4);
            assert!(sp.iter().all(|b| b.c[2] > -0.05));
            n += sp.len();
        }
        assert!(n > 0);
        let f0 = Flame { sparks: 0.0, ..f };
        let fi = fire(&f0, 7, 3.0, 1.0 / 48.0, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        assert!(fi.blobs.iter().all(|b| !b.gray));
    }

    /// 煙: 煙の柱を横に抜ける光学的厚さ（いくつかの時刻の平均）が、炎の上で 0.02〜1（薄い煙）。0 にすると出ない
    #[test]
    fn smoke_depth() {
        let f = flame();
        let tau = |ps: &[Puff], z: f32| -> f64 {
            // y の向きに、軸 (0, 0, z) を通る直線
            ps.iter()
                .map(|p| {
                    let (dx, dz) = (p.c[0] as f64, (p.c[2] - z) as f64);
                    let s = p.s as f64;
                    p.e as f64 / (2.0 * PI * s * s) * (-(dx * dx + dz * dz) / (2.0 * s * s)).exp()
                })
                .sum()
        };
        for z in [0.8f32, 1.2, 1.8, 2.5] {
            let m: f64 = [2.0, 2.4, 2.8, 3.2]
                .iter()
                .map(|&t| tau(&smoke(&f, 7, t, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), z))
                .sum::<f64>()
                / 4.0;
            eprintln!("高さ {z} m: 煙の柱を横に抜ける光学的厚さ {m:.3}");
            assert!(m > 0.005 && m < 1.0);
        }
        let ps = smoke(&f, 7, 3.0, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        eprintln!("塊 {} 個, 一番高い所 {:.2} m", ps.len(), ps.iter().map(|p| p.c[2]).fold(0.0f32, f32::max));
        assert!(smoke(&Flame { smoke: 0.0, ..f }, 7, 3.0, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).is_empty());
    }

    /// 同じ時刻なら同じ炎、時刻が違えば違う炎
    #[test]
    fn fire_repeat() {
        let f = flame();
        let g = |t: f64| fire(&f, 7, t, 0.02, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let (a, b, c) = (g(2.0), g(2.0), g(2.1));
        assert_eq!(a.blobs.len(), b.blobs.len());
        assert!(a.blobs.iter().zip(&b.blobs).all(|(x, y)| x.c == y.c && x.w == y.w));
        assert!(a.blobs.len() != c.blobs.len() || a.blobs.iter().zip(&c.blobs).any(|(x, y)| x.c != y.c));
    }
}
