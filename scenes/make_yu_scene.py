# 段階 47（釉薬）の検証用シーン。同じ形の茶碗 8 つに、違う釉を掛ける
# 奥: 青磁・飴釉・天目・織部 / 手前: 瑠璃・辰砂・志野・鈞窯
# 使い方: Blender --background --factory-startup --python scenes/make_yu_scene.py [-- 出力.blend [kama]]（既定: yu.blend）
#   kama   窯の焼き方（段階 50）。奥: 同じ鉄の釉を、炎だけ変えて焼く（酸素 5% 余り・ちょうど・一酸化炭素 0.3%・3%）/
#          手前: 銅の釉を片側だけ還元で・天目を 1300℃ で・鈞窯の釉を速く冷ます・ゆっくり冷ます
#   tsubo  釉を掛けない壺に、炎に乗った灰が積もって溶けた自然釉。左から 1160℃・1200℃・1250℃
#   yuteki 油滴と曜変の天目（段階 51）。左から、油滴（1250℃）・禾目（同じ釉を 1290℃ でゆっくり冷ます）・曜変
import bpy, math, os, random, sys
from mathutils import Vector

here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
kama, tsubo, yuteki = "kama" in args, "tsubo" in args, "yuteki" in args
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.cycles.samples = 512
sc.render.resolution_x, sc.render.resolution_y = 1280, 720


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def yu(name, base, rough=0.06, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*base, 1)
    b.inputs["Roughness"].default_value = rough
    b.inputs["IOR"].default_value = 1.5
    blendrt(m, use_yu=True, **kw)
    return m


TSUBO = [(0.0, 0.004), (0.050, 0.003), (0.0565, 0.0), (0.0600, 0.0015), (0.0680, 0.020), (0.0850, 0.060), (0.0990, 0.105), (0.1030, 0.140), (0.0960, 0.172), (0.0760, 0.195),
         (0.0540, 0.208), (0.0440, 0.218), (0.0425, 0.232), (0.0500, 0.246), (0.0530, 0.2495), (0.0525, 0.2525), (0.0480, 0.2515), (0.0400, 0.240), (0.0360, 0.226), (0.0370, 0.212),
         (0.0600, 0.196), (0.0880, 0.165), (0.0940, 0.135), (0.0880, 0.100), (0.0720, 0.050), (0.0540, 0.016), (0.0, 0.012)]


def chawan(name, loc, mat, seed=1, seg=160, key=None):
    """茶碗（径 12 cm、高さ 7 cm）。輪郭（半径, 高さ）を回して作る。高台の裏から、外側、口、内側の底へ。key に別の輪郭を渡せる"""
    key = key or [(0.0, 0.005), (0.018, 0.005), (0.0215, 0.0042), (0.0225, 0.0), (0.0262, 0.0), (0.0272, 0.0012), (0.0278, 0.0085), (0.034, 0.0115), (0.047, 0.0205),
           (0.0555, 0.035), (0.0590, 0.052), (0.0600, 0.0675), (0.0592, 0.0695), (0.0576, 0.0692), (0.0562, 0.0668), (0.0548, 0.052), (0.0510, 0.036), (0.0420, 0.0235),
           (0.0280, 0.0150), (0.0120, 0.0118), (0.0, 0.0115)]
    P = []
    for i in range(len(key) - 1):
        p0, p1, p2, p3 = (Vector(key[min(max(i + j, 0), len(key) - 1)]) for j in (-1, 0, 1, 2))
        # 点の間の長さに合わせた Catmull-Rom（はみ出さないよう、傾きを短い方の区間に合わせる）
        l1 = (p2 - p1).length
        t1 = (p2 - p0) / max((p2 - p0).length, 1e-9) * min(l1, 1.2 * (p1 - p0).length if i else l1)
        t2 = (p3 - p1) / max((p3 - p1).length, 1e-9) * min(l1, 1.2 * (p3 - p2).length if i < len(key) - 2 else l1)
        for k in range(8):
            u = k / 8
            P.append(p1 * (2 * u**3 - 3 * u**2 + 1) + t1 * (u**3 - 2 * u**2 + u) + p2 * (3 * u**2 - 2 * u**3) + t2 * (u**3 - u**2))
    P.append(Vector(key[-1]))
    rnd = random.Random(seed)
    ph = [(rnd.uniform(0, 6.28), rnd.uniform(0, 6.28), k, 0.006 / k) for k in (2, 3, 5)]
    v, f = [], []
    for p in P[1:-1]:
        for k in range(seg):
            a = 2 * math.pi * k / seg
            w = min(p.y / 0.07, 1.0)
            r = max(p.x, 0.0) * (1 + w * sum(q * math.cos(n * a + b + c * w) for b, c, n, q in ph))
            v.append((r * math.cos(a), r * math.sin(a), p.y + 0.0012 * w * w * math.cos(2 * a + ph[0][1])))
    n = len(P) - 2
    f = [(i * seg + k, i * seg + (k + 1) % seg, (i + 1) * seg + (k + 1) % seg, (i + 1) * seg + k) for i in range(n - 1) for k in range(seg)]
    v += [(0, 0, P[0].y), (0, 0, P[-1].y)]
    f += [(n * seg, (k + 1) % seg, k) for k in range(seg)] + [(n * seg + 1, (n - 1) * seg + k, (n - 1) * seg + (k + 1) % seg) for k in range(seg)]
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    me.materials.append(mat)
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    o = bpy.data.objects.new(name, me)
    o.location = loc
    sc.collection.objects.link(o)
    return o


blendrt(sc, use_spectral=True)
JIKI, TOKI, KURO = (0.74, 0.72, 0.68), (0.55, 0.43, 0.31), (0.10, 0.075, 0.06)      # 磁器の白い土・陶器の土・鉄の多い黒い土
FOOT = dict(yu_use_foot=True, yu_foot=0.012)
Y = [
    ("Seiji", JIKI, dict(yu_thick=1.1, yu_metal=0, yu_dense=0.28, yu_yellow=0.15, yu_scatter=1.2, yu_crack=0.011, yu_stain=0.8, yu_mura=0.03)),
    ("Ame", TOKI, dict(yu_thick=0.5, yu_metal=0, yu_dense=0.2, yu_yellow=4.0, yu_scatter=0.15, yu_mura=0.22, **FOOT)),
    ("Tenmoku", KURO, dict(yu_thick=0.8, yu_metal=0, yu_dense=1.2, yu_yellow=9.0, yu_scatter=0.4, yu_mura=0.4, yu_edge_min=0.1, yu_bead=1.5, yu_wave=0.003, **FOOT)),
    ("Oribe", TOKI, dict(yu_thick=0.6, yu_metal=1, yu_dense=3.0, yu_yellow=1.0, yu_scatter=0.2, yu_mura=0.25, yu_crack=0.006, yu_stain=0.5, yu_wave=0.003, **FOOT)),
    ("Ruri", JIKI, dict(yu_thick=0.5, yu_metal=2, yu_dense=4.0, yu_yellow=0.1, yu_scatter=0.2, yu_mura=0.1)),
    ("Shinsha", JIKI, dict(yu_thick=0.9, yu_metal=3, yu_dense=5.0, yu_yellow=0.1, yu_scatter=0.15, yu_mura=0.25, yu_edge_min=0.05)),
    ("Shino", (0.62, 0.33, 0.18), dict(yu_thick=1.6, yu_metal=0, yu_dense=0.0, yu_yellow=0.02, yu_scatter=5.0, yu_mura=0.22, yu_pit=0.7, yu_edge_min=0.08, yu_crack=0.008, yu_stain=0.5, yu_wave=0.004, **FOOT)),
    ("Kin", (0.30, 0.24, 0.19), dict(yu_thick=1.4, yu_metal=0, yu_dense=0.25, yu_yellow=0.15, yu_scatter=1.6, yu_fine=1.0, yu_mura=0.15, yu_edge_min=0.15, yu_bead=1.2, **FOOT)),
]
# 窯: base 0 石灰釉, 1 長石釉, 2 鈞窯の釉, 3 天目の釉, 4 灰釉。flame は正で一酸化炭素の %、負で余った酸素の %
K = [
    ("Sanka", JIKI, dict(yu_thick=1.1, kama_base=0, kama_fe=1.3, kama_flame=-5.0)),
    ("Chusei", JIKI, dict(yu_thick=1.1, kama_base=0, kama_fe=1.3, kama_flame=0.0)),
    ("Yowai", JIKI, dict(yu_thick=1.1, kama_base=0, kama_fe=1.3, kama_flame=0.3)),
    ("Kangen", JIKI, dict(yu_thick=1.1, kama_base=0, kama_fe=1.3, kama_flame=3.0)),
    ("Yohen", JIKI, dict(yu_thick=0.9, kama_base=0, kama_fe=0.4, kama_cu=0.5, kama_flame=0.7, kama_uneven=1.6, kama_dir=-1.2)),
    ("Tenmoku", KURO, dict(yu_thick=0.9, kama_base=3, kama_fe=7.0, kama_temp=1290.0, kama_hold=0.5, kama_flame=-2.0, yu_use_foot=True, yu_foot=0.0112, yu_wave=0.001)),
    ("KinHayai", (0.30, 0.24, 0.19), dict(yu_thick=1.4, kama_base=2, kama_fe=1.0, kama_flame=2.0, kama_temp=1270.0, kama_cool=400.0, yu_use_foot=True, yu_foot=0.0112)),
    ("KinOsoi", (0.30, 0.24, 0.19), dict(yu_thick=1.4, kama_base=2, kama_fe=1.0, kama_flame=2.0, kama_temp=1270.0, kama_cool=20.0, yu_use_foot=True, yu_foot=0.0112)),
]
if kama:
    Y = [(n, b, dict(use_kama=True, yu_mura=0.15, yu_stain=0.25, kama_body=6.2, **kw)) for n, b, kw in K]
YAKI = (0.42, 0.25, 0.15)      # 焼き締まった、鉄のある土
if tsubo:
    Y = []
    for i, t in enumerate((1160.0, 1200.0, 1250.0)):
        kw = dict(use_kama=True, yu_thick=0.0, yu_stain=0.1, kama_base=4, kama_fe=2.0, kama_temp=t, kama_hold=1.0, kama_flame=1.5, kama_uneven=1.0, kama_dir=-1.9, kama_ash=1.6)
        o = chawan(f"Tsubo{i}", (0.26 * (i - 1), 0.0, 0), yu(f"Tsubo{i}", YAKI, 0.08, **kw), seed=i + 3, seg=480, key=TSUBO)
# 天目形: すぼまった小さな高台から、すり鉢の形に開き、口の下で少しくびれる
TENMOKU = [(0.0, 0.005), (0.013, 0.005), (0.0160, 0.0040), (0.0170, 0.0), (0.0195, 0.0), (0.0202, 0.0010), (0.0205, 0.0085), (0.0240, 0.0115), (0.0370, 0.0270),
           (0.0500, 0.0455), (0.0572, 0.0580), (0.0588, 0.0630), (0.0590, 0.0665), (0.0608, 0.0700), (0.0604, 0.0712), (0.0590, 0.0705), (0.0570, 0.0670), (0.0562, 0.0625),
           (0.0480, 0.0480), (0.0350, 0.0300), (0.0200, 0.0165), (0.0090, 0.0118), (0.0, 0.0110)]
JIAN = (0.045, 0.030, 0.024)      # 鉄の多い、建窯の黒い土
if yuteki:
    Y = []
    Z = dict(use_kama=True, yu_thick=1.1, yu_mura=0.10, yu_stain=0.0, kama_base=3, kama_fe=8.0, kama_hold=0.5, kama_flame=-5.0, kama_body=6.0, yu_use_foot=True, yu_foot=0.0105, yu_wave=0.003)
    for i, (n, kw) in enumerate((("Yuteki", dict(kama_temp=1250.0, kama_cool=300.0, kama_spot=1.0, kama_spot_size=2.8, kama_film=38.0, kama_halo=0.15)),
                                 ("Nogime", dict(yu_thick=0.95, kama_temp=1300.0, kama_cool=30.0, kama_spot=1.2, kama_spot_size=1.1, kama_film=28.0, kama_halo=0.15)),
                                 ("Yohen", dict(yu_thick=1.2, kama_fe=9.0, kama_temp=1240.0, kama_cool=400.0, kama_spot=0.3, kama_spot_size=5.0, kama_film=50.0, kama_halo=5.0, kama_core=1.0)))):
        o = chawan(n, (0.145 * (i - 1), 0.0, 0), yu(n, JIAN, 0.05, **{**Z, **kw}), seed=i + 21, seg=96, key=TENMOKU)
for i, (name, base, kw) in enumerate(Y):
    o = chawan(name, (0.15 * (i % 4 - 1.5), 0.08 if i < 4 else -0.09, 0), yu(name, base, **kw), seed=i + 1)
    o.rotation_euler.z = i * 0.7
me = bpy.data.meshes.new("Dai")
me.from_pydata([(-2, -1, 0), (2, -1, 0), (2, 1.2, 0), (-2, 1.2, 0)], [], [(0, 1, 2, 3)])
m = bpy.data.materials.new("Dai")
m.use_nodes = True
m.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.16, 0.15, 0.14, 1)
m.node_tree.nodes["Principled BSDF"].inputs["Roughness"].default_value = 0.6
me.materials.append(m)
sc.collection.objects.link(bpy.data.objects.new("Dai", me))
w = bpy.data.worlds.new("World")
sc.world = w
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.25, 0.25, 0.25, 1)
l = bpy.data.lights.new("Shoji", "AREA")
l.shape, l.size, l.size_y, l.energy = "RECTANGLE", 0.9, 0.6, 16.0
o = bpy.data.objects.new("Shoji", l)
o.location = (-0.75, 0.15, 0.75)
o.rotation_euler = (-o.location).to_track_quat("-Z", "Y").to_euler()
sc.collection.objects.link(o)
c = bpy.data.cameras.new("Cam")
c.lens = 62
o = bpy.data.objects.new("Cam", c)
o.location = (0, -0.95, 0.62)
o.rotation_euler = (Vector((0, -0.012, 0.025)) - o.location).to_track_quat("-Z", "Y").to_euler()
sc.collection.objects.link(o)
if tsubo:
    o.location = (0, -1.35, 0.46)
    o.rotation_euler = (Vector((0, 0, 0.115)) - o.location).to_track_quat("-Z", "Y").to_euler()
if yuteki:
    # 中をのぞき込む高さから。小さな明るい灯を足して、シワの光彩を出す
    c.lens = 70
    o.location = (0, -0.66, 0.60)
    o.rotation_euler = (Vector((0, -0.004, 0.030)) - o.location).to_track_quat("-Z", "Y").to_euler()
    l = bpy.data.lights.new("Akari", "AREA")
    l.shape, l.size, l.energy = "DISK", 0.03, 2.5
    q = bpy.data.objects.new("Akari", l)
    q.location = (0.10, 0.55, 0.70)
    q.rotation_euler = (-q.location).to_track_quat("-Z", "Y").to_euler()
    sc.collection.objects.link(q)
sc.camera = o
bpy.ops.wm.save_as_mainfile(filepath=args[0] if args else os.path.join(here, "yu.blend"))
