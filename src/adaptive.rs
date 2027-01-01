//! きれいになった所から描くのを止める（段階 129。CLI の --adaptive、アドオンの「きれいな所を早く止める」）。
//!
//! サンプルを前半と後半に分けて別々にデノイズし、表示に近い明るさで比べる。差が小さい 8×8 画素の升目は、もう描かない。
//! 仕上げと同じようにデノイズした絵で比べるので、デノイズで消えるノイズのために描き続けることがない。
//! 比べるのは 32・64・128 … サンプル（2 倍ごと）で、残った升目だけを詰めて GPU に渡す。

use crate::denoise::{self, Guide};
use crate::metal::Renderer;
use anyhow::Result;
use rayon::prelude::*;
use std::time::Instant;

/// 升目の大きさ（GPU に渡す組と同じ）
pub const TILE: usize = 8;
/// 初めて比べるサンプルの数（2 倍の大きさで描くときは、画素が 4 倍あるので 1/4）
const FIRST: u32 = 32;

/// ある時点までのサンプルの和: 色（w はサンプルの数。ゴーストなど別に足す光も含む）と、デノイズしない明るい点の明るさ
pub type Sums = (Vec<[f32; 4]>, Vec<f32>);

pub struct Adaptive {
    start: u32,
    total: u32,
    /// 許す差（0〜255 の明るさで測った、絵の誤差の見積もり）
    limit: f32,
    /// 比べる前に掛ける露出の倍率
    gain: f32,
    /// 比べるときのデノイズ
    mode: &'static str,
    /// 縦横 2 倍で描いて縮める（段階 130）。縮めた絵で比べる
    double: bool,
    first: u32,
    size: (usize, usize),
    /// まだ描いている升目
    on: Vec<bool>,
    left: usize,
    prev: Option<Sums>,
    /// 前半と後半の絵（止めた升目は、止めたときのまま）
    half: [Vec<[f32; 4]>; 2],
    keep: [Vec<f32>; 2],
    done: u32,
    /// 画素あたりのサンプルの平均
    mean: f64,
    judge: f64,
}

/// 1 回分の進み
pub struct Step {
    /// 描いている升目が受け取ったサンプルの数
    pub done: u32,
    /// まだ描いている升目の割合（0〜1）
    pub left: f32,
    /// 1 サンプルにかかった秒（比べる時間は入らない）
    pub per_sample: f64,
    pub end: bool,
}

impl Adaptive {
    /// start 番から、多くて total サンプル描く。denoise は仕上げのデノイズ、ev は表示の露出、double は 2 倍で描いて縮めるか。シェーダーを用意する前に呼ぶ
    pub fn new(r: &mut Renderer, start: u32, total: u32, limit: f32, denoise: &str, ev: f32, double: bool) -> Self {
        let size = r.size();
        let n = size.0.div_ceil(TILE) * size.1.div_ceil(TILE);
        let film = r.film();
        r.set_adaptive(true);
        Adaptive {
            start,
            total,
            limit,
            gain: (if film.id > 0 { ev + film.ev } else { ev }).exp2(),
            double,
            first: if double { FIRST / crate::double::SAMPLES } else { FIRST },
            mode: match denoise {
                "off" | "none" => "off",
                "atrous" => "atrous",
                _ => "fast",
            },
            size,
            on: vec![true; n],
            left: n,
            prev: None,
            half: Default::default(),
            keep: Default::default(),
            done: 0,
            mean: 0.0,
            judge: 0.0,
        }
    }

    /// 多くて n サンプル描く。比べるサンプルの数に届いたら、比べて升目を減らす
    pub fn step(&mut self, r: &mut Renderer, n: u32) -> Result<Step> {
        let mut per_sample = 0.0;
        if self.done < self.total && self.left > 0 {
            let stop = if self.done < self.first / 2 { self.first / 2 } else { (self.done + 1).next_power_of_two() };
            let n = n.max(1).min(stop - self.done).min(self.total - self.done);
            let t = Instant::now();
            r.render_range(self.start.wrapping_add(self.done), n, |_| {})?;
            per_sample = t.elapsed().as_secs_f64() / n as f64;
            self.done += n;
            self.mean += n as f64 * self.left as f64 / self.on.len() as f64;
            if self.done == stop && self.done < self.total {
                let t = Instant::now();
                self.look(r)?;
                self.judge += t.elapsed().as_secs_f64();
            }
        }
        let end = self.done >= self.total || self.left == 0;
        Ok(Step { done: self.done, left: self.left as f32 / self.on.len() as f32, per_sample, end })
    }

    /// 前の区切りからのサンプルと、それまでのサンプルを比べる
    fn look(&mut self, r: &mut Renderer) -> Result<()> {
        // 上限まで届く前にもう比べないなら、写しを作らない
        if self.done < self.first && self.total <= self.first {
            return Ok(());
        }
        let now = r.sums();
        if let Some(prev) = &self.prev {
            let (w, h) = self.size;
            let tw = w.div_ceil(TILE);
            for (k, half) in self.half.iter_mut().enumerate() {
                half.resize(w * h, [0.0; 4]);
                let on = &self.on;
                // k = 0: 前の区切りまで、1: その後
                half.par_iter_mut().enumerate().filter(|(i, _)| on[i / w / TILE * tw + i % w / TILE]).for_each(|(i, c)| {
                    let (a, s) = (prev.0[i], now.0[i]);
                    let d: [f32; 4] = if k == 0 { a } else { std::array::from_fn(|j| s[j] - a[j]) };
                    *c = [d[0] / d[3], d[1] / d[3], d[2] / d[3], 1.0];
                });
                if !now.1.is_empty() {
                    self.keep[k].resize(w * h, 0.0);
                    self.keep[k].par_iter_mut().enumerate().filter(|(i, _)| on[i / w / TILE * tw + i % w / TILE]).for_each(|(i, c)| {
                        let (a, s) = (prev.0[i][3], now.0[i][3]);
                        let b = prev.1.get(i).copied().unwrap_or(0.0);
                        *c = if k == 0 { b / a } else { (now.1[i] - b) / (s - a) };
                    });
                }
            }
            let (albedo, normal) = r.guides();
            let guide = Guide::raw(&albedo, &normal);
            let [a, b] = [0, 1].map(|k| {
                let mut c = self.half[k].clone();
                let keep: &[f32] = if now.1.is_empty() { &[] } else { &self.keep[k] };
                let e = denoise::run_keep(self.mode, w, h, &mut c, &guide, keep).err();
                (c, e)
            });
            if let Some(e) = a.1.or(b.1) {
                if self.mode == "atrous" {
                    return Err(e);
                }
                // OIDN がなければ、仕上げと同じく自前のフィルタで比べる
                self.mode = "atrous";
                return self.look(r);
            }
            let keep = if self.double {
                let (a, b) = (crate::double::halve(w, h, &a.0), crate::double::halve(w, h, &b.0));
                select(w / 2, h / 2, TILE / 2, self.gain, self.limit, &a, &b)
            } else {
                select(w, h, TILE, self.gain, self.limit, &a.0, &b.0)
            };
            self.on.iter_mut().zip(keep).for_each(|(o, k)| *o &= k);
            let act: Vec<(u32, u32)> = (0..self.on.len()).filter(|&i| self.on[i]).map(|i| ((i % tw) as u32, (i / tw) as u32)).collect();
            self.left = act.len();
            r.set_active(&act)?;
        }
        self.prev = Some(now);
        Ok(())
    }

    /// 描いた画素あたりのサンプルの平均
    pub fn mean(&self) -> f64 {
        self.mean
    }

    /// 結果の説明（サンプルの数は、仕上がりの画素あたり）
    pub fn summary(&self) -> String {
        let k = if self.double { crate::double::SAMPLES } else { 1 };
        format!(
            "早く止める: 平均 {:.0} サンプル（上限 {}）、最後まで描いた所 {:.0}%、比べる時間 {:.2} 秒",
            self.mean * k as f64,
            self.total * k,
            self.left as f64 / self.on.len() as f64 * 100.0,
            self.judge
        )
    }
}

/// リニアの値 → 表示に近い明るさ（0〜255）。明るい所をなだらかに丸めてから sRGB の曲線をかける
fn tone(c: f32, gain: f32) -> f32 {
    let c = c.max(0.0) * gain;
    let x = c / (1.0 + c);
    255.0 * if x < 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

/// 2 枚の絵の差から、升目ごとにまだ描くかを決める。2 枚の平均の誤差は差の半分なので、差の二乗の 1/4 を、まわりの 9 個の升目でならす
fn select(w: usize, h: usize, tile: usize, gain: f32, limit: f32, a: &[[f32; 4]], b: &[[f32; 4]]) -> Vec<bool> {
    let (tw, th) = (w.div_ceil(tile), h.div_ceil(tile));
    let e: Vec<(f64, f64)> = (0..tw * th)
        .into_par_iter()
        .map(|t| {
            let (x0, y0) = (t % tw * tile, t / tw * tile);
            let (x1, y1) = ((x0 + tile).min(w), (y0 + tile).min(h));
            let mut s = 0.0;
            for i in (y0..y1).flat_map(|y| (x0..x1).map(move |x| y * w + x)) {
                s += (0..3).map(|k| (tone(a[i][k], gain) - tone(b[i][k], gain)).powi(2)).sum::<f32>() as f64 / 12.0;
            }
            (s, ((x1 - x0) * (y1 - y0)) as f64)
        })
        .collect();
    (0..tw * th)
        .map(|t| {
            let (x, y) = (t % tw, t / tw);
            let (mut s, mut n) = (0.0, 0.0);
            for j in y.saturating_sub(1)..(y + 2).min(th) {
                for i in x.saturating_sub(1)..(x + 2).min(tw) {
                    s += e[j * tw + i].0;
                    n += e[j * tw + i].1;
                }
            }
            // 非有限の値が混ざったときは、描き続ける
            !((s / n).sqrt() < limit as f64)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 差のある升目と、その隣だけが残る。端の升目は欠けていてもよい
    #[test]
    fn keeps_tiles_around_difference() {
        let (w, h) = (44, 20); // 6×3 個の升目
        let a = vec![[0.2f32, 0.2, 0.2, 1.0]; w * h];
        let mut b = a.clone();
        b[9 * w + 9] = [5.0, 5.0, 5.0, 1.0]; // 升目 (1, 1)
        let on = select(w, h, TILE, 1.0, 1.0, &a, &b);
        let want: Vec<bool> = (0..18).map(|t| t % 6 <= 2).collect();
        assert_eq!(on, want);
        assert!(select(w, h, TILE, 1.0, 1.0, &a, &a).iter().all(|&x| !x));
        b[0][0] = f32::INFINITY;
        assert!(select(w, h, TILE, 1.0, 1e9, &a, &b)[0]);
    }

    /// 明るさの差が一様なら、誤差の見積もりはその半分
    #[test]
    fn limit_is_half_of_difference() {
        let (a, b) = (vec![[0.2f32, 0.2, 0.2, 1.0]; 64], vec![[0.25f32, 0.25, 0.25, 1.0]; 64]);
        let d = (tone(0.25, 2.0) - tone(0.2, 2.0)) / 2.0;
        assert!(select(8, 8, TILE, 2.0, d * 0.99, &a, &b)[0]);
        assert!(!select(8, 8, TILE, 2.0, d * 1.01, &a, &b)[0]);
    }
}
