//! 形を動かす変位（段階 25。Cycles の Displacement Only / Displacement and Bump）の CPU の側。
//!
//! Cycles（scene/mesh_displace.cpp）と同じく、変位のマテリアルの三角形が使う頂点ごとに、その頂点を最初に使う
//! 三角形の角でマテリアル出力の Displacement を 1 回だけ評価し（GPU の `displace` カーネル）、頂点を動かして
//! 法線を作り直す。同じ頂点のコーナーは同じだけ動くので、UV の継ぎ目やシャープな辺でも面は割れない。
//!
//! - 評価に使う法線は Cycles の triangle_smooth_normal と同じく、角の法線を持つメッシュ（シャープな辺・スムーズと
//!   フラットの混ざり・カスタム法線）では角の法線（フラットな面は面法線）、持たないメッシュでは頂点の法線
//!   （フラットな面でも）。
//! - 法線の作り直し（Displacement Only の三角形だけ。Displacement and Bump は動かす前の法線のまま、バンプで
//!   傾ける）: 頂点の法線だけのメッシュ（すべてスムーズで、頂点ごとに角の法線が同じ）では、動かした後の面法線の
//!   和を正規化したもの（Cycles の add_vertex_normals: 面積によらない単位面法線の和）。角の法線を持つメッシュ
//!   （シャープな辺・フラットな面・カスタム法線）では、角の法線に頂点の法線の変化を足す（apply_corner_normal_delta）。
//!   フラットな面は動かした後の三角形の幾何法線。
//!
//! Cycles の部分: Copyright Blender Foundation, SPDX-License-Identifier: Apache-2.0

use crate::math::*;
use crate::scene::Geometry;
use std::collections::HashMap;

/// 三角形の変位: どのプログラムで評価するか
#[derive(Clone, Copy)]
pub struct TriDisp {
    /// 変位のプログラムの番号（GPU の表の番号）
    pub prog: u32,
    /// Displacement and Bump（法線は作り直さない）
    pub both: bool,
    /// 評価に使うオブジェクト（GObject の番号）
    pub obj: u32,
}

/// 評価する点の並びと、頂点の対応
pub struct Plan {
    /// 評価する点ごとに（三角形, 角, プログラム, オブジェクト）
    pub items: Vec<[u32; 4]>,
    /// 評価する点ごとの法線（形状の座標）
    pub nrm: Vec<[f32; 4]>,
    /// 評価する点ごとの頂点の番号
    item_vert: Vec<u32>,
    /// コーナーごとの頂点の番号（0..nv）
    corner_vert: Vec<u32>,
    nv: usize,
    /// 三角形ごとの変位（None = 動かさない）
    tri: Vec<Option<TriDisp>>,
}

/// コーナーごとの頂点の番号を 0 から詰めて付ける。geo.verts があればそれを、無いコーナーは位置が同じものを
/// 同じ頂点とみなす
pub(crate) fn vertex_ids(geo: &Geometry) -> (Vec<u32>, usize) {
    let nc = geo.positions.len();
    let has = geo.verts.len() == nc;
    // ふつうはすべてのコーナーに番号がある: 表で詰める
    if has && geo.verts.iter().all(|&v| v < geo.nverts.max(1)) {
        let mut map = vec![u32::MAX; geo.nverts as usize];
        let mut n = 0u32;
        let out = geo
            .verts
            .iter()
            .map(|&v| {
                let m = &mut map[v as usize];
                if *m == u32::MAX {
                    *m = n;
                    n += 1;
                }
                *m
            })
            .collect();
        return (out, n as usize);
    }
    let mut dense: HashMap<u64, u32> = HashMap::new();
    let mut out = Vec::with_capacity(nc);
    for c in 0..nc {
        let key = if has && geo.verts[c] != u32::MAX {
            geo.verts[c] as u64
        } else {
            let p = geo.positions[c].map(f32::to_bits);
            // 位置で見分ける頂点は番号と重ならないよう上位ビットを立てる
            (1u64 << 63) ^ ((p[0] as u64) << 32 | p[1] as u64).rotate_left(17) ^ (p[2] as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        };
        let n = dense.len() as u32;
        out.push(*dense.entry(key).or_insert(n));
    }
    let nv = dense.len();
    (out, nv)
}

/// 適応的な細分化のメッシュのコーナーなら、細分化で求めた頂点の法線
fn subd_normal(geo: &Geometry, c: usize) -> Option<V3> {
    geo.disp_normals.get(c).copied().filter(|n| !n[0].is_nan())
}

/// 三角形の単位面法線（つぶれた三角形は 0）
fn face_normal(p: [V3; 3]) -> V3 {
    let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
    let l = length(n);
    if l > 0.0 { mul(n, 1.0 / l) } else { [0.0; 3] }
}

/// 頂点の角度で重み付けした面法線の和（Blender の頂点の法線）
fn angle_weighted_normals(geo: &Geometry, cv: &[u32], nv: usize) -> Vec<V3> {
    let mut acc = vec![[0.0f32; 3]; nv];
    for t in 0..geo.tri_count() {
        let p = [geo.positions[3 * t], geo.positions[3 * t + 1], geo.positions[3 * t + 2]];
        let n = face_normal(p);
        for k in 0..3 {
            let e1 = normalize(sub(p[(k + 1) % 3], p[k]));
            let e2 = normalize(sub(p[(k + 2) % 3], p[k]));
            let ang = dot(e1, e2).clamp(-1.0, 1.0).acos();
            if ang.is_finite() {
                let v = cv[3 * t + k] as usize;
                acc[v] = add(acc[v], mul(n, ang));
            }
        }
    }
    acc
}

/// 三角形ごとに、そのメッシュ（同じオブジェクトの続いた範囲）が角の法線を持つか（Blender の normals_domain が
/// Corner: スムーズとフラットの面が混ざる、またはスムーズな面だけで頂点ごとに角の法線が違う）
fn corner_domain(geo: &Geometry, cv: &[u32], nv: usize) -> Vec<bool> {
    let ntri = geo.tri_count();
    let flat = |t: usize| geo.flat.get(t).copied().unwrap_or(false);
    let mut first: Vec<Option<V3>> = vec![None; nv];
    let mut split = vec![false; nv];
    for (&v, nc) in cv.iter().zip(&geo.normals).take(3 * ntri) {
        let v = v as usize;
        match first[v] {
            None => first[v] = Some(*nc),
            Some(n) => split[v] |= (0..3).any(|i| (n[i] - nc[i]).abs() > 1e-5),
        }
    }
    let obj_of = |t: usize| geo.tri_object.get(t).copied().unwrap_or(0);
    let mut out = vec![false; ntri];
    let mut t = 0;
    while t < ntri {
        let o = obj_of(t);
        let mut e = t;
        while e < ntri && obj_of(e) == o {
            e += 1;
        }
        let nflat = (t..e).filter(|&k| flat(k)).count();
        let corner = if nflat == 0 { (3 * t..3 * e).any(|c| split[cv[c] as usize]) } else { nflat < e - t };
        out[t..e].fill(corner);
        t = e;
    }
    out
}

/// 評価する点を決める。tri_disp は三角形ごとの変位（None = 変位のマテリアルでない）。動かす三角形が無ければ None
pub fn plan(geo: &Geometry, tri_disp: impl Fn(usize) -> Option<TriDisp>) -> Option<Plan> {
    let ntri = geo.tri_count();
    let tri: Vec<Option<TriDisp>> = (0..ntri).map(&tri_disp).collect();
    if tri.iter().all(Option::is_none) {
        return None;
    }
    let (corner_vert, nv) = vertex_ids(geo);
    let flat = |t: usize| geo.flat.get(t).copied().unwrap_or(false);
    // 評価に使う法線（Cycles の triangle_smooth_normal）: 角の法線を持つメッシュでは角の法線（フラットな面は面法線）、
    // 持たないメッシュでは頂点の法線（フラットな面でも）
    let corner = corner_domain(geo, &corner_vert, nv);
    let any_flat = (0..ntri).any(|t| tri[t].is_some() && flat(t) && !corner[t]);
    let vn = if any_flat { angle_weighted_normals(geo, &corner_vert, nv) } else { Vec::new() };
    let mut done = vec![false; nv];
    let mut items = Vec::new();
    let mut nrm = Vec::new();
    let mut item_vert = Vec::new();
    for (t, d) in tri.iter().enumerate() {
        let Some(d) = d else { continue };
        for k in 0..3 {
            let c = 3 * t + k;
            let v = corner_vert[c] as usize;
            if done[v] {
                continue;
            }
            done[v] = true;
            let n = match subd_normal(geo, c) {
                Some(n) => n,
                None if flat(t) && !corner[t] => normalize(vn[v]),
                None => geo.normals[c],
            };
            items.push([t as u32, k as u32, d.prog, d.obj]);
            nrm.push([n[0], n[1], n[2], 0.0]);
            item_vert.push(v as u32);
        }
    }
    Some(Plan { items, nrm, item_vert, corner_vert, nv, tri })
}

/// 評価した変位（形状の座標、評価する点ごと）で頂点を動かし、法線とタンジェントを作り直した形状を返す。
/// has_uv は三角形ごとの UV マップの有無（タンジェント用）
pub fn apply(geo: &Geometry, plan: &Plan, offsets: &[V3], has_uv: impl Fn(usize) -> bool) -> Geometry {
    let ntri = geo.tri_count();
    let nc = 3 * ntri;
    let cv = &plan.corner_vert;
    let mut off = vec![None::<V3>; plan.nv];
    for (i, &v) in plan.item_vert.iter().enumerate() {
        off[v as usize] = Some(offsets[i]);
    }
    let mut out = Geometry {
        positions: geo.positions.clone(),
        normals: geo.normals.clone(),
        uvs: geo.uvs.clone(),
        tangents: geo.tangents.clone(),
        tri_material: geo.tri_material.clone(),
        tri_object: geo.tri_object.clone(),
        has_uv: geo.has_uv,
        attrs: geo.attrs.clone(),
        verts: geo.verts.clone(),
        nverts: geo.nverts,
        flat: geo.flat.clone(),
        disp_normals: geo.disp_normals.clone(),
        texspace: geo.texspace,
        deform: None,
    };
    for c in 0..nc {
        if let Some(d) = off[cv[c] as usize] {
            out.positions[c] = add(geo.positions[c], d);
        }
    }

    // --- 法線とタンジェント: 動かした三角形を含む、同じオブジェクトの続いた範囲（1 つのメッシュ）ごとに作り直す ---
    let obj_of = |t: usize| geo.tri_object.get(t).copied().unwrap_or(0);
    let mut local = vec![u32::MAX; plan.nv];
    let mut t = 0;
    while t < ntri {
        let o = obj_of(t);
        let mut e = t;
        let mut moved = false;
        while e < ntri && obj_of(e) == o {
            moved |= plan.tri[e].is_some();
            e += 1;
        }
        if moved {
            renormal(geo, &mut out, plan, t, e, &mut local);
            let (a, b) = (3 * t, 3 * e);
            let uvs = if has_uv(t) { Some(&out.uvs[a..b]) } else { None };
            let tg = crate::mikktspace::tangents(&out.positions[a..b], &out.normals[a..b], uvs);
            out.tangents[a..b].copy_from_slice(&tg);
        }
        t = e;
    }
    out
}

/// 1 つのメッシュ（三角形 t0..t1）の法線を作り直す。local は頂点の番号 → このメッシュの中の番号（使い終わったら戻す）
fn renormal(geo: &Geometry, out: &mut Geometry, plan: &Plan, t0: usize, t1: usize, local: &mut [u32]) {
    let cv = &plan.corner_vert;
    let (c0, c1) = (3 * t0, 3 * t1);
    let mut nl = 0usize;
    for &v in &cv[c0..c1] {
        let v = v as usize;
        if local[v] == u32::MAX {
            local[v] = nl as u32;
            nl += 1;
        }
    }
    let lv = |c: usize| local[cv[c] as usize] as usize;
    let flat = |t: usize| geo.flat.get(t).copied().unwrap_or(false);
    let is_true = |t: usize| plan.tri[t].is_some_and(|d| !d.both);
    let tri_pts = |pos: &[V3], t: usize| [pos[3 * t], pos[3 * t + 1], pos[3 * t + 2]];
    if (t0..t1).any(is_true) {
        // 頂点の法線だけのメッシュか（すべてスムーズで、頂点ごとに角の法線が同じ。適応的な細分化のメッシュも）
        let subd = subd_normal(geo, c0).is_some();
        let mut point_domain = subd || (t0..t1).all(|t| !flat(t));
        if point_domain && !subd {
            let mut first: Vec<Option<V3>> = vec![None; nl];
            for c in c0..c1 {
                let v = lv(c);
                match first[v] {
                    None => first[v] = Some(geo.normals[c]),
                    Some(n) if (0..3).any(|i| (n[i] - geo.normals[c][i]).abs() > 1e-5) => {
                        point_domain = false;
                        break;
                    }
                    Some(_) => {}
                }
            }
        }
        if point_domain {
            // 動かした三角形の単位面法線の和（Cycles は変位の三角形だけで頂点の法線を作り直す）
            let mut acc = vec![[0.0f32; 3]; nl];
            let mut touched = vec![false; nl];
            for t in (t0..t1).filter(|&t| is_true(t)) {
                let n = face_normal(tri_pts(&out.positions, t));
                for k in 0..3 {
                    let v = lv(3 * t + k);
                    acc[v] = add(acc[v], n);
                    touched[v] = true;
                }
            }
            for c in c0..c1 {
                let v = lv(c);
                if touched[v] && length(acc[v]) > 0.0 {
                    out.normals[c] = normalize(acc[v]);
                }
            }
            // 適応的な細分化のフラットな面は、動かした後の幾何法線
            for t in (t0..t1).filter(|&t| flat(t)) {
                let n = face_normal(tri_pts(&out.positions, t));
                if length(n) > 0.0 {
                    for k in 0..3 {
                        out.normals[3 * t + k] = n;
                    }
                }
            }
        } else {
            // 角の法線 + （動かした後の頂点の法線 − 動かす前の頂点の法線）。フラットな面は幾何法線
            let mut pre = vec![[0.0f32; 3]; nl];
            let mut post = vec![[0.0f32; 3]; nl];
            for t in t0..t1 {
                let a = face_normal(tri_pts(&geo.positions, t));
                let b = face_normal(tri_pts(&out.positions, t));
                for k in 0..3 {
                    let v = lv(3 * t + k);
                    pre[v] = add(pre[v], a);
                    post[v] = add(post[v], b);
                }
            }
            let unit = |n: V3| if length(n) > 0.0 { normalize(n) } else { n };
            for t in t0..t1 {
                if flat(t) {
                    let n = face_normal(tri_pts(&out.positions, t));
                    if length(n) > 0.0 {
                        for k in 0..3 {
                            out.normals[3 * t + k] = n;
                        }
                    }
                    continue;
                }
                for k in 0..3 {
                    let c = 3 * t + k;
                    let v = lv(c);
                    let n = add(geo.normals[c], sub(unit(post[v]), unit(pre[v])));
                    if length(n) > 0.0 {
                        out.normals[c] = normalize(n);
                    }
                }
            }
        }
    } else {
        // Displacement and Bump だけ: 法線は動かす前のまま（バンプで傾ける）。フラットな面は動かした後の幾何法線
        for t in (t0..t1).filter(|&t| flat(t)) {
            let n = face_normal(tri_pts(&out.positions, t));
            if length(n) > 0.0 {
                for k in 0..3 {
                    out.normals[3 * t + k] = n;
                }
            }
        }
    }
    for c in c0..c1 {
        local[cv[c] as usize] = u32::MAX;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 四角形 1 枚（三角形 2 つ、頂点 4 つ）。z = 0 の平面、法線は +z
    fn quad(with_verts: bool) -> Geometry {
        let p = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
        let tris = [[0usize, 1, 2], [0, 2, 3]];
        let mut g = Geometry::default();
        for t in tris {
            for v in t {
                g.positions.push(p[v]);
                g.normals.push([0.0, 0.0, 1.0]);
                g.uvs.push([p[v][0], p[v][1]]);
                g.tangents.push([1.0, 0.0, 0.0, 1.0]);
                if with_verts {
                    g.verts.push(v as u32);
                }
            }
            g.tri_material.push(0);
        }
        g.nverts = if with_verts { 4 } else { 0 };
        g
    }

    #[test]
    fn shared_vertices_move_together() {
        for with_verts in [true, false] {
            let g = quad(with_verts);
            let p = plan(&g, |_| Some(TriDisp { prog: 0, both: false, obj: 0 })).unwrap();
            // 頂点ごとに 1 回だけ評価する（コーナーは 6 つ、頂点は 4 つ）
            assert_eq!(p.items.len(), 4);
            // 頂点 2 だけ持ち上げる
            let off: Vec<V3> = p
                .items
                .iter()
                .map(|it| if g.positions[(3 * it[0] + it[1]) as usize] == [1.0, 1.0, 0.0] { [0.0, 0.0, 0.5] } else { [0.0; 3] })
                .collect();
            let o = apply(&g, &p, &off, |_| true);
            for c in 0..6 {
                let lifted = g.positions[c] == [1.0, 1.0, 0.0];
                assert_eq!(o.positions[c][2], if lifted { 0.5 } else { 0.0 });
            }
            // 頂点の法線だけのメッシュ: 動かした後の単位面法線の和。頂点 0 と 2 は 2 つの面の平均で、同じ頂点のコーナーは同じ法線
            let n1 = normalize(cross(sub([1.0, 0.0, 0.0], [0.0; 3]), sub([1.0, 1.0, 0.5], [0.0; 3])));
            let n2 = normalize(cross(sub([1.0, 1.0, 0.5], [0.0; 3]), sub([0.0, 1.0, 0.0], [0.0; 3])));
            let both = normalize(add(n1, n2));
            for (c, &e) in [both, n1, both, both, both, n2].iter().enumerate() {
                for k in 0..3 {
                    assert!((o.normals[c][k] - e[k]).abs() < 1e-6, "コーナー {c}: {:?} と {:?}", o.normals[c], e);
                }
            }
        }
    }

    #[test]
    fn untouched_triangles_and_both() {
        let g = quad(true);
        // 三角形 0 だけ変位、三角形 1 は動かさない: 頂点 3 は評価しない
        let p = plan(&g, |t| (t == 0).then_some(TriDisp { prog: 0, both: false, obj: 0 })).unwrap();
        assert_eq!(p.items.len(), 3);
        // Displacement and Bump は法線を作り直さない（スムーズな面）
        let p = plan(&g, |_| Some(TriDisp { prog: 0, both: true, obj: 0 })).unwrap();
        let off = vec![[0.0, 0.0, 0.25]; p.items.len()];
        let o = apply(&g, &p, &off, |_| true);
        assert!(o.positions.iter().all(|q| q[2] == 0.25));
        assert!(o.normals.iter().all(|n| *n == [0.0, 0.0, 1.0]));
        // 変位のマテリアルが無ければ何もしない
        assert!(plan(&g, |_| None).is_none());
    }
}
