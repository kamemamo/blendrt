//! 多角形の面を Blender と同じに三角形に分ける（段階 28）。
//!
//! Blender の `mesh_tessellate.cc`（mesh_calc_tessellation_for_face）と `polyfill_2d.cc`（BLI_polyfill_calc）の移植
//! （GPL-2.0-or-later、Blender Authors）。Cycles は Blender のメッシュの corner_tris をそのまま使うので、
//! 同じ三角形にするとスムーズな面の法線の補間や、平らでない面の形が Cycles と同じになる。
//! - 三角形: そのまま
//! - 四角形: 0-2 の対角線。0-1-2 と 0-2-3 が逆を向くときだけ 1-3（is_quad_flip_v3_first_third_fast）
//! - 5 角形以上: Newell の法線で平面に写し、耳切り法（偶数番目から切る・行ったり来たりする Blender の変形）
//!
//! Blender は macOS で -ffp-contract=off でビルドされているので、float の計算を同じ順に書けば同じ結果になる。
//! polyfill の KD 木と、ぶつかった頂点のキャッシュは速くするためだけのもので結果は変わらないので、ここでは
//! 凹な頂点を全部調べる（同じ集合を同じ判定式で調べる）。

use crate::math::V3;

const CONCAVE: i8 = -1;
const TANGENTIAL: i8 = 0;
const CONVEX: i8 = 1;

/// 面の頂点（オブジェクトのローカル座標、面の順）を三角形に分け、頂点の添字の三つ組を out に足す
pub fn tessellate(pts: &[V3], out: &mut Vec<[usize; 3]>) {
    match pts.len() {
        0..=2 => {}
        3 => out.push([0, 1, 2]),
        4 => {
            if quad_flip(pts[0], pts[1], pts[2], pts[3]) {
                out.push([0, 1, 3]);
                out.push([1, 2, 3]);
            } else {
                out.push([0, 1, 2]);
                out.push([0, 2, 3]);
            }
        }
        n => {
            // Newell の法線（向きは面と同じ。写した 2D の多角形は時計回りになる）
            let mut nrm = [0.0f32; 3];
            let mut prev = pts[n - 1];
            for &cur in pts {
                nrm[0] += (prev[1] - cur[1]) * (prev[2] + cur[2]);
                nrm[1] += (prev[2] - cur[2]) * (prev[0] + cur[0]);
                nrm[2] += (prev[0] - cur[0]) * (prev[1] + cur[1]);
                prev = cur;
            }
            let d = nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2];
            if d > 1.0e-35 {
                let s = 1.0 / d.sqrt();
                nrm = [nrm[0] * s, nrm[1] * s, nrm[2] * s];
            } else {
                nrm = [0.0, 0.0, 1.0];
            }
            let (ax, ay) = axis_negate(nrm);
            let coords: Vec<[f32; 2]> =
                pts.iter().map(|p| [ax[0] * p[0] + ax[1] * p[1] + ax[2] * p[2], ay[0] * p[0] + ay[1] * p[1] + ay[2] * p[2]]).collect();
            polyfill(&coords, out);
        }
    }
}

/// is_quad_flip_v3_first_third_fast: 0-1-2 と 0-2-3 の向きが逆なら（0-2 で分けると裏返る）true
fn quad_flip(v1: V3, v2: V3, v3: V3, v4: V3) -> bool {
    let d12 = [v2[0] - v1[0], v2[1] - v1[1], v2[2] - v1[2]];
    let d13 = [v3[0] - v1[0], v3[1] - v1[1], v3[2] - v1[2]];
    let d14 = [v4[0] - v1[0], v4[1] - v1[1], v4[2] - v1[2]];
    let ca = cross3(d12, d13);
    let cb = cross3(d14, d13);
    ca[0] * cb[0] + ca[1] * cb[1] + ca[2] * cb[2] > 0.0
}

fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// axis_dominant_v3_to_m3_negate: -normal に直交する 2 本の軸（写した座標の x と y）
fn axis_negate(normal: V3) -> (V3, V3) {
    let n = [-normal[0], -normal[1], -normal[2]];
    let f = n[0] * n[0] + n[1] * n[1];
    if f > f32::EPSILON {
        let d = 1.0 / f.sqrt();
        let r1 = [n[1] * d, -n[0] * d, 0.0];
        let r2 = [-n[2] * r1[1], n[2] * r1[0], n[0] * r1[1] - n[1] * r1[0]];
        (r1, r2)
    } else {
        ([if n[2] < 0.0 { -1.0 } else { 1.0 }, 0.0, 0.0], [0.0, 1.0, 0.0])
    }
}

fn signum(a: f32) -> i8 {
    if a > 0.0 {
        CONVEX
    } else if a == 0.0 {
        TANGENTIAL
    } else {
        CONCAVE
    }
}

/// span_tri_v2_sign（area_tri_signed_v2_alt_2x(v3, v2, v1) の符号）
fn span_sign(v1: [f32; 2], v2: [f32; 2], v3: [f32; 2]) -> i8 {
    let d2 = [v2[0] - v3[0], v2[1] - v3[1]];
    let d3 = [v1[0] - v3[0], v1[1] - v3[1]];
    signum((d2[0] * d3[1]) - (d3[0] * d2[1]))
}

/// BLI_polyfill_calc（coords_sign = 1: 時計回りとして渡す）
fn polyfill(coords: &[[f32; 2]], out: &mut Vec<[usize; 3]>) {
    let n = coords.len();
    let mut next: Vec<usize> = (0..n).map(|i| (i + 1) % n).collect();
    let mut prev: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let mut alive = vec![true; n];
    let sign_of = |prev: &[usize], next: &[usize], i: usize| span_sign(coords[prev[i]], coords[i], coords[next[i]]);
    let mut sign: Vec<i8> = (0..n).map(|i| sign_of(&prev, &next, i)).collect();
    let mut concave = sign.iter().filter(|&&s| s != CONVEX).count();
    let mut count = n;
    let mut head = 0usize; // pf->indices

    // pf_ear_tip_check
    let ear_ok = |tip: usize, accept: i8, sign: &[i8], prev: &[usize], next: &[usize], alive: &[bool], concave: usize| -> bool {
        if concave == 0 {
            return true;
        }
        if sign[tip] != accept {
            return false;
        }
        // tri_isect_precomputed_init / _test（頂点の順は tip, next, prev）
        let ind = [tip, next[tip], prev[tip]];
        let vs = ind.map(|i| coords[i]);
        let e = [[vs[1][0] - vs[0][0], vs[1][1] - vs[0][1]], [vs[2][0] - vs[1][0], vs[2][1] - vs[1][1]], [vs[0][0] - vs[2][0], vs[0][1] - vs[2][1]]];
        let c =
            [(e[0][0] * vs[0][1]) - (vs[0][0] * e[0][1]), (e[1][0] * vs[1][1]) - (vs[1][0] * e[1][1]), (e[2][0] * vs[2][1]) - (vs[2][0] * e[2][1])];
        for j in 0..coords.len() {
            if !alive[j] || sign[j] == CONVEX || ind.contains(&j) {
                continue;
            }
            let co = coords[j];
            if (e[1][1] * co[0]) - (e[1][0] * co[1]) + c[1] >= 0.0
                && (e[2][1] * co[0]) - (e[2][0] * co[1]) + c[2] >= 0.0
                && (e[0][1] * co[0]) - (e[0][0] * co[1]) + c[0] >= 0.0
            {
                return false;
            }
        }
        true
    };

    let mut ear_init = head;
    let mut reverse = false;
    while count > 3 {
        // pf_ear_tip_find
        let mut found = None;
        'pass: for accept in [CONVEX, TANGENTIAL] {
            let mut e = ear_init;
            for _ in 0..count {
                if ear_ok(e, accept, &sign, &prev, &next, &alive, concave) {
                    found = Some(e);
                    break 'pass;
                }
                e = if reverse { prev[e] } else { next[e] };
            }
        }
        let ear = found.unwrap_or_else(|| {
            // 耳が見つからない（縮退した多角形）: 凹でない頂点、無ければ最後に見た頂点
            let mut e = ear_init;
            for _ in 0..count {
                if sign[e] != CONCAVE {
                    return e;
                }
                e = next[e];
            }
            e
        });
        if sign[ear] != CONVEX {
            concave -= 1;
        }
        let (p, q) = (prev[ear], next[ear]);
        // pf_ear_tip_cut
        out.push([p, ear, q]);
        next[p] = q;
        prev[q] = p;
        alive[ear] = false;
        if head == ear {
            head = q;
        }
        count -= 1;
        // 切った耳の両隣の向きが変わったかもしれない
        for v in [p, q] {
            if sign[v] != CONVEX {
                sign[v] = sign_of(&prev, &next, v);
                if sign[v] == CONVEX {
                    concave -= 1;
                }
            }
        }
        // USE_CLIP_EVEN + USE_CLIP_SWEEP
        ear_init = if reverse { prev[p] } else { next[q] };
        if sign[ear_init] != CONVEX {
            ear_init = if reverse { prev[ear_init] } else { next[ear_init] };
            reverse = !reverse;
        }
    }
    if count == 3 {
        let a = head;
        let b = next[a];
        out.push([a, b, next[b]]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(pts: &[V3], t: &[[usize; 3]]) -> f32 {
        t.iter()
            .map(|t| {
                let c = cross3(
                    [pts[t[1]][0] - pts[t[0]][0], pts[t[1]][1] - pts[t[0]][1], pts[t[1]][2] - pts[t[0]][2]],
                    [pts[t[2]][0] - pts[t[0]][0], pts[t[2]][1] - pts[t[0]][1], pts[t[2]][2] - pts[t[0]][2]],
                );
                assert!(c[2] > 0.0, "三角形が裏返っています {t:?}");
                0.5 * c[2]
            })
            .sum()
    }

    #[test]
    fn l_shape() {
        let pts = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 2.0, 0.0], [0.0, 2.0, 0.0]];
        let mut t = Vec::new();
        tessellate(&pts, &mut t);
        assert_eq!(t.len(), 4);
        assert!((area(&pts, &t) - 3.0).abs() < 1e-5);
    }

    #[test]
    fn concave_quad() {
        // 凹の頂点が 2: 0-2 の対角線は内側なのでそのまま（面積 0.25）
        let pts = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.25, 0.25, 0.0], [0.0, 1.0, 0.0]];
        let mut t = Vec::new();
        tessellate(&pts, &mut t);
        assert_eq!(t, vec![[0, 1, 2], [0, 2, 3]]);
        assert!((area(&pts, &t) - 0.25).abs() < 1e-6);
        // 凹の頂点が 3: 0-2 の対角線が外に出るので 1-3 で分ける
        let pts = [[0.0, 1.0, 0.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.25, 0.25, 0.0]];
        let mut t = Vec::new();
        tessellate(&pts, &mut t);
        assert_eq!(t, vec![[0, 1, 3], [1, 2, 3]]);
        assert!((area(&pts, &t) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn convex_circle_not_fan() {
        // 凸な 8 角形: 扇形でなく、偶数番目から切る（Blender の USE_CLIP_EVEN）
        let pts: Vec<V3> = (0..8)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                [a.cos(), a.sin(), 0.0]
            })
            .collect();
        let mut t = Vec::new();
        tessellate(&pts, &mut t);
        assert_eq!(t.len(), 6);
        let expect = 8.0 * 0.5 * (std::f32::consts::TAU / 8.0).sin();
        assert!((area(&pts, &t) - expect).abs() < 1e-5);
        // 同じ頂点に集まらない（扇形なら 1 つの頂点が 6 つの三角形に入る）
        let max_use = (0..8).map(|v| t.iter().filter(|t| t.contains(&v)).count()).max().unwrap();
        assert!(max_use < 6, "{t:?}");
    }

    #[test]
    fn star() {
        let pts: Vec<V3> = (0..10)
            .map(|i| {
                let a = i as f32 * std::f32::consts::PI / 5.0;
                let r = if i % 2 == 0 { 1.0 } else { 0.4 };
                [r * a.cos(), r * a.sin(), 0.0]
            })
            .collect();
        let mut t = Vec::new();
        tessellate(&pts, &mut t);
        assert_eq!(t.len(), 8);
        let expect = 10.0 * 0.5 * 0.4 * (std::f32::consts::PI / 5.0).sin();
        assert!((area(&pts, &t) - expect).abs() < 1e-4);
    }
}
