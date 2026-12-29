# 写し（直すのは Pinto の pinto/core.py）。sha256: 8febd9fbcb99e9fa251b5d4ab5882ddbd4ae9b398479508030ea1c24824c40f8
# 画面を見ながらピントを合わせる操作の、共通の部分。Pinto と Utsuroi（blendrt）の両方で使う。
#
# もとは Pinto の pinto/core.py。Utsuroi の addon/blendrt/pinto_core.py はその写しで、ビルドのときに自動で入る。
# 直すときは、いつも Pinto の側を直す。アドオンごとに違うこと（レンズの最短の距離、開放の F 値、言葉）は、Focus を継いで決める。
#
# SPDX-License-Identifier: GPL-3.0-or-later
import math
import time

import blf
import bpy
import gpu
from bpy_extras import view3d_utils
from gpu_extras.batch import batch_for_shader

GREEN, RED, WHITE = (0.25, 1.0, 0.35, 1.0), (1.0, 0.3, 0.2, 1.0), (1.0, 1.0, 1.0, 0.9)
LABEL = "Focus in Camera View"
DESCRIPTION = "Click in the camera view to focus there. Wheel: focus ring, Up/Down: aperture, Enter: confirm, Esc: revert"
HELP = "Click: focus there   Wheel, Left/Right: focus ring (Shift: fine)   Up/Down: aperture   P: green dots   Enter: confirm   Esc: revert"
GRID = (108, 72)    # 緑の点を調べる細かさ
AF_SECS = 0.35      # クリックしてからピントが合うまで（秒）


def focus_distance(cam, ob):
    """ピントの距離（m）。ob は cam を使うカメラのオブジェクト（ピントの対象の物までは、カメラの向きに測る）"""
    dof = cam.dof
    if dof.focus_object is None or ob is None:
        return dof.focus_distance
    return max(depth_of(ob, dof.focus_object.matrix_world.translation), 0.0)


def depth_of(ob, p):
    """カメラ ob の向きに測った、点 p までの距離"""
    m = ob.matrix_world
    return (p - m.translation).dot(-m.col[2].xyz.normalized())


def in_focus(cam, d):
    """ピントを d に合わせたとき、合って見える範囲（手前, 奥）。ボケの円がセンサーの幅の 1/1500 まで。奥は inf になりうる"""
    f, n = cam.lens * 1e-3, max(cam.dof.aperture_fstop, 1e-3)
    h = f * f / (n * (cam.sensor_height if cam.sensor_fit == "VERTICAL" else cam.sensor_width) * 1e-3 / 1500.0) + f
    return d * (h - f) / (h + d - 2.0 * f), d * (h - f) / (h - d) if d < h else math.inf


def meters(d):
    """場面の長さを、m か cm で書く"""
    d *= bpy.context.scene.unit_settings.scale_length
    if d == math.inf:
        return "∞"
    return f"{d * 100:.1f} cm" if d < 1.0 else f"{d:.2f} m" if d < 10.0 else f"{d:.1f} m"


def _quads(rects, color):
    """長方形 (x0, y0, x1, y1) を塗る"""
    if not rects:
        return
    v = [p for x0, y0, x1, y1 in rects for p in ((x0, y0), (x1, y0), (x1, y1), (x0, y0), (x1, y1), (x0, y1))]
    sh = gpu.shader.from_builtin("UNIFORM_COLOR")
    b = batch_for_shader(sh, "TRIS", {"pos": v})
    sh.uniform_float("color", color)
    b.draw(sh)


_moved = [0]    # カメラ以外の物が動いたり、形が変わったりした回数


@bpy.app.handlers.persistent
def _on_update(scene, depsgraph):
    if any(isinstance(u.id, bpy.types.Object) and u.id.type != "CAMERA" and (u.is_updated_transform or u.is_updated_geometry) for u in depsgraph.updates):
        _moved[0] += 1


class Focus:
    """カメラの画面でピントを合わせるオペレーターの中身。bpy.types.Operator と一緒に継いで使う"""
    bl_options = {"REGISTER", "UNDO"}

    # ---- アドオンごとに変える所 ----
    @staticmethod
    def tr(text):
        """画面に出す言葉（英語）を、見せる言葉にする"""
        return text

    @staticmethod
    def nearest(cam):
        """いちばん近いピントの距離。制限がなければ 0"""
        return 0.0

    @staticmethod
    def widest(cam):
        """開放の F 値。絞りを変えられないレンズなら None"""
        return 0.1

    @staticmethod
    def lens_key(cam):
        """選んでいるレンズ。途中で変わったら、やめるときに F 値を戻さない"""
        return None

    # ---- ここから共通 ----

    @classmethod
    def poll(cls, context):
        # 続いている間にもう一度押しても、二重に始めない（Utsuroi と Pinto のどちらが動いていても）
        if any(o.bl_idname in {"BLENDRT_OT_focus", "PINTO_OT_focus"} for w in context.window_manager.windows for o in w.modal_operators):
            return False
        return context.window is not None and context.scene.camera is not None and context.scene.camera.type == "CAMERA"

    # ---- 始めと終わり ----
    def invoke(self, context, event):
        ob = context.scene.camera
        self.cam_name = ob.name
        if ob.data.type != "PERSP":
            self.report({"WARNING"}, self.tr("Works only with perspective cameras"))
            return {"CANCELLED"}
        if not ob.data.is_editable:
            self.report({"WARNING"}, self.tr("This camera is linked from another file and cannot be edited"))
            return {"CANCELLED"}
        areas = [a for a in context.window.screen.areas if a.type == "VIEW_3D"]
        if context.area in areas:
            area = context.area
        elif areas:
            area = max(areas, key=lambda a: a.width * a.height)
        else:
            self.report({"WARNING"}, self.tr("Open a 3D Viewport first"))
            return {"CANCELLED"}
        self.area, self.space = area, area.spaces.active
        self.region = next(r for r in area.regions if r.type == "WINDOW")
        self.rv3d = self.space.region_3d
        dof = ob.data.dof
        self.saved = (dof.use_dof, dof.focus_object, dof.focus_distance, dof.aperture_fstop, self.rv3d.view_perspective,
                      self.space.camera, self.space.use_local_camera)
        dist = focus_distance(ob.data, ob)
        self.space.use_local_camera = False
        self.rv3d.view_perspective = "CAMERA"
        dof.use_dof = True
        dof.focus_object = None
        dof.focus_distance = max(dist, 1e-3)
        self.move = None            # (始めた時刻, 始めの距離, 行き先)
        self.box = None             # (x, y, 色)。AF の枠
        self.note = ""
        self.peaking, self.depths, self.scan, self.key = True, [], None, None
        self.lens = self.lens_key(ob.data)
        bpy.app.handlers.depsgraph_update_post.append(_on_update)
        self.timer = context.window_manager.event_timer_add(1.0 / 30.0, window=context.window)
        self.handle = bpy.types.SpaceView3D.draw_handler_add(self.draw_px, (), "WINDOW", "POST_PIXEL")
        context.window_manager.modal_handler_add(self)
        area.tag_redraw()
        return {"RUNNING_MODAL"}

    def close(self, context, keep):
        if _on_update in bpy.app.handlers.depsgraph_update_post:
            bpy.app.handlers.depsgraph_update_post.remove(_on_update)
        bpy.types.SpaceView3D.draw_handler_remove(self.handle, "WINDOW")
        context.window_manager.event_timer_remove(self.timer)
        ob = bpy.data.objects.get(self.cam_name)
        alive = self.alive(context)
        if ob is not None and ob.type == "CAMERA":
            dof = ob.data.dof
            if keep and self.move:
                dof.focus_distance = self.move[2]
            elif not keep:
                dof.use_dof, dof.focus_object, dof.focus_distance = self.saved[:3]
                # 途中でレンズを選び直したときは、そのレンズの F 値を残す
                if self.lens_key(ob.data) == self.lens:
                    dof.aperture_fstop = self.saved[3]
            if keep and context.scene.tool_settings.use_keyframe_insert_auto:
                # 自動キー挿入が入っていれば、変えた値をこのコマに打つ（ピント送り）
                if abs(dof.focus_distance - self.saved[2]) > 1e-6 or self.saved[1] is not None:
                    dof.keyframe_insert("focus_distance")
                if abs(dof.aperture_fstop - self.saved[3]) > 1e-6:
                    dof.keyframe_insert("aperture_fstop")
        if alive:
            if not keep:
                self.rv3d.view_perspective, self.space.camera, self.space.use_local_camera = self.saved[4:]
            self.area.tag_redraw()
        return {"FINISHED"} if keep else {"CANCELLED"}

    def alive(self, context):
        """始めた 3D ビューポートが、まだ開いているか"""
        return any(a == self.area and a.type == "VIEW_3D" for w in context.window_manager.windows for a in w.screen.areas)

    def cancel(self, context):
        self.close(context, False)

    # ---- 操作 ----
    def modal(self, context, event):
        ob = context.scene.camera
        if not self.alive(context) or ob is None or ob.name != self.cam_name or self.rv3d.view_perspective != "CAMERA":
            return self.close(context, True)
        cam, reg = ob.data, self.region
        x, y = event.mouse_x - reg.x, event.mouse_y - reg.y
        if event.type == "TIMER":
            self.tick(context, ob)
            return {"PASS_THROUGH"}
        if event.type in {"RET", "NUMPAD_ENTER"} and event.value == "PRESS":
            return self.close(context, True)
        if event.type in {"ESC", "RIGHTMOUSE"} and event.value == "PRESS":
            return self.close(context, False)
        if not (0 <= x < reg.width and 0 <= y < reg.height):
            return {"PASS_THROUGH"}
        if event.type == "LEFTMOUSE":
            if event.value == "PRESS":
                self.auto_focus(context, ob, x, y)
            self.area.tag_redraw()
            return {"RUNNING_MODAL"}
        step = {"WHEELUPMOUSE": 1.0, "WHEELDOWNMOUSE": -1.0}.get(event.type, 0.0)
        if event.type == "TRACKPADPAN":
            step = (event.mouse_y - event.mouse_prev_y) / 20.0
        elif event.type in {"LEFT_ARROW", "RIGHT_ARROW"} and event.value == "PRESS":
            step = 1.0 if event.type == "RIGHT_ARROW" else -1.0
        if step:
            # ピントリング。Shift で細かく
            self.move, self.box = None, None
            self.set_distance(cam, cam.dof.focus_distance * math.exp(step * (0.004 if event.shift else 0.03)))
            self.area.tag_redraw()
            return {"RUNNING_MODAL"}
        if event.type in {"UP_ARROW", "DOWN_ARROW"} and event.value == "PRESS":
            # 絞りを 1/3 段ずつ
            widest = self.widest(cam)
            if widest is None:
                self.note = self.tr("The aperture of this lens is fixed")
            else:
                k = 2.0 ** ((1 if event.type == "UP_ARROW" else -1) / 6.0)
                cam.dof.aperture_fstop = min(max(cam.dof.aperture_fstop * k, widest), 128.0)
                self.note = ""
            self.area.tag_redraw()
            return {"RUNNING_MODAL"}
        if event.type == "P" and event.value == "PRESS":
            self.peaking = not self.peaking
            self.area.tag_redraw()
            return {"RUNNING_MODAL"}
        if event.value == "PRESS" and (event.type in {"F11", "F12"} or (event.ctrl or event.oskey) and event.type in {"S", "Z", "O", "N", "Q", "W"}):
            # 描画・保存・取り消しなどは、今のピントに決定してから、そのまま Blender に渡す
            return self.close(context, True) | {"PASS_THROUGH"}
        # 視点が動くとカメラの画面から外れるので、ほかの操作は 3D ビューに渡さない（カーソルの動きだけ渡す）
        return {"PASS_THROUGH"} if event.type in {"MOUSEMOVE", "INBETWEEN_MOUSEMOVE"} else {"RUNNING_MODAL"}

    def set_distance(self, cam, d):
        """実物のレンズのように、いちばん近い距離で止まる"""
        near = max(self.nearest(cam), 1e-3)
        self.note = self.tr("This lens cannot focus closer than {:s}").format(meters(near)) if d < near * 0.999 else ""
        cam.dof.focus_distance = min(max(d, near), 1e5)

    def cast(self, context, ob, x, y):
        """画面の点に写っている物の、カメラの向きに測った距離。何もなければ None"""
        o = view3d_utils.region_2d_to_origin_3d(self.region, self.rv3d, (x, y))
        d = view3d_utils.region_2d_to_vector_3d(self.region, self.rv3d, (x, y))
        c = max(d.dot(-ob.matrix_world.col[2].xyz.normalized()), 1e-3)
        o, dg = o + d * (ob.data.clip_start / c), context.evaluated_depsgraph_get()
        for _i in range(16):
            hit, p, _n, _f, who, _m = context.scene.ray_cast(dg, o, d)
            if not hit:
                return None
            # 描かれない物と、枠だけで表示している物（ボリュームの箱など）は通り抜ける
            if not (who.hide_render or who.display_type in {"WIRE", "BOUNDS"}):
                return depth_of(ob, p)
            o = p + d * max((p - o).length * 1e-5, 1e-5)
        return None

    def auto_focus(self, context, ob, x, y):
        d = self.cast(context, ob, x, y)
        near = self.nearest(ob.data)
        if d is None:
            self.box, self.note, self.move = (x, y, RED), self.tr("Nothing to focus on there"), None
        elif near and d < near * 0.999:
            self.box, self.note, self.move = (x, y, RED), self.tr("Too close ({:s}). This lens focuses from {:s}").format(meters(d), meters(near)), None
        else:
            self.box, self.note = (x, y, WHITE), ""
            self.move = (time.perf_counter(), ob.data.dof.focus_distance, d)

    def tick(self, context, ob):
        if self.move:
            t0, a, b = self.move
            t = min((time.perf_counter() - t0) / AF_SECS, 1.0)
            k = t * t * (3.0 - 2.0 * t)
            ob.data.dof.focus_distance = b if t >= 1.0 else a * (b / a) ** k
            if t >= 1.0:
                self.move, self.box = None, self.box and (*self.box[:2], GREEN)
            self.area.tag_redraw()
        # レンズ・カメラ・物・コマが変わったら、前の緑の点と AF の枠を捨てて調べ直す
        # （カメラの枠は、レンズを変えても画面の同じ所にあるので、枠の位置だけでは分からない）
        m = self.rv3d.perspective_matrix
        key = (*(round(v, 5) for row in m for v in row), self.region.width, self.region.height, context.scene.frame_current, _moved[0])
        if key != self.key:
            if self.key is not None and not self.move:
                self.box = None
            self.key, self.depths, self.scan = key, [], 0
            self.area.tag_redraw()
        if self.peaking:
            self.scan_depths(context, ob)

    # ---- 緑の点 ----
    def frame(self, ob):
        """カメラに写る範囲（画面の座標 x0, y0, x1, y1）"""
        q = [view3d_utils.location_3d_to_region_2d(self.region, self.rv3d, ob.matrix_world @ v) for v in ob.data.view_frame(scene=bpy.context.scene)]
        if any(p is None for p in q):
            return None
        return min(p.x for p in q), min(p.y for p in q), max(p.x for p in q), max(p.y for p in q)

    def scan_depths(self, context, ob):
        """写る範囲の格子で距離を調べる。重い場面でも止まらないよう、少しずつ進める"""
        fr = self.frame(ob) if self.scan is not None else None
        if fr is None:
            return
        end = time.perf_counter() + 0.012
        (nx, ny), (x0, y0, x1, y1) = GRID, fr
        while self.scan < nx * ny:
            # 飛び飛びに調べ、画面全体が少しずつ埋まるようにする（4159 は格子の数と互いに素）
            i = self.scan * 4159 % (nx * ny)
            x, y = x0 + (i % nx + 0.5) / nx * (x1 - x0), y0 + (i // nx + 0.5) / ny * (y1 - y0)
            if 0 <= x < self.region.width and 0 <= y < self.region.height:
                d = self.cast(context, ob, x, y)
                if d is not None:
                    self.depths.append((x, y, d))
            self.scan += 1
            if time.perf_counter() > end:
                self.area.tag_redraw()
                return
        self.scan = None
        self.area.tag_redraw()

    # ---- 表示 ----
    def draw_px(self):
        ctx = bpy.context
        if ctx.region != self.region:
            return
        ob = ctx.scene.camera
        if ob is None or ob.name != self.cam_name:
            return
        cam = ob.data
        ui = ctx.preferences.system.ui_scale
        d = cam.dof.focus_distance
        a, b = in_focus(cam, d)
        gpu.state.blend_set("ALPHA")
        if self.peaking:
            s = 1.5 * ui
            _quads([(x - s, y - s, x + s, y + s) for x, y, z in self.depths if a <= z <= b], (*GREEN[:3], 0.75))
        if self.box:
            x, y, col = self.box
            r, t, n = 26 * ui, 2 * ui, 10 * ui
            _quads([q for sx in (-1, 1) for sy in (-1, 1) for q in (
                (x + sx * r - t * (sx > 0), y + sy * r - n * (sy > 0), x + sx * r + t * (sx < 0), y + sy * r + n * (sy < 0)),
                (x + sx * r - n * (sx > 0), y + sy * r - t * (sy > 0), x + sx * r + n * (sx < 0), y + sy * r + t * (sy < 0)))], col)
        lines = [(self.tr("Focus {:s}    In focus {:s} - {:s}").format(meters(d), meters(a), meters(b)) + f"    F{cam.dof.aperture_fstop:.3g}    {cam.lens:.4g} mm", 15, WHITE),
                 (self.tr(HELP), 11, (1, 1, 1, 0.7))]
        if self.note:
            lines.insert(0, (self.note, 13, RED))
        h = sum(z * 1.7 for _, z, _ in lines) * ui
        y = 14 * ui + h
        _quads([(0, 6 * ui, self.region.width, y + 8 * ui)], (0, 0, 0, 0.55))
        for text, z, col in lines:
            blf.size(0, z * ui)
            w = blf.dimensions(0, text)[0]
            if w > self.region.width * 0.96:
                blf.size(0, z * ui * self.region.width * 0.96 / w)
                w = self.region.width * 0.96
            y -= z * 1.7 * ui
            blf.position(0, (self.region.width - w) / 2, y + z * 0.4 * ui, 0)
            blf.color(0, *col)
            blf.draw(0, text)
        gpu.state.blend_set("NONE")


# 画面に出す言葉の日本語
JA = {
    LABEL: "画面でピントを合わせる",
    DESCRIPTION: "カメラの画面をクリックした所にピントを合わせる。ホイールでピントリング、上下のキーで絞り、Enter で決定、Esc で元に戻す",
    "Works only with perspective cameras": "透視投影のカメラだけで使えます",
    "This camera is linked from another file and cannot be edited": "このカメラは、別のファイルから読み込んでいるので変えられません",
    "Open a 3D Viewport first": "3D ビューポートを開いてください",
    "This lens cannot focus closer than {:s}": "このレンズは {:s} より近くには合いません",
    "Nothing to focus on there": "そこには、合わせる物がありません",
    "Too close ({:s}). This lens focuses from {:s}": "近すぎます（{:s}）。このレンズは {:s} から先に合います",
    "Focus {:s}    In focus {:s} - {:s}": "ピント {:s}    合う範囲 {:s} 〜 {:s}",
    HELP: "クリック: そこに合わせる   ホイール・←→: ピントリング（Shift で細かく）   ↑↓: 絞り   P: 緑の点   Enter: 決定   Esc: 元に戻す",
    "The aperture of this lens is fixed": "このレンズの絞りは変えられません",
}
