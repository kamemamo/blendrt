# 光源の単位合わせ用のシーンを作り、Cycles でも描画する
# 使い方: Blender --background --factory-startup --python scenes/make_calib.py -- <出力フォルダ>
import bpy, os, sys, math, time

argv = sys.argv[sys.argv.index("--") + 1:]
outdir = argv[0]
os.makedirs(outdir, exist_ok=True)

CASES = {
    "point":      dict(kind="POINT", energy=100.0, loc=(0, 0, 3), rot=(0, 0, 0), shadow_soft_size=0.0),
    "point_r":    dict(kind="POINT", energy=100.0, loc=(0, 0, 3), rot=(0, 0, 0), shadow_soft_size=0.5),
    "spot":       dict(kind="SPOT", energy=100.0, loc=(0, 0, 3), rot=(0, 0, 0), shadow_soft_size=0.0, spot_size=math.radians(60), spot_blend=0.5),
    "sun":        dict(kind="SUN", energy=1.0, loc=(0, 0, 3), rot=(0, 0, 0), angle=0.0),
    "sun_wide":   dict(kind="SUN", energy=1.0, loc=(0, 0, 3), rot=(20, 0, 0), angle=math.radians(20)),
    "area":       dict(kind="AREA", energy=100.0, loc=(0, 0, 3), rot=(0, 0, 0), size=1.0),
    "area_disk":  dict(kind="AREA", energy=100.0, loc=(0, 0, 3), rot=(0, 0, 0), size=1.5, shape="DISK"),
    "emit":       None,
}

for name, c in CASES.items():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    s = bpy.context.scene
    s.render.engine = "CYCLES"
    s.render.resolution_x = 256
    s.render.resolution_y = 256
    s.cycles.samples = 256
    s.cycles.use_adaptive_sampling = False
    s.cycles.use_denoising = False
    s.view_settings.view_transform = "Standard"
    s.render.image_settings.file_format = "PNG"
    prefs = bpy.context.preferences.addons["cycles"].preferences
    prefs.compute_device_type = "METAL"
    prefs.get_devices()
    for d in prefs.devices:
        d.use = d.type == "METAL"
    s.cycles.device = "GPU"

    w = bpy.data.worlds.new("W")
    w.color = (0, 0, 0)
    s.world = w
    w.use_nodes = True
    w.node_tree.nodes["Background"].inputs["Color"].default_value = (0, 0, 0, 1)

    m = bpy.data.materials.new("Grey")
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    p.inputs["Base Color"].default_value = (0.5, 0.5, 0.5, 1)
    p.inputs["Roughness"].default_value = 1.0
    p.inputs["Specular IOR Level"].default_value = 0.0
    bpy.ops.mesh.primitive_plane_add(size=20)
    bpy.context.object.data.materials.append(m)

    if c is None:
        # 発光する板（下向き）
        e = bpy.data.materials.new("E")
        e.use_nodes = True
        nt = e.node_tree
        nt.nodes.remove(nt.nodes["Principled BSDF"])
        em = nt.nodes.new("ShaderNodeEmission")
        em.inputs["Strength"].default_value = 5.0
        nt.links.new(em.outputs[0], nt.nodes["Material Output"].inputs["Surface"])
        bpy.ops.mesh.primitive_plane_add(size=1.0, location=(0, 0, 3), rotation=(math.pi, 0, 0))
        bpy.context.object.data.materials.append(e)
    else:
        ld = bpy.data.lights.new("L", c["kind"])
        ld.energy = c["energy"]
        for k in ("shadow_soft_size", "spot_size", "spot_blend", "angle", "size", "shape"):
            if k in c:
                setattr(ld, k, c[k])
        lo = bpy.data.objects.new("L", ld)
        lo.location = c["loc"]
        lo.rotation_euler = [math.radians(a) for a in c["rot"]]
        s.collection.objects.link(lo)

    cd = bpy.data.cameras.new("C")
    cd.type = "ORTHO"
    cd.ortho_scale = 8.0
    co = bpy.data.objects.new("C", cd)
    co.location = (0, 0, 10)
    s.collection.objects.link(co)
    s.camera = co

    bl = os.path.join(outdir, f"{name}.blend")
    bpy.ops.wm.save_as_mainfile(filepath=bl, compress=False)
    s.render.filepath = os.path.join(outdir, f"{name}_cycles.png")
    t0 = time.time()
    bpy.ops.render.render(write_still=True)
    print("done", name, time.time() - t0)
