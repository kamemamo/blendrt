"""ハロ（段階 78）の見本と、検証用シーン。

使い方:
  Blender --background --factory-startup --python scenes/make_halo_scene.py -- out.blend [check|check_par|check_sun|tsuki] [nohalo] [noext]

check:     昼の空（太陽の高さ 20°、+Y の向き）を、高さ 2 m から太陽に向けて、横 100° の画角で見る。向きのばらばらな結晶だけ
           （1/km、層は 0〜50 m）で、22° と 46° のハロ。tools/halo_check.py で、nohalo を付けて描いたものとの差を、
           結晶の量 × 表の値 × 太陽の放射照度 × 層の中の長さ と比べる（RGB で描く）。
check_par: check の結晶を、水平にそろった板（1/km、傾き 0.5°、厚さ 0.2）に替えたもの。幻日と幻日環。
check_sun: 太陽を画角 2° で見る（tools/halo_check.py で、太陽の放射照度を出す）。
noext:     結晶で弱まる光（段階 79）を使わない（ハロは、カメラまでと円盤からの道を自分で弱める）。check_sun を noext と付けないもので
           描いて、太陽の円盤の比を exp(−結晶の量 × 1.655 × 層の中の長さ) と比べれば、結晶で弱まる光を確かめられる。
tsuki:     雪の野原の夜。月（満月、高さ 25°）のまわりに 22° のハロと幻月が出る。手前に街灯を 1 本立てる（スペクトルで描く）。
"""
import math
import sys

import bpy

argv = sys.argv[sys.argv.index("--") + 1:]
out = argv[0]
mode = argv[1] if len(argv) > 1 else "check"
nohalo = "nohalo" in argv[2:]
noext = "noext" in argv[2:]

bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.view_settings.view_transform = "Standard"


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


w = bpy.data.worlds.new("Sora")
sc.world = w
w.use_nodes = True
nt = w.node_tree
sky = nt.nodes.new("ShaderNodeTexSky")
sky.sky_type = "MULTIPLE_SCATTERING"
sky.sun_disc = True
sky.sun_rotation = 0.0     # +Y の向き
nt.links.new(sky.outputs["Color"], nt.nodes["Background"].inputs["Color"])

cam = bpy.data.objects.new("Camera", bpy.data.cameras.new("Camera"))
sc.collection.objects.link(cam)
sc.camera = cam
cam.data.sensor_fit = "HORIZONTAL"
cam.data.sensor_width = 36.0

if mode in ("check", "check_par", "check_sun"):
    EL = 20.0
    sky.sun_elevation = math.radians(EL)
    if mode == "check_par":
        blendrt(w, use_kouchu=True, kouchu_density=1.0, kouchu_tilt=0.5, kouchu_thick=0.2, kouchu_kira=0.0)
    else:
        blendrt(w, use_kouchu=True, kouchu_density=0.0, kouchu_kira=1.0, kouchu_kira_size=0.3, kouchu_kira_range=2.0)
    blendrt(w, kouchu_bottom=0.0, kouchu_top=50.0, kouchu_range=3000.0, kouchu_halo=not nohalo)
    sc.render.resolution_x, sc.render.resolution_y = (64, 64) if mode == "check_sun" else (200, 200)
    cam.location = (0.0, 0.0, 2.0)
    cam.rotation_euler = (math.radians(90.0 + EL), 0.0, 0.0)
    # 画角: 横 100°（check_sun は 2°）
    cam.data.lens = 18.0 / math.tan(math.radians(1.0 if mode == "check_sun" else 50.0))
    # 形がないと描けないので、見えない所に小さな板を置く
    bpy.ops.mesh.primitive_plane_add(size=0.01, location=(0, 0, -100))
elif mode == "tsuki":
    # 月: 向きは Sky Texture の太陽の向き（高さ 25°、+Y）、満月
    sky.sun_elevation = math.radians(25.0)
    blendrt(w, use_moon=True, moon_auto=False, moon_age=15.0)
    blendrt(sc, use_night_eye=True, night_eye=0.5)
    # 冷え込んだ夜の、地面の近くの結晶: 水平にそろった板（光柱・幻月）と、向きのばらばらな結晶（ハロ・きらめき）
    # 量は、層の中を斜めに抜けても光があまり弱まらない程度（結晶で弱まる分は、まだ数えない）
    blendrt(w, use_kouchu=True, kouchu_density=3.0, kouchu_tilt=0.5, kouchu_bottom=0.0, kouchu_top=150.0, kouchu_range=3000.0,
            kouchu_thick=0.2, kouchu_kira=1.5, kouchu_kira_size=0.3, kouchu_kira_range=30.0, kouchu_halo=not nohalo)
    sc.view_settings.view_transform = "AgX"
    sc.view_settings.exposure = 10.5
    sc.render.resolution_x, sc.render.resolution_y = 1280, 720
    cam.location = (0.0, 0.0, 1.6)
    cam.rotation_euler = (math.radians(90.0 + 17.0), 0.0, 0.0)
    cam.data.lens = 18.0 / math.tan(math.radians(42.0))
    # 雪の野原
    bpy.ops.mesh.primitive_plane_add(size=4000.0, location=(0, 0, 0))
    yuki = bpy.data.materials.new("Yuki")
    yuki.use_nodes = True
    bsdf = yuki.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Base Color"].default_value = (0.9, 0.92, 0.95, 1.0)
    bsdf.inputs["Roughness"].default_value = 0.8
    bpy.context.object.data.materials.append(yuki)
    # 遠くの黒い林（地平線の目安）
    hayashi = bpy.data.materials.new("Hayashi")
    hayashi.use_nodes = True
    hayashi.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.02, 0.025, 0.02, 1.0)
    for i in range(40):
        x = -900.0 + 45.0 * i
        h = 14.0 + 6.0 * math.sin(i * 1.7) + 4.0 * math.sin(i * 0.53)
        bpy.ops.mesh.primitive_cone_add(vertices=8, radius1=4.0 + 1.5 * math.sin(i * 2.3), depth=h, location=(x, 700.0 + 30.0 * math.sin(i), h / 2))
        bpy.context.object.data.materials.append(hayashi)
    # 手前の街灯（白い LED、高さ 7 m、下を照らす。光束 7000 lm ほど）
    l = bpy.data.lights.new("Gaito", "SPOT")
    l.energy = 10.0
    l.spot_size = math.radians(140.0)
    l.spot_blend = 0.3
    l.shadow_soft_size = 0.15
    l.color = (1.0, 0.95, 0.88)
    o = bpy.data.objects.new("Gaito", l)
    o.location = (-9.0, 24.0, 7.0)
    sc.collection.objects.link(o)
    bpy.ops.mesh.primitive_cylinder_add(vertices=12, radius=0.08, depth=7.2, location=(-9.3, 24.0, 3.6))
    hashira = bpy.data.materials.new("Hashira")
    hashira.use_nodes = True
    hashira.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.08, 0.08, 0.08, 1.0)
    bpy.context.object.data.materials.append(hashira)
    sc.render.film_transparent = False

if noext:
    blendrt(w, kouchu_ext=False)
bpy.ops.wm.save_as_mainfile(filepath=out)
print("書き出し", out)
