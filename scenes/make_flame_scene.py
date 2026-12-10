# 炎の光源と黒体の光（段階 36）の検証用シーンを作る。
# 使い方: Blender --background --factory-startup --python scenes/make_flame_scene.py -- <出力.blend> <場面> [引数...]
#   view [仰角°]          炎だけを平行投影で見る（12 × 60 mm）。放射輝度は ∫ 発光の密度 dt、画面で積分すると光度になる
#   floor [粗さ] [数]     炎の 10 cm 下の水平な面（反射率 1 の拡散。粗さを書くと金属）を斜め 45° から見る。数は、離れた所に足す
#                         暗い点のライトの数（8 個を超えるとライトツリーで選ぶ）
#   alpha                 floor の面と炎の間に、半分透ける（アルファ 0.5）板を 2 枚置く
#   lamp K                色温度 K の点のライト（1000 W）で照らした、白と 4 色の板
#   emit K                同じ板を、黒体（Blackbody ノード）で光る面で照らす
#   andon                 和紙（拡散反射 0.5・透過 0.35）の箱の中の炎と、白い床（障子越しの光のサンプリングの確かめ）
import math
import os
import sys

import bpy

argv = sys.argv[sys.argv.index("--") + 1:]
out, mode = argv[0], argv[1]
arg = [float(v) for v in argv[2:]]
bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x = s.render.resolution_y = 64
c = s.cycles
c.samples = 1024
c.sample_clamp_direct = c.sample_clamp_indirect = 0.0
c.blur_glossy = 0.0
c.use_denoising = False
c.max_bounces = 0
s.view_settings.view_transform = "Standard"
w = bpy.data.worlds.new("W")
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0, 0, 0, 1)
s.world = w
cam = bpy.data.cameras.new("C")
co = bpy.data.objects.new("C", cam)
s.collection.objects.link(co)
s.camera = co

H, WD, CD, K = 0.045, 0.012, 1.1, 1900.0


def light(name, loc, kind="POINT"):
    l = bpy.data.lights.new(name, kind)
    o = bpy.data.objects.new(name, l)
    o.location = loc
    s.collection.objects.link(o)
    return l, o


def flame(loc):
    l, o = light("Flame", loc)
    l.id_data.bl_system_properties_get(do_create=True)["blendrt"] = {
        "use_flame": True, "flame_height": H, "flame_width": WD, "flame_candela": CD, "flame_temperature": K}
    return o


def mat(name, base=(1, 1, 1), metal=0.0, rough=1.0, alpha=1.0, spec=0.0):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*base, 1)
    b.inputs["Metallic"].default_value = metal
    b.inputs["Roughness"].default_value = rough
    b.inputs["Specular IOR Level"].default_value = spec
    b.inputs["Alpha"].default_value = alpha
    return m


def plane(name, loc, sx, sy, m, rot=(0, 0, 0)):
    bpy.ops.mesh.primitive_plane_add(size=1, location=loc, rotation=rot)
    o = bpy.context.object
    o.name = name
    o.scale = (sx, sy, 1)
    o.data.materials.append(m)
    return o


def ortho(loc, rot, scale):
    cam.type = "ORTHO"
    cam.ortho_scale = scale
    cam.clip_start = 0.001
    co.location, co.rotation_euler = loc, rot


if mode == "view":
    e = math.radians(arg[0] if arg else 0.0)
    flame((0, 0, -H / 2))
    ortho((0, -math.cos(e), math.sin(e)), (math.pi / 2 - e, 0, 0), 0.06)
    s.render.resolution_x = s.render.resolution_y = 256
    plane("Behind", (0, -5, 5), 0.01, 0.01, mat("Black", base=(0, 0, 0)))   # 三角形が 1 つもないと描けない
elif mode in {"floor", "alpha"}:
    flame((0, 0, 0.1))
    m = mat("Metal", metal=1.0, rough=arg[0]) if arg and arg[0] >= 0 else mat("White")
    plane("Floor", (0, 0, 0), 2, 2, m)
    if mode == "alpha":
        plane("Veil1", (0, 0, 0.05), 2, 2, mat("Veil", base=(0, 0, 0), alpha=0.5))
        plane("Veil2", (0, 0, 0.03), 2, 2, mat("Veil2", base=(0, 0, 0), alpha=0.5))
        c.transparent_max_bounces = 16
    for i in range(int(arg[1]) if len(arg) > 1 else 0):
        l, _ = light(f"Dim{i}", (math.cos(i), math.sin(i), 1.5))
        l.energy = 1e-9
    # 斜め 45° から、炎の手前の床を見る（床から目までの間に炎は入らない）
    ortho((0, -0.16 - 1.0, 1.0), (math.pi / 4, 0, 0), 0.3)
elif mode in {"lamp", "emit"}:
    cols = [(1, 1, 1), (0.8, 0.2, 0.1), (0.15, 0.6, 0.2), (0.1, 0.2, 0.7), (0.6, 0.5, 0.35)]
    for i, q in enumerate(cols):
        plane(f"P{i}", (i, 0, 0), 1, 5, mat(f"M{i}", base=q))
    if mode == "lamp":
        l, o = light("Lamp", (2, 0, 30))
        l.energy, l.use_temperature, l.temperature, l.shadow_soft_size = 1e5, True, arg[0], 0.0
    else:
        m = bpy.data.materials.new("BB")
        m.use_nodes = True
        nt = m.node_tree
        nt.nodes.clear()
        e, b, o = (nt.nodes.new(t) for t in ("ShaderNodeEmission", "ShaderNodeBlackbody", "ShaderNodeOutputMaterial"))
        b.inputs[0].default_value = arg[0]
        e.inputs["Strength"].default_value = 50.0
        nt.links.new(b.outputs[0], e.inputs[0])
        nt.links.new(e.outputs[0], o.inputs[0])
        plane("Lamp", (2, 0, 30), 4, 4, m, (math.pi, 0, 0))
    ortho((2, 0, 20), (0, 0, 0), 5)
    s.render.resolution_x, s.render.resolution_y = 50, 10
elif mode == "andon":
    c.max_bounces = c.diffuse_bounces = c.transmission_bounces = 8
    flame((0, 0, 0.1))
    m = bpy.data.materials.new("Paper")
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.clear()
    d, t, x, o = (nt.nodes.new(k) for k in ("ShaderNodeBsdfDiffuse", "ShaderNodeBsdfTranslucent", "ShaderNodeMixShader", "ShaderNodeOutputMaterial"))
    d.inputs[0].default_value, t.inputs[0].default_value = (1, 1, 1, 1), (0.7, 0.7, 0.7, 1)
    nt.links.new(d.outputs[0], x.inputs[1])
    nt.links.new(t.outputs[0], x.inputs[2])
    nt.links.new(x.outputs[0], o.inputs[0])
    for k in range(4):
        a = k * math.pi / 2
        plane(f"Paper{k}", (0.12 * math.cos(a), 0.12 * math.sin(a), 0.2), 0.36, 0.24, m, (0, math.pi / 2, a))
    plane("Floor", (0, 0, 0), 6, 6, mat("White", base=(0.5,) * 3))
    plane("Wall", (0, 1.0, 1.0), 6, 6, mat("Wall", base=(0.5,) * 3), (math.pi / 2, 0, 0))
    co.location, co.rotation_euler = (0.0, -2.0, 0.8), (math.radians(76), 0, 0)
    cam.lens = 35
    s.render.resolution_x, s.render.resolution_y = 160, 120
    c.samples = 256
else:
    raise SystemExit(f"場面 {mode} はありません")
bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(out))
