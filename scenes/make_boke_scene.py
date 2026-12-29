# 段階 117 の場面: 輪のボケ（反射望遠）と、縁の溶けるボケ（STF）を見る。夕方の台の上のこけしと、うしろの枝と小さな灯
# 使い方: Blender --background --factory-startup --python scenes/make_boke_scene.py -- <出力.blend> <レンズの番号> <焦点距離 mm> <F 値> [寄る距離 m]
#   反射望遠は 12 500 6.7、STF は 13 135 2.8、くらべる薄いレンズは番号 0。こけしが同じ大きさに写る所へカメラを置く
#   寄る距離を付けると、台の上に水の玉を置いて、そこへ寄る（マクロの等倍は 16 100 5.6 0.179）
import math
import os
import random
import sys

a = sys.argv[sys.argv.index("--") + 1:]
out, kind, focal, fno = a[0], int(a[1]), float(a[2]), float(a[3])
chikaku = float(a[4]) if len(a) > 4 else 0.0
# こけしと木の材質は make_rosoku_scene.py のものを使う（配置の前まで読み込む）
src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "make_rosoku_scene.py"), encoding="utf-8").read()
sys.argv = ["", "--", out, "0", str(fno), "1200"]
exec(src[:src.index('if haichi == "a":')])
for o in list(bpy.data.objects):   # 向こうの場面の床や壁は使わない
    bpy.data.objects.remove(o)
bg = w.node_tree.nodes["Background"].inputs
bg["Color"].default_value, bg["Strength"].default_value = (0.10, 0.14, 0.20, 1), 0.16

D = focal / 1000 * 13.0          # カメラからこけしまで
random.seed(11)
kokeshi(-0.075, 0.0, 0.245, -10, 1, "naruko")


def obj(o, m):
    o.data.materials.append(m)
    return o


bpy.ops.mesh.primitive_cube_add(size=1, location=(0, 0.02, -0.02))
o = obj(bpy.context.object, mat("dai", (0.16, 0.085, 0.04), 0.45))
o.scale = (1.2, 0.16, 0.04)

# うしろの枝（細い線のボケ方を見る）
eda = mat("eda", (0.30, 0.22, 0.15), 0.8)
for i in range(9):
    d = D * random.uniform(1.18, 1.5)
    p = [Vector(((i - 4) * 0.06 * d / D * 1.3 + random.uniform(-0.03, 0.03), d - D, -0.1))]
    for k in range(7):
        p.append(p[-1] + Vector((random.uniform(-0.035, 0.035), 0, 0.075)) * (d / D))
    for q0, q1 in zip(p, p[1:]):
        v = q1 - q0
        bpy.ops.mesh.primitive_cylinder_add(radius=0.0016 * d / D, depth=v.length * 1.02, location=(q0 + q1) / 2, vertices=12)
        o = obj(bpy.context.object, eda)
        o.rotation_euler = v.to_track_quat("Z", "Y").to_euler()

# 小さな灯
COL = [(1.0, 0.50, 0.16), (1.0, 0.68, 0.36), (1.0, 0.82, 0.6), (1.0, 0.28, 0.12), (0.45, 0.75, 1.0), (0.5, 1.0, 0.6)]
for i in range(70):
    d = D * random.uniform(1.4, 3.2)
    x, z = random.uniform(-0.55, 0.55) * 36 / focal * d, random.uniform(-0.30, 0.55) * 24 / focal * d + 0.115
    bpy.ops.mesh.primitive_uv_sphere_add(radius=0.0011 * d / D, location=(x, d - D, z), segments=12, ring_count=6)
    obj(bpy.context.object, mat("hi", (0, 0, 0), Emission_Color=(*random.choice(COL), 1), Emission_Strength=random.uniform(35, 90)))

for p, e, size, col in (((-0.9, -0.8, 0.9), 11, 0.5, (1.0, 0.9, 0.78)), ((0.9, 0.5, 0.6), 5, 0.4, (0.7, 0.85, 1.0))):
    li = bpy.data.lights.new("L", "AREA")
    li.energy, li.size, li.color = e, size, col
    o = bpy.data.objects.new("L", li)
    o.location = p
    o.rotation_euler = (Vector((0, 0, 0.12)) - o.location).to_track_quat("-Z", "Y").to_euler()
    s.collection.objects.link(o)

cd = bpy.data.cameras.new("C")
cd.lens, cd.clip_start, cd.clip_end = focal, 0.05, 1000
cd.dof.use_dof, cd.dof.aperture_fstop, cd.dof.focus_distance = True, fno, D - 0.03
cam = bpy.data.objects.new("C", cd)
cam.location, cam.rotation_euler = (0, -D, 0.115), (math.pi / 2, 0, 0)
s.collection.objects.link(cam)
s.camera = cam
if chikaku:
    # 台の上の水の玉（幅 36 mm のフィルムに等倍で写す）。いちばん大きい玉の、手前の縁にピントを合わせる
    mizu = mat("mizu", (1, 1, 1), 0.0, IOR=1.333, Transmission_Weight=1.0)
    m = bpy.data.materials["dai"]
    N, L = m.node_tree.nodes, m.node_tree.links
    tc, mp, no, cr = (N.new("ShaderNode" + k) for k in ("TexCoord", "Mapping", "TexNoise", "ValToRGB"))
    mp.inputs["Scale"].default_value = (12, 260, 260)
    no.inputs["Scale"].default_value, no.inputs["Detail"].default_value = 5.0, 6.0
    cr.color_ramp.elements[0].color, cr.color_ramp.elements[1].color = (0.07, 0.03, 0.012, 1), (0.26, 0.14, 0.065, 1)
    cr.color_ramp.elements[0].position, cr.color_ramp.elements[1].position = 0.35, 0.65
    for p, q in ((tc.outputs["Object"], mp.inputs[0]), (mp.outputs[0], no.inputs[0]), (no.outputs[0], cr.inputs[0]), (cr.outputs[0], N["Principled BSDF"].inputs["Base Color"])):
        L.new(p, q)
    X, Y = 0.06, -0.035
    tama = [(X, Y, 0.0042), (X - 0.0105, Y + 0.004, 0.0024), (X + 0.0095, Y - 0.002, 0.0028)]
    for _ in range(4000):
        c = (X + random.uniform(-0.03, 0.03), random.uniform(-0.055, 0.03), random.choice((0.0006, 0.0009, 0.0013, 0.002, 0.003)))
        if len(tama) < 70 and all(math.hypot(c[0] - t[0], c[1] - t[1]) > (c[2] + t[2]) * 1.08 for t in tama):
            tama.append(c)
    for x, y, r0 in tama:
        bpy.ops.mesh.primitive_uv_sphere_add(radius=r0, location=(x, y, r0 * 0.42), segments=96, ring_count=48)
        o = obj(bpy.context.object, mizu)
        o.scale = (1, 1, 0.86)
        bpy.ops.object.shade_smooth()
    # 台のうしろの灯が入るように、低い所から写す。小さい玉を照らす灯を、うしろの上に足す
    A = 0.075
    cam.location, cam.rotation_euler = (X, Y - 0.0035 - chikaku * math.cos(A), 0.0045 + chikaku * math.sin(A)), (math.pi / 2 - A, 0, 0)
    bpy.ops.object.light_add(type="AREA", location=(X - 0.12, Y + 0.22, 0.2))
    o = bpy.context.object
    o.data.size, o.data.energy, o.data.color = 0.12, 1.6, (1.0, 0.86, 0.68)
    o.rotation_euler = (Vector((X, Y, 0)) - o.location).to_track_quat("-Z", "Y").to_euler()
    cd.dof.focus_distance = chikaku
if kind:
    blendrt(cd, lens_type=kind)
s.render.resolution_x, s.render.resolution_y, s.render.resolution_percentage = 1200, 800, 100
s.view_settings.view_transform = "AgX"
s.cycles.samples = 512
bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(out), compress=False)
