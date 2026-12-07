# 速度比較用の重いシーン（約 160 万三角形、ガラス・金属・拡散が混在、HDRI + エリアライト）
# 使い方: Blender --background --factory-startup --python scenes/make_heavy_scene.py
import bpy, os, math, random

here = os.path.dirname(os.path.abspath(__file__))
random.seed(7)
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x = 1920
sc.render.resolution_y = 1080
sc.cycles.samples = 128
sc.view_settings.view_transform = "AgX"

mats = []
for i in range(12):
    m = bpy.data.materials.new(f"M{i}")
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    p.inputs["Base Color"].default_value = (random.random(), random.random(), random.random(), 1)
    kind = i % 4
    if kind == 1:
        p.inputs["Metallic"].default_value = 1.0
        p.inputs["Roughness"].default_value = random.uniform(0.05, 0.4)
    elif kind == 2:
        p.inputs["Transmission Weight"].default_value = 1.0
        p.inputs["Roughness"].default_value = random.choice([0.0, 0.0, 0.15])
        p.inputs["Base Color"].default_value = (0.9, 0.95, 1.0, 1)
    else:
        p.inputs["Roughness"].default_value = random.uniform(0.2, 0.8)
    mats.append(m)

bpy.ops.mesh.primitive_uv_sphere_add(segments=96, ring_count=48, radius=1.0)
proto = bpy.context.object
bpy.ops.object.shade_smooth()
me = proto.data
bpy.data.objects.remove(proto)

for i in range(180):
    ob = bpy.data.objects.new(f"S{i}", me.copy())
    r = random.uniform(0.2, 0.7)
    ob.location = (random.uniform(-9, 9), random.uniform(-4, 14), r)
    ob.scale = (r, r, r)
    ob.data.materials.append(random.choice(mats))
    sc.collection.objects.link(ob)

floor = bpy.data.materials.new("Floor"); floor.use_nodes = True
floor.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.5, 0.5, 0.5, 1)
floor.node_tree.nodes["Principled BSDF"].inputs["Roughness"].default_value = 0.3
bpy.ops.mesh.primitive_plane_add(size=60)
bpy.context.object.data.materials.append(floor)

L = bpy.data.lights.new("Key", "AREA"); L.energy = 2000; L.size = 5
lo = bpy.data.objects.new("Key", L); lo.location = (-6, -6, 10); lo.rotation_euler = (math.radians(35), 0, math.radians(-40))
sc.collection.objects.link(lo)

w = bpy.data.worlds.new("W"); sc.world = w; w.use_nodes = True
env = w.node_tree.nodes.new("ShaderNodeTexEnvironment")
env.image = bpy.data.images.load(os.path.join(bpy.utils.system_resource("DATAFILES"), "studiolights", "world", "sunrise.exr"))
w.node_tree.links.new(env.outputs["Color"], w.node_tree.nodes["Background"].inputs["Color"])

cd = bpy.data.cameras.new("Cam"); cd.lens = 32
cam = bpy.data.objects.new("Cam", cd); cam.location = (0, -14, 4.5); cam.rotation_euler = (math.radians(76), 0, 0)
sc.collection.objects.link(cam); sc.camera = cam

bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "heavy.blend"), compress=True)
print("saved heavy.blend")
