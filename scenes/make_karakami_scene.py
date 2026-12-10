# 唐紙の雲母（段階 38）の検証用シーンを作る。
# 使い方: Blender --background --factory-startup --python scenes/make_karakami_scene.py -- <出力.blend> <場面> [角度...] [key=値...]
#   場面    sun θ_光 θ_視線 [方位_視線]   黒い空で、サン（強さ 1、角度 1°）を当て、平行投影のカメラで見る。
#                 θ は面の法線（+z）からの角度。光は +x の側から、視線の方位は −x（正反射の側）から測る
#           furnace θ_視線   一様な白い空（1）の中で見る（明るさ = その向きの反射の和）
#           look    襖の板（幅 0.95・高さ 1.2 m）を、左の面の光（1 辺 light=）で照らして見る（cx= でカメラを横に動かす）
#   key=値  base=紙の色（灰色） spec=紙のスペキュラー（既定 0） tau=雲母の重なり sigma=傾き（度） flake=薄片の差し渡し（m。0 でなし）
#           mura=摺りむら pattern=0 全面 / 1 桐紋 size= pitch= width=写す幅（m。sun・furnace） res=画素数（同じ）
#           look では cx= cz= dist= がカメラ、lx= ly= lz= が光の場所
import math
import sys

import bpy
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
out, mode = argv[0], argv[1]
nums = [float(a) for a in argv[2:] if "=" not in a]
opt = dict(a.split("=") for a in argv[2:] if "=" in a)
f = lambda k, d: float(opt.get(k, d))
LOOK = mode == "look"          # look はアドオンの既定値、ほかは無地・むらなし・きらめきなしを既定にする

bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x = s.render.resolution_y = int(f("res", 96))
c = s.cycles
c.samples = 1024
c.sample_clamp_direct = c.sample_clamp_indirect = 0.0
c.use_denoising = False
c.max_bounces = c.diffuse_bounces = c.glossy_bounces = 32
c.blur_glossy = 0.0
s.view_settings.view_transform = "Standard"


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def direction(theta, az):
    t, a = math.radians(theta), math.radians(az)
    return Vector((math.sin(t) * math.cos(a), math.sin(t) * math.sin(a), math.cos(t)))


m = bpy.data.materials.new("Karakami")
m.use_nodes = True
b = m.node_tree.nodes["Principled BSDF"]
g = f("base", 0.0)
b.inputs["Base Color"].default_value = (g, g, g, 1)
b.inputs["Roughness"].default_value = 0.8
b.inputs["Specular IOR Level"].default_value = f("spec", 0.0)
if f("tau", 4) > 0:
    blendrt(m, use_karakami=True, karakami_pattern=int(f("pattern", LOOK)), karakami_size=f("size", 0.12), karakami_pitch=f("pitch", 0.16),
            karakami_amount=f("tau", 4), karakami_spread=math.radians(f("sigma", 8)), karakami_flake=f("flake", LOOK * 1e-4), karakami_mura=f("mura", LOOK * 0.3))

w = bpy.data.worlds.new("W")
w.use_nodes = True
bgn = w.node_tree.nodes["Background"]
bgn.inputs["Color"].default_value = (1, 1, 1, 1)
bgn.inputs["Strength"].default_value = 1.0 if mode == "furnace" else 0.0
s.world = w
cam = bpy.data.cameras.new("Cam")
co = bpy.data.objects.new("Cam", cam)
s.collection.objects.link(co)
s.camera = co
if mode == "look":
    me = bpy.data.meshes.new("Fusuma")
    me.from_pydata([(-0.475, 0, 0), (0.475, 0, 0), (0.475, 0, 1.2), (-0.475, 0, 1.2)], [], [(0, 1, 2, 3)])
    ld = bpy.data.lights.new("Area", "AREA")
    ld.energy, ld.size = 5.0, f("light", 0.25)
    lo = bpy.data.objects.new("Area", ld)
    lo.location = (f("lx", -0.9), -f("ly", 1.2), f("lz", 0.4))
    lo.rotation_euler = (Vector((0, 0, 0.6)) - lo.location).to_track_quat("-Z", "Y").to_euler()
    s.collection.objects.link(lo)
    cam.lens = 35
    co.location = (f("cx", 0.3), -f("dist", 1.4), f("cz", 0.75))
    co.rotation_euler = (Vector((0, 0, 0.6)) - co.location).to_track_quat("-Z", "Y").to_euler()
    s.render.resolution_x, s.render.resolution_y = 960, 960
    s.view_settings.view_transform = "AgX"
else:
    me = bpy.data.meshes.new("Ita")
    me.from_pydata([(-50, -50, 0), (50, -50, 0), (50, 50, 0), (-50, 50, 0)], [], [(0, 1, 2, 3)])
    if mode == "sun":
        ld = bpy.data.lights.new("Sun", "SUN")
        ld.energy, ld.angle = 1.0, math.radians(f("angle", 1.0))
        lo = bpy.data.objects.new("Sun", ld)
        s.collection.objects.link(lo)
        lo.rotation_euler = (-direction(nums[0], 0)).to_track_quat("-Z", "Y").to_euler()
        vt, va = nums[1], 180 + (nums[2] if len(nums) > 2 else 0)
    else:
        vt, va = nums[0], 180
    cam.type = "ORTHO"
    cam.ortho_scale = f("width", 0.2)
    d = direction(vt, va)
    co.location = d * 5
    co.rotation_euler = d.to_track_quat("Z", "Y").to_euler()
me.materials.append(m)
o = bpy.data.objects.new("Ita", me)
s.collection.objects.link(o)
bpy.ops.wm.save_as_mainfile(filepath=out)
