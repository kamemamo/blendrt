"""モーションブラー（段階 122）: 露光の間の、物・カメラの行列と、変形する形状の頂点を集める（F12 のとき）。

設定は Cycles と同じもの（出力の Motion Blur の Shutter・Position・Shutter Curve、オブジェクトごとの Motion Blur・
Steps・Deformation）を使う。露光の間のフレームに RenderEngine.frame_set で動かして depsgraph を読む。
評価後のオブジェクトはフレームを動かすと変わるので、名前と複製の番号で覚える。
"""

import math

import numpy as np

# 変形するモディファイアでなくても、毎フレーム形が変わりうるもの
ANIMATED_TYPES = {"CURVE", "SURFACE", "FONT", "META"}
# シャッターの曲線を読む数
CURVE_N = 65


def instance_id(inst):
    """フレームをまたいで同じ物を見分ける印"""
    ob = inst.object.original.name
    if not inst.is_instance:
        return (ob,)
    parent = inst.parent
    return (ob, parent.original.name if parent is not None else "", tuple(inst.persistent_id))


def _flag(ob, name):
    """オブジェクトと親をたどって、すべてで有効か（Cycles と同じ。Cycles のアドオンが無ければ有効とみなす）"""
    n = 0
    while ob is not None and n < 64:
        c = getattr(ob, "cycles", None)
        if c is not None and not getattr(c, name, True):
            return False
        ob, n = ob.parent, n + 1
    return True


def _steps(ob):
    """露光の間を分ける時刻の数（Cycles の Steps。1 なら 3 か所）"""
    c = getattr(ob, "cycles", None)
    return 2 ** max(1, int(getattr(c, "motion_steps", 1))) + 1


def _deforms(ob, scene):
    """露光の間に形が変わりうるか"""
    o = ob.original
    if o.type in ANIMATED_TYPES:
        return True
    if o.type != "MESH":
        return False
    if any(m.show_render and m.type in {"NODES", "NODE", "CLOTH", "SOFT_BODY", "OCEAN", "MESH_SEQUENCE_CACHE", "MESH_CACHE"} for m in o.modifiers):
        return True
    try:
        return ob.is_deform_modified(scene, "RENDER")
    except (RuntimeError, TypeError):
        return bool(o.modifiers)


def _verts(ob):
    """頂点の位置とコーナーの法線"""
    own = ob.type != "MESH"
    me = ob.to_mesh() if own else ob.data
    if me is None:
        return None
    try:
        p = np.empty(len(me.vertices) * 3, np.float32)
        me.vertices.foreach_get("co", p)
        n = np.empty(len(me.loops) * 3, np.float32)
        me.corner_normals.foreach_get("vector", n)
        return p, n
    finally:
        if own:
            ob.to_mesh_clear()


class Motion:
    """露光の間の動き。at_center で露光の中央に動かし、gather で集める"""

    def __init__(self, engine, depsgraph):
        scene = depsgraph.scene
        r = scene.render
        self.engine = engine
        self.shutter = float(r.motion_blur_shutter)
        self.frame = scene.frame_current_final
        shift = {"START": 0.5, "END": -0.5}.get(r.motion_blur_position, 0.0)
        self.center = self.frame + shift * self.shutter
        c = r.motion_blur_shutter_curve
        c.initialize()
        self.curve = [c.evaluate(c.curves[0], i / (CURVE_N - 1)) for i in range(CURVE_N)]
        self.matrices = {}
        self.deform = {}
        self.camera = None

    def set_frame(self, f):
        k = math.floor(f)
        self.engine.frame_set(k, subframe=min(f - k, 0.999999))

    def restore(self):
        self.set_frame(self.frame)

    def gather(self, depsgraph):
        """集めた後は、露光の中央のフレームになっている"""
        self.set_frame(self.center)
        steps, deform, meshes, times = {}, {}, set(), set()
        cam = depsgraph.scene.camera
        cam_n = 0
        if cam is not None and _flag(cam, "use_motion_blur"):
            cam_n = _steps(cam.original)
            times.update(i / (cam_n - 1) for i in range(cam_n))
        for inst in depsgraph.object_instances:
            ob = inst.object
            if not inst.show_self or ob.type not in {"MESH", "CURVE", "SURFACE", "FONT", "META"}:
                continue
            o = ob.original
            if not _flag(o, "use_motion_blur") or (inst.is_instance and inst.parent is not None and not _flag(inst.parent.original, "use_motion_blur")):
                continue
            k, n = instance_id(inst), _steps(o)
            steps[k] = n
            times.update(i / (n - 1) for i in range(n))
            # 形状を使い回す物は、初めの 1 つだけ
            ptr = ob.data.as_pointer() if ob.type == "MESH" else o.name
            if ptr not in meshes and _flag(o, "use_deform_motion") and _deforms(ob, depsgraph.scene):
                meshes.add(ptr)
                deform[k] = n
        mats = {k: [None] * n for k, n in steps.items()}
        verts = {k: [None] * n for k, n in deform.items()}
        cams = [None] * cam_n

        def slot(t, n):
            i = t * (n - 1)
            return round(i) if n > 0 and abs(i - round(i)) < 1e-9 else None

        # 中央は最後に（中央のフレームのまま場面を集められるように）
        for t in sorted(times, key=lambda t: (t == 0.5, t)):
            self.set_frame(self.center + (t - 0.5) * self.shutter)
            i = slot(t, cam_n)
            if i is not None:
                cams[i] = [v for row in depsgraph.scene.camera.evaluated_get(depsgraph).matrix_world.normalized() for v in row]
            for inst in depsgraph.object_instances:
                ob = inst.object
                if ob.type not in {"MESH", "CURVE", "SURFACE", "FONT", "META"} or not inst.show_self:
                    continue
                k = instance_id(inst)
                n = steps.get(k)
                i = slot(t, n) if n else None
                if i is None:
                    continue
                mats[k][i] = [v for row in inst.matrix_world for v in row]
                if k in verts:
                    verts[k][i] = _verts(ob)
        self.set_frame(self.center)
        # 途中で消えた物と、動かなかった物は、止めて描く
        self.matrices = {k: m for k, m in mats.items() if None not in m and any(x != m[0] for x in m)}
        for k, v in verts.items():
            if any(x is None or len(x[0]) != len(v[0][0]) or len(x[1]) != len(v[0][1]) for x in v):
                continue
            if any(not np.array_equal(x[0], v[0][0]) for x in v[1:]):
                self.deform[k] = v
        if cams and None not in cams and any(c != cams[0] for c in cams):
            self.camera = cams

    def moves(self):
        return bool(self.matrices or self.deform or self.camera)
