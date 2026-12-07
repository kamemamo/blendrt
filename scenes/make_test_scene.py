# Blender 5.x でテストシーンを作るスクリプト
# 使い方: Blender --background --factory-startup --python scenes/make_test_scene.py
import bpy, os, math

here = os.path.dirname(os.path.abspath(__file__))
tex_dir = os.path.join(here, "textures")
os.makedirs(tex_dir, exist_ok=True)

bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene
scene.render.engine = "CYCLES"
scene.render.resolution_x = 960
scene.render.resolution_y = 540
scene.render.resolution_percentage = 100
scene.cycles.samples = 256
scene.view_settings.view_transform = "AgX"


def principled(name, color=(0.8, 0.8, 0.8), metallic=0.0, roughness=0.5,
               transmission=0.0, ior=1.45, emission=None, strength=0.0):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    p.inputs["Base Color"].default_value = (*color, 1.0)
    p.inputs["Metallic"].default_value = metallic
    p.inputs["Roughness"].default_value = roughness
    p.inputs["IOR"].default_value = ior
    p.inputs["Transmission Weight"].default_value = transmission
    if emission is not None:
        p.inputs["Emission Color"].default_value = (*emission, 1.0)
        p.inputs["Emission Strength"].default_value = strength
    return m


# --- 床（チェッカー画像テクスチャ） ---
img = bpy.data.images.new("checker", 512, 512)
px = []
for y in range(512):
    for x in range(512):
        c = 0.85 if ((x // 64) + (y // 64)) % 2 == 0 else 0.15
        px += [c, c * 0.9, c * 0.8, 1.0]
img.pixels = px
img.filepath_raw = os.path.join(tex_dir, "checker.png")
img.file_format = "PNG"
img.save()
img.filepath = "//textures/checker.png"

floor_mat = bpy.data.materials.new("Floor")
floor_mat.use_nodes = True
nt = floor_mat.node_tree
p = nt.nodes["Principled BSDF"]
p.inputs["Roughness"].default_value = 0.35
t = nt.nodes.new("ShaderNodeTexImage")
t.image = img
nt.links.new(t.outputs["Color"], p.inputs["Base Color"])

bpy.ops.mesh.primitive_plane_add(size=12)
floor = bpy.context.object
floor.name = "Floor"
bpy.ops.object.mode_set(mode="EDIT")
bpy.ops.uv.reset()
bpy.ops.object.mode_set(mode="OBJECT")
for uv in floor.data.uv_layers.active.data:  # 6回繰り返し
    uv.uv = (uv.uv[0] * 6, uv.uv[1] * 6)
floor.data.materials.append(floor_mat)

# --- 球体たち ---
def sphere(name, loc, r, mat):
    bpy.ops.mesh.primitive_uv_sphere_add(segments=64, ring_count=32, radius=r, location=loc)
    o = bpy.context.object
    o.name = name
    bpy.ops.object.shade_smooth()
    o.data.materials.append(mat)
    return o

sphere("Red", (-2.6, 0.0, 0.8), 0.8, principled("RedPlastic", (0.8, 0.08, 0.05), roughness=0.4))
sphere("Gold", (-0.8, 1.2, 0.8), 0.8, principled("Gold", (1.0, 0.76, 0.33), metallic=1.0, roughness=0.18))
sphere("Glass", (0.9, -0.6, 0.8), 0.8, principled("Glass", (1.0, 1.0, 1.0), roughness=0.0, transmission=1.0, ior=1.45))

# --- Suzanne（回転・拡大あり、スムーズ） ---
bpy.ops.mesh.primitive_monkey_add(size=1.4, location=(2.8, 0.6, 0.9), rotation=(0, 0, math.radians(-30)))
suz = bpy.context.object
suz.name = "Suzanne"
mod = suz.modifiers.new("sub", "SUBSURF")
mod.levels = 2
bpy.ops.object.modifier_apply(modifier="sub")
bpy.ops.object.shade_smooth()
suz.data.materials.append(principled("Teal", (0.05, 0.45, 0.5), roughness=0.3))

# --- 発光キューブ（親子関係ありで変換をテスト） ---
bpy.ops.mesh.primitive_cube_add(size=0.5, location=(0, 2.8, 0.25))
cube = bpy.context.object
cube.name = "EmitCube"
cube.data.materials.append(principled("Emit", (0.1, 0.1, 0.1), emission=(1.0, 0.45, 0.1), strength=8.0))
cube.rotation_euler = (0, 0, math.radians(25))

bpy.ops.object.empty_add(location=(0.5, 0.0, 0.0))
pivot = bpy.context.object
pivot.name = "Pivot"
pivot.rotation_euler = (0, 0, math.radians(10))
cube.parent = pivot
cube.matrix_parent_inverse = pivot.matrix_world.inverted()

# --- ライト ---
def light(name, kind, loc, rot, energy, color=(1, 1, 1), **kw):
    d = bpy.data.lights.new(name, kind)
    d.energy = energy
    d.color = color
    for k, v in kw.items():
        setattr(d, k, v)
    o = bpy.data.objects.new(name, d)
    o.location = loc
    o.rotation_euler = [math.radians(a) for a in rot]
    scene.collection.objects.link(o)
    return o

light("Area", "AREA", (-1.5, -2.5, 4.0), (35, 0, -30), 400.0, size=2.0)
light("Sun", "SUN", (0, 0, 10), (50, 10, 120), 1.5, color=(1.0, 0.95, 0.85), angle=math.radians(3))
light("Point", "POINT", (3.5, -1.5, 2.5), (0, 0, 0), 300.0, color=(0.5, 0.7, 1.0), shadow_soft_size=0.3)
light("Spot", "SPOT", (-3.5, 2.5, 3.5), (-45, -35, 0), 800.0, color=(1.0, 0.85, 0.7),
      spot_size=math.radians(40), spot_blend=0.3, shadow_soft_size=0.1)

# --- カメラ ---
cam_d = bpy.data.cameras.new("Camera")
cam_d.lens = 35
cam = bpy.data.objects.new("Camera", cam_d)
cam.location = (0.0, -9.0, 3.6)
cam.rotation_euler = (math.radians(73), 0, 0)
scene.collection.objects.link(cam)
scene.camera = cam

# --- ワールド（Blender同梱のHDRI） ---
world = bpy.data.worlds.new("World")
scene.world = world
world.use_nodes = True
wn = world.node_tree
bg = wn.nodes["Background"]
bg.inputs["Strength"].default_value = 0.6
env = wn.nodes.new("ShaderNodeTexEnvironment")
hdr = os.path.join(bpy.utils.system_resource("DATAFILES"), "studiolights", "world", "forest.exr")
env.image = bpy.data.images.load(hdr)
wn.links.new(env.outputs["Color"], bg.inputs["Color"])

bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "test.blend"), compress=False, relative_remap=True)
print("saved", os.path.join(here, "test.blend"))
