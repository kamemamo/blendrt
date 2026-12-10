# 磨いた板と土壁（段階 40）の検証用シーンを作る。
# 使い方: Blender --background --factory-startup --python scenes/make_ita_scene.py -- <出力.blend> <場面> [角度...] [key=値...]
#   場面    sun θ_光 φ_光 θ_視線 φ_視線   黒い空で、サン（強さ 1、角度 1°）を当て、平行投影のカメラで見る。
#                 θ は面の法線（+z）からの角度、φ は木目の軸（+x）からの方位
#           furnace θ_視線 φ_視線   一様な白い空（1）の中で見る（明るさ = その向きの反射の和）
#           yuka    広縁の床（幅 1.9 m、板幅 24 cm）を、奥の低い面の光と空で照らして、木目に沿って見る（az= で見る向きを回す）
#           kabe    土壁（1.8 m 四方）を、左からのすれすれの光（la= 面からの角度）で照らして見る
#   key=値  sun・furnace は模様・うねりのない板で、base=色（灰色） spec=スペキュラー rough=ラフネス k=繊維の反射 beta=広がり（度）
#           tilt=繊維の面からの傾き（度。+x の側が上がる） width=写す幅（m） res=画素数
#           yuka・kabe は plain=1 で板・土壁の設定を切る（Principled だけ）。ほかはアドオンの設定の名前（ita_ / tsuchi_ を省いたもの）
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


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def direction(theta, az):
    t, a = math.radians(theta), math.radians(az)
    return Vector((math.sin(t) * math.cos(a), math.sin(t) * math.sin(a), math.cos(t)))


def principled(name, color, rough, spec=0.5):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    b.inputs["Specular IOR Level"].default_value = spec
    return m, b


def area(loc, to, size, size_y, watt, color):
    ld = bpy.data.lights.new("Area", "AREA")
    ld.shape, ld.size, ld.size_y, ld.energy, ld.color = "RECTANGLE", size, size_y, watt, color
    lo = bpy.data.objects.new("Area", ld)
    lo.location = loc
    lo.rotation_euler = (Vector(to) - lo.location).to_track_quat("-Z", "Y").to_euler()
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
extra = lambda pre, names: {pre + k: f(k, 0) for k in names if k in opt}

if mode in ("sun", "furnace"):
    g = f("base", 0.0)
    m, _ = principled("Ita", (g, g, g), f("rough", 0.3), f("spec", 0.5))
    if f("k", 1.0) > 0:
        blendrt(m, use_ita=True, ita_dir=0, ita_width=0.0, ita_contrast=0.0, ita_fiber=f("k", 1.0), ita_spread=math.radians(f("beta", 12)),
                ita_figure=0.0, ita_polish=0.0, ita_mura=0.0, ita_warp=0.0, ita_yase=0.0)
    # 面をオブジェクトの中で傾け、オブジェクトを逆に回して水平に戻す（木目の軸はオブジェクトの X なので、繊維だけが面から傾く）
    tl = math.radians(f("tilt", 0))
    cx, cz = 50 * math.cos(tl), 50 * math.sin(tl)
    o = quad("Ita", [(-cx, -50, cz), (cx, -50, -cz), (cx, 50, -cz), (-cx, 50, cz)], m)
    o.rotation_euler = (0, -tl, 0)
    if mode == "sun":
        ld = bpy.data.lights.new("Sun", "SUN")
        ld.energy, ld.angle = 1.0, math.radians(f("angle", 1.0))
        lo = bpy.data.objects.new("Sun", ld)
        s.collection.objects.link(lo)
        lo.rotation_euler = (-direction(nums[0], nums[1])).to_track_quat("-Z", "Y").to_euler()
        d = direction(nums[2], nums[3])
    else:
        d = direction(nums[0], nums[1])
    cam.type = "ORTHO"
    cam.ortho_scale = f("width", 0.2)
    co.location = d * 5
    co.rotation_euler = d.to_track_quat("Z", "Y").to_euler()
elif mode == "yuka":
    m, _ = principled("Engawa", (0.42, 0.30, 0.19), f("rough", 0.45))
    if not f("plain", 0):
        blendrt(m, use_ita=True, ita_dir=1, **extra("ita_", ("width", "length", "ring", "contrast", "fiber", "spread", "figure", "polish", "path", "mura",
                                                              "warp", "yase")))
    quad("Yuka", [(-0.95, -3, 0), (0.95, -3, 0), (0.95, 3, 0), (-0.95, 3, 0)], m)
    bg.inputs["Color"].default_value = (0.35, 0.5, 1.0, 1)
    bg.inputs["Strength"].default_value = 0.15
    area((0.0, 4.0, 1.0), (0, 0, 0.2), 0.9, 0.9, 60.0, (1.0, 0.75, 0.5))
    a = math.radians(f("az", 0))
    h, dist = f("h", 0.75), f("dist", 2.6)
    co.location = (-math.sin(a) * dist, -math.cos(a) * dist, h)
    co.rotation_euler = (Vector((0, 0.1, 0)) - co.location).to_track_quat("-Z", "Y").to_euler()
    cam.lens = 40
    s.render.resolution_x, s.render.resolution_y = 960, 640
    s.view_settings.view_transform = "AgX"
else:
    m, b = principled("Tsuchikabe", (0.60, 0.50, 0.36), 1.0)
    b.inputs["Diffuse Roughness"].default_value = 1.0
    if not f("plain", 0):
        blendrt(m, use_tsuchi=True, **extra("tsuchi_", ("grain", "relief", "trowel", "mura", "straw", "straw_size")))
    quad("Kabe", [(-0.9, 0, 0), (0.9, 0, 0), (0.9, 0, 1.8), (-0.9, 0, 1.8)], m)
    la = math.radians(f("la", 15))
    area((-2.5 * math.cos(la), -2.5 * math.sin(la), 1.1), (0, 0, 0.9), 0.3, 0.3, 120.0, (1.0, 0.8, 0.6))
    bg.inputs["Color"].default_value = (0.5, 0.65, 1.0, 1)
    bg.inputs["Strength"].default_value = 0.1
    cam.lens = f("lens", 50)
    co.location = (0.15, -f("dist", 1.2), 0.95)
    co.rotation_euler = (Vector((0, 0, 0.9)) - co.location).to_track_quat("-Z", "Y").to_euler()
    s.render.resolution_x, s.render.resolution_y = 960, 640
    s.view_settings.view_transform = "AgX"
bpy.ops.wm.save_as_mainfile(filepath=out)
