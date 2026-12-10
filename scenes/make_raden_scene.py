# 段階 45（螺鈿）の検証用シーン。黒漆の板に、貝の使い方と層の厚さを変えて並べ、奥の白い面の光（障子のかわり）を映す。
# 奥の列: 1 枚の貝（層の 1 周期 320・350・380 nm）、手前の列: 割貝・微塵貝・漆だけ
# 使い方: Blender --background --factory-startup --python scenes/make_raden_scene.py [-- 出力.blend]（既定: raden.blend）
import bpy, math, os, sys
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


def urushi(name, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (0.0045, 0.0035, 0.003, 1)
    b.inputs["Roughness"].default_value = 0.1
    if kw:
        blendrt(m, use_raden=True, **kw)
    return m


def quad(x, y, z, sx, sy, m):
    me = bpy.data.meshes.new(m.name)
    me.from_pydata([(-sx, -sy, 0), (sx, -sy, 0), (sx, sy, 0), (-sx, sy, 0)], [], [(0, 1, 2, 3)])
    me.materials.append(m)
    o = bpy.data.objects.new(m.name, me)
    o.location = (x, y, z)
    sc.collection.objects.link(o)


blendrt(sc, use_spectral=True)
quad(0, 0, -0.0005, 0.4, 0.3, urushi("Urushi"))
for i, p in enumerate((320, 350, 380)):
    quad(0.11 * (i - 1), 0.055, 0, 0.05, 0.05, urushi(f"Kai{p}", raden_pattern=0, raden_period=float(p)))
quad(-0.11, -0.055, 0, 0.05, 0.05, urushi("Warigai", raden_pattern=1))
quad(0.0, -0.055, 0, 0.05, 0.05, urushi("Mijingai", raden_pattern=2))
w = bpy.data.worlds.new("World")
sc.world = w
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.02, 0.02, 0.02, 1)
l = bpy.data.lights.new("Shoji", "AREA")
l.shape, l.size, l.size_y, l.energy = "RECTANGLE", 0.9, 0.16, 4.0
o = bpy.data.objects.new("Shoji", l)
o.location = (0, 0.62, 0.30)
o.rotation_euler = (-o.location).to_track_quat("-Z", "Y").to_euler()
sc.collection.objects.link(o)
c = bpy.data.cameras.new("Cam")
c.lens = 72
o = bpy.data.objects.new("Cam", c)
o.location = (0, -0.42, 0.50)
o.rotation_euler = (-o.location).to_track_quat("-Z", "Y").to_euler()
sc.collection.objects.link(o)
sc.camera = o
bpy.ops.wm.save_as_mainfile(filepath=args[0] if args else os.path.join(here, "raden.blend"))
