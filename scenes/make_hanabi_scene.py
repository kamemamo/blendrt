# 段階 58（花火）の見本と検証用シーン
# 使い方: Blender --background --factory-startup --python scenes/make_hanabi_scene.py [-- 出力.blend [isshun | check [rgb] | terasu 色 [rgb]]]
#   なし    割物の見本: 左から、菊（赤）・牡丹（緑）・変化菊（青から紫）・八重芯（紫の親星、黄と緑の芯）。どれも 5 号で、1.2 km 離れた所から、
#           開いてから 2 秒の露光で写す
#   isshun  同じ玉の、開いてから 1 秒の一瞬
#   check   花火の色の検証: 輝度 1（シーンの値）の発光の四角を、色ごとに 6 枚（赤・緑・青・黄・橙・紫）並べ、平行投影で真上から見る。
#           スペクトルで描くと、画素は hanabi.rs の rgb（明るさ 1 の色）になる。rgb なら、スペクトルの設定を入れない（発光の色のまま）
#   terasu  花火の色の光で照らす検証: 輝度 1 の色の広い発光の面の下に、白い面（反射率 0.8）を置き、面を見る。面の輝度は 0.8 × 発光の色
import bpy, math, os, sys
from mathutils import Vector

here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sys.path.insert(0, os.path.join(here, "../addon/blendrt"))
import hanabi as HB

IRO = ("aka", "midori", "ao", "ki", "daidai", "murasaki")


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def add(name, data, loc=(0, 0, 0)):
    o = bpy.data.objects.new(name, data)
    o.location = loc
    sc.collection.objects.link(o)
    return o


def quad(name, s, mat, loc):
    me = bpy.data.meshes.new(name)
    me.from_pydata([(-s, -s, 0), (s, -s, 0), (s, s, 0), (-s, s, 0)], [], [(0, 1, 2, 3)])
    me.materials.append(mat)
    return add(name, me, loc)


def hikari(name, iro):
    """輝度 1（シーンの値）の、花火の色の発光（rgb なら、色の設定を入れない）"""
    m = HB.material(name, iro, 1.0 / HB.color_y(iro))
    if "rgb" in args:
        m.bl_system_properties_get()["blendrt"] = {}
    return m


w = bpy.data.worlds.new("Sora")
sc.world = w
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0, 0, 0, 1)
if "check" in args or "terasu" in args:
    if "rgb" not in args:
        blendrt(sc, use_spectral=True)
    sc.view_settings.view_transform = "Standard"
    sc.cycles.samples = 256
    cam = bpy.data.cameras.new("Cam")
    cam.type = "ORTHO"
    if "check" in args:
        sc.render.resolution_x, sc.render.resolution_y = 240, 40
        sc.cycles.max_bounces = 0
        for i, iro in enumerate(IRO):
            quad(f"Iro{i}", 0.05, hikari(f"Iro{i}", iro), ((i - 2.5) * 0.1, 0, 0))
        cam.ortho_scale = 0.6
        sc.camera = add("Cam", cam, (0, 0, 1))
    else:
        iro = args[args.index("terasu") + 1]
        sc.render.resolution_x = sc.render.resolution_y = 40
        sc.cycles.max_bounces = 1
        quad("Hikari", 200.0, hikari("Hikari", iro), (0, 0, 2)).rotation_euler = (math.pi, 0, 0)
        m = bpy.data.materials.new("Yuka")
        m.use_nodes = True
        b = m.node_tree.nodes["Principled BSDF"]
        b.inputs["Base Color"].default_value = (0.8, 0.8, 0.8, 1)
        b.inputs["Roughness"].default_value = 1.0
        quad("Yuka", 200.0, m, (0, 0, 0))
        cam.ortho_scale = 0.2
        sc.camera = add("Cam", cam, (0, 0, 1))
else:
    blendrt(sc, use_spectral=True)
    sc.view_settings.view_transform = "AgX"
    sc.render.resolution_x, sc.render.resolution_y = 1280, 400
    sc.cycles.samples = 512
    isshun = "isshun" in args
    kata = (("kiku", ("aka",), ()), ("botan", ("midori",), ()), ("kiku", ("ao", "murasaki"), ()), ("botan", ("murasaki",), ("ki", "midori")))
    for k, (kt, iro, shin) in enumerate(kata):
        HB.hanabi_utsu(f"Hanabi{k}", center=((k - 1.5) * 230.0, 0.0, 190.0), gou=5, kata=kt, iro=iro, shin=shin, t0=1.0 if isshun else 0.0,
                       exposure=0.0 if isshun else 2.0, seed=58 + k)
    cam = bpy.data.cameras.new("Cam")
    cam.lens = 45.0
    co = add("Cam", cam, (0, -1200.0, 170.0))
    co.rotation_euler = (math.radians(90), 0, 0)
    sc.camera = co
    sc.view_settings.exposure = 1.0 if isshun else 6.0
bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(args[0] if args and args[0].endswith(".blend") else os.path.join(here, "../out/hanabi.blend")))
