//! 凸でないオペランドのブーリアン（段階 27）。Blender の Exact ソルバーと同じ考え方で:
//! 1. 対象（A）とオペランド（B）の面を三角形に分け、A と B の三角形の組ごとに交わる線分を求める
//!    （同じ平面で重なる組は、相手の辺を自分の中で切り取った線分）
//! 2. 三角形ごとに、辺と線分で平面を区切り（線分どうしの交点も足す）、区切られた領域を取り出す
//! 3. 領域の中の点で、相手のメッシュの巻き数（+z の光線で数える）を求めて中か外かを決める。
//!    同じ平面で重なる領域は向きが同じか逆かで決める（凸の方法と同じ規則）
//! 4. 残す領域を元の面ごとにつなぎ直し（凸の方法と同じ）、Blender と同じく、元の頂点でなく
//!    一直線の上で 2 つの面にしか使われない頂点は消す
//!
//! 交点は、同じ場所（eps 以内）なら同じ頂点にする。B は閉じていること（辺ごとに両向きの数が同じ）。

use super::*;

/// 閉じたメッシュか（辺ごとに、両向きに使う面の数が同じで 1 以上）
pub(super) fn closed(b: &PolyMesh) -> bool {
    if b.nf() == 0 {
        return false;
    }
    let mut cnt: HashMap<(u32, u32), (u32, u32)> = HashMap::new();
    for f in 0..b.nf() {
        let r = b.face(f);
        for c in r.clone() {
            let n = if c + 1 == r.end { r.start } else { c + 1 };
            let (x, y) = (b.corner_vert[c], b.corner_vert[n]);
            if x == y {
                continue;
            }
            let e = cnt.entry(ekey(x, y)).or_insert((0, 0));
            if x < y {
                e.0 += 1;
            } else {
                e.1 += 1;
            }
        }
    }
    cnt.values().all(|&(p, q)| p == q && p > 0)
}

type D3 = [f64; 3];

fn d3(p: V3) -> D3 {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}
fn dsub(a: D3, b: D3) -> D3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn ddot(a: D3, b: D3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn dcross(a: D3, b: D3) -> D3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dnorm(a: D3) -> D3 {
    let l = ddot(a, a).sqrt();
    if l > 0.0 { [a[0] / l, a[1] / l, a[2] / l] } else { [0.0; 3] }
}
fn dlerp(a: D3, b: D3, t: f64) -> D3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// 三角形（元の面の番号、平面、2D の座標系）
struct Tri {
    v: [u32; 3],
    f: usize,
    from_a: bool,
    n: D3,
    d: f64,
    o: D3,
    u: D3,
    w: D3,
    lo: V3,
    hi: V3,
}

impl Tri {
    fn p2(&self, p: D3) -> [f64; 2] {
        let q = dsub(p, self.o);
        [ddot(q, self.u), ddot(q, self.w)]
    }
    fn p3(&self, q: [f64; 2]) -> D3 {
        [
            self.o[0] + self.u[0] * q[0] + self.w[0] * q[1],
            self.o[1] + self.u[1] * q[0] + self.w[1] * q[1],
            self.o[2] + self.u[2] * q[0] + self.w[2] * q[1],
        ]
    }
}

/// 同じ場所の頂点を同じ番号にする格子
struct Snap {
    cell: f64,
    eps: f64,
    grid: HashMap<(i64, i64, i64), Vec<u32>>,
}

impl Snap {
    fn key(&self, p: D3) -> (i64, i64, i64) {
        ((p[0] / self.cell).floor() as i64, (p[1] / self.cell).floor() as i64, (p[2] / self.cell).floor() as i64)
    }
    fn find(&self, w: &Work, p: D3) -> Option<u32> {
        let k = self.key(p);
        let mut best: Option<u32> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = self.grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                        for &j in list {
                            let q = dsub(d3(w.pos[j as usize]), p);
                            if ddot(q, q) <= self.eps * self.eps && best.is_none_or(|b| j < b) {
                                best = Some(j);
                            }
                        }
                    }
                }
            }
        }
        best
    }
    fn insert(&mut self, id: u32, p: D3) {
        let k = self.key(p);
        self.grid.entry(k).or_default().push(id);
    }
}

struct State<'m> {
    w: Work<'m>,
    snap: Snap,
    /// 辺 (lo, hi) と相手の三角形の平面の交点
    ep: HashMap<(u32, u32, u32), u32>,
}

impl State<'_> {
    fn pos(&self, v: u32) -> D3 {
        d3(self.w.pos[v as usize])
    }
    fn point(&mut self, p: D3, wts: &[(u32, f32)], on_edge: Option<(u32, u32)>) -> u32 {
        if let Some(id) = self.snap.find(&self.w, p) {
            return id;
        }
        let id = self.w.add_point([p[0] as f32, p[1] as f32, p[2] as f32], wts, on_edge);
        self.snap.insert(id, p);
        id
    }
    /// 三角形の辺 (a, b) が、符号つきの距離 da, db の平面（相手の三角形 other）と交わる点
    fn edge_point(&mut self, f: usize, a: u32, b: u32, da: f64, db: f64, other: u32) -> u32 {
        let (lo, hi, dlo, dhi) = if a < b { (a, b, da, db) } else { (b, a, db, da) };
        if let Some(&v) = self.ep.get(&(lo, hi, other)) {
            return v;
        }
        let t = (dlo / (dlo - dhi)).clamp(0.0, 1.0);
        let p = dlerp(self.pos(lo), self.pos(hi), t);
        let e = self.w.common_edge(f, lo, hi);
        let v = self.point(p, &[(lo, 1.0 - t as f32), (hi, t as f32)], e);
        self.ep.insert((lo, hi, other), v);
        v
    }
}

/// 線分の上の点（端を含まない）までの距離と位置
fn on_segment(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> Option<(f64, f64)> {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let l2 = ab[0] * ab[0] + ab[1] * ab[1];
    if l2 <= 0.0 {
        return None;
    }
    let t = ((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / l2;
    if t <= 0.0 || t >= 1.0 {
        return None;
    }
    let dx = p[0] - (a[0] + ab[0] * t);
    let dy = p[1] - (a[1] + ab[1] * t);
    Some(((dx * dx + dy * dy).sqrt(), t))
}

/// 区切られた領域（外周は反時計回り、穴は時計回り）と、中の点
struct Region {
    outer: Vec<u32>,
    holes: Vec<Vec<u32>>,
    inner: D3,
}

/// 三角形を、辺と線分で区切った領域に分ける
fn arrange(st: &mut State, t: &Tri, segs: &[(u32, u32)]) -> Vec<Region> {
    let eps = st.snap.eps;
    let mut p2: HashMap<u32, [f64; 2]> = HashMap::new();
    let mut proj = |st: &State, v: u32| *p2.entry(v).or_insert_with(|| t.p2(st.pos(v)));
    let mut edges: Vec<(u32, u32)> = vec![(t.v[0], t.v[1]), (t.v[1], t.v[2]), (t.v[2], t.v[0])];
    edges.extend(segs.iter().copied().filter(|&(a, b)| a != b));
    let corner2 = [t.p2(st.pos(t.v[0])), t.p2(st.pos(t.v[1])), t.p2(st.pos(t.v[2]))];
    let area_t = area2(&corner2);
    // 線分どうしの交点（辺を分ける点として使う）
    let mut extra: Vec<u32> = Vec::new();
    for _round in 0..8 {
        let mut nodes: Vec<u32> = edges.iter().flat_map(|&(a, b)| [a, b]).chain(extra.iter().copied()).collect();
        nodes.sort_unstable();
        nodes.dedup();
        let pts: Vec<[f64; 2]> = nodes.iter().map(|&v| proj(st, v)).collect();
        // 辺の途中にある点で辺を分ける
        let mut split: Vec<(u32, u32)> = Vec::with_capacity(edges.len());
        for &(a, b) in &edges {
            let (pa, pb) = (proj(st, a), proj(st, b));
            let mut mids: Vec<(f64, u32)> = nodes
                .iter()
                .zip(&pts)
                .filter(|&(&v, _)| v != a && v != b)
                .filter_map(|(&v, &p)| on_segment(pa, pb, p).filter(|&(d, _)| d <= eps).map(|(_, s)| (s, v)))
                .collect();
            mids.sort_by(|x, y| x.0.total_cmp(&y.0));
            let mut prev = a;
            for (_, v) in mids {
                split.push((prev, v));
                prev = v;
            }
            split.push((prev, b));
        }
        // 向きを無視して同じ辺は 1 本に
        let mut seen: HashSet<(u32, u32)> = HashSet::new();
        split.retain(|&(a, b)| a != b && seen.insert(ekey(a, b)));
        edges = split;
        // 線分どうしの交点
        let mut cuts: Vec<(usize, usize, D3, [f64; 2])> = Vec::new();
        let pe: Vec<([f64; 2], [f64; 2])> = edges.iter().map(|&(a, b)| (proj(st, a), proj(st, b))).collect();
        for i in 0..edges.len() {
            for j in i + 1..edges.len() {
                let (a, b) = edges[i];
                let (c, d) = edges[j];
                if a == c || a == d || b == c || b == d {
                    continue;
                }
                let ((pa, pb), (pc, pd)) = (pe[i], pe[j]);
                let lab = ((pb[0] - pa[0]).powi(2) + (pb[1] - pa[1]).powi(2)).sqrt();
                let lcd = ((pd[0] - pc[0]).powi(2) + (pd[1] - pc[1]).powi(2)).sqrt();
                if lab <= 0.0 || lcd <= 0.0 {
                    continue;
                }
                let (o1, o2) = (orient(pa, pb, pc) / lab, orient(pa, pb, pd) / lab);
                let (o3, o4) = (orient(pc, pd, pa) / lcd, orient(pc, pd, pb) / lcd);
                if o1.abs() <= eps || o2.abs() <= eps || o3.abs() <= eps || o4.abs() <= eps {
                    continue;
                }
                if (o1 > 0.0) == (o2 > 0.0) || (o3 > 0.0) == (o4 > 0.0) {
                    continue;
                }
                let s = o3 / (o3 - o4);
                let q = [pa[0] + (pb[0] - pa[0]) * s, pa[1] + (pb[1] - pa[1]) * s];
                let p = dlerp(st.pos(a), st.pos(b), s);
                cuts.push((i, j, p, q));
            }
        }
        if cuts.is_empty() {
            break;
        }
        for (_, _, p, q) in cuts {
            // 三角形の重心座標で点の属性を補間する
            let l0 = orient(q, corner2[1], corner2[2]) / (2.0 * area_t);
            let l1 = orient(corner2[0], q, corner2[2]) / (2.0 * area_t);
            let l2 = 1.0 - l0 - l1;
            let id = st.point(p, &[(t.v[0], l0 as f32), (t.v[1], l1 as f32), (t.v[2], l2 as f32)], None);
            extra.push(id);
        }
    }
    edges.retain(|&(a, b)| a != b);
    // 頂点のまわりの辺を角度の順に
    let mut adj: HashMap<u32, Vec<(f64, u32)>> = HashMap::new();
    for &(a, b) in &edges {
        let (pa, pb) = (proj(st, a), proj(st, b));
        adj.entry(a).or_default().push(((pb[1] - pa[1]).atan2(pb[0] - pa[0]), b));
        adj.entry(b).or_default().push(((pa[1] - pb[1]).atan2(pa[0] - pb[0]), a));
    }
    for l in adj.values_mut() {
        l.sort_by(|x, y| x.0.total_cmp(&y.0));
    }
    // 左に面を見ながら輪をたどる
    let mut used: HashSet<(u32, u32)> = HashSet::new();
    let mut cycles: Vec<(Vec<u32>, f64)> = Vec::new();
    let mut halfs: Vec<(u32, u32)> = edges.iter().flat_map(|&(a, b)| [(a, b), (b, a)]).collect();
    halfs.sort_unstable();
    for &(a0, b0) in &halfs {
        if used.contains(&(a0, b0)) {
            continue;
        }
        let mut cyc = Vec::new();
        let (mut a, mut b) = (a0, b0);
        let mut guard = 0;
        while used.insert((a, b)) && guard < 100_000 {
            guard += 1;
            cyc.push(a);
            let l = &adj[&b];
            let k = l.iter().position(|&(_, x)| x == a).unwrap();
            let c = l[(k + l.len() - 1) % l.len()].1;
            a = b;
            b = c;
        }
        let pts: Vec<[f64; 2]> = cyc.iter().map(|&v| proj(st, v)).collect();
        let ar = area2(&pts);
        cycles.push((cyc, ar));
    }
    // 一番大きく負の輪は三角形の外側。ほかの負の輪は穴
    let outer_k = (0..cycles.len()).min_by(|&i, &j| cycles[i].1.total_cmp(&cycles[j].1));
    let tiny = (eps * eps).max(area_t.abs() * 1e-12);
    let mut regions: Vec<(Vec<u32>, Vec<Vec<u32>>, f64)> = Vec::new();
    let mut holes: Vec<Vec<u32>> = Vec::new();
    for (k, (cyc, ar)) in cycles.into_iter().enumerate() {
        if Some(k) == outer_k {
            continue;
        }
        if ar > tiny {
            regions.push((cyc, Vec::new(), ar));
        } else if ar < -tiny {
            holes.push(cyc);
        }
    }
    for h in holes {
        let hs: HashSet<u32> = h.iter().copied().collect();
        let q = proj(st, h[0]);
        let mut best: Option<(f64, usize)> = None;
        for (k, (o, _, ar)) in regions.iter().enumerate() {
            if o.iter().any(|v| hs.contains(v)) {
                continue;
            }
            let op: Vec<[f64; 2]> = o.iter().map(|&v| proj(st, v)).collect();
            if point_in_poly(q, &op) && best.is_none_or(|(ba, _)| *ar < ba) {
                best = Some((*ar, k));
            }
        }
        if let Some((_, k)) = best {
            regions[k].1.push(h);
        }
    }
    // 領域の中の点: 三角形に分けて一番大きい三角形の重心
    regions
        .into_iter()
        .map(|(outer, holes, _)| {
            let mut pts: Vec<[f64; 2]> = Vec::new();
            let mut idx = |l: &[u32], pts: &mut Vec<[f64; 2]>| -> Vec<usize> {
                l.iter()
                    .map(|&v| {
                        pts.push(proj(st, v));
                        pts.len() - 1
                    })
                    .collect()
            };
            let oi = idx(&outer, &mut pts);
            let hi: Vec<Vec<usize>> = holes.iter().map(|h| idx(h, &mut pts)).collect();
            let mut tris = Vec::new();
            triangulate_with_holes(&pts, &oi, &hi, &mut tris);
            let best = tris.iter().max_by(|x, y| {
                let ax = orient(pts[x[0]], pts[x[1]], pts[x[2]]);
                let ay = orient(pts[y[0]], pts[y[1]], pts[y[2]]);
                ax.total_cmp(&ay)
            });
            let c2 = match best {
                Some(x) => [(pts[x[0]][0] + pts[x[1]][0] + pts[x[2]][0]) / 3.0, (pts[x[0]][1] + pts[x[1]][1] + pts[x[2]][1]) / 3.0],
                None => {
                    let k = oi.len() as f64;
                    [oi.iter().map(|&i| pts[i][0]).sum::<f64>() / k, oi.iter().map(|&i| pts[i][1]).sum::<f64>() / k]
                }
            };
            Region { outer, holes, inner: t.p3(c2) }
        })
        .collect()
}

/// 対象 a から、閉じたオペランド b（a のローカル座標）で差・和・積を取る
pub(super) fn boolean_general(a: &mut PolyMesh, b: &PolyMesh, op: i32) {
    if a.nf() == 0 {
        if op == OP_UNION {
            let slots = a.slots.take();
            *a = b.clone();
            a.slots = slots;
        }
        return;
    }
    let ba = bounds(a.pos.iter().copied());
    let bb = bounds(b.pos.iter().copied());
    let all = bounds([ba.0, ba.1, bb.0, bb.1].into_iter());
    let scale = length(sub(all.1, all.0)).max(1e-6);
    let eps = 1e-5 * scale;
    if !overlap(ba, bb, eps) {
        match op {
            OP_UNION => a.append(b),
            OP_INTERSECT => {
                *a = PolyMesh { slots: a.slots.take(), ..Default::default() };
                a.face_off.push(0);
            }
            _ => {}
        }
        return;
    }
    let nfa = a.nf();
    let mut c = a.clone();
    c.append(b);
    let c = c;
    let face_pts = |f: usize| -> Vec<V3> { c.face(f).map(|k| c.pos[c.corner_vert[k] as usize]).collect() };
    let face_n: Vec<V3> = (0..c.nf()).map(|f| newell(face_pts(f).into_iter())).collect();

    // 三角形
    let mut tris: Vec<Tri> = Vec::new();
    let mut face_tris: Vec<Vec<u32>> = vec![Vec::new(); c.nf()];
    let mut tmp = Vec::new();
    for f in 0..c.nf() {
        let r = c.face(f);
        let vs: Vec<u32> = r.clone().map(|k| c.corner_vert[k]).collect();
        let pts = face_pts(f);
        tmp.clear();
        triangulate(&pts, face_n[f], &mut tmp);
        for x in &tmp {
            let v = [vs[x[0]], vs[x[1]], vs[x[2]]];
            let (p0, p1, p2) = (d3(c.pos[v[0] as usize]), d3(c.pos[v[1] as usize]), d3(c.pos[v[2] as usize]));
            let nn = dcross(dsub(p1, p0), dsub(p2, p0));
            if ddot(nn, nn).sqrt() <= (eps as f64) * (eps as f64) {
                continue; // つぶれた三角形
            }
            let n = dnorm(nn);
            let ax = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            let u = dnorm(dcross(ax, n));
            let w = dcross(n, u);
            let (lo, hi) = bounds([c.pos[v[0] as usize], c.pos[v[1] as usize], c.pos[v[2] as usize]].into_iter());
            face_tris[f].push(tris.len() as u32);
            tris.push(Tri { v, f, from_a: f < nfa, n, d: ddot(n, p0), o: p0, u, w, lo, hi });
        }
    }

    // B の三角形の格子
    let b_ids: Vec<u32> = (0..tris.len() as u32).filter(|&i| !tris[i as usize].from_a).collect();
    let ncell = ((b_ids.len() as f64).cbrt().ceil() as usize).clamp(1, 64);
    let ext = sub(bb.1, bb.0);
    let csz = [ext[0].max(eps) / ncell as f32, ext[1].max(eps) / ncell as f32, ext[2].max(eps) / ncell as f32];
    let cell_of = |p: V3, k: usize| (((p[k] - bb.0[k]) / csz[k]).floor().max(0.0) as usize).min(ncell - 1);
    let mut grid: Vec<Vec<u32>> = vec![Vec::new(); ncell * ncell * ncell];
    for &i in &b_ids {
        let t = &tris[i as usize];
        for z in cell_of(t.lo, 2)..=cell_of(t.hi, 2) {
            for y in cell_of(t.lo, 1)..=cell_of(t.hi, 1) {
                for x in cell_of(t.lo, 0)..=cell_of(t.hi, 0) {
                    grid[(z * ncell + y) * ncell + x].push(i);
                }
            }
        }
    }

    let mut snap = Snap { cell: eps as f64 * 4.0, eps: eps as f64, grid: HashMap::new() };
    for (i, p) in c.pos.iter().enumerate() {
        snap.insert(i as u32, d3(*p));
    }
    let mut st = State { w: Work::new(&c, eps), snap, ep: HashMap::new() };
    st.w.ngon = true;
    let epsd = eps as f64;
    let mut segs: Vec<Vec<(u32, u32)>> = vec![Vec::new(); tris.len()];
    let mut copl: Vec<Vec<u32>> = vec![Vec::new(); tris.len()];
    let mut stamp = vec![u32::MAX; tris.len()];
    for ti in 0..tris.len() {
        let t = &tris[ti];
        if !t.from_a || !overlap((t.lo, t.hi), bb, eps) {
            continue;
        }
        let mut cand: Vec<u32> = Vec::new();
        let (lo, hi) = (sub(t.lo, [eps; 3]), add(t.hi, [eps; 3]));
        for z in cell_of(lo, 2)..=cell_of(hi, 2) {
            for y in cell_of(lo, 1)..=cell_of(hi, 1) {
                for x in cell_of(lo, 0)..=cell_of(hi, 0) {
                    for &si in &grid[(z * ncell + y) * ncell + x] {
                        if stamp[si as usize] != ti as u32 {
                            stamp[si as usize] = ti as u32;
                            cand.push(si);
                        }
                    }
                }
            }
        }
        cand.sort_unstable();
        for si in cand {
            let (t, s) = (&tris[ti], &tris[si as usize]);
            if !overlap((t.lo, t.hi), (s.lo, s.hi), eps) {
                continue;
            }
            let snapd = |x: f64| if x.abs() <= epsd { 0.0 } else { x };
            let dt: [f64; 3] = std::array::from_fn(|i| snapd(ddot(s.n, st.pos(t.v[i])) - s.d));
            if dt.iter().all(|&x| x > 0.0) || dt.iter().all(|&x| x < 0.0) {
                continue;
            }
            let ds: [f64; 3] = std::array::from_fn(|i| snapd(ddot(t.n, st.pos(s.v[i])) - t.d));
            if ds.iter().all(|&x| x > 0.0) || ds.iter().all(|&x| x < 0.0) {
                continue;
            }
            if dt.iter().all(|&x| x == 0.0) || ds.iter().all(|&x| x == 0.0) {
                // 同じ平面: 相手の辺を自分の中で切り取って線分にする
                copl[ti].push(si);
                copl[si as usize].push(ti as u32);
                for (x, y) in [(si as usize, ti), (ti, si as usize)] {
                    let (me, other) = (&tris[y], &tris[x]);
                    let c2: Vec<[f64; 2]> = me.v.iter().map(|&v| me.p2(st.pos(v))).collect();
                    let sg = area2(&c2).signum();
                    for k in 0..3 {
                        let (p, q) = (other.v[k], other.v[(k + 1) % 3]);
                        let (pp, pq) = (me.p2(st.pos(p)), me.p2(st.pos(q)));
                        let len = ((pq[0] - pp[0]).powi(2) + (pq[1] - pp[1]).powi(2)).sqrt();
                        if len <= epsd {
                            continue;
                        }
                        let (mut l0, mut l1) = (0.0f64, 1.0f64);
                        for e in 0..3 {
                            let (e0, e1) = (c2[e], c2[(e + 1) % 3]);
                            let le = ((e1[0] - e0[0]).powi(2) + (e1[1] - e0[1]).powi(2)).sqrt().max(1e-300);
                            // 辺の内側への距離。-eps より外なら外
                            let f0 = orient(e0, e1, pp) * sg / le;
                            let f1 = orient(e0, e1, pq) * sg / le;
                            if f0 < -epsd && f1 < -epsd {
                                l1 = -1.0;
                                break;
                            }
                            if f0 < -epsd {
                                l0 = l0.max(f0 / (f0 - f1));
                            } else if f1 < -epsd {
                                l1 = l1.min(f0 / (f0 - f1));
                            }
                        }
                        if (l1 - l0) * len <= epsd {
                            continue;
                        }
                        let of = other.f;
                        let e = st.w.common_edge(of, p.min(q), p.max(q));
                        let (a3, b3) = (st.pos(p), st.pos(q));
                        let ia = if l0 <= 0.0 { p } else { st.point(dlerp(a3, b3, l0), &[(p, 1.0 - l0 as f32), (q, l0 as f32)], e) };
                        let ib = if l1 >= 1.0 { q } else { st.point(dlerp(a3, b3, l1), &[(p, 1.0 - l1 as f32), (q, l1 as f32)], e) };
                        if ia != ib {
                            segs[y].push((ia, ib));
                        }
                    }
                }
                continue;
            }
            // 交わる線の向きに並べた、それぞれの三角形が相手の平面を横切る区間
            let dir = dnorm(dcross(t.n, s.n));
            let ivl = |st: &mut State, me: &Tri, d: &[f64; 3], other: u32| -> Option<((f64, u32), (f64, u32))> {
                let mut pts: Vec<(f64, u32)> = Vec::new();
                for i in 0..3 {
                    let j = (i + 1) % 3;
                    if d[i] == 0.0 {
                        pts.push((ddot(dir, st.pos(me.v[i])), me.v[i]));
                    }
                    if (d[i] > 0.0 && d[j] < 0.0) || (d[i] < 0.0 && d[j] > 0.0) {
                        let v = st.edge_point(me.f, me.v[i], me.v[j], d[i], d[j], other);
                        pts.push((ddot(dir, st.pos(v)), v));
                    }
                }
                if pts.len() < 2 {
                    return None;
                }
                let lo = *pts.iter().min_by(|x, y| x.0.total_cmp(&y.0)).unwrap();
                let hi = *pts.iter().max_by(|x, y| x.0.total_cmp(&y.0)).unwrap();
                Some((lo, hi))
            };
            let t_ref = &tris[ti];
            let s_ref = &tris[si as usize];
            let Some((ta, tb)) = ivl(&mut st, t_ref, &dt, si) else { continue };
            let Some((sa, sb)) = ivl(&mut st, s_ref, &ds, ti as u32) else { continue };
            let lo = if ta.0 >= sa.0 { ta } else { sa };
            let hi = if tb.0 <= sb.0 { tb } else { sb };
            if hi.0 - lo.0 <= epsd || lo.1 == hi.1 {
                continue;
            }
            segs[ti].push((lo.1, hi.1));
            segs[si as usize].push((lo.1, hi.1));
        }
    }

    // 中か外か
    let tri_pts = |ids: &[u32]| -> Vec<[V3; 3]> { ids.iter().map(|&i| tris[i as usize].v.map(|v| c.pos[v as usize])).collect() };
    let a_ids: Vec<u32> = (0..tris.len() as u32).filter(|&i| tris[i as usize].from_a).collect();
    let inside_a = Inside::new(tri_pts(&a_ids));
    let inside_b = Inside::new(tri_pts(&b_ids));
    let a_closed = {
        let am = PolyMesh { pos: a.pos.clone(), face_off: a.face_off.clone(), corner_vert: a.corner_vert.clone(), ..Default::default() };
        closed(&am)
    };
    let classify = |st: &State, ti: usize, p: D3| -> Class {
        let t = &tris[ti];
        for &si in &copl[ti] {
            let s = &tris[si as usize];
            let c2: Vec<[f64; 2]> = s.v.iter().map(|&v| t.p2(st.pos(v))).collect();
            let q = t.p2(p);
            let sg = area2(&c2).signum();
            if (0..3).all(|k| orient(c2[k], c2[(k + 1) % 3], q) * sg > 0.0) {
                return Class::Coplanar(ddot(t.n, s.n) > 0.0);
            }
        }
        let pf = [p[0] as f32, p[1] as f32, p[2] as f32];
        if t.from_a {
            let wn = inside_b.winding(pf);
            let inside = if op == OP_DIFFERENCE { wn >= 1 } else { wn != 0 };
            if inside { Class::Inside } else { Class::Outside }
        } else if a_closed && inside_a.winding(pf) != 0 {
            Class::Inside
        } else {
            Class::Outside
        }
    };
    let keep = |cl: Class, from_a: bool| -> bool {
        match (cl, from_a) {
            (Class::Outside, true) => op != OP_INTERSECT,
            (Class::Outside, false) => op == OP_UNION,
            (Class::Inside, true) => op == OP_INTERSECT,
            (Class::Inside, false) => op != OP_UNION,
            (Class::Coplanar(same), true) => {
                if op == OP_DIFFERENCE {
                    !same
                } else {
                    same
                }
            }
            (Class::Coplanar(_), false) => false,
        }
    };

    let flip_b = op == OP_DIFFERENCE;
    for f in 0..c.nf() {
        let from_a = f < nfa;
        let flip = !from_a && flip_b;
        let ts = &face_tris[f];
        if ts.is_empty() {
            continue;
        }
        let touched = ts.iter().any(|&ti| !segs[ti as usize].is_empty() || !copl[ti as usize].is_empty());
        let centroid = |st: &State, ti: u32| -> D3 {
            let t = &tris[ti as usize];
            let (p0, p1, p2) = (st.pos(t.v[0]), st.pos(t.v[1]), st.pos(t.v[2]));
            [(p0[0] + p1[0] + p2[0]) / 3.0, (p0[1] + p1[1] + p2[1]) / 3.0, (p0[2] + p1[2] + p2[2]) / 3.0]
        };
        if !touched {
            // 交わらない面: 1 つの三角形で決めてそのまま
            let p = centroid(&st, ts[0]);
            if keep(classify(&st, ts[0] as usize, p), from_a) {
                let poly: Vec<u32> = c.face(f).map(|k| c.corner_vert[k]).collect();
                st.w.faces.push((f, poly, flip));
            }
            continue;
        }
        let mut pieces: Vec<Vec<u32>> = Vec::new();
        for &ti in ts {
            let t = &tris[ti as usize];
            let sg = std::mem::take(&mut segs[ti as usize]);
            if sg.is_empty() {
                let p = centroid(&st, ti);
                if keep(classify(&st, ti as usize, p), from_a) {
                    pieces.push(t.v.to_vec());
                }
                continue;
            }
            for r in arrange(&mut st, t, &sg) {
                if keep(classify(&st, ti as usize, r.inner), from_a) {
                    pieces.push(r.outer);
                    pieces.extend(r.holes);
                }
            }
        }
        st.w.emit_region(f, &pieces, face_n[f], flip, &|_, _| true);
    }

    let nv0 = c.nv();
    let mut out = build_output(&c, &st.w, a.slots.clone());
    dissolve_verts(&mut out, nv0);
    super::modifiers::remove_unused_verts(&mut out);
    weld_close(&mut out, eps * 2.0);
    *a = out;
}

/// 元の頂点でなく、どの面でも同じ 2 つの頂点の間にあって一直線に並ぶ頂点を面から消す
/// （Blender の find_dissolve_verts・dissolve_verts と同じ）
fn dissolve_verts(pm: &mut PolyMesh, nv0: usize) {
    let nv = pm.nv();
    let mut nb: Vec<Option<(u32, u32)>> = vec![None; nv];
    let mut ok = vec![true; nv];
    for f in 0..pm.nf() {
        let r = pm.face(f);
        let k = r.len();
        for (i, c) in r.clone().enumerate() {
            let v = pm.corner_vert[c] as usize;
            if v < nv0 || !ok[v] {
                continue;
            }
            let n1 = pm.corner_vert[r.start + (i + 1) % k];
            let n2 = pm.corner_vert[r.start + (i + k - 1) % k];
            match nb[v] {
                None => nb[v] = Some((n1, n2)),
                Some((a, b)) => {
                    if !((a == n2 && b == n1) || (a == n1 && b == n2)) {
                        ok[v] = false;
                    }
                }
            }
        }
    }
    let mut kill = vec![false; nv];
    let mut any = false;
    for v in nv0..nv {
        if let (true, Some((a, b))) = (ok[v], nb[v]) {
            let (pa, pv, pb) = (pm.pos[a as usize], pm.pos[v], pm.pos[b as usize]);
            let cosang = dot(normalize(sub(pv, pa)), normalize(sub(pb, pv)));
            if (cosang - 1.0).abs() < 1e-4 {
                kill[v] = true;
                any = true;
            }
        }
    }
    if !any {
        return;
    }
    let mut face_off = vec![0u32];
    let mut corner_vert = Vec::new();
    let mut keep_c = Vec::new();
    let mut keep_f = Vec::new();
    for f in 0..pm.nf() {
        let start = corner_vert.len();
        for c in pm.face(f) {
            if !kill[pm.corner_vert[c] as usize] {
                corner_vert.push(pm.corner_vert[c]);
                keep_c.push(c);
            }
        }
        if corner_vert.len() - start < 3 {
            corner_vert.truncate(start);
            keep_c.truncate(start);
            continue;
        }
        face_off.push(corner_vert.len() as u32);
        keep_f.push(f);
    }
    pm.face_off = face_off;
    pm.corner_vert = corner_vert;
    pm.face_mat = keep_f.iter().map(|&f| pm.face_mat[f]).collect();
    pm.face_smooth = keep_f.iter().map(|&f| pm.face_smooth[f]).collect();
    if let Some(uv) = pm.uv.as_mut() {
        *uv = keep_c.iter().map(|&c| uv[c]).collect();
    }
    for at in pm.attrs.iter_mut() {
        match at.domain {
            2 => at.data = keep_f.iter().map(|&f| at.data[f]).collect(),
            3 => at.data = keep_c.iter().map(|&c| at.data[c]).collect(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// xy の多角形（反時計回り）を z0..z1 に伸ばした柱（面は外向き）
    fn prism(poly: &[[f32; 2]], z0: f32, z1: f32) -> PolyMesh {
        let n = poly.len() as u32;
        let mut pm = PolyMesh::default();
        for z in [z0, z1] {
            pm.pos.extend(poly.iter().map(|p| [p[0], p[1], z]));
        }
        let mut faces: Vec<Vec<u32>> = vec![(0..n).rev().collect(), (n..2 * n).collect()];
        for i in 0..n {
            let j = (i + 1) % n;
            faces.push(vec![i, j, n + j, n + i]);
        }
        mesh_of(pm, faces)
    }

    /// 回したトーラス（大きい半径 rr、小さい半径 r）
    fn torus(rr: f32, r: f32, nu: u32, nv: u32, tilt: f32) -> PolyMesh {
        let mut pm = PolyMesh::default();
        let (s, c) = tilt.sin_cos();
        for i in 0..nu {
            let u = i as f32 / nu as f32 * std::f32::consts::TAU;
            for j in 0..nv {
                let v = j as f32 / nv as f32 * std::f32::consts::TAU;
                let p = [(rr + r * v.cos()) * u.cos(), (rr + r * v.cos()) * u.sin(), r * v.sin()];
                pm.pos.push([p[0], p[1] * c - p[2] * s, p[1] * s + p[2] * c]);
            }
        }
        let id = |i: u32, j: u32| (i % nu) * nv + j % nv;
        let faces = (0..nu).flat_map(|i| (0..nv).map(move |j| vec![id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1)])).collect();
        mesh_of(pm, faces)
    }

    fn mesh_of(mut pm: PolyMesh, faces: Vec<Vec<u32>>) -> PolyMesh {
        pm.face_off.push(0);
        for f in faces {
            pm.corner_vert.extend(f);
            pm.face_off.push(pm.corner_vert.len() as u32);
            pm.face_mat.push(0);
            pm.face_smooth.push(false);
        }
        pm
    }

    /// 閉じたメッシュの体積（発散定理）
    fn volume(pm: &PolyMesh) -> f64 {
        let mut v = 0.0;
        for f in 0..pm.nf() {
            let p: Vec<D3> = pm.face(f).map(|k| d3(pm.pos[pm.corner_vert[k] as usize])).collect();
            for i in 1..p.len() - 1 {
                v += ddot(p[0], dcross(p[i], p[i + 1])) / 6.0;
            }
        }
        v
    }

    fn run(a: &PolyMesh, b: &PolyMesh, op: i32) -> PolyMesh {
        let mut m = a.clone();
        boolean_general(&mut m, b, op);
        assert!(closed(&m), "結果が閉じていない（op {op}）");
        m
    }

    fn cube() -> PolyMesh {
        prism(&[[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]], -1.0, 1.0)
    }

    #[test]
    fn l_prism_through_cube() {
        // 凹んだ L の柱が立方体を突き抜ける: 体積 8 - 0.39 * 2
        let l = prism(&[[0.1, 0.1], [0.9, 0.1], [0.9, 0.4], [0.4, 0.4], [0.4, 0.9], [0.1, 0.9]], -2.0, 2.0);
        let d = run(&cube(), &l, OP_DIFFERENCE);
        assert!((volume(&d) - 7.22).abs() < 1e-4, "{}", volume(&d));
    }

    #[test]
    fn coplanar_side() {
        // L の壁の 1 つが立方体の x = 1 の面に重なる。外にはみ出すのは 0.5 x 0.5 x 1 の半分
        let l = prism(&[[0.5, -0.5], [1.5, -0.5], [1.5, 0.0], [1.0, 0.0], [1.0, 0.5], [0.5, 0.5]], -0.5, 0.5);
        let (c, lv) = (cube(), volume(&l));
        assert!((lv - 0.75).abs() < 1e-6);
        let u = run(&c, &l, OP_UNION);
        let i = run(&c, &l, OP_INTERSECT);
        let d = run(&c, &l, OP_DIFFERENCE);
        assert!((volume(&u) - 8.25).abs() < 1e-4, "和 {}", volume(&u));
        assert!((volume(&i) - 0.5).abs() < 1e-4, "積 {}", volume(&i));
        assert!((volume(&d) - 7.5).abs() < 1e-4, "差 {}", volume(&d));
    }

    #[test]
    fn torus_cuts_cube() {
        // 立方体の横から出るトーラス: 差 + 積 = 立方体、和 = 立方体 + トーラス - 積
        let (c, t) = (cube(), torus(0.85, 0.3, 24, 12, 0.3));
        let (vc, vt) = (volume(&c), volume(&t));
        let u = volume(&run(&c, &t, OP_UNION));
        let i = volume(&run(&c, &t, OP_INTERSECT));
        let d = volume(&run(&c, &t, OP_DIFFERENCE));
        assert!(i > 0.1 && i < vt - 0.05, "積 {i} トーラス {vt}");
        assert!((d + i - vc).abs() < 1e-4, "差 {d} 積 {i}");
        assert!((u - (vc + vt - i)).abs() < 1e-4, "和 {u}");
    }
}
