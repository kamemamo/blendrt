//! 縦横 2 倍の大きさで描いて、デノイズしてから縮める（段階 130。CLI の --double、アドオンの「2 倍で描いて縮める」）。
//!
//! サンプルの数は 1/4 にするので、光線の総数は同じ。デノイズが 2 倍の細かさの手がかり（アルベドと法線）を使えるので、
//! 細い線や模様が残りやすい。効果（ブルーム・回折・夜の目・フィルム）は、縮めた後の大きさでかける。

use crate::metal::Passes;
use crate::scene::{Camera, Settings};
use rayon::prelude::*;

/// 2 倍で描いた 1 サンプルは、仕上がりの画素にすると 4 サンプル分
pub const SAMPLES: u32 = 4;

/// 2 倍で描く設定にする。画素とは別に飛ばす光線（ゴースト・光子）は、減らしたサンプルの分だけ 1 回に多く飛ばす
pub fn setup(st: &mut Settings, cam: &mut Camera) {
    if std::mem::replace(&mut st.double, true) {
        return;
    }
    st.width *= 2;
    st.height *= 2;
    st.samples = st.samples.div_ceil(SAMPLES);
    st.light_fx.caustic_photons = st.light_fx.caustic_photons.saturating_mul(SAMPLES);
    if let Some(l) = cam.lens.as_mut() {
        l.ghost.rays = l.ghost.rays.saturating_mul(SAMPLES);
    }
}

/// 2×2 画素の平均で縮める。w × h は元の大きさ（どちらも偶数）
pub fn halve<const N: usize>(w: usize, h: usize, a: &[[f32; N]]) -> Vec<[f32; N]> {
    if a.is_empty() {
        return Vec::new();
    }
    let (w2, h2) = (w / 2, h / 2);
    (0..w2 * h2)
        .into_par_iter()
        .map(|i| {
            let j = i / w2 * 2 * w + i % w2 * 2;
            std::array::from_fn(|k| 0.25 * (a[j][k] + a[j + 1][k] + a[j + w][k] + a[j + w + 1][k]))
        })
        .collect()
}

fn halve1(w: usize, h: usize, a: &[f32]) -> Vec<f32> {
    let v: Vec<[f32; 1]> = a.iter().map(|&x| [x]).collect();
    halve(w, h, &v).into_iter().map(|x| x[0]).collect()
}

/// 2×2 画素の左上だけを取る（番号や深度のように、平均すると意味がなくなる値）
fn pick<T: Copy>(w: usize, a: &[T]) -> Vec<T> {
    a.iter().enumerate().filter(|(i, _)| i % w % 2 == 0 && i / w % 2 == 0).map(|(_, &v)| v).collect()
}

/// デノイズしない（Combined のほかの）パスを縮める。w × h は元の大きさ
pub fn halve_passes(w: usize, h: usize, p: &mut Passes) {
    p.albedo = halve(w, h, &p.albedo);
    p.denoise_normal = halve(w, h, &p.denoise_normal);
    p.normal = halve(w, h, &p.normal);
    p.uv = halve(w, h, &p.uv);
    p.mist = halve1(w, h, &p.mist);
    for g in &mut p.lightgroups {
        *g = halve(w, h, g);
    }
    p.depth = pick(w, &p.depth);
    p.position = pick(w, &p.position);
    p.object_index = pick(w, &p.object_index);
    p.material_index = pick(w, &p.material_index);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_and_picks() {
        let a: Vec<[f32; 1]> = (0..8).map(|i| [i as f32]).collect(); // 4×2
        assert_eq!(halve(4, 2, &a), vec![[2.5], [4.5]]);
        assert_eq!(pick(4, &a), vec![[0.0], [2.0]]);
        assert!(halve::<4>(4, 2, &[]).is_empty());
    }
}
