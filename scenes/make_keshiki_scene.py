# 空気に散る空と太陽の光（段階 97）の検証用シーン: 0.8〜20 km 先に並んだ山に、Sky Texture と「空気」。
# 使い方: Blender -b --factory-startup --python scenes/make_keshiki_scene.py -- 出力.blend 見通し（km。0 = 空気なし） 湿度（%） [ichi]
# ichi: 一様な空だけの場面（tools/kuuki_sky_check.py の数値積分と比べる。乾いた空気の見通しは 0.1、湿度は 30 にする）
import bpy,sys,math,random
from mathutils import Vector
a=sys.argv[sys.argv.index("--")+1:]; out,vis,hum=a[0],float(a[1]),float(a[2]); ichi=len(a)>3
bpy.ops.wm.read_factory_settings(use_empty=True); s=bpy.context.scene; s.render.engine="CYCLES"; s.render.resolution_x,s.render.resolution_y=(64,64) if ichi else (640,360)
c=s.cycles; c.use_denoising=False; c.blur_glossy=0; c.sample_clamp_indirect=0; c.sample_clamp_direct=0; s.view_settings.view_transform="Standard" if ichi else "AgX"
w=bpy.data.worlds.new("W"); s.world=w; w.use_nodes=True; nt=w.node_tree; bg=nt.nodes["Background"]
g=w.bl_system_properties_get(do_create=True); g["blendrt"]=dict(use_kuuki=vis>0,kuuki_temp=15.0,kuuki_humidity=hum,kuuki_vis=max(vis,0.1),kuuki_top=100.0 if ichi else 1500.0,kuuki_radius=.1 if ichi else 40.0)
cd=bpy.data.cameras.new("C"); co=bpy.data.objects.new("C",cd); s.collection.objects.link(co); s.camera=co; cd.clip_end=1e6
if ichi:
    c.max_bounces=0   # 数値積分は 1 回散乱なので、何度も散る光（段階 98）を止める
    bg.inputs[0].default_value=(1,1,1,1); co.location=(0,0,2); co.rotation_euler=(math.radians(110),0,0); cd.lens=30
    bpy.ops.mesh.primitive_plane_add(size=.01,location=(0,-30,2))   # 三角形のない場面は描けないので、見えない所に 1 枚
else:
    sk=nt.nodes.new("ShaderNodeTexSky"); sk.sky_type="MULTIPLE_SCATTERING"; sk.sun_elevation=math.radians(25); sk.sun_rotation=math.radians(60); nt.links.new(sk.outputs[0],bg.inputs[0]); bg.inputs[1].default_value=.1
    def mat(n,col):
        m=bpy.data.materials.new(n); m.use_nodes=True; p=m.node_tree.nodes["Principled BSDF"]; p.inputs["Base Color"].default_value=(*col,1); p.inputs["Roughness"].default_value=.9; return m
    M=mat("Yama",(.05,.09,.03)); random.seed(3)
    bpy.ops.mesh.primitive_plane_add(size=80000); bpy.context.object.data.materials.append(mat("No",(.12,.14,.06)))
    for j,(d,h) in enumerate(((800,60),(2000,160),(5000,420),(11000,900),(20000,1700))):
        n=240; v=[]; f=[]; ph=[random.random()*6.28 for _ in range(7)]
        for i in range(n+1):
            x=(i/n-.5)*d*2.2; z=h*(.55+sum(math.sin(i/n*6.28*(k+1.3)*1.3+ph[k])*.32/(k+1) for k in range(7))); v+=[(x,d,-5),(x,d+h*1.2,max(z,0))]
        for i in range(n): f.append((2*i,2*i+2,2*i+3,2*i+1))
        me=bpy.data.meshes.new("Y%d"%j); me.from_pydata(v,[],f); me.materials.append(M); s.collection.objects.link(bpy.data.objects.new("Y%d"%j,me))
    co.location=(0,0,40); co.rotation_euler=(math.radians(91.5),0,0); cd.lens=35
bpy.ops.wm.save_as_mainfile(filepath=out)
