"""庭石の形（段階 57）。(頂点, 面) を返し、mesh() でオブジェクトにする。

庭石は、球を平面で何度も削って作る。山石は、大きく割れた面と角の欠けで角ばらせ、青石（緑泥片岩）は層の面で薄く割って、縁に層の段を付け、
川石は角を丸めて削る。上の面（天端）を平らぎみにして、石の高さの 3 割ほどを地面に埋めて据える（根入れ）。
"""

import math
import random

try:
    import bpy
    from mathutils import Vector, noise
except ImportError:      # Blender の外（形だけを確かめる）
    bpy = None


# ---------------------------------------------------------------------------
# 庭石
# ---------------------------------------------------------------------------
def _icosphere(sub=4):
    t = (1 + 5 ** 0.5) / 2
    vs = [Vector(p).normalized() for p in ((-1, t, 0), (1, t, 0), (-1, -t, 0), (1, -t, 0), (0, -1, t), (0, 1, t), (0, -1, -t), (0, 1, -t), (t, 0, -1), (t, 0, 1), (-t, 0, -1), (-t, 0, 1))]
    fs = [(0, 11, 5), (0, 5, 1), (0, 1, 7), (0, 7, 10), (0, 10, 11), (1, 5, 9), (5, 11, 4), (11, 10, 2), (10, 7, 6), (7, 1, 8), (3, 9, 4), (3, 4, 2), (3, 2, 6), (3, 6, 8), (3, 8, 9),
          (4, 9, 5), (2, 4, 11), (6, 2, 10), (8, 6, 7), (9, 8, 1)]
    for _ in range(sub):
        cache, nf = {}, []

        def mid(a, b):
            k = (min(a, b), max(a, b))
            if k not in cache:
                cache[k] = len(vs)
                vs.append(((vs[a] + vs[b]) / 2).normalized())
            return cache[k]

        for a, b, c in fs:
            ab, bc, ca = mid(a, b), mid(b, c), mid(c, a)
            nf += [(a, ab, ca), (b, bc, ab), (c, ca, bc), (ab, bc, ca)]
        fs = nf
    return vs, fs


def iwa(kind, size, seed=0, sub=4, layer=(0.0, 0.0, 1.0)):
    """庭石。kind は 'yama'（角ばった山石）・'ao'（層に沿って割れた青石）・'kawa'（角の丸い川石）。size は（半径 x, 半径 y, 地面から上の高さ）。
    layer は青石の層の面の向き（立石なら横向きにする）。原点は地面の高さで、石の高さ全体の 3 割が地面の下に入る"""
    rng = random.Random(seed)
    vs, fs = _icosphere(sub)
    s = Vector((rng.uniform(0, 50), rng.uniform(0, 50), rng.uniform(0, 50)))
    lay = Vector(layer).normalized()
    top = Vector((rng.gauss(0, 0.10), rng.gauss(0, 0.10), 1)).normalized()     # 天端の向き（少し傾ける）
    planes = []
    if kind == "yama":
        # 大きく割れた面・中くらいの面・角の小さな欠け
        for n, lo, hi in ((3, 0.45, 0.80), (10, 0.70, 0.93), (22, 0.86, 0.985)):
            for _ in range(n):
                d = Vector((rng.gauss(0, 1), rng.gauss(0, 1), rng.gauss(0, 0.8))).normalized()
                planes.append((d, rng.uniform(lo, hi), 0.0))
        planes.append((top, rng.uniform(0.50, 0.62), 0.0))
    elif kind == "ao":
        # 層の面で上下を割り、横はまばらに割る
        planes += [(lay, rng.uniform(0.32, 0.42), 0.0), (-lay, rng.uniform(0.30, 0.40), 0.0)]
        for n, lo, hi in ((6, 0.62, 0.85), (10, 0.86, 0.98)):
            for _ in range(n):
                d = Vector((rng.gauss(0, 1), rng.gauss(0, 1), rng.gauss(0, 1)))
                d -= lay * d.dot(lay) * 0.7          # 層に直角な割れ目が多い
                planes.append((d.normalized(), rng.uniform(lo, hi), 0.0))
    else:
        # 川石: 大きな面を、なめらかに（角を丸めて）削る
        for _ in range(7):
            d = Vector((rng.gauss(0, 1), rng.gauss(0, 1), rng.gauss(0, 0.7))).normalized()
            planes.append((d, rng.uniform(0.62, 0.82), 0.12))
        planes.append((top, rng.uniform(0.55, 0.66), 0.10))
    pts = []
    for p in vs:
        q = p.copy()
        for d, h, soft in planes:
            e = q.dot(d) - h
            if soft > 0:
                e = soft * math.log1p(math.exp(e / soft))      # 角を丸めて削る
            if e > 0:
                q -= d * e
        if kind != "ao":
            q.x, q.y = q.x * (1.0 - 0.16 * q.z), q.y * (1.0 - 0.16 * q.z)       # 下が広く、上がすぼまる（据えて落ち着く形）
        if kind == "kawa":
            q *= 1 + 0.05 * noise.noise(p * 1.3 + s)
        else:
            # 風化した表: 中くらいのうねりと、細かな凹凸（角の面も平らすぎないように）
            q *= 1 + 0.03 * noise.noise(p * 2.0 + s) + 0.025 * noise.noise(p * 4.5 + s * 1.3)
            q += Vector((noise.noise(p * 11 + s), noise.noise(p * 11 + s + Vector((7, 0, 0))), noise.noise(p * 11 + s + Vector((0, 7, 0))))) * 0.018
        if kind == "ao":
            # 層: 層の面ごとに、縁が少しずつ出入りする（薄い段）
            u = q.dot(lay) * 7.0 + 0.5 * noise.noise(p * 1.5 + s)
            k = u - math.floor(u)
            side = q - lay * q.dot(lay)
            q += side * 0.025 * (k * k)
        pts.append(q)
    rx, ry, rz = size
    sink = 0.30
    zmin, zmax = min(q.z for q in pts), max(q.z for q in pts)
    ht = rz / (1 - sink)
    kz = ht / (zmax - zmin)
    v = [(q.x * rx, q.y * ry, (q.z - zmin) * kz - sink * ht) for q in pts]
    return v, [tuple(t) for t in fs]


# ---------------------------------------------------------------------------
# オブジェクトにする
# ---------------------------------------------------------------------------
def mesh(name, v, f, mat=None, loc=(0, 0, 0), sharp=35.0, collection=None):
    me = bpy.data.meshes.new(name)
    me.from_pydata([tuple(p) for p in v], [], [tuple(q) for q in f])
    me.validate()
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    if sharp:
        me.set_sharp_from_angle(angle=math.radians(sharp))
    if mat is not None:
        me.materials.append(mat)
    o = bpy.data.objects.new(name, me)
    o.location = loc
    (collection or bpy.context.scene.collection).objects.link(o)
    return o
