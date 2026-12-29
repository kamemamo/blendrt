"""段階 112: 非球面を使った 50mm F1.2 を設計する道具。

ダブルガウスの後ろの 1 枚を省いた 5 枚で、いちばん前と後ろの面を非球面にする。ガラスと形をばらばらにした出発点から、
F2.8 → F1.2 と少しずつ開けて探す（最小二乗は tools/lens_planar.py と同じ考え）。どの製品の写しでもない。
使い方: python3 tools/lens_asph.py search <種> <秒> [0|1 非球面を使うか] [結果のファイル（続きから）] > 結果.txt（種を変えて何本か同時に）
        python3 tools/lens_asph.py table 結果.txt（いちばんよい行を src/lens.rs の表にする）
"""
import sys
import time

import numpy as np

from lens_planar import FL, HI, LC, LD, LF, disk, ep, ix, near, paraxial

PX, PY = disk(6)
FNO, SI, N = 1.2, 5, 9          # 開放の F 値, 絞りの行, 面の数
AS = (0, 8)                      # 非球面にする面（いちばん前と、いちばん後ろ）
NA = 4                           # a4・a6・a8・a10
HN = (21.0, 18.0)                # 係数をそろえる高さ（mm）
FI, WT, VG = (0, 8, 15, 20.5), (1.0, .8, .6, .4), (1.0, .92, .78, .62)
DI, WD = (None, 1000.0), (1.0, .8)


def trace(c, t, gl, o, d, lam, A=None):
    z = np.zeros((c.shape[0], 1)); n1 = 1.0; pen = 0; H = []
    x, y, zz = o; dx, dy, dz = d
    for i, g in enumerate(gl):
        n2 = ix(g, lam); ci = c[:, i:i + 1]; s = (z - zz) / dz; x = x + dx * s; y = y + dy * s
        F = ci * (x * x + y * y); Q = dz - ci * (x * dx + y * dy); D = Q * Q - ci * F; pen = pen + np.maximum(.05 - D, 0)
        s = F / (Q + np.sqrt(np.maximum(D, .02))); xb, yb = x, y
        if A is not None and i in AS:
            k = AS.index(i); a = A[:, k]; hn = HN[k]
            for _ in range(5):
                x, y, w = xb + dx * s, yb + dy * s, dz * s; r2 = x * x + y * y; q = r2 / hn**2
                e = np.sqrt(np.maximum(1 - ci * ci * r2, .02)); sg = ci * r2 / (1 + e); gr = ci / e
                for j in range(NA):
                    sg = sg + a[:, j:j + 1] * q**(j + 2); gr = gr + (2 * j + 4) * a[:, j:j + 1] * q**(j + 1) / hn**2
                s = s - (w - sg) / (dz - gr * (x * dx + y * dy))
            x, y, w = xb + dx * s, yb + dy * s, dz * s
            nx, ny, nz = -gr * x, -gr * y, 1.0; l = 1 / np.sqrt(nx * nx + ny * ny + 1); nx, ny, nz = nx * l, ny * l, l
        else:
            x = x + dx * s; y = y + dy * s; w = dz * s; nx, ny, nz = -ci * x, -ci * y, 1 - ci * w
        zz = z + w; cs = dx * nx + dy * ny + dz * nz; mu = n1 / n2; K = 1 - mu * mu * (1 - cs * cs); pen = pen + np.maximum(.08 - K, 0)
        k = np.sqrt(np.maximum(K, .03)) - mu * cs; dx, dy, dz = mu * dx + k * nx, mu * dy + k * ny, mu * dz + k * nz
        H.append((np.hypot(x, y), w)); n1 = n2; z = z + t[:, i:i + 1]
    return (x, y, zz), (dx, dy, dz), pen, H


class Des:
    def __init__(s, gl, asph):
        s.gl, s.f, s.asph = gl, 50.0, asph

    def split(s, x):
        c = x[:, :N] / 100; c = c.copy(); c[:, SI] = 0; t = np.c_[x[:, N:2 * N - 1], np.zeros(len(x))]; k = 2 * N - 1
        A = x[:, k + len(DI):].reshape(len(x), len(AS), NA) if s.asph else None
        return c, t, x[:, k:k + len(DI)], A

    def rays(s, a, v, Do, r, ze):
        a = np.radians(a); dy, dz = np.sin(a), np.cos(a); o = [PX * r * v + 0 * ze, PY * r * v + 0 * ze, ze + 0 * PX]; one = np.ones_like(o[0])
        if Do: return near(o, a, Do, ze)
        k = (ze + 80) / dz; return [o[0], o[1] - dy * k, o[2] - dz * k], (0 * one, dy * one, dz * one)

    def res(s, x, fno):
        x = np.atleast_2d(x); c, t, df, A = s.split(x); f, bf = paraxial(c, t, s.gl); zl = t.sum(1); out = [(f - s.f)[:, None]]
        r = s.f / 2 / fno; ze = ep(c, t, s.gl, SI)[:, None]
        for j, Do in enumerate(DI):
            for a, w, v in zip(FI, WT, VG):
                w = w * WD[j]; zf = (zl + bf + df[:, j])[:, None]; ref = None; o, v3 = s.rays(a, v, Do, r, ze)
                for lam, wl in ((LD, 1.), (LF, .5), (LC, .5)):
                    p, d, pen, H = trace(c, t, s.gl, o, v3, lam, A); q = (zf - p[2]) / np.maximum(d[2], .15); X, Y = p[0] + d[0] * q, p[1] + d[1] * q
                    if ref is None:
                        ref = Y.mean(1, keepdims=True); out.append((ref - s.f * np.tan(np.radians(a))) * (0 if Do else .1))
                        if a == 0 and not Do: H0 = H
                    out += [np.concatenate([X, Y - ref], 1) * w * wl * 20 / len(PX)**.5, pen * 20]
        for i in range(N - 1):
            h = np.maximum(H0[i][0].max(1), H0[i + 1][0].max(1)) * 1.08
            sg = lambda j: c[:, j] * h * h / (1 + np.sqrt(np.maximum(1 - (c[:, j] * h)**2, .02)))
            e = t[:, i] + sg(i + 1) - sg(i); out.append(3 * np.minimum(e - (1.2 if s.gl[i] else .3), 0)[:, None])
            lo, hi = (1.8, 13) if s.gl[i] else (.4, 14); out.append(3 * (np.minimum(t[:, i] - lo, 0) + np.maximum(t[:, i] - hi, 0))[:, None])
        out += [(np.minimum(bf + df[:, 0] - 20, 0))[:, None], .3 * np.maximum(zl - 75, 0)[:, None], 1e-3 * x[:, :N]]
        if s.asph: out.append(.02 * x[:, 2 * N - 1 + len(DI):])
        return np.nan_to_num(np.concatenate(out, 1), nan=1e2, posinf=1e2, neginf=-1e2).clip(-1e3, 1e3)

    def lm(s, x, fno, it):
        mu = 1e-2; r = s.res(x, fno)[0]; C = r @ r
        for _ in range(it):
            h = 1e-4; J = (s.res(x + np.eye(len(x)) * h, fno) - r).T / h; M = J.T @ J; g = J.T @ r; ok = False
            for _ in range(8):
                xn = x + np.linalg.solve(M + mu * np.diag(np.diag(M) + 1e-3), -g); rn = s.res(xn, fno)[0]; Cn = rn @ rn
                if Cn < C: ok = True; break
                mu *= 4
            if not ok: break
            imp = (C - Cn) / C; x, r, C = xn, rn, Cn; mu = max(mu / 5, 1e-9)
            if imp < 1e-5: break
        return x, C

    def rms(s, x, fno, j=0):
        c, t, df, A = s.split(x[None]); f, bf = paraxial(c, t, s.gl); zf = t.sum(1) + bf + df[:, j]; ze = ep(c, t, s.gl, SI)[:, None]; o_ = []
        for a, v in zip(FI, VG):
            o, v3 = s.rays(a, v, DI[j], s.f / 2 / fno, ze); P = []
            for lam in (LD, LF, LC):
                p, d, _, _ = trace(c, t, s.gl, o, v3, lam, A); q = (zf - p[2]) / d[2]; P.append(np.c_[(p[0] + d[0] * q)[0], (p[1] + d[1] * q)[0]])
            P = np.concatenate(P); o_.append(round(float(np.sqrt(((P - P.mean(0))**2).sum(1).mean())), 4))
        return o_, round(float(f[0]), 3), round(float((bf + df[:, j])[0]), 3), round(float(t.sum()), 2)


def start(rng, asph):
    p = lambda: HI[rng.integers(3)]; q = lambda: FL[rng.integers(2)]
    gl = [p(), None, p(), q(), None, None, q(), p(), None]
    R = np.array([42, 150, 26, 90, 17, np.inf, -20, 90, -28.])
    t = np.array([7, .5, 7, 2, 7, 7, 2, 9.])
    c = 100 / R; c = c + rng.normal(size=N) * .4 * (np.abs(c) > 0); t = t * (1 + .2 * rng.normal(size=N - 1))
    return gl, np.r_[c, t, [2500. / (q - 50) if q else 0. for q in DI], np.zeros(len(AS) * NA if asph else 0)]


def table(path):
    ln = min((l for l in open(path) if l.count("|") == 3), key=lambda l: float(l.split("|")[0])).split("|"); gl = eval(ln[2]); x = np.array(eval(ln[3]))
    D = Des(gl, len(x) > 2 * N - 1 + len(DI)); c, t, df, A = D.split(x[None]); ze = ep(c, t, gl, SI)[:, None]; ap = np.zeros(N)
    for a, v in zip(FI, VG):
        o, v3 = D.rays(a, v, None, 25 / FNO, ze); h = np.array([q[0].max() for q in trace(c, t, gl, o, v3, LD, A)[3]])
        if a == 0: stop = h[SI]
        ap = np.maximum(ap, h)
    print("#", ln[0], [D.rms(x, FNO, j) for j in range(len(DI))], "F2", D.rms(x, 2.0)[0])
    for i in range(N):
        s = i == SI; e = ""
        if A is not None and i in AS:
            k = AS.index(i); e = "".join(f" a{2 * j + 4}={A[0, k, j] / HN[k]**(2 * j + 4):.6e}" for j in range(NA))
        print(0 if s else round(100 / x[i], 4), round(float(t[0, i]), 4), 0 if s else gl[i] or 1, f"{2 * (stop if s else ap[i] * 1.01):.2f}{e}")


if __name__ == "__main__" and sys.argv[1] == "table":
    table(sys.argv[2])
elif __name__ == "__main__":
    rng = np.random.default_rng(int(sys.argv[2])); T = time.time(); best = 1e9; asph = len(sys.argv) < 5 or sys.argv[4] == "1"
    pool = [l.split("|") for l in open(sys.argv[5])] if len(sys.argv) > 5 else None
    while time.time() - T < float(sys.argv[3]):
        if pool:
            p = pool[rng.integers(len(pool))]; gl = eval(p[2]); x = np.array(eval(p[3])); x = x * (1 + .03 * rng.normal(size=len(x))); st = ((1.6, 15), (FNO, 80))
        else:
            gl, x = start(rng, asph); st = ((2.8, 20), (2., 20), (1.5, 25), (FNO, 50))
        D = Des(gl, asph)
        try:
            for fn, it in st:
                x, C = D.lm(x, fn, it)
                if fn == 2. and C > 200: break
            if fn == FNO and C < best:
                best = C; print("%.3f" % C, [D.rms(x, FNO, j)[0] for j in range(len(DI))], gl, [float(v) for v in np.round(x, 5)], sep="|", flush=True)
        except np.linalg.LinAlgError:
            pass
