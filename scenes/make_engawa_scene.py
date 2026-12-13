# 段階 69（風化した縁板）の確かめ用シーン: 桂離宮の古書院の縁のような、雨と日と足で早材が削れ、晩材が浮いた縁板を、曇りの空の下で見る。
# 縁の外側の 1 間を、軒（2.6 m の高さ、縁の内側 1 m を覆う）の下に置き、縁に立って外へ向かって板の長さに沿って見下ろす。
# 使い方: Blender --background --factory-startup --python scenes/make_engawa_scene.py [-- 出力.blend [atarashii] [standard]]
#   atarashii  風化を入れない（段階 68 までと同じ板。杢だけ 0.5°）
#   standard   表示を Standard にする（写真と明るさの比を比べるとき）
import math
import os
import sys

import bpy

here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def principled(name, color, rough):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    return m


def box(name, x0, x1, y0, y1, z0, z1, mat):
    """軸に沿った直方体。原点は真ん中（板の割り付けと木目の基準）"""
    c = ((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2)
    v = [(x - c[0], y - c[1], z - c[2]) for z in (z0, z1) for y in (y0, y1) for x in (x0, x1)]
    f = [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)]
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    me.materials.append(mat)
    ob = bpy.data.objects.new(name, me)
    ob.location = c
    sc.collection.objects.link(ob)
    return ob


KEN = 1.91
atarashii = "atarashii" in args
# 縁板: 幅 25 cm・長さ 2 間の板。風化した板は、色の濃い古材で、つやはない
if atarashii:
    en = principled("Engawa", (0.40, 0.23, 0.11), 0.45)
    blendrt(en, use_ita=True, ita_dir=1, ita_width=0.25, ita_length=2 * KEN, ita_ring=0.003, ita_contrast=0.4, ita_polish=0.95, ita_path=0.8,
            ita_mura=0.5, ita_warp=math.radians(0.35), ita_yase=6e-6, ita_figure=math.radians(0.5))
else:
    # 書院の庭に開いた縁（make_shoin_scene.py の niwa_ki）と同じ値
    en = principled("Engawa", (0.45, 0.18, 0.12), 0.7)
    blendrt(en, use_ita=True, ita_dir=1, ita_width=0.25, ita_length=2 * KEN, ita_ring=0.007, ita_contrast=0.5, ita_fiber=0.1, ita_polish=0.2,
            ita_mura=0.3, ita_warp=math.radians(0.3), ita_yase=0.0008, ita_figure=math.radians(0.5), ita_bleach=1.0, ita_dirt=1.0, ita_knots=2.0,
            ita_gap=0.003)
box("Engawa", 0.0, 2.0, -1.0, 6.0, -0.05, 0.0, en)
# 軒（縁の内側 1 m を覆う）と、奥の壁（板の色）
noki = principled("Noki", (0.10, 0.07, 0.05), 0.8)
box("Noki", -1.0, 1.0, -1.5, 6.5, 2.6, 2.7, noki)
box("Kabe", -1.2, -1.0, -1.5, 6.5, -0.5, 2.6, noki)
# 庭の地面（苔）
niwa = principled("Niwa", (0.10, 0.13, 0.06), 0.9)
box("Niwa", -5.0, 30.0, -10.0, 30.0, -0.7, -0.6, niwa)

# 曇りの空: 一様な明るさの空（Sky Texture は晴れの空なので使わない）
w = bpy.data.worlds.new("Kumori")
sc.world = w
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.85, 0.87, 0.9, 1)
w.node_tree.nodes["Background"].inputs["Strength"].default_value = 1.0
blendrt(sc, use_spectral=True)

cam = bpy.data.cameras.new("Cam")
cam.lens = 30.0
co = bpy.data.objects.new("Cam", cam)
sc.collection.objects.link(co)
co.location = (0.55, -0.6, 1.45)
co.rotation_euler = (math.radians(52), 0, math.radians(-6))
sc.camera = co
sc.render.resolution_x, sc.render.resolution_y = 800, 800
sc.cycles.samples = 256
sc.view_settings.view_transform = "Standard" if "standard" in args else "AgX"
sc.view_settings.exposure = 0.0
bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(args[0] if args and args[0].endswith(".blend") else os.path.join(here, "../out/engawa.blend")))
