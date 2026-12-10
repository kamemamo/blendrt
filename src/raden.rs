//! 螺鈿の貝（段階 45）: アラゴナイトの板と有機質の膜が交互に重なった真珠層の反射率の表。
//!
//! 1 周期の厚さ P のうち ORG が有機質、残りがアラゴナイト。アラゴナイトの厚さは 1 枚ごとに対数正規分布（ln の標準偏差 σ）で
//! ばらつく。N 枚重ねたときの反射率を、境目ごとの振幅反射率を下から重ねる式（転送行列と同じ値）で求め、ばらつきの K 通りで平均する。
//! 吸収は数えない（抜けた光は、貝の地と下の漆へ行く）。屈折率は波長によらないとみなすので、反射率は
//!   m = 2 (往復の片道の光路長) / λ（整数 m が m 次の干渉の山）と、膜の中の余弦、σ
//! だけで決まる。この 3 つの表を 1 度だけ作って（`make_table`）`data/raden.bin` に入れてある。

#[cfg(test)]
use rayon::prelude::*;
use std::f64::consts::PI;

/// アラゴナイト（板の面に沿った向き）と、有機質の膜・上の透き漆の屈折率
const N_A: f64 = 1.67;
const N_O: f64 = 1.53;
/// 1 周期のうち有機質の膜の厚さ（25 nm / 357 nm）
const ORG: f64 = 0.07;
/// 重なりの枚数（1 周期 350 nm で厚さ 0.07 mm の薄貝）
const LAYERS: usize = 200;
/// 表の大きさと範囲
pub const N_M: usize = 1024;
pub const N_C: usize = 8;
pub const N_S: usize = 16;
const M_MAX: f64 = 6.0;
const C_MIN: f64 = 0.7;
const S_MIN: f64 = 0.01;
const S_MAX: f64 = 0.2;
/// RGB の表（スペクトルで描かないとき）: 1 周期の厚さ P の数と範囲（nm）
pub const N_P: usize = 128;
pub const P_MIN: f64 = 150.0;
pub const P_MAX: f64 = 650.0;

const TABLE: &[u8] = include_bytes!("data/raden.bin");

/// 1 周期の光路長 / P（c は膜の中の余弦）
fn optical(c: f64) -> f64 {
    let ca = (1.0 - (1.0 - c * c) * (N_O / N_A).powi(2)).sqrt();
    N_A * (1.0 - ORG) * ca + N_O * ORG * c
}

/// 板の厚さの並び（平均 1）で重ねた層の、1 つの m の反射率（s と p の平均）。kp = 2π P / λ
fn stack(thick: &[f64], kp: f64, c: f64) -> f64 {
    let ca = (1.0 - (1.0 - c * c) * (N_O / N_A).powi(2)).sqrt();
    let org = 2.0 * kp * ORG * N_O * c;
    let (os, oc) = org.sin_cos();
    let mut sum = 0.0;
    for p in 0..2 {
        let (yo, ya) = if p == 0 { (N_O * c, N_A * ca) } else { (N_O / c, N_A / ca) };
        // 膜 → 板の境目の振幅反射率 f。板 → 膜は −f
        let f = (yo - ya) / (yo + ya);
        let join = |f: f64, (a, b): (f64, f64)| {
            // (f + q) / (1 + f q)
            let (nr, ni, dr, di) = (f + a, b, 1.0 + f * a, f * b);
            let d = dr * dr + di * di;
            ((nr * dr + ni * di) / d, (ni * dr - nr * di) / d)
        };
        let (mut a, mut b) = (0.0, 0.0);
        for &t in thick {
            // 有機質の膜を往復し、板の下の境目、板の中の往復、板の上の境目
            (a, b) = (a * oc - b * os, a * os + b * oc);
            (a, b) = join(-f, (a, b));
            let (s, co) = (2.0 * kp * (1.0 - ORG) * N_A * ca * t).sin_cos();
            (a, b) = (a * co - b * s, a * s + b * co);
            (a, b) = join(f, (a, b));
        }
        sum += 0.5 * (a * a + b * b);
    }
    sum
}

/// k 通り目の板の厚さの並び
fn thickness(k: u64, sigma: f64) -> Vec<f64> {
    let mut s = k.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5bd1_e995;
    let mut u = || {
        s = s.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = s;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    };
    (0..LAYERS).map(|_| (sigma * (-2.0 * (1.0 - u()).ln()).sqrt() * (2.0 * PI * u()).cos() - 0.5 * sigma * sigma).exp()).collect()
}

/// σ の表の番号（シェーダーに渡す 0〜1）
pub fn sigma_coord(sigma: f32) -> f32 {
    ((sigma as f64 / S_MIN).ln() / (S_MAX / S_MIN).ln()).clamp(0.0, 1.0) as f32
}

/// ばらつきの k 通りで平均した反射率
pub fn reflectance(m: f64, c: f64, sigma: f64, k: u64) -> f64 {
    let kp = PI * m / optical(c);
    (0..k).map(|i| stack(&thickness(i, sigma), kp, c)).sum::<f64>() / k as f64
}

/// 表の格子の値
fn grid(im: usize, ic: usize, is: usize) -> (f64, f64, f64) {
    let t = is as f64 / (N_S - 1) as f64;
    (M_MAX * im as f64 / (N_M - 1) as f64, C_MIN + (1.0 - C_MIN) * ic as f64 / (N_C - 1) as f64, S_MIN * (S_MAX / S_MIN).powf(t))
}

/// 表を作る（σ × 余弦 × m。16 bit の整数）。時間がかかるので、作ったものを入れてある
#[cfg(test)]
fn make_table(k: u64) -> Vec<u8> {
    (0..N_S * N_C * N_M)
        .into_par_iter()
        .flat_map_iter(|i| {
            let (m, c, s) = grid(i % N_M, i / N_M % N_C, i / (N_M * N_C));
            ((reflectance(m, c, s, k).clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes()
        })
        .collect()
}

/// シェーダーの表: 反射率（σ × 余弦 × m）と、RGB（3 × σ × 余弦 × P。D65 の下の線形 sRGB、負は 0）
pub fn table() -> Vec<f32> {
    // 5 nm ごとの和で RGB にする（平らな 1 が (1, 1, 1) になるように割る）
    let (cmf, d65) = (crate::sky::spectral_table("WL_CMF"), crate::sky::spectral_table("WL_D65"));
    let w: Vec<[f64; 3]> = (0..69)
        .map(|i| {
            let d = if i % 2 == 0 { d65[i / 2] } else { 0.5 * (d65[i / 2] + d65[i / 2 + 1]) };
            std::array::from_fn(|k| cmf[3 * i + k] * d * if i == 0 || i == 68 { 0.5 } else { 1.0 })
        })
        .collect();
    let white: [f64; 3] = std::array::from_fn(|k| w.iter().map(|w| w[k]).sum());
    let to_rgb = |f: &dyn Fn(f64) -> f64| -> [f64; 3] {
        let v: Vec<f64> = (0..69).map(|i| f(380.0 + 5.0 * i as f64)).collect();
        std::array::from_fn(|k| (0..69).map(|i| w[i][k] * v[i]).sum::<f64>() / white[k])
    };
    let mut t: Vec<f32> = TABLE.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]]) as f32 / 65535.0).collect();
    let n = t.len();
    t.resize(n + 3 * N_S * N_C * N_P, 0.0);
    for i in 0..N_S * N_C * N_P {
        let (_, c, _) = grid(0, i / N_P % N_C, 0);
        let p = P_MIN + (P_MAX - P_MIN) * (i % N_P) as f64 / (N_P - 1) as f64;
        let row = &t[i / N_P * N_M..(i / N_P + 1) * N_M];
        let f = |lam: f64| {
            let x = (2.0 * optical(c) * p / lam / M_MAX * (N_M - 1) as f64).clamp(0.0, (N_M - 1) as f64);
            let j = (x as usize).min(N_M - 2);
            let a = x - j as f64;
            row[j] as f64 * (1.0 - a) + row[j + 1] as f64 * a
        };
        let v = to_rgb(&f);
        for (k, v) in v.iter().enumerate() {
            t[n + k * N_S * N_C * N_P + i] = v.clamp(0.0, 1.0) as f32;
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 表を作り直す: cargo test --release raden::tests::make -- --ignored
    #[test]
    #[ignore]
    fn make() {
        std::fs::write("src/data/raden.bin", make_table(1024)).unwrap();
    }

    /// 厚さの揃った層の山の高さは、ブラッグ反射の式（tanh² の形）の値
    #[test]
    fn bragg() {
        // 1 周期の振幅の比 ρ: 境目 2 つを、位相が π m になる所で足したもの。垂直では ((1 − X) / (1 + X))²、X は特性行列の固有値
        let c = 1.0;
        let m = 2.0;
        let kp = PI * m / optical(c);
        let (da, d_o) = (kp * N_A * (1.0 - ORG), kp * N_O * ORG);
        // 1 周期の特性行列 [[a, i b], [i g, d]]（行列式 1）を N 回掛ける
        let (sa, ca) = da.sin_cos();
        let (so, co) = d_o.sin_cos();
        let cell = [ca * co - sa * so * N_O / N_A, ca * so / N_O + sa * co / N_A, N_A * sa * co + N_O * ca * so, ca * co - N_A / N_O * sa * so];
        let mut q = [1.0, 0.0, 0.0, 1.0];
        for _ in 0..LAYERS {
            q = [q[0] * cell[0] - q[1] * cell[2], q[0] * cell[1] + q[1] * cell[3], q[2] * cell[0] + q[3] * cell[2], q[3] * cell[3] - q[2] * cell[1]];
        }
        let (n, br, bi, cr, ci) = (N_O, q[0], q[1] * N_O, q[3] * N_O, q[2]);
        let r = ((n * br - cr).powi(2) + (n * bi - ci).powi(2)) / ((n * br + cr).powi(2) + (n * bi + ci).powi(2));
        let v = stack(&[1.0; LAYERS], kp, c);
        assert!((r - v).abs() < 1e-9, "{r} {v}");
        assert!(v > 0.95);
    }

    /// 入れてある表が、その場で計算した値と合う
    #[test]
    fn table_matches() {
        assert_eq!(TABLE.len(), 2 * N_S * N_C * N_M);
        for (im, ic, is) in [(341, 7, 2), (350, 3, 4), (520, 0, 11), (171, 5, 1), (700, 6, 15)] {
            let (m, c, s) = grid(im, ic, is);
            let i = (is * N_C + ic) * N_M + im;
            let t = u16::from_le_bytes([TABLE[2 * i], TABLE[2 * i + 1]]) as f64 / 65535.0;
            let v = reflectance(m, c, s, 1024);
            assert!((t - v).abs() < 2e-5, "{m} {c} {s}: {t} {v}");
        }
    }
}
