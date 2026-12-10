//! 雨の波紋（段階 42）: 水たまりや池に落ちた雨粒の輪の波を、線形の表面張力・重力波で計算し、水面の傾きのタイルにする。
//!
//! 雨粒（質量 m、速さ v）は、水面の 1 点に下向きの運動量 m v を一瞬で渡すとみなす（Le Méhauté 1988 の理論と同じく、波の高さは
//! 運動量に比例する）。深さ h の水の波数 k の成分は
//!   η̂(k, t) = −(m v / ρ) k tanh(kh) sin(ωt) / ω · e^{−2νk²t} · e^{−k²a²/2},   ω² = (g k + σ k³ / ρ) tanh(kh)
//! で、a は運動量が渡る広さ（雨粒の半径）。高さと傾きは、これのハンケル変換で求める。
use rayon::prelude::*;
use std::f64::consts::PI;

/// タイルの 1 辺の画素数と長さ（m）。シェーダーの NURE_N と同じ
pub const N: usize = 1024;
pub const SIZE: f64 = 1.28;
/// 雨粒が落ちる時刻の刻み（秒）と、波を追う長さ（刻みの数）
const DT: f64 = 1.0 / 50.0;
const AGES: usize = 150;
/// 動径の刻みの数と範囲（m）。タイルの半分を超えた波は数えない
const NR: usize = 1280;
const RMAX: f64 = SIZE / 2.0;
/// 20 ℃ の水: 重力, 表面張力 / 密度, 動粘性係数
const G: f64 = 9.81;
const ST: f64 = 0.0728 / 998.2;
const NU: f64 = 1.004e-6;
/// 水の深さ（m）。波長が 6 cm より短い波（輪の大部分）には効かない
const DEPTH: f64 = 0.02;

/// 雨（アドオンの設定）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rain {
    /// 雨の強さ（mm/h）
    pub rate: f32,
    /// 雨粒の直径（mm）
    pub drop: f32,
    /// 落ちる高さ（m。0 = 空から。終端速度になる）
    pub height: f32,
    /// 時刻（秒。フレームから）
    pub time: f32,
}

impl Default for Rain {
    fn default() -> Self {
        Rain { rate: 1.0, drop: 2.0, height: 0.0, time: 0.0 }
    }
}

/// 雨粒の終端速度（m/s。d は mm。Atlas ほか 1973 が Gunn & Kinzer 1949 の測定に合わせた式）
pub fn terminal(d: f64) -> f64 {
    (9.65 - 10.3 * (-0.6 * d).exp()).max(0.2)
}

impl Rain {
    /// 水面に当たる速さ（m/s）。高さが決まっていれば、速さの 2 乗に比例する抵抗で落ちた速さ
    pub fn speed(&self) -> f64 {
        let vt = terminal(self.drop as f64);
        if self.height <= 0.0 { vt } else { vt * (1.0 - (-2.0 * G * self.height as f64 / (vt * vt)).exp()).sqrt() }
    }

    /// 1 m² に 1 秒あたり落ちる粒の数（直径は 0.7〜1.3 倍にばらつくので、体積の平均は 1.09 倍）
    pub fn count(&self) -> f64 {
        let d = self.drop as f64 * 1e-3;
        self.rate as f64 * 1e-3 / 3600.0 / (PI / 6.0 * d * d * d * 1.09)
    }

    /// 運動量 / 密度（m⁴/s）
    fn impulse(&self) -> f64 {
        let d = self.drop as f64 * 1e-3;
        PI / 6.0 * d * d * d * self.speed()
    }
}

/// ベッセル関数 J0・J1（Abramowitz & Stegun 9.4 の多項式。誤差は 1e-7 ほど）
fn bessel(x: f64) -> (f64, f64) {
    if x < 3.0 {
        let t = (x / 3.0) * (x / 3.0);
        let j0 = 1.0 + t * (-2.2499997 + t * (1.2656208 + t * (-0.3163866 + t * (0.0444479 + t * (-0.0039444 + t * 0.0002100)))));
        let j1 = x * (0.5 + t * (-0.56249985 + t * (0.21093573 + t * (-0.03954289 + t * (0.00443319 + t * (-0.00031761 + t * 0.00001109))))));
        (j0, j1)
    } else {
        let t = 3.0 / x;
        let f0 = 0.79788456 + t * (-0.00000077 + t * (-0.00552740 + t * (-0.00009512 + t * (0.00137237 + t * (-0.00072805 + t * 0.00013558)))));
        let p0 = x - 0.78539816 + t * (-0.04166397 + t * (-0.00003954 + t * (0.00262573 + t * (-0.00054125 + t * (-0.00029333 + t * 0.00013558)))));
        let f1 = 0.79788456 + t * (0.00000156 + t * (0.01659667 + t * (0.00017105 + t * (-0.00249511 + t * (0.00113653 - t * 0.00020033)))));
        let p1 = x - 2.35619449 + t * (0.12499612 + t * (0.00005650 + t * (-0.00637879 + t * (0.00074348 + t * (0.00079824 - t * 0.00029166)))));
        let s = 1.0 / x.sqrt();
        (s * f0 * p0.cos(), s * f1 * p1.cos())
    }
}

/// 角振動数（rad/s）
pub fn omega(k: f64) -> f64 {
    ((G * k + ST * k * k * k) * (k * DEPTH).tanh()).sqrt()
}

/// 落ちてから t 秒後の、中心から r の水面の高さ（m）と、外向きの傾き。imp は運動量 / 密度、a は運動量が渡る広さ（m）
pub fn ring(imp: f64, a: f64, t: f64, r: f64) -> (f64, f64) {
    // 粘性か広さで消える波数まで。1 周期あたり十分な点で台形則
    let kmax = (36.0 / (a * a + 4.0 * NU * t)).sqrt();
    let dk = (0.25 / (r + 0.35 * t + 0.02)).min(4.0);
    let n = (kmax / dk).ceil() as usize;
    let (mut h, mut s) = (0.0, 0.0);
    for i in 1..=n {
        let k = i as f64 * dk;
        let w = omega(k);
        let e = -imp * k * (k * DEPTH).tanh() * (w * t).sin() / w * (-2.0 * NU * k * k * t - 0.5 * k * k * a * a).exp();
        let (j0, j1) = bessel(k * r);
        h += e * k * j0;
        s -= e * k * k * j1;
    }
    (h * dk / (2.0 * PI), s * dk / (2.0 * PI))
}

fn hash(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

/// 雨粒: 位置（タイルの中。m）, 落ちてからの刻みの番号, 運動量の倍率
fn drops(r: &Rain) -> (Vec<(f64, f64, usize, f64)>, f64) {
    let now = r.time as f64 / DT;
    let b0 = now.floor();
    // シェーダーは向きを変えた 2 枚を重ねるので、1 枚には半分の数を入れる
    let mean = 0.5 * r.count() * SIZE * SIZE * DT;
    let mut out = Vec::new();
    for j in 0..AGES {
        let b = (b0 as i64 - j as i64) as u64;
        let mut s = hash(b.wrapping_mul(0x9e3779b97f4a7c15) ^ 0x616d65);
        let mut rnd = || {
            s = hash(s.wrapping_add(0x9e3779b97f4a7c15));
            (s >> 11) as f64 / (1u64 << 53) as f64
        };
        // ポアソン分布の数（指数分布の間隔を足す）
        let mut acc = -(1.0 - rnd()).ln();
        while acc < mean {
            let (x, y, d) = (rnd() * SIZE, rnd() * SIZE, 0.7 + 0.6 * rnd());
            out.push((x, y, j, d * d * d));
            acc -= (1.0 - rnd()).ln();
        }
    }
    (out, (now - b0) * DT)
}

/// シェーダーの表: [タイルの 1 辺（m。0 = 波紋なし）, 0, 0, 0] と、N × N の傾き（∂η/∂x, ∂η/∂y）
pub fn table(r: Option<Rain>) -> Vec<f32> {
    let Some(r) = r.filter(|r| r.rate > 0.0 && r.drop > 0.0) else { return vec![0.0; 4] };
    let (dr, frac) = drops(&r);
    let (imp, a) = (r.impulse(), r.drop as f64 * 0.5e-3);
    let mut used = vec![false; AGES];
    dr.iter().for_each(|d| used[d.2] = true);
    // 経過時間ごとの、外向きの傾きの動径の表。外の端でなめらかに 0 にする
    let prof: Vec<Vec<f32>> = (0..AGES)
        .into_par_iter()
        .map(|j| {
            if !used[j] {
                return Vec::new();
            }
            let t = j as f64 * DT + frac;
            (0..=NR)
                .map(|i| {
                    let x = i as f64 / NR as f64;
                    let edge = ((1.0 - x) / 0.15).min(1.0);
                    (ring(imp, a, t, x * RMAX).1 * edge * edge * (3.0 - 2.0 * edge)) as f32
                })
                .collect()
        })
        .collect();
    let px = SIZE / N as f64;
    let mut out = vec![0.0f32; 4 + 2 * N * N];
    out[0] = SIZE as f32;
    out[4..].par_chunks_mut(2 * N).enumerate().for_each(|(iy, row)| {
        for &(x, y, j, m) in &dr {
            let mut dy = iy as f64 * px - y;
            dy -= SIZE * (dy / SIZE).round();
            let half = (RMAX * RMAX - dy * dy).max(0.0).sqrt();
            let (i0, i1) = (((x - half) / px).ceil() as i64, ((x + half) / px).floor() as i64);
            let p = &prof[j];
            for ix in i0..=i1 {
                let dx = ix as f64 * px - x;
                let d = (dx * dx + dy * dy).sqrt();
                let f = d / RMAX * NR as f64;
                let i = (f as usize).min(NR - 1);
                let s = (p[i] + (p[i + 1] - p[i]) * (f - i as f64) as f32) * m as f32 / d.max(1e-9) as f32;
                let q = ix.rem_euclid(N as i64) as usize;
                row[2 * q] += s * dx as f32;
                row[2 * q + 1] += s * dy as f32;
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 落ちた直後の高さは、衝撃の式 ∂η/∂t(t=0) = −(m v/ρ) ∫ k² tanh(kh) e^{−k²a²/2} J0 dk / 2π（深い水なら中心で
    /// −(m v/ρ) √(π/2) / (2π a³)）に合う。傾きは高さの微分に合う
    #[test]
    fn ring_start_and_slope() {
        let (imp, a) = (5e-8, 1e-3);
        let t = 1e-5;
        let v = ring(imp, a, t, 0.0).0 / t;
        let e = -imp * (PI / 2.0).sqrt() / (2.0 * PI * a * a * a);
        assert!((v / e - 1.0).abs() < 0.01, "{v} {e}");
        for (t, r) in [(0.1, 0.03), (0.4, 0.1), (1.0, 0.25)] {
            let d = 1e-5;
            let n = (ring(imp, a, t, r + d).0 - ring(imp, a, t, r - d).0) / (2.0 * d);
            let s = ring(imp, a, t, r).1;
            assert!((n - s).abs() < 2e-3 * s.abs().max(1e-6), "{t} {r}: {n} {s}");
        }
    }

    /// 位相速度の最小（深い水で 23.1 cm/s・波長 1.7 cm）
    #[test]
    fn slowest_wave() {
        let (mut c, mut l) = (1e9, 0.0);
        for i in 100..2000 {
            let k = i as f64;
            if omega(k) / k < c {
                (c, l) = (omega(k) / k, 2.0 * PI / k);
            }
        }
        assert!((c - 0.231).abs() < 0.002 && (l - 0.0171).abs() < 0.0005, "{c} {l}");
    }
}
