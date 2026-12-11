# 段階 49（織物）の見本のシーン。10 種類の絹の布を、筒に掛けて手前へ流す
# 奥: 繻子（無地）・緞子（七宝）・金襴（亀甲）・銀襴（青海波）・紬 / 手前: 錦（麻の葉）・緞子（立涌）・金襴（桐）・綾（市松）・玉虫
# 使い方: Blender --background --factory-startup --python scenes/make_ori_scene.py [-- 出力.blend [close | mura]]（既定: ori.blend）
#   close  緞子と金襴に寄って、糸が見えるところまで近づく
#   mura   織り機のむらの比較。左から、むらなし・0.5（既定）・1.5 の繻子と、紬
import bpy, math, os, sys
from mathutils import Vector

here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
close, mura = "close" in args, "mura" in args
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.cycles.samples = 512
sc.render.resolution_x, sc.render.resolution_y = 1280, 720

SHUSU5, SHUSU8, AYA, HIRA = 0, 1, 2, 3
SAME, IRO, KIN, GIN = 1, 2, 3, 4
ICHIMATSU, SHIPPO, SEIGAIHA, TATEWAKU, ASANOHA, KIKKO, KIRI = range(1, 8)


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def ori(name, base, rough=0.35, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*base, 1)
    b.inputs["Roughness"].default_value = rough
    b.inputs["IOR"].default_value = 1.54
    blendrt(m, use_ori=True, ori_coord=1, ori_dir=1, ori_uv_scale=1.0, **kw)
    return m


def cloth(name, loc, mat, width=0.17, r=0.045, seed=0.0):
    """筒（半径 r、軸は x）に掛けた布。奥で垂れ、筒の上を越え、手前へ流れて床に寝る。UV は布の上の長さ（m）"""
    zc = 0.075
    P = [Vector((0, r, 0.004))]
    P += [Vector((0, r, 0.004 + (zc - 0.004) * i / 8)) for i in range(1, 9)]
    P += [Vector((0, r * math.cos(a), zc + r * math.sin(a))) for a in [math.radians(5 * i) for i in range(1, 31)]]
    # 筒から離れて、なめらかに床へ降り、ゆるい波で前へ伸びる
    p0, d0 = P[-1], (P[-1] - P[-2]).normalized()
    y1 = -r - 0.085
    for i in range(1, 49):
        t = i / 48
        h00, h10, h01, h11 = 2 * t**3 - 3 * t**2 + 1, t**3 - 2 * t**2 + t, -2 * t**3 + 3 * t**2, t**3 - t**2
        P.append(p0 * h00 + d0 * 0.13 * h10 + Vector((0, y1, 0.002)) * h01 + Vector((0, -0.10, 0)) * h11)
    for i in range(1, 41):
        y = y1 - 0.085 * i / 40
        P.append(Vector((0, y, 0.002 + 0.006 * (0.5 - 0.5 * math.cos(2 * math.pi * i / 40)))))
    s = [0.0]
    for a, b in zip(P, P[1:]):
        s.append(s[-1] + (b - a).length)
    NX = 48
    v, f, uv = [], [], []
    for p, l in zip(P, s):
        for i in range(NX + 1):
            x = width * (i / NX - 0.5)
            # 幅の向きのゆるい波（床に寝た所ほど大きい）
            k = max(0.0, min(1.0, (l - 0.22) / 0.12))
            z = 0.0035 * k * (1 + math.sin(x * 55 + seed + 9 * l)) * (0.4 + 0.6 * abs(2 * i / NX - 1))
            v.append((loc[0] + x, loc[1] + p.y, loc[2] + p.z + z))
            uv.append((x, -l))
    for j in range(len(P) - 1):
        for i in range(NX):
            a = j * (NX + 1) + i
            f.append((a, a + NX + 1, a + NX + 2, a + 1))
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    lay = me.uv_layers.new(name="UV")
    for lp in me.loops:
        lay.data[lp.index].uv = uv[lp.vertex_index]
    me.materials.append(mat)
    me.shade_smooth()
    o = bpy.data.objects.new(name, me)
    sc.collection.objects.link(o)
    return o


def strip(x, mat):
    """幅 9.8 cm・長さ 20 cm の、ゆるく反った布（mura 用）"""
    n = 40
    v = [(x + (i - 0.5) * 0.098, (j / n - 0.5) * 0.2, 0.02 * math.cos((j / n - 0.5) * 3.0)) for j in range(n + 1) for i in (0, 1)]
    me = bpy.data.meshes.new(mat.name)
    me.from_pydata(v, [], [(2 * j, 2 * j + 1, 2 * j + 3, 2 * j + 2) for j in range(n)])
    lay = me.uv_layers.new(name="UV")
    for lp in me.loops:
        lay.data[lp.index].uv = v[lp.vertex_index][:2]
    me.materials.append(mat)
    me.shade_smooth()
    sc.collection.objects.link(bpy.data.objects.new(mat.name, me))


def plain(name, col, rough):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*col, 1)
    b.inputs["Roughness"].default_value = rough
    return m


def rod(loc, r, l, mat):
    bpy.ops.mesh.primitive_cylinder_add(vertices=64, radius=r, depth=l, location=loc, rotation=(0, math.pi / 2, 0))
    o = bpy.context.object
    o.data.materials.append(mat)
    o.data.set_sharp_from_angle(angle=0.6)
    return o


FINE = dict(ori_warp=0.0001, ori_weft=0.0002, ori_round=0.35)
BRO = dict(ori_warp=0.00013, ori_weft=0.0003)
MATS = [
    ori("ShusuAka", (0.36, 0.022, 0.018), ori_weave=SHUSU8, **FINE),
    ori("DonsuShippo", (0.52, 0.40, 0.22), ori_weave=SHUSU8, ori_thread=SAME, ori_pattern=SHIPPO, ori_size=0.034, **FINE),
    ori("KinranKikko", (0.014, 0.018, 0.055), ori_weave=SHUSU5, ori_thread=KIN, ori_pattern=KIKKO, ori_size=0.032, ori_line=0.07, **BRO),
    ori("GinranSeigaiha", (0.020, 0.075, 0.11), ori_weave=SHUSU5, ori_thread=GIN, ori_pattern=SEIGAIHA, ori_size=0.034, ori_line=0.11, **BRO),
    ori("Tsumugi", (0.035, 0.075, 0.16), ori_weave=HIRA, ori_warp=0.00022, ori_weft=0.00028, ori_bend=0.4363, ori_round=0.6109, ori_lustre=0.7, ori_spread=0.5236, ori_hata=1.0, ori_fushi=2.0),
    ori("NishikiAsanoha", (0.10, 0.018, 0.045), ori_weave=AYA, ori_thread=IRO, ori_color=(0.72, 0.50, 0.17), ori_pattern=ASANOHA, ori_size=0.036, ori_line=0.07, **BRO),
    ori("DonsuTatewaku", (0.075, 0.15, 0.095), ori_weave=SHUSU8, ori_thread=SAME, ori_pattern=TATEWAKU, ori_size=0.036, ori_line=0.16, **FINE),
    ori("KinranKiri", (0.17, 0.010, 0.016), ori_weave=SHUSU5, ori_thread=KIN, ori_pattern=KIRI, ori_size=0.044, **BRO),
    ori("AyaIchimatsu", (0.33, 0.35, 0.16), ori_weave=AYA, ori_thread=SAME, ori_pattern=ICHIMATSU, ori_size=0.02, ori_hata=1.0, ori_warp=0.00015, ori_weft=0.00022),
    ori("Tamamushi", (0.01, 0.14, 0.34), ori_weave=HIRA, ori_warp=0.00016, ori_weft=0.00016, ori_bend=0.4363, ori_weft_same=False, ori_weft_color=(0.55, 0.03, 0.05)),
]
if mura:
    TSUMUGI = dict(ori_weave=HIRA, ori_warp=0.00022, ori_weft=0.00028, ori_bend=0.4363, ori_round=0.6109, ori_lustre=0.7, ori_spread=0.5236)
    AKA = (0.36, 0.03, 0.03)
    for k, m in enumerate((ori("Nashi", AKA, ori_weave=SHUSU8, ori_yure=0.0, ori_hata=0.0, **FINE), ori("Hata05", AKA, ori_weave=SHUSU8, ori_hata=0.5, **FINE),
                           ori("Hata15", AKA, ori_weave=SHUSU8, ori_hata=1.5, **FINE), ori("Tsumugi2", (0.05, 0.10, 0.22), ori_hata=1.0, ori_fushi=2.0, **TSUMUGI))):
        strip((k - 1.5) * 0.102, m)
else:
    bar = plain("Bar", (0.20, 0.11, 0.06), 0.4)
    for k, m in enumerate(MATS):
        x, y = (k % 5 - 2) * 0.185, 0.20 if k < 5 else -0.11
        z = 0.13 if k < 5 else 0.0
        cloth(m.name, (x, y, z), m, 0.155, seed=1.7 * k)
    for y, z in ((0.20, 0.13), (-0.11, 0.0)):
        rod((0, y, z + 0.075), 0.0435, 0.96, bar)

    floor = plain("Floor", (0.17, 0.15, 0.13), 0.5)
    me = bpy.data.meshes.new("Floor")
    # 手前の床と、奥の段（高さ 13 cm）と、後ろの壁
    me.from_pydata([(-3, -3, 0), (3, -3, 0), (3, -0.045, 0), (-3, -0.045, 0), (3, -0.045, 0.13), (-3, -0.045, 0.13), (3, 1.2, 0.13), (-3, 1.2, 0.13), (3, 1.2, 2.5), (-3, 1.2, 2.5)],
                   [], [(0, 1, 2, 3), (3, 2, 4, 5), (5, 4, 6, 7), (7, 6, 8, 9)])
    me.materials.append(floor)
    sc.collection.objects.link(bpy.data.objects.new("Floor", me))


def area(name, loc, target, size, power, col):
    ld = bpy.data.lights.new(name, "AREA")
    ld.shape = "RECTANGLE"
    ld.size, ld.size_y = size
    ld.energy = power
    ld.color = col
    o = bpy.data.objects.new(name, ld)
    o.location = loc
    o.rotation_euler = (Vector(target) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()
    sc.collection.objects.link(o)


if mura:
    area("Window", (0.1, 1.0, 0.9), (0, 0, 0), (0.5, 0.5), 14, (1, 1, 1))
else:
    area("Window", (-1.1, 0.9, 1.1), (0, 0, 0.05), (0.7, 0.9), 34, (1.0, 0.95, 0.87))
    area("Fill", (0.9, -1.3, 1.3), (0, 0, 0.05), (0.5, 1.2), 9, (0.88, 0.94, 1.0))
w = bpy.data.worlds.new("W")
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.9, 0.95, 1.0, 1)
w.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.10
sc.world = w

cam = bpy.data.cameras.new("Camera")
co = bpy.data.objects.new("Camera", cam)
sc.collection.objects.link(co)
if mura:
    sc.render.resolution_y = 640
    co.location = (0, -0.6, 0.72)
    tgt = Vector((0, 0, 0.01))
    cam.lens = 85
elif close:
    co.location = (-0.055, -0.20, 0.42)
    tgt = Vector((-0.085, 0.135, 0.225))
    cam.lens = 90
else:
    co.location = (0.0, -1.32, 0.98)
    tgt = Vector((0, -0.045, 0.085))
    cam.lens = 50
co.rotation_euler = (tgt - co.location).to_track_quat("-Z", "Y").to_euler()
sc.camera = co
sc.view_settings.view_transform = "AgX"
blendrt(sc, use_spectral=True)
out = next((a for a in args if a.endswith(".blend")), os.path.join(here, "ori.blend"))
bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(out), compress=True)
