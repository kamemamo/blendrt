# い草（段階 34）の検証用シーンを作る。
# 使い方: Blender --background --factory-startup --python scenes/make_igusa_scene.py -- <出力.blend> <形> <場面> [引数...]
#   形      bsdf: い草の設定（blendrt）を入れた平らな板 / geo: 本当の円柱（半径 r の莖を n 本、接して並べたメッシュ）
#           flat: い草の設定のない平らな板（ふつうの Principled）
#           README の段階 34 の表は r=0.01・pieces=25 で測った
#   場面    sun θ_光 方位_光 θ_視線 方位_視線  黒い空で、サン（強さ 1、角度 1°）を当て、平行投影のカメラで見る。
#                 θ は面の法線（+z）からの角度、方位は +x（莖の並ぶ向き）から測る（莖は y の向き）
#           furnace θ_視線 方位_視線  一様な白い空（1）の中で見る
#           wall θ_視線 方位_視線  黒い空で、+x の側に立つ光る壁（障子の代わり。r = 1 mm のとき x = 2 m、高さ 1.5 m）で照らす
#   残りの引数（key=値）: base=ベースカラー（灰色） rough=ラフネス ior=IOR ms=0/1（多重散乱の GGX）
#                         bounces=最大の跳ね返り（既定 64。0 = 直接光だけ） seg=円柱の角の数（既定 64）
#                         r=莖の半径（既定 1 mm。カメラの範囲も合わせる） n=莖の数（既定 250）
#                         pieces=長さの向きの分け方（既定 25。1 なら長さ 5 m・幅 1 mm（r=0.01）の細長い三角形になり、
#                         影の光線の出発点のずらしを確かめられる）
import math
import sys

import bpy
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
out, shape, mode = argv[0], argv[1], argv[2]
nums = [float(a) for a in argv[3:] if "=" not in a]
opt = dict(a.split("=") for a in argv[3:] if "=" in a)
base = float(opt.get("base", 0.5))
rough = float(opt.get("rough", 0.35))
ior = float(opt.get("ior", 1.5))
ms = int(opt.get("ms", 1))
bounces = int(opt.get("bounces", 64))

bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x = s.render.resolution_y = 96
c = s.cycles
c.samples = 1024
c.sample_clamp_direct = c.sample_clamp_indirect = 0.0
c.use_denoising = False
c.max_bounces = bounces
c.diffuse_bounces = c.glossy_bounces = c.transmission_bounces = bounces
c.blur_glossy = 0.0
s.view_settings.view_transform = "Standard"


def direction(theta, az):
    t, a = math.radians(theta), math.radians(az)
    return Vector((math.sin(t) * math.cos(a), math.sin(t) * math.sin(a), math.cos(t)))


w = bpy.data.worlds.new("W")
w.use_nodes = True
bgn = w.node_tree.nodes["Background"]
s.world = w
if mode == "sun":
    ti, ai, to, ao = nums[:4]
    bgn.inputs["Strength"].default_value = 0.0
    ld = bpy.data.lights.new("Sun", "SUN")
    ld.energy = 1.0
    ld.angle = math.radians(1.0)
    lo = bpy.data.objects.new("Sun", ld)
    s.collection.objects.link(lo)
    # サンは -Z の向きに照らす: -Z をサンの向き（面から光源へ）と逆にそろえる
    lo.rotation_euler = (-direction(ti, ai)).to_track_quat("-Z", "Y").to_euler()
elif mode == "wall":
    # 障子のような、+x の側に立つ光る壁（x = 2 m、高さ 0〜1.5 m、幅 4 m、明るさ 1。莖の半径 1 mm のとき）。空は黒
    to, ao = nums[:2]
    bgn.inputs["Strength"].default_value = 0.0
    em = bpy.data.materials.new("Wall")
    em.use_nodes = True
    nt = em.node_tree
    nt.nodes.remove(nt.nodes["Principled BSDF"])
    e = nt.nodes.new("ShaderNodeEmission")
    e.inputs["Strength"].default_value = 1.0
    nt.links.new(e.outputs[0], nt.nodes["Material Output"].inputs["Surface"])
    wm = bpy.data.meshes.new("Wall")
    k = 1000 * float(opt.get("r", 0.001))   # 莖の半径に合わせて大きさを変える
    wm.from_pydata([(2 * k, -2 * k, 0), (2 * k, -2 * k, 1.5 * k), (2 * k, 2 * k, 1.5 * k), (2 * k, 2 * k, 0)], [], [(0, 1, 2, 3)])
    wm.materials.append(em)
    wo_ = bpy.data.objects.new("Wall", wm)
    s.collection.objects.link(wo_)
else:
    to, ao = nums[:2]
    bgn.inputs["Color"].default_value = (1, 1, 1, 1)
    bgn.inputs["Strength"].default_value = 1.0

# 平行投影のカメラ: 原点を向きの (θ_視線, 方位_視線) の側から見る
cam = bpy.data.cameras.new("C")
cam.type = "ORTHO"
cam.ortho_scale = 80 * float(opt.get("r", 0.001))
co = bpy.data.objects.new("C", cam)
s.collection.objects.link(co)
d = direction(to, ao)
co.location = d * 3000 * float(opt.get("r", 0.001))
co.rotation_euler = (-d).to_track_quat("-Z", "Z" if abs(d.z) < 0.999 else "Y").to_euler()
s.camera = co

# 莖の表面（Principled）
m = bpy.data.materials.new("Igusa")
m.use_nodes = True
b = m.node_tree.nodes["Principled BSDF"]
b.inputs["Base Color"].default_value = (base, base, base, 1)
b.inputs["Roughness"].default_value = rough
b.inputs["IOR"].default_value = ior
b.distribution = "MULTI_GGX" if ms else "GGX"

R = float(opt.get("r", 0.001))   # 莖の半径
N = int(opt.get("n", 250))   # 莖の数
HALF = N * R   # 並べた幅の半分（0.25 m）
PIECES = int(opt.get("pieces", 25))   # 長さの向きの分け方
if shape in ("bsdf", "flat"):
    me = bpy.data.meshes.new("P")
    g = [-HALF + 2 * HALF * j / PIECES for j in range(PIECES + 1)]
    verts = [(x, y, 2 * R) for y in g for x in g]
    W = PIECES + 1
    faces = [(j * W + i, j * W + i + 1, (j + 1) * W + i + 1, (j + 1) * W + i) for j in range(PIECES) for i in range(PIECES)]
    me.from_pydata(verts, [], faces)
if shape == "bsdf":
    m["blendrt"] = {"use_igusa": 1, "igusa_dir": 1, "igusa_diameter": 2 * R, "igusa_me": 0.015,
                    "igusa_depth": 0.0, "igusa_var": 0.0, "igusa_yure": 0.0}
elif shape == "geo":
    # 半径 R の円柱を、軸を y にして x の向きに 2R おきに並べる（なめらかな法線、64 角形）
    K = int(opt.get("seg", 64))
    verts, faces = [], []
    for i in range(N):
        x0 = -HALF + R + 2 * R * i
        o = len(verts)
        W = PIECES + 1
        for k in range(K):
            a = 2 * math.pi * k / K
            for j in range(W):
                verts.append((x0 + R * math.sin(a), -HALF + 2 * HALF * j / PIECES, R + R * math.cos(a)))
        for k in range(K):
            k2 = (k + 1) % K
            for j in range(PIECES):
                faces.append((o + W * k + j, o + W * k2 + j, o + W * k2 + j + 1, o + W * k + j + 1))
    me = bpy.data.meshes.new("P")
    me.from_pydata(verts, [], faces)
    me.shade_smooth()
    # 莖の下の黒い床（莖が接しているので見えないはず）
    fm = bpy.data.materials.new("Black")
    fm.use_nodes = True
    fm.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0, 0, 0, 1)
    fm.node_tree.nodes["Principled BSDF"].inputs["Roughness"].default_value = 1.0
    fm.node_tree.nodes["Principled BSDF"].inputs["Specular IOR Level"].default_value = 0.0
    fl = bpy.data.meshes.new("F")
    F = 4 * HALF
    fl.from_pydata([(-F, -F, -1e-5), (F, -F, -1e-5), (F, F, -1e-5), (-F, F, -1e-5)], [], [(0, 1, 2, 3)])
    fo = bpy.data.objects.new("F", fl)
    s.collection.objects.link(fo)
    fl.materials.append(fm)
me.update()
ob = bpy.data.objects.new("P", me)
s.collection.objects.link(ob)
# 円柱のメッシュ: Shadow Terminator の Geometry Offset（既定 0.1）を切る。低い光で影の光線の出発点がずれて、隣の莖の
# 影の境目が動く（解析解より明るくなる）
ob.shadow_terminator_geometry_offset = 0.0
me.materials.append(m)
bpy.ops.wm.save_as_mainfile(filepath=out)
