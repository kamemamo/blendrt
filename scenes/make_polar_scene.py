# 段階 121（偏光）の見本: 玉石を敷いた浅い池。水面に明るい空が映り、PL フィルターを 0° にすると底の石が見えてくる
# 使い方: Blender -b --factory-startup --python scenes/make_polar_scene.py -- 出力.blend
import bpy, bmesh, math, random, sys
from mathutils import Vector, Matrix

out = sys.argv[sys.argv.index("--") + 1]
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x, sc.render.resolution_y = 960, 600
sc.cycles.samples = 512
sc.cycles.blur_glossy = 0.0
sc.view_settings.view_transform = "AgX"
g = sc.bl_system_properties_get(do_create=True)
g["blendrt"] = {"use_polar": True, "use_pl": True, "pl_angle": 0.0}

w = bpy.data.worlds.new("Sora")
sc.world = w
w.use_nodes = True
bg = w.node_tree.nodes["Background"]
bg.inputs["Color"].default_value = (0.72, 0.84, 1.0, 1)
bg.inputs["Strength"].default_value = 1.2


def mat(name, col, rough, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    p.inputs["Base Color"].default_value = (*col, 1)
    p.inputs["Roughness"].default_value = rough
    for k, v in kw.items():
        p.inputs[k].default_value = v
    return m


def quad(name, v, m):
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], [(0, 1, 2, 3)])
    me.materials.append(m)
    ob = bpy.data.objects.new(name, me)
    sc.collection.objects.link(ob)
    return ob


# 玉石: 丸い石をいくつか作って使い回す。水の上に出た石は乾いた色のまま
rng = random.Random(5)
cols = [(0.11, 0.095, 0.08), (0.05, 0.055, 0.06), (0.17, 0.065, 0.035), (0.24, 0.22, 0.18), (0.04, 0.06, 0.045), (0.20, 0.115, 0.05)]
mats = [mat(f"Ishi{i}", c, 0.55) for i, c in enumerate(cols)]
for m in mats:   # 石の粒と筋のむら
    nt = m.node_tree
    p = nt.nodes["Principled BSDF"]
    c = p.inputs["Base Color"].default_value[:]
    n = nt.nodes.new("ShaderNodeTexNoise")
    n.inputs["Scale"].default_value = 5.0
    n.inputs["Detail"].default_value = 8.0
    x = nt.nodes.new("ShaderNodeMix")
    x.data_type = "RGBA"
    x.inputs[6].default_value = [v * 0.35 for v in c[:3]] + [1]
    x.inputs[7].default_value = [min(v * 1.8, 1) for v in c[:3]] + [1]
    t = nt.nodes.new("ShaderNodeTexCoord")
    nt.links.new(t.outputs["Object"], n.inputs["Vector"])
    nt.links.new(n.outputs[0], x.inputs[0])
    nt.links.new(x.outputs[2], p.inputs["Base Color"])
stones = []
for i in range(12):
    bm = bmesh.new()
    bmesh.ops.create_icosphere(bm, subdivisions=4, radius=1.0)
    k = [(Vector([rng.gauss(0, 1) for _ in range(3)]).normalized(), rng.uniform(0.05, 0.16)) for _ in range(7)]
    for v in bm.verts:
        n = v.co.normalized()
        v.co *= 1.0 + sum(a * max(n.dot(d), 0.0) ** 3 for d, a in k)
    me = bpy.data.meshes.new(f"Ishi{i}")
    bm.to_mesh(me)
    bm.free()
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    me.materials.append(mats[i % len(mats)])
    stones.append(me)


def stone(x, y, z, r, flat):
    ob = bpy.data.objects.new("Ishi", rng.choice(stones))
    ob.matrix_world = Matrix.Translation((x, y, z)) @ Matrix.Rotation(rng.uniform(0, 6.3), 4, "Z") @ Matrix.Diagonal((r, r * rng.uniform(0.7, 1.0), r * flat, 1))
    sc.collection.objects.link(ob)


for _ in range(5200):
    r = rng.uniform(0.045, 0.12)
    stone(rng.uniform(-5, 5), rng.uniform(-0.5, 9), -0.30 + rng.uniform(0, 0.05), r, 0.6)
for x, y, r in ((-1.25, 3.3, 0.36), (0.9, 4.4, 0.45), (1.55, 2.7, 0.24), (-0.5, 5.6, 0.40), (2.6, 5.5, 0.5), (-2.8, 5.2, 0.5)):
    stone(x, y, -0.06, r, 0.55)
quad("Soko", [(-12, -3, -0.33), (12, -3, -0.33), (12, 14, -0.33), (-12, 14, -0.33)], mat("Soko", (0.10, 0.09, 0.07), 0.8))
# 奥の生け垣（水面に暗く映る）
quad("Ikegaki", [(-14, 11, -0.3), (14, 11, -0.3), (14, 11, 1.6), (-14, 11, 1.6)], mat("Ikegaki", (0.03, 0.06, 0.02), 0.9))

# 水面: 弱いさざ波
water = mat("Mizu", (1, 1, 1), 0.0, IOR=1.333, **{"Transmission Weight": 1.0})
nt = water.node_tree
noise = nt.nodes.new("ShaderNodeTexNoise")
noise.inputs["Scale"].default_value = 3.0
bump = nt.nodes.new("ShaderNodeBump")
bump.inputs["Strength"].default_value = 0.25
bump.inputs["Distance"].default_value = 0.02
geo = nt.nodes.new("ShaderNodeNewGeometry")
nt.links.new(geo.outputs["Position"], noise.inputs["Vector"])
nt.links.new(noise.outputs[0], bump.inputs["Height"])
nt.links.new(bump.outputs[0], nt.nodes["Principled BSDF"].inputs["Normal"])
quad("Mizu", [(-12, -3, 0), (12, -3, 0), (12, 11, 0), (-12, 11, 0)], water)

cd = bpy.data.cameras.new("Camera")
cd.lens = 32
co = bpy.data.objects.new("Camera", cd)
co.location = (0, -0.6, 1.9)
co.rotation_euler = (co.location - Vector((0, 3.1, 0))).to_track_quat("Z", "Y").to_euler()
sc.collection.objects.link(co)
sc.camera = co
bpy.ops.wm.save_as_mainfile(filepath=out)
