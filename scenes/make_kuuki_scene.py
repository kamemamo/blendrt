"""空気の澄み具合（段階 77）の検証用シーン。

使い方:
  Blender --background --factory-startup --python scenes/make_kuuki_scene.py -- out.blend [check|check_emit]

check: 地面のない暗い所で、30 m 先の高さ 3 m の点光源（放射強度 1000 W/sr）を、高さ 2 m から少し見上げる（RGB で描く）。
       空気は、乾いた空気の見通し 2 km・湿度 30%（粒はふくらまない）・気温 15 ℃、層の上 100 m・半径 100 m。
       灯のまわりの光のにじみを、tools/kuuki_check.py の数値積分と比べる。
check_emit: 点光源を、カメラに向いた 0.2 m 角の光る板（放射輝度 25000。カメラの向きの放射強度が 1000 × cos）に替えたもの
       （kuuki_check.py の emit で比べる。発光面から散る光 kuuki_emit の検証）。
"""
import math
import sys

import bpy

argv = sys.argv[sys.argv.index("--") + 1:]
out = argv[0]
mode = argv[1] if len(argv) > 1 else "check"

bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.view_settings.view_transform = "Standard"
sc.cycles.max_bounces = 0  # 数値積分は 1 回散乱なので、何度も散る光（段階 98）を止める


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


w = bpy.data.worlds.new("Yoru")
sc.world = w
w.color = (0.0, 0.0, 0.0)
if w.node_tree:
    w.node_tree.nodes["Background"].inputs["Color"].default_value = (0, 0, 0, 1)
blendrt(w, use_kuuki=True, kuuki_temp=15.0, kuuki_humidity=30.0, kuuki_vis=2.0, kuuki_top=100.0, kuuki_radius=0.1)

cam = bpy.data.objects.new("Camera", bpy.data.cameras.new("Camera"))
sc.collection.objects.link(cam)
sc.camera = cam
sc.render.resolution_x, sc.render.resolution_y = 64, 256
cam.location = (0.0, 0.0, 2.0)
cam.rotation_euler = (math.radians(105.0), 0.0, 0.0)
cam.data.sensor_fit = "VERTICAL"
cam.data.sensor_height = 24.0
cam.data.lens = 30.0
if mode == "check":
    l = bpy.data.lights.new("Kyu", "POINT")
    l.energy = 4.0 * math.pi * 1000.0
    l.shadow_soft_size = 0.0
    o = bpy.data.objects.new("Kyu", l)
    o.location = (0.0, 30.0, 3.0)
    sc.collection.objects.link(o)
else:
    # 光る板（両面が光る。法線は −y でカメラの側）
    bpy.ops.mesh.primitive_plane_add(size=0.2, location=(0.0, 30.0, 3.0), rotation=(math.radians(90.0), 0.0, 0.0))
    hm = bpy.data.materials.new("Hikari")
    hb = hm.node_tree.nodes["Principled BSDF"]
    hb.inputs["Base Color"].default_value = (0, 0, 0, 1)
    hb.inputs["Emission Color"].default_value = (1, 1, 1, 1)
    hb.inputs["Emission Strength"].default_value = 25000.0
    bpy.context.object.data.materials.append(hm)
# 三角形が 1 つは要るので、空気の外に黒い小さな板を置く
bpy.ops.mesh.primitive_plane_add(size=0.1, location=(0.0, -50.0, 500.0))
kuro = bpy.data.materials.new("Kuro")
kuro.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0, 0, 0, 1)
bpy.context.object.data.materials.append(kuro)

bpy.ops.wm.save_as_mainfile(filepath=out)
