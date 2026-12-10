# スペクトルレンダリング（段階 32）の検証用シーンを作る。
# 使い方: Blender --background --factory-startup --python scenes/make_spectral_scene.py -- <出力.blend> <場面> [引数...]
#   sphere r g b [バウンス]  積分球: 内側が拡散反射率 (r, g, b) で、明るさ 1 の白で光る球の中から見る。
#                           どの点の放射輝度も波長ごとに 1 / (1 − ρ(λ))（バウンスの上限 n なら Σ_{k≤n} ρ^k）
#   film 厚さ(nm) [metal]  一様な白い空の中の、薄膜つきの球（粗さ 0.2）。metal なら金色の金属、なければ黒い誘電体
#                          （スペキュラーだけ）
#   sky 太陽の高さ(°) [円盤 0/1] [single]  Sky Texture（Multiple / Single Scattering）の空だけ。太陽の反対の向きを
#                          画角 90° で見る（段階 35）
#   plate 太陽の高さ(°) r g b [形]  その空と太陽の下に置いた、拡散反射率 (r, g, b) の水平な板を真上から見る。
#                          形は素材の分光反射率（1 和紙, 2 い草, 3 木, 4 土, 5 苔・葉。段階 35）
#   sphere の最後に形の番号も書ける（バウンスの後）
import math
import sys

import bpy

argv = sys.argv[sys.argv.index("--") + 1:]
out, mode = argv[0], argv[1]
bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x = s.render.resolution_y = 64
c = s.cycles
c.samples = 1024
c.sample_clamp_direct = c.sample_clamp_indirect = 0.0
c.use_denoising = False
s.view_settings.view_transform = "Standard"

w = bpy.data.worlds.new("W")
w.use_nodes = True
bg = w.node_tree.nodes["Background"]
s.world = w

cam = bpy.data.cameras.new("C")
co = bpy.data.objects.new("C", cam)
s.collection.objects.link(co)
s.camera = co

if mode == "sphere":
    rho = [float(v) for v in argv[2:5]]
    nb = int(argv[5]) if len(argv) > 5 else 1024
    c.max_bounces = c.diffuse_bounces = nb
    c.glossy_bounces = c.transmission_bounces = 0
    bg.inputs["Color"].default_value = (0, 0, 0, 1)
    bpy.ops.mesh.primitive_uv_sphere_add(segments=64, ring_count=32, radius=1.0)
    sp = bpy.context.object
    bpy.ops.object.shade_smooth()
    m = bpy.data.materials.new("Wall")
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.clear()
    o = nt.nodes.new("ShaderNodeOutputMaterial")
    d = nt.nodes.new("ShaderNodeBsdfDiffuse")
    d.inputs["Color"].default_value = (*rho, 1)
    e = nt.nodes.new("ShaderNodeEmission")
    e.inputs["Strength"].default_value = 1.0
    a = nt.nodes.new("ShaderNodeAddShader")
    nt.links.new(d.outputs[0], a.inputs[0])
    nt.links.new(e.outputs[0], a.inputs[1])
    nt.links.new(a.outputs[0], o.inputs[0])
    sp.data.materials.append(m)
    if len(argv) > 6:
        m["blendrt"] = {"spec_shape": int(argv[6])}
    co.location = (0, 0, 0)
    co.rotation_euler = (1.3, 0, 0.4)
elif mode == "film":
    t = float(argv[2])
    c.max_bounces = 8
    bg.inputs["Color"].default_value = (1, 1, 1, 1)
    bpy.ops.mesh.primitive_uv_sphere_add(segments=64, ring_count=32, radius=1.0)
    bpy.ops.object.shade_smooth()
    m = bpy.data.materials.new("Film")
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    if len(argv) > 3 and argv[3] == "metal":
        p.inputs["Base Color"].default_value = (0.9, 0.6, 0.25, 1)
        p.inputs["Metallic"].default_value = 1.0
    else:
        p.inputs["Base Color"].default_value = (0, 0, 0, 1)
    p.inputs["Roughness"].default_value = 0.2
    p.inputs["Thin Film Thickness"].default_value = t
    p.inputs["Thin Film IOR"].default_value = 1.33
    bpy.context.object.data.materials.append(m)
    co.location = (0, -3.2, 0)
    co.rotation_euler = (1.5708, 0, 0)
    cam.lens = 85
elif mode in ("sky", "plate"):
    el = math.radians(float(argv[2]))
    sky = w.node_tree.nodes.new("ShaderNodeTexSky")
    single = mode == "sky" and "single" in argv
    sky.sky_type = "SINGLE_SCATTERING" if single else "MULTIPLE_SCATTERING"
    sky.sun_elevation = el
    sky.sun_rotation = 0.0    # +y の向き
    sky.sun_disc = mode == "plate" or (len(argv) > 3 and argv[3] == "1")
    w.node_tree.links.new(sky.outputs["Color"], bg.inputs["Color"])
    if mode == "sky":
        cam.angle = math.radians(90)
        bpy.ops.mesh.primitive_plane_add(size=0.01, location=(0, 0, -100))   # 形がないと描けないので、見えない所に置く
        co.rotation_euler = (math.radians(90 + 46), 0, math.radians(180))   # −y を、仰角 1°〜91° の範囲で見る
    else:
        bpy.ops.mesh.primitive_plane_add(size=2)
        m = bpy.data.materials.new("Plate")
        m.use_nodes = True
        nt = m.node_tree
        nt.nodes.clear()
        o = nt.nodes.new("ShaderNodeOutputMaterial")
        d = nt.nodes.new("ShaderNodeBsdfDiffuse")
        d.inputs["Color"].default_value = (*[float(v) for v in argv[3:6]], 1)
        nt.links.new(d.outputs[0], o.inputs[0])
        bpy.context.object.data.materials.append(m)
        if len(argv) > 6:
            m["blendrt"] = {"spec_shape": int(argv[6])}
        cam.type = "ORTHO"
        cam.ortho_scale = 1.0
        co.location = (0, 0, 2)
bpy.ops.wm.save_as_mainfile(filepath=out)
