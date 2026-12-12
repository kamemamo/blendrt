"""蛍（段階 56）: ゲンジボタルの光る腹の先（発光器）を、光る小さな楕円体として置く。

光の色はマテリアルの「蛍の光」（use_hotaru）が、ルシフェラーゼの発光スペクトルから決める（シェーダーの wl_hotaru）。
明るさは、1 回の明滅で出る光子の数から決める。光子の数は、1 回に 10¹⁰〜10¹¹ 個という見積もり（Silver 2026。それまでの教科書の
10¹³〜10¹⁴ 個は多すぎるとした）の間の、3×10¹⁰ 個を既定にする。

- 明滅: 1 周期（西日本の 2 秒型・東日本の 4 秒型）のうち、はじめの on 秒だけ、山の形（1 − cos）に光る。明滅の形と光っている時間の
  割合は見積もり。光っている間の光子の数の時間の積分が、1 回の光子の数になる。
- 一瞬（exposure = 0）: 蛍ごとに明滅の位相をばらばらにし、その瞬間の明るさで光らせる。消えている蛍は置かない。
- 長い露光（exposure > 0 秒）: 蛍は露光の間に飛び、カメラは光の軌跡を写す。写る絵は時間の平均なので、軌跡を、通った所ごとの
  時間の平均の光を出す細い管にする（1 m あたりの光束 = その時刻の光束 / (速さ × 露光時間)。管の面は完全拡散）。
  まわりを照らす光も同じ時間の平均になるので、ほかの物はそのまま（止まった物は平均しても同じ）でよい。
"""

import math
import random

import bpy
from mathutils import Vector, noise

# 蛍の光のスペクトルの 1 光子/秒あたりの光束（lm）。scene.rs の hotaru_spec を等色関数で積分した値（発光効率 477 lm/W、
# 光子の平均のエネルギー 3.40×10⁻¹⁹ J）
LM_PER_PHOTON_S = 1.624e-16
# 明るさ 1 の蛍の光の色（リニアの Rec.709 は (1.223, 1.048, −0.137)。青の負の値を 0 にし、最大を 1 にしたもの）と、その輝度
COLOR = (1.0, 0.857, 0.0)
COLOR_Y = 0.2126 * COLOR[0] + 0.7152 * COLOR[1]
# シーンの値の 1 は 683 cd/m²（scene.rs の LUMINOUS_EFFICACY）
CD_PER_UNIT = 683.0
# 発光器の楕円体の半軸（m）。ゲンジボタルの雄の腹の先の 2 節（体長 15 mm ほど）の見積もり
LANTERN = (0.0016, 0.0014, 0.0009)
# 明るさの段（マテリアルを分ける）
LEVELS = (1.0, 0.7, 0.48, 0.32, 0.2, 0.12, 0.06)


def flash(t, period=2.0, on=1.0):
    """時刻 t（秒）の明るさ（山の高さ 1）"""
    x = t % period
    return 0.5 * (1.0 - math.cos(2.0 * math.pi * x / on)) if x < on else 0.0


def peak_lm(photons=3e10, on=1.0):
    """明滅の山の光束（lm）。山の形の積分は on / 2 なので、山の光子の数は 2 N / on 個/秒"""
    return LM_PER_PHOTON_S * 2.0 * photons / on


def lantern(p, h, n=8):
    """発光器: 中心 p、向き h（ラジアン）の楕円体を、面の少ない多面体にした頂点と面"""
    ex, ey = Vector((math.cos(h), math.sin(h), 0)), Vector((-math.sin(h), math.cos(h), 0))
    a, b, c = LANTERN
    v = [tuple(Vector(p) - Vector((0, 0, c)))]
    for i in (1, 2, 3):
        el = math.pi * i / 4 - 0.5 * math.pi
        v += [tuple(Vector(p) + ex * a * math.cos(el) * math.cos(2 * math.pi * k / n) + ey * b * math.cos(el) * math.sin(2 * math.pi * k / n) + Vector((0, 0, c * math.sin(el))))
              for k in range(n)]
    v.append(tuple(Vector(p) + Vector((0, 0, c))))
    f = [(0, 1 + (k + 1) % n, 1 + k) for k in range(n)]
    f += [(1 + j * n + k, 1 + j * n + (k + 1) % n, 1 + (j + 1) * n + (k + 1) % n, 1 + (j + 1) * n + k) for j in range(2) for k in range(n)]
    f += [(1 + 2 * n + k, 1 + 2 * n + (k + 1) % n, 1 + 3 * n) for k in range(n)]
    return v, f


def lantern_area():
    """多面体にした発光器の表面積（光る面の輝度を、この面積から決める）"""
    v, f = lantern((0, 0, 0), 0.0)
    area = 0.0
    for q in f:
        P = [Vector(v[i]) for i in q]
        for k in range(1, len(P) - 1):
            area += 0.5 * (P[k] - P[0]).cross(P[k + 1] - P[0]).length
    return area


def level_of(x):
    """明るさ x（0〜1）に一番近い段の番号（なければ None）"""
    if x < 0.5 * LEVELS[-1]:
        return None
    return min(range(len(LEVELS)), key=lambda i: abs(math.log(LEVELS[i]) - math.log(x)))


def hotaru_material(name, strength):
    """蛍の光のマテリアル（強さは発光の Strength。色は蛍の光の色）"""
    m = bpy.data.materials.new(name)
    if m.node_tree is None:
        m.use_nodes = True
    b = next(n for n in m.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    b.inputs["Base Color"].default_value = (0.75, 0.72, 0.45, 1)
    b.inputs["Roughness"].default_value = 0.6
    b.inputs["Emission Color"].default_value = (*COLOR, 1)
    b.inputs["Emission Strength"].default_value = strength
    m.diffuse_color = (*COLOR, 1)
    g = m.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), "use_hotaru": True}
    return m


def materials(name, lum):
    """明るさの段ごとのマテリアル。lum は段 1 のときの輝度（cd/m²）"""
    return [hotaru_material(f"{name}{i}", lum * x / (CD_PER_UNIT * COLOR_Y)) for i, x in enumerate(LEVELS)]


def tobu(rng, p, speed, T, dt, s):
    """p から、向きを変えながら、ゆるく上下に波打って飛ぶ道筋（dt ごとの点）。高さは、ならすとあまり変えない"""
    pts, q, h = [], Vector(p), rng.uniform(0, 2 * math.pi)
    for i in range(int(T / dt) + 1):
        t = i * dt
        h += 3.0 * noise.noise((s, 0.45 * t, 0.0)) * dt
        vz = 0.8 * noise.noise((0.0, s, 0.9 * t))
        pts.append(q.copy())
        q += Vector((math.cos(h), math.sin(h), vz)).normalized() * speed * dt
    return pts


def hotaru_tobasu(name="Hotaru", points=(), photons=3e10, period=2.0, on=1.0, exposure=0.0, speed=0.3, seed=0, collection=None):
    """蛍を飛ばす。points は蛍の（はじめの）位置の並び。返り値は蛍をまとめたオブジェクト（光っている蛍がなければ None）"""
    rng = random.Random(seed)
    col = collection or bpy.context.scene.collection
    v, f, mi = [], [], []
    lum_peak = peak_lm(photons, on) / (math.pi * lantern_area())      # 完全拡散の面: 光束 = π × 輝度 × 面積
    if exposure <= 0.0:
        mats = materials(name, lum_peak)
        for p in points:
            lv = level_of(flash(rng.uniform(0, period), period, on))
            if lv is None:
                continue
            vv, ff = lantern(p, rng.uniform(0, 2 * math.pi))
            o = len(v)
            v += vv
            f += [tuple(i + o for i in q) for q in ff]
            mi += [lv] * len(ff)
    else:
        # 軌跡の管: 半径は発光器の幅の半分。1 m あたりの光束を、管の面（2π r × 1 m）の完全拡散の輝度にする
        r, n, dt = 0.5 * (LANTERN[0] + LANTERN[1]), 6, 0.02
        lum_peak = peak_lm(photons, on) / (speed * exposure) / (math.pi * 2.0 * math.pi * r)
        mats = materials(name, lum_peak)
        for p in points:
            t0, s = rng.uniform(0, period), rng.uniform(0, 100)
            pts = tobu(rng, p, speed, exposure, dt, s)
            for i in range(len(pts) - 1):
                lv = level_of(flash(t0 + (i + 0.5) * dt, period, on))
                if lv is None:
                    continue
                a, b = pts[i], pts[i + 1]
                d = (b - a).normalized()
                e1 = d.cross(Vector((0, 0, 1))).normalized() if abs(d.z) < 0.95 else d.cross(Vector((1, 0, 0))).normalized()
                e2 = d.cross(e1)
                o = len(v)
                for c in (a, b):
                    v += [tuple(c + (e1 * math.cos(2 * math.pi * k / n) + e2 * math.sin(2 * math.pi * k / n)) * r) for k in range(n)]
                f += [(o + k, o + (k + 1) % n, o + n + (k + 1) % n, o + n + k) for k in range(n)]
                mi += [lv] * n
    if not f:
        return None
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    for m in mats:
        me.materials.append(m)
    me.polygons.foreach_set("material_index", mi)
    me.polygons.foreach_set("use_smooth", [True] * len(f))
    me.update()
    ob = bpy.data.objects.new(name, me)
    col.objects.link(ob)
    ob["blendrt_hotaru"] = len(points)
    ob["blendrt_hotaru_cd_m2"] = lum_peak
    return ob
