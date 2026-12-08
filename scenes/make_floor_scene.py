# Principled の床を斜めから照らす場面を作り、Cycles でも描く（拡散とスペキュラー層の重ね方の確認用）
# 使い方: Blender --background --factory-startup --python scenes/make_floor_scene.py -- <出力フォルダ> [spp]
# <出力フォルダ>/<名前>.blend と Cycles のリニア画像 <名前>_cycles.exr を書き出す
import bpy, os, sys, math

argv = sys.argv[sys.argv.index("--") + 1:]
outdir = argv[0]
spp = int(argv[1]) if len(argv) > 1 else 512
os.makedirs(outdir, exist_ok=True)

LIGHTS = {
    # 床をかすめるように斜めから照らす
    "spot": dict(kind="SPOT", energy=300.0, loc=(3.0, 2.0, 1.2), target=(0.0, 0.0, 0.0),
                 shadow_soft_size=0.1, spot_size=math.radians(70), spot_blend=0.3),
    "area": dict(kind="AREA", energy=300.0, loc=(-3.0, 2.5, 1.5), target=(0.0, 0.0, 0.0), size=1.0),
}
LEVELS = {"lv0": 0.0, "lv05": 0.5}


def aim(obj, target):
    d = (obj.location - __import__("mathutils").Vector(target))
    obj.rotation_euler = d.to_track_quat("Z", "Y").to_euler()


for lname, lc in LIGHTS.items():
    for vname, level in LEVELS.items():
        bpy.ops.wm.read_factory_settings(use_empty=True)
        s = bpy.context.scene
        s.render.engine = "CYCLES"
        s.render.resolution_x = 480
        s.render.resolution_y = 270
        s.cycles.samples = spp
        s.cycles.use_adaptive_sampling = False
        s.cycles.use_denoising = False
        s.view_settings.view_transform = "Standard"
        prefs = bpy.context.preferences.addons["cycles"].preferences
        prefs.compute_device_type = "METAL"
        prefs.get_devices()
        for d in prefs.devices:
            d.use = d.type == "METAL"
        s.cycles.device = "GPU"

        w = bpy.data.worlds.new("W")
        s.world = w
        w.use_nodes = True
        w.node_tree.nodes["Background"].inputs["Color"].default_value = (0, 0, 0, 1)

        m = bpy.data.materials.new("Floor")
        m.use_nodes = True
        p = m.node_tree.nodes["Principled BSDF"]
        p.inputs["Base Color"].default_value = (0.5, 0.5, 0.5, 1)
        p.inputs["Roughness"].default_value = 0.6
        p.inputs["Specular IOR Level"].default_value = level
        bpy.ops.mesh.primitive_plane_add(size=40)
        bpy.context.object.data.materials.append(m)

        ld = bpy.data.lights.new("L", lc["kind"])
        ld.energy = lc["energy"]
        for k in ("shadow_soft_size", "spot_size", "spot_blend", "size"):
            if k in lc:
                setattr(ld, k, lc[k])
        lo = bpy.data.objects.new("L", ld)
        lo.location = lc["loc"]
        s.collection.objects.link(lo)
        aim(lo, lc["target"])

        cd = bpy.data.cameras.new("C")
        co = bpy.data.objects.new("C", cd)
        co.location = (0.0, -7.0, 1.6)
        s.collection.objects.link(co)
        aim(co, (0.0, 0.0, 0.0))
        s.camera = co

        name = f"{lname}_{vname}"
        bpy.ops.wm.save_as_mainfile(filepath=os.path.join(outdir, name + ".blend"))
        s.render.image_settings.file_format = "OPEN_EXR"
        s.render.image_settings.color_depth = "32"
        s.render.filepath = os.path.join(outdir, name + "_cycles.exr")
        bpy.ops.render.render(write_still=True)
        print("WROTE", name)
