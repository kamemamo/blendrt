# 段階 111 の場面: 和ろうそくの灯だけで、こけしを撮る（プラナー型 50mm F0.7）。映画『バリー・リンドン』のロウソクの場面にならい、
# ほかの光は一切置かない。こけしの顔と胴の模様は、筆の線を numpy で描いた絵を貼る。
# 使い方: Blender --background --factory-startup --python scenes/make_rosoku_scene.py -- <出力.blend> [レンズの番号 9] [F 値 0.7] [横の画素 1536] [配置 a|b|c|d|e|f|k]
#   配置: a 燭台を囲む 3 人, b 一人と二本の灯, c 斜めの列, d 二人の差し向かい,
#   e 手前の灯・鳴子のこけし・奥の灯, f 同じで 3 人, k 形の見本
#   レンズの番号は src/lens.rs の PRESETS と同じ（0 = 薄いレンズ, 1 = ダブルガウス F2, 9 = プラナー型 F0.7）
import math
import os
import random
import sys

import bpy
import numpy as np
from mathutils import Vector

args = sys.argv[sys.argv.index("--") + 1:]
out = os.path.abspath(args[0])
lens = int(args[1]) if len(args) > 1 else 9
fno = float(args[2]) if len(args) > 2 else 0.7
rx = int(args[3]) if len(args) > 3 else 1536
haichi = args[4] if len(args) > 4 else "b"

bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.cycles.samples = 1024
s.cycles.max_bounces = 8
s.cycles.sample_clamp_direct = s.cycles.sample_clamp_indirect = 0.0
w = bpy.data.worlds.new("W")
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0, 0, 0, 1)
s.world = w


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def mat(name, color=(0.8, 0.8, 0.8), rough=0.5, image=None, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    for k, v in kw.items():
        b.inputs[k.replace("_", " ")].default_value = v
    if image is not None:
        t = m.node_tree.nodes.new("ShaderNodeTexImage")
        t.image = image
        m.node_tree.links.new(t.outputs["Color"], b.inputs["Base Color"])
    return m


def spin(name, m, prof, loc, n=96, vs=None, rot=0.0):
    """断面 (半径, 高さ) を軸のまわりに回す。vs を渡すと、正面（-Y）が u = 0.5 の UV を付ける"""
    P = len(prof)
    # 継ぎ目（u = 0）は後ろ。k と一緒に u が増え、正面から見て左から右へ進む
    v = [(r * math.sin(2 * math.pi * (k / n - 0.5)), -r * math.cos(2 * math.pi * (k / n - 0.5)), z) for r, z in prof for k in range(n)]
    f = [(i * n + k, i * n + (k + 1) % n, (i + 1) * n + (k + 1) % n, (i + 1) * n + k) for i in range(P - 1) for k in range(n)]
    f += [tuple(range(n))[::-1], tuple((P - 1) * n + k for k in range(n))]
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    me.materials.append(m)
    if vs is not None:
        uv = me.uv_layers.new(name="UV")
        for i in range(P - 1):
            for k in range(n):
                li = me.polygons[i * n + k].loop_start
                for j, (a, b) in enumerate(((k, i), (k + 1, i), (k + 1, i + 1), (k, i + 1))):
                    uv.data[li + j].uv = (a / n, vs[b])
    for q in me.polygons:
        q.use_smooth = len(q.vertices) == 4
    me.set_sharp_from_angle(angle=math.radians(40.0))
    o = bpy.data.objects.new(name, me)
    o.location, o.rotation_euler = loc, (0, 0, rot)
    s.collection.objects.link(o)
    return o


# ---- こけしの絵 ----
KURO, AKA, MIDORI, KI = (24, 20, 20), (178, 34, 28), (46, 92, 52), (206, 158, 52)


class Kami:
    """横 x（度か mm）・縦 y を決めて筆の線を引く紙。色は sRGB の 0〜255"""

    def __init__(self, x0, x1, y0, y1, W, H, base, seed):
        self.b, self.W, self.H = (x0, x1, y0, y1), W, H
        r = np.random.default_rng(seed)
        # ミズキの木地: 縦の細い木目
        g = np.interp(np.arange(W), np.linspace(0, W, 220), r.normal(size=220))
        self.a = np.array(base, float)[None, None] * (1 + 0.02 * g)[None, :, None] * np.ones((H, 1, 1))

    def fude(self, pts, wid, col, a=1.0):
        """点の並びを通る筆の線。wid は点ごとの太さ（半分）。端は細く抜ける"""
        x0, x1, y0, y1 = self.b
        k = self.W / (x1 - x0)
        p = np.array(pts, float)
        t = np.linspace(0, 1, 40)
        n = len(p) - 1
        q = sum(math.comb(n, i) * ((1 - t) ** (n - i) * t**i)[:, None] * p[i] for i in range(n + 1))   # ベジエ曲線
        r = np.interp(t, np.linspace(0, 1, len(wid)), wid)
        m = max(wid) + 2 / k
        i0, i1 = (int(np.clip((v - x0) * k, 0, self.W)) for v in (q[:, 0].min() - m, q[:, 0].max() + m))
        ky = self.H / (y1 - y0)
        j0, j1 = (int(np.clip((v - y0) * ky, 0, self.H)) for v in (q[:, 1].min() - m, q[:, 1].max() + m))
        if i1 <= i0 or j1 <= j0:
            return
        X, Y = np.meshgrid(x0 + (np.arange(i0, i1) + 0.5) / k, y0 + (np.arange(j0, j1) + 0.5) / ky)
        d = np.min([np.hypot(X - c[0], Y - c[1]) - ri for c, ri in zip(q, r)], axis=0)
        al = (np.clip(0.5 - d * k / 1.5, 0, 1) * a)[..., None]
        self.a[j0:j1, i0:i1] = self.a[j0:j1, i0:i1] * (1 - al) + np.array(col, float) * al

    def obi(self, y, h, col, a=1.0):
        """ろくろ線（帯）"""
        Y = self.b[2] + (np.arange(self.H) + 0.5) * (self.b[3] - self.b[2]) / self.H
        al = (np.clip((h / 2 - np.abs(Y - y)) * self.H / (self.b[3] - self.b[2]) + 0.5, 0, 1) * a)[:, None, None]
        self.a = self.a * (1 - al) + np.array(col, float) * al

    def image(self, name):
        im = bpy.data.images.new(name, self.W, self.H)
        im.pixels.foreach_set(np.concatenate([self.a / 255, np.ones((self.H, self.W, 1))], 2).clip(0, 1).astype(np.float32).ravel())
        im.pack()
        return im


def kao(kata, seed):
    """頭の絵（横は正面からの角度、縦は仰角。度）。鳴子: 前髪と鬢・水引、遠刈田: 放射の赤い手絡、土湯: 頭の上の蛇の目"""
    k = Kami(-180, 180, -90, 90, 3072, 1536, (232, 200, 158), seed)
    e = {"naruko": 21, "togatta": 20, "tsuchiyu": 23}[kata]       # 目の間
    for sx in (-1, 1):
        k.fude([(sx * (e + 12), 21), (sx * e, 28), (sx * (e - 11), 20)], [0.3, 0.9, 0.4], KURO)                 # 眉
        k.fude([(sx * (e + 11), 4), (sx * e, 13), (sx * (e - 11), 5)], [0.3, 1.0, 0.4], KURO)                    # 上のまぶた
        if kata != "togatta":
            k.fude([(sx * (e + 7), 3.6), (sx * e, 1.4), (sx * (e - 7), 3.6)], [0.15, 0.35, 0.15], KURO, 0.8)      # 下のまぶた
        k.fude([(sx * (e - 1), 7.2), (sx * (e - 1), 4.8)], [1.7, 1.5], KURO)                                     # 瞳
        k.fude([(sx * 3.0, 12), (sx * 1.6, -2), (sx * 5.0, -8), (sx * 1.0, -9)], [0.15, 0.4, 0.55, 0.3], KURO)    # 鼻
        for i in range(8):                                                                                       # 鬢
            a = 52 + i * 5.0
            k.fude([(sx * a, 38 - i), (sx * (a + 3), 16), (sx * (a - 5 + i * 0.5), -10 - 2.2 * i)], [2.4, 3.2, 0.4], KURO)
    k.fude([(-4.6, -20), (0, -21.8), (4.6, -20)], [0.3, 1.0, 0.3], AKA)                                          # 口
    if kata == "tsuchiyu":
        for y, h, c in ((84, 14, KURO), (73, 2.5, KURO), (68, 1.6, KURO), (64, 1.0, AKA)):                       # 蛇の目
            k.obi(y, h, c)
        for i in range(-4, 5):
            k.fude([(i * 6, 62), (i * 5, 52), (i * 4, 42)], [3.2, 2.6, 0.5], KURO)
    elif kata == "togatta":
        for i in range(-9, 10):                                                                                  # 手絡: 頭の頂きから放射に
            a = i * 17
            k.fude([(a, 82), (a * 1.02, 62), (a * 1.06, 38 + 3 * abs(math.sin(i)))], [3.5, 3.0, 0.6], AKA)
        for i in range(-3, 4):
            k.fude([(i * 5, 60), (i * 4, 50), (i * 3, 41)], [3.0, 2.4, 0.4], KURO)
    else:
        for i in range(-6, 7):                                                                                   # 前髪
            k.fude([(i * 5.5, 84), (i * 4.2, 64), (i * 3.0, 43 + abs(i) * 1.8)], [4.5, 3.4, 0.5], KURO)
        for sx in (-1, 1):
            for i in range(4):                                                                                   # 水引
                k.fude([(sx * (30 + 13 * i), 74 - 3 * i), (sx * (40 + 12 * i), 64 - 4 * i), (sx * (36 + 12 * i), 50 - 3 * i)], [0.6, 2.0, 0.4], AKA)
        k.obi(88, 8, KURO)
    return k.image("Kao%d" % seed)


def kiku(k, cx, cy, r, col, n=11):
    """重ね菊: 下の芯から扇に開く花びら"""
    for i in range(n):
        a = math.radians(-12 + 204 * i / (n - 1))
        c, sn = math.cos(a), math.sin(a)
        l = r * (0.82 + 0.18 * abs(sn))
        k.fude([(cx + 0.18 * r * c, cy + 0.12 * r * sn), (cx + 0.7 * l * c, cy + 0.5 * l * sn + 0.12 * r), (cx + l * c, cy + l * sn * 0.85)], [0.02 * r, 0.10 * r, 0.075 * r], col)
    k.fude([(cx - 0.16 * r, cy - 0.02 * r), (cx, cy + 0.12 * r), (cx + 0.16 * r, cy - 0.02 * r)], [0.05 * r, 0.08 * r, 0.05 * r], KI)


# 形（mm）: 胴の断面 (半径, 高さ)、頭の半径（横・縦）と中心の高さ
KATA = {
    # 鳴子: 肩の張った太い胴。裾と肩の間がわずかに締まる
    "naruko": ([(34, 0), (35.5, 1.5), (35.5, 6), (33.5, 25), (31.5, 60), (31.5, 85), (33.5, 118), (35.5, 134), (35.5, 138), (34, 141.5), (28, 145.5), (20, 148), (17, 150), (16.5, 156)], 42, 41, 190),
    # 遠刈田: 細くまっすぐな胴に大きな頭
    "togatta": ([(25, 0), (26, 1.5), (25.5, 8), (23.5, 60), (23, 110), (23.5, 140), (22.5, 147), (18, 153), (12, 156), (11, 162)], 38, 41, 198),
    # 土湯: もっと細い胴に小さな頭
    "tsuchiyu": ([(21.5, 0), (22.5, 1.5), (22, 8), (18.5, 70), (17.5, 120), (18.5, 158), (17, 164), (11, 168), (9.5, 174)], 29, 31, 201),
}


def dou(kata, seed, H, R):
    """胴の絵（横は周の長さ、縦は高さ。mm）"""
    c = math.pi * R
    k = Kami(-c, c, 0, H, 2048, int(2048 * H / (2 * c)), (230, 196, 152), seed)
    if kata == "tsuchiyu":      # ろくろ線だけの胴
        y, r = 5.0, random.Random(seed)
        while y < H - 12:
            h, col = r.choice(((5.5, AKA), (1.3, KURO), (1.3, AKA), (3.5, MIDORI), (1.0, KI), (7, None), (2.2, None)))
            if col:
                k.obi(y + h / 2, h, col, 0.93)
            y += h + 1.3
        return k.image("Dou%d" % seed)
    T = 141 if kata == "naruko" else 148
    for y, h, col in ((4, 5, AKA), (9, 1.2, MIDORI), (12, 1.2, AKA), (T - 4, 5, AKA), (T - 9.5, 1.4, MIDORI), (T - 12.5, 1.4, AKA)):
        k.obi(y, h, col, 0.92)
    if kata == "naruko":
        for i in range(3):
            y = 27 + i * 33
            kiku(k, 0, y, 24 - 2 * i, AKA)
            for sx in (-1, 1):
                kiku(k, sx * 58, y + 8, 18, AKA)
                for j in range(3):
                    k.fude([(sx * 23, y), (sx * (30 + 2 * j), y + 7 * j - 2), (sx * (37 + j), y + 9 * j - 3)], [0.3, 2.0, 0.3], MIDORI)
    else:
        for i in range(5):
            kiku(k, 0, 25 + i * 21, 19, AKA, 9)
        for sx in (-1, 1):
            for i in range(9):
                k.fude([(sx * 24, 22 + i * 12), (sx * 31, 28 + i * 12), (sx * 35, 24 + i * 12)], [0.3, 1.7, 0.3], MIDORI)
    return k.image("Dou%d" % seed)


def kokeshi(x, y, h, rot, seed, kata="naruko"):
    """こけし（高さ h、m）。rot は度（正で、向かって右を向く）"""
    pr, rx_, rz_, zc = KATA[kata]
    k = h / (zc + rz_)
    H, R, rot = pr[-1][1], max(r for r, _ in pr), math.radians(rot)
    kd = mat("Dou", rough=0.34, image=dou(kata, seed, H, R), Coat_Weight=0.3, Coat_Roughness=0.15)
    kk = mat("Kao", rough=0.34, image=kao(kata, seed), Coat_Weight=0.3, Coat_Roughness=0.15)
    # 断面を細かく割って、なめらかにつなぐ
    z = np.array([b for _, b in pr], float)
    zz = np.unique(np.concatenate([np.linspace(a, b, 5) for a, b in zip(z[:-1], z[1:])]))
    rr = np.interp(zz, z, [a for a, _ in pr])
    for _ in range(2):
        rr[1:-1] = 0.25 * rr[:-2] + 0.5 * rr[1:-1] + 0.25 * rr[2:]
    spin("Dou", kd, [(a * k, b * k) for a, b in zip(rr, zz)], (x, y, 0), vs=list(zz / H), rot=rot)
    E = np.linspace(-80, 89, 60)
    spin("Atama", kk, [(rx_ * k * math.cos(math.radians(e)) ** 0.92, (zc + rz_ * math.sin(math.radians(e))) * k) for e in E], (x, y, 0), vs=[(e + 90) / 180 for e in E], rot=rot)
    return Vector((x + rx_ * k * math.sin(rot) * 0.9, y - rx_ * k * math.cos(rot) * 0.9, zc * k))      # 顔の位置


# ---- ろうそく ----
LM = 683.0
tetsu = mat("Tetsu", (0.030, 0.026, 0.024), 0.42, Metallic=0.7)
rou = mat("Rou", (0.86, 0.80, 0.66), 0.45, Subsurface_Weight=1.0, Subsurface_Radius=(1.0, 0.6, 0.35), Subsurface_Scale=0.006)
shin = mat("Toshin", (0.02, 0.016, 0.014), 0.9)
rnd = random.Random(7)


def rosoku(x, y, z0, L=0.12):
    """高さ z0 の皿に、長さ L の碇型の和ろうそくを立てる"""
    p = (x, y, 0)
    if z0 > 0.02:
        spin("Dai", tetsu, [(0.045, 0), (0.045, 0.005), (0.038, 0.009), (0.012, 0.016), (0.005, 0.03), (0.0045, z0 - 0.006), (0.009, z0 - 0.002)], p, 64)
    spin("Sara", tetsu, [(0.009, z0 - 0.002), (0.030, z0), (0.038, z0 + 0.006), (0.0365, z0 + 0.007), (0.029, z0 + 0.0025), (0.003, z0 + 0.002)], p, 64)
    z1 = z0 + 0.003 + L
    spin("Rosoku", rou, [(0.0080, z0 + 0.003), (0.0086, z0 + 0.3 * L), (0.0102, z0 + 0.7 * L), (0.0120, z1 - 0.010), (0.0123, z1 - 0.004), (0.0113, z1), (0.0050, z1 - 0.002)], p, 64)
    spin("Shin", shin, [(0.0026, z1 - 0.004), (0.0026, z1 + 0.008), (0.0015, z1 + 0.012)], p, 24)
    l = bpy.data.lights.new("Honoo", "POINT")
    l.energy, l.color, l.shadow_soft_size = 4 * math.pi * 1.1 / LM, (1.0, 0.68, 0.35), 0.01
    blendrt(l, use_flame=True, flame_height=0.045 * rnd.uniform(0.92, 1.08), flame_width=0.012, flame_candela=1.1, flame_temperature=1900.0,
            use_flicker=True, flame_flicker=0.12, flame_draught=0.10)
    o = bpy.data.objects.new("Honoo", l)
    o.location = (x, y, z1 + 0.006)
    s.collection.objects.link(o)


def ita(name, m, pts):
    me = bpy.data.meshes.new(name)
    me.from_pydata(pts, [], [(0, 1, 2, 3)])
    me.materials.append(m)
    o = bpy.data.objects.new(name, me)
    s.collection.objects.link(o)


def shokudai3(x, y, z0, rot=0.0, w=0.055):
    """三本立ての燭台: 真ん中が高い"""
    for i, dz in ((-1, 0.0), (0, 0.045), (1, 0.0)):
        rosoku(x + i * w * math.cos(rot), y + i * w * math.sin(rot), z0 + dz, 0.10)


def byobu(y, x0, n, bright=0.95):
    """金屏風: 1 枚 55 cm を n 枚、ジグザグに立てる"""
    kin = mat("Kin", (0.95 * bright, 0.62 * bright, 0.22 * bright), 0.42, Metallic=1.0)
    for i in range(n):
        a, b = x0 + 0.55 * i, x0 + 0.55 * (i + 1)
        c, d = (y + 0.25, y) if i % 2 else (y, y + 0.25)
        ita("Byobu", kin, [(a, c, -0.3), (b, d, -0.3), (b, d, 1.5), (a, c, 1.5)])


# 黒漆の台
ita("Dai", mat("Urushi", (0.012, 0.008, 0.007), 0.14, IOR=1.54), [(-1.8, -1.0, 0), (1.8, -1.0, 0), (1.8, 2.4, 0), (-1.8, 2.4, 0)])
yoru = mat("Kabe", (0.05, 0.035, 0.028), 0.9)
ita("Kabe", yoru, [(-4, 4.5, -0.5), (4, 4.5, -0.5), (4, 4.5, 3), (-4, 4.5, 3)])
cam_at, cam_aim = (0.0, -1.35, 0.23), (0.0, 0.0, 0.145)
if haichi == "a":
    # 燭台を囲む 3 人: 右の子にピント、左の子は横顔ぎみに灯を見る。奥にもう 1 人
    face = kokeshi(0.115, 0.0, 0.245, -24, 1, "naruko")
    kokeshi(-0.185, 0.10, 0.235, 38, 2, "togatta")
    kokeshi(-0.005, 0.42, 0.24, 4, 3, "tsuchiyu")
    shokudai3(-0.045, 0.06, 0.05)
    for p in ((-0.42, 0.95, 0.16), (-0.34, 1.02, 0.21), (0.30, 1.05, 0.20), (0.38, 0.98, 0.15), (0.05, 1.5, 0.24), (0.62, 1.7, 0.2), (-0.75, 1.75, 0.22)):
        rosoku(*p)
    soto = ((-0.12, -0.52, 0.02), (-0.20, -0.50, 0.04))
    byobu(3.0, -1.65, 6)
elif haichi in "ef":
    # 手前の灯・鳴子のこけし・奥の灯: ピントは真ん中のこけしだけ。手前の灯が顔を下から照らし、奥の灯は丸くぼける
    cam_at, cam_aim = (0.0, -1.35, 0.25), (0.0, 0.0, 0.140)
    if haichi == "e":
        face = kokeshi(0.03, 0.0, 0.265, -8, 1)
    else:
        face = kokeshi(0.020, 0.0, 0.255, -8, 1)
        kokeshi(-0.165, 0.17, 0.235, 16, 2)
        kokeshi(0.215, 0.21, 0.240, -18, 3)
    # 手前（高さは顔にかからないように低く）
    for p in ((-0.185, -0.42, 0.018, 0.075), (-0.105, -0.50, 0.012, 0.060), (0.150, -0.46, 0.015, 0.065), (0.215, -0.36, 0.020, 0.085)):
        rosoku(*p)
    # 奥: 3 段の奥行きに散らす
    for p in ((-0.33, 0.70, 0.13), (0.38, 0.75, 0.15), (-0.13, 0.95, 0.20), (0.17, 1.05, 0.22), (-0.50, 1.20, 0.21), (0.60, 1.30, 0.20),
              (-0.28, 1.55, 0.27), (0.02, 1.70, 0.16), (0.36, 1.65, 0.29), (-0.80, 1.80, 0.17), (0.88, 1.95, 0.24)):
        rosoku(*p)
    soto = ()
    byobu(3.0, -1.65, 6, 0.8)
elif haichi == "k":
    # 形の見本: 鳴子・遠刈田・土湯を並べる（F 値を大きくして見る）
    face = kokeshi(0.0, 0.0, 0.245, 0, 1, "togatta")
    kokeshi(-0.15, 0.0, 0.245, 0, 2, "naruko")
    kokeshi(0.15, 0.0, 0.245, 0, 3, "tsuchiyu")
    soto = [(-0.6 + 0.15 * (i % 9), -1.45 - 0.12 * (i // 9), 0.12) for i in range(27)]      # カメラの後ろ
elif haichi == "b":
    # 一人と一本の灯: 鳴子を 1 人、左に 1 本、右に少し低い灯を 1 本。奥は暗く、遠くの 2 本だけが丸く浮かぶ。奥の灯は頭に重ねない
    face = kokeshi(0.080, 0.0, 0.265, -22, 1, "naruko")
    rosoku(-0.125, -0.035, 0.085, 0.12)
    rosoku(0.225, 0.045, 0.045, 0.095)
    for p in ((-0.40, 1.15, 0.135), (-0.075, 1.75, 0.185)):
        rosoku(*p)
    soto = ((-0.30, -0.42, 0.09), (-0.36, -0.38, 0.12), (-0.27, -0.50, 0.10))
elif haichi == "c":
    # 斜めの列: 手前から奥へ 5 人が並び、2 人目だけにピントが合う（F0.7 の浅さが分かる）
    face = None
    for i, (h, t) in enumerate(((0.225, "togatta"), (0.24, "naruko"), (0.235, "tsuchiyu"), (0.24, "togatta"), (0.24, "naruko"))):
        f = kokeshi(-0.235 + 0.155 * i, -0.22 + 0.26 * i, h, -14, i + 1, t)
        face = f if i == 1 else face
    for i in range(5):
        rosoku(-0.215 + 0.165 * i + 0.10, -0.12 + 0.30 * i + 0.02, 0.02 + 0.012 * i, 0.09)
    for p in ((-0.40, 1.0, 0.18), (-0.18, 1.35, 0.22), (-0.62, 1.6, 0.22), (0.10, 1.8, 0.2)):
        rosoku(*p)
    soto = ((-0.40, -0.40, 0.10), (-0.46, -0.34, 0.13))
    byobu(3.2, -1.65, 6)
else:
    # 差し向かい: 2 人が灯をはさんで見つめ合う。奥の金屏風がほのかに光る
    face = kokeshi(-0.150, 0.0, 0.245, 42, 1, "naruko")
    kokeshi(0.155, 0.03, 0.25, -42, 2, "togatta")
    shokudai3(0.0, 0.10, 0.07, 0.0, 0.05)
    for p in ((-0.40, 1.2, 0.18), (0.40, 1.25, 0.18), (-0.14, 1.7, 0.24), (0.16, 1.75, 0.24), (-0.75, 1.9, 0.2), (0.75, 1.9, 0.2)):
        rosoku(*p)
    soto = ((-0.05, -0.55, 0.02), (0.05, -0.56, 0.02))
    byobu(2.8, -1.65, 6)
for p in soto:      # 画面の外（手前の下か左）の、顔を照らす灯
    rosoku(*p)

# ---- カメラ ----
cd = bpy.data.cameras.new("C")
co = bpy.data.objects.new("C", cd)
s.collection.objects.link(co)
s.camera = co
co.location = cam_at
aim = Vector(cam_aim)
co.rotation_euler = (aim - co.location).to_track_quat("-Z", "Y").to_euler()
cd.lens, cd.sensor_width, cd.clip_start = 50.0, 22.0, 0.01     # 35mm 映画のフィルムの幅（対角 26 mm。このレンズの写る範囲に収まる）
cd.dof.use_dof = True
cd.dof.aperture_fstop = fno
bpy.context.view_layer.update()
cd.dof.focus_distance = -(co.matrix_world.inverted() @ face).z        # 顔にピントを合わせる
if lens:
    blendrt(cd, lens_type=lens)
s.render.resolution_x, s.render.resolution_y = rx, rx * 2 // 3
s.view_settings.view_transform = "AgX"
s.view_settings.exposure = 7.0 if haichi == "k" else 5.5
bpy.ops.wm.save_as_mainfile(filepath=out)
