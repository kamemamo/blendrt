"""blendrt を Blender のレンダーエンジンとして使うアドオン（段階 3）。

Rust で書いた blendrt を Python モジュール（blendrt_core）として Blender の中で動かす。
形状・ライト・カメラは Blender が評価した後のもの（モディファイア・ジオメトリノード・
アニメーション込み）を numpy 配列で渡し、マテリアルとワールドは小さな .blend に書き出して読む。

- F12: 描いたリニア画像を EXR にして描画結果に読み込む。表示変換は Blender の色管理がかける。
- レンダープレビュー: GPU のシーンを持ち続け、視点が変わったら累積だけやり直して
  1, 2, 4, 8 … サンプルと少しずつ足しながら表示する。形状はオブジェクトごとに GPU に載せて
  インスタンス AS で置くので、オブジェクトを動かしたときは置き場所だけを更新する。
  形状やマテリアルは変わったものだけ載せ直す。視点やシーンを操作している間は解像度を下げる。
"""

import os
import shutil
import tempfile
import threading
import time

import bpy
import gpu
import numpy as np
from bpy.props import EnumProperty, IntProperty, PointerProperty
from gpu_extras.presets import draw_texture_2d

from . import export

ENGINE_ID = "BLENDRT"

try:
    from . import blendrt_core as core
    CORE_ERROR = None
except ImportError as e:  # ビルドしていない、または別の環境向けのモジュール
    core = None
    CORE_ERROR = str(e)


# ---------------------------------------------------------------------------
# 設定
# ---------------------------------------------------------------------------


class BlendrtPreferences(bpy.types.AddonPreferences):
    bl_idname = __package__

    def draw(self, context):
        layout = self.layout
        if core is None:
            layout.label(text=f"blendrt_core を読み込めません: {CORE_ERROR}", icon="ERROR")
        else:
            layout.label(text=f"blendrt_core {core.__version__}", icon="CHECKMARK")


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
        default=64,
        min=1,
        soft_max=1024,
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
    navigation_resolution: EnumProperty(
        name="操作中の解像度",
        description="視点やオブジェクトを動かしている間は、レンダープレビューの解像度をさらに下げて軽くする",
        items=[
            ("2", "1/2", "縦横を半分にする"),
            ("4", "1/4", "縦横を 1/4 にする"),
            ("1", "下げない", ""),
        ],
        default="2",
    )


def setup_env():
    """動いている Blender に同梱の OIDN と AgX の LUT を blendrt に教える（同じプロセスの環境変数）"""
    res = bpy.utils.resource_path("LOCAL")  # .../Contents/Resources/5.3
    oidn = os.path.join(os.path.dirname(res), "lib", "libOpenImageDenoise.dylib")
    luts = os.path.join(res, "datafiles", "colormanagement", "luts")
    if "BLENDRT_OIDN" not in os.environ and os.path.isfile(oidn):
        os.environ["BLENDRT_OIDN"] = oidn
    if "BLENDRT_OCIO_LUTS" not in os.environ and os.path.isdir(luts):
        os.environ["BLENDRT_OCIO_LUTS"] = luts


def render_size(scene):
    r = scene.render
    return max(1, r.resolution_x * r.resolution_percentage // 100), max(1, r.resolution_y * r.resolution_percentage // 100)


def final_samples(scene):
    c = getattr(scene, "cycles", None)
    return c.samples if c is not None else 1024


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

    # ---- F12 ----

    def render(self, depsgraph):
        if self.is_preview:
            return
        if core is None:
            self.report({"ERROR"}, f"blendrt: blendrt_core を読み込めません（{CORE_ERROR}）")
            return
        scene = depsgraph.scene
        if scene.render.use_border:
            self.report({"WARNING"}, "blendrt: ボーダー描画には未対応なので全体を描きます")
        tmpdir = tempfile.mkdtemp(prefix="blendrt_")
        try:
            self._render(depsgraph, scene, tmpdir)
        except Exception as e:
            self.report({"ERROR"}, f"blendrt: {e}")
        finally:
            shutil.rmtree(tmpdir, ignore_errors=True)

    def _render(self, depsgraph, scene, tmpdir):
        w, h = render_size(scene)
        spp = final_samples(scene)
        t0 = time.perf_counter()
        self.update_stats("blendrt", "シーンを集めています")
        sc = export.build_scene(core, depsgraph, tmpdir, w, h, spp)
        t1 = time.perf_counter()
        self.update_stats("blendrt", "GPU に載せています")
        # 複製が多すぎなければワールド座標に展開して速く描く
        r = core.Renderer(sc, flatten=True)
        t2 = time.perf_counter()
        for msg in r.warnings():
            self.report({"WARNING"}, "blendrt: " + msg)

        done = 0
        while done < spp:
            if self.test_break():
                return
            done = r.render(min(16, spp - done))
            self.update_progress(done / spp)
            self.update_stats("blendrt", f"サンプル {done}/{spp}")
        t3 = time.perf_counter()
        if self.test_break():
            return

        self.update_stats("blendrt", "デノイズ中")
        exr = os.path.join(tmpdir, "render.exr")
        r.save_exr(exr, scene.blendrt.denoise)
        result = self.begin_result(0, 0, w, h)
        try:
            result.layers[0].load_from_file(exr)
        finally:
            self.end_result(result)
        t4 = time.perf_counter()
        print(f"blendrt: {r.triangle_count()} 三角形, {r.device_name()} / 集める {t1 - t0:.2f} 秒, "
              f"GPU 準備 {t2 - t1:.2f} 秒, 描画 {t3 - t2:.2f} 秒, デノイズと保存 {t4 - t3:.2f} 秒")

    # ---- ビューポート（レンダープレビュー） ----

    def view_update(self, context, depsgraph):
        vp = self._viewport()
        # マテリアルの書き出し（libraries.write）の後に中身の無い更新が届くので、それは無視する
        updates = list(depsgraph.updates)
        if not updates:
            return
        vp.note_updates(updates)

    def view_draw(self, context, depsgraph):
        vp = self._viewport()
        scene = depsgraph.scene
        region = context.region
        w, h = region.width, region.height
        if w < 1 or h < 1:
            return
        if core is None:
            self.update_stats("blendrt", "blendrt_core を読み込めません")
            return
        if vp.failed:
            # 裏のスレッドで失敗した: GPU の中身が分からないので全部送り直す
            vp.failed = False
            vp.cache.forget_gpu()
            vp.scene_dirty = True

        now = time.monotonic()
        view = viewport_view(context, scene)
        if view != vp.last_view:
            if vp.last_view is not None:
                vp.last_change = now
            vp.last_view = view
        # 操作している間（最後の変化から少しの間）は解像度を下げる
        settings = scene.blendrt
        div = int(settings.navigation_resolution)
        vp.moving = div > 1 and now - vp.last_change < NAV_HOLD
        pct = int(settings.viewport_resolution)
        rw, rh = max(1, w * pct // 100), max(1, h * pct // 100)
        if vp.moving:
            rw, rh = max(1, rw // div), max(1, rh // div)
        key = (view, rw, rh, settings.viewport_samples, settings.denoise)

        new_scene = None
        if vp.scene_dirty:
            vp.scene_dirty = False
            try:
                new_scene = export.build_scene(
                    core, depsgraph, vp.tmpdir, rw, rh, settings.viewport_samples,
                    with_camera=False, cache=vp.cache)
            except Exception as e:
                vp.status = f"エラー: {e}"
                new_scene = None
                vp.key = None
        if new_scene is not None or key != vp.key:
            # 操作をやめて解像度だけが上がった（視点もシーンも同じ）
            upgrade = (new_scene is None and vp.key is not None and key[0] == vp.key[0] and key[3:] == vp.key[3:]
                       and rw * rh > vp.key[1] * vp.key[2])
            vp.key = key
            vp.start(new_scene, view, rw, rh, settings.viewport_samples, settings.denoise, vp.moving, upgrade)

        vp.upload()
        self.update_stats("blendrt", vp.status)
        if vp.texture is None:
            return
        gpu.state.blend_set("ALPHA_PREMULT")
        self.bind_display_space_shader(scene)
        draw_texture_2d(vp.texture, (0, 0), w, h)
        self.unbind_display_space_shader()
        gpu.state.blend_set("NONE")

    def _viewport(self):
        vp = getattr(self, "_vp", None)
        if vp is None:
            vp = self._vp = ViewportSession()
            _live_sessions.add(vp)
        return vp

    def __del__(self):
        vp = getattr(self, "_vp", None)
        if vp is not None:
            vp.close()


def viewport_view(context, scene):
    """ビューポートの視点（視点→ワールド行列, 投影行列, ニアクリップ）を数の tuple にする"""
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
    return (tuple(export.flat(view_to_world)), tuple(export.flat(proj)), float(clip_start))


# 最後に視点やシーンが変わってから、この秒数は「操作中」として解像度を下げる
NAV_HOLD = 0.25

# マテリアルとして読み直す必要があるデータの種類
MATERIAL_TYPES = (bpy.types.Material, bpy.types.World, bpy.types.Image, bpy.types.NodeTree, bpy.types.Texture)
# 形状を持つデータの種類（オブジェクト以外）
DATA_TYPES = (bpy.types.Mesh, bpy.types.Curve, bpy.types.MetaBall)


class ViewportSession:
    """ビューポート用のレンダラーを持ち、裏のスレッドで少しずつサンプルを足す"""

    def __init__(self):
        self.tmpdir = tempfile.mkdtemp(prefix="blendrt_vp_")
        self.cache = export.SceneCache()
        self.scene_dirty = True
        self.key = None
        self.renderer = None
        self.thread = None
        self.gen = 0
        self.lock = threading.Lock()
        self.pending = None  # 裏で読んだ画像（まだテクスチャにしていない）
        self.texture = None
        self.status = "準備中"
        self.needs_redraw = False
        self.failed = False  # 裏のスレッドでシーンの反映に失敗した
        self.last_view = None
        self.last_change = 0.0  # 最後に視点やシーンが変わった時刻
        self.moving = False  # 操作中として解像度を下げている
        self.final_denoise = None  # 描き終えた画像を出したときのデノイズ（None = まだ）
        self.shown = None  # 最後に出した画像の (サンプル数, 幅, 高さ)

    def note_updates(self, updates):
        """depsgraph の更新を見て、何を作り直すかを決める"""
        changed = False
        for u in updates:
            idb = u.id
            if u.is_updated_geometry:
                if isinstance(idb, bpy.types.Object):
                    self.cache.drop_object(idb.name)
                elif isinstance(idb, DATA_TYPES):
                    self.cache.drop_data(idb.name)
            if isinstance(idb, MATERIAL_TYPES):
                self.cache.materials_dirty = True
                changed = True
            elif u.is_updated_geometry or u.is_updated_transform or isinstance(idb, bpy.types.Light):
                changed = True
        # 選択の切り替えなど、絵の変わらない更新でもシーンは作り直す（レンダラーが変化なしと判断して累積を続ける）
        self.scene_dirty = True
        if changed:
            self.last_change = time.monotonic()

    def start(self, scene_data, view, w, h, target, denoise, moving=False, upgrade=False):
        """描き直しを始める。scene_data があれば GPU のシーンも更新する。
        moving: 操作中。最初の 1 枚はデノイズせずにすぐ出す
        upgrade: 解像度だけが上がった。今の画像と同じくらいきれいになるまで出さない"""
        self.gen += 1
        prev = self.thread
        self.thread = threading.Thread(
            target=self._run, args=(prev, self.gen, scene_data, view, w, h, target, denoise, moving, upgrade), daemon=True)
        self.thread.start()

    def _run(self, prev, gen, scene_data, view, w, h, target, denoise, moving, upgrade):
        # 前のスレッドが今の 1 回分を終えるのを待つ（レンダラーは同時に使えない）
        if prev is not None:
            prev.join()
        try:
            changed = False
            if scene_data is not None:
                # シーンは飛ばさずに必ず反映する（次のシーンがこのシーンで載せた形状を使い回すため）
                if self.renderer is None:
                    self.status = "GPU に載せています"
                    self.needs_redraw = True
                    self.renderer = core.Renderer(scene_data)
                    changed = True
                else:
                    changed = self.renderer.update(scene_data)
            if gen != self.gen:
                return
            r = self.renderer
            if r is None:
                return
            view_to_world, proj, clip = view
            changed |= r.set_view(list(view_to_world), list(proj), clip, w, h)
            if changed:
                self.final_denoise = None
            done = r.samples_done()
            if done >= target and self.final_denoise == denoise:
                return  # 何も変わっていない。出している画像のまま
            step = 1 if done == 0 else 16
            first = True
            # 操作をやめて解像度を上げたときは、低い解像度で描き進めた画像を出したままにし、
            # 面積あたりのサンプル数がその 1/4 に届いてから差し替える（1 サンプルをデノイズした絵は
            # ボワッとしたむらが出るので、すぐに差し替えると一瞬きたなくなる）
            hold = 0
            if upgrade and self.shown is not None:
                spp, sw, sh = self.shown
                hold = min(target, int(spp * sw * sh / (w * h) / 4))
            while True:
                # 最初の 1 枚は、次の描き直しが来ていても出す（操作が続いても絵が止まらないように）
                if gen != self.gen and not first:
                    return
                if done < target:
                    done = r.render(min(step, target - done))
                    step = min(step * 2, 16)
                    if gen != self.gen and not first:
                        return  # 描いている間に次の描き直しが来た。デノイズする前にやめる
                last = done >= target
                if done < hold and not last:
                    first = False  # 前の画像が出ているので、次の描き直しが来たらすぐやめてよい
                    continue
                # 途中の絵もデノイズして出す（Cycles と同じ。止めたあとに解像度を上げて描き直しても、ノイズの多い絵に戻らない）。
                # ただし操作中の最初の 1 枚は、操作についていけるようにデノイズせずに出す
                dn = "off" if moving and first and not last else denoise
                px = r.read(dn)
                if gen != self.gen and not first:
                    return
                first = False
                arr = np.frombuffer(px, dtype=np.float32).reshape(h, w, 4)[::-1]
                with self.lock:
                    self.pending = (w, h, np.ascontiguousarray(arr))
                self.shown = (done, w, h)
                self.status = f"サンプル {done}/{target}" + ("（デノイズ済み）" if dn != "off" else "")
                self.needs_redraw = True
                if last:
                    self.final_denoise = denoise
                    return
        except Exception as e:
            self.status = f"エラー: {e}"
            self.failed = True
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

    def close(self):
        self.gen += 1
        _live_sessions.discard(self)
        self.renderer = None
        shutil.rmtree(self.tmpdir, ignore_errors=True)


# 動いているビューポートのセッション。描けたらタイマーでビューポートを再描画する
_live_sessions = set()


def _redraw_timer():
    now = time.monotonic()
    for s in list(_live_sessions):
        # 操作が止まったら元の解像度で描き直す
        if s.moving and now - s.last_change >= NAV_HOLD:
            s.moving = False
            s.needs_redraw = True
    if any(s.needs_redraw for s in list(_live_sessions)):
        for s in list(_live_sessions):
            s.needs_redraw = False
        wm = bpy.context.window_manager
        for win in wm.windows if wm else ():
            for area in win.screen.areas:
                if area.type == "VIEW_3D":
                    area.tag_redraw()
    return 0.05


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
        col.prop(scene.blendrt, "navigation_resolution", text="操作中")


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


# 汎用ではないが blendrt でも使う標準のパネル。マテリアルスロットの一覧は Blender 5 から
# エンジンごと（EEVEE 用と Cycles 用）になったので、これが無いとマテリアルタブが空になる
EXTRA_PANELS = {
    "EEVEE_MATERIAL_PT_context_material",
}


def compat_panels():
    for panel in bpy.types.Panel.__subclasses__():
        engines = getattr(panel, "COMPAT_ENGINES", None)
        if not engines or panel.__name__ in EXCLUDE_PANELS:
            continue
        if "BLENDER_RENDER" in engines or panel.__name__ in EXTRA_PANELS:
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
    setup_env()
    bpy.app.timers.register(_redraw_timer, persistent=True)


def unregister():
    if bpy.app.timers.is_registered(_redraw_timer):
        bpy.app.timers.unregister(_redraw_timer)
    for s in list(_live_sessions):
        s.close()
    remove_compat()
    del bpy.types.Scene.blendrt
    for c in reversed(classes):
        bpy.utils.unregister_class(c)
