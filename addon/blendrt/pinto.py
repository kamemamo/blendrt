# カメラのように、画面を見ながらピントを合わせる（段階 119）。
#
# 操作の中身は pinto_core.py（単体のアドオン Pinto と共通。写しなので、ここでは直さない）。
# このファイルには、Utsuroi だけのこと（レンズの設計ごとの最短の距離と、開放の F 値）を書く。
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
