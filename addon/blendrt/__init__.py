"""blendrt を Blender のレンダーエンジンとして使うためのアドオン（段階 1）。

F12 で描画すると、今のシーンを一時フォルダに .blend として書き出し、blendrt の実行ファイルで
描画して、トーンマップ前のリニア EXR を Blender の描画結果に読み込む。
表示変換（AgX など）は Blender 側の色管理がかける。

ビューポートの「レンダー」表示（簡易版）も同じやり方で、視点や大きさが変わるたびに
blendrt を --view で起動し直し、できた画像をビューポートに貼る。
"""

import os
import queue
import shutil
import subprocess
import tempfile
import threading
import time

import bpy
import gpu
import numpy as np
from bpy.props import BoolProperty, EnumProperty, IntProperty, PointerProperty, StringProperty
from gpu_extras.presets import draw_texture_2d

ENGINE_ID = "BLENDRT"


# ---------------------------------------------------------------------------
# 設定
# ---------------------------------------------------------------------------


class BlendrtPreferences(bpy.types.AddonPreferences):
    bl_idname = __package__

    binary_path: StringProperty(
        name="blendrt の実行ファイル",
        description="空ならアドオンに同梱の bin/blendrt を使う",
        subtype="FILE_PATH",
        default="",
    )
    keep_temp: BoolProperty(
        name="一時ファイルを残す",
        description="書き出した .blend と EXR を消さずに残す（調べもの用）",
        default=False,
    )

    def draw(self, context):
        layout = self.layout
        layout.prop(self, "binary_path")
        layout.prop(self, "keep_temp")
        path = find_binary(self)
        if path:
            layout.label(text=f"使う実行ファイル: {path}", icon="CHECKMARK")
        else:
            layout.label(text="実行ファイルが見つかりません", icon="ERROR")


class BlendrtSceneSettings(bpy.types.PropertyGroup):
    denoise: EnumProperty(
        name="デノイズ",
        items=[
            ("auto", "自動", "OIDN があれば OIDN、無ければ À-Trous"),
            ("oidn", "OIDN", "Intel Open Image Denoise（Blender 同梱のものを使う）"),
            ("atrous", "À-Trous", "blendrt 内蔵の簡易デノイザー"),
            ("off", "なし", "デノイズしない"),
        ],
        default="auto",
    )
    viewport_samples: IntProperty(
        name="ビューポートのサンプル数",
        description="レンダープレビューで描くサンプル数",
        default=16,
        min=1,
        soft_max=256,
    )
    viewport_resolution: EnumProperty(
        name="ビューポートの解像度",
        description="レンダープレビューを描く解像度（ビューポートの大きさに対する割合）",
        items=[
            ("100", "100%", ""),
            ("50", "50%", ""),
            ("25", "25%", ""),
        ],
        default="50",
    )


def get_prefs():
    addon = bpy.context.preferences.addons.get(__package__)
    return addon.preferences if addon else None


def find_binary(prefs):
    """使う実行ファイルを探す: 設定 → 同梱の bin/ → 環境変数 → PATH"""
    cands = []
    if prefs and prefs.binary_path:
        cands.append(bpy.path.abspath(prefs.binary_path))
    cands.append(os.path.join(os.path.dirname(__file__), "bin", "blendrt"))
    if os.environ.get("BLENDRT_BIN"):
        cands.append(os.environ["BLENDRT_BIN"])
    found = shutil.which("blendrt")
    if found:
        cands.append(found)
    for p in cands:
        if p and os.path.isfile(p):
            # zip から展開すると実行権限が落ちることがあるので付け直す
            if not os.access(p, os.X_OK):
                try:
                    os.chmod(p, 0o755)
                except OSError:
                    continue
            return p
    return None


def _same_matrix(a, b, eps=1e-5):
    return all(abs(a[i][j] - b[i][j]) <= eps for i in range(4) for j in range(4))


def blender_env():
    """動いている Blender に同梱の OIDN と AgX の LUT を blendrt に教える"""
    env = os.environ.copy()
    res = bpy.utils.resource_path("LOCAL")  # .../Contents/Resources/5.3
    oidn = os.path.join(os.path.dirname(res), "lib", "libOpenImageDenoise.dylib")
    luts = os.path.join(res, "datafiles", "colormanagement", "luts")
    if "BLENDRT_OIDN" not in env and os.path.isfile(oidn):
        env["BLENDRT_OIDN"] = oidn
    if "BLENDRT_OCIO_LUTS" not in env and os.path.isdir(luts):
        env["BLENDRT_OCIO_LUTS"] = luts
    return env


# ---------------------------------------------------------------------------
# レンダーエンジン
# ---------------------------------------------------------------------------


class BlendrtRenderEngine(bpy.types.RenderEngine):
    bl_idname = ENGINE_ID
    bl_label = "blendrt"
    # マテリアルのプレビュー球は描かない
    bl_use_preview = False
    # マテリアルプレビュー表示は EEVEE で代用する（「レンダー」表示は view_draw で自前に描く）
    bl_use_eevee_viewport = True

    def render(self, depsgraph):
        if self.is_preview:
            return
        scene = depsgraph.scene
        prefs = get_prefs()
        binary = find_binary(prefs)
        if not binary:
            self.report({"ERROR"}, "blendrt の実行ファイルが見つかりません（アドオンの設定で指定してください）")
            return

        r = scene.render
        if r.use_border:
            self.report({"WARNING"}, "blendrt: ボーダー描画には未対応なので全体を描きます")

        # 書き出すのは評価前の元データなので、アニメーション描画（Ctrl+F12）ではフレームごとの
        # 動きが入らない。評価後と元データで位置がずれているオブジェクトがあれば知らせる。
        moved = [ob.name for ob in depsgraph.objects
                 if ob.original and not _same_matrix(ob.matrix_world, ob.original.matrix_world)]
        if moved:
            self.report({"WARNING"}, "blendrt: このフレームの動きは反映されません（"
                        + "、".join(moved[:3]) + (" ほか" if len(moved) > 3 else "") + "）")

        tmpdir = tempfile.mkdtemp(prefix="blendrt_")
        try:
            self._render_in(tmpdir, scene, binary)
        finally:
            if prefs and prefs.keep_temp:
                print(f"blendrt: 一時ファイル {tmpdir}")
            else:
                shutil.rmtree(tmpdir, ignore_errors=True)

    # ---- ビューポート（レンダープレビュー、簡易版） ----

    def view_update(self, context, depsgraph):
        # シーンが変わった。次の view_draw で書き出し直す。
        # 書き出し（libraries.write）の後に中身の無い更新が届くので、それは無視する
        if any(True for _ in depsgraph.updates):
            self._vp_dirty = True

    def view_draw(self, context, depsgraph):
        vp = getattr(self, "_vp", None)
        if vp is None:
            vp = self._vp = ViewportJob()
            _live_jobs.add(vp)
        scene = depsgraph.scene
        region = context.region
        w, h = region.width, region.height
        if w < 1 or h < 1:
            return

        binary = find_binary(get_prefs())
        if not binary:
            self.update_stats("blendrt", "実行ファイルが見つかりません")
            return

        pct = int(scene.blendrt.viewport_resolution)
        rw, rh = max(1, w * pct // 100), max(1, h * pct // 100)
        view = viewport_view(context, scene, rw, rh)
        key = (view, rw, rh, scene.blendrt.viewport_samples, scene.blendrt.denoise)

        if getattr(self, "_vp_dirty", True) or key != vp.key:
            if getattr(self, "_vp_dirty", True):
                vp.cancel()  # 書き出す .blend を読んでいる途中かもしれないので先に止める
                bpy.data.libraries.write(vp.blend_path, {scene}, path_remap="ABSOLUTE", compress=False)
                self._vp_dirty = False
            cmd = [
                binary, vp.blend_path,
                "--scene", scene.name,
                "--size", str(rw), str(rh),
                "--view", view,
                "-s", str(scene.blendrt.viewport_samples),
                "--denoise", scene.blendrt.denoise,
                "--raw", vp.raw_path, "--no-png",
                "--progress",
            ]
            vp.start(cmd, key, rw, rh)

        vp.upload()
        self.update_stats("blendrt", vp.status)
        if vp.texture is None:
            return
        gpu.state.blend_set("ALPHA_PREMULT")
        self.bind_display_space_shader(scene)
        draw_texture_2d(vp.texture, (0, 0), w, h)
        self.unbind_display_space_shader()
        gpu.state.blend_set("NONE")

    def __del__(self):
        vp = getattr(self, "_vp", None)
        if vp is not None:
            vp.close()

    def _render_in(self, tmpdir, scene, binary):
        blend_path = os.path.join(tmpdir, "scene.blend")
        exr_path = os.path.join(tmpdir, "render.exr")

        # シーンと、そこから参照されるもの（オブジェクト・メッシュ・マテリアル・画像…）を書き出す。
        # 外部画像のパスは一時フォルダからでも読めるよう絶対パスにする。
        self.update_stats("blendrt", "シーンを書き出し中")
        t0 = time.perf_counter()
        bpy.data.libraries.write(blend_path, {scene}, path_remap="ABSOLUTE", compress=False)
        t_export = time.perf_counter() - t0

        cmd = [
            binary, blend_path,
            "--scene", scene.name,
            "--exr", exr_path, "--no-png",
            "--progress",
            "--denoise", scene.blendrt.denoise,
        ]
        cycles = getattr(scene, "cycles", None)
        if cycles is not None:
            cmd += ["-s", str(cycles.samples)]

        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=blender_env(),
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        lines = queue.Queue()

        def reader(stream, tag):
            for line in stream:
                lines.put((tag, line.rstrip("\n")))
            lines.put((tag, None))

        threads = [
            threading.Thread(target=reader, args=(proc.stdout, "out"), daemon=True),
            threading.Thread(target=reader, args=(proc.stderr, "err"), daemon=True),
        ]
        for t in threads:
            t.start()

        log = []
        open_streams = 2
        self.update_stats("blendrt", "準備中")
        while open_streams:
            if self.test_break():
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                return
            try:
                tag, line = lines.get(timeout=0.05)
            except queue.Empty:
                continue
            if line is None:
                open_streams -= 1
                continue
            if line.startswith("PROGRESS "):
                done, total = (int(v) for v in line.split()[1:3])
                self.update_progress(done / max(total, 1))
                self.update_stats("blendrt", f"サンプル {done}/{total}")
                continue
            log.append(line)
            print(f"blendrt: {line}")
            if line.startswith("警告: "):
                self.report({"WARNING"}, "blendrt: " + line[len("警告: "):])

        code = proc.wait()
        if code != 0:
            err = next((l for l in reversed(log) if l.startswith("エラー: ")), None)
            self.report({"ERROR"}, "blendrt: " + (err[len("エラー: "):] if err else f"終了コード {code}"))
            return
        if not os.path.isfile(exr_path):
            self.report({"ERROR"}, "blendrt: 出力画像ができていません")
            return

        self.update_stats("blendrt", "画像を読み込み中")
        w = scene.render.resolution_x * scene.render.resolution_percentage // 100
        h = scene.render.resolution_y * scene.render.resolution_percentage // 100
        result = self.begin_result(0, 0, w, h)
        try:
            result.layers[0].load_from_file(exr_path)
        finally:
            self.end_result(result)
        print(f"blendrt: 書き出し {t_export:.2f} 秒")


def viewport_view(context, scene, rw, rh):
    """ビューポートの視点を blendrt の --view の形（33 個の数）にする"""
    rv3d = context.region_data
    space = context.space_data
    view_to_world = rv3d.view_matrix.inverted()
    proj = rv3d.window_matrix
    ortho = abs(proj[3][3] - 1.0) < 1e-6
    if rv3d.view_perspective == "CAMERA" and scene.camera and scene.camera.type == "CAMERA":
        clip_start = scene.camera.data.clip_start
    else:
        clip_start = space.clip_start
        if ortho:
            # 平行投影のビューポートは視点の後ろも映す（Blender は ±clip_end/2 の範囲を描く）
            view_to_world = view_to_world.copy()
            back = view_to_world.col[2].xyz * (space.clip_end * 0.5)
            view_to_world.translation = view_to_world.translation + back
    nums = [view_to_world[r][c] for r in range(4) for c in range(4)]
    nums += [proj[r][c] for r in range(4) for c in range(4)]
    nums.append(clip_start)
    return ",".join(f"{v:.7g}" for v in nums)


class ViewportJob:
    """ビューポート用の blendrt を裏で動かし、できた画像を受け取る"""

    def __init__(self):
        self.tmpdir = tempfile.mkdtemp(prefix="blendrt_vp_")
        self.blend_path = os.path.join(self.tmpdir, "scene.blend")
        self.raw_path = os.path.join(self.tmpdir, "view.raw")
        self.key = None
        self.proc = None
        self.gen = 0
        self.lock = threading.Lock()
        self.pending = None  # 裏で読んだ画像（まだテクスチャにしていない）
        self.texture = None
        self.status = "準備中"
        self.needs_redraw = False

    def start(self, cmd, key, w, h):
        self.cancel()
        self.key = key
        self.gen += 1
        gen = self.gen
        self.status = "準備中"
        try:
            os.remove(self.raw_path)
        except OSError:
            pass
        try:
            proc = subprocess.Popen(
                cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                env=blender_env(), text=True, encoding="utf-8", errors="replace",
            )
        except OSError as e:
            self.status = f"起動できません: {e}"
            return
        self.proc = proc
        threading.Thread(target=self._wait, args=(proc, gen, w, h), daemon=True).start()

    def _wait(self, proc, gen, w, h):
        last_err = ""
        for line in proc.stderr:
            if gen != self.gen:
                break
            line = line.rstrip("\n")
            if line.startswith("PROGRESS "):
                done, total = line.split()[1:3]
                self.status = f"サンプル {done}/{total}"
                self.needs_redraw = True
            elif line.startswith("エラー: "):
                last_err = line[len("エラー: "):]
        code = proc.wait()
        if gen != self.gen:
            return
        if code != 0:
            self.status = f"エラー: {last_err or code}"
            self.needs_redraw = True
            return
        try:
            px = np.fromfile(self.raw_path, dtype="<f4")
        except OSError:
            return
        if px.size != w * h * 4:
            return
        # blendrt は上の行から、テクスチャは下の行から
        px = np.ascontiguousarray(px.reshape(h, w, 4)[::-1])
        with self.lock:
            self.pending = (w, h, px)
        self.status = f"完了 {self.key[3]} サンプル"
        self.needs_redraw = True

    def upload(self):
        """裏で読んだ画像をテクスチャにする（描画スレッドで呼ぶ）"""
        with self.lock:
            p, self.pending = self.pending, None
        if p is None:
            return
        w, h, px = p
        buf = gpu.types.Buffer("FLOAT", w * h * 4, px.ravel())
        self.texture = gpu.types.GPUTexture((w, h), format="RGBA16F", data=buf)

    def cancel(self):
        self.gen += 1
        proc, self.proc = self.proc, None
        if proc is not None and proc.poll() is None:
            proc.kill()
            proc.wait()

    def close(self):
        self.cancel()
        _live_jobs.discard(self)
        shutil.rmtree(self.tmpdir, ignore_errors=True)


# 動いているビューポートのジョブ。描き終わったらタイマーでビューポートを再描画する
_live_jobs = set()


def _redraw_timer():
    if any(j.needs_redraw for j in list(_live_jobs)):
        for j in list(_live_jobs):
            j.needs_redraw = False
        wm = bpy.context.window_manager
        for win in wm.windows if wm else ():
            for area in win.screen.areas:
                if area.type == "VIEW_3D":
                    area.tag_redraw()
    return 0.1


# ---------------------------------------------------------------------------
# パネル
# ---------------------------------------------------------------------------


class BlendrtPanel:
    bl_space_type = "PROPERTIES"
    bl_region_type = "WINDOW"

    @classmethod
    def poll(cls, context):
        return context.engine == ENGINE_ID


class RENDER_PT_blendrt_sampling(BlendrtPanel, bpy.types.Panel):
    bl_label = "サンプリング"
    bl_context = "render"

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        scene = context.scene
        cycles = getattr(scene, "cycles", None)
        col = layout.column()
        if cycles is not None:
            col.prop(cycles, "samples", text="サンプル数")
        else:
            col.label(text="Cycles アドオンが無効なので既定値（1024）で描きます", icon="INFO")
        col.prop(scene.blendrt, "denoise")
        col = layout.column(heading="ビューポート")
        col.prop(scene.blendrt, "viewport_samples", text="サンプル数")
        col.prop(scene.blendrt, "viewport_resolution", text="解像度")


class RENDER_PT_blendrt_light_paths(BlendrtPanel, bpy.types.Panel):
    bl_label = "ライトパス"
    bl_context = "render"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return super().poll(context) and getattr(context.scene, "cycles", None) is not None

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        cycles = context.scene.cycles

        col = layout.column(align=True)
        col.prop(cycles, "max_bounces", text="バウンス 合計")
        col.prop(cycles, "diffuse_bounces", text="拡散")
        col.prop(cycles, "glossy_bounces", text="光沢")
        col.prop(cycles, "transmission_bounces", text="透過")
        col.prop(cycles, "transparent_max_bounces", text="透明")

        col = layout.column(align=True)
        col.prop(cycles, "sample_clamp_direct", text="クランプ 直接光")
        col.prop(cycles, "sample_clamp_indirect", text="間接光")

        col = layout.column()
        col.prop(cycles, "blur_glossy", text="Filter Glossy")
        col.prop(cycles, "filter_width", text="ピクセルフィルタ幅")


def draw_node_view(layout, id_data, output_type, input_name):
    """Cycles と同じく、出力ノードの入力からつながるノードをパネルに並べる"""
    from bpy_extras.node_utils import find_node_input

    # Blender 5 では use_nodes が無くなり常にノードを使う
    if id_data.node_tree is None or not getattr(id_data, "use_nodes", True):
        if hasattr(id_data, "use_nodes"):
            layout.prop(id_data, "use_nodes", icon="NODETREE")
        else:
            layout.label(text="ノードツリーがありません")
        return
    ntree = id_data.node_tree
    node = ntree.get_output_node("CYCLES")
    if node is None or node.bl_idname != output_type:
        layout.label(text="出力ノードがありません")
        return
    inp = find_node_input(node, input_name)
    if inp:
        layout.template_node_view(ntree, node, inp)


class MATERIAL_PT_blendrt_surface(BlendrtPanel, bpy.types.Panel):
    bl_label = "サーフェス"
    bl_context = "material"

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw(self, context):
        self.layout.use_property_split = True
        draw_node_view(self.layout, context.material, "ShaderNodeOutputMaterial", "Surface")


class WORLD_PT_blendrt_surface(BlendrtPanel, bpy.types.Panel):
    bl_label = "サーフェス"
    bl_context = "world"

    @classmethod
    def poll(cls, context):
        return context.world is not None and super().poll(context)

    def draw(self, context):
        self.layout.use_property_split = True
        draw_node_view(self.layout, context.world, "ShaderNodeOutputWorld", "Surface")


class DATA_PT_blendrt_light(BlendrtPanel, bpy.types.Panel):
    bl_label = "ライト"
    bl_context = "data"

    @classmethod
    def poll(cls, context):
        return context.light is not None and super().poll(context)

    def draw(self, context):
        layout = self.layout
        light = context.light
        layout.row().prop(light, "type", expand=True)
        layout.use_property_split = True
        layout.use_property_decorate = False

        col = layout.column()
        col.prop(light, "color")
        col.prop(light, "energy")
        if light.type in {"POINT", "SPOT"}:
            col.prop(light, "shadow_soft_size", text="半径")
        elif light.type == "SUN":
            col.prop(light, "angle")
        elif light.type == "AREA":
            col.prop(light, "shape")
            sub = col.column(align=True)
            if light.shape in {"SQUARE", "DISK"}:
                sub.prop(light, "size")
            else:
                sub.prop(light, "size", text="サイズ X")
                sub.prop(light, "size_y", text="Y")
        if light.type == "SPOT":
            col.separator()
            col.prop(light, "spot_size", text="角度")
            col.prop(light, "spot_blend", text="ぼかし", slider=True)
            col.prop(light, "show_cone")


# Blender 標準の汎用パネル（出力・寸法・色管理・カメラ・オブジェクトなど）にも blendrt を追加する。
# 自前で描き直すもの、プレビュー（描かない）は除く。
EXCLUDE_PANELS = {
    "DATA_PT_light",
    "DATA_PT_spot",
    "DATA_PT_preview",
    "MATERIAL_PT_preview",
    "WORLD_PT_preview",
    "VIEWLAYER_PT_layer_passes",
}


def compat_panels():
    for panel in bpy.types.Panel.__subclasses__():
        engines = getattr(panel, "COMPAT_ENGINES", None)
        if engines and "BLENDER_RENDER" in engines and panel.__name__ not in EXCLUDE_PANELS:
            yield panel


def add_compat():
    for panel in compat_panels():
        # 親クラスと共有している集合を書き換えないよう、新しい集合をそのクラスに持たせる
        panel.COMPAT_ENGINES = set(panel.COMPAT_ENGINES) | {ENGINE_ID}


def remove_compat():
    for panel in bpy.types.Panel.__subclasses__():
        engines = getattr(panel, "COMPAT_ENGINES", None)
        if engines and ENGINE_ID in engines:
            panel.COMPAT_ENGINES = set(engines) - {ENGINE_ID}


# ---------------------------------------------------------------------------
# 登録
# ---------------------------------------------------------------------------

classes = (
    BlendrtPreferences,
    BlendrtSceneSettings,
    BlendrtRenderEngine,
    RENDER_PT_blendrt_sampling,
    RENDER_PT_blendrt_light_paths,
    MATERIAL_PT_blendrt_surface,
    WORLD_PT_blendrt_surface,
    DATA_PT_blendrt_light,
)


def register():
    for c in classes:
        bpy.utils.register_class(c)
    bpy.types.Scene.blendrt = PointerProperty(type=BlendrtSceneSettings)
    add_compat()
    bpy.app.timers.register(_redraw_timer, persistent=True)


def unregister():
    if bpy.app.timers.is_registered(_redraw_timer):
        bpy.app.timers.unregister(_redraw_timer)
    for j in list(_live_jobs):
        j.close()
    remove_compat()
    del bpy.types.Scene.blendrt
    for c in reversed(classes):
        bpy.utils.unregister_class(c)
