"""モーションブラーの見本（段階 122）: 板塀の前で、風に回るかざぐるま。

  Blender -b --factory-startup -P scenes/make_motion_scene.py -- <出力.blend> [シャッター（秒の分母。15 = 1/15 秒。0 = 止める）]

かざぐるまの速さは 1 本ごとに違う（1 秒に 0.3〜2.4 回転）。1 秒 24 フレームなので、露光の長さ（フレーム）= 24 / 分母。
"""

import math
import random
import sys

import bpy

args = sys.argv[sys.argv.index("--") + 1:]
OUT = args[0]
SHUTTER = float(args[1]) if len(args) > 1 else 15.0

bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
random.seed(11)


def material(name, color, rough=0.6, metal=0.0):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    b.inputs["Metallic"].default_value = metal
    return m


def paper(name, front, back):
    """表と裏で色の違う、光の少し透ける紙（折り返した羽根は、面の裏が手前を向く）"""
    m = material(name, front, 0.7)
    t = m.node_tree
    n, k = t.nodes, t.links
    b = n["Principled BSDF"]
    geo = n.new("ShaderNodeNewGeometry")
    mix = n.new("ShaderNodeMix")
    mix.data_type = "RGBA"
    mix.inputs["A"].default_value = (*back, 1)
    mix.inputs["B"].default_value = (*front, 1)
    k.new(geo.outputs["Backfacing"], mix.inputs["Factor"])
    k.new(mix.outputs["Result"], b.inputs["Base Color"])
    tr = n.new("ShaderNodeBsdfTranslucent")
    k.new(mix.outputs["Result"], tr.inputs["Color"])
    ms = n.new("ShaderNodeMixShader")
    ms.inputs[0].default_value = 0.3
    k.new(b.outputs[0], ms.inputs[1])
    k.new(tr.outputs[0], ms.inputs[2])
    k.new(ms.outputs[0], n["Material Output"].inputs["Surface"])
    return m


def mesh(name, verts, faces, mat, smooth=True, slots=None):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    for m in mat if isinstance(mat, list) else [mat]:
        me.materials.append(m)
    if slots:
        me.polygons.foreach_set("material_index", slots)
    if smooth:
        me.shade_smooth()
    o = bpy.data.objects.new(name, me)
    sc.collection.objects.link(o)
    return o


def rod(name, a, b, r, mat, parent=None):
    d = [y - x for x, y in zip(a, b)]
    length = math.sqrt(sum(x * x for x in d))
    bpy.ops.mesh.primitive_cylinder_add(radius=r, depth=length, vertices=24, location=[(x + y) / 2 for x, y in zip(a, b)])
    o = bpy.context.object
    o.name = name
    o.rotation_euler = (0, math.acos(d[2] / length), math.atan2(d[1], d[0]))
    o.data.materials.append(mat)
    o.data.shade_smooth()
    o.modifiers.new("e", "EDGE_SPLIT")
    return o


def blades(name, r, mats):
    """正方形の紙に切り込みを入れ、1 つおきの角を真ん中へ折り返した羽根 4 枚。回る面は XZ、手前は -Y"""
    N, M = 10, 16
    v, f, slot = [], [], []
    for k in range(4):
        a, b = math.radians(90 * k + 45), math.radians(90 * k + 135)
        ca, cb = (r * math.cos(a), r * math.sin(a)), (r * math.cos(b), r * math.sin(b))
        base = len(v)
        for i in range(N + 1):
            s = i / N
            for j in range(M + 1):
                t = j / M
                # 羽根の付け根の辺（中心から角 a）から、真ん中へ折った先まで
                p = (s * ca[0], s * ca[1], 0.0)
                w = 0.25 + 0.75 * s
                q = (0.12 * s * ca[0] + 1.12 * cb[0] * w, 0.12 * s * ca[1] + 1.12 * cb[1] * w, 0.62 * r * w)
                u = 1 - t
                x, z, y = (u * u * p[c] + 2 * u * t * q[c] + (t * t * 0.1 * r if c == 2 else 0) for c in range(3))
                v.append((x, -y, z))
        for i in range(N):
            for j in range(M):
                g = base + i * (M + 1) + j
                f.append((g, g + 1, g + M + 2, g + M + 1))
                slot.append(k % len(mats))
    return mesh(name, v, f, mats, slots=slot)


# --- 紙の色（表・裏）。朱・藍・山吹・若竹・白 ---
SHU, AI, YAMA, WAKA, SHIRO, KOU = (0.62, 0.055, 0.03), (0.03, 0.075, 0.28), (0.8, 0.36, 0.02), (0.1, 0.36, 0.13), (0.82, 0.79, 0.72), (0.72, 0.2, 0.26)
SETS = [(SHU, SHIRO), (AI, SHIRO), (YAMA, SHU), (WAKA, SHIRO), (KOU, SHIRO), (AI, YAMA), (SHU, YAMA)]
take = material("竹", (0.42, 0.3, 0.12), 0.35)
shin = material("心棒", (0.75, 0.5, 0.18), 0.25, 1.0)

# x, 手前への距離, 高さ, 半径, 1 秒の回転の数, 傾き
WHEELS = [
    (-1.02, 0.0, 1.16, 0.20, 1.1, 4), (-0.62, 0.12, 1.42, 0.19, 0.3, -3), (-0.30, -0.10, 1.05, 0.21, 2.4, 2), (0.10, 0.10, 1.38, 0.20, 0.8, -2),
    (0.42, -0.08, 1.02, 0.20, 0.45, 3), (0.78, 0.08, 1.36, 0.19, 1.7, -4), (1.10, -0.04, 1.08, 0.20, 0.65, 2),
]
for i, (x, y, z, r, speed, lean) in enumerate(WHEELS):
    a, b = SETS[i]
    pa, pb = paper(f"紙{i}", a, b), paper(f"紙{i}b", tuple(0.75 * c + 0.1 for c in a), b)
    w = blades(f"かざぐるま{i}", r, [pa, pb])
    w.location = (x, y - 0.05, z)
    yaw = math.radians(random.uniform(-16, 16))
    w.rotation_mode = "XZY"
    turn = 2 * math.pi * speed / 24.0
    start = random.uniform(0, 2 * math.pi)
    for fr in (0, 21):
        w.rotation_euler = (0, start + turn * (fr - 10), yaw)
        w.keyframe_insert("rotation_euler", frame=fr)
    for layer in w.animation_data.action.layers:
        for st in layer.strips:
            for cb in st.channelbags:
                for fc in cb.fcurves:
                    for kp in fc.keyframe_points:
                        kp.interpolation = "LINEAR"
    w.cycles.motion_steps = 3
    # 竹の棒と心棒
    s = math.sin(math.radians(lean))
    rod(f"棒{i}", (x - s * 1.6, y + 0.02, z - 1.6), (x + s * 0.03, y + 0.02, z + 0.03), 0.011, take)
    d = (math.sin(yaw), -math.cos(yaw))
    rod(f"心{i}", (x, y + 0.03, z), (x + d[0] * 0.1, y - 0.05 + d[1] * 0.085, z), 0.004, shin)
    bpy.ops.mesh.primitive_uv_sphere_add(radius=0.014, segments=24, ring_count=12, location=(x + d[0] * 0.1, y - 0.05 + d[1] * 0.085, z))
    bpy.context.object.data.materials.append(shin)
    bpy.context.object.data.shade_smooth()

# --- 板塀と地面 ---
ita = material("板", (0.1, 0.06, 0.035), 0.75)
t = ita.node_tree
n, k = t.nodes, t.links
tc, mp, no, ra = n.new("ShaderNodeTexCoord"), n.new("ShaderNodeMapping"), n.new("ShaderNodeTexNoise"), n.new("ShaderNodeValToRGB")
oi = n.new("ShaderNodeObjectInfo")
mp.inputs["Scale"].default_value = (28, 28, 1.3)
no.inputs["Detail"].default_value = 6
ra.color_ramp.elements[0].color = (0.035, 0.02, 0.012, 1)
ra.color_ramp.elements[1].color = (0.2, 0.125, 0.07, 1)
ra.color_ramp.elements[0].position, ra.color_ramp.elements[1].position = 0.3, 0.72
k.new(tc.outputs["Object"], mp.inputs["Vector"])
k.new(oi.outputs["Random"], mp.inputs["Location"])
k.new(mp.outputs[0], no.inputs["Vector"])
k.new(no.outputs[0], ra.inputs[0])
k.new(ra.outputs[0], n["Principled BSDF"].inputs["Base Color"])
bu = n.new("ShaderNodeBump")
bu.inputs["Distance"].default_value = 0.004
k.new(no.outputs[0], bu.inputs["Height"])
k.new(bu.outputs[0], n["Principled BSDF"].inputs["Normal"])
for i in range(-14, 15):
    bpy.ops.mesh.primitive_cube_add(size=1, location=(i * 0.18, 0.75 + 0.012 * (i % 2), 1.0))
    o = bpy.context.object
    o.scale = (0.174, 0.025, 2.4)
    o.data.materials.append(ita)
bpy.ops.mesh.primitive_plane_add(size=6, location=(0, 0.8, 1), rotation=(math.pi / 2, 0, 0))
bpy.context.object.data.materials.append(material("塀の裏", (0.01, 0.008, 0.006), 0.9))
bpy.ops.mesh.primitive_plane_add(size=20)
bpy.context.object.data.materials.append(material("地面", (0.2, 0.16, 0.12), 0.9))

# --- 光: 左手前からの低い日ざしと、空 ---
sun = bpy.data.lights.new("日", "SUN")
sun.energy, sun.angle, sun.color = 4.2, math.radians(0.6), (1.0, 0.86, 0.68)
o = bpy.data.objects.new("日", sun)
o.rotation_euler = (math.radians(52), 0, math.radians(-38))
sc.collection.objects.link(o)
sc.world = bpy.data.worlds.new("空")
sc.world.use_nodes = True
bg = next(x for x in sc.world.node_tree.nodes if x.type == "BACKGROUND")
bg.inputs["Color"].default_value = (0.5, 0.68, 1.0, 1)
bg.inputs["Strength"].default_value = 0.55

# --- カメラ ---
cam = bpy.data.cameras.new("カメラ")
cam.lens = 54
cam.dof.use_dof = True
cam.dof.focus_distance, cam.dof.aperture_fstop = 4.05, 2.8
o = bpy.data.objects.new("カメラ", cam)
o.location, o.rotation_euler = (0.03, -4.05, 1.28), (math.radians(89.2), 0, 0)
sc.collection.objects.link(o)
sc.camera = o

sc.frame_set(10)
r = sc.render
r.engine = "CYCLES"
r.fps = 24
r.use_motion_blur = SHUTTER > 0
r.motion_blur_shutter = 24.0 / SHUTTER if SHUTTER > 0 else 0.5
r.resolution_x, r.resolution_y = 1280, 720
sc.cycles.samples = 512
sc.view_settings.view_transform = "AgX"
sc.view_settings.look = "AgX - Medium High Contrast"
bpy.ops.wm.save_as_mainfile(filepath=OUT, compress=True)
