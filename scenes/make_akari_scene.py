"""灯のスペクトル（段階 73）を見比べる場面: 色の違う物を並べた台を、灯の種類を 1 つ選んだ光で照らす。

使い方:
  Blender --background --factory-startup --python scenes/make_akari_scene.py -- out.blend 灯の番号（0〜7）

灯の番号は akari.rs の順（1 低圧ナトリウム・2 高圧ナトリウム・3 蛍光水銀・4 白色 LED 4000 K・5 電球色 LED・6 昼白色 LED・
7 三波長蛍光灯）。0 は灯の種類を使わず、白（6500 K の白）の光にする。どれも明るさは同じ（光の輝度で揃える）。
ホワイトバランスは昼の光（6500 K）のまま。照らされた物の色が、灯ごとにどう変わるか（演色）を見る。
"""
import math
import sys

import bpy
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
out = argv[0]
akari = int(argv[1]) if len(argv) > 1 else 0

bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.resolution_x, sc.render.resolution_y = 480, 320
sc.view_settings.view_transform = "Standard"


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


blendrt(sc, use_spectral=True)

w = bpy.data.worlds.new("Yoru")
sc.world = w
w.color = (0.0005, 0.0005, 0.0006)


def principled(name, color, rough=0.5, metal=0.0):
    m = bpy.data.materials.new(name)
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    b.inputs["Metallic"].default_value = metal
    return m


def add(obj, mat):
    obj.data.materials.append(mat)
    bpy.ops.object.shade_smooth()
    return obj


# 台と奥の壁（明るい灰色）
bpy.ops.mesh.primitive_plane_add(size=6, location=(0, 0, 0))
add(bpy.context.object, principled("Dai", (0.5, 0.5, 0.5), 0.8))
bpy.ops.mesh.primitive_plane_add(size=6, location=(0, 1.2, 1.5), rotation=(math.radians(90), 0, 0))
add(bpy.context.object, principled("Kabe", (0.6, 0.6, 0.6), 0.9))

# 色の違う物: 赤い林檎・橙の蜜柑・黄の檸檬・緑の葉物・青い器・紫の茄子・白い器・肌の色
mono = [
    ("Ringo", (0.40, 0.025, 0.02), 0.35, "uv", 0.22),
    ("Mikan", (0.75, 0.22, 0.01), 0.45, "uv", 0.19),
    ("Remon", (0.72, 0.60, 0.04), 0.4, "uv", 0.17),
    ("Midori", (0.06, 0.25, 0.03), 0.5, "uv", 0.2),
    ("Ao", (0.02, 0.08, 0.40), 0.2, "cyl", 0.2),
    ("Nasu", (0.09, 0.02, 0.12), 0.25, "uv", 0.18),
    ("Shiro", (0.80, 0.80, 0.78), 0.3, "cyl", 0.2),
    ("Hada", (0.55, 0.33, 0.24), 0.6, "uv", 0.19),
]
for i, (nm, c, r, kind, s) in enumerate(mono):
    x = -1.75 + 0.5 * i
    y = 0.15 if i % 2 else -0.15
    if kind == "uv":
        bpy.ops.mesh.primitive_uv_sphere_add(radius=s, location=(x, y, s), segments=48, ring_count=24)
    else:
        bpy.ops.mesh.primitive_cylinder_add(radius=s, depth=s * 1.3, location=(x, y, s * 0.65), vertices=48)
    add(bpy.context.object, principled(nm, c, r))

# 灯: 斜め上の円いエリアライト。灯の種類を使うときは色を白にして、灯のスペクトルで光らせる
l = bpy.data.lights.new("Akari", "AREA")
l.shape, l.size, l.energy = "DISK", 0.8, 120.0
if akari:
    blendrt(l, akari=akari)
else:
    l.use_temperature, l.temperature = True, 6500.0
o = bpy.data.objects.new("Akari", l)
o.location = (-1.0, -2.2, 3.0)
o.rotation_euler = (Vector((0, 0.2, 0.2)) - o.location).to_track_quat("-Z", "Y").to_euler()
sc.collection.objects.link(o)

cam = bpy.data.objects.new("Camera", bpy.data.cameras.new("Camera"))
sc.collection.objects.link(cam)
sc.camera = cam
cam.location = (0, -4.6, 1.5)
cam.rotation_euler = (Vector((0, 0.1, 0.25)) - cam.location).to_track_quat("-Z", "Y").to_euler()
cam.data.lens = 36

bpy.ops.wm.save_as_mainfile(filepath=out)
