# カメラのように、画面を見ながらピントを合わせる（段階 119）。
#
# 操作の中身は pinto_core.py（単体のアドオン Pinto と共通。写しなので、ここでは直さない）。
# このファイルには、Utsuroi だけのこと（レンズの設計ごとの最短の距離・開放の F 値・写せる範囲）を書く。
import math

import bpy

from . import pinto_core
from .pinto_core import focus_distance  # noqa: F401（__init__.py が使う）

# レンズの設計の焦点距離（mm）、開放の F 値、いちばん近いピントの距離の目安（m。同じ種類の実物のレンズくらいの値。マクロは等倍の距離）
LENS_SPECS = {
    "DGAUSS50": (50, 2.04, 0.5), "WIDE22": (22, 2.7, 0.25), "FISHEYE10": (10, 4.0, 0.2), "TELE250": (250, 5.6, 2.5), "TRIPLET100": (100, 2.8, 1.0),
    "PETZVAL85": (85, 2.0, 0.8), "SOFT75": (75, 4.0, 0.8), "PLANAR50": (50, 0.7, 0.6), "ASPH50": (50, 1.2, 0.5), "ANAMORPHIC50": (50, 2.04, 0.8),
    "MIRROR500": (500, 6.7, 4.0), "STF135": (135, 2.8, 0.9), "WIDE35": (35, 1.4, 0.3), "SONNAR50": (50, 2.0, 0.9), "MACRO100": (100, 2.8, 0.179),
}


def lens_nearest(cam):
    """選んだレンズの、いちばん近いピントの距離の目安（m）。焦点距離を変えると、レンズ全体と一緒に伸び縮みする。なければ None"""
    spec = LENS_SPECS.get(cam.blendrt.lens_type)
    return spec and spec[2] * cam.lens / spec[0]


# 像を結ぶ円の直径（mm、もとの焦点距離のとき）。開放で白い空を写して、明るさが中央の 5% まで落ちる所（プラナー型と魚眼は 20%）。
# 円が 100 mm を超えるレンズと、円にならないアナモルフィックは入れていない
IMAGE_CIRCLE = {
    "DGAUSS50": 50, "WIDE22": 46, "FISHEYE10": 25, "PETZVAL85": 49, "PLANAR50": 27, "ASPH50": 63,
    "MIRROR500": 70, "STF135": 79, "WIDE35": 51, "SONNAR50": 50, "MACRO100": 63,
}


def image_circle(cam):
    """選んだレンズが像を結ぶ円の直径（mm）。焦点距離を変えると、レンズ全体と一緒に伸び縮みする。限りがなければ None"""
    d = IMAGE_CIRCLE.get(cam.blendrt.lens_type)
    return d and d * cam.lens / LENS_SPECS[cam.blendrt.lens_type][0]


def sensor_side(cam):
    """画面の大きさを決めている、センサーの設定の名前（センサーフィットが「自動」なら、縦長の絵でも幅のほう）"""
    return "sensor_height" if cam.sensor_fit == "VERTICAL" else "sensor_width"


def frame_diagonal(cam, render):
    """画面の対角（mm）。シフトがあるときは、軸からいちばん遠い隅までの 2 倍"""
    w, h = render.resolution_x * render.pixel_aspect_x, render.resolution_y * render.pixel_aspect_y
    side = {"VERTICAL": h, "HORIZONTAL": w}.get(cam.sensor_fit, max(w, h))
    return 2.0 * getattr(cam, sensor_side(cam)) * math.hypot(w / side / 2 + abs(cam.shift_x), h / side / 2 + abs(cam.shift_y))


def fitted_sensor(cam, render):
    """画面が円に収まるセンサーの大きさ（mm）。大きすぎるときだけ返す。縁の暗い所を避けて、対角を円の 95% にし、切りのよい値に切り下げる"""
    circle = image_circle(cam)
    diag = frame_diagonal(cam, render)
    if not circle or diag <= circle * 1.005:
        return None
    size = getattr(cam, sensor_side(cam)) * circle * 0.95 / diag
    step = 0.5 if size >= 5.0 else 0.05
    return max(1.0, math.floor(size / step + 1e-6) * step)


class CAMERA_OT_blendrt_fit_sensor(bpy.types.Operator):
    bl_idname = "camera.blendrt_fit_sensor"
    bl_label = "センサーをレンズに合わせる"
    bl_description = "センサーを小さくして、レンズの写せる円の中に画面を収める。写る範囲は狭くなるので、広く写したいときはカメラを後ろに下げる"
    bl_options = {"REGISTER", "UNDO"}

    @classmethod
    def poll(cls, context):
        cam = getattr(context, "camera", None)
        return cam is not None and cam.is_editable

    def execute(self, context):
        size = fitted_sensor(context.camera, context.scene.render)
        if size is None:
            return {"CANCELLED"}
        setattr(context.camera, sensor_side(context.camera), size)
        return {"FINISHED"}


class VIEW3D_OT_blendrt_focus(pinto_core.Focus, bpy.types.Operator):
    bl_idname = "blendrt.focus"
    bl_label = pinto_core.JA[pinto_core.LABEL]
    bl_description = pinto_core.JA[pinto_core.DESCRIPTION]

    @staticmethod
    def tr(text):
        return pinto_core.JA.get(text, text)

    @staticmethod
    def nearest(cam):
        return lens_nearest(cam) or 0.0

    @staticmethod
    def widest(cam):
        if cam.blendrt.lens_type == "MIRROR500":
            return None
        spec = LENS_SPECS.get(cam.blendrt.lens_type)
        return spec[1] if spec else 0.1

    @staticmethod
    def lens_key(cam):
        return cam.blendrt.lens_type


def draw_button(self, context):
    """カメラの「被写界深度」のパネルの下に出すボタン"""
    if context.scene.camera is not None and context.camera == context.scene.camera.data:
        self.layout.operator("blendrt.focus", icon="RESTRICT_VIEW_OFF")
