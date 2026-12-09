# 段階 25（形を動かす変位）の検証用シーン。
# 上の段: 細かく分けた平面（Generated のノイズ、色も同じノイズ）・UV の球（UV の波。継ぎ目で割れないか）・
#         フラットな立方体（ボロノイ、Displacement and Bump）
# 下の段: トーラス（Vector Displacement、オブジェクト空間）・シャープな辺の円柱（角の法線を持つメッシュ）・
#         バンプだけの球（2 と同じ波、比べる用）
# 使い方: Blender --background --factory-startup --python scenes/make_disp_scene.py
import bpy, os, math

here = os.path.dirname(os.path.abspath(__file__))
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x = 1280
sc.render.resolution_y = 720
sc.cycles.samples = 256
sc.view_settings.view_transform = "AgX"


def node(nt, idname, **inputs):
    n = nt.nodes.new(idname)
    for k, v in inputs.items():
        n.inputs[k].default_value = v
    return n


def disp_mat(name, method, color=(0.7, 0.7, 0.7, 1), roughness=0.5):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    if hasattr(m, "displacement_method"):
        m.displacement_method = method
    else:
        m.cycles.displacement_method = method
    nt = m.node_tree
    p = nt.nodes["Principled BSDF"]
    p.inputs["Base Color"].default_value = color
    p.inputs["Roughness"].default_value = roughness
    return m, nt, p


def to_disp(nt, sock):
    nt.links.new(sock, nt.nodes["Material Output"].inputs["Displacement"])


def subdiv(ob, levels, simple=True):
    md = ob.modifiers.new("Subdivision", "SUBSURF")
    md.subdivision_type = "SIMPLE" if simple else "CATMULL_CLARK"
    md.levels = levels
    md.render_levels = levels
    return md


def smooth(ob, on=True):
    for p in ob.data.polygons:
        p.use_smooth = on


objs = []

# 1. 平面: Generated のノイズで動かす。色にも同じノイズ（Generated は動かす前の位置で決まる）
m, nt, p = disp_mat("PlaneNoise", "DISPLACEMENT", roughness=0.4)
nz = node(nt, "ShaderNodeTexNoise", Scale=4.0, Detail=3.0)
d = node(nt, "ShaderNodeDisplacement", Midlevel=0.5, Scale=0.5)
nt.links.new(nz.outputs["Fac"], d.inputs["Height"])
to_disp(nt, d.outputs[0])
ramp = nt.nodes.new("ShaderNodeValToRGB")
ramp.color_ramp.elements[0].color = (0.1, 0.25, 0.6, 1)
ramp.color_ramp.elements[1].color = (0.9, 0.8, 0.5, 1)
nt.links.new(nz.outputs["Fac"], ramp.inputs["Fac"])
nt.links.new(ramp.outputs["Color"], p.inputs["Base Color"])
bpy.ops.mesh.primitive_plane_add(size=2.4, location=(-3.2, 1.6, -0.6))
ob = bpy.context.object
subdiv(ob, 7)
smooth(ob)
ob.data.materials.append(m)

# 2. UV の球: UV の波で動かす（UV の継ぎ目と極）
m, nt, p = disp_mat("SphereWave", "DISPLACEMENT", (0.8, 0.35, 0.2, 1), 0.35)
tc = nt.nodes.new("ShaderNodeTexCoord")
wv = node(nt, "ShaderNodeTexWave", Scale=4.0, Distortion=2.0)
nt.links.new(tc.outputs["UV"], wv.inputs["Vector"])
d = node(nt, "ShaderNodeDisplacement", Midlevel=0.5, Scale=0.15)
nt.links.new(wv.outputs["Fac"], d.inputs["Height"])
to_disp(nt, d.outputs[0])
bpy.ops.mesh.primitive_uv_sphere_add(segments=128, ring_count=64, radius=1.0, location=(0, 1.6, 0))
ob = bpy.context.object
smooth(ob)
ob.data.materials.append(m)
sphere_mesh = ob.data

# 3. フラットな立方体（細かく分けて、フラットのまま）: ボロノイで動かし、バンプも足す
m, nt, p = disp_mat("CubeBoth", "BOTH", (0.3, 0.6, 0.35, 1), 0.5)
vo = node(nt, "ShaderNodeTexVoronoi", Scale=5.0)
d = node(nt, "ShaderNodeDisplacement", Midlevel=0.0, Scale=0.25)
nt.links.new(vo.outputs["Distance"], d.inputs["Height"])
to_disp(nt, d.outputs[0])
bpy.ops.mesh.primitive_cube_add(size=1.6, location=(3.2, 1.6, 0), rotation=(0, 0, math.radians(30)))
ob = bpy.context.object
subdiv(ob, 4)
smooth(ob, False)
ob.data.materials.append(m)

# 4. トーラス: Vector Displacement（オブジェクト空間、ノイズの色 − 0.5）
m, nt, p = disp_mat("TorusVector", "DISPLACEMENT", (0.55, 0.5, 0.8, 1), 0.3)
nz = node(nt, "ShaderNodeTexNoise", Scale=3.0, Detail=2.0)
vd = nt.nodes.new("ShaderNodeVectorDisplacement")
vd.space = "OBJECT"
vd.inputs["Midlevel"].default_value = 0.5
vd.inputs["Scale"].default_value = 0.35
nt.links.new(nz.outputs["Color"], vd.inputs["Vector"])
to_disp(nt, vd.outputs[0])
bpy.ops.mesh.primitive_torus_add(major_segments=96, minor_segments=48, major_radius=0.9, minor_radius=0.4,
                                 location=(-3.2, -1.6, -0.3))
ob = bpy.context.object
smooth(ob)
ob.data.materials.append(m)

# 5. シャープな辺の円柱（側面はスムーズ、ふたはフラット）: 波の輪で動かす（角の法線を持つメッシュ）。
#    チェッカーのような不連続なテクスチャは、境目の上の頂点がわずかな位置の差でどちらにも転ぶので使わない
m, nt, p = disp_mat("CylSharp", "DISPLACEMENT", (0.85, 0.75, 0.3, 1), 0.25)
ck = node(nt, "ShaderNodeTexWave", Scale=3.0, Distortion=1.0)
ck.wave_type = "RINGS"
d = node(nt, "ShaderNodeDisplacement", Midlevel=0.5, Scale=0.12)
nt.links.new(ck.outputs["Fac"], d.inputs["Height"])
to_disp(nt, d.outputs[0])
bpy.ops.mesh.primitive_cylinder_add(vertices=64, radius=0.8, depth=1.6, location=(0, -1.6, -0.2))
ob = bpy.context.object
subdiv(ob, 3)
for poly in ob.data.polygons:
    poly.use_smooth = abs(poly.normal.z) < 0.5
ob.data.materials.append(m)

# 6. バンプだけの球（2 と同じ波。形は動かない）
m, nt, p = disp_mat("SphereBump", "BUMP", (0.8, 0.35, 0.2, 1), 0.35)
tc = nt.nodes.new("ShaderNodeTexCoord")
wv = node(nt, "ShaderNodeTexWave", Scale=4.0, Distortion=2.0)
nt.links.new(tc.outputs["UV"], wv.inputs["Vector"])
d = node(nt, "ShaderNodeDisplacement", Midlevel=0.5, Scale=0.15)
nt.links.new(wv.outputs["Fac"], d.inputs["Height"])
to_disp(nt, d.outputs[0])
bpy.ops.mesh.primitive_uv_sphere_add(segments=128, ring_count=64, radius=1.0, location=(3.2, -1.6, 0))
ob = bpy.context.object
smooth(ob)
ob.data.materials.append(m)

# 床・光・カメラ
bpy.ops.mesh.primitive_plane_add(size=60, location=(0, 0, -1.2))
floor = bpy.context.object
fm = bpy.data.materials.new("Floor")
fm.use_nodes = True
fm.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.35, 0.35, 0.35, 1)
floor.data.materials.append(fm)
bpy.ops.object.light_add(type="SUN", rotation=(math.radians(62), math.radians(5), math.radians(-40)))
bpy.context.object.data.energy = 3.0
bpy.context.object.data.angle = math.radians(2)
bpy.ops.object.light_add(type="AREA", location=(-5, -6, 6))
a = bpy.context.object
a.data.energy = 1200
a.data.size = 2.0
a.rotation_euler = (math.radians(45), math.radians(-30), 0)
w = bpy.data.worlds.new("World")
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.25, 0.3, 0.4, 1)
sc.world = w
bpy.ops.object.camera_add(location=(0, -9.5, 7.0), rotation=(math.radians(55), 0, 0))
cam = bpy.context.object
cam.data.lens = 32
sc.camera = cam
for o in sc.objects:
    o.select_set(False)
bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "disp.blend"))
