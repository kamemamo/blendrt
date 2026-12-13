# 段階 58（花火）の見本と検証用シーン
# 使い方: Blender --background --factory-startup --python scenes/make_hanabi_scene.py [-- 出力.blend [isshun | check [rgb] | terasu 色 [rgb]]]
#   なし    割物の見本: 左から、菊（赤）・牡丹（緑）・変化菊（青から紫）・八重芯（紫の親星、黄と緑の芯）。どれも 5 号で、1.2 km 離れた所から、
#           開いてから 2 秒の露光で写す
#   isshun  同じ玉の、開いてから 1 秒の一瞬（1/250 秒の露光）
#   me      目で見た花火（段階 68）: 開いてから 0.5・1.0・1.5・… 秒の、目の残像（今から τ 秒前の光を exp(−τ/0.1 s) で重み付け）。
#           左から菊・牡丹・変化菊・八重芯を、開いてから 0.6・0.9・1.2・1.5 秒で
#   nobori  昇り曲導（銀）の尾を引いて昇る玉を、打ち上げてから開いて 2 秒までの長い露光で写す（段階 68）
#   段階 68 から、玉はメッシュの管ではなく花火の光源（addon/blendrt/hanabi.py の hanabi_light）で、レンダラーが描く時刻と
#   シャッターから、玉の打ち上げと星の光を求める。筒は玉が開く所の真下の地面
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
    isshun, nobori, me = "isshun" in args, "nobori" in args, "me" in args
    kata = (("kiku", ("aka",), ()), ("botan", ("midori",), ()), ("kiku", ("ao", "murasaki"), ()), ("botan", ("murasaki",), ("ki", "midori")))
    # シーンの時刻（フレーム 1、24 fps）を露光の真ん中にする。玉は、露光が開いてから 0〜2 秒（一瞬は 1 秒）になるように打ち上げる
    sc.render.fps, sc.frame_current = 24, 1
    now = 1.0 / 24.0
    _, t_rise = HB.shell_rise(5)
    for k, (kt, iro, shin) in enumerate(kata):
        if me:
            exp, after = 0.0, 0.6 + 0.3 * k
        elif isshun:
            exp, after = 1.0 / 250.0, 1.0
        elif nobori:
            exp = t_rise + 2.0
            after = 2.0 - 0.5 * exp
        else:
            exp, after = 2.0, 1.0
        HB.hanabi_light(f"Hanabi{k}", tsutsu=((k - 1.5) * 230.0, 0.0, 0.0), gou=5, kata=kt, iro=iro, shin=shin,
                        launch=now - t_rise - after, exposure=exp, kyokudo="gin" if nobori else None, eye=HB.EYE if me else 0.0)
    cam = bpy.data.cameras.new("Cam")
    cam.lens = 45.0
    co = add("Cam", cam, (0, -1200.0, 170.0))
    co.rotation_euler = (math.radians(90), 0, 0)
    sc.camera = co
    sc.view_settings.exposure = 1.0 if isshun else 3.0 if me else 6.0
    # 筒のある地面（反射率 5%。描くには三角形が要る。カメラからは見えない）
    m = bpy.data.materials.new("Jimen")
    m.use_nodes = True
    m.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.05, 0.05, 0.05, 1)
    quad("Jimen", 3000.0, m, (0, 0, 0))
bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(args[0] if args and args[0].endswith(".blend") else os.path.join(here, "../out/hanabi.blend")))
