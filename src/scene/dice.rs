//! 適応的な細分化（段階 26）: 細分化する前のメッシュを、画面の上（または物体の大きさ）で決めた細かさの
//! 三角形に分ける。Cycles の DiagSplit（`subd/split.cpp`）と EdgeDice（`subd/dice.cpp`）の移植:
//!   SPDX-FileCopyrightText: 2011-2022 Blender Foundation
//!   SPDX-License-Identifier: Apache-2.0
//!
//! 1. 面ごとのパッチ（`patch.rs`）を、辺ごとの分割数 T がそろうまで縦横に分ける（DiagSplit）。
//!    T は辺の上の 3 点の間の長さ（画素の数、または物体の長さ）を Dicing Rate で割って決める
//! 2. 分けた小さなパッチごとに、内側の格子と、辺の T 個の点とをつなぐ三角形を作る（EdgeDice）。
//!    隣り合うパッチは辺の点を共有するので、割れ目ができない

use super::mesh::{PAttr, PolyMesh};
use super::patch::{Patches, V2};
use super::*;

const DSPLIT_NON_UNIFORM: i32 = -1;
const DSPLIT_MAX_DEPTH: i32 = 16;
const DSPLIT_MAX_SEGMENTS: i32 = 8;
const TEST_STEPS: i32 = 3;
const SPLIT_THRESHOLD: i32 = 1;
/// 長さが同じくらいのときにどちらを選ぶかの偏り（Cycles の 1.00012345f）
const DSPLIT_BIAS: f32 = 1.000_123_5;

/// 細かさを決めるカメラ（Cycles の Camera::world_to_raster_size と同じ計算）
#[derive(Clone)]
pub struct DiceCamera {
    pub ortho: bool,
    /// ワールド → カメラ（Cycles のカメラ座標: x 右、y 上、z 前）
    pub world_to_cam: M4,
    /// 画面の中心の向き（ワールド座標。距離 1 の面の上の点への向き）
    pub center_dir: V3,
    /// カメラの上の向き（ワールド座標。Cycles の full_dy の向き）
    pub up: V3,
    /// 画素の大きさ（距離 1 のとき。平行投影では画素の大きさそのもの）
    pub pixel: f32,
    /// 視野の 4 つの面の法線（カメラ座標。右・上・左・下）
    pub frustum: [V3; 4],
    /// 距離 1（平行投影ではそのまま）の視野の範囲（左・右・下・上）
    pub extent: [f32; 4],
    pub offscreen_scale: f32,
}

impl DiceCamera {
    /// Blender のカメラから作る（視野の計算は BKE_camera_params_compute_viewplane と同じ）
    pub fn new(cam: &Camera, width: u32, height: u32, offscreen_scale: f32) -> DiceCamera {
        let (w, h) = (width as f32, height as f32);
        let horizontal = match cam.sensor_fit {
            1 => true,
            2 => false,
            _ => w >= h,
        };
        let sensor = if cam.sensor_fit == 2 { cam.sensor_y } else { cam.sensor_x };
        let viewfac = if horizontal { w } else { h };
        // 画素の大きさ（距離 1、または平行投影）
        let pix = if cam.ortho { cam.ortho_scale / viewfac } else { sensor / cam.lens_mm.max(1e-6) / viewfac };
        let (sx, sy) = (cam.shift[0] * viewfac * pix, cam.shift[1] * viewfac * pix);
        let (xl, xr) = (-0.5 * w * pix + sx, 0.5 * w * pix + sx);
        let (yb, yt) = (-0.5 * h * pix + sy, 0.5 * h * pix + sy);
        // Cycles のカメラの行列は Blender のカメラの行列の大きさを除き、z を反転したもの
        let m = cam.world;
        let ax = |i: usize| normalize([m[i][0], m[i][1], m[i][2]]);
        let (x, y, z) = (ax(0), ax(1), mul(ax(2), -1.0));
        let o = [m[3][0], m[3][1], m[3][2]];
        let world_to_cam = [[x[0], y[0], z[0], 0.0], [x[1], y[1], z[1], 0.0], [x[2], y[2], z[2], 0.0], [-dot(x, o), -dot(y, o), -dot(z, o), 1.0]];
        // 画面の中心の向き（カメラ座標の (sx, sy, 1) をワールドへ）
        let c = [sx, sy, 1.0];
        let center_dir = add(add(mul(x, c[0]), mul(y, c[1])), mul(z, c[2]));
        let frustum = [normalize([1.0, 0.0, -xr]), normalize([0.0, 1.0, -yt]), normalize([-1.0, 0.0, xl]), normalize([0.0, -1.0, yb])];
        DiceCamera { ortho: cam.ortho, world_to_cam, center_dir, up: y, pixel: pix, frustum, extent: [xl, xr, yb, yt], offscreen_scale }
    }

    /// 点 p（ワールド）での 1 画素の大きさ
    pub fn raster_size(&self, p: V3) -> f32 {
        let pc = xform_point(&self.world_to_cam, p);
        if self.ortho {
            let mut res = self.pixel;
            if self.offscreen_scale > 1.0 {
                // 視野の外: 平行投影の範囲からの距離で粗くする（Cycles と同じ近似）
                let [xl, xr, yb, yt] = self.extent;
                let c = [pc[0].clamp(xl, xr), pc[1].clamp(yb, yt), pc[2].max(0.0)];
                let v1 = [xr, yt];
                let dist = length(sub(pc, c)) / ((v1[0] * v1[0] + v1[1] * v1[1]) * 0.5).sqrt();
                if dist > 0.0 {
                    res += res * dist * (self.offscreen_scale - 1.0);
                }
            }
            return res;
        }
        // 画面の中心の向きにあるとして求める（Cycles は 1 画素の縦の差 full_dy をワールドの向きで足す）
        let d0 = normalize(self.center_dir);
        let dd = sub(normalize(add(self.center_dir, mul(self.up, self.pixel))), d0);
        let dist = length(pc);
        let along = mul(d0, dot(dd, d0));
        let perp = length(sub(dd, along));
        let mut res = dist * perp;
        if self.offscreen_scale > 1.0 {
            let fr = &self.frustum;
            let (r, t, l, b) = (dot(pc, fr[0]), dot(pc, fr[1]), dot(pc, fr[2]), dot(pc, fr[3]));
            let mut f_dist = 0.0f32;
            if r <= 0.0 && l <= 0.0 && t <= 0.0 && b <= 0.0 {
                f_dist = 0.0;
            } else if r > 0.0 && l > 0.0 && t > 0.0 && b > 0.0 {
                f_dist = length(pc);
            } else {
                let along_v = [[-fr[0][2], 0.0, fr[0][0]], [fr[2][2], 0.0, -fr[2][0]], [0.0, -fr[1][2], fr[1][1]], [0.0, fr[3][2], -fr[3][1]]];
                let dists = [r, l, t, b];
                let mut test_o = false;
                for i in 0..4 {
                    if dists[i] > 0.0 {
                        if dot(pc, along_v[i]) >= 0.0 {
                            f_dist = f_dist.max(dists[i]);
                        } else {
                            test_o = true;
                        }
                    }
                }
                if test_o {
                    f_dist = if f_dist > 0.0 { f_dist.min(length(pc)) } else { length(pc) };
                }
            }
            if f_dist > 0.0 {
                res += perp * f_dist * (self.offscreen_scale - 1.0);
            }
        }
        res
    }
}

/// 細分化の設定
pub struct DiceParams {
    pub dicing_rate: f32,
    pub max_level: i32,
    /// 画素で測るときのカメラと、オブジェクト → ワールド。None なら物体の長さで測る
    pub camera: Option<(DiceCamera, M4)>,
}

#[derive(Clone)]
struct SubEdge {
    start: i32,
    end: i32,
    mid: i32,
    t: i32,
    length: f32,
    second: i32,
    depth: i32,
}

impl SubEdge {
    fn vert_along(&self, n: i32) -> i32 {
        if n == 0 {
            self.start
        } else if n == self.t {
            self.end
        } else {
            self.second + n - 1
        }
    }
    fn must_split(&self) -> bool {
        self.t == DSPLIT_NON_UNIFORM
    }
}

#[derive(Clone, Copy, Default)]
struct PEdge {
    edge: usize,
    reversed: bool,
    own_vertex: bool,
    own_edge: bool,
}

#[derive(Clone)]
struct SubPatch {
    ptex: usize,
    tri: bool,
    inner_off: i32,
    tri_off: i32,
    uvs: [V2; 4],
    edges: [PEdge; 4],
}

fn interp2(a: V2, b: V2, t: f32) -> V2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

struct Split<'a> {
    p: &'a DiceParams,
    patches: &'a Patches,
    subpatches: Vec<SubPatch>,
    owned_verts: Vec<bool>,
    edges: Vec<SubEdge>,
    edge_map: HashMap<(i32, i32), usize>,
    num_verts: i32,
    num_tris: i32,
}

impl<'a> Split<'a> {
    fn e(&self, pe: &PEdge) -> &SubEdge {
        &self.edges[pe.edge]
    }
    fn pe_start(&self, pe: &PEdge) -> i32 {
        let e = self.e(pe);
        if pe.reversed { e.end } else { e.start }
    }
    fn pe_end(&self, pe: &PEdge) -> i32 {
        let e = self.e(pe);
        if pe.reversed { e.start } else { e.end }
    }
    fn pe_mid(&self, pe: &PEdge) -> i32 {
        self.e(pe).mid
    }

    fn alloc_verts(&mut self, n: i32) -> i32 {
        let i = self.num_verts;
        self.num_verts += n;
        i
    }

    fn alloc_edge_raw(&mut self, v0: i32, v1: i32, depth: i32) -> (usize, bool) {
        let key = if v0 < v1 { (v0, v1) } else { (v1, v0) };
        if let Some(&i) = self.edge_map.get(&key) {
            return (i, false);
        }
        self.edges.push(SubEdge { start: v0, end: v1, mid: -1, t: 0, length: 0.0, second: -1, depth });
        let i = self.edges.len() - 1;
        self.edge_map.insert(key, i);
        (i, true)
    }

    fn alloc_edge(&mut self, v0: i32, v1: i32, depth: i32, want_edge: bool, want_vertex: bool) -> PEdge {
        let (i, missing) = if v0 < v1 { self.alloc_edge_raw(v0, v1, depth) } else { self.alloc_edge_raw(v1, v0, depth) };
        let mut pe = PEdge { edge: i, reversed: self.edges[i].start != v0, own_vertex: false, own_edge: missing && want_edge };
        if want_vertex {
            if (v0 as usize) < self.owned_verts.len() {
                if !self.owned_verts[v0 as usize] {
                    self.owned_verts[v0 as usize] = true;
                    pe.own_vertex = true;
                }
            } else {
                pe.own_vertex = true;
            }
        }
        pe
    }

    fn alloc_subpatch(&mut self, mut sub: SubPatch) {
        sub.inner_off = self.alloc_verts(self.num_inner_verts(&sub));
        sub.tri_off = self.num_tris;
        self.num_tris += self.num_triangles(&sub);
        self.subpatches.push(sub);
    }

    fn tt(&self, sub: &SubPatch, i: usize) -> i32 {
        self.edges[sub.edges[i].edge].t
    }

    fn num_inner_verts(&self, sub: &SubPatch) -> i32 {
        if sub.tri {
            let m = self.tt(sub, 0).max(self.tt(sub, 1)).max(self.tt(sub, 2));
            if m <= 2 {
                return 0;
            }
            return m * (m - 1) / 2;
        }
        let mu = self.tt(sub, 0).max(self.tt(sub, 2));
        let mv = self.tt(sub, 3).max(self.tt(sub, 1));
        (mu - 1) * (mv - 1)
    }

    fn num_triangles(&self, sub: &SubPatch) -> i32 {
        let t = |i| self.tt(sub, i);
        if sub.tri {
            let m = t(0).max(t(1)).max(t(2));
            if m == 1 {
                return 1;
            }
            if m == 2 {
                return t(0) + t(1) + t(2) - 2;
            }
            let im = m - 2;
            return im * im + t(0) + t(1) + t(2) + im * 3;
        }
        let mu = t(0).max(t(2));
        let mv = t(3).max(t(1));
        if mu == 1 {
            return t(3) + t(1);
        }
        if mv == 1 {
            return t(0) + t(2);
        }
        (mu - 2) * (mv - 2) * 2 + t(0) + t(2) + t(3) + t(1) + (mu - 2) * 2 + (mv - 2) * 2
    }

    fn to_world(&self, ptex: usize, uv: V2) -> V3 {
        let p = self.patches.eval(ptex, uv[0], uv[1]).p;
        match &self.p.camera {
            Some((_, m)) => xform_point(m, p),
            None => p,
        }
    }

    fn t_factor(&self, ptex: usize, mut uv_start: V2, mut uv_end: V2, depth: i32, recursive: bool) -> (i32, f32) {
        if uv_end[0] < uv_start[0] || uv_end[1] < uv_start[1] {
            std::mem::swap(&mut uv_start, &mut uv_end);
        }
        let mut lsum = 0.0f32;
        let mut lmax = 0.0f32;
        let mut lsum_world = 0.0f32;
        let mut plast = self.to_world(ptex, uv_start);
        for i in 1..TEST_STEPS {
            let t = i as f32 / (TEST_STEPS - 1) as f32;
            let p = self.to_world(ptex, [uv_start[0] + t * (uv_end[0] - uv_start[0]), uv_start[1] + t * (uv_end[1] - uv_start[1])]);
            let mut l = length(sub(p, plast));
            lsum_world += l;
            if let Some((cam, _)) = &self.p.camera {
                let pw = cam.raster_size(mul(add(p, plast), 0.5));
                l /= pw;
            }
            lsum += l;
            lmax = lmax.max(l);
            plast = p;
        }
        let tmin = (lsum / self.p.dicing_rate).ceil() as i32;
        let tmax = ((TEST_STEPS - 1) as f32 * lmax / self.p.dicing_rate).ceil() as i32;
        let mut res = tmax.max(1);
        if tmax - tmin > SPLIT_THRESHOLD {
            if !recursive {
                res = DSPLIT_NON_UNIFORM;
            } else {
                let mid = [(uv_start[0] + uv_end[0]) * 0.5, (uv_start[1] + uv_end[1]) * 0.5];
                let a = self.t_factor(ptex, uv_start, mid, depth, true);
                let b = self.t_factor(ptex, mid, uv_end, depth, true);
                res = a.0 + b.0;
                lsum_world = a.1 + b.1;
            }
        }
        if !recursive && res > DSPLIT_MAX_SEGMENTS {
            res = DSPLIT_NON_UNIFORM;
        }
        res = self.limit_edge_factor(ptex, uv_start, uv_end, res);
        if depth >= DSPLIT_MAX_DEPTH - 3 && res == DSPLIT_NON_UNIFORM {
            res = DSPLIT_MAX_SEGMENTS;
        }
        (res, lsum_world)
    }

    fn limit_edge_factor(&self, ptex: usize, a: V2, b: V2, t: i32) -> i32 {
        let max_t = 1i64 << self.p.max_level.clamp(0, 30);
        let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
        let mut m = (max_t as f32 * d) as i64;
        if self.patches.from_ngon[ptex] {
            m >>= 1;
        }
        if m <= 1 { 1 } else { (t as i64).min(m) as i32 }
    }

    fn assign_edge_factor(&mut self, ei: usize, ptex: usize, a: V2, b: V2, recursive: bool) {
        let depth = self.edges[ei].depth;
        let (t, len) = self.t_factor(ptex, a, b, depth, recursive);
        let e = &mut self.edges[ei];
        e.t = t;
        e.length = len;
        if e.depth == -1 && e.t == 1 {
            e.t = 2;
        }
        if e.t > 0 {
            let n = e.t - 1;
            let s = self.alloc_verts(n);
            self.edges[ei].second = s;
        }
    }

    fn resolve_edge_factors(&mut self, sub: &SubPatch) {
        let n = if sub.tri { 3 } else { 4 };
        for i in 0..n {
            let ei = sub.edges[i].edge;
            if self.edges[ei].t == 0 {
                self.assign_edge_factor(ei, sub.ptex, sub.uvs[i], sub.uvs[(i + 1) % n], true);
            }
        }
    }

    /// 辺を分ける。戻り値は分けた点の UV
    fn split_edge(&mut self, ptex: usize, pe: PEdge, mut uv_start: V2, mut uv_end: V2) -> (PEdge, PEdge, V2) {
        if pe.reversed {
            std::mem::swap(&mut uv_start, &mut uv_end);
        }
        let ei = pe.edge;
        let e = self.edges[ei].clone();
        let p;
        if e.must_split() {
            p = [0.5 * (uv_start[0] + uv_end[0]), 0.5 * (uv_start[1] + uv_end[1])];
            if e.mid == -1 {
                let mid = self.alloc_verts(1);
                self.edges[ei].mid = mid;
                let (ea, _) = self.alloc_edge_raw(e.start, mid, e.depth + 1);
                let (eb, _) = self.alloc_edge_raw(mid, e.end, e.depth + 1);
                self.assign_edge_factor(ea, ptex, uv_start, p, false);
                self.assign_edge_factor(eb, ptex, p, uv_end, false);
            }
        } else {
            let mid = e.t / 2;
            if e.mid == -1 {
                let mv = e.second - 1 + mid;
                self.edges[ei].mid = mv;
                let (ea, _) = self.alloc_edge_raw(e.start, mv, e.depth + 1);
                let (eb, _) = self.alloc_edge_raw(mv, e.end, e.depth + 1);
                self.edges[ea].t = mid;
                self.edges[eb].t = e.t - mid;
                self.edges[ea].second = e.second;
                self.edges[eb].second = e.second + mid;
            }
            p = interp2(uv_start, uv_end, mid as f32 / e.t as f32);
        }
        let (s, m, en) = (self.pe_start(&pe), self.pe_mid(&pe), self.pe_end(&pe));
        let mut a = self.alloc_edge(s, m, e.depth + 1, false, false);
        let mut b = self.alloc_edge(m, en, e.depth + 1, false, false);
        a.own_edge = pe.own_edge;
        b.own_edge = pe.own_edge;
        a.own_vertex = pe.own_vertex;
        b.own_vertex = pe.own_edge;
        (a, b, p)
    }

    fn split_quad(&mut self, sub: SubPatch) {
        self.resolve_edge_factors(&sub);
        let t = |s: &Self, i: usize| s.edges[sub.edges[i].edge].t;
        let ms = |s: &Self, i: usize| s.edges[sub.edges[i].edge].must_split();
        let (t0, t1, t2, t3) = (t(self, 0), t(self, 1), t(self, 2), t(self, 3));
        let (min_u, max_u) = (t0.min(t2), t0.max(t2));
        let (min_v, max_v) = (t3.min(t1), t3.max(t1));
        let mut split_u = ms(self, 0) || ms(self, 2) || (min_u >= 2 && min_v > DSPLIT_MAX_SEGMENTS && max_v / min_v > 1);
        let mut split_v = ms(self, 3) || ms(self, 1) || (min_v >= 2 && min_u > DSPLIT_MAX_SEGMENTS && max_u / min_u > 1);
        // Cycles は整数の割り算の結果を 1.5 と比べる（max / min > 1.5 は max / min >= 2 と同じ）
        if split_u && split_v {
            let bias = DSPLIT_BIAS;
            let l = |i: usize| self.edges[sub.edges[i].edge].length;
            if (l(0) + l(2)) * bias >= l(1) + l(3) {
                split_v = false;
            } else {
                split_u = false;
            }
        }
        if !split_u && !split_v {
            self.alloc_subpatch(sub);
            return;
        }
        let (t0, t1, t2, t3) = (t(self, 0), t(self, 1), t(self, 2), t(self, 3));
        if (split_u && (t0 == 1 || t2 == 1)) || (!split_u && (t1 == 1 || t3 == 1)) {
            self.split_quad_into_triangles(sub);
            return;
        }
        let mut a = sub.clone();
        let mut b = sub.clone();
        for i in 0..4 {
            a.edges[i].own_edge = false;
            a.edges[i].own_vertex = false;
            b.edges[i].own_edge = false;
            b.edges[i].own_vertex = false;
        }
        // 分ける向きごとの番号
        let (i0, i1, a_split, b_split, uva, uvb, uvc, uvd);
        if split_u {
            (i0, i1) = (0, 2);
            a.edges[3].own_edge = sub.edges[3].own_edge;
            a.edges[3].own_vertex = sub.edges[3].own_vertex;
            b.edges[1].own_edge = sub.edges[1].own_edge;
            b.edges[1].own_vertex = sub.edges[1].own_vertex;
            (a_split, b_split) = (1, 3);
            // uv_a = a.uvs[2], uv_b = a.uvs[1], uv_c = b.uvs[3], uv_d = b.uvs[0]
            (uva, uvb, uvc, uvd) = ((true, 2), (true, 1), (false, 3), (false, 0));
        } else {
            (i0, i1) = (3, 1);
            a.edges[2].own_edge = sub.edges[2].own_edge;
            a.edges[2].own_vertex = sub.edges[2].own_vertex;
            b.edges[0].own_edge = sub.edges[0].own_edge;
            b.edges[0].own_vertex = sub.edges[0].own_vertex;
            (a_split, b_split) = (0, 2);
            (uva, uvb, uvc, uvd) = ((true, 1), (true, 0), (false, 2), (false, 3));
        }
        let get = |x: &SubPatch, y: &SubPatch, k: (bool, usize)| if k.0 { x.uvs[k.1] } else { y.uvs[k.1] };
        let (ua, ub, uc, ud) = (get(&a, &b, uva), get(&a, &b, uvb), get(&a, &b, uvc), get(&a, &b, uvd));
        // sub_across_0 を uv_d → uv_b、sub_across_1 を uv_a → uv_c で分ける
        let (a0, b0, uv0) = self.split_edge(sub.ptex, sub.edges[i0], ud, ub);
        let (b1, a1, uv1) = self.split_edge(sub.ptex, sub.edges[i1], ua, uc);
        a.edges[i0] = a0;
        b.edges[i0] = b0;
        b.edges[i1] = b1;
        a.edges[i1] = a1;
        // uv_a = uv1, uv_b = uv0, uv_c = uv1, uv_d = uv0
        let mut set = |k: (bool, usize), v: V2| if k.0 { a.uvs[k.1] = v } else { b.uvs[k.1] = v };
        set(uva, uv1);
        set(uvb, uv0);
        set(uvc, uv1);
        set(uvd, uv0);
        let depth = if split_u {
            self.e(&sub.edges[1]).depth.max(self.e(&sub.edges[3]).depth)
        } else {
            self.e(&sub.edges[0]).depth.max(self.e(&sub.edges[2]).depth)
        };
        let (m0, m1) = (self.pe_mid(&sub.edges[i0]), self.pe_mid(&sub.edges[i1]));
        a.edges[a_split] = self.alloc_edge(m0, m1, depth, true, false);
        b.edges[b_split] = self.alloc_edge(m1, m0, depth, true, false);
        let ei = a.edges[a_split].edge;
        self.assign_edge_factor(ei, sub.ptex, uv0, uv1, false);
        self.split_quad(a);
        self.split_quad(b);
    }

    fn split_quad_into_triangles(&mut self, sub: SubPatch) {
        let mut a = sub.clone();
        let mut b = sub.clone();
        a.tri = true;
        b.tri = true;
        for i in 0..4 {
            a.edges[i].own_edge = false;
            a.edges[i].own_vertex = false;
            b.edges[i].own_edge = false;
            b.edges[i].own_vertex = false;
        }
        let depth = (0..4).map(|i| self.e(&sub.edges[i]).depth).max().unwrap();
        a.edges[0] = sub.edges[0];
        a.edges[1] = sub.edges[1];
        a.uvs = [sub.uvs[0], sub.uvs[1], sub.uvs[2], sub.uvs[3]];
        let (s2, s0) = (self.pe_start(&sub.edges[2]), self.pe_start(&sub.edges[0]));
        a.edges[2] = self.alloc_edge(s2, s0, depth, true, false);
        b.edges[1] = sub.edges[2];
        b.edges[2] = sub.edges[3];
        b.uvs = [sub.uvs[0], sub.uvs[2], sub.uvs[3], sub.uvs[3]];
        b.edges[0] = self.alloc_edge(s0, s2, depth, true, false);
        let ei = b.edges[0].edge;
        self.assign_edge_factor(ei, sub.ptex, sub.uvs[0], sub.uvs[2], false);
        self.split_triangle(a);
        self.split_triangle(b);
    }

    fn split_triangle(&mut self, sub: SubPatch) {
        self.resolve_edge_factors(&sub);
        let ms = |s: &Self, i: usize| s.edges[sub.edges[i].edge].must_split();
        if !(ms(self, 0) || ms(self, 1) || ms(self, 2)) {
            self.alloc_subpatch(sub);
            return;
        }
        let bias = DSPLIT_BIAS;
        let mut max_len = 0.0f32;
        let mut s0: i32 = -1;
        for i in 0..3 {
            let e = self.e(&sub.edges[i]);
            if e.must_split() && (s0 == -1 || e.length > max_len) {
                s0 = i as i32;
                max_len = e.length * bias;
            }
        }
        let s0 = s0 as usize;
        let mut a = sub.clone();
        let mut b = sub.clone();
        for i in 0..4 {
            a.edges[i].own_edge = false;
            a.edges[i].own_vertex = false;
            b.edges[i].own_edge = false;
            b.edges[i].own_vertex = false;
        }
        let (s1, s2) = ((s0 + 1) % 3, (s0 + 2) % 3);
        a.edges[2] = sub.edges[s2];
        b.edges[1] = sub.edges[s1];
        let (ea, eb, uv_split) = self.split_edge(sub.ptex, sub.edges[s0], sub.uvs[s0], sub.uvs[s1]);
        a.edges[0] = ea;
        b.edges[0] = eb;
        a.uvs[0] = sub.uvs[s0];
        a.uvs[1] = uv_split;
        a.uvs[2] = sub.uvs[s2];
        b.uvs[0] = uv_split;
        b.uvs[1] = sub.uvs[s1];
        b.uvs[2] = sub.uvs[s2];
        let vsplit = self.pe_mid(&sub.edges[s0]);
        let vopp = self.pe_start(&sub.edges[s2]);
        let depth = self.e(&sub.edges[s0]).depth + 1;
        a.edges[1] = self.alloc_edge(vsplit, vopp, depth, true, false);
        b.edges[2] = self.alloc_edge(vopp, vsplit, depth, true, false);
        let ei = a.edges[1].edge;
        self.assign_edge_factor(ei, sub.ptex, uv_split, sub.uvs[s2], false);
        self.split_triangle(a);
        self.split_triangle(b);
    }

    fn split_face_quad(&mut self, pm: &PolyMesh, f: usize) {
        let r = pm.face(f);
        let v = |i: usize| pm.corner_vert[r.start + i] as i32;
        let ptex = self.patches.ptex_offset[f] as usize;
        let depth = -1;
        let mut sub = SubPatch {
            ptex,
            tri: false,
            inner_off: 0,
            tri_off: 0,
            uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            edges: [PEdge::default(); 4],
        };
        sub.edges[0] = self.alloc_edge(v(0), v(1), depth, true, true);
        sub.edges[1] = self.alloc_edge(v(1), v(2), depth, true, true);
        sub.edges[2] = self.alloc_edge(v(2), v(3), depth, true, true);
        sub.edges[3] = self.alloc_edge(v(3), v(0), depth, true, true);
        for i in 0..4 {
            let ei = sub.edges[i].edge;
            self.edges[ei].t = DSPLIT_NON_UNIFORM;
        }
        self.split_quad(sub);
    }

    fn split_face_ngon(&mut self, pm: &PolyMesh, f: usize) {
        let r = pm.face(f);
        let k = r.len();
        let v2 = self.alloc_verts(1);
        let depth = 0;
        let mut edges = Vec::with_capacity(k);
        for c in 0..k {
            let v = pm.corner_vert[r.start + c] as i32;
            let vn = pm.corner_vert[r.start + (c + 1) % k] as i32;
            let pe = self.alloc_edge(v, vn, depth, true, true);
            if self.edges[pe.edge].mid == -1 {
                let m = self.alloc_verts(1);
                self.edges[pe.edge].mid = m;
            }
            edges.push(pe);
        }
        for c in 0..k {
            let ptex = self.patches.ptex_offset[f] as usize + c;
            let e3 = edges[(c + k - 1) % k];
            let e0 = edges[c];
            let v0 = self.pe_start(&e0);
            let v1 = self.pe_mid(&e0);
            let v3 = self.pe_mid(&e3);
            let mut sub = SubPatch {
                ptex,
                tri: false,
                inner_off: 0,
                tri_off: 0,
                uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                edges: [PEdge::default(); 4],
            };
            sub.edges[0] = self.alloc_edge(v0, v1, depth, false, false);
            sub.edges[1] = self.alloc_edge(v1, v2, depth, true, false);
            sub.edges[2] = self.alloc_edge(v2, v3, depth, true, c == 0);
            sub.edges[3] = self.alloc_edge(v3, v0, depth, false, false);
            sub.edges[0].own_edge = e0.own_edge;
            sub.edges[0].own_vertex = e0.own_vertex;
            sub.edges[3].own_edge = e3.own_edge;
            sub.edges[3].own_vertex = e3.own_edge;
            self.split_quad(sub);
        }
    }
}

/// 三角形に分けた結果
struct Diced {
    pos: Vec<V3>,
    nrm: Vec<V3>,
    tris: Vec<[i32; 3]>,
    /// 三角形の ptex の面と、角の ptex の UV
    tri_ptex: Vec<u32>,
    tri_uv: Vec<[V2; 3]>,
}

struct Dice<'a> {
    s: &'a Split<'a>,
    out: Diced,
    pm: &'a PolyMesh,
    /// シンプル（双一次）: 頂点の法線は細分化する前の頂点の法線を面の中で線形に補間する（Cycles は双一次の
    /// パッチでは頂点の法線の属性を補間し、微分からは求めない）
    base_vn: Option<Vec<V3>>,
}

impl<'a> Dice<'a> {
    fn map_uv(sub: &SubPatch, uv: V2) -> V2 {
        let r = if sub.tri {
            let w = 1.0 - uv[0] - uv[1];
            [w * sub.uvs[0][0] + uv[0] * sub.uvs[1][0] + uv[1] * sub.uvs[2][0], w * sub.uvs[0][1] + uv[0] * sub.uvs[1][1] + uv[1] * sub.uvs[2][1]]
        } else {
            let d0 = interp2(sub.uvs[0], sub.uvs[3], uv[1]);
            let d1 = interp2(sub.uvs[1], sub.uvs[2], uv[1]);
            interp2(d0, d1, uv[0])
        };
        [r[0].clamp(0.0, 1.0), r[1].clamp(0.0, 1.0)]
    }

    fn set_vertex(&mut self, sub: &SubPatch, index: i32, uv: V2) {
        let e = self.s.patches.eval(sub.ptex, uv[0], uv[1]);
        let n = match &self.base_vn {
            Some(vn) => {
                let (f, corner) = self.s.patches.ptex_face[sub.ptex];
                let r = self.pm.face(f as usize);
                let get = |i: usize| {
                    let n = vn[self.pm.corner_vert[r.start + i] as usize];
                    [n[0], n[1], n[2], 0.0]
                };
                let o = ptex_lerp(r.len(), corner as usize, &get, uv);
                [o[0], o[1], o[2]]
            }
            None => cross(e.dpdu, e.dpdv),
        };
        let n = if length(n) > 0.0 { normalize(n) } else { [0.0, 0.0, 1.0] };
        self.out.pos[index as usize] = e.p;
        self.out.nrm[index as usize] = n;
    }

    fn set_triangle(&mut self, sub: &SubPatch, ti: i32, v: [i32; 3], uv: [V2; 3]) {
        let i = ti as usize;
        self.out.tris[i] = v;
        self.out.tri_ptex[i] = sub.ptex as u32;
        self.out.tri_uv[i] = uv;
    }

    fn vert_along(&self, sub: &SubPatch, edge: usize, n: i32) -> i32 {
        let pe = &sub.edges[edge];
        let e = &self.s.edges[pe.edge];
        let n = if pe.reversed { e.t - n } else { n };
        e.vert_along(n)
    }
    fn vert_along_rev(&self, sub: &SubPatch, edge: usize, n: i32) -> i32 {
        let t = self.s.edges[sub.edges[edge].edge].t;
        self.vert_along(sub, edge, t - n)
    }
    fn t(&self, sub: &SubPatch, i: usize) -> i32 {
        self.s.edges[sub.edges[i].edge].t
    }
    fn start(&self, sub: &SubPatch, i: usize) -> i32 {
        self.s.pe_start(&sub.edges[i])
    }

    fn inner_tri(sub: &SubPatch, i: i32, j: i32) -> i32 {
        sub.inner_off + j * (j + 1) / 2 + i
    }

    fn grid_edge_vert(&self, sub: &SubPatch, edge: usize, n: i32) -> i32 {
        if sub.tri {
            let m = self.t(sub, 0).max(self.t(sub, 1)).max(self.t(sub, 2));
            let im = m - 2;
            return match edge {
                0 => Self::inner_tri(sub, n, n),
                1 => Self::inner_tri(sub, im - n, im),
                _ => Self::inner_tri(sub, 0, im - n),
            };
        }
        let mu = self.t(sub, 0).max(self.t(sub, 2));
        let mv = self.t(sub, 3).max(self.t(sub, 1));
        match edge {
            0 => sub.inner_off + n,
            1 => sub.inner_off + (mu - 2) + n * (mu - 1),
            2 => sub.inner_off + (mu - 1) * (mv - 2) + ((mu - 2) - n),
            _ => sub.inner_off + ((mv - 2) - n) * (mu - 1),
        }
    }

    fn len2(&self, a: i32, b: i32) -> f32 {
        let d = sub(self.out.pos[a as usize], self.out.pos[b as usize]);
        dot(d, d)
    }

    fn quad_set_sides(&mut self, sub: &SubPatch) {
        for edge in 0..4 {
            let t = self.t(sub, edge);
            let i0 = if sub.edges[edge].own_vertex { 0 } else { 1 };
            let i1 = if sub.edges[edge].own_edge { t } else { 1 };
            for i in i0..i1 {
                let f = i as f32 / t as f32;
                let uv = match edge {
                    0 => [f, 0.0],
                    1 => [1.0, f],
                    2 => [1.0 - f, 1.0],
                    _ => [0.0, 1.0 - f],
                };
                let vi = self.vert_along(sub, edge, i);
                self.set_vertex(sub, vi, Self::map_uv(sub, uv));
            }
        }
    }

    fn tri_set_sides(&mut self, sub: &SubPatch) {
        for edge in 0..3 {
            let t = self.t(sub, edge);
            let i0 = if sub.edges[edge].own_vertex { 0 } else { 1 };
            let i1 = if sub.edges[edge].own_edge { t } else { 1 };
            for i in i0..i1 {
                let f = i as f32 / t as f32;
                let uv = match edge {
                    0 => [f, 0.0],
                    1 => [1.0 - f, f],
                    _ => [0.0, 1.0 - f],
                };
                let vi = self.vert_along(sub, edge, i);
                self.set_vertex(sub, vi, Self::map_uv(sub, uv));
            }
        }
    }

    /// 2 列の点を三角形でつなぐ（短い対角線を選ぶ）。inner は内側の格子（または左の辺）
    #[allow(clippy::too_many_arguments)]
    fn stitch(
        &mut self,
        sub: &SubPatch,
        ti: &mut i32,
        inner_t: i32,
        outer_t: i32,
        inner_v: &dyn Fn(&Self, i32) -> i32,
        outer_v: &dyn Fn(&Self, i32) -> i32,
        mut inner_uv: V2,
        mut outer_uv: V2,
        inner_step: V2,
        outer_step: V2,
    ) {
        let (mut i, mut j) = (0, 0);
        while i < inner_t || j < outer_t {
            let v0 = inner_v(self, i);
            let v1 = outer_v(self, j);
            let uv0 = Self::map_uv(sub, inner_uv);
            let uv1 = Self::map_uv(sub, outer_uv);
            let (v2, uv2);
            if j == outer_t {
                i += 1;
                v2 = inner_v(self, i);
                inner_uv = [inner_uv[0] + inner_step[0], inner_uv[1] + inner_step[1]];
                uv2 = Self::map_uv(sub, inner_uv);
            } else if i == inner_t {
                j += 1;
                v2 = outer_v(self, j);
                outer_uv = [outer_uv[0] + outer_step[0], outer_uv[1] + outer_step[1]];
                uv2 = Self::map_uv(sub, outer_uv);
            } else {
                let v2a = outer_v(self, j + 1);
                let v2b = inner_v(self, i + 1);
                if self.len2(v0, v2a) < self.len2(v1, v2b) {
                    v2 = v2a;
                    outer_uv = [outer_uv[0] + outer_step[0], outer_uv[1] + outer_step[1]];
                    uv2 = Self::map_uv(sub, outer_uv);
                    j += 1;
                } else {
                    v2 = v2b;
                    inner_uv = [inner_uv[0] + inner_step[0], inner_uv[1] + inner_step[1]];
                    uv2 = Self::map_uv(sub, inner_uv);
                    i += 1;
                }
            }
            self.set_triangle(sub, *ti, [v0, v1, v2], [uv0, uv1, uv2]);
            *ti += 1;
        }
    }

    fn add_triangle_strip(&mut self, sub: &SubPatch, left: usize, right: usize) {
        let lt = self.t(sub, left);
        let rt = self.t(sub, right);
        let (luv, ruv, lstep, rstep) = if right == 0 {
            ([0.0, 1.0], [0.0, 0.0], [1.0 / lt as f32, 0.0], [1.0 / rt as f32, 0.0])
        } else {
            ([0.0, 0.0], [1.0, 0.0], [0.0, 1.0 / lt as f32], [0.0, 1.0 / rt as f32])
        };
        let mut ti = sub.tri_off;
        let lf = move |s: &Self, n: i32| s.vert_along_rev(sub, left, n);
        let rf = move |s: &Self, n: i32| s.vert_along(sub, right, n);
        self.stitch(sub, &mut ti, lt, rt, &lf, &rf, luv, ruv, lstep, rstep);
    }

    fn quad_dice(&mut self, sub: &SubPatch) {
        let mu = self.t(sub, 0).max(self.t(sub, 2));
        let mv = self.t(sub, 3).max(self.t(sub, 1));
        if mv == 1 {
            self.add_triangle_strip(sub, 2, 0);
            return;
        }
        if mu == 1 {
            self.add_triangle_strip(sub, 3, 1);
            return;
        }
        let du = 1.0 / mu as f32;
        let dv = 1.0 / mv as f32;
        let off = sub.inner_off;
        let mut ti = sub.tri_off;
        for j in 1..mv {
            for i in 1..mu {
                let (u, v) = (i as f32 * du, j as f32 * dv);
                let center = off + (i - 1) + (j - 1) * (mu - 1);
                self.set_vertex(sub, center, Self::map_uv(sub, [u, v]));
                if i < mu - 1 && j < mv - 1 {
                    let i1 = off + (i - 1) + (j - 1) * (mu - 1);
                    let i2 = off + i + (j - 1) * (mu - 1);
                    let i3 = off + i + j * (mu - 1);
                    let i4 = off + (i - 1) + j * (mu - 1);
                    let uv1 = Self::map_uv(sub, [u, v]);
                    let uv2 = Self::map_uv(sub, [u + du, v]);
                    let uv3 = Self::map_uv(sub, [u + du, v + dv]);
                    let uv4 = Self::map_uv(sub, [u, v + dv]);
                    self.set_triangle(sub, ti, [i1, i2, i3], [uv1, uv2, uv3]);
                    self.set_triangle(sub, ti + 1, [i1, i3, i4], [uv1, uv3, uv4]);
                    ti += 2;
                }
            }
        }
        for edge in 0..4 {
            let outer_t = self.t(sub, edge);
            let inner_t = if edge % 2 == 0 { mu - 2 } else { mv - 2 };
            let ot = outer_t as f32;
            let (iuv, ouv, istep, ostep) = match edge {
                0 => ([du, dv], [0.0, 0.0], [du, 0.0], [1.0 / ot, 0.0]),
                1 => ([1.0 - du, dv], [1.0, 0.0], [0.0, dv], [0.0, 1.0 / ot]),
                2 => ([1.0 - du, 1.0 - dv], [1.0, 1.0], [-du, 0.0], [-1.0 / ot, 0.0]),
                _ => ([du, 1.0 - dv], [0.0, 1.0], [0.0, -dv], [0.0, -1.0 / ot]),
            };
            let inf = move |s: &Self, n: i32| s.grid_edge_vert(sub, edge, n);
            let ouf = move |s: &Self, n: i32| s.vert_along(sub, edge, n);
            self.stitch(sub, &mut ti, inner_t, outer_t, &inf, &ouf, iuv, ouv, istep, ostep);
        }
    }

    fn tri_dice(&mut self, sub: &SubPatch) {
        let (t0, t1, t2) = (self.t(sub, 0), self.t(sub, 1), self.t(sub, 2));
        let m = t0.max(t1).max(t2);
        let d = 1.0 / (m + 1) as f32;
        let mut ti = sub.tri_off;
        let mu = |uv: V2| Self::map_uv(sub, uv);
        if m == 1 {
            let v = [self.start(sub, 0), self.start(sub, 1), self.start(sub, 2)];
            self.set_triangle(sub, ti, v, [mu([0.0, 0.0]), mu([1.0, 0.0]), mu([0.0, 1.0])]);
            return;
        }
        if m == 2 {
            let ts = [t0, t1, t2];
            let mut num_split = 0;
            let mut s0: i32 = -1;
            for (i, &tt) in ts.iter().enumerate() {
                if tt == 2 {
                    num_split += 1;
                    if s0 == -1 {
                        s0 = i as i32;
                    }
                }
            }
            if s0 == 0 && t2 == 2 {
                s0 = 2;
            }
            let s0 = s0 as usize;
            let (s1, s2) = ((s0 + 1) % 3, (s0 + 2) % 3);
            let v = [self.start(sub, 0), self.start(sub, 1), self.start(sub, 2)];
            let mv = [self.vert_along(sub, 0, 1), self.vert_along(sub, 1, 1), self.vert_along(sub, 2, 1)];
            let uv = [mu([0.0, 0.0]), mu([1.0, 0.0]), mu([0.0, 1.0])];
            let muv = [mu([0.5, 0.0]), mu([0.5, 0.5]), mu([0.0, 0.5])];
            if num_split == 3 {
                self.set_triangle(sub, ti, [v[0], mv[0], mv[2]], [uv[0], muv[0], muv[2]]);
                self.set_triangle(sub, ti + 1, [v[1], mv[1], mv[0]], [uv[1], muv[1], muv[0]]);
                self.set_triangle(sub, ti + 2, [v[2], mv[2], mv[1]], [uv[2], muv[2], muv[1]]);
                self.set_triangle(sub, ti + 3, [mv[0], mv[1], mv[2]], [muv[0], muv[1], muv[2]]);
            } else {
                self.set_triangle(sub, ti, [v[s0], mv[s0], v[s2]], [uv[s0], muv[s0], uv[s2]]);
                if num_split == 1 {
                    self.set_triangle(sub, ti + 1, [mv[s0], v[s1], v[s2]], [muv[s0], uv[s1], uv[s2]]);
                } else {
                    self.set_triangle(sub, ti + 1, [mv[s0], v[s1], mv[s1]], [muv[s0], uv[s1], muv[s1]]);
                    self.set_triangle(sub, ti + 2, [mv[s0], mv[s1], v[s2]], [muv[s0], muv[s1], uv[s2]]);
                }
            }
            return;
        }
        let im = m - 2;
        for j in 0..im {
            for i in 0..=j {
                let (inx, jn) = (i + 1, j + 1);
                let base = [d, d];
                let at = |a: i32, b: i32| mu([base[0] + a as f32 * d, base[1] + b as f32 * d]);
                let v0 = Self::inner_tri(sub, i, j);
                let v1 = Self::inner_tri(sub, inx, jn);
                let v2 = Self::inner_tri(sub, i, jn);
                let uv0 = at(i, j - i);
                let uv1 = at(inx, j - i);
                let uv2 = at(i, jn - i);
                self.set_vertex(sub, v0, uv0);
                if j == im - 1 {
                    self.set_vertex(sub, v1, uv1);
                    self.set_vertex(sub, v2, uv2);
                }
                self.set_triangle(sub, ti, [v0, v1, v2], [uv0, uv1, uv2]);
                ti += 1;
                if i < j {
                    let v3 = Self::inner_tri(sub, inx, j);
                    let uv3 = at(inx, j - inx);
                    self.set_vertex(sub, v3, uv3);
                    self.set_triangle(sub, ti, [v0, v3, v1], [uv0, uv3, uv1]);
                    ti += 1;
                }
            }
        }
        for edge in 0..3 {
            let outer_t = self.t(sub, edge);
            let ot = outer_t as f32;
            let (iuv, ouv, istep, ostep) = match edge {
                0 => ([d, d], [0.0, 0.0], [d, 0.0], [1.0 / ot, 0.0]),
                1 => ([1.0 - 2.0 * d, d], [1.0, 0.0], [-d, d], [-1.0 / ot, 1.0 / ot]),
                _ => ([d, 1.0 - 2.0 * d], [0.0, 1.0], [0.0, -d], [0.0, -1.0 / ot]),
            };
            let inf = move |s: &Self, n: i32| s.grid_edge_vert(sub, edge, n);
            let ouf = move |s: &Self, n: i32| s.vert_along(sub, edge, n);
            self.stitch(sub, &mut ti, im, outer_t, &inf, &ouf, iuv, ouv, istep, ostep);
        }
    }
}

/// 適応的な細分化。pm は細分化する前のメッシュ（ローカル座標）。結果は三角形の PolyMesh（頂点の法線つき）
pub fn tessellate(pm: &PolyMesh, patches: &Patches, p: &DiceParams) -> PolyMesh {
    let nbase = pm.nv();
    let mut sp = Split {
        p,
        patches,
        subpatches: Vec::new(),
        owned_verts: vec![false; nbase],
        edges: Vec::new(),
        edge_map: HashMap::new(),
        num_verts: nbase as i32,
        num_tris: 0,
    };
    let t_split = std::time::Instant::now();
    for f in 0..pm.nf() {
        if pm.face(f).len() == 4 {
            sp.split_face_quad(pm, f);
        } else if pm.face(f).len() >= 3 {
            sp.split_face_ngon(pm, f);
        }
    }
    let prof = std::env::var("BLENDRT_PROF").is_ok();
    if prof {
        eprintln!("  split {:.3}", t_split.elapsed().as_secs_f64());
    }
    let tt = std::time::Instant::now();
    let nv = sp.num_verts as usize;
    let nt = sp.num_tris as usize;
    let subs = std::mem::take(&mut sp.subpatches);
    let mut d = Dice {
        pm,
        base_vn: if patches.linear { Some(vertex_normals(pm)) } else { None },
        s: &sp,
        out: Diced {
            pos: vec![[0.0; 3]; nv],
            nrm: vec![[0.0, 0.0, 1.0]; nv],
            tris: vec![[0; 3]; nt],
            tri_ptex: vec![0; nt],
            tri_uv: vec![[[0.0; 2]; 3]; nt],
        },
    };
    // 辺の点を先に（三角形の分け方がその位置で決まるので）
    for sub in &subs {
        if sub.tri {
            d.tri_set_sides(sub);
        } else {
            d.quad_set_sides(sub);
        }
    }
    for sub in &subs {
        if sub.tri {
            d.tri_dice(sub);
        } else {
            d.quad_dice(sub);
        }
    }
    let out = d.out;
    if prof {
        eprintln!("  dice {:.3}", tt.elapsed().as_secs_f64());
    }

    // --- PolyMesh にする（UV・属性の補間は三角形ごとに独立なので並列に） ---
    use rayon::prelude::*;
    let (tri_ptex, tri_uv) = (&out.tri_ptex, &out.tri_uv);
    let face_off: Vec<u32> = (0..=nt as u32).map(|t| 3 * t).collect();
    let corner_vert: Vec<u32> = out.tris.iter().flat_map(|t| t.map(|v| v as u32)).collect();
    let face_of = |t: usize| patches.ptex_face[tri_ptex[t] as usize].0 as usize;
    let face_mat: Vec<_> = (0..nt).map(|t| pm.face_mat[face_of(t)]).collect();
    let face_smooth: Vec<bool> = (0..nt).map(|t| pm.face_smooth[face_of(t)]).collect();
    // 三角形 t の角 j の値を、元の面のコーナー（面の中の番号 → 値）から線形に補間する
    let lerp_corner = |t: usize, j: usize, get: &dyn Fn(usize, usize) -> [f32; 4]| -> [f32; 4] {
        let (f, corner) = patches.ptex_face[tri_ptex[t] as usize];
        let r = pm.face(f as usize);
        ptex_lerp(r.len(), corner as usize, &|i| get(r.start, i), tri_uv[t][j])
    };
    let (lerp_corner, face_of) = (&lerp_corner, &face_of);
    let uv: Option<Vec<V2>> = pm.uv.as_ref().map(|src| {
        (0..nt)
            .into_par_iter()
            .flat_map_iter(|t| {
                (0..3).map(move |j| {
                    if patches.smooth_uv {
                        let st = tri_uv[t][j];
                        patches.eval(tri_ptex[t] as usize, st[0], st[1]).uv.unwrap_or([0.0, 0.0])
                    } else {
                        let o = lerp_corner(t, j, &|s0, i| {
                            let q = src[s0 + i];
                            [q[0], q[1], 0.0, 0.0]
                        });
                        [o[0], o[1]]
                    }
                })
            })
            .collect()
    });
    let attrs: Vec<PAttr> = pm
        .attrs
        .iter()
        .map(|a| {
            let data = (0..nt)
                .into_par_iter()
                .flat_map_iter(|t| {
                    (0..3).map(move |j| match a.domain {
                        0 => lerp_corner(t, j, &|s0, i| a.data[pm.corner_vert[s0 + i] as usize]),
                        3 => lerp_corner(t, j, &|s0, i| a.data[s0 + i]),
                        _ => a.data.get(face_of(t)).copied().unwrap_or([0.0; 4]),
                    })
                })
                .collect();
            PAttr { data, domain: 3, ..a.clone() }
        })
        .collect();
    PolyMesh {
        pos: out.pos,
        face_off,
        corner_vert,
        face_mat,
        face_smooth,
        uv,
        attrs,
        slots: pm.slots.clone(),
        vert_normals: Some(out.nrm),
        texspace: Some(pm.texspace.unwrap_or_else(|| texspace_of(pm.pos.iter().copied()))),
        ..Default::default()
    }
}

/// ptex の面の中で線形に補間する（四角形は双一次、n 角形はコーナー・辺の中点・中心の四角形。Cycles の
/// subd/interpolation.cpp と同じ）。k は面の角の数、get はコーナーの番号（面の中）→ 値
fn ptex_lerp(k: usize, corner: usize, get: &dyn Fn(usize) -> [f32; 4], st: V2) -> [f32; 4] {
    let (s, t) = (st[0], st[1]);
    let (v0, v1, v2, v3);
    if k == 4 {
        (v0, v1, v2, v3) = (get(0), get(1), get(2), get(3));
    } else {
        let avg = |a: [f32; 4], b: [f32; 4]| [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2]), 0.5 * (a[3] + b[3])];
        let c = get(corner);
        let mut ctr = [0.0f32; 4];
        for i in 0..k {
            let x = get(i);
            for q in 0..4 {
                ctr[q] += x[q] / k as f32;
            }
        }
        (v0, v1, v2, v3) = (c, avg(c, get((corner + 1) % k)), ctr, avg(c, get((corner + k - 1) % k)));
    }
    let mut o = [0.0f32; 4];
    for q in 0..4 {
        let a = v0[q] + (v1[q] - v0[q]) * s;
        let b = v3[q] + (v2[q] - v3[q]) * s;
        o[q] = a + (b - a) * t;
    }
    o
}

/// Blender の頂点の法線（面法線をコーナーの角度で重み付けした和）。ローカル座標
fn vertex_normals(pm: &PolyMesh) -> Vec<V3> {
    let mut vn = vec![[0.0f32; 3]; pm.nv()];
    for f in 0..pm.nf() {
        let r = pm.face(f);
        let (s, e) = (r.start, r.end);
        if e - s < 3 {
            continue;
        }
        let p = |c: usize| pm.pos[pm.corner_vert[c] as usize];
        let mut n = [0.0f32; 3];
        for c in s..e {
            let (a, b) = (p(c), p(if c + 1 == e { s } else { c + 1 }));
            n[0] += (a[1] - b[1]) * (a[2] + b[2]);
            n[1] += (a[2] - b[2]) * (a[0] + b[0]);
            n[2] += (a[0] - b[0]) * (a[1] + b[1]);
        }
        if length(n) == 0.0 {
            continue;
        }
        let n = normalize(n);
        for c in s..e {
            let d1 = normalize(sub(p(if c == s { e - 1 } else { c - 1 }), p(c)));
            let d2 = normalize(sub(p(if c + 1 == e { s } else { c + 1 }), p(c)));
            let ang = dot(d1, d2).clamp(-1.0, 1.0).acos();
            let v = pm.corner_vert[c] as usize;
            vn[v] = add(vn[v], mul(n, ang));
        }
    }
    vn.iter().map(|&n| if length(n) > 0.0 { normalize(n) } else { n }).collect()
}

#[cfg(test)]
mod tests {
    use super::super::AdaptiveSpec;
    use super::super::subdiv::Adaptive;
    use super::*;

    fn mesh(pos: Vec<V3>, faces: &[&[u32]]) -> PolyMesh {
        let mut face_off = vec![0u32];
        let mut corner_vert = Vec::new();
        for f in faces {
            corner_vert.extend_from_slice(f);
            face_off.push(corner_vert.len() as u32);
        }
        let nf = faces.len();
        PolyMesh { pos, face_off, corner_vert, face_mat: vec![0; nf], face_smooth: vec![true; nf], ..Default::default() }
    }

    fn cube() -> PolyMesh {
        let pos = vec![[-1., -1., -1.], [1., -1., -1.], [1., 1., -1.], [-1., 1., -1.], [-1., -1., 1.], [1., -1., 1.], [1., 1., 1.], [-1., 1., 1.]];
        mesh(pos, &[&[0, 3, 2, 1], &[4, 5, 6, 7], &[0, 1, 5, 4], &[1, 2, 6, 5], &[2, 3, 7, 6], &[3, 0, 4, 7]])
    }

    /// 六角柱（n 角形のふた）
    fn prism() -> PolyMesh {
        let mut pos = Vec::new();
        for z in [-1.0f32, 1.0] {
            for i in 0..6 {
                let a = i as f32 * std::f32::consts::PI / 3.0;
                pos.push([a.cos(), a.sin(), z]);
            }
        }
        let sides: Vec<[u32; 4]> = (0..6u32).map(|i| [i, (i + 1) % 6, (i + 1) % 6 + 6, i + 6]).collect();
        let mut faces: Vec<&[u32]> = sides.iter().map(|s| &s[..]).collect();
        let bottom = [5u32, 4, 3, 2, 1, 0];
        let top = [6u32, 7, 8, 9, 10, 11];
        faces.push(&bottom);
        faces.push(&top);
        mesh(pos, &faces)
    }

    fn adaptive(catmull: bool) -> Adaptive {
        Adaptive::new(&AdaptiveSpec { catmull, uv_smooth: 4, boundary_smooth: 0, use_creases: true, pixel: false, size: 0.1 })
    }

    fn params(rate: f32) -> DiceParams {
        DiceParams { dicing_rate: rate, max_level: 12, camera: None }
    }

    fn close(a: V3, b: V3, eps: f32) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < eps)
    }

    /// 閉じたメッシュを分けた三角形は、どの辺も 2 つの三角形が使う（割れ目がない）
    fn assert_watertight(t: &PolyMesh) {
        let mut count: HashMap<(u32, u32), i32> = HashMap::new();
        for f in 0..t.nf() {
            let r = t.face(f);
            assert_eq!(r.len(), 3);
            for k in 0..3 {
                let (a, b) = (t.corner_vert[r.start + k], t.corner_vert[r.start + (k + 1) % 3]);
                assert_ne!(a, b, "つぶれた三角形");
                *count.entry(if a < b { (a, b) } else { (b, a) }).or_default() += 1;
            }
        }
        let bad = count.values().filter(|&&c| c != 2).count();
        assert_eq!(bad, 0, "2 つの三角形で共有されない辺が {bad} 本");
    }

    #[test]
    fn extraordinary_corner_is_on_limit_surface() {
        // 立方体の角（辺が 3 本）の極限の位置は (n² v + 4 Σ 隣 + Σ 対角) / (n (n + 5)) = (0.5, 0.5, 0.5)
        let pm = cube();
        let a = adaptive(true);
        let p = Patches::build(&pm, &a.opts, true);
        // 上の面 [4, 5, 6, 7] のコーナー 2 が頂点 6 (1, 1, 1)
        let e = p.eval(p.ptex_offset[1] as usize, 1.0, 1.0);
        assert!(close(e.p, [0.5, 0.5, 0.5], 1e-3), "{:?}", e.p);
        // 面の中心は対称なので面の法線の上
        let c = p.eval(p.ptex_offset[1] as usize, 0.5, 0.5);
        assert!(c.p[0].abs() < 1e-5 && c.p[1].abs() < 1e-5 && c.p[2] > 0.5, "{:?}", c.p);
        let n = normalize(cross(c.dpdu, c.dpdv));
        assert!(close(n, [0.0, 0.0, 1.0], 1e-4), "{:?}", n);
    }

    #[test]
    fn regular_vertex_is_on_limit_surface() {
        // 6×6 の頂点の格子（高さはでこぼこ）。内側の頂点（辺が 4 本）の極限は (16 v + 4 Σ 隣 + Σ 対角) / 36
        let h = |i: i32, j: i32| ((i * 7 + j * 3) % 5) as f32 * 0.1;
        let mut pos = Vec::new();
        for j in 0..6 {
            for i in 0..6 {
                pos.push([i as f32, j as f32, h(i, j)]);
            }
        }
        let quads: Vec<[u32; 4]> =
            (0..5u32).flat_map(|j| (0..5u32).map(move |i| [j * 6 + i, j * 6 + i + 1, (j + 1) * 6 + i + 1, (j + 1) * 6 + i])).collect();
        let faces: Vec<&[u32]> = quads.iter().map(|q| &q[..]).collect();
        let pm = mesh(pos, &faces);
        let p = Patches::build(&pm, &adaptive(true).opts, true);
        // 面 (2, 2) のコーナー 0 は頂点 (2, 2)
        let e = p.eval(p.ptex_offset[2 * 5 + 2] as usize, 0.0, 0.0);
        let (i, j) = (2, 2);
        let mut z = 16.0 * h(i, j);
        for (di, dj) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            z += 4.0 * h(i + di, j + dj);
        }
        for (di, dj) in [(1, 1), (-1, 1), (1, -1), (-1, -1)] {
            z += h(i + di, j + dj);
        }
        assert!(close(e.p, [2.0, 2.0, z / 36.0], 1e-5), "{:?} {}", e.p, z / 36.0);
    }

    #[test]
    fn tessellation_is_watertight() {
        for catmull in [true, false] {
            for pm in [cube(), prism()] {
                let a = adaptive(catmull);
                let p = Patches::build(&pm, &a.opts, catmull);
                for rate in [0.05, 0.37, 3.0] {
                    let t = tessellate(&pm, &p, &params(rate));
                    assert!(t.nf() >= pm.nf() * 2);
                    assert_watertight(&t);
                }
            }
        }
    }

    #[test]
    fn linear_patches_keep_the_flat_faces() {
        // シンプル: 分けた点は元の面の上にあり、頂点の法線は元の頂点の法線を補間したもの（角は (1, 1, 1) の向き）
        let pm = cube();
        let p = Patches::build(&pm, &adaptive(false).opts, false);
        let t = tessellate(&pm, &p, &params(0.25));
        let vn = t.vert_normals.as_ref().unwrap();
        for (q, n) in t.pos.iter().zip(vn) {
            assert!(q.iter().any(|c| (c.abs() - 1.0).abs() < 1e-5), "面の上にない {q:?}");
            if q.iter().all(|c| (c.abs() - 1.0).abs() < 1e-5) {
                let s = 1.0 / 3f32.sqrt();
                assert!(close(*n, q.map(|c| c * s), 1e-4), "角の法線 {n:?}");
            }
        }
        assert_eq!(t.texspace, Some(texspace_of(pm.pos.iter().copied())));
    }
}
