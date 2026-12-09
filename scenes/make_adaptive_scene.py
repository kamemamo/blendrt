# 段階 26（適応的な細分化）の検証用シーン。どれもサブディビジョンの「Adaptive Subdivision」を使う。
# 上の段: 折り目のある立方体（Catmull-Clark の極限曲面と辺・頂点の折り目、変位なし）・
#         格子の平面（Generated のノイズで動かす。画素の大きさで分ける）・
#         Suzanne（三角形を含むメッシュ。UV のチェッカーで UV のなめらかな補間を見る）
# 下の段: 粗いトーラス（物体の長さで分ける。波で動かす）・シンプルの立方体（双一次、フラット、ボロノイ）・
#         n 角形のふたの円柱（ふたの辺を無限に鋭く。波の輪で動かす）
# 使い方: Blender --background --factory-startup --python scenes/make_adaptive_scene.py
import bpy, os, math

here = os.path.dirname(os.path.abspath(__file__))
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x = 1280
sc.render.resolution_y = 720
sc.cycles.samples = 256
sc.cycles.dicing_rate = 1.0
sc.view_settings.view_transform = "AgX"


def node(nt, idname, **inputs):
    n = nt.nodes.new(idname)
    for k, v in inputs.items():
        n.inputs[k].default_value = v
    return n


def mat(name, method="DISPLACEMENT", color=(0.7, 0.7, 0.7, 1), roughness=0.5):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    m.displacement_method = method
    nt = m.node_tree
    p = nt.nodes["Principled BSDF"]
    p.inputs["Base Color"].default_value = color
    p.inputs["Roughness"].default_value = roughness
    return m, nt, p


def to_disp(nt, sock):
    nt.links.new(sock, nt.nodes["Material Output"].inputs["Displacement"])


def adaptive(ob, simple=False, space="PIXEL", size=1.0):
    md = ob.modifiers.new("Subdivision", "SUBSURF")
    md.subdivision_type = "SIMPLE" if simple else "CATMULL_CLARK"
    md.use_adaptive_subdivision = True
    md.adaptive_space = space
    if space == "PIXEL":
        md.adaptive_pixel_size = size
    else:
        md.adaptive_object_edge_length = size
    return md


def smooth(ob, on=True):
    for p in ob.data.polygons:
        p.use_smooth = on


# 1. 折り目のある立方体（変位なし）
m, nt, p = mat("CubeCrease", color=(0.75, 0.75, 0.78, 1), roughness=0.25)
bpy.ops.mesh.primitive_cube_add(size=1.5, location=(-3.2, 1.6, 0), rotation=(0, 0, math.radians(25)))
ob = bpy.context.object
me = ob.data
ec = me.attributes.new("crease_edge", "FLOAT", "EDGE")
for e in me.edges:
    vz = [me.vertices[i].co.z for i in e.vertices]
    if vz[0] > 0 and vz[1] > 0:
        ec.data[e.index].value = 0.7  # 上の 4 辺
vc = me.attributes.new("crease_vert", "FLOAT", "POINT")
for v in me.vertices:
    if v.co.x < 0 and v.co.y < 0 and v.co.z < 0:
        vc.data[v.index].value = 1.0  # 下の角 1 つ
adaptive(ob)
smooth(ob)
ob.data.materials.append(m)

# 2. 格子の平面: Generated のノイズで動かす。色にも同じノイズ
m, nt, p = mat("PlaneNoise", roughness=0.4)
nz = node(nt, "ShaderNodeTexNoise", Scale=4.0, Detail=3.0)
d = node(nt, "ShaderNodeDisplacement", Midlevel=0.5, Scale=0.5)
nt.links.new(nz.outputs["Fac"], d.inputs["Height"])
to_disp(nt, d.outputs[0])
ramp = nt.nodes.new("ShaderNodeValToRGB")
ramp.color_ramp.elements[0].color = (0.1, 0.25, 0.6, 1)
ramp.color_ramp.elements[1].color = (0.9, 0.8, 0.5, 1)
nt.links.new(nz.outputs["Fac"], ramp.inputs["Fac"])
nt.links.new(ramp.outputs["Color"], p.inputs["Base Color"])
bpy.ops.mesh.primitive_grid_add(x_subdivisions=6, y_subdivisions=6, size=2.4, location=(0, 1.6, -0.6))
ob = bpy.context.object
adaptive(ob)
smooth(ob)
ob.data.materials.append(m)

# 3. Suzanne: UV のチェッカー（UV のなめらかな補間）と、弱い変位
m, nt, p = mat("MonkeyUV", roughness=0.4)
tc = nt.nodes.new("ShaderNodeTexCoord")
ck = node(nt, "ShaderNodeTexChecker", Scale=12.0, Color1=(0.9, 0.85, 0.7, 1), Color2=(0.6, 0.15, 0.1, 1))
nt.links.new(tc.outputs["UV"], ck.inputs["Vector"])
nt.links.new(ck.outputs["Color"], p.inputs["Base Color"])
nz = node(nt, "ShaderNodeTexNoise", Scale=8.0, Detail=2.0)
d = node(nt, "ShaderNodeDisplacement", Midlevel=0.5, Scale=0.04)
nt.links.new(nz.outputs["Fac"], d.inputs["Height"])
to_disp(nt, d.outputs[0])
bpy.ops.mesh.primitive_monkey_add(size=1.6, location=(3.2, 1.6, 0), rotation=(0, 0, math.radians(-20)))
ob = bpy.context.object
adaptive(ob)
smooth(ob)
ob.data.materials.append(m)

# 4. 粗いトーラス: 物体の長さで分ける（0.02）。波で動かす
m, nt, p = mat("TorusWave", color=(0.55, 0.5, 0.8, 1), roughness=0.3)
wv = node(nt, "ShaderNodeTexWave", Scale=3.0, Distortion=1.5)
d = node(nt, "ShaderNodeDisplacement", Midlevel=0.5, Scale=0.12)
nt.links.new(wv.outputs["Fac"], d.inputs["Height"])
to_disp(nt, d.outputs[0])
bpy.ops.mesh.primitive_torus_add(major_segments=16, minor_segments=8, major_radius=0.9, minor_radius=0.4,
                                 location=(-3.2, -1.6, -0.3))
ob = bpy.context.object
adaptive(ob, space="OBJECT", size=0.02)
smooth(ob)
ob.data.materials.append(m)

# 5. シンプルの立方体（双一次、フラット）: ボロノイで動かし、バンプも足す
m, nt, p = mat("CubeSimple", "BOTH", (0.3, 0.6, 0.35, 1), 0.5)
vo = node(nt, "ShaderNodeTexVoronoi", Scale=5.0)
d = node(nt, "ShaderNodeDisplacement", Midlevel=0.0, Scale=0.2)
nt.links.new(vo.outputs["Distance"], d.inputs["Height"])
to_disp(nt, d.outputs[0])
bpy.ops.mesh.primitive_cube_add(size=1.5, location=(0, -1.6, 0), rotation=(0, 0, math.radians(30)))
ob = bpy.context.object
adaptive(ob, simple=True)
smooth(ob, False)
ob.data.materials.append(m)

# 6. n 角形のふたの円柱: ふたの辺を無限に鋭く。波の輪で動かす
m, nt, p = mat("CylNgon", color=(0.85, 0.75, 0.3, 1), roughness=0.25)
rg = node(nt, "ShaderNodeTexWave", Scale=3.0, Distortion=1.0)
rg.wave_type = "RINGS"
d = node(nt, "ShaderNodeDisplacement", Midlevel=0.5, Scale=0.08)
nt.links.new(rg.outputs["Fac"], d.inputs["Height"])
to_disp(nt, d.outputs[0])
bpy.ops.mesh.primitive_cylinder_add(vertices=12, radius=0.8, depth=1.6, location=(3.2, -1.6, -0.2))
ob = bpy.context.object
me = ob.data
ec = me.attributes.new("crease_edge", "FLOAT", "EDGE")
for e in me.edges:
    vz = [me.vertices[i].co.z for i in e.vertices]
    if abs(vz[0] - vz[1]) < 1e-4:
        ec.data[e.index].value = 1.0  # ふたの縁
adaptive(ob)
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
bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "adaptive.blend"))
