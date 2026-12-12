# 段階 56（夏: 紫陽花と蛍）の見本と検証用シーン
# 使い方: Blender --background --factory-startup --python scenes/make_natsu_scene.py [-- 出力.blend [check r|t|u|w [ran] | hotaru [rgb] | ajisai]]
#   なし    手毬咲きの青い紫陽花と、額咲きの紫の紫陽花の株
#   ajisai  紫陽花の見本（青・紫・赤・白の手毬咲きの花房、額咲きの花房、萼 1 枚の表と裏）。灰色の面の上に置き、斜め上から日を当てる
#   check   紫陽花の萼の四角を 11 枚（Al³⁺ と結んだ割合 0〜1）、平行投影で真上から見る。明るさ 1 の広い面で、
#           r = 表から照らす（表の反射率）、u = 裏から見て、裏から照らす（裏の反射率）、t = 裏から照らす（透過率）、w = 明るさ 1 の空で囲む。
#           ran を付けると、色素・Al³⁺ の割合・裏の割合・厚さ・散乱を乱数で決めた 11 枚にする
#   hotaru  蛍の光の明るさの検証: 輝度 1 の蛍の発光器（楕円体）を、白い面（反射率 0.8）の 0.1 m 上に 1 つ置き、真上から平行投影で見る。
#           真下の面の輝度は 0.8 × 輝度 × 楕円の上下の断面積 / 距離² になる。rgb ならスペクトルの設定を入れない
import bpy, math, os, random, sys
from mathutils import Vector

here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sys.path.insert(0, os.path.join(here, "../addon/blendrt"))
import ha as H
import hotaru as HO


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


def ajisai(name, iro="AJISAI_AO", kasen=False):
    """紫陽花の萼のマテリアル（アドオンの見本と同じ値）"""
    ant, al, ura, thick = {"AJISAI_AO": (9.6, 1.0, 0.6, 0.2), "AJISAI_MURASAKI": (9.6, 0.3, 0.6, 0.2), "AJISAI_BENI": (9.6, 0.03, 0.6, 0.2), "AJISAI_SHIRO": (0.0, 1.0, 0.6, 0.2)}[iro]
    if kasen:
        ant, ura, thick = 1.5 * ant, 1.0, 0.3
    return H.hana_material(name, use_ajisai=True, hana_ant=ant, hana_al=al, hana_ura=ura, hana_thick=thick, hana_hiraki=0.55, hana_moto=0.0,
                           hana_inner=0.0 if kasen else 0.35, hana_size=0.0045 if kasen else 0.015)


def ha_mat():
    return H.ha_material("AjisaiHa", ha_kind=2, ha_turn=0.0, ha_ant=1.0, ha_brown=0.0, ha_layers=1.8, ha_size=0.13)


def sun(energy=2.5, d=(0.3, 0.6, 1.0)):
    l = bpy.data.lights.new("Sun", "SUN")
    l.energy, l.angle = energy, 0.009
    s = add("Sun", l)
    s.rotation_euler = Vector(d).to_track_quat("Z", "Y").to_euler()


w = bpy.data.worlds.new("World")
sc.world = w
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0, 0, 0, 1)
kuki = principled("AjisaiKuki", (0.13, 0.17, 0.07), 0.6)

if "check" in args:
    k = args.index("check")
    kind = args[k + 1]
    sc.cycles.samples = 256
    sc.render.resolution_x, sc.render.resolution_y = 440, 40
    sc.cycles.max_bounces = 0 if kind == "w" else 1
    rng = random.Random(56)
    for i in range(11):
        kw = dict(hana_ant=9.6, hana_al=i / 10, hana_ura=0.6, hana_thick=0.2)
        if "ran" in args:
            kw = dict(hana_ant=rng.choice((0.0, 3.0, 9.6, 30.0)), hana_al=rng.uniform(0, 1), hana_ura=rng.uniform(0, 1), hana_thick=rng.choice((0.08, 0.2, 0.4)),
                      hana_scatter=rng.choice((1.0, 4.0, 12.0)))
            print("値", kw)
        m = principled(f"Aji{i}", (0.5, 0.5, 0.5), 0.4, use_hana=True, use_ajisai=True, hana_hiraki=0.55, hana_moto=0.0, hana_mura=0.0, hana_inner=0.0, **kw)
        m.node_tree.nodes["Principled BSDF"].inputs["IOR"].default_value = 1.45
        quad(f"Aji{i}", 0.05, m, ((i - 5) * 0.1, 0, 0), flip=kind == "u")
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
    v = 1.0 if kind == "w" else 0.0
    w.node_tree.nodes["Background"].inputs["Color"].default_value = (v, v, v, 1)

elif "hotaru" in args:
    # 蛍の発光器（輝度 1 cd/m² 相当の強さ 1/683）を、白い面の 0.1 m 上に置く。面は 0.4 m 四方を 400 画素で写す
    if "rgb" not in args:
        blendrt(sc, use_spectral=True)
    sc.cycles.samples = 1024
    sc.cycles.max_bounces = 1
    sc.render.resolution_x = sc.render.resolution_y = 400
    sc.view_settings.view_transform = "Standard"
    o = HO.hotaru_tobasu("Hotaru", [Vector((0, 0, 0.1))], photons=1.0, period=2.0, on=1.0, exposure=0.0, seed=1)
    lv = o.data.polygons[0].material_index
    # どの段になったかによらず、強さを 1/683（輝度 1 cd/m²）にそろえる
    for m in o.data.materials:
        b = m.node_tree.nodes["Principled BSDF"]
        b.inputs["Emission Strength"].default_value = 1.0 / (683.0 * HO.COLOR_Y)
        b.inputs["Base Color"].default_value = (0, 0, 0, 1)
    a, b_, c = HO.LANTERN
    print("値 真下の面の輝度（cd/m²）の答え", 0.8 * 1.0 * math.pi * a * b_ / 0.1 ** 2 / math.pi, "→ シーンの値", 0.8 * a * b_ / 0.1 ** 2 / 683.0)
    quad("Yuka", 0.2, principled("Yuka", (0.8, 0.8, 0.8), 1.0), (0, 0, 0))
    cam = bpy.data.cameras.new("Cam")
    cam.type, cam.ortho_scale = "ORTHO", 0.4
    sc.camera = add("Cam", cam, (0, 0, 0.09))

else:
    blendrt(sc, use_spectral=True)
    sc.view_settings.view_transform = "AgX"
    sc.render.resolution_x, sc.render.resolution_y = 1280, 800
    sc.cycles.samples = 256
    leaf = ha_mat()
    if "ajisai" in args:
        # 紫陽花の見本: 青・紫・赤・白の手毬咲きの花房と、額咲きの花房、萼 1 枚の表と裏
        w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.35, 0.38, 0.42, 1)
        rng = random.Random(6)
        for i, iro in enumerate(("AJISAI_AO", "AJISAI_MURASAKI", "AJISAI_BENI", "AJISAI_SHIRO")):
            g = ajisai(f"Ajisai{i}", iro)
            ks = ajisai(f"Kasen{i}", iro, True)
            me, n = H.ajisai_hanabusa(f"Temari{i}", rng, H.TEMARI, 0.015, 2, 1.0, g, kuki, ks, ks)
            add(f"Temari{i}", me, ((i - 1.5) * 0.21, 0.09, 0.0))
            if i < 2:
                me, n = H.ajisai_hanabusa(f"Gaku{i}", rng, H.GAKU, 0.015, 2, 1.0, g, kuki, ks, ks)
                add(f"Gaku{i}", me, ((i - 1.5) * 0.21, -0.16, 0.0))
        for j, ura in enumerate((False, True)):
            b = H.Build()
            lf = H.Leaf(H.AJISAI, 2)
            pts = lf.cup(rng) * 0.05
            if ura:
                pts[:, 0] *= -1
                pts[:, 2] *= -1
            b.add(lf, pts)
            m = ajisai(f"Gaku1mai{j}", "AJISAI_AO")
            blendrt(m, hana_size=0.05)
            add(f"Gaku1mai{j}", b.mesh(f"Gaku1mai{j}", m), (0.12 + 0.07 * j, -0.19, 0.0))
        c = bpy.data.cameras.new("Cam")
        c.type, c.ortho_scale = "ORTHO", 0.92
        sc.camera = add("Cam", c, (0, -0.03, 1))
        sc.render.resolution_y = 860
        quad("Yuka", 2.0, principled("Yuka", (0.30, 0.30, 0.30), 0.8), (0, 0, -0.03))
        sun()
        sc.view_settings.view_transform = "Standard"
    else:
        sky = w.node_tree.nodes.new("ShaderNodeTexSky")
        sky.sky_type = "MULTIPLE_SCATTERING"
        sky.sun_elevation, sky.sun_rotation = math.radians(40), math.radians(20)
        w.node_tree.links.new(sky.outputs[0], w.node_tree.nodes["Background"].inputs["Color"])
        tsuchi = principled("Tsuchi", (0.08, 0.075, 0.05), 0.95)
        quad("Tsuchi", 8.0, tsuchi, (0, 0, 0))
        a = H.ajisai_kabu("AjisaiAo", kind=H.TEMARI, seed=1, gaku=ajisai("Ao"), ha=leaf, kuki=kuki, shin=ajisai("AoKasen", kasen=True), kasen=ajisai("AoKasen2", kasen=True))
        a.location = (-0.9, 0, 0)
        b = H.ajisai_kabu("AjisaiGaku", kind=H.GAKU, seed=2, gaku=ajisai("Murasaki", "AJISAI_MURASAKI"), ha=leaf, kuki=kuki, shin=ajisai("MuraKasen", "AJISAI_MURASAKI", True),
                          kasen=ajisai("MuraKasen2", "AJISAI_MURASAKI", True))
        b.location = (0.9, 0.2, 0)
        print("萼", a["blendrt_leaves"], b["blendrt_leaves"])
        c = bpy.data.cameras.new("Cam")
        c.lens = 35
        sc.camera = add("Cam", c, (0, -4.2, 1.3))
        sc.camera.rotation_euler = (Vector((0, 0, 0.75)) - sc.camera.location).to_track_quat("-Z", "Y").to_euler()
        sc.view_settings.exposure = -4.0

bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(args[0] if args and args[0].endswith(".blend") else os.path.join(here, "../out/natsu.blend")))
