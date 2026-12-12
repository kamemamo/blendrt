"""紅葉の木と落ち葉（段階 54）: もみじ・いちょう・桜の葉の形を作り、木に付けたり、選んだ面の上に 1 枚ずつ散らしたりする。
段階 55: 桜の花びら（HANA）と、花の付いた桜の木（sakura_ki）。花びらの色はマテリアルの「花びら（Utsuroi）」が決める。
段階 56: 紫陽花の萼（AJISAI）と葉（AJISAI_HA）、手毬咲きと額咲きの花房（ajisai_hanabusa）、株（ajisai_kabu）。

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
MOMIJI, ICHOU, SAKURA, HANA, AJISAI, AJISAI_HA = 0, 1, 2, 3, 4, 5
# 桜の花びらの右半分の縁（付け根から先へ）。先の真ん中に切れこみがある（ソメイヨシノの花びらは長さ 1.5〜1.8 cm、幅はその 8 割ほど）
HANA_HALF = ((0.05, 0.0), (0.11, 0.08), (0.19, 0.2), (0.28, 0.37), (0.35, 0.55), (0.375, 0.70), (0.345, 0.84), (0.26, 0.94), (0.15, 0.99), (0.065, 0.995), (0.02, 0.975))
# 紫陽花の萼（装飾花の花びらに見えるもの）の右半分の縁。長さ 1.5 cm ほどの、丸みのある菱形（段階 56）
AJISAI_HALF = ((0.04, 0.0), (0.13, 0.09), (0.25, 0.22), (0.36, 0.38), (0.43, 0.54), (0.44, 0.68), (0.39, 0.81), (0.28, 0.92), (0.14, 0.985))
TILES = 4096


def uv_of(p, i):
    """葉の中の位置 p（付け根が原点、先が (0, 1)）と葉の番号 i から UV を決める"""
    return i % TILES + 0.02 + 0.48 * (p[0] + 1.0), i // TILES + 0.02 + 0.48 * (p[1] + 0.6)


def outline(kind=MOMIJI, detail=1, rng=None):
    """葉の縁の点（付け根から見て、右まわりに 1 周）。detail 0 = 遠くの葉、1 = ふつう、2 = 近くの葉（縁のぎざぎざ）。
    rng があれば、1 枚ずつ形を少し変える（段階 57: 裂片の長さと向き、花びらの幅と先の切れこみ、左右の違い）"""
    if rng is not None and kind in (HANA, AJISAI):
        sx, sy, cut, lean = rng.uniform(0.86, 1.10), rng.uniform(0.94, 1.05), rng.uniform(-0.03, 0.05), rng.gauss(0, 0.05)
        pts = outline(kind, detail)
        out = []
        for x, y in pts:
            if kind == HANA and abs(x) < 1e-6 and y > 0.5:
                y -= cut          # 先の切れこみの深さ
            out.append((x * sx * (1.0 + lean * (1 if x > 0 else -1) * y), y * sy))
        return out
    if rng is not None and kind in (SAKURA, AJISAI_HA, ICHOU):
        sx, lean = rng.uniform(0.85, 1.12), rng.gauss(0, 0.04)
        return [(x * sx * (1.0 + lean * (1 if x > 0 else -1)), y * (1.0 + 0.03 * lean * x)) for x, y in outline(kind, detail)]
    if kind == ICHOU:
        n = (6, 12, 28)[detail]
        pts = [(0.0, 0.0)]
        for k in range(n + 1):
            t = -1.0 + 2.0 * k / n
            r = 0.97 - 0.10 * t * t - 0.38 * math.exp(-((t / 0.06) ** 2)) + (0.025 * math.sin(k * 2.4) if detail else 0.0)
            pts.append((r * math.sin(1.12 * t), r * math.cos(1.12 * t)))
        return pts
    if kind == AJISAI:
        h = list(AJISAI_HALF)
        if detail == 0:
            h = h[1::2]
        elif detail == 2:
            h = [h[0]] + [tuple(w * a[c] + (1 - w) * b[c] for c in (0, 1)) for a, b in zip(h, h[1:]) for w in (0.75, 0.25)] + [h[-1]]
        return [(0.0, 0.0)] + [(-x, y) for x, y in h] + [(0.0, 1.0)] + [(x, y) for x, y in reversed(h)]
    if kind == AJISAI_HA:
        # 紫陽花の葉: 幅の広い卵形で、縁に鋸歯（長さ 10〜15 cm）
        n = (5, 10, 28)[detail]
        half = []
        for k in range(1, n):
            u = k / n
            w = 0.70 * math.sin(math.pi * u ** 0.8) ** 0.8 * (1.0 - 0.25 * u)
            half.append((w * 0.5 * (1.0 + (0.06 * (-1) ** k if detail == 2 else 0.0)), u))
        return [(0.0, 0.0)] + [(-x, y) for x, y in half] + [(0.0, 1.05)] + [(x, y) for x, y in reversed(half)]
    if kind == HANA:
        h = list(HANA_HALF)
        if detail == 0:
            h = h[::2]
        elif detail == 2:      # 点のあいだを丸く埋める（Chaikin）
            h = [h[0]] + [tuple(w * a[c] + (1 - w) * b[c] for c in (0, 1)) for a, b in zip(h, h[1:]) for w in (0.75, 0.25)] + [h[-1]]
        return [(0.0, 0.0)] + [(-x, y) for x, y in h] + [(0.0, 0.955)] + [(x, y) for x, y in reversed(h)]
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
    if rng is not None:
        # 裂片ごとに長さと向きを変える（イロハモミジの葉は、裂片の長さが 1 枚ずつ違い、根元の 2 つは小さいか、ないこともある）
        g = rng.uniform(0.85, 1.12)
        lobes = [(a + rng.gauss(0, 0.05), l * g * rng.uniform(0.86, 1.1) * (rng.uniform(0.55, 1.0) if abs(a) > 2.0 else 1.0)) for a, l in lobes]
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


def iroiro(kind, detail, seed, n=8):
    """形の少しずつ違う葉を n 枚（段階 57）。同じ形の葉ばかりだと、機械で作ったように見える"""
    rng = random.Random(seed * 7919 + kind * 104729 + detail)
    return [Leaf(kind, detail, rng) for _ in range(n)]


class Leaf:
    """平らな葉の形: 頂点（葉の中の位置）と三角形。付け根から縁へ、輪を重ねて作る"""

    def __init__(self, kind=MOMIJI, detail=1, rng=None):
        o = outline(kind, detail, rng)[1:]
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
        if detail and kind not in (HANA, AJISAI):
            v += [(-w, 0.0), (w, 0.0), (-w * 0.8, -0.55), (w * 0.8, -0.55)]
            f += [(q, q + 2, q + 3), (q, q + 3, q + 1)]
        self.v, self.f, self.kind = np.array(v), np.array(f, np.int32), kind
        self.r = np.hypot(self.v[:, 0], self.v[:, 1])
        # 葉の表が +Z を向くようにそろえる
        a, b, c = (self.v[self.f[:, k]] for k in range(3))
        s = (b[:, 0] - a[:, 0]) * (c[:, 1] - a[:, 1]) - (b[:, 1] - a[:, 1]) * (c[:, 0] - a[:, 0])
        self.f[s < 0] = self.f[s < 0][:, [0, 2, 1]]
        # 葉脈から離れるほど大きい数（裂片を脈で折る）
        self.fold = np.abs(self.v[:, 0]) if kind in (SAKURA, HANA, AJISAI, AJISAI_HA) else np.zeros(len(v))
        if kind == MOMIJI:
            d = np.full(len(v), 9.0)
            for a, _ in LOBE:
                for g in (1, -1):
                    e = (math.sin(g * a), math.cos(g * a))
                    u = self.v[:, 0] * e[0] + self.v[:, 1] * e[1]
                    d = np.where(u > 0, np.minimum(d, np.abs(self.v[:, 0] * e[1] - self.v[:, 1] * e[0])), d)
            self.fold = np.where(d < 9, d, 0.0)

    def cup(self, rng):
        """花に付いた花びらの頂点（3 次元）: 表（+Z）の側へ、浅い匙の形に反る"""
        x, y = self.v[:, 0], self.v[:, 1]
        z = rng.uniform(0.35, 0.7) * x * x + rng.uniform(0.04, 0.14) * y * y + 0.03 * np.sin(rng.uniform(0, 6.28) + 9.0 * x) * y
        return np.stack((x, y, z), 1)

    def bend(self, rng, dry=0.0, shizen=True):
        """曲げた葉の頂点（3 次元）。dry は乾いて縮れる強さ（0 = 木に付いた葉）。shizen: 段階 57 の、乾いた葉の反りと丸まり"""
        x, y, r = self.v[:, 0], self.v[:, 1], self.r
        c = rng.uniform(-0.22, -0.05) if dry <= 0 else rng.uniform(-0.28, 0.55) * dry
        z = c * r * r + rng.uniform(0.05, 0.30) * self.fold
        if dry > 0:
            a, b = rng.uniform(0, 6.28), rng.uniform(0, 6.28)
            t = np.arctan2(x, y)
            z = z + dry * r * r * (0.20 * np.sin(2 * t + a) + 0.13 * np.sin(5 * t + b)) + dry * rng.uniform(-0.2, 0.2) * x * y
        if dry > 0 and shizen:
            # 段階 57: 乾いた葉は、裂片の先が反り上がり（爪のように）、中の脈に沿って丸まる。強さは 1 枚ずつ大きく違う
            claw, roll = rng.uniform(-0.1, 0.75), rng.uniform(-0.1, 0.6) * rng.random()
            z = z + dry * (claw * r ** 3 * (1.0 + 0.5 * np.sin(3 * t + b)) + roll * x * x)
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
    collection=None, weight=None, maximum=400_000, shizen=True,
):
    """objects の上に落ち葉を 1 枚ずつ散らしたメッシュのオブジェクトを作って返す（落ちる所がなければ None）。

    others: 葉をさえぎるだけの物。density: 平らで開けた所の枚数（枚/m²）。size: 葉の長さ（m）。slope: これより急な面には残らない（°）。
    wind: 落ちてくる向きの、真上からのばらつき（°）。mura: 吹き寄せのむら（0〜1）。dry: 乾いて縮れる強さ。bounds: 範囲（x0, x1, y0, y1）。
    weight: 場所 (x, y) の枚数の倍率を返す関数（木からの距離など。0〜1）。
    shizen: 段階 57 の、自然に見せる工夫（葉の形を 1 枚ずつ変え、大きさのばらつきを広げ、寄り集まって落ち、乾いた葉を反らせる）。False で段階 56 までと同じ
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
    leaves, b = iroiro(kind, detail, seed) if shizen else [Leaf(kind, detail)], Build()
    down, cmin = Vector((0, 0, -1)), math.cos(math.radians(slope))
    cell, pile = 0.35 * size, {}
    last = None
    for _ in range(count):
        x, y = rng.uniform(x0, x1), rng.uniform(y0, y1)
        u, r1, r2, spin, big, fl = rng.random(), rng.random(), rng.random(), rng.uniform(0, 2 * math.pi), rng.gauss(0, 0.16), rng.random()
        # 段階 57: 葉は一様には落ちない。風に寄せられて、前の葉のそばに重なる（塊）。大きさも、小さな葉から大きな葉まで
        leaf = leaves[0]
        if shizen:
            if last is not None and rng.random() < 0.4:
                x, y = last[0] + rng.gauss(0, 1.3 * size), last[1] + rng.gauss(0, 1.3 * size)
            big = big * 1.5 + (rng.uniform(-0.35, -0.15) if rng.random() < 0.15 else 0.0)
            leaf = leaves[rng.randrange(len(leaves))]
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
        pts = leaf.bend(rng, dry, shizen)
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
        last = (x, y)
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


def eda_mesh(name, size, kind, detail, rng, ha, ki, leaves=26, reach=0.42, shizen=True):
    """小枝 1 本と、そこに付いた葉。原点から +X へ伸び、葉はほぼ水平に開く（もみじの枝の、段になった葉）"""
    v, f, b = [], [], Build()
    katachi = iroiro(kind, detail, rng.randrange(1 << 30)) if shizen else [Leaf(kind, detail)]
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
        if shizen:
            # 段階 57: 小枝の先の葉ほど小さい（若い）。形は 1 枚ずつ違い、向きのばらつきも大きい
            L = size * max(rng.gauss(1.0, 0.2), 0.5) * (1.12 - 0.3 * u / max(len(t) - 1, 1))
            leaf = katachi[rng.randrange(len(katachi))]
            n = Vector((rng.gauss(0, 0.30), rng.gauss(0, 0.30), 1.0))
        else:
            L = size * max(rng.gauss(1.0, 0.16), 0.55)
            leaf = katachi[0]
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


def momiji_ki(name="Momiji", height=3.2, spread=1.0, size=0.055, kind=MOMIJI, detail=1, seed=0, ha=None, ki=None, density=1.0, kinds=6, collection=None, lean=(0.0, 0.0), levels=5,
              eda=None, rise=0.05, droop=0.0, shizen=True):
    """葉の付いた木を作る。幹と枝のオブジェクトを返す（葉の枝は、その子のオブジェクト。メッシュは kinds 種類だけで、使い回す）。
    eda: 小枝のメッシュを作る関数 (名前, rng, 小枝の長さ) → (メッシュ, 付いた枚数)。なければ葉の小枝。rise: 枝が上へ向かう強さ。droop: 小枝の垂れ（ラジアン）。
    shizen: 段階 57 の、葉の形と大きさと向きのばらつき（False で段階 56 までと同じ）"""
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
            e.z = e.z * (0.8 if g < levels else 1.0) + rise      # 上へ行くほど横に広がる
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
    if eda:
        made = [eda(f"{name}Hana{i}", rng, reach) for i in range(kinds)]
        meshes, per = [m for m, _ in made], [n for _, n in made]
    else:
        meshes = [eda_mesh(f"{name}Ha{i}", size, kind, detail, rng, ha, ki, max(int(26 * density), 1), min(max(reach, 4 * size), 9 * size), shizen) for i in range(kinds)]
        per = [max(int(26 * density), 1)] * kinds
    total = 0
    for i, (p, d) in enumerate(ends):
        j = rng.randrange(kinds)
        o = bpy.data.objects.new(f"{name}Ha{i}", meshes[j])
        total += per[j]
        a = math.atan2(d.y, d.x) + rng.gauss(0, 0.7)
        s = rng.uniform(0.8, 1.2)
        o.matrix_world = Matrix.Translation(p) @ Matrix.Rotation(a, 4, "Z") @ Matrix.Rotation(rng.gauss(0.10, 0.16) + droop, 4, "Y") @ Matrix.Rotation(rng.gauss(0, 0.2), 4, "X") @ Matrix.Diagonal((s, s, s, 1))
        o.parent = trunk
        col.objects.link(o)
    trunk["blendrt_ki"] = height
    trunk["blendrt_leaves"] = total
    return trunk


def hana_parts(L, rng, detail, leaf, b, v, f, mi, m, open_=1.0, shizen=False):
    """花 1 つ（段階 55）: 花びら 5 枚（b に足す）と、萼筒・萼・雄しべ・葯・雌しべ（v・f・mi に足す。mi はマテリアルの番号: 1 萼, 2 雄しべ, 3 葯）。
    m は花の向き（4×4。原点が花の中心、+Z が花の開く向き）。L は花びらの長さ。open_ は開き（1 = 満開で、花びらがほぼ平らに開く）。
    leaf は花びらの形（Leaf か、そのリスト。リストなら 1 枚ずつ選ぶ）。shizen: 段階 57 の、花ごとの咲き進みのずれと、散った花びら"""
    m = np.array(m)
    R, o = m[:3, :3], m[:3, 3]
    tw = lambda q: tuple(R @ np.asarray(q) + o)
    a0 = rng.uniform(0, 2 * math.pi)
    lifts = leaf if isinstance(leaf, list) else [leaf]
    op, ochi = open_, set()
    if shizen:
        # 段階 57: 花ごとに咲き進みをずらし、満開を過ぎた花は、ときどき花びらが 1〜2 枚散っている
        op = min(max(open_ - abs(rng.gauss(0.0, 0.12)) if open_ < 1.0 else open_ - 0.25 * rng.random() ** 3, 0.0), 1.0)
    lift = math.radians(rng.uniform(6.0, 16.0)) + (1.0 - op) * 1.2
    if shizen and open_ >= 1.0 and rng.random() < 0.10:
        ochi = set(rng.sample(range(5), rng.choice((1, 1, 2))))
    for k in range(5):
        if k in ochi:
            continue
        leaf = lifts[rng.randrange(len(lifts))] if len(lifts) > 1 else lifts[0]
        a = a0 + 2 * math.pi * k / 5
        d, sd = np.array((math.cos(a), math.sin(a), 0.0)), np.array((math.sin(a), -math.cos(a), 0.0))      # sd × d = +Z（花びらの表が花の内側を向く）
        t = lift + 0.06 * ((2 * k) % 5) / 4 + rng.gauss(0, 0.04)      # 重なる縁が離れるよう、1 枚ずつ少し起こす
        tip = d * math.cos(t) + np.array((0, 0, 1.0)) * math.sin(t)
        nr = np.cross(sd, tip)
        tws = rng.gauss(0, 0.06)
        sx = sd * math.cos(tws) + nr * math.sin(tws)
        nr = np.cross(sx, tip)
        P = np.stack((sx, tip, nr), 1)
        Ls = L * rng.uniform(0.9, 1.1)
        pts = leaf.cup(rng) * Ls @ P.T + d * 0.10 * L
        b.add(leaf, pts @ R.T + o)
    def tri(p, q, r, mat):
        n = len(v)
        v.extend((tw(p), tw(q), tw(r)))
        f.append((n, n + 1, n + 2))
        mi.append(mat)
    def ribbon(p, q, w, mat):
        """p から q への細い帯（向きを変えて 2 枚）"""
        p, q = np.asarray(p), np.asarray(q)
        e = q - p
        ref = (1.0, 0, 0) if abs(e[2]) > 0.9 * np.linalg.norm(e) else (0, 0, 1.0)
        for s in (np.cross(e, ref), np.cross(e, np.cross(e, ref))):
            s = s / max(np.linalg.norm(s), 1e-9) * w
            n = len(v)
            v.extend((tw(p - s), tw(p + s), tw(q + s), tw(q - s)))
            f.append((n, n + 1, n + 2, n + 3))
            mi.append(mat)
    # 萼筒（花の付け根の、細い筒）と、反り返る萼
    sides, z0, r0, r1 = 6, -0.42 * L, 0.035 * L, 0.10 * L
    n = len(v)
    for zz, rr in ((z0, r0), (0.0, r1)):
        v.extend(tw((rr * math.cos(2 * math.pi * k / sides), rr * math.sin(2 * math.pi * k / sides), zz)) for k in range(sides))
    f.extend((n + k, n + (k + 1) % sides, n + sides + (k + 1) % sides, n + sides + k) for k in range(sides))
    mi.extend([1] * sides)
    v.append(tw((0.0, 0.0, 0.01 * L)))        # 萼筒の口（花の真ん中の、蜜の出る所）
    f.extend((n + sides + (k + 1) % sides, n + sides + k, len(v) - 1) for k in range(sides))
    mi.extend([2] * sides)
    for k in range(5):
        a = a0 + 2 * math.pi * (k + 0.5) / 5
        d, sd = np.array((math.cos(a), math.sin(a), 0.0)), np.array((-math.sin(a), math.cos(a), 0.0))
        tip = d * 0.38 * L + np.array((0, 0, -0.22 * L))
        tri(d * r1 * 0.9 + sd * 0.07 * L, tip, d * r1 * 0.9 - sd * 0.07 * L, 1)
    # 雄しべ（遠くの花では減らす）と葯、真ん中の雌しべ
    for k in range(32 if detail else 10):
        a = rng.uniform(0, 2 * math.pi)
        up = math.radians(rng.uniform(40.0, 70.0))
        d = np.array((math.cos(a) * math.cos(up), math.sin(a) * math.cos(up), math.sin(up)))
        p = np.array((math.cos(a), math.sin(a), 0.0)) * 0.07 * L
        q = p + d * L * rng.uniform(0.45, 0.62)
        ribbon(p, q, 0.012 * L, 2)
        ribbon(q - d * 0.03 * L, q + d * 0.03 * L, 0.035 * L, 3)
    ribbon((0, 0, 0), (0, 0, 0.62 * L), 0.016 * L, 2)


def sakura_eda(name, rng, reach, L=0.016, detail=1, clusters=11, hana=None, ki=None, gaku=None, shibe=None, yaku=None, open_=1.0, shizen=True):
    """花の付いた桜の小枝 1 本（段階 55）。原点から +X へ伸び、短い枝ごとに 2〜5 輪の花が付く（ソメイヨシノの散房花序）。
    返り値は（メッシュ, 花びらの枚数）"""
    v, f, mi, b = [], [], [], Build()
    leaf = iroiro(HANA, detail, rng.randrange(1 << 30)) if shizen else Leaf(HANA, detail)
    tips = [tube(Vector((0, 0, 0)), Vector((reach, 0, -0.03 * reach)), 0.004, 0.0015, 5, 4, rng, v, f)]
    for k in range(4):
        a = tips[0][1 + k]
        g = 1 if k % 2 else -1
        ang, l = g * rng.uniform(0.4, 0.9), reach * rng.uniform(0.3, 0.55)
        tips.append(tube(a, a + Vector((l * math.cos(ang), l * math.sin(ang), rng.uniform(-0.15, 0.1) * l)), 0.0022, 0.001, 3, 3, rng, v, f))
    mi += [0] * len(f)      # ここまでは枝（あとで 4 番にする）
    n_ki = len(f)
    for i in range(clusters):
        t = tips[i % len(tips)]
        u = rng.uniform(0.2, 1.0) * (len(t) - 1)
        j = min(int(u), len(t) - 2)
        p = t[j].lerp(t[j + 1], u - j)
        base = np.array(p) + np.array((0, 0, rng.uniform(0.0, 0.004)))
        out = Vector((rng.gauss(0, 0.6), rng.gauss(0, 0.6), rng.uniform(-0.2, 0.9)))
        for k in range(rng.choice((2, 3, 3, 4, 4, 5))):
            # 花柄: 枝から外へ、2〜3 cm。花は花柄の先で、外向きにやや下を向く
            dd = (out + Vector((rng.gauss(0, 0.55), rng.gauss(0, 0.55), rng.gauss(-0.1, 0.4)))).normalized()
            q = Vector(base) + dd * rng.uniform(0.018, 0.03)
            n0 = len(v)
            tube(Vector(base), q, 0.0007, 0.0005, 2, 3, rng, v, f, 0.25)
            mi += [1] * (len(f) - len(mi))
            face = (dd + Vector((rng.gauss(0, 0.35), rng.gauss(0, 0.35), rng.gauss(0.05, 0.3)))).normalized()
            M = frame(face, rng.uniform(0, 6.3)).to_4x4()
            M.translation = q + face * 0.42 * L
            hana_parts(L, rng, detail, leaf, b, v, f, mi, M, open_, shizen)
    me = b.mesh(name, hana)
    parts = bpy.data.meshes.new(name + "Eda")
    parts.from_pydata([tuple(x) for x in v], [], f)
    import bmesh

    bm = bmesh.new()
    bm.from_mesh(me)
    n0 = len(bm.faces)
    bm.from_mesh(parts)
    bm.faces.ensure_lookup_table()
    for q, k in zip(bm.faces[n0:], mi):
        q.material_index = 4 if k == 0 else k
        q.smooth = k in (0, 1)
    bm.to_mesh(me)
    bm.free()
    bpy.data.meshes.remove(parts)
    for x in (gaku, shibe, yaku, ki):
        me.materials.append(x)
    return me, b.leaves


def sakura_ki(name="Sakura", height=4.5, spread=1.25, size=0.016, detail=1, seed=0, hana=None, ki=None, gaku=None, shibe=None, yaku=None, density=1.0, kinds=6, collection=None,
              lean=(0.0, 0.0), levels=5, open_=1.0, shizen=True):
    """花の付いた桜の木（段階 55。ソメイヨシノのように、横へ大きく広がり、小枝の先がやや垂れる）。幹と枝のオブジェクトを返す。
    hana: 花びらのマテリアル、ki: 幹、gaku: 萼と花柄、shibe: 雄しべ、yaku: 葯。花のメッシュは kinds 種類だけで、使い回す"""
    eda = lambda nm, rng, reach: sakura_eda(nm, rng, min(max(reach, 18 * size), 36 * size), size, detail, max(int(11 * density), 1), hana, ki, gaku, shibe, yaku, open_, shizen)
    return momiji_ki(name, height, spread, size, HANA, detail, seed, None, ki, density, kinds, collection, lean, levels, eda=eda, rise=-0.04, droop=0.25)


def tama(c, r, v, f, n=6):
    """中心 c・半径 r の、面の少ない球（紫陽花の真花のつぼみ）"""
    o = len(v)
    v.append((c[0], c[1], c[2] - r))
    for i in range(1, 3):
        a = math.pi * i / 3 - 0.5 * math.pi
        v += [(c[0] + r * math.cos(a) * math.cos(2 * math.pi * k / n), c[1] + r * math.cos(a) * math.sin(2 * math.pi * k / n), c[2] + r * math.sin(a)) for k in range(n)]
    v.append((c[0], c[1], c[2] + r))
    f += [(o, o + 1 + (k + 1) % n, o + 1 + k) for k in range(n)]
    f += [(o + 1 + k, o + 1 + (k + 1) % n, o + 1 + n + (k + 1) % n, o + 1 + n + k) for k in range(n)]
    f += [(o + 1 + n + k, o + 1 + n + (k + 1) % n, o + 1 + 2 * n) for k in range(n)]


def ajisai_parts(L, rng, leaf, b, v, f, mi, m, open_=1.0):
    """紫陽花の装飾花 1 つ（段階 56）: 萼 4 枚（ときに 3 枚・5 枚。b に足す）と、真ん中の小さな真花（v・f・mi に足す。マテリアルの番号 2）。
    m は花の向き（4×4。原点が花の中心、+Z が花の開く向き）。L は萼の長さ"""
    m = np.array(m)
    R, o = m[:3, :3], m[:3, 3]
    n = rng.choice((4, 4, 4, 4, 4, 3, 5))
    a0 = rng.uniform(0, 2 * math.pi)
    lift = math.radians(rng.uniform(4.0, 20.0)) + (1.0 - open_) * 1.0
    for k in range(n):
        a = a0 + 2 * math.pi * k / n + rng.gauss(0, 0.08)
        d, sd = np.array((math.cos(a), math.sin(a), 0.0)), np.array((math.sin(a), -math.cos(a), 0.0))
        t = lift + 0.05 * (k % 2) + rng.gauss(0, 0.05)
        tip = d * math.cos(t) + np.array((0, 0, 1.0)) * math.sin(t)
        nr = np.cross(sd, tip)
        P = np.stack((sd, tip, nr), 1)
        Ls = L * (1.0 + 0.12 * ((k % 2) - 0.5)) * rng.uniform(0.9, 1.1)      # 向かい合う 2 枚ずつ、大きさが少し違う
        pts = leaf.cup(rng) * np.array((1.0, 1.0, 0.5)) * Ls @ P.T + d * 0.04 * L
        b.add(leaf, pts @ R.T + o)
    vv, ff = [], []
    tama((0.0, 0.0, 0.05 * L), 0.09 * L, vv, ff, 5)
    k0 = len(v)
    v += [tuple(R @ np.asarray(q) + o) for q in vv]
    f += [tuple(i + k0 for i in q) for q in ff]
    mi += [2] * len(ff)


TEMARI, GAKU = 0, 1


def ajisai_hanabusa(name, rng, kind=TEMARI, L=0.015, detail=1, density=1.0, gaku=None, kuki=None, shin=None, kasen=None, open_=1.0):
    """紫陽花の花房 1 つ（段階 56）。原点が花房の付け根で、+Z へ開く。kind: TEMARI = 手毬咲き（装飾花だけの球）、GAKU = 額咲き
    （真ん中に小さな両性花が集まり、まわりを装飾花が囲む）。マテリアル: 0 萼、1 花柄、2 装飾花の真花、3 両性花。返り値は（メッシュ, 萼の枚数）"""
    v, f, mi, b = [], [], [], Build()
    leaf = Leaf(AJISAI, detail)
    if kind == TEMARI:
        # 半径 5 L の球の上 105° までに、装飾花を黄金角で並べる（直径 15 cm ほどの花房に、重なり合う 120 輪ほど）
        R0 = 5.0 * L
        c = np.array((0.0, 0.0, 0.62 * R0))
        n = max(int(120 * density), 8)
        lim = 1.0 - math.cos(math.radians(105.0))
        for i in range(n):
            z = 1.0 - lim * (i + 0.5) / n
            th = i * 2.39996 + rng.gauss(0, 0.15)
            s = math.sqrt(max(1.0 - z * z, 0.0))
            d = np.array((s * math.cos(th), s * math.sin(th), z))
            p = c + d * R0 * rng.uniform(0.9, 1.05)
            if detail and z < 0.25:     # 下の方の花は花柄が見える
                tube(Vector((0, 0, 0)), Vector(p - d * 0.3 * L), 0.0008, 0.0006, 2, 3, rng, v, f, 0.2)
                mi += [1] * (len(f) - len(mi))
            face = Vector(d) + Vector((rng.gauss(0, 0.25), rng.gauss(0, 0.25), rng.gauss(0, 0.25)))
            M = frame(face, rng.uniform(0, 6.3)).to_4x4()
            M.translation = Vector(p)
            ajisai_parts(L * rng.uniform(0.85, 1.15), rng, leaf, b, v, f, mi, M, open_)
    else:
        # 両性花: 半径 4 L の、ゆるく盛り上がった円盤に、直径 3〜5 mm のつぼみを並べる
        Rf = 4.0 * L
        n = max(int((260 if detail else 90) * density), 10)
        for i in range(n):
            r = Rf * math.sqrt((i + 0.5) / n)
            th = i * 2.39996
            z = 0.22 * Rf * (1.0 - (r / Rf) ** 2) + 0.4 * L
            k0 = len(f)
            tama((r * math.cos(th) + rng.gauss(0, 0.06 * L), r * math.sin(th) + rng.gauss(0, 0.06 * L), z + rng.gauss(0, 0.05 * L)), 0.13 * L * rng.uniform(0.8, 1.2), v, f, 5 if detail else 4)
            mi += [3] * (len(f) - k0)
        # まわりの装飾花（8〜12 輪）は、少し長い花柄の先で外向きに開く
        m = rng.randint(8, 12)
        for i in range(m):
            th = 2 * math.pi * (i + rng.uniform(-0.2, 0.2)) / m
            r = Rf * rng.uniform(1.05, 1.3)
            p = Vector((r * math.cos(th), r * math.sin(th), rng.uniform(0.3, 0.9) * L))
            tube(Vector((0.3 * r * math.cos(th), 0.3 * r * math.sin(th), 0.0)), p, 0.0009, 0.0007, 3, 3, rng, v, f, 0.2)
            mi += [1] * (len(f) - len(mi))
            face = Vector((0, 0, 1.0)) + Vector((math.cos(th), math.sin(th), 0.0)) * rng.uniform(0.25, 0.6) + Vector((rng.gauss(0, 0.12), rng.gauss(0, 0.12), 0))
            M = frame(face, rng.uniform(0, 6.3)).to_4x4()
            M.translation = p
            ajisai_parts(L * rng.uniform(1.15, 1.4), rng, leaf, b, v, f, mi, M, open_)
    me = b.mesh(name, gaku)
    parts = bpy.data.meshes.new(name + "Jiku")
    parts.from_pydata([tuple(x) for x in v], [], f)
    import bmesh

    bm = bmesh.new()
    bm.from_mesh(me)
    n0 = len(bm.faces)
    bm.from_mesh(parts)
    bm.faces.ensure_lookup_table()
    for q, k in zip(bm.faces[n0:], mi):
        q.material_index = k
        q.smooth = True
    bm.to_mesh(me)
    bm.free()
    bpy.data.meshes.remove(parts)
    for x in (kuki, shin, kasen):
        me.materials.append(x)
    return me, b.leaves


def ajisai_kabu(name="Ajisai", height=1.2, width=1.4, kind=TEMARI, stems=16, size=0.016, leaf_size=0.16, detail=1, seed=0, gaku=None, ha=None, kuki=None, shin=None, kasen=None,
                density=1.0, kinds=4, collection=None, open_=1.0):
    """紫陽花の株（段階 56）。根元から何本も立つ茎の先に花房を付け、その下に大きな葉を十字対生に 4〜6 対付ける。花の付かない、
    葉だけの茎も同じ数ほど立てる（株を葉で埋める）。
    茎と葉のオブジェクトを返す（花房は、その子のオブジェクト。花房のメッシュは kinds 種類だけで、使い回す）。
    gaku: 萼のマテリアル、ha: 葉、kuki: 茎と花柄、shin: 装飾花の真花、kasen: 額咲きの両性花"""
    rng = random.Random(seed)
    col = collection or bpy.context.scene.collection
    v, f, b = [], [], Build()
    leaf = Leaf(AJISAI_HA, detail)
    tips = []
    nha = int(0.9 * stems)
    for i in range(stems + nha):
        hana = i < stems
        a = 2 * math.pi * (i + rng.uniform(-0.3, 0.3)) / (stems if hana else max(nha, 1)) + (0.0 if hana else 0.4)
        rb = 0.12 * width * math.sqrt(rng.random())
        p = Vector((rb * math.cos(a), rb * math.sin(a), -0.05))
        rt = 0.5 * width * (0.25 + 0.75 * math.sqrt(rng.random())) * (1.0 if hana else 0.9)
        q = Vector((rt * math.cos(a), rt * math.sin(a), height * (0.72 + 0.28 * (1.0 - (rt / (0.5 * width)) ** 2)) * rng.uniform(0.92, 1.05) * (1.0 if hana else rng.uniform(0.6, 0.85))))
        mid = tube(p, q, 0.006, 0.0035, 7, 5, rng, v, f, 0.12)
        if hana:
            tips.append((q, (q - mid[-3]).normalized()))
        # 葉: 茎の上の方に、十字対生で 4〜6 対。上の対ほど小さい。葉だけの茎は、先にも 1 対
        rot = rng.uniform(0, math.pi)
        us = (0.3, 0.42, 0.54, 0.66, 0.78, 0.88) if hana else (0.45, 0.6, 0.74, 0.86, 0.97)
        for j, u in enumerate(us[len(us) - rng.choice((4, 5, 6) if hana else (3, 4, 5)):]):
            k = u * (len(mid) - 1)
            c = mid[int(k)].lerp(mid[min(int(k) + 1, len(mid) - 1)], k - int(k))
            sd = (mid[-1] - mid[0]).normalized()
            for g in (0, 1):
                ang = rot + j * 0.5 * math.pi + g * math.pi + rng.gauss(0, 0.2)
                out = Vector((math.cos(ang), math.sin(ang), 0.0))
                Ls = leaf_size * (1.15 - 0.3 * u) * max(rng.gauss(1.0, 0.12), 0.6)
                n = Vector((0, 0, 1.0)) + out * rng.uniform(0.3, 0.8) + Vector((rng.gauss(0, 0.2), rng.gauss(0, 0.2), 0))
                tip = out * 0.5 - sd * 0.1
                M = frame(n + tip, ang).to_4x4()
                M.translation = c + out * 0.006 + M.to_3x3() @ Vector((0, 0.5 * Ls, 0)) * 0.9
                b.add(leaf, leaf.bend(rng) * Ls, M)
    me = b.mesh(name, ha)
    tw = bpy.data.meshes.new(name + "Kuki")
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
    me.materials.append(kuki)
    body = bpy.data.objects.new(name, me)
    col.objects.link(body)
    made = [ajisai_hanabusa(f"{name}Hanabusa{i}", rng, kind, size, detail, density, gaku, kuki, shin, kasen, open_) for i in range(kinds)]
    total = 0
    for i, (q, d) in enumerate(tips):
        j = rng.randrange(kinds)
        o = bpy.data.objects.new(f"{name}Hanabusa{i}", made[j][0])
        total += made[j][1]
        s = rng.uniform(0.85, 1.15)
        up = (d + Vector((0, 0, 1.2))).normalized()
        R = up.to_track_quat("Z", "Y").to_matrix().to_4x4()
        o.matrix_world = Matrix.Translation(q) @ R @ Matrix.Rotation(rng.uniform(0, 6.3), 4, "Z") @ Matrix.Diagonal((s, s, s, 1))
        o.parent = body
        col.objects.link(o)
    body["blendrt_kabu"] = height
    body["blendrt_leaves"] = total
    return body


def _edasaki(p, nr, size, depth, rng, fusa, nobi, nobi_wari, kobu, kobu_size, seed):
    """刈り込みの枝先（段階 60）: 刈った面の下の枝先ごとに、葉を輪のように fusa 枚集めて付ける。刈ったあとに伸びた枝は
    面から外へ出て、先に葉の輪、途中に互い違いの葉を付ける。(葉の中心, 先の向き, 葉の面の向き) を返す"""
    m = len(p)
    if kobu > 0.0:                                     # 刈り込みばさみの面のうねり
        ofs = np.array([noise.noise(Vector(q / kobu_size) + Vector((seed * 7.1, 0, 0))) for q in p])
        p = p + nr * (kobu * ofs)[:, None]
    p = p + nr * rng.uniform(-depth, 0.1 * depth, m)[:, None]
    ax = nr + rng.normal(0.0, 0.3, (m, 3))
    ax /= np.linalg.norm(ax, axis=1, keepdims=True)
    ln = np.where(rng.random(m) < nobi_wari, rng.exponential(nobi, m), 0.0)
    ln = np.minimum(ln, 4.0 * nobi) if nobi > 0 else ln
    tip = p + ax * ln[:, None]
    # 枝先の葉の輪: 枝の軸から 50〜80° 開く
    k = fusa
    ii = np.repeat(np.arange(m), k)
    th = np.radians(rng.uniform(50.0, 80.0, m * k))
    ph = (np.tile(np.arange(k), m) + rng.uniform(-0.3, 0.3, m * k)) * (2 * math.pi / k) + np.repeat(rng.uniform(0, 2 * math.pi, m), k)
    pts, dirs, axs = [tip[ii]], [None], [ax[ii]]
    # 伸びた枝の途中の葉（1.5 cm ごとに、互い違い）
    js = [(i, t) for i in np.nonzero(ln > 0.02)[0] for t in np.arange(0.015, ln[i] - 0.01, 0.015)]
    if js:
        ji = np.array([j[0] for j in js])
        jt = np.array([j[1] for j in js])
        pts.append(p[ji] + ax[ji] * jt[:, None])
        axs.append(ax[ji])
        ii = np.concatenate((ii, ji))
        th = np.concatenate((th, np.radians(rng.uniform(40.0, 70.0, len(ji)))))
        ph = np.concatenate((ph, jt / 0.015 * math.pi + rng.uniform(-0.4, 0.4, len(ji))))
    P0, A = np.concatenate(pts), np.concatenate(axs)
    e1 = np.cross(A, np.array((0.0, 0.0, 1.0)))
    e1 = np.where(np.linalg.norm(e1, axis=1, keepdims=True) < 1e-3, np.array((1.0, 0.0, 0.0)), e1)
    e1 /= np.linalg.norm(e1, axis=1, keepdims=True)
    e2 = np.cross(A, e1)
    tt = A * np.cos(th)[:, None] + (e1 * np.cos(ph)[:, None] + e2 * np.sin(ph)[:, None]) * np.sin(th)[:, None]
    nl = A - tt * np.sum(A * tt, 1, keepdims=True)
    nl /= np.maximum(np.linalg.norm(nl, axis=1, keepdims=True), 1e-9)
    L = size * np.clip(rng.normal(1.0, 0.18, len(P0)), 0.55, 1.5)
    return P0 + tt * (0.55 * L)[:, None], tt, nl, L


def karikomi_ha(name, base, ha, size=0.03, density=10000.0, depth=0.03, seed=0, ground=None, collection=None, tilt=0.55,
                fusa=0, nobi=0.0, nobi_wari=0.0, kobu=0.0, kobu_size=0.15):
    """刈り込み（段階 57）: base（丸く刈った株の、なめらかな形のメッシュのオブジェクト）の表を、小さな葉で覆ったオブジェクトを作って返す。
    サツキやツゲの刈り込みは、長さ 2〜3 cm の葉が表に何枚も重なってできている。葉は外を向き（ばらつき 30° ほど）、表から depth の厚さの中に入る。
    size: 葉の長さ（m）、density: 表 1 m² あたりの枚数、ground: これより低い所（ワールドの z）には付けない、tilt: 葉の向きのばらつき。
    遠くの木の樹冠にも使う（葉を大きめにして、tilt を大きくすると、すき間のある、ふわっとした縁になる）。
    fusa（段階 60）を 1 以上にすると、葉を 1 枚ずつではなく枝先ごとに fusa 枚の輪で付ける（density は葉の枚数のまま）。
    nobi: 刈ったあとに伸びた枝の長さの平均（m）、nobi_wari: 伸びた枝先の割合、kobu: 刈った面のうねりの大きさ（m）"""
    rng = np.random.default_rng(seed)
    me = base.data
    mw = np.array(base.matrix_world)
    co = np.empty(len(me.vertices) * 3)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3) @ mw[:3, :3].T + mw[:3, 3]
    me.calc_loop_triangles()
    tri = np.empty(len(me.loop_triangles) * 3, np.int64)
    me.loop_triangles.foreach_get("vertices", tri)
    tri = tri.reshape(-1, 3)
    vn = np.zeros_like(co)
    a, b, c = co[tri[:, 0]], co[tri[:, 1]], co[tri[:, 2]]
    fn = np.cross(b - a, c - a)
    for k in range(3):
        np.add.at(vn, tri[:, k], fn)
    vn /= np.maximum(np.linalg.norm(vn, axis=1, keepdims=True), 1e-12)
    area = 0.5 * np.linalg.norm(fn, axis=1)
    if ground is not None:
        area = np.where((a[:, 2] + b[:, 2] + c[:, 2]) / 3.0 > ground, area, 0.0)
    n = int(area.sum() * density / max(fusa, 1))
    if n == 0:
        return None
    t = rng.choice(len(tri), n, p=area / area.sum())
    u, v = rng.random(n), rng.random(n)
    flip = u + v > 1.0
    u, v = np.where(flip, 1.0 - u, u), np.where(flip, 1.0 - v, v)
    w = 1.0 - u - v
    p = a[t] * w[:, None] + b[t] * u[:, None] + c[t] * v[:, None]
    nr = vn[tri[t, 0]] * w[:, None] + vn[tri[t, 1]] * u[:, None] + vn[tri[t, 2]] * v[:, None]
    nr /= np.linalg.norm(nr, axis=1, keepdims=True)
    if fusa >= 1:
        p, tt, nl, L = _edasaki(p, nr, size, depth, rng, fusa, nobi, nobi_wari, kobu, kobu_size, seed)
        n = len(p)
        ss = np.cross(tt, nl)
        p = p + tt * (0.3 * L)[:, None]               # 下で引く分を戻す（葉の中心は _edasaki が決めた）
    else:
        # 葉の向き: 外向きから傾け、先の向きは好きな向き
        nl = nr + rng.normal(0.0, tilt, (n, 3))
        nl /= np.linalg.norm(nl, axis=1, keepdims=True)
        rot = rng.uniform(0.0, 2 * math.pi, n)
        tt = np.stack((np.cos(rot), np.sin(rot), np.zeros(n)), 1)
        tt -= nl * np.sum(tt * nl, 1, keepdims=True)
        tt /= np.maximum(np.linalg.norm(tt, axis=1, keepdims=True), 1e-9)
        ss = np.cross(tt, nl)
        L = size * np.clip(rng.normal(1.0, 0.18, n), 0.55, 1.5)
        p = p + nr * rng.uniform(-depth, 0.2 * depth, n)[:, None]
    kinds = iroiro(SAKURA, 0, seed, 6)
    pick = rng.integers(0, len(kinds), n)
    vs, fs, uvs, off = [], [], [], 0
    for k, leaf in enumerate(kinds):
        idx = np.nonzero(pick == k)[0]
        if not len(idx):
            continue
        lv = leaf.v
        z = -0.12 * leaf.r ** 2 + 0.12 * leaf.fold          # 少し反らせ、脈で折る
        q = lv[None, :, 0:1] * ss[idx, None, :] + lv[None, :, 1:2] * tt[idx, None, :] + z[None, :, None] * nl[idx, None, :]
        q = q * L[idx, None, None] + (p[idx] - tt[idx] * (0.3 * L[idx])[:, None])[:, None, :]
        m = len(lv)
        vs.append(q.reshape(-1, 3))
        fs.append((leaf.f[None, :, :] + (off + m * np.arange(len(idx)))[:, None, None]).reshape(-1, 3))
        uv1 = np.stack((0.02 + 0.48 * (lv[:, 0] + 1.0), 0.02 + 0.48 * (lv[:, 1] + 0.6)), 1)[leaf.f]      # (面, 3, 2)
        ids = idx.astype(np.float64)
        tile = np.stack((ids % TILES, ids // TILES), 1)
        uvs.append((uv1[None, :, :, :] + tile[:, None, None, :]).reshape(-1, 2))
        off += m * len(idx)
    v_all, f_all = np.concatenate(vs), np.concatenate(fs)
    org = np.array(base.matrix_world.translation)
    me2 = bpy.data.meshes.new(name)
    me2.vertices.add(len(v_all))
    me2.vertices.foreach_set("co", (v_all - org).astype(np.float32).ravel())
    me2.loops.add(len(f_all) * 3)
    me2.loops.foreach_set("vertex_index", f_all.astype(np.int32).ravel())
    me2.polygons.add(len(f_all))
    me2.polygons.foreach_set("loop_start", np.arange(0, len(f_all) * 3, 3, dtype=np.int32))
    me2.polygons.foreach_set("use_smooth", np.ones(len(f_all), bool))
    me2.uv_layers.new(name="UVMap").data.foreach_set("uv", np.concatenate(uvs).astype(np.float32).ravel())
    me2.materials.append(ha)
    me2.update(calc_edges=True)
    o = bpy.data.objects.new(name, me2)
    o.location = tuple(org)
    o["blendrt_leaves"] = n
    (collection or bpy.context.scene.collection).objects.link(o)
    return o


def hana_material(name="Hanabira", **kw):
    """花びらのマテリアルを作る（段階 55）。kw はマテリアルの設定（hana_*）"""
    m = bpy.data.materials.new(name)
    if m.node_tree is None:
        m.use_nodes = True
    b = next(n for n in m.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    b.inputs["Base Color"].default_value = (0.78, 0.62, 0.66, 1)
    b.inputs["Roughness"].default_value = 0.5
    b.inputs["IOR"].default_value = 1.45
    m.diffuse_color = (0.78, 0.62, 0.66, 1)
    g = m.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), "use_hana": True, **kw}
    return m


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
