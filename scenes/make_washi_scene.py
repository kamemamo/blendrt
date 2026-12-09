# 和紙（段階 33）の検証用シーンを作る。
# 使い方: Blender --background --factory-startup --python scenes/make_washi_scene.py -- <出力.blend> <場面> [引数...]
#   sun 割合 広がり(度) [傾き(度)]  黒い空の中の大きな紙（Translucent 0.5 だけ）を、紙の裏から当たるサン（強さ 1、
#                         角度 2°）に向けて、紙の手前のカメラ（画角 ±15°）から見る。紙の放射輝度は
#                         T·E·((1 − d)·cosθ_s/π + d·vMF(視線とサンの向きの角度))、d = 割合^(1/cos(視線と紙の法線))。
#                         傾きを入れると、紙を縦の軸のまわりにその角度だけ回す（サンとカメラは +x の軸のまま。θ_s = 傾き）
#   furnace 割合 広がり(度) むら  一様な白い空（1）の中の大きな紙（Diffuse 0.57 と Translucent 0.42 の Mix）を
#                         見る。紙のどの点も、反射と透過の和 0.57·c_d + 0.42·c_t になる（繊維のむらで反射と透過の
#                         割合が変わっても、和は変わらない）
import math
import sys

import bpy
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
out, mode = argv[0], argv[1]
bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x = s.render.resolution_y = 241
c = s.cycles
c.samples = 1024
c.sample_clamp_direct = c.sample_clamp_indirect = 0.0
c.use_denoising = False
s.view_settings.view_transform = "Standard"

w = bpy.data.worlds.new("W")
w.use_nodes = True
bg = w.node_tree.nodes["Background"]
s.world = w

# カメラ: 原点から +x を見る。画角は ±15°
cam = bpy.data.cameras.new("C")
cam.sensor_fit = "HORIZONTAL"
cam.angle = math.radians(30.0)
co = bpy.data.objects.new("C", cam)
s.collection.objects.link(co)
co.rotation_euler = Vector((1, 0, 0)).to_track_quat("-Z", "Y").to_euler()
s.camera = co

d0, spread = float(argv[2]), float(argv[3])
m = bpy.data.materials.new("Washi")
m.use_nodes = True
nt = m.node_tree
nt.nodes.remove(nt.nodes["Principled BSDF"])
out_n = nt.nodes["Material Output"]
if mode == "sun":
    tilt = float(argv[4]) if len(argv) > 4 else 0.0
    bg.inputs["Color"].default_value = (0, 0, 0, 1)
    t = nt.nodes.new("ShaderNodeBsdfTranslucent")
    t.inputs["Color"].default_value = (0.5, 0.5, 0.5, 1)
    nt.links.new(t.outputs[0], out_n.inputs["Surface"])
    fiber = 0.0
    # 紙の法線（傾きの分だけ z 軸のまわりに回す）
    n = Vector((math.cos(math.radians(tilt)), math.sin(math.radians(tilt)), 0.0))
    # サン: カメラの向きの先から当たる（光の進む向きは −x）
    sl = bpy.data.lights.new("Sun", "SUN")
    sl.energy = 1.0
    sl.angle = math.radians(2.0)
    so = bpy.data.objects.new("Sun", sl)
    s.collection.objects.link(so)
    so.rotation_euler = Vector((-1, 0, 0)).to_track_quat("-Z", "Z").to_euler()
else:
    fiber = float(argv[4])
    bg.inputs["Color"].default_value = (1, 1, 1, 1)
    df = nt.nodes.new("ShaderNodeBsdfDiffuse")
    df.inputs["Color"].default_value = (1.0, 0.9, 0.8, 1)
    t = nt.nodes.new("ShaderNodeBsdfTranslucent")
    t.inputs["Color"].default_value = (1.0, 1.0, 0.9, 1)
    mx = nt.nodes.new("ShaderNodeMixShader")
    mx.inputs["Fac"].default_value = 0.42
    nt.links.new(df.outputs[0], mx.inputs[1])
    nt.links.new(t.outputs[0], mx.inputs[2])
    nt.links.new(mx.outputs[0], out_n.inputs["Surface"])
    n = Vector((math.cos(math.radians(30)), math.sin(math.radians(30)), 0.0))
m["blendrt"] = {"use_washi": 1, "washi_direct": d0, "washi_spread": math.radians(spread),
                "washi_fiber": fiber, "washi_fiber_size": 0.01}

# 紙: x = 1 を通り法線 n の、一辺 4 m の正方形（大きくしすぎると、三角形の境目で float の精度が足りず光が漏れる）
me = bpy.data.meshes.new("Paper")
u = Vector((0, 0, 1)).cross(n).normalized()
v = Vector((0, 0, 1))
ctr = Vector((1, 0, 0))
me.from_pydata([ctr + 2 * (a * u + b * v) for a, b in ((-1, -1), (1, -1), (1, 1), (-1, 1))], [], [(0, 1, 2, 3)])
me.materials.append(m)
po = bpy.data.objects.new("Paper", me)
s.collection.objects.link(po)

bpy.ops.wm.save_as_mainfile(filepath=out)
