# レンズの設計データで描くカメラ（段階 21）とゴースト（段階 23）の検証用シーンを作る。
# 使い方: Blender --background --factory-startup --python scenes/make_lens_scene.py -- <出力.blend> [場面] [レンズ] [F 値]
#   場面: sun（画面の中の低い太陽と床・柱）, night（夜の街灯 3 つ）, black（黒い空とサンだけ。ゴーストの確かめる用）,
#         point（黒い空と画面の中の点光源 1 つ。ゴーストの確かめる用）
#   レンズ: 1 ダブルガウス 50mm F2, 2 広角 22mm, 3 魚眼 10mm, 4 望遠 250mm（既定 1）
#   ゴーストは切った状態で保存する（CLI の --ghosts で描く）
import math
import sys

import bpy
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
out = argv[0]
mode = argv[1] if len(argv) > 1 else "sun"
lens_kind = int(argv[2]) if len(argv) > 2 else 1
fstop = float(argv[3]) if len(argv) > 3 else 4.0

bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x = 960
s.render.resolution_y = 540
s.cycles.samples = 256
s.cycles.blur_glossy = 0.0

w = bpy.data.worlds.new("W")
s.world = w
w.use_nodes = True
bg = w.node_tree.nodes["Background"]
if mode == "sun":
    bg.inputs["Color"].default_value = (0.35, 0.45, 0.65, 1)
    bg.inputs["Strength"].default_value = 0.6
elif mode == "night":
    bg.inputs["Color"].default_value = (0.02, 0.025, 0.05, 1)
    bg.inputs["Strength"].default_value = 1.0
else:
    bg.inputs["Strength"].default_value = 0.0


def principled(name, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    for k, v in kw.items():
        p.inputs[k].default_value = v
    return m


# カメラ: 原点の後ろから +y を見る
cam_d = bpy.data.cameras.new("C")
cam_d.lens = {1: 50.0, 2: 22.0, 3: 10.0, 4: 250.0}.get(lens_kind, 50.0)
cam_d.dof.use_dof = True
cam_d.dof.aperture_fstop = fstop
cam_d.dof.aperture_blades = 6
cam_d.dof.focus_distance = 6.0
cam = bpy.data.objects.new("C", cam_d)
s.collection.objects.link(cam)
s.camera = cam
cam.location = (0, -6, 1.2)
fwd = Vector((0, 1, 0.05)).normalized()
cam.rotation_euler = fwd.to_track_quat("-Z", "Y").to_euler()
cam_d["blendrt"] = {"lens_type": lens_kind, "lens_dispersion": 1, "lens_ghosts": 0}


def toward(yaw_deg, pitch_deg):
    """カメラの向き（+y）から右へ yaw・上へ pitch（度）だけ回した向き"""
    y = math.radians(yaw_deg)
    p = math.asin(fwd.z) + math.radians(pitch_deg)
    return Vector((math.sin(y) * math.cos(p), math.cos(y) * math.cos(p), math.sin(p)))


if mode in ("sun", "black"):
    ld = bpy.data.lights.new("Sun", "SUN")
    ld.energy = 5.0 if mode == "sun" else 3.0
    ld.angle = math.radians(1.0)
    lo = bpy.data.objects.new("Sun", ld)
    s.collection.objects.link(lo)
    # 太陽は画面の右上（右へ 9°、上へ 6°）。サンは local −Z へ光を出すので、太陽の向きに +Z を向ける
    to_sun = toward(9.0, 6.0) if mode == "sun" else toward(6.0, 3.0)
    lo.rotation_euler = to_sun.to_track_quat("Z", "Y").to_euler()
elif mode == "point":
    ld = bpy.data.lights.new("P", "POINT")
    ld.energy = 2000.0
    ld.shadow_soft_size = 0.0
    lo = bpy.data.objects.new("P", ld)
    s.collection.objects.link(lo)
    lo.location = Vector(cam.location) + toward(7.0, 4.0) * 20.0
else:
    for i, x in enumerate((-3.0, 0.5, 4.0)):
        ld = bpy.data.lights.new(f"L{i}", "POINT")
        ld.energy = 1500.0
        ld.shadow_soft_size = 0.05
        ld.color = (1.0, 0.75, 0.45)
        lo = bpy.data.objects.new(f"L{i}", ld)
        s.collection.objects.link(lo)
        lo.location = (x, 4.0 + 3.0 * i - 0.12, 2.75)   # 電球の球の外（カメラの側）。中だと球に遮られる
        # 電球（ライトはカメラから見えないので、光る球を置く。ゴーストはライトから出る）
        bpy.ops.mesh.primitive_uv_sphere_add(radius=0.08, location=(x, 4.0 + 3.0 * i, 2.75))
        bulb = bpy.data.materials.new(f"Bulb{i}")
        bulb.use_nodes = True
        nt = bulb.node_tree
        nt.nodes.remove(nt.nodes["Principled BSDF"])
        em = nt.nodes.new("ShaderNodeEmission")
        em.inputs["Color"].default_value = (1.0, 0.75, 0.45, 1)
        em.inputs["Strength"].default_value = 200.0
        nt.links.new(em.outputs[0], nt.nodes["Material Output"].inputs[0])
        bpy.context.object.data.materials.append(bulb)

if mode in ("sun", "night"):
    floor = principled("Floor", **{"Base Color": (0.5, 0.5, 0.5, 1), "Roughness": 0.5})
    pole = principled("Pole", **{"Base Color": (0.2, 0.2, 0.22, 1), "Roughness": 0.4, "Metallic": 1.0})
    bpy.ops.mesh.primitive_plane_add(size=60, location=(0, 10, 0))
    bpy.context.object.data.materials.append(floor)
    for i, x in enumerate((-3.0, 0.5, 4.0)):
        bpy.ops.mesh.primitive_cylinder_add(radius=0.08, depth=2.6, location=(x, 4.0 + 3.0 * i, 1.3))
        bpy.context.object.data.materials.append(pole)
    bpy.ops.mesh.primitive_cube_add(size=1.0, location=(-1.2, 1.0, 0.5))
    bpy.context.object.data.materials.append(principled("Box", **{"Base Color": (0.7, 0.3, 0.2, 1), "Roughness": 0.6}))

else:
    # 三角形が 1 つも無いと描けないので、カメラの後ろに小さな板を置く（画面にも光の通り道にも入らない）
    bpy.ops.mesh.primitive_plane_add(size=0.1, location=(0, -40, 0))

bpy.ops.wm.save_as_mainfile(filepath=out)
