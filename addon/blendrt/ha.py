"""紅葉の木と落ち葉（段階 54）: もみじ・いちょう・桜の葉の形を作り、木に付けたり、選んだ面の上に 1 枚ずつ散らしたりする。

葉の色はマテリアルの「葉（Utsuroi）」が色素の量から決める。葉ごとの違いと葉脈のために、UV の整数の部分を葉の番号、小数の部分を葉の中の
位置にする（uv_of。シェーダーの ha_surface と同じ）。scenes/make_shoin_scene.py・make_momiji_scene.py もこのファイルを読み込んで使う。
"""

import math
import random

import numpy as np

import bpy
from mathutils import Matrix, Vector, noise
from mathutils.bvhtree import BVHTree

try:
    from . import yuki
except ImportError:     # シーンを作るスクリプトから、ファイルを直に読み込んだとき
    import yuki

# もみじの裂片（付け根から）の向き（ラジアン）と長さ。シェーダーの HA_LOBE と同じ
LOBE = ((0.0, 1.0), (0.663, 0.93), (1.309, 0.76), (2.059, 0.44))
MOMIJI, ICHOU, SAKURA = 0, 1, 2
TILES = 4096


def uv_of(p, i):
    """葉の中の位置 p（付け根が原点、先が (0, 1)）と葉の番号 i から UV を決める"""
    return i % TILES + 0.02 + 0.48 * (p[0] + 1.0), i // TILES + 0.02 + 0.48 * (p[1] + 0.6)


def outline(kind=MOMIJI, detail=1):
    """葉の縁の点（付け根から見て、右まわりに 1 周）。detail 0 = 遠くの葉、1 = ふつう、2 = 近くの葉（縁のぎざぎざ）"""
    if kind == ICHOU:
        n = (6, 12, 28)[detail]
        pts = [(0.0, 0.0)]
        for k in range(n + 1):
            t = -1.0 + 2.0 * k / n
            r = 0.97 - 0.10 * t * t - 0.38 * math.exp(-((t / 0.06) ** 2)) + (0.025 * math.sin(k * 2.4) if detail else 0.0)
            pts.append((r * math.sin(1.12 * t), r * math.cos(1.12 * t)))
        return pts
    if kind == SAKURA:
        n = (4, 8, 20)[detail]
        half = []
        for k in range(1, n):
            u = k / n
            w = 0.62 * math.sin(math.pi * u ** 0.85) ** 0.9 * (1.0 - 0.45 * u)
            half.append((w * 0.5 * (1.0 + (0.05 * (-1) ** k if detail == 2 else 0.0)), u))
        return [(0.0, 0.0)] + [(-x, y) for x, y in half] + [(0.0, 1.06)] + [(x, y) for x, y in reversed(half)]
    pts = [(0.0, 0.0)]
    lobes = [(-LOBE[k][0], LOBE[k][1]) for k in (3, 2, 1)] + list(LOBE)
    for i, (a, l) in enumerate(lobes):
        d, s = (math.sin(a), math.cos(a)), (math.cos(a), -math.sin(a))
        w = 0.125 * l + 0.015
        half = {0: [(0.56, 0.95)], 1: [(0.47, 0.96), (0.70, 0.72)], 2: [(0.40, 0.84), (0.46, 1.00), (0.51, 0.90), (0.57, 1.00), (0.62, 0.80), (0.68, 0.84), (0.73, 0.58), (0.79, 0.60), (0.83, 0.34), (0.89, 0.33), (0.92, 0.14)]}[detail]
        at = lambda u, x: (d[0] * u * l + s[0] * x * w, d[1] * u * l + s[1] * x * w)
        pts += [at(u, -x) for u, x in half] + [at(1.0, 0.0)] + [at(u, x) for u, x in reversed(half)]
        if i < 6:       # 裂片のあいだの切れこみ
            b, m = 0.5 * (a + lobes[i + 1][0]), 0.5 * (l + lobes[i + 1][1])
            pts.append((0.27 * m * math.sin(b), 0.27 * m * math.cos(b)))
    return pts


def is_leafy(o):
    """葉の素材の付いた物か（落ち葉をさえぎる物に数えない）"""
    for s in o.material_slots:
        g = s.material and s.material.bl_system_properties_get()
        if g and g.get("blendrt") and g["blendrt"].get("use_ha"):
            return True
    return False


def under_trees(trees):
    """木の下ほど多くする倍率の関数（chirasu の weight）。trees は momiji_ki で作った幹"""
    c = [(o.matrix_world.translation.x, o.matrix_world.translation.y, 0.75 * o["blendrt_ki"] * max(o.matrix_world.to_scale())) for o in trees]
    return lambda x, y: max((math.exp(-((math.hypot(x - a, y - b) / q) ** 2)) for a, b, q in c), default=0.0)


class Leaf:
    """平らな葉の形: 頂点（葉の中の位置）と三角形。付け根から縁へ、輪を重ねて作る"""

    def __init__(self, kind=MOMIJI, detail=1):
        o = outline(kind, detail)[1:]
        rings = (1.0,) if detail == 0 else (0.5, 1.0) if detail == 1 else (0.35, 0.68, 1.0)
        v, f, n = [(0.0, 0.0)], [], len(o)
        # 内側の輪は、縁のぎざぎざをならした形にする
        q = [tuple(sum(w * o[min(max(k + j, 0), n - 1)][c] for j, w in ((-1, 0.25), (0, 0.5), (1, 0.25))) for c in (0, 1)) for k in range(n)]
        for r in rings:
            v += [(x * r, y * r) for x, y in (o if r == 1.0 else q)]
        for k in range(n - 1):
            f.append((0, 1 + k + 1, 1 + k))
            for j in range(len(rings) - 1):
                a = 1 + j * n + k
                f += [(a, a + 1, a + n + 1), (a, a + n + 1, a + n)]
        # 柄
        w, q = 0.016, len(v)
        if detail:
            v += [(-w, 0.0), (w, 0.0), (-w * 0.8, -0.55), (w * 0.8, -0.55)]
            f += [(q, q + 2, q + 3), (q, q + 3, q + 1)]
        self.v, self.f, self.kind = np.array(v), np.array(f, np.int32), kind
        self.r = np.hypot(self.v[:, 0], self.v[:, 1])
        # 葉の表が +Z を向くようにそろえる
        a, b, c = (self.v[self.f[:, k]] for k in range(3))
        s = (b[:, 0] - a[:, 0]) * (c[:, 1] - a[:, 1]) - (b[:, 1] - a[:, 1]) * (c[:, 0] - a[:, 0])
        self.f[s < 0] = self.f[s < 0][:, [0, 2, 1]]
        # 葉脈から離れるほど大きい数（裂片を脈で折る）
        self.fold = np.abs(self.v[:, 0]) if kind == SAKURA else np.zeros(len(v))
        if kind == MOMIJI:
            d = np.full(len(v), 9.0)
            for a, _ in LOBE:
                for g in (1, -1):
                    e = (math.sin(g * a), math.cos(g * a))
                    u = self.v[:, 0] * e[0] + self.v[:, 1] * e[1]
                    d = np.where(u > 0, np.minimum(d, np.abs(self.v[:, 0] * e[1] - self.v[:, 1] * e[0])), d)
            self.fold = np.where(d < 9, d, 0.0)

    def bend(self, rng, dry=0.0):
        """曲げた葉の頂点（3 次元）。dry は乾いて縮れる強さ（0 = 木に付いた葉）"""
        x, y, r = self.v[:, 0], self.v[:, 1], self.r
        c = rng.uniform(-0.22, -0.05) if dry <= 0 else rng.uniform(-0.28, 0.55) * dry
        z = c * r * r + rng.uniform(0.05, 0.30) * self.fold
        if dry > 0:
            a, b = rng.uniform(0, 6.28), rng.uniform(0, 6.28)
            t = np.arctan2(x, y)
            z = z + dry * r * r * (0.20 * np.sin(2 * t + a) + 0.13 * np.sin(5 * t + b)) + dry * rng.uniform(-0.2, 0.2) * x * y
        k = 1.0 - 0.35 * np.minimum(z * z, 0.5)
        return np.stack((x * k, y * k, z), 1)


class Build:
    """たくさんの葉を 1 つのメッシュにまとめる"""

    def __init__(self):
        self.v, self.f, self.uv, self.n, self.leaves = [], [], [], 0, 0

    def add(self, leaf, pts, m=None):
        """pts は葉の座標（N, 3）。m（4×4）があれば、それで動かす"""
        if m is not None:
            m = np.array(m)
            pts = pts @ m[:3, :3].T + m[:3, 3]
        i = self.leaves
        self.leaves += 1
        self.v.append(pts)
        self.f.append(leaf.f + self.n)
        self.n += len(pts)
        u = np.stack((i % TILES + 0.02 + 0.48 * (leaf.v[:, 0] + 1.0), i // TILES + 0.02 + 0.48 * (leaf.v[:, 1] + 0.6)), 1)
        self.uv.append(u[leaf.f].reshape(-1, 2))

    def mesh(self, name, material, org=(0.0, 0.0, 0.0)):
        me = bpy.data.meshes.new(name)
        if self.v:
            v, f = np.concatenate(self.v) - np.array(org), np.concatenate(self.f)
            me.vertices.add(len(v))
            me.vertices.foreach_set("co", v.astype(np.float32).ravel())
            me.loops.add(len(f) * 3)
            me.loops.foreach_set("vertex_index", f.ravel())
            me.polygons.add(len(f))
            me.polygons.foreach_set("loop_start", np.arange(0, len(f) * 3, 3, np.int32))
            me.polygons.foreach_set("use_smooth", np.ones(len(f), bool))
            me.uv_layers.new(name="UVMap").data.foreach_set("uv", np.concatenate(self.uv).astype(np.float32).ravel())
        if material:
            me.materials.append(material)
        me.update(calc_edges=True)
        return me


def frame(n, rot):
    """法線 n、葉の先の向きが rot の回転（3×3）"""
    n = Vector(n).normalized()
    t = Vector((math.cos(rot), math.sin(rot), 0.0))
    t = (t - n * t.dot(n))
    t = t.normalized() if t.length > 1e-3 else n.orthogonal().normalized()
    return Matrix((t.cross(n), t, n)).transposed()


def chirasu(
    objects, others=(), density=250.0, size=0.055, kind=MOMIJI, detail=1, slope=60.0, wind=25.0, mura=0.6, mura_size=0.8, dry=0.6, bounds=None, seed=0, name="Ochiba", material=None,
    collection=None, weight=None, maximum=400_000,
):
    """objects の上に落ち葉を 1 枚ずつ散らしたメッシュのオブジェクトを作って返す（落ちる所がなければ None）。

    others: 葉をさえぎるだけの物。density: 平らで開けた所の枚数（枚/m²）。size: 葉の長さ（m）。slope: これより急な面には残らない（°）。
    wind: 落ちてくる向きの、真上からのばらつき（°）。mura: 吹き寄せのむら（0〜1）。dry: 乾いて縮れる強さ。bounds: 範囲（x0, x1, y0, y1）。
    weight: 場所 (x, y) の枚数の倍率を返す関数（木からの距離など。0〜1）
    """
    dg = bpy.context.evaluated_depsgraph_get()
    v0, f0 = yuki.world_mesh(objects, dg)
    if not len(f0):
        return None
    v1, f1 = yuki.world_mesh(others, dg)
    tree = BVHTree.FromPolygons(np.concatenate((v0, v1)).tolist(), np.concatenate((f0, f1 + len(v0))).tolist(), all_triangles=True)
    nf = len(f0)
    lo, hi = v0.min(0), v0.max(0)
    x0, x1, y0, y1 = bounds or (lo[0], hi[0], lo[1], hi[1])
    x0, x1, y0, y1 = max(x0, lo[0]), min(x1, hi[0]), max(y0, lo[1]), min(y1, hi[1])
    if x1 <= x0 or y1 <= y0:
        return None
    count = int((x1 - x0) * (y1 - y0) * density)
    if count > maximum:
        raise ValueError(f"葉が多すぎます（{count} 枚）。枚数の密度を下げるか、範囲を狭くしてください")
    top = float(max(hi[2], v1[:, 2].max() if len(v1) else hi[2])) + 1.0
    rng = random.Random(seed)
    leaf, b = Leaf(kind, detail), Build()
    down, cmin = Vector((0, 0, -1)), math.cos(math.radians(slope))
    cell, pile = 0.35 * size, {}
    for _ in range(count):
        x, y = rng.uniform(x0, x1), rng.uniform(y0, y1)
        u, r1, r2, spin, big, fl = rng.random(), rng.random(), rng.random(), rng.uniform(0, 2 * math.pi), rng.gauss(0, 0.16), rng.random()
        w = 1.0
        if mura > 0.0:
            q = 1.0 / mura_size
            w = noise.noise((x * q + seed * 3.7, y * q, 0.5)) + 0.5 * noise.noise((x * q * 2.7, y * q * 2.7 + seed, 7.5))
            w = (1.0 - mura) + mura * min(max(0.5 + 1.6 * w, 0.0), 1.0)
        if weight:
            w *= weight(x, y)
        if u >= w:
            continue
        # 落ちてくる向きに沿って、最初に当たる面へ。当たる前にほかの物（屋根や幹）があれば、ここには来ない
        p, n, f, _d = tree.ray_cast(Vector((x, y, top)), down)
        while p is not None and f >= nf:
            p, n, f, _d = tree.ray_cast(p - Vector((0, 0, 1e-3)), down)
        if p is None or abs(n.z) < cmin:
            continue
        s = math.sin(math.radians(wind)) * math.sqrt(r1)
        d = Vector((s * math.cos(6.2832 * r2), s * math.sin(6.2832 * r2), math.sqrt(1 - s * s)))
        if tree.ray_cast(p + Vector((0, 0, 3e-3)), d)[0] is not None:
            continue
        L = size * max(1.0 + big, 0.5)
        # 3 点の高さで傾きを決める（小さなでこぼこや石の角をまたいで載る）
        c = []
        for k in range(3):
            a = spin + k * 2.0944
            o = Vector((p.x + 0.42 * L * math.cos(a), p.y + 0.42 * L * math.sin(a), p.z + 0.6 * L))
            q = tree.ray_cast(o, down, 1.2 * L)[0]
            c.append(q if q is not None else Vector((o.x, o.y, p.z)))
        n = (c[1] - c[0]).cross(c[2] - c[0])
        n = n.normalized() if n.length > 1e-9 else Vector((0, 0, 1))
        if n.z < 0:
            n = -n
        if n.z < cmin:
            continue
        men = n         # 面の傾き。葉は、ここから少し傾けて置く
        n = (n + Vector((rng.gauss(0, 0.10), rng.gauss(0, 0.10), 0.0))).normalized()
        m = frame(n, spin)
        pts = leaf.bend(rng, dry)
        if fl < 0.42:       # 裏を上にして落ちた葉
            m = m @ Matrix(((-1, 0, 0), (0, 1, 0), (0, 0, -1)))
        pts = pts * L @ np.array(m).T
        ctr = np.array((p.x, p.y, 0.0)) - np.array((*(m @ Vector((0.0, 0.3 * L, 0.0))).xy, 0.0))
        pts = pts + ctr
        # 面と、先に落ちた葉の上に載せる
        g = p.z - ((pts[:, 0] - p.x) * men.x + (pts[:, 1] - p.y) * men.y) / max(men.z, 0.2)
        gap = float((pts[:, 2] - g).min())
        keys = {(int(a), int(c)) for a, c in np.floor(pts[:, :2] / cell)}
        h = max((pile.get(k, 0.0) for k in keys), default=0.0)
        pts[:, 2] += 4e-4 + min(h, 0.05) - gap
        for k in keys:
            pile[k] = h + 0.011 * L * (1.0 + 2.0 * dry)
        b.add(leaf, pts)
    if not b.leaves:
        return None
    org = Vector((0.5 * (x0 + x1), 0.5 * (y0 + y1), float(lo[2])))
    o = bpy.data.objects.new(name, b.mesh(name, material, org))
    o.location = org
    o["blendrt_leaves"] = b.leaves
    (collection or bpy.context.scene.collection).objects.link(o)
    return o


def tube(p, q, r0, r1, n, m, rng, v, f, bend=0.18, cap=False):
    """p から q へ、少し曲がる枝（先細りの管）。途中の点の並びを返す"""
    d = (q - p).normalized()
    t = d.cross(Vector((0, 0, 1)) if abs(d.z) < 0.9 else Vector((1, 0, 0))).normalized()
    b, s, w, o, mid = d.cross(t), rng.uniform(0, 50), (q - p).length * bend, len(v), []
    for i in range(n + 1):
        u = i / n
        c = p.lerp(q, u) + (t * noise.noise((s, u * 2.5, 0)) + b * noise.noise((0, s, u * 2.5))) * w * math.sin(math.pi * u)
        r = r0 + (r1 - r0) * u
        mid.append(c)
        v += [tuple(c + (t * math.cos(2 * math.pi * k / m) + b * math.sin(2 * math.pi * k / m)) * r) for k in range(m)]
    f += [(o + i * m + k, o + i * m + (k + 1) % m, o + (i + 1) * m + (k + 1) % m, o + (i + 1) * m + k) for i in range(n) for k in range(m)]
    if cap:     # 先を丸くとじる（枝分かれの所の継ぎ目を隠す）
        for a in (0.45, 0.8, 1.0):
            e = (mid[-1] - mid[-2]).normalized()
            v += [tuple(mid[-1] + e * r1 * math.sin(a * math.pi / 2) + (t * math.cos(2 * math.pi * k / m) + b * math.sin(2 * math.pi * k / m)) * r1 * math.cos(a * math.pi / 2)) for k in range(m)]
        f += [(o + i * m + k, o + i * m + (k + 1) % m, o + (i + 1) * m + (k + 1) % m, o + (i + 1) * m + k) for i in range(n, n + 3) for k in range(m)]
    return mid


def eda_mesh(name, size, kind, detail, rng, ha, ki, leaves=26, reach=0.42):
    """小枝 1 本と、そこに付いた葉。原点から +X へ伸び、葉はほぼ水平に開く（もみじの枝の、段になった葉）"""
    v, f, b = [], [], Build()
    leaf = Leaf(kind, detail)
    tips = []
    mid = tube(Vector((0, 0, 0)), Vector((reach, 0, -0.02)), 0.0032, 0.0012, 5, 4, rng, v, f)
    for k in range(5):
        a = mid[1 + k % 5] if k < 4 else mid[-1]
        g = 1 if k % 2 else -1
        ang = g * rng.uniform(0.45, 0.95) if k < 4 else rng.uniform(-0.2, 0.2)
        l = reach * rng.uniform(0.35, 0.6)
        e = a + Vector((l * math.cos(ang), l * math.sin(ang), rng.uniform(-0.05, 0.02) * l / 0.2))
        tips.append(tube(a, e, 0.0018, 0.0008, 3, 3, rng, v, f))
    tips.append(mid)
    for i in range(leaves):
        t = tips[i % len(tips)]
        u = rng.uniform(0.25, 1.0) * (len(t) - 1)
        j = min(int(u), len(t) - 2)
        p = t[j].lerp(t[j + 1], u - j)
        d = (t[-1] - t[0]).normalized()
        a = math.atan2(d.y, d.x) + rng.choice((-1, 1)) * rng.uniform(0.2, 1.2)
        L = size * max(rng.gauss(1.0, 0.16), 0.55)
        n = Vector((rng.gauss(0, 0.22), rng.gauss(0, 0.22), 1.0))
        tip = Vector((math.cos(a), math.sin(a), 0)) * 0.35        # 先へ向かって垂れる
        m = frame(n + tip, a).to_4x4()
        m.translation = p + m.to_3x3() @ Vector((0, 0.5 * L, 0)) + Vector((0, 0, rng.uniform(-0.006, 0.006)))
        b.add(leaf, leaf.bend(rng) * L, m)
    me = b.mesh(name, ha)
    # 小枝を同じメッシュの 2 つ目のマテリアルにする
    tw = bpy.data.meshes.new(name + "Eda")
    tw.from_pydata(v, [], f)
    import bmesh

    bm = bmesh.new()
    bm.from_mesh(me)
    n0 = len(bm.faces)
    bm.from_mesh(tw)
    bm.faces.ensure_lookup_table()
    for q in bm.faces[n0:]:
        q.material_index = 1
        q.smooth = True
    bm.to_mesh(me)
    bm.free()
    bpy.data.meshes.remove(tw)
    me.materials.append(ki)
    return me


def momiji_ki(name="Momiji", height=3.2, spread=1.0, size=0.055, kind=MOMIJI, detail=1, seed=0, ha=None, ki=None, density=1.0, kinds=6, collection=None, lean=(0.0, 0.0), levels=5):
    """葉の付いた木を作る。幹と枝のオブジェクトを返す（葉の枝は、その子のオブジェクト。メッシュは kinds 種類だけで、使い回す）"""
    rng = random.Random(seed)
    col = collection or bpy.context.scene.collection
    v, f, ends = [], [], []

    def wakare(p, d, l, r, g):
        q = p + d * l
        mid = tube(p, q, r, r * 0.68, 8 if g > 2 else 5, 12 if g > 3 else 8 if g > 1 else 5, rng, v, f, 0.14 if g > 3 else 0.22, g > 1)
        if g <= 2:
            for k in range(1, len(mid)):
                if k == len(mid) - 1 or rng.random() < 0.45:
                    ends.append((mid[k], d))
        if g == 0:
            return
        for k in range(3):
            s = spread * (0.62 if g < levels else 0.75)
            a = rng.uniform(0, 2 * math.pi) if k else rng.uniform(-3.14, 3.14)
            e = d + Vector((s * math.cos(a), s * math.sin(a), 0.0)) * (rng.uniform(0.25, 0.6) if k == 0 else rng.uniform(0.7, 1.3))
            e.z = e.z * (0.8 if g < levels else 1.0) + 0.05      # 上へ行くほど横に広がる
            e.normalize()
            wakare(q if k == 0 else mid[rng.randrange(len(mid) // 2, len(mid) - 1)], e, l * rng.uniform(0.62, 0.84), r * (0.68 if k == 0 else 0.5), g - 1)

    l0 = height * 0.30
    wakare(Vector((0, 0, -0.08)), Vector((*lean, 1.0)).normalized(), l0, height * 0.026, levels)
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    if ki:
        me.materials.append(ki)
    trunk = bpy.data.objects.new(name, me)
    col.objects.link(trunk)
    reach = 0.13 * height
    meshes = [eda_mesh(f"{name}Ha{i}", size, kind, detail, rng, ha, ki, max(int(26 * density), 1), min(max(reach, 4 * size), 9 * size)) for i in range(kinds)]
    for i, (p, d) in enumerate(ends):
        o = bpy.data.objects.new(f"{name}Ha{i}", meshes[rng.randrange(kinds)])
        a = math.atan2(d.y, d.x) + rng.gauss(0, 0.7)
        s = rng.uniform(0.8, 1.2)
        o.matrix_world = Matrix.Translation(p) @ Matrix.Rotation(a, 4, "Z") @ Matrix.Rotation(rng.gauss(0.10, 0.16), 4, "Y") @ Matrix.Rotation(rng.gauss(0, 0.2), 4, "X") @ Matrix.Diagonal((s, s, s, 1))
        o.parent = trunk
        col.objects.link(o)
    trunk["blendrt_ki"] = height
    trunk["blendrt_leaves"] = len(ends) * max(int(26 * density), 1)
    return trunk


def ha_material(name="Momiji", **kw):
    """葉のマテリアルを作る。kw はマテリアルの設定（ha_*）"""
    m = bpy.data.materials.new(name)
    if m.node_tree is None:
        m.use_nodes = True
    b = next(n for n in m.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    b.inputs["Base Color"].default_value = (0.45, 0.06, 0.03, 1)
    b.inputs["Roughness"].default_value = 0.45
    b.inputs["IOR"].default_value = 1.45
    m.diffuse_color = (0.45, 0.06, 0.03, 1)
    g = m.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), "use_ha": True, **kw}
    return m
