//! blendrt 独自の光の表現のうち、描いた後のリニアの絵にかけるもの（段階 7）。
//!
//! - 色収差: 波長ごとに絵を少し拡大・縮小して重ね、画面の端に虹色のずれを出す
//! - 周辺減光: 画面の端ほど暗くする（cos⁴ 則に近い形）
//! - ブルーム: 明るい所を縮小の段（ミップの山）でぼかして足す
//! - 光芒: 明るい所を何本かの向きに伸ばして星形の光の筋を足す
//! - 絞りの回折（段階 24）: 絞りの形から求めた点像で絵全体をたたみ込む（diffraction.rs）。ほかの効果より先にかける
//!
//! どれもデノイズの後、色管理（表示変換）の前のリニアの値にかける。アルファは変えない。

use rayon::prelude::*;

/// 描いた後にかける効果の設定。強さ 0 の効果はかけない
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostFx {
    /// ブルームの強さ（0 = なし）
    pub bloom: f32,
    /// これより明るい所（輝度）だけがにじむ。ブルームと光芒で共通
    pub threshold: f32,
    /// ブルームの広がり（0..1。大きいほど遠くまでにじむ）
    pub bloom_radius: f32,
    /// 光芒の強さ（0 = なし）
    pub glare: f32,
    /// 光芒の本数
    pub glare_streaks: u32,
    /// 光芒の長さ（画面の短い辺に対する割合）
    pub glare_length: f32,
    /// 光芒の回転（ラジアン）
    pub glare_rotation: f32,
    /// 色収差（画面の隅でのずれ。画面の対角の半分に対する割合）
    pub chromatic: f32,
    /// 周辺減光（0..1）
    pub vignette: f32,
    /// 絞りの回折の強さ（0 = なし、1 = 物理的な量）
    pub diffraction: f32,
    /// 回折に使う絞り（無ければ回折はかけない）
    pub aperture: Option<crate::diffraction::Aperture>,
}

impl Default for PostFx {
    fn default() -> Self {
        PostFx {
            bloom: 0.0,
            threshold: 1.0,
            bloom_radius: 0.7,
            glare: 0.0,
            glare_streaks: 6,
            glare_length: 0.25,
            glare_rotation: 0.0,
            chromatic: 0.0,
            vignette: 0.0,
            diffraction: 0.0,
            aperture: None,
        }
    }
}

impl PostFx {
    pub fn is_off(&self) -> bool {
        self.bloom <= 0.0 && self.glare <= 0.0 && self.chromatic <= 0.0 && self.vignette <= 0.0 && !self.diffracts()
    }

    fn diffracts(&self) -> bool {
        self.diffraction > 0.0 && self.aperture.is_some()
    }
}

/// RGB の絵（下ごしらえ用）
#[derive(Clone)]
struct Img {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
}

impl Img {
    fn new(w: usize, h: usize) -> Self {
        Img { w, h, px: vec![[0.0; 3]; w * h] }
    }

    /// 画素の中心が (i + 0.5) の座標で双線形に読む（外は端の値）
    fn sample(&self, x: f32, y: f32) -> [f32; 3] {
        let fx = (x - 0.5).clamp(0.0, (self.w - 1) as f32);
        let fy = (y - 0.5).clamp(0.0, (self.h - 1) as f32);
        let x0 = fx as usize;
        let y0 = fy as usize;
        let x1 = (x0 + 1).min(self.w - 1);
        let y1 = (y0 + 1).min(self.h - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let p = |x: usize, y: usize| self.px[y * self.w + x];
        let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
        std::array::from_fn(|k| {
            let top = a[k] + (b[k] - a[k]) * tx;
            let bot = c[k] + (d[k] - c[k]) * tx;
            top + (bot - top) * ty
        })
    }

    /// 縦横半分にする。4 点の双線形読み（4×4 のテント）で、縮めてもちらつきにくくする
    fn down(&self) -> Img {
        let (w, h) = (self.w.div_ceil(2).max(1), self.h.div_ceil(2).max(1));
        let mut o = Img::new(w, h);
        o.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, d) in row.iter_mut().enumerate() {
                let (cx, cy) = (2.0 * x as f32 + 1.0, 2.0 * y as f32 + 1.0);
                let s = [self.sample(cx - 0.5, cy - 0.5), self.sample(cx + 1.5, cy - 0.5), self.sample(cx - 0.5, cy + 1.5), self.sample(cx + 1.5, cy + 1.5)];
                *d = std::array::from_fn(|k| (s[0][k] + s[1][k] + s[2][k] + s[3][k]) * 0.25);
            }
        });
        o
    }

    /// w × h に広げる（3×3 のテントで、拡大の継ぎ目を目立たなくする）
    fn up(&self, w: usize, h: usize) -> Img {
        let mut o = Img::new(w, h);
        let (sx, sy) = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        o.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, d) in row.iter_mut().enumerate() {
                let (u, v) = ((x as f32 + 0.5) * sx, (y as f32 + 0.5) * sy);
                let mut acc = [0.0f32; 3];
                for (dy, wy) in [(-1.0, 1.0), (0.0, 2.0), (1.0, 1.0)] {
                    for (dx, wx) in [(-1.0, 1.0), (0.0, 2.0), (1.0, 1.0)] {
                        let s = self.sample(u + dx * 0.5, v + dy * 0.5);
                        let wt = wx * wy / 16.0;
                        for k in 0..3 {
                            acc[k] += s[k] * wt;
                        }
                    }
                }
                *d = acc;
            }
        });
        o
    }
}

fn luminance(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// しきい値より明るい分だけを残す（境目はなめらかに）
fn bright_pass(c: [f32; 3], t: f32) -> [f32; 3] {
    let l = luminance(c);
    if !(l > 0.0) {
        return [0.0; 3];
    }
    let knee = (t * 0.5).max(1e-4);
    let soft = (l - t + knee).clamp(0.0, 2.0 * knee);
    let soft = soft * soft / (4.0 * knee);
    let k = soft.max(l - t).max(0.0) / l;
    [c[0] * k, c[1] * k, c[2] * k]
}

/// 波長（nm）→ RGB の重み（シェーダーの spectral_weight と同じ。平均で白）
pub(crate) fn spectral_weight(lam: f32) -> [f32; 3] {
    let lobe = |x: f32, m: f32, s1: f32, s2: f32| {
        let t = (x - m) / if x < m { s1 } else { s2 };
        (-0.5 * t * t).exp()
    };
    let x = 1.056 * lobe(lam, 599.8, 37.9, 31.0) + 0.362 * lobe(lam, 442.0, 16.0, 26.7) - 0.065 * lobe(lam, 501.1, 20.4, 26.2);
    let y = 0.821 * lobe(lam, 568.8, 46.9, 40.5) + 0.286 * lobe(lam, 530.9, 16.3, 31.1);
    let z = 1.217 * lobe(lam, 437.0, 11.8, 36.0) + 0.681 * lobe(lam, 459.0, 26.0, 13.8);
    [
        (3.2406 * x - 1.5372 * y - 0.4986 * z).max(0.0),
        (-0.9689 * x + 1.8758 * y + 0.0415 * z).max(0.0),
        (0.0557 * x - 0.2040 * y + 1.0570 * z).max(0.0),
    ]
}

/// 色収差: 波長ごとに中心からの倍率を変えて読み、波長の色で重ねる（赤ほど大きく写る）
fn chromatic(img: &Img, amount: f32) -> Img {
    const K: usize = 12;
    let lams: Vec<f32> = (0..K).map(|i| 400.0 + 300.0 * (i as f32 + 0.5) / K as f32).collect();
    let mut ws: Vec<[f32; 3]> = lams.iter().map(|&l| spectral_weight(l)).collect();
    // 重みの合計を各チャンネル 1 にする（白は白のまま）
    let sum: [f32; 3] = std::array::from_fn(|k| ws.iter().map(|w| w[k]).sum::<f32>().max(1e-6));
    for w in &mut ws {
        for k in 0..3 {
            w[k] /= sum[k];
        }
    }
    // 隅で amount × 対角の半分だけずれる
    let scales: Vec<f32> = lams.iter().map(|&l| 1.0 - amount * (l - 550.0) / 150.0).collect();
    let (cx, cy) = (img.w as f32 * 0.5, img.h as f32 * 0.5);
    let mut o = Img::new(img.w, img.h);
    o.px.par_chunks_mut(img.w).enumerate().for_each(|(y, row)| {
        for (x, d) in row.iter_mut().enumerate() {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let mut acc = [0.0f32; 3];
            for (s, w) in scales.iter().zip(&ws) {
                let c = img.sample(cx + dx * s, cy + dy * s);
                for k in 0..3 {
                    acc[k] += c[k] * w[k];
                }
            }
            *d = acc;
        }
    });
    o
}

/// 光芒: 明るい所（縮小した絵）を n 本の向きに伸ばす。Kawase の方法で、段ごとに 4 倍の間隔の 4 点を重ね、各段の結果を平均する
fn streaks(bright: &Img, fx: &PostFx) -> Img {
    let n = fx.glare_streaks.clamp(1, 16) as usize;
    // 長さ（画素）。重みが 5% に落ちる距離をこれにする
    let len = (fx.glare_length.max(0.01) * bright.w.min(bright.h) as f32).max(2.0);
    let a = 0.05f32.powf(1.0 / len);
    let mut passes = 1;
    while passes < 6 && 3.0 * 4f32.powi(passes as i32 - 1) * 4.0 < len {
        passes += 1;
    }
    let mut total = Img::new(bright.w, bright.h);
    for k in 0..n {
        let ang = fx.glare_rotation + k as f32 * std::f32::consts::TAU / n as f32;
        let (dx, dy) = (ang.cos(), -ang.sin());
        let mut cur = bright.clone();
        for p in 0..passes {
            let step = 4f32.powi(p as i32);
            let wts: [f32; 4] = std::array::from_fn(|s| a.powf(s as f32 * step));
            let norm: f32 = wts.iter().sum();
            let src = cur;
            let mut dst = Img::new(src.w, src.h);
            dst.px.par_chunks_mut(src.w).enumerate().for_each(|(y, row)| {
                for (x, d) in row.iter_mut().enumerate() {
                    let mut acc = [0.0f32; 3];
                    for (s, w) in wts.iter().enumerate() {
                        let o = s as f32 * step;
                        let c = src.sample(x as f32 + 0.5 + dx * o, y as f32 + 0.5 + dy * o);
                        for k in 0..3 {
                            acc[k] += c[k] * w;
                        }
                    }
                    *d = [acc[0] / norm, acc[1] / norm, acc[2] / norm];
                }
            });
            cur = dst;
            // 段ごとの途中の絵も足す。短い段ほど光源の近くに光が集まるので、根元が明るく先へ細く消える筋になる
            for (t, c) in total.px.iter_mut().zip(&cur.px) {
                for k in 0..3 {
                    t[k] += c[k];
                }
            }
        }
    }
    // 全体で元の明るさと同じだけの光にする
    let inv = 1.0 / (n * passes) as f32;
    for t in &mut total.px {
        for v in t.iter_mut() {
            *v *= inv;
        }
    }
    total
}

/// リニア RGBA（上の行から）に効果をかける
pub fn apply(w: usize, h: usize, rgba: &mut [[f32; 4]], fx: &PostFx) {
    if fx.is_off() || w == 0 || h == 0 || rgba.len() < w * h {
        return;
    }
    if let (true, Some(ap)) = (fx.diffracts(), &fx.aperture) {
        crate::diffraction::apply(w, h, rgba, ap, fx.diffraction);
        if fx.bloom <= 0.0 && fx.glare <= 0.0 && fx.chromatic <= 0.0 && fx.vignette <= 0.0 {
            return;
        }
    }
    let mut img = Img { w, h, px: rgba.iter().map(|p| [p[0], p[1], p[2]]).collect() };
    for p in &mut img.px {
        for v in p.iter_mut() {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
    }

    if fx.chromatic > 0.0 {
        img = chromatic(&img, fx.chromatic);
    }
    if fx.vignette > 0.0 {
        let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
        let inv_r2 = 1.0 / (cx * cx + cy * cy);
        let v = fx.vignette.clamp(0.0, 1.0);
        img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, p) in row.iter_mut().enumerate() {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let r2 = (dx * dx + dy * dy) * inv_r2;
                let f = 1.0 - v * (1.0 - 1.0 / ((1.0 + r2) * (1.0 + r2)));
                for c in p.iter_mut() {
                    *c *= f;
                }
            }
        });
    }

    if fx.bloom > 0.0 || fx.glare > 0.0 {
        let bright = Img { w, h, px: img.px.iter().map(|&c| bright_pass(c, fx.threshold.max(0.0))).collect() };
        let half = bright.down();
        let mut add = Img::new(w, h);
        if fx.bloom > 0.0 {
            // ミップの山: 短い辺が 8 画素くらいになるまで縮め、下の段から広げながら混ぜる
            let mut levels = vec![half.clone()];
            while levels.len() < 10 && levels.last().unwrap().w.min(levels.last().unwrap().h) > 8 {
                let d = levels.last().unwrap().down();
                levels.push(d);
            }
            let scatter = fx.bloom_radius.clamp(0.0, 1.0);
            let mut up = levels.pop().unwrap();
            while let Some(hi) = levels.pop() {
                let low = up.up(hi.w, hi.h);
                let mut m = hi;
                for (a, b) in m.px.iter_mut().zip(&low.px) {
                    for k in 0..3 {
                        a[k] += (b[k] - a[k]) * scatter;
                    }
                }
                up = m;
            }
            let full = up.up(w, h);
            for (a, b) in add.px.iter_mut().zip(&full.px) {
                for k in 0..3 {
                    a[k] += b[k] * fx.bloom;
                }
            }
        }
        if fx.glare > 0.0 {
            let st = streaks(&half, fx).up(w, h);
            for (a, b) in add.px.iter_mut().zip(&st.px) {
                for k in 0..3 {
                    a[k] += b[k] * fx.glare;
                }
            }
        }
        for (p, a) in img.px.iter_mut().zip(&add.px) {
            for k in 0..3 {
                p[k] += a[k];
            }
        }
    }

    for (o, p) in rgba.iter_mut().zip(&img.px) {
        o[0] = p[0];
        o[1] = p[1];
        o[2] = p[2];
    }
}
