//! ライトツリー（段階 9）: 光源と発光三角形を、位置の箱と向きの円錐でまとめた二分木にする。
//! シェーダーは受ける点から見た「重要度」に比例して子を選びながら根から葉へ下り、
//! 葉の中の光源を 1 つ選ぶ（Cycles の light_tree.cpp / tree.h と同じ考え方。
//! Conty & Kulla 2018 "Importance Sampling of Many Lights with Adaptive Tree Splitting"）。
//! Cycles の部分:
//!   SPDX-FileCopyrightText: 2011-2022 Blender Foundation
//!   SPDX-License-Identifier: Apache-2.0

use crate::math::{add, cross, dot, length, mul, normalize, sub, V3};
use std::f32::consts::{FRAC_PI_2, PI};

/// 葉に入れる光源の数の上限（Cycles と同じ 8）
pub const MAX_IN_LEAF: usize = 8;
/// 分け方を探す区切りの数（Cycles と同じ 12）
const BUCKETS: usize = 12;

/// 向きの円錐: 軸 axis のまわり theta_o の中の向きの面が、さらに theta_e の広がりで光る
#[derive(Clone, Copy, Debug)]
pub struct Cone {
    pub axis: V3,
    pub theta_o: f32,
    pub theta_e: f32,
}

impl Cone {
    fn empty() -> Self {
        Cone { axis: [0.0, 0.0, 1.0], theta_o: -1.0, theta_e: 0.0 }
    }
    fn is_empty(&self) -> bool {
        self.theta_o < 0.0
    }
}

/// 2 つの円錐を含む円錐（Conty & Kulla の Algorithm 1）
fn cone_union(a: Cone, b: Cone) -> Cone {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let (a, b) = if b.theta_o > a.theta_o { (b, a) } else { (a, b) };
    let theta_e = a.theta_e.max(b.theta_e);
    let theta_d = dot(a.axis, b.axis).clamp(-1.0, 1.0).acos();
    if (theta_d + b.theta_o).min(PI) <= a.theta_o {
        return Cone { axis: a.axis, theta_o: a.theta_o, theta_e };
    }
    let theta_o = (a.theta_o + theta_d + b.theta_o) * 0.5;
    if theta_o >= PI {
        return Cone { axis: a.axis, theta_o: PI, theta_e };
    }
    let theta_r = theta_o - a.theta_o;
    // a.axis を b.axis の方へ theta_r だけ回す
    let w = cross(a.axis, b.axis);
    let axis = if length(w) < 1e-7 {
        a.axis
    } else {
        let w = normalize(w);
        let (s, c) = theta_r.sin_cos();
        // ロドリゲスの回転（w ⟂ a.axis）
        add(mul(a.axis, c), mul(cross(w, a.axis), s))
    };
    Cone { axis: normalize(axis), theta_o, theta_e }
}

/// 円錐の「向きの広がり」の重み（Conty & Kulla の M_Ω）
fn cone_measure(c: &Cone) -> f32 {
    if c.is_empty() {
        return 0.0;
    }
    let theta_w = (c.theta_o + c.theta_e).min(PI);
    let (so, co) = c.theta_o.sin_cos();
    2.0 * PI * (1.0 - co) + FRAC_PI_2 * (2.0 * theta_w * so - (c.theta_o - 2.0 * theta_w).cos() - 2.0 * c.theta_o * so + co)
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    min: V3,
    max: V3,
}

impl Bounds {
    fn empty() -> Self {
        Bounds { min: [f32::INFINITY; 3], max: [f32::NEG_INFINITY; 3] }
    }
    fn grow(&mut self, p: V3) {
        for k in 0..3 {
            self.min[k] = self.min[k].min(p[k]);
            self.max[k] = self.max[k].max(p[k]);
        }
    }
    fn merge(&mut self, b: &Bounds) {
        self.grow(b.min);
        self.grow(b.max);
    }
    fn valid(&self) -> bool {
        self.min[0] <= self.max[0]
    }
    fn area(&self) -> f32 {
        if !self.valid() {
            return 0.0;
        }
        let d = sub(self.max, self.min);
        2.0 * (d[0] * d[1] + d[1] * d[2] + d[2] * d[0])
    }
}

/// 木に入れる光源 1 つ
#[derive(Clone, Copy, Debug)]
pub struct Prim {
    pub bmin: V3,
    pub bmax: V3,
    pub centroid: V3,
    pub cone: Cone,
    /// 光の強さの目安（受ける点から見た放射強度の最大）
    pub energy: f32,
    /// ライトリンクの「照らすライトセット」（bit k = セット k の受け手を照らす）
    pub mask: u64,
    /// シェーダーに渡す中身（種類と番号など）
    pub payload: u32,
}

impl Prim {
    pub fn new(points: &[V3], cone: Cone, energy: f32, mask: u64, payload: u32) -> Self {
        let mut b = Bounds::empty();
        let mut c = [0.0; 3];
        for &p in points {
            b.grow(p);
            c = add(c, p);
        }
        Prim { bmin: b.min, bmax: b.max, centroid: mul(c, 1.0 / points.len() as f32), cone, energy, mask, payload }
    }
}

pub fn cone(axis: V3, theta_o: f32, theta_e: f32) -> Cone {
    Cone { axis: normalize(axis), theta_o, theta_e }
}

/// 節。葉なら first/count が光源の範囲、内側の節なら left/right が子
#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub bmin: V3,
    pub bmax: V3,
    pub cone: Cone,
    pub energy: f32,
    pub mask: u64,
    pub leaf: bool,
    /// 葉: 光源の先頭, 内側: 左の子
    pub a: u32,
    /// 葉: 光源の数, 内側: 右の子
    pub b: u32,
    pub parent: u32,
}

/// 木を作る。戻り値は（節, 並べ替えた光源の元の番号）。光源は葉ごとに連続して並ぶ
pub fn build(prims: &[Prim]) -> (Vec<Node>, Vec<u32>) {
    let mut order: Vec<u32> = (0..prims.len() as u32).collect();
    let mut nodes: Vec<Node> = Vec::new();
    if prims.is_empty() {
        return (nodes, order);
    }
    // 作業の山: (範囲の始め, 終わり, 親, 親の左右)
    let mut stack: Vec<(usize, usize, u32, bool)> = vec![(0, prims.len(), u32::MAX, false)];
    while let Some((s, e, parent, is_right)) = stack.pop() {
        let mut b = Bounds::empty();
        let mut cb = Bounds::empty();
        let mut cone = Cone::empty();
        let mut energy = 0.0;
        let mut mask = 0u64;
        for &i in &order[s..e] {
            let p = &prims[i as usize];
            b.grow(p.bmin);
            b.grow(p.bmax);
            cb.grow(p.centroid);
            cone = cone_union(cone, p.cone);
            energy += p.energy;
            mask |= p.mask;
        }
        let id = nodes.len() as u32;
        nodes.push(Node { bmin: b.min, bmax: b.max, cone, energy, mask, leaf: true, a: s as u32, b: (e - s) as u32, parent });
        if parent != u32::MAX {
            let pn = &mut nodes[parent as usize];
            if is_right {
                pn.b = id;
            } else {
                pn.a = id;
            }
        }
        let n = e - s;
        if n == 1 {
            continue;
        }
        let split = find_split(prims, &mut order[s..e], &b, &cb, cone, energy);
        let mid = match split {
            Some(m) => s + m,
            None if n <= MAX_IN_LEAF => continue,
            None => {
                // 分けても得にならないが葉に入りきらない: 一番長い軸の中央値で分ける
                let d = sub(cb.max, cb.min);
                let k = if d[0] >= d[1] && d[0] >= d[2] { 0 } else if d[1] >= d[2] { 1 } else { 2 };
                order[s..e].sort_by(|&x, &y| prims[x as usize].centroid[k].total_cmp(&prims[y as usize].centroid[k]));
                s + n / 2
            }
        };
        nodes[id as usize].leaf = false;
        stack.push((mid, e, id, true));
        stack.push((s, mid, id, false));
    }
    (nodes, order)
}

/// 区切りごとに数えた「箱の面積 × 円錐の広がり × 強さ」が最小になる分け方を探す。
/// 葉のままより安くなる分け方があれば、order を並べ替えて左の数を返す
fn find_split(prims: &[Prim], order: &mut [u32], b: &Bounds, cb: &Bounds, cone: Cone, energy: f32) -> Option<usize> {
    let n = order.len();
    let leaf_cost = energy * b.area().max(1e-12) * cone_measure(&cone);
    let ext = sub(b.max, b.min);
    let max_ext = ext[0].max(ext[1]).max(ext[2]);
    let mut best: Option<(f32, usize, usize)> = None; // (費用, 軸, 区切り)
    for k in 0..3 {
        let lo = cb.min[k];
        let w = cb.max[k] - lo;
        if !(w > 0.0) {
            continue;
        }
        let bucket = |p: &Prim| (((p.centroid[k] - lo) / w * BUCKETS as f32) as usize).min(BUCKETS - 1);
        let mut bb = [Bounds::empty(); BUCKETS];
        let mut bc = [Cone::empty(); BUCKETS];
        let mut be = [0f32; BUCKETS];
        let mut bn = [0usize; BUCKETS];
        for &i in order.iter() {
            let p = &prims[i as usize];
            let j = bucket(p);
            bb[j].grow(p.bmin);
            bb[j].grow(p.bmax);
            bc[j] = cone_union(bc[j], p.cone);
            be[j] += p.energy;
            bn[j] += 1;
        }
        // 長い軸ほど分けやすくする（Cycles と同じ調整）
        let reg = if ext[k] > 0.0 { max_ext / ext[k] } else { 1.0 };
        for cut in 1..BUCKETS {
            let (mut lb, mut rb) = (Bounds::empty(), Bounds::empty());
            let (mut lc, mut rc) = (Cone::empty(), Cone::empty());
            let (mut le, mut re) = (0.0, 0.0);
            let (mut ln, mut rn) = (0, 0);
            for j in 0..BUCKETS {
                if bn[j] == 0 {
                    continue;
                }
                if j < cut {
                    lb.merge(&bb[j]);
                    lc = cone_union(lc, bc[j]);
                    le += be[j];
                    ln += bn[j];
                } else {
                    rb.merge(&bb[j]);
                    rc = cone_union(rc, bc[j]);
                    re += be[j];
                    rn += bn[j];
                }
            }
            if ln == 0 || rn == 0 {
                continue;
            }
            let cost = reg * (le * lb.area() * cone_measure(&lc) + re * rb.area() * cone_measure(&rc));
            if best.is_none_or(|(c, _, _)| cost < c) {
                best = Some((cost, k, cut));
            }
        }
    }
    let (cost, k, cut) = best?;
    if n <= MAX_IN_LEAF && cost >= leaf_cost {
        return None;
    }
    let lo = cb.min[k];
    let w = cb.max[k] - lo;
    let left = |i: &u32| ((((prims[*i as usize].centroid[k] - lo) / w * BUCKETS as f32) as usize).min(BUCKETS - 1)) < cut;
    // 安定した並べ替えで左右に分ける
    let (l, r): (Vec<u32>, Vec<u32>) = order.iter().partition(|i| left(i));
    let m = l.len();
    order[..m].copy_from_slice(&l);
    order[m..].copy_from_slice(&r);
    if m == 0 || m == n {
        return None;
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn union_contains_both() {
        let a = cone([0.0, 0.0, 1.0], 0.0, FRAC_PI_2);
        let b = cone([1.0, 0.0, 0.0], 0.0, FRAC_PI_2);
        let c = cone_union(a, b);
        assert!((c.theta_o - PI / 4.0).abs() < 1e-5);
        let ca = dot(c.axis, a.axis).acos();
        let cb = dot(c.axis, b.axis).acos();
        assert!(ca <= c.theta_o + 1e-4 && cb <= c.theta_o + 1e-4);
    }

    #[test]
    fn builds_leaves_with_all_prims() {
        let mut ps = Vec::new();
        for i in 0..100 {
            let x = (i % 10) as f32;
            let y = (i / 10) as f32;
            ps.push(Prim::new(&[[x, y, 0.0]], cone([0.0, 0.0, -1.0], 0.0, FRAC_PI_2), 1.0 + i as f32, 1, i));
        }
        let (nodes, order) = build(&ps);
        let mut seen = vec![false; ps.len()];
        for n in &nodes {
            if n.leaf {
                assert!(n.b as usize <= MAX_IN_LEAF);
                for k in n.a..n.a + n.b {
                    seen[order[k as usize] as usize] = true;
                }
            } else {
                assert_eq!(nodes[n.a as usize].parent as usize, nodes.iter().position(|m| std::ptr::eq(m, n)).unwrap());
            }
        }
        assert!(seen.iter().all(|&s| s));
    }
}
