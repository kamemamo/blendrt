# 段階 12（BSDF の残り）の検証用シーン。
# 異方性（Principled・Glossy・Metallic・Glass、既定の接線と UV の接線、場所で変わる回転）、
# 薄膜（誘電体・金属・ガラス）、シーン（Principled と Sheen BSDF）、Oren-Nayar（Diffuse Roughness）、
# Metallic BSDF（F82 と Physical Conductor）、F82 のエッジティント、色つきガラスを球に並べる。
# 使い方: Blender --background --factory-startup --python scenes/make_bsdf_scene.py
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
    return m, m.node_tree


def principled(name, **inputs):
    m, nt = new_mat(name)
    b = nt.nodes["Principled BSDF"]
    for k, v in inputs.items():
        b.inputs[k].default_value = v
    return m, nt, b


def replace_bsdf(name, idname, **inputs):
    m, nt = new_mat(name)
    old = nt.nodes["Principled BSDF"]
    out = nt.nodes["Material Output"]
    nt.nodes.remove(old)
    b = nt.nodes.new(idname)
    for k, v in inputs.items():
        b.inputs[k].default_value = v
    nt.links.new(b.outputs[0], out.inputs["Surface"])
    return m, nt, b


mats = []

# 1 行目: 異方性
m, nt, b = principled("AnisoDefault", **{"Base Color": (0.9, 0.9, 0.92, 1), "Metallic": 1.0, "Roughness": 0.35,
                                         "Anisotropic": 0.8})
mats.append(m)
m, nt, b = principled("AnisoUV", **{"Base Color": (0.95, 0.7, 0.35, 1), "Metallic": 1.0, "Roughness": 0.35,
                                    "Anisotropic": 0.8, "Anisotropic Rotation": 0.25})
t = nt.nodes.new("ShaderNodeTangent")
t.direction_type = "UV_MAP"
nt.links.new(t.outputs["Tangent"], b.inputs["Tangent"])
mats.append(m)
m, nt, b = replace_bsdf("GlossyAniso", "ShaderNodeBsdfAnisotropic",
                        **{"Color": (0.85, 0.85, 0.9, 1), "Roughness": 0.35, "Anisotropy": 0.7})
mats.append(m)
m, nt, b = replace_bsdf("GlossyGGXNeg", "ShaderNodeBsdfAnisotropic",
                        **{"Color": (0.9, 0.6, 0.2, 1), "Roughness": 0.3, "Anisotropy": -0.7})
b.distribution = "GGX"
mats.append(m)
m, nt, b = replace_bsdf("MetallicF82", "ShaderNodeBsdfMetallic", **{"Roughness": 0.25, "Anisotropy": 0.5})
b.fresnel_type = "F82"
mats.append(m)
m, nt, b = replace_bsdf("MetallicConductor", "ShaderNodeBsdfMetallic", **{"Roughness": 0.2})
b.fresnel_type = "PHYSICAL_CONDUCTOR"
b.inputs["IOR"].default_value = (0.27, 0.68, 1.32)      # 銅
b.inputs["Extinction"].default_value = (3.61, 2.62, 2.29)
mats.append(m)

# 2 行目: 薄膜・ガラス・シーン
mats.append(principled("FilmDielectric", **{"Base Color": (0.05, 0.08, 0.2, 1), "Roughness": 0.15,
                                            "Thin Film Thickness": 500.0, "Thin Film IOR": 1.33})[0])
mats.append(principled("FilmMetal", **{"Base Color": (0.8, 0.8, 0.8, 1), "Metallic": 1.0, "Roughness": 0.1,
                                       "Thin Film Thickness": 350.0, "Thin Film IOR": 1.5})[0])
mats.append(principled("FilmGlass", **{"Base Color": (1, 1, 1, 1), "Roughness": 0.05, "Transmission Weight": 1.0,
                                       "Thin Film Thickness": 600.0, "Thin Film IOR": 1.4})[0])
m, nt, b = replace_bsdf("GlassAniso", "ShaderNodeBsdfGlass",
                        **{"Color": (0.6, 0.9, 0.75, 1), "Roughness": 0.3, "Anisotropy": 0.6})
mats.append(m)
mats.append(principled("SheenPrincipled", **{"Base Color": (0.35, 0.03, 0.05, 1), "Roughness": 0.6,
                                             "Sheen Weight": 1.0, "Sheen Roughness": 0.3,
                                             "Sheen Tint": (1, 1, 1, 1)})[0])
m, nt, b = replace_bsdf("SheenNode", "ShaderNodeBsdfSheen", **{"Color": (0.9, 0.5, 0.7, 1), "Roughness": 0.3})
mats.append(m)

# 3 行目: Oren-Nayar・エッジティント・色つきガラス・場所で変わる異方性
mats.append(principled("RoughDiffuse", **{"Base Color": (0.8, 0.4, 0.15, 1), "Diffuse Roughness": 1.0,
                                          "Specular IOR Level": 0.0})[0])
m, nt, b = replace_bsdf("DiffuseRough", "ShaderNodeBsdfDiffuse", **{"Color": (0.3, 0.6, 0.8, 1), "Roughness": 0.6})
mats.append(m)
mats.append(principled("EdgeTint", **{"Base Color": (0.95, 0.75, 0.3, 1), "Metallic": 1.0, "Roughness": 0.2,
                                      "Specular Tint": (0.3, 0.5, 1.0, 1)})[0])
mats.append(principled("GreenGlass", **{"Base Color": (0.3, 0.8, 0.4, 1), "Roughness": 0.0, "Transmission Weight": 1.0,
                                        "Specular Tint": (1.0, 0.6, 0.6, 1)})[0])
m, nt, b = principled("AnisoNoise", **{"Base Color": (0.8, 0.82, 0.85, 1), "Metallic": 1.0, "Roughness": 0.3})
nz = nt.nodes.new("ShaderNodeTexNoise")
nz.inputs["Scale"].default_value = 3.0
nt.links.new(nz.outputs["Fac"], b.inputs["Anisotropic Rotation"])
nt.links.new(nz.outputs["Fac"], b.inputs["Anisotropic"])
mats.append(m)
m, nt, b = principled("SheenCoat", **{"Base Color": (0.1, 0.2, 0.4, 1), "Roughness": 0.5, "Sheen Weight": 0.8,
                                      "Sheen Roughness": 0.6, "Sheen Tint": (1.0, 0.9, 0.6, 1),
                                      "Diffuse Roughness": 0.5, "Coat Weight": 0.5})
mats.append(m)

for i, mat in enumerate(mats):
    x = (i % 6 - 2.5) * 2.4
    y = (i // 6) * 2.6
    bpy.ops.mesh.primitive_uv_sphere_add(segments=64, ring_count=32, radius=1.0, location=(x, y, 0))
    ob = bpy.context.object
    bpy.ops.object.shade_smooth()
    ob.data.materials.append(mat)

# 床・光・カメラ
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
bpy.ops.wm.save_as_mainfile(filepath=os.path.join(here, "bsdf.blend"))
print("saved", os.path.join(here, "bsdf.blend"))
