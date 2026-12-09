//! ブーリアン。オペランドが凸な閉じた物体なら下の方法、凸でない閉じた物体なら boolean_general.rs の方法（段階 27）。
//!
//! Blender の Exact ソルバーと同じ形（交わる線のところだけ面が分かれる）になるように:
//! - 対象（A）の面は、オペランド（B）の面の平面で順に切り、B の外の部分と中の部分に分ける。
//!   外の部分は切れ端をつなぎ直して（穴があれば穴ごと）三角形にし、交線の上に無い頂点は捨てる
//! - B の面は、近くの A の面の平面で切り、切れ端ごとに A の中か外かを決めて同じようにつなぐ
//! - 同じ平面で重なる面は、向きが同じなら片方（A）だけ、逆なら（差のときは A を残して）消す
//! - 新しい頂点の UV・属性は元の面の中で平均値座標（mean value coordinates）で補間する
//!
//! 閉じていないオペランドは扱わない（呼び出し側が警告を出し、このモディファイアは適用しない）。

use super::mesh::{ekey, PolyMesh};
use super::*;

#[path = "boolean_general.rs"]
mod general;

const OP_INTERSECT: i32 = 0;
const OP_UNION: i32 = 1;
const OP_DIFFERENCE: i32 = 2;
const FLAG_OBJECT: i32 = 1 << 1;
const FLAG_COLLECTION: i32 = 1 << 2;

pub fn apply<'a>(ld: &mut Loader<'a>, ob: &View<'a>, md: &View<'a>, pm: &mut PolyMesh, wanted: &[String], depth: u32, _name: &str) -> bool {
    if depth > 8 {
        return false;
    }
    let flag = md.i32_or("flag", FLAG_OBJECT);
    let op = md.i32_or("operation", OP_DIFFERENCE);
    let transfer = md.i32_or("material_mode", 0) == 1;
    let mut operands: Vec<View<'a>> = Vec::new();
    if flag & FLAG_OBJECT != 0 {
        match md.deref("object") {
            Some(o) => operands.push(o),
            None => return true, // オペランドが無ければ何もしない（Blender と同じ）
        }
    } else if flag & FLAG_COLLECTION != 0 {
        if let Some(c) = md.deref("collection") {
            collection_objects(&c, &mut operands, 0);
        }
        operands.retain(|o| o.off != ob.off);
    }
    let Some(me) = ob.deref("data") else { return false };
    // マテリアル: 対象のスロット（前のブーリアンで差し替えていればそれ）
    let dest_totcol = ob.i32_or("totcol", 0).max(me.i32_or("totcol", 0)).max(0) as usize;
    let mut dest_slots: Vec<u32> = match &pm.slots {
        Some(s) => s.clone(),
        None => {
            let s = object_slots(ld, ob, &me);
            if dest_totcol == 0 { Vec::new() } else { s }
        }
    };
    let dest_n = if pm.slots.is_some() { dest_slots.len() } else { dest_totcol };
    if transfer && dest_slots.is_empty() {
        dest_slots.push(0); // スロットの無い面の既定のマテリアル
    }

    let inv = invert_affine(&object_world(ob, 0));
    let mut bs: Vec<PolyMesh> = Vec::new();
    for opob in &operands {
        let Some(opme) = opob.deref("data") else { continue };
        if opme.type_name() != "Mesh" {
            continue;
        }
        let Some(opm) = evaluated_mesh(ld, opob, wanted, depth + 1) else { continue };
        let mut b = (*opm).clone();
        let mtx = mat_mul(&inv, &object_world(opob, 0));
        b.transform(&mtx);
        let det = mtx[0][0] * (mtx[1][1] * mtx[2][2] - mtx[2][1] * mtx[1][2]) - mtx[1][0] * (mtx[0][1] * mtx[2][2] - mtx[2][1] * mtx[0][2])
            + mtx[2][0] * (mtx[0][1] * mtx[1][2] - mtx[1][1] * mtx[0][2]);
        if det < 0.0 {
            let nf = b.nf();
            b.flip_faces(0..nf);
        }
        // オペランドのマテリアルを対象のスロットに合わせる
        let src_totcol = opob.i32_or("totcol", 0).max(opme.i32_or("totcol", 0)).max(0) as usize;
        let src_slots = object_slots(ld, opob, &opme);
        let remap: Vec<u32> = if transfer {
            (0..src_totcol.max(1))
                .map(|i| {
                    let m = src_slots.get(i).copied().unwrap_or(0);
                    match dest_slots.iter().position(|&d| d == m) {
                        Some(j) => j as u32,
                        None => {
                            dest_slots.push(m);
                            (dest_slots.len() - 1) as u32
                        }
                    }
                })
                .collect()
        } else if src_totcol == 0 {
            vec![0]
        } else {
            // BKE_object_material_remap_calc: 同じマテリアルがあればその番号、無ければ同じ番号か 0
            (0..src_totcol)
                .map(|i| {
                    let m = src_slots[i];
                    if i < dest_n && dest_slots.get(i) == Some(&m) {
                        return i as u32;
                    }
                    if let Some(j) = (0..dest_n).rev().find(|&j| dest_slots.get(j) == Some(&m)) {
                        return j as u32;
                    }
                    if i < dest_n { i as u32 } else { 0 }
                })
                .collect()
        };
        for m in b.face_mat.iter_mut() {
            *m = remap[(*m as usize).min(remap.len() - 1)];
        }
        if b.nf() > 0 && convex_planes(&b).is_none() && !general::closed(&b) {
            return false;
        }
        bs.push(b);
    }
    for b in &bs {
        if b.nf() == 0 || convex_planes(b).is_some() {
            boolean_convex(pm, b, op);
        } else {
            general::boolean_general(pm, b, op);
        }
    }
    if transfer {
        pm.slots = Some(dest_slots);
    }
    true
}

fn collection_objects<'a>(c: &View<'a>, out: &mut Vec<View<'a>>, depth: u32) {
    if depth > 16 {
        return;
    }
    for co in c.listbase("gobject") {
        if let Some(o) = co.deref("ob") {
            if !out.iter().any(|x| x.off == o.off) {
                out.push(o);
            }
        }
    }
    for ch in c.listbase("children") {
        if let Some(cc) = ch.deref("collection") {
            collection_objects(&cc, out, depth + 1);
        }
    }
}

/// 面の法線（Newell の方法、正規化）
fn newell(pts: impl Iterator<Item = V3> + Clone) -> V3 {
    let v: Vec<V3> = pts.collect();
    let mut n = [0.0f32; 3];
    for i in 0..v.len() {
        let (p, q) = (v[i], v[(i + 1) % v.len()]);
        n[0] += (p[1] - q[1]) * (p[2] + q[2]);
        n[1] += (p[2] - q[2]) * (p[0] + q[0]);
        n[2] += (p[0] - q[0]) * (p[1] + q[1]);
    }
    let l = length(n);
    if l > 0.0 { mul(n, 1.0 / l) } else { [0.0; 3] }
}

fn bounds(pts: impl Iterator<Item = V3>) -> (V3, V3) {
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for p in pts {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

fn overlap(a: (V3, V3), b: (V3, V3), eps: f32) -> bool {
    (0..3).all(|k| a.0[k] <= b.1[k] + eps && b.0[k] <= a.1[k] + eps)
}

/// 閉じた凸な物体なら、面の平面（外向きの法線, 距離）を返す（同じ平面は 1 つにまとめる）
fn convex_planes(b: &PolyMesh) -> Option<Vec<(V3, f32)>> {
    let (lo, hi) = bounds(b.pos.iter().copied());
    let scale = length(sub(hi, lo)).max(1e-6);
    // ほぼ凸（作り方の誤差で面がわずかに傾いたもの）も凸と見なす
    let eps = 2e-3 * scale;
    // 閉じていて向きがそろっている: 辺ごとに両向きが 1 回ずつ
    let mut dir: HashMap<(u32, u32), i32> = HashMap::new();
    for f in 0..b.nf() {
        let r = b.face(f);
        for c in r.clone() {
            let n = if c + 1 == r.end { r.start } else { c + 1 };
            let (x, y) = (b.corner_vert[c], b.corner_vert[n]);
            *dir.entry(ekey(x, y)).or_insert(0) += if x < y { 1 } else { 1000 };
        }
    }
    if dir.values().any(|&v| v != 1001) {
        return None;
    }
    let mut planes: Vec<(V3, f32)> = Vec::new();
    let mut vol = 0.0f32;
    for f in 0..b.nf() {
        let r = b.face(f);
        let n = newell(r.clone().map(|c| b.pos[b.corner_vert[c] as usize]));
        if length(n) == 0.0 {
            continue;
        }
        let k = r.len() as f32;
        let cen = mul(r.clone().fold([0.0; 3], |s, c| add(s, b.pos[b.corner_vert[c] as usize])), 1.0 / k);
        let d = dot(n, cen);
        for p in &b.pos {
            if dot(n, *p) - d > eps {
                return None;
            }
        }
        let p0 = b.pos[b.corner_vert[r.start] as usize];
        for c in r.start + 1..r.end - 1 {
            let (p1, p2) = (b.pos[b.corner_vert[c] as usize], b.pos[b.corner_vert[c + 1] as usize]);
            vol += dot(p0, cross(p1, p2));
        }
        if !planes.iter().any(|&(m, e)| dot(m, n) > 1.0 - 1e-5 && (e - d).abs() < eps) {
            planes.push((n, d));
        }
    }
    if vol <= 0.0 || planes.len() < 4 {
        return None;
    }
    Some(planes)
}

/// 面の平面の 2D 座標（u × v = 法線。法線の向きから見て反時計回りが正）
struct Plane2 {
    o: V3,
    u: V3,
    v: V3,
}

impl Plane2 {
    fn new(n: V3, o: V3) -> Self {
        let a = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let u = normalize(cross(a, n));
        let v = cross(n, u);
        Plane2 { o, u, v }
    }
    fn p(&self, x: V3) -> [f64; 2] {
        let d = sub(x, self.o);
        [dot(d, self.u) as f64, dot(d, self.v) as f64]
    }
}

fn area2(p: &[[f64; 2]]) -> f64 {
    let mut s = 0.0;
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        s += a[0] * b[1] - a[1] * b[0];
    }
    s * 0.5
}

fn point_in_poly(p: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + n - 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

fn orient(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// 穴のある多角形（外周は反時計回り、穴は時計回り。頂点は ids の添字）を三角形に分ける
fn triangulate_with_holes(pts: &[[f64; 2]], outer: &[usize], holes: &[Vec<usize>], out: &mut Vec<[usize; 3]>) {
    let mut poly: Vec<usize> = outer.to_vec();
    // 穴を右端の x の大きい順につなぐ
    let mut hs: Vec<&Vec<usize>> = holes.iter().filter(|h| h.len() >= 3).collect();
    let maxx = |h: &Vec<usize>| h.iter().map(|&i| pts[i][0]).fold(f64::MIN, f64::max);
    hs.sort_by(|a, b| maxx(b).partial_cmp(&maxx(a)).unwrap_or(std::cmp::Ordering::Equal));
    for h in hs {
        let mi = (0..h.len()).max_by(|&a, &b| pts[h[a]][0].partial_cmp(&pts[h[b]][0]).unwrap_or(std::cmp::Ordering::Equal)).unwrap();
        let m = pts[h[mi]];
        // M から +x へ伸ばした線が最初に当たる外周の辺
        let n = poly.len();
        let mut best: Option<(f64, usize)> = None;
        for i in 0..n {
            let (a, b) = (pts[poly[i]], pts[poly[(i + 1) % n]]);
            if (a[1] > m[1]) == (b[1] > m[1]) || a[1] == b[1] {
                continue;
            }
            let x = a[0] + (m[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if x >= m[0] && best.map(|(bx, _)| x < bx).unwrap_or(true) {
                best = Some((x, i));
            }
        }
        let Some((ix, ei)) = best else { continue };
        let i_pt = [ix, m[1]];
        let (ea, eb) = (ei, (ei + 1) % n);
        let mut pi = if pts[poly[ea]][0] > pts[poly[eb]][0] { ea } else { eb };
        // 三角形 M, I, P の中にある外周の頂点のうち、+x 方向との角度が一番小さいもの
        let pp = pts[poly[pi]];
        let tri_sign = orient(m, i_pt, pp);
        let mut best_ang = f64::MAX;
        for j in 0..n {
            if j == pi {
                continue;
            }
            let q = pts[poly[j]];
            if q == pp || q[0] < m[0] {
                continue;
            }
            let s1 = orient(m, i_pt, q) * tri_sign;
            let s2 = orient(i_pt, pp, q) * tri_sign;
            let s3 = orient(pp, m, q) * tri_sign;
            if s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0 {
                let ang = (q[1] - m[1]).abs().atan2(q[0] - m[0]);
                if ang < best_ang {
                    best_ang = ang;
                    pi = j;
                }
            }
        }
        let mut np = Vec::with_capacity(n + h.len() + 2);
        np.extend_from_slice(&poly[..=pi]);
        for k in 0..=h.len() {
            np.push(h[(mi + k) % h.len()]);
        }
        np.push(poly[pi]);
        np.extend_from_slice(&poly[pi + 1..]);
        poly = np;
    }
    // 耳切り法（同じ位置の点は邪魔にしない）
    let mut idx = poly;
    let mut guard = 0;
    while idx.len() > 3 && guard < 100_000 {
        guard += 1;
        let m = idx.len();
        let mut done = false;
        for i in 0..m {
            let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (pa, pb, pc) = (pts[a], pts[b], pts[c]);
            if orient(pa, pb, pc) <= 0.0 {
                continue;
            }
            let blocked = idx.iter().any(|&j| {
                let q = pts[j];
                q != pa && q != pb && q != pc && orient(pa, pb, q) > 0.0 && orient(pb, pc, q) > 0.0 && orient(pc, pa, q) > 0.0
            });
            if blocked {
                continue;
            }
            out.push([a, b, c]);
            idx.remove(i);
            done = true;
            break;
        }
        if !done {
            // 一直線に並んだ（面積 0 の）頂点を捨てて続ける
            let m = idx.len();
            let deg = (0..m).find(|&i| orient(pts[idx[(i + m - 1) % m]], pts[idx[i]], pts[idx[(i + 1) % m]]).abs() < 1e-18);
            match deg {
                Some(i) => {
                    idx.remove(i);
                }
                None => {
                    break;
                }
            }
        }
    }
    if idx.len() == 3 {
        if orient(pts[idx[0]], pts[idx[1]], pts[idx[2]]) > 0.0 {
            out.push([idx[0], idx[1], idx[2]]);
        }
    } else {
        for t in 1..idx.len().saturating_sub(1) {
            out.push([idx[0], idx[t], idx[t + 1]]);
        }
    }
}

/// 平均値座標（Hormann & Floater）。p は多角形の平面の上の点
fn mvc(poly: &[V3], n: V3, p: V3) -> Vec<f32> {
    let k = poly.len();
    let s: Vec<V3> = poly.iter().map(|&q| sub(q, p)).collect();
    let r: Vec<f32> = s.iter().map(|&x| length(x)).collect();
    let scale = r.iter().fold(0.0f32, |a, &b| a.max(b)).max(1e-20);
    let mut w = vec![0.0f32; k];
    for i in 0..k {
        if r[i] <= 1e-6 * scale {
            w[i] = 1.0;
            return w;
        }
    }
    let mut tan = vec![0.0f32; k];
    for i in 0..k {
        let j = (i + 1) % k;
        let a = dot(cross(s[i], s[j]), n) * 0.5;
        let d = dot(s[i], s[j]);
        if a.abs() <= 1e-7 * r[i] * r[j] && d < 0.0 {
            // 辺の上: 両端で線形
            w[i] = r[j] / (r[i] + r[j]);
            w[j] = r[i] / (r[i] + r[j]);
            return w;
        }
        tan[i] = if a.abs() > 0.0 { (r[i] * r[j] - d) / (2.0 * a) } else { 0.0 };
    }
    let mut sum = 0.0;
    for i in 0..k {
        let ip = (i + k - 1) % k;
        w[i] = (tan[ip] + tan[i]) / r[i];
        sum += w[i];
    }
    if sum.abs() > 1e-20 {
        for x in w.iter_mut() {
            *x /= sum;
        }
    } else {
        w = vec![1.0 / k as f32; k];
    }
    w
}

/// 切った面の作業場所
struct Work<'m> {
    c: &'m PolyMesh,
    pos: Vec<V3>,
    /// 点の属性（c.attrs のうち domain 0 のもの、新しい頂点のぶん）
    pattr_new: Vec<Vec<[f32; 4]>>,
    /// 新しい頂点が乗っている元の辺
    on_edge: Vec<Option<(u32, u32)>>,
    cache: HashMap<(u32, u32, u32), u32>,
    eps: f32,
    /// 作った面: (元の面, 頂点, 向きを変えるか)
    faces: Vec<(usize, Vec<u32>, bool)>,
    /// 穴もくびれも無い輪は凸でなくても 1 つの面にする（一般の場合。Blender の merge_tris_for_face と同じ）
    ngon: bool,
}

impl<'m> Work<'m> {
    fn new(c: &'m PolyMesh, eps: f32) -> Self {
        let np = c.attrs.iter().filter(|a| a.domain == 0).count();
        Work { c, pos: c.pos.clone(), pattr_new: vec![Vec::new(); np], on_edge: Vec::new(), cache: HashMap::new(), eps, faces: Vec::new(), ngon: false }
    }
    fn nv0(&self) -> usize {
        self.c.nv()
    }
    /// 頂点 x が元の辺 e の上にあるか
    fn on(&self, x: u32, e: (u32, u32)) -> bool {
        if (x as usize) < self.nv0() {
            x == e.0 || x == e.1
        } else {
            self.on_edge[x as usize - self.nv0()] == Some(e)
        }
    }
    /// 元の面 f の辺のうち、2 頂点が両方乗っているもの
    fn common_edge(&self, f: usize, a: u32, b: u32) -> Option<(u32, u32)> {
        let r = self.c.face(f);
        for cc in r.clone() {
            let n = if cc + 1 == r.end { r.start } else { cc + 1 };
            let e = ekey(self.c.corner_vert[cc], self.c.corner_vert[n]);
            if self.on(a, e) && self.on(b, e) {
                return Some(e);
            }
        }
        None
    }
    fn point_attr(&self, k: usize, v: u32) -> [f32; 4] {
        let nv0 = self.nv0();
        if (v as usize) < nv0 {
            let a = self.c.attrs.iter().filter(|a| a.domain == 0).nth(k).unwrap();
            a.data[v as usize]
        } else {
            self.pattr_new[k][v as usize - nv0]
        }
    }
    /// 辺 (a, b) を平面 pid で切った点（同じ辺と平面なら同じ頂点を使う）
    fn cut(&mut self, a: u32, b: u32, da: f32, db: f32, pid: u32, f: usize) -> u32 {
        let (lo, hi, dlo, dhi) = if a < b { (a, b, da, db) } else { (b, a, db, da) };
        if let Some(&v) = self.cache.get(&(lo, hi, pid)) {
            return v;
        }
        let t = (dlo / (dlo - dhi)).clamp(0.0, 1.0);
        let p = add(self.pos[lo as usize], mul(sub(self.pos[hi as usize], self.pos[lo as usize]), t));
        let v = self.pos.len() as u32;
        self.pos.push(p);
        for k in 0..self.pattr_new.len() {
            let (x, y) = (self.point_attr(k, lo), self.point_attr(k, hi));
            let val = if x[3].to_bits() == ATTR_MISSING[3].to_bits() || y[3].to_bits() == ATTR_MISSING[3].to_bits() {
                ATTR_MISSING
            } else {
                [x[0] + (y[0] - x[0]) * t, x[1] + (y[1] - x[1]) * t, x[2] + (y[2] - x[2]) * t, x[3] + (y[3] - x[3]) * t]
            };
            self.pattr_new[k].push(val);
        }
        let e = self.common_edge(f, lo, hi);
        self.on_edge.push(e);
        self.cache.insert((lo, hi, pid), v);
        v
    }
    /// 新しい頂点を足す。点の属性は wts（元の頂点・新しい頂点と重み）で補間する
    fn add_point(&mut self, p: V3, wts: &[(u32, f32)], on_edge: Option<(u32, u32)>) -> u32 {
        let v = self.pos.len() as u32;
        self.pos.push(p);
        for k in 0..self.pattr_new.len() {
            let mut s = [0.0f32; 4];
            let mut missing = false;
            for &(u, wt) in wts {
                let x = self.point_attr(k, u);
                if x[3].to_bits() == ATTR_MISSING[3].to_bits() {
                    missing = true;
                    break;
                }
                for j in 0..4 {
                    s[j] += x[j] * wt;
                }
            }
            self.pattr_new[k].push(if missing { ATTR_MISSING } else { s });
        }
        self.on_edge.push(on_edge);
        v
    }
    /// 多角形を平面で前（> eps）と後ろに分ける。全部が平面の上なら None
    fn split(&mut self, poly: &[u32], pl: (V3, f32), pid: u32, f: usize) -> Option<(Vec<u32>, Vec<u32>)> {
        let d: Vec<f32> = poly.iter().map(|&v| dot(pl.0, self.pos[v as usize]) - pl.1).collect();
        let eps = self.eps;
        let front = d.iter().any(|&x| x > eps);
        let back = d.iter().any(|&x| x < -eps);
        if !front && !back {
            return None;
        }
        if !front {
            return Some((Vec::new(), poly.to_vec()));
        }
        if !back {
            return Some((poly.to_vec(), Vec::new()));
        }
        let (mut fr, mut bk) = (Vec::new(), Vec::new());
        let n = poly.len();
        for i in 0..n {
            let j = (i + 1) % n;
            let (vi, di, dj) = (poly[i], d[i], d[j]);
            if di > eps {
                fr.push(vi);
            } else if di < -eps {
                bk.push(vi);
            } else {
                fr.push(vi);
                bk.push(vi);
            }
            if (di > eps && dj < -eps) || (di < -eps && dj > eps) {
                let w = self.cut(vi, poly[j], di, dj, pid, f);
                fr.push(w);
                bk.push(w);
            }
        }
        let clean = |v: Vec<u32>| if v.len() >= 3 { v } else { Vec::new() };
        Some((clean(fr), clean(bk)))
    }
    /// 切れ端（同じ平面、向きは元の面と同じ）をつなぎ、real でない頂点を捨てて三角形にし、面として足す
    fn emit_region(&mut self, f: usize, pieces: &[Vec<u32>], n: V3, flip: bool, real: &dyn Fn(&Self, u32) -> bool) {
        if pieces.is_empty() {
            return;
        }
        // 切れ端の辺の途中にほかの切れ端の頂点があれば、そこで辺を分ける（T 字の頂点）
        let mut all: Vec<u32> = pieces.iter().flatten().copied().collect();
        all.sort_unstable();
        all.dedup();
        let eps = self.eps;
        let pieces: Vec<Vec<u32>> = pieces
            .iter()
            .map(|p| {
                let mut q = Vec::with_capacity(p.len());
                for i in 0..p.len() {
                    let (a, b) = (p[i], p[(i + 1) % p.len()]);
                    q.push(a);
                    let (pa, pb) = (self.pos[a as usize], self.pos[b as usize]);
                    let ab = sub(pb, pa);
                    let l2 = dot(ab, ab);
                    if l2 <= 0.0 {
                        continue;
                    }
                    let mut mids: Vec<(f32, u32)> = all
                        .iter()
                        .filter(|&&v| v != a && v != b)
                        .filter_map(|&v| {
                            let pv = self.pos[v as usize];
                            let t = dot(sub(pv, pa), ab) / l2;
                            if t <= 0.0 || t >= 1.0 {
                                return None;
                            }
                            let d = sub(pv, add(pa, mul(ab, t)));
                            if dot(d, d) <= eps * eps { Some((t, v)) } else { None }
                        })
                        .collect();
                    mids.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
                    q.extend(mids.into_iter().map(|(_, v)| v));
                }
                q
            })
            .collect();
        // 向きつきの辺の和。逆向きの辺どうしは内側の辺なので消す
        let mut cnt: HashMap<(u32, u32), i32> = HashMap::new();
        for p in &pieces {
            for i in 0..p.len() {
                let (a, b) = (p[i], p[(i + 1) % p.len()]);
                if a == b {
                    continue;
                }
                *cnt.entry((a, b)).or_insert(0) += 1;
            }
        }
        let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut keys: Vec<(u32, u32)> = cnt.keys().copied().collect();
        keys.sort_unstable();
        for (a, b) in keys {
            let c_ab = cnt[&(a, b)];
            let c_ba = cnt.get(&(b, a)).copied().unwrap_or(0);
            for _ in 0..(c_ab - c_ba).max(0) {
                next.entry(a).or_default().push(b);
            }
        }
        // 輪をたどる
        let mut loops: Vec<Vec<u32>> = Vec::new();
        let mut starts: Vec<u32> = next.keys().copied().collect();
        starts.sort_unstable();
        let plt = Plane2::new(n, self.pos[starts.first().copied().unwrap_or(0) as usize]);
        for s in starts {
            while next.get(&s).map(|v| !v.is_empty()).unwrap_or(false) {
                let mut lp = vec![s];
                let mut cur = s;
                let mut guard = 0;
                loop {
                    let Some(list) = next.get_mut(&cur) else { break };
                    if list.is_empty() {
                        break;
                    }
                    // 1 点でくびれた所（出ていく辺が 2 本以上）では、来た辺から時計回りに一番近い辺に進む
                    // （面を左に見て一番小さく回る。穴が外周に触れても 1 つの輪になる）
                    let k = if list.len() > 1 && lp.len() >= 2 {
                        let (pc, pp) = (plt.p(self.pos[cur as usize]), plt.p(self.pos[lp[lp.len() - 2] as usize]));
                        let base = (pp[1] - pc[1]).atan2(pp[0] - pc[0]);
                        let cw = |v: u32| {
                            let q = plt.p(self.pos[v as usize]);
                            let a = base - (q[1] - pc[1]).atan2(q[0] - pc[0]);
                            let a = a.rem_euclid(std::f64::consts::TAU);
                            if a <= 0.0 { std::f64::consts::TAU } else { a }
                        };
                        (0..list.len()).min_by(|&i, &j| cw(list[i]).total_cmp(&cw(list[j]))).unwrap()
                    } else {
                        list.len() - 1
                    };
                    let nx = list.swap_remove(k);
                    if nx == s {
                        break;
                    }
                    lp.push(nx);
                    cur = nx;
                    guard += 1;
                    if guard > 1_000_000 {
                        break;
                    }
                }
                let lp: Vec<u32> = lp.into_iter().filter(|&v| real(self, v)).collect();
                if lp.len() >= 3 {
                    loops.push(lp);
                }
            }
        }
        if loops.is_empty() {
            return;
        }
        // 1 つの凸な輪なら、そのまま 1 つの面に
        let pl = Plane2::new(n, self.pos[loops[0][0] as usize]);
        if self.ngon {
            // 全部の輪が外周（面積が正）で、同じ頂点を 2 度通らなければ、輪ごとに 1 つの面
            let simple = loops.iter().all(|lp| {
                let mut s = lp.clone();
                s.sort_unstable();
                s.dedup();
                s.len() == lp.len() && area2(&lp.iter().map(|&v| pl.p(self.pos[v as usize])).collect::<Vec<_>>()) > 0.0
            });
            if simple {
                for lp in loops {
                    self.faces.push((f, lp, flip));
                }
                return;
            }
        }
        if loops.len() == 1 {
            let p2: Vec<[f64; 2]> = loops[0].iter().map(|&v| pl.p(self.pos[v as usize])).collect();
            let m = p2.len();
            let convex = (0..m).all(|i| orient(p2[i], p2[(i + 1) % m], p2[(i + 2) % m]) >= 0.0);
            if convex && area2(&p2) > 0.0 {
                let lp = loops.pop().unwrap();
                self.faces.push((f, lp, flip));
                return;
            }
        }
        // 外周（面積が正）と穴（負）に分けて三角形に
        let mut verts: Vec<u32> = Vec::new();
        let mut pts: Vec<[f64; 2]> = Vec::new();
        let mut outers: Vec<Vec<usize>> = Vec::new();
        let mut holes: Vec<Vec<usize>> = Vec::new();
        for lp in &loops {
            let ids: Vec<usize> = lp
                .iter()
                .map(|&v| {
                    verts.push(v);
                    pts.push(pl.p(self.pos[v as usize]));
                    verts.len() - 1
                })
                .collect();
            let a = area2(&ids.iter().map(|&i| pts[i]).collect::<Vec<_>>());
            if a > 0.0 {
                outers.push(ids);
            } else if a < 0.0 {
                holes.push(ids);
            }
        }
        let mut hole_of: Vec<Vec<Vec<usize>>> = vec![Vec::new(); outers.len()];
        for h in holes {
            let q = pts[h[0]];
            // 穴の点を含む外周のうち、一番小さいもの
            let mut best: Option<(f64, usize)> = None;
            for (k, o) in outers.iter().enumerate() {
                let op: Vec<[f64; 2]> = o.iter().map(|&i| pts[i]).collect();
                if point_in_poly(q, &op) {
                    let a = area2(&op);
                    if best.map(|(ba, _)| a < ba).unwrap_or(true) {
                        best = Some((a, k));
                    }
                }
            }
            if let Some((_, k)) = best {
                hole_of[k].push(h);
            }
        }
        for (o, hs) in outers.iter().zip(&hole_of) {
            let mut tris = Vec::new();
            triangulate_with_holes(&pts, o, hs, &mut tris);
            for t in tris {
                self.faces.push((f, vec![verts[t[0]], verts[t[1]], verts[t[2]]], flip));
            }
        }
    }
}

/// 点が閉じたメッシュの中にあるか（+z 方向の光線と三角形の交わる数の偶奇。三角形は xy の格子で探す）
struct Inside {
    tris: Vec<[V3; 3]>,
    lo: [f32; 2],
    cell: f32,
    nx: usize,
    ny: usize,
    grid: Vec<Vec<u32>>,
}

impl Inside {
    fn new(tris: Vec<[V3; 3]>) -> Self {
        let mut lo = [f32::MAX; 2];
        let mut hi = [f32::MIN; 2];
        for t in &tris {
            for p in t {
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        let n = (tris.len() as f32).sqrt().ceil().max(1.0) as usize;
        let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-6);
        let cell = ext / n as f32;
        let nx = (((hi[0] - lo[0]) / cell).ceil() as usize).clamp(1, 4096);
        let ny = (((hi[1] - lo[1]) / cell).ceil() as usize).clamp(1, 4096);
        let mut grid = vec![Vec::new(); nx * ny];
        for (i, t) in tris.iter().enumerate() {
            let (mut a, mut b) = ([f32::MAX; 2], [f32::MIN; 2]);
            for p in t {
                for k in 0..2 {
                    a[k] = a[k].min(p[k]);
                    b[k] = b[k].max(p[k]);
                }
            }
            let cx0 = (((a[0] - lo[0]) / cell) as usize).min(nx - 1);
            let cx1 = (((b[0] - lo[0]) / cell) as usize).min(nx - 1);
            let cy0 = (((a[1] - lo[1]) / cell) as usize).min(ny - 1);
            let cy1 = (((b[1] - lo[1]) / cell) as usize).min(ny - 1);
            for y in cy0..=cy1 {
                for x in cx0..=cx1 {
                    grid[y * nx + x].push(i as u32);
                }
            }
        }
        Inside { tris, lo, cell, nx, ny, grid }
    }
    fn contains(&self, p: V3) -> bool {
        let fx = (p[0] - self.lo[0]) / self.cell;
        let fy = (p[1] - self.lo[1]) / self.cell;
        if fx < 0.0 || fy < 0.0 || fx >= self.nx as f32 + 1e-3 || fy >= self.ny as f32 + 1e-3 {
            return false;
        }
        let (cx, cy) = ((fx as usize).min(self.nx - 1), (fy as usize).min(self.ny - 1));
        let q = [p[0] as f64, p[1] as f64];
        let mut cnt = 0;
        for &ti in &self.grid[cy * self.nx + cx] {
            let t = &self.tris[ti as usize];
            let (a, b, c) = ([t[0][0] as f64, t[0][1] as f64], [t[1][0] as f64, t[1][1] as f64], [t[2][0] as f64, t[2][1] as f64]);
            let s = orient(a, b, c);
            if s == 0.0 {
                continue;
            }
            // 半開の規則で辺の上の点を片方の三角形にだけ数える
            let edge_in = |a: [f64; 2], b: [f64; 2]| {
                let o = orient(a, b, q) * s.signum();
                o > 0.0 || (o == 0.0 && (b[1] > a[1] || (b[1] == a[1] && b[0] < a[0])) == (s > 0.0))
            };
            if !(edge_in(a, b) && edge_in(b, c) && edge_in(c, a)) {
                continue;
            }
            // 交点の z
            let (pa, pb, pc) = (t[0], t[1], t[2]);
            let n = cross(sub(pb, pa), sub(pc, pa));
            if n[2] == 0.0 {
                continue;
            }
            let z = pa[2] - (n[0] * (p[0] - pa[0]) + n[1] * (p[1] - pa[1])) / n[2];
            if z > p[2] {
                cnt += 1;
            }
        }
        cnt % 2 == 1
    }
    /// 点の巻き数（+z 方向の光線が上で交わる三角形の、外向きの法線の z の符号の和）。閉じたメッシュの中なら 1 以上
    fn winding(&self, p: V3) -> i32 {
        let fx = (p[0] - self.lo[0]) / self.cell;
        let fy = (p[1] - self.lo[1]) / self.cell;
        if fx < 0.0 || fy < 0.0 || fx >= self.nx as f32 + 1e-3 || fy >= self.ny as f32 + 1e-3 {
            return 0;
        }
        let (cx, cy) = ((fx as usize).min(self.nx - 1), (fy as usize).min(self.ny - 1));
        let q = [p[0] as f64, p[1] as f64];
        let mut wn = 0;
        for &ti in &self.grid[cy * self.nx + cx] {
            let t = &self.tris[ti as usize];
            let (a, b, c) = ([t[0][0] as f64, t[0][1] as f64], [t[1][0] as f64, t[1][1] as f64], [t[2][0] as f64, t[2][1] as f64]);
            let s = orient(a, b, c);
            if s == 0.0 {
                continue;
            }
            let edge_in = |a: [f64; 2], b: [f64; 2]| {
                let o = orient(a, b, q) * s.signum();
                o > 0.0 || (o == 0.0 && (b[1] > a[1] || (b[1] == a[1] && b[0] < a[0])) == (s > 0.0))
            };
            if !(edge_in(a, b) && edge_in(b, c) && edge_in(c, a)) {
                continue;
            }
            let (pa, pb, pc) = (t[0], t[1], t[2]);
            let n = cross(sub(pb, pa), sub(pc, pa));
            if n[2] == 0.0 {
                continue;
            }
            let z = pa[2] - (n[0] * (p[0] - pa[0]) + n[1] * (p[1] - pa[1])) / n[2];
            if z > p[2] {
                wn += if s > 0.0 { 1 } else { -1 };
            }
        }
        wn
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Outside,
    Inside,
    /// 相手の面と同じ平面で重なる（true: 向きも同じ）
    Coplanar(bool),
}

/// 対象 a を、凸なオペランド b（a のローカル座標）で切る
fn boolean_convex(a: &mut PolyMesh, b: &PolyMesh, op: i32) {
    if b.nf() == 0 {
        if op == OP_INTERSECT {
            *a = PolyMesh { slots: a.slots.take(), ..Default::default() };
            a.face_off.push(0);
        }
        return;
    }
    if a.nf() == 0 {
        if op == OP_UNION {
            let slots = a.slots.take();
            *a = b.clone();
            a.slots = slots;
        }
        return;
    }
    let Some(planes) = convex_planes(b) else { return };
    let ba = bounds(a.pos.iter().copied());
    let bb = bounds(b.pos.iter().copied());
    let scale = length(sub(bounds([ba.0, ba.1, bb.0, bb.1].into_iter()).1, bounds([ba.0, ba.1, bb.0, bb.1].into_iter()).0)).max(1e-6);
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
    let nva = a.nv();
    let mut c = a.clone();
    c.append(b);
    let c = c;
    let np = planes.len() as u32;
    let mut w = Work::new(&c, eps);
    let face_verts = |f: usize| -> Vec<u32> { c.face(f).map(|k| c.corner_vert[k]).collect() };
    let face_pts = |f: usize| -> Vec<V3> { c.face(f).map(|k| c.pos[c.corner_vert[k] as usize]).collect() };
    let face_n: Vec<V3> = (0..c.nf()).map(|f| newell(face_pts(f).into_iter())).collect();
    let face_bb: Vec<(V3, V3)> = (0..c.nf()).map(|f| bounds(face_pts(f).into_iter())).collect();
    let keep = |cl: Class, from_a: bool| -> bool {
        match (op, cl, from_a) {
            (_, Class::Outside, true) => op != OP_INTERSECT,
            (_, Class::Outside, false) => op == OP_UNION,
            (_, Class::Inside, true) => op == OP_INTERSECT,
            (_, Class::Inside, false) => op != OP_UNION,
            (_, Class::Coplanar(same), true) => if op == OP_DIFFERENCE { !same } else { same },
            (_, Class::Coplanar(_), false) => false,
        }
    };

    // --- A の面 ---
    let in_b = |p: V3| planes.iter().all(|&(n, d)| dot(n, p) - d <= eps);
    for f in 0..nfa {
        let poly = face_verts(f);
        if !overlap(face_bb[f], bb, eps) {
            if keep(Class::Outside, true) {
                w.faces.push((f, poly, false));
            }
            continue;
        }
        let mut cur = poly.clone();
        let mut outside: Vec<Vec<u32>> = Vec::new();
        let mut cop: Option<usize> = None;
        for (j, &pl) in planes.iter().enumerate() {
            match w.split(&cur, pl, j as u32, f) {
                None => cop = Some(j),
                Some((fr, bk)) => {
                    if !fr.is_empty() {
                        outside.push(fr);
                    }
                    cur = bk;
                }
            }
            if cur.is_empty() {
                break;
            }
        }
        let in_cls = match cop {
            Some(j) => Class::Coplanar(dot(face_n[f], planes[j].0) > 0.0),
            None => Class::Inside,
        };
        let inside_area = if cur.len() >= 3 {
            let pl2 = Plane2::new(face_n[f], w.pos[cur[0] as usize]);
            area2(&cur.iter().map(|&v| pl2.p(w.pos[v as usize])).collect::<Vec<_>>()).abs()
        } else {
            0.0
        };
        if cur.is_empty() || inside_area <= (eps as f64) * (eps as f64) {
            // B と交わらない（触れるだけ）: そのまま
            if keep(Class::Outside, true) {
                w.faces.push((f, poly, false));
            }
            continue;
        }
        if outside.is_empty() {
            if keep(in_cls, true) {
                w.faces.push((f, poly, false));
            }
            continue;
        }
        if keep(in_cls, true) {
            w.faces.push((f, cur.clone(), false));
        }
        if keep(Class::Outside, true) {
            let real = |w: &Work, v: u32| (v as usize) < nva || in_b(w.pos[v as usize]);
            w.emit_region(f, &outside, face_n[f], false, &real);
        }
    }

    // --- B の面 ---
    let a_cand: Vec<usize> = (0..nfa).filter(|&f| overlap(face_bb[f], bb, eps)).collect();
    let a_tris: Vec<[V3; 3]> = {
        let mut t = Vec::new();
        let mut tri = Vec::new();
        for f in 0..nfa {
            let pts = face_pts(f);
            tri.clear();
            triangulate(&pts, face_n[f], &mut tri);
            for x in &tri {
                t.push([pts[x[0]], pts[x[1]], pts[x[2]]]);
            }
        }
        t
    };
    let inside_a = Inside::new(a_tris);
    // A が閉じていなければ（平面など）中は無い: B の面はどこも A の外（Blender の Exact と同じ）
    let a_closed = {
        let mut cnt: HashMap<(u32, u32), u32> = HashMap::new();
        for f in 0..nfa {
            let r = c.face(f);
            for k in r.clone() {
                let nx = if k + 1 == r.end { r.start } else { k + 1 };
                *cnt.entry(ekey(c.corner_vert[k], c.corner_vert[nx])).or_insert(0) += 1;
            }
        }
        cnt.values().all(|&x| x == 2)
    };
    let mut edge_pid: HashMap<(u32, u32, usize), u32> = HashMap::new();
    let mut next_pid = np + nfa as u32;
    let flip_b = op == OP_DIFFERENCE;
    for g in nfa..c.nf() {
        let q = face_verts(g);
        let nq = face_n[g];
        let qpts = face_pts(g);
        let dq = dot(nq, qpts[0]);
        let qbb = face_bb[g];
        // 切る平面（と、その平面を作った A の面の範囲）、同じ平面の A の面
        let mut cuts: Vec<((V3, f32), u32, (V3, V3))> = Vec::new();
        let mut coplanar: Vec<usize> = Vec::new();
        for &f in &a_cand {
            if !overlap(face_bb[f], qbb, eps) {
                continue;
            }
            let pts = face_pts(f);
            let ds: Vec<f32> = pts.iter().map(|&p| dot(nq, p) - dq).collect();
            let above = ds.iter().filter(|&&x| x > eps).count();
            let below = ds.iter().filter(|&&x| x < -eps).count();
            let onp = ds.len() - above - below;
            if above == 0 && below == 0 {
                coplanar.push(f);
                // その面の辺で Q を区切る（辺を含み Q に垂直な平面）
                let fv = face_verts(f);
                for i in 0..fv.len() {
                    let (x, y) = (fv[i], fv[(i + 1) % fv.len()]);
                    let k = ekey(x, y);
                    let dir = sub(c.pos[k.1 as usize], c.pos[k.0 as usize]);
                    let en = normalize(cross(dir, nq));
                    if length(en) == 0.0 {
                        continue;
                    }
                    let pid = *edge_pid.entry((k.0, k.1, g)).or_insert_with(|| {
                        next_pid += 1;
                        next_pid
                    });
                    let ebb = bounds([c.pos[k.0 as usize], c.pos[k.1 as usize]].into_iter());
                    cuts.push(((en, dot(en, c.pos[k.0 as usize])), pid, ebb));
                }
                continue;
            }
            let straddle = (above > 0 && below > 0) || onp >= 2;
            if !straddle {
                continue;
            }
            // Q も A の面の平面をまたぐときだけ
            let nf_ = face_n[f];
            let df = dot(nf_, pts[0]);
            let qd: Vec<f32> = qpts.iter().map(|&p| dot(nf_, p) - df).collect();
            if !(qd.iter().any(|&x| x > eps) && qd.iter().any(|&x| x < -eps)) {
                continue;
            }
            cuts.push(((nf_, df), np + f as u32, face_bb[f]));
        }
        // 切る
        let mut pieces: Vec<Vec<u32>> = vec![q.clone()];
        for &(pl, pid, cbb) in &cuts {
            let mut out = Vec::with_capacity(pieces.len() + 2);
            for p in pieces {
                let pbb = bounds(p.iter().map(|&v| w.pos[v as usize]));
                if !overlap(pbb, cbb, eps) {
                    out.push(p);
                    continue;
                }
                match w.split(&p, pl, pid, g) {
                    None => out.push(p),
                    Some((fr, bk)) => {
                        if !fr.is_empty() {
                            out.push(fr);
                        }
                        if !bk.is_empty() {
                            out.push(bk);
                        }
                    }
                }
            }
            pieces = out;
        }
        // 切れ端ごとに A の中か外か
        let pl2 = Plane2::new(nq, qpts[0]);
        let cop2: Vec<(Vec<[f64; 2]>, bool)> = coplanar
            .iter()
            .map(|&f| (face_pts(f).iter().map(|&p| pl2.p(p)).collect(), dot(face_n[f], nq) > 0.0))
            .collect();
        let classify = |w: &Work, p: &[u32]| -> Class {
            let k = p.len() as f32;
            let cen = mul(p.iter().fold([0.0; 3], |s, &v| add(s, w.pos[v as usize])), 1.0 / k);
            let c2 = pl2.p(cen);
            for (poly, same) in &cop2 {
                if point_in_poly(c2, poly) {
                    return Class::Coplanar(*same);
                }
            }
            if a_closed && inside_a.contains(cen) { Class::Inside } else { Class::Outside }
        };
        if pieces.len() == 1 && pieces[0] == q {
            let cl = classify(&w, &q);
            if keep(cl, false) {
                w.faces.push((g, q, flip_b));
            }
            continue;
        }
        let kept: Vec<Vec<u32>> = pieces.into_iter().filter(|p| keep(classify(&w, p), false)).collect();
        if kept.is_empty() {
            continue;
        }
        // A の面の上に無い（ただ平面で切っただけの）頂点は捨てる
        let cand_pts: Vec<(Vec<V3>, V3)> = a_cand.iter().map(|&f| (face_pts(f), face_n[f])).collect();
        let real = |w: &Work, v: u32| -> bool {
            if (v as usize) >= nva && (v as usize) < c.nv() {
                return true; // B の元の頂点
            }
            let p = w.pos[v as usize];
            cand_pts.iter().any(|(pts, n)| {
                let d = dot(*n, sub(p, pts[0]));
                if d.abs() > eps * 4.0 {
                    return false;
                }
                let pl = Plane2::new(*n, pts[0]);
                let poly: Vec<[f64; 2]> = pts.iter().map(|&x| pl.p(x)).collect();
                let pp = pl.p(p);
                point_in_poly(pp, &poly) || {
                    // 辺の上
                    (0..poly.len()).any(|i| {
                        let (a2, b2) = (poly[i], poly[(i + 1) % poly.len()]);
                        let ab = [b2[0] - a2[0], b2[1] - a2[1]];
                        let l2 = ab[0] * ab[0] + ab[1] * ab[1];
                        if l2 == 0.0 {
                            return false;
                        }
                        let t = (((pp[0] - a2[0]) * ab[0] + (pp[1] - a2[1]) * ab[1]) / l2).clamp(0.0, 1.0);
                        let dx = pp[0] - (a2[0] + ab[0] * t);
                        let dy = pp[1] - (a2[1] + ab[1] * t);
                        (dx * dx + dy * dy).sqrt() <= (eps as f64) * 4.0
                    })
                }
            })
        };
        w.emit_region(g, &kept, nq, flip_b, &real);
    }

    let mut out = build_output(&c, &w, a.slots.clone());
    super::modifiers::remove_unused_verts(&mut out);
    // 別々に作った交線の頂点（A の側と B の側）を、近ければまとめる
    weld_close(&mut out, eps * 2.0);
    *a = out;
}

/// 作った面（w.faces）から結果のメッシュを作る。新しい角の UV・属性は元の面の中で平均値座標で補間する
fn build_output(c: &PolyMesh, w: &Work, slots: Option<Vec<u32>>) -> PolyMesh {
    let face_n: Vec<V3> = (0..c.nf()).map(|f| newell(c.face(f).map(|k| c.pos[c.corner_vert[k] as usize]))).collect();
    let nv0 = c.nv();
    let mut out = PolyMesh { pos: w.pos.clone(), slots, ..Default::default() };
    out.face_off.push(0);
    out.uv = c.uv.as_ref().map(|_| Vec::new());
    let mut pk = 0;
    out.attrs = c
        .attrs
        .iter()
        .map(|at| {
            let data = if at.domain == 0 {
                let mut d = at.data.clone();
                d.extend_from_slice(&w.pattr_new[pk]);
                pk += 1;
                d
            } else {
                Vec::new()
            };
            super::mesh::PAttr { data, ..at.clone() }
        })
        .collect();
    out.edge_crease = c.edge_crease.clone();
    out.sharp_edge = c.sharp_edge.clone();
    if !c.vert_crease.is_empty() {
        out.vert_crease = c.vert_crease.clone();
        out.vert_crease.resize(w.pos.len(), 0.0);
    }
    for (f, verts, flip) in &w.faces {
        let f = *f;
        let r = c.face(f);
        let src_pts = c.face(f).map(|k| c.pos[c.corner_vert[k] as usize]).collect::<Vec<V3>>();
        let mut verts = verts.clone();
        // 元の面と同じ頂点なら、元のコーナーをそのまま使う
        let same = verts.len() == r.len() && verts.iter().zip(r.clone()).all(|(&v, k)| v == c.corner_vert[k]);
        let mut corners: Vec<(Vec<f32>, Option<usize>)> = verts
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                if same {
                    (Vec::new(), Some(r.start + i))
                } else if let Some(k) = r.clone().find(|&k| c.corner_vert[k] == v) {
                    (Vec::new(), Some(k))
                } else {
                    (mvc(&src_pts, face_n[f], w.pos[v as usize]), None)
                }
            })
            .collect();
        if *flip {
            verts[1..].reverse();
            corners[1..].reverse();
        }
        // 新しい辺の折り目・シャープ（元の辺の上にある辺だけ受けつぐ）
        for i in 0..verts.len() {
            let (x, y) = (verts[i], verts[(i + 1) % verts.len()]);
            if (x as usize) < nv0 && (y as usize) < nv0 {
                continue;
            }
            if let Some(e) = w.common_edge(f, x, y) {
                if let Some(&cr) = c.edge_crease.get(&e) {
                    out.edge_crease.insert(ekey(x, y), cr);
                }
                if c.sharp_edge.contains(&e) {
                    out.sharp_edge.insert(ekey(x, y));
                }
            }
        }
        out.corner_vert.extend_from_slice(&verts);
        out.face_off.push(out.corner_vert.len() as u32);
        out.face_mat.push(c.face_mat[f]);
        out.face_smooth.push(c.face_smooth[f]);
        let interp = |src: &dyn Fn(usize) -> [f32; 4], cw: &(Vec<f32>, Option<usize>)| -> [f32; 4] {
            match cw.1 {
                Some(k) => src(k),
                None => {
                    let mut s = [0.0f32; 4];
                    for (i, k) in r.clone().enumerate() {
                        let x = src(k);
                        if x[3].to_bits() == ATTR_MISSING[3].to_bits() {
                            return ATTR_MISSING;
                        }
                        for j in 0..4 {
                            s[j] += x[j] * cw.0[i];
                        }
                    }
                    s
                }
            }
        };
        if let (Some(dst), Some(src)) = (out.uv.as_mut(), c.uv.as_ref()) {
            for cw in &corners {
                let x = interp(&|k| [src[k][0], src[k][1], 0.0, 0.0], cw);
                dst.push([x[0], x[1]]);
            }
        }
        for (at, src) in out.attrs.iter_mut().zip(c.attrs.iter()) {
            match at.domain {
                2 => at.data.push(src.data[f]),
                3 => {
                    for cw in &corners {
                        at.data.push(interp(&|k| src.data[k], cw));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// 距離 dist 以内の頂点を、番号の小さい方にまとめる
fn weld_close(pm: &mut PolyMesh, dist: f32) {
    let n = pm.nv();
    let cell = dist.max(1e-12);
    let key = |p: V3| ((p[0] / cell).floor() as i64, (p[1] / cell).floor() as i64, (p[2] / cell).floor() as i64);
    let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
    let mut map: Vec<u32> = (0..n as u32).collect();
    let mut any = false;
    for i in 0..n {
        let k = key(pm.pos[i]);
        let mut found = None;
        'o: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                        for &j in list {
                            let d = sub(pm.pos[i], pm.pos[j as usize]);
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
            Some(j) => {
                map[i] = j;
                any = true;
            }
            None => grid.entry(k).or_default().push(i as u32),
        }
    }
    if any {
        pm.merge_verts(&map);
    }
}
