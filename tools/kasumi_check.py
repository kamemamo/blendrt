"""空気の中で何度も散る光（段階 98）の検証: make_kasumi_scene.py の場面の、Cycles の絵（EXR）と blendrt の生データを、全体と 16×16 の区画ごとに比べる。

使い方: Blender -b --factory-startup --python tools/kasumi_check.py -- cycles.exr a.raw [b.raw …]
"""
import sys,bpy,numpy as np
a=sys.argv[sys.argv.index("--")+1:]
def rd(p):
    if p.endswith(".raw"): return np.fromfile(p,np.float32).reshape(64,96,4)[:,:,:3]
    i=bpy.data.images.load(p); i.colorspace_settings.name="Non-Color"; x=np.array(i.pixels[:],np.float32).reshape(64,96,4)[::-1,:,:3]; return x
r=rd(a[0])
for n in a[1:]:
    m=rd(n); print("値",n,"全体",(m.mean((0,1))/r.mean((0,1))).round(4),"区画ごと",*[(m[y:y+16,x:x+16].mean()/r[y:y+16,x:x+16].mean()).round(3) for y in range(0,64,16) for x in range(0,96,16)])
