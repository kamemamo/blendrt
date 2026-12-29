//! モディファイア（CLI 用）。Blender の modifiers/intern/MOD_*.cc と blenkernel/intern/mesh_mirror.cc の、
//! 描画結果に効く部分の移植:
//!   Copyright Blender Foundation / Blender Authors
//!   SPDX-License-Identifier: GPL-2.0-or-later
//!
//! アドオンでは Blender が評価した後の形状を受け取るので、ここは通らない。

use super::mesh::{ekey, PolyMesh};
use super::*;

const MOD_SUBSURF: i32 = 1;
const MOD_MIRROR: i32 = 5;
const MOD_BOOLEAN: i32 = 11;
const MOD_ARRAY: i32 = 12;
const MOD_EDGESPLIT: i32 = 13;
const MOD_SOLIDIFY: i32 = 33;
const MOD_TRIANGULATE: i32 = 44;
const MOD_MESHCACHE: i32 = 46;
const MOD_WELD: i32 = 55;
const MOD_NODES: i32 = 57;
/// eModifierMode_Render
const MODE_RENDER: i32 = 1 << 1;

/// 描画で効くモディファイアがあるか（段階 59: 無ければ、同じメッシュのオブジェクトと形状を使い回せる）
pub fn has_render(ob: &View) -> bool {
    ob.listbase("modifiers").into_iter().any(|md| md.sub("modifier").unwrap_or(md).i32_or("mode", 0) & MODE_RENDER != 0)
}

/// オブジェクトのモディファイアを順にかける。読めないものは警告して飛ばす
pub fn apply<'a>(ld: &mut Loader<'a>, ob: &View<'a>, pm: &mut PolyMesh, wanted: &[String], depth: u32) {
    let name = ob.id_name();
    let mut skipped: Vec<String> = Vec::new();
    let mods = ob.listbase("modifiers");
    let nmods = mods.len();
    for (mi, md) in mods.into_iter().enumerate() {
        let hdr = md.sub("modifier").unwrap_or(md);
        let ty = hdr.i32_or("type", 0);
        let mode = hdr.i32_or("mode", 0);
        let mname = hdr.string("name").unwrap_or_default();
        if mode & MODE_RENDER == 0 {
            continue;
        }
        let ok = match ty {
            MOD_ARRAY => array(ld, ob, &md, pm, &name),
            MOD_MIRROR => mirror(ld, ob, &md, pm),
            MOD_EDGESPLIT => edge_split(&md, pm),
            MOD_WELD => weld(&md, pm),
            MOD_TRIANGULATE => true, // 描くときに三角形に分けるので、そのまま（分け方の違いだけ）
            MOD_MESHCACHE => mesh_cache(ld, &md, pm, &name),
            MOD_SOLIDIFY => solidify(ob, &md, pm),
            // 一番最後のモディファイアなら適応的な細分化にできる（Cycles の object_subdivision_modifier と同じ）
            MOD_SUBSURF => subdiv::apply(ld, &md, pm, &name, mi + 1 == nmods && depth == 0),
            MOD_BOOLEAN => boolean::apply(ld, ob, &md, pm, wanted, depth, &name),
            MOD_NODES => nodes_modifier(&md, pm),
            _ => false,
        };
        if !ok {
            skipped.push(mname);
        }
    }
    if !skipped.is_empty() {
        ld.warn(format!(
            "オブジェクト「{}」: モディファイア（{}）は CLI では適用されません。Blender で適用してから保存するか、アドオンを使ってください",
            name,
            skipped.join(", ")
        ));
    }
}

// ----------------------------------------------------------------------------
// 配列（MOD_array.cc）
// ----------------------------------------------------------------------------

const MOD_ARR_OFF_CONST: i32 = 1 << 0;
const MOD_ARR_OFF_RELATIVE: i32 = 1 << 1;
const MOD_ARR_OFF_OBJ: i32 = 1 << 2;
const MOD_ARR_MERGE: i32 = 1 << 0;
const MOD_ARR_MERGEFINAL: i32 = 1 << 1;

fn array<'a>(ld: &mut Loader<'a>, ob: &View<'a>, md: &View<'a>, pm: &mut PolyMesh, name: &str) -> bool {
    let fit_type = md.i32_or("fit_type", 0);
    let offset_type = md.i32_or("offset_type", MOD_ARR_OFF_RELATIVE);
    let flags = md.i32_or("flags", 0);
    let merge_dist = md.f32_or("merge_dist", 0.01);
    if md.ptr("start_cap") != 0 || md.ptr("end_cap") != 0 {
        ld.warn(format!("オブジェクト「{}」: 配列の始めと終わりのキャップは未対応です（キャップなしで描きます）", name));
    }
    if fit_type == 2 {
        return false; // カーブに合わせる
    }
    // 1 個ぶんのずらし（4×4）
    let mut offset = identity();
    if offset_type & MOD_ARR_OFF_CONST != 0 {
        let o = md.f32s::<3>("offset").unwrap_or([1.0, 0.0, 0.0]);
        for k in 0..3 {
            offset[3][k] += o[k];
        }
    }
    if offset_type & MOD_ARR_OFF_RELATIVE != 0 {
        if let Some((lo, hi)) = pm.bounds() {
            let s = md.f32s::<3>("scale").unwrap_or([1.0, 0.0, 0.0]);
            for k in 0..3 {
                offset[3][k] += s[k] * (hi[k] - lo[k]);
            }
        }
    }
    if offset_type & MOD_ARR_OFF_OBJ != 0 {
        if let Some(oo) = md.deref("offset_ob") {
            let obinv = invert_affine(&ld.world(ob));
            offset = mat_mul(&offset, &mat_mul(&obinv, &ld.world(&oo)));
        }
    }
    let tr = [offset[3][0], offset[3][1], offset[3][2]];
    let mut count = md.i32_or("count", 2);
    if fit_type == 1 {
        let dist = length(tr);
        count = if dist > 1e-6 { ((md.f32_or("length", 0.0) + 1e-6) / dist) as i32 + 1 } else { 1 };
    }
    let chunk_v = pm.nv();
    if chunk_v == 0 || (count as usize).saturating_mul(chunk_v) > 1 << 26 {
        count = 1;
    }
    let count = count.max(1) as usize;
    let chunk = pm.clone();
    let uv_off = md.f32s::<2>("uv_offset").unwrap_or([0.0; 2]);
    let mut cur = identity();
    for c in 1..count {
        cur = mat_mul(&cur, &offset);
        let mut copy = chunk.clone();
        copy.transform(&cur);
        if uv_off != [0.0, 0.0] {
            if let Some(uv) = copy.uv.as_mut() {
                for u in uv.iter_mut() {
                    u[0] += uv_off[0] * c as f32;
                    u[1] += uv_off[1] * c as f32;
                }
            }
        }
        pm.append(&copy);
    }
    if flags & MOD_ARR_MERGE != 0 && count > 1 {
        // 隣の複製どうしで近い頂点をまとめる（後の複製 → 前の複製）
        let mut map: Vec<i64> = vec![-1; pm.nv()];
        for c in 1..count {
            map_doubles(&pm.pos, &mut map, (c - 1) * chunk_v, c * chunk_v, chunk_v, merge_dist);
        }
        if flags & MOD_ARR_MERGEFINAL != 0 {
            map_doubles(&pm.pos, &mut map, (count - 1) * chunk_v, 0, chunk_v, merge_dist);
        }
        let map: Vec<u32> = map.iter().enumerate().map(|(i, &t)| if t < 0 { i as u32 } else { t as u32 }).collect();
        pm.merge_verts(&map);
    }
    true
}

/// source の頂点ごとに、target の中で dist 以内の一番近い頂点を map に入れる（dm_mvert_map_doubles）。
/// すでに別の頂点にまとめられた target は、その先も dist 以内のときだけたどる
fn map_doubles(pos: &[V3], map: &mut [i64], target: usize, source: usize, n: usize, dist: f32) {
    if dist <= 0.0 {
        return;
    }
    let cell = dist.max(1e-6);
    let key = |p: V3| ((p[0] / cell).floor() as i64, (p[1] / cell).floor() as i64, (p[2] / cell).floor() as i64);
    let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
    for i in target..target + n {
        grid.entry(key(pos[i])).or_default().push(i);
    }
    let d2 = dist * dist;
    for i in source..source + n {
        if map[i] != -1 {
            continue;
        }
        let k = key(pos[i]);
        let mut best = -1i64;
        let mut best_d = d2;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                        for &j in list {
                            let d = sub(pos[i], pos[j]);
                            let dd = dot(d, d);
                            if dd <= best_d {
                                best_d = dd;
                                best = j as i64;
                            }
                        }
                    }
                }
            }
        }
        // まとめた先がさらにまとめられていたら、その先も近いときだけたどる
        let mut guard = 0;
        while best != -1 && map[best as usize] != -1 && map[best as usize] != best && guard < 64 {
            let t = map[best as usize] as usize;
            let d = sub(pos[i], pos[t]);
            best = if dot(d, d) <= d2 { t as i64 } else { -1 };
            guard += 1;
        }
        map[i] = best;
    }
}

// ----------------------------------------------------------------------------
// ミラー（MOD_mirror.cc, mesh_mirror.cc）
// ----------------------------------------------------------------------------

const MOD_MIR_MIRROR_U: i32 = 1 << 1;
const MOD_MIR_MIRROR_V: i32 = 1 << 2;
const MOD_MIR_AXIS_X: i32 = 1 << 3;
const MOD_MIR_NO_MERGE: i32 = 1 << 7;
const MOD_MIR_BISECT_AXIS_X: i32 = 1 << 8;
const MOD_MIR_BISECT_FLIP_AXIS_X: i32 = 1 << 11;
const MOD_MIR_MIRROR_UDIM: i32 = 1 << 14;

fn mirror<'a>(ld: &mut Loader<'a>, ob: &View<'a>, md: &View<'a>, pm: &mut PolyMesh) -> bool {
    let flag = md.i32_or("flag", MOD_MIR_AXIS_X) & 0xffff;
    for axis in 0..3 {
        if flag & (MOD_MIR_AXIS_X << axis) != 0 {
            mirror_axis(ld, ob, md, pm, axis, flag);
        }
    }
    true
}

fn mirror_axis<'a>(ld: &mut Loader<'a>, ob: &View<'a>, md: &View<'a>, pm: &mut PolyMesh, axis: usize, flag: i32) {
    let mut mtx = identity();
    mtx[axis][axis] = -1.0;
    let do_bisect = flag & (MOD_MIR_BISECT_AXIS_X << axis) != 0;
    let bisect_flip = flag & (MOD_MIR_BISECT_FLIP_AXIS_X << axis) != 0;
    let (mut plane_co, mut plane_no) = ([0.0f32; 3], [0.0f32; 3]);
    if let Some(mo) = md.deref("mirror_ob") {
        // 自分の座標 → ミラー用オブジェクトの座標 → 反転 → 戻す
        let tmp = mat_mul(&invert_affine(&ld.world(&mo)), &ld.world(ob));
        let itmp = invert_affine(&tmp);
        mtx = mat_mul(&itmp, &mat_mul(&mtx, &tmp));
        if do_bisect {
            plane_co = [itmp[3][0], itmp[3][1], itmp[3][2]];
            plane_no = [itmp[axis][0], itmp[axis][1], itmp[axis][2]];
            // 自分の拡大縮小が軸ごとに違うときの補正（#87592）
            let obw = ld.world(ob);
            let mut s = [0.0f32; 3];
            for k in 0..3 {
                s[k] = obw[k][0] * obw[k][0] + obw[k][1] * obw[k][1] + obw[k][2] * obw[k][2];
            }
            let smax = s[0].max(s[1]).max(s[2]);
            if smax != 0.0 {
                for k in 0..3 {
                    plane_no[k] *= s[k] / smax;
                }
            }
        }
    } else if do_bisect {
        plane_co = [mtx[3][0], mtx[3][1], mtx[3][2]];
        plane_no = [-mtx[axis][0], -mtx[axis][1], -mtx[axis][2]];
    }
    if do_bisect {
        if !bisect_flip {
            plane_no = mul(plane_no, -1.0);
        }
        let eps = md.f32_or("bisect_threshold", 0.001);
        bisect(pm, plane_co, plane_no, eps);
    }

    let n = pm.nv();
    let nf = pm.nf();
    let mut copy = pm.clone();
    copy.transform(&mtx);
    copy.flip_faces(0..nf);
    // UV
    let uv_offset = md.f32s::<2>("uv_offset").unwrap_or([0.0; 2]);
    let uv_offset_copy = md.f32s::<2>("uv_offset_copy").unwrap_or([0.0; 2]);
    if flag & (MOD_MIR_MIRROR_U | MOD_MIR_MIRROR_V) != 0 || uv_offset_copy != [0.0, 0.0] {
        let udim = flag & MOD_MIR_MIRROR_UDIM != 0;
        if let Some(uv) = copy.uv.as_mut() {
            for u in uv.iter_mut() {
                for (k, bit) in [(0, MOD_MIR_MIRROR_U), (1, MOD_MIR_MIRROR_V)] {
                    if flag & bit != 0 {
                        let x = u[k];
                        u[k] = if udim { x.ceil() - x % 1.0 + uv_offset[k] } else { 1.0 - x + uv_offset[k] };
                    }
                }
                u[0] += uv_offset_copy[0];
                u[1] += uv_offset_copy[1];
            }
        }
    }
    // 元の頂点と、その鏡像が近ければまとめる（位置は中点）
    let mut map: Vec<u32> = (0..(2 * n) as u32).collect();
    let mut merged = false;
    if flag & MOD_MIR_NO_MERGE == 0 {
        let tol = md.f32_or("tolerance", 0.001);
        for i in 0..n {
            let d = sub(pm.pos[i], copy.pos[i]);
            if dot(d, d) < tol * tol {
                let mid = mul(add(pm.pos[i], copy.pos[i]), 0.5);
                pm.pos[i] = mid;
                copy.pos[i] = mid;
                map[n + i] = i as u32;
                merged = true;
            }
        }
    }
    pm.append(&copy);
    if merged {
        pm.merge_verts(&map);
    }
}

/// 平面で切り、法線の向いている側（eps より先）を捨てる（BM_mesh_bisect_plane + 頂点の削除）
pub fn bisect(pm: &mut PolyMesh, co: V3, no: V3, eps: f32) {
    let no = normalize(no);
    let mut side: Vec<f32> = pm.pos.iter().map(|&p| dot(no, sub(p, co))).collect();
    // 平面に近い頂点は平面に乗せる
    for (i, d) in side.iter_mut().enumerate() {
        if d.abs() <= eps {
            pm.pos[i] = sub(pm.pos[i], mul(no, *d));
            *d = 0.0;
        }
    }
    if side.iter().all(|&d| d <= 0.0) {
        return;
    }
    let mut out = PolyMesh { pos: pm.pos.clone(), ..Default::default() };
    out.face_off.push(0);
    out.uv = pm.uv.as_ref().map(|_| Vec::new());
    out.attrs = pm.attrs.iter().map(|a| super::mesh::PAttr { data: if a.domain == 0 { a.data.clone() } else { Vec::new() }, ..a.clone() }).collect();
    out.edge_crease = pm.edge_crease.clone();
    out.sharp_edge = pm.sharp_edge.clone();
    out.vert_crease = pm.vert_crease.clone();
    out.slots = pm.slots.clone();
    // 辺の上に作った頂点（辺 → 新しい頂点）
    let mut cut: HashMap<(u32, u32), u32> = HashMap::new();
    for f in 0..pm.nf() {
        let r = pm.face(f);
        if r.clone().all(|c| side[pm.corner_vert[c] as usize] <= 0.0) {
            copy_face(pm, &mut out, f, r.clone().map(|c| (c, c, 0.0)).collect());
            continue;
        }
        if r.clone().all(|c| side[pm.corner_vert[c] as usize] >= 0.0) {
            continue;
        }
        // Sutherland-Hodgman で負の側を残す。コーナーは（元のコーナー a, b, 割合 t）で表す
        let cs: Vec<usize> = r.collect();
        let k = cs.len();
        let mut poly: Vec<(usize, usize, f32)> = Vec::new();
        for i in 0..k {
            let (ca, cb) = (cs[i], cs[(i + 1) % k]);
            let (va, vb) = (pm.corner_vert[ca], pm.corner_vert[cb]);
            let (da, db) = (side[va as usize], side[vb as usize]);
            if da <= 0.0 {
                poly.push((ca, ca, 0.0));
            }
            if (da < 0.0 && db > 0.0) || (da > 0.0 && db < 0.0) {
                poly.push((ca, cb, da / (da - db)));
            }
        }
        if poly.len() >= 3 {
            // 辺の上の新しい頂点
            let mut verts = Vec::with_capacity(poly.len());
            for &(ca, cb, t) in &poly {
                if ca == cb {
                    verts.push(pm.corner_vert[ca]);
                    continue;
                }
                let (va, vb) = (pm.corner_vert[ca], pm.corner_vert[cb]);
                let key = ekey(va, vb);
                let v = *cut.entry(key).or_insert_with(|| {
                    // 割合は小さい番号の頂点から
                    let tt = if key.0 == va { t } else { 1.0 - t };
                    let (p0, p1) = (pm.pos[key.0 as usize], pm.pos[key.1 as usize]);
                    out.pos.push(add(p0, mul(sub(p1, p0), tt)));
                    for (a, src) in out.attrs.iter_mut().zip(pm.attrs.iter()) {
                        if a.domain == 0 {
                            a.data.push(lerp4(src.data[key.0 as usize], src.data[key.1 as usize], tt));
                        }
                    }
                    if !out.vert_crease.is_empty() {
                        out.vert_crease.push(0.0);
                    }
                    (out.pos.len() - 1) as u32
                });
                verts.push(v);
            }
            copy_face_with_verts(pm, &mut out, f, &poly, &verts);
        }
    }
    *pm = out;
    // 平面より先の頂点は使われなくなったので消す
    remove_unused_verts(pm);
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t]
}

/// pm の面 f を out に写す（コーナーは（元のコーナー a, b, 割合 t）の並び、頂点は元のまま）
fn copy_face(pm: &PolyMesh, out: &mut PolyMesh, f: usize, poly: Vec<(usize, usize, f32)>) {
    let verts: Vec<u32> = poly.iter().map(|&(a, _, _)| pm.corner_vert[a]).collect();
    copy_face_with_verts(pm, out, f, &poly, &verts);
}

fn copy_face_with_verts(pm: &PolyMesh, out: &mut PolyMesh, f: usize, poly: &[(usize, usize, f32)], verts: &[u32]) {
    out.corner_vert.extend_from_slice(verts);
    out.face_off.push(out.corner_vert.len() as u32);
    out.face_mat.push(pm.face_mat[f]);
    out.face_smooth.push(pm.face_smooth[f]);
    if let (Some(dst), Some(src)) = (out.uv.as_mut(), pm.uv.as_ref()) {
        for &(a, b, t) in poly {
            let (u0, u1) = (src[a], src[b]);
            dst.push([u0[0] + (u1[0] - u0[0]) * t, u0[1] + (u1[1] - u0[1]) * t]);
        }
    }
    for (a, src) in out.attrs.iter_mut().zip(pm.attrs.iter()) {
        match a.domain {
            2 => a.data.push(src.data[f]),
            3 => {
                for &(ca, cb, t) in poly {
                    a.data.push(lerp4(src.data[ca], src.data[cb], t));
                }
            }
            _ => {}
        }
    }
}

/// どの面にも使われていない頂点を消す
pub fn remove_unused_verts(pm: &mut PolyMesh) {
    let mut used = vec![false; pm.nv()];
    for &v in &pm.corner_vert {
        used[v as usize] = true;
    }
    if used.iter().all(|&u| u) {
        return;
    }
    let mut new_index = vec![u32::MAX; pm.nv()];
    let mut keep = Vec::new();
    for (i, &u) in used.iter().enumerate() {
        if u {
            new_index[i] = keep.len() as u32;
            keep.push(i);
        }
    }
    pm.pos = keep.iter().map(|&i| pm.pos[i]).collect();
    for v in pm.corner_vert.iter_mut() {
        *v = new_index[*v as usize];
    }
    for a in pm.attrs.iter_mut().filter(|a| a.domain == 0) {
        a.data = keep.iter().map(|&i| a.data[i]).collect();
    }
    if !pm.vert_crease.is_empty() {
        pm.vert_crease = keep.iter().map(|&i| pm.vert_crease[i]).collect();
    }
    let remap = |(a, b): (u32, u32)| {
        let (x, y) = (new_index[a as usize], new_index[b as usize]);
        if x == u32::MAX || y == u32::MAX { None } else { Some(ekey(x, y)) }
    };
    pm.edge_crease = pm.edge_crease.iter().filter_map(|(&k, &c)| remap(k).map(|k| (k, c))).collect();
    pm.sharp_edge = pm.sharp_edge.iter().filter_map(|&k| remap(k)).collect();
}

// ----------------------------------------------------------------------------
// 辺の分離・Smooth by Angle（法線の区切りになる辺を決める）
// ----------------------------------------------------------------------------

/// 辺 → 両側の面の法線の角度（ちょうど 2 面の辺だけ）
fn edge_angles(pm: &PolyMesh) -> HashMap<(u32, u32), f32> {
    let face_n: Vec<V3> = (0..pm.nf())
        .map(|f| {
            let r = pm.face(f);
            let (s, e) = (r.start, r.end);
            let mut n = [0.0f32; 3];
            for c in s..e {
                let a = pm.pos[pm.corner_vert[c] as usize];
                let b = pm.pos[pm.corner_vert[if c + 1 == e { s } else { c + 1 }] as usize];
                n[0] += (a[1] - b[1]) * (a[2] + b[2]);
                n[1] += (a[2] - b[2]) * (a[0] + b[0]);
                n[2] += (a[0] - b[0]) * (a[1] + b[1]);
            }
            normalize(n)
        })
        .collect();
    let mut faces: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for f in 0..pm.nf() {
        let r = pm.face(f);
        let (s, e) = (r.start, r.end);
        for c in s..e {
            let nx = if c + 1 == e { s } else { c + 1 };
            faces.entry(ekey(pm.corner_vert[c], pm.corner_vert[nx])).or_default().push(f);
        }
    }
    faces
        .into_iter()
        .map(|(k, fs)| {
            let a = if fs.len() == 2 { dot(face_n[fs[0]], face_n[fs[1]]).clamp(-1.0, 1.0).acos() } else { 0.0 };
            (k, a)
        })
        .collect()
}

const MOD_EDGESPLIT_FROMANGLE: i32 = 1 << 1;
const MOD_EDGESPLIT_FROMFLAG: i32 = 1 << 2;

fn edge_split(md: &View, pm: &mut PolyMesh) -> bool {
    let flags = md.i32_or("flags", MOD_EDGESPLIT_FROMANGLE | MOD_EDGESPLIT_FROMFLAG);
    let split = md.f32_or("split_angle", 30f32.to_radians());
    let mut sharp: HashSet<(u32, u32)> = if flags & MOD_EDGESPLIT_FROMFLAG != 0 { pm.sharp_edge.clone() } else { HashSet::new() };
    if flags & MOD_EDGESPLIT_FROMANGLE != 0 {
        for (k, a) in edge_angles(pm) {
            if a > split {
                sharp.insert(k);
            }
        }
    }
    // 辺で分けた面はそれぞれ別の頂点になる。描画では法線の区切りと同じなので、シャープ辺として扱う
    pm.sharp_edge = sharp;
    true
}

/// ジオメトリノードのモディファイア。Blender 同梱の「Smooth by Angle」だけ読む
fn nodes_modifier(md: &View, pm: &mut PolyMesh) -> bool {
    let Some(ng) = md.deref("node_group") else { return true };
    let gname = ng.id_name();
    if !(gname == "Smooth by Angle" || gname.starts_with("Smooth by Angle.")) {
        return false;
    }
    let mut angle = 30f32.to_radians();
    let mut ignore = false;
    if let Some(props) = md.sub("settings").and_then(|s| s.deref_as("properties", "IDProperty")) {
        for p in idprop_children(&props) {
            match p.string("name").as_deref() {
                Some("Input_1") => angle = idprop_number(&p).unwrap_or(angle as f64) as f32,
                Some("Socket_1") => ignore = idprop_number(&p).unwrap_or(0.0) != 0.0,
                _ => {}
            }
        }
    }
    // 辺: （シャープでない or 無視）なら、角度が小さく両側の面がスムーズなときだけスムーズ
    let mut face_of_edge: HashMap<(u32, u32), bool> = HashMap::new();
    for f in 0..pm.nf() {
        let r = pm.face(f);
        let (s, e) = (r.start, r.end);
        for c in s..e {
            let nx = if c + 1 == e { s } else { c + 1 };
            let k = ekey(pm.corner_vert[c], pm.corner_vert[nx]);
            let smooth = pm.face_smooth[f];
            face_of_edge.entry(k).and_modify(|x| *x &= smooth).or_insert(smooth);
        }
    }
    let angles = edge_angles(pm);
    let mut sharp = HashSet::new();
    for (k, a) in angles {
        let was_smooth = !pm.sharp_edge.contains(&k);
        if was_smooth || ignore {
            let faces_smooth = face_of_edge.get(&k).copied().unwrap_or(true);
            if !(a <= angle && (faces_smooth || ignore)) {
                sharp.insert(k);
            }
        } else {
            sharp.insert(k);
        }
    }
    pm.sharp_edge = sharp;
    pm.face_smooth.iter_mut().for_each(|s| *s = true);
    true
}

// ----------------------------------------------------------------------------
// Weld（すべての頂点を距離でまとめる）
// ----------------------------------------------------------------------------

fn weld(md: &View, pm: &mut PolyMesh) -> bool {
    if md.i32_or("mode", 0) != 0 {
        return false; // つながった頂点だけ（Connected）は未対応
    }
    let dist = md.f32_or("merge_dist", 0.001);
    let n = pm.nv();
    let cell = dist.max(1e-6);
    let key = |p: V3| ((p[0] / cell).floor() as i64, (p[1] / cell).floor() as i64, (p[2] / cell).floor() as i64);
    let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
    let mut map: Vec<u32> = (0..n as u32).collect();
    for i in 0..n {
        let k = key(pm.pos[i]);
        let mut found = None;
        'o: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                        for &j in list {
                            let d = sub(pm.pos[i], pm.pos[j]);
                            if dot(d, d) <= dist * dist {
                                found = Some(j);
                                break 'o;
                            }
                        }
                    }
                }
            }
        }
        match found {
            Some(j) => map[i] = j as u32,
            None => grid.entry(k).or_default().push(i),
        }
    }
    pm.merge_verts(&map);
    true
}

// ----------------------------------------------------------------------------
// Mesh Cache（MOD_meshcache.cc、PC2 と MDD）
// ----------------------------------------------------------------------------

fn mesh_cache<'a>(ld: &mut Loader<'a>, md: &View<'a>, pm: &mut PolyMesh, name: &str) -> bool {
    let kind = md.i32_or("type", 1); // 1 MDD, 2 PC2
    let time_mode = md.i32_or("time_mode", 0);
    let play_mode = md.i32_or("play_mode", 0);
    if md.i32_or("forward_axis", 1) != 1 || md.i32_or("up_axis", 2) != 2 {
        ld.warn(format!("オブジェクト「{}」: Mesh Cache の軸の変換は未対応です（そのままの軸で読みます）", name));
    }
    if md.i32_or("deform_mode", 0) != 0 {
        return false; // Integrate
    }
    let fps = ld.fps;
    let time = if play_mode == 0 {
        let t = if time_mode == 0 { ld.frame } else { ld.frame / fps };
        md.f32_or("frame_scale", 1.0) * t - md.f32_or("frame_start", 0.0)
    } else {
        match time_mode {
            0 => md.f32_or("eval_frame", 0.0),
            1 => md.f32_or("eval_time", 0.0),
            _ => md.f32_or("eval_factor", 0.0),
        }
    };
    let file = md.string("filepath").unwrap_or_default();
    let path = ld.f.resolve_path(&file);
    let Ok(bytes) = ld.f.read_file(&file) else {
        ld.warn(format!("オブジェクト「{}」: Mesh Cache のファイル {} を読めません", name, path.display()));
        return true; // Blender も読めなければ形を変えない
    };
    let nv = pm.nv();
    let interp = md.i32_or("interp", 1); // 0 なし, 1 線形
    let le_f32 = |b: &[u8], o: usize| f32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    let be_f32 = |b: &[u8], o: usize| f32::from_be_bytes(b[o..o + 4].try_into().unwrap());
    let (frame_tot, frame, data_off, be) = if kind == 2 {
        // PC2: 'POINTCACHE2\0', version, verts, start, sampling, frames
        if bytes.len() < 32 || &bytes[0..11] != b"POINTCACHE2" {
            return true;
        }
        let verts = i32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
        let start = le_f32(&bytes, 20);
        let sampling = le_f32(&bytes, 24);
        let ft = i32::from_le_bytes(bytes[28..32].try_into().unwrap()).max(0) as usize;
        if verts != nv || ft == 0 {
            ld.warn(format!("オブジェクト「{}」: Mesh Cache の頂点の数が合いません", name));
            return true;
        }
        let frame = match time_mode {
            0 => time,
            1 => (((time / fps) - start) / sampling).clamp(0.0, (ft - 1) as f32),
            _ => time.clamp(0.0, 1.0) * ft as f32,
        };
        (ft, frame, 32usize, false)
    } else {
        // MDD（ビッグエンディアン）: frames, verts, 時刻 × frames, 座標
        if bytes.len() < 8 {
            return true;
        }
        let ft = i32::from_be_bytes(bytes[0..4].try_into().unwrap()).max(0) as usize;
        let verts = i32::from_be_bytes(bytes[4..8].try_into().unwrap()) as usize;
        if verts != nv || ft == 0 {
            ld.warn(format!("オブジェクト「{}」: Mesh Cache の頂点の数が合いません", name));
            return true;
        }
        let frame = match time_mode {
            0 => time,
            1 => {
                // 時刻の表から探す
                let mut prev = f32::MAX;
                let mut fr = (ft - 1) as f32;
                for i in 0..ft {
                    let t = be_f32(&bytes, 8 + i * 4);
                    if t >= time {
                        fr = if prev == f32::MAX { 0.0 } else { (i - 1) as f32 + (time - prev) / (t - prev).max(1e-9) };
                        break;
                    }
                    prev = t;
                }
                fr
            }
            _ => time.clamp(0.0, 1.0) * ft as f32,
        };
        (ft, frame, 8 + ft * 4, true)
    };
    // 2 つのフレームの番号と混ぜる割合（MOD_meshcache_calc_range）
    let (i0, i1, t) = if interp == 0 {
        let i = (frame.round() as i64).clamp(0, ft_i64(frame_tot) - 1) as usize;
        (i, i, 0.0)
    } else {
        let tf = frame.floor();
        let r = frame - tf;
        let a = tf as i64;
        let b = if r <= 1e-4 { a } else { a + 1 };
        if a >= ft_i64(frame_tot) || b >= ft_i64(frame_tot) {
            (frame_tot - 1, frame_tot - 1, 0.0)
        } else if a < 0 || b < 0 {
            (0, 0, 0.0)
        } else {
            (a as usize, b as usize, if a == b { 0.0 } else { r })
        }
    };
    let read = |fi: usize, v: usize, k: usize| -> f32 {
        let o = data_off + (fi * nv + v) * 12 + k * 4;
        if o + 4 > bytes.len() {
            return 0.0;
        }
        if be { be_f32(&bytes, o) } else { le_f32(&bytes, o) }
    };
    let flip = md.i32_or("flip_axis", 0);
    let factor = md.f32_or("factor", 1.0);
    for v in 0..nv {
        let mut p = [0.0f32; 3];
        for (k, pk) in p.iter_mut().enumerate() {
            let a = read(i0, v, k);
            let b = read(i1, v, k);
            *pk = a + (b - a) * t;
            if flip & (1 << k) != 0 {
                *pk = -*pk;
            }
        }
        pm.pos[v] = if factor >= 1.0 { p } else { add(pm.pos[v], mul(sub(p, pm.pos[v]), factor)) };
    }
    true
}

fn ft_i64(n: usize) -> i64 {
    n as i64
}

// ----------------------------------------------------------------------------
// Solidify（単純な押し出し。MOD_solidify_extrude.cc）
// ----------------------------------------------------------------------------

const MOD_SOLIDIFY_RIM: i32 = 1 << 0;
const MOD_SOLIDIFY_EVEN: i32 = 1 << 1;
const MOD_SOLIDIFY_NORMAL_CALC: i32 = 1 << 2;
const MOD_SOLIDIFY_FLIP: i32 = 1 << 5;
const MOD_SOLIDIFY_NOSHELL: i32 = 1 << 6;
const MOD_SOLIDIFY_OFFSET_ANGLE_CLAMP: i32 = 1 << 7;

/// 面の法線（Newell の方法、正規化）
fn face_normals(pm: &PolyMesh) -> Vec<V3> {
    (0..pm.nf())
        .map(|f| {
            let r = pm.face(f);
            let mut n = [0.0f32; 3];
            for c in r.clone() {
                let nx = if c + 1 == r.end { r.start } else { c + 1 };
                let (p, q) = (pm.pos[pm.corner_vert[c] as usize], pm.pos[pm.corner_vert[nx] as usize]);
                n[0] += (p[1] - q[1]) * (p[2] + q[2]);
                n[1] += (p[2] - q[2]) * (p[0] + q[0]);
                n[2] += (p[0] - q[0]) * (p[1] + q[1]);
            }
            let l = length(n);
            if l > 0.0 { mul(n, 1.0 / l) } else { [0.0, 0.0, 0.0] }
        })
        .collect()
}

/// 頂点の法線（面法線をコーナーの角度で重み付けした和。Blender の vert_normals_true）
fn vertex_normals(pm: &PolyMesh, fnor: &[V3]) -> Vec<V3> {
    let mut vn = vec![[0.0f32; 3]; pm.nv()];
    for f in 0..pm.nf() {
        let r = pm.face(f);
        for c in r.clone() {
            let pv = if c == r.start { r.end - 1 } else { c - 1 };
            let nx = if c + 1 == r.end { r.start } else { c + 1 };
            let v = pm.corner_vert[c] as usize;
            let d1 = normalize(sub(pm.pos[pm.corner_vert[pv] as usize], pm.pos[v]));
            let d2 = normalize(sub(pm.pos[pm.corner_vert[nx] as usize], pm.pos[v]));
            let ang = dot(d1, d2).clamp(-1.0, 1.0).acos();
            vn[v] = add(vn[v], mul(fnor[f], ang));
        }
    }
    for (v, n) in vn.iter_mut().enumerate() {
        let l = length(*n);
        *n = if l > 0.0 { mul(*n, 1.0 / l) } else { normalize(pm.pos[v]) };
    }
    vn
}

/// 2 つの単位ベクトルの角度（angle_normalized_v3v3）
fn angle_normalized(a: V3, b: V3) -> f32 {
    let d = dot(a, b);
    if d >= 0.0 {
        2.0 * (length(sub(b, a)) / 2.0).min(1.0).asin()
    } else {
        std::f32::consts::PI - 2.0 * (length(add(a, b)) / 2.0).min(1.0).asin()
    }
}

/// 軸のまわりの符号つきの角度（angle_signed_on_axis_v3v3_v3、0〜2π）
fn angle_signed_on_axis(v1: V3, v2: V3, axis: V3) -> f32 {
    let proj = |v: V3| sub(v, mul(axis, dot(v, axis)));
    let (p1, p2) = (proj(v1), proj(v2));
    let (l1, l2) = (length(p1), length(p2));
    let mut ang = if l1 > 0.0 && l2 > 0.0 { angle_normalized(mul(p1, 1.0 / l1), mul(p2, 1.0 / l2)) } else { 0.0 };
    if dot(cross(p2, p1), axis) < 0.0 {
        ang = 2.0 * std::f32::consts::PI - ang;
    }
    ang
}

fn solidify<'a>(ob: &View<'a>, md: &View<'a>, pm: &mut PolyMesh) -> bool {
    use std::f32::consts::PI;
    let flag = md.i32_or("flag", 0);
    // 非多様体モード、頂点グループ、殻なし（縁だけ）は未対応
    if md.i32_or("mode", 0) != 0
        || !md.string("defgrp_name").unwrap_or_default().is_empty()
        || flag & MOD_SOLIDIFY_NOSHELL != 0 && flag & MOD_SOLIDIFY_RIM != 0
    {
        return false;
    }
    let nv = pm.nv();
    let nf = pm.nf();
    if nf == 0 {
        return true;
    }
    let thickness = md.f32_or("offset", 0.01);
    let offset_fac = md.f32_or("offset_fac", -1.0);
    let ofs_orig = -(((-offset_fac + 1.0) * 0.5) * thickness);
    let ofs_new = thickness + ofs_orig;
    let do_flip = flag & MOD_SOLIDIFY_FLIP != 0;
    let offset_clamp = md.f32_or("offset_clamp", 0.0);
    let do_clamp = offset_clamp != 0.0;
    let do_angle_clamp = do_clamp && flag & MOD_SOLIDIFY_OFFSET_ANGLE_CLAMP != 0;
    let do_rim = flag & MOD_SOLIDIFY_RIM != 0;
    let totcol = ob.i32_or("totcol", 0);
    let mat_nr_max = if totcol > 1 { totcol as u32 - 1 } else { 0 };
    let (mat_ofs, mat_ofs_rim) = if mat_nr_max > 0 { (md.i32_or("mat_ofs", 0), md.i32_or("mat_ofs_rim", 0)) } else { (0, 0) };

    let fnor = face_normals(pm);
    let vnor_true = vertex_normals(pm, &fnor);
    // 辺 → （面, 辺の終わりのコーナー）。向きは辺の小さい頂点 → 大きい頂点なら 0
    let mut edge_order: Vec<(u32, u32)> = Vec::new();
    let mut edge_uses: HashMap<(u32, u32), Vec<(usize, usize, usize)>> = HashMap::new();
    for f in 0..nf {
        let r = pm.face(f);
        for c in r.clone() {
            let pc = if c == r.start { r.end - 1 } else { c - 1 };
            let (pv, cv) = (pm.corner_vert[pc], pm.corner_vert[c]);
            let k = ekey(pv, cv);
            let dir = if pv < cv { 0 } else { 1 };
            let e = edge_uses.entry(k).or_default();
            if e.is_empty() {
                edge_order.push(k);
            }
            e.push((f, c, dir));
        }
    }
    let edge_len_sq = |k: &(u32, u32)| {
        let d = sub(pm.pos[k.0 as usize], pm.pos[k.1 as usize]);
        dot(d, d)
    };

    // 頂点を押し出す向き（「高品質な法線」なら辺の法線の和。3 面以上の辺は使わない）
    let mut nonmanifold: HashSet<(u32, u32)> = HashSet::new();
    let vnor: Vec<V3> = if flag & MOD_SOLIDIFY_NORMAL_CALC != 0 {
        let mut acc = vec![[0.0f32; 3]; nv];
        for k in &edge_order {
            let uses = &edge_uses[k];
            let en = match uses.len() {
                1 => fnor[uses[0].0],
                2 => {
                    // mid_v3_v3v3_angle_weighted
                    let s = add(fnor[uses[0].0], fnor[uses[1].0]);
                    let l = length(s);
                    if l > 0.0 {
                        mul(s, (2.0 / PI) * 2.0 * (l / 2.0).clamp(-1.0, 1.0).acos() / l)
                    } else {
                        [0.0; 3]
                    }
                }
                _ => {
                    nonmanifold.insert(*k);
                    continue;
                }
            };
            acc[k.0 as usize] = add(acc[k.0 as usize], en);
            acc[k.1 as usize] = add(acc[k.1 as usize], en);
        }
        acc.iter().zip(&vnor_true).map(|(&a, &t)| if length(a) == 0.0 { t } else { normalize(a) }).collect()
    } else {
        vnor_true.clone()
    };

    // 隣り合う 2 面（向きが逆の 1 面ずつ）の角度（角度による制限用）
    let mut vert_angs = vec![0.5 * PI; nv];
    if do_angle_clamp {
        for k in &edge_order {
            let uses = &edge_uses[k];
            let p0: Vec<_> = uses.iter().filter(|u| u.2 == 0).collect();
            let p1: Vec<_> = uses.iter().filter(|u| u.2 == 1).collect();
            if p0.len() != 1 || p1.len() != 1 {
                continue;
            }
            let (n0, n1) = (fnor[p0[0].0], fnor[p1[0].0]);
            let angle = if flag & MOD_SOLIDIFY_EVEN != 0 {
                PI - angle_normalized(n0, n1)
            } else {
                let e = normalize(sub(pm.pos[k.0 as usize], pm.pos[k.1 as usize]));
                angle_signed_on_axis(n0, n1, e)
            };
            for v in [k.0, k.1] {
                vert_angs[v as usize] = vert_angs[v as usize].max(angle);
            }
        }
    }
    // 頂点につながる一番短い辺（の 2 乗）
    let mut vert_lens = vec![f32::MAX; nv];
    if do_clamp {
        for k in &edge_order {
            let l = edge_len_sq(k);
            vert_lens[k.0 as usize] = vert_lens[k.0 as usize].min(l);
            vert_lens[k.1 as usize] = vert_lens[k.1 as usize].min(l);
        }
    }

    // 元の頂点と、複製（殻）の頂点の押し出し量
    // INIT_VERT_ARRAY_OFFSETS: ((ofs_new >= ofs_orig) == do_flip) が偽なら元の頂点に ofs_new
    let new_on_orig = ((ofs_new >= ofs_orig) == do_flip) == false;
    let mut disp_orig = vec![0.0f32; nv];
    let mut disp_copy = vec![0.0f32; nv];
    if flag & MOD_SOLIDIFY_EVEN == 0 {
        let offset = thickness.abs() * offset_clamp;
        for i in 0..nv {
            for (base, is_new) in [(ofs_new, true), (ofs_orig, false)] {
                if base == 0.0 {
                    continue;
                }
                let mut o = base;
                if do_clamp && offset > f32::EPSILON {
                    if do_angle_clamp {
                        let a = if is_new { (2.0 * PI - vert_angs[i]) * 0.5 } else { vert_angs[i] * 0.5 };
                        let cos_ang = a.cos();
                        if cos_ang > 0.0 {
                            let max_off = vert_lens[i].sqrt() * 0.5 / cos_ang;
                            if max_off < offset * 0.5 {
                                o *= max_off / offset * 2.0;
                            }
                        }
                    } else if vert_lens[i] < offset * offset {
                        o *= vert_lens[i].sqrt() / offset;
                    }
                }
                if is_new == new_on_orig {
                    disp_orig[i] = o;
                } else {
                    disp_copy[i] = o;
                }
            }
        }
    } else {
        // 厚みを揃える: 面と頂点の法線の角度で伸ばし、コーナーの（外）角で平均する
        let check_nm = flag & MOD_SOLIDIFY_NORMAL_CALC != 0;
        let mut vert_angles = vec![0.0f32; nv];
        let mut vert_accum = vec![0.0f32; nv];
        for f in 0..nf {
            let r = pm.face(f);
            let n = r.len();
            let cv = |j: usize| pm.corner_vert[r.start + j] as usize;
            let mut nor_prev = normalize(sub(pm.pos[cv(n - 2)], pm.pos[cv(n - 1)]));
            let mut i_curr = n - 1;
            for i_next in 0..n {
                let nor_next = normalize(sub(pm.pos[cv(i_curr)], pm.pos[cv(i_next)]));
                let angle = angle_normalized(nor_prev, nor_next).max(f32::EPSILON);
                let v = cv(i_curr);
                vert_accum[v] += angle;
                let e_curr = ekey(cv(i_curr) as u32, cv(i_next) as u32);
                let e_prev = ekey(cv((i_curr + n - 1) % n) as u32, cv(i_curr) as u32);
                if !check_nm || (!nonmanifold.contains(&e_curr) && !nonmanifold.contains(&e_prev)) {
                    let c = dot(vnor[v], fnor[f]).abs();
                    vert_angles[v] += if c > 1e-8 { 1.0 / c } else { 1.0 } * angle;
                } else {
                    vert_angles[v] += angle;
                }
                nor_prev = nor_next;
                i_curr = i_next;
            }
        }
        if do_clamp {
            let clamp_fac = 1.0 + if do_angle_clamp { offset_fac.abs() } else { 0.0 };
            let offset = thickness.abs() * offset_clamp * clamp_fac;
            if offset > f32::EPSILON {
                for i in 0..nv {
                    if do_angle_clamp {
                        let cos_ang = (vert_angs[i] * 0.5).cos();
                        if cos_ang > 0.0 {
                            let max_off = vert_lens[i].sqrt() * 0.5 / cos_ang;
                            if max_off < offset * 0.5 {
                                vert_angles[i] *= max_off / offset * 2.0;
                            }
                        }
                    } else if vert_lens[i] < offset * offset {
                        vert_angles[i] *= vert_lens[i].sqrt() / offset;
                    }
                }
            }
        }
        for i in 0..nv {
            if vert_accum[i] == 0.0 {
                continue;
            }
            let r = vert_angles[i] / vert_accum[i];
            let (a, b) = (ofs_new * r, ofs_orig * r);
            if new_on_orig {
                disp_orig[i] = a;
                disp_copy[i] = b;
            } else {
                disp_orig[i] = b;
                disp_copy[i] = a;
            }
        }
    }

    // 殻: 面の向きを変えた複製（最初の頂点はそのまま）
    let mut shell = pm.clone();
    shell.flip_faces(0..nf);
    if mat_ofs != 0 {
        for m in shell.face_mat.iter_mut() {
            *m = (*m as i32 + mat_ofs).clamp(0, mat_nr_max as i32) as u32;
        }
    }
    for i in 0..nv {
        pm.pos[i] = add(pm.pos[i], mul(vnor[i], disp_orig[i]));
        shell.pos[i] = add(shell.pos[i], mul(vnor[i], disp_copy[i]));
    }
    pm.append(&shell);

    // 縁: 1 面だけの辺ごとに四角形（面の向きは元の面に合わせる）
    if do_rim {
        let crease_rim = md.f32_or("crease_rim", 0.0);
        let crease_outer = md.f32_or("crease_outer", 0.0);
        let crease_inner = md.f32_or("crease_inner", 0.0);
        let nvu = nv as u32;
        let mut rim_verts: HashSet<u32> = HashSet::new();
        for k in &edge_order {
            let uses = &edge_uses[k];
            if uses.len() != 1 {
                continue;
            }
            let (f, c, _) = uses[0];
            let r = pm.face(f);
            let pc = if c == r.start { r.end - 1 } else { c - 1 };
            let (pv, cv) = (pm.corner_vert[pc], pm.corner_vert[c]);
            let corners = [c, pc, pc, c];
            pm.corner_vert.extend_from_slice(&[cv, pv, pv + nvu, cv + nvu]);
            pm.face_off.push(pm.corner_vert.len() as u32);
            let m = pm.face_mat[f] as i32 + mat_ofs_rim;
            pm.face_mat.push(if mat_ofs_rim != 0 { m.clamp(0, mat_nr_max as i32) as u32 } else { pm.face_mat[f] });
            pm.face_smooth.push(pm.face_smooth[f]);
            if let Some(uv) = pm.uv.as_mut() {
                for &cc in &corners {
                    let u = uv[cc];
                    uv.push(u);
                }
            }
            for a in pm.attrs.iter_mut() {
                match a.domain {
                    2 => {
                        let d = a.data[f];
                        a.data.push(d);
                    }
                    3 => {
                        for &cc in &corners {
                            let d = a.data[cc];
                            a.data.push(d);
                        }
                    }
                    _ => {}
                }
            }
            if crease_outer != 0.0 {
                let e = pm.edge_crease.entry(*k).or_insert(0.0);
                *e = (*e + crease_outer).min(1.0);
            }
            if crease_inner != 0.0 {
                let e = pm.edge_crease.entry((k.0 + nvu, k.1 + nvu)).or_insert(0.0);
                *e = (*e + crease_inner).min(1.0);
            }
            rim_verts.insert(k.0);
            rim_verts.insert(k.1);
        }
        if crease_rim != 0.0 {
            for v in rim_verts {
                pm.edge_crease.insert((v, v + nvu), crease_rim);
            }
        }
    }
    true
}
