//! Blender のカーブマッピング（RGB Curves / Vector Curves / Float Curve）を表にする。
//! blenkernel/intern/colortools.cc（curvemap_make_table, BKE_curvemap_evaluateF）と
//! Cycles の blender/util.h（curvemapping_color_to_array など）の移植:
//!   Copyright Blender Foundation / Blender Authors
//!   SPDX-License-Identifier: GPL-2.0-or-later（Blender 本体） / Apache-2.0（Cycles）

use crate::blend::View;

const CM_RESOL: usize = 32;
const CM_TABLE: usize = 256;
const CUMA_EXTEND_EXTRAPOLATE: i32 = 1 << 4;
const CUMA_USE_WRAPPING: i32 = 1 << 5;
const CUMA_HANDLE_VECTOR: i32 = 1 << 1;
const CUMA_HANDLE_AUTO_ANIM: i32 = 1 << 2;
/// Cycles の RAMP_TABLE_SIZE
pub const RAMP_TABLE_SIZE: usize = 256;

/// 制御点の向き（HD_AUTO / HD_VECT / HD_AUTO_ANIM）
#[derive(Clone, Copy, PartialEq)]
enum Hd {
    Auto,
    Vect,
    AutoAnim,
}

#[derive(Clone, Copy)]
struct Bez {
    /// vec[0] 左ハンドル, vec[1] 点, vec[2] 右ハンドル（x, y）
    v: [[f32; 2]; 3],
    h1: Hd,
    h2: Hd,
}

/// 1 本のカーブの表（CurveMap の table と範囲・外挿の向き）
pub struct CurveTable {
    mintable: f32,
    range: f32,
    ext_in: [f32; 2],
    ext_out: [f32; 2],
    table: Vec<[f32; 2]>,
    /// 制御点の x の最初と最後（Cycles の curvemap_minmax_curve）
    pub first_x: f32,
    pub last_x: f32,
}

/// カーブマッピング（最大 4 本）
pub struct Mapping {
    flag: i32,
    pub curves: Vec<Option<CurveTable>>,
}

fn len2(a: [f32; 2]) -> f32 {
    (a[0] * a[0] + a[1] * a[1]).sqrt()
}

/// calchandle_curvemap
fn calchandle(b: &mut Bez, prev: Option<Bez>, next: Option<Bez>) {
    let p2 = b.v[1];
    let (p1, p3);
    match (prev, next) {
        (None, Some(n)) => {
            p3 = n.v[1];
            p1 = [2.0 * p2[0] - p3[0], 2.0 * p2[1] - p3[1]];
        }
        (Some(p), None) => {
            p1 = p.v[1];
            p3 = [2.0 * p2[0] - p1[0], 2.0 * p2[1] - p1[1]];
        }
        (Some(p), Some(n)) => {
            p1 = p.v[1];
            p3 = n.v[1];
        }
        (None, None) => return,
    }
    let dva = [p2[0] - p1[0], p2[1] - p1[1]];
    let dvb = [p3[0] - p2[0], p3[1] - p2[1]];
    let mut la = len2(dva);
    let mut lb = len2(dvb);
    if la == 0.0 {
        la = 1.0;
    }
    if lb == 0.0 {
        lb = 1.0;
    }
    let auto = |h: Hd| matches!(h, Hd::Auto | Hd::AutoAnim);
    if auto(b.h1) || auto(b.h2) {
        let t = [dvb[0] / lb + dva[0] / la, dvb[1] / lb + dva[1] / la];
        let len = len2(t) * 2.5614;
        if len != 0.0 {
            if auto(b.h1) {
                let l = la / len;
                b.v[0] = [p2[0] - t[0] * l, p2[1] - t[1] * l];
                if b.h1 == Hd::AutoAnim {
                    if let (Some(p), Some(n)) = (prev, next) {
                        let yd1 = p.v[1][1] - b.v[1][1];
                        let yd2 = n.v[1][1] - b.v[1][1];
                        if (yd1 <= 0.0 && yd2 <= 0.0) || (yd1 >= 0.0 && yd2 >= 0.0) {
                            b.v[0][1] = b.v[1][1];
                        } else if yd1 <= 0.0 {
                            b.v[0][1] = p.v[1][1].max(b.v[0][1]);
                        } else {
                            b.v[0][1] = p.v[1][1].min(b.v[0][1]);
                        }
                    }
                }
            }
            if auto(b.h2) {
                let l = lb / len;
                b.v[2] = [p2[0] + t[0] * l, p2[1] + t[1] * l];
                if b.h2 == Hd::AutoAnim {
                    if let (Some(p), Some(n)) = (prev, next) {
                        let yd1 = p.v[1][1] - b.v[1][1];
                        let yd2 = n.v[1][1] - b.v[1][1];
                        if (yd1 <= 0.0 && yd2 <= 0.0) || (yd1 >= 0.0 && yd2 >= 0.0) {
                            b.v[2][1] = b.v[1][1];
                        } else if yd1 <= 0.0 {
                            b.v[2][1] = n.v[1][1].min(b.v[2][1]);
                        } else {
                            b.v[2][1] = n.v[1][1].max(b.v[2][1]);
                        }
                    }
                }
            }
        }
    }
    if b.h1 == Hd::Vect {
        b.v[0] = [p2[0] - dva[0] / 3.0, p2[1] - dva[1] / 3.0];
    }
    if b.h2 == Hd::Vect {
        b.v[2] = [p2[0] + dvb[0] / 3.0, p2[1] + dvb[1] / 3.0];
    }
}

/// BKE_curve_correct_bezpart
fn correct_bezpart(v1: [f32; 2], v2: &mut [f32; 2], v3: &mut [f32; 2], v4: [f32; 2]) {
    let h1 = [v1[0] - v2[0], v1[1] - v2[1]];
    let h2 = [v4[0] - v3[0], v4[1] - v3[1]];
    let len = v4[0] - v1[0];
    let (l1, l2) = (h1[0].abs(), h2[0].abs());
    if l1 + l2 == 0.0 {
        return;
    }
    if l1 + l2 > len {
        let fac = len / (l1 + l2);
        *v2 = [v1[0] - fac * h1[0], v1[1] - fac * h1[1]];
        *v3 = [v4[0] - fac * h2[0], v4[1] - fac * h2[1]];
    }
}

/// BKE_curve_forward_diff_bezier（it + 1 個の値）
fn forward_diff(q0: f32, q1: f32, q2: f32, q3: f32, it: usize) -> Vec<f32> {
    let mut f = it as f32;
    let rt0 = q0;
    let rt1 = 3.0 * (q1 - q0) / f;
    f *= f;
    let rt2 = 3.0 * (q0 - 2.0 * q1 + q2) / f;
    f *= it as f32;
    let rt3 = (q3 - q0 + 3.0 * (q1 - q2)) / f;
    let (mut a, mut b, mut c, d) = (rt0, rt1 + rt2 + rt3, 2.0 * rt2 + 6.0 * rt3, 6.0 * rt3);
    let mut out = Vec::with_capacity(it + 1);
    for _ in 0..=it {
        out.push(a);
        a += b;
        b += c;
        c += d;
    }
    out
}

/// curve_eval_bezier_point: 区間を CM_RESOL 個の点にする
fn eval_segment(start: &Bez, end: &Bez, out: &mut Vec<[f32; 2]>) {
    let mut s2 = start.v[2];
    let mut e0 = end.v[0];
    correct_bezpart(start.v[1], &mut s2, &mut e0, end.v[1]);
    let xs = forward_diff(start.v[1][0], s2[0], e0[0], end.v[1][0], CM_RESOL - 1);
    let ys = forward_diff(start.v[1][1], s2[1], e0[1], end.v[1][1], CM_RESOL - 1);
    out.extend(xs.into_iter().zip(ys).map(|(x, y)| [x, y]));
}

fn calc_extend(flag: i32, ext_in: [f32; 2], ext_out: [f32; 2], x: f32, first: [f32; 2], last: [f32; 2]) -> f32 {
    if x <= first[0] {
        if flag & CUMA_EXTEND_EXTRAPOLATE == 0 {
            return first[1];
        }
        if ext_in[0] == 0.0 {
            return first[1] + ext_in[1] * 10000.0;
        }
        return first[1] + ext_in[1] * (x - first[0]) / ext_in[0];
    }
    if x >= last[0] {
        if flag & CUMA_EXTEND_EXTRAPOLATE == 0 {
            return last[1];
        }
        if ext_out[0] == 0.0 {
            return last[1] - ext_out[1] * 10000.0;
        }
        return last[1] + ext_out[1] * (x - last[0]) / ext_out[0];
    }
    0.0
}

/// curvemap_make_table（clipr は表の範囲の既定）
fn make_table(flag: i32, clip_x: [f32; 2], pts: &[(f32, f32, i32)]) -> CurveTable {
    let wrap = flag & CUMA_USE_WRAPPING != 0;
    let mut mintable = clip_x[0];
    let mut maxtable = clip_x[1];
    let n = pts.len().max(2);
    let zero = Bez { v: [[0.0; 2]; 3], h1: Hd::Auto, h2: Hd::Auto };
    let mut bz = vec![zero; n];
    if pts.len() >= 2 {
        for (b, &(x, y, f)) in bz.iter_mut().zip(pts) {
            mintable = mintable.min(x);
            maxtable = maxtable.max(x);
            b.v[1] = [x, y];
            let h = if f & CUMA_HANDLE_VECTOR != 0 {
                Hd::Vect
            } else if f & CUMA_HANDLE_AUTO_ANIM != 0 {
                Hd::AutoAnim
            } else {
                Hd::Auto
            };
            b.h1 = h;
            b.h2 = h;
        }
    } else {
        mintable = 0.0;
        maxtable = 0.0;
    }
    let table_range = maxtable - mintable;
    let mut pre = bz[n - 1];
    let mut post = bz[0];
    if wrap {
        pre.h1 = bz[n - 1].h2;
        pre.h2 = bz[n - 1].h2;
        pre.v[1] = [bz[n - 1].v[1][0] - table_range, bz[n - 1].v[1][1]];
        post.h1 = bz[0].h1;
        post.h2 = bz[0].h1;
        post.v[1] = [bz[0].v[1][0] + table_range, bz[0].v[1][1]];
    }
    let mut prev = if wrap { Some(pre) } else { None };
    for a in 0..n {
        let next = if a != n - 1 { Some(bz[a + 1]) } else if wrap { Some(post) } else { None };
        let mut b = bz[a];
        calchandle(&mut b, prev, next);
        bz[a] = b;
        prev = Some(bz[a]);
    }
    pre.v[0] = [bz[n - 1].v[0][0] - table_range, bz[n - 1].v[0][1]];
    pre.v[2] = [bz[n - 1].v[2][0] - table_range, bz[n - 1].v[2][1]];
    post.v[0] = [bz[0].v[0][0] + table_range, bz[0].v[0][1]];
    post.v[2] = [bz[0].v[2][0] + table_range, bz[0].v[2][1]];

    // 端のハンドルは隣の点の中心ではなく、近いハンドルの方へ向ける
    if n > 2 && !wrap {
        if bz[0].h2 == Hd::Auto {
            let hlen = len2([bz[0].v[2][0] - bz[0].v[1][0], bz[0].v[2][1] - bz[0].v[1][1]]);
            let mut v = bz[1].v[0];
            v[0] = v[0].max(bz[0].v[1][0]);
            let v = [v[0] - bz[0].v[1][0], v[1] - bz[0].v[1][1]];
            let nlen = len2(v);
            if nlen > f32::EPSILON {
                let v = [v[0] * hlen / nlen, v[1] * hlen / nlen];
                bz[0].v[2] = [bz[0].v[1][0] + v[0], bz[0].v[1][1] + v[1]];
                bz[0].v[0] = [bz[0].v[1][0] - v[0], bz[0].v[1][1] - v[1]];
            }
        }
        let a = n - 1;
        if bz[a].h2 == Hd::Auto {
            let hlen = len2([bz[a].v[1][0] - bz[a].v[0][0], bz[a].v[1][1] - bz[a].v[0][1]]);
            let mut v = bz[a - 1].v[2];
            v[0] = v[0].min(bz[a].v[1][0]);
            let v = [v[0] - bz[a].v[1][0], v[1] - bz[a].v[1][1]];
            let nlen = len2(v);
            if nlen > f32::EPSILON {
                let v = [v[0] * hlen / nlen, v[1] * hlen / nlen];
                bz[a].v[0] = [bz[a].v[1][0] + v[0], bz[a].v[1][1] + v[1]];
                bz[a].v[2] = [bz[a].v[1][0] - v[0], bz[a].v[1][1] - v[1]];
            }
        }
    }

    let mut all: Vec<[f32; 2]> = Vec::new();
    if wrap {
        eval_segment(&pre, &bz[0], &mut all);
    }
    for a in 0..n - 1 {
        eval_segment(&bz[a], &bz[a + 1], &mut all);
    }
    if wrap {
        eval_segment(&bz[n - 1], &post, &mut all);
    }

    let unit = |v: [f32; 2]| -> [f32; 2] {
        let l = len2(v);
        if l == 0.0 {
            [-1.0, 0.0]
        } else {
            [v[0] / l, v[1] / l]
        }
    };
    let ext_in = unit([bz[0].v[0][0] - bz[0].v[1][0], bz[0].v[0][1] - bz[0].v[1][1]]);
    let ext_out = unit([bz[n - 1].v[1][0] - bz[n - 1].v[2][0], bz[n - 1].v[1][1] - bz[n - 1].v[2][1]]);

    let range = table_range / CM_TABLE as f32;
    let inv_range = if range != 0.0 { 1.0 / range } else { 0.0 };
    let first = all[0];
    let lasti = all.len() - 1;
    let last = all[lasti];
    let mut table = Vec::with_capacity(CM_TABLE + 1);
    let mut p = 0usize;
    for a in 0..=CM_TABLE {
        let cur_x = mintable + range * a as f32;
        while cur_x >= all[p][0] && p != lasti {
            p += 1;
        }
        let y = if (p == 0 || (p == lasti && cur_x >= all[p][0])) && !wrap {
            if (cur_x - all[p][0]).abs() <= 1e-6 {
                all[p][1]
            } else {
                calc_extend(flag, ext_in, ext_out, cur_x, first, last)
            }
        } else {
            let mut f1 = all[p][0] - all[p - 1][0];
            let f2 = all[p][0] - cur_x;
            f1 = if f1 > f32::EPSILON { f2 / f1 } else { 0.0 };
            f1 * all[p - 1][1] + (1.0 - f1) * all[p][1]
        };
        table.push([cur_x, y]);
    }
    let first_x = pts.first().map(|p| p.0).unwrap_or(0.0);
    let last_x = pts.last().map(|p| p.0).unwrap_or(0.0);
    CurveTable { mintable, range: inv_range, ext_in, ext_out, table, first_x, last_x }
}

impl Mapping {
    /// DNA の CurveMapping を読んで表を作る（BKE_curvemapping_changed_all）
    pub fn read(cm: &View) -> Mapping {
        let flag = cm.i32_or("flag", 0);
        let clip = cm.sub("clipr");
        let clip_x = [clip.map(|c| c.f32_or("xmin", 0.0)).unwrap_or(0.0), clip.map(|c| c.f32_or("xmax", 1.0)).unwrap_or(1.0)];
        let mut curves = Vec::new();
        for i in 0..4 {
            let Some(m) = cm.sub_at("cm", i) else {
                curves.push(None);
                continue;
            };
            let tot = m.i32_or("totpoint", 0).max(0) as usize;
            let ptr = m.ptr("curve");
            if ptr == 0 || tot == 0 {
                curves.push(None);
                continue;
            }
            let mut pts: Vec<(f32, f32, i32)> = (0..tot)
                .filter_map(|k| m.array_elem(ptr, "CurveMapPoint", k))
                .map(|p| (p.f32_or("x", 0.0), p.f32_or("y", 0.0), p.i32_or("flag", 0)))
                .collect();
            if pts.is_empty() {
                curves.push(None);
                continue;
            }
            // 制御点は x の順（安定ソート）
            pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            curves.push(Some(make_table(flag, clip_x, &pts)));
        }
        Mapping { flag, curves }
    }

    pub fn extrapolate(&self) -> bool {
        self.flag & CUMA_EXTEND_EXTRAPOLATE != 0
    }

    /// BKE_curvemap_evaluateF（カーブ i。無ければそのまま返す）
    pub fn eval(&self, i: usize, x: f32) -> f32 {
        let Some(Some(c)) = self.curves.get(i) else { return x };
        let fi = (x - c.mintable) * c.range;
        let ii = fi as i32;
        if fi < 0.0 || fi > CM_TABLE as f32 {
            return calc_extend(self.flag, c.ext_in, c.ext_out, x, c.table[0], c.table[CM_TABLE]);
        }
        if ii < 0 {
            return c.table[0][1];
        }
        if ii as usize >= CM_TABLE {
            return c.table[CM_TABLE][1];
        }
        let f = fi - ii as f32;
        (1.0 - f) * c.table[ii as usize][1] + f * c.table[ii as usize + 1][1]
    }

    /// curvemapping_minmax: 最初の n 本の制御点の x の範囲
    pub fn minmax(&self, n: usize) -> (f32, f32) {
        let mut lo = f32::MAX;
        let mut hi = -f32::MAX;
        for c in self.curves.iter().take(n).flatten() {
            lo = lo.min(c.first_x);
            hi = hi.max(c.last_x);
        }
        if lo > hi {
            (0.0, 1.0)
        } else {
            (lo, hi)
        }
    }
}
