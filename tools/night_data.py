#!/usr/bin/env python3
"""夜空（段階 37）の表を作る: src/data/stars.bin と src/data/moon.png

使い方: Blender --background --factory-startup --python tools/night_data.py -- bsc5.dat lroc_color_poles_1k.jpg
（絵を読むのに Blender を使う。できた表はリポジトリに入れてあるので、ふだんは動かさなくてよい）

- bsc5.dat: Yale Bright Star Catalogue, 5th Revised Ed.（Hoffleit & Warren 1991）
  http://tdc-www.harvard.edu/catalogs/bsc5.dat.gz を展開したもの
- lroc_color_poles_1k.jpg: CGI Moon Kit（NASA's Scientific Visualization Studio）
  https://svs.gsfc.nasa.gov/4720

stars.bin: 星ごとに f32 赤経（ラジアン、J2000）, f32 赤緯, i16 V 等級 × 100, i16 B−V × 100（リトルエンディアン、明るい順）
moon.png:  月の表側（経度 −90〜90°、緯度 90〜−90°）512 × 512 の灰色。値をそのまま反射率の比として使う
           （元の絵は見た目に合わせて調子を整えたもので、sRGB として戻すと海と陸の比が 1:6 と実物より強くなりすぎる）
"""
import os
import struct
import sys
import zlib

import bpy
import numpy as np

args = sys.argv[sys.argv.index("--") + 1:]
here = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src", "data")
stars = []
for line in open(args[0], encoding="latin-1"):
    l = line.rstrip("\n").ljust(197)
    if not l[75:77].strip() or not l[102:107].strip():
        continue  # 新星など、位置のない 14 個
    ra = (int(l[75:77]) + int(l[77:79]) / 60 + float(l[79:83]) / 3600) * 15
    de = (int(l[84:86]) + int(l[86:88]) / 60 + int(l[88:90]) / 3600) * (-1 if l[83] == "-" else 1)
    bv = float(l[109:114]) if l[109:114].strip() else 0.6
    stars.append((float(l[102:107]), np.radians(ra), np.radians(de), bv))
stars.sort()
with open(os.path.join(here, "stars.bin"), "wb") as f:
    for v, ra, de, bv in stars:
        f.write(struct.pack("<ffhh", ra, de, round(v * 100), round(bv * 100)))
print(len(stars), "個の星。明るい方から", stars[:3])

im = bpy.data.images.load(os.path.abspath(args[1]))
im.colorspace_settings.name = "Non-Color"
w, h = im.size
px = np.empty(w * h * 4, np.float32)
im.pixels.foreach_get(px)
a = px.reshape(h, w, 4)[::-1, :, :3] @ np.array([0.2126, 0.7152, 0.0722], np.float32)   # 上の行が北
near = np.uint8((a[:, w // 4 : w // 4 * 3] * 255).round().clip(0, 255))
assert near.shape == (512, 512)


def chunk(t, d):
    return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))


# 行ごとに左の画素との差（フィルター 1）にして縮める
raw = b"".join(b"\x01" + np.diff(r, prepend=np.uint8(0)).astype(np.uint8).tobytes() for r in near)
with open(os.path.join(here, "moon.png"), "wb") as f:
    f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 512, 512, 8, 0, 0, 0, 0)))
    f.write(chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))
print("月の表側 平均", near.mean())
