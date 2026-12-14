"""光柱（段階 74）の検証用シーン。

使い方:
  Blender --background --factory-startup --python scenes/make_kouchu_scene.py -- out.blend [check|check_emit|check_kira|yuki]
      [cover=割合 patch=大きさ] [kira=量 kira_size=mm kira_range=m] [nopillar] [multi] [halo] [noext]

check: 地面のない暗い所で、200 m 先の高さ 5 m の点光源（放射強度 1000 W/sr）を、高さ 2 m から少し見上げる。
       板の層は 0〜100 m。描いた画素を、tools/kouchu_check.py の数値積分と比べる（RGB で描く）。
check_emit: check の点光源を、カメラに向いた 0.2 m 角の光る板（放射輝度 25000。カメラの向きの放射強度が 1000 × cos）に
       替えたもの。tools/kouchu_check.py の emit で、積分に向きの cos を掛けて比べる（発光面から板で返る光 kouchu_emit の検証）。
check_kira: check の点光源を 12 m 先の高さ 3 m に寄せ、光柱を消して、細氷のきらめき（段階 76）だけを描く（量 300/km、径 0.1 mm。数が多いほど平均を比べやすい）。
       tools/kira_check.py で、画像の帯ごとの和を、きらめきの平均 β·R·E/(8π) の数値積分と比べる。
       multi を付けると、大きさと距離の違う点光源を 3 つ足す（灯を選ぶ表の確かめ）。halo を付けると、ハロのきらめき（段階 78）も描く。
yuki:  雪の野原に、下を照らす街灯（スポットと光る灯の頭）と、裸の電球を立て、少し離れて見る（スペクトルで描く）。
"""
import math
import sys

import bpy

argv = sys.argv[sys.argv.index("--") + 1:]
out = argv[0]
mode = argv[1] if len(argv) > 1 else "check"
# cover=0.3 patch=5 のように書くと、結晶のむら（段階 75）を付ける
opts = dict(a.split("=", 1) for a in argv[2:] if "=" in a)
nopillar = "nopillar" in argv[2:]

bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.view_settings.view_transform = "Standard"


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


w = bpy.data.worlds.new("Yoru")
sc.world = w
w.color = (0.0, 0.0, 0.0)
if w.node_tree:
    w.node_tree.nodes["Background"].inputs["Color"].default_value = (0, 0, 0, 1)
blendrt(w, use_kouchu=True, kouchu_density=0.3, kouchu_tilt=1.0, kouchu_bottom=0.0, kouchu_top=100.0, kouchu_range=3000.0)
if "cover" in opts:
    blendrt(w, kouchu_cover=float(opts["cover"]), kouchu_patch=float(opts.get("patch", 150.0)))
# kira=3 kira_size=0.3 kira_range=30 のように書くと、細氷のきらめき（段階 76）を足す
if "kira" in opts:
    blendrt(w, kouchu_kira=float(opts["kira"]), kouchu_kira_size=float(opts.get("kira_size", 0.3)),
            kouchu_kira_range=float(opts.get("kira_range", 30.0)))

cam = bpy.data.objects.new("Camera", bpy.data.cameras.new("Camera"))
sc.collection.objects.link(cam)
sc.camera = cam

if mode == "check_kira":
    blendrt(w, kouchu_density=0.0, kouchu_kira=300.0, kouchu_kira_size=0.1, kouchu_kira_range=30.0)
    # halo: ハロのきらめき（段階 78）も描く（tools/kira_check.py の halo=）
    if "halo" in argv[2:]:
        blendrt(w, kouchu_halo=True)
if mode in ("check", "check_emit", "check_kira"):
    sc.render.resolution_x, sc.render.resolution_y = 64, 256
    cam.location = (0.0, 0.0, 2.0)
    cam.rotation_euler = (math.radians(105.0), 0.0, 0.0)
    cam.data.sensor_fit = "VERTICAL"
    cam.data.sensor_height = 24.0
    cam.data.lens = 30.0
    if mode in ("check", "check_kira"):
        l = bpy.data.lights.new("Kyu", "POINT")
        l.energy = 4.0 * math.pi * 1000.0
        l.shadow_soft_size = 0.0
        o = bpy.data.objects.new("Kyu", l)
        o.location = (0.0, 12.0, 3.0) if mode == "check_kira" else (0.0, 200.0, 5.0)
        sc.collection.objects.link(o)
        # multi: 大きさと距離の違う灯を足す（灯を選ぶ表 kira_table の確かめ。tools/kira_check.py の multi と同じ並び）
        if mode == "check_kira" and "multi" in argv[2:]:
            for i, (x, y, z, I, r) in enumerate([(4.0, 25.0, 4.0, 500.0, 0.3), (-3.0, 60.0, 2.0, 2000.0, 0.5), (-2.0, 8.0, 1.0, 200.0, 0.1)]):
                l = bpy.data.lights.new(f"Kyu{i}", "POINT")
                l.energy = 4.0 * math.pi * I
                l.shadow_soft_size = r
                o = bpy.data.objects.new(f"Kyu{i}", l)
                o.location = (x, y, z)
                sc.collection.objects.link(o)
    else:
        # 光る板（両面が光る。法線は −y でカメラの側）
        bpy.ops.mesh.primitive_plane_add(size=0.2, location=(0.0, 200.0, 5.0), rotation=(math.radians(90.0), 0.0, 0.0))
        hm = bpy.data.materials.new("Hikari")
        hb = hm.node_tree.nodes["Principled BSDF"]
        hb.inputs["Base Color"].default_value = (0, 0, 0, 1)
        hb.inputs["Emission Color"].default_value = (1, 1, 1, 1)
        hb.inputs["Emission Strength"].default_value = 25000.0
        bpy.context.object.data.materials.append(hm)
    # 三角形が 1 つは要るので、カメラの後ろに黒い小さな板を置く（層の外）
    bpy.ops.mesh.primitive_plane_add(size=0.1, location=(0.0, -50.0, 500.0))
    kuro = bpy.data.materials.new("Kuro")
    kuro.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0, 0, 0, 1)
    bpy.context.object.data.materials.append(kuro)
else:
    blendrt(sc, use_spectral=True)
    blendrt(w, kouchu_density=0.0 if nopillar else 10.0, kouchu_tilt=0.5)
    sc.render.resolution_x, sc.render.resolution_y = 960, 540
    w.color = (0.0003, 0.0004, 0.0006)
    if w.node_tree:
        w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.0003, 0.0004, 0.0006, 1)
    m = bpy.data.materials.new("Yuki")
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (0.85, 0.87, 0.9, 1)
    b.inputs["Roughness"].default_value = 0.6
    bpy.ops.mesh.primitive_plane_add(size=2000.0, location=(0, 0, 0))
    bpy.context.object.data.materials.append(m)
    pole = bpy.data.materials.new("Hashira")
    pole.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.3, 0.3, 0.3, 1)
    head = bpy.data.materials.new("Tou")
    hb = head.node_tree.nodes["Principled BSDF"]
    hb.inputs["Emission Color"].default_value = (1, 1, 1, 1)
    hb.inputs["Emission Strength"].default_value = 20000.0 / 683.0
    blendrt(head, akari=2)
    # 下を照らす街灯（高圧ナトリウム灯）を 3 本
    for i, (x, y) in enumerate([(-12.0, 80.0), (0.0, 110.0), (14.0, 140.0)]):
        bpy.ops.mesh.primitive_cylinder_add(radius=0.08, depth=10.0, location=(x, y, 5.0))
        bpy.context.object.data.materials.append(pole)
        bpy.ops.mesh.primitive_cube_add(size=1.0, location=(x, y, 10.0), scale=(0.5, 0.25, 0.04))
        bpy.context.object.data.materials.append(head)
        l = bpy.data.lights.new(f"Gaito{i}", "SPOT")
        l.energy, l.spot_size, l.spot_blend, l.shadow_soft_size = 4.0 * math.pi * 2500.0 / 683.0 * 3.0, math.radians(150.0), 0.4, 0.1
        blendrt(l, akari=2)
        o = bpy.data.objects.new(f"Gaito{i}", l)
        o.location = (x, y, 9.95)
        sc.collection.objects.link(o)
    # 裸の電球（白色 LED）。上にも光が出る
    l = bpy.data.lights.new("Denkyu", "POINT")
    l.energy, l.shadow_soft_size = 4.0 * math.pi * 800.0 / 683.0 * 3.0, 0.05
    blendrt(l, akari=4)
    o = bpy.data.objects.new("Denkyu", l)
    o.location = (30.0, 120.0, 4.0)
    sc.collection.objects.link(o)
    sc.view_settings.view_transform = "AgX"
    sc.view_settings.exposure = 5.0
    cam.location = (0.0, 0.0, 1.6)
    cam.rotation_euler = (math.radians(98.0), 0.0, 0.0)
    cam.data.lens = 28.0
    blendrt(cam.data)

# noext: 結晶で弱まる光（段階 79）を使わない（tools/kouchu_check.py・kira_check.py の ext を付けずに比べる）
if "noext" in argv[2:]:
    blendrt(w, kouchu_ext=False)
bpy.ops.wm.save_as_mainfile(filepath=out)
