//! 適応的な細分化（段階 26）のパッチ: 細分化する前の面（ptex の面）の中の任意の (u, v) で、
//! Catmull-Clark の極限曲面（またはシンプルの双一次の面）の位置・微分・UV を求める。
//!
//! Cycles は OpenSubdiv のパッチの表（段 3 まで特異点を切り離し、残りは Gregory のパッチで近似）で評価する。
//! ここでは同じ考え方で、規則的な面（1-ring が格子になっている四角形）は双三次の一様 B スプライン
//! （OpenSubdiv の規則的なパッチと同じ式。境界・無限に鋭い辺は外側の点を鏡に映した点で補う）で、
//! そうでない面はその面のまわりだけを取り出して 1 段細分化し、4 つの子の面で同じことを繰り返す。
//! 特異点（辺が 4 本でない頂点）のまわりは段 POS_DEPTH まで細分化して、その先は双一次で近似する
//! （Gregory のパッチの近似とはわずかに違うが、どちらも極限曲面にとても近い）。
//!
//! ptex の面の向き: 四角形は (0,0) がコーナー 0、(1,0) がコーナー 1、(1,1) がコーナー 2、(0,1) がコーナー 3。
//! n 角形はコーナーごとの四角形で、(0,0) がコーナー、(1,0) が次のコーナーとの辺の中点、(1,1) が面の中心、
//! (0,1) が前のコーナーとの辺の中点（Cycles・OpenSubdiv と同じ）。

use super::mesh::PolyMesh;
use super::subdiv::{self, FvarMode, INF, Level, Opts};
use super::*;

pub type V2 = [f32; 2];

/// 位置: 規則的でない面を細分化する段の上限（ここで双一次にする）
const POS_DEPTH: u32 = 8;
/// UV: 規則的でない面（UV の継ぎ目・境界）を細分化する段の上限
const UV_DEPTH: u32 = 6;

enum PosPatch {
    /// 4×4 の制御点（行が v、列が u）
    Bspline(Box<[V3; 16]>),
    /// 角の 4 点（コーナーの順）
    Bilinear([V3; 4]),
}

enum UvPatch {
    None,
    Bspline(Box<[V2; 16]>),
    Bilinear([V2; 4]),
}

enum Node {
    Leaf {
        p: PosPatch,
        uv: UvPatch,
    },
    /// 子の面（コーナーの順）
    Split([u32; 4]),
}

/// 1 つのメッシュのパッチ
pub struct Patches {
    nodes: Vec<Node>,
    /// ptex の面 → 根の節
    roots: Vec<u32>,
    /// 面 → 最初の ptex の面
    pub ptex_offset: Vec<u32>,
    /// ptex の面が n 角形を分けたものか
    pub from_ngon: Vec<bool>,
    /// ptex の面 → (元の面, コーナー)
    pub ptex_face: Vec<(u32, u32)>,
    /// UV をなめらかに補間した（false ならコーナーの値を線形に補間する）
    pub smooth_uv: bool,
    /// シンプル（双一次）のパッチ
    pub linear: bool,
}

/// 評価の結果
pub struct Eval {
    pub p: V3,
    pub dpdu: V3,
    pub dpdv: V3,
    pub uv: Option<V2>,
}

impl Patches {
    /// Catmull-Clark（catmull = true）またはシンプル（双一次）のパッチを作る
    pub fn build(pm: &PolyMesh, o: &Opts, catmull: bool) -> Patches {
        let nf = pm.nf();
        let mut ptex_offset = Vec::with_capacity(nf + 1);
        let mut from_ngon = Vec::new();
        let mut ptex_face = Vec::new();
        let mut n = 0u32;
        for f in 0..nf {
            ptex_offset.push(n);
            let k = pm.face(f).len();
            if k == 4 {
                from_ngon.push(false);
                ptex_face.push((f as u32, 0));
                n += 1;
            } else {
                for c in 0..k {
                    from_ngon.push(true);
                    ptex_face.push((f as u32, c as u32));
                }
                n += k as u32;
            }
        }
        ptex_offset.push(n);
        let smooth_uv = catmull && pm.uv.is_some() && o.fvar != FvarMode::All;
        let mut b = Builder { o, nodes: Vec::new(), want_uv: smooth_uv };
        let mut roots = Vec::with_capacity(n as usize);
        if !catmull {
            // シンプル: n 角形は中心と辺の中点で四角形に分ける（mesh_subdivision.cpp の LinearQuadPatch）
            for f in 0..nf {
                let r = pm.face(f);
                let k = r.len();
                let p = |i: usize| pm.pos[pm.corner_vert[r.start + i % k] as usize];
                if k == 4 {
                    roots.push(b.leaf(PosPatch::Bilinear([p(0), p(1), p(2), p(3)]), UvPatch::None));
                } else {
                    let mut c = [0.0f32; 3];
                    for i in 0..k {
                        c = add(c, p(i));
                    }
                    let c = mul(c, 1.0 / k as f32);
                    for i in 0..k {
                        let (v0, v1, v3) = (p(i), p(i + 1), p(i + k - 1));
                        let h = [v0, mul(add(v0, v1), 0.5), c, mul(add(v3, v0), 0.5)];
                        roots.push(b.leaf(PosPatch::Bilinear(h), UvPatch::None));
                    }
                }
            }
        } else {
            let lv = subdiv::base_level(pm, o);
            let topo = Topo::new(&lv);
            // 面ごとに独立なので並列に作り、あとで節の番号をずらしてつなぐ
            use rayon::prelude::*;
            let parts: Vec<(Vec<Node>, Vec<u32>)> = (0..nf)
                .into_par_iter()
                .map(|f| {
                    let mut b = Builder { o, nodes: Vec::new(), want_uv: smooth_uv };
                    let mut rs = Vec::new();
                    if pm.face(f).len() == 4 {
                        rs.push(b.node(&lv, &topo, f, 0));
                    } else {
                        let (sub, lf) = extract(&lv, &topo, f);
                        let rl = subdiv::refine(&sub, o);
                        let rt = Topo::new(&rl);
                        let first = children_of(&rl, lf);
                        for c in 0..pm.face(f).len() {
                            rs.push(b.node(&rl, &rt, first + c, 1));
                        }
                    }
                    (b.nodes, rs)
                })
                .collect();
            for (nodes, rs) in parts {
                let off = b.nodes.len() as u32;
                b.nodes.extend(nodes.into_iter().map(|nd| match nd {
                    Node::Split(ch) => Node::Split(ch.map(|c| c + off)),
                    leaf => leaf,
                }));
                roots.extend(rs.iter().map(|&r| r + off));
            }
        }
        Patches { nodes: b.nodes, roots, ptex_offset, from_ngon, ptex_face, smooth_uv, linear: !catmull }
    }

    pub fn num_ptex(&self) -> usize {
        self.roots.len()
    }
    pub fn num_nodes(&self) -> usize {
        self.nodes.len()
    }

    /// ptex の面 ptex の (u, v) で評価する
    pub fn eval(&self, ptex: usize, u: f32, v: f32) -> Eval {
        let mut node = self.roots[ptex] as usize;
        let (mut s, mut t) = (u, v);
        // j = d(s, t) / d(u, v)（行が s・t、列が u・v）
        let mut j = [[1.0f32, 0.0], [0.0, 1.0]];
        loop {
            match &self.nodes[node] {
                Node::Split(ch) => {
                    let (hs, ht) = (s >= 0.5, t >= 0.5);
                    let (q, m): (usize, [[f32; 2]; 2]) = match (hs, ht) {
                        (false, false) => {
                            (s, t) = (2.0 * s, 2.0 * t);
                            (0, [[2.0, 0.0], [0.0, 2.0]])
                        }
                        (true, false) => {
                            (s, t) = (2.0 * t, 2.0 - 2.0 * s);
                            (1, [[0.0, 2.0], [-2.0, 0.0]])
                        }
                        (true, true) => {
                            (s, t) = (2.0 - 2.0 * s, 2.0 - 2.0 * t);
                            (2, [[-2.0, 0.0], [0.0, -2.0]])
                        }
                        (false, true) => {
                            (s, t) = (2.0 - 2.0 * t, 2.0 * s);
                            (3, [[0.0, -2.0], [2.0, 0.0]])
                        }
                    };
                    j = [
                        [m[0][0] * j[0][0] + m[0][1] * j[1][0], m[0][0] * j[0][1] + m[0][1] * j[1][1]],
                        [m[1][0] * j[0][0] + m[1][1] * j[1][0], m[1][0] * j[0][1] + m[1][1] * j[1][1]],
                    ];
                    node = ch[q] as usize;
                }
                Node::Leaf { p, uv } => {
                    let (pos, ds, dt) = match p {
                        PosPatch::Bspline(g) => bspline(g, s, t),
                        PosPatch::Bilinear(c) => bilinear(c, s, t),
                    };
                    let dpdu = add(mul(ds, j[0][0]), mul(dt, j[1][0]));
                    let dpdv = add(mul(ds, j[0][1]), mul(dt, j[1][1]));
                    let uv = match uv {
                        UvPatch::None => None,
                        UvPatch::Bspline(g) => Some(bspline2(g, s, t)),
                        UvPatch::Bilinear(c) => {
                            let w = [(1.0 - s) * (1.0 - t), s * (1.0 - t), s * t, (1.0 - s) * t];
                            Some([
                                w[0] * c[0][0] + w[1] * c[1][0] + w[2] * c[2][0] + w[3] * c[3][0],
                                w[0] * c[0][1] + w[1] * c[1][1] + w[2] * c[2][1] + w[3] * c[3][1],
                            ])
                        }
                    };
                    return Eval { p: pos, dpdu, dpdv, uv };
                }
            }
        }
    }
}

/// 一様な三次 B スプラインの基底と微分
fn basis(t: f32) -> ([f32; 4], [f32; 4]) {
    let t2 = t * t;
    let t3 = t2 * t;
    let s = 1.0 - t;
    (
        [s * s * s / 6.0, (3.0 * t3 - 6.0 * t2 + 4.0) / 6.0, (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) / 6.0, t3 / 6.0],
        [-0.5 * s * s, 1.5 * t2 - 2.0 * t, -1.5 * t2 + t + 0.5, 0.5 * t2],
    )
}

fn bspline(g: &[V3; 16], s: f32, t: f32) -> (V3, V3, V3) {
    let (bu, du) = basis(s);
    let (bv, dv) = basis(t);
    let (mut p, mut ps, mut pt) = ([0.0f32; 3], [0.0f32; 3], [0.0f32; 3]);
    for r in 0..4 {
        for c in 0..4 {
            let q = g[r * 4 + c];
            p = add(p, mul(q, bv[r] * bu[c]));
            ps = add(ps, mul(q, bv[r] * du[c]));
            pt = add(pt, mul(q, dv[r] * bu[c]));
        }
    }
    (p, ps, pt)
}

fn bspline2(g: &[V2; 16], s: f32, t: f32) -> V2 {
    let (bu, _) = basis(s);
    let (bv, _) = basis(t);
    let mut p = [0.0f32; 2];
    for r in 0..4 {
        for c in 0..4 {
            let w = bv[r] * bu[c];
            p[0] += g[r * 4 + c][0] * w;
            p[1] += g[r * 4 + c][1] * w;
        }
    }
    p
}

fn bilinear(c: &[V3; 4], s: f32, t: f32) -> (V3, V3, V3) {
    let w = [(1.0 - s) * (1.0 - t), s * (1.0 - t), s * t, (1.0 - s) * t];
    let p = add(add(mul(c[0], w[0]), mul(c[1], w[1])), add(mul(c[2], w[2]), mul(c[3], w[3])));
    let ds = add(mul(sub(c[1], c[0]), 1.0 - t), mul(sub(c[2], c[3]), t));
    let dt = add(mul(sub(c[3], c[0]), 1.0 - s), mul(sub(c[2], c[1]), s));
    (p, ds, dt)
}

/// 段の隣接関係（辺 → 面、頂点 → コーナー）
struct Topo {
    adj: subdiv::Adj,
    /// 辺 → その辺を持つコーナー（CSR）
    ec_off: Vec<u32>,
    ec: Vec<u32>,
}

impl Topo {
    fn new(lv: &Level) -> Topo {
        let adj = lv.adj();
        let ne = lv.edges.len();
        let mut ec_off = vec![0u32; ne + 1];
        for &e in &lv.ce {
            ec_off[e as usize + 1] += 1;
        }
        for i in 0..ne {
            ec_off[i + 1] += ec_off[i];
        }
        let mut fill = ec_off.clone();
        let mut ec = vec![0u32; lv.ce.len()];
        for (c, &e) in lv.ce.iter().enumerate() {
            ec[fill[e as usize] as usize] = c as u32;
            fill[e as usize] += 1;
        }
        Topo { adj, ec_off, ec }
    }
    fn edge_corners(&self, e: usize) -> &[u32] {
        &self.ec[self.ec_off[e] as usize..self.ec_off[e + 1] as usize]
    }
    fn vert_corners(&self, v: usize) -> &[u32] {
        &self.adj.vc[self.adj.vc_off[v] as usize..self.adj.vc_off[v + 1] as usize]
    }
    fn vert_edges(&self, v: usize) -> &[u32] {
        &self.adj.ve[self.adj.ve_off[v] as usize..self.adj.ve_off[v + 1] as usize]
    }
}

/// 子の面のうち、局所の面 lf の最初の子
fn children_of(rl: &Level, lf: usize) -> usize {
    rl.face_src.iter().position(|&s| s as usize == lf).expect("子の面がない")
}

/// 面 f のまわり（頂点を共有する面の、さらに頂点を共有する面まで）を取り出した小さな段。
/// 面の元の番号は face_src に入れる（局所の番号）。戻り値の 2 つ目は f の局所の番号
fn extract(lv: &Level, t: &Topo, f: usize) -> (Level, usize) {
    let mut faces: Vec<usize> = vec![f];
    let mut seen: HashSet<usize> = HashSet::from([f]);
    for _ in 0..2 {
        let cur = faces.clone();
        for &g in &cur {
            for c in lv.face(g) {
                for &c2 in t.vert_corners(lv.cv[c] as usize) {
                    let h = t.adj.corner_face[c2 as usize] as usize;
                    if seen.insert(h) {
                        faces.push(h);
                    }
                }
            }
        }
    }
    let mut vmap: HashMap<u32, u32> = HashMap::new();
    let mut emap: HashMap<u32, u32> = HashMap::new();
    let mut fmap: HashMap<u32, u32> = HashMap::new();
    let mut out = Level { face_off: vec![0], ..Default::default() };
    for (i, &g) in faces.iter().enumerate() {
        for c in lv.face(g) {
            let v = lv.cv[c];
            let nv = *vmap.entry(v).or_insert_with(|| {
                out.pos.push(lv.pos[v as usize]);
                out.vsharp.push(lv.vsharp[v as usize]);
                (out.pos.len() - 1) as u32
            });
            out.cv.push(nv);
            let e = lv.ce[c];
            let ne = *emap.entry(e).or_insert_with(|| {
                out.edges.push([0, 0]);
                out.esharp.push(lv.esharp[e as usize]);
                out.esharp_flag.push(lv.esharp_flag[e as usize]);
                (out.edges.len() - 1) as u32
            });
            out.ce.push(ne);
            if !lv.fv.is_empty() {
                let id = lv.fv[c];
                let nid = *fmap.entry(id).or_insert_with(|| {
                    out.fval.push(lv.fval[id as usize]);
                    (out.fval.len() - 1) as u32
                });
                out.fv.push(nid);
            }
        }
        out.face_off.push(out.cv.len() as u32);
        out.face_src.push(i as u32);
    }
    // 辺の両端（元の辺の頂点を局所の番号に）
    for (&e, &ne) in &emap {
        let [a, b] = lv.edges[e as usize];
        out.edges[ne as usize] = [vmap[&a], vmap[&b]];
    }
    (out, 0)
}

struct Builder<'a> {
    o: &'a Opts,
    nodes: Vec<Node>,
    want_uv: bool,
}

impl Builder<'_> {
    fn leaf(&mut self, p: PosPatch, uv: UvPatch) -> u32 {
        self.nodes.push(Node::Leaf { p, uv });
        (self.nodes.len() - 1) as u32
    }

    /// 段 lv の四角形 f の節を作る
    fn node(&mut self, lv: &Level, t: &Topo, f: usize, depth: u32) -> u32 {
        let pos = grid(lv, t, f, self.o, false);
        let uv_grid = if self.want_uv && !lv.fv.is_empty() { grid(lv, t, f, self.o, true) } else { None };
        let pos_done = pos.is_some() || depth >= POS_DEPTH;
        let uv_done = !self.want_uv || uv_grid.is_some() || depth >= UV_DEPTH;
        if pos_done && uv_done {
            let r = lv.face(f);
            let p = match pos {
                Some(g) => PosPatch::Bspline(Box::new(g.map(|q| [q[0], q[1], q[2]]))),
                None => {
                    let c: Vec<V3> = r.clone().map(|c| lv.pos[lv.cv[c] as usize]).collect();
                    PosPatch::Bilinear([c[0], c[1], c[2], c[3]])
                }
            };
            let uv = if !self.want_uv || lv.fv.is_empty() {
                UvPatch::None
            } else {
                match uv_grid {
                    Some(g) => UvPatch::Bspline(Box::new(g.map(|q| [q[0], q[1]]))),
                    None => {
                        let c: Vec<V2> = r
                            .map(|c| {
                                let q = lv.fval[lv.fv[c] as usize];
                                [q[0], q[1]]
                            })
                            .collect();
                        UvPatch::Bilinear([c[0], c[1], c[2], c[3]])
                    }
                }
            };
            return self.leaf(p, uv);
        }
        // まわりを取り出して 1 段細分化し、4 つの子で繰り返す
        let idx = self.nodes.len();
        self.nodes.push(Node::Split([0; 4]));
        let (sub, lf) = {
            let (mut s, _) = extract(lv, t, f);
            // extract は f を局所の 0 番に置く
            s.face_src = (0..s.nf() as u32).collect();
            (s, 0usize)
        };
        let rl = subdiv::refine(&sub, self.o);
        let rt = Topo::new(&rl);
        let first = children_of(&rl, lf);
        let mut ch = [0u32; 4];
        for (i, c) in ch.iter_mut().enumerate() {
            *c = self.node(&rl, &rt, first + i, depth + 1);
        }
        self.nodes[idx] = Node::Split(ch);
        idx as u32
    }
}

/// 面 f が規則的なら、4×4 の制御点（行が v、列が u）を返す。uv なら UV の値で（UV の継ぎ目も見る）
fn grid(lv: &Level, t: &Topo, f: usize, o: &Opts, uv: bool) -> Option<[V3; 16]> {
    let r = lv.face(f);
    if r.len() != 4 {
        return None;
    }
    let cs: [usize; 4] = [r.start, r.start + 1, r.start + 2, r.start + 3];
    let vs = cs.map(|c| lv.cv[c] as usize);
    let es = cs.map(|c| lv.ce[c] as usize);
    let nf_of = |e: usize| t.edge_corners(e).len();
    // 切れている辺: 境界と無限に鋭い辺（OpenSubdiv の useInfSharpPatch と同じく境界として扱う）
    let cut = |e: usize| nf_of(e) == 1 || lv.esharp[e] >= INF;
    let face_of = |c: u32| t.adj.corner_face[c as usize] as usize;
    // 辺 e の向こうの面（g でないほう）
    let across = |e: usize, g: usize| -> Option<usize> { t.edge_corners(e).iter().map(|&c| face_of(c)).find(|&h| h != g) };
    // 頂点ごとに、f を含む扇（切れていない辺を渡ってたどれる面）の大きさを調べる
    let mut sector = [0usize; 4];
    for i in 0..4 {
        let v = vs[i];
        let ves = t.vert_edges(v);
        if ves.iter().any(|&e| nf_of(e as usize) > 2 || nf_of(e as usize) == 0) {
            return None;
        }
        let vsh = subdiv::vertex_sharpness(lv, &t.adj, v, o);
        if vsh > 0.0 && vsh < INF {
            return None;
        }
        let mut n_cut = 0;
        for &e in ves {
            let e = e as usize;
            if cut(e) {
                n_cut += 1;
            } else if lv.esharp[e] > 0.0 {
                return None; // 半端な鋭さ
            }
        }
        let mut fan: Vec<usize> = vec![f];
        let mut stack = vec![f];
        while let Some(g) = stack.pop() {
            let rg = lv.face(g);
            for c in rg.clone() {
                let nx = if c + 1 == rg.end { rg.start } else { c + 1 };
                let touches = lv.cv[c] as usize == v || lv.cv[nx] as usize == v;
                let e = lv.ce[c] as usize;
                if touches
                    && !cut(e)
                    && let Some(h) = across(e, g).filter(|h| !fan.contains(h))
                {
                    fan.push(h);
                    stack.push(h);
                }
            }
        }
        let ok = if vsh >= INF || n_cut > 2 {
            fan.len() == 1
        } else if n_cut == 2 {
            fan.len() == 2
        } else if n_cut == 0 {
            fan.len() == 4 && ves.len() == 4
        } else {
            false
        };
        if !ok || fan.iter().any(|&g| lv.face(g).len() != 4) {
            return None;
        }
        sector[i] = fan.len();
    }
    // 格子の場所 → 頂点
    let mut slot: [Option<usize>; 16] = [None; 16];
    let inner = [5usize, 6, 10, 9];
    for i in 0..4 {
        slot[inner[i]] = Some(vs[i]);
    }
    // 面 g の中で、頂点 a の隣（b でないほう）の頂点
    let other_nb = |g: usize, a: usize, b: usize| -> usize {
        let rg = lv.face(g);
        let k = rg.len();
        let ia = rg.clone().position(|c| lv.cv[c] as usize == a).unwrap();
        let n1 = lv.cv[rg.start + (ia + 1) % k] as usize;
        let n2 = lv.cv[rg.start + (ia + k - 1) % k] as usize;
        if n1 == b { n2 } else { n1 }
    };
    // 辺 i（vs[i] → vs[i+1]）の外側の 2 点。辺 0: 下（行 0）, 辺 1: 右（列 3）, 辺 2: 上（行 3）, 辺 3: 左（列 0）
    let outer: [[usize; 2]; 4] = [[1, 2], [7, 11], [14, 13], [8, 4]];
    let mut phantom = [false; 4];
    let mut block: Vec<usize> = vec![f];
    let mut nb_face: [Option<usize>; 4] = [None; 4];
    for i in 0..4 {
        let (a, b) = (vs[i], vs[(i + 1) % 4]);
        if cut(es[i]) {
            phantom[i] = true;
            continue;
        }
        let g = across(es[i], f)?;
        nb_face[i] = Some(g);
        block.push(g);
        slot[outer[i][0]] = Some(other_nb(g, a, b));
        slot[outer[i][1]] = Some(other_nb(g, b, a));
    }
    // 角: 扇が 4 面の頂点は、対角の面の向かいの頂点
    let corner_idx = [0usize, 3, 15, 12];
    for i in 0..4 {
        if sector[i] != 4 {
            continue;
        }
        let v = vs[i];
        let (gn, gp) = (nb_face[i], nb_face[(i + 3) % 4]);
        let diag = t.vert_corners(v).iter().map(|&c| face_of(c)).find(|&h| h != f && Some(h) != gn && Some(h) != gp)?;
        let rd = lv.face(diag);
        let iv = rd.clone().position(|c| lv.cv[c] as usize == v).unwrap();
        slot[corner_idx[i]] = Some(lv.cv[rd.start + (iv + 2) % 4] as usize);
        block.push(diag);
    }
    let mut vals: [Option<V3>; 16] = [None; 16];
    if uv {
        if phantom.iter().any(|&p| p) && o.fvar != FvarMode::None {
            // UV の境界は線形などの規則なので B スプラインにならない
            return None;
        }
        // まとまりの面の中で、同じ頂点の UV の番号がそろっている（継ぎ目がない）
        let mut id_of: HashMap<usize, u32> = HashMap::new();
        for &g in &block {
            for c in lv.face(g) {
                let v = lv.cv[c] as usize;
                match id_of.insert(v, lv.fv[c]) {
                    Some(old) if old != lv.fv[c] => return None,
                    _ => {}
                }
            }
        }
        for k in 0..16 {
            if let Some(v) = slot[k] {
                vals[k] = Some(lv.fval[*id_of.get(&v)? as usize]);
            }
        }
    } else {
        for k in 0..16 {
            vals[k] = slot[k].map(|v| lv.pos[v]);
        }
    }
    // 足りない点を鏡に映して補う
    let mut g = [[0.0f32; 3]; 16];
    for k in 0..16 {
        if let Some(v) = vals[k] {
            g[k] = v;
        }
    }
    let have = |k: usize| vals[k].is_some();
    let mirror = |a: V3, b: V3| sub(mul(a, 2.0), b);
    for c in 1..=2 {
        if !have(c) {
            g[c] = mirror(g[4 + c], g[8 + c]);
        }
        if !have(12 + c) {
            g[12 + c] = mirror(g[8 + c], g[4 + c]);
        }
    }
    for r in 1..=2 {
        if !have(r * 4) {
            g[r * 4] = mirror(g[r * 4 + 1], g[r * 4 + 2]);
        }
        if !have(r * 4 + 3) {
            g[r * 4 + 3] = mirror(g[r * 4 + 2], g[r * 4 + 1]);
        }
    }
    // 角: 切れている辺をはさんで映す。(場所, 上下の辺, 左右の辺)
    for &(k, side_v, side_u) in &[(0usize, 0usize, 3usize), (3, 0, 1), (15, 2, 1), (12, 2, 3)] {
        if have(k) {
            continue;
        }
        let (r, c) = (k / 4, k % 4);
        let (rn, rf) = if r == 0 { (1, 2) } else { (2, 1) };
        let (cn, cf) = if c == 0 { (1, 2) } else { (2, 1) };
        g[k] = if phantom[side_v] {
            mirror(g[rn * 4 + c], g[rf * 4 + c])
        } else if phantom[side_u] {
            mirror(g[r * 4 + cn], g[r * 4 + cf])
        } else {
            return None;
        };
    }
    Some(g)
}
