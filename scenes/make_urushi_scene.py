# 段階 46（漆）の検証用シーン。奥の列: 朱の板に掛けた透き漆（0・30・60・120 µm）、手前の列: 溜塗の小箱（角で漆が薄くなる）・
# 金の梨地・金の研出蒔絵（研ぎの浅い・深い）。奥の白い面の光（障子のかわり）を映す
# 使い方: Blender --background --factory-startup --python scenes/make_urushi_scene.py [-- 出力.blend]（既定: urushi.blend）
import bpy, bmesh, math, os, sys
from mathutils import Vector

here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.cycles.samples = 1024
sc.render.resolution_x, sc.render.resolution_y = 1200, 720
sc.view_settings.view_transform = "AgX"


def blendrt(idb, **kw):
    """blendrt のアドオンの設定を書く（make_shoin_scene.py と同じ）"""
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


KURO, SHU = (0.0045, 0.0035, 0.003), (0.60, 0.055, 0.022)


def urushi(name, base, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*base, 1)
    b.inputs["Roughness"].default_value = 0.08
    b.inputs["IOR"].default_value = 1.53
    if kw:
        blendrt(m, use_urushi=True, **kw)
    return m


def quad(x, y, z, sx, sy, m):
    me = bpy.data.meshes.new(m.name)
    me.from_pydata([(-sx, -sy, 0), (sx, -sy, 0), (sx, sy, 0), (-sx, sy, 0)], [], [(0, 1, 2, 3)])
    me.materials.append(m)
    o = bpy.data.objects.new(m.name, me)
    o.location = (x, y, z)
    sc.collection.objects.link(o)


blendrt(sc, use_spectral=True)
quad(0, 0, -0.0005, 0.4, 0.3, urushi("Roiro", KURO))
for i, d in enumerate((0, 30, 60, 120)):
    quad(0.083 * (i - 1.5), 0.05, 0, 0.038, 0.038, urushi(f"Suki{d}", SHU, urushi_thick=float(d), urushi_edge=0.0))
# 溜塗の小箱: 角を 0.6 mm 丸める
me = bpy.data.meshes.new("Hako")
bm = bmesh.new()
bmesh.ops.create_cube(bm, size=1.0)
bmesh.ops.scale(bm, vec=(0.056, 0.056, 0.024), verts=bm.verts)
bmesh.ops.bevel(bm, geom=bm.edges[:], offset=0.0006, segments=4, profile=0.5, affect="EDGES")
bm.to_mesh(me)
me.materials.append(urushi("Tame", SHU, urushi_thick=80.0, urushi_edge=0.004, urushi_edge_min=0.1))
me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
me.set_sharp_from_angle(angle=math.radians(30.0))
o = bpy.data.objects.new("Hako", me)
o.location = (-0.1245, -0.047, 0.012)
o.rotation_euler.z = math.radians(20.0)
sc.collection.objects.link(o)
quad(-0.0415, -0.045, 0, 0.038, 0.038, urushi("Nashiji", KURO, urushi_thick=40.0, urushi_powder=2, urushi_amount=0.45, urushi_size=0.0008, urushi_edge=0.0))
for i, q in enumerate((0.15, 0.8)):
    quad(0.083 * (i + 0.5), -0.045, 0, 0.038, 0.038, urushi(f"Togidashi{i}", KURO, urushi_thick=20.0, urushi_powder=1, urushi_amount=0.6, urushi_size=0.0008,
                                                           urushi_polish=q, urushi_edge=0.0))
w = bpy.data.worlds.new("World")
sc.world = w
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.06, 0.06, 0.06, 1)
l = bpy.data.lights.new("Shoji", "AREA")
l.shape, l.size, l.size_y, l.energy = "RECTANGLE", 0.9, 0.16, 4.0
o = bpy.data.objects.new("Shoji", l)
o.location = (0, 0.62, 0.30)
o.rotation_euler = (-o.location).to_track_quat("-Z", "Y").to_euler()
sc.collection.objects.link(o)
c = bpy.data.cameras.new("Cam")
c.lens = 64
o = bpy.data.objects.new("Cam", c)
o.location = (0, -0.42, 0.50)
o.rotation_euler = (-o.location).to_track_quat("-Z", "Y").to_euler()
sc.collection.objects.link(o)
sc.camera = o
bpy.ops.wm.save_as_mainfile(filepath=args[0] if args else os.path.join(here, "urushi.blend"))
