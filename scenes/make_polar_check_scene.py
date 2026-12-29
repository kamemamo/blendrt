# 段階 121（偏光）の検証用シーン: 白い空の中の、金属と誘電体の鏡の板とガラスの三角柱。形とカメラを 出力.blend.json にも書き出し、
# tools/polar_check.py がそれを読んで答えを計算する
# 使い方: Blender -b --factory-startup --python scenes/make_polar_check_scene.py -- 出力.blend
import bpy, json, sys, math
from mathutils import Matrix, Vector, Euler
out = sys.argv[sys.argv.index("--")+1]
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
w = bpy.data.worlds.new("w"); sc.world = w; w.use_nodes = True
bg = next(n for n in w.node_tree.nodes if n.type=="BACKGROUND"); bg.inputs[0].default_value=(1,1,1,1); bg.inputs[1].default_value=1
geo=[]
def mat(name, kind, n, k=None):
    m = bpy.data.materials.new(name); m.use_nodes=True; nt=m.node_tree; nt.nodes.clear()
    o = nt.nodes.new("ShaderNodeOutputMaterial")
    if kind=="metal":
        b = nt.nodes.new("ShaderNodeBsdfMetallic"); b.fresnel_type="PHYSICAL_CONDUCTOR"
        b.inputs["IOR"].default_value=n; b.inputs["Extinction"].default_value=k; b.inputs["Roughness"].default_value=0
    elif kind=="diel":
        b = nt.nodes.new("ShaderNodeBsdfPrincipled"); b.inputs["Base Color"].default_value=(0,0,0,1); b.inputs["IOR"].default_value=n; b.inputs["Roughness"].default_value=0
    else:
        b = nt.nodes.new("ShaderNodeBsdfGlass"); b.inputs["Color"].default_value=(1,1,1,1); b.inputs["IOR"].default_value=n; b.inputs["Roughness"].default_value=0
    nt.links.new(b.outputs[0], o.inputs[0]); return m
def obj(name, vs, fs, m, kind, n, k):
    me=bpy.data.meshes.new(name); me.from_pydata(vs,[],fs); me.materials.append(m); ob=bpy.data.objects.new(name,me); sc.collection.objects.link(ob)
    return ob
def plate(name, loc, rot, sx, sy, m, kind, n, k=None):
    ob=obj(name,[(-sx,-sy,0),(sx,-sy,0),(sx,sy,0),(-sx,sy,0)],[(0,1,2,3)],m,kind,n,k)
    ob.location=loc; ob.rotation_euler=rot; add(ob,kind,n,k)
def add(ob,kind,n,k):
    bpy.context.view_layer.update()
    vs=[list(ob.matrix_world@v.co) for v in ob.data.vertices]
    geo.append(dict(v=vs,f=[list(p.vertices) for p in ob.data.polygons],kind=kind,n=n,k=k))
gold=((0.14,0.37,1.44),(4.1,2.5,1.85))
plate("floor",(0,3,0),(0,0,0),6,8,mat("d","diel",1.5),"diel",1.5)
plate("m1",(-2.2,4,1.6),Euler((math.radians(75),math.radians(12),math.radians(35))),1.2,1.4,mat("g","metal",*gold),"metal",*gold)
plate("m2",(2.3,3.6,1.7),Euler((math.radians(80),math.radians(-15),math.radians(-40))),1.1,1.5,mat("g2","metal",(2.7,2.7,2.3),(3.4,3.2,2.9)),"metal",(2.7,2.7,2.3),(3.4,3.2,2.9))
g=mat("gl","glass",1.5)
r=0.9; vs=[]
for y in (-1.0,1.0):
    for i in range(3):
        a=math.radians(90+120*i); vs.append((r*math.cos(a),y,r*math.sin(a)))
ob=obj("prism",vs,[(0,2,1),(3,4,5),(0,1,4,3),(1,2,5,4),(2,0,3,5)],g,"glass",1.5,None)
ob.location=(0,3.2,1.5); ob.rotation_euler=Euler((math.radians(20),math.radians(15),math.radians(65))); add(ob,"glass",1.5,None)
import bmesh
bm=bmesh.new(); bm.from_mesh(ob.data); bmesh.ops.recalc_face_normals(bm,faces=bm.faces); bm.to_mesh(ob.data); bm.free()
c=bpy.data.cameras.new("c"); co=bpy.data.objects.new("c",c); sc.collection.objects.link(co); sc.camera=co
co.location=(0.3,-2.2,2.3); co.rotation_euler=Euler((math.radians(77),0,math.radians(3))); c.lens=28
sc.render.resolution_x=160; sc.render.resolution_y=100; sc.render.engine="CYCLES"
cy=sc.cycles; cy.samples=64; cy.max_bounces=12; cy.diffuse_bounces=12; cy.glossy_bounces=12; cy.transmission_bounces=12; cy.filter_width=0.01; cy.blur_glossy=0
cy.sample_clamp_indirect=0; cy.pixel_filter_type="BOX"
bpy.context.view_layer.update()
sc.view_settings.view_transform="Standard"
fr=[list(co.matrix_world@v) for v in c.view_frame(scene=sc)]
json.dump(dict(geo=geo,cam=list(co.location),right=list(co.matrix_world.to_3x3()@Vector((1,0,0))),up=list(co.matrix_world.to_3x3()@Vector((0,1,0))),frame=fr),open(out+".json","w"))
bpy.ops.wm.save_as_mainfile(filepath=out)
