//! モーションブラー（段階 122）: 露光の間の物とカメラの動き。
//!
//! 露光の間の何か所かの行列（アドオンや CLI が、シャッターの開いている間を等しく分けて求めたもの）を受け取り、
//! GPU に渡す行列の並びを作る。Metal の交差判定は、となり合う行列を成分ごとに直線で混ぜるので、回る物は、
//! 2° より細かく刻んでおく（直線で混ぜても、円からのずれは半径の 1 万分の 2 より小さい）。
use crate::math::{M4, V3};

/// となり合う行列の間の、いちばん大きい回転（ラジアン）と、1 区間を刻む数の上限
const STEP_ANGLE: f64 = 2.0 * std::f64::consts::PI / 180.0;
const SUB_MAX: usize = 64;

type M3 = [[f64; 3]; 3];

fn det3(m: &M3) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

fn mul3(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

/// 回転（四元数 w, x, y, z）・伸び縮み（対称な行列。鏡像なら符号を裏返したもの）・位置に分ける。つぶれた行列なら None
struct Trs {
    q: [f64; 4],
    s: M3,
    t: [f64; 3],
}

fn decompose(m: &M4) -> Option<Trs> {
    // 行 r, 列 c
    let a: M3 = std::array::from_fn(|r| std::array::from_fn(|c| m[c][r] as f64));
    let d = det3(&a);
    if !d.is_finite() || d.abs() < 1e-30 {
        return None;
    }
    // 極分解: R ← (R + R⁻ᵀ) / 2 をくり返す
    let mut r = a;
    for _ in 0..100 {
        let d = det3(&r);
        let inv_t: M3 = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let (i1, i2, j1, j2) = ((i + 1) % 3, (i + 2) % 3, (j + 1) % 3, (j + 2) % 3);
                (r[i1][j1] * r[i2][j2] - r[i1][j2] * r[i2][j1]) / d
            })
        });
        let n: M3 = std::array::from_fn(|i| std::array::from_fn(|j| 0.5 * (r[i][j] + inv_t[i][j])));
        let e: f64 = (0..9).map(|k| (n[k / 3][k % 3] - r[k / 3][k % 3]).abs()).sum();
        r = n;
        if e < 1e-13 {
            break;
        }
    }
    if det3(&r) < 0.0 {
        r = r.map(|v| v.map(|x| -x));
    }
    let rt: M3 = std::array::from_fn(|i| std::array::from_fn(|j| r[j][i]));
    Some(Trs { q: quat(&r), s: mul3(&rt, &a), t: [m[3][0] as f64, m[3][1] as f64, m[3][2] as f64] })
}

fn quat(r: &M3) -> [f64; 4] {
    let tr = r[0][0] + r[1][1] + r[2][2];
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [0.25 * s, (r[2][1] - r[1][2]) / s, (r[0][2] - r[2][0]) / s, (r[1][0] - r[0][1]) / s]
    } else {
        let i = if r[0][0] > r[1][1] && r[0][0] > r[2][2] {
            0
        } else if r[1][1] > r[2][2] {
            1
        } else {
            2
        };
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        let s = (1.0 + r[i][i] - r[j][j] - r[k][k]).max(0.0).sqrt() * 2.0;
        let mut q = [(r[k][j] - r[j][k]) / s, 0.0, 0.0, 0.0];
        q[1 + i] = 0.25 * s;
        q[1 + j] = (r[j][i] + r[i][j]) / s;
        q[1 + k] = (r[k][i] + r[i][k]) / s;
        q
    };
    let l = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    q.map(|x| x / l)
}

fn rotation(q: &[f64; 4]) -> M3 {
    let [w, x, y, z] = *q;
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

fn slerp(a: &[f64; 4], b: &[f64; 4], t: f64) -> [f64; 4] {
    let c = a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>().clamp(-1.0, 1.0);
    let th = c.acos();
    let (u, v) = if th < 1e-6 { (1.0 - t, t) } else { (((1.0 - t) * th).sin() / th.sin(), (t * th).sin() / th.sin()) };
    let q: [f64; 4] = std::array::from_fn(|i| u * a[i] + v * b[i]);
    let l = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    q.map(|x| x / l)
}

/// 等しい間隔の時刻の行列から、直線で混ぜてよい細かさの行列の並び（同じく等しい間隔）を作る。
/// 動かなければ空。回転は球面線形補間（Cycles と同じ）、位置と伸び縮みは直線
pub fn keys(steps: &[M4]) -> Vec<M4> {
    if steps.len() < 2 || steps.iter().all(|m| m == &steps[0]) || steps.iter().flatten().flatten().any(|v| !v.is_finite()) {
        return Vec::new();
    }
    let Some(mut trs) = steps.iter().map(decompose).collect::<Option<Vec<_>>>() else { return steps.to_vec() };
    let mut angle = 0.0f64;
    for i in 1..trs.len() {
        let c: f64 = trs[i - 1].q.iter().zip(&trs[i].q).map(|(x, y)| x * y).sum();
        if c < 0.0 {
            trs[i].q = trs[i].q.map(|x| -x);
        }
        angle = angle.max(2.0 * c.abs().min(1.0).acos());
    }
    // 行列の丸めの分（1e-3 rad ほど）は回っていないとみなす
    let sub = if angle < 1e-3 { 1 } else { ((angle / STEP_ANGLE - 1e-3).ceil() as usize).clamp(1, SUB_MAX) };
    let n = (steps.len() - 1) * sub;
    (0..=n)
        .map(|k| {
            let (i, j) = (k / sub, k % sub);
            if j == 0 {
                return steps[i];
            }
            let (a, b, t) = (&trs[i], &trs[i + 1], j as f64 / sub as f64);
            let s: M3 = std::array::from_fn(|r| std::array::from_fn(|c| a.s[r][c] + (b.s[r][c] - a.s[r][c]) * t));
            let m = mul3(&rotation(&slerp(&a.q, &b.q, t)), &s);
            let mut out = [[0.0f32; 4]; 4];
            for c in 0..3 {
                for r in 0..3 {
                    out[c][r] = m[r][c] as f32;
                }
                out[3][c] = (a.t[c] + (b.t[c] - a.t[c]) * t) as f32;
            }
            out[3][3] = 1.0;
            out
        })
        .collect()
}

/// 時刻 t（0〜1）の行列（keys の並びを直線で混ぜる。シェーダーの motion_xf と同じ）
pub fn at(keys: &[M4], t: f32) -> M4 {
    if keys.len() < 2 {
        return keys[0];
    }
    let f = t.clamp(0.0, 1.0) * (keys.len() - 1) as f32;
    let i = (f as usize).min(keys.len() - 2);
    let f = f - i as f32;
    std::array::from_fn(|c| std::array::from_fn(|r| keys[i][c][r] + (keys[i + 1][c][r] - keys[i][c][r]) * f))
}

/// シャッターの開き方の曲線（等しい間隔の値）から、一様な乱数を時刻に直す表（累積の逆）を作る。
/// ずっと同じだけ開いているか、値が正しくなければ空（一様に選ぶ）
pub fn shutter_table(curve: &[f32]) -> Vec<f32> {
    const N: usize = 256;
    let c: Vec<f64> = curve.iter().map(|&v| if v.is_finite() { v.max(0.0) as f64 } else { 0.0 }).collect();
    let n = c.len();
    if n < 2 || c.iter().sum::<f64>() <= 0.0 || c.iter().all(|v| (v - c[0]).abs() < 1e-4) {
        return Vec::new();
    }
    // 折れ線の下の面積の累積
    let mut cdf = vec![0.0f64];
    for i in 1..n {
        cdf.push(cdf[i - 1] + 0.5 * (c[i - 1] + c[i]));
    }
    let total = cdf[n - 1];
    let mut i = 0;
    (0..N)
        .map(|k| {
            let want = total * k as f64 / (N - 1) as f64;
            while i + 2 < n && cdf[i + 1] < want {
                i += 1;
            }
            // 区間の中は、開き方が直線で変わる: a·x + (b − a)·x²/2 = 残り
            let (a, b, r) = (c[i], c[i + 1], (want - cdf[i]).max(0.0));
            let d = (a * a + 2.0 * (b - a) * r).max(0.0).sqrt();
            let x = if a + d > 0.0 { 2.0 * r / (a + d) } else { 0.0 };
            ((i as f64 + x.clamp(0.0, 1.0)) / (n - 1) as f64) as f32
        })
        .collect()
}

/// 変形する形状の、露光の間の時刻ごとの頂点と法線（コーナーごと）
#[derive(Clone, Default)]
pub struct Deform {
    pub positions: Vec<Vec<V3>>,
    pub normals: Vec<Vec<V3>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rot_z(deg: f32, scale: f32, x: f32) -> M4 {
        let (s, c) = deg.to_radians().sin_cos();
        [[c * scale, s * scale, 0.0, 0.0], [-s * scale, c * scale, 0.0, 0.0], [0.0, 0.0, scale, 0.0], [x, 0.0, 0.0, 1.0]]
    }

    #[test]
    fn still_or_broken_has_no_keys() {
        assert!(keys(&[rot_z(10.0, 1.0, 0.0); 3]).is_empty());
        assert!(keys(&[rot_z(10.0, 1.0, 0.0), rot_z(f32::NAN, 1.0, 0.0)]).is_empty());
    }

    /// 平行移動だけなら増やさない。回る物は 2° ごとに刻み、途中も同じ大きさのまま回る
    #[test]
    fn rotation_is_subdivided() {
        assert_eq!(keys(&[rot_z(30.0, 2.0, 0.0), rot_z(30.0, 2.0, 1.0)]).len(), 2);
        let k = keys(&[rot_z(0.0, 2.0, 0.0), rot_z(90.0, 2.0, 4.0)]);
        assert_eq!(k.len(), 46);
        for t in [0.25f32, 0.5, 0.913] {
            let (m, want) = (at(&k, t), rot_z(90.0 * t, 2.0, 4.0 * t));
            for c in 0..4 {
                for r in 0..4 {
                    assert!((m[c][r] - want[c][r]).abs() < 4e-4, "t {t}: {m:?} {want:?}");
                }
            }
        }
    }

    /// 鏡像（行列式が負）でも、途中がつぶれない
    #[test]
    fn mirrored() {
        let f = |deg: f32| {
            let mut m = rot_z(deg, 1.5, 0.0);
            m[2][2] = -1.5;
            m
        };
        let m = at(&keys(&[f(0.0), f(120.0)]), 0.5);
        let want = f(60.0);
        assert!((0..3).all(|c| (0..3).all(|r| (m[c][r] - want[c][r]).abs() < 4e-4)), "{m:?}");
    }

    #[test]
    fn shutter_curve() {
        assert!(shutter_table(&[1.0; 8]).is_empty());
        // 三角の開き方: 累積が 1/8 になるのは t = 1/4、半分は 1/2
        let t = shutter_table(&[0.0, 0.5, 1.0, 0.5, 0.0]);
        let at = |u: f32| {
            let f = u * 255.0;
            let i = (f as usize).min(254);
            t[i] + (t[i + 1] - t[i]) * (f - i as f32)
        };
        assert!((at(0.125) - 0.25).abs() < 1e-3 && (at(0.5) - 0.5).abs() < 1e-3 && (at(0.875) - 0.75).abs() < 1e-3);
        assert!(t[0].abs() < 1e-6 && (t[255] - 1.0).abs() < 1e-6);
    }
}
