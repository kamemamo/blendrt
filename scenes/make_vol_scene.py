"""場所で変わるボリューム（段階 81）の検証用シーン。

使い方:
  Blender --background --factory-startup --python scenes/make_vol_scene.py -- out.blend [absorb|emit|furnace|kumo] [key=値 ...]

どれも原点の 2 m の立方体のボリュームで、密度は Object 座標の
  σ(x, y, z) = A · ((1 + sin(k·y + 2x + 3z)) / 2)^p   （k = 2π / 周期）
の薄い層の重なり（既定で A = 3 /m、周期 0.1 m、p = 8。山の幅は 1 cm ほどで、歩幅 5 cm のレイマーチングでは刻めない）。
カメラは −y から +y を見る正射影（幅 2.2 m、128×128、画素のフィルターはほぼ点）。

absorb: Volume Absorption（黒）。後ろの y = 3 に光る板（放射輝度 1）。画素の値は exp(−∫σ dy)（tools/vol_check.py で比べる）
emit: 発光だけのボリューム（Emission、強さ σ）。背景は黒。画素の値は ∫σ dy
furnace: 白い Volume Scatter（異方性 0.3）。ワールドは一様な白（強さ 1）、Volume Bounces 256。画素の値はどこも 1（炉の試験）
kumo: 時間を測る雲（Noise Texture の密度の Principled Volume、太陽の光）
homog: 一様なボリューム（Principled Volume、密度 1.5）を太陽で照らす（段階 80 の版と同じ絵になるかを確かめる）
phase: 位相関数を Cycles と比べる場面（段階 82）。一様な白い Volume Scatter（密度 dens、既定 1）の立方体を、
  斜め後ろからの太陽で照らして透視のカメラで見る（ワールドは黒）。sun=太陽の向きの角度（°。既定 150 = 斜め後ろ、90 = 横）
key=値: amp（A）、period（周期 m）、power（p）、step（Volume Step Rate）。
  furnace と phase で、ph=hg|ff|draine|rayleigh|mie（Volume Scatter の位相関数）、g=（異方性）、alpha=、ior=、back=（後方散乱の割合）、
  diam=（水滴の直径 µm）、dens=（一様な密度。furnace でも付ければ模様の代わりにこの密度）
"""
import math
import sys

import bpy

argv = sys.argv[sys.argv.index("--") + 1:]
out = argv[0]
mode = argv[1] if len(argv) > 1 else "absorb"
opt = dict(a.split("=", 1) for a in argv[2:] if "=" in a)
amp = float(opt.get("amp", 3.0))
period = float(opt.get("period", 0.1))
power = float(opt.get("power", 8.0))

bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.view_settings.view_transform = "Standard"
sc.render.engine = "CYCLES"
sc.cycles.filter_width = 0.01
sc.cycles.volume_step_rate = float(opt.get("step", 1.0))
sc.cycles.volume_bounces = 256 if mode == "furnace" else 8
sc.cycles.max_bounces = 256 if mode == "furnace" else 12
sc.cycles.transparent_max_bounces = 64
# クランプなし（前方に鋭い位相関数では、明るい点を切ると暗くなる）
sc.cycles.sample_clamp_direct = 0.0
sc.cycles.sample_clamp_indirect = 0.0

w = bpy.data.worlds.new("World")
sc.world = w
w.use_nodes = True
bg = w.node_tree.nodes["Background"]
bg.inputs["Color"].default_value = (1, 1, 1, 1) if mode == "furnace" else (0, 0, 0, 1) if mode == "phase" else ((0.02, 0.03, 0.05, 1) if mode in ("kumo", "homog") else (0, 0, 0, 1))
bg.inputs["Strength"].default_value = 1.0

cam = bpy.data.objects.new("Camera", bpy.data.cameras.new("Camera"))
sc.collection.objects.link(cam)
sc.camera = cam
if mode == "phase":
    sc.render.resolution_x, sc.render.resolution_y = 160, 120
    cam.location = (0.0, -6.0, 0.0)
    cam.rotation_euler = (math.radians(90.0), 0.0, 0.0)
    cam.data.lens = 40.0
elif mode in ("kumo", "homog"):
    sc.render.resolution_x, sc.render.resolution_y = 480, 270
    cam.location = (0.0, -5.0, 0.6)
    cam.rotation_euler = (math.radians(85.0), 0.0, 0.0)
    cam.data.lens = 35.0
else:
    sc.render.resolution_x, sc.render.resolution_y = 128, 128
    cam.data.type = "ORTHO"
    cam.data.ortho_scale = 2.2
    cam.location = (0.0, -5.0, 0.0)
    cam.rotation_euler = (math.radians(90.0), 0.0, 0.0)

bpy.ops.mesh.primitive_cube_add(size=2.0, location=(0.0, 0.0, 0.0))
box = bpy.context.active_object
box.name = "Volume"
m = bpy.data.materials.new("Vol")
m.use_nodes = True
nt = m.node_tree
nt.nodes.clear()
mo = nt.nodes.new("ShaderNodeOutputMaterial")


def field():
    """A · ((1 + sin(k·y + 2x + 3z)) / 2)^p"""
    tc = nt.nodes.new("ShaderNodeTexCoord")
    sep = nt.nodes.new("ShaderNodeSeparateXYZ")
    nt.links.new(tc.outputs["Object"], sep.inputs[0])

    def math_node(op, a, b=None):
        n = nt.nodes.new("ShaderNodeMath")
        n.operation = op
        for i, v in enumerate((a, b)):
            if v is None:
                continue
            if isinstance(v, (int, float)):
                n.inputs[i].default_value = v
            else:
                nt.links.new(v, n.inputs[i])
        return n.outputs[0]

    k = 2.0 * math.pi / period
    ph = math_node("ADD", math_node("ADD", math_node("MULTIPLY", sep.outputs["Y"], k), math_node("MULTIPLY", sep.outputs["X"], 2.0)),
                   math_node("MULTIPLY", sep.outputs["Z"], 3.0))
    v = math_node("MULTIPLY", math_node("ADD", math_node("SINE", ph), 1.0), 0.5)
    return math_node("MULTIPLY", math_node("POWER", v, power), amp)


if mode == "absorb":
    ab = nt.nodes.new("ShaderNodeVolumeAbsorption")
    ab.inputs["Color"].default_value = (0, 0, 0, 1)
    nt.links.new(field(), ab.inputs["Density"])
    nt.links.new(ab.outputs[0], mo.inputs["Volume"])
    # 後ろの光る板
    bpy.ops.mesh.primitive_plane_add(size=6.0, location=(0.0, 3.0, 0.0), rotation=(math.radians(90.0), 0.0, 0.0))
    pm = bpy.data.materials.new("Ita")
    pm.use_nodes = True
    pn = pm.node_tree.nodes
    pn.clear()
    em = pn.new("ShaderNodeEmission")
    em.inputs["Strength"].default_value = 1.0
    po = pn.new("ShaderNodeOutputMaterial")
    pm.node_tree.links.new(em.outputs[0], po.inputs["Surface"])
    bpy.context.active_object.data.materials.append(pm)
elif mode == "emit":
    em = nt.nodes.new("ShaderNodeEmission")
    em.inputs["Color"].default_value = (1, 1, 1, 1)
    nt.links.new(field(), em.inputs["Strength"])
    nt.links.new(em.outputs[0], mo.inputs["Volume"])
elif mode in ("furnace", "phase"):
    vs = nt.nodes.new("ShaderNodeVolumeScatter")
    vs.inputs["Color"].default_value = (1, 1, 1, 1)
    vs.phase = {"hg": "HENYEY_GREENSTEIN", "ff": "FOURNIER_FORAND", "draine": "DRAINE", "rayleigh": "RAYLEIGH", "mie": "MIE"}[opt.get("ph", "hg")]
    # 位相関数で使わない入力は見えない（名前で引けない）ので、あるものだけに入れる
    for name, key, dv in (("Anisotropy", "g", 0.3), ("Alpha", "alpha", 0.5), ("IOR", "ior", 1.33), ("Backscatter", "back", 0.1), ("Diameter", "diam", 20.0)):
        for sock in vs.inputs:
            if sock.name == name:
                sock.default_value = float(opt.get(key, dv))
    if "dens" in opt or mode == "phase":
        vs.inputs["Density"].default_value = float(opt.get("dens", 1.0))
    else:
        nt.links.new(field(), vs.inputs["Density"])
    nt.links.new(vs.outputs[0], mo.inputs["Volume"])
    if mode == "phase":
        sun = bpy.data.objects.new("Sun", bpy.data.lights.new("Sun", "SUN"))
        sun.data.energy = 3.0
        sun.data.angle = math.radians(0.5)
        # 太陽の光の進む向き（−Z が光の向き）を、カメラの視線（+y）から sun° だけ傾ける
        a = math.radians(float(opt.get("sun", 150.0)))
        d = (math.sin(a) * 0.8, -math.cos(a), math.sin(a) * 0.6)   # 光の来る向き（物から太陽へ）
        sun.rotation_euler = (math.atan2(math.hypot(d[0], d[1]), d[2]), 0.0, math.atan2(d[1], d[0]) + math.radians(90.0))
        sc.collection.objects.link(sun)
elif mode == "homog":
    pv = nt.nodes.new("ShaderNodeVolumePrincipled")
    pv.inputs["Density"].default_value = 1.5
    pv.inputs["Color"].default_value = (0.9, 0.7, 0.5, 1)
    pv.inputs["Anisotropy"].default_value = 0.4
    nt.links.new(pv.outputs[0], mo.inputs["Volume"])
    sun = bpy.data.objects.new("Sun", bpy.data.lights.new("Sun", "SUN"))
    sun.data.energy = 4.0
    sun.rotation_euler = (math.radians(50.0), 0.0, math.radians(40.0))
    sc.collection.objects.link(sun)
else:
    # 雲: Noise Texture の密度（ふちを球で落とす）
    tc = nt.nodes.new("ShaderNodeTexCoord")
    nz = nt.nodes.new("ShaderNodeTexNoise")
    nz.inputs["Scale"].default_value = 3.0
    nz.inputs["Detail"].default_value = 8.0
    nt.links.new(tc.outputs["Object"], nz.inputs["Vector"])
    ln = nt.nodes.new("ShaderNodeVectorMath")
    ln.operation = "LENGTH"
    nt.links.new(tc.outputs["Object"], ln.inputs[0])
    cr = nt.nodes.new("ShaderNodeMapRange")
    cr.inputs["From Min"].default_value = 0.55
    cr.inputs["From Max"].default_value = 0.7
    nt.links.new(nz.outputs["Fac"], cr.inputs["Value"])
    fall = nt.nodes.new("ShaderNodeMapRange")
    fall.inputs["From Min"].default_value = 1.0
    fall.inputs["From Max"].default_value = 0.6
    nt.links.new(ln.outputs["Value"], fall.inputs["Value"])
    mul = nt.nodes.new("ShaderNodeMath")
    mul.operation = "MULTIPLY"
    nt.links.new(cr.outputs[0], mul.inputs[0])
    nt.links.new(fall.outputs[0], mul.inputs[1])
    dm = nt.nodes.new("ShaderNodeMath")
    dm.operation = "MULTIPLY"
    dm.inputs[1].default_value = amp * 10.0
    nt.links.new(mul.outputs[0], dm.inputs[0])
    pv = nt.nodes.new("ShaderNodeVolumePrincipled")
    pv.inputs["Anisotropy"].default_value = 0.5
    nt.links.new(dm.outputs[0], pv.inputs["Density"])
    nt.links.new(pv.outputs[0], mo.inputs["Volume"])
    sun = bpy.data.objects.new("Sun", bpy.data.lights.new("Sun", "SUN"))
    sun.data.energy = 4.0
    sun.data.angle = math.radians(1.0)
    sun.rotation_euler = (math.radians(50.0), 0.0, math.radians(40.0))
    sc.collection.objects.link(sun)
box.data.materials.append(m)

bpy.ops.wm.save_as_mainfile(filepath=out)
print("saved", out)
