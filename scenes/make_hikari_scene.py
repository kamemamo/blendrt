# ガラスや鏡で集まった光が、空気や霧の中で筋になって見える場面（段階 106）
# 使い方: Blender -b --factory-startup --python scenes/make_hikari_scene.py -- 種類 出力.blend [追加の設定（JSON）]
# 種類:
#   kiriko  見本。かすんだ暗い部屋の台に、切り子の玉・なめらかな玉・金の板を置き、細い灯を当てる
#   check   検証用。黒い床の上のガラスの玉と金の板に、広がりの大きい日（6°）を当てる。光子を使わないパストレーシングでも収束する
import bpy, sys, math, json
from mathutils import Vector

a = sys.argv[sys.argv.index("--") + 1 :]
kind, out = a[:2]
bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.cycles.blur_glossy = 0.0
s.cycles.sample_clamp_indirect = 0.0
s.view_settings.view_transform = "AgX"
w = bpy.data.worlds.new("W")
s.world = w
w.use_nodes = True
bg = w.node_tree.nodes["Background"]


def mat(name, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    for k, v in kw.items():
        p.inputs[k.replace("_", " ")].default_value = v
    return m


def ball(r, loc, m, seg=128):
    bpy.ops.mesh.primitive_uv_sphere_add(radius=r, location=loc, segments=seg, ring_count=seg // 2)
    bpy.ops.object.shade_smooth()
    o = bpy.context.object
    o.data.materials.append(m)
    return o


def sun(el, az, angle, e, col=(1, 1, 1)):
    l = bpy.data.lights.new("Hi", "SUN")
    l.energy, l.angle, l.color = e, math.radians(angle), col
    o = bpy.data.objects.new("Hi", l)
    s.collection.objects.link(o)
    d = Vector((math.cos(math.radians(az)) * math.cos(math.radians(el)), math.sin(math.radians(az)) * math.cos(math.radians(el)), math.sin(math.radians(el))))
    o.rotation_euler = d.to_track_quat("Z", "Y").to_euler()


def camera(loc, at, lens):
    c = bpy.data.cameras.new("C")
    o = bpy.data.objects.new("C", c)
    s.collection.objects.link(o)
    s.camera = o
    c.lens = lens
    o.location = loc
    o.rotation_euler = (Vector(at) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()


kuki = dict(use_kuuki=True, kuuki_temp=8.0, kuuki_humidity=90.0, kuuki_vis=20.0, kuuki_top=200.0, kuuki_radius=2.0)
kuki.update(use_kiri=True, kiri_top=5.0, kiri_soft=3.0, kiri_size=10.0, kiri_spread=0.1, use_caustics=True)
if kind == "check":
    s.render.resolution_x, s.render.resolution_y = 240, 160
    bg.inputs[1].default_value = 0.0
    kuki.update(kiri_vis=12.0)
    black = mat("Kuro", Base_Color=(0, 0, 0, 1), Specular_IOR_Level=0.0)
    bpy.ops.mesh.primitive_plane_add(size=12)
    bpy.context.object.data.materials.append(black)
    ball(0.5, (-0.8, 0, 1.2), mat("Garasu", Base_Color=(1, 1, 1, 1), Roughness=0.0, IOR=1.5, Transmission_Weight=1.0))
    bpy.ops.mesh.primitive_plane_add(size=0.8, location=(1.2, 0.3, 0.4), rotation=(math.radians(12), math.radians(20), 0))
    bpy.context.object.data.materials.append(mat("Kin", Base_Color=(0.95, 0.75, 0.4, 1), Metallic=1.0, Roughness=0.03))
    sun(35, 170, 6.0, 5.0)
    camera((0.3, -5.0, 1.6), (0.2, 0, 1.0), 40)
else:
    # 暗い部屋の板の台に、切り子の玉・なめらかな玉・金の板を置き、細いスポットの灯を 1 つずつ当てる
    s.render.resolution_x, s.render.resolution_y = 960, 540
    bg.inputs[0].default_value = (0.3, 0.4, 0.6, 1)
    bg.inputs[1].default_value = 0.01
    kuki.update(use_kiri=False, kuuki_vis=0.1, kuuki_humidity=92.0)
    s.view_settings.exposure = 1.5
    dai = mat("Dai", Base_Color=(0.10, 0.055, 0.03, 1), Roughness=0.45)
    kabe = mat("Kabe", Base_Color=(0.10, 0.09, 0.08, 1), Roughness=0.9)
    bpy.ops.mesh.primitive_plane_add(size=12)
    bpy.context.object.data.materials.append(dai)
    bpy.ops.mesh.primitive_plane_add(size=12, location=(0, 2.6, 4), rotation=(math.radians(90), 0, 0))
    bpy.context.object.data.materials.append(kabe)
    g = mat("Kiriko", Base_Color=(1, 1, 1, 1), Roughness=0.0, IOR=1.55, Transmission_Weight=1.0)
    g.node_tree.nodes["Principled BSDF"].inputs["Transmission Dispersion Scale"].default_value = 1.0
    g.node_tree.nodes["Principled BSDF"].inputs["Transmission Dispersion Abbe Number"].default_value = 15.0
    bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=2, radius=0.36, location=(-0.15, 0, 0.75), rotation=(0.3, 0.2, 0.4))
    bpy.context.object.data.materials.append(g)
    ball(0.26, (-1.65, 0.1, 0.8), mat("Tama", Base_Color=(0.75, 0.95, 0.92, 1), Roughness=0.0, IOR=1.5, Transmission_Weight=1.0))
    bpy.ops.mesh.primitive_plane_add(size=0.42, location=(1.35, 0.1, 0.5), rotation=(math.radians(8), math.radians(-14), 0))
    bpy.context.object.data.materials.append(mat("Kin", Base_Color=(0.95, 0.72, 0.35, 1), Metallic=1.0, Roughness=0.02))
    for (x, y, z), at, deg, e, col in (
        ((-3.2, 0.1, 2.4), (-1.65, 0.1, 0.8), 13, 1500, (1.0, 0.85, 0.65)),
        ((-1.2, 0.0, 3.2), (-0.15, 0, 0.75), 15, 2200, (1.0, 0.95, 0.88)),
        ((0.4, 0.1, 3.1), (1.35, 0.1, 0.5), 8, 1800, (1.0, 0.85, 0.65)),
    ):
        l = bpy.data.lights.new("Akari", "SPOT")
        l.energy, l.color, l.shadow_soft_size, l.spot_size, l.spot_blend = e, col, 0.008, math.radians(deg), 0.15
        o = bpy.data.objects.new("Akari", l)
        s.collection.objects.link(o)
        o.location = (x, y, z)
        o.rotation_euler = (Vector((x, y, z)) - Vector(at)).to_track_quat("Z", "Y").to_euler()
    camera((-0.1, -4.6, 1.35), (-0.1, 0, 0.92), 42)
if len(a) > 2:
    kuki.update(json.loads(a[2]))
g = w.bl_system_properties_get(do_create=True)
g["blendrt"] = kuki
bpy.ops.wm.save_as_mainfile(filepath=out)
