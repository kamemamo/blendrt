# 「濡れ」の水たまり（段階 42）で日の光が反射し、日陰の壁と軒裏に映る場面（段階 91 の検証用）。
# 使い方: Blender -b --factory-startup --python scenes/make_mizutamari_scene.py -- 出力.blend 日の大きさ（度） 水たまりの割合 雨（mm/h）
import bpy, sys, math
from mathutils import Vector
a = sys.argv[sys.argv.index("--") + 1:]; out, ang, puddle, rain = a[0], float(a[1]), float(a[2]), float(a[3])
bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene; s.render.engine = "CYCLES"
s.render.resolution_x, s.render.resolution_y = 480, 320
c = s.cycles; c.samples = 256; c.use_denoising = False; c.blur_glossy = 0.0; c.sample_clamp_indirect = 0.0
s.view_settings.view_transform = "Standard"
def ui(i, **k): i.bl_system_properties_get(do_create=True)["blendrt"] = k
w = bpy.data.worlds.new("W"); s.world = w; w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.05, 0.07, 0.10, 1)
if rain > 0: ui(w, use_rain=True, rain_rate=rain, rain_drop=2.0)
def mat(n, col, r):
    m = bpy.data.materials.new(n); m.use_nodes = True; p = m.node_tree.nodes["Principled BSDF"]
    p.inputs["Base Color"].default_value = (*col, 1); p.inputs["Roughness"].default_value = r; return m
g = mat("Tsuchi", (0.2, 0.17, 0.13), 0.9); ui(g, use_nure=True, nure_puddle=puddle, nure_puddle_size=0.5)
k = mat("Kabe", (0.7, 0.68, 0.6), 0.9)
def quad(n, v, m):
    me = bpy.data.meshes.new(n); me.from_pydata(v, [], [(0, 1, 2, 3)]); me.materials.append(m); s.collection.objects.link(bpy.data.objects.new(n, me))
quad("Jimen", [(-3, -3, 0), (3, -3, 0), (3, 1, 0), (-3, 1, 0)], g)
quad("Kabe", [(-3, 1, 0), (3, 1, 0), (3, 1, 3), (-3, 1, 3)], k)
quad("Noki", [(-3, -0.6, 2.2), (-3, 1, 2.2), (3, 1, 2.2), (3, -0.6, 2.2)], k)
ld = bpy.data.lights.new("Sun", "SUN"); ld.energy = 5; ld.angle = math.radians(ang)
lo = bpy.data.objects.new("Sun", ld); e = math.radians(40)
lo.rotation_euler = Vector((-0.2, -math.cos(e), math.sin(e))).to_track_quat("Z", "Y").to_euler(); s.collection.objects.link(lo)
cd = bpy.data.cameras.new("C"); cd.lens = 24; co = bpy.data.objects.new("C", cd); co.location = (0.6, -3.6, 1.2)
co.rotation_euler = (co.location - Vector((0, 0.6, 1.15))).to_track_quat("Z", "Y").to_euler(); s.collection.objects.link(co); s.camera = co
bpy.ops.wm.save_as_mainfile(filepath=out)
