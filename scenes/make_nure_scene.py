# 濡れた面（段階 42）の検証用シーンを作る。
# 使い方: Blender --background --factory-startup --python scenes/make_nure_scene.py -- <出力.blend> <場面> [角度...] [key=値...]
#   場面    furnace θ_視線          一様な白い空（1）の中で見る（明るさ = その向きの反射の和）。平行投影
#           sun θ_光 φ_光 θ_視線 φ_視線   黒い空で、サン（強さ 1、角度 angle= 度）を当てる
#           ishi    乾いた石・乾きかけの石・濡れた石を並べる
#           mizu    砂利のない土の庭の水たまり（雨の波紋つき）を、低い所から見る
#   key=値  amount= patch= soak= smooth= rough= puddle= puddle_size=  濡れの設定（nure_ を省いたもの）
#           rain= drop= height=  雨の設定  base=面の色（灰色） spec=スペキュラー width=写す幅（m） res=画素数 rgb=1 でスペクトルを切る
#           dry=1 で濡れの設定を入れない  frame=フレーム
import math
import sys

import bpy
from mathutils import Vector, noise

argv = sys.argv[sys.argv.index("--") + 1:]
out, mode = argv[0], argv[1]
nums = [float(a) for a in argv[2:] if "=" not in a]
opt = dict(a.split("=") for a in argv[2:] if "=" in a)
f = lambda k, d: float(opt.get(k, d))

bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x = s.render.resolution_y = int(f("res", 64))
s.frame_set(int(f("frame", 1)))
c = s.cycles
c.samples = 1024
c.sample_clamp_direct = c.sample_clamp_indirect = 0.0
c.use_denoising = False
c.max_bounces = c.diffuse_bounces = c.glossy_bounces = 32
c.blur_glossy = 0.0
s.view_settings.view_transform = "Standard"
KEYS = ("amount", "patch", "soak", "smooth", "rough", "puddle", "puddle_size")
nure = {"nure_" + k: f(k, 0) for k in KEYS if k in opt}


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


if not f("rgb", 0):
    blendrt(s, use_spectral=True)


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
    return m


def bump(m, scale, dist, color=None):
    """細かい凹凸（Noise → Bump）。color があれば、同じ雑音で色も変える"""
    nt = m.node_tree
    b = nt.nodes["Principled BSDF"]
    tc, nz, bp = nt.nodes.new("ShaderNodeTexCoord"), nt.nodes.new("ShaderNodeTexNoise"), nt.nodes.new("ShaderNodeBump")
    nz.inputs["Scale"].default_value, nz.inputs["Detail"].default_value = scale, 6.0
    bp.inputs["Strength"].default_value, bp.inputs["Distance"].default_value = 1.0, dist
    nt.links.new(tc.outputs["Object"], nz.inputs["Vector"])
    nt.links.new(nz.outputs["Fac"], bp.inputs["Height"])
    nt.links.new(bp.outputs["Normal"], b.inputs["Normal"])
    if color:
        r = nt.nodes.new("ShaderNodeValToRGB")
        r.color_ramp.elements[0].position, r.color_ramp.elements[1].position = 0.35, 0.65
        r.color_ramp.elements[0].color = (*b.inputs["Base Color"].default_value[:3], 1)
        r.color_ramp.elements[1].color = (*color, 1)
        nt.links.new(nz.outputs["Fac"], r.inputs["Fac"])
        nt.links.new(r.outputs["Color"], b.inputs["Base Color"])


def quad(name, x, y, z, m):
    me = bpy.data.meshes.new(name)
    me.from_pydata([(-x, -y, z), (x, -y, z), (x, y, z), (-x, y, z)], [], [(0, 1, 2, 3)])
    me.materials.append(m)
    o = bpy.data.objects.new(name, me)
    s.collection.objects.link(o)
    return o


w = bpy.data.worlds.new("W")
w.use_nodes = True
bg = w.node_tree.nodes["Background"]
bg.inputs["Color"].default_value = (1, 1, 1, 1)
bg.inputs["Strength"].default_value = 0.0 if mode == "sun" else 1.0
s.world = w
if f("rain", 0):
    blendrt(w, use_rain=True, rain_rate=f("rain", 0), rain_drop=f("drop", 2.0), rain_height=f("height", 0.0))
cam = bpy.data.cameras.new("Cam")
co = bpy.data.objects.new("Cam", cam)
s.collection.objects.link(co)
s.camera = co

if mode in ("furnace", "sun"):
    g = f("base", 0.4)
    m = principled("Men", (g, g, g), 1.0, f("spec", 0.0))
    if not f("dry", 0):
        blendrt(m, use_nure=True, **{"nure_amount": 1.0, "nure_soak": 0.0, "nure_rough": 0.02, **nure})
    quad("Men", 50, 50, 0, m)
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
    nt = w.node_tree
    sky = nt.nodes.new("ShaderNodeTexSky")
    sky.sky_type = "MULTIPLE_SCATTERING"
    sky.sun_elevation, sky.sun_rotation = math.radians(12.0), math.radians(-40.0)
    nt.links.new(sky.outputs["Color"], bg.inputs["Color"])
    bg.inputs["Strength"].default_value = 0.12
    tsuchi = principled("Tsuchi", (0.17, 0.12, 0.075), 0.9)
    bump(tsuchi, 30.0, 0.006, (0.26, 0.19, 0.12))
    blendrt(tsuchi, spec_shape=5)
    if mode == "mizu":
        if not f("dry", 0):
            blendrt(tsuchi, use_nure=True, **{"nure_soak": 0.4, "nure_puddle": 0.4, "nure_puddle_size": 0.5, **nure})
        quad("Niwa", 20, 20, 0, tsuchi)
        target = Vector((0, 0.6, 0))
        co.location = (0, -1.9, 0.9)
    else:
        quad("Niwa", 20, 20, 0, tsuchi)
        target = Vector((0, 0.0, 0.12))
        co.location = (0, -2.6, 1.0)
    for i in range(3):
        if mode == "mizu" and i != 1:
            continue
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=6, radius=0.34, location=((i - 1) * 0.85, 0.9 if mode == "mizu" else 0.0, 0.03))
        o = bpy.context.object
        for v in o.data.vertices:
            p = v.co.copy()
            v.co = p * (1 + 0.35 * noise.noise(p * 3.0 + Vector((i * 0.0, 0, 5))) + 0.08 * noise.noise(p * 11.0))
            v.co.z = min(v.co.z, 0.16 + 0.02 * noise.noise(p * 6.0)) if v.co.z > 0 else v.co.z
        for q in o.data.polygons:
            q.use_smooth = True
        m = principled(f"Ishi{i}", (0.20, 0.20, 0.19), 0.7)
        bump(m, 60.0, 0.0015, (0.42, 0.41, 0.38))
        if mode == "mizu":
            i = 2
        if i:
            blendrt(m, use_nure=True, nure_amount=0.35 if i == 1 else 1.0, nure_soak=0.3, nure_patch=0.12)
            if i == 2:
                blendrt(m, **nure)
        o.data.materials.append(m)
    s.render.resolution_x, s.render.resolution_y = 1080, 720
    cam.lens = 36
    co.rotation_euler = (target - co.location).to_track_quat("-Z", "Y").to_euler()
    c.use_denoising = True
    s.view_settings.view_transform = "AgX"
    s.view_settings.exposure = f("ev", 0.0)
bpy.ops.wm.save_as_mainfile(filepath=out)
