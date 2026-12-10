//! 唐紙の雲母（段階 38）: 雲母の薄片が重なった層の、向きごとの反射率の表と、桐紋の表。
//!
//! 層は、傾きがガウス分布（1 方向の標準偏差 σ）の薄い板が、でたらめな高さに重なったものとみなす。重なり τ は、真上から見た
//! 薄片の面積の和 / 紙の面積。板は吸わないので、当たった光は割合 F（板の表と裏で行き来した光も足した反射率）で反射し、
//! 残りは向きを変えずに抜ける。シェーダーの `mica_*` と同じ式で、ここでは反射の和（アルベド）だけを求めて表にする。

use rayon::prelude::*;
use std::f64::consts::PI;

/// 白雲母の屈折率（湿式で挽いた白雲母の顔料の平均の値）
const IOR: f64 = 1.58;
/// 表の大きさ: √cosθ × τ / (τ + 4) × log σ
pub const N_MU: usize = 32;
pub const N_TAU: usize = 16;
pub const N_SIGMA: usize = 16;
/// 表に入れる τ と σ の範囲
pub const TAU_MAX: f64 = 16.0;
pub const SIGMA_MIN: f64 = 0.02;
pub const SIGMA_MAX: f64 = 0.5;
/// 桐紋（縁までの符号つきの距離）の 1 辺
pub const KIRI_N: usize = 512;
/// 桐紋の表（`tools/karakami_pattern.py` で作る）
const KIRI: &[u8] = include_bytes!("data/kiri.png");

/// 薄い板の反射率（偏りのない光。表と裏で何度も行き来した光の強さを足したもの。厚さがばらばらなので干渉は平均する）
pub fn slab(c: f64) -> f64 {
    let c = c.abs().clamp(1e-6, 1.0);
    let ct = (1.0 - (1.0 - c * c) / (IOR * IOR)).sqrt();
    let rs = ((c - IOR * ct) / (c + IOR * ct)).powi(2);
    let rp = ((IOR * c - ct) / (IOR * c + ct)).powi(2);
    rs / (1.0 + rs) + rp / (1.0 + rp)
}

/// 向き（層の法線との余弦）から見た薄片の面積の和 / 真上から見たもの（1 + 2Λ。Beckmann 分布の Smith の式の有理式の近似）
pub fn area(mu: f64, sigma: f64) -> f64 {
    let a = mu / (std::f64::consts::SQRT_2 * sigma * (1.0 - mu * mu).max(1e-12).sqrt());
    if a >= 1.6 { 1.0 } else { 1.0 + 2.0 * (1.0 - 1.259 * a + 0.396 * a * a) / (3.535 * a + 2.181 * a * a) }
}

/// 1 回の反射と、3 回以上の反射の割合（平らな板の層: 全体は x / (1 + x)、1 回は (1 − e^(−2x)) / 2）
fn orders(x: f64) -> (f64, f64) {
    let one = -0.5 * (-2.0 * x).exp_m1();
    (one, (x / (1.0 + x) - one).max(0.0))
}

/// 標準正規分布の分位点（二分法。表を作るときだけ使う）
pub fn quantile(p: f64) -> f64 {
    let cdf = |x: f64| {
        // 台形則（0 から x まで）
        let n = 200;
        let h = x / n as f64;
        let g = |t: f64| (-0.5 * t * t).exp() / (2.0 * PI).sqrt();
        0.5 + h * (0.5 * (g(0.0) + g(x)) + (1..n).map(|i| g(i as f64 * h)).sum::<f64>())
    };
    let (mut a, mut b) = (-6.0, 6.0);
    for _ in 0..50 {
        let m = 0.5 * (a + b);
        if cdf(m) < p { a = m } else { b = m }
    }
    0.5 * (a + b)
}

/// 層の反射の和。q は正規分布の分位点（傾きの積分の点）
fn albedo(mu: f64, tau: f64, sigma: f64, q: &[f64]) -> f64 {
    let wo = [(1.0 - mu * mu).max(0.0).sqrt(), 0.0, mu];
    let ao = area(mu, sigma);
    let mut sum = 0.0;
    for (k, s) in [sigma, sigma * 3f64.sqrt()].into_iter().enumerate() {
        for &x in q {
            for &y in q {
                // 傾き (x, y) s の半ベクトル。dωi = 4 (h·o) dωh、D hz dωh = 傾きの密度
                let (hx, hy) = (-x * s, -y * s);
                let l = (hx * hx + hy * hy + 1.0).sqrt();
                let h = [hx / l, hy / l, 1.0 / l];
                let c = wo[0] * h[0] + wo[2] * h[2];
                let mi = 2.0 * c * h[2] - wo[2];
                if c <= 0.0 || mi <= 0.0 {
                    continue;
                }
                let a = 0.5 * (ao + area(mi, sigma));
                let o = orders(tau * a * slab(c));
                sum += (if k == 0 { o.0 } else { o.1 }) * c / (a * mu * h[2]);
            }
        }
    }
    (sum / (q.len() * q.len()) as f64).min(1.0)
}

/// シェーダーの表の後ろに足す値: [反射の和 σ × τ × √cosθ][その余弦の平均 σ × τ][桐紋 512²（mm でなく紋の幅の半分を 1 とした距離）]
pub fn table() -> Vec<f32> {
    let n = 32;
    let q: Vec<f64> = (0..n).map(|i| quantile((i as f64 + 0.5) / n as f64)).collect();
    let rows: Vec<(Vec<f32>, f32)> = (0..N_SIGMA * N_TAU)
        .into_par_iter()
        .map(|k| {
            let (i, j) = (k / N_TAU, k % N_TAU);
            let sigma = SIGMA_MIN * (SIGMA_MAX / SIGMA_MIN).powf(i as f64 / (N_SIGMA - 1) as f64);
            let t = j as f64 / (N_TAU - 1) as f64 * TAU_MAX / (TAU_MAX + 4.0);
            let tau = 4.0 * t / (1.0 - t);
            let e: Vec<f64> = (0..N_MU).map(|m| albedo((m as f64 / (N_MU - 1) as f64).powi(2).max(1e-4), tau, sigma, &q)).collect();
            // 2 ∫ E μ dμ（μ = u²、表の間は u で直線）
            let m = 16 * (N_MU - 1);
            let avg = (0..m)
                .map(|s| {
                    let u = (s as f64 + 0.5) / m as f64;
                    let x = u * (N_MU - 1) as f64;
                    let a = x as usize;
                    (e[a] + (e[a + 1] - e[a]) * (x - a as f64)) * 4.0 * u * u * u / m as f64
                })
                .sum::<f64>();
            (e.iter().map(|&v| v as f32).collect(), avg as f32)
        })
        .collect();
    let mut out: Vec<f32> = rows.iter().flat_map(|r| r.0.iter().copied()).collect();
    out.extend(rows.iter().map(|r| r.1));
    let im = image::load_from_memory(KIRI).expect("桐紋").to_luma8();
    out.extend(im.as_raw().iter().map(|&v| (v as f32 - 127.5) / 127.5 * 0.06));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 薄片の層を光線でたどったモンテカルロ（段階 38 の検証の Python）の値と、正面寄りで合う
    #[test]
    fn layer_albedo() {
        let q: Vec<f64> = (0..48).map(|i| quantile((i as f64 + 0.5) / 48.0)).collect();
        assert!((slab(1.0) - 0.0963).abs() < 2e-4);
        for (sigma, tau, deg, mc, tol) in [
            (0.05, 1.0, 0.0f64, 0.0880, 0.01),
            (0.05, 4.0, 40.0, 0.2966, 0.01),
            (0.15, 4.0, 0.0, 0.2763, 0.015),
            (0.15, 4.0, 40.0, 0.2991, 0.02),
            (0.15, 12.0, 40.0, 0.5587, 0.02),
            (0.30, 4.0, 40.0, 0.2952, 0.04),
        ] {
            let e = albedo(deg.to_radians().cos(), tau, sigma, &q);
            assert!((e / mc - 1.0).abs() < tol, "{sigma} {tau} {deg}: {e} {mc}");
        }
    }

    #[test]
    fn table_shape() {
        let t = table();
        assert_eq!(t.len(), N_MU * N_TAU * N_SIGMA + N_TAU * N_SIGMA + KIRI_N * KIRI_N);
        assert!(t[..N_MU * N_TAU * N_SIGMA].iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(t[..N_MU].iter().all(|&v| v == 0.0));
    }
}
