"""Blender が評価した後のシーン（depsgraph）を blendrt_core.Scene に詰める。

形状・ライト・カメラは評価後のもの（モディファイア・ジオメトリノード・アニメーション込み）を
numpy 配列で渡す。マテリアルとワールドは、それだけを小さな .blend に書き出して
blendrt のノード解釈で読む。

ビューポートでは SceneCache を使い、形状の配列と GPU に載せた形状を使い回す。
形状には識別子（uid）を付けて渡し、次からは識別子だけを渡す（add_mesh_ref）。
"""

import itertools
import os

import bpy
import numpy as np

from .motion import instance_id

# to_mesh() で三角形にできる種類
GEOMETRY_TYPES = {"MESH", "CURVE", "SURFACE", "FONT", "META"}
# 描けない種類（警告を出す）
UNSUPPORTED_TYPES = {"CURVES": "ヘア", "POINTCLOUD": "ポイントクラウド", "VOLUME": "ボリューム", "GREASEPENCIL": "グリースペンシル"}


def flat(m):
    """mathutils.Matrix を行優先の 16 個にする"""
    return [v for row in m for v in row]


# Color Attribute ノードの名前が空のとき（メッシュの既定のカラー属性）。blendrt 側と同じ名前
DEFAULT_COLOR_ATTR = "\x01default_color"
# 属性の型 → (foreach_get の名前, 1 要素の個数)
ATTR_PROPS = {
    "FLOAT": ("value", 1),
    "INT": ("value", 1),
    "INT8": ("value", 1),
    "BOOLEAN": ("value", 1),
    "FLOAT2": ("vector", 2),
    "INT32_2D": ("value", 2),
    "FLOAT_VECTOR": ("vector", 3),
    "FLOAT_COLOR": ("color", 4),
    "BYTE_COLOR": ("color", 4),  # color はシーンリニア
    "QUATERNION": ("value", 4),
}


def tree_attr_names(tree, out, seen):
    """ノードツリー（グループの中も）で Attribute / Color Attribute ノードが読む属性の名前を集める"""
    if tree is None or tree.as_pointer() in seen:
        return
    seen.add(tree.as_pointer())
    for n in tree.nodes:
        t = n.bl_idname
        if t == "ShaderNodeAttribute" and n.attribute_type == "GEOMETRY":
            out.add(n.attribute_name)
        elif t == "ShaderNodeVertexColor":
            out.add(n.layer_name or DEFAULT_COLOR_ATTR)
        elif t == "ShaderNodeGroup":
            tree_attr_names(n.node_tree, out, seen)


def material_attr_names(materials):
    """マテリアルの並びが読む属性の名前（frozenset）"""
    out = set()
    seen = set()
    for m in materials:
        if m is not None and m.node_tree is not None:
            tree_attr_names(m.node_tree, out, seen)
    out.discard("")
    return frozenset(out)


def material_disp_key(materials):
    """マテリアルの並びのうち、形を動かす変位（段階 25）と、釉を形の上で流す窯（段階 50）を使うものの印。変わったら形状を送り直す
    （動かすかどうかが変わると、レンダラーは動かす前の形状を持っていないことがある）"""
    out = []
    for m in materials:
        method = None
        if m is not None and m.node_tree is not None:
            method = getattr(m, "displacement_method", None)
            if method is None and hasattr(m, "cycles"):
                method = getattr(m.cycles, "displacement_method", None)
            if method not in ("DISPLACEMENT", "BOTH"):
                method = None
            else:
                outs = [n for n in m.node_tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial"]
                if not any(o.inputs["Displacement"].is_linked for o in outs):
                    method = None
        b = getattr(m, "blendrt", None)
        out.append((method, bool(b is not None and b.use_yu and b.use_kama)))
    return tuple(out)


def mesh_attrs(me, names, corner_vert, warnings):
    """属性をコーナーごとの float4 にして (名前, float2, 配列) の並びにする"""
    if not names:
        return []
    nl = len(me.loops)
    poly_of_corner = None
    res = []
    for name in sorted(names):
        real = name
        if name == DEFAULT_COLOR_ATTR:
            real = me.color_attributes.default_color_name
            if not real:
                ca = me.color_attributes.active_color
                real = ca.name if ca else ""
        a = me.attributes.get(real) if real else None
        if a is None:
            continue  # 無い属性はレンダラーが 0 にする（Cycles と同じ）
        prop = ATTR_PROPS.get(a.data_type)
        if prop is None:
            warnings.append(f"属性「{real}」の型 {a.data_type} は未対応です")
            continue
        if a.domain not in ("POINT", "CORNER", "FACE"):
            warnings.append(f"属性「{real}」の領域 {a.domain} は未対応です")
            continue
        key, k = prop
        n = len(a.data)
        raw = np.empty(n * k, np.float32)
        a.data.foreach_get(key, raw)
        raw = raw.reshape(n, k)
        v = np.zeros((n, 4), np.float32)
        v[:, 3] = 1.0
        if k == 1:
            v[:, 0:3] = raw
        elif a.data_type == "QUATERNION":
            v[:] = raw[:, [1, 2, 3, 0]]  # (w, x, y, z) → (x, y, z, w)
        else:
            v[:, :k] = raw
        if a.domain == "POINT":
            v = v[corner_vert]
        elif a.domain == "FACE":
            if poly_of_corner is None:
                tot = np.empty(len(me.polygons), np.int32)
                me.polygons.foreach_get("loop_total", tot)
                poly_of_corner = np.repeat(np.arange(len(tot), dtype=np.int32), tot)
            v = v[poly_of_corner]
        if len(v) != nl:
            continue
        res.append((name, a.data_type in ("FLOAT2", "INT32_2D"), np.ascontiguousarray(v, np.float32).ravel()))
    return res


def mesh_arrays(me, attr_names=frozenset(), warnings=None):
    """メッシュを blendrt_core.Scene.add_mesh の引数（numpy 配列）にする。
    返り値は (位置などの並び, 属性の並び)"""
    if hasattr(me, "calc_loop_triangles"):
        me.calc_loop_triangles()
    nv, nl, nt = len(me.vertices), len(me.loops), len(me.loop_triangles)
    if nt == 0:
        return None
    pos = np.empty(nv * 3, np.float32)
    me.vertices.foreach_get("co", pos)
    corner_vert = np.empty(nl, np.int32)
    me.loops.foreach_get("vertex_index", corner_vert)
    tri_corners = np.empty(nt * 3, np.int32)
    me.loop_triangles.foreach_get("loops", tri_corners)
    tri_slot = np.empty(nt, np.int32)
    me.loop_triangles.foreach_get("material_index", tri_slot)
    # フラットな面の三角形（Cycles と同じく三角形の幾何法線で陰影をつける）
    smooth = np.empty(nt, bool)
    me.loop_triangles.foreach_get("use_smooth", smooth)
    tri_flat = (~smooth).astype(np.int32)
    # コーナー法線（スムーズ / フラット / シャープ辺 / カスタム法線を Blender が解決したもの）
    normals = np.empty(nl * 3, np.float32)
    me.corner_normals.foreach_get("vector", normals)
    uvs = None
    layer = next((l for l in me.uv_layers if l.active_render), None) or me.uv_layers.active
    if layer is not None:
        uvs = np.empty(nl * 2, np.float32)
        layer.data.foreach_get("uv", uvs)
    attrs = mesh_attrs(me, attr_names, corner_vert, warnings if warnings is not None else [])
    return (pos, corner_vert, tri_corners, normals, uvs, tri_slot), attrs, tri_flat, texspace_of(me)


def texspace_of(me):
    """メッシュのテクスチャ空間（中心, 半径）。評価後のメッシュは、モディファイアをかける前のメッシュのものを
    引き継いでいる（Cycles の Generated と同じ）"""
    try:
        return (tuple(me.texspace_location), tuple(me.texspace_size))
    except AttributeError:
        return None


# サブディビジョンの UV Smooth（DNA の数）
UV_SMOOTH = {
    "NONE": 0,
    "PRESERVE_CORNERS": 1,
    "PRESERVE_CORNERS_AND_JUNCTIONS": 2,
    "PRESERVE_CORNERS_JUNCTIONS_AND_CONCAVE": 3,
    "PRESERVE_BOUNDARIES": 4,
    "SMOOTH_ALL": 5,
}


def adaptive_subsurf(ob, preview):
    """Cycles と同じく、一番最後のモディファイアが適応的な細分化のサブディビジョン（そのモードで有効）なら、
    そのモディファイア（元データ）"""
    mods = ob.original.modifiers
    if not mods:
        return None
    md = mods[-1]
    if md.type != "SUBSURF" or not getattr(md, "use_adaptive_subdivision", False):
        return None
    if not (md.show_viewport if preview else md.show_render):
        return None
    return md


def adaptive_arrays(ob, md, attr_names, warnings):
    """適応的な細分化のメッシュ（細分化する前の Blender の mesh_base）を blendrt_core.Scene.add_mesh_adaptive の
    引数にする。取れなければ None"""
    try:
        # mesh_base は GeometrySet の持ち物なので、読み終わるまで geo を持っておく
        geo = ob.evaluated_geometry()
        me = geo.mesh_base
    except (AttributeError, RuntimeError):
        return None
    if me is None or len(me.polygons) == 0:
        return None
    nv, nl, nf, ne = len(me.vertices), len(me.loops), len(me.polygons), len(me.edges)
    pos = np.empty(nv * 3, np.float32)
    me.vertices.foreach_get("co", pos)
    corner_vert = np.empty(nl, np.int32)
    me.loops.foreach_get("vertex_index", corner_vert)
    face_sizes = np.empty(nf, np.int32)
    me.polygons.foreach_get("loop_total", face_sizes)
    face_slot = np.empty(nf, np.int32)
    me.polygons.foreach_get("material_index", face_slot)
    smooth = np.empty(nf, bool)
    me.polygons.foreach_get("use_smooth", smooth)
    face_smooth = smooth.astype(np.int32)
    edges = np.empty(ne * 2, np.int32)
    me.edges.foreach_get("vertices", edges)

    def crease(name, domain, n):
        a = me.attributes.get(name)
        if a is None or a.domain != domain or a.data_type != "FLOAT" or n == 0:
            return None
        v = np.empty(n, np.float32)
        a.data.foreach_get("value", v)
        return v

    uvs = None
    layer = next((l for l in me.uv_layers if l.active_render), None) or me.uv_layers.active
    if layer is not None:
        uvs = np.empty(nl * 2, np.float32)
        layer.data.foreach_get("uv", uvs)
    attrs = mesh_attrs(me, attr_names, corner_vert, warnings)
    pixel = md.adaptive_space == "PIXEL"
    subdiv = (
        md.subdivision_type == "CATMULL_CLARK",
        UV_SMOOTH.get(md.uv_smooth, 4),
        1 if md.boundary_smooth == "PRESERVE_CORNERS" else 0,
        bool(md.use_creases),
        pixel,
        float(md.adaptive_pixel_size if pixel else md.adaptive_object_edge_length),
    )
    args = (pos, corner_vert, face_sizes, face_slot, face_smooth, uvs, edges,
            crease("crease_edge", "EDGE", ne), crease("crease_vert", "POINT", nv), subdiv)
    del geo
    return ("adaptive", args, attrs, texspace_of(ob.data))


def object_slots(ob):
    """スロットごとのマテリアル（元データ）"""
    return [s.material.original if s.material else None for s in ob.material_slots]


def link_members(coll):
    """ライトリンクのコレクションの中身を（オブジェクト名, 含める）に並べる。
    子コレクションの中は、その子コレクションの状態がすべてに効く（Blender と同じ）"""
    out = []

    def walk(c, inc, depth):
        if depth > 16:
            return
        for o in c.objects:
            out.append((o.name, inc))
        for ch in c.children:
            walk(ch, inc, depth + 1)

    # collection_objects / collection_children は objects / children と同じ並び
    for o, co in zip(coll.objects, coll.collection_objects):
        out.append((o.name, co.light_linking.link_state == "INCLUDE"))
    for c, cc in zip(coll.children, coll.collection_children):
        walk(c, cc.light_linking.link_state == "INCLUDE", 1)
    return out


def add_light_link(sc, ob, done):
    """オブジェクト（ライトか発光するもの）のライトリンク・シャドウリンクを 1 回だけ渡す"""
    ob = ob.original
    if ob.name in done:
        return
    done.add(ob.name)
    ll = getattr(ob, "light_linking", None)
    if ll is None:
        return
    rc, bc = ll.receiver_collection, ll.blocker_collection
    if rc is None and bc is None:
        return
    sc.add_light_link(ob.name, link_members(rc) if rc else None, link_members(bc) if bc else None)


def lightgroup_of(ob, groups):
    """ビューレイヤーにあるライトグループの番号（1 から。無ければ 0）"""
    return groups.get(getattr(ob, "lightgroup", ""), 0)


def add_light(sc, ob, matrix, lightgroup=0):
    la = ob.data
    if la.type not in {"POINT", "SUN", "SPOT", "AREA"}:
        return False
    k = la.energy * 2.0 ** getattr(la, "exposure", 0.0)
    strength = [la.color[0] * k, la.color[1] * k, la.color[2] * k]
    kw = {}
    if la.type in {"POINT", "SPOT"}:
        kw["radius"] = la.shadow_soft_size
        kw["soft_falloff"] = la.use_soft_falloff
    if la.use_temperature:
        kw["temperature"] = la.temperature
    st = getattr(la, "blendrt", None)
    if la.type == "POINT" and st is not None and st.use_flame:
        kw["flame"] = [st.flame_height, st.flame_width, st.flame_candela, st.flame_temperature]
        if st.use_flicker:   # 炎のゆらぎ（段階 44）
            kw["flicker"] = [st.flame_flicker, st.flame_draught]
    if st is not None:
        # 灯のスペクトル（段階 73）。項目の順が CLI の番号
        kw["akari"] = st.bl_rna.properties["akari"].enum_items.find(st.akari)
    if la.type == "POINT":
        # 花火の玉（段階 68）。画面の項目にはない設定なので、データから直接読む（CLI と同じ読み方をするよう、そのまま渡す）
        g = la.bl_system_properties_get()
        g = g.get("blendrt") if g else None
        if g and g.get("use_hanabi"):
            kw["hanabi"] = [(k, [float(x) for x in (v if hasattr(v, "__len__") else [v])])
                            for k, v in g.to_dict().items() if (k == "use_hanabi" or k.startswith("hanabi_"))]
    if la.type == "SPOT":
        kw["spot_size"] = la.spot_size
        kw["spot_blend"] = la.spot_blend
    if la.type == "SUN":
        kw["sun_angle"] = la.angle
    if la.type == "AREA":
        kw["size_x"] = la.size
        kw["size_y"] = la.size_y if la.shape in {"RECTANGLE", "ELLIPSE"} else la.size
        kw["ellipse"] = la.shape in {"DISK", "ELLIPSE"}
    sc.add_light(ob.name, la.type, flat(matrix), strength, lightgroup=lightgroup, **kw)
    return True


def set_scene_camera(sc, depsgraph, width, height):
    """シーンのカメラ（評価後）を Scene に入れる。無ければ False"""
    scene = depsgraph.scene
    if scene.camera is None or scene.camera.type != "CAMERA":
        return False
    cam = scene.camera.evaluated_get(depsgraph)
    r = scene.render
    proj = cam.calc_matrix_camera(depsgraph, x=width, y=height, scale_x=r.pixel_aspect_x, scale_y=r.pixel_aspect_y)
    view_to_world = cam.matrix_world.normalized()
    cd = cam.data
    if cd.type == "PANO":
        sc.add_warning("パノラマカメラは未対応のため透視投影で描画します")
    focus_ob = cd.dof.focus_object
    fpos = focus_ob.evaluated_get(depsgraph).matrix_world.translation if focus_ob is not None else None
    apply_optics(sc, flat(view_to_world), flat(proj), cd.clip_start, camera_optics(cd, view_to_world, fpos))
    return True


# レンズの選択肢の番号（.blend に残る値。CLI の scene.rs の read_lens と同じ）
LENS_FILE = 5


def camera_optics(cd, view_to_world, focus_pos=None, st=None):
    """カメラの絞り・ピント・レンズの設定を、数と文字だけの tuple にする（変わったかを比べられ、裏のスレッドにも渡せる）。
    (絞りの半径, ピントの距離, 絞りの形, アオリとピント送り, レンズ)。focus_pos: ピントを合わせるオブジェクトの位置
    st: アドオンの設定（無ければ cd のもの）"""
    aperture, focus = 0.0, 10.0
    dof = cd.dof
    if dof.use_dof:
        # Blender: 絞り半径 = 焦点距離 / (2 × F 値)（mm → m）
        aperture = cd.lens * 1e-3 / (2.0 * max(dof.aperture_fstop, 1e-3))
        focus = dof.focus_distance
        if focus_pos is not None:
            fwd = -view_to_world.col[2].xyz.normalized()
            focus = max((focus_pos - view_to_world.translation).dot(fwd), 1e-3)
    # 絞りの形はいつも渡す（CLI と同じ。被写界深度を切っていれば薄いレンズでは使わない）。F 値と焦点距離は絞りの回折用
    shape = (dof.aperture_blades, dof.aperture_rotation, dof.aperture_ratio, dof.aperture_fstop, cd.lens)
    st = st or getattr(cd, "blendrt", None)
    # アオリと露光中のピント送り（段階 109）。被写界深度を切っていれば、レンダラー側で使わない
    fx = None
    if st is not None and (st.use_focus_tilt or st.use_focus_pull):
        tilt = (st.focus_tilt_x, st.focus_tilt_y) if st.use_focus_tilt else (0.0, 0.0)
        fx = (tilt, st.focus_pull_distance if st.use_focus_pull else 0.0, st.focus_pull_hold)
    # レンズの設計データ（段階 21）。ファイルは、中身が変わったことが分かるように更新時刻も入れる
    lens = None
    if st is not None and st.lens_type != "NONE" and cd.type == "PERSP":
        kind = st.bl_rna.properties["lens_type"].enum_items[st.lens_type].value
        path, mtime = "", 0
        if kind == LENS_FILE and st.lens_file:
            path = bpy.path.abspath(st.lens_file)
            try:
                mtime = os.stat(path).st_mtime_ns
            except OSError:
                pass
        coating = st.bl_rna.properties["lens_coating"].enum_items[st.lens_coating].value
        lens = (kind, path, mtime, st.lens_dispersion, st.lens_ghost_rays if st.lens_ghosts else 0, coating,
                st.lens_ghost_gain, st.lens_sensor_reflect, st.lens_onion)
    return (aperture, focus, shape, fx, lens)


def apply_optics(sc, view_to_world, proj, clip_start, optics):
    """視点と camera_optics の設定を Scene に入れる（bpy は使わない）"""
    aperture, focus, (blades, rotation, ratio, fstop, focal), fx, lens = optics
    sc.set_camera(list(view_to_world), list(proj), clip_start, aperture, focus)
    sc.set_aperture_shape(blades, rotation, ratio, fstop=fstop, focal_mm=focal)
    if fx is not None:
        sc.set_focus_fx(*fx)
    if lens is None:
        return
    kind, path, _, dispersion, ghost_rays, coating, gain, sensor, onion = lens
    text, name = "", ""
    if kind == LENS_FILE:
        if not path:
            sc.add_warning("レンズのファイルが指定されていないので、薄いレンズで描きます")
            return
        name = os.path.basename(path)
        try:
            with open(path, encoding="utf-8") as f:
                text = f.read()
        except OSError as e:
            sc.add_warning(f"レンズのファイル {path} を読めないので、薄いレンズで描きます（{e}）")
            return
    sc.set_lens(kind, text, name, dispersion, focal,
                ghost_rays=ghost_rays, ghost_coating=coating, ghost_gain=gain, ghost_sensor=sensor, onion=onion)


def set_settings(sc, scene, width, height, samples):
    c = getattr(scene, "cycles", None)
    kw = dict(width=width, height=height, samples=samples)
    if c is not None:
        kw.update(
            max_bounces=c.max_bounces,
            diffuse_bounces=c.diffuse_bounces,
            glossy_bounces=c.glossy_bounces,
            transmission_bounces=c.transmission_bounces,
            transparent_bounces=c.transparent_max_bounces,
            clamp_direct=c.sample_clamp_direct,
            clamp_indirect=c.sample_clamp_indirect,
            filter_width=c.filter_width,
            filter_glossy=c.blur_glossy,
            volume_bounces=c.volume_bounces,
            volume_step_rate=c.volume_step_rate,
            use_light_tree=c.use_light_tree,
            min_light_bounces=c.min_light_bounces,
            min_transparent_bounces=c.min_transparent_bounces,
        )
    sc.set_settings(**kw)
    # blendrt 独自の光（描画の中でかけるもの）
    if getattr(scene, "blendrt", None) is not None:
        sc.set_light_fx(**light_fx_settings(scene))


def guide_setting(b):
    """光の来る向きの学習で、学習した向きを選ぶ確率（0 = 使わない、負 = 自動。段階 52）"""
    if b.guide_mode == "OFF":
        return 0.0
    return -b.guide if b.guide_mode == "AUTO" else b.guide


def film_gate(scene):
    """絵の幅にあたるフィルムの幅（mm）。粒子の大きさを決める"""
    cam = scene.camera and scene.camera.data
    if not cam or getattr(cam, "type", "") not in {"PERSP", "ORTHO", "PANO"}:
        return 36.0
    r = scene.render
    x, y = r.resolution_x, r.resolution_y
    if cam.sensor_fit == "VERTICAL":
        return cam.sensor_height * x / y
    return cam.sensor_width if cam.sensor_fit == "HORIZONTAL" or x >= y else cam.sensor_width * x / y


def light_fx_settings(scene):
    """描画の中でかける blendrt 独自の光の設定（Scene.set_light_fx の引数）"""
    b = scene.blendrt
    return dict(
        fog_density=b.fog_density if b.use_fog else 0.0,
        fog_color=list(b.fog_color),
        fog_anisotropy=b.fog_anisotropy,
        fog_radius=b.fog_radius,
        cat_eye=b.cat_eye,
        lamp_bokeh=b.use_lamp_bokeh,   # 灯のボケ（段階 113）
        dispersion=b.dispersion,
        caustic_photons=b.caustic_photons if b.use_caustics else 0,
        caustic_radius=b.caustic_radius,
        caustic_roughness=b.caustic_roughness,
        spectral=b.use_spectral,
        night_eye=b.night_eye if b.use_night_eye else 0.0,
        night_blue=b.night_blue,
        night_blur=b.night_blur,
        guide=guide_setting(b),   # 光の来る向きの学習（段階 43）
        time=(scene.frame_current + scene.frame_subframe) * scene.render.fps_base / scene.render.fps,   # 雨の波紋・炎のゆらぎ
        frame_len=scene.render.fps_base / scene.render.fps,
        bump_all=b.bump_all,   # 拡散の後でもバンプを計算する（段階 70）
        film=("NONE", "K64", "E100D", "V50", "P100F", "EK5254").index(b.film),   # フィルム（段階 115・116）
        film_ev=b.film_ev,
        film_inter=b.film_inter,
        film_kelvin=b.film_kelvin,
        film_view=scene.view_settings.exposure if b.film != "NONE" else 0.0,   # 表示の露出は、撮る前に掛ける
        film_push=b.film_push,
        film_grain=b.film_grain,
        film_lowcon=b.film_lowcon,
        film_gate=film_gate(scene),
        polar=b.use_polar,   # 偏光と PL フィルター（段階 121）
        pl=b.use_pl,
        pl_angle=b.pl_angle,
        vol_march=b.vol_march,   # 場所で変わるボリュームをレイマーチングで描く（段階 81）
    )


def write_materials(path, materials, world):
    """マテリアルとワールドだけを .blend に書き出す（画像は絶対パスに）。書いたら True"""
    ids = {m for m in materials if m is not None}
    if world is not None:
        ids.add(world)
    if not ids:
        return False
    bpy.data.libraries.write(path, ids, path_remap="ABSOLUTE", compress=False)
    return True


_uids = itertools.count(1)


class SceneCache:
    """ビューポート用: 形状の配列・GPU に載っている形状・書き出したマテリアルを覚えておく"""

    def __init__(self):
        self.meshes = {}  # キー → (配列, uid)
        self.gpu_keys = set()  # レンダラーが持っている（最後に送ったシーンの）形状の uid
        self.materials = None  # 最後に書き出したマテリアルの名前の集合（None = まだ）
        self.world = None  # 最後に書き出したワールドの名前
        self.materials_dirty = True

    def drop_object(self, name):
        """オブジェクトの形状が変わった"""
        for k in [k for k in self.meshes if k[1] == name]:
            del self.meshes[k]

    def drop_data(self, name):
        """メッシュなどのデータが変わった"""
        for k in [k for k in self.meshes if len(k) > 2 and k[2] == name]:
            del self.meshes[k]

    def forget_gpu(self):
        """レンダラーの中身が分からなくなった（失敗したとき）。次は全部送り直す"""
        self.gpu_keys = set()
        self.materials_dirty = True


def instance_cache_key(inst, ob):
    """形状の配列を次のシーンでも使い回すためのキー（使い回せないものは None）。
    コレクションインスタンスなど、別の実在のオブジェクトを複製したものはそのオブジェクトと同じキーにする。
    ジオメトリノードが作った形状（複製元が自分自身）は毎回作り直す"""
    if inst.is_instance:
        parent = inst.instance_object
        if parent is None or ob.original == parent.original:
            return None
    if ob.type == "MESH":
        return ("mesh", ob.original.name, ob.data.name)
    return ("obj", ob.original.name)


def build_scene(core, depsgraph, tmpdir, width, height, samples, *, with_camera=True, cache=None, lightgroups=False,
                dicing_view=None, share=False, motion=None):
    """depsgraph から blendrt_core.Scene を作る。

    share: 手伝う Mac に送れるようにする（F12 用）
    cache: SceneCache を渡すと、形状の配列と GPU の形状、マテリアルの書き出しを使い回す（ビューポート用）
    dicing_view: 適応的な細分化の細かさを決める視点 (視点→ワールド行列, 投影行列, ニアクリップ, 幅, 高さ)（ビューポート用。
    無ければシーンのカメラ）
    motion: 露光の間の動き（motion.Motion。F12 用）
    """
    scene = depsgraph.scene
    preview = depsgraph.mode != "RENDER"
    cyc = getattr(scene, "cycles", None)
    # 適応的な細分化の設定（変わったら細分化し直す）
    dicing = (
        (float(cyc.preview_dicing_rate if preview else cyc.dicing_rate), int(cyc.max_subdivisions), float(cyc.offscreen_dicing_scale))
        if cyc is not None else (8.0 if preview else 1.0, 12, 4.0))
    view_layer = depsgraph.view_layer
    # ビューレイヤーのマテリアル・ワールドの上書き
    override = view_layer.material_override
    sc = core.Scene()
    sc.set_dicing(*dicing)
    if dicing_view is not None:
        v2w, proj, clip, dw, dh = dicing_view
        sc.set_dicing_view(list(v2w), list(proj), clip, dw, dh)
    mesh_ids = {}  # このシーン内でのメッシュ番号
    used = set()
    skipped = {}
    seen = set()  # このシーンで使った配列のキー
    gpu_keys = set()  # このシーンで使った uid
    uid_mids = {}  # uid → このシーン内でのメッシュ番号
    linked = set()  # ライトリンクを渡したオブジェクト
    groups = {g.name: i + 1 for i, g in enumerate(getattr(view_layer, "lightgroups", []))}
    attr_names = {}  # スロットのマテリアルの並び → 読む属性の名前
    disp_keys = {}  # スロットのマテリアルの並び → 形を動かす変位の印
    attr_warnings = []

    for inst in depsgraph.object_instances:
        ob = inst.object
        t = ob.type
        if t == "LIGHT":
            if inst.show_self:
                if add_light(sc, ob, inst.matrix_world, lightgroup_of(ob, groups)):
                    add_light_link(sc, ob, linked)
            continue
        if t in UNSUPPORTED_TYPES:
            skipped.setdefault(UNSUPPORTED_TYPES[t], ob.name)
            continue
        if t not in GEOMETRY_TYPES or not inst.show_self:
            continue

        slots = object_slots(ob)
        if override is not None:
            slots = [override.original] * max(1, len(slots))
        # マテリアルが読む属性（変わったら形状を作り直す）
        anames = attr_names.get(tuple(slots))
        if anames is None:
            anames = attr_names[tuple(slots)] = material_attr_names(slots)
        dkey = disp_keys.get(tuple(slots))
        if dkey is None:
            dkey = disp_keys[tuple(slots)] = material_disp_key(slots)

        # 適応的な細分化（Cycles と同じく複製でない実在のオブジェクトだけ）: 細かさはオブジェクトの行列で決まるので、
        # オブジェクトごとに渡す
        amd = adaptive_subsurf(ob, preview) if t == "MESH" and not inst.is_instance else None
        akey = None
        if amd is not None:
            akey = (tuple(round(x, 6) for x in flat(inst.matrix_world)), dicing,
                    amd.subdivision_type, amd.uv_smooth, amd.boundary_smooth, amd.use_creases, amd.adaptive_space,
                    amd.adaptive_pixel_size, amd.adaptive_object_edge_length)
        # 同じ形状は 1 回だけ渡す。メッシュは評価後のデータ、それ以外は元オブジェクトで見分ける
        if amd is not None:
            key = ("adaptive", ob.original.name, akey, anames, dkey)
        else:
            key = (("mesh", ob.data.as_pointer()) if t == "MESH" else ("obj", ob.original.name)) + (anames, dkey)
        mid = mesh_ids.get(key)
        if mid is None:
            cache_key = instance_cache_key(inst, ob) if cache is not None else None
            if cache_key:
                cache_key = cache_key + (anames, dkey, akey)
            hit = cache.meshes.get(cache_key) if cache_key else None
            if hit is not None:
                arrays, uid = hit
            else:
                arrays = adaptive_arrays(ob, amd, anames, attr_warnings) if amd is not None else None
                if arrays is not None:
                    pass
                elif t == "MESH":
                    arrays = mesh_arrays(ob.data, anames, attr_warnings)
                else:
                    me = ob.to_mesh()
                    try:
                        arrays = mesh_arrays(me, anames, attr_warnings) if me is not None else None
                    finally:
                        ob.to_mesh_clear()
                uid = 0
                if cache_key and arrays is not None:
                    uid = next(_uids)
                    cache.meshes[cache_key] = (arrays, uid)
            if cache_key:
                seen.add(cache_key)
            if arrays is None:
                mesh_ids[key] = -1
                continue
            if uid and uid in uid_mids:
                mid = uid_mids[uid]  # 複製元と同じ形状（評価後のデータは別物でも中身は同じ）
            elif uid and uid in cache.gpu_keys:
                mid = sc.add_mesh_ref(uid)
            elif arrays[0] == "adaptive":
                mid = sc.add_mesh_adaptive(*arrays[1], key=uid, attrs=arrays[2] or None, texspace=arrays[3])
            else:
                mid = sc.add_mesh(*arrays[0], key=uid, attrs=arrays[1] or None, tri_flat=arrays[2], texspace=arrays[3])
                d = motion.deform.get(instance_id(inst)) if motion is not None and motion.deform else None
                if d and len(d[0][0]) == len(arrays[0][0]) and len(d[0][1]) == len(arrays[0][3]):
                    sc.set_mesh_motion(mid, d)
            if uid:
                gpu_keys.add(uid)
                uid_mids[uid] = mid
            mesh_ids[key] = mid
        if mid < 0:
            continue
        used.update(m for m in slots if m is not None)
        # Object Info の Random: 複製はインスタンスの乱数、それ以外はオブジェクト名から（Cycles と同じ）
        rid = (inst.random_id & 0xFFFFFFFF) if inst.is_instance else None
        sc.add_instance(
            mid,
            flat(inst.matrix_world),
            [m.name if m else None for m in slots] or [None],
            random_id=rid,
            name=ob.original.name,
            pass_index=ob.pass_index,
            lightgroup=lightgroup_of(ob, groups),
            color=tuple(ob.color),
            terminator=(ob.shadow_terminator_geometry_offset, ob.shadow_terminator_shading_offset),
        )
        if motion is not None and motion.matrices:
            steps = motion.matrices.get(instance_id(inst))
            if steps:
                sc.set_instance_motion(steps)
        add_light_link(sc, ob, linked)

    for what, name in skipped.items():
        sc.add_warning(f"{what}（「{name}」など）は未対応なので描きません")
    for w in dict.fromkeys(attr_warnings):
        sc.add_warning(w)

    if with_camera and not set_scene_camera(sc, depsgraph, width, height):
        raise RuntimeError("シーンにアクティブカメラがありません")
    set_settings(sc, scene, width, height, samples)
    if motion is not None and motion.moves():
        if motion.camera and with_camera:
            sc.set_camera_motion(motion.camera)
        sc.set_shutter_curve(motion.curve)
    if lightgroups and groups:
        # ライトグループのパス（F12 だけ）
        w = view_layer.world_override or scene.world
        sc.set_lightgroups(len(groups), groups.get(getattr(w, "lightgroup", ""), 0) if w else 0)

    # マテリアル: ビューポートでは、変わったときと新しいマテリアルが増えたときだけ書き出して読む
    # （読まなければレンダラーは前回のマテリアルとテクスチャを使う）
    world = view_layer.world_override or scene.world
    names = {m.name for m in used}
    wname = world.name if world else None
    if cache is None or cache.materials_dirty or cache.materials is None or not names <= cache.materials or cache.world != wname:
        path = os.path.join(tmpdir, "materials.blend")
        if share:
            sc.keep_source()  # 画像なども手伝う Mac に送れるように
        if write_materials(path, used, world):
            sc.load_materials(path, wname)
        if cache is not None:
            cache.materials = names
            cache.world = wname
            cache.materials_dirty = False

    if cache is not None:
        # 使わなくなった形状の配列は捨てる。GPU には今回のシーンの形状だけが残る
        for k in [k for k in cache.meshes if k not in seen]:
            del cache.meshes[k]
        cache.gpu_keys = gpu_keys
    return sc
