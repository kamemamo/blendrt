# 段階 47（釉薬）の検証用シーン。同じ形の茶碗 8 つに、違う釉を掛ける
# 奥: 青磁・飴釉・天目・織部 / 手前: 瑠璃・辰砂・志野・鈞窯
# 使い方: Blender --background --factory-startup --python scenes/make_yu_scene.py [-- 出力.blend]（既定: yu.blend）
import bpy, math, os, random, sys
from mathutils import Vector

here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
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


def chawan(name, loc, mat, seed=1, seg=160):
    """茶碗（径 12 cm、高さ 7 cm）。輪郭（半径, 高さ）を回して作る。高台の裏から、外側、口、内側の底へ"""
    key = [(0.0, 0.005), (0.018, 0.005), (0.0215, 0.0042), (0.0225, 0.0), (0.0262, 0.0), (0.0272, 0.0012), (0.0278, 0.0085), (0.034, 0.0115), (0.047, 0.0205),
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
            w = p.y / 0.07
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
sc.camera = o
bpy.ops.wm.save_as_mainfile(filepath=args[0] if args else os.path.join(here, "yu.blend"))
