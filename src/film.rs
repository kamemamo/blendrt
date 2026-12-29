//! 銀塩フィルム（段階 115・116）: 感光 → 現像 → 発色を、フィルムの特性データから計算する。
//!
//! 1. 感光: 青・緑・赤に感じる 3 つの層が、光のスペクトルを層ごとの感度で受ける。スペクトルで描くときは、波長を足し込む重みを
//!    感度にするので（`weights`）、近似なしで求まる。RGB で描くときは、RGB の色の基底のスペクトルから行列で求める
//! 2. 現像: 受けた光を、特性曲線で濃度にする。層どうしの影響（隣の層の現像が進むほど現像が抑えられる）もここで入れる
//! 3. 発色: 濃度になるようにシアン・マゼンタ・黄の色素の量を決め、色素の吸収のスペクトルを通った白い光の色を求める
//!
//! ネガ（段階 116）は、2 の濃度を上映用のポジフィルムから見た濃度とし、焼き付けの光で上映用のフィルムを感光させ、その色素で 3 をする。
//! 焼き付けの光は、18% の灰が無彩色で決まった明るさになるように、層ごとに合わせる（現像所がする調整と同じ）。
//!
//! 描いている間の絵は、フィルムの層の値を RGB の座標に戻したもの（M⁻¹ を掛けたもの）で持つ。白は白のままなので、デノイズ・ゴースト・
//! ブルームなどは、フィルムのないときと同じに扱える。最後に `Setup::develop` で現像する。結果はリニア sRGB（表示変換は Standard で見る）。
//!
//! データにないので決めたもの: 層どうしの影響の強さ、濃度計（Status A）の感度の形、18% の灰が無彩色になるような層ごとの露光の補正、
//! 粒子の大きさと濃度による変わり方、増感の効き方、ローコントラストフィルターの散り方。

use crate::film_data as t;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

type M3 = [[f64; 3]; 3];

pub struct Stock {
    pub key: &'static str,
    pub name: &'static str,
    iso: f64,
    sens: &'static [[f64; 3]; 69],
    dye: &'static [[f64; 3]; 69],
    curve: &'static [[f64; 3]; 95],
    /// 層どうしの影響の強さ（log 露光。公開されたデータはなく、彩度の評判に合うように決めた）
    inter: f64,
    /// 粒子: 直径 48 µm の丸で測った濃度のばらつき（層ごと。ポジはベースの上 1.0、ネガは 0.6 = 18% の灰の濃度で）
    grain: [f64; 3],
    /// ネガなら、焼き付ける上映用のフィルム
    print: Option<Print>,
}

/// 上映用のポジフィルム。curve の横は焼き付けの光の log（2 を引いてある）
struct Print {
    dye: &'static [[f64; 3]; 69],
    curve: &'static [[f64; 3]; 95],
}

/// ネガの色素の余計な吸収のうち、マスク（色つきのカプラー）で消えない分: マゼンタが赤、黄が緑の焼き付けの光を吸う割合（5254 の論文の図 2 から）
const M_IN_R: f64 = 0.06;
const Y_IN_G: f64 = 0.07;
/// 18% の灰を焼き付けたときの明るさ（素通しを 1 として。灰の濃度を 1.0 にする決まりから、ベースを除いたもの）
const PRINT_GRAY: f64 = 0.115;

/// 番号は 1 から（0 = フィルムなし）。アドオンの欄の順と .blend に残る値もこれ
pub const STOCKS: [Stock; 5] = [
    Stock {
        key: "k64",
        name: "コダクローム 64 型",
        iso: 64.0,
        sens: &t::K64_SENS,
        dye: &t::K64_DYE,
        curve: &t::K64_CURVE,
        inter: 0.12,
        grain: [0.010; 3],
        print: None,
    },
    Stock {
        key: "e100d",
        name: "エクタクローム 100D 型",
        iso: 100.0,
        sens: &t::E100D_SENS,
        dye: &t::E100D_DYE,
        curve: &t::E100D_CURVE,
        inter: 0.05,
        grain: [0.008; 3],
        print: None,
    },
    Stock {
        key: "v50",
        name: "ベルビア 50 型",
        iso: 50.0,
        sens: &t::V50_SENS,
        dye: &t::V50_DYE,
        curve: &t::V50_CURVE,
        inter: 0.2,
        grain: [0.009; 3],
        print: None,
    },
    Stock {
        key: "p100f",
        name: "プロビア 100F 型",
        iso: 100.0,
        sens: &t::P100F_SENS,
        dye: &t::P100F_DYE,
        curve: &t::P100F_CURVE,
        inter: 0.05,
        grain: [0.009; 3],
        print: None,
    },
    // 感度と濃度は論文の図から。粒子は spectral_film_lut の 5247 の値（もとは後の 5248 のもの）の 1.3 倍（5247 の方が細かいという証言から。推定）
    Stock {
        key: "5254",
        name: "イーストマンカラー 5254 型",
        iso: 100.0,
        sens: &t::EK5254_SENS,
        dye: &t::P5383_DYE,
        curve: &t::EK5254_CURVE,
        inter: 0.0,
        grain: [0.0075, 0.0115, 0.0195],
        print: Some(Print { dye: &t::P5383_DYE, curve: &t::P5383_CURVE }),
    },
];

/// 名前（k64 など）か番号からフィルムの番号
pub fn parse(s: &str) -> Option<u32> {
    let s = s.to_lowercase();
    if matches!(s.as_str(), "none" | "off" | "0") {
        return Some(0);
    }
    STOCKS.iter().position(|f| f.key == s).map(|i| i as u32 + 1).or_else(|| s.parse().ok().filter(|&i| i as usize <= STOCKS.len()))
}

fn mul(m: &M3, v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

fn inverse(m: &M3) -> M3 {
    let c = |a: usize, b: usize, i: usize, j: usize| m[a][i] * m[b][j] - m[a][j] * m[b][i];
    let det = m[0][0] * c(1, 2, 1, 2) - m[0][1] * c(1, 2, 0, 2) + m[0][2] * c(1, 2, 0, 1);
    let r = [
        [c(1, 2, 1, 2), -c(0, 2, 1, 2), c(0, 1, 1, 2)],
        [-c(1, 2, 0, 2), c(0, 2, 0, 2), -c(0, 1, 0, 2)],
        [c(1, 2, 0, 1), -c(0, 2, 0, 1), c(0, 1, 0, 1)],
    ];
    r.map(|r| r.map(|v| v / det))
}

/// 層の感度 × D65 を、380〜720 nm の平均が 1 になるようにしたもの（平らな 1 = 白で、どの層も 1）
fn layer(s: &Stock) -> Vec<[f64; 3]> {
    let w: Vec<[f64; 3]> = (0..69).map(|i| s.sens[i].map(|v| 10f64.powf(v) * t::D65[i])).collect();
    let end = |i: usize| if i == 0 || i == 68 { 0.5 } else { 1.0 };
    let m: [f64; 3] = std::array::from_fn(|k| (0..69).map(|i| w[i][k] * end(i)).sum::<f64>() / 68.0);
    w.iter().map(|w| std::array::from_fn(|k| w[k] / m[k])).collect()
}

/// リニア sRGB → 層の露光。行の和は 1（基底の和が 1 なので）
fn matrix(s: &Stock) -> M3 {
    let w = layer(s);
    let end = |i: usize| if i == 0 || i == 68 { 0.5 } else { 1.0 };
    std::array::from_fn(|k| std::array::from_fn(|j| (0..69).map(|i| w[i][k] * t::BASIS[i][j] * end(i)).sum::<f64>() / 68.0))
}

/// スペクトルで描くときの、波長 → RGB の座標の重み（5 nm ごと 69 個。シェーダーの wl_w の代わり）
pub fn weights(id: u32) -> Option<Vec<[f32; 3]>> {
    let s = STOCKS.get((id as usize).checked_sub(1)?)?;
    let inv = inverse(&matrix(s));
    Some(layer(s).iter().map(|&w| mul(&inv, w).map(|v| v as f32)).collect())
}

/// 濃度 → 色の表の細かさと、いちばん大きい濃度
const N: usize = 40;
const D_MAX: f64 = 3.9;
/// 特性曲線の表の始まりと間隔（log10 lux・秒）
const H0: f64 = -3.5;
const DH: f64 = 0.05;

/// 特性曲線の表を読む（線でつなぐ。端より外は端の値）
fn read(c: &[[f64; 3]; 95], k: usize, h: f64) -> f64 {
    let x = ((h - H0) / DH).clamp(0.0, 93.999);
    let i = x as usize;
    c[i][k] + (c[i + 1][k] - c[i][k]) * (x - i as f64)
}

pub struct Film {
    m: M3,
    curve: &'static [[f64; 3]; 95],
    d_min: [f64; 3],
    d_max: [f64; 3],
    /// 18% の灰の log 露光と、層ごとの補正
    mid: f64,
    shift: [f64; 3],
    inter: f64,
    print: Option<&'static [[f64; 3]; 95]>,
    /// 焼き付けの光（層ごと）と、18% の灰のネガの濃度
    lights: [f64; 3],
    neg_mid: [f64; 3],
    /// 増感（段）
    push: f64,
    grain: [f64; 3],
    /// 濃度 → リニア sRGB の立方根
    lut: Vec<[f32; 3]>,
}

/// 色素の量と濃度・色の間の計算
struct Dyes {
    dye: &'static [[f64; 3]; 69],
    /// 濃度計の感度（Status A に近い、赤 620・緑 530・青 440 nm、半値幅 約 30 nm の山）
    meter: Vec<[f64; 3]>,
    inv: M3,
}

impl Dyes {
    fn new(dye: &'static [[f64; 3]; 69]) -> Dyes {
        let bell = |l: f64, m: f64| (-0.5 * ((l - m) / 13.0).powi(2)).exp();
        let mut meter: Vec<[f64; 3]> = (0..69).map(|i| [620.0, 530.0, 440.0].map(|m| bell(380.0 + 5.0 * i as f64, m))).collect();
        let sum: [f64; 3] = std::array::from_fn(|k| meter.iter().map(|m| m[k]).sum());
        meter.iter_mut().for_each(|m| (0..3).for_each(|k| m[k] /= sum[k]));
        let a: M3 = std::array::from_fn(|k| std::array::from_fn(|j| (0..69).map(|i| meter[i][k] * dye[i][j]).sum()));
        Dyes { dye, meter, inv: inverse(&a) }
    }

    /// 層ごとの濃度になる色素の量を求め、それを通った白い光の色（リニア sRGB。素通しが白）を返す
    fn see(&self, d: [f64; 3]) -> [f64; 3] {
        let mut c = mul(&self.inv, d).map(|v| v.max(0.0));
        let mut trans = [0.0; 69];
        for step in 0..40 {
            for (t, y) in trans.iter_mut().zip(self.dye) {
                *t = (-std::f64::consts::LN_10 * (c[0] * y[0] + c[1] * y[1] + c[2] * y[2])).exp();
            }
            let got: [f64; 3] = std::array::from_fn(|k| -trans.iter().zip(&self.meter).map(|(t, m)| t * m[k]).sum::<f64>().max(1e-12).log10());
            let e: [f64; 3] = std::array::from_fn(|k| d[k] - got[k]);
            if step == 39 || e.iter().all(|e| e.abs() < 1e-5) {
                break;
            }
            let dc = mul(&self.inv, e);
            c = std::array::from_fn(|k| (c[k] + 0.8 * dc[k]).max(0.0));
        }
        let mut o = [0.0; 3];
        let mut w = [0.0; 3];
        for i in 0..69 {
            for k in 0..3 {
                let v = t::CMF[i][k] * t::D65[i];
                o[k] += v * trans[i];
                w[k] += v;
            }
        }
        std::array::from_fn(|k| o[k] / w[k])
    }
}

const LUMA: [f64; 3] = [0.2126, 0.7152, 0.0722];

impl Film {
    fn new(s: &Stock, inter: f64, push: f64) -> Film {
        let ends = |c: &[[f64; 3]; 95], f: fn(f64, f64) -> f64, a: f64| std::array::from_fn(|k| c.iter().fold(a, |a, c| f(a, c[k])));
        let print = s.print.as_ref().map(|p| p.curve);
        let mut film = Film {
            m: matrix(s),
            curve: s.curve,
            d_min: ends(s.curve, f64::min, 9.0),
            d_max: ends(s.curve, f64::max, 0.0),
            // 感度の決まり: 18% の灰には 10 / ISO（lux・秒）が当たる
            mid: (10.0 / s.iso).log10(),
            shift: [0.0; 3],
            inter: s.inter * inter,
            print,
            lights: [0.0; 3],
            neg_mid: [0.0; 3],
            push: if print.is_some() { push } else { 0.0 },
            grain: s.grain.map(|g| if print.is_some() { g * (1.0 + 0.25 * push) } else { g }),
            lut: Vec::new(),
        };
        film.neg_mid = film.develop_layers([0.18; 3]);
        let dyes = Dyes::new(s.print.as_ref().map_or(s.dye, |p| p.dye));
        // 18% の灰が無彩色になるように、ポジは層ごとの露光を補正し（撮るときの色補正フィルターにあたる。明るさは変えない）、
        // ネガは焼き付けの光を合わせる（明るさも決まった値にする）
        let y = if let Some(c) = print {
            film.lights = std::array::from_fn(|k| H0 + DH * c.iter().position(|c| c[k] > 1.0).unwrap_or(47) as f64);
            PRINT_GRAY
        } else {
            let c = dyes.see(film.density([0.18; 3]));
            (0..3).map(|k| c[k] * LUMA[k]).sum::<f64>()
        };
        for _ in 0..12 {
            let at = |f: &Film| dyes.see(f.density([0.18; 3])).map(|v| (v.max(1e-6) / y).log10());
            let e = at(&film);
            let mut j: M3 = [[0.0; 3]; 3];
            for k in 0..3 {
                *film.knob(k) += 0.01;
                let q = at(&film);
                *film.knob(k) -= 0.01;
                (0..3).for_each(|i| j[i][k] = (q[i] - e[i]) / 0.01);
            }
            let d = mul(&inverse(&j), e);
            (0..3).for_each(|k| *film.knob(k) -= d[k].clamp(-0.2, 0.2));
        }
        let at = |i: usize| i as f64 * D_MAX / (N - 1) as f64;
        film.lut = (0..N * N * N).into_par_iter().map(|i| dyes.see([at(i % N), at(i / N % N), at(i / N / N)]).map(|v| v.cbrt() as f32)).collect();
        film
    }

    /// 灰を合わせるときに動かす値
    fn knob(&mut self, k: usize) -> &mut f64 {
        if self.print.is_some() { &mut self.lights[k] } else { &mut self.shift[k] }
    }

    fn curve(&self, k: usize, h: f64) -> f64 {
        read(self.curve, k, h + self.shift[k])
    }

    /// 現像の進んだ割合（ポジは最初の現像。濃度が低いほど多い）
    fn silver(&self, k: usize, h: f64) -> f64 {
        let x = (self.curve(k, h) - self.d_min[k]) / (self.d_max[k] - self.d_min[k]);
        if self.print.is_some() { x } else { 1.0 - x }
    }

    /// 層の露光（0.18 = 中間の灰）→ 撮ったフィルムの層ごとの濃度（ベースを除く）
    fn develop_layers(&self, e: [f64; 3]) -> [f64; 3] {
        // 増感: 1 段ごとに光を半分しか当てず、現像を延ばして 6 割を取り戻し、調子が 12% 硬くなる（推定）
        let (lift, hard) = (self.mid - 0.12 * self.push, 1.0 + 0.12 * self.push);
        let h = e.map(|e| (e.max(1e-7) / 0.18).log10() + lift);
        let ag: [f64; 3] = std::array::from_fn(|k| self.silver(k, h[k]));
        std::array::from_fn(|k| {
            // 隣の層が、灰のときより多く現像されているほど、この層の現像は抑えられる（灰の調子は変わらない）
            let more: f64 = (0..3).filter(|&j| j != k).map(|j| ag[j] - self.silver(j, h[k])).sum();
            (self.curve(k, h[k] - self.inter * more) - self.d_min[k]) * hard
        })
    }

    /// 撮ったフィルムの濃度 → 見るフィルムの濃度（ベースを除く）。ポジはそのまま、ネガは焼き付ける
    fn finish(&self, d: [f64; 3]) -> [f64; 3] {
        let Some(c) = self.print else { return d };
        // 論文の濃度は灰の列の値で、余計な吸収の分を含む。灰からのずれの分だけを足し引きする
        let g = d.map(|v| v.max(0.0));
        let n = [g[0] + M_IN_R * (g[1] - g[0]), g[1] + Y_IN_G * (g[2] - g[1]), g[2]];
        std::array::from_fn(|k| read(c, k, self.lights[k] - (n[k] - self.neg_mid[k])) - c[0][k])
    }

    fn density(&self, e: [f64; 3]) -> [f64; 3] {
        self.finish(self.develop_layers(e))
    }

    /// 1 点を現像する。入力は描いた絵の値（RGB の座標）と、層ごとの露光の倍率、粒子による濃度のゆらぎ（`Stock::grain` の濃度での値）。出力はリニア sRGB（0〜1）
    fn pixel(&self, c: [f32; 3], gain: [f64; 3], grain: [f64; 3]) -> [f32; 3] {
        let e = mul(&self.m, c.map(|v| if v.is_finite() { v as f64 } else { 0.0 }));
        let mut d = self.develop_layers(std::array::from_fn(|k| e[k] * gain[k]));
        // 粒子: ポジは濃いほどばらつく。ネガは薄い所（暗い所）で粗く、濃い所で細かい（5248 の測定値の形）
        let rough = |d: f64| if self.print.is_some() { (0.95 + 4.0 * d).min(1.36 - 0.6 * d).max(0.5) } else { 0.15 + 0.85 * d.min(2.0) };
        (0..3).for_each(|k| d[k] = (d[k] + grain[k] * rough(d[k])).max(0.0));
        let d = self.finish(d);
        let x = d.map(|d| (d / D_MAX).clamp(0.0, 1.0) * (N - 1) as f64);
        let i = x.map(|x| (x as usize).min(N - 2));
        let f: [f32; 3] = std::array::from_fn(|k| (x[k] - i[k] as f64) as f32);
        let mut o = [0f32; 3];
        for c in 0..8 {
            let b = [c & 1, c >> 1 & 1, c >> 2];
            let w: f32 = (0..3).map(|k| if b[k] == 1 { f[k] } else { 1.0 - f[k] }).product();
            let v = self.lut[i[0] + b[0] + N * (i[1] + b[1] + N * (i[2] + b[2]))];
            (0..3).for_each(|k| o[k] += w * v[k]);
        }
        let o = o.map(|v| v * v * v);
        // sRGB で出せない鮮やかな色は、明るさを保って出せる所まで灰に寄せる
        let y = (0..3).map(|k| o[k] * LUMA[k] as f32).sum::<f32>().clamp(0.0, 1.0);
        let s = o.iter().fold(1f32, |s, &v| {
            if v < 0.0 {
                s.min(y / (y - v))
            } else if v > 1.0 {
                s.min((1.0 - y) / (v - y))
            } else {
                s
            }
        });
        o.map(|v| (y + s * (v - y)).clamp(0.0, 1.0))
    }
}

/// フィルムで撮るときの設定
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setup {
    /// 0 = フィルムなし、1〜 = `STOCKS` の番号
    pub id: u32,
    /// 露出の補正（EV）
    pub ev: f32,
    /// 層どうしの影響の倍率（1 = そのフィルムの既定）
    pub inter: f32,
    /// 色補正フィルター: 無彩色に写る光の色温度（K）。6500 で場面の白が白に写る（5254 は電球用なので、3200 がフィルターなし）
    pub kelvin: f32,
    /// 表示の「露出」（EV）。撮る前に掛け、後で表示が掛ける分を割っておく（現像した黒や白が、表示の露出で動かないように）
    pub view: f32,
    /// 増感（段。ネガだけ）: その分だけ光を減らして撮り、現像を延ばす
    pub push: f32,
    /// 粒子の強さ（0 = なし、1 = データどおり）
    pub grain: f32,
    /// ローコントラストフィルターの番号（0 = なし、1〜5）
    pub lowcon: f32,
    /// フィルムの幅（mm。カメラのセンサーの幅）。粒子の大きさを決める
    pub gate: f32,
    /// 粒子の並びの番号（フレームごとに変える）
    pub seed: u32,
}

impl Default for Setup {
    fn default() -> Self {
        Setup { id: 0, ev: 0.0, inter: 1.0, kelvin: 6500.0, view: 0.0, push: 0.0, grain: 0.0, lowcon: 0.0, gate: 36.0, seed: 0 }
    }
}

impl Setup {
    pub fn name(&self) -> &'static str {
        (self.id as usize).checked_sub(1).and_then(|i| STOCKS.get(i)).map_or("なし", |s| s.name)
    }

    /// フィルターなしで無彩色に写る光の色温度（ポジは昼の光、5254 は電球）
    pub fn made_for(&self) -> f32 {
        if (self.id as usize).checked_sub(1).and_then(|i| STOCKS.get(i)).is_some_and(|s| s.print.is_some()) { 3200.0 } else { 6500.0 }
    }

    /// 幅 w の絵を現像する（フィルムなしなら何もしない。アルファは変えない。色は乗算済み）
    pub fn develop(&self, w: usize, px: &mut [[f32; 4]]) {
        let Some(film) = get(self.id, self.inter, self.push.max(0.0)) else { return };
        if self.lowcon > 0.0 {
            low_contrast(w, px, self.lowcon.min(10.0));
        }
        let gain = filter(&STOCKS[self.id as usize - 1], self.kelvin as f64).map(|g| g * (self.ev + self.view).exp2() as f64);
        let back = (-self.view).exp2();
        let grain = Grain::new(self, w);
        px.par_iter_mut().enumerate().for_each(|(i, p)| {
            // 透ける所は、アルファで割ってから現像して戻す
            let a = if p[3] > 0.0 && p[3] < 1.0 { p[3] } else { 1.0 };
            let n = grain.at(i % w, i / w);
            let c = film.pixel([p[0], p[1], p[2]].map(|v| v / a), gain, std::array::from_fn(|k| n[k] * film.grain[k]));
            (0..3).for_each(|k| p[k] = c[k] * a * back);
        });
    }
}

/// ローコントラストフィルター: 光の一部を広く散らして、影を持ち上げる。番号 1 つにつき 2.5% の光を、画面の高さの 1.5% と 12% の
/// σ のガウスに半分ずつ散らす（製品の測定値は見つからないので、推定）
fn low_contrast(w: usize, px: &mut [[f32; 4]], number: f32) {
    let h = px.len() / w;
    let s = 0.025 * number;
    let img: Vec<[f32; 3]> = px.iter().map(|p| [p[0], p[1], p[2]]).collect();
    let near = crate::effects::blur_wide(w, h, img.clone(), (0.015 * h as f32).max(0.5));
    let far = crate::effects::blur_wide(w, h, img, (0.12 * h as f32).max(0.5));
    px.par_iter_mut().zip(near.par_iter().zip(&far)).for_each(|(p, (a, b))| {
        (0..3).for_each(|k| p[k] = (1.0 - s) * p[k] + 0.5 * s * (a[k] + b[k]));
    });
}

/// 粒子の並びの番号: 時刻（秒）から。フレームごとに変わり、同じフレームなら同じ
pub fn seed(time: f32) -> u32 {
    (time.max(0.0) as f64 * 1000.0).round() as u32
}

/// 粒子のゆらぎ。フィルムの上で 10 µm おきの点に乱数を置き、間をつなぐ（画素がそれより大きければ画素ごと）
struct Grain {
    /// 画素の幅を、点の間隔で測ったもの
    step: f32,
    /// 48 µm の丸での値から、点の値への倍率
    gain: f32,
    seed: u32,
}

impl Grain {
    fn new(s: &Setup, w: usize) -> Grain {
        let pixel = s.gate.max(1.0) * 1000.0 / w.max(1) as f32;
        // ばらつきは、測る面積の平方根に反比例する（セルウィンの法則）。直径 48 µm の丸 = 一辺 42.5 µm の四角
        Grain { step: (pixel / 10.0).min(1.0), gain: s.grain.max(0.0) * 42.5 / pixel.max(10.0), seed: s.seed }
    }

    /// 層ごとの正規分布の乱数
    fn node(&self, x: i64, y: i64) -> [f32; 3] {
        let mut z = (x as u64) << 32 ^ (y as u64 & 0xffff_ffff) ^ (self.seed as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut next = || {
            z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut v = z;
            v = (v ^ v >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            v = (v ^ v >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((v ^ v >> 31) >> 40) as f32 / (1u64 << 24) as f32
        };
        std::array::from_fn(|_| (-2.0 * (1.0 - next()).ln()).sqrt() * (std::f32::consts::TAU * next()).cos())
    }

    fn at(&self, x: usize, y: usize) -> [f64; 3] {
        if self.gain == 0.0 {
            return [0.0; 3];
        }
        if self.step >= 1.0 {
            return self.node(x as i64, y as i64).map(|v| (v * self.gain) as f64);
        }
        let (u, v) = (x as f32 * self.step, y as f32 * self.step);
        let (fx, fy) = (u.fract(), v.fract());
        let mut o = [0f32; 3];
        let mut q = 0f32;
        for c in 0..4 {
            let w = if c & 1 == 1 { fx } else { 1.0 - fx } * if c > 1 { fy } else { 1.0 - fy };
            let n = self.node(u as i64 + (c & 1) as i64, v as i64 + (c >> 1) as i64);
            (0..3).for_each(|k| o[k] += w * n[k]);
            q += w * w;
        }
        o.map(|v| (v * self.gain / q.sqrt()) as f64)
    }
}

/// 色補正フィルター: kelvin の黒体の光で照らした白が、6500 K の黒体のときと同じに写る、層ごとの倍率。明るさは緑の層でそろえる
fn filter(s: &Stock, kelvin: f64) -> [f64; 3] {
    if !(kelvin > 0.0) || (kelvin - 6500.0).abs() < 1.0 {
        return [1.0; 3];
    }
    let hit = |temp: f64| -> [f64; 3] {
        std::array::from_fn(|k| {
            let v = |i: usize| {
                let l = (380.0 + 5.0 * i as f64) * 1e-9;
                10f64.powf(s.sens[i][k]) * (l / 550e-9).powi(-5) / ((0.014387769 / (l * temp)).exp() - 1.0)
            };
            (0..69).map(v).sum()
        })
    };
    let (a, b) = (hit(6500.0), hit(kelvin.clamp(1000.0, 40000.0)));
    std::array::from_fn(|k| a[k] / b[k] * b[1] / a[1])
}

/// フィルムの用意（同じ設定なら使い回す）。inter は層どうしの影響の倍率（1 = そのフィルムの既定）
fn get(id: u32, inter: f32, push: f32) -> Option<Arc<Film>> {
    type Cache = Mutex<HashMap<(u32, u32, u32), Arc<Film>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let s = STOCKS.get((id as usize).checked_sub(1)?)?;
    let mut c = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if c.len() > 16 {
        c.clear();
    }
    Some(c.entry((id, inter.to_bits(), push.to_bits())).or_insert_with(|| Arc::new(Film::new(s, inter as f64, push as f64))).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_and_monotone() {
        for id in 1..=STOCKS.len() as u32 {
            let (f, s) = (get(id, 1.0, 0.0).unwrap(), &STOCKS[id as usize - 1]);
            let g = f.pixel([0.18; 3], [1.0; 3], [0.0; 3]);
            println!("{}: 18% の灰 {g:?} 補正 {:?} 焼き付け {:?} ネガ {:?}", s.name, f.shift, f.lights, f.neg_mid);
            assert!((0..3).all(|k| (g[k] / g[1] - 1.0).abs() < 0.02), "{g:?}");
            assert!((0.09..0.18).contains(&g[1]));
            // 明るくするほど明るくなり、白は白く飛び、黒は締まる
            let y: Vec<f32> = (-40..=30).map(|i| f.pixel([0.18 * (i as f32 * 0.2).exp2(); 3], [1.0; 3], [0.0; 3])[1]).collect();
            assert!(y.windows(2).all(|w| w[1] >= w[0] - 1e-3), "{y:?}");
            assert!(y[0] < 0.005 && y[70] > 0.95, "{} {}", y[0], y[70]);
            // 灰の調子は、層どうしの影響の強さによらない
            let n = get(id, 0.0, 0.0).unwrap();
            for v in [0.02, 0.18, 0.7] {
                let (a, b) = (f.pixel([v; 3], [1.0; 3], [0.0; 3]), n.pixel([v; 3], [1.0; 3], [0.0; 3]));
                assert!((0..3).all(|k| (a[k] - b[k]).abs() < 0.004), "{a:?} {b:?}");
            }
            // 影響があると鮮やかになる
            let sat = |f: &Film| {
                let c = f.pixel([0.3, 0.15, 0.12], [1.0; 3], [0.0; 3]);
                c[0] / c[2]
            };
            assert!(sat(&f) > sat(&n) || s.inter == 0.0);
        }
    }

    #[test]
    fn weights_reproduce_rgb() {
        // RGB の基底のスペクトルを波長の重みで足すと、元の RGB に戻る（スペクトルと RGB の描き方が同じ座標になる）
        for id in 1..=STOCKS.len() as u32 {
            let w = weights(id).unwrap();
            for j in 0..3 {
                let o: [f64; 3] = std::array::from_fn(|k| {
                    (0..69).map(|i| w[i][k] as f64 * t::BASIS[i][j] * if i % 68 == 0 { 0.5 } else { 1.0 }).sum::<f64>() / 68.0
                });
                assert!((0..3).all(|k| (o[k] - (k == j) as u32 as f64).abs() < 1e-3), "{o:?}");
            }
        }
    }

    #[test]
    fn candle_filter_and_view_exposure() {
        // 黒体の光で照らした灰: フィルターなしでは赤く、合わせたフィルターでは無彩色に写る
        for (i, s) in STOCKS.iter().enumerate() {
            let w = weights(i as u32 + 1).unwrap();
            let v = |i: usize, t: f64| {
                let l = (380.0 + 5.0 * i as f64) * 1e-9;
                (l / 550e-9f64).powi(-5) / ((0.014387769 / (l * t)).exp() - 1.0) / t::D65[i]
            };
            let c = |temp: f64| -> [f64; 3] { std::array::from_fn(|k| (0..69).map(|i| w[i][k] as f64 * v(i, temp)).sum()) };
            let (hot, day) = (c(2000.0), c(6500.0));
            let g = 0.18 / (0..3).map(|k| hot[k] * LUMA[k]).sum::<f64>();
            let shot = |kelvin| {
                let mut p = [[(hot[0] * g) as f32, (hot[1] * g) as f32, (hot[2] * g) as f32, 1.0]];
                Setup { id: i as u32 + 1, kelvin, view: 3.0, ev: -3.0, ..Default::default() }.develop(1, &mut p);
                p[0]
            };
            let (a, b) = (shot(6500.0), shot(2000.0));
            println!("{}: ロウソクの灰 {a:?} フィルターあり {b:?}（昼 {day:?}）", s.name);
            // 5254 は、暗い所では青の層の濃度だけが先に上がる（論文の図のとおり）ので、少し青くてよい
            let near = if s.print.is_some() { 1.5 } else { 1.25 };
            assert!(a[0] > 4.0 * a[2] && b[0] < near * b[2] && b[2] < near * b[0]);
        }
    }

    #[test]
    fn push_grain_low_contrast() {
        let id = parse("5254").unwrap();
        // 増感しても 18% の灰は動かず、調子だけが硬くなる
        let (a, b) = (get(id, 1.0, 0.0).unwrap(), get(id, 1.0, 1.0).unwrap());
        let y = |f: &Film, ev: f32| f.pixel([0.18 * ev.exp2(); 3], [1.0; 3], [0.0; 3])[1];
        println!("段ごとの明るさ {:?}", (-7..=6).map(|i| [y(&a, i as f32), y(&b, i as f32)]).collect::<Vec<_>>());
        assert!((y(&a, 0.0) - y(&b, 0.0)).abs() < 0.002 && y(&b, -2.0) < y(&a, -2.0) && y(&b, 1.5) > y(&a, 1.5));
        // 粒子は平均を変えず、画素が大きいほど（絵の幅が狭いほど）小さい。層の間に相関はない
        let sd = |w: usize, grain: f32| {
            let mut p = vec![[0.18, 0.18, 0.18, 1.0]; w * 200];
            Setup { id, grain, gate: 22.0, seed: 7, ..Default::default() }.develop(w, &mut p);
            let m = p.iter().map(|p| p[1] as f64).sum::<f64>() / p.len() as f64;
            (m, (p.iter().map(|p| (p[1] as f64 - m).powi(2)).sum::<f64>() / p.len() as f64).sqrt() / m)
        };
        let (z, n, wide, fine) = (sd(500, 0.0), sd(500, 1.0), sd(1000, 1.0), sd(4000, 1.0));
        println!("粒子 {z:?} {n:?} {wide:?} {fine:?}");
        assert!(z.1 < 1e-6 && (n.0 / z.0 - 1.0).abs() < 0.01 && (wide.1 / n.1 - 2.0).abs() < 0.15 && fine.1 > wide.1);
        // ローコントラスト: 光の量は変えず、暗い所を持ち上げる
        let mut p = vec![[0.0f32, 0.0, 0.0, 1.0]; 200 * 200];
        (0..200).for_each(|i| p[100 * 200 + i] = [10.0, 10.0, 10.0, 1.0]);
        let sum = |p: &[[f32; 4]]| p.iter().map(|p| p[0] as f64).sum::<f64>();
        let before = sum(&p);
        low_contrast(200, &mut p, 3.0);
        println!("ローコントラスト {}", sum(&p) / before);
        assert!((sum(&p) / before - 1.0).abs() < 0.02 && p[110 * 200 + 100][0] > 0.0);
    }
}
