// blendrt パストレーサー本体（Metal Shading Language）
//
// 1 回のディスパッチで全ピクセルを 1 サンプルずつ追跡し、結果を累積バッファに足す。
// 交差判定は Metal のレイトレーシング API（M3 以降はハードウェア RT）を使う。
//
// 構成:
//   - サンプリング: Owen スクランブル付き Sobol（Burley 2020）
//   - BSDF: Principled 風（拡散 + GGX 誘電体反射 + 金属 + GGX ガラス + コート）
//   - 光源: 点/スポット（球）, サン（円錐）, エリア（矩形/楕円）, 発光メッシュ, 環境マップ
//   - 光源サンプリングと BSDF サンプリングを多重重点サンプリング（パワーヒューリスティック）で合成

#include <metal_stdlib>
#include <metal_raytracing>
using namespace metal;
using namespace raytracing;

constant float PI = 3.14159265358979f;
constant float INV_PI = 0.31830988618379f;
constant float ALPHA_MIN = 1e-4f;

// ---------------------------------------------------------------------------
// GPU 構造体（Rust 側 gpu.rs と同じ並び。すべて 16 バイト単位）
// ---------------------------------------------------------------------------
struct Uniforms {
    float4 cam_pos;      // xyz 位置
    float4 cam_right;    // xyz 右方向 × 画面半幅（透視: tan, 平行: ワールド長）
    float4 cam_up;       // xyz 上方向 × 画面半高
    float4 cam_fwd;      // xyz 前方向, w = ニアクリップ
    float4 cam_shift;    // xy シフト（画面空間）, z 平行投影フラグ, w 絞り半径
    float4 cam_focus;    // x フォーカス距離
    uint4  dims;         // x 幅, y 高さ, z サンプル番号, w ライト数
    uint4  bounces;      // x 全体, y 拡散, z 光沢, w 透過
    uint4  misc;         // x 透明バウンス, y 環境テクスチャ+1, z 発光三角形数, w フラグ(bit0 アルファあり)
    float4 world;        // rgb ワールド色×強さ, w 環境の Z 回転
    float4 clampv;       // x 直接光クランプ, y 間接光クランプ, z フィルタ幅, w 1/Filter Glossy（0 = 無効）
    uint4  env;          // x 重点マップ幅, y 高さ, z 重点マップあり
    uint4  win;          // x, y 描く窓の左上（全体の画素）, z, w 全体の幅・高さ
    float4 film;         // x ミストの開始, y 1/ミストの深さ, z ミストの減衰の指数, w アルファの閾値
    uint4  pass;         // x フラグ（bit0 透過フィルム, bit1 データパス）
    float4 fog;          // 霧: x 濃さ（1/m, 0 = なし）, y 範囲（カメラからの半径）, z 前方散乱 g, w すべてのガラスに足す分散
    float4 fog_color;    // 霧の色（散乱の割合）
    float4 lens;         // x 絞りの羽根の数（0 = 円）, y 羽根の回転, z 1/縦横比, w 猫目ボケの強さ
};

struct GMaterial {
    float4 base;        // rgb ベースカラー, w メタリック
    float4 p0;          // x ラフネス, y IOR, z 透過, w アルファ
    float4 spec;        // rgb スペキュラーティント, w スペキュラーレベル
    float4 coat;        // rgb コートティント, w コートの重み
    float4 p1;          // x コートラフネス, y コート IOR, z シーン, w ノーマル強さ
    float4 emission;    // rgb 発光（色×強さ）
    int4   tex0;        // ベースカラー, メタリック, ラフネス, アルファ のテクスチャ番号（-1 なし）
    int4   tex1;        // 発光, ノーマルマップ, パスインデックス, フラグ(bit0 アルファあり, bit1 発光)
    int4   chan;        // 上の 4 つのテクスチャチャンネル（0 カラー, 1 アルファ）
    uint4  reg0;        // ノードプログラムの値（0xffffffff = 使わない）: ベースカラー, メタリック, ラフネス, アルファ
    uint4  reg1;        // 発光, 法線, 透過, -
    uint4  prog;        // x 命令の先頭, y 命令数（0 = プログラムなし）, z 定数の先頭, w フラグ
};

struct GTexture {
    uint4 info;         // x オフセット(テクセル), y 幅, z 高さ, w フラグ(bit0 HDR, bit1 sRGB, bit2 最近傍, bit4-6 拡張モード)
};

struct GLight {
    float4 pos;         // xyz 位置, w 種類 (0 点, 1 サン, 2 スポット, 3 エリア)
    float4 dir;         // xyz 照射方向, w 半径
    float4 u;           // xyz U 軸（全長）, w 楕円フラグ
    float4 v;           // xyz V 軸（全長）, w 面積
    float4 strength;    // rgb 放射輝度（球・エリア・サン）または放射強度（半径 0 の点）
    float4 spot;        // x cos(スポット半角), y スポットのぼかし幅, z cos(サン半角), w 未使用
};

struct Hit {
    float3 p;
    float3 ng;      // 幾何法線（三角形の表向き）
    float3 ns;      // シェーディング法線
    float2 uv;
    float4 tangent;
    uint   inst;    // インスタンス番号
    uint   tri;     // 形状の中の三角形番号
    uint   mat;
};

// 1 つの形状（ローカル座標、三角形のコーナーごと）
struct GMesh {
    device const packed_float3* pos;
    device const packed_float3* nrm;
    device const float2*        uv;
    device const float4*        tan;
    device const uint*          slot;   // 三角形ごとのマテリアルスロット
    device const uint*          src;    // 三角形ごとの元のオブジェクト（flags bit0 のときだけ）
                                        // 合わせた形状（flags bit1）では、三角形ごとの（メンバー番号, 元の三角形番号）
    uint ntri;
    uint flags;
};

// Texture Coordinate / Object Info が使うオブジェクトの情報
struct GObject {
    float4 m0, m1, m2;   // ローカル → ワールド（行）
    float4 i0, i1, i2;   // ワールド → ローカル（行）
    float4 gmul;         // xyz Generated の倍率, w Random
    float4 gsub;         // xyz Generated の引く量
    float4 pass;         // x パスインデックス, y UV マップあり（1 / 0）
};

// 形状を置くインスタンス
struct GInstance {
    float4 m0, m1, m2;   // ローカル → ワールド（行）
    float4 n0, n1, n2;   // 法線の変換（逆転置 × 行列式の符号。行）
    uint4  info;         // x 形状番号, y スロット表の先頭, z スロット数, w フラグ(bit0 鏡像, bit1 合わせた形状)
                         // 合わせた形状では y = メンバーの先頭のインスタンス番号
    uint4  emit;         // x 発光三角形の pdf 表の先頭（0xffffffff = 発光なし）
};

struct Scene {
    device const GMesh*         meshes;
    device const GInstance*     insts;      // emit.y = オブジェクト（GObject）の番号
    device const uint*          slot_mat;   // スロット → マテリアル番号
    device const GMaterial*     mats;
    device const GTexture*      texs;
    device const uint*          ldr;
    device const half4*         hdr;
    device const GLight*        lights;
    device const uint2*         emit_list;  // 発光三角形（インスタンス番号, 三角形番号）
    device const float*         emit_cdf;
    device const float*         emit_pdf;   // 面積あたりの選ぶ確率（インスタンスごとの表）
    device const float*         env_marg;
    device const float*         env_cond;
    device const float*         env_pdf;
    device const float*         filter_tab;
    device const uint*          prog_code;  // ノードプログラムの命令（16 個ずつ）
    device const float4*        prog_consts;
    device const GObject*       objects;
};

// ---------------------------------------------------------------------------
// 乱数: Owen スクランブル付き Sobol 2 次元
// ---------------------------------------------------------------------------
inline uint hash_u(uint x) {
    x ^= x >> 16; x *= 0x7feb352du; x ^= x >> 15; x *= 0x846ca68bu; x ^= x >> 16;
    return x;
}
inline uint hash_combine(uint seed, uint v) {
    return seed ^ (v + 0x9e3779b9u + (seed << 6) + (seed >> 2));
}
inline uint lk_permute(uint x, uint seed) {
    x += seed;
    x ^= x * 0x6c50b47cu;
    x ^= x * 0xb82f1e52u;
    x ^= x * 0xc7afe638u;
    x ^= x * 0x8d22f6e6u;
    return x;
}
inline uint nested_scramble(uint x, uint seed) {
    x = reverse_bits(x);
    x = lk_permute(x, seed);
    return reverse_bits(x);
}
inline uint2 sobol2(uint index) {
    uint x = reverse_bits(index);
    uint y = 0;
    uint v = 1u << 31;
    for (uint i = index; i != 0; i >>= 1) {
        if (i & 1u) y ^= v;
        v ^= v >> 1;
    }
    return uint2(x, y);
}

struct Sampler {
    uint pixel_seed;
    uint index;
    uint dim;
    float2 next() {
        uint seed = hash_u(hash_combine(pixel_seed, dim++));
        uint i = nested_scramble(index, seed);
        uint2 p = sobol2(i);
        p.x = nested_scramble(p.x, hash_u(seed ^ 0xa511e9b3u));
        p.y = nested_scramble(p.y, hash_u(seed ^ 0x63d83595u));
        return min(float2(p >> 8) * (1.0f / 16777216.0f), float2(0.99999994f));
    }
};

// ---------------------------------------------------------------------------
// 補助
// ---------------------------------------------------------------------------
inline float luminance(float3 c) { return dot(c, float3(0.2126f, 0.7152f, 0.0722f)); }
inline float max3(float3 c) { return max(c.x, max(c.y, c.z)); }
inline float sqr(float x) { return x * x; }

inline void make_frame(float3 n, thread float3& t, thread float3& b) {
    float s = n.z >= 0.0f ? 1.0f : -1.0f;
    float a = -1.0f / (s + n.z);
    float c = n.x * n.y * a;
    t = float3(1.0f + s * n.x * n.x * a, s * c, -s * n.x);
    b = float3(c, s + n.y * n.y * a, -n.y);
}

// 自己交差を避けるレイ原点のずらし（Wächter & Binder 2019）
inline float3 offset_ray(float3 p, float3 n) {
    const float origin = 1.0f / 32.0f;
    const float float_scale = 1.0f / 65536.0f;
    const float int_scale = 256.0f;
    int3 of_i = int3(int_scale * n);
    float3 p_i = as_type<float3>(as_type<int3>(p) + select(of_i, -of_i, p < 0.0f));
    return select(p_i, p + float_scale * n, abs(p) < origin);
}

inline float power_heuristic(float a, float b) {
    float a2 = a * a, b2 = b * b;
    if (isinf(a2)) return 1.0f;
    return a2 / max(a2 + b2, 1e-30f);
}

inline float3 sample_cone(float2 u, float cos_max, float3 axis) {
    float cos_t = 1.0f - u.x * (1.0f - cos_max);
    float sin_t = sqrt(max(0.0f, 1.0f - cos_t * cos_t));
    float phi = 2.0f * PI * u.y;
    float3 t, b;
    make_frame(axis, t, b);
    return normalize(t * (cos(phi) * sin_t) + b * (sin(phi) * sin_t) + axis * cos_t);
}

inline float2 sample_disk(float2 u) {
    float2 o = 2.0f * u - 1.0f;
    if (o.x == 0.0f && o.y == 0.0f) return float2(0.0f);
    float r, th;
    if (abs(o.x) > abs(o.y)) { r = o.x; th = (PI / 4.0f) * (o.y / o.x); }
    else { r = o.y; th = PI / 2.0f - (PI / 4.0f) * (o.x / o.y); }
    return r * float2(cos(th), sin(th));
}

// ---------------------------------------------------------------------------
// テクスチャ
// ---------------------------------------------------------------------------
inline float srgb_to_linear(float c) {
    return c <= 0.04045f ? c / 12.92f : pow((c + 0.055f) / 1.055f, 2.4f);
}

inline int wrap_coord(int i, int n, uint mode, thread bool& outside) {
    switch (mode) {
        case 1: return clamp(i, 0, n - 1);                       // extend
        case 2: if (i < 0 || i >= n) outside = true; return clamp(i, 0, n - 1); // clip
        case 3: { int p = i % (2 * n); if (p < 0) p += 2 * n; return p < n ? p : 2 * n - 1 - p; } // mirror
        default: { int p = i % n; return p < 0 ? p + n : p; }      // repeat
    }
}

inline float4 tex_fetch(constant Scene& s, GTexture t, int x, int y) {
    uint idx = t.info.x + uint(y) * t.info.y + uint(x);
    if (t.info.w & 1u) {
        return float4(s.hdr[idx]);
    }
    uint p = s.ldr[idx];
    float4 c = float4(float(p & 0xffu), float((p >> 8) & 0xffu), float((p >> 16) & 0xffu), float(p >> 24)) * (1.0f / 255.0f);
    if (t.info.w & 2u) {
        c.x = srgb_to_linear(c.x); c.y = srgb_to_linear(c.y); c.z = srgb_to_linear(c.z);
    }
    return c;
}

// mode 4 = 環境マップ用（横は繰り返し、縦はクランプ）
inline float4 tex_sample_mode(constant Scene& s, int ti, float2 uv, uint mode) {
    GTexture t = s.texs[ti];
    int w = int(t.info.y), h = int(t.info.z);
    float fx = uv.x * float(w);
    float fy = (1.0f - uv.y) * float(h);   // Blender の UV は左下原点、画像データは上から
    bool outside = false;
    uint xm = mode == 4 ? 0u : mode;
    uint ym = mode == 4 ? 1u : mode;
    if (t.info.w & 4u) {
        int x = wrap_coord(int(floor(fx)), w, xm, outside);
        int y = wrap_coord(int(floor(fy)), h, ym, outside);
        float4 c = tex_fetch(s, t, x, y);
        return outside ? float4(0.0f) : c;
    }
    fx -= 0.5f; fy -= 0.5f;
    float x0f = floor(fx), y0f = floor(fy);
    float ax = fx - x0f, ay = fy - y0f;
    int x0 = wrap_coord(int(x0f), w, xm, outside), x1 = wrap_coord(int(x0f) + 1, w, xm, outside);
    int y0 = wrap_coord(int(y0f), h, ym, outside), y1 = wrap_coord(int(y0f) + 1, h, ym, outside);
    if (outside && mode == 2) return float4(0.0f);
    float4 c00 = tex_fetch(s, t, x0, y0), c10 = tex_fetch(s, t, x1, y0);
    float4 c01 = tex_fetch(s, t, x0, y1), c11 = tex_fetch(s, t, x1, y1);
    return mix(mix(c00, c10, ax), mix(c01, c11, ax), ay);
}

inline float4 tex_sample(constant Scene& s, int ti, float2 uv) {
    uint mode = (s.texs[ti].info.w >> 4) & 7u;
    return tex_sample_mode(s, ti, uv, mode);
}

inline float tex_scalar(constant Scene& s, int ti, int ch, float2 uv) {
    float4 c = tex_sample(s, ti, uv);
    return ch == 1 ? c.w : luminance(c.xyz);
}

// ---------------------------------------------------------------------------
// 環境
// ---------------------------------------------------------------------------
inline float3 rotate_z(float3 d, float a) {
    float c = cos(a), s = sin(a);
    return float3(c * d.x - s * d.y, s * d.x + c * d.y, d.z);
}

// Cycles の正距円筒マッピング
inline float2 dir_to_equirect(float3 d) {
    float u = 0.5f - atan2(d.y, d.x) * (0.5f * INV_PI);
    float v = 0.5f + asin(clamp(d.z, -1.0f, 1.0f)) * INV_PI;
    return float2(u - floor(u), v);
}
inline float3 equirect_to_dir(float2 uv) {
    float phi = (0.5f - uv.x) * 2.0f * PI;
    float th = (uv.y - 0.5f) * PI;
    return float3(cos(th) * cos(phi), cos(th) * sin(phi), sin(th));
}

inline float3 env_eval(constant Scene& s, constant Uniforms& U, float3 d) {
    if (U.misc.y == 0u) return U.world.xyz;
    float3 dl = rotate_z(d, -U.world.w);
    return tex_sample_mode(s, int(U.misc.y) - 1, dir_to_equirect(dl), 4u).xyz * U.world.xyz;
}

// 方向の立体角 pdf
inline float env_pdf(constant Scene& s, constant Uniforms& U, float3 d) {
    if (U.env.z == 0u) {
        return 1.0f / (4.0f * PI);
    }
    float3 dl = rotate_z(d, -U.world.w);
    float2 uv = dir_to_equirect(dl);
    uint w = U.env.x, h = U.env.y;
    uint x = min(uint(uv.x * float(w)), w - 1);
    uint y = min(uint((1.0f - uv.y) * float(h)), h - 1);
    float pdf_uv = s.env_pdf[y * w + x];
    float sin_t = cos((uv.y - 0.5f) * PI);
    if (sin_t <= 1e-6f) return 0.0f;
    return pdf_uv / (2.0f * PI * PI * sin_t);
}

inline uint upper_bound(device const float* cdf, uint n, float u) {
    // cdf[0..n] を二分探索して cdf[i] <= u < cdf[i+1] となる i
    uint lo = 0, hi = n;
    while (lo + 1 < hi) {
        uint mid = (lo + hi) >> 1;
        if (cdf[mid] <= u) lo = mid; else hi = mid;
    }
    return lo;
}

inline float3 env_sample(constant Scene& s, constant Uniforms& U, float2 u, thread float& pdf) {
    if (U.env.z == 0u) {
        float z = 1.0f - 2.0f * u.x;
        float r = sqrt(max(0.0f, 1.0f - z * z));
        float phi = 2.0f * PI * u.y;
        pdf = 1.0f / (4.0f * PI);
        return float3(r * cos(phi), r * sin(phi), z);
    }
    uint w = U.env.x, h = U.env.y;
    uint row = upper_bound(s.env_marg, h, u.y);
    device const float* cc = s.env_cond + row * (w + 1);
    uint col = upper_bound(cc, w, u.x);
    // 画素内で一様に
    float m0 = s.env_marg[row], m1 = s.env_marg[row + 1];
    float c0 = cc[col], c1 = cc[col + 1];
    float fy = (u.y - m0) / max(m1 - m0, 1e-12f);
    float fx = (u.x - c0) / max(c1 - c0, 1e-12f);
    float2 uv = float2((float(col) + fx) / float(w), 1.0f - (float(row) + fy) / float(h));
    float3 dl = equirect_to_dir(uv);
    float sin_t = cos((uv.y - 0.5f) * PI);
    float pdf_uv = s.env_pdf[row * w + col];
    pdf = sin_t > 1e-6f ? pdf_uv / (2.0f * PI * PI * sin_t) : 0.0f;
    return rotate_z(dl, U.world.w);
}

// ---------------------------------------------------------------------------
// マテリアル
// ---------------------------------------------------------------------------
struct Surf {
    float3 base;
    float  metallic;
    float  alpha_r;     // GGX α（ラフネス²）
    float  ior;
    float  trans;
    float  opacity;
    float3 spec_tint;
    float  spec_level;
    float3 coat_tint;
    float  coat_w;
    float  coat_alpha;
    float  coat_ior;
    float3 emission;
};

inline Surf eval_material(constant Scene& s, uint mi, float2 uv) {
    GMaterial m = s.mats[mi];
    Surf o;
    o.base = m.base.xyz;
    if (m.tex0.x >= 0) {
        float4 c = tex_sample(s, m.tex0.x, uv);
        o.base = m.chan.x == 1 ? float3(c.w) : c.xyz;
    }
    o.metallic = m.tex0.y >= 0 ? tex_scalar(s, m.tex0.y, m.chan.y, uv) : m.base.w;
    float r = m.tex0.z >= 0 ? tex_scalar(s, m.tex0.z, m.chan.z, uv) : m.p0.x;
    r = clamp(r, 0.0f, 1.0f);
    o.alpha_r = max(r * r, ALPHA_MIN);
    o.ior = max(m.p0.y, 1.0001f);
    o.trans = clamp(m.p0.z, 0.0f, 1.0f);
    o.opacity = m.tex0.w >= 0 ? tex_scalar(s, m.tex0.w, m.chan.w, uv) : m.p0.w;
    o.spec_tint = m.spec.xyz;
    o.spec_level = m.spec.w;
    o.coat_tint = m.coat.xyz;
    o.coat_w = clamp(m.coat.w, 0.0f, 1.0f);
    o.coat_alpha = max(sqr(clamp(m.p1.x, 0.0f, 1.0f)), ALPHA_MIN);
    o.coat_ior = max(m.p1.y, 1.0001f);
    o.emission = m.emission.xyz;
    if (m.tex1.x >= 0) {
        o.emission *= tex_sample(s, m.tex1.x, uv).xyz;
    }
    o.metallic = clamp(o.metallic, 0.0f, 1.0f);
    return o;
}

// @NODES@

// ---------------------------------------------------------------------------
// GGX（Trowbridge-Reitz）
// ---------------------------------------------------------------------------
inline float ggx_D(float3 m, float a) {
    // c2·(α²−1)+1 は α が小さいと float で 0 に潰れるので、sin² を直接使う
    float c2 = m.z * m.z;
    if (c2 <= 0.0f) return 0.0f;
    float a2 = a * a;
    float s2 = m.x * m.x + m.y * m.y;
    float d = s2 + c2 * a2;
    return a2 / (PI * d * d);
}
inline float ggx_lambda(float3 w, float a) {
    float c2 = w.z * w.z;
    float s2 = w.x * w.x + w.y * w.y;
    if (s2 <= 0.0f) return 0.0f;
    float t2 = s2 / max(c2, 1e-20f);
    return 0.5f * (sqrt(1.0f + a * a * t2) - 1.0f);
}
inline float ggx_G1(float3 w, float a) { return 1.0f / (1.0f + ggx_lambda(w, a)); }
inline float ggx_G(float3 wo, float3 wi, float a) { return 1.0f / (1.0f + ggx_lambda(wo, a) + ggx_lambda(wi, a)); }

// 可視法線分布 D_v(wo, m)
inline float ggx_Dv(float3 wo, float3 m, float a) {
    float c = abs(wo.z);
    if (c <= 0.0f) return 0.0f;
    return ggx_G1(wo, a) / c * ggx_D(m, a) * abs(dot(wo, m));
}

// 可視法線のサンプリング（球冠法, Dupuy & Benyoub 2023）
inline float3 ggx_sample_vndf(float3 wo, float a, float2 u) {
    float3 w = wo.z < 0.0f ? -wo : wo;
    float3 wh = normalize(float3(a * w.x, a * w.y, w.z));
    float phi = 2.0f * PI * u.x;
    float z = (1.0f - u.y) * (1.0f + wh.z) - wh.z;
    float sin_t = sqrt(clamp(1.0f - z * z, 0.0f, 1.0f));
    float3 c = float3(sin_t * cos(phi), sin_t * sin(phi), z);
    float3 h = c + wh;
    return normalize(float3(a * h.x, a * h.y, max(h.z, 1e-6f)));
}

inline float3 schlick(float3 f0, float c) {
    float m = clamp(1.0f - c, 0.0f, 1.0f);
    float m2 = m * m;
    return f0 + (1.0f - f0) * (m2 * m2 * m);
}

inline float fresnel_dielectric(float cos_i, float eta) {
    cos_i = clamp(cos_i, -1.0f, 1.0f);
    if (cos_i < 0.0f) { eta = 1.0f / eta; cos_i = -cos_i; }
    float sin2_t = (1.0f - cos_i * cos_i) / (eta * eta);
    if (sin2_t >= 1.0f) return 1.0f;
    float cos_t = sqrt(max(0.0f, 1.0f - sin2_t));
    float rpa = (eta * cos_i - cos_t) / (eta * cos_i + cos_t);
    float rpe = (cos_i - eta * cos_t) / (cos_i + eta * cos_t);
    return 0.5f * (rpa * rpa + rpe * rpe);
}

inline bool refract_dir(float3 wi, float3 n, float eta, thread float3& wt, thread float& etap) {
    float ci = dot(n, wi);
    if (ci < 0.0f) { eta = 1.0f / eta; ci = -ci; n = -n; }
    float s2i = max(0.0f, 1.0f - ci * ci);
    float s2t = s2i / (eta * eta);
    if (s2t >= 1.0f) return false;
    float ct = sqrt(1.0f - s2t);
    wt = -wi / eta + (ci / eta - ct) * n;
    etap = eta;
    return true;
}

// 多重散乱によるエネルギー損失の補正（Karis の近似から単散乱アルベドを求める）
inline float ggx_albedo(float nov, float a) {
    float rough = sqrt(a);
    float4 c0 = float4(-1.0f, -0.0275f, -0.572f, 0.022f);
    float4 c1 = float4(1.0f, 0.0425f, 1.04f, -0.04f);
    float4 r = rough * c0 + c1;
    float a004 = min(r.x * r.x, exp2(-9.28f * nov)) * r.x + r.y;
    float2 ab = float2(-1.04f, 1.04f) * a004 + r.zw;
    return clamp(ab.x + ab.y, 0.05f, 1.0f);
}
inline float3 ms_comp(float3 f0, float nov, float a) {
    float e = ggx_albedo(nov, a);
    return 1.0f + f0 * (1.0f / e - 1.0f);
}

// ---------------------------------------------------------------------------
// BSDF（ローカル座標: z = シェーディング法線。不透明ローブは wo 側に向けた法線）
// ---------------------------------------------------------------------------
enum Lobe { L_DIFFUSE = 0, L_SPEC = 1, L_METAL = 2, L_GLASS = 3, L_COAT = 4 };

struct BsdfCtx {
    float3 n;        // 不透明ローブ用（wo 側）
    float3 t, b;
    float3 n_out;    // ガラス用（外側を向く法線）
    float3 tg, bg;
    float3 ng;       // 幾何法線（wo 側）
    float  w[5];     // ローブの重み
    float  p[5];     // ローブの選択確率
    float3 f0_spec;
    float  eta;      // ガラスの相対屈折率
    float  coat_f0;
};

inline float3 to_local(float3 v, float3 t, float3 b, float3 n) { return float3(dot(v, t), dot(v, b), dot(v, n)); }
inline float3 to_world(float3 v, float3 t, float3 b, float3 n) { return t * v.x + b * v.y + n * v.z; }

// Cycles の ensure_valid_specular_reflection: 反射方向が面の下に潜らないよう法線を曲げる
inline float3 ensure_valid_reflection(float3 Ng, float3 I, float3 N) {
    float3 R = 2.0f * dot(N, I) * N - I;
    float Iz = dot(I, Ng);
    float threshold = min(0.9f * Iz, 0.01f);
    if (dot(Ng, R) >= threshold) return N;
    float NdotNg = dot(N, Ng);
    float3 X = N - NdotNg * Ng;
    float lx = length(X);
    if (lx < 1e-6f) return N;
    X /= lx;
    float Ix = dot(I, X);
    float a = Ix * Ix + Iz * Iz;
    float b = 2.0f * (a + Iz * threshold);
    float c = sqr(threshold + Iz);
    float disc = sqrt(max(0.0f, b * b - 4.0f * a * c));
    float Nz2 = Ix < 0.0f ? 0.25f * (b + disc) / a : 0.25f * (b - disc) / a;
    float Nx = sqrt(max(0.0f, 1.0f - Nz2));
    float Nz = sqrt(max(0.0f, Nz2));
    return normalize(Nx * X + Nz * Ng);
}

inline BsdfCtx bsdf_setup(Surf sf, float3 ns, float3 ng_front, float3 wo) {
    BsdfCtx c;
    bool front = dot(wo, ng_front) >= 0.0f;
    c.ng = front ? ng_front : -ng_front;
    // シェーディング法線を wo 側へ。wo より裏を向いていたら幾何法線に戻す
    float3 n = dot(ns, c.ng) < 0.0f ? -ns : ns;
    n = ensure_valid_reflection(c.ng, wo, n);
    if (dot(n, wo) <= 1e-4f) n = c.ng;
    c.n = n;
    make_frame(c.n, c.t, c.b);
    // ガラスは「外向き」の法線と、wo が外にあるかで向きを決める
    float3 nout = dot(ns, ng_front) < 0.0f ? -ns : ns;
    c.n_out = nout;
    make_frame(c.n_out, c.tg, c.bg);
    c.eta = sf.ior;

    float nov = max(dot(c.n, wo), 1e-4f);
    float f0d = sqr((sf.ior - 1.0f) / (sf.ior + 1.0f)) * 2.0f * sf.spec_level;
    c.f0_spec = min(float3(f0d) * sf.spec_tint, float3(1.0f));
    c.coat_f0 = sqr((sf.coat_ior - 1.0f) / (sf.coat_ior + 1.0f));
    float coat_f = sf.coat_w * (c.coat_f0 + (1.0f - c.coat_f0) * pow(1.0f - nov, 5.0f));
    float under = 1.0f - coat_f;

    float wm = sf.metallic;
    float wg = (1.0f - sf.metallic) * sf.trans;
    float wd = (1.0f - sf.metallic) * (1.0f - sf.trans);
    float fs = luminance(schlick(c.f0_spec, nov));
    c.w[L_DIFFUSE] = wd * (1.0f - fs) * under;
    c.w[L_SPEC] = wd * under;
    c.w[L_METAL] = wm * under;
    c.w[L_GLASS] = wg * under;
    c.w[L_COAT] = coat_f;

    float pd = c.w[L_DIFFUSE] * max(luminance(sf.base), 0.05f);
    float ps = c.w[L_SPEC] * max(fs, 0.02f);
    float pm = c.w[L_METAL] * max(luminance(sf.base), 0.1f);
    float pg = c.w[L_GLASS];
    float pc = c.w[L_COAT];
    float sum = pd + ps + pm + pg + pc;
    if (sum <= 0.0f) { pd = 1.0f; sum = 1.0f; }
    c.p[L_DIFFUSE] = pd / sum; c.p[L_SPEC] = ps / sum; c.p[L_METAL] = pm / sum;
    c.p[L_GLASS] = pg / sum; c.p[L_COAT] = pc / sum;
    return c;
}

// 評価: f（cos 項を含まない）と混合 pdf
inline float3 bsdf_eval(thread const BsdfCtx& c, Surf sf, float3 wo_w, float3 wi_w, thread float& pdf) {
    float3 f = 0.0f;
    pdf = 0.0f;
    bool refl_geo = dot(wi_w, c.ng) > 0.0f;   // 幾何的に同じ側か

    // 不透明ローブ
    float3 wo = to_local(wo_w, c.t, c.b, c.n);
    float3 wi = to_local(wi_w, c.t, c.b, c.n);
    if (refl_geo && wi.z > 0.0f && wo.z > 0.0f) {
        float3 h = normalize(wo + wi);
        float hov = max(dot(h, wo), 0.0f);
        if (c.p[L_DIFFUSE] > 0.0f) {
            f += c.w[L_DIFFUSE] * sf.base * INV_PI;
            pdf += c.p[L_DIFFUSE] * wi.z * INV_PI;
        }
        if (c.p[L_SPEC] > 0.0f || c.p[L_METAL] > 0.0f) {
            float a = sf.alpha_r;
            float D = ggx_D(h, a), G = ggx_G(wo, wi, a);
            float spec_pdf = ggx_Dv(wo, h, a) / (4.0f * max(hov, 1e-6f));
            float base_term = D * G / (4.0f * wo.z * wi.z);
            if (c.w[L_SPEC] > 0.0f) {
                float3 F = schlick(c.f0_spec, hov);
                f += c.w[L_SPEC] * F * base_term * ms_comp(c.f0_spec, wo.z, a);
            }
            if (c.w[L_METAL] > 0.0f) {
                float3 F = schlick(sf.base, hov);
                f += c.w[L_METAL] * F * base_term * ms_comp(sf.base, wo.z, a);
            }
            pdf += (c.p[L_SPEC] + c.p[L_METAL]) * spec_pdf;
        }
        if (c.p[L_COAT] > 0.0f) {
            float a = sf.coat_alpha;
            float D = ggx_D(h, a), G = ggx_G(wo, wi, a);
            float F = fresnel_dielectric(hov, sf.coat_ior);
            f += sf.coat_w * F * D * G / (4.0f * wo.z * wi.z);
            pdf += c.p[L_COAT] * ggx_Dv(wo, h, a) / (4.0f * max(hov, 1e-6f));
        }
        // コートの下の色付け
        f *= mix(float3(1.0f), sf.coat_tint, sf.coat_w);
    }

    // ガラス（GGX 誘電体 BSDF, Walter 2007 / PBRT v4）
    if (c.p[L_GLASS] > 0.0f) {
        float3 go = to_local(wo_w, c.tg, c.bg, c.n_out);
        float3 gi = to_local(wi_w, c.tg, c.bg, c.n_out);
        float a = sf.alpha_r;
        float co = go.z, ci = gi.z;
        if (co != 0.0f && ci != 0.0f) {
            bool reflect = co * ci > 0.0f;
            float etap = reflect ? 1.0f : (co > 0.0f ? c.eta : 1.0f / c.eta);
            float3 wm = normalize(gi * etap + go);
            if (wm.z < 0.0f) wm = -wm;
            bool ok = !(dot(wm, gi) * ci < 0.0f || dot(wm, go) * co < 0.0f);
            // 幾何法線との整合
            if (reflect != refl_geo) ok = false;
            if (ok && all(isfinite(wm))) {
                float F = fresnel_dielectric(dot(go, wm), c.eta);
                float R = F, T = 1.0f - F;
                if (reflect) {
                    float val = ggx_D(wm, a) * ggx_G(go, gi, a) * F / abs(4.0f * ci * co);
                    f += c.w[L_GLASS] * sf.spec_tint * val;
                    pdf += c.p[L_GLASS] * ggx_Dv(go, wm, a) / (4.0f * abs(dot(go, wm))) * R / (R + T);
                } else {
                    float denom = sqr(dot(gi, wm) + dot(go, wm) / etap) * ci * co;
                    float val = ggx_D(wm, a) * T * ggx_G(go, gi, a) * abs(dot(gi, wm) * dot(go, wm) / denom);
                    val /= sqr(etap);   // 放射輝度の輸送
                    f += c.w[L_GLASS] * sf.base * val;
                    float dwm = abs(dot(gi, wm)) / sqr(dot(gi, wm) + dot(go, wm) / etap);
                    pdf += c.p[L_GLASS] * ggx_Dv(go, wm, a) * dwm * T / (R + T);
                }
            }
        }
    }
    return f;
}

// サンプリング: 方向を返す。lobe に種類、pdf に混合 pdf、f に評価値
inline bool bsdf_sample(thread const BsdfCtx& c, Surf sf, float3 wo_w, float2 u, float ul,
                        thread float3& wi_w, thread float3& f, thread float& pdf, thread int& lobe) {
    // ローブ選択
    float acc = 0.0f;
    lobe = L_DIFFUSE;
    for (int i = 0; i < 5; i++) {
        acc += c.p[i];
        if (ul < acc) { lobe = i; break; }
        if (i == 4) lobe = 4;
    }
    while (c.p[lobe] <= 0.0f && lobe > 0) lobe--;

    if (lobe == L_GLASS) {
        float3 go = to_local(wo_w, c.tg, c.bg, c.n_out);
        if (go.z == 0.0f) return false;
        float a = sf.alpha_r;
        float3 wm = ggx_sample_vndf(go, a, u);
        float F = fresnel_dielectric(dot(go, wm), c.eta);
        // ul をローブ内で再利用して反射/屈折を選ぶ
        float lo = acc - c.p[L_GLASS];
        float uu = (ul - lo) / max(c.p[L_GLASS], 1e-8f);
        float3 gi;
        if (uu < F) {
            gi = reflect(-go, wm);
            if (gi.z * go.z <= 0.0f) return false;
        } else {
            float etap;
            if (!refract_dir(go, wm, c.eta, gi, etap)) return false;
            if (gi.z * go.z >= 0.0f) return false;
        }
        wi_w = normalize(to_world(gi, c.tg, c.bg, c.n_out));
    } else {
        float3 wo = to_local(wo_w, c.t, c.b, c.n);
        float3 wi;
        if (lobe == L_DIFFUSE) {
            float2 d = sample_disk(u);
            wi = float3(d, sqrt(max(0.0f, 1.0f - dot(d, d))));
        } else {
            float a = lobe == L_COAT ? sf.coat_alpha : sf.alpha_r;
            float3 h = ggx_sample_vndf(wo, a, u);
            wi = reflect(-wo, h);
        }
        if (wi.z <= 0.0f) return false;
        wi_w = normalize(to_world(wi, c.t, c.b, c.n));
    }
    f = bsdf_eval(c, sf, wo_w, wi_w, pdf);
    return pdf > 0.0f && max3(f) > 0.0f;
}

// ---------------------------------------------------------------------------
// 交差
// ---------------------------------------------------------------------------
// Inst = false（BLAS を直接たどる版）ではインスタンスは単位行列なので変換を省く
template <bool Inst>
inline float3 xf_point(device const GInstance& I, float3 p) {
    if (!Inst) return p;
    float4 q = float4(p, 1.0f);
    return float3(dot(I.m0, q), dot(I.m1, q), dot(I.m2, q));
}
template <bool Inst>
inline float3 xf_dir(device const GInstance& I, float3 v) {
    if (!Inst) return v;
    return float3(dot(I.m0.xyz, v), dot(I.m1.xyz, v), dot(I.m2.xyz, v));
}
template <bool Inst>
inline float3 xf_normal(device const GInstance& I, float3 n) {
    if (!Inst) return n;
    return float3(dot(I.n0.xyz, n), dot(I.n1.xyz, n), dot(I.n2.xyz, n));
}

// インスタンスの三角形のマテリアル番号
inline uint tri_material(constant Scene& s, device const GInstance& I, device const GMesh& M, uint t) {
    uint sl = min(M.slot[t], I.info.z - 1u);
    return s.slot_mat[I.info.y + sl];
}

// 発光三角形として選ばれる確率（面積あたり）
inline float emit_pdf_of(constant Scene& s, device const GInstance& I, uint t) {
    return I.emit.x == 0xffffffffu ? 0.0f : s.emit_pdf[I.emit.x + t];
}

template <bool Inst>
inline Hit make_hit(constant Scene& s, uint inst, uint t, float2 b) {
    Hit h;
    device const GInstance& I = s.insts[inst];
    device const GMesh& M = s.meshes[I.info.x];
    h.inst = inst;
    h.tri = t;
    h.mat = tri_material(s, I, M, t);
    float w0 = 1.0f - b.x - b.y;
    float3 p0 = xf_point<Inst>(I, float3(M.pos[3 * t]));
    float3 p1 = xf_point<Inst>(I, float3(M.pos[3 * t + 1]));
    float3 p2 = xf_point<Inst>(I, float3(M.pos[3 * t + 2]));
    h.p = p0 * w0 + p1 * b.x + p2 * b.y;
    // 鏡像のインスタンスは三角形の向きが裏返るので戻す
    float3 ng = cross(p1 - p0, p2 - p0);
    if (Inst && (I.info.w & 1u) != 0u) ng = -ng;
    float ln = length(ng);
    h.ng = ln > 0.0f ? ng / ln : float3(0.0f, 0.0f, 1.0f);
    float3 n = xf_normal<Inst>(I, float3(M.nrm[3 * t]) * w0 + float3(M.nrm[3 * t + 1]) * b.x + float3(M.nrm[3 * t + 2]) * b.y);
    float lnn = length(n);
    h.ns = lnn > 0.0f ? n / lnn : h.ng;
    h.uv = M.uv[3 * t] * w0 + M.uv[3 * t + 1] * b.x + M.uv[3 * t + 2] * b.y;
    float4 tl = M.tan[3 * t];
    float3 tw = xf_dir<Inst>(I, tl.xyz);
    float lt = length(tw);
    h.tangent = float4(lt > 0.0f ? tw / lt : float3(1.0f, 0.0f, 0.0f), tl.w);
    return h;
}

inline void apply_normal_map(constant Scene& s, thread Hit& h) {
    GMaterial m = s.mats[h.mat];
    if (m.tex1.y < 0 || m.reg1.y != OPD_NONE) return;
    float3 c = tex_sample(s, m.tex1.y, h.uv).xyz * 2.0f - 1.0f;
    float3 n = h.ns;
    float3 t = normalize(h.tangent.xyz - n * dot(n, h.tangent.xyz));
    float3 b = cross(n, t) * h.tangent.w;
    float3 nm = normalize(t * c.x + b * c.y + n * c.z);
    h.ns = normalize(mix(n, nm, m.p1.w));
}

// ノードプログラムに渡すパスの情報
struct PathInfo {
    uint   path;        // ShadeCtx.path と同じ
    float  ray_length;
    uint4  depth;       // x 全体, y 拡散, z 光沢, w 透明
    uint   trans_depth;
    float  foot;        // バンプ用の微分の大きさ（光線の広がり）
};

inline PathInfo shadow_path_info() {
    PathInfo pi;
    pi.path = 2u; pi.ray_length = 0.0f; pi.depth = 0u; pi.trans_depth = 0u; pi.foot = 0.0f;
    return pi;
}

// 当たった点で、ノードプログラムが読む情報を作る
template <bool Inst>
inline ShadeCtx make_ctx(constant Scene& s, thread const Hit& h, float3 wo, thread const PathInfo& pi, float bump_fw) {
    ShadeCtx C;
    device const GInstance& I = s.insts[h.inst];
    device const GMesh& M = s.meshes[I.info.x];
    bool back = dot(wo, h.ng) < 0.0f;
    C.P = h.p;
    C.backfacing = back ? 1u : 0u;
    C.Ng = back ? -h.ng : h.ng;
    C.N = back ? -h.ns : h.ns;
    C.I = wo;
    C.Ns = h.ns;
    C.T = h.tangent;
    C.uv = h.uv;
    C.obj = (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y;
    C.path = pi.path;
    C.ray_length = pi.ray_length;
    C.depth = pi.depth;
    C.trans_depth = pi.trans_depth;
    C.dPdx = 0.0f; C.dPdy = 0.0f; C.duvdx = 0.0f; C.duvdy = 0.0f;
    if (bump_fw > 0.0f) {
        // Cycles と同じく幾何法線の接平面に広がりの大きさの微分を作り、フィルタ幅だけずらす
        float3 a, b;
        orthonormals_c(C.Ng, a, b);
        float d = max(pi.foot, 1e-6f) * bump_fw;
        C.dPdx = a * d; C.dPdy = b * d;
        // UV の微分: 三角形の辺から位置のずれを UV のずれにする
        uint t = h.tri;
        float3 p0 = xf_point<Inst>(I, float3(M.pos[3 * t]));
        float3 e1 = xf_point<Inst>(I, float3(M.pos[3 * t + 1])) - p0;
        float3 e2 = xf_point<Inst>(I, float3(M.pos[3 * t + 2])) - p0;
        float2 t1 = M.uv[3 * t + 1] - M.uv[3 * t], t2 = M.uv[3 * t + 2] - M.uv[3 * t];
        float a11 = dot(e1, e1), a12 = dot(e1, e2), a22 = dot(e2, e2);
        float det = a11 * a22 - a12 * a12;
        if (abs(det) > 1e-30f) {
            float inv = 1.0f / det;
            float b1 = dot(C.dPdx, e1), b2 = dot(C.dPdx, e2);
            C.duvdx = t1 * ((a22 * b1 - a12 * b2) * inv) + t2 * ((a11 * b2 - a12 * b1) * inv);
            b1 = dot(C.dPdy, e1); b2 = dot(C.dPdy, e2);
            C.duvdy = t1 * ((a22 * b1 - a12 * b2) * inv) + t2 * ((a11 * b2 - a12 * b1) * inv);
        }
    }
    return C;
}

// マテリアルを評価する。ノードプログラムがあれば実行して、その値で上書きする（法線は h.ns に入れる）
template <bool Inst>
inline Surf eval_surface(constant Scene& s, constant Uniforms& U, thread Hit& h, float3 wo, thread const PathInfo& pi) {
    Surf sf = eval_material(s, h.mat, h.uv);
    GMaterial m = s.mats[h.mat];
    if (m.prog.y == 0u) return sf;
    // バンプのフィルタ幅（高さを求める前にずらす量が要る）
    float fw = 0.0f;
    if ((m.prog.w & PROG_BUMP) != 0u) {
        fw = 0.1f;
        device const uint* code = s.prog_code + m.prog.x * 16u;
        for (uint pc = 0; pc < m.prog.y; pc++) {
            if ((code[pc * 16u] & 0xffu) == uint(OP_BUMP)) {
                uint o = code[pc * 16u + 5u];
                if (o != OPD_NONE && (o & 0x80000000u) != 0u) fw = s.prog_consts[m.prog.z + (o & 0x0fffffffu)].x;
                break;
            }
        }
    }
    ShadeCtx C = make_ctx<Inst>(s, h, wo, pi, fw);
    float4 R[MAX_REGS];
    run_prog(s, U, C, m.prog, R);
    device const float4* K = s.prog_consts + m.prog.z;
    if (m.reg0.x != OPD_NONE) sf.base = nd_fetch(R, K, m.reg0.x).xyz;
    if (m.reg0.y != OPD_NONE) sf.metallic = saturate(nd_fetch(R, K, m.reg0.y).x);
    if (m.reg0.z != OPD_NONE) {
        float r = saturate(nd_fetch(R, K, m.reg0.z).x);
        sf.alpha_r = max(r * r, ALPHA_MIN);
    }
    if (m.reg0.w != OPD_NONE) sf.opacity = nd_fetch(R, K, m.reg0.w).x;
    if (m.reg1.x != OPD_NONE) sf.emission = m.emission.xyz * max(nd_fetch(R, K, m.reg1.x).xyz, 0.0f);
    if (m.reg1.z != OPD_NONE) sf.trans = saturate(nd_fetch(R, K, m.reg1.z).x);
    if (m.reg1.y != OPD_NONE) {
        float3 n = nd_fetch(R, K, m.reg1.y).xyz;
        float ln = length(n);
        if (ln > 0.0f && isfinite(ln)) h.ns = n / ln;
    }
    return sf;
}

// 止まっているオブジェクトを合わせた形状に当たったときは、元のインスタンスと三角形に戻す
inline uint2 resolve_hit(constant Scene& s, uint ii, uint t) {
    device const GInstance& I = s.insts[ii];
    if ((I.info.w & 2u) == 0u) return uint2(ii, t);
    uint2 m = ((device const uint2*)s.meshes[I.info.x].src)[t];
    return uint2(I.info.y + m.x, m.y);
}
// 交差結果の（インスタンス番号, 三角形番号）。
// BLAS を直接たどるときは 0 番のインスタンスだけ（Inst なら、それが合わせた形状のこともある）
template <bool Inst>
inline uint2 hit_id(constant Scene& s, intersection_result<triangle_data> r) {
    return Inst ? resolve_hit(s, 0u, r.primitive_id) : uint2(0u, r.primitive_id);
}
template <bool Inst>
inline uint2 hit_id(constant Scene& s, intersection_result<triangle_data, instancing> r) {
    return resolve_hit(s, r.instance_id, r.primitive_id);
}

// ---------------------------------------------------------------------------
// blendrt 独自の光（段階 7）: 霧・分光・絞りの形
// ---------------------------------------------------------------------------

// 霧はカメラを中心とする半径 fog.y の球を満たす一様な媒質。光線 o + t d (0 <= t <= tmax) が中にある範囲
inline float2 fog_span(constant Uniforms& U, float3 o, float3 d, float tmax) {
    float3 oc = o - U.cam_pos.xyz;
    float b = dot(oc, d);
    float c = dot(oc, oc) - U.fog.y * U.fog.y;
    float disc = b * b - c;
    if (disc <= 0.0f) return float2(0.0f);
    float sq = sqrt(disc);
    float t0 = max(-b - sq, 0.0f), t1 = min(-b + sq, tmax);
    return t1 > t0 ? float2(t0, t1) : float2(0.0f);
}

// 霧を抜ける透過率
inline float fog_tr(constant Uniforms& U, float3 o, float3 d, float tmax) {
    if (U.fog.x <= 0.0f) return 1.0f;
    float2 sp = fog_span(U, o, d, tmax);
    return exp(-U.fog.x * (sp.y - sp.x));
}

// Henyey-Greenstein の位相関数で次の向きを選ぶ（rd は今の進む向き。g > 0 ならそのまま前へ進みやすい）
inline float3 sample_hg(float3 rd, float g, float2 u) {
    float c;
    if (abs(g) < 1e-3f) {
        c = 1.0f - 2.0f * u.x;
    } else {
        float sq = (1.0f - g * g) / (1.0f - g + 2.0f * g * u.x);
        c = clamp((1.0f + g * g - sq * sq) / (2.0f * g), -1.0f, 1.0f);
    }
    float st = sqrt(max(0.0f, 1.0f - c * c));
    float phi = 2.0f * PI * u.y;
    float3 t, b;
    make_frame(rd, t, b);
    return normalize(t * (st * cos(phi)) + b * (st * sin(phi)) + rd * c);
}

// Henyey-Greenstein の位相関数。cos_t = dot(視線の進む向き, 光源への向き)（光の来る方を見ると cos_t = 1）
inline float hg_phase(float cos_t, float g) {
    float d = max(1.0f + g * g - 2.0f * g * cos_t, 1e-6f);
    return (1.0f - g * g) / (4.0f * PI * d * sqrt(d));
}

// 波長（nm）→ RGB の重み。CIE 1931 の等色関数（Wyman ほか 2013 の近似）を線形 sRGB にして負を切り、
// 380〜720 nm で一様に選んだときの平均が (1, 1, 1) になるよう割ってある（白い光は平均すると白のまま）
inline float cie_lobe(float x, float m, float s1, float s2) {
    float t = (x - m) / (x < m ? s1 : s2);
    return exp(-0.5f * t * t);
}
inline float3 spectral_weight(float lam) {
    float X = 1.056f * cie_lobe(lam, 599.8f, 37.9f, 31.0f) + 0.362f * cie_lobe(lam, 442.0f, 16.0f, 26.7f)
            - 0.065f * cie_lobe(lam, 501.1f, 20.4f, 26.2f);
    float Y = 0.821f * cie_lobe(lam, 568.8f, 46.9f, 40.5f) + 0.286f * cie_lobe(lam, 530.9f, 16.3f, 31.1f);
    float Z = 1.217f * cie_lobe(lam, 437.0f, 11.8f, 36.0f) + 0.681f * cie_lobe(lam, 459.0f, 26.0f, 13.8f);
    float3 c = float3(3.2406f * X - 1.5372f * Y - 0.4986f * Z,
                      -0.9689f * X + 1.8758f * Y + 0.0415f * Z,
                      0.0557f * X - 0.2040f * Y + 1.0570f * Z);
    return max(c, 0.0f) * float3(1.92985609f, 2.94690356f, 3.11082928f);
}

// コーシーの式 n(λ) = A + B/λ²。d 線（587.6 nm）で ior、分散 = 1/アッベ数 = (n_F − n_C)/(n_d − 1)
inline float dispersive_ior(float ior, float disp, float lam_nm) {
    float l = lam_nm * 1e-3f;
    const float lF = 0.4861f, lC = 0.6563f, ld = 0.5876f;
    float B = (ior - 1.0f) * disp / (1.0f / (lF * lF) - 1.0f / (lC * lC));
    return ior + B * (1.0f / (l * l) - 1.0f / (ld * ld));
}

// 絞りの上の点（半径 1）。羽根が 3 枚以上なら正多角形（Cycles と同じ取り方）。縦横比で横を縮める
inline float2 sample_aperture(constant Uniforms& U, float2 u) {
    float blades = U.lens.x;
    float2 p;
    if (blades < 3.0f) {
        p = sample_disk(u);
    } else {
        float corner = floor(u.x * blades);
        float a = sqrt(u.x * blades - corner);
        float b = u.y * a;
        a = 1.0f - a;
        float ang = PI / blades;
        float2 q = float2((a + b) * cos(ang), (a - b) * sin(ang));
        float rot = U.lens.y + corner * 2.0f * PI / blades;
        float cr = cos(rot), sr = sin(rot);
        p = float2(cr * q.x - sr * q.y, sr * q.x + cr * q.y);
    }
    p.x *= U.lens.z;
    return p;
}

// 影レイ: 光源まで遮られていなければ透過率（アルファ・霧）を返す
template <typename Accel, typename Isect, bool Inst>
inline float3 shadow_geo(constant Scene& s, constant Uniforms& U, Accel accel,
                         float3 o, float3 d, float tmax);

template <typename Accel, typename Isect, bool Inst>
inline float3 shadow(constant Scene& s, constant Uniforms& U, Accel accel,
                     float3 o, float3 d, float tmax) {
    float3 v = shadow_geo<Accel, Isect, Inst>(s, U, accel, o, d, tmax);
    if (U.fog.x > 0.0f && max3(v) > 0.0f) v *= fog_tr(U, o, d, tmax);
    return v;
}

template <typename Accel, typename Isect, bool Inst>
inline float3 shadow_geo(constant Scene& s, constant Uniforms& U, Accel accel,
                         float3 o, float3 d, float tmax) {
    if (tmax <= 0.0f) return 0.0f;
    Isect isect;
    isect.assume_geometry_type(geometry_type::triangle);
    isect.force_opacity(forced_opacity::opaque);
    ray r(o, d, 0.0f, tmax);
    if ((U.misc.w & 1u) == 0u) {
        isect.accept_any_intersection(true);
        auto res = isect.intersect(r, accel);
        return res.type == intersection_type::none ? float3(1.0f) : float3(0.0f);
    }
    // アルファのあるマテリアルを通り抜ける
    isect.accept_any_intersection(false);
    float3 tr = 1.0f;
    for (uint i = 0; i < 16u; i++) {
        auto res = isect.intersect(r, accel);
        if (res.type == intersection_type::none) return tr;
        uint2 id = hit_id<Inst>(s, res);
        device const GInstance& I = s.insts[id.x];
        uint mi = tri_material(s, I, s.meshes[I.info.x], id.y);
        GMaterial m = s.mats[mi];
        if ((m.tex1.w & 1) == 0) return 0.0f;
        Hit h = make_hit<Inst>(s, id.x, id.y, res.triangle_barycentric_coord);
        float op;
        if (m.reg0.w != OPD_NONE && m.prog.y > 0u) {
            PathInfo spi = shadow_path_info();
            spi.ray_length = res.distance;
            op = eval_surface<Inst>(s, U, h, -d, spi).opacity;
        } else {
            op = m.tex0.w >= 0 ? tex_scalar(s, m.tex0.w, m.chan.w, h.uv) : m.p0.w;
        }
        tr *= 1.0f - clamp(op, 0.0f, 1.0f);
        if (max3(tr) <= 0.0f) return 0.0f;
        float3 np = offset_ray(h.p, dot(d, h.ng) > 0.0f ? h.ng : -h.ng);
        tmax -= res.distance;
        if (tmax <= 0.0f) return tr;
        r = ray(np, d, 0.0f, tmax);
    }
    return tr;
}

// ---------------------------------------------------------------------------
// 光源
// ---------------------------------------------------------------------------
struct LightSample {
    float3 wi;
    float  dist;
    float3 Li;
    float  pdf;     // 立体角 pdf（0 = デルタ光源）
};

inline float spot_atten(GLight L, float3 to_point) {
    float c = dot(normalize(to_point), L.dir.xyz);
    float cs = L.spot.x, sm = L.spot.y;
    if (c <= cs) return 0.0f;
    if (sm <= 0.0f) return 1.0f;
    return smoothstep(0.0f, 1.0f, (c - cs) / sm);
}

inline bool sample_light(GLight L, float3 x, float2 u, thread LightSample& ls) {
    int type = int(L.pos.w);
    if (type == 1) {
        // サン
        float3 axis = -L.dir.xyz;
        float cmax = L.spot.z;
        if (cmax >= 0.9999999f) {
            ls.wi = axis; ls.pdf = 0.0f; ls.Li = L.strength.xyz;
        } else {
            ls.wi = sample_cone(u, cmax, axis);
            ls.pdf = 1.0f / (2.0f * PI * (1.0f - cmax));
            ls.Li = L.strength.xyz;
        }
        ls.dist = INFINITY;
        return true;
    }
    if (type == 3) {
        // エリア（片面）
        float2 q = u - 0.5f;
        if (L.u.w > 0.5f) q = 0.5f * sample_disk(u);
        float3 y = L.pos.xyz + L.u.xyz * q.x + L.v.xyz * q.y;
        float3 d = y - x;
        float d2 = dot(d, d);
        if (d2 <= 1e-12f) return false;
        float dist = sqrt(d2);
        ls.wi = d / dist;
        float cl = -dot(ls.wi, L.dir.xyz);
        if (cl <= 0.0f) return false;
        ls.dist = dist;
        ls.pdf = d2 / (L.v.w * cl);
        ls.Li = L.strength.xyz;
        return true;
    }
    // 点・スポット
    float3 d = L.pos.xyz - x;
    float d2 = dot(d, d);
    float dist = sqrt(d2);
    float r = L.dir.w;
    float3 axis = d / dist;
    float att = type == 2 ? spot_atten(L, -axis) : 1.0f;
    if (att <= 0.0f) return false;
    if (r <= 0.0f) {
        ls.wi = axis; ls.dist = dist; ls.pdf = 0.0f;
        ls.Li = L.strength.xyz * att / d2;
        return true;
    }
    if (dist <= r) return false;
    float s2 = r * r / d2;
    float cmax = sqrt(max(0.0f, 1.0f - s2));
    float one_m = s2 / (1.0f + cmax);
    float cos_t = 1.0f - u.x * one_m;
    float sin_t = sqrt(max(0.0f, 1.0f - cos_t * cos_t));
    float phi = 2.0f * PI * u.y;
    float3 t, b;
    make_frame(axis, t, b);
    ls.wi = normalize(t * (cos(phi) * sin_t) + b * (sin(phi) * sin_t) + axis * cos_t);
    // 球面までの距離
    float tc = dist * cos_t;
    float disc = r * r - (d2 - tc * tc);
    ls.dist = tc - sqrt(max(0.0f, disc));
    ls.pdf = 1.0f / (2.0f * PI * one_m);
    ls.Li = L.strength.xyz * att;
    return true;
}

// BSDF レイが光源に当たるか（カメラ・反射から光源が見える）
inline bool hit_light(GLight L, float3 o, float3 d, float tmax, thread float& t_hit, thread float3& Le, thread float& pdf) {
    int type = int(L.pos.w);
    if (type == 3) {
        float3 n = L.dir.xyz;
        float dn = dot(d, n);
        if (dn >= 0.0f) return false;       // 裏側からは見えない
        float t = dot(L.pos.xyz - o, n) / dn;
        if (t <= 1e-5f || t >= tmax) return false;
        float3 y = o + d * t - L.pos.xyz;
        float lu2 = dot(L.u.xyz, L.u.xyz), lv2 = dot(L.v.xyz, L.v.xyz);
        float qu = dot(y, L.u.xyz) / lu2, qv = dot(y, L.v.xyz) / lv2;
        if (L.u.w > 0.5f) {
            if (qu * qu + qv * qv > 0.25f) return false;
        } else if (abs(qu) > 0.5f || abs(qv) > 0.5f) return false;
        t_hit = t;
        Le = L.strength.xyz;
        pdf = t * t / (L.v.w * -dn);
        return true;
    }
    if (type == 0 || type == 2) {
        float r = L.dir.w;
        if (r <= 0.0f) return false;
        float3 oc = o - L.pos.xyz;
        float b = dot(oc, d);
        float cc = dot(oc, oc) - r * r;
        if (cc <= 0.0f) return false;
        float disc = b * b - cc;
        if (disc < 0.0f) return false;
        float t = -b - sqrt(disc);
        if (t <= 1e-5f || t >= tmax) return false;
        float d2 = dot(oc, oc);
        float s2 = r * r / d2;
        float cmax = sqrt(max(0.0f, 1.0f - s2));
        float one_m = s2 / (1.0f + cmax);
        float att = type == 2 ? spot_atten(L, -normalize(-oc)) : 1.0f;
        t_hit = t;
        Le = L.strength.xyz * att;
        pdf = 1.0f / (2.0f * PI * one_m);
        return att > 0.0f;
    }
    return false;
}

// サンを逃げたレイで評価
inline bool hit_sun(GLight L, float3 d, thread float3& Le, thread float& pdf) {
    float cmax = L.spot.z;
    if (cmax >= 0.9999999f) return false;
    if (dot(d, -L.dir.xyz) < cmax) return false;
    Le = L.strength.xyz;
    pdf = 1.0f / (2.0f * PI * (1.0f - cmax));
    return true;
}

// ---------------------------------------------------------------------------
// メインカーネル
// ---------------------------------------------------------------------------
inline float3 clamp_contrib(float3 c, float limit) {
    if (limit <= 0.0f) return c;
    float s = c.x + c.y + c.z;
    return s > limit ? c * (limit / s) : c;
}

inline float filter_offset(constant Scene& s, float u) {
    float x = u * 255.0f;
    uint i = min(uint(x), 254u);
    float f = x - float(i);
    return mix(s.filter_tab[i], s.filter_tab[i + 1], f);
}

// 霧の散乱点から発光面のノードを評価するときのパスの情報（影レイと同じ扱い）
inline PathInfo pi_fog(uint pflags, uint bounce, uint nd, uint ng, uint ntr, uint nt) {
    PathInfo pi;
    pi.path = 2u;
    pi.ray_length = 0.0f;
    pi.depth = uint4(bounce, nd, ng, ntr);
    pi.trans_depth = nt;
    pi.foot = 0.0f;
    return pi;
}

// 霧の中の点 p で散乱して視線（向き rd）に入る直接光（光源・環境・発光面）。位相関数を掛けたもの。
// 霧は 1 回散乱だけを扱う（散乱した先の間接光は追わない）
template <typename Accel, typename Isect, bool Inst>
inline float3 fog_inscatter(constant Scene& S, constant Uniforms& U, Accel accel, float3 p, float3 rd,
                            thread Sampler& sp, PathInfo pi) {
    float g = U.fog.z;
    float3 c = 0.0f;
    uint nlights = U.dims.w;
    float n_light_inv = nlights > 8u ? 1.0f / float(nlights) : 1.0f;
    uint first = 0, count = nlights;
    if (nlights > 8u) {
        float2 us = sp.next();
        first = min(uint(us.x * float(nlights)), nlights - 1u);
        count = 1;
    }
    for (uint k = 0; k < count; k++) {
        GLight Lt = S.lights[first + k];
        LightSample ls;
        float2 ulg = sp.next();
        if (!sample_light(Lt, p, ulg, ls)) continue;
        float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, p, ls.wi, ls.dist * 0.9999f);
        if (max3(vis) <= 0.0f) continue;
        float ph = hg_phase(dot(rd, ls.wi), g);
        c += ph * ls.Li * vis / ((ls.pdf == 0.0f ? 1.0f : ls.pdf) * n_light_inv);
    }
    if (U.misc.y != 0u || max3(U.world.xyz) > 0.0f) {
        // 環境光: 環境の重点サンプリングと位相関数のサンプリングを MIS で合わせる
        // （前方散乱が強いと位相関数が鋭くなり、環境だけで選ぶとばらつく）
        float2 ue = sp.next();
        float pe;
        float3 wi = env_sample(S, U, ue, pe);
        if (pe > 0.0f) {
            float ph = hg_phase(dot(rd, wi), g);
            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, p, wi, INFINITY);
            if (max3(vis) > 0.0f) c += ph * env_eval(S, U, wi) * vis * power_heuristic(pe, ph) / pe;
        }
        float2 up = sp.next();
        float3 wp = sample_hg(rd, g, up);
        float pp = hg_phase(dot(rd, wp), g);
        float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, p, wp, INFINITY);
        if (max3(vis) > 0.0f) c += env_eval(S, U, wp) * vis * power_heuristic(pp, env_pdf(S, U, wp));
    }
    if (U.misc.z > 0u) {
        float2 ut = sp.next();
        float2 ub = sp.next();
        uint k = upper_bound(S.emit_cdf, U.misc.z, ut.x);
        uint2 et = S.emit_list[k];
        uint t = et.y;
        device const GInstance& EI = S.insts[et.x];
        device const GMesh& EM = S.meshes[EI.info.x];
        float su = sqrt(ub.x);
        float b0 = 1.0f - su, b1 = ub.y * su;
        float3 q0 = xf_point<Inst>(EI, float3(EM.pos[3 * t]));
        float3 q1 = xf_point<Inst>(EI, float3(EM.pos[3 * t + 1]));
        float3 q2 = xf_point<Inst>(EI, float3(EM.pos[3 * t + 2]));
        float3 y = q0 * b0 + q1 * b1 + q2 * (1.0f - b0 - b1);
        float2 uvl = EM.uv[3 * t] * b0 + EM.uv[3 * t + 1] * b1 + EM.uv[3 * t + 2] * (1.0f - b0 - b1);
        float3 nl = normalize(cross(q1 - q0, q2 - q0));
        float3 d = y - p;
        float d2 = dot(d, d);
        float dist = sqrt(d2);
        float3 wi = d / dist;
        float cl = abs(dot(nl, wi));
        float pa = emit_pdf_of(S, EI, t);
        if (cl > 1e-6f && pa > 0.0f) {
            float pl = pa * d2 / cl;
            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, p, wi, dist * 0.999f);
            if (max3(vis) > 0.0f) {
                uint emi = tri_material(S, EI, EM, t);
                float3 le;
                if (S.mats[emi].prog.y > 0u) {
                    Hit eh = make_hit<Inst>(S, et.x, t, float2(b1, 1.0f - b0 - b1));
                    le = eval_surface<Inst>(S, U, eh, -wi, pi).emission;
                } else {
                    le = eval_material(S, emi, uvl).emission;
                }
                c += hg_phase(dot(rd, wi), g) * le * vis / pl;
            }
        }
    }
    return c;
}

// 本体。Accel / Isect は BLAS を直接たどる版とインスタンス AS 版の 2 通り
template <typename Accel, typename Isect, bool Inst>
inline void render_impl(
    uint2 gid,
    constant Uniforms& U,
    Accel accel,
    constant Scene& S,
    device float4* acc_color,
    device float4* acc_albedo,
    device float4* acc_normal,
    device float4* acc_aux,
    device float4* acc_data)
{
    // dims は描く窓の大きさ。カメラと乱数は全体（win.zw）の画素で決める（ボーダー描画でも同じ絵になる）
    uint WW = U.dims.x, WH = U.dims.y;
    if (gid.x >= WW || gid.y >= WH) return;
    uint pix = gid.y * WW + gid.x;
    uint2 fpx = gid + U.win.xy;
    uint W = U.win.z, H = U.win.w;
    uint fpix = fpx.y * W + fpx.x;

    Sampler sp;
    sp.pixel_seed = hash_u(fpix * 0x9e3779b1u + 0x85ebca6bu);
    sp.index = U.dims.z;
    sp.dim = 0;

    // ピクセルフィルタ（Blackman-Harris を重点サンプリング）
    float2 uf = sp.next();
    float2 off = float2(filter_offset(S, uf.x), filter_offset(S, uf.y)) * U.clampv.z;
    float2 px = float2(fpx) + 0.5f + off;
    float sx = (px.x / float(W)) * 2.0f - 1.0f + U.cam_shift.x;
    float sy = 1.0f - (px.y / float(H)) * 2.0f + U.cam_shift.y;

    float3 ro, rd;
    float2 ul = sp.next();
    bool blocked = false;   // 猫目ボケで絞りの欠けた所を通った（このサンプルは光が届かない）
    if (U.cam_shift.z > 0.5f) {
        ro = U.cam_pos.xyz + U.cam_right.xyz * sx + U.cam_up.xyz * sy;
        rd = U.cam_fwd.xyz;
    } else {
        ro = U.cam_pos.xyz;
        rd = normalize(U.cam_fwd.xyz + U.cam_right.xyz * sx + U.cam_up.xyz * sy);
        if (U.cam_shift.w > 0.0f) {
            float3 fp = ro + rd * (U.cam_focus.x / dot(rd, U.cam_fwd.xyz));
            float2 ap = (U.lens.x >= 3.0f || U.lens.z != 1.0f) ? sample_aperture(U, ul) : sample_disk(ul);
            if (U.lens.w > 0.0f) {
                // 猫目ボケ: 画面の端ほど鏡筒の縁（絞りと同じ大きさの円）が中心からずれて、絞りを欠けさせる。
                // 欠けた所を通る光は届かない（周辺減光にもなる）
                float hw = length(U.cam_right.xyz), hh = length(U.cam_up.xyz);
                float2 ndc = float2(px.x / float(W) * 2.0f - 1.0f, 1.0f - px.y / float(H) * 2.0f) * float2(hw, hh) / max(hw, hh);
                if (length(ap - ndc * U.lens.w) > 1.0f) blocked = true;
            }
            float2 lens = ap * U.cam_shift.w;
            ro += normalize(U.cam_right.xyz) * lens.x + normalize(U.cam_up.xyz) * lens.y;
            rd = normalize(fp - ro);
        }
    }
    float tmin = U.cam_fwd.w / max(dot(rd, U.cam_fwd.xyz), 1e-3f);

    Isect isect;
    isect.assume_geometry_type(geometry_type::triangle);
    isect.force_opacity(forced_opacity::opaque);
    isect.accept_any_intersection(false);

    float3 L = 0.0f;
    float3 thr = 1.0f;
    float3 aov_albedo = 0.0f, aov_normal = 0.0f;
    float3 aov_thr = 1.0f;     // 鏡面・ガラスを通り抜けたぶんの色（デノイズ用の手がかりは最初の粗い面で取る）
    bool aov_done = false;
    float prev_pdf = 0.0f;      // 直前の BSDF pdf（0 = カメラレイ）
    float min_pdf = 1e30f;      // ここまでの最小 BSDF pdf（Filter Glossy 用）
    uint bounce = 0, nd = 0, ng = 0, nt = 0, ntr = 0;
    uint term = 0;   // デバッグ: パスが終わった理由
    uint nlights = U.dims.w;
    float n_light_inv = nlights > 8u ? 1.0f / float(nlights) : 1.0f;
    // ノードプログラム用: Light Path の種類と、バンプの微分の大きさ（1 画素の広がり）
    uint pflags = 1u;
    float path_len = 0.0f;
    float lambda = 0.0f;   // 分光: 分散のある面で選んだ波長（nm。0 = まだ RGB のまま）
    bool after_fog = false; // 直前の向きは霧の中の散乱で選んだ
    if (blocked) thr = 0.0f;
    float pix_k = 2.0f * length(U.cam_right.xyz) / float(W);
    bool ortho = U.cam_shift.z > 0.5f;
    // フィルム: 透過背景とデータパス（カメラから透明な面だけを抜けている間に取る）
    bool film_transparent = (U.pass.x & 1u) != 0u;
    bool data_on = (U.pass.x & 2u) != 0u;
    float alpha_out = 1.0f;     // 透過フィルムで背景が見えたら 0
    float mist_acc = 0.0f;      // Σ (1 − ミスト) × 不透明度
    bool data_done = false;
    float4 d_normal = 0.0f, d_uv = 0.0f, d_pos = 0.0f, d_ids = 0.0f;
    if (data_on) d_pos.w = 1e10f;   // 背景の深度

    for (uint guard = 0; guard < 256u; guard++) {
        ray r(ro, rd, tmin, INFINITY);
        tmin = 0.0f;
        auto res = isect.intersect(r, accel);
        float t_surf = res.type == intersection_type::none ? INFINITY : res.distance;
        // Cycles と同じく「1 回の反射で届いた光」までを直接光としてクランプ
        float limit_hit = bounce <= 1u ? U.clampv.x : U.clampv.y;   // 光源・環境・発光面に当たった
        float limit = bounce == 0u ? U.clampv.x : U.clampv.y;      // この点からの光源サンプリング

        // 光源オブジェクトが見えるか（エリア・球ライト）。Cycles と同じくカメラレイからは見えない
        float best = t_surf;
        float3 le_best = 0.0f;
        float pdf_best = 0.0f;
        if (prev_pdf > 0.0f) {
            for (uint i = 0; i < nlights; i++) {
                float th; float3 le; float pl;
                if (hit_light(S.lights[i], ro, rd, best, th, le, pl)) {
                    best = th; le_best = le; pdf_best = pl * n_light_inv;
                }
            }
        }

        // 直前に霧の中で散乱したなら、この区間の先で光源・環境・発光面に当たっても足さない
        // （霧の中の直接光は散乱点からの光源サンプリングだけで数える）
        float direct_w = after_fog ? 0.0f : 1.0f;
        after_fog = false;

        // 霧: 次の面（か光源）までの区間で
        //  (1) 1 回散乱した直接光をいつも見積もって足す（光の筋。区間ごとに必ず取るのでノイズが少ない）
        //  (2) 透過率の確率で散乱して、そこから先の間接光を追う（多重散乱。白い霧は光を失わない）
        if (U.fog.x > 0.0f && !blocked) {
            float2 span = fog_span(U, ro, rd, best);
            float len = span.y - span.x;
            if (len > 0.0f) {
                float T = exp(-U.fog.x * len);
                float2 uf2 = sp.next();
                // 区間の中で、透過率に比例して散乱する点を選ぶ（切り詰めた指数分布）
                float t = span.x - log(1.0f - uf2.x * (1.0f - T)) / U.fog.x;
                PathInfo fpi = pi_fog(pflags, bounce, nd, ng, ntr, nt);
                float3 ins = fog_inscatter<Accel, Isect, Inst>(S, U, accel, ro + rd * t, rd, sp, fpi);
                L += clamp_contrib(thr * (1.0f - T) * U.fog_color.xyz * ins, limit);
                if (uf2.y < 1.0f - T) {
                    // 区間の中で散乱した（切り詰めた指数分布の点）
                    float tb = span.x - log(1.0f - uf2.y) / U.fog.x;
                    float3 p = ro + rd * tb;
                    path_len += tb;
                    if (!aov_done) { aov_albedo = clamp(aov_thr * U.fog_color.xyz, 0.0f, 1.0f); aov_normal = 0.0f; aov_done = true; }
                    if (bounce >= U.bounces.x) { term = 9; break; }
                    float2 uph = sp.next();
                    float3 wi = sample_hg(rd, U.fog.z, uph);
                    thr *= U.fog_color.xyz;
                    bounce++;
                    if (bounce >= 4u) {
                        // 白い霧の中を何十回も散乱しても重みが膨らまないよう、上限は 1（面とは違う）
                        float q = min(max3(thr), 1.0f);
                        if (sp.next().x >= q) { term = 6; break; }
                        thr /= q;
                    }
                    if (max3(thr) <= 0.0f) { term = 6; break; }
                    prev_pdf = hg_phase(dot(rd, wi), U.fog.z);
                    pflags = 4u | 32u;
                    after_fog = true;
                    ro = p;
                    rd = wi;
                    continue;
                }
            }
        }

        if (best < t_surf) {
            float w = (prev_pdf > 0.0f ? power_heuristic(prev_pdf, pdf_best) : 1.0f) * direct_w;
            L += clamp_contrib(thr * le_best * w, limit_hit);
            if (!aov_done) { aov_albedo = 1.0f; aov_normal = -rd; aov_done = true; }
            term = 8;
            break;
        }

        if (res.type == intersection_type::none) {
            if (bounce == 0u && film_transparent) {
                // カメラから（透明な面だけを抜けて）背景が見えた: 色を足さずに透明にする
                alpha_out = 0.0f;
                if (!aov_done) { aov_albedo = 0.0f; aov_normal = 0.0f; aov_done = true; }
                term = 7;
                break;
            }
            float3 le = env_eval(S, U, rd);
            float w = direct_w;
            if (prev_pdf > 0.0f) w *= power_heuristic(prev_pdf, env_pdf(S, U, rd));
            float3 c = thr * le * w;
            // サンの円盤
            for (uint i = 0; i < nlights; i++) {
                GLight Lt = S.lights[i];
                if (int(Lt.pos.w) != 1) continue;
                float3 ls; float pl;
                if (hit_sun(Lt, rd, ls, pl)) {
                    float ws = (prev_pdf > 0.0f ? power_heuristic(prev_pdf, pl * n_light_inv) : 1.0f) * direct_w;
                    c += thr * ls * ws;
                }
            }
            L += clamp_contrib(c, limit_hit);
            if (!aov_done) { aov_albedo = clamp(aov_thr * le, 0.0f, 1.0f); aov_normal = 0.0f; aov_done = true; }
            term = 7;
            break;
        }

        uint2 id = hit_id<Inst>(S, res);
        Hit h = make_hit<Inst>(S, id.x, id.y, res.triangle_barycentric_coord);
        path_len += res.distance;
        PathInfo pi;
        pi.path = pflags;
        pi.ray_length = res.distance;
        pi.depth = uint4(bounce, nd, ng, ntr);
        pi.trans_depth = nt;
        pi.foot = ortho ? pix_k : path_len * pix_k;
        Surf sf = eval_surface<Inst>(S, U, h, -rd, pi);
        GMaterial gm = S.mats[h.mat];
        bool has_alpha = (gm.tex1.w & 1) != 0;

        // データパス（Cycles と同じく、カメラから透明な面だけを抜けてきた最初の十分に不透明な面で取る）
        if (data_on && bounce == 0u) {
            float op = has_alpha ? sf.opacity : 1.0f;
            float3 dp = h.p - U.cam_pos.xyz;
            float zd = dot(dp, U.cam_fwd.xyz);
            float dist = ortho ? zd : length(dp);
            float mist = saturate((dist - U.film.x) * U.film.y);
            if (U.film.z == 2.0f) mist = mist * mist;
            else if (U.film.z == 0.5f) mist = sqrt(mist);
            else if (U.film.z != 1.0f) mist = pow(mist, U.film.z);
            mist_acc += (1.0f - mist) * op;
            if (!data_done && (!has_alpha || U.film.w == 0.0f || op >= U.film.w)) {
                Hit hn = h;
                apply_normal_map(S, hn);
                float3 n = dot(rd, hn.ng) > 0.0f ? -hn.ns : hn.ns;
                d_normal = float4(n, 0.0f);
                device const GInstance& DI = S.insts[h.inst];
                device const GMesh& DM = S.meshes[DI.info.x];
                uint ob = (DM.flags & 1u) != 0u ? DM.src[h.tri] : DI.emit.y;
                float4 op_info = S.objects[ob].pass;
                // UV マップが無ければ 0（Cycles と同じ）
                d_uv = float4(h.uv * op_info.y, op_info.y, 0.0f);
                d_pos = float4(h.p, zd);
                d_ids = float4(op_info.x, float(gm.tex1.z), 0.0f, 0.0f);
                data_done = true;
            }
        }

        if (blocked) { term = 1; break; }

        // アルファ（確率的に通り抜ける）
        if (has_alpha) {
            float2 ua = sp.next();
            if (ua.x >= sf.opacity) {
                ntr++;
                if (ntr > U.misc.x) break;
                ro = offset_ray(h.p, dot(rd, h.ng) > 0.0f ? h.ng : -h.ng);
                continue;
            }
        }

        // 発光メッシュ
        if (max3(sf.emission) > 0.0f && direct_w > 0.0f) {
            float w = 1.0f;
            if (prev_pdf > 0.0f) {
                float d2 = res.distance * res.distance;
                float cl = abs(dot(h.ng, rd));
                float pl = cl > 0.0f ? emit_pdf_of(S, S.insts[h.inst], h.tri) * d2 / cl : 0.0f;
                w = power_heuristic(prev_pdf, pl);
            }
            L += clamp_contrib(thr * sf.emission * w, limit_hit);
        }

        if (bounce >= U.bounces.x) { term = 9; break; }

        // 分光: 分散のある透過面に初めて当たったら波長を 1 つ選び、RGB をその波長の色に絞る。
        // 屈折率は波長ごとにコーシーの式で変える（以降の分散のある面も同じ波長）
        float disp = max(gm.emission.w, 0.0f) + U.fog.w;
        if (disp > 0.0f && sf.trans > 0.0f) {
            if (lambda == 0.0f) {
                float2 ulam = sp.next();
                lambda = 380.0f + 340.0f * ulam.x;
                thr *= spectral_weight(lambda);
            }
            sf.ior = dispersive_ior(sf.ior, disp, lambda);
        }

        apply_normal_map(S, h);
        // Filter Glossy: 粗い反射の後の光沢・ガラスをぼかしてコースティクスを収束させる（Cycles と同じ式）
        if (U.clampv.w > 0.0f) {
            float blur_pdf = U.clampv.w * min_pdf;
            if (blur_pdf < 1.0f) {
                float blur = sqrt(1.0f - blur_pdf) * 0.5f;
                sf.alpha_r = max(sf.alpha_r, blur);
                sf.coat_alpha = max(sf.coat_alpha, blur);
            }
        }
        float3 wo = -rd;
        BsdfCtx bc = bsdf_setup(sf, h.ns, h.ng, wo);

        float3 p_out = offset_ray(h.p, bc.ng);   // wo 側
        float3 p_in = offset_ray(h.p, -bc.ng);   // 裏側
        // 光沢がほぼ鏡面だけなら光源サンプリングは無駄なので省く
        bool smooth_only = (bc.p[L_DIFFUSE] == 0.0f) && sf.alpha_r < 0.002f && (bc.p[L_COAT] == 0.0f || sf.coat_alpha < 0.002f);

        if (!aov_done && (!smooth_only || bounce >= 4u)) {
            float3 alb = sf.base * ((1.0f - sf.metallic) * (1.0f - sf.trans)) + sf.base * sf.metallic + float3(sf.trans * (1.0f - sf.metallic));
            aov_albedo = clamp(aov_thr * alb, 0.0f, 1.0f);
            aov_normal = bc.n;
            aov_done = true;
        }

        if (!smooth_only) {
            // --- 解析的な光源 ---
            uint first = 0, count = nlights;
            if (nlights > 8u) {
                float2 us = sp.next();
                first = min(uint(us.x * float(nlights)), nlights - 1u);
                count = 1;
            }
            for (uint k = 0; k < count; k++) {
                GLight Lt = S.lights[first + k];
                LightSample ls;
                float2 ulg = sp.next();
                if (!sample_light(Lt, h.p, ulg, ls)) continue;
                float pb;
                float3 f = bsdf_eval(bc, sf, wo, ls.wi, pb);
                float cosi = abs(dot(ls.wi, bc.n));
                if (max3(f) <= 0.0f || cosi <= 0.0f) continue;
                float3 o = dot(ls.wi, bc.ng) > 0.0f ? p_out : p_in;
                float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, o, ls.wi, ls.dist * 0.9999f);
                if (max3(vis) <= 0.0f) continue;
                float3 c;
                if (ls.pdf == 0.0f) {
                    c = f * cosi * ls.Li * vis / n_light_inv;
                } else {
                    float pl = ls.pdf * n_light_inv;
                    c = f * cosi * ls.Li * vis * power_heuristic(pl, pb) / pl;
                }
                L += clamp_contrib(thr * c, limit);
            }
            // --- 環境光 ---
            if (U.misc.y != 0u || max3(U.world.xyz) > 0.0f) {
                float2 ue = sp.next();
                float pe;
                float3 wi = env_sample(S, U, ue, pe);
                if (pe > 0.0f) {
                    float pb;
                    float3 f = bsdf_eval(bc, sf, wo, wi, pb);
                    float cosi = abs(dot(wi, bc.n));
                    if (max3(f) > 0.0f && cosi > 0.0f) {
                        float3 o = dot(wi, bc.ng) > 0.0f ? p_out : p_in;
                        float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, o, wi, INFINITY);
                        if (max3(vis) > 0.0f) {
                            float3 le = env_eval(S, U, wi);
                            L += clamp_contrib(thr * f * cosi * le * vis * power_heuristic(pe, pb) / pe, limit);
                        }
                    }
                }
            }
            // --- 発光メッシュ ---
            if (U.misc.z > 0u) {
                float2 ut = sp.next();
                float2 ub = sp.next();
                uint k = upper_bound(S.emit_cdf, U.misc.z, ut.x);
                uint2 et = S.emit_list[k];
                uint t = et.y;
                device const GInstance& EI = S.insts[et.x];
                device const GMesh& EM = S.meshes[EI.info.x];
                float su = sqrt(ub.x);
                float b0 = 1.0f - su, b1 = ub.y * su;
                float3 q0 = xf_point<Inst>(EI, float3(EM.pos[3 * t]));
                float3 q1 = xf_point<Inst>(EI, float3(EM.pos[3 * t + 1]));
                float3 q2 = xf_point<Inst>(EI, float3(EM.pos[3 * t + 2]));
                float3 y = q0 * b0 + q1 * b1 + q2 * (1.0f - b0 - b1);
                float2 uvl = EM.uv[3 * t] * b0 + EM.uv[3 * t + 1] * b1 + EM.uv[3 * t + 2] * (1.0f - b0 - b1);
                float3 nl = normalize(cross(q1 - q0, q2 - q0));
                float3 d = y - h.p;
                float d2 = dot(d, d);
                float dist = sqrt(d2);
                float3 wi = d / dist;
                float cl = abs(dot(nl, wi));
                float pa = emit_pdf_of(S, EI, t);
                if (cl > 1e-6f && pa > 0.0f && !(et.x == h.inst && t == h.tri)) {
                    float pl = pa * d2 / cl;
                    float pb;
                    float3 f = bsdf_eval(bc, sf, wo, wi, pb);
                    float cosi = abs(dot(wi, bc.n));
                    if (max3(f) > 0.0f && cosi > 0.0f) {
                        float3 o = dot(wi, bc.ng) > 0.0f ? p_out : p_in;
                        float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, o, wi, dist * 0.999f);
                        if (max3(vis) > 0.0f) {
                            uint emi = tri_material(S, EI, EM, t);
                            float3 le;
                            if (S.mats[emi].prog.y > 0u) {
                                Hit eh = make_hit<Inst>(S, et.x, t, float2(b1, 1.0f - b0 - b1));
                                le = eval_surface<Inst>(S, U, eh, -wi, pi).emission;
                            } else {
                                le = eval_material(S, emi, uvl).emission;
                            }
                            L += clamp_contrib(thr * f * cosi * le * vis * power_heuristic(pl, pb) / pl, limit);
                        }
                    }
                }
            }
        }

        // --- BSDF サンプリングで次の方向 ---
        float2 ub = sp.next();
        float2 ulb = sp.next();
        float3 wi, f;
        float pdf;
        int lobe;
        if (!bsdf_sample(bc, sf, wo, ub, ulb.x, wi, f, pdf, lobe)) { term = 1; break; }
        float cosi = abs(dot(wi, bc.n));
        bool transmit = dot(wi, bc.ng) < 0.0f;
        {
            uint nf = lobe == L_DIFFUSE ? 4u : transmit ? 64u : 8u;
            if (!transmit) nf |= 32u;
            float la = lobe == L_COAT ? sf.coat_alpha : sf.alpha_r;
            if (lobe != L_DIFFUSE && la <= 2.0f * ALPHA_MIN) nf |= 16u;
            pflags = nf;
        }
        float3 wgt = f * cosi / pdf;
        thr *= wgt;
        if (!aov_done) aov_thr *= clamp(wgt, 0.0f, 1.0f);
        if (!all(isfinite(thr))) { term = 2; break; }

        bounce++;
        if (lobe == L_DIFFUSE) { nd++; if (nd > U.bounces.y) { term = 3; break; } }
        else if (transmit) { nt++; if (nt > U.bounces.w) { term = 4; break; } }
        else { ng++; if (ng > U.bounces.z) { term = 5; break; } }

        // ロシアンルーレット
        if (bounce >= 4u) {
            float q = min(max3(thr), 0.95f);
            if (ulb.y >= q) { term = 6; break; }
            thr /= q;
        }
        prev_pdf = pdf;
        min_pdf = min(min_pdf, pdf);
        ro = transmit ? p_in : p_out;
        rd = wi;
    }

    if (!all(isfinite(L))) L = 0.0f;
    acc_color[pix] += float4(L, 1.0f);
    acc_aux[pix] += float4(alpha_out, mist_acc, 0.0f, 0.0f);
    if (data_on) {
        uint npx = WW * WH;
        acc_data[pix] += d_normal;
        acc_data[npx + pix] += d_uv;
        // 位置・深度・インデックスは最初のサンプルだけ（Cycles と同じ）
        if (U.dims.z == 0u) {
            acc_data[2u * npx + pix] = d_pos;
            acc_data[3u * npx + pix] = d_ids;
        }
    }
    if (U.env.w != 1u) acc_albedo[pix] += float4(aov_albedo, 1.0f);
    if (U.env.w == 1u) {
        // 1 列目のヒットのマテリアルと終了理由を記録
        acc_albedo[pix] += float4(float(term == 1), float(term == 2), float(term == 6), 1.0f);
        acc_normal[pix] += float4(float(term == 3 || term == 4 || term == 5), float(term == 9), float(term == 7 || term == 8), 1.0f);
        return;
    }
    acc_normal[pix] += float4(aov_normal, 1.0f);
}

// 形状が 1 つ（単位行列のインスタンス 1 つ）のとき: BLAS を直接たどる（2 段の AS より 2 割ほど速い）
kernel void render_prim(
    uint2 gid [[thread_position_in_grid]],
    constant Uniforms& U [[buffer(0)]],
    primitive_acceleration_structure accel [[buffer(1)]],
    constant Scene& S [[buffer(2)]],
    device float4* acc_color [[buffer(3)]],
    device float4* acc_albedo [[buffer(4)]],
    device float4* acc_normal [[buffer(5)]],
    device float4* acc_aux [[buffer(6)]],
    device float4* acc_data [[buffer(7)]])
{
    render_impl<primitive_acceleration_structure, intersector<triangle_data>, false>(gid, U, accel, S, acc_color, acc_albedo, acc_normal, acc_aux, acc_data);
}

// インスタンス AS をたどる
kernel void render_inst(
    uint2 gid [[thread_position_in_grid]],
    constant Uniforms& U [[buffer(0)]],
    instance_acceleration_structure accel [[buffer(1)]],
    constant Scene& S [[buffer(2)]],
    device float4* acc_color [[buffer(3)]],
    device float4* acc_albedo [[buffer(4)]],
    device float4* acc_normal [[buffer(5)]],
    device float4* acc_aux [[buffer(6)]],
    device float4* acc_data [[buffer(7)]])
{
    render_impl<instance_acceleration_structure, intersector<triangle_data, instancing>, true>(gid, U, accel, S, acc_color, acc_albedo, acc_normal, acc_aux, acc_data);
}

// 止まっているオブジェクトをすべて合わせた形状 1 つのとき: 合わせた BLAS を直接たどり、
// 当たったら元のインスタンスと三角形に戻して陰影を計算する（インスタンス AS は 1 つでも 2 割ほど遅い）
kernel void render_merged(
    uint2 gid [[thread_position_in_grid]],
    constant Uniforms& U [[buffer(0)]],
    primitive_acceleration_structure accel [[buffer(1)]],
    constant Scene& S [[buffer(2)]],
    device float4* acc_color [[buffer(3)]],
    device float4* acc_albedo [[buffer(4)]],
    device float4* acc_normal [[buffer(5)]],
    device float4* acc_aux [[buffer(6)]],
    device float4* acc_data [[buffer(7)]])
{
    render_impl<primitive_acceleration_structure, intersector<triangle_data>, true>(gid, U, accel, S, acc_color, acc_albedo, acc_normal, acc_aux, acc_data);
}
