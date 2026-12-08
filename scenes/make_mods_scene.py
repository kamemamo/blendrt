# 段階 11（CLI のモディファイア）の検証用シーン。
# サブディビジョン（折り目・境界・UV の扱い・Simple・極限曲面なし）、配列、ミラー（二等分・UV の反転・
# ミラー用オブジェクト）、辺の分離、Smooth by Angle、Weld、Solidify、ブーリアン（凸な物体）を並べる。
# マテリアルは UV のチェッカーと Generated の縞なので、UV とテクスチャ空間の違いも絵に出る。
# 使い方: Blender --background --factory-startup --python scenes/make_mods_scene.py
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
col = 0


def place(ob, i):
    ob.location.x = (i % 6 - 2.5) * 2.6
    ob.location.y = (i // 6) * 2.8
    ob.data.materials.append(mats[i % len(mats)])


def smooth(ob):
    for p in ob.data.polygons:
        p.use_smooth = True


i = 0
# 1. 立方体 + サブディビジョン（既定）
bpy.ops.mesh.primitive_cube_add(size=1.4)
ob = bpy.context.object
ob.name = "Sub_Default"
smooth(ob)
ob.modifiers.new("Subdivision", "SUBSURF")
place(ob, i); i += 1

# 2. 折り目（辺 0.5 と 1.0、頂点 0.8）
bpy.ops.mesh.primitive_cube_add(size=1.4)
ob = bpy.context.object
ob.name = "Sub_Crease"
smooth(ob)
me = ob.data
ce = me.attributes.new("crease_edge", "FLOAT", "EDGE")
for k, e in enumerate(me.edges):
    ce.data[k].value = [0.0, 1.0, 0.5, 0.0, 0.3, 0.0, 0.0, 1.0, 0.0, 0.7, 0.0, 0.0][k % 12]
cv = me.attributes.new("crease_vert", "FLOAT", "POINT")
cv.data[0].value = 0.8
m = ob.modifiers.new("Subdivision", "SUBSURF")
m.render_levels = 3
place(ob, i); i += 1

# 3. 格子の平面（境界・既定の All）
bpy.ops.mesh.primitive_grid_add(x_subdivisions=4, y_subdivisions=3, size=1.6)
ob = bpy.context.object
ob.name = "Sub_GridAll"
ob.rotation_euler.x = math.radians(60)
smooth(ob)
ob.modifiers.new("Subdivision", "SUBSURF")
place(ob, i); i += 1

# 4. 格子の平面（Keep Corners）
bpy.ops.mesh.primitive_grid_add(x_subdivisions=4, y_subdivisions=3, size=1.6)
ob = bpy.context.object
ob.name = "Sub_GridCorners"
ob.rotation_euler.x = math.radians(60)
smooth(ob)
m = ob.modifiers.new("Subdivision", "SUBSURF")
m.boundary_smooth = "PRESERVE_CORNERS"
place(ob, i); i += 1

# 5. 円柱（n 角形のふた）+ UV Smooth = All
bpy.ops.mesh.primitive_cylinder_add(vertices=7, radius=0.7, depth=1.4)
ob = bpy.context.object
ob.name = "Sub_CylUVAll"
smooth(ob)
m = ob.modifiers.new("Subdivision", "SUBSURF")
m.uv_smooth = "SMOOTH_ALL"
place(ob, i); i += 1

# 6. 円柱 + UV Smooth = None（線形）+ Keep Corners and Junctions
bpy.ops.mesh.primitive_cylinder_add(vertices=7, radius=0.7, depth=1.4)
ob = bpy.context.object
ob.name = "Sub_CylUVCorners"
smooth(ob)
m = ob.modifiers.new("Subdivision", "SUBSURF")
m.uv_smooth = "PRESERVE_CORNERS_AND_JUNCTIONS"
place(ob, i); i += 1

# 7. Simple
bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=1, radius=0.8)
ob = bpy.context.object
ob.name = "Sub_Simple"
m = ob.modifiers.new("Subdivision", "SUBSURF")
m.subdivision_type = "SIMPLE"
place(ob, i); i += 1

# 8. 極限曲面を使わない（三角形のメッシュ）
bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=1, radius=0.8)
ob = bpy.context.object
ob.name = "Sub_NoLimit"
smooth(ob)
m = ob.modifiers.new("Subdivision", "SUBSURF")
m.use_limit_surface = False
place(ob, i); i += 1

# 9. 配列（相対・結合）→ サブディビジョン
bpy.ops.mesh.primitive_cube_add(size=0.4)
ob = bpy.context.object
ob.name = "Arr_MergeSub"
smooth(ob)
m = ob.modifiers.new("Array", "ARRAY")
m.count = 4
m.use_merge_vertices = True
ob.modifiers.new("Subdivision", "SUBSURF")
place(ob, i); i += 1
ob.location.x -= 0.6

# 10. 配列（一定 + オブジェクト）と UV のずらし
bpy.ops.object.empty_add(location=(0, 0, 0))
emp = bpy.context.object
emp.name = "ArrOffset"
emp.rotation_euler.z = math.radians(25)
emp.scale = (0.85, 0.85, 0.85)
bpy.ops.mesh.primitive_cube_add(size=0.5)
ob = bpy.context.object
ob.name = "Arr_Object"
m = ob.modifiers.new("Array", "ARRAY")
m.count = 5
m.use_relative_offset = False
m.use_constant_offset = True
m.constant_offset_displace = (0.0, 0.0, 0.35)
m.use_object_offset = True
m.offset_object = emp
m.offset_u = 0.1
place(ob, i); i += 1
emp.location = ob.location
ob.location.z -= 0.6

# 11. ミラー（X、結合、二等分）+ UV の反転
bpy.ops.mesh.primitive_uv_sphere_add(segments=12, ring_count=8, radius=0.6, location=(0.25, 0, 0))
ob = bpy.context.object
ob.name = "Mir_Bisect"
smooth(ob)
bpy.ops.object.transform_apply(location=True)
m = ob.modifiers.new("Mirror", "MIRROR")
m.use_bisect_axis[0] = True
m.use_mirror_u = True
place(ob, i); i += 1

# 12. ミラー（ミラー用オブジェクト、Y と Z）
bpy.ops.object.empty_add()
memp = bpy.context.object
memp.name = "MirrorObj"
bpy.ops.mesh.primitive_cone_add(vertices=8, radius1=0.4, depth=0.6, location=(0.3, 0.35, 0.3))
ob = bpy.context.object
ob.name = "Mir_Object"
bpy.ops.object.transform_apply(location=True)
m = ob.modifiers.new("Mirror", "MIRROR")
m.use_axis = (False, True, True)
m.mirror_object = memp
place(ob, i); i += 1
memp.location = (ob.location.x + 0.1, ob.location.y - 0.05, ob.location.z)
memp.rotation_euler.z = math.radians(20)

# 13. 辺の分離
bpy.ops.mesh.primitive_cylinder_add(vertices=10, radius=0.6, depth=1.2)
ob = bpy.context.object
ob.name = "EdgeSplit"
smooth(ob)
ob.modifiers.new("EdgeSplit", "EDGE_SPLIT")
place(ob, i); i += 1

# 14. Smooth by Angle
bpy.ops.mesh.primitive_cylinder_add(vertices=10, radius=0.6, depth=1.2)
ob = bpy.context.object
ob.name = "SmoothByAngle"
bpy.ops.object.shade_auto_smooth(angle=math.radians(40))
place(ob, i); i += 1

# 15. スムーズとフラットの面が混ざり、シャープ辺もある
bpy.ops.mesh.primitive_uv_sphere_add(segments=16, ring_count=10, radius=0.7)
ob = bpy.context.object
ob.name = "MixedSharp"
me = ob.data
for k, p in enumerate(me.polygons):
    p.use_smooth = k % 5 != 0
sh = me.attributes.new("sharp_edge", "BOOLEAN", "EDGE")
for k in range(len(me.edges)):
    sh.data[k].value = k % 7 == 0
place(ob, i); i += 1

# 16. Weld（重なった頂点をまとめてからサブディビジョン）
bpy.ops.mesh.primitive_cube_add(size=1.2)
ob = bpy.context.object
ob.name = "WeldSub"
smooth(ob)
bm = bmesh.new()
bm.from_mesh(ob.data)
bmesh.ops.split_edges(bm, edges=bm.edges[:])
bm.to_mesh(ob.data)
bm.free()
ob.modifiers.new("Weld", "WELD")
ob.modifiers.new("Subdivision", "SUBSURF")
place(ob, i); i += 1

# 17. Solidify
bpy.ops.mesh.primitive_uv_sphere_add(segments=14, ring_count=8, radius=0.7)
ob = bpy.context.object
ob.name = "Solidify"
smooth(ob)
bm = bmesh.new()
bm.from_mesh(ob.data)
bmesh.ops.delete(bm, geom=[f for f in bm.faces if f.calc_center_median().z > 0.3], context="FACES")
bm.to_mesh(ob.data)
bm.free()
m = ob.modifiers.new("Solidify", "SOLIDIFY")
m.thickness = 0.12
place(ob, i); i += 1

# 18. ブーリアン（凸な箱で引く・足す・重なり）
bpy.ops.mesh.primitive_cube_add(size=1.3)
ob = bpy.context.object
ob.name = "BoolDiff"
place(ob, i); i += 1
for k, (loc, op) in enumerate([((0.45, -0.45, 0.45), "DIFFERENCE"), ((-0.5, 0.0, -0.2), "DIFFERENCE"), ((0.0, 0.0, 0.75), "UNION")]):
    bpy.ops.mesh.primitive_cube_add(size=0.7, location=(ob.location.x + loc[0], ob.location.y + loc[1], ob.location.z + loc[2]))
    cut = bpy.context.object
    cut.name = f"Cutter{k}"
    cut.rotation_euler = (0.3 * k, 0.5, 0.2)
    cut.hide_render = True
    cut.display_type = "WIRE"
    b = ob.modifiers.new(f"Bool{k}", "BOOLEAN")
    b.object = cut
    b.operation = op

# 19. Simple（四角形だけのトーラス）
bpy.ops.mesh.primitive_torus_add(major_segments=12, minor_segments=6, major_radius=0.6, minor_radius=0.25)
ob = bpy.context.object
ob.name = "Sub_SimpleQuad"
m = ob.modifiers.new("Subdivision", "SUBSURF")
m.subdivision_type = "SIMPLE"
place(ob, i); i += 1

# 20. Solidify（厚みを揃える・高品質な法線・中央・縁に折り目）→ サブディビジョン
bpy.ops.mesh.primitive_grid_add(x_subdivisions=6, y_subdivisions=6, size=1.6)
ob = bpy.context.object
ob.name = "Solid_Even"
for v in ob.data.vertices:
    v.co.z = 0.25 * math.sin(v.co.x * 3.0) * math.cos(v.co.y * 2.0)
smooth(ob)
m = ob.modifiers.new("Solidify", "SOLIDIFY")
m.thickness = 0.2
m.offset = 0.0
m.use_even_offset = True
m.use_quality_normals = True
m.edge_crease_inner = 1.0
m.edge_crease_outer = 1.0
m.edge_crease_rim = 1.0
ob.modifiers.new("Subdivision", "SUBSURF")
place(ob, i); i += 1

# 21. Solidify（厚み制限・角度での制限・法線の反転・素材のずらし）
bpy.ops.mesh.primitive_cone_add(vertices=9, radius1=0.7, depth=1.0)
ob = bpy.context.object
ob.name = "Solid_Clamp"
me = ob.data
bm = bmesh.new()
bm.from_mesh(me)
bmesh.ops.delete(bm, geom=[f for f in bm.faces if len(f.verts) > 4], context="FACES")
bm.to_mesh(me)
bm.free()
m = ob.modifiers.new("Solidify", "SOLIDIFY")
m.thickness = 0.4
m.thickness_clamp = 0.5
m.use_thickness_angle_clamp = True
m.use_flip_normals = True
m.material_offset = 1
m.material_offset_rim = 1
place(ob, i); i += 1
ob.data.materials.append(mats[0])

# 22. なめらかな円柱から、側面を削る箱と、上の面と同じ高さの箱（同じ平面で重なる）を引く
bpy.ops.mesh.primitive_cylinder_add(vertices=24, radius=0.7, depth=1.2)
ob = bpy.context.object
ob.name = "BoolSmooth"
smooth(ob)
place(ob, i); i += 1
base = ob.location.copy()
for k, (loc, size, rot) in enumerate([((0.6, 0.0, 0.1), (0.5, 0.4, 0.5), (0, 0, 0.3)), ((-0.2, 0.2, 0.45), (0.3, 0.3, 0.3), (0, 0, 0.5))]):
    bpy.ops.mesh.primitive_cube_add(size=1.0, location=(base.x + loc[0], base.y + loc[1], base.z + loc[2]))
    cut = bpy.context.object
    cut.name = f"SmoothCutter{k}"
    cut.scale = size
    cut.rotation_euler.z = rot[2]
    cut.hide_render = True
    b = ob.modifiers.new(f"Bool{k}", "BOOLEAN")
    b.object = cut
    b.operation = "DIFFERENCE"
# 上の面と同じ高さにそろえる（箱の上面 = 円柱の上面）
bpy.context.view_layer.update()
c1 = bpy.data.objects["SmoothCutter1"]
c1.location.z = base.z + 0.6 - 0.15

# 23. 二十面体の球と、傾けた立方体の共通部分
bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=2, radius=0.75)
ob = bpy.context.object
ob.name = "BoolInter"
smooth(ob)
place(ob, i); i += 1
bpy.ops.mesh.primitive_cube_add(size=1.1, location=ob.location, rotation=(0.4, 0.3, 0.2))
cut = bpy.context.object
cut.name = "InterCutter"
cut.hide_render = True
b = ob.modifiers.new("Bool", "BOOLEAN")
b.object = cut
b.operation = "INTERSECT"

# 24. 立方体に、底面をそろえた箱と、横の面に接する箱を足す（コレクション、マテリアルの転送）
bpy.ops.mesh.primitive_cube_add(size=1.0)
ob = bpy.context.object
ob.name = "BoolUnion"
place(ob, i); i += 1
colu = bpy.data.collections.new("UnionCutters")
sc.collection.children.link(colu)
for k, (loc, size) in enumerate([((0.5, 0.3, -0.25), (0.6, 0.4, 0.5)), ((0.0, -0.7, 0.1), (0.4, 0.4, 0.4))]):
    me2 = bpy.data.meshes.new(f"UnionCutter{k}")
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=1.0)
    bm.to_mesh(me2)
    bm.free()
    cut = bpy.data.objects.new(f"UnionCutter{k}", me2)
    colu.objects.link(cut)
    cut.location = (ob.location.x + loc[0], ob.location.y + loc[1], ob.location.z + loc[2])
    cut.scale = size
    cut.hide_render = True
    me2.materials.append(mats[(k + 2) % len(mats)])
colu.hide_render = True
b = ob.modifiers.new("Bool", "BOOLEAN")
b.operand_type = "COLLECTION"
b.collection = colu
b.operation = "UNION"
b.material_mode = "TRANSFER"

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
bpy.ops.object.camera_add(location=(0, -11.5, 9.0), rotation=(math.radians(52), 0, 0))
cam = bpy.context.object
cam.location.y += 2.0
cam.data.lens = 30
sc.camera = cam
for o in sc.objects:
    o.select_set(False)
bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "mods.blend"))
print("saved", os.path.join(here, "mods.blend"))
