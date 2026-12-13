# 篝火 1 つだけの試しの場面（段階 63）。炎の形と色を、夜の庭とは別に詰めるために使う。
# 使い方: Blender --background --factory-startup --python scenes/make_kagaribi_scene.py -- <出力.blend> [yori]
#   既定: 篝火の全体（脚・籠・炎）を 2.2 m 離れて見る。地面は土、まわりは真っ暗
#   yori: 炎に寄って見る（1.3 m）
#   kumi=gassho|igeta|nage: 薪の組み方（下の説明）
#   f=コマ: 描く時刻（24 コマ/秒のコマ。既定 1）
#   maki: 炎を薪の火（段階 63。燃えるガスの塊の集まり）で描く。ないときは段階 62 の炎の舌
# 篝火は make_shoin_scene.py の kagaribi と同じ作り（3 本の脚、鉄の籠、割った松、燠、炎の光源）。見え方の変換は夜桜と同じ Standard・3200 K
import math
import random
import sys

import bpy
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
out = argv[0]
yori = "yori" in argv[1:]
use_maki = "maki" in argv[1:]
kumi = next((a.split("=")[1] for a in argv[1:] if a.startswith("kumi=")), "gassho")
koma = next((int(a.split("=")[1]) for a in argv[1:] if a.startswith("f=")), 1)   # 描くコマ（24 コマ/秒）
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x, sc.render.resolution_y = 720, 960
sc.cycles.samples = 256
sc.cycles.max_bounces = 8
sc.cycles.sample_clamp_indirect = 0.0
sc.view_settings.view_transform = "Standard"
sc.view_settings.use_white_balance = True
sc.view_settings.white_balance_temperature = 3200.0
sc.view_settings.exposure = 4.0
sc.render.fps = 24
LM = 683.0
w = bpy.data.worlds.new("Yoru")
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.0, 0.0, 0.0, 1)
sc.world = w


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def principled(name, color, rough, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    for k, v in kw.items():
        b.inputs[k].default_value = v
    return m


# 地面（土）
bpy.ops.mesh.primitive_plane_add(size=12.0, location=(0, 0, 0))
bpy.context.object.data.materials.append(principled("Tsuchi", (0.15, 0.11, 0.07), 0.95))

# 篝火（make_shoin_scene.py の kagaribi と同じ）
x, y, z0 = 0.0, 0.0, 0.0
tetsu = principled("Tetsu", (0.03, 0.028, 0.026), 0.6)
maki = principled("Maki", (0.05, 0.03, 0.02), 0.85)
oki = principled("Oki", (0.05, 0.03, 0.02), 0.85, **{"Emission Color": (1.0, 0.22, 0.03, 1.0), "Emission Strength": 0.12})
H = 1.15
for k in range(3):
    a = 2 * math.pi * k / 3
    p, q = Vector((x + 0.32 * math.cos(a), y + 0.32 * math.sin(a), z0)), Vector((x + 0.12 * math.cos(a), y + 0.12 * math.sin(a), z0 + H))
    bpy.ops.mesh.primitive_cylinder_add(vertices=8, radius=0.012, depth=(q - p).length, location=(p + q) / 2)
    o = bpy.context.object
    o.rotation_euler = (q - p).to_track_quat("Z", "Y").to_euler()
    o.data.materials.append(tetsu)
for j in range(12):
    a = 2 * math.pi * j / 12
    p = Vector((x + 0.16 * math.cos(a), y + 0.16 * math.sin(a), z0 + H))
    q = Vector((x + 0.24 * math.cos(a), y + 0.24 * math.sin(a), z0 + H + 0.30))
    bpy.ops.mesh.primitive_cylinder_add(vertices=6, radius=0.006, depth=(q - p).length, location=(p + q) / 2)
    o = bpy.context.object
    o.rotation_euler = (q - p).to_track_quat("Z", "Y").to_euler()
    o.data.materials.append(tetsu)
for r, z in ((0.16, H), (0.20, H + 0.15), (0.24, H + 0.30)):
    bpy.ops.mesh.primitive_torus_add(major_radius=r, minor_radius=0.007, major_segments=48, minor_segments=6, location=(x, y, z0 + z))
    bpy.context.object.data.materials.append(tetsu)
rng = random.Random(int(x * 100 + y * 10))
# 薪の組み方: gassho（合掌。真ん中に立てかける。段階 62 の篝火と同じ）・igeta（井桁。2 本ずつ向きを変えて 3 段）・
# nage（籠いっぱいに投げ入れる。横に寝た薪が重なる）。薪は丸太を割ったもの（太さ 4〜6 cm）
makigi = []


def maki_bou(p0, p1, rad, j):
    """両端 p0・p1、半径 rad の薪を置く（燠と、黒い薪を交互に）"""
    p0, p1 = Vector(p0), Vector(p1)
    bpy.ops.mesh.primitive_cylinder_add(vertices=7, radius=rad, depth=(p1 - p0).length, location=(p0 + p1) / 2)
    o = bpy.context.object
    o.rotation_euler = (p1 - p0).to_track_quat("Z", "Y").to_euler()
    o.data.materials.append(oki if j % 2 == 0 else maki)
    o["maki_r"] = rad
    makigi.append(o)


zb = z0 + H     # 籠の底の輪の高さ
if kumi == "igeta":
    for k in range(3):
        for sgn in (-1, 1):
            q = 0.065 * sgn
            h = zb + 0.035 + 0.06 * k
            if k % 2 == 0:
                maki_bou((x - 0.15, y + q, h), (x + 0.15, y + q, h), 0.028, 2 * k + (sgn > 0))
            else:
                maki_bou((x + q, y - 0.15, h), (x + q, y + 0.15, h), 0.028, 2 * k + (sgn > 0))
elif kumi == "nage":
    for j in range(12):
        a, c = rng.uniform(0, 2 * math.pi), rng.uniform(0, 2 * math.pi)
        rr, h = 0.05 * math.sqrt(rng.uniform(0, 1)), zb + 0.04 + 0.16 * j / 12
        half, tilt = rng.uniform(0.12, 0.15), rng.uniform(-0.35, 0.35)
        m = Vector((x + rr * math.cos(c), y + rr * math.sin(c), h))
        dv = Vector((math.cos(a) * math.cos(tilt), math.sin(a) * math.cos(tilt), math.sin(tilt))) * half
        maki_bou(m - dv, m + dv, rng.uniform(0.022, 0.032), j)
else:
    for j in range(9):
        a, t = rng.uniform(0, 6.28), rng.uniform(0.3, 0.7)
        m = Vector((x + 0.08 * math.cos(a), y + 0.08 * math.sin(a), zb + 0.12 + 0.04 * j / 9))
        # 真ん中へ向けて傾ける
        dv = Vector((-math.sin(t) * math.cos(a), -math.sin(t) * math.sin(a), math.cos(t))) * 0.15
        maki_bou(m - dv, m + dv, 0.02, j)
if use_maki:
    # 薪の火: 火床の径 0.32 m（籠の下の輪の内側）、炎の高さ 0.6 m（Heskestad の式で約 30 kW）、燃えている薪 7 本
    l = bpy.data.lights.new("Kagaribi", "POINT")
    l.energy, l.color, l.shadow_soft_size = 4 * math.pi * 450.0 / LM, (1.0, 0.62, 0.30), 0.03
    # 薪の置き方（両端と半径。ライトの原点 = 籠の底の輪の真ん中からの位置）を渡す。炎は薪の表面から立つ
    bpy.context.view_layer.update()
    base = Vector((x, y, z0 + H))
    logs = []
    for m in makigi:
        mw = m.matrix_world
        hz = m.dimensions.z / 2
        logs += [*(mw @ Vector((0, 0, -hz)) - base), *(mw @ Vector((0, 0, hz)) - base), m["maki_r"]]
    blendrt(l, use_flame=True, flame_height=0.6, flame_width=0.32, flame_candela=450.0, flame_temperature=1900.0, use_flicker=True,
            flame_flicker=0.3, flame_draught=0.3, use_maki=True, maki_logs=logs)
    o = bpy.data.objects.new("Kagaribi", l)
    o.location = base
    sc.collection.objects.link(o)
else:
    shita = [(0.0, 0.0, 0.0, 0.50, 0.20, 1.0, 1900.0)]
    for j in range(10):
        a = 2 * math.pi * j / 10 + rng.uniform(-0.3, 0.3)
        shita.append((rng.uniform(0.05, 0.13), a, rng.uniform(0.1, 0.5), rng.uniform(0.15, 0.4), rng.uniform(0.07, 0.11), rng.uniform(0.004, 0.01),
                      rng.uniform(1700.0, 1800.0)))
    for j in range(3):
        a = rng.uniform(0, 2 * math.pi)
        shita.append((rng.uniform(0.02, 0.06), a, rng.uniform(0.05, 0.2), rng.uniform(0.18, 0.28), rng.uniform(0.04, 0.06), 0.002, 1650.0))
    wsum = [h * d * d * k for _, _, _, h, d, k, _ in shita]
    for j, ((r, a, t, h, d, k, T), wj) in enumerate(zip(shita, wsum)):
        cd = 450.0 * wj / sum(wsum)
        l = bpy.data.lights.new("Kagaribi", "POINT")
        l.energy, l.color, l.shadow_soft_size = 4 * math.pi * cd / LM, (1.0, 0.62, 0.30), 0.03
        blendrt(l, use_flame=True, flame_height=h, flame_width=d, flame_candela=cd, flame_temperature=T, use_flicker=True, flame_flicker=0.3, flame_draught=0.5)
        o = bpy.data.objects.new("Kagaribi", l)
        base_z = z0 + H + 0.22 + (0.22 if j > 10 else -0.03 if j > 0 else 0.0)
        o.location = (x + r * math.cos(a), y + r * math.sin(a), base_z)
        o.rotation_euler = Vector((math.sin(t) * math.cos(a), math.sin(t) * math.sin(a), math.cos(t))).to_track_quat("Z", "Y").to_euler()
        sc.collection.objects.link(o)

# カメラ
cam = bpy.data.cameras.new("Kamera")
co = bpy.data.objects.new("Kamera", cam)
sc.collection.objects.link(co)
sc.camera = co
if yori:
    co.location, look, cam.lens = (1.3, -0.25, 1.55), Vector((0, 0, 1.6)), 50.0
else:
    co.location, look, cam.lens = (2.2, -0.4, 1.0), Vector((0, 0, 0.95)), 35.0
co.rotation_euler = (look - co.location).to_track_quat("-Z", "Y").to_euler()
sc.frame_current = koma
bpy.ops.wm.save_as_mainfile(filepath=out)
