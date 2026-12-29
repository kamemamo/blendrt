//! 薄明の空（段階 39）: 球の大気の中を何度も散乱した光を、太陽がどの高さにあっても同じ計算で求める。
//!
//! Sky Texture の Multiple Scattering（`sky.rs` の `ms`）は、2 回以上散乱した光を「その場所での太陽の高さだけの式」で
//! 足している。昼はよく合うが、太陽が沈むと、照らされた空から届く光だけになるので、式では表せない。ここでは、
//!
//! 1. 1 回散乱した光を、地球の影と太陽の円盤の大きさ（半影）を入れて、そのまま積分する
//! 2. 「高さ × その場所での太陽の天頂角」の格子で、次の散乱の光を 1 回ぶんずつ求めて足す（大気は太陽の向きを軸に
//!    対称なので、この 2 つで場所が決まる）。届く光の向きの偏りは 2 次のモーメントまで持つ。空気の散乱の位相関数は
//!    2 次までしかないので、これで厳密。塵の、前へ細く散乱する分は「散乱しなかった」とみなして消散を減らし、残りを 2 次で
//!    表す（デルタ M 法、Wiscombe 1977）。1 回の散乱には本当の位相関数を使う（Nakajima & Tanaka 1988 の TMS 法）
//!
//! 格子は太陽の高さによらないので、大気の設定が同じ間は使い回し、空の表だけを作り直す。
//! 最後に、塵の前方散乱による低い空への残照のにじみを足す（`spread`）。確かめはこのファイルのテスト: 位相関数を近似しないモンテカルロと、
//! 測定値（水平面の照度、天頂の明るさ）。
//!
//! 空気・塵・オゾンの係数は `ms` と同じ。成層圏の塵の層（火山の噴煙の名残り）だけを足した。光の曲がり（大気差）は入れない。

/// 青空の偏り（段階 123）
pub mod pol;

use crate::sky::{LUT_H, LUT_W, SPEC_N as N, SkySpec, spec_lambda};
use rayon::prelude::*;
use std::f64::consts::PI;
use std::sync::{Arc, Mutex};

const R0: f64 = crate::sky::ms::EARTH_RADIUS as f64;
const TOP: f64 = 100.0;
const RT: f64 = R0 + TOP;
const ALBEDO: f32 = 0.3;
/// 太陽の視半径（ラジアン）。地球の影のふちをぼかす
const SUN_R: f64 = 0.004654;
/// 塵の散乱の偏り（HG の g）: 対流圏は `ms` と同じ。成層圏の硫酸の粒は、半径 0.2〜0.3 µm で 0.7 ほど
const G_AER: f32 = 0.8;
const G_STR: f32 = 0.7;
/// 前へまっすぐ進んだとみなす割合（g の 3 乗）
const F_AER: f32 = G_AER * G_AER * G_AER;
const F_STR: f32 = G_STR * G_STR * G_STR;
/// 成層圏の塵: 高さ 20 km を中心に σ 3 km。倍率 1 で、560 nm の光学的厚さ 0.0025（噴火のない年）。ピナトゥボ山の噴火の
/// 後は 0.1〜0.15（倍率 40〜60）。波長の −1.3 乗
pub const STRAT_TAU: f64 = 0.0025;
const STRAT_H: f64 = 20.0;
const STRAT_S: f64 = 3.0;

/// 高さの表の数（0〜100 km）
const ND: usize = 2049;
/// 太陽へ向かう光の、通り抜ける量の表（高さ × 向き）
const TH: usize = 96;
const TU: usize = 256;
/// 多重散乱の格子（高さ）と、積分の向き（高さの上下それぞれ・方位の半分）・歩数・回数
const NH: usize = 24;
const NE: usize = 14;
const NA: usize = 6;
const STEPS: usize = 20;
const ORDERS: usize = 5;
/// 空の表の 1 画素の歩数
const VIEW_STEPS: usize = 96;
/// モーメント: 平均 J, 流れ Fx・Fz, 2 次 Mxx・Mzz・Mxz（x は太陽の側の水平、z は真上。J = Mxx + Myy + Mzz）
const NM: usize = 6;

type V = [f32; N];
type D3 = [f64; 3];
type Mom = [V; NM];

/// 大気の設定: 空気・塵・オゾンの倍率（Sky Texture）と、成層圏の塵の倍率
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Air {
    pub air: f32,
    pub aerosol: f32,
    pub ozone: f32,
    pub strat: f32,
}

/// 解いた大気。太陽の高さにはよらない
pub struct Atmos {
    key: Air,
    c: crate::sky::ms::Scatter,
    strat: V,
    /// 高さごとの密度: 空気, 塵, オゾン, 成層圏の塵
    dens: Vec<[f32; 4]>,
    /// 太陽へ向かう光が通る量（密度の線積分）
    col: Vec<[f32; 4]>,
    /// 2 回以上散乱する光の源（モーメント）: [高さ][天頂角]
    ms: Vec<Mom>,
}

#[inline(always)]
fn dot(a: D3, b: D3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// e^x（18 波長をまとめて。誤差 2e-7 ほど）
#[inline(always)]
fn vexp(a: V) -> V {
    let mut o = [0f32; N];
    for i in 0..N {
        let t = a[i].clamp(-86.0, 86.0) * std::f32::consts::LOG2_E;
        let f = (t + 0.5).floor();
        let x = t - f;
        // 2^x（−0.5〜0.5、Cephes の exp2f の係数）
        let p =
            1.0 + x * (0.693_147_2 + x * (0.240_226_48 + x * (0.055_503_325 + x * (0.009_618_437 + x * (0.001_339_887_4 + x * 0.000_153_533_6)))));
        o[i] = p * f32::from_bits(((f as i32 + 127) << 23) as u32);
    }
    o
}

/// 中心からの距離 r・向きの cos mu から、半径 rad の球を出る（外へ）までの距離
#[inline(always)]
fn exit(r: f64, mu: f64, rad: f64) -> f64 {
    -r * mu + (r * r * (mu * mu - 1.0) + rad * rad).max(0.0).sqrt()
}
/// 地面に当たるまでの距離（当たらなければ None）
#[inline(always)]
fn ground(r: f64, mu: f64) -> Option<f64> {
    let d = r * r * (mu * mu - 1.0) + R0 * R0;
    (mu < 0.0 && d > 0.0).then(|| (-r * mu - d.sqrt()).max(0.0))
}
/// 高さ r から見た地平線の向きの cos（地平線は、高いほど水平より下になる）
#[inline(always)]
fn horizon(r: f64) -> f64 {
    -(1.0 - (R0 / r).powi(2)).max(0.0).sqrt()
}

/// 長さ len の道の k / n の点。一番低い所（始点から lo）のまわりを細かく刻む
#[inline(always)]
fn knot(k: usize, n: usize, len: f64, lo: f64) -> f64 {
    let len = len.max(0.0);
    let lo = lo.clamp(0.0, len);
    // 低い所から両側へ 2 乗で離す。歩数は長さの平方根で分ける
    let (a, b) = (lo.sqrt(), (len - lo).sqrt());
    let s = (a + b) * k as f64 / n as f64 - a;
    lo + s * s.abs()
}

/// 天頂角（度）の格子。薄明で明るさが急に変わる 80〜114° を細かくする
const SEG: [(f64, f64, usize); 4] = [(0.0, 80.0, 16), (80.0, 114.0, 85), (114.0, 126.0, 12), (126.0, 180.0, 6)];
const NX: usize = 16 + 85 + 12 + 6 + 1;
fn chi_node(i: usize) -> f64 {
    let mut i = i;
    for (a, b, n) in SEG {
        if i < n {
            return (a + (b - a) * i as f64 / n as f64).to_radians();
        }
        i -= n;
    }
    PI
}
#[inline(always)]
fn chi_index(chi: f64) -> (usize, f32) {
    let d = chi.to_degrees();
    let mut base = 0;
    for (a, b, n) in SEG {
        if d < b {
            let x = ((d - a) / (b - a) * n as f64).max(0.0);
            let k = (x as usize).min(n - 1);
            return (base + k, (x - k as f64) as f32);
        }
        base += n;
    }
    (NX - 2, 1.0)
}
fn height(i: usize) -> f64 {
    TOP * (i as f64 / (NH - 1) as f64).powi(2)
}

/// 点での向き: 高さ, 太陽の天頂角の cos, 見る向きの真上の成分, 太陽の側の水平の成分
#[derive(Clone, Copy)]
struct At {
    h: f64,
    mus: f64,
    z: f32,
    x: f32,
}
#[inline(always)]
fn at(p: D3, dir: D3, sun: D3) -> At {
    let r = dot(p, p).sqrt();
    let up = p.map(|v| v / r);
    let mus = dot(up, sun).clamp(-1.0, 1.0);
    let z = dot(up, dir);
    let sx = (1.0 - mus * mus).sqrt();
    let x = if sx > 1e-6 { (dot(dir, sun) - z * mus) / sx } else { 0.0 };
    At { h: (r - R0).max(0.0), mus, z: z as f32, x: x as f32 }
}

#[inline(always)]
fn hg(g: f32, c: f32) -> f32 {
    let d = 1.0 + g * g - 2.0 * g * c;
    (1.0 - g * g) / (4.0 * std::f32::consts::PI * d * d.sqrt())
}
#[inline(always)]
fn rayleigh(c: f32) -> f32 {
    3.0 / (16.0 * std::f32::consts::PI) * (1.0 + c * c)
}

/// 届く光のモーメントから、位相関数との積分: (空気, 対流圏の塵, 成層圏の塵) の係数の組（J, Fx, Fz, Mxx, Mzz, Mxz に掛ける）
#[inline(always)]
fn phase_weights(a: &At) -> [[f32; NM]; 3] {
    let (x, z) = (a.x, a.z);
    let y2 = (1.0 - x * x - z * z).max(0.0);
    // ωᵀMω = y² J + (x² − y²) Mxx + (z² − y²) Mzz + 2xz Mxz
    let q = [y2, 0.0, 0.0, x * x - y2, z * z - y2, 2.0 * x * z];
    let r: [f32; NM] = std::array::from_fn(|i| 0.75 * (q[i] + if i == 0 { 1.0 } else { 0.0 }));
    // 塵: 前へ進んだ分を除いた残り（散乱の量も 1 − f に減る）
    let h = |g: f32, f: f32| -> [f32; NM] {
        let (a0, a1, a2) = (1.0 - f, 3.0 * (g - f), 5.0 * (g * g - f));
        std::array::from_fn(|i| match i {
            0 => a0 + a2 * (1.5 * q[0] - 0.5),
            1 => a1 * x,
            2 => a1 * z,
            _ => a2 * 1.5 * q[i],
        })
    };
    [r, h(G_AER, F_AER), h(G_STR, F_STR)]
}

impl Atmos {
    /// 大気を解く。前と同じ設定なら、前の結果を返す
    pub fn get(key: Air) -> Arc<Atmos> {
        static LAST: Mutex<Option<Arc<Atmos>>> = Mutex::new(None);
        let mut l = LAST.lock().unwrap();
        if let Some(a) = l.as_ref().filter(|a| a.key == key) {
            return a.clone();
        }
        let a = Arc::new(Atmos::new(key));
        *l = Some(a.clone());
        a
    }

    fn new(key: Air) -> Atmos {
        let mut a = Atmos::direct(key);
        a.solve();
        a
    }

    /// 密度と、太陽からの光の表まで（多重散乱の前）
    fn direct(key: Air) -> Atmos {
        let c = crate::sky::ms::scatter();
        let k = key.strat as f64 * STRAT_TAU / (STRAT_S * (2.0 * PI).sqrt());
        let dens = (0..ND)
            .map(|i| {
                let h = TOP * i as f64 / (ND - 1) as f64;
                let d = crate::sky::ms::densities(h as f32);
                let s = k * (-0.5 * ((h - STRAT_H) / STRAT_S).powi(2)).exp();
                [d[0] * key.air, d[1] * key.aerosol, d[2] * key.ozone, s as f32]
            })
            .collect();
        let strat = std::array::from_fn(|i| (560.0 / spec_lambda(i)).powf(1.3));
        let mut a = Atmos { key, c, strat, dens, col: Vec::new(), ms: Vec::new() };
        a.col = (0..TH * TU)
            .into_par_iter()
            .map(|i| {
                let r = R0 + TOP * ((i / TU) as f64 / (TH - 1) as f64).powi(2);
                // 大気の外までの距離で刻む（Bruneton 2008 と同じ）。地平線の向きが端にくる
                let (dmin, dmax) = (RT - r, (r * r - R0 * R0).max(0.0).sqrt() + (RT * RT - R0 * R0).sqrt());
                let d = dmin + (dmax - dmin) * (i % TU) as f64 / (TU - 1) as f64;
                let mu = if d < 1e-9 { 1.0 } else { ((RT * RT - r * r - d * d) / (2.0 * r * d)).clamp(horizon(r), 1.0) };
                a.column(r, mu, d, 256)
            })
            .collect();
        a
    }

    #[inline(always)]
    fn density(&self, h: f64) -> [f32; 4] {
        let x = (h / TOP * (ND - 1) as f64).clamp(0.0, (ND - 1) as f64);
        let k = (x as usize).min(ND - 2);
        let t = (x - k as f64) as f32;
        let (a, b) = (&self.dens[k], &self.dens[k + 1]);
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    }

    /// 道に沿った密度の積分
    fn column(&self, r: f64, mu: f64, len: f64, n: usize) -> [f32; 4] {
        let mut s = [0f64; 4];
        let lo = -r * mu;
        for k in 0..n {
            let (a, b) = (knot(k, n, len, lo), knot(k + 1, n, len, lo));
            let t = 0.5 * (a + b);
            let d = self.density((r * r + t * t + 2.0 * r * mu * t).sqrt() - R0);
            for i in 0..4 {
                s[i] += d[i] as f64 * (b - a);
            }
        }
        s.map(|v| v as f32)
    }

    /// 消散係数 × 密度（か、通った量）。前へ散乱した分は失われないとみなす
    #[inline(always)]
    fn extinction(&self, d: &[f32; 4]) -> V {
        self.extinction_of(d, 1.0 - F_AER, 1.0 - F_STR)
    }
    /// 前へ散乱した分も失われる、本当の消散（太陽の円盤そのものを見るとき）
    fn extinction_true(&self, d: &[f32; 4]) -> V {
        self.extinction_of(d, 1.0, 1.0)
    }
    #[inline(always)]
    fn extinction_of(&self, d: &[f32; 4], ka: f32, ks: f32) -> V {
        let c = &self.c;
        let mut o = [0f32; N];
        for i in 0..N {
            o[i] = d[0] * c.air[i] + d[1] * (c.aer_sca[i] * ka + c.aer_abs[i]) + d[2] * c.ozone[i] + d[3] * self.strat[i] * ks;
        }
        o
    }

    /// 高さ h・太陽の天頂角の cos mus の点に届く太陽の光の割合（円盤が地平線に隠れる分も）。届かなければ None
    #[inline(always)]
    fn sun(&self, h: f64, mus: f64) -> Option<(V, f32)> {
        self.sun_column(h, mus).map(|(x, part)| (vexp(self.extinction(&x).map(|v| -v)), part))
    }
    /// 太陽の光が通った量と、円盤の見えている割合
    #[inline(always)]
    fn sun_column(&self, h: f64, mus: f64) -> Option<([f32; 4], f32)> {
        let r = R0 + h;
        let muh = horizon(r);
        // 地平線より上にどれだけ離れているか（角度を、sin の差で近似）
        let s = (1.0 - muh * muh).sqrt();
        let above = (mus - muh) / s.max(1e-3) / SUN_R;
        if above <= -1.0 {
            return None;
        }
        let part = if above >= 1.0 { 1.0 } else { 0.5 + (above * (1.0 - above * above).max(0.0).sqrt() + above.asin()) / PI };
        let mu = mus.max(muh);
        let (dmin, dmax) = (RT - r, (r * r - R0 * R0).max(0.0).sqrt() + (RT * RT - R0 * R0).sqrt());
        let u = ((exit(r, mu, RT) - dmin) / (dmax - dmin)).clamp(0.0, 1.0) * (TU - 1) as f64;
        let v = (h / TOP).clamp(0.0, 1.0).sqrt() * (TH - 1) as f64;
        let (i, j) = ((u as usize).min(TU - 2), (v as usize).min(TH - 2));
        let (fu, fv) = ((u - i as f64) as f32, (v - j as f64) as f32);
        let g = |j: usize, i: usize| &self.col[j * TU + i];
        let (a, b, c, d) = (g(j, i), g(j, i + 1), g(j + 1, i), g(j + 1, i + 1));
        let x: [f32; 4] = std::array::from_fn(|k| (a[k] * (1.0 - fu) + b[k] * fu) * (1.0 - fv) + (c[k] * (1.0 - fu) + d[k] * fu) * fv);
        Some((x, part as f32))
    }

    /// 太陽の光が 1 回散乱する源（太陽の放射照度 1 のとき）に、密度を掛けたもの。cs は太陽の向きとの cos
    #[inline(always)]
    fn source_direct(&self, p: &At, d: &[f32; 4], cs: f32, o: &mut V) {
        if let Some((t, part)) = self.sun(p.h, p.mus) {
            let c = &self.c;
            let (r, a, s) = (d[0] * rayleigh(cs) * part, d[1] * hg(G_AER, cs) * part, d[3] * hg(G_STR, cs) * part);
            for i in 0..N {
                o[i] += t[i] * (r * c.air[i] + a * c.aer_sca[i] + s * self.strat[i]);
            }
        }
    }

    /// 届いた散乱光（モーメントの格子 m）が散乱する源
    #[inline(always)]
    fn source_diffuse(&self, m: &[Mom], p: &At, d: &[f32; 4], o: &mut V) {
        let w = phase_weights(p);
        let v = (p.h / TOP).clamp(0.0, 1.0).sqrt() * (NH - 1) as f64;
        let j = (v as usize).min(NH - 2);
        let fv = (v - j as f64) as f32;
        let (i, fu) = chi_index(p.mus.acos());
        let q = [(j, i, (1.0 - fu) * (1.0 - fv)), (j, i + 1, fu * (1.0 - fv)), (j + 1, i, (1.0 - fu) * fv), (j + 1, i + 1, fu * fv)];
        let mut e = [[0f32; N]; 3];
        for (j, i, f) in q {
            let g = &m[j * NX + i];
            for n in 0..NM {
                let (a, b, c) = (w[0][n] * f, w[1][n] * f, w[2][n] * f);
                let g = &g[n];
                for l in 0..N {
                    e[0][l] += a * g[l];
                    e[1][l] += b * g[l];
                    e[2][l] += c * g[l];
                }
            }
        }
        let c = &self.c;
        for l in 0..N {
            o[l] += d[0] * c.air[l] * e[0][l].max(0.0) + d[1] * c.aer_sca[l] * e[1][l].max(0.0) + d[3] * self.strat[l] * e[2][l].max(0.0);
        }
    }

    /// 点 p から向き dir に見える光。direct なら太陽の光の 1 回の散乱を、m があれば格子の散乱光の散乱を足す。
    /// 戻り値: (放射輝度, 道の終わりまでの透過率, 地面に当たった点の太陽の天頂角の cos)
    fn march(&self, p: D3, dir: D3, sun: D3, direct: bool, m: Option<&[Mom]>, steps: usize) -> (V, V, Option<f64>) {
        let r = dot(p, p).sqrt();
        let mu = dot(p, dir) / r;
        let hit = ground(r, mu);
        let len = hit.unwrap_or_else(|| exit(r, mu, RT));
        let lo = -r * mu;
        let cs = dot(dir, sun) as f32;
        let (mut l, mut tr) = ([0f32; N], [1f32; N]);
        let mut t0 = 0.0;
        for k in 0..steps {
            let t1 = knot(k + 1, steps, len, lo);
            let (t, dt) = (0.5 * (t0 + t1), (t1 - t0) as f32);
            t0 = t1;
            let a = at(std::array::from_fn(|i| p[i] + dir[i] * t), dir, sun);
            let d = self.density(a.h);
            let mut s = [0f32; N];
            if direct {
                self.source_direct(&a, &d, cs, &mut s);
            }
            if let Some(m) = m {
                self.source_diffuse(m, &a, &d, &mut s);
            }
            let ext = self.extinction(&d);
            let st = vexp(ext.map(|e| -e * dt));
            for i in 0..N {
                // (1 − e^−x) / x。薄い空気では桁落ちするので級数で
                let x = ext[i] * dt;
                let k = if x < 0.02 { 1.0 - x * (0.5 - x / 6.0) } else { (1.0 - st[i]) / x };
                l[i] += tr[i] * s[i] * dt * k;
                tr[i] *= st[i];
            }
        }
        let g = hit.map(|t| {
            let q: D3 = std::array::from_fn(|i| p[i] + dir[i] * t);
            dot(q, sun) / dot(q, q).sqrt()
        });
        (l, tr, g)
    }

    /// 散乱を 1 回ずつ進めて、2 回以上散乱する光の源を足し上げる
    fn solve(&mut self) {
        // 向き: 地平線の上と下を、地平線の近くほど細かく（沈んだ太陽の残照は、地平線の上の細い帯にある）
        let mut total = vec![[[0f32; N]; NM]; NH * NX];
        let mut prev: Option<(Vec<Mom>, Vec<V>)> = None;
        for order in 1..=ORDERS {
            let next: Vec<(Mom, V)> = (0..NH * NX)
                .into_par_iter()
                .map(|n| {
                    let (h, chi) = (height(n / NX), chi_node(n % NX));
                    // 一番低い点は、地面の面の上（1 m）に置く
                    let p = [0.0, 0.0, R0 + h.max(0.001)];
                    let sun = [chi.sin(), 0.0, chi.cos()];
                    let eh = horizon(p[2]).asin();
                    let mut mom = [[0f32; N]; NM];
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
                        let (e0, e1) = (edge(k), edge(k + 1));
                        let (s0, s1) = (e0.sin(), e1.sin());
                        let z = 0.5 * (s0 + s1);
                        let c = (1.0 - z * z).sqrt();
                        let w = ((s1 - s0).abs() / (2 * NA) as f64) as f32; // 立体角 / 4π（左右は対称なので 2 倍）
                        for i in 0..NA {
                            let a = PI * (i as f64 + 0.5) / NA as f64;
                            let dir = [c * a.cos(), c * a.sin(), z];
                            let (mut l, tr, g) = self.march(p, dir, sun, order == 1, prev.as_ref().map(|p| p.0.as_slice()), STEPS);
                            if let Some(mg) = g {
                                // 地面の照り返し: 太陽の光か、前の回の散乱光
                                let k = ALBEDO / std::f32::consts::PI;
                                if let Some((_, e)) = &prev {
                                    let (i, f) = chi_index(mg.acos());
                                    for q in 0..N {
                                        l[q] += tr[q] * k * (e[i][q] * (1.0 - f) + e[i + 1][q] * f);
                                    }
                                } else if let Some((t, part)) = self.sun(0.0, mg) {
                                    for q in 0..N {
                                        l[q] += tr[q] * k * t[q] * part * mg.max(0.0) as f32;
                                    }
                                }
                            }
                            let (x, z) = (dir[0] as f32, dir[2] as f32);
                            let f = [1.0, x, z, x * x, z * z, x * z];
                            for q in 0..N {
                                let v = l[q] * w;
                                for (m, f) in mom.iter_mut().zip(f) {
                                    m[q] += v * f;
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
            // 最後の回は、この先の散乱を等比級数とみなして足す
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
            prev = Some((next.iter().map(|v| v.0).collect(), next.iter().step_by(1).take(NX).map(|v| v.1).collect()));
        }
        self.ms = total;
    }

    /// 高さ altitude（m）から、太陽の高さ elev（ラジアン）のときに向き dir（太陽は −x の側）に見える空。太陽の放射照度 1 のとき
    pub fn radiance(&self, altitude: f64, elev: f64, dir: D3) -> V {
        let p = [0.0, 0.0, R0 + (altitude / 1000.0).clamp(0.001, 99.999)];
        self.march(p, dir, [-elev.cos(), 0.0, elev.sin()], true, Some(&self.ms), VIEW_STEPS).0
    }

    /// 表の仕上げ: 塵が前へ細く散乱する光は「散乱しなかった」とみなして解いたので、地平線の残照が低い空へにじむ分が足りない。
    /// 塵は見る人のまわりの数 km にしかないので、見える空をその位相関数の分だけぼかして足す
    fn spread(&self, lut: &mut [V], altitude: f32) {
        let w = LUT_W / 2;
        let (nc, na) = (16, 12);
        let (g, f) = (G_AER as f64, F_AER as f64);
        // 角度は HG の分布から等分に取り、解くときに使った 2 次までの分を引いた重みにする
        let kernel: Vec<(f64, f64, f64, f32)> = (0..nc * na)
            .map(|i| {
                let k = (1.0 - g * g) / (1.0 - g + 2.0 * g * ((i / na) as f64 + 0.5) / nc as f64);
                let c = ((1.0 + g * g - k * k) / (2.0 * g)).clamp(-1.0, 1.0);
                let low = (1.0 - f + 3.0 * (g - f) * c + 5.0 * (g * g - f) * (1.5 * c * c - 0.5)) / (4.0 * PI);
                let a = 2.0 * PI * ((i % na) as f64 + if i / na % 2 == 0 { 0.25 } else { 0.75 }) / na as f64;
                let s = (1.0 - c * c).sqrt();
                (c, s * a.cos(), s * a.sin(), ((1.0 - low / hg(G_AER, c as f32) as f64) / f) as f32)
            })
            .collect();
        let norm = 1.0 / kernel.iter().map(|k| k.3).sum::<f32>();
        let src = lut.to_vec();
        let r = R0 + (altitude as f64 / 1000.0).clamp(0.001, 99.999);
        lut.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let l = (y as f64 + 0.5) / LUT_H as f64 * 2.0 - 1.0;
            let e = (l * l).copysign(l) * PI / 2.0;
            let col = self.column(r, e.sin(), ground(r, e.sin()).unwrap_or_else(|| exit(r, e.sin(), RT)), 64)[1];
            let k: V = std::array::from_fn(|q| 1.0 - (-col * self.c.aer_sca[q] * F_AER).exp());
            if k[0] < 1e-5 {
                return;
            }
            for (x, o) in row.iter_mut().enumerate() {
                let az = 2.0 * PI * (x as f64 + 0.5) / LUT_W as f64;
                let d = [e.cos() * az.cos(), e.cos() * az.sin(), e.sin()];
                let (u, v) = ([-az.sin(), az.cos(), 0.0], [-e.sin() * az.cos(), -e.sin() * az.sin(), e.cos()]);
                let mut sum = [0f32; N];
                for &(c, a, b, wt) in &kernel {
                    let q: D3 = std::array::from_fn(|i| d[i] * c + u[i] * a + v[i] * b);
                    let s = sample(&src, q);
                    for (o, s) in sum.iter_mut().zip(s) {
                        *o += s * wt;
                    }
                }
                for i in 0..N {
                    o[i] = (o[i] + k[i] * (sum[i] * norm - o[i])).max(0.0);
                }
            }
        });
    }

    /// 高さ elev の向きの、大気の外からの光の透過率（地平線より下は、地平線の値）
    fn through(&self, elev: f64, altitude: f32) -> V {
        let r = R0 + (altitude as f64 / 1000.0).clamp(0.001, 99.999);
        let mu = elev.sin().max(horizon(r));
        vexp(self.extinction_true(&self.column(r, mu, exit(r, mu, RT), 512)).map(|v| -v))
    }

    /// 空の表（`sky.rs` の表と同じ並びの左半分）と、太陽の円盤の下端・上端
    pub fn table(&self, elev: f32, angular: f32, altitude: f32) -> SkySpec {
        let w = LUT_W / 2;
        let mut lut = vec![[0f32; N]; w * LUT_H];
        lut.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let az = 2.0 * PI * (x as f64 + 0.5) / LUT_W as f64;
                let l = (y as f64 + 0.5) / LUT_H as f64 * 2.0 - 1.0;
                let e = (l * l).copysign(l) * PI / 2.0;
                *o = self.radiance(altitude as f64, elev as f64, [e.cos() * az.cos(), e.cos() * az.sin(), e.sin()]);
            }
        });
        self.spread(&mut lut, altitude);
        let half = angular as f64 / 2.0;
        let solid = 2.0 * PI * (1.0 - half.cos());
        let sun = [elev as f64 - half, elev as f64 + half].map(|e| self.through(e, altitude).map(|v| (v as f64 / solid) as f32));
        SkySpec { lut, sun }
    }
}

/// 表（左半分）を、向き d（太陽は −x の側）で引く
fn sample(lut: &[V], d: D3) -> V {
    let w = LUT_W / 2;
    let e = d[2].clamp(-1.0, 1.0).asin();
    let fx = (d[1].abs().atan2(d[0]) / (2.0 * PI) * LUT_W as f64 - 0.5).clamp(0.0, (w - 1) as f64);
    let fy = (((e.abs() * 2.0 / PI).sqrt().copysign(e) * 0.5 + 0.5) * LUT_H as f64 - 0.5).clamp(0.0, (LUT_H - 1) as f64);
    let (x, y) = ((fx as usize).min(w - 2), (fy as usize).min(LUT_H - 2));
    let (ax, ay) = ((fx - x as f64) as f32, (fy - y as f64) as f32);
    let i = y * w + x;
    let (a, b, c, d) = (&lut[i], &lut[i + 1], &lut[i + w], &lut[i + w + 1]);
    std::array::from_fn(|k| (a[k] * (1.0 - ax) + b[k] * ax) * (1.0 - ay) + (c[k] * (1.0 - ax) + d[k] * ax) * ay)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: Air = Air { air: 1.0, aerosol: 1.0, ozone: 1.0, strat: 1.0 };

    /// 小さな乱数（PCG）
    struct Rng(u64);
    impl Rng {
        fn f(&mut self) -> f64 {
            let s = self.0;
            self.0 = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let x = (((s >> 18) ^ s) >> 27) as u32;
            (x.rotate_right((s >> 59) as u32) as f64 + 0.5) / 4294967296.0
        }
    }

    /// 確かめ用のモンテカルロ（1 波長）: 見る向きから光を逆にたどり、散乱のたびに太陽からの光を数える。位相関数は近似しない。
    /// 戻り値: (1 回の散乱, 2 回以上, 合計の標準誤差)
    fn reference(a: &Atmos, q: usize, elev: f64, dir: D3, paths: usize) -> (f64, f64, f64) {
        let sun = [-elev.cos(), 0.0, elev.sin()];
        let sca = [a.c.air[q] as f64, a.c.aer_sca[q] as f64, a.strat[q] as f64];
        let light = |h: f64, mus: f64| a.sun_column(h, mus).map(|(x, part)| ((-a.extinction_true(&x)[q] as f64).exp(), part as f64));
        let sig = |h: f64| {
            let d = a.density(h).map(|v| v as f64);
            let s = [d[0] * sca[0], d[1] * sca[1], d[3] * sca[2]];
            (s, a.extinction_true(&a.density(h))[q] as f64)
        };
        let m = 4096;
        let r: Vec<(f64, f64, f64)> = (0..m)
            .into_par_iter()
            .map(|k| {
                let mut g = Rng(k as u64 * 7919 + 12345);
                let (mut s1, mut s2, mut sq) = (0.0, 0.0, 0.0);
                for _ in 0..paths / m {
                    let mut p = [0.0, 0.0, R0 + 0.001];
                    let mut d = dir;
                    let mut w = 1.0;
                    let mut multi = 0.0;
                    let b1 = s1;
                    for n in 0..60 {
                        // 道を細かく刻んで、散乱する所を 1 つ選ぶ（抜ける分は重みで引く）
                        let r = dot(p, p).sqrt();
                        let mu = dot(p, d) / r;
                        let hit = ground(r, mu);
                        let len = hit.unwrap_or_else(|| exit(r, mu, RT));
                        let steps = 200;
                        let lo = -r * mu;
                        let (mut tau, mut t0) = (0.0, 0.0);
                        let mut acc = [0f64; 201];
                        for i in 0..steps {
                            let t1 = knot(i + 1, steps, len, lo);
                            let t = 0.5 * (t0 + t1);
                            tau += sig((r * r + t * t + 2.0 * r * mu * t).sqrt() - R0).1 * (t1 - t0);
                            acc[i + 1] = tau;
                            t0 = t1;
                        }
                        let pass = (-tau).exp();
                        if hit.is_some() && g.f() < pass {
                            // 地面: 太陽の光を数えて、拡散で跳ね返す
                            p = std::array::from_fn(|i| p[i] + d[i] * len);
                            let l = dot(p, p).sqrt();
                            let nn = p.map(|v| v / l);
                            p = nn.map(|v| v * (R0 + 1e-6));
                            let mus = dot(nn, sun);
                            w *= ALBEDO as f64;
                            if let Some((t, part)) = light(0.0, mus) {
                                let c = w * mus.max(0.0) / PI * t * part;
                                if n == 0 { s1 += c } else { multi += c }
                            }
                            let (z, f) = (g.f().sqrt(), 2.0 * PI * g.f());
                            d = around(nn, z, f);
                            continue;
                        }
                        // 半分は消散に比例して、半分は道の刻みから一様に選ぶ（薄いが日の当たる高い空を見落とさない）
                        let (i, f) = if g.f() < 0.5 {
                            let x = -(1.0 - g.f() * (1.0 - pass)).ln();
                            let i = acc[1..=steps].partition_point(|&v| v < x).min(steps - 1);
                            (i, ((x - acc[i]) / (acc[i + 1] - acc[i]).max(1e-30)).clamp(0.0, 1.0))
                        } else {
                            let x = g.f() * steps as f64;
                            (x as usize, x.fract())
                        };
                        let (a0, a1) = (knot(i, steps, len, lo), knot(i + 1, steps, len, lo));
                        let t = a0 + (a1 - a0) * f;
                        let e1 = (acc[i + 1] - acc[i]) / (a1 - a0);
                        let dens = e1 * (-(acc[i] + (acc[i + 1] - acc[i]) * f)).exp();
                        let pdf = 0.5 * dens / (1.0 - pass).max(1e-300) + 0.5 / (steps as f64 * (a1 - a0));
                        w *= dens / pdf / if hit.is_some() { (1.0 - pass).max(1e-300) } else { 1.0 };
                        p = std::array::from_fn(|i| p[i] + d[i] * t);
                        let l = dot(p, p).sqrt();
                        let (s, e) = sig(l - R0);
                        let ss = s[0] + s[1] + s[2];
                        w *= ss / e;
                        let cs = dot(d, sun);
                        if let Some((tr, part)) = light((l - R0).max(0.0), dot(p, sun) / l) {
                            let ph =
                                (s[0] * rayleigh(cs as f32) as f64 + s[1] * hg(G_AER, cs as f32) as f64 + s[2] * hg(G_STR, cs as f32) as f64) / ss;
                            let c = w * ph * tr * part;
                            if n == 0 { s1 += c } else { multi += c }
                        }
                        let u = g.f() * ss;
                        let c = if u < s[0] {
                            // レイリー: 棄却
                            loop {
                                let c = 2.0 * g.f() - 1.0;
                                if g.f() * 2.0 < 1.0 + c * c {
                                    break c;
                                }
                            }
                        } else {
                            let gg = if u < s[0] + s[1] { G_AER } else { G_STR } as f64;
                            let k = (1.0 - gg * gg) / (1.0 - gg + 2.0 * gg * g.f());
                            (1.0 + gg * gg - k * k) / (2.0 * gg)
                        };
                        d = around(d, c, 2.0 * PI * g.f());
                        if w < 0.05 {
                            let k = (w / 0.05).max(0.05);
                            if g.f() >= k {
                                break;
                            }
                            w /= k;
                        }
                    }
                    s2 += multi;
                    sq += (multi + s1 - b1).powi(2);
                }
                (s1, s2, sq)
            })
            .collect();
        let n = (paths / m * m) as f64;
        let s = r.iter().fold((0.0, 0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2));
        (s.0 / n, s.1 / n, ((s.2 / n - ((s.0 + s.1) / n).powi(2)) / n).sqrt())
    }

    /// 軸 n から cos c・方位 f だけ離れた向き
    fn around(n: D3, c: f64, f: f64) -> D3 {
        let a = if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let t = [n[1] * a[2] - n[2] * a[1], n[2] * a[0] - n[0] * a[2], n[0] * a[1] - n[1] * a[0]];
        let l = dot(t, t).sqrt();
        let t = t.map(|v| v / l);
        let b = [n[1] * t[2] - n[2] * t[1], n[2] * t[0] - n[0] * t[2], n[0] * t[1] - n[1] * t[0]];
        let s = (1.0 - c * c).max(0.0).sqrt();
        std::array::from_fn(|i| n[i] * c + s * (t[i] * f.cos() + b[i] * f.sin()))
    }

    fn look(elev: f64, az: f64) -> D3 {
        let (e, a) = (elev.to_radians(), az.to_radians());
        [-e.cos() * a.cos(), e.cos() * a.sin(), e.sin()]
    }

    /// 比べる向き: 天頂, 太陽の側 10°, 反対の側 10°, 横 30°（高さ, 方位）と、波長の番号（440, 560, 640 nm）
    const DIRS: [(f64, f64); 4] = [(90.0, 0.0), (10.0, 0.0), (10.0, 180.0), (30.0, 90.0)];
    const WL: [usize; 3] = [3, 9, 13];

    /// モンテカルロの基準の値（`twilight_reference` の出力。向きは DIRS の順）と、標準誤差
    const REF: [(f64, [f64; 3]); 28] = [
        (30.0, [2.299e-2, 8.915e-3, 5.568e-3]),  // ± 0.1, 0.1, 0.1%
        (30.0, [1.395e-1, 9.622e-2, 7.900e-2]),  // ± 0.1, 0.1, 0.1%
        (30.0, [8.649e-2, 4.514e-2, 3.005e-2]),  // ± 0.1, 0.1, 0.1%
        (30.0, [3.807e-2, 1.526e-2, 9.521e-3]),  // ± 0.1, 0.1, 0.1%
        (5.0, [7.405e-3, 3.326e-3, 2.442e-3]),   // ± 0.1, 0.1, 0.1%
        (5.0, [6.821e-2, 1.100e-1, 1.378e-1]),   // ± 0.1, 0.1, 0.1%
        (5.0, [3.080e-2, 2.311e-2, 1.919e-2]),   // ± 0.1, 0.1, 0.1%
        (5.0, [1.318e-2, 6.437e-3, 4.805e-3]),   // ± 0.1, 0.1, 0.1%
        (0.0, [1.922e-3, 9.686e-4, 9.823e-4]),   // ± 0.1, 0.1, 0.1%
        (0.0, [1.148e-2, 1.427e-2, 2.329e-2]),   // ± 0.1, 0.1, 0.1%
        (0.0, [5.071e-3, 5.338e-3, 7.003e-3]),   // ± 0.1, 0.1, 0.1%
        (0.0, [3.291e-3, 1.854e-3, 1.931e-3]),   // ± 0.1, 0.1, 0.1%
        (-3.0, [2.420e-4, 1.033e-4, 1.395e-4]),  // ± 0.2, 0.1, 0.1%
        (-3.0, [2.198e-3, 2.250e-3, 3.633e-3]),  // ± 0.2, 0.1, 0.1%
        (-3.0, [3.135e-4, 1.891e-4, 3.478e-4]),  // ± 0.3, 0.3, 0.2%
        (-3.0, [4.065e-4, 1.923e-4, 2.689e-4]),  // ± 0.2, 0.1, 0.1%
        (-6.0, [5.757e-6, 1.893e-6, 2.710e-6]),  // ± 0.3, 0.4, 0.4%
        (-6.0, [1.111e-4, 7.337e-5, 1.339e-4]),  // ± 0.1, 0.1, 0.1%
        (-6.0, [1.135e-5, 5.534e-6, 9.001e-6]),  // ± 0.3, 0.5, 0.6%
        (-6.0, [1.045e-5, 3.703e-6, 5.477e-6]),  // ± 0.3, 0.4, 0.4%
        (-9.0, [2.252e-7, 6.593e-8, 1.184e-7]),  // ± 1.1, 1.4, 1.8%
        (-9.0, [3.434e-6, 2.147e-6, 4.125e-6]),  // ± 0.4, 0.4, 0.5%
        (-9.0, [5.265e-7, 2.589e-7, 5.665e-7]),  // ± 0.9, 1.1, 1.4%
        (-9.0, [4.204e-7, 1.343e-7, 2.483e-7]),  // ± 1.0, 1.2, 1.5%
        (-12.0, [1.212e-8, 2.969e-9, 5.627e-9]), // ± 3.0, 2.9, 4.7%
        (-12.0, [1.187e-7, 6.813e-8, 1.755e-7]), // ± 1.5, 1.5, 1.7%
        (-12.0, [2.484e-8, 1.118e-8, 2.181e-8]), // ± 2.5, 3.6, 3.5%
        (-12.0, [2.274e-8, 6.047e-9, 1.194e-8]), // ± 2.6, 2.8, 4.4%
    ];

    /// 空の計算が、モンテカルロの基準に合う（昼から太陽が 6° 沈むまで 6.5% 以内、9° で 16% 以内、12° で 30% 以内）
    #[test]
    fn matches_monte_carlo() {
        let t = std::time::Instant::now();
        let a = Atmos::new(CLEAR);
        println!("大気を解く {:.2} 秒", t.elapsed().as_secs_f64());
        let t = std::time::Instant::now();
        a.table(-0.1, 0.0093, 1.0);
        println!("空の表 {:.2} 秒", t.elapsed().as_secs_f64());
        let mut lut = Vec::new();
        for (i, (sun, want)) in REF.iter().enumerate() {
            let (e, az) = DIRS[i % 4];
            if i % 4 == 0 {
                lut = a.table(sun.to_radians() as f32, 0.0093, 1.0).lut;
            }
            let l = sample(&lut, look(e, az));
            let r: [f64; 3] = std::array::from_fn(|k| l[WL[k]] as f64 / want[k]);
            println!("太陽 {sun:>4}° 高さ {e:>2}° 方位 {az:>3}°: 比 {:.3} {:.3} {:.3}", r[0], r[1], r[2]);
            // 0° の太陽のすぐ上の赤だけは、地平線の下へ散る分を数えないので明るい
            let tol = match (*sun, i % 4) {
                (0.0, 1) => 0.18,
                (-9.0, _) => 0.16,
                (-12.0, _) => 0.3,
                _ => 0.065,
            };
            assert!(r.iter().all(|v| (v - 1.0).abs() < tol), "太陽 {sun}° 高さ {e}° 方位 {az}°: {r:?}");
        }
    }

    /// モンテカルロの基準の値を作る（20 分ほど。cargo test --release twilight_reference -- --ignored --nocapture）
    #[test]
    #[ignore]
    fn twilight_reference() {
        let a = Atmos::direct(CLEAR);
        for sun in [30.0f64, 5.0, 0.0, -3.0, -6.0, -9.0, -12.0] {
            for (e, az) in DIRS {
                let r = WL.map(|q| {
                    let n = if sun < -4.0 { 20_000_000 } else { 2_000_000 };
                    let (s1, s2, er) = reference(&a, q, sun.to_radians(), look(e, az), n);
                    (s1 + s2, er / (s1 + s2))
                });
                println!(
                    "        ({sun:?}, [{:.3e}, {:.3e}, {:.3e}]), // ± {:.1}, {:.1}, {:.1}%",
                    r[0].0,
                    r[1].0,
                    r[2].0,
                    r[0].1 * 100.0,
                    r[1].1 * 100.0,
                    r[2].1 * 100.0
                );
            }
        }
    }

    /// 波長ごとの値（太陽の照度との比）→ 明るさ（lx・cd/m²）
    fn lux(l: &V) -> f64 {
        let sun = crate::sky::spectral_table("WL_SUN");
        crate::night::to_xyz(|i| {
            let (x, y) = (i as f64 * 0.5, i as f64 * 0.25);
            let (a, b) = ((x as usize).min(33), (y as usize).min(N - 2));
            let s = sun[a] + (sun[a + 1] - sun[a]) * (x - a as f64);
            s * (l[b] as f64 + (l[b + 1] - l[b]) as f64 * (y - b as f64))
        })[1]
            * 683.0
    }

    /// 測った値との比べ: 水平面の照度（Schlyter の表 https://stjarnhimlen.se/comp/radfaq.html）
    #[test]
    #[ignore]
    fn twilight_measured() {
        let a = Atmos::new(CLEAR);
        let table = [
            (10.0, 11100.0),
            (5.0, 4540.0),
            (0.5, 994.0),
            (0.0, 759.0),
            (-0.5, 562.0),
            (-1.0, 405.0),
            (-2.0, 189.0),
            (-3.0, 79.1),
            (-4.0, 29.9),
            (-5.0, 10.4),
            (-6.0, 3.41),
            (-7.0, 1.09),
            (-8.0, 0.348),
            (-9.0, 0.116),
            (-10.0, 0.0421),
            (-11.0, 0.0171),
            (-12.0, 0.00806f64),
        ];
        for (sun, want) in table {
            let el = (sun as f64).to_radians();
            let (n, m) = (48, 48);
            let mut e = [0f32; N];
            for i in 0..n * m {
                let (z2, az) = (((i / m) as f64 + 0.5) / n as f64, PI * ((i % m) as f64 + 0.5) / m as f64);
                let (z, c) = (z2.sqrt(), (1.0 - z2).sqrt());
                let l = a.radiance(1.0, el, [-c * az.cos(), c * az.sin(), z]);
                for q in 0..N {
                    e[q] += l[q] * (PI / (n * m) as f64) as f32;
                }
            }
            let sky = lux(&e);
            let direct = lux(&a.through(el, 1.0)) * el.sin().max(0.0);
            println!("太陽 {sun:>5}°: 空 {sky:.3e} lx + 日なた {direct:.3e} lx, 測定値 {want:.3e} lx, 比 {:.2}", (sky + direct) / want);
        }
    }

    /// 天頂の明るさの、オゾンと成層圏の塵による違い（パラナルの B・V・R、Patat ら 2006 と比べる。パラナルのオゾンは 250 DU ほど）
    #[test]
    #[ignore]
    fn twilight_zenith() {
        for (ozone, strat) in [(1.0, 1.0), (0.7, 1.0), (0.7, 2.0), (0.0, 1.0)] {
            let a = Atmos::new(Air { ozone, strat, ..CLEAR });
            for sun in [-5.0f64, -6.0, -7.0, -8.0, -9.0, -10.0] {
                let l = a.radiance(2600.0, sun.to_radians(), [0.0, 0.0, 1.0]);
                let d = -sun - 5.0;
                // 太陽の等級（Willmer 2018 のベガ基準に近い値）: B −26.10, V −26.76, R −27.12
                let m = |q: f64, m0: f64, c: [f64; 3]| {
                    let k = q as usize;
                    let v = l[k] as f64 * (1.0 - q.fract()) + l[k + 1] as f64 * q.fract();
                    m0 - 2.5 * v.log10() + 5.0 * 206265f64.log10() - (c[0] + c[1] * d + c[2] * d * d)
                };
                println!(
                    "オゾン {ozone} 成層圏 {strat} 太陽 {sun}°: 測定との差（等） B {:+.2} V {:+.2} R {:+.2}",
                    m(2.9, -26.10, [11.84, 1.411, -0.041]),
                    m(8.5, -26.76, [11.84, 1.518, -0.057]),
                    m(13.5, -27.12, [11.40, 1.567, -0.064])
                );
            }
        }
    }
}
