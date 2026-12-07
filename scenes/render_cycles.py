# Cycles(Metal GPU)で参考画像を出し、時間を測るスクリプト
# 使い方: Blender --background scenes/test.blend --python scenes/render_cycles.py -- out.png 256 [denoise]
import bpy, sys, time

argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
out = argv[0] if argv else "/tmp/cycles.png"
spp = int(argv[1]) if len(argv) > 1 else 256
denoise = len(argv) > 2 and argv[2] == "denoise"

prefs = bpy.context.preferences.addons["cycles"].preferences
prefs.compute_device_type = "METAL"
prefs.get_devices()
for d in prefs.devices:
    d.use = d.type == "METAL"

s = bpy.context.scene
s.cycles.device = "GPU"
s.cycles.samples = spp
s.cycles.use_adaptive_sampling = False
s.cycles.use_denoising = denoise
s.render.filepath = out
s.render.image_settings.file_format = "PNG"

# 1 回目はカーネルの読み込みを含むので捨て、2 回目を計測する
t0 = time.time()
bpy.ops.render.render(write_still=False)
t1 = time.time()
bpy.ops.render.render(write_still=True)
t2 = time.time()
print(f"CYCLES_TIME first={t1 - t0:.3f} s  warm={t2 - t1:.3f} s  spp={spp} denoise={denoise}")
