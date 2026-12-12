# 段階 54（紅葉）の見本と検証用シーン
# 使い方: Blender --background --factory-startup --python scenes/make_momiji_scene.py [-- 出力.blend [check r|t|w [ran] | ha [ura]]]
#   なし   もみじの木 2 本と、その下の落ち葉
#   ha     葉 1 枚ずつの見本（進み 5 段、黄、枯れ、いちょう、桜）。ura なら裏から日を当てる
#   check  葉の素材の四角を 11 枚（色づきの進み 0〜1）、平行投影で真上から見る。明るさ 1 の広い面で、
#          r = 表から照らす（反射率が出る）、t = 裏から照らす（透過率が出る）、w = 明るさ 1 の空で囲む（反射 + 透過）。
#          ran を付けると、色づきの代わりに、色素の量・枯れ・層の数を乱数で決めた 11 枚にする
import bpy, math, os, sys
from mathutils import Vector

here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def principled(name, color, rough=0.5, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    if kw:
        blendrt(m, **kw)
    return m


def add(name, data, loc=(0, 0, 0)):
    o = bpy.data.objects.new(name, data)
    o.location = loc
    sc.collection.objects.link(o)
    return o


def quad(name, s, mat, loc, flip=False):
    me = bpy.data.meshes.new(name)
    v = [(-s, -s, 0), (s, -s, 0), (s, s, 0), (-s, s, 0)]
    me.from_pydata(v, [], [(3, 2, 1, 0) if flip else (0, 1, 2, 3)])
    uv = me.uv_layers.new(name="UVMap")
    for l in me.loops:
        x, y, _ = v[l.vertex_index]
        uv.data[l.index].uv = (0.5 + 0.49 * x / s, 0.5 + 0.49 * y / s)
    me.materials.append(mat)
    return add(name, me, loc)


if "check" in args:
    k = args.index("check")
    kind = args[k + 1]
    sc.cycles.samples = 256
    sc.render.resolution_x, sc.render.resolution_y = 440, 40
    sc.cycles.max_bounces = 0 if kind == "w" else 1
    import random

    rng = random.Random(54)
    for i in range(11):
        kw = dict(ha_turn=i / 10)
        if "ran" in args:
            kw = dict(ha_turn=0.0, ha_chl=rng.choice((0.2, 2, 15, 60)), ha_car=rng.uniform(0, 15), ha_ant=rng.choice((0, 50, 200)), ha_brown=rng.choice((0, 0.5, 1)), ha_layers=rng.choice((1.0, 1.2, 1.6, 2.5, 4.0)))
            print("値", kw)
        m = principled(f"Ha{i}", (0.5, 0.5, 0.5), 0.4, use_ha=True, ha_mura=0.0, ha_inner=0.0, **kw)
        m.node_tree.nodes["Principled BSDF"].inputs["IOR"].default_value = 1.45
        quad(f"Ha{i}", 0.05, m, ((i - 5) * 0.1, 0, 0))
    if kind != "w":
        e = bpy.data.materials.new("Emit")
        e.use_nodes = True
        nt = e.node_tree
        n = nt.nodes.new("ShaderNodeEmission")
        nt.links.new(n.outputs[0], nt.nodes["Material Output"].inputs["Surface"])
        quad("Emit", 200.0, e, (0, 0, 2 if kind == "r" else -2))
    c = bpy.data.cameras.new("Cam")
    c.type, c.ortho_scale = "ORTHO", 1.1
    sc.camera = add("Cam", c, (0, 0, 1))
    w = bpy.data.worlds.new("World")
    sc.world = w
    w.use_nodes = True
    v = 1.0 if kind == "w" else 0.0
    w.node_tree.nodes["Background"].inputs["Color"].default_value = (v, v, v, 1)

else:
    sys.path.insert(0, os.path.join(here, "../addon/blendrt"))
    import ha as H, random

    sc.render.resolution_x, sc.render.resolution_y = 1280, 800
    sc.cycles.samples = 256
    sc.view_settings.view_transform = "AgX"
    blendrt(sc, use_spectral=True)
    w = bpy.data.worlds.new("World")
    sc.world = w
    w.use_nodes = True
    ki = principled("Ki", (0.10, 0.075, 0.055), 0.85)
    if "ha" in args:
        # 葉の見本: もみじの進み 6 段と、枯れ・いちょう・桜。白い面の上に少し浮かせ、後ろ斜めの上から日を当てる
        w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.35, 0.38, 0.42, 1)
        rng = random.Random(3)
        for i, (kind, kw) in enumerate([(0, dict(ha_turn=t)) for t in (0.1, 0.45, 0.65, 0.8, 1.0)] + [(0, dict(ha_turn=0.95, ha_ant=3.0)), (0, dict(ha_turn=0.95, ha_brown=0.7)), (1, dict(ha_turn=1.0, ha_ant=0.0, ha_kind=1)), (2, dict(ha_turn=0.8, ha_ant=12.0, ha_kind=2)), (2, dict(ha_turn=0.1, ha_ant=2.0, ha_kind=2))]):
            b = H.Build()
            leaf = H.Leaf(kind, 2)
            b.add(leaf, leaf.bend(rng) * 0.055)
            x, y = (i % 5 - 2) * 0.095, (0.055 if i < 5 else -0.05)
            add(f"Ha{i}", b.mesh(f"Ha{i}", H.ha_material(f"Ha{i}", ha_mura=0.1, ha_size=0.055, **{"ha_kind": kind, **kw})), (x, y - 0.015, 0))
        c = bpy.data.cameras.new("Cam")
        c.type, c.ortho_scale = "ORTHO", 0.5
        sc.camera = add("Cam", c, (0, 0, 1))
        sc.render.resolution_y = 620
        l = bpy.data.lights.new("Sun", "SUN")
        l.energy, l.angle = 2.5, 0.009
        s = add("Sun", l)
        s.rotation_euler = Vector((0.3, 0.6, -1.0 if "ura" in args else 1.0)).to_track_quat("Z", "Y").to_euler()
        sc.view_settings.view_transform = "Standard"
    else:
        sky = w.node_tree.nodes.new("ShaderNodeTexSky")
        sky.sky_type = "MULTIPLE_SCATTERING"
        sky.sun_elevation, sky.sun_rotation = math.radians(28), math.radians(20)
        w.node_tree.links.new(sky.outputs[0], w.node_tree.nodes["Background"].inputs["Color"])
        tsuchi = principled("Tsuchi", (0.10, 0.075, 0.05), 0.95)
        bpy.ops.mesh.primitive_grid_add(x_subdivisions=120, y_subdivisions=120, size=14)
        g = bpy.context.object
        from mathutils import noise

        for v in g.data.vertices:
            v.co.z = 0.12 * noise.noise(v.co * 0.5) + 0.015 * noise.noise(v.co * 3)
        g.data.materials.append(tsuchi)
        aka = H.ha_material("Aka", ha_turn=0.85)
        dai = H.ha_material("Daidai", ha_turn=0.8, ha_ant=4.0)
        ochi = H.ha_material("Ochiba", ha_turn=0.9, ha_brown=0.35, ha_mura=0.5, ha_mura_size=0.3)
        ochi.node_tree.nodes["Principled BSDF"].inputs["Roughness"].default_value = 0.65
        t = [H.momiji_ki("Momiji", seed=1, ha=aka, ki=ki, shizen=False), H.momiji_ki("Momiji2", height=3.8, seed=2, ha=dai, ki=ki, shizen=False)]
        t[1].location = (2.4, 2.0, 0)
        bpy.context.view_layer.update()
        for o in t:
            print("葉", o["blendrt_leaves"], "枝", len(o.children))
        o = H.chirasu([g], t, density=220, bounds=(-4, 4, -4, 4), material=ochi, shizen=False)
        print("落ち葉", o["blendrt_leaves"], len(o.data.polygons))
        c = bpy.data.cameras.new("Cam")
        c.lens = 32
        sc.camera = add("Cam", c, (-0.6, -5.2, 1.3))
        sc.camera.rotation_euler = (Vector((0.6, 0, 1.45)) - sc.camera.location).to_track_quat("-Z", "Y").to_euler()
        sc.view_settings.exposure = -4.2

bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(args[0] if args else os.path.join(here, "../out/momiji.blend")))
