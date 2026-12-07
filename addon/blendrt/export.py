"""Blender が評価した後のシーン（depsgraph）を blendrt_core.Scene に詰める。

形状・ライト・カメラは評価後のもの（モディファイア・ジオメトリノード・アニメーション込み）を
numpy 配列で渡す。マテリアルとワールドは、それだけを小さな .blend に書き出して
blendrt のノード解釈で読む。
"""

import os

import bpy
import numpy as np

# to_mesh() で三角形にできる種類
GEOMETRY_TYPES = {"MESH", "CURVE", "SURFACE", "FONT", "META"}
# 描けない種類（警告を出す）
UNSUPPORTED_TYPES = {"CURVES": "ヘア", "POINTCLOUD": "ポイントクラウド", "VOLUME": "ボリューム", "GREASEPENCIL": "グリースペンシル"}


def flat(m):
    """mathutils.Matrix を行優先の 16 個にする"""
    return [v for row in m for v in row]


def mesh_arrays(me):
    """メッシュを blendrt_core.Scene.add_mesh の引数（numpy 配列）にする"""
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
    # コーナー法線（スムーズ / フラット / シャープ辺 / カスタム法線を Blender が解決したもの）
    normals = np.empty(nl * 3, np.float32)
    me.corner_normals.foreach_get("vector", normals)
    uvs = None
    layer = next((l for l in me.uv_layers if l.active_render), None) or me.uv_layers.active
    if layer is not None:
        uvs = np.empty(nl * 2, np.float32)
        layer.data.foreach_get("uv", uvs)
    return pos, corner_vert, tri_corners, normals, uvs, tri_slot


def object_slots(ob):
    """スロットごとのマテリアル（元データ）"""
    return [s.material.original if s.material else None for s in ob.material_slots]


def add_light(sc, ob, matrix):
    la = ob.data
    if la.type not in {"POINT", "SUN", "SPOT", "AREA"}:
        return False
    k = la.energy * 2.0 ** getattr(la, "exposure", 0.0)
    strength = [la.color[0] * k, la.color[1] * k, la.color[2] * k]
    kw = {}
    if la.type in {"POINT", "SPOT"}:
        kw["radius"] = la.shadow_soft_size
    if la.type == "SPOT":
        kw["spot_size"] = la.spot_size
        kw["spot_blend"] = la.spot_blend
    if la.type == "SUN":
        kw["sun_angle"] = la.angle
    if la.type == "AREA":
        kw["size_x"] = la.size
        kw["size_y"] = la.size_y if la.shape in {"RECTANGLE", "ELLIPSE"} else la.size
        kw["ellipse"] = la.shape in {"DISK", "ELLIPSE"}
    sc.add_light(ob.name, la.type, flat(matrix), strength, **kw)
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
    aperture, focus = 0.0, 10.0
    dof = cd.dof
    if dof.use_dof:
        # Blender: 絞り半径 = 焦点距離 / (2 × F 値)（mm → m）
        aperture = cd.lens * 1e-3 / (2.0 * max(dof.aperture_fstop, 1e-3))
        focus = dof.focus_distance
        if dof.focus_object is not None:
            fpos = dof.focus_object.evaluated_get(depsgraph).matrix_world.translation
            cpos = view_to_world.translation
            fwd = -view_to_world.col[2].xyz.normalized()
            focus = max((fpos - cpos).dot(fwd), 1e-3)
    sc.set_camera(flat(view_to_world), flat(proj), cd.clip_start, aperture, focus)
    return True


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
        )
    sc.set_settings(**kw)


def write_materials(path, materials, world):
    """マテリアルとワールドだけを .blend に書き出す（画像は絶対パスに）。書いたら True"""
    ids = {m for m in materials if m is not None}
    if world is not None:
        ids.add(world)
    if not ids:
        return False
    bpy.data.libraries.write(path, ids, path_remap="ABSOLUTE", compress=False)
    return True


def build_scene(core, depsgraph, tmpdir, width, height, samples, *, with_camera=True, mesh_cache=None, materials_path=None):
    """depsgraph から blendrt_core.Scene を作る。

    mesh_cache: {キー: 配列} を渡すと、ジオメトリが変わっていないメッシュの配列を使い回す（ビューポート用）
    materials_path: 書き出し済みのマテリアル .blend を使い回すときに渡す（None なら書き出す）
    戻り値: (Scene, 使ったマテリアルの集合, マテリアル .blend のパス)
    """
    scene = depsgraph.scene
    sc = core.Scene()
    mesh_ids = {}  # このシーン内でのメッシュ番号
    used = set()
    skipped = {}

    for inst in depsgraph.object_instances:
        ob = inst.object
        t = ob.type
        if t == "LIGHT":
            if inst.show_self:
                add_light(sc, ob, inst.matrix_world)
            continue
        if t in UNSUPPORTED_TYPES:
            skipped.setdefault(UNSUPPORTED_TYPES[t], ob.name)
            continue
        if t not in GEOMETRY_TYPES or not inst.show_self:
            continue

        # 同じ形状は 1 回だけ渡す。メッシュは評価後のデータ、それ以外は元オブジェクトで見分ける
        if t == "MESH":
            key = ("mesh", ob.data.as_pointer())
            cache_key = ("mesh", ob.original.name, ob.data.name) if not inst.is_instance else None
        else:
            key = ("obj", ob.original.name)
            cache_key = key
        mid = mesh_ids.get(key)
        if mid is None:
            arrays = mesh_cache.get(cache_key) if (mesh_cache is not None and cache_key) else None
            if arrays is None:
                if t == "MESH":
                    arrays = mesh_arrays(ob.data)
                else:
                    me = ob.to_mesh()
                    try:
                        arrays = mesh_arrays(me) if me is not None else None
                    finally:
                        ob.to_mesh_clear()
                if mesh_cache is not None and cache_key and arrays is not None:
                    mesh_cache[cache_key] = arrays
            if arrays is None:
                mesh_ids[key] = -1
                continue
            mid = sc.add_mesh(*arrays)
            mesh_ids[key] = mid
        if mid < 0:
            continue
        slots = object_slots(ob)
        used.update(m for m in slots if m is not None)
        sc.add_instance(mid, flat(inst.matrix_world), [m.name if m else None for m in slots] or [None])

    for what, name in skipped.items():
        sc.add_warning(f"{what}（「{name}」など）は未対応なので描きません")

    if with_camera and not set_scene_camera(sc, depsgraph, width, height):
        raise RuntimeError("シーンにアクティブカメラがありません")
    set_settings(sc, scene, width, height, samples)

    world = scene.world
    if materials_path is None:
        path = os.path.join(tmpdir, "materials.blend")
        materials_path = path if write_materials(path, used, world) else ""
    if materials_path:
        sc.load_materials(materials_path, world.name if world else None)
    return sc, used, materials_path
