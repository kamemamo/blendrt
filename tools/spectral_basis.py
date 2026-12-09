# スペクトルレンダリング（段階 32）の基底のスペクトルを求める。
# RGB (r, g, b) → スペクトル r·B_r(λ) + g·B_g(λ) + b·B_b(λ)（Mallett & Yuksel 2019 の形）。基底は
#   - 0 ≤ B_c(λ) ≤ 1、B_r + B_g + B_b = 1（白 (1, 1, 1) は平らな 1、どの色も反射率が 1 を超えない）
#   - B_c をシェーダーと同じ色の重み w(λ)（CIE 1931 の Wyman ほか 2013 の近似 → 線形 sRGB、平らなスペクトルで
#     (1, 1, 1) になるよう各チャンネルを割る）で RGB に戻すと、ちょうど c の単位ベクトル
# を満たし、波長について一番なめらかなもの（隣り合う値の差の 2 乗の和が最小）を ADMM で求める。
# 使い方: Blender の Python（numpy が要る）で  python3 tools/spectral_basis.py
import numpy as np

L0, L1, STEP = 380.0, 720.0, 5.0
N = int((L1 - L0) / STEP) + 1          # 表の点の数（69）
nodes = L0 + STEP * np.arange(N)


def lobe(x, m, s1, s2):
    t = (x - m) / np.where(x < m, s1, s2)
    return np.exp(-0.5 * t * t)


def cmf(lam):
    X = 1.056 * lobe(lam, 599.8, 37.9, 31.0) + 0.362 * lobe(lam, 442.0, 16.0, 26.7) - 0.065 * lobe(lam, 501.1, 20.4, 26.2)
    Y = 0.821 * lobe(lam, 568.8, 46.9, 40.5) + 0.286 * lobe(lam, 530.9, 16.3, 31.1)
    Z = 1.217 * lobe(lam, 437.0, 11.8, 36.0) + 0.681 * lobe(lam, 459.0, 26.0, 13.8)
    return np.stack([X, Y, Z], -1)


M = np.array([[3.2406, -1.5372, -0.4986], [-0.9689, 1.8758, 0.0415], [0.0557, -0.2040, 1.0570]])
fine = np.linspace(L0, L1, 34001)       # 0.01 nm 刻みで積分する
dl = fine[1] - fine[0]
tw = np.full(fine.size, dl); tw[0] = tw[-1] = dl / 2   # 台形則の重み
w_raw = cmf(fine) @ M.T                 # (fine, 3) 線形 sRGB（負もそのまま）
kw = 1.0 / ((w_raw * tw[:, None]).sum(0) / (L1 - L0))  # 平らなスペクトル（1）→ (1, 1, 1)
w = w_raw * kw

# 折れ線の基底 hat_j（表の点 j で 1）と w_k の積分 / (L1 − L0)
hat = np.clip(1.0 - np.abs((fine[:, None] - nodes[None, :]) / STEP), 0.0, None)   # (fine, N)
A = (hat * tw[:, None]).T @ w / (L1 - L0)   # (N, 3): A[j, k] = ∫ hat_j w_k / 340

# 変数 x = [B_r(0..N), B_g, B_b]
nv = 3 * N
rows, rhs = [], []
for j in range(N):                       # 和が 1
    r = np.zeros(nv); r[j] = r[N + j] = r[2 * N + j] = 1.0
    rows.append(r); rhs.append(1.0)
for c in range(2):                       # B_r, B_g を RGB に戻すと単位ベクトル（B_b は和から決まる）
    for k in range(3):
        r = np.zeros(nv); r[c * N:(c + 1) * N] = A[:, k]
        rows.append(r); rhs.append(1.0 if c == k else 0.0)
E = np.array(rows); e = np.array(rhs)

D = np.diff(np.eye(N), axis=0)
Q = np.kron(np.eye(3), D.T @ D) + 1e-9 * np.eye(nv)
rho = 1.0
K = np.block([[Q + rho * np.eye(nv), E.T], [E, np.zeros((E.shape[0], E.shape[0]))]])
Kinv = np.linalg.inv(K)
x = np.full(nv, 1.0 / 3.0); z = x.copy(); u = np.zeros(nv)
for it in range(200000):
    sol = Kinv @ np.concatenate([rho * (z - u), e])
    x = sol[:nv]
    z_old = z
    z = np.clip(x + u, 0.0, 1.0)
    u += x - z
    if it % 1000 == 0:
        pr, du = np.abs(x - z).max(), rho * np.abs(z - z_old).max()
        if pr < 1e-10 and du < 1e-10:
            break
B = z.reshape(3, N).T                    # (N, 3) 表の点ごとの (B_r, B_g, B_b)

# 確かめる: 各基底を RGB に戻す（細かい格子で、折れ線の補間のまま）
Bf = hat @ B                             # (fine, 3)
back = (Bf[:, :, None] * w[:, None, :] * tw[:, None, None]).sum(0) / (L1 - L0)   # back[c, k]
print("# 反復", it, " 最小", B.min(), " 最大", B.max(), " 和の誤差", np.abs(B.sum(1) - 1).max())
print("# 基底を RGB に戻した値（行 = 基底）\n#", np.array2string(back, precision=6).replace("\n", "\n# "))
print("# w の正規化", ", ".join(f"{v:.8f}" for v in kw))
print(f"// {L0:.0f}〜{L1:.0f} nm を {STEP:.0f} nm ごと（{N} 点）。tools/spectral_basis.py で作った")
print(f"constant float3 SPEC_BASIS[{N}] = {{")
for j in range(N):
    print("    float3(" + ", ".join(f"{v:.6f}f" for v in B[j]) + "),")
print("};")
