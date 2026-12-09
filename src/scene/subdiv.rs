//! サブディビジョンサーフェス（Catmull-Clark）。Blender は OpenSubdiv を使うので、その規則に合わせる:
//! - 一様に細分化（Catmark の面・辺・頂点の規則）。折り目（crease）は鋭さ = 10 × crease² で、
//!   1 段ごとに 1 ずつ減らす（OpenSubdiv の CREASE_UNIFORM）。鋭さが 1 未満から 0 に変わる段では
//!   前後の規則を鋭さで混ぜる（fractional weight）
//! - 境界: 境界の辺は無限に鋭い。「Keep Corners」では 1 面だけの境界頂点を角にする
//! - UV は面ごとの値（face-varying）として同じ規則で細分化し、境界の扱いは「UV Smooth」に従う
//! - 「Use Limit Surface」（既定でオン）なら、最後に頂点を極限曲面の上に移す（極限のマスク）
//! - ほかの属性は細分化前の面の中で線形に補間する（Blender と同じ）

use super::mesh::{ekey, PAttr, PolyMesh};
use super::*;

/// OpenSubdiv の「無限に鋭い」
pub(super) const INF: f32 = 10.0;

const FLAG_USE_CREASE: i32 = 1 << 4;
const FLAG_RECURSIVE: i32 = 1 << 6; // 立っていれば極限曲面を使わない
const FLAG_ADAPTIVE: i32 = 1 << 7; // 適応的な細分化（Cycles。一番最後のモディファイアのときだけ）

impl Adaptive {
    pub fn new(s: &super::AdaptiveSpec) -> Adaptive {
        let fvar = match s.uv_smooth {
            0 => FvarMode::All,
            1 => FvarMode::CornersOnly,
            2 | 3 => FvarMode::CornersPlus1,
            4 => FvarMode::Boundaries,
            _ => FvarMode::None,
        };
        Adaptive {
            catmull: s.catmull,
            opts: Opts {
                simple: false,
                bilinear: false,
                corners: s.boundary_smooth == 1,
                fvar,
                limit: true,
                creases: s.use_creases,
                quality: 3,
                linear_crease: true,
            },
            pixel: s.pixel,
            size: s.size,
        }
    }
}

/// 適応的な細分化（段階 26）の設定
#[derive(Clone)]
pub struct Adaptive {
    /// Catmull-Clark（false ならシンプル = 双一次）
    pub catmull: bool,
    pub opts: Opts,
    /// 画素で測る（false なら物体の長さで測る）
    pub pixel: bool,
    /// 画素の大きさ（Pixel Size）または辺の長さ（Object Edge Length）
    pub size: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Rule {
    Smooth,
    Crease,
    Corner,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum FvarMode {
    /// すべて線形（UV Smooth = None）
    All,
    CornersOnly,
    CornersPlus1,
    Boundaries,
    /// 境界もなめらか（UV Smooth = All）
    None,
}

pub fn apply<'a>(_ld: &mut Loader<'a>, md: &View<'a>, pm: &mut PolyMesh, _name: &str, last: bool) -> bool {
    let flags = md.i32_or("flags", FLAG_USE_CREASE);
    if last && flags & FLAG_ADAPTIVE != 0 && pm.nf() > 0 {
        // Cycles は細分化する前のメッシュを受け取り、自分で三角形に分ける（blender/util.h・mesh.cpp）
        let pixel = md.i32_or("adaptive_space", 0) == 0;
        pm.adaptive = Some(Adaptive::new(&super::AdaptiveSpec {
            catmull: md.i32_or("subdivType", 0) == 0,
            uv_smooth: md.i32_or("uv_smooth", 4),
            boundary_smooth: md.i32_or("boundary_smooth", 0),
            use_creases: flags & FLAG_USE_CREASE != 0,
            pixel,
            size: if pixel { md.f32_or("adaptive_pixel_size", 1.0) } else { md.f32_or("adaptive_object_edge_length", 0.01) },
        }));
        return true;
    }
    let levels = md.i32_or("renderLevels", 2).max(0);
    if levels == 0 || pm.nf() == 0 {
        return true;
    }
    // Simple: Blender は元の辺と頂点をすべて無限に鋭くした Catmull-Clark で代用する
    // （BUGGY_SIMPLE_SCHEME_WORKAROUND）。細分化でできた面の内側の辺はなめらかなので、
    // 極限曲面を使うと面の内側がわずかにふくらむ。極限曲面を使わないときは段 1 の一様な細分化を
    // 線形にたどるので、すべて線形（双一次）になる
    let simple = md.i32_or("subdivType", 0) == 1;
    let limit = flags & FLAG_RECURSIVE == 0;
    let fvar = match md.i32_or("uv_smooth", 4) {
        0 => FvarMode::All,
        1 => FvarMode::CornersOnly,
        2 | 3 => FvarMode::CornersPlus1,
        4 => FvarMode::Boundaries,
        _ => FvarMode::None,
    };
    let opts = Opts {
        simple,
        bilinear: simple && !limit,
        corners: md.i32_or("boundary_smooth", 0) == 1,
        fvar: if simple && !limit { FvarMode::All } else { fvar },
        limit,
        creases: flags & FLAG_USE_CREASE != 0,
        quality: if simple { 1 } else { md.i32_or("quality", 3).clamp(1, 10) as u32 },
        linear_crease: false,
    };
    // Blender のレンダーの段数の上限は 11
    subdivide(pm, levels.min(11) as u32, &opts);
    true
}

#[derive(Clone)]
pub struct Opts {
    pub simple: bool,
    /// 細分化でできた辺と頂点も無限に鋭くする（すべて線形）
    pub bilinear: bool,
    /// 境界の 1 面だけの頂点を角にする（Keep Corners）
    pub corners: bool,
    pub(super) fvar: FvarMode,
    pub limit: bool,
    pub creases: bool,
    /// OpenSubdiv で適応的に細分化する段（Blender の「Quality」）
    pub quality: u32,
    /// 折り目の鋭さを Cycles の適応的な細分化と同じく 10 × crease にする（Blender の細分化は 10 × crease²）
    pub linear_crease: bool,
}

/// 細分化の 1 段ぶんのメッシュ
#[derive(Default)]
pub(super) struct Level {
    pub pos: Vec<V3>,
    pub face_off: Vec<u32>,
    /// コーナー → 頂点
    pub cv: Vec<u32>,
    /// コーナー → そのコーナーから次のコーナーへの辺
    pub ce: Vec<u32>,
    pub edges: Vec<[u32; 2]>,
    pub esharp: Vec<f32>,
    pub vsharp: Vec<f32>,
    /// コーナー → UV の値の番号、値
    pub fv: Vec<u32>,
    pub fval: Vec<V3>,
    /// 線形に補間する属性（点・コーナー）
    pub pattrs: Vec<Vec<[f32; 4]>>,
    pub cattrs: Vec<Vec<[f32; 4]>>,
    /// 面 → 元の面
    pub face_src: Vec<u32>,
    /// シャープ辺（法線用）
    pub esharp_flag: Vec<bool>,
}

/// 段ごとの隣接関係
pub(super) struct Adj {
    pub corner_face: Vec<u32>,
    pub edge_nf: Vec<u32>,
    /// 頂点 → 辺（CSR）
    pub ve_off: Vec<u32>,
    pub ve: Vec<u32>,
    /// 頂点 → コーナー（CSR）
    pub vc_off: Vec<u32>,
    pub vc: Vec<u32>,
}

impl Level {
    pub fn nf(&self) -> usize {
        self.face_off.len() - 1
    }
    pub fn face(&self, f: usize) -> std::ops::Range<usize> {
        self.face_off[f] as usize..self.face_off[f + 1] as usize
    }
    fn next(&self, f: usize, c: usize) -> usize {
        if c + 1 == self.face_off[f + 1] as usize { self.face_off[f] as usize } else { c + 1 }
    }
    fn prev(&self, f: usize, c: usize) -> usize {
        if c == self.face_off[f] as usize { self.face_off[f + 1] as usize - 1 } else { c - 1 }
    }

    pub fn adj(&self) -> Adj {
        let nv = self.pos.len();
        let nc = self.cv.len();
        let mut corner_face = vec![0u32; nc];
        for f in 0..self.nf() {
            for c in self.face(f) {
                corner_face[c] = f as u32;
            }
        }
        let mut edge_nf = vec![0u32; self.edges.len()];
        for &e in &self.ce {
            edge_nf[e as usize] += 1;
        }
        let csr = |items: &mut dyn Iterator<Item = (u32, u32)>, n: usize| -> (Vec<u32>, Vec<u32>) {
            let list: Vec<(u32, u32)> = items.collect();
            let mut off = vec![0u32; n + 1];
            for &(k, _) in &list {
                off[k as usize + 1] += 1;
            }
            for i in 0..n {
                off[i + 1] += off[i];
            }
            let mut fill = off.clone();
            let mut out = vec![0u32; list.len()];
            for &(k, v) in &list {
                out[fill[k as usize] as usize] = v;
                fill[k as usize] += 1;
            }
            (off, out)
        };
        let (ve_off, ve) = csr(&mut self.edges.iter().enumerate().flat_map(|(i, e)| [(e[0], i as u32), (e[1], i as u32)]), nv);
        let (vc_off, vc) = csr(&mut self.cv.iter().enumerate().map(|(c, &v)| (v, c as u32)), nv);
        Adj { corner_face, edge_nf, ve_off, ve, vc_off, vc }
    }
}

fn lerp3(a: V3, b: V3, t: f32) -> V3 {
    add(a, mul(sub(b, a), t))
}
fn avg4(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, (a[2] + b[2]) * 0.5, (a[3] + b[3]) * 0.5]
}

/// 鋭さの 1 段ぶんの減り方
fn decay(s: f32) -> f32 {
    if s >= INF { INF } else { (s - 1.0).max(0.0) }
}

/// 鋭い辺の数と頂点の鋭さから規則を決める
fn classify(n_sharp: usize, vsharp: bool) -> Rule {
    if vsharp || n_sharp > 2 {
        Rule::Corner
    } else if n_sharp == 2 {
        Rule::Crease
    } else {
        Rule::Smooth
    }
}

pub fn subdivide(pm: &mut PolyMesh, levels: u32, o: &Opts) {
    let mut lv = base_level(pm, o);
    for i in 0..levels {
        let sizes: Vec<usize> = (0..lv.nf()).map(|f| lv.face(f).len()).collect();
        lv = refine(&lv, o);
        grid_order(&mut lv, &sizes, i == 0);
    }
    if o.limit {
        let corners = smooth_corners(&lv, o);
        let pre = lv.pos.clone();
        limit(&mut lv, o, levels);
        // 1 面だけの境界頂点（なめらかな角）: OpenSubdiv は鋭い角のパッチで近似するので、
        // 極限ではなく Quality の段まで細分化した位置になる
        for (v, n0, n1) in corners {
            lv.pos[v] = corner_at_level(pre[v], pre[n0], pre[n1], levels, o.quality);
        }
    }

    // --- PolyMesh に戻す ---
    let face_mat = lv.face_src.iter().map(|&f| pm.face_mat[f as usize]).collect();
    let face_smooth = lv.face_src.iter().map(|&f| pm.face_smooth[f as usize]).collect();
    let mut attrs = Vec::new();
    let (mut pi, mut ci) = (0, 0);
    for a in &pm.attrs {
        let data = match a.domain {
            0 => {
                pi += 1;
                lv.pattrs[pi - 1].clone()
            }
            3 => {
                ci += 1;
                lv.cattrs[ci - 1].clone()
            }
            _ => lv.face_src.iter().map(|&f| a.data[f as usize]).collect(),
        };
        attrs.push(PAttr { data, ..a.clone() });
    }
    let sharp_edge = lv.edges.iter().zip(&lv.esharp_flag).filter(|(_, s)| **s).map(|(e, _)| (e[0], e[1])).collect();
    let uv = pm.uv.as_ref().map(|_| lv.fv.iter().map(|&id| [lv.fval[id as usize][0], lv.fval[id as usize][1]]).collect());
    *pm = PolyMesh {
        pos: lv.pos,
        face_off: lv.face_off,
        corner_vert: lv.cv,
        face_mat,
        face_smooth,
        uv,
        attrs,
        edge_crease: HashMap::new(),
        sharp_edge,
        vert_crease: Vec::new(),
        slots: pm.slots.take(),
        ..Default::default()
    };
}

/// 子の面の角の順番を Blender（OpenSubdiv の ptex の格子）と同じにする。四角形の三角形への分け方（0-2 の対角線）が
/// 角の順番で決まるので、Cycles と同じ三角形にするのに要る。
/// refine は子を「角 → 次の辺の点 → 面の点 → 前の辺の点」の順に作る。Blender は四角形の面全体を 1 つの格子にして、
/// 子をその格子の小さい方の角から並べるので、角 k の子は 0・3・2・1 番めから始まる。四角形でない元の面は角ごとの
/// 格子で、その角から始まる（refine の順のまま）。sizes は親の面の角の数、first は元の面を分けた段か
fn grid_order(lv: &mut Level, sizes: &[usize], first: bool) {
    let mut j = 0;
    for &n in sizes {
        for k in 0..n {
            let s = if first && n != 4 { 0 } else { (4 - k % 4) % 4 };
            if s != 0 {
                let r = lv.face(j);
                lv.cv[r.clone()].rotate_left(s);
                lv.ce[r.clone()].rotate_left(s);
                if !lv.fv.is_empty() {
                    lv.fv[r.clone()].rotate_left(s);
                }
                for d in lv.cattrs.iter_mut() {
                    d[r.clone()].rotate_left(s);
                }
            }
            j += 1;
        }
    }
}

/// PolyMesh から細分化の段 0 を作る（辺の鋭さ・頂点の鋭さ・UV の値の番号）
pub(super) fn base_level(pm: &PolyMesh, o: &Opts) -> Level {
    // --- 段 0 を作る ---
    let nv = pm.nv();
    let mut edge_index: HashMap<(u32, u32), u32> = HashMap::new();
    let mut edges: Vec<[u32; 2]> = Vec::new();
    let mut ce = vec![0u32; pm.nc()];
    for f in 0..pm.nf() {
        let r = pm.face(f);
        let (s, e) = (r.start, r.end);
        for c in s..e {
            let n = if c + 1 == e { s } else { c + 1 };
            let k = ekey(pm.corner_vert[c], pm.corner_vert[n]);
            let idx = *edge_index.entry(k).or_insert_with(|| {
                edges.push([k.0, k.1]);
                (edges.len() - 1) as u32
            });
            ce[c] = idx;
        }
    }
    let esharp: Vec<f32> = edges
        .iter()
        .map(|e| {
            if o.simple {
                return INF;
            }
            if !o.creases {
                return 0.0;
            }
            let c = pm.edge_crease.get(&(e[0], e[1])).copied().unwrap_or(0.0);
            if o.linear_crease { (10.0 * c).min(INF) } else { (10.0 * c * c).min(INF) }
        })
        .collect();
    let vsharp: Vec<f32> = (0..nv)
        .map(|v| {
            if o.simple {
                return INF;
            }
            if !o.creases || pm.vert_crease.is_empty() {
                return 0.0;
            }
            let c = pm.vert_crease[v];
            if o.linear_crease { (10.0 * c).min(INF) } else { (10.0 * c * c).min(INF) }
        })
        .collect();
    let esharp_flag: Vec<bool> = edges.iter().map(|e| pm.sharp_edge.contains(&(e[0], e[1]))).collect();
    // UV: 同じ頂点で同じ値（0.0001 以内）のコーナーを 1 つの値にする
    let (fv, fval) = match &pm.uv {
        Some(uv) => {
            let mut fv = vec![0u32; pm.nc()];
            let mut fval: Vec<V3> = Vec::new();
            let mut by_vert: HashMap<u32, Vec<u32>> = HashMap::new();
            for c in 0..pm.nc() {
                let v = pm.corner_vert[c];
                let u = uv[c];
                let list = by_vert.entry(v).or_default();
                let found = list.iter().copied().find(|&id| {
                    let w = fval[id as usize];
                    (w[0] - u[0]).abs() < 1e-4 && (w[1] - u[1]).abs() < 1e-4
                });
                let id = match found {
                    Some(id) => id,
                    None => {
                        fval.push([u[0], u[1], 0.0]);
                        let id = (fval.len() - 1) as u32;
                        list.push(id);
                        id
                    }
                };
                fv[c] = id;
            }
            (fv, fval)
        }
        None => (Vec::new(), Vec::new()),
    };
    let pattrs: Vec<Vec<[f32; 4]>> = pm.attrs.iter().filter(|a| a.domain == 0).map(|a| a.data.clone()).collect();
    let cattrs: Vec<Vec<[f32; 4]>> = pm.attrs.iter().filter(|a| a.domain == 3).map(|a| a.data.clone()).collect();
    let mut lv = Level {
        pos: pm.pos.clone(),
        face_off: pm.face_off.clone(),
        cv: pm.corner_vert.clone(),
        ce,
        edges,
        esharp,
        vsharp,
        fv,
        fval,
        pattrs,
        cattrs,
        face_src: (0..pm.nf() as u32).collect(),
        esharp_flag,
    };
    if o.linear_crease && o.creases {
        // Cycles（osd.cpp）: 辺が 2 本だけの頂点は、2 本の辺の鋭さの小さいほうを頂点の鋭さに足す
        let a = lv.adj();
        for v in 0..nv {
            let es = &a.ve[a.ve_off[v] as usize..a.ve_off[v + 1] as usize];
            if es.len() == 2 {
                let s = lv.esharp[es[0] as usize].min(lv.esharp[es[1] as usize]);
                lv.vsharp[v] = (lv.vsharp[v] + s).min(INF);
            }
        }
    }
    lv
}

/// 辺の実際の鋭さ（境界・非多様体の辺は無限）
pub(super) fn edge_sharpness(lv: &Level, a: &Adj, e: usize) -> f32 {
    if a.edge_nf[e] != 2 { INF } else { lv.esharp[e] }
}

/// 頂点の実際の鋭さ（孤立辺につながる頂点、Keep Corners の 1 面だけの境界頂点は無限）
pub(super) fn vertex_sharpness(lv: &Level, a: &Adj, v: usize, o: &Opts) -> f32 {
    let mut s = lv.vsharp[v];
    let edges = &a.ve[a.ve_off[v] as usize..a.ve_off[v + 1] as usize];
    if edges.iter().any(|&e| a.edge_nf[e as usize] == 0) {
        s = INF;
    }
    if o.corners {
        let nfaces = a.vc_off[v + 1] - a.vc_off[v];
        if nfaces == 1 && edges.iter().any(|&e| a.edge_nf[e as usize] == 1) {
            s = INF;
        }
    }
    s
}

pub(super) fn refine(lv: &Level, o: &Opts) -> Level {
    let a = lv.adj();
    let nv = lv.pos.len();
    let ne = lv.edges.len();
    let nf = lv.nf();
    let nc = lv.cv.len();
    // 子の頂点: 頂点 [0, nv)、辺 [nv, nv+ne)、面 [nv+ne, ...)
    let vi_e = |e: usize| (nv + e) as u32;
    let vi_f = |f: usize| (nv + ne + f) as u32;

    // --- 面の点 ---
    let mut fpos = vec![[0.0f32; 3]; nf];
    for (f, fp) in fpos.iter_mut().enumerate() {
        let r = lv.face(f);
        let k = r.len() as f32;
        let mut s = [0.0f32; 3];
        for c in r {
            s = add(s, lv.pos[lv.cv[c] as usize]);
        }
        *fp = mul(s, 1.0 / k);
    }
    // --- 辺の点 ---
    let mut fsum = vec![[0.0f32; 3]; ne];
    for c in 0..nc {
        let e = lv.ce[c] as usize;
        fsum[e] = add(fsum[e], fpos[a.corner_face[c] as usize]);
    }
    let mut epos = vec![[0.0f32; 3]; ne];
    for e in 0..ne {
        let [p, q] = lv.edges[e];
        let mid = mul(add(lv.pos[p as usize], lv.pos[q as usize]), 0.5);
        let s = edge_sharpness(lv, &a, e);
        epos[e] = if s >= 1.0 {
            mid
        } else {
            let smooth = mul(add(add(lv.pos[p as usize], lv.pos[q as usize]), fsum[e]), 0.25);
            if s > 0.0 { lerp3(smooth, mid, s) } else { smooth }
        };
    }
    // --- 頂点の点 ---
    let mut vpos = vec![[0.0f32; 3]; nv];
    for v in 0..nv {
        let edges = &a.ve[a.ve_off[v] as usize..a.ve_off[v + 1] as usize];
        let corners = &a.vc[a.vc_off[v] as usize..a.vc_off[v + 1] as usize];
        let p = lv.pos[v];
        if corners.is_empty() {
            vpos[v] = p;
            continue;
        }
        let vs = vertex_sharpness(lv, &a, v, o);
        let other = |e: u32| {
            let [x, y] = lv.edges[e as usize];
            if x as usize == v { y } else { x }
        };
        let sharp_p: Vec<u32> = edges.iter().copied().filter(|&e| edge_sharpness(lv, &a, e as usize) > 0.0).collect();
        let sharp_c: Vec<u32> = edges.iter().copied().filter(|&e| edge_sharpness(lv, &a, e as usize) > 1.0).collect();
        let rp = classify(sharp_p.len(), vs > 0.0);
        let rc = classify(sharp_c.len(), vs > 1.0);
        let manifold = edges.len() == corners.len() && edges.iter().all(|&e| a.edge_nf[e as usize] == 2);
        let eval = |rule: Rule, sharp: &[u32]| -> V3 {
            match rule {
                Rule::Corner => p,
                Rule::Crease => {
                    let (e0, e1) = (lv.pos[other(sharp[0]) as usize], lv.pos[other(sharp[1]) as usize]);
                    mul(add(add(e0, e1), mul(p, 6.0)), 1.0 / 8.0)
                }
                Rule::Smooth => {
                    if !manifold {
                        return p;
                    }
                    let n = edges.len() as f32;
                    let mut es = [0.0f32; 3];
                    for &e in edges {
                        es = add(es, lv.pos[other(e) as usize]);
                    }
                    let mut fs = [0.0f32; 3];
                    for &c in corners {
                        fs = add(fs, fpos[a.corner_face[c as usize] as usize]);
                    }
                    add(mul(p, (n - 2.0) / n), mul(add(es, fs), 1.0 / (n * n)))
                }
            }
        };
        let pp = eval(rp, &sharp_p);
        vpos[v] = if rp == rc {
            pp
        } else {
            let pc = eval(rc, &sharp_c);
            // 鋭さが 0〜1 の特徴だけが変わる: その鋭さの平均で混ぜる
            let mut sum = 0.0;
            let mut cnt = 0;
            if vs > 0.0 && vs <= 1.0 {
                sum += vs;
                cnt += 1;
            }
            for &e in &sharp_p {
                let s = edge_sharpness(lv, &a, e as usize);
                if s <= 1.0 {
                    sum += s;
                    cnt += 1;
                }
            }
            let w = if cnt > 0 { (sum / cnt as f32).clamp(0.0, 1.0) } else { 1.0 };
            lerp3(pc, pp, w)
        };
    }
    let mut pos = vpos;
    pos.extend(epos);
    pos.extend(fpos.iter().copied());

    // --- 子の面・辺 ---
    let mut face_off = Vec::with_capacity(nc + 1);
    face_off.push(0u32);
    let mut cv = Vec::with_capacity(nc * 4);
    let mut cce = Vec::with_capacity(nc * 4);
    let mut face_src = Vec::with_capacity(nc);
    // 子の辺: 2e（辺の始点側）, 2e+1（終点側）, 2ne + c（コーナー c の辺の点と面の点を結ぶ）
    let mut edges = Vec::with_capacity(2 * ne + nc);
    let mut esharp = Vec::with_capacity(2 * ne + nc);
    let mut esharp_flag = Vec::with_capacity(2 * ne + nc);
    for e in 0..ne {
        let [p, q] = lv.edges[e];
        edges.push([p, vi_e(e)]);
        edges.push([vi_e(e), q]);
        let s = decay(lv.esharp[e]);
        esharp.push(s);
        esharp.push(s);
        esharp_flag.push(lv.esharp_flag[e]);
        esharp_flag.push(lv.esharp_flag[e]);
    }
    for c in 0..nc {
        edges.push([vi_e(lv.ce[c] as usize), vi_f(a.corner_face[c] as usize)]);
        esharp.push(if o.bilinear { INF } else { 0.0 });
        esharp_flag.push(false);
    }
    let half = |e: usize, v: u32| -> u32 { (2 * e + if lv.edges[e][0] == v { 0 } else { 1 }) as u32 };
    for f in 0..nf {
        for c in lv.face(f) {
            let pc = lv.prev(f, c);
            let v = lv.cv[c];
            let (ei, ep) = (lv.ce[c] as usize, lv.ce[pc] as usize);
            cv.extend_from_slice(&[v, vi_e(ei), vi_f(f), vi_e(ep)]);
            cce.extend_from_slice(&[half(ei, v), (2 * ne + c) as u32, (2 * ne + pc) as u32, half(ep, v)]);
            face_off.push(cv.len() as u32);
            face_src.push(lv.face_src[f]);
        }
    }
    let inner = if o.bilinear { INF } else { 0.0 };
    let vsharp: Vec<f32> = lv.vsharp.iter().map(|&s| decay(s)).chain(std::iter::repeat(inner).take(ne + nf)).collect();

    // --- 線形に補間する属性 ---
    let pattrs = lv
        .pattrs
        .iter()
        .map(|d| {
            let mut out = d.clone();
            for e in 0..ne {
                let [p, q] = lv.edges[e];
                out.push(avg4(d[p as usize], d[q as usize]));
            }
            for f in 0..nf {
                out.push(face_avg(lv.face(f).map(|c| d[lv.cv[c] as usize])));
            }
            out
        })
        .collect();
    let cattrs = lv
        .cattrs
        .iter()
        .map(|d| {
            let mut out = Vec::with_capacity(nc * 4);
            for f in 0..nf {
                let fa = face_avg(lv.face(f).map(|c| d[c]));
                for c in lv.face(f) {
                    let (nx, pc) = (lv.next(f, c), lv.prev(f, c));
                    out.extend_from_slice(&[d[c], avg4(d[c], d[nx]), fa, avg4(d[pc], d[c])]);
                }
            }
            out
        })
        .collect();

    // --- UV（face-varying）---
    let (fv, fval) = if lv.fv.is_empty() { (Vec::new(), Vec::new()) } else { refine_fvar(lv, &a, o, &fpos) };

    Level { pos, face_off, cv, ce: cce, edges, esharp, vsharp, fv, fval, pattrs, cattrs, face_src, esharp_flag }
}

fn face_avg(it: impl Iterator<Item = [f32; 4]>) -> [f32; 4] {
    let mut s = [0.0f32; 4];
    let mut n = 0.0;
    for x in it {
        for k in 0..4 {
            s[k] += x[k];
        }
        n += 1.0;
    }
    if n > 0.0 {
        for v in s.iter_mut() {
            *v /= n;
        }
    }
    s
}

/// UV の辺が UV の上でつながっているか（2 面で、両端の値が同じ）
fn fvar_edge_continuous(lv: &Level, a: &Adj) -> Vec<bool> {
    let ne = lv.edges.len();
    // 辺 → 最初に見た面の（始点の頂点, 始点の値, 終点の値）
    let mut first: Vec<Option<(u32, u32, u32)>> = vec![None; ne];
    let mut cont = vec![true; ne];
    for f in 0..lv.nf() {
        for c in lv.face(f) {
            let e = lv.ce[c] as usize;
            let n = lv.next(f, c);
            let (v0, f0, f1) = (lv.cv[c], lv.fv[c], lv.fv[n]);
            match first[e] {
                None => first[e] = Some((v0, f0, f1)),
                Some((w0, g0, g1)) => {
                    let same = if w0 == v0 { g0 == f0 && g1 == f1 } else { g0 == f1 && g1 == f0 };
                    if !same {
                        cont[e] = false;
                    }
                }
            }
        }
    }
    for e in 0..ne {
        if a.edge_nf[e] != 2 {
            cont[e] = false;
        }
    }
    cont
}

/// UV の値ごとの規則と、境界の隣の値
struct FvarInfo {
    rule: Rule,
    /// UV の島の、1 面だけが使う境界の値（なめらかな角）
    smooth_corner: bool,
    /// 境界の 2 つの隣（Crease のとき）
    nb: [V3; 2],
    interior: bool,
}

fn fvar_classify(lv: &Level, a: &Adj, o: &Opts, cont: &[bool], v: usize, id: u32, sharp_limit: f32) -> FvarInfo {
    let corners: Vec<usize> = a.vc[a.vc_off[v] as usize..a.vc_off[v + 1] as usize].iter().map(|&c| c as usize).collect();
    let ids: HashSet<u32> = corners.iter().map(|&c| lv.fv[c]).collect();
    let edges = &a.ve[a.ve_off[v] as usize..a.ve_off[v + 1] as usize];
    let vert_interior = edges.len() == corners.len() && edges.iter().all(|&e| a.edge_nf[e as usize] == 2);
    let fval = |c: usize| lv.fval[lv.fv[c] as usize];
    if o.fvar == FvarMode::All {
        return FvarInfo { rule: Rule::Corner, smooth_corner: false, nb: [[0.0; 3]; 2], interior: false };
    }
    // 内側の値: メッシュの内側で、まわりの辺がすべて UV の上でもつながっている
    // （値が 1 つでも、継ぎ目の辺の端なら UV の境界）
    if ids.len() == 1 && vert_interior && edges.iter().all(|&e| cont[e as usize]) {
        // UV の上でも内側: メッシュの鋭さで規則を決める
        let vs = vertex_sharpness(lv, a, v, o);
        let sharp: Vec<u32> = edges.iter().copied().filter(|&e| edge_sharpness(lv, a, e as usize) > sharp_limit).collect();
        let rule = classify(sharp.len(), vs > sharp_limit);
        let mut nb = [[0.0f32; 3]; 2];
        if rule == Rule::Crease {
            for (k, &e) in sharp.iter().take(2).enumerate() {
                // その辺を持つコーナーから隣の値
                for &c in &corners {
                    let f = a.corner_face[c] as usize;
                    if lv.ce[c] == e {
                        nb[k] = fval(lv.next(f, c));
                        break;
                    }
                    let pc = lv.prev(f, c);
                    if lv.ce[pc] == e {
                        nb[k] = fval(pc);
                        break;
                    }
                }
            }
        }
        return FvarInfo { rule, smooth_corner: false, nb, interior: true };
    }
    // UV の境界にある値
    let region: Vec<usize> = corners.iter().copied().filter(|&c| lv.fv[c] == id).collect();
    let mut nbs: Vec<V3> = Vec::new();
    for &c in &region {
        let f = a.corner_face[c] as usize;
        if !cont[lv.ce[c] as usize] {
            nbs.push(fval(lv.next(f, c)));
        }
        let pc = lv.prev(f, c);
        if !cont[lv.ce[pc] as usize] {
            nbs.push(fval(pc));
        }
    }
    let corner = match o.fvar {
        FvarMode::Boundaries | FvarMode::All => true,
        FvarMode::None => false,
        FvarMode::CornersOnly => region.len() == 1,
        FvarMode::CornersPlus1 => region.len() == 1 || ids.len() > 2,
    };
    if corner || nbs.len() != 2 {
        return FvarInfo { rule: Rule::Corner, smooth_corner: false, nb: [[0.0; 3]; 2], interior: false };
    }
    FvarInfo { rule: Rule::Crease, smooth_corner: region.len() == 1, nb: [nbs[0], nbs[1]], interior: false }
}

fn refine_fvar(lv: &Level, a: &Adj, o: &Opts, _fpos: &[V3]) -> (Vec<u32>, Vec<V3>) {
    let nf = lv.nf();
    let ne = lv.edges.len();
    let cont = fvar_edge_continuous(lv, a);
    let fval = |c: usize| lv.fval[lv.fv[c] as usize];
    let mut vals: Vec<V3> = Vec::new();
    // 面の値
    let mut face_uv = vec![[0.0f32; 3]; nf];
    for (f, fu) in face_uv.iter_mut().enumerate() {
        let r = lv.face(f);
        let k = r.len() as f32;
        let mut s = [0.0f32; 3];
        for c in r {
            s = add(s, fval(c));
        }
        *fu = mul(s, 1.0 / k);
    }
    let face_id: Vec<u32> = (0..nf)
        .map(|f| {
            vals.push(face_uv[f]);
            (vals.len() - 1) as u32
        })
        .collect();
    // 辺の値: つながっている辺は 1 つ、境界の辺は面ごと
    let mut edge_id_shared: Vec<u32> = vec![u32::MAX; ne];
    let mut corner_edge_id = vec![0u32; lv.cv.len()];
    // つながっている辺の、両側の面の値の和
    let mut fsum = vec![[0.0f32; 3]; ne];
    for c in 0..lv.cv.len() {
        let e = lv.ce[c] as usize;
        if cont[e] {
            fsum[e] = add(fsum[e], face_uv[a.corner_face[c] as usize]);
        }
    }
    for f in 0..nf {
        for c in lv.face(f) {
            let e = lv.ce[c] as usize;
            let n = lv.next(f, c);
            let mid = mul(add(fval(c), fval(n)), 0.5);
            if cont[e] && o.fvar != FvarMode::All {
                if edge_id_shared[e] == u32::MAX {
                    let s = lv.esharp[e];
                    let val = if s >= 1.0 {
                        mid
                    } else {
                        let smooth = mul(add(add(fval(c), fval(n)), fsum[e]), 0.25);
                        if s > 0.0 { lerp3(smooth, mid, s) } else { smooth }
                    };
                    vals.push(val);
                    edge_id_shared[e] = (vals.len() - 1) as u32;
                }
                corner_edge_id[c] = edge_id_shared[e];
            } else {
                vals.push(mid);
                corner_edge_id[c] = (vals.len() - 1) as u32;
            }
        }
    }
    // 頂点の値: 親の値ごとに 1 つ
    let mut vert_id: HashMap<u32, u32> = HashMap::new();
    for v in 0..lv.pos.len() {
        let corners = &a.vc[a.vc_off[v] as usize..a.vc_off[v + 1] as usize];
        for &c in corners {
            let id = lv.fv[c as usize];
            if vert_id.contains_key(&id) {
                continue;
            }
            let u = lv.fval[id as usize];
            let ip = fvar_classify(lv, a, o, &cont, v, id, 0.0);
            let val_of = |info: &FvarInfo| -> V3 {
                match info.rule {
                    Rule::Corner => u,
                    Rule::Crease => mul(add(add(info.nb[0], info.nb[1]), mul(u, 6.0)), 1.0 / 8.0),
                    Rule::Smooth => {
                        let n = corners.len() as f32;
                        let mut es = [0.0f32; 3];
                        let mut fs = [0.0f32; 3];
                        for &cc in corners {
                            let cc = cc as usize;
                            let f = a.corner_face[cc] as usize;
                            es = add(es, add(fval(lv.next(f, cc)), fval(lv.prev(f, cc))));
                            fs = add(fs, face_uv[f]);
                        }
                        es = mul(es, 0.5);
                        add(mul(u, (n - 2.0) / n), mul(add(es, fs), 1.0 / (n * n)))
                    }
                }
            };
            let mut val = val_of(&ip);
            if ip.interior {
                // 鋭さが 0〜1 の特徴が消える段は混ぜる
                let ic = fvar_classify(lv, a, o, &cont, v, id, 1.0);
                if ic.rule != ip.rule {
                    let vc = val_of(&ic);
                    let edges = &a.ve[a.ve_off[v] as usize..a.ve_off[v + 1] as usize];
                    let vs = vertex_sharpness(lv, a, v, o);
                    let mut sum = 0.0;
                    let mut cnt = 0;
                    if vs > 0.0 && vs <= 1.0 {
                        sum += vs;
                        cnt += 1;
                    }
                    for &e in edges {
                        let s = edge_sharpness(lv, a, e as usize);
                        if s > 0.0 && s <= 1.0 {
                            sum += s;
                            cnt += 1;
                        }
                    }
                    let w = if cnt > 0 { (sum / cnt as f32).clamp(0.0, 1.0) } else { 1.0 };
                    val = lerp3(vc, val, w);
                }
            }
            vals.push(val);
            vert_id.insert(id, (vals.len() - 1) as u32);
        }
    }
    // 子のコーナー
    let mut fv = Vec::with_capacity(lv.cv.len() * 4);
    for f in 0..nf {
        for c in lv.face(f) {
            let pc = lv.prev(f, c);
            fv.extend_from_slice(&[vert_id[&lv.fv[c]], corner_edge_id[c], face_id[f], corner_edge_id[pc]]);
        }
    }
    (fv, vals)
}

/// 頂点を極限曲面の上に移す（細分化した後はすべて四角形）
/// 境界の折れ線（3 次 B スプライン）の頂点 p を、段 from から段 to まで細分化した位置。
/// a, b は境界の両隣。1 段で p' = (a + 6p + b) / 8、隣は辺の中点 (a + p) / 2 になる。
/// この対応は逆にもたどれるので、to < from でもよい
fn corner_at_level(p: V3, a: V3, b: V3, from: u32, to: u32) -> V3 {
    let (mut p, mut a, mut b) = (p, a, b);
    for _ in from..to {
        let np = mul(add(add(a, b), mul(p, 6.0)), 1.0 / 8.0);
        a = mul(add(a, p), 0.5);
        b = mul(add(b, p), 0.5);
        p = np;
    }
    for _ in to..from {
        let op = sub(mul(p, 2.0), mul(add(a, b), 0.5));
        a = sub(mul(a, 2.0), op);
        b = sub(mul(b, 2.0), op);
        p = op;
    }
    p
}

/// なめらかな角（境界にあり、1 面だけにつながり、鋭くない頂点）と、境界の辺の向こうの 2 頂点
fn smooth_corners(lv: &Level, o: &Opts) -> Vec<(usize, usize, usize)> {
    let a = lv.adj();
    let mut out = Vec::new();
    for v in 0..lv.pos.len() {
        let edges = &a.ve[a.ve_off[v] as usize..a.ve_off[v + 1] as usize];
        let nfaces = a.vc_off[v + 1] - a.vc_off[v];
        if nfaces != 1 || edges.len() != 2 || edges.iter().any(|&e| a.edge_nf[e as usize] != 1) {
            continue;
        }
        if vertex_sharpness(lv, &a, v, o) > 0.0 {
            continue;
        }
        let other = |e: u32| {
            let [x, y] = lv.edges[e as usize];
            (if x as usize == v { y } else { x }) as usize
        };
        out.push((v, other(edges[0]), other(edges[1])));
    }
    out
}

fn limit(lv: &mut Level, o: &Opts, levels: u32) {
    let a = lv.adj();
    let nv = lv.pos.len();
    let mut out = lv.pos.clone();
    for (v, ov) in out.iter_mut().enumerate() {
        let edges = &a.ve[a.ve_off[v] as usize..a.ve_off[v + 1] as usize];
        let corners = &a.vc[a.vc_off[v] as usize..a.vc_off[v + 1] as usize];
        if corners.is_empty() {
            continue;
        }
        let p = lv.pos[v];
        let vs = vertex_sharpness(lv, &a, v, o);
        let other = |e: u32| {
            let [x, y] = lv.edges[e as usize];
            if x as usize == v { y } else { x }
        };
        let sharp: Vec<u32> = edges.iter().copied().filter(|&e| edge_sharpness(lv, &a, e as usize) > 0.0).collect();
        let manifold = edges.len() == corners.len() && edges.iter().all(|&e| a.edge_nf[e as usize] == 2);
        *ov = match classify(sharp.len(), vs > 0.0) {
            Rule::Corner => p,
            Rule::Crease => {
                let (e0, e1) = (lv.pos[other(sharp[0]) as usize], lv.pos[other(sharp[1]) as usize]);
                mul(add(add(e0, e1), mul(p, 4.0)), 1.0 / 6.0)
            }
            Rule::Smooth => {
                if !manifold {
                    p
                } else {
                    let n = edges.len() as f32;
                    let mut es = [0.0f32; 3];
                    for &e in edges {
                        es = add(es, lv.pos[other(e) as usize]);
                    }
                    let mut ds = [0.0f32; 3];
                    for &c in corners {
                        let c = c as usize;
                        let f = a.corner_face[c] as usize;
                        let opp = lv.next(f, lv.next(f, c));
                        ds = add(ds, lv.pos[lv.cv[opp] as usize]);
                    }
                    mul(add(add(mul(p, n * n), mul(es, 4.0)), ds), 1.0 / (n * (n + 5.0)))
                }
            }
        };
    }
    lv.pos = out;
    let _ = nv;

    // UV
    if lv.fv.is_empty() {
        return;
    }
    let cont = fvar_edge_continuous(lv, &a);
    let mut new_vals = lv.fval.clone();
    let mut done = vec![false; lv.fval.len()];
    let fval = |c: usize| lv.fval[lv.fv[c] as usize];
    for v in 0..lv.pos.len() {
        let corners = &a.vc[a.vc_off[v] as usize..a.vc_off[v + 1] as usize];
        for &c in corners {
            let id = lv.fv[c as usize] as usize;
            if done[id] {
                continue;
            }
            done[id] = true;
            let u = lv.fval[id];
            let info = fvar_classify(lv, &a, o, &cont, v, id as u32, 0.0);
            new_vals[id] = match info.rule {
                Rule::Corner => u,
                Rule::Crease if info.smooth_corner => corner_at_level(u, info.nb[0], info.nb[1], levels, o.quality),
                Rule::Crease => mul(add(add(info.nb[0], info.nb[1]), mul(u, 4.0)), 1.0 / 6.0),
                Rule::Smooth => {
                    let n = corners.len() as f32;
                    let mut es = [0.0f32; 3];
                    let mut ds = [0.0f32; 3];
                    for &cc in corners {
                        let cc = cc as usize;
                        let f = a.corner_face[cc] as usize;
                        es = add(es, add(fval(lv.next(f, cc)), fval(lv.prev(f, cc))));
                        ds = add(ds, fval(lv.next(f, lv.next(f, cc))));
                    }
                    es = mul(es, 0.5);
                    mul(add(add(mul(u, n * n), mul(es, 4.0)), ds), 1.0 / (n * (n + 5.0)))
                }
            };
        }
    }
    lv.fval = new_vals;
}

/// 適応的な細分化で三角形に分ける（段階 26）。m はオブジェクト → ワールド
pub fn tessellate_adaptive(pm: &PolyMesh, a: &Adaptive, d: &super::Dicing, m: &M4) -> PolyMesh {
    let t0 = std::time::Instant::now();
    let mut base = pm.clone();
    base.adaptive = None;
    let patches = super::patch::Patches::build(&base, &a.opts, a.catmull);
    let t_patch = t0.elapsed().as_secs_f64();
    let params = super::dice::DiceParams {
        dicing_rate: if a.pixel { (a.size * d.rate).max(0.1) } else { a.size * d.rate },
        max_level: d.max_level,
        camera: if a.pixel { Some((d.camera.clone(), *m)) } else { None },
    };
    let out = super::dice::tessellate(&base, &patches, &params);
    if std::env::var("BLENDRT_VERBOSE").is_ok() {
        eprintln!(
            "適応的な細分化: 面 {} → 三角形 {}（パッチの節 {}、パッチ {:.3} 秒、分割 {:.3} 秒）",
            pm.nf(),
            out.nf(),
            patches.num_nodes(),
            t_patch,
            t0.elapsed().as_secs_f64() - t_patch
        );
    }
    out
}
