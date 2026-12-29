# アナモルフィックのレンズを見る場面（段階 114）: 手前の行灯と、奥に並ぶ町の灯。奥の明るい灯 1 つは、ゴーストの光の筋を出すためのポイントライト
# 使い方: Blender --background --factory-startup --python scenes/make_ana_scene.py -- <出力.blend> <レンズの番号> <焦点距離> <F 値> [ゴーストの倍率（0 でなし）]
import math
import random
import sys

import bpy
from mathutils import Vector

a = sys.argv[sys.argv.index("--") + 1:]
out, kind, focal, fno = a[0], int(a[1]), float(a[2]), float(a[3])
gain = float(a[4]) if len(a) > 4 else 1.0
bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x, s.render.resolution_y = 1434, 600
s.cycles.samples = 256
s.view_settings.view_transform = "AgX"
w = bpy.data.worlds.new("W")
s.world = w
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.004, 0.007, 0.018, 1)
random.seed(5)


def mat(name, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    for k, v in kw.items():
        p.inputs[k.replace("_", " ")].default_value = v
    return m


def box(p, sc, m, bevel=0.0):
    bpy.ops.mesh.primitive_cube_add(size=1, location=p)
    o = bpy.context.object
    o.scale = sc
    bpy.ops.object.transform_apply(location=False, rotation=False, scale=True)
    if bevel:
        b = o.modifiers.new("b", "BEVEL")
        b.width, b.segments = bevel, 3
    o.data.materials.append(m)
    return o


def lamp(p, r, col, st):
    bpy.ops.mesh.primitive_uv_sphere_add(radius=r, location=p, segments=16, ring_count=8)
    bpy.context.object.data.materials.append(mat("hi", Base_Color=(0, 0, 0, 1), Emission_Color=(*col, 1), Emission_Strength=st))


# 濡れた道と、行灯
box((0, 30, -0.05), (60, 70, 0.1), mat("michi", Base_Color=(0.03, 0.03, 0.035, 1), Roughness=0.22))
ki = mat("ki", Base_Color=(0.06, 0.03, 0.014, 1), Roughness=0.4)
kami = mat("kami", Base_Color=(0.8, 0.7, 0.55, 1), Roughness=0.9, Emission_Color=(1.0, 0.5, 0.2, 1), Emission_Strength=2.2)
X, Y = -0.42, 3.0
box((X, Y, 0.05), (0.34, 0.34, 0.1), ki, 0.006)
box((X, Y, 0.36), (0.24, 0.24, 0.5), kami)
for sx in (-1, 1):
    for sy in (-1, 1):
        box((X + sx * 0.13, Y + sy * 0.13, 0.36), (0.022, 0.022, 0.54), ki, 0.002)
for z in (0.24, 0.42):
    for q in (-1, 1):
        box((X, Y + q * 0.127, z), (0.25, 0.012, 0.012), ki)
        box((X + q * 0.127, Y, z), (0.012, 0.25, 0.012), ki)
box((X, Y, 0.645), (0.36, 0.36, 0.03), ki, 0.006)

# 奥の町の灯
COL = [(1.0, 0.55, 0.2), (1.0, 0.7, 0.4), (1.0, 0.85, 0.65), (0.6, 0.8, 1.0), (1.0, 0.25, 0.12), (0.35, 1.0, 0.7)]
for i in range(30):
    d = random.uniform(16, 40)
    lamp((random.uniform(-0.23, 0.23) * d, d, random.uniform(0.0, 0.1) * d + 0.3), 0.0007 * d, random.choice(COL), random.uniform(120, 420))
# 光の筋を出す灯
for x, z, d, e in ((0.115, 0.045, 22.0, 4000.0),):
    li = bpy.data.lights.new("toka", "SPOT")
    li.energy, li.color, li.shadow_soft_size = e, (1.0, 0.9, 0.78), 0.04
    li.spot_size, li.spot_blend = math.radians(16), 0.6
    o = bpy.data.objects.new("toka", li)
    o.location = (x * d, d - 0.2, z * d)
    o.rotation_euler = (Vector((0, -1.1, 0.42)) - o.location).to_track_quat("-Z", "Y").to_euler()
    s.collection.objects.link(o)
    lamp((x * d, d, z * d), 0.02, (1.0, 0.9, 0.78), 900.0)

cd = bpy.data.cameras.new("C")
cd.lens = focal
cd.dof.use_dof = True
cd.dof.aperture_fstop = fno
cam = bpy.data.objects.new("C", cd)
cam.location, cam.rotation_euler = (0, -1.1, 0.42), (math.radians(90.0), 0, 0)
cd.dof.focus_distance = Y - 0.13 + 1.1
s.collection.objects.link(cam)
s.camera = cam
cd["blendrt"] = {"lens_type": kind, "lens_dispersion": 1, "lens_ghosts": int(gain > 0), "lens_ghost_rays": 131072, "lens_coating": 2, "lens_ghost_gain": gain}
bpy.ops.wm.save_as_mainfile(filepath=out)
