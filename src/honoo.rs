//! 炎のゆらぎ（段階 44）: ライトの「炎」の高さ・光度・曲がりを、フレームの時刻から求める。
//!
//! 時間の変化はすべて、決まったパワースペクトルを持つ正弦波の和で作る。式に時刻を入れるだけで求まるので、どのフレームから
//! 描き始めても同じ炎になる。
//!
//! - 光度: ln I = σ g(t) − σ²/2（平均は元の光度のまま）。g は、ゆっくりしたゆらぎ（パワーが 1 Hz まで 1/f、その上は 1/f²）と、
//!   炎が伸び縮みする 10 Hz 前後のゆらぎの和。炎の中の体積あたりの明るさと太さは変えず、高さを光度に比例させる。
//! - 曲がり: 炎の中のガスは浮力で加速しながら昇り、その間、部屋の空気の流れ u(t) に流される。高さ z のガスは時間 τ(z) 前に
//!   芯を出たので、芯からのずれは ∫ u dt（t − τ 〜 t）。
use crate::{math::V3, scene::Flame};
use std::f64::consts::PI;

/// 10 Hz 前後の伸び縮みの周波数 = これ / √太さ(m)。拡散炎のゆらぎの周波数が口径の平方根に反比例することと、ろうそくで測られている
/// 約 10 Hz から（太さ 12 mm で 10 Hz）
const SPRING: f64 = 1.1;
/// 伸び縮みの周波数の幅（中心に対する標準偏差の割合）。狭いほど、揺れ始めてから収まるまでが長い
const SPRING_BAND: f64 = 0.05;
/// 光度のゆらぎの分散のうち、伸び縮みの割合。1 本のろうそくは、ふつうははっきり振動しないので小さくする（見た目で選んだ値）
const SPRING_SHARE: f64 = 0.15;
/// 炎の中のガスの加速度（m/s²）: 1500 K のガスと 293 K の空気の密度の差による浮力
const LIFT: f64 = 9.81 * (1500.0 / 293.0 - 1.0);
/// 炎の高さの倍率の範囲
const SCALE: (f64, f64) = (0.3, 2.5);

/// ある時刻の炎
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// 高さと光度の倍率
    pub scale: f32,
    /// 根元からの高さ h（0〜1）での中心のずれ（m）= bend[0] h + bend[1] h²。ライトのローカルの X・Y
    pub bend: [[f32; 2]; 2],
}

impl Default for Pose {
    fn default() -> Self {
        Pose { scale: 1.0, bend: [[0.0; 2]; 2] }
    }
}

/// 正弦波 1 本: 振幅・角周波数・位相
struct Wave(f64, f64, f64);

fn hash(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

/// 名前から乱数の種を作る（FNV-1a）
pub fn seed(name: &str) -> u32 {
    name.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193))
}

/// パワースペクトル psd(f) を持つ、分散 var の正弦波の和。周波数は f0〜f1 を対数で n 本に分けた中の乱数で選ぶ
fn waves(seed: u64, n: usize, f0: f64, f1: f64, var: f64, psd: impl Fn(f64) -> f64) -> Vec<Wave> {
    let r = (f1 / f0).ln() / n as f64;
    let mut w: Vec<Wave> = (0..n)
        .map(|i| {
            let u = |k: u64| (hash(seed.wrapping_add(0x9e3779b97f4a7c15u64.wrapping_mul(2 * i as u64 + k + 1))) >> 11) as f64 / (1u64 << 53) as f64;
            let f = f0 * ((i as f64 + u(0)) * r).exp();
            // 対数の刻みなので、幅は f r
            Wave((psd(f) * f * r).sqrt(), 2.0 * PI * f, 2.0 * PI * u(1))
        })
        .collect();
    let k = (var / w.iter().map(|w| 0.5 * w.0 * w.0).sum::<f64>().max(1e-300)).sqrt();
    w.iter_mut().for_each(|w| w.0 *= k);
    w
}

/// 露光時間 t の間の平均で、角周波数 w の波が小さくなる割合
fn blur(w: f64, t: f64) -> f64 {
    let x = 0.5 * w * t;
    if x < 1e-6 { 1.0 } else { x.sin() / x }
}

/// 伸び縮みの中心の周波数（Hz）
pub fn spring_hz(f: &Flame) -> f64 {
    (SPRING / (f.width.max(1e-5) as f64).sqrt()).clamp(1.0, 40.0)
}

fn light_waves(f: &Flame) -> Vec<Wave> {
    let s = (f.seed as u64) << 8;
    let var = (f.flicker as f64).powi(2);
    let mut w = waves(s | 1, 96, 0.05, 20.0, var * (1.0 - SPRING_SHARE), |f| if f < 1.0 { 1.0 / f } else { 1.0 / (f * f) });
    let (c, d) = (spring_hz(f), spring_hz(f) * SPRING_BAND);
    w.extend(waves(s | 2, 48, c - 3.0 * d, c + 3.0 * d, var * SPRING_SHARE, |f| (-0.5 * ((f - c) / d).powi(2)).exp()));
    w
}

/// 部屋の空気の流れの 1 方向の成分（m/s）。0.3 Hz までは平ら、その上は乱流の −5/3 乗
fn air_waves(f: &Flame, axis: u64) -> Vec<Wave> {
    let var = 0.5 * (f.draught as f64).powi(2);
    waves(((f.seed as u64) << 8) | (3 + axis), 64, 0.02, 12.0, var, |f| if f < 0.3 { 1.0 } else { (f / 0.3).powf(-5.0 / 3.0) })
}

/// 時刻 time（秒）の、部屋や庭の空気の流れの水平の 2 成分（m/s。薪の火の段階 63 で使う）
pub fn air(f: &Flame, time: f64) -> [f64; 2] {
    if f.draught <= 0.0 {
        return [0.0; 2];
    }
    std::array::from_fn(|k| air_waves(f, k as u64).iter().map(|Wave(a, w, ph)| a * (w * time + ph).cos()).sum())
}

/// 時刻 time（秒）の炎。shutter（秒）は露光時間で、その間の平均を取る
pub fn pose(f: &Flame, time: f64, shutter: f64) -> Pose {
    let mut p = Pose::default();
    if f.flicker > 0.0 {
        let (mut g, mut var) = (0.0, 0.0);
        for Wave(a, w, ph) in light_waves(f) {
            let a = a * blur(w, shutter);
            g += a * (w * time + ph).cos();
            var += 0.5 * a * a;
        }
        p.scale = (g - 0.5 * var).exp().clamp(SCALE.0, SCALE.1) as f32;
    }
    if f.draught > 0.0 {
        let h = f.height as f64 * p.scale as f64;
        // ガスが高さ h/2 と h まで昇るのにかかる時間
        let tau = [(h / LIFT).sqrt(), (2.0 * h / LIFT).sqrt()];
        for k in 0..2 {
            let mut x = [0.0; 2];
            for Wave(a, w, ph) in air_waves(f, k as u64) {
                let (a, t) = (a * blur(w, shutter), w * time + ph);
                for j in 0..2 {
                    x[j] += a / w * (t.sin() - (t - w * tau[j]).sin());
                }
            }
            // 炎が寝てしまうほどの風は扱わない（先のずれを高さの 0.8 倍までに抑える）
            let x = x.map(|x| x.clamp(-0.8 * h, 0.8 * h));
            // h = 0.5 と 1 で合う 2 次式
            p.bend[0][k] = (4.0 * x[0] - x[1]) as f32;
            p.bend[1][k] = (2.0 * x[1] - 4.0 * x[0]) as f32;
        }
    }
    p
}

/// 曲がりの係数をワールドの向きにする（axis_u・axis_v はライトのローカルの X・Y）
pub fn bend_world(p: &Pose, axis_u: V3, axis_v: V3) -> [V3; 2] {
    p.bend.map(|b| std::array::from_fn(|i| axis_u[i] * b[0] + axis_v[i] * b[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flame() -> Flame {
        Flame { flicker: 0.2, draught: 0.1, seed: seed("Andon"), ..Default::default() }
    }

    /// 平均と標準偏差
    fn stat(x: &[f64]) -> (f64, f64) {
        let m = x.iter().sum::<f64>() / x.len() as f64;
        (m, (x.iter().map(|v| (v - m).powi(2)).sum::<f64>() / x.len() as f64).sqrt())
    }

    #[test]
    fn off_is_still() {
        assert_eq!(pose(&Flame::default(), 1.25, 0.02), Pose::default());
    }

    /// 長い時間の平均の光度は元のまま、ln の標準偏差は設定の値
    #[test]
    fn mean_and_depth() {
        let f = flame();
        let x: Vec<f64> = (0..40000).map(|i| pose(&f, i as f64 * 0.0503, 0.0).scale as f64).collect();
        let (m, _) = stat(&x);
        let (_, s) = stat(&x.iter().map(|v| v.ln()).collect::<Vec<_>>());
        assert!((m - 1.0).abs() < 0.01, "平均 {m}");
        assert!((s - 0.2).abs() < 0.01, "ゆらぎ {s}");
    }

    /// 1 オクターブごとのパワー: 1 Hz までは 1/f（どのオクターブも同じ）、その上は 1/f²（オクターブごとに半分）、10 Hz に山
    #[test]
    fn spectrum() {
        let w = light_waves(&flame());
        let band = |a: f64, b: f64| w.iter().filter(|w| (a..b).contains(&(w.1 / (2.0 * PI)))).map(|w| 0.5 * w.0 * w.0).sum::<f64>();
        assert!((band(0.1, 0.2) / band(0.4, 0.8) - 1.0).abs() < 0.15);
        assert!((band(1.0, 2.0) / band(2.0, 4.0) - 2.0).abs() < 0.4);
        assert!(band(8.0, 12.0) > 5.0 * band(4.0, 8.0));
        assert!((spring_hz(&Flame::default()) - 10.04).abs() < 0.05);
    }

    /// 一定の風のずれは u τ。ゆっくり変わる風でも、ほぼその形になる
    #[test]
    fn drift() {
        let f = flame();
        let h = f.height as f64;
        let tau = (2.0 * h / LIFT).sqrt();
        let air = |t: f64| air_waves(&f, 0).iter().map(|w| w.0 * (w.1 * t + w.2).cos()).sum::<f64>();
        for i in 0..20 {
            let t = 3.7 * i as f64;
            let p = pose(&Flame { flicker: 0.0, ..f }, t, 0.0);
            // 数値積分（台形則）と比べる
            let n = 400;
            let x = (0..=n).map(|k| air(t - tau * k as f64 / n as f64) * if k == 0 || k == n { 0.5 } else { 1.0 }).sum::<f64>() * tau / n as f64;
            assert!(((p.bend[0][0] + p.bend[1][0]) as f64 - x).abs() < 1e-6, "{x}");
        }
    }

    /// 露光時間が長いほど、速いゆらぎが消える
    #[test]
    fn shutter() {
        let f = flame();
        let dev = |s: f64| stat(&(0..20000).map(|i| (pose(&f, i as f64 * 0.0503, s).scale as f64).ln()).collect::<Vec<_>>()).1;
        assert!(dev(0.1) < 0.9 * dev(0.0) && dev(1.0 / 48.0) < dev(0.0));
    }
}
