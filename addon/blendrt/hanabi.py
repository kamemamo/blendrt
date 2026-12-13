"""花火（段階 58）: 割物（菊・牡丹）の打ち上げ花火の星を、空気の中を飛ばし、燃える光の道筋を置く。

光の色はマテリアルの「花火の色」（hanabi_iro）が、炎色反応の線と帯のスペクトルから決める（シェーダーの wl_hanabi）。
菊の尾（炭の火の粉）は、発光の黒体（約 1,500 ℃）で光らせる。

- 玉の大きさ: 号数ごとの開く高さと開いた直径は、花火の業者・観光の案内の値（3 号 120 m・60 m、5 号 190 m・170 m、
  10 号 330 m・320 m）を、号数で直線に補う。
- 星: 燃える速さ 4.5 mm/s（星の線燃焼速度 3〜6 mm/s。大木ほか 2006）で、外から燃えて小さくなる球とする。燃える時間（号数から
  見積もる）から星の直径が決まり、玉の中の 1 層にすき間なく並ぶとして星の数を決める。燃えている面の広さに比例して光るので、
  光度は (1 − t/T)² で減る。
- 明るさ: 星 1 グラムが出す光の量（cd·s/g）から決める。星の値は見つからず、マグネシウムを多く入れた信号弾の 3,000〜4,300 cd·s/g
  より低いとして、既定を 1,000 cd·s/g とした（見積もり）。
- 飛び方: 玉の中心から外へ打ち出され、空気の抵抗（球の抵抗係数 0.47）と重力で減速する。星は燃えて軽く小さくなる。
  打ち出す速さは、燃え尽きるときに、開いた直径の半分まで届くように決める。
- 露光: exposure 秒の間に星が通った道を、時間の平均の光を出す管にする（1 m あたりの光束 = 4π × 光度 / (速さ × 露光時間)）。
  まわりを照らす光も時間の平均になる。exposure = 0 なら、その瞬間の星を小さな球として置く。
"""

import math
import random

import bpy
from mathutils import Vector

# 花火の色（マテリアルの hanabi_iro の番号）と、明るさ 1 の色（リニアの Rec.709。hanabi.rs の rgb の負の成分を 0 にし、最大を 1 にしたもの）
IRO = {"aka": 1, "midori": 2, "ao": 3, "ki": 4, "daidai": 5, "murasaki": 6}
COLOR = {
    "aka": (1.0, 0.0, 0.0),
    "midori": (0.0, 1.0, 0.0),
    "ao": (0.029, 0.0, 1.0),
    "ki": (1.0, 0.214, 0.0),
    "daidai": (1.0, 0.153, 0.0),
    "murasaki": (0.865, 0.0, 1.0),
}
# 炭の火の粉（菊の尾）と、金属の燃える粒（銀）の黒体の温度（K）
SUMI_K, GIN_K = 1773.0, 3300.0
CD_PER_UNIT = 683.0
# 号数 → (開く高さ m, 開いた直径 m)
GOU = ((3, 120.0, 60.0), (5, 190.0, 170.0), (10, 330.0, 320.0))
BURN_RATE = 0.0045        # 星の燃える速さ（m/s）
STAR_RHO = 1400.0         # 星の密度（kg/m³。見積もり）
AIR_RHO, CD = 1.2, 0.47
G = 9.8
# 光る所の半径（m）: 燃えている星を包む炎の大きさ（見積もり）。光束は変えず、カメラから見える幅だけを決める
FLAME = 0.05
# 明るさの段（マテリアルを分ける）
LEVELS = tuple(2.0 ** (-0.5 * k) for k in range(16))


def gou_size(gou):
    """号数 → (開く高さ, 開いた直径)"""
    for (g0, h0, d0), (g1, h1, d1) in zip(GOU, GOU[1:]):
        if gou <= g1 or g1 == GOU[-1][0]:
            t = (gou - g0) / (g1 - g0)
            return h0 + t * (h1 - h0), d0 + t * (d1 - d0)
    return GOU[-1][1:]


def burn_time(gou):
    """星の燃える時間（秒。見積もり: 小さな星 0.8〜2.4 秒の測定と、大きな玉の外側の星 6.5 秒から、号数で増やす）"""
    return 0.8 + 0.2 * gou


def star(gou):
    """星の (燃える時間 s, 直径 m, 質量 kg)"""
    T = burn_time(gou)
    d = 2.0 * BURN_RATE * T
    return T, d, STAR_RHO * math.pi * d ** 3 / 6.0


def star_count(gou):
    """玉の中の 1 層に並ぶ星の数（玉の直径は 3 cm × 号数、玉の皮と割薬で内側は 0.7 倍とする）"""
    _, d, _ = star(gou)
    r = 0.7 * 0.5 * 0.03 * gou - 0.5 * d
    return max(int(4.0 * math.pi * r * r / (d * d)), 12)


def fly(v0, T, d0, dt=0.01, t_end=None):
    """打ち出す速さ v0 で水平に出た星の、時刻ごとの (t, 外向きの距離, 高さの変化, 速さ)。燃えて直径が減る"""
    t_end = T if t_end is None else t_end
    x, z, vx, vz, t, out = 0.0, 0.0, v0, 0.0, 0.0, []
    while t <= t_end + 1e-9:
        out.append((t, x, z, math.hypot(vx, vz)))
        d = max(d0 * (1.0 - t / T), 0.2 * d0)
        m = STAR_RHO * math.pi * d ** 3 / 6.0
        k = 0.5 * AIR_RHO * CD * math.pi * d * d / 4.0 / m
        v = math.hypot(vx, vz)
        vx += -k * v * vx * dt
        vz += (-k * v * vz - G) * dt
        x += vx * dt
        z += vz * dt
        t += dt
    return out


def launch_speed(gou):
    """燃え尽きるときに、開いた直径の半分まで届く打ち出しの速さ（m/s）"""
    T, d, _ = star(gou)
    R = 0.5 * gou_size(gou)[1]
    lo, hi = 1.0, 2000.0
    for _ in range(50):
        v = 0.5 * (lo + hi)
        if fly(v, T, d, 0.01)[-1][1] < R:
            lo = v
        else:
            hi = v
    return 0.5 * (lo + hi)


def mean_cd(gou, cd_s_per_g=1000.0):
    """星 1 つの、燃えている間の平均の光度（cd）"""
    T, _, m = star(gou)
    return cd_s_per_g * m * 1000.0 / T


def material(name, iro, strength):
    """花火の色のマテリアル（iro は IRO の名前か、"sumi"・"gin"（黒体））"""
    m = bpy.data.materials.new(name)
    if m.node_tree is None:
        m.use_nodes = True
    nt = m.node_tree
    b = next(n for n in nt.nodes if n.type == "BSDF_PRINCIPLED")
    b.inputs["Base Color"].default_value = (0.0, 0.0, 0.0, 1)
    b.inputs["Emission Strength"].default_value = strength
    if iro in IRO:
        b.inputs["Emission Color"].default_value = (*COLOR[iro], 1)
        m.diffuse_color = (*COLOR[iro], 1)
        g = m.bl_system_properties_get(do_create=True)
        g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), "hanabi_iro": IRO[iro]}
    else:
        bb = nt.nodes.new("ShaderNodeBlackbody")
        bb.inputs["Temperature"].default_value = SUMI_K if iro == "sumi" else GIN_K
        nt.links.new(bb.outputs[0], b.inputs["Emission Color"])
    return m


def color_y(iro):
    if iro in COLOR:
        c = COLOR[iro]
        return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    return 1.0      # 黒体の色は明るさがほぼ 1


def sphere_dirs(n, rng):
    """球の上に、ほぼ等しい間隔で n の向き（フィボナッチの並びを少しずらす）"""
    out, ga = [], math.pi * (3.0 - math.sqrt(5.0))
    for i in range(n):
        z = 1.0 - 2.0 * (i + 0.5) / n
        r = math.sqrt(max(1.0 - z * z, 0.0))
        a = ga * i
        v = Vector((r * math.cos(a), r * math.sin(a), z)) + Vector((rng.gauss(0, 0.04), rng.gauss(0, 0.04), rng.gauss(0, 0.04)))
        out.append(v.normalized())
    return out


class Mats:
    """色と明るさの段ごとのマテリアル。lum0 は段 0 の輝度（cd/m²）"""

    def __init__(self, name, lum0):
        self.name, self.lum0, self.mats, self.index = name, lum0, [], {}

    def get(self, iro, lum):
        x = lum / self.lum0
        if x < 0.5 * LEVELS[-1]:
            return None
        lv = min(range(len(LEVELS)), key=lambda i: abs(math.log(LEVELS[i]) - math.log(x)))
        key = (iro, lv)
        if key not in self.index:
            self.index[key] = len(self.mats)
            self.mats.append(material(f"{self.name}_{iro}{lv}", iro, self.lum0 * LEVELS[lv] / (CD_PER_UNIT * color_y(iro))))
        return self.index[key]


def tube(v, f, mi, pts, r, idx, n=6):
    """pts を通る管（区間ごとのマテリアル idx[i]。None の区間は置かない）"""
    for i in range(len(pts) - 1):
        if idx[i] is None:
            continue
        a, b = pts[i], pts[i + 1]
        dv = b - a
        if dv.length < 1e-6:
            continue
        d = dv.normalized()
        e1 = d.cross(Vector((0, 0, 1))).normalized() if abs(d.z) < 0.95 else d.cross(Vector((1, 0, 0))).normalized()
        e2 = d.cross(e1)
        o = len(v)
        for c in (a, b):
            v += [tuple(c + (e1 * math.cos(2 * math.pi * k / n) + e2 * math.sin(2 * math.pi * k / n)) * r) for k in range(n)]
        f += [(o + k, o + (k + 1) % n, o + n + (k + 1) % n, o + n + k) for k in range(n)]
        mi += [idx[i]] * n


def ball(v, f, mi, c, r, idx, n=6):
    """中心 c、半径 r の小さな多面体"""
    o = len(v)
    v.append(tuple(c - Vector((0, 0, r))))
    for j in (1, 2):
        el = math.pi * j / 3 - 0.5 * math.pi
        v += [tuple(c + Vector((r * math.cos(el) * math.cos(2 * math.pi * k / n), r * math.cos(el) * math.sin(2 * math.pi * k / n), r * math.sin(el)))) for k in range(n)]
    v.append(tuple(c + Vector((0, 0, r))))
    f += [(o, o + 1 + (k + 1) % n, o + 1 + k) for k in range(n)]
    f += [(o + 1 + k, o + 1 + (k + 1) % n, o + 1 + n + (k + 1) % n, o + 1 + n + k) for k in range(n)]
    f += [(o + 1 + n + k, o + 1 + n + (k + 1) % n, o + 1 + 2 * n) for k in range(n)]
    mi += [idx] * (3 * n)


def hanabi_utsu(name="Hanabi", center=(0.0, 0.0, 190.0), gou=5, kata="kiku", iro=("aka",), shin=(), t0=0.0, exposure=2.0,
                cd_s_per_g=1000.0, flame=FLAME, seed=0, collection=None):
    """割物を 1 発置く。center は開いた所（玉の中心）。kata は "kiku"（尾を引く）か "botan"（尾なし）。
    iro は親星の色の並び（2 つ以上なら、燃える時間を等分して変わる「変化」）。shin は芯の色の並び（芯ごとに 1 つ。内側ほど小さく開く）。
    t0 は露光を始める時刻（開いてからの秒）、exposure は露光の時間（0 ならその瞬間）。返り値はオブジェクト"""
    rng = random.Random(seed)
    col = collection or bpy.context.scene.collection
    T, d0, _ = star(gou)
    I_mean = mean_cd(gou, cd_s_per_g)
    I0 = 3.0 * I_mean      # (1 − t/T)² の平均は 1/3
    c0 = Vector(center)
    # 段 0 の輝度: 露光ありは、打ち出した直後の 1 m あたりの光束から（管の面は完全拡散: 光束/m = π L × 2π r）
    v_out = launch_speed(gou)
    if exposure > 0.0:
        lum0 = 4.0 * math.pi * I0 / (v_out * exposure) / (math.pi * 2.0 * math.pi * flame)
    else:
        lum0 = 4.0 * math.pi * I0 / (math.pi * 4.0 * math.pi * flame * flame)
    mats = Mats(name, lum0)
    v, f, mi = [], [], []
    # 親星と芯（芯は打ち出しの速さを 0.55・0.35 倍にして、内側に開く）
    layers = [(tuple(iro), 1.0, star_count(gou))] + [((c,), s, max(int(star_count(gou) * s * s), 12)) for c, s in zip(shin, (0.55, 0.35, 0.22))]
    for li, (iros, sv, n) in enumerate(layers):
        path = fly(v_out * sv, T, d0, 0.01, T)
        for dvec in sphere_dirs(n, rng):
            k = rng.uniform(0.97, 1.03)
            h = Vector((dvec.x, dvec.y, 0.0))
            hl = h.length

            def pos(x, z, dvec=dvec, k=k):
                # 打ち出しの向き dvec に x 進み、重力で z 下がる（打ち出しの上下の成分も x に含める）
                return c0 + dvec * x * k + Vector((0, 0, z))

            pts, I, spd, tt = [], [], [], []
            for (t, x, z, s) in path:
                pts.append(pos(x, z))
                I.append(I0 * (1.0 - t / T) ** 2)
                spd.append(s * sv)
                tt.append(t)
            # 色: 変化は燃える時間を等分する。菊は、はじめの 0.25 T は色が出ず、尾（炭の火の粉）だけ
            def iro_at(t):
                if kata == "kiku" and li == 0 and t < 0.25 * T:
                    return None
                j = min(int(len(iros) * t / T), len(iros) - 1)
                return iros[j]

            if exposure > 0.0:
                t1 = t0 + exposure
                seg = []
                for i in range(len(pts) - 1):
                    tm = 0.5 * (tt[i] + tt[i + 1])
                    c = iro_at(tm)
                    if c is None or tm < t0 or tm > t1:
                        seg.append(None)
                        continue
                    lum = 4.0 * math.pi * 0.5 * (I[i] + I[i + 1]) / (max(0.5 * (spd[i] + spd[i + 1]), 0.5) * exposure) / (2.0 * math.pi * math.pi * flame)
                    seg.append(mats.get(c, lum))
                tube(v, f, mi, pts, flame, seg)
                if kata == "kiku" and li == 0:
                    # 菊の尾: 色が出る前（はじめの 0.25 T）は、星から出る炭の火の粉だけが光る。火の粉の光は星の 0.2 倍とする（見積もり）。
                    # 色が出たあとの火の粉は、色の管の中に重なるので置かない
                    seg = []
                    for i in range(len(pts) - 1):
                        tm = 0.5 * (tt[i] + tt[i + 1])
                        if tm < t0 or tm > t1 or iro_at(tm) is not None:
                            seg.append(None)
                            continue
                        lum = 0.2 * 4.0 * math.pi * 0.5 * (I[i] + I[i + 1]) / (max(0.5 * (spd[i] + spd[i + 1]), 0.5) * exposure) / (2.0 * math.pi * math.pi * flame)
                        seg.append(mats.get("sumi", lum))
                    tube(v, f, mi, pts, flame, seg)
            else:
                # その瞬間: 星の球と、菊ならうしろ 0.4 秒の尾
                i = min(int(t0 / 0.01), len(pts) - 1)
                if t0 < T:
                    c = iro_at(t0)
                    if c is not None:
                        lum = I[i] / (math.pi * flame * flame)
                        idx = mats.get(c, lum)
                        if idx is not None:
                            ball(v, f, mi, pts[i], flame, idx)
                    if kata == "kiku" and li == 0:
                        j0 = max(i - 40, 0)
                        seg = []
                        for j in range(j0, i):
                            age = (i - j) * 0.01
                            # 尾の光束は星の 0.2 倍で、0.4 秒の長さに、古いほど暗く（平均 1/2）並ぶ: 1 m あたり 0.2 × 4πI × 2(1 − age/0.4) / (v × 0.4)
                            lum = 0.2 * 4.0 * I[j] * (1.0 - age / 0.4) / (math.pi * max(spd[j], 0.5) * 0.4 * flame)
                            seg.append(mats.get("sumi", lum))
                        tube(v, f, mi, pts[j0:i + 1], flame, seg)
    if not f:
        return None
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    for m in mats.mats:
        me.materials.append(m)
    me.polygons.foreach_set("material_index", mi)
    me.polygons.foreach_set("use_smooth", [True] * len(f))
    me.update()
    ob = bpy.data.objects.new(name, me)
    col.objects.link(ob)
    ob["blendrt_hanabi_stars"] = sum(n for _, _, n in layers)
    ob["blendrt_hanabi_cd"] = I_mean
    ob["blendrt_hanabi_v0"] = v_out
    return ob


# ---- 段階 68: 花火の光源（玉の打ち上げと星の光は、レンダラーが描く時刻とシャッターから求める。src/hanabi.rs） ----

# 色の番号（src/hanabi.rs の色の番号）: 炎色反応の 6 色と、金（炭の火の粉）・銀（金属の燃える粒）
CODE = {"aka": 0, "midori": 1, "ao": 2, "ki": 3, "daidai": 4, "murasaki": 5, "kin": 6, "gin": 7}
EYE = 0.1                 # 目が光を足し合わせる時間（s。初期の視覚野がおよそ 100 ms の光を足し合わせるという値から。花火の光跡では測られていない見積もり）
SHELL_RHO = 786.0         # 玉の密度（kg/m³。三尺玉 約 90 cm・約 300 kg から）


def shell_rise(gou):
    """筒を出る速さ（m/s）と、頂点（開く所）までの時間（s）。src/hanabi.rs の muzzle_speed・shell_apex と同じ計算"""
    d = 0.03 * gou
    m = SHELL_RHO * math.pi * d ** 3 / 6.0
    k = 0.5 * AIR_RHO * CD * math.pi * d * d / 4.0 / m
    h_want = gou_size(gou)[0]

    def apex(v0):
        z, v, t, h = 0.0, v0, 0.0, 0.001
        while v > 0.0:
            v -= (9.81 + k * v * v) * h
            z += v * h
            t += h
        return z, t

    lo, hi = 1.0, 1000.0
    for _ in range(40):
        v = 0.5 * (lo + hi)
        if apex(v)[0] < h_want:
            lo = v
        else:
            hi = v
    return v, apex(v)[1]


def hanabi_light(name="Hanabi", tsutsu=(0.0, 0.0, 0.0), gou=5, kata="kiku", iro=("aka",), shin=(), launch=0.0, exposure=0.0,
                 kyokudo=None, cd_s_per_g=1000.0, flame=FLAME, seed=0, eye=0.0, collection=None):
    """花火の玉を 1 発、光源として置く（段階 68）。tsutsu は筒の口（ライトの位置。ライトのローカル +Z へ打ち上げる）、
    launch は打ち上げる時刻（s。シーンの時刻 = フレーム / fps と同じ時計）、exposure はカメラのシャッターが開いている時間（s。
    0 なら 1 フレームの半分）。eye が正なら、カメラの露光の代わりに、目で見た花火にする（今から τ 秒前の光を exp(−τ/eye) の重みで足す
    残像。露光は使わない。EYE が目安）。kyokudo は昇り曲導の色（None でなし、"kin"・"gin" など）。返り値はオブジェクト"""
    col = collection or bpy.context.scene.collection
    la = bpy.data.lights.new(name, "POINT")
    la.energy = 0.0
    g = la.bl_system_properties_get(do_create=True)
    g["blendrt"] = {
        "use_hanabi": 1,
        "hanabi_gou": float(gou),
        "hanabi_kiku": int(kata == "kiku"),
        "hanabi_iro_list": [CODE[c] for c in iro],
        # 芯の色の並び（空の配列は置けないので 1 つは入れ、数は hanabi_n_shin で渡す）
        "hanabi_shin": [CODE[c] for c in shin] or [0],
        "hanabi_n_shin": len(shin),
        "hanabi_launch": float(launch),
        "hanabi_exposure": float(exposure),
        "hanabi_efficacy": float(cd_s_per_g),
        "hanabi_flame": float(flame),
        "hanabi_kyokudo": CODE[kyokudo] if kyokudo else -1,
        "hanabi_seed": int(seed),
        "hanabi_eye": float(eye),
    }
    ob = bpy.data.objects.new(name, la)
    ob.location = tsutsu
    col.objects.link(ob)
    return ob
