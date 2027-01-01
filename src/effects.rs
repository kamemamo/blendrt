//! blendrt 独自の光の表現のうち、描いた後のリニアの絵にかけるもの（段階 7）。
//!
//! - 色収差: 波長ごとに絵を少し拡大・縮小して重ね、画面の端に虹色のずれを出す
//! - 周辺減光: 画面の端ほど暗くする（cos⁴ 則に近い形）
//! - ブルーム: 明るい所を縮小の段（ミップの山）でぼかして足す
//! - 光芒: 明るい所を何本かの向きに伸ばして星形の光の筋を足す
//! - 絞りの回折（段階 24）: 絞りの形から求めた点像で絵全体をたたみ込む（diffraction.rs）。ほかの効果より先にかける
//! - 夜の目（段階 37）: 暗い所で色が薄れて青へ寄り、細かい所が見えなくなる。ほかの効果より後にかける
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

/// 夜の目（段階 37）の設定
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NightEye {
    /// 0〜1
    pub strength: f32,
    /// 暗い所の色: 0 = 灰色（D65）, 1 = (x, y) = (0.25, 0.25)（Jensen ら 2000）
    pub blue: f32,
    /// ぼけの倍率（1 = 目の分解能）
    pub blur: f32,
    /// 画面の中央の、1° あたりの画素の数
    pub px_per_deg: f32,
}

/// 線形 sRGB → 桿体の明るさ（シェーダーの ROD_RGB と同じ）
pub const ROD_RGB: [f32; 3] = [0.036868, 1.468291, 0.959888];
/// D65 の白の桿体の明るさ
const ROD_WHITE: f32 = 2.465047;

/// 明るさ（cd/m²）→ 錐体の働く割合（Jensen ら 2000 の s。0.01 cd/m² 以下で 0、4 cd/m² 以上で 1）
pub fn cone_share(y: f32) -> f32 {
    let t = ((y.max(1e-12).log10() + 2.0) / 2.6).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 慣れている明るさ（cd/m²）→ 見分けられる一番細かい縞（周期/度。Ward Larson ら 1997）
pub fn acuity(la: f32) -> f32 {
    (17.25 * (1.4 * la.max(1e-12).log10() + 0.35).atan() + 25.72).max(1.0)
}

/// 絵をぼかす（σ 画素。縦横に分けたガウス）
fn gauss(w: usize, h: usize, px: &[[f32; 3]], sigma: f32) -> Vec<[f32; 3]> {
    let line = |src: &[[f32; 3]], dst: &mut [[f32; 3]]| {
        let n = src.len() as i64;
        let at = |i: i64| src[i.clamp(0, n - 1) as usize];
        let r = (3.0 * sigma).ceil() as i64;
        let k: Vec<f32> = (-r..=r).map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp()).collect();
        let inv = 1.0 / k.iter().sum::<f32>();
        for (i, d) in dst.iter_mut().enumerate() {
            let mut a = [0.0f32; 3];
            for (j, k) in k.iter().enumerate() {
                let v = at(i as i64 + j as i64 - r);
                for c in 0..3 {
                    a[c] += v[c] * k;
                }
            }
            *d = a.map(|v| v * inv);
        }
    };
    let transpose = |w: usize, h: usize, s: &[[f32; 3]]| -> Vec<[f32; 3]> {
        let mut o = vec![[0.0f32; 3]; w * h];
        o.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
            for (y, d) in col.iter_mut().enumerate() {
                *d = s[y * w + x];
            }
        });
        o
    };
    let pass = |w: usize, s: &[[f32; 3]]| -> Vec<[f32; 3]> {
        let mut o = vec![[0.0f32; 3]; s.len()];
        o.par_chunks_mut(w).zip(s.par_chunks(w)).for_each(|(d, s)| line(s, d));
        o
    };
    let a = transpose(w, h, &pass(w, px));
    transpose(h, w, &pass(h, &a))
}

/// 夜の目の仕上げ: 桿体の明るさをデノイズし、between（回折・ブルームなど）で色に足された分も入れてから、夜の目をかける。
/// double（段階 130）なら、w × h は 2 倍の大きさで、デノイズの後に color を縮めてから効果をかける（夜の目がなくても）
#[allow(clippy::too_many_arguments)]
pub fn with_night_eye(
    denoise: &str,
    w: usize,
    h: usize,
    double: bool,
    color: &mut Vec<[f32; 4]>,
    guide: &crate::denoise::Guide,
    rod: &[f32],
    keep: &[f32],
    eye: Option<NightEye>,
    between: impl FnOnce(&mut [[f32; 4]]),
) -> anyhow::Result<()> {
    let halve = |c: &mut Vec<[f32; 4]>| {
        #[cfg(target_os = "macos")]
        if double {
            *c = crate::double::halve(w, h, c);
        }
    };
    let Some(mut eye) = eye.filter(|_| rod.len() == color.len()) else {
        halve(color);
        between(color);
        return Ok(());
    };
    // keep: 画素の明るさのうち、デノイズで消さない光の点（蛍、雪のきらめき）の割合。桿体の明るさも同じ割合を分けておく
    let f = |i: usize| keep.get(i).copied().unwrap_or(0.0);
    let mut r: Vec<[f32; 4]> = rod.iter().enumerate().map(|(i, &v)| [v * (1.0 - f(i)); 4]).collect();
    crate::denoise::run(denoise, w, h, &mut r, guide)?;
    for (i, (r, &v)) in r.iter_mut().zip(rod).enumerate() {
        r[1] += v * f(i);
    }
    let (mut w, mut h) = (w, h);
    if double {
        halve(&mut r);
        halve(color);
        (w, h) = (w / 2, h / 2);
        eye.px_per_deg *= 0.5;
    }
    let sum = |c: &[f32; 4]| c[0] * ROD_RGB[0] + c[1] * ROD_RGB[1] + c[2] * ROD_RGB[2];
    let before: Vec<f32> = color.iter().map(sum).collect();
    between(color);
    let rod: Vec<f32> = r.iter().zip(&before).zip(color.iter()).map(|((r, b), c)| (r[1] + sum(c) - b).max(0.0)).collect();
    night_eye(w, h, color, &rod, &eye);
    Ok(())
}

/// 夜の目をかける。rod は桿体の明るさ（色と同じ単位）
/// - 色: Jensen ら 2000「Night Rendering」の式。明るさ（cd/m²）で錐体の割合 s を決め、色度を暗い所の色へ、
///   明るさを桿体の明るさへ、1 − s だけ寄せる。桿体の明るさは D65 の白が同じ明るさになるように割る
/// - ぼけ: Ward Larson ら 1997 の分解能の縞が 1/e に薄れるガウス
/// - どちらも、目が慣れている明るさで決める: 中心窩の 1° の対数の平均と、その画素の明るさの大きい方（対数で平均するのは、
///   月のような小さくとても明るい所が、離れた暗い所の慣れまで変えないように。画素の明るさは、月・星・炎そのものの色のため）
pub fn night_eye(w: usize, h: usize, color: &mut [[f32; 4]], rod: &[f32], e: &NightEye) {
    if e.strength <= 0.0 || rod.len() != color.len() || w * h != color.len() {
        return;
    }
    const XYZ: [[f32; 3]; 3] = [[0.412_390_8, 0.357_584_33, 0.180_480_8], [0.212_639, 0.715_168_65, 0.072_192_32], [0.019_330_818, 0.119_194_78, 0.950_532_15]];
    let m = &crate::scene::XYZ_TO_REC709;
    let y: Vec<[f32; 3]> = color.iter().map(|c| [luminance([c[0], c[1], c[2]]).max(1e-9) * 683.0; 3]).collect();
    // 1° の平均（半値幅 1° のガウス）。広いので、縮めた絵でぼかす
    let ln = y.iter().map(|v| [v[0].ln(); 3]).collect();
    let la: Vec<f32> = blur_wide(w, h, ln, 0.4247 * e.px_per_deg).into_iter().zip(&y).map(|(v, y)| v[0].exp().max(y[0])).collect();
    let (xb, yb) = (0.3127 + (0.25 - 0.3127) * e.blue, 0.3290 + (0.25 - 0.3290) * e.blue);
    let seen: Vec<[f32; 3]> = color
        .par_iter()
        .zip(rod)
        .zip(&la)
        .map(|((c, r), la)| {
            let s = cone_share(*la);
            if s >= 1.0 {
                return [c[0], c[1], c[2]];
            }
            let v: [f32; 3] = std::array::from_fn(|k| (0..3).map(|j| XYZ[k][j] * c[j]).sum());
            let t = v[0] + v[1] + v[2];
            let (x0, y0) = if t > 0.0 && v[1] > 0.0 { (v[0] / t, v[1] / t) } else { (xb, yb) };
            let (x, y) = (xb + (x0 - xb) * s, yb + (y0 - yb) * s);
            let l = r.max(0.0) / ROD_WHITE * (1.0 - s) + v[1].max(0.0) * s;
            let q = [x * l / y, l, (1.0 - x - y) * l / y];
            std::array::from_fn(|k| (0..3).map(|j| m[k][j] * q[j]).sum())
        })
        .collect();
    // 場所ごとの σ（画素）。段ごとにぼかした絵の間を、σ² の比で補う
    let sig: Vec<f32> = la.iter().map(|&l| e.blur * e.px_per_deg / (std::f32::consts::SQRT_2 * std::f32::consts::PI * acuity(l))).collect();
    let top = sig.iter().cloned().fold(0.0, f32::max).min(64.0);
    let mut steps = vec![0.0f32];
    let mut imgs = vec![seen];
    let mut s = 0.35f32;
    while top > 0.35 && *steps.last().unwrap() < top {
        let next = if s >= 4.0 { blur_wide(w, h, imgs[0].clone(), s) } else { gauss(w, h, &imgs[0], s) };
        imgs.push(next);
        steps.push(s);
        s *= std::f32::consts::SQRT_2;
    }
    color.par_iter_mut().enumerate().for_each(|(i, c)| {
        let s = sig[i].min(*steps.last().unwrap());
        let k = steps.iter().rposition(|&t| t <= s).unwrap_or(0).min(steps.len().saturating_sub(2));
        let v = if steps.len() == 1 {
            imgs[0][i]
        } else {
            let (a, b) = (steps[k] * steps[k], steps[k + 1] * steps[k + 1]);
            let t = ((s * s - a) / (b - a)).clamp(0.0, 1.0);
            std::array::from_fn(|j| imgs[k][i][j] * (1.0 - t) + imgs[k + 1][i][j] * t)
        };
        for j in 0..3 {
            c[j] += (v[j] - c[j]) * e.strength;
        }
    });
}

/// 広いガウス: 縦横を半分に縮めながら σ を小さくし、ぼかしてから戻す
pub(crate) fn blur_wide(w: usize, h: usize, px: Vec<[f32; 3]>, sigma: f32) -> Vec<[f32; 3]> {
    let mut im = Img { w, h, px };
    let mut var = sigma * sigma;
    let mut sizes = Vec::new();
    // down は 4 点の双線形（σ² ≈ 1.25 画素²）、up は 3×3 のテント（縮めた側で 0.5 画素² + 双線形 1/6 ほど）
    let mut scale = 1.0f32;
    while var / (scale * scale) > 36.0 && im.w > 8 && im.h > 8 {
        sizes.push((im.w, im.h));
        var -= scale * scale * (1.25 + 4.0 * 0.67);
        im = im.down();
        scale *= 2.0;
    }
    im.px = gauss(im.w, im.h, &im.px, (var / (scale * scale)).max(0.04).sqrt());
    for &(w, h) in sizes.iter().rev() {
        im = im.up(w, h);
    }
    im.px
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
                let s = [self.sample(cx - 1.0, cy - 1.0), self.sample(cx + 1.0, cy - 1.0), self.sample(cx - 1.0, cy + 1.0), self.sample(cx + 1.0, cy + 1.0)];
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

#[cfg(test)]
mod night_tests {
    use super::*;

    /// 見分けられる一番細かい縞は、振幅が 1/e に薄れる。倍の幅の縞は e^(−1/4)
    #[test]
    fn blur_fades_the_finest_grating() {
        let (w, h) = (400usize, 60usize);
        let la = 0.01f32;
        for ppd in [40.0f32, 160.0] {
            for (mult, want) in [(1.0f32, (-1.0f32).exp()), (0.5, (-0.25f32).exp())] {
                let f = acuity(la) * mult / ppd; // 周期/画素
                let val = |x: usize| la / 683.0 * (1.0 + 0.5 * (std::f32::consts::TAU * f * (x as f32 + 0.5 - w as f32 * 0.5)).cos());
                let mut c: Vec<[f32; 4]> = (0..w * h).map(|i| [val(i % w), val(i % w), val(i % w), 1.0]).collect();
                let rod: Vec<f32> = c.iter().map(|v| v[0] * ROD_WHITE).collect();
                night_eye(w, h, &mut c, &rod, &NightEye { strength: 1.0, blue: 0.0, blur: 1.0, px_per_deg: ppd });
                // 中央の 1 周期ぶんより広い所で、縞の成分を取り出す
                let n = (2.0 / f).round() as i64;
                let (mut a, mut m) = (0.0f32, 0.0f32);
                for i in -n..n {
                    let x = (w as i64 / 2 + i) as usize;
                    let v = c[(h / 2) * w + x][1] * 683.0 / la;
                    a += v * (std::f32::consts::TAU * f * (i as f32 + 0.5)).cos() / n as f32;
                    m += v / (2 * n) as f32;
                }
                assert!((a / 0.5 - want).abs() < 0.04, "{ppd} {mult}: {} {want}", a / 0.5);
                assert!((m - 1.0).abs() < 0.02, "{m}");
            }
        }
    }

    /// 縮めてぼかす方法の広がりが σ のとおりか（点を広げて 2 次のモーメントを見る）
    #[test]
    fn wide_blur_has_the_right_width() {
        let n = 401usize;
        for s in [3.0f32, 8.0, 20.0, 40.0] {
            let mut p = vec![[0.0f32; 3]; n * n];
            p[n * (n / 2) + n / 2] = [1.0; 3];
            let o = blur_wide(n, n, p, s);
            let (mut a, mut v) = (0.0f64, 0.0f64);
            for (i, c) in o.iter().enumerate() {
                let x = (i % n) as f64 - (n / 2) as f64;
                a += c[0] as f64;
                v += c[0] as f64 * x * x;
            }
            let got = (v / a).sqrt();
            assert!((got / s as f64 - 1.0).abs() < 0.06, "σ {s}: {got}（和 {a}）");
        }
    }
}
