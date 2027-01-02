"""Utsuroi（中の名前は blendrt）を Blender のレンダーエンジンとして使うアドオン（段階 3）。

画面に出る名前は Utsuroi。エンジンの ID・設定の保存先・モジュールの名前は、今までの .blend を開けるように blendrt のまま。

Rust で書いた blendrt を Python モジュール（blendrt_core）として Blender の中で動かす。
形状・ライト・カメラは Blender が評価した後のもの（モディファイア・ジオメトリノード・
アニメーション込み）を numpy 配列で渡し、マテリアルとワールドは小さな .blend に書き出して読む。

- F12: ビューレイヤーごとに描き、Combined（アルファ込み）と有効にしたデータパス（深度・ミスト・
  法線・位置・UV・インデックス）を描画結果に書き込む。ボーダー描画と透過フィルムにも対応する。
  表示変換は Blender の色管理がかける。
- blendrt 独自の光（段階 7）: 霧の中の光の筋、分光（ガラスの虹色）、猫目ボケ（描画の中でかける）と、
  ブルーム・光芒・色収差・周辺減光（描いた後のリニアの絵にかける）。F12 とレンダープレビューの両方に効く。
- レンダープレビュー: GPU のシーンを持ち続け、視点が変わったら累積だけやり直して
  1, 2, 4, 8 … サンプルと少しずつ足しながら表示する。形状はオブジェクトごとに GPU に載せて
  インスタンス AS で置くので、オブジェクトを動かしたときは置き場所だけを更新する。
  形状やマテリアルは変わったものだけ載せ直す。視点やシーンを操作している間は解像度を下げる。
"""

import math
import os
import shutil
import tempfile
import threading
import time

import bpy
import gpu
import numpy as np
from bpy.props import BoolProperty, EnumProperty, FloatProperty, FloatVectorProperty, IntProperty, PointerProperty, StringProperty
from gpu_extras.presets import draw_texture_2d
from mathutils import Vector

from . import export, ha, hanabi, hotaru, motion, pinto, yuki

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

    # .blend でなく Blender の設定に持つ（人からもらった .blend を開いただけで待ち受けないように）
    share: BoolProperty(
        name="ほかの Mac と分けて描く",
        description="F12 で描いている間、手伝いに来た Mac にサンプルを分ける。家の中のネットワークか Thunderbolt の直結で使う（通信は暗号にしない）",
        default=False,
    )

    def draw(self, context):
        layout = self.layout
        layout.prop(self, "share")
        if core is None:
            layout.label(text=f"blendrt_core を読み込めません: {CORE_ERROR}", icon="ERROR")
        else:
            layout.label(text=f"blendrt_core {core.__version__}", icon="CHECKMARK")


def preferences():
    """アドオンの設定。スクリプトから直接登録したときなどは None"""
    a = bpy.context.preferences.addons.get(__package__)
    return a.preferences if a else None


class RENDER_OT_blendrt_deyes_install(bpy.types.Operator):
    bl_idname = "render.blendrt_deyes_install"
    bl_label = "DEYES の重みを入れる"
    bl_description = "Hugging Face の vv1233/DEYES から自分でダウンロードした deyes_default.pt を選ぶ。中身を確かめてから、Utsuroi の置き場所に写す"

    filepath: StringProperty(subtype="FILE_PATH")
    filter_glob: StringProperty(default="*.pt", options={"HIDDEN"})

    def invoke(self, context, event):
        context.window_manager.fileselect_add(self)
        return {"RUNNING_MODAL"}

    def execute(self, context):
        try:
            to = core.deyes_install(bpy.path.abspath(self.filepath))
        except Exception as e:
            self.report({"ERROR"}, f"Utsuroi: {e}")
            return {"CANCELLED"}
        self.report({"INFO"}, f"DEYES の重みを入れました（{to}）")
        return {"FINISHED"}


class RENDER_OT_blendrt_worker_command(bpy.types.Operator):
    bl_idname = "render.blendrt_worker_command"
    bl_label = "手伝う Mac で打つコマンドをコピー"
    bl_description = "手伝う Mac のターミナルで、blendrt を置いたフォルダに移ってから貼り付ける。合言葉が入っているので人に見せない"

    def execute(self, context):
        if core is None:
            self.report({"ERROR"}, f"Utsuroi: blendrt_core を読み込めません（{CORE_ERROR}）")
            return {"CANCELLED"}
        try:
            context.window_manager.clipboard = core.worker_command()
        except Exception as e:
            self.report({"ERROR"}, f"Utsuroi: {e}")
            return {"CANCELLED"}
        self.report({"INFO"}, "コマンドをコピーしました")
        return {"FINISHED"}


# ---- 一日を一度に描く（段階 92） ----

DAY_MAX = 16  # day.rs の DAY_MAX と同じ


def day_hours(b):
    """描く時刻の並び（地方時）。使わないなら空"""
    if not b.use_day:
        return []
    n = b.day_count
    return [b.day_from + (b.day_to - b.day_from) * i / (n - 1) if n > 1 else b.day_from for i in range(n)]


def day_clock(hour):
    """7.5 → 0730（day.rs の clock と同じ）"""
    m = math.floor(hour * 60.0 + 0.5)
    return f"{m // 60:02}{m % 60:02}"


def day_show(b, hours):
    """描画結果にそのまま出す（Combined に入れる）時刻の番号"""
    return min(range(len(hours)), key=lambda i: abs(hours[i] - b.day_show))


def _day_changed(self, context):
    """時刻ごとのパスを、コンポジターの Render Layers ノードの出力にも反映する"""
    if context is not None and context.view_layer is not None:
        context.view_layer.update_render_passes()


_day_shots = []  # 保存を待つ時刻ごとの絵（レイヤー名, 時刻, 幅, 高さ, 下の行からの RGBA）
DAY_IMAGE = ".blendrt_day"  # 保存に使う画像の名前


def _day_image_free():
    im = bpy.data.images.get(DAY_IMAGE)
    if im is not None:
        bpy.data.images.remove(im)


@bpy.app.handlers.persistent
def _day_begin(scene, *_):
    """描き始める前に、保存に使う画像を作る。フレームの合間に画像を作ったり消したりすると、アニメーションの途中で Blender が落ちる"""
    _day_shots.clear()
    b = scene.blendrt
    if scene.render.engine == ENGINE_ID and b.use_day and b.day_save and bpy.data.images.get(DAY_IMAGE) is None:
        im = bpy.data.images.new(DAY_IMAGE, 1, 1, alpha=True, float_buffer=True)
        im.alpha_mode = "PREMUL"


@bpy.app.handlers.persistent
def _day_end(scene, *_):
    _day_shots.clear()
    if bpy.app.background:
        _day_image_free()
    else:
        bpy.app.timers.register(_day_image_free)  # 画面のスレッドで消す


@bpy.app.handlers.persistent
def _day_clear(scene, *_):
    _day_shots.clear()


@bpy.app.handlers.persistent
def _day_save(scene, *_):
    """1 フレーム描き終わるたびに、時刻ごとの絵を出力先に保存する。色の変換と形式は、シーンの設定のまま"""
    if not _day_shots:
        return
    im = bpy.data.images.get(DAY_IMAGE)
    base, ext = os.path.splitext(bpy.path.abspath(scene.render.frame_path(frame=scene.frame_current)))
    many = len({s[0] for s in _day_shots}) > 1
    try:
        if scene.render.is_movie_format:
            raise RuntimeError("出力の形式が動画です")
        if im is None:
            raise RuntimeError("保存に使う画像がありません")
        os.makedirs(os.path.dirname(base) or ".", exist_ok=True)
        for layer, clock, w, h, px in _day_shots:
            path = f"{base}_{bpy.path.clean_name(layer) + '_' if many else ''}{clock}{ext}"
            if tuple(im.size) != (w, h):
                im.scale(w, h)
            im.pixels.foreach_set(px)
            im.save_render(path, scene=scene)
            print(f"Utsuroi: 保存 {path}")
    except (OSError, RuntimeError) as e:
        print(f"Utsuroi: 時刻ごとの絵を保存できません: {e}")
    finally:
        _day_shots.clear()


# 描画の始めと終わり、フレームの前後に呼ばれるもの
DAY_HANDLERS = (("render_init", _day_begin), ("render_pre", _day_clear), ("render_post", _day_save), ("render_complete", _day_end),
                ("render_cancel", _day_end))


def _film_update(self, context):
    """フィルムを替えたら、「合わせる光」をそのフィルムのフィルターなしに合わせる（自分で決めた値は残す）"""
    native = 3200.0 if self.film == "EK5254" else 6500.0
    if self.film_kelvin in {3200.0, 6500.0} and self.film_kelvin != native:
        self.film_kelvin = native


class BlendrtSceneSettings(bpy.types.PropertyGroup):
    denoise: EnumProperty(
        name="デノイズ",
        items=[
            ("auto", "自動", "OIDN があれば OIDN、無ければ À-Trous"),
            ("oidn", "OIDN", "Intel Open Image Denoise（Blender 同梱のものを使う）"),
            ("deyes", "DEYES", "F12 の仕上げ用。OIDN より時間がかかるが、多くの場面で細部がよく残る。重みのファイルが要る。レンダープレビューでは OIDN になる"),
            ("atrous", "À-Trous", "Utsuroi 内蔵の簡易デノイザー"),
            ("off", "なし", "デノイズしない"),
        ],
        default="auto",
    )
    adaptive: BoolProperty(
        name="きれいな所を早く止める",
        description="F12 で、きれいになった所から描くのを止めて、ノイズの残る所だけを描き続ける。サンプル数が上限になる。"
                    "30 サンプルほどまでは全部を描く。デノイズで細部がぼける場面では、得にならないことがある",
        default=False,
    )
    adaptive_limit: FloatProperty(
        name="許す差",
        description="描くのを止めてよいと見なす誤差の見積もり（0〜255 の明るさで）。小さいほどきれいで、時間がかかる",
        default=1.0,
        min=0.05,
        soft_min=0.3,
        soft_max=3.0,
        max=50.0,
        precision=2,
        step=10,
    )
    double: BoolProperty(
        name="2 倍で描いて縮める",
        description="F12 で、縦横 2 倍の大きさでサンプルを 1/4 にして描き、デノイズしてから元の大きさに縮める。"
                    "細い線や模様が残りやすい。時間は 1 割ほど増えることがあり、メモリも多く使う（1920×1080 で約 2 倍）。"
                    "サンプル数が少なく、ノイズの多い場面には向かない",
        default=False,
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

    # ---- blendrt 独自の光（段階 7） ----
    use_fog: BoolProperty(name="霧（光の筋）", description="空気中に薄い霧を入れ、光源や窓から差し込む光の筋を描く", default=False)
    fog_density: FloatProperty(
        name="濃さ", description="霧の濃さ（1 m あたりに散乱・吸収される割合）", default=0.05, min=0.0, soft_max=1.0, precision=3, step=1)
    fog_color: FloatVectorProperty(
        name="色", description="霧が光を散乱する色（白ほど明るい霧。残りは吸収される）",
        subtype="COLOR", size=3, default=(1.0, 1.0, 1.0), min=0.0, max=1.0)
    fog_anisotropy: FloatProperty(
        name="前方散乱", description="正: 光源の方を見ると明るい（光の筋がはっきりする）。0: どの向きにも同じ。負: 後ろに返す",
        default=0.6, min=-0.95, max=0.95)
    fog_radius: FloatProperty(
        name="範囲", description="カメラからこの距離までを霧で満たす（その外の空や遠景は霧の向こうに見える）",
        default=100.0, min=0.01, soft_max=1000.0, subtype="DISTANCE", unit="LENGTH")

    use_bloom: BoolProperty(name="ブルーム", description="明るい所の光を周りに柔らかくにじませる", default=False)
    bloom_intensity: FloatProperty(name="強さ", default=0.1, min=0.0, soft_max=1.0)
    bloom_threshold: FloatProperty(
        name="しきい値", description="これより明るい所（リニアの輝度）だけがにじむ。ブルームと光芒で共通", default=1.0, min=0.0, soft_max=10.0)
    bloom_radius: FloatProperty(name="広がり", description="大きいほど遠くまでにじむ", default=0.7, min=0.0, max=1.0, subtype="FACTOR")

    use_glare: BoolProperty(name="光芒", description="明るい所から星形の光の筋を伸ばす", default=False)
    glare_intensity: FloatProperty(name="強さ", default=0.3, min=0.0, soft_max=2.0)
    glare_streaks: IntProperty(name="本数", default=6, min=1, max=16)
    glare_length: FloatProperty(name="長さ", description="画面の短い辺に対する割合", default=0.25, min=0.01, max=1.0, subtype="FACTOR")
    glare_rotation: FloatProperty(name="回転", default=0.0, subtype="ANGLE")
    use_diffraction: BoolProperty(
        name="絞りの回折",
        description="カメラの絞り（F 値・羽根の数・回転・縦横比）の形から、回折による光の筋とにじみを物理的に求めてかける（F12 だけ）",
        default=False)
    diffraction_intensity: FloatProperty(
        name="強さ", description="1 で物理的な量。大きくすると光の筋が長く見える", default=1.0, min=0.0, soft_max=10.0, max=1000.0)

    chromatic_aberration: FloatProperty(
        name="色収差", description="画面の端で色が虹色にずれる量（波長ごとに像の大きさを変える）",
        default=0.0, min=0.0, soft_max=0.05, precision=3, step=0.1, subtype="FACTOR")
    vignette: FloatProperty(name="周辺減光", description="画面の端ほど暗くする", default=0.0, min=0.0, max=1.0, subtype="FACTOR")
    use_lamp_bokeh: BoolProperty(
        name="灯のボケを速くする",
        default=True,
        description="大きくボケる小さな灯やロウソクの炎を、灯の側からレンズを通して描き、粒を減らす。明るさは変わらない。水滴の霧の中、物の形のボリュームがあるとき、ライトグループを使うときは、自動で使わない",
    )
    cat_eye: FloatProperty(
        name="猫目ボケ", description="画面の端のボケが鏡筒で欠けてレモン形になる強さ（カメラの被写界深度が有効なときだけ効く）",
        default=0.0, min=0.0, max=1.0, subtype="FACTOR")
    dispersion: FloatProperty(
        name="分光", description="すべてのガラス・透過に足す分散（アッベ数の逆数）。ガラスで光が虹色に分かれる。"
        "マテリアルの Dispersion にも対応",
        default=0.0, min=0.0, soft_max=0.2, precision=3, step=0.1)

    # ---- 偏光（段階 121） ----
    use_polar: BoolProperty(
        name="偏光", description="反射や屈折で生まれる光の偏りも計算する。PL フィルターで、水面・濡れた石・漆・ガラスの映り込みを消したり残したり、"
        "Sky Texture の青空を濃くしたりできる",
        default=False)
    use_pl: BoolProperty(
        name="PL フィルター", description="レンズの前に PL フィルターを付ける。暗くなる分は露出で補ったものとして、偏りのない光の明るさは変わらない。"
        "切ると、偏りの計算だけをする",
        default=True)
    pl_angle: FloatProperty(
        name="向き", description="フィルターを回した角度。0° で水面や床の映り込みが消え、90° で横から見た窓や壁の映り込みが消える。"
        "ガラスや水では、面からの角度が 35° 前後のときにいちばんよく消える。青空は太陽から 90° の向きがよく変わり、いちばん暗くなる角度は太陽の位置で違う",
        default=0.0, soft_min=-1.5707963, soft_max=1.5707963, step=100, subtype="ANGLE")

    # ---- スペクトル（段階 32） ----
    use_spectral: BoolProperty(
        name="スペクトルで描く", description="RGB でなく、パスごとに選んだ 3 つの波長で光を運ぶ。色のついた光が色のついた面で"
        "反射するときや、照り返しを何度も繰り返すときの色が物理的になる。色のノイズが少し増える",
        default=False)

    # ---- フィルム（段階 115・116） ----
    film: EnumProperty(
        name="フィルム", description="フィルムで撮ったように描く。フィルムの 3 つの層の感度・特性曲線・色素の吸収から、"
        "感光・現像・発色を計算する。調子はフィルムが決めるので、色管理のビュー変換は「標準」にし、ホワイトバランスは切る",
        # 番号は .blend に残る値（src/film.rs の STOCKS の順）
        items=[("NONE", "なし", "フィルムを使わない", 0),
               ("K64", "コダクローム 64 型", "締まった黒と深い赤", 1),
               ("E100D", "エクタクローム 100D 型", "すっきりした色と自然な調子", 2),
               ("V50", "ベルビア 50 型", "鮮やかな赤と緑、硬い調子", 3),
               ("P100F", "プロビア 100F 型", "癖の少ない標準の色", 4),
               ("EK5254", "イーストマンカラー 5254 型", "1970 年ごろの映画のネガ（電球用）。上映用のポジフィルムに焼き付ける", 5)],
        default="NONE", update=_film_update)
    film_ev: FloatProperty(
        name="露出の補正", description="撮るときの露出の補正（EV）。ポジは明るい所が飛びやすいので、少し下げると色が濃く写る",
        default=0.0, soft_min=-3.0, soft_max=3.0, step=10, precision=2)
    film_kelvin: FloatProperty(
        name="合わせる光", description="色補正フィルター。この色温度（K）の光が無彩色に写る。6500 でフィルターなし。フィルムは昼の光に合わせてあるので、"
        "電球（2800 くらい）やロウソク（2000 くらい）の光は、そのままでは赤く写る。5254 型は電球用なので、3200 でフィルターなし",
        default=6500.0, min=1000.0, max=20000.0, soft_min=1800.0, soft_max=10000.0, step=10000, precision=0)
    film_inter: FloatProperty(
        name="層どうしの影響", description="隣の層の現像が進むほど現像が抑えられ、色が鮮やかになる効果の倍率。1 でそのフィルムの既定、0 でなし。"
        "公開されたデータがないので、既定の強さは推定",
        default=1.0, min=0.0, soft_max=2.0, max=4.0)
    film_push: FloatProperty(
        name="増感", description="ネガの増感現像（段）。その段数だけ光を減らして撮り、現像を延ばす。調子が硬くなり、粒子が粗くなる",
        default=0.0, min=0.0, max=3.0, step=50, precision=1)
    film_grain: FloatProperty(
        name="粒子", description="フィルムの粒子の強さ。1 でフィルムのデータどおり、0 でなし。粒の大きさは、カメラのセンサーの幅をフィルムの幅として決まる",
        default=0.0, min=0.0, soft_max=2.0, max=10.0, step=10, precision=2)
    film_lowcon: FloatProperty(
        name="ローコントラスト", description="ローコントラストフィルターの番号（1〜5）。光の一部を広く散らして影を持ち上げ、灯のまわりをにじませる。0 でなし",
        default=0.0, min=0.0, max=5.0, step=50, precision=1)

    # ---- 夜の目（段階 37） ----
    use_night_eye: BoolProperty(
        name="夜の目", description="暗い所で人の目に見えるように描く。実際の明るさ（cd/m²）が低い所ほど、色が薄れて青へ寄り、青や緑が"
        "赤より明るく見え（プルキンエ現象）、細かい所が見えなくなる。空（Sky Texture・月夜）や炎など、実際の明るさで置いた光で使う",
        default=False)
    night_eye: FloatProperty(name="強さ", description="1 で計算どおり、0 でかけない", default=1.0, min=0.0, max=1.0, subtype="FACTOR")
    night_blue: FloatProperty(
        name="青み", description="暗い所の色。0 で灰色、1 で青（x, y = 0.25, 0.25）。0.5 は夜の絵の平均に近い", default=0.5, min=0.0, max=1.0, subtype="FACTOR")
    night_blur: FloatProperty(
        name="ぼけ", description="細かい所の見えにくさの倍率。1 で目の分解能（絵を、カメラの画角どおりの大きさに見たとき）",
        default=1.0, min=0.0, soft_max=5.0, max=50.0)

    # ---- コースティクスの光子（段階 22） ----
    use_caustics: BoolProperty(
        name="コースティクス", description="ガラスや鏡で集まった光（コースティクス）と、「濡れ」の水たまりの照り返しを光子で描く。"
        "パストレーシングではノイズのまま残る小さな光源のコースティクスも収束する",
        default=False)
    caustic_photons: IntProperty(
        name="光子の数", description="1 サンプルごとに光源から飛ばす光子の数。多いほど細かく、遅くなる",
        default=262144, min=1024, soft_max=2097152, max=16777216, step=65536)
    caustic_radius: FloatProperty(
        name="半径の倍率", description="光子を集める半径（自動で決める）に掛ける倍率。小さいほどくっきり、ノイズが多い",
        default=1.0, min=0.05, soft_max=4.0, max=20.0)
    caustic_roughness: FloatProperty(
        name="粗さの上限", description="これ以下の粗さで拡散のないマテリアル（ガラス・金属）を、光子が通り抜ける鏡・ガラスとみなす",
        default=0.1, min=0.0, max=0.5, subtype="FACTOR")

    # ---- 光の来る向きの学習（段階 43） ----
    guide_mode: EnumProperty(
        name="使い方", description="描きながら、場所ごとに光の来る向きと強さ、届く光源を覚え、明るい所へ届く光線を多く飛ばす。"
        "障子の奥や行灯の夜など、光が小さな所からしか来ない室内で、同じ時間のノイズが減る。明るさは変わらない",
        items=[
            ("AUTO", "自動", "障子のような透ける面か、炎のある場面で使う"),
            ("ON", "使う", "いつも使う"),
            ("OFF", "使わない", "いつも使わない"),
        ],
        default="AUTO")
    guide: FloatProperty(
        name="学習した向きの割合", description="拡散の面で、次の向きを覚えた分布から選ぶ確率。残りは素材の反射のしかたから選ぶ",
        default=0.75, min=0.05, max=0.9, subtype="FACTOR")

    # ---- 一日を一度に描く（段階 92） ----
    use_day: BoolProperty(
        name="一日を一度に描く", description="F12 の 1 回の描画で、太陽の動く一日のいろいろな時刻の絵をまとめて作る。光の道を全部の時刻で"
        "共有するので、1 枚ずつ描くよりずっと速い。時刻ごとの絵は、描画結果のパス（Time_0730 など）に入る", default=False, update=_day_changed)
    day_from: FloatProperty(
        name="始めの時刻", description="時（地方時。6.5 = 6 時 30 分）", default=7.0, min=0.0, max=24.0, step=25, precision=2, update=_day_changed)
    day_to: FloatProperty(
        name="終わりの時刻", description="時（地方時。16.5 = 16 時 30 分）", default=17.0, min=0.0, max=24.0, step=25, precision=2, update=_day_changed)
    day_count: IntProperty(
        name="枚数", description="始めから終わりまでを等しく分けて描く時刻の数", default=5, min=1, max=DAY_MAX, update=_day_changed)
    day_show: FloatProperty(
        name="見せる時刻", description="描画結果にそのまま出す（Combined に入れる）時刻。いちばん近い時刻を使う", default=12.0, min=0.0, max=24.0,
        step=25, precision=2)
    day_save: BoolProperty(
        name="ファイルに保存", description="描き終わったら、時刻ごとの絵をシーンの出力先に、出力の形式で保存する（0001_0730.png など）。"
        "コンポジターの結果は入らない", default=False)

    # ---- 拡散の後のバンプ（段階 70） ----
    bump_all: BoolProperty(
        name="拡散の後もバンプ", description="拡散で跳ね返った後に当たった点でも、バンプ（細かな凹凸の向き）を計算する。"
        "切ると、その点ではバンプを省いて速く描く（ぼけた光では凹凸の向きはほとんど見えない）。カメラから直接見える所と、鏡に映る所はいつも計算する",
        default=False)

    # ---- 場所で変わるボリューム（段階 81） ----
    vol_march: BoolProperty(
        name="ボリュームをレイマーチングで", description="場所で変わるボリュームを、刻んだ点で係数を一定とみなすレイマーチングで描く（段階 80 までの方法）。"
        "速いが、刻みより細かい模様では明るく偏る。切ると（既定）、係数の上限の升目を作り、ヌル衝突の方法で偏りなく描く",
        default=False)


def post_settings(scene):
    """描いた後にかける効果（Renderer.set_post の引数）"""
    b = scene.blendrt
    return dict(
        bloom=b.bloom_intensity if b.use_bloom else 0.0,
        threshold=b.bloom_threshold,
        bloom_radius=b.bloom_radius,
        glare=b.glare_intensity if b.use_glare else 0.0,
        glare_streaks=b.glare_streaks,
        glare_length=b.glare_length,
        glare_rotation=b.glare_rotation,
        chromatic=b.chromatic_aberration,
        vignette=b.vignette,
        diffraction=b.diffraction_intensity if b.use_diffraction else 0.0,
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


def final_samples(scene, view_layer=None):
    if view_layer is not None and view_layer.samples > 0:
        return view_layer.samples
    c = getattr(scene, "cycles", None)
    return c.samples if c is not None else 1024


# Cycles と同じパス名・チャンネル（use_pass_* の名前, パス名, チャンネル数, チャンネル名, 種類）
DATA_PASSES = (
    ("use_pass_z", "Depth", 1, "Z", "VALUE"),
    ("use_pass_mist", "Mist", 1, "Z", "VALUE"),
    ("use_pass_normal", "Normal", 3, "XYZ", "VECTOR"),
    ("use_pass_position", "Position", 3, "XYZ", "VECTOR"),
    ("use_pass_uv", "UV", 3, "UVA", "VECTOR"),
    ("use_pass_object_index", "Object Index", 1, "X", "VALUE"),
    ("use_pass_material_index", "Material Index", 1, "X", "VALUE"),
)
DENOISE_PASSES = (
    ("Denoising Normal", 3, "XYZ", "VECTOR"),
    ("Denoising Albedo", 3, "RGB", "COLOR"),
)
MIST_FALLOFF = {"QUADRATIC": 2.0, "LINEAR": 1.0, "INVERSE_QUADRATIC": 0.5}


def store_denoise_passes(view_layer):
    c = getattr(view_layer, "cycles", None)
    return bool(c is not None and getattr(c, "denoising_store_passes", False))


def render_window(scene, w, h):
    """ボーダー描画の窓（左上 x, y は上の行から数える。幅, 高さ）。ボーダーが無ければ全体"""
    r = scene.render
    if not r.use_border:
        return 0, 0, w, h
    # Blender と同じく float32 で掛けてから切り捨てる（render_init_from_main の disprect）。
    # 倍精度で掛けると 0.7 × 960 が 671.99… になり、Blender の 672 と 1 画素ずれる
    f32 = np.float32
    x0, x1 = int(f32(r.border_min_x) * f32(w)), int(f32(r.border_max_x) * f32(w))
    y0, y1 = int(f32(r.border_min_y) * f32(h)), int(f32(r.border_max_y) * f32(h))
    bw, bh = max(1, x1 - x0), max(1, y1 - y0)
    return x0, h - y0 - bh, bw, bh


# ---------------------------------------------------------------------------
# レンダーエンジン
# ---------------------------------------------------------------------------


# 釉の調合（釉薬のパネルの「調合」）: 選ぶと下の値をまとめて入れる。値は見た目で合わせたもの
YU_RECIPE = {
    "SEIJI": dict(yu_thick=1.1, yu_metal="FE", yu_dense=0.28, yu_yellow=0.15, yu_scatter=1.2, yu_fine=0.0, yu_mura=0.03, yu_edge_min=0.35, yu_pit=0.0, yu_crack=0.011, yu_stain=0.8),
    "AME": dict(yu_thick=0.5, yu_metal="FE", yu_dense=0.2, yu_yellow=4.0, yu_scatter=0.15, yu_fine=0.0, yu_mura=0.22, yu_edge_min=0.35, yu_pit=0.0, yu_crack=0.0),
    "TENMOKU": dict(yu_thick=0.8, yu_metal="FE", yu_dense=1.2, yu_yellow=9.0, yu_scatter=0.4, yu_fine=0.0, yu_mura=0.4, yu_edge_min=0.1, yu_pit=0.0, yu_crack=0.0),
    "ORIBE": dict(yu_thick=0.6, yu_metal="CU", yu_dense=3.0, yu_yellow=1.0, yu_scatter=0.2, yu_fine=0.0, yu_mura=0.25, yu_edge_min=0.35, yu_pit=0.0, yu_crack=0.006, yu_stain=0.5),
    "RURI": dict(yu_thick=0.5, yu_metal="CO", yu_dense=4.0, yu_yellow=0.1, yu_scatter=0.2, yu_fine=0.0, yu_mura=0.1, yu_edge_min=0.35, yu_pit=0.0, yu_crack=0.0),
    "SHINSHA": dict(yu_thick=0.9, yu_metal="CU0", yu_dense=5.0, yu_yellow=0.1, yu_scatter=0.15, yu_fine=0.0, yu_mura=0.25, yu_edge_min=0.05, yu_pit=0.0, yu_crack=0.0),
    "SHINO": dict(yu_thick=1.5, yu_metal="FE", yu_dense=0.0, yu_yellow=0.02, yu_scatter=5.0, yu_fine=0.0, yu_mura=0.22, yu_edge_min=0.06, yu_pit=0.7, yu_crack=0.009, yu_stain=0.5),
    "KIN": dict(yu_thick=1.4, yu_metal="FE", yu_dense=0.25, yu_yellow=0.15, yu_scatter=1.6, yu_fine=1.0, yu_mura=0.15, yu_edge_min=0.15, yu_pit=0.0, yu_crack=0.0),
}


# 窯で焼く釉（「釉」）: 選ぶと、厚さ・加える金属・焼き方のめやすを入れる。値は見た目で合わせたもの
KAMA_RECIPE = {
    "SEIJI": dict(kama_base="SEKKAI", yu_thick=1.1, kama_fe=1.3, kama_cu=0.0, kama_co=0.0, kama_temp=1250.0, kama_hold=1.0, kama_cool=100.0, kama_flame=3.0, kama_uneven=0.0, kama_ash=0.0),
    "KISETO": dict(kama_base="SEKKAI", yu_thick=0.8, kama_fe=2.0, kama_cu=0.0, kama_co=0.0, kama_temp=1230.0, kama_hold=1.0, kama_cool=100.0, kama_flame=-5.0, kama_uneven=0.0, kama_ash=0.0),
    "TENMOKU": dict(kama_base="TENMOKU", yu_thick=0.9, kama_fe=7.0, kama_cu=0.0, kama_co=0.0, kama_temp=1290.0, kama_hold=0.5, kama_cool=100.0, kama_flame=-2.0, kama_uneven=0.0, kama_ash=0.0),
    "SHINO": dict(kama_base="CHOSEKI", yu_thick=1.6, kama_fe=0.1, kama_cu=0.0, kama_co=0.0, kama_temp=1230.0, kama_hold=3.0, kama_cool=50.0, kama_flame=1.0, kama_uneven=0.0, kama_ash=0.0),
    "KIN": dict(kama_base="KIN", yu_thick=1.4, kama_fe=1.0, kama_cu=0.0, kama_co=0.0, kama_temp=1270.0, kama_hold=1.0, kama_cool=50.0, kama_flame=2.0, kama_uneven=0.0, kama_ash=0.0),
    "ORIBE": dict(kama_base="SEKKAI", yu_thick=0.6, kama_fe=0.8, kama_cu=5.0, kama_co=0.0, kama_temp=1230.0, kama_hold=1.0, kama_cool=100.0, kama_flame=-5.0, kama_uneven=0.0, kama_ash=0.0),
    "YOHEN": dict(kama_base="SEKKAI", yu_thick=0.9, kama_fe=0.4, kama_cu=0.5, kama_co=0.0, kama_temp=1250.0, kama_hold=1.0, kama_cool=100.0, kama_flame=0.7, kama_uneven=1.6, kama_ash=0.0),
    "SHIZEN": dict(kama_base="HAI", yu_thick=0.0, kama_fe=2.0, kama_cu=0.0, kama_co=0.0, kama_temp=1210.0, kama_hold=1.0, kama_cool=100.0, kama_flame=1.5, kama_uneven=1.0, kama_ash=1.5),
    "YUTEKI": dict(kama_base="TENMOKU", yu_thick=1.1, kama_fe=8.0, kama_cu=0.0, kama_co=0.0, kama_temp=1250.0, kama_hold=0.5, kama_cool=300.0, kama_flame=-5.0, kama_uneven=0.0, kama_ash=0.0,
                   kama_spot=1.0, kama_spot_size=2.8, kama_film=38.0, kama_halo=0.15, kama_core=0.0, kama_wrinkle=900.0, kama_depth=70.0),
    "NOGIME": dict(kama_base="TENMOKU", yu_thick=0.95, kama_fe=8.0, kama_cu=0.0, kama_co=0.0, kama_temp=1300.0, kama_hold=0.5, kama_cool=30.0, kama_flame=-5.0, kama_uneven=0.0, kama_ash=0.0,
                   kama_spot=1.2, kama_spot_size=1.1, kama_film=28.0, kama_halo=0.15, kama_core=0.0, kama_wrinkle=900.0, kama_depth=70.0),
    "YOHEN_T": dict(kama_base="TENMOKU", yu_thick=1.2, kama_fe=9.0, kama_cu=0.0, kama_co=0.0, kama_temp=1240.0, kama_hold=0.5, kama_cool=400.0, kama_flame=-5.0, kama_uneven=0.0, kama_ash=0.0,
                    kama_spot=0.3, kama_spot_size=5.0, kama_film=50.0, kama_halo=5.0, kama_core=1.0, kama_wrinkle=900.0, kama_depth=70.0),
}


def _kama_recipe(self, context):
    r = KAMA_RECIPE.get(self.kama_recipe)
    for k, v in ({"kama_spot": 0.0, **r} if r else {}).items():
        setattr(self, k, v)


def _kama_text(b):
    """焼き上がりの説明の行（計算は CLI と同じ kama.rs）"""
    if core is None:
        return []
    try:
        return core.kama_report(b.bl_rna.properties["kama_base"].enum_items.find(b.kama_base), [b.kama_fe, b.kama_cu, b.kama_co, b.kama_temp, b.kama_hold, b.kama_cool, b.kama_flame,
                                b.kama_dir, b.kama_uneven, b.kama_ash, b.kama_body, b.kama_spot, b.kama_spot_size], b.yu_thick)
    except (AttributeError, ValueError):
        return []


def _yu_recipe(self, context):
    for k, v in YU_RECIPE.get(self.yu_recipe, {}).items():
        setattr(self, k, v)


# 織物の見本（織物のパネルの「見本」）。値は見た目で合わせたもの。経糸の色（ベースカラー）は変えない
ORI_RECIPE = {
    "SHUSU": dict(ori_weave="SHUSU8", ori_warp=0.00010, ori_weft=0.00022, ori_bend=0.5236, ori_round=0.35, ori_thread="NONE", ori_weft_same=True, ori_lustre=0.8, ori_spread=0.1745329, ori_hata=0.5, ori_fushi=0.0),
    "DONSU": dict(ori_weave="SHUSU8", ori_warp=0.00010, ori_weft=0.00020, ori_bend=0.5236, ori_round=0.35, ori_thread="SAME", ori_weft_same=True, ori_lustre=0.8, ori_spread=0.1745329, ori_hata=0.5, ori_fushi=0.0),
    "KINRAN": dict(ori_weave="SHUSU5", ori_warp=0.00013, ori_weft=0.00030, ori_bend=0.5236, ori_round=0.4363, ori_thread="KIN", ori_weft_same=True, ori_lustre=0.8, ori_spread=0.1745329, ori_hata=0.5, ori_fushi=0.0),
    "GINRAN": dict(ori_weave="SHUSU5", ori_warp=0.00013, ori_weft=0.00030, ori_bend=0.5236, ori_round=0.4363, ori_thread="GIN", ori_weft_same=True, ori_lustre=0.8, ori_spread=0.1745329, ori_hata=0.5, ori_fushi=0.0),
    "NISHIKI": dict(ori_weave="AYA", ori_warp=0.00013, ori_weft=0.00030, ori_bend=0.5236, ori_round=0.4363, ori_thread="IRO", ori_weft_same=True, ori_lustre=0.8, ori_spread=0.1745329, ori_hata=0.5, ori_fushi=0.0),
    "AYA": dict(ori_weave="AYA", ori_warp=0.00015, ori_weft=0.00025, ori_bend=0.5236, ori_round=0.4363, ori_thread="NONE", ori_weft_same=True, ori_lustre=0.8, ori_spread=0.1745329, ori_hata=0.5, ori_fushi=0.0),
    "TSUMUGI": dict(ori_weave="HIRA", ori_warp=0.00022, ori_weft=0.00028, ori_bend=0.4363, ori_round=0.6109, ori_thread="NONE", ori_weft_same=True, ori_lustre=0.7, ori_spread=0.5236, ori_hata=1.0, ori_fushi=2.0),
    "TAMA": dict(ori_weave="HIRA", ori_warp=0.00016, ori_weft=0.00016, ori_bend=0.4363, ori_round=0.4363, ori_thread="NONE", ori_weft_same=False, ori_lustre=0.8, ori_spread=0.1745329, ori_hata=0.5, ori_fushi=0.0),
}


def _ori_recipe(self, context):
    for k, v in ORI_RECIPE.get(self.ori_recipe, {}).items():
        setattr(self, k, v)


# 雪の見本（段階 53）: 密度（kg/m³）, 粒の径（mm）, 煤（ng/g）, 面のざらつき, きらめく面（mm）。国際雪質分類の密度と粒の大きさの範囲から選んだ
YUKI_RECIPE = {
    "SHIN": (100.0, 0.15, 0.0, 0.1047198, 0.8),
    "SHIMARI": (250.0, 0.3, 0.0, 0.0523599, 0.4),
    "ZARAME": (400.0, 1.2, 0.0, 0.1396263, 1.5),
    "YOGORE": (350.0, 0.8, 1500.0, 0.1396263, 0.6),
}


def _yuki_recipe(self, context):
    v = YUKI_RECIPE.get(self.yuki_recipe)
    if v:
        self.yuki_density, self.yuki_grain, self.yuki_soot, self.yuki_rough, self.yuki_glint = v


# 葉の見本（段階 54）: 形, 色づき, アントシアニン, 枯れ
HA_RECIPE = {
    "MOMIJI": ("MOMIJI", 0.9, 22.0, 0.0),
    "IROZUKI": ("MOMIJI", 0.65, 22.0, 0.0),
    "AO": ("MOMIJI", 0.0, 3.0, 0.0),
    "DAIDAI": ("MOMIJI", 0.95, 4.0, 0.0),
    "ICHOU": ("ICHOU", 1.0, 0.0, 0.0),
    "SAKURA": ("SAKURA", 0.85, 10.0, 0.1),
    "OCHIBA": ("MOMIJI", 0.95, 20.0, 0.35),
    "KARE": ("MOMIJI", 1.0, 8.0, 0.9),
}


def _ha_recipe(self, context):
    v = HA_RECIPE.get(self.ha_recipe)
    if v:
        self.ha_kind, self.ha_turn, self.ha_ant, self.ha_brown = v


# 花びらの見本（段階 55）: アントシアニン, 咲き進み, 付け根の濃さ, しおれ
HANA_RECIPE = {
    "TSUBOMI": (0.8, 0.12, 1.0, 0.0),
    "SAKIHAJIME": (0.8, 0.35, 1.0, 0.0),
    "MANKAI": (0.8, 0.5, 1.0, 0.0),
    "CHIRIGIWA": (0.8, 0.85, 1.5, 0.0),
    "CHIRU": (0.8, 0.9, 1.0, 0.04),
    "YAMAZAKURA": (0.3, 0.5, 0.5, 0.0),
    "KOI": (3.5, 0.5, 0.6, 0.0),
}


# 紫陽花の見本（段階 56）: デルフィニジン 3-グルコシド（µg/cm²）, Al³⁺ と結んだ割合, 裏の色素, 厚さ（mm）。
# 色素の量は、萼 1 g あたり 0.48 mg（Ito ほか 2019）を厚さ 0.2 mm の萼にしたもの。Al³⁺ の割合は、青い細胞で色素と同じ量、
# 赤い細胞で 0.03 倍（同じ論文）
AJISAI_RECIPE = {
    "AJISAI_AO": (9.6, 1.0, 0.6, 0.2),
    "AJISAI_MURASAKI": (9.6, 0.3, 0.6, 0.2),
    "AJISAI_BENI": (9.6, 0.03, 0.6, 0.2),
    "AJISAI_SHIRO": (0.0, 1.0, 0.6, 0.2),
}


def _hana_recipe(self, context):
    v = HANA_RECIPE.get(self.hana_recipe)
    if v:
        self.use_ajisai = False
        self.hana_ant, self.hana_hiraki, self.hana_moto, self.hana_brown = v
    v = AJISAI_RECIPE.get(self.hana_recipe)
    if v:
        self.use_ajisai = True
        self.hana_ant, self.hana_al, self.hana_ura, self.hana_thick = v
        self.hana_hiraki, self.hana_moto, self.hana_brown = 0.55, 0.0, 0.0


# 灯のスペクトル（段階 73）。番号は CLI の akari.rs の NAME の順（1〜7）
AKARI_ITEMS = [
    ("NASHI", "なし", "ふつうの光", 0),
    ("NA_TEIATSU", "低圧ナトリウム灯", "589 nm だけの黄の光。照らされた物は黄の濃淡だけになる（トンネル・古い道路）", 1),
    ("NA_KOUATSU", "高圧ナトリウム灯", "橙の街灯（2000 K ほど）。589 nm がへこみ、その両側が光る", 2),
    ("SUIGIN", "蛍光水銀灯", "青白い水銀の線と、赤い蛍光体（4000 K ほど。古い街灯・公園）", 3),
    ("LED_4000", "白色 LED（4000 K）", "青い LED と黄の蛍光体（いまの街灯）", 4),
    ("LED_2700", "電球色 LED（2700 K）", "家の窓・玄関の灯", 5),
    ("LED_5000", "昼白色 LED（5000 K）", "店や事務所", 6),
    ("SANHACHO", "三波長蛍光灯（昼白色）", "青・緑・赤の細い線（5000 K ほど。部屋・店・自動販売機）", 7),
]


class BlendrtMaterialSettings(bpy.types.PropertyGroup):
    """マテリアルの blendrt の設定（段階 33: 和紙、段階 34: い草、段階 35: 分光反射率、段階 38: 唐紙、
    段階 40: 磨いた板と土壁、段階 41: 箔、段階 42: 濡れ、段階 45: 螺鈿、段階 46: 漆、段階 47: 釉薬、段階 49: 織物、段階 53: 雪、段階 54: 葉、段階 55: 花びら、段階 56: 紫陽花と蛍の光）。
    名前は CLI の scene.rs の read_washi・read_igusa・read_spec_shape・read_karakami・read_ita・read_tsuchi・read_haku・read_nure・read_raden・read_urushi・read_yu・read_ori・read_yuki・read_ha と同じ"""

    use_washi: BoolProperty(
        name="和紙",
        description="拡散透過（Translucent BSDF、Diffuse と Translucent の Mix）に、まっすぐ抜ける光と繊維のむらを足す"
        "（Cycles にはない。平均の透過と反射は変えない）",
        default=False,
    )
    washi_direct: FloatProperty(
        name="まっすぐ抜ける割合",
        description="面に垂直に当たった光の透過のうち、散乱せずにまっすぐ抜ける割合。斜めの光は紙の中の道のりの分だけ減る。"
        "日に透かすと太陽や外の物がぼんやり見える",
        default=0.05, min=0.0, max=1.0, soft_max=0.3,
    )
    washi_spread: FloatProperty(
        name="広がり",
        description="まっすぐ抜ける光の広がり（進む向きのまわりの角度の標準偏差）",
        subtype="ANGLE", default=math.radians(5.0), min=math.radians(0.05), max=math.radians(60.0),
    )
    washi_fiber: FloatProperty(
        name="繊維のむら",
        description="紙の厚さのむら（地合いと繊維）の強さ。厚い所ほど透過が減って反射が増える。0 でなし",
        default=0.5, min=0.0, soft_max=1.5,
    )
    washi_fiber_size: FloatProperty(
        name="繊維の長さ",
        description="繊維の長さ（オブジェクトの座標で）。楮の繊維はおよそ 5〜15 mm",
        subtype="DISTANCE", default=0.01, min=0.0001, soft_max=0.05,
    )

    use_igusa: BoolProperty(
        name="い草",
        description="面を、横に並んだい草の莖（細い円柱）の層として描く。莖の丸みと隣の莖の影・照り返しで、筋に沿った艶が"
        "光と視線の向きで変わる（Cycles にはない）。色・ラフネス・IOR は Principled の値を莖の表面に使う",
        default=False,
    )
    # 番号は .blend に残る値（CLI の scene.rs の read_igusa と同じ）
    igusa_dir: EnumProperty(
        name="莖の向き",
        description="莖の軸の向き（オブジェクトの軸）。畳では短い辺の向き",
        items=[("X", "X", "", 0), ("Y", "Y", "", 1), ("Z", "Z", "", 2)],
        default="Y",
    )
    igusa_diameter: FloatProperty(
        name="莖の太さ",
        description="莖の太さ（オブジェクトの座標で）。莖ごとの色のばらつきの単位。い草はおよそ 1〜1.5 mm",
        subtype="DISTANCE", default=0.0013, min=0.00001, soft_max=0.005,
    )
    igusa_me: FloatProperty(
        name="目の幅",
        description="目（経糸の間隔）の幅。経糸のところで莖が沈んで筋になる。京間の畳はおよそ 1.5 cm",
        subtype="DISTANCE", default=0.015, min=0.0001, soft_max=0.05,
    )
    igusa_depth: FloatProperty(
        name="目のくぼみ",
        description="経糸のところで莖が沈む強さ（莖の傾き。1 で最大 34°）。0 でなし",
        default=0.5, min=0.0, max=1.0,
    )
    igusa_var: FloatProperty(
        name="色のばらつき",
        description="莖ごとの明るさと緑みのばらつき（と莖の向きのわずかなゆがみ）。0 でなし",
        default=0.2, min=0.0, max=1.0,
    )
    igusa_yure: FloatProperty(
        name="織りのゆらぎ",
        description="目ごとに見える莖が入れ替わる織りと、莖の束の曲がり・目の線の乱れ。0 で、まっすぐな莖とまっすぐな目",
        default=1.0,
        min=0.0,
        max=3.0,
        soft_max=2.0,
    )

    use_karakami: BoolProperty(
        name="唐紙",
        description="面の上に、雲母（きら）の薄片の層で文様を摺る。光を鏡のように返す向きでは紙より明るく光り、はずれると沈む"
        "（Cycles にはない）。下の紙には、マテリアルの BSDF をそのまま使う",
        default=False,
    )
    # 番号は .blend に残る値（CLI の scene.rs の read_karakami と同じ）
    karakami_pattern: EnumProperty(
        name="文様",
        description="オブジェクトの座標から、面の向きに一番近い軸を落とした平面に並べる（壁や襖では上が Z）",
        items=[("PLAIN", "無地", "全面に雲母を引く（雲母引き）", 0), ("KIRI", "桐紋", "五七の桐を 1 段ごとに半分ずらして並べる", 1)],
        default="KIRI",
    )
    karakami_size: FloatProperty(
        name="紋の大きさ",
        description="紋の差し渡し（オブジェクトの座標で）",
        subtype="DISTANCE", default=0.12, min=0.0001, soft_max=0.5, precision=3,
    )
    karakami_pitch: FloatProperty(
        name="間隔",
        description="紋と紋の間隔（横・段とも。紋の大きさより小さくはならない）",
        subtype="DISTANCE", default=0.16, min=0.0001, soft_max=1.0, precision=3,
    )
    karakami_amount: FloatProperty(
        name="雲母の量",
        description="薄片の重なり（真上から見た薄片の面積の和 / 紙の面積）。多いほど、光る向きで明るく、はずれた向きで暗い",
        default=4.0, min=0.0, max=16.0,
    )
    karakami_spread: FloatProperty(
        name="傾きのばらつき",
        description="薄片の傾きの標準偏差。小さいほど鏡に近く、光る向きの範囲が狭い",
        subtype="ANGLE", default=math.radians(8.0), min=0.02, max=0.5,
    )
    karakami_flake: FloatProperty(
        name="薄片の大きさ",
        description="薄片の差し渡し（オブジェクトの座標で）。大きいほど、1 枚ずつのきらめきが粗く強い。0 できらめきなし"
        "（カメラから直接見える面だけに出る）",
        subtype="DISTANCE", default=0.0001, min=0.0, soft_max=0.001, precision=5,
    )
    karakami_mura: FloatProperty(
        name="摺りむら",
        description="手で摺ったような、雲母の量のむら。0 でなし",
        default=0.3, min=0.0, max=1.0,
    )

    use_ita: BoolProperty(
        name="磨いた板",
        description="木の板として描く。面の下の繊維が光を円錐の上に返すので、艶が木目の向きと見る向きで変わる（Cycles にはない）。"
        "板の割り付け・年輪・磨かれ方のむらも作る。色・ラフネス・IOR は Principled の値を使う",
        default=False,
    )
    # 番号は .blend に残る値（CLI の scene.rs の read_ita と同じ）
    ita_dir: EnumProperty(
        name="木目の向き",
        description="木目（繊維）の向き（オブジェクトの軸）。この軸に向いた面は木口になる",
        items=[("X", "X", "", 0), ("Y", "Y", "", 1), ("Z", "Z", "", 2)],
        default="Y",
    )
    ita_width: FloatProperty(
        name="板の幅",
        description="並べる板の幅（オブジェクトの座標で、原点から割り付ける）。板ごとに木目と照りが変わる。0 で 1 本の材とみなす",
        subtype="DISTANCE", default=0.24, min=0.0, soft_max=1.0, precision=3,
    )
    ita_length: FloatProperty(
        name="板の長さ",
        description="板の長さ。継ぎ目は列ごとにずれる。0 で継がない",
        subtype="DISTANCE", default=0.0, min=0.0, soft_max=10.0,
    )
    ita_ring: FloatProperty(
        name="年輪の幅",
        description="年輪の幅。柾目の所の筋の間隔になる。ゆっくり育った桧で 1〜3 mm",
        subtype="DISTANCE", default=0.0025, min=0.00001, soft_max=0.02, precision=4,
    )
    ita_contrast: FloatProperty(
        name="木目の濃さ",
        description="年輪の濃い所と淡い所、板ごとの色の差。0 でなし",
        default=0.5, min=0.0, max=2.0, soft_max=1.0,
    )
    ita_fiber: FloatProperty(
        name="繊維の艶",
        description="面の下の繊維が返す光の割合。0 でなし",
        default=0.2, min=0.0, max=1.0, soft_max=0.5,
    )
    ita_spread: FloatProperty(
        name="艶の広がり",
        description="繊維の艶の、円錐からの広がり（標準偏差）。木材ではおよそ 10〜15°",
        subtype="ANGLE", default=math.radians(12.0), min=0.02, max=0.6,
    )
    ita_figure: FloatProperty(
        name="杢",
        description="繊維の向きのゆれ。大きいほど、見る向きで明るさの入れかわる照りが強い。0 でまっすぐな材",
        subtype="ANGLE", default=math.radians(3.0), min=0.0, max=0.5, soft_max=math.radians(15.0),
    )
    ita_polish: FloatProperty(
        name="磨き",
        description="よく踏まれた所・拭き込んだ所のなめらかさ。0 で Principled のラフネスのまま、1 でラフネスが 1/5 になる",
        default=0.7, min=0.0, max=1.0,
    )
    ita_path: FloatProperty(
        name="通り道の幅",
        description="人の通る所の幅の半分。オブジェクトの原点を通る木目に沿った線から、この幅まで磨かれる。0 で全体が磨かれる",
        subtype="DISTANCE", default=0.0, min=0.0, soft_max=2.0,
    )
    ita_mura: FloatProperty(
        name="磨きのむら",
        description="磨かれ方の場所ごとの違い。堅い晩材ほどよく光る。0 でなし",
        default=0.5, min=0.0, max=1.0,
    )
    ita_warp: FloatProperty(
        name="うねり",
        description="板の反りと、かんなや足でできたゆるい波の傾き。映り込みが板ごとにずれ、ゆがむ。0 でまっ平ら",
        subtype="ANGLE", default=math.radians(0.4), min=0.0, max=0.2, soft_max=math.radians(3.0), precision=2,
    )
    ita_yase: FloatProperty(
        name="目やせ",
        description="堅い晩材が早材より浮く高さ。映り込みが木目の筋に分かれる。古い板ほど大きい。雨と足で早材が削れた縁板では 0.3〜1 mm。0 でなし",
        subtype="DISTANCE", default=5e-6, min=0.0, max=0.002, soft_max=0.001, precision=6,
    )
    ita_bleach: FloatProperty(
        name="風化の色抜け",
        description="浮いた晩材の頂が、日と足で灰色に抜ける割合（段階 69）。0 でなし",
        default=0.0, min=0.0, max=1.0,
    )
    ita_dirt: FloatProperty(
        name="谷の汚れ",
        description="削れた早材の谷にたまる汚れと陰り（段階 69）。1 で谷が光を 7 割吸う。0 でなし",
        default=0.0, min=0.0, max=1.0,
    )
    ita_knots: FloatProperty(
        name="節",
        description="1 m² あたりの節の数（段階 69）。まわりの年輪が節をよけて曲がる。0 でなし",
        default=0.0, min=0.0, soft_max=20.0, max=50.0,
    )
    ita_gap: FloatProperty(
        name="すき間",
        description="板と板のすき間の幅（段階 69）。0 なら 0.3 mm。角は、すき間の 4 倍か 1.5 mm の大きい方の丸みに削れる",
        subtype="DISTANCE", default=0.0, min=0.0, max=0.01, soft_max=0.006, precision=4,
    )
    ita_ame: FloatProperty(
        name="雨の風化",
        description="雨と跳ね返りの当たる所が、日の光で崩れた木の表が流されて銀灰色になる割合（段階 69）。0 でなし",
        default=0.0, min=0.0, max=1.0,
    )
    ita_ame_top: FloatProperty(
        name="雨の上の端",
        description="雨の当たる高さの上の端（ワールドの Z）。軒の下で雨が当たらなくなる高さ",
        subtype="DISTANCE", default=0.0,
    )
    ita_ame_fade: FloatProperty(
        name="雨の境のぼかし",
        description="雨の当たる所と当たらない所の境のぼかしの幅",
        subtype="DISTANCE", default=0.5, min=0.01, soft_max=2.0,
    )
    ita_ware: FloatProperty(
        name="干割れ",
        description="面ごと・1 m あたりの、繊維に沿った割れの数（段階 69）。乾いて縮むと、芯持ちの柱の面に割れが入る。0 でなし",
        default=0.0, min=0.0, soft_max=3.0, max=20.0,
    )

    use_tsuchi: BoolProperty(
        name="土壁",
        description="砂のざらつき、こてむら、色むらと、塗り込んだ切り藁（すさ）のある土壁として描く（Cycles にはない）。"
        "色・拡散の粗さは Principled の値を使う",
        default=False,
    )
    tsuchi_grain: FloatProperty(
        name="砂の粒",
        description="砂の粒の大きさ",
        subtype="DISTANCE", default=0.001, min=0.00001, soft_max=0.005, precision=4,
    )
    tsuchi_relief: FloatProperty(
        name="ざらつき",
        description="砂の粒の出っ張りの傾き（標準偏差）。0 でなし",
        subtype="ANGLE", default=math.radians(7.0), min=0.0, max=0.8, soft_max=math.radians(25.0),
    )
    tsuchi_trowel: FloatProperty(
        name="こてむら",
        description="こてで塗った面のゆるい波の傾き（標準偏差）。すれすれの光で見える。0 でなし",
        subtype="ANGLE", default=math.radians(2.9), min=0.0, max=0.3, soft_max=math.radians(6.0),
    )
    tsuchi_mura: FloatProperty(
        name="色むら",
        description="土の色のむら。0 でなし",
        default=0.3, min=0.0, max=2.0, soft_max=1.0,
    )
    tsuchi_straw: FloatProperty(
        name="藁の量",
        description="表に見える切り藁の量。1 で、藁の長さ四方におよそ 4 本。0 でなし",
        default=0.3, min=0.0, max=1.0,
    )
    tsuchi_straw_size: FloatProperty(
        name="藁の長さ",
        description="いちばん長い切り藁の長さ",
        subtype="DISTANCE", default=0.02, min=0.0001, soft_max=0.1, precision=3,
    )

    # 濡れ（段階 42）。名前は CLI の scene.rs の read_nure と同じ
    use_nure: BoolProperty(
        name="濡れ",
        description="面を雨に濡れた状態にする（Cycles にはない）。しみ込んだ水で色が深くなり、水の膜が空や灯を映す。"
        "上を向いた面には水たまりを作れる",
        default=False,
    )
    nure_amount: FloatProperty(
        name="濡れた割合", description="水の膜がある面積の割合。1 で全体。下げると、まだらに乾く（膜が先になくなり、しみた暗さが残る）",
        default=1.0, min=0.0, max=1.0, subtype="FACTOR")
    nure_patch: FloatProperty(
        name="まだらの大きさ", description="乾いた所と濡れた所のまだらの大きさ（オブジェクトの座標での長さ）",
        default=0.3, min=0.0001, soft_max=2.0, subtype="DISTANCE", unit="LENGTH")
    nure_soak: FloatProperty(
        name="しみ込み", description="粒の間のすき間が水で埋まる割合。多いほど色が深くなる。土や砂は 0.4、すき間の少ない石は 0.1〜0.3 ほど",
        default=0.3, min=0.0, max=1.0, subtype="FACTOR")
    nure_smooth: FloatProperty(
        name="膜のなめらかさ", description="水の膜が、元の面の凹凸（Bump）を埋める割合",
        default=0.7, min=0.0, max=1.0, subtype="FACTOR")
    nure_rough: FloatProperty(
        name="膜の粗さ", description="水の膜の面のラフネス。膜が薄いほど、下の面の細かい凹凸が出て粗くなる",
        default=0.2, min=0.0, max=1.0, subtype="FACTOR")
    nure_puddle: FloatProperty(
        name="水たまり", description="上を向いた面（傾き 20° まで）のうち、水たまりになる割合。1 で全部が水面（池）になる",
        default=0.0, min=0.0, max=1.0, subtype="FACTOR")
    nure_puddle_size: FloatProperty(
        name="水たまりの大きさ", description="水たまりのおよその大きさ（オブジェクトの座標での長さ）",
        default=0.5, min=0.0001, soft_max=5.0, subtype="DISTANCE", unit="LENGTH")

    use_haku: BoolProperty(
        name="箔",
        description="面に金箔・銀箔・銅箔を押す。または、細かく切った箔（砂子）を撒く（Cycles にはない）。金属の色は屈折率の"
        "測定値から計算し、箔のない所（擦れ・砂子の間）は元のマテリアルのままになる",
        default=False,
    )
    # 番号は .blend に残る値（CLI の scene.rs の read_haku と同じ）
    haku_metal: EnumProperty(
        name="金属",
        description="箔の金属",
        items=[("GOLD", "金", "", 0), ("SILVER", "銀", "", 1), ("COPPER", "銅", "", 2)],
        default="GOLD",
    )
    haku_pattern: EnumProperty(
        name="使い方",
        description="箔の使い方",
        items=[
            ("LEAF", "箔押し", "四角い箔を、少しずつ重ねて並べる", 0),
            ("SUNAGO", "砂子", "粉・四角い切箔・細い野毛を撒く", 1),
        ],
        default="LEAF",
    )
    haku_size: FloatProperty(
        name="箔の大きさ",
        description="箔 1 枚の 1 辺。今の金箔は 109 mm（三寸六分）が多い",
        subtype="DISTANCE", default=0.109, min=0.0001, soft_max=0.2, precision=4,
    )
    haku_ashi: FloatProperty(
        name="箔足",
        description="隣の箔と重ねる幅。重なった所は下地が見えにくく、艶が少し強いので、格子の線に見える",
        subtype="DISTANCE", default=0.003, min=0.0, soft_max=0.02, precision=4,
    )
    haku_spread: FloatProperty(
        name="映り込みの広がり",
        description="見えないほど細かい凹凸の傾き（標準偏差）。下地の紙の粗さで決まる。小さいほど鏡に近い",
        subtype="ANGLE", default=math.radians(8.0), min=0.001, max=0.6, soft_max=math.radians(25.0),
    )
    haku_wrinkle: FloatProperty(
        name="皺",
        description="箔押しでは皺・しぼ・下地のうねりの傾き、砂子では 1 片ごとの向きのばらつき（標準偏差）。0 でなし",
        subtype="ANGLE", default=math.radians(3.0), min=0.0, max=0.5, soft_max=math.radians(12.0),
    )
    haku_mura: FloatProperty(
        name="箔ごとのちがい",
        description="1 枚ごとの向きと艶のちがい。0 でなし",
        default=0.5, min=0.0, max=1.0,
    )
    haku_wear: FloatProperty(
        name="擦れ",
        description="箔 1 枚のうち、擦れや穴で抜けた面積の割合。抜けた所には、下に重なった箔か元のマテリアルが見える",
        default=0.03, min=0.0, max=0.95, soft_max=0.4,
    )
    haku_amount: FloatProperty(
        name="撒く量",
        description="砂子が覆う面積の割合",
        default=0.35, min=0.0, max=0.9,
    )
    haku_piece: FloatProperty(
        name="切箔の大きさ",
        description="四角い切箔の 1 辺。砂子はその 1/12〜1/5、野毛の長さは 2〜4 倍",
        subtype="DISTANCE", default=0.005, min=0.00001, soft_max=0.02, precision=4,
    )
    haku_noge: FloatProperty(
        name="野毛",
        description="撒いた箔のうち、細長い野毛の割合（量の多い所では、置き切れない分が切箔と砂子になる）",
        default=0.1, min=0.0, max=1.0, soft_max=0.5,
    )
    haku_kasumi: FloatProperty(
        name="霞",
        description="横に長い雲の形に、撒く量を濃くしたり薄くしたりする強さ。0 で一様（横はオブジェクトの X か Y）",
        default=1.0, min=0.0, max=1.0,
    )

    use_raden: BoolProperty(
        name="螺鈿",
        description="面に、夜光貝や鮑の薄片を埋めて研いだ螺鈿を作る（Cycles にはない）。真珠層の光の干渉を、重なった層の厚さから"
        "計算する。面の艶と、貝のない所は元のマテリアル（漆）のままになる",
        default=False,
    )
    # 番号は .blend に残る値（CLI の scene.rs の read_raden と同じ）
    raden_pattern: EnumProperty(
        name="使い方",
        description="貝の使い方",
        items=[
            ("WHOLE", "全面", "面の全体を 1 枚の貝にする（文様の形に切った面に使う）", 0),
            ("WARI", "割貝", "細かく割った貝を、すき間をあけて並べる", 1),
            ("MIJIN", "微塵貝", "細かく砕いた貝を撒く", 2),
        ],
        default="WHOLE",
    )
    raden_period: FloatProperty(
        name="層の厚さ (nm)",
        description="真珠層の 1 周期（アラゴナイトの板と有機質の膜）の厚さ。色を決める。正面から見て 300 で青緑、330 で緑、"
        "360 で赤、400 で赤紫。斜めから見ると波長の短い色へ移る",
        default=350.0, min=200.0, max=600.0, soft_min=280.0, soft_max=450.0, precision=0, step=100,
    )
    raden_var: FloatProperty(
        name="色むら", description="層の厚さの、場所と片ごとのちがい（標準偏差の割合）。大きいほど多くの色が混じる",
        default=0.06, min=0.0, max=0.5, soft_max=0.15)
    raden_sigma: FloatProperty(
        name="層の乱れ", description="重なった板 1 枚ごとの厚さのばらつき（標準偏差の割合）。小さいほど色が鮮やかで、大きいほど白っぽい真珠の色になる",
        default=0.06, min=0.01, max=0.2)
    raden_wave: FloatProperty(
        name="うねり", description="研いだ面の下で、貝の層が傾いている角度（標準偏差）。見る向きで照りが動く",
        subtype="ANGLE", default=math.radians(5.0), min=0.0, max=0.4, soft_max=math.radians(15.0))
    raden_wave_size: FloatProperty(
        name="うねりの大きさ", description="うねりと色むらのおよその大きさ。成長線に沿って、この 3 倍ほど長い",
        subtype="DISTANCE", default=0.008, min=0.00001, soft_max=0.05, precision=4)
    raden_spread: FloatProperty(
        name="照りの広がり", description="見えないほど細かい層の傾き（標準偏差）。小さいほど照りが鋭い",
        subtype="ANGLE", default=math.radians(3.0), min=0.002, max=0.4, soft_max=math.radians(15.0))
    raden_body: FloatProperty(
        name="地の白さ", description="層を抜けた光を、貝の地が散らして返す割合。薄い貝ほど下の黒漆が透けて小さくなる",
        default=0.12, min=0.0, max=0.95)
    raden_piece: FloatProperty(
        name="片の大きさ", description="割貝・微塵貝の 1 片のおよその大きさ",
        subtype="DISTANCE", default=0.004, min=0.00001, soft_max=0.02, precision=4)
    raden_gap: FloatProperty(
        name="すき間", description="割貝のすき間の幅。下地の漆が見える",
        subtype="DISTANCE", default=0.0002, min=0.0, soft_max=0.002, precision=5)
    raden_amount: FloatProperty(
        name="撒く量", description="微塵貝が覆う面積の割合",
        default=0.3, min=0.0, max=0.6)

    use_urushi: BoolProperty(
        name="漆",
        description="下地（ベースカラー）の上に、飴色の透き漆の層を掛ける。角で漆が薄くなって下地が透ける溜塗や、金銀の粉を沈めて研ぎ出す"
        "蒔絵・梨地になる（Cycles にはない）。面の艶は元のマテリアルのまま。スペクトルで描く設定と一緒に使う",
        default=False,
    )
    urushi_thick: FloatProperty(
        name="漆の厚さ (µm)", description="透き漆の層の厚さ。厚いほど深く、赤黒くなる。0 でベースカラーのまま",
        default=30.0, min=0.0, max=1000.0, soft_max=150.0, precision=0, step=100)
    urushi_dense: FloatProperty(
        name="色の濃さ", description="光の吸い方の倍率。1 が測定値から作った濃さ。漆は年月がたつと透けてくるので、古い物では下げる",
        default=1.0, min=0.0, max=10.0, soft_max=3.0)
    urushi_edge: FloatProperty(
        name="角の幅", description="出っ張った角から、漆が薄くなる範囲。同じオブジェクトの面だけを見る。0 でなし",
        subtype="DISTANCE", default=0.004, min=0.0, soft_max=0.02, precision=4)
    urushi_edge_min: FloatProperty(
        name="角に残る漆", description="直角の角の上に残る漆の厚さの割合。小さいほど、角で下地がはっきり透ける",
        default=0.3, min=0.0, max=1.0)
    urushi_mura: FloatProperty(
        name="刷毛のむら", description="厚さのむら（標準偏差の割合）。オブジェクトの X（X を向いた面では Y）に沿って長い",
        default=0.06, min=0.0, max=0.5, soft_max=0.2)
    # 番号は .blend に残る値（CLI の scene.rs の read_urushi と同じ）
    urushi_powder: EnumProperty(
        name="蒔く粉",
        description="漆の中に沈める金属の粉",
        items=[
            ("NONE", "なし", "透き漆だけ（溜塗・春慶塗など）", 0),
            ("MARU", "丸粉（研出蒔絵）", "丸い粉を蒔いて漆を塗り、平らに研いで粉の頭を出す", 1),
            ("NASHIJI", "梨地粉（梨地）", "平たい粉を、漆の層のいろいろな深さに沈める。深い粉ほど赤く見える", 2),
        ],
        default="NONE",
    )
    urushi_metal: EnumProperty(
        name="金属", description="粉の金属",
        items=[("GOLD", "金", "", 0), ("SILVER", "銀", "", 1), ("COPPER", "銅", "", 2)], default="GOLD")
    urushi_amount: FloatProperty(
        name="蒔く量", description="粉が覆う面積の割合（上限は丸粉で 0.89、梨地粉で 0.8）", default=0.5, min=0.0, max=0.89)
    urushi_size: FloatProperty(
        name="粉の大きさ", description="一番大きい粒の大きさ（丸粉は直径、梨地粉は長さ）",
        subtype="DISTANCE", default=0.0002, min=0.000001, soft_min=0.00002, soft_max=0.002, precision=5)
    urushi_tilt: FloatProperty(
        name="粉の傾き", description="梨地粉の片の傾き（標準偏差）。大きいほど、見る向きでばらばらにきらめく",
        subtype="ANGLE", default=math.radians(8.0), min=0.0, max=0.6, soft_max=math.radians(25.0))
    urushi_polish: FloatProperty(
        name="研ぎ出し", description="丸粉をどこまで研ぐか。0 で粉はほとんど漆の下、1 で粉の真ん中まで研いで、平らな金属の面が広く出る",
        default=0.6, min=0.0, max=1.0)
    urushi_kasumi: FloatProperty(
        name="霞", description="粉の濃い所と薄い所を、横に長い雲の形に作る強さ。0 で一様", default=0.0, min=0.0, max=1.0)

    use_yu: BoolProperty(
        name="釉薬",
        description="素地（ベースカラー）の上に、光を吸い、散らすガラスの層を掛ける（Cycles にはない）。角で薄く、隅で厚くなって色が変わる。"
        "面の艶は元のマテリアルのまま。スペクトルで描く設定と一緒に使う",
        default=False,
    )
    yu_recipe: EnumProperty(
        name="調合",
        description="選ぶと、よくある釉の値を下の欄に入れる（土見せの設定は変えない）。入れたあとで変えてよい",
        items=[
            ("NONE", "—", "下の値のまま"),
            ("SEIJI", "青磁", "鉄を少し、還元で焼いた青緑。貫入入り"),
            ("AME", "飴釉", "酸化した鉄の黄褐色"),
            ("TENMOKU", "天目", "鉄の多い黒い釉。縁と流れの薄い所が茶色に透ける（禾目）"),
            ("ORIBE", "織部", "酸化した銅の緑"),
            ("RURI", "瑠璃", "コバルトの青"),
            ("SHINSHA", "辰砂", "還元した銅の赤。縁で薄くなって白く抜ける"),
            ("SHINO", "志野", "白く濁った長石の釉。柚肌と、縁に透ける土の色"),
            ("KIN", "鈞窯", "細かい液滴が青い光を散らす、乳白の青"),
        ],
        default="NONE",
        update=_yu_recipe,
    )
    yu_thick: FloatProperty(
        name="釉の厚さ (mm)", description="平らな所の釉の厚さ。0 でベースカラーのまま", default=0.6, min=0.0, max=20.0, soft_max=3.0, precision=2, step=5)
    yu_edge: FloatProperty(
        name="角の幅", description="出っ張った角から、釉が薄くなる範囲（へこんだ隅では厚くなる）。同じオブジェクトの面だけを見る。0 でなし",
        subtype="DISTANCE", default=0.004, min=0.0, soft_max=0.02, precision=4)
    yu_edge_min: FloatProperty(name="角に残る釉", description="直角の角の上に残る釉の厚さの割合", default=0.35, min=0.0, max=1.0)
    yu_mura: FloatProperty(
        name="流れのむら", description="釉が流れてできる厚さのむら（標準偏差の割合）。オブジェクトの Z に沿って長い", default=0.08, min=0.0, max=0.5)
    yu_pit: FloatProperty(name="柚肌", description="泡の抜けた跡の、小さな丸いくぼみの深さ", default=0.0, min=0.0, max=1.0)
    # 番号は .blend に残る値（CLI の scene.rs の read_yu と同じ）
    yu_metal: EnumProperty(
        name="色の金属",
        description="釉に溶けて色を付ける金属。吸収の形は、ガラスの中で測られた図から取った",
        items=[
            ("FE", "鉄（還元）", "赤い光を吸う、青緑の色（青磁）", 0),
            ("CU", "銅（酸化）", "赤い光を吸う、青緑の色。黄みを足すと緑（織部）", 1),
            ("CO", "コバルト", "黄〜赤の光を強く吸う、青（瑠璃・呉須）", 2),
            ("CU0", "銅（還元）", "小さな銅の粒が青〜緑の光を吸う、赤（辰砂）", 3),
        ],
        default="FE",
    )
    yu_dense: FloatProperty(
        name="色の濃さ (1/mm)", description="厚さ 1 mm あたりの光の吸い方（鉄・銅は波長 700 nm、コバルトは 590 nm、還元した銅は 550 nm での吸収係数）",
        default=0.5, min=0.0, max=100.0, soft_max=10.0, precision=2)
    yu_yellow: FloatProperty(
        name="鉄の黄み (1/mm)", description="酸化した鉄の黄褐色（波長 450 nm での吸収係数）。少しで黄み、4 で飴色、9 で黒に近い茶",
        default=0.15, min=0.0, max=100.0, soft_max=20.0, precision=2)
    yu_scatter: FloatProperty(
        name="濁り (1/mm)", description="泡・結晶・液滴が光を散らす強さ（減らした散乱係数）。0 で透明、3 以上で白く下地が見えにくい",
        default=0.6, min=0.0, max=100.0, soft_max=10.0, precision=2)
    yu_fine: FloatProperty(
        name="粒の細かさ", description="0 は泡や結晶（どの色も同じに散る）、1 は波長よりずっと小さい液滴（青い光ほど強く散る。鈞窯の青）", default=0.0, min=0.0, max=1.0)
    yu_crack: FloatProperty(
        name="貫入の間隔", description="釉の面の細かいひびの間隔。0 でなし", subtype="DISTANCE", default=0.0, min=0.0, soft_max=0.03, precision=4)
    yu_crack_width: FloatProperty(
        name="貫入の太さ", description="ひびに染み込んだ色の線の太さ", subtype="DISTANCE", default=0.00006, min=0.0, soft_max=0.0005, precision=5)
    yu_stain: FloatProperty(name="貫入の染まり", description="ひびに茶や墨が染み込んだ濃さ。0 で見えない", default=0.7, min=0.0, max=1.0)
    yu_use_foot: BoolProperty(name="土見せ", description="下の方に釉を掛けず、素地を見せる", default=False)
    yu_foot: FloatProperty(name="釉際の高さ", description="釉の終わる高さ（オブジェクトの Z）", subtype="DISTANCE", default=0.01, soft_min=-0.1, soft_max=0.3, precision=4)
    yu_wave: FloatProperty(name="釉際の波", description="流れた釉の終わりの、高さの揺れ", subtype="DISTANCE", default=0.001, min=0.0, soft_max=0.02, precision=4)
    yu_bead: FloatProperty(name="釉際の溜まり", description="流れて溜まった釉の厚さ（釉の厚さに対する割合）", default=0.8, min=0.0, max=4.0)

    use_kama: BoolProperty(
        name="窯の焼き方で決める",
        description="釉の成分と焼き方（温度・炎・冷まし方）から、色・濁り・貫入を計算し、溶けた釉を器の形の上で流す。釉の厚さの分だけ形もふくらむ。"
        "オブジェクトの Z を上にして焼く。メッシュは 1 辺 2 mm ほどまで細かくする",
        default=False,
    )
    kama_recipe: EnumProperty(
        name="見本",
        description="選ぶと、よくある釉と焼き方のめやすを下の欄に入れる。入れたあとで変えてよい",
        items=[
            ("NONE", "—", "下の値のまま"),
            ("SEIJI", "青磁（強い還元）", "鉄を少し。煙の多い炎で焼いた青緑"),
            ("KISETO", "黄瀬戸（酸化）", "青磁とほとんど同じ釉を、空気の多い炎で焼いた黄色"),
            ("TENMOKU", "天目", "鉄の多い釉を高い温度で。縁で薄く、裾に溜まる"),
            ("SHINO", "志野", "溶けにくい長石の釉。泡と溶け残りで白い"),
            ("KIN", "鈞窯", "冷める間に液滴が育つ乳白の青"),
            ("ORIBE", "織部（酸化）", "銅を酸化で焼いた緑"),
            ("YOHEN", "窯変（銅）", "炎の当たる側だけ赤くなった銅の釉"),
            ("YUTEKI", "油滴天目", "鉄の泡がはじけた跡が、銀色の丸い斑点になる。灯の反射のまわりに虹色が出る"),
            ("NOGIME", "禾目天目", "油滴と同じ釉を高い温度でゆっくり冷まし、斑点が流れて筋になったもの"),
            ("YOHEN_T", "曜変天目", "斑点のまわりに青い光彩が広がる。でき方は分かっていないので、値は見た目で合わせたもの"),
            ("SHIZEN", "自然釉", "釉を掛けず、炎に乗った灰が積もって溶けたもの"),
        ],
        default="NONE",
        update=_kama_recipe,
    )
    # 番号は .blend に残る値（CLI の kama.rs の BASES の順）
    kama_base: EnumProperty(
        name="下地の釉",
        description="色の金属を加える前の、釉の成分",
        items=[
            ("SEKKAI", "石灰釉", "青磁・織部などのもと", 0),
            ("CHOSEKI", "長石釉", "志野のもと。粘りが強く、白く濁る", 1),
            ("KIN", "鈞窯の釉", "石英が多く、冷める間に細かい液滴ができる", 2),
            ("TENMOKU", "天目の釉", "土の多い釉。鉄を 5〜8% 加える", 3),
            ("HAI", "灰釉", "灰と土が溶けたもの。よく流れる", 4),
        ],
        default="SEKKAI",
    )
    kama_fe: FloatProperty(name="鉄 (%)", description="釉に加える酸化鉄の重さの割合。1〜2 で青磁、5 以上で黒に近い茶", default=1.5, min=0.0, max=20.0, soft_max=10.0, precision=2)
    kama_cu: FloatProperty(name="銅 (%)", description="釉に加える酸化銅の重さの割合。酸化で緑（3〜5）、還元で赤（0.3〜0.5）", default=0.0, min=0.0, max=10.0, precision=2)
    kama_co: FloatProperty(name="コバルト (%)", description="釉に加える酸化コバルトの重さの割合。0.5 で濃い青。炎では変わらない", default=0.0, min=0.0, max=5.0, precision=2)
    kama_temp: FloatProperty(name="最高の温度 (℃)", description="高いほど釉がゆるんで流れ、泡や溶け残りが減る", default=1250.0, min=1000.0, max=1400.0, soft_min=1150.0, soft_max=1320.0, precision=0, step=1000)
    kama_hold: FloatProperty(name="保つ時間 (時間)", description="最高の温度のまま焼く時間", default=1.0, min=0.0, max=200.0, soft_max=24.0, precision=1)
    kama_cool: FloatProperty(
        name="冷ます速さ (℃/時間)", description="遅いほど、液滴が大きく育って白く濁る（鈞窯の釉）。流れる時間も長くなる", default=100.0, min=1.0, max=2000.0, soft_min=10.0, soft_max=500.0, precision=0, step=1000)
    kama_flame: FloatProperty(
        name="炎 (%)", description="正は煙の中の一酸化炭素の割合（還元）、負は余った酸素の割合（酸化）。0 で過不足なし。色の変わり目は 0〜1 の間にある",
        default=3.0, min=-20.0, max=10.0, soft_min=-5.0, soft_max=5.0, precision=2, step=10)
    kama_dir: FloatProperty(name="炎の来る向き", description="オブジェクトの Z まわりの角度（0 で +X）。この側に煙と灰が当たる", subtype="ANGLE", default=0.0)
    kama_uneven: FloatProperty(
        name="炎のちがい (%)", description="1 つの器の中での、炎の違いの幅。炎の来る側は還元に、陰は酸化に寄る（窯変）", default=0.0, min=0.0, max=10.0, soft_max=3.0, precision=2, step=10)
    kama_ash: FloatProperty(
        name="灰かぶり (mm)", description="炎に乗って積もり、溶けて釉になった灰の厚さ。炎の来る側の肩に厚い", default=0.0, min=0.0, max=10.0, soft_max=3.0, precision=2, step=10)
    kama_body: FloatProperty(
        name="素地の縮み方", description="素地の熱膨張率（10⁻⁶/℃）。釉より小さいほど、貫入が細かく入る。磁器や陶器は 5〜7", default=6.0, min=1.0, max=15.0, precision=2)
    kama_spot: FloatProperty(
        name="斑点の量", description="鉄の泡がはじけた跡の多さ（油滴）。0 で出さない。鉄が 3% より多く、酸化の炎で焼いたときだけ出る", default=0.0, min=0.0, max=3.0, precision=2)
    kama_spot_size: FloatProperty(name="斑点の径 (mm)", description="一番大きい斑点の径。流れの長さは、粘りと釉の厚さから決まる", default=2.5, min=0.1, max=50.0, soft_max=10.0, precision=2)
    kama_film: FloatProperty(
        name="膜の厚さ (nm)", description="斑点の面に浮いた酸化鉄の膜。10 で青みの灰、30〜40 で銀、60 で銅、80 で紫、100 で青緑", default=40.0, min=0.0, max=1000.0, soft_max=200.0, precision=0, step=500)
    kama_halo: FloatProperty(name="光彩の幅 (mm)", description="斑点の外へ、膜が薄くなりながら広がる幅。曜変は 5 ほど", default=0.1, min=0.0, max=50.0, soft_max=10.0, precision=2)
    kama_core: FloatProperty(name="中心の抜け", description="斑点の中心に膜のない黒い所を残す（曜変）", default=0.0, min=0.0, max=1.0, subtype="FACTOR")
    kama_wrinkle: FloatProperty(
        name="シワの間隔 (nm)", description="膜の面の細かいシワ。回折で、灯の反射のまわりに内から青・緑・赤の順に色が出る。国宝の油滴天目では約 900", default=900.0, min=100.0, max=10000.0, soft_min=500.0, soft_max=3000.0, precision=0, step=5000)
    kama_depth: FloatProperty(name="シワの深さ (nm)", description="深いほど虹色が強い。0 で出ない。国宝の油滴天目では 50〜100", default=70.0, min=0.0, max=1000.0, soft_max=200.0, precision=0, step=500)

    # 雪（段階 53）。名前は CLI の scene.rs の read_yuki と同じ
    use_yuki: BoolProperty(
        name="雪",
        description="氷の粒の層を載せる（Cycles にはない）。白さ・青み・まぶしさは、粒の大きさと密度と厚さから計算する。どの素材の上にも載せられる",
        default=False,
    )
    yuki_recipe: EnumProperty(
        name="見本",
        description="選ぶと、雪の種類ごとの値を下の欄に入れる。入れたあとで変えてよい",
        items=[
            ("NONE", "—", "下の値のまま"),
            ("SHIN", "新雪", "降ったばかりの、軽くて粒の細かい雪"),
            ("SHIMARI", "しまり雪", "積もって締まった雪"),
            ("ZARAME", "ざらめ雪", "とけては凍ることを繰り返した、粒の粗い雪"),
            ("YOGORE", "よごれた雪", "煤をかぶった古い雪"),
        ],
        default="NONE",
        update=_yuki_recipe,
    )
    # 番号は .blend に残る値
    yuki_mode: EnumProperty(
        name="載せ方",
        items=[
            ("ALL", "全体が雪", "面の向きによらず、全体が雪。「雪を積もらせる」で作った形や、雪だるまに使う", 0),
            ("UP", "上を向いた面に積もる", "形は変えずに、上を向いた所だけを雪で覆う。うっすら積もった雪や、遠くの木に使う", 1),
        ],
        default="ALL",
    )
    yuki_depth: FloatProperty(
        name="厚さ", description="雪の厚さ。数 cm より薄いと、下の面の色が透ける。1 cm より薄い新雪は、まばらになる（形は変わらない）",
        subtype="DISTANCE", default=0.1, min=0.0, soft_max=1.0, precision=3)
    yuki_density: FloatProperty(name="密度 (kg/m³)", description="新雪 50〜150、しまり雪 250〜500。透け方が変わる", default=150.0, min=10.0, max=917.0, precision=0, step=1000)
    yuki_grain: FloatProperty(
        name="粒の径 (mm)", description="光から見た粒の大きさ（体積 ÷ 投影面積の 1.5 倍）。新雪 0.1〜0.2、ざらめ雪 1〜2。大きいほど赤い光が吸われて、暗く青くなる",
        default=0.2, min=0.02, max=5.0, soft_max=2.0, precision=2, step=5)
    yuki_soot: FloatProperty(
        name="煤 (ng/g)", description="雪 1 g に混ざった煤の量。極地で 1〜20、街の近くで数百〜数千。増えると灰色になる", default=0.0, min=0.0, soft_max=5000.0, precision=0, step=10000)
    yuki_soot_map: BoolProperty(
        name="煤をベースカラーで変える", description="全体が雪のとき、ベースカラーの明るさで煤の量を場所ごとに変える。明るさ 0.95 で上の量、"
        "暗いほど多い（明るさに反比例）。頂点の色やテクスチャで、汚れをなめらかに付けられる", default=False)
    yuki_rough: FloatProperty(name="面のざらつき", description="雪の面の、数 mm〜数 cm の起伏の傾き", subtype="ANGLE", default=math.radians(6.0), min=0.0, max=math.radians(45.0))
    yuki_glint: FloatProperty(
        name="きらめく面 (mm)", description="日や月を鏡のように返す、結晶の平らな面の大きさ。大きいほど、まばらに強く光る。0 で光らない（カメラから直接見える雪だけ）",
        default=0.8, min=0.0, max=10.0, soft_max=3.0, precision=2, step=5)
    yuki_slope: FloatProperty(name="積もる傾き", description="これより急な面には積もらない", subtype="ANGLE", default=math.radians(50.0), min=math.radians(1.0), max=math.radians(89.0))
    yuki_mura: FloatProperty(name="むら", description="積もり方のむら。0 でなし", default=0.3, min=0.0, max=2.0)
    yuki_mura_size: FloatProperty(name="むらの大きさ", subtype="DISTANCE", default=0.2, min=0.001, soft_max=2.0, precision=3)

    # 葉（段階 54）。名前は CLI の scene.rs の read_ha と同じ
    use_ha: BoolProperty(
        name="葉",
        description="葉の色と、裏へ透ける光を、色素（葉緑素・カロテノイド・アントシアニン）の量から計算する（Cycles にはない）。ベースカラーは使わない。艶はラフネスと IOR で決める",
        default=False,
    )
    ha_recipe: EnumProperty(
        name="見本",
        description="選ぶと、葉の種類ごとの値を下の欄に入れる。入れたあとで変えてよい",
        items=[
            ("NONE", "—", "下の値のまま"),
            ("MOMIJI", "紅葉したもみじ", "真っ赤なもみじ"),
            ("IROZUKI", "色づき始めのもみじ", "緑の残る、暗い赤紫"),
            ("AO", "青もみじ", "夏の緑の葉"),
            ("DAIDAI", "黄と橙のもみじ", "赤い色素の少ない木"),
            ("ICHOU", "いちょう", "黄色い葉"),
            ("SAKURA", "桜", "桜やけやきの葉"),
            ("OCHIBA", "落ち葉", "散ったあとの、ところどころ褐色の葉"),
            ("KARE", "枯れ葉", "褐色の葉"),
        ],
        default="NONE",
        update=_ha_recipe,
    )
    # 番号は .blend に残る値
    ha_kind: EnumProperty(
        name="葉脈の形",
        items=[("MOMIJI", "もみじ", "付け根から 7 本", 0), ("ICHOU", "いちょう", "扇の形に開く細かい脈", 1), ("SAKURA", "桜・けやき", "真ん中の脈と、斜めの脈", 2)],
        default="MOMIJI",
    )
    ha_turn: FloatProperty(
        name="色づき", description="0 で緑の葉、1 で散る前の葉。赤い色素が増えて暗い赤紫になり、そのあと葉緑素が抜けて明るい赤になる", subtype="FACTOR", default=0.85, min=0.0, max=1.0)
    ha_chl: FloatProperty(name="葉緑素 (µg/cm²)", description="緑の葉のときの量。若葉 10〜20、ふつう 30〜60", default=47.0, min=0.0, max=200.0, soft_max=80.0, precision=1, step=100)
    ha_car: FloatProperty(name="カロテノイド (µg/cm²)", description="黄色の色素。緑の葉のときの量。紅葉しても半分残る", default=9.0, min=0.0, max=200.0, soft_max=25.0, precision=1, step=50)
    ha_ant: FloatProperty(name="アントシアニン (µg/cm²)", description="赤の色素。いちばん多いときの量。0 で黄色、4 で橙、20 で赤になる", default=22.0, min=0.0, max=200.0, soft_max=50.0, precision=1, step=100)
    ha_brown: FloatProperty(name="枯れ", description="褐色の色素。縁から褐色になり、透けにくくなる", subtype="FACTOR", default=0.0, min=0.0, max=1.0)
    ha_mura: FloatProperty(name="葉ごとのむら", description="色づきの、葉ごと・場所ごとの違い。0 でなし", default=0.35, min=0.0, max=2.0, soft_max=1.0)
    ha_mura_size: FloatProperty(name="むらの大きさ", description="枝ごとの色の違いの、場所の大きさ", subtype="DISTANCE", default=0.5, min=0.001, soft_max=5.0, precision=3)
    ha_inner: FloatProperty(name="葉の中のむら", description="縁から色づき、葉脈のまわりは遅れる。0 で葉脈もなし", default=0.35, min=0.0, max=2.0, soft_max=1.0)
    ha_layers: FloatProperty(name="葉の中の層", description="葉の中で光が散らされる度合い。薄い葉 1.2、厚い葉 2。大きいほど透けにくい", default=1.35, min=1.0, max=4.0, precision=2, step=5)
    ha_size: FloatProperty(name="葉の長さ", description="葉脈を描く細かさを決める", subtype="DISTANCE", default=0.055, min=0.001, soft_max=0.3, precision=3)

    use_hana: BoolProperty(
        name="花びら",
        description="花びらの色と、裏へ透ける光を、表皮のアントシアニンと、中の層の散乱から計算する（Cycles にはない）。ベースカラーは使わない。"
        "表（花の内側）は艶がなく、裏の艶はラフネスと IOR で決める",
        default=False,
    )
    hana_recipe: EnumProperty(
        name="見本",
        description="選ぶと、花ごとの値を下の欄に入れる。入れたあとで変えてよい",
        items=[
            ("NONE", "—", "下の値のまま"),
            ("TSUBOMI", "蕾", "ソメイヨシノの、濃い紅の蕾"),
            ("SAKIHAJIME", "咲き始め", "開いたばかりの、淡い紅"),
            ("MANKAI", "満開", "白に近い、ごく淡い紅"),
            ("CHIRIGIWA", "散りぎわ", "白くなり、付け根だけ紅が残る"),
            ("CHIRU", "散った花びら", "地面や縁に散った花びら"),
            ("YAMAZAKURA", "山桜", "ほぼ白い花"),
            ("KOI", "濃い紅", "八重桜や寒緋桜のような濃い花"),
            ("AJISAI_AO", "紫陽花の青", "酸性の土で育ち、色素がすべてアルミニウムと結んだ萼"),
            ("AJISAI_MURASAKI", "紫陽花の紫", "色素の 3 割がアルミニウムと結んだ萼"),
            ("AJISAI_BENI", "紫陽花の赤", "アルカリ性の土で育ち、アルミニウムがほとんどない萼（赤紫がかった桃色）"),
            ("AJISAI_SHIRO", "紫陽花の白", "アントシアニンのない萼"),
        ],
        default="NONE",
        update=_hana_recipe,
    )
    use_ajisai: BoolProperty(
        name="紫陽花",
        description="紫陽花の萼にする（段階 56）。色素（デルフィニジン 3-グルコシド）は表皮のすぐ下の層にあり、アルミニウムと結ぶと赤から青に変わる",
        default=False,
    )
    hana_al: FloatProperty(
        name="アルミニウム", description="色素のうち、アルミニウム（と助色素）と結んで青くなった割合。0 で赤、1 で青", subtype="FACTOR", default=1.0, min=0.0, max=1.0)
    hana_ant: FloatProperty(
        name="アントシアニン (µg/cm²)", description="満開のときの、花びらの表（内側）の表皮の量。0 で白、0.8 でソメイヨシノ、4 で濃い紅", default=0.8, min=0.0, max=50.0, soft_max=8.0, precision=2, step=10)
    hana_ura: FloatProperty(name="裏の色素", description="裏（外側）の表皮の色素の、表に対する割合", subtype="FACTOR", default=0.5, min=0.0, max=1.0)
    hana_hiraki: FloatProperty(
        name="咲き進み", description="0 で蕾、0.5 で満開、1 で散りぎわ。蕾のうちは色素が 3 倍あり、開くと薄まり、散りぎわにもう少し抜ける", subtype="FACTOR", default=0.5, min=0.0, max=1.0)
    hana_moto: FloatProperty(name="付け根の濃さ", description="花びらの付け根で、色素を何倍足すか", default=1.0, min=0.0, max=10.0, soft_max=3.0)
    hana_brown: FloatProperty(name="しおれ", description="褐色の色素。散って日がたった花びら", subtype="FACTOR", default=0.0, min=0.0, max=1.0)
    hana_thick: FloatProperty(name="厚さ (mm)", description="花びらの厚さ。桜は 0.1 mm ほど", default=0.12, min=0.01, max=2.0, soft_max=0.5, precision=3, step=1)
    hana_scatter: FloatProperty(
        name="散乱 (1/mm)", description="花びらの中の、細胞のあいだの空気が光を散らす強さ。大きいほど白く、透けにくい（花びらで 1〜9 が測られている）", default=6.0, min=0.0, max=100.0, soft_max=15.0)
    hana_mura: FloatProperty(name="花ごとのむら", description="色の、花ごと・花びらごとの違い。0 でなし", default=0.35, min=0.0, max=2.0, soft_max=1.0)
    hana_mura_size: FloatProperty(name="むらの大きさ", subtype="DISTANCE", default=0.3, min=0.001, soft_max=5.0, precision=3)
    hana_inner: FloatProperty(name="花びらの中のむら", description="付け根の濃さと脈の、花びらごとの違い。0 で脈もなし", default=0.35, min=0.0, max=2.0, soft_max=1.0)
    hana_size: FloatProperty(name="花びらの長さ", description="脈を描く細かさを決める", subtype="DISTANCE", default=0.016, min=0.001, soft_max=0.1, precision=4)

    use_hotaru: BoolProperty(
        name="蛍の光",
        description="発光のスペクトルを、ゲンジボタルの光（緑みの黄。山は 560 nm）にする（段階 56。スペクトルで描くとき）。"
        "明るさは発光の色と強さの輝度で決まり、色は RGB で描くときにだけ使う",
        default=False,
    )

    hanabi_iro: EnumProperty(
        name="花火の色",
        description="発光のスペクトルを、花火の星の炎色反応の光にする（段階 58。スペクトルで描くとき）。"
        "明るさは発光の色と強さの輝度で決まり、色は RGB で描くときにだけ使う",
        items=[
            ("NASHI", "なし", "ふつうの発光", 0),
            ("AKA", "赤（ストロンチウム）", "SrOH・SrCl の帯（600〜690 nm）", 1),
            ("MIDORI", "緑（バリウム）", "BaCl の帯（510〜535 nm）", 2),
            ("AO", "青（銅）", "CuCl の帯（400〜460 nm）", 3),
            ("KI", "黄（ナトリウム）", "Na の D 線（589 nm）", 4),
            ("DAIDAI", "橙（カルシウム）", "CaCl の帯（590〜610 nm）", 5),
            ("MURASAKI", "紫（ストロンチウムと銅）", "赤と青の帯を混ぜる", 6),
        ],
        default="NASHI",
    )

    akari: EnumProperty(
        name="灯の種類",
        description="発光のスペクトルを、街灯や部屋の灯の種類のものにする（段階 73）。明るさは発光の色と強さの輝度で決まる。"
        "色は灯の種類で決まり、発光の色は使わない",
        items=AKARI_ITEMS,
        default="NASHI",
    )

    use_ori: BoolProperty(
        name="織物",
        description="経糸と緯糸を 1 本ずつ織った布にする（Cycles にはない）。糸は細い繊維の束で、艶が糸の向きで変わる。"
        "経糸の色はベースカラー、繊維の表面の艶は粗さと IOR（絹は 0.35・1.54 がめやす）",
        default=False,
    )
    ori_recipe: EnumProperty(
        name="見本",
        description="選ぶと、よくある織物の値を下の欄に入れる（経糸の色・文様の形・糸の向きは変えない）。入れたあとで変えてよい",
        items=[
            ("NONE", "—", "下の値のまま"),
            ("SHUSU", "繻子（無地）", "経糸を長く浮かせた、艶の強い絹"),
            ("DONSU", "緞子", "地と文様が同じ色の糸。見る向きで文様が浮いたり沈んだりする"),
            ("KINRAN", "金襴", "繻子の地に、金箔を細く切った糸で文様を織る"),
            ("GINRAN", "銀襴", "繻子の地に、銀箔の糸で文様を織る"),
            ("NISHIKI", "錦", "綾の地に、色の緯糸で文様を織る"),
            ("AYA", "綾（無地）", "斜めの筋の出る織り"),
            ("TSUMUGI", "紬", "節のある糸の、艶を抑えた平織"),
            ("TAMA", "玉虫", "経糸と緯糸の色が違う平織。見る向きで色が変わる"),
        ],
        default="NONE",
        update=_ori_recipe,
    )
    # 番号は .blend に残る値（CLI の scene.rs の read_ori と同じ）
    ori_coord: EnumProperty(
        name="座標",
        description="糸の向きと位置を決める座標",
        items=[
            ("OBJECT", "オブジェクト", "オブジェクトの軸。平らな布に使う", 0),
            ("UV", "UV", "UV の向き。曲がった布でも、糸が布に沿って曲がる", 1),
        ],
        default="OBJECT",
    )
    ori_dir: EnumProperty(
        name="経糸の向き",
        description="経糸の通る向き（オブジェクトの軸。UV のときは X が U、Y が V）",
        items=[("X", "X", "", 0), ("Y", "Y", "", 1), ("Z", "Z", "", 2)],
        default="Y",
    )
    ori_uv_scale: FloatProperty(
        name="UV の 1 の長さ", description="UV の 1 が、布の上で何メートルか（U と V で同じ）", subtype="DISTANCE", default=1.0, min=0.000001, soft_max=10.0)
    ori_weave: EnumProperty(
        name="地の組織",
        description="経糸と緯糸の組み合わせ方",
        items=[
            ("SHUSU5", "五枚繻子", "経糸が緯糸 4 本の上に浮く", 0),
            ("SHUSU8", "八枚繻子", "経糸が緯糸 7 本の上に浮く。一番艶が強い", 1),
            ("AYA", "綾（三上一下）", "浮きが 1 本ずつずれて、斜めの筋になる", 2),
            ("HIRA", "平", "1 本おきに上下する", 3),
            ("ITO", "並んだ経糸だけ", "織らずに、経糸だけを並べる（房や紐、検証用）", 4),
        ],
        default="SHUSU5",
    )
    ori_warp: FloatProperty(
        name="経糸の間隔", description="隣の経糸との間隔（糸の幅）", subtype="DISTANCE", default=0.00013, min=0.00001, soft_max=0.002, precision=5)
    ori_weft: FloatProperty(
        name="緯糸の間隔", description="隣の緯糸との間隔（糸の幅）", subtype="DISTANCE", default=0.00025, min=0.00001, soft_max=0.002, precision=5)
    ori_bend: FloatProperty(
        name="糸の沈み", description="浮いた糸が、相手の糸の下へ沈む端の傾き。艶が糸に沿って割れる角度になる", subtype="ANGLE", default=0.5235988, min=0.0, max=1.0471976)
    ori_round: FloatProperty(name="糸の丸み", description="糸の幅の端の傾き。0 で平たい糸", subtype="ANGLE", default=0.4363323, min=0.0, max=1.0471976)
    ori_lustre: FloatProperty(
        name="色の付いた艶", description="糸に入った光のうち、繊維に沿った艶になって返る割合（残りはどの向きにも散る）。絹の測定は 0.7〜0.9、綿や麻は 0.7 で広がりが大きい",
        default=0.8, min=0.0, max=1.0)
    ori_spread: FloatProperty(
        name="艶の広がり", description="色の付いた艶の広がり（繊維の向きのばらつき）。平らな絹糸の測定は 8〜10 度、強く撚った糸は 30 度",
        subtype="ANGLE", default=0.1745329, min=0.0174533, max=0.6981317)
    ori_weft_same: BoolProperty(name="緯糸も経糸の色", description="地の緯糸に、経糸と同じ色（ベースカラー）を使う", default=True)
    ori_weft_color: FloatVectorProperty(name="緯糸の色", description="地の緯糸の色", subtype="COLOR", size=3, default=(0.3, 0.05, 0.04), min=0.0, max=1.0)
    ori_thread: EnumProperty(
        name="文様の糸",
        description="文様の所で、経糸の上に浮かせる緯糸",
        items=[
            ("NONE", "なし（無地）", "文様を織らない", 0),
            ("SAME", "地の緯糸", "地と同じ糸。糸の向きの違いだけで文様が見える（緞子）", 1),
            ("IRO", "色の緯糸", "文様だけ別の色の糸（錦）", 2),
            ("KIN", "金箔の糸", "和紙に金箔を貼って細く切った糸（金襴）", 3),
            ("GIN", "銀箔の糸", "銀箔の糸（銀襴）", 4),
        ],
        default="NONE",
    )
    ori_color: FloatVectorProperty(name="文様の色", description="文様の色の緯糸の色", subtype="COLOR", size=3, default=(0.6, 0.35, 0.08), min=0.0, max=1.0)
    ori_pattern: EnumProperty(
        name="文様",
        items=[
            ("ICHIMATSU", "市松", "四角を 1 つおきに並べる", 1),
            ("SHIPPO", "七宝", "円を 4 分の 1 ずつ重ねる", 2),
            ("SEIGAIHA", "青海波", "波の形の円を重ねる", 3),
            ("TATEWAKU", "立涌", "向かい合う波の線", 4),
            ("ASANOHA", "麻の葉", "正三角形を組んだ葉の形", 5),
            ("KIKKO", "亀甲", "六角形に花", 6),
            ("KIRI", "桐", "桐紋を互い違いに散らす（唐紙と同じ型）", 7),
        ],
        default="SHIPPO",
    )
    ori_size: FloatProperty(name="文様の大きさ", description="文様の繰り返しの幅", subtype="DISTANCE", default=0.03, min=0.0001, soft_max=0.3, precision=4)
    ori_line: FloatProperty(name="線の太さ", description="文様の線の太さ（文様の大きさに対する割合）", default=0.12, min=0.0, max=1.0, soft_max=0.4)
    ori_foil_spread: FloatProperty(
        name="箔の粗さ", description="箔の面の細かい傾き（標準偏差）。小さいほど鋭く光る", subtype="ANGLE", default=0.1396263, min=0.0017453, max=0.5235988)
    ori_foil_twist: FloatProperty(
        name="箔の糸のねじれ", description="箔の糸が 1 本ごとに傾く角度。大きいほど、あちこちの糸がばらばらに光る", subtype="ANGLE", default=0.0872665, min=0.0, max=0.7853982)
    ori_yure: FloatProperty(
        name="織りのゆらぎ", description="糸の幅・色・張りのむらと、布のゆるい起伏。0 で、まっすぐで同じ糸が並ぶ", default=1.0, min=0.0, max=3.0)
    ori_hata: FloatProperty(
        name="織り機のむら", description="緯糸の打ち込みの強さと管の替わり目で出る横の段（織段）と、筬の羽ごとの張りで出る縦の筋（筬筋）。機械織りは 0.2、手織りは 1 がめやす",
        default=0.5, min=0.0, max=3.0)
    ori_fushi: FloatProperty(name="糸の節", description="緯糸のところどころにある、太くなった所の多さ。1 で紬の手前、2 以上で紬", default=0.0, min=0.0, max=3.0)

    # 番号は .blend に残る値（CLI の scene.rs の read_spec_shape、tools/spectral_basis.py の shapes() の順）
    spec_shape: EnumProperty(
        name="分光反射率",
        description="スペクトルで描くときの、波長ごとの反射率の形。白い光（D65）の下の色はベースカラーのままで、色のついた光や、"
        "何度も跳ね返った光の色が変わる。素材の特徴から作った曲線で、測定値ではない",
        items=[("NONE", "なし", "RGB から作ったなめらかなスペクトル", 0),
               ("WASHI", "和紙", "長い波長では平らで、青と紫が少し下がる", 1),
               ("IGUSA", "い草", "干した草。青で低く、残った葉緑素の浅い谷が 676 nm にある", 2),
               ("WOOD", "木（杉・檜）", "青から赤へなだらかに上がる", 3),
               ("EARTH", "土・土壁", "鉄の酸化物で 500〜580 nm に急に上がる", 4),
               ("LEAF", "苔・葉", "葉緑素で 553 nm に山、676 nm に谷。700 nm から急に上がる", 5)],
        default="NONE",
    )


class BlendrtLightSettings(bpy.types.PropertyGroup):
    """ライトデータの blendrt の設定（段階 36: 炎）。名前は CLI の scene.rs の read_flame と同じ"""

    akari: EnumProperty(
        name="灯の種類",
        description="光のスペクトルを、街灯や部屋の灯の種類のものにする（段階 73。色温度より先に使う）。明るさは色と強さの輝度で決まる。"
        "色は灯の種類で決まるので、ライトの色は白にしておく",
        items=AKARI_ITEMS,
        default="NASHI",
    )
    use_flame: BoolProperty(
        name="炎",
        description="ポイントライトを、ろうそくや油の灯の炎にする（Cycles にはない）。しずく形の中が場所ごとに光り、向こうが"
        "透けて、影を落とさない。カメラからも見える。ライトの原点が根元で、ローカルの +Z が上",
        default=False,
    )
    flame_height: FloatProperty(
        name="高さ", description="炎の高さ。和ろうそくでおよそ 4〜6 cm、油の灯心で 2〜3 cm",
        subtype="DISTANCE", default=0.045, min=0.0001, soft_min=0.005, soft_max=0.2,
    )
    flame_width: FloatProperty(
        name="太さ", description="炎の一番太い所の直径",
        subtype="DISTANCE", default=0.012, min=0.00001, soft_min=0.002, soft_max=0.1,
    )
    flame_candela: FloatProperty(
        name="光度 (cd)",
        description="炎の明るさ（カンデラ）。1 m 離れた所の照度（lx）と同じ値。和ろうそく 1.1、植物油の灯 0.3〜0.6、"
        "動物の脂 0.05 ほど。空（Sky Texture）と同じ単位なので、昼の光との比も実際と同じになる",
        default=1.1, min=0.0, soft_max=20.0,
    )
    flame_temperature: FloatProperty(
        name="色温度",
        description="炎の光の色温度。ろうそくと油の灯は 1800〜1950 K ほど。スペクトルで描くときはプランクの式で波長ごとに求める",
        subtype="COLOR_TEMPERATURE", default=1900.0, min=800.0, max=20000.0, soft_min=1000.0, soft_max=4000.0,
    )
    # ---- 炎のゆらぎ（段階 44）。既定の値は CLI の scene.rs の FLICKER_DEFAULT と同じ ----
    use_flicker: BoolProperty(
        name="ゆらぎ",
        description="炎をフレームに合わせてゆらす。高さと光度が、ゆっくりした揺れと 1 秒に 10 回ほどの伸び縮みで変わり、部屋の空気の"
        "流れで傾く。時間の平均の明るさは変わらない。動き方はオブジェクトの名前で決まる",
        default=False,
    )
    flame_flicker: FloatProperty(
        name="明るさの揺れ", description="光度のゆらぎの大きさ（平均に対する標準偏差）。0.15 なら、ふだんは ±15% ほど変わる",
        default=0.15, min=0.0, max=1.0, soft_max=0.5,
    )
    flame_draught: FloatProperty(
        name="空気の流れ (m/s)", description="炎を傾ける、部屋の空気の流れの速さ（二乗平均）。閉めた部屋で 0.05、すきま風で 0.1〜0.3 ほど",
        default=0.05, min=0.0, max=5.0, soft_max=0.5,
    )


class BlendrtWorldSettings(bpy.types.PropertyGroup):
    """ワールドの blendrt の設定（段階 37: 月夜、段階 39: 薄明）。名前と既定の値は CLI の scene.rs の night_input・night.rs と同じ"""

    use_moon: BoolProperty(
        name="月夜", description="Sky Texture（Single / Multiple Scattering）の太陽を月に替え、星と大気光を足す（Cycles にはない）。"
        "明るさは実際の月・星と同じで、昼の空と同じ単位（1 = 683 cd/m²）", default=False)
    moon_auto: BoolProperty(
        name="日時から求める", description="太陽と月の向き・月の欠け方を、日時と場所から計算する。切ると、向きは Sky Texture の太陽の向き、月の欠け方は月齢で決める",
        default=True)
    year: IntProperty(name="年", default=2026, min=1600, max=2400)
    month: IntProperty(name="月", default=9, min=1, max=12)
    day: IntProperty(name="日", default=25, min=1, max=31)
    hour: FloatProperty(name="時刻", description="時（19.5 = 19 時 30 分）", default=20.0, min=0.0, max=24.0, step=25, precision=2)
    utc_offset: FloatProperty(name="時差", description="世界時との差（時。日本は 9）", default=9.0, min=-12.0, max=14.0, step=50, precision=1)
    latitude: FloatProperty(name="緯度", description="度。北が正", default=35.0, min=-90.0, max=90.0, precision=2)
    longitude: FloatProperty(name="経度", description="度。東が正", default=135.7, min=-180.0, max=180.0, precision=2)
    north: FloatProperty(name="北の向き", description="シーンの北。0 で +Y、上から見て時計回り", default=0.0, subtype="ANGLE")
    moon_age: FloatProperty(
        name="月齢", description="新月からの日数（0 新月、7.4 上弦、14.8 満月、22.1 下弦）", default=14.8, min=0.0, max=29.53, precision=1)
    stars: FloatProperty(name="星", description="星の明るさの倍率（1 で実際の明るさ、0 で描かない）", default=1.0, min=0.0, soft_max=10.0)
    glow: FloatProperty(name="大気光", description="月のない夜の空の明るさの倍率（1 で暗い場所の空）", default=1.0, min=0.0, soft_max=10.0, max=1000.0)
    moon_size: FloatProperty(name="月の大きさ", description="見かけの大きさの倍率（1 で実際の 0.5°）。届く光の量は変わらない", default=1.0, min=0.1, max=20.0)
    moon_seen: FloatProperty(
        name="月の見え方", description="カメラから直接見える月の明るさの倍率。まわりを照らす光は変えない。小さくすると月の模様が見えてくる",
        default=1.0, min=0.0, max=1.0, precision=4, step=0.1)
    use_twilight: BoolProperty(
        name="薄明", description="Sky Texture（Single / Multiple Scattering）の空を、太陽が沈んだ後も続く計算にする（Cycles にはない）。"
        "残照・地球の影・赤紫の帯が大気の計算から出る。月夜も入れると、日没から月夜まで続く", default=False)
    volcanic: FloatProperty(
        name="成層圏の塵", description="高さ 20 km の薄い塵の層の量。1 で噴火のない年、40〜60 で 1991 年のピナトゥボ山の噴火の後。"
        "多いと、日没の後の赤い光が空の高い所まで広がる", default=1.0, min=0.0, soft_max=60.0, max=1000.0)

    # 雨（段階 42）。名前は CLI の scene.rs の read_rain と同じ
    use_rain: BoolProperty(
        name="雨", description="「濡れ」のマテリアルの水たまりに、雨粒の波紋を立てる（Cycles にはない）。波の形は、表面張力と重力の波の式から"
        "計算し、フレームに合わせて動く。落ちてくる雨粒は描かない", default=False)
    rain_rate: FloatProperty(
        name="雨の強さ", description="1 時間に降る量（mm/h）。弱い雨で 1〜2、本降りで 10〜20", default=1.0, min=0.0, soft_max=50.0, max=300.0)
    rain_drop: FloatProperty(
        name="雨粒の直径", description="雨粒の平均の直径（mm）。小さいほど、同じ強さでも数が増える。軒のしずくは 4〜5",
        default=2.0, min=0.2, soft_min=0.5, max=8.0)
    rain_height: FloatProperty(
        name="落ちる高さ", description="しずくが落ちる高さ。0 なら空から（終端速度で当たる）", default=0.0, min=0.0, soft_max=10.0, unit="LENGTH")

    # 光柱（段階 74）。名前は CLI の scene.rs の read_kouchu と同じ
    use_kouchu: BoolProperty(
        name="光柱", description="地面の近くに水平にそろって浮かぶ板の形の氷の結晶（ダイヤモンドダスト）の層を置き、灯の上と下に立つ"
        "光の柱を出す（Cycles にはない）。冷えて風の弱い夜に見える", default=False)
    kouchu_density: FloatProperty(
        name="結晶の量", description="水平にそろった板の、上から見た面積の和（1 km の厚さあたり。1/km）。径 0.5 mm の板が 1 L に"
        "50 個で 10 ほど", default=3.0, min=0.0, soft_max=30.0, max=300.0)
    kouchu_tilt: FloatProperty(
        name="板の傾き", description="板の傾きの標準偏差（度）。小さいほど柱が細く明るい。ふつう 0.5〜3", default=0.5, min=0.05, soft_max=5.0, max=20.0)
    kouchu_bottom: FloatProperty(name="層の下", description="結晶の層の下の高さ（ワールドの Z）", default=0.0, unit="LENGTH")
    kouchu_top: FloatProperty(name="層の上", description="結晶の層の上の高さ（ワールドの Z）。高いほど柱が長い", default=100.0, unit="LENGTH")
    kouchu_range: FloatProperty(
        name="数える距離", description="カメラからこの距離までの結晶を数える", default=3000.0, min=1.0, soft_max=10000.0, unit="LENGTH")
    kouchu_cover: FloatProperty(
        name="結晶のある所", description="結晶がかたまって浮かぶ所の割合（段階 75）。1 なら一様。小さいほど、柱の立つ灯が減り、柱がとぎれる"
        "（結晶の量は平均のまま）", default=1.0, min=0.02, max=1.0, subtype="FACTOR")
    kouchu_patch: FloatProperty(
        name="むらの大きさ", description="結晶のかたまりの横の大きさ（縦はその 3 分の 1）", default=150.0, min=1.0, soft_max=1000.0, unit="LENGTH")
    # 空気の澄み具合（段階 77）。名前は CLI の scene.rs の read_kuuki と同じ
    use_kuuki: BoolProperty(
        name="空気", description="カメラのまわりの空気が光を弱め、灯・空・太陽の光を散らして光のにじみと遠くのかすみを出す（Cycles にはない）。"
        "湿度が高いほど、空気の細かい粒が水を吸ってふくらみ、かすむ", default=False)
    kuuki_temp: FloatProperty(
        name="気温", description="気温（℃）。空気の分子の密度（青いかすみ）が変わる。冬と夏の違いの多くは、湿度と粒の量から来る",
        default=10.0, min=-60.0, max=50.0)
    kuuki_humidity: FloatProperty(
        name="湿度", description="相対湿度（%）。40% を超えると粒が水を吸ってふくらみ、光を散らす量が増える（90% で約 2.6 倍）。97% で止める。水滴の霧は、下の「霧」で足す",
        default=60.0, min=0.0, max=100.0, subtype="PERCENTAGE")
    kuuki_vis: FloatProperty(
        name="乾いた空気の見通し", description="湿度 40% 以下のときに見通せる距離（km）。空気の細かい粒の量を決める。"
        "冬の澄んだ田舎で 100〜200、夏の町で 20〜40、空気の分子だけなら 296", default=50.0, min=0.1, soft_max=300.0, max=300.0)
    kuuki_top: FloatProperty(
        name="層の上", description="空気の層の上の高さ（ワールドの Z）。冷え込んだ夜は低い", default=1000.0, unit="LENGTH")
    kuuki_radius: FloatProperty(
        name="半径", description="カメラからこの距離（km）までの空気を数える（その先は空の色に任せる）", default=20.0, min=0.01, soft_max=100.0)
    # 水滴の霧（段階 99）
    use_kiri: BoolProperty(
        name="霧", description="湿った空気が冷えて水滴になった霧を、「空気」に足す。灯のまわりの光の輪や、日を背にしたときの白虹も、"
        "水滴の大きさに応じて出る", default=False)
    kiri_vis: FloatProperty(
        name="霧の見通し", description="霧の中で見通せる距離。濃い霧で 50 m、ふつうの霧で 200〜1000 m、もやで数 km",
        default=200.0, min=5.0, soft_max=2000.0, max=10000.0, unit="LENGTH")
    kiri_top: FloatProperty(
        name="霧の上", description="霧が消える高さ（ワールドの Z）。カメラより低くすると、霧を見おろす雲海になる", default=100.0, unit="LENGTH")
    kiri_soft: FloatProperty(
        name="上のぼけ", description="霧の上の端で、だんだん薄くなる厚さ。0 なら、はっきりした面になる", default=30.0, min=0.0, soft_max=200.0, unit="LENGTH")
    kiri_size: FloatProperty(
        name="水滴の直径", description="水滴の平均の直径（µm）。野の霧で 5〜20、海の霧や雲で 15〜30。小さいほど灯のまわりの輪が大きくぼんやりし、"
        "大きいほど白虹がはっきりする", default=15.0, min=2.0, max=60.0)
    kiri_spread: FloatProperty(
        name="大きさのばらつき", description="水滴の大きさのばらつき（有効分散）。小さいほど、光の輪や白虹の縞と色がはっきりする",
        default=0.1, min=0.02, max=0.3)
    # 霧のむらと流れ（段階 100）
    kiri_mura: FloatProperty(
        name="むら", description="霧の濃淡の強さ。0 なら一様。1 なら、切れ間から平均の 2 倍の濃さまで変わる。平均の濃さは変わらない",
        default=0.0, min=0.0, max=1.0, subtype="FACTOR")
    kiri_mura_size: FloatProperty(
        name="むらの大きさ", description="濃い所と薄い所の間のおよその距離。縦はこの 0.4 倍。野の霧で 10〜50 m、谷の霧や雲海で 100〜500 m",
        default=60.0, min=0.5, soft_max=500.0, max=5000.0, unit="LENGTH")
    kiri_wind: FloatProperty(
        name="風の速さ", description="むらが流れる速さ（m/s）。フレームに合わせて動き、形も少しずつ変わる。霧の出る朝は 0.5〜3 m/s ほど",
        default=1.0, min=0.0, soft_max=10.0)
    kiri_wind_dir: FloatProperty(
        name="風の向き", description="風が吹いて行く向き。0° で +X、90° で +Y", default=0.0, subtype="ANGLE")
    kouchu_kira: FloatProperty(
        name="きらめき", description="カメラの近くで、向きのばらばらな結晶が灯の光を返して光る点（細氷のきらめき。段階 76）の結晶の量"
        "（面積の和。1/km）。0 なら描かない。層の中だけに浮かぶ", default=0.0, min=0.0, soft_max=30.0, max=1000.0)
    kouchu_kira_size: FloatProperty(
        name="結晶の大きさ", description="きらめく結晶の差し渡し（mm）。大きいほど数が減り、1 つずつが明るい", default=0.3, min=0.02, soft_max=1.0, max=5.0)
    kouchu_kira_range: FloatProperty(
        name="きらめく距離", description="カメラからこの距離までの結晶をきらめかせる（1 m より近いものは描かない）", default=30.0, min=2.0,
        soft_max=200.0, unit="LENGTH")
    kouchu_halo: BoolProperty(
        name="ハロ", description="結晶の中を通って曲がる光を描く（段階 78）。向きのばらばらな結晶（きらめきの量）で月・太陽のまわりの 22°・46° の"
        "ハロと、灯のまわりのハロのきらめき、水平にそろった板（結晶の量）で幻月・幻日と白い幻日環", default=False)
    kouchu_thick: FloatProperty(
        name="板の厚さ", description="そろった板の厚さと差し渡しの比。厚いほど側面が広く、幻月が明るい", default=0.2, min=0.02, max=1.0)
    kouchu_ext: BoolProperty(
        name="結晶で弱める", description="光柱・きらめき・空気の光と、層の向こうの物・灯・空の光を、結晶の影の面積 × 数で弱める（段階 79）。"
        "結晶が濃いほど遠くがかすむ", default=True)

def _lens_update(self, context):
    """レンズを選んだら、カメラの焦点距離と F 値を、そのレンズの焦点距離と開放にする（後から変えてよい）"""
    spec, cam = pinto.LENS_SPECS.get(self.lens_type), self.id_data
    if spec is not None and isinstance(cam, bpy.types.Camera):
        cam.lens, cam.dof.aperture_fstop = spec[:2]


class BlendrtCameraSettings(bpy.types.PropertyGroup):
    """カメラデータの blendrt の設定（段階 21: レンズの設計データで描く）"""

    # 番号は .blend に残る値（CLI の scene.rs の read_lens と同じ）
    lens_type: EnumProperty(
        name="レンズ",
        description="実在のレンズの設計データ（面の並び）を光線でたどって描く。収差・周辺減光・玉ボケの形が出る（Cycles にはない）。"
        "選ぶと、カメラの焦点距離と F 値も、そのレンズの焦点距離と開放に変わる（後から変えてよい）",
        items=(
            ("NONE", "なし（薄いレンズ）", "Cycles と同じ理想的なレンズ", 0),
            ("DGAUSS50", "ダブルガウス 50mm F2", "標準レンズの代表的な形（US 2,673,491）。色収差あり", 1),
            ("WIDE22", "広角 22mm", "広角レンズ（Nakamura）", 2),
            ("FISHEYE10", "魚眼 10mm", "魚眼レンズ（Muller）。強い樽型の歪み", 3),
            ("TELE250", "望遠 250mm", "望遠レンズ（Sigler）", 4),
            ("TRIPLET100", "トリプレット 100mm F2.8", "3 枚玉。後ろの玉ボケの縁が光る、泡のようなボケ", 6),
            ("PETZVAL85", "ペッツバール型 85mm F2", "貼り合わせ 2 組。中央が鋭く、周辺のボケが渦を巻く（ぐるぐるボケ）", 7),
            ("SOFT75", "単玉ソフト 75mm F4", "貼り合わせ 1 組（ベス単と同じ形）。芯のまわりに光がにじむ。F9 ほどまで絞ると、にじみが消える", 8),
            ("PLANAR50", "プラナー型 50mm F0.7", "ロウソクの灯だけで撮るための、いちばん明るいレンズ。ピントの合う幅がごく薄い。画面の対角 27 mm まで写る（センサーの幅は 22 mm ほどに）", 9),
            ("ASPH50", "非球面 50mm F1.2", "非球面を 2 面使った標準レンズ。開放から鋭く、ボケの中に型の削り跡の輪（玉ねぎボケ）が出る", 10),
            ("ANAMORPHIC50", "アナモルフィック 50mm F2（2 倍）", "横だけを縮めて写す、映画用のレンズ。ボケが縦長の楕円になり、ゴーストを入れると灯から横に光の筋が走る。横長の画面（2.39:1 など）に向く", 11),
            ("MIRROR500", "反射望遠 500mm F6.7", "鏡で光を折り返す望遠レンズ（US 4,666,259）。ボケが輪（ドーナツ）になる。絞りは変えられない", 12),
            ("STF135", "STF 135mm F2.8", "黒い液体の入った玉で縁ほど暗くして、ボケの縁を溶かすレンズ（特開 2012-128151）。絞ると効き目が減る", 13),
            ("WIDE35", "広角 35mm F1.4", "明るい広角レンズ（US 3,576,360）", 14),
            ("SONNAR50", "ゾナー型 50mm F2", "3 組 6 枚の、昔の標準レンズ（独特許 570,983）。中央は鋭く、四隅は甘くて暗い", 15),
            ("MACRO100", "マクロ 100mm F2.8（等倍）", "前の組だけを動かして、等倍まで近寄れるレンズ（US 4,653,876）。ピントの距離 0.18 m ほどで、実物と同じ大きさに写る", 16),
            ("FILE", "ファイル", "pbrt の .dat と同じ形のファイル（曲率半径・間隔・屈折率かガラスの名前・有効径 [・アッベ数]、mm）", 5),
        ),
        default="NONE", update=_lens_update,
    )
    lens_file: StringProperty(name="ファイル", subtype="FILE_PATH", description="レンズの設計データのファイル")
    # ---- アオリと露光中のピント送り（段階 109。名前は scene.rs の read_focus_fx と同じ） ----
    use_focus_tilt: BoolProperty(
        name="アオリ", default=False,
        description="ピントの合う面を傾ける（ティルトレンズ）。ピントの距離の点を軸に回るので、そこにはピントが合ったまま",
    )
    focus_tilt_y: FloatProperty(
        name="前後の傾き", default=math.radians(60.0), min=math.radians(-89.0), max=math.radians(89.0), subtype="ANGLE",
        description="正なら画面の上ほど遠くにピントが合う（地面や机に沿わせると、手前から奥まで鋭くなる）。負なら逆で、ミニチュアのように写る",
    )
    focus_tilt_x: FloatProperty(
        name="左右の傾き", default=0.0, min=math.radians(-89.0), max=math.radians(89.0), subtype="ANGLE",
        description="正なら画面の右ほど遠くにピントが合う",
    )
    use_focus_pull: BoolProperty(
        name="露光中のピント送り", default=False,
        description="撮っている間にピントを動かす。鋭い芯のまわりに、柔らかいボケが重なる",
    )
    focus_pull_distance: FloatProperty(
        name="送る先の距離", default=3.0, min=0.001, soft_max=100.0, subtype="DISTANCE",
        description="露光の終わりにピントが合う距離（カメラから）",
    )
    focus_pull_hold: FloatProperty(
        name="止める時間", default=0.5, min=0.0, max=1.0, subtype="FACTOR",
        description="はじめのピントに止めておく時間の割合。大きいほど芯がはっきり残る",
    )
    lens_onion: FloatProperty(
        name="玉ねぎボケ", default=1.0, min=0.0, soft_max=4.0, max=100.0,
        description="非球面の型の削り跡で、ボケの中に出る同心の輪の強さ（1 = 設計データの値、0 = 磨き上げた面で輪が出ない）。非球面のあるレンズだけに効く",
    )
    lens_dispersion: BoolProperty(
        name="色収差",
        default=True,
        description="分散の分かるガラスで波長ごとに曲げる（色のにじみが出る）",
    )
    # ---- ゴースト（段階 23） ----
    lens_ghosts: BoolProperty(
        name="ゴースト",
        default=False,
        description="レンズの面で 2 回反射した光（太陽や照明の前に並ぶ絞りの形の光の玉）を、光源から光線をたどって描く",
    )
    lens_ghost_rays: IntProperty(
        name="光線の数", default=16384, min=256, max=1048576,
        description="1 サンプルごとに光源から飛ばす光線の数。多いほどゴーストのノイズが減り、遅くなる",
    )
    # 番号は .blend に残る値（scene.rs の read_lens と同じ）
    lens_coating: EnumProperty(
        name="コーティング",
        description="レンズの面（空気との境）の反射防止膜",
        items=(
            ("NONE", "なし", "ガラスのまま（1 面で約 4% 反射する。明るいゴースト）", 0),
            ("SINGLE", "単層（MgF2）", "550 nm の 1/4 波長の MgF2 の膜（緑の反射が減り、紫がかったゴーストになる）", 1),
            ("MULTI", "3 層", "MgF2・ZrO2・中くらいの屈折率の 3 層の膜（可視の広い範囲で反射が 0.5% ほど。ゴーストは暗く青紫に）", 2),
        ),
        default="SINGLE",
    )
    lens_ghost_gain: FloatProperty(
        name="強さ", default=1.0, min=0.0, soft_max=100.0,
        description="ゴーストの明るさの倍率（1 が物理的な明るさ）",
    )
    lens_sensor_reflect: FloatProperty(
        name="センサーの反射率", default=0.0, min=0.0, max=1.0, subtype="FACTOR",
        description="センサーで反射してレンズの面でもう一度反射し、センサーに戻る光のゴースト（0 = 描かない。実際のセンサーは数 %）",
    )


CHUNK_SEC = 0.5  # 続けて描く時間の目安（秒）。プレビューの操作と F12 の中止は、この切れ目で効く


def render_chunk(r, done, goal, per_sample):
    """goal サンプルまでのうち、CHUNK_SEC 秒ほどで描ける分だけ描く。per_sample は 1 サンプルにかかった時間（秒）で、
    まだ分からない（None）ときは 1 サンプルだけ描いて測る。描いた後のサンプル数と、1 サンプルの時間を返す"""
    n = 1 if per_sample is None else int(CHUNK_SEC / max(per_sample, 1e-6))
    t = time.perf_counter()
    now = r.render(max(1, min(n, goal - done, 16)))
    return now, (time.perf_counter() - t) / max(now - done, 1)


class _Progress:
    """F12 の途中の絵（デノイズなし）を描画ウィンドウに出す。描く時間の 5% ほどまでしか使わない"""

    def __init__(self, engine, r, w, h, layer, transparent):
        self.engine, self.r, self.size, self.layer, self.transparent = engine, r, (w, h), layer, transparent
        self.result = None
        self.start = time.perf_counter()
        # 画面のない描画（blender -b）では出さない
        self.next = math.inf if bpy.app.background and not os.environ.get("BLENDRT_PROGRESS") else 0.0

    def show(self):
        t = time.perf_counter()
        if t < self.next:
            return
        ww, wh = self.r.size()
        buf = self.r.read_passes("off")["Combined"] if self.transparent else self.r.read("off")
        a = np.frombuffer(buf, np.float32).reshape(wh, ww, 4)[::-1]
        if self.result is None:
            self.result = self.engine.begin_result(0, 0, *self.size, layer=self.layer)
        if (self.result.resolution_x, self.result.resolution_y) == (ww, wh):
            for rp in self.result.layers[0].passes:
                if rp.name == "Combined":
                    rp.rect.foreach_set(np.ascontiguousarray(a).ravel())
            self.engine.update_result(self.result)
        now = time.perf_counter()
        self.next = now + max(1.0, 20.0 * (now - t))

    def step(self, done):
        """手伝いの Mac と分けて描くときに、次に続けて描く数。重い場面では少なくして、途中の絵と中止を早くする"""
        return 16 if done and (time.perf_counter() - self.start) / done < 0.05 else 4

    def take(self):
        """仕上げの絵を入れるために渡す（出していなければ None）"""
        x, self.result = self.result, None
        return x

    def close(self, cancel=False):
        x = self.take()
        if x is not None:
            self.engine.end_result(x, cancel=cancel)


class BlendrtRenderEngine(bpy.types.RenderEngine):
    bl_idname = ENGINE_ID
    bl_label = "Utsuroi"
    # マテリアルのプレビュー球は描かない
    bl_use_preview = False
    # マテリアルプレビュー表示は EEVEE で代用する（「レンダー」表示は view_draw で自前に描く）
    bl_use_eevee_viewport = True
    # Blender 標準のシェーダーノードを使う。既定は True（独自のノード）で、そのままだと
    # シェーダーエディターが選べず、「Shading」の画面も選んだマテリアルに切り替わらない
    bl_use_shading_nodes_custom = False

    # ---- F12 ----

    def render(self, depsgraph):
        if self.is_preview:
            return
        if core is None:
            self.report({"ERROR"}, f"Utsuroi: blendrt_core を読み込めません（{CORE_ERROR}）")
            return
        scene = depsgraph.scene
        tmpdir = tempfile.mkdtemp(prefix="blendrt_")
        try:
            self._render(depsgraph, scene, tmpdir)
        except Exception as e:
            self.report({"ERROR"}, f"Utsuroi: {e}")
        finally:
            # やめたか失敗したとき、途中の絵が残っていれば片付ける
            p = getattr(self, "_progress", None)
            if p is not None:
                p.close(cancel=True)
                self._progress = None
            shutil.rmtree(tmpdir, ignore_errors=True)

    def update_render_passes(self, scene=None, renderlayer=None):
        """描画結果に作るパス（コンポジターの Render Layers ノードの出力になる）"""
        self.register_pass(scene, renderlayer, "Combined", 4, "RGBA", "COLOR")
        for prop, name, n, chans, kind in DATA_PASSES:
            if getattr(renderlayer, prop, False):
                self.register_pass(scene, renderlayer, name, n, chans, kind)
        if store_denoise_passes(renderlayer):
            for name, n, chans, kind in DENOISE_PASSES:
                self.register_pass(scene, renderlayer, name, n, chans, kind)
        hours = day_hours(scene.blendrt) if scene is not None else []
        if hours:
            # 時刻ごとの絵。ライトグループの仕組みを使うので、グループのパスは作れない
            for name in dict.fromkeys(f"Time_{day_clock(x)}" for x in hours):
                self.register_pass(scene, renderlayer, name, 4, "RGBA", "COLOR")
            return
        # ライトグループ（Cycles と同じ名前）
        for lg in getattr(renderlayer, "lightgroups", []):
            self.register_pass(scene, renderlayer, f"Combined_{lg.name}", 3, "RGB", "COLOR")

    def _render(self, depsgraph, scene, tmpdir):
        w, h = render_size(scene)
        view_layer = depsgraph.view_layer
        spp = final_samples(scene, view_layer)
        t0 = time.perf_counter()
        self.update_stats("Utsuroi", "シーンを集めています")
        prefs = preferences()
        share = prefs is not None and prefs.share
        b = scene.blendrt
        hours = day_hours(b)
        if hours:
            if len({day_clock(x) for x in hours}) < len(hours):
                raise RuntimeError("「一日を一度に描く」の時刻が重なっています。始めと終わりを離すか、枚数を減らしてください")
            if share:
                share = False
                self.report({"WARNING"}, "Utsuroi: 一日を一度に描くときは、この Mac だけで描きます")
            if len(view_layer.lightgroups):
                self.report({"WARNING"}, "Utsuroi: 一日を一度に描くときは、ライトグループのパスを作りません")
        # モーションブラー（段階 122）: 露光の間の動きを集め、露光の中央のフレームで場面を集める
        mo = None
        if scene.render.use_motion_blur and view_layer.use_motion_blur and scene.render.motion_blur_shutter > 0.0:
            mo = motion.Motion(self, depsgraph)
        try:
            if mo is not None:
                mo.gather(depsgraph)
            sc = export.build_scene(core, depsgraph, tmpdir, w, h, spp, lightgroups=not hours, share=share, motion=mo)
        finally:
            if mo is not None:
                mo.restore()
        scene, view_layer = depsgraph.scene, depsgraph.view_layer
        b = scene.blendrt
        # 2 倍で描いて縮める（段階 130）: レンダラーの 1 サンプルが、仕上がりの画素の 4 サンプル分になる
        unit = 4 if b.double else 1
        if b.double:
            sc.set_double()
        t1 = time.perf_counter()
        self.update_stats("Utsuroi", "GPU に載せています")
        # 複製が多すぎなければワールド座標に展開して速く描く
        r = core.Renderer(sc, flatten=True, share=share, day=(hours, day_show(b, hours)) if hours else None)
        t2 = time.perf_counter()
        for msg in r.warnings():
            self.report({"WARNING"}, "Utsuroi: " + msg)

        # ボーダー描画: 全体のカメラのまま窓の中だけを描く（描画結果は窓の大きさになる）
        wx, wy, ww, wh = render_window(scene, w, h)
        if (wx, wy, ww, wh) != (0, 0, w, h):
            r.set_window(wx, wy, ww, wh)
        # フィルム: 透過背景とデータパス
        data = any(getattr(view_layer, prop, False) for prop, *_ in DATA_PASSES)
        world = view_layer.world_override or scene.world
        mist = world.mist_settings if world is not None else None
        r.set_film(
            transparent=scene.render.film_transparent,
            data_passes=data,
            mist_start=mist.start if mist else 5.0,
            mist_depth=mist.depth if mist else 25.0,
            mist_falloff=MIST_FALLOFF.get(mist.falloff, 2.0) if mist else 2.0,
            alpha_threshold=view_layer.pass_alpha_threshold,
        )

        # 描き終えてから困らないよう、先に確かめる
        denoise = b.denoise
        if denoise == "deyes" and (why := core.deyes_problem()):
            self.report({"WARNING"}, f"Utsuroi: OIDN でデノイズします。{why}")
            denoise = "auto"

        progress = self._progress = _Progress(self, r, w, h, view_layer.name, scene.render.film_transparent)
        early = (b.adaptive_limit, denoise, scene.view_settings.exposure) if b.adaptive and not hours else None
        self._paint(r, -(-spp // unit), share, progress, early, unit)
        t3 = time.perf_counter()
        if self.test_break():
            return

        self.update_stats("Utsuroi", "デノイズ中")
        r.set_post(**post_settings(scene))
        passes = r.read_passes(denoise)
        # ライトグループ: RGBA → RGB にして Combined_<名前> に
        for lg, buf in zip(view_layer.lightgroups, passes.pop("Lightgroups", [])):
            passes[f"Combined_{lg.name}"] = np.frombuffer(buf, np.float32).reshape(-1, 4)[:, :3].tobytes()
        for x, buf in zip(hours, passes.pop("Day", [])):
            passes[f"Time_{day_clock(x)}"] = buf
            if b.day_save:
                px = np.ascontiguousarray(np.frombuffer(buf, np.float32).reshape(wh, ww, 4)[::-1]).ravel()
                _day_shots.append((view_layer.name, day_clock(x), ww, wh, px))
        result = progress.take() or self.begin_result(0, 0, w, h, layer=view_layer.name)
        try:
            rw, rh = result.resolution_x, result.resolution_y
            if (rw, rh) != (ww, wh):
                raise RuntimeError(f"描画結果の大きさ {rw}×{rh} が描いた窓 {ww}×{wh} と違います")
            for rp in result.layers[0].passes:
                buf = passes.get(rp.name)
                if buf is None:
                    continue
                n = rp.channels
                # 上の行から → Blender の行の順（下から）
                a = np.frombuffer(buf, np.float32).reshape(wh, ww, n)[::-1]
                rp.rect.foreach_set(np.ascontiguousarray(a).ravel())
        finally:
            self.end_result(result)
        t4 = time.perf_counter()
        print(f"Utsuroi: {r.triangle_count()} 三角形, {r.device_name()} / 集める {t1 - t0:.2f} 秒, "
              f"GPU 準備 {t2 - t1:.2f} 秒, 描画 {t3 - t2:.2f} 秒, デノイズと保存 {t4 - t3:.2f} 秒")

    def _paint(self, r, spp, share, progress, early=None, unit=1):
        """spp サンプル描く（途中でやめたら戻るだけ）。early: きれいになった所から止めるときの (許す差, デノイズ, 露出)。
        unit: 1 サンプルが、仕上がりの画素の何サンプル分か（表示に使う）"""
        if share:
            try:
                r.start_share(spp)
            except Exception as e:
                share = False
                self.report({"WARNING"}, f"Utsuroi: この Mac だけで描きます: {e}")
        if share:
            try:
                if not self._render_shared(r, spp, progress, unit):
                    return
            finally:
                r.stop_share()
        elif early is not None:
            r.start_adaptive(spp, *early)
            n = 1
            while not self.test_break():
                done, left, per_sample, text = r.adaptive_step(n)
                if text is not None:
                    print(f"Utsuroi: {text}")
                    return
                n = max(1, min(int(CHUNK_SEC / max(per_sample, 1e-6)), 64))
                self.update_progress(done / spp)
                self.update_stats("Utsuroi", f"サンプル {done * unit}/{spp * unit}" + (f"（残り {left:.0%} の所）" if left < 1.0 else ""))
                progress.show()
            return
        done = spp if share else 0
        per_sample = None
        while done < spp:
            if self.test_break():
                return
            done, per_sample = render_chunk(r, done, spp, per_sample)
            self.update_progress(done / spp)
            self.update_stats("Utsuroi", f"サンプル {done * unit}/{spp * unit}")
            if done < spp:
                progress.show()

    def _render_shared(self, r, spp, progress, unit=1):
        """手伝いに来た Mac と分けて描く（段階 87）。途中でやめたら False"""
        end = False
        mine = 0
        while not end:
            if self.test_break():
                return False
            done, mine, helpers, way, end, notes = r.share_step(progress.step(mine))
            for text, bad in notes:
                print(f"Utsuroi: {text}")
                if bad:
                    self.report({"WARNING"}, f"Utsuroi: {text}")
            self.update_progress(min(done / spp, 1.0))
            self.update_stats("Utsuroi", f"サンプル {done * unit}/{spp * unit}（" + (f"手伝う Mac {helpers} 台、{way}" if helpers else "手伝いを待っています") + "）")
            if mine and not end:
                progress.show()  # この Mac の分だけの絵（手伝いの分は、最後に入る）
        print(f"Utsuroi: この Mac {mine * unit} サンプル、手伝い {(spp - mine) * unit} サンプル")
        return True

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
            self.update_stats("Utsuroi", "blendrt_core を読み込めません")
            return
        if vp.failed:
            # 裏のスレッドで失敗した: GPU の中身が分からないので全部送り直す
            vp.failed = False
            vp.cache.forget_gpu()
            vp.scene_dirty = True

        now = time.monotonic()
        view = viewport_view(context, depsgraph)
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
        post = post_settings(scene)
        key = (view, rw, rh, settings.viewport_samples, settings.denoise, tuple(sorted(post.items())))

        # blendrt の光の設定は、スクリプトで変えると更新が届かないので、ここでも見る
        fx = str(export.light_fx_settings(scene))
        if fx != vp.fx:
            vp.scene_dirty = vp.scene_dirty or vp.fx is not None
            vp.fx = fx
        # ワールドの blendrt の設定（霧・雨など）も同じ
        wfx = world_settings(scene)
        if wfx != vp.world_fx:
            if vp.world_fx is not None:
                vp.cache.materials_dirty = True
                vp.scene_dirty = True
            vp.world_fx = wfx
        vp.scene_name = scene.name
        vp.cam_fx = camera_settings(scene.camera)
        new_scene = None
        if vp.scene_dirty:
            vp.scene_dirty = False
            try:
                # 適応的な細分化はこの視点で（操作中に下げた解像度ではなく、ふつうの解像度で）細かさを決める
                dw, dh = max(1, w * pct // 100), max(1, h * pct // 100)
                new_scene = export.build_scene(
                    core, depsgraph, vp.tmpdir, rw, rh, settings.viewport_samples,
                    with_camera=False, cache=vp.cache, dicing_view=view[:3] + (dw, dh))
            except Exception as e:
                vp.status = f"エラー: {e}"
                new_scene = None
                vp.key = None
        if new_scene is not None or key != vp.key:
            # 操作をやめて解像度だけが上がった（視点もシーンも同じ）
            upgrade = (new_scene is None and vp.key is not None and key[0] == vp.key[0] and key[3:] == vp.key[3:]
                       and rw * rh > vp.key[1] * vp.key[2])
            vp.key = key
            vp.start(new_scene, view, rw, rh, settings.viewport_samples, settings.denoise, vp.moving, upgrade, post)

        vp.upload()
        self.update_stats("Utsuroi", vp.status)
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


def world_settings(scene):
    """ワールドの blendrt の設定の値（変わったかを見るため。文字列にして比べる）"""
    w = scene.world
    if w is None:
        return ""
    b = w.blendrt
    vals = (getattr(b, p.identifier) for p in b.bl_rna.properties if p.identifier not in {"rna_type", "name"})
    return repr([w.name] + [tuple(v) if hasattr(v, "__len__") and not isinstance(v, str) else v for v in vals])


def camera_settings(cam):
    """カメラの blendrt の設定の値（world_settings と同じ、変わったかを見るため）"""
    if cam is None or cam.type != "CAMERA":
        return ""
    b = cam.original.data.blendrt
    vals = (getattr(b, p.identifier) for p in b.bl_rna.properties if p.identifier not in {"rna_type", "name"})
    return repr([cam.name] + [tuple(v) if hasattr(v, "__len__") and not isinstance(v, str) else v for v in vals])


def viewport_view(context, depsgraph):
    """ビューポートの視点（視点→ワールド行列, 投影行列, ニアクリップ, カメラの絞りとレンズ）を数の tuple にする。
    絞りとレンズ（段階 110）はカメラから見ているときだけで、それ以外は None（Cycles と同じく、ボケなし）"""
    rv3d = context.region_data
    space = context.space_data
    cam = space.camera if space.use_local_camera and space.camera else depsgraph.scene.camera
    optics = None
    view_to_world = rv3d.view_matrix.inverted()
    proj = rv3d.window_matrix
    ortho = abs(proj[3][3] - 1.0) < 1e-6
    if rv3d.view_perspective == "CAMERA" and cam and cam.type == "CAMERA":
        cd = cam.evaluated_get(depsgraph).data
        clip_start = cd.clip_start
        focus_ob = cd.dof.focus_object
        fpos = focus_ob.evaluated_get(depsgraph).matrix_world.translation if focus_ob is not None else None
        # アドオンの設定は元のデータから読む（スクリプトで変えると、評価後のデータには届かない）
        optics = export.camera_optics(cd, view_to_world, fpos, cam.original.data.blendrt)
        # カメラの枠（猫目ボケは枠の中の位置で決まる。ビューポートは枠より広い・狭い範囲を映す）
        r = depsgraph.scene.render
        s = r.resolution_percentage / 100
        frame = cam.evaluated_get(depsgraph).calc_matrix_camera(
            depsgraph, x=max(1, int(r.resolution_x * s)), y=max(1, int(r.resolution_y * s)),
            scale_x=r.pixel_aspect_x, scale_y=r.pixel_aspect_y)
        optics += (tuple(export.flat(frame)),)
    else:
        clip_start = space.clip_start
        if ortho:
            # 平行投影のビューポートは視点の後ろも映す（Blender は ±clip_end/2 の範囲を描く）
            view_to_world = view_to_world.copy()
            back = view_to_world.col[2].xyz * (space.clip_end * 0.5)
            view_to_world.translation = view_to_world.translation + back
    return (tuple(export.flat(view_to_world)), tuple(export.flat(proj)), float(clip_start), optics)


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
        self.fx = None  # 最後に見た blendrt の光の設定
        self.world_fx = None  # 最後に見た、ワールドの blendrt の設定
        self.cam_fx = None  # 最後に見た、カメラの blendrt の設定
        self.scene_name = None  # 最後に描いたシーン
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

    def start(self, scene_data, view, w, h, target, denoise, moving=False, upgrade=False, post=None):
        """描き直しを始める。scene_data があれば GPU のシーンも更新する。
        moving: 操作中。最初の 1 枚はデノイズせずにすぐ出す
        upgrade: 解像度だけが上がった。今の画像と同じくらいきれいになるまで出さない"""
        self.gen += 1
        prev = self.thread
        self.thread = threading.Thread(
            target=self._run, args=(prev, self.gen, scene_data, view, w, h, target, denoise, moving, upgrade, post or {}),
            daemon=True)
        self.thread.start()

    def _run(self, prev, gen, scene_data, view, w, h, target, denoise, moving, upgrade, post):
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
            view_to_world, proj, clip, optics = view
            cam = None
            if optics is not None:
                cam = core.Scene()
                export.apply_optics(cam, view_to_world, proj, clip, optics[:-1])
                cam.set_camera_frame(list(proj), list(optics[-1]))
            changed |= r.set_view(list(view_to_world), list(proj), clip, w, h, cam, draft=moving)
            warn = "".join(f" / {t}" for t in r.view_warnings())
            if changed:
                self.final_denoise = None
            done = r.samples_done()
            # 描き終えた絵は、デノイズと描いた後の効果が同じなら出し直さない
            look = (denoise, tuple(sorted(post.items())), self.fx)   # fx: フィルムの露出などは、描き直さずに現像だけやり直す
            r.set_post(**post)
            if done >= target and self.final_denoise == look:
                return  # 何も変わっていない。出している画像のまま
            step = 1 if done == 0 else 16
            per_sample = None  # 1 サンプルにかかった時間（秒）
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
                    # 次に絵を出すまでの step サンプルを、1 回が CHUNK_SEC 秒ほどに収まるように分けて描く。
                    # 重い場面でまとめて描くと、操作しても、描き終わるまで（霧の夜道で 8 秒）次の描き直しが始まらない
                    goal = min(done + step, target)
                    while done < goal:
                        done, per_sample = render_chunk(r, done, goal, per_sample)
                        if gen != self.gen:
                            break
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
                self.status = f"サンプル {done}/{target}" + ("（デノイズ済み）" if dn != "off" else "") + warn
                self.needs_redraw = True
                if last:
                    self.final_denoise = look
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
        # スクリプトで設定を変えたときは、再描画も届かないので、ここで気づいて描き直させる
        scene = bpy.data.scenes.get(s.scene_name) if s.scene_name else None
        if scene is not None and (world_settings(scene) != s.world_fx or str(export.light_fx_settings(scene)) != s.fx
                                  or camera_settings(scene.camera) != s.cam_fx):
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
        # F12 用とレンダープレビュー用を、名前だけで見分けられるようにする（欄が狭いので、切れない長さで）
        if cycles is None:
            layout.label(text="Cycles アドオンが無効なので既定値（1024）で描きます", icon="INFO")
        col = layout.column(align=True)
        if cycles is not None:
            col.prop(cycles, "samples", text="サンプル数 F12")
        col.prop(scene.blendrt, "viewport_samples", text="プレビュー")
        col = layout.column(heading="早く止める")
        row = col.row()
        row.prop(scene.blendrt, "adaptive", text="")
        sub = row.row()
        sub.active = scene.blendrt.adaptive
        sub.prop(scene.blendrt, "adaptive_limit", text="許す差")
        if scene.blendrt.adaptive:
            if day_hours(scene.blendrt):
                col.label(text="一日を一度に描くときは効きません", icon="INFO")
            elif preferences() is not None and preferences().share:
                col.label(text="ほかの Mac と分けて描くときは効きません", icon="INFO")
        col = layout.column()
        col.prop(scene.blendrt, "denoise")
        if scene.blendrt.denoise == "deyes" and core is not None and core.deyes_problem():
            col.label(text="重みのファイルがないので OIDN になります", icon="ERROR")
            col.operator("render.blendrt_deyes_install", icon="FILE_FOLDER")
        col.prop(scene.blendrt, "double")
        if cycles is not None and hasattr(cycles, "use_light_tree"):
            # 光源を重要度の木で選ぶ（Cycles と同じ設定）
            col.prop(cycles, "use_light_tree", text="ライトツリー")
        col = layout.column()
        col.prop(scene.blendrt, "viewport_resolution", text="プレビュー解像度")
        col.prop(scene.blendrt, "navigation_resolution", text="操作中の解像度")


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
        col.prop(cycles, "volume_bounces", text="ボリューム")

        col = layout.column()
        col.prop(cycles, "volume_step_rate", text="ボリュームの刻み")
        col.prop(context.scene.blendrt, "vol_march")
        col.prop(context.scene.blendrt, "bump_all")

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


class MATERIAL_PT_blendrt_volume(BlendrtPanel, bpy.types.Panel):
    bl_label = "ボリューム"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw(self, context):
        self.layout.use_property_split = True
        draw_node_view(self.layout, context.material, "ShaderNodeOutputMaterial", "Volume")


class MATERIAL_PT_blendrt_settings(BlendrtPanel, bpy.types.Panel):
    bl_label = "設定"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and hasattr(mat, "cycles") and super().poll(context)

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        # Cycles の設定をそのまま使う（光る面を光源としてサンプルするか。Auto は発光が弱ければしない）
        layout.prop(context.material.cycles, "emission_sampling")


class MATERIAL_PT_blendrt_washi(BlendrtPanel, bpy.types.Panel):
    bl_label = "和紙（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_washi", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_washi
        layout.prop(b, "washi_direct")
        layout.prop(b, "washi_spread")
        layout.prop(b, "washi_fiber")
        layout.prop(b, "washi_fiber_size")
        layout.label(text="拡散透過（Translucent）のある BSDF だけに効きます", icon="INFO")


class MATERIAL_PT_blendrt_igusa(BlendrtPanel, bpy.types.Panel):
    bl_label = "い草（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_igusa", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_igusa
        layout.prop(b, "igusa_dir")
        layout.prop(b, "igusa_diameter")
        layout.prop(b, "igusa_me")
        layout.prop(b, "igusa_depth")
        layout.prop(b, "igusa_var")
        layout.prop(b, "igusa_yure")
        layout.label(text="拡散と誘電体のスペキュラーだけを使います（金属・ガラス・コート・シーンは使わない）", icon="INFO")


class MATERIAL_PT_blendrt_karakami(BlendrtPanel, bpy.types.Panel):
    bl_label = "唐紙（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_karakami", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_karakami
        layout.prop(b, "karakami_pattern")
        col = layout.column()
        col.active = b.karakami_pattern != "PLAIN"
        col.prop(b, "karakami_size")
        col.prop(b, "karakami_pitch")
        layout.prop(b, "karakami_amount")
        layout.prop(b, "karakami_spread")
        layout.prop(b, "karakami_flake")
        layout.prop(b, "karakami_mura")
        layout.label(text="不透明な面だけに効きます", icon="INFO")


class MATERIAL_PT_blendrt_ita(BlendrtPanel, bpy.types.Panel):
    bl_label = "磨いた板（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_ita", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_ita
        col = layout.column(align=True)
        col.prop(b, "ita_dir")
        col.prop(b, "ita_width")
        sub = col.column(align=True)
        sub.active = b.ita_width > 0.0
        sub.prop(b, "ita_length")
        col = layout.column(align=True)
        col.prop(b, "ita_ring")
        col.prop(b, "ita_contrast")
        col.prop(b, "ita_figure")
        col = layout.column(align=True)
        col.prop(b, "ita_fiber")
        col.prop(b, "ita_spread")
        col = layout.column(align=True)
        col.prop(b, "ita_polish")
        col.prop(b, "ita_path")
        col.prop(b, "ita_mura")
        col = layout.column(align=True)
        col.prop(b, "ita_warp")
        col.prop(b, "ita_yase")
        col.prop(b, "ita_bleach")
        col.prop(b, "ita_dirt")
        col.prop(b, "ita_knots")
        col.prop(b, "ita_gap")
        col = layout.column(align=True)
        col.prop(b, "ita_ame")
        col.prop(b, "ita_ame_top")
        col.prop(b, "ita_ame_fade")
        col.prop(b, "ita_ware")
        layout.label(text="不透明な面だけに効きます", icon="INFO")


class MATERIAL_PT_blendrt_tsuchi(BlendrtPanel, bpy.types.Panel):
    bl_label = "土壁（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_tsuchi", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_tsuchi and not b.use_ita
        col = layout.column(align=True)
        col.prop(b, "tsuchi_grain")
        col.prop(b, "tsuchi_relief")
        col.prop(b, "tsuchi_trowel")
        col.prop(b, "tsuchi_mura")
        col = layout.column(align=True)
        col.prop(b, "tsuchi_straw")
        sub = col.column(align=True)
        sub.active = b.tsuchi_straw > 0.0
        sub.prop(b, "tsuchi_straw_size")
        layout.label(text="不透明な面だけに効きます（磨いた板と両方なら板）", icon="INFO")


class MATERIAL_PT_blendrt_haku(BlendrtPanel, bpy.types.Panel):
    bl_label = "箔（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_haku", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_haku and not (b.use_ita or b.use_tsuchi or b.use_karakami)
        col = layout.column(align=True)
        col.prop(b, "haku_metal")
        col.prop(b, "haku_pattern")
        col = layout.column(align=True)
        if b.haku_pattern == "LEAF":
            col.prop(b, "haku_size")
            col.prop(b, "haku_ashi")
            col.prop(b, "haku_mura")
            col.prop(b, "haku_wear")
        else:
            col.prop(b, "haku_amount")
            col.prop(b, "haku_piece")
            col.prop(b, "haku_noge")
            col.prop(b, "haku_kasumi")
        col = layout.column(align=True)
        col.prop(b, "haku_spread")
        col.prop(b, "haku_wrinkle")
        layout.label(text="不透明な面だけに効きます（唐紙・板・土壁とは一緒に使えません）", icon="INFO")


class MATERIAL_PT_blendrt_raden(BlendrtPanel, bpy.types.Panel):
    bl_label = "螺鈿（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_raden", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_raden and not (b.use_ita or b.use_tsuchi or b.use_karakami or b.use_haku)
        layout.prop(b, "raden_pattern")
        if b.raden_pattern != "WHOLE":
            col = layout.column(align=True)
            col.prop(b, "raden_piece")
            col.prop(b, "raden_gap" if b.raden_pattern == "WARI" else "raden_amount")
        col = layout.column(align=True)
        col.prop(b, "raden_period")
        col.prop(b, "raden_var")
        col.prop(b, "raden_sigma")
        col = layout.column(align=True)
        col.prop(b, "raden_wave")
        col.prop(b, "raden_wave_size")
        col.prop(b, "raden_spread")
        layout.prop(b, "raden_body")
        layout.label(text="不透明な面だけに効きます（唐紙・板・土壁・箔とは一緒に使えません）", icon="INFO")


class MATERIAL_PT_blendrt_urushi(BlendrtPanel, bpy.types.Panel):
    bl_label = "漆（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_urushi", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_urushi and not (b.use_ita or b.use_tsuchi or b.use_karakami or b.use_haku or b.use_raden)
        col = layout.column(align=True)
        col.prop(b, "urushi_thick")
        col.prop(b, "urushi_dense")
        col.prop(b, "urushi_mura")
        col = layout.column(align=True)
        col.prop(b, "urushi_edge")
        sub = col.column(align=True)
        sub.active = b.urushi_edge > 0.0
        sub.prop(b, "urushi_edge_min")
        layout.prop(b, "urushi_powder")
        if b.urushi_powder != "NONE":
            layout.prop(b, "urushi_metal")
            col = layout.column(align=True)
            col.prop(b, "urushi_amount")
            col.prop(b, "urushi_size")
            col.prop(b, "urushi_tilt" if b.urushi_powder == "NASHIJI" else "urushi_polish")
            col.prop(b, "urushi_kasumi")
        if not context.scene.blendrt.use_spectral:
            layout.label(text="「スペクトル」を切っていると、赤が明るくなりすぎます", icon="INFO")
        layout.label(text="不透明な面だけに効きます（唐紙・板・土壁・箔・螺鈿とは一緒に使えません）", icon="INFO")


class MATERIAL_PT_blendrt_yu(BlendrtPanel, bpy.types.Panel):
    bl_label = "釉薬（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_yu", text="")

    def draw_kama(self, context, layout, b):
        layout.prop(b, "kama_recipe")
        for keys in (("kama_base", "kama_fe", "kama_cu", "kama_co"), ("yu_thick", "yu_mura", "yu_pit"), ("kama_temp", "kama_hold", "kama_cool"),
                     ("kama_flame", "kama_uneven", "kama_dir", "kama_ash"), ("kama_body", "yu_crack_width", "yu_stain")):
            col = layout.column(align=True)
            for k in keys:
                col.prop(b, k)
        col = layout.column(align=True)
        col.prop(b, "kama_spot")
        sub = col.column(align=True)
        sub.active = b.kama_spot > 0.0
        for k in ("kama_spot_size", "kama_film", "kama_halo", "kama_core", "kama_wrinkle", "kama_depth"):
            sub.prop(b, k)
        layout.prop(b, "yu_use_foot")
        if b.yu_use_foot:
            col = layout.column(align=True)
            col.prop(b, "yu_foot")
            col.prop(b, "yu_wave")
        text = _kama_text(b)
        if text:
            box = layout.box().column(align=True)
            box.label(text="焼き上がり")
            for t in text:
                box.label(text=t)
        if not context.scene.blendrt.use_spectral:
            layout.label(text="「スペクトル」を切っていると、濃い釉の色がずれます", icon="INFO")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_yu and not (b.use_ita or b.use_tsuchi or b.use_karakami or b.use_haku or b.use_raden or b.use_urushi)
        layout.prop(b, "use_kama")
        if b.use_kama:
            self.draw_kama(context, layout, b)
            return
        layout.prop(b, "yu_recipe")
        col = layout.column(align=True)
        for k in ("yu_thick", "yu_mura", "yu_pit"):
            col.prop(b, k)
        col = layout.column(align=True)
        col.prop(b, "yu_edge")
        sub = col.column(align=True)
        sub.active = b.yu_edge > 0.0
        sub.prop(b, "yu_edge_min")
        col = layout.column(align=True)
        for k in ("yu_metal", "yu_dense", "yu_yellow"):
            col.prop(b, k)
        col = layout.column(align=True)
        col.prop(b, "yu_scatter")
        col.prop(b, "yu_fine")
        col = layout.column(align=True)
        col.prop(b, "yu_crack")
        sub = col.column(align=True)
        sub.active = b.yu_crack > 0.0
        sub.prop(b, "yu_crack_width")
        sub.prop(b, "yu_stain")
        layout.prop(b, "yu_use_foot")
        if b.yu_use_foot:
            col = layout.column(align=True)
            for k in ("yu_foot", "yu_wave", "yu_bead"):
                col.prop(b, k)
        if not context.scene.blendrt.use_spectral:
            layout.label(text="「スペクトル」を切っていると、濃い釉の色がずれます", icon="INFO")
        layout.label(text="不透明な面だけに効きます（唐紙・板・土壁・箔・螺鈿・漆とは一緒に使えません）", icon="INFO")


class MATERIAL_PT_blendrt_ori(BlendrtPanel, bpy.types.Panel):
    bl_label = "織物（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_ori", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_ori and not (b.use_igusa or b.use_ita or b.use_tsuchi or b.use_karakami or b.use_haku or b.use_raden or b.use_urushi or b.use_yu)
        layout.prop(b, "ori_recipe")
        col = layout.column(align=True)
        col.prop(b, "ori_coord")
        col.prop(b, "ori_dir")
        if b.ori_coord == "UV":
            col.prop(b, "ori_uv_scale")
        col = layout.column(align=True)
        for k in ("ori_weave", "ori_warp", "ori_weft", "ori_bend", "ori_round"):
            col.prop(b, k)
        col = layout.column(align=True)
        col.prop(b, "ori_lustre")
        col.prop(b, "ori_spread")
        col = layout.column(align=True)
        col.prop(b, "ori_weft_same")
        if not b.ori_weft_same:
            col.prop(b, "ori_weft_color")
        col = layout.column(align=True)
        col.prop(b, "ori_thread")
        if b.ori_thread != "NONE":
            if b.ori_thread == "IRO":
                col.prop(b, "ori_color")
            for k in ("ori_pattern", "ori_size", "ori_line"):
                col.prop(b, k)
            if b.ori_thread in {"KIN", "GIN"}:
                col.prop(b, "ori_foil_spread")
                col.prop(b, "ori_foil_twist")
        col = layout.column(align=True)
        for k in ("ori_yure", "ori_hata", "ori_fushi"):
            col.prop(b, k)
        layout.label(text="不透明な面だけに効きます（い草・唐紙・板・土壁・箔・螺鈿・漆・釉薬とは一緒に使えません）", icon="INFO")


class MATERIAL_PT_blendrt_nure(BlendrtPanel, bpy.types.Panel):
    bl_label = "濡れ（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_nure", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_nure and not (b.use_ita or b.use_tsuchi or b.use_karakami or b.use_haku or b.use_raden or b.use_urushi or b.use_yu or b.use_ori)
        col = layout.column(align=True)
        col.prop(b, "nure_amount")
        sub = col.column(align=True)
        sub.active = b.nure_amount < 1.0
        sub.prop(b, "nure_patch")
        col = layout.column(align=True)
        col.prop(b, "nure_soak")
        col.prop(b, "nure_smooth")
        col.prop(b, "nure_rough")
        col = layout.column(align=True)
        col.prop(b, "nure_puddle")
        sub = col.column(align=True)
        sub.active = b.nure_puddle < 1.0
        sub.prop(b, "nure_puddle_size")
        layout.label(text="不透明な面だけに効きます（唐紙・板・土壁・箔・螺鈿・漆・釉薬・織物とは一緒に使えません）", icon="INFO")


class MATERIAL_PT_blendrt_yuki(BlendrtPanel, bpy.types.Panel):
    bl_label = "雪（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_yuki", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_yuki
        layout.prop(b, "yuki_recipe")
        col = layout.column(align=True)
        col.prop(b, "yuki_mode")
        if b.yuki_mode == "UP":
            col.prop(b, "yuki_slope")
            col.prop(b, "yuki_mura")
            sub = col.column(align=True)
            sub.active = b.yuki_mura > 0.0
            sub.prop(b, "yuki_mura_size")
        col = layout.column(align=True)
        col.prop(b, "yuki_depth")
        col.prop(b, "yuki_density")
        col.prop(b, "yuki_grain")
        col.prop(b, "yuki_soot")
        col.prop(b, "yuki_soot_map")
        col = layout.column(align=True)
        col.prop(b, "yuki_rough")
        col.prop(b, "yuki_glint")


class OBJECT_OT_blendrt_yuki(bpy.types.Operator):
    """選んだ物の、空から見える上向きの面に、雪の形を作る。軒の下や物のかげには少ししか積もらない"""

    bl_idname = "object.blendrt_yuki"
    bl_label = "雪を積もらせる（Utsuroi）"
    bl_options = {"REGISTER", "UNDO"}

    depth: FloatProperty(name="厚さ", description="平らな所の雪の厚さ", subtype="DISTANCE", default=0.1, min=0.001, soft_max=1.0)
    res: FloatProperty(name="升の大きさ", description="雪の形の細かさ。細い枝には、枝の太さの 3 分の 1 くらいにする", subtype="DISTANCE", default=0.02, min=0.0005, soft_max=0.2, precision=4)
    slope: FloatProperty(name="積もる傾き", description="これより急な面には積もらない", subtype="ANGLE", default=math.radians(55.0), min=math.radians(5.0), max=math.radians(85.0))
    wind: FloatProperty(name="吹きこみ", description="雪の降る向きの、真上からのばらつき。大きいほど軒の下にも積もる", subtype="ANGLE", default=math.radians(20.0), min=0.0, max=math.radians(60.0))
    mura: FloatProperty(name="厚さのむら", default=0.15, min=0.0, max=1.0)
    seed: IntProperty(name="乱数の種", default=0, min=0)

    @classmethod
    def poll(cls, context):
        return context.mode == "OBJECT" and any(o.type in {"MESH", "CURVE", "SURFACE", "FONT"} for o in context.selected_objects)

    def execute(self, context):
        kinds = {"MESH", "CURVE", "SURFACE", "FONT"}
        obs = [o for o in context.selected_objects if o.type in kinds and "blendrt_yuki" not in o]
        others = [o for o in context.visible_objects if o.type in kinds and "blendrt_yuki" not in o and o not in obs and not o.hide_render]
        if not obs:
            self.report({"WARNING"}, "雪を積もらせる物を選んでください")
            return {"CANCELLED"}
        mat = next((m for m in bpy.data.materials if m.get("blendrt_yuki")), None)
        if mat is None:
            mat = yuki.yuki_material("Yuki")
            mat["blendrt_yuki"] = True
        try:
            o = yuki.tsumoru(obs, others, self.depth, self.res, math.degrees(self.slope), math.degrees(self.wind), mura=self.mura, seed=self.seed, material=mat, collection=context.collection)
        except ValueError as e:
            self.report({"ERROR"}, str(e))
            return {"CANCELLED"}
        if o is None:
            self.report({"WARNING"}, "雪の積もる、上を向いた面がありません")
            return {"CANCELLED"}
        o["blendrt_yuki"] = True
        self.report({"INFO"}, f"雪を積もらせました（{len(o.data.polygons)} 面）")
        return {"FINISHED"}


def _yuki_menu(self, context):
    if context.engine == ENGINE_ID:
        self.layout.separator()
        self.layout.operator("object.blendrt_yuki", icon="FREEZE")
        self.layout.operator("object.blendrt_ochiba", icon="OUTLINER_OB_POINTCLOUD")


class MATERIAL_PT_blendrt_ha(BlendrtPanel, bpy.types.Panel):
    bl_label = "葉（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_ha", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_ha
        layout.prop(b, "ha_recipe")
        col = layout.column(align=True)
        col.prop(b, "ha_turn", slider=True)
        col.prop(b, "ha_brown", slider=True)
        col = layout.column(align=True)
        col.prop(b, "ha_chl")
        col.prop(b, "ha_car")
        col.prop(b, "ha_ant")
        col.prop(b, "ha_layers")
        col = layout.column(align=True)
        col.prop(b, "ha_mura")
        sub = col.column(align=True)
        sub.active = b.ha_mura > 0.0
        sub.prop(b, "ha_mura_size")
        col = layout.column(align=True)
        col.prop(b, "ha_kind")
        col.prop(b, "ha_inner")
        col.prop(b, "ha_size")
        layout.label(text="葉脈と葉ごとの違いには、「もみじの木」「落ち葉を散らす」で作った葉の UV が要ります", icon="INFO")


HA_KINDS = [("MOMIJI", "もみじ", ""), ("ICHOU", "いちょう", ""), ("SAKURA", "桜・けやき", "")]
CHIRU_KINDS = HA_KINDS + [("HANA", "桜の花びら", "")]       # 落ち葉を散らすボタンの「葉」（段階 55: 花びらも）


class MATERIAL_PT_blendrt_hana(BlendrtPanel, bpy.types.Panel):
    bl_label = "花びら（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_hana", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.material.blendrt
        layout.active = b.use_hana and not b.use_ha
        layout.prop(b, "hana_recipe")
        col = layout.column(align=True)
        col.prop(b, "hana_hiraki", slider=True)
        col.prop(b, "hana_brown", slider=True)
        col = layout.column(align=True)
        row = layout.row()
        row.prop(b, "use_ajisai")
        sub = row.row()
        sub.active = b.use_ajisai
        sub.prop(b, "hana_al", slider=True)
        col = layout.column(align=True)
        if b.use_ajisai:
            col.prop(b, "hana_ant", text="デルフィニジン (µg/cm²)")
        else:
            col.prop(b, "hana_ant")
        col.prop(b, "hana_ura", slider=True)
        col.prop(b, "hana_moto")
        col = layout.column(align=True)
        col.prop(b, "hana_thick")
        col.prop(b, "hana_scatter")
        col = layout.column(align=True)
        col.prop(b, "hana_mura")
        sub = col.column(align=True)
        sub.active = b.hana_mura > 0.0
        sub.prop(b, "hana_mura_size")
        col = layout.column(align=True)
        col.prop(b, "hana_inner")
        col.prop(b, "hana_size")
        if b.use_ha:
            layout.label(text="葉の設定が入っているので、葉として描きます", icon="ERROR")
        layout.label(text="付け根の濃さと脈には、「桜の木」「落ち葉を散らす」で作った花びらの UV が要ります", icon="INFO")


def _hana_material(name, recipe, size=0.016):
    """ボタンで作る花びらのマテリアル（同じ見本のものがあれば使い回す）"""
    m = next((m for m in bpy.data.materials if m.get("blendrt_hana") == recipe), None)
    if m is None:
        m = ha.hana_material(name)
        m["blendrt_hana"] = recipe
        m.blendrt.use_hana = True
        if recipe in HANA_RECIPE or recipe in AJISAI_RECIPE:
            m.blendrt.hana_recipe = recipe
        m.blendrt.hana_size = size
    return m


class MATERIAL_PT_blendrt_hotaru(BlendrtPanel, bpy.types.Panel):
    bl_label = "蛍の光（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.material.blendrt, "use_hotaru", text="")

    def draw(self, context):
        layout = self.layout
        layout.label(text="発光のスペクトルを、ゲンジボタルの光にします", icon="INFO")
        layout.label(text="明るさは、発光の色と強さの輝度で決まります（1 = 683 cd/m²）")
        layout.label(text="「蛍を飛ばす」で作ると、光子の数から強さを入れます")


def _plain_material(key, name, color, rough):
    m = next((m for m in bpy.data.materials if m.get("blendrt_sakura") == key), None)
    if m is None:
        m = bpy.data.materials.new(name)
        if m.node_tree is None:
            m.use_nodes = True
        b = next(n for n in m.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
        b.inputs["Base Color"].default_value = (*color, 1)
        b.inputs["Roughness"].default_value = rough
        m.diffuse_color = (*color, 1)
        m["blendrt_sakura"] = key
    return m


def _chiru_kind(self, context):
    self.size = 0.016 if self.kind == "HANA" else 0.055
    self.dry = 0.25 if self.kind == "HANA" else 0.6


def _ha_material(name, kind, recipe, size):
    """ボタンで作る葉のマテリアル（同じ種類のものがあれば使い回す）"""
    key = f"{recipe}-{kind}"
    m = next((m for m in bpy.data.materials if m.get("blendrt_ha") == key), None)
    if m is None:
        m = ha.ha_material(name)
        m["blendrt_ha"] = key
        m.blendrt.ha_recipe = recipe
        m.blendrt.ha_kind = kind
        if kind == "ICHOU":
            m.blendrt.ha_ant = 0.0
        elif kind == "SAKURA":
            m.blendrt.ha_ant = 10.0
        m.blendrt.ha_size = size
    return m


class OBJECT_OT_blendrt_ochiba(bpy.types.Operator):
    """選んだ物の、空から見える上向きの面に、落ち葉を 1 枚ずつ散らす。軒の下や物のかげには少ししか落ちない"""

    bl_idname = "object.blendrt_ochiba"
    bl_label = "落ち葉を散らす（Utsuroi）"
    bl_options = {"REGISTER", "UNDO"}

    kind: EnumProperty(name="葉", description="桜の花びらにすると、長さと縮れを花びらの値にする", items=CHIRU_KINDS, default="MOMIJI", update=_chiru_kind)
    density: FloatProperty(name="枚数 (枚/m²)", description="平らで開けた所の、1 m² あたりの枚数", default=150.0, min=0.1, soft_max=1500.0, precision=0, step=1000)
    size: FloatProperty(name="葉の長さ", subtype="DISTANCE", default=0.055, min=0.002, soft_max=0.3, precision=3)
    under: BoolProperty(name="木の下に集める", description="「もみじの木」「桜の木」で作った木の下ほど多くする", default=False)
    dry: FloatProperty(name="縮れ", description="乾いて縮れる強さ。0 で平ら", subtype="FACTOR", default=0.6, min=0.0, max=1.5)
    mura: FloatProperty(name="吹き寄せ", description="多い所と少ない所の差", subtype="FACTOR", default=0.6, min=0.0, max=1.0)
    mura_size: FloatProperty(name="吹き寄せの大きさ", subtype="DISTANCE", default=0.8, min=0.01, soft_max=5.0)
    slope: FloatProperty(name="残る傾き", description="これより急な面には残らない", subtype="ANGLE", default=math.radians(50.0), min=math.radians(5.0), max=math.radians(85.0))
    wind: FloatProperty(name="吹きこみ", description="落ちてくる向きの、真上からのばらつき。大きいほど軒の下にも入る", subtype="ANGLE", default=math.radians(25.0), min=0.0, max=math.radians(75.0))
    detail: IntProperty(name="葉の細かさ", description="0 = 遠くの葉、1 = ふつう、2 = 近くの葉（縁のぎざぎざ）", default=1, min=0, max=2)
    seed: IntProperty(name="乱数の種", default=0, min=0)

    @classmethod
    def poll(cls, context):
        return context.mode == "OBJECT" and any(o.type in {"MESH", "CURVE", "SURFACE", "FONT"} for o in context.selected_objects)

    def execute(self, context):
        kinds = {"MESH", "CURVE", "SURFACE", "FONT"}
        obs = [o for o in context.selected_objects if o.type in kinds and not ha.is_leafy(o)]
        others = [o for o in context.visible_objects if o.type in kinds and o not in obs and not o.hide_render and not ha.is_leafy(o)]
        if not obs:
            self.report({"WARNING"}, "落ち葉を散らす物を選んでください")
            return {"CANCELLED"}
        trees = [o for o in context.visible_objects if "blendrt_ki" in o]
        k = [i for i, *_ in CHIRU_KINDS].index(self.kind)
        mat = _hana_material("Chiru", "CHIRU", self.size) if self.kind == "HANA" else _ha_material("Ochiba", self.kind, "OCHIBA", self.size)
        try:
            o = ha.chirasu(obs, others, self.density, self.size, k, self.detail, math.degrees(self.slope), math.degrees(self.wind), self.mura, self.mura_size, self.dry, seed=self.seed,
                           material=mat, collection=context.collection, weight=ha.under_trees(trees) if self.under and trees else None)
        except ValueError as e:
            self.report({"ERROR"}, str(e))
            return {"CANCELLED"}
        if o is None:
            self.report({"WARNING"}, "落ち葉の載る、上を向いた面がありません")
            return {"CANCELLED"}
        self.report({"INFO"}, f"落ち葉を散らしました（{o['blendrt_leaves']} 枚）")
        return {"FINISHED"}


class OBJECT_OT_blendrt_momiji(bpy.types.Operator):
    """3D カーソルの所に、色づいた葉の付いた木を作る"""

    bl_idname = "object.blendrt_momiji"
    bl_label = "もみじの木（Utsuroi）"
    bl_options = {"REGISTER", "UNDO"}

    kind: EnumProperty(name="葉", items=HA_KINDS, default="MOMIJI")
    recipe: EnumProperty(name="色", items=[("MOMIJI", "赤", ""), ("IROZUKI", "色づき始め", ""), ("DAIDAI", "黄と橙", ""), ("AO", "緑", "")], default="MOMIJI")
    height: FloatProperty(name="高さ", description="おおよその高さ", subtype="DISTANCE", default=3.2, min=0.3, soft_max=10.0)
    spread: FloatProperty(name="枝の広がり", default=1.0, min=0.2, max=2.0)
    density: FloatProperty(name="葉の多さ", default=1.0, min=0.05, max=4.0)
    size: FloatProperty(name="葉の長さ", subtype="DISTANCE", default=0.055, min=0.002, soft_max=0.3, precision=3)
    detail: IntProperty(name="葉の細かさ", description="0 = 遠くの葉、1 = ふつう、2 = 近くの葉（縁のぎざぎざ）", default=1, min=0, max=2)
    seed: IntProperty(name="乱数の種", default=0, min=0)

    @classmethod
    def poll(cls, context):
        return context.mode == "OBJECT"

    def execute(self, context):
        bark = next((m for m in bpy.data.materials if m.get("blendrt_miki")), None)
        if bark is None:
            bark = bpy.data.materials.new("Miki")
            if bark.node_tree is None:
                bark.use_nodes = True
            b = next(n for n in bark.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
            b.inputs["Base Color"].default_value = (0.10, 0.075, 0.055, 1)
            b.inputs["Roughness"].default_value = 0.85
            bark.diffuse_color = (0.10, 0.075, 0.055, 1)
            bark["blendrt_miki"] = True
        k = [i for i, *_ in HA_KINDS].index(self.kind)
        col = bpy.data.collections.new("Momiji")
        context.collection.children.link(col)
        o = ha.momiji_ki("Momiji", self.height, self.spread, self.size, k, self.detail, self.seed, _ha_material("Ha", self.kind, self.recipe, self.size), bark, self.density, collection=col)
        o.location = context.scene.cursor.location
        for q in context.selected_objects:
            q.select_set(False)
        o.select_set(True)
        context.view_layer.objects.active = o
        self.report({"INFO"}, f"木を作りました（葉 {o['blendrt_leaves']} 枚）")
        return {"FINISHED"}


class OBJECT_OT_blendrt_sakura(bpy.types.Operator):
    """3D カーソルの所に、花の付いた桜の木（ソメイヨシノ）を作る"""

    bl_idname = "object.blendrt_sakura"
    bl_label = "桜の木（Utsuroi）"
    bl_options = {"REGISTER", "UNDO"}

    recipe: EnumProperty(name="咲き具合", items=[("MANKAI", "満開", ""), ("SAKIHAJIME", "咲き始め", ""), ("CHIRIGIWA", "散りぎわ", ""), ("YAMAZAKURA", "山桜", ""), ("KOI", "濃い紅", "")],
                         default="MANKAI")
    height: FloatProperty(name="高さ", description="おおよその高さ", subtype="DISTANCE", default=4.5, min=0.3, soft_max=12.0)
    spread: FloatProperty(name="枝の広がり", default=1.6, min=0.2, max=2.5)
    density: FloatProperty(name="花の多さ", default=1.0, min=0.05, max=4.0)
    size: FloatProperty(name="花びらの長さ", subtype="DISTANCE", default=0.016, min=0.002, soft_max=0.05, precision=4)
    detail: IntProperty(name="花の細かさ", description="0 = 遠くの木（雄しべを減らす）、1 = ふつう、2 = 近くの木", default=1, min=0, max=2)
    seed: IntProperty(name="乱数の種", default=0, min=0)

    @classmethod
    def poll(cls, context):
        return context.mode == "OBJECT"

    def execute(self, context):
        hana = _hana_material("Hanabira", self.recipe, self.size)
        ki = _plain_material("ki", "SakuraKi", (0.070, 0.058, 0.054), 0.75)
        gaku = _plain_material("gaku", "Gaku", (0.20, 0.045, 0.035), 0.5)
        yaku = _plain_material("yaku", "Yaku", (0.60, 0.40, 0.09), 0.6)
        shibe = _hana_material("Shibe", "SHIBE", self.size * 0.55)
        shibe.blendrt.hana_ant, shibe.blendrt.hana_ura, shibe.blendrt.hana_moto, shibe.blendrt.hana_inner, shibe.blendrt.hana_thick = 1.2, 1.0, 0.0, 0.0, 0.08
        col = bpy.data.collections.new("Sakura")
        context.collection.children.link(col)
        o = ha.sakura_ki("Sakura", self.height, self.spread, self.size, self.detail, self.seed, hana, ki, gaku, shibe, yaku, self.density, collection=col,
                         open_=0.75 if self.recipe == "SAKIHAJIME" else 1.0)
        o.location = context.scene.cursor.location
        for q in context.selected_objects:
            q.select_set(False)
        o.select_set(True)
        context.view_layer.objects.active = o
        self.report({"INFO"}, f"桜の木を作りました（花びら {o['blendrt_leaves']} 枚）")
        return {"FINISHED"}


class OBJECT_OT_blendrt_ajisai(bpy.types.Operator):
    """3D カーソルの所に、花の咲いた紫陽花の株を作る"""

    bl_idname = "object.blendrt_ajisai"
    bl_label = "紫陽花（Utsuroi）"
    bl_options = {"REGISTER", "UNDO"}

    saki: EnumProperty(name="咲き方", items=[("TEMARI", "手毬咲き", "装飾花だけの、球の形の花房"), ("GAKU", "額咲き", "真ん中に小さな両性花が集まり、まわりを装飾花が囲む")], default="TEMARI")
    iro: EnumProperty(name="色", items=[("AJISAI_AO", "青", ""), ("AJISAI_MURASAKI", "紫", ""), ("AJISAI_BENI", "赤", ""), ("AJISAI_SHIRO", "白", "")], default="AJISAI_AO")
    height: FloatProperty(name="高さ", subtype="DISTANCE", default=1.2, min=0.2, soft_max=3.0)
    width: FloatProperty(name="幅", subtype="DISTANCE", default=1.4, min=0.2, soft_max=4.0)
    stems: IntProperty(name="花房の数", default=16, min=1, max=200)
    density: FloatProperty(name="花の多さ", description="花房 1 つの装飾花の数（1 = 手毬咲きで 120 輪）", default=1.0, min=0.1, max=3.0)
    size: FloatProperty(name="萼の長さ", subtype="DISTANCE", default=0.016, min=0.002, soft_max=0.05, precision=4)
    detail: IntProperty(name="細かさ", description="0 = 遠くの株、1 = ふつう、2 = 近くの株", default=1, min=0, max=2)
    seed: IntProperty(name="乱数の種", default=0, min=0)

    @classmethod
    def poll(cls, context):
        return context.mode == "OBJECT"

    def execute(self, context):
        gaku = _hana_material("Ajisai", self.iro, self.size)
        kasen = _hana_material("AjisaiKasen", self.iro + "_KASEN", self.size * 0.3)
        if not kasen.get("blendrt_kasen"):
            v = AJISAI_RECIPE[self.iro]
            kasen.blendrt.use_ajisai = True
            kasen.blendrt.hana_ant, kasen.blendrt.hana_al, kasen.blendrt.hana_ura, kasen.blendrt.hana_thick = 1.5 * v[0], v[1], 1.0, 0.3
            kasen.blendrt.hana_hiraki, kasen.blendrt.hana_moto, kasen.blendrt.hana_inner = 0.55, 0.0, 0.0
            kasen["blendrt_kasen"] = True
        leaf = next((m for m in bpy.data.materials if m.get("blendrt_ha") == "AJISAI"), None)
        if leaf is None:
            leaf = ha.ha_material("AjisaiHa")
            leaf["blendrt_ha"] = "AJISAI"
            leaf.blendrt.ha_recipe = "AO"
            leaf.blendrt.ha_kind = "SAKURA"
            leaf.blendrt.ha_ant, leaf.blendrt.ha_layers, leaf.blendrt.ha_size = 1.0, 1.8, 0.13
        kuki = _plain_material("kuki", "AjisaiKuki", (0.13, 0.17, 0.07), 0.6)
        col = bpy.data.collections.new("Ajisai")
        context.collection.children.link(col)
        o = ha.ajisai_kabu("Ajisai", self.height, self.width, ha.TEMARI if self.saki == "TEMARI" else ha.GAKU, self.stems, self.size, 0.16, self.detail, self.seed,
                           gaku, leaf, kuki, kasen, kasen, self.density, collection=col)
        o.location = context.scene.cursor.location
        for q in context.selected_objects:
            q.select_set(False)
        o.select_set(True)
        context.view_layer.objects.active = o
        self.report({"INFO"}, f"紫陽花を作りました（萼 {o['blendrt_leaves']} 枚）")
        return {"FINISHED"}


HOTARU_KATA = [("2", "西日本（2 秒）", ""), ("3", "境の地域（3 秒）", ""), ("4", "東日本（4 秒）", ""), ("1", "五島列島（1 秒）", "")]


class MATERIAL_PT_blendrt_hanabi(BlendrtPanel, bpy.types.Panel):
    bl_label = "花火の色（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw(self, context):
        layout = self.layout
        layout.prop(context.material.blendrt, "hanabi_iro")
        layout.label(text="発光のスペクトルを、炎色反応の線と帯の光にします", icon="INFO")
        layout.label(text="明るさは、発光の色と強さの輝度で決まります（1 = 683 cd/m²）")


class MATERIAL_PT_blendrt_akari(BlendrtPanel, bpy.types.Panel):
    bl_label = "灯の種類（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw(self, context):
        layout = self.layout
        layout.prop(context.material.blendrt, "akari")
        layout.label(text="発光のスペクトルを、街灯や部屋の灯の線と帯の光にします", icon="INFO")
        layout.label(text="明るさは、発光の色と強さの輝度で決まります（1 = 683 cd/m²）")


class OBJECT_OT_blendrt_hotaru(bpy.types.Operator):
    """選んだ物の上の空中に、光るゲンジボタルを置く。明るさは 1 回の明滅の光子の数から決め、長い露光では飛んだ軌跡にする"""

    bl_idname = "object.blendrt_hotaru"
    bl_label = "蛍を飛ばす（Utsuroi）"
    bl_options = {"REGISTER", "UNDO"}

    count: IntProperty(name="蛍の数", description="消えている蛍も数える", default=40, min=1, max=100000)
    low: FloatProperty(name="低い所", subtype="DISTANCE", default=0.2, min=0.0, soft_max=5.0)
    high: FloatProperty(name="高い所", subtype="DISTANCE", default=2.0, min=0.0, soft_max=10.0)
    photons: FloatProperty(name="光子の数 (×10¹⁰)", description="1 回の明滅で出る光子の数。1〜10 という見積もり（Silver 2026）", default=3.0, min=0.01, soft_max=100.0)
    kata: EnumProperty(name="明滅の間隔", items=HOTARU_KATA, default="2")
    on: FloatProperty(name="光っている割合", description="1 周期のうち、光っている時間の割合（見積もり）", subtype="FACTOR", default=0.5, min=0.05, max=1.0)
    exposure: FloatProperty(name="露光時間 (秒)", description="0 で一瞬。長くすると、飛んだ軌跡を写す", default=0.0, min=0.0, soft_max=30.0)
    speed: FloatProperty(name="飛ぶ速さ (m/s)", default=0.3, min=0.01, soft_max=2.0)
    seed: IntProperty(name="乱数の種", default=0, min=0)

    @classmethod
    def poll(cls, context):
        return context.mode == "OBJECT" and context.object is not None and context.object.type == "MESH"

    def execute(self, context):
        import random

        ob = context.object
        dg = context.evaluated_depsgraph_get()
        me = ob.evaluated_get(dg).to_mesh()
        me.calc_loop_triangles()
        mw = ob.matrix_world
        tris = [[mw @ me.vertices[i].co for i in t.vertices] for t in me.loop_triangles]
        area = [((b - a).cross(c - a)).length * 0.5 for a, b, c in tris]
        ob.evaluated_get(dg).to_mesh_clear()
        if not tris or sum(area) <= 0:
            self.report({"WARNING"}, "面がありません")
            return {"CANCELLED"}
        rng = random.Random(self.seed)
        pts = []
        for t in rng.choices(tris, weights=area, k=self.count):
            u, w = rng.random(), rng.random()
            if u + w > 1:
                u, w = 1 - u, 1 - w
            p = t[0] + (t[1] - t[0]) * u + (t[2] - t[0]) * w
            p.z += self.low + (max(self.high, self.low) - self.low) * rng.random() ** 1.5      # 低い所に多い
            pts.append(p)
        period = float(self.kata)
        col = bpy.data.collections.new("Hotaru")
        context.collection.children.link(col)
        o = hotaru.hotaru_tobasu("Hotaru", pts, self.photons * 1e10, period, self.on * period, self.exposure, self.speed, self.seed, col)
        if o is None:
            self.report({"WARNING"}, "光っている蛍がいませんでした")
            return {"CANCELLED"}
        self.report({"INFO"}, f"蛍を {self.count} 匹置きました（明滅の山の輝度 {o['blendrt_hotaru_cd_m2']:.3g} cd/m²）")
        return {"FINISHED"}


class OBJECT_PT_blendrt_hotaru(BlendrtPanel, bpy.types.Panel):
    bl_label = "蛍（Utsuroi）"
    bl_context = "object"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.object is not None and context.object.type == "MESH" and super().poll(context)

    def draw(self, context):
        self.layout.operator("object.blendrt_hotaru", icon="LIGHT_POINT")
        self.layout.label(text="選んだ物の上の空中に、光る蛍を置きます", icon="INFO")


HANABI_IRO = [("aka", "赤（ストロンチウム）", ""), ("midori", "緑（バリウム）", ""), ("ao", "青（銅）", ""), ("ki", "黄（ナトリウム）", ""),
              ("daidai", "橙（カルシウム）", ""), ("murasaki", "紫（ストロンチウムと銅）", "")]
HANABI_IRO2 = [("NASHI", "なし", "")] + HANABI_IRO


class OBJECT_OT_blendrt_hanabi(bpy.types.Operator):
    """3D カーソルの所（筒の口）から打ち上げる、割物の花火の光源を置く（段階 68）。玉は空気の中を昇って頂点で開き、星は飛びながら
    炎色反応の光で燃える。どこが光るかは、レンダラーが描く時刻とシャッターから求める。長い露光では飛んだ道を写す"""

    bl_idname = "object.blendrt_hanabi"
    bl_label = "花火（Utsuroi）"
    bl_options = {"REGISTER", "UNDO"}

    gou: IntProperty(name="号数", description="玉の大きさ（3 号 = 直径 9 cm）。開いた直径は 3 号 60 m・5 号 170 m・10 号 320 m", default=5, min=2, max=10)
    kata: EnumProperty(name="型", items=[("kiku", "菊（尾を引く）", ""), ("botan", "牡丹（尾なし）", "")], default="kiku")
    iro: EnumProperty(name="親星の色", items=HANABI_IRO, default="aka")
    iro2: EnumProperty(name="変わる色", description="燃える途中で変わる色（変化）", items=HANABI_IRO2, default="NASHI")
    shin: EnumProperty(name="芯の色", description="内側に小さく開く芯", items=HANABI_IRO2, default="NASHI")
    t0: FloatProperty(name="露光の始まり (秒)", description="開いてから、露光を始めるまで（負なら、開く前の昇る玉も写る）。今のフレームが露光の真ん中になるように打ち上げる",
                      default=0.0, soft_min=-10.0, soft_max=5.0)
    exposure: FloatProperty(name="露光時間 (秒)", description="0 で 1 フレームの半分。長くすると、星の飛んだ道を写す", default=2.0, min=0.0, soft_max=10.0)
    kyokudo: EnumProperty(name="昇り曲導", description="玉が昇るときに引く尾", items=[("NASHI", "なし", ""), ("gin", "銀", ""), ("kin", "金", "")], default="NASHI")
    cd_s_per_g: FloatProperty(name="光の量 (cd·s/g)", description="星 1 グラムが出す光の量（見積もり。マグネシウムを多く入れた信号弾は 3,000〜4,300）", default=1000.0, min=1.0, soft_max=5000.0)
    seed: IntProperty(name="乱数の種", default=0, min=0)

    @classmethod
    def poll(cls, context):
        return context.mode == "OBJECT"

    def execute(self, context):
        iro = (self.iro,) if self.iro2 == "NASHI" else (self.iro, self.iro2)
        shin = () if self.shin == "NASHI" else (self.shin,)
        sc = context.scene
        now = sc.frame_current / sc.render.fps
        exp = self.exposure if self.exposure > 0.0 else 0.5 / sc.render.fps
        v0, t_rise = hanabi.shell_rise(self.gou)
        o = hanabi.hanabi_light("Hanabi", tuple(sc.cursor.location), self.gou, self.kata, iro, shin, launch=now - t_rise - self.t0 - 0.5 * exp,
                                exposure=self.exposure, kyokudo=None if self.kyokudo == "NASHI" else self.kyokudo, cd_s_per_g=self.cd_s_per_g,
                                seed=self.seed, collection=context.collection)
        self.report({"INFO"}, f"花火の光源を置きました（打ち出し {v0:.0f} m/s、{t_rise:.1f} 秒で開きます）")
        return {"FINISHED"}


def _ki_menu(self, context):
    if context.engine == ENGINE_ID:
        self.layout.operator("object.blendrt_momiji", icon="OUTLINER_OB_POINTCLOUD")
        self.layout.operator("object.blendrt_sakura", icon="OUTLINER_OB_POINTCLOUD")
        self.layout.operator("object.blendrt_ajisai", icon="OUTLINER_OB_POINTCLOUD")
        self.layout.operator("object.blendrt_hanabi", icon="LIGHT_SUN")


class OBJECT_PT_blendrt_ha(BlendrtPanel, bpy.types.Panel):
    bl_label = "落ち葉（Utsuroi）"
    bl_context = "object"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.object is not None and context.object.type in {"MESH", "CURVE", "SURFACE", "FONT"} and super().poll(context)

    def draw(self, context):
        self.layout.operator("object.blendrt_ochiba", icon="OUTLINER_OB_POINTCLOUD")
        self.layout.label(text="選んだ物の上に、葉か桜の花びらを 1 枚ずつ散らします", icon="INFO")


class OBJECT_PT_blendrt_yuki(BlendrtPanel, bpy.types.Panel):
    bl_label = "雪（Utsuroi）"
    bl_context = "object"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.object is not None and context.object.type in {"MESH", "CURVE", "SURFACE", "FONT"} and super().poll(context)

    def draw(self, context):
        self.layout.operator("object.blendrt_yuki", icon="FREEZE")
        self.layout.label(text="選んだ物の上に、雪の形を作ります", icon="INFO")


class MATERIAL_PT_blendrt_spectral(BlendrtPanel, bpy.types.Panel):
    bl_label = "スペクトル（Utsuroi）"
    bl_context = "material"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        mat = context.material
        return mat is not None and not mat.grease_pencil and super().poll(context)

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.prop(context.material.blendrt, "spec_shape")
        if not context.scene.blendrt.use_spectral:
            layout.label(text="レンダー設定の「スペクトル」を入れたときだけ効きます", icon="INFO")


class WORLD_PT_blendrt_volume(BlendrtPanel, bpy.types.Panel):
    bl_label = "ボリューム"
    bl_context = "world"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.world is not None and super().poll(context)

    def draw(self, context):
        self.layout.use_property_split = True
        draw_node_view(self.layout, context.world, "ShaderNodeOutputWorld", "Volume")


class WORLD_PT_blendrt_surface(BlendrtPanel, bpy.types.Panel):
    bl_label = "サーフェス"
    bl_context = "world"

    @classmethod
    def poll(cls, context):
        return context.world is not None and super().poll(context)

    def draw(self, context):
        self.layout.use_property_split = True
        draw_node_view(self.layout, context.world, "ShaderNodeOutputWorld", "Surface")


def draw_place(layout, b, hour=True):
    """月夜と薄明、一日を一度に描くときに使う、日時と場所"""
    sub = layout.column(align=True)
    sub.prop(b, "year")
    sub.prop(b, "month")
    sub.prop(b, "day")
    if hour:
        sub.prop(b, "hour")
    sub.prop(b, "utc_offset")
    sub = layout.column(align=True)
    sub.prop(b, "latitude")
    sub.prop(b, "longitude")
    layout.prop(b, "north")


class WORLD_PT_blendrt_twilight(BlendrtPanel, bpy.types.Panel):
    bl_label = "薄明（Utsuroi）"
    bl_context = "world"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.world is not None and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.world.blendrt, "use_twilight", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        b = context.world.blendrt
        layout.active = b.use_twilight
        layout.prop(b, "volcanic")
        if b.use_moon:
            layout.label(text="日時と場所は「月夜」の設定を使います", icon="INFO")
            if not b.moon_auto:
                layout.label(text="「日時から求める」を切ると、太陽の空は入りません", icon="ERROR")
        else:
            layout.prop(b, "moon_auto")
            if b.moon_auto:
                draw_place(layout, b)
            else:
                layout.label(text="Sky Texture の太陽の向きを使います", icon="INFO")


class WORLD_PT_blendrt_night(BlendrtPanel, bpy.types.Panel):
    bl_label = "月夜（Utsuroi）"
    bl_context = "world"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.world is not None and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.world.blendrt, "use_moon", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        b = context.world.blendrt
        layout.active = b.use_moon
        nt = context.world.node_tree
        sky = [n for n in nt.nodes if n.bl_idname == "ShaderNodeTexSky"] if nt else []
        if not any(n.sky_type in {"SINGLE_SCATTERING", "MULTIPLE_SCATTERING"} for n in sky):
            layout.label(text="Sky Texture をつなぐと使えます", icon="INFO")
        col = layout.column()
        col.prop(b, "moon_auto")
        if not b.moon_auto:
            col.prop(b, "moon_age")
        draw_place(layout, b)
        col = layout.column()
        col.prop(b, "stars")
        col.prop(b, "glow")
        col.prop(b, "moon_size")
        col.prop(b, "moon_seen")


class RENDER_PT_blendrt_film(BlendrtPanel, bpy.types.Panel):
    bl_label = "フィルム"
    bl_context = "render"
    bl_options = {"DEFAULT_CLOSED"}

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        layout.prop(context.scene.render, "film_transparent", text="透過")


class RENDER_PT_blendrt_motion_blur(BlendrtPanel, bpy.types.Panel):
    bl_label = "モーションブラー"
    bl_context = "render"
    bl_options = {"DEFAULT_CLOSED"}

    def draw_header(self, context):
        self.layout.prop(context.scene.render, "use_motion_blur", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        r = context.scene.render
        layout.active = r.use_motion_blur
        col = layout.column()
        col.prop(r, "motion_blur_position", text="フレームの位置")
        col.prop(r, "motion_blur_shutter", text="シャッター（コマ）")
        layout.label(text="シャッターの開き方")
        layout.template_curve_mapping(r, "motion_blur_shutter_curve")
        layout.label(text="F12 の絵だけ。物ごとの設定はオブジェクトのタブに", icon="INFO")


class RENDER_PT_blendrt_light_fx(BlendrtPanel, bpy.types.Panel):
    bl_label = "Utsuroi の光"
    bl_context = "render"

    def draw(self, context):
        self.layout.label(text="Utsuroi 独自の光の表現（Cycles にはない）", icon="LIGHT_SUN")


class BlendrtFxSubPanel(BlendrtPanel):
    bl_context = "render"
    bl_parent_id = "RENDER_PT_blendrt_light_fx"
    bl_options = {"DEFAULT_CLOSED"}
    toggle = None

    def draw_header(self, context):
        if self.toggle:
            self.layout.prop(context.scene.blendrt, self.toggle, text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        b = context.scene.blendrt
        if self.toggle:
            layout.active = getattr(b, self.toggle)
        self.draw_props(layout.column(), b)


class RENDER_PT_blendrt_fog(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "霧（光の筋）"
    toggle = "use_fog"

    def draw_props(self, col, b):
        col.prop(b, "fog_density")
        col.prop(b, "fog_color")
        col.prop(b, "fog_anisotropy")
        col.prop(b, "fog_radius")


class RENDER_PT_blendrt_bloom(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "ブルーム"
    toggle = "use_bloom"

    def draw_props(self, col, b):
        col.prop(b, "bloom_intensity")
        col.prop(b, "bloom_threshold")
        col.prop(b, "bloom_radius")


class RENDER_PT_blendrt_diffraction(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "絞りの回折"
    toggle = "use_diffraction"

    def draw_props(self, col, b):
        col.prop(b, "diffraction_intensity")
        cam = bpy.context.scene.camera
        if cam is not None and cam.type == "CAMERA":
            d = cam.data.dof
            blades = f"羽根 {d.aperture_blades} 枚" if d.aperture_blades >= 3 else "円"
            col.label(text=f"F{d.aperture_fstop:.1f}、{blades}（カメラの被写界深度の設定）")
        col.label(text="F12 のときだけかかります")


class RENDER_PT_blendrt_glare(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "光芒"
    toggle = "use_glare"

    def draw_props(self, col, b):
        col.prop(b, "glare_intensity")
        col.prop(b, "glare_streaks")
        col.prop(b, "glare_length")
        col.prop(b, "glare_rotation")
        col.label(text="しきい値はブルームと共通です", icon="INFO")
        col.prop(b, "bloom_threshold")


class RENDER_PT_blendrt_lens(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "レンズと分光"

    def draw_props(self, col, b):
        col.prop(b, "chromatic_aberration")
        col.prop(b, "vignette")
        col.prop(b, "cat_eye")
        col.prop(b, "use_lamp_bokeh")
        col.prop(b, "dispersion")


class RENDER_PT_blendrt_spectral(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "スペクトル"
    toggle = "use_spectral"

    def draw_props(self, col, b):
        col.label(text="ボリューム・霧・コースティクスの光子のある場面では RGB で描きます", icon="INFO")


class RENDER_OT_blendrt_film_view(bpy.types.Operator):
    bl_idname = "render.blendrt_film_view"
    bl_label = "色管理をフィルムに合わせる"
    bl_description = ("フィルムの調子や色補正に、色管理の分が重ならないようにする。ビュー変換を「標準」（Standard）、ルックをなしにし、"
                      "ホワイトバランスを切る。露出は変えない")
    bl_options = {"REGISTER", "UNDO"}

    def execute(self, context):
        v = context.scene.view_settings
        v.view_transform = "Standard"
        v.look = "None"
        if hasattr(v, "use_white_balance"):   # Blender 4.3 から
            v.use_white_balance = False
        return {"FINISHED"}


class RENDER_OT_blendrt_film_light(bpy.types.Operator):
    bl_idname = "render.blendrt_film_light"
    bl_label = "合わせる光を決める"
    bl_options = {"REGISTER", "UNDO"}

    kelvin: FloatProperty(name="合わせる光", default=6500.0, min=1000.0, max=20000.0, options={"SKIP_SAVE"})

    @classmethod
    def description(cls, context, properties):
        if properties.kelvin > 5000.0:
            return "「合わせる光」を 6500 にする。太陽や空の光で照らした場面用。電球用の 5254 型でも、青くならずに写る"
        return "「合わせる光」を 3200 にする。電球の光で照らした場面用。5254 型では、これがフィルターなし"

    def execute(self, context):
        context.scene.blendrt.film_kelvin = self.kelvin
        return {"FINISHED"}


def sky_source(world):
    """空を照らしているもの（太陽か月）の向き。Sky Texture がなければ None（向きの決め方は sky.rs・night.rs と同じ）"""
    nt = world.node_tree if world else None
    n = next((n for n in nt.nodes if n.bl_idname == "ShaderNodeTexSky"), None) if nt else None
    if n is None:
        return None
    if n.sky_type in {"PREETHAM", "HOSEK_WILKIE"}:
        return Vector(n.sun_direction).normalized()
    b = world.blendrt
    if (b.use_moon or b.use_twilight) and b.moon_auto:
        sun, moon = (Vector(v) for v in core.sun_moon([b.year, b.month, b.day], b.hour, b.utc_offset, b.latitude, b.longitude, b.north))
        # 月夜と薄明の両方なら、日没からしばらくは沈んだ太陽の光のほうが明るい
        return sun if b.use_twilight and (not b.use_moon or sun.z > -0.15) else moon
    e, a = n.sun_elevation, n.sun_rotation
    return Vector((math.sin(a) * math.cos(e), math.cos(a) * math.cos(e), math.sin(e)))


def darkest_pl(context):
    """カメラに写る空がいちばん暗くなる PL フィルターの向き（ラジアン）と、空の明るさの目安（フィルターなしが 1）。空が写っていなければ None。
    空の偏りは、1 回散乱の向き（太陽と視線を含む面に垂直）と強さで見積もる"""
    scene = context.scene
    cam, sun = scene.camera, sky_source(scene.world)
    dg = context.evaluated_depsgraph_get()
    m = cam.evaluated_get(dg).matrix_world.normalized()
    f = cam.data.view_frame(scene=scene)   # 右上・右下・左下・左上
    o, right, up = m.translation, m.col[0].xyz, m.col[1].xyz
    ortho = cam.data.type == "ORTHO"
    clear, above = [], []
    nx, ny = 24, 16
    for j in range(ny):
        for i in range(nx):
            p = f[2] + (f[1] - f[2]) * ((i + 0.5) / nx) + (f[3] - f[2]) * ((j + 0.5) / ny)
            d = -m.col[2].xyz if ortho else (m.to_3x3() @ p).normalized()
            if d.z > 0.0:
                above.append(d)
                if not scene.ray_cast(dg, m @ p if ortho else o, d)[0]:
                    clear.append(d)
    rays = []
    for d in clear or above:   # 窓ガラスなどで全部ふさがっていれば、地平線より上をすべて空とみなす
        s = d.cross(sun)
        if s.length_squared > 1e-6:
            c = d.dot(sun)
            rays.append((d, s.normalized(), (1.0 - c * c) / (1.0 + c * c)))
    if not rays:
        return None

    def light(deg):
        a = math.radians(deg)
        a = right * math.cos(a) - up * math.sin(a)   # フィルターが吸う向き
        return sum(1.0 + k * (2.0 * a.cross(d).normalized().dot(s) ** 2 - 1.0) for d, s, k in rays) / len(rays)
    best = min(range(-89, 91), key=light)
    return math.radians(best), light(best)


class RENDER_OT_blendrt_pl_sky(bpy.types.Operator):
    bl_idname = "render.blendrt_pl_sky"
    bl_label = "空がいちばん暗くなる向きにする"
    bl_description = "太陽（月夜なら月）とカメラの向きから、カメラに写る青空がいちばん濃くなる角度を計算して、「向き」に入れる。" \
        "太陽やカメラを動かしたら、もう一度押す"
    bl_options = {"REGISTER", "UNDO"}

    @classmethod
    def poll(cls, context):
        if core is None or context.scene.camera is None or context.scene.camera.type != "CAMERA":
            cls.poll_message_set("シーンのカメラがありません")
            return False
        w = context.scene.world
        if not (w and w.node_tree and any(n.bl_idname == "ShaderNodeTexSky" for n in w.node_tree.nodes)):
            cls.poll_message_set("ワールドに Sky Texture がありません（HDRI の空は偏りません）")
            return False
        return True

    def execute(self, context):
        r = darkest_pl(context)
        if r is None:
            self.report({"WARNING"}, "カメラに空が写っていません")
            return {"CANCELLED"}
        b = context.scene.blendrt
        b.pl_angle = r[0]
        if r[1] > 0.75:
            self.report({"WARNING"}, f"向きを {math.degrees(r[0]):.0f}° にしました。太陽に近い向きか反対の向きなので、空はあまり変わりません")
        elif b.use_day:
            self.report({"WARNING"}, f"向きを {math.degrees(r[0]):.0f}° にしました。「一日を一度に描く」の時刻ごとの太陽には合わせていません")
        else:
            self.report({"INFO"}, f"向きを {math.degrees(r[0]):.0f}° にしました")
        return {"FINISHED"}


class RENDER_PT_blendrt_polar(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "偏光（PL フィルター）"
    toggle = "use_polar"

    def draw_props(self, col, b):
        col.prop(b, "use_pl")
        sub = col.column()
        sub.active = b.use_pl
        sub.prop(b, "pl_angle")
        sub.operator("render.blendrt_pl_sky", icon="LIGHT_SUN")


class RENDER_PT_blendrt_positive(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "フィルムで撮る"

    def draw_props(self, col, b):
        col.prop(b, "film")
        if b.film == "NONE":
            return
        col.prop(b, "film_ev")
        col.prop(b, "film_kelvin")
        # 5254 型は電球用なので、昼の場面では替えないと青く写る。数字を知らなくても替えられるように、ボタンを並べる
        row = col.row(align=True)
        for text, k in (("昼の光", 6500.0), ("電球", 3200.0)):
            row.operator("render.blendrt_film_light", text=text, depress=abs(b.film_kelvin - k) < 0.5).kelvin = k
        if b.film == "EK5254":
            col.prop(b, "film_push")
        else:
            col.prop(b, "film_inter")
        col.prop(b, "film_grain")
        col.prop(b, "film_lowcon")
        v = bpy.context.scene.view_settings
        tone = v.view_transform != "Standard" or v.look not in {"None", ""}
        # 「合わせる光」と二重に補正すると、白く飛ぶはずの灯が水色になる
        white = getattr(v, "use_white_balance", False)
        if tone:
            col.label(text="ビュー変換の調子が重なります", icon="ERROR")
        if white:
            col.label(text="ホワイトバランスが重なります", icon="ERROR")
        if tone or white:
            col.operator("render.blendrt_film_view")
        if not b.use_spectral:
            col.label(text="「スペクトル」も使うと、灯や素材の色が正確に写ります", icon="INFO")


class RENDER_PT_blendrt_night_eye(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "夜の目"
    toggle = "use_night_eye"

    def draw_props(self, col, b):
        col.prop(b, "night_eye")
        col.prop(b, "night_blue")
        col.prop(b, "night_blur")


class RENDER_PT_blendrt_caustics(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "コースティクス（光子）"
    toggle = "use_caustics"

    def draw_props(self, col, b):
        col.prop(b, "caustic_photons")
        col.prop(b, "caustic_radius")
        col.prop(b, "caustic_roughness")
        col.label(text="ボリューム・霧・ライトリンクのある場面では使えません", icon="INFO")


class RENDER_PT_blendrt_guide(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "光の来る向きの学習（Utsuroi）"
    bl_parent_id = "RENDER_PT_blendrt_sampling"

    def draw_props(self, col, b):
        col.prop(b, "guide_mode")
        sub = col.column()
        sub.active = b.guide_mode != "OFF"
        sub.prop(b, "guide")
        col.label(text="自動では、障子や炎のある場面で使います", icon="INFO")


class RENDER_PT_blendrt_day(BlendrtFxSubPanel, bpy.types.Panel):
    bl_label = "一日を一度に描く（Utsuroi）"
    bl_parent_id = "RENDER_PT_blendrt_sampling"
    toggle = "use_day"

    def draw_props(self, col, b):
        sub = col.column(align=True)
        sub.prop(b, "day_from")
        sub.prop(b, "day_to")
        sub.prop(b, "day_count")
        hours = day_hours(b)
        if hours:
            t = [day_clock(x) for x in hours]
            for i in range(0, len(t), 6):
                col.label(text="  ".join(f"{int(x[:2])}:{x[2:]}" for x in t[i:i + 6]))
        col.prop(b, "day_show")
        col.prop(b, "day_save")
        world = bpy.context.scene.world
        nt = world.node_tree if world else None
        if not (nt and any(n.bl_idname == "ShaderNodeTexSky" and n.sky_type in {"SINGLE_SCATTERING", "MULTIPLE_SCATTERING"} for n in nt.nodes)):
            col.label(text="ワールドに Sky Texture（Single / Multiple Scattering）が要ります", icon="ERROR")
            return
        col.label(text="日付と場所（ワールドの設定）")
        draw_place(col, world.blendrt, hour=False)
        col.label(text="絵は、描画結果のパスで切り替え", icon="INFO")


class RENDER_PT_blendrt_share(BlendrtPanel, bpy.types.Panel):
    bl_label = "ほかの Mac と分けて描く（Utsuroi）"
    bl_parent_id = "RENDER_PT_blendrt_sampling"
    bl_context = "render"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return super().poll(context) and preferences() is not None

    def draw_header(self, context):
        self.layout.prop(preferences(), "share", text="")

    def draw(self, context):
        col = self.layout.column()
        col.active = preferences().share
        col.label(text="F12 で描く間、手伝いに来た Mac（何台でも）と分けます", icon="INFO")
        col.label(text="手伝う Mac にも、同じ版の blendrt が要ります")
        col.operator("render.blendrt_worker_command", icon="COPYDOWN")


class VIEWLAYER_PT_blendrt_passes(BlendrtPanel, bpy.types.Panel):
    bl_label = "パス"
    bl_context = "view_layer"

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        vl = context.view_layer
        col = layout.column(heading="データ", align=True)
        col.prop(vl, "use_pass_combined", text="Combined")
        col.prop(vl, "use_pass_z", text="深度（Z）")
        col.prop(vl, "use_pass_mist", text="ミスト")
        col.prop(vl, "use_pass_position", text="位置")
        col.prop(vl, "use_pass_normal", text="法線")
        col.prop(vl, "use_pass_uv", text="UV")
        col = layout.column(heading="インデックス", align=True)
        col.prop(vl, "use_pass_object_index", text="オブジェクト")
        col.prop(vl, "use_pass_material_index", text="マテリアル")
        layout.prop(vl, "pass_alpha_threshold", text="アルファの閾値")
        c = getattr(vl, "cycles", None)
        if c is not None and hasattr(c, "denoising_store_passes"):
            layout.prop(c, "denoising_store_passes", text="デノイズ用データ")
        layout.label(text="ライトのパス（拡散・光沢など）は未対応です", icon="INFO")


class VIEWLAYER_PT_blendrt_lightgroups(BlendrtPanel, bpy.types.Panel):
    """ライトグループ（Combined_<名前> のパスを作る）"""
    bl_label = "ライトグループ"
    bl_context = "view_layer"
    bl_parent_id = "VIEWLAYER_PT_blendrt_passes"

    def draw(self, context):
        layout = self.layout
        vl = context.view_layer
        row = layout.row()
        row.template_list("UI_UL_list", "lightgroups", vl, "lightgroups", vl, "active_lightgroup_index", rows=3)
        col = row.column(align=True)
        col.operator("scene.view_layer_add_lightgroup", icon="ADD", text="")
        col.operator("scene.view_layer_remove_lightgroup", icon="REMOVE", text="")
        col.separator()
        col.menu("VIEWLAYER_MT_lightgroup_sync", icon="DOWNARROW_HLT", text="")


class WORLD_PT_blendrt_kuuki(BlendrtPanel, bpy.types.Panel):
    bl_label = "空気（Utsuroi）"
    bl_context = "world"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.world is not None and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.world.blendrt, "use_kuuki", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.world.blendrt
        layout.active = b.use_kuuki
        layout.prop(b, "kuuki_temp")
        layout.prop(b, "kuuki_humidity")
        layout.prop(b, "kuuki_vis")
        col = layout.column(align=True)
        col.prop(b, "kuuki_top")
        col.prop(b, "kuuki_radius")
        layout.separator()
        layout.prop(b, "use_kiri")
        col = layout.column(align=True)
        col.active = b.use_kiri
        col.prop(b, "kiri_vis")
        col.prop(b, "kiri_top")
        col.prop(b, "kiri_soft")
        col.prop(b, "kiri_size")
        col.prop(b, "kiri_spread")
        col = layout.column(align=True)
        col.active = b.use_kiri
        col.prop(b, "kiri_mura")
        sub = col.column(align=True)
        sub.active = b.kiri_mura > 0.0
        sub.prop(b, "kiri_mura_size")
        sub.prop(b, "kiri_wind")
        sub.prop(b, "kiri_wind_dir")


class WORLD_PT_blendrt_kouchu(BlendrtPanel, bpy.types.Panel):
    bl_label = "光柱（Utsuroi）"
    bl_context = "world"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.world is not None and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.world.blendrt, "use_kouchu", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.world.blendrt
        layout.active = b.use_kouchu
        layout.prop(b, "kouchu_density")
        layout.prop(b, "kouchu_tilt")
        col = layout.column(align=True)
        col.prop(b, "kouchu_bottom")
        col.prop(b, "kouchu_top")
        layout.prop(b, "kouchu_range")
        layout.prop(b, "kouchu_cover")
        layout.prop(b, "kouchu_patch")
        col = layout.column(align=True)
        col.prop(b, "kouchu_kira")
        col.prop(b, "kouchu_kira_size")
        col.prop(b, "kouchu_kira_range")
        col = layout.column(align=True)
        col.prop(b, "kouchu_halo")
        col.prop(b, "kouchu_thick")
        layout.prop(b, "kouchu_ext")
        layout.label(text="カメラから見える光柱だけを描きます（鏡に映った柱は描かない）", icon="INFO")


class WORLD_PT_blendrt_rain(BlendrtPanel, bpy.types.Panel):
    bl_label = "雨（Utsuroi）"
    bl_context = "world"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.world is not None and super().poll(context)

    def draw_header(self, context):
        self.layout.prop(context.world.blendrt, "use_rain", text="")

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        b = context.world.blendrt
        layout.active = b.use_rain
        layout.prop(b, "rain_rate")
        layout.prop(b, "rain_drop")
        layout.prop(b, "rain_height")
        layout.label(text="「濡れ」のマテリアルの水たまりに波紋が立ちます", icon="INFO")


class WORLD_PT_blendrt_lightgroup(BlendrtPanel, bpy.types.Panel):
    bl_label = "ライトグループ"
    bl_context = "world"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.world is not None and super().poll(context)

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.prop_search(context.world, "lightgroup", context.view_layer, "lightgroups", text="ライトグループ",
                           results_are_suggestions=True)


class WORLD_PT_blendrt_mist(BlendrtPanel, bpy.types.Panel):
    bl_label = "ミストパス"
    bl_context = "world"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.world is not None and super().poll(context)

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        mist = context.world.mist_settings
        col = layout.column(align=True)
        col.prop(mist, "start", text="開始")
        col.prop(mist, "depth", text="深さ")
        layout.prop(mist, "falloff", text="減衰")


class DATA_PT_blendrt_camera_focus(BlendrtPanel, bpy.types.Panel):
    bl_label = "ピントの工夫（Utsuroi）"
    bl_context = "data"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.camera is not None and super().poll(context)

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        cam = context.camera
        st = cam.blendrt
        if not cam.dof.use_dof or cam.type != "PERSP":
            layout.label(text="透視投影で、被写界深度を入れたときに効きます", icon="INFO")
        col = layout.column()
        col.prop(st, "use_focus_tilt")
        sub = col.column()
        sub.active = st.use_focus_tilt
        sub.prop(st, "focus_tilt_y")
        sub.prop(st, "focus_tilt_x")
        col.separator()
        col.prop(st, "use_focus_pull")
        sub = col.column()
        sub.active = st.use_focus_pull
        sub.prop(st, "focus_pull_distance")
        sub.prop(st, "focus_pull_hold")


class DATA_PT_blendrt_camera_lens(BlendrtPanel, bpy.types.Panel):
    bl_label = "レンズの設計（Utsuroi）"
    bl_context = "data"
    bl_options = {"DEFAULT_CLOSED"}

    @classmethod
    def poll(cls, context):
        return context.camera is not None and super().poll(context)

    def draw(self, context):
        layout = self.layout
        layout.use_property_split = True
        layout.use_property_decorate = False
        cam = context.camera
        st = cam.blendrt
        col = layout.column()
        col.prop(st, "lens_type")
        if st.lens_type == "FILE":
            col.prop(st, "lens_file")
        if st.lens_type != "NONE":
            fit = pinto.fitted_sensor(cam, context.scene.render) if cam.type == "PERSP" else None
            if fit:
                col.label(text=f"外側が黒くなる（対角 {pinto.image_circle(cam):.3g} mm まで）", icon="ERROR")
                col.operator("camera.blendrt_fit_sensor", text=f"センサーを {fit:g} mm に合わせる", icon="CAMERA_DATA")
            if st.lens_type in {"ASPH50", "FILE"}:
                col.prop(st, "lens_onion")
            col.prop(st, "lens_dispersion")
            near = pinto.lens_nearest(cam)
            if near and cam.dof.use_dof:
                ob = context.object if context.object and context.object.data == cam else context.scene.camera
                dist = pinto.focus_distance(cam, ob if ob and ob.data == cam else None)
                if dist < near * 0.995:
                    col.label(text=f"ピント {dist:.3g} m は、このレンズには近すぎます（{near:.3g} m から）", icon="ERROR")
                else:
                    col.label(text=f"ピントは {near:.3g} m から先に合う", icon="INFO")
            if st.lens_type == "MIRROR500":
                col.label(text="絞りは変えられません（いつも F6.7）", icon="INFO")
            if st.lens_type == "ANAMORPHIC50" and (st.use_focus_tilt or st.use_focus_pull):
                col.label(text="アオリとピント送りは、このレンズでは使えません", icon="ERROR")
            col.prop(st, "lens_ghosts")
            sub = col.column()
            sub.active = st.lens_ghosts
            sub.prop(st, "lens_ghost_rays")
            sub.prop(st, "lens_coating")
            sub.prop(st, "lens_ghost_gain")
            sub.prop(st, "lens_sensor_reflect")
            if cam.type != "PERSP":
                col.label(text="透視投影のカメラだけで使えます", icon="ERROR")
            else:
                col.label(text="焦点距離・F 値・ピント・絞りの形は、カメラの設定で変えられる", icon="INFO")


def draw_flame(layout, context, st):
    """炎の設定（段階 36）。ライトの強さ・色・半径は使わない"""
    col = layout.column()
    col.prop(st, "flame_candela")
    col.prop(st, "flame_temperature")
    sub = col.column(align=True)
    sub.prop(st, "flame_height")
    sub.prop(st, "flame_width")
    col.prop(st, "use_flicker")
    if st.use_flicker:
        sub = col.column(align=True)
        sub.prop(st, "flame_flicker")
        sub.prop(st, "flame_draught")
    col.label(text="暗いときは色管理の露出を上げる", icon="INFO")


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

        if light.type == "POINT":
            layout.prop(light.blendrt, "use_flame")
            if light.blendrt.use_flame:
                draw_flame(layout, context, light.blendrt)
                return
        col = layout.column()
        col.prop(light.blendrt, "akari")
        col.prop(light, "color")
        row = col.row(heading="色温度")
        row.prop(light, "use_temperature", text="")
        sub = row.row()
        sub.active = light.use_temperature
        sub.prop(light, "temperature", text="")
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
}


# 汎用ではないが blendrt でも使う標準のパネル。マテリアルスロットの一覧は Blender 5 から
# エンジンごと（EEVEE 用と Cycles 用）になったので、これが無いとマテリアルタブが空になる
EXTRA_PANELS = {
    "EEVEE_MATERIAL_PT_context_material",
    "VIEWLAYER_PT_override",
    "DATA_PT_camera_dof",
    "DATA_PT_camera_dof_aperture",
    # オブジェクトのライトグループ（Cycles のパネル。ライトリンク・シャドウリンクは標準のパネルで出る）
    "CYCLES_OBJECT_PT_lightgroup",
    # オブジェクトのモーションブラー（段階 122。Cycles のパネル）
    "CYCLES_OBJECT_PT_motion_blur",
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
    RENDER_OT_blendrt_deyes_install,
    pinto.VIEW3D_OT_blendrt_focus,
    pinto.CAMERA_OT_blendrt_fit_sensor,
    BlendrtPreferences,
    BlendrtSceneSettings,
    BlendrtMaterialSettings,
    BlendrtLightSettings,
    BlendrtWorldSettings,
    BlendrtCameraSettings,
    BlendrtRenderEngine,
    RENDER_PT_blendrt_sampling,
    RENDER_PT_blendrt_guide,
    RENDER_PT_blendrt_day,
    RENDER_OT_blendrt_worker_command,
    RENDER_PT_blendrt_share,
    RENDER_PT_blendrt_light_paths,
    RENDER_PT_blendrt_film,
    RENDER_PT_blendrt_motion_blur,
    RENDER_PT_blendrt_light_fx,
    RENDER_PT_blendrt_fog,
    RENDER_PT_blendrt_bloom,
    RENDER_PT_blendrt_glare,
    RENDER_PT_blendrt_diffraction,
    RENDER_PT_blendrt_lens,
    RENDER_PT_blendrt_spectral,
    RENDER_OT_blendrt_film_view,
    RENDER_OT_blendrt_film_light,
    RENDER_OT_blendrt_pl_sky,
    RENDER_PT_blendrt_polar,
    RENDER_PT_blendrt_positive,
    RENDER_PT_blendrt_night_eye,
    RENDER_PT_blendrt_caustics,
    VIEWLAYER_PT_blendrt_passes,
    VIEWLAYER_PT_blendrt_lightgroups,
    WORLD_PT_blendrt_lightgroup,
    MATERIAL_PT_blendrt_surface,
    MATERIAL_PT_blendrt_volume,
    MATERIAL_PT_blendrt_settings,
    MATERIAL_PT_blendrt_washi,
    MATERIAL_PT_blendrt_igusa,
    MATERIAL_PT_blendrt_karakami,
    MATERIAL_PT_blendrt_ita,
    MATERIAL_PT_blendrt_tsuchi,
    MATERIAL_PT_blendrt_haku,
    MATERIAL_PT_blendrt_raden,
    MATERIAL_PT_blendrt_urushi,
    MATERIAL_PT_blendrt_yu,
    MATERIAL_PT_blendrt_ori,
    MATERIAL_PT_blendrt_nure,
    MATERIAL_PT_blendrt_yuki,
    OBJECT_OT_blendrt_yuki,
    OBJECT_PT_blendrt_yuki,
    MATERIAL_PT_blendrt_ha,
    MATERIAL_PT_blendrt_hana,
    MATERIAL_PT_blendrt_hotaru,
    MATERIAL_PT_blendrt_hanabi,
    MATERIAL_PT_blendrt_akari,
    OBJECT_OT_blendrt_ochiba,
    OBJECT_OT_blendrt_momiji,
    OBJECT_OT_blendrt_sakura,
    OBJECT_OT_blendrt_ajisai,
    OBJECT_OT_blendrt_hotaru,
    OBJECT_OT_blendrt_hanabi,
    OBJECT_PT_blendrt_ha,
    OBJECT_PT_blendrt_hotaru,
    MATERIAL_PT_blendrt_spectral,
    WORLD_PT_blendrt_surface,
    WORLD_PT_blendrt_twilight,
    WORLD_PT_blendrt_rain,
    WORLD_PT_blendrt_kouchu,
    WORLD_PT_blendrt_kuuki,
    WORLD_PT_blendrt_night,
    WORLD_PT_blendrt_volume,
    WORLD_PT_blendrt_mist,
    DATA_PT_blendrt_camera_focus,
    DATA_PT_blendrt_camera_lens,
    DATA_PT_blendrt_light,
)


def _focus_button(self, context):
    if context.engine == ENGINE_ID:
        pinto.draw_button(self, context)


def register():
    for c in classes:
        bpy.utils.register_class(c)
    bpy.types.Scene.blendrt = PointerProperty(type=BlendrtSceneSettings)
    bpy.types.Camera.blendrt = PointerProperty(type=BlendrtCameraSettings)
    bpy.types.Material.blendrt = PointerProperty(type=BlendrtMaterialSettings)
    bpy.types.Light.blendrt = PointerProperty(type=BlendrtLightSettings)
    bpy.types.World.blendrt = PointerProperty(type=BlendrtWorldSettings)
    bpy.types.DATA_PT_camera_dof.append(_focus_button)
    bpy.types.VIEW3D_MT_object.append(_yuki_menu)
    bpy.types.VIEW3D_MT_mesh_add.append(_ki_menu)
    add_compat()
    setup_env()
    bpy.app.timers.register(_redraw_timer, persistent=True)
    for name, h in DAY_HANDLERS:
        getattr(bpy.app.handlers, name).append(h)


def unregister():
    for name, h in DAY_HANDLERS:
        if h in getattr(bpy.app.handlers, name):
            getattr(bpy.app.handlers, name).remove(h)
    if bpy.app.timers.is_registered(_redraw_timer):
        bpy.app.timers.unregister(_redraw_timer)
    for s in list(_live_sessions):
        s.close()
    bpy.types.VIEW3D_MT_mesh_add.remove(_ki_menu)
    bpy.types.VIEW3D_MT_object.remove(_yuki_menu)
    bpy.types.DATA_PT_camera_dof.remove(_focus_button)
    remove_compat()
    del bpy.types.Scene.blendrt
    del bpy.types.Camera.blendrt
    del bpy.types.Material.blendrt
    del bpy.types.Light.blendrt
    del bpy.types.World.blendrt
    for c in reversed(classes):
        bpy.utils.unregister_class(c)
