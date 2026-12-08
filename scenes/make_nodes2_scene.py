# 段階 10 で足したノードの検証用シーン（属性・Vector Rotate / Transform・変位のバンプ・黒体・波長・
# カーブ・Object Info の色・カメラ・Normal・Tangent・ワイヤーフレーム）
# 使い方: Blender --background --factory-startup --python scenes/make_nodes2_scene.py
import bpy, os, math, random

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


def ramp(nt, stops):
    r = nt.nodes.new("ShaderNodeValToRGB")
    cr = r.color_ramp
    while len(cr.elements) < len(stops):
        cr.elements.new(0.5)
    for e, (pos, col) in zip(cr.elements, stops):
        e.position = pos
        e.color = col
    return r


items = []  # (マテリアル, 形の種類, 準備する関数)

# 1. Color Attribute（面ごとの乱数色・バイト色・コーナー）
m, nt, p = mat("ColorAttr")
vc = nt.nodes.new("ShaderNodeVertexColor")
link(nt, vc.outputs["Color"], p.inputs["Base Color"])


def prep_colattr(ob):
    me = ob.data
    ca = me.color_attributes.new("Col", "BYTE_COLOR", "CORNER")
    rnd = random.Random(1)
    for poly in me.polygons:
        c = (rnd.random(), rnd.random(), rnd.random(), 1.0)
        for li in poly.loop_indices:
            ca.data[li].color = c
    me.color_attributes.active_color = ca
    me.color_attributes.render_color_index = 0


items.append((m, "sphere", prep_colattr))

# 2. Attribute（点の float 属性 → カラーランプ）と Alpha
m, nt, p = mat("FloatAttr")
at = nt.nodes.new("ShaderNodeAttribute")
at.attribute_name = "height"
r = ramp(nt, [(0.0, (0.05, 0.1, 0.6, 1)), (0.5, (0.9, 0.9, 0.2, 1)), (1.0, (0.8, 0.1, 0.05, 1))])
link(nt, at.outputs["Fac"], r.inputs["Fac"])
link(nt, r.outputs["Color"], p.inputs["Base Color"])


def prep_floatattr(ob):
    me = ob.data
    a = me.attributes.new("height", "FLOAT", "POINT")
    for i, v in enumerate(me.vertices):
        a.data[i].value = 0.5 + 0.5 * math.sin(v.co.z * 4.0 + v.co.x * 3.0)


items.append((m, "sphere", prep_floatattr))

# 3. Attribute（面の float ベクトル属性 → 色、UV マップを名前で → 色を混ぜる）
m, nt, p = mat("VecAttr")
at = nt.nodes.new("ShaderNodeAttribute")
at.attribute_name = "fvec"
au = nt.nodes.new("ShaderNodeAttribute")
au.attribute_name = "UVMap"
mx = nt.nodes.new("ShaderNodeMix")
mx.data_type = "RGBA"
mx.inputs["Factor"].default_value = 0.5
link(nt, at.outputs["Vector"], mx.inputs["A"])
link(nt, au.outputs["Color"], mx.inputs["B"])
link(nt, mx.outputs["Result"], p.inputs["Base Color"])


def prep_vecattr(ob):
    me = ob.data
    a = me.attributes.new("fvec", "FLOAT_VECTOR", "FACE")
    for i, poly in enumerate(me.polygons):
        n = poly.normal
        a.data[i].vector = (abs(n.x), abs(n.y), abs(n.z))


items.append((m, "sphere", prep_vecattr))

# 4. Vector Rotate（オイラー角）→ チェッカー、軸回転 → 波
m, nt, p = mat("VecRotate")
tc = nt.nodes.new("ShaderNodeTexCoord")
vr = nt.nodes.new("ShaderNodeVectorRotate")
vr.rotation_type = "EULER_XYZ"
vr.inputs["Rotation"].default_value = (0.4, 0.7, 1.1)
vr.inputs["Center"].default_value = (0.5, 0.5, 0.5)
ck = node(nt, "ShaderNodeTexChecker", Scale=6.0, Color1=(0.9, 0.3, 0.1, 1), Color2=(0.1, 0.2, 0.7, 1))
link(nt, tc.outputs["Generated"], vr.inputs["Vector"])
link(nt, vr.outputs["Vector"], ck.inputs["Vector"])
link(nt, ck.outputs["Color"], p.inputs["Base Color"])
va = nt.nodes.new("ShaderNodeVectorRotate")
va.rotation_type = "AXIS_ANGLE"
va.inputs["Axis"].default_value = (1.0, 1.0, 0.0)
va.inputs["Angle"].default_value = 0.9
va.invert = True
wv = node(nt, "ShaderNodeTexWave", Scale=3.0)
link(nt, tc.outputs["Object"], va.inputs["Vector"])
link(nt, va.outputs["Vector"], wv.inputs["Vector"])
link(nt, wv.outputs["Fac"], p.inputs["Roughness"])
items.append((m, "sphere", None))

# 5. Vector Transform（ワールド → オブジェクトの点、ワールド → カメラの法線）
m, nt, p = mat("VecTransform")
geo = nt.nodes.new("ShaderNodeNewGeometry")
vt = nt.nodes.new("ShaderNodeVectorTransform")
vt.vector_type = "POINT"
vt.convert_from = "WORLD"
vt.convert_to = "OBJECT"
nz = node(nt, "ShaderNodeTexNoise", Scale=3.0)
link(nt, geo.outputs["Position"], vt.inputs["Vector"])
link(nt, vt.outputs["Vector"], nz.inputs["Vector"])
vn = nt.nodes.new("ShaderNodeVectorTransform")
vn.vector_type = "NORMAL"
vn.convert_from = "WORLD"
vn.convert_to = "CAMERA"
mx = nt.nodes.new("ShaderNodeMix")
mx.data_type = "RGBA"
mx.inputs["Factor"].default_value = 0.5
link(nt, nz.outputs["Color"], mx.inputs["A"])
link(nt, vn.outputs["Vector"], mx.inputs["B"])
link(nt, mx.outputs["Result"], p.inputs["Base Color"])
items.append((m, "sphere", None))

# 6. マテリアル出力の Displacement（ノイズの高さ → Displacement ノード → バンプ）
m, nt, p = mat("Displace")
p.inputs["Base Color"].default_value = (0.7, 0.7, 0.75, 1)
p.inputs["Roughness"].default_value = 0.35
nz = node(nt, "ShaderNodeTexNoise", Scale=6.0, Detail=4.0)
dp = node(nt, "ShaderNodeDisplacement", Midlevel=0.5, Scale=0.15)
link(nt, nz.outputs["Fac"], dp.inputs["Height"])
link(nt, dp.outputs["Displacement"], nt.nodes["Material Output"].inputs["Displacement"])
items.append((m, "sphere", None))

# 7. 黒体（Generated の Z で温度を変える）→ 発光
m, nt, p = mat("Blackbody")
tc = nt.nodes.new("ShaderNodeTexCoord")
sx = nt.nodes.new("ShaderNodeSeparateXYZ")
mr = node(nt, "ShaderNodeMapRange")
mr.inputs["To Min"].default_value = 1000.0
mr.inputs["To Max"].default_value = 12000.0
bb = nt.nodes.new("ShaderNodeBlackbody")
link(nt, tc.outputs["Generated"], sx.inputs["Vector"])
link(nt, sx.outputs["Z"], mr.inputs["Value"])
link(nt, mr.outputs["Result"], bb.inputs["Temperature"])
p.inputs["Base Color"].default_value = (0.0, 0.0, 0.0, 1)
link(nt, bb.outputs["Color"], p.inputs["Emission Color"])
p.inputs["Emission Strength"].default_value = 1.0
items.append((m, "sphere", None))

# 8. 波長（Generated の X で 380〜780 nm）→ ベースカラー
m, nt, p = mat("Wavelength")
tc = nt.nodes.new("ShaderNodeTexCoord")
sx = nt.nodes.new("ShaderNodeSeparateXYZ")
mr = node(nt, "ShaderNodeMapRange")
mr.inputs["To Min"].default_value = 370.0
mr.inputs["To Max"].default_value = 790.0
wl = nt.nodes.new("ShaderNodeWavelength")
link(nt, tc.outputs["Generated"], sx.inputs["Vector"])
link(nt, sx.outputs["X"], mr.inputs["Value"])
link(nt, mr.outputs["Result"], wl.inputs["Wavelength"])
link(nt, wl.outputs["Color"], p.inputs["Base Color"])
items.append((m, "sphere", None))

# 9. RGB Curves（ノイズの色）と Float Curve（ラフネス）
m, nt, p = mat("Curves")
nz = node(nt, "ShaderNodeTexNoise", Scale=4.0)
rc = nt.nodes.new("ShaderNodeRGBCurve")
c = rc.mapping.curves
c[3].points.new(0.3, 0.7)
c[0].points.new(0.5, 0.1)
c[2].points[1].location = (1.0, 0.4)
c[1].points.new(0.25, 0.8)
c[1].points[1].handle_type = "VECTOR"
rc.mapping.update()
link(nt, nz.outputs["Color"], rc.inputs["Color"])
link(nt, rc.outputs["Color"], p.inputs["Base Color"])
fc = nt.nodes.new("ShaderNodeFloatCurve")
fc.mapping.curves[0].points.new(0.5, 0.9)
fc.mapping.update()
link(nt, nz.outputs["Fac"], fc.inputs["Value"])
link(nt, fc.outputs["Value"], p.inputs["Roughness"])
items.append((m, "sphere", None))

# 10. Object Info の Color / Alpha（オブジェクトの色）
m, nt, p = mat("ObjColor")
oi = nt.nodes.new("ShaderNodeObjectInfo")
link(nt, oi.outputs["Color"], p.inputs["Base Color"])


def prep_objcolor(ob):
    ob.color = (0.2, 0.8, 0.35, 1.0)


items.append((m, "sphere", prep_objcolor))

# 11. Camera Data（距離 → ランプ）と Normal ノードの Dot（ラフネス）
m, nt, p = mat("CamNormal")
cd = nt.nodes.new("ShaderNodeCameraData")
mr = node(nt, "ShaderNodeMapRange")
mr.inputs["From Min"].default_value = 11.0
mr.inputs["From Max"].default_value = 14.0
r = ramp(nt, [(0.0, (0.9, 0.2, 0.1, 1)), (1.0, (0.1, 0.3, 0.9, 1))])
link(nt, cd.outputs["View Distance"], mr.inputs["Value"])
link(nt, mr.outputs["Result"], r.inputs["Fac"])
link(nt, r.outputs["Color"], p.inputs["Base Color"])
nn = nt.nodes.new("ShaderNodeNormal")
nn.outputs["Normal"].default_value = (0.3, -0.5, 0.8)
geo = nt.nodes.new("ShaderNodeNewGeometry")
link(nt, geo.outputs["Normal"], nn.inputs["Normal"])
link(nt, nn.outputs["Dot"], p.inputs["Metallic"])
items.append((m, "sphere", None))

# 12. Tangent（放射状 Z）→ 色（0.5 倍して 0.5 足す）、Texture Coordinate の Camera → 色。半分ずつ混ぜる
m, nt, p = mat("TangentCam")
tg = nt.nodes.new("ShaderNodeTangent")
tg.direction_type = "RADIAL"
tg.axis = "Z"
ma = node(nt, "ShaderNodeVectorMath")
ma.operation = "MULTIPLY_ADD"
ma.inputs[1].default_value = (0.5, 0.5, 0.5)
ma.inputs[2].default_value = (0.5, 0.5, 0.5)
link(nt, tg.outputs["Tangent"], ma.inputs[0])
tc = nt.nodes.new("ShaderNodeTexCoord")
vm = node(nt, "ShaderNodeVectorMath")
vm.operation = "FRACTION"
link(nt, tc.outputs["Camera"], vm.inputs[0])
mx = nt.nodes.new("ShaderNodeMix")
mx.data_type = "RGBA"
mx.inputs["Factor"].default_value = 0.5
link(nt, ma.outputs["Vector"], mx.inputs["A"])
link(nt, vm.outputs["Vector"], mx.inputs["B"])
link(nt, mx.outputs["Result"], p.inputs["Base Color"])
items.append((m, "sphere", None))

# 13. ワイヤーフレーム（ワールドの太さ）→ 色を混ぜる
m, nt, p = mat("Wire")
wf = node(nt, "ShaderNodeWireframe", Size=0.03)
mx = nt.nodes.new("ShaderNodeMix")
mx.data_type = "RGBA"
mx.inputs["A"].default_value = (0.8, 0.8, 0.8, 1)
mx.inputs["B"].default_value = (0.05, 0.05, 0.05, 1)
link(nt, wf.outputs["Fac"], mx.inputs["Factor"])
link(nt, mx.outputs["Result"], p.inputs["Base Color"])
items.append((m, "lowsphere", None))

# 14. Vector Displacement（タンジェント空間）と Vector Curves
m, nt, p = mat("VecDisp")
p.inputs["Base Color"].default_value = (0.75, 0.6, 0.45, 1)
p.inputs["Roughness"].default_value = 0.4
tc = nt.nodes.new("ShaderNodeTexCoord")
vcur = nt.nodes.new("ShaderNodeVectorCurve")
vcur.mapping.curves[0].points.new(0.0, 0.5)
vcur.mapping.update()
nz = node(nt, "ShaderNodeTexNoise", Scale=5.0)
link(nt, tc.outputs["Generated"], vcur.inputs["Vector"])
link(nt, vcur.outputs["Vector"], nz.inputs["Vector"])
vd = node(nt, "ShaderNodeVectorDisplacement", Midlevel=0.5, Scale=0.1)
vd.space = "TANGENT"
link(nt, nz.outputs["Color"], vd.inputs["Vector"])
link(nt, vd.outputs["Displacement"], nt.nodes["Material Output"].inputs["Displacement"])
items.append((m, "sphere", None))

# 15. 色の属性を Attribute ノードで読む（float の色・点）と Alpha → ラフネス
m, nt, p = mat("ColorAttr2")
at = nt.nodes.new("ShaderNodeAttribute")
at.attribute_name = "pcol"
link(nt, at.outputs["Color"], p.inputs["Base Color"])
link(nt, at.outputs["Alpha"], p.inputs["Roughness"])


def prep_colattr2(ob):
    me = ob.data
    ca = me.color_attributes.new("pcol", "FLOAT_COLOR", "POINT")
    for i, v in enumerate(me.vertices):
        ca.data[i].color = (0.5 + 0.5 * v.co.x, 0.5 + 0.5 * v.co.y, 0.5 + 0.5 * v.co.z, 0.5 + 0.5 * math.sin(v.co.z * 6))


items.append((m, "sphere", prep_colattr2))

# 16. Light Falloff（発光の強さ）と Geometry の Pointiness 以外の出力
m, nt, p = mat("Falloff")
lf = node(nt, "ShaderNodeLightFalloff", Strength=0.04, Smooth=0.0)
p.inputs["Base Color"].default_value = (0.1, 0.1, 0.1, 1)
p.inputs["Emission Color"].default_value = (0.3, 0.9, 0.5, 1)
link(nt, lf.outputs["Linear"], p.inputs["Emission Strength"])
items.append((m, "sphere", None))

# 床
fm, nt, p = mat("Floor")
tc = nt.nodes.new("ShaderNodeTexCoord")
ck = node(nt, "ShaderNodeTexChecker", Scale=0.5, Color1=(0.5, 0.5, 0.5, 1), Color2=(0.25, 0.25, 0.25, 1))
link(nt, tc.outputs["Object"], ck.inputs["Vector"])
link(nt, ck.outputs["Color"], p.inputs["Base Color"])
p.inputs["Roughness"].default_value = 0.6
bpy.ops.mesh.primitive_plane_add(size=40, location=(0, 0, -1))
bpy.context.object.data.materials.append(fm)

# 4 × 4 に並べる
for i, (m, shape, prep) in enumerate(items):
    col, row = i % 4, i // 4
    x = (col - 1.5) * 2.4
    y = row * 2.4 - 2.2
    if shape == "lowsphere":
        bpy.ops.mesh.primitive_uv_sphere_add(radius=0.9, location=(x, y, 0.0), segments=12, ring_count=8)
    else:
        bpy.ops.mesh.primitive_uv_sphere_add(radius=0.9, location=(x, y, 0.0), segments=64, ring_count=32)
        bpy.ops.object.shade_smooth()
    ob = bpy.context.object
    ob.name = m.name
    ob.rotation_euler = (0.3, 0.2, 0.5)
    ob.data.materials.append(m)
    if prep:
        prep(ob)

# ライトとワールド
bpy.ops.object.light_add(type="SUN", location=(0, 0, 10), rotation=(math.radians(40), math.radians(10), math.radians(30)))
bpy.context.object.data.energy = 3.0
bpy.context.object.data.angle = math.radians(3)
world = bpy.data.worlds.new("World")
world.use_nodes = True
world.node_tree.nodes["Background"].inputs["Color"].default_value = (0.25, 0.3, 0.4, 1)
world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.8
sc.world = world

bpy.ops.object.camera_add(location=(0, -13.0, 7.5), rotation=(math.radians(62), 0, 0))
sc.camera = bpy.context.object
sc.camera.data.lens = 32

bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "nodes2.blend"))
print("saved", os.path.join(here, "nodes2.blend"))
