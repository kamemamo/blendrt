//! MikkTSpace タンジェント。Blender の intern/mikktspace/mikktspace.hh（C++ 版）の移植で、
//! Cycles が三角形メッシュに対して使うのと同じ入力（三角形ごとの角の位置・法線・UV）で計算する:
//!   SPDX-FileCopyrightText: 2011 Morten S. Mikkelsen
//!   SPDX-FileCopyrightText: 2022 Blender Authors
//!   SPDX-License-Identifier: Apache-2.0
//!
//! 面は三角形だけなので、四角形の分割や「片方だけ縮退した四角形」の扱いは要らない。
//! 並列化はしない（元の実装も 1 万面以下では逐次で、逐次のときと同じ結果になる）。

use std::collections::HashMap;

const UNSET: u32 = 0xffff_ffff;

type F3 = [f32; 3];

fn sub(a: F3, b: F3) -> F3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: F3, b: F3) -> F3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn mul(a: F3, s: f32) -> F3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: F3, b: F3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len2(a: F3) -> f32 {
    a[0] * a[0] + a[1] * a[1] + a[2] * a[2]
}
fn normalize(a: F3) -> F3 {
    let l = len2(a).sqrt();
    if l != 0.0 { mul(a, 1.0 / l) } else { a }
}
/// v を n に垂直な面に射影して正規化
fn project(n: F3, v: F3) -> F3 {
    normalize(sub(v, mul(n, dot(n, v))))
}
fn not_zero(x: f32) -> bool {
    x.abs() > f32::MIN_POSITIVE
}
fn pack(face: u32, vert: u32) -> u32 {
    (face << 2) | (vert & 3)
}
fn unpack(i: u32) -> (u32, u32) {
    (i >> 2, i & 3)
}

/// Cycles の util/math_fast.h の fast_acosf（OpenImageIO から。BSD-3-Clause, Copyright 2004 NVIDIA Corporation,
/// 2008-2014 Larry Gritz, 2009-2014 Sony Pictures Imageworks Inc., et al.）
fn fast_acosf(x: f32) -> f32 {
    let f = x.abs();
    let m = if f < 1.0 { 1.0 - (1.0 - f) } else { 1.0 };
    let a = (1.0 - m).sqrt() * (std::f32::consts::FRAC_PI_2 + m * (-0.213_300_99 + m * (0.077_980_48 + m * -0.021_640_95)));
    if x < 0.0 { std::f32::consts::PI - a } else { a }
}

fn rotl(x: u32, k: u32) -> u32 {
    x.rotate_left(k)
}

/// mikk_util.hh の hash_uint3（辺の組の並べ替えに使う）
fn hash_uint3(kx: u32, ky: u32, kz: u32) -> u32 {
    let init = 0xdead_beefu32.wrapping_add(2 << 2).wrapping_add(13);
    let (mut a, mut b, mut c) = (init, init, init);
    c = c.wrapping_add(kz);
    b = b.wrapping_add(ky);
    a = a.wrapping_add(kx);
    c = (c ^ b).wrapping_sub(rotl(b, 14));
    a = (a ^ c).wrapping_sub(rotl(c, 11));
    b = (b ^ a).wrapping_sub(rotl(a, 25));
    c = (c ^ b).wrapping_sub(rotl(b, 16));
    let _ = a;
    c
}

/// Cycles の map_to_sphere（UV が無いときの代わりの座標）
fn map_to_sphere(co: F3) -> [f32; 2] {
    let l = dot(co, co);
    if l > 0.0 {
        let u = if co[0] == 0.0 && co[1] == 0.0 { 0.0 } else { 0.5 - co[0].atan2(co[1]) * (0.5 / std::f32::consts::PI) };
        let v = 1.0 - (co[2] / l.sqrt()).clamp(-1.0, 1.0).acos() * std::f32::consts::FRAC_1_PI;
        [u, v]
    } else {
        [0.0, 0.0]
    }
}

#[derive(Clone)]
struct Tri {
    neighbor: [u32; 3],
    group: [u32; 3],
    vertices: [u32; 3],
    tangent: F3,
    face: u32,
    degenerate: bool,
    group_with_any: bool,
    orient_preserving: bool,
}

struct Group {
    tangent: F3,
    rep: u32,
    orient_preserving: bool,
}

#[derive(Clone, Copy)]
struct TSpace {
    tangent: F3,
    counter: u32,
    orient_preserving: bool,
}

struct Mikk<'a> {
    pos: &'a [F3],
    nrm: Vec<F3>,
    tex: Vec<F3>,
    has_uv: bool,
    tris: Vec<Tri>,
    groups: Vec<Group>,
    nr_tris: usize,
}

impl Mikk<'_> {
    fn p(&self, id: u32) -> F3 {
        let (f, v) = unpack(id);
        self.pos[(3 * f + v) as usize]
    }
    fn n(&self, id: u32) -> F3 {
        let (f, v) = unpack(id);
        self.nrm[(3 * f + v) as usize]
    }
    fn t(&self, id: u32) -> F3 {
        let (f, v) = unpack(id);
        self.tex[(3 * f + v) as usize]
    }

    fn assign_recur(&mut self, start: u32, group_id: u32) {
        // 再帰（左の子を先に深く、次に右）を明示的なスタックで同じ順にたどる
        let mut stack = vec![start];
        while let Some(t) = stack.pop() {
            if t == UNSET {
                continue;
            }
            let rep = self.groups[group_id as usize].rep;
            let gor = self.groups[group_id as usize].orient_preserving;
            let tri = &mut self.tris[t as usize];
            let i = if tri.vertices[0] == rep {
                0
            } else if tri.vertices[1] == rep {
                1
            } else if tri.vertices[2] == rep {
                2
            } else {
                continue;
            };
            if tri.group[i] != UNSET {
                continue;
            }
            if tri.group_with_any && tri.group.iter().all(|&g| g == UNSET) {
                tri.orient_preserving = gor;
            }
            if tri.orient_preserving != gor {
                continue;
            }
            tri.group[i] = group_id;
            let t_l = tri.neighbor[i];
            let t_r = tri.neighbor[if i > 0 { i - 1 } else { 2 }];
            stack.push(t_r);
            stack.push(t_l);
        }
    }
}

/// 三角形の並び（3 角ずつ）の MikkTSpace タンジェントを求める。戻り値は角ごとの [x, y, z, 向き(±1)]。
/// normals は角の法線（スムーズでない面は三角形の法線を使う。Cycles の MikkMeshWrapper と同じ）。
/// uvs が無ければ位置を球に写した座標を使う
pub fn tangents(pos: &[F3], normals: &[F3], uvs: Option<&[[f32; 2]]>) -> Vec<[f32; 4]> {
    let ntri = pos.len() / 3;
    let mut out = vec![[1.0, 0.0, 0.0, -1.0]; ntri * 3];
    if ntri == 0 {
        return out;
    }
    // 角の法線: 3 つの角の法線が同じならフラットな面として三角形の法線
    let mut nrm = Vec::with_capacity(ntri * 3);
    for t in 0..ntri {
        let n = &normals[3 * t..3 * t + 3];
        let flat = n[0].map(f32::to_bits) == n[1].map(f32::to_bits) && n[0].map(f32::to_bits) == n[2].map(f32::to_bits);
        if flat {
            let (v0, v1, v2) = (pos[3 * t], pos[3 * t + 1], pos[3 * t + 2]);
            let c = {
                let (a, b) = (sub(v1, v0), sub(v2, v0));
                [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
            };
            let l = len2(c).sqrt();
            let fnrm = if l == 0.0 { [1.0, 0.0, 0.0] } else { mul(c, 1.0 / l) };
            nrm.extend_from_slice(&[fnrm; 3]);
        } else {
            nrm.extend_from_slice(n);
        }
    }
    let tex: Vec<F3> = match uvs {
        Some(u) => u.iter().map(|t| [t[0], t[1], 1.0]).collect(),
        None => pos.iter().map(|&p| {
            let s = map_to_sphere(p);
            [s[0], s[1], 1.0]
        }).collect(),
    };
    let mut m = Mikk {
        pos,
        nrm,
        tex,
        has_uv: uvs.is_some(),
        tris: (0..ntri as u32)
            .map(|f| Tri {
                neighbor: [UNSET; 3],
                group: [UNSET; 3],
                vertices: [pack(f, 0), pack(f, 1), pack(f, 2)],
                tangent: [0.0; 3],
                face: f,
                degenerate: false,
                group_with_any: true,
                orient_preserving: false,
            })
            .collect(),
        groups: Vec::new(),
        nr_tris: ntri,
    };

    // 位置・法線・UV がまったく同じ角をまとめる（最初に出てきたものに寄せる）
    {
        let mut set: HashMap<[u32; 9], u32> = HashMap::with_capacity(ntri * 3);
        for t in 0..ntri {
            for i in 0..3 {
                let id = m.tris[t].vertices[i];
                let (p, n, x) = (m.p(id), m.n(id), m.t(id));
                let key = [
                    p[0].to_bits(), p[1].to_bits(), p[2].to_bits(),
                    n[0].to_bits(), n[1].to_bits(), n[2].to_bits(),
                    x[0].to_bits(), x[1].to_bits(), x[2].to_bits(),
                ];
                let e = *set.entry(key).or_insert(id);
                m.tris[t].vertices[i] = e;
            }
        }
    }

    // 縮退した三角形を後ろへ（順番は保つ）
    let total = ntri;
    for t in 0..total {
        let v = m.tris[t].vertices;
        let (p0, p1, p2) = (m.p(v[0]), m.p(v[1]), m.p(v[2]));
        if p0 == p1 || p0 == p2 || p1 == p2 {
            m.tris[t].degenerate = true;
        }
    }
    let degen = m.tris.iter().filter(|t| t.degenerate).count();
    m.nr_tris = total - degen;
    if degen > 0 {
        let (good, bad): (Vec<Tri>, Vec<Tri>) = std::mem::take(&mut m.tris).into_iter().partition(|t| !t.degenerate);
        m.tris = good;
        m.tris.extend(bad);
    }
    let nr = m.nr_tris;
    let mut tspaces = vec![TSpace { tangent: [1.0, 0.0, 0.0], counter: 0, orient_preserving: false }; total * 3];

    if nr > 0 {
        // 三角形ごとの UV の微分（式 18・19）
        for t in 0..nr {
            let v = m.tris[t].vertices;
            let (v1, v2, v3) = (m.p(v[0]), m.p(v[1]), m.p(v[2]));
            let (t1, t2, t3) = (m.t(v[0]), m.t(v[1]), m.t(v[2]));
            let mut t21x = t2[0] - t1[0];
            let mut t31x = t3[0] - t1[0];
            if !m.has_uv {
                t21x -= (t21x + 0.5).floor();
                t31x -= (t31x + 0.5).floor();
            }
            let t21y = t2[1] - t1[1];
            let t31y = t3[1] - t1[1];
            let d1 = sub(v2, v1);
            let d2 = sub(v3, v1);
            let signed = t21x * t31y - t21y * t31x;
            let v_os = sub(mul(d1, t31y), mul(d2, t21y));
            let v_ot = add(mul(d1, -t31x), mul(d2, t21x));
            let tri = &mut m.tris[t];
            tri.orient_preserving = signed > 0.0;
            if not_zero(signed) {
                let l_os = len2(v_os);
                let l_ot = len2(v_ot);
                let fs = if tri.orient_preserving { 1.0 } else { -1.0 };
                if not_zero(l_os) {
                    tri.tangent = mul(v_os, fs / l_os.sqrt());
                }
                if not_zero(l_os) && not_zero(l_ot) {
                    tri.group_with_any = false;
                }
            }
        }

        // 隣り合う三角形（同じ辺を逆向きに持つもの）。辺のハッシュで安定に並べてから組にする
        {
            let mut entries: Vec<(u32, u32)> = Vec::with_capacity(nr * 3);
            for t in 0..nr {
                for i in 0..3 {
                    let i0 = m.tris[t].vertices[i];
                    let i1 = m.tris[t].vertices[if i != 2 { i + 1 } else { 0 }];
                    let (hi, lo) = (i0.max(i1), i0.min(i1));
                    entries.push((hash_uint3(hi, lo, 0), pack(t as u32, i as u32)));
                }
            }
            entries.sort_by_key(|e| e.0);
            for a in 0..entries.len() {
                let (ka, da) = entries[a];
                let (ta, ia) = unpack(da);
                let (ta, ia) = (ta as usize, ia as usize);
                if m.tris[ta].neighbor[ia] != UNSET {
                    continue;
                }
                let i0a = m.tris[ta].vertices[ia];
                let i1a = m.tris[ta].vertices[if ia != 2 { ia + 1 } else { 0 }];
                for &(kb, db) in &entries[a + 1..] {
                    if kb != ka {
                        break;
                    }
                    let (tb, ib) = unpack(db);
                    let (tb, ib) = (tb as usize, ib as usize);
                    if m.tris[tb].neighbor[ib] != UNSET {
                        continue;
                    }
                    let i1b = m.tris[tb].vertices[ib];
                    let i0b = m.tris[tb].vertices[if ib != 2 { ib + 1 } else { 0 }];
                    if i0a == i0b && i1a == i1b {
                        m.tris[ta].neighbor[ia] = tb as u32;
                        m.tris[tb].neighbor[ib] = ta as u32;
                        break;
                    }
                }
            }
        }

        // 4 つの規則でグループに分ける
        for t in 0..nr {
            for i in 0..3 {
                if m.tris[t].group_with_any || m.tris[t].group[i] != UNSET {
                    continue;
                }
                let gid = m.groups.len() as u32;
                m.tris[t].group[i] = gid;
                m.groups.push(Group { tangent: [0.0; 3], rep: m.tris[t].vertices[i], orient_preserving: m.tris[t].orient_preserving });
                let t_l = m.tris[t].neighbor[i];
                let t_r = m.tris[t].neighbor[if i > 0 { i - 1 } else { 2 }];
                m.assign_recur(t_l, gid);
                m.assign_recur(t_r, gid);
            }
        }

        // グループごとに角度で重み付けしたタンジェントを足す
        for t in 0..nr {
            let tri = &m.tris[t];
            if tri.group_with_any {
                continue;
            }
            let n: [F3; 3] = std::array::from_fn(|i| m.n(tri.vertices[i]));
            let p: [F3; 3] = std::array::from_fn(|i| m.p(tri.vertices[i]));
            let fcos = [
                dot(project(n[0], sub(p[1], p[0])), project(n[0], sub(p[2], p[0]))),
                dot(project(n[1], sub(p[2], p[1])), project(n[1], sub(p[0], p[1]))),
                dot(project(n[2], sub(p[0], p[2])), project(n[2], sub(p[1], p[2]))),
            ];
            for i in 0..3 {
                let g = tri.group[i];
                if g != UNSET {
                    let tg = mul(project(n[i], tri.tangent), fast_acosf(fcos[i].clamp(-1.0, 1.0)));
                    let gr = &mut m.groups[g as usize];
                    gr.tangent = add(gr.tangent, tg);
                }
            }
        }
        for g in &mut m.groups {
            g.tangent = normalize(g.tangent);
        }
        for t in 0..nr {
            let tri = &m.tris[t];
            for i in 0..3 {
                let g = tri.group[i];
                if g == UNSET {
                    continue;
                }
                let gr = &m.groups[g as usize];
                let ts = &mut tspaces[(3 * tri.face) as usize + i];
                if ts.counter == 0 {
                    ts.tangent = gr.tangent;
                } else if ts.tangent != gr.tangent {
                    ts.tangent = normalize(add(ts.tangent, gr.tangent));
                }
                ts.counter += 1;
                ts.orient_preserving = gr.orient_preserving;
            }
        }

        // 縮退した三角形は、同じ（まとめた）頂点を持つ良い三角形の値を写す
        if nr < total {
            let mut good: HashMap<u32, (usize, usize)> = HashMap::new();
            for t in 0..nr {
                for i in 0..3 {
                    good.entry(m.tris[t].vertices[i]).or_insert((t, i));
                }
            }
            for t in nr..total {
                for i in 0..3 {
                    if let Some(&(ts_, is_)) = good.get(&m.tris[t].vertices[i]) {
                        let src = tspaces[(3 * m.tris[ts_].face) as usize + is_];
                        tspaces[(3 * m.tris[t].face) as usize + i] = src;
                    }
                }
            }
        }
    }

    for (k, ts) in tspaces.iter().enumerate() {
        out[k] = [ts.tangent[0], ts.tangent[1], ts.tangent[2], if ts.orient_preserving { 1.0 } else { -1.0 }];
    }
    out
}
