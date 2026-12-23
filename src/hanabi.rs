//! 花火の色の光（段階 58）: 星（色火薬の粒）が燃えるときの炎色反応の発光スペクトル。
//!
//! 花火の色は、炎の中の金属の分子（SrCl・SrOH・BaCl・CuCl・CaCl）と原子（Na）が出す線と帯の光で決まる。帯の位置は
//! Wikipedia「Pyrotechnic colorant」の表と、炎で測った SrOH の帯（van der Hurk ほか 1974）、塩化バリウムの緑 507〜532 nm・
//! ストロンチウムの赤 605〜682 nm（Conkling 1990）による。帯の幅は表の範囲の幅を半値全幅とし、帯どうしの強さの比は
//! 見つからなかったので見積もり（表で「最も強い」「強い」「弱い」とされたものを、その順にした）。
//! ナトリウムの D 線（589.0・589.6 nm）は、花火の炎では自己吸収で広がるので、半値全幅 6 nm とした（見積もり）。
//! 紫は、赤（ストロンチウム）と青（銅）を混ぜた星。白・銀（金属の燃える粒）と金・柳（炭の火の粉）は線ではなく黒体の光なので、
//! ここには入れず、発光の黒体（段階 36）で描く。
//!
//! 発光のマテリアルに `hakko`（1 = 蛍、2 以上 = 花火の色）を入れる。シェーダーの `wl_hanabi` は同じ表を持つ。

use crate::scene::{XYZ_TO_REC709, cie_color_match};
use std::f64::consts::PI;

/// 花火の色の名前（`hakko` の 2〜7 に対応する）
pub const IRO: [&str; 6] = ["赤", "緑", "青", "黄", "橙", "紫"];

/// 帯: (中心 nm, 半値全幅 nm, 強さ)。色ごとの帯の表（シェーダーの HANABI_BANDS と同じ）
pub const BANDS: [&[(f64, f64, f64)]; 6] = [
    // 赤: SrOH 606（600〜613）、SrCl 620・631・643、SrOH 647・669・682（炎の帯）
    &[(606.0, 13.0, 1.0), (620.0, 6.0, 0.55), (631.0, 8.0, 0.6), (643.0, 6.0, 0.5), (647.0, 10.0, 0.45), (669.0, 10.0, 0.35), (682.0, 10.0, 0.3)],
    // 緑: BaCl 513・526・531.5（511〜515・524〜528・530〜533）、BaOH 487、BaO 549・564（弱い）
    &[(513.0, 4.0, 0.8), (526.0, 4.0, 1.0), (531.5, 3.0, 0.8), (487.0, 6.0, 0.15), (549.0, 6.0, 0.1), (564.0, 6.0, 0.1)],
    // 青: CuCl の強い帯 403〜456 を 5 つの山、476〜488 の山、弱い帯 460〜530
    &[
        (420.0, 8.0, 0.6),
        (428.0, 8.0, 0.9),
        (435.0, 8.0, 1.0),
        (443.0, 8.0, 0.9),
        (452.0, 8.0, 0.7),
        (480.0, 10.0, 0.35),
        (498.0, 12.0, 0.15),
        (515.0, 12.0, 0.12),
        (526.0, 10.0, 0.1),
    ],
    // 黄: Na の D 線（589.0 が 589.6 の 2 倍）
    &[(589.0, 6.0, 1.0), (589.6, 6.0, 0.5)],
    // 橙: CaCl 595・605.5（591〜599・603〜608、最も強い）、CaO 553・620（弱い）
    &[(595.0, 8.0, 1.0), (605.5, 5.0, 0.9), (553.0, 8.0, 0.25), (620.0, 8.0, 0.2)],
    // 紫: 赤の帯と青の帯（下の MURASAKI の重みで混ぜる。ここは空）
    &[],
];

/// 紫の星の、赤と青の帯の重み
pub const MURASAKI: (f64, f64) = (0.8, 1.0);

fn bands(i: usize, nm: f64) -> f64 {
    BANDS[i].iter().map(|&(c, w, a)| a * (-0.5 * ((nm - c) / (w / 2.354_820_045)).powi(2)).exp()).sum()
}

/// 花火の色 iro（0 = 赤 … 5 = 紫）の 1 nm あたりの放射輝度の形
pub fn spec(iro: usize, nm: f64) -> f64 {
    if iro == 5 { MURASAKI.0 * bands(0, nm) + MURASAKI.1 * bands(2, nm) } else { bands(iro, nm) }
}

/// 明るさを 1（∫ L ȳ dλ = 1）にする倍率。帯が細いので 1 nm 刻みで積分する（等色関数は 5 nm の表を直線で補う）
pub fn scale(iro: usize) -> f32 {
    (1.0 / integrate(iro)[1]) as f32
}

fn integrate(iro: usize) -> [f64; 3] {
    let mut xyz = [0.0f64; 3];
    for i in 0..=340 {
        let nm = 380.0 + i as f64;
        let w = if i == 0 || i == 340 { 0.5 } else { 1.0 };
        let s = w * spec(iro, nm);
        let j = ((nm - 380.0) / 5.0) as usize;
        let (j, f) = if j >= 68 { (67, 1.0) } else { (j, (nm - 380.0) / 5.0 - j as f64) };
        for (c, x) in xyz.iter_mut().enumerate() {
            *x += s * (cie_color_match(j)[c] as f64 * (1.0 - f) + cie_color_match(j + 1)[c] as f64 * f);
        }
    }
    xyz
}

/// 明るさ 1 の花火の色（リニアの Rec.709。線の光なので、ほとんどの色で負の成分がある）
pub fn rgb(iro: usize) -> [f32; 3] {
    let xyz = integrate(iro);
    let k = 1.0 / xyz[1];
    std::array::from_fn(|r| (0..3).map(|c| XYZ_TO_REC709[r][c] as f64 * xyz[c] * k).sum::<f64>() as f32)
}

/// 色度 (x, y)
pub fn chromaticity(iro: usize) -> (f64, f64) {
    let v = integrate(iro);
    let s = v[0] + v[1] + v[2];
    (v[0] / s, v[1] / s)
}

// ---- 段階 68: 玉の打ち上げと、星の飛び方・光り方 ----
//
// 段階 58 はアドオン（addon/blendrt/hanabi.py）が星の通り道を光る管のメッシュにしていた。ここでは、玉を 1 つのライト
// （花火の光源）にし、描く時刻とシャッターの開いている間に、玉が筒から昇り（昇り曲導の火の粉を残し）、頂点で開いて、
// 星が空気の中を飛びながら燃える光を、星ごとの通り道の線分の集まりにする。線分は両端で光の量が直線で変わる、
// 太さ flame のガウスの線で、シェーダーの hanabi_line が光線に沿って式のまま積分する。

/// 色の番号: 0〜5 は炎色反応の色（IRO）、6 は炭の火の粉（金。菊の尾・曲導）、7 は金属の燃える粒（銀）
pub const SUMI: u32 = 6;
pub const GIN: u32 = 7;
/// 黒体の温度（K）: 炭の火の粉（約 1,500 ℃）と金属の燃える粒（段階 58 と同じ）
pub const SUMI_K: f32 = 1773.0;
pub const GIN_K: f32 = 3300.0;

/// 号数 → (開く高さ m, 開いた直径 m)。花火の案内の 3・5・10 号の値（段階 58 と同じ）
const GOU: [(f64, f64, f64); 3] = [(3.0, 120.0, 60.0), (5.0, 190.0, 170.0), (10.0, 330.0, 320.0)];
/// 星の燃える速さ（m/s。星の線燃焼速度 3〜6 mm/s、大木ほか 2006）と密度（kg/m³。見積もり）
const BURN_RATE: f64 = 0.0045;
const STAR_RHO: f64 = 1400.0;
/// 玉の密度（kg/m³）: 三尺玉（直径 約 90 cm）の重さ 約 300 kg から
const SHELL_RHO: f64 = 786.0;
/// 空気の密度と、球の抵抗係数（玉も星も。見積もり）
const AIR_RHO: f64 = 1.2;
const CD: f64 = 0.47;
const G: f64 = 9.81;
/// 菊の尾（段階 58 の見積もり）: 色が出る前の割合、火の粉の光の星に対する割合、火の粉が光っている時間（s。その間に直線で暗くなる）
const KIKU_PRE: f64 = 0.25;
const KIKU_TAIL: f64 = 0.2;
const KIKU_LIFE: f64 = 0.4;
/// 昇り曲導: 光度（cd）と、火の粉が光っている時間（s）。見積もり
pub const KYOKUDO_CD: f64 = 300.0;
const KYOKUDO_LIFE: f64 = 0.3;
/// 通り道を追う時間の刻み（s）
const DT: f64 = 0.01;

/// 花火の玉 1 発（花火の光源の設定）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shell {
    /// 号数（2〜10）
    pub gou: f32,
    /// 菊（星が尾を引く）か、牡丹（尾なし）か
    pub kiku: bool,
    /// 親星の色の並び（2 つ以上なら、燃える時間を等分して変わる変化）と、芯の色（芯ごとに 1 つ。内側ほど小さく開く）
    pub iro: [u32; 3],
    pub n_iro: u32,
    pub shin: [u32; 3],
    pub n_shin: u32,
    /// 筒から打ち上げる時刻（s。描く時刻と同じ時計）
    pub launch: f32,
    /// 星 1 グラムが出す光の量（cd·s/g）
    pub efficacy: f32,
    /// 光る所の太さ（ガウスの標準偏差 m。燃えている星を包む炎の大きさ）
    pub flame: f32,
    pub seed: u32,
    /// 昇り曲導の色（0 = なし、それ以外は色の番号 + 1）
    pub kyokudo: u32,
    /// 露光の時間（s。カメラのシャッターが開いている時間。0 なら 1 フレームの半分、薪の火と同じ）。場面の玉はみな同じ値にする
    pub exposure: f32,
    /// 目で見た花火（段階 68）: 0 ならカメラ（露光の間の光を等しく足す）。正なら、目が光を足し合わせる時間（s）で、
    /// シーンの時刻から τ 秒前に出た光を exp(−τ / eye) / eye の重みで足す（星の頭が明るく、後ろの尾が消えていく残像）
    pub eye: f32,
}

impl Shell {
    /// ライトの設定（名前と値の並び）から作る。CLI（.blend）とアドオンで同じ読み方をする。名前は addon/blendrt/hanabi.py の hanabi_light と同じ。
    /// 色は「赤」から 0〜5、金 6、銀 7 の番号。花火でなければ None
    pub fn from_props(props: &[(String, Vec<f64>)]) -> Option<Shell> {
        let mut s = Shell::default();
        let mut on = false;
        let mut n_shin = None;
        let code = |v: f64| (v as i64).clamp(0, GIN as i64) as u32;
        for (name, vals) in props {
            if name == "hanabi_iro_list" || name == "hanabi_shin" {
                let (arr, n) = if name == "hanabi_iro_list" { (&mut s.iro, &mut s.n_iro) } else { (&mut s.shin, &mut s.n_shin) };
                *n = vals.len().min(3) as u32;
                for (a, x) in arr.iter_mut().zip(vals) {
                    *a = code(*x);
                }
                continue;
            }
            let &[v] = vals.as_slice() else { continue };
            match name.as_str() {
                "use_hanabi" => on = v != 0.0,
                "hanabi_gou" => s.gou = (v as f32).clamp(2.0, 10.0),
                "hanabi_kiku" => s.kiku = v != 0.0,
                "hanabi_launch" => s.launch = v as f32,
                "hanabi_efficacy" => s.efficacy = (v as f32).max(0.0),
                "hanabi_flame" => s.flame = (v as f32).max(1e-3),
                "hanabi_exposure" => s.exposure = (v as f32).max(0.0),
                "hanabi_eye" => s.eye = (v as f32).max(0.0),
                "hanabi_seed" => s.seed = v.max(0.0) as u32,
                "hanabi_n_shin" => n_shin = Some((v as i64).clamp(0, 3) as u32),
                "hanabi_kyokudo" => s.kyokudo = if v < 0.0 { 0 } else { code(v) + 1 },
                _ => {}
            }
        }
        s.n_iro = s.n_iro.max(1);
        if let Some(n) = n_shin {
            s.n_shin = s.n_shin.min(n);
        }
        on.then_some(s)
    }
}

impl Default for Shell {
    fn default() -> Self {
        Shell { gou: 5.0, kiku: true, iro: [0; 3], n_iro: 1, shin: [0; 3], n_shin: 0, launch: 0.0, efficacy: 1000.0, flame: 0.05, seed: 0, kyokudo: 0, exposure: 0.0, eye: 0.0 }
    }
}

/// 号数 → (開く高さ, 開いた直径)。ほかの号数は直線で補う
pub fn gou_size(gou: f64) -> (f64, f64) {
    for w in GOU.windows(2) {
        let ((g0, h0, d0), (g1, h1, d1)) = (w[0], w[1]);
        if gou <= g1 || g1 == GOU[GOU.len() - 1].0 {
            let t = (gou - g0) / (g1 - g0);
            return (h0 + t * (h1 - h0), d0 + t * (d1 - d0));
        }
    }
    (GOU[2].1, GOU[2].2)
}

/// 星の (燃える時間 s, 直径 m, 重さ kg)。燃える時間は号数から見積もる（小さな星の 0.8〜2.4 秒の測定から、段階 58 と同じ）
pub fn star(gou: f64) -> (f64, f64, f64) {
    let t = 0.8 + 0.2 * gou;
    let d = 2.0 * BURN_RATE * t;
    (t, d, STAR_RHO * PI * d * d * d / 6.0)
}

/// 玉の中の 1 層に並ぶ星の数（玉の直径は 3 cm × 号数、玉の皮と割薬で内側は 0.7 倍とする）
pub fn star_count(gou: f64) -> usize {
    let (_, d, _) = star(gou);
    let r = 0.7 * 0.5 * 0.03 * gou - 0.5 * d;
    ((4.0 * PI * r * r / (d * d)) as usize).max(12)
}

/// 星の空気の抵抗の係数 k（加速度 = −k |v| v）。燃えて直径が減る（重さは直径の 3 乗、断面は 2 乗なので k は直径に反比例）
fn star_k(t: f64, t_burn: f64, d0: f64) -> f64 {
    let d = (d0 * (1.0 - t / t_burn)).max(0.2 * d0);
    0.75 * AIR_RHO * CD / (STAR_RHO * d)
}

/// 打ち出しの速さ v0 で水平に出た星が、燃え尽きるまでに進む水平の距離
fn star_reach(v0: f64, t_burn: f64, d0: f64) -> f64 {
    let (mut x, mut vx, mut vz, mut t) = (0.0, v0, 0.0f64, 0.0);
    while t < t_burn {
        let k = star_k(t, t_burn, d0);
        let v = vx.hypot(vz);
        vx -= k * v * vx * DT;
        vz -= (k * v * vz + G) * DT;
        x += vx * DT;
        t += DT;
    }
    x
}

/// 燃え尽きるときに開いた直径の半分まで届く、星の打ち出しの速さ（m/s。段階 58 と同じ決め方）
pub fn star_speed(gou: f64) -> f64 {
    let (t, d, _) = star(gou);
    let r = 0.5 * gou_size(gou).1;
    let (mut lo, mut hi) = (1.0, 2000.0);
    for _ in 0..50 {
        let v = 0.5 * (lo + hi);
        if star_reach(v, t, d) < r { lo = v } else { hi = v }
    }
    0.5 * (lo + hi)
}

/// 玉の重さ（kg）
pub fn shell_mass(gou: f64) -> f64 {
    let d = 0.03 * gou;
    SHELL_RHO * PI * d * d * d / 6.0
}

/// 筒を出る速さ v0 で真上に打ち上げた玉の、頂点の高さと、頂点までの時間
fn shell_apex(gou: f64, v0: f64) -> (f64, f64) {
    let d = 0.03 * gou;
    let k = 0.5 * AIR_RHO * CD * PI * d * d / 4.0 / shell_mass(gou);
    let (mut z, mut v, mut t) = (0.0f64, v0, 0.0);
    let h = 0.001;
    while v > 0.0 {
        v -= (G + k * v * v) * h;
        z += v * h;
        t += h;
    }
    (z, t)
}

/// 頂点が開く高さになる、筒を出る速さ（m/s）
pub fn muzzle_speed(gou: f64) -> f64 {
    let h = gou_size(gou).0;
    let (mut lo, mut hi) = (1.0, 1000.0);
    for _ in 0..50 {
        let v = 0.5 * (lo + hi);
        if shell_apex(gou, v).0 < h { lo = v } else { hi = v }
    }
    0.5 * (lo + hi)
}

/// 通り道の線分（ワールド座標）。w0・w1 は両端の 1 m あたりの光の量（cd·s/m を露光時間で割ったもの = cd/m）
#[derive(Clone, Copy, Debug)]
pub struct Seg {
    pub p0: [f32; 3],
    pub p1: [f32; 3],
    pub w0: f32,
    pub w1: f32,
    pub code: u32,
}

/// 星 1 つ（か、昇り曲導 1 本）の線分のまとまりと、それを囲むカプセル（軸 a〜b、半径 r）
#[derive(Clone, Copy, Debug)]
pub struct Star {
    pub first: u32,
    pub count: u32,
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub r: f32,
}

/// 描く時刻の花火の光: 線分と、星ごとのまとまり、全体を囲む球、露光の間の平均の光度（cd）
#[derive(Clone, Debug, Default)]
pub struct Fire {
    pub segs: Vec<Seg>,
    pub stars: Vec<Star>,
    pub center: [f32; 3],
    pub radius: f32,
    pub candela: f64,
    /// 打ち上げてから玉が開くまでの時間（s）
    pub t_burst: f64,
}

/// 通り道の 1 点: 時刻（玉が開いてから、か打ち上げてから）・位置・速さ
#[derive(Clone, Copy)]
struct Pt {
    t: f64,
    p: [f64; 3],
    v: f64,
}

fn lerp_pt(a: &Pt, b: &Pt, t: f64) -> Pt {
    let f = if b.t > a.t { ((t - a.t) / (b.t - a.t)).clamp(0.0, 1.0) } else { 0.0 };
    Pt { t, p: std::array::from_fn(|i| a.p[i] + f * (b.p[i] - a.p[i])), v: a.v + f * (b.v - a.v) }
}

/// 光る時間が life の火の粉（τ に出て、直線で暗くなる）の光のうち、[ts, te] に入る割合
fn tail_frac(tau: f64, life: f64, ts: f64, te: f64) -> f64 {
    // 出てから a 秒後の明るさは 2(1 − a/life)/life。その原始関数 F(a) = 2a/life − a²/life²
    let f = |a: f64| {
        let a = a.clamp(0.0, life);
        2.0 * a / life - a * a / (life * life)
    };
    (f(te - tau) - f(ts - tau)).max(0.0)
}

/// 通り道 path（時刻順）に沿って、時刻 τ に出した光の量の密度 rate(τ)（cd·s/s。0 なら出さない）と色 code(τ) から線分を作る。
/// knots は通り道の点のほかに線分を切る時刻（露光の始まりと終わり、色の変わり目）。光の量は露光時間 exp で割る
fn build_segs(path: &[Pt], knots: &[f64], rate: &dyn Fn(f64) -> f64, code: &dyn Fn(f64) -> u32, exp: f64, out: &mut Vec<Seg>) {
    if path.len() < 2 {
        return;
    }
    let (t_lo, t_hi) = (path[0].t, path[path.len() - 1].t);
    let mut ts: Vec<f64> = path.iter().map(|q| q.t).chain(knots.iter().copied().filter(|&t| t > t_lo && t < t_hi)).collect();
    ts.sort_by(|a, b| a.partial_cmp(b).unwrap());
    ts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let at = |t: f64| -> Pt {
        let mut i = ((t - t_lo) / DT).floor().clamp(0.0, (path.len() - 2) as f64) as usize;
        while i + 1 < path.len() - 1 && path[i + 1].t < t {
            i += 1;
        }
        while i > 0 && path[i].t > t {
            i -= 1;
        }
        lerp_pt(&path[i], &path[i + 1], t)
    };
    // 1 つの線分にまとめる上限: 長さ 20 m、向きの変わり 2°、光の密度の比 1.5
    const MAX_LEN: f64 = 20.0;
    let cos_max = 2.0f64.to_radians().cos();
    struct Run {
        a: Pt,
        b: Pt,
        dir: [f64; 3],
        e: f64,
        la: f64,
        lb: f64,
        code: u32,
    }
    let flush = |r: &Run, out: &mut Vec<Seg>| {
        let d: [f64; 3] = std::array::from_fn(|i| r.b.p[i] - r.a.p[i]);
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if r.e <= 0.0 {
            return;
        }
        let e = r.e / exp;
        if len < 1e-4 {
            // ほとんど動かない（光の量は点の近くに置く）: 1 mm の線分にする
            let p1 = [r.a.p[0], r.a.p[1], r.a.p[2] + 1e-3];
            out.push(Seg { p0: r.a.p.map(|x| x as f32), p1: p1.map(|x| x as f32), w0: (e / 1e-3) as f32, w1: (e / 1e-3) as f32, code: r.code });
            return;
        }
        // 両端の密度は rate / 速さ に比例させ、線分の光の量が e になるように合わせる
        let (la, lb) = (r.la.max(0.0), r.lb.max(0.0));
        let (la, lb) = if la + lb > 0.0 { (la, lb) } else { (1.0, 1.0) };
        let k = e / (0.5 * (la + lb) * len);
        out.push(Seg { p0: r.a.p.map(|x| x as f32), p1: r.b.p.map(|x| x as f32), w0: (la * k) as f32, w1: (lb * k) as f32, code: r.code });
    };
    let mut run: Option<Run> = None;
    for w in ts.windows(2) {
        let (t0, t1) = (w[0], w[1]);
        if t1 - t0 < 1e-12 {
            continue;
        }
        let tm = 0.5 * (t0 + t1);
        let rm = rate(tm);
        let (a, b) = (at(t0), at(t1));
        if rm <= 0.0 {
            if let Some(r) = run.take() {
                flush(&r, out);
            }
            continue;
        }
        // 区間の光の量（台形）。端の密度は区間の中で測る（色の変わり目や露光の端の外の値を使わない）
        let (r0, r1) = (rate(t0 + 1e-9 * (t1 - t0).max(1e-9)), rate(t1 - 1e-9 * (t1 - t0).max(1e-9)));
        let (r0, r1) = (if r0 > 0.0 { r0 } else { rm }, if r1 > 0.0 { r1 } else { rm });
        let e = 0.5 * (r0 + r1) * (t1 - t0);
        let c = code(tm);
        let d: [f64; 3] = std::array::from_fn(|i| b.p[i] - a.p[i]);
        let dl = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-12);
        let dir = d.map(|x| x / dl);
        let (la, lb) = (r0 / a.v.max(0.5), r1 / b.v.max(0.5));
        let join = match &run {
            Some(r) => {
                let len: f64 = (0..3).map(|i| (b.p[i] - r.a.p[i]).powi(2)).sum::<f64>().sqrt();
                let cs = r.dir[0] * dir[0] + r.dir[1] * dir[1] + r.dir[2] * dir[2];
                let ratio = if r.la > 0.0 && lb > 0.0 { (lb / r.la).max(r.la / lb) } else { f64::MAX };
                r.code == c && len <= MAX_LEN && cs >= cos_max && ratio <= 1.5
            }
            None => false,
        };
        if join {
            let r = run.as_mut().unwrap();
            r.b = b;
            r.e += e;
            r.lb = lb;
        } else {
            if let Some(r) = run.take() {
                flush(&r, out);
            }
            run = Some(Run { a, b, dir, e, la, lb, code: c });
        }
    }
    if let Some(r) = run.take() {
        flush(&r, out);
    }
}

/// 小さな乱数（xorshift）
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0xd1b5_4a32_d192_ed03;
        x ^= x >> 31;
        Rng(x | 1)
    }
    fn u(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn gauss(&mut self) -> f64 {
        let (a, b) = (self.u().max(1e-12), self.u());
        (-2.0 * a.ln()).sqrt() * (2.0 * PI * b).cos()
    }
}

/// 時刻 time の、シャッターが開いている shutter 秒の間の花火の光。base は筒の口（ワールド）、up は打ち上げる向き
pub fn fire(s: &Shell, time: f64, shutter: f64, base: [f32; 3], up: [f32; 3]) -> Fire {
    let gou = (s.gou as f64).clamp(2.0, 10.0);
    let exp = shutter.max(1e-4);
    let eye = s.eye as f64;
    // 光を足す窓: カメラは露光の間を等しく（1 / 露光時間）、目は今（シーンの時刻）から過去へ指数で減る重み（8 倍の時間で打ち切る）
    let (ts, te) = if eye > 0.0 { (time - 8.0 * eye, time) } else { (time - 0.5 * exp, time + 0.5 * exp) };
    let win = |t: f64| -> f64 {
        if t < ts || t > te {
            0.0
        } else if eye > 0.0 {
            (-(te - t) / eye).exp() / eye
        } else {
            1.0 / exp
        }
    };
    // 時刻 t に出て life 秒かけて直線で暗くなる火の粉の光を、窓の重みで足したもの（光の量 1 あたり）
    let glow = |t: f64, life: f64| -> f64 {
        if eye <= 0.0 {
            return tail_frac(t, life, ts, te) / exp;
        }
        let (a0, a1) = ((ts - t).max(0.0), (te - t).min(life));
        if a1 <= a0 {
            return 0.0;
        }
        // シンプソン則（32 区間）
        let n = 32;
        let h = (a1 - a0) / n as f64;
        (0..=n)
            .map(|i| {
                let a = a0 + i as f64 * h;
                let c = if i == 0 || i == n { 1.0 } else if i % 2 == 1 { 4.0 } else { 2.0 };
                c * 2.0 * (1.0 - a / life) / life * win(t + a)
            })
            .sum::<f64>()
            * h
            / 3.0
    };
    let mut rng = Rng::new(s.seed as u64);
    let base = base.map(|x| x as f64);
    let ul = (up[0] * up[0] + up[1] * up[1] + up[2] * up[2]).sqrt().max(1e-9) as f64;
    let up = up.map(|x| x as f64 / ul);
    let mut fire = Fire::default();

    // 玉の打ち上げ: 筒の口から、空気の抵抗と重力で昇り、上へ向かう速さが 0 になる頂点で開く
    let v0 = muzzle_speed(gou);
    let d = 0.03 * gou;
    let ks = 0.5 * AIR_RHO * CD * PI * d * d / 4.0 / shell_mass(gou);
    let mut rise = vec![Pt { t: 0.0, p: base, v: v0 }];
    let (mut p, mut v) = (base, up.map(|x| x * v0));
    let mut t = 0.0;
    loop {
        let sp = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let vz_old = v[2];
        for i in 0..3 {
            v[i] -= ks * sp * v[i] * DT;
        }
        v[2] -= G * DT;
        for i in 0..3 {
            p[i] += v[i] * DT;
        }
        t += DT;
        let sp = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        rise.push(Pt { t, p, v: sp });
        if v[2] <= 0.0 && vz_old > 0.0 || t > 60.0 {
            break;
        }
    }
    let t_burst = t;
    fire.t_burst = t_burst;
    let burst = p;
    let v_burst = v;
    let launch = s.launch as f64;

    let add_star = |fire: &mut Fire, first: usize| {
        let n = fire.segs.len() - first;
        if n == 0 {
            return;
        }
        let segs = &fire.segs[first..];
        let a = segs[0].p0;
        let b = segs[n - 1].p1;
        // カプセルの半径: 線分の端の、軸からの一番遠い距離
        let ab: [f32; 3] = std::array::from_fn(|i| b[i] - a[i]);
        let l2 = (ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2]).max(1e-12);
        let dist = |q: [f32; 3]| {
            let aq: [f32; 3] = std::array::from_fn(|i| q[i] - a[i]);
            let u = ((aq[0] * ab[0] + aq[1] * ab[1] + aq[2] * ab[2]) / l2).clamp(0.0, 1.0);
            (0..3).map(|i| (aq[i] - u * ab[i]).powi(2)).sum::<f32>().sqrt()
        };
        let r = segs.iter().map(|q| dist(q.p0).max(dist(q.p1))).fold(0.0f32, f32::max);
        fire.stars.push(Star { first: first as u32, count: n as u32, a, b, r });
    };

    // 昇り曲導: 玉が昇る間、光る火の粉を残す（火の粉は KYOKUDO_LIFE 秒かけて直線で暗くなる）
    if s.kyokudo > 0 {
        let code = (s.kyokudo - 1).min(GIN);
        let (a0, a1) = (ts - launch, te - launch);
        if a1 > 0.0 && a0 < t_burst + KYOKUDO_LIFE {
            let first = fire.segs.len();
            let rate = |tau: f64| if tau <= t_burst { KYOKUDO_CD * glow(launch + tau, KYOKUDO_LIFE) } else { 0.0 };
            build_segs(&rise, &[a0 - KYOKUDO_LIFE, a0, a1 - KYOKUDO_LIFE, a1], &rate, &|_| code, 1.0, &mut fire.segs);
            add_star(&mut fire, first);
        }
    }

    // 星: 玉が開いた時刻からの時間で追う
    let (t_burn, d0, m0) = star(gou);
    let i0 = 3.0 * s.efficacy as f64 * m0 * 1000.0 / t_burn; // (1 − t/T)² の平均は 1/3
    let (b0, b1) = (ts - launch - t_burst, te - launch - t_burst);
    let tail_end = if s.kiku { KIKU_LIFE } else { 0.0 };
    let n_iro = s.n_iro.clamp(1, 3) as usize;
    let vs = star_speed(gou);
    let n0 = star_count(gou);
    let layers: Vec<(Vec<u32>, f64, usize, bool)> = std::iter::once((s.iro[..n_iro].to_vec(), 1.0, n0, s.kiku))
        .chain(s.shin[..s.n_shin.min(3) as usize].iter().zip([0.55, 0.35, 0.22]).map(|(&c, k)| (vec![c], k, ((n0 as f64 * k * k) as usize).max(12), false)))
        .collect();
    let ga = PI * (3.0 - 5.0f64.sqrt());
    // 星の向きと速さのむらは、露光と関係なく同じにする（乱数は先に引く）
    for (iros, kv, n, kiku) in layers {
        for i in 0..n {
            let z = 1.0 - 2.0 * (i as f64 + 0.5) / n as f64;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let a = ga * i as f64;
            let mut dir = [r * a.cos() + 0.04 * rng.gauss(), r * a.sin() + 0.04 * rng.gauss(), z + 0.04 * rng.gauss()];
            let dl = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(1e-9);
            dir = dir.map(|x| x / dl);
            let kk = 0.97 + 0.06 * rng.u();
            if b1 <= 0.0 || b0 >= t_burn + tail_end {
                continue;
            }
            // 通り道（玉が開いたときの玉の速さに、外向きの打ち出しの速さを足す）
            let mut v: [f64; 3] = std::array::from_fn(|i| v_burst[i] + dir[i] * vs * kv * kk);
            let mut p = burst;
            let mut path = Vec::with_capacity((t_burn / DT) as usize + 2);
            let mut t = 0.0;
            path.push(Pt { t, p, v: (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() });
            let t_end = t_burn.min(b1 + 1e-9);
            while t < t_end - 1e-12 {
                let h = DT.min(t_end - t);
                let k = star_k(t, t_burn, d0);
                let sp = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                for j in 0..3 {
                    v[j] -= k * sp * v[j] * h;
                }
                v[2] -= G * h;
                for j in 0..3 {
                    p[j] += v[j] * h;
                }
                t += h;
                path.push(Pt { t, p, v: (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() });
            }
            let pre = if kiku { KIKU_PRE * t_burn } else { 0.0 };
            let inten = |tau: f64| if tau < t_burn { i0 * (1.0 - tau / t_burn).powi(2) } else { 0.0 };
            let ni = iros.len();
            let iro_at = |tau: f64| iros[((ni as f64 * tau / t_burn) as usize).min(ni - 1)];
            let mut knots: Vec<f64> = vec![b0, b1, pre];
            knots.extend((1..ni).map(|j| j as f64 * t_burn / ni as f64));
            let first = fire.segs.len();
            // 菊の尾（色が出る前）: 炭の火の粉
            if kiku {
                let rate = |tau: f64| if tau < pre { KIKU_TAIL * inten(tau) * glow(launch + t_burst + tau, KIKU_LIFE) } else { 0.0 };
                let mut k2 = knots.clone();
                k2.extend([b0 - KIKU_LIFE, b1 - KIKU_LIFE]);
                build_segs(&path, &k2, &rate, &|_| SUMI, 1.0, &mut fire.segs);
            }
            // 星の色の光（窓の重みを掛ける）
            let rate = |tau: f64| if tau >= pre { inten(tau) * win(launch + t_burst + tau) } else { 0.0 };
            build_segs(&path, &knots, &rate, &iro_at, 1.0, &mut fire.segs);
            add_star(&mut fire, first);
        }
    }

    // 全体を囲む球と、平均の光度
    let pts: Vec<[f32; 3]> = fire.stars.iter().flat_map(|q| [q.a, q.b]).collect();
    if !pts.is_empty() {
        let n = pts.len() as f32;
        let c: [f32; 3] = std::array::from_fn(|i| pts.iter().map(|q| q[i]).sum::<f32>() / n);
        let r = fire
            .stars
            .iter()
            .map(|q| {
                let d = |x: [f32; 3]| (0..3).map(|i| (x[i] - c[i]).powi(2)).sum::<f32>().sqrt();
                d(q.a).max(d(q.b)) + q.r
            })
            .fold(0.0f32, f32::max);
        fire.center = c;
        fire.radius = r;
    }
    fire.candela = fire.segs.iter().map(|q| 0.5 * (q.w0 + q.w1) as f64 * seg_len(q)).sum();
    fire
}

/// 線分の長さ
pub fn seg_len(q: &Seg) -> f64 {
    (0..3).map(|i| (q.p1[i] - q.p0[i]) as f64).map(|x| x * x).sum::<f64>().sqrt()
}

/// 色の番号の、明るさ 1 の色（RGB で描くとき。負の成分を 0 にし、明るさを 1 に戻す）と、スペクトルで描くときの (温度, 倍率)。
/// 温度が −2 以下なら炎色反応の色（−2 − 色の番号）、正なら黒体
pub fn code_color(code: u32) -> ([f32; 3], f32, f32) {
    if code >= SUMI {
        let t = if code == SUMI { SUMI_K } else { GIN_K };
        return (crate::maki::gray_rgb(t), t, crate::scene::planck_scale(t));
    }
    let c = rgb(code as usize).map(|x| x.max(0.0));
    let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    (c.map(|x| x / y.max(1e-6)), -2.0 - code as f32, scale(code as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 色ごとの色度と RGB を出し、明るさが 1 になっているか、主な波長の向きが合っているかを見る
    #[test]
    fn hanabi_iro() {
        for i in 0..6 {
            let c = rgb(i);
            let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let (x, yy) = chromaticity(i);
            eprintln!("{} xy ({x:.3}, {yy:.3}) rgb {c:?}", IRO[i]);
            assert!((y - 1.0).abs() < 2e-3, "{} の明るさ {y}", IRO[i]);
        }
        // 赤は赤が、緑は緑が、青は青がいちばん大きい
        assert!(rgb(0)[0] > rgb(0)[1] && rgb(0)[0] > rgb(0)[2]);
        assert!(rgb(1)[1] > rgb(1)[0] && rgb(1)[1] > rgb(1)[2]);
        assert!(rgb(2)[2] > rgb(2)[0] && rgb(2)[2] > rgb(2)[1]);
        // 紫は、赤と青が緑より大きい
        assert!(rgb(5)[0] > rgb(5)[1] && rgb(5)[2] > rgb(5)[1]);
    }

    fn shell(gou: f32, kiku: bool) -> Shell {
        Shell { gou, kiku, iro: [0, 1, 2], n_iro: 1, launch: 1.0, seed: 3, ..Default::default() }
    }

    /// 玉の打ち上げ: 頂点が開く高さになり、その時刻に開く
    #[test]
    fn hanabi_rise() {
        for gou in [3.0, 5.0, 10.0] {
            let v = muzzle_speed(gou);
            let (h, t) = shell_apex(gou, v);
            eprintln!("{gou} 号: 玉 {:.1} kg、筒を出る速さ {v:.1} m/s、頂点 {h:.1} m まで {t:.2} 秒、星の打ち出し {:.0} m/s", shell_mass(gou), star_speed(gou));
            assert!((h - gou_size(gou).0).abs() < 0.5);
            assert!(v > (2.0 * G * h).sqrt() && v < 2.0 * (2.0 * G * h).sqrt());
        }
    }

    /// 光の量: 露光が玉全体を含むと、線分の光の量の和 × 露光時間が、星の重さ × 光の量の割合 の和になる
    #[test]
    fn hanabi_energy() {
        for kiku in [false, true] {
            let s = shell(5.0, kiku);
            let (t_burn, _, m0) = star(5.0);
            let (_, t_b) = shell_apex(5.0, muzzle_speed(5.0));
            let exp = 20.0;
            let f = fire(&s, 1.0 + t_b + 0.5 * exp - 1.0, exp, [0.0; 3], [0.0, 0.0, 1.0]);
            let n = star_count(5.0) as f64;
            let want = n * s.efficacy as f64 * m0 * 1000.0;
            // 菊は、はじめの 1/4 の色の光の代わりに、その 0.2 倍の尾
            let want = if kiku {
                let pre = 1.0 - (1.0 - KIKU_PRE).powi(3);
                want * (1.0 - pre + KIKU_TAIL * pre)
            } else {
                want
            };
            let got = f.candela * exp;
            eprintln!("菊 {kiku}: 線分 {}、星 {}、光の量 {got:.0} / {want:.0} cd·s（燃える時間 {t_burn:.1} 秒）", f.segs.len(), f.stars.len());
            assert!((got / want - 1.0).abs() < 0.01, "{got} / {want}");
            assert_eq!(f.stars.len(), star_count(5.0));
        }
    }

    /// 開いた大きさ: 燃え尽きるときの星の、玉が開いた所からの水平の距離の一番大きなものが、開いた直径の半分くらい
    #[test]
    fn hanabi_size() {
        let s = shell(10.0, false);
        let (t_burn, _, _) = star(10.0);
        let (_, t_b) = shell_apex(10.0, muzzle_speed(10.0));
        let f = fire(&s, 1.0 + t_b + 0.5 * (t_burn + 0.5), t_burn + 0.5, [0.0; 3], [0.0, 0.0, 1.0]);
        let rmax = f.segs.iter().map(|q| (q.p1[0] * q.p1[0] + q.p1[1] * q.p1[1]).sqrt()).fold(0.0f32, f32::max);
        eprintln!("10 号: 一番遠い星 {rmax:.0} m（開いた直径の半分 {:.0} m）、線分 {}", 0.5 * gou_size(10.0).1, f.segs.len());
        assert!((rmax as f64 / (0.5 * gou_size(10.0).1) - 1.0).abs() < 0.08);
    }

    /// 目で見た花火: 牡丹（尾なし）の光の量の和が、星の数 × ∫ 光度 × exp(−τ/eye)/eye dτ と合う
    #[test]
    fn hanabi_eye() {
        let (t_burn, _, m0) = star(5.0);
        let s = Shell { gou: 5.0, kiku: false, eye: 0.1, ..Default::default() };
        let t_b = fire(&s, 0.0, 0.0, [0.0; 3], [0.0, 0.0, 1.0]).t_burst;
        let i0 = 3.0 * s.efficacy as f64 * m0 * 1000.0 / t_burn;
        for after in [0.01, 0.03, 0.05, 0.1, 0.2, 0.5, 1.2] {
            let f = fire(&s, t_b + after, 0.0, [0.0; 3], [0.0, 0.0, 1.0]);
            let n = 100000;
            let want: f64 = (0..n)
                .map(|i| {
                    let tau = 0.8 * (i as f64 + 0.5) / n as f64;
                    let t = after - tau;
                    if t < 0.0 || t > t_burn { 0.0 } else { i0 * (1.0 - t / t_burn).powi(2) * (-tau / 0.1f64).exp() / 0.1 * 0.8 / n as f64 }
                })
                .sum::<f64>()
                * star_count(5.0) as f64;
            eprintln!("開いて {after} 秒: {:.1} / {want:.1} cd", f.candela);
            assert!((f.candela / want - 1.0).abs() < 2e-3);
        }
    }

    /// 見本の場面（scenes/make_hanabi_scene.py）の 4 発の、開いてから 0〜2 秒の平均の光度と、1.2 km 先のカメラでの照度
    #[test]
    #[ignore]
    fn hanabi_mihon() {
        let (_, t_b) = shell_apex(5.0, muzzle_speed(5.0));
        let kata = [(true, vec![0], vec![]), (false, vec![1], vec![]), (true, vec![2, 5], vec![]), (false, vec![5], vec![3, 1])];
        for (k, (kiku, iro, shin)) in kata.iter().enumerate() {
            let mut s = Shell { gou: 5.0, kiku: *kiku, n_iro: iro.len() as u32, n_shin: shin.len() as u32, launch: 0.0, ..Default::default() };
            s.iro[..iro.len()].copy_from_slice(iro);
            s.shin[..shin.len()].copy_from_slice(shin);
            let x = (k as f32 - 1.5) * 230.0;
            let f = fire(&s, t_b + 1.0, 2.0, [x, 0.0, 0.0], [0.0, 0.0, 1.0]);
            // カメラ (0, −1200, 170) での照度（lx）
            let e: f64 = f
                .segs
                .iter()
                .map(|q| {
                    let m: [f64; 3] = std::array::from_fn(|i| 0.5 * (q.p0[i] + q.p1[i]) as f64);
                    let d2 = m[0] * m[0] + (m[1] + 1200.0).powi(2) + (m[2] - 170.0).powi(2);
                    0.5 * (q.w0 + q.w1) as f64 * seg_len(q) / d2
                })
                .sum();
            eprintln!("{k}: 平均の光度 {:.0} cd、カメラの照度 {e:.3e} lx", f.candela);
        }
    }

    /// 一瞬の露光: 星の線分は、露光の間に動いた長さ
    #[test]
    fn hanabi_instant() {
        let s = shell(5.0, false);
        let (_, t_b) = shell_apex(5.0, muzzle_speed(5.0));
        let exp = 1.0 / 250.0;
        let f = fire(&s, 1.0 + t_b + 0.3, exp, [0.0; 3], [0.0, 0.0, 1.0]);
        let l: f64 = f.segs.iter().map(seg_len).sum::<f64>() / f.segs.len() as f64;
        eprintln!("開いて 0.3 秒、1/250 秒の露光: 線分 {}、平均の長さ {l:.3} m", f.segs.len());
        assert_eq!(f.segs.len(), star_count(5.0));
        assert!(l > 0.05 && l < 1.0);
    }
}
