# 水滴の霧（段階 99）の試しの絵と検証用シーン。使い方: Blender -b --factory-startup --python scenes/make_kiri_scene.py -- 種類 出力.blend
# むら（段階 100）: 出力の後に「強さ 大きさ(m) 風の速さ(m/s) 風の向き(°) フレーム」を付ける。例: tani 出力.blend 1 300 3 0 1
# 種類: tani（谷にたまる朝の霧）/ yoru（灯の並ぶ霧の夜道）/ niji（日を背にした白虹）
import bpy,sys,math,random
from mathutils import Vector
kind,out=sys.argv[sys.argv.index("--")+1:][:2]
bpy.ops.wm.read_factory_settings(use_empty=True); s=bpy.context.scene; s.render.engine="CYCLES"; s.render.resolution_x,s.render.resolution_y=640,360; s.view_settings.view_transform="AgX"; c=s.cycles; c.blur_glossy=0
w=bpy.data.worlds.new("W"); s.world=w; w.use_nodes=True; nt=w.node_tree; bg=nt.nodes["Background"]
def mat(n,col,r=.9,em=0):
    m=bpy.data.materials.new(n); m.use_nodes=True; p=m.node_tree.nodes["Principled BSDF"]; p.inputs["Base Color"].default_value=(*col,1); p.inputs["Roughness"].default_value=r
    if em: p.inputs["Emission Color"].default_value=(1,.75,.45,1); p.inputs["Emission Strength"].default_value=em
    return m
cd=bpy.data.cameras.new("C"); co=bpy.data.objects.new("C",cd); s.collection.objects.link(co); s.camera=co; cd.clip_end=1e6
k=dict(use_kuuki=True,kuuki_temp=8.0,kuuki_humidity=85.0,kuuki_vis=100.0,kuuki_top=1500.0,kuuki_radius=30.0,use_kiri=True,kiri_size=15.0,kiri_spread=.1)
random.seed(5)
def sky(el,rot):
    sk=nt.nodes.new("ShaderNodeTexSky"); sk.sky_type="MULTIPLE_SCATTERING"; sk.sun_elevation=math.radians(el); sk.sun_rotation=math.radians(rot); nt.links.new(sk.outputs[0],bg.inputs[0]); bg.inputs[1].default_value=.12
if kind=="tani":
    sky(9,55); k.update(kiri_vis=250.0,kiri_top=150.0,kiri_soft=60.0); G=mat("Yama",(.035,.06,.025))
    import mathutils.noise as N
    n=420; S=9000; v=[]; f=[]
    for j in range(n+1):
        for i in range(n+1):
            x=(i/n-.5)*S*1.3; y=j/n*S; p=Vector((x/1500,y/1500,3.1)); z=N.ridged_multi_fractal(p,1.0,2.1,6,1.0,2.0)*230-190; z=max(z,0)+(y/S)*120; v.append((x,y,z if y>250 else min(z,30)))
    for j in range(n):
        for i in range(n): a=j*(n+1)+i; f.append((a,a+1,a+n+2,a+n+1))
    me=bpy.data.meshes.new("Y"); me.from_pydata(v,[],f); me.materials.append(G); [setattr(p,"use_smooth",True) for p in me.polygons]; s.collection.objects.link(bpy.data.objects.new("Y",me))
    co.location=(0,-200,330); co.rotation_euler=(math.radians(84),0,0); cd.lens=38
elif kind=="yoru":
    bg.inputs[0].default_value=(.02,.03,.06,1); bg.inputs[1].default_value=.02; k.update(kiri_vis=70.0,kiri_top=60.0,kiri_soft=30.0,kuuki_radius=2.0,kiri_size=12.0,kiri_spread=.04)
    bpy.ops.mesh.primitive_plane_add(size=600); bpy.context.object.data.materials.append(mat("Michi",(.06,.06,.065),.35)); P=mat("Hashira",(.03,.03,.03),.5); E=mat("Akari",(0,0,0),.5,2500)
    for i in range(7):
        for sx in (-1,1):
            x,y=sx*4.5,9+i*15
            bpy.ops.mesh.primitive_cylinder_add(radius=.06,depth=5,location=(x,y,2.5)); bpy.context.object.data.materials.append(P)
            bpy.ops.mesh.primitive_uv_sphere_add(radius=.09,segments=20,ring_count=12,location=(x,y,5.1)); bpy.context.object.data.materials.append(E)
    for x,y in ((1.2,17),):
        bpy.ops.mesh.primitive_uv_sphere_add(radius=1,location=(x,y,.8)); o=bpy.context.object; o.scale=(.27,.2,.8); o.data.materials.append(P); bpy.ops.mesh.primitive_uv_sphere_add(radius=.13,location=(x,y,1.68)); bpy.context.object.data.materials.append(P)
    co.location=(-.5,0,1.6); co.rotation_euler=(math.radians(93),0,math.radians(-2)); cd.lens=30; s.view_settings.exposure=.5
else:
    # 日はカメラの真後ろ（高さ 12°）。画面の中央下が太陽と反対の点。暗い木立の前に薄い霧
    sky(14,180); k.update(kiri_vis=400.0,kiri_top=60.0,kiri_soft=20.0,kiri_size=30.0,kiri_spread=.04)
    bpy.ops.mesh.primitive_plane_add(size=20000); bpy.context.object.data.materials.append(mat("Kusa",(.03,.05,.015)))
    M=mat("Ki",(.012,.02,.01))
    for i in range(260):
        x=random.uniform(-500,500); y=random.uniform(280,420); h=random.uniform(18,34); bpy.ops.mesh.primitive_cone_add(vertices=9,radius1=h*.22,radius2=0,depth=h,location=(x,y,h/2)); bpy.context.object.data.materials.append(M)
    co.location=(0,0,3); co.rotation_euler=(math.radians(96),0,0); cd.lens=16
A=[float(v) for v in sys.argv[sys.argv.index("--")+3:]]
if A:
    k.update(kiri_mura=A[0],kiri_mura_size=A[1],kiri_wind=A[2],kiri_wind_dir=math.radians(A[3])); s.frame_end=100000; s.frame_set(int(A[4]))
g=w.bl_system_properties_get(do_create=True); g["blendrt"]=k; bpy.ops.wm.save_as_mainfile(filepath=out)
