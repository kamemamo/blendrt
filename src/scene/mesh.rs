//! 三角形に分ける前のメッシュ（多角形のまま）。
//!
//! .blend のメッシュをこの形で読み、モディファイアをかけてから三角形にして Geometry に足す。
//! 座標はオブジェクトのローカル座標。

use super::*;

/// 属性（Attribute / Color Attribute ノードが読むもの）
#[derive(Clone)]
pub struct PAttr {
    pub name: String,
    pub float2: bool,
    /// 0 点, 2 面, 3 コーナー
    pub domain: u8,
    pub data: Vec<[f32; 4]>,
}

#[derive(Clone, Default)]
pub struct PolyMesh {
    pub pos: Vec<V3>,
    /// 面の最初のコーナー（面の数 + 1 個）
    pub face_off: Vec<u32>,
    pub corner_vert: Vec<u32>,
    /// 面のマテリアルスロット番号
    pub face_mat: Vec<u32>,
    pub face_smooth: Vec<bool>,
    /// コーナーごとの UV（描画に使う UV マップ）
    pub uv: Option<Vec<[f32; 2]>>,
    pub attrs: Vec<PAttr>,
    /// 辺の折り目（0〜1、Blender の crease_edge）。キーは小さい頂点番号が先
    pub edge_crease: HashMap<(u32, u32), f32>,
    /// シャープ辺
    pub sharp_edge: HashSet<(u32, u32)>,
    /// 頂点の折り目（空なら無し）
    pub vert_crease: Vec<f32>,
    /// マテリアルスロットの差し替え（ブーリアンでオペランドのマテリアルを足したとき）。None ならオブジェクトのスロット
    pub slots: Option<Vec<u32>>,
    /// 頂点ごとの法線（ローカル座標）。あればスムーズな面はこれを使う（適応的な細分化のパッチの法線、段階 26）
    pub vert_normals: Option<Vec<V3>>,
    /// 自動のテクスチャ空間を求める頂点の範囲（中心・半径）。適応的な細分化では細分化する前のメッシュのもの
    pub texspace: Option<(V3, V3)>,
    /// 最後のサブディビジョンを適応的な細分化で行う（細分化する前の形のまま持ち、置くときに三角形に分ける）
    pub adaptive: Option<super::subdiv::Adaptive>,
}

pub fn ekey(a: u32, b: u32) -> (u32, u32) {
    if a < b { (a, b) } else { (b, a) }
}

impl PolyMesh {
    pub fn nf(&self) -> usize {
        self.face_off.len().saturating_sub(1)
    }
    pub fn nv(&self) -> usize {
        self.pos.len()
    }
    pub fn nc(&self) -> usize {
        self.corner_vert.len()
    }
    pub fn face(&self, f: usize) -> std::ops::Range<usize> {
        self.face_off[f] as usize..self.face_off[f + 1] as usize
    }

    /// 頂点を行列で動かす
    pub fn transform(&mut self, m: &M4) {
        for p in self.pos.iter_mut() {
            *p = xform_point(m, *p);
        }
    }

    /// 面の向きを裏返す（Blender の mesh_flip_faces と同じく、最初のコーナーを残して残りを逆順に）
    pub fn flip_faces(&mut self, faces: std::ops::Range<usize>) {
        for f in faces {
            let r = self.face(f);
            let (s, e) = (r.start + 1, r.end);
            if e <= s {
                continue;
            }
            self.corner_vert[s..e].reverse();
            if let Some(uv) = self.uv.as_mut() {
                uv[s..e].reverse();
            }
            for a in self.attrs.iter_mut().filter(|a| a.domain == 3) {
                a.data[s..e].reverse();
            }
        }
    }

    /// 別のメッシュをそのまま後ろに足す。属性は名前で合わせ、無いところは「無い属性」の値にする
    pub fn append(&mut self, o: &PolyMesh) {
        let (nv0, nf0, nc0) = (self.nv(), self.nf(), self.nc());
        let had_faces = nf0 > 0 || nv0 > 0;
        self.pos.extend_from_slice(&o.pos);
        let base = *self.face_off.last().unwrap_or(&0);
        if self.face_off.is_empty() {
            self.face_off.push(0);
        }
        self.face_off.extend(o.face_off.iter().skip(1).map(|&x| x + base));
        self.corner_vert.extend(o.corner_vert.iter().map(|&v| v + nv0 as u32));
        self.face_mat.extend_from_slice(&o.face_mat);
        self.face_smooth.extend_from_slice(&o.face_smooth);
        match (&mut self.uv, &o.uv) {
            (Some(a), Some(b)) => a.extend_from_slice(b),
            (Some(a), None) => a.extend(std::iter::repeat([0.0, 0.0]).take(o.nc())),
            (None, Some(b)) => {
                let mut a = vec![[0.0, 0.0]; nc0];
                a.extend_from_slice(b);
                self.uv = Some(a);
            }
            (None, None) => {}
        }
        // 属性
        let len_of = |d: u8, nv: usize, nf: usize, nc: usize| match d {
            0 => nv,
            2 => nf,
            _ => nc,
        };
        for a in self.attrs.iter_mut() {
            let add = len_of(a.domain, o.nv(), o.nf(), o.nc());
            match o.attrs.iter().find(|b| b.name == a.name && b.domain == a.domain) {
                Some(b) => a.data.extend_from_slice(&b.data),
                None => a.data.extend(std::iter::repeat(ATTR_MISSING).take(add)),
            }
        }
        for b in &o.attrs {
            if !self.attrs.iter().any(|a| a.name == b.name && a.domain == b.domain) {
                let mut data = vec![ATTR_MISSING; if had_faces { len_of(b.domain, nv0, nf0, nc0) } else { 0 }];
                data.extend_from_slice(&b.data);
                self.attrs.push(PAttr { name: b.name.clone(), float2: b.float2, domain: b.domain, data });
            }
        }
        let off = nv0 as u32;
        for (&(a, b), &c) in &o.edge_crease {
            self.edge_crease.insert((a + off, b + off), c);
        }
        for &(a, b) in &o.sharp_edge {
            self.sharp_edge.insert((a + off, b + off));
        }
        if !o.vert_crease.is_empty() || !self.vert_crease.is_empty() {
            self.vert_crease.resize(nv0, 0.0);
            if o.vert_crease.is_empty() {
                self.vert_crease.extend(std::iter::repeat(0.0).take(o.nv()));
            } else {
                self.vert_crease.extend_from_slice(&o.vert_crease);
            }
        }
    }

    /// 頂点をまとめる（map[i] = まとめた先。まとめない頂点は自分自身）。
    /// 面の中で続けて同じ頂点になったコーナーは 1 つにし、3 頂点未満になった面は消す
    /// （Blender の mesh_merge_verts の、描画に効く部分）
    pub fn merge_verts(&mut self, map: &[u32]) {
        let nv = self.nv();
        // 根までたどる
        let root = |mut i: u32| {
            let mut guard = 0;
            while map[i as usize] != i && guard < 64 {
                i = map[i as usize];
                guard += 1;
            }
            i
        };
        let mut new_index = vec![u32::MAX; nv];
        let mut pos = Vec::new();
        let mut keep_v = Vec::new();
        for i in 0..nv {
            if root(i as u32) == i as u32 {
                new_index[i] = pos.len() as u32;
                pos.push(self.pos[i]);
                keep_v.push(i);
            }
        }
        let vmap: Vec<u32> = (0..nv).map(|i| new_index[root(i as u32) as usize]).collect();
        // まとめに関わる頂点（まとめられる側と、まとめ先）
        let mut affected = vec![false; nv];
        for i in 0..nv {
            if map[i] != i as u32 {
                affected[i] = true;
                affected[root(i as u32) as usize] = true;
            }
        }
        // まとめに関わる面どうしで、同じ頂点の組になった面は後の方を消す（Blender の weld と同じ）
        let mut seen: HashSet<Vec<u32>> = HashSet::new();
        let mut face_off = vec![0u32];
        let mut corner_vert = Vec::new();
        let mut keep_c = Vec::new();
        let mut keep_f = Vec::new();
        for f in 0..self.nf() {
            let r = self.face(f);
            let start = corner_vert.len();
            for c in r.clone() {
                let v = vmap[self.corner_vert[c] as usize];
                if corner_vert.len() > start && *corner_vert.last().unwrap() == v {
                    continue;
                }
                corner_vert.push(v);
                keep_c.push(c);
            }
            while corner_vert.len() > start + 1 && corner_vert[start] == *corner_vert.last().unwrap() {
                corner_vert.pop();
                keep_c.pop();
            }
            if corner_vert.len() - start < 3 {
                corner_vert.truncate(start);
                keep_c.truncate(start);
                continue;
            }
            if r.clone().any(|c| affected[self.corner_vert[c] as usize]) {
                let mut key = corner_vert[start..].to_vec();
                key.sort_unstable();
                if !seen.insert(key) {
                    corner_vert.truncate(start);
                    keep_c.truncate(start);
                    continue;
                }
            }
            face_off.push(corner_vert.len() as u32);
            keep_f.push(f);
        }
        self.face_mat = keep_f.iter().map(|&f| self.face_mat[f]).collect();
        self.face_smooth = keep_f.iter().map(|&f| self.face_smooth[f]).collect();
        if let Some(uv) = self.uv.as_mut() {
            *uv = keep_c.iter().map(|&c| uv[c]).collect();
        }
        for a in self.attrs.iter_mut() {
            a.data = match a.domain {
                0 => keep_v.iter().map(|&v| a.data[v]).collect(),
                2 => keep_f.iter().map(|&f| a.data[f]).collect(),
                _ => keep_c.iter().map(|&c| a.data[c]).collect(),
            };
        }
        let remap_e = |(a, b): (u32, u32)| ekey(vmap[a as usize], vmap[b as usize]);
        self.edge_crease = self.edge_crease.iter().map(|(&k, &c)| (remap_e(k), c)).filter(|((a, b), _)| a != b).collect();
        self.sharp_edge = self.sharp_edge.iter().map(|&k| remap_e(k)).filter(|(a, b)| a != b).collect();
        if !self.vert_crease.is_empty() {
            self.vert_crease = keep_v.iter().map(|&v| self.vert_crease[v]).collect();
        }
        self.pos = pos;
        self.face_off = face_off;
        self.corner_vert = corner_vert;
    }

    /// 境界箱（頂点が無ければ None）
    pub fn bounds(&self) -> Option<(V3, V3)> {
        let mut it = self.pos.iter();
        let first = *it.next()?;
        let (mut lo, mut hi) = (first, first);
        for p in it {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        Some((lo, hi))
    }

    /// ワールド座標の三角形にして geo に足す。slots はスロット番号 → マテリアル番号
    pub fn emit(&self, geo: &mut Geometry, m: &M4, slots: &[u32], obj: u32) {
        let nv = self.nv();
        let nf = self.nf();
        if nv == 0 || nf == 0 {
            return;
        }
        let wp: Vec<V3> = self.pos.iter().map(|&p| xform_point(m, p)).collect();
        let flip = determinant3(m) < 0.0;
        // 面法線（Newell 法）
        let mut face_n = Vec::with_capacity(nf);
        for f in 0..nf {
            let r = self.face(f);
            let (s, e) = (r.start, r.end);
            let mut n = [0.0f32; 3];
            for c in s..e {
                let a = wp[self.corner_vert[c] as usize];
                let b = wp[self.corner_vert[if c + 1 == e { s } else { c + 1 }] as usize];
                n[0] += (a[1] - b[1]) * (a[2] + b[2]);
                n[1] += (a[2] - b[2]) * (a[0] + b[0]);
                n[2] += (a[0] - b[0]) * (a[1] + b[1]);
            }
            face_n.push(normalize(n));
        }
        // 鏡像ではワールドの頂点の並びが逆回りになり、面法線（Newell 法）が内向きになる。三角形分割には並びと
        // 合った向きのまま使い、コーナーの法線は外向きに戻す（三角形の向きも下で戻す）
        let mut corner_n = match &self.vert_normals {
            Some(vn) => {
                // 法線の変換は余因子行列（逆転置 × 行列式）。鏡像では向きが逆になり、下でまた戻る
                let (a, b, c) = ([m[0][0], m[0][1], m[0][2]], [m[1][0], m[1][1], m[1][2]], [m[2][0], m[2][1], m[2][2]]);
                let (bc, ca, ab) = (cross(b, c), cross(c, a), cross(a, b));
                self.corner_vert.iter().map(|&v| {
                    let n = vn[v as usize];
                    normalize(add(add(mul(bc, n[0]), mul(ca, n[1])), mul(ab, n[2])))
                }).collect()
            }
            None => self.corner_normals(&wp, &face_n),
        };
        if flip {
            for n in &mut corner_n {
                *n = mul(*n, -1.0);
            }
        }

        let start = geo.positions.len();
        if self.vert_normals.is_some() {
            geo.disp_normals.resize(start, [f32::NAN; 3]);
        }
        let mut tris: Vec<[usize; 3]> = Vec::new();
        for f in 0..nf {
            let r = self.face(f);
            if r.len() < 3 {
                continue;
            }
            let mi = self.face_mat[f] as usize;
            let mat = slots[mi.min(slots.len() - 1)];
            let corners: Vec<usize> = r.collect();
            // Blender と同じ分け方（ローカル座標で。Cycles は Blender の corner_tris を使う）
            let pts: Vec<V3> = corners.iter().map(|&c| self.pos[self.corner_vert[c] as usize]).collect();
            tris.clear();
            super::polyfill::tessellate(&pts, &mut tris);
            for t in &tris {
                let mut cs = [corners[t[0]], corners[t[1]], corners[t[2]]];
                if flip {
                    cs.swap(1, 2);
                }
                // フラットな面は、Cycles と同じく三角形ごとの幾何法線で陰影をつける（平らでない n 角形では
                // Blender の面法線と違う）
                let tri_n = if self.face_smooth[f] {
                    None
                } else {
                    let p = cs.map(|c| wp[self.corner_vert[c] as usize]);
                    let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                    (length(n) > 0.0).then(|| normalize(n))
                };
                for &c in &cs {
                    let vi = self.corner_vert[c] as usize;
                    geo.verts.push(geo.nverts + vi as u32);
                    geo.positions.push(wp[vi]);
                    geo.normals.push(tri_n.unwrap_or(corner_n[c]));
                    if self.vert_normals.is_some() {
                        geo.disp_normals.push(corner_n[c]);
                    }
                    geo.uvs.push(self.uv.as_ref().map(|u| u[c]).unwrap_or([0.0, 0.0]));
                }
                geo.tri_material.push(mat);
                geo.tri_object.push(obj);
                geo.flat.push(!self.face_smooth[f]);
            }
        }
        geo.nverts += nv as u32;
        compute_tangents(geo, start, self.uv.is_some());
        // 属性を三角形のコーナーに広げる（上と同じ順に三角形を作り直す）。
        // 属性が無くても append_attrs は呼ぶ（前のオブジェクトの属性をこの範囲まで「無い」で埋める）
        if self.attrs.is_empty() {
            geo.append_attrs(start, Vec::new());
        } else {
            let mut vals: Vec<Vec<[f32; 4]>> = vec![Vec::new(); self.attrs.len()];
            for f in 0..nf {
                let r = self.face(f);
                if r.len() < 3 {
                    continue;
                }
                let corners: Vec<usize> = r.collect();
                let pts: Vec<V3> = corners.iter().map(|&c| self.pos[self.corner_vert[c] as usize]).collect();
                tris.clear();
                super::polyfill::tessellate(&pts, &mut tris);
                for t in &tris {
                    let mut cs = [corners[t[0]], corners[t[1]], corners[t[2]]];
                    if flip {
                        cs.swap(1, 2);
                    }
                    for &c in &cs {
                        for (a, out) in self.attrs.iter().zip(vals.iter_mut()) {
                            let idx = match a.domain {
                                0 => self.corner_vert[c] as usize,
                                2 => f,
                                _ => c,
                            };
                            out.push(a.data.get(idx).copied().unwrap_or(ATTR_MISSING));
                        }
                    }
                }
            }
            let new_attrs = self
                .attrs
                .iter()
                .zip(vals)
                .map(|(a, data)| GeoAttr { name: a.name.clone(), float2: a.float2, data })
                .collect();
            geo.append_attrs(start, new_attrs);
        }
    }

    /// コーナーの法線（Blender と同じ: スムーズな面のコーナーは、シャープ辺・フラットな面・境界で
    /// 区切られた扇ごとに、角度で重み付けした面法線の和。フラットな面は面法線）
    fn corner_normals(&self, wp: &[V3], face_n: &[V3]) -> Vec<V3> {
        let nv = self.nv();
        let nf = self.nf();
        let nc = self.nc();
        // コーナーの角度
        let mut angle = vec![0.0f32; nc];
        for f in 0..nf {
            let r = self.face(f);
            let (s, e) = (r.start, r.end);
            if e - s < 3 {
                continue;
            }
            for c in s..e {
                let vi = self.corner_vert[c] as usize;
                let vp = self.corner_vert[if c == s { e - 1 } else { c - 1 }] as usize;
                let vx = self.corner_vert[if c + 1 == e { s } else { c + 1 }] as usize;
                let d1 = normalize(sub(wp[vp], wp[vi]));
                let d2 = normalize(sub(wp[vx], wp[vi]));
                angle[c] = dot(d1, d2).clamp(-1.0, 1.0).acos();
            }
        }
        let all_smooth = self.face_smooth.iter().all(|&s| s);
        let all_flat = self.face_smooth.iter().all(|&s| !s);
        let mut out = vec![[0.0f32; 3]; nc];
        if all_flat {
            for f in 0..nf {
                for c in self.face(f) {
                    out[c] = face_n[f];
                }
            }
            return out;
        }
        if all_smooth && self.sharp_edge.is_empty() {
            // 速い道: 頂点ごとに全部の面
            let mut vn = vec![[0.0f32; 3]; nv];
            for f in 0..nf {
                for c in self.face(f) {
                    let v = self.corner_vert[c] as usize;
                    vn[v] = add(vn[v], mul(face_n[f], angle[c]));
                }
            }
            for f in 0..nf {
                for c in self.face(f) {
                    out[c] = normalize(vn[self.corner_vert[c] as usize]);
                }
            }
            return out;
        }
        // 扇に分ける: 辺 → それを持つ（面, 辺の始まりのコーナー）
        let mut edge_faces: HashMap<(u32, u32), Vec<(u32, u32)>> = HashMap::with_capacity(nc);
        for f in 0..nf {
            let r = self.face(f);
            let (s, e) = (r.start, r.end);
            for c in s..e {
                let n = if c + 1 == e { s } else { c + 1 };
                edge_faces.entry(ekey(self.corner_vert[c], self.corner_vert[n])).or_default().push((f as u32, c as u32));
            }
        }
        // コーナーの union-find
        let mut parent: Vec<u32> = (0..nc as u32).collect();
        fn find(p: &mut [u32], mut i: u32) -> u32 {
            while p[i as usize] != i {
                p[i as usize] = p[p[i as usize] as usize];
                i = p[i as usize];
            }
            i
        }
        // コーナー c の面で、頂点 v のコーナーを探す
        let corner_of = |f: usize, v: u32| -> Option<usize> { self.face(f).find(|&c| self.corner_vert[c] == v) };
        for (&(a, b), list) in &edge_faces {
            if list.len() != 2 || self.sharp_edge.contains(&(a, b)) {
                continue;
            }
            let (f0, f1) = (list[0].0 as usize, list[1].0 as usize);
            if !self.face_smooth[f0] || !self.face_smooth[f1] {
                continue;
            }
            for v in [a, b] {
                if let (Some(c0), Some(c1)) = (corner_of(f0, v), corner_of(f1, v)) {
                    let (r0, r1) = (find(&mut parent, c0 as u32), find(&mut parent, c1 as u32));
                    if r0 != r1 {
                        parent[r0 as usize] = r1;
                    }
                }
            }
        }
        let mut sum = vec![[0.0f32; 3]; nc];
        let mut face_of = vec![0u32; nc];
        for f in 0..nf {
            for c in self.face(f) {
                face_of[c] = f as u32;
                if self.face_smooth[f] {
                    let r = find(&mut parent, c as u32) as usize;
                    sum[r] = add(sum[r], mul(face_n[f], angle[c]));
                }
            }
        }
        for c in 0..nc {
            let f = face_of[c] as usize;
            out[c] = if self.face_smooth[f] { normalize(sum[find(&mut parent, c as u32) as usize]) } else { face_n[f] };
        }
        out
    }
}

/// .blend のメッシュを読む。wanted はマテリアルが読む属性の名前
pub fn read_poly_mesh<'a>(ld: &mut Loader<'a>, me: &View<'a>, wanted: &[String]) -> Option<PolyMesh> {
    let nv = me.i32_or("totvert", 0).max(0) as usize;
    let nf = me.i32_or("totpoly", me.i32_or("faces_num", 0)).max(0) as usize;
    let nl = me.i32_or("totloop", me.i32_or("corners_num", 0)).max(0) as usize;
    let ne = me.i32_or("totedge", me.i32_or("edges_num", 0)).max(0) as usize;
    if nv == 0 {
        return None;
    }
    let attrs = MeshAttrs { me: *me };
    let Some(pos) = attrs.get("position") else {
        ld.warn(format!("メッシュ「{}」: 頂点位置が読めません（Blender 3.4 より古い形式？）", me.id_name()));
        return None;
    };
    let mut pm = PolyMesh { pos: (0..nv).map(|i| [pos.f32x(i, 0, 3), pos.f32x(i, 1, 3), pos.f32x(i, 2, 3)]).collect(), ..Default::default() };
    pm.face_off.push(0);
    if nf == 0 {
        return Some(pm);
    }
    let Some(cv) = attrs.get(".corner_vert") else {
        ld.warn(format!("メッシュ「{}」: 面の頂点が読めません", me.id_name()));
        return None;
    };
    let offs = me.deref_bytes("poly_offset_indices").or_else(|| me.deref_bytes("face_offset_indices"))?;
    let face_off = |i: usize| -> usize {
        if i == nf {
            return nl;
        }
        let o = i * 4;
        if o + 4 > offs.len() { nl } else { (i32::from_le_bytes(offs[o..o + 4].try_into().unwrap()).max(0) as usize).min(nl) }
    };
    pm.corner_vert = (0..nl).map(|c| (cv.i32(c).max(0) as usize).min(nv - 1) as u32).collect();
    pm.face_off = (0..=nf).map(|f| face_off(f) as u32).collect();
    // オフセットが壊れていても先へ進めるように単調にする
    for f in 1..pm.face_off.len() {
        pm.face_off[f] = pm.face_off[f].max(pm.face_off[f - 1]);
    }
    let sharp_face = attrs.get("sharp_face");
    pm.face_smooth = (0..nf).map(|f| !sharp_face.as_ref().map(|a| a.bool(f)).unwrap_or(false)).collect();
    let mat_idx = attrs.get("material_index");
    pm.face_mat = (0..nf).map(|f| mat_idx.as_ref().map(|a| a.i32(f)).unwrap_or(0).max(0) as u32).collect();
    let uv_name = me
        .deref_cstr("default_uv_map_attribute")
        .or_else(|| me.deref_cstr("active_uv_map_attribute"))
        .filter(|s| !s.is_empty());
    let uv = uv_name.and_then(|n| attrs.get(&n)).or_else(|| attrs.uv_names().first().and_then(|n| attrs.get(n)));
    pm.uv = uv.map(|a| (0..nl).map(|c| [a.f32x(c, 0, 2), a.f32x(c, 1, 2)]).collect());

    // 辺（シャープ辺・折り目）
    if let Some(ev) = attrs.get(".edge_verts") {
        let edge = |i: usize| -> (u32, u32) {
            let e = ev.elem(i, 8);
            if e.len() < 8 {
                return (0, 0);
            }
            let a = i32::from_le_bytes(e[0..4].try_into().unwrap()).max(0) as u32;
            let b = i32::from_le_bytes(e[4..8].try_into().unwrap()).max(0) as u32;
            ekey(a.min(nv as u32 - 1), b.min(nv as u32 - 1))
        };
        if let Some(sh) = attrs.get("sharp_edge") {
            for i in 0..ne {
                if sh.bool(i) {
                    pm.sharp_edge.insert(edge(i));
                }
            }
        }
        if let Some(cr) = attrs.get("crease_edge") {
            for i in 0..ne {
                let c = cr.f32x(i, 0, 1);
                if c > 0.0 {
                    pm.edge_crease.insert(edge(i), c.min(1.0));
                }
            }
        }
    }
    if let Some(cr) = attrs.get("crease_vert") {
        let v: Vec<f32> = (0..nv).map(|i| cr.f32x(i, 0, 1).clamp(0.0, 1.0)).collect();
        if v.iter().any(|&x| x > 0.0) {
            pm.vert_crease = v;
        }
    }

    // マテリアルの Attribute / Color Attribute ノードが読む属性
    for w in wanted {
        let real = if w == DEFAULT_COLOR_ATTR {
            match me.deref_cstr("default_color_attribute").or_else(|| me.deref_cstr("active_color_attribute")) {
                Some(n) if !n.is_empty() => n,
                _ => continue,
            }
        } else {
            w.clone()
        };
        let Some((a, ty, dom)) = attrs.typed(&real) else { continue };
        if dom == 1 || !(0..=3).contains(&dom) {
            ld.warn(format!("メッシュ「{}」: 属性「{}」は辺の属性なので読めません", me.id_name(), real));
            continue;
        }
        if a.value(0, ty).is_none() {
            ld.warn(format!("メッシュ「{}」: 属性「{}」の型は未対応です", me.id_name(), real));
            continue;
        }
        let n = match dom {
            0 => nv,
            2 => nf,
            _ => nl,
        };
        let data = (0..n).map(|i| a.value(i, ty).unwrap_or([0.0, 0.0, 0.0, 1.0])).collect();
        pm.attrs.push(PAttr { name: w.clone(), float2: matches!(ty, 4 | 6), domain: dom as u8, data });
    }
    Some(pm)
}
