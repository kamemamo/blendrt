"""雪を積もらせる（段階 53）: 選んだ物の、空から見える上向きの面に、雪の形を作る。

上から見た升目ごとに、真下へ光線を飛ばして上を向いた面をすべて見つけ（木の枝と、その下の地面のように、1 つの升に何段あってもよい）、
段ごとに雪を載せる。雪の降る向きは真上のまわりにばらつくので、軒の下や物のかげには少ししか積もらない。面の端では雪の角が丸くなり、
細い枝には、幅に見合う高さの雪がこんもりと載る。小さなでこぼこは雪に埋まってなめらかになる。
scenes/make_shoin_scene.py もこのファイルを読み込んで使う。
"""

import math

import numpy as np

import bpy
from mathutils import Vector, noise
from mathutils.bvhtree import BVHTree

# 隣の升（x, y）。4 つ目までが辺を共有する升で、k の反対の向きは OPP[k]
NB = ((1, 0), (0, 1), (-1, 0), (0, -1), (1, 1), (-1, 1), (-1, -1), (1, -1))
OPP = (2, 3, 0, 1, 6, 7, 4, 5)


def world_mesh(objects, depsgraph):
    """オブジェクトの形（モディファイアの後）を、ワールドの座標の頂点と三角形にする"""
    vs, fs, n = [], [], 0
    for o in objects:
        e = o.evaluated_get(depsgraph)
        try:
            me = e.to_mesh()
        except RuntimeError:
            continue
        if me is not None and len(me.polygons):
            me.calc_loop_triangles()
            v = np.empty(len(me.vertices) * 3, np.float32)
            me.vertices.foreach_get("co", v)
            f = np.empty(len(me.loop_triangles) * 3, np.int32)
            me.loop_triangles.foreach_get("vertices", f)
            m = np.array(o.matrix_world, np.float64)
            vs.append(v.reshape(-1, 3) @ m[:3, :3].T + m[:3, 3])
            fs.append(f.reshape(-1, 3) + n)
            n += len(me.vertices)
        e.to_mesh_clear()
    if not vs:
        return np.zeros((0, 3)), np.zeros((0, 3), np.int32)
    return np.concatenate(vs), np.concatenate(fs)


def tsumoru(
    objects, others=(), depth=0.1, res=0.02, slope=55.0, wind=20.0, rays=6, mura=0.15, mura_size=0.6, bounds=None, seed=0, name="Yuki", material=None, collection=None, maximum=4_000_000,
    least=0.0,
):
    """objects に雪を積もらせたメッシュのオブジェクトを作って返す（積もる所がなければ None）。

    others: 雪をさえぎるだけの物。depth: 平らな所の厚さ（m）。res: 升の大きさ（m）。slope: これより急な面には積もらない（°）。
    wind: 雪の降る向きの、真上からのばらつき（°）。mura: 厚さのむら（割合）。bounds: 積もらせる範囲（x0, x1, y0, y1）。
    least: これより薄い所には作らない（m）
    """
    dg = bpy.context.evaluated_depsgraph_get()
    v0, f0 = world_mesh(objects, dg)
    if not len(f0):
        return None
    v1, f1 = world_mesh(others, dg)
    tree = BVHTree.FromPolygons(np.concatenate((v0, v1)).tolist(), np.concatenate((f0, f1 + len(v0))).tolist(), all_triangles=True)
    nf = len(f0)
    lo, hi = v0.min(0), v0.max(0)
    x0, x1, y0, y1 = bounds or (lo[0] - res, hi[0] + res, lo[1] - res, hi[1] + res)
    x0, x1, y0, y1 = max(x0, lo[0] - res), min(x1, hi[0] + res), max(y0, lo[1] - res), min(y1, hi[1] + res)
    nx, ny = int(math.ceil((x1 - x0) / res)), int(math.ceil((y1 - y0) / res))
    if nx <= 0 or ny <= 0:
        return None
    if nx * ny > maximum:
        raise ValueError(f"升目が多すぎます（{nx} × {ny}）。升の大きさを大きくするか、範囲を狭くしてください")

    # 物のある升だけを調べる: 三角形の囲みを升目に塗る
    tri = v0[f0]
    a = np.clip(((tri.min(1)[:, :2] - (x0, y0)) / res - 0.5).astype(int), 0, (nx - 1, ny - 1))
    b = np.clip(((tri.max(1)[:, :2] - (x0, y0)) / res + 0.5).astype(int), 0, (nx - 1, ny - 1))
    acc = np.zeros((ny + 1, nx + 1), np.int32)
    np.add.at(acc, (a[:, 1], a[:, 0]), 1)
    np.add.at(acc, (b[:, 1] + 1, b[:, 0] + 1), 1)
    np.add.at(acc, (a[:, 1], b[:, 0] + 1), -1)
    np.add.at(acc, (b[:, 1] + 1, a[:, 0]), -1)
    jj, ii = np.nonzero(acc.cumsum(0).cumsum(1)[:ny, :nx] > 0)

    top = float(max(hi[2], v1[:, 2].max() if len(v1) else hi[2])) + 1.0
    down, cmin = Vector((0, 0, -1)), math.cos(math.radians(slope))
    # 雪の降ってくる向き（真上のまわりに一様）
    cone = []
    for k in range(rays):
        r, t = math.sin(math.radians(wind)) * math.sqrt((k + 0.5) / rays), k * 2.39996
        cone.append(Vector((r * math.cos(t), r * math.sin(t), math.sqrt(1 - r * r))))
    cols, C = {}, []      # 升（番号）→ その升の段。段は (x の番号, y の番号, 高さ, 積もる割合。積もらない面は −1)
    for i, j in zip(ii.tolist(), jj.tolist()):
        x, y, z = x0 + (i + 0.5) * res, y0 + (j + 0.5) * res, top
        ids = []
        for _ in range(16):
            p, n, f, _d = tree.ray_cast(Vector((x, y, z)), down)
            if p is None:
                break
            z = p.z - 1e-4
            # 面の裏表は当てにしない: 上から当たった面のうち、すぐ上が開いているもの
            nz = abs(n.z)
            e = -1.0
            if f < nf and nz > cmin:
                e = 0.0
                o = p + Vector((0, 0, 2e-3))
                for d in cone:
                    if tree.ray_cast(o, d)[0] is None:
                        e += 1.0 / rays
                e *= min((nz - cmin) / max(0.35 * (1 - cmin), 1e-3), 1.0)
                if e <= 0.02:
                    e = -1.0
            ids.append(len(C))
            C.append((i, j, p.z, e))
        if ids:
            cols[j * nx + i] = ids
    if not C:
        return None
    C = np.array(C)
    I, J, Z, E = C[:, 0].astype(int), C[:, 1].astype(int), C[:, 2], C[:, 3]
    N = len(C)
    key = J * nx + I
    order = np.lexsort((Z, key))
    ks = key[order]
    gap = max(0.6 * depth, 2.0 * res)

    def match(zq, i, j, ok):
        """升 (i, j) の段のうち、高さ zq に一番近いもの（gap より離れていれば −1）と、ここより高い面（壁や石の横腹）があるか"""
        q = j * nx + i
        q = np.where((i >= 0) & (i < nx) & (j >= 0) & (j < ny), q, -1)
        s, e = np.searchsorted(ks, q, "left"), np.searchsorted(ks, q, "right")
        best, bd, above = np.full(len(q), -1), np.full(len(q), gap), np.zeros(len(q), bool)
        for k in range(16):
            u = s + k
            m = u < e
            if not m.any():
                break
            c = order[np.minimum(u, N - 1)]
            dz = np.abs(Z[c] - zq)
            above |= m & (Z[c] > zq + 0.2 * res)
            t = m & ok[c] & (dz < bd)
            best[t], bd[t] = c[t], dz[t]
        return best, above

    ok = E > 0
    nb = np.full((8, N), -1)
    wall = np.zeros((8, N), bool)
    for k, (dx, dy) in enumerate(NB):
        nb[k], wall[k] = match(Z, I + dx, J + dy, ok)
    for k in range(8):
        # 互いに一番近いものだけをつなぐ
        m = nb[k] >= 0
        back = np.full(N, -1)
        back[m] = nb[OPP[k]][nb[k][m]]
        nb[k][back != np.arange(N)] = -1

    # 光線の本数で段々になる「積もる割合」を、つながった隣とならす
    for _ in range(4):
        a, c = np.maximum(E, 0.0), np.ones(N)
        for k in range(4):
            m = nb[k] >= 0
            a[m] += E[nb[k][m]]
            c[m] += 1
        E = np.where(ok, a / c, E)

    # 端からの距離。隣に面がなく、落ちこんでいる所が端（壁や石に寄りかかる所は端ではない）
    dist = np.full(N, 1e9)
    for k in range(4):
        dist[ok & (nb[k] < 0) & ~wall[k]] = 0.5 * res
    R = 1.3 * depth
    for _ in range(int(math.ceil(R / res)) + 1):
        for k, (dx, dy) in enumerate(NB):
            m = nb[k] >= 0
            dist[m] = np.minimum(dist[m], dist[nb[k][m]] + res * math.hypot(dx, dy))
    t = np.clip(dist / R, 0.0, 1.0)
    h = depth * np.maximum(E, 0.0) * np.sqrt(1.0 - (1.0 - t) ** 2)
    X, Y = x0 + (I + 0.5) * res, y0 + (J + 0.5) * res
    if mura > 0.0:
        s = 1.0 / mura_size
        w = np.array([noise.noise((x * s + seed, y * s, z * 0.3 * s)) + 0.4 * noise.noise((x * 3.1 * s, y * 3.1 * s + seed, 5.0)) for x, y, z in zip(X.tolist(), Y.tolist(), Z.tolist())])
        h *= np.maximum(1.0 + 1.6 * mura * w, 0.1)

    # 上の面をならす（つながった隣との平均）。下の面より沈まないように、厚さの 3 割は残す
    T = Z + h
    for _ in range(int(round(2.0 * (0.5 * depth / res) ** 2))):
        s, c = T.copy(), np.ones(N)
        for k in range(4):
            m = nb[k] >= 0
            s[m] += T[nb[k][m]]
            c[m] += 1
        T = np.where(dist > res, np.maximum(s / c, Z + 0.3 * h), T)      # 端の丸みは残す
    use = ok & (h > max(least, 1e-5))

    # 壁や石に寄りかかる所は、1 升だけ中へのばして、すき間をなくす
    ext = {}
    EX = []
    for k in range(8):
        dx, dy = NB[k]
        for c in np.nonzero(use & (nb[k] < 0) & wall[k])[0].tolist():
            q = (int(J[c]) + dy) * nx + int(I[c]) + dx
            z = float(Z[c])
            for e in ext.setdefault(q, []):
                if abs(EX[e][3] - z) < gap:
                    EX[e][2] += T[c]
                    EX[e][4] += 1
                    nb[k][c] = N + e
                    break
            else:
                ext[q].append(len(EX))
                nb[k][c] = N + len(EX)
                EX.append([X[c] + dx * res, Y[c] + dy * res, T[c], z, 1])
    if EX:
        ex = np.array(EX)
        X, Y, T = np.concatenate((X, ex[:, 0])), np.concatenate((Y, ex[:, 1])), np.concatenate((T, ex[:, 2] / ex[:, 4]))
        Z = np.concatenate((Z, ex[:, 3]))
        use = np.concatenate((use, np.ones(len(ex), bool)))

    # 面: 升 c と、右・上・右上の 4 つがそろった所。のばした頂点どうしは、その升の番号で引く
    at = {}
    for q, es in ext.items():
        for e in es:
            at.setdefault(q, []).append((N + e, EX[e][3]))

    def find(q, z):
        best, bd = -1, gap
        for c in cols.get(q, ()):
            if use[c] and abs(Z[c] - z) < bd:
                best, bd = c, abs(Z[c] - z)
        if best < 0:
            for c, zz in at.get(q, ()):
                if abs(zz - z) < bd:
                    best, bd = c, abs(zz - z)
        return best

    faces = []
    starts = [(int(c), int(J[c]) * nx + int(I[c]), float(Z[c])) for c in np.nonzero(use[:N])[0]] + [(N + e, q, EX[e][3]) for q, es in ext.items() for e in es]
    for c, q, z in starts:
        r, u = find(q + 1, z), find(q + nx, z)
        if r < 0 or u < 0:
            continue
        d = find(q + nx + 1, z)
        if d < 0 or find(q, float(Z[d])) != c or (c >= N and r >= N and u >= N and d >= N):
            continue
        faces.append((c, r, d, u))
    if not faces:
        return None
    # ほんの数升だけの切れはしは捨てる
    par = list(range(len(X)))

    def root(a):
        while par[a] != a:
            par[a] = par[par[a]]
            a = par[a]
        return a

    for f in faces:
        for c in f[1:]:
            par[root(c)] = root(f[0])
    num = {}
    for f in faces:
        num[root(f[0])] = num.get(root(f[0]), 0) + 1
    faces = [f for f in faces if num[root(f[0])] >= 8]
    if not faces:
        return None
    # 縁から下の面まで、側面を下ろす
    count = {}
    for f in faces:
        for a, b in zip(f, f[1:] + f[:1]):
            count[(a, b)] = count.get((a, b), 0) + 1
    base, side = {}, []
    P = list(zip(X.tolist(), Y.tolist(), T.tolist()))
    for a, b in count:
        if (b, a) not in count:
            for c in (a, b):
                if c not in base:
                    base[c] = len(P)
                    P.append((P[c][0], P[c][1], float(Z[c]) - 0.15 * res))
            side.append((b, a, base[a], base[b]))
    # 縁の升目の段々をならす（縁の頂点を、縁に沿った両隣と平均する）
    adj = {}
    for a, b, _, _ in side:
        adj.setdefault(a, []).append(b)
        adj.setdefault(b, []).append(a)
    # 下の端の高さ（4 つ目の数）も一緒にならす
    F = {c: (*P[c], P[base[c]][2]) for c in adj}
    Q = {c: F[c] for c in adj if c < N and len(adj[c]) == 2}
    for _ in range(6):
        Q = {c: tuple(0.5 * Q[c][k] + 0.25 * (Q.get(adj[c][0], F[adj[c][0]])[k] + Q.get(adj[c][1], F[adj[c][1]])[k]) for k in range(4)) for c in Q}
    for c, q in Q.items():
        P[c] = q[:3]
        P[base[c]] = (q[0], q[1], min(q[3], q[2] - 0.15 * res))
    faces += side
    used = np.zeros(len(P), bool)
    for f in faces:
        for c in f:
            used[c] = True
    new = np.cumsum(used) - 1
    org = Vector((0.5 * (x0 + x1), 0.5 * (y0 + y1), float(lo[2])))
    me = bpy.data.meshes.new(name)
    me.from_pydata([(p[0] - org.x, p[1] - org.y, p[2] - org.z) for p, u in zip(P, used) if u], [], [tuple(int(new[c]) for c in f) for f in faces])
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    if material:
        me.materials.append(material)
    me.update()
    o = bpy.data.objects.new(name, me)
    o.location = org
    (collection or bpy.context.scene.collection).objects.link(o)
    return o


def yuki_material(name="Yuki", **kw):
    """雪のマテリアル（全体が雪）を作る。kw はマテリアルの設定（yuki_*）"""
    m = bpy.data.materials.new(name)
    if m.node_tree is None:
        m.use_nodes = True
    b = next(n for n in m.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    b.inputs["Base Color"].default_value = (0.95, 0.96, 0.97, 1)
    b.inputs["Roughness"].default_value = 0.8
    m.diffuse_color = (0.95, 0.96, 0.97, 1)
    g = m.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), "use_yuki": True, "yuki_mode": 0, **kw}
    return m
