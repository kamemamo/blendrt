//! 窯の焼き方（段階 50）: 釉の成分と焼き方から、釉薬（段階 47）の色・濁り・貫入を求め、溶けた釉を器の形の上で流す。
//!
//! 化学:
//! - 炎 → 酸素の量: CO + ½O₂ = CO₂ の平衡（NIST-JANAF の生成ギブズエネルギー）
//! - 鉄の二価と三価: Kress & Carmichael 1991 の式（酸素の量・温度・成分）
//! - 粘り: Giordano, Russell & Dingwell 2008 の式（成分・温度）
//! - 液滴・溶け残り: 粘りから出した拡散（ストークス・アインシュタイン）で育つ・溶ける
//! - 貫入: 酸化物ごとの縮み方の和と素地の差から出る引っぱりの力と、薄い膜の割れの間隔の式
//!
//! 流れ: 薄い膜の式 ∂h/∂t = ∇·(ρg h³/3η ∇Φ)、Φ = z + h n_z + (σ/ρg)(κ − ∇²h)。Φ は重さと表面張力の圧力（水の高さの単位）で、
//! κ は素地の面の曲がり。粘りは時間で変わるが、時間の代わりに Λ = ∫ρg/(3η)dt を使うと、形だけの式になる。

use crate::math::*;
use rayon::prelude::*;

/// 溶けた釉の密度（kg/m³）、表面張力（N/m）、重力
const RHO: f64 = 2400.0;
const SIGMA: f64 = 0.35;
const G: f64 = 9.81;
/// 燃えたガスの中の二酸化炭素の割合
const CO2: f64 = 0.12;

/// 窯の設定（アドオンの設定のまま）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kama {
    /// 下地の釉（BASES の番号）と、加える鉄（Fe₂O₃）・銅（CuO）・コバルト（CoO）の重さの割合（%）
    pub base: u32,
    pub fe: f32,
    pub cu: f32,
    pub co: f32,
    /// 最高の温度（℃）、保つ時間（時間）、冷ます速さ（℃/時間）
    pub temp: f32,
    pub hold: f32,
    pub cool: f32,
    /// 炎: 正は一酸化炭素の割合（%。還元）、負は余った酸素の割合（%。酸化）
    pub flame: f32,
    /// 炎の来る向き（オブジェクトの Z まわりの角度。0 は +X）、器の中での炎のちがい（% の幅）
    pub dir: f32,
    pub uneven: f32,
    /// 降る灰が溶けてできる釉の厚さ（mm）
    pub ash: f32,
    /// 素地の縮み方（10⁻⁶/℃）
    pub body: f32,
    /// 油滴（段階 51）: 斑点の量（0 = 出さない）、一番大きい径（mm）、酸化鉄の膜の厚さ（nm）、まわりへ広がる幅（mm）、中心の抜け（0〜1）、
    /// シワの間隔と深さ（nm）
    pub spot: f32,
    pub spot_size: f32,
    pub film: f32,
    pub halo: f32,
    pub core: f32,
    pub wrinkle: f32,
    pub depth: f32,
}

impl Default for Kama {
    fn default() -> Self {
        Kama {
            base: 0,
            fe: 1.5,
            cu: 0.0,
            co: 0.0,
            temp: 1250.0,
            hold: 1.0,
            cool: 100.0,
            flame: 3.0,
            dir: 0.0,
            uneven: 0.0,
            ash: 0.0,
            body: 6.0,
            spot: 0.0,
            spot_size: 2.5,
            film: 40.0,
            halo: 0.1,
            core: 0.0,
            wrinkle: 900.0,
            depth: 70.0,
        }
    }
}

/// 下地の釉の成分（重さの %。鉄・銅・コバルトを除く）: SiO₂ TiO₂ Al₂O₃ CaO MgO K₂O Na₂O P₂O₅ と、溶ける前の石英の粒・泡の量（体積の割合）
/// 石灰釉・灰釉は河南の青磁の窯（列山窯）の測定値から。天目・鈞窯・長石釉は文献の範囲から決めた値
pub const BASES: [([f64; 8], f64, f64); 5] = [
    ([68.3, 0.3, 12.1, 12.2, 2.1, 3.4, 0.6, 0.2], 0.10, 0.010), // 石灰釉
    ([68.5, 0.1, 19.5, 0.8, 0.2, 7.6, 3.0, 0.1], 0.25, 0.100),  // 長石釉
    ([71.0, 0.3, 9.5, 11.0, 1.0, 4.2, 0.6, 0.6], 0.10, 0.010),  // 鈞窯の釉
    ([65.5, 0.6, 17.3, 8.8, 2.0, 3.2, 0.4, 1.2], 0.08, 0.010),  // 天目の釉
    ([60.0, 0.4, 14.0, 17.0, 3.2, 4.3, 0.5, 0.6], 0.05, 0.005), // 灰釉（降る灰が土と溶けたもの）
];
const MOLAR: [f64; 8] = [60.084, 79.866, 101.961, 56.077, 40.304, 94.196, 61.979, 141.945];
/// 酸化物 1 % あたりの縮み方（10⁻⁶/℃。Digitalfire の表。五酸化リンは載っていないので 0）と、鉄・銅・コバルト
const CTE: [f64; 8] = [0.035, 0.144, 0.063, 0.148, 0.026, 0.331, 0.387, 0.0];
const CTE_FE: f64 = 0.125;

/// 釉の成分（モルの割合。和が 1）。SiO₂ TiO₂ Al₂O₃ CaO MgO K₂O Na₂O P₂O₅ FeO
#[derive(Clone, Copy, Debug)]
pub struct Melt {
    pub x: [f64; 9],
}

impl Melt {
    pub fn new(wt: &[f64; 8], fe2o3: f64) -> Melt {
        let mut x = [0.0; 9];
        for i in 0..8 {
            x[i] = wt[i] / MOLAR[i];
        }
        x[8] = 2.0 * fe2o3 / 159.688;
        let s: f64 = x.iter().sum();
        Melt { x: x.map(|v| v / s) }
    }

    /// 粘り log10 η（Pa·s）。Giordano, Russell & Dingwell 2008
    pub fn visc(&self, t: f64) -> f64 {
        let [si, ti, al, ca, mg, k, na, p, fe] = self.x.map(|v| 100.0 * v);
        let (ta, fm, nk) = (ti + al, fe + mg, na + k);
        let b = 159.56 * (si + ti) - 173.34 * al + 72.13 * (fe + p) + 75.69 * mg
            - 38.98 * ca
            - 84.08 * na
            - 2.43 * (si + ti) * fm
            - 0.91 * (si + ta + p) * nk
            + 17.62 * al * nk;
        let c = 2.75 * si + 15.72 * ta + 8.32 * fm + 10.20 * ca - 12.29 * nk + 0.30 * (al + fm + ca - p) * nk;
        (-4.55 + b / (t - c).max(1.0)).min(16.0)
    }

    /// 三価の鉄の割合（全部の鉄のうち）。Kress & Carmichael 1991（1 気圧）。lf は酸素の分圧（bar）の自然対数
    pub fn ferric(&self, t: f64, lf: f64) -> f64 {
        let [_, _, al, ca, _, k, na, _, fe] = self.x;
        let t0 = 1673.15;
        let r =
            0.196 * lf + 11492.0 / t - 6.675 - 2.243 * al - 1.828 * fe + 3.201 * ca + 5.854 * na + 6.215 * k - 3.36 * (1.0 - t0 / t - (t / t0).ln());
        let r = 2.0 * r.exp();
        r / (1.0 + r)
    }
}

/// 酸素の分圧（bar）の自然対数。flame は正で一酸化炭素の %、負で余った酸素の %
/// CO + ½O₂ = CO₂ の ΔG° は NIST-JANAF の表（1300〜1600 K）の直線での近似。燃え残りの差 CO − 2 O₂ = flame を満たす酸素の量を求める
pub fn ln_fo2(flame: f64, t: f64) -> f64 {
    let dg = -152.548 + 0.08543 * (t - 1500.0);
    let k = (-dg * 1000.0 / (8.31446 * t)).exp();
    let u = if flame < 0.0 { 0.02 * flame } else { 0.01 * flame };
    let (mut a, mut b) = (-60.0f64, 0.0f64);
    for _ in 0..60 {
        let m = 0.5 * (a + b);
        let o = m.exp();
        if CO2 / (k * o.sqrt()) - 2.0 * o > u { a = m } else { b = m }
    }
    0.5 * (a + b)
}

/// 焼いた釉の状態
#[derive(Clone, Copy, Debug, Default)]
pub struct Fired {
    /// 最高の温度での粘り log10 η と、流れの量 Λ = ∫ρg/(3η)dt（1/m）
    pub visc: f64,
    pub flow: f64,
    /// 鉄が全部二価のときの 700 nm の吸収、全部三価のときの 450 nm の吸収（1/mm）
    pub fe2: f64,
    pub fe3: f64,
    /// 二価の鉄とチタンの組の黄み（鉄が全部二価のとき。450 nm。1/mm）
    pub ti: f64,
    /// 二価の銅（700 nm）、金属の銅の粒（550 nm）、コバルト（590 nm）の、全部がその形のときの吸収（1/mm）
    pub cu2: f64,
    pub cu0: f64,
    pub co: f64,
    /// 濁り（550 nm。1/mm）と、波長のべき（0〜4）、液滴の径（nm。0 = なし）
    pub scatter: f64,
    pub power: f64,
    pub drop: f64,
    /// 釉の縮み方（10⁻⁶/℃）、固まる温度（℃）、1 mm の厚さでの貫入の間隔（m。0 = 入らない）
    pub cte: f64,
    pub tg: f64,
    pub crack: f64,
    /// 溶けきらない面の粗さ（0 なめらか〜1）
    pub matte: f64,
    /// 油滴（段階 51）: 鉄が放した酸素の体積（釉の体積の何倍か）、斑点の数（升あたり）、泡がはじけたあとに流れる量（1/m）
    pub gas: f64,
    pub spots: f64,
    pub late: f64,
}

/// ストークス・アインシュタイン（アイリング）の拡散係数（m²/s）。λ は網目の大きさ 0.28 nm
fn diffusion(log_eta: f64, t: f64) -> f64 {
    1.380649e-23 * t / (10f64.powf(log_eta) * 2.8e-10)
}

impl Kama {
    fn melt(&self) -> Melt {
        Melt::new(&BASES[(self.base as usize).min(BASES.len() - 1)].0, self.fe as f64)
    }

    /// 酸素の分圧から決まる、（三価の鉄の割合、二価の銅の割合、金属の銅の割合）。最高の温度での平衡
    pub fn redox(&self, flame: f64) -> (f64, f64, f64) {
        let t = self.temp as f64 + 273.15;
        let lf = ln_fo2(flame, t);
        // 銅は文献の式を持たないので、空気の中で 2/3 が二価、分圧の 1/4 乗で変わるとみなす。金属の粒は、一酸化炭素が 0.7% を超えるあたりから
        let cu = 2.0 * (0.25 * (lf - 0.21f64.ln())).exp();
        let m = (-(lf - ln_fo2(0.7, t))).exp();
        let m = m / (1.0 + m);
        (self.melt().ferric(t, lf), cu / (1.0 + cu) * (1.0 - m), m)
    }

    /// 焼く過程（1 時間に 150℃ で上げ、保ち、冷ます）に沿って、流れ・溶け残り・液滴を積み上げる
    pub fn fire(&self) -> Fired {
        let (wt, quartz, bubble) = BASES[(self.base as usize).min(BASES.len() - 1)];
        let melt = self.melt();
        let tp = self.temp as f64 + 273.15;
        let (up, hold, down) = (150.0 / 3600.0, self.hold.max(0.0) as f64 * 3600.0, self.cool.max(1.0) as f64 / 3600.0);
        // 二つの液に分かれる: SiO₂/Al₂O₃（モル比）が 10 を超えると始まり、13 で乳濁する（長沙窯の測定の境目）。1200℃ より下で起きるとみなす
        let ratio = melt.x[0] / melt.x[2].max(1e-6);
        let sep = ((ratio - 10.0) / 3.0).clamp(0.0, 1.0);
        let sep = 0.2 * sep * sep * (3.0 - 2.0 * sep);
        let (mut flow, mut melted, mut r3) = (0.0, 0.0, 0.0);
        let mut late = 0.0;
        let mut step = |t: f64, dt: f64, cooling: bool| {
            let e = melt.visc(t);
            let df = RHO * G / (3.0 * 10f64.powf(e)) * dt;
            flow += df;
            if cooling {
                late += df;
            }
            let d = diffusion(e, t);
            melted += 2.0 * d * dt;
            // オストワルド成長: r³ の増え方 = (4/9) D c ℓ。c ℓ（溶ける量 × 毛管の長さ）は、1 時間に 100℃ で冷ました鈞窯の釉で径 90 nm になる値
            if cooling && t < 1473.15 {
                r3 += GROW * d * dt;
            }
        };
        const D: f64 = 2.0;
        let mut t = 1073.15;
        while t < tp {
            step(t, D / up, false);
            t += D;
        }
        step(tp, hold, false);
        let mut t = tp;
        while t > 873.15 {
            step(t, D / down, true);
            t -= D;
        }
        // 溶け残った石英（半径 20 µm）。散乱は屈折率の差 0.05 の大きな粒で、減らした散乱の効率 0.06
        let left = (1.0 - melted.sqrt() / 20e-6).max(0.0).powi(3) * quartz;
        // 泡: 浮いて抜ける速さ ρg r²/(3η) から、残る一番大きい半径を出す。それより小さい泡の分だけ残る（半径 10〜300 µm に体積が対数で一様）
        let rc = (1e-3 / flow.max(1e-12)).sqrt();
        let stay = ((rc / 10e-6).ln() / 30f64.ln()).clamp(0.0, 1.0) * bubble;
        let coarse = 1e-3 * (0.75 * left / 20e-6 * 0.06 + 0.75 * stay / 30e-6 * 0.3);
        // 液滴
        let (mut scatter, mut power, mut drop) = (coarse, 0.0, 0.0);
        if sep > 0.0 {
            let r = r3.cbrt().max(1e-9);
            drop = 2e9 * r;
            let s = |l: f64| 1e-3 * 0.75 * sep / r * mie_reduced(2.0 * std::f64::consts::PI * 1.5 * r / l, 1.04);
            let (a, b, c) = (s(450e-9) + coarse, s(550e-9) + coarse, s(650e-9) + coarse);
            scatter = b;
            power = ((a / c).ln() / (650.0f64 / 450.0).ln()).clamp(0.0, 4.0);
        }
        // 吸収 1/mm = ε C ln10 / 10（ε は L/(mol·cm)、C は mol/L）
        let conc = |wt: f32, m: f64, n: f64| n * wt as f64 * 0.01 * RHO / m;
        let abs = |e: f64, c: f64| e * c * std::f64::consts::LN_10 / 10.0;
        let cf = conc(self.fe, 159.688, 2.0);
        // 油滴（段階 51）: 鉄は熱いほど二価になり、その分の酸素を放す（4 Fe³⁺ → 4 Fe²⁺ + O₂）。1100℃ から最高の温度までに出る酸素の体積。
        // はじめから還元で焼くと三価の鉄が少なく、泡は立たない。斑点は、酸素が釉の体積の 6 倍を超え、鉄が 6% を超えれば十分に出るとみなす
        let f3 = |t: f64| melt.ferric(t, ln_fo2(self.flame as f64, t));
        let gas = (f3(1373.15) - f3(tp)).max(0.0) * cf / 4.0 * 0.08206 * tp;
        // 固まる温度: 粘りが 10¹² Pa·s になる所
        let (mut a, mut b) = (500.0, 1500.0);
        for _ in 0..40 {
            let m = 0.5 * (a + b);
            if melt.visc(m) > 12.0 { a = m } else { b = m }
        }
        let f = 1.0 - 0.01 * (self.fe + self.cu + self.co) as f64;
        let cte = f * wt.iter().zip(CTE).map(|(w, c)| w * c).sum::<f64>() + self.fe as f64 * CTE_FE;
        let mut r = Fired {
            visc: melt.visc(tp),
            flow,
            fe2: abs(27.0 * 0.17, cf),
            fe3: abs(1.2, cf) * (1.0 + cf / 0.16),
            // チタンがあると、二価の鉄との間で電子が移る吸収が青に出て、青磁は緑に寄る。強さは見た目で選んだ値
            ti: 1.0 * wt[1] * cf,
            cu2: abs(14.0, conc(self.cu, 79.545, 1.0)),
            cu0: 13.0 * self.cu as f64,
            co: abs(108.0, conc(self.co, 74.933, 1.0)),
            scatter,
            power,
            drop,
            cte,
            tg: a - 273.15,
            gas,
            spots: 2.0 * (gas / 6.0).min(1.0) * ((self.fe as f64 - 3.0) / 3.0).clamp(0.0, 1.0),
            late,
            ..Default::default()
        };
        r.crack = r.crack_spacing(self.body as f64, 1e-3);
        // 長さ 0.3 mm のでこぼこが、0.5 mm の厚さの釉でならされる量 Λ lc² h³ k⁴（薄い膜の式を小さなゆれについて解いたもの）
        let k = 2.0 * std::f64::consts::PI / 0.3e-3;
        let lev = flow * (SIGMA / (RHO * G)) * 0.5e-3f64.powi(3) * k.powi(4);
        r.matte = (-lev / 3.0).exp();
        r
    }
}

/// 液滴の育ち方の係数（m）。径 90 nm に合わせた値（上の説明）
const GROW: f64 = 1.7e-10;

impl Fired {
    /// 斑点が流れで伸びる倍率。泡は冷ましはじめにはじけるとみなし、そのあと釉の面が進む距離 1.5 Λ h²（薄い膜の面の速さ）を径に足す
    pub fn stretch(&self, h: f64, size: f64) -> f64 {
        (1.0 + 1.5 * self.late * h * h / size).min(25.0)
    }

    /// 貫入の入る、一番薄い釉の厚さ（m）
    pub fn crack_min(&self, body: f64) -> f64 {
        let s = 70e9 * (self.cte - body) * 1e-6 * (self.tg - 25.0) / 0.78;
        if s <= 0.0 { 1.0 } else { 8.0 * 70e9 / (3.95 * s * s) }
    }

    /// 厚さ h（m）の釉の、貫入の間隔（m。0 = 入らない）。引っぱりの力 σ = E Δα ΔT / (1 − ν) の膜で、
    /// 溝の割れが走る条件 Z σ² h / E > Γ（Z = 3.95）と、間隔 5.6 √(Γ E h) / σ（Hutchinson & Suo 1992）
    pub fn crack_spacing(&self, body: f64, h: f64) -> f64 {
        const E: f64 = 70e9;
        const TOUGH: f64 = 8.0;
        let s = E * (self.cte - body) * 1e-6 * (self.tg - 25.0) / (1.0 - 0.22);
        if s <= 0.0 || 3.95 * s * s * h / E < TOUGH { 0.0 } else { 5.6 * (TOUGH * E * h).sqrt() / s }
    }
}

/// 焼き上がりの説明（アドオンのパネルに出す）。thick は釉の厚さ（mm）
pub fn report(k: &Kama, thick: f32) -> Vec<String> {
    let f = k.fire();
    let (f3, _, c0) = k.redox(k.flame as f64);
    let h = (thick + k.ash).max(0.1) as f64 * 1e-3;
    let mut v = vec![format!("鉄の {:.0}% が二価（青緑）、{:.0}% が三価（黄〜茶）", 100.0 * (1.0 - f3), 100.0 * f3)];
    if k.cu > 0.0 {
        v.push(format!("銅の {:.0}% が金属の粒（赤）", 100.0 * c0));
    }
    // 立てた面で、薄い膜の先が進む距離 3 Λ h²
    v.push(format!("粘り 10^{:.1} Pa·s、立てた面で {:.0} mm 流れる", f.visc, 3e3 * f.flow * h * h));
    if f.drop > 0.0 {
        v.push(format!("液滴の径 {:.0} nm（大きいほど白い）", f.drop));
    }
    let c = f.crack_spacing(k.body as f64, h);
    v.push(if c > 0.0 { format!("貫入の間隔 {:.1} mm", 1e3 * c) } else { "貫入は入らない".into() });
    if k.spot > 0.0 {
        v.push(if f.spots > 0.05 {
            let d = k.spot_size.max(0.1) as f64;
            let s = f.stretch(h, d * 1e-3);
            format!("鉄が放す酸素 {:.0} 倍、{}（長さ {:.0} mm）", f.gas, if s > 4.0 { "禾目" } else { "油滴" }, d * s)
        } else {
            "斑点は出ない（鉄が 3% より多く、はじめから酸化の炎で焼くと出る）".into()
        });
    }
    if f.matte > 0.05 {
        v.push("溶けきらず、面がざらつく".into());
    }
    v
}

/// 球の、減らした散乱の効率 Q(1 − g)（ミー散乱。x 大きさの係数、m 屈折率の比）
pub fn mie_reduced(x: f64, m: f64) -> f64 {
    let n = (x + 4.0 * x.cbrt() + 2.0).ceil() as usize + 1;
    let y = m * x;
    // D_n(mx) は上から下へ
    let top = n.max(y.ceil() as usize) + 16;
    let mut d = vec![0.0f64; top + 1];
    for k in (1..=top).rev() {
        let f = k as f64 / y;
        d[k - 1] = f - 1.0 / (d[k] + f);
    }
    // ψ は下向き、χ は上向きの漸化式（小さな x でもくずれない）
    let mut psi = vec![0.0f64; top + 2];
    psi[top] = 1e-300;
    for k in (1..=top).rev() {
        psi[k - 1] = (2 * k + 1) as f64 / x * psi[k] - psi[k + 1];
        if psi[k - 1].abs() > 1e200 {
            psi.iter_mut().skip(k - 1).for_each(|v| *v *= 1e-200);
        }
    }
    let f = if x.sin().abs() > 0.5 { x.sin() / psi[0] } else { (x.sin() / x - x.cos()) / psi[1] };
    psi.iter_mut().for_each(|v| *v *= f);
    let (mut c0, mut c1) = (x.cos(), x.cos() / x + x.sin());
    let (mut q, mut g) = (0.0, 0.0);
    let mut prev: Option<([f64; 2], [f64; 2])> = None;
    let cdiv = |a: f64, re: f64, im: f64| {
        let s = re * re + im * im;
        [a * re / s, -a * im / s]
    };
    for k in 1..=n {
        let kf = k as f64;
        // ξ = ψ − iχ
        let (da, db) = (d[k] / m + kf / x, d[k] * m + kf / x);
        let (na, nb) = (da * psi[k] - psi[k - 1], db * psi[k] - psi[k - 1]);
        let an = cdiv(na, na, -(da * c1 - c0));
        let bn = cdiv(nb, nb, -(db * c1 - c0));
        q += (2.0 * kf + 1.0) * (an[0] * an[0] + an[1] * an[1] + bn[0] * bn[0] + bn[1] * bn[1]);
        let re = |a: [f64; 2], b: [f64; 2]| a[0] * b[0] + a[1] * b[1];
        g += (2.0 * kf + 1.0) / (kf * (kf + 1.0)) * re(an, bn);
        if let Some((pa, pb)) = prev {
            let j = kf - 1.0;
            g += j * (j + 2.0) / (j + 1.0) * (re(pa, an) + re(pb, bn));
        }
        prev = Some((an, bn));
        (c0, c1) = (c1, (2.0 * kf + 1.0) / x * c1 - c0);
    }
    (2.0 / (x * x) * q - 4.0 / (x * x) * g).max(0.0)
}

/// 溶けた釉を流すための升（頂点をおよそ size の大きさにまとめたもの。長さは m）
pub struct Flow {
    /// 頂点 → 升
    cell: Vec<u32>,
    /// 升ごとの辺（相手の升、境の長さ ÷ 中心の間の長さ）の始まりと並び
    start: Vec<u32>,
    edge: Vec<(u32, f64)>,
    area: Vec<f64>,
    pos: Vec<[f64; 3]>,
    /// 法線の z 成分と、重さと面の曲がりの圧力 z + lc² κ（κ は出っ張りが正）
    nz: Vec<f64>,
    z0: Vec<f64>,
    vert: Vec<V3>,
    /// 升の大きさと、動かない層の厚さ
    size: f32,
    soak: f64,
    /// 時間の刻みの数
    steps: usize,
}

/// 升の大きさの下限（m）。表面張力の効く長さ √(σ/ρg) = 3.9 mm より十分に細かい。大きな器では、升が 5 万個ほどになるまで粗くする
const CELL: f32 = 1.0e-3;
/// 素地と溶け合って動かない、釉の底の層（m）。見た目で選んだ値
const SOAK: f64 = 0.08e-3;

impl Flow {
    /// p 頂点、n 法線（外向き）、tris 三角形の頂点の番号。tension = false で、重さの斜面の成分だけにする（検算用）
    pub fn new(p: &[V3], n: &[V3], tris: &[[u32; 3]], tension: bool) -> Flow {
        Flow::with(p, n, tris, tension, CELL)
    }

    /// 升の大きさの下限を変えて作る
    fn with(p: &[V3], n: &[V3], tris: &[[u32; 3]], tension: bool, cell_min: f32) -> Flow {
        let nv = p.len();
        let mut near: Vec<Vec<(u32, f32)>> = vec![Vec::new(); nv];
        let mut va = vec![0.0f64; nv];
        for t in tris {
            let q = t.map(|i| p[i as usize]);
            let a2 = length(cross(sub(q[1], q[0]), sub(q[2], q[0])));
            if !(a2 > 1e-16) {
                continue;
            }
            for k in 0..3 {
                let (i, j, o) = (t[(k + 1) % 3], t[(k + 2) % 3], q[k]);
                va[t[k] as usize] += a2 as f64 / 6.0;
                // 辺 i–j をはさむ升の境の長さ = 辺の長さ × 向かいの角の余接 / 2。負になる細長い三角形では 0
                let w = (0.5 * dot(sub(p[i as usize], o), sub(p[j as usize], o)) / a2).max(0.0) * length(sub(p[i as usize], p[j as usize]));
                for (a, b) in [(i, j), (j, i)] {
                    match near[a as usize].iter_mut().find(|e| e.0 == b) {
                        Some(e) => e.1 += w,
                        None => near[a as usize].push((b, w)),
                    }
                }
            }
        }
        let size = cell_min.max((va.iter().sum::<f64>() / 50000.0).sqrt() as f32);
        // 面の上でつながった、半径 size / 2 の中の頂点を 1 つの升にまとめる（薄い器の表と裏は混ざらない）
        let mut cell = vec![u32::MAX; nv];
        let mut nc = 0u32;
        let mut todo = Vec::new();
        for s in 0..nv {
            if cell[s] != u32::MAX {
                continue;
            }
            cell[s] = nc;
            todo.push(s);
            while let Some(i) = todo.pop() {
                for &(j, _) in &near[i] {
                    let j = j as usize;
                    if cell[j] == u32::MAX && length(sub(p[j], p[s])) < 0.5 * size && dot(n[j], n[s]) > 0.5 {
                        cell[j] = nc;
                        todo.push(j);
                    }
                }
            }
            nc += 1;
        }
        let nc = nc as usize;
        let (mut area, mut pos, mut nor) = (vec![0.0f64; nc], vec![[0.0f64; 3]; nc], vec![[0.0f64; 3]; nc]);
        for i in 0..nv {
            let (c, a) = (cell[i] as usize, va[i].max(1e-14));
            area[c] += a;
            for k in 0..3 {
                pos[c][k] += a * p[i][k] as f64;
                nor[c][k] += a * n[i][k] as f64;
            }
        }
        for c in 0..nc {
            let l = nor[c].iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-30);
            for k in 0..3 {
                pos[c][k] /= area[c];
                nor[c][k] /= l;
            }
        }
        let mut acc: Vec<std::collections::BTreeMap<u32, f64>> = vec![Default::default(); nc];
        for i in 0..nv {
            for &(j, w) in &near[i] {
                if cell[i] != cell[j as usize] {
                    *acc[cell[i] as usize].entry(cell[j as usize]).or_default() += w as f64;
                }
            }
        }
        let dist = |a: usize, b: usize| (0..3).map(|k| (pos[a][k] - pos[b][k]).powi(2)).sum::<f64>().sqrt();
        let mut start = vec![0u32];
        let mut edge = Vec::new();
        for (i, a) in acc.iter().enumerate() {
            edge.extend(a.iter().map(|(&j, &w)| (j, w / dist(i, j as usize).max(0.2 * size as f64))));
            start.push(edge.len() as u32);
        }
        let lc2 = if tension { SIGMA / (RHO * G) } else { 0.0 };
        let mut f = Flow {
            cell,
            start,
            edge,
            area,
            pos,
            nz: nor.iter().map(|n| if tension { n[2] } else { 0.0 }).collect(),
            z0: vec![0.0; nc],
            vert: p.to_vec(),
            size,
            soak: if tension { SOAK } else { 0.0 },
            steps: 80,
        };
        // 曲がり = −n·Δx。半径 1.5 mm より鋭い所は、釉そのものの丸みで隠れるとして止め、隣とならす
        let c: Vec<f64> = (0..nc)
            .map(|i| {
                let d: f64 = f.at(i).iter().map(|&(j, w)| w * (0..3).map(|k| (f.pos[j as usize][k] - f.pos[i][k]) * nor[i][k]).sum::<f64>()).sum();
                (-d / f.area[i]).clamp(-700.0, 700.0)
            })
            .collect();
        f.z0 = (0..nc)
            .map(|i| {
                let e = f.at(i);
                let m = if e.is_empty() { c[i] } else { e.iter().map(|e| c[e.0 as usize]).sum::<f64>() / e.len() as f64 };
                f.pos[i][2] + lc2 * 0.5 * (c[i] + m)
            })
            .collect();
        f
    }

    fn at(&self, i: usize) -> &[(u32, f64)] {
        &self.edge[self.start[i] as usize..self.start[i + 1] as usize]
    }

    /// 升ごとの和を並べて計算する
    fn each(&self, f: impl Fn(usize) -> f64 + Sync + Send) -> Vec<f64> {
        (0..self.area.len()).into_par_iter().with_min_len(2048).map(f).collect()
    }

    /// 頂点ごとの厚さ h（m）を、Λ（1/m）の分だけ流す。戻り値は連立方程式を解くのにかけた繰り返しの数
    pub fn run(&self, h: &mut [f32], lambda: f64, tension: bool) -> usize {
        let nc = self.area.len();
        let lc2 = if tension { SIGMA / (RHO * G) } else { 0.0 };
        // 頂点 → 升（量を保つ平均）
        let mut q = vec![0.0f64; nc];
        let mut cnt = vec![0u32; nc];
        for (i, &c) in self.cell.iter().enumerate() {
            q[c as usize] += h[i] as f64;
            cnt[c as usize] += 1;
        }
        q.iter_mut().zip(&cnt).for_each(|(q, &c)| *q /= c.max(1) as f64);
        let total: f64 = q.iter().zip(&self.area).map(|(q, a)| q * a).sum();
        // 時間の刻みは、初めほど細かく
        let steps = self.steps as f64;
        let mut its = 0;
        for s in 0..self.steps {
            let (a, b) = ((s as f64 / steps).powi(2), ((s + 1) as f64 / steps).powi(2));
            its += self.step(&mut q, lambda * (b - a), lc2);
        }
        let now: f64 = q.iter().zip(&self.area).map(|(q, a)| q * a).sum();
        if now > 0.0 {
            q.iter_mut().for_each(|q| *q *= total / now);
        }
        // 升 → 頂点: 近い升の値を、離れ方で重み付けして混ぜる
        h.par_iter_mut().with_min_len(1024).enumerate().for_each(|(i, h)| {
            let c = self.cell[i] as usize;
            let w = |c: usize| {
                let d2: f64 = (0..3).map(|k| (self.pos[c][k] - self.vert[i][k] as f64).powi(2)).sum();
                (-1.4 * d2 / (self.size as f64).powi(2)).exp() * self.area[c]
            };
            let (mut s, mut v) = (1e-30, 0.0);
            for c in std::iter::once(c).chain(self.at(c).iter().map(|e| e.0 as usize)) {
                let w = w(c);
                s += w;
                v += w * q[c];
            }
            *h = (v / s) as f32;
        });
        its
    }

    /// 流れやすさ ÷ h: 底の動かない層 b の上だけが流れるので (h − b)³ / h
    fn free(&self, h: f64) -> f64 {
        (h - self.soak).max(0.0).powi(3) / h.max(1e-9)
    }

    /// 1 刻み。流れる量を F = w h_up² (h_up' ΔΦ₀ + h_up Δ(n_z h' − lc² ∇²h')) と、新しい厚さ h' の 1 次式にして解く（h_up は上流の厚さ）
    fn step(&self, h: &mut Vec<f64>, dt: f64, lc2: f64) -> usize {
        let lap = |v: &[f64], i: usize| self.at(i).iter().map(|&(j, w)| w * (v[j as usize] - v[i])).sum::<f64>() / self.area[i];
        // 下向きの面のしずくの育ち（n_z < 0）は、ゆっくりなので前の値で
        let pos = |i: usize| self.nz[i].max(0.0);
        let l0 = self.each(|i| lap(h, i));
        let base = self.each(|i| self.z0[i] + self.nz[i].min(0.0) * h[i]);
        let phi = self.each(|i| base[i] + pos(i) * h[i] - lc2 * l0[i]);
        // 辺ごとの（自分が上流か, w h_up²）は、その場で求める
        let mul_a = |x: &[f64]| -> Vec<f64> {
            let lx = self.each(|i| lap(x, i));
            let s = self.each(|i| pos(i) * x[i] - lc2 * lx[i]);
            self.each(|i| {
                let mut out = 0.0;
                for &(j, w) in self.at(i) {
                    let j = j as usize;
                    let up = if phi[i] > phi[j] || (phi[i] == phi[j] && i < j) { i } else { j };
                    let m = w * self.free(h[up]);
                    out += m * (x[up] * (base[i] - base[j]) + h[up] * (s[i] - s[j]));
                }
                x[i] + dt * out / self.area[i]
            })
        };
        let diag = self.each(|i| {
            let wi: f64 = self.at(i).iter().map(|e| e.1).sum::<f64>() / self.area[i];
            let mut d = 0.0;
            for &(j, w) in self.at(i) {
                let j = j as usize;
                let up = if phi[i] > phi[j] || (phi[i] == phi[j] && i < j) { i } else { j };
                let m = w * self.free(h[up]);
                d += m * (if up == i { base[i] - base[j] } else { 0.0 }).max(0.0) + m * h[up] * (pos(i) + lc2 * (wi + w / self.area[j]));
            }
            1.0 + dt * d / self.area[i]
        });
        // 前処理つきの BiCGSTAB
        let dotp = |a: &[f64], b: &[f64]| a.iter().zip(b).zip(&self.area).map(|((a, b), w)| a * b * w).sum::<f64>();
        let b = h.clone();
        let mut x = h.clone();
        let ax = mul_a(&x);
        let mut r: Vec<f64> = b.iter().zip(&ax).map(|(b, a)| b - a).collect();
        let r0 = r.clone();
        let goal = 1e-8 * dotp(&b, &b);
        let (mut rho, mut alpha, mut om) = (1.0, 1.0, 1.0);
        let (mut v, mut p) = (vec![0.0; b.len()], vec![0.0; b.len()]);
        let mut n = 0;
        while n < 200 && dotp(&r, &r) > goal {
            let rho1 = dotp(&r0, &r);
            if rho1 == 0.0 || om == 0.0 {
                break;
            }
            let beta = rho1 / rho * alpha / om;
            rho = rho1;
            p.iter_mut().zip(&r).zip(&v).for_each(|((p, r), v)| *p = r + beta * (*p - om * v));
            let y: Vec<f64> = p.iter().zip(&diag).map(|(a, d)| a / d).collect();
            v = mul_a(&y);
            alpha = rho / dotp(&r0, &v);
            let s: Vec<f64> = r.iter().zip(&v).map(|(r, v)| r - alpha * v).collect();
            let z: Vec<f64> = s.iter().zip(&diag).map(|(a, d)| a / d).collect();
            let t = mul_a(&z);
            let tt = dotp(&t, &t);
            om = if tt > 0.0 { dotp(&t, &s) / tt } else { 0.0 };
            x.iter_mut().zip(&y).zip(&z).for_each(|((x, y), z)| *x += alpha * y + om * z);
            r = s.iter().zip(&t).map(|(s, t)| s - om * t).collect();
            n += 1;
        }
        if x.iter().all(|v| v.is_finite()) {
            h.iter_mut().zip(&x).for_each(|(h, x)| *h = x.max(0.0));
        }
        n
    }
}

/// 流した結果（厚さ）を、形と初めの厚さと Λ ごとに覚えておく。炎や色だけを変えたときは計算し直さない。戻り値は繰り返しの数（覚えていれば 0）
fn flow_kept(p: &[V3], n: &[V3], tris: &[[u32; 3]], h: &mut Vec<f32>, lambda: f64) -> usize {
    use std::hash::Hasher;
    static KEPT: std::sync::Mutex<Vec<(u64, Vec<f32>)>> = std::sync::Mutex::new(Vec::new());
    let mut s = std::collections::hash_map::DefaultHasher::new();
    for v in p.iter().flatten().chain(h.iter()) {
        s.write_u32(v.to_bits());
    }
    tris.iter().flatten().for_each(|&i| s.write_u32(i));
    s.write_u64(lambda.to_bits());
    let key = s.finish();
    if let Some((_, v)) = KEPT.lock().unwrap().iter().find(|e| e.0 == key && e.1.len() == h.len()) {
        h.clone_from(v);
        return 0;
    }
    let its = Flow::new(p, n, tris, true).run(h, lambda, true);
    let mut kept = KEPT.lock().unwrap();
    if kept.len() >= 32 {
        kept.remove(0);
    }
    kept.push((key, h.clone()));
    its
}

/// 釉の厚さと色を入れる属性の名前（シェーダーの KAMA_ATTR はこの名前のハッシュ）
pub const ATTR: &str = "\u{1}kama";

use crate::scene::{ATTR_MISSING, GeoAttr, Geometry, Scene, Yu, yu_ok};

fn of(m: &crate::scene::Material) -> Option<(Yu, Kama)> {
    let y = m.yu.filter(|_| yu_ok(m) || m.leaves.iter().any(|l| yu_ok(&l.m)))?;
    Some((y, y.kama?))
}

/// 窯で焼くマテリアルがあるか
pub fn used(sc: &Scene) -> bool {
    sc.materials.iter().any(|m| of(m).is_some())
}

/// インスタンス ii の形状の、焼き方の指紋（0 = 焼かない）
pub fn signature(sc: &Scene, ii: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let inst = &sc.instances[ii];
    let first = [0u32];
    let mats = if inst.materials.is_empty() { &first[..] } else { &inst.materials[..] };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut any = false;
    for (s, &m) in mats.iter().enumerate() {
        if let Some((y, _)) = sc.materials.get(m as usize).and_then(of) {
            any = true;
            (s, format!("{y:?}")).hash(&mut h);
        }
    }
    inst.random.hash(&mut h);
    if any { h.finish().max(1) } else { 0 }
}

/// なめらかな雑音（3 次元の値の雑音を 2 段。標準偏差はおよそ 0.5、範囲は −1〜1）
fn noise(p: V3, seed: u32) -> f32 {
    let cell = |x: i32, y: i32, z: i32| {
        let mut h = seed ^ (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca77) ^ (z as u32).wrapping_mul(0xc2b2_ae3d);
        h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
        h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
        ((h ^ (h >> 15)) as f32 / u32::MAX as f32) * 2.0 - 1.0
    };
    let one = |p: V3| {
        let f = p.map(f32::floor);
        let t: V3 = std::array::from_fn(|i| {
            let x = p[i] - f[i];
            x * x * x * (x * (6.0 * x - 15.0) + 10.0)
        });
        let mut s = 0.0;
        for k in 0..8 {
            let b = [k & 1, (k >> 1) & 1, k >> 2];
            let w: f32 = (0..3).map(|i| if b[i] == 1 { t[i] } else { 1.0 - t[i] }).product();
            s += w * cell(f[0] as i32 + b[0], f[1] as i32 + b[1], f[2] as i32 + b[2]);
        }
        s
    };
    (one(p) + 0.5 * one([2.1 * p[0] + 7.3, 2.1 * p[1] - 3.1, 2.1 * p[2] + 5.7])).clamp(-1.0, 1.0)
}

/// インスタンス ii の形状を窯で焼く: 釉を流し、その厚さだけ面を持ち上げ、厚さと色を属性に入れた形状を返す。焼かないなら None
pub fn glaze(sc: &Scene, ii: usize, geo: &Geometry) -> Option<Geometry> {
    use crate::displace::{TriDisp, apply, plan, vertex_ids};
    let inst = &sc.instances[ii];
    let ntri = geo.tri_count();
    let world = geo.tri_object.len() == ntri && ntri > 0;
    let mat = |t: usize| -> usize {
        if inst.materials.is_empty() { 0 } else { inst.materials[(geo.tri_material[t] as usize).min(inst.materials.len() - 1)] as usize }
    };
    let info: Vec<Option<(Yu, Kama)>> = sc.materials.iter().map(of).collect();
    let hit = |t: usize| info.get(mat(t)).is_some_and(Option::is_some);
    if !(0..ntri).any(hit) {
        return None;
    }
    let t0 = std::time::Instant::now();
    let pl = plan(geo, |t| hit(t).then_some(TriDisp { prog: 0, both: false, obj: 0 }))?;
    let (cv, nv) = vertex_ids(geo);
    let mut data = vec![ATTR_MISSING; 3 * ntri];
    let mut lift = vec![[0.0f32; 3]; nv];
    // オブジェクトとマテリアルごとに、つながった器として流す
    let mut groups: Vec<((u32, usize), Vec<usize>)> = Vec::new();
    let mut index = std::collections::HashMap::new();
    for t in (0..ntri).filter(|&t| hit(t)) {
        let key = (if world { geo.tri_object[t] } else { 0 }, mat(t));
        let g = *index.entry(key).or_insert_with(|| {
            groups.push((key, Vec::new()));
            groups.len() - 1
        });
        groups[g].1.push(t);
    }
    // 器ごとに並べて計算する: (頂点の番号, 動かす量), (三角形の角の番号, 厚さと色), 繰り返しの数
    type Baked = (Vec<(u32, V3)>, Vec<(usize, [f32; 4])>, usize);
    let done: Vec<Baked> = groups
        .par_iter()
        .filter_map(|((ob, mi), ts)| {
            let (y, k) = info[*mi]?;
            let (m, random) =
                if world { sc.objects.get(*ob as usize).map_or((inst.matrix, 0), |o| (o.matrix, o.random)) } else { (identity(), inst.random) };
            let inv = crate::scene::invert_affine(&m);
            let mut map = std::collections::HashMap::new();
            let (mut p, mut n, mut gv) = (Vec::new(), Vec::<V3>::new(), Vec::new());
            let tris: Vec<[u32; 3]> = ts
                .iter()
                .map(|&t| {
                    std::array::from_fn(|i| {
                        let c = 3 * t + i;
                        *map.entry(cv[c]).or_insert_with(|| {
                            p.push(if world { xform_point(&inv, geo.positions[c]) } else { geo.positions[c] });
                            n.push([0.0; 3]);
                            gv.push(cv[c]);
                            p.len() as u32 - 1
                        })
                    })
                })
                .collect();
            for t in &tris {
                let q = t.map(|i| p[i as usize]);
                let f = cross(sub(q[1], q[0]), sub(q[2], q[0]));
                for &i in t {
                    n[i as usize] = add(n[i as usize], f);
                }
            }
            // 行列が裏返しなら、面の表も裏返る
            let sg = if world && dot(cross(m3(&inv, 0), m3(&inv, 1)), m3(&inv, 2)) < 0.0 { -1.0 } else { 1.0 };
            n.iter_mut().for_each(|n| *n = mul(normalize(*n), sg));
            let f = k.fire();
            let seed = random.wrapping_mul(0x9e37_79b9) ^ 0x6b61_6d61;
            let (sd, cd) = k.dir.sin_cos();
            // 灰は、炎に乗って横から当たり、勢いが落ちて上から降る
            let fall = normalize([cd, sd, 1.3]);
            let ash = |i: usize| {
                let e = (1.6 * dot(n[i], fall) - 0.5).clamp(0.0, 1.0);
                k.ash * e * (1.0 + 0.9 * noise(mul(p[i], 1.0 / 0.030), seed ^ 1) + 0.9 * noise(mul(p[i], 1.0 / 0.009), seed ^ 4)).max(0.0)
            };
            let mut h: Vec<f32> = (0..p.len())
                .map(|i| {
                    let mut a = y.thick * (1.0 + 1.6 * y.mura * noise(mul(p[i], 1.0 / 0.010), seed)).max(0.1);
                    if let Some(z) = y.foot {
                        a *= ((p[i][2] - z - 1.5 * y.wave * noise(mul(p[i], 1.0 / 0.026), seed ^ 2)) / 0.001).clamp(0.0, 1.0);
                    }
                    (a + ash(i)) * 1e-3
                })
                .collect();
            let steps = flow_kept(&p, &n, &tris, &mut h, f.flow);
            // 場所ごとの炎: 来る側ほど煙が濃く、陰ほど空気が残る。大きなうねりも混ぜる
            let col: Vec<[f32; 2]> = (0..p.len())
                .map(|i| {
                    let x = 0.7 * (n[i][0] * cd + n[i][1] * sd) + 0.8 * noise(mul(p[i], 1.0 / 0.045), seed ^ 3);
                    let (f3, c2, c0) = k.redox((k.flame + k.uneven * x) as f64);
                    let iron = f.fe3 * f3 + f.ti * (1.0 - f3);
                    let (d, w) = if k.co > 0.0 {
                        (f.co, iron)
                    } else if k.cu > 0.0 {
                        (f.cu2 * c2, iron * (1.0 - c0) - f.cu0 * c0)
                    } else {
                        (f.fe2 * (1.0 - f3), iron)
                    };
                    [d as f32, w as f32]
                })
                .collect();
            let lift = (0..p.len())
                .map(|i| {
                    let d = mul(n[i], h[i]);
                    (gv[i], if world { xform_dir(&m, d) } else { d })
                })
                .collect();
            let data = ts
                .iter()
                .zip(&tris)
                .flat_map(|(t, v)| {
                    (0..3)
                        .map(|i| {
                            let j = v[i] as usize;
                            (3 * t + i, [h[j] * 1e3, col[j][0], col[j][1], 1.0])
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            Some((lift, data, steps))
        })
        .collect();
    let mut steps = 0;
    for (l, d, s) in done {
        l.into_iter().for_each(|(v, o)| lift[v as usize] = o);
        d.into_iter().for_each(|(c, v)| data[c] = v);
        steps = steps.max(s);
    }
    let offsets: Vec<V3> = pl.items.iter().map(|q| lift[cv[(3 * q[0] + q[1]) as usize] as usize]).collect();
    let mut out =
        apply(geo, &pl, &offsets, |t| if world { sc.objects.get(geo.tri_object[t] as usize).is_some_and(|o| o.has_uv) } else { geo.has_uv });
    out.attrs.push(GeoAttr { name: ATTR.into(), float2: false, data });
    if std::env::var_os("BLENDRT_VERBOSE").is_some() {
        eprintln!("窯: 三角形 {ntri} 個、繰り返し {steps} 回（{:.3} 秒）", t0.elapsed().as_secs_f64());
    }
    Some(out)
}

fn m3(m: &M4, c: usize) -> V3 {
    [m[c][0], m[c][1], m[c][2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 幅 w・長さ l の立てた板（x と z の面。法線 +y）
    fn plate(nx: usize, nz: usize, dx: f32) -> (Vec<V3>, Vec<V3>, Vec<[u32; 3]>) {
        let p: Vec<V3> = (0..=nz).flat_map(|j| (0..=nx).map(move |i| [i as f32 * dx, 0.0, -(j as f32) * dx])).collect();
        let w = nx as u32 + 1;
        let t = (0..nz as u32)
            .flat_map(|j| {
                (0..nx as u32).flat_map(move |i| [[j * w + i, (j + 1) * w + i, j * w + i + 1], [j * w + i + 1, (j + 1) * w + i, (j + 1) * w + i + 1]])
            })
            .collect();
        (p.clone(), vec![[0.0, 1.0, 0.0]; p.len()], t)
    }

    /// 立てた板を流れ落ちる膜は、ジェフリーズの解 h = √(s / 3Λ) になる（s は上の端からの距離）
    #[test]
    fn jeffreys() {
        let (p, n, t) = plate(4, 100, 1e-3);
        let f = Flow::new(&p, &n, &t, false);
        let mut h = vec![1e-3f32; p.len()];
        let lam = 2e4;
        let k = f.run(&mut h, lam, false);
        for j in [10usize, 20, 30, 40, 50] {
            let e = (j as f64 * 1e-3 / (3.0 * lam)).sqrt();
            let g = h[j * 5 + 2] as f64;
            eprintln!("{j} mm: {:.4} 式 {:.4} mm（{k} 回）", g * 1e3, e * 1e3);
            assert!((g / e - 1.0).abs() < 0.06);
        }
        // 膜の先より下は、まだ 1 mm のまま
        assert!((h[80 * 5 + 2] - 1e-3).abs() < 2e-5);
    }

    /// 釉の量は変わらない（板の下の端に溜まる）
    #[test]
    fn conserve() {
        let (p, n, t) = plate(12, 40, 1e-3);
        let f = Flow::new(&p, &n, &t, true);
        let mut h: Vec<f32> = (0..p.len()).map(|i| 1e-3 * (1.0 + 0.3 * ((i * 7919) % 13) as f32 / 13.0)).collect();
        let vol = |h: &[f32]| h.iter().enumerate().map(|(i, h)| *h as f64 * f.area[f.cell[i] as usize]).sum::<f64>();
        let a = vol(&h);
        let k = f.run(&mut h, 1e4, true);
        eprintln!("{k} 回 {:.6}", vol(&h) / a);
        assert!((vol(&h) / a - 1.0).abs() < 1e-3);
    }

    /// ミー散乱: 小さな球はレイリーの式、屈折率の差が小さいときはレイリー・ガンスの式になる
    #[test]
    fn mie() {
        let k = |m: f64| ((m * m - 1.0) / (m * m + 2.0)).powi(2);
        for x in [0.02, 0.1] {
            let e = 8.0 / 3.0 * f64::powi(x, 4) * k(1.03);
            assert!((mie_reduced(x, 1.03) / e - 1.0).abs() < 0.02, "{x} {} {e}", mie_reduced(x, 1.03));
        }
        for x in [0.5f64, 1.0, 2.0, 4.0] {
            // レイリー・ガンス: 2 x⁴ |K|² ∫ ½(1+c²)(1−c) [3 j1(u)/u]² dc、u = 2x sin(θ/2)
            let n = 20000;
            let s: f64 = (0..n)
                .map(|i| {
                    let c = -1.0 + 2.0 * (i as f64 + 0.5) / n as f64;
                    let u = 2.0 * x * ((1.0 - c) / 2.0).sqrt();
                    let p = 3.0 * (u.sin() - u * u.cos()) / u.powi(3);
                    0.5 * (1.0 + c * c) * (1.0 - c) * p * p
                })
                .sum::<f64>()
                * 2.0
                / n as f64;
            let e = 2.0 * x.powi(4) * k(1.005) * s;
            assert!((mie_reduced(x, 1.005) / e - 1.0).abs() < 0.03, "{x} {} {e}", mie_reduced(x, 1.005));
        }
    }

    #[test]
    fn show() {
        for (fe, t, fl, cool) in
            [(7.0, 1250.0, -5.0, 100.0), (7.0, 1290.0, -5.0, 100.0), (7.0, 1290.0, -5.0, 30.0), (7.0, 1250.0, 2.0, 100.0), (4.0, 1250.0, -5.0, 100.0)]
        {
            let k = Kama { base: 3, fe, temp: t, flame: fl, cool, ..Default::default() };
            let f = k.fire();
            eprintln!("油滴 鉄 {fe} {t}℃ 炎 {fl} 冷 {cool}: 酸素 {:.1} 倍 数 {:.2} 伸び {:.1}", f.gas, f.spots, f.stretch(0.9e-3, 2.5e-3));
        }
        for (b, fe, cu, t, fl) in [
            (0, 1.5, 0.0, 1250.0, 3.0),
            (0, 1.5, 0.0, 1250.0, -5.0),
            (1, 0.3, 0.0, 1250.0, 2.0),
            (2, 1.5, 0.0, 1250.0, 3.0),
            (3, 6.0, 0.0, 1300.0, 1.0),
            (4, 2.5, 0.0, 1250.0, 1.0),
            (0, 0.5, 3.0, 1230.0, -5.0),
            (0, 0.5, 0.4, 1250.0, 3.0),
        ] {
            let k = Kama { base: b, fe, cu, temp: t, flame: fl, ..Default::default() };
            let f = k.fire();
            let (f3, c2, c0) = k.redox(fl as f64);
            eprintln!(
                "{b} {fe} {cu} {t} {fl}: η 10^{:.2} 流れる長さ {:.1} mm  Fe2+ {:.0}% dense {:.2} yellow {:.2} cu2 {:.2} cu0 {:.2}  濁り {:.2}^{:.1} 液滴 {:.0}  縮み {:.2} Tg {:.0} 貫入 {:.1} mm 粗さ {:.2}",
                f.visc,
                3e3 * f.flow * 1e-6,
                100.0 * (1.0 - f3),
                f.fe2 * (1.0 - f3),
                f.fe3 * f3,
                f.cu2 * c2,
                f.cu0 * c0,
                f.scatter,
                f.power,
                f.drop,
                f.cte,
                f.tg,
                1e3 * f.crack,
                f.matte
            );
        }
        // 有田の青磁（Katsuki ほか 2014、1300℃、鉄 2%）: CO 0.5% で二価 85.9%、1% で 95.6%、4% で全部
        for c in [-20.0, 0.5, 1.0, 4.0] {
            let k = Kama { fe: 2.0, temp: 1300.0, ..Default::default() };
            eprintln!("CO {c}%: 二価 {:.1}%", 100.0 * (1.0 - k.redox(c).0));
        }
    }
}

#[cfg(test)]
mod bowl {
    use super::*;

    /// 半径 5 cm の半球のくぼみ（頂点, 法線, 三角形）
    fn mesh(seg: usize, rings: usize) -> (Vec<V3>, Vec<V3>, Vec<[u32; 3]>) {
        let r = 0.05f32;
        let (mut p, mut n): (Vec<V3>, Vec<V3>) = (vec![[0.0, 0.0, 0.0]], vec![[0.0, 0.0, 1.0]]);
        for j in 1..=rings {
            let a = std::f32::consts::FRAC_PI_2 * 0.95 * j as f32 / rings as f32;
            for i in 0..seg {
                let b = std::f32::consts::TAU * i as f32 / seg as f32;
                p.push([r * a.sin() * b.cos(), r * a.sin() * b.sin(), r * (1.0 - a.cos())]);
                n.push([-a.sin() * b.cos(), -a.sin() * b.sin(), a.cos()]);
            }
        }
        let id = |j: usize, i: usize| (1 + (j - 1) * seg + i % seg) as u32;
        let mut t: Vec<[u32; 3]> = (0..seg).map(|i| [0, id(1, i), id(1, i + 1)]).collect();
        for j in 1..rings {
            for i in 0..seg {
                t.push([id(j, i), id(j + 1, i), id(j + 1, i + 1)]);
                t.push([id(j, i), id(j + 1, i + 1), id(j, i + 1)]);
            }
        }
        (p, n, t)
    }

    /// 底に溜まる厚さが、同じ高さの輪の中でそろい、升と刻みを細かくしても変わらないか
    #[test]
    fn bowl() {
        for lam in [500.0, 2333.0, 10000.0] {
            // 輪の番号は、一番粗い網目の 60 輪でそろえる。口の縁から 5 輪は、升の大きさで変わる所なので比べない
            let go = |fine: usize, cell: f32, steps: usize| -> Vec<f32> {
                let (seg, rings) = (160 * fine, 60 * fine);
                let (p, n, t) = mesh(seg, rings);
                let mut f = Flow::with(&p, &n, &t, true, cell);
                f.steps = steps;
                let mut h = vec![1.1e-3f32; p.len()];
                f.run(&mut h, lam, true);
                (1..=55)
                    .map(|j| {
                        let v = &h[1 + (j * fine - 1) * seg..1 + j * fine * seg];
                        let m = v.iter().sum::<f32>() / seg as f32;
                        assert!(v.iter().all(|x| (x / m - 1.0).abs() < 0.02), "輪 {j} のばらつき");
                        1e3 * m
                    })
                    .collect()
            };
            let a = go(1, 1.0e-3, 80);
            for (name, b) in [("刻み 4 倍", go(1, 1.0e-3, 320)), ("升 1/2", go(2, 0.5e-3, 80))] {
                let d = a.iter().zip(&b).map(|(a, b)| (a / b - 1.0).abs()).fold(0.0, f32::max);
                let m = a.iter().zip(&b).map(|(a, b)| (a / b - 1.0).abs()).sum::<f32>() / a.len() as f32;
                eprintln!("Λ {lam} 底 {:.3} mm、{name}: 底 {:.3} mm 差の平均 {:.2}% 最大 {:.2}%", a[0], b[0], 100.0 * m, 100.0 * d);
                assert!(m < 0.05);
            }
        }
    }
}
