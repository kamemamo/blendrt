//! 釉薬（段階 47）: 光を吸い、散らすガラスの層の反射の表。
//!
//! 素地の上に厚さ d の釉がのり、釉の中では光がどの向きにも同じように散る（前向きの散乱は、減らした散乱係数 σs' に直して使う）。
//! 釉の面はなめらかで、裏からの光は屈折率 N のフレネルの式で返る。素地が一様に（ランバートで）散らすなら、釉の中の向き μo・μi の間の反射は
//!   π f(μo, μi) = R(μo, μi) + T(μo) T(μi) ρ / (1 − ρ S)
//! と分けられる（R 素地が黒いときの層の反射、T 素地に届く光の割合、S 素地から出た光が素地へ戻る割合。どれも面の裏での往復を含む）。
//! この 3 つを、光学的厚さ τ と散乱の割合 ϖ の表にする。層を倍々に重ねる方法（adding-doubling）で解くので、表は起動時に数ミリ秒でできる。

/// 釉の屈折率
const N: f64 = 1.5;
/// 表の大きさ: τ（0 と、2^-6 から 2^(1/4) 倍ずつ）と、s = √(1 − ϖ)
pub const N_T: usize = 54;
pub const N_S: usize = 49;
/// 1 升の値: R の 6 つ（00 01 02 11 12 22）、ln T の 3 つ、S
pub const N_V: usize = 10;
/// 表にする向き 1 / μ（釉の中の余弦 μ は、面から入った光では 0.745〜1。3 点の間は 2 次式で補う）
pub const X: [f64; 3] = [1.022851, 1.170820, 1.318790];

type M = Vec<Vec<f64>>;

fn legendre(n: usize) -> Vec<(f64, f64)> {
    (0..n)
        .map(|i| {
            let mut x = (std::f64::consts::PI * (i as f64 + 0.75) / (n as f64 + 0.5)).cos();
            let mut d = 0.0;
            for _ in 0..60 {
                let (mut a, mut b) = (1.0, x);
                for k in 2..=n {
                    (a, b) = (b, ((2 * k - 1) as f64 * x * b - (k - 1) as f64 * a) / k as f64);
                }
                d = n as f64 * (x * b - a) / (x * x - 1.0);
                x -= b / d;
            }
            (0.5 + 0.5 * x, 1.0 / ((1.0 - x * x) * d * d))
        })
        .collect()
}

/// 釉の中から面に当たる光のフレネル反射率
fn fresnel_in(mu: f64) -> f64 {
    let s2 = N * N * (1.0 - mu * mu);
    if s2 >= 1.0 {
        return 1.0;
    }
    let c = (1.0 - s2).sqrt();
    0.5 * (((N * mu - c) / (N * mu + c)).powi(2) + ((mu - N * c) / (mu + N * c)).powi(2))
}

fn mul(a: &M, b: &M) -> M {
    a.iter().map(|r| (0..b[0].len()).map(|j| r.iter().zip(b).map(|(x, b)| x * b[j]).sum()).collect()).collect()
}

/// a x = b を解く（部分ピボットつきの掃き出し）
fn solve(mut a: M, mut b: M) -> M {
    let n = a.len();
    for i in 0..n {
        let p = (i..n).max_by(|&x, &y| a[x][i].abs().total_cmp(&a[y][i].abs())).unwrap();
        a.swap(i, p);
        b.swap(i, p);
        let (ra, rb) = (a[i].clone(), b[i].clone());
        for k in 0..n {
            if k != i {
                let f = a[k][i] / ra[i];
                if f != 0.0 {
                    a[k].iter_mut().zip(&ra).skip(i).for_each(|(x, y)| *x -= f * y);
                    b[k].iter_mut().zip(&rb).for_each(|(x, y)| *x -= f * y);
                }
            }
        }
    }
    for i in 0..n {
        let d = a[i][i];
        b[i].iter_mut().for_each(|x| *x /= d);
    }
    b
}

struct Solver {
    mu: Vec<f64>,
    /// 2 μ w（向きについての和の重み。表にする 3 つの向きは 0）
    w: Vec<f64>,
    r: Vec<f64>,
}

/// 面のない層の反射 r・散って抜ける光 t（π × 放射輝度 / 入射した光の束）と、まっすぐ抜ける割合 e
struct Layer {
    r: M,
    t: M,
    e: Vec<f64>,
}

impl Solver {
    fn new() -> Self {
        let c = (1.0 - 1.0 / (N * N)).sqrt();
        let mut q: Vec<(f64, f64)> = legendre(14).into_iter().map(|(x, w)| (c * x, c * w)).collect();
        q.extend(legendre(8).into_iter().map(|(x, w)| (c + (1.0 - c) * x, (1.0 - c) * w)));
        q.extend(X.iter().map(|x| (1.0 / x, 0.0)));
        Solver { mu: q.iter().map(|q| q.0).collect(), w: q.iter().map(|q| 2.0 * q.0 * q.1).collect(), r: q.iter().map(|q| fresnel_in(q.0)).collect() }
    }

    /// 1 回だけ散るとみなせる、ごく薄い層
    fn thin(&self, tau: f64, om: f64) -> Layer {
        let k = |f: &dyn Fn(f64, f64) -> f64| -> M { self.mu.iter().map(|&a| self.mu.iter().map(|&b| 0.25 * om * f(a, b)).collect()).collect() };
        let mut l = Layer {
            r: k(&|a, b| -(-tau * (1.0 / a + 1.0 / b)).exp_m1() / (a + b)),
            t: k(&|a, b| {
                let d = tau * (1.0 / a - 1.0 / b);
                (-tau / a).exp() * if d.abs() < 1e-9 { tau } else { d.exp_m1() / d * tau } / (a * b)
            }),
            e: self.mu.iter().map(|a| (-tau / a).exp()).collect(),
        };
        // 向きを有限個にした和でも、散った光の量が ϖ × 減った分になるようにする
        for j in 0..self.mu.len() {
            let sum: f64 = (0..self.mu.len()).map(|i| self.w[i] * (l.r[i][j] + l.t[i][j])).sum();
            let f = if sum > 0.0 { om * (1.0 - l.e[j]) / sum } else { 1.0 };
            for i in 0..self.mu.len() {
                l.r[i][j] *= f;
                l.t[i][j] *= f;
            }
        }
        l
    }

    /// a の列に重みを掛ける（向きの和を行列の積にする）
    fn weigh(&self, a: &M, f: &dyn Fn(usize) -> f64) -> M {
        a.iter().map(|r| r.iter().enumerate().map(|(j, v)| v * self.w[j] * f(j)).collect()).collect()
    }

    /// 同じ層を 2 枚重ねる
    fn double(&self, l: &Layer) -> Layer {
        let n = self.mu.len();
        let (rw, tw) = (self.weigh(&l.r, &|_| 1.0), self.weigh(&l.t, &|_| 1.0));
        let re: M = l.r.iter().map(|r| r.iter().zip(&l.e).map(|(a, e)| a * e).collect()).collect();
        // 境の面を下る光 d・上る光 u: d = t + rw u、u = r e + rw d
        let (mut a, b) = (mul(&rw, &rw), mul(&rw, &re));
        for i in 0..n {
            for j in 0..n {
                a[i][j] = f64::from(i == j) - a[i][j];
            }
        }
        let d = solve(a, (0..n).map(|i| (0..n).map(|j| l.t[i][j] + b[i][j]).collect()).collect());
        let rd = mul(&rw, &d);
        let u: M = (0..n).map(|i| (0..n).map(|j| re[i][j] + rd[i][j]).collect()).collect();
        let (tu, td) = (mul(&tw, &u), mul(&tw, &d));
        Layer {
            r: (0..n).map(|i| (0..n).map(|j| l.r[i][j] + l.e[i] * u[i][j] + tu[i][j]).collect()).collect(),
            t: (0..n).map(|i| (0..n).map(|j| l.e[i] * d[i][j] + td[i][j] + l.t[i][j] * l.e[j]).collect()).collect(),
            e: l.e.iter().map(|e| e * e).collect(),
        }
    }

    /// 層の上に釉の面をかぶせたときの R・T・S（すべての向きで）
    fn glaze(&self, l: &Layer) -> (M, Vec<f64>, f64) {
        let n = self.mu.len();
        let mut a = self.weigh(&l.r, &|j| self.r[j]);
        for i in 0..n {
            for j in 0..n {
                a[i][j] = f64::from(i == j) - a[i][j];
            }
        }
        // 素地から出た一様な光（π L = 1）は、層の上の面に v で届く
        let v: Vec<f64> = (0..n).map(|i| l.e[i] + l.t[i].iter().zip(&self.w).map(|(t, w)| t * w).sum::<f64>()).collect();
        let rhs: M = (0..n).map(|i| l.r[i].iter().copied().chain([v[i]]).collect()).collect();
        let u = solve(a, rhs);
        let t: Vec<f64> = u.iter().map(|r| r[n]).collect();
        // 下から当てたときの層の反射と、面の裏で返って層を抜ける分（v は向きを逆にした、素地に届く割合と同じ）
        let s = (0..n).map(|i| self.w[i] * (l.r[i].iter().zip(&self.w).map(|(r, w)| r * w).sum::<f64>() + v[i] * self.r[i] * t[i])).sum();
        (
            u.into_iter()
                .map(|mut r| {
                    r.truncate(n);
                    r
                })
                .collect(),
            t,
            s,
        )
    }
}

fn tau(i: usize) -> f64 {
    if i == 0 { 0.0 } else { 2f64.powf(-6.0 + 0.25 * (i - 1) as f64) }
}

/// シェーダーの表（s × τ × 値）
pub fn table() -> Vec<f32> {
    let q = Solver::new();
    let n = q.mu.len();
    let mut out = vec![0.0f32; N_S * N_T * N_V];
    for is in 0..N_S {
        let s = is as f64 / (N_S - 1) as f64;
        let om = 1.0 - s * s;
        let mut put = |it: usize, l: &Layer| {
            let (r, t, back) = q.glaze(l);
            let k = n - 3;
            let v = [
                r[k][k],
                r[k][k + 1],
                r[k][k + 2],
                r[k + 1][k + 1],
                r[k + 1][k + 2],
                r[k + 2][k + 2],
                t[k].max(1e-30).ln(),
                t[k + 1].max(1e-30).ln(),
                t[k + 2].max(1e-30).ln(),
                back,
            ];
            for (o, v) in out[(is * N_T + it) * N_V..].iter_mut().zip(v) {
                *o = v as f32;
            }
        };
        put(0, &q.thin(0.0, om));
        for part in 0..4 {
            const K: i32 = 10;
            let mut l = q.thin(tau(1 + part) * 0.5f64.powi(K), om);
            for _ in 0..K {
                l = q.double(&l);
            }
            for it in (1 + part..N_T).step_by(4) {
                put(it, &l);
                l = q.double(&l);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 吸わない釉と白い素地なら、入った光は全部出てくる。T は向きを逆にしても同じ
    #[test]
    fn energy() {
        let q = Solver::new();
        let mut l = q.thin(1e-5, 1.0);
        for k in 0..22 {
            let (r, t, s) = q.glaze(&l);
            for j in 0..q.mu.len() {
                let out: f64 = (0..q.mu.len()).map(|i| q.w[i] * (1.0 - q.r[i]) * (r[i][j] + t[i] * t[j] / (1.0 - s))).sum();
                assert!((out - 1.0).abs() < 1e-3, "{k} {j} {out}");
            }
            l = q.double(&l);
        }
    }

    /// 散らない釉では、T・S が式の値になる
    #[test]
    fn clear() {
        let q = Solver::new();
        let l = q.thin(0.7, 0.0);
        let (_, t, s) = q.glaze(&l);
        let n = 200000;
        let exact: f64 = (0..n).map(|i| (i as f64 + 0.5) / n as f64).map(|m| 2.0 * m * fresnel_in(m) * (-1.4 / m).exp()).sum::<f64>() / n as f64;
        assert!((s - exact).abs() < 1e-3, "{s} {exact}");
        for (t, m) in t.iter().zip(&q.mu) {
            assert!((t - (-0.7 / m).exp()).abs() < 1e-12);
        }
    }

    /// 表の間を補った値（シェーダーと同じ式）が、その場で解いた値と合う
    #[test]
    fn interpolation() {
        let tab = table();
        let q = Solver::new();
        let n = q.mu.len();
        let mut worst = [0.0f64; 3];
        for (ta, om) in [(0.05, 0.95), (0.3, 0.5), (0.8, 0.999), (1.7, 0.9), (3.3, 0.98), (6.0, 0.7), (11.0, 0.9995), (40.0, 0.97)] {
            let mut l = q.thin(ta * 0.5f64.powi(16), om);
            for _ in 0..16 {
                l = q.double(&l);
            }
            let (r, t, s) = q.glaze(&l);
            let i = (1..N_T).rfind(|&i| tau(i) <= ta).unwrap_or(0).min(N_T - 2);
            let (fx, y) = ((ta - tau(i)) / (tau(i + 1) - tau(i)), (1.0f64 - om).sqrt() * (N_S - 1) as f64);
            let j = (y as usize).min(N_S - 2);
            let fy = y - j as f64;
            let at = |v: usize| {
                let g = |i: usize, j: usize| tab[(j * N_T + i) * N_V + v] as f64;
                (g(i, j) * (1.0 - fx) + g(i + 1, j) * fx) * (1.0 - fy) + (g(i, j + 1) * (1.0 - fx) + g(i + 1, j + 1) * fx) * fy
            };
            let k = n - 3;
            eprintln!("{ta} {om}: R {:.4} {:.4}  T {:.4} {:.4}  S {:.4} {:.4}", at(3), r[k + 1][k + 1], at(7).exp(), t[k + 1], at(9), s);
            worst[0] = worst[0].max((at(3) - r[k + 1][k + 1]).abs());
            worst[1] = worst[1].max((at(7).exp() - t[k + 1]).abs());
            worst[2] = worst[2].max((at(9) - s).abs());
        }
        eprintln!("補間の誤差 R {:.4} T {:.4} S {:.4}", worst[0], worst[1], worst[2]);
        assert!(worst.iter().all(|&e| e < 0.01));
    }
}
