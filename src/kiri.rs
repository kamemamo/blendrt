//! 水滴の霧（段階 99）: 水滴が光をどの向きへ散らすかの表。
//!
//! 半径 r の水の球が波長 λ の光を散らす強さを、ミー散乱の級数で向きごとに計算し、水滴の大きさのばらつき（ガンマ分布）で平均する。
//! 近似の式と違って、灯や太陽のすぐまわりの光の輪（光環。回折）、太陽と反対の側の白虹（霧の虹）、影のまわりの輪（光輪）も、
//! 水滴の大きさに応じて、そのまま表に出る。水の吸収は、可視光では小さいので数えない（散乱の割合は 1）。
//!
//! 表は、前（曲がる角 0）を細かくするため、曲がる角 θ = π·(j / NT)² の点に置く。並びは
//!   色ごとの位相関数 NL 波長 × (NT + 1) | 波長で平均した位相関数（升の中で一定）NT |
//!   それを立体角で積んだ累積 NT + 1 | 角度 θ で積んだ累積 NT + 1（灯のまわりの、視線の上の点を選ぶのに使う）|
//!   前へ散る山を切った、波長で平均した位相関数と 2 つの累積（段階 102。上の 3 つと同じ並び）

use rayon::prelude::*;
use std::f64::consts::PI;
use std::sync::Mutex;

/// 波長の数（400〜700 nm を等間隔に）
pub const NL: usize = 16;
/// 曲がる角の升の数
pub const NT: usize = 1024;

/// 水の屈折率（λ は nm。400 nm で 1.344、550 nm で 1.335、700 nm で 1.331）
pub fn water_n(lam: f64) -> f64 {
    1.3244 + 3090.0 / (lam * lam)
}

/// i 番目の波長（nm）
pub fn lam_of(i: usize) -> f64 {
    400.0 + 300.0 * i as f64 / (NL - 1) as f64
}

/// 升の境の曲がる角
fn theta(j: usize) -> f64 {
    PI * (j as f64 / NT as f64).powi(2)
}

/// 吸収のない球のミー散乱の係数 a_n, b_n（実部, 虚部）。x = 2πr/λ、m 屈折率の比。Bohren・Huffman の BHMIE と同じ漸化式
fn coeffs(x: f64, m: f64) -> Vec<[f64; 4]> {
    let stop = (x + 4.0 * x.cbrt() + 2.0).ceil() as usize;
    let mx = m * x;
    let nmx = stop.max(mx.ceil() as usize) + 16;
    // 対数微分 D_n(mx) は、上から下への漸化式で求める
    let mut d = vec![0.0; nmx + 1];
    for n in (1..=nmx).rev() {
        let k = n as f64 / mx;
        d[n - 1] = k - 1.0 / (d[n] + k);
    }
    let (mut p0, mut p1) = (x.cos(), x.sin());
    let (mut c0, mut c1) = (-x.sin(), x.cos());
    let mut out = Vec::with_capacity(stop);
    for n in 1..=stop {
        let f = n as f64;
        let p = (2.0 * f - 1.0) * p1 / x - p0;
        let c = (2.0 * f - 1.0) * c1 / x - c0;
        // ξ = ψ − iχ。a = u / (u − i v) の形になる
        let ab = |t: f64| {
            let (u, v) = (t * p - p1, t * c - c1);
            let q = u * u + v * v;
            [u * u / q, u * v / q]
        };
        let a = ab(d[n] / m + f / x);
        let b = ab(d[n] * m + f / x);
        out.push([a[0], a[1], b[0], b[1]]);
        (p0, p1, c0, c1) = (p1, p, c1, c);
    }
    out
}

#[cfg(test)]
/// 消散の効率 Q（吸収がないので散乱と同じ）と、位相関数の g
fn q_g(x: f64, m: f64) -> (f64, f64) {
    let c = coeffs(x, m);
    let (mut q, mut g) = (0.0, 0.0);
    for (i, k) in c.iter().enumerate() {
        let n = (i + 1) as f64;
        q += (2.0 * n + 1.0) * (k[0] + k[2]);
        g += (2.0 * n + 1.0) / (n * (n + 1.0)) * (k[0] * k[2] + k[1] * k[3]);
        if let Some(l) = c.get(i + 1) {
            g += n * (n + 2.0) / (n + 1.0) * (k[0] * l[0] + k[1] * l[1] + k[2] * l[2] + k[3] * l[3]);
        }
    }
    (2.0 / (x * x) * q, 4.0 / (x * x) * g / (2.0 / (x * x) * q))
}

/// 向き cos θ = mu への散乱の強さ |S1|² + |S2|²
fn intensity(c: &[[f64; 4]], mu: f64) -> f64 {
    let (mut pi0, mut pi1) = (0.0, 1.0);
    let mut s = [0.0; 4];
    for (i, k) in c.iter().enumerate() {
        let n = (i + 1) as f64;
        let tau = n * mu * pi1 - (n + 1.0) * pi0;
        let f = (2.0 * n + 1.0) / (n * (n + 1.0));
        s[0] += f * (k[0] * pi1 + k[2] * tau);
        s[1] += f * (k[1] * pi1 + k[3] * tau);
        s[2] += f * (k[0] * tau + k[2] * pi1);
        s[3] += f * (k[1] * tau + k[3] * pi1);
        let p = ((2.0 * n + 1.0) * mu * pi1 - (n + 1.0) * pi0) / n;
        (pi0, pi1) = (pi1, p);
    }
    s.iter().map(|v| v * v).sum()
}

/// 表と、波長で平均した位相関数の g と、前へ散る山を切った後に残る割合。size は水滴の有効直径（µm）、spread は大きさのばらつき（有効分散。0.02〜0.3）
fn build(size: f64, spread: f64) -> (Vec<f32>, f32, f32) {
    let re = 0.5 * size;
    let v = spread.clamp(0.01, 0.4);
    // 大きさの分布（Hansen のガンマ分布）: n(r) ∝ r^((1 − 3v)/v)·exp(−r/(re·v))。中央の値で割って、桁あふれを防ぐ
    let rmax = re * (1.0 + 7.0 * v.sqrt());
    const NR: usize = 320;
    let rs: Vec<(f64, f64)> = (0..NR)
        .map(|i| {
            let r = rmax * (i as f64 + 0.5) / NR as f64;
            let y = r / re;
            (r, ((1.0 - 3.0 * v) / v * y.ln() - (y - 1.0) / v).exp())
        })
        .filter(|a| a.1 > 1e-7)
        .collect();
    let jobs: Vec<(usize, f64, f64)> = (0..NL).flat_map(|l| rs.iter().map(move |&(r, w)| (l, r, w))).collect();
    let hg = std::env::var("BLENDRT_KIRI_HG").ok().and_then(|s| s.parse::<f64>().ok()); // 検証用: ミー散乱の代わりに HG
    let sums = jobs
        .par_iter()
        .fold(
            || vec![0.0f64; NL * (NT + 1)],
            |mut acc, &(l, r, w)| {
                if hg.is_some() {
                    return acc;
                }
                let lam = lam_of(l);
                let c = coeffs(2.0 * PI * r * 1000.0 / lam, water_n(lam));
                for (j, a) in acc[l * (NT + 1)..(l + 1) * (NT + 1)].iter_mut().enumerate() {
                    *a += w * intensity(&c, theta(j).cos());
                }
                acc
            },
        )
        .reduce(
            || vec![0.0f64; NL * (NT + 1)],
            |mut a, b| {
                a.iter_mut().zip(&b).for_each(|(x, y)| *x += y);
                a
            },
        );
    let mut col = sums;
    if let Some(g) = hg {
        for (i, a) in col.iter_mut().enumerate() {
            *a = (1.0 - g * g) / (1.0 + g * g - 2.0 * g * theta(i % (NT + 1)).cos()).powf(1.5);
        }
    }
    // 升の中は √θ で直線につなぐ。立体角で積んで 1 になるように割り、升ごとの確率を波長で平均する
    let mut prob = vec![0.0f64; NT];
    for t in col.chunks_mut(NT + 1) {
        const SUB: usize = 8;
        let mut bins = vec![0.0f64; NT];
        for (j, b) in bins.iter_mut().enumerate() {
            for s in 0..SUB {
                let a = |s: usize| PI * ((j as f64 + s as f64 / SUB as f64) / NT as f64).powi(2);
                let f = (s as f64 + 0.5) / SUB as f64;
                let (sa, sb) = ((0.5 * a(s)).sin(), (0.5 * a(s + 1)).sin());
                *b += (t[j] * (1.0 - f) + t[j + 1] * f) * 4.0 * PI * (sb * sb - sa * sa);
            }
        }
        let n: f64 = bins.iter().sum();
        t.iter_mut().for_each(|x| *x /= n);
        prob.iter_mut().zip(&bins).for_each(|(p, b)| *p += b / n / NL as f64);
    }
    let gray: Vec<f64> = (0..NT)
        .map(|j| {
            let (sa, sb) = ((0.5 * theta(j)).sin(), (0.5 * theta(j + 1)).sin());
            prob[j] / (4.0 * PI * (sb * sb - sa * sa))
        })
        .collect();
    let cum = |w: Vec<f64>| {
        let n: f64 = w.iter().sum();
        let mut s = 0.0;
        let mut o = vec![0.0f32];
        o.extend(w.iter().map(|x| {
            s += x;
            (s / n) as f32
        }));
        o[NT] = 1.0;
        o
    };
    let g: f64 = (0..NT).map(|j| prob[j] * 0.5 * (theta(j).cos() + theta(j + 1).cos())).sum();
    let mut out: Vec<f32> = col.iter().map(|&x| x as f32).collect();
    out.extend(gray.iter().map(|&x| x as f32));
    out.extend(cum(prob.clone()));
    let cdt = |g: &[f64]| cum((0..NT).map(|j| g[j] * (theta(j + 1) - theta(j))).collect());
    out.extend(cdt(&gray));
    // 前へ散る山を切った表（段階 102）。山は回折の光で、幅は水滴の大きさに反比例する（15 µm で 4° まで）
    let jc = (((60.0 / size).clamp(1.0, 15.0) / 180.0).sqrt() * NT as f64) as usize;
    let om = |j: usize| 4.0 * PI * ((0.5 * theta(j + 1)).sin().powi(2) - (0.5 * theta(j)).sin().powi(2));
    let cut: Vec<f64> = (0..NT).map(|j| if j < jc { gray[j].min(gray[jc]) } else { gray[j] }).collect();
    let keep: f64 = (0..NT).map(|j| cut[j] * om(j)).sum();
    let cut: Vec<f64> = cut.iter().map(|x| x / keep).collect();
    out.extend(cut.iter().map(|&x| x as f32));
    out.extend(cum((0..NT).map(|j| cut[j] * om(j)).collect()));
    out.extend(cdt(&cut));
    (out, g as f32, keep as f32)
}

/// 表（同じ大きさなら使い回す）と g と、山を切った後に残る割合
pub fn table(size: f32, spread: f32) -> (std::sync::Arc<Vec<f32>>, f32, f32) {
    type Made = Option<([u32; 2], std::sync::Arc<Vec<f32>>, f32, f32)>;
    static MADE: Mutex<Made> = Mutex::new(None);
    let key = [size.to_bits(), spread.to_bits()];
    let mut m = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((k, t, g, q)) = m.as_ref()
        && *k == key
    {
        return (t.clone(), *g, *q);
    }
    let (t, g, q) = build(size as f64, spread as f64);
    let t = std::sync::Arc::new(t);
    *m = Some((key, t.clone(), g, q));
    (t, g, q)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wiscombe（1979）の MIEV の表の値（m = 1.5。x = 10 で Q 2.8820・g 0.742913、x = 100 で Q 2.0944・g 0.818246）
    #[test]
    fn mie_table() {
        for (x, q, g) in [(10.0, 2.8820, 0.742913), (100.0, 2.0944, 0.818246)] {
            let (a, b) = q_g(x, 1.5);
            assert!((a - q).abs() < 1e-4 && (b - g).abs() < 1e-5, "x {x}: Q {a} g {b}");
        }
    }

    /// 向きごとの強さを積んだ Q・g と、級数の Q・g が合う
    #[test]
    fn intensity_sum() {
        let (x, m) = (40.0, 1.335);
        let c = coeffs(x, m);
        let n = 20000;
        let (mut s, mut sg) = (0.0, 0.0);
        for i in 0..n {
            let mu = -1.0 + 2.0 * (i as f64 + 0.5) / n as f64;
            let v = intensity(&c, mu) * 2.0 / n as f64;
            s += v;
            sg += v * mu;
        }
        let (q, g) = q_g(x, m);
        assert!((s / (x * x) / q - 1.0).abs() < 1e-3 && (sg / s - g).abs() < 1e-3, "{} {q} / {} {g}", s / (x * x), sg / s);
    }

    /// 表: 累積は増えていき、白虹（直径 20 µm の水滴で、太陽と反対の点から 35〜42°）が山になる
    #[test]
    fn fogbow() {
        let (t, g, keep) = build(20.0, 0.05);
        assert!(g > 0.8 && g < 0.9, "g {g}");
        let gray = &t[NL * (NT + 1)..][..NT];
        let at = |deg: f64| gray[((deg / 180.0).sqrt() * NT as f64) as usize];
        assert!(at(141.0) > 1.5 * at(120.0) && at(141.0) > 1.2 * at(155.0), "{} {} {}", at(120.0), at(141.0), at(155.0));
        // 前へ散る山を切った表（段階 102）も、同じ並びで続く
        let set = 3 * NT + 2;
        assert_eq!(t.len(), NL * (NT + 1) + 2 * set);
        for s in t[NL * (NT + 1)..].chunks(set) {
            for c in s[NT..].chunks(NT + 1) {
                assert!(c.windows(2).all(|w| w[1] >= w[0]) && c[0] == 0.0 && c[NT] == 1.0);
            }
        }
        // 山は散る光の 3〜5 割。切った後は、真正面がゆるやかになり、山の外は残った割合で割っただけになる
        assert!(keep > 0.5 && keep < 0.7, "keep {keep}");
        let cut = &t[NL * (NT + 1) + set..][..NT];
        assert!(cut[0] < 0.05 * gray[0] && (cut[NT / 2] * keep / gray[NT / 2] - 1.0).abs() < 1e-4);
    }
}
