# 段階 13（Mix / Add Shader を BSDF の和にする）の検証用シーン。
# 拡散と光沢、金属とガラス、場所で変わる係数（ノイズ・Fresnel・Layer Weight）、Add Shader、発光・透明との混合、
# 入れ子の混合、法線の違う BSDF の混合、SSS・コート・導体の混合、葉が多すぎるときの近似を球に並べる。
# 使い方: Blender --background --factory-startup --python scenes/make_mix_scene.py
import bpy, os, math

here = os.path.dirname(os.path.abspath(__file__))
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x = 1280
sc.render.resolution_y = 720
sc.cycles.samples = 256
sc.view_settings.view_transform = "AgX"


def new_mat(name):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.remove(nt.nodes["Principled BSDF"])
    return m, nt


def node(nt, idname, **inputs):
    n = nt.nodes.new(idname)
    for k, v in inputs.items():
        n.inputs[k].default_value = v
    return n


def out(nt, sock):
    nt.links.new(sock, nt.nodes["Material Output"].inputs["Surface"])


def mix(nt, a, b, fac=0.5):
    m = nt.nodes.new("ShaderNodeMixShader")
    if isinstance(fac, float):
        m.inputs["Fac"].default_value = fac
    else:
        nt.links.new(fac, m.inputs["Fac"])
    nt.links.new(a, m.inputs[1])
    nt.links.new(b, m.inputs[2])
    return m.outputs[0]


def add(nt, a, b):
    m = nt.nodes.new("ShaderNodeAddShader")
    nt.links.new(a, m.inputs[0])
    nt.links.new(b, m.inputs[1])
    return m.outputs[0]


def diffuse(nt, c, r=0.0):
    return node(nt, "ShaderNodeBsdfDiffuse", Color=c, Roughness=r).outputs[0]


def glossy(nt, c, r):
    return node(nt, "ShaderNodeBsdfAnisotropic", Color=c, Roughness=r).outputs[0]


mats = []

# 1 行目: 定数の係数
m, nt = new_mat("DiffGloss")
out(nt, mix(nt, diffuse(nt, (0.8, 0.15, 0.1, 1)), glossy(nt, (0.9, 0.9, 0.9, 1), 0.15), 0.5))
mats.append(m)
m, nt = new_mat("MetalGlass")
gold = node(nt, "ShaderNodeBsdfPrincipled", **{"Base Color": (1.0, 0.75, 0.3, 1), "Metallic": 1.0, "Roughness": 0.2}).outputs[0]
glass = node(nt, "ShaderNodeBsdfGlass", Color=(0.8, 0.95, 1.0, 1), Roughness=0.0, IOR=1.5).outputs[0]
out(nt, mix(nt, gold, glass, 0.5))
mats.append(m)
m, nt = new_mat("AddDiffGloss")
out(nt, add(nt, diffuse(nt, (0.1, 0.3, 0.6, 1)), glossy(nt, (0.5, 0.5, 0.5, 1), 0.3)))
mats.append(m)
m, nt = new_mat("EmitDiff")
em = node(nt, "ShaderNodeEmission", Color=(1.0, 0.5, 0.1, 1), Strength=3.0).outputs[0]
out(nt, mix(nt, em, diffuse(nt, (0.2, 0.7, 0.3, 1)), 0.7))
mats.append(m)
m, nt = new_mat("TranspNested")
tr = node(nt, "ShaderNodeBsdfTransparent").outputs[0]
inner = mix(nt, diffuse(nt, (0.9, 0.8, 0.2, 1)), glossy(nt, (0.9, 0.9, 0.9, 1), 0.05), 0.4)
out(nt, mix(nt, tr, inner, 0.6))
mats.append(m)
m, nt = new_mat("DiffRefract")
rf = node(nt, "ShaderNodeBsdfRefraction", Color=(1, 1, 1, 1), Roughness=0.1, IOR=1.45).outputs[0]
out(nt, mix(nt, diffuse(nt, (0.6, 0.3, 0.7, 1)), rf, 0.5))
mats.append(m)

# 2 行目: 場所で変わる係数
m, nt = new_mat("NoiseMix")
nz = node(nt, "ShaderNodeTexNoise", Scale=4.0)
metal = node(nt, "ShaderNodeBsdfPrincipled", **{"Base Color": (0.9, 0.9, 0.92, 1), "Metallic": 1.0, "Roughness": 0.1}).outputs[0]
out(nt, mix(nt, diffuse(nt, (0.15, 0.25, 0.7, 1)), metal, nz.outputs["Fac"]))
mats.append(m)
m, nt = new_mat("FresnelMix")
fr = node(nt, "ShaderNodeFresnel", IOR=1.5)
out(nt, mix(nt, diffuse(nt, (0.7, 0.1, 0.1, 1)), glossy(nt, (1, 1, 1, 1), 0.05), fr.outputs[0]))
mats.append(m)
m, nt = new_mat("LayerWeightMix")
lw = node(nt, "ShaderNodeLayerWeight", Blend=0.3)
out(nt, mix(nt, diffuse(nt, (0.1, 0.5, 0.4, 1), 0.5), glossy(nt, (0.95, 0.8, 0.5, 1), 0.2), lw.outputs["Facing"]))
mats.append(m)
m, nt = new_mat("NoiseNested")
nz = node(nt, "ShaderNodeTexNoise", Scale=2.5)
wv = node(nt, "ShaderNodeTexWave", Scale=3.0)
a = mix(nt, diffuse(nt, (0.8, 0.8, 0.8, 1)), glossy(nt, (0.9, 0.3, 0.1, 1), 0.25), nz.outputs["Fac"])
sheen = node(nt, "ShaderNodeBsdfSheen", Color=(0.3, 0.5, 1.0, 1), Roughness=0.3).outputs[0]
b = mix(nt, sheen, node(nt, "ShaderNodeBsdfGlass", Color=(1, 1, 1, 1), Roughness=0.2).outputs[0], 0.5)
out(nt, mix(nt, a, b, wv.outputs["Fac"]))
mats.append(m)
m, nt = new_mat("BumpMix")
nz = node(nt, "ShaderNodeTexNoise", Scale=12.0)
bump = node(nt, "ShaderNodeBump", Strength=0.6)
nt.links.new(nz.outputs["Fac"], bump.inputs["Height"])
d = node(nt, "ShaderNodeBsdfDiffuse", Color=(0.75, 0.6, 0.45, 1))
nt.links.new(bump.outputs["Normal"], d.inputs["Normal"])
out(nt, mix(nt, d.outputs[0], glossy(nt, (0.9, 0.9, 0.9, 1), 0.08), 0.35))
mats.append(m)
m, nt = new_mat("TexAlphaMix")
ck = node(nt, "ShaderNodeTexChecker", Scale=6.0, Color1=(1, 1, 1, 1), Color2=(0, 0, 0, 1))
p = node(nt, "ShaderNodeBsdfPrincipled", **{"Base Color": (0.9, 0.4, 0.1, 1), "Roughness": 0.4})
nt.links.new(ck.outputs["Fac"], p.inputs["Alpha"])
out(nt, mix(nt, p.outputs[0], glossy(nt, (0.8, 0.8, 0.9, 1), 0.2), 0.3))
mats.append(m)

# 3 行目: Principled どうし・SSS・コート・導体・葉が多い場合
m, nt = new_mat("SSSGloss")
ss = node(nt, "ShaderNodeBsdfPrincipled", **{"Base Color": (0.9, 0.6, 0.5, 1), "Subsurface Weight": 1.0,
                                           "Subsurface Radius": (1.0, 0.4, 0.2), "Subsurface Scale": 0.3}).outputs[0]
out(nt, mix(nt, ss, glossy(nt, (1, 1, 1, 1), 0.1), 0.3))
mats.append(m)
m, nt = new_mat("CoatDiff")
ct = node(nt, "ShaderNodeBsdfPrincipled", **{"Base Color": (0.05, 0.1, 0.4, 1), "Roughness": 0.5, "Coat Weight": 1.0,
                                           "Coat Roughness": 0.02}).outputs[0]
out(nt, mix(nt, ct, diffuse(nt, (0.9, 0.9, 0.5, 1)), 0.5))
mats.append(m)
m, nt = new_mat("ConductorDiff")
mt = node(nt, "ShaderNodeBsdfMetallic", Roughness=0.2)
mt.fresnel_type = "PHYSICAL_CONDUCTOR"
mt.inputs["IOR"].default_value = (0.27, 0.68, 1.32)
mt.inputs["Extinction"].default_value = (3.61, 2.62, 2.29)
out(nt, mix(nt, mt.outputs[0], diffuse(nt, (0.2, 0.2, 0.2, 1)), 0.4))
mats.append(m)
m, nt = new_mat("PrincipledPair")
pa = node(nt, "ShaderNodeBsdfPrincipled", **{"Base Color": (0.8, 0.2, 0.5, 1), "Roughness": 0.7, "IOR": 1.3}).outputs[0]
pb = node(nt, "ShaderNodeBsdfPrincipled", **{"Base Color": (0.1, 0.1, 0.1, 1), "Roughness": 0.05, "IOR": 2.0,
                                           "Specular IOR Level": 1.0}).outputs[0]
out(nt, mix(nt, pa, pb, 0.5))
mats.append(m)
m, nt = new_mat("AddEmitMix")
em = node(nt, "ShaderNodeEmission", Color=(0.2, 0.6, 1.0, 1), Strength=1.5).outputs[0]
out(nt, add(nt, mix(nt, diffuse(nt, (0.6, 0.6, 0.6, 1)), glossy(nt, (0.9, 0.7, 0.4, 1), 0.3), 0.5), em))
mats.append(m)
m, nt = new_mat("NineLeaves")
cols = [(0.9, 0.1, 0.1, 1), (0.1, 0.9, 0.1, 1), (0.1, 0.1, 0.9, 1), (0.9, 0.9, 0.1, 1), (0.1, 0.9, 0.9, 1),
        (0.9, 0.1, 0.9, 1), (0.5, 0.5, 0.5, 1), (0.9, 0.5, 0.1, 1), (0.3, 0.1, 0.6, 1)]
s = diffuse(nt, cols[0])
for i, c in enumerate(cols[1:]):
    s = mix(nt, s, glossy(nt, c, 0.3) if i % 2 else diffuse(nt, c), 1.0 / (i + 2))
out(nt, s)
mats.append(m)

for i, mat in enumerate(mats):
    x = (i % 6 - 2.5) * 2.4
    y = (i // 6) * 2.6
    bpy.ops.mesh.primitive_uv_sphere_add(segments=64, ring_count=32, radius=1.0, location=(x, y, 0))
    ob = bpy.context.object
    bpy.ops.object.shade_smooth()
    ob.data.materials.append(mat)

# 床・光・カメラ（bsdf.blend と同じ）
bpy.ops.mesh.primitive_plane_add(size=60, location=(0, 0, -1.0))
floor = bpy.context.object
fm = bpy.data.materials.new("Floor")
fm.use_nodes = True
fm.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.35, 0.35, 0.35, 1)
floor.data.materials.append(fm)
bpy.ops.object.light_add(type="SUN", rotation=(math.radians(50), math.radians(10), math.radians(30)))
bpy.context.object.data.energy = 2.5
bpy.context.object.data.angle = math.radians(3)
bpy.ops.object.light_add(type="AREA", location=(-6, -4, 6))
a = bpy.context.object
a.data.energy = 1500
a.data.size = 1.5
a.rotation_euler = (math.radians(40), math.radians(-35), 0)
bpy.ops.object.light_add(type="POINT", location=(6, -3, 4))
bpy.context.object.data.energy = 800
bpy.context.object.data.shadow_soft_size = 0.3
w = bpy.data.worlds.new("World")
w.use_nodes = True
w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.25, 0.3, 0.4, 1)
sc.world = w
bpy.ops.object.camera_add(location=(0, -10.0, 8.5), rotation=(math.radians(57), 0, 0))
cam = bpy.context.object
cam.data.lens = 30
sc.camera = cam
for o in sc.objects:
    o.select_set(False)
bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "mix.blend"))
print("saved", os.path.join(here, "mix.blend"))
