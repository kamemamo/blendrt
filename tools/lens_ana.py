"""段階 114: アナモルフィックの前群（横だけに効く円柱面の組）を設計する道具。

ダブルガウス 50mm F2（src/lens.rs の 1 番）の前に置く、貼り合わせ 2 組・6 面の、横の画角を 2 倍にする無限遠の望遠鏡（ガリレオ式）。
後ろのレンズの入射瞳から平行な光線を逆向きに出し、前へ抜けた光線も平行になるように探す（ずれの角度 × 焦点距離 = フィルムの上のぼけ）。
どの製品の写しでもない。
使い方: python3 tools/lens_ana.py search <種> <秒> > 結果.txt（種を変えて何本か同時に）
        python3 tools/lens_ana.py table 結果.txt...（いちばんよい行を src/lens.rs の表にする）
"""
import sys
import time

import numpy as np
from scipy.optimize import least_squares

from lens_planar import LC, LD, LF, disk, ix

S, FY = 2.0, 50.0               # 横の圧縮の倍率, 縦の焦点距離
CROWN, FLINT = ("N-BK7", "N-SK16", "N-LAK14", "N-LASF44"), ("F2", "SF2", "SF6", "SF57")
GAP, EP = 3.0, 19.95           # 後ろのレンズまでの間隔と、その前面から入射瞳までの距離（mm。main で確かめる）
RP = 12.5                       # 入射瞳の半径（F2）
PX, PY = disk(5)
# 物の側の画角（横・縦、度）、重み、瞳の使う割合
FLD = ((0, 0, 1, 1), (8, 0, .9, 1), (14, 0, .7, .85), (19.5, 0, .5, .7), (0, 5, .8, 1), (0, 8.5, .6, .9), (14, 6, .5, .75), (19.5, 8.5, .35, .55))


def trace(c, t, gl, o, d, lam):
    """瞳から前へ。c・t・gl は前から順。面 5 → 0 をたどる。戻り値: 向き, はみ出しの罰, 面ごとの高さ"""
    z = np.r_[0, np.cumsum(t[:5])]; x, y, w = o; dx, dy, dz = d; n1 = 1.0; pen = 0; H = [None] * 6
    for i in range(5, -1, -1):
        n2 = ix(gl[i - 1], lam) if i else 1.0
        if i and gl[i - 1] is None: n2 = 1.0
        ci = c[i]; s = (z[i] - w) / dz; xb, yb = x + dx * s, y + dy * s
        F = ci * xb * xb; Q = dz - ci * xb * dx; D = Q * Q - ci * F * (dx * dx + dz * dz)
        pen = pen + np.maximum(.1 - D, 0); s = F / (Q - np.sqrt(np.maximum(D, .05)) if False else Q + np.sign(Q) * np.sqrt(np.maximum(D, .05)))
        x, y, h = xb + dx * s, yb + dy * s, dz * s
        nx, nz = -ci * x, 1 - ci * h; l = 1 / np.sqrt(nx * nx + nz * nz); nx, nz = -nx * l, -nz * l      # 進む向き（−z）を向く法線
        cs = dx * nx + dz * nz; mu = n1 / n2; K = 1 - mu * mu * (1 - cs * cs); pen = pen + np.maximum(.1 - K, 0)
        k = np.sqrt(np.maximum(K, .04)) - mu * cs; dx, dy, dz = mu * dx + k * nx, mu * dy, mu * dz + k * nz
        w = z[i] + h; n1 = n2; H[i] = (x, y, h)
    return (dx, dy, dz), pen, H


def rays(ax, ay, v, zp):
    tx, ty = np.tan(np.radians(ax)) / S, np.tan(np.radians(ay)); l = 1 / np.sqrt(1 + tx * tx + ty * ty); one = np.ones_like(PX)
    return (PX * RP * v, PY * RP * v, zp * one), (tx * l * one, ty * l * one, -l * one)


def split(x): return x[:6] / 100, np.r_[x[6:11], GAP]


def res(x, gl, full=False):
    c, t = split(x); zp = t[:5].sum() + GAP + EP; out = []; hm = np.zeros(6); spot = []; e = []
    for ax, ay, w, v in FLD:
        o, d = rays(ax, ay, v, zp); ref = None; P = []
        for lam, wl in ((LD, 1), (LF, .6), (LC, .6)):
            q, pen, H = trace(c, t, gl, o, d, lam); m = np.maximum(-q[2], .1); X, Y = q[0] / m * FY / S, q[1] / m * FY
            if ref is None:
                ref = X.mean(), Y.mean(); out.append([(ref[0] - np.tan(np.radians(ax)) * FY / S) * .3])
                if ax == 8: out[-1] = [out[-1][0] * 60]
                hm = np.maximum(hm, [np.hypot(h[0], h[1]).max() for h in H])
            out += [(X - ref[0]) * w * wl * 40 / len(PX)**.5, (Y - ref[1]) * w * wl * 40 / len(PX)**.5, pen * 20]; P.append(np.c_[X - ref[0], Y - ref[1]])
            if full: e.append([np.hypot(h[0], h[1]).max() for h in H])
        spot.append(np.sqrt((np.concatenate(P)**2).sum(1).mean()))
    sg = lambda i, h: c[i] * h * h / (1 + np.sqrt(np.maximum(1 - (c[i] * h)**2, .02)))
    lo = (3, 3, 12, 3, 3); hi = (16, 16, 70, 18, 18)
    for i in range(5):
        h = max(hm[i], hm[i + 1]) * 1.06; ed = t[i] + sg(i + 1, h) - sg(i, h); out.append([2 * min(ed - (1.5 if i != 2 else 12), 0), 2 * min(t[i] - lo[i], 0), 2 * max(t[i] - hi[i], 0)])
    out += [np.maximum(hm * np.abs(c) - .8, 0) * 20, [.05 * max(t[:5].sum() - 75, 0)], [.05 * max(hm.max() - 38, 0)]]
    r = np.nan_to_num(np.concatenate([np.ravel(a) for a in out]), nan=1e2).clip(-1e3, 1e3)
    return (r, spot, np.max(e, 0)) if full else r


def search(seed, sec):
    rng = np.random.default_rng(seed); t0 = time.time()
    while time.time() - t0 < sec:
        a, b = CROWN[rng.integers(4)], FLINT[rng.integers(4)]; p, q = CROWN[rng.integers(4)], FLINT[rng.integers(4)]
        g1 = [a, b] if rng.random() < .5 else [b, a]; g2 = [p, q] if rng.random() < .5 else [q, p]; gl = g1 + [None] + g2 + [None]
        x = np.r_[rng.normal(-.5, 1, 1), rng.normal(0, 1.5, 1), rng.normal(1.5, .7, 1), rng.normal(.3, .8, 1), rng.normal(0, 1.5, 1), rng.normal(-.8, .7, 1), rng.uniform(4, 9, 2), rng.uniform(25, 50), rng.uniform(4, 10, 2)]
        try: r = least_squares(res, x, args=(gl,), max_nfev=60, x_scale=np.r_[np.ones(6) * .3, np.ones(5) * 3])
        except Exception: continue
        if r.cost < 40: r = least_squares(res, r.x, args=(gl,), max_nfev=300, x_scale="jac")
        if r.cost < 40: print(f"{r.cost:.4f}|{gl}|{r.x.tolist()}|{[round(float(v), 4) for v in res(r.x, gl, True)[1]]}", flush=True)


if __name__ == "__main__":
    if sys.argv[1] == "search": search(int(sys.argv[2]), float(sys.argv[3]))
    else:
        ln = min((l for f in sys.argv[2:] for l in open(f) if l.count("|") == 3), key=lambda l: float(l.split("|")[0])).split("|"); gl, x = eval(ln[1]), np.array(eval(ln[2]))
        c, t = split(x); _, spot, ap = res(x, gl, True); print("#", ln[0], "ぼけ (mm)", [round(float(v), 4) for v in spot], "全長", t[:5].sum())
        for i in range(6): print(f"{1 / c[i]:.6g} {t[i]:.6g} {gl[i] or 1} {2.02 * ap[i]:.2f} cyl=x" + (" slide=1" if i == 2 else ""))
