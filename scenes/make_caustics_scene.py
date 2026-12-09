# コースティクスの確認用の場面（段階 22）: 拡散の床に、ガラスの球と金属の輪を置き、小さな点光源で照らす
# 使い方: Blender --background --factory-startup --python scenes/make_caustics_scene.py -- <出力.blend> [光源] [ガラスの分散] [float]
# 光源: point（既定。半径 5 cm の点光源）, big（半径 40 cm の球の光源。パストレーシングでも収束する）,
#       sun（角度 1°のサン）, sunlow（低いサン）, area（小さなエリア）
import bpy, sys, math
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
out = argv[0]
light = argv[1] if len(argv) > 1 else "point"
dispersion = float(argv[2]) if len(argv) > 2 else 0.0
# 4 つめに float を渡すと球を浮かせる（集めた光が球の影の外の床に落ちる。見本の画像用）
sphere_z = 0.8 if len(argv) > 3 and argv[3] == "float" else 0.5

bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.render.resolution_x = 480
s.render.resolution_y = 320
s.cycles.samples = 256
s.cycles.use_denoising = False
# Filter Glossy はコースティクスをぼかして明るさを動かすので切る（パストレーシングの参照を正しくするため）
s.cycles.blur_glossy = 0.0
# 間接光のクランプも切る（パストレーシングでは光源に当たるコースティクスの経路が 2 回めの反射で大きく削られる）
s.cycles.sample_clamp_indirect = 0.0
s.view_settings.view_transform = "Standard"

w = bpy.data.worlds.new("W")
s.world = w
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.02, 0.02, 0.025, 1)


def principled(name, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    for k, v in kw.items():
        p.inputs[k].default_value = v
    return m


floor = principled("Floor", **{"Base Color": (0.8, 0.8, 0.8, 1), "Roughness": 0.8})
glass = principled("Glass", **{"Base Color": (1, 1, 1, 1), "Roughness": 0.0, "IOR": 1.5, "Transmission Weight": 1.0})
if dispersion > 0.0:
    # Blender 5 の分散は「倍率 / アッベ数」
    p = glass.node_tree.nodes["Principled BSDF"]
    p.inputs["Transmission Dispersion Scale"].default_value = 1.0
    p.inputs["Transmission Dispersion Abbe Number"].default_value = 1.0 / dispersion
metal = principled("Ring", **{"Base Color": (0.95, 0.8, 0.5, 1), "Metallic": 1.0, "Roughness": 0.02})

bpy.ops.mesh.primitive_plane_add(size=8)
bpy.context.object.data.materials.append(floor)
# 奥の壁
bpy.ops.mesh.primitive_plane_add(size=8, location=(0, 2.5, 2), rotation=(math.radians(90), 0, 0))
bpy.context.object.data.materials.append(floor)

bpy.ops.mesh.primitive_uv_sphere_add(radius=0.5, location=(-0.7, 0, sphere_z), segments=96, ring_count=48)
bpy.ops.object.shade_smooth()
bpy.context.object.data.materials.append(glass)

# 金属の輪（内側の面でカージオイドのコースティクスができる）
bpy.ops.mesh.primitive_cylinder_add(radius=0.55, depth=0.35, location=(0.8, 0.1, 0.175), vertices=128)
ring = bpy.context.object
bpy.ops.object.shade_smooth()
mod = ring.modifiers.new("S", "SOLIDIFY")
mod.thickness = 0.03
bpy.ops.object.modifier_apply(modifier="S")
# 蓋と底を消す（筒にする）
bpy.ops.object.mode_set(mode="EDIT")
import bmesh
bm = bmesh.from_edit_mesh(ring.data)
caps = [f for f in bm.faces if abs(f.normal.z) > 0.9]
bmesh.ops.delete(bm, geom=caps, context="FACES")
bmesh.update_edit_mesh(ring.data)
bpy.ops.object.mode_set(mode="OBJECT")
ring.data.materials.append(metal)

if light in ("sun", "sunlow"):
    # sunlow: 高さ 20°の低いサン（ガラスの球の集めた光が球の影の外に出る）
    ld = bpy.data.lights.new("L", "SUN")
    ld.energy = 3.0 if light == "sun" else 1.5
    ld.angle = math.radians(1.0)
    lo = bpy.data.objects.new("L", ld)
    lo.rotation_euler = (math.radians(40 if light == "sun" else 70), 0, math.radians(-30))
elif light == "area":
    ld = bpy.data.lights.new("L", "AREA")
    ld.energy = 200.0
    ld.size = 0.2
    lo = bpy.data.objects.new("L", ld)
    lo.location = (-1.5, -1.0, 3.0)
else:
    ld = bpy.data.lights.new("L", "POINT")
    ld.energy = 300.0
    ld.shadow_soft_size = 0.4 if light == "big" else 0.05
    lo = bpy.data.objects.new("L", ld)
    lo.location = (-1.5, -1.0, 3.0)
if light == "area":
    d = lo.location - Vector((0, 0, 0))
    lo.rotation_euler = d.to_track_quat("Z", "Y").to_euler()
s.collection.objects.link(lo)

cd = bpy.data.cameras.new("C")
cd.lens = 40
co = bpy.data.objects.new("C", cd)
co.location = (0.2, -4.2, 2.6)
d = co.location - Vector((0.1, 0.2, 0.3))
co.rotation_euler = d.to_track_quat("Z", "Y").to_euler()
s.collection.objects.link(co)
s.camera = co

bpy.ops.wm.save_as_mainfile(filepath=out)
