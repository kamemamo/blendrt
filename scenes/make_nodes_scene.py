# ノード実行器の検証用シーン（手続き型テクスチャ、Mix / Math / ColorRamp、バンプ、Object Info など）
# 使い方: Blender --background --factory-startup --python scenes/make_nodes_scene.py
import bpy, os, math

here = os.path.dirname(os.path.abspath(__file__))
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x = 960
sc.render.resolution_y = 540
sc.cycles.samples = 256
sc.view_settings.view_transform = "AgX"


def mat(name):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    return m, nt, nt.nodes["Principled BSDF"]


def link(nt, a, b):
    nt.links.new(a, b)


def node(nt, kind, **inputs):
    n = nt.nodes.new(kind)
    for k, v in inputs.items():
        n.inputs[k].default_value = v
    return n


def ramp(nt, stops, interp="LINEAR"):
    r = nt.nodes.new("ShaderNodeValToRGB")
    cr = r.color_ramp
    cr.interpolation = interp
    while len(cr.elements) < len(stops):
        cr.elements.new(0.5)
    for e, (pos, col) in zip(cr.elements, stops):
        e.position = pos
        e.color = col
    return r


mats = []

# 1. ノイズ（fBM, Generated）→ カラーランプ → ベースカラー
m, nt, p = mat("Noise")
nz = node(nt, "ShaderNodeTexNoise", Scale=4.0, Detail=6.0, Roughness=0.6)
r = ramp(nt, [(0.35, (0.05, 0.1, 0.4, 1)), (0.5, (0.9, 0.8, 0.3, 1)), (0.65, (0.7, 0.1, 0.05, 1))])
link(nt, nz.outputs["Fac"], r.inputs["Fac"])
link(nt, r.outputs["Color"], p.inputs["Base Color"])
mats.append(m)

# 2. ボロノイ F1 の色 → ベースカラー、距離 → Math → ラフネス
m, nt, p = mat("Voronoi")
vo = node(nt, "ShaderNodeTexVoronoi", Scale=6.0)
mt = node(nt, "ShaderNodeMath")
mt.operation = "MULTIPLY"
mt.inputs[1].default_value = 1.5
mt.use_clamp = True
link(nt, vo.outputs["Color"], p.inputs["Base Color"])
link(nt, vo.outputs["Distance"], mt.inputs[0])
link(nt, mt.outputs["Value"], p.inputs["Roughness"])
mats.append(m)

# 3. グラデーション（Object 座標を Mapping で回す）→ Mix（乗算）
m, nt, p = mat("Gradient")
tc = nt.nodes.new("ShaderNodeTexCoord")
mp = node(nt, "ShaderNodeMapping")
mp.inputs["Rotation"].default_value = (0.0, 0.0, math.radians(45))
mp.inputs["Scale"].default_value = (0.8, 0.8, 0.8)
gr = nt.nodes.new("ShaderNodeTexGradient")
gr.gradient_type = "EASING"
mx = nt.nodes.new("ShaderNodeMix")
mx.data_type = "RGBA"
mx.blend_type = "MULTIPLY"
mx.inputs["A"].default_value = (0.9, 0.5, 0.2, 1)
mx.inputs["B"].default_value = (0.2, 0.6, 0.9, 1)
link(nt, tc.outputs["Object"], mp.inputs["Vector"])
link(nt, mp.outputs["Vector"], gr.inputs["Vector"])
link(nt, gr.outputs["Fac"], mx.inputs["Factor"])
link(nt, mx.outputs["Result"], p.inputs["Base Color"])
mats.append(m)

# 4. チェッカー + ノイズのバンプ
m, nt, p = mat("CheckerBump")
ck = node(nt, "ShaderNodeTexChecker", Scale=5.0, Color1=(0.8, 0.8, 0.75, 1), Color2=(0.15, 0.3, 0.15, 1))
bz = node(nt, "ShaderNodeTexNoise", Scale=12.0, Detail=3.0)
bp = node(nt, "ShaderNodeBump", Strength=0.8, Distance=0.3)
link(nt, ck.outputs["Color"], p.inputs["Base Color"])
link(nt, bz.outputs["Fac"], bp.inputs["Height"])
link(nt, bp.outputs["Normal"], p.inputs["Normal"])
p.inputs["Roughness"].default_value = 0.3
mats.append(m)

# 5. 波（リング）→ Hue/Saturation
m, nt, p = mat("Wave")
wv = node(nt, "ShaderNodeTexWave", Scale=3.0, Distortion=4.0, Detail=2.0)
wv.wave_type = "RINGS"
hs = node(nt, "ShaderNodeHueSaturation", Hue=0.3, Saturation=1.5, Value=1.0)
hs.inputs["Color"].default_value = (0.8, 0.3, 0.1, 1)
cm = nt.nodes.new("ShaderNodeMix")
cm.data_type = "RGBA"
cm.inputs["B"].default_value = (0.05, 0.05, 0.1, 1)
link(nt, wv.outputs["Fac"], cm.inputs["Factor"])
link(nt, hs.outputs["Color"], cm.inputs["A"])
link(nt, cm.outputs["Result"], p.inputs["Base Color"])
mats.append(m)

# 6. マジック
m, nt, p = mat("Magic")
mg = node(nt, "ShaderNodeTexMagic", Scale=2.0, Distortion=1.5)
mg.turbulence_depth = 3
link(nt, mg.outputs["Color"], p.inputs["Base Color"])
mats.append(m)

# 7. ブリック（UV）
m, nt, p = mat("Brick")
uv = nt.nodes.new("ShaderNodeUVMap")
bk = node(nt, "ShaderNodeTexBrick", Scale=6.0, Color1=(0.6, 0.2, 0.1, 1), Color2=(0.4, 0.15, 0.1, 1), Mortar=(0.8, 0.8, 0.8, 1))
link(nt, uv.outputs["UV"], bk.inputs["Vector"])
link(nt, bk.outputs["Color"], p.inputs["Base Color"])
mats.append(m)

# 8. Object Info の Random → カラーランプ（同じマテリアルの球を何個も置く）
m, nt, p = mat("Random")
oi = nt.nodes.new("ShaderNodeObjectInfo")
r = ramp(nt, [(0.0, (0.9, 0.1, 0.1, 1)), (0.5, (0.1, 0.9, 0.2, 1)), (1.0, (0.1, 0.2, 0.9, 1))])
link(nt, oi.outputs["Random"], r.inputs["Fac"])
link(nt, r.outputs["Color"], p.inputs["Base Color"])
random_mat = m

# 9. Layer Weight（Facing）と Fresnel で色を混ぜる
m, nt, p = mat("Facing")
lw = node(nt, "ShaderNodeLayerWeight", Blend=0.4)
fr = node(nt, "ShaderNodeFresnel", IOR=1.45)
m1 = nt.nodes.new("ShaderNodeMix")
m1.data_type = "RGBA"
m1.inputs["A"].default_value = (0.1, 0.2, 0.6, 1)
m1.inputs["B"].default_value = (0.9, 0.9, 0.2, 1)
link(nt, lw.outputs["Facing"], m1.inputs["Factor"])
link(nt, m1.outputs["Result"], p.inputs["Base Color"])
link(nt, fr.outputs["Fac"], p.inputs["Roughness"])
mats.append(m)

# 10. ノイズで 2 つの BSDF を混ぜる Mix Shader
m, nt, p = mat("MixShader")
p.inputs["Base Color"].default_value = (0.9, 0.9, 0.9, 1)
p.inputs["Metallic"].default_value = 1.0
p.inputs["Roughness"].default_value = 0.2
d = nt.nodes.new("ShaderNodeBsdfDiffuse")
d.inputs["Color"].default_value = (0.6, 0.1, 0.1, 1)
nz2 = node(nt, "ShaderNodeTexNoise", Scale=3.0)
mr = node(nt, "ShaderNodeMapRange")
mr.inputs["From Min"].default_value = 0.4
mr.inputs["From Max"].default_value = 0.6
ms = nt.nodes.new("ShaderNodeMixShader")
out = nt.nodes["Material Output"]
link(nt, nz2.outputs["Fac"], mr.inputs["Value"])
link(nt, mr.outputs["Result"], ms.inputs["Fac"])
link(nt, p.outputs["BSDF"], ms.inputs[1])
link(nt, d.outputs["BSDF"], ms.inputs[2])
link(nt, ms.outputs["Shader"], out.inputs["Surface"])
mats.append(m)

# 11. ボロノイの辺までの距離（2D, UV）で発光
m, nt, p = mat("Emission")
uv = nt.nodes.new("ShaderNodeUVMap")
ve = node(nt, "ShaderNodeTexVoronoi", Scale=8.0)
ve.voronoi_dimensions = "2D"
ve.feature = "DISTANCE_TO_EDGE"
mr = node(nt, "ShaderNodeMapRange")
mr.inputs["From Min"].default_value = 0.0
mr.inputs["From Max"].default_value = 0.08
mr.inputs["To Min"].default_value = 6.0
mr.inputs["To Max"].default_value = 0.0
link(nt, uv.outputs["UV"], ve.inputs["Vector"])
link(nt, ve.outputs["Distance"], mr.inputs["Value"])
p.inputs["Base Color"].default_value = (0.05, 0.05, 0.05, 1)
p.inputs["Emission Color"].default_value = (1.0, 0.5, 0.1, 1)
link(nt, mr.outputs["Result"], p.inputs["Emission Strength"])
mats.append(m)

# 12. ホワイトノイズ（ボロノイのセル番号）と Separate XYZ / Combine Color(HSV)
m, nt, p = mat("WhiteNoise")
tc = nt.nodes.new("ShaderNodeTexCoord")
sn = node(nt, "ShaderNodeVectorMath")
sn.operation = "SNAP"
sn.inputs[1].default_value = (0.25, 0.25, 0.25)
wn = nt.nodes.new("ShaderNodeTexWhiteNoise")
cc = nt.nodes.new("ShaderNodeCombineColor")
cc.mode = "HSV"
cc.inputs["Green"].default_value = 0.7
cc.inputs["Blue"].default_value = 0.8
link(nt, tc.outputs["Generated"], sn.inputs[0])
link(nt, sn.outputs["Vector"], wn.inputs["Vector"])
link(nt, wn.outputs["Value"], cc.inputs["Red"])
link(nt, cc.outputs["Color"], p.inputs["Base Color"])
mats.append(m)

# 床: Object 座標のチェッカー（大きめ）
fm, nt, p = mat("Floor")
tc = nt.nodes.new("ShaderNodeTexCoord")
ck = node(nt, "ShaderNodeTexChecker", Scale=0.5, Color1=(0.5, 0.5, 0.5, 1), Color2=(0.25, 0.25, 0.25, 1))
link(nt, tc.outputs["Object"], ck.inputs["Vector"])
link(nt, ck.outputs["Color"], p.inputs["Base Color"])
p.inputs["Roughness"].default_value = 0.6
bpy.ops.mesh.primitive_plane_add(size=40, location=(0, 0, -1))
bpy.context.object.data.materials.append(fm)

# 球を 4 × 3 に並べる
for i, m in enumerate(mats):
    col, row = i % 4, i // 4
    x = (col - 1.5) * 2.4
    y = row * 2.4 - 1.0
    if m.name == "Brick":
        bpy.ops.mesh.primitive_cube_add(size=1.6, location=(x, y, 0.0))
    else:
        bpy.ops.mesh.primitive_uv_sphere_add(radius=0.9, location=(x, y, 0.0), segments=64, ring_count=32)
        bpy.ops.object.shade_smooth()
    ob = bpy.context.object
    ob.name = m.name
    ob.data.materials.append(m)

# Object Info の Random 用の小さな球（同じメッシュを共有）
base = None
for k in range(6):
    x = (k - 2.5) * 1.3
    if base is None:
        bpy.ops.mesh.primitive_uv_sphere_add(radius=0.45, location=(x, -3.2, -0.55), segments=32, ring_count=16)
        bpy.ops.object.shade_smooth()
        base = bpy.context.object
        base.data.materials.append(random_mat)
        base.name = "Rand0"
    else:
        ob = base.copy()
        ob.location = (x, -3.2, -0.55)
        ob.name = f"Rand{k}"
        sc.collection.objects.link(ob)

# ライトとワールド
bpy.ops.object.light_add(type="SUN", location=(0, 0, 10), rotation=(math.radians(40), math.radians(10), math.radians(30)))
bpy.context.object.data.energy = 3.0
bpy.context.object.data.angle = math.radians(3)
world = bpy.data.worlds.new("World")
world.use_nodes = True
world.node_tree.nodes["Background"].inputs["Color"].default_value = (0.25, 0.3, 0.4, 1)
world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.8
sc.world = world

bpy.ops.object.camera_add(location=(0, -11.5, 6.0), rotation=(math.radians(64), 0, 0))
sc.camera = bpy.context.object
sc.camera.data.lens = 35

bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "nodes.blend"))
print("saved", os.path.join(here, "nodes.blend"))
