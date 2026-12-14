# 段階 72: 北海道の雪の夜の踏切。石狩平野の町はずれで、道の脇に立って、踏切越しに町の灯を見る
# 場所と線路の向きは岩見沢と美唄のあいだのあたりを元にしたが、建物はどれも作ったもの（特定の家や店は写さない）
#   東西の道（雪の壁にはさまれた圧雪の道。轍が 2 本ずつ）が、南北に走る電化された複線の線路を踏切で渡り、
#   用水路を越えて国道（南北。ナトリウム灯が並ぶ）に突き当たる。その向こうが町（三角屋根と平らな屋根の家、寺の大屋根、店）
#   座標: x が東、y が北、z が上（m）。踏切の中心が原点。道の面の高さが 0
# 使い方: Blender --background --factory-startup --python scenes/make_fumikiri_scene.py [-- 出力.blend [keiho] [rgb] [noyuki] [nokouchu] [nokuuki] [summer]]
#   keiho: 警報機の赤い灯をともす（列車が近づいたところ。片方だけ光った瞬間）
#   rgb: スペクトルでなく RGB で描く
#   noyuki: 屋根や柱に雪を積もらせない（作るのが速い。形を見る用）
#   nokouchu: 光柱（段階 74。地面の近くに浮かぶ板の形の氷の結晶）と、細氷のきらめき（段階 76）を置かない
#   nokuuki: 空気（段階 77）を置かない
#   summer: 空気を夏の湿った夜のものにし、光柱ときらめきを消す（空気の比べ用。雪は残る）
# 既定の出力は out/fumikiri.blend（大きいので git に入れない）
import bpy, math, os, sys, random, importlib.util
from mathutils import Vector, Matrix, noise

here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
keiho = "keiho" in args
use_yuki = "noyuki" not in args
use_rgb = "rgb" in args
use_kouchu = "nokouchu" not in args
use_kuuki = "nokuuki" not in args
summer = "summer" in args
args = [a for a in args if a not in ("keiho", "rgb", "noyuki", "nokouchu", "nokuuki", "summer")]
out_path = args[0] if args else os.path.join(here, "../out/fumikiri.blend")

spec = importlib.util.spec_from_file_location("yuki", os.path.join(here, "../addon/blendrt/yuki.py"))
Y = importlib.util.module_from_spec(spec)
spec.loader.exec_module(Y)

bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x = 1280
sc.render.resolution_y = 720
sc.cycles.samples = 1024
sc.cycles.max_bounces = 12
sc.cycles.diffuse_bounces = 8
sc.cycles.sample_clamp_indirect = 0.0
sc.view_settings.view_transform = "AgX"
rng = random.Random(72)

# シーンの値の 1 は輝度 683 cd/m²（照度なら 683 lx）。光源は実際の明るさ（cd・cd/m²）から置く
LM = 683.0


def blendrt(idb, **kw):
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def principled(name, color, rough, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    for k, v in kw.items():
        b.inputs[k].default_value = v
    m.diffuse_color = (*color, 1)
    return m


def glowing(name, color, luminance, base=(0.02, 0.02, 0.02), rough=0.08, akari=0):
    """光る面（窓・灯・看板）。luminance は面の輝度（cd/m²）。base と rough は手前のガラスの照り返し。
    akari は灯の種類（段階 73。1〜7。0 なら color の色）。灯の種類を入れると色は灯で決まり、発光の色は白にする
    （明るさは color のときと同じ: luminance × color の輝度）"""
    m = principled(name, base, rough)
    b = m.node_tree.nodes["Principled BSDF"]
    if akari:
        luminance *= 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2]
        color = (1.0, 1.0, 1.0)
    b.inputs["Emission Color"].default_value = (*color, 1)
    b.inputs["Emission Strength"].default_value = luminance / LM
    if akari:
        blendrt(m, akari=akari)
    return m


def mesh(name, verts, faces, mat, loc=(0, 0, 0), smooth=False):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    me.validate()
    if mat:
        me.materials.append(mat)
    if smooth:
        me.shade_smooth()
    o = bpy.data.objects.new(name, me)
    o.location = loc
    sc.collection.objects.link(o)
    return o


def box(name, x0, x1, y0, y1, z0, z1, mat):
    v = [(x, y, z) for z in (z0, z1) for y in (y0, y1) for x in (x0, x1)]
    f = [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)]
    return mesh(name, v, f, mat)


def obox(name, c, d, w, h, z0, mat):
    """向きのある直方体: 中心 c（x, y）、長さの向き d（単位ベクトル。長さ d の長さ）、幅 w、高さ h"""
    L = Vector((d[0], d[1], 0))
    n = L.length
    u = L / n
    p = Vector((-u.y, u.x, 0)) * (w / 2)
    cc = Vector((c[0], c[1], 0))
    v = []
    for z in (z0, z0 + h):
        for t in (-1, 1):
            for s in (-1, 1):
                q = cc + u * (n / 2) * s + p * t
                v.append((q.x, q.y, z))
    f = [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)]
    return mesh(name, v, f, mat)


def cyl(name, a, b, r, mat, n=10, smooth=True):
    """a から b への円柱"""
    a, b = Vector(a), Vector(b)
    d = b - a
    q = d.to_track_quat("Z", "Y")
    v = []
    for e in (0.0, d.length):
        for k in range(n):
            t = 2 * math.pi * k / n
            v.append(tuple(a + q @ Vector((r * math.cos(t), r * math.sin(t), e))))
    f = [(k, (k + 1) % n, n + (k + 1) % n, n + k) for k in range(n)] + [tuple(range(n - 1, -1, -1)), tuple(range(n, 2 * n))]
    o = mesh(name, v, f, mat)
    if smooth:
        for p in o.data.polygons[:n]:
            p.use_smooth = True
    return o


def wire(name, a, b, r, sag, mat, n=24):
    """a から b へ垂れた電線（放物線）。細いので 4 角の管にする"""
    a, b = Vector(a), Vector(b)
    pts = [a.lerp(b, i / n) - Vector((0, 0, sag * 4 * (i / n) * (1 - i / n))) for i in range(n + 1)]
    v, f = [], []
    for i, p in enumerate(pts):
        t = (pts[min(i + 1, n)] - pts[max(i - 1, 0)]).normalized()
        s = t.cross(Vector((0, 0, 1))).normalized()
        u = s.cross(t)
        for k in range(4):
            ang = math.pi / 2 * k
            v.append(tuple(p + (s * math.cos(ang) + u * math.sin(ang)) * r))
    for i in range(n):
        for k in range(4):
            f.append((i * 4 + k, (i + 1) * 4 + k, (i + 1) * 4 + (k + 1) % 4, i * 4 + (k + 1) % 4))
    return mesh(name, v, f, mat, smooth=True)


def smooth01(x, a, b):
    t = min(1.0, max(0.0, (x - a) / (b - a)))
    return t * t * (3 - 2 * t)


# 灯の種類（段階 73。akari.rs の番号）
NA_TEI, NA_KOU, SUIGIN, LED40, LED27, LED50, SANHA = 1, 2, 3, 4, 5, 6, 7


def light(name, kind, loc, power, temp, target=None, size=0.1, spot=None, color=(1, 1, 1), akari=0):
    """akari は灯の種類（1〜7）。入れると色と色温度の代わりに、その灯のスペクトルで光る"""
    l = bpy.data.lights.new(name, kind)
    l.energy, l.color = power, color
    if akari:
        l.color = (1, 1, 1)
        blendrt(l, akari=akari)
    elif temp:
        l.use_temperature, l.temperature = True, temp
    if kind in ("POINT", "SPOT"):
        l.shadow_soft_size = size
    if kind == "SPOT":
        l.spot_size, l.spot_blend = spot
    if kind == "AREA":
        l.shape, l.size = "DISK", size
    o = bpy.data.objects.new(name, l)
    o.location = loc
    if target is not None:
        o.rotation_euler = (Vector(target) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()
    sc.collection.objects.link(o)
    return o


def cd(intensity):
    """光度（cd）を点光源と円錐の光源のワット数にする"""
    return 4 * math.pi * intensity / LM


# ---------------------------------------------------------------------------
# マテリアル
# ---------------------------------------------------------------------------
# 雪: 畑の新雪、道の圧雪（車に踏まれて締まり、排気の煤が混じる）、除雪で寄せた雪の壁
M_YUKI = Y.yuki_material("Yuki", yuki_depth=0.6, yuki_density=110.0, yuki_grain=0.2, yuki_rough=math.radians(6.0), yuki_glint=0.9)
M_ASSHU = Y.yuki_material("Asshu", yuki_depth=0.3, yuki_density=520.0, yuki_grain=1.2, yuki_soot=3500.0, yuki_rough=math.radians(4.0), yuki_glint=1.5)
# 轍の底の氷（車輪に磨かれた、つるつるの氷。街灯を映す）
M_KORI = principled("Kori", (0.16, 0.165, 0.17), 0.12)
# 轍のまわりの、タイヤの泥と排気で汚れた圧雪
M_DOROS = [Y.yuki_material(f"Doro{k}", yuki_depth=0.3, yuki_density=560.0, yuki_grain=1.5, yuki_soot=s, yuki_rough=math.radians(3.0), yuki_glint=1.8)
           for k, s in enumerate((4000.0, 4600.0, 5400.0))]


def asshu_bump(m, tread=False):
    """圧雪の面の細かい凹凸をバンプで付ける（形のメッシュでは細かすぎる、1 cm より小さいもの）。
    踏み固められた粒の塊（ボロノイ、2〜3 cm）と、ゆるい雪のむら。tread なら、タイヤの溝の跡（道の向き x に 3 cm おきの、
    斜めにゆがんだ横の筋）を足す"""
    nt = m.node_tree
    b = next(n for n in nt.nodes if n.type == "BSDF_PRINCIPLED")
    tc = nt.nodes.new("ShaderNodeTexCoord")
    vo = nt.nodes.new("ShaderNodeTexVoronoi")
    vo.inputs["Scale"].default_value = 45.0
    vo.inputs["Randomness"].default_value = 1.0
    nt.links.new(tc.outputs["Object"], vo.inputs["Vector"])
    no = nt.nodes.new("ShaderNodeTexNoise")
    no.inputs["Scale"].default_value = 6.0
    no.inputs["Detail"].default_value = 8.0
    no.inputs["Roughness"].default_value = 0.6
    nt.links.new(tc.outputs["Object"], no.inputs["Vector"])
    mx = nt.nodes.new("ShaderNodeMath")
    mx.operation = "MULTIPLY_ADD"
    nt.links.new(vo.outputs["Distance"], mx.inputs[0])
    mx.inputs[1].default_value = 0.5
    nt.links.new(no.outputs["Fac"], mx.inputs[2])
    h = mx.outputs[0]
    if tread:
        wv = nt.nodes.new("ShaderNodeTexWave")
        wv.wave_type = "BANDS"
        wv.bands_direction = "X"
        wv.wave_profile = "SIN"
        wv.inputs["Scale"].default_value = 10.5
        wv.inputs["Distortion"].default_value = 2.0
        wv.inputs["Detail"].default_value = 1.0
        nt.links.new(tc.outputs["Object"], wv.inputs["Vector"])
        ad = nt.nodes.new("ShaderNodeMath")
        ad.operation = "MULTIPLY_ADD"
        nt.links.new(wv.outputs["Fac"], ad.inputs[0])
        ad.inputs[1].default_value = 0.12
        nt.links.new(h, ad.inputs[2])
        h = ad.outputs[0]
    bu = nt.nodes.new("ShaderNodeBump")
    bu.inputs["Strength"].default_value = 0.6
    bu.inputs["Distance"].default_value = 0.012
    nt.links.new(h, bu.inputs["Height"])
    nt.links.new(bu.outputs["Normal"], b.inputs["Normal"])


asshu_bump(M_ASSHU)
for _m in M_DOROS:
    asshu_bump(_m, tread=True)
    # 車輪に磨かれて、ところどころ薄い氷の膜（つるつる路面）になる。雪のマテリアルのコートは氷の膜で、重みは凍った所の
    # 割合（段階 72。屈折率 1.31、ラフネス 0.12）
    _nt = _m.node_tree
    _b = next(n for n in _nt.nodes if n.type == "BSDF_PRINCIPLED")
    _b.inputs["Coat IOR"].default_value = 1.31
    _b.inputs["Coat Roughness"].default_value = 0.12
    _b.inputs["Coat Weight"].default_value = 0.4

M_KABE = Y.yuki_material("YukiKabe", yuki_depth=0.6, yuki_density=380.0, yuki_grain=0.8, yuki_soot=250.0, yuki_rough=math.radians(3.5), yuki_glint=1.6)
# 除雪車が道から寄せた雪は、降るたびに道の泥と排気のすすを薄く混ぜて重なる。削った面には、その層が灰色の筋になって見え、
# 足もとは、車がはね上げた泥まじりの雪でいちばん汚れる。煤の量は頂点の色（ベースカラー）で場所ごとに変える
_g = M_KABE.bl_system_properties_get(do_create=True)
_g["blendrt"] = {**_g["blendrt"].to_dict(), "yuki_soot_map": True}
_nt = M_KABE.node_tree
_vc = _nt.nodes.new("ShaderNodeVertexColor")
_vc.layer_name = "Kitanasa"
_nt.links.new(_vc.outputs["Color"], next(n for n in _nt.nodes if n.type == "BSDF_PRINCIPLED").inputs["Base Color"])
M_TSUMORU = Y.yuki_material("Tsumoru", yuki_depth=0.3, yuki_density=100.0, yuki_grain=0.2, yuki_rough=math.radians(5.0), yuki_glint=0.8)
M_RAIL_TOP = principled("RailTop", (0.62, 0.62, 0.64), 0.12, Metallic=1.0)
M_RAIL = principled("Rail", (0.16, 0.085, 0.05), 0.75)
M_CONC = principled("Concrete", (0.36, 0.36, 0.34), 0.85)
M_STEEL = principled("Steel", (0.30, 0.31, 0.31), 0.45, Metallic=0.8)
M_GALV = principled("Galv", (0.55, 0.56, 0.56), 0.35, Metallic=1.0)
M_WIRE = principled("Densen", (0.08, 0.07, 0.06), 0.4, Metallic=0.6)
M_CU = principled("Toroli", (0.20, 0.14, 0.10), 0.3, Metallic=1.0)
M_KURO = principled("Kuro", (0.025, 0.025, 0.025), 0.5)
M_KI = principled("Kiiro", (0.80, 0.55, 0.02), 0.45)
M_AKA = principled("Aka", (0.55, 0.03, 0.02), 0.45)
M_SHIRO = principled("Shiro", (0.75, 0.75, 0.73), 0.45)
M_LAMP_OFF = principled("TomoranaiRanpu", (0.12, 0.012, 0.01), 0.1)
M_LED = glowing("LedHead", (1.0, 0.95, 0.88), 40000.0, base=(0.6, 0.6, 0.6), rough=0.3, akari=LED50)
M_NA = glowing("NatriumHead", (1.0, 0.55, 0.16), 30000.0, base=(0.6, 0.6, 0.6), rough=0.3, akari=NA_KOU)
M_GLASS = principled("Mado", (0.012, 0.013, 0.015), 0.04)
M_TOSHI = principled("Toshi", (0.035, 0.03, 0.025), 0.8)
M_KAWA = principled("Kawa", (0.06, 0.045, 0.035), 0.9)
SIDING = [principled(f"Siding{i}", c, 0.6) for i, c in enumerate(((0.40, 0.34, 0.26), (0.22, 0.17, 0.13), (0.16, 0.22, 0.28), (0.45, 0.43, 0.39),
                                                                  (0.12, 0.11, 0.10), (0.33, 0.25, 0.18), (0.24, 0.28, 0.24), (0.42, 0.36, 0.30)))]
YANE = [principled(f"Yane{i}", c, 0.35, Metallic=0.3) for i, c in enumerate(((0.10, 0.07, 0.05), (0.06, 0.09, 0.14), (0.20, 0.05, 0.04), (0.08, 0.10, 0.07), (0.30, 0.30, 0.30)))]
# 窓の灯: カーテン越しの電球色、昼白色の LED、テレビの青い光。輝度はカーテン越しの部屋の灯の 25〜160 cd/m²
MADO_HI = [glowing("MadoDenkyu", (1.0, 0.60, 0.30), 110.0), glowing("MadoDenkyu2", (1.0, 0.70, 0.42), 60.0), glowing("MadoLed", (1.0, 0.88, 0.74), 90.0, akari=LED27),
           glowing("MadoTv", (0.55, 0.68, 1.0), 25.0), glowing("MadoAkari", (1.0, 0.52, 0.22), 160.0)]
M_KANBAN = glowing("Kanban", (0.95, 0.97, 1.0), 250.0, base=(0.5, 0.5, 0.5), rough=0.2, akari=SANHA)
M_KANBAN_IRO = glowing("KanbanIro", (0.10, 0.45, 1.0), 180.0, base=(0.3, 0.3, 0.3), rough=0.2)
M_JIHANKI = glowing("Jihanki", (0.92, 0.96, 1.0), 400.0, base=(0.5, 0.5, 0.5), rough=0.1, akari=SANHA)
M_MOMI = principled("Todomatsu", (0.018, 0.035, 0.022), 0.8)
M_MIKI = principled("Miki", (0.05, 0.04, 0.035), 0.9)
M_DENCHU = principled("Denchu", (0.42, 0.41, 0.39), 0.85)

if not use_rgb:
    blendrt(sc, use_spectral=True)

yuki_mono = []      # 雪を積もらせる物
yuki_saegiru = []   # 雪をさえぎるだけの物

# ---------------------------------------------------------------------------
# 地面: 一面の雪の畑（ゆるい吹きだまりと、用水路のくぼみ）
# ---------------------------------------------------------------------------
KANAL_X = 15.0      # 用水路（南北）
KOKUDO_X = 26.0     # 国道の中心（南北。幅 9 m）


def hatake(x, y):
    """畑の雪の面の高さ。道と線路のそばでは平らにする（道と線路の形が上に乗る）"""
    near = min(abs(y) - 3.5 if x < KOKUDO_X else 99.0, abs(x) - 5.0, abs(x - KOKUDO_X) - 5.0)
    a = smooth01(near, 2.0, 25.0)
    h = a * (0.08 * noise.noise(Vector((x * 0.03, y * 0.03, 1.0))) + 0.03 * noise.noise(Vector((x * 0.15, y * 0.4, 2.0))))
    # 用水路: 幅 5 m、深さ 1.4 m の雪に埋もれた溝。道の下は暗渠なので、道の近くでは埋める
    k = math.exp(-((x - KANAL_X) / 2.0) ** 2) * smooth01(abs(y), 6.0, 10.0)
    return h - 1.4 * k


def grid(name, x0, x1, y0, y1, nx, ny, h, mat):
    v = [(x0 + (x1 - x0) * i / nx, y0 + (y1 - y0) * j / ny, 0.0) for j in range(ny + 1) for i in range(nx + 1)]
    v = [(x, y, h(x, y)) for x, y, _ in v]
    f = [(j * (nx + 1) + i, j * (nx + 1) + i + 1, (j + 1) * (nx + 1) + i + 1, (j + 1) * (nx + 1) + i) for j in range(ny) for i in range(nx)]
    o = mesh(name, v, f, mat, smooth=True)
    return o


# 近く（踏切と用水路のまわり）は細かく、遠くは粗く。境目は平らな所に置く（hatake は境目でもなめらか）
grid("HatakeChikaku", -60.0, 60.0, -60.0, 60.0, 240, 240, hatake, M_YUKI)
for nm, x0, x1, y0, y1, nx, ny in (("HatakeKita", -1500.0, 1500.0, 60.0, 1500.0, 300, 144), ("HatakeMinami", -1500.0, 1500.0, -1500.0, -60.0, 300, 144),
                                   ("HatakeNishi", -1500.0, -60.0, -60.0, 60.0, 144, 12), ("HatakeHigashi", 60.0, 1500.0, -60.0, 60.0, 144, 12)):
    grid(nm, x0, x1, y0, y1, nx, ny, hatake, M_YUKI)

# ---------------------------------------------------------------------------
# 道: 圧雪の面（轍が 2 本ずつ）と、除雪で寄せた両側の雪の壁。踏切の前後で線路の高さまで上がる
# ---------------------------------------------------------------------------
RAIL_TOP = 0.62     # レールの頭の高さ（道床の雪の面は 0.55）


def michi_z(x):
    """東西の道の面の高さ: 踏切（|x| < 6）でレールの頭の高さ、そこから 18 m かけて下がる"""
    return (RAIL_TOP - 0.004) * (1.0 - smooth01(abs(x), 6.0, 24.0)) + 0.06 * smooth01(abs(x), 5.0, 8.0)


# タイヤの跡（段階 72 の 2）: 車線ごとに、何台もの車の左右の輪が少しずつずれて重なる。1 本ごとに幅・深さ・横のゆれが違う。
# 写真の雪道では、平たい帯ではなく、細い溝が何本も重なって、ところどころ交わる
_tr = random.Random(7)
TRACKS = []
for lane in (-1, 1):
    for car in range(8):
        off = _tr.gauss(0.0, 0.17)
        tw = _tr.uniform(1.40, 1.62)        # 輪距
        for wheel in (-1, 1):
            TRACKS.append((lane, off + wheel * tw / 2, _tr.uniform(0.15, 0.23), _tr.uniform(0.003, 0.010) * (1.7 if car < 3 else 1.0), _tr.uniform(0.0, 100.0)))


def track_c(s, half):
    """s での、タイヤの跡ごとの横の位置（車線の中で、ゆっくり左右にゆれる）"""
    return [lane * half / 2 + c + 0.13 * noise.noise(Vector((s * 0.025, ph, 0.0))) + 0.035 * noise.noise(Vector((s * 0.15, ph, 1.0))) for lane, c, w, d, ph in TRACKS]


def wadachi(y, s, half, cs):
    d = 0.0
    for (lane, c, w, dep, ph), cc in zip(TRACKS, cs):
        t = (y - cc) / (w / 2)
        if abs(t) < 2.0:
            # 平らな底と、押し出されて少し盛り上がった縁
            d -= dep * (math.exp(-t ** 6) - 0.3 * math.exp(-((abs(t) - 1.3) / 0.25) ** 2))
    # 車輪の通らない、車線の真ん中と道の真ん中・路肩は、踏まれていない雪が少し高い
    a = min(abs(abs(y) - half / 2), abs(y), half - abs(y))
    d += 0.012 * (1.0 - smooth01(a, 0.0, 0.5)) * (0.6 + 0.4 * noise.noise(Vector((s * 0.3, y, 5.0))))
    # 圧雪の細かいざらつきと、タイヤの溝の跡
    d += 0.003 * noise.noise(Vector((s * 3.0, y * 3.0, 3.0))) + 0.0012 * noise.noise(Vector((s * 14.0, y * 14.0, 4.0)))
    return d


# 足跡: 一人が、北の路肩寄りを踏切の方から歩いてきた跡（歩幅 0.68 m、左右に 0.11 m ずつ）。靴の形のくぼみで、縁は少し盛り上がる
ASHI = []
_ar = random.Random(11)
for i in range(70):
    sx = 10.0 - 0.68 * i + _ar.gauss(0.0, 0.03)
    ASHI.append((sx, 2.55 + 0.15 * math.sin(sx * 0.05) + (0.11 if i % 2 else -0.11) + _ar.gauss(0.0, 0.015), _ar.gauss(0.0, 0.12)))


def ashiato(s, y):
    d = 0.0
    for ax, ay, rot in ASHI:
        if abs(s - ax) > 0.25 or abs(y - ay) > 0.2:
            continue
        u, v = s - ax, y - ay
        u, v = u * math.cos(rot) + v * math.sin(rot), -u * math.sin(rot) + v * math.cos(rot)
        # 長さ 27 cm・幅 10 cm の靴底（かかとが少し細い）。路肩の、除雪の後に積もった柔らかい雪に、深さ 5 cm（つま先が深い）
        wv = 0.05 * (0.85 + 0.15 * (u / 0.135 + 1.0) / 2.0)
        t = max(abs(u) / 0.135, abs(v) / wv)
        dep = 0.05 * (0.8 + 0.2 * (-u / 0.135))
        d -= dep * (1.0 - smooth01(t, 0.8, 1.0)) - 0.012 * math.exp(-((t - 1.15) / 0.12) ** 2)
    return d


# 雪の壁の塊: 除雪車（ロータリーやグレーダー）が寄せた、締まった雪の塊（径 0.15〜0.8 m）が、壁の上と外の斜面に半ば埋まって
# 盛り上がる（上に積もった雪で角は丸い）。カメラの近く（s が -50〜20 m）だけ。1 m ごとの升に分けて、近くのものだけを見る
KABE_KATA = {}
_kr = random.Random(23)
for _side in (-1, 1):
    _s = -50.0
    while _s < 20.0:
        _s += _kr.expovariate(1.0 / 0.2)
        _r = _kr.uniform(0.05, 0.12) if _kr.random() < 0.5 else _kr.uniform(0.08, 0.28) * (1.4 if _kr.random() < 0.1 else 1.0)
        KABE_KATA.setdefault((_side, int(math.floor(_s))), []).append((_s, _kr.uniform(0.15, 2.4), _r, _kr.uniform(0.25, 0.45), _kr.uniform(0.7, 1.5)))


def kabe_kata(s, d, side):
    """塊の盛り上がり（m）。d は壁の足もとからの距離"""
    hb = 0.0
    for b in range(int(math.floor(s)) - 1, int(math.floor(s)) + 2):
        for bs, bd, r, hk, el in KABE_KATA.get((side, b), ()):
            q = ((s - bs) / (r * el)) ** 2 + ((d - bd) / r) ** 2
            if q < 1.0:
                # 重なった塊は、上に積もった雪でなめらかにつながる（足し合わせ、縁はなだらか）
                hb += r * hk * (1.0 - q) ** 1.5
    return hb


def kabe_soot(s, h, side, d):
    """雪の壁の煤（ng/g）。h は道の端からの高さ、d は道の端からの距離"""
    if d >= 0.8:
        return 250.0 * (1.0 + 0.25 * noise.noise(Vector((s * 0.7, d * 0.7, side + 60.0))))
    # 足もと: 道の汚れた圧雪（3500）と同じものが、上へ行くほど薄く付く。高さは場所で上下し、まだらに
    hd = 0.09 + 0.05 * noise.noise(Vector((s * 0.6, side, 30.0))) + 0.03 * noise.noise(Vector((s * 4.0, h * 8.0, side + 31.0)))
    f = (1.0 - smooth01(h, 0.0, hd + 0.1)) ** 1.5 * (0.75 + 0.25 * noise.noise(Vector((s * 6.0, h * 12.0, side + 61.0))))
    # 灰色の層: 高さ 0.24 m おき、場所でゆっくり上下し、ところどころ途切れる
    L = (h + 0.05 * noise.noise(Vector((s * 0.15, side, 32.0))) + 0.012 * noise.noise(Vector((s * 2.0, side, 33.0)))) / 0.24
    t = L - math.floor(L)
    a = math.exp(-((t - 0.1) / 0.06) ** 2) * smooth01(noise.noise(Vector((s * 0.3, math.floor(L) * 3.0, side + 35.0))), -0.4, -0.1)
    a *= 1.0 - smooth01(d, 0.5, 0.8)
    return 250.0 + 3250.0 * f + 500.0 * a


def kabe_z(s, yy, side, z, w, half, wall_h, k_out):
    """雪の壁の高さ。除雪車が飛ばした塊でできた、でこぼこの山。yy は道の中心からの距離"""
    # 壁の足もとの線は、まっすぐでない: 除雪車の通った線のゆれ（数 m〜十数 m）と、刃の当たりのむら、
    # 削った後に壁から落ちた雪の、こぼれ（足もとの小さな塊の連なり）
    e = max(0.0, 0.13 + 0.10 * noise.noise(Vector((s * 0.09, side * 5.0, 40.0))) + 0.08 * noise.noise(Vector((s * 0.6, side * 5.0, 41.0)))
            + 0.02 * noise.noise(Vector((s * 3.0, side * 5.0, 42.0)))) * (w > 0.05)
    u0 = (yy - half) / k_out
    if u0 <= 0.0:
        return z
    sp = w * 0.05 * max(0.0, noise.noise(Vector((s * 2.2, side * 5.0, 43.0))) + 0.15) * math.exp(-(((yy - half - e) + 0.06) / 0.11) ** 2)
    sp += w * 0.02 * max(0.0, noise.noise(Vector((s * 7.0, yy * 7.0, side + 44.0)))) * math.exp(-(((yy - half - e) + 0.04) / 0.07) ** 2)
    u = (yy - half - e) / k_out             # 0 = 壁の足もと、1 = 外の端
    if u <= 0.0:
        return z + sp
    # 道の側は、除雪車の翼が削った急な面（65° ほど）。翼の刃の跡が、道に沿った細い筋（間隔 4〜5 cm）になって残る。
    # 削った面と上の面の境は角が立つ。上は、寄せた雪が締まって、大きくゆるやかにうねる（写真の雪は、形は大きくなめらかで、
    # 細かいのは粒だけ。中くらいの凹凸は少ない）
    # 削った面の急さは、刃の角度と雪の締まりで場所ごとに違い、ところどころ崩れて、ゆるい斜面と足もとの崩れた雪になる
    kz = smooth01(noise.noise(Vector((s * 0.45, side * 5.0, 50.0))), 0.2, 0.5)
    lip = 0.11 * (1.0 + 0.45 * noise.noise(Vector((s * 0.2, side * 5.0, 51.0)))) * (1.0 + 0.7 * kz)
    # 崩れた所は、上の角が落ちて、足もとに崩れた雪（ごろごろした粒の山）が盛られる
    rub = math.exp(-((yy - half - e - 0.12) / 0.22) ** 2) * (0.7 + 0.3 * noise.noise(Vector((s * 2.0, yy * 2.0, side + 52.0))))
    rub += 0.5 * max(0.0, noise.noise(Vector((s * 9.0, yy * 9.0, side + 55.0)))) * math.exp(-((yy - half - e - 0.1) / 0.3) ** 2)
    sp += w * kz * 0.2 * rub
    prof = min(u / lip, 1.0) ** (0.6 + 0.5 * kz) * (1.0 + 0.06 * smooth01(u, lip * 0.8, lip * 1.4) * (1.0 - smooth01(u, lip * 1.4, lip * 3.0)))
    prof *= 1.0 - smooth01(u, 0.42, 1.0)
    n1 = noise.noise(Vector((s * 0.08, side * 7.0, 4.0)))
    n2 = noise.noise(Vector((s * 0.35, yy * 0.35, side * 3.0 + 9.0)))
    n3 = noise.noise(Vector((s * 1.6, yy * 1.6, side * 3.0 + 11.0)))
    # 高さは、数 m〜十数 m ごとに大きく変わる。ところどころ、除雪車が多く押し寄せた山がある
    n5 = noise.noise(Vector((s * 0.3, side * 7.0, 53.0)))
    yama = 0.7 * max(0.0, noise.noise(Vector((s * 0.08, side * 7.0, 54.0))) - 0.25)
    h = wall_h * w * prof * (1.0 + 0.3 * n1 + 0.22 * n5 + yama + 0.12 * n2) + w * prof * 0.025 * n3
    # 上と外の斜面の塊（削った面にはかからない）
    if -50.0 < s < 20.0 and w > 0.05:
        h += w * kabe_kata(s, yy - half - e, side) * smooth01(u, lip * 0.9, lip * 1.6)
    cut = 1.0 - smooth01(u, lip * 0.85, lip * 1.1)
    yd = (yy - half - e) + 0.004 * noise.noise(Vector((s * 3.0, side, 21.0)))
    # 筋は、刃の当たり方で濃く出る所と消える所がある
    am = max(0.0, noise.noise(Vector((s * 0.25, yd * 2.0, side + 23.0))) + 0.2) ** 1.5
    h += w * cut * min(u / 0.01, 1.0) * 0.007 * am * math.sin(2.0 * math.pi * yd / 0.022 + 1.5 * noise.noise(Vector((s * 0.4, side, 22.0))))
    # 締まった雪の、崩れた粒の凹凸（1〜3 cm）
    h += w * min(u / 0.01, 1.0) * 0.008 * noise.noise(Vector((s * 6.0, yy * 6.0, side * 3.0 + 24.0)))
    return z * (1.0 - smooth01(u, 0.0, 1.0)) + max(h, 0.0) - 0.02 * u + sp


def douro(name, s0, s1, ns, half, axis, zf, wall, gaps=(), wall_h=1.1, fine=None, dy=0.1, kata=None, ashi=False):
    """まっすぐな雪道。axis = "x" なら x の向きに s0..s1、y = 0 を中心に。"y" なら x = KOKUDO_X を中心に南北。
    zf(s): 面の高さ。wall(s): 雪の壁の高さの倍率（0 で壁なし）。gaps: 壁を切る (s0, s1, 側 ±1)。
    fine: (a, b, 刻み) の範囲だけ細かく刻む（カメラの近く）。dy: 横の刻み。kata: 塊を置く範囲 (a, b)"""
    ss = [s0 + (s1 - s0) * i / ns for i in range(ns + 1)]
    if fine:
        a, b, st = fine
        ss = sorted(set([s for s in ss if s < a or s > b] + [a + st * i for i in range(int((b - a) / st) + 1)]))
    nyh = int(round(half / dy))
    ys = [half * j / nyh for j in range(-nyh, nyh + 1)]
    nr = len(ys)
    v, f, vk, fk, ck = [], [], [], [], []
    for s in ss:
        z = zf(s)
        cs = track_c(s, half)
        for y in ys:
            p = (s, y) if axis == "x" else (KOKUDO_X + y, s)
            v.append((p[0], p[1], z + wadachi(y, s, half, cs) + (ashiato(s, y) if ashi else 0.0)))
    flip = axis == "x"
    ns2 = len(ss) - 1
    for i in range(ns2):
        for j in range(nr - 1):
            q = (i * nr + j, i * nr + j + 1, (i + 1) * nr + j + 1, (i + 1) * nr + j)
            f.append(q[::-1] if flip else q)
    o = mesh(name, v, f, M_ASSHU, smooth=True)
    # 跡の底の汚れ（タイヤが運んだ泥と排気の煤）。跡ごとに濃さが違い、ところどころ切れる。幅は跡の 6 割ほど
    groups = {m: ([], []) for m in M_DOROS}
    for k, (lane, c, w, dep, ph) in enumerate(TRACKS):
        m = M_DOROS[int(ph) % len(M_DOROS)]
        vi, fi = groups[m]
        for i in range(ns2):
            sa, sb = ss[i], ss[i + 1]
            if noise.noise(Vector((sa * 0.15, ph, 11.0))) < -0.2 + 0.25 * (dep < 0.008):
                continue
            q = len(vi)
            for s in (sa, sb):
                cs = track_c(s, half)
                wv = w * 0.3 * (0.7 + 0.5 * max(0.0, noise.noise(Vector((s * 0.9, ph, 12.0))) + 0.4))
                for e in (-wv, wv):
                    y = cs[k] + e
                    p = (s, y) if axis == "x" else (KOKUDO_X + y, s)
                    vi.append((p[0], p[1], zf(s) + wadachi(y, s, half, cs) + 0.0012))
            fi.append((q, q + 2, q + 3, q + 1) if axis == "x" else (q, q + 1, q + 3, q + 2))
    for k, (m, (vi, fi)) in enumerate(groups.items()):
        if fi:
            mesh(name + f"Doro{k}", vi, fi, m, smooth=True)
    # 壁: 外の端は畑の面の高さ（ほぼ 0）へ下りる
    K_OUT = 4.6
    # 横の刻み: 削った面（道の端から 0.6 m）は 5 mm、その先は 0.13 m
    kys = [0.005 * i for i in range(121)] + [0.6 + 4.0 * i / 30 for i in range(1, 31)] if fine else [K_OUT * i / 24 for i in range(25)]
    nk = len(kys) - 1
    for side in (-1, 1):
        base = len(vk)
        for i, s in enumerate(ss):
            # 壁の根もとは、道の端の頂点と同じ高さ（道の端は、踏まれない雪で少し高い。そろえないと、まっすぐな段ができる）
            z = v[i * nr + (nr - 1 if side > 0 else 0)][2]
            w = wall(s)
            for a, b, sd in gaps:
                if sd == side:
                    w *= 1.0 - smooth01(s, a - 2.0, a) * (1.0 - smooth01(s, b, b + 2.0))
            for k in range(nk + 1):
                yy = half + kys[k] + 0.04 * noise.noise(Vector((s * 0.9, kys[k], side + 20.0))) * (kys[k] > 0.6) * (k < nk)
                zz = kabe_z(s, yy, side, z, w, half, wall_h, K_OUT) if k > 0 else z
                p = (s, side * yy) if axis == "x" else (KOKUDO_X + side * yy, s)
                vk.append((p[0], p[1], zz))
                ck.append(kabe_soot(s, zz - z, side, kys[k]))
        for i in range(ns2):
            for j in range(nk):
                q = (base + i * (nk + 1) + j, base + i * (nk + 1) + j + 1, base + (i + 1) * (nk + 1) + j + 1, base + (i + 1) * (nk + 1) + j)
                fk.append(q if (side > 0) != flip else q[::-1])
    o = mesh(name + "Kabe", vk, fk, M_KABE, smooth=True)
    # 汚れは頂点の色（明るさ = 0.95 × 250 / 煤）で、なめらかに変える（段階 72 の yuki_soot_map）
    ca = o.data.color_attributes.new("Kitanasa", "FLOAT_COLOR", "POINT")
    ca.data.foreach_set("color", [c for v in ck for c in (0.95 * 250.0 / v,) * 3 + (1.0,)])
    # 除雪車が飛ばした雪の塊（固まった雪の、角の取れたかけら）。壁の道の側の斜面と上に、半ば埋めて置く
    if kata:
        a, b = kata
        r = random.Random(hash(name) & 0xffff)
        n = int((b - a) * 4.0)
        for side in (-1, 1):
            for i in range(n):
                s = r.uniform(a, b)
                w = wall(s)
                if w < 0.3:
                    continue
                yy = half + r.uniform(0.05, 2.2) ** 1.3 * 1.0
                rad = r.uniform(0.04, 0.16) * (1.3 if yy < half + 0.6 else 1.0)
                zz = kabe_z(s, yy, side, zf(s), w, half, wall_h, K_OUT)
                p = (s, side * yy) if axis == "x" else (KOKUDO_X + side * yy, s)
                ob = bpy.data.objects.new(f"{name}Katamari{side}_{i}", KATAMARI[r.randrange(len(KATAMARI))])
                ob.location = (p[0], p[1], zz - rad * r.uniform(0.45, 0.75))
                ob.rotation_euler = (r.random() * 6.28, r.random() * 6.28, r.random() * 6.28)
                ob.scale = (rad * r.uniform(0.8, 1.4), rad * r.uniform(0.7, 1.2), rad * r.uniform(0.5, 0.9))
                sc.collection.objects.link(ob)
    return o


# 雪の塊の形（4 つ。使い回す）。塊は小さく閉じた形なので、雪の層の式（厚い雪）でなく、白い拡散の面で描く
M_KATAMARI = principled("Katamari", (0.82, 0.84, 0.88), 0.85)
KATAMARI = []
for k in range(4):
    bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=3, radius=1.0)
    t = bpy.context.object
    for q in t.data.vertices:
        c = q.co.copy()
        q.co = c * (1.0 + 0.28 * noise.noise(c * 1.3 + Vector((k * 5.0, 0, 0))) + 0.08 * noise.noise(c * 4.0 + Vector((0, k * 5.0, 0))))
    t.data.materials.append(M_KATAMARI)
    t.data.shade_smooth()
    KATAMARI.append(t.data)
    bpy.data.objects.remove(t)


# 東西の道（幅 6.4 m）。西は後ろの遠くまで、東は国道まで。踏切の前後 6 m と用水路の暗渠の上は壁なし（踏切の舗装と橋の欄干）
douro("Michi", -400.0, KOKUDO_X - 4.5, 420, 3.2, "x", michi_z,
      lambda s: smooth01(abs(s), 7.0, 11.0) * (1.0 - math.exp(-((s - KANAL_X) / 3.5) ** 8)) * (1.0 - smooth01(s, KOKUDO_X - 10.0, KOKUDO_X - 5.0)),
      fine=(-45.0, KOKUDO_X - 4.5, 0.06), dy=0.025, ashi=True)
# 国道（幅 9 m）。東西の道の突き当たりと、町の通りの所で壁を切る
MACHI_Y = (0.0, 70.0, -70.0, 150.0, -150.0)
douro("Kokudo", -1200.0, 1200.0, 2400, 4.5, "y", lambda s: 0.06, lambda s: 1.0,
      gaps=[(-4.0, 4.0, -1)] + [(y - 4.0, y + 4.0, 1) for y in MACHI_Y], wall_h=1.3)
# 町の通り（東西。幅 6 m）
for k, y0 in enumerate(MACHI_Y):
    o = douro(f"Tori{k}", KOKUDO_X + 4.5, 420.0, 300, 3.0, "x", lambda s: 0.06, lambda s: smooth01(s, KOKUDO_X + 9.0, KOKUDO_X + 12.0),
              gaps=[(x - 3.5, x + 3.5, sd) for x in (150.0, 290.0) for sd in (-1, 1)], wall_h=0.9)
    for q in (o, bpy.data.objects[f"Tori{k}Kabe"]):
        q.location.y = y0
# 町の南北の通り
for k, x0 in enumerate((150.0, 290.0)):
    o = douro(f"TateTori{k}", -400.0, 400.0, 400, 3.0, "y", lambda s: 0.075, lambda s: 1.0, gaps=[(y - 3.5, y + 3.5, sd) for y in MACHI_Y for sd in (-1, 1)], wall_h=0.9)
    for q in (o, bpy.data.objects[f"TateTori{k}Kabe"]):
        q.location.x = x0 - KOKUDO_X

# 用水路の暗渠の上の欄干（亜鉛めっきのガードレール）
for side in (-1, 1):
    for x in (KANAL_X - 3.0, KANAL_X, KANAL_X + 3.0):
        cyl(f"RankanHashira{x}_{side}", (x, side * 3.45, michi_z(x) - 0.1), (x, side * 3.45, michi_z(x) + 0.8), 0.06, M_GALV, n=8)
    v, f = [], []
    for i in range(13):
        x = KANAL_X - 3.0 + 0.5 * i
        for z in (0.55, 0.85):
            v.append((x, side * 3.40, michi_z(x) + z))
    o = mesh(f"Gardrail{side}", v, [(2 * i, 2 * i + 2, 2 * i + 3, 2 * i + 1) for i in range(12)], M_GALV)
    o.data.polygons.foreach_set("use_smooth", [False] * 12)
    yuki_mono.append(o)

# ---------------------------------------------------------------------------
# 線路: 雪に埋もれた盛土と道床、2 本の線路（軌間 1067 mm）。レールの頭は車輪に磨かれて光り、横は錆びている
# ---------------------------------------------------------------------------
SEN_X = (-2.0, 2.0)     # 2 本の線路の中心


def morido(y):
    return [(-8.5, -0.02), (-6.8, 0.14), (-5.4, 0.42), (-4.6, 0.53), (-4.0, 0.55)] + [(x, 0.55 + 0.012 * noise.noise(Vector((x * 1.3, y * 0.3, 6.0))))
                                                                                       for x in [i * 0.25 - 3.75 for i in range(31)]] + [(4.0, 0.55), (4.6, 0.53), (5.4, 0.42), (6.8, 0.14), (8.5, -0.02)]


ys = sorted(set([-1500.0 + 25.0 * i for i in range(57)] + [-90.0 + 0.5 * i for i in range(361)]))
nx = len(morido(0))
v, f = [], []
for y in ys:
    for x, z in morido(y):
        # 踏切の所（|y| < 3.2）は道の面の下に沈める
        v.append((x, y, z - (0.25 if abs(y) < 3.0 else 0.0)))
for i in range(len(ys) - 1):
    for j in range(nx - 1):
        f.append((i * nx + j, i * nx + j + 1, (i + 1) * nx + j + 1, (i + 1) * nx + j))
mesh("Morido", v, f, M_YUKI, smooth=True)


def rail(name, x, y0, y1):
    """レール: 頭（幅 65 mm。上の面は磨かれた鋼）と、雪から出た腹。雪に埋もれた所は作らない"""
    hw, z0, z1 = 0.0325, RAIL_TOP - 0.1, RAIL_TOP
    vt = [(x - hw, y0, z1 - 0.008), (x - hw * 0.6, y0, z1), (x + hw * 0.6, y0, z1), (x + hw, y0, z1 - 0.008)]
    vt += [(a, y1, c) for a, _, c in vt]
    t = mesh(name + "Atama", vt, [(0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6)], M_RAIL_TOP, smooth=True)
    vs = [(x - hw, y0, z1 - 0.008), (x - hw, y0, z1 - 0.045), (x - 0.009, y0, z1 - 0.06), (x - 0.009, y0, z0),
          (x + hw, y0, z1 - 0.008), (x + hw, y0, z1 - 0.045), (x + 0.009, y0, z1 - 0.06), (x + 0.009, y0, z0)]
    vs += [(a, y1, c) for a, _, c in vs]
    s = mesh(name + "Hara", vs, [(0, 8, 9, 1), (1, 9, 10, 2), (2, 10, 11, 3), (4, 5, 13, 12), (5, 6, 14, 13), (6, 7, 15, 14)], M_RAIL)
    return t, s


for k, cx in enumerate(SEN_X):
    for side in (-1, 1):
        rail(f"Rail{k}{'LR'[side > 0]}", cx + side * 0.5335 + side * 0.0325, -1500.0, 1500.0)

# 踏切の舗装（ゴムの板。雪に覆われて、レールのきわの溝だけ黒く見える）
for cx in SEN_X:
    for side in (-1, 1):
        x = cx + side * 0.5335
        box(f"Mizo{cx}{side}", x - 0.035, x + 0.035, -3.2, 3.2, RAIL_TOP - 0.05, RAIL_TOP - 0.006, M_KURO)
box("FumikiriBan", -4.0, 4.0, -3.2, 3.2, RAIL_TOP - 0.25, RAIL_TOP - 0.006, M_ASSHU)

# 架線: 門の形の鉄柱（50 m ごと）と、吊架線（垂れる）・トロリー線（まっすぐ）・き電線
DENCHU_Y = [14.0 + 50.0 * i for i in range(-30, 31)]
for y in DENCHU_Y:
    for side in (-1, 1):
        cyl(f"KasenChu{y}_{side}", (side * 5.6, y, 0.2), (side * 5.6, y, 8.6), 0.17, M_CONC, n=12)
    b = box(f"KasenHari{y}", -6.0, 6.0, y - 0.17, y + 0.17, 7.9, 8.25, M_STEEL)
    if abs(y) < 150:
        yuki_mono.append(b)
    for cx in SEN_X:
        cyl(f"Tsuri{y}_{cx}", (cx, y, 7.9), (cx, y, 7.15), 0.02, M_STEEL, n=6)
        cyl(f"Ude{y}_{cx}", (cx, y, 7.15), (cx + 0.2, y, 6.15), 0.015, M_STEEL, n=6)
for cx in SEN_X:
    for i in range(len(DENCHU_Y) - 1):
        y0, y1 = DENCHU_Y[i], DENCHU_Y[i + 1]
        wire(f"Choka{cx}_{i}", (cx, y0, 7.15), (cx, y1, 7.15), 0.007, 0.55, M_WIRE, n=12)
        # トロリー線はジグザグに張る（パンタグラフが一所だけ減らないように、±0.2 m）
        z = 1 if i % 2 else -1
        cyl(f"Trolley{cx}_{i}", (cx + 0.2 * z, y0, 6.1), (cx - 0.2 * z, y1, 6.1), 0.0065, M_CU, n=6)
    for side in (-1, 1):
        for i in range(len(DENCHU_Y) - 1):
            wire(f"Kiden{side}{cx}_{i}", (side * 5.6 + side * 0.25 * (cx > 0), DENCHU_Y[i], 8.45), (side * 5.6 + side * 0.25 * (cx > 0), DENCHU_Y[i + 1], 8.45), 0.012, 0.9, M_WIRE, n=10)

# ---------------------------------------------------------------------------
# 踏切: 警報機（踏切警標・赤い灯 2 つ・方向の灯）と遮断機（上げた棒）。道の左側（来る車から見て）に 1 つずつ
# ---------------------------------------------------------------------------
fumikiri_mono = []


def shima(name, a, b, w, mats, n, z0=None):
    """a から b への、太さ w の黄と黒（mats）の縞の角材。n 等分"""
    a, b = Vector(a), Vector(b)
    out = []
    for i in range(n):
        p, q = a.lerp(b, i / n), a.lerp(b, (i + 1) / n)
        d = q - p
        o = cyl(f"{name}{i}", p, q, w, mats[i % 2], n=8, smooth=False)
        out.append(o)
    return out


def keihoki(name, x, y, face):
    """警報機。face: 灯の向く x の向き（±1）"""
    zb = michi_z(x)
    fumikiri_mono.append(cyl(name + "Chu", (x, y, zb - 0.2), (x, y, zb + 3.9), 0.07, M_SHIRO, n=12))
    # 踏切警標（黄と黒の縞の X）
    for s in (-1, 1):
        a = Vector((x + face * 0.12, y - 0.42 * s, zb + 3.05))
        b = Vector((x + face * 0.12, y + 0.42 * s, zb + 3.65))
        fumikiri_mono.extend(shima(name + f"Hyo{s}", a, b, 0.055, (M_KI, M_KURO), 7))
    # 警報灯（黒い板に、ひさしの付いた赤い灯が左右に 2 つ）
    zl = zb + 2.45
    fumikiri_mono.append(obox(name + "Ita", (x + face * 0.14, y), (0.04, 0.0001), 1.05, 0.42, zl - 0.21, M_KURO))
    for k, s in enumerate((-1, 1)):
        on = keiho and k == 0
        c = Vector((x + face * 0.17, y + s * 0.34, zl))
        lamp = cyl(name + f"Ran{k}", c, c + Vector((face * 0.03, 0, 0)), 0.14, glowing("Keiho", (1.0, 0.02, 0.005), 3500.0, base=(0.2, 0.01, 0.01)) if on else M_LAMP_OFF, n=20)
        fumikiri_mono.append(lamp)
        hood = []
        for i in range(9):
            t0, t1 = math.pi * i / 9, math.pi * (i + 1) / 9
            hood.append(obox(name + f"Hisashi{k}{i}", (c.x + face * 0.15, c.y + 0.16 * math.cos((t0 + t1) / 2)), (0.3 * face, 0.0001), 0.06, 0.02, c.z + 0.16 * math.sin((t0 + t1) / 2) - 0.01, M_KURO))
        fumikiri_mono.extend(hood)
        if on:
            # 灯の光: 赤の LED。前へ 400 cd ほど
            light(name + f"Hikari{k}", "SPOT", tuple(c + Vector((face * 0.05, 0, 0))), cd(400.0), 0.0, target=tuple(c + Vector((face * 5.0, 0, -0.8))),
                  size=0.12, spot=(math.radians(70.0), 0.6), color=(1.0, 0.02, 0.005))
    # 方向の灯（矢印）と、警報の鐘
    fumikiri_mono.append(obox(name + "Hoko", (x + face * 0.14, y), (0.04, 0.0001), 0.5, 0.2, zl - 0.55, M_KURO))
    fumikiri_mono.append(cyl(name + "Kane", (x + face * 0.1, y, zb + 2.95), (x + face * 0.22, y, zb + 2.95), 0.16, M_KURO, n=16))
    # 遮断機: 道の側に箱、棒は真上に上げてある（黄と黒の縞、長さ 6 m）
    bx = x - face * 0.6
    fumikiri_mono.append(box(name + "Shadan", bx - 0.22, bx + 0.22, y - 0.2, y + 0.2, zb - 0.1, zb + 1.05, M_KI))
    fumikiri_mono.extend(shima(name + "Bo", (bx, y, zb + 1.0), (bx + face * 0.15, y, zb + 7.0), 0.045, (M_KI, M_KURO), 12))


keihoki("KeihoW", -5.2, 4.1, -1)        # 西から来る車（北の車線）の左
keihoki("KeihoE", 5.2, -4.1, 1)         # 東から来る車（南の車線）の左

# 踏切の照明: 南の路肩の柱から、腕を道の上へ出した LED（4000 K。真下へ 1500 cd ほど）
cyl("ShomeiChu", (-6.8, -4.6, 0.2), (-6.8, -4.6, 7.6), 0.09, M_GALV, n=12)
cyl("ShomeiUde", (-6.8, -4.6, 7.55), (-4.6, -2.2, 7.75), 0.05, M_GALV, n=8)
o = obox("ShomeiAtama", (-4.45, -2.05), (0.5, 0.5), 0.28, 0.1, 7.65, M_GALV)
fumikiri_mono.append(o)
box("ShomeiHakko", -4.6, -4.3, -2.2, -1.9, 7.64, 7.651, M_LED)
light("ShomeiHikari", "SPOT", (-4.45, -2.05, 7.62), cd(1500.0), 4000.0, target=(-3.0, 0.0, 0.0), size=0.12, spot=(math.radians(140.0), 0.5), akari=LED50)

# 道の端を示す矢羽根（赤と白の縞の矢印）。25 m ごと、両側
for x in [-12.0 - 25.0 * i for i in range(14)] + [9.5]:
    for side in (-1, 1):
        if x > 0 and side > 0:
            continue
        y = side * 4.4
        zb = michi_z(x)
        c = cyl(f"YabaneChu{x}_{side}", (x, y, zb - 0.2), (x, y, zb + 4.8), 0.03, M_GALV, n=8)
        u = cyl(f"YabaneUde{x}_{side}", (x, y, zb + 4.7), (x, side * 3.35, zb + 4.7), 0.022, M_GALV, n=6)
        for i in range(5):
            z1 = zb + 4.65 - i * 0.16
            v = [(x, side * 3.35 - 0.11, z1), (x, side * 3.35 + 0.11, z1), (x, side * 3.35 + 0.11, z1 - 0.16), (x, side * 3.35 - 0.11, z1 - 0.16)]
            mesh(f"Yabane{x}_{side}_{i}", v, [(0, 1, 2, 3), (3, 2, 1, 0)], M_AKA if i % 2 == 0 else M_SHIRO)
        v = [(x, side * 3.35 - 0.11, zb + 3.85), (x, side * 3.35 + 0.11, zb + 3.85), (x, side * 3.35, zb + 3.62)]
        mesh(f"YabaneSaki{x}_{side}", v, [(0, 1, 2), (2, 1, 0)], M_AKA)

# 電柱と電線（道の南の側。40 m ごと）
DEN_X = [-8.0 - 38.0 * i for i in range(11)]
for x in DEN_X:
    cyl(f"Denchu{x}", (x, -7.0, -0.3), (x, -7.0, 10.5), 0.16, M_DENCHU, n=10)
    box(f"DenchuUde{x}", x - 0.06, x + 0.06, -7.9, -6.1, 9.6, 9.72, M_STEEL)
    for k in range(3):
        cyl(f"Gaishi{x}_{k}", (x, -7.8 + 0.8 * k, 9.72), (x, -7.8 + 0.8 * k, 9.85), 0.04, M_SHIRO, n=8)
for i in range(len(DEN_X) - 1):
    for k in range(3):
        wire(f"DensenS{i}_{k}", (DEN_X[i], -7.8 + 0.8 * k, 9.85), (DEN_X[i + 1], -7.8 + 0.8 * k, 9.85), 0.006, 0.45, M_WIRE)
    wire(f"DensenL{i}", (DEN_X[i], -7.0, 8.6), (DEN_X[i + 1], -7.0, 8.6), 0.01, 0.6, M_WIRE)
# 線路を越えて町へ
wire("DensenKoe", (DEN_X[0], -7.0, 8.6), (KOKUDO_X - 6.0, -7.0, 9.5), 0.01, 0.9, M_WIRE)

# ---------------------------------------------------------------------------
# 国道の街灯: 高圧ナトリウム灯（2050 K）。東の路肩から腕を出し、35 m ごと。真下へ 2500 cd ほど
# ---------------------------------------------------------------------------
for i in range(-20, 21):
    y = 6.0 + 35.0 * i
    x0 = KOKUDO_X + 5.6
    cyl(f"GaitoChu{i}", (x0, y, -0.3), (x0, y, 9.6), 0.1, M_GALV, n=10)
    cyl(f"GaitoUde{i}", (x0, y, 9.5), (KOKUDO_X + 1.5, y, 9.95), 0.05, M_GALV, n=8)
    obox(f"GaitoAtama{i}", (KOKUDO_X + 1.2, y), (0.75, 0.0001), 0.32, 0.14, 9.82, M_GALV)
    box(f"GaitoHakko{i}", KOKUDO_X + 0.95, KOKUDO_X + 1.45, y - 0.11, y + 0.11, 9.81, 9.821, M_NA)
    if abs(y) < 400:
        light(f"GaitoHikari{i}", "SPOT", (KOKUDO_X + 1.2, y, 9.79), cd(2500.0), 2050.0, target=(KOKUDO_X - 0.5, y, 0.0), size=0.1, spot=(math.radians(150.0), 0.4), akari=NA_KOU)

# ---------------------------------------------------------------------------
# 町: 家（三角屋根と、雪の落ちない平らな屋根）、物置と灯油のタンク、寺の大屋根、店
# ---------------------------------------------------------------------------
ie_n = 0
yane_mono = []


def mado(name, a, b, z0, z1, n_out, lit):
    """壁の面の窓。a, b は窓の左右の端（壁の面の上）。n_out は外向きの法線"""
    a, b = Vector(a), Vector(b)
    off = Vector(n_out) * 0.03
    v = [tuple(a + off + Vector((0, 0, z0))), tuple(b + off + Vector((0, 0, z0))), tuple(b + off + Vector((0, 0, z1))), tuple(a + off + Vector((0, 0, z1)))]
    m = rng.choice(MADO_HI) if lit else M_GLASS
    o = mesh(name, v, [(0, 1, 2, 3)], m)
    # 窓枠（白いアルミ）
    t = 0.04
    for p, q in ((v[0], v[1]), (v[3], v[2])):
        cyl(name + f"Waku{p[2]:.2f}", Vector(p) + off * 0.3, Vector(q) + off * 0.3, t, M_SHIRO, n=4, smooth=False)
    return o


def ie(cx, cy, w, d, h, rot, kind, front):
    """家: 中心 (cx, cy)、間口 w（x の向き。rot で回す）、奥行き d、軒の高さ h。kind: "sankaku"（三角屋根）か "hira"（平らな屋根）。
    front: 道に向いた面（ローカルの -y）"""
    global ie_n
    ie_n += 1
    nm = f"Ie{ie_n}"
    R = Matrix.Rotation(rot, 4, "Z")
    T = Matrix.Translation((cx, cy, 0)) @ R

    def P(x, y, z):
        return tuple(T @ Vector((x, y, z)))

    wall = rng.choice(SIDING)
    hw, hd = w / 2, d / 2
    v = [P(x, y, z) for z in (-0.3, h) for y in (-hd, hd) for x in (-hw, hw)]
    mesh(nm + "Kabe", v, [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)], wall)
    yane = rng.choice(YANE)
    if kind == "sankaku":
        # 急な三角屋根（勾配 7/10）。棟は間口の向き。軒の出 0.5 m
        rh = 0.7 * (hd + 0.5)
        e = 0.5
        rv = [P(-hw - e, -hd - e, h - 0.15), P(hw + e, -hd - e, h - 0.15), P(hw + e, 0, h + rh), P(-hw - e, 0, h + rh), P(-hw - e, hd + e, h - 0.15), P(hw + e, hd + e, h - 0.15)]
        rv += [(a, b, c + 0.12) for a, b, c in rv]
        yo = mesh(nm + "Yane", rv, [(0, 1, 2, 3), (3, 2, 5, 4), (6, 9, 8, 7), (9, 10, 11, 8), (0, 6, 7, 1), (4, 5, 11, 10), (0, 3, 9, 6), (3, 4, 10, 9), (1, 7, 8, 2), (2, 8, 11, 5)], yane)
        # 妻壁
        g = [P(-hw, -hd, h), P(-hw, hd, h), P(-hw, 0, h + rh - 0.1)]
        mesh(nm + "TsumaW", g, [(0, 1, 2)], wall)
        g = [P(hw, -hd, h), P(hw, hd, h), P(hw, 0, h + rh - 0.1)]
        mesh(nm + "TsumaE", g, [(2, 1, 0)], wall)
    else:
        # 無落雪の屋根: 真ん中へゆるく傾き（スノーダクト）、まわりに立ち上がり
        p = 0.35
        rv = [P(-hw - 0.1, -hd - 0.1, h), P(hw + 0.1, -hd - 0.1, h), P(hw + 0.1, hd + 0.1, h), P(-hw - 0.1, hd + 0.1, h)]
        rv += [(a, b, c + p) for a, b, c in rv]
        yo = mesh(nm + "Yane", rv, [(0, 1, 2, 3), (4, 7, 6, 5), (0, 4, 5, 1), (1, 5, 6, 2), (2, 6, 7, 3), (3, 7, 4, 0)], yane)
        yo.location.z += 0.0
    yane_mono.append(yo)
    # 窓: 1 階と 2 階に。道に向いた面と、横の面にも少し
    floors = [(0.9, 1.9), (h - 1.6, h - 0.6)] if h > 4.5 else [(0.9, 1.9)]
    lit_p = 0.6
    for fi, (z0, z1) in enumerate(floors):
        nwin = max(1, int(w / 3.2))
        for k in range(nwin):
            if rng.random() < 0.15:
                continue
            x0 = -hw + (k + 0.5) * w / nwin
            ww = rng.choice((0.8, 1.2, 1.7))
            mado(nm + f"Mado{fi}{k}", P(x0 - ww / 2, -hd, 0), P(x0 + ww / 2, -hd, 0), z0, z1, tuple(R @ Vector((0, -1, 0))), rng.random() < lit_p)
        if rng.random() < 0.6:
            yy = rng.uniform(-hd + 1.0, hd - 1.5)
            side = rng.choice((-1, 1))
            mado(nm + f"MadoY{fi}", P(side * hw, yy, 0), P(side * hw, yy + 0.9, 0), z0 + 0.2, z1, tuple(R @ Vector((side, 0, 0))), rng.random() < lit_p * 0.7)
    # 玄関の風除室と、灯（白熱の 2700 K。半分の家だけ）
    gx = rng.uniform(-hw + 1.2, hw - 1.2)
    gv = [P(gx + a, -hd + b, z) for z in (-0.3, 2.3) for b in (-1.6, 0.0) for a in (-0.9, 0.9)]
    mesh(nm + "Fujo", gv, [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)], wall)
    door = MADO_HI[1] if rng.random() < 0.35 else M_GLASS
    mesh(nm + "Genkan", [P(gx - 0.45, -hd - 1.63, 0.0), P(gx + 0.45, -hd - 1.63, 0.0), P(gx + 0.45, -hd - 1.63, 2.0), P(gx - 0.45, -hd - 1.63, 2.0)], [(0, 1, 2, 3)], door)
    if rng.random() < 0.5:
        light(nm + "GenkanHi", "POINT", P(gx + 0.7, -hd - 1.75, 2.2), cd(25.0), 2700.0, size=0.04, akari=LED27)
        box(nm + "GenkanHiTama", *sorted((P(gx + 0.62, 0, 0)[0], P(gx + 0.78, 0, 0)[0])), *sorted((P(0, -hd - 1.7, 0)[1], P(0, -hd - 1.8, 0)[1])), 2.12, 2.28, MADO_HI[4]) if abs(rot) < 0.01 else None
    yane_mono.append(bpy.data.objects[nm + "Fujo"])
    # 灯油のホームタンク（490 L。脚の上の円柱）
    if rng.random() < 0.8:
        tx, ty = (hw + 0.7) * rng.choice((-1, 1)), rng.uniform(-hd + 0.8, hd - 0.8)
        c = P(tx, ty, 0)
        cyl(nm + "Tank", (c[0], c[1], 0.7), (c[0], c[1], 1.9), 0.42, principled(nm + "TankIro", rng.choice(((0.75, 0.73, 0.68), (0.45, 0.55, 0.45), (0.6, 0.58, 0.52))), 0.5), n=16)
        yane_mono.append(bpy.data.objects[nm + "Tank"])
    # 煙突（ストーブの排気筒）
    if rng.random() < 0.6:
        c = P(rng.uniform(-hw + 0.5, hw - 0.5), hd + 0.12, 0)
        cyl(nm + "Entotsu", (c[0], c[1], 1.5), (c[0], c[1], h + 1.0), 0.07, M_GALV, n=8)


def tera(cx, cy):
    """寺の本堂: 大きな入母屋に近い寄棟の屋根（銅板の緑）"""
    w, d, h = 18.0, 16.0, 5.5
    box("TeraKabe", cx - w / 2, cx + w / 2, cy - d / 2, cy + d / 2, -0.3, h, principled("TeraKabe", (0.55, 0.50, 0.42), 0.7))
    e, rh = 2.0, 6.5
    m = principled("Doban", (0.18, 0.30, 0.25), 0.55, Metallic=0.4)
    v = [(cx - w / 2 - e, cy - d / 2 - e, h - 0.3), (cx + w / 2 + e, cy - d / 2 - e, h - 0.3), (cx + w / 2 + e, cy + d / 2 + e, h - 0.3), (cx - w / 2 - e, cy + d / 2 + e, h - 0.3),
         (cx - w / 2 + 4, cy, h + rh), (cx + w / 2 - 4, cy, h + rh)]
    o = mesh("TeraYane", v, [(0, 1, 5, 4), (1, 2, 5), (2, 3, 4, 5), (3, 0, 4), (0, 3, 2, 1)], m)
    yane_mono.append(o)
    for k in range(4):
        mado(f"TeraMado{k}", (cx - 6 + 4 * k, cy - d / 2, 0), (cx - 4.5 + 4 * k, cy - d / 2, 0), 1.0, 3.2, (0, -1, 0), k == 1)


def mise(cx, cy):
    """道の駅のような小さな店（コンビニ）。国道に面して、明るい看板と、店の前の自販機"""
    w, d, h = 16.0, 12.0, 4.2
    box("MiseKabe", cx - d / 2, cx + d / 2, cy - w / 2, cy + w / 2, -0.3, h, principled("MiseKabe", (0.70, 0.70, 0.68), 0.6))
    yane_mono.append(box("MiseYane", cx - d / 2 - 0.3, cx + d / 2 + 0.3, cy - w / 2 - 0.3, cy + w / 2 + 0.3, h, h + 0.5, YANE[4]))
    # 道に向いた面（西）はガラス張りで、中の光
    mesh("MiseGlass", [(cx - d / 2 - 0.03, cy - w / 2 + 1, 0.1), (cx - d / 2 - 0.03, cy + w / 2 - 1, 0.1), (cx - d / 2 - 0.03, cy + w / 2 - 1, 2.6), (cx - d / 2 - 0.03, cy - w / 2 + 1, 2.6)],
         [(0, 1, 2, 3)], glowing("MiseNaka", (1.0, 0.97, 0.92), 300.0, akari=SANHA))
    mesh("MiseKanban", [(cx - d / 2 - 0.05, cy - w / 2 + 0.5, 3.0), (cx - d / 2 - 0.05, cy + w / 2 - 0.5, 3.0), (cx - d / 2 - 0.05, cy + w / 2 - 0.5, 4.0), (cx - d / 2 - 0.05, cy - w / 2 + 0.5, 4.0)],
         [(0, 1, 2, 3)], M_KANBAN_IRO)
    light("MiseHikari", "AREA", (cx - d / 2 - 0.4, cy, 2.4), 0.0, 4500.0, target=(cx - d / 2 - 8, cy, 0.0), size=6.0, akari=SANHA)
    bpy.data.lights["MiseHikari"].energy = 300.0 * 36.0 / LM * 0.5     # 窓 1 面ぶんの光（輝度 300 cd/m² のガラス 36 m² の半分ほど）
    # 自販機
    box("Jihanki", cx - d / 2 - 1.0, cx - d / 2 - 0.3, cy + w / 2 + 1.0, cy + w / 2 + 2.2, -0.1, 1.85, M_SHIRO)
    mesh("JihankiMen", [(cx - d / 2 - 1.01, cy + w / 2 + 1.1, 0.6), (cx - d / 2 - 1.01, cy + w / 2 + 2.1, 0.6), (cx - d / 2 - 1.01, cy + w / 2 + 2.1, 1.75), (cx - d / 2 - 1.01, cy + w / 2 + 1.1, 1.75)],
         [(0, 1, 2, 3)], M_JIHANKI)
    yane_mono.append(bpy.data.objects["Jihanki"])


# 国道の東の並び（踏切から正面に見える）。家は道に向けて（西を向く: 回転 -90°）
for y in [-185 + 17.0 * i for i in range(23)]:
    if abs(y) < 8 or any(abs(y - t) < 8 for t in MACHI_Y):
        continue
    if -45 < y < -15:
        continue
    if rng.random() < 0.18:
        continue        # 空き地
    w, d = rng.uniform(8.0, 11.5), rng.uniform(7.5, 9.5)
    ie(KOKUDO_X + 12.5 + d / 2 + rng.uniform(0, 3), y + rng.uniform(-1.5, 1.5), w, d, rng.choice((5.6, 5.9, 3.2)) if rng.random() < 0.85 else 3.0, -math.pi / 2,
       "sankaku" if rng.random() < 0.55 else "hira", 0)
mise(KOKUDO_X + 20.0, -30.0)
# 町の通りの街灯: 40 m ごと。電柱に付けた LED（4500 K）と、ところどころ古い水銀灯（青白い）
for y0 in MACHI_Y:
    for i, x in enumerate(range(int(KOKUDO_X) + 22, 410, 40)):
        side = 1 if i % 2 else -1
        y = y0 + side * 4.2
        cyl(f"MachiChu{y0}_{x}", (x, y, -0.3), (x, y, 8.0), 0.12, M_DENCHU, n=8)
        cyl(f"MachiUde{y0}_{x}", (x, y, 6.6), (x, y - side * 1.6, 6.9), 0.03, M_GALV, n=6)
        hg = rng.random() < 0.3
        box(f"MachiHakko{y0}_{x}", x - 0.15, x + 0.15, y - side * 1.6 - 0.08, y - side * 1.6 + 0.08, 6.8, 6.83, glowing("Suigin" if hg else "MachiLed", (0.80, 0.95, 1.0) if hg else (1.0, 0.92, 0.85), 20000.0, akari=SUIGIN if hg else LED40))
        light(f"MachiHikari{y0}_{x}", "SPOT", (x, y - side * 1.6, 6.78), cd(900.0), 0.0 if hg else 4500.0, target=(x, y - side * 3.0, 0.0), size=0.1,
              spot=(math.radians(150.0), 0.4), color=(0.72, 0.95, 1.0) if hg else (1, 1, 1), akari=SUIGIN if hg else LED40)
tera(108.0, 38.0)
# 町の通り沿い（北と南の並び。家は道に向ける）
for y0 in MACHI_Y:
    for side in (-1, 1):
        x = KOKUDO_X + 30.0
        while x < 410.0:
            w, d = rng.uniform(8.0, 12.0), rng.uniform(7.5, 10.0)
            if not (y0 == 0.0 and side > 0 and 95 < x < 125) and not (abs(x - 150.0) < 12 or abs(x - 290.0) < 12) and rng.random() > 0.15:
                ie(x + w / 2, y0 + side * (3.0 + 6.0 + d / 2 + rng.uniform(0, 2.5)), w, d, rng.choice((5.6, 5.9, 6.2, 3.2)), 0.0 if side > 0 else math.pi,
                   "sankaku" if rng.random() < 0.5 else "hira", 0)
            x += w + rng.uniform(5.0, 11.0)

# 防風林（トドマツの並木）: 畑の向こう。形は 3 本を作って、使い回す（インスタンス）
momi_me = []
for k in range(3):
    h = (13.0, 16.0, 11.0)[k]
    v, f = [], []
    n = 9
    for t in range(6):
        z0 = 2.0 + t * (h - 2.0) / 6
        r = 2.2 * (1 - t / 6) * (0.9 + 0.2 * rng.random()) + 0.3
        base = len(v)
        for i in range(n):
            a = 2 * math.pi * i / n + t * 0.4
            v.append((r * math.cos(a), r * math.sin(a), z0 - 0.4))
        v.append((0, 0, z0 + (h - 2.0) / 6 + 1.6))
        for i in range(n):
            f.append((base + i, base + (i + 1) % n, base + n))
        f.append(tuple(range(base + n - 1, base - 1, -1)))
    me = bpy.data.meshes.new(f"Todomatsu{k}")
    me.from_pydata(v, [], f)
    me.materials.append(M_MOMI)
    momi_me.append(me)


def bofurin(name, x0, y0, x1, y1, step):
    L = math.hypot(x1 - x0, y1 - y0)
    n = int(L / step)
    for i in range(n):
        for row in range(3):
            t = (i + 0.5 * row) / n
            x = x0 + (x1 - x0) * t + rng.uniform(-1.5, 1.5)
            y = y0 + (y1 - y0) * t + rng.uniform(-1.5, 1.5) + row * 4.5 * (x1 - x0) / L
            x += -row * 4.5 * (y1 - y0) / L
            o = bpy.data.objects.new(f"{name}{i}_{row}", momi_me[rng.randrange(3)])
            o.location = (x, y, -0.2)
            o.rotation_euler.z = rng.random() * 6.28
            s = rng.uniform(0.85, 1.2)
            o.scale = (s, s, s * rng.uniform(0.9, 1.1))
            sc.collection.objects.link(o)


bofurin("BofuKita", -420.0, 230.0, -40.0, 230.0, 4.0)
bofurin("BofuMinami", -420.0, -260.0, -60.0, -260.0, 4.0)
bofurin("BofuHigashi", 470.0, -500.0, 470.0, 500.0, 4.5)

# 遠くの山（夕張の山並み。東へ 25 km ほど、高さ 1000 m ほど）
v, f = [], []
NX = 160
for j in range(2):
    for i in range(NX + 1):
        y = -40000.0 + 80000.0 * i / NX
        hgt = 0 if j == 0 else 600.0 + 450.0 * noise.noise(Vector((y * 0.00012, 0.5, 8.0))) + 250.0 * noise.noise(Vector((y * 0.0005, 1.5, 9.0)))
        v.append((24000.0 + 3000.0 * j + 800.0 * noise.noise(Vector((y * 0.0002, 3.0, 1.0))), y, hgt))
f = [(NX + 1 + i, NX + 1 + i + 1, i + 1, i) for i in range(NX)]
mesh("Yama", v, f, Y.yuki_material("YamaYuki", yuki_depth=1.0, yuki_density=150.0, yuki_grain=0.3, yuki_rough=math.radians(25.0), yuki_glint=0.0))
# 山の手前の、雪の平野の遠く（畑の端から山まで）
mesh("Heiya", [(1500.0, -40000.0, 0.0), (24500.0, -40000.0, 60.0), (24500.0, 40000.0, 60.0), (1500.0, 40000.0, 0.0)], [(0, 1, 2, 3)], M_YUKI)
mesh("HeiyaNishi", [(-40000.0, -40000.0, 0.0), (-1500.0, -40000.0, 0.0), (-1500.0, 40000.0, 0.0), (-40000.0, 40000.0, 0.0)], [(0, 1, 2, 3)], M_YUKI)
mesh("HeiyaKita", [(-1500.0, 1500.0, 0.0), (1500.0, 1500.0, 0.0), (1500.0, 40000.0, 0.0), (-1500.0, 40000.0, 0.0)], [(0, 1, 2, 3)], M_YUKI)
mesh("HeiyaMinami", [(-1500.0, -40000.0, 0.0), (1500.0, -40000.0, 0.0), (1500.0, -1500.0, 0.0), (-1500.0, -1500.0, 0.0)], [(0, 1, 2, 3)], M_YUKI)

# ---------------------------------------------------------------------------
# 雪を積もらせる: 屋根・踏切の機械・架線の梁・欄干
# ---------------------------------------------------------------------------
if use_yuki:
    every = [o for o in sc.collection.objects if o.type == "MESH" and not o.name.startswith(("Hatake", "Michi", "Kokudo", "Tori", "TateTori", "Morido", "Heiya", "Yama", "Bofu"))]
    o = Y.tsumoru(fumikiri_mono, [q for q in every if q not in fumikiri_mono], depth=0.08, res=0.008, slope=60.0, name="YukiFumikiri", material=M_TSUMORU)
    print("雪 踏切", o and len(o.data.polygons))
    def chushin(q):
        vs = [q.matrix_world @ v.co for v in q.data.vertices]
        return sum(vs, Vector()) / len(vs)

    near = [q for q in yane_mono if (chushin(q).xy - Vector((40.0, 0.0))).length < 60.0 or q.name.startswith(("Mise", "Tera"))]
    far = [q for q in yane_mono if q not in near]
    o = Y.tsumoru(near, [q for q in every if q not in near], depth=0.4, res=0.08, slope=62.0, mura=0.1, name="YukiYaneChikaku", material=M_TSUMORU, maximum=40_000_000)
    print("雪 屋根（近く）", o and len(o.data.polygons))
    o = Y.tsumoru(far, [], depth=0.4, res=0.2, slope=62.0, mura=0.1, name="YukiYaneTooku", material=M_TSUMORU, maximum=40_000_000)
    print("雪 屋根（遠く）", o and len(o.data.polygons))
    o = Y.tsumoru(yuki_mono, [], depth=0.06, res=0.03, slope=60.0, name="YukiHari", material=M_TSUMORU, maximum=12_000_000)
    print("雪 梁", o and len(o.data.polygons))

# ---------------------------------------------------------------------------
# 空: 2027 年 1 月 22 日 22 時の満月。場所は石狩平野のまん中（北緯 43.2°、東経 141.8°）
# ---------------------------------------------------------------------------
w = bpy.data.worlds.new("Sora")
sc.world = w
w.use_nodes = True
nt = w.node_tree
sky = nt.nodes.new("ShaderNodeTexSky")
sky.sky_type = "MULTIPLE_SCATTERING"
nt.links.new(sky.outputs["Color"], nt.nodes["Background"].inputs["Color"])
nt.nodes["Background"].inputs["Strength"].default_value = 1.0
blendrt(w, use_moon=True, moon_auto=True, year=2027, month=1, day=22, hour=22.0, utc_offset=9.0, latitude=43.2, longitude=141.8)
blendrt(sc, use_night_eye=True, night_eye=0.5)
# 光柱（段階 74）: 放射冷却で冷え込んだ風の弱い夜に、地面の近く（高さ 100 m まで）に板の形の氷の結晶が水平にそろって浮かぶ。
# 灯と、灯に照らされた雪の上に、光の柱が立つ。結晶はまだらに浮かぶ（段階 75。15% の所に、横 80 m ほどのかたまりで）ので、
# 柱の立つ灯は限られ、柱はところどころでとぎれる。量は平均で 6 /km（かたまりの中で 40 /km）
if use_kouchu:
    blendrt(w, use_kouchu=True, kouchu_density=6.0, kouchu_tilt=0.5, kouchu_bottom=0.0, kouchu_top=100.0, kouchu_range=3000.0,
            kouchu_cover=0.15, kouchu_patch=80.0,
            # 細氷のきらめき（段階 76）: カメラから 30 m までの、向きのばらばらな結晶（径 0.3 mm、1.5 /km。1 L に 26 個）が、灯の光を返して光る点。
            # 段階 79 で、結晶で弱まる光を入れたので 6 /km から減らした（6 /km では見通しが 450 m ほどの、氷霧に近い濃さになり、町の奥がかすむ）。
            # いまは、板と合わせて見通し 1.3 km ほど
            kouchu_kira=1.5, kouchu_kira_size=0.3, kouchu_kira_range=30.0,
            # ハロ（段階 78）: 近い街灯のまわりに、結晶の中を通って曲がった光の点（灯のハロ）が舞う（月は高く、月のハロは画面の外）
            kouchu_halo=True)
# 空気（段階 77）: 放射冷却の夜の、冷えて澄んだ空気（−12 ℃、湿度 85%、乾いた空気の見通し 100 km。冷えた空気は地面の近くの
# 300 m ほどにたまる）。見通しは 50 km ほどで、灯のまわりはにじまない。summer で夏の湿った夜の空気にする（光柱・きらめきもなし）
if summer:
    blendrt(w, use_kouchu=False, use_kuuki=True, kuuki_temp=25.0, kuuki_humidity=90.0, kuuki_vis=25.0, kuuki_top=1000.0, kuuki_radius=20.0)
elif use_kuuki:
    blendrt(w, use_kuuki=True, kuuki_temp=-12.0, kuuki_humidity=85.0, kuuki_vis=100.0, kuuki_top=300.0, kuuki_radius=20.0)

# ---------------------------------------------------------------------------
# カメラ: 道の南の路肩に立って（目の高さ 1.6 m）、踏切越しに東の町を見る
# ---------------------------------------------------------------------------
cam = bpy.data.cameras.new("Cam")
cam.lens = 24.0
cam.clip_end = 50000.0
co = bpy.data.objects.new("Cam", cam)
sc.collection.objects.link(co)
co.location = (-22.0, -2.3, 1.65)
look = Vector((40.0, 3.5, 6.2))
co.rotation_euler = (look - co.location).to_track_quat("-Z", "Y").to_euler()
sc.camera = co
# 絞り F5.6（6 枚羽根）、ピントは踏切。手前に舞う雪はぼける。CLI の --diffraction で、灯に絞りの回折の光芒が付く
cam.dof.use_dof = True
cam.dof.focus_distance = 24.0
cam.dof.aperture_fstop = 5.6
cam.dof.aperture_blades = 6

# 風花: 晴れた夜に、遠くの雲から風で運ばれて舞う雪。小雪（見通し 2 km ほど）の数の密度は、1 m³ に 50 片ほど（見通し V = 3 / (2 n A)）。
# カメラの見る範囲の 25 m までに置く（遠くの片は画素よりずっと小さい）。片は径 3〜8 mm
if "nofuka" not in sys.argv:
    M_HANA = principled("Kazahana", (0.9, 0.9, 0.92), 0.8)
    fw = (look - co.location).normalized()
    fr = fw.cross(Vector((0, 0, 1))).normalized()
    fu = fr.cross(fw)
    tx, ty = math.tan(math.radians(38.0)), math.tan(math.radians(23.0))
    rr = random.Random(5)
    v, f = [], []
    n = 0
    while n < 260000:
        d = 25.0 * rr.random() ** (1.0 / 3.0)
        if d < 0.6:
            continue
        a, b = rr.uniform(-tx, tx) * d, rr.uniform(-ty, ty) * d
        p = co.location + fw * d + fr * a + fu * b
        if p.z < 0.05:
            continue
        r = rr.uniform(0.0015, 0.004)
        q = len(v)
        for e in ((r, 0, 0), (-r, 0, 0), (0, r, 0), (0, -r, 0), (0, 0, r * 0.4), (0, 0, -r * 0.4)):
            v.append((p.x + e[0], p.y + e[1], p.z + e[2]))
        f += [(q, q + 2, q + 4), (q + 2, q + 1, q + 4), (q + 1, q + 3, q + 4), (q + 3, q, q + 4), (q + 2, q, q + 5), (q + 1, q + 2, q + 5), (q + 3, q + 1, q + 5), (q, q + 3, q + 5)]
        n += 1
    mesh("Kazahana", v, f, M_HANA)
sc.view_settings.use_white_balance = True       # 月の光（4100 K）を、わずかに青い白にする
sc.view_settings.white_balance_temperature = 4000.0
sc.view_settings.exposure = 4.9

os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(out_path), compress=True)
print("保存", out_path, "物", len(sc.collection.objects))
