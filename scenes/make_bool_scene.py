# 段階 27（凸でないオペランドのブーリアン）の検証用シーン。
# トーラス・L 字の柱・星形の柱・十字・穴の並び（1 つのメッシュにばらばらの円柱）・階段の形の柱・
# 同じ平面で重なるくぼみ・凹んだ物体どうしの共通部分を、Exact ソルバーで差・和・積にする。
# マテリアルは UV のチェッカーと Generated の縞なので、UV とテクスチャ空間の違いも絵に出る。
# 使い方: Blender --background --factory-startup --python scenes/make_bool_scene.py
import bpy, bmesh, os, math

here = os.path.dirname(os.path.abspath(__file__))
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x = 1280
sc.render.resolution_y = 720
sc.cycles.samples = 256
sc.view_settings.view_transform = "AgX"


def checker_mat(name, color):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    bsdf = nt.nodes["Principled BSDF"]
    tc = nt.nodes.new("ShaderNodeTexCoord")
    ck = nt.nodes.new("ShaderNodeTexChecker")
    ck.inputs["Scale"].default_value = 8.0
    ck.inputs["Color1"].default_value = color
    ck.inputs["Color2"].default_value = (0.9, 0.9, 0.9, 1)
    wave = nt.nodes.new("ShaderNodeTexWave")
    wave.inputs["Scale"].default_value = 3.0
    mix = nt.nodes.new("ShaderNodeMix")
    mix.data_type = "RGBA"
    mix.blend_type = "MULTIPLY"
    mix.inputs["Factor"].default_value = 0.35
    nt.links.new(tc.outputs["UV"], ck.inputs["Vector"])
    nt.links.new(tc.outputs["Generated"], wave.inputs["Vector"])
    nt.links.new(ck.outputs["Color"], mix.inputs["A"])
    nt.links.new(wave.outputs["Color"], mix.inputs["B"])
    nt.links.new(mix.outputs["Result"], bsdf.inputs["Base Color"])
    bsdf.inputs["Roughness"].default_value = 0.4
    return m


mats = [
    checker_mat("Red", (0.8, 0.15, 0.1, 1)),
    checker_mat("Green", (0.15, 0.6, 0.2, 1)),
    checker_mat("Blue", (0.1, 0.25, 0.8, 1)),
    checker_mat("Gold", (0.8, 0.55, 0.1, 1)),
]


def place(ob, i):
    ob.location.x = (i % 4 - 1.5) * 3.0
    ob.location.y = (i // 4) * 3.2
    ob.data.materials.append(mats[i % len(mats)])


def smooth(ob):
    for p in ob.data.polygons:
        p.use_smooth = True


def cutter(name, me, loc, rot=(0, 0, 0), scale=(1, 1, 1), mat=None):
    ob = bpy.data.objects.new(name, me)
    sc.collection.objects.link(ob)
    ob.location = loc
    ob.rotation_euler = rot
    ob.scale = scale
    ob.hide_render = True
    ob.display_type = "WIRE"
    if mat is not None:
        me.materials.append(mat)
    return ob


def prism(name, pts2, z0, z1):
    """xy の多角形（反時計回り）を z0..z1 に押し出した柱（凹でもよい）"""
    me = bpy.data.meshes.new(name)
    n = len(pts2)
    verts = [(x, y, z0) for x, y in pts2] + [(x, y, z1) for x, y in pts2]
    faces = [list(reversed(range(n))), list(range(n, 2 * n))]
    for i in range(n):
        j = (i + 1) % n
        faces.append([i, j, n + j, n + i])
    me.from_pydata(verts, [], faces)
    me.update()
    return me


def boolean(ob, target, op, name="Bool"):
    b = ob.modifiers.new(name, "BOOLEAN")
    b.solver = "EXACT"
    if isinstance(target, bpy.types.Collection):
        b.operand_type = "COLLECTION"
        b.collection = target
    else:
        b.object = target
    b.operation = op
    return b


def torus_mesh(name, R, r, seg=24, rseg=12):
    bpy.ops.mesh.primitive_torus_add(major_segments=seg, minor_segments=rseg, major_radius=R, minor_radius=r)
    o = bpy.context.object
    me = o.data
    me.name = name
    bpy.data.objects.remove(o)
    return me


def cyl_mesh(name, r, depth, n=24):
    bpy.ops.mesh.primitive_cylinder_add(vertices=n, radius=r, depth=depth)
    o = bpy.context.object
    me = o.data
    me.name = name
    bpy.data.objects.remove(o)
    return me


i = 0
# 1. 立方体からトーラス（穴のある物体）を引く
bpy.ops.mesh.primitive_cube_add(size=1.6)
ob = bpy.context.object
ob.name = "TorusDiff"
place(ob, i); i += 1
c = cutter("TorusCut", torus_mesh("TorusCut", 0.75, 0.3), (ob.location.x, ob.location.y, ob.location.z + 0.55), rot=(0.35, 0.0, 0.2))
boolean(ob, c, "DIFFERENCE")

# 2. なめらかな円柱から L 字の柱を引く（上の面と同じ高さ: 同じ平面で重なる）
bpy.ops.mesh.primitive_cylinder_add(vertices=32, radius=0.85, depth=1.4)
ob = bpy.context.object
ob.name = "LDiff"
smooth(ob)
place(ob, i); i += 1
L = [(0, 0), (1.2, 0), (1.2, 0.35), (0.35, 0.35), (0.35, 1.2), (0, 1.2)]
c = cutter("LCut", prism("LCut", L, -0.45, 0.7), (ob.location.x - 0.15, ob.location.y - 0.15, ob.location.z), rot=(0, 0, 0.4),
           mat=mats[3])
boolean(ob, c, "DIFFERENCE")

# 3. 球に星形の柱を足す
bpy.ops.mesh.primitive_uv_sphere_add(segments=24, ring_count=12, radius=0.8)
ob = bpy.context.object
ob.name = "StarUnion"
smooth(ob)
place(ob, i); i += 1
star = []
for k in range(10):
    a = math.pi / 2 + k * math.pi / 5
    rr = 1.15 if k % 2 == 0 else 0.45
    star.append((rr * math.cos(a), rr * math.sin(a)))
c = cutter("StarCut", prism("StarCut", star, -0.25, 0.25), (ob.location.x, ob.location.y, ob.location.z + 0.1), rot=(0.5, 0.2, 0.0),
           mat=mats[2])
b = boolean(ob, c, "UNION")
b.material_mode = "TRANSFER"

# 4. 二十面体の球と十字の共通部分
bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=3, radius=0.95)
ob = bpy.context.object
ob.name = "CrossInter"
smooth(ob)
place(ob, i); i += 1
cross = [(-0.3, -1), (0.3, -1), (0.3, -0.3), (1, -0.3), (1, 0.3), (0.3, 0.3), (0.3, 1), (-0.3, 1), (-0.3, 0.3), (-1, 0.3), (-1, -0.3),
         (-0.3, -0.3)]
c = cutter("CrossCut", prism("CrossCut", cross, -1.2, 1.2), ob.location, rot=(0.6, 0.3, 0.2))
boolean(ob, c, "INTERSECT")

# 5. 板に穴の並び（ばらばらの 6 本の円柱を 1 つのメッシュにしたもの）
bpy.ops.mesh.primitive_cube_add(size=1.0)
ob = bpy.context.object
ob.name = "HolesDiff"
ob.scale = (2.4, 1.8, 0.3)
bpy.ops.object.transform_apply(scale=True)
place(ob, i); i += 1
bm = bmesh.new()
for k in range(6):
    x = -0.8 + (k % 3) * 0.8
    y = -0.42 + (k // 3) * 0.84
    m = bmesh.ops.create_cone(bm, cap_ends=True, segments=16, radius1=0.17 + 0.03 * k, radius2=0.17 + 0.03 * k, depth=1.0)
    bmesh.ops.translate(bm, vec=(x, y, 0.0), verts=m["verts"])
me = bpy.data.meshes.new("HolesCut")
bm.to_mesh(me)
bm.free()
c = cutter("HolesCut", me, ob.location, rot=(0.25, 0.0, 0.0))
boolean(ob, c, "DIFFERENCE")

# 6. なめらかなトーラスから、階段の形の柱（横から見て凹）を引く
ob = bpy.data.objects.new("StepDiff", torus_mesh("StepTorus", 0.8, 0.35, 32, 16))
sc.collection.objects.link(ob)
smooth(ob)
place(ob, i); i += 1
step = [(-0.9, -0.5), (0.9, -0.5), (0.9, -0.1), (0.3, -0.1), (0.3, 0.3), (-0.3, 0.3), (-0.3, 0.7), (-0.9, 0.7)]
me = prism("StepCut", step, -0.5, 0.5)
c = cutter("StepCut", me, (ob.location.x + 0.3, ob.location.y - 0.35, ob.location.z + 0.1), rot=(math.pi / 2, 0.0, 0.5), mat=mats[1])
boolean(ob, c, "DIFFERENCE")

# 7. 立方体の上の面に、同じ高さの溝（凹の柱）を彫り、横からトーラスを足す（2 つのモディファイア）
bpy.ops.mesh.primitive_cube_add(size=1.5)
ob = bpy.context.object
ob.name = "GrooveDiff"
place(ob, i); i += 1
U = [(-0.6, -0.6), (0.6, -0.6), (0.6, 0.6), (0.3, 0.6), (0.3, -0.3), (-0.3, -0.3), (-0.3, 0.6), (-0.6, 0.6)]
c = cutter("GrooveCut", prism("GrooveCut", U, 0.4, 0.75), ob.location)
boolean(ob, c, "DIFFERENCE")
c2 = cutter("SideTorus", torus_mesh("SideTorus", 0.5, 0.15, 24, 10), (ob.location.x + 0.75, ob.location.y, ob.location.z - 0.1),
            rot=(0, math.pi / 2, 0), mat=mats[0])
b = boolean(ob, c2, "UNION", "Bool2")
b.material_mode = "TRANSFER"

# 8. トーラスと、ねじったトーラスの共通部分（凹んだ物体どうし）
ob = bpy.data.objects.new("TorusInter", torus_mesh("TorusA", 0.75, 0.35, 32, 16))
sc.collection.objects.link(ob)
smooth(ob)
place(ob, i); i += 1
c = cutter("TorusB", torus_mesh("TorusB", 0.6, 0.4, 32, 16), (ob.location.x + 0.3, ob.location.y, ob.location.z), rot=(1.2, 0.0, 0.3))
boolean(ob, c, "INTERSECT")

# 床・光・カメラ
bpy.ops.mesh.primitive_plane_add(size=60, location=(0, 0, -1.1))
floor = bpy.context.object
fm = bpy.data.materials.new("Floor")
fm.use_nodes = True
fm.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.5, 0.5, 0.5, 1)
floor.data.materials.append(fm)
bpy.ops.object.light_add(type="SUN", rotation=(math.radians(45), math.radians(15), math.radians(35)))
bpy.context.object.data.energy = 3.0
w = bpy.data.worlds.new("World")
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.35, 0.4, 0.5, 1)
sc.world = w
bpy.ops.object.camera_add(location=(0, -6.2, 6.0), rotation=(math.radians(52), 0, 0))
cam = bpy.context.object
cam.data.lens = 24
sc.camera = cam
for o in sc.objects:
    o.select_set(False)
bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "bool.blend"))
print("saved", os.path.join(here, "bool.blend"))
