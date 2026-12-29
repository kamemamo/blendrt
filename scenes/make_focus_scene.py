# アオリと露光中のピント送りを見る場面（段階 109）。
# 使い方: Blender --background --factory-startup --python scenes/make_focus_scene.py -- <出力.blend> <場面> <レンズの番号> <焦点距離> <F 値> [傾き（度）] [送る先の距離] [止める割合]
#   場面: ita（確かめる用: 斜めに見下ろす床の格子）, michi（夜の石畳と灯籠の列）, tomoshi（確かめる用: 黒い空と奥の小さな灯 1 つ）
#   レンズの番号 0 は薄いレンズ。傾き 0 ならアオリなし、送る先の距離 0 ならピント送りなし
import math
import sys

import bpy

a = sys.argv[sys.argv.index("--") + 1:]
out, mode, kind, focal, fno = a[0], a[1], int(a[2]), float(a[3]), float(a[4])
tilt = float(a[5]) if len(a) > 5 else 0.0
pull = float(a[6]) if len(a) > 6 else 0.0
hold = float(a[7]) if len(a) > 7 else 0.5
bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x, s.render.resolution_y = 960, 640
s.cycles.samples = 512
s.view_settings.view_transform = "AgX"
w = bpy.data.worlds.new("W")
s.world = w
w.use_nodes = True
bg = w.node_tree.nodes["Background"]


def mat(name, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    for k, v in kw.items():
        p.inputs[k.replace("_", " ")].default_value = v
    return m


def box(p, sc, m, bevel=0.0):
    bpy.ops.mesh.primitive_cube_add(size=1, location=p)
    o = bpy.context.object
    o.scale = sc
    o.data.materials.append(m)
    if bevel:
        bpy.ops.object.transform_apply(location=False, rotation=False, scale=True)
        b = o.modifiers.new("B", "BEVEL")
        b.width, b.segments = bevel, 2
        bpy.ops.object.modifier_apply(modifier="B")
    return o


cam_z, pitch, focus = 1.0, 20.0, 1.0 / math.sin(math.radians(20.0))
if mode == "ita":
    bg.inputs["Color"].default_value = (1, 1, 1, 1)
    bpy.ops.mesh.primitive_plane_add(size=60, location=(0, 0, 0))
    m = mat("koushi", Roughness=1.0)
    nt = m.node_tree
    ck = nt.nodes.new("ShaderNodeTexChecker")
    ck.inputs["Scale"].default_value = 20.0
    ck.inputs["Color1"].default_value = (0.02, 0.02, 0.02, 1)
    ck.inputs["Color2"].default_value = (0.8, 0.8, 0.8, 1)
    ge = nt.nodes.new("ShaderNodeNewGeometry")
    nt.links.new(ge.outputs["Position"], ck.inputs["Vector"])
    p = nt.nodes["Principled BSDF"]
    nt.links.new(ck.outputs["Color"], p.inputs["Base Color"])
    p.inputs["Specular IOR Level"].default_value = 0.0
    bpy.context.object.data.materials.append(m)
elif mode == "michi":
    import random
    random.seed(2)
    bg.inputs["Color"].default_value = (0.012, 0.018, 0.04, 1)
    ishi = [mat(f"ishi{i}", Base_Color=(c, c, c * 1.05, 1), Roughness=r) for i, (c, r) in enumerate([(0.10, 0.35), (0.14, 0.45), (0.18, 0.3)])]
    tsuchi = mat("tsuchi", Base_Color=(0.03, 0.025, 0.02, 1), Roughness=0.9)
    box((0, 8, -0.06), (30, 40, 0.1), tsuchi)
    y = -1.0
    while y < 22:
        x = -0.9
        d = random.uniform(0.22, 0.30)
        while x < 0.9:
            wd = min(random.uniform(0.25, 0.5), 0.9 - x)
            if wd > 0.08:
                box((x + wd / 2, y + d / 2, random.uniform(-0.003, 0.003)), (wd - 0.012, d - 0.012, 0.05), random.choice(ishi), 0.006)
            x += wd
        y += d
    ki = mat("ki", Base_Color=(0.05, 0.025, 0.012, 1), Roughness=0.5)
    hi = mat("hi", Base_Color=(0, 0, 0, 1), Emission_Color=(1.0, 0.45, 0.15, 1), Emission_Strength=14.0)
    for i in range(12):
        for sx in (-1.25, 1.25):
            yy = 0.8 + i * 1.6
            box((sx, yy, 0.05), (0.2, 0.2, 0.1), ki)
            box((sx, yy, 0.24), (0.15, 0.15, 0.24), hi)
            for px in (-0.08, 0.08):
                for py in (-0.08, 0.08):
                    box((sx + px, yy + py, 0.24), (0.018, 0.018, 0.28), ki)
            box((sx, yy, 0.39), (0.24, 0.24, 0.025), ki)
else:
    bg.inputs["Color"].default_value = (0, 0, 0, 1)
    cam_z, pitch, focus = 0.0, 0.0, 2.0
    for x, z, d in ((0.0, 0.0, 8.0), (1.6, 0.0, 8.0), (0.0, 1.0, 8.0)):
        bpy.ops.mesh.primitive_uv_sphere_add(radius=0.01, location=(x, d, z))
        bpy.context.object.data.materials.append(mat("hi", Base_Color=(0, 0, 0, 1), Emission_Color=(1, 1, 1, 1), Emission_Strength=1000.0))

cd = bpy.data.cameras.new("C")
cd.lens = focal
cd.dof.use_dof = True
cd.dof.aperture_fstop = fno
cd.dof.focus_distance = focus
cam = bpy.data.objects.new("C", cd)
cam.location, cam.rotation_euler = (0, 0 if mode != "michi" else -1.0, cam_z), (math.radians(90 - pitch), 0, 0)
s.collection.objects.link(cam)
s.camera = cam
cd["blendrt"] = {
    "lens_type": kind, "lens_dispersion": 1,
    "use_focus_tilt": int(tilt != 0), "focus_tilt_y": math.radians(tilt), "focus_tilt_x": 0.0,
    "use_focus_pull": int(pull > 0), "focus_pull_distance": max(pull, 0.001), "focus_pull_hold": hold,
}
bpy.ops.wm.save_as_mainfile(filepath=out)
