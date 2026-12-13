// ---------------------------------------------------------------------------
// ノードプログラムの実行器と、Cycles のシェーダーノードの移植
//
// ノードの計算（ハッシュ、パーリンノイズ、フラクタル、ボロノイ、各テクスチャ、色の混合、
// Math / Vector Math など）は Cycles（Blender）の kernel/svm/*.h, util/hash.h, util/color.h を
// Metal に移植したもの:
//   Copyright 2011-2022 Blender Foundation
//   SPDX-License-Identifier: Apache-2.0
// ただし、パーリンノイズ（noise.h）・フレネル（bsdf_util.h）・黒体（blackbody.h）・ワイヤーフレーム（wireframe.h）は
// Open Shading Language から来たもので BSD-3-Clause（2009-2010 Sony Pictures Imageworks Inc., et al.）、ボロノイの一部は
// MIT（(c) 2013 Inigo Quilez）。ライセンス文は THIRD_PARTY_LICENSES.md
//
// 命令は 16 個の u32: [op | mode << 8, 結果, 結果2, 引数 × 13]
// 引数（オペランド）: bit31 定数（マテリアルの定数表の番号）, bit28-30 0 = 4 成分 / 1-4 = その成分を 4 つに,
//                   bit0-27 番号。0xffffffff = なし
// ---------------------------------------------------------------------------

constant uint OPD_NONE = 0xffffffffu;
constant uint PROG_BUMP = 1u;
constant uint MAX_REGS = 32u;

enum NodeOp : uint {
    OP_MATH = 1, OP_VMATH = 2, OP_MIX_F = 3, OP_MIX_V = 4, OP_MIX_C = 5, OP_CONV = 6,
    OP_MAPRANGE = 7, OP_CLAMP = 8, OP_RAMP = 9, OP_SEPCOL = 10, OP_COMBCOL = 11, OP_COMBXYZ = 12,
    OP_INVERT = 13, OP_HSV = 14, OP_BRICON = 15, OP_GAMMA = 16, OP_MAPPING = 17, OP_TEXCO = 18,
    OP_GEOM = 19, OP_OBJINFO = 20, OP_LIGHTPATH = 21, OP_IMAGE = 22, OP_NOISE = 23, OP_VORONOI = 24,
    OP_GRADIENT = 25, OP_CHECKER = 26, OP_WAVE = 27, OP_MAGIC = 28, OP_WHITE = 29, OP_BRICK = 30,
    OP_FRESNEL = 31, OP_LAYERW = 32, OP_BUMP = 33, OP_NORMALMAP = 34,
    OP_ATTR = 35, OP_VROT = 36, OP_VXFORM = 37, OP_BLACKBODY = 38, OP_LUT = 39, OP_LFALLOFF = 40,
    OP_CAMDATA = 41, OP_SETN = 42, OP_DISP = 43, OP_VDISP = 44, OP_CURVES = 45, OP_TANGENT = 46,
    OP_WIRE = 47, OP_AO = 48, OP_BEVEL = 49, OP_SKY = 50, OP_GABOR = 51, OP_UNDISP = 52,
};

// ノードが読む、シェーディングする点の情報
struct ShadeCtx {
    float3 P;           // 位置（ワールド）
    float3 N;           // シェーディング法線（視点側を向く）
    float3 Ng;          // 幾何法線（視点側を向く）
    float3 I;           // 視点への方向
    float3 Ns;          // 補間した法線（裏返さない）
    float4 T;           // 接線（ワールド）, w 符号
    float2 uv;
    float3 dPdx, dPdy;  // バンプ用にずらす量（フィルタ幅込み）
    float2 duvdx, duvdy;
    uint   obj;         // GObject の番号
    uint   backfacing;
    uint   path;        // bit0 カメラ, bit1 影, bit2 拡散, bit3 光沢, bit4 鋭い, bit5 反射, bit6 透過
    float  ray_length;
    uint4  depth;       // x 全体, y 拡散, z 光沢, w 透明
    uint   trans_depth;
    float  foot;        // 光線の広がり（その点での 1 画素ほどの大きさ。ワイヤーフレームの画素幅用）
    // 当たった三角形（属性・ワイヤーフレーム用）。tri = 0xffffffff なら三角形なし（ボリュームの中など）
    uint   inst, mesh, tri;
    uint   xf;          // 1 = 三角形の頂点をインスタンスの行列でワールドへ移す
    float2 bary;        // 重心座標（2 番目・3 番目のコーナーの重み）
    float2 dbx, dby;    // バンプ用にずらしたときの重心座標の変化
};

// ---------------------------------------------------------------------------
// ハッシュ（util/hash.h）
// ---------------------------------------------------------------------------
inline uint rot_u(uint x, uint k) { return (x << k) | (x >> (32u - k)); }
#define NODE_HFINAL(a, b, c) { \
    c ^= b; c -= rot_u(b, 14u); a ^= c; a -= rot_u(c, 11u); b ^= a; b -= rot_u(a, 25u); \
    c ^= b; c -= rot_u(b, 16u); a ^= c; a -= rot_u(c, 4u); b ^= a; b -= rot_u(a, 14u); \
    c ^= b; c -= rot_u(b, 24u); }
#define NODE_HMIX(a, b, c) { \
    a -= c; a ^= rot_u(c, 4u); c += b; b -= a; b ^= rot_u(a, 6u); a += c; \
    c -= b; c ^= rot_u(b, 8u); b += a; a -= c; a ^= rot_u(c, 16u); c += b; \
    b -= a; b ^= rot_u(a, 19u); a += c; c -= b; c ^= rot_u(b, 4u); b += a; }

inline uint hash_uint1(uint kx) {
    uint a, b, c; a = b = c = 0xdeadbeefu + (1u << 2) + 13u;
    a += kx; NODE_HFINAL(a, b, c); return c;
}
inline uint hash_uint2(uint kx, uint ky) {
    uint a, b, c; a = b = c = 0xdeadbeefu + (2u << 2) + 13u;
    b += ky; a += kx; NODE_HFINAL(a, b, c); return c;
}
inline uint hash_uint3(uint kx, uint ky, uint kz) {
    uint a, b, c; a = b = c = 0xdeadbeefu + (3u << 2) + 13u;
    c += kz; b += ky; a += kx; NODE_HFINAL(a, b, c); return c;
}
inline uint hash_uint4(uint kx, uint ky, uint kz, uint kw) {
    uint a, b, c; a = b = c = 0xdeadbeefu + (4u << 2) + 13u;
    a += kx; b += ky; c += kz; NODE_HMIX(a, b, c);
    a += kw; NODE_HFINAL(a, b, c); return c;
}
inline float u2f_incl(uint n) { return float(n) * (1.0f / 4294967295.0f); }
inline float hash_f1(float k) { return u2f_incl(hash_uint1(as_type<uint>(k))); }
inline float hash_f2(float2 k) { return u2f_incl(hash_uint2(as_type<uint>(k.x), as_type<uint>(k.y))); }
inline float hash_f3(float3 k) { return u2f_incl(hash_uint3(as_type<uint>(k.x), as_type<uint>(k.y), as_type<uint>(k.z))); }
inline float hash_f4(float4 k) {
    return u2f_incl(hash_uint4(as_type<uint>(k.x), as_type<uint>(k.y), as_type<uint>(k.z), as_type<uint>(k.w)));
}
// 符号付きの右シフト（Cycles の int の >>）
inline uint3 sra16(uint3 v) { return as_type<uint3>(as_type<int3>(v) >> 16); }
inline uint2 sra16(uint2 v) { return as_type<uint2>(as_type<int2>(v) >> 16); }

inline float3 hash_i3_to_f3(int3 k) {
    uint3 v = as_type<uint3>(k) * 1664525u + 1013904223u;
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    v = v ^ sra16(v);
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    v &= 0x7FFFFFFFu;
    return float3(v) * (1.0f / 2147483648.0f);
}
inline float2 hash_i2_to_f2(int2 k) {
    uint2 v = as_type<uint2>(k) * 1664525u + 1013904223u;
    v.x += v.y * 1664525u; v.y += v.x * 1664525u;
    v = v ^ sra16(v);
    v.x += v.y * 1664525u; v.y += v.x * 1664525u;
    v &= 0x7FFFFFFFu;
    return float2(v) * (1.0f / 2147483648.0f);
}

// ---------------------------------------------------------------------------
// パーリンノイズ（kernel/svm/noise.h の SSE を使わない版）
// ---------------------------------------------------------------------------
inline float nd_fade(float t) { return t * t * t * (t * (t * 6.0f - 15.0f) + 10.0f); }
inline float nd_negif(float v, uint c) { return c != 0u ? -v : v; }
inline float nd_floorfrac(float x, thread int& i) { float f = floor(x); i = int(f); return x - f; }
inline uint hu(int x) { return as_type<uint>(x); }

inline float grad1(uint hash, float x) {
    uint h = hash & 15u; float g = float(1u + (h & 7u));
    return nd_negif(g, h & 8u) * x;
}
inline float grad2(uint hash, float x, float y) {
    uint h = hash & 7u; float u = h < 4u ? x : y; float v = 2.0f * (h < 4u ? y : x);
    return nd_negif(u, h & 1u) + nd_negif(v, h & 2u);
}
inline float grad3(uint hash, float x, float y, float z) {
    uint h = hash & 15u; float u = h < 8u ? x : y;
    float vt = (h == 12u || h == 14u) ? x : z; float v = h < 4u ? y : vt;
    return nd_negif(u, h & 1u) + nd_negif(v, h & 2u);
}
inline float grad4(uint hash, float x, float y, float z, float w) {
    uint h = hash & 31u; float u = h < 24u ? x : y; float v = h < 16u ? y : z; float s = h < 8u ? z : w;
    return nd_negif(u, h & 1u) + nd_negif(v, h & 2u) + nd_negif(s, h & 4u);
}
inline float bi_mix(float v0, float v1, float v2, float v3, float x, float y) {
    float x1 = 1.0f - x;
    return (1.0f - y) * (v0 * x1 + v1 * x) + y * (v2 * x1 + v3 * x);
}
inline float tri_mix(float v0, float v1, float v2, float v3, float v4, float v5, float v6, float v7,
                     float x, float y, float z) {
    float x1 = 1.0f - x, y1 = 1.0f - y, z1 = 1.0f - z;
    return z1 * (y1 * (v0 * x1 + v1 * x) + y * (v2 * x1 + v3 * x)) +
           z * (y1 * (v4 * x1 + v5 * x) + y * (v6 * x1 + v7 * x));
}
inline float perlin_1d(float x) {
    int X; float fx = nd_floorfrac(x, X); float u = nd_fade(fx);
    return mix(grad1(hash_uint1(hu(X)), fx), grad1(hash_uint1(hu(X + 1)), fx - 1.0f), u);
}
inline float perlin_2d(float x, float y) {
    int X, Y; float fx = nd_floorfrac(x, X), fy = nd_floorfrac(y, Y);
    float u = nd_fade(fx), v = nd_fade(fy);
    return bi_mix(grad2(hash_uint2(hu(X), hu(Y)), fx, fy),
                  grad2(hash_uint2(hu(X + 1), hu(Y)), fx - 1.0f, fy),
                  grad2(hash_uint2(hu(X), hu(Y + 1)), fx, fy - 1.0f),
                  grad2(hash_uint2(hu(X + 1), hu(Y + 1)), fx - 1.0f, fy - 1.0f), u, v);
}
inline float perlin_3d(float x, float y, float z) {
    int X, Y, Z;
    float fx = nd_floorfrac(x, X), fy = nd_floorfrac(y, Y), fz = nd_floorfrac(z, Z);
    float u = nd_fade(fx), v = nd_fade(fy), w = nd_fade(fz);
    return tri_mix(grad3(hash_uint3(hu(X), hu(Y), hu(Z)), fx, fy, fz),
                   grad3(hash_uint3(hu(X + 1), hu(Y), hu(Z)), fx - 1.0f, fy, fz),
                   grad3(hash_uint3(hu(X), hu(Y + 1), hu(Z)), fx, fy - 1.0f, fz),
                   grad3(hash_uint3(hu(X + 1), hu(Y + 1), hu(Z)), fx - 1.0f, fy - 1.0f, fz),
                   grad3(hash_uint3(hu(X), hu(Y), hu(Z + 1)), fx, fy, fz - 1.0f),
                   grad3(hash_uint3(hu(X + 1), hu(Y), hu(Z + 1)), fx - 1.0f, fy, fz - 1.0f),
                   grad3(hash_uint3(hu(X), hu(Y + 1), hu(Z + 1)), fx, fy - 1.0f, fz - 1.0f),
                   grad3(hash_uint3(hu(X + 1), hu(Y + 1), hu(Z + 1)), fx - 1.0f, fy - 1.0f, fz - 1.0f),
                   u, v, w);
}
inline float perlin_4d(float x, float y, float z, float w) {
    int X, Y, Z, W;
    float fx = nd_floorfrac(x, X), fy = nd_floorfrac(y, Y), fz = nd_floorfrac(z, Z), fw = nd_floorfrac(w, W);
    float u = nd_fade(fx), v = nd_fade(fy), t = nd_fade(fz), s = nd_fade(fw);
    float r[2];
    for (int k = 0; k < 2; k++) {
        uint Wk = hu(W + k); float fwk = fw - float(k);
        r[k] = tri_mix(grad4(hash_uint4(hu(X), hu(Y), hu(Z), Wk), fx, fy, fz, fwk),
                       grad4(hash_uint4(hu(X + 1), hu(Y), hu(Z), Wk), fx - 1.0f, fy, fz, fwk),
                       grad4(hash_uint4(hu(X), hu(Y + 1), hu(Z), Wk), fx, fy - 1.0f, fz, fwk),
                       grad4(hash_uint4(hu(X + 1), hu(Y + 1), hu(Z), Wk), fx - 1.0f, fy - 1.0f, fz, fwk),
                       grad4(hash_uint4(hu(X), hu(Y), hu(Z + 1), Wk), fx, fy, fz - 1.0f, fwk),
                       grad4(hash_uint4(hu(X + 1), hu(Y), hu(Z + 1), Wk), fx - 1.0f, fy, fz - 1.0f, fwk),
                       grad4(hash_uint4(hu(X), hu(Y + 1), hu(Z + 1), Wk), fx, fy - 1.0f, fz - 1.0f, fwk),
                       grad4(hash_uint4(hu(X + 1), hu(Y + 1), hu(Z + 1), Wk), fx - 1.0f, fy - 1.0f, fz - 1.0f, fwk),
                       u, v, t);
    }
    return mix(r[0], r[1], s);
}

// 符号付きノイズ（-1..1 くらい）。p の先頭 dims 成分を使う
inline float snoise(float4 p, uint dims) {
    float4 pc = select(float4(0.0f), float4(0.5f), abs(p) >= 1000000.0f);
    p = fmod(p, 100000.0f) + pc;
    switch (dims) {
        case 1: return 0.2500f * perlin_1d(p.x);
        case 2: return 0.6616f * perlin_2d(p.x, p.y);
        case 3: return 0.9820f * perlin_3d(p.x, p.y, p.z);
        default: return 0.8344f * perlin_4d(p.x, p.y, p.z, p.w);
    }
}

// --- フラクタル（kernel/svm/fractal_noise.h） ---
inline float noise_fbm(float4 p, uint dims, float detail, float roughness, float lacunarity, bool normalize) {
    float fscale = 1.0f, amp = 1.0f, maxamp = 0.0f, sum = 0.0f;
    for (int i = 0; i <= int(detail); i++) {
        float t = snoise(fscale * p, dims);
        sum += t * amp; maxamp += amp; amp *= roughness; fscale *= lacunarity;
    }
    float rmd = detail - floor(detail);
    if (rmd != 0.0f) {
        float t = snoise(fscale * p, dims);
        float sum2 = sum + t * amp;
        return normalize ? mix(0.5f * sum / maxamp + 0.5f, 0.5f * sum2 / (maxamp + amp) + 0.5f, rmd)
                         : mix(sum, sum2, rmd);
    }
    return normalize ? 0.5f * sum / maxamp + 0.5f : sum;
}
inline float noise_multi_fractal(float4 p, uint dims, float detail, float roughness, float lacunarity) {
    float value = 1.0f, pwr = 1.0f;
    for (int i = 0; i <= int(detail); i++) {
        value *= (pwr * snoise(p, dims) + 1.0f); pwr *= roughness; p *= lacunarity;
    }
    float rmd = detail - floor(detail);
    if (rmd != 0.0f) value *= (rmd * pwr * snoise(p, dims) + 1.0f);
    return value;
}
inline float noise_hetero_terrain(float4 p, uint dims, float detail, float roughness, float lacunarity, float offset) {
    float pwr = roughness;
    float value = offset + snoise(p, dims);
    p *= lacunarity;
    for (int i = 1; i <= int(detail); i++) {
        float inc = (snoise(p, dims) + offset) * pwr * value;
        value += inc; pwr *= roughness; p *= lacunarity;
    }
    float rmd = detail - floor(detail);
    if (rmd != 0.0f) value += rmd * ((snoise(p, dims) + offset) * pwr * value);
    return value;
}
inline float noise_hybrid_multi_fractal(float4 p, uint dims, float detail, float roughness, float lacunarity,
                                        float offset, float gain) {
    float pwr = 1.0f, value = 0.0f, weight = 1.0f;
    for (int i = 0; (weight > 0.001f) && (i <= int(detail)); i++) {
        weight = min(weight, 1.0f);
        float signal = (snoise(p, dims) + offset) * pwr;
        pwr *= roughness; value += weight * signal; weight *= gain * signal; p *= lacunarity;
    }
    float rmd = detail - floor(detail);
    if ((rmd != 0.0f) && (weight > 0.001f)) {
        weight = min(weight, 1.0f);
        value += rmd * weight * ((snoise(p, dims) + offset) * pwr);
    }
    return value;
}
inline float noise_ridged_multi_fractal(float4 p, uint dims, float detail, float roughness, float lacunarity,
                                        float offset, float gain) {
    float pwr = roughness;
    float signal = offset - abs(snoise(p, dims));
    signal *= signal;
    float value = signal, weight = 1.0f;
    for (int i = 1; i <= int(detail); i++) {
        p *= lacunarity;
        weight = saturate(signal * gain);
        signal = offset - abs(snoise(p, dims));
        signal *= signal; signal *= weight;
        value += signal * pwr; pwr *= roughness;
    }
    return value;
}
inline float noise_select(float4 p, uint dims, float detail, float roughness, float lacunarity, float offset,
                          float gain, uint type, bool normalize) {
    switch (type) {
        case 0: return noise_multi_fractal(p, dims, detail, roughness, lacunarity);
        case 1: return noise_fbm(p, dims, detail, roughness, lacunarity, normalize);
        case 2: return noise_hybrid_multi_fractal(p, dims, detail, roughness, lacunarity, offset, gain);
        case 3: return noise_ridged_multi_fractal(p, dims, detail, roughness, lacunarity, offset, gain);
        default: return noise_hetero_terrain(p, dims, detail, roughness, lacunarity, offset);
    }
}
// random_float*_offset（1 次元だけ別のハッシュ）
inline float4 noise_offset(float seed, uint dims) {
    if (dims == 1u) return float4(100.0f + hash_f1(seed) * 100.0f);
    float4 o;
    for (uint i = 0; i < 4u; i++) o[i] = 100.0f + hash_f2(float2(seed, float(i))) * 100.0f;
    return o;
}

// Noise Texture（kernel/svm/noisetex.h）。xyz 色, w 値
inline float4 node_noise(float3 v, float w, float scale, float detail, float roughness, float lacunarity,
                         float offset, float gain, float distortion, uint dims, uint type, bool normalize, bool value_only) {
    detail = clamp(detail, 0.0f, 15.0f);
    roughness = max(roughness, 0.0f);
    v *= scale; w *= scale;
    float4 p = dims == 1u ? float4(w, 0.0f, 0.0f, 0.0f) : dims == 2u ? float4(v.x, v.y, 0.0f, 0.0f)
             : dims == 3u ? float4(v, 0.0f) : float4(v, w);
    if (distortion != 0.0f) {
        float4 d = 0.0f;
        for (uint i = 0; i < dims; i++) d[i] = snoise(p + noise_offset(float(i), dims), dims) * distortion;
        p += d;
    }
    float value = noise_select(p, dims, detail, roughness, lacunarity, offset, gain, type, normalize);
    if (value_only) return float4(value);
    float s1 = dims == 1u ? 1.0f : float(dims);
    float c1 = noise_select(p + noise_offset(s1, dims), dims, detail, roughness, lacunarity, offset, gain, type, normalize);
    float c2 = noise_select(p + noise_offset(s1 + 1.0f, dims), dims, detail, roughness, lacunarity, offset, gain, type, normalize);
    return float4(value, c1, c2, value);
}

// ---------------------------------------------------------------------------
// Gabor Texture（kernel/svm/gabor.h）。x 値, y 位相, z 強さ
// ---------------------------------------------------------------------------
constant int GABOR_IMPULSES = 8;
inline float2 gabor_polar(float r, float a) { return float2(r * cos(a), r * sin(a)); }
inline float gabor_window(float d2) {
    float hann = 0.5f + 0.5f * cos(PI * d2);
    float gauss = exp(-PI * d2);
    return gauss * hann;
}
inline float2 gabor_noise_2d(float2 co, float freq, float iso, float base) {
    float2 cp = floor(co), lp = co - cp;
    float2 sum = float2(0.0f);
    for (int j = -1; j <= 1; j++) {
        for (int i = -1; i <= 1; i++) {
            float2 off = float2(float(i), float(j));
            float2 cell = cp + off, pos = lp - off;
            float2 n = float2(0.0f);
            for (int k = 0; k < GABOR_IMPULSES; ++k) {
                float3 so = float3(cell.x, cell.y, float(k * 3));
                float3 sc = float3(cell.x, cell.y, float(k * 3 + 1));
                float3 sw = float3(cell.x, cell.y, float(k * 3 + 2));
                float ro = (hash_f3(so) - 0.5f) * PI;
                float orient = base + ro * iso;
                float2 center = float2(hash_f3(sc), hash_f3(float3(sc.z, sc.x, sc.y)));
                float2 pk = pos - center;
                float d2 = dot(pk, pk);
                if (d2 >= 1.0f) continue;
                float wgt = hash_f3(sw) < 0.5f ? -1.0f : 1.0f;
                float ang = 2.0f * PI * dot(pk, gabor_polar(freq, orient));
                n += wgt * gabor_polar(gabor_window(d2), ang);
            }
            sum += n;
        }
    }
    return sum;
}
inline float3 gabor_orient_3d(float3 o, float iso, float4 seed) {
    if (iso == 0.0f) return o;
    float incl = acos(o.z);
    float azim = (o.y < 0.0f ? -1.0f : 1.0f) * acos(o.x / length(float2(o.x, o.y)));
    float2 ra = float2(hash_f4(seed), hash_f4(float4(seed.z, seed.x, seed.w, seed.y))) * PI;
    incl += ra.x * iso;
    azim += ra.y * iso;
    return float3(sin(incl) * cos(azim), sin(incl) * sin(azim), cos(incl));
}
inline float2 gabor_noise_3d(float3 co, float freq, float iso, float3 base) {
    float3 cp = floor(co), lp = co - cp;
    float2 sum = float2(0.0f);
    for (int kk = -1; kk <= 1; kk++) {
        for (int j = -1; j <= 1; j++) {
            for (int i = -1; i <= 1; i++) {
                float3 off = float3(float(i), float(j), float(kk));
                float3 cell = cp + off, pos = lp - off;
                float2 n = float2(0.0f);
                for (int k = 0; k < GABOR_IMPULSES; ++k) {
                    float4 so = float4(cell, float(k * 3));
                    float4 sc = float4(cell, float(k * 3 + 1));
                    float4 sw = float4(cell, float(k * 3 + 2));
                    float3 orient = gabor_orient_3d(base, iso, so);
                    float3 center = float3(hash_f4(sc), hash_f4(float4(sc.z, sc.x, sc.w, sc.y)), hash_f4(float4(sc.w, sc.z, sc.y, sc.x)));
                    float3 pk = pos - center;
                    float d2 = dot(pk, pk);
                    if (d2 >= 1.0f) continue;
                    float wgt = hash_f4(sw) < 0.5f ? -1.0f : 1.0f;
                    float ang = 2.0f * PI * dot(pk, freq * orient);
                    n += wgt * gabor_polar(gabor_window(d2), ang);
                }
                sum += n;
            }
        }
    }
    return sum;
}
// p は Scale を掛けた座標。type 0 = 2D, 1 = 3D
inline float4 node_gabor(float3 p, float freq, float iso, float orient2, float3 orient3, uint type) {
    float2 ph;
    float sd;
    if (type == 0u) {
        ph = gabor_noise_2d(p.xy, freq, iso, orient2);
        sd = sqrt(float(GABOR_IMPULSES) * 0.5f * 0.25f);
    } else {
        ph = gabor_noise_3d(p, freq, iso, normalize(orient3));
        sd = sqrt(float(GABOR_IMPULSES) * 0.5f * (1.0f / (4.0f * 1.41421356237309504880f)));
    }
    float norm = 6.0f * sd;
    return float4((ph.y / norm) * 0.5f + 0.5f, (atan2(ph.y, ph.x) + PI) / (2.0f * PI), length(ph) / norm, 1.0f);
}

// ---------------------------------------------------------------------------
// ボロノイ（kernel/svm/voronoi.h の 2D / 3D）
// ---------------------------------------------------------------------------
struct VorParams {
    float scale, detail, roughness, lacunarity, smoothness, exponent, randomness, max_distance;
    bool normalize;
    uint feature, metric;
    bool d2;   // 2 次元
};
inline float vor_dist(float3 a, float3 b, thread const VorParams& p) {
    float3 d = abs(a - b);
    switch (p.metric) {
        case 0: return distance(a, b);
        case 1: return d.x + d.y + d.z;
        case 2: return max(d.x, max(d.y, d.z));
        default: {
            float3 q = pow(d, float3(p.exponent));
            if (p.d2) q.z = 0.0f;
            return pow(q.x + q.y + q.z, 1.0f / p.exponent);
        }
    }
}
inline float vor_bound(float3 a, float3 b, thread const VorParams& p) {
    float3 d = abs(a - b);
    switch (p.metric) {
        case 0: return dot(a - b, a - b);
        case 1: return d.x + d.y + d.z;
        case 2: return max(d.x, max(d.y, d.z));
        default: {
            float3 q = pow(d, float3(p.exponent));
            if (p.d2) q.z = 0.0f;
            return q.x + q.y + q.z;
        }
    }
}
inline float3 vor_point(int3 c, thread const VorParams& p) {
    return p.d2 ? float3(hash_i2_to_f2(c.xy), 0.0f) : hash_i3_to_f3(c);
}
struct VorOut { float distance; float3 color; float3 position; };

inline VorOut voronoi_f1(thread const VorParams& p, float3 coord) {
    float3 cf = floor(coord); float3 lp = coord - cf; int3 cp = int3(cf);
    float md = FLT_MAX; int3 to = 0; float3 tp = 0.0f;
    int kr = p.d2 ? 0 : 1;
    for (int k = -kr; k <= kr; k++) for (int j = -1; j <= 1; j++) for (int i = -1; i <= 1; i++) {
        int3 co = int3(i, j, k);
        float3 pp = float3(co) + vor_point(cp + co, p) * p.randomness;
        float d = vor_bound(pp, lp, p);
        if (d < md) { to = co; md = d; tp = pp; }
    }
    VorOut o;
    o.distance = vor_dist(tp, lp, p);
    o.color = hash_i3_to_f3(cp + to);
    o.position = tp + cf;
    return o;
}
inline VorOut voronoi_smooth_f1(thread const VorParams& p, float3 coord) {
    float3 cf = floor(coord); float3 lp = coord - cf; int3 cp = int3(cf);
    float sd = 0.0f; float3 sc = 0.0f, spos = 0.0f; float h = -1.0f;
    int kr = p.d2 ? 0 : 2;
    for (int k = -kr; k <= kr; k++) for (int j = -2; j <= 2; j++) for (int i = -2; i <= 2; i++) {
        int3 co = int3(i, j, k);
        float3 pp = float3(co) + vor_point(cp + co, p) * p.randomness;
        float d = vor_dist(pp, lp, p);
        h = h == -1.0f ? 1.0f : smoothstep(0.0f, 1.0f, 0.5f + 0.5f * (sd - d) / p.smoothness);
        float corr = p.smoothness * h * (1.0f - h);
        sd = mix(sd, d, h) - corr;
        corr /= 1.0f + 3.0f * p.smoothness;
        float3 cc = hash_i3_to_f3(cp + co);
        sc = mix(sc, cc, h) - corr;
        spos = mix(spos, pp, h) - corr;
    }
    VorOut o;
    o.distance = sd; o.color = sc; o.position = cf + spos;
    if (p.d2) o.position.z = 0.0f;
    return o;
}
inline VorOut voronoi_f2(thread const VorParams& p, float3 coord) {
    float3 cf = floor(coord); float3 lp = coord - cf; int3 cp = int3(cf);
    float d1 = FLT_MAX, d2 = FLT_MAX; int3 o1 = 0, o2 = 0; float3 p1 = 0.0f, p2 = 0.0f;
    int kr = p.d2 ? 0 : 1;
    for (int k = -kr; k <= kr; k++) for (int j = -1; j <= 1; j++) for (int i = -1; i <= 1; i++) {
        int3 co = int3(i, j, k);
        float3 pp = float3(co) + vor_point(cp + co, p) * p.randomness;
        float d = vor_dist(pp, lp, p);
        if (d < d1) { d2 = d1; d1 = d; o2 = o1; o1 = co; p2 = p1; p1 = pp; }
        else if (d < d2) { d2 = d; o2 = co; p2 = pp; }
    }
    VorOut o;
    o.distance = d2; o.color = hash_i3_to_f3(cp + o2); o.position = p2 + cf;
    return o;
}
inline float voronoi_edge(thread const VorParams& p, float3 coord) {
    float3 cf = floor(coord); float3 lp = coord - cf; int3 cp = int3(cf);
    float3 vc = 0.0f; float md = FLT_MAX;
    int kr = p.d2 ? 0 : 1;
    for (int k = -kr; k <= kr; k++) for (int j = -1; j <= 1; j++) for (int i = -1; i <= 1; i++) {
        int3 co = int3(i, j, k);
        float3 vp = float3(co) + vor_point(cp + co, p) * p.randomness - lp;
        float d = dot(vp, vp);
        if (d < md) { md = d; vc = vp; }
    }
    md = FLT_MAX;
    for (int k = -kr; k <= kr; k++) for (int j = -1; j <= 1; j++) for (int i = -1; i <= 1; i++) {
        int3 co = int3(i, j, k);
        float3 vp = float3(co) + vor_point(cp + co, p) * p.randomness - lp;
        float3 pe = vp - vc;
        if (dot(pe, pe) > 0.0001f) md = min(md, dot((vc + vp) / 2.0f, normalize(pe)));
    }
    return md;
}
inline float voronoi_radius(thread const VorParams& p, float3 coord) {
    float3 cf = floor(coord); float3 lp = coord - cf; int3 cp = int3(cf);
    float3 cpt = 0.0f; int3 cpo = 0; float md = FLT_MAX;
    int kr = p.d2 ? 0 : 1;
    for (int k = -kr; k <= kr; k++) for (int j = -1; j <= 1; j++) for (int i = -1; i <= 1; i++) {
        int3 co = int3(i, j, k);
        float3 pp = float3(co) + vor_point(cp + co, p) * p.randomness;
        float3 dd = pp - lp; float d = dot(dd, dd);
        if (d < md) { md = d; cpt = pp; cpo = co; }
    }
    md = FLT_MAX; float3 cc = 0.0f;
    for (int k = -kr; k <= kr; k++) for (int j = -1; j <= 1; j++) for (int i = -1; i <= 1; i++) {
        if (i == 0 && j == 0 && k == 0) continue;
        int3 co = int3(i, j, k) + cpo;
        float3 pp = float3(co) + vor_point(cp + co, p) * p.randomness;
        float3 dd = cpt - pp; float d = dot(dd, dd);
        if (d < md) { md = d; cc = pp; }
    }
    return distance(cc, cpt) / 2.0f;
}
inline VorOut fractal_voronoi(thread const VorParams& p, float3 coord) {
    float amplitude = 1.0f, max_amplitude = 0.0f, scale = 1.0f;
    VorOut out; out.distance = 0.0f; out.color = 0.0f; out.position = 0.0f;
    bool zero_input = p.detail == 0.0f || p.roughness == 0.0f;
    for (int i = 0; i <= int(ceil(p.detail)); ++i) {
        VorOut oc = p.feature == 1u ? voronoi_f2(p, coord * scale)
                  : (p.feature == 2u && p.smoothness != 0.0f) ? voronoi_smooth_f1(p, coord * scale)
                  : voronoi_f1(p, coord * scale);
        if (zero_input) { max_amplitude = 1.0f; out = oc; break; }
        if (float(i) <= p.detail) {
            max_amplitude += amplitude;
            out.distance += oc.distance * amplitude;
            out.color += oc.color * amplitude;
            out.position = mix(out.position, oc.position / scale, amplitude);
            scale *= p.lacunarity;
            amplitude *= p.roughness;
        } else {
            float rmd = p.detail - floor(p.detail);
            if (rmd != 0.0f) {
                max_amplitude = mix(max_amplitude, max_amplitude + amplitude, rmd);
                out.distance = mix(out.distance, out.distance + oc.distance * amplitude, rmd);
                out.color = mix(out.color, out.color + oc.color * amplitude, rmd);
                out.position = mix(out.position, mix(out.position, oc.position / scale, amplitude), rmd);
            }
        }
    }
    if (p.normalize) {
        out.distance /= max_amplitude * p.max_distance;
        out.color /= max_amplitude;
    }
    out.position = p.scale != 0.0f ? out.position / p.scale : float3(0.0f);
    return out;
}
inline float fractal_voronoi_edge(thread const VorParams& p, float3 coord) {
    float amplitude = 1.0f, max_amplitude = p.max_distance, scale = 1.0f, dist = 8.0f;
    bool zero_input = p.detail == 0.0f || p.roughness == 0.0f;
    for (int i = 0; i <= int(ceil(p.detail)); ++i) {
        float od = voronoi_edge(p, coord * scale);
        if (zero_input) { dist = od; break; }
        if (float(i) <= p.detail) {
            max_amplitude = mix(max_amplitude, p.max_distance / scale, amplitude);
            dist = mix(dist, min(dist, od / scale), amplitude);
            scale *= p.lacunarity;
            amplitude *= p.roughness;
        } else {
            float rmd = p.detail - floor(p.detail);
            if (rmd != 0.0f) {
                float la = mix(max_amplitude, p.max_distance / scale, amplitude);
                max_amplitude = mix(max_amplitude, la, rmd);
                float ld = mix(dist, min(dist, od / scale), amplitude);
                dist = mix(dist, min(dist, ld), rmd);
            }
        }
    }
    if (p.normalize) dist /= max_amplitude;
    return dist;
}

// ---------------------------------------------------------------------------
// 色（util/color.h, kernel/svm/color_util.h）
// ---------------------------------------------------------------------------
inline float3 rgb_to_hsv(float3 rgb) {
    float cmax = max(rgb.x, max(rgb.y, rgb.z));
    float cmin = min(rgb.x, min(rgb.y, rgb.z));
    float cdelta = cmax - cmin;
    float v = cmax, s = 0.0f, h = 0.0f;
    if (cmax != 0.0f) s = cdelta / cmax;
    if (s != 0.0f) {
        float3 c = (float3(cmax) - rgb) / cdelta;
        if (rgb.x == cmax) h = c.z - c.y;
        else if (rgb.y == cmax) h = 2.0f + c.x - c.z;
        else h = 4.0f + c.y - c.x;
        h /= 6.0f;
        if (h < 0.0f) h += 1.0f;
    }
    return float3(h, s, v);
}
inline float3 hsv_to_rgb(float3 hsv) {
    float h = hsv.x, s = hsv.y, v = hsv.z;
    if (s == 0.0f) return float3(v);
    if (h == 1.0f) h = 0.0f;
    h *= 6.0f;
    float i = floor(h), f = h - i;
    float p = v * (1.0f - s), q = v * (1.0f - s * f), t = v * (1.0f - s * (1.0f - f));
    if (i == 0.0f) return float3(v, t, p);
    if (i == 1.0f) return float3(q, v, p);
    if (i == 2.0f) return float3(p, v, t);
    if (i == 3.0f) return float3(p, q, v);
    if (i == 4.0f) return float3(t, p, v);
    return float3(v, p, q);
}
inline float3 rgb_to_hsl(float3 rgb) {
    float cmax = max(rgb.x, max(rgb.y, rgb.z));
    float cmin = min(rgb.x, min(rgb.y, rgb.z));
    float l = min(1.0f, (cmax + cmin) / 2.0f), h = 0.0f, s = 0.0f;
    if (cmax != cmin) {
        float cd = cmax - cmin;
        s = l > 0.5f ? cd / (2.0f - cmax - cmin) : cd / (cmax + cmin);
        if (cmax == rgb.x) h = (rgb.y - rgb.z) / cd + (rgb.y < rgb.z ? 6.0f : 0.0f);
        else if (cmax == rgb.y) h = (rgb.z - rgb.x) / cd + 2.0f;
        else h = (rgb.x - rgb.y) / cd + 4.0f;
    }
    return float3(h / 6.0f, s, l);
}
inline float3 hsl_to_rgb(float3 hsl) {
    float h = hsl.x, s = hsl.y, l = hsl.z;
    float nr = clamp(abs(h * 6.0f - 3.0f) - 1.0f, 0.0f, 1.0f);
    float ng = clamp(2.0f - abs(h * 6.0f - 2.0f), 0.0f, 1.0f);
    float nb = clamp(2.0f - abs(h * 6.0f - 4.0f), 0.0f, 1.0f);
    float chroma = (1.0f - abs(2.0f * l - 1.0f)) * s;
    return float3((nr - 0.5f) * chroma + l, (ng - 0.5f) * chroma + l, (nb - 0.5f) * chroma + l);
}
inline float3 interp3(float3 a, float3 b, float t) { return a + t * (b - a); }

inline float dodge1(float o, float t, float c2) {
    if (o == 0.0f) return o;
    float tmp = 1.0f - t * c2;
    if (tmp <= 0.0f) return 1.0f;
    tmp = o / tmp;
    return tmp > 1.0f ? 1.0f : tmp;
}
inline float burn1(float o, float tm, float t, float c2) {
    float tmp = tm + t * c2;
    if (tmp <= 0.0f) return 0.0f;
    return clamp(1.0f - (1.0f - o) / tmp, 0.0f, 1.0f);
}
inline float overlay1(float o, float tm, float t, float c2) {
    return o < 0.5f ? o * (tm + 2.0f * t * c2) : 1.0f - (tm + 2.0f * t * (1.0f - c2)) * (1.0f - o);
}

inline float3 svm_mix(uint type, float t, float3 c1, float3 c2) {
    float tm = 1.0f - t;
    switch (type) {
        case 0: return (1.0f - t) * c1 + t * c2;
        case 1: return c1 + t * c2;
        case 2: return c1 * (float3(tm) + t * c2);
        case 3: return c1 - t * c2;
        case 4: return 1.0f - (float3(tm) + t * (1.0f - c2)) * (1.0f - c1);
        case 5: {
            float3 o = c1;
            if (c2.x != 0.0f) o.x = tm * o.x + t * o.x / c2.x;
            if (c2.y != 0.0f) o.y = tm * o.y + t * o.y / c2.y;
            if (c2.z != 0.0f) o.z = tm * o.z + t * o.z / c2.z;
            return o;
        }
        case 6: return interp3(c1, abs(c1 - c2), t);
        case 7: return interp3(c1, min(c1, c2), t);
        case 8: return interp3(c1, max(c1, c2), t);
        case 9: return float3(overlay1(c1.x, tm, t, c2.x), overlay1(c1.y, tm, t, c2.y), overlay1(c1.z, tm, t, c2.z));
        case 10: return float3(dodge1(c1.x, t, c2.x), dodge1(c1.y, t, c2.y), dodge1(c1.z, t, c2.z));
        case 11: return float3(burn1(c1.x, tm, t, c2.x), burn1(c1.y, tm, t, c2.y), burn1(c1.z, tm, t, c2.z));
        case 12: {
            float3 h2 = rgb_to_hsv(c2);
            if (h2.y == 0.0f) return c1;
            float3 h = rgb_to_hsv(c1); h.x = h2.x;
            return interp3(c1, hsv_to_rgb(h), t);
        }
        case 13: {
            float3 h = rgb_to_hsv(c1);
            if (h.y == 0.0f) return c1;
            float3 h2 = rgb_to_hsv(c2);
            h.y = tm * h.y + t * h2.y;
            return hsv_to_rgb(h);
        }
        case 14: {
            float3 h = rgb_to_hsv(c1), h2 = rgb_to_hsv(c2);
            h.z = tm * h.z + t * h2.z;
            return hsv_to_rgb(h);
        }
        case 15: {
            float3 h2 = rgb_to_hsv(c2);
            if (h2.y == 0.0f) return c1;
            float3 h = rgb_to_hsv(c1); h.x = h2.x; h.y = h2.y;
            return interp3(c1, hsv_to_rgb(h), t);
        }
        case 16: {
            float3 scr = 1.0f - (1.0f - c2) * (1.0f - c1);
            return tm * c1 + t * ((1.0f - c1) * c2 * c1 + c1 * scr);
        }
        case 17: return c1 + t * (2.0f * c2 - 1.0f);
        case 18: return max(interp3(c1, c1 + c2 - 2.0f * c1 * c2, t), float3(0.0f));
        default: return 0.0f;
    }
}

// ---------------------------------------------------------------------------
// Math / Vector Math（kernel/svm/math_util.h）
// ---------------------------------------------------------------------------
inline float safe_div(float a, float b) { return b != 0.0f ? a / b : 0.0f; }
inline float compat_powf(float x, float y) {
    if (y == 0.0f) return 1.0f;
    if (x == 0.0f) return 0.0f;
    if (x < 0.0f) return fmod(-y, 2.0f) == 0.0f ? pow(-x, y) : -pow(-x, y);
    return pow(x, y);
}
inline float safe_powf(float a, float b) {
    if (a < 0.0f && b != float(int(b))) return 0.0f;
    return compat_powf(a, b);
}
inline float compat_sign(float f) { return f == 0.0f ? 0.0f : (f < 0.0f ? -1.0f : 1.0f); }
inline float wrapf(float v, float mx, float mn) {
    float r = mx - mn;
    return r != 0.0f ? v - r * floor((v - mn) / r) : mn;
}
inline float smoothminf(float a, float b, float k) {
    if (k != 0.0f) {
        float h = max(k - abs(a - b), 0.0f) / k;
        return min(a, b) - h * h * h * k * (1.0f / 6.0f);
    }
    return min(a, b);
}
inline float svm_math(uint type, float a, float b, float c) {
    switch (type) {
        case 0: return a + b;
        case 1: return a - b;
        case 2: return a * b;
        case 3: return safe_div(a, b);
        case 4: return sin(a);
        case 5: return cos(a);
        case 6: return tan(a);
        case 7: return asin(clamp(a, -1.0f, 1.0f));
        case 8: return acos(clamp(a, -1.0f, 1.0f));
        case 9: return atan(a);
        case 10: return safe_powf(a, b);
        case 11: return (a <= 0.0f || b <= 0.0f) ? 0.0f : safe_div(log(a), log(b));
        case 12: return min(a, b);
        case 13: return max(a, b);
        case 14: return floor(a + 0.5f);
        case 15: return a < b ? 1.0f : 0.0f;
        case 16: return a > b ? 1.0f : 0.0f;
        case 17: return b != 0.0f ? fmod(a, b) : 0.0f;
        case 18: return abs(a);
        case 19: return (a == 0.0f && b == 0.0f) ? 0.0f : atan2(a, b);
        case 20: return floor(a);
        case 21: return ceil(a);
        case 22: return a - floor(a);
        case 23: return sqrt(max(a, 0.0f));
        case 24: return a > 0.0f ? rsqrt(a) : 0.0f;
        case 25: return compat_sign(a);
        case 26: return exp(a);
        case 27: return a * (PI / 180.0f);
        case 28: return a * (180.0f / PI);
        case 29: return sinh(a);
        case 30: return cosh(a);
        case 31: return tanh(a);
        case 32: return a >= 0.0f ? floor(a) : ceil(a);
        case 33: return floor(safe_div(a, b)) * b;
        case 34: return wrapf(a, b, c);
        case 35: return ((a == b) || (abs(a - b) <= max(c, FLT_EPSILON))) ? 1.0f : 0.0f;
        case 36: return a * b + c;
        case 37: { float f = (a - b) / (b * 2.0f); return b != 0.0f ? abs((f - floor(f)) * b * 2.0f - b) : 0.0f; }
        case 38: return smoothminf(a, b, c);
        case 39: return -smoothminf(-a, -b, c);
        case 40: return b != 0.0f ? a - floor(a / b) * b : 0.0f;
        default: return 0.0f;
    }
}
inline float3 safe_div3(float3 a, float3 b) {
    return float3(safe_div(a.x, b.x), safe_div(a.y, b.y), safe_div(a.z, b.z));
}
inline float3 safe_norm(float3 a) { float t = length(a); return t != 0.0f ? a * (1.0f / t) : a; }
inline float3 safe_fmod3(float3 a, float3 b) {
    return float3(b.x != 0.0f ? fmod(a.x, b.x) : 0.0f, b.y != 0.0f ? fmod(a.y, b.y) : 0.0f, b.z != 0.0f ? fmod(a.z, b.z) : 0.0f);
}
inline float3 safe_floored_fmod3(float3 a, float3 b) {
    return float3(b.x != 0.0f ? a.x - floor(a.x / b.x) * b.x : 0.0f,
                  b.y != 0.0f ? a.y - floor(a.y / b.y) * b.y : 0.0f,
                  b.z != 0.0f ? a.z - floor(a.z / b.z) * b.z : 0.0f);
}
// 結果: xyz ベクトル, w 値
inline float4 svm_vector_math(uint type, float3 a, float3 b, float3 c, float s) {
    switch (type) {
        case 0: return float4(a + b, 0.0f);
        case 1: return float4(a - b, 0.0f);
        case 2: return float4(a * b, 0.0f);
        case 3: return float4(safe_div3(a, b), 0.0f);
        case 4: return float4(cross(a, b), 0.0f);
        case 5: { float l2 = dot(b, b); return float4(l2 != 0.0f ? (dot(a, b) / l2) * b : float3(0.0f), 0.0f); }
        case 6: { float3 n = safe_norm(b); return float4(a - 2.0f * dot(n, a) * n, 0.0f); }
        case 7: return float4(dot(a, b));
        case 8: return float4(distance(a, b));
        case 9: return float4(length(a));
        case 10: return float4(a * s, 0.0f);
        case 11: return float4(safe_norm(a), 0.0f);
        case 12: return float4(floor(safe_div3(a, b)) * b, 0.0f);
        case 13: return float4(floor(a), 0.0f);
        case 14: return float4(ceil(a), 0.0f);
        case 15: return float4(safe_fmod3(a, b), 0.0f);
        case 16: return float4(a - floor(a), 0.0f);
        case 17: return float4(abs(a), 0.0f);
        case 18: return float4(min(a, b), 0.0f);
        case 19: return float4(max(a, b), 0.0f);
        case 20: return float4(safe_floored_fmod3(a - c, b - c) + c, 0.0f);
        case 21: return float4(sin(a), 0.0f);
        case 22: return float4(cos(a), 0.0f);
        case 23: return float4(tan(a), 0.0f);
        case 24: {
            float3 n = safe_norm(b);
            float k = 1.0f - s * s * (1.0f - dot(n, a) * dot(n, a));
            return float4(k < 0.0f ? float3(0.0f) : s * a - (s * dot(n, a) + sqrt(k)) * n, 0.0f);
        }
        case 25: return float4(dot(c, b) < 0.0f ? a : -a, 0.0f);
        case 26: return float4(a * b + c, 0.0f);
        case 27: return float4(safe_powf(a.x, b.x), safe_powf(a.y, b.y), safe_powf(a.z, b.z), 0.0f);
        case 28: return float4(compat_sign(a.x), compat_sign(a.y), compat_sign(a.z), 0.0f);
        case 29: return float4(floor(a + 0.5f), 0.0f);
        default: return 0.0f;
    }
}

inline float map_range1(uint type, float v, float fmin, float fmax, float tmin, float tmax, float steps) {
    if (fmax == fmin) return 0.0f;
    float f = v;
    switch (type) {
        case 1: f = (v - fmin) / (fmax - fmin); f = steps > 0.0f ? floor(f * (steps + 1.0f)) / steps : 0.0f; break;
        case 2: f = fmin > fmax ? 1.0f - smoothstep(fmax, fmin, f) : smoothstep(fmin, fmax, f); break;
        case 3: {
            float e0 = fmin > fmax ? fmax : fmin, e1 = fmin > fmax ? fmin : fmax;
            float x = clamp(safe_div(f - e0, e1 - e0), 0.0f, 1.0f);
            x = x * x * x * (x * (x * 6.0f - 15.0f) + 10.0f);
            f = fmin > fmax ? 1.0f - x : x;
            break;
        }
        default: f = (v - fmin) / (fmax - fmin); break;
    }
    return tmin + f * (tmax - tmin);
}
inline float3 map_range3(uint type, float3 v, float3 fmin, float3 fmax, float3 tmin, float3 tmax, float3 steps) {
    float3 f = safe_div3(v - fmin, fmax - fmin);
    switch (type) {
        case 1: f = float3(steps.x > 0.0f ? floor(f.x * (steps.x + 1.0f)) / steps.x : 0.0f,
                           steps.y > 0.0f ? floor(f.y * (steps.y + 1.0f)) / steps.y : 0.0f,
                           steps.z > 0.0f ? floor(f.z * (steps.z + 1.0f)) / steps.z : 0.0f); break;
        case 2: f = clamp(f, 0.0f, 1.0f); f = (3.0f - 2.0f * f) * (f * f); break;
        case 3: f = clamp(f, 0.0f, 1.0f); f = f * f * f * (f * (f * 6.0f - 15.0f) + 10.0f); break;
        default: break;
    }
    return tmin + f * (tmax - tmin);
}
inline float clamp_range(float v, float a, float b) { return a > b ? clamp(v, b, a) : clamp(v, a, b); }

// Mapping（kernel/svm/mapping_util.h）。回転は euler_to_transform の行
inline float3 node_mapping(uint type, float3 v, float3 loc, float3 rot, float3 scl) {
    float cx = cos(rot.x), cy = cos(rot.y), cz = cos(rot.z);
    float sx = sin(rot.x), sy = sin(rot.y), sz = sin(rot.z);
    float3 r0 = float3(cy * cz, sy * sx * cz - cx * sz, sy * cx * cz + sx * sz);
    float3 r1 = float3(cy * sz, sy * sx * sz + cx * cz, sy * cx * sz - sx * cz);
    float3 r2 = float3(-sy, cy * sx, cy * cx);
    float3 a = type == 0u || type == 2u ? v * scl : type == 1u ? v - loc : safe_div3(v, scl);
    float3 x = float3(dot(r0, a), dot(r1, a), dot(r2, a));
    switch (type) {
        case 0: return x + loc;
        case 1: return safe_div3(r0 * a.x + r1 * a.y + r2 * a.z, scl);
        case 2: return x;
        default: return safe_norm(x);
    }
}

// ---------------------------------------------------------------------------
// テクスチャ（gradient / checker / wave / magic / brick）
// ---------------------------------------------------------------------------
inline float node_gradient(float3 p, uint type) {
    float x = p.x, y = p.y, z = p.z, f = 0.0f;
    switch (type) {
        case 0: f = x; break;
        case 1: { float r = max(x, 0.0f); f = r * r; break; }
        case 2: { float r = min(max(x, 0.0f), 1.0f); float t = r * r; f = 3.0f * t - 2.0f * t * r; break; }
        case 3: f = (x + y) * 0.5f; break;
        case 4: f = atan2(y, x) / (2.0f * PI) + 0.5f; break;
        default: {
            float r = max(0.999999f - sqrt(x * x + y * y + z * z), 0.0f);
            f = type == 5u ? r * r : r;
            break;
        }
    }
    return saturate(f);
}
inline float node_checker(float3 p) {
    p = (p + 0.000001f) * 0.999999f;
    int xi = abs(int(floor(p.x))), yi = abs(int(floor(p.y))), zi = abs(int(floor(p.z)));
    return ((xi % 2 == yi % 2) == (zi % 2 != 0)) ? 1.0f : 0.0f;
}
inline float node_wave(uint mode, float3 p, float distortion, float detail, float dscale, float droughness, float phase) {
    uint type = mode & 15u, bands = (mode >> 4) & 15u, rings = (mode >> 8) & 15u, profile = (mode >> 12) & 15u;
    p = (p + 0.000001f) * 0.999999f;
    float n;
    if (type == 0u) {
        n = bands == 0u ? p.x * 20.0f : bands == 1u ? p.y * 20.0f : bands == 2u ? p.z * 20.0f : (p.x + p.y + p.z) * 10.0f;
    } else {
        float3 rp = p;
        if (rings == 0u) rp *= float3(0.0f, 1.0f, 1.0f);
        else if (rings == 1u) rp *= float3(1.0f, 0.0f, 1.0f);
        else if (rings == 2u) rp *= float3(1.0f, 1.0f, 0.0f);
        n = length(rp) * 20.0f;
    }
    n += phase;
    if (distortion != 0.0f) n += distortion * (noise_fbm(float4(p * dscale, 0.0f), 3u, detail, droughness, 2.0f, true) * 2.0f - 1.0f);
    if (profile == 0u) return 0.5f + 0.5f * sin(n - PI * 0.5f);
    if (profile == 1u) { n /= 2.0f * PI; return n - floor(n); }
    n /= 2.0f * PI;
    return abs(n - floor(n + 0.5f)) * 2.0f;
}
inline float3 node_magic(float3 p, float scale, int n, float distortion) {
    float px = fmod(p.x * scale, 2.0f * PI), py = fmod(p.y * scale, 2.0f * PI), pz = fmod(p.z * scale, 2.0f * PI);
    float x = sin((px + py + pz) * 5.0f);
    float y = cos((-px + py - pz) * 5.0f);
    float z = -cos((-px - py + pz) * 5.0f);
    if (n > 0) {
        x *= distortion; y *= distortion; z *= distortion;
        y = -cos(x - y + z); y *= distortion;
        if (n > 1) { x = cos(x - y - z); x *= distortion;
        if (n > 2) { z = sin(-x - y - z); z *= distortion;
        if (n > 3) { x = -cos(-x + y - z); x *= distortion;
        if (n > 4) { y = -sin(-x + y + z); y *= distortion;
        if (n > 5) { y = -cos(-x + y + z); y *= distortion;
        if (n > 6) { x = cos(x + y + z); x *= distortion;
        if (n > 7) { z = sin(x + y - z); z *= distortion;
        if (n > 8) { x = -cos(-x - y + z); x *= distortion;
        if (n > 9) { y = -sin(x - y + z); y *= distortion; } } } } } } } } }
    }
    if (distortion != 0.0f) { distortion *= 2.0f; x /= distortion; y /= distortion; z /= distortion; }
    return float3(0.5f - x, 0.5f - y, 0.5f - z);
}
inline float brick_noise(uint n) {
    n = (n + 1013u) & 0x7fffffffu;
    n = (n >> 13) ^ n;
    uint nn = (n * (n * n * 60493u + 19990303u) + 1376312589u) & 0x7fffffffu;
    return 0.5f * (float(nn) / 1073741824.0f);
}
inline float smoothstepf1(float f) {
    if (f <= 0.0f) return 0.0f;
    if (f >= 1.0f) return 1.0f;
    float t = f * f;
    return 3.0f * t - 2.0f * t * f;
}
inline float2 node_brick(float3 p, float mortar_size, float mortar_smooth, float bias, float brick_width,
                         float row_height, float offset_amount, int offset_freq, float squash_amount, int squash_freq) {
    float offset = 0.0f;
    int rownum = int(floor(p.y / row_height));
    if (offset_freq != 0 && squash_freq != 0) {
        brick_width *= (rownum % squash_freq) != 0 ? 1.0f : squash_amount;
        offset = (rownum % offset_freq) != 0 ? 0.0f : (brick_width * offset_amount);
    }
    int bricknum = int(floor((p.x + offset) / brick_width));
    float x = (p.x + offset) - brick_width * float(bricknum);
    float y = p.y - row_height * float(rownum);
    float tint = saturate(brick_noise((as_type<uint>(rownum) << 16) + as_type<uint>(bricknum & 0xFFFF)) + bias);
    float min_dist = min(min(x, y), min(brick_width - x, row_height - y));
    float mortar;
    if (min_dist >= mortar_size) mortar = 0.0f;
    else if (mortar_smooth == 0.0f) mortar = 1.0f;
    else { min_dist = 1.0f - min_dist / mortar_size; mortar = smoothstepf1(min_dist / mortar_smooth); }
    return float2(tint, mortar);
}

// フレネル（kernel/closure/bsdf_util.h の fresnel_dielectric_cos）
inline float fresnel_dielectric_cos_c(float cosi, float eta) {
    float c = abs(cosi);
    float g = eta * eta - 1.0f + c * c;
    if (g > 0.0f) {
        g = sqrt(g);
        float A = (g - c) / (g + c);
        float B = (c * (g + c) - 1.0f) / (c * (g - c) + 1.0f);
        return 0.5f * A * A * (1.0f + B * B);
    }
    return 1.0f;
}

// Cycles の make_orthonormals
inline void orthonormals_c(float3 N, thread float3& a, thread float3& b) {
    if (N.x != N.y || N.x != N.z) a = float3(N.z - N.y, N.x - N.z, N.y - N.x);
    else a = float3(N.z - N.y, N.x + N.z, -N.y - N.x);
    a = normalize(a);
    b = cross(N, a);
}


// ---------------------------------------------------------------------------
// 段階 10 で足したノード（kernel/svm/vector_rotate.h, vector_transform.h, math_util.h,
// displace.h, ramp.h, tex_coord.h, wireframe.h, light_path.h, camera.h の移植）
// ---------------------------------------------------------------------------
constant float BB_R[7][3] = {
    {1.61919106e+03f, -2.05010916e-03f, 5.02995757e+00f}, {2.48845471e+03f, -1.11330907e-03f, 3.22621544e+00f},
    {3.34143193e+03f, -4.86551192e-04f, 1.76486769e+00f}, {4.09461742e+03f, -1.27446582e-04f, 7.25731635e-01f},
    {4.67028036e+03f, 2.91258199e-05f, 1.26703442e-01f},  {4.59509185e+03f, 2.87495649e-05f, 1.50345020e-01f},
    {3.78717450e+03f, 9.35907826e-06f, 3.99075871e-01f}};
constant float BB_G[7][3] = {
    {-4.88999748e+02f, 6.04330754e-04f, -7.55807526e-02f}, {-7.55994277e+02f, 3.16730098e-04f, 4.78306139e-01f},
    {-1.02363977e+03f, 1.20223470e-04f, 9.36662319e-01f},  {-1.26571316e+03f, 4.87340896e-06f, 1.27054498e+00f},
    {-1.42529332e+03f, -4.01150431e-05f, 1.43972784e+00f}, {-1.17554822e+03f, -2.16378048e-05f, 1.30408023e+00f},
    {-5.00799571e+02f, -4.59832026e-06f, 1.09098763e+00f}};
constant float BB_B[7][4] = {
    {5.96945309e-11f, -4.85742887e-08f, -9.70622247e-05f, -4.07936148e-03f},
    {2.40430366e-11f, 5.55021075e-08f, -1.98503712e-04f, 2.89312858e-02f},
    {-1.40949732e-11f, 1.89878968e-07f, -3.56632824e-04f, 9.10767778e-02f},
    {-3.61460868e-11f, 2.84822009e-07f, -4.93211319e-04f, 1.56723440e-01f},
    {-1.97075738e-11f, 1.75359352e-07f, -2.50542825e-04f, -2.22783266e-02f},
    {-1.61997957e-13f, -1.64216008e-08f, 3.86216271e-04f, -7.38077418e-01f},
    {6.72650283e-13f, -2.73078809e-08f, 4.24098264e-04f, -7.52335691e-01f}};

inline float3 blackbody_rec709(float t) {
    if (t >= 12000.0f) return float3(0.8262954810464208f, 0.9945080501520986f, 1.566307710274283f);
    if (t < 800.0f) return float3(5.413294490189271f, -0.20319390035873933f, -0.0822535242887164f);
    int i = (t >= 6365.0f) ? 6 : (t >= 3315.0f) ? 5 : (t >= 1902.0f) ? 4 : (t >= 1449.0f) ? 3 :
            (t >= 1167.0f) ? 2 : (t >= 965.0f) ? 1 : 0;
    float ti = 1.0f / t;
    return float3(BB_R[i][0] * ti + BB_R[i][1] * t + BB_R[i][2],
                  BB_G[i][0] * ti + BB_G[i][1] * t + BB_G[i][2],
                  ((BB_B[i][0] * t + BB_B[i][1]) * t + BB_B[i][2]) * t + BB_B[i][3]);
}

// 軸まわりの回転（util/math_float3.h）
inline float3 rotate_around_axis(float3 p, float3 a, float ang) {
    float c = cos(ang), s = sin(ang), k = 1.0f - c;
    return float3((c + k * a.x * a.x) * p.x + (k * a.x * a.y - a.z * s) * p.y + (k * a.x * a.z + a.y * s) * p.z,
                  (k * a.x * a.y + a.z * s) * p.x + (c + k * a.y * a.y) * p.y + (k * a.y * a.z - a.x * s) * p.z,
                  (k * a.x * a.z - a.y * s) * p.x + (k * a.y * a.z + a.x * s) * p.y + (c + k * a.z * a.z) * p.z);
}

// オイラー角（XYZ）の回転を v に掛ける（euler_to_transform。inv なら転置）
inline float3 euler_rotate(float3 e, float3 v, bool inv) {
    float cx = cos(e.x), cy = cos(e.y), cz = cos(e.z), sx = sin(e.x), sy = sin(e.y), sz = sin(e.z);
    float3 r0 = float3(cy * cz, sy * sx * cz - cx * sz, sy * cx * cz + sx * sz);
    float3 r1 = float3(cy * sz, sy * sx * sz + cx * cz, sy * cx * sz - sx * cz);
    float3 r2 = float3(-sy, cy * sx, cy * cx);
    return inv ? r0 * v.x + r1 * v.y + r2 * v.z : float3(dot(r0, v), dot(r1, v), dot(r2, v));
}

// 表を引く（rgb_ramp_lookup。外挿あり）
inline float4 ramp_lookup(device const float4* T, float f, bool extrap, int n) {
    if ((f < 0.0f || f > 1.0f) && extrap) {
        float4 t0, dy;
        if (f < 0.0f) { t0 = T[0]; dy = t0 - T[1]; f = -f; }
        else { t0 = T[n - 1]; dy = t0 - T[n - 2]; f = f - 1.0f; }
        return t0 + dy * f * float(n - 1);
    }
    f = saturate(f) * float(n - 1);
    int i = clamp(int(f), 0, n - 1);
    float t = f - float(i);
    float4 a = T[i];
    if (t > 0.0f) a = (1.0f - t) * a + t * T[min(i + 1, n - 1)];
    return a;
}

// ---------------------------------------------------------------------------
// 実行器
// ---------------------------------------------------------------------------
inline float4 nd_fetch(thread const float4* R, device const float4* K, uint o) {
    if (o == OPD_NONE) return 0.0f;
    uint idx = o & 0x0fffffffu;
    float4 v = (o & 0x80000000u) != 0u ? K[idx] : R[min(idx, MAX_REGS - 1u)];
    uint ch = (o >> 28) & 7u;
    return ch != 0u ? float4(v[ch - 1u]) : v;
}

// バンプの高さを求めるときの、ずらした位置と UV
inline float3 nd_pos(thread const ShadeCtx& C, uint variant) {
    return variant == 1u ? C.P + C.dPdx : variant == 2u ? C.P + C.dPdy : C.P;
}
inline float2 nd_uv(thread const ShadeCtx& C, uint variant) {
    return variant == 1u ? C.uv + C.duvdx : variant == 2u ? C.uv + C.duvdy : C.uv;
}
inline float3 obj_point(device const GObject& O, float3 p) {
    float4 q = float4(p, 1.0f);
    return float3(dot(O.i0, q), dot(O.i1, q), dot(O.i2, q));
}
// ワールドの法線をオブジェクト空間へ（M^T n を正規化）
inline float3 obj_normal(device const GObject& O, float3 n) {
    return safe_norm(O.m0.xyz * n.x + O.m1.xyz * n.y + O.m2.xyz * n.z);
}

// オブジェクト空間とワールドの変換（kernel/geom/object.h）
inline float3 obj_dir(device const GObject& O, float3 v) {          // オブジェクト → ワールド（向き）
    return float3(dot(O.m0.xyz, v), dot(O.m1.xyz, v), dot(O.m2.xyz, v));
}
inline float3 obj_inv_dir(device const GObject& O, float3 v) {      // ワールド → オブジェクト（向き）
    return float3(dot(O.i0.xyz, v), dot(O.i1.xyz, v), dot(O.i2.xyz, v));
}
inline float3 obj_pos(device const GObject& O, float3 p) {          // オブジェクト → ワールド（位置）
    float4 q = float4(p, 1.0f);
    return float3(dot(O.m0, q), dot(O.m1, q), dot(O.m2, q));
}
inline float3 obj_normal_to_world(device const GObject& O, float3 n) {
    return safe_norm(O.i0.xyz * n.x + O.i1.xyz * n.y + O.i2.xyz * n.z);
}

// カメラ座標（Cycles の worldtocamera: x 右, y 上, z 前）
inline float3 cam_dir(constant Uniforms& U, float3 v) {
    return float3(dot(v, normalize(U.cam_right.xyz)), dot(v, normalize(U.cam_up.xyz)), dot(v, normalize(U.cam_fwd.xyz)));
}
inline float3 cam_dir_inv(constant Uniforms& U, float3 v) {
    return normalize(U.cam_right.xyz) * v.x + normalize(U.cam_up.xyz) * v.y + normalize(U.cam_fwd.xyz) * v.z;
}

// Vector Transform（type 0 向き, 1 点, 2 法線。空間 0 ワールド, 1 オブジェクト, 2 カメラ）
inline float3 vt_to_obj(device const GObject& O, float3 x, uint type) {
    return type == 2u ? obj_normal(O, x) : type == 0u ? obj_inv_dir(O, x) : obj_point(O, x);
}
inline float3 vt_from_obj(device const GObject& O, float3 x, uint type) {
    return type == 2u ? obj_normal_to_world(O, x) : type == 0u ? obj_dir(O, x) : obj_pos(O, x);
}
inline float3 vt_to_cam(constant Uniforms& U, float3 x, uint type) {
    return type == 2u ? normalize(cam_dir(U, x)) : type == 0u ? cam_dir(U, x) : cam_dir(U, x - U.cam_pos.xyz);
}
inline float3 vt_from_cam(constant Uniforms& U, float3 x, uint type) {
    return type == 2u ? normalize(cam_dir_inv(U, x)) : type == 0u ? cam_dir_inv(U, x) : cam_dir_inv(U, x) + U.cam_pos.xyz;
}
inline float3 vector_transform(constant Uniforms& U, device const GObject& O, float3 v, uint type, uint from, uint to) {
    if (from == 0u) {
        if (to == 2u) v = vt_to_cam(U, v, type);
        else if (to == 1u) v = vt_to_obj(O, v, type);
    } else if (from == 2u) {
        if (to == 0u || to == 1u) v = vt_from_cam(U, v, type);
        if (to == 1u) v = vt_to_obj(O, v, type);
    } else {
        if (to == 0u || to == 2u) v = vt_from_obj(O, v, type);
        if (to == 2u) v = vt_to_cam(U, v, type);
    }
    return v;
}

// 三角形の 3 つの頂点（ワールド）
inline void tri_corners(constant Scene& S, thread const ShadeCtx& C, thread float3* co) {
    device const GMesh& M = S.meshes[C.mesh];
    for (uint k = 0; k < 3u; k++) {
        float3 p = float3(M.pos[3u * C.tri + k]);
        if (C.xf != 0u) {
            device const GInstance& I = S.insts[C.inst];
            float4 q = float4(p, 1.0f);
            p = float3(dot(I.m0, q), dot(I.m1, q), dot(I.m2, q));
        }
        co[k] = p;
    }
}

// 三角形の重心座標 b の点（ワールド）。P は形状のコーナーごとの位置（今の位置か、形を動かす前の位置）。
// make_hit と同じく、角をワールドに移してから補間する
inline float3 tri_point(constant Scene& S, thread const ShadeCtx& C, device const packed_float3* P, float2 b) {
    float3 co[3];
    for (uint k = 0; k < 3u; k++) {
        float3 p = float3(P[3u * C.tri + k]);
        if (C.xf != 0u) {
            device const GInstance& I = S.insts[C.inst];
            float4 q = float4(p, 1.0f);
            p = float3(dot(I.m0, q), dot(I.m1, q), dot(I.m2, q));
        }
        co[k] = p;
    }
    return co[0] * (1.0f - b.x - b.y) + co[1] * b.x + co[2] * b.y;
}

// Generated 座標に使う位置: 形を動かした形状では動かす前の位置（Cycles の Generated は動かす前の頂点の属性）
inline float3 nd_orig_pos(constant Scene& S, thread const ShadeCtx& C, uint variant) {
    if (C.tri != 0xffffffffu) {
        device const GMesh& M = S.meshes[C.mesh];
        if (M.orig != nullptr) {
            float2 b = C.bary + (variant == 1u ? C.dbx : variant == 2u ? C.dby : float2(0.0f));
            return tri_point(S, C, M.orig, b);
        }
    }
    return nd_pos(C, variant);
}

// ノードの中でレイを飛ばす（Ambient Occlusion・Bevel）ための道具。NoTrace はレイを飛ばせない所（影レイ・光源の
// サンプル・ボリューム）で使い、Cycles と同じく AO = 1、Bevel = シェーディング法線にする（Cycles もこれらの評価では
// KERNEL_FEATURE_NODE_RAYTRACE を外す）。レイを飛ばせる版（NodeTrace）は交差の関数の後で定義する
struct NoTrace {};
inline bool nd_rt(thread NoTrace&) { return false; }
inline float nd_ao(thread NoTrace&, constant Scene&, thread const ShadeCtx&, float3, float3, float, uint) { return 1.0f; }
inline float nd_convex(thread NoTrace&, constant Scene&, thread const Hit&, float3, float) { return 0.0f; }
inline float3 nd_bevel(thread NoTrace&, constant Scene&, thread const ShadeCtx& C, float3, float, uint) { return C.N; }

// プログラムを最後まで実行する（結果はレジスタ R に残る）
template <typename TR>
inline void run_prog(constant Scene& S, constant Uniforms& U, thread ShadeCtx& C, uint4 prog, thread float4* R, thread TR& tr) {
    device const uint* code = S.prog_code + prog.x * 16u;
    device const float4* K = S.prog_consts + prog.z;
    device const GObject& O = S.objects[C.obj];
    // 段階 70: 拡散で 1 回でも跳ね返った後の点では、バンプを省く（細かな凹凸の向きは、ぼけた光ではほとんど見えない）。
    // バンプのためだけの命令（語 0 の最上位ビット）を飛ばし、Bump は入力の法線を返す。U.misc.w の bit1 で毎回計算する
    bool nobump = C.depth.y > 0u && (U.misc.w & 2u) == 0u;
    for (uint pc = 0; pc < prog.y; pc++) {
        device const uint* w = code + pc * 16u;
        if (nobump && (w[0] & 0x80000000u) != 0u) continue;
        uint op = w[0] & 0xffu, mode = (w[0] >> 8) & 0x7fffffu;
        uint d0 = min(w[1], MAX_REGS - 1u);
        #define A(k) nd_fetch(R, K, w[3 + (k)])
        #define AF(k) A(k).x
        #define AV(k) A(k).xyz
        float4 r = 0.0f;
        switch (op) {
            case OP_MATH: {
                float v = svm_math(mode & 0xffu, AF(0), AF(1), AF(2));
                if ((mode & 0x100u) != 0u) v = saturate(v);
                r = float4(v);
                break;
            }
            case OP_VMATH: {
                r = svm_vector_math(mode, AV(0), AV(1), AV(2), AF(3));
                break;
            }
            case OP_MIX_F: {
                float t = AF(0);
                if ((mode & 1u) != 0u) t = saturate(t);
                r = float4((1.0f - t) * AF(1) + t * AF(2));
                break;
            }
            case OP_MIX_V: {
                float4 t = (mode & 2u) != 0u ? A(0) : float4(AF(0));
                if ((mode & 1u) != 0u) t = saturate(t);
                r = (1.0f - t) * A(1) + t * A(2);
                break;
            }
            case OP_MIX_C: {
                float t = AF(0);
                if ((mode & 0x100u) != 0u) t = saturate(t);
                float3 c = svm_mix(mode & 0xffu, t, AV(1), AV(2));
                if ((mode & 0x200u) != 0u) c = saturate(c);
                r = float4(c, 1.0f);
                break;
            }
            case OP_CONV: {
                float3 c = AV(0);
                r = float4(mode == 0u ? dot(c, float3(0.2126729f, 0.7151522f, 0.0721750f)) : (c.x + c.y + c.z) * (1.0f / 3.0f));
                break;
            }
            case OP_MAPRANGE: {
                uint type = mode & 15u;
                bool cl = ((mode >> 4) & 1u) != 0u;
                if ((mode & 0x100u) != 0u) {
                    float3 tmin = AV(3), tmax = AV(4);
                    float3 v = map_range3(type, AV(0), AV(1), AV(2), tmin, tmax, AV(5));
                    if (cl && type < 2u) v = float3(clamp_range(v.x, tmin.x, tmax.x), clamp_range(v.y, tmin.y, tmax.y), clamp_range(v.z, tmin.z, tmax.z));
                    r = float4(v, 0.0f);
                } else {
                    float tmin = AF(3), tmax = AF(4);
                    float v = map_range1(type, AF(0), AF(1), AF(2), tmin, tmax, AF(5));
                    if (cl) v = clamp_range(v, tmin, tmax);
                    r = float4(v);
                }
                break;
            }
            case OP_CLAMP: {
                float v = AF(0), a = AF(1), b = AF(2);
                r = float4(mode == 1u && a > b ? clamp(v, b, a) : clamp(v, a, b));
                break;
            }
            case OP_RAMP: {
                uint n = max(mode >> 4, 2u);
                device const float4* T = K + w[4];
                float f = saturate(AF(0)) * float(n - 1u);
                int i = clamp(int(f), 0, int(n) - 1);
                float t = f - float(i);
                float4 a = T[i];
                if ((mode & 1u) != 0u && t > 0.0f) a = (1.0f - t) * a + t * T[min(i + 1, int(n) - 1)];
                r = a;
                break;
            }
            case OP_SEPCOL: {
                float3 c = AV(0);
                r = float4(mode == 1u ? rgb_to_hsv(c) : mode == 2u ? rgb_to_hsl(c) : c, 1.0f);
                break;
            }
            case OP_COMBCOL: {
                float3 c = float3(AF(0), AF(1), AF(2));
                r = float4(mode == 1u ? hsv_to_rgb(c) : mode == 2u ? hsl_to_rgb(c) : c, 1.0f);
                break;
            }
            case OP_COMBXYZ: r = float4(AF(0), AF(1), AF(2), 0.0f); break;
            case OP_INVERT: {
                float f = AF(0); float3 c = AV(1);
                r = float4(f * (1.0f - c) + (1.0f - f) * c, 1.0f);
                break;
            }
            case OP_HSV: {
                float hue = AF(0), sat = AF(1), val = AF(2), fac = AF(3);
                float3 in = AV(4);
                float3 c = rgb_to_hsv(in);
                c.x = fract(c.x + hue + 0.5f);
                c.y = saturate(c.y * sat);
                c.z *= val;
                c = hsv_to_rgb(c);
                c = fac * c + (1.0f - fac) * in;
                r = float4(max(c, 0.0f), 1.0f);
                break;
            }
            case OP_BRICON: {
                float3 c = AV(0); float b = AF(1), k = AF(2);
                float a = 1.0f + k, o = b - k * 0.5f;
                r = float4(max(a * c + o, 0.0f), 1.0f);
                break;
            }
            case OP_GAMMA: {
                float3 c = AV(0); float g = AF(1);
                if (g == 0.0f) c = 1.0f;
                else {
                    if (c.x > 0.0f) c.x = pow(c.x, g);
                    if (c.y > 0.0f) c.y = pow(c.y, g);
                    if (c.z > 0.0f) c.z = pow(c.z, g);
                }
                r = float4(c, 1.0f);
                break;
            }
            case OP_MAPPING: r = float4(node_mapping(mode, AV(0), AV(1), AV(2), AV(3)), 0.0f); break;
            case OP_TEXCO: {
                uint kind = mode & 15u, variant = (mode >> 4) & 3u;
                float3 P = nd_pos(C, variant);
                float3 v = 0.0f;
                switch (kind) {
                    case 0: v = obj_point(O, nd_orig_pos(S, C, variant)) * O.gmul.xyz - O.gsub.xyz; break;
                    case 1: v = obj_normal(O, C.N); break;
                    case 2: v = float3(nd_uv(C, variant), 0.0f); break;
                    case 3: {
                        if (w[3] != OPD_NONE) {
                            device const float4* M = K + w[3];
                            float4 q = float4(P, 1.0f);
                            v = float3(dot(M[0], q), dot(M[1], q), dot(M[2], q));
                        } else {
                            v = obj_point(O, P);
                        }
                        break;
                    }
                    case 6: v = 2.0f * dot(C.N, C.I) * C.N - C.I; break;
                    default: {
                        // カメラ座標（Cycles の worldtocamera: x 右, y 上, z 前）
                        float3 d = P - U.cam_pos.xyz;
                        v = float3(dot(d, normalize(U.cam_right.xyz)), dot(d, normalize(U.cam_up.xyz)), dot(d, normalize(U.cam_fwd.xyz)));
                        break;
                    }
                }
                r = float4(v, 0.0f);
                break;
            }
            case OP_GEOM: {
                uint kind = mode & 15u, variant = (mode >> 4) & 3u;
                switch (kind) {
                    case 0: r = float4(nd_pos(C, variant), 0.0f); break;
                    case 1: r = float4(C.N, 0.0f); break;
                    case 2: {
                        // Generated の Z 軸まわりの接線（primitive_tangent）
                        float3 g = obj_point(O, nd_orig_pos(S, C, 0u)) * O.gmul.xyz - O.gsub.xyz;
                        float3 t = float3(-(g.y - 0.5f), g.x - 0.5f, 0.0f);
                        t = O.m0.xyz * t.x + O.m1.xyz * t.y + O.m2.xyz * t.z;
                        t = float3(dot(O.i0.xyz, t), dot(O.i1.xyz, t), dot(O.i2.xyz, t));
                        r = float4(cross(C.N, safe_norm(cross(t, C.N))), 0.0f);
                        break;
                    }
                    case 3: r = float4(C.Ng, 0.0f); break;
                    case 4: r = float4(C.I, 0.0f); break;
                    case 5: r = float4(C.uv.x, C.uv.y, 0.0f, 0.0f); break;
                    default: r = float4(float(C.backfacing)); break;
                }
                break;
            }
            case OP_OBJINFO:
                r = mode == 5u ? float4(O.gmul.w) : mode == 1u ? float4(O.color.xyz, 1.0f) : mode == 2u ? float4(O.color.w)
                                                                 : float4(O.m0.w, O.m1.w, O.m2.w, 0.0f);
                break;
            case OP_LIGHTPATH: {
                float v = 0.0f;
                switch (mode) {
                    case 0: case 1: case 2: case 3: case 4: case 5: case 6: v = float((C.path >> mode) & 1u); break;
                    case 8: v = C.ray_length; break;
                    case 9: v = float(C.depth.x); break;
                    case 10: v = float(C.depth.y); break;
                    case 11: v = float(C.depth.z); break;
                    case 12: v = float(C.depth.w); break;
                    case 13: v = float(C.trans_depth); break;
                    default: v = 0.0f; break;
                }
                r = float4(v);
                break;
            }
            case OP_IMAGE: r = tex_sample(S, int(w[4]), A(0).xy); break;
            case OP_NOISE: {
                uint dims = mode & 15u, type = (mode >> 4) & 15u;
                r = node_noise(AV(0), AF(1), AF(2), AF(3), AF(4), AF(5), AF(6), AF(7), AF(8),
                               clamp(dims, 1u, 4u), type, ((mode >> 8) & 1u) != 0u, ((mode >> 9) & 1u) != 0u);
                break;
            }
            case OP_VORONOI: {
                VorParams p;
                uint dims = mode & 15u;
                p.feature = (mode >> 4) & 15u;
                p.metric = (mode >> 8) & 15u;
                p.normalize = ((mode >> 12) & 1u) != 0u;
                p.d2 = dims == 2u;
                p.scale = AF(2);
                p.detail = clamp(AF(3), 0.0f, 15.0f);
                p.roughness = clamp(AF(4), 0.0f, 1.0f);
                p.lacunarity = AF(5);
                p.smoothness = clamp(AF(6) / 2.0f, 0.0f, 0.5f);
                p.exponent = AF(7);
                p.randomness = clamp(AF(8), 0.0f, 1.0f);
                float3 coord = AV(0) * p.scale;
                if (p.d2) coord.z = 0.0f;
                float4 o0 = 0.0f, o1 = 0.0f;
                float rr = 0.5f + 0.5f * p.randomness;
                if (p.feature == 3u) {
                    p.max_distance = rr;
                    o0 = float4(0.0f, 0.0f, 0.0f, fractal_voronoi_edge(p, coord));
                } else if (p.feature == 4u) {
                    o0 = float4(0.0f, 0.0f, 0.0f, voronoi_radius(p, coord));
                } else {
                    p.max_distance = vor_dist(float3(0.0f), float3(rr, rr, p.d2 ? 0.0f : rr), p) * (p.feature == 1u ? 2.0f : 1.0f);
                    VorOut vo = fractal_voronoi(p, coord);
                    o0 = float4(vo.color, vo.distance);
                    o1 = float4(vo.position, 0.0f);
                }
                if (w[2] != OPD_NONE) R[min(w[2], MAX_REGS - 1u)] = o1;
                r = o0;
                break;
            }
            case OP_GRADIENT: r = float4(node_gradient(AV(0), mode)); break;
            case OP_CHECKER: {
                float f = node_checker(AV(0) * AF(3));
                r = float4(f == 1.0f ? AV(1) : AV(2), f);
                break;
            }
            case OP_WAVE: r = float4(node_wave(mode, AV(0) * AF(1), AF(2), AF(3), AF(4), AF(5), AF(6))); break;
            case OP_MAGIC: {
                float3 c = node_magic(AV(0), AF(1), int(mode), AF(2));
                r = float4(c, (c.x + c.y + c.z) * (1.0f / 3.0f));
                break;
            }
            case OP_SKY: {
                float3 d = AV(0);
                // Cycles と同じく向きは正規化しない（Preetham / Hosek は acos の前にクランプする）
                if (FC_SKY) r = float4(sky_eval(S, (device const float*)(K + w[4]), mode, int(w[5]), d), 1.0f);
                break;
            }
            case OP_GABOR: {
                float3 p = AV(0) * AF(1);
                float freq = max(0.001f, AF(2));
                float iso = 1.0f - clamp(AF(3), 0.0f, 1.0f);
                if (FC_GABOR) r = node_gabor(p, freq, iso, AF(4), AV(5), mode);
                break;
            }
            case OP_WHITE: {
                float3 v = AV(0); float wv = AF(1);
                float3 c; float f;
                switch (mode) {
                    case 1: c = float3(hash_f1(wv), hash_f2(float2(wv, 1.0f)), hash_f2(float2(wv, 2.0f))); f = hash_f1(wv); break;
                    case 2: c = float3(hash_f2(v.xy), hash_f3(float3(v.xy, 1.0f)), hash_f3(float3(v.xy, 2.0f))); f = hash_f2(v.xy); break;
                    case 3: c = float3(hash_f3(v), hash_f4(float4(v, 1.0f)), hash_f4(float4(v, 2.0f))); f = hash_f3(v); break;
                    default: {
                        float4 k = float4(v, wv);
                        c = float3(hash_f4(k), hash_f4(k.zxwy), hash_f4(k.wzyx));
                        f = hash_f4(k);
                        break;
                    }
                }
                r = float4(c, f);
                break;
            }
            case OP_BRICK: {
                float3 c1 = AV(1), c2 = AV(2), mortar = AV(3);
                float2 f2 = node_brick(AV(0) * AF(4), AF(5), AF(6), AF(7), AF(8), AF(9),
                                       as_type<float>(w[3 + 10]), int(mode & 0xffu),
                                       as_type<float>(w[3 + 11]), int((mode >> 8) & 0xffu));
                float tint = f2.x, f = f2.y;
                if (f != 1.0f) c1 = (1.0f - tint) * c1 + tint * c2;
                r = float4(c1 * (1.0f - f) + mortar * f, f);
                break;
            }
            case OP_FRESNEL: {
                float eta = max(AF(0), 1e-5f);
                float3 n = mode != 0u ? AV(1) : C.N;
                eta = C.backfacing != 0u ? 1.0f / eta : eta;
                r = float4(fresnel_dielectric_cos_c(dot(C.I, n), eta));
                break;
            }
            case OP_LAYERW: {
                float blend = AF(0);
                float3 n = mode != 0u ? AV(1) : C.N;
                float eta = max(1.0f - blend, 1e-5f);
                eta = C.backfacing != 0u ? eta : 1.0f / eta;
                float fr = fresnel_dielectric_cos_c(dot(C.I, n), eta);
                float fc = abs(dot(C.I, n));
                if (blend != 0.5f) {
                    float b = clamp(blend, 0.0f, 1.0f - 1e-5f);
                    b = b < 0.5f ? 2.0f * b : 0.5f / (1.0f - b);
                    fc = pow(fc, b);
                }
                r = float4(fr, 1.0f - fc, 0.0f, 0.0f);
                break;
            }
            case OP_BUMP: {
                if (nobump) { r = float4(AV(6), 0.0f); break; }
                float strength = max(AF(0), 0.0f), scale = AF(1), fw = AF(2);
                float hc = AF(3), hx = AF(4), hy = AF(5);
                float3 n = AV(6);
                if ((mode & 1u) != 0u) scale = -scale;
                // C.dPdx / dPdy はフィルタ幅を掛けてある。式は掛ける前の微分で書かれている
                float fwk = max(fw, 1e-8f);
                float3 dx = C.dPdx / fwk, dy = C.dPdy / fwk;
                float3 Rx = cross(dy, n), Ry = cross(n, dx);
                float det = dot(dx, Rx);
                float3 sg = (hx - hc) * Rx + (hy - hc) * Ry;
                float3 no = safe_norm(fw * abs(det) * n - scale * (det < 0.0f ? -1.0f : 1.0f) * sg);
                if (all(no == 0.0f)) no = n;
                else no = normalize(strength * no + (1.0f - strength) * n);
                r = float4(no, 0.0f);
                break;
            }
            case OP_NORMALMAP: {
                float strength = AF(0);
                float3 c = 2.0f * (AV(1) - 0.5f);
                if (mode != 0u) c.y = -c.y;
                c.x *= strength; c.y *= strength;
                c.z = mix(1.0f, c.z, saturate(strength));
                float3 nn = C.Ns;
                float3 B = C.T.w * cross(nn, C.T.xyz);
                float3 N = safe_norm(C.T.xyz * c.x + B * c.y + nn * c.z);
                if (C.backfacing != 0u) N = -N;
                if (all(N == 0.0f)) N = C.N;
                r = float4(N, 0.0f);
                break;
            }
            case OP_ATTR: {
                // 属性: 名前のハッシュ w[3]。mode bit0-1 バンプのずらし方, bit2 無いときのアルファを 0 に
                // 結果 1 = (色・ベクトル, Fac), 結果 2 = アルファ
                uint variant = mode & 3u;
                float4 o0 = 0.0f;
                float alpha = (mode & 4u) != 0u ? 0.0f : 1.0f;
                if (C.tri != 0xffffffffu) {
                    device const GMesh& M = S.meshes[C.mesh];
                    for (uint k = 0; k < M.nattr; k++) {
                        uint2 inf = M.ainfo[k];
                        if (inf.x != w[3]) continue;
                        device const float4* D = M.attr + (k * M.ntri + C.tri) * 3u;
                        // そのオブジェクトに無い属性はアルファを 0xffffffff にしてある
                        if (as_type<uint>(D[0].w) == 0xffffffffu) break;
                        float2 b = C.bary + (variant == 1u ? C.dbx : variant == 2u ? C.dby : float2(0.0f));
                        float4 x = D[0] * (1.0f - b.x - b.y) + D[1] * b.x + D[2] * b.y;
                        float fac = (inf.y & 1u) != 0u ? x.x : (x.x + x.y + x.z) * (1.0f / 3.0f);
                        o0 = float4(x.xyz, fac);
                        alpha = x.w;
                        break;
                    }
                }
                if (w[2] != OPD_NONE) R[min(w[2], MAX_REGS - 1u)] = float4(alpha);
                r = o0;
                break;
            }
            case OP_VROT: {
                float3 v = AV(0), c = AV(1);
                uint type = mode & 7u;
                bool inv = (mode & 8u) != 0u;
                float3 res;
                if (type == 4u) {
                    res = euler_rotate(AV(4), v - c, inv) + c;
                } else {
                    float3 axis = type == 1u ? float3(1, 0, 0) : type == 2u ? float3(0, 1, 0) : type == 3u ? float3(0, 0, 1) : AV(2);
                    float al = type == 0u ? length(axis) : 1.0f;
                    float ang = inv ? -AF(3) : AF(3);
                    res = al != 0.0f ? rotate_around_axis(v - c, axis / al, ang) + c : v;
                }
                r = float4(res, 0.0f);
                break;
            }
            case OP_VXFORM: r = float4(vector_transform(U, O, AV(0), mode & 3u, (mode >> 2) & 3u, (mode >> 4) & 3u), 0.0f); break;
            case OP_BLACKBODY: r = float4(max(blackbody_rec709(AF(0)), 0.0f), 1.0f); break;
            case OP_LUT: {
                // 等間隔の表（波長など）: i = int((x - 最小) / 刻み)。外は 0、中は線形補間して負を切る
                device const float4* T = K + w[4];
                float ii = (AF(0) - as_type<float>(w[5])) * as_type<float>(w[6]);
                int i = int(ii);
                float3 c = 0.0f;
                if (i >= 0 && i < int(mode)) {
                    float t = ii - float(i);
                    c = mix(T[i].xyz, T[i + 1].xyz, t);
                }
                r = float4(max(c, 0.0f), 1.0f);
                break;
            }
            case OP_LFALLOFF: {
                float st = AF(0), sm = AF(1), L = C.ray_length;
                if (L >= 3.0e38f) { r = float4(st); break; }
                if (mode == 1u) st *= L;
                else if (mode == 2u) st *= L * L;
                if (sm > 0.0f) st *= L * L / (sm + L * L);
                r = float4(st);
                break;
            }
            case OP_CAMDATA: {
                float3 v = cam_dir(U, C.P - U.cam_pos.xyz);
                r = mode == 0u ? float4(normalize(v), 0.0f) : mode == 1u ? float4(v.z) : float4(length(v));
                break;
            }
            case OP_UNDISP: {
                // 形を動かした面のバンプ（Displacement and Bump）: 入る（mode 1）と位置と微分を動かす前の面のものに、
                // 出る（mode 0）と今の面のものに戻す（Cycles の svm_node_enter_bump_eval / leave_bump_eval）
                if (C.tri != 0xffffffffu) {
                    device const GMesh& M = S.meshes[C.mesh];
                    if (M.orig != nullptr) {
                        device const packed_float3* src = mode == 1u ? M.orig : M.pos;
                        float3 p = tri_point(S, C, src, C.bary);
                        if (any(C.dbx != 0.0f) || any(C.dby != 0.0f)) {
                            C.dPdx = tri_point(S, C, src, C.bary + C.dbx) - p;
                            C.dPdy = tri_point(S, C, src, C.bary + C.dby) - p;
                        }
                        C.P = p;
                        if (mode == 1u) {
                            // 法線も動かす前の面のもの（primitive_normal_set_undisplaced。フラットな面は動かす前の三角形の
                            // 面法線を角の法線に入れてある）。出るときは戻さない（バンプの結果で書き換える）
                            device const packed_float3* on = M.orig + 3u * M.ntri;
                            float2 b = C.bary;
                            float3 n = float3(on[3u * C.tri]) * (1.0f - b.x - b.y) + float3(on[3u * C.tri + 1u]) * b.x + float3(on[3u * C.tri + 2u]) * b.y;
                            if (C.xf != 0u) {
                                device const GInstance& I = S.insts[C.inst];
                                n = float3(dot(I.n0.xyz, n), dot(I.n1.xyz, n), dot(I.n2.xyz, n));
                            }
                            float ln = length(n);
                            if (ln > 0.0f && isfinite(ln)) C.N = C.backfacing != 0u ? -n / ln : n / ln;
                        }
                    }
                }
                r = 0.0f;
                break;
            }
            case OP_SETN: {
                // 変位から作ったバンプの法線を、以後のノードが読むシェーディング法線にする
                float3 n = AV(0);
                float ln = length(n);
                if (ln > 0.0f && isfinite(ln)) C.N = n / ln;
                r = float4(C.N, 0.0f);
                break;
            }
            case OP_DISP: {
                float h = AF(0), mid = AF(1), sc = AF(2);
                float3 n = (mode & 2u) != 0u ? AV(3) : C.N;
                float3 dp;
                if ((mode & 1u) != 0u) dp = obj_dir(O, obj_normal(O, n) * ((h - mid) * sc));
                else dp = n * ((h - mid) * sc);
                r = float4(dp, 0.0f);
                break;
            }
            case OP_VDISP: {
                float mid = AF(1), sc = AF(2);
                float3 dp = (AV(0) - mid) * sc;
                if (mode == 0u) {
                    // タンジェント空間（UV マップのタンジェントと符号）
                    float3 nn = obj_normal(O, C.N);
                    float3 t = O.pass.y > 0.5f ? obj_inv_dir(O, C.T.xyz) : float3(1.0f, 0.0f, 0.0f);
                    float3 b = safe_norm(cross(nn, t));
                    if (O.pass.y > 0.5f) b *= C.T.w;
                    dp = t * dp.x + nn * dp.y + b * dp.z;
                }
                if (mode != 2u) dp = obj_dir(O, dp);
                r = float4(dp, 0.0f);
                break;
            }
            case OP_CURVES: {
                float fac = AF(0);
                float4 c = A(1);
                float mn = AF(2), rng = AF(3);
                device const float4* T = K + w[7];
                bool ex = (mode & 1u) != 0u;
                const int n = 257;
                if ((mode & 2u) != 0u) {
                    float v = ramp_lookup(T, (c.x - mn) / rng, ex, n).x;
                    r = float4((1.0f - fac) * c.x + fac * v);
                } else {
                    float3 rel = (c.xyz - mn) / rng;
                    float3 v = float3(ramp_lookup(T, rel.x, ex, n).x, ramp_lookup(T, rel.y, ex, n).y, ramp_lookup(T, rel.z, ex, n).z);
                    r = float4((1.0f - fac) * c.xyz + fac * v, c.w);
                }
                break;
            }
            case OP_TANGENT: {
                float3 t;
                if (mode == 3u) {
                    if (O.pass.y < 0.5f) { r = 0.0f; break; }
                    t = C.T.xyz;
                } else {
                    float3 g = obj_point(O, C.P) * O.gmul.xyz - O.gsub.xyz;
                    t = mode == 0u ? float3(0.0f, -(g.z - 0.5f), g.y - 0.5f)
                      : mode == 1u ? float3(-(g.z - 0.5f), 0.0f, g.x - 0.5f)
                                   : float3(-(g.y - 0.5f), g.x - 0.5f, 0.0f);
                    t = obj_normal_to_world(O, t);
                }
                r = float4(cross(C.N, safe_norm(cross(t, C.N))), 0.0f);
                break;
            }
            case OP_WIRE: {
                if (C.tri == 0xffffffffu) { r = 0.0f; break; }
                float3 co[3];
                tri_corners(S, C, co);
                float3 P = nd_pos(C, (mode >> 4) & 3u);
                float pw = 1.0f;
                if ((mode & 1u) != 0u) {
                    // 画素の大きさ: 幾何法線の接平面の微分を視線に垂直な面へ投影した長さの平均
                    float3 a, b;
                    orthonormals_c(C.Ng, a, b);
                    a *= C.foot; b *= C.foot;
                    pw = (length(a - dot(a, C.I) * C.I) + length(b - dot(b, C.I) * C.I)) * 0.5f;
                }
                pw *= 0.5f * AF(0);
                pw *= pw;
                float f = 0.0f;
                for (int i = 0; i < 3; i++) {
                    int i2 = i ? i - 1 : 2;
                    float3 dir = P - co[i], edge = co[i] - co[i2];
                    float3 crs = cross(edge, dir);
                    if (dot(crs, crs) < dot(edge, edge) * pw) { f = 1.0f; break; }
                }
                r = float4(f);
                break;
            }
            case OP_AO: {
                // mode: bit0-7 サンプル数, bit8 Inside, bit9 Only Local, bit10 ワールドの距離, bit11 Normal あり,
                // bit12-13 バンプのずらし方。結果 1 = AO, 結果 2 = 色 × AO
                float ao = 1.0f;
                if (FC_RT && nd_rt(tr)) {
                    float dist = (mode & 0x400u) != 0u ? U.vol_we.w : AF(1);
                    float3 n = (mode & 0x800u) != 0u ? safe_norm(AV(2)) : C.N;
                    ao = nd_ao(tr, S, C, nd_pos(C, (mode >> 12) & 3u), n, dist, mode);
                }
                if (w[2] != OPD_NONE) R[min(w[2], MAX_REGS - 1u)] = float4(AV(0) * ao, 1.0f);
                r = float4(ao);
                break;
            }
            case OP_BEVEL: {
                // mode: bit0-7 サンプル数, bit8 Normal あり, bit12-13 バンプのずらし方
                float3 n = C.N;
                if (FC_RT && nd_rt(tr)) {
                    n = nd_bevel(tr, S, C, nd_pos(C, (mode >> 12) & 3u), AF(0), mode & 0xffu);
                    // 入力の法線を保つ（Cycles と同じく、求めた法線とシェーディング法線の差を足す）
                    if ((mode & 0x100u) != 0u) n = safe_norm(AV(1) + (n - C.N));
                }
                r = float4(n, 0.0f);
                break;
            }
            default: break;
        }
        #undef A
        #undef AF
        #undef AV
        R[d0] = r;
    }
}
