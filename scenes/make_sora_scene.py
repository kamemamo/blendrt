# 青空の偏り（段階 123）の見本: 横から日の当たる雪山と青空。空気のかすみ（段階 77・97）も入れる。
# 使い方: Blender -b --factory-startup --python scenes/make_sora_scene.py -- 出力.blend [焦点距離 mm（既定 50）] [見上げる角度（既定 9）]
# 描くとき: --pl off（フィルターなし）と --pl 120（空が一番暗くなる向き）を比べる
import bpy, sys, math
import numpy as np
from mathutils import Vector
a = sys.argv[sys.argv.index("--")+1:]; out = a[0]; lens = float(a[1]) if len(a) > 1 else 50.0; pitch = float(a[2]) if len(a) > 2 else 9.0
bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene; s.render.engine = "CYCLES"; s.render.resolution_x, s.render.resolution_y = 640, 480
c = s.cycles; c.samples = 256; c.max_bounces = 6; c.use_denoising = True; s.view_settings.view_transform = "AgX"; s.view_settings.look = "AgX - Medium High Contrast"; s.view_settings.exposure = -0.9
w = bpy.data.worlds.new("Sora"); s.world = w; w.use_nodes = True; nt = w.node_tree
bg = next(n for n in nt.nodes if n.type == "BACKGROUND"); bg.inputs[1].default_value = 0.1
# カメラは +Y を向く。太陽は左（−X）の、高さ 30°
t = nt.nodes.new("ShaderNodeTexSky"); t.sky_type = "MULTIPLE_SCATTERING"; t.sun_elevation = math.radians(30); t.sun_rotation = math.radians(-95); t.altitude = 1500; t.aerosol_density = 0.3
nt.links.new(t.outputs[0], bg.inputs[0])
w.bl_system_properties_get(do_create=True)["blendrt"] = dict(use_kuuki=True, kuuki_temp=0.0, kuuki_humidity=30.0, kuuki_vis=300.0, kuuki_top=3000.0, kuuki_radius=40.0)


def noise(n, cells, seed):
    """格子の乱数を滑らかにつないだ n×n の模様（0〜1）"""
    g = np.random.default_rng(seed).random((cells + 2, cells + 2)); x = np.arange(n) / n * cells; i = x.astype(int); f = x - i; f = f * f * f * (f * (f * 6 - 15) + 10)
    r = g[i] * (1 - f)[:, None] + g[i + 1] * f[:, None]
    return r[:, i] * (1 - f) + r[:, i + 1] * f


# 山: 尾根の立つ模様を細かさを変えて重ねる（24 km 四方、升目 10 m ほど）
n, size = 2400, 24000.0
h = np.zeros((n, n)); amp, wt = 1.0, np.ones((n, n))
for k in range(10):
    r = (1 - np.abs(2 * noise(n, 5 * 2**k, 40 + k) - 1)) ** 2 * wt
    h += r * amp; wt = np.clip(r * 1.6, 0, 1); amp *= 0.52
x = (np.arange(n) / (n - 1) - 0.5) * size; y = np.arange(n) / (n - 1) * size + 300
X, Y = np.meshgrid(x, y)
far = np.clip((Y - 2500) / 6500, 0, 1); far = far * far * (3 - 2 * far)
Z = (h - 0.55) * (60 + 1750 * far) - 40
v = np.stack([X, Y, Z], -1).reshape(-1, 3)
i = np.arange(n * n).reshape(n, n); q = np.stack([i[:-1, :-1], i[:-1, 1:], i[1:, 1:], i[1:, :-1]], -1).reshape(-1, 4)
me = bpy.data.meshes.new("Yama"); me.vertices.add(len(v)); me.vertices.foreach_set("co", v.astype(np.float32).ravel()); me.loops.add(q.size); me.loops.foreach_set("vertex_index", q.ravel().astype(np.int32))
me.polygons.add(len(q)); me.polygons.foreach_set("loop_start", np.arange(0, q.size, 4, dtype=np.int32)); me.update(calc_edges=True); me.shade_smooth()
# 急な斜面は岩、ほかは雪
gy, gx = np.gradient(Z, size / (n - 1)); sl = np.hypot(gx, gy) + (noise(n, 1200, 7) - 0.5) * 0.6
m = np.clip((sl - 1.15) / 0.2, 0, 1)[..., None]
col = np.concatenate([(1 - m) * np.array([0.86, 0.88, 0.91]) + m * np.array([0.075, 0.07, 0.068]), np.ones((n, n, 1))], -1)
at = me.color_attributes.new("Iro", "FLOAT_COLOR", "POINT"); at.data.foreach_set("color", col.astype(np.float32).ravel())
o = bpy.data.objects.new("Yama", me); s.collection.objects.link(o)
mt = bpy.data.materials.new("Yama"); mt.use_nodes = True; nt = mt.node_tree; p = next(k for k in nt.nodes if k.type == "BSDF_PRINCIPLED"); p.inputs["Roughness"].default_value = 0.8; p.inputs["Specular IOR Level"].default_value = 0.2
an = nt.nodes.new("ShaderNodeAttribute"); an.attribute_name = "Iro"; nt.links.new(an.outputs["Color"], p.inputs["Base Color"]); me.materials.append(mt)
cd = bpy.data.cameras.new("C"); co = bpy.data.objects.new("C", cd); s.collection.objects.link(co); s.camera = co; cd.lens = lens; cd.clip_end = 1e6
co.location = (0, 0, 420); co.rotation_euler = (math.radians(90 + pitch), 0, 0)
bpy.ops.wm.save_as_mainfile(filepath=out)
