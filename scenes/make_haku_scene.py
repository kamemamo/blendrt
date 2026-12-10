# 箔と砂子（段階 41）の検証用シーンを作る。
# 使い方: Blender --background --factory-startup --python scenes/make_haku_scene.py -- <出力.blend> <場面> [角度...] [key=値...]
#   場面    furnace θ_視線          一様な白い空（1）の中で見る（明るさ = その向きの反射の和）。平行投影
#           sun θ_光 φ_光 θ_視線 φ_視線   黒い空で、サン（強さ 1、角度 angle= 度）を当てる。θ は面の法線（+z）から、φ は +x から
#           byobu   金屏風（六曲。1 扇 0.6 × 1.5 m）を、畳に置いた行灯ほどの高さの小さな暖かい光で照らす
#           fusuma  砂子を撒いた襖（0.95 × 1.8 m を 2 枚）を、左からの低い光で照らす
#   key=値  共通: metal=0 金・1 銀・2 銅  ほかはアドオンの設定の名前（haku_ を省いたもの。角度はラジアン）
#           furnace・sun: base=下地の色（灰色） spec=スペキュラー width=写す幅（m） res=画素数 rgb=1 でスペクトルを切る
#           byobu・fusuma: plain=1 で箔の設定を切る（Principled の金色のメタリックだけ） dist=カメラの距離 x= z= 見る点
import math
import sys

import bpy
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
out, mode = argv[0], argv[1]
nums = [float(a) for a in argv[2:] if "=" not in a]
opt = dict(a.split("=") for a in argv[2:] if "=" in a)
f = lambda k, d: float(opt.get(k, d))

bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x = s.render.resolution_y = int(f("res", 64))
c = s.cycles
c.samples = 1024
c.sample_clamp_direct = c.sample_clamp_indirect = 0.0
c.use_denoising = False
c.max_bounces = c.diffuse_bounces = c.glossy_bounces = 32
c.blur_glossy = 0.0
s.view_settings.view_transform = "Standard"

INTS = ("metal", "pattern")
KEYS = INTS + ("size", "ashi", "spread", "wrinkle", "mura", "wear", "amount", "piece", "noge", "kasumi")
haku = {"haku_" + k: int(f(k, 0)) if k in INTS else f(k, 0) for k in KEYS if k in opt}


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


if not f("rgb", 0):
    blendrt(s, use_spectral=True)


def direction(theta, az):
    t, a = math.radians(theta), math.radians(az)
    return Vector((math.sin(t) * math.cos(a), math.sin(t) * math.sin(a), math.cos(t)))


def principled(name, color, rough, spec=0.5, metallic=0.0):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    b.inputs["Specular IOR Level"].default_value = spec
    b.inputs["Metallic"].default_value = metallic
    return m


def sphere_light(loc, radius, watt, color):
    ld = bpy.data.lights.new("Akari", "POINT")
    ld.shadow_soft_size, ld.energy, ld.color = radius, watt, color
    lo = bpy.data.objects.new("Akari", ld)
    lo.location = loc
    s.collection.objects.link(lo)


def quad(name, pts, m):
    me = bpy.data.meshes.new(name)
    me.from_pydata(pts, [], [(0, 1, 2, 3)])
    me.materials.append(m)
    o = bpy.data.objects.new(name, me)
    s.collection.objects.link(o)
    return o


w = bpy.data.worlds.new("W")
w.use_nodes = True
bg = w.node_tree.nodes["Background"]
bg.inputs["Color"].default_value = (1, 1, 1, 1)
bg.inputs["Strength"].default_value = 1.0 if mode == "furnace" else 0.0
s.world = w
cam = bpy.data.cameras.new("Cam")
co = bpy.data.objects.new("Cam", cam)
s.collection.objects.link(co)
s.camera = co


def gold(name, base=(0.35, 0.10, 0.05), **kw):
    if f("plain", 0):
        return principled(name, (1.0, 0.728, 0.365), 0.45, metallic=1.0)
    m = principled(name, base, 0.8)
    blendrt(m, use_haku=True, **{**kw, **haku})
    return m


if mode in ("furnace", "sun"):
    g = f("base", 0.0)
    m = principled("Haku", (g, g, g), 1.0, f("spec", 0.0))
    if not f("plain", 0):
        blendrt(m, use_haku=True, **{"haku_wear": 0.0, "haku_wrinkle": 0.0, "haku_mura": 0.0, **haku})
    quad("Haku", [(-50, -50, 0), (50, -50, 0), (50, 50, 0), (-50, 50, 0)], m)
    if mode == "sun":
        ld = bpy.data.lights.new("Sun", "SUN")
        ld.energy, ld.angle = 1.0, math.radians(f("angle", 1.0))
        lo = bpy.data.objects.new("Sun", ld)
        s.collection.objects.link(lo)
        lo.rotation_euler = (-direction(nums[0], nums[1])).to_track_quat("-Z", "Y").to_euler()
        d = direction(nums[2], nums[3])
    else:
        d = direction(nums[0], 0.0)
    cam.type = "ORTHO"
    cam.ortho_scale = f("width", 1.0)
    co.location = d * 5
    co.rotation_euler = d.to_track_quat("Z", "Y").to_euler()
else:
    floor = principled("Tatami", (0.42, 0.40, 0.22), 0.7)
    quad("Yuka", [(-4, -4, 0), (4, -4, 0), (4, 2, 0), (-4, 2, 0)], floor)
    wood = principled("Fuchi", (0.02, 0.012, 0.01), 0.3)
    if mode == "byobu":
        m = gold("Kin")
        ph, pw, a = 1.5, 0.6, math.radians(f("fold", 22))
        x = -3 * pw * math.cos(a)
        for i in range(6):
            r = a if i % 2 == 0 else -a
            y = 0.0 if i % 2 == 0 else pw * math.sin(a)
            o = quad(f"Byobu{i}", [(0.012, 0, 0.012), (pw - 0.012, 0, 0.012), (pw - 0.012, 0, ph - 0.012), (0.012, 0, ph - 0.012)], m)
            e = quad(f"Fuchi{i}", [(0, 0.002, 0), (pw, 0.002, 0), (pw, 0.002, ph), (0, 0.002, ph)], wood)
            for q in (o, e):
                q.location, q.rotation_euler = (x, y, 0), (0, 0, r)
            x += pw * math.cos(a)
        sphere_light((-1.1, -1.0, 0.45), 0.09, 8.0, (1.0, 0.52, 0.17))
        target = Vector((f("x", 0.0), 0, f("z", 0.75)))
        co.location = target + Vector((0.35, -1.0, 0.12)).normalized() * f("dist", 4.0)
    else:
        m = gold("Sunago", (0.78, 0.74, 0.64), haku_pattern=1)
        for i in range(2):
            x = (i - 1) * 0.95
            o = quad(f"Fusuma{i}", [(0.02, 0, 0.02), (0.93, 0, 0.02), (0.93, 0, 1.78), (0.02, 0, 1.78)], m)
            e = quad(f"Fuchi{i}", [(0, 0.002, 0), (0.95, 0.002, 0), (0.95, 0.002, 1.8), (0, 0.002, 1.8)], wood)
            for q in (o, e):
                q.location = (x, 0, 0)
        sphere_light((-1.3, -1.2, 0.6), 0.1, 14.0, (1.0, 0.6, 0.28))
        target = Vector((f("x", 0.0), 0, f("z", 0.9)))
        co.location = target + Vector((0.25, -1.0, 0.1)).normalized() * f("dist", 3.0)
    bg.inputs["Color"].default_value = (0.5, 0.6, 1.0, 1)
    bg.inputs["Strength"].default_value = 0.004
    co.rotation_euler = (target - co.location).to_track_quat("-Z", "Y").to_euler()
    cam.lens = 36
    s.render.resolution_x, s.render.resolution_y = 1080, 720
    s.view_settings.view_transform = "AgX"
    s.view_settings.exposure = f("ev", 2.0)
bpy.ops.wm.save_as_mainfile(filepath=out)
