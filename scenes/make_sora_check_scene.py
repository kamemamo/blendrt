# 青空の偏り（段階 123）の検証用シーンをまとめて作る。答えとの比べは tools/sora_check.py（この中から呼ばれる）
# 使い方: Blender -b --factory-startup --python scenes/make_sora_check_scene.py -- 出力フォルダ
# s_*: 空だけ（Multiple Scattering・Preetham・薄明・月夜）、a_*: 空気で散る光（太陽・点光源・空）、r_*: 粗い金属の床に映る空
import bpy,sys,math
from mathutils import Vector
W=sys.argv[-1]
def base(name,sky=None,el=20,w_props=None,floor=None,lamp=None,cam=((0,0,2),-35,160)):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    s=bpy.context.scene; s.render.engine="CYCLES"; s.render.resolution_x=s.render.resolution_y=48
    c=s.cycles; c.samples=64; c.blur_glossy=0; c.sample_clamp_indirect=0; c.sample_clamp_direct=0; c.max_bounces=0 if floor in(None,"black") else 1; c.filter_width=.01
    s.view_settings.view_transform="Raw"
    w=bpy.data.worlds.new("w"); s.world=w; w.use_nodes=True; nt=w.node_tree; bg=[n for n in nt.nodes if n.type=="BACKGROUND"][0]
    if sky:
        t=nt.nodes.new("ShaderNodeTexSky"); t.sky_type=sky; e,a=math.radians(el),math.radians(30)
        if sky in("PREETHAM","HOSEK_WILKIE"): t.sun_direction=(math.sin(a)*math.cos(e),math.cos(a)*math.cos(e),math.sin(e)); t.turbidity=3
        else: t.sun_disc=False; t.sun_elevation=e; t.sun_rotation=a
        nt.links.new(t.outputs[0],bg.inputs[0]); bg.inputs[1].default_value=1
    else: bg.inputs[0].default_value=(0,0,0,1)
    if w_props: w.bl_system_properties_get(do_create=True)["blendrt"]=w_props
    cd=bpy.data.cameras.new("c"); o=bpy.data.objects.new("c",cd); s.collection.objects.link(o); s.camera=o; cd.lens=36; cd.clip_end=1e6
    e,a=math.radians(cam[1]),math.radians(cam[2]); d=Vector((math.cos(e)*math.cos(a),math.cos(e)*math.sin(a),math.sin(e)))
    o.location=cam[0]; o.rotation_euler=d.to_track_quat("-Z","Y").to_euler()
    if floor is None: bpy.ops.mesh.primitive_plane_add(size=.01,location=(0,0,-50))
    else:
        bpy.ops.mesh.primitive_plane_add(size=20000); m=bpy.data.materials.new("m"); m.use_nodes=True; nt=m.node_tree; nt.nodes.clear(); ou=nt.nodes.new("ShaderNodeOutputMaterial")
        if floor=="black": g=nt.nodes.new("ShaderNodeBsdfDiffuse"); g.inputs[0].default_value=(0,0,0,1)
        else:
            g=nt.nodes.new("ShaderNodeBsdfMetallic"); g.distribution="GGX"; g.fresnel_type="PHYSICAL_CONDUCTOR"; g.inputs["Roughness"].default_value=floor
            g.inputs["IOR"].default_value=(2.9,2.9,2.6); g.inputs["Extinction"].default_value=(3.1,2.9,2.8)
        nt.links.new(g.outputs[0],ou.inputs[0]); bpy.context.object.data.materials.append(m)
    if lamp:
        L=bpy.data.lights.new("l",lamp[0]); L.energy=lamp[1]; ob=bpy.data.objects.new("l",L); s.collection.objects.link(ob)
        if lamp[0]=="SUN": L.angle=0; ob.rotation_euler=Vector(lamp[2]).to_track_quat("Z","Y").to_euler()
        else: L.shadow_soft_size=0; ob.location=lamp[2]
    bpy.ops.wm.save_as_mainfile(filepath=f"{W}/{name}.blend")
base("s_multi","MULTIPLE_SCATTERING"); base("s_preet","PREETHAM")
base("s_twi","MULTIPLE_SCATTERING",-6,dict(use_twilight=True,moon_auto=False))
base("s_moon","MULTIPLE_SCATTERING",30,dict(use_moon=True,moon_auto=False,moon_age=14.8,stars=0.0,glow=0.0))
k=dict(use_kuuki=True,kuuki_temp=15.0,kuuki_humidity=30.0,kuuki_vis=300.0,kuuki_top=1000.0,kuuki_radius=1.0)
C=((0,0,500),-30,160)
sd=(math.cos(math.radians(40))*math.cos(math.radians(60)),math.cos(math.radians(40))*math.sin(math.radians(60)),math.sin(math.radians(40)))
base("a_sun",None,0,k,"black",("SUN",1000.0,sd),C)
base("a_pt",None,0,k,"black",("POINT",1e9,(-300,40,420)),C)
base("a_sky","MULTIPLE_SCATTERING",20,k,"black",None,C)
base("r_4","MULTIPLE_SCATTERING",20,None,.4)
base("r_15","MULTIPLE_SCATTERING",20,None,.15)
