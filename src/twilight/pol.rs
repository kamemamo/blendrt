//! 青空の偏り（段階 123）: 薄明の空（段階 39、`twilight.rs`）の大気の計算を、偏光に広げたもの。
//!
//! 空気の分子は、届いた光の電場の向きに揺れる双極子として光を散らす。だから、点に届く光の偏りを 3×3 の対称な行列
//! T = ∫ C(ω) dω（C は電場の成分の積の平均）で持てば、向き d に散る光の偏りは、T を d に垂直な面に写すだけで決まる。
//! 何度も散った光の偏りまで、向きの展開の打ち切りなしに解ける。太陽の向きを含む面について対称なので、T の成分は 4 つ
//! （跡は明るさ J なので、増えるのは 3 つ）。
//!
//! - 分子の形が丸くないことによる偏りの減り（Young 1980 の 0.0279）を入れる
//! - 塵は、前へまっすぐ進んだとみなす分（デルタ M 法）は偏りを変えず、残りは偏りを失うものとする
//! - 地面の照り返しは偏りを失う
//!
//! 使うのは明るさとの比（−1〜1）だけ。空の色は、選んだ Sky Texture のままにする。

use super::*;
use crate::sky::{SKY_HOSEK, Sky};
use crate::scene::XYZ_TO_REC709;

/// 空気の分子の散乱のうち、双極子として散る割合。残りは、向きも偏りもばらばら
const DIP: f32 = (1.0 - 0.0279) / (1.0 + 0.5 * 0.0279);
/// モーメント: `NM` 個に、T の xx・zz・xz を足したもの（yy = J − xx − zz）
const NP: usize = NM + 3;
type MomP = [V; NP];

/// 表の大きさ: 方位（太陽の側から反対の側まで、端を含む）と高さ（真下から真上まで、端を含む。地平線の近くほど細かい）
pub const PW: usize = 64;
pub const PH: usize = 129;
/// GPU の表の 1 点の値の数: Q の RGB, U の RGB, Q の 18 波長, U の 18 波長
pub const PN: usize = 6 + 2 * N;

/// 偏りも入れて解いた大気
pub struct PolAtmos {
    a: Atmos,
    ms: Vec<MomP>,
}

/// 光線の向きと、それに垂直な、偏りを測る 2 つの軸。光は −d へ進み、b = −d × a
struct Ray {
    d: D3,
    a: D3,
    b: D3,
}
/// 高さ e・太陽からの方位 az（太陽は +x の側）の向き。a は水平
fn ray(e: f64, az: f64) -> Ray {
    let ((s, c), (sa, ca)) = (e.sin_cos(), az.sin_cos());
    Ray { d: [c * ca, c * sa, s], a: [-sa, ca, 0.0], b: [s * ca, s * sa, -c] }
}

impl PolAtmos {
    /// 前と同じ設定なら、前の結果を返す
    pub fn get(key: Air) -> Arc<PolAtmos> {
        static LAST: Mutex<Option<Arc<PolAtmos>>> = Mutex::new(None);
        let mut l = LAST.lock().unwrap();
        if let Some(a) = l.as_ref().filter(|a| a.a.key == key) {
            return a.clone();
        }
        let a = Arc::new(PolAtmos::new(key));
        *l = Some(a.clone());
        a
    }

    fn new(key: Air) -> PolAtmos {
        let mut p = PolAtmos { a: Atmos::direct(key), ms: Vec::new() };
        p.solve();
        p
    }

    /// 点での散乱の源に密度を掛けたもの（I, Q, U）
    #[inline(always)]
    fn source(&self, p: D3, r: &Ray, sun: D3, direct: bool, m: Option<&[MomP]>, d: &[f32; 4], g: &At, o: &mut [V; 3]) {
        let c = &self.a.c;
        if direct && let Some((t, part)) = self.a.sun(g.h, g.mus) {
            let cs = dot(r.d, sun) as f32;
            let (s1, s2) = (dot(sun, r.a) as f32, dot(sun, r.b) as f32);
            let k = 3.0 / (16.0 * std::f32::consts::PI) * DIP;
            let i = k * (1.0 + cs * cs) + (1.0 - DIP) / (4.0 * std::f32::consts::PI);
            let (q, u) = (k * (s2 * s2 - s1 * s1), -2.0 * k * s1 * s2);
            let (a, s) = (d[1] * hg(G_AER, cs), d[3] * hg(G_STR, cs));
            for l in 0..N {
                let (e, air) = (t[l] * part, d[0] * c.air[l]);
                o[0][l] += e * (air * i + a * c.aer_sca[l] + s * self.a.strat[l]);
                o[1][l] += e * air * q;
                o[2][l] += e * air * u;
            }
        }
        let Some(m) = m else { return };
        // この点での軸: z = 真上, x = 太陽の側の水平, y = z × x
        let up = p.map(|v| v / dot(p, p).sqrt());
        let sx = (1.0 - g.mus * g.mus).sqrt();
        let x: D3 = if sx > 1e-6 { std::array::from_fn(|i| (sun[i] - g.mus * up[i]) / sx) } else { [1.0, 0.0, 0.0] };
        let y = [up[1] * x[2] - up[2] * x[1], up[2] * x[0] - up[0] * x[2], up[0] * x[1] - up[1] * x[0]];
        let loc = |v: D3| [dot(v, x) as f32, dot(v, y) as f32, dot(v, up) as f32];
        let (a, b) = (loc(r.a), loc(r.b));
        // uᵀ T v = uy vy J + (ux vx − uy vy) Txx + (uz vz − uy vy) Tzz + (ux vz + uz vx) Txz
        let form = |u: &[f32; 3], v: &[f32; 3]| {
            let yy = u[1] * v[1];
            [yy, u[0] * v[0] - yy, u[2] * v[2] - yy, u[0] * v[2] + u[2] * v[0]]
        };
        let (aa, bb, ab) = (form(&a, &a), form(&b, &b), form(&a, &b));
        let k = 1.5 * DIP;
        let mut wi: [f32; 4] = std::array::from_fn(|i| k * (aa[i] + bb[i]));
        wi[0] += 1.0 - DIP;
        let wq: [f32; 4] = std::array::from_fn(|i| k * (aa[i] - bb[i]));
        let wu: [f32; 4] = std::array::from_fn(|i| 2.0 * k * ab[i]);
        let w = phase_weights(g);
        let v = (g.h / TOP).clamp(0.0, 1.0).sqrt() * (NH - 1) as f64;
        let j = (v as usize).min(NH - 2);
        let fv = (v - j as f64) as f32;
        let (i, fu) = chi_index(g.mus.acos());
        let cells = [(j, i, (1.0 - fu) * (1.0 - fv)), (j, i + 1, fu * (1.0 - fv)), (j + 1, i, (1.0 - fu) * fv), (j + 1, i + 1, fu * fv)];
        let mut e = [[0f32; N]; 5];
        for (j, i, f) in cells {
            let g = &m[j * NX + i];
            for n in 0..NM {
                let (b, c) = (w[1][n] * f, w[2][n] * f);
                for l in 0..N {
                    e[3][l] += b * g[n][l];
                    e[4][l] += c * g[n][l];
                }
            }
            for (n, k) in [0, NM, NM + 1, NM + 2].into_iter().enumerate() {
                let (a, b, c) = (wi[n] * f, wq[n] * f, wu[n] * f);
                for l in 0..N {
                    e[0][l] += a * g[k][l];
                    e[1][l] += b * g[k][l];
                    e[2][l] += c * g[k][l];
                }
            }
        }
        for l in 0..N {
            let air = d[0] * c.air[l];
            o[0][l] += air * e[0][l].max(0.0) + d[1] * c.aer_sca[l] * e[3][l].max(0.0) + d[3] * self.a.strat[l] * e[4][l].max(0.0);
            o[1][l] += air * e[1][l];
            o[2][l] += air * e[2][l];
        }
    }

    /// `Atmos::march` の偏光つき: 点 p から見える光（I, Q, U。軸は r.a・r.b）と、透過率、地面に当たった点の太陽の天頂角の cos
    fn march(&self, p: D3, r: &Ray, sun: D3, direct: bool, m: Option<&[MomP]>, steps: usize) -> ([V; 3], V, Option<f64>) {
        let l0 = dot(p, p).sqrt();
        let mu = dot(p, r.d) / l0;
        let hit = ground(l0, mu);
        let len = hit.unwrap_or_else(|| exit(l0, mu, RT));
        let lo = -l0 * mu;
        let (mut l, mut tr) = ([[0f32; N]; 3], [1f32; N]);
        let mut t0 = 0.0;
        for k in 0..steps {
            let t1 = knot(k + 1, steps, len, lo);
            let (t, dt) = (0.5 * (t0 + t1), (t1 - t0) as f32);
            t0 = t1;
            let q: D3 = std::array::from_fn(|i| p[i] + r.d[i] * t);
            let g = at(q, r.d, sun);
            let d = self.a.density(g.h);
            let mut s = [[0f32; N]; 3];
            self.source(q, r, sun, direct, m, &d, &g, &mut s);
            let ext = self.a.extinction(&d);
            let st = vexp(ext.map(|e| -e * dt));
            for i in 0..N {
                let x = ext[i] * dt;
                let k = if x < 0.02 { 1.0 - x * (0.5 - x / 6.0) } else { (1.0 - st[i]) / x };
                for (l, s) in l.iter_mut().zip(&s) {
                    l[i] += tr[i] * s[i] * dt * k;
                }
                tr[i] *= st[i];
            }
        }
        let g = hit.map(|t| {
            let q: D3 = std::array::from_fn(|i| p[i] + r.d[i] * t);
            dot(q, sun) / dot(q, q).sqrt()
        });
        (l, tr, g)
    }

    /// `Atmos::solve` の偏光つき
    fn solve(&mut self) {
        let mut total = vec![[[0f32; N]; NP]; NH * NX];
        let mut prev: Option<(Vec<MomP>, Vec<V>)> = None;
        for order in 1..=ORDERS {
            let next: Vec<(MomP, V)> = (0..NH * NX)
                .into_par_iter()
                .map(|n| {
                    let (h, chi) = (height(n / NX), chi_node(n % NX));
                    let p = [0.0, 0.0, R0 + h.max(0.001)];
                    let sun = [chi.sin(), 0.0, chi.cos()];
                    let eh = horizon(p[2]).asin();
                    let mut mom = [[0f32; N]; NP];
                    let mut irr = [0f32; N];
                    if chi > 126f64.to_radians() {
                        return (mom, irr);
                    }
                    for j in 0..2 * NE {
                        let edge = |k: usize| {
                            let s = (k as f64 / NE as f64).powi(3);
                            if j < NE { eh + (PI / 2.0 - eh) * s } else { eh - (PI / 2.0 + eh) * s }
                        };
                        let k = j % NE;
                        let (s0, s1) = (edge(k).sin(), edge(k + 1).sin());
                        let z = 0.5 * (s0 + s1);
                        let w = ((s1 - s0).abs() / (2 * NA) as f64) as f32;
                        for i in 0..NA {
                            let r = ray(z.asin(), PI * (i as f64 + 0.5) / NA as f64);
                            let (mut l, tr, g) = self.march(p, &r, sun, order == 1, prev.as_ref().map(|p| p.0.as_slice()), STEPS);
                            if let Some(mg) = g {
                                let k = ALBEDO / std::f32::consts::PI;
                                if let Some((_, e)) = &prev {
                                    let (i, f) = chi_index(mg.acos());
                                    for q in 0..N {
                                        l[0][q] += tr[q] * k * (e[i][q] * (1.0 - f) + e[i + 1][q] * f);
                                    }
                                } else if let Some((t, part)) = self.a.sun(0.0, mg) {
                                    for q in 0..N {
                                        l[0][q] += tr[q] * k * t[q] * part * mg.max(0.0) as f32;
                                    }
                                }
                            }
                            let (x, z) = (r.d[0] as f32, r.d[2] as f32);
                            let f = [1.0, x, z, x * x, z * z, x * z];
                            let (a, b) = (r.a.map(|v| v as f32), r.b.map(|v| v as f32));
                            // C = (I + Q)/2 aaᵀ + (I − Q)/2 bbᵀ + U/2 (abᵀ + baᵀ)
                            let t = [(0, 0), (2, 2), (0, 2)].map(|(i, j)| {
                                let (aa, bb) = (0.5 * a[i] * a[j], 0.5 * b[i] * b[j]);
                                [aa + bb, aa - bb, 0.5 * (a[i] * b[j] + b[i] * a[j])]
                            });
                            for q in 0..N {
                                let v = l[0][q] * w;
                                for (m, f) in mom.iter_mut().zip(f) {
                                    m[q] += v * f;
                                }
                                for (m, t) in mom[NM..].iter_mut().zip(&t) {
                                    m[q] += w * (t[0] * l[0][q] + t[1] * l[1][q] + t[2] * l[2][q]);
                                }
                                if z > 0.0 {
                                    irr[q] += v * z * 4.0 * std::f32::consts::PI;
                                }
                            }
                        }
                    }
                    (mom, irr)
                })
                .collect();
            for (n, (m, _)) in next.iter().enumerate() {
                let k: V = match &prev {
                    Some((p, _)) if order == ORDERS => std::array::from_fn(|q| {
                        let r = if p[n][0][q] > 0.0 { (m[0][q] / p[n][0][q]).clamp(0.0, 0.8) } else { 0.0 };
                        1.0 / (1.0 - r)
                    }),
                    _ => [1.0; N],
                };
                for (t, m) in total[n].iter_mut().zip(m) {
                    for q in 0..N {
                        t[q] += m[q] * k[q];
                    }
                }
            }
            prev = Some((next.iter().map(|v| v.0).collect(), next.iter().take(NX).map(|v| v.1).collect()));
        }
        self.ms = total;
    }

    /// 高さ altitude（m）から、太陽の高さ elev のときに、高さ e・太陽からの方位 az（太陽の左回り）の向きに見える空の（I, Q, U）。
    /// Q は水平の向き（左回り）の振動が縦より多い分、U はその軸から −d × a の側へ 45° の向きの分
    fn stokes(&self, altitude: f64, elev: f64, e: f64, az: f64) -> [V; 3] {
        let p = [0.0, 0.0, R0 + (altitude / 1000.0).clamp(0.001, 99.999)];
        self.march(p, &ray(e, az), [elev.cos(), 0.0, elev.sin()], true, Some(&self.ms), VIEW_STEPS).0
    }

    /// GPU の表: [高さ PH][方位 PW][PN]。どれも明るさとの比
    pub fn table(&self, elev: f32, altitude: f32) -> Vec<f32> {
        let rgb = |v: &V| {
            let x = crate::sky::spec_xyz(v);
            XYZ_TO_REC709.map(|m| m[0] * x[0] + m[1] * x[1] + m[2] * x[2])
        };
        // 比にして、偏りの割合が 1 を超えないようにする（超えるのは、RGB で明るさがほとんど 0 の成分だけ）
        let ratio = |i: f32, q: f32, u: f32| {
            if !(i > 1e-12) {
                return (0.0, 0.0);
            }
            let k = 1.0 / i.max((q * q + u * u).sqrt());
            (q * k, u * k)
        };
        (0..PW * PH)
            .into_par_iter()
            .flat_map_iter(|n| {
                let l = (n / PW) as f64 / (PH - 1) as f64 * 2.0 - 1.0;
                let s = self.stokes(altitude as f64, elev as f64, (l * l).copysign(l) * PI / 2.0, PI * (n % PW) as f64 / (PW - 1) as f64);
                let mut o = [0f32; PN];
                let c = [rgb(&s[0]), rgb(&s[1]), rgb(&s[2])];
                for i in 0..3 {
                    (o[i], o[3 + i]) = ratio(c[0][i], c[1][i], c[2][i]);
                }
                for i in 0..N {
                    (o[6 + i], o[6 + N + i]) = ratio(s[0][i], s[1][i], s[2][i]);
                }
                o
            })
            .collect()
    }
}

/// 1 つの空の偏りの表を決めるもの
#[derive(Clone, Debug, PartialEq)]
pub struct PolSky {
    air: Air,
    elev: f32,
    altitude: f32,
    /// 太陽の方位（rad。+x から左回り）
    pub az: f32,
}

impl PolSky {
    pub fn new(sky: &Sky) -> PolSky {
        let i = sky.input();
        if sky.kind <= SKY_HOSEK {
            // Preetham・Hosek-Wilkie は、濁り（空気と塵の光学的厚さの和 ÷ 空気の分）から塵の量を決める
            let d = i.sun_direction;
            let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
            let air = Air { air: 1.0, aerosol: turbidity_aerosol(i.turbidity), ozone: 1.0, strat: 1.0 };
            return PolSky { air, elev: (d[2] / l).clamp(-1.0, 1.0).asin(), altitude: 0.0, az: d[1].atan2(d[0]) };
        }
        PolSky::at(i, sky.p[6], sky.p[7])
    }
    /// 月夜の空に足した、沈んだ太陽の空
    pub fn dusk(sky: &Sky, n: &crate::night::Night) -> Option<PolSky> {
        let d = n.info.sun_dir;
        let (elev, rot) = crate::sky::simplify_sun(n.info.sun_elevation as f32, d[0].atan2(d[1]) as f32);
        (n.uniform[7][2] != 0.0).then(|| PolSky::at(sky.input(), elev, rot))
    }
    /// rot は `Sky::p` の 7。太陽は、sky.rs の表の真ん中（−φ − 90° + rot = 180°）にある
    fn at(i: &crate::sky::SkyInput, elev: f32, rot: f32) -> PolSky {
        let air = Air { air: i.air_density, aerosol: i.aerosol_density, ozone: i.ozone_density, strat: i.twilight.unwrap_or(1.0) };
        PolSky { air, elev, altitude: i.altitude, az: rot - 1.5 * std::f32::consts::PI }
    }
    /// GPU の表（`PolAtmos::table`）
    pub fn table(&self) -> Vec<f32> {
        PolAtmos::get(self.air).table(self.elev, self.altitude)
    }
}

/// 濁りの値になる、塵の倍率（560 nm）
fn turbidity_aerosol(t: f32) -> f32 {
    let c = crate::sky::ms::scatter();
    let (mut air, mut aer) = (0.0, 0.0);
    for k in 0..1000 {
        let d = crate::sky::ms::densities((k as f32 + 0.5) * 0.1);
        air += d[0] * c.air[9];
        aer += d[1] * (c.aer_sca[9] + c.aer_abs[9]);
    }
    ((t - 1.0).max(0.0) * air / aer).min(20.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: Air = Air { air: 1.0, aerosol: 1.0, ozone: 1.0, strat: 1.0 };

    struct Rng(u64);
    impl Rng {
        fn f(&mut self) -> f64 {
            let s = self.0;
            self.0 = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let x = (((s >> 18) ^ s) >> 27) as u32;
            (x.rotate_right((s >> 59) as u32) as f64 + 0.5) / 4294967296.0
        }
    }

    fn unit(v: D3) -> D3 {
        let l = dot(v, v).sqrt();
        v.map(|x| x / l)
    }
    fn cross(a: D3, b: D3) -> D3 {
        [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
    }
    fn sphere(g: &mut Rng) -> D3 {
        let (z, f) = (2.0 * g.f() - 1.0, 2.0 * PI * g.f());
        let s = (1.0 - z * z).sqrt();
        [s * f.cos(), s * f.sin(), z]
    }
    /// 向き d に垂直な、ばらばらな向き
    fn perp(d: D3, g: &mut Rng) -> D3 {
        loop {
            let v = sphere(g);
            let c = cross(d, v);
            if dot(c, c) > 0.01 {
                return unit(c);
            }
        }
    }

    /// 独立な答え（1 波長、モンテカルロ）: 偏光板を通して見る光を、逆向きにたどる。持つのはストークスベクトルでも行列でもなく、
    /// 1 本の光の電場の向き E だけ。双極子は E に垂直な側へ多く散り（1 − (E·ω)²）、散った光の電場は E を ω に垂直な面に写したもの。
    /// 太陽の光は、散る点ごとに、その点の E で見た分を足す。4 つの向きの偏光板の値の差から Q と U を求める。
    /// 戻り値: (I, Q / I, U / I, Q / I の標準誤差)
    fn reference(a: &Atmos, q: usize, elev: f64, r: &Ray, paths: usize) -> (f64, f64, f64, f64) {
        let sun = [elev.cos(), 0.0, elev.sin()];
        let sca = [a.c.air[q] as f64, a.c.aer_sca[q] as f64, a.strat[q] as f64];
        let light = |h: f64, mus: f64| a.sun_column(h, mus).map_or(0.0, |(x, part)| (-a.extinction_true(&x)[q] as f64).exp() * part as f64);
        let sig = |h: f64| {
            let d = a.density(h).map(|v| v as f64);
            ([d[0] * sca[0], d[1] * sca[1], d[3] * sca[2]], a.extinction_true(&a.density(h))[q] as f64)
        };
        let dip = DIP as f64;
        let m = 4096;
        let run = |k: usize| {
            let mut g = Rng((k as u64 + 1).wrapping_mul(0x9e3779b97f4a7c15));
            g.f();
            let mut sum = [0f64; 4];
            for n in 0..paths / m {
                let i = n % 4;
                let e0: D3 = std::array::from_fn(|k| match i {
                    0 => r.a[k],
                    1 => r.b[k],
                    2 => (r.a[k] + r.b[k]) * std::f64::consts::FRAC_1_SQRT_2,
                    _ => (r.a[k] - r.b[k]) * std::f64::consts::FRAC_1_SQRT_2,
                });
                let (mut p, mut d, mut e, mut w) = ([0.0, 0.0, R0 + 0.001], r.d, e0, 1.0);
                for first in 0..60 {
                    let l0 = dot(p, p).sqrt();
                    let mu = dot(p, d) / l0;
                    let hit = ground(l0, mu);
                    let len = hit.unwrap_or_else(|| exit(l0, mu, RT));
                    let steps = 100;
                    let mut acc = [0f64; 101];
                    let mut t0 = 0.0;
                    for i in 0..steps {
                        let t1 = knot(i + 1, steps, len, -l0 * mu);
                        let t = 0.5 * (t0 + t1);
                        acc[i + 1] = acc[i] + sig((l0 * l0 + t * t + 2.0 * l0 * mu * t).sqrt() - R0).1 * (t1 - t0);
                        t0 = t1;
                    }
                    let pass = (-acc[steps]).exp();
                    if hit.is_some() && g.f() < pass {
                        if first == 0 {
                            break; // 表にも、見えている地面の照り返しは入れていない
                        }
                        let nn = unit(std::array::from_fn(|i| p[i] + d[i] * len));
                        p = nn.map(|v| v * (R0 + 1e-6));
                        let mus = dot(nn, sun);
                        w *= ALBEDO as f64;
                        // 偏光板を通した値なので、偏りのない光は半分
                        sum[i] += 0.5 * w * mus.max(0.0) / PI * light(0.0, mus);
                        d = unit(std::array::from_fn({
                            let s = sphere(&mut g);
                            move |i| nn[i] + s[i] * 0.999999
                        }));
                        e = perp(d, &mut g);
                        continue;
                    }
                    let x = -(1.0 - g.f() * (1.0 - pass)).ln();
                    let i0 = acc[1..=steps].partition_point(|&v| v < x).min(steps - 1);
                    let f = ((x - acc[i0]) / (acc[i0 + 1] - acc[i0]).max(1e-30)).clamp(0.0, 1.0);
                    let (a0, a1) = (knot(i0, steps, len, -l0 * mu), knot(i0 + 1, steps, len, -l0 * mu));
                    if hit.is_none() {
                        w *= 1.0 - pass;
                    }
                    let t = a0 + (a1 - a0) * f;
                    p = std::array::from_fn(|i| p[i] + d[i] * t);
                    let l = dot(p, p).sqrt();
                    let (s, ext) = sig(l - R0);
                    let ss = s[0] + s[1] + s[2];
                    w *= ss / ext;
                    let cs = dot(d, sun);
                    let es = dot(e, sun);
                    let ray = dip * 3.0 / (16.0 * PI) * (1.0 - es * es) + (1.0 - dip) / (8.0 * PI);
                    let ph = (s[0] * ray + 0.5 * (s[1] * hg(G_AER, cs as f32) as f64 + s[2] * hg(G_STR, cs as f32) as f64)) / ss;
                    sum[i] += w * ph * light((l - R0).max(0.0), dot(p, sun) / l);
                    let u = g.f() * ss;
                    if u < s[0] {
                        if g.f() < dip {
                            // 双極子: 1 − (E·ω)² に比べて選ぶ
                            let o = loop {
                                let o = sphere(&mut g);
                                if g.f() < 1.0 - dot(e, o).powi(2) {
                                    break o;
                                }
                            };
                            let c = dot(e, o);
                            e = unit(std::array::from_fn(|i| e[i] - c * o[i]));
                            d = o;
                        } else {
                            d = sphere(&mut g);
                            e = perp(d, &mut g);
                        }
                    } else {
                        let gg = if u < s[0] + s[1] { G_AER } else { G_STR } as f64;
                        let k = (1.0 - gg * gg) / (1.0 - gg + 2.0 * gg * g.f());
                        let c = (1.0 + gg * gg - k * k) / (2.0 * gg);
                        let t = perp(d, &mut g);
                        let sn = (1.0 - c * c).max(0.0).sqrt();
                        let o: D3 = std::array::from_fn(|i| d[i] * c + t[i] * sn);
                        // 塵: 前への細い散乱（デルタ M 法で除く割合 g³）だけ偏りを保つ
                        if g.f() < gg * gg {
                            let c = dot(e, o);
                            let v: D3 = std::array::from_fn(|i| e[i] - c * o[i]);
                            e = if dot(v, v) > 1e-6 { unit(v) } else { perp(o, &mut g) };
                        } else {
                            e = perp(o, &mut g);
                        }
                        d = o;
                    }
                    if w < 0.05 {
                        let k = (w / 0.05).max(0.05);
                        if g.f() >= k {
                            break;
                        }
                        w /= k;
                    }
                }
            }
            sum
        };
        let s: Vec<[f64; 4]> = (0..m).into_par_iter().map(run).collect();
        let n = (paths / m * m / 4) as f64;
        let t: [f64; 4] = std::array::from_fn(|i| s.iter().map(|v| v[i]).sum::<f64>() / n);
        let i = 0.5 * (t[0] + t[1] + t[2] + t[3]);
        let q = (t[0] - t[1]) / i;
        // 組ごとの値のばらつきから
        let per = n / m as f64;
        let var = s.iter().map(|v| ((v[0] - v[1]) / per - q * i).powi(2)).sum::<f64>() / m as f64;
        (i, q, (t[2] - t[3]) / i, (var / m as f64).sqrt() / i)
    }

    /// 比べる向き: 高さ, 太陽からの方位
    const DIRS: [(f64, f64); 6] = [(90.0, 90.0), (60.0, 180.0), (45.0, 90.0), (20.0, 60.0), (10.0, 180.0), (5.0, 90.0)];

    /// 独立な答えとの比べ（塵なしと、塵あり）
    #[test]
    fn matches_field_monte_carlo() {
        let mut ok = true;
        for (name, air, tol) in [("塵なし", Air { aerosol: 0.0, strat: 0.0, ..CLEAR }, 0.004), ("塵あり", CLEAR, 0.018)] {
            let t = std::time::Instant::now();
            let a = PolAtmos::new(air);
            println!("{name}: 大気を解く {:.2} 秒", t.elapsed().as_secs_f64());
            for elev in [40.0f64, 5.0] {
                for (e, az) in DIRS {
                    for q in [3, 9, 13] {
                        let (e, az, el) = (e.to_radians(), az.to_radians(), elev.to_radians());
                        let s = a.stokes(1.0, el, e, az);
                        let (i, qq, uu, er) = reference(&a.a, q, el, &ray(e, az), 1 << 17);
                        let (sq, su) = ((s[1][q] / s[0][q]) as f64, (s[2][q] / s[0][q]) as f64);
                        println!(
                            "太陽 {elev:>2}° 高さ {:>2.0}° 方位 {:>3.0}° {:.0} nm: I の比 {:.3}  Q {sq:+.3}（答え {qq:+.3}） U {su:+.3}（{uu:+.3}） ±{er:.3}",
                            e.to_degrees(), az.to_degrees(), spec_lambda(q), s[0][q] as f64 / i
                        );
                        let t = tol + 4.0 * er;
                        ok &= (sq - qq).abs() < t && (su - uu).abs() < t;
                    }
                }
            }
        }
        assert!(ok);
    }

    /// 偏りの割合の最大と、中立点（太陽と反対の側の、偏りが 0 になる所）
    #[test]
    fn neutral_points() {
        let t = std::time::Instant::now();
        let a = PolAtmos::new(CLEAR);
        a.table(0.5, 1.0);
        println!("解くのと表で {:.2} 秒", t.elapsed().as_secs_f64());
        for elev in [5.0f64, 20.0, 40.0] {
            // 太陽を通る縦の面の上（az = 0 と 180）では U = 0。Q の符号が変わる所を、太陽からの角度で
            let el = elev.to_radians();
            let f = |t: f64| {
                let (e, az) = if t <= 90.0 { (t, 0.0) } else { (180.0 - t, PI) };
                let s = a.stokes(1.0, el, e.to_radians(), az);
                [3, 9, 13].map(|q| s[1][q] / s[0][q])
            };
            let mut z = [vec![], vec![], vec![]];
            let mut mx = [0f32; 3];
            let mut p = f(1.0);
            for i in 2..358 {
                let v = f(i as f64 * 0.5);
                for k in 0..3 {
                    if p[k] * v[k] < 0.0 {
                        z[k].push(i as f64 * 0.5 - elev);
                    }
                    mx[k] = mx[k].max(v[k]);
                }
                p = v;
            }
            println!("太陽 {elev}°: 中立点（太陽からの角度）{z:?} 最大 {mx:.2?}");
        }
    }
}
