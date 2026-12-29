"""モーションブラー（段階 122）の検証用の場面。同じ場面を Cycles と Utsuroi（アドオン）で描いて比べる。

  Blender -b --factory-startup -P scenes/make_motion_check_scene.py -- <場面> <CYCLES|BLENDRT> <spp> <出力.exr> [設定=値 …]

場面: trans（平行移動） start・end（露光の始まり・終わりが今のフレーム） curve（シャッターの曲線） rot（回転と鏡像） scale（拡大縮小）
  emit（動く発光面） glass（ガラスの球） def（シェイプキーでの変形） defn（ジオメトリノードでの変形） cam・camrot（カメラ） inst（コレクションの
  インスタンス） tex（テクスチャの座標） sss aobev（AO とベベル） vol volhet（ボリューム） tree（灯が多いとき） dof（ボケ） cli（F カーブの種類）
設定: mb=0（ブラーなし） shutter=1.0（フレーム） save=<.blend>（CLI で描くために保存） interp=BEZIER share=1（分担） ph=<光子の数>（glass） pull=1（ピント送り）
"""
import bpy, sys, math, os
a=sys.argv[sys.argv.index('--')+1:]
name,engine,spp,out=a[0],a[1],int(a[2]),a[3]
opts=dict(x.split('=') for x in a[4:])
bpy.ops.wm.read_factory_settings(use_empty=False)
if engine=='BLENDRT': bpy.ops.preferences.addon_enable(module="bl_ext.user_default.blendrt")
for o in list(bpy.data.objects): bpy.data.objects.remove(o)
s=bpy.context.scene
def mat(n,c,emit=0,rough=0.6,metal=0,trans=0):
    m=bpy.data.materials.new(n); m.use_nodes=True; b=m.node_tree.nodes['Principled BSDF']
    b.inputs['Base Color'].default_value=(*c,1); b.inputs['Roughness'].default_value=rough; b.inputs['Metallic'].default_value=metal
    b.inputs['Transmission Weight'].default_value=trans
    if emit: b.inputs['Emission Color'].default_value=(*c,1); b.inputs['Emission Strength'].default_value=emit
    return m
def lin(o):
    ad=o.animation_data
    if not ad: return
    act=ad.action
    for l in act.layers:
        for st in l.strips:
            for cb in st.channelbags:
                for f in cb.fcurves:
                    for k in f.keyframe_points: k.interpolation=opts.get('interp','LINEAR')
def key(o,path,vals):
    for f,v in vals: setattr(o,path,v); o.keyframe_insert(path,frame=f)
    lin(o)
bpy.ops.mesh.primitive_plane_add(size=20); fl=bpy.context.object; fl.data.materials.append(mat('floor',(.7,.7,.7)))
bpy.ops.mesh.primitive_plane_add(size=20,location=(0,5,0),rotation=(math.pi/2,0,0)); bpy.context.object.data.materials.append(mat('wall',(.5,.55,.6)))
bpy.ops.object.light_add(type='AREA',location=(-3,-3,5),rotation=(math.radians(40),0,math.radians(-40))); bpy.context.object.data.energy=0 if name=='emit' else 500; bpy.context.object.data.size=1.5
s.world.use_nodes=True
bg=[n for n in s.world.node_tree.nodes if n.type=='BACKGROUND'][0]; bg.inputs['Color'].default_value=(1,1,1,1); bg.inputs['Strength'].default_value=0.02 if name=='emit' else 0.2
bpy.ops.object.camera_add(location=(0,-7,2.5),rotation=(math.radians(78),0,0)); cam=bpy.context.object; s.camera=cam
def cube(loc,m,scale=(1,1,1)):
    bpy.ops.mesh.primitive_cube_add(size=1,location=loc); o=bpy.context.object; o.scale=scale; o.data.materials.append(m); return o
if name in('trans','all','start','end','curve'):
    o=cube((-1,0,.6),mat('red',(.8,.1,.1))); key(o,'location',[(0,(-2,0,.6)),(2,(0,0,.6))])
    if name=='curve': key(o,'location',[(0,(-3,0,.6)),(2,(3,0,.6))])
if name in('rot','all'):
    o=cube((1.5,0,1.5),mat('green',(.1,.6,.2),rough=.25),(2.4,.2,.3)); key(o,'rotation_euler',[(0,(0,-1.2,0)),(2,(0,1.2,0))])
    o=cube((-1.8,1,1),mat('blue',(.1,.2,.8),metal=1,rough=.2),(.4,.4,1.6)); o.scale=(-.4,.4,1.6); key(o,'rotation_euler',[(0,(0,0,0)),(2,(0.5,0,2.4))])
if name=='scale':
    o=cube((0,0,1),mat('red',(.8,.1,.1)),(1,1,1)); key(o,'scale',[(0,(.5,.5,.5)),(2,(2,1,1.5))]); key(o,'rotation_euler',[(0,(0,0,0)),(2,(0,.8,.8))])
if name=='emit':
    bpy.ops.mesh.primitive_uv_sphere_add(radius=.25,location=(0,0,1)); o=bpy.context.object; o.data.materials.append(mat('em',(1,.7,.4),emit=20)); key(o,'location',[(0,(-2,1,.5)),(2,(2,-1,2.0))])
    o=cube((0,1,1.6),mat('em2',(.4,.7,1),emit=10),(.2,.2,.2)); key(o,'scale',[(0,(.1,.1,.1)),(2,(.6,.6,.6))])
    cube((1,0,.5),mat('w',(.7,.7,.7)))
if name in('def','defn'):
    bpy.ops.mesh.primitive_uv_sphere_add(radius=.9,location=(0,0,1.2),segments=48,ring_count=24); o=bpy.context.object; bpy.ops.object.shade_smooth(); o.data.materials.append(mat('r',(.8,.3,.1),rough=.3))
    if name=='def':
        o.shape_key_add(name='b'); k=o.shape_key_add(name='k')
        for v,c in zip(o.data.vertices,k.data): c.co=(v.co.x*1.8+.3*math.sin(4*v.co.z),v.co.y*.6,v.co.z*.5)
        k.value=0; k.keyframe_insert('value',frame=0); k.value=1; k.keyframe_insert('value',frame=2)
    else:
        m=o.modifiers.new('w','WAVE'); m.height=.5; m.speed=.5; m.width=.8; m.narrowness=2
if name in('cam','camrot'):
    cube((-1.2,0,.6),mat('red',(.8,.1,.1))); cube((1.2,2,1),mat('g',(.1,.6,.2)),(.6,.6,2))
    if name=='cam': key(cam,'location',[(0,(-.6,-7,2.5)),(2,(.6,-6,2.7))])
    else: key(cam,'rotation_euler',[(0,(math.radians(78),0,.1)),(2,(math.radians(74),.25,-.1))])
if name=='glass':
    bpy.ops.mesh.primitive_uv_sphere_add(radius=.7,location=(0,0,1),segments=64,ring_count=32); o=bpy.context.object; bpy.ops.object.shade_smooth(); o.data.materials.append(mat('gl',(1,1,1),rough=0,trans=1)); key(o,'location',[(0,(-1,0,1)),(2,(1,0,1.4))])
    cube((-.3,2.5,1),mat('red',(.8,.1,.1)))
if name=='inst':
    c=bpy.data.collections.new('c'); 
    o=cube((0,0,0),mat('red',(.8,.1,.1)),(.5,.5,.5)); 
    for cc in list(o.users_collection): cc.objects.unlink(o)
    c.objects.link(o)
    for i in range(5):
        e=bpy.data.objects.new(f'e{i}',None); s.collection.objects.link(e); e.instance_type='COLLECTION'; e.instance_collection=c
        key(e,'location',[(0,(i-2.4,i*.4,.5)),(2,(i-2.0,i*.4,.5+.3*i))]); key(e,'rotation_euler',[(0,(0,0,0)),(2,(0,0,.4*i))])
def nodes(m):
    t=m.node_tree; return t,t.nodes,t.links,t.nodes['Principled BSDF']
def spin(o):
    key(o,'rotation_euler',[(0,(0,0,-.6)),(2,(.5,.3,.9))]); key(o,'location',[(0,(o.location.x-.4,0,1)),(2,(o.location.x+.4,0,1.2))])
if name=='tex':
    for i,co in enumerate(('Object','Generated','Normal')):
        m=mat(co,(1,1,1)); t,N,K,b=nodes(m); c=N.new('ShaderNodeTexCoord'); ck=N.new('ShaderNodeTexNoise' if i==1 else 'ShaderNodeTexChecker'); ck.inputs['Scale'].default_value=3
        if co=='Normal': vm=N.new('ShaderNodeVectorMath'); vm.operation='ADD' if opts.get('neg') else 'ABSOLUTE'; K.new(c.outputs[co],vm.inputs[0]); K.new(vm.outputs[0],b.inputs['Base Color'])
        else: K.new(c.outputs[co],ck.inputs['Vector']); K.new(ck.outputs['Color' if i!=1 else 0],b.inputs['Base Color'])
        if co=='Object':
            n=N.new('ShaderNodeTexNoise'); n.inputs['Scale'].default_value=6; K.new(c.outputs[co],n.inputs['Vector']); bu=N.new('ShaderNodeBump'); bu.inputs['Distance'].default_value=.1; K.new(n.outputs[0],bu.inputs['Height']); K.new(bu.outputs[0],b.inputs['Normal'])
        o=cube(((i-1)*1.7,0,1),m); spin(o)
if name=='sss':
    m=mat('s',(.8,.4,.3)); b=m.node_tree.nodes['Principled BSDF']; b.inputs['Subsurface Weight'].default_value=1; b.inputs['Subsurface Radius'].default_value=(1,.4,.2); b.inputs['Subsurface Scale'].default_value=.4
    spin(cube((-1,0,1),m)); 
    m=m.copy(); m.node_tree.nodes['Principled BSDF'].subsurface_method='BURLEY'; spin(cube((1,0,1),m))
if name=='aobev':
    m=mat('ao',(1,1,1)); t,N,K,b=nodes(m); a_=N.new('ShaderNodeAmbientOcclusion'); a_.only_local=True; a_.inputs['Distance'].default_value=.6; a_.inside=True; K.new(a_.outputs['AO'],b.inputs['Base Color']); spin(cube((-1,0,1),m))
    m=mat('be',(.6,.6,.6),rough=.2); t,N,K,b=nodes(m); a_=N.new('ShaderNodeBevel'); a_.samples=8; a_.inputs['Radius'].default_value=.2; K.new(a_.outputs[0],b.inputs['Normal']); spin(cube((1,0,1),m))
if name in('vol','volhet'):
    m=bpy.data.materials.new('v'); m.use_nodes=True; N,K=m.node_tree.nodes,m.node_tree.links; N.remove(N['Principled BSDF']); v=N.new('ShaderNodeVolumePrincipled'); v.inputs['Density'].default_value=2; K.new(v.outputs[0],N['Material Output'].inputs['Volume'])
    if name=='volhet':
        n=N.new('ShaderNodeTexNoise'); K.new(n.outputs[0],v.inputs['Density'])
    spin(cube((0,0,1),m,(1.4,1,1)))
if name=='tree':
    import random; random.seed(3)
    for i in range(14):
        l=bpy.data.lights.new('p','POINT'); l.energy=15; l.shadow_soft_size=.05; o=bpy.data.objects.new('p',l); o.location=(random.uniform(-4,4),random.uniform(-2,4),random.uniform(.5,3)); s.collection.objects.link(o)
    o=cube((0,-.5,1.2),mat('em',(1,.7,.4),emit=8),(.3,.3,.3)); key(o,'location',[(0,(-2,-.5,1)),(2,(2,-.5,1.5))])
    cube((1,0,.5),mat('w',(.7,.7,.7)))
if name=='dof':
    s.world.node_tree.nodes
    for i in range(3):
        bpy.ops.mesh.primitive_uv_sphere_add(radius=.04,location=(i-1,3,1.5)); o=bpy.context.object; o.data.materials.append(mat('em%d'%i,(1,.7,.4),emit=300)); key(o,'location',[(0,(i-1.3,3,1.3)),(2,(i-.7,3,1.3+i*.5))])
    cube((0,-3,1),mat('red',(.8,.1,.1)),(.5,.5,2)); cam.data.dof.use_dof=True; cam.data.dof.focus_distance=4; cam.data.dof.aperture_fstop=.4
    key(cam,'location',[(0,(-.2,-7,2.5)),(2,(.2,-7,2.5))])
def ipo(o,kind,easing='AUTO',ext=False):
    for l in o.animation_data.action.layers:
        for st in l.strips:
            for cb in st.channelbags:
                for f in cb.fcurves:
                    if ext: f.extrapolation='LINEAR'
                    for k in f.keyframe_points: k.interpolation=kind; k.easing=easing
if name=='cli':
    red,gr,bl_=mat('r',(.8,.1,.1)),mat('g',(.1,.6,.2),rough=.3),mat('b',(.1,.2,.8))
    kinds=[('BEZIER','AUTO'),('SINE','EASE_IN'),('QUAD','EASE_OUT'),('CUBIC','EASE_IN_OUT'),('QUART','AUTO'),('QUINT','EASE_OUT'),('EXPO','EASE_IN'),('CIRC','EASE_IN_OUT'),('CONSTANT','AUTO'),('LINEAR','AUTO')]
    for i,(k,e) in enumerate(kinds):
        x=-3.2+i*.7; o=cube((x,1.5,.3),red if i%2 else gr,(.25,.25,.25)); key(o,'location',[(-3,(x,1.5,.3)),(1.2,(x,1.5,2.6)),(6,(x+.4,1.5,.4))]); ipo(o,k,e)
    # 親子・差分・四元数・軸と角度
    pa=bpy.data.objects.new('pa',None); s.collection.objects.link(pa); pa.location=(-2,0,.8); key(pa,'rotation_euler',[(0,(0,0,-.5)),(2,(0,.6,.5))]); ipo(pa,'BEZIER')
    o=cube((-1.2,0,1.2),bl_,(.5,.3,.3)); s.frame_set(1); o.parent=pa; o.matrix_parent_inverse=pa.matrix_world.inverted(); key(o,'delta_location',[(0,(0,0,0)),(3,(0,-.3,.5))]); ipo(o,'BEZIER')
    o=cube((0,0,1),gr,(.8,.3,.3)); o.rotation_mode='QUATERNION'; key(o,'rotation_quaternion',[(0,(1,0,0,0)),(2,(.6,.5,.2,.9))]); ipo(o,'BEZIER')
    o=cube((1.3,0,1),gr,(.8,.2,.2)); o.rotation_mode='AXIS_ANGLE'; key(o,'rotation_axis_angle',[(0,(0,0,1,1)),(2,(2.5,0,1,.3))]); o.cycles.motion_steps=3
    # 端の外を直線でのばす・複製・コレクションのインスタンス・切ってある物
    o=cube((0,-1.5,.3),red,(.3,.3,.3)); key(o,'location',[(-4,(-1,-1.5,.2)),(-2,(-.4,-1.5,.3))]); ipo(o,'BEZIER',ext=True)
    d=bpy.data.objects.new('dup',o.data); d.scale=(.3,.3,.3); d.location=(-2,-2,.2); s.collection.objects.link(d)
    c=bpy.data.collections.new('C'); m=cube((0,0,0),bl_,(.3,.3,.5)); m.users_collection[0].objects.unlink(m); c.objects.link(m)
    e=bpy.data.objects.new('inst',None); e.instance_type='COLLECTION'; e.instance_collection=c; s.collection.objects.link(e); key(e,'location',[(0,(2,-1.5,.3)),(2,(2.8,-1.5,.8))])
    o=cube((3,0,.4),red,(.4,.4,.4)); o.cycles.use_motion_blur=False; key(o,'location',[(0,(2.6,0,.4)),(2,(3.2,0,.9))])
    key(cam,'location',[(-2,(0,-7,2.5)),(4,(.3,-6.8,2.6))]); ipo(cam,'BEZIER')
r=s.render
r.use_motion_blur=opts.get('mb','1')=='1'; r.motion_blur_shutter=float(opts.get('shutter',1.0))
r.motion_blur_position={'start':'START','end':'END'}.get(name,'CENTER')
if name=='curve':
    c=r.motion_blur_shutter_curve; p=c.curves[0].points; p[0].location=(0,0); p[1].location=(.3,1); p[2].location=(1,0)
    for q in p: q.handle_type='VECTOR'
    c.update()
r.resolution_x,r.resolution_y,r.resolution_percentage=320,240,100
s.frame_set(1)
r.engine=engine
if engine=='CYCLES':
    p=bpy.context.preferences.addons['cycles'].preferences; p.compute_device_type='METAL'; p.get_devices()
    for d in p.devices: d.use=d.type=='METAL'
    s.cycles.device='GPU'
s.cycles.samples=spp; s.cycles.use_adaptive_sampling=False; s.cycles.use_denoising=False; s.cycles.sample_clamp_indirect=0; s.cycles.blur_glossy=0
s.cycles.caustics_reflective=s.cycles.caustics_refractive=True
if engine=='BLENDRT':
    s.blendrt.denoise='off'
    if name=='glass' and 'ph' in opts: s.blendrt.use_caustics=True; s.blendrt.caustic_photons=int(opts['ph'])
s.cycles.use_light_tree=True
if 'share' in opts: bpy.context.preferences.addons['bl_ext.user_default.blendrt'].preferences.share=True
if 'pull' in opts:
    st=[getattr(cam.data,k) for k in dir(cam.data) if k.startswith('blendrt')][0]; cam.data.dof.use_dof=True; cam.data.dof.focus_distance=4; cam.data.dof.aperture_fstop=.4; st.use_focus_pull=True; st.focus_pull_distance=8; st.focus_pull_hold=.3
if 'save' in opts: bpy.ops.wm.save_as_mainfile(filepath=opts['save'])
i=r.image_settings; i.file_format='OPEN_EXR'; i.color_depth='32'; i.color_mode='RGBA'; i.exr_codec='ZIP'
r.filepath=out
f0=s.frame_current
bpy.ops.render.render(write_still=True)
assert s.frame_current==f0
