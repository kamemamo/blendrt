# 段階 28（n 角形の三角形への分け方を Blender と同じにする）の検証用シーン。
# 分け方の違いが絵に出るように、スムーズな n 角形（法線の補間が三角形で変わる）と、平らでない n 角形・
# 四角形（三角形ごとの向きで陰影が変わる）を並べる。凹んだ形・一直線に並ぶ頂点・ねじれた四角形も入れる。
# 使い方: Blender --background --factory-startup --python scenes/make_ngon_scene.py
import bpy, os, math, random

here = os.path.dirname(os.path.abspath(__file__))
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x = 1280
sc.render.resolution_y = 720
sc.cycles.samples = 256
sc.view_settings.view_transform = "AgX"
rnd = random.Random(7)


def mat(name, color, rough=0.25):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = color
    b.inputs["Roughness"].default_value = rough
    return m


mats = [
    mat("Red", (0.8, 0.2, 0.15, 1)),
    mat("Green", (0.2, 0.65, 0.3, 1)),
    mat("Blue", (0.15, 0.3, 0.8, 1)),
    mat("Gold", (0.85, 0.6, 0.15, 1), 0.15),
]


def make(name, verts, faces, i, smooth):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    me.update()
    for p in me.polygons:
        p.use_smooth = smooth
    ob = bpy.data.objects.new(name, me)
    sc.collection.objects.link(ob)
    ob.location.x = (i % 4 - 1.5) * 3.0
    ob.location.y = (i // 4) * 3.2
    ob.data.materials.append(mats[i % len(mats)])
    return ob


def prism(outline, z0, ztop):
    """xy の輪郭（反時計回り）を柱にする。ztop(x, y) は上の面の高さ"""
    n = len(outline)
    verts = [(x, y, z0) for x, y in outline] + [(x, y, ztop(x, y)) for x, y in outline]
    faces = [list(range(n))[::-1], list(range(n, 2 * n))]
    faces += [[k, (k + 1) % n, n + (k + 1) % n, n + k] for k in range(n)]
    return verts, faces


def circle(n, r, phase=0.0):
    return [(r * math.cos(phase + k * math.tau / n), r * math.sin(phase + k * math.tau / n)) for k in range(n)]


i = 0
# 1. スムーズな 32 角柱（ふたが n 角形。ふたの縁の法線は側面と混ざるので、三角形の分け方で陰影が変わる）
v, f = prism(circle(32, 1.0), -0.7, lambda x, y: 0.7)
make("Cyl32", v, f, i, True); i += 1

# 2. 平らでない 48 角形 1 枚（フラット。三角形ごとの向きがそのまま見える）
pts = circle(48, 1.2)
make("WavyDisc", [(x, y, 0.3 * math.sin(3 * math.atan2(y, x)) + 0.1 * x) for x, y in pts], [list(range(48))], i, False); i += 1

# 3. スムーズな 12 角の星の柱（凹んだ 24 角形）
star = [((1.1 if k % 2 == 0 else 0.5) * math.cos(k * math.pi / 12), (1.1 if k % 2 == 0 else 0.5) * math.sin(k * math.pi / 12)) for k in range(24)]
v, f = prism(star, -0.5, lambda x, y: 0.5)
make("StarPrism", v, f, i, True); i += 1

# 4. 歯車（凹んだ 40 角形）で、上の面が平らでない（側面の四角形もねじれる）
gear = []
for k in range(10):
    a = k * math.tau / 10
    for da, r in ((-0.2, 0.7), (-0.12, 1.15), (0.12, 1.15), (0.2, 0.7)):
        gear.append((r * math.cos(a + da), r * math.sin(a + da)))
v, f = prism(gear, -0.5, lambda x, y: 0.4 + 0.25 * math.cos(2 * math.atan2(y, x)))
make("Gear", v, f, i, True); i += 1

# 5. 辺の途中に一直線に並ぶ頂点のある箱（上下が 16 角形。スムーズなので分け方が陰影に出る）
sq = []
for s in range(4):
    for t in range(4):
        u = -1.0 + 0.5 * t
        sq.append([(u, -1.0), (1.0, u), (-u, 1.0), (-1.0, -u)][s])
v, f = prism(sq, -0.5, lambda x, y: 0.5 + 0.15 * x * y)
make("CollinearBox", v, f, i, True); i += 1

# 6. ねじれた四角形の格子（フラット。凹んだ四角形も入れて 1-3 で分ける場合を作る）
N = 7
verts = []
for yy in range(N):
    for xx in range(N):
        x, y = -1.2 + 2.4 * xx / (N - 1), -1.2 + 2.4 * yy / (N - 1)
        if 0 < xx < N - 1 and 0 < yy < N - 1:
            x += rnd.uniform(-0.15, 0.15)
            y += rnd.uniform(-0.15, 0.15)
        verts.append((x, y, rnd.uniform(-0.25, 0.25)))
faces = [[yy * N + xx, yy * N + xx + 1, (yy + 1) * N + xx + 1, (yy + 1) * N + xx] for yy in range(N - 1) for xx in range(N - 1)]
# 凹んだ四角形: いくつかの面の 1 つの角を対角線の向こうまで寄せる
for k in (8, 17, 26):
    a, b, c, d = faces[k]
    pa, pc = verts[a], verts[c]
    verts[c] = (pa[0] + 0.3 * (pc[0] - pa[0]), pa[1] + 0.3 * (pc[1] - pa[1]), pc[2])
make("TwistedGrid", verts, faces, i, False); i += 1

# 7. スムーズな L 字の柱（上の面が x で傾いて平らでない）
L = [(-1.0, -1.0), (1.0, -1.0), (1.0, -0.3), (-0.3, -0.3), (-0.3, 1.0), (-1.0, 1.0)]
v, f = prism(L, -0.5, lambda x, y: 0.5 + 0.2 * x * x - 0.15 * y)
make("LSmooth", v, f, i, True); i += 1

# 8. 櫛の形（凹んだ 62 角形 1 枚、平らでない。フラット）
comb = [(-1.2, -0.9), (1.2, -0.9)]
for k in range(15):
    x0 = 1.2 - k * 0.16
    comb += [(x0, 0.9), (x0 - 0.08, 0.9), (x0 - 0.08, -0.4 + 0.3 * math.sin(k)), (x0 - 0.16, -0.4 + 0.3 * math.sin(k))]
comb[-1] = (-1.2, comb[-1][1])
make("Comb", [(x, y, 0.25 * math.sin(2.5 * x) * (y + 1.0)) for x, y in comb], [list(range(len(comb)))], i, False); i += 1

# 床・光・カメラ
bpy.ops.mesh.primitive_plane_add(size=60, location=(0, 0, -1.1))
floor = bpy.context.object
fm = bpy.data.materials.new("Floor")
fm.use_nodes = True
fm.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.5, 0.5, 0.5, 1)
floor.data.materials.append(fm)
bpy.ops.object.light_add(type="SUN", rotation=(math.radians(45), math.radians(15), math.radians(35)))
bpy.context.object.data.energy = 3.0
w = bpy.data.worlds.new("World")
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.35, 0.4, 0.5, 1)
sc.world = w
bpy.ops.object.camera_add(location=(0, -6.2, 6.0), rotation=(math.radians(52), 0, 0))
cam = bpy.context.object
cam.data.lens = 24
sc.camera = cam
bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "ngon.blend"))
print("saved", os.path.join(here, "ngon.blend"))
