# 段階 53（雪）の見本と検証用シーン。何も付けなければ、飛石・竹の垣・枝・椀に雪を積もらせた見本を作る
# 使い方: Blender --background --factory-startup --python scenes/make_yuki_scene.py [-- 出力.blend [check 太陽の角度（°） [厚さ m 粒の径 mm 下の面の反射率]]]
#   check  雪の球を平行投影で真上から見る。太陽はカメラの向きから指定の角度だけ傾け、放射照度は π（白いランバートの面が 1）。
#          画素ごとに、反射の角度分布の式やモンテカルロの値と比べられる。角度が負なら、明るさ 1 の空だけ（白い炉）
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


if "check" in args:
    k = args.index("check")
    beta, depth, grain, rho = (float(args[k + 1 + i]) if len(args) > k + 1 + i else v for i, v in enumerate((60.0, 100.0, 0.2, 0.0)))
    sc.cycles.samples = 64
    sc.render.resolution_x = sc.render.resolution_y = 200
    sc.cycles.max_bounces = 0
    m = principled("Yuki", (rho, rho, rho), use_yuki=True, yuki_mode=0, yuki_depth=depth, yuki_density=150.0, yuki_grain=grain, yuki_rough=0.0, yuki_glint=0.0)
    bpy.ops.mesh.primitive_uv_sphere_add(segments=256, ring_count=128, radius=1.0)
    o = bpy.context.object
    o.data.materials.append(m)
    o.data.polygons.foreach_set("use_smooth", [True] * len(o.data.polygons))
    c = bpy.data.cameras.new("Cam")
    c.type, c.ortho_scale = "ORTHO", 2.0
    sc.camera = add("Cam", c, (0, 0, 5))
    w = bpy.data.worlds.new("World")
    sc.world = w
    w.use_nodes = True
    v = 1.0 if beta < 0 else 0.0
    w.node_tree.nodes["Background"].inputs["Color"].default_value = (v, v, v, 1)
    if beta >= 0:
        l = bpy.data.lights.new("Sun", "SUN")
        l.energy, l.angle = math.pi, 0.0
        s = add("Sun", l)
        b = math.radians(beta)
        s.rotation_euler = Vector((math.sin(b), 0, math.cos(b))).to_track_quat("Z", "Y").to_euler()

else:
    # 見本: 飛石・細い枝・竹の垣・椀に、雪を積もらせる（アドオンの「雪を積もらせる」と同じ処理）
    import importlib.util, random
    from mathutils import noise

    spec = importlib.util.spec_from_file_location("yuki", os.path.join(here, "../addon/blendrt/yuki.py"))
    yuki = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(yuki)
    sc.render.resolution_x, sc.render.resolution_y = 1280, 720
    sc.cycles.samples = 256
    sc.view_settings.view_transform = "AgX"
    blendrt(sc, use_spectral=True)
    rng = random.Random(53)
    tsuchi, ishi, ki, take, urushi = (principled(n, c, r) for n, c, r in (
        ("Tsuchi", (0.16, 0.12, 0.08), 0.95), ("Ishi", (0.24, 0.24, 0.23), 0.8), ("Ki", (0.10, 0.07, 0.05), 0.85), ("Take", (0.42, 0.36, 0.18), 0.4), ("Urushi", (0.25, 0.012, 0.008), 0.12)))

    def mesh(name, v, f, mat):
        me = bpy.data.meshes.new(name)
        me.from_pydata(v, [], f)
        me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
        me.materials.append(mat)
        return add(name, me)

    def eda(p, q, r0, r1, n=10, m=8):
        """p から q へ、少し曲がる枝（先細りの管）"""
        d = (q - p).normalized()
        t = d.cross(Vector((0, 0, 1)) if abs(d.z) < 0.9 else Vector((1, 0, 0))).normalized()
        b = d.cross(t)
        s, v, f = rng.uniform(0, 50), [], []
        for i in range(n + 1):
            u = i / n
            w = (q - p).length * 0.10 * math.sin(math.pi * u)
            c = p.lerp(q, u) + t * w * noise.noise((s, u * 2.5, 0)) * 2 + b * w * noise.noise((0, s, u * 2.5)) * 2
            r = r0 + (r1 - r0) * u
            v += [c + (t * math.cos(2 * math.pi * k / m) + b * math.sin(2 * math.pi * k / m)) * r for k in range(m)]
        f = [(i * m + k, i * m + (k + 1) % m, (i + 1) * m + (k + 1) % m, (i + 1) * m + k) for i in range(n) for k in range(m)]
        return v, f, v[-m:]

    V, F = [], []

    def ki_eda(p, d, l, r, g):
        q = p + d * l
        v, f, _ = eda(p, q, r, r * 0.62)
        F.extend(tuple(a + len(V) for a in x) for x in f)
        V.extend(v)
        if g == 0:
            return
        for k in range(3 if g > 1 else 2):
            a = Vector((rng.gauss(0, 0.55), rng.gauss(0, 0.55), rng.gauss(0.12, 0.28)))
            s = 1.0 if k == 0 else rng.uniform(0.45, 0.95)
            ki_eda(p.lerp(q, s), (d + a).normalized(), l * rng.uniform(0.55, 0.8), r * 0.62 * (0.9 if k == 0 else 0.7), g - 1)

    g = 60
    jimen = mesh("Jimen", [(-3 + 6 * i / g, -2 + 5 * j / g, 0.02 * noise.noise((i * 0.3, j * 0.3, 0))) for j in range(g + 1) for i in range(g + 1)],
                 [(j * (g + 1) + i, j * (g + 1) + i + 1, (j + 1) * (g + 1) + i + 1, (j + 1) * (g + 1) + i) for j in range(g) for i in range(g)], tsuchi)
    ishis = []
    for i, (x, y, r, hh) in enumerate(((-0.55, 0.1, 0.24, 0.16), (0.02, -0.28, 0.19, 0.12), (-0.85, 0.75, 0.30, 0.42))):
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=5, radius=1.0)
        o = bpy.context.object
        for q in o.data.vertices:
            c = q.co.copy()
            q.co = Vector((c.x * r, c.y * r * 0.85, min(c.z * hh * 1.5, hh + 0.02 * noise.noise(c * 2)))) * (1 + 0.25 * noise.noise(c * 1.5 + Vector((i * 7, 0, 0))))
        o.data.polygons.foreach_set("use_smooth", [True] * len(o.data.polygons))
        o.location = (x, y, 0)
        o.data.materials.append(ishi)
        ishis.append(o)
    ki_eda(Vector((1.15, 0.75, 0)), Vector((-0.28, -0.12, 1)).normalized(), 0.62, 0.030, 4)
    eda_o = mesh("Eda", V, F, ki)
    kaki = []
    for k in range(9):
        bpy.ops.mesh.primitive_cylinder_add(vertices=32, radius=0.022, depth=0.75, location=(-1.6 + 0.16 * k, 1.55, 0.36))
        kaki.append(bpy.context.object)
    for z in (0.25, 0.62):
        bpy.ops.mesh.primitive_cylinder_add(vertices=32, radius=0.018, depth=1.7, location=(-0.96, 1.51, z), rotation=(0, math.pi / 2, 0))
        kaki.append(bpy.context.object)
    for o in kaki:
        o.data.materials.append(take)
        for q in o.data.polygons:
            q.use_smooth = len(q.vertices) == 4
    # 朱の椀
    prof, n = [(0.0, 0.004), (0.030, 0.004), (0.032, 0.0), (0.036, 0.0), (0.036, 0.012), (0.060, 0.030), (0.068, 0.070), (0.066, 0.072), (0.058, 0.034), (0.030, 0.020), (0.0, 0.018)], 96
    wan = mesh("Wan", [(r * math.cos(2 * math.pi * k / n), r * math.sin(2 * math.pi * k / n), z) for r, z in prof for k in range(n)],
               [(i * n + k, i * n + (k + 1) % n, (i + 1) * n + (k + 1) % n, (i + 1) * n + k) for i in range(len(prof) - 1) for k in range(n)], urushi)
    wan.location = (0.42, -0.30, 0.105)      # 雪の上に置く
    wan.scale = (1.5, 1.5, 1.5)
    bpy.context.view_layer.update()

    m = yuki.yuki_material("Yuki", yuki_depth=0.1, yuki_density=120.0, yuki_grain=0.2)
    every = [jimen, *ishis, eda_o, *kaki, wan]
    import time
    for nm, obs, kw in (("Jimen", [jimen], dict(depth=0.10, res=0.02, bounds=(-2.6, 2.6, -1.6, 2.8))), ("Ishi", ishis, dict(depth=0.09, res=0.006, slope=48.0, least=0.012)), ("Eda", [eda_o], dict(depth=0.07, res=0.0025, slope=52.0)),
                        ("Kaki", kaki, dict(depth=0.05, res=0.003)), ("Wan", [wan], dict(depth=0.05, res=0.003))):
        t = time.time()
        o = yuki.tsumoru(obs, [q for q in every if q not in obs and not (nm == "Jimen" and q is wan)], name="Yuki" + nm, material=m, **kw)
        print(nm, o and len(o.data.polygons), "面", round(time.time() - t, 2), "秒")
    mesh("Tooku", [(-60, 2.7, -0.0), (60, 2.7, 0.0), (60, 90, 3.0), (-60, 90, 3.0)], [(0, 1, 2, 3)], m)
    w = bpy.data.worlds.new("World")
    sc.world = w
    w.use_nodes = True
    nt = w.node_tree
    sky = nt.nodes.new("ShaderNodeTexSky")
    sky.sky_type = "MULTIPLE_SCATTERING"
    sky.sun_elevation, sky.sun_rotation = math.radians(18.0), math.radians(-38.0)
    nt.links.new(sky.outputs["Color"], nt.nodes["Background"].inputs["Color"])
    c = bpy.data.cameras.new("Cam")
    c.lens = 42
    o = sc.camera = add("Cam", c, (0.25, -2.6, 0.95))
    o.rotation_euler = (Vector((0.0, 0.3, 0.30)) - o.location).to_track_quat("-Z", "Y").to_euler()
    sc.view_settings.exposure = -3.6

bpy.ops.wm.save_as_mainfile(filepath=args[0] if args else os.path.join(here, "yuki.blend"), compress=True)
