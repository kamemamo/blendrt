# 玉ボケの違いを見る場面（段階 108）: 手前の湯のみと、うしろの小さな灯（発光する球）の群れ。
# 使い方: Blender --background --factory-startup --python scenes/make_bokeh_scene.py -- <出力.blend> <レンズの番号> <焦点距離> <F 値> [場面]
#   レンズの番号: 0 薄いレンズ, 1 ダブルガウス, 6 トリプレット, 7 ペッツバール型, 8 単玉ソフト, 10 非球面（アドオンの選択肢と同じ）
#   場面: yoru（既定）, glass（確かめる用: 分散のあるガラスの球を足す）,
#         tama（段階 112: 小さな灯をまばらに置き、ボケの中の模様を見る）
# カメラの距離は焦点距離に比例させて、湯のみがいつも同じ大きさに写るようにする
import math
import random
import sys

import bpy

a = sys.argv[sys.argv.index("--") + 1:]
out, kind, focal, fno = a[0], int(a[1]), float(a[2]), float(a[3])
mode = a[4] if len(a) > 4 else "yoru"
random.seed(4)
bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x, s.render.resolution_y = 960, 640
s.cycles.samples = 512
s.cycles.sample_clamp_indirect = 0
s.view_settings.view_transform = "AgX"
w = bpy.data.worlds.new("W")
s.world = w
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.010, 0.014, 0.030, 1)


def mat(name, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    for k, v in kw.items():
        p.inputs[k.replace("_", " ")].default_value = v
    return m


def ball(p, r, m):
    bpy.ops.mesh.primitive_uv_sphere_add(segments=24, ring_count=12, radius=r, location=p)
    o = bpy.context.object
    bpy.ops.object.shade_smooth()
    o.data.materials.append(m)


# 湯のみ（断面を回す）
prof = [(0, 0), (0.026, 0), (0.028, 0.006), (0.034, 0.012), (0.038, 0.03), (0.039, 0.085), (0.0365, 0.085), (0.035, 0.03), (0.03, 0.015), (0, 0.012)]
n = 96
vs = [(r * math.cos(2 * math.pi * i / n), r * math.sin(2 * math.pi * i / n), z) for r, z in prof for i in range(n)]
fs = [(j * n + i, j * n + (i + 1) % n, (j + 1) * n + (i + 1) % n, (j + 1) * n + i) for j in range(len(prof) - 1) for i in range(n)]
me = bpy.data.meshes.new("yunomi")
me.from_pydata(vs, [], fs)
me.polygons.foreach_set("use_smooth", [True] * len(fs))
me.materials.append(mat("yaki", Base_Color=(0.10, 0.20, 0.22, 1), Roughness=0.25))
cup = bpy.data.objects.new("yunomi", me)
s.collection.objects.link(cup)

# 台
bpy.ops.mesh.primitive_cube_add(size=1, location=(0, 0.1, -0.02))
o = bpy.context.object
o.scale = (3, 0.7, 0.04)
o.data.materials.append(mat("ita", Base_Color=(0.16, 0.08, 0.035, 1), Roughness=0.35))
if mode == "glass":
    g = mat("glass", Base_Color=(1, 1, 1, 1), Roughness=0.0, IOR=1.62, Transmission_Weight=1.0)
    p = g.node_tree.nodes["Principled BSDF"]
    p.inputs["Transmission Dispersion Scale"].default_value = 1.0
    p.inputs["Transmission Dispersion Abbe Number"].default_value = 20.0
    ball((0.08, 0, 0.035), 0.035, g)

# うしろの灯。画面の中での散らばりをレンズによらずそろえるため、カメラからの角度で置く
D = 0.9 * focal / 85
cam_y, cam_z = -D, 0.085
cols = [(1.0, 0.55, 0.22), (1.0, 0.42, 0.12), (1.0, 0.75, 0.45), (0.55, 0.75, 1.0), (1.0, 0.25, 0.12)]
ms = []
for i, c in enumerate(cols):
    m = mat(f"hi{i}", Base_Color=(0, 0, 0, 1), Emission_Color=(*c, 1), Emission_Strength=90.0)
    ms.append(m)
tama = mode == "tama"
if tama:
    s.view_settings.exposure = 1.0
    for m in ms:
        m.node_tree.nodes["Principled BSDF"].inputs["Emission Strength"].default_value = 700.0
put = []
for i in range(130):
    u, v = random.uniform(-1.05, 1.05), random.uniform(-0.25, 1.05)
    d = random.uniform(3.0, 9.0) * focal / 85
    if tama:
        # 画面の中で重ならないように、離れた所だけに置く
        if any(math.hypot((u - p) * 1.5, v - q) < 0.36 for p, q in put) or (abs(u) < 0.34 and v < 0.28):
            continue
        put.append((u, v))
    x, z = u * d * 18 / focal, cam_z + v * d * 12 / focal
    ball((x, cam_y + d, z), 0.0011 * d * 85 / focal * (0.35 if tama else 1.0), ms[min(int(random.random() ** 1.5 * 5), 4)])

ld = bpy.data.lights.new("K", "AREA")
ld.energy, ld.size, ld.color = 6.0, 0.5, (1.0, 0.82, 0.62)
k = bpy.data.objects.new("K", ld)
k.location, k.rotation_euler = (-0.7, -0.5, 0.8), (math.radians(50), 0, math.radians(-50))
s.collection.objects.link(k)

cd = bpy.data.cameras.new("C")
cd.lens = focal
cd.dof.use_dof = True
cd.dof.aperture_fstop = fno
cd.dof.focus_distance = D - 0.039
cam = bpy.data.objects.new("C", cd)
cam.location, cam.rotation_euler = (0, cam_y, cam_z), (math.radians(90), 0, 0)
s.collection.objects.link(cam)
s.camera = cam
if kind:
    cd["blendrt"] = {"lens_type": kind, "lens_dispersion": 1}
bpy.ops.wm.save_as_mainfile(filepath=out)
