# 織物（段階 49）の検証用シーンを作る。
# 使い方: Blender --background --factory-startup --python scenes/make_ori_check_scene.py -- <出力.blend> <形> <場面> [引数...]
#   形      bsdf: 織物の設定（Utsuroi）を入れた平らな板
#           geo: 糸を 1 本ずつ、浮きの形に曲げて並べたメッシュ（糸の中の繊維の層だけを、並んだ経糸だけの設定で描く）
#   場面    sun θ_光 方位_光 θ_視線 方位_視線  黒い空で、サン（強さ 1、角度 1°）を当て、平行投影のカメラで見る。
#                 θ は面の法線（+z）からの角度、方位は +x（経糸の並ぶ向き。緯糸に沿う）から測る（経糸は y の向き）
#           furnace θ_視線 方位_視線  一様な白い空（1）の中で見る
#   残りの引数（key=値）: warp= weft= bend= round= lustre= spread=（度） weave=0 五枚繻子・1 八枚繻子・2 綾・3 平・4 並んだ経糸だけ
#                         thread= pattern= size= base=経糸の明るさ wb=緯糸の明るさ rough= ior= bounces=
import math
import sys

import bpy
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
out, shape, mode = argv[0], argv[1], argv[2]
nums = [float(a) for a in argv[3:] if "=" not in a]
opt = dict(a.split("=") for a in argv[3:] if "=" in a)


def num(k, d):
    return float(opt.get(k, d))


base, wb = num("base", 0.5), num("wb", 0.5)
WW, WF = num("warp", 0.013), num("weft", 0.025)
BEND, ROUND = math.radians(num("bend", 30)), math.radians(num("round", 25))
WEAVE = int(num("weave", 0))
N, STEP = [(5, 2), (8, 3), (4, 1), (2, 1), (1, 1)][WEAVE]
bounces = int(num("bounces", 64))

bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x = s.render.resolution_y = 96
c = s.cycles
c.samples = 1024
c.sample_clamp_direct = c.sample_clamp_indirect = 0.0
c.use_denoising = False
c.max_bounces = c.diffuse_bounces = c.glossy_bounces = c.transmission_bounces = bounces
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
    lo.rotation_euler = (-direction(ti, ai)).to_track_quat("-Z", "Y").to_euler()
else:
    to, ao = nums[:2]
    bgn.inputs["Color"].default_value = (1, 1, 1, 1)
    bgn.inputs["Strength"].default_value = 1.0

cam = bpy.data.cameras.new("C")
cam.type = "ORTHO"
cam.ortho_scale = 40 * max(WW, WF)
cam.clip_end = 1e5
co = bpy.data.objects.new("C", cam)
s.collection.objects.link(co)
d = direction(to, ao)
co.location = d * 400 * WF
co.rotation_euler = (-d).to_track_quat("-Z", "Z" if abs(d.z) < 0.999 else "Y").to_euler()
s.camera = co


def material(name, v, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (v, v, v, 1)
    b.inputs["Roughness"].default_value = num("rough", 0.35)
    b.inputs["IOR"].default_value = num("ior", 1.54)
    b.distribution = "MULTI_GGX"
    g = {"use_ori": 1, "ori_dir": 1, "ori_coord": 0, "ori_uv_scale": 1.0, "ori_warp": WW, "ori_weft": WF, "ori_weave": WEAVE,
         "ori_bend": BEND, "ori_round": ROUND, "ori_lustre": num("lustre", 0.8), "ori_spread": math.radians(num("spread", 10)),
         "ori_thread": int(num("thread", 0)), "ori_pattern": int(num("pattern", 1)), "ori_size": num("size", 1.0),
         "ori_line": num("line", 0.12), "ori_weft_same": 0, "ori_weft_color": [wb, wb, wb], "ori_color": [wb, wb, wb], "ori_yure": num("yure", 0.0), "ori_hata": num("hata", 0.0), "ori_fushi": num("fushi", 0.0)}
    g.update(kw)
    m["blendrt"] = g
    return m


def slope(a, l, bend, tb):
    """シェーダーの ori_bend と同じ: 深さ"""
    bend = min(bend, l)
    q = min(max((l - abs(a)) / bend, 0.0), 1.0)
    if q >= 0.5:
        i = 0.5625 * (1 - q) ** 2
    elif q >= 1 / 3:
        e = 0.5 - q
        i = 0.140625 + 0.5625 * e + 1.3125 * e * e
    else:
        i = 0.2708333 + 1 / 3 - q
    return bend * tb * i


HALF = num("half", 60) * WF   # 板の幅の半分
if shape == "bsdf":
    me = bpy.data.meshes.new("P")
    me.from_pydata([(-HALF, -HALF, 0), (HALF, -HALF, 0), (HALF, HALF, 0), (-HALF, HALF, 0)], [], [(0, 1, 2, 3)])
    me.materials.append(material("Ori", base))
else:
    # 糸を 1 本ずつ作る。縁から下へ、糸の厚さの分の壁を下ろす（隣の糸が沈んだ所で、横が見える）
    TB, TR = math.tan(BEND), math.tan(ROUND)
    H = TB * 0.605 * 1.6 * max(WW, WF) + 0.25 * TR * max(WW, WF)
    verts, faces, uvs, mats = [], [], [], []
    NA, NC = int(num("na", 16)), 8

    def strip(kind, o, a0, l, pitch, width, ext):
        # 糸の軸に沿って a ∈ [−l − ext, l + ext]、幅 c ∈ [−1, 1]。o は浮きの中心（x, y）
        k0 = len(verts)
        tb = TB
        na = max(NA, int(NA * l / pitch))
        rows = [-l - ext + 2 * (l + ext) * i / na for i in range(na + 1)]
        cols = [-1.0] + [-1 + 2 * j / NC for j in range(NC + 1)] + [1.0]
        for a in rows:
            z0 = -slope(a, l, 1.6 * pitch, tb) - max(abs(a) - l, 0.0) * tb
            for j, cc in enumerate(cols):
                z = z0 - 0.25 * width * TR * cc * cc
                if j == 0 or j == len(cols) - 1:
                    z = min(z, -H) - 0.3 * WF
                x, y = (o[0] + 0.5 * width * cc, o[1] + a) if kind == 0 else (o[0] + a, o[1] + 0.5 * width * cc)
                verts.append((x, y, z))
                uvs.append((x, y) if kind == 0 else (y, x))
        W = len(cols)
        for i in range(na):
            for j in range(W - 1):
                q = (k0 + i * W + j, k0 + i * W + j + 1, k0 + (i + 1) * W + j + 1, k0 + (i + 1) * W + j)
                faces.append(q if kind == 0 else q[::-1])
                mats.append(kind)

    ni, nj = int(HALF / WW), int(HALF / WF)
    for i in range(-ni, ni):
        for j in range(-nj - N, nj):
            if (i * STEP - j) % N == 0:
                # 経糸 i は、緯糸 j の次から N − 1 本の上に浮き、j だけ緯糸の下に沈む
                strip(0, ((i + 0.5) * WW, (j + 0.5 * (N + 1)) * WF), 0, 0.5 * (N - 1) * WF, WF, WW, 0.35 * WF)
                strip(1, ((i + 0.5) * WW, (j + 0.5) * WF), 0, 0.5 * WW, WW, WF, 0.35 * WW)
    me = bpy.data.meshes.new("P")
    me.from_pydata(verts, [], faces)
    me.materials.append(material("Warp", base, ori_weave=4, ori_coord=1, ori_round=0.0, ori_bend=0.0, ori_thread=0))
    me.materials.append(material("Weft", wb, ori_weave=4, ori_coord=1, ori_round=0.0, ori_bend=0.0, ori_thread=0))
    me.polygons.foreach_set("material_index", mats)
    uv = me.uv_layers.new(name="UV")
    for lp in me.loops:
        uv.data[lp.index].uv = uvs[lp.vertex_index]
    # 壁との境目は角ばらせ、糸の上の面だけをなめらかにする
    for p in me.polygons:
        j = p.index % (NC + 2)
        p.use_smooth = 0 < j < NC + 1
    me.update()
    me.set_sharp_from_angle(angle=math.radians(50))
me.update()
ob = bpy.data.objects.new("P", me)
s.collection.objects.link(ob)
ob.shadow_terminator_geometry_offset = 0.0
bpy.ops.wm.save_as_mainfile(filepath=out)
