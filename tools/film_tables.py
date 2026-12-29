#!/usr/bin/env python3
"""ポジフィルムの表 src/film_data.rs を作る（段階 115）。

  python3 tools/film_tables.py <spectral_film_lut のデータのフォルダ> > src/film_data.rs

元のデータは spectral_film_lut（Jan Lohse、MIT）の data/reversal_film/*.py。実行はせず、数値だけを読む。
  感度: 380〜720 nm を 5 nm ごと。log10 を線でつなぎ、データの端より外は 1 nm に 0.05 ずつ下げる
  色素: 同じ波長。端より外は端の値
  上映用のポジ 5383（kodak_5383.py）も同じ所から。ネガの 5254 は、このファイルの中の値
  特性曲線: log10 露光（lux・秒）を -3.5〜1.2 で 0.05 ごと。Status A の濃度。ポジの濃度は露光とともに下がるだけなので、
  グラフの読み取りの誤差で戻る所（0.02 以下）は平らにする
見るとき・RGB にするときの表は、src/shaders/spectral.metal から取る。
"""
import ast
import math
import re
import sys
from pathlib import Path

FILMS = [("K64", "kodachrome_64", 64), ("E100D", "kodak_ektachrome_100d", 100), ("V50", "fuji_velvia_50", 50), ("P100F", "fuji_provia_100f", 100)]
# Eastman Color Negative 5254。Beeler, Morris & Simonds, "A New, Higher Speed Color Negative Film", Journal of the SMPTE 77 (1968)
# 988–990 の図 1 と図 3 の線を、画素から読み取った値
EK5254_SENS = [
    dict(zip(range(545, 696, 10), [-2.15, -1.82, -1.46, -1.06, -0.58, -0.1, 0.21, 0.44, 0.62, 0.76, 0.82, 0.78, 0.59, 0.18, -0.29, -0.93])),
    dict(zip(range(405, 616, 10), [-1.09, -1.26, -1.4, -1.4, -1.21, -1.01, -0.79, -0.53, -0.3, -0.13, 0.1, 0.38, 0.63, 0.77, 0.82, 0.8, 0.71, 0.52, -0.04, -1.07, -1.74, -2.43])),
    dict(zip(range(390, 541, 10), [1.12, 1.16, 1.18, 1.16, 1.13, 1.08, 1.02, 0.93, 0.8, 0.61, 0.35, -0.08, -0.41, -0.86, -1.36, -1.98])),
]
# 上映用フィルムから見た濃度（図 3 の実線）。横は log 露光で、最初の目盛りを 0 とする 0.1 ごと。目盛りに数字がないので、18% の灰は、
# 灰の焼き付けの決まり（ベースの上 0.6〜0.75）になる 0.4 に置く
EK5254_AXIS = [round(-1 + 0.1 * i, 1) for i in range(29)]
EK5254_CURVE = [
    [0.106, 0.114, 0.129, 0.153, 0.182, 0.217, 0.258, 0.305, 0.358, 0.415, 0.476, 0.537, 0.599, 0.663, 0.727, 0.79, 0.854, 0.92, 0.985, 1.046, 1.108, 1.169, 1.228, 1.292, 1.356, 1.413, 1.464, 1.51, 1.551],
    [0.593, 0.593, 0.601, 0.617, 0.64, 0.672, 0.71, 0.754, 0.808, 0.866, 0.927, 0.988, 1.052, 1.118, 1.183, 1.243, 1.304, 1.373, 1.439, 1.502, 1.567, 1.63, 1.688, 1.748, 1.804, 1.856, 1.91, 1.961, 2.003],
    [0.866, 0.877, 0.899, 0.93, 0.965, 1.004, 1.048, 1.098, 1.153, 1.213, 1.275, 1.337, 1.399, 1.464, 1.528, 1.592, 1.656, 1.72, 1.782, 1.843, 1.911, 1.978, 2.041, 2.101, 2.16, 2.218, 2.276, 2.331, 2.379],
]
LAM = [380 + 5 * i for i in range(69)]
LOGH = [-3.5 + 0.05 * i for i in range(95)]


def value(n):
    if isinstance(n, ast.Constant):
        return n.value
    if isinstance(n, ast.UnaryOp) and isinstance(n.op, ast.USub):
        return -value(n.operand)
    if isinstance(n, (ast.List, ast.Tuple)):
        return [value(x) for x in n.elts]
    if isinstance(n, ast.Dict):
        return {value(k): value(v) for k, v in zip(n.keys, n.values)}
    if isinstance(n, ast.DictComp):   # {x ± 0.07: y for x, y in {...}.items()} の形だけ
        k = n.key
        assert isinstance(k, ast.BinOp) and isinstance(k.op, (ast.Sub, ast.Add)) and k.left.id == "x" and n.value.id == "y"
        d = k.right.value if isinstance(k.op, ast.Add) else -k.right.value
        return {x + d: y for x, y in value(n.generators[0].iter.func.value).items()}
    return None


def load(path):
    """ファイルの最初の FilmData(...) の引数"""
    calls = [n for n in ast.walk(ast.parse(path.read_text())) if isinstance(n, ast.Call) and getattr(n.func, "id", "") == "FilmData"]
    return {k.arg: value(k.value) for k in min(calls, key=lambda n: n.lineno).keywords}


def interp(m, x, slope=0.0):
    p = sorted(m.items())
    if x <= p[0][0]:
        return p[0][1] - slope * (p[0][0] - x)
    if x >= p[-1][0]:
        return p[-1][1] - slope * (x - p[-1][0])
    for (a, va), (b, vb) in zip(p, p[1:]):
        if x <= b:
            return va + (vb - va) * (x - a) / (b - a)


def metal(text, name, cols):
    body = text[text.index("{", text.index(name + "[")):]
    body = re.sub(r"//.*|float[23]", "", body[:body.index("};")])
    v = [float(x) for x in re.findall(r"-?\d+\.?\d*(?:e[-+]?\d+)?", body)]
    return [v[i:i + cols] for i in range(0, len(v), cols)]


def rust(name, rows, kind):
    f = lambda v: f"{v:.5g}" if "." in f"{v:.5g}" or "e" in f"{v:.5g}" else f"{v:.5g}.0"
    out, line = [], "   "
    for r in rows:
        s = f(r[0]) if len(r) == 1 else "[" + ", ".join(f(v) for v in r) + "]"
        if len(line) + len(s) > 145:
            out.append(line)
            line = "   "
        line += " " + s + ","
    print(f"pub const {name}: {kind} = [\n" + "\n".join(out + [line]) + "\n];")


def main():
    src = Path(sys.argv[1])
    text = (Path(__file__).parent.parent / "src/shaders/spectral.metal").read_text()
    print("// tools/film_tables.py が作った表（手で直さない）。フィルムのデータは spectral_film_lut")
    print("// （https://github.com/JanLohse/spectral_film_lut 、MIT, Copyright (c) 2026 Jan Lohse）から。\n// EK5254 は SMPTE の論文の図から読んだ値（tools/film_tables.py）\n")
    d65 = {380 + 10 * i: v[0] for i, v in enumerate(metal(text, "WL_D65", 1))}
    rust("D65", [[interp(d65, l)] for l in LAM], "[f64; 69]")
    rust("BASIS", metal(text, "WL_BASIS", 3), "[[f64; 3]; 69]")
    rust("CMF", metal(text, "WL_CMF", 3), "[[f64; 3]; 69]")
    for name, file, iso in FILMS:
        d = load(src / f"{file}.py")
        assert d["iso"] == iso
        rust(f"{name}_SENS", [[interp(m, l, 0.05) for m in d["log_sensitivity"]] for l in LAM], "[[f64; 3]; 69]")
        rust(f"{name}_DYE", [[max(interp(m, l), 0.0) for m in d["spectral_density"]] for l in LAM], "[[f64; 3]; 69]")
        curve = [[interp(m, x) for m in d["sensiometric_curve"]] for x in LOGH]
        for a, b in zip(curve, curve[1:]):
            b[:] = map(min, a, b)
        rust(f"{name}_CURVE", curve, "[[f64; 3]; 95]")
    # ネガ: 端より明るい所は、傾きを 0.5 桁ごとに 1/e にしながら伸ばす（肩）。暗い所は端の値（かぶり）
    def shoulder(v, x):
        if x <= EK5254_AXIS[-1]:
            return interp(dict(zip(EK5254_AXIS, v)), x)
        k = (v[-1] - v[-4]) / 0.3
        return v[-1] + k * 0.5 * (1 - math.exp(-(x - EK5254_AXIS[-1]) / 0.5))
    rust("EK5254_SENS", [[interp(m, l, 0.05) for m in EK5254_SENS] for l in LAM], "[[f64; 3]; 69]")
    rust("EK5254_CURVE", [[shoulder(v, x + 1.4) for v in EK5254_CURVE] for x in LOGH], "[[f64; 3]; 95]")
    # 上映用: 横は焼き付けの光の log（2 をずらして表に収める）。濃度は光とともに上がるだけ
    d = load(src / "kodak_5383.py")
    rust("P5383_DYE", [[max(interp(m, l), 0.0) for m in d["spectral_density"]] for l in LAM], "[[f64; 3]; 69]")
    curve = [[interp(m, x + 2) for m in d["sensiometric_curve"]] for x in LOGH]
    for a, b in zip(curve, curve[1:]):
        b[:] = map(max, a, b)
    rust("P5383_CURVE", curve, "[[f64; 3]; 95]")


if __name__ == "__main__":
    main()
