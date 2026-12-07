# 機能テスト用シーン（パック画像、ノーマルマップ、アルファ、発光テクスチャ、被写界深度、
# n角形、負のスケール、親子、コレクションインスタンス、複数マテリアル、オブジェクトリンク、非表示、zstd 圧縮）
# 使い方: Blender --background --factory-startup --python scenes/make_features_scene.py
import bpy, bmesh, os, math

here = os.path.dirname(os.path.abspath(__file__))
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x = 960
sc.render.resolution_y = 540
sc.cycles.samples = 256
sc.view_settings.view_transform = "AgX"


def img(name, w, h, fn, non_color=False, pack=True):
    im = bpy.data.images.new(name, w, h, alpha=True, float_buffer=False)
    px = []
    for y in range(h):
        for x in range(w):
            px += fn(x / w, y / h)
    im.pixels = px
    if pack:
        im.pack()   # 先にパックする（色空間を先に変えると生成画像に戻ってしまう）
    if non_color:
        im.colorspace_settings.name = "Non-Color"
    return im


def mat(name):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    return m, m.node_tree, m.node_tree.nodes["Principled BSDF"]


# 床: ノーマルマップ（パック画像）とラフネステクスチャ
def bumps(u, v):
    # 波打つ法線（タンジェント空間）
    nx = 0.5 + 0.35 * math.sin(u * 40.0)
    ny = 0.5
    return [nx, ny, 1.0, 1.0]
nm = img("bumps", 256, 256, bumps, non_color=True)
def rough(u, v):
    r = 0.15 if (int(u * 8) + int(v * 8)) % 2 == 0 else 0.8
    return [r, r, r, 1.0]
rm = img("rough", 128, 128, rough, non_color=True)

fm, nt, p = mat("Floor")
p.inputs["Base Color"].default_value = (0.35, 0.4, 0.45, 1)
t_n = nt.nodes.new("ShaderNodeTexImage"); t_n.image = nm
n_map = nt.nodes.new("ShaderNodeNormalMap"); n_map.inputs["Strength"].default_value = 1.0
nt.links.new(t_n.outputs["Color"], n_map.inputs["Color"])
nt.links.new(n_map.outputs["Normal"], p.inputs["Normal"])
t_r = nt.nodes.new("ShaderNodeTexImage"); t_r.image = rm
nt.links.new(t_r.outputs["Color"], p.inputs["Roughness"])
bpy.ops.mesh.primitive_plane_add(size=14)
bpy.context.object.data.materials.append(fm)

# 葉っぱ: アルファ（パック画像のアルファチャンネル）
def leaf(u, v):
    d = (u - 0.5) ** 2 / 0.16 + (v - 0.5) ** 2 / 0.06
    a = 1.0 if d < 1.0 else 0.0
    return [0.2, 0.6 + 0.3 * v, 0.15, a]
lf = img("leaf", 128, 128, leaf)
lm, nt, p = mat("Leaf")
t = nt.nodes.new("ShaderNodeTexImage"); t.image = lf
nt.links.new(t.outputs["Color"], p.inputs["Base Color"])
nt.links.new(t.outputs["Alpha"], p.inputs["Alpha"])
for i in range(5):
    bpy.ops.mesh.primitive_plane_add(size=1.6, location=(-3.2 + i * 0.5, 0.5 + i * 0.3, 1.2 + 0.2 * i),
                                     rotation=(math.radians(70), 0, math.radians(20 * i)))
    bpy.context.object.data.materials.append(lm)

# 発光テクスチャ（ストライプ）
def stripes(u, v):
    c = 1.0 if int(u * 6) % 2 == 0 else 0.05
    return [c, c * 0.6, c * 0.2, 1.0]
st = img("stripes", 64, 64, stripes)
em = bpy.data.materials.new("EmitTex"); em.use_nodes = True
ent = em.node_tree
ent.nodes.remove(ent.nodes["Principled BSDF"])
e = ent.nodes.new("ShaderNodeEmission"); e.inputs["Strength"].default_value = 6.0
t = ent.nodes.new("ShaderNodeTexImage"); t.image = st
ent.links.new(t.outputs["Color"], e.inputs["Color"])
ent.links.new(e.outputs[0], ent.nodes["Material Output"].inputs["Surface"])
bpy.ops.mesh.primitive_plane_add(size=1.5, location=(3.0, 2.5, 1.2), rotation=(math.radians(90), 0, math.radians(-30)))
bpy.context.object.data.materials.append(em)

# n角形（六角柱）と 2 マテリアル、負のスケール
bm = bmesh.new()
bmesh.ops.create_circle(bm, cap_ends=True, segments=6, radius=0.7)
bmesh.ops.extrude_face_region(bm, geom=[f for f in bm.faces])
for v in bm.verts:
    if abs(v.co.z) < 1e-6 and v.is_valid:
        pass
ret = [v for v in bm.verts]
for v in ret[len(ret) // 2:]:
    v.co.z += 1.2
me = bpy.data.meshes.new("Hex")
bm.to_mesh(me)
bm.free()
hex_ob = bpy.data.objects.new("Hex", me)
sc.collection.objects.link(hex_ob)
hex_ob.location = (0.0, 1.5, 0.0)
hex_ob.scale = (-1.0, 1.0, 1.0)  # 負のスケール
m1, _, p1 = mat("HexRed"); p1.inputs["Base Color"].default_value = (0.8, 0.1, 0.1, 1); p1.inputs["Roughness"].default_value = 0.3
m2, _, p2 = mat("HexWhite"); p2.inputs["Base Color"].default_value = (0.9, 0.9, 0.9, 1); p2.inputs["Coat Weight"].default_value = 1.0; p2.inputs["Coat Roughness"].default_value = 0.05
me.materials.append(m1)
me.materials.append(m2)
for i, poly in enumerate(me.polygons):
    poly.material_index = i % 2
    poly.use_smooth = False

# オブジェクトにリンクしたマテリアル（メッシュは別の色）
bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=4, radius=0.6, location=(1.8, 0.0, 0.6))
ico = bpy.context.object
bpy.ops.object.shade_smooth()
mm, _, pm = mat("MeshBlue"); pm.inputs["Base Color"].default_value = (0.1, 0.2, 0.9, 1)
om, _, po = mat("ObjGold"); po.inputs["Base Color"].default_value = (1.0, 0.8, 0.4, 1); po.inputs["Metallic"].default_value = 1.0; po.inputs["Roughness"].default_value = 0.35
ico.data.materials.append(mm)
ico.material_slots[0].link = "OBJECT"
ico.material_slots[0].material = om

# 親子の連鎖（回転・スケール）
bpy.ops.object.empty_add(location=(-1.0, -1.0, 0.0))
root = bpy.context.object; root.rotation_euler = (0, 0, math.radians(30)); root.scale = (1.5, 1.5, 1.5)
bpy.ops.object.empty_add(location=(0.6, 0.0, 0.0))
mid = bpy.context.object; mid.parent = root; mid.rotation_euler = (0, 0, math.radians(45))
bpy.ops.mesh.primitive_cube_add(size=0.4, location=(0.5, 0.0, 0.2))
cb = bpy.context.object; cb.parent = mid
cm, _, pc = mat("Orange"); pc.inputs["Base Color"].default_value = (1.0, 0.4, 0.05, 1)
cb.data.materials.append(cm)

# コレクションインスタンス（3 個）
coll = bpy.data.collections.new("Proto")
bpy.ops.mesh.primitive_cylinder_add(radius=0.15, depth=0.8, location=(0, 0, 0.4))
cyl = bpy.context.object
for c in cyl.users_collection:
    c.objects.unlink(cyl)
coll.objects.link(cyl)
gm, _, pg = mat("Green"); pg.inputs["Base Color"].default_value = (0.1, 0.7, 0.2, 1)
cyl.data.materials.append(gm)
for i in range(3):
    inst = bpy.data.objects.new(f"Inst{i}", None)
    inst.instance_type = "COLLECTION"
    inst.instance_collection = coll
    inst.location = (-0.5 + i * 0.6, -2.2, 0)
    sc.collection.objects.link(inst)

# 非表示（レンダリングしない）オブジェクト: 画面中央を塞ぐ大きな箱
bpy.ops.mesh.primitive_cube_add(size=3, location=(0, 0, 1.5))
bpy.context.object.hide_render = True

# ライトとワールド
L = bpy.data.lights.new("Key", "AREA"); L.energy = 300; L.size = 3
lo = bpy.data.objects.new("Key", L); lo.location = (-2, -3, 5); lo.rotation_euler = (math.radians(30), 0, math.radians(-30))
sc.collection.objects.link(lo)
w = bpy.data.worlds.new("W"); sc.world = w; w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.25, 0.3, 0.4, 1)
w.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.8

# カメラ（被写界深度あり）
cd = bpy.data.cameras.new("Cam"); cd.lens = 45
cd.dof.use_dof = True; cd.dof.aperture_fstop = 1.4; cd.dof.focus_distance = 7.6
cam = bpy.data.objects.new("Cam", cd); cam.location = (0.5, -8.5, 3.0); cam.rotation_euler = (math.radians(75), 0, math.radians(3))
sc.collection.objects.link(cam); sc.camera = cam

bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "features.blend"), compress=True)
print("saved features.blend (compressed)")
