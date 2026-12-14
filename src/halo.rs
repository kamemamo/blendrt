//! ハロ（段階 78）: 氷の結晶の中を通る光が、どの向きへ曲がるかの表。
//!
//! - 向きのばらばらな結晶: 六角柱（差し渡し d、長さ d）に、あらゆる向きから光を当て、面で屈折・反射する光線を追って
//!   （反射か屈折かはフレネルの式の確率で選ぶ）、出た光の曲がる角 θ の分布を波長ごとに数える。最初の面で外へ返す光
//!   （細氷のきらめき、段階 76）は数えない。60° の角を挟む側面を抜ける光が 22° のハロ、側面と底面（90°）を抜ける光が 46° のハロになる。
//! - 水平にそろった板: 側面は縦なので、光の向きの高さは変わらず（板が少し傾く分だけ散る）、方位だけが曲がる。横の向きの曲がり方は、
//!   屈折率をブラベの屈折率 n' = √(n² − sin²e) / cos e（e は光の高さ）にした平面の六角形で決まる。平面の六角形に光を当て、
//!   出た光の方位のずれ Δφ の分布を n' ごとに数える。22° の近くのものが幻月（月のかさの左右の明るい点）、
//!   側面で外へ返す光と、側面の中で返る光は、光源と同じ高さの白い輪（幻日環）になる。底面を抜ける光（環天頂アーク）は、まだ数えない。
//!
//! 表はどちらも、結晶に当たった光 1 あたりの、角度あたりの割合。曲がる角が 2° より小さい光（向かい合う面を抜けて、ほとんど
//! 曲がらない光）は、散らないものとして 0 にする。

use rayon::prelude::*;
use std::f64::consts::PI;
use std::sync::OnceLock;

/// 波長の数（400〜700 nm を等間隔に）
pub const NL: usize = 8;
/// 曲がる角の升の数（0〜180° を 0.25° ずつ）
pub const NT: usize = 720;
/// 板の表の、ブラベの屈折率の行の数（1.30〜2.30 を 0.004 ずつ）
pub const NP: usize = 251;
pub const NP_LO: f64 = 1.30;
pub const NP_STEP: f64 = 0.004;
/// 板の表の、方位のずれの升の数（0〜180° を 0.25° ずつ）
pub const NA: usize = 720;
/// 曲がる角がこれより小さい光は数えない（rad）
const MIN_DEV: f64 = 2.0 * PI / 180.0;

/// 氷の屈折率（λ は nm）。Warren の測定値（400 nm 1.3194、550 nm 1.3110、650 nm 1.3083）に合わせたコーシーの式
pub fn ice_n(lam: f64) -> f64 {
    1.3015 + 2859.0 / (lam * lam)
}

/// i 番目の波長（nm）
pub fn lam_of(i: usize) -> f64 {
    400.0 + 300.0 * i as f64 / (NL - 1) as f64
}

/// 表（シェーダーの halo_tab）: [向きのばらばらな結晶 NL × NT（立体角あたり、1/sr）][板 NP × NA（方位のずれあたり、1/rad）]
pub fn table() -> &'static [f32] {
    static T: OnceLock<Vec<f32>> = OnceLock::new();
    T.get_or_init(|| {
        let mut v = random_table();
        v.extend(plate_table());
        v
    })
}

/// 表の中で、向きのばらばらな結晶の値のいちばん大きいもの（きらめきの数の上限に使う）
pub fn random_max() -> f32 {
    table()[..NL * NT].iter().copied().fold(0.0, f32::max)
}

// --- 乱数（PCG） ---
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        let mut r = Rng(seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407));
        r.next();
        r
    }
    fn next(&mut self) -> u32 {
        let old = self.0;
        self.0 = old.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let x = (((old >> 18) ^ old) >> 27) as u32;
        x.rotate_right((old >> 59) as u32)
    }
    fn f(&mut self) -> f64 {
        self.next() as f64 * (1.0 / 4294967296.0)
    }
}

type V = [f64; 3];
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn add(a: V, b: V, s: f64) -> V {
    [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s]
}

/// 光の入る側の屈折率 / 出る側の屈折率 が eta、入射角の cos が ci のときの反射率（偏っていない光）。全反射なら 1
fn fresnel(ci: f64, eta: f64) -> f64 {
    let s2 = eta * eta * (1.0 - ci * ci);
    if s2 >= 1.0 {
        return 1.0;
    }
    let ct = (1.0 - s2).sqrt();
    let rs = (eta * ci - ct) / (eta * ci + ct);
    let rp = (ci - eta * ct) / (ci + eta * ct);
    0.5 * (rs * rs + rp * rp)
}

/// 向き d の光が、外向きの法線 n の面で屈折する（cos は ci = |d·n|、eta = 入る側 / 出る側）。全反射なら None
fn refract(d: V, n: V, eta: f64) -> Option<V> {
    // n は d と反対を向くようにそろえる
    let c = -dot(d, n);
    let (n, c) = if c < 0.0 { ([-n[0], -n[1], -n[2]], -c) } else { (n, c) };
    let k = 1.0 - eta * eta * (1.0 - c * c);
    if k < 0.0 {
        return None;
    }
    Some(add([d[0] * eta, d[1] * eta, d[2] * eta], n, eta * c - k.sqrt()))
}

/// 六角柱の面（外向きの法線, 原点からの距離）。差し渡し 1（辺 0.5）、長さ 1
fn prism_planes() -> [(V, f64); 8] {
    let ap = 0.5 * (PI / 6.0).cos();
    let mut p = [([0.0; 3], 0.0); 8];
    for k in 0..6 {
        let a = PI / 6.0 + k as f64 * PI / 3.0;
        p[k] = ([a.cos(), a.sin(), 0.0], ap);
    }
    p[6] = ([0.0, 0.0, 1.0], 0.5);
    p[7] = ([0.0, 0.0, -1.0], 0.5);
    p
}

/// 向きのばらばらな六角柱の、波長 lam での曲がる角の分布（n 本の光線を当てる）
fn random_one(lam: f64, n: usize, seed: u64) -> (Vec<f64>, usize) {
    let planes = prism_planes();
    let ni = ice_n(lam);
    let rad = (0.25f64 + 0.25).sqrt();
    let mut rng = Rng::new(seed);
    let mut hist = vec![0.0; NT];
    let mut hits = 0usize;
    for _ in 0..n {
        // 一様な向き d と、d に垂直な円盤の上の一様な点から来る光
        let z = 2.0 * rng.f() - 1.0;
        let ph = 2.0 * PI * rng.f();
        let s = (1.0 - z * z).max(0.0).sqrt();
        let d = [s * ph.cos(), s * ph.sin(), z];
        let a = if d[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let mut u = [a[1] * d[2] - a[2] * d[1], a[2] * d[0] - a[0] * d[2], a[0] * d[1] - a[1] * d[0]];
        let ul = dot(u, u).sqrt();
        u = [u[0] / ul, u[1] / ul, u[2] / ul];
        let v = [d[1] * u[2] - d[2] * u[1], d[2] * u[0] - d[0] * u[2], d[0] * u[1] - d[1] * u[0]];
        let r = rad * rng.f().sqrt();
        let pa = 2.0 * PI * rng.f();
        let o = add(add(add([0.0; 3], u, r * pa.cos()), v, r * pa.sin()), d, -2.0);
        // 凸な形との交わり
        let (mut t0, mut t1, mut fi) = (f64::NEG_INFINITY, f64::INFINITY, 0usize);
        for (i, &(n, h)) in planes.iter().enumerate() {
            let dn = dot(d, n);
            let on = dot(o, n);
            if dn.abs() < 1e-12 {
                if on > h {
                    t0 = f64::INFINITY;
                }
                continue;
            }
            let t = (h - on) / dn;
            if dn < 0.0 {
                if t > t0 {
                    t0 = t;
                    fi = i;
                }
            } else if t < t1 {
                t1 = t;
            }
        }
        if !(t0 < t1) {
            continue;
        }
        hits += 1;
        let nf = planes[fi].0;
        // 最初の面で外へ返す光は数えない（きらめき）
        if rng.f() < fresnel(-dot(d, nf), 1.0 / ni) {
            continue;
        }
        let mut p = add(o, d, t0);
        let Some(mut dir) = refract(d, nf, 1.0 / ni) else { continue };
        for _ in 0..40 {
            // 中から出る面
            let (mut tm, mut j) = (f64::INFINITY, 0usize);
            for (i, &(n, h)) in planes.iter().enumerate() {
                let dn = dot(dir, n);
                if dn > 1e-12 {
                    let t = (h - dot(p, n)) / dn;
                    if t < tm {
                        tm = t;
                        j = i;
                    }
                }
            }
            p = add(p, dir, tm);
            let n = planes[j].0;
            let ci = dot(dir, n);
            if rng.f() < fresnel(ci, ni) {
                dir = add(dir, n, -2.0 * ci);
                continue;
            }
            let Some(out) = refract(dir, n, ni) else {
                dir = add(dir, n, -2.0 * ci);
                continue;
            };
            let th = dot(out, d).clamp(-1.0, 1.0).acos();
            if th >= MIN_DEV {
                let b = ((th / PI * NT as f64) as usize).min(NT - 1);
                hist[b] += 1.0;
            }
            break;
        }
    }
    (hist, hits)
}

fn random_table() -> Vec<f32> {
    const JOBS: usize = 8;
    const N: usize = 1_000_000;
    let parts: Vec<(usize, Vec<f64>, usize)> = (0..NL * JOBS)
        .into_par_iter()
        .map(|k| {
            let (h, n) = random_one(lam_of(k / JOBS), N, 0x6861_6c6f_0000 + k as u64);
            (k / JOBS, h, n)
        })
        .collect();
    let mut out = vec![0.0f32; NL * NT];
    for l in 0..NL {
        let mut h = vec![0.0; NT];
        let mut hits = 0usize;
        for (pl, ph, pn) in &parts {
            if *pl == l {
                for b in 0..NT {
                    h[b] += ph[b];
                }
                hits += pn;
            }
        }
        for b in 0..NT {
            let (a0, a1) = (b as f64 * PI / NT as f64, (b + 1) as f64 * PI / NT as f64);
            let om = 2.0 * PI * (a0.cos() - a1.cos());
            out[l * NT + b] = (h[b] / (hits as f64 * om)) as f32;
        }
        // 真後ろ（175° から先）は升の立体角が小さく数がばらつくので、立体角で重みを付けた平均にならす
        let b0 = NT - NT / 36;
        let (mut s, mut w) = (0.0f64, 0.0f64);
        for b in b0..NT {
            let (a0, a1) = (b as f64 * PI / NT as f64, (b + 1) as f64 * PI / NT as f64);
            let om = 2.0 * PI * (a0.cos() - a1.cos());
            s += out[l * NT + b] as f64 * om;
            w += om;
        }
        for b in b0..NT {
            out[l * NT + b] = (s / w) as f32;
        }
    }
    out
}

/// 平面の正六角形（辺 0.5）に、屈折率 np で光を当てたときの、方位のずれの分布
fn plate_one(np: f64, n: usize, seed: u64) -> Vec<f64> {
    let ap = 0.5 * (PI / 6.0).cos();
    let nrm: Vec<[f64; 2]> = (0..6).map(|k| PI / 6.0 + k as f64 * PI / 3.0).map(|a| [a.cos(), a.sin()]).collect();
    let mut rng = Rng::new(seed);
    let mut hist = vec![0.0; NA];
    let mut hits = 0usize;
    let d2 = |a: [f64; 2], b: [f64; 2]| a[0] * b[0] + a[1] * b[1];
    let refr2 = |d: [f64; 2], n: [f64; 2], eta: f64| -> Option<[f64; 2]> {
        let c = -d2(d, n);
        let (n, c) = if c < 0.0 { ([-n[0], -n[1]], -c) } else { (n, c) };
        let k = 1.0 - eta * eta * (1.0 - c * c);
        if k < 0.0 {
            return None;
        }
        let s = eta * c - k.sqrt();
        Some([d[0] * eta + n[0] * s, d[1] * eta + n[1] * s])
    };
    let bin = |hist: &mut Vec<f64>, d: [f64; 2], out: [f64; 2]| {
        let a = d2(d, out).clamp(-1.0, 1.0).acos();
        if a >= MIN_DEV {
            hist[((a / PI * NA as f64) as usize).min(NA - 1)] += 1.0;
        }
    };
    for _ in 0..n {
        let ph = 2.0 * PI * rng.f();
        let d = [ph.cos(), ph.sin()];
        let u = [-d[1], d[0]];
        let r = 0.5 * (2.0 * rng.f() - 1.0);
        let o = [u[0] * r - d[0] * 2.0, u[1] * r - d[1] * 2.0];
        let (mut t0, mut t1, mut fi) = (f64::NEG_INFINITY, f64::INFINITY, 0usize);
        for (i, n) in nrm.iter().enumerate() {
            let dn = d2(d, *n);
            let on = d2(o, *n);
            if dn.abs() < 1e-12 {
                if on > ap {
                    t0 = f64::INFINITY;
                }
                continue;
            }
            let t = (ap - on) / dn;
            if dn < 0.0 {
                if t > t0 {
                    t0 = t;
                    fi = i;
                }
            } else if t < t1 {
                t1 = t;
            }
        }
        if !(t0 < t1) {
            continue;
        }
        hits += 1;
        let nf = nrm[fi];
        let ci = -d2(d, nf);
        // 側面で外へ返す光（幻日環）
        if rng.f() < fresnel(ci, 1.0 / np) {
            bin(&mut hist, d, [d[0] + 2.0 * ci * nf[0], d[1] + 2.0 * ci * nf[1]]);
            continue;
        }
        let mut p = [o[0] + d[0] * t0, o[1] + d[1] * t0];
        let Some(mut dir) = refr2(d, nf, 1.0 / np) else { continue };
        for _ in 0..40 {
            let (mut tm, mut j) = (f64::INFINITY, 0usize);
            for (i, n) in nrm.iter().enumerate() {
                let dn = d2(dir, *n);
                if dn > 1e-12 {
                    let t = (ap - d2(p, *n)) / dn;
                    if t < tm {
                        tm = t;
                        j = i;
                    }
                }
            }
            p = [p[0] + dir[0] * tm, p[1] + dir[1] * tm];
            let n = nrm[j];
            let ci = d2(dir, n);
            if rng.f() < fresnel(ci, np) {
                dir = [dir[0] - 2.0 * ci * n[0], dir[1] - 2.0 * ci * n[1]];
                continue;
            }
            let Some(out) = refr2(dir, n, np) else {
                dir = [dir[0] - 2.0 * ci * n[0], dir[1] - 2.0 * ci * n[1]];
                continue;
            };
            bin(&mut hist, d, out);
            break;
        }
    }
    let da = PI / NA as f64;
    hist.iter().map(|&c| c / (hits.max(1) as f64 * da)).collect()
}

fn plate_table() -> Vec<f32> {
    let rows: Vec<Vec<f64>> = (0..NP).into_par_iter().map(|i| plate_one(NP_LO + NP_STEP * i as f64, 400_000, 0x7061_7268_0000 + i as u64)).collect();
    rows.into_iter().flatten().map(|v| v as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 22° のハロの内側の縁（いちばん小さく曲がる角）が、赤で 21.5°、青で 22.4° ほどにある
    #[test]
    fn min_deviation() {
        let t = table();
        for (l, lo, hi) in [(0usize, 22.2, 22.6), (NL - 1, 21.4, 21.8)] {
            let row = &t[l * NT..(l + 1) * NT];
            // 15° から先で、初めて値が大きく上がる升
            let b0 = (15.0 / 0.25) as usize;
            let peak = row[b0..(30.0 / 0.25) as usize].iter().copied().fold(0.0, f32::max);
            let b = (b0..NT).find(|&b| row[b] > 0.3 * peak).unwrap();
            let a = b as f64 * 0.25;
            assert!(a >= lo - 0.25 && a <= hi, "波長 {} の縁 {a}°", lam_of(l));
        }
    }
}

/// 表をファイルに書き出す（tools/halo_check.py が読む）。
/// HALO_DUMP=出力.bin cargo test --release --lib halo::dump -- --ignored
#[cfg(test)]
mod dump {
    #[test]
    #[ignore]
    fn dump_table() {
        let Ok(path) = std::env::var("HALO_DUMP") else { return };
        let b: Vec<u8> = super::table().iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(path, b).unwrap();
    }
}
