"""庭石の形（段階 57）。(頂点, 面) を返し、mesh() でオブジェクトにする。

庭石は、球を平面で何度も削って作る。山石は、大きく割れた面と角の欠けで角ばらせ、青石（緑泥片岩）は層の面で薄く割って、縁に層の段を付け、
川石は角を丸めて削る。上の面（天端）を平らぎみにして、石の高さの 3 割ほどを地面に埋めて据える（根入れ）。

素材（段階 60）は、粒・くぼみ・うねり・割れ目の凹凸と、鉱物の粒・汚れ・雨の筋・地衣類・苔の色をノードで付ける（sozai）。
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
    """庭石。kind は 'yama'（角ばった山石）・'ao'（層に沿って割れた青石）・'kawa'（角の丸い川石）・'tobi'（飛石。段階 60）。size は（半径 x, 半径 y, 地面から上の高さ）。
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
                planes.append((d, rng.uniform(lo, hi), 0.012))     # 風化で、割れ面の縁は少し丸い（段階 60）
        planes.append((top, rng.uniform(0.50, 0.62), 0.012))
    elif kind == "ao":
        # 層の面で上下を割り、横はまばらに割る
        planes += [(lay, rng.uniform(0.32, 0.42), 0.035), (-lay, rng.uniform(0.30, 0.40), 0.035)]
        for n, lo, hi in ((4, 0.66, 0.88), (6, 0.88, 0.98)):
            for _ in range(n):
                d = Vector((rng.gauss(0, 1), rng.gauss(0, 1), rng.gauss(0, 1)))
                d -= lay * d.dot(lay) * 0.7          # 層に直角な割れ目が多い
                planes.append((d.normalized(), rng.uniform(lo, hi), 0.05))
    elif kind == "tobi":
        # 飛石: 平らな天端と、踏まれて丸くなった縁。横は少し外へ開いて地面に入る
        planes.append((Vector((rng.gauss(0, 0.03), rng.gauss(0, 0.03), 1)).normalized(), 0.30, 0.05))
        n = rng.choice((5, 6))
        for k in range(n):
            a = 2 * math.pi * (k + rng.uniform(-0.35, 0.35)) / n
            planes.append((Vector((math.cos(a), math.sin(a), 0.2)).normalized(), rng.uniform(0.70, 0.92), 0.05))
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
        if kind not in ("ao", "tobi"):
            q.x, q.y = q.x * (1.0 - 0.16 * q.z), q.y * (1.0 - 0.16 * q.z)       # 下が広く、上がすぼまる（据えて落ち着く形）
        if kind == "kawa":
            q *= 1 + 0.05 * noise.noise(p * 1.3 + s)
        elif kind == "tobi":
            q.x, q.y = q.x * (1 + 0.10 * noise.noise(p * 0.9 + s)), q.y * (1 + 0.10 * noise.noise(p * 0.9 + s + Vector((3, 0, 0))))
            q.z += 0.012 * noise.noise(p * 3.0 + s)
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
# 庭石の素材（段階 60）
# ---------------------------------------------------------------------------
# 石の種類ごとの色（リニアの反射率）: 地の色, 粒の色（斑点）, 汚れ・さびの色, 粗さ。どれも見積もり（風化した庭石の写真の明るさに合わせた）
ISHI_IRO = {
    "chert": ((0.062, 0.060, 0.056), (0.115, 0.110, 0.100), (0.13, 0.085, 0.055), 0.62),     # チャート: 黒みのある灰色に、鉄さびのすじ
    "tanba": ((0.105, 0.092, 0.076), (0.175, 0.150, 0.118), (0.10, 0.075, 0.05), 0.80),      # 丹波の山石: 茶色がかった灰色
    "yama": ((0.095, 0.080, 0.064), (0.160, 0.130, 0.100), (0.19, 0.11, 0.055), 0.82),       # 鞍馬石のような山石: 鉄さびの茶
    "ao": ((0.060, 0.082, 0.072), (0.115, 0.140, 0.122), (0.075, 0.07, 0.055), 0.55),        # 青石（緑泥片岩）: 緑がかった灰色、雲母で少しつや
    "kawa": ((0.120, 0.116, 0.108), (0.035, 0.035, 0.033), (0.09, 0.075, 0.058), 0.75),      # 御影石: 明るい長石・石英に、黒雲母の粒
}
KOKE = ((0.034, 0.055, 0.010), (0.080, 0.110, 0.025))          # 苔（地面の苔と同じ）
CHII = ((0.19, 0.21, 0.17), (0.29, 0.29, 0.27))                # 地衣類: 灰緑のウメノキゴケのたぐい、白っぽい痂状地衣


def sozai(name, kind="chert", chii=1.0, koke=1.0, fumu=False, seed=0):
    """庭石の素材。ノードで、粒・くぼみ・うねり・割れ目の凹凸と、粒の斑点・汚れ・雨の筋・地衣類・苔の色を付ける。
    オブジェクトの原点が地面の高さにあるとして、根元に苔と土を付ける。chii は地衣類、koke は苔の多さ（0〜1）。
    fumu は踏まれる飛石（上の面の地衣類を減らし、凹凸を浅くする）"""
    base, tsubu, yogore, rough = ISHI_IRO[kind]
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    N, L = nt.nodes, nt.links
    b = N["Principled BSDF"]
    o = Vector((seed * 13.7, seed * 5.3, seed * 2.9))

    def node(t, **kw):
        n = N.new(t)
        for k, v in kw.items():
            setattr(n, k, v)
        return n

    tc = node("ShaderNodeTexCoord")
    P = node("ShaderNodeVectorMath", operation="ADD")
    L.new(tc.outputs["Object"], P.inputs[0])
    P.inputs[1].default_value = o
    P = P.outputs[0]
    geo = node("ShaderNodeNewGeometry")
    nz = node("ShaderNodeSeparateXYZ")
    L.new(geo.outputs["Normal"], nz.inputs[0])
    nz = nz.outputs["Z"]
    hz = node("ShaderNodeSeparateXYZ")
    L.new(tc.outputs["Object"], hz.inputs[0])
    hz = hz.outputs["Z"]

    def noise(scale, detail=4.0, rough=0.55, vec=P):
        n = node("ShaderNodeTexNoise")
        n.inputs["Scale"].default_value, n.inputs["Detail"].default_value, n.inputs["Roughness"].default_value = scale, detail, rough
        L.new(vec, n.inputs["Vector"])
        return n.outputs["Fac"]

    def rng(x, a, b2, c=0.0, d=1.0):
        n = node("ShaderNodeMapRange", clamp=True)
        L.new(x, n.inputs["Value"])
        n.inputs["From Min"].default_value, n.inputs["From Max"].default_value = a, b2
        n.inputs["To Min"].default_value, n.inputs["To Max"].default_value = c, d
        return n.outputs["Result"]

    def math_(op, x, y):
        n = node("ShaderNodeMath", operation=op)
        for i, v in enumerate((x, y)):
            if isinstance(v, (int, float)):
                n.inputs[i].default_value = v
            else:
                L.new(v, n.inputs[i])
        return n.outputs[0]

    def mix(fac, a, b2, blend="MIX"):
        n = node("ShaderNodeMix", data_type="RGBA", blend_type=blend, clamp_result=True)
        for i, v in ((0, fac), (6, a), (7, b2)):
            if isinstance(v, (int, float)):
                n.inputs[i].default_value = v
            elif isinstance(v, tuple):
                n.inputs[i].default_value = (*v, 1.0)
            else:
                L.new(v, n.inputs[i])
        return n.outputs[2]

    # --- 凹凸（高さは m）: 粒 3 mm・くぼみ 3 cm・うねり 25 cm と、割れ目 ---
    g = noise(330.0, 2.0, 0.6)
    pit = noise(34.0, 5.0, 0.55)
    big = noise(4.0, 3.0, 0.5)
    w = node("ShaderNodeTexVoronoi", feature="DISTANCE_TO_EDGE")
    w.inputs["Scale"].default_value = 1.4
    dist = node("ShaderNodeVectorMath", operation="MULTIPLY_ADD")      # 割れ目の線をうねらせる
    nc = node("ShaderNodeTexNoise")
    nc.inputs["Scale"].default_value, nc.inputs["Detail"].default_value = 6.0, 3.0
    L.new(P, nc.inputs["Vector"])
    L.new(nc.outputs["Color"], dist.inputs[0])
    dist.inputs[1].default_value = (0.06, 0.06, 0.06)
    L.new(P, dist.inputs[2])
    L.new(dist.outputs[0], w.inputs["Vector"])
    ware = rng(w.outputs["Distance"], 0.0, 0.006, 1.0, 0.0)          # 割れ目の上で 1
    ware = math_("MULTIPLY", ware, rng(noise(1.3, 2.0, 0.5), 0.56, 0.62))    # 割れ目は、ところどころにだけ通る
    hk = (1.0 if not fumu else 0.45)
    h = math_("MULTIPLY", g, 0.0014 * hk)
    h = math_("ADD", h, math_("MULTIPLY", pit, 0.010 * hk))
    h = math_("ADD", h, math_("MULTIPLY", big, 0.02))
    h = math_("SUBTRACT", h, math_("MULTIPLY", ware, 0.003))
    h_ch = h      # 地衣類の盛り上がりは、色を決めてから足す
    bump = node("ShaderNodeBump")
    bump.inputs["Strength"].default_value, bump.inputs["Distance"].default_value = 1.0, 1.0
    hb = bump.inputs["Height"]
    L.new(bump.outputs["Normal"], b.inputs["Normal"])

    # --- 色 ---
    c = mix(rng(g, 0.56, 0.62), base, tsubu)                           # 鉱物の粒の斑点
    c = mix(rng(big, 0.35, 0.7), c, tuple(x * 0.62 for x in base), "MIX")      # 大きなむら（風化・汚れ）
    c = mix(rng(pit, 0.46, 0.30, 0.0, 0.55), c, tuple(x * 0.45 for x in base))   # くぼみにたまった汚れ
    c = mix(math_("MULTIPLY", ware, 0.8), c, tuple(x * 0.35 for x in base))       # 割れ目の奥
    sk = node("ShaderNodeVectorMath", operation="MULTIPLY")                 # 雨の筋: 縦に伸ばした模様を、横を向いた面に
    L.new(P, sk.inputs[0])
    sk.inputs[1].default_value = (7.0, 7.0, 0.5)
    suji = math_("MULTIPLY", rng(noise(1.0, 3.0, 0.5, sk.outputs[0]), 0.52, 0.66), rng(nz, 0.6, 0.1))
    c = mix(math_("MULTIPLY", suji, 0.8), c, yogore)
    # 地衣類: 上・横を向いた面に、輪郭のはっきりしたまだら（灰緑の大きなものと、白っぽい小さなもの）
    up = rng(nz, -0.35, 0.35)
    if fumu:
        up = math_("MULTIPLY", up, rng(nz, 0.95, 0.7))       # 踏まれる天端には付かない
    n1 = noise(5.0, 8.0, 0.7)
    ch1 = math_("MULTIPLY", rng(n1, 0.585, 0.60), math_("MULTIPLY", up, chii))
    fuchi = math_("MULTIPLY", ch1, rng(n1, 0.615, 0.60))          # 地衣類の縁（外へ広がる若い所は明るい）
    ch2 = math_("MULTIPLY", rng(noise(16.0, 6.0, 0.65), 0.675, 0.69), math_("MULTIPLY", up, chii))
    nai = mix(rng(noise(70.0, 3.0, 0.6), 0.35, 0.65), tuple(x * 0.72 for x in CHII[0]), CHII[0])     # 中は濃淡のある灰緑
    c = mix(ch1, c, mix(fuchi, nai, CHII[1]))
    c = mix(ch2, c, CHII[1])
    # 苔: 上を向いた面のくぼみと、根元（地面から 6 cm）
    ue = math_("MULTIPLY", rng(nz, 0.7, 0.95), rng(noise(5.0, 4.0, 0.6), 0.52, 0.60))
    ne = rng(math_("ADD", hz, math_("MULTIPLY", noise(8.0, 4.0, 0.6), 0.06)), 0.07, 0.02)
    kk = math_("MULTIPLY", math_("MAXIMUM", ue, ne), koke)
    c = mix(kk, c, mix(rng(g, 0.4, 0.62), KOKE[0], KOKE[1]))
    tsuchi = rng(hz, 0.035, -0.01)                                      # 土の汚れ（根元のすぐ上）
    c = mix(math_("MULTIPLY", tsuchi, 0.7), c, (0.08, 0.06, 0.04))
    L.new(c, b.inputs["Base Color"])
    L.new(math_("ADD", h_ch, math_("MULTIPLY", math_("MAXIMUM", ch1, ch2), 0.0006)), hb)      # 地衣類は 0.6 mm 盛り上がる
    r = math_("ADD", rough, math_("MULTIPLY", math_("MAXIMUM", math_("MAXIMUM", ch1, ch2), kk), 0.95 - rough))
    L.new(r, b.inputs["Roughness"])
    return m


# ---------------------------------------------------------------------------
# 来歴から作る庭石（段階 60）
# ---------------------------------------------------------------------------
# 岩石（gan）: 'chert'（層状チャート）・'ao'（緑色片岩、青石）・'kakou'（花崗岩・花崗閃緑岩）・'kurama'（鞍馬石。錆の帯の出る花崗閃緑岩）
# 採り方（tori）: 'yama'（山石。節理の塊が山で風化した）・'kawa'（川石。流されて角が削れた）・'wari'（割石。石切り場で割った）
#
# 形は、岩石の割れ方の平面（層・片理・節理・割れ目）を半空間として重ね、その滑らかな最大
#   F(x) = s log Σ exp((n_i·x − d_i) / s)
# の 0 の面にする。s は角の丸み（m）で、風化は角から（面が 2 つ・3 つ近い所ほど多く）進むので、玉ねぎ状風化・川の磨耗の
# 「角が先に丸まる」性質を表す（Spheroidal weathering、川礫の丸み IRn = 1 − k e^(−λd)）。中心から見て、どの向きにも 1 度だけ
# 面を横切る形（星形）なので、球の頂点を中心からの光線に沿って面まで動かして作る。
_np = None


def _numpy():
    global _np
    if _np is None:
        import numpy
        _np = numpy
    return _np


def _vnoise(p, seed):
    """3 次元の値ノイズ（−1〜1）。p は (N, 3) の配列（格子の単位）"""
    np = _numpy()
    i = np.floor(p).astype(np.int64)
    f = p - i
    u = f * f * (3 - 2 * f)
    def h(ix, iy, iz):
        k = (ix * 73856093) ^ (iy * 19349663) ^ (iz * 83492791) ^ (seed * 2654435761)
        k = (k ^ (k >> 13)) * 1274126177
        k = k ^ (k >> 16)
        return ((k & 0xFFFFFF) / float(0xFFFFFF)) * 2 - 1
    out = 0
    for dx in (0, 1):
        for dy in (0, 1):
            for dz in (0, 1):
                w = (u[:, 0] if dx else 1 - u[:, 0]) * (u[:, 1] if dy else 1 - u[:, 1]) * (u[:, 2] if dz else 1 - u[:, 2])
                out = out + w * h(i[:, 0] + dx, i[:, 1] + dy, i[:, 2] + dz)
    return out


def _fbm(p, seed, oct=4):
    v, a, s = 0, 1.0, 0.0
    for k in range(oct):
        v = v + a * _vnoise(p * (2.0 ** k), seed + 17 * k)
        s += a
        a *= 0.5
    return v / s


def _sub_for(size):
    """頂点の間隔が 1 cm 前後になる細かさ（5: 2 万 480 三角形、6: 8 万 1920 三角形）。チャートの層の間の泥の溝（幅 2〜4 mm）を
    形と色に出すには、大きな石で 6 が要る"""
    r = max(size)
    return 6 if r > 0.32 else 5


def raireki(gan, tori, size, seed=0, tilt=None, sub=None):
    """来歴から庭石の形を作る。size は（半径 x, 半径 y, 地面から上の高さ）（m）。
    (頂点, 面, 属性) を返す。属性は頂点ごとの 0〜1 の値で、素材が色に使う:
      doro: チャートの層の間の泥（珪質粘土岩）、shiro: 片岩の石英の脈、sabi: 鞍馬石のはがれた殻の縁の錆、ware: 割った新しい面。
    mesh(…, attrs=属性) で UV に入れる"""
    np = _numpy()
    rng = random.Random(seed * 7919 + 13)
    a, b, c = size
    sink = 0.30
    h = c / (1 - sink) / 2                       # 地面の下も入れた高さの半分
    vs, fs = _icosphere(sub or _sub_for(size))
    D = np.array([tuple(q) for q in vs])         # 球の頂点 = 中心からの向き

    def unit(v):
        v = np.asarray(v, float)
        return v / np.linalg.norm(v)

    # 層・片理の向き: 据えるときに少し傾ける
    t = math.radians((rng.uniform(10, 45) if gan in ("chert", "ao") else rng.uniform(0, 30)) if tilt is None else tilt)
    az = rng.uniform(0, 2 * math.pi)
    ln = unit((math.sin(t) * math.cos(az), math.sin(t) * math.sin(az), math.cos(t)))
    j1 = unit(np.cross(ln, (math.cos(az + 1.3), math.sin(az + 1.3), 0.0)))
    j2 = unit(np.cross(ln, j1))
    j2 = unit(j2 + np.cross(ln, j2) * math.tan(math.radians(rng.uniform(-15, 15))))     # 2 組めの節理は直角から ±15°
    E = np.array([a, b, h])

    def support(n):
        return float(np.abs(n) @ E)              # 箱の、その向きの広がり

    P = []                                       # (法線, 距離)
    if gan in ("chert", "ao"):
        # 層（片理）の面で上下を、それに直角な 2 組の節理で横を割る（節理の間隔 ≈ 層の厚さ。Huang & Angelier 1989）
        P += [(ln, support(ln) * rng.uniform(0.55, 0.8)), (-ln, support(ln) * rng.uniform(0.55, 0.8))]
        for jn, e in ((j1, a), (j2, b)):
            P += [(jn, support(jn) * rng.uniform(0.60, 0.92)), (-jn, support(jn) * rng.uniform(0.60, 0.92))]
        if tori == "yama":
            # 山で転がるうちに、節理の面の 1 つは割れて欠けている
            k = rng.randrange(2, 6)
            n0 = P[k][0]
            n = unit(n0 + np.array((rng.gauss(0, 0.5), rng.gauss(0, 0.5), rng.gauss(0, 0.5))))
            P[k] = (n, support(n) * rng.uniform(0.5, 0.75))
        nf = 9 if gan == "chert" else 5          # チャートは貝殻状に欠けやすい
        for _ in range(nf):
            n = unit((rng.gauss(0, 1), rng.gauss(0, 1), rng.gauss(0, 0.8)))
            P.append((n, support(n) * rng.uniform(0.55, 0.88)))
    else:
        # 花崗岩: ほぼ直交する 3 組の節理の塊（Corestone の元）
        for jn in (j1, j2, ln):
            P += [(jn, support(jn) * rng.uniform(0.95, 1.0)), (-jn, support(jn) * rng.uniform(0.95, 1.0))]
        for _ in range(5):
            n = unit((rng.gauss(0, 1), rng.gauss(0, 1), rng.gauss(0, 1)))
            P.append((n, support(n) * rng.uniform(0.70, 0.92)))
    mn = min(a, b, h)
    if tori == "kawa":
        s = mn * rng.uniform(0.35, 0.5)          # 川で角が削れて丸い（IRn が 1 に近い）
    elif tori == "wari":
        s = 0.008                                # 割って、角を少し落とした（面取り）
    elif gan in ("kakou", "kurama"):
        s = mn * rng.uniform(0.18, 0.28)         # 玉ねぎ状風化で角から丸まった核石
    else:
        s = mn * rng.uniform(0.07, 0.12)         # 硬いチャート・片岩の山石も、山で長く風化して角が丸い
    N = np.array([p[0] for p in P])
    d = np.array([p[1] for p in P])

    def F(x):                                    # x: (K, 3)
        z = (x @ N.T - d) / s
        m = z.max(axis=1)
        return s * (m + np.log(np.exp(z - m[:, None]).sum(axis=1)))

    lo = np.zeros(len(D))
    hi = np.full(len(D), 3.0 * max(a, b, h))
    for _ in range(40):
        mid = (lo + hi) / 2
        out = F(D * mid[:, None]) > 0
        hi = np.where(out, mid, hi)
        lo = np.where(out, lo, mid)
    r = (lo + hi) / 2
    X = D * r[:, None]

    # --- 面の細かな形 ---
    attr = {k: np.zeros(len(D)) for k in ("doro", "shiro", "sabi", "ware")}
    dl = np.zeros(len(D))                        # 中心からの向きに沿った出入り（m）
    if tori == "yama":
        # 山での風化のむら（鉱物・割れ目ごとに溶ける速さが違う）: 5〜10 cm のうねりと 1〜2 cm の凹凸
        dl += 0.014 * _fbm(X / 0.16, seed + 4, 2) + 0.006 * _fbm(X / 0.09, seed + 1, 3) + 0.0025 * _fbm(X / 0.018, seed + 2, 2)
    elif tori == "kawa":
        dl += 0.002 * _fbm(X / 0.12, seed + 1, 2)
    else:
        dl += 0.0015 * _fbm(X / 0.03, seed + 1, 3)          # 割れ面の細かな起伏
    z = X @ ln                                               # 層（片理）に直角な位置
    if gan == "chert":
        # 層: 厚さ 2〜8 cm（丹波帯は 0.5〜10 cm）。間の泥（数 mm）は風化で抜けて溝になる
        bounds, q = [], -h * 1.1
        while q < h * 1.1:
            q += rng.uniform(0.02, 0.08)
            bounds.append(q)
        g = np.zeros(len(D))
        for q in bounds:
            w = rng.uniform(0.002, 0.004)
            g = np.maximum(g, np.exp(-((z - q) / w) ** 2))
        attr["doro"] = g
        if tori != "wari":
            dl -= (0.005 if tori == "yama" else 0.002) * g
    elif gan == "ao":
        # 片理: 5〜10 mm ごとにはがれる薄い段（風化した面ほど深い）と、石英の脈（幅 5〜30 mm、硬いので少し出る）
        per = rng.uniform(0.005, 0.010)
        u = z / per + 0.6 * _fbm(X / 0.15, seed + 3, 2)
        k = u - np.floor(u)
        dl -= (0.0012 if tori != "kawa" else 0.0004) * k * k
        veins = []
        for _ in range(rng.choice((1, 2, 2, 3))):
            veins.append((ln, rng.uniform(-0.8, 0.8) * h, rng.uniform(0.005, 0.03)))
        if rng.random() < 0.5:                               # 片理を切る脈
            veins.append((unit(ln + j1 * rng.uniform(1.5, 3.0)), rng.uniform(-0.4, 0.4) * min(a, b), rng.uniform(0.005, 0.012)))
        sh = np.zeros(len(D))
        for vn, q, w in veins:
            y = X @ vn - q + 0.004 * _fbm(X / 0.05, seed + 5, 2)
            sh = np.maximum(sh, np.clip(1.5 - np.abs(y) / (w / 2), 0, 1))
        attr["shiro"] = sh
        dl += 0.0015 * sh
    elif gan in ("kakou", "kurama") and tori != "wari":
        # 玉ねぎ状にはがれる殻: はがれた深さが場所で違い、殻の縁が段になる。鞍馬石は殻の縁に錆の帯が出る
        shell = rng.uniform(0.010, 0.020)
        sp = np.maximum(0, 0.5 + _fbm(X / 0.12, seed + 7, 3)) * 2.2       # はがれた殻の数（実数）
        if tori == "kawa":
            sp *= 0.3
        n_sh = np.floor(sp)
        dl -= shell * 0.35 * n_sh
        e = sp - n_sh
        attr["sabi"] = np.exp(-((e - 0.0) / 0.12) ** 2) * (n_sh > 0) + np.exp(-((e - 1.0) / 0.12) ** 2)
    if tori == "wari":
        # 割った面（いちばん上の面）は新しい
        up = X @ np.array([0.0, 0.0, 1.0])
        attr["ware"] = (up > h * 0.85).astype(float)
    X = X + D * dl[:, None]

    # 頼まれた大きさにそろえ、全体の高さの 3 割を地面に埋める（根入れ）
    X[:, 0] *= a / np.abs(X[:, 0]).max()
    X[:, 1] *= b / np.abs(X[:, 1]).max()
    zmin, zmax = X[:, 2].min(), X[:, 2].max()
    X[:, 2] = (X[:, 2] - zmax) * (2 * h / (zmax - zmin)) + c
    v = [tuple(p) for p in X]
    return v, [tuple(q) for q in fs], {k: list(map(float, np.clip(x, 0, 1))) for k, x in attr.items()}


# 岩石の色（リニアの反射率）: 新しい割れ面, 風化した面, 粒の斑点, 粗さ。測った値は見つからず、写真の明るさに合わせた見積もり
GAN_IRO = {
    "chert": ((0.045, 0.045, 0.043), (0.085, 0.083, 0.077), (0.060, 0.058, 0.054), 0.55),     # 黒〜灰。風化すると明るい灰の皮になる
    "ao": ((0.050, 0.075, 0.064), (0.075, 0.090, 0.078), (0.100, 0.125, 0.108), 0.50),        # 緑泥石の青緑。白雲母で少しつや
    "kakou": ((0.30, 0.29, 0.27), (0.17, 0.165, 0.152), (0.035, 0.035, 0.033), 0.75),          # 長石・石英に黒雲母の粒。風化で灰色にくすむ
    "kurama": ((0.24, 0.23, 0.21), (0.16, 0.135, 0.105), (0.035, 0.033, 0.030), 0.78),         # 花崗閃緑岩。磁硫鉄鉱が錆びて茶色を帯びる
}
DORO = (0.11, 0.065, 0.040)      # チャートの層の間の泥（鉄を含む珪質粘土岩）
SHIRO = (0.26, 0.26, 0.24)       # 石英の脈（風化して汚れた白）
SABI = (0.16, 0.09, 0.045)      # 水酸化鉄の錆
# 地衣類（2 種類）: 痂状（ヘリトリゴケのたぐい。灰白で縁に黒い線）と、葉状（ウメノキゴケのたぐい。灰色がかった水色）。
#   痂状: 直径で 0.8 mm/年（R. geographicum の 10〜50 mm の頃。Bradwell & Armstrong 2007）、着生まで 8 年（墓石。Innes 1983）
#   葉状: 半径で 0.7 mm/年（葉状地衣は 1〜5 mm/年。ウメノキゴケの差し渡し 10 cm ほどに合わせて遅め）、寿命 150 年
CHII_KA = (0.20, 0.205, 0.19)
CHII_YO = (0.17, 0.20, 0.19)
CHII_KI = (0.15, 0.165, 0.06)    # チズゴケ（Rhizocarpon geographicum）のたぐい: 黄緑


def sozai_raireki(name, gan="chert", tori="yama", nen=100.0, kita=(0.0, 1.0, 0.0), fumu=False, seed=0):
    """来歴から決める庭石の素材（段階 60）。nen は庭に据えてからの年数。山石は、山で上を向いていた面にもとから地衣類が付いて
    いるとして 40 年足す。kita はワールドの北の向き（苔は北面に多く、地衣類は南・上の面に多い）。fumu は踏まれる飛石の天端。
    頂点の属性 doro・shiro・sabi・ware（raireki が作る）を色に使う"""
    new, old, tsubu, rough = GAN_IRO[gan]
    T = nen + (40.0 if tori == "yama" else 0.0)
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    N, L = nt.nodes, nt.links
    b = N["Principled BSDF"]
    off = Vector((seed * 13.7, seed * 5.3, seed * 2.9))

    def node(t, **kw):
        n = N.new(t)
        for k, v in kw.items():
            setattr(n, k, v)
        return n

    def inp(sock, v):
        if isinstance(v, (int, float)):
            sock.default_value = v
        elif isinstance(v, tuple):
            sock.default_value = (*v, 1.0) if len(v) == 3 and sock.type == "RGBA" else v
        else:
            L.new(v, sock)

    def math_(op, x, y=0.0, z=None):
        n = node("ShaderNodeMath", operation=op)
        inp(n.inputs[0], x)
        inp(n.inputs[1], y)
        if z is not None:
            inp(n.inputs[2], z)
        return n.outputs[0]

    def rng(x, a, b2, c=0.0, d=1.0):
        n = node("ShaderNodeMapRange", clamp=True)
        inp(n.inputs["Value"], x)
        n.inputs["From Min"].default_value, n.inputs["From Max"].default_value = a, b2
        n.inputs["To Min"].default_value, n.inputs["To Max"].default_value = c, d
        return n.outputs["Result"]

    def mix(fac, a, b2):
        n = node("ShaderNodeMix", data_type="RGBA", clamp_result=True)
        inp(n.inputs[0], fac)
        inp(n.inputs[6], a)
        inp(n.inputs[7], b2)
        return n.outputs[2]

    uvs = node("ShaderNodeSeparateXYZ")
    L.new(node("ShaderNodeTexCoord").outputs["UV"], uvs.inputs[0])

    def attr(k):
        """raireki の頂点ごとの値: 岩石ごとの値（doro・shiro・sabi）は UV の U、ware は V に入れてある（mesh を参照）"""
        return uvs.outputs["Y" if k == "ware" else "X"]

    def noise(scale, detail=4.0, r=0.55, vec=None):
        n = node("ShaderNodeTexNoise")
        n.inputs["Scale"].default_value, n.inputs["Detail"].default_value, n.inputs["Roughness"].default_value = scale, detail, r
        L.new(vec or P, n.inputs["Vector"])
        return n

    tc = node("ShaderNodeTexCoord")
    pa = node("ShaderNodeVectorMath", operation="ADD")
    L.new(tc.outputs["Object"], pa.inputs[0])
    pa.inputs[1].default_value = off
    P = pa.outputs[0]
    hz = node("ShaderNodeSeparateXYZ")
    L.new(tc.outputs["Object"], hz.inputs[0])
    hz = hz.outputs["Z"]
    geo = node("ShaderNodeNewGeometry")
    sz = node("ShaderNodeSeparateXYZ")
    L.new(geo.outputs["Normal"], sz.inputs[0])
    nz = sz.outputs["Z"]
    dk = node("ShaderNodeVectorMath", operation="DOT_PRODUCT")
    L.new(geo.outputs["Normal"], dk.inputs[0])
    dk.inputs[1].default_value = kita
    kn = dk.outputs["Value"]                     # 北を向く度合い（−1〜1）

    # --- 岩の地: 新しい割れ面から、年数とともに風化した色へ（30 年で 6 割。見積もり）---
    g = noise(300.0, 2.0, 0.6).outputs["Fac"]
    fu = math_("MULTIPLY", math_("SUBTRACT", 1.0, attr("ware")), 1.0)
    fu = math_("MAXIMUM", fu, 1.0 - math.exp(-T / 30.0))
    c = mix(fu, new, old)
    c = mix(rng(g, 0.57, 0.63), c, tsubu)                                    # 鉱物の粒
    big = noise(3.5, 3.0, 0.5).outputs["Fac"]
    c = mix(rng(big, 0.35, 0.7, 0.0, 0.5), c, tuple(x * 0.6 for x in old))   # 大きなむら
    pit = noise(30.0, 5.0, 0.55).outputs["Fac"]
    c = mix(rng(pit, 0.46, 0.30, 0.0, 0.5), c, tuple(x * 0.45 for x in old))  # くぼみの汚れ
    if gan == "chert":
        c = mix(attr("doro"), c, DORO)
    if gan == "ao":
        c = mix(attr("shiro"), c, SHIRO)
    if gan == "kurama":
        sabi_t = 1.0 - math.exp(-T / 80.0)                                    # 錆は年とともに濃くなる（見積もり）
        c = mix(math_("MULTIPLY", attr("sabi"), 0.5 + 0.5 * sabi_t), c, SABI)
        c = mix(rng(big, 0.3, 0.75, 0.0, 0.18 * sabi_t), c, SABI)
    # 雨の筋（横を向いた面）
    sk = node("ShaderNodeVectorMath", operation="MULTIPLY")
    L.new(P, sk.inputs[0])
    sk.inputs[1].default_value = (7.0, 7.0, 0.5)
    suji = math_("MULTIPLY", rng(noise(1.0, 3.0, 0.5, sk.outputs[0]).outputs["Fac"], 0.52, 0.66), rng(nz, 0.6, 0.1))
    c = mix(math_("MULTIPLY", suji, 0.6 * (1.0 - math.exp(-T / 50.0))), c, tuple(x * 0.5 for x in old))

    # --- 地衣類: Voronoi の点を着生した所とし、着生した年をセルごとの乱数で決める。群落は一定の速さで広がり、隣の群落とは
    #     セルの境で止まる（痂状地衣どうしは境界で成長が止まる）。日の当たる上・南の面ほど速く育つ ---
    # 日当たり: 上を向くほど、南を向くほど 1。下を向いた面と、踏まれる天端は 0
    hi = math_("ADD", rng(nz, -0.4, 0.6, 0.0, 1.0), math_("MULTIPLY", kn, -0.35))
    hi = math_("MULTIPLY", math_("MINIMUM", hi, 1.0), rng(nz, -0.5, -0.2))
    if fumu:
        hi = math_("MULTIPLY", hi, rng(nz, 0.95, 0.75))

    def gun(scale, vr, ecesis, span, life, seed2, ragged):
        """群落: (覆う 0〜1, 縁 0〜1) を返す。scale は 1 m あたりの着生点の数、vr は半径の伸び（m/年）"""
        q = node("ShaderNodeVectorMath", operation="MULTIPLY_ADD")         # 縁を不ぞろいにする
        nn = noise(1.0 / ragged, 3.0, 0.6)
        L.new(nn.outputs["Color"], q.inputs[0])
        q.inputs[1].default_value = (ragged * 1.2,) * 3
        q2 = node("ShaderNodeVectorMath", operation="ADD")
        L.new(P, q2.inputs[0])
        q2.inputs[1].default_value = Vector((seed2 * 3.1, seed2 * 1.7, seed2 * 0.9))
        L.new(q2.outputs[0], q.inputs[2])
        v = node("ShaderNodeTexVoronoi", feature="F1")
        v.inputs["Scale"].default_value = scale
        L.new(q.outputs[0], v.inputs["Vector"])
        d = math_("DIVIDE", v.outputs["Distance"], scale)                   # 着生点からの距離（m）
        u = node("ShaderNodeSeparateColor")
        L.new(v.outputs["Color"], u.inputs[0])
        age = math_("SUBTRACT", T - ecesis, math_("MULTIPLY", u.outputs[0], span))   # 群落の年齢
        alive = rng(age, life, life - 1.0) if life else 1.0
        # 伸びる速さは群落ごとに違う（同じ場所の測定でも 0.43〜0.87 mm/年のように 2 倍ほど開く）
        r = math_("MULTIPLY", math_("MAXIMUM", age, 0.0), math_("MULTIPLY_ADD", u.outputs[1], 1.1 * vr, 0.45 * vr))
        r = math_("SUBTRACT", r, math_("MULTIPLY", math_("MAXIMUM", math_("SUBTRACT", r, 0.025), 0.0), 0.7))   # 直径 50 mm を過ぎると遅くなる
        r = math_("MULTIPLY", r, hi)
        # 縁は丸くならない: 石の粒や割れ目で伸びる速さが方向ごとに違い、裂片のように出入りする（半径の ±35%）
        lob = noise(1.0 / (ragged * 2.5), 4.0, 0.65).outputs["Fac"]
        r = math_("MULTIPLY", r, math_("MULTIPLY_ADD", lob, 1.4, 0.3))
        e = math_("SUBTRACT", r, d)
        # 痂状地衣は薄い殻なので、薄い所は下の石が透ける。群落ごとの厚さ 0.5〜0.9
        cover = math_("MULTIPLY", math_("MULTIPLY", rng(e, -0.0005, 0.0005), alive), math_("MULTIPLY_ADD", u.outputs[2], 0.4, 0.5))
        fuchi = math_("MULTIPLY", cover, rng(e, 0.0018, 0.0008))
        # 古い大きな群落は、真ん中が枯れてはがれ、輪のようになる
        naka = math_("MULTIPLY", rng(r, 0.02, 0.035), rng(e, 0.012, 0.02))
        cover = math_("MULTIPLY", cover, math_("SUBTRACT", 1.0, math_("MULTIPLY", naka, 0.6)))
        return cover, fuchi, u.outputs[2]

    ka, ka_f, ka_t = gun(14.0, 0.0004, 8.0, 260.0, 460.0, 1, 0.006)
    ka2, ka2_f, _ = gun(45.0, 0.0004, 8.0, 900.0, 460.0, 3, 0.003)           # まばらな若い小さな群落
    ka = math_("MAXIMUM", ka, ka2)
    ka_f = math_("MAXIMUM", ka_f, ka2_f)
    yo, yo_f, _ = gun(6.0, 0.0007, 10.0, 220.0, 150.0, 2, 0.012)
    ar = node("ShaderNodeTexVoronoi", feature="DISTANCE_TO_EDGE")           # 痂状地衣の小さな粒（areole、0.2〜1.8 mm）の網目
    ar.inputs["Scale"].default_value = 900.0
    L.new(P, ar.inputs["Vector"])
    kac = mix(rng(g, 0.4, 0.62), tuple(x * 0.8 for x in CHII_KA), CHII_KA)
    kac = mix(rng(ka_t, 0.72, 0.8), kac, CHII_KI)                            # 4 つに 1 つほどは黄緑のチズゴケのたぐい
    kac = mix(rng(ar.outputs["Distance"], 0.08, 0.0, 0.0, 0.6), kac, tuple(x * 0.4 for x in CHII_KA))
    c = mix(ka, c, kac)
    c = mix(math_("MULTIPLY", ka_f, 0.85), c, (0.03, 0.03, 0.028))           # 痂状地衣の縁の黒い線
    yoc = mix(rng(noise(60.0, 3.0, 0.6).outputs["Fac"], 0.35, 0.65), tuple(x * 0.75 for x in CHII_YO), CHII_YO)
    yoc = mix(math_("MULTIPLY", yo_f, 0.6), yoc, tuple(min(1.0, x * 1.2) for x in CHII_YO))   # 葉状地衣の若い縁は明るい
    c = mix(yo, c, yoc)

    # --- 苔: 水のたまる上の面・北の面・根元に、年数とともに広がる（裸の石が覆われるまで約 20 年。ノルウェー西部）---
    kubo = rng(pit, 0.5, 0.36)                                                 # くぼみ（水がたまる）
    nure = math_("MAXIMUM", math_("MULTIPLY", rng(nz, 0.45, 0.85), math_("MULTIPLY_ADD", kubo, 0.6, 0.15)), math_("MULTIPLY", rng(kn, 0.2, 0.8), 0.7))
    nure = math_("MAXIMUM", nure, rng(hz, 0.07, 0.01))
    if fumu:
        nure = math_("MULTIPLY", nure, rng(nz, 0.95, 0.8))
    f = math_("MULTIPLY", nure, 1.0 - math.exp(-T / 20.0))
    kn_noise = noise(9.0, 6.0, 0.62).outputs["Fac"]
    thr = math_("MULTIPLY_ADD", f, 0.42, 0.30)                                   # 覆う割合 f に合わせたしきい値（ノイズの分布から）
    koke = rng(math_("SUBTRACT", thr, kn_noise), -0.008, 0.008)
    hinata = rng(math_("ADD", nz, math_("MULTIPLY", kn, -0.5)), 0.4, 1.1)       # 日向のハイゴケは黄、日陰は緑
    kc = mix(hinata, (0.032, 0.056, 0.010), (0.075, 0.085, 0.018))
    kc = mix(rng(g, 0.35, 0.65), tuple(x * 0.7 for x in (0.032, 0.056, 0.010)), kc)
    c = mix(koke, c, kc)
    c = mix(math_("MULTIPLY", rng(hz, 0.03, -0.01), 0.7), c, (0.08, 0.06, 0.04))     # 根元の土
    L.new(c, b.inputs["Base Color"])

    # --- 凹凸 ---
    hk = {"yama": 1.0, "kawa": 0.35, "wari": 0.5}[tori] * (0.5 if fumu else 1.0)
    h = math_("MULTIPLY", g, 0.0012 * hk)
    h = math_("MULTIPLY_ADD", pit, 0.006 * hk, h)
    h = math_("MULTIPLY_ADD", math_("MAXIMUM", ka, yo), 0.0006, h)              # 地衣類の盛り上がり
    h = math_("MULTIPLY_ADD", koke, math_("MULTIPLY", noise(400.0, 2.0, 0.7).outputs["Fac"], 0.004), h)    # 苔の毛羽
    bump = node("ShaderNodeBump")
    bump.inputs["Strength"].default_value, bump.inputs["Distance"].default_value = 1.0, 1.0
    L.new(h, bump.inputs["Height"])
    L.new(bump.outputs["Normal"], b.inputs["Normal"])
    r = math_("MAXIMUM", rough, math_("MULTIPLY", math_("MAXIMUM", math_("MAXIMUM", ka, yo), koke), 0.95))
    L.new(r, b.inputs["Roughness"])
    return m


# ---------------------------------------------------------------------------
# オブジェクトにする
# ---------------------------------------------------------------------------
def mesh(name, v, f, mat=None, loc=(0, 0, 0), sharp=35.0, collection=None, attrs=None):
    me = bpy.data.meshes.new(name)
    me.from_pydata([tuple(p) for p in v], [], [tuple(q) for q in f])
    me.validate()
    if attrs:
        # raireki の頂点ごとの値を UV に入れる。U は岩石ごとの値（doro・shiro・sabi のどれか 1 つ。ほかは 0）、V は ware。
        # 名前付きの属性にしないのは、CLI が属性を、名前 1 つにつき場面のすべての三角形の角の分（16 バイトずつ）用意するため
        # （桜の書院で 1 つ 5.4 GB になり、GPU のメモリに収まらなかった）。UV はもともと全部の角の分がある
        u = [a + b2 + c for a, b2, c in zip(attrs["doro"], attrs["shiro"], attrs["sabi"])]
        w = attrs["ware"]
        vi = [0] * len(me.loops)
        me.loops.foreach_get("vertex_index", vi)
        uv = me.uv_layers.new(name="UVMap")
        uv.data.foreach_set("uv", [x for i in vi for x in (u[i], w[i])])
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    if sharp:
        me.set_sharp_from_angle(angle=math.radians(sharp))
    if mat is not None:
        me.materials.append(mat)
    o = bpy.data.objects.new(name, me)
    o.location = loc
    (collection or bpy.context.scene.collection).objects.link(o)
    return o
