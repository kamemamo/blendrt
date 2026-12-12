# 段階 55（桜）の見本と検証用シーン
# 使い方: Blender --background --factory-startup --python scenes/make_sakura_scene.py [-- 出力.blend [check r|t|u|w [ran] | hana [ura]]]
#   なし   花の付いた桜の木と、その下に散った花びら
#   hana   花の見本（蕾から散りぎわまでの花と、花びら 1 枚の表と裏）。灰色の面の上に置く。ura なら面を除いて、裏から日を当てる
#   check  花びらの素材の四角を 11 枚（アントシアニン 0〜5 µg/cm²）、平行投影で真上から見る。明るさ 1 の広い面で、
#          r = 表から照らす（表の反射率）、u = 裏から見て、裏から照らす（裏の反射率）、t = 裏から照らす（透過率）、w = 明るさ 1 の空で囲む。
#          ran を付けると、色素・裏の割合・厚さ・散乱・しおれを乱数で決めた 11 枚にする
import bpy, math, os, random, sys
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
    rng = random.Random(55)
    for i in range(11):
        kw = dict(hana_ant=i / 2)
        if "ran" in args:
            kw = dict(hana_ant=rng.choice((0.0, 0.5, 2.0, 8.0)), hana_ura=rng.uniform(0, 1), hana_thick=rng.choice((0.05, 0.12, 0.3)), hana_scatter=rng.choice((1.0, 4.0, 12.0)),
                      hana_brown=rng.choice((0.0, 0.0, 0.3, 1.0)))
            print("値", kw)
        # 咲き進み 0.55（色素の倍率 1）、付け根の濃さ 0 で、場所によらない値にする
        m = principled(f"Hana{i}", (0.5, 0.5, 0.5), 0.4, use_hana=True, hana_hiraki=0.55, hana_moto=0.0, hana_mura=0.0, hana_inner=0.0, **kw)
        m.node_tree.nodes["Principled BSDF"].inputs["IOR"].default_value = 1.45
        quad(f"Hana{i}", 0.05, m, ((i - 5) * 0.1, 0, 0), flip=kind == "u")
    if kind != "w":
        e = bpy.data.materials.new("Emit")
        e.use_nodes = True
        nt = e.node_tree
        n = nt.nodes.new("ShaderNodeEmission")
        nt.links.new(n.outputs[0], nt.nodes["Material Output"].inputs["Surface"])
        quad("Emit", 200.0, e, (0, 0, 2 if kind in ("r", "u") else -2))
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
    import ha as H

    sc.render.resolution_x, sc.render.resolution_y = 1280, 800
    sc.cycles.samples = 256
    sc.view_settings.view_transform = "AgX"
    blendrt(sc, use_spectral=True)
    w = bpy.data.worlds.new("World")
    sc.world = w
    w.use_nodes = True
    ki = principled("Ki", (0.075, 0.062, 0.058), 0.8)
    gaku = principled("Gaku", (0.22, 0.05, 0.04), 0.5)
    shibe = principled("Shibe", (0.80, 0.62, 0.64), 0.5, use_hana=True, hana_ant=1.5, hana_ura=1.0, hana_moto=0.0, hana_inner=0.0, hana_thick=0.08)
    yaku = principled("Yaku", (0.62, 0.42, 0.10), 0.6)
    if "hana" in args:
        # 花の見本: 蕾から散りぎわまでの花 5 つと、花びら 1 枚（表と裏）。灰色の面の上に置き、斜め上から日を当てる
        w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.35, 0.38, 0.42, 1)
        rng = random.Random(5)
        for i, t in enumerate((0.1, 0.3, 0.5, 0.75, 1.0)):
            b, v, f, mi = H.Build(), [], [], []
            leaf = H.Leaf(H.HANA, 2)
            H.hana_parts(0.016, rng, 2, leaf, b, v, f, mi, [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]], open_=min(1.0, 0.4 + t))
            m = H.hana_material(f"Hana{i}", hana_hiraki=t, hana_size=0.016)
            me = b.mesh(f"Hana{i}", m)
            o = add(f"Hana{i}", me, ((i - 2) * 0.045, 0.02, 0.0))
            p = bpy.data.meshes.new(f"Shibe{i}")
            p.from_pydata([tuple(x) for x in v], [], f)
            for q, k in zip(p.polygons, mi):
                q.material_index = k - 1
            for x in (gaku, shibe, yaku):
                p.materials.append(x)
            add(f"Shibe{i}", p, o.location)
        for j, ura in enumerate((False, True)):
            b = H.Build()
            leaf = H.Leaf(H.HANA, 2)
            pts = leaf.cup(rng) * 0.03
            if ura:
                pts[:, 0] *= -1
                pts[:, 2] *= -1
            b.add(leaf, pts)
            add(f"Hanabira{j}", b.mesh(f"Hanabira{j}", H.hana_material(f"Hanabira{j}", hana_size=0.03)), (-0.02 + 0.045 * j, -0.035, 0.0))
        c = bpy.data.cameras.new("Cam")
        c.type, c.ortho_scale = "ORTHO", 0.24
        sc.camera = add("Cam", c, (0, 0, 1))
        sc.render.resolution_y = 860
        if "ura" not in args:
            g = principled("Yuka", (0.30, 0.30, 0.30), 0.8)
            quad("Yuka", 1.0, g, (0, 0, -0.03))
        l = bpy.data.lights.new("Sun", "SUN")
        l.energy, l.angle = 2.5, 0.009
        s = add("Sun", l)
        s.rotation_euler = Vector((0.3, 0.6, -1.0 if "ura" in args else 1.0)).to_track_quat("Z", "Y").to_euler()
        sc.view_settings.view_transform = "Standard"
    else:
        sky = w.node_tree.nodes.new("ShaderNodeTexSky")
        sky.sky_type = "MULTIPLE_SCATTERING"
        sky.sun_elevation, sky.sun_rotation = math.radians(35), math.radians(20)
        w.node_tree.links.new(sky.outputs[0], w.node_tree.nodes["Background"].inputs["Color"])
        tsuchi = principled("Tsuchi", (0.10, 0.075, 0.05), 0.95)
        bpy.ops.mesh.primitive_grid_add(x_subdivisions=120, y_subdivisions=120, size=16)
        g = bpy.context.object
        from mathutils import noise

        for v in g.data.vertices:
            v.co.z = 0.12 * noise.noise(v.co * 0.5) + 0.015 * noise.noise(v.co * 3)
        g.data.materials.append(tsuchi)
        hana = H.hana_material("Hanabira")
        t = H.sakura_ki("Sakura", seed=1, hana=hana, ki=ki, gaku=gaku, shibe=shibe, yaku=yaku, shizen=False)
        bpy.context.view_layer.update()
        print("花びら", t["blendrt_leaves"], "枝", len(t.children))
        chiru = H.hana_material("Chiru", hana_hiraki=0.9, hana_brown=0.05, hana_mura=0.5, hana_mura_size=0.2)
        o = H.chirasu([g], [t], density=1500, size=0.016, kind=H.HANA, dry=0.25, bounds=(-4, 4, -4, 4), material=chiru, weight=H.under_trees([t]), shizen=False)
        print("散った花びら", o["blendrt_leaves"], len(o.data.polygons))
        c = bpy.data.cameras.new("Cam")
        c.lens = 30
        sc.camera = add("Cam", c, (-0.6, -6.5, 1.4))
        sc.camera.rotation_euler = (Vector((0.4, 0, 2.0)) - sc.camera.location).to_track_quat("-Z", "Y").to_euler()
        sc.view_settings.exposure = -4.2

bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(args[0] if args else os.path.join(here, "../out/sakura.blend")))
