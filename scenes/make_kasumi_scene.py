# 空気の中で何度も散る光（段階 98）の検証用シーン。同じ場面（地面・柱・鏡・太陽・点光源・青い空）を、(a) 「空気」と、
# (b) 同じ係数（metal.rs の kuuki_uniforms の式）の散乱と吸収のボリュームを入れた球で作り、(b) を Cycles で描く。
# 使い方: Blender -b --factory-startup --python scenes/make_kasumi_scene.py -- 出力a.blend 出力b.blend 見通し（km） 湿度（%） Cycles の spp 出力.exr
# a と b を blendrt で描いた生データ（--rgb --denoise off --raw）を、tools/kasumi_check.py で Cycles の絵と比べる
import bpy,sys,math
a=sys.argv[sys.argv.index("--")+1:]; outa,outb,vis,rh,spp,exr=a[0],a[1],float(a[2])*1000,float(a[3])/100,int(a[4]),a[5]
bpy.ops.wm.read_factory_settings(use_empty=True); s=bpy.context.scene; s.render.engine="CYCLES"; s.render.resolution_x=96; s.render.resolution_y=64
c=s.cycles; c.use_denoising=False; c.blur_glossy=0; c.sample_clamp_indirect=0; c.sample_clamp_direct=0; c.max_bounces=200; c.diffuse_bounces=200; c.glossy_bounces=200; c.transmission_bounces=200; c.volume_bounces=200; c.samples=spp; c.use_adaptive_sampling=False
s.view_settings.view_transform="Standard"
w=bpy.data.worlds.new("W"); s.world=w; w.use_nodes=True; bg=w.node_tree.nodes["Background"]; bg.inputs[0].default_value=(.3,.5,1,1); w.cycles.sampling_method='MANUAL'
def mat(n,col,met=0,ro=1):
    m=bpy.data.materials.new(n); m.use_nodes=True; nt=m.node_tree; nt.nodes.clear(); o=nt.nodes.new("ShaderNodeOutputMaterial"); b=nt.nodes.new("ShaderNodeBsdfGlossy" if met else "ShaderNodeBsdfDiffuse"); b.inputs["Color"].default_value=(*col,1); b.inputs["Roughness"].default_value=0; nt.links.new(b.outputs[0],o.inputs[0]); return m
def add(op,m,**k): op(**k); bpy.context.object.data.materials.append(m); return bpy.context.object
# 球の中に収まる丸い地面・黒い柱・鏡・点光源・太陽
add(bpy.ops.mesh.primitive_circle_add,mat("G",(.5,.4,.3)),radius=90,vertices=64,fill_type='NGON',location=(0,0,0))
for x,y in ((-12,30),(-4,50),(9,20)): add(bpy.ops.mesh.primitive_cube_add,mat("B",(.05,.05,.05)),size=1,location=(x,y,8)).scale=(4,2,16)
k=add(bpy.ops.mesh.primitive_cube_add,mat("K",(.9,.9,.9),1),size=1,location=(17,32,8)); k.scale=(9,.5,16); k.rotation_euler=(0,0,-.5)
l=bpy.data.lights.new("S","SUN"); l.energy=3; l.angle=.02; o=bpy.data.objects.new("S",l); o.rotation_euler=(math.radians(50),0,math.radians(120)); s.collection.objects.link(o)
l=bpy.data.lights.new("P","POINT"); l.energy=20000; l.shadow_soft_size=.3; l.color=(1,.6,.3); o=bpy.data.objects.new("P",l); o.location=(2,28,5); s.collection.objects.link(o)
cd=bpy.data.cameras.new("C"); co=bpy.data.objects.new("C",cd); s.collection.objects.link(co); s.camera=co; co.location=(0,0,2); co.rotation_euler=(math.radians(96),0,0); cd.lens=24
g=w.bl_system_properties_get(do_create=True); g["blendrt"]=dict(use_kuuki=True,kuuki_temp=15.0,kuuki_humidity=rh*100,kuuki_vis=vis/1000,kuuki_top=1000.0,kuuki_radius=.1)
bpy.ops.wm.save_as_mainfile(filepath=outa)
del g["blendrt"]
br=13.2e-6*(520/550)**4.08; dry=max(3.912/vis-br,0); f=((1-rh)/.6)**-.6 if rh>.4 else 1; gg=.6+.1*(1-1/f)
X=[550/q for q in (612,549,465)]; sc=[br*x**4.08+.9*dry*f*x**1.3 for x in X]; ab=[.1*dry*x for x in X]
bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=7,radius=100,location=(0,0,2)); o=bpy.context.object
m=bpy.data.materials.new("V"); m.use_nodes=True; nt=m.node_tree; nt.nodes.clear(); O=nt.nodes.new("ShaderNodeOutputMaterial"); A=nt.nodes.new("ShaderNodeAddShader"); S=nt.nodes.new("ShaderNodeVolumeScatter"); B=nt.nodes.new("ShaderNodeVolumeAbsorption")
S.inputs["Color"].default_value=(*[q/max(sc) for q in sc],1); S.inputs["Density"].default_value=max(sc); S.inputs["Anisotropy"].default_value=gg
# 吸収の係数は 密度 × (1 − 色)
B.inputs["Color"].default_value=(*[1-q/max(ab)*.5 for q in ab],1); B.inputs["Density"].default_value=max(ab)*2
nt.links.new(S.outputs[0],A.inputs[0]); nt.links.new(B.outputs[0],A.inputs[1]); nt.links.new(A.outputs[0],O.inputs["Volume"]); o.data.materials.append(m)
bpy.ops.wm.save_as_mainfile(filepath=outb)
p=bpy.context.preferences.addons["cycles"].preferences; p.compute_device_type="METAL"; p.get_devices(); [setattr(d,"use",True) for d in p.devices]; c.device="GPU"
s.render.image_settings.file_format="OPEN_EXR"; s.render.image_settings.color_depth="32"; s.render.filepath=exr; bpy.ops.render.render(write_still=True)
