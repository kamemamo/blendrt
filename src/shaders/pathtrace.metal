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
//
// 「Cycles の」と書いた所には、Cycles のコードを移したものがある（Apache-2.0, 2011-2022 Blender Foundation。
// bsdf_util.h・bsdf_microfacet.h は BSD-3-Clause, 2009-2010 Sony Pictures Imageworks Inc., et al.、shift_cos_in は
// MIT, (c) 2019 Francois Beaune, The appleseedhq Organization）。一覧とライセンス文は THIRD_PARTY_LICENSES.md

#include <metal_stdlib>
#include <metal_raytracing>
using namespace metal;
using namespace raytracing;

constant float PI = 3.14159265358979f;
constant float INV_PI = 0.31830988618379f;
constant float ALPHA_MIN = 1e-4f;

// モーションブラー（段階 122）: カメラか物が露光の間に動く場面では、ホストが先頭に「#define MB 1」を足して訳す（metal.rs）。
// 道ごとに露光の中の時刻 tm（0〜1）を選び、交差判定・頂点・行列を、その時刻のもので求める。時刻は、いつも一緒に渡している構造体
// （Sampler・VolStack・Hit など）に載せて運ぶ。動かない場面では、下のマクロで、時刻を足す前と同じコードになる
#ifdef MB
#define TM_FIELD float tm;                    // 構造体の欄
#define TM_PARAM , float tm                   // 関数の引数
#define TM_ARG(x) , (x)                       // 関数を呼ぶときの引数
#define TM_SET(a, x) a = (x)
#define TM_RAY(x) , 0xffu, (x)                // intersect の（マスク, 時刻）
#define FOCUS_U sp.tm                         // ピント送りも同じ時刻にする
#define INST_AS thread const
#define INST_REF(I, S, i, tm) GInstance I = inst_at(S, i, tm)
#define OBJ_AS thread const
#define OBJ_REF(O, S, o, i, tm) GObject O = obj_at(S, o, i, tm)
#define VPOS(M, k, tm) mesh_pos(M, k, tm)     // コーナー k の位置・法線（形状の座標）
#define VNRM(M, k, tm) mesh_nrm(M, k, tm)
#define AREA_REF(S, i, t, a) tri_area_ref<Inst>(S, i, t)
#define PA_REF(S, c) emit_pdf_of(S, c.inst, c.tri) * tri_area_ref<Inst>(S, c.inst, c.tri) / c.area
#define INST_TAGS triangle_data, instancing, instance_motion, primitive_motion
#define INST_ACCEL acceleration_structure<instancing, instance_motion, primitive_motion>
#define CAM_VARS float3 cam_r, cam_u, cam_f, cam_p;
#define CAM_AT(S, U, tm) cam_at(S, U, tm, cam_r, cam_u, cam_f, cam_p)
#define CAM_R cam_r
#define CAM_U cam_u
#define CAM_F cam_f
#define CAM_P cam_p
#else
#define TM_FIELD
#define TM_PARAM
#define TM_ARG(x)
#define TM_SET(a, x)
#define TM_RAY(x)
#define FOCUS_U sp.next().x
#define INST_AS device const
#define INST_REF(I, S, i, tm) device const GInstance& I = S.insts[i]
#define OBJ_AS device const
#define OBJ_REF(O, S, o, i, tm) device const GObject& O = S.objects[o]
#define VPOS(M, k, tm) float3(M.pos[k])
#define VNRM(M, k, tm) float3(M.nrm[k])
#define AREA_REF(S, i, t, a) a
#define PA_REF(S, c) emit_pdf_of(S, c.inst, c.tri)
#define INST_TAGS triangle_data, instancing
#define INST_ACCEL instance_acceleration_structure
#define CAM_VARS
#define CAM_AT(S, U, tm)
#define CAM_R U.cam_right.xyz
#define CAM_U U.cam_up.xyz
#define CAM_F U.cam_fwd.xyz
#define CAM_P U.cam_pos.xyz
#endif

// 関数定数（段階 16）: シーンで使わない機能のコードを消したパイプラインを作る（番号は metal.rs の FC_* と同じ）。
// 値を与えない汎用のパイプラインでは、すべて true（どの機能も使える）
#define FEATURE(name, idx) \
    constant bool name##_v [[function_constant(idx)]]; \
    constant bool name = is_function_constant_defined(name##_v) ? name##_v : true;
FEATURE(FC_LT, 0)      // ライトツリー
FEATURE(FC_LINKS, 1)   // ライトリンク・シャドウリンク
FEATURE(FC_LG, 2)      // ライトグループのパス
FEATURE(FC_VOL, 3)     // ボリューム（ワールド・オブジェクト）
FEATURE(FC_FOG, 4)     // 霧
FEATURE(FC_ALPHA, 5)   // 影レイの遅い経路（アルファ・ボリューム）とアルファの通り抜け
FEATURE(FC_EMIT, 6)    // 発光する面
FEATURE(FC_NODES, 7)   // ノードプログラム
FEATURE(FC_MIX, 8)     // 足し合わせる BSDF（Mix / Add Shader）
FEATURE(FC_SSS, 9)     // サブサーフェス
FEATURE(FC_EXT, 10)    // 段階 12 の BSDF（異方性・薄膜・シーンなど）
FEATURE(FC_DISP, 11)   // 分散
FEATURE(FC_FILM, 12)   // 透過フィルム・データパス
FEATURE(FC_RT, 13)     // ノードの中でレイを飛ばす（Ambient Occlusion・Bevel）
FEATURE(FC_SKY, 14)    // Sky Texture（ワールド・マテリアル）
FEATURE(FC_GABOR, 15)  // Gabor Texture
FEATURE(FC_LENS, 16)   // レンズの設計データで描くカメラ
FEATURE(FC_PHOTON, 17) // コースティクスの光子を集める
FEATURE(FC_TL, 18)     // 障子越しの光（Translucent の面を光源として選ぶ。段階 31）
FEATURE(FC_SPEC, 19)   // スペクトルで描く（段階 32）
FEATURE(FC_FLAME, 20)  // 炎の光源（段階 36）
FEATURE(FC_PLANCK, 21) // 黒体の光（スペクトルで描くときの色温度。段階 36）
FEATURE(FC_NIGHT, 22)  // 月夜の空（段階 37）
FEATURE(FC_ROD, 23)    // 桿体の明るさも足し込む（夜の目。段階 37）
FEATURE(FC_KARA, 24)   // 唐紙の雲母（段階 38）
FEATURE(FC_DUSK, 25)   // 月夜に足す、沈んだ太陽の空（段階 39）
FEATURE(FC_ITA, 26)    // 磨いた板と土壁（段階 40）
FEATURE(FC_HAKU, 27)   // 箔（段階 41）
FEATURE(FC_NURE, 28)   // 濡れ（段階 42）
FEATURE(FC_FLICK, 30)  // 曲がった炎（段階 44）
FEATURE(FC_RADEN, 31)  // 螺鈿の貝（段階 45）
FEATURE(FC_URU, 32)    // 透き漆と蒔絵（段階 46）
FEATURE(FC_YU, 33)     // 釉薬（段階 47）
FEATURE(FC_ORI, 34)    // 織物（段階 49）
FEATURE(FC_YUTEKI, 35) // 油滴と曜変の斑点（段階 51）
FEATURE(FC_YUKI, 36)   // 雪（段階 53）
FEATURE(FC_HA, 37)   // 葉（段階 54）
FEATURE(FC_KEMURI, 38) // 煙（段階 66）
FEATURE(FC_KOUCHU, 39) // 光柱（段階 74）
FEATURE(FC_KUUKI, 40)  // 空気の澄み具合（段階 77）
FEATURE(FC_PHASE, 41)  // HG でない位相関数（段階 82）
FEATURE(FC_DAY, 42)    // 一日を一度に描く（段階 92）
FEATURE(FC_KIRI, 43)   // 水滴の霧（段階 99）
FEATURE(FC_MURA, 44)   // 霧のむら（段階 100）
FEATURE(FC_LB, 45)     // 灯のボケ: 小さな灯から、レンズを通してフィルムへ光を飛ばす（段階 113）
FEATURE(FC_POL, 46)    // 偏光（段階 121）
FEATURE(FC_NOISE, 47)  // 画素ごとのノイズの大きさを測る（CLI の --noise）
FEATURE(FC_ADAPT, 49)  // きれいになった升目を飛ばす（段階 129）
FEATURE(FC_RIS, 48)    // ライトツリーで選んだ候補を何個か比べる（段階 128）
FEATURE(FC_GUIDE, 29)  // 光の来る向きの学習（段階 43）

// ---------------------------------------------------------------------------
// GPU 構造体（Rust 側 gpu.rs と同じ並び。すべて 16 バイト単位）
// ---------------------------------------------------------------------------
struct Uniforms {
    float4 cam_pos;      // xyz 位置
    float4 cam_right;    // xyz 右方向 × 画面半幅（透視: tan, 平行: ワールド長）, w ピント送り（0 = なし、1 + 動かさない時間の割合。段階 109）
    float4 cam_up;       // xyz 上方向 × 画面半高, w 1 = アオリかピント送りを使う
    float4 cam_fwd;      // xyz 前方向, w = ニアクリップ
    float4 cam_shift;    // xy シフト（画面空間）, z 平行投影フラグ, w 絞り半径
    float4 cam_focus;    // x フォーカス距離, y ピント送りの先の距離の逆数, zw ピント面の傾き（tan ÷ フォーカス距離。段階 109）
    uint4  dims;         // x 幅, y 高さ, z サンプル番号, w ライト数
    uint4  bounces;      // x 全体, y 拡散, z 光沢, w 透過
    uint4  misc;         // x 透明バウンス, y 環境テクスチャ+1, z 発光三角形数, w フラグ(bit0 アルファあり, bit1 拡散の後もバンプ, bit2 当たった回数, bit3 ボリュームをレイマーチングで, bit4 ノイズの大きさを測る)
    float4 world;        // rgb ワールド色×強さ, w 環境の Z 回転
    float4 clampv;       // x 直接光クランプ, y 間接光クランプ（どちらも RGB の和の上限 = 設定の 3 倍）, z フィルタ幅, w 1/Filter Glossy（0 = 無効）
    uint4  env;          // x 重点マップ幅, y 高さ, z 重点マップあり
    uint4  win;          // x, y 描く窓の左上（全体の画素）, z, w 全体の幅・高さ
    float4 film;         // x ミストの開始, y 1/ミストの深さ, z ミストの減衰の指数, w アルファの閾値
    uint4  pass;         // x フラグ（bit0 透過フィルム, bit1 データパス）
    float4 fog;          // 霧: x 濃さ（1/m, 0 = なし）, y 範囲（カメラからの半径）, z 前方散乱 g, w すべてのガラスに足す分散
    float4 fog_color;    // 霧の色（散乱の割合）
    float4 lens;         // x 絞りの羽根の数（0 = 円）, y 羽根の回転, z 1/縦横比, w 猫目ボケの強さ
    float4 vol_ws;       // ワールドのボリューム: rgb 散乱係数, w 異方性
    float4 vol_wa;       // rgb 吸収係数, w 1 = ワールドのボリュームあり
    float4 vol_we;       // rgb 発光, w AO ノードの既定の距離（ワールドの AO の Distance）
    uint4  vol;          // x ボリュームの散乱の上限（Volume Bounces）, y 1 = オブジェクトのボリュームあり, z 1 = 発光するボリュームあり, w ロシアンルーレットをしない回数 + 1（Cycles と同じ。下位 16 ビット 反射, 上位 透明）
    uint4  lt;           // ライトツリー: x 節の数（0 = なし）, y フラグ（bit0 点・スポット・エリアを木で選ぶ, bit1 発光三角形を木で選ぶ, bit8〜 比べる候補の数（段階 128））, z 先頭のサンの数
    float4 sky[8];       // Sky Texture のワールド: sky.rs の Sky::p
    uint4  skyi;         // x 種類 + 1（0 = 空でない）, y 表のテクスチャ番号（-1 = なし）, z 1 = 波長ごとの空の表（S.sky_spec）あり, w 1 = 月夜の空（段階 37）
    float4 bg_sun;       // ワールドの太陽（sun guiding）: xyz 向き, w 円盤の半径（0 = 使わない）
    float4 sky_sun[10];  // 太陽の円盤の下端・上端の波長ごとの値（段階 35。18 個ずつ）
    float4 lens_film;    // レンズ（段階 21）: x フィルムの半幅（m）, y 半高, z 射出瞳の表の半径の上限, w フィルムの z
    float4 lens_info;    // x 面の数（0 = レンズなし）, y 絞りの半径, z 後ろの面の頂点の z, w 明るさの正規化
    float4 lens_info2;   // x 入射瞳の z（カメラの位置）, y 1 = 波長を選ぶ（色収差）
    float4 lens_surf[24];  // 面ごとに (頂点の z, 曲率半径, 有効径の半径, d 線の屈折率)。絞りは半径 0・屈折率 0、鏡は屈折率が負
    float4 lens_iv[6];     // 面ごとの分散の係数 (b × 16, c × 1024) を半精度 2 つで（4 面ずつ）
    float4 lens_asph[72];  // 面ごとに 3 つの非球面の形（段階 112）: (円錐定数, a4, a6, a8), (a10〜a16), (削り跡の傾き, 2π/輪の間隔, 1 = 横だけに曲がった円柱面（段階 114）, 1 = 非球面か円柱面)。
                           // a は有効径の縁での高さ（m）
    float4 lens_pose[2];   // アオリとピント送り（段階 109）: [0] xy レンズの傾き（軸 × sin）, zw フィルムの中心のずれ、
                           // [1] x 送った先のフィルムの z, yz そのときのずれ, w 1 = 使う
    float4 lens_cell;      // 横と縦で違うレンズ（段階 114）の表の範囲: xy フィルムの 1/4 の広がり, zw 灯の向きの sin の広がり。0 = 丸いレンズ
    float4 lens_pupil[64]; // フィルムの中心からの距離ごとの射出瞳の範囲 (x0, y0, x1, y1)
    float4 ph;           // コースティクスの光子（段階 22）: x 集める半径 r, y 1/セルの大きさ（2r）, z 1/(πr²), w 半径の倍率
    uint4  ph_i;         // x 1 パスの光子の数（0 = 使わない）, y ハッシュの表の大きさ − 1, z 1 = 表に入れる, w 光子の表の容量
    uint4  ph_n;         // x 的の数, y 光子を出す光源の数, z 確かめる用（BLENDRT_PH_DEBUG）, w 1 = 空気で散った光子をカメラへつなぐ（段階 106）
    float4 ph_b;         // シーンを囲む球: xyz 中心, w 半径
    float4 gh;           // レンズのゴースト（段階 23）: x 明るさの倍率, y コーティング, z 光線を出す平面の z, w その円盤の半径
    uint4  gh_i;         // x 1 サンプルの光線の数（0 = 描かない）, y 光源の数, z カメラが指定した光線の数
    float4 gh2;          // x センサーの反射率（0 = センサーで反射するゴーストを描かない。段階 24）, yzw 描く範囲とカメラの枠の関係（猫目ボケ用）
    uint4  tl;           // 障子越しの光（段階 31）: x Translucent の面のセルの数（0 = 使わない）, y 1 = スペクトルで描く（段階 32）,
                         // z bit0 炎の光源がある, bit1 黒体のライトがある（段階 36）, bit2 曲がった炎がある（段階 44）, w 1 回の呼び出しで続けて描くサンプルの数（段階 52）
    float4 night[8];     // 月夜の空（段階 37）: night.rs の Night::uniform
    float4 eye;          // 夜の目（段階 37）: x 強さ（0 = 使わない）, y 青み, z ぼけ（y, z は読むときに CPU で使う）
    float4 gd;           // 向きの学習（段階 43）: x 学習した向きを選ぶ確率（0 = 使わない）, y カメラからの距離に対する升目の大きさ, z 打ち切りの強さ, w 光源を調べる確率の強さ（段階 52）
    uint4  lb;           // 灯のボケ（段階 113）: x 1 サンプルの光線の数（0 = 使わない）, y 灯の数, z 受け持ちの表の中の、炎の始まり, w 瞳の表の数
    uint4  gd_i;         // x 升目の表の大きさ − 1, y 1 = 学習する, z 1 = 学習した分布で選ぶ, w 1 = 表を空にする（guide_build）
    float4 kouchu;       // 光柱（段階 74）: x 板の面積 × 数（1/m。0 = なし）, y 傾きの標準偏差（rad）, z 層の下の高さ, w 層の上の高さ
    float4 kouchu2;      // x 板で返して道を続ける確率, y 数える距離の上限（m）, z 結晶のある所の割合（1 = 一様）, w むらの横の大きさ（m）
    float4 kouchu3;      // 細氷のきらめき（段階 76）: x 向きのばらばらな結晶の面積 × 数（1/m。0 = なし）, y 返す光の広がりの半径² の上限（rad²）,
                         // z 数える距離の上限（m）, w 升目の大きさ（m）
    float4 kouchu4;      // x 結晶の数密度（1/m³）, y 1 つの面積（m²）, z 回折の広がりの半径²（rad²）, w 光りうる結晶の数の上限の重みの和 B
    uint4  kira_tab[64]; // 灯を選ぶ 256 の表。下位 16 ビット 光源の番号, 上位 16 ビット その灯の欄の数（0 = 表を使わず一様に選ぶ）
    float4 kuuki;        // 空気（段階 77）: x 分子の散乱係数（550 nm、1/m。0 = なし）, y 粒の散乱係数, z 粒の吸収係数, w 層の上の高さ（m）
    float4 kuuki2;       // x 粒の位相関数の g, y 粒のオングストローム指数, z カメラからの半径（m）
    float4 halo;         // ハロ（段階 78）: x 向きのばらばらな結晶の平均の影の面積 × 数（1/m。0 = なし）, y そろった板の側面の係数（1/m）,
                         // z 灯のハロのきらめきの数の上限の係数 π·Pmax/W（0 = なし）, w Pmax（1/sr）
    float4 kouchu5;      // 結晶で弱まる光（段階 79）: x 向きのばらばらな結晶の平均の影の面積 × 数（1/m）, y そろった板の側面の係数（1/m。
                         // 水平の成分を掛ける）, z 板の上下の面（上から見た面積 × 数。|d.z| を掛ける）, w 1 = 弱める（0 = 弱めない）
    uint4  halo_lt[16];  // 灯のハロ（段階 80）: 光の点で描く灯を選ぶ 64 の表（kira_tab と同じ形）
    uint4  halo_g[2];    // 光の点で描く灯の番号（8 つまで。0xffffffff = なし）
    float4 halo2;        // x 光の点で描く灯の、結晶の数の上限の重みの和 B_h（0 = 光の点なし）, y その灯の数
    float4 vol_wp;       // ワールドのボリュームの HG でない位相関数（段階 82。GMaterial.vol_p と同じ形）
    uint4  day;          // 一日を一度に描く（段階 92）: x 時刻の数（0 = 使わない）
    float4 kiri;         // 水滴の霧（段階 99）: x 消散係数（1/m）, y この高さまで濃さ 1, z この高さで消える（m）, w 位相関数の g
    float4 mura;         // 霧のむら（段階 100）: x 強さ m（濃さは平均の 1 − m 〜 1 + m 倍。0 = なし）, y 1 ÷ 横の大きさ（1/m）, z 1 ÷ 縦の大きさ,
                         // w 前へ散る山を切った後の霧の濃さの割合（段階 102。むらがなくても入る）
    float4 mura_o[3];    // むらの 3 つの細かさ: xyz ノイズの座標のずれ（風で流れた分を含む）, w 座標の倍率
    float4 pol;          // 偏光（段階 121）: x 1 = 偏りも運ぶ, y 1 = PL フィルターあり, zw フィルターが吸う向き（カメラの右と上の成分）
    float4 skypol;       // 青空の偏り（段階 123）: x 1 = 使う, y 太陽（か月）の方位, z 1 = 沈んだ太陽の空の表もある, w その太陽の方位
};

struct GMaterial {
    float4 base;        // rgb ベースカラー, w メタリック
    float4 p0;          // x ラフネス, y IOR, z 透過, w アルファ
    float4 spec;        // rgb スペキュラーティント, w スペキュラーレベル
    float4 coat;        // rgb コートティント, w コートの重み
    float4 p1;          // x コートラフネス, y コート IOR, z シーン, w ノーマル強さ
    float4 emission;    // rgb 発光（色×強さ）
    int4   tex0;        // ベースカラー, メタリック, ラフネス, アルファ のテクスチャ番号（-1 なし）
    int4   tex1;        // 発光, ノーマルマップ, パスインデックス, フラグ(bit0 アルファあり, bit1 発光, bit2 aniso・film・sheen を使う,
                        //   bit3 表を光源としてサンプルする, bit4 裏をサンプルする（Emission Sampling）,
                        //   bit5 Bump Map Correction を切ってある)
    int4   chan;        // 上の 4 つのテクスチャチャンネル（0 カラー, 1 アルファ）
    uint4  reg0;        // ノードプログラムの値（0xffffffff = 使わない）: ベースカラー, メタリック, ラフネス, アルファ
    uint4  reg1;        // 発光, 法線, 透過, -
    uint4  prog;        // x 命令の先頭, y 命令数（0 = プログラムなし）, z 定数の先頭, w フラグ
    float4 sss;         // サブサーフェス: rgb 半径（Scale 込み）, w 重み（0 = なし）
    float4 sss2;        // x 異方性, y 入口の IOR, z 入口の粗さ α, w 方式（1 ランダムウォーク, 2 肌, 3 Christensen-Burley, 4 旧ランダムウォーク）
    float4 vol_s;       // ボリューム: rgb 散乱係数, w 異方性
    float4 vol_a;       // rgb 吸収係数, w フラグ（bit0 あり, bit1 場所で変わる, bit2 発光, bit3 サーフェスなし, bit4 散乱）
    float4 vol_e;       // rgb 発光
    uint4  vprog;       // ボリュームのプログラム（prog と同じ形）
    uint4  vreg;        // x 散乱, y 吸収, z 発光 のレジスタ（OPD_NONE = 定数）
    float4 aniso;       // x 異方性, y 回転, z フラグ（SF_*）, w 拡散の粗さ
    float4 film;        // x 薄膜の厚さ（nm）, y 薄膜の IOR, z シーンの粗さ
    float4 sheen;       // rgb シーン（重み × ティント）
    uint4  reg2;        // ノードプログラムの値: 接線, 異方性, 回転, 葉の重み
    uint4  mix;         // 足し合わせる BSDF（葉）: x 最初の葉のマテリアル番号, y 葉の数（0 = なし）。葉の重みは film.w か reg2.w。
                        // z 発光の黒体の温度（float。0 = 黒体でない）, w 発光の赤の値に掛けて明るさにする倍率（float。段階 36）
    float4 washi;       // 和紙（段階 33、SF_WASHI のとき）: x まっすぐ抜ける割合, y 広がりの κ, z 繊維のむらの強さ, w 繊維の長さ（m）
    float4 igusa;       // い草（段階 34、SF_IGUSA のとき）: x 莖の太さ（m）, y 目の幅（m）, z 目のくぼみ, w 色のばらつき
    float4 kara;        // 唐紙（段階 38、SF_KARA のとき）: x 雲母の重なり τ, y 傾きの σ, z 薄片の差し渡し（m）, w 摺りむら
    float4 kara2;       // x 文様（0 全面, 1 桐紋）, y 紋の大きさ（m）, z 間隔（m）
    float4 ita;         // 磨いた板（段階 40、SF_ITA のとき）: x 板の幅（m。0 = 1 枚）, y 板の長さ（m。0 = 継がない）, z 年輪の幅（m）, w 木目の濃さ
                        // 土壁（SF_TSUCHI のとき）: x 砂の粒（m）, y 砂のざらつき（傾き）, z こてむら（傾き）, w 色むら
    float4 ita2;        // 板: x 繊維の反射 k, y 広がり β, z 杢（繊維の傾き）, w 磨き
                        // 土壁: x 藁の量, y 藁の長さ（m）, z 藁の繊維の反射 k, w β
    float4 ita3;        // 板: x 人の通る幅の半分（m。0 = 全体）, y 磨きのむら, z うねり（傾き）, w 目やせ（m）
                        // 油滴（段階 51）: igusa と washi に、yu_spots の a・b を入れる
                        // 箔（段階 41、SF_HAKU のとき）: ita = 箔の 1 辺（m）, 箔足の幅（m）, GGX の α, 皺（傾き）
                        // ita2 = 擦れのしきい値, 箔ごとのちがい, 0 箔押し 1 砂子, 砂子の覆う割合 | ita3 = 切箔の 1 辺（m）, 野毛の割合, 霞
                        // 螺鈿（段階 45、is_raden のとき）: ita = 1 周期の厚さ（nm）, 場所のちがい, うねり（傾き）, うねりの大きさ（m）
                        // ita2 = GGX の α, ばらつき（表の番号 0〜1）, 0 全面 1 割貝 2 微塵貝, 地の白さ | ita3 = 1 片の大きさ（m）, すき間（m）, 微塵貝の重なり τ
    float4 yuki;        // 雪（段階 53、tex1.w の bit 6 のとき）: x 厚さ X（輸送の光学的厚さ × 3/4）, y 吸収の長さ ξd（m）, z 煤の吸収（1/m。550 nm）, w きらめきの面の面積（m²。0 = なし）
    float4 yuki2;       // x 積もる傾きの限りの余弦（-2 = 向きによらず全体が雪、-3 = そのうえ煤の量をベースカラーの明るさで変える）, y 積もり方のむら, z むらの大きさ（m）, w 雪の面のざらつき（傾き）
    float4 vol_p;       // ボリュームの HG でない位相関数（段階 82）: xyz 係数, w 散乱のうちその割合（0 = HG だけ。負なら Fournier-Forand、正なら Draine）
};

struct GTexture {
    uint4 info;         // x オフセット(テクセル), y 幅, z 高さ, w フラグ(bit0 HDR, bit1 sRGB, bit2 最近傍, bit4-6 拡張モード)
};

struct GLight {
    float4 pos;         // xyz 位置, w 種類 (0 点, 1 サン, 2 スポット, 3 エリア, 4 炎, 5 薪の火。段階 63)
    float4 dir;         // xyz 照射方向, w 半径
    float4 u;           // xyz U 軸（全長）, w 楕円フラグ
    float4 v;           // xyz V 軸（全長）, w 面積
    float4 strength;    // rgb 放射輝度（球・エリア・サン）または放射強度（半径 0 の点）
    float4 spot;        // x cos(スポット半角), y スポットのぼかし幅, z cos(サン半角), w Soft Falloff（1 = 受ける点を向いた円盤）。サンでは w = 1 − cos(半角)（0 = 角度なし）
    uint4  ext;         // x ライトツリーの光源番号（0xffffffff = 入っていない）, y ライトグループ（0 = なし）,
                        // z 黒体の温度（float。0 = 黒体でない。スペクトルで描くときだけ入れる）, w その明るさの倍率（float。段階 36）
    uint4  link;        // xy 照らすライトセット（64 bit）, zw 影を落とすシャドウセット（64 bit）
};

// ライトツリーの節
struct GLtNode {
    float4 bmin;        // xyz 箱の最小, w 強さ
    float4 bmax;        // xyz 箱の最大, w 円錐の theta_o
    float4 axis;        // xyz 円錐の軸, w theta_e
    uint4  info;        // 葉: x 光源の先頭, y 数 / 内側: x 左の子, y 右の子。z 親（0xffffffff = 根）, w 1 = 葉
    uint4  mask;        // xy 照らすライトセット
    float4 trig;        // cos θo, sin θo, cos(θo+θe)（π 超は −2）, cos(θe−θo)（負なら 2）
};

// ライトツリーの光源
struct GLtEmitter {
    float4 c;           // xyz 中心, w 強さ
    float4 axis;        // xyz 円錐の軸, w theta_o
    float4 v0, v1, v2;  // 三角形の頂点（ワールド）。v0.w = theta_e, v1.w = 1/面積
    uint4  info;        // x 種類（0 ライト, 1 三角形）, y ライトの番号か発光三角形の表の番号, z 入っている葉
    uint4  mask;        // xy 照らすライトセット
    float4 trig;        // 円錐の三角関数（点・スポットは θo = 0 として）
};

struct Hit {
    float3 p;
    float3 ng;      // 幾何法線（三角形の表向き）
    float3 ns;      // シェーディング法線
    float3 nsm;     // ノード・法線マップで曲げる前のなめらかな法線（Cycles の sd->N。bump_shadowing_term 用）
    float2 uv;
    float4 tangent;
    uint   inst;    // インスタンス番号
    uint   tri;     // 形状の中の三角形番号
    uint   mat;
    uint   leaf;    // BSDF を読むマテリアル（足し合わせる BSDF から選んだ葉。なければ mat）
    float2 bary;    // 重心座標（2 番目・3 番目のコーナーの重み）
    float  eps;     // この三角形から光線を出すときに、幾何法線の向きへ離す距離（tri_eps）
    TM_FIELD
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
    device const float4*        attr;   // 属性（Attribute ノード用）: 属性ごとに三角形のコーナーの値を並べる
    device const uint2*         ainfo;  // 属性ごとの（名前のハッシュ, bit0 float2）
    uint nattr;
    uint nkey;                          // 露光の間に変形する形状の、時刻の数（段階 122。0 = 変形しない）
    device const packed_float3* orig;   // 形を動かす前の位置（コーナーごと。段階 25）と、その後ろに法線。動かしていなければ null
    device const packed_float3* mot;    // 時刻ごとの位置（コーナーごと × nkey）と、その後ろに法線（同じ並び。段階 122）
};

// Texture Coordinate / Object Info が使うオブジェクトの情報
struct GObject {
    float4 m0, m1, m2;   // ローカル → ワールド（行）
    float4 i0, i1, i2;   // ワールド → ローカル（行）
    float4 gmul;         // xyz Generated の倍率, w Random
    float4 gsub;         // xyz Generated の引く量
    float4 pass;         // x パスインデックス, y UV マップあり（1 / 0）
    uint4  link;         // x 受け手のライトセット, y 遮る側のシャドウセット, z ライトグループ（0 = なし）
    uint4  mask;         // 発光するオブジェクトとして: xy 照らすライトセット, zw 影を落とすシャドウセット
    float4 color;        // オブジェクトの色（Object Info の Color / Alpha）
};

// 場所で変わるボリュームの上限の升目（段階 81）: （オブジェクト, マテリアル）の組ごとに、ワールドの箱を升目に分け、
// 升目ごとに消散係数（3 色の大きいほう）の上限を持つ。デルタトラッキング・比のトラッキングの多数派の係数に使う
struct GVolGrid {
    float4 lo;     // xyz 箱の下の角, w 太陽までの透過率の表（vsunt）の先頭（段階 84。負 = なし）
    float4 inv;    // xyz 升目の数 / 箱の大きさ, w 細かい上限の升目の割り方 F（段階 83）
    uint4  dims;   // xyz 升目の数, w 上限の表（vmaj）の先頭
    uint4  key;    // x オブジェクト（GObject）, y マテリアル, z 同じオブジェクトの次の升目（0xffffffff = なし）, w 細かい上限の表（vmajf）の先頭
};

// 形状を置くインスタンス
struct GInstance {
    float4 m0, m1, m2;   // ローカル → ワールド（行）
    float4 n0, n1, n2;   // 法線の変換（逆転置 × 行列式の符号。行）
    uint4  info;         // x 形状番号, y スロット表の先頭, z スロット数, w フラグ(bit0 鏡像, bit1 合わせた形状)
                         // 合わせた形状では y = メンバーの先頭のインスタンス番号
    uint4  emit;         // x 発光三角形の pdf 表の先頭（0xffffffff = 発光なし）, z 障子越しの光の三角形の表の先頭（同じ）,
                         // w 動く物の行列の、mkeys での場所（段階 122。0 = 動かない）
};

// 障子越しの光（段階 31）のセル: Translucent の三角形を n² 個に分けた小さな三角形（ワールド）。
// v0.w = インスタンス番号, v1.w = 三角形番号（どちらもビットのまま）, v2.w = 選ぶ確率
struct GTlCell {
    float4 v0, v1, v2;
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
    device const float*         bsdf_tab;   // Cycles のマイクロファセットのアルベド表（bsdf_tables.rs）
    device const GLtNode*       lt_nodes;
    device const GLtEmitter*    lt_emit;
    device const uint*          emit_node;  // 発光三角形 → ライトツリーの光源番号（emit_pdf と同じ並び）
    device const GTlCell*       tl_cells;   // 障子越しの光（段階 31）: Translucent の面のセル
    device const float*         tl_cdf;     // セルを選ぶ確率の累積
    device const uint2*         tl_tri;     // 三角形 → (最初のセル, 1 辺の分け方の数)。GInstance.emit.z から
    device const float*         sky_spec;   // 波長ごとの空の表（段階 35）: [行（0 = 真下）256][列 256（左半分）][波長 18]
    device const float*         night;      // 月夜の空（段階 37）: 大気光 69 | 月の模様 512² | 星の升目の始まり | 星（向き・RGB）
    device const float4*        maki_blob;  // 薪の火（段階 63）の塊: 4 つずつ（maki_line の説明）
    device const float4*        maki_chunk; // MAKI_CHUNK 個ずつの塊に 3 つ: 囲む球（中心, 半径）, まとめたガウスの中心, （明るさの和, 1/σ², 正規化の係数）
    device const float*         maki_cdf;   // 塊を選ぶ確率の累積（ライトごとに 0〜1）
    device const float4*        smoke_puff; // 煙（段階 66）の塊: 2 つずつ（中心, σ / 550 nm の光を弱める断面積 m², 0, 0, 0）
    device const float4*        smoke_chunk;// [0].x 球の数（uint のビット）/ [1] 全体を囲む球 / [2..] 32 個ずつを囲む球（中心, 半径）
    device const float4*        hanabi_seg; // 花火（段階 68）の線分: 4 つずつ（p0, w0）（p1, w1）（RGB の色, 0）（温度か −2 − 色の番号, 倍率, 0, 0）
    device const float4*        hanabi_star;// 星のまとまり: 3 つずつ（カプセルの端 a, 半径）（端 b, 0）（最初の線分, 線分の数（uint のビット）, 0, 0）
    device const float*         hanabi_cdf; // 線分を光の量で選ぶ累積（玉ごとに 0〜1）
    device const float*         halo_tab;   // ハロ（段階 78）の表: 向きのばらばらな結晶 8 波長 × 720 | 板 251 × 720（halo.rs）
    device atomic_uint*         hit_stats;  // 物ごとに当たった回数（段階 71。hit_count。数えないときは使わない）
    device const GVolGrid*      vgrids;     // 場所で変わるボリュームの上限の升目（段階 81。GObject.link.w = 先頭 + 1）
    device const float2*        vmaj;       // 升目ごとの消散係数の（上限, 下限）
    device const float*         vmajf;      // 升目を F³ に分けた細かい升目ごとの上限（段階 83。升目の上限を超えない）
    device const float*         vsunt;      // 升目の角ごとの、いちばん強い太陽までのおおよその透過率（段階 84）
    device const float*         kiri_tab;   // 水滴の霧（段階 99）の表（並びは kiri.rs）
    device const float4*        mkeys;      // 露光の間の動き（段階 122）: [0] = カメラの（場所, 数）・シャッターの表の（場所, 数）（uint のビット）、
                                            // 物ごとに [数（uint のビット）][時刻ごとの行列（3 行）…]
    device const float*         sky_pol;    // 青空の偏り（段階 123）の表（並びは twilight/pol.rs）: 空 | 沈んだ太陽の空、か、時刻ごとの空
};

#ifdef MB
struct Xf34 { float4 r0, r1, r2; };
// 等間隔の時刻の行列 n 個を、時刻 tm で混ぜる（Metal の交差判定と同じく、成分ごとに直線で混ぜる）
inline Xf34 motion_xf(device const float4* m, uint n, float tm) {
    if (n < 2u) return Xf34{m[0], m[1], m[2]};
    float f = clamp(tm, 0.0f, 1.0f) * float(n - 1u);
    uint i = min(uint(f), n - 2u);
    f -= float(i);
    device const float4* a = m + 3u * i;
    return Xf34{mix(a[0], a[3], f), mix(a[1], a[4], f), mix(a[2], a[5], f)};
}
// 時刻 tm のインスタンス
inline GInstance inst_at(constant Scene& S, uint i, float tm) {
    GInstance I = S.insts[i];
    if (I.emit.w != 0u) {
        device const float4* k = S.mkeys + I.emit.w;
        Xf34 x = motion_xf(k + 1, as_type<uint>(k[0].x), tm);
        I.m0 = x.r0; I.m1 = x.r1; I.m2 = x.r2;
        float s = (I.info.w & 1u) != 0u ? -1.0f : 1.0f;
        I.n0 = float4(cross(x.r1.xyz, x.r2.xyz) * s, 0.0f);
        I.n1 = float4(cross(x.r2.xyz, x.r0.xyz) * s, 0.0f);
        I.n2 = float4(cross(x.r0.xyz, x.r1.xyz) * s, 0.0f);
    }
    return I;
}
// 時刻 tm のオブジェクト（インスタンス inst のもの。0xffffffff = 動かない）
inline GObject obj_at(constant Scene& S, uint o, uint inst, float tm) {
    GObject O = S.objects[o];
    if (inst != 0xffffffffu && S.insts[inst].emit.w != 0u) {
        GInstance I = inst_at(S, inst, tm);
        O.m0 = I.m0; O.m1 = I.m1; O.m2 = I.m2;
        float d = (I.info.w & 1u) != 0u ? -1.0f : 1.0f;
        d /= dot(I.m0.xyz, I.n0.xyz) * d;
        float3 T = float3(I.m0.w, I.m1.w, I.m2.w);
        float3 a = float3(I.n0.x, I.n1.x, I.n2.x) * d, b = float3(I.n0.y, I.n1.y, I.n2.y) * d, c = float3(I.n0.z, I.n1.z, I.n2.z) * d;
        O.i0 = float4(a, -dot(a, T)); O.i1 = float4(b, -dot(b, T)); O.i2 = float4(c, -dot(c, T));
    }
    return O;
}
// 形状のコーナー k の、時刻 tm の位置と法線（形状の座標）
inline float3 mesh_key(device const packed_float3* v, uint n, uint nk, uint k, float tm) {
    float f = clamp(tm, 0.0f, 1.0f) * float(nk - 1u);
    uint i = min(uint(f), nk - 2u);
    return mix(float3(v[i * n + k]), float3(v[(i + 1u) * n + k]), f - float(i));
}
inline float3 mesh_pos(device const GMesh& M, uint k, float tm) {
    return M.nkey < 2u ? float3(M.pos[k]) : mesh_key(M.mot, 3u * M.ntri, M.nkey, k, tm);
}
inline float3 mesh_nrm(device const GMesh& M, uint k, float tm) {
    return M.nkey < 2u ? float3(M.nrm[k]) : mesh_key(M.mot + 3u * M.ntri * M.nkey, 3u * M.ntri, M.nkey, k, tm);
}
// 時刻 tm のカメラ（右・上・前・位置）
inline void cam_at(constant Scene& S, constant Uniforms& U, float tm, thread float3& r, thread float3& u, thread float3& f, thread float3& p) {
    r = U.cam_right.xyz; u = U.cam_up.xyz; f = U.cam_fwd.xyz; p = U.cam_pos.xyz;
    uint4 h = as_type<uint4>(S.mkeys[0]);
    if (h.y == 0u) return;
    Xf34 x = motion_xf(S.mkeys + h.x, h.y, tm);   // 列 = 右・上・後ろ（長さ 1）・位置
    r = normalize(float3(x.r0.x, x.r1.x, x.r2.x)) * length(r);
    u = normalize(float3(x.r0.y, x.r1.y, x.r2.y)) * length(u);
    f = -normalize(float3(x.r0.z, x.r1.z, x.r2.z));
    p = float3(x.r0.w, x.r1.w, x.r2.w);
}
// 乱数 → 露光の中の時刻。シャッターの開き方の曲線があれば、よく開いている時刻ほど多く選ぶ（累積の逆を表にしたもの）
inline float shutter_time(constant Scene& S, float u) {
    uint4 h = as_type<uint4>(S.mkeys[0]);
    if (h.w < 2u) return u;
    float f = u * float(h.w - 1u);
    uint i = min(uint(f), h.w - 2u);
    device const float* t = (device const float*)(S.mkeys + h.z);
    return mix(t[i], t[i + 1u], f - float(i));
}
#endif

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
    TM_FIELD
    float2 next() {
        uint seed = hash_u(hash_combine(pixel_seed, dim++));
        uint i = nested_scramble(index, seed);
        uint2 p = sobol2(i);
        p.x = nested_scramble(p.x, hash_u(seed ^ 0xa511e9b3u));
        p.y = nested_scramble(p.y, hash_u(seed ^ 0x63d83595u));
        return min(float2(p >> 8) * (1.0f / 16777216.0f), float2(0.99999994f));
    }
};
#ifdef MB
// この道の時刻を選ぶ（ほかの乱数の並びは変えない）
inline float path_time(constant Scene& S, thread const Sampler& sp) {
    Sampler t;
    t.pixel_seed = hash_u(sp.pixel_seed ^ 0x6d2b79f5u);
    t.index = sp.index;
    t.dim = 0u;
    return shutter_time(S, t.next().x);
}
#endif

// ---------------------------------------------------------------------------
// 補助
// ---------------------------------------------------------------------------
inline float luminance(float3 c) { return dot(c, float3(0.2126f, 0.7152f, 0.0722f)); }
inline float max3(float3 c) { return max(c.x, max(c.y, c.z)); }
inline float min3(float3 c) { return min(c.x, min(c.y, c.z)); }
inline float sqr(float x) { return x * x; }

inline void make_frame(float3 n, thread float3& t, thread float3& b) {
    float s = n.z >= 0.0f ? 1.0f : -1.0f;
    float a = -1.0f / (s + n.z);
    float c = n.x * n.y * a;
    t = float3(1.0f + s * n.x * n.x * a, s * c, -s * n.x);
    b = float3(c, s + n.y * n.y * a, -n.y);
}

// 三角形のない所（エリアライトの面）から出る光線の原点のずらし（Wächter & Binder 2019）。
// 三角形から出る光線は RayOrg（下）を使う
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

// 円錐の中を一様に選ぶ。om = 1 − cos(半角) を直接受け取る（サンの小さな円盤で、1 − cos を float で引くと桁が落ちるため）
inline float3 sample_cone_om(float2 u, float om, float3 axis) {
    float t = u.x * om;                         // 1 − cosθ
    float sin_t = sqrt(max(0.0f, t * (2.0f - t)));
    float phi = 2.0f * PI * u.y;
    float3 a, b;
    make_frame(axis, a, b);
    return normalize(a * (cos(phi) * sin_t) + b * (sin(phi) * sin_t) + axis * (1.0f - t));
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

// ---------------------------------------------------------------------------
// Sky Texture（Cycles の kernel/svm/sky.h の移植。Apache-2.0, Copyright 2011-2022 Blender Foundation）
// p は sky.rs の Sky::p と同じ並び。lut は Single / Multiple Scattering の表のテクスチャ番号
// ---------------------------------------------------------------------------
// XYZ → シーンリニア（nodes.rs の XYZ_TO_REC709 と同じ）
inline float3 sky_xyz_to_rgb(float3 c) {
    return max(float3(dot(float3(3.240970f, -1.5373844f, -0.4986114f), c),
                      dot(float3(-0.96924347f, 1.875967f, 0.04155468f), c),
                      dot(float3(0.05562988f, -0.2039765f, 1.0569711f), c)), 0.0f);
}
template <typename P>
inline float sky_perez(P lam, float theta, float gamma) {
    float ct = cos(theta), cg = cos(gamma);
    return (1.0f + lam[0] * exp(lam[1] / ct)) * (1.0f + lam[2] * exp(lam[3] * gamma) + lam[4] * cg * cg);
}
template <typename P>
inline float sky_hosek(P c, float theta, float gamma) {
    float ct = cos(theta), cg = cos(gamma);
    float exp_m = exp(c[4] * gamma);
    float ray_m = cg * cg;
    float mie_m = (1.0f + ray_m) / pow(1.0f + c[8] * c[8] - 2.0f * c[8] * cg, 1.5f);
    float zenith = sqrt(ct);
    return (1.0f + c[0] * exp(c[1] / (ct + 0.01f))) * (c[2] + c[3] * exp_m + c[5] * ray_m + c[6] * mie_m + c[7] * zenith);
}
// kind: 0 Preetham, 1 Hosek-Wilkie, 2 Single Scattering, 3 Multiple Scattering
template <typename P>
inline float3 sky_eval(constant Scene& s, P p, uint kind, int lut, float3 dir, float moon = -1.0f) {   // moon ≥ 0 なら、太陽の周辺減光の代わりに月の面の重み
    float theta0 = acos(clamp(dir.z, -1.0f, 1.0f));
    float phi0 = atan2(dir.y, dir.x);
    if (kind <= 1u) {
        float phi = -phi0 + 0.5f * PI;
        float sun_t = p[1], sun_p = p[0];
        float cospsi = sin(theta0) * sin(sun_t) * cos(sun_p - phi) + cos(theta0) * cos(sun_t);
        float gamma = acos(clamp(cospsi, -1.0f, 1.0f));
        float theta = min(theta0, 0.5f * PI - 0.001f);
        if (kind == 0u) {
            float x = p[3] * sky_perez(p + 14, theta, gamma);
            float y = p[4] * sky_perez(p + 23, theta, gamma);
            float Y = p[2] * sky_perez(p + 5, theta, gamma);
            float X = y != 0.0f ? (x / y) * Y : 0.0f;
            float Z = (y != 0.0f && Y != 0.0f) ? (1.0f - x - y) / y * Y : 0.0f;
            return sky_xyz_to_rgb(float3(X, Y, Z));
        }
        float3 xyz = float3(sky_hosek(p + 5, theta, gamma) * p[2], sky_hosek(p + 14, theta, gamma) * p[3],
                            sky_hosek(p + 23, theta, gamma) * p[4]);
        return sky_xyz_to_rgb(xyz) * (2.0f * PI / 683.0f);
    }
    float sun_elevation = p[6], sun_rotation = p[7], angular = p[8], intensity = p[9], earth_angle = p[10];
    float3 xyz = float3(0.0f);
    float st = sun_elevation - 0.5f * PI, sp = sun_rotation - 0.5f * PI;
    float3 sun_dir = float3(sin(st) * cos(sp), sin(st) * sin(sp), cos(st));
    float sun_dir_angle = 2.0f * atan2(length(dir - sun_dir), length(dir + sun_dir));
    float half_a = angular * 0.5f;
    float dir_elevation = 0.5f * PI - theta0;
    if (angular >= 0.0f && sun_dir_angle < half_a && dir_elevation > earth_angle) {
        float y = (dir_elevation - sun_elevation) / angular + 0.5f;
        float r = sun_dir_angle / half_a;
        float limb = moon >= 0.0f ? moon : 1.0f - 0.6f * (1.0f - sqrt(1.0f - r * r));
        float3 bottom = float3(p[0], p[1], p[2]), top = float3(p[3], p[4], p[5]);
        xyz = (bottom + (top - bottom) * y) * intensity * limb;
    }
    float x = (-phi0 - 0.5f * PI + sun_rotation) * 0.1591549430918953f;
    x -= floor(x);
    float y = copysign(sqrt(abs(dir_elevation) * (2.0f / PI)), dir_elevation) * 0.5f + 0.5f;
    if (lut >= 0) xyz += tex_sample_mode(s, lut, float2(x, y), 1u).xyz;
    return sky_xyz_to_rgb(xyz);
}

// ---------------------------------------------------------------------------
// 月夜の空（段階 37）。値は night.rs で用意する
// ---------------------------------------------------------------------------
#define NIGHT_MOON 69u                     // S.night の月の模様の始まり（512 × 512、上の行が北）
#define NIGHT_GRID (69u + 512u * 512u)     // 星の升目（180 × 90 + 1 個）
#define NIGHT_STAR (NIGHT_GRID + 180u * 90u + 1u)
inline bool night_on(constant Uniforms& U) { return FC_NIGHT && U.skyi.w != 0u; }
// 月の面の明るさの重み（日の当たる円盤で平均 1。円盤の外は 0）: 模様 × Lommel-Seeliger の式 + 地球照
inline float night_moon(constant Scene& s, constant Uniforms& U, float3 d) {
    float3 m = U.night[5].xyz, pole = U.night[0].xyz, sun = U.night[1].xyz;
    if (dot(d, m) <= 0.0f) return 0.0f;
    float3 x = (d - dot(d, m) * m) / U.night[0].w;
    float r2 = dot(x, x);
    if (r2 >= 1.0f) return 0.0f;
    float mu = sqrt(1.0f - r2);
    float3 n = x - mu * m;
    float lat = asin(clamp(dot(n, pole), -1.0f, 1.0f));
    float lon = atan2(dot(n, cross(m, pole)), -dot(n, m));
    float2 uv = float2(lon * INV_PI + 0.5f, 0.5f - lat * INV_PI) * 512.0f - 0.5f;
    float2 f = fract(uv);
    int2 i0 = clamp(int2(floor(uv)), 0, 511), i1 = clamp(int2(floor(uv)) + 1, 0, 511);
    device const float* t = s.night + NIGHT_MOON;
    float a = mix(mix(t[i0.y * 512 + i0.x], t[i0.y * 512 + i1.x], f.x), mix(t[i1.y * 512 + i0.x], t[i1.y * 512 + i1.x], f.x), f.y);
    float mu0 = max(dot(n, sun), 0.0f);
    return a * (mu0 / max(mu0 + mu, 1e-6f) + 0.5f * U.night[2].z) * U.night[1].w;
}
// 月のない空の明るさの、天頂との比（Krisciunas & Schaefer 1991）。地平線より下は 0
inline float night_ratio(constant Uniforms& U, float3 d) {
    if (d.z <= 0.0f) return 0.0f;
    float x = 1.0f / sqrt(1.0f - 0.96f * (1.0f - d.z * d.z));
    return pow(10.0f, -0.4f * U.night[4].w * (x - 1.0f)) * x;
}
// カメラから直接（か、なめらかな面に映って）見える空で、ほかの光線の空との違い: 星の光を平均の代わりに 1 つずつ置く
inline float3 night_stars(constant Scene& s, constant Uniforms& U, float3 d) {
    if (d.z <= 0.0f) return 0.0f;
    float3 c = -U.night[6].xyz;
    uint gx = min(uint((atan2(d.y, d.x) * 0.5f * INV_PI + 0.5f) * 180.0f), 179u);
    uint gy = min(uint((asin(clamp(d.z, -1.0f, 1.0f)) * INV_PI + 0.5f) * 90.0f), 89u);
    uint g = NIGHT_GRID + gy * 180u + gx;
    uint i0 = as_type<uint>(s.night[g]), i1 = as_type<uint>(s.night[g + 1u]);
    float sg = U.night[3].w, k = 0.5f / (sg * sg);
    for (uint i = i0; i < i1; i++) {
        device const float* p = s.night + NIGHT_STAR + i * 6u;
        float3 e = d - float3(p[0], p[1], p[2]);
        float t = dot(e, e) * k;
        if (t < 6.125f) c += float3(p[3], p[4], p[5]) * (exp(-t) * k * INV_PI);   // 3.5 σ まで
    }
    return c;
}

// 沈んだ太陽の空（段階 39）: S.night の後ろの、左半分の表（256 × 256。右半分は鏡写し）。night.rs の Night::dusk と同じ
inline bool dusk_on(constant Uniforms& U) { return FC_DUSK && U.night[7].z != 0.0f; }
struct DuskAt { uint4 c; float2 f; };   // 4 つの画素の番号と、横・縦の割合
inline DuskAt dusk_at(constant Uniforms& U, float3 d) {
    float e = 0.5f * PI - acos(clamp(d.z, -1.0f, 1.0f));
    float x = (-atan2(d.y, d.x) - 0.5f * PI + U.night[7].x) * 0.1591549430918953f;
    float2 p = float2((x - floor(x)) * 512.0f, (copysign(sqrt(abs(e) * (2.0f / PI)), e) * 0.5f + 0.5f) * 256.0f) - 0.5f;
    float2 b = floor(p);
    int2 x2 = clamp(int2(int(b.x), int(b.x) + 1), 0, 511), y2 = clamp(int2(int(b.y), int(b.y) + 1), 0, 255);
    uint2 u = uint2(select(x2, 511 - x2, x2 >= 256)), v = uint2(y2) * 256u;
    DuskAt a;
    a.c = uint4(v.x + u.x, v.x + u.y, v.y + u.x, v.y + u.y);
    a.f = p - b;
    return a;
}
inline float3 dusk_rgb(constant Scene& s, constant Uniforms& U, float3 d) {
    DuskAt a = dusk_at(U, d);
    device const float* t = s.night + uint(U.night[7].y);
    device const packed_float3* q = (device const packed_float3*)t;
    return mix(mix(float3(q[a.c.x]), float3(q[a.c.y]), a.f.x), mix(float3(q[a.c.z]), float3(q[a.c.w]), a.f.x), a.f.y);
}

// 一日を一度に描く（段階 92）: S.night に、時刻ごとの空の回転（DAY_MAX 個）と、時刻ごとの左半分の空の表（256 × 256 × RGB）を置く。
// スペクトルで描くとき（段階 94）は、その後ろに、時刻ごとの波長の表（256 × 256 × 18 波長）と、太陽の分光分布（18 波長）が続く
#define DAY_MAX 16u
inline bool day_on(constant Uniforms& U) { return FC_DAY && U.day.x != 0u; }
// 光源を 1 つだけ選ばずに、全部を調べる数の上限
inline uint light_all(constant Uniforms& U) { return day_on(U) ? 64u : 8u; }
struct DayAt { float az, f; uint2 row; };   // 時刻によらない分: 方位と、表の行
inline DayAt day_at(float3 d) {
    DayAt a;
    float e = 0.5f * PI - acos(clamp(d.z, -1.0f, 1.0f));
    a.az = -atan2(d.y, d.x) - 0.5f * PI;
    float y = (copysign(sqrt(abs(e) * (2.0f / PI)), e) * 0.5f + 0.5f) * 256.0f - 0.5f;
    float b = floor(y);
    a.f = y - b;
    a.row = uint2(clamp(int2(int(b), int(b) + 1), 0, 255)) * 256u;
    return a;
}
// k 番目の時刻の空（太陽の円盤を除く。ワールドの強さを掛けてある）
inline float3 day_sky(constant Scene& s, DayAt a, uint k) {
    float x = (a.az + s.night[k]) * 0.1591549430918953f;
    x = (x - floor(x)) * 512.0f - 0.5f;
    float b = floor(x);
    int2 c = clamp(int2(int(b), int(b) + 1), 0, 511);
    uint2 u = uint2(select(c, 511 - c, c >= 256));
    device const packed_float3* q = (device const packed_float3*)(s.night + DAY_MAX) + k * 65536u;
    float fx = x - b;
    return mix(mix(float3(q[a.row.x + u.x]), float3(q[a.row.x + u.y]), fx),
               mix(float3(q[a.row.y + u.x]), float3(q[a.row.y + u.y]), fx), a.f);
}

inline float3 env_eval(constant Scene& s, constant Uniforms& U, float3 d) {
    if (day_on(U)) {
        DayAt a = day_at(d);
        float3 c = 0.0f;
        for (uint k = 0; k < U.day.x; k++) c += day_sky(s, a, k);
        return c;
    }
    if (FC_SKY && night_on(U)) {
        float3 c = sky_eval(s, (constant float*)&U.sky[0], U.skyi.x - 1u, int(U.skyi.y), d, night_moon(s, U, d)) * U.night[3].xyz;
        if (d.z > 0.0f) c += U.night[4].xyz * night_ratio(U, d) + U.night[6].xyz;
        if (dusk_on(U)) c += dusk_rgb(s, U, d);
        return c * U.world.xyz;
    }
    if (FC_SKY && U.skyi.x != 0u) return sky_eval(s, (constant float*)&U.sky[0], U.skyi.x - 1u, int(U.skyi.y), d) * U.world.xyz;
    if (U.misc.y == 0u) return U.world.xyz;
    float3 dl = rotate_z(d, -U.world.w);
    return tex_sample_mode(s, int(U.misc.y) - 1, dir_to_equirect(dl), 4u).xyz * U.world.xyz;
}

// 重点マップの方向の立体角 pdf。マップは向きの空間（環境テクスチャの回転を含めて Cycles と同じく評価したもの）
inline float env_map_pdf(constant Scene& s, constant Uniforms& U, float3 d) {
    if (U.env.z != 1u) {
        return 1.0f / (4.0f * PI);
    }
    float2 uv = dir_to_equirect(d);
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

inline float3 env_map_sample(constant Scene& s, constant Uniforms& U, float2 u, thread float& pdf) {
    if (U.env.z != 1u) {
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
    float sin_t = cos((uv.y - 0.5f) * PI);
    float pdf_uv = s.env_pdf[row * w + col];
    pdf = sin_t > 1e-6f ? pdf_uv / (2.0f * PI * PI * sin_t) : 0.0f;
    return equirect_to_dir(uv);
}

// ワールドを光源として選ぶか（Cycles の背景光。World の Sampling が None か、場所で変わるのに真っ黒なら選ばない）
inline bool env_light_on(constant Uniforms& U) {
    return U.env.z != 2u && (U.misc.y != 0u || max3(U.world.xyz) > 0.0f);
}

// ワールドの太陽の円盤（Cycles の sun guiding）。円錐の中で一様に（Cycles の sample_uniform_cone）
constant float SUN_GUIDE_WEIGHT = 0.8f;   // Cycles の sun_weight 4 と map_weight 1 の比
inline float sun_one_minus_cos(float a) { return a > 0.02f ? 1.0f - cos(a) : 0.5f * a * a; }
inline float env_sun_pdf(constant Uniforms& U, float3 d) {
    float3 n = U.bg_sun.xyz;
    float z = 2.0f * atan2(length(d - n), length(d + n));
    return z < U.bg_sun.w ? (0.5f * INV_PI) / sun_one_minus_cos(U.bg_sun.w) : 0.0f;
}

// 方向の立体角 pdf
inline float env_pdf(constant Scene& s, constant Uniforms& U, float3 d) {
    if (FC_SKY && U.bg_sun.w > 0.0f) {
        return SUN_GUIDE_WEIGHT * env_sun_pdf(U, d) + (1.0f - SUN_GUIDE_WEIGHT) * env_map_pdf(s, U, d);
    }
    return env_map_pdf(s, U, d);
}

inline float3 env_sample(constant Scene& s, constant Uniforms& U, float2 u, thread float& pdf) {
    if (FC_SKY && U.bg_sun.w > 0.0f) {
        if (u.x < SUN_GUIDE_WEIGHT) {
            u.x /= SUN_GUIDE_WEIGHT;
            float omc = sun_one_minus_cos(U.bg_sun.w);
            float2 xy = sample_disk(u);
            float r2 = dot(xy, xy);
            float cos_t = 1.0f - r2 * omc;
            xy *= sqrt(max(omc * (2.0f - omc * r2), 0.0f));
            float3 t, b;
            make_frame(U.bg_sun.xyz, t, b);
            float3 d = xy.x * t + xy.y * b + cos_t * U.bg_sun.xyz;
            pdf = SUN_GUIDE_WEIGHT * (0.5f * INV_PI) / omc + (1.0f - SUN_GUIDE_WEIGHT) * env_map_pdf(s, U, d);
            return d;
        }
        u.x = (u.x - SUN_GUIDE_WEIGHT) / (1.0f - SUN_GUIDE_WEIGHT);
        float pm;
        float3 d = env_map_sample(s, U, u, pm);
        pdf = (1.0f - SUN_GUIDE_WEIGHT) * pm + SUN_GUIDE_WEIGHT * env_sun_pdf(U, d);
        return d;
    }
    return env_map_sample(s, U, u, pdf);
}

// ---------------------------------------------------------------------------
// マテリアル
// ---------------------------------------------------------------------------
#define SF_NO_BUMP_CORR 128u // Surf.flags: マテリアルの Bump Map Correction が切ってある
#define SF_TRANSLUCENT 256u  // Surf.flags: Translucent ノード（ベースカラーを裏へ通す色にする。段階 30）
#define SF_DTRANS 512u       // Surf.flags: 拡散透過（段階 31）。裏へ通す色はスペキュラーティントの場所にある
#define SF_WASHI 1024u       // Surf.flags: 和紙（段階 33）。まっすぐ抜ける割合を film_t、広がりの κ を film_ior の場所に入れる
#define SF_IGUSA 2048u       // Surf.flags: い草（段階 34）。bit 12-13 に莖の向きの軸（オブジェクト）。莖の軸（ワールド）は T に入れる
// Surf.flags: 唐紙（段階 38）。film_t にその場所の雲母の重なり τ、film_ior に傾きの σ、T にきらめきの升目（xy 番号, z 段）、
// aniso_rot に τ = 1 のときの升目あたりの薄片の数を入れる（0 = きらめきなし）
#define SF_KARA 131072u
// Surf.flags: 繊維の反射（段階 40。磨いた板と、土壁の藁）。film_t に反射の強さ k、film_ior に広がり β、T に繊維の向き（ワールド。
// 面から傾いていてよい）を入れる。bit 12-13 に板の木目の軸（オブジェクト。い草と同じ場所）
#define SF_ITA 262144u
#define SF_TSUCHI 524288u    // Surf.flags: 土壁（段階 40）。面の値は eval_surface で決め、藁の上だけ SF_ITA を付ける
#define SF_HAKU 1048576u     // Surf.flags: 箔（段階 41）。eval_surface のあとは、箔のある所だけに残る
// Surf.flags: 濡れ（段階 42）。eval_surface で、film_t に水の膜のある割合、film_ior にしみ込みの強さ、T に膜の法線（ワールド）を入れる
#define SF_NURE 8388608u
#define SF_HAKU_SHIFT 21u    // Surf.flags: bit 21-22 に箔の金属（0 金, 1 銀, 2 銅）
// Surf.flags: 螺鈿の貝（段階 45）。箔の金属 3 で表す。eval_surface のあとは、貝のある所だけに残る。film_t に 1 周期の厚さ（nm）、
// film_ior に厚さのばらつき（表の番号 0〜1）、aniso_rot に層の細かい傾きの GGX の α、T に貝の層の法線（ワールド）を入れる。
// base は貝の地の色、スペキュラーは研いだ面（下地の漆と同じ艶）
#define SF_RADEN (SF_HAKU | (3u << SF_HAKU_SHIFT))
inline bool is_raden(uint f) { return FC_RADEN && (f & SF_RADEN) == SF_RADEN; }
// Surf.flags: 透き漆（段階 46）。マテリアルでは SF_RADEN と同じ値（ita2.z が 3 以上）で、eval_surface で付け替える。24 番から上は
// マテリアルの値（float で渡す）には入らず、シェーダーの中だけで使う。film_t に層の厚さ（µm × 濃さ。粉の上なら粉までの深さ）を入れる。
// SF_URU_G = 沈んだ粉の上。T に粉の面の法線（ワールド）、aniso_rot に GGX の α、bit 26-27 に金属。研ぎ出された粉の面は SF_HAKU にする
#define SF_URU (1u << 24)
#define SF_URU_G (1u << 25)
#define SF_URU_METAL 26u
inline bool is_uru(uint f) { return FC_URU && (f & SF_URU) != 0u; }
inline bool is_uru_g(uint f) { return FC_URU && (f & SF_URU_G) != 0u; }
// 釉薬（段階 47）。透き漆と同じく eval_surface で付ける（マテリアルでは ita2.z = 6）。bit 29-30 に色を付ける金属。
// film_t に釉の厚さ（mm）、film_ior に散乱の波長の指数、T に（金属の濃さ, 濁り, 黄み）（1/mm）を入れる
#define SF_YU (1u << 28)
#define SF_YU_METAL 29u
// 油滴（段階 51）: 釉薬の面で、aniso_rot に酸化鉄の膜の厚さ（nm。0 = なし）、coat_ior にシワの間隔（nm）、sheen_r にシワの高さの標準偏差（nm）
inline bool is_yu(uint f) { return FC_YU && (f & SF_YU) != 0u; }
#define IS_FE(sf) (FC_YUTEKI && is_yu((sf).flags) && (sf).aniso_rot > 0.1f)
// 織物（段階 49）。釉薬と同じく eval_surface で付ける（マテリアルでは ita2.z = 7）。糸の上では SF_IGUSA と一緒に立て、coat_ior に
// 「色の付いた艶」の割合、film_ior にその広がり（長さの向きの角度の標準偏差）を入れる。箔の糸の上は SF_HAKU にする
#define SF_ORI (1u << 31)
#define ORI_BOUNCE 0.25f   // 影になった光のうち、隣の糸で返ってから届く割合（本物の糸の形と比べて決めた）
// 雪（段階 53）。ほかの素材の上に載る層なので、マテリアルの旗は使わず、eval_surface で雪に覆われた所だけ SF_ORI を単独で立てる
// （織物の糸では必ず SF_IGUSA と一緒）。base に下の面の拡散反射率、film_t に厚さ X、film_ior に吸収の長さ（m）、aniso_rot に煤の吸収、
// T にきらめきの升目、sheen_r に升目あたりの結晶の面の数を入れる
inline bool is_yuki(uint f) { return FC_YUKI && (f & (SF_ORI | SF_IGUSA)) == SF_ORI; }
#define SF_SHAPE_SHIFT 14u   // Surf.flags: bit 14-16 に素材の分光反射率の形（段階 35。0 = なし）
#define SF_HA (7u << SF_SHAPE_SHIFT)   // 分光反射率の形の 7 番を葉の印に使う。T に葉緑素・カロテノイド・アントシアニン、aniso_rot に褐色の色素、sheen_r に N
inline bool is_ha(uint f) { return FC_HA && (f & SF_HA) == SF_HA; }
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
    float  sss_w;       // サブサーフェスの割合（拡散のうち）
    float3 T;           // 異方性の接線（ワールド。0 = なし）
    float  aniso;       // 異方性（Principled 0..1, Glossy −1..1）
    float  aniso_rot;   // 接線の回転（1 で 1 周）
    uint   flags;       // SF_*（Glossy 式の異方性, 多重散乱なし, ガラスの色, 金属のフレネル）
    float  film_t;      // 薄膜の厚さ（nm）
    float  film_ior;
    float3 sheen;       // シーン（重み × ティント）
    float  sheen_r;     // シーンの粗さ
    float  diff_r;      // 拡散の粗さ（Oren-Nayar）
    float  blur;        // Filter Glossy のぼかし（α の下限）
    float  bsdf_w;      // BSDF 全体に掛ける重み（足し合わせる BSDF から 1 つ選んだときの 重みの和 / 不透明度）
};
// 拡散透過の色（段階 31）。面の値を増やさないよう、拡散だけの BSDF では使わないスペキュラーティントの場所に入れてある
// （面の値を 1 つ増やすだけで、関係のないアルファの通り抜けが崩れる Metal のコンパイルの問題があった）
inline float3 surf_dtrans(Surf sf) { return (sf.flags & SF_DTRANS) != 0u ? max(sf.spec_tint, 0.0f) : float3(0.0f); }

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
    o.sss_w = FC_SSS ? clamp(m.sss.w, 0.0f, 1.0f) : 0.0f;
    o.T = 0.0f;
    o.blur = 0.0f;
    o.bsdf_w = 1.0f;
    // 段階 12 の値は、使うマテリアルのときだけ読む
    if (FC_EXT && (m.tex1.w & 4) != 0) {
        float4 an = s.mats[mi].aniso, fl = s.mats[mi].film;
        o.aniso = an.x;
        o.aniso_rot = an.y;
        o.flags = uint(an.z);
        o.diff_r = an.w;
        o.film_t = fl.x;
        o.film_ior = fl.y;
        o.sheen_r = fl.z;
        o.sheen = max(s.mats[mi].sheen.xyz, 0.0f);
        // Translucent だけの BSDF: ベースカラーを裏へ通す色（スペキュラーティントの場所）にする
        if ((o.flags & SF_TRANSLUCENT) != 0u) { o.spec_tint = o.base; o.base = 0.0f; o.flags |= SF_DTRANS; }
        // 和紙（段階 33）: 拡散だけの BSDF なので薄膜の場所が空いている（面の値は増やさない）
        if ((o.flags & SF_WASHI) != 0u) { o.film_t = m.washi.x; o.film_ior = m.washi.y; }
    } else {
        o.aniso = 0.0f; o.aniso_rot = 0.0f; o.flags = 0u; o.diff_r = 0.0f;
        o.film_t = 0.0f; o.film_ior = 1.33f; o.sheen_r = 0.5f; o.sheen = 0.0f;
    }
    if ((m.tex1.w & 32) != 0) o.flags |= SF_NO_BUMP_CORR;
    return o;
}

// @NODES@

// ---------------------------------------------------------------------------
// GGX（Trowbridge-Reitz）
// ---------------------------------------------------------------------------
inline float ggx_D(float3 m, float ax, float ay) {
    // Cycles の bsdf_aniso_D と同じ値。c2·(α²−1)+1 の形は α が小さいと float で 0 に潰れるので、
    // 長さの 2 乗に α_x·α_y を掛けた x²·α_y/α_x + y²·α_x/α_y + z²·α_x·α_y を使う
    float c2 = m.z * m.z;
    if (c2 <= 0.0f) return 0.0f;
    float a2 = ax * ay;
    float d = m.x * m.x * (ay / ax) + m.y * m.y * (ax / ay) + c2 * a2;
    return a2 / (PI * d * d);
}
inline float ggx_lambda(float3 w, float ax, float ay) {
    float c2 = w.z * w.z;
    float s2 = sqr(ax * w.x) + sqr(ay * w.y);
    if (s2 <= 0.0f) return 0.0f;
    return 0.5f * (sqrt(1.0f + s2 / max(c2, 1e-20f)) - 1.0f);
}
inline float ggx_G1(float3 w, float ax, float ay) { return 1.0f / (1.0f + ggx_lambda(w, ax, ay)); }
inline float ggx_G(float3 wo, float3 wi, float ax, float ay) {
    return 1.0f / (1.0f + ggx_lambda(wo, ax, ay) + ggx_lambda(wi, ax, ay));
}

// 可視法線分布 D_v(wo, m)
inline float ggx_Dv(float3 wo, float3 m, float ax, float ay) {
    float c = abs(wo.z);
    if (c <= 0.0f) return 0.0f;
    return ggx_G1(wo, ax, ay) / c * ggx_D(m, ax, ay) * abs(dot(wo, m));
}

// 可視法線のサンプリング（球冠法, Dupuy & Benyoub 2023。異方性は楕円体を球に引き伸ばして戻す）
inline float3 ggx_sample_vndf(float3 wo, float ax, float ay, float2 u) {
    float3 w = wo.z < 0.0f ? -wo : wo;
    float3 wh = normalize(float3(ax * w.x, ay * w.y, w.z));
    float phi = 2.0f * PI * u.x;
    float z = (1.0f - u.y) * (1.0f + wh.z) - wh.z;
    float sin_t = sqrt(clamp(1.0f - z * z, 0.0f, 1.0f));
    float3 c = float3(sin_t * cos(phi), sin_t * sin(phi), z);
    float3 h = c + wh;
    return normalize(float3(ax * h.x, ay * h.y, max(h.z, 1e-6f)));
}
inline float3 ggx_sample_vndf(float3 wo, float a, float2 u) { return ggx_sample_vndf(wo, a, a, u); }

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

// Cycles の lookup_table_read / _2D / _3D（x が最も速く変わる並び、端は止める線形補間）
#define TAB_GGX_E 0
#define TAB_GGX_EAVG 1024
#define TAB_GGX_GEN_SCHLICK_IOR_S 1056
#define TAB_GGX_GEN_SCHLICK_S 33824
#define TAB_SHEEN_LTC 66592
#define TAB_THIN_FILM 69664
#define TAB_GGX_GLASS_E 72736
#define TAB_GGX_GLASS_EAVG 105504
#define TAB_GGX_GLASS_INV_E 106528
#define TAB_GGX_GLASS_INV_EAVG 139296
#define THIN_FILM_TABLE_SIZE 512
#define THINFILM_THICKNESS_CUTOFF 0.1f
inline float lut1(device const float* t, float x, int n) {
    x = saturate(x) * float(n - 1);
    int i = min(int(x), n - 1);
    int j = min(i + 1, n - 1);
    float f = x - float(i);
    return mix(t[i], t[j], f);
}
inline float lut2(device const float* t, float x, float y, int nx, int ny) {
    y = saturate(y) * float(ny - 1);
    int i = min(int(y), ny - 1);
    int j = min(i + 1, ny - 1);
    float f = y - float(i);
    return mix(lut1(t + nx * i, x, nx), lut1(t + nx * j, x, nx), f);
}
inline float lut3(device const float* t, float x, float y, float z, int nx, int ny, int nz) {
    z = saturate(z) * float(nz - 1);
    int i = min(int(z), nz - 1);
    int j = min(i + 1, nz - 1);
    float f = z - float(i);
    return mix(lut2(t + nx * ny * i, x, y, nx, ny), lut2(t + nx * ny * j, x, y, nx, ny), f);
}

inline float F0_from_ior(float ior) { return sqr((ior - 1.0f) / (ior + 1.0f)); }

// 多重散乱の補正（Cycles の microfacet_ggx_preserve_energy の energy_scale · darkening）。
// rough は表の粗さの添字 sqrt(sqrt(α_x α_y))、Fss は 1 回の散乱のフレネルの平均
inline float3 ggx_ms_factor(device const float* tab, float rough, float nov, float3 Fss) {
    float y = sqrt(max(nov, 0.0f));
    float E = lut2(tab + TAB_GGX_E, rough, y, 32, 32);
    float Eavg = lut1(tab + TAB_GGX_EAVG, rough, 32);
    float m = (1.0f - E) / max(E, 1e-6f);
    float3 Fms = Fss * Eavg / (1.0f - Fss * (1.0f - Eavg));
    return 1.0f + Fms * m;
}
inline float ggx_ms_missing(device const float* tab, float rough, float nov) {
    float E = lut2(tab + TAB_GGX_E, rough, sqrt(max(nov, 0.0f)), 32, 32);
    return (1.0f - E) / max(E, 1e-6f);
}

// --- F82 と導体のフレネル（Cycles の bsdf_util.h） ---
inline float3 fresnel_f82tint_B(float3 F0, float3 tint) {
    const float f = 6.0f / 7.0f;
    const float f5 = sqr(sqr(f)) * f;
    float3 Fs = mix(F0, float3(1.0f), f5);
    return Fs * (7.0f / (f5 * f)) * (1.0f - tint);
}
inline float fresnel_f82_B(float F0, float F82) {
    const float f = 6.0f / 7.0f;
    const float f5 = sqr(sqr(f)) * f;
    return (7.0f / (f5 * f)) * (mix(F0, 1.0f, f5) - F82);
}
inline float3 fresnel_f82_B(float3 F0, float3 F82) {
    const float f = 6.0f / 7.0f;
    const float f5 = sqr(sqr(f)) * f;
    return (7.0f / (f5 * f)) * (mix(F0, float3(1.0f), f5) - F82);
}
inline float3 fresnel_f82(float cosi, float3 F0, float3 B) {
    float s = saturate(1.0f - cosi);
    float s5 = sqr(sqr(s)) * s;
    return saturate(mix(F0, float3(1.0f), s5) - B * cosi * s5 * s);
}
inline float fresnel_f82(float cosi, float F0, float B) {
    float s = saturate(1.0f - cosi);
    float s5 = sqr(sqr(s)) * s;
    return clamp(mix(F0, 1.0f, s5) - B * cosi * s5 * s, 0.0f, 1.0f);
}
inline float3 fresnel_f82_Fss(float3 F0, float3 B) { return mix(F0, float3(1.0f), 1.0f / 21.0f) - B * (1.0f / 126.0f); }

struct cplx { float re, im; };
inline cplx cmul(cplx a, cplx b) { return cplx{a.re * b.re - a.im * b.im, a.re * b.im + a.im * b.re}; }

// 誘電体と導体の境界の反射率（s, p 偏光）と、求められれば反射の位相
inline void fresnel_conductor_polarized(float cosi, float eta1, float eta2, float k2, float F82,
                                        thread float& Rs, thread float& Rp,
                                        thread cplx* ps, thread cplx* pp) {
    float eta1_sq = sqr(eta1), eta2_sq = sqr(eta2), k2_sq = sqr(k2);
    float two_eta2_k2 = 2.0f * eta2 * k2;
    float t1 = eta2_sq - k2_sq - eta1_sq * (1.0f - sqr(cosi));
    float t2 = sqrt(sqr(t1) + sqr(two_eta2_k2));
    float u_sq = max(0.5f * (t2 + t1), 0.0f);
    float v_sq = max(0.5f * (t2 - t1), 0.0f);
    float u = sqrt(u_sq), v = sqrt(v_sq);
    if (F82 >= 0.0f) {
        float n = eta2 / eta1;
        float k_sq = sqr(k2 / eta1);
        float F0 = (sqr(n - 1.0f) + k_sq) / (sqr(n + 1.0f) + k_sq);
        Rs = fresnel_f82(cosi, F0, fresnel_f82_B(F0, F82));
        Rp = Rs;
    } else {
        float ds = sqr(eta1 * cosi + u) + v_sq;
        Rs = ds != 0.0f ? (sqr(eta1 * cosi - u) + v_sq) / ds : 0.0f;
        float t3 = (eta2_sq - k2_sq) * cosi;
        float t4 = two_eta2_k2 * cosi;
        float dp = sqr(t3 + eta1 * u) + sqr(t4 + eta1 * v);
        Rp = dp != 0.0f ? (sqr(t3 - eta1 * u) + sqr(t4 - eta1 * v)) / dp : 0.0f;
    }
    if (ps != nullptr && pp != nullptr) {
        float re_s = -u_sq - v_sq + sqr(eta1 * cosi);
        float im_s = -2.0f * eta1 * cosi * v;
        float mag_s = sqrt(sqr(re_s) + sqr(im_s));
        ps->re = mag_s == 0.0f ? 1.0f : re_s / mag_s;
        ps->im = mag_s == 0.0f ? 0.0f : im_s / mag_s;
        float re_p = sqr((eta2_sq + k2_sq) * cosi) - eta1_sq * (u_sq + v_sq);
        float im_p = 2.0f * eta1 * cosi * (two_eta2_k2 * u - (eta2_sq - k2_sq) * v);
        float mag_p = sqrt(sqr(re_p) + sqr(im_p));
        pp->re = mag_p == 0.0f ? 1.0f : re_p / mag_p;
        pp->im = mag_p == 0.0f ? 0.0f : im_p / mag_p;
    }
}
__attribute__((noinline)) float3 fresnel_conductor(float cosi, float3 n, float3 k) {
    float3 R;
    for (int i = 0; i < 3; i++) {
        float rs, rp;
        fresnel_conductor_polarized(cosi, 1.0f, n[i], k[i], -1.0f, rs, rp, nullptr, nullptr);
        R[i] = 0.5f * (rs + rp);
    }
    return R;
}
inline float3 fresnel_conductor_Fss(float3 n, float3 k) {
    float3 F0 = fresnel_conductor(1.0f, n, k);
    float3 F82 = fresnel_conductor(1.0f / 7.0f, n, k);
    return saturate(fresnel_f82_Fss(F0, fresnel_f82_B(F0, F82)));
}

// --- 薄膜の干渉（Belcour & Barla 2017。Cycles の fresnel_iridescence_channel） ---
// 誘電体の境界の反射率（s, p）。cos_t は法線に対する屈折光の余弦（負）、cos_phi は反射の位相の余弦
inline float2 fresnel_dielectric_polarized(float cos_i, float eta, thread float& cos_t, thread float2& cos_phi) {
    float e = sqr(eta) - (1.0f - sqr(cos_i));
    if (e <= 0.0f) { cos_phi = float2(1.0f); return float2(1.0f); }
    cos_i = abs(cos_i);
    cos_t = -sqrt(max(e, 0.0f)) / eta;
    float rs = (cos_i + eta * cos_t) / (cos_i - eta * cos_t);
    float rp = (cos_t + eta * cos_i) / (eta * cos_i - cos_t);
    cos_phi = float2(rs >= 0.0f ? 1.0f : -1.0f, rp >= 0.0f ? 1.0f : -1.0f);
    return float2(rs * rs, rp * rp);
}
inline float iridescence_airy(device const float* tab, int ch, float R12, float R23, float OPD, cplx phasor, float lam) {
    float T121 = 1.0f - R12;
    if (FC_SPEC && lam > 0.0f) {
        // スペクトル（段階 32）: 1 つの波長 λ（nm）の反射率。膜の中を往復する光を無限に足し切った Airy の式
        // |√R12 − T121 √R23 φ e^{iδ} / (1 − √(R12 R23) φ e^{iδ})|²（δ = 2π OPD / λ、φ は往復の反射の位相）。
        // 等色関数で平均した Cycles の級数（下）は、単色ではこれと同じ値に収束する
        float d = 2.0f * PI * OPD / lam;
        cplx t = cmul(phasor, cplx{cos(d), sin(d)});
        float r123 = sqrt(R12 * R23);
        float qr = 1.0f - r123 * t.re, qi = -r123 * t.im;
        float qq = qr * qr + qi * qi;
        float k = T121 * sqrt(R23) / max(qq, 1e-12f);
        // t / (1 − q) = t · conj(1 − q) / |1 − q|²
        float ar = sqrt(R12) - k * (t.re * qr + t.im * qi);
        float ai = -k * (t.im * qr - t.re * qi);
        return ar * ar + ai * ai;
    }
    float R123 = R12 * R23;
    float r123 = sqrt(R123);
    float Rs = sqr(T121) * R23 / (1.0f - R123);
    cplx acc = phasor;
    float R = Rs + R12;
    float Cm = Rs - T121;
    device const float* tf = tab + TAB_THIN_FILM;
    for (int m = 1; m < 4; m++) {
        Cm *= r123;
        float x = 2.0f * PI * (float(m) * OPD) / 60000.0f;
        float sre = lut1(tf + ch * THIN_FILM_TABLE_SIZE, x, THIN_FILM_TABLE_SIZE);
        float sim = lut1(tf + (ch + 3) * THIN_FILM_TABLE_SIZE, x, THIN_FILM_TABLE_SIZE);
        R += Cm * 2.0f * (acc.re * sre + acc.im * sim);
        acc = cmul(acc, phasor);
    }
    return R;
}
// 1 チャンネルの薄膜つきの反射率。conductive なら下地は導体（n, k。F82 >= 0 なら F82 モデル）
inline float fresnel_iridescence(device const float* tab, int ch, bool conductive, float thickness, float film_ior,
                                 float n, float k, float F82, float cos1, float lam, thread float2* rsp = nullptr) {
    if (rsp != nullptr) *rsp = float2(1.0f);
    if (thickness < 1.0f) film_ior = mix(1.0f, film_ior, smoothstep(0.0f, 1.0f, thickness));
    float cos2 = 0.0f;
    float2 ph12;
    float2 R12 = fresnel_dielectric_polarized(cos1, film_ior, cos2, ph12);
    if (R12.x == 1.0f && R12.y == 1.0f) return 1.0f;
    float R23s, R23p;
    cplx p23s, p23p;
    if (conductive) {
        fresnel_conductor_polarized(-cos2, film_ior, n, k, F82, R23s, R23p, &p23s, &p23p);
    } else {
        float cos3;
        float2 ph23;
        float2 R23 = fresnel_dielectric_polarized(-cos2, n / film_ior, cos3, ph23);
        if (R23.x == 1.0f && R23.y == 1.0f) return 1.0f;
        R23s = R23.x; R23p = R23.y;
        p23s = cplx{ph23.x, 0.0f}; p23p = cplx{ph23.y, 0.0f};
    }
    float OPD = -2.0f * film_ior * thickness * cos2;
    cplx phs = cplx{p23s.re * -ph12.x, p23s.im * -ph12.x};
    float Rs = iridescence_airy(tab, ch, R12.x, R23s, OPD, phs, lam);
    cplx php = cplx{p23p.re * -ph12.y, p23p.im * -ph12.y};
    float Rp = iridescence_airy(tab, ch, R12.y, R23p, OPD, php, lam);
    if (rsp != nullptr) *rsp = float2(Rs, Rp);
    return saturate(0.5f * (Rs + Rp));
}
// 導体の薄膜つきフレネル（g >= 0 なら F82 モデル）
__attribute__((noinline)) float3 fresnel_film_conductor(device const float* tab, float thickness, float film_ior,
                                                         float3 n, float3 k, float3 g, float cosi, float3 lam) {
    float3 F;
    for (int i = 0; i < 3; i++) F[i] = fresnel_iridescence(tab, i, true, thickness, film_ior, n[i], k[i], g[i], cosi, lam[i]);
    return F;
}
// 誘電体（スペキュラー層・ガラス）の薄膜つきフレネル。F0 の色（スペキュラーティント）で直す
__attribute__((noinline)) float3 fresnel_film_dielectric(device const float* tab, float thickness, float film_ior, float eta,
                                      float3 f0, float cosi, float3 lam) {
    float3 F;
    for (int i = 0; i < 3; i++) F[i] = fresnel_iridescence(tab, i, false, thickness, film_ior, eta, 0.0f, -1.0f, cosi, lam[i]);
    float F0r = F0_from_ior(eta);
    if (F0r > 1e-5f && any(F != 1.0f)) {
        for (int i = 0; i < 3; i++) {
            float s = saturate((F[i] - 1.0f) / (F0r - 1.0f));
            F[i] *= mix(1.0f, f0[i] / F0r, s);
        }
    }
    return F;
}

// ---------------------------------------------------------------------------
// BSDF（ローカル座標: z = シェーディング法線。不透明ローブは wo 側に向けた法線）
// ---------------------------------------------------------------------------
// 偏光（段階 121）。道はカメラの側からたどるので、運ぶのは「この先から来る光の偏りを、どれだけ重く数えるか」（ストークスベクトルに
// 掛ける重みの、強さの分を 1 とした残り 3 つ）。重みの強さの分は、いままでどおり thr が持つ。光源はどれも偏っていないとみなす
struct Pol {
    float3 q1, q2, q3;   // 0°/90° の直線, ±45° の直線, 円（それぞれ 3 つの成分）
};
inline Pol pol_zero() { return Pol{float3(0.0f), float3(0.0f), float3(0.0f)}; }
// 道の向き d に垂直な、偏りを測る軸（光は d の逆に進む。y = −d × x）
inline float3 pol_axis(float3 d) {
    float3 t, b;
    make_frame(d, t, b);
    return t;
}
// 光の進む向き k に垂直な軸 x で測った値を、軸 s で測った値に直す
inline void pol_rotate(thread float3& q1, thread float3& q2, float3 k, float3 x, float3 s) {
    float c = dot(s, x), n = dot(s, cross(k, x));
    float l = max(c * c + n * n, 1e-12f);
    float c2 = (c * c - n * n) / l, s2 = 2.0f * c * n / l;
    float3 a = q1 * c2 + q2 * s2;
    q2 = q2 * c2 - q1 * s2;
    q1 = a;
}
// 屈折率 n + ik（来る側に対する比）の面の反射のミュラー行列を、M00 で割ったもの:
// [[1, b, 0, 0], [b, 1, 0, 0], [0, 0, c, d], [0, 0, −d, c]]。軸は s（入射面に垂直）。全反射（n < 1）の位相のずれも入る。
// T は透過（k = 0 のとき）の b
inline float3 pol_refl(float ci, float n, float k, thread float& T) {
    float2 e2 = float2(n * n - k * k, 2.0f * n * k);
    float2 z = e2 - float2(1.0f - ci * ci, 0.0f);
    float m = length(z);
    float2 w = float2(sqrt(max(0.5f * (m + z.x), 0.0f)), sqrt(max(0.5f * (m - z.x), 0.0f)));   // 虚部は正（中で弱まる波）
    float2 a = e2 * ci;
    // rs = (ci − w) / (ci + w)、rp = (e2 ci − w) / (e2 ci + w)
    float2 sn = float2(ci - w.x, -w.y), sd = float2(ci + w.x, w.y), pn = a - w, pd = a + w;
    float ds = max(dot(sd, sd), 1e-20f), dp = max(dot(pd, pd), 1e-20f);
    float Rs = dot(sn, sn) / ds, Rp = dot(pn, pn) / dp;
    // 1 − R は引き算で求めない（屈折率が 1 に近いときに桁が落ちる）: Ts = 4 ci Re w / |ci + w|²、Tp = 4 ci Re(e2 w*) / |e2 ci + w|²
    float Ts = w.x / ds, Tp = dot(e2, w) / dp;
    T = Ts + Tp > 0.0f ? (Ts - Tp) / (Ts + Tp) : 0.0f;
    if (!(Rs + Rp > 1e-12f)) return float3(0.0f, -1.0f, 0.0f);
    float2 rs = float2(dot(sn, sd), sn.y * sd.x - sn.x * sd.y) / ds;
    float2 rp = float2(dot(pn, pd), pn.y * pd.x - pn.x * pd.y) / dp;
    float2 x = float2(dot(rs, rp), rs.y * rp.x - rs.x * rp.y);   // rs · conj(rp)
    return float3(Rs - Rp, 2.0f * x.x, 2.0f * x.y) / (Rs + Rp);
}
inline float pol_trans(float ci, float n) {
    float T;
    pol_refl(ci, n, 0.0f, T);
    return T;
}

enum Lobe { L_DIFFUSE = 0, L_SPEC = 1, L_METAL = 2, L_GLASS = 3, L_COAT = 4, L_SSS = 5, L_SHEEN = 6 };
#define NLOBE 7

// Surf.flags
#define SF_GLOSSY_ANISO 1u   // 異方性は Glossy / Glass の式（α_x = r(1−a), α_y = r/(1−a)）
#define SF_NO_MS 2u          // 多重散乱の補正なし（GGX）
#define SF_GLASS_TINT 4u     // ガラスは反射・屈折とも色を掛ける（Glass ノード。Principled は屈折に √色）
#define SF_METAL_SHIFT 4u    // bit4-5: 金属のフレネル（0 F82 ティント, 1 一定の色, 2 導体の n, k）
#define SF_REFR_ONLY 64u     // 屈折だけでフレネルなし（Refraction ノード。透過は 1、全反射なら 0）
// SF_NO_BUMP_CORR（128）・SF_TRANSLUCENT（256）・SF_DTRANS（512）は eval_material で使うので Surf の前で定義する

struct BsdfCtx {
    device const float* tab;
    float3 n;        // 不透明ローブ用（wo 側）
    float3 t, b;     // 異方性なら接線にそろえる
    float3 n_out;    // ガラス用（外側を向く法線）
    float3 tg, bg;
    float3 ng;       // 幾何法線（wo 側）
    // 拡散・シーンの法線。Cycles と同じく反射を直す前の法線のまま（直すのは光沢・ガラス・SSS・コートだけ）
    float3 nd;
    // Cycles の bump_shadowing_term: BSDF の法線がなめらかな法線 nsm（wo 側）と違うとき、nsm から見て裏の向きを
    // 捨て、拡散を GGX の遮蔽の項でなめらかに暗くする（bump_a2 < 0 ならなめらかにしない）。
    // bumped は光沢などの法線 n、bumped_d は拡散の法線 nd について
    float3 nsm;
    bool   bumped, bumped_d;
    float  bump_a2;
    float  w[NLOBE]; // ローブの重み（L_SSS はサブサーフェスの入口。方向は持たない）
    float  p[NLOBE]; // ローブの選択確率
    float  ax, ay;   // GGX α（異方性込み）
    float  rough;    // 表の粗さの添字 sqrt(sqrt(α_x α_y))
    float3 f0_spec;
    float3 spec_w;   // 誘電体スペキュラーの重み（多重散乱の補正込み）
    float  eta_spec; // スペキュラー層の IOR（Specular IOR Level を反映したもの）
    float  eta;      // ガラスの相対屈折率
    float  coat_f0;
    // 金属（F0・B・n・k は評価のたびに Surf から求める。BsdfCtx を小さく保つため）
    uint   metal_mode;
    float3 metal_w;  // 金属の重み（多重散乱の補正込み）
    // 薄膜
    float  film_t, film_ior;
    float3 lam;      // スペクトル（段階 32）: 3 つの成分の波長（nm。0 = RGB）
    // ガラスの重み（多重散乱の補正込み）
    float3 glass_w;
    // 拡散（Oren-Nayar。on_b = 0 ならランバート）
    float  on_a, on_b;
    float3 on_ms;
    // 唐紙（段階 38）: 雲母の重なり τ（0 = なし）, σ, 選ぶ確率, 下の面に掛ける T(wo) / (1 − ρ Ē), きらめき（升目の番号 xyz, w 薄片の数）
    float  mt, ms, mp;
    float3 mT;
    float4 mg;
    // シーン（LTC）
    float3 sheen_w;
    float  sheen_a, sheen_b;
    // Shadow Terminator の Shading Offset の周波数の倍率（1 以下なら何もしない。段階 29）
    float  term_f;
    // 拡散のローブのうち裏へ通す（拡散透過）側を選ぶ確率（0 = ふつうの拡散。段階 31）
    float  dt_p;
    // 和紙（段階 33）: 拡散透過のうち、wo から入ってまっすぐ抜ける割合（0 = なし）と、その広がりの κ
    float  wd, wk;
    // 偏光（段階 121）: 1 = 偏りも運ぶ。pol は wo の側の重み（軸は pol_axis(−wo)）
    bool   pol_on;
    Pol    pol;
};

// Cycles の shift_cos_in（Appleseed の影の境目の回避）: 光の向きの余弦 cos_in を周波数 f 倍にずらした値と元の比。
// 評価では cos_in が負なら掛けない（Cycles の bsdf_eval と同じ）。cos_in = 0 は Cycles では 0/0 になる所なので 0
inline float shift_cos_in(float cos_in, float f) {
    if (cos_in < 0.0f) return 1.0f;
    if (cos_in <= 0.0f) return 0.0f;
    cos_in = min(cos_in, 1.0f);
    float angle = acos(cos_in);
    return max(cos(angle * f), 0.0f) / cos_in;
}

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

// Cycles の make_orthonormals_tangent: b = normalize(N × T), t = b × N
inline bool frame_tangent(float3 n, float3 T, thread float3& t, thread float3& b) {
    float3 bb = cross(n, T);
    float l = length(bb);
    if (!(l > 1e-8f)) return false;
    b = bb / l;
    t = cross(b, n);
    return true;
}

// Oren-Nayar（Fujii の改良版）の G
inline float oren_nayar_G(float c) {
    if (c < 1e-6f) return (PI * 0.5f - 2.0f / 3.0f) - c;
    float s = sqrt(max(0.0f, 1.0f - c * c));
    float th = acos(clamp(c, -1.0f, 1.0f));
    return s * (th - 2.0f / 3.0f - s * c) + 2.0f / 3.0f * (s / c) * (1.0f - s * s * s);
}

// F82 ティントの B（エッジティントが白なら 0）
inline float3 metal_f82_B(Surf sf) {
    float3 tint = min(sf.spec_tint, float3(1.0f));
    return all(tint == 1.0f) ? float3(0.0f) : fresnel_f82tint_B(saturate(sf.base), tint);
}

// F82 の薄膜: F0 と F82 を Gulbrandsen の r, g とみなして n, k を推定し、導体の薄膜の式で求める
__attribute__((noinline)) float3 fresnel_film_f82(device const float* tab, float thickness, float film_ior,
                                                   float3 f0, float3 b, float cosi, float3 lam) {
    float3 F;
    for (int i = 0; i < 3; i++) {
        float r = min(f0[i], 0.999f);
        float g = fresnel_f82(1.0f / 7.0f, f0[i], b[i]);
        float sr = sqrt(r);
        float n = mix((1.0f + sr) / (1.0f - sr), (1.0f - r) / (1.0f + r), g);
        float k = sqrt(max((r * sqr(n + 1.0f) - sqr(n - 1.0f)) / (1.0f - r), 0.0f));
        F[i] = fresnel_iridescence(tab, i, true, thickness, film_ior, n, k, g, cosi, lam[i]);
    }
    return F;
}

// シーンの座標系（Cycles の make_orthonormals_safe_tangent(N, wi)）
inline void sheen_frame(float3 n, float3 wo, thread float3& t, thread float3& b) {
    float3 bb = cross(n, wo);
    float lb = dot(bb, bb);
    if (lb < 1e-12f) { make_frame(n, t, b); return; }
    b = bb / sqrt(lb);
    t = cross(b, n);
}

// 金属のフレネル（cosi は半ベクトルとの余弦）
inline float3 metal_fresnel(thread const BsdfCtx& c, Surf sf, float cosi) {
    if (c.metal_mode == 1u) return max(sf.base, 0.0f);
    bool film = c.film_t > THINFILM_THICKNESS_CUTOFF;
    if (c.metal_mode == 2u) {
        float3 n = max(sf.base, 0.0f), k = max(sf.spec_tint, 0.0f);
        return film ? fresnel_film_conductor(c.tab, c.film_t, c.film_ior, n, k, float3(-1.0f), cosi, c.lam) : fresnel_conductor(cosi, n, k);
    }
    float3 f0 = saturate(sf.base);
    float3 b = metal_f82_B(sf);
    return film ? fresnel_film_f82(c.tab, c.film_t, c.film_ior, f0, b, cosi, c.lam) : fresnel_f82(cosi, f0, b);
}

// 誘電体スペキュラー層のフレネル（一般化シュリック。exponent < 0 の特別な場合）
inline float3 spec_fresnel(thread const BsdfCtx& c, float cosi) {
    if (c.film_t > THINFILM_THICKNESS_CUTOFF)
        return fresnel_film_dielectric(c.tab, c.film_t, c.film_ior, c.eta_spec, c.f0_spec, cosi, c.lam);
    float F0r = F0_from_ior(c.eta_spec);
    float sr = saturate((fresnel_dielectric(cosi, c.eta_spec) - F0r) / max(1.0f - F0r, 1e-6f));
    return mix(c.f0_spec, float3(1.0f), sr);
}

// ガラスの反射・屈折の色（Principled: 反射はスペキュラーティントを F0 に、屈折は √ベースカラー。Glass: 両方に色）
inline float3 glass_tint_r(Surf sf) { return (sf.flags & SF_GLASS_TINT) != 0u ? float3(1.0f) : sf.spec_tint; }
inline float3 glass_tint_t(Surf sf) { return (sf.flags & SF_GLASS_TINT) != 0u ? max(sf.base, 0.0f) : sqrt(saturate(sf.base)); }

// ガラスの反射率（cosi は外向きの法線に対する符号つき余弦。負なら中から）
inline float3 glass_fresnel(thread const BsdfCtx& c, Surf sf, float cosi) {
    float eta = c.eta;
    float film = c.film_ior;
    if (cosi < 0.0f) { eta = 1.0f / eta; film /= c.eta; cosi = -cosi; }
    float3 f0 = F0_from_ior(c.eta) * glass_tint_r(sf);
    if (c.film_t > THINFILM_THICKNESS_CUTOFF) return fresnel_film_dielectric(c.tab, c.film_t, film, eta, f0, cosi, c.lam);
    float F0r = F0_from_ior(eta);
    float s = saturate((fresnel_dielectric(cosi, eta) - F0r) / max(1.0f - F0r, 1e-6f));
    return mix(f0, float3(1.0f), s);
}

// ガラスの反射と屈折の係数（色込み）。Refraction ノードは反射なし・透過 1（全反射なら 0）
inline void glass_coeff(thread const BsdfCtx& c, Surf sf, float cosi, thread float3& Rc, thread float3& Tc) {
    if ((sf.flags & SF_REFR_ONLY) != 0u) {
        Rc = 0.0f;
        Tc = fresnel_dielectric(cosi, c.eta) >= 1.0f ? float3(0.0f) : max(sf.base, 0.0f);
        return;
    }
    float3 F = glass_fresnel(c, sf, cosi);
    Rc = F;
    Tc = glass_tint_t(sf) * (1.0f - F);
    if ((sf.flags & SF_GLASS_TINT) != 0u) Rc *= sf.base;
}

// 和紙のまっすぐ抜ける成分（段階 33）: 進む向き mu のまわりの von Mises-Fisher 分布（立体角あたりの密度）。
// 1 − cosθ は |w − mu|² / 2 で求める（κ が大きく角度が小さいときに、1 − cosθ を引き算で求めると桁が落ちる）
inline float vmf_pdf(float k, float3 w, float3 mu) {
    float3 d = w - mu;
    // 1 − e^{−2κ}（κ が小さいときは級数。Metal に expm1 がない）
    float z = 2.0f * k;
    float den = z < 1e-3f ? z * (1.0f - 0.5f * z) : 1.0f - exp(-z);
    return k * (0.5f * INV_PI) * exp(-k * 0.5f * dot(d, d)) / den;
}
inline float3 vmf_sample(float3 mu, float k, float2 u) {
    // 1 − cosθ を逆関数法で（Jakob 2012 の式を 1 − cosθ について書いたもの）
    float t = min(-log(u.x + (1.0f - u.x) * exp(-2.0f * k)) / k, 2.0f);
    float st = sqrt(max(t * (2.0f - t), 0.0f)), ph = 2.0f * PI * u.y;
    float3 a, b;
    make_frame(mu, a, b);
    return normalize(a * (st * cos(ph)) + b * (st * sin(ph)) + mu * (1.0f - t));
}

// ---------------------------------------------------------------------------
// い草（段階 34）: 面を、横に並んだい草の莖（半径の等しい円柱が接して並ぶ層）として描く。
// 莖の軸 t（BsdfCtx の tg）、莖の並ぶ向き b（bg）、層の法線 n（n_out。ガラスの枠の場所で、い草では使わない）。
// 向き v の、断面（t に垂直な面）の中での角度を ψ = atan2(v·b, v·n) とし、莖の円周の点を層の法線からの角度 φ で表す
// （その点の法線 N(φ) = cosφ n + sinφ b、N·v = |v'| cos(φ − ψ)、|v'| は v の断面への射影の長さ）。
// 向き ψ から見える（照らされる）のは、どの莖でも φ ∈ igusa_arc(ψ): 莖の輪郭から、隣の莖に隠れる所までで、
// 射影の幅は莖の間隔 2r の cosψ 倍（層の下は見えない）。面の BSDF は、見えて照らされる弧の上で、莖の表面の BSDF
// （Principled の拡散と誘電体のスペキュラー）を射影の幅で平均したもの（1 回目の反射。莖の間の 2 回目からは igusa_eval で
// 歩いて足す）:
//   f·cos = 1 / (2 wo·n) ∫ [ ρ/π w_d(N·wo) (N·wi)(N·wo) + w_s(N·wo) F(h·wo) D(N·h) G(N·wo, N·wi) / 4 ] dφ
// ---------------------------------------------------------------------------
inline float2 igusa_arc(float psi) {
    float e = asin(clamp(2.0f * cos(psi) - 1.0f, -1.0f, 1.0f));
    return psi >= 0.0f ? float2(psi - 0.5f * PI, psi + e) : float2(psi - e, psi + 0.5f * PI);
}

// 莖の表面の、Principled の誘電体スペキュラー層（bsdf_setup の has_spec のところと同じ式）。N·wo ごとに求め直す:
// ws はスペキュラーの重み（多重散乱の補正込み）、wdf は拡散に掛ける重み（スペキュラー層のアルベドの残り）
inline void igusa_layer(thread const BsdfCtx& c, Surf sf, float nov, thread float3& ws, thread float& wdf) {
    ws = 0.0f; wdf = 1.0f;
    float eta_s = c.eta_spec;
    if (eta_s == 1.0f) return;
    nov = max(nov, 1e-4f);
    float m = 0.0f;
    float3 spec_ms = 1.0f;
    if ((sf.flags & SF_NO_MS) == 0u) {
        float3 Fss = mix(c.f0_spec, float3(1.0f),
                         saturate(((eta_s < 1.0f ? 0.997118f + eta_s * (0.1014f - eta_s * (0.965241f + eta_s * 0.130607f))
                                                 : (eta_s - 1.0f) / (4.08567f + 1.00071f * eta_s)) - F0_from_ior(eta_s))
                                  / max(1.0f - F0_from_ior(eta_s), 1e-6f)));
        m = ggx_ms_missing(c.tab, c.rough, nov);
        spec_ms = ggx_ms_factor(c.tab, c.rough, nov, Fss);
    }
    float z = sqrt(abs((eta_s - 1.0f) / (eta_s + 1.0f)));
    float s = lut3(c.tab + TAB_GGX_GEN_SCHLICK_IOR_S, c.rough, sqrt(nov), z, 32, 32, 32);
    float3 alb = mix(c.f0_spec, float3(1.0f), s);
    ws = spec_ms;
    wdf = max(1.0f - luminance(spec_ms / (1.0f + m) * max3(alb)), 0.0f);
}

// ---------------------------------------------------------------------------
// 唐紙の雲母（段階 38）: 傾きがガウス分布の薄い板が、でたらめな高さに重なった層。板は割合 F で反射し、残りはそのまま抜ける。
// 1 回の反射（傾きの σ のまま）と 3 回以上の反射（傾きが足し合わさって √3 σ）を分けて足し、残り 1 − E が下の面へ届く
// （式と表は karakami.rs）
// ---------------------------------------------------------------------------
#define TAB_KARA_E 140320                         // 反射の和: √cosθ 32 × τ 16 × σ 16
#define TAB_KARA_EAVG (TAB_KARA_E + 8192)         // 余弦の平均: τ 16 × σ 16
#define TAB_KARA_KIRI (TAB_KARA_EAVG + 256)       // 桐紋: 縁までの符号つきの距離 512 × 512（上の行が +y）
#define MICA_SLOPE 0.025f                         // 薄片 1 枚の反射の広がり（傾きの升目の幅。1.4°）
inline float mica_tc(float t) { return min(t / (t + 4.0f) * 1.25f, 1.0f); }
inline float mica_sc(float s) { return saturate(log(s * 50.0f) * 0.31066747f); }
inline float mica_E(device const float* tab, float mu, float t, float s) {
    return lut3(tab + TAB_KARA_E, sqrt(saturate(mu)), mica_tc(t), mica_sc(s), 32, 16, 16);
}
inline float mica_Eavg(device const float* tab, float t, float s) { return lut2(tab + TAB_KARA_EAVG, mica_tc(t), mica_sc(s), 16, 16); }
// 薄い板の反射率（表と裏で行き来した光も足す。屈折率 1.58。厚さがばらばらなので干渉は平均する）
inline float mica_slab(float c) {
    c = clamp(c, 1e-4f, 1.0f);
    const float n = 1.58f;
    float ct = sqrt(1.0f - (1.0f - c * c) / (n * n));
    float rs = sqr((c - n * ct) / (c + n * ct)), rp = sqr((n * c - ct) / (n * c + ct));
    return rs / (1.0f + rs) + rp / (1.0f + rp);
}
inline float mica_area(float mu, float s) {
    float a = mu / (1.41421356f * s * sqrt(max(1.0f - mu * mu, 1e-12f)));
    return a >= 1.6f ? 1.0f : 1.0f + 2.0f * (1.0f - 1.259f * a + 0.396f * a * a) / (3.535f * a + 2.181f * a * a);
}
// 平均 n のポアソン分布の数 / n（乱数はハッシュから。n が大きければ正規分布で近似）
inline float mica_count(uint h, float n) {
    float u = float(h >> 8) * (1.0f / 16777216.0f);
    if (n > 16.0f) {
        float v = (float(hash_u(h ^ 0x5bd1e995u) >> 8) + 0.5f) * (1.0f / 16777216.0f);
        return max(1.0f + sqrt(-2.0f * log(max(u, 1e-7f)) / n) * cos(2.0f * PI * v), 0.0f);
    }
    if (n < 1e-6f) return 1.0f;
    float p = exp(-n), acc = p;
    int k = 0;
    while (u >= acc && k < 60) { k++; p *= n / float(k); acc += p; }
    return float(k) / n;
}
// f·cosθi（wo・wi は層の座標）と、半ベクトルを傾きの分布から選ぶときの pdf
inline float mica_eval(thread const BsdfCtx& c, float3 wo, float3 wi, thread float& pdf) {
    pdf = 0.0f;
    if (wo.z <= 1e-4f || wi.z <= 1e-6f) return 0.0f;
    float3 h = normalize(wo + wi);
    float co = max(dot(h, wo), 1e-6f), hz2 = h.z * h.z;
    float a = 0.5f * (mica_area(wo.z, c.ms) + mica_area(wi.z, c.ms));
    float x = c.mt * a * mica_slab(co);
    float k1 = x < 1e-3f ? x - x * x : 0.5f * (1.0f - exp(-2.0f * x));
    float k3 = max(x / (1.0f + x) - k1, 0.0f);
    float s2 = c.ms * c.ms, t2 = (1.0f - hz2) / hz2;
    float p1 = exp(-0.5f * t2 / s2) / (2.0f * PI * s2), p3 = exp(-t2 / (6.0f * s2)) / (6.0f * PI * s2);   // 傾きの密度
    float hz4 = hz2 * hz2;
    const float W3 = 0.15f;   // 広い方の山を選ぶ割合
    pdf = (p1 * (1.0f - W3) + p3 * W3) / (4.0f * co * hz2 * h.z);
    // 薄片 1 枚ずつのきらめき: この場所の升目に、この傾きの薄片が何枚あるかを数える（平均は 1）
    if (c.mg.w > 0.0f) {
        uint hs = hash_u(uint(int(c.mg.x)) * 0x8da6b343u ^ uint(int(c.mg.y)) * 0xd8163841u ^ uint(int(c.mg.z)) * 0xcb1ab31fu);
        // 傾きの升目の切れ目は場所ごとにずらす（どこも同じだと、向きが切れ目に掛かった所で一斉に均されてしまう）
        float2 off = float2(hs & 0xffffu, hs >> 16) * (1.0f / 65536.0f);
        float2 sl = floor(h.xy / (h.z * MICA_SLOPE) + off);
        float2 sc = (sl + 0.5f - off) * MICA_SLOPE;
        float n = c.mg.w * c.mt * exp(-0.5f * dot(sc, sc) / s2) / (2.0f * PI * s2) * (MICA_SLOPE * MICA_SLOPE);
        hs = hash_u(hs ^ uint(int(sl.x)) * 0x9e3779b9u ^ uint(int(sl.y)) * 0x7f4a7c15u);
        k1 *= mica_count(hs, n);
    }
    return (p1 * k1 + p3 * k3) / (hz4 * 4.0f * wo.z * a);
}
inline float3 mica_sample(thread const BsdfCtx& c, float3 wo, float2 u, float ul) {
    float r = sqrt(-2.0f * log(max(1.0f - u.x, 1e-12f))) * c.ms * (ul < 0.15f ? 1.73205081f : 1.0f);
    float ph = 2.0f * PI * u.y;
    float3 h = normalize(float3(-r * cos(ph), -r * sin(ph), 1.0f));
    return reflect(-wo, h);
}

// ---------------------------------------------------------------------------
// 繊維の反射（段階 40）: 磨いた木の面の下で、繊維（並んだ細い管）が光を円錐の上に返す。Marschner ほか 2005 の木の BSDF の繊維の項
// （面の境目で曲がったあとの向き v'、繊維の向き u、ψ = asin(v'·u)）:
//   f' = k c / 2 · g(β, ψi + ψo) / cos²((ψi − ψo) / 2)     g は標準偏差 β の正規分布
// k / 2 は、繊維が面に沿っているとき、板の中での反射の和がちょうど k c になる係数。面の外では、境目の透過 T と広がり 1 / n² が掛かる:
//   f = T(θi) T(θo) / n² · f'
// 円錐のうち全反射で出られない分は、拡散に混ざるとみなす（拡散から引くのは、出られる分の上限 0.65 k だけ）
// ---------------------------------------------------------------------------
#define ITA_OUT 0.65f
inline float3 ita_in(thread const BsdfCtx& c, float3 w, float cw, thread float& ct) {
    ct = sqrt(max(1.0f - (1.0f - cw * cw) / (c.ms * c.ms), 0.0f));
    return (w - c.n * cw) / c.ms + c.n * ct;
}
// ψi を決めたときに、外へ出られる方位（繊維のまわりの、法線の側からの角度 φ）の範囲の sin
inline float ita_smax(thread const BsdfCtx& c, float spi, float cpi, float st, float ct) {
    float q = clamp((sqrt(max(1.0f - 1.0f / (c.ms * c.ms), 0.0f)) - spi * st) / max(cpi * ct, 1e-6f), 0.0f, 1.0f);
    return sqrt(1.0f - q * q);
}
inline float3 ita_eval(thread const BsdfCtx& c, float3 wo, float3 wi, thread float& pdf) {
    pdf = 0.0f;
    float co = dot(c.n, wo), ci = dot(c.n, wi);
    if (co <= 1e-5f || ci <= 1e-6f) return 0.0f;
    float to, ti;
    float3 vo = ita_in(c, wo, co, to), vi = ita_in(c, wi, ci, ti);
    float so = clamp(dot(vo, c.mg.xyz), -1.0f, 1.0f), si = clamp(dot(vi, c.mg.xyz), -1.0f, 1.0f);
    float po = asin(so), pi = asin(si), x = (po + pi) / c.mg.w;
    if (abs(x) > 6.0f) return 0.0f;
    float g = exp(-0.5f * x * x) * 0.39894228f / c.mg.w;
    float cd = cos(0.5f * (pi - po)), cpi = sqrt(max(1.0f - si * si, 1e-8f));
    float T = (1.0f - fresnel_dielectric(co, c.ms)) * (1.0f - fresnel_dielectric(ci, c.ms));
    float n2 = c.ms * c.ms;
    float st = dot(c.n, c.mg.xyz), ct = sqrt(max(1.0f - st * st, 1e-8f));
    float sm = ita_smax(c, si, cpi, st, ct), cph = (ti - si * st) / (cpi * ct);
    if (sm > 1e-4f && cph > 0.0f) pdf = g * cph / (2.0f * sm * cpi) * ci / (n2 * max(ti, 1e-6f));
    return c.mT * (0.5f * g / (cd * cd) * T / n2 * ci);
}
inline bool ita_sample(thread const BsdfCtx& c, float3 wo, float2 u, float ul, thread float3& wi) {
    float co = dot(c.n, wo), to;
    if (co <= 1e-5f) return false;
    float3 vo = ita_in(c, wo, co, to), f = c.mg.xyz;
    float pi = c.mg.w * sqrt(-2.0f * log(max(1.0f - u.x, 1e-12f))) * cos(2.0f * PI * u.y) - asin(clamp(dot(vo, f), -1.0f, 1.0f));
    if (abs(pi) >= 1.5706f) return false;
    float si = sin(pi), cpi = cos(pi), st = dot(c.n, f), ct = sqrt(max(1.0f - st * st, 1e-8f));
    float s = (2.0f * ul - 1.0f) * ita_smax(c, si, cpi, st, ct);
    float3 a = (c.n - f * st) / ct, b = cross(f, a);
    float3 vi = f * si + (a * sqrt(max(1.0f - s * s, 0.0f)) + b * s) * cpi;
    float ti = dot(vi, c.n), s2 = c.ms * c.ms * (1.0f - ti * ti);
    if (ti <= 0.0f || s2 >= 1.0f) return false;
    wi = normalize((vi - c.n * ti) * c.ms + c.n * sqrt(1.0f - s2));
    return true;
}

// ---------------------------------------------------------------------------
// 油滴と曜変の斑点（段階 51）: 釉の面に浮いた酸化鉄の結晶の薄い膜と、その面の細かいシワ。
// 膜の反射と透過は、吸収のある 1 枚の膜の式（s 偏光と p 偏光の平均）。シワは、間隔のそろった（向きはばらばらの）波とみなし、
// 高さが正規分布のときのスカラー回折の式で、鏡の反射 e^{−g} と、n 次の輪 e^{−g} gⁿ/n! に分ける。
//   g = (2π σ (cosθo + cosθi) / λ)²、  f = R · e^{−g} gⁿ/n! · Pn(Δ/λ) / λ²（Δ は wo + wi の面に沿った成分）
// P1 は半径 1/間隔 の輪（幅 FE_RING）、2 次から上は、そのたたみ込みを正規分布で近似する
// ---------------------------------------------------------------------------
#define FE_RING 0.14f
// 赤鉄鉱（常光線）の n・k、380〜730 nm を 10 nm おき（Querry 1985、refractiveindex.info から）
constant float2 FE_NK[36] = {
    float2(2.545f, 1.258f), float2(2.645f, 1.291f), float2(2.756f, 1.294f), float2(2.863f, 1.271f), float2(2.962f, 1.231f), float2(3.052f, 1.173f),
    float2(3.126f, 1.101f), float2(3.181f, 1.020f), float2(3.217f, 0.943f), float2(3.242f, 0.874f), float2(3.264f, 0.809f), float2(3.280f, 0.741f),
    float2(3.282f, 0.675f), float2(3.272f, 0.622f), float2(3.262f, 0.587f), float2(3.266f, 0.564f), float2(3.286f, 0.538f), float2(3.318f, 0.498f),
    float2(3.348f, 0.437f), float2(3.361f, 0.357f), float2(3.348f, 0.274f), float2(3.312f, 0.202f), float2(3.265f, 0.149f), float2(3.218f, 0.114f),
    float2(3.175f, 0.089f), float2(3.135f, 0.073f), float2(3.102f, 0.065f), float2(3.074f, 0.057f), float2(3.051f, 0.051f), float2(3.029f, 0.043f),
    float2(3.008f, 0.038f), float2(2.990f, 0.034f), float2(2.972f, 0.031f), float2(2.956f, 0.028f), float2(2.942f, 0.026f), float2(2.929f, 0.024f)};
inline float2 cx_mul(float2 a, float2 b) { return float2(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x); }
inline float2 cx_div(float2 a, float2 b) { return float2(a.x * b.x + a.y * b.y, a.y * b.x - a.x * b.y) / dot(b, b); }
inline float2 cx_sqrt(float2 a) {
    float r = length(a), x = sqrt(max(0.5f * (r + a.x), 0.0f));
    return float2(x, a.y / max(2.0f * x, 1e-9f));
}
// 厚さ t（nm）の膜の反射率。T には釉の中へ抜ける割合
inline float fe_film1(float t, float lam, float co, thread float& T) {
    float x = clamp((lam - 380.0f) * 0.1f, 0.0f, 35.0f);
    uint j = min(uint(x), 34u);
    float2 N = mix(FE_NK[j], FE_NK[j + 1u], x - float(j));
    co = clamp(co, 1e-3f, 1.0f);
    const float ng = 1.5f;
    float s2 = 1.0f - co * co, c2 = sqrt(1.0f - s2 / (ng * ng));
    float2 one = float2(1.0f, 0.0f), c1 = cx_sqrt(one - s2 * cx_div(one, cx_mul(N, N))), Nc = cx_mul(N, c1);
    float2 b = (2.0f * PI * t / lam) * Nc;
    float2 e1 = exp(-b.y) * float2(cos(b.x), sin(b.x)), e2 = cx_mul(e1, e1);
    float R = 0.0f;
    T = 0.0f;
    for (uint p = 0u; p < 2u; p++) {
        // 入る側 a・膜 m・釉 g の、偏光ごとのアドミタンス（s: n cosθ、p: n / cosθ）
        float ya = p == 0u ? co : 1.0f / co, yg = p == 0u ? ng * c2 : ng / c2;
        float2 ym = p == 0u ? Nc : cx_div(N, c1), A = float2(ya, 0.0f), G = float2(yg, 0.0f);
        float2 r1 = cx_div(A - ym, A + ym), r2 = cx_div(ym - G, ym + G), den = one + cx_mul(cx_mul(r1, r2), e2);
        float2 r = cx_div(r1 + cx_mul(r2, e2), den), u = cx_div(cx_mul(cx_mul(2.0f * A, cx_div(2.0f * ym, cx_mul(A + ym, ym + G))), e1), den);
        R += 0.5f * dot(r, r);
        T += 0.5f * yg / ya * dot(u, u);
    }
    return R;
}
// 波長の組（RGB で描くときは代わりの 3 つ）
inline float3 fe_lam(thread const BsdfCtx& c) { return FC_SPEC && c.lam.x > 0.0f ? c.lam : float3(612.0f, 549.0f, 465.0f); }
inline float3 fe_film(float t, float3 lam, float co, thread float3& T) {
    float3 R;
    for (uint i = 0u; i < 3u; i++) { float a; R[i] = fe_film1(t, lam[i], co, a); T[i] = a; }
    return R;
}
// シワの粗さ g（c.wk = σ nm）
inline float3 fe_g(thread const BsdfCtx& c, float3 lam, float co, float ci) { float3 p = 2.0f * PI * c.wk * (co + ci) / lam; return p * p; }
// 輪の次数 n の密度（x は空間周波数 × 間隔。面積 (1/間隔)² あたり）
inline float fe_order(uint n, float x) {
    if (n == 1u) return exp(-0.5f * sqr((x - 1.0f) / FE_RING)) / (2.0f * PI * 2.5066283f * FE_RING);
    return exp(-x * x / float(n)) / (PI * float(n));
}
// シワの回折（c.ms = 間隔 nm）: f·cosθi と pdf
inline float3 fe_ring(thread const BsdfCtx& c, float3 wo_w, float3 wi_w, thread float& pdf) {
    pdf = 0.0f;
    float co = dot(c.n, wo_w), ci = dot(c.n, wi_w);
    if (co <= 1e-4f || ci <= 1e-5f) return 0.0f;
    float3 s = wo_w + wi_w, lam = fe_lam(c), T;
    float3 x = length(s - c.n * dot(s, c.n)) * c.ms / lam, g = fe_g(c, lam, co, ci), go = fe_g(c, lam, co, co);
    float3 R = fe_film(c.wd, lam, dot(normalize(s), wo_w), T), f;
    for (uint i = 0u; i < 3u; i++) {
        float p1 = fe_order(1u, x[i]), p2 = fe_order(2u, x[i]), p3 = fe_order(3u, x[i]), k = sqr(c.ms / lam[i]) * ci;
        f[i] = R[i] * exp(-g[i]) * g[i] * (p1 + g[i] * (0.5f * p2 + g[i] * p3 / 6.0f)) * k;
        float a = 0.5f * go[i], b = go[i] * go[i] / 6.0f;
        pdf += (p1 + a * p2 + b * p3) / (1.0f + a + b) * k / 3.0f;
    }
    return f;
}
inline bool fe_sample(thread const BsdfCtx& c, float3 wo_w, float2 u, float ul, thread float3& wi_w) {
    float co = dot(c.n, wo_w);
    if (co <= 1e-4f) return false;
    float3 lam = fe_lam(c);
    float v = min(ul * 3.0f, 2.9999998f);
    uint i = uint(v);
    v -= float(i);
    float go = fe_g(c, lam, co, co)[i], a = 0.5f * go, b = go * go / 6.0f, w = v * (1.0f + a + b), x;
    if (w < 1.0f) x = abs(1.0f + FE_RING * sqrt(-2.0f * log(max(1.0f - u.x, 1e-12f))) * cos(2.0f * PI * w));     // ボックス・ミュラー
    else x = sqrt(-(w < 1.0f + a ? 2.0f : 3.0f) * log(max(1.0f - u.x, 1e-12f)));
    float ph = 2.0f * PI * u.y;
    float3 t, bb;
    make_frame(c.n, t, bb);
    float3 d = (t * cos(ph) + bb * sin(ph)) * (x * lam[i] / c.ms) - (wo_w - c.n * co);
    float z2 = 1.0f - dot(d, d);
    if (z2 <= 1e-9f) return false;      // 面に沿う向きより外の次数は、出ていかない
    wi_w = normalize(d + c.n * sqrt(z2));
    return true;
}

// ---------------------------------------------------------------------------
// 螺鈿の貝（段階 45）: 研いで平らにした面（漆と同じ艶）の下で、うねった真珠層が光を返す。層の反射率 R は、多層膜の式を厚さの
// ばらつきで平均した表（raden.rs）。面の境目で曲がった向き v'、層の法線 m のまわりの GGX で
//   f cosθi = T(θo) T(θi) · R(v'·h') D(h') G(v') / (4 v'o·m) · cosθi / (n² cosθ'i)
// 層を抜けた光 1 − R は、貝の地と下の漆で散って（base の拡散）、もう一度層を抜けて出る
// ---------------------------------------------------------------------------
#define TAB_RADEN (TAB_KARA_KIRI + 262144)        // m 1024 × 余弦 8 × σ 16
#define TAB_RADEN_RGB (TAB_RADEN + 131072)        // P 128 × 余弦 8 × σ 16 × RGB
// 層の反射率（cv は膜の中の余弦）。スペクトルなら 3 つの波長、でなければ RGB
inline float3 raden_R(thread const BsdfCtx& c, float cv) {
    cv = clamp(cv, 0.0f, 1.0f);
    float3 R;
    float y = (cv - 0.7f) / 0.3f;
    if (FC_SPEC && c.lam.x > 0.0f) {
        float ca = sqrt(1.0f - (1.0f - cv * cv) * (1.53f / 1.67f) * (1.53f / 1.67f));
        float opt = 2.0f * c.wd * (1.67f * 0.93f * ca + 1.53f * 0.07f * cv);      // 1 周期を往復する光路長（nm）
        for (uint i = 0; i < 3u; i++) R[i] = lut3(c.tab + TAB_RADEN, opt / (c.lam[i] * 6.0f), y, c.wk, 1024, 8, 16);
    } else {
        float x = (c.wd - 150.0f) / 500.0f;
        for (uint i = 0; i < 3u; i++) R[i] = lut3(c.tab + TAB_RADEN_RGB + i * 16384u, x, y, c.wk, 128, 8, 16);
    }
    return R;
}
// 面の下のなめらかでない層の反射のうち、反射率 R を除いた分（c.mg = 層の法線, α。c.ms = 面の屈折率）。hov は層での入射角の余弦、
// to・ti は面の下での wo・wi の余弦
inline float raden_lobe(thread const BsdfCtx& c, float3 wo, float3 wi, thread float& pdf, thread float& hov, thread float& to, thread float& ti) {
    pdf = 0.0f; hov = 0.0f; to = 1.0f; ti = 1.0f;
    float co = dot(c.n, wo), ci = dot(c.n, wi);
    if (co <= 1e-5f || ci <= 1e-6f) return 0.0f;
    float3 vo = ita_in(c, wo, co, to), vi = ita_in(c, wi, ci, ti), t, b;
    make_frame(c.mg.xyz, t, b);
    vo = to_local(vo, t, b, c.mg.xyz); vi = to_local(vi, t, b, c.mg.xyz);
    if (vo.z <= 1e-4f || vi.z <= 1e-4f) return 0.0f;
    float3 h = normalize(vo + vi);
    hov = max(dot(h, vo), 1e-6f);
    float a = c.mg.w, n2 = c.ms * c.ms;
    float jac = ci / (n2 * max(ti, 1e-6f));
    float T = (1.0f - fresnel_dielectric(co, c.ms)) * (1.0f - fresnel_dielectric(ci, c.ms));
    pdf = ggx_Dv(vo, h, a, a) / (4.0f * hov) * jac;
    return T * ggx_D(h, a, a) * ggx_G(vo, vi, a, a) / (4.0f * vo.z) * jac;
}
inline float3 raden_eval(thread const BsdfCtx& c, float3 wo, float3 wi, thread float& pdf) {
    float hov, to, ti;
    float l = raden_lobe(c, wo, wi, pdf, hov, to, ti);
    return l > 0.0f ? raden_R(c, hov) * l : float3(0.0f);
}
inline bool raden_sample(thread const BsdfCtx& c, float3 wo, float2 u, thread float3& wi) {
    float co = dot(c.n, wo), to;
    if (co <= 1e-5f) return false;
    float3 t, b, m = c.mg.xyz;
    make_frame(m, t, b);
    float3 vo = to_local(ita_in(c, wo, co, to), t, b, m);
    if (vo.z <= 1e-4f) return false;
    float3 vi = to_world(reflect(-vo, ggx_sample_vndf(vo, c.mg.w, u)), t, b, m);
    float ti = dot(vi, c.n), s2 = c.ms * c.ms * (1.0f - ti * ti);
    if (ti <= 0.0f || s2 >= 1.0f) return false;       // 面の裏で全反射する（外へ出ない）
    wi = normalize((vi - c.n * ti) * c.ms + c.n * sqrt(1.0f - s2));
    return true;
}

// ---------------------------------------------------------------------------
// 透き漆と蒔絵（段階 46）。透き漆の吸収係数は、漆の塗膜の分光透過率の図（Polymers 2025, 17, 1481 の Figure 2, KL0）から
//   α(λ) = 0.0203 e^{−(λ − 560) / 64}（1/µm。濡れた厚さ 50 µm が、乾いて 35 µm になるとみなす）
// 下地の拡散は、なめらかな面の下の吸う層を通して見る（ρ は漆の中での反射率、θ' は漆の中の角度）:
//   f = T(θo) T(θi) / (n² π) · ρ / (1 − ρ q(αd)) · e^{−αd / cosθ'o} e^{−αd / cosθ'i}
// q は下地から出た拡散光が、面の裏で返ってもう一度下地に届く割合（2 ∫ F(μ) e^{−2αd/μ} μ dμ）。
// 沈んだ粉は、螺鈿の層と同じ形（面の下の GGX）に、漆の中での金属のフレネルと、深さの分の吸収を掛ける
// ---------------------------------------------------------------------------
// RGB で描くとき: 道のり x µm の透過率（D65 の下の RGB。x = 1200 (i / 32)²）と、漆の中での金属の F0
constant float3 URU_RGB[33] = {float3(1.0000f, 1.0000f, 1.0000f),
    float3(0.9965f, 0.9726f, 0.8655f),
    float3(0.9890f, 0.8900f, 0.5617f),
    float3(0.9784f, 0.7599f, 0.2700f),
    float3(0.9558f, 0.6045f, 0.0854f),
    float3(0.9109f, 0.4507f, 0.0002f),
    float3(0.8414f, 0.3175f, 0.0000f),
    float3(0.7528f, 0.2126f, 0.0000f),
    float3(0.6544f, 0.1355f, 0.0000f),
    float3(0.5547f, 0.0820f, 0.0000f),
    float3(0.4604f, 0.0465f, 0.0000f),
    float3(0.3753f, 0.0239f, 0.0000f),
    float3(0.3015f, 0.0102f, 0.0000f),
    float3(0.2393f, 0.0023f, 0.0000f),
    float3(0.1880f, 0.0000f, 0.0000f),
    float3(0.1464f, 0.0000f, 0.0000f),
    float3(0.1132f, 0.0000f, 0.0000f),
    float3(0.0870f, 0.0000f, 0.0000f),
    float3(0.0666f, 0.0000f, 0.0000f),
    float3(0.0508f, 0.0000f, 0.0000f),
    float3(0.0386f, 0.0000f, 0.0000f),
    float3(0.0293f, 0.0000f, 0.0000f),
    float3(0.0222f, 0.0000f, 0.0000f),
    float3(0.0168f, 0.0000f, 0.0000f),
    float3(0.0127f, 0.0000f, 0.0000f),
    float3(0.0096f, 0.0000f, 0.0000f),
    float3(0.0073f, 0.0000f, 0.0000f),
    float3(0.0055f, 0.0000f, 0.0000f),
    float3(0.0042f, 0.0000f, 0.0000f),
    float3(0.0032f, 0.0000f, 0.0000f),
    float3(0.0024f, 0.0000f, 0.0000f),
    float3(0.0018f, 0.0000f, 0.0000f),
    float3(0.0014f, 0.0000f, 0.0000f)};
constant float3 URU_F0[3] = {float3(1.0f, 0.6706f, 0.2558f), float3(0.9847f, 0.9777f, 0.9712f), float3(0.9031f, 0.5270f, 0.4149f)};
inline float3 uru_rgb(float x) {
    float g = min(32.0f * sqrt(max(x, 0.0f) / 1200.0f), 31.999f);
    uint i = uint(g);
    return mix(URU_RGB[i], URU_RGB[i + 1u], g - float(i));
}
// 漆の中を x µm 進むときの透過率（a は吸収係数。RGB なら使わない）
inline float3 uru_tr(float3 a, bool spec, float x) { return spec ? exp(-a * x) : uru_rgb(x); }
inline float3 uru_T(thread const BsdfCtx& c, float x) { return uru_tr(c.glass_w, FC_SPEC && c.lam.x > 0.0f, x); }
// 拡散光のフレネル反射率の平均（外から。3 次の当てはめ、n = 1.2〜1.9 で誤差 1.5e-4）
inline float uru_Re(float n) { return ((0.0238922f * n - 0.1366227f) * n + 0.3957424f) * n - 0.2750148f; }
// 下地の拡散が漆の層の中で往復する分: base（層の厚さが 0 のときに見える色）→ ρ / (1 − ρ q)
inline float3 uru_under(float3 base, float n, float3 a, bool spec, float x) {
    float uc = max(1.0f - 1.0f / (n * n), 0.0f), q0 = max(1.0f - (1.0f - uru_Re(n)) / (n * n), uc);
    float3 rho = saturate(base);
    rho = rho / (1.0f - q0 + q0 * rho);
    // 全反射する角度（μ² < uc）は 4 点の Gauss-Legendre、残り（q0 − uc）は 1 点
    const float4 gu = float4(0.0694318f, 0.3300095f, 0.6699905f, 0.9305682f), gw = float4(0.1739274f, 0.3260726f, 0.3260726f, 0.1739274f);
    float3 q = (q0 - uc) * uru_tr(a, spec, 2.0f * x / sqrt(uc + 0.15f * (1.0f - uc)));
    for (uint i = 0u; i < 4u; i++) q += gw[i] * uc * uru_tr(a, spec, 2.0f * x / sqrt(max(gu[i] * uc, 1e-6f)));
    return rho / (1.0f - rho * q);
}
inline float2 wl_metal(uint mt, float lam);     // 金属の n・k（表の後ろで定義する）
// 沈んだ粉の金属のフレネル（スペクトルなら n・k の漆に対する比、でなければ F0 と Schlick の式）
inline float3 uru_F(thread const BsdfCtx& c, float cv) {
    if (FC_SPEC && c.lam.x > 0.0f) return fresnel_conductor(cv, c.mT, c.on_ms);
    return c.mT + (1.0f - c.mT) * pow(saturate(1.0f - cv), 5.0f);
}
inline float3 uru_eval(thread const BsdfCtx& c, float3 wo, float3 wi, thread float& pdf) {
    float hov, to, ti;
    float l = raden_lobe(c, wo, wi, pdf, hov, to, ti);
    return l > 0.0f ? uru_F(c, hov) * uru_T(c, c.wd * (1.0f / max(to, 1e-3f) + 1.0f / max(ti, 1e-3f))) * l : float3(0.0f);
}

// ---------------------------------------------------------------------------
// 釉薬（段階 47）: 光を吸い、散らすガラスの層を、素地（ランバート）の上に掛ける（src/yu.rs）。釉の中の向き μo・μi の間の反射は
//   π f = R(μo, μi) + T(μo) T(μi) ρ / (1 − ρ S)
// で、R・T・S を光学的厚さ τ と散乱の割合 ϖ の表で読む。外から見た BSDF は、これに T_F(θo) T_F(θi) / n² を掛ける（T_F は面の透過率）。
// μi を変えたときの値は、3 つの向きの値の対数を 1/μ の 2 次式で補う（bsdf_setup で 3 つを求めておくので、評価は軽い）
// ---------------------------------------------------------------------------
#define TAB_YU (TAB_RADEN_RGB + 49152)            // 値 10 × τ 54 × s 49
#define YU_N 1.5f
// 吸収の形（1/mm。380 nm から 10 nm ごと）: 鉄（還元。700 nm で 1）, 鉄（酸化。450 nm で 1）, 銅（700 nm で 1）, コバルト（最大で 1）,
// 銅のコロイド（550 nm で 1）。ガラスの講義資料の図から読んだ（7 章）
constant float YU_A[175] = {
    0.0004f, 4.0552f, 0.0596f, 0.0200f, 3.1695f,
    0.0007f, 3.3201f, 0.0295f, 0.0112f, 3.0831f,
    0.0013f, 2.7183f, 0.0351f, 0.0060f, 3.0031f,
    0.0023f, 2.2255f, 0.0427f, 0.0120f, 2.9387f,
    0.0039f, 1.8221f, 0.0491f, 0.0240f, 2.8729f,
    0.0063f, 1.4918f, 0.0544f, 0.0398f, 2.7686f,
    0.0097f, 1.2214f, 0.0590f, 0.0600f, 2.2315f,
    0.0145f, 1.0000f, 0.0632f, 0.0840f, 1.8379f,
    0.0209f, 0.8187f, 0.0665f, 0.1120f, 1.6322f,
    0.0293f, 0.6703f, 0.0694f, 0.1700f, 1.4756f,
    0.0401f, 0.5488f, 0.0737f, 0.2500f, 1.3479f,
    0.0535f, 0.4493f, 0.0823f, 0.3400f, 1.2307f,
    0.0698f, 0.3679f, 0.0947f, 0.4300f, 1.1416f,
    0.0894f, 0.3012f, 0.1102f, 0.5200f, 1.0836f,
    0.1123f, 0.2466f, 0.1298f, 0.6200f, 1.0459f,
    0.1387f, 0.2019f, 0.1554f, 0.6800f, 1.0271f,
    0.1687f, 0.1653f, 0.1860f, 0.6400f, 1.0126f,
    0.2023f, 0.1353f, 0.2211f, 0.5600f, 1.0000f,
    0.2394f, 0.1108f, 0.2667f, 0.5300f, 0.9575f,
    0.2800f, 0.0907f, 0.3176f, 0.6100f, 0.8180f,
    0.3239f, 0.0743f, 0.3719f, 0.8700f, 0.5259f,
    0.3708f, 0.0608f, 0.4291f, 0.9992f, 0.3117f,
    0.4205f, 0.0498f, 0.4877f, 0.9800f, 0.2109f,
    0.4727f, 0.0408f, 0.5458f, 0.9300f, 0.1460f,
    0.5270f, 0.0334f, 0.6035f, 0.9219f, 0.1054f,
    0.5833f, 0.0273f, 0.6606f, 0.9400f, 0.0844f,
    0.6410f, 0.0224f, 0.7158f, 0.9465f, 0.0697f,
    0.6999f, 0.0183f, 0.7677f, 0.8900f, 0.0591f,
    0.7596f, 0.0150f, 0.8175f, 0.7700f, 0.0509f,
    0.8198f, 0.0123f, 0.8658f, 0.5900f, 0.0439f,
    0.8801f, 0.0101f, 0.9123f, 0.4200f, 0.0381f,
    0.9403f, 0.0082f, 0.9597f, 0.2600f, 0.0332f,
    1.0000f, 0.0067f, 1.0000f, 0.1300f, 0.0288f,
    1.0590f, 0.0055f, 1.0263f, 0.0600f, 0.0253f,
    1.1171f, 0.0045f, 1.0491f, 0.0400f, 0.0221f};
// RGB で描くときの、実効の吸収係数
constant float3 YU_A_RGB[5] = {float3(0.6482f, 0.1747f, 0.0f), float3(0.0f, 0.1460f, 1.0972f), float3(0.7434f, 0.1962f, 0.0413f), float3(1.0174f, 0.6447f, 0.0682f), float3(0.0368f, 0.9372f, 2.0580f)};
inline float3 yu_abs(float3 lam, uint metal, float dense, float yellow) {
    // 窯（段階 50）: 黄みが負なら、その大きさは金属の銅の粒の吸収
    uint k = metal == 0u ? 0u : metal + 1u, y = yellow < 0.0f ? 4u : 1u;
    float yl = abs(yellow);
    if (!(FC_SPEC && lam.x > 0.0f)) return dense * YU_A_RGB[k] + yl * YU_A_RGB[y];
    float3 a;
    for (uint i = 0u; i < 3u; i++) {
        float x = clamp((lam[i] - 380.0f) * 0.1f, 0.0f, 34.0f);
        uint j = min(uint(x), 33u);
        a[i] = dense * mix(YU_A[j * 5u + k], YU_A[j * 5u + 5u + k], x - float(j)) + yl * mix(YU_A[j * 5u + y], YU_A[j * 5u + 5u + y], x - float(j));
    }
    return a;
}
inline float3 yu_scat(float3 lam, float s, float p) {
    float3 l = FC_SPEC && lam.x > 0.0f ? lam : float3(610.0f, 545.0f, 455.0f);
    return p > 0.0f ? s * pow(550.0f / l, p) : float3(s);
}
// 1/μ = 1.022851, 1.170820, 1.318790 の 3 点を通る 2 次式の重み
inline float3 yu_lag(float mu) {
    float x = 1.0f / max(mu, 0.7f);
    float3 d = x - float3(1.022851f, 1.170820f, 1.318790f);
    return float3(d.y * d.z, -2.0f * d.x * d.z, d.x * d.y) * 22.8362f;
}
// 3 つの波長について、μi の 3 点での反射（π f。面の透過率を除く）を G[0..2] に入れる。d は厚さ（mm）、rho は素地の、釉の中での反射率
inline void yu_layer(device const float* tab, float3 sa, float3 ss, float d, float3 rho, float mo, thread float3* G) {
    float3 L = yu_lag(mo);
    device const float* T = tab + TAB_YU;
    for (uint i = 0u; i < 3u; i++) {
        float st = sa[i] + ss[i], tau = st * d;
        // 行 0 は τ = 0、行 k は 2^(−6 + (k − 1) / 4)。行の間は τ について線形
        float k = tau < 0.015625f ? 0.0f : min(floor(4.0f * (log2(tau) + 6.0f)) + 1.0f, 52.0f);
        float t0 = k < 0.5f ? 0.0f : exp2(-6.0f + 0.25f * (k - 1.0f)), t1 = exp2(-6.0f + 0.25f * k);
        float fx = saturate((tau - t0) / (t1 - t0));
        float y = st > 0.0f ? sqrt(saturate(sa[i] / st)) * 48.0f : 0.0f, j = min(floor(y), 47.0f), fy = y - j;
        device const float* a = T + (uint(j) * 54u + uint(k)) * 10u;
        float v[10];
        for (uint q = 0u; q < 10u; q++) v[q] = mix(mix(a[q], a[10u + q], fx), mix(a[540u + q], a[550u + q], fx), fy);
        float To = exp(L.x * v[6] + L.y * v[7] + L.z * v[8]) * rho[i] / (1.0f - rho[i] * v[9]);
        G[0][i] = max(L.x * v[0] + L.y * v[1] + L.z * v[2], 0.0f) + To * exp(v[6]);
        G[1][i] = max(L.x * v[1] + L.y * v[3] + L.z * v[4], 0.0f) + To * exp(v[7]);
        G[2][i] = max(L.x * v[2] + L.y * v[4] + L.z * v[5], 0.0f) + To * exp(v[8]);
    }
}
// 素地の色（釉のないときに見える色）→ 釉の中での反射率
inline float3 yu_body(float3 base) {
    float3 b = saturate(base);
    return b / (0.4037f + 0.5963f * b);
}

// ---------------------------------------------------------------------------
// 雪（段階 53）: 氷の粒の厚い層の反射。粒（頂点をゆがめたコッホのフラクタル結晶）を光線で追って位相関数を求め、層の反射を
// モンテカルロで計算した値に当てはめた式（7 章）。白いランバートの面を 1 とした反射率で
//   R = R0 exp(−y u(μo) u(μi) / R0) + C u(μo) u(μi)、 y = √(α ξ d)
// R0 は吸収のない半無限の層、y は粒の中での吸収（α は氷の吸収係数、d は粒の径）、C は厚さが限られて下へ抜ける分と、下の面から返る分
// ---------------------------------------------------------------------------
// 氷の吸収係数の平方根（1/√m。380 nm から 10 nm ごと。Warren & Brandt 2008 の表から）
constant float YUKI_SA[35] = {0.02572f, 0.02539f, 0.02726f, 0.02860f, 0.03063f, 0.03478f, 0.04231f, 0.05079f, 0.06016f, 0.07232f, 0.08655f, 0.10344f,
    0.12166f, 0.14071f, 0.16125f, 0.18278f, 0.20540f, 0.22869f, 0.25240f, 0.27623f, 0.30018f, 0.32404f, 0.34642f, 0.37675f, 0.41702f, 0.45546f,
    0.48943f, 0.52579f, 0.56220f, 0.59539f, 0.62147f, 0.66113f, 0.72153f, 0.78029f, 0.83867f};
inline float yuki_u(float mu) { return (3.0f / 7.0f) * (1.0f + 2.0f * mu); }
// 吸収 y と、厚さの補正 C
inline void yuki_layer(float3 lam, float X, float L, float soot, float3 rho, thread float3& y, thread float3& C) {
    float3 sa = float3(0.4745f, 0.2076f, 0.0346f), k = float3(0.8516f, 1.0115f, 1.2437f);   // RGB で描くときの実効の値
    if (FC_SPEC && lam.x > 0.0f) {
        for (uint i = 0u; i < 3u; i++) {
            float x = clamp((lam[i] - 380.0f) * 0.1f, 0.0f, 34.0f);
            uint j = min(uint(x), 33u);
            sa[i] = mix(YUKI_SA[j], YUKI_SA[j + 1u], x - float(j));
        }
        k = 550.0f / lam;
    }
    y = max(sqrt((sa * sa + soot * k) * L), 1e-3f);
    float3 T = exp(-y * (X + 0.07f)) * (1.0f - exp(-2.0f * y)) / (1.0f - exp(-2.0f * y * (X + 1.07f)));
    float3 e = T * exp(-y * (1.0f + X)), r = exp(-y) - e;
    C = T * T * rho / (1.0f - rho * r) - e;
}
inline float yuki_R0(float mo, float mi, float ct) {
    float th = acos(clamp(ct, -1.0f, 1.0f)) * (180.0f / PI), p = mo * mi;
    return (0.3994f + 2.0062f * (mo + mi) + 6.4637f * p + 16.2947f * exp(-0.11f * th) + 5.2573f * exp(-0.026f * th)
            + 0.329f * (ct + p) - 0.4449f * (mo * mo + mi * mi) - 0.7408f * p * (mo + mi)) / (4.0f * (mo + mi));
}
inline float3 yuki_eval(thread const BsdfCtx& c, float3 wo, float3 wi) {
    float mo = max(dot(c.nd, wo), 0.02f), mi = max(dot(c.nd, wi), 0.02f);
    float R0 = yuki_R0(mo, mi, -dot(wo, wi)), uu = yuki_u(mo) * yuki_u(mi);
    return max(R0 * exp(-c.mT * (uu / R0)) + c.on_ms * uu, 0.0f);
}
// きらめき: R0 のうち、結晶の平らな面で 1 回だけ鏡のように返る分 F / (4 (μo + μi)) を、升目の中でその向きを向いた面の数で
// 置きかえたときの差（f·cosθi）。太陽や月のような、小さい光源にだけ使う
#define YUKI_BIN 0.012f      // 面の向きの升目の幅（0.7°）
inline float yuki_glint(thread const BsdfCtx& c, Surf sf, float3 wo, float3 wi) {
    float mo = dot(c.nd, wo), mi = dot(c.nd, wi);
    if (c.mg.w <= 0.0f || mo < 0.02f || mi < 0.02f) return 0.0f;
    float3 h = normalize(wo + wi), a = abs(h);
    uint k = a.x >= a.y && a.x >= a.z ? 0u : a.y >= a.z ? 1u : 2u;
    uint hs = hash_u(uint(int(c.mg.x)) * 0x8da6b343u ^ uint(int(c.mg.y)) * 0xd8163841u ^ uint(int(c.mg.z)) * 0xcb1ab31fu);
    float2 off = float2(hs & 0xffffu, hs >> 16) * (1.0f / 65536.0f);
    int2 b = int2(floor(float2(h[(k + 1u) % 3u], h[(k + 2u) % 3u]) / (h[k] * YUKI_BIN) + off));
    // 見えて、光の当たる面の、向きごとの面積の密度は μo μi / (π (μo + μi))
    float n = c.mg.w * mo * mi / (PI * (mo + mi)) * YUKI_BIN * YUKI_BIN * a[k] * a[k] * a[k];
    hs = hash_u(hs ^ uint(b.x) * 0x9e3779b9u ^ uint(b.y) * 0x7f4a7c15u ^ (h[k] > 0.0f ? k : k + 3u) * 0x94d049bbu);
    float m = n < 1e-6f ? 0.0f : mica_count(hs, n);
    return (m - 1.0f) * fresnel_dielectric(dot(h, wo), 1.31f) / (4.0f * (mo + mi)) * mi * INV_PI;
}

// --- 濡れ（段階 42）---
#define NURE_IOR 1.333f
#define NURE_K 0.209f      // 粒（屈折率 1.5）のまわりが空気から水に変わったときの、1 − g の比（幾何光学。g 0.650 → 0.927）
#define NURE_P 0.4745f     // 水の中からの拡散光が水面で返される割合 1 − (1 − R̄(n)) / n²（Lekner & Dorf 1988）
#define NURE_Q 1.0676f     // 面（屈折率 1.5）に入る光の、空気中に対する水中の比 (1 − R̄(1.5/n)) / (1 − R̄(1.5))
// しみ込んだ水: 粒のすき間が割合 s だけ水で埋まると、光が前へ散るようになり、外へ出るまでに長く進んで吸われる
// （Twomey ほか 1986）。半無限の層の反射を、クベルカ・ムンクの K/S = (1 − R)² / 2R を 1 / (1 − s (1 − k)) 倍にして求める
inline float3 nure_soak(float3 R, float s) {
    if (s <= 0.0f) return R;
    R = clamp(R, 1e-4f, 0.9999f);
    float3 x = (1.0f - R) * (1.0f - R) / (2.0f * R) / (1.0f - s * (1.0f - NURE_K));
    return 1.0f / (1.0f + x + sqrt(x * (x + 2.0f)));
}
// 水の膜の下の面: 水中の反射率 ρ（吸収 a は、弱い吸収では Q 倍、強い吸収では同じ）と、水面の裏での往復 ρ / (1 − p ρ)
inline float3 nure_under(float3 R) {
    R = saturate(R);
    float3 a = 1.0f - R, r = saturate(1.0f - a * (R * NURE_Q + a));
    return r / (1.0f - NURE_P * r);
}

// nsm: ノード・法線マップで曲げる前のなめらかな法線（Cycles の sd->N）
inline BsdfCtx bsdf_setup(Surf sf, float3 ns, float3 nsm, float3 ng_front, float3 wo, device const float* tab, float3 lam = 0.0f) {
    BsdfCtx c;
    c.tab = tab;
    if (FC_POL) c.pol_on = false;
    c.term_f = 1.0f;
    float lum_dt = luminance(surf_dtrans(sf));
    c.dt_p = lum_dt > 0.0f ? lum_dt / (max(luminance(max(sf.base, 0.0f)), 0.0f) + lum_dt) : 0.0f;
    bool front = dot(wo, ng_front) >= 0.0f;
    c.ng = front ? ng_front : -ng_front;
    bool corr = (sf.flags & SF_NO_BUMP_CORR) == 0u;
    // シェーディング法線は Cycles の sd->N と同じく、裏から当たったときだけ裏返す（幾何法線と逆向きでも直さない。
    // 平らでない n 角形の折り返した三角形などで、なめらかな法線の側から光が当たる。段階 29）。
    // 光沢・ガラスなどは下で反射が面の下に潜らないよう曲げる
    float3 n = front ? ns : -ns;
    float3 n_bsdf = n;
    c.nd = n;
    // 濡れ（段階 42）: 光沢は水の膜の面、拡散は下の面の法線で計算する
    if (FC_NURE && (sf.flags & SF_NURE) != 0u) {
        if (sf.film_t > 0.0f) { n = front ? sf.T : -sf.T; n_bsdf = n; }
        sf.base = nure_soak(sf.base, sf.film_ior);
        c.mg = float4(sf.base, 0.0f);
        sf.coat_w = sf.film_t;
    }
    // 反射が面の下に潜らないよう曲げる（Cycles の maybe_ensure_valid_specular_reflection。Bump Map Correction を
    // 切ったマテリアルでは曲げない）
    if (corr) n = ensure_valid_reflection(c.ng, wo, n);
    if (dot(n, wo) <= 1e-4f) n = c.ng;
    c.n = n;
    // Cycles と同じく sd->N は裏から当たったら裏返す
    c.nsm = front ? nsm : -nsm;
    c.bumped = any(c.n != c.nsm);
    c.bumped_d = any(c.nd != c.nsm);
    c.bump_a2 = -1.0f;
    if (c.bumped_d && corr) {
        float cd = abs(dot(c.nsm, c.nd));
        if (cd < 1.0f) c.bump_a2 = saturate(0.125f * (1.0f / (cd * cd) - 1.0f));
    }
    // ガラスは「外向き」の法線と、wo が外にあるかで向きを決める
    float3 nout = dot(ns, ng_front) < 0.0f ? -ns : ns;
    c.n_out = nout;
    c.eta = sf.ior;

    // 異方性（Cycles と同じく、接線を BSDF の法線まわりに回して、その向きを α_x の軸にする）
    float r2 = sf.alpha_r;
    c.ax = r2; c.ay = r2;
    bool aniso = false;
    float3 T = 0.0f;
    if ((sf.flags & SF_GLOSSY_ANISO) != 0u) {
        float an = clamp(sf.aniso, -0.99f, 0.99f);
        if (abs(an) > 1e-4f && any(sf.T != 0.0f)) {
            aniso = true;
            if (an < 0.0f) { c.ax = r2 / (1.0f + an); c.ay = r2 * (1.0f + an); }
            else { c.ax = r2 * (1.0f - an); c.ay = r2 / (1.0f - an); }
        }
    } else if (sf.aniso > 0.0f && any(sf.T != 0.0f)) {
        aniso = true;
        float aspect = sqrt(1.0f - saturate(sf.aniso) * 0.9f);
        c.ax = r2 / aspect;
        c.ay = r2 * aspect;
    }
    // bsdf_microfacet_ggx_setup と同じく 1 で止める
    c.ax = max(saturate(c.ax), ALPHA_MIN);
    c.ay = max(saturate(c.ay), ALPHA_MIN);
    if (aniso) {
        T = sf.aniso_rot != 0.0f ? rotate_around_axis(sf.T, n_bsdf, sf.aniso_rot * 2.0f * PI) : sf.T;
        if (!frame_tangent(c.n, T, c.t, c.b)) make_frame(c.n, c.t, c.b);
        if (!frame_tangent(c.n_out, T, c.tg, c.bg)) make_frame(c.n_out, c.tg, c.bg);
    } else {
        make_frame(c.n, c.t, c.b);
        make_frame(c.n_out, c.tg, c.bg);
    }
    c.rough = sqrt(sqrt(c.ax * c.ay));
    // Filter Glossy のぼかし（bsdf_microfacet_blur）。表で決める補正はぼかす前の粗さのまま
    c.ax = max(c.ax, sf.blur);
    c.ay = max(c.ay, sf.blur);
    bool ms_on = (sf.flags & SF_NO_MS) == 0u;
    c.film_t = sf.film_t;
    c.lam = lam;
    c.film_ior = sf.film_t > THINFILM_THICKNESS_CUTOFF ? max(sf.film_ior, 1e-5f) : 0.0f;
    // 和紙（段階 33）: 薄膜の場所に入れた値を取り出す。まっすぐ抜ける割合は、紙の中の道のりが 1 / cosθ 倍になる分だけ
    // 減らす（ランベルト・ベールの形。減った分は拡散の透過になり、透過の和は変わらない）
    c.wd = 0.0f; c.wk = 0.0f;
    if ((sf.flags & SF_WASHI) != 0u) {
        c.film_t = 0.0f; c.film_ior = 0.0f;
        float co = max(abs(dot(wo, c.ng)), 0.05f);
        c.wd = sf.film_t > 0.0f ? pow(saturate(sf.film_t), 1.0f / co) : 0.0f;
        c.wk = sf.film_ior;
    }

    c.mt = 0.0f; c.mp = 0.0f;
    if (FC_KARA && (sf.flags & SF_KARA) != 0u) {
        c.film_t = 0.0f; c.film_ior = 0.0f;
        float co = dot(c.n, wo);
        if (sf.film_t > 1e-4f && co > 1e-4f) {
            c.mt = sf.film_t;
            // Filter Glossy のぼかし（GGX の α ≒ √2 σ）。表も広げた σ で引く
            c.ms = clamp(max(sf.film_ior, sf.blur * 0.7071f), 0.02f, 0.5f);
            c.mg = float4(sf.T, sf.aniso_rot);
            float e = mica_E(tab, co, c.mt, c.ms), ea = mica_Eavg(tab, c.mt, c.ms);
            float3 rho = saturate(sf.base);
            c.mT = (1.0f - e) / (1.0f - rho * ea);
            float pd = (1.0f - e) * max(luminance(rho), 0.05f);
            c.mp = clamp(e / max(e + pd, 1e-6f), 0.1f, 0.9f);
        }
    }
    if (FC_ITA && (sf.flags & SF_ITA) != 0u) { c.film_t = 0.0f; c.film_ior = 0.0f; }
    if (FC_NURE && (sf.flags & SF_NURE) != 0u) { c.film_t = 0.0f; c.film_ior = 0.0f; }
    if (is_raden(sf.flags) || is_uru(sf.flags) || is_yu(sf.flags) || is_yuki(sf.flags)) { c.film_t = 0.0f; c.film_ior = 0.0f; }

    float nov = max(dot(c.n, wo), 1e-4f);
    // Cycles: Specular IOR Level で F0 を変え、そこから IOR を求め直す（0 なら IOR 1 でスペキュラー層なし）
    float f0d = F0_from_ior(sf.ior) * 2.0f * max(sf.spec_level, 0.0f);
    float sq = sqrt(clamp(f0d, 0.0f, 0.99f));
    float eta_s = (1.0f + sq) / (1.0f - sq);
    bool has_spec = eta_s != 1.0f || c.film_t > THINFILM_THICKNESS_CUTOFF;
    c.f0_spec = min(float3(f0d) * sf.spec_tint, float3(1.0f));
    c.coat_f0 = F0_from_ior(sf.coat_ior);
    float coat_f = sf.coat_w * (c.coat_f0 + (1.0f - c.coat_f0) * pow(1.0f - nov, 5.0f));
    float under = 1.0f - coat_f;

    // シーン（いちばん上の層）: LTC の変換とアルベドを表から読む
    c.sheen_w = 0.0f;
    c.sheen_a = 0.0f; c.sheen_b = 0.0f;
    float sheen_rem = 1.0f;
    if (max3(sf.sheen) > 0.0f) {
        float sr = clamp(sf.sheen_r, 1e-3f, 1.0f);
        float cosni = dot(c.n, wo);
        device const float* st = tab + TAB_SHEEN_LTC;
        float A = lut2(st, cosni, sr, 32, 32);
        float B = lut2(st + 1024, cosni, sr, 32, 32);
        float alb = lut2(st + 2048, cosni, sr, 32, 32);
        if (abs(A) >= 1e-5f && alb >= 1e-5f) {
            c.sheen_a = A; c.sheen_b = B;
            c.sheen_w = sf.sheen * alb;
            sheen_rem = clamp(1.0f - max3(c.sheen_w), 0.0f, 1.0f);
        }
    }

    // 金属
    c.metal_mode = (sf.flags >> SF_METAL_SHIFT) & 3u;
    float3 metal_ms = 1.0f;
    float3 metal_alb = 0.0f;
    if (sf.metallic > 0.0f) {
        float3 Fss;
        if (c.metal_mode == 1u) {
            Fss = max(sf.base, 0.0f);
            metal_alb = Fss;
        } else if (c.metal_mode == 2u) {
            Fss = fresnel_conductor_Fss(max(sf.base, 0.0f), max(sf.spec_tint, 0.0f));
            metal_alb = metal_fresnel(c, sf, nov);
        } else {
            float3 f0 = saturate(sf.base);
            Fss = fresnel_f82_Fss(f0, metal_f82_B(sf));
            if (c.film_t > THINFILM_THICKNESS_CUTOFF) {
                metal_alb = metal_fresnel(c, sf, nov);   // 薄膜は表がないので入射角のフレネル（Cycles と同じ）
            } else {
                float s = lut3(tab + TAB_GGX_GEN_SCHLICK_S, c.rough, sqrt(nov), 0.5f, 32, 32, 32);
                metal_alb = mix(f0, float3(1.0f), s);
            }
        }
        if (ms_on) metal_ms = ggx_ms_factor(tab, c.rough, nov, Fss);
    }

    float3 glass_ms = 1.0f;
    if (ms_on && sf.trans > 0.0f && sf.metallic < 1.0f) {
        // Cycles の microfacet_ggx_preserve_energy（ガラス）: 中から出るときは IOR < 1 の表。Fss は屈折の色
        bool inside = dot(wo, c.n_out) < 0.0f;
        float z = sqrt(abs((c.eta - 1.0f) / (c.eta + 1.0f)));
        float E = lut3(tab + (inside ? TAB_GGX_GLASS_INV_E : TAB_GGX_GLASS_E), c.rough, sqrt(nov), z, 32, 32, 32);
        float Eavg = lut2(tab + (inside ? TAB_GGX_GLASS_INV_EAVG : TAB_GGX_GLASS_EAVG), c.rough, z, 32, 32);
        float m = (1.0f - E) / max(E, 1e-6f);
        float3 Fss = glass_tint_t(sf);
        float3 Fms = Fss * Eavg / (1.0f - Fss * (1.0f - Eavg));
        glass_ms = 1.0f + Fms * m;
    }

    // 拡散: Oren-Nayar（Diffuse Roughness > 0）
    c.on_a = INV_PI; c.on_b = 0.0f; c.on_ms = 0.0f;
    if (sf.diff_r >= 1e-5f) {
        float sigma = saturate(sf.diff_r);
        float a = 1.0f / (PI + sigma * (PI * 0.5f - 2.0f / 3.0f));
        float b = sigma * a;
        float3 alb = saturate(sf.base);
        float Eavg = a * PI + ((2.0f * PI - 5.6f) / 3.0f) * b;
        float3 Ems = INV_PI * alb * (Eavg / (1.0f - Eavg)) / (1.0f - alb * (1.0f - Eavg));
        float Ev = a * PI + b * oren_nayar_G(max(dot(c.n, wo), 0.0f));
        c.on_a = a; c.on_b = b; c.on_ms = Ems * (1.0f - Ev);
    }

    float wm = sf.metallic;
    float wg = (1.0f - sf.metallic) * sf.trans;
    float wd = (1.0f - sf.metallic) * (1.0f - sf.trans);
    // 拡散とサブサーフェスはスペキュラー層のアルベドの分だけ減らす（Cycles の closure_layering_weight）
    c.eta_spec = eta_s;
    float3 spec_ms = 1.0f;
    float fs = 0.0f;
    if (has_spec) {
        float3 Fss = mix(c.f0_spec, float3(1.0f),
                         saturate(((eta_s < 1.0f ? 0.997118f + eta_s * (0.1014f - eta_s * (0.965241f + eta_s * 0.130607f))
                                                 : (eta_s - 1.0f) / (4.08567f + 1.00071f * eta_s)) - F0_from_ior(eta_s))
                                  / max(1.0f - F0_from_ior(eta_s), 1e-6f)));
        float m = 0.0f;
        if (ms_on) {
            m = ggx_ms_missing(tab, c.rough, nov);
            spec_ms = ggx_ms_factor(tab, c.rough, nov, Fss);
        }
        float3 alb;
        if (c.film_t > THINFILM_THICKNESS_CUTOFF) {
            alb = spec_fresnel(c, nov);   // 薄膜は表がないので、入射角のフレネルで代える（Cycles と同じ）
        } else {
            float z = sqrt(abs((eta_s - 1.0f) / (eta_s + 1.0f)));
            float s = lut3(tab + TAB_GGX_GEN_SCHLICK_IOR_S, c.rough, sqrt(nov), z, 32, 32, 32);
            alb = mix(c.f0_spec, float3(1.0f), s);
        }
        // 層の重みには darkening = (1 + Fms·m) / (1 + m) が掛かる
        fs = luminance(spec_ms / (1.0f + m) * max3(alb));
    }
    float wdt = wd * max(1.0f - fs, 0.0f) * under;
    c.w[L_DIFFUSE] = wdt * (1.0f - sf.sss_w) * sheen_rem;
    c.w[L_SPEC] = has_spec ? wd * under * sheen_rem : 0.0f;
    c.w[L_METAL] = wm * under * sheen_rem;
    c.w[L_GLASS] = wg * under * sheen_rem;
    c.w[L_COAT] = coat_f * sheen_rem;
    c.w[L_SSS] = wdt * sf.sss_w * sheen_rem;
    c.w[L_SHEEN] = max3(c.sheen_w) > 0.0f ? 1.0f : 0.0f;
    float3 wet = 0.0f;
    if (FC_NURE && (sf.flags & SF_NURE) != 0u) {
        // 濡れ: 膜のない所（1 − wf）は、しみ込んだ色のふつうの面。膜のある所は、水面の反射と、水の中の面の拡散（wet。
        // 水に入る光の割合は bsdf_eval で光の向きごとに掛ける）。水の中の面のスペキュラーは、屈折率が近い（F0 0.4%）ので数えない
        float wf = sf.film_t, Fo = fresnel_dielectric(nov, NURE_IOR);
        c.w[L_DIFFUSE] = wd * (1.0f - fs) * (1.0f - wf) * sheen_rem;
        c.w[L_SPEC] *= (1.0f - wf) / max(under, 1e-6f);
        c.w[L_COAT] = wf * Fo;
        wet = wd * wf * sheen_rem * (1.0f - Fo) / (NURE_IOR * NURE_IOR) * nure_under(sf.base);
        c.mT = wet;
    }

    float3 uru_a = 0.0f;
    if (is_uru(sf.flags)) {
        // 透き漆（段階 46）: 下地の拡散は wet（光の来る向きの分は bsdf_eval で掛ける）、面の反射は元のスペキュラーのまま
        bool spec = FC_SPEC && lam.x > 0.0f;
        if (spec) uru_a = 0.0203f * exp((560.0f - lam) / 64.0f);
        c.ms = max(eta_s, 1.0001f);
        c.w[L_DIFFUSE] = 0.0f;
        if (!is_uru_g(sf.flags)) {
            float to = sqrt(1.0f - (1.0f - nov * nov) / (c.ms * c.ms));
            wet = wd * (1.0f - fresnel_dielectric(nov, c.ms)) / (c.ms * c.ms) * uru_under(sf.base, c.ms, uru_a, spec, sf.film_t) * uru_tr(uru_a, spec, sf.film_t / max(to, 1e-3f));
            c.mT = wet;
        }
    }

    float3 yG[3];
    if (is_yu(sf.flags)) {
        // 釉薬（段階 47）: 素地と釉の中の散乱は yG（光の来る向きの分は bsdf_eval で掛ける）、面の反射は元のスペキュラーのまま
        float to = sqrt(1.0f - (1.0f - nov * nov) / (YU_N * YU_N));
        yu_layer(tab, yu_abs(lam, (sf.flags >> SF_YU_METAL) & 3u, sf.T.x, sf.T.z), yu_scat(lam, sf.T.y, sf.film_ior), sf.film_t, yu_body(sf.base), to, yG);
        float3 k = wd * (1.0f - fresnel_dielectric(nov, YU_N)) / (YU_N * YU_N);
        if (IS_FE(sf)) {
            // 油滴（段階 51）: 面の反射を、酸化鉄の膜の反射に替える
            c.wd = sf.aniso_rot; c.ms = sf.coat_ior; c.wk = sf.sheen_r;
            float3 l3 = fe_lam(c), To, Ro = fe_film(c.wd, l3, nov, To), eg = exp(-fe_g(c, l3, nov, nov));
            k = wd * To / (YU_N * YU_N);
            fs = luminance(Ro * eg);
            c.mp = luminance(Ro * (1.0f - eg));
        }
        c.w[L_DIFFUSE] = 0.0f;
        wet = k * yG[1];
        for (uint i = 0u; i < 3u; i++) yG[i] = log(max(k * yG[i], 1e-12f));
    }

    float pd = c.w[L_DIFFUSE] * max(luminance(sf.base) + lum_dt, 0.05f);
    if (is_yu(sf.flags)) pd += max(luminance(wet), 0.02f);
    if (is_uru(sf.flags) && !is_uru_g(sf.flags)) pd += max(luminance(wet), 0.02f);
    if (FC_NURE && (sf.flags & SF_NURE) != 0u && sf.film_t > 0.0f) pd += max(luminance(wet), 0.02f * sf.film_t);
    float ps = c.w[L_SPEC] * max(fs, 0.02f);
    float pm = c.w[L_METAL] * max(luminance(metal_alb * metal_ms), 0.1f);
    float pg = c.w[L_GLASS];
    float pc = c.w[L_COAT];
    float pss = c.w[L_SSS] * max(luminance(sf.base), 0.05f);
    float psh = max3(c.sheen_w);
    c.spec_w = c.w[L_SPEC] * spec_ms;
    c.metal_w = c.w[L_METAL] * metal_ms;
    c.glass_w = c.w[L_GLASS] * glass_ms;
    float sum = pd + ps + pm + pg + pc + pss + psh;
    if (sum <= 0.0f) { pd = 1.0f; sum = 1.0f; }
    c.p[L_DIFFUSE] = pd / sum; c.p[L_SPEC] = ps / sum; c.p[L_METAL] = pm / sum;
    c.p[L_GLASS] = pg / sum; c.p[L_COAT] = pc / sum; c.p[L_SSS] = pss / sum; c.p[L_SHEEN] = psh / sum;
    if (FC_ITA && (sf.flags & SF_ITA) != 0u && sf.film_t > 0.0f) {
        // 繊維の反射（段階 40）: 色は、拡散より短い道のりを通った光として、ベースカラーの 0.3 乗（ランベルト・ベールの形）
        float k = sf.film_t * wd;
        c.mT = k * pow(clamp(sf.base, 1e-4f, 1.0f), 0.3f);
        c.ms = max(eta_s, 1.0f);
        c.mg = float4(normalize(sf.T), clamp(max(sf.film_ior, sf.blur * 0.7071f), 0.01f, 0.6f));
        c.w[L_DIFFUSE] *= 1.0f - ITA_OUT * sf.film_t;
        float pf = ITA_OUT * luminance(c.mT) * (1.0f - fs);
        c.mp = clamp(pf / (pf + sum), 0.05f, 0.9f);
    }
    if (is_raden(sf.flags)) {
        // 螺鈿の貝（段階 45）: 層の反射を、ほかのローブと確率 mp で選び分ける
        c.ms = max(eta_s, 1.0001f);
        c.mg = float4(front ? sf.T : -sf.T, max(sf.aniso_rot, sf.blur));
        c.wd = sf.film_t; c.wk = sf.film_ior;
        float to;
        float3 R = raden_R(c, dot(ita_in(c, wo, nov, to), c.mg.xyz));
        c.mT = 1.0f - R;
        float pf = (1.0f - fs) * luminance(R);
        c.mp = clamp(pf / (pf + sum), 0.1f, 0.9f);
    }
    if (is_yu(sf.flags)) { c.mT = yG[0]; c.glass_w = yG[1]; c.on_ms = yG[2]; }   // 不透明な面なので、どれも空いている
    if (IS_FE(sf)) c.mp = c.mp > 1e-4f ? clamp(c.mp / (c.mp + sum), 0.05f, 0.9f) : 0.0f;
    if (is_yuki(sf.flags)) {
        // 雪（段階 53）: 拡散のローブを雪の層の反射にする（ほかのローブはない）
        yuki_layer(lam, sf.film_t, sf.film_ior, sf.aniso_rot, saturate(sf.base), c.mT, c.on_ms);
        c.mg = float4(sf.T, sf.sheen_r);
    }
    if (is_uru(sf.flags)) {
        c.glass_w = uru_a;          // 不透明な面なので、ガラスの重みの場所が空いている
        c.wd = sf.film_t;
        if (is_uru_g(sf.flags)) {
            uint mt = min((sf.flags >> SF_URU_METAL) & 3u, 2u);
            c.mg = float4(front ? sf.T : -sf.T, max(sf.aniso_rot, sf.blur));
            if (FC_SPEC && lam.x > 0.0f) {
                for (uint i = 0; i < 3u; i++) {
                    float2 nk = wl_metal(mt, lam[i]) / c.ms;
                    c.mT[i] = nk.x; c.on_ms[i] = nk.y;
                }
            } else c.mT = URU_F0[mt];
            float to;
            float cv = dot(ita_in(c, wo, nov, to), c.mg.xyz);
            float pf = (1.0f - fs) * luminance(uru_F(c, max(cv, 0.0f)) * uru_T(c, 2.0f * c.wd));
            c.mp = clamp(pf / (pf + sum), 0.1f, 0.9f);
        }
    }
    if (FC_EXT && (sf.flags & SF_IGUSA) != 0u) {
        // い草（段階 34）: 莖の軸 t（Surf.T。目のくぼみで層から傾く）、並ぶ向き b = n × t、層の法線 n' = t × b
        float3 Tt = normalize(sf.T);
        float3 bb = cross(c.nd, Tt);
        if (length(bb) < 1e-6f) make_frame(c.nd, Tt, bb);
        c.tg = Tt;
        c.bg = normalize(bb);
        c.n_out = cross(c.tg, c.bg);
        c.film_t = 0.0f; c.film_ior = 0.0f;
        if (FC_ORI && (sf.flags & SF_ORI) != 0u) { c.wd = sf.coat_ior; c.wk = sf.film_ior; c.ms = 1.0f; }
        // ローブの選び方は層の法線での重みで決める（拡散かスペキュラーか。莖の上の点は igusa_sample で選ぶ）
        float3 ws;
        float wdf;
        igusa_layer(c, sf, dot(c.n_out, wo), ws, wdf);
        float pd2 = wdf * max(luminance(sf.base), 0.05f);
        float ps2 = c.eta_spec != 1.0f ? max(1.0f - wdf, 0.02f) : 0.0f;
        for (int i = 0; i < NLOBE; i++) { c.w[i] = 0.0f; c.p[i] = 0.0f; }
        c.w[L_DIFFUSE] = wdf; c.w[L_SPEC] = ps2 > 0.0f ? 1.0f : 0.0f;
        if (FC_ORI && c.wd > 0.0f) {
            // 織物（段階 49）: 色の付いた艶を確率 mp で選ぶ。対称な形にするために割り引いた分 1 − E は、層の拡散へ回す（ms）
            float th = asin(clamp(dot(wo, c.tg), -1.0f, 1.0f)), co2 = max(sqr(cos(th)), 1e-6f), E = 0.0f;
            const float gx[3] = {0.0f, 1.3556262f, 2.8569700f}, gw[3] = {0.5333333f, 0.2220759f, 0.0112574f};
            for (int i = 0; i < 5; i++) {
                int k = (i + 1) / 2;
                float t = th + c.wk * gx[k] * ((i & 1) != 0 ? 1.0f : -1.0f);
                if (abs(t) < 0.5f * PI) E += gw[k] * min(1.0f, sqr(cos(t)) / co2);
            }
            c.ms = 1.0f - c.wd * E;
            float pc = pd2 * (1.0f - c.ms);
            pd2 -= pc;
            c.mp = clamp(pc / (pc + pd2 + max(ps2, 0.1f)), 0.1f, 0.9f);
        }
        c.p[L_DIFFUSE] = pd2 / (pd2 + ps2); c.p[L_SPEC] = ps2 / (pd2 + ps2);
    }
    return c;
}

// 莖の上の点（法線 N）の BSDF（Principled の拡散と誘電体のスペキュラー）: f·(N·wi) と、局所のサンプリング
// （確率 p[L_DIFFUSE] で余弦、残りで GGX の可視法線）の pdf
inline float3 igusa_point(thread const BsdfCtx& c, Surf sf, float3 N, float3 wo, float3 wi, thread float& pdf) {
    pdf = 0.0f;
    float co = dot(N, wo), ci = dot(N, wi);
    if (co <= 1e-6f || ci <= 0.0f) return 0.0f;
    float3 ws;
    float wdf;
    igusa_layer(c, sf, co, ws, wdf);
    float3 h = normalize(wo + wi);
    float ch = dot(N, h), al = c.ax;
    float D = ggx_D(float3(sqrt(max(1.0f - ch * ch, 0.0f)), 0.0f, ch), al, al);
    float lo = ggx_lambda(float3(sqrt(max(1.0f - co * co, 0.0f)), 0.0f, co), al, al);
    float li = ggx_lambda(float3(sqrt(max(1.0f - ci * ci, 0.0f)), 0.0f, ci), al, al);
    pdf = c.p[L_DIFFUSE] * ci * INV_PI + c.p[L_SPEC] * D / ((1.0f + lo) * 4.0f * co);
    return max(sf.base, 0.0f) * (INV_PI * wdf * ci) + ws * spec_fresnel(c, dot(h, wo)) * (D / ((1.0f + lo + li) * 4.0f * co));
}

// 莖の上の点の局所のサンプリング（ul でローブ、u で向き）
inline float3 igusa_dir(thread const BsdfCtx& c, float3 N, float3 wo, float ul, float2 u) {
    float3 t, b;
    make_frame(N, t, b);
    if (ul < c.p[L_DIFFUSE]) {
        float2 d = sample_disk(u);
        return normalize(to_world(float3(d, sqrt(max(0.0f, 1.0f - dot(d, d)))), t, b, N));
    }
    float3 wl = to_local(wo, t, b, N);
    if (wl.z <= 0.0f) return 0.0f;
    return normalize(to_world(reflect(-wl, ggx_sample_vndf(wl, c.ax, u)), t, b, N));
}

// 断面（莖の半径を 1、中心 (0, 0)、隣は (±2, 0)）で、莖の点 φ から向き (ex, ey)（d の断面への射影）へ出る光線が
// 隣の莖に当たるか。当たれば、その莖の上の点の角度を返す（莖は接しているので、下へ向かう光線は必ず隣に当たる）
inline bool igusa_hit(float phi, float ex, float ey, thread float& phi2) {
    float l = sqrt(ex * ex + ey * ey);
    if (l < 1e-6f) return false;   // 莖に沿った向き
    ex /= l; ey /= l;
    float qx = sin(phi) - (ex >= 0.0f ? 2.0f : -2.0f), qy = cos(phi);
    float B = ex * qx + ey * qy, disc = B * B - (qx * qx + qy * qy - 1.0f);
    if (ey > 0.0f && (disc <= 0.0f || B >= 0.0f)) return false;
    float t = -B - sqrt(max(disc, 0.0f));
    phi2 = atan2(qx + t * ex, qy + t * ey);
    return true;
}

inline float ig_rnd(thread uint& s) {
    s = hash_u(s + 0x9e3779b9u);
    return float(s >> 8) * (1.0f / 16777216.0f);
}

// 莖の間の跳ね返り（2 回目から。段階 34）の数え方: 見える弧の上で射影の幅に比例して選んだ点 φ0 から、局所の BSDF で
// 向きを選んで光線を飛ばし、隣の莖に当たるたびにまた選ぶ（断面の 2 次元の幾何で当たる点を求める）。評価では、当たった
// 点ごとに wi の向きの寄与（その点が wi から照らされる弧にあれば）を足す（重みの期待値が 2 回目からの f·cos）。
// 乱数は向きから作る（評価には乱数の引数がないため）。サンプリングでは、抜け出た向きをそのまま wi にする
#define IG_WALK 32

// い草の層の評価（段階 34。式は igusa_arc の注釈）。照らされて見える弧の上の拡散は 4 点の Gauss-Legendre
// （スペキュラー層の残りが N·wo で変わるので閉じた式にしない）、スペキュラーは GGX の山を平らにする置き換えをして
// 積分する。pdf は igusa_sample の選び方（見える弧の上で射影の幅に比例して φ を選び、その点の法線で余弦か GGX の
// 可視法線から選ぶ）の、φ について積分した密度（拡散は閉じた式）
inline float3 igusa_eval1(thread const BsdfCtx& c, Surf sf, float3 wo, float3 wi, thread float& pdf) {
    pdf = 0.0f;
    float3 B = c.bg, N = c.n_out;
    float ox = dot(wo, B), oy = dot(wo, N), ix = dot(wi, B), iy = dot(wi, N);
    if (oy <= 1e-4f || iy <= 0.0f) return 0.0f;
    float po = atan2(ox, oy), pi2 = atan2(ix, iy);
    float lo = sqrt(ox * ox + oy * oy), li = sqrt(ix * ix + iy * iy);
    float2 ao = igusa_arc(po), ai = igusa_arc(pi2);
    float a = max(ao.x, ai.x), b = min(ao.y, ai.y);
    float3 h = normalize(wo + wi);
    float hx = dot(h, B), hy = dot(h, N);
    float lh2 = hx * hx + hy * hy;
    float ph = atan2(hx, hy);
    float al = c.ax;
    float3 f = 0.0f;
    float3 wsp = 0.0f;
    if (b > a) {
        // 拡散: ∫ (N·wi)(N·wo) dφ は閉じた式。スペキュラー層の残り（N·wo でゆっくり変わる）は弧の中央の N·wo で求める
        const float gx[4] = {-0.86113631f, -0.33998104f, 0.33998104f, 0.86113631f};
        const float gw[4] = {0.34785485f, 0.65214515f, 0.65214515f, 0.34785485f};
        float m = 0.5f * (a + b), r = 0.5f * (b - a), sd = 0.0f;
        float wdf;
        for (int k = 0; k < 4; k++) {
            float p = m + r * gx[k];
            float co = lo * cos(p - po), ci = li * cos(p - pi2);
            float3 ws;
            igusa_layer(c, sf, co, ws, wdf);
            sd += gw[k] * wdf * max(ci, 0.0f) * max(co, 0.0f);
        }
        f += max(sf.base, 0.0f) * (INV_PI * sd * r);
        // スペキュラーの重み（多重散乱の補正）は、ハイライトの中心の N·wo で求める
        igusa_layer(c, sf, lo * cos(clamp(ph, a, b) - po), wsp, wdf);
    }
    // スペキュラー: φ = φh + atan(β tan u) と置き換えて GGX の山を平らにし（β は α と、莖の法線を h に一番近づけたときの
    // tanθ_h から）、見える弧のうち N·h > 0 の範囲を、照らされる弧の端で 3 つまでに分けて各 6 点の Gauss-Legendre
    const float hx6[3] = {0.23861919f, 0.66120939f, 0.93246951f};
    const float hw6[3] = {0.46791393f, 0.36076157f, 0.17132449f};
    float t2 = (1.0f - lh2) / max(lh2, 1e-8f);
    float be = sqrt(al * al + t2);
    float v0 = max(ao.x, ph - 0.5f * PI), v1 = min(ao.y, ph + 0.5f * PI);
    float sph = sin(ph), cph = cos(ph);
    float se = 0.0f, sp = 0.0f;
    if (v1 > v0) {
        float ca = clamp(a, v0, v1), cb = clamp(max(a, b), v0, v1);
        float ub[4];
        float vv[4] = {v0, ca, cb, v1};
        for (int j = 0; j < 4; j++) ub[j] = atan(tan(clamp(vv[j] - ph, -0.5f * PI + 1e-5f, 0.5f * PI - 1e-5f)) / be);
        for (int j = 0; j < 3; j++) {
            if (ub[j + 1] - ub[j] <= 1e-7f) continue;
            bool lit = j == 1;
            float m = 0.5f * (ub[j] + ub[j + 1]), r = 0.5f * (ub[j + 1] - ub[j]);
            float e = 0.0f, q = 0.0f;
            for (int k = 0; k < 6; k++) {
                float uu = m + r * (k < 3 ? -hx6[2 - k] : hx6[k - 3]);
                float wk = hw6[k < 3 ? 2 - k : k - 3];
                float su = sin(uu), cu = cos(uu);
                // p = φh + δ、tanδ = β tan u（sin・cos は回転で求める）
                float q2 = cu * cu + be * be * su * su, rq = rsqrt(q2);
                float cd = cu * rq, sdl = be * su * rq;
                float jac = be / q2;
                float sn = sph * cd + cph * sdl, cs = cph * cd - sph * sdl;
                float co = ox * sn + oy * cs, ci = ix * sn + iy * cs, ch = hx * sn + hy * cs;
                if (co <= 0.0f || ch <= 0.0f) continue;
                float D = ggx_D(float3(sqrt(max(1.0f - ch * ch, 0.0f)), 0.0f, ch), al, al) * jac;
                float lmo = ggx_lambda(float3(sqrt(max(1.0f - co * co, 0.0f)), 0.0f, co), al, al);
                q += wk * D / (1.0f + lmo);
                if (lit && ci > 0.0f) e += wk * D / (1.0f + lmo + ggx_lambda(float3(sqrt(max(1.0f - ci * ci, 0.0f)), 0.0f, ci), al, al));
            }
            se += e * r;
            sp += q * r;
        }
    }
    float inv = 0.5f / oy;
    f += wsp * spec_fresnel(c, dot(h, wo)) * (0.25f * se);
    f *= inv;
    // pdf: 拡散は ∫ (N·wo)(N·wi) / π dφ を見える弧と N·wi > 0 の範囲で（閉じた式）
    float d0 = max(ao.x, pi2 - 0.5f * PI), d1 = min(ao.y, pi2 + 0.5f * PI);
    float pdd = 0.0f;
    if (d1 > d0) {
        float cd = cos(po - pi2);
        pdd = lo * li * (0.5f * (d1 - d0) * cd + 0.25f * (sin(2.0f * d1 - po - pi2) - sin(2.0f * d0 - po - pi2)));
    }
    pdf = inv * (c.p[L_DIFFUSE] * INV_PI * max(pdd, 0.0f) + c.p[L_SPEC] * 0.25f * sp);
    // MIS の pdf: 跳ね返ってから抜け出る向きの分を、層の法線のまわりの余弦で近似して混ぜる（サンプリングの重みは
    // 歩いた重みそのものなので、この pdf は MIS の重みにだけ効き、値は偏らない）
    pdf = 0.8f * pdf + 0.2f * iy * INV_PI;
    return f;
}

inline float3 igusa_eval_layer(thread const BsdfCtx& c, Surf sf, float3 wo, float3 wi, thread float& pdf) {
    float3 f = igusa_eval1(c, sf, wo, wi, pdf);
    if (!(pdf > 0.0f)) return f;
    float3 B = c.bg, N = c.n_out;
    float ox = dot(wo, B), oy = dot(wo, N);
    float po = atan2(ox, oy);
    float2 ao = igusa_arc(po), ai = igusa_arc(atan2(dot(wi, B), dot(wi, N)));
    uint rs = hash_u(as_type<uint>(wo.x) ^ hash_u(as_type<uint>(wo.y) ^ hash_u(as_type<uint>(wi.x) ^ hash_u(as_type<uint>(wi.z)))));
    float phi = po + asin(clamp(mix(sin(ao.x - po), sin(ao.y - po), ig_rnd(rs)), -1.0f, 1.0f));
    float3 w = wo, beta = 1.0f, fms = 0.0f;
    for (int k = 0; k < IG_WALK; k++) {
        float3 Np = cos(phi) * N + sin(phi) * B;
        float ul = ig_rnd(rs);
        float2 u2 = float2(ig_rnd(rs), ig_rnd(rs));
        float3 d = igusa_dir(c, Np, w, ul, u2);
        float pl;
        float3 fl = igusa_point(c, sf, Np, w, d, pl);
        if (!(pl > 0.0f) || max3(fl) <= 0.0f) break;
        beta *= fl / pl;
        float phi2;
        if (!igusa_hit(phi, dot(d, B), dot(d, N), phi2)) break;
        phi = phi2;
        w = -d;
        if (phi >= ai.x && phi <= ai.y) {
            float pd2;
            fms += beta * igusa_point(c, sf, cos(phi) * N + sin(phi) * B, w, wi, pd2);
        }
        if (k >= 2) {
            float q = min(max3(beta), 0.95f);
            if (ig_rnd(rs) >= q) break;
            beta /= q;
        }
    }
    return f + fms;
}

// い草の層のサンプリング: 見える弧の上で射影の幅に比例して莖の点 φ を選び（ローブを選んだ乱数の残りで）、その点の
// 法線で拡散なら余弦、スペキュラーなら GGX の可視法線から選ぶ。隣の莖に隠れる向きもそのまま評価する（値が 0 か小さい）
inline bool igusa_sample_layer(thread const BsdfCtx& c, Surf sf, float3 wo, float2 u, float ul,
                               thread float3& wi, thread float3& f, thread float& pdf, thread int& lobe) {
    float3 B = c.bg, N = c.n_out;
    float ox = dot(wo, B), oy = dot(wo, N);
    if (oy <= 1e-4f) return false;
    float po = atan2(ox, oy);
    float2 ao = igusa_arc(po);
    float pd = c.p[L_DIFFUSE];
    bool dif = ul < pd;
    lobe = dif ? L_DIFFUSE : L_SPEC;
    float uf = dif ? ul / max(pd, 1e-8f) : (ul - pd) / max(1.0f - pd, 1e-8f);
    float phi = po + asin(clamp(mix(sin(ao.x - po), sin(ao.y - po), saturate(uf)), -1.0f, 1.0f));
    uint rs = hash_u(as_type<uint>(u.x) ^ hash_u(as_type<uint>(u.y) ^ hash_u(as_type<uint>(ul))));
    float3 w = wo, beta = 1.0f, d = 0.0f;
    bool out = false;
    for (int k = 0; k < IG_WALK; k++) {
        float3 Np = cos(phi) * N + sin(phi) * B;
        // 1 回目はローブを選んだ乱数（dif）と u、2 回目からは作った乱数で選ぶ
        float ulk = k == 0 ? (dif ? 0.0f : 1.0f) : ig_rnd(rs);
        float2 uk = k == 0 ? u : float2(ig_rnd(rs), ig_rnd(rs));
        d = igusa_dir(c, Np, w, ulk, uk);
        float pl;
        float3 fl = igusa_point(c, sf, Np, w, d, pl);
        if (!(pl > 0.0f) || max3(fl) <= 0.0f) return false;
        beta *= fl / pl;
        float phi2;
        if (!igusa_hit(phi, dot(d, B), dot(d, N), phi2)) { out = true; break; }
        phi = phi2;
        w = -d;
        if (k >= 2) {
            float q = min(max3(beta), 0.95f);
            if (ig_rnd(rs) >= q) return false;
            beta /= q;
        }
    }
    if (!out || dot(d, N) <= 0.0f || dot(d, c.ng) <= 0.0f) return false;
    wi = d;
    igusa_eval1(c, sf, wo, wi, pdf);
    f = beta * pdf;
    return pdf > 0.0f && max3(f) > 0.0f;
}

// --- 織物の糸（段階 49） ---
// 糸は細い繊維の束で、上の層（接して並ぶ円柱。表面の反射と、どの向きにも散る拡散）に、色の付いた艶を足す: 繊維に入った光は、
// 並んだ繊維を何本か抜けても、繊維の軸との角度をほとんど変えないので、鏡の向きの円錐（wo と軸の角度 θ の反対側）へ広がりながら
// 出てくる。まわりの向き φ は、何本も抜けるうちにならされる。長さの向きは標準偏差 σ のガウス、φ は層の法線のまわりの余弦とする:
//   f = A g(θi + θo; σ) / (2 max(cosθo, cosθi)²)
// 対称で、∫ f cos ≤ A になる。cosθo = cosθi のところは Sadeghi ら（2013）の糸の体積散乱の式（(1 − kd) g / (cosθi + cosθr) / cosθd）と
// 同じ形（あちらの g は θh = (θi + θr)/2 の分布なので、σ = 2 γv）
inline float ori_cone(thread const BsdfCtx& c, float3 wo, float3 wi, thread float& pdf) {
    pdf = 0.0f;
    float iy = dot(wi, c.n_out);
    if (iy <= 0.0f || dot(wo, c.n_out) <= 0.0f) return 0.0f;
    float so = clamp(dot(wo, c.tg), -1.0f, 1.0f), si = clamp(dot(wi, c.tg), -1.0f, 1.0f);
    float co2 = max(1.0f - so * so, 1e-6f), ci2 = max(1.0f - si * si, 1e-6f);
    float d = (asin(so) + asin(si)) / c.wk;
    float g = exp(-0.5f * d * d) / (c.wk * 2.5066283f) * 0.5f * iy;
    pdf = g / ci2;
    return g / max(co2, ci2);
}

// 艶に掛ける色: ベースカラー × 割合 × 表面の反射の残り（見える弧の N·wo の、幅で重みを付けた平均で求める）
inline float3 ori_tint(thread const BsdfCtx& c, Surf sf, float3 wo) {
    float so = dot(wo, c.tg);
    float3 ws;
    float wdf;
    // 見える弧は wo の射影から −90° 〜 e（igusa_arc）。N·wo の平均は ∫cos² / ∫cos
    float e = asin(clamp(2.0f * cos(atan2(dot(wo, c.bg), dot(wo, c.n_out))) - 1.0f, -1.0f, 1.0f));
    float av = (0.5f * (0.5f * PI + e) + 0.25f * sin(2.0f * e)) / max(1.0f + sin(e), 1e-4f);
    igusa_layer(c, sf, clamp(av, 0.0f, 1.0f) * sqrt(max(1.0f - so * so, 0.0f)), ws, wdf);
    return max(sf.base, 0.0f) * (c.wd * wdf);
}

// まわりの糸の影: 糸に沿った前後と、幅の向きの左右で、まわりの糸が空を隠す高さ（仰角の tan。2 つずつ詰めて coat_alpha と
// sheen_r に入れてある）を、wi の方位で混ぜて、それより低い光を消す。消えた光の一部は、隣の糸で 1 回返ってから届く
inline float ori_pack(float2 v) { v = floor(saturate(v * 0.25f) * 4095.0f); return v.x * 4096.0f + v.y; }
inline float2 ori_unpack(float v) { float a = floor(v / 4096.0f); return float2(a, v - a * 4096.0f) * (4.0f / 4095.0f); }
inline float3 ori_shadow(thread const BsdfCtx& c, Surf sf, float3 base, float3 wi) {
    float3 n = c.nsm, A = normalize(c.tg - n * dot(n, c.tg)), C = cross(n, A);
    float a = dot(wi, A), b = dot(wi, C), z = dot(wi, n), r2 = a * a + b * b;
    if (r2 < 1e-8f) return 1.0f;
    float2 ha = ori_unpack(sf.coat_alpha), hc = ori_unpack(sf.sheen_r);
    float H = (a * a * (a > 0.0f ? ha.x : ha.y) + b * b * (b > 0.0f ? hc.x : hc.y)) / r2;
    if (H <= 0.0f) return 1.0f;
    float V = saturate((z / sqrt(r2) - H) / (0.1f + 0.4f * H) + 0.5f);
    return V + (1.0f - V) * ORI_BOUNCE * base;
}

inline float3 igusa_eval(thread const BsdfCtx& c, Surf sf, float3 wo, float3 wi, thread float& pdf) {
    if (!(FC_ORI && (sf.flags & SF_ORI) != 0u)) return igusa_eval_layer(c, sf, wo, wi, pdf);
    float pc;
    float3 sh = ori_shadow(c, sf, saturate(sf.base), wi);
    float3 f = ori_tint(c, sf, wo) * ori_cone(c, wo, wi, pc);
    sf.base *= c.ms;
    f += igusa_eval_layer(c, sf, wo, wi, pdf);
    pdf = mix(pdf, pc, c.mp);
    return f * sh;
}

// 艶と層のどちらかを選び、選んだ方の重みだけを返す（2 つの和の期待値が f）。pdf は両方を混ぜたもの（MIS の重みに使う）
inline bool igusa_sample(thread const BsdfCtx& c, Surf sf, float3 wo, float2 u, float ul,
                         thread float3& wi, thread float3& f, thread float& pdf, thread int& lobe) {
    if (!(FC_ORI && (sf.flags & SF_ORI) != 0u)) return igusa_sample_layer(c, sf, wo, u, ul, wi, f, pdf, lobe);
    float3 N = c.n_out, B = c.bg, tint = ori_tint(c, sf, wo), base = saturate(sf.base);
    sf.base *= c.ms;
    if (ul < c.mp) {
        if (dot(wo, N) <= 1e-4f) return false;
        float th = -asin(clamp(dot(wo, c.tg), -1.0f, 1.0f)) + c.wk * sqrt(-2.0f * log(max(1.0f - u.x, 1e-9f))) * cos(2.0f * PI * u.y);
        if (abs(th) >= 0.5f * PI - 1e-3f) return false;
        float sp = 2.0f * fract(ul / c.mp) - 1.0f, cp = sqrt(max(1.0f - sp * sp, 0.0f)), ct = cos(th);
        wi = normalize(c.tg * sin(th) + (B * sp + N * cp) * ct);
        if (dot(wi, N) <= 0.0f || dot(wi, c.ng) <= 0.0f) return false;
        float pc, pl;
        float fc = ori_cone(c, wo, wi, pc);
        if (!(pc > 0.0f)) return false;
        igusa_eval1(c, sf, wo, wi, pl);
        pdf = mix(pl, pc, c.mp);
        f = tint * ori_shadow(c, sf, base, wi) * (fc / (pc * c.mp) * pdf);
        lobe = L_DIFFUSE;
        return pdf > 0.0f && max3(f) > 0.0f;
    }
    if (!igusa_sample_layer(c, sf, wo, u, min((ul - c.mp) / (1.0f - c.mp), 0.99999994f), wi, f, pdf, lobe)) return false;
    float3 w = f / (pdf * (1.0f - c.mp));
    float pc;
    ori_cone(c, wo, wi, pc);
    pdf = mix(pdf, pc, c.mp);
    f = w * ori_shadow(c, sf, base, wi) * pdf;
    return pdf > 0.0f && max3(f) > 0.0f;
}

// 偏光（段階 121）: 評価の途中で足していく、wi の側の重み（強さ込み）。軸は散乱面に垂直な s
struct PolSum {
    float3 s;
    Pol q;               // wo の側（軸 s）
    float3 o1, o2, o3;   // wi の側（軸 s）
};
inline PolSum pol_begin(thread const BsdfCtx& c, float3 wo, float3 wi) {
    PolSum a;
    a.s = cross(wo, wi);
    float l = length(a.s);
    float3 x = pol_axis(-wo);
    a.s = l > 1e-6f ? a.s / l : x;
    a.q = c.pol;
    pol_rotate(a.q.q1, a.q.q2, wo, x, a.s);
    a.o1 = 0.0f; a.o2 = 0.0f; a.o3 = 0.0f;
    return a;
}
// ローブの値 f（偏りのない光での値）に、偏りの重みをかけて足す。m = (b, c, d) の成分ごとの値
inline float3 pol_lobe(thread PolSum& a, float3 f, float3 b, float3 c, float3 d) {
    a.o1 += f * (b + a.q.q1);
    a.o2 += f * (a.q.q2 * c - a.q.q3 * d);
    a.o3 += f * (a.q.q2 * d + a.q.q3 * c);
    return f * (1.0f + b * a.q.q1);
}
// 反射の (b, c, d)。film が真なら薄膜つき（位相のずれは表さず、b から決める）
inline float3 pol_film(float2 r) {
    float s = r.x + r.y;
    float b = s > 0.0f ? (r.x - r.y) / s : 0.0f;
    return float3(b, -sqrt(max(1.0f - b * b, 0.0f)), 0.0f);
}
__attribute__((noinline)) float3 pol_film_dielectric(thread const BsdfCtx& c, float film_ior, float eta, float cosi, float3 f,
                                                     thread PolSum& a) {
    float3 m[3];
    for (int i = 0; i < 3; i++) {
        float2 r;
        fresnel_iridescence(c.tab, i, false, c.film_t, film_ior, eta, 0.0f, -1.0f, cosi, c.lam[i], &r);
        m[i] = pol_film(r);
    }
    return pol_lobe(a, f, float3(m[0].x, m[1].x, m[2].x), float3(m[0].y, m[1].y, m[2].y), 0.0f);
}
// 誘電体の反射
inline float3 pol_dielectric(thread PolSum& a, float3 f, float eta, float cosi) {
    float T;
    float3 m = pol_refl(cosi, eta, 0.0f, T);
    return pol_lobe(a, f, m.x, m.y, m.z);
}
// 金属の反射。F82 の金属は、薄膜のとき（fresnel_film_f82）と同じく F0 と F82 から n, k を推定する
__attribute__((noinline)) float3 pol_metal(thread const BsdfCtx& c, Surf sf, float cosi, float3 f, thread PolSum& a) {
    bool film = c.film_t > THINFILM_THICKNESS_CUTOFF;
    if (c.metal_mode == 1u) return pol_lobe(a, f, 0.0f, -1.0f, 0.0f);   // 一定の色: 偏りを変えない鏡
    float3 n = max(sf.base, 0.0f), k = max(sf.spec_tint, 0.0f);
    float3 g = -1.0f;
    if (c.metal_mode == 0u) {
        float3 r = min(saturate(sf.base), 0.999f), sr = sqrt(r);
        g = fresnel_f82(1.0f / 7.0f, saturate(sf.base), metal_f82_B(sf));
        n = mix((1.0f + sr) / (1.0f - sr), (1.0f - r) / (1.0f + r), g);
        k = sqrt(max((r * (n + 1.0f) * (n + 1.0f) - (n - 1.0f) * (n - 1.0f)) / (1.0f - r), 0.0f));
    }
    float3 m[3];
    for (int i = 0; i < 3; i++) {
        float T;
        if (film) {
            float2 r;
            fresnel_iridescence(c.tab, i, true, c.film_t, c.film_ior, n[i], k[i], -1.0f, cosi, c.lam[i], &r);
            m[i] = pol_film(r);
        } else m[i] = pol_refl(cosi, n[i], k[i], T);
    }
    return pol_lobe(a, f, float3(m[0].x, m[1].x, m[2].x), float3(m[0].y, m[1].y, m[2].y), float3(m[0].z, m[1].z, m[2].z));
}
// 透明な層（屈折率 eta、法線 n）の下の拡散面から、向き wo へ抜ける光にかかる重み。中で偏りは消えるが、抜けるときに少し偏る
inline float3 pol_exit(thread const BsdfCtx& c, float eta, float3 wo) {
    float3 s = cross(wo, c.n);
    float l = length(s);
    if (eta == 1.0f || l < 1e-6f) return 1.0f;
    float3 q1 = c.pol.q1, q2 = c.pol.q2;
    pol_rotate(q1, q2, wo, pol_axis(-wo), s / l);
    return 1.0f + pol_trans(saturate(dot(c.n, wo)), eta) * q1;
}
// 拡散の上にある透明な層の屈折率（いちばん上のもの）
inline float pol_top(thread const BsdfCtx& c, Surf sf) {
    if (FC_NURE && (sf.flags & SF_NURE) != 0u) return sf.film_t > 0.5f ? NURE_IOR : c.eta_spec;
    if (is_yu(sf.flags)) return YU_N;
    return sf.coat_w > 0.5f ? sf.coat_ior : c.eta_spec;
}
// 層の下の拡散: 出るときの重みを掛け、入るときの偏りを足す
inline float3 pol_under(thread PolSum& a, thread const BsdfCtx& c, Surf sf, float3 wo, float3 wi, float3 f) {
    float eta = pol_top(c, sf);
    f *= pol_exit(c, eta, wo);
    float3 s = cross(c.n, wi);
    float l = length(s);
    if (eta == 1.0f || l < 1e-6f) return f;
    // 軸 s / l で偏った分を、散乱面の軸 a.s で測る
    float3 q1 = f * pol_trans(saturate(dot(c.n, wi)), eta), q2 = 0.0f;
    pol_rotate(q1, q2, -wi, s / l, a.s);
    a.o1 += q1;
    a.o2 += q2;
    return f;
}
inline Pol pol_end(PolSum a, float3 f, float3 wi) {
    float3 q1 = a.o1, q2 = a.o2;
    pol_rotate(q1, q2, -wi, a.s, pol_axis(wi));
    float3 r = 1.0f / max(f, 1e-20f);
    return Pol{q1 * r, q2 * r, a.o3 * r};
}

// 評価: f（各ローブの法線との cos 項を含む。拡散・シーンは nd、ほかは n）と混合 pdf
// slobe: BSDF サンプリングで選んだローブ（-1 = 光源サンプリングなどの評価）
inline float3 bsdf_eval(thread const BsdfCtx& c, Surf sf, float3 wo_w, float3 wi_w, thread float& pdf, int slobe = -1,
                        thread Pol* po = nullptr) {
    if (FC_POL && po != nullptr) *po = pol_zero();
    if (FC_EXT && (sf.flags & SF_IGUSA) != 0u) return igusa_eval(c, sf, wo_w, wi_w, pdf);
    // 偏光（段階 121）: 光源の評価（po なし）で、重みに偏りがなければ、偏りのない計算と同じ
    bool pol = FC_POL && c.pol_on && (po != nullptr || any(c.pol.q1 != 0.0f) || any(c.pol.q2 != 0.0f));
    PolSum pa;
    if (pol) pa = pol_begin(c, wo_w, wi_w);
    float3 f = 0.0f;
    pdf = 0.0f;
    bool nure = FC_NURE && (sf.flags & SF_NURE) != 0u;
    if (nure) { sf.base = c.mg.xyz; sf.coat_w = sf.film_t; sf.coat_tint = 1.0f; }
    // Cycles と同じく、評価では幾何法線を見ない（なめらかな法線の側だけで決め、幾何の面の裏へ光が漏れるのを許す。
    // 影の境目の近くの光は、影の光線と Shadow Terminator の Geometry Offset で決まる）。幾何法線との整合は
    // サンプリングの側でだけ確かめる（bsdf_microfacet.h の注釈と同じ。段階 29）
    // Cycles の bump_shadowing_term: なめらかな法線から見て wi と BSDF の法線が逆の側なら捨てる。評価ではすべての
    // ローブ、サンプリングでは選んだローブが拡散のときだけ（選んだ光沢・ガラスはそのまま）
    bool on_d = true, on_s = true, on_m = true, on_c = true, on_g = true;
    float gd = 1.0f;   // 拡散（拡散・シーン）に掛ける遮蔽の項
    float cNsI = dot(c.nsm, wi_w);
    if (c.bumped && cNsI * dot(c.nsm, c.n) * dot(c.n, wi_w) < 0.0f) {
        on_s = slobe == L_SPEC; on_m = slobe == L_METAL; on_c = slobe == L_COAT; on_g = slobe == L_GLASS;
    }
    if (c.bumped_d) {
        if (cNsI * dot(c.nsm, c.nd) * dot(c.nd, wi_w) < 0.0f) {
            on_d = false;
        } else if (c.bump_a2 >= 0.0f) {
            float ci = abs(cNsI);
            if (ci < 1e-6f) on_d = false;
            else if (ci < 1.0f) gd = 1.0f / (1.0f + 0.5f * (sqrt(1.0f + c.bump_a2 * (1.0f / (ci * ci) - 1.0f)) - 1.0f));
        }
    }
    // Shadow Terminator の Shading Offset（Cycles はクロージャごとに、その法線と光の向きの余弦で掛ける）
    float sh_n = 1.0f, sh_g = 1.0f;
    if (c.term_f > 1.0f) {
        gd *= shift_cos_in(dot(c.nd, wi_w), c.term_f);
        sh_n = shift_cos_in(dot(c.n, wi_w), c.term_f);
        sh_g = shift_cos_in(dot(c.n_out, wi_w), c.term_f);
    }

    // 拡散（法線 nd。Cycles の拡散は見る向きを問わず、光の向きが nd の表にあれば評価する）。
    // 拡散透過（段階 31）は光の向きが nd の裏にあれば、その色で評価する（Cycles の bsdf_translucent_eval と同じ式）。
    // Cycles は拡散と Translucent を別のクロージャにして両方を足すが、ここでは 1 つのローブの表と裏にして、
    // 当たるたびにどちらかを選び捨てない（障子の和紙で、選ばなかった側の光を落とす分のノイズがなくなる）
    if (c.p[L_DIFFUSE] > 0.0f && on_d) {
        float nl = dot(c.nd, wi_w), nv = dot(c.nd, wo_w);
        if (nl > 0.0f && (c.on_b <= 0.0f || nv > 0.0f)) {
            if (is_yuki(sf.flags)) {
                f += gd * nl * INV_PI * yuki_eval(c, wo_w, wi_w);
            } else if (c.on_b > 0.0f) {
                // Oren-Nayar（Fujii）と多重散乱の項
                float t = dot(wi_w, wo_w) - nl * nv;
                if (t > 0.0f) t /= max(nl, nv) + 1.17549435e-38f;
                float El = c.on_a * PI + c.on_b * oren_nayar_G(nl);
                f += gd * nl * c.w[L_DIFFUSE] * sf.base * (float3(c.on_a + c.on_b * t) + c.on_ms * (1.0f - El));
            } else {
                f += gd * nl * c.w[L_DIFFUSE] * sf.base * INV_PI;
            }
            if (nure && sf.film_t > 0.0f) f += gd * nl * INV_PI * c.mT * (1.0f - fresnel_dielectric(max(dot(c.n, wi_w), 0.0f), NURE_IOR));
            if (is_yu(sf.flags)) {
                float ci = max(dot(c.n, wi_w), 0.0f);
                float3 L = yu_lag(sqrt(1.0f - (1.0f - ci * ci) / (YU_N * YU_N)));
                float3 Ti = 1.0f - fresnel_dielectric(ci, YU_N);
                if (IS_FE(sf)) fe_film(c.wd, fe_lam(c), ci, Ti);
                f += gd * nl * INV_PI * Ti * exp(L.x * c.mT + L.y * c.glass_w + L.z * c.on_ms);
            }
            if (is_uru(sf.flags)) {
                float ti, ci = max(dot(c.n, wi_w), 0.0f);
                ita_in(c, wi_w, ci, ti);
                f += gd * nl * INV_PI * c.mT * (1.0f - fresnel_dielectric(ci, c.ms)) * uru_T(c, c.wd / max(ti, 1e-3f));
            }
            pdf += c.p[L_DIFFUSE] * (1.0f - c.dt_p) * nl * INV_PI;
        } else if (nl < 0.0f && c.dt_p > 0.0f) {
            if (c.wd > 0.0f) {
                // 和紙（段階 33）: 拡散の透過（1 − wd）と、wo からまっすぐ抜ける向きのまわりの狭いローブ（wd）
                float pv = vmf_pdf(c.wk, wi_w, -wo_w);
                f += gd * c.w[L_DIFFUSE] * surf_dtrans(sf) * ((1.0f - c.wd) * (-nl) * INV_PI + c.wd * pv);
                pdf += c.p[L_DIFFUSE] * c.dt_p * ((1.0f - c.wd) * (-nl) * INV_PI + c.wd * pv);
            } else {
                f += gd * (-nl) * c.w[L_DIFFUSE] * surf_dtrans(sf) * INV_PI;
                pdf += c.p[L_DIFFUSE] * c.dt_p * (-nl) * INV_PI;
            }
        }
    }

    if (is_raden(sf.flags)) {     // 貝の地: 層を入るときと出るときに抜けた光だけ
        float ti;
        f *= c.mT * (1.0f - raden_R(c, dot(ita_in(c, wi_w, max(dot(c.n, wi_w), 0.0f), ti), c.mg.xyz)));
    }

    if (pol && dot(c.n, wi_w) > 0.0f) f = pol_under(pa, c, sf, wo_w, wi_w, f);

    // 不透明ローブ
    float3 wo = to_local(wo_w, c.t, c.b, c.n);
    float3 wi = to_local(wi_w, c.t, c.b, c.n);
    if (wi.z > 0.0f && wo.z > 0.0f) {
        float3 h = normalize(wo + wi);
        float hov = max(dot(h, wo), 0.0f);
        bool use_s = c.p[L_SPEC] > 0.0f && on_s, use_m = c.p[L_METAL] > 0.0f && on_m;
        if (use_s || use_m) {
            float D = ggx_D(h, c.ax, c.ay), G = ggx_G(wo, wi, c.ax, c.ay);
            float spec_pdf = ggx_Dv(wo, h, c.ax, c.ay) / (4.0f * max(hov, 1e-6f));
            float base_term = D * G / (4.0f * wo.z);
            if (use_s) {
                float3 F;
                if (IS_FE(sf)) {
                    float3 l3 = fe_lam(c), T;
                    F = c.w[L_SPEC] * fe_film(c.wd, l3, hov, T) * exp(-fe_g(c, l3, wo.z, wi.z));
                } else F = c.spec_w * spec_fresnel(c, hov);
                if (pol) {
                    float eta = is_yu(sf.flags) ? YU_N : c.eta_spec;
                    f += c.film_t > THINFILM_THICKNESS_CUTOFF ? pol_film_dielectric(c, c.film_ior, eta, hov, sh_n * F * base_term, pa)
                                                              : pol_dielectric(pa, sh_n * F * base_term, eta, hov);
                } else
                f += sh_n * F * base_term;
                pdf += c.p[L_SPEC] * spec_pdf;
            }
            if (use_m && pol) { f += pol_metal(c, sf, hov, sh_n * c.metal_w * metal_fresnel(c, sf, hov) * base_term, pa); pdf += c.p[L_METAL] * spec_pdf; }
            else if (use_m) { f += sh_n * c.metal_w * metal_fresnel(c, sf, hov) * base_term; pdf += c.p[L_METAL] * spec_pdf; }
        }
        if (c.p[L_COAT] > 0.0f && on_c) {
            float a = sf.coat_alpha;
            float D = ggx_D(h, a, a), G = ggx_G(wo, wi, a, a);
            float F = fresnel_dielectric(hov, sf.coat_ior);
            if (pol) f += pol_dielectric(pa, sh_n * sf.coat_w * F * D * G / (4.0f * wo.z), sf.coat_ior, hov);
            else
            f += sh_n * sf.coat_w * F * D * G / (4.0f * wo.z);
            pdf += c.p[L_COAT] * ggx_Dv(wo, h, a, a) / (4.0f * max(hov, 1e-6f));
        }
    }
    // コートの下の色付け
    f *= mix(float3(1.0f), sf.coat_tint, sf.coat_w);
    if (pol) {
        float3 k = mix(float3(1.0f), sf.coat_tint, sf.coat_w);
        pa.o1 *= k; pa.o2 *= k; pa.o3 *= k;
    }
    // シーン（LTC。法線は拡散と同じ nd）
    if (c.p[L_SHEEN] > 0.0f && on_d) {
        float3 st, sb;
        sheen_frame(c.nd, wo_w, st, sb);
        float3 lo = to_local(wi_w, st, sb, c.nd);
        if (lo.z > 0.0f) {
            float a = c.sheen_a, b = c.sheen_b;
            float len2 = sqr(a * lo.x + b * lo.z) + sqr(a * lo.y) + sqr(lo.z);
            float val = INV_PI * sqr(a / len2);
            f += gd * lo.z * c.sheen_w * val;
            pdf += c.p[L_SHEEN] * val * lo.z;
        }
    }

    // ガラス（GGX 誘電体 BSDF, Walter 2007 / PBRT v4）
    if (c.p[L_GLASS] > 0.0f && on_g) {
        float3 go = to_local(wo_w, c.tg, c.bg, c.n_out);
        float3 gi = to_local(wi_w, c.tg, c.bg, c.n_out);
        float ax = c.ax, ay = c.ay;
        float co = go.z, ci = gi.z;
        if (co != 0.0f && ci != 0.0f) {
            bool reflect = co * ci > 0.0f;
            float etap = reflect ? 1.0f : (co > 0.0f ? c.eta : 1.0f / c.eta);
            float3 wm = normalize(gi * etap + go);
            if (wm.z < 0.0f) wm = -wm;
            // 屈折で微小面の表裏が wo・wi と合わない（物理的にはありえない）組み合わせも、Cycles の
            // bsdf_microfacet_eval と同じく捨てずに評価する。サンプリングでは出ないので、光源サンプリングの
            // 分だけ明るくなる（浅い角度から見た粗いガラスで効く）。フレネルの η の向きも Cycles と同じく
            // wo の側で決める
            if (all(isfinite(wm))) {
                float cos_hm = abs(dot(go, wm));
                float3 Rc, Tc;
                glass_coeff(c, sf, co > 0.0f ? cos_hm : -cos_hm, Rc, Tc);
                float pr = (Rc.x + Rc.y + Rc.z) / max(Rc.x + Rc.y + Rc.z + Tc.x + Tc.y + Tc.z, 1e-12f);
                if (reflect) {
                    float val = ggx_D(wm, ax, ay) * ggx_G(go, gi, ax, ay) / abs(4.0f * ci * co);
                    if (pol) {
                        float3 fg = sh_g * c.glass_w * Rc * val * abs(dot(wi_w, c.n));
                        float e = co > 0.0f ? c.eta : 1.0f / c.eta;
                        f += c.film_t > THINFILM_THICKNESS_CUTOFF ? pol_film_dielectric(c, co > 0.0f ? c.film_ior : c.film_ior / c.eta, e, cos_hm, fg, pa)
                                                                  : pol_dielectric(pa, fg, e, cos_hm);
                    } else
                    f += sh_g * c.glass_w * Rc * val * abs(dot(wi_w, c.n));
                    pdf += c.p[L_GLASS] * ggx_Dv(go, wm, ax, ay) / (4.0f * abs(dot(go, wm))) * pr;
                } else {
                    float denom = sqr(dot(gi, wm) + dot(go, wm) / etap) * ci * co;
                    float val = ggx_D(wm, ax, ay) * ggx_G(go, gi, ax, ay) * abs(dot(gi, wm) * dot(go, wm) / denom);
                    // Cycles と同じく η² で割らない（入って出るパスでは打ち消し合うので平均は同じ。1 サンプルの値の分布が Cycles とそろい、クランプのかかり方も同じになる）
                    if (pol) {
                        // 屈折: 位相のずれはなく、s と p の透過率の差だけ（Refraction ノードは差もなし）
                        float b = (sf.flags & SF_REFR_ONLY) != 0u ? 0.0f : pol_trans(cos_hm, co > 0.0f ? c.eta : 1.0f / c.eta);
                        f += pol_lobe(pa, sh_g * c.glass_w * Tc * val * abs(dot(wi_w, c.n)), b, sqrt(max(1.0f - b * b, 0.0f)), 0.0f);
                    } else
                    f += sh_g * c.glass_w * Tc * val * abs(dot(wi_w, c.n));
                    float dwm = abs(dot(gi, wm)) / sqr(dot(gi, wm) + dot(go, wm) / etap);
                    pdf += c.p[L_GLASS] * ggx_Dv(go, wm, ax, ay) * dwm * (1.0f - pr);
                }
            }
        }
    }
    // 唐紙（段階 38）: 下の面に雲母の層の行きと帰りの透過を掛け、層の反射を足す
    if (FC_KARA && c.mt > 0.0f) {
        float3 ko = to_local(wo_w, c.t, c.b, c.n), ki = to_local(wi_w, c.t, c.b, c.n);
        float3 mk = c.mT * (1.0f - mica_E(c.tab, max(ki.z, 0.0f), c.mt, c.ms));
        f *= mk;
        if (pol) { pa.o1 *= mk; pa.o2 *= mk; pa.o3 *= mk; }
        float pm;
        f += sh_n * mica_eval(c, ko, ki, pm);
        pdf = mix(pdf, pm, c.mp);
    }
    // 磨いた板・藁（段階 40）: 面の下の繊維の反射を足す
    if (FC_ITA && (sf.flags & SF_ITA) != 0u && c.mp > 0.0f) {
        float pf;
        f += sh_n * ita_eval(c, wo_w, wi_w, pf);
        pdf = mix(pdf, pf, c.mp);
    }
    // 螺鈿（段階 45）: 貝の層の反射を足す
    if (is_raden(sf.flags)) {
        float pf;
        f += sh_n * raden_eval(c, wo_w, wi_w, pf);
        pdf = mix(pdf, pf, c.mp);
    }
    // 蒔絵（段階 46）: 沈んだ粉の反射を足す
    if (is_uru_g(sf.flags)) {
        float pf;
        f += sh_n * uru_eval(c, wo_w, wi_w, pf);
        pdf = mix(pdf, pf, c.mp);
    }
    // 油滴（段階 51）: シワの回折を足す
    if (IS_FE(sf) && c.mp > 0.0f) {
        float pf;
        f += sh_n * c.w[L_SPEC] * fe_ring(c, wo_w, wi_w, pf);
        pdf = mix(pdf, pf, c.mp);
    }
    if (pol && po != nullptr) *po = pol_end(pa, f, wi_w);
    return f;
}

// サンプリング: 方向を返す。lobe に種類、pdf に混合 pdf、f に評価値
inline bool bsdf_sample(thread const BsdfCtx& c, Surf sf, float3 wo_w, float2 u, float ul,
                        thread float3& wi_w, thread float3& f, thread float& pdf, thread int& lobe, thread Pol* po = nullptr) {
    if (FC_POL && po != nullptr) *po = pol_zero();
    if (FC_EXT && (sf.flags & SF_IGUSA) != 0u) return igusa_sample(c, sf, wo_w, u, ul, wi_w, f, pdf, lobe);
    // 唐紙（段階 38）: 雲母の層の反射を確率 mp で選ぶ。残りは乱数を伸ばして下の面のローブを選ぶ
    if (FC_KARA && c.mt > 0.0f) {
        if (ul < c.mp) {
            float3 ki = mica_sample(c, to_local(wo_w, c.t, c.b, c.n), u, ul / c.mp);
            if (ki.z <= 0.0f) return false;
            wi_w = normalize(to_world(ki, c.t, c.b, c.n));
            if (dot(wi_w, c.ng) <= 0.0f) return false;
            lobe = L_SPEC;
            f = bsdf_eval(c, sf, wo_w, wi_w, pdf, lobe, po);
            return pdf > 0.0f && max3(f) > 0.0f;
        }
        ul = min((ul - c.mp) / (1.0f - c.mp), 0.99999994f);
    }
    // 磨いた板・藁（段階 40）: 繊維の反射も同じように選ぶ
    if (FC_ITA && (sf.flags & SF_ITA) != 0u && c.mp > 0.0f) {
        if (ul < c.mp) {
            if (!ita_sample(c, wo_w, u, ul / c.mp, wi_w) || dot(wi_w, c.ng) <= 0.0f) return false;
            lobe = L_SPEC;
            f = bsdf_eval(c, sf, wo_w, wi_w, pdf, lobe, po);
            return pdf > 0.0f && max3(f) > 0.0f;
        }
        ul = min((ul - c.mp) / (1.0f - c.mp), 0.99999994f);
    }
    // 螺鈿（段階 45）の貝の層・蒔絵（段階 46）の沈んだ粉の反射も同じように選ぶ
    if (is_raden(sf.flags) || is_uru_g(sf.flags)) {
        if (ul < c.mp) {
            if (!raden_sample(c, wo_w, u, wi_w) || dot(wi_w, c.ng) <= 0.0f) return false;
            lobe = L_SPEC;
            f = bsdf_eval(c, sf, wo_w, wi_w, pdf, lobe, po);
            return pdf > 0.0f && max3(f) > 0.0f;
        }
        ul = min((ul - c.mp) / (1.0f - c.mp), 0.99999994f);
    }
    // 油滴（段階 51）のシワの回折
    if (IS_FE(sf) && c.mp > 0.0f) {
        if (ul < c.mp) {
            if (!fe_sample(c, wo_w, u, ul / c.mp, wi_w) || dot(wi_w, c.ng) <= 0.0f) return false;
            lobe = L_SPEC;
            f = bsdf_eval(c, sf, wo_w, wi_w, pdf, lobe, po);
            return pdf > 0.0f && max3(f) > 0.0f;
        }
        ul = min((ul - c.mp) / (1.0f - c.mp), 0.99999994f);
    }
    // ローブ選択
    float acc = 0.0f;
    lobe = L_DIFFUSE;
    for (int i = 0; i < NLOBE; i++) {
        acc += c.p[i];
        if (ul < acc) { lobe = i; break; }
        if (i == NLOBE - 1) lobe = NLOBE - 1;
    }
    while (c.p[lobe] <= 0.0f && lobe > 0) lobe--;
    // サブサーフェス: 方向は呼び出し側のランダムウォークで決める
    if (lobe == L_SSS) { wi_w = -c.n; f = 0.0f; pdf = 1.0f; return true; }

    if (lobe == L_GLASS) {
        float3 go = to_local(wo_w, c.tg, c.bg, c.n_out);
        if (go.z == 0.0f) return false;
        float3 wm = ggx_sample_vndf(go, c.ax, c.ay, u);
        float3 Rc, Tc;
        glass_coeff(c, sf, dot(go, wm), Rc, Tc);
        float pr = (Rc.x + Rc.y + Rc.z) / max(Rc.x + Rc.y + Rc.z + Tc.x + Tc.y + Tc.z, 1e-12f);
        // ul をローブ内で再利用して反射/屈折を選ぶ
        float lo = acc - c.p[L_GLASS];
        float uu = (ul - lo) / max(c.p[L_GLASS], 1e-8f);
        float3 gi;
        if (uu < pr) {
            gi = reflect(-go, wm);
            if (gi.z * go.z <= 0.0f) return false;
        } else {
            float etap;
            if (!refract_dir(go, wm, c.eta, gi, etap)) return false;
            if (gi.z * go.z >= 0.0f) return false;
        }
        wi_w = normalize(to_world(gi, c.tg, c.bg, c.n_out));
    } else if (lobe == L_SHEEN) {
        float2 d = sample_disk(u);
        float z = sqrt(max(0.0f, 1.0f - dot(d, d)));
        float3 lo = normalize(float3(d.x - z * c.sheen_b, d.y, z * c.sheen_a));
        float3 st, sb;
        sheen_frame(c.nd, wo_w, st, sb);
        wi_w = normalize(to_world(lo, st, sb, c.nd));
        if (dot(wi_w, c.nd) <= 0.0f) return false;
    } else if (lobe == L_DIFFUSE) {
        // 拡散は nd のまわりの余弦分布。拡散透過は確率 dt_p で −nd のまわり（ローブを選んだ乱数の残りで選ぶ）
        float3 nd = c.nd;
        float ur = ul / max(c.p[L_DIFFUSE], 1e-8f);
        bool back = c.dt_p > 0.0f && ur < c.dt_p;
        if (back) nd = -nd;
        if (back && c.wd > 0.0f && ur < c.dt_p * c.wd) {
            // 和紙のまっすぐ抜ける成分（段階 33）
            wi_w = vmf_sample(-wo_w, c.wk, u);
        } else {
            float2 d = sample_disk(u);
            float3 dt, db;
            make_frame(nd, dt, db);
            wi_w = normalize(to_world(float3(d, sqrt(max(0.0f, 1.0f - dot(d, d)))), dt, db, nd));
        }
        if (dot(wi_w, nd) <= 0.0f) return false;
    } else {
        float3 wo = to_local(wo_w, c.t, c.b, c.n);
        float3 wi;
        {
            float3 h = lobe == L_COAT ? ggx_sample_vndf(wo, sf.coat_alpha, u) : ggx_sample_vndf(wo, c.ax, c.ay, u);
            wi = reflect(-wo, h);
        }
        if (wi.z <= 0.0f) return false;
        wi_w = normalize(to_world(wi, c.t, c.b, c.n));
    }
    // 幾何法線との整合（Cycles の各 BSDF の sample と同じ）: 屈折なら幾何の面の裏、反射なら表に出る向きだけ
    bool refract = (lobe == L_GLASS && dot(wi_w, c.n_out) * dot(wo_w, c.n_out) < 0.0f) || (lobe == L_DIFFUSE && dot(wi_w, c.nd) < 0.0f);
    if ((dot(wi_w, c.ng) < 0.0f) != refract) return false;
    f = bsdf_eval(c, sf, wo_w, wi_w, pdf, lobe, po);
    return pdf > 0.0f && max3(f) > 0.0f;
}

// ---------------------------------------------------------------------------
// 交差
// ---------------------------------------------------------------------------
// Inst = false（BLAS を直接たどる版）ではインスタンスは単位行列なので変換を省く
template <bool Inst>
inline float3 xf_point(INST_AS GInstance& I, float3 p) {
    if (!Inst) return p;
    float4 q = float4(p, 1.0f);
    return float3(dot(I.m0, q), dot(I.m1, q), dot(I.m2, q));
}
template <bool Inst>
inline float3 xf_dir(INST_AS GInstance& I, float3 v) {
    if (!Inst) return v;
    return float3(dot(I.m0.xyz, v), dot(I.m1.xyz, v), dot(I.m2.xyz, v));
}
template <bool Inst>
inline float3 xf_normal(INST_AS GInstance& I, float3 n) {
    if (!Inst) return n;
    return float3(dot(I.n0.xyz, n), dot(I.n1.xyz, n), dot(I.n2.xyz, n));
}

// 三角形から出る光線の原点を、幾何法線の向きへ離す距離。
// 当たった点（重心座標で頂点を混ぜたもの）と交差判定の誤差は、どちらも「三角形の頂点の座標の大きさ × 2^-24」に比例する。
// M3 Max で測ると、ふつうの形の三角形では 3〜6 倍で自分に当たらなくなるので、8 倍にする。インスタンスでは、光線を形状の座標へ
// 移すときの誤差も入るので、平行移動と動かす前の大きさも見る。
// 細長い三角形（長さ L・幅 W）では重心座標の誤差で L²/W × 2^-24 に比例する誤差が加わる（5 m × 1 mm で 0.4 mm）が、これは
// 自分の三角形に当たるときだけ効くので、離す距離には入れず、自分の三角形を飛ばして防ぐ（trace_from）
constant float TRI_EPS = 8.0f / 16777216.0f;
template <bool Inst>
inline float tri_eps(INST_AS GInstance& I, float3 p0, float3 p1, float3 p2) {
    float3 m = max(max(abs(p0), abs(p1)), abs(p2));
    if (Inst) {
        // 平行移動 T と、動かす前の大きさ |p − T| も途中の計算に出てくる
        float3 T = float3(I.m0.w, I.m1.w, I.m2.w);
        m = max(m, max(abs(T), max(max(abs(p0 - T), abs(p1 - T)), abs(p2 - T))));
    }
    return TRI_EPS * max3(m);
}
template <bool Inst>
inline float tri_eps(constant Scene& s, uint inst, uint t TM_PARAM) {
    INST_REF(I, s, inst, tm);
    device const GMesh& M = s.meshes[I.info.x];
    return tri_eps<Inst>(I, xf_point<Inst>(I, VPOS(M, 3 * t, tm)), xf_point<Inst>(I, VPOS(M, 3 * t + 1, tm)),
                         xf_point<Inst>(I, VPOS(M, 3 * t + 2, tm)));
}

// 光線の出発点と、出発した三角形（インスタンス, 三角形）。平らな三角形から出た光線がその三角形に当たり直すことはないので、
// 当たったら計算誤差とみなして飛ばす。面から出るのでなければ NO_TRI
constant uint2 NO_TRI = uint2(0xffffffffu);
struct RayOrg {
    float3 p;
    uint2  self;
};
inline RayOrg org_free(float3 p) { return RayOrg{p, NO_TRI}; }
// 当たった点から、n（幾何法線の表か裏）の側へ出る
inline RayOrg org_from(thread const Hit& h, float3 n) { return RayOrg{h.p + n * h.eps, uint2(h.inst, h.tri)}; }
// 当たった点から、向き d へ抜ける
inline RayOrg org_through(thread const Hit& h, float3 d) { return org_from(h, dot(d, h.ng) > 0.0f ? h.ng : -h.ng); }

// インスタンスの三角形のマテリアル番号
inline uint tri_material(constant Scene& s, INST_AS GInstance& I, device const GMesh& M, uint t) {
    uint sl = min(M.slot[t], I.info.z - 1u);
    return s.slot_mat[I.info.y + sl];
}

// 発光三角形として選ばれる確率（面積あたり）
inline float emit_pdf_of(constant Scene& s, uint i, uint t) {
    device const GInstance& I = s.insts[i];
    return I.emit.x == 0xffffffffu ? 0.0f : s.emit_pdf[I.emit.x + t];
}
#ifdef MB
// 発光三角形を選ぶ確率の表は、動かす前の置き方の面積で作ってあるので、選ぶ確率 = emit_pdf × この面積
template <bool Inst>
inline float tri_area_ref(constant Scene& s, uint i, uint t) {
    GInstance I = s.insts[i];
    device const GMesh& M = s.meshes[I.info.x];
    float3 a = xf_point<Inst>(I, float3(M.pos[3 * t]));
    return 0.5f * length(cross(xf_point<Inst>(I, float3(M.pos[3 * t + 1])) - a, xf_point<Inst>(I, float3(M.pos[3 * t + 2])) - a));
}
#endif

template <bool Inst>
inline Hit make_hit(constant Scene& s, uint inst, uint t, float2 b TM_PARAM) {
    Hit h;
    TM_SET(h.tm, tm);
    INST_REF(I, s, inst, tm);
    device const GMesh& M = s.meshes[I.info.x];
    h.inst = inst;
    h.tri = t;
    h.mat = tri_material(s, I, M, t);
    h.leaf = h.mat;
    h.bary = b;
    float w0 = 1.0f - b.x - b.y;
    float3 p0 = xf_point<Inst>(I, VPOS(M, 3 * t, tm));
    float3 p1 = xf_point<Inst>(I, VPOS(M, 3 * t + 1, tm));
    float3 p2 = xf_point<Inst>(I, VPOS(M, 3 * t + 2, tm));
    h.p = p0 * w0 + p1 * b.x + p2 * b.y;
    // 鏡像のインスタンスは三角形の向きが裏返るので戻す
    float3 ng = cross(p1 - p0, p2 - p0);
    if (Inst && (I.info.w & 1u) != 0u) ng = -ng;
    h.eps = tri_eps<Inst>(I, p0, p1, p2);
    float ln = length(ng);
    h.ng = ln > 0.0f ? ng / ln : float3(0.0f, 0.0f, 1.0f);
    float3 n = xf_normal<Inst>(I, VNRM(M, 3 * t, tm) * w0 + VNRM(M, 3 * t + 1, tm) * b.x + VNRM(M, 3 * t + 2, tm) * b.y);
    float lnn = length(n);
    h.ns = lnn > 0.0f ? n / lnn : h.ng;
    h.nsm = h.ns;
    h.uv = M.uv[3 * t] * w0 + M.uv[3 * t + 1] * b.x + M.uv[3 * t + 2] * b.y;
    // 角ごとの接線（MikkTSpace）と向きの符号を重心座標で補間する（Cycles と同じく符号も補間）
    // 接線を使うのはノーマルマップとノードプログラムだけなので、そのときだけ求める
    device const GMaterial& gm = s.mats[h.mat];
    if (gm.tex1.y >= 0 || (FC_NODES && gm.prog.y > 0u) || (FC_MIX && gm.mix.y > 0u)) {
        float4 tl = M.tan[3 * t] * w0 + M.tan[3 * t + 1] * b.x + M.tan[3 * t + 2] * b.y;
        float3 tw = xf_dir<Inst>(I, tl.xyz);
        float lt = length(tw);
        // 鏡像のインスタンスでは cross(N, T) が逆向きになるので符号も裏返す
        float sg = (Inst && (I.info.w & 1u) != 0u) ? -tl.w : tl.w;
        h.tangent = float4(lt > 0.0f ? tw / lt : float3(1.0f, 0.0f, 0.0f), sg);
    } else {
        h.tangent = float4(1.0f, 0.0f, 0.0f, 1.0f);
    }
    return h;
}

inline void apply_normal_map(constant Scene& s, thread Hit& h) {
    GMaterial m = s.mats[h.leaf];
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
    TM_SET(C.tm, h.tm);
    INST_REF(I, s, h.inst, h.tm);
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
    C.inst = h.inst; C.mesh = I.info.x; C.tri = h.tri; C.xf = Inst ? 1u : 0u;
    C.foot = pi.foot;
    C.bary = h.bary; C.dbx = 0.0f; C.dby = 0.0f;
    if (bump_fw > 0.0f) {
        // Cycles と同じく幾何法線の接平面に広がりの大きさの微分を作り、フィルタ幅だけずらす
        float3 a, b;
        orthonormals_c(C.Ng, a, b);
        float d = max(pi.foot, 1e-6f) * bump_fw;
        C.dPdx = a * d; C.dPdy = b * d;
        // UV の微分: 三角形の辺から位置のずれを UV のずれにする
        uint t = h.tri;
        float3 p0 = xf_point<Inst>(I, VPOS(M, 3 * t, h.tm));
        float3 e1 = xf_point<Inst>(I, VPOS(M, 3 * t + 1, h.tm)) - p0;
        float3 e2 = xf_point<Inst>(I, VPOS(M, 3 * t + 2, h.tm)) - p0;
        float2 t1 = M.uv[3 * t + 1] - M.uv[3 * t], t2 = M.uv[3 * t + 2] - M.uv[3 * t];
        float a11 = dot(e1, e1), a12 = dot(e1, e2), a22 = dot(e2, e2);
        float det = a11 * a22 - a12 * a12;
        if (abs(det) > 1e-30f) {
            float inv = 1.0f / det;
            // 位置のずれを辺の向きに分ける（= 重心座標のずれ）
            float b1 = dot(C.dPdx, e1), b2 = dot(C.dPdx, e2);
            C.dbx = float2((a22 * b1 - a12 * b2) * inv, (a11 * b2 - a12 * b1) * inv);
            b1 = dot(C.dPdy, e1); b2 = dot(C.dPdy, e2);
            C.dby = float2((a22 * b1 - a12 * b2) * inv, (a11 * b2 - a12 * b1) * inv);
            C.duvdx = t1 * C.dbx.x + t2 * C.dbx.y;
            C.duvdy = t1 * C.dby.x + t2 * C.dby.y;
        }
    }
    return C;
}

// マテリアルを評価する。ノードプログラムがあれば実行して、その値で上書きする（法線は h.ns に入れる）
// ノードプログラムの値で BSDF の値を書き換える（マテリアル自身と葉で共通）
inline void apply_bsdf_regs(thread Surf& sf, thread Hit& h, device const GMaterial& m, thread const float4* R, device const float4* K) {
    if (m.reg0.x != OPD_NONE) {
        sf.base = nd_fetch(R, K, m.reg0.x).xyz;
        if ((sf.flags & SF_TRANSLUCENT) != 0u) { sf.spec_tint = sf.base; sf.base = 0.0f; }
    }
    if (m.reg0.y != OPD_NONE) sf.metallic = saturate(nd_fetch(R, K, m.reg0.y).x);
    if (m.reg0.z != OPD_NONE) {
        float r = saturate(nd_fetch(R, K, m.reg0.z).x);
        sf.alpha_r = max(r * r, ALPHA_MIN);
    }
    if (m.reg1.z != OPD_NONE) sf.trans = saturate(nd_fetch(R, K, m.reg1.z).x);
    if (m.reg1.y != OPD_NONE) {
        float3 n = nd_fetch(R, K, m.reg1.y).xyz;
        float ln = length(n);
        if (ln > 0.0f && isfinite(ln)) h.ns = n / ln;
    }
    if (m.reg2.x != OPD_NONE) {
        float3 t = nd_fetch(R, K, m.reg2.x).xyz;
        sf.T = all(isfinite(t)) ? t : float3(0.0f);
    }
    if (m.reg2.y != OPD_NONE) sf.aniso = nd_fetch(R, K, m.reg2.y).x;
    if (m.reg2.z != OPD_NONE) sf.aniso_rot = nd_fetch(R, K, m.reg2.z).x;
}

// 葉の重み（定数か、ノードプログラムの値）
inline float leaf_weight(constant Scene& s, uint li, thread const float4* R, device const float4* K) {
    device const GMaterial& l = s.mats[li];
    return max(l.reg2.w != OPD_NONE ? nd_fetch(R, K, l.reg2.w).x : l.film.w, 0.0f);
}

// u_leaf: 足し合わせる BSDF から 1 つ選ぶ乱数（Cycles はすべてのクロージャを足すが、ここでは重みに比例した確率で
// 1 つ選び、重みの和を bsdf_w として掛ける。期待値は同じ）
// tr: ノードの中でレイを飛ばす道具（NodeTrace）か、飛ばさない（NoTrace）
template <bool Inst, typename TR>
inline Surf eval_surface_base(constant Scene& s, constant Uniforms& U, thread Hit& h, float3 wo, thread const PathInfo& pi, float u_leaf,
                              thread TR& tr) {
    Surf sf = eval_material(s, h.mat, h.uv);
    device const GMaterial& m = s.mats[h.mat];
    uint nl = FC_MIX ? m.mix.y : 0u;
    bool hp = FC_NODES && m.prog.y > 0u;
    if (!hp && nl == 0u) return sf;
    float4 R[MAX_REGS];
    device const float4* K = s.prog_consts + m.prog.z;
    if (hp) {
        // バンプのフィルタ幅（高さを求める前にずらす量が要る）
        float fw = 0.0f;
        // 段階 70: 拡散の後でバンプを省く点では、ずらす量も要らない（run_prog と同じ条件）
        if ((m.prog.w & PROG_BUMP) != 0u && !(pi.depth.y > 0u && (U.misc.w & 2u) == 0u)) {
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
        run_prog(s, U, C, m.prog, R, tr);
        // 変位から作ったバンプは Cycles と同じく sd->N そのものを変える（ほかのノードの法線は閉包の法線）
        h.nsm = C.backfacing != 0u ? -C.N : C.N;
        if (m.reg0.w != OPD_NONE) sf.opacity = nd_fetch(R, K, m.reg0.w).x;
        if (m.reg1.x != OPD_NONE) sf.emission = m.emission.xyz * max(nd_fetch(R, K, m.reg1.x).xyz, 0.0f);
        if (nl == 0u) {
            apply_bsdf_regs(sf, h, m, R, K);
            return sf;
        }
    }
    // 足し合わせる BSDF（葉）から重みに比例した確率で 1 つ選ぶ
    float wsum = 0.0f;
    for (uint i = 0; i < nl; i++) wsum += leaf_weight(s, m.mix.x + i, R, K);
    float target = u_leaf * wsum, acc = 0.0f;
    uint li = m.mix.x + nl - 1u;
    for (uint i = 0; i < nl; i++) {
        acc += leaf_weight(s, m.mix.x + i, R, K);
        if (target < acc) { li = m.mix.x + i; break; }
    }
    Surf ls = eval_material(s, li, h.uv);
    if (hp) apply_bsdf_regs(ls, h, s.mats[li], R, K);
    h.leaf = li;
    // 発光・アルファはマテリアル自身のもの。BSDF の重み = 重みの和 / 不透明度（アルファで通り抜けなかった分で割る）
    ls.emission = sf.emission;
    ls.opacity = sf.opacity;
    ls.bsdf_w = wsum / ((m.tex1.w & 1) != 0 ? max(sf.opacity, 1e-6f) : 1.0f);
    return ls;
}

// 和紙の繊維のむら（段階 33）: 紙の厚さの倍率（平均 1）。p は紙の面の 2 次元の座標を繊維の長さで割ったもの。
// 地合い（繊維の集まりのむら）を繊維の長さの 2 倍ほどの雲のノイズで、繊維を升（1 辺 = 繊維の長さ）ごとに 3 本の
// 線分（幅は長さの 1/50、断面はガウス）で作り、繊維の平均（3 × 幅 × √π / 升の面積）を引いて平均を 1 に保つ
inline float washi_thickness(float2 p, float amp) {
    float cloud = 0.65f * perlin_2d(p.x * 0.5f, p.y * 0.5f) + 0.35f * perlin_2d(p.x * 1.1f + 17.3f, p.y * 1.1f - 5.1f);
    const float W = 0.02f;
    float F = 0.0f;
    int2 c0 = int2(floor(p));
    float2 fp = p - float2(c0);
    const float R = 0.5f + 3.0f * W;   // 繊維が届く距離（中心から）
    for (int dy = -1; dy <= 1; dy++) {
        // 隣の升は、その升までの距離が R より近いときだけ見る
        if ((dy < 0 && fp.y > R) || (dy > 0 && fp.y < 1.0f - R)) continue;
        for (int dx = -1; dx <= 1; dx++) {
            if ((dx < 0 && fp.x > R) || (dx > 0 && fp.x < 1.0f - R)) continue;
            int2 c = c0 + int2(dx, dy);
            uint hc = hash_u(uint(c.x) * 0x8da6b343u ^ uint(c.y) * 0xd8163841u);
            for (uint k = 0; k < 3u; k++) {
                // 中心は 1 つのハッシュの上下 16 ビットから。中心から半分の長さ（と幅の 3 倍）より遠い繊維は触れない
                uint h0 = hash_u(hc + k * 0x9e3779b9u);
                float2 q = p - (float2(c) + float2(float(h0 & 0xffffu), float(h0 >> 16)) * (1.0f / 65536.0f));
                if (dot(q, q) > R * R) continue;
                float ang = PI * float(hash_u(h0) >> 8) * (1.0f / 16777216.0f);
                float2 t = float2(cos(ang), sin(ang));
                if (abs(dot(q, t)) < 0.5f) {
                    float d = (q.x * t.y - q.y * t.x) / W;
                    F += exp(-d * d);
                }
            }
        }
    }
    return 1.0f + amp * (0.6f * cloud + 0.5f * (F - 3.0f * W * 1.7724539f));
}

inline float4 hash4(uint h) {   // 0〜1 の乱数 4 つ
    uint g = hash_u(h);
    return float4(h & 0xffffu, h >> 16, g & 0xffffu, g >> 16) * (1.0f / 65536.0f);
}

// 磨いた板（段階 40）: 木目の軸に沿った v、並びの向き u、面の外向き d のオブジェクトの座標から、板の割り付け・年輪・繊維の向き・
// 磨かれ方を決める。板ごとに、丸太の芯の場所（板の下のどこか）を乱数で決め、芯からの距離で年輪を作るので、芯の真上の板は板目、
// 芯が横にはずれた板は柾目になる。芯の線は板の長さに沿ってゆるく曲がっていて、その傾きがそのまま繊維の傾きになる
// g4（段階 69。GMaterial の kara）: x 浮いた晩材の頂の色抜け, y 谷の汚れ, z 節の数（1/m²）, w すき間（m。0 なら 0.3 mm）
// g5（段階 69。GMaterial の kara2）: x 雨の風化, y その上の端（ワールドの Z）, z ぼかしの幅（m）, w 干割れの数（面ごと・1/m）
inline void ita_surface(thread Surf& sf, thread Hit& h, OBJ_AS GObject& O, float3 q, float3 on, float4 g1, float4 g2, float4 g3, float4 g4,
                        float4 g5) {
    float3 an = abs(on);
    uint nax = an.x >= an.y && an.x >= an.z ? 0u : an.y >= an.z ? 1u : 2u;
    uint tax = (sf.flags >> 12) & 3u;
    bool end = tax == nax;   // 木口（年輪だけを描き、繊維の反射はなし）
    uint uax = end ? (tax + 1u) % 3u : 3u - tax - nax, dax = end ? (tax + 2u) % 3u : nax;
    float sg = on[nax] >= 0.0f ? 1.0f : -1.0f;
    float u = q[uax], v = q[tax], d = q[dax];
    // 板の割り付け（幅と長さ。長さの継ぎ目は列ごとにずらす）
    float x = u, xv = v, ex = 1.0f, ev = 1.0f;   // ex, ev は板の縁までの距離
    uint hb = hash_u(as_type<uint>(O.gmul.w) + 0x1b873593u);   // Object Info の Random（オブジェクトの名前で決まる）
    if (g1.x > 0.0f && !end) {
        float i = floor(u / g1.x);
        x = u - (i + 0.5f) * g1.x;
        ex = 0.5f * g1.x - abs(x);
        hb = hash_u(hb ^ uint(int(i)) * 0x8da6b343u);
        if (g1.y > 0.0f) {
            float w = v / g1.y + float(hb >> 8) * (1.0f / 16777216.0f), j = floor(w);
            xv = (w - j - 0.5f) * g1.y;
            ev = 0.5f * g1.y - abs(xv);
            hb = hash_u(hb ^ uint(int(j)) * 0xd8163841u);
        }
    }
    float4 r1 = hash4(hb), r2 = hash4(hash_u(hb ^ 0x5bd1e995u));
    float seed = 64.0f * r2.w;
    // 芯の線: 板の面から 3〜25 cm 下、左右に ±25 cm。長さに沿って 2 mm ほどゆれ、1 m で 10 mm ずつ近づく
    // （幹の細り。ゆれより大きいので、板目の筋は輪に閉じずに山の形になる）。段階 68 までは杢に比例させていたが（杢 3° でこの大きさ）、
    // 段階 69 で杢と切り離した（杢は繊維の向きのゆれだけ。杢を下げても板目の山は残る）
    float wv = 1.0f;
    float a1 = 2.0f * PI * (xv / 1.7f + r1.z), a2 = 2.0f * PI * (xv / 2.3f + r1.w);
    float taper = r2.x < 0.5f ? 0.010f * wv : -0.010f * wv;
    float cx = (r1.y - 0.5f) * 0.5f + 0.004f * wv * sin(a1), cz = -sg * (0.03f + 0.22f * r1.x) + 0.002f * wv * sin(a2) + taper * xv;
    float dcx = 0.0147840f * wv * cos(a1), dcz = 0.0054636f * wv * cos(a2) + taper;
    float rx = x - cx, rz = d - cz;
    float r = max(length(float2(rx, rz)), 1e-4f);
    // 節（段階 69）: 枝が板を斜めに横切った所。板の長さ 0.4 m ごとに 1 つの候補を、数の割合で置く。枝の断面は木目の向きに
    // 1.3〜2.8 倍伸びた楕円で、中は枝の年輪。まわりの幹の年輪は、節をよけて盛り上がる（芯からの距離を節の近くで足す）
    float kc = 0.0f, kd = 0.0f, kr = 1.0f, kn = 0.0f;   // kn: 節の近さ（色抜けを弱める）
    float2 kdir = 0.0f;
    if (g4.z > 0.0f && !end) {
        const float LC = 0.4f;
        float bw = g1.x > 0.0f ? g1.x : 0.12f;
        float jc = floor(v / LC);
        for (int j = -1; j <= 1; j++) {
            float c = jc + float(j);
            float4 rk = hash4(hash_u(hb ^ uint(int(c)) * 0x27d4eb2fu ^ 0x165667b1u));
            if (rk.w >= g4.z * bw * LC) continue;
            float4 rk2 = hash4(hash_u(hb ^ uint(int(c)) * 0x9e3779b1u));
            float rad = 0.005f + 0.012f * rk.z, el = 1.3f + 1.5f * rk2.x;
            float2 dk = float2(x - (rk.x - 0.5f) * 0.8f * bw, (v - (c + rk.y) * LC) / el);
            float dl2 = length(dk);
            float b = exp(-sqr(dl2 / (2.5f * rad)));
            r += 1.6f * rad * b;
            kn = max(kn, b);
            if (dl2 < rad) {
                float c1 = 1.0f - dl2 / rad;
                if (c1 > kc) { kc = c1; kd = dl2; kr = rad; kdir = dk / max(dl2, 1e-6f); }
            }
        }
    }
    float yr = (r + 0.002f * perlin_2d(x * 14.0f + seed, v * 0.9f)) / g1.z;
    // 年輪のくねり（段階 69）: 幹の表面の小さなでこぼこは年ごとに積み重なるので、隣り合う年輪は同じようにくねる。芯からの距離
    // （8 cm ほどで変わる）と長さ（50 cm ほどの波）で決め、年輪の幅の半分ほど動かす
    if (g4.x > 0.0f || g4.z > 0.0f) yr += 0.6f * perlin_2d(r * 12.0f + seed, v * 2.0f) + 0.15f * perlin_2d(r * 30.0f - seed, v * 5.0f);
    yr += 0.9f * perlin_2d(yr * 0.17f + seed, 3.7f);   // 年ごとの幅のむら
    float t = fract(yr);
    // 早材（淡く柔らかい）から晩材（濃く堅い）へゆっくり移り、年の境目で急に戻る
    float s1 = saturate((t - 0.45f) / 0.47f), s2 = saturate((t - 0.92f) / 0.08f);
    float yh = float(hash_u(hb ^ uint(int(floor(yr)))) >> 8) * (1.0f / 16777216.0f);
    float up = s1 * s1 * (3.0f - 2.0f * s1), dn = 1.0f - s2 * s2 * (3.0f - 2.0f * s2), am = 0.6f + 0.6f * yh;
    float late = am * up * dn;
    float hgt = up * dn;   // 晩材の浮き（0 早材の谷 〜 1 晩材の頂）
    if (kc > 0.0f) {
        // 節の中: 枝の年輪（細い）。堅く浮き、濃い
        float tk = fract(kd / (0.35f * g1.z));
        float ck = saturate((tk - 0.6f) / 0.3f);
        late = mix(late, 0.8f + 0.4f * ck, saturate(kc * 4.0f));
        hgt = mix(hgt, 1.0f, saturate(kc * 4.0f));
    }
    float streak = perlin_2d(x * 1300.0f + seed, v * 18.0f);   // 繊維の束の筋（0.8 mm × 5 cm）
    // 色: 光の通る道のりの長さ（ベースカラーの指数）を変える
    float e = 1.0f + g1.w * (1.1f * (late - 0.27f) + 0.3f * (r2.y - 0.5f) + 0.12f * streak);
    if (kn > 0.0f) e *= 1.0f + 0.4f * kn + 1.2f * saturate(kc * 4.0f);   // 節は脂を含んで濃く、まわりも少し濃い
    sf.base = pow(clamp(sf.base, 1e-4f, 1.0f), max(e, 0.05f));
    // 風化（段階 69）: 浮いた晩材の頂は日と足で色が抜けて灰色に寄り（光の道のりを短く、色を少し灰色へ）、削れた早材の谷には
    // 汚れがたまって暗くなる。節は抜けない。頂は、年輪が面と浅く交わる板目の山でも、晩材の筋の中ほどの細い線（面の上で 0.7 mm
    // ほど）だけ: 早材が削れると晩材は段になって残り、日と足が当たるのはその角だけなので。年輪の数（yr）の面の上の勾配から、
    // 0.7 mm が年輪の何割にあたるかを出す
    if (g4.x > 0.0f) {
        float lb = dot(sf.base, float3(0.2126f, 0.7152f, 0.0722f));
        float3 bc = mix(pow(sf.base, 0.22f), float3(pow(lb, 0.22f)), 0.2f);
        float gy = length(float2(rx, rx * dcx + rz * dcz)) / (r * g1.z);   // |∇yr|（1/m）
        float hw = clamp(0.001f * gy, 0.04f, 0.3f);
        float s = (1.0f - smoothstep(0.4f * hw, hw, abs(t - 0.86f))) * smoothstep(0.3f, 0.7f, hgt);
        sf.base = mix(sf.base, bc, g4.x * s * (1.0f - 0.7f * kn));
    }
    // 谷: 汚れと、雨のしみ込んだ色の濃さ（光の道のりを長くして赤みを増す）
    if (g4.y > 0.0f) {
        // 汚れは足の当たらない所、雨の溜まる所で濃い。水は繊維に沿って染みるので、むらは木目の向きに長い（幅 3〜8 cm、長さ 50 cm ほど）
        float dm = saturate(0.8f + 0.5f * perlin_2d(u * 14.0f + seed, v * 1.2f) + 0.3f * perlin_2d(u * 35.0f - seed, v * 3.0f));
        float vy = g4.y * (1.0f - hgt) * dm;
        sf.base = pow(sf.base, 1.0f + 0.8f * vy) * (1.0f - 0.75f * vy);
    }
    // 雨の風化（段階 69）: 日の光（紫外線）でリグニンが崩れた表の薄い層を、雨と跳ね返りが流すと、セルロースの繊維が残って
    // 銀灰色になる。年輪の筋は残り、浮いた晩材の方が少し濃い。軒の下で雨の当たらない所は、赤茶のまま
    if (g5.x > 0.0f) {
        float a = g5.x * (1.0f - smoothstep(g5.y - g5.z, g5.y, h.p.z));
        a *= saturate(0.85f + 0.4f * perlin_2d(u * 9.0f + seed, v * 1.1f));
        float3 gc = float3(0.17f, 0.155f, 0.14f) * (1.05f - 0.3f * hgt + 0.08f * streak);
        sf.base = mix(sf.base, gc, saturate(a));
    }
    // 干割れ（段階 69）: 芯持ちの材が乾いて縮むと、面の真ん中あたりに繊維に沿って割れが入る。面ごと、長さ 1 m ごとに 1 つの
    // 候補を数の割合で置く。割れは長さ 0.4〜1.2 m、口の幅は 1〜3.5 mm で両端ほど細い。中は暗く、口のまわりは割れへ落ち込む
    float wslope = 0.0f;
    bool in_ware = false;
    if (g5.w > 0.0f && !end) {
        uint fid = hb ^ (nax * 2u + (sg > 0.0f ? 1u : 0u)) * 0x632be5abu;
        float jc = floor(v);
        for (int j = -1; j <= 1; j++) {
            float c = jc + float(j);
            float4 rw = hash4(hash_u(fid ^ uint(int(c)) * 0x85ebca6bu ^ 0x3c6ef372u));
            if (rw.w >= g5.w) continue;
            float4 rw2 = hash4(hash_u(fid ^ uint(int(c)) * 0xc2b2ae35u));
            float L = 0.4f + 0.8f * rw.y, v0 = c + rw.z * (1.0f - 0.3f * L);
            float tt = (v - v0) / L;
            if (tt <= 0.0f || tt >= 1.0f) continue;
            float cu = (rw.x - 0.5f) * 0.05f + 0.002f * perlin_2d(v * 4.0f + rw2.x * 50.0f, 7.3f);
            float wd = (0.0005f + 0.00125f * rw2.y) * sqrt(sin(PI * tt));
            float dd = abs(x - cu);
            if (dd < wd) in_ware = true;
            else if (dd < 3.0f * wd) wslope += sign(x - cu) * 0.25f * (1.0f - (dd - wd) / (2.0f * wd));
        }
        if (in_ware) sf.base *= 0.06f;
    }
    if (end) { sf.flags &= ~SF_ITA; sf.film_t = 0.0f; sf.film_ior = 0.0f; return; }
    // 磨かれ方: 人の通る所（オブジェクトの原点の線から g3.x まで）ほど、また堅い晩材ほど、なめらかになる
    float path = g3.x > 0.0f ? exp(-u * u / (g3.x * g3.x)) : 1.0f;
    float n = 0.8f * perlin_2d(u * 3.1f + 5.3f, v * 0.7f) + 0.5f * perlin_2d(u * 17.0f + seed, v * 1.9f) + 0.4f * perlin_2d(x * 90.0f, v * 4.3f + seed);
    float wear = saturate(path * (1.0f - g3.y * (0.45f + 1.2f * n)) + 0.3f * g3.y * (late - 0.27f));
    float rough = sqrt(sf.alpha_r) * (1.0f - 0.8f * g2.w * wear);
    // 面の傾き（外向きの高さの勾配。u, v の向き）: 板ごとの傾き・反り、かんなと足でできたゆるいうねり、晩材が浮く目やせ
    float su = g3.z * ((r2.z - 0.5f) + 0.8f * x / max(0.5f * g1.x, 0.06f) + 0.7f * perlin_2d(u * 13.0f + seed, v * 1.3f));
    float sv = g3.z * (0.5f * (r1.z - 0.5f) + 0.3f * perlin_2d(u * 9.0f - seed, v * 2.1f));
    float dl = am * (6.0f * s1 * (1.0f - s1) / 0.47f * dn - up * 6.0f * s2 * (1.0f - s2) / 0.08f) / g1.z;
    float ys = g3.w * dl / r;
    if (kc > 0.0f) {
        // 節の中は、枝の芯へ向かって丸く盛り上がる（高さ 目やせ × (1 − (d/半径)²)）
        float w = saturate(kc * 4.0f);
        ys *= 1.0f - w;
        su -= w * g3.w * 2.0f * kd / (kr * kr) * kdir.x;
    }
    su += ys * rx;
    sv -= ys * (rx * dcx + rz * dcz);
    // 板の角の丸み（1.5 mm か、すき間の 4 倍）と、板と板のすき間（0.3 mm か g4.w）
    float gw = g4.w > 0.0f ? g4.w : 0.0003f, rc = max(0.0015f, 4.0f * gw);
    float gap = min(ex, ev);
    if (ex < rc) su -= sign(x) * sqr(1.0f - ex / rc);
    if (ev < rc) sv -= sign(xv) * sqr(1.0f - ev / rc);
    float k = g2.x;
    if (gap < gw) { sf.base *= 0.1f; rough = 1.0f; k = 0.0f; }
    su += wslope;
    if (in_ware) { rough = 1.0f; k = 0.0f; }
    rough = clamp(rough, 0.02f, 1.0f);
    sf.alpha_r = max(rough * rough, ALPHA_MIN);
    float3 et = 0.0f, eu = 0.0f, en = 0.0f;
    et[tax] = 1.0f; eu[uax] = 1.0f; en[nax] = 1.0f;
    et = normalize(obj_dir(O, et)); eu = normalize(obj_dir(O, eu)); en = normalize(obj_dir(O, en));
    h.ns = normalize(h.ns - eu * su - et * sv);
    // 繊維の向き: 芯の線の傾きと、杢（細かい波）
    float f1 = g2.z * 2.5f * perlin_2d(x * 35.0f + seed, v * 16.0f), f2 = g2.z * 1.5f * perlin_2d(x * 28.0f, v * 14.0f + seed);
    sf.T = normalize(et + eu * (dcx + f2) + en * (dcz + f1));
    // 木目に沿った細かい筋（切り開かれた細胞の溝）で、面の反射は木目に直角な向きへ広い
    sf.aniso = 0.7f; sf.aniso_rot = 0.25f;
    sf.film_t = k;
    sf.film_ior = g2.y;
}

// 土壁（段階 40）: 砂の粒のざらつき、こてむら、色むらと、塗り込んだ切り藁（すさ）。p は壁の面の座標、eu, ev はその軸（ワールド）
inline void tsuchi_surface(thread Surf& sf, thread Hit& h, float2 p, float3 eu, float3 ev, float4 g1, float4 g2) {
    float2 a = p / g1.x;
    // 砂の粒: 升（1 辺 = 粒の大きさ）ごとに 1 つ、丸い粒（大きさは 0.35〜1 倍）が土から頭を出す。高さが (1 − r²)² の山の傾き
    float2 sl = 0.0f, cg = floor(a);
    for (int dy = -1; dy <= 1; dy++) {
        for (int dx = -1; dx <= 1; dx++) {
            float2 ci = cg + float2(dx, dy);
            float4 r = hash4(hash_u(uint(int(ci.x)) * 0x8da6b343u ^ uint(int(ci.y)) * 0xd8163841u ^ 0x2545f491u));
            float2 q = (a - ci - r.xy) / (0.35f + 0.65f * r.z);
            float r2 = dot(q, q);
            if (r2 < 1.0f) sl -= q * ((1.0f - r2) * (0.4f + 1.2f * r.w));
        }
    }
    // 粒の傾きの標準偏差を 0.85 g1.y にする（1 方向。上の和では 0.244）。ゆるいざらつき（0.96 g1.y）と、こての跡（横に長い。g1.z）の傾きを足す
    // （perlin_2d の標準偏差は 0.482。格子の向きが見えないよう、回した座標で読む）
    float2 ar = float2(0.80f * a.x - 0.60f * a.y, 0.60f * a.x + 0.80f * a.y);
    sl = g1.y * (0.85f / 0.244f * sl + 2.0f * float2(perlin_2d(ar.x * 0.37f + 3.3f, ar.y * 0.37f), perlin_2d(ar.x * 0.37f, ar.y * 0.37f + 8.7f)));
    sl += g1.z * 2.073f * (0.8f * float2(perlin_2d(p.x * 3.0f + 1.7f, p.y * 8.0f), perlin_2d(p.x * 3.0f, p.y * 8.0f - 4.1f))
                         + 0.6f * float2(perlin_2d(p.x * 17.0f, p.y * 31.0f + 2.9f), perlin_2d(p.x * 17.0f - 6.3f, p.y * 31.0f)));
    float m = 0.5f * perlin_2d(p.x * 2.3f, p.y * 3.1f + 5.0f) + 0.4f * perlin_2d(p.x * 23.0f, p.y * 23.0f) + 0.5f * perlin_2d(ar.x * 0.7f + 9.0f, ar.y * 0.7f);
    float3 base = clamp(sf.base, 1e-4f, 1.0f);
    sf.flags &= ~SF_ITA;
    sf.film_t = 0.0f; sf.film_ior = 0.0f;
    float ex = 1.0f + g1.w * m;
    // 藁: 升（1 辺 = 藁の長さ）ごとに 4 本の候補を置き、量の割合だけ描く。長さは 0.3〜1 倍、幅は升の 1/45〜1/15。いちばん上の 1 本だけ
    if (g2.x > 0.0f) {
        float2 c = p / g2.y, c0 = floor(c);
        float best = -1.0f, off = 0.0f;
        float2 dir = 0.0f;
        for (int dy = -1; dy <= 1; dy++) {
            for (int dx = -1; dx <= 1; dx++) {
                float2 ci = c0 + float2(dx, dy);
                uint hc = hash_u(uint(int(ci.x)) * 0x8da6b343u ^ uint(int(ci.y)) * 0xd8163841u);
                for (uint i = 0; i < 4u; i++) {
                    uint h0 = hash_u(hc + i * 0x9e3779b9u);
                    float4 r = hash4(h0);
                    uint h1 = hash_u(h0 ^ 0x5bd1e995u);
                    float pr = float(h1 & 0xffffu) * (1.0f / 65536.0f), w = (0.5f + float(h1 >> 16) * (1.0f / 65536.0f)) / 45.0f;
                    if (pr >= g2.x || pr <= best) continue;
                    float an = PI * r.z;
                    float2 t = float2(cos(an), sin(an)), q = c - ci - r.xy;
                    float l = dot(q, t), s = (q.y * t.x - q.x * t.y) / w;
                    // 端は土に埋もれて細くなる
                    float hl = 0.15f + 0.35f * r.w, z = 1.0f - sqr(l / hl);
                    if (z <= 0.0f || abs(s) >= min(1.0f, 2.0f * z)) continue;
                    best = pr; off = s; dir = t;
                }
            }
        }
        if (best >= 0.0f) {
            // 藁の表面: 茎の丸み、土より短い光の道のり（明るい色）、なめらかな皮と、茎に沿った繊維の反射
            sl = 0.4f * sl + 0.7f * off * float2(-dir.y, dir.x) * -1.0f;
            base = pow(base, 0.6f);
            sf.T = normalize(eu * dir.x + ev * dir.y);
            sf.alpha_r = 0.16f;
            sf.aniso = 0.5f; sf.aniso_rot = 0.25f;
            sf.diff_r = 0.0f;
            sf.film_t = g2.z;
            sf.film_ior = g2.w;
            sf.flags |= SF_ITA;
            ex = 1.0f;
        }
    }
    sf.base = pow(base, max(ex, 0.05f));
    h.ns = normalize(h.ns - eu * sl.x - ev * sl.y);
}

// スペクトルの表（段階 32・35）と箔の金属の表（段階 41）
// @SPECTRAL@

// --- 箔（段階 41）: 金箔・銀箔・銅箔を押した面と、細かく切って撒いた砂子 ---
// 厚さ 0.1 µm の箔は、反射が金属の塊と同じで、光をほとんど通さない（金は緑で 1.4%。下地で返ってまた箔を抜ける光は 0.02% より
// 少ない）。そこで、箔のある所は金属（n・k の測定値のフレネル）、箔のない所（擦れ・すき間・砂子の間）は下地の BSDF のままにする。
inline uint hash_cell(float2 c, uint s) { return hash_u(uint(int(c.x)) * 0x8da6b343u ^ uint(int(c.y)) * 0xd8163841u ^ s); }

// 平均 0・標準偏差 1 のなめらかな雑音（2 つの大きさの和。perlin_2d の標準偏差は 0.482。ほぼ正規分布）
inline float haku_noise(float2 p, float a) {
    return 2.073f * (0.8f * perlin_2d(p.x * a, p.y * a) + 0.6f * perlin_2d(p.x * a * 4.3f + 5.1f, p.y * a * 4.3f - 2.7f));
}

// 箔 1 枚の p（箔の中の座標。m）が、擦れ・破れで抜けているか。thr は標準正規分布の分位点（割合 → しきい値。CPU で求める）
inline bool haku_hole(float2 p, float thr) {
    // 擦れた所の大きなむら（3 cm）と、細かい穴（0.2〜0.8 mm）。細かい方を主にする
    return 0.447f * haku_noise(p, 33.0f) + 0.894f * haku_noise(p + 3.7f, 1300.0f) > thr;
}

// 折れ皺の傾き: なめらかな雑音が 0 になる曲線に沿って、幅の細い山を立てる。雑音のもう 1 つで、ところどころだけにする
inline float2 haku_fold(float2 p, float a) {
    float2 q = p * a;
    float m = 4.0f * perlin_2d(q.x * 0.9f + 11.3f, q.y * 0.9f);
    if (m <= 0.4f) return 0.0f;
    const float e = 0.02f;
    float n = perlin_2d(q.x, q.y);
    float2 g = float2(perlin_2d(q.x + e, q.y) - n, perlin_2d(q.x, q.y + e) - n) / e;
    float l = length(g), x = n / max(l, 1e-3f) / 0.02f;      // 曲線までの距離 / 山の幅
    return g / max(l, 1e-3f) * (7.0f * saturate(m - 0.4f) * x * exp(-x * x));
}

// 箔のある所の面の値: 完全な金属にする
inline void haku_metal(thread Surf& sf, uint metal, float alpha) {
    sf.base = saturate(METAL_F0[metal]);
    sf.spec_tint = METAL_F82[metal];
    sf.metallic = 1.0f; sf.trans = 0.0f;
    sf.alpha_r = max(alpha, ALPHA_MIN);
    sf.aniso = 0.0f; sf.aniso_rot = 0.0f; sf.T = 0.0f;
    sf.film_t = 0.0f; sf.film_ior = 0.0f;
    sf.sheen = 0.0f; sf.coat_w = 0.0f; sf.sss_w = 0.0f;
    sf.flags = (sf.flags & ~((3u << SF_METAL_SHIFT) | SF_GLOSSY_ANISO | SF_NO_MS)) | SF_HAKU;
}

// 箔押し: 1 辺 g1.x の箔を、g1.y（箔足）だけ重ねて並べる。p は面の座標（m）、戻り値は面の傾き。箔がなければ SF_HAKU を消す
inline float2 haku_leaf(thread Surf& sf, float2 p, uint seed, uint metal, float4 g1, float4 g2) {
    float pitch = max(g1.x - g1.y, 1e-5f);
    float2 c0 = floor(p / pitch);
    // 重なる箔（最大で 9 枚）のうち、上から順に見て、擦れていない最初の箔が見える。あとから押した箔（右・上）が上になる
    // 箔足では、上の箔が下の箔のなめらかな面に載って下地の紙の凹凸から離れるので、凹凸と皺を 3 割小さくする
    float2 sl = 0.0f;
    bool hit = false;
    for (int dy = 1; dy >= -1; dy--) {
        for (int dx = 1; dx >= -1; dx--) {
            float2 ci = c0 + float2(dx, dy);
            uint h = hash_cell(ci, seed);
            float4 r = hash4(h), r2 = hash4(hash_u(h ^ 0x5bd1e995u));
            // 押す位置のずれ（箔足の幅の ±1/4）と傾き（±0.4°）
            float2 q = p - ci * pitch - 0.5f * pitch - (r.xy - 0.5f) * 0.5f * g1.y;
            float an = (r.z - 0.5f) * 0.014f;
            q = float2(q.x + an * q.y, q.y - an * q.x);
            if (max(abs(q.x), abs(q.y)) >= 0.5f * g1.x) continue;
            if (hit) {      // 見えている箔の下に、もう 1 枚ある
                sl = 0.7f * sl;
                sf.alpha_r = max(0.7f * sf.alpha_r, ALPHA_MIN);
                return sl;
            }
            float2 w = q + r2.xy * 7.0f;        // 箔ごとに別の所の雑音を読む
            if (haku_hole(w, g2.x)) continue;
            // 皺: 箔を置いて綿で押さえたときに寄る、まばらで鋭い折れ（箔ごとに別）、箔打ち紙から移った細かいしぼ、
            // 下地の紙のゆるいうねり（箔をまたいで続く）。和の標準偏差（1 方向）がおよそ g1.w になる
            float2 f = 0.5f * (haku_fold(w, 14.0f) + haku_fold(w + 2.9f, 31.0f));
            f += 0.85f * float2(haku_noise(w + 1.3f, 700.0f), haku_noise(w - 2.9f, 700.0f));
            f += 0.3f * 2.073f * float2(perlin_2d(p.x * 7.0f + 5.3f, p.y * 7.0f), perlin_2d(p.x * 7.0f, p.y * 7.0f - 8.1f));
            sl = g1.w * f;
            // 箔ごとの向きと艶のちがい
            sl += g2.y * (r2.zw - 0.5f) * 0.07f;
            haku_metal(sf, metal, g1.z * (1.0f + g2.y * 0.6f * (r.w - 0.5f)));
            hit = true;
        }
    }
    return sl;
}

// 撒いた片の面積の和 / 面の面積（でたらめに撒くと、覆う割合は 1 − e^(−τ)）。霞: 横に長い雲の形に、量を濃くしたり薄くしたりする
inline float haku_tau(float2 p, uint seed, float cov, float kasumi) {
    if (kasumi > 0.0f) {
        float n = 4.0f * (0.75f * perlin_2d(p.x * 1.6f + float(seed & 255u), p.y * 5.5f) + 0.5f * perlin_2d(p.x * 4.1f, p.y * 13.0f + 9.0f)
                          + 0.3f * perlin_2d(p.x * 23.0f, p.y * 31.0f - 3.0f));
        cov *= mix(1.0f, exp(1.5f * n - 0.9f), kasumi);
    }
    return -log(1.0f - clamp(cov, 0.0f, 0.9f));
}

// 砂子: 粉（砂子）・四角い切箔・細い野毛を撒く。g2 = (-, -, 種類, 覆う割合), g3 = (切箔の 1 辺 m, 野毛の割合, 霞, -)
inline float2 haku_sunago(thread Surf& sf, float2 p, uint seed, uint metal, float4 g1, float4 g2, float4 g3) {
    // 大きさの違う 3 種類を、上から野毛、切箔、砂子の順に見る。ka = 1 升の候補の数 × 1 枚の平均の面積 / 升の面積（置ける τ の上限）
    //   野毛: 長さ 2〜4 sq・幅 0.12 sq、切箔: 1 辺 0.8〜1.2 sq、砂子: 1 辺 0.08〜0.2 sq
    float sq = g3.x, fn = g3.y;
    for (uint kind = fn > 0.0f ? 0u : 1u; kind < 3u; kind++) {
        float cell = kind == 0u ? 4.0f * sq : kind == 1u ? 1.5f * sq : 0.2f * sq;
        uint K = kind == 0u ? 12u : 3u;
        float ka = kind == 0u ? 12.0f * 0.75f * 0.03f : kind == 1u ? 3.0f * 1.0133f / 2.25f : 3.0f * 0.52f;
        float2 a = p / cell, c0 = floor(a);
        for (int dy = -1; dy <= 1; dy++) {
            for (int dx = -1; dx <= 1; dx++) {
                float2 ci = c0 + float2(dx, dy);
                uint hc = hash_cell(ci, seed ^ (kind * 0x2545f491u));
                for (uint i = 0u; i < K; i++) {
                    uint h = hash_u(hc + i * 0x9e3779b9u);
                    float4 r = hash4(h);
                    float4 r2 = hash4(hash_u(h ^ 0x5bd1e995u));
                    float2 q = a - ci - r.xy;
                    float an = 2.0f * PI * r.z, ct = cos(an), st = sin(an);
                    q = abs(float2(ct * q.x + st * q.y, ct * q.y - st * q.x));
                    float2 e = kind == 0u ? float2(0.5f + 0.5f * r2.x, 0.03f) * 0.5f
                             : kind == 1u ? float2(0.8f + 0.4f * r2.x) / 3.0f : float2(0.4f + 0.6f * r2.x) * 0.5f;
                    if (q.x >= e.x || q.y >= e.y) continue;
                    // 量は片の中心で決める（縁で片が欠けないように）。野毛が置き切れない分は、切箔と砂子に回す
                    float tau = haku_tau((ci + r.xy) * cell, seed, g2.w, g3.z), tn = min(tau * fn, 12.0f * 0.75f * 0.03f);
                    if (r.w * ka >= (kind == 0u ? tn : (tau - tn) * (kind == 1u ? 0.55f : 0.45f))) continue;
                    // 1 片ごとに、紙の繊維の上で少しずつ向きが違う（細かいほど大きい）
                    haku_metal(sf, metal, g1.z);
                    return g1.w * (kind == 2u ? 2.5f : 1.2f) * 3.46f * (r2.zw - 0.5f);
                }
            }
        }
    }
    return 0.0f;
}

// --- 螺鈿の貝（段階 45） ---
// 1 片の貝の面の値。p は面の座標（m）、h0 は片ごとの乱数の種。貝を切り出す向きは片ごとにばらばらで、層のうねりと厚さのちがいは、
// 成長の向きに短く、成長線に沿って長い雑音にする。dP・ds は片ごとの厚さと傾きのちがい
inline void raden_shell(thread Surf& sf, thread Hit& h, float2 p, uint h0, float3 eu, float3 ev, float4 g1, float4 g2, float dP, float2 ds) {
    float4 r = hash4(h0);
    float an = 2.0f * PI * r.x, ct = cos(an), st = sin(an);
    float2 q = float2(ct * p.x + st * p.y, 0.35f * (ct * p.y - st * p.x)) / g1.w + r.yz * 91.0f;
    float2 s = g1.z * float2(haku_noise(q, 1.0f), 0.5f * haku_noise(q + 17.3f, 1.0f));
    s = float2(ct * s.x - st * s.y, st * s.x + ct * s.y) + ds;
    sf.film_t = clamp(g1.x * (1.0f + dP + g1.y * haku_noise(q + 41.7f, 0.6f)), 150.0f, 650.0f);
    sf.film_ior = g2.y;
    sf.T = normalize(h.ns - eu * s.x - ev * s.y);
    sf.aniso = 0.0f; sf.aniso_rot = max(g2.x, ALPHA_MIN);
    sf.base = g2.w;
    sf.metallic = 0.0f; sf.trans = 0.0f; sf.diff_r = 0.0f;
    sf.sheen = 0.0f; sf.coat_w = 0.0f; sf.sss_w = 0.0f;
    sf.flags = (sf.flags & ~((7u << SF_SHAPE_SHIFT) | SF_GLOSSY_ANISO)) | SF_RADEN;
}
inline void raden_surface(thread Surf& sf, thread Hit& h, float2 p, uint seed, float3 eu, float3 ev, float4 g1, float4 g2, float4 g3) {
    sf.flags &= ~SF_RADEN;       // 貝のない所は、下地（漆）のまま
    if (g2.z < 0.5f) { raden_shell(sf, h, p, seed, eu, ev, g1, g2, 0.0f, 0.0f); return; }
    if (g2.z < 1.5f) {
        // 割貝: ボロノイ分割の升を、すき間をあけて並べる。F2 − F1 でなく、境目の直線までの距離を使う
        float2 a = p / g3.x, c0 = floor(a), x1 = 0.0f;
        float d1 = 1e9f, e = 1e9f;
        uint hb = 0u;
        for (int dy = -1; dy <= 1; dy++) for (int dx = -1; dx <= 1; dx++) {
            float2 ci = c0 + float2(dx, dy);
            uint k = hash_cell(ci, seed);
            float2 x = ci + 0.1f + 0.8f * hash4(k).xy - a;
            float d = dot(x, x);
            if (d < d1) { d1 = d; x1 = x; hb = k; }
        }
        for (int dy = -2; dy <= 2; dy++) for (int dx = -2; dx <= 2; dx++) {
            float2 ci = c0 + float2(dx, dy);
            float2 x = ci + 0.1f + 0.8f * hash4(hash_cell(ci, seed)).xy - a, v = x - x1;
            if (dot(v, v) > 1e-8f) e = min(e, dot(0.5f * (x + x1), normalize(v)));
        }
        if (e * g3.x < 0.5f * g3.y) return;
        float4 r = hash4(hash_u(hb ^ 0x5bd1e995u));
        raden_shell(sf, h, p, hash_u(hb), eu, ev, g1, g2, g1.y * 3.46f * (r.x - 0.5f), g1.z * 2.0f * (r.zw - 0.5f));
        return;
    }
    // 微塵貝: 大きさのばらばらな細長い片を撒く（砂子と同じ撒き方。1 升に 3 枚まで × 大小 2 種類）
    for (uint kind = 0u; kind < 2u; kind++) {
        float cell = g3.x * (kind == 0u ? 1.5f : 0.6f);
        const float ka = 3.0f * 0.58333f * 0.7f / 2.25f;     // 1 升の候補の面積の和の平均 / 升の面積（長さの 2 乗の平均 7/12 × 幅の平均 0.7）
        float2 a = p / cell, c0 = floor(a);
        for (int dy = -1; dy <= 1; dy++) for (int dx = -1; dx <= 1; dx++) {
            uint hc = hash_cell(c0 + float2(dx, dy), seed ^ (kind * 0x2545f491u));
            for (uint i = 0u; i < 3u; i++) {
                uint k = hash_u(hc + i * 0x9e3779b9u);
                float4 r = hash4(k), r2 = hash4(hash_u(k ^ 0x5bd1e995u));
                if (r.w * ka >= 0.5f * g3.z) continue;
                float2 q = a - c0 - float2(dx, dy) - r.xy;
                float an = 2.0f * PI * r.z, ct = cos(an), st = sin(an);
                q = float2(ct * q.x + st * q.y, ct * q.y - st * q.x);
                // 長さ 0.5〜1、幅はその 0.4〜1 倍。縁は斜めに欠ける
                float l = (0.5f + 0.5f * r2.x) / 1.5f, w = l * (0.4f + 0.6f * r2.y);
                if (abs(q.x) >= 0.5f * l || abs(q.y) >= 0.5f * w * (1.0f - 0.6f * (r2.z - 0.5f) * q.x / l)) continue;
                float4 r3 = hash4(hash_u(k ^ 0x2c1b3c6du));
                raden_shell(sf, h, p, hash_u(k), eu, ev, g1, g2, g1.y * 3.46f * (r3.x - 0.5f), g1.z * 2.0f * (r3.zw - 0.5f));
                return;
            }
        }
    }
}

// 雨の波紋（段階 42）: ワールドの xy での水面の傾き。波のタイル（ame.rs）を、向きと場所を変えて 2 枚重ねる
// --- 透き漆と蒔絵（段階 46） ---
// 沈んだ粉の面の値: 深さ z（µm × 濃さ）、傾き sl の金属の面
inline void uru_grain(thread Surf& sf, thread Hit& h, uint metal, float z, float2 sl, float3 eu, float3 ev) {
    sf.film_t = z;
    sf.T = normalize(h.ns - eu * sl.x - ev * sl.y);
    sf.aniso_rot = 0.1f;
    sf.flags |= SF_URU_G | (metal << SF_URU_METAL);
}
// p は面の座標（m）、thick は角で薄くなる割合を掛ける前の値に掛ける数、dv は面の下で深さ 1 進むごとの視線のずれ（面の座標）
inline void uru_surface(thread Surf& sf, thread Hit& h, float2 p, uint seed, float3 eu, float3 ev, float4 g1, float4 g2, float4 g3, float thick, float2 dv) {
    sf.flags = (sf.flags & ~(SF_RADEN | SF_GLOSSY_ANISO)) | SF_URU;
    sf.trans = 0.0f; sf.diff_r = 0.0f; sf.sheen = 0.0f; sf.coat_w = 0.0f; sf.sss_w = 0.0f;
    sf.aniso = 0.0f; sf.aniso_rot = 0.0f; sf.film_ior = 0.0f;
    // 刷毛のむら: 塗った向き（面の座標の 1 番目）に長い
    if (g1.w > 0.0f) thick *= max(1.0f + g1.w * haku_noise(float2(p.x * 9.0f, p.y * 110.0f) + float(seed & 255u), 1.0f), 0.2f);
    float D = g1.x * thick;
    sf.film_t = D;
    if (g2.z < 3.5f || g2.w <= 0.0f) return;
    uint metal = uint(g3.z);
    bool maru = g2.z < 4.5f;
    // 1 升（粒の大きさ）に 4 つまで。ka = 4 × 粒の面積の平均 / 升の面積（置ける τ の上限）。丸粉は直径 0.7〜1、梨地粉は長さ 0.5〜1・幅は
    // その 0.4〜1 倍（どちらも 1 番大きい粒を 1 とした大きさ）
    float ka = maru ? 4.0f * 0.785398f * 0.73f : 4.0f * 0.58333f * 0.7f;
    float um = 1e6f * g3.w;          // m → µm × 濃さ
    float best = 1e9f, bz = 0.0f;
    float2 bs = 0.0f;
    bool cut = false;
    for (int dy = -1; dy <= 1; dy++) for (int dx = -1; dx <= 1; dx++) {
        // 梨地粉は深い所にあるので、粉ごとに視線のずれを入れる（ずれは粒より小さいので、探す升は面の位置で決める）
        float2 a = p / g2.x, ci = floor(a) + float2(dx, dy);
        uint hc = hash_cell(ci, seed ^ 0x7f4a7c15u);
        for (uint i = 0u; i < 4u; i++) {
            uint k = hash_u(hc + i * 0x9e3779b9u);
            float4 r = hash4(k);
            float tau = haku_tau((ci + r.xy) * g2.x * 7.0f, seed, g2.w, g3.y);
            if (r.w * ka >= tau) continue;
            float4 r2 = hash4(hash_u(k ^ 0x5bd1e995u));
            float2 q = a - ci - r.xy;
            if (maru) {
                // 丸粉: 同じ高さに蒔いた球を、平らに研ぐ。hc = 面から球の中心までの深さ / 半径（1 以上なら研ぎに届かない）
                float rad = 0.5f * (0.7f + 0.3f * r2.x), x2 = dot(q, q) / (rad * rad);
                if (x2 >= 1.0f) continue;
                float hd = max(1.15f - 1.15f * g3.x + 0.5f * (r2.y - 0.5f), 0.0f), up = sqrt(1.0f - x2);
                bool on = up > hd;
                float z = on ? 0.0f : (hd - up) * rad * g2.x * um;
                if (z >= best) continue;
                best = z; bz = z; cut = on;
                bs = on ? 0.2f * (r2.zw - 0.5f) : -q / rad / max(up, 0.2f);
            } else {
                // 梨地粉: 平たい片が、層の中のいろいろな深さに、少しずつ傾いて沈む
                float z = (0.1f + 0.8f * r2.x) * D;
                if (z >= best) continue;
                q -= dv * (z / max(um, 1e-6f)) / g2.x;
                float4 r3 = hash4(hash_u(k ^ 0x2c1b3c6du));
                float an = 2.0f * PI * r.z, ct = cos(an), st = sin(an);
                q = float2(ct * q.x + st * q.y, ct * q.y - st * q.x);
                float l = 0.5f + 0.5f * r2.y, w = l * (0.4f + 0.6f * r2.z);
                if (abs(q.x) >= 0.5f * l || abs(q.y) >= 0.5f * w * (1.0f - 0.6f * (r2.w - 0.5f) * q.x / l)) continue;
                best = z; bz = z; cut = false;
                // 傾き（1 方向の標準偏差 g2.y の正規分布）
                bs = g2.y * sqrt(-2.0f * log(max(r3.x, 1e-6f))) * float2(cos(2.0f * PI * r3.y), sin(2.0f * PI * r3.y));
            }
        }
    }
    if (best > 1e8f) return;
    if (cut) {
        // 研ぎ出された面: 漆と同じ高さの、はだかの金属
        sf.flags &= ~SF_URU;
        haku_metal(sf, metal, 0.12f);     // 炭で研いだ跡の分だけ、漆の面より艶が鈍い
        sf.flags |= metal << SF_HAKU_SHIFT;
        h.ns = normalize(h.ns - eu * bs.x - ev * bs.y);
        return;
    }
    uru_grain(sf, h, metal, bz, bs, eu, ev);
}

// --- 畳表の織り（段階 48） ---
// 畳表は、い草を緯にして、経糸が隠れるまで詰めた平織りの仲間。ある目で上に出る草は、次の目では下へ潜り、間の草が代わりに上へ出る。
// p = (莖の並ぶ向き, 莖に沿った向き)（m）、gp は GMaterial.igusa、y はゆらぎの大きさ。莖の軸の傾き（tilt は面から、yaw は面の中）を返す
inline float igusa_mean(float2 p, float y, float sd) {
    // 莖の束の蛇行（m）: 20 cm ほどのゆるい曲がりと、3 cm ほどの細かいよれ
    return y * (0.0034f * perlin_3d(p.x * 7.0f, p.y * 5.0f, sd) + 0.0006f * perlin_3d(p.x * 60.0f, p.y * 32.0f, sd + 7.3f));
}
inline void igusa_weave(thread Surf& sf, float2 p, float4 gp, float y, uint seed, thread float& tilt, thread float& yaw) {
    float sd = 0.37f * float(seed & 1023u);
    const float e = 0.002f;
    float m0 = igusa_mean(p, y, sd), bend = (igusa_mean(p + float2(0.0f, e), y, sd) - m0) / e;
    float a = (p.x - m0) / gp.x;
    // 経糸の線の曲がりと、目ごとの幅のちがい
    float v = p.y - y * (0.0030f * perlin_3d(p.x * 4.0f, p.y * 9.0f, sd + 3.1f) + 0.0005f * perlin_3d(p.x * 38.0f, p.y * 70.0f, sd + 5.9f));
    // 目の境は、両側の莖が半本ずつずれて噛み合うので、ぎざぎざになる
    float g = round(v / gp.y);
    float odd = float(int(g) & 1);                       // 境の上の側（目 g）の、莖の半本のずれ。下の側は 1 − odd
    float edge = g * gp.y - gp.x * (min(y, 1.0f) * 0.45f * cos(2.0f * PI * (a - 0.5f - 0.5f * odd)) + y * 1.1f * perlin_2d(a * 0.83f + sd, g * 13.7f));
    int j = int(v < edge ? g - 1.0f : g);
    float par = float(j & 1);
    int i = int(floor(a - 0.5f * par));
    uint h1 = hash_u(uint(2 * i + (j & 1)) * 0x9e3779b9u + seed), h2 = hash_u(h1 ^ uint(j) * 0x85ebca6bu);
    float4 r = hash4(h1), k = hash4(h2);
    // 莖ごとの明るさと緑みは、根元から先へ少しずつ変わる。ときどき茶色く枯れた莖が混じる
    float along = perlin_2d(p.y * 9.0f + 91.0f * r.z, 57.0f * r.w);
    sf.base *= (1.0f + gp.w * (0.38f * (2.0f * r.x - 1.0f) + 0.6f * along + 0.08f * (2.0f * k.x - 1.0f)))
        * float3(1.0f, 1.0f + 0.25f * gp.w * (2.0f * r.y - 1.0f + along), 1.0f);
    if (r.w < 0.02f) sf.base *= mix(float3(1.0f), float3(0.84f, 0.72f, 0.58f), min(2.5f * gp.w, 1.0f));
    // 境のきわでは、莖が隣の目の莖の下へ潜って陰になる（形は動かさないので、色を暗くして代える）
    float w = max(1.0f - abs(v - edge) / ((0.6f + 0.9f * k.x) * gp.x), 0.0f);
    sf.base *= 1.0f - min(gp.z, 0.5f) * min(y, 1.0f) * (0.2f + 1.0f * k.y) * w * w;
    float x = (v - edge) / (0.15f * gp.y);
    tilt = gp.z * (0.8f + 0.4f * k.y) * 0.6f * x * exp(0.5f * (1.0f - x * x)) + 0.05f * y * (k.z - 0.5f);
    // 面の中の向き: 束の曲がりと、目ごとの莖の 1 本ずつのずれ
    yaw = bend + 0.15f * gp.w * (2.0f * r.z - 1.0f) + 0.10f * y * (k.w - 0.5f);
}

// --- 釉薬（段階 47） ---
inline float yu_noise(float3 p) { return 2.4f * (0.85f * perlin_3d(p.x, p.y, p.z) + 0.5f * perlin_3d(p.x * 2.7f + 3.1f, p.y * 2.7f - 1.7f, p.z * 2.7f + 5.3f)); }
// 釉際の高さ（オブジェクトの Z）
inline float yu_line(float3 q, float4 ft, float seed) { return ft.x + ft.y * yu_noise(float3(q.xy * 38.0f, seed)); }
// 柚肌: 泡の抜けた跡の、小さな丸いくぼみ（径 0.7〜1.8 mm）
inline float yu_pit(float3 q, uint seed) {
    float3 a = q / 0.0022f, c = floor(a - 0.5f);
    float s = 0.0f;
    for (uint i = 0u; i < 8u; i++) {
        float3 ci = c + float3(i & 1u, (i >> 1u) & 1u, i >> 2u);
        float4 r = hash4(hash_u(hash_cell(ci.xy, seed ^ 0x51ed270bu) ^ uint(int(ci.z)) * 0xcb1ab31fu));
        float3 d = ci + 0.25f + 0.5f * r.xyz - a;
        float R = r.w < 0.35f ? 0.0f : 0.16f + 0.26f * (r.w - 0.35f) / 0.65f, x = dot(d, d) / max(R * R, 1e-6f);
        if (x < 1.0f) s = max(s, sqr(1.0f - x) * (R / 0.42f));
    }
    return s;
}
// 場所ごとの釉の厚さの割合: 縦に長い流れのむらと、柚肌のくぼみと、釉際の溜まり（先は丸く終わる）
inline float yu_rel(float3 q, float mura, float pit, float4 ft, float seed) {
    float r = 1.0f;
    if (mura > 0.0f) r = max(1.0f + mura * yu_noise(float3(q.xy * 130.0f, q.z * 11.0f + seed)), 0.15f);
    if (pit > 0.0f) r *= 1.0f - 0.8f * pit * yu_pit(q, uint(seed));
    if (ft.x > -1e29f) {
        float z = q.z - yu_line(q, ft, seed);
        if (z <= 0.0f) return 0.0f;
        r = (r + ft.z * exp(-z / 0.0035f)) * sqrt(saturate(z / 0.0012f) * (2.0f - saturate(z / 0.0012f)));
    }
    return r;
}
// 貫入の升（3 次元のボロノイ）: a のある升の乱数。edge には、一番近い境目までの距離（面 n の上で測る。升の大きさを 1 とした値）
inline uint yu_cell(float3 a, uint seed, float3 n, thread float& edge, bool want) {
    float3 c = floor(a), best = 0.0f;
    float bd = 1e9f;
    uint id = 0u;
    for (int z = -1; z <= 1; z++) for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
        float3 ci = c + float3(x, y, z);
        uint h = hash_u(hash_cell(ci.xy, seed) ^ uint(int(ci.z)) * 0xcb1ab31fu);
        float3 r = ci + 0.1f + 0.8f * hash4(h).xyz - a;
        float d = dot(r, r);
        if (d < bd) { bd = d; best = r; id = h; }
    }
    if (!want) return id;
    for (int z = -1; z <= 1; z++) for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
        float3 ci = c + float3(x, y, z);
        uint h = hash_u(hash_cell(ci.xy, seed) ^ uint(int(ci.z)) * 0xcb1ab31fu);
        if (h == id) continue;
        float3 r = ci + 0.1f + 0.8f * hash4(h).xyz - a, m = normalize(r - best);
        float s = dot(m, n);
        edge = min(edge, dot(0.5f * (r + best), m) / sqrt(max(1.0f - s * s, 1e-4f)));
    }
    return id;
}
// 大きな割れの升と、その中をさらに割る小さな升。小さな割れは大きな割れの所で止まり、丁字に突き当たる
inline uint yu_crack(float3 q, float size, uint seed, float3 n, thread float& edge, bool want) {
    float3 a = q / size;
    a += 0.22f * float3(perlin_3d(a.x * 1.3f, a.y * 1.3f, a.z * 1.3f), perlin_3d(a.x * 1.3f + 7.7f, a.y * 1.3f, a.z * 1.3f), perlin_3d(a.x * 1.3f, a.y * 1.3f + 9.1f, a.z * 1.3f));
    float e1 = 1e9f, e2 = 1e9f;
    uint h = yu_cell(a / 2.6f, seed, n, e1, want);
    uint k = yu_cell(a, h, n, e2, want);
    edge = min(e1 * 2.6f, e2) * size;
    return k;
}
#define KAMA_ATTR 0xa6e67f16u     // 属性の名前 "\u{1}kama" のハッシュ（scene.rs の attr_hash）
// 窯（段階 50）: 頂点ごとに求めた釉の（厚さ mm, 色の金属の吸収, 黄み。負は金属の銅）を読む
inline float3 yu_kama(device const GMesh& M, thread const Hit& h) {
    for (uint k = 0u; k < M.nattr; k++) {
        if (M.ainfo[k].x != KAMA_ATTR) continue;
        device const float4* D = M.attr + (k * M.ntri + h.tri) * 3u;
        return D[0].xyz * (1.0f - h.bary.x - h.bary.y) + D[1].xyz * h.bary.x + D[2].xyz * h.bary.y;
    }
    return 0.0f;
}
// 油滴（段階 51）: 泡のはじけた跡に浮いた酸化鉄の膜。跡は 3 次元に撒いた泡を面で切ったもの（半径は深さ h で R − h²/R。
// 本当の球 √(R² − h²) では、面をかすめた所で曲がりのために形が崩れる）で、釉が流れた分だけ、面を下る向きに尾を引く
// （はじけた場所から細く始まり、下へ行くほど太い）。面の点 p からは、流れの上へ戻る線分に近い跡を探せばよい。
// a = 一番大きい径（m）, 升あたりの数, 引き伸ばし, 膜の厚さ（nm）。b = まわりへ広がる幅（m）, 中心の抜け, シワの間隔, σ（nm）
inline void yu_spots(thread Surf& sf, float3 q, float3 n, uint seed, float4 a, float4 b) {
    // 升の 1 辺は、一番大きい跡の広がりが隣の升までに収まる大きさ
    float cell = max(a.x, (0.5f * a.x + b.x) / 0.95f), S = a.x / cell;
    float3 p = q / cell;
    p += 0.06f * float3(perlin_3d(p.x * 2.3f, p.y * 2.3f, p.z * 2.3f), perlin_3d(p.y * 2.3f + 7.1f, p.z * 2.3f, p.x * 2.3f), 0.0f);
    float sl = length(n.xy), L = (a.z - 1.0f) * sl * S;                       // 流れる長さは、傾きの正弦に比例する
    float3 down = sl > 1e-4f ? float3(n.xy * (n.z / sl), -sl) : float3(0.0f);
    float w = max(b.x / cell, 0.05f), in = 0.0f, t = 0.0f;
    float W = clamp(0.5f * S + w, 0.6f, 0.951f);                            // 線分からこの距離までの跡を探す
    uint ns = uint(ceil(0.5f * L / sqrt(1.0f - W * W))) + 1u;               // まわりの 27 個の升で確かに届く間隔
    float hs = ns > 1u ? 0.5f * L / float(ns - 1u) : 0.0f;
    float num = min(a.y / (S * S * S * (1.0f + 0.5f * L / S)), 3.0f);                                 // 1 つの泡が運ぶ鉄は同じなので、長い尾を引くほど薄く、まばらに
    for (uint k = 0u; k < ns; k++) {
        float3 c0 = floor(p - down * (2.0f * hs * float(k)));
        for (int z = -1; z <= 1; z++) for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
            float3 ci = c0 + float3(x, y, z);
            uint hc = hash_cell(ci.xy, seed ^ 0x79757465u) ^ uint(int(ci.z)) * 0xcb1ab31fu;
            for (uint i = 0u; i < 3u; i++) {
                float4 r = hash4(hash_u(hc + i * 0x9e3779b9u));
                if (float(i) + r.w >= 2.0f * num) break;
                float3 d = p - ci - r.xyz;
                float size = fract(r.w * 64.0f), l = L * (0.4f + 0.6f * fract(r.w * 1024.0f));
                float v = clamp(dot(d, down), 0.0f, l);
                float3 dh = d - down * l;        // はじけ終えた泡の中心（尾の先）から
                d -= down * v;
                float R = 0.5f * S * (0.3f + 0.7f * size) * (l > 1e-3f ? mix(1.0f, 0.4f + 0.6f * v / l, min(l / S, 1.0f)) : 1.0f);
                float h = dot(d, n), dd = dot(d, d);
                if (abs(h) >= R || dd >= W * W) continue;
                // 群れて出る所と、出ない所がある。数の境目の跡は小さくする（num は面の傾きで変わるので、1 つの跡の途中で切り替わらないように）
                float g = 6.0f * (num * clamp(1.0f + 2.0f * perlin_3d(ci.x * 0.23f + 0.4f, ci.y * 0.23f, ci.z * 0.23f), 0.15f, 2.0f) - float(i) - r.w);
                if (g <= 0.0f) break;
                R *= min(g, 1.0f);
                if (abs(h) >= R) continue;
                float r0 = R - h * h / R, e = r0 - sqrt(max(dd - h * h, 0.0f));
                if (e > 0.0f) {
                    if (e > in) { in = e; t = 1.0f - b.y * (1.0f - smoothstep(0.5f, 0.85f, length(dh - n * h) / r0)); }
                } else if (in == 0.0f) t = max(t, sqr(max(1.0f + e / (w * min(r0 / R, g)), 0.0f)));   // かすめただけの泡は、広がりも小さい
            }
        }
    }
    if (t < 0.01f) return;
    sf.aniso_rot = a.w * t * (1.0f + 0.12f * yu_noise(q / (0.35f * a.x)));
    sf.coat_ior = b.z;
    sf.sheen_r = b.w * smoothstep(0.0f, 0.25f, t);
    sf.alpha_r = max(sf.alpha_r, 0.06f * t);       // 結晶の枝でざらつく
}
// q・n はオブジェクトの座標、th は角で薄くなる割合、q2 は視線が素地に届く点（厚さ 1 mm あたりのずれ）
inline void yu_surface(thread Surf& sf, thread Hit& h, OBJ_AS GObject& O, float3 q, float3 n, float3 dq, uint seed, float4 g1, float4 g2, float4 g3, float4 ft, float4 kp, float th, float4 sa, float4 sb) {
    float pit = kp.x;
    float3 ns = normalize(obj_normal(O, h.ns));
    sf.flags &= ~(SF_RADEN | SF_GLOSSY_ANISO);
    sf.trans = 0.0f; sf.diff_r = 0.0f; sf.sheen = 0.0f; sf.coat_w = 0.0f; sf.sss_w = 0.0f;
    sf.aniso = 0.0f; sf.aniso_rot = 0.0f; sf.film_t = 0.0f; sf.film_ior = 0.0f;
    float sd = float(seed & 255u);
    float r0 = yu_rel(q, g1.w, pit, ft, sd);
    if (r0 <= 0.0f) {
        // 土見せ: 釉のない素地。焼き締まった土の、つやのない面
        sf.alpha_r = 0.6f;
        return;
    }
    if (kp.z > 0.5f) {
        // 窯（段階 50）: 0.08 mm より薄い釉は土と溶け合って、つやがない。その上に乗るほど、つやが出る
        float w = smoothstep(0.05f, 0.14f, g1.x);
        sf.alpha_r = mix(0.6f, sf.alpha_r, w * w);
        if (g1.x < 0.005f) return;
    }
    float d = g1.x * th * r0;
    // 厚さの勾配だけ、釉の面が傾く。溶けた釉は表面張力で平らになるので、流れのむらは 3 割だけ形に出るとみなす（残りは色だけ）
    if (g1.w > 0.0f || pit > 0.0f || ft.x > -1e29f) {
        const float e = 0.0002f, mu = 0.3f * g1.w;
        float3 g = float3(yu_rel(q + float3(e, 0.0f, 0.0f), mu, pit, ft, sd), yu_rel(q + float3(0.0f, e, 0.0f), mu, pit, ft, sd), yu_rel(q + float3(0.0f, 0.0f, e), mu, pit, ft, sd)) - yu_rel(q, mu, pit, ft, sd);
        g *= g1.x * th * 0.001f / e;
        g -= n * dot(g, n);
        float l = length(g);
        if (l > 0.0f) h.ns = normalize(h.ns - normalize(obj_dir(O, g)) * min(l, 1.2f));
    }
    // 窯（段階 50）: 溶けきらない面はざらつく。薄い所には貫入が入らない
    if (kp.z > 0.5f) sf.alpha_r = max(sf.alpha_r, 0.5f * kp.y);
    float scat = g2.y;
    if (g3.x > 0.0f && g3.z > 0.0f && d > kp.w) {
        float edge = 1e9f, e2 = 0.0f;
        uint a = yu_crack(q, g3.x, seed, n, edge, true);
        float s = 0.0f;
        if (edge < 0.5f * g3.y) s = g3.z;                                       // 面の上の割れ目
        else if (edge < 2.5f * d * 0.001f && yu_crack(q + dq * d, g3.x, seed, n, e2, false) != a) s = 0.35f * g3.z;     // 視線が割れの面を横切る
        sf.base *= mix(float3(1.0f), float3(0.07f, 0.04f, 0.025f), s);
        scat *= 1.0f - 0.9f * s;
    }
    sf.film_t = d;
    sf.film_ior = g2.w;
    sf.T = float3(g2.x, scat, ft.w);
    sf.flags |= SF_YU | (uint(g3.w) << SF_YU_METAL);
    if (FC_YUTEKI && kp.z > 0.5f && sa.x > 0.0f && d > 0.15f) yu_spots(sf, q, ns, seed, sa, sb);
}

#define TAB_NURE (TAB_YU + 26460)
#define NURE_N 1024
inline float2 nure_tile(device const float* T, float2 p) {
    float2 g = fract(p / T[0]) * float(NURE_N);
    uint2 i = min(uint2(g), uint2(NURE_N - 1)), j = (i + 1u) % NURE_N;
    float2 f = g - float2(i);
    device const float2* D = (device const float2*)(T + 4);
    return mix(mix(D[i.y * NURE_N + i.x], D[i.y * NURE_N + j.x], f.x), mix(D[j.y * NURE_N + i.x], D[j.y * NURE_N + j.x], f.x), f.y);
}
inline float2 nure_ripple(device const float* T, float2 p) {
    if (!(T[0] > 0.0f)) return 0.0f;
    const float ct = 0.7986355f, st = 0.6018150f;      // 37°
    float2 a = nure_tile(T, p), b = nure_tile(T, float2(ct * p.x + st * p.y, ct * p.y - st * p.x) + 0.37f);
    a += float2(ct * b.x - st * b.y, st * b.x + ct * b.y);
    // 落ちた直後の中心は線形の式の外（水柱やしぶき）。傾きが 0.6 を超えないようになだらかに抑える
    return a / sqrt(1.0f + dot(a, a) / 0.36f);
}

// 濡れた面: p は面の座標（m）、w はワールドの点。膜としみ込みの割合と、膜の法線を決める
inline void nure_surface(thread Surf& sf, thread Hit& h, device const float* tab, float2 p, uint seed, float4 g1, float4 g2) {
    p += float2(float(seed & 1023u), float((seed >> 10) & 1023u)) * 0.37f;
    // 膜: 乾くときは水の膜が先になくなり、しみ込んだ水の暗さが広めに残る
    float wf = 1.0f, damp = 1.0f;
    if (g1.x < 1e8f) {
        float d = g1.x - haku_noise(p, 1.0f / g1.y);
        wf = smoothstep(-0.06f, 0.06f, d);
        damp = smoothstep(-0.9f, 0.0f, d) * float(g1.x > -1e8f);
    }
    float3 nf = normalize(mix(h.ns, h.nsm, g1.w));
    float al = g2.x;
    // 水たまり: 上を向いた面の、雑音が低い所にたまる。水面は水平
    float up = h.nsm.z;
    if (g2.y > -1e8f && up > 0.94f) {
        float tilt = 0.0f, pd = 1.0f;
        float2 ew = 0.0f;
        if (g2.y < 1e8f) {
            float a = 1.0f / g2.z, n = haku_noise(p, a);
            const float e = 0.002f;
            float2 g = float2(haku_noise(p + float2(e, 0.0f), a) - n, haku_noise(p + float2(0.0f, e), a) - n) / e;
            float l = max(length(g), 1e-3f), x = (g2.y - n) / l;     // 縁までのおよその距離（m）
            pd = smoothstep(0.0f, 0.0006f, x);
            // 縁の水面は、濡れた地面へ這い上がる（毛管長 2.7 mm）
            tilt = 0.45f * exp(-max(x, 0.0f) / 0.0027f);
            ew = g / l;
        }
        if (pd > 0.0f) {
            float2 s = nure_ripple(tab + TAB_NURE, h.p.xy);
            // p の軸はオブジェクトの軸だが、縁の傾きの向きにだけ使うので、面が水平なら回転の分だけずれてもよい
            float3 nw = normalize(float3(-s - tilt * ew, 1.0f));
            nf = normalize(mix(nf, nw, pd));
            al = mix(al, 1e-4f, pd);
            wf = max(wf, pd);
            damp = max(damp, pd);
        }
    }
    sf.film_t = wf;
    sf.film_ior = g1.z * damp;
    sf.T = nf;
    sf.aniso = 0.0f; sf.aniso_rot = 0.0f;
    sf.flags &= ~SF_GLOSSY_ANISO;
    sf.coat_alpha = max(al, ALPHA_MIN);
    sf.coat_ior = NURE_IOR;
    sf.coat_tint = 1.0f;
}

// --- 雪（段階 53） ---
#define YUKI_XMIN 1.5f       // これより薄い雪は、粒がまばらに載った状態とみなし、この厚さの雪が面を覆う割合を減らす
inline void yuki_surface(thread Surf& sf, thread Hit& h, float2 p, float4 g1, float4 g2, float3 nu, uint seed, float foot, bool primary) {
    p += float2(float(seed & 1023u), float((seed >> 10) & 1023u)) * 0.37f;
    float X = g1.x;
    if (g2.x > -1.5f) {
        // 上を向いた面ほど厚く、傾きの限りで 0 になる。重力で落ちるので、急な所から先になくなる
        float t = saturate((nu.z - g2.x) / max(0.35f * (1.0f - g2.x), 1e-3f));
        if (g2.y > 0.0f) t += g2.y * (0.45f * haku_noise(p, 1.0f / g2.z) + 0.18f * haku_noise(p + 5.3f, 4.3f / g2.z)) * (t > 0.0f ? 1.0f : 0.0f);
        X *= saturate(t);
        if (X <= 0.0f) return;
        if (X < YUKI_XMIN) {
            float u = 1.0f / (1.0f + exp(-1.702f * haku_noise(p, 1.0f / 0.005f)));
            if (u * YUKI_XMIN > X) return;
            X = YUKI_XMIN;
        }
    }
    // 煤の量を場所ごとに（段階 72）: ベースカラーの明るさ 0.95 で設定どおり、暗いほど多い（明るさに反比例）
    float soot = g1.z;
    if (g2.x < -2.5f) soot *= 0.95f / max(dot(saturate(sf.base), float3(0.2126f, 0.7152f, 0.0722f)), 0.005f);
    float3 g = saturate(sf.base) * (1.0f - sf.metallic) * (1.0f - sf.trans);
    if (g2.x > -1.5f) h.ns = normalize(mix(h.ns, h.nsm, saturate(X * 0.1f)));      // 厚い雪は、下の細かい凹凸を埋める
    if (g2.w > 0.0f) {
        // 雪の面のざらつき: 3 cm と 8 mm ほどの起伏の傾き
        float3 q = h.p * 33.0f, r = h.p * 121.0f;
        float3 d = float3(perlin_3d(q.x, q.y, q.z), perlin_3d(q.y + 7.1f, q.z, q.x), perlin_3d(q.z, q.x + 3.7f, q.y))
                 + 0.6f * float3(perlin_3d(r.x, r.y, r.z), perlin_3d(r.y + 7.1f, r.z, r.x), perlin_3d(r.z, r.x + 3.7f, r.y));
        h.ns = normalize(h.ns + 1.6f * g2.w * d);
    }
    sf.base = g;
    // 氷の膜（段階 72）: 車輪に磨かれた圧雪は、ところどころ薄い氷になって灯を映す（つるつる路面）。マテリアルのコートを
    // その氷の膜とし、コートの重みを凍った所の割合にする（大きさ 0.5 m ほどのまだら。縁は少しぼかす）。氷の膜の下は雪のまま
    float cw = saturate(sf.coat_w);
    sf.coat_w = 0.0f;
    if (cw > 0.0f) {
        float u = 1.0f / (1.0f + exp(-1.702f * haku_noise(p + 11.7f, 2.0f)));
        sf.coat_w = cw >= 1.0f ? 1.0f : saturate((cw - u) / 0.06f + 0.5f);
        sf.coat_tint = 1.0f;
    }
    sf.metallic = 0.0f; sf.trans = 0.0f; sf.sss_w = 0.0f; sf.spec_level = 0.0f; sf.diff_r = 0.0f;
    sf.sheen = 0.0f; sf.aniso = 0.0f;
    if (is_ha(sf.flags)) sf.flags &= ~SF_HA;
    sf.flags = (sf.flags & (SF_NO_BUMP_CORR | (7u << SF_SHAPE_SHIFT))) | SF_ORI;
    sf.film_t = X;
    sf.film_ior = g1.y;
    sf.aniso_rot = soot;
    sf.T = 0.0f;
    sf.sheen_r = 0.0f;
    if (g1.w > 0.0f && primary && foot > 0.0f) {
        // カメラから直接見えるときだけ、結晶の面を数える（唐紙の雲母と同じ升目）
        float lv = floor(log2(max(foot, 1e-7f))), s = sqrt(g1.w), cell = max(exp2(lv), s);
        sf.T = float3(floor(p / cell), cell > s ? lv : 64.0f);
        sf.sheen_r = cell * cell / g1.w;
    }
}

// --- 織物（段階 49） ---
// 経糸と緯糸のどちらが上に出ているかを組織（循環 n、飛び s）で決め、上の糸の向きを糸の軸にする。組織は「経糸 i の i s − j ≡ 0 (mod n) の
// 緯糸 j だけが経糸の上に出る」（経の面）。文様の所は、経と緯を入れ替えた緯の面になる（緞子なら同じ糸で、向きだけが変わる）
struct Ori {
    float2 w;        // 経糸・緯糸の間隔（m）
    float  tb, tr;   // 糸の端の傾き tanψ、糸の幅の丸み tanρ
    int    n, s, si; // 循環、飛び、飛びの逆数（mod n）
    uint   th;       // 文様の糸（0 文様なし, 1 地の緯糸, 2 色の緯糸, 3 金箔, 4 銀箔）
    uint   pat;      // 文様
    float  size, line, yure;
    bool   back;     // 裏から見ている（経と緯が逆になる）
    uint   seed;
};
struct OriPt {
    uint  kind;      // 0 経糸, 1 地の緯糸, 2 文様の緯糸, 3 箔
    float sa, sc;    // 糸に沿った傾き、幅の向きの傾き（高さの勾配）
    float d;         // 一番高い所からの深さ（m）
    float a, c;      // 浮きの中心からの距離（m）、幅の中の場所（−1〜1）
    int   id;        // 糸の番号
};

// 文様: p は文様の大きさを 1 とした座標、ln は線の太さ
inline bool ori_pattern(device const float* tab, uint pat, float2 p, float ln) {
    if (pat == 1u) {                   // 市松
        return ((int(floor(p.x)) + int(floor(p.y))) & 1) != 0;
    } else if (pat == 2u) {            // 七宝: 円を 4 分の 1 ずつ重ねた、花びらの形と、円の真ん中の小さな菱
        float2 q = p * 2.0f, b = floor(q);
        float d1 = 9.0f, d2 = 9.0f;
        for (int y = -1; y <= 2; y++) for (int x = -1; x <= 2; x++) {
            float2 k = b + float2(x, y);
            if (((int(k.x) + int(k.y)) & 1) != 0) continue;
            float d = length(q - k);
            if (d < d1) { d2 = d1; d1 = d; if (abs(q.x - k.x) + abs(q.y - k.y) < 1.6f * ln) return true; }
            else d2 = min(d2, d);
        }
        return d2 < 1.0f - 0.35f * ln;
    } else if (pat == 3u) {            // 青海波: 下の段ほど手前
        for (int j = int(floor((p.y - 0.5f) * 4.0f)); j <= int(floor(p.y * 4.0f)) + 2; j++) {
            float2 k = float2(0.5f * float(j & 1), 0.25f * float(j));
            k.x += floor(p.x - k.x + 0.5f);
            float d = length(p - k);
            if (d < 0.5f) return fract(d * 8.0f + 0.5f * ln) > 1.0f - clamp(3.5f * ln, 0.05f, 0.95f);
        }
        return false;
    } else if (pat == 4u) {            // 立涌
        float c = 0.17f * cos(2.0f * PI * p.y / 1.5f), x = p.x * 2.0f;
        for (int k = int(floor(x)) - 1; k <= int(floor(x)) + 2; k++) {
            if (abs(x - float(k) - ((k & 1) != 0 ? 2.0f * c : -2.0f * c)) < ln) return true;
        }
        return false;
    } else if (pat == 5u) {            // 麻の葉: 正三角形の格子と、三角形の真ん中から角への線
        float y = p.y * 1.1547005f, x = p.x - 0.5f * y;
        float a = fract(x), b = fract(y);
        if (a + b > 1.0f) { a = 1.0f - a; b = 1.0f - b; }
        float c = 1.0f - a - b, lo = min(a, min(b, c)), hi = max(a, max(b, c)), mid = 1.0f - lo - hi;
        return lo * 0.8660254f < 0.5f * ln || (mid - lo) * 0.5f < 0.5f * ln;
    } else if (pat == 6u) {            // 亀甲: 六角形と、中の一回り小さな六角形、真ん中の花
        const float2 r = float2(1.0f, 1.7320508f);
        float2 a = p - r * floor(p / r + 0.5f), b = p - 0.5f * r;
        b -= r * floor(b / r + 0.5f);
        float2 g = dot(a, a) < dot(b, b) ? a : b, q = abs(g);
        float d = 0.5f - max(q.x, 0.5f * q.x + 0.8660254f * q.y), l = length(g);   // 縁までの距離
        if (d < 0.5f * ln || (d > 1.1f * ln && d < 1.5f * ln)) return true;
        return l < 0.15f + 0.07f * cos(6.0f * atan2(g.x, g.y)) && l > 0.035f;
    } else if (pat == 7u) {            // 桐紋を 1 段ごとに半分ずらして並べる（唐紙と同じ型）
        float row = floor(p.y + 0.5f);
        float2 d = float2(p.x - 0.5f * fmod(abs(row), 2.0f), p.y - row);
        d.x -= floor(d.x + 0.5f);
        float2 v = d * 2.4f;
        if (max(abs(v.x), abs(v.y)) >= 1.0f) return false;
        uint2 i = uint2(clamp(float2(v.x + 1.0f, 1.0f - v.y) * 256.0f, 0.0f, 511.0f));
        return tab[TAB_KARA_KIRI + i.y * 512u + i.x] > 0.0f;
    }
    return false;
}

inline int ori_mod(int a, int n) { int k = a % n; return k < 0 ? k + n : k; }

// 浮きの端から bend の長さで、傾きが 0 から tanψ まで増える（Sadeghi らが繻子に合わせた傾きの並び 0, 18, 32, 32 度と同じ形）。
// a は浮きの中心からの距離、l は浮きの長さの半分。戻り値は傾き、dp に中央からの深さを入れる
inline float ori_bend(float a, float l, float bend, float tb, thread float& dp) {
    bend = min(bend, l);
    float q = clamp((l - abs(a)) / bend, 0.0f, 1.0f), S, I;
    if (q >= 0.5f) { S = 1.125f * (1.0f - q); I = 0.5625f * (1.0f - q) * (1.0f - q); }
    else if (q >= 0.33333333f) { float e = 0.5f - q; S = 0.5625f + 2.625f * e; I = 0.140625f + 0.5625f * e + 1.3125f * e * e; }
    else { S = 1.0f; I = 0.2708333f + 0.33333333f - q; }
    dp = bend * tb * I;
    return a > 0.0f ? -tb * S : tb * S;
}

// p: x 経糸の並ぶ向き（緯糸に沿う）、y 経糸に沿う向き（m）
inline OriPt ori_at(device const float* tab, thread const Ori& O, float2 p) {
    OriPt r;
    if (O.yure > 0.0f) {
        // 糸の幅と通り道のゆらぎ（なめらかな場所のずれなので、糸の間にすき間はできない）
        float2 g = p / O.w;
        p += O.yure * 0.22f * O.w * float2(perlin_2d(g.x * 0.83f + 3.1f, p.y / (9.0f * O.w.x)), perlin_2d(p.x / (9.0f * O.w.y) - 1.7f, g.y * 0.79f));
    }
    float2 g = p / O.w, ci = floor(g), f = g - ci;
    int i = int(ci.x), j = int(ci.y);
    r.d = 0.0f;
    if (O.n < 2) {                     // 並んだ経糸だけ（織らない）
        r.kind = 0u; r.id = i; r.sa = 0.0f; r.a = p.y; r.c = 2.0f * f.x - 1.0f;
        r.sc = -O.tr * r.c; r.d = 0.25f * O.w.x * O.tr * r.c * r.c;
        return r;
    }
    bool pt = O.th > 0u && ori_pattern(tab, O.pat, (ci + 0.5f) * O.w / O.size, O.line);
    bool weft = pt != O.back;          // 緯の面
    int k = ori_mod(i * O.s - j, O.n);
    float l;
    bool warp = weft ? k == 0 : k != 0;
    float pa = warp ? O.w.y : O.w.x;
    if (weft == warp) { r.a = ((warp ? f.y : f.x) - 0.5f) * pa; l = 0.5f * pa; }   // 1 本だけ上に出た所
    else {
        int m = warp ? O.n - k : ori_mod(k * O.si, O.n);
        r.a = (float(m) + (warp ? f.y : f.x) - 0.5f * float(O.n + 1)) * pa;
        l = 0.5f * float(O.n - 1) * pa;
    }
    r.id = warp ? i : j;
    r.c = 2.0f * (warp ? f.x : f.y) - 1.0f;
    r.kind = warp ? 0u : pt && O.th > 1u ? O.th > 2u && !O.back ? 3u : 2u : 1u;
    float dp, tr = O.tr, tb = O.tb;
    if (r.kind == 3u) {
        if (abs(r.c) > 0.88f) {        // 箔の糸のすき間から見える、地の緯糸
            r.kind = 1u; r.sa = 0.0f; r.sc = 0.0f; r.d = 0.3f * O.w.y;
            return r;
        }
        tr = 0.0f; tb *= 0.35f;        // 箔の糸は平たく、硬いので、あまり曲がらない
    }
    r.sa = ori_bend(r.a, l, 1.6f * pa, tb, dp);
    r.sc = -tr * r.c;
    r.d = dp + 0.25f * (warp ? O.w.x : O.w.y) * tr * r.c * r.c;
    return r;
}

// 織り機のむら。p を打ち込みのむらの分だけずらし、mu に（織段, 筬筋, 筬の羽の中の場所 −1〜1, 節の太さ）、sl に節のふくらみの勾配を返す
//   織段: 緯糸の打ち込みの強さと、糸巻き（管）を替えた所で、布を横切る帯が出る。機を止めた所には細い段が残る
//   筬筋: 経糸は 4 本ずつ筬の羽の間を通るので、羽ごとの張りの違いが、布の端から端まで続く縦の筋になる
//   節: 緯糸のところどころの、太くなった所（長さ 1〜3 cm）
inline void ori_hata(thread float2& p, float2 w, float hata, float fushi, uint seed, thread float4& mu, thread float2& sl) {
    mu = 0.0f; sl = 0.0f;
    if (hata > 0.0f) {
        float y = p.y, o = float(seed & 1023u) * 0.37f;
        float g = y / 0.045f + 0.6f * perlin_2d(y * 11.0f, o), k = floor(g), f = g - k;
        float4 r = hash4(hash_u(uint(int(k)) * 0x9e3779b9u ^ seed)), r1 = hash4(hash_u(uint(int(k) + 1) * 0x9e3779b9u ^ seed));
        // 管の替わり目は 2 mm ほどでつながり、3 回に 1 回ほど、止めた所の細い段（幅 1 mm）が残る
        float t = smoothstep(0.95f, 1.0f, f), e = (1.0f - f) * 0.045f / 0.0005f;
        mu.x = mix(r.x, r1.x, t) * 1.6f - 0.8f + 1.1f * perlin_2d(y * 60.0f, o + 5.0f) + (r.y < 0.35f ? 1.8f * exp(-e * e) : 0.0f);
        p.y += hata * (0.0016f * perlin_2d(y * 40.0f, o + 9.0f) + 0.0004f * perlin_2d(y * 170.0f, o + 2.0f));
        float d = p.x / (4.0f * w.x), c = floor(d), h = hash4(hash_u(uint(int(c)) * 0x2c1b3c6du ^ seed ^ 0x77u)).x * 2.0f - 1.0f;
        mu.y = 1.6f * h * h * h + 0.9f * perlin_2d(p.x * 140.0f, o + 3.0f);
        mu.z = 2.0f * (d - c) - 1.0f;
    }
    if (fushi > 0.0f) {
        const float2 cl = float2(0.035f, 0.0024f);
        float2 q = p / cl, b = floor(q);
        for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
            float2 ci = b + float2(x, y);
            float4 r = hash4(hash_cell(ci, seed ^ 0x5151u)), r2 = hash4(hash_u(hash_cell(ci, seed ^ 0x5151u) ^ 0x5bd1e995u));
            if (r.x >= 0.12f * fushi) continue;
            // 緯糸 1 本の真ん中に置く。長さの向きは端で細くなり、幅は緯糸の 1.5 倍まで
            float2 k0 = (ci + 0.2f + 0.6f * r.yz) * cl;
            k0.y = (floor(k0.y / w.y) + 0.5f) * w.y;
            float l = 0.005f + 0.011f * r2.x, sw = 0.75f * w.y, dx = (p.x - k0.x) / l, dy = (p.y - k0.y) / sw;
            float a = (0.4f + 0.6f * r2.y) * exp(-dx * dx * dx * dx) * exp(-dy * dy);
            if (a < 1e-3f) continue;
            mu.w = max(mu.w, a);
            sl.y += 0.55f * a * 2.0f * dy;        // ふくらみの勾配（幅の向き）
            p.y -= 0.42f * a * dy * sw;           // 緯糸が太る分、まわりの糸を押しのける
        }
    }
}

// 織物の面: p は面の座標（m）、n は見ている側の法線、eu・ev は p の x・y の向き（ワールド。n に垂直）
inline void ori_surface(thread Surf& sf, thread Hit& h, device const float* tab, device const GMaterial& m, float2 p, float3 wo, float3 n,
                        float3 eu, float3 ev, uint seed, bool front) {
    Ori O;
    O.w = m.ita.xy; O.tb = m.ita.z; O.tr = m.ita.w;
    O.n = int(m.ita2.x); O.s = int(m.ita2.y); O.th = uint(m.ita2.w); O.si = 1;
    for (int k = 1; k < O.n; k++) if (ori_mod(k * O.s, O.n) == 1) O.si = k;
    O.pat = uint(m.ita3.x); O.size = m.ita3.y; O.line = m.ita3.z; O.yure = m.ita3.w;
    O.back = !front; O.seed = seed;
    float4 mu;
    float2 fl;
    ori_hata(p, O.w, m.washi.x, m.washi.y, seed, mu, fl);
    // 糸の高さの分だけ、見る向きに沿って奥の点へ進む（斜めから見ると、こちらを向いた面が広く、向こうを向いた面が狭く見える）
    float2 V = float2(dot(wo, eu), dot(wo, ev)) / max(dot(wo, n), 0.12f);
    OriPt r = ori_at(tab, O, p);
    float H = O.tb * 0.605f * 1.6f * max(O.w.x, O.w.y) + 0.25f * O.tr * max(O.w.x, O.w.y);
    if (H > 0.0f && dot(V, V) > 1e-4f) {
        float d0 = 0.0f, dz = H / 8.0f;
        for (int k = 0; k <= 8; k++) {
            float d = dz * float(k);
            r = ori_at(tab, O, p - V * d);
            if (r.d <= d) break;
            d0 = d;
        }
        float d1 = d0 + dz;
        for (int k = 0; k < 3; k++) {
            float d = 0.5f * (d0 + d1);
            OriPt q = ori_at(tab, O, p - V * d);
            if (q.d <= d) { d1 = d; r = q; } else d0 = d;
        }
    }
    float3 A = r.kind == 0u ? ev : eu, C = r.kind == 0u ? eu : ev;
    float4 rn = hash4(hash_u(uint(r.id) * 0x9e3779b9u ^ (r.kind == 0u ? 0x51f15e35u : 0x2c1b3c6du) ^ seed));
    float sa = r.sa, sc = r.sc, yaw = 0.0f;
    if (O.yure > 0.0f) {
        // 布のゆるみ（数 mm〜数 cm のゆるい起伏）、糸ごとの張り、繊維のよじれ
        float2 g = float2(perlin_2d(p.x * 70.0f, p.y * 45.0f + 8.0f), perlin_2d(p.x * 45.0f - 4.0f, p.y * 70.0f))
                 + 0.7f * float2(perlin_2d(p.x * 260.0f, p.y * 210.0f + 2.0f), perlin_2d(p.x * 210.0f - 9.0f, p.y * 260.0f));
        sa += O.yure * (0.015f * (r.kind == 0u ? g.y : g.x) + 0.04f * (rn.x - 0.5f));
        sc += O.yure * 0.015f * (r.kind == 0u ? g.x : g.y);
        yaw = O.yure * (0.07f * perlin_2d(r.c * 4.0f + 37.0f * rn.y, r.a * 900.0f + 91.0f * rn.z) + 0.05f * (rn.w - 0.5f));
    }
    // 織り機のむら: 織段は経糸の沈みの深さと緯糸の傾き・濃さ、筬筋は経糸の張りと寄り方を変える
    float tone = 1.0f;
    if (m.washi.x > 0.0f) {
        float M = m.washi.x;
        sa *= max(1.0f + M * (0.22f * mu.x + (r.kind == 0u ? 0.22f * mu.y : 0.0f)), 0.2f);
        if (r.kind == 0u) { sa += 0.030f * M * mu.x; sc += M * (0.045f * mu.y - 0.05f * mu.z); tone += M * 0.05f * mu.y; }
        else { sc += 0.030f * M * mu.x; tone += M * 0.07f * mu.x; }
    }
    if (mu.w > 0.0f) {
        if (r.kind == 0u) sa -= fl.y; else sc -= fl.y;
        if (r.kind != 0u) tone += 0.12f * mu.w;
    }
    // まわりの糸が空を隠す高さ（見えている点から、糸の前後と左右へ、糸の間隔の何倍かずつ離れた所の深さとの差）
    float4 hz = 0.0f;
    if (r.kind != 3u && O.n > 1 && H > 0.0f) {
        float2 q0 = p - V * r.d, ax = r.kind == 0u ? float2(0.0f, 1.0f) : float2(1.0f, 0.0f), cx = ax.yx;
        if (dot(cross(n, A), C) < 0.0f) cx = -cx;
        float pa = dot(abs(ax), O.w), pc = dot(abs(cx), O.w);
        const float st[4] = {0.3f, 0.7f, 1.3f, 2.2f};
        for (int k = 0; k < 4; k++) {
            float ta = st[k] * pa, tc = st[k] * pc;
            hz = max(hz, float4(float2(r.d - ori_at(tab, O, q0 + ax * ta).d, r.d - ori_at(tab, O, q0 - ax * ta).d) / ta,
                                float2(r.d - ori_at(tab, O, q0 + cx * tc).d, r.d - ori_at(tab, O, q0 - cx * tc).d) / tc));
        }
    }
    float4 gp = m.igusa;
    sf.flags &= ~(SF_RADEN | SF_GLOSSY_ANISO);
    sf.metallic = 0.0f; sf.trans = 0.0f; sf.diff_r = 0.0f; sf.sheen = 0.0f; sf.coat_w = 0.0f; sf.sss_w = 0.0f;
    sf.aniso = 0.0f; sf.aniso_rot = 0.0f; sf.film_t = 0.0f; sf.film_ior = 0.0f; sf.T = 0.0f;
    if (r.kind == 3u) {
        // 箔の糸: 和紙に漆で箔を貼って細く切ったもの。1 本ごとに、ゆるくねじれる
        float tw = gp.w * (2.0f * rn.x - 1.0f + 1.4f * perlin_2d(p.x * 130.0f + 53.0f * rn.y, 31.0f * rn.z));
        float tl = 0.5f * gp.w * perlin_2d(p.x * 420.0f + 17.0f * rn.w, 11.0f * rn.y + 3.0f);
        uint metal = O.th - 3u;
        haku_metal(sf, metal, gp.z);
        sf.flags |= metal << SF_HAKU_SHIFT;
        float3 nn = normalize(n - A * (sa + tl) - C * (sc + tw));
        if (dot(nn, wo) < 0.02f) nn = n;
        h.ns = front ? nn : -nn;
        return;
    }
    if (r.kind == 1u) { if (m.kara.x >= 0.0f) sf.base = m.kara.xyz; }
    else if (r.kind == 2u) sf.base = m.kara2.xyz;
    if (O.yure > 0.0f) sf.base *= 1.0f + O.yure * (0.16f * (rn.y - 0.5f) + 0.07f * perlin_2d(r.c * 5.0f + 29.0f * rn.z, r.a * 1300.0f));
    sf.base *= max(tone, 0.2f);
    float3 nn = normalize(n - A * sa - C * sc);
    float3 T = normalize(A + n * sa);
    if (dot(nn, wo) < 0.02f) { nn = n; T = A; }
    T = normalize(T + yaw * cross(nn, T));
    sf.T = T;
    h.ns = front ? nn : -nn;
    sf.coat_ior = gp.x; sf.film_ior = gp.y;
    sf.coat_alpha = ori_pack(hz.xy); sf.sheen_r = ori_pack(hz.zw);
    sf.flags |= SF_IGUSA | SF_ORI;
}

// --- 葉（段階 54） ---
// PROSPECT-D（Féret, Gitelson, Noble & Jacquemoud 2017）: 葉を、N 枚の板を重ねたものとみなし、色素の量から反射と透過を求める。
// 1 枚の板は Allen ほか 1969、重ねた板は Stokes 1862 の式。380〜720 nm の 10 nm ごとの表は、色素の吸収（葉緑素・カロテノイド・
// アントシアニン cm²/µg、褐色の色素）と、屈折率、水（0.006 cm）と乾いた物質（0.004 g/cm²）の吸収の和（400 nm より短い所は 400 nm の値）
struct HaTab { float4 k; float2 n; };
constant HaTab HA_TAB[35] = {
    {float4(6.48815e-02f, 1.67340e-01f, 6.66747e-02f, 0.5272f), float2(1.5115f, 0.43880f)},
    {float4(6.48815e-02f, 1.67340e-01f, 6.66747e-02f, 0.5272f), float2(1.5115f, 0.43880f)},
    {float4(6.48815e-02f, 1.67340e-01f, 6.66747e-02f, 0.5272f), float2(1.5115f, 0.43880f)},
    {float4(7.14914e-02f, 1.65882e-01f, 5.09515e-02f, 0.5172f), float2(1.5081f, 0.25200f)},
    {float4(6.98193e-02f, 1.67164e-01f, 4.54286e-02f, 0.5072f), float2(1.5032f, 0.14268f)},
    {float4(7.24491e-02f, 1.67551e-01f, 4.38612e-02f, 0.4972f), float2(1.5002f, 0.08096f)},
    {float4(7.37942e-02f, 1.69569e-01f, 4.47865e-02f, 0.4852f), float2(1.4980f, 0.04384f)},
    {float4(5.87747e-02f, 1.67441e-01f, 4.64136e-02f, 0.4733f), float2(1.4955f, 0.02664f)},
    {float4(4.38733e-02f, 1.51672e-01f, 4.88393e-02f, 0.4608f), float2(1.4937f, 0.01830f)},
    {float4(3.97273e-02f, 1.37008e-01f, 5.19406e-02f, 0.4504f), float2(1.4923f, 0.01385f)},
    {float4(3.67757e-02f, 1.33271e-01f, 5.71515e-02f, 0.4401f), float2(1.4910f, 0.01121f)},
    {float4(2.96622e-02f, 1.20655e-01f, 6.29224e-02f, 0.4272f), float2(1.4896f, 0.01029f)},
    {float4(1.90485e-02f, 9.90044e-02f, 6.77709e-02f, 0.4144f), float2(1.4880f, 0.00967f)},
    {float4(9.70081e-03f, 7.59473e-02f, 7.04719e-02f, 0.4057f), float2(1.4861f, 0.00931f)},
    {float4(4.33379e-03f, 5.32106e-02f, 7.16821e-02f, 0.3962f), float2(1.4836f, 0.00920f)},
    {float4(4.06899e-03f, 3.25209e-02f, 7.23492e-02f, 0.3867f), float2(1.4807f, 0.00920f)},
    {float4(6.78640e-03f, 1.56048e-02f, 7.20633e-02f, 0.3654f), float2(1.4774f, 0.00920f)},
    {float4(9.30939e-03f, 4.18898e-03f, 6.81398e-02f, 0.3511f), float2(1.4739f, 0.00920f)},
    {float4(1.10480e-02f, 2.13163e-13f, 5.96515e-02f, 0.3401f), float2(1.4701f, 0.00920f)},
    {float4(1.35979e-02f, 0.00000e+00f, 4.84808e-02f, 0.3223f), float2(1.4662f, 0.00920f)},
    {float4(1.69452e-02f, 0.00000e+00f, 3.74120e-02f, 0.3019f), float2(1.4624f, 0.00921f)},
    {float4(1.94191e-02f, 0.00000e+00f, 2.68029e-02f, 0.2821f), float2(1.4588f, 0.00921f)},
    {float4(2.08540e-02f, 0.00000e+00f, 1.87401e-02f, 0.2636f), float2(1.4559f, 0.00921f)},
    {float4(2.31769e-02f, 0.00000e+00f, 1.28011e-02f, 0.2463f), float2(1.4533f, 0.00922f)},
    {float4(2.65303e-02f, 0.00000e+00f, 8.41103e-03f, 0.2302f), float2(1.4510f, 0.00922f)},
    {float4(2.79776e-02f, 0.00000e+00f, 5.39765e-03f, 0.2156f), float2(1.4492f, 0.00922f)},
    {float4(3.12475e-02f, 0.00000e+00f, 3.45303e-03f, 0.2020f), float2(1.4480f, 0.00922f)},
    {float4(3.90136e-02f, 0.00000e+00f, 2.25247e-03f, 0.1890f), float2(1.4473f, 0.00922f)},
    {float4(4.74949e-02f, 0.00000e+00f, 1.47128e-03f, 0.1768f), float2(1.4468f, 0.00922f)},
    {float4(6.61121e-02f, 0.00000e+00f, 7.84759e-04f, 0.1641f), float2(1.4464f, 0.00922f)},
    {float4(6.89206e-02f, 0.00000e+00f, 2.01097e-04f, 0.1504f), float2(1.4458f, 0.00923f)},
    {float4(3.36710e-02f, 0.00000e+00f, 0.00000e+00f, 0.1370f), float2(1.4451f, 0.00923f)},
    {float4(1.22406e-02f, 0.00000e+00f, 0.00000e+00f, 0.1245f), float2(1.4444f, 0.00923f)},
    {float4(5.42144e-03f, 0.00000e+00f, 0.00000e+00f, 0.1133f), float2(1.4433f, 0.00924f)},
    {float4(2.64340e-03f, 0.00000e+00f, 0.00000e+00f, 0.1024f), float2(1.4417f, 0.00926f)}
};
// 円すい 40° の中と、半球の光が、屈折率 n の面を抜ける割合（n 1.44〜1.51 の 2 次式。差 1e-6 以内）
inline float ha_t40(float n) { n -= 1.46f; return 0.96354728f - (0.12600961f + 0.05151727f * n) * n; }
inline float ha_t90(float n) { n -= 1.46f; return 0.91414041f - (0.14901433f - 0.02626685f * n) * n; }
// 厚さ k の板を拡散光が抜ける割合 (1 − k) e^-k + k² E1(k)。E1 は Abramowitz & Stegun 5.1.53・5.1.56
inline float ha_tau(float k) {
    if (k < 1e-5f) return 1.0f;
    float e = exp(-k), E;
    if (k < 1.0f) E = -log(k) - 0.57721566f + k * (0.99999193f + k * (-0.24991055f + k * (0.05519968f + k * (-0.00976004f + k * 0.00107857f))));
    else E = e / k * (0.2677737343f + k * (8.6347608925f + k * (18.0590169730f + k * (8.5733287401f + k))))
             / (3.9584969228f + k * (21.0996530827f + k * (25.6329561486f + k * (9.5733223454f + k))));
    return max((1.0f - k) * e + k * k * E, 0.0f);
}
inline float2 hana_rt(float lam, float4 pg, float sd);
// 波長 lam の（反射, 透過）。pg は葉緑素・カロテノイド・アントシアニン（µg/cm²）・褐色の色素。N が負なら花びら（hana_rt）
inline float2 ha_rt(float lam, float4 pg, float N) {
    if (N < 0.0f) return hana_rt(lam, pg, -N);
    float x = clamp((lam - 380.0f) * 0.1f, 0.0f, 34.0f);
    uint i = min(uint(x), 33u);
    x -= float(i);
    float2 nw = mix(HA_TAB[i].n, HA_TAB[i + 1u].n, x);
    float tau = ha_tau((dot(pg, mix(HA_TAB[i].k, HA_TAB[i + 1u].k, x)) + nw.y) / N);
    float ta = ha_t40(nw.x), t12 = ha_t90(nw.x), t21 = t12 / (nw.x * nw.x), r21 = 1.0f - t21;
    float d = tau * t21 / (1.0f - r21 * r21 * tau * tau);
    float Ta = ta * d, Ra = 1.0f - ta + r21 * tau * Ta, t = max(t12 * d, 1e-6f), r = 1.0f - t12 + r21 * tau * t;
    float Rs, Ts;
    if (r + t >= 0.9999f) {
        Ts = t / (t + (1.0f - t) * (N - 1.0f));
        Rs = 1.0f - Ts;
    } else {
        float D = sqrt((1.0f + r + t) * (1.0f + r - t) * (1.0f - r + t) * (1.0f - r - t));
        float a = (1.0f + r * r - t * t + D) / (2.0f * r), b = min((1.0f - r * r + t * t + D) / (2.0f * t), 1e6f);
        float bi = pow(b, 1.0f - N), b2 = bi * bi, de = 1.0f / (a * a - b2);     // 逆数で書いて、あふれないようにする
        Rs = a * (1.0f - b2) * de;
        Ts = bi * (a * a - 1.0f) * de;
    }
    d = Ta / (1.0f - Rs * r);
    return float2(Ra + Rs * t * d, Ts * d);
}
// RGB の（反射, 透過）。fine なら 9 つの波長（差の RMS 0.0003）、そうでなければ 3 つ（0.008。デノイズ用のアルベドと光子のめやす）で足し合わせる
constant float HA_L9[9] = {430.0f, 470.0f, 510.0f, 530.0f, 550.0f, 570.0f, 600.0f, 630.0f, 660.0f};
constant float3 HA_W9[9] = {float3(0.0801f, -0.0712f, 0.5022f), float3(-0.1080f, 0.0522f, 0.6182f), float3(-0.1779f, 0.2337f, -0.0114f), float3(-0.1681f, 0.2727f, -0.0099f), float3(-0.0463f, 0.2809f, -0.0531f), float3(0.2656f, 0.2161f, -0.0031f), float3(0.6450f, 0.0646f, -0.0443f), float3(0.3770f, -0.0425f, 0.0075f), float3(0.1358f, -0.0079f, -0.0049f)};
constant float HA_L3[3] = {460.0f, 540.0f, 610.0f};
constant float3 HA_W3[3] = {float3(-0.2229f, 0.0408f, 1.0909f), float3(-0.1958f, 0.8832f, -0.0936f), float3(1.3573f, 0.0520f, -0.0328f)};
inline void ha_rgb(float4 pg, float N, bool fine, thread float3& R, thread float3& T) {
    R = 0.0f; T = 0.0f;
    for (uint i = 0u; i < (fine ? 9u : 3u); i++) {
        float2 v = ha_rt(fine ? HA_L9[i] : HA_L3[i], pg, N);
        float3 w = fine ? HA_W9[i] : HA_W3[i];
        R += w * v.x; T += w * v.y;
    }
}
// 面で返る分 ρ はコートのローブが受け持つので、拡散の反射と透過から除く: ρ + (1 − ρ)(Rd + Td) = R + T
inline void ha_set(thread Surf& sf, float3 R, float3 T) {
    float rho = 1.0f - ha_t40(clamp(sf.coat_ior, 1.0f, 1.7f));
    sf.base = saturate((R - rho) / (1.0f - rho));
    sf.spec_tint = saturate(T / (1.0f - rho));
}
inline void ha_wl(thread Surf& sf, float3 lam) {
    float3 R, T;
    for (uint i = 0u; i < 3u; i++) {
        float2 v = ha_rt(lam[i], float4(sf.T, sf.aniso_rot), sf.sheen_r);
        R[i] = v.x; T[i] = v.y;
    }
    ha_set(sf, R, T);
}
constant float2 HA_LOBE[4] = {float2(0.0f, 1.0f), float2(0.663f, 0.93f), float2(1.309f, 0.76f), float2(2.059f, 0.44f)};   // もみじの裂片の向き（ラジアン）と長さ。ha.py の LOBE と同じ
// 葉脈までの近さ（0〜1）。p は葉の付け根を原点、先を (0, 1) とする座標、ft は画素の大きさ（同じ単位）
inline float ha_line(float d, float w, float ft) {
    float e = max(w, ft);
    return w / e * exp(-d * d / (e * e));
}
inline float ha_vein(float2 p, uint kind, float ft) {
    float v = 0.0f;
    if (kind == 1u) {          // いちょう: 付け根から扇に開く、細かい脈
        float r = length(p), th = atan2(p.x, p.y);
        float n = 26.0f * exp2(floor(log2(max(r, 0.06f) * 8.0f)));
        return 0.45f * ha_line(abs(fract(th * n / PI) - 0.5f) * PI / n * r, 0.0035f, ft);
    }
    if (kind == 3u) {          // 花びら: 付け根から扇に開いて、先で枝分かれする細い脈
        float r = length(p), th = atan2(p.x, p.y);
        float n = 7.0f * exp2(floor(log2(max(r, 0.1f) * 4.0f)));
        return ha_line(abs(fract(th * n / PI) - 0.5f) * PI / n * r, 0.004f, ft);
    }
    if (kind == 2u) {          // 桜・欅など: 真ん中の脈と、斜めの脈
        v = ha_line(abs(p.x), 0.013f * (1.2f - saturate(p.y)), ft);
        float y = (p.y - 0.75f * abs(p.x)) * 9.0f;
        return max(v, 0.55f * ha_line(abs(fract(y) - 0.5f) / 9.0f * 0.8f, 0.005f, ft));
    }
    for (int i = -3; i <= 3; i++) {     // もみじ: 付け根から 7 本
        float a = HA_LOBE[abs(i)].x * (i < 0 ? -1.0f : 1.0f), len = HA_LOBE[abs(i)].y;
        float2 d = float2(sin(a), cos(a));
        float u = dot(p, d), w = abs(p.x * d.y - p.y * d.x);
        if (u <= 0.0f || u > len || w > 0.16f) continue;
        v = max(v, ha_line(w, 0.014f * (1.15f - u / len), ft));
        float y = (u - 1.1f * w) * 11.0f;
        v = max(v, 0.4f * ha_line(abs(fract(y) - 0.5f) / 11.0f * 0.67f, 0.0035f, ft) * saturate(2.0f - 14.0f * w));
    }
    return v;
}
// 面の値を葉にする。g1: 葉緑素・カロテノイド・アントシアニンの量、色づきの進み | g2: むら、その大きさ（m）、枯れ、N | g3: 葉の長さ（m）、葉脈の形、葉の中のむら
// UV は、整数の部分が葉の番号、小数の部分が葉の中の位置（addon/blendrt/ha.py の uv_of と同じ）
inline void ha_surface(thread Surf& sf, thread Hit& h, float3 q, float4 g1, float4 g2, float4 g3, uint seed, float foot, bool front, bool fine) {
    float2 id = floor(h.uv), p = (fract(h.uv) - 0.02f) / 0.48f - float2(1.0f, 0.6f);
    uint hs = hash_u(hash_u(uint(int(id.x)) * 0x8da6b343u ^ uint(int(id.y)) * 0xd8163841u) ^ seed), h2 = hash_u(hs);
    float r1 = float(hs & 0xffffu) * (1.0f / 65536.0f), r2 = float(hs >> 16) * (1.0f / 65536.0f), r3 = float(h2 & 0xffffu) * (1.0f / 65536.0f);
    float3 w = q / g2.y + float3(float(seed & 255u), float((seed >> 8) & 255u), 0.0f) * 0.37f;
    float km = saturate(g2.x / 0.35f), ki = saturate(g3.z / 0.35f);     // むらが 0 なら、葉ごとの差も葉脈もない（検証用）
    float ve = ki > 0.0f ? ki * ha_vein(p, uint(g3.y), max(foot, 0.0f) / g3.x) : 0.0f, l = length(p - float2(0.0f, 0.25f));
    float bl = perlin_2d(p.x * 2.6f + 31.0f * r1, p.y * 2.6f + 17.0f * r2);
    // 色づきの進み: 枝ごと、葉ごと、葉の中（縁から進み、脈のまわりは遅れる）
    float t = saturate(g1.w + g2.x * (1.1f * perlin_3d(w.x, w.y, w.z) + 0.7f * (r1 - 0.5f)) + g3.z * (0.5f * (l - 0.45f) + 0.3f * bl - 0.25f * ve));
    // イロハモミジの葉 1 枚の 65 日の測定（Nakashima & Yamakita 2023）の順: 赤の色素が先に増え、そのあと葉緑素が急に減り、最後に赤も半分に減る
    float a = smoothstep(0.35f, 1.0f, t), b = smoothstep(0.12f, 0.75f, t), c = smoothstep(0.8f, 1.0f, t);
    float4 pg = float4(g1.x * mix(1.0f, 0.02f, a), g1.y * mix(1.0f, 0.5f, a), g1.z * (mix(0.08f, 1.0f, b) - 0.5f * c), 0.0f);
    pg.xyz *= (1.0f + 0.4f * km * (r3 - 0.5f)) * (1.0f - 0.55f * ve);
    // 枯れ: 縁と先から褐色になる
    float br = g2.z * mix(1.0f, 0.35f + 1.3f * r2, km);
    br *= saturate(1.0f - 0.45f * ki + g3.z * (1.2f * (l - 0.35f) + 1.2f * bl));
    pg.w = 2.2f * br;
    pg.x *= 1.0f - 0.8f * saturate(br); pg.z *= 1.0f - 0.45f * saturate(br);
    float N = g2.w + 0.7f * ve + 0.8f * saturate(br);
    sf.metallic = 0.0f; sf.trans = 0.0f; sf.sss_w = 0.0f; sf.spec_level = 0.0f; sf.diff_r = 0.0f; sf.sheen = 0.0f; sf.aniso = 0.0f; sf.film_t = 0.0f;
    sf.coat_w = 1.0f; sf.coat_tint = 1.0f;
    if (!front) sf.coat_alpha = max(sf.coat_alpha, 0.45f);     // 裏は艶がない
    sf.flags = (sf.flags & SF_NO_BUMP_CORR) | SF_DTRANS | SF_HA;
    sf.T = pg.xyz; sf.aniso_rot = pg.w; sf.sheen_r = N;
    float3 R, T;
    ha_rgb(pg, N, fine, R, T);
    ha_set(sf, R, T);
}

// --- 花びら（段階 55） ---
// 花びらを、上の表皮・葉肉・下の表皮の 3 つの層と、2 つの面とみなす（van der Kooi ほか 2016, Stavenga & van der Kooi 2016）。
// 層は Kubelka–Munk の式で、色素（アントシアニン）は表皮だけにある。重ねた層の反射と透過は、層のあいだの往復を足し合わせる。
// 吸収の係数は葉と同じ表（PROSPECT-D）で、拡散光の K は吸収の 2 倍とする。pg: 光の来る側の表皮と向こうの表皮のアントシアニン（µg/cm²）、
// 水と乾いた物質の量（葉の何倍か）、褐色の色素。sd: 散乱の強さ S × 厚さ
constant float HANA_EP = 0.15f;      // 表皮 1 枚の厚さの割合
// 厚さ 1 の層の（反射, 透過）。K・S は吸収と散乱 × 厚さ
inline float2 hana_km(float K, float S) {
    float B = sqrt(K * (K + 2.0f * S));
    float sh = B > 1e-4f ? sinh(B) / B : 1.0f + B * B / 6.0f;
    float de = 1.0f / ((K + S) * sh + cosh(B));
    return float2(S * sh * de, de);
}
// 上の重ね（光の来る側から見た反射 a.x、向こうから見た反射 a.y、透過 a.z）の下に、反射 r・透過 t の層を足す
inline float3 hana_add(float3 a, float2 l) {
    float d = 1.0f / (1.0f - a.y * l.x);
    return float3(a.x + a.z * a.z * l.x * d, l.x + l.y * l.y * a.y * d, a.z * l.y * d);
}
// 紫陽花の萼（段階 56）: デルフィニジン 3-グルコシド 1 µg/cm² の吸収係数（自然対数）。赤い形（λmax 531 nm、ε 5400 /M/cm）と、
// Al³⁺ とアシルキナ酸と結んだ青い形（λmax 580 nm、ε 19400 /M/cm）を、Al³⁺ と結んだ割合 al で混ぜる（λmax と ε は Ito ほか 2018 の
// 0.1 mM の溶液の値。分子量 465）。帯の形は波数のガウスで、半値幅（赤 3600 /cm、青 4200 /cm）は見積もり
inline float ajisai_k(float lam, float al) {
    float v = 1e7f / lam;
    float dr = (v - 1e7f / 531.0f) * (2.3548f / 3600.0f), db = (v - 1e7f / 580.0f) * (2.3548f / 4200.0f);
    return (1.0f - al) * 0.02674f * exp(-0.5f * dr * dr) + al * 0.09606f * exp(-0.5f * db * db);
}
inline float2 hana_rt(float lam, float4 pg, float sd) {
    float x = clamp((lam - 380.0f) * 0.1f, 0.0f, 34.0f);
    uint i = min(uint(x), 33u);
    x -= float(i);
    float4 k = mix(HA_TAB[i].k, HA_TAB[i + 1u].k, x);
    float2 nw = mix(HA_TAB[i].n, HA_TAB[i + 1u].n, x);
    float rs = 1.0f - ha_t40(nw.x);
    float3 a = float3(rs, rs, 1.0f - rs);
    if (pg.w >= 2.0f) {
        // 紫陽花: 色素は表皮のすぐ下の層（2 層目）の細胞にあり、表皮には色がない（Ito ほか 2019）。pg.w = 2 + Al³⁺ と結んだ割合
        float bg = 2.0f * nw.y * pg.z, kk = 2.0f * ajisai_k(lam, saturate(pg.w - 2.0f));
        float2 ep = hana_km(HANA_EP * bg, HANA_EP * sd);
        a = hana_add(a, ep);
        a = hana_add(a, hana_km(kk * pg.x + HANA_EP * bg, HANA_EP * sd));
        a = hana_add(a, hana_km((1.0f - 4.0f * HANA_EP) * bg, (1.0f - 4.0f * HANA_EP) * sd));
        a = hana_add(a, hana_km(kk * pg.y + HANA_EP * bg, HANA_EP * sd));
        a = hana_add(a, ep);
        a = hana_add(a, float2(rs, 1.0f - rs));
        return a.xz;
    }
    float bg = 2.0f * (nw.y * pg.z + pg.w * k.w);       // 色素のほかの吸収は、厚さに沿って一様
    a = hana_add(a, hana_km(2.0f * k.z * pg.x + HANA_EP * bg, HANA_EP * sd));
    a = hana_add(a, hana_km((1.0f - 2.0f * HANA_EP) * bg, (1.0f - 2.0f * HANA_EP) * sd));
    a = hana_add(a, hana_km(2.0f * k.z * pg.y + HANA_EP * bg, HANA_EP * sd));
    a = hana_add(a, float2(rs, 1.0f - rs));
    return a.xz;
}
// 面の値を花びらにする。g1: 満開のときのアントシアニン（µg/cm²）、裏の表皮の割合、咲き進み（0 = 蕾、0.5 = 満開、1 = 散りぎわ）、付け根の濃さ |
// g2: むら、その大きさ（m）、しおれ（褐色）、厚さ（mm） | g3: 花びらの長さ（m）、3、花びらの中のむら、散乱の係数（1/mm）
inline void hana_surface(thread Surf& sf, thread Hit& h, float3 q, float4 g1, float4 g2, float4 g3, uint seed, float foot, bool front, bool fine) {
    float2 id = floor(h.uv), p = (fract(h.uv) - 0.02f) / 0.48f - float2(1.0f, 0.6f);
    uint hs = hash_u(hash_u(uint(int(id.x)) * 0x8da6b343u ^ uint(int(id.y)) * 0xd8163841u) ^ seed);
    float r1 = float(hs & 0xffffu) * (1.0f / 65536.0f), r2 = float(hs >> 16) * (1.0f / 65536.0f);
    float3 w = q / g2.y + float3(float(seed & 255u), float((seed >> 8) & 255u), 0.0f) * 0.37f;
    float km = saturate(g2.x / 0.35f), ki = saturate(g3.z / 0.35f);
    float ve = ki > 0.0f ? ki * ha_vein(p, 3u, max(foot, 0.0f) / g3.x) : 0.0f;
    // 咲き進み: 蕾のうちは濃く、開くと薄まり、散りぎわにさらに少し抜ける。花ごと（場所）と花びらごとにずらす
    float t = saturate(g1.z + g2.x * (0.6f * perlin_3d(w.x, w.y, w.z) + 0.3f * (r1 - 0.5f)));
    float a = g1.x * (1.0f + 2.0f * (1.0f - smoothstep(0.0f, 0.55f, t)) - 0.3f * smoothstep(0.55f, 1.0f, t));
    a *= (1.0f + 0.5f * km * (r2 - 0.5f)) * (1.0f + g1.w * exp(-3.5f * saturate(p.y)) * mix(1.0f, 0.75f + 0.5f * r1, ki)) * (1.0f + 0.35f * ve);
    float br = g2.z * mix(1.0f, 0.4f + 1.2f * r2, km) * (1.0f + g3.z * (1.2f * saturate(p.y) - 0.5f));
    float sd = max(g3.w * g2.w * (1.0f - 0.35f * ve), 1e-3f);     // 脈は空気が少なく、透けやすい
    float a2 = a * saturate(g1.y);
    sf.metallic = 0.0f; sf.trans = 0.0f; sf.sss_w = 0.0f; sf.spec_level = 0.0f; sf.diff_r = 0.0f; sf.sheen = 0.0f; sf.aniso = 0.0f; sf.film_t = 0.0f;
    sf.coat_w = 1.0f; sf.coat_tint = 1.0f;
    if (front) sf.coat_alpha = max(sf.coat_alpha, 0.36f);    // 内側（上の表皮）は円すいの細胞で、艶がない
    sf.flags = (sf.flags & SF_NO_BUMP_CORR) | SF_DTRANS | SF_HA;
    sf.T = float3(front ? a : a2, front ? a2 : a, g2.w / 0.25f);
    sf.aniso_rot = g2.z >= 2.0f ? g2.z : max(br, 0.0f); sf.sheen_r = -sd;   // 2 以上は紫陽花（2 + Al³⁺ と結んだ割合）
    float3 R, T;
    ha_rgb(float4(sf.T, sf.aniso_rot), sf.sheen_r, fine, R, T);
    ha_set(sf, R, T);
}

// 面を評価する。和紙（段階 33）なら、繊維のむらで透過と反射の割合を場所ごとに変える（厚い所ほど透過が減って
// 反射が増え、反射と透過の和は変えない）。まっすぐ抜ける割合も厚さの分だけ減らす（d^m）
template <bool Inst, typename TR>
inline Surf eval_surface(constant Scene& s, constant Uniforms& U, thread Hit& h, float3 wo, thread const PathInfo& pi, float u_leaf,
                         thread TR& tr) {
    Surf sf = eval_surface_base<Inst>(s, U, h, wo, pi, u_leaf, tr);
    if (FC_TL && (sf.flags & SF_WASHI) != 0u) {
        float4 wp = s.mats[h.leaf].washi;
        if (wp.z > 0.0f && wp.w > 0.0f) {
            // 紙の面の座標: オブジェクトの座標から、幾何法線に一番近い軸を落とす
            INST_REF(I, s, h.inst, h.tm);
            device const GMesh& M = s.meshes[I.info.x];
            OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
            float3 q = obj_point(O, h.p) / wp.w;
            float3 an = abs(obj_inv_dir(O, h.ng));
            float2 p2 = an.x >= an.y && an.x >= an.z ? q.yz : an.y >= an.z ? q.xz : q.xy;
            float m = max(washi_thickness(p2, wp.z), 0.0f);
            float3 T = max(sf.spec_tint, 0.0f), R = max(sf.base, 0.0f);
            float3 Tm = T * m;
            sf.base = max(R + T - Tm, 0.0f);
            sf.spec_tint = Tm;
            sf.film_t = pow(saturate(sf.film_t), m);
        }
    }
    if (FC_EXT && (sf.flags & SF_IGUSA) != 0u) {
        // い草（段階 34）: 莖ごとの色とゆがみ、目（経糸）のくぼみで傾く莖の軸。オブジェクトの座標で、莖の軸に沿った v と
        // 莖の並ぶ向きの u（幾何法線に一番近い軸と莖の軸を除いた軸）
        float4 gp = s.mats[h.leaf].igusa;
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        float3 q = obj_point(O, h.p);
        float3 on = obj_normal(O, h.ng);
        float3 an = abs(on);
        uint nax = an.x >= an.y && an.x >= an.z ? 0u : an.y >= an.z ? 1u : 2u;
        uint tax = (sf.flags >> 12) & 3u;
        if (tax == nax || tax > 2u) {
            sf.flags &= ~SF_IGUSA;   // 莖が面に立つ向き: ふつうの BSDF にする
        } else {
            uint uax = 3u - tax - nax;
            float tilt, yaw, yure = s.mats[h.leaf].kara.x;
            if (yure > 0.0f) {
                igusa_weave(sf, float2(q[uax], q[tax]), gp, yure, hash_u(as_type<uint>(O.gmul.w)), tilt, yaw);
            } else {
                int si = int(floor(q[uax] / gp.x));
                uint hs = hash_u(uint(si) * 0x9e3779b9u + 0x7f4a7c15u);
                uint hs2 = hash_u(hs);
                float r1 = float(hs & 0xffffu) * (1.0f / 65536.0f), r2 = float(hs >> 16) * (1.0f / 65536.0f);
                float r3 = float(hs2 & 0xffffu) * (1.0f / 65536.0f);
                // 莖ごとの明るさと緑み
                sf.base *= (1.0f + 0.5f * gp.w * (2.0f * r1 - 1.0f)) * float3(1.0f, 1.0f + 0.25f * gp.w * (2.0f * r2 - 1.0f), 1.0f);
                // 目: 経糸の線（v が目の幅の整数倍）のところで莖が沈む（幅が目の 0.12 倍のガウスの形のくぼみの勾配で傾く）
                float v = q[tax];
                float x = (v - gp.y * round(v / gp.y)) / (0.12f * gp.y);
                tilt = gp.z * 0.6f * x * exp(0.5f * (1.0f - x * x));
                yaw = 0.15f * gp.w * (2.0f * r3 - 1.0f);   // 莖の向きのゆがみ（色のばらつき 0.2 で ±1.7°）
            }
            float3 et = 0.0f, eu = 0.0f, en = 0.0f;
            et[tax] = 1.0f; eu[uax] = 1.0f; en[nax] = on[nax] >= 0.0f ? 1.0f : -1.0f;
            sf.T = normalize(obj_dir(O, et * cos(tilt) + en * sin(tilt) + eu * yaw));
        }
    }
    if (FC_KARA && (sf.flags & SF_KARA) != 0u) {
        // 唐紙（段階 38）: オブジェクトの座標から幾何法線に一番近い軸を落とした面の上で、文様・摺りむら・薄片の升目を決める
        float4 kp = s.mats[h.leaf].kara, kq = s.mats[h.leaf].kara2;
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        float3 q = obj_point(O, h.p);
        float3 an = abs(obj_inv_dir(O, h.ng));
        float2 p = an.x >= an.y && an.x >= an.z ? q.yz : an.y >= an.z ? q.xz : q.xy;
        float t = kp.x;
        if (kq.x > 0.5f) {
            // 桐紋: 間隔 kq.z の段。1 段ごとに半分ずらす
            float row = floor(p.y / kq.z + 0.5f);
            float2 d = float2(p.x / kq.z - 0.5f * fmod(abs(row), 2.0f), p.y / kq.z - row);
            d.x -= floor(d.x + 0.5f);
            float2 v = d * (2.0f * kq.z / kq.y);   // 紋の幅の半分を 1 とした座標
            float dist = -0.06f;
            if (abs(v.x) < 1.0f && abs(v.y) < 1.0f) {
                float2 g = clamp(float2(v.x + 1.0f, 1.0f - v.y) * 256.0f - 0.5f, 0.0f, 510.999f);
                uint2 i = uint2(g);
                float2 fr = g - float2(i);
                device const float* K = s.bsdf_tab + TAB_KARA_KIRI + i.y * 512u + i.x;
                dist = mix(mix(K[0], K[1], fr.x), mix(K[512], K[513], fr.x), fr.y);
            }
            t *= saturate(dist * 0.5f * kq.y / 0.0003f + 0.5f);   // 縁は 0.3 mm でにじむ
        }
        if (t > 0.0f && kp.w > 0.0f) {
            // 摺りむら: ばれんを使わず手のひらで押すので、雲母の量は 2 cm ほどと 3 mm ほどの大きさで変わる
            float n = 0.8f * perlin_2d(p.x * 45.0f, p.y * 45.0f) + 0.5f * perlin_2d(p.x * 310.0f + 7.7f, p.y * 310.0f - 3.1f);
            t *= max(1.0f + kp.w * 1.5f * n, 0.0f);
        }
        sf.film_t = t;
        sf.film_ior = kp.y;
        sf.aniso = 0.0f; sf.aniso_rot = 0.0f;
        sf.T = 0.0f;
        if (kp.z > 0.0f && pi.foot > 0.0f && pi.depth.x == 0u) {
            // カメラから直接見えるときだけ、薄片を数える。升目は画素ほどの大きさ（2 のべき）か、薄片 1 枚の大きさ
            float lv = floor(log2(max(pi.foot, 1e-7f)));
            float cell = max(exp2(lv), kp.z);
            sf.T = float3(floor(p / cell), cell > kp.z ? lv : 64.0f);
            sf.aniso_rot = cell * cell / (0.25f * PI * kp.z * kp.z);
        }
    }
    if (FC_ITA && (sf.flags & (SF_ITA | SF_TSUCHI)) != 0u) {
        device const GMaterial& m = s.mats[h.leaf];
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        float3 q = obj_point(O, h.p), on = obj_normal(O, h.ng);
        if ((sf.flags & SF_ITA) != 0u) {
            ita_surface(sf, h, O, q, on, m.ita, m.ita2, m.ita3, m.kara, m.kara2);
        } else {
            float3 an = abs(on), eu = float3(1.0f, 0.0f, 0.0f), ev = float3(0.0f, 0.0f, 1.0f);
            float2 p = q.xz;
            if (an.x >= an.y && an.x >= an.z) { p = q.yz; eu = float3(0.0f, 1.0f, 0.0f); }
            else if (an.z > an.y) { p = q.xy; ev = float3(0.0f, 1.0f, 0.0f); }
            tsuchi_surface(sf, h, p, normalize(obj_dir(O, eu)), normalize(obj_dir(O, ev)), m.ita, m.ita2);
        }
    }
    if (FC_ORI && (sf.flags & SF_RADEN) == SF_RADEN && s.mats[h.leaf].ita2.z > 6.5f) {
        device const GMaterial& m = s.mats[h.leaf];
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        bool front = dot(wo, h.ng) >= 0.0f;
        float3 n = front ? h.ns : -h.ns, eu = 0.0f, ev = 0.0f;
        if (dot(n, wo) <= 0.0f) n = front ? h.ng : -h.ng;
        float2 p = 0.0f;
        uint dir = uint(m.kara.w) & 3u;
        bool uv = m.kara.w > 3.5f;
        if (uv) {
            // UV の向き: 三角形の辺から dP/du・dP/dv を求める（曲がった布でも、糸が布に沿って曲がる）
            uint t = 3u * h.tri;
            float2 d1 = M.uv[t + 1u] - M.uv[t], d2 = M.uv[t + 2u] - M.uv[t];
            float3 e1 = xf_dir<Inst>(I, VPOS(M, t + 1u, h.tm) - VPOS(M, t, h.tm)), e2 = xf_dir<Inst>(I, VPOS(M, t + 2u, h.tm) - VPOS(M, t, h.tm));
            float det = d1.x * d2.y - d2.x * d1.y;
            if (abs(det) > 1e-20f) {
                det = det > 0.0f ? 1.0f : -1.0f;
                eu = (e1 * d2.y - e2 * d1.y) * det;
                ev = (e2 * d1.x - e1 * d2.x) * det;
                p = h.uv * m.kara2.w;
                if (dir == 0u) { p = p.yx; float3 e = eu; eu = ev; ev = e; }
            } else uv = false;
        }
        if (!uv) {
            float3 q = obj_point(O, h.p), an = abs(obj_normal(O, h.ng));
            uint nax = an.x >= an.y && an.x >= an.z ? 0u : an.y >= an.z ? 1u : 2u;
            uint tax = dir == nax ? (nax + 2u) % 3u : dir, uax = 3u - tax - nax;
            float3 a = 0.0f, b = 0.0f;
            a[uax] = 1.0f; b[tax] = 1.0f;
            eu = obj_dir(O, a); ev = obj_dir(O, b);
            p = float2(q[uax], q[tax]);
        }
        ev = normalize(ev - n * dot(n, ev));
        eu = normalize(eu - n * dot(n, eu) - ev * dot(ev, eu));
        ori_surface(sf, h, s.bsdf_tab, m, p, wo, n, eu, ev, hash_u(as_type<uint>(O.gmul.w)), front);
    } else if (FC_YU && (sf.flags & SF_RADEN) == SF_RADEN && s.mats[h.leaf].ita2.z > 5.5f) {
        device const GMaterial& m = s.mats[h.leaf];
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        float3 n = dot(wo, h.ng) >= 0.0f ? h.ng : -h.ng, q = obj_point(O, h.p);
        // 角では釉が流れて薄くなり、へこんだ隅では溜まる（漆と同じ測り方）
        float th = 1.0f;
        if (m.ita.y > 0.0f) th = clamp(1.0f - 2.0f * nd_convex(tr, s, h, n, m.ita.y) * (1.0f - m.ita.z), m.ita.z, 2.0f);
        float4 g1 = m.ita, g2 = m.ita2, ft = m.kara;
        if (m.kara2.z > 0.5f) {
            float3 a = yu_kama(M, h);
            g1.x = a.x; g2.x = a.y; ft.w = a.z;
        }
        float3 w = (wo - n * dot(n, wo)) / YU_N;
        w *= -0.001f / sqrt(max(1.0f - dot(w, w), 0.1f));
        yu_surface(sf, h, O, q, normalize(obj_normal(O, h.ng)), obj_point(O, h.p + w) - q, hash_u(as_type<uint>(O.gmul.w)), g1, g2, m.ita3, ft, m.kara2, th, m.igusa, m.washi);
    } else if (FC_URU && (sf.flags & SF_RADEN) == SF_RADEN && s.mats[h.leaf].ita2.z > 2.5f) {
        device const GMaterial& m = s.mats[h.leaf];
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        float3 q = obj_point(O, h.p), an = abs(obj_normal(O, h.ng)), eu = float3(1.0f, 0.0f, 0.0f), ev = float3(0.0f, 0.0f, 1.0f);
        float2 p = q.xz;
        if (an.x >= an.y && an.x >= an.z) { p = q.yz; eu = float3(0.0f, 1.0f, 0.0f); }
        else if (an.z > an.y) { p = q.xy; ev = float3(0.0f, 1.0f, 0.0f); }
        eu = normalize(obj_dir(O, eu)); ev = normalize(obj_dir(O, ev));
        float3 n = dot(wo, h.ng) >= 0.0f ? h.ng : -h.ng;
        // 角では漆が薄くなり、下地が透ける。出っ張りは同じオブジェクトの近くの面の落ち方で測る（まっすぐな角の上で 0.5）
        float th = 1.0f;
        if (m.ita.y > 0.0f) th = clamp(1.0f - 2.0f * nd_convex(tr, s, h, n, m.ita.y) * (1.0f - m.ita.z), m.ita.z, 1.5f);
        float3 w = (wo - n * dot(n, wo)) / 1.53f;
        float2 dv = float2(dot(w, eu), dot(w, ev)) / sqrt(max(1.0f - dot(w, w), 0.1f));
        uru_surface(sf, h, p, hash_u(as_type<uint>(O.gmul.w)), eu, ev, m.ita, m.ita2, m.ita3, th, dv);
    } else if (is_raden(sf.flags)) {
        device const GMaterial& m = s.mats[h.leaf];
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        float3 q = obj_point(O, h.p), an = abs(obj_normal(O, h.ng)), eu = float3(1.0f, 0.0f, 0.0f), ev = float3(0.0f, 0.0f, 1.0f);
        float2 p = q.xz;
        if (an.x >= an.y && an.x >= an.z) { p = q.yz; eu = float3(0.0f, 1.0f, 0.0f); }
        else if (an.z > an.y) { p = q.xy; ev = float3(0.0f, 1.0f, 0.0f); }
        raden_surface(sf, h, p, hash_u(as_type<uint>(O.gmul.w)), normalize(obj_dir(O, eu)), normalize(obj_dir(O, ev)), m.ita, m.ita2, m.ita3);
    } else if (FC_HAKU && (sf.flags & SF_HAKU) != 0u) {
        device const GMaterial& m = s.mats[h.leaf];
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        float3 q = obj_point(O, h.p), an = abs(obj_normal(O, h.ng)), eu = float3(1.0f, 0.0f, 0.0f), ev = float3(0.0f, 0.0f, 1.0f);
        float2 p = q.xz;
        if (an.x >= an.y && an.x >= an.z) { p = q.yz; eu = float3(0.0f, 1.0f, 0.0f); }
        else if (an.z > an.y) { p = q.xy; ev = float3(0.0f, 1.0f, 0.0f); }
        uint metal = min((sf.flags >> SF_HAKU_SHIFT) & 3u, 2u), seed = hash_u(as_type<uint>(O.gmul.w));
        sf.flags &= ~SF_HAKU;       // 箔のない所は、下地のまま
        float2 sl = m.ita2.z > 0.5f ? haku_sunago(sf, p, seed, metal, m.ita, m.ita2, m.ita3) : haku_leaf(sf, p, seed, metal, m.ita, m.ita2);
        if ((sf.flags & SF_HAKU) != 0u) h.ns = normalize(h.ns - normalize(obj_dir(O, eu)) * sl.x - normalize(obj_dir(O, ev)) * sl.y);
    }
    if (FC_NURE && (sf.flags & SF_NURE) != 0u) {
        device const GMaterial& m = s.mats[h.leaf];
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        float3 q = obj_point(O, h.p), an = abs(obj_normal(O, h.ng));
        float2 p = an.x >= an.y && an.x >= an.z ? q.yz : an.z > an.y ? q.xy : q.xz;
        nure_surface(sf, h, s.bsdf_tab, p, hash_u(as_type<uint>(O.gmul.w)), m.ita, m.ita2);
    }
    if (FC_HA && (s.mats[h.leaf].tex1.w & 128) != 0) {
        device const GMaterial& m = s.mats[h.leaf];
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        if (m.ita3.y > 2.5f) hana_surface(sf, h, obj_point(O, h.p), m.ita, m.ita2, m.ita3, hash_u(as_type<uint>(O.gmul.w)), pi.foot, dot(wo, h.ng) >= 0.0f, !(FC_SPEC && U.tl.y != 0u));
        else ha_surface(sf, h, obj_point(O, h.p), m.ita, m.ita2, m.ita3, hash_u(as_type<uint>(O.gmul.w)), pi.foot, dot(wo, h.ng) >= 0.0f, !(FC_SPEC && U.tl.y != 0u));
    }
    if (FC_YUKI && (s.mats[h.leaf].tex1.w & 64) != 0) {
        // 雪（段階 53）: どの素材の上にも載る。上を向いた側の面（なめらかな法線で見る）を、この場所の雪の厚さだけ覆う
        device const GMaterial& m = s.mats[h.leaf];
        INST_REF(I, s, h.inst, h.tm);
        device const GMesh& M = s.meshes[I.info.x];
        OBJ_REF(O, s, (M.flags & 1u) != 0u ? M.src[h.tri] : I.emit.y, h.inst, h.tm);
        float3 nu = dot(wo, h.ng) >= 0.0f ? h.nsm : -h.nsm;
        if (m.yuki2.x < -1.5f || nu.z > m.yuki2.x) {
            float3 q = obj_point(O, h.p), an = abs(obj_normal(O, h.ng));
            float2 p = an.x >= an.y && an.x >= an.z ? q.yz : an.z > an.y ? q.xy : q.xz;
            yuki_surface(sf, h, p, m.yuki, m.yuki2, nu, hash_u(as_type<uint>(O.gmul.w)), pi.foot, pi.depth.x == 0u);
        }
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
inline uint2 hit_id(constant Scene& s, intersection_result<INST_TAGS> r) {
    return resolve_hit(s, r.instance_id, r.primitive_id);
}

// 当たった距離 t より先から調べ直すときの下限（同じ光線なら同じ三角形は同じ t になるので、わずかに先ならよい）
inline float t_after(float t) { return t * (1.0f + 4.0f / 8388608.0f) + 1e-20f; }

// 光線を飛ばす。出発した三角形 self に当たったら（細長い三角形での交差判定の誤差）、その先から調べ直す
template <bool Inst, typename Accel, typename Isect>
inline typename Isect::result_type trace_from(constant Scene& s, thread Isect& isect, Accel accel, ray r, uint2 self TM_PARAM) {
    auto res = isect.intersect(r, accel TM_RAY(tm));
    if (res.type != intersection_type::none && all(hit_id<Inst>(s, res) == self)) {
        r.min_distance = t_after(res.distance);
        res = isect.intersect(r, accel TM_RAY(tm));
    }
    return res;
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
    if (!FC_FOG || U.fog.x <= 0.0f) return 1.0f;
    float2 sp = fog_span(U, o, d, tmax);
    return exp(-U.fog.x * (sp.y - sp.x));
}

// 煙（段階 66、maki.rs の smoke）: 丸いガウスの塊の和の媒質。消散係数は Σ e G(x)（G は正規化したガウス）で、光線に沿った
// 積分は式で解ける（誤差関数）。光は灰色（波長によらない）で、散乱の割合と位相関数の g は一定
constant uint SMOKE_CHUNK = 32u;
constant float SMOKE_ALBEDO = 0.6f;   // maki.rs の SMOKE_ALBEDO
constant float SMOKE_G = 0.6f;        // maki.rs の SMOKE_G
inline float smoke_erf(float x) {
    float a = abs(x), t = 1.0f / (1.0f + 0.3275911f * a);
    float y = 1.0f - (((((1.061405429f * t - 1.453152027f) * t) + 1.421413741f) * t - 0.284496736f) * t + 0.254829592f) * t * exp(-a * a);
    return x < 0.0f ? -y : y;
}
inline float smoke_phi(float x) { return 0.5f + 0.5f * smoke_erf(x * 0.70710678f); }
// 誤差関数の逆（Giles 2010 の単精度の近似）
inline float smoke_erfinv(float x) {
    float w = -log(max((1.0f - x) * (1.0f + x), 1e-30f)), p;
    if (w < 5.0f) {
        w -= 2.5f;
        p = 2.81022636e-08f; p = 3.43273939e-07f + p * w; p = -3.5233877e-06f + p * w; p = -4.39150654e-06f + p * w;
        p = 0.00021858087f + p * w; p = -0.00125372503f + p * w; p = -0.00417768164f + p * w; p = 0.246640727f + p * w;
        p = 1.50140941f + p * w;
    } else {
        w = sqrt(w) - 3.0f;
        p = -0.000200214257f; p = 0.000100950558f + p * w; p = 0.00134934322f + p * w; p = -0.00367342844f + p * w;
        p = 0.00573950773f + p * w; p = -0.0076224613f + p * w; p = 0.00943887047f + p * w; p = 1.00167406f + p * w;
        p = 2.83297682f + p * w;
    }
    return p * x;
}
// 球（中心, 半径）と、光線の区間 t0〜t1 が重なるか
inline bool smoke_sphere(float4 c, float3 o, float3 d, float t0, float t1) {
    float3 q = c.xyz - o;
    float tq = dot(q, d);
    float3 P = q - tq * d;
    return dot(P, P) <= c.w * c.w && tq + c.w >= t0 && tq - c.w <= t1;
}
// 塊 i が光線の区間 t0〜t1 に与える光学的厚さ。tp・s は、塊の中心に一番近い光線上の点と σ（選んだ点を戻すのに使う）
inline float smoke_one(constant Scene& S, uint i, float3 o, float3 d, float t0, float t1, thread float& tp, thread float& s) {
    float4 a = S.smoke_puff[2u * i];
    float e = S.smoke_puff[2u * i + 1u].x;
    if (e <= 0.0f) return 0.0f;
    // 原点を、中心に一番近い光線上の点へずらしてから求める（遠くからでも桁が落ちない）
    float3 D = o - a.xyz;
    tp = -dot(D, d);
    float3 P = D + tp * d;
    s = a.w;
    float is2 = 1.0f / (s * s), q = dot(P, P) * is2;
    if (q > 16.0f) return 0.0f;
    return e * 0.15915494f * is2 * exp(-0.5f * q) * (smoke_phi((t1 - tp) / s) - smoke_phi((t0 - tp) / s));
}
// 光線の区間 t0〜t1 の光学的厚さ
inline float smoke_tau(constant Scene& S, float3 o, float3 d, float t0, float t1) {
    uint nc = as_type<uint>(S.smoke_chunk[0].x);
    if (nc == 0u || !(t1 > t0) || !smoke_sphere(S.smoke_chunk[1], o, d, t0, t1)) return 0.0f;
    float tau = 0.0f;
    for (uint ci = 0; ci < nc; ci++) {
        if (!smoke_sphere(S.smoke_chunk[2u + ci], o, d, t0, t1)) continue;
        for (uint j = 0; j < SMOKE_CHUNK; j++) {
            float tp, s;
            tau += smoke_one(S, ci * SMOKE_CHUNK + j, o, d, t0, t1, tp, s);
        }
    }
    return tau;
}
// 区間の中の点を、消散係数に比例して選ぶ（塊を区間の光学的厚さの割合で 1 つの乱数で選び、その塊の光線に沿った正規分布から
// 区間で切り詰めて選ぶ）。選んだ点の pdf は 消散係数 / 区間の光学的厚さ。返すのは区間の光学的厚さ（0 なら選んでいない）
inline float smoke_pick(constant Scene& S, float3 o, float3 d, float t0, float t1, float2 u, thread float& t) {
    uint nc = as_type<uint>(S.smoke_chunk[0].x);
    if (nc == 0u || !(t1 > t0) || !smoke_sphere(S.smoke_chunk[1], o, d, t0, t1)) return 0.0f;
    float W = 0.0f, r = u.x, ctp = 0.0f, cs = 1.0f;
    for (uint ci = 0; ci < nc; ci++) {
        if (!smoke_sphere(S.smoke_chunk[2u + ci], o, d, t0, t1)) continue;
        for (uint j = 0; j < SMOKE_CHUNK; j++) {
            float tp, s;
            float w = smoke_one(S, ci * SMOKE_CHUNK + j, o, d, t0, t1, tp, s);
            if (!(w > 0.0f)) continue;
            W += w;
            float p = w / W;
            if (r < p) {
                r /= p;
                ctp = tp;
                cs = s;
            } else {
                r = (r - p) / (1.0f - p);
            }
        }
    }
    if (!(W > 0.0f)) return 0.0f;
    float a = smoke_phi((t0 - ctp) / cs), b = smoke_phi((t1 - ctp) / cs);
    float v = clamp(a + u.y * (b - a), 1e-7f, 1.0f - 1e-7f);
    t = clamp(ctp + cs * 1.41421356f * smoke_erfinv(2.0f * v - 1.0f), t0, t1);
    return W;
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

// ---------------------------------------------------------------------------
// HG でない位相関数（段階 82。Cycles の volume_util.h と同じ式）

// Rayleigh: 3/(16π)·(1 + cos²)
inline float rayleigh_phase(float c) {
    return (0.1875f / PI) * (1.0f + c * c);
}

// Draine（Draine 2003）: HG に (1 + α cos²) を掛けたもの。α = 0 で HG、g = 0・α = 1 で Rayleigh
inline float draine_phase(float c, float g, float alpha) {
    if (abs(g) < 1e-3f && alpha > 0.999f) return rayleigh_phase(c);
    if (abs(alpha) < 1e-3f) return hg_phase(c, g);
    float g2 = g * g;
    float d = max(1.0f + g2 - 2.0f * g * c, 1e-6f);
    return ((1.0f - g2) * (1.0f + alpha * c * c)) / ((1.0f + alpha * (1.0f + 2.0f * g2) * (1.0f / 3.0f)) * 4.0f * PI * d * sqrt(d));
}

// 実数の立方根の逆数（Metal には cbrt がないので pow で。負の数も扱う）
inline float inv_cbrt(float x) {
    return sign(x) / pow(abs(x), 1.0f / 3.0f);
}

// Draine の余弦を逆関数で選ぶ（Jendersie・d'Eon 2023 の閉じた式。g がほぼ 0 なら Rayleigh 風の 3 次式）
inline float draine_sample_cos(float g, float alpha, float u) {
    if (abs(g) < 1e-3f && alpha > 0.999f) {
        float a = 2.0f - 4.0f * u;
        float iu = -inv_cbrt(sqrt(1.0f + a * a) + a);
        return clamp(1.0f / iu - iu, -1.0f, 1.0f);
    }
    if (abs(alpha) < 1e-3f) {
        if (abs(g) < 1e-3f) return 1.0f - 2.0f * u;
        float k = (1.0f - g * g) / (1.0f - g + 2.0f * g * u);
        return clamp((1.0f + g * g - k * k) / (2.0f * g), -1.0f, 1.0f);
    }
    if (abs(g) < 1e-2f) {
        float ia = 1.0f / alpha;
        float b2 = (3.0f + alpha) * ia * (0.5f - u);
        float iu = -inv_cbrt(b2 + sqrt(b2 * b2 + ia * ia * ia));
        return clamp(1.0f / iu - iu / alpha, -1.0f, 1.0f);
    }
    const float CBRT2 = 1.25992104989f;
    float g2 = g * g, g3 = g * g2, g4 = g2 * g2, g6 = g2 * g4;
    float pgp1_2 = (1.0f + g2) * (1.0f + g2);
    float T1a = alpha * (g4 - 1.0f);
    float T1a3 = T1a * T1a * T1a;
    float T2 = -1296.0f * (g2 - 1.0f) * (alpha - alpha * g2) * T1a * (4.0f * g2 + alpha * pgp1_2);
    float T9 = 2.0f + g2 + g3 * (1.0f + 2.0f * g2) * (2.0f * u - 1.0f);
    float T3 = 3.0f * g2 * (1.0f + g * (2.0f * u - 1.0f)) + alpha * T9;
    float T4a = 432.0f * T1a3 + T2 + 432.0f * (alpha * (1.0f - g2)) * T3 * T3;
    float T10 = alpha * (2.0f * g4 - g2 - g6);
    float T4b = 144.0f * T10;
    float T4b3 = T4b * T4b * T4b;
    float T4 = T4a + sqrt(max(-4.0f * T4b3 + T4a * T4a, 0.0f));
    float iT4 = inv_cbrt(T4);
    float T8 = 48.0f * CBRT2 * T10;
    float T6 = (2.0f * T1a + T8 * iT4 + 1.0f / (3.0f * CBRT2 * iT4)) / (alpha * (1.0f - g2));
    float T5 = 6.0f * (1.0f + g2) + T6;
    float T7 = 6.0f * (1.0f + g2) - (8.0f * T3) / (alpha * (g2 - 1.0f) * sqrt(max(T5, 0.0f))) - T6;
    float q = sqrt(max(T7, 0.0f)) - sqrt(max(T5, 0.0f));
    return clamp((1.0f + g2 - 0.25f * q * q) / (2.0f * g), -1.0f, 1.0f);
}

// Fournier-Forand（Fournier・Forand 1994）: k = (n, ν, (δ180^−ν − 1)/(δ180 − 1))。海の水の中の粒の前方散乱
inline float ff_impl(float c, float delta, float pdv, float v, float sh2, float pfc) {
    float md = 1.0f - delta;
    float mpdv = 1.0f - pdv;
    float pf;
    if (abs(md) < 1e-3f) {
        pf = v * ((v - 1.0f) - (v + 1.0f) / sh2) * (1.0f / (8.0f * PI));
        pf += v * (v + 1.0f) * md * (2.0f * (v - 1.0f) - (2.0f * v + 1.0f) / sh2) * (1.0f / (24.0f * PI));
    } else {
        pf = (v * md - mpdv + (delta * mpdv - v * md) / sh2) / (4.0f * PI * md * md * pdv);
    }
    return pf + pfc * (3.0f * c * c - 1.0f);
}
inline float ff_phase(float c, float3 k) {
    if (abs(c) >= 1.0f) return 0.0f;
    float sh2 = 0.5f * (1.0f - c);
    float delta = 4.0f * sh2 / (3.0f * (k.x - 1.0f) * (k.x - 1.0f));
    return max(ff_impl(c, delta, pow(delta, k.y), k.y, sh2, k.z * (1.0f / (16.0f * PI))), 0.0f);
}
// 累積分布の逆をニュートン法で求める（Cycles と同じく 50° から始めて 20 回まで）
inline float ff_sample_cos(float3 k, float u) {
    float n = k.x, v = k.y;
    float cdfc = k.z * (1.0f / 8.0f);
    float pfc = k.z * (1.0f / (16.0f * PI));
    float c = 0.64278760968f;
    for (int it = 0; it < 20; it++) {
        float sh2 = 0.5f * (1.0f - c);
        float delta = 4.0f * sh2 / (3.0f * (n - 1.0f) * (n - 1.0f));
        float pdv = pow(delta, v);
        float md = 1.0f - delta;
        float mpdv = 1.0f - pdv;
        float cdf;
        if (abs(md) < 1e-3f) cdf = 1.0f + v * (1.0f - sh2) * (1.0f - 0.5f * (v + 1.0f) * md);
        else cdf = (1.0f - pdv * delta - mpdv * sh2) / (md * pdv);
        cdf += cdfc * c * (1.0f - c * c);
        float pf = ff_impl(c, delta, pdv, v, sh2, pfc);
        float nc = c + (0.5f / PI) * (cdf - u) / pf;
        if (!isfinite(nc)) return c;
        if (nc >= 1.0f) nc = max(mix(c, 1.0f, 0.5f), 0.99f);
        if (abs(c - nc) < 1e-6f || nc == 1.0f) return min(nc, 1.0f);
        c = max(nc, -1.0f);
    }
    return c;
}

// 水滴の霧（段階 99）の表（kiri.rs）: 曲がる角 θ = π·(j / KIRI_NT)² の点に置いた、ミー散乱の位相関数
constant uint KE_M = 8u;   // kuuki_emit の候補の数（段階 101）
constant uint SEG_NL = 64u;      // 灯がこれより多いときは、続きの道の区間に沿って数えない（段階 102）
constant float KIRI_RR = 0.1f;   // 影の光線を省き始める透過率（段階 101）
constant uint KIRI_ISO = 12u;   // 空気の中でこの回数散ったら、濃さを減らして、どの向きへも同じに散るとみなす
constant uint KIRI_NL = 16u, KIRI_NT = 1024u;
constant uint KIRI_GRAY = KIRI_NL * (KIRI_NT + 1u), KIRI_CDF = KIRI_GRAY + KIRI_NT, KIRI_CDT = KIRI_CDF + KIRI_NT + 1u;
constant uint KIRI_CUT = KIRI_CDT + KIRI_NT + 1u - KIRI_GRAY;   // 前へ散る山を切った表（段階 102）は、GRAY・CDF・CDT からこれだけ先
inline float kiri_u(float c) { return sqrt(acos(clamp(c, -1.0f, 1.0f)) * (1.0f / PI)) * float(KIRI_NT); }
// 波長で平均した位相関数（升の中で一定。向きを選ぶ pdf と同じ値）
inline float kiri_gray(device const float* tab, float c) { return tab[KIRI_GRAY + min(uint(kiri_u(c)), KIRI_NT - 1u)]; }
// 波長 lam（nm）ごとの位相関数（光の輪と白虹の色）
inline float3 kiri_col(device const float* tab, float3 lam, float c) {
    float u = min(kiri_u(c), float(KIRI_NT) - 0.001f);
    uint j = uint(u);
    float f = u - float(j);
    float3 o;
    for (uint i = 0; i < 3u; i++) {
        float x = clamp((lam[i] - 400.0f) * (float(KIRI_NL - 1u) / 300.0f), 0.0f, float(KIRI_NL) - 1.001f);
        uint l = uint(x);
        device const float* a = tab + l * (KIRI_NT + 1u) + j;
        device const float* b = a + KIRI_NT + 1u;
        o[i] = mix(mix(a[0], a[1], f), mix(b[0], b[1], f), x - float(l));
    }
    return o;
}
// 累積の表 cdf（KIRI_NT + 1 個）で、値 u の升
inline uint kiri_find(device const float* cdf, float u) {
    uint lo = 0u, hi = KIRI_NT;
    while (hi - lo > 1u) {
        uint m = (lo + hi) >> 1;
        if (cdf[m] <= u) lo = m; else hi = m;
    }
    return lo;
}
inline float kiri_th(float j) { return PI * sqr(j / float(KIRI_NT)); }
inline float kiri_sample_cos(device const float* tab, float u) {
    device const float* cdf = tab + KIRI_CDF;
    uint j = kiri_find(cdf, u);
    float f = clamp((u - cdf[j]) / max(cdf[j + 1u] - cdf[j], 1e-12f), 0.0f, 1.0f);
    // 1 − cos で混ぜる（前の細かい升で桁落ちしないように）
    float a = sqr(sin(0.5f * kiri_th(float(j)))), b = sqr(sin(0.5f * kiri_th(float(j + 1u))));
    return 1.0f - 2.0f * mix(a, b, f);
}
// 角度 θ で積んだ累積と、その逆
inline float kiri_cdt(device const float* tab, float th) {
    float u = min(sqrt(max(th, 0.0f) * (1.0f / PI)) * float(KIRI_NT), float(KIRI_NT) - 0.001f);
    uint j = uint(u);
    float a = kiri_th(float(j)), b = kiri_th(float(j + 1u));
    return mix(tab[KIRI_CDT + j], tab[KIRI_CDT + j + 1u], clamp((th - a) / (b - a), 0.0f, 1.0f));
}
inline float kiri_cdt_inv(device const float* tab, float u) {
    device const float* cdf = tab + KIRI_CDT;
    uint j = kiri_find(cdf, u);
    return mix(kiri_th(float(j)), kiri_th(float(j + 1u)), clamp((u - cdf[j]) / max(cdf[j + 1u] - cdf[j], 1e-12f), 0.0f, 1.0f));
}

// 散乱する点の位相関数: HG（異方性 g）と、HG でない位相関数（係数 xp、割合 xw）の和
struct Phase {
    float  g;
    float  xw;
    float4 xp;   // xyz 係数, w < 0 なら Fournier-Forand、そうでなければ Draine
    device const float* tab;   // 水滴の霧の表（xw = 2 のとき。山を切った表なら、KIRI_CUT だけずらした場所）
};
inline Phase phase_hg(float g) {
    Phase p;
    p.g = g; p.xw = 0.0f; p.xp = 0.0f;
    return p;
}
inline float phase_x(Phase p, float c) {
    return p.xp.w < 0.0f ? ff_phase(c, p.xp.xyz) : draine_phase(c, p.xp.x, p.xp.y);
}
inline float phase_eval(Phase p, float c) {
    if (FC_KIRI && p.xw > 1.5f) return kiri_gray(p.tab, c);
    if (!FC_PHASE || p.xw <= 0.0f) return hg_phase(c, p.g);
    float x = phase_x(p, c);
    return p.xw >= 1.0f ? x : hg_phase(c, p.g) * (1.0f - p.xw) + x * p.xw;
}

// 位相関数で向きを選ぶ（HG とほかの位相関数を割合で選ぶ。乱数 u.x を割合で分けて使い直す）
inline float3 phase_dir(float3 rd, float c, float uy) {
    float st = sqrt(max(0.0f, 1.0f - c * c));
    float phi = 2.0f * PI * uy;
    float3 t, b;
    make_frame(rd, t, b);
    return normalize(t * (st * cos(phi)) + b * (st * sin(phi)) + rd * c);
}
inline float3 phase_sample(Phase p, float3 rd, float2 u) {
    if (FC_KIRI && p.xw > 1.5f) return phase_dir(rd, kiri_sample_cos(p.tab, u.x), u.y);
    if (!FC_PHASE || p.xw <= 0.0f) return sample_hg(rd, p.g, u);
    if (u.x < p.xw) {
        float ux = min(u.x / p.xw, 0.99999994f);
        float c = p.xp.w < 0.0f ? ff_sample_cos(p.xp.xyz, ux) : draine_sample_cos(p.xp.x, p.xp.y, ux);
        return phase_dir(rd, c, u.y);
    }
    return sample_hg(rd, p.g, float2(min((u.x - p.xw) / (1.0f - p.xw), 0.99999994f), u.y));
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

// ---------------------------------------------------------------------------
// スペクトルレンダリング（段階 32）。パスごとに 380〜720 nm から波長を 3 つ選び（エルミートの 1 本目 + 等間隔にずらした
// 2 本）、thr・L などの float3 の 3 つの成分を「3 つの波長での値」として運ぶ（RGB のときと同じ式がそのまま通る）。
// 値は D65 の白を 1 とした相対の放射輝度 v(λ) = L(λ) / d(λ)（段階 35。d は ∫ ȳ d dλ = 1 の D65）なので、平らな 1 が白。
// RGB の色 c は c.r·B_r(λ) + c.g·B_g(λ) + c.b·B_b(λ) のスペクトルにする（Mallett & Yuksel 2019 の形。基底は
// tools/spectral_basis.py で求めた、0〜1 で和が 1、下の wl_w で RGB に戻すとちょうど単位ベクトルになるもの）。
// 線形なので、反射率にも光源の色にも同じ変換を使える
// ---------------------------------------------------------------------------

// 波長 λ の基底の値 (B_r, B_g, B_b)
inline float3 wl_basis(float lam) {
    float x = clamp((lam - 380.0f) * 0.2f, 0.0f, 68.0f);
    uint i = min(uint(x), 67u);
    return mix(WL_BASIS[i], WL_BASIS[i + 1u], x - float(i));
}
// 10 nm ごとの表（D65・太陽）
inline float wl_tab10(constant float* t, float lam) {
    float x = clamp((lam - 380.0f) * 0.1f, 0.0f, 34.0f);
    uint i = min(uint(x), 33u);
    return mix(t[i], t[i + 1u], x - float(i));
}
// 波長 λ の値を線形 sRGB に戻す重み: 340 k d(λ) (線形 sRGB の等色関数)。平らな 1 を 380〜720 nm で平均すると (1, 1, 1)
inline float3 wl_w(float lam) {
    float x = clamp((lam - 380.0f) * 0.2f, 0.0f, 68.0f);
    uint i = min(uint(x), 67u);
    return mix(WL_CMF[i], WL_CMF[i + 1u], x - float(i)) * wl_tab10(WL_D65, lam);
}
// 波長の選び方: pdf ∝ 1 / cosh²(0.0072 (λ − 538))（PBRT 第 4 版の SampleVisibleWavelengths を 380〜720 nm に切ったもの）
constant float WL_T0 = -0.81360436f;   // tanh(0.0072 × (380 − 538))
constant float WL_T1 = 0.86437659f;    // tanh(0.0072 × (720 − 538))
inline float wl_lam(float u) { return 538.0f + atanh(mix(WL_T0, WL_T1, u)) / 0.0072f; }
inline float wl_pdf(float lam) {
    float c = cosh(0.0072f * (lam - 538.0f));
    return 0.0072f / (c * c * (WL_T1 - WL_T0));
}
// 桿体の明るさ（段階 37。暗所視の輝度を、明所視と同じく 683 で割ったもの。D65 の白は 2.465）の、線形 sRGB からの見積もり
// （基底のスペクトルの値。tools/spectral_basis.py の WL_ROD と同じ表から）
constant float3 ROD_RGB = float3(0.036868f, 1.468291f, 0.959888f);
// パスの 3 つの波長と、RGB → 3 つの波長の値（up）、3 つの波長の値 → このサンプルの RGB の見積もり（dn）
struct Wl {
    float3x3 up;
    float3x3 dn;
    float3 lam;
    float3 pdf;     // 波長を選んだ確率密度（段階 73。場面の灯の表を使うときは wl_pdf と違う）
    float3 ws;      // 3 つの波長の値 v を RGB にしたものの和 = dot(v, ws)（クランプ用）
};
// 場面の灯の表（段階 73）で波長を選ぶ: ft[0] = 点の数 n、ft[1..n] = 380 nm から 0.5 nm ごとの累積。区間の中は一様
inline float wl_lam_tab(device const float* ft, uint n, float u, thread float& pdf) {
    uint lo = 0u, hi = n - 1u;  // cdf[lo] <= u < cdf[hi]
    while (hi - lo > 1u) {
        uint mid = (lo + hi) >> 1;
        if (ft[1u + mid] <= u) lo = mid; else hi = mid;
    }
    float c0 = ft[1u + lo], c1 = ft[1u + lo + 1u], d = max(c1 - c0, 1e-12f);
    pdf = d / 0.5f;
    return 380.0f + 0.5f * (float(lo) + saturate((u - c0) / d));
}
inline Wl wl_make(float u, device const float* ft) {
    Wl s;
    float3 b[3], W[3];
    bool film = ft[0] < 0.0f;   // ポジフィルム（段階 115）: 等色関数の代わりに、層の感度から作った重みを使う（表は累積の後ろ）
    uint n = uint(abs(ft[0]));
    for (uint i = 0; i < 3u; i++) {
        float ui = fract(u + float(i) / 3.0f), p;
        float l = n > 1u ? wl_lam_tab(ft, n, ui, p) : wl_lam(ui);
        if (n <= 1u) p = wl_pdf(l);
        s.lam[i] = l;
        s.pdf[i] = p;
        b[i] = wl_basis(l);
        // (1/3) Σ 値(λ_i) w(λ_i) / (340 p(λ_i)) が (1/340) ∫ 値 w dλ の見積もり
        float3 w;
        if (film) {
            float x = clamp((l - 380.0f) * 0.2f, 0.0f, 68.0f);
            uint j = min(uint(x), 67u);
            device const float* a = ft + 1u + n + 3u * j;
            w = mix(float3(a[0], a[1], a[2]), float3(a[3], a[4], a[5]), x - float(j));
        } else {
            w = wl_w(l);
        }
        W[i] = w / (3.0f * 340.0f * p);
    }
    s.up = transpose(float3x3(b[0], b[1], b[2]));
    s.dn = float3x3(W[0], W[1], W[2]);
    s.ws = float3(W[0].x + W[0].y + W[0].z, W[1].x + W[1].y + W[1].z, W[2].x + W[2].y + W[2].z);
    return s;
}
// 3 つの波長の値 → 桿体の明るさの見積もり
inline float3 wl_rod(Wl s) {
    float3 r;
    for (uint i = 0; i < 3u; i++) {
        float x = clamp((s.lam[i] - 380.0f) * 0.2f, 0.0f, 68.0f);
        uint j = min(uint(x), 67u);
        r[i] = mix(WL_ROD[j], WL_ROD[j + 1u], x - float(j)) * wl_tab10(WL_D65, s.lam[i]) / (3.0f * s.pdf[i]);
    }
    return r;
}
// デノイズ用のアルベド。導体（Physical Conductor）はベースカラーの場所に n が入っているので、半球で平均したフレネルを使う
inline float3 surf_albedo(Surf sf) {
    float3 malb = ((sf.flags >> SF_METAL_SHIFT) & 3u) == 2u ? saturate(fresnel_conductor_Fss(max(sf.base, 0.0f), max(sf.spec_tint, 0.0f))) : sf.base;
    if (FC_KARA && (sf.flags & SF_KARA) != 0u) {
        // 唐紙: 光を返す向きからはずれた所の明るさ（雲母の層を行きと帰りに抜けた分）。デノイザーが文様の縁を残せるように、
        // 紙との差がはっきり出る値にする
        float e = 0.0963f * sf.film_t / (1.0f + 0.0963f * sf.film_t);
        return (sf.base * (1.0f - sf.metallic) + malb * sf.metallic) * sqr(1.0f - e) / (1.0f - saturate(sf.base) * e);
    }
    if (is_raden(sf.flags)) {
        // 螺鈿: 垂直に見たときの層の色のめやす（デノイザーが片の境目と色のむらを残せるように）
        float3 k = cos(2.0f * PI * 3.31f * sf.film_t / float3(610.0f, 545.0f, 455.0f)) * 0.5f + 0.5f;
        return saturate(sf.base + 0.5f * k * k);
    }
    if (is_yu(sf.flags)) {
        // 釉薬: クベルカ・ムンクの式のめやす
        float3 S = 0.75f * yu_scat(0.0f, sf.T.y, sf.film_ior) + 1e-4f, a = 1.0f + 2.0f * yu_abs(0.0f, (sf.flags >> SF_YU_METAL) & 3u, sf.T.x, sf.T.z) / S;
        float3 b = sqrt(max(a * a - 1.0f, 1e-6f)), k = b / tanh(min(b * S * sf.film_t, 20.0f) + 1e-5f), r = saturate(sf.base);
        float3 o = saturate((1.0f - r * (a - k)) / (a - r + k));
        if (IS_FE(sf)) { float3 T, R = fe_film(sf.aniso_rot, float3(612.0f, 549.0f, 465.0f), 1.0f, T); o = saturate(o * T * T + R); }
        return o;
    }
    if (is_uru(sf.flags)) {
        if (is_uru_g(sf.flags)) return URU_F0[min((sf.flags >> SF_URU_METAL) & 3u, 2u)] * uru_rgb(2.0f * sf.film_t);
        return sf.base * uru_rgb(2.3f * sf.film_t);
    }
    if (is_yuki(sf.flags)) {
        float3 y, C;
        yuki_layer(0.0f, sf.film_t, sf.film_ior, sf.aniso_rot, saturate(sf.base), y, C);
        return saturate(exp(-y) + C);
    }
    if (FC_NURE && (sf.flags & SF_NURE) != 0u) {
        float3 b = nure_soak(sf.base, sf.film_ior);
        return mix(b, (1.0f - NURE_P) * nure_under(b), sf.film_t) * (1.0f - sf.metallic) + malb * sf.metallic;
    }
    return (sf.base + surf_dtrans(sf)) * ((1.0f - sf.metallic) * (1.0f - sf.trans)) + malb * sf.metallic + float3(sf.trans * (1.0f - sf.metallic));
}
// 面の色を 3 つの波長の値にする（導体の n・k、拡散透過の色も同じく基底の和で波長の間を埋める）
// 素材の分光反射率の形（段階 35。flags の bit 14-16）があれば、拡散の色は s(λ) Σ B_j(λ) (N c)_j にする（D65 の下で RGB は
// c のまま）
inline float3 wl_shape(Wl w, uint k, float3 c) {
    float3 s;
    for (uint i = 0; i < 3u; i++) {
        float x = clamp((w.lam[i] - 380.0f) * 0.2f, 0.0f, 68.0f);
        uint j = min(uint(x), 67u);
        s[i] = mix(WL_SHAPE[k * 69u + j], WL_SHAPE[k * 69u + j + 1u], x - float(j));
    }
    return clamp(s * (w.up * (WL_SHAPE_INV[k] * c)), 0.0f, 1.0f);
}
// 金属（0 金, 1 銀, 2 銅）の n・k の測定値を波長 lam で読む
inline float2 wl_metal(uint mt, float lam) {
    float x = clamp((lam - 380.0f) * 0.2f, 0.0f, 68.0f);
    uint j = min(uint(x), 67u);
    return mix(WL_METAL[mt * 69u + j], WL_METAL[mt * 69u + j + 1u], x - float(j));
}
inline void wl_surf(thread Surf& sf, Wl w) {   // 発光は wl_emit で別に変える
    float3x3 up = w.up;
    if (FC_HAKU && (sf.flags & SF_HAKU) != 0u && !is_raden(sf.flags)) {
        // 箔（段階 41）: 金属の n・k の測定値を、運んでいる 3 つの波長で読む
        uint mt = min((sf.flags >> SF_HAKU_SHIFT) & 3u, 2u);
        for (uint i = 0; i < 3u; i++) {
            float2 nk = wl_metal(mt, w.lam[i]);
            sf.base[i] = nk.x;
            sf.spec_tint[i] = nk.y;
        }
        sf.flags = (sf.flags & ~(3u << SF_METAL_SHIFT)) | (2u << SF_METAL_SHIFT);
        sf.coat_tint = up * sf.coat_tint;
        return;
    }
    if (is_ha(sf.flags)) { ha_wl(sf, w.lam); return; }
    uint k = FC_EXT ? (sf.flags >> SF_SHAPE_SHIFT) & 7u : 0u;
    if (k != 0u && ((sf.flags >> SF_METAL_SHIFT) & 3u) != 2u) {
        sf.base = wl_shape(w, k - 1u, sf.base);
        sf.spec_tint = (sf.flags & SF_DTRANS) != 0u ? wl_shape(w, k - 1u, sf.spec_tint) : up * sf.spec_tint;
    } else {
        sf.base = up * sf.base;
        sf.spec_tint = up * sf.spec_tint;
    }
    sf.coat_tint = up * sf.coat_tint;
    sf.sheen = up * sf.sheen;
}
inline float3 wl_c(bool on, Wl w, float3 c) { return on ? w.up * c : c; }   // RGB → 3 つの波長の値
// 黒体の光（段階 36）: プランクの式の放射輝度 / D65。k は明るさ（Y）が 1 になる倍率（scene.rs の planck_scale）で、
// 560 nm の値を 1 とした式に掛ける
inline float3 wl_planck(Wl w, float T, float k) {
    float3 v;
    float e0 = exp(14387768.8f / (560.0f * T)) - 1.0f;
    for (uint i = 0; i < 3u; i++) {
        float x = 560.0f / w.lam[i], x2 = x * x;
        v[i] = k * x2 * x2 * x * e0 / ((exp(14387768.8f / (w.lam[i] * T)) - 1.0f) * wl_tab10(WL_D65, w.lam[i]));
    }
    return v;
}
// 煤の光（段階 63）: 黒体 × 煤の放射率（λ^−1.39、Hottel。560 nm で 1）/ D65。k は明るさが 1 になる倍率（maki.rs の soot_scale）
inline float3 wl_soot(Wl w, float T, float k) {
    float3 v;
    float e0 = exp(14387768.8f / (560.0f * T)) - 1.0f;
    for (uint i = 0; i < 3u; i++) {
        float x = 560.0f / w.lam[i], x2 = x * x;
        v[i] = k * x2 * x2 * x * pow(x, 1.39f) * e0 / ((exp(14387768.8f / (w.lam[i] * T)) - 1.0f) * wl_tab10(WL_D65, w.lam[i]));
    }
    return v;
}
inline float3 wl_hanabi(Wl w, uint iro, float k);
inline float3 wl_akari(Wl w, uint i, float k);
// ライトの光 c（RGB）を 3 つの波長の値にする。黒体のライトでは c は温度の色を掛ける前の値。bb は GLight の ext.zw
// （花火の線分は、温度が −2 以下なら炎色反応の色 −2 − 色の番号。段階 68。−20 以下なら灯のスペクトル −20 − 灯の番号。段階 73）
inline float3 wl_light(bool on, Wl w, uint2 bb, float3 c) {
    c = wl_c(on, w, c);
    if (FC_PLANCK && on && bb.x != 0u) {
        float k = as_type<float>(bb.y), T = as_type<float>(bb.x);
        c *= T < -19.5f ? wl_akari(w, uint(-T - 19.5f), k) : T < -1.5f ? wl_hanabi(w, uint(-T - 1.5f), k) : k < 0.0f ? wl_soot(w, T, -k) : wl_planck(w, T, k);
    }
    return c;
}
// 蛍の光（段階 56）: ゲンジボタルのルシフェラーゼの発光（Wang ほか 2013、pH 8.0）を、光子のエネルギーの軸の 3 つのガウス
// （560・608・654 nm、量子収率 22.6・9.9・5.2%）の和とする。幅は、生きた蛍の発光の半値幅 61 nm に緑の山を合わせた（σ 0.1035 eV）。
// 光子の数のスペクトルを、エネルギーの比 E³ で 1 nm あたりの放射輝度にし、D65 で割る。k は明るさが 1 になる倍率（scene.rs の hotaru_scale）
inline float3 wl_hotaru(Wl w, float k) {
    float3 v;
    for (uint i = 0; i < 3u; i++) {
        float e = 1239.84f / w.lam[i];
        float g1 = (e - 2.21400f) * (1.0f / 0.1035f), g2 = (e - 2.03921f) * (1.0f / 0.1035f), g3 = (e - 1.89578f) * (1.0f / 0.1035f);
        float sp = 22.6f * exp(-0.5f * g1 * g1) + 9.9f * exp(-0.5f * g2 * g2) + 5.2f * exp(-0.5f * g3 * g3);
        v[i] = k * sp * e * e * e / wl_tab10(WL_D65, w.lam[i]);
    }
    return v;
}
// 花火の色（段階 58）: 炎色反応の線と帯を、波長のガウスの和とする（hanabi.rs の BANDS と同じ表。.y は 1 / σ）。
// iro は 0 赤（Sr）・1 緑（Ba）・2 青（Cu）・3 黄（Na）・4 橙（Ca）・5 紫（赤 0.8 と青 1.0）。k は明るさが 1 になる倍率（hanabi.rs の scale）
constant float3 HANABI_BANDS[28] = {
    float3(606.0f, 0.1811400f, 1.0f),
    float3(620.0f, 0.3924700f, 0.55f),
    float3(631.0f, 0.2943525f, 0.6f),
    float3(643.0f, 0.3924700f, 0.5f),
    float3(647.0f, 0.2354820f, 0.45f),
    float3(669.0f, 0.2354820f, 0.35f),
    float3(682.0f, 0.2354820f, 0.3f),
    float3(513.0f, 0.5887050f, 0.8f),
    float3(526.0f, 0.5887050f, 1.0f),
    float3(531.5f, 0.7849400f, 0.8f),
    float3(487.0f, 0.3924700f, 0.15f),
    float3(549.0f, 0.3924700f, 0.1f),
    float3(564.0f, 0.3924700f, 0.1f),
    float3(420.0f, 0.2943525f, 0.6f),
    float3(428.0f, 0.2943525f, 0.9f),
    float3(435.0f, 0.2943525f, 1.0f),
    float3(443.0f, 0.2943525f, 0.9f),
    float3(452.0f, 0.2943525f, 0.7f),
    float3(480.0f, 0.2354820f, 0.35f),
    float3(498.0f, 0.1962350f, 0.15f),
    float3(515.0f, 0.1962350f, 0.12f),
    float3(526.0f, 0.2354820f, 0.1f),
    float3(589.0f, 0.3924700f, 1.0f),
    float3(589.6f, 0.3924700f, 0.5f),
    float3(595.0f, 0.2943525f, 1.0f),
    float3(605.5f, 0.4709640f, 0.9f),
    float3(553.0f, 0.2943525f, 0.25f),
    float3(620.0f, 0.2943525f, 0.2f),
};
constant uint HANABI_START[6] = {0u, 7u, 13u, 22u, 24u, 28u};
inline float hanabi_bands(uint i, float lam) {
    float v = 0.0f;
    for (uint j = HANABI_START[i]; j < HANABI_START[i + 1u]; j++) {
        float3 b = HANABI_BANDS[j];
        float x = (lam - b.x) * b.y;
        v += b.z * exp(-0.5f * x * x);
    }
    return v;
}
inline float3 wl_hanabi(Wl w, uint iro, float k) {
    float3 v;
    for (uint i = 0; i < 3u; i++) {
        float sp = iro == 5u ? 0.8f * hanabi_bands(0u, w.lam[i]) + hanabi_bands(2u, w.lam[i]) : hanabi_bands(min(iro, 4u), w.lam[i]);
        v[i] = k * sp / wl_tab10(WL_D65, w.lam[i]);
    }
    return v;
}
// 灯のスペクトル（段階 73）: 放電の灯の線と、LED・蛍光灯の蛍光体の帯を、波長のガウスの和とする（akari.rs の BANDS と同じ表。.y は 1 / σ）。
// i は 0 低圧ナトリウム・1 高圧ナトリウム・2 蛍光水銀・3 白色 LED・4 電球色 LED・5 昼白色 LED・6 三波長蛍光灯。k は明るさが 1 になる倍率（akari.rs の scale）
constant float3 AKARI_BANDS[45] = {
    float3(589.0f, 0.2943525f, 0.15f),
    float3(589.6f, 0.2943525f, 0.075f),
    float3(568.8f, 0.2943525f, 0.00225f),
    float3(616.1f, 0.2943525f, 0.0015f),
    float3(498.3f, 0.2943525f, 0.00055f),
    float3(582.0f, 0.2616467f, 1.0f),
    float3(598.0f, 0.2140745f, 0.95f),
    float3(571.0f, 0.1962350f, 0.45f),
    float3(610.0f, 0.1471763f, 0.301f),
    float3(568.8f, 0.2943525f, 0.1095f),
    float3(615.4f, 0.2943525f, 0.0905f),
    float3(630.0f, 0.0784940f, 0.103f),
    float3(660.0f, 0.0588705f, 0.034f),
    float3(498.3f, 0.2943525f, 0.223f),
    float3(515.0f, 0.2943525f, 0.1385f),
    float3(466.5f, 0.2943525f, 0.089f),
    float3(475.0f, 0.0588705f, 0.047f),
    float3(404.7f, 0.2943525f, 0.10125f),
    float3(435.8f, 0.2943525f, 0.24025f),
    float3(546.1f, 0.2943525f, 0.25f),
    float3(577.0f, 0.2943525f, 0.105f),
    float3(579.1f, 0.2943525f, 0.1125f),
    float3(619.0f, 0.2943525f, 0.0905f),
    float3(614.0f, 0.2943525f, 0.0199f),
    float3(590.0f, 0.0294353f, 0.03f),
    float3(450.0f, 0.1177410f, 1.081f),
    float3(555.0f, 0.0224269f, 0.7f),
    float3(610.0f, 0.0336403f, 0.527f),
    float3(450.0f, 0.1177410f, 0.391f),
    float3(580.0f, 0.0224269f, 0.62f),
    float3(630.0f, 0.0392470f, 0.356f),
    float3(450.0f, 0.1177410f, 0.962f),
    float3(550.0f, 0.0235482f, 0.48f),
    float3(610.0f, 0.0336403f, 0.296f),
    float3(450.0f, 0.0841007f, 0.091f),
    float3(487.0f, 0.2943525f, 0.04f),
    float3(543.5f, 0.2943525f, 0.375f),
    float3(546.1f, 0.2943525f, 0.0875f),
    float3(435.8f, 0.2943525f, 0.03625f),
    float3(404.7f, 0.2943525f, 0.00725f),
    float3(587.0f, 0.2943525f, 0.06f),
    float3(593.0f, 0.2943525f, 0.05f),
    float3(611.0f, 0.2943525f, 0.2645f),
    float3(625.0f, 0.2943525f, 0.038f),
    float3(631.0f, 0.2943525f, 0.032f),
};
constant uint AKARI_START[8] = {0u, 5u, 17u, 25u, 28u, 31u, 34u, 45u};
inline float3 wl_akari(Wl w, uint i, float k) {
    i = min(i, 6u);
    float3 v;
    for (uint c = 0; c < 3u; c++) {
        float sp = 0.0f;
        for (uint j = AKARI_START[i]; j < AKARI_START[i + 1u]; j++) {
            float3 b = AKARI_BANDS[j];
            float x = (w.lam[c] - b.x) * b.y;
            sp += b.z * exp(-0.5f * x * x);
        }
        v[c] = k * sp / wl_tab10(WL_D65, w.lam[c]);
    }
    return v;
}
// 面の発光 e（RGB）を 3 つの波長の値にする。bb は GMaterial の mix.zw（黒体の発光は 明るさ × 黒体の色 なので、赤の値から明るさが出る。
// 花火の色は、e の輝度を明るさにする）。
// 温度が −1 なら蛍の光（段階 56）、−2 以下なら花火の色（段階 58。−2 − 色の番号）、−20 以下なら灯のスペクトル（段階 73。−20 − 灯の番号）
inline float3 wl_emit(bool on, Wl w, uint2 bb, float3 e) {
    if (FC_PLANCK && on && bb.x != 0u && as_type<float>(bb.x) < 0.0f) {
        float t = as_type<float>(bb.x);
        if (t > -1.5f) return wl_hotaru(w, e.x * as_type<float>(bb.y));
        if (t < -19.5f) return wl_akari(w, uint(-t - 19.5f), dot(e, float3(0.2126f, 0.7152f, 0.0722f)) * as_type<float>(bb.y));
        return wl_hanabi(w, uint(-t - 1.5f), dot(e, float3(0.2126f, 0.7152f, 0.0722f)) * as_type<float>(bb.y));
    }
    if (FC_PLANCK && on && bb.x != 0u) return wl_planck(w, as_type<float>(bb.x), e.x * as_type<float>(bb.y));
    return wl_c(on, w, e);
}
inline float3 wl_o(bool on, Wl w, float3 v) { return on ? w.dn * v : v; }   // 3 つの波長の値 → RGB
// 波長ごとの空（段階 35。Single / Multiple Scattering）。sky_eval と同じ向きの計算で、XYZ の表の代わりに波長ごとの表を
// 3 つの波長で引く。表は太陽の放射照度を 1 とした放射輝度なので、太陽のスペクトルを掛け、D65 で割って相対の値にする
inline float3 wl_sky(constant Scene& s, constant Uniforms& U, Wl w, float3 dir) {
    constant float* p = (constant float*)&U.sky[0];
    constant float* sun = (constant float*)&U.sky_sun[0];
    float dir_elevation = 0.5f * PI - acos(clamp(dir.z, -1.0f, 1.0f));
    float phi0 = atan2(dir.y, dir.x);
    float sun_elevation = p[6], sun_rotation = p[7], angular = p[8], earth_angle = p[10];
    float st = sun_elevation - 0.5f * PI, sp = sun_rotation - 0.5f * PI;
    float3 sun_dir = float3(sin(st) * cos(sp), sin(st) * sin(sp), cos(st));
    float sun_dir_angle = 2.0f * atan2(length(dir - sun_dir), length(dir + sun_dir));
    float disc = 0.0f, sy = 0.0f;
    if (angular >= 0.0f && sun_dir_angle < angular * 0.5f && dir_elevation > earth_angle) {
        float r = sun_dir_angle / (angular * 0.5f);
        sy = (dir_elevation - sun_elevation) / angular + 0.5f;
        disc = p[9] * (night_on(U) ? night_moon(s, U, dir) : 1.0f - 0.6f * (1.0f - sqrt(1.0f - r * r)));   // 強さ × 周辺減光
    }
    float x = (-phi0 - 0.5f * PI + sun_rotation) * 0.1591549430918953f;
    x -= floor(x);
    float y = copysign(sqrt(abs(dir_elevation) * (2.0f / PI)), dir_elevation) * 0.5f + 0.5f;
    float fx = x * 512.0f - 0.5f, fy = y * 256.0f - 0.5f;
    float x0f = floor(fx), y0f = floor(fy);
    int x0 = clamp(int(x0f), 0, 511), x1 = clamp(int(x0f) + 1, 0, 511);
    uint y0 = uint(clamp(int(y0f), 0, 255)), y1 = uint(clamp(int(y0f) + 1, 0, 255));
    uint u0 = uint(x0 < 256 ? x0 : 511 - x0), u1 = uint(x1 < 256 ? x1 : 511 - x1);   // 左右は鏡写し
    float ax = fx - x0f, ay = fy - y0f;
    device const float* c00 = s.sky_spec + (y0 * 256u + u0) * 18u;
    device const float* c10 = s.sky_spec + (y0 * 256u + u1) * 18u;
    device const float* c01 = s.sky_spec + (y1 * 256u + u0) * 18u;
    device const float* c11 = s.sky_spec + (y1 * 256u + u1) * 18u;
    float3 r;
    for (uint i = 0; i < 3u; i++) {
        float l = clamp((w.lam[i] - 380.0f) * 0.05f, 0.0f, 17.0f);
        uint k = min(uint(l), 16u);
        float t = l - float(k);
        float v = mix(mix(mix(c00[k], c00[k + 1u], t), mix(c10[k], c10[k + 1u], t), ax),
                      mix(mix(c01[k], c01[k + 1u], t), mix(c11[k], c11[k + 1u], t), ax), ay);
        if (disc > 0.0f) v += disc * mix(mix(sun[k], sun[k + 1u], t), mix(sun[18u + k], sun[19u + k], t), sy);
        r[i] = v * wl_tab10(WL_SUN, w.lam[i]) / wl_tab10(WL_D65, w.lam[i]);
    }
    return r;
}
// 沈んだ太陽の空（段階 39）の 3 つの波長の値。波長ごとの表は RGB の表の後ろ
inline float3 dusk_wl(constant Scene& s, constant Uniforms& U, Wl w, float3 d) {
    DuskAt a = dusk_at(U, d);
    device const float* t = s.night + uint(U.night[7].y) + 256u * 256u * 3u;
    float3 r;
    for (uint i = 0; i < 3u; i++) {
        float l = clamp((w.lam[i] - 380.0f) * 0.05f, 0.0f, 17.0f);
        uint k = min(uint(l), 16u);
        float4 v;
        for (uint j = 0; j < 4u; j++) v[j] = mix(t[a.c[j] * 18u + k], t[a.c[j] * 18u + k + 1u], l - float(k));
        r[i] = mix(mix(v.x, v.y, a.f.x), mix(v.z, v.w, a.f.x), a.f.y) * wl_tab10(WL_SUN, w.lam[i]) / wl_tab10(WL_D65, w.lam[i]);
    }
    return r;
}
// 環境の放射輝度（スペクトルなら 3 つの波長の値）
inline float3 wl_env(constant Scene& s, constant Uniforms& U, bool on, Wl w, float3 d) {
    if (on && FC_SKY && night_on(U) && U.skyi.z != 0u) {
        // 月夜（段階 37）: 太陽の光の表に、月の反射率の傾きを掛ける。大気光は 5 nm ごとの表
        float3 v = wl_sky(s, U, w, d) * (U.night[2].x + U.night[2].y * w.lam);
        if (d.z > 0.0f) {
            float3 g;
            for (uint i = 0; i < 3u; i++) {
                float x = clamp((w.lam[i] - 380.0f) * 0.2f, 0.0f, 68.0f);
                uint j = min(uint(x), 67u);
                g[i] = mix(s.night[j], s.night[j + 1u], x - float(j));
            }
            v += g * night_ratio(U, d) + w.up * U.night[6].xyz;
        }
        if (dusk_on(U)) v += dusk_wl(s, U, w, d);
        return v * U.world.x;
    }
    if (on && FC_SKY && U.skyi.z != 0u) return wl_sky(s, U, w, d) * U.world.x;
    return wl_c(on, w, env_eval(s, U, d));
}
// 青空の偏り（段階 123）: 空の光にかかる倍率 − 1。pol は、向き d の先から来る光の偏りにかける重み。t は表の番号、az は太陽の方位。
// 表は、太陽の左回りの側だけの、明るさとの比 Q・U（軸は水平）。右回りの側は鏡写しで、U の符号が逆になる
#define SP_W 64u
#define SP_H 129u
#define SP_N 42u
inline float3 sky_pol(constant Scene& s, uint t, float az, float3 d, Pol pol, bool on, Wl w) {
    float ph = atan2(d.y, d.x), a = (ph - az) * (0.5f * INV_PI);
    a -= round(a);
    float e = 0.5f * PI - acos(clamp(d.z, -1.0f, 1.0f));
    float2 p = float2(abs(a) * 2.0f * float(SP_W - 1u), (copysign(sqrt(abs(e) * (2.0f / PI)), e) * 0.5f + 0.5f) * float(SP_H - 1u));
    uint2 i = min(uint2(p), uint2(SP_W - 2u, SP_H - 2u));
    float2 f = p - float2(i);
    device const float* c = s.sky_pol + (t * SP_H * SP_W + i.y * SP_W + i.x) * SP_N;
    float4 m = float4((1.0f - f.x) * (1.0f - f.y), f.x * (1.0f - f.y), (1.0f - f.x) * f.y, f.x * f.y);
    float3 q = 0.0f, u = 0.0f;
    for (uint k = 0; k < 3u; k++) {
        uint j = k, nu = 3u;
        float r = 0.0f;
        if (on) {
            float l = clamp((w.lam[k] - 380.0f) * 0.05f, 0.0f, 17.0f);
            uint b = min(uint(l), 16u);
            j = 6u + b; nu = 18u; r = l - float(b);
        }
        for (uint n = 0; n < 4u; n++) {
            device const float* v = c + ((n & 1u) + (n >> 1u) * SP_W) * SP_N + j;
            q[k] += m[n] * (on ? mix(v[0], v[1], r) : v[0]);
            u[k] += m[n] * (on ? mix(v[nu], v[nu + 1u], r) : v[nu]);
        }
    }
    if (a < 0.0f) u = -u;
    pol_rotate(q, u, -d, float3(-sin(ph), cos(ph), 0.0f), pol_axis(d));
    return pol.q1 * q + pol.q2 * u;
}
inline bool sky_pol_on(constant Uniforms& U) { return FC_POL && FC_SKY && U.skypol.x > 0.0f; }
// 空の光 le（wl_env の値）に、偏りの分を足す。太陽・月の円盤・星・大気光は偏っていない（円盤の中の空の分は、円盤に比べてごく暗いので省く）
inline float3 env_pol(constant Scene& s, constant Uniforms& U, bool on, Wl w, float3 d, float3 le, Pol pol) {
    if (!sky_pol_on(U)) return le;
    if (U.skyi.x >= 3u && U.sky[2].x > 0.0f) {
        float st = U.sky[1].z - 0.5f * PI, sp = U.sky[1].w - 0.5f * PI;
        if (length(d - float3(sin(st) * cos(sp), sin(st) * sin(sp), cos(st))) < U.sky[2].x * 0.5f) return le;
    }
    float3 v = le;
    if (night_on(U)) {
        if (d.z > 0.0f) {
            float3 g = U.night[4].xyz;
            if (on && U.skyi.z != 0u) {
                for (uint i = 0; i < 3u; i++) {
                    float x = clamp((w.lam[i] - 380.0f) * 0.2f, 0.0f, 68.0f);
                    uint j = min(uint(x), 67u);
                    g[i] = mix(s.night[j], s.night[j + 1u], x - float(j)) * U.world.x;
                }
                v -= g * night_ratio(U, d) + w.up * U.night[6].xyz * U.world.x;
            } else {
                v -= wl_c(on, w, (g * night_ratio(U, d) + U.night[6].xyz) * U.world.xyz);
            }
        }
        if (dusk_on(U)) {
            float3 k = on && U.skyi.z != 0u ? dusk_wl(s, U, w, d) * U.world.x : wl_c(on, w, dusk_rgb(s, U, d) * U.world.xyz);
            v -= k;
            if (U.skypol.z > 0.0f) le += k * sky_pol(s, 1u, U.skypol.w, d, pol, on, w);
        }
    }
    return max(le + max(v, 0.0f) * sky_pol(s, 0u, U.skypol.y, d, pol, on, w), 0.0f);
}
// 一日を一度に描くとき（段階 94）の、波長の表を引く所と、太陽の細かい形（吸収線）/ D65
struct DayWl { uint3 k; float3 t, e; };
inline DayWl day_wl(bool on, Wl w) {
    DayWl r;
    r.k = 0u;
    r.t = 0.0f;
    r.e = 0.0f;
    if (!on) return r;
    float3 l = clamp((w.lam - 380.0f) * 0.05f, 0.0f, 17.0f);
    r.k = min(uint3(l), 16u);
    r.t = l - float3(r.k);
    for (uint i = 0; i < 3u; i++) r.e[i] = wl_tab10(WL_SUN, w.lam[i]) / wl_tab10(WL_D65, w.lam[i]);
    return r;
}
// k 番目の時刻の空（太陽の円盤を除く。ワールドの強さを掛けてある）。スペクトルなら 3 つの波長の値
inline float3 day_env(constant Scene& s, constant Uniforms& U, bool on, DayWl w, DayAt a, uint k) {
    if (!on) return day_sky(s, a, k);
    float x = (a.az + s.night[k]) * 0.1591549430918953f;
    x = (x - floor(x)) * 512.0f - 0.5f;
    float b = floor(x), fx = x - b;
    int2 c = clamp(int2(int(b), int(b) + 1), 0, 511);
    uint2 u = uint2(select(c, 511 - c, c >= 256));
    device const float* q = s.night + DAY_MAX + (U.day.x * 3u + k * 18u) * 65536u;
    device const float* c00 = q + (a.row.x + u.x) * 18u;
    device const float* c10 = q + (a.row.x + u.y) * 18u;
    device const float* c01 = q + (a.row.y + u.x) * 18u;
    device const float* c11 = q + (a.row.y + u.y) * 18u;
    float3 r;
    for (uint i = 0; i < 3u; i++) {
        uint j = w.k[i];
        float4 v = mix(float4(c00[j], c10[j], c01[j], c11[j]), float4(c00[j + 1u], c10[j + 1u], c01[j + 1u], c11[j + 1u]), w.t[i]);
        r[i] = mix(mix(v.x, v.y, fx), mix(v.z, v.w, fx), a.f);
    }
    return r * w.e;
}
// ライトの光（wl_light）。一日を一度に描くときの太陽は、RGB から作らずに、円盤の分光分布（RGB の和を 1 としたもの）を使う
inline float3 wl_lamp(constant Scene& s, constant Uniforms& U, bool on, Wl w, uint group, uint2 bb, float3 c) {
    if (FC_DAY && on && day_on(U) && group - 1u < U.day.x) {
        DayWl d = day_wl(true, w);
        device const float* q = s.night + DAY_MAX + U.day.x * 21u * 65536u + (group - 1u) * 18u;
        float3 r;
        for (uint i = 0; i < 3u; i++) r[i] = mix(q[d.k[i]], q[d.k[i] + 1u], d.t[i]);
        return r * d.e * (c.x + c.y + c.z);
    }
    return wl_light(on, w, bb, c);
}
inline Wl wl_none() {
    Wl s;
    s.up = float3x3(1.0f);
    s.dn = float3x3(1.0f);
    s.lam = 0.0f;
    s.pdf = 1.0f;
    s.ws = 1.0f;
    return s;
}

// コーシーの式 n(λ) = A + B/λ²。d 線（587.6 nm）で ior、分散 = 1/アッベ数 = (n_F − n_C)/(n_d − 1)
inline float dispersive_ior(float ior, float disp, float lam_nm) {
    float l = lam_nm * 1e-3f;
    const float lF = 0.4861f, lC = 0.6563f, ld = 0.5876f;
    float B = (ior - 1.0f) * disp / (1.0f / (lF * lF) - 1.0f / (lC * lC));
    return ior + B * (1.0f / (l * l) - 1.0f / (ld * ld));
}

// 露光中のピント送り（段階 109）: 乱数 → 送りの進み（0 = はじめのピント、1 = 送った先）
inline float focus_time(constant Uniforms& U, float u) {
    float hold = U.cam_right.w - 1.0f;
    return u < hold ? 0.0f : (u - hold) / max(1.0f - hold, 1e-6f);
}
// 薄いレンズの、画面の点 s（光軸からの tan。右・上）でピントの合う距離の逆数。負なら無限遠より先（実像を結ぶ前の光）
inline float focus_inv(constant Uniforms& U, float2 s, float tm) {
    return mix(1.0f / U.cam_focus.x, U.cam_focus.y, tm) - dot(U.cam_focus.zw, s);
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

// ---------------------------------------------------------------------------
// レンズの設計データで描くカメラ（段階 21。lens.rs の Lens::trace_back と同じ計算）
// レンズ座標: 光軸 z、シーン側 → フィルム側が +z、最初の面の頂点が z = 0。曲率半径は正なら中心がフィルム側
// ---------------------------------------------------------------------------
constant uint LENS_PUPIL_N = 64u;
constant bool LENS_ONE = false;   // 確かめる用: 1 サンプルに 1 波長だけを使う（段階 107 までの描き方）

// 面 i のフィルム側の媒質の屈折率（lam > 0 なら波長ごと）
inline float lens_ior(constant Uniforms& U, int i, float lam) {
    float n = abs(U.lens_surf[i].w);   // 負は鏡（段階 117）
    if (n <= 1.0f) return 1.0f;
    float iv = U.lens_iv[i >> 2][i & 3];
    if (iv == 0.0f || !(lam > 0.0f)) return n;
    // n(λ) = n + b (x − x_d) + c (x² − x_d²)、x = 1/λ²（µm⁻²。lens.rs の ior_at と同じ）
    float2 bc = float2(as_type<half2>(iv)) * float2(1.0f / 16.0f, 1.0f / 1024.0f);
    float x = 1e6f / (lam * lam);
    const float xd = 2.8966082f;
    return n + (x - xd) * (bc.x + bc.y * (x + xd));
}

// 絞りの中か（q は絞りの半径を 1 とした位置。sample_aperture と同じ形: 羽根・回転・縦横比）
inline bool lens_in_stop(constant Uniforms& U, float2 q) {
    q.x /= U.lens.z;
    float r2 = dot(q, q);
    float n = U.lens.x;
    if (n < 3.0f) return r2 <= 1.0f;
    float sector = 2.0f * PI / n;
    float phi = atan2(q.y, q.x) - U.lens.y;
    float m = phi - sector * rint(phi / sector);
    return sqrt(r2) * cos(m) <= cos(PI / n);
}

// 非球面の、頂点からの高さと傾き dz/dr（lens.rs の Asph::sag と同じ）。sf は面の (頂点の z, 曲率半径, 有効径の半径, 屈折率)
inline float2 lens_sag(float4 sf, float4 a, float4 b, float r) {
    float c = sf.y == 0.0f ? 0.0f : 1.0f / sf.y;
    float rc = min(r, 1.05f * sf.z);
    float s = sqrt(max(1.0f - (1.0f + a.x) * c * c * rc * rc, 1e-4f));
    float q = rc / sf.z, q2 = q * q;
    float z = q2 * q2 * (a.y + q2 * (a.z + q2 * (a.w + q2 * (b.x + q2 * (b.y + q2 * (b.z + q2 * b.w))))));
    float g = q2 * q * (4.0f * a.y + q2 * (6.0f * a.z + q2 * (8.0f * a.w + q2 * (10.0f * b.x + q2 * (12.0f * b.y + q2 * (14.0f * b.z + q2 * 16.0f * b.w))))));
    g = c * rc / s + g / sf.z;
    return float2(c * rc * rc / (1.0f + s) + z + g * (r - rc), g);
}

// 型の削り跡の傾き（玉ねぎボケ）。同心の輪で、間隔と深さが少しずつ乱れるように、間隔の違う 3 つの波を重ねる。中心では 0
inline float lens_turn(float4 t, float r) {
    float x = t.y * r;
    return t.x * min(x * 0.25f, 1.0f) * (0.6f * sin(x) + 0.35f * sin(0.618034f * x + 1.3f) + 0.3f * sin(1.324718f * x + 4.1f));
}

// 非球面の面 i との交点と、光線に向き合う法線（頂点の平面から始めるニュートン法。lens.rs の hit_asph と同じ）。有効径の外なら false
inline bool lens_hit_asph(constant Uniforms& U, int i, float4 sf, float3 o, float3 d, thread float3& p, thread float3& nrm) {
    float4 a = U.lens_asph[3 * i], b = U.lens_asph[3 * i + 1], c = U.lens_asph[3 * i + 2];
    // 頂点の平面まで進めてから、短い距離で解く（桁落ちを避ける）
    float t0 = (sf.x - o.z) / d.z;
    float3 q = float3(o.xy + t0 * d.xy, 0.0f);
    float2 m = float2(1.0f, 1.0f - c.z);   // 円柱面では、光軸からの距離を横だけで測る
    float t = 0.0f, r = 0.0f, g = 0.0f, e = 0.0f;
    for (int k = 0; k < 10; k++) {
        p = q + t * d;
        r = length(p.xy * m);
        float2 h = lens_sag(sf, a, b, r);
        g = r > 0.0f ? h.y / r : 0.0f;
        e = (p.z - h.x) / (d.z - g * dot(p.xy * m, d.xy));
        t -= e;
        if (abs(e) < 1e-9f) break;
    }
    if (!(abs(e) < 1e-7f) || !(t0 + t > 0.0f)) return false;
    p = q + t * d;
    if (length(p.xy) > sf.z) return false;
    r = length(p.xy * m);
    if (r > 0.0f && c.x > 0.0f) g += lens_turn(c, r) / r;
    nrm = normalize(float3(-g * p.xy * m, 1.0f));
    if (dot(nrm, d) > 0.0f) nrm = -nrm;
    p.z += sf.x;
    return true;
}
// フィルムの点 pf の射出瞳の範囲と、表の座標からフィルムの座標へ移す向き cs。丸いレンズの表は +x 軸の上の点で作ってあるので回し、
// 横と縦で違うレンズ（段階 114）の表は右上の 1/4 で作ってあるので折り返す
inline float4 lens_pupil_at(constant Uniforms& U, float2 pf, thread float2& cs) {
    if (U.lens_cell.x > 0.0f) {
        cs = select(float2(1.0f), float2(-1.0f), pf < 0.0f);
        uint2 c = min(uint2(abs(pf) / U.lens_cell.xy * 8.0f), 7u);
        return U.lens_pupil[c.y * 8u + c.x];
    }
    float r = length(pf);
    cs = r > 0.0f ? pf / r : float2(1.0f, 0.0f);
    return U.lens_pupil[min(uint(r / U.lens_film.z * float(LENS_PUPIL_N)), LENS_PUPIL_N - 1u)];
}
inline float2 lens_from_tab(constant Uniforms& U, float2 cs, float2 q) {
    return U.lens_cell.x > 0.0f ? q * cs : float2(cs.x * q.x - cs.y * q.y, cs.y * q.x + cs.x * q.y);
}
inline float2 lens_to_tab(constant Uniforms& U, float2 cs, float2 q) {
    return U.lens_cell.x > 0.0f ? q * cs : float2(cs.x * q.x + cs.y * q.y, cs.x * q.y - cs.y * q.x);
}
inline bool lens_is_asph(constant Uniforms& U, int i) { return U.lens_asph[3 * i + 2].w > 0.0f; }

// 面 i の中央の遮りの半径と、後ろの媒質の濃さ（1/m）（段階 117）。非球面にはない
inline float2 lens_extra(constant Uniforms& U, int i) { return lens_is_asph(U, i) ? float2(0.0f) : U.lens_asph[3 * i].xy; }

// 鏡 i で反射させ、折り返した先の空間を裏返して、光がいつも同じ向きに進むようにする（段階 117。lens.rs の mirror_at と同じ）
inline bool lens_mirror(constant Uniforms& U, int i, thread float3& o, thread float3& d) {
    float4 sf = U.lens_surf[i];
    // フィルムの側から来る光線には、鏡も裏返って見える
    float R = d.z < 0.0f ? -sf.y : sf.y;
    float3 p, nrm;
    if (R == 0.0f) {
        float t = (sf.x - o.z) / d.z;
        if (!(t > 0.0f)) return false;
        p = o + t * d;
        nrm = float3(0.0f, 0.0f, -sign(d.z));
    } else {
        float3 c = float3(0.0f, 0.0f, sf.x + R);
        float3 oc = o - c;
        float b = dot(oc, d);
        float cc = dot(oc, oc) - R * R;
        float disc = b * b - cc;
        if (disc < 0.0f) return false;
        float q = -b - copysign(sqrt(disc), b);
        float ta = q, tb = q != 0.0f ? cc / q : 0.0f;
        float t = (d.z > 0.0f) == (R > 0.0f) ? min(ta, tb) : max(ta, tb);
        if (!(t > 0.0f)) return false;
        p = o + t * d;
        nrm = normalize(p - c);
    }
    float r2 = dot(p.xy, p.xy), h = U.lens_asph[3 * i].x;
    if (r2 > sf.z * sf.z || r2 < h * h) return false;
    float3 e = d - 2.0f * dot(nrm, d) * nrm;
    if (!(e.z * d.z < 0.0f)) return false;
    o = float3(p.xy, 2.0f * sf.x - p.z);
    d = normalize(float3(e.xy, -e.z));
    return true;
}

// フィルムの点 o から向き d（フィルム側からシーン側へ, d.z < 0）の光線を、後ろの面から順にたどる。
// 有効径・絞りの外に出るか全反射したら false
inline bool lens_trace(constant Uniforms& U, thread float3& o, thread float3& d, float lam, thread float& T) {
    int n = int(U.lens_info.x);
    T = 1.0f;
    for (int i = n - 1; i >= 0; i--) {
        float4 sf = U.lens_surf[i];
        if (sf.w < 0.0f) {
            if (!lens_mirror(U, i, o, d)) return false;
            continue;
        }
        float R = sf.y, ap = sf.z;
        float2 ex = lens_extra(U, i);
        float3 p, nrm;
        if (lens_is_asph(U, i)) {
            if (!lens_hit_asph(U, i, sf, o, d, p, nrm)) return false;
        } else if (R == 0.0f) {
            float t = (sf.x - o.z) / d.z;
            if (!(t >= 0.0f)) return false;
            p = o + t * d;
            if (sf.w == 0.0f) {
                // 絞り: 曲げずに、形の中だけを通す
                if (!lens_in_stop(U, p.xy / U.lens_info.y) || length(p.xy) < ex.x) return false;
                o = p;
                continue;
            }
            if (dot(p.xy, p.xy) > ap * ap) return false;
            nrm = float3(0.0f, 0.0f, 1.0f);
        } else {
            float3 c = float3(0.0f, 0.0f, sf.x + R);
            float3 oc = o - c;
            float b = dot(oc, d);
            float cc = dot(oc, oc) - R * R;
            float disc = b * b - cc;
            if (disc < 0.0f) return false;
            // 桁落ちしない解き方。頂点に近い方の交点（フィルム側へ曲率の中心があれば遠い方）
            float q = -b - copysign(sqrt(disc), b);
            float ta = q, tb = q != 0.0f ? cc / q : 0.0f;
            float t = R > 0.0f ? max(ta, tb) : min(ta, tb);
            if (!(t > 0.0f)) return false;
            p = o + t * d;
            if (dot(p.xy, p.xy) > ap * ap) return false;
            nrm = normalize(p - c);
            if (dot(nrm, d) > 0.0f) nrm = -nrm;
        }
        if (ex.x > 0.0f && length(p.xy) < ex.x) return false;
        if (ex.y > 0.0f) T *= exp(-ex.y * distance(p, o));
        float eta = lens_ior(U, i, lam) / (i > 0 ? lens_ior(U, i - 1, lam) : 1.0f);
        float cosi = -dot(d, nrm);
        float sin2t = eta * eta * max(0.0f, 1.0f - cosi * cosi);
        if (sin2t >= 1.0f) return false;
        d = normalize(eta * d + (eta * cosi - sqrt(1.0f - sin2t)) * nrm);
        o = p;
    }
    return true;
}

// lens_trace の逆向き: シーン側の光線（向き d.z > 0）を、最初の面からフィルム側へたどる（段階 108）
inline bool lens_fwd(constant Uniforms& U, thread float3& o, thread float3& d, float lam, thread float& T) {
    int n = int(U.lens_info.x);
    T = 1.0f;
    float k = 0.0f;   // いま通っている媒質の濃さ
    float n1 = 1.0f;
    for (int i = 0; i < n; i++) {
        float4 sf = U.lens_surf[i];
        if (sf.w < 0.0f) {
            if (!lens_mirror(U, i, o, d)) return false;
            continue;
        }
        float R = sf.y, ap = sf.z;
        float2 ex = lens_extra(U, i);
        float3 p, nrm;
        if (lens_is_asph(U, i)) {
            if (!lens_hit_asph(U, i, sf, o, d, p, nrm)) return false;
        } else if (R == 0.0f) {
            p = o + (sf.x - o.z) / d.z * d;
            if (sf.w == 0.0f) {
                if (!lens_in_stop(U, p.xy / U.lens_info.y) || length(p.xy) < ex.x) return false;
                k = 0.0f;
                o = p;
                continue;
            }
            nrm = float3(0.0f, 0.0f, -1.0f);
        } else {
            float3 c = float3(0.0f, 0.0f, sf.x + R);
            float3 oc = o - c;
            float b = dot(oc, d);
            float cc = dot(oc, oc) - R * R;
            float disc = b * b - cc;
            if (disc < 0.0f) return false;
            float q = -b - copysign(sqrt(disc), b);
            float ta = q, tb = q != 0.0f ? cc / q : 0.0f;
            p = o + (R > 0.0f ? min(ta, tb) : max(ta, tb)) * d;
            nrm = normalize(p - c);
            if (dot(nrm, d) > 0.0f) nrm = -nrm;
        }
        if (dot(p.xy, p.xy) > ap * ap || (ex.x > 0.0f && length(p.xy) < ex.x)) return false;
        if (k > 0.0f) T *= exp(-k * distance(p, o));
        k = ex.y;
        float n2 = lens_ior(U, i, lam);
        float eta = n1 / n2;
        float cosi = -dot(d, nrm);
        float sin2t = eta * eta * max(0.0f, 1.0f - cosi * cosi);
        if (sin2t >= 1.0f) return false;
        d = normalize(eta * d + (eta * cosi - sqrt(1.0f - sin2t)) * nrm);
        o = p;
        n1 = n2;
    }
    return true;
}

// ---- アオリとピント送り（段階 109）----
// カメラ座標（原点は入射瞳、x 右・y 上・z フィルム側）とレンズ座標の間を回す。a = 回す軸 × sin（逆向きは −a）
inline float3 lens_rot(float2 a, float3 v) {
    float3 k = float3(a, 0.0f);
    float c = sqrt(1.0f - dot(a, a));
    return v * c + cross(k, v) + k * (dot(k, v) / (1.0f + c));
}
inline bool lens_posed(constant Uniforms& U) { return U.lens_pose[1].w > 0.0f; }
// フィルムの中心のずれ（xy）と z（カメラ座標）。tm はピント送りの進み
inline float3 lens_film_at(constant Uniforms& U, float tm) {
    return float3(mix(U.lens_pose[0].zw, U.lens_pose[1].yz, tm), mix(U.lens_film.w, U.lens_pose[1].x, tm) - U.lens_info2.x);
}
inline float3 lens_from_cam(constant Uniforms& U, float3 p) { return lens_rot(U.lens_pose[0].xy, p) + float3(0.0f, 0.0f, U.lens_info2.x); }
inline float3 lens_to_cam(constant Uniforms& U, float3 p) { return lens_rot(-U.lens_pose[0].xy, p - float3(0.0f, 0.0f, U.lens_info2.x)); }
// レンズを出た光線（レンズ座標）が当たるフィルムの点（フィルムの上の位置）。q にレンズ座標の点を返す
inline float2 lens_film_hit(constant Uniforms& U, float3 o, float3 d, float tm, thread float3& q) {
    float3 f = lens_film_at(U, tm);
    float3 oc = lens_to_cam(U, o), dc = lens_rot(-U.lens_pose[0].xy, d);
    float t = (f.z - oc.z) / dc.z;
    q = o + t * d;
    return oc.xy + t * dc.xy - f.xy;
}

// filter_offset が選ぶ点の確率密度（x は幅を 1 とした中心からのずれ）。表の間は直線でつなぐので、区間ごとに一定の値になる
inline float filter_pdf1(device const float* tab, float x) {
    if (!(x > tab[0] && x < tab[255])) return 0.0f;
    uint lo = 0u, hi = 255u;
    while (hi - lo > 1u) {
        uint m = (lo + hi) >> 1u;
        if (tab[m] <= x) lo = m; else hi = m;
    }
    return 1.0f / (255.0f * max(tab[hi] - tab[lo], 1e-9f));
}
inline float filter_pdf(device const float* tab, float2 x) {
    float a = filter_pdf1(tab, x.x);
    return a > 0.0f ? a * filter_pdf1(tab, x.y) : 0.0f;
}

// レンズの色収差の色の粒を減らす（段階 108）。波長 lam の光線は、フィルムの点とレンズの上の点を選んで作るが、シーンの側の同じ光線を
// 別の波長で作ることもできた（フィルムの上では少しずれた点に着く）。シーンの側の光線 (o, d) を波長 lam でフィルムへ戻し、画素 pc を
// 中心にしたフィルターの濃さ f と、フィルムの点の重み w（cos⁴θ × 射出瞳の範囲 / 距離²）を返す。届かなければ f = 0。
// z はレンズの中で吸われずに残る割合（段階 117）
inline float3 lens_reweight(constant Uniforms& U, device const float* ftab, float3 o, float3 d, float lam, float2 pc, float2 res, float tm) {
    o -= d * 0.01f;   // 最初の面の手前から
    float T;
    if (!lens_fwd(U, o, d, lam, T)) return 0.0f;
    float2 pf = o.xy + d.xy * ((U.lens_film.w - o.z) / d.z);
    float3 fq = float3(pf, U.lens_film.w);
    bool posed = lens_posed(U);
    if (posed) pf = lens_film_hit(U, o, d, tm, fq);
    float2 pl = o.xy + d.xy * ((U.lens_info.z - o.z) / d.z);
    float2 s = -pf / U.lens_film.xy - U.cam_shift.xy;
    float2 px = float2(s.x + 1.0f, 1.0f - s.y) * 0.5f * res;
    float f = filter_pdf(ftab, (px - pc) / U.clampv.z);
    if (!(f > 0.0f)) return 0.0f;
    float2 cs;
    float4 bx = lens_pupil_at(U, fq.xy, cs);
    float2 q = lens_to_tab(U, cs, pl);
    if (any(q < bx.xy) || any(q > bx.zw)) return 0.0f;
    float dz = fq.z - U.lens_info.z;
    float c2 = d.z * d.z;
    if (posed) c2 = sqrt(abs(dot(d, lens_rot(U.lens_pose[0].xy, float3(0.0f, 0.0f, 1.0f)))) * c2 * abs(d.z));
    return float3(f, c2 * c2 * (bx.z - bx.x) * (bx.w - bx.y) / (dz * dz) * U.lens_info.w, T);
}

// ---------------------------------------------------------------------------
// ボリューム（段階 8）
// ---------------------------------------------------------------------------
// 光線がいま中にいる、ボリュームのあるオブジェクト（オブジェクトとマテリアルの組）。
// ワールドのボリュームは Uniforms に別に持ち、いつも足す
constant uint VOL_STACK = 4u;
// 場所で変わるボリューム（段階 81）: 発光のないとき、区間で直接光を見積もる点の候補の数（等しく刻む）の上限
constant uint VOL_NEE_PTS = 8u;
// ---------------------------------------------------------------------------
// 空気の澄み具合（段階 77）: カメラのまわり（半径 kuuki2.z の球）の、高さ kuuki.w より下を満たす一様な空気。
// 空気の分子（レイリー散乱。波長の −4.08 乗）と、浮かぶ細かい粒（エアロゾル。散乱は波長のオングストローム指数乗、位相関数は
// ヘニエイ・グリーンスタイン、吸収は波長の −1 乗）が、光を弱め、灯の光を散らして視線に入れる。係数は metal.rs の kuuki_uniforms が
// 気温・湿度・乾いた空気の見通しから決める。最初の粗い面までの区間では、1 回散った光をいつも見積もって足す（kuuki_light・kuuki_emit・kuuki_sky）。
// 2 回以上散る光（段階 98）は、その区間で散った先をもう 1 本の道としてたどり（KuukiPend）、散るたびに直接光を取って数える
// ---------------------------------------------------------------------------
inline float3 kuuki_lam(bool wl_on, float3 wl_lam_v) { return wl_on ? wl_lam_v : float3(612.0f, 549.0f, 465.0f); }
// 波長 lam（nm）での散乱係数（分子 sr・粒 sa）と、消散係数（戻り値）
inline float3 kuuki_sig(constant Uniforms& U, float3 lam, thread float3& sr, thread float3& sa) {
    float3 x = 550.0f / lam;
    float3 x2 = x * x;
    sr = U.kuuki.x * x2 * x2 * pow(x, 0.08f);
    sa = U.kuuki.y * pow(x, U.kuuki2.y);
    return sr + sa + U.kuuki.z * x;
}
// 光線 o + t·d の、t0〜t1 のうち空気の中の区間
inline float2 kuuki_span(constant Uniforms& U, float3 o, float3 d, float t0, float t1) {
    float3 oc = o - U.cam_pos.xyz;
    float R = U.kuuki2.z;
    float b = dot(oc, d);
    float disc = b * b - (dot(oc, oc) - R * R);
    if (disc <= 0.0f) return float2(0.0f);
    float sq = sqrt(disc);
    t0 = max(t0, -b - sq);
    t1 = min(t1, -b + sq);
    float H = FC_KIRI ? max(U.kuuki.w, U.kiri.z) : U.kuuki.w;
    if (abs(d.z) < 1e-9f) {
        if (o.z > H) return float2(0.0f);
    } else {
        float th = (H - o.z) / d.z;
        if (d.z > 0.0f) t1 = min(t1, th); else t0 = max(t0, th);
    }
    return t1 > t0 ? float2(t0, t1) : float2(0.0f);
}
// 光線 o + t·d（0〜t）が空気を抜ける透過率（ku は消散係数。0 なら 1）
// 水滴の霧（段階 99）は、高さ kiri.y まで濃さ 1、そこから kiri.z まで直線で薄くなる。kf はその消散係数（波長によらない）
inline float kiri_d(constant Uniforms& U, float z) {
    return z <= U.kiri.y ? 1.0f : z >= U.kiri.z ? 0.0f : (U.kiri.z - z) / (U.kiri.z - U.kiri.y);
}
// 霧のむら（段階 100）: 場所 p の濃さが、高さで決まる平均の何倍か（1 − m 〜 1 + m。平均は 1）。3 つの細かさのパーリンノイズを足し、
// なめらかに 0〜1 へ押し込む。細かさごとに少し違う速さで流れるので、形も少しずつ変わる
constant float3 KIRI_AMP = float3(1.0f, 0.55f, 0.3f);
inline float kiri_n(constant Uniforms& U, float3 p) {
    if (!FC_MURA) return 1.0f;
    float3 q = p * U.mura.yyz;
    float x = 0.0f;
    for (uint i = 0u; i < 3u; i++) {
        float3 s = q * U.mura_o[i].w + U.mura_o[i].xyz;
        x += KIRI_AMP[i] * 0.982f * perlin_3d(s.x, s.y, s.z);
    }
    float u = clamp(0.5f + 0.9f * x, 0.0f, 1.0f);
    return 1.0f + U.mura.x * (2.0f * u * u * (3.0f - 2.0f * u) - 1.0f);
}
// 区間 t0〜t1（kuuki_span で切ったもの）のうち、空気の中の長さ（x）と、霧の濃さで重みを付けた長さ（y）
inline float2 kuuki_lens(constant Uniforms& U, float3 o, float3 d, float t0, float t1) {
    float len = max(t1 - t0, 0.0f);
    if (abs(d.z) < 1e-6f) return len * float2(o.z + d.z * t0 < U.kuuki.w ? 1.0f : 0.0f, kiri_d(U, o.z + d.z * t0));
    float ih = 1.0f / d.z;
    float ta = (U.kuuki.w - o.z) * ih, a = (U.kiri.y - o.z) * ih, b = (U.kiri.z - o.z) * ih;
    float air, full, r0, r1;
    if (d.z > 0.0f) {
        air = min(t1, ta) - t0; full = min(t1, a) - t0;
        r0 = max(t0, a); r1 = min(t1, b);
    } else {
        air = t1 - max(t0, ta); full = t1 - max(t0, a);
        r0 = max(t0, b); r1 = min(t1, a);
    }
    // 直線で薄くなる所は、両端の濃さの平均が、そのまま区間の平均になる
    float ramp = r1 > r0 ? (r1 - r0) * 0.5f * (kiri_d(U, o.z + d.z * r0) + kiri_d(U, o.z + d.z * r1)) : 0.0f;
    return float2(clamp(air, 0.0f, len), clamp(full, 0.0f, len) + ramp);
}
// 光線に沿った、むらの粗い近似（段階 100）。a〜b を KIRI_K 個の升に切り、升ごとに 1 点で見た濃さの倍率を持つ。散る点を選ぶのに使い、
// 本当の濃さとの差は kiri_res で直すので、升が粗くても絵は偏らない（ノイズが増えるだけ）
constant uint KIRI_K = 8u;
constant uint KIRI_E = 24u;
struct KiriRun {
    float a, b, bound;       // 範囲と、本当の倍率との差の上限
    float n[KIRI_K];         // 倍率
    float cum[KIRI_K + 1u];  // a からの、濃さで重みを付けた長さ
    // 残差の比のトラッキングを 1 回歩いた跡（段階 101）: 点 et[i] までの積 ew[i]。同じ視線の上の、灯・空・続きの道・面までの透過率を、
    // まとめてこれで求める（足し合わせるだけで掛け合わせないので、同じ跡を使っても偏らない）
    uint en;
    float eend;              // 跡があふれたら、最後の点の場所。その先は別に歩く
    float et[KIRI_E], ew[KIRI_E];
};
inline float kiri_edge(thread const KiriRun& r, uint i) { return r.a + (r.b - r.a) * sqr(float(i) / float(KIRI_K)); }
inline uint kiri_cell(thread const KiriRun& r, float t) {
    return min(uint(sqrt(clamp((t - r.a) / max(r.b - r.a, 1e-9f), 0.0f, 1.0f)) * float(KIRI_K)), KIRI_K - 1u);
}
inline float kiri_cum(constant Uniforms& U, thread const KiriRun& r, float3 o, float3 d, float t) {
    if (t <= r.a) return 0.0f;
    if (t >= r.b) return r.cum[KIRI_K] + kuuki_lens(U, o, d, r.b, t).y;
    uint i = kiri_cell(r, t);
    return r.cum[i] + r.n[i] * kuuki_lens(U, o, d, min(kiri_edge(r, i), t), t).y;
}
// むらの近似 run（空なら平均の濃さ）での kuuki_lens。t0 は run を作った区間の始まり
inline float2 kuuki_lens(constant Uniforms& U, float3 o, float3 d, float t0, float t1, thread const KiriRun* run) {
    float2 l = kuuki_lens(U, o, d, t0, t1);
    if (FC_MURA && run) l.y = kiri_cum(U, *run, o, d, t1);
    return l;
}
// 区間 t0〜t1（空気と霧のある範囲の中）の透過率
inline float3 kuuki_seg(constant Uniforms& U, float3 ku, float kf, float3 o, float3 d, float t0, float t1,
                        thread const KiriRun* run = nullptr) {
    if (!FC_KIRI) return exp(-ku * (t1 - t0));
    float2 l = kuuki_lens(U, o, d, t0, t1, run);
    return exp(-ku * l.x - kf * l.y);
}
// 光学的厚さが tau になる距離（k と kf は 1 つの色の消散係数）。濃さは、空気の層の上・霧の一様な所の上・霧の上の 3 つの高さで折れる
// 直線なので、折れ目で切った区間ごとに 2 次式を解く（段階 101。それまでは二分法）
inline float kuuki_inv(constant Uniforms& U, float k, float kf, float3 o, float3 d, float t0, float t1, float tau,
                       thread const KiriRun* run = nullptr) {
    if (FC_MURA && run) {
        // むらの近似の、どの升に入るかを先に決める
        uint lo = 0u, hi = KIRI_K + 1u;   // 端 lo までの厚さ ≤ tau < 端 hi までの厚さ（KIRI_K + 1 は範囲の終わり）
        while (hi - lo > 1u) {
            uint m = (lo + hi) / 2u;
            float2 l = kuuki_lens(U, o, d, t0, kiri_edge(*run, m), run);
            if (k * l.x + kf * l.y <= tau) lo = m; else hi = m;
        }
        float e = max(kiri_edge(*run, lo), t0);
        float2 l = kuuki_lens(U, o, d, t0, e, run);
        float te = k * l.x + kf * l.y;
        if (te <= tau) {
            tau -= te;
            t0 = e;
            if (lo < KIRI_K) { kf *= run->n[lo]; t1 = min(t1, kiri_edge(*run, lo + 1u)); }
        } else {
            t1 = min(t1, e);   // 最初の升より手前（霧の上の空気）
        }
    }
    float3 c = float3(t1);
    if (abs(d.z) > 1e-6f) c = clamp((float3(U.kuuki.w, U.kiri.y, U.kiri.z) - o.z) / d.z, t0, t1);
    if (c.x > c.y) c.xy = c.yx;
    if (c.y > c.z) c.yz = c.zy;
    if (c.x > c.y) c.xy = c.yx;
    float a = t0;
    for (uint i = 0u; i < 4u; i++) {
        float b = i < 3u ? c[i] : t1, L = b - a;
        if (L <= 0.0f) continue;
        // 区間の中の濃さは直線。端は折れ目の上なので、空気の有無は真ん中で見る
        float ka = o.z + d.z * (0.5f * (a + b)) < U.kuuki.w ? k : 0.0f;
        float s0 = ka + kf * kiri_d(U, o.z + d.z * a), s1 = ka + kf * kiri_d(U, o.z + d.z * b);
        float q = 0.5f * (s0 + s1) * L;
        if (tau < q) return min(a + 2.0f * tau / max(s0 + sqrt(max(s0 * s0 + 2.0f * tau * (s1 - s0) / L, 0.0f)), 1e-30f), b);
        tau -= q;
        a = b;
    }
    return t1;
}
// 光線の区間 t0〜t1 の霧のうち、t0 からの光学的厚さ 16 までに、むらの近似を作る。u は升の中の点をずらす乱数
inline void kiri_run(constant Uniforms& U, float kf, float3 o, float3 d, float t0, float t1, float u, thread KiriRun& r) {
    if (d.z < -1e-6f) t0 = clamp((U.kiri.z - o.z) / d.z, t0, t1);
    else if (d.z > 1e-6f) t1 = clamp((U.kiri.z - o.z) / d.z, t0, t1);
    if (kf * kuuki_lens(U, o, d, t0, t1).y > 16.0f) t1 = kuuki_inv(U, 0.0f, kf, o, d, t0, t1, 16.0f);
    r.a = t0; r.b = t1; r.bound = U.mura.x;
    r.cum[0] = 0.0f;
    for (uint i = 0u; i < KIRI_K; i++) {
        float e0 = kiri_edge(r, i), e1 = kiri_edge(r, i + 1u);
        // 升がむらより長いときは、1 点の値では升の平均にならないので、1 に近づける
        float k = min(1.0f, 1.0f / max((e1 - e0) * length(d * U.mura.yyz), 1e-6f));
        float dn = k * (kiri_n(U, o + d * mix(e0, e1, fract(u + 0.618034f * float(i)))) - 1.0f);
        r.n[i] = 1.0f + dn;
        r.bound = max(r.bound, U.mura.x + abs(dn));
        r.cum[i + 1u] = r.cum[i] + r.n[i] * kuuki_lens(U, o, d, e0, e1).y;
    }
}
// 本当の透過率 ÷ 近似の透過率 の、偏りのない推定（残差の比のトラッキング）。近似は run（空なら平均の濃さ）。
// 乱数は VolStack の種と、光線のおよその向きから作る（光線の数値そのものから作ると、丸めの違いひとつでノイズの模様が変わる）
inline float kiri_res(constant Uniforms& U, float kf, float3 o, float3 d, float t0, float t1, uint seed,
                      thread const KiriRun* run = nullptr, thread KiriRun* rec = nullptr) {
    if (!FC_MURA || kf <= 0.0f || U.mura.x <= 0.0f) return 1.0f;
    float s0 = t0;
    if (abs(d.z) < 1e-6f) {
        if (o.z >= U.kiri.z) return 1.0f;
    } else {
        float th = (U.kiri.z - o.z) / d.z;
        if (d.z > 0.0f) t1 = min(t1, th); else t0 = max(t0, th);
    }
    if (!(t1 > t0)) return 1.0f;
    int3 dq = int3(floor(d * 32.0f));
    uint h = hash_uint4(seed, as_type<uint>(dq.x), as_type<uint>(dq.y), as_type<uint>(dq.z));
    float B = run ? run->bound : U.mura.x, ik = 1.0f / (kf * B), w = 1.0f, t = t0;
    for (uint i = 1u; i < 100000u; i++) {
        h = hash_u(h + i);
        t -= log(1.0f - float(h >> 8u) * 0x1p-24f) * ik;
        if (t >= t1) break;
        float3 p = o + d * t;
        float nh = run && t > run->a && t < run->b ? run->n[kiri_cell(*run, t)] : 1.0f;
        w *= max(1.0f - kiri_d(U, p.z) * (kiri_n(U, p) - nh) / B, 0.0f);
        if (rec) {
            if (rec->en >= KIRI_E) { rec->eend = rec->et[KIRI_E - 1u]; return w; }
            rec->et[rec->en] = t;
            rec->ew[rec->en++] = w;
        }
        if (w <= 0.0f) return 0.0f;
        if ((i & 3u) == 0u) {
            // ここまでの透過率が小さければ、確率で打ち切る
            float v = w * exp(-kf * kuuki_lens(U, o, d, s0, t, run).y);
            if (v < 0.05f) {
                float q = max(v * 20.0f, 0.05f);
                h = hash_u(h + 0x9e3779b9u);
                bool cut = float(h >> 8u) * 0x1p-24f >= q;
                w = cut ? 0.0f : w / q;
                if (rec) rec->ew[rec->en - 1u] = w;
                if (cut) return 0.0f;
            }
        }
    }
    return w;
}
// 跡から、区間の始まりから t までの 本当の透過率 ÷ 近似の透過率 を読む
inline float kiri_rt(constant Uniforms& U, float kf, float3 o, float3 d, float t, uint seed, thread const KiriRun* run, float t0 = 0.0f) {
    if (!run) return kiri_res(U, kf, o, d, t0, t, seed);
    float w = 1.0f;
    for (uint i = 0u; i < run->en && run->et[i] < t; i++) w = run->ew[i];
    if (t > run->eend && w > 0.0f) w *= kiri_res(U, kf, o, d, run->eend, t, seed, run);
    return w;
}
inline float3 kuuki_tr(constant Uniforms& U, float3 ku, float kf, float3 o, float3 d, float t, uint seed) {
    if (!FC_KUUKI || max3(ku) <= 0.0f) return 1.0f;
    float2 sp = kuuki_span(U, o, d, 0.0f, t);
    if (FC_MURA && sp.y > sp.x) return kuuki_seg(U, ku, kf, o, d, sp.x, sp.y) * kiri_res(U, kf, o, d, sp.x, sp.y, seed);
    if (FC_KIRI) return kuuki_seg(U, ku, kf, o, d, sp.x, sp.y);
    return exp(-ku * (sp.y - sp.x));
}
// 結晶で弱まる光（段階 79）: 向き d の光が結晶の層で弱まる係数（1/m）。結晶に当たる光のうち、2° より大きく向きを変える分
// （影の面積 × 数 × その割合）で、向きのばらばらな結晶と、そろった板（向き d から見た上下の面と側面）を合わせる。
// 回折で前へ散る光と、向かい合う平らな面を抜けてほとんど曲がらない光は数えない（ハロの表で数えない光と同じ）。
// 板の上下の面は、返す光（光柱、kouchu_R）だけを数える。結晶のむら（段階 75）は数えず、平均の量で弱める
inline float kouchu_ext(constant Uniforms& U, float3 d) {
    float c = abs(d.z);
    float F = fresnel_dielectric(c, 1.31f);
    return U.kouchu5.x + U.kouchu5.z * c * (2.0f * F / (1.0f + F)) + U.kouchu5.y * sqrt(max(1.0f - d.z * d.z, 0.0f));
}
// 光線 o + t·d（t0〜t1）のうち、結晶のある所（層の中で、カメラから数える距離の上限の球の中）の長さ
inline float kouchu_len(constant Uniforms& U, float3 o, float3 d, float t0, float t1) {
    float3 oc = o - U.cam_pos.xyz;
    float R = U.kouchu2.y;
    float b = dot(oc, d);
    float disc = b * b - (dot(oc, oc) - R * R);
    if (disc <= 0.0f) return 0.0f;
    float sq = sqrt(disc);
    t0 = max(t0, -b - sq);
    t1 = min(t1, -b + sq);
    if (abs(d.z) < 1e-9f) {
        if (o.z < U.kouchu.z || o.z > U.kouchu.w) return 0.0f;
    } else {
        float a = (U.kouchu.z - o.z) / d.z, c = (U.kouchu.w - o.z) / d.z;
        t0 = max(t0, min(a, c));
        t1 = min(t1, max(a, c));
    }
    return max(t1 - t0, 0.0f);
}
// 光線 o + t·d（t0〜t1）が結晶の層を抜ける透過率
inline float kouchu_tr(constant Uniforms& U, float3 o, float3 d, float t0, float t1) {
    if (!FC_KOUCHU || U.kouchu5.w <= 0.0f) return 1.0f;
    float l = kouchu_len(U, o, d, t0, t1);
    return l > 0.0f ? exp(-kouchu_ext(U, d) * l) : 1.0f;
}
// 散乱の位相関数 × 散乱係数（c は、光の進む向きと、散乱した後の向きの cos）
inline float3 kuuki_phase(constant Uniforms& U, float3 sr, float3 sa, float c) {
    return sr * (0.0596831f * (1.0f + c * c)) + sa * hg_phase(c, U.kuuki2.x);
}

// 場所 p での散乱係数（段階 99。空気の層の上では sr・sa を 0 に、sf に霧の分を入れる）
inline float kuuki_at(constant Uniforms& U, float3 p, float kf, thread float3& sr, thread float3& sa, float n = -1.0f) {
    if (!FC_KIRI) return 0.0f;
    if (p.z >= U.kuuki.w) { sr = 0.0f; sa = 0.0f; }
    return kf * kiri_d(U, p.z) * (n >= 0.0f ? n : kiri_n(U, p));
}
// 霧の濃さ vs.kf は 3 通りある（段階 102）。
// - もとの濃さ: カメラから最初に散るまで。灯のまわりのにじみ・光の輪・白虹は、ここで正確に描く
// - 前へ散る山を切った濃さ: 2 回めからの散乱と、影の光線。水滴で散る光の 4 割ほどは、真正面の 1〜2° の細い山（回折）に入って、向きが
//   ほとんど変わらないので、散らなかったとみなす。山の大きな値がまれに当たって白い点になるのを防ぎ、散る回数も減る
// - 相似の関係で (1 − g) 倍にした濃さ: KIRI_ISO 回散った後。どの向きへも同じに散る
inline float kiri_kcut(constant Uniforms& U) { return U.kiri.x * U.mura.w; }
inline float kiri_kiso(constant Uniforms& U) { return min(U.kiri.x * (1.0f - U.kiri.w), kiri_kcut(U)); }
// 濃さに合った表（一様に散るときは空）
inline device const float* kiri_of(constant Scene& S, constant Uniforms& U, float kf) {
    if (kf > 0.999f * U.kiri.x) return S.kiri_tab;
    return kf > 0.999f * kiri_kcut(U) ? S.kiri_tab + KIRI_CUT : nullptr;
}
// 散乱の位相関数 × 散乱係数。霧の分（sf）は、水滴の表の色のついた値を使う
// 曲がる角の cos が c の散乱のうち、前へ散る山（段階 102 で切る分）でないものの割合
inline float kiri_share(constant Scene& S, constant Uniforms& U, float c) {
    return min(U.mura.w * kiri_gray(S.kiri_tab + KIRI_CUT, c) / max(kiri_gray(S.kiri_tab, c), 1e-30f), 1.0f);
}
inline float3 kuuki_ph(constant Scene& S, constant Uniforms& U, float3 sr, float3 sa, float sf, float3 lam, float c, float kf = INFINITY) {
    float3 v = kuuki_phase(U, sr, sa, c);
    if (FC_KIRI && sf > 0.0f) {
        device const float* tab = kiri_of(S, U, kf);
        v += sf * (kf > 0.999f * U.kiri.x ? kiri_col(tab, lam, c) : float3(tab ? kiri_gray(tab, c) : 0.25f / PI));
    }
    return v;
}

// 空気の分子の散乱の偏り（段階 123）: 向き wi から来て −rd へ散る光に、道の重み pol で足す分（kuuki_ph の値に足す）。po には、
// 来る光の偏りにかける重みを返す。f は、位相関数の値（分子・粒・霧の和）。粒と霧で散った光は偏らないものとする
#define AIR_DIP 0.9586934f   // 双極子として散る割合（twilight/pol.rs の DIP）
inline float3 kuuki_pol(float3 sr, float3 rd, float3 wi, Pol pol, float3 f, thread Pol& po) {
    float3 s = cross(rd, wi);
    float l = length(s), c = dot(rd, wi);
    float3 x = pol_axis(rd);
    s = l > 1e-6f ? s / l : x;
    pol_rotate(pol.q1, pol.q2, -rd, x, s);
    float3 a = sr * (0.0596831f * AIR_DIP);
    float b = 1.0f - c * c;
    f = max(f + a * b * pol.q1, 0.0f);
    float3 q1 = a * (b + (1.0f + c * c) * pol.q1), q2 = a * (2.0f * c) * pol.q2;
    pol_rotate(q1, q2, -wi, s, pol_axis(wi));
    float3 r = 1.0f / max(f, 1e-20f);
    po = Pol{q1 * r, q2 * r, float3(0.0f)};   // 空の光に円の偏りはない
    return f;
}

// 空気の中の 1 回の散乱（段階 98）: 分子か粒かを散乱係数の割合で選び、その位相関数を返す。w に散乱係数 ÷ 選ぶ確率を掛ける
// 霧（段階 99）の水滴は、波長で平均した位相関数を使う（光の輪の色は、いつも足している 1 回散乱のほうに出る）
inline Phase kuuki_pick(constant Scene& S, constant Uniforms& U, float3 sr, float3 sa, float sf, float kf, float u, thread float3& w) {
    Phase p;
    p.g = 0.0f; p.xw = 0.0f; p.xp = 0.0f; p.tab = S.kiri_tab;
    if (FC_KIRI && sf > 0.0f) {
        float qf = sf / (sr.y + sa.y + sf);
        if (u < qf) {
            p.tab = kiri_of(S, U, kf);
            if (p.tab) p.xw = 2.0f;   // 空なら、向きは一様
            w *= sf / qf;
            return p;
        }
        u = min((u - qf) / max(1.0f - qf, 1e-20f), 0.99999994f);
        w /= max(1.0f - qf, 1e-20f);
    }
    float q = sr.y / max(sr.y + sa.y, 1e-20f);
    if (u < q) {
        p.xw = 1.0f;
        p.xp = float4(0.0f, 1.0f, 0.0f, 0.0f);   // レイリー（Draine の g = 0・α = 1）
        w *= sr / q;
    } else {
        p.g = U.kuuki2.x;
        w *= sa / max(1.0f - q, 1e-20f);
    }
    return p;
}
// 空気の中を距離 len 進む間に散る距離を選ぶ（段階 98）。色ごとに消散係数が違うので、重み thr に比べて選んだ色の指数分布で選び、
// 3 色を混ぜた pdf で割る。force なら必ず散らす。散ったら 1 を返し、w = 透過率 ÷ pdf（散乱係数は kuuki_pick で掛ける）。
// 散らなければ 0 を返し、w = 端までの透過率 ÷ 散らない確率
inline bool kuuki_free(float3 ku, float3 thr, float len, bool force, float2 u, thread float& s, thread float3& w) {
    float3 a = abs(thr);
    float3 pa = a / max(a.x + a.y + a.z, 1e-30f);
    uint ch = u.x < pa.x ? 0u : u.x < pa.x + pa.y ? 1u : 2u;
    float k = max(ku[ch], 1e-12f);
    float3 kl = ku * len;
    // 1 − exp(−kl)。薄い区間で桁落ちしないようにする
    float3 M = select(1.0f - exp(-kl), kl * (1.0f - 0.5f * kl), kl < 1e-3f);
    if (force) {
        s = k * len < 1e-3f ? u.y * len : min(-log(1.0f - u.y * M[ch]) / k, len);
        float3 T = exp(-ku * s);
        w = T / max(dot(pa, ku * T / max(M, 1e-20f)), 1e-30f);
        return true;
    }
    s = -log(max(1.0f - u.y, 1e-12f)) / k;
    if (s < len) {
        float3 T = exp(-ku * s);
        w = T / max(dot(pa, ku * T), 1e-30f);
        return true;
    }
    float3 T = exp(-kl);
    w = T / max(dot(pa, T), 1e-30f);
    return false;
}

// 霧のあるときの kuuki_free（段階 99）。濃さが高さで変わるので、光学的厚さから距離を逆に求める。t は光線の上の距離
inline bool kiri_free(constant Uniforms& U, float3 ku, float kf, float3 o, float3 d, float2 r, float3 thr, bool force, float2 u,
                      thread float& t, thread float3& w, thread const KiriRun* run = nullptr) {
    float3 a = abs(thr);
    float3 pa = a / max(a.x + a.y + a.z, 1e-30f);
    uint ch = u.x < pa.x ? 0u : u.x < pa.x + pa.y ? 1u : 2u;
    float2 l = kuuki_lens(U, o, d, r.x, r.y, run);
    float3 kl = ku * l.x + kf * l.y;
    float3 M = select(1.0f - exp(-kl), kl * (1.0f - 0.5f * kl), kl < 1e-3f);
    float tau = force ? (kl[ch] < 1e-3f ? u.y * kl[ch] : -log(max(1.0f - u.y * M[ch], 1e-30f))) : -log(max(1.0f - u.y, 1e-12f));
    if (!force && tau >= kl[ch]) {
        float3 T = exp(-kl);
        w = T / max(dot(pa, T), 1e-30f);
        return false;
    }
    t = kuuki_inv(U, ku[ch], kf, o, d, r.x, r.y, tau, run);
    float z = o.z + d.z * t;
    float3 st = (z < U.kuuki.w ? ku : float3(0.0f)) + kf * kiri_d(U, z) * (FC_MURA && run && t > run->a && t < run->b ? run->n[kiri_cell(*run, t)] : 1.0f);
    float3 T = kuuki_seg(U, ku, kf, o, d, r.x, t, run);
    w = T / max(dot(pa, st * (force ? T / max(M, 1e-20f) : T)), 1e-30f);
    return true;
}
// 霧の中を、透過率のとおりの確率で進む（段階 100）。むらがあるときは、いちばん濃いときの濃さで進み、薄い分は「何も起きなかった」として
// 続ける（デルタトラッキング）。何十回散っても、霧の分の重みは変わらない
inline bool kiri_walk(constant Uniforms& U, float3 ku, float kf, float3 o, float3 d, float2 r, float3 thr, thread Sampler& sp,
                      thread float& t, thread float3& w, thread float& n) {
    n = 1.0f;
    if (!FC_MURA) return kiri_free(U, ku, kf, o, d, r, thr, false, sp.next(), t, w);
    float km = kf * (1.0f + U.mura.x);
    w = 1.0f;
    if (!(max3(abs(thr)) > 1e-20f)) return false;   // 重みのない道（上の注意と同じ）
    for (uint i = 0u; i < 100000u; i++) {
        float3 w1;
        bool hit = kiri_free(U, ku, km, o, d, r, thr * w, false, sp.next(), t, w1);
        w *= w1;
        if (!hit) return false;
        float3 p = o + d * t;
        float l = kiri_d(U, p.z), kn = l * (km - kf * (n = kiri_n(U, p)));
        float q = kn / max((p.z < U.kuuki.w ? ku.y : 0.0f) + l * km, 1e-30f);
        if (sp.next().x >= q) {
            w /= 1.0f - q;
            return true;
        }
        w *= kn / q;
        r.x = t;
    }
    return false;
}
// 灯の光が霧に散る点を、視線の上で選ぶ（段階 99）。灯のすぐまわりの光の輪は、前へ鋭く散る水滴の光なので、半分は見込む角度で一様に
// （equiangular）、半分は曲がる角 θ を位相関数に比べて選び、混ぜた pdf で割る。tl・dp・ea・ez は kuuki_eq の値
inline float kiri_eq_t(device const float* tab, float ta, float tb, float tl, float dp, float ea, float ez, float2 u, thread float& pt) {
    float a = 0.5f * PI + ea, b = min(a + ez, PI);
    float Fa = tab ? kiri_cdt(tab, a) : 0.0f, F = tab ? kiri_cdt(tab, b) - Fa : 0.0f;
    bool two = F > 1e-5f;
    float th = two && u.y < 0.5f ? kiri_cdt_inv(tab, Fa + u.x * F) : a + u.x * ez;
    th = clamp(th, max(a, 1e-6f), max(b, 1e-6f));
    float t = clamp(tl - dp * cos(th) / max(sin(th), 1e-9f), ta, tb);
    float j = dp / (dp * dp + sqr(t - tl));
    float tt = atan2(dp, tl - t);
    float un = 1.0f / ez;
    if (two) {
        // θ で積んだ累積の、升の中の傾き
        uint k = min(uint(sqrt(max(tt, 0.0f) * (1.0f / PI)) * float(KIRI_NT)), KIRI_NT - 1u);
        float dn = (tab[KIRI_CDT + k + 1u] - tab[KIRI_CDT + k]) / (kiri_th(float(k + 1u)) - kiri_th(float(k)));
        un = 0.5f * un + 0.5f * dn / F;
    }
    pt = un * j;
    return t;
}

struct VolStack {
    uint n;
    uint obj[4];
    uint mat[4];
    // 影レイが通り抜けてよいアルファの面の数（Cycles と同じく、透明バウンスの上限 − パスのここまでの透明バウンス。
    // 超えたら影にする）。ボリュームとは関係ないが、影レイを出す所へいつも一緒に渡すのでここに持つ
    uint thit;
    // 空気の消散係数（段階 77。パスの 3 つの波長か RGB。0 = 空気なし）。影レイでも使うのでここに持つ
    float3 ku;
    // 水滴の霧の消散係数（段階 99。空気の中で KIRI_ISO 回散った後は、g の分を減らした値）
    float kf;
    // 霧のむら（段階 100）の透過率を推定する乱数の種。道が 1 区間進むたびに変える。影レイでも使うのでここに持つ
    uint seed;
    TM_FIELD   // 道の時刻（段階 122）
};

inline uint obj_of(constant Scene& S, uint inst, uint tri) {
    device const GInstance& I = S.insts[inst];
    device const GMesh& M = S.meshes[I.info.x];
    return (M.flags & 1u) != 0u ? M.src[tri] : I.emit.y;
}

inline uint vol_flags(constant Scene& S, uint mi) { return uint(S.mats[mi].vol_a.w); }

// 段階 71: 物（GObject）ごとに当たった回数を数える（CLI の --hits。U.misc.w の bit2）。物ごとに 8 語で、
// k = 0 カメラの光線が当たった, 1 跳ね返った後の光線が当たった, 2 影の光線を遮った, 3 実行したノードの命令の数。
// それぞれ（下位, 上位）の 2 語で、下位があふれたら上位に 1 足す
constant uint HIT_CAM = 0u, HIT_IND = 1u, HIT_SHADOW = 2u, HIT_INSTR = 3u;
inline void hit_count(constant Scene& S, constant Uniforms& U, uint obj, uint k, uint v) {
    if ((U.misc.w & 4u) == 0u || v == 0u || obj == 0xffffffffu) return;
    device atomic_uint* a = S.hit_stats + obj * 8u + k * 2u;
    uint o = atomic_fetch_add_explicit(a, v, memory_order_relaxed);
    if (o > 0xffffffffu - v) atomic_fetch_add_explicit(a + 1, 1u, memory_order_relaxed);
}

// Shadow Terminator の Geometry Offset（段階 29。Cycles の shadow_ray_offset・shadow_ray_smooth_surface_offset）。
// なめらかな面で、影の光線の出どころを三角形の角の法線が作る曲面の側へ持ち上げ、低いポリゴンの影の境目の
// ガタガタを消す。持ち上げる量 n·h（ng は Cycles の Ng: 光が来る側の幾何法線）
template <bool Inst>
inline float3 term_offset(constant Scene& S, thread const Hit& h, float3 ng) {
    INST_REF(I, S, h.inst, h.tm);
    device const GMesh& M = S.meshes[I.info.x];
    uint t = h.tri;
    float3 N0 = VNRM(M, 3 * t, h.tm), N1 = VNRM(M, 3 * t + 1, h.tm), N2 = VNRM(M, 3 * t + 2, h.tm);
    // フラットな面（3 つの角の法線が同じ）は Cycles の SHADER_SMOOTH_NORMAL でない三角形なので、ずらさない
    if (all(N0 == N1) && all(N1 == N2)) return 0.0f;
    float3 V0 = VPOS(M, 3 * t, h.tm), V1 = VPOS(M, 3 * t + 1, h.tm), V2 = VPOS(M, 3 * t + 2, h.tm);
    float u = 1.0f - h.bary.x - h.bary.y, v = h.bary.x, w = h.bary.y;
    float3 P = V0 * u + V1 * v + V2 * w;   // 形状の座標
    // 法線は正規化しない。形状の座標から方向として変換する（Cycles の object_dir_transform: 法線 × 拡大率）
    float3 n = xf_dir<Inst>(I, N0 * u + N1 * v + N2 * w);
    // 放物線の近似
    float a = dot(N2 - N0, V0 - V2);
    float b = dot(N2 - N1, V1 - V2);
    float c = dot(N1 - N0, V1 - V0);
    float hh = a * u * (u - 1.0f) + (a + b + c) * u * v + b * v * (v - 1.0f);
    if (dot(n, ng) > 0.0f) {
        // 局所的な線形の包絡
        float h0 = max(max(dot(V1 - V0, N0), dot(V2 - V0, N0)), 0.0f);
        float h1 = max(max(dot(V0 - V1, N1), dot(V2 - V1, N1)), 0.0f);
        float h2 = max(max(dot(V0 - V2, N2), dot(V1 - V2, N2)), 0.0f);
        h0 = max(dot(V0 - P, N0) + h0, 0.0f);
        h1 = max(dot(V1 - P, N1) + h1, 0.0f);
        h2 = max(dot(V2 - P, N2) + h2, 0.0f);
        hh = max(min(min(h0, h1), h2), hh * 0.5f);
    } else {
        float h0 = max(max(dot(V0 - V1, N0), dot(V0 - V2, N0)), 0.0f);
        float h1 = max(max(dot(V1 - V0, N1), dot(V1 - V2, N1)), 0.0f);
        float h2 = max(max(dot(V2 - V0, N2), dot(V2 - V1, N2)), 0.0f);
        h0 = max(dot(P - V0, N0) + h0, 0.0f);
        h1 = max(dot(P - V1, N1) + h1, 0.0f);
        h2 = max(dot(P - V2, N2) + h2, 0.0f);
        hh = min(-min(min(h0, h1), h2), hh * 0.5f);
    }
    return n * hh;
}

// 影の光線の出どころ（p_out・p_in は面の表・裏へ少し離した点）。cut はオブジェクトの Geometry Offset。ずらさないときは今までどおり幾何法線の側へ少し離した点
template <bool Inst>
inline RayOrg shadow_org(constant Scene& S, thread const Hit& h, thread const BsdfCtx& bc, float cut, float3 L,
                         thread const RayOrg& p_out, thread const RayOrg& p_in) {
    RayOrg def = p_in;
    if (dot(L, bc.ng) > 0.0f) def = p_out;
    if (!(cut > 0.0f)) return def;
    float NL = dot(bc.nsm, L);
    bool tr = NL < 0.0f;
    NL = abs(NL);
    float3 Ng = tr ? -bc.ng : bc.ng;
    float NgL = dot(Ng, L);
    // 境目に近い光線だけ（Geometry Offset 0.1 で 1〜2 割）を、しきい値の近くでなめらかに変えてずらす
    float amt = NL < cut ? saturate(2.0f - (NgL + NL) / cut) : saturate(1.0f - NgL / cut);
    if (amt <= 0.0f) return def;
    float3 po = h.p + term_offset<Inst>(S, h, Ng) * amt;
    // 光が幾何法線の表から来るときだけ自分の三角形を飛ばす（Cycles の skip_self）。裏から来るなら自分に当たってよい
    if (NgL > 0.0f) return RayOrg{po + Ng * h.eps, def.self};
    return org_free(po);
}

// 面を越えたときにボリュームに出入りする（Cycles の volume_stack_enter_exit と同じ規則）
inline void vol_cross(thread VolStack& vs, uint obj, uint mi, bool entering) {
    if (entering) {
        for (uint i = 0; i < vs.n; i++) {
            if (vs.obj[i] == obj && vs.mat[i] == mi) return;
        }
        if (vs.n < VOL_STACK) { vs.obj[vs.n] = obj; vs.mat[vs.n] = mi; vs.n++; }
    } else {
        for (uint i = 0; i < vs.n; i++) {
            if (vs.obj[i] == obj && vs.mat[i] == mi) {
                for (uint j = i + 1u; j < vs.n; j++) { vs.obj[j - 1u] = vs.obj[j]; vs.mat[j - 1u] = vs.mat[j]; }
                vs.n--;
                return;
            }
        }
    }
}

// ある点の係数（重なったボリュームの和）。gs = Σ 異方性 × 散乱の重み（位相関数を混ぜるため）
struct VolCoef {
    float3 s;   // 散乱係数
    float3 a;   // 吸収係数
    float3 e;   // 発光
    float  gs;  // Σ 異方性 × HG の散乱の重み
    float  xw;  // HG でない位相関数の散乱の重み（段階 82）
    uint   xm;  // その位相関数のマテリアル（VOL_XM_WORLD = ワールド。係数は vol_phase で読む。VolCoef を大きくしないため）
};
constant uint VOL_XM_WORLD = 0xffffffffu;

// この点の位相関数（重なったボリュームの HG の異方性は重みで平均し、HG でない位相関数は 1 種類まで）
inline Phase vol_phase(constant Scene& S, constant Uniforms& U, VolCoef c) {
    float w = c.s.x + c.s.y + c.s.z;
    float wh = w - c.xw;
    Phase p;
    p.g = wh > 0.0f ? clamp(c.gs / wh, -0.999f, 0.999f) : 0.0f;   // Cycles と同じく ±(1 − 10⁻³) まで（段階 81 までは ±0.99）
    p.xw = 0.0f;
    p.xp = 0.0f;
    if (FC_PHASE && c.xw > 0.0f && w > 0.0f) {
        p.xw = clamp(c.xw / w, 0.0f, 1.0f);
        p.xp = c.xm == VOL_XM_WORLD ? U.vol_wp : S.mats[c.xm].vol_p;
    }
    return p;
}

// 1 つのボリューム（オブジェクト obj のマテリアル mi）のこの点の係数を c に足す
// noinline は M6 のため（段階 89）: 面にノードがない場面では、ノードの実行器を呼ぶのがここだけになり、vol_coef に埋め込まれる。
// すると M6 の GPU コンパイラが誤って訳し、雲が 1.8%（計算の設定や機能の組み合わせによっては 31%）明るくなった
__attribute__((noinline)) void vol_coef_add(constant Scene& S, constant Uniforms& U, uint obj, uint mi, float3 p, float3 rd, thread const PathInfo& pi,
                         thread VolCoef& c) {
    {
        device const GMaterial& m = S.mats[mi];
        float3 s = m.vol_s.xyz, a = m.vol_a.xyz, e = m.vol_e.xyz;
        if ((uint(m.vol_a.w) & 2u) != 0u) {
            // 場所で変わる係数: ボリュームのノードプログラムをこの点で実行する
            ShadeCtx C;
            TM_SET(C.tm, 0.0f);   // ボリュームのある物は動かさない
            C.P = p; C.N = -rd; C.Ng = -rd; C.I = -rd; C.Ns = -rd;
            C.T = float4(1.0f, 0.0f, 0.0f, 1.0f);
            C.uv = 0.0f;
            C.dPdx = 0.0f; C.dPdy = 0.0f; C.duvdx = 0.0f; C.duvdy = 0.0f;
            C.obj = obj;
            C.inst = 0u; C.mesh = 0u; C.tri = 0xffffffffu; C.xf = 0u; C.foot = 0.0f;
            C.bary = 0.0f; C.dbx = 0.0f; C.dby = 0.0f;
            C.backfacing = 0u;
            C.path = pi.path;
            C.ray_length = pi.ray_length;
            C.depth = pi.depth;
            C.trans_depth = pi.trans_depth;
            float4 R[MAX_REGS];
            NoTrace nt;
            run_prog(S, U, C, m.vprog, R, nt);
            device const float4* K = S.prog_consts + m.vprog.z;
            if (m.vreg.x != OPD_NONE) s = max(nd_fetch(R, K, m.vreg.x).xyz, 0.0f);
            if (m.vreg.y != OPD_NONE) a = max(nd_fetch(R, K, m.vreg.y).xyz, 0.0f);
            if (m.vreg.z != OPD_NONE) e = nd_fetch(R, K, m.vreg.z).xyz;
        }
        c.s += s; c.a += a; c.e += e;
        if (FC_PHASE && m.vol_p.w != 0.0f) {
            float sw = s.x + s.y + s.z;
            float f = abs(m.vol_p.w);
            c.gs += m.vol_s.w * sw * (1.0f - f);
            if (c.xw <= 0.0f) c.xm = mi;
            c.xw += sw * f;
        } else {
            c.gs += m.vol_s.w * (s.x + s.y + s.z);
        }
    }
}

__attribute__((noinline)) VolCoef vol_coef(constant Scene& S, constant Uniforms& U, thread const VolStack& vs, float3 p, float3 rd,
                        thread const PathInfo& pi) {
    VolCoef c;
    c.s = U.vol_ws.xyz; c.a = U.vol_wa.xyz; c.e = U.vol_we.xyz;
    c.gs = U.vol_ws.w * (c.s.x + c.s.y + c.s.z);
    c.xw = 0.0f; c.xm = 0u;
    if (FC_PHASE && U.vol_wp.w != 0.0f) {
        float sw = c.s.x + c.s.y + c.s.z;
        float f = abs(U.vol_wp.w);
        c.gs = U.vol_ws.w * sw * (1.0f - f);
        c.xw = sw * f;
        c.xm = VOL_XM_WORLD;
    }
    for (uint i = 0; i < vs.n; i++) vol_coef_add(S, U, vs.obj[i], vs.mat[i], p, rd, pi, c);
    return c;
}

// 区間を何歩で進むか。場所で変わるボリュームがあれば、そのオブジェクトの刻み幅（大きさ × 0.025 × Step Rate）で刻む
inline uint vol_steps(constant Scene& S, thread const VolStack& vs, float len) {
    float step = INFINITY;
    for (uint i = 0; i < vs.n; i++) {
        if ((uint(S.mats[vs.mat[i]].vol_a.w) & 2u) != 0u) step = min(step, S.objects[vs.obj[i]].pass.z);
    }
    if (!isfinite(step) || !isfinite(len) || len <= 0.0f) return 1u;
    return clamp(uint(ceil(len / step)), 1u, 256u);
}

// 光学的厚さ（係数 0 の成分は 0。長さ無限でも NaN にしない）
inline float3 vol_tau(float3 st, float dt) {
    return select(st * dt, float3(0.0f), st <= 0.0f);
}

// 区間 [t0, t0 + n·dt] を 1 回たどって、次をまとめて求める（係数は各歩の中の uj の位置で取り、歩の中では一定とみなす）
//  - 光学的厚さと、区間の中の発光（透過率を掛けて足したもの）
//  - 直接光を見積もる点: 重み fw の成分ごとの「透過率の減り」に比例して選ぶ（1 つの乱数を歩ごとに使い回す）
//  - 散乱する点: 成分 a_ch の光学的厚さが a_target になる点（a_ch < 0 なら探さない）
struct VolPt {
    float  t;
    float3 T;
    VolCoef c;
};
struct VolMarch {
    float3 tau;
    float3 E;
    bool   f_ok;
    float  f_pdf;   // 直接光を見積もる点の pdf（距離あたり）
    VolPt  f;
    bool   a_ok;
    VolPt  a;
};
inline VolMarch vol_march(constant Scene& S, constant Uniforms& U, thread const VolStack& vs, float3 o, float3 d,
                          float t0, float dt, uint n, float uj, thread const PathInfo& pi,
                          float3 fw, float uf, int a_ch, float a_target) {
    VolMarch r;
    r.tau = 0.0f; r.E = 0.0f; r.f_ok = false; r.f_pdf = 0.0f; r.a_ok = false;
    VolCoef zc;
    zc.s = 0.0f; zc.a = 0.0f; zc.e = 0.0f; zc.gs = 0.0f; zc.xw = 0.0f; zc.xm = 0u;
    r.f.t = 0.0f; r.f.T = 1.0f; r.f.c = zc;
    r.a = r.f;
    bool want_f = any(fw > 0.0f);
    float W = 0.0f, u = uf;
    bool sel = false;
    float s_ts = 0.0f;
    float3 s_tau = 0.0f;
    VolCoef s_c = zc;
    for (uint i = 0; i < n; i++) {
        float ts = i == 0u ? t0 : t0 + float(i) * dt;   // 長さ無限の 1 歩で 0 × ∞ にしない
        VolCoef c = vol_coef(S, U, vs, o + d * min(ts + uj * dt, 1e30f), d, pi);
        float3 st = c.s + c.a;
        float3 dtau = vol_tau(st, dt);
        float3 Tst = exp(-r.tau);
        float3 ext = 1.0f - exp(-dtau);
        if (any(c.e != 0.0f)) {
            float3 f = select(ext / max(st, 1e-30f), float3(dt), st <= 0.0f);
            f = select(f, float3(0.0f), !isfinite(f));
            r.E += Tst * c.e * f;
        }
        if (want_f) {
            float w = dot(fw, Tst * ext);
            if (w > 0.0f) {
                W += w;
                float p = w / W;
                if (u < p) {
                    u = min(u / p, 0.99999f);
                    sel = true; s_ts = ts; s_tau = r.tau; s_c = c;
                } else {
                    u = min((u - p) / (1.0f - p), 0.99999f);
                }
            }
        }
        if (a_ch >= 0 && !r.a_ok && st[a_ch] > 0.0f && a_target < r.tau[a_ch] + dtau[a_ch]) {
            float x = (a_target - r.tau[a_ch]) / st[a_ch];
            r.a_ok = true;
            r.a.t = ts + x;
            r.a.T = exp(-(r.tau + vol_tau(st, x)));
            r.a.c = c;
        }
        r.tau += dtau;
    }
    if (sel && W > 0.0f) {
        // 選んだ歩の中で、成分を選んでから、その成分の透過率に比例した（歩で切った）距離を取る
        float3 st = s_c.s + s_c.a;
        float3 ext = 1.0f - exp(-vol_tau(st, dt));
        float3 wc = fw * exp(-s_tau) * ext;
        float sw = wc.x + wc.y + wc.z;
        if (sw > 0.0f) {
            float3 pc = wc / sw;
            int ch;
            if (u < pc.x) { ch = 0; u = u / pc.x; }
            else if (u < pc.x + pc.y) { ch = 1; u = (u - pc.x) / pc.y; }
            else { ch = 2; u = (u - pc.x - pc.y) / max(pc.z, 1e-30f); }
            u = clamp(u, 0.0f, 0.99999f);
            float x = min(-log(max(1.0f - u * ext[ch], 1e-30f)) / st[ch], dt);
            r.f.t = s_ts + x;
            r.f.T = exp(-(s_tau + vol_tau(st, x)));
            r.f.c = s_c;
            r.f_pdf = dot(fw, st * r.f.T) / W;
            r.f_ok = r.f_pdf > 0.0f && isfinite(r.f_pdf);
        }
    }
    return r;
}

// ---------------------------------------------------------------------------
// 偏りのないボリューム（段階 81）: 場所で変わるボリュームは、升目ごとの消散係数の上限（多数派の係数）σ̄ で
// 仮の衝突点を指数分布で選び、そこで本当の係数を読む（ヌル衝突の方法）。
//  - 透過率: 比のトラッキング（仮の衝突ごとに 1 − σt / σ̄ を掛ける。期待値がちょうど透過率）
//  - 散乱する点: スペクトルのトラッキング（Kutz ほか 2017。3 色の重みで本当の衝突かヌル衝突かを選び、重みを直す）
//  - 区間の発光と直接光を見積もる点: 今までどおり区間を等しく刻んだ点で取り、その点までの透過率の推定（上の重み）を掛ける
// 歩の中で係数を一定とみなすレイマーチングと違い、期待値が本当の値と同じになる（細かい模様のボリュームでも偏らない）
// ---------------------------------------------------------------------------

// トラッキング用の乱数（1 つの種から続けて作る。PCG）
struct TrkRng {
    uint s;
    float next() {
        s = s * 747796405u + 2891336453u;
        uint w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
        w = (w >> 22u) ^ w;
        return float(w >> 8) * (1.0f / 16777216.0f);
    }
};

// オブジェクト obj のマテリアル mi の上限の升目（なければ 0xffffffff）
inline uint vol_grid_of(constant Scene& S, uint obj, uint mi) {
    uint g = S.objects[obj].link.w;
    for (uint k = 0; k < 8u && g != 0u; k++) {
        GVolGrid G = S.vgrids[g - 1u];
        if (G.key.y == mi) return g - 1u;
        g = G.key.z == 0xffffffffu ? 0u : G.key.z + 1u;
    }
    return 0xffffffffu;
}

// 媒質の重なり（VolStack）の、場所で変わるボリュームの升目と、一様なもの（ワールドを含む）の消散係数の上限の和
struct VolTrk {
    uint   n;
    uint   g[4];
    float3 hc;   // 一様なもの（ワールドを含む）の消散係数の和
    float  mh;   // その上限（3 色の大きいほう）
    bool   ok;   // 場所で変わるボリュームすべてに升目がある（なければ今までのレイマーチングで描く）
};
inline VolTrk vol_trk(constant Scene& S, constant Uniforms& U, thread const VolStack& vs) {
    VolTrk k;
    k.n = 0u;
    k.ok = true;
    k.hc = U.vol_ws.xyz + U.vol_wa.xyz;
    for (uint i = 0; i < vs.n; i++) {
        device const GMaterial& m = S.mats[vs.mat[i]];
        if ((uint(m.vol_a.w) & 2u) != 0u) {
            uint g = vol_grid_of(S, vs.obj[i], vs.mat[i]);
            if (g == 0xffffffffu) k.ok = false;
            else k.g[k.n++] = g;
        } else {
            k.hc += m.vol_s.xyz + m.vol_a.xyz;
        }
    }
    k.mh = max3(k.hc);
    return k;
}

// 光線の t から先で、上限が変わらない区間 [t, tn) の上限 σ̄（升目の境目か、箱に入る所までで区切る）
inline float vol_maj(constant Scene& S, thread const VolTrk& k, float3 o, float3 d, float t, float t1, thread float& tn) {
    float m = k.mh;
    tn = t1;
    for (uint i = 0; i < k.n; i++) {
        GVolGrid G = S.vgrids[k.g[i]];
        float3 dims = float3(G.dims.xyz);
        float3 r = (o + d * t - G.lo.xyz) * G.inv.xyz;   // 升目を 1 とした位置
        float3 v = d * G.inv.xyz;                        // 升目を 1 とした向き
        // 光線の進む側の升目（境目の上にいるときは、これから入る升目）
        float3 c = select(floor(r), ceil(r) - 1.0f, v < 0.0f);
        if (all(c >= 0.0f) && all(c < dims)) {
            uint3 ci = uint3(c);
            m += S.vmaj[G.dims.w + (ci.z * G.dims.y + ci.y) * G.dims.x + ci.x].x;
            float3 nb = select(select(float3(INFINITY), (c - r) / v, v < 0.0f), (c + 1.0f - r) / v, v > 0.0f);
            tn = min(tn, t + min3(nb));
        } else {
            // 箱の外: 箱に入る所まで（入らなければこのボリュームは 0）
            float3 ia = select(select(float3(-INFINITY), (dims - r) / v, v < 0.0f), -r / v, v > 0.0f);
            float3 ib = select(select(float3(INFINITY), -r / v, v < 0.0f), (dims - r) / v, v > 0.0f);
            bool3 still = v == 0.0f && (r < 0.0f || r >= dims);
            float ta = max3(ia), tb = min3(ib);
            if (!any(still) && ta > 0.0f && ta < tb) tn = min(tn, t + ta);
        }
    }
    return m;
}

// 光線に沿って、上限が一定の区間を順にたどる。場所で変わるボリュームが 1 つなら升目を 1 つずつ進む（DDA）。
// 2 つ以上なら、区間の終わりごとに vol_maj で求め直す
constant float TRK_FAR = 1.0e30f;
struct MajWalk {
    float  m;       // 区間 [今, tn) の上限
    float  mn;      // その区間の、場所で変わるボリュームの下限（升目 1 つのとき。比の残りのトラッキングの見積もり）
    float  tn;
    uint   st;      // 0 箱の前, 1 箱の中, 2 箱の後（升目 1 つのとき）
    int3   c;       // 升目
    int3   sg;      // 進む向き
    float3 tmax;    // 各軸で次の境目を越える t
    float3 tdel;    // 各軸で升目 1 つを越える t の長さ
    float  tin, tout;
    float3 r0, v;
    int3   gd;      // 升目の数
    uint   goff;    // 上限の表の先頭
    uint   foff;    // 細かい上限の表の先頭
    int    fine;    // 細かい升目の割り方 F
};
inline float2 walk_cell(constant Scene& S, thread const MajWalk& w) {
    return S.vmaj[w.goff + uint((w.c.z * w.gd.y + w.c.y) * w.gd.x + w.c.x)];
}
// 升目 1 つのとき: 時刻 t で箱に入ったところから
inline void walk_enter(constant Scene& S, thread const VolTrk& k, thread MajWalk& w, float t, float t1) {
    float3 dims = float3(w.gd);
    float3 r = w.r0 + w.v * t;
    float3 c = clamp(select(floor(r), ceil(r) - 1.0f, w.v < 0.0f), 0.0f, dims - 1.0f);
    w.c = int3(c);
    w.sg = int3(select(select(int3(0), int3(-1), w.v < 0.0f), int3(1), w.v > 0.0f));
    float3 av = abs(w.v);
    float3 sv = select(w.v, float3(1.0f), av < 1e-20f);
    w.tmax = select((c + select(float3(0.0f), float3(1.0f), w.v > 0.0f) - w.r0) / sv, float3(TRK_FAR), av < 1e-20f);
    w.tdel = select(1.0f / max(av, 1e-20f), float3(TRK_FAR), av < 1e-20f);
    w.st = 1u;
    float2 mm = walk_cell(S, w);
    w.m = k.mh + mm.x;
    w.mn = mm.y;
    w.tn = min(min(min3(w.tmax), w.tout), t1);
}
inline void walk_init(constant Scene& S, thread const VolTrk& k, float3 o, float3 d, float t, float t1, thread MajWalk& w) {
    w.mn = 0.0f;
    if (k.n != 1u) {
        w.m = vol_maj(S, k, o, d, t, t1, w.tn);
        return;
    }
    GVolGrid G = S.vgrids[k.g[0]];
    float3 dims = float3(G.dims.xyz);
    w.gd = int3(G.dims.xyz);
    w.goff = G.dims.w;
    w.foff = G.key.w;
    w.fine = int(G.inv.w);
    w.r0 = (o - G.lo.xyz) * G.inv.xyz;
    w.v = d * G.inv.xyz;
    // 箱（升目の単位で [0, dims]）に入る・出る t
    float3 av = abs(w.v);
    float3 sv = select(w.v, float3(1.0f), av < 1e-20f);
    float3 ta = (float3(0.0f) - w.r0) / sv, tb = (dims - w.r0) / sv;
    float3 lo3 = select(min(ta, tb), float3(-TRK_FAR), av < 1e-20f);
    float3 hi3 = select(max(ta, tb), float3(TRK_FAR), av < 1e-20f);
    bool miss = any(av < 1e-20f && (w.r0 < 0.0f || w.r0 > dims));
    w.tin = max3(lo3);
    w.tout = min3(hi3);
    if (miss || !(w.tin < w.tout) || w.tout <= t) {
        w.st = 2u; w.m = k.mh; w.mn = 0.0f; w.tn = t1;
    } else if (t < w.tin) {
        w.st = 0u; w.m = k.mh; w.mn = 0.0f; w.tn = min(w.tin, t1);
    } else {
        walk_enter(S, k, w, t, t1);
    }
}
// 区間の終わり w.tn（< t1）に来たら、次の区間へ
inline void walk_next(constant Scene& S, thread const VolTrk& k, float3 o, float3 d, float t1, thread MajWalk& w) {
    float t = w.tn;
    if (k.n != 1u) {
        w.m = vol_maj(S, k, o, d, t, t1, w.tn);
        return;
    }
    if (w.st == 0u) {
        walk_enter(S, k, w, t, t1);
        return;
    }
    if (w.st == 1u && t < w.tout) {
        // いちばん早く境目を越える軸へ 1 つ進む
        int a = w.tmax.x <= w.tmax.y ? (w.tmax.x <= w.tmax.z ? 0 : 2) : (w.tmax.y <= w.tmax.z ? 1 : 2);
        w.c[a] += w.sg[a];
        w.tmax[a] += w.tdel[a];
        if (w.c[a] >= 0 && w.c[a] < w.gd[a]) {
            float2 mm = walk_cell(S, w);
            w.m = k.mh + mm.x;
            w.mn = mm.y;
            w.tn = min(min(min3(w.tmax), w.tout), t1);
            if (!(w.tn > t)) w.tn = min(t + 1e-6f * (1.0f + abs(t)), t1);   // 同じ所で止まらない
            return;
        }
    }
    w.st = 2u; w.m = k.mh; w.mn = 0.0f; w.tn = t1;
}

// 仮の衝突の所 t の、場所で変わるボリュームの細かい上限（段階 83）。升目の上限 w.m − k.mh を超えない。
// 升目 1 つで箱の中のときだけ（ほかは升目の上限のまま）
inline float walk_fine(constant Scene& S, thread const VolTrk& k, thread const MajWalk& w, float t) {
    if (k.n != 1u || w.st != 1u) return w.m - k.mh;
    float3 r = (w.r0 + w.v * t) * float(w.fine);
    int3 lo = w.c * w.fine;
    int3 fc = clamp(int3(floor(r)), lo, lo + (w.fine - 1));
    int3 fd = w.gd * w.fine;
    return S.vmajf[w.foff + uint((fc.z * fd.y + fc.y) * fd.x + fc.x)];
}

// 場所 p での、いちばん強い太陽までのおおよその透過率（段階 84。升目の角の表を三重線形補間。表がなければ 1）。
// 直接光を見積もる点を選ぶ重みにだけ使う
constant float VOL_SUN_EPS = 0.1f;   // 影の中の点も選ばれるように足す分
inline float vol_sun_t(constant Scene& S, thread const VolTrk& k, float3 p) {
    if (k.n != 1u) return 1.0f;
    GVolGrid G = S.vgrids[k.g[0]];
    if (G.lo.w < 0.0f) return 1.0f;
    float3 dims = float3(G.dims.xyz);
    float3 r = clamp((p - G.lo.xyz) * G.inv.xyz, 0.0f, dims - 1e-4f);
    uint3 i = uint3(floor(r));
    float3 f = r - float3(i);
    uint3 n = G.dims.xyz + 1u;
    uint b = uint(G.lo.w) + (i.z * n.y + i.y) * n.x + i.x;
    device const float* T = S.vsunt + b;
    float c00 = mix(T[0], T[1], f.x), c10 = mix(T[n.x], T[n.x + 1u], f.x);
    float c01 = mix(T[n.x * n.y], T[n.x * n.y + 1u], f.x), c11 = mix(T[n.x * n.y + n.x], T[n.x * n.y + n.x + 1u], f.x);
    return mix(mix(c00, c10, f.y), mix(c01, c11, f.y), f.z);
}

// 散乱の向きを太陽の側へ寄せる（段階 85）: 確率 VOL_GUIDE_A で、太陽の向きを軸にした cos^n の山から選ぶ
constant float VOL_GUIDE_A = 0.25f;
constant float VOL_GUIDE_N = 1.0f;
inline float3 sample_lobe(float3 ax, float n, float2 u) {
    float ct = pow(max(u.x, 1e-30f), 1.0f / (n + 1.0f));
    float st = sqrt(max(1.0f - ct * ct, 0.0f));
    float ph = 2.0f * PI * u.y;
    float3 t = abs(ax.x) > 0.5f ? float3(0.0f, 1.0f, 0.0f) : float3(1.0f, 0.0f, 0.0f);
    float3 b1 = normalize(cross(t, ax));
    float3 b2 = cross(ax, b1);
    return normalize(b1 * (st * cos(ph)) + b2 * (st * sin(ph)) + ax * ct);
}
inline float lobe_pdf(float3 ax, float n, float3 w) {
    float c = dot(ax, w);
    return c > 0.0f ? (n + 1.0f) / (2.0f * PI) * pow(c, n) : 0.0f;
}

// 比のトラッキングの重みが 0.1 より小さくなったら、確率で打ち切る（生き残ったら割り戻す。期待値は変わらない。段階 83 で 0.01 から 0.1 に）
inline bool trk_roulette(thread float3& beta, thread TrkRng& rng) {
    float mb = max3(abs(beta));
    if (mb >= 0.1f) return true;
    float q = mb * 10.0f;
    if (!(rng.next() < q)) { beta = 0.0f; return false; }
    beta /= q;
    return true;
}

// 影レイの区間の透過率（比の残りのトラッキング。Novák ほか 2014）: 一様なものの消散係数と、升目の下限の分（見積もり σc）は
// exp(−σc·長さ) で厳密に掛け、残り σt − σc だけを、上限 σ̄ − σc の仮の衝突で数える（1 − (σt − σc) / (σ̄ − σc) を掛ける）。
// 次の仮の衝突までの光学的厚さを 1 回引き、区間ごとに減らす
__attribute__((noinline)) float3 vol_ratio(constant Scene& S, constant Uniforms& U, thread const VolTrk& k, thread const VolStack& vs,
                                           float3 o, float3 d, float t1, uint seed) {
    TrkRng rng;
    rng.s = seed;
    PathInfo spi = shadow_path_info();
    float3 beta = 1.0f;
    float3 tauc = 0.0f;   // まだ掛けていない見積もりの分の光学的厚さ
    float t = 0.0f;
    MajWalk w;
    walk_init(S, k, o, d, t, t1, w);
    float tau = -log(1.0f - rng.next());
    for (uint it = 0; it < 8192u; it++) {
        float3 sc = k.hc + w.mn;
        float mr = max(w.m - k.mh - w.mn, 0.0f);
        float avail = mr * (w.tn - t);
        if (tau < avail) {
            float dt = tau / mr;
            t += dt;
            tauc += sc * dt;
            tau = -log(1.0f - rng.next());
            // 細かい上限 mf で間引く（確率 1 − mf/mr で、係数を求めずに仮の衝突とする。細かい上限でたどるのと同じ）
            float mf = max(walk_fine(S, k, w, t) - w.mn, 0.0f);
            if (!(rng.next() * mr < mf)) continue;
            VolCoef c = vol_coef(S, U, vs, o + d * t, d, spi);
            beta *= exp(-tauc) * (1.0f - (c.s + c.a - sc) / mf);
            tauc = 0.0f;
            if (!trk_roulette(beta, rng)) break;
        } else {
            tau -= avail;
            tauc += sc * (w.tn - t);
            t = w.tn;
            if (!(w.tn < t1)) break;
            if (max3(tauc) > 1.0f) {
                beta *= exp(-tauc);
                tauc = 0.0f;
                if (!trk_roulette(beta, rng)) break;
            }
            walk_next(S, k, o, d, t1, w);
        }
    }
    return beta * exp(-tauc);
}

// カメラの道の区間 [t0, t1] を 1 回たどる
struct VolTrack {
    float3  E;      // 区間の発光（thr を掛ける前）
    bool    f_ok;   // 直接光を見積もる点（その点で thr·f_w·（届く光）を足す）
    float   f_t;
    float3  f_w;
    VolCoef f_c;
    bool    a_ok;   // 散乱した（analog のとき。beta はその点で散乱するまでの重み）
    float   a_t;
    VolCoef a_c;
    float3  beta;   // thr に掛ける重み
};
inline VolTrack vol_track(constant Scene& S, constant Uniforms& U, thread const VolTrk& k, thread const VolStack& vs,
                          float3 o, float3 d, float t0, float t1, uint nb, float uj, thread const PathInfo& pi,
                          float3 thr, bool want_f, bool emis, bool analog, uint seed) {
    VolTrack r;
    VolCoef zc;
    zc.s = 0.0f; zc.a = 0.0f; zc.e = 0.0f; zc.gs = 0.0f; zc.xw = 0.0f; zc.xm = 0u;
    r.E = 0.0f; r.f_ok = false; r.f_t = 0.0f; r.f_w = 0.0f; r.f_c = zc; r.a_ok = false; r.a_t = 0.0f; r.a_c = zc; r.beta = 1.0f;
    TrkRng rng;
    rng.s = seed;
    float W = 0.0f, fsel = 0.0f;
    float3 fa = 0.0f;
    float dtb = (t1 - t0) / float(max(nb, 1u));
    uint ib = 0u;
    float tb = nb > 0u ? t0 + uj * dtb : TRK_FAR;
    float t = t0;
    float tl = t0;   // 透過率だけを数えるとき: 見積もり σc の分を beta に掛けた所
    MajWalk w;
    // 発光がなければ、直接光を見積もる点は上限の光学的厚さ τ̄ を等しく刻んだ所に置く（段階 84。上限 0 の空の所に点を置かない）。
    // 点 i の重みの長さは (τ̄ / nb) / σ̄(点)（σ̄ に比べた密度で選んだ層別のサンプル。平均は変わらない）
    bool btau = !emis && nb > 0u;
    float bstep = 0.0f, bnext = 0.0f, bacc = 0.0f, tseg = t0;
    if (btau) {
        float tt = t0, tb_all = 0.0f;
        walk_init(S, k, o, d, tt, t1, w);
        for (uint it = 0; it < 8192u; it++) {
            tb_all += w.m * (w.tn - tt);
            tt = w.tn;
            if (!(w.tn < t1)) break;
            walk_next(S, k, o, d, t1, w);
        }
        bstep = tb_all / float(nb);
        bnext = uj * bstep;
        if (!(bstep > 0.0f)) nb = 0u;
    }
    walk_init(S, k, o, d, t, t1, w);
    float tau = -log(1.0f - rng.next());
    for (uint it = 0; it < 8192u; it++) {
        // 散乱しないとき（透過率だけ）は比の残りのトラッキング: 一様なものと升目の下限の分 σc は exp で掛け、残りだけを数える
        float3 sc = analog ? float3(0.0f) : k.hc + w.mn;
        float mr = analog ? w.m : max(w.m - k.mh - w.mn, 0.0f);
        float avail = mr * (w.tn - t);
        bool a_here = tau < avail;
        float tc = a_here ? t + tau / mr : w.tn;
        if (btau) {
            float sb = w.m * (w.tn - tseg);
            tb = (ib < nb && bnext < bacc + sb) ? tseg + (bnext - bacc) / w.m : TRK_FAR;
            dtb = bstep / max(w.m, 1e-30f);
        }
        if (tb < tc) {
            // 等しく刻んだ点: 発光と、直接光を見積もる点の候補（重み thr·beta·σs·dt に比べて 1 つ選ぶ）
            if (!analog) { r.beta *= exp(-sc * (tb - tl)); tl = tb; }
            VolCoef c = vol_coef(S, U, vs, o + d * tb, d, pi);
            if (emis) r.E += r.beta * c.e * dtb;
            if (want_f) {
                float3 a = r.beta * c.s * dtb;
                float3 aw = abs(thr * a);
                // 太陽までのおおよその透過率も重みに掛ける（段階 84。選んだ点の重み a·W/wv で割り戻すので、平均は変わらない）
                float wv = (aw.x + aw.y + aw.z) * (VOL_SUN_EPS + vol_sun_t(S, k, o + d * tb));
                if (wv > 0.0f) {
                    W += wv;
                    if (rng.next() * W < wv) { r.f_ok = true; r.f_t = tb; r.f_c = c; fa = a; fsel = wv; }
                }
            }
            ib++;
            if (btau) bnext += bstep;
            else tb = ib < nb ? t0 + (float(ib) + uj) * dtb : TRK_FAR;
        } else if (a_here) {
            // 仮の衝突
            t = tc;
            if (!analog) { r.beta *= exp(-sc * (t - tl)); tl = t; }
            // 細かい上限 m で間引く（確率 1 − m/mr で、係数を求めずに仮の衝突とする。段階 83）
            float m = analog ? k.mh + walk_fine(S, k, w, t) : max(walk_fine(S, k, w, t) - w.mn, 0.0f);
            if (!(rng.next() * mr < m)) { tau = -log(1.0f - rng.next()); continue; }
            VolCoef c = vol_coef(S, U, vs, o + d * t, d, pi);
            float3 st = c.s + c.a - sc;
            float3 sn = m - st;
            if (analog) {
                float3 wr = abs(thr * r.beta * st), wn = abs(thr * r.beta * sn);
                float pr = wr.x + wr.y + wr.z, pn = wn.x + wn.y + wn.z;
                if (!(pr + pn > 0.0f)) { r.beta = 0.0f; break; }
                pr = pr / (pr + pn);
                if (rng.next() < pr) {
                    r.beta *= c.s / (m * pr);
                    r.a_ok = true; r.a_t = t; r.a_c = c;
                    break;
                }
                r.beta *= sn / (m * (1.0f - pr));
            } else {
                r.beta *= sn / m;
                if (!trk_roulette(r.beta, rng)) break;
            }
            tau = -log(1.0f - rng.next());
        } else if (w.tn < t1) {
            tau -= avail;
            bacc += w.m * (w.tn - tseg);
            tseg = w.tn;
            t = w.tn;
            if (!analog) {
                r.beta *= exp(-sc * (t - tl));
                tl = t;
                if (!trk_roulette(r.beta, rng)) break;
            }
            walk_next(S, k, o, d, t1, w);
        } else {
            if (!analog) r.beta *= exp(-sc * (t1 - tl));
            break;
        }
    }
    if (r.f_ok) {
        r.f_w = fa * (W / fsel);
        r.f_ok = all(isfinite(r.f_w));
    }
    return r;
}

// 影レイの区間の透過率（長さ無限ならワールドのボリュームだけ）
inline float3 vol_tr(constant Scene& S, constant Uniforms& U, thread const VolStack& vs, float3 o, float3 d,
                     float len, float uj) {
    if (!(len < 1e20f)) {
        float3 st = U.vol_ws.xyz + U.vol_wa.xyz;
        return select(float3(1.0f), float3(0.0f), st > 0.0f);
    }
    if (!FC_VOL || (vs.n == 0u && U.vol_wa.w <= 0.0f)) return 1.0f;
    // 場所で変わるボリュームに上限の升目があれば、比のトラッキング（段階 81）
    VolTrk vk = vol_trk(S, U, vs);
    if (vk.n > 0u && vk.ok) {
        uint seed = hash_u(as_type<uint>(uj) ^ hash_u(as_type<uint>(o.x) ^ hash_u(as_type<uint>(o.y) ^ hash_u(as_type<uint>(o.z) ^
                    hash_u(as_type<uint>(d.x + d.y * 3.0f + d.z * 7.0f) ^ as_type<uint>(len))))));
        return vol_ratio(S, U, vk, vs, o, d, len, seed);
    }
    // 影レイは透過率だけなので、歩幅を 2 倍にして軽くする（位置のずらしで平均は合う）
    uint n = (vol_steps(S, vs, len) + 1u) / 2u;
    float dt = len / float(n);
    PathInfo spi = shadow_path_info();
    float3 tau = 0.0f;
    for (uint i = 0; i < n; i++) {
        VolCoef c = vol_coef(S, U, vs, o + d * ((float(i) + uj) * dt), d, spi);
        tau += vol_tau(c.s + c.a, dt);
    }
    return exp(-tau);
}

// 1 つ目の歩の中の位置のずらし（影レイ用。光線から決める）
inline float ray_jitter(float3 o, float3 d) {
    uint h = hash_u(as_type<uint>(o.x) ^ hash_u(as_type<uint>(o.y) ^ hash_u(as_type<uint>(o.z) ^ hash_u(as_type<uint>(d.x + d.y * 3.0f + d.z * 7.0f)))));
    return float(h >> 8) * (1.0f / 16777216.0f);
}

// 影レイ: 光源まで遮られていなければ透過率（アルファ・ボリューム・霧）を返す。vs は影レイの出発点の媒質
// ライトリンクのビット集合 m（64 bit）にセット k が入っているか（k >= 64 は「絞らない」）
inline bool mask_has(uint2 m, uint k) {
    return k >= 64u || ((k < 32u ? m.x >> k : m.y >> (k - 32u)) & 1u) != 0u;
}

template <typename Accel, typename Isect, bool Inst>
inline float3 shadow_geo(constant Scene& s, constant Uniforms& U, Accel accel,
                         RayOrg o, float3 d, float tmax, thread const VolStack& vs, uint2 sm, uint2 tgt);

// sm: 光源の「影を落とさせるシャドウセット」（シャドウリンク。全ビット 1 = リンクなし）
// tgt: 光源の三角形（インスタンス, 三角形）。指定すると tmax は光源の点までの距離そのままで、その三角形には当たらない
// ものとして調べる（Cycles の light_prim と同じ）。0.999 倍で手前に止めると、浅い角度で光源に向かう光線が
// 光源の三角形自身に当たって、接地した発光メッシュの近くが暗くなるため
template <typename Accel, typename Isect, bool Inst>
inline float3 shadow(constant Scene& s, constant Uniforms& U, Accel accel,
                     RayOrg o, float3 d, float tmax, thread const VolStack& vs, uint2 sm = uint2(0xffffffffu),
                     uint2 tgt = uint2(0xffffffffu)) {
    if (FC_KIRI && vs.kf > 0.0f && max3(vs.ku) > 0.0f) {
        float kf = min(vs.kf, kiri_kcut(U));   // 影の光線は、前へ散る山を切った濃さ（段階 102）
        // 霧（段階 101）: 透過率を先に求め、ほとんど届かない光線は確率で省く（残した分は重みを増すので偏らない）
        // むらのあるときは、平均の濃さの透過率（式で求まる）が小さければ、むらを見る前にも省く
        float g = 1.0f;
        int3 dq = int3(floor(d * 32.0f));
        if (FC_MURA) {
            float2 sp = kuuki_span(U, o.p, d, 0.0f, tmax);
            g = clamp(kuuki_seg(U, vs.ku, kf, o.p, d, sp.x, sp.y).y * (1.0f / KIRI_RR), 0.1f, 1.0f);
            if (g < 1.0f && u2f_incl(hash_uint4(vs.seed + 4u, as_type<uint>(dq.x), as_type<uint>(dq.y), as_type<uint>(dq.z))) >= g) return 0.0f;
        }
        float3 T = kuuki_tr(U, vs.ku, kf, o.p, d, tmax, vs.seed) / g;
        float q = max3(T) * (1.0f / KIRI_RR);
        if (!(q > 0.0f)) return 0.0f;
        if (q < 1.0f) {
            if (u2f_incl(hash_uint4(vs.seed + 3u, as_type<uint>(dq.x), as_type<uint>(dq.y), as_type<uint>(dq.z))) >= q) return 0.0f;
            T /= q;
        }
        float3 v = shadow_geo<Accel, Isect, Inst>(s, U, accel, o, d, tmax, vs, sm, tgt) * T;
        if (FC_FOG && U.fog.x > 0.0f && max3(v) > 0.0f) v *= fog_tr(U, o.p, d, tmax);
        if (FC_KOUCHU && U.kouchu5.w > 0.0f && max3(v) > 0.0f) v *= kouchu_tr(U, o.p, d, 0.0f, tmax);
        if (FC_KEMURI && max3(v) > 0.0f) v *= exp(-smoke_tau(s, o.p, d, 0.0f, tmax));
        return v;
    }
    float3 v = shadow_geo<Accel, Isect, Inst>(s, U, accel, o, d, tmax, vs, sm, tgt);
    if (FC_FOG && U.fog.x > 0.0f && max3(v) > 0.0f) v *= fog_tr(U, o.p, d, tmax);
    if (FC_KUUKI && max3(vs.ku) > 0.0f && max3(v) > 0.0f) v *= kuuki_tr(U, vs.ku, vs.kf, o.p, d, tmax, vs.seed);
    if (FC_KOUCHU && U.kouchu5.w > 0.0f && max3(v) > 0.0f) v *= kouchu_tr(U, o.p, d, 0.0f, tmax);
    if (FC_KEMURI && max3(v) > 0.0f) v *= exp(-smoke_tau(s, o.p, d, 0.0f, tmax));
    return v;
}

template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 shadow_slow(constant Scene& s, constant Uniforms& U, Accel accel,
                                             RayOrg o, float3 d, float tmax, thread const VolStack& vs, uint2 sm, uint2 tgt);

template <typename Accel, typename Isect, bool Inst>
inline float3 shadow_geo(constant Scene& s, constant Uniforms& U, Accel accel,
                         RayOrg o, float3 d, float tmax, thread const VolStack& vs, uint2 sm, uint2 tgt) {
    if (tmax <= 0.0f) return 0.0f;
    Isect isect;
    isect.assume_geometry_type(geometry_type::triangle);
    isect.force_opacity(forced_opacity::opaque);
    bool has_tgt = tgt.x != 0xffffffffu;
    // 光源の三角形を指定したときは、光源の点の少し先まで調べる（光源の三角形への当たりは計算誤差で前後する）
    ray r(o.p, d, 0.0f, has_tgt ? tmax * 1.001f : tmax);
    if ((!FC_ALPHA || (U.misc.w & 1u) == 0u) && (!FC_LINKS || all(sm == 0xffffffffu))) {
        if (!has_tgt) {
            isect.accept_any_intersection(true);
            auto res = trace_from<Inst>(s, isect, accel, r, o.self TM_ARG(vs.tm));
            if (res.type == intersection_type::none) return 1.0f;
            if ((U.misc.w & 4u) != 0u) { uint2 id = hit_id<Inst>(s, res); hit_count(s, U, obj_of(s, id.x, id.y), HIT_SHADOW, 1u); }
            return 0.0f;
        }
        // 一番近い当たりが光源の三角形自身なら見えている
        isect.accept_any_intersection(false);
        auto res = trace_from<Inst>(s, isect, accel, r, o.self TM_ARG(vs.tm));
        if (res.type == intersection_type::none) return 1.0f;
        uint2 id = hit_id<Inst>(s, res);
        if (all(id == tgt)) return 1.0f;
        hit_count(s, U, obj_of(s, id.x, id.y), HIT_SHADOW, 1u);
        return 0.0f;
    }
    return shadow_slow<Accel, Isect, Inst>(s, U, accel, o, d, has_tgt ? tmax * 1.001f : tmax, vs, sm, tgt);
}

// アルファのあるマテリアル・ボリュームだけの面を通り抜け、ボリュームの透過率を掛ける（呼び出し元ごとに展開しない）
template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 shadow_slow(constant Scene& s, constant Uniforms& U, Accel accel,
                                             RayOrg o, float3 d, float tmax, thread const VolStack& vs, uint2 sm, uint2 tgt) {
    Isect isect;
    isect.assume_geometry_type(geometry_type::triangle);
    isect.force_opacity(forced_opacity::opaque);
    ray r(o.p, d, 0.0f, tmax);
    uint2 self = o.self;
    isect.accept_any_intersection(false);
    bool vols = FC_VOL && (U.vol_wa.w > 0.0f || U.vol.y != 0u);
    VolStack st = vs;
    float uj = vols ? ray_jitter(o.p, d) : 0.0f;
    float3 tr = 1.0f;
    uint nhit = 0;   // 通り抜けたアルファの面の数
    for (uint i = 0; i < 16u; i++) {
        auto res = trace_from<Inst>(s, isect, accel, r, self TM_ARG(vs.tm));
        if (vols) {
            float seg = res.type == intersection_type::none ? tmax : res.distance;
            tr *= vol_tr(s, U, st, r.origin, d, seg, uj);
            if (max3(tr) <= 0.0f) return 0.0f;
        }
        if (res.type == intersection_type::none) return tr;
        uint2 id = hit_id<Inst>(s, res);
        if (all(id == tgt)) return tr;   // 光源の三角形に届いた
        INST_REF(I, s, id.x, vs.tm);
        uint mi = tri_material(s, I, s.meshes[I.info.x], id.y);
        GMaterial m = s.mats[mi];
        uint vf = uint(m.vol_a.w);
        // シャドウリンクでこの光源の影を落とさないオブジェクトは通り抜ける
        bool vonly = (vf & 8u) != 0u ||
                     (!all(sm == 0xffffffffu) && !mask_has(sm, s.objects[obj_of(s, id.x, id.y)].link.y));
        if (!vonly && ((m.tex1.w & 1) == 0 || ++nhit > vs.thit)) {   // 不透明か、通り抜けてよい数を超えた
            hit_count(s, U, obj_of(s, id.x, id.y), HIT_SHADOW, 1u);
            return 0.0f;
        }
        Hit h = make_hit<Inst>(s, id.x, id.y, res.triangle_barycentric_coord TM_ARG(vs.tm));
        if (!vonly) {
            float op;
            if (FC_NODES && m.reg0.w != OPD_NONE && m.prog.y > 0u) {
                PathInfo spi = shadow_path_info();
                spi.ray_length = res.distance;
                NoTrace nt;
                op = eval_surface<Inst>(s, U, h, -d, spi, 0.5f, nt).opacity;
            } else {
                op = m.tex0.w >= 0 ? tex_scalar(s, m.tex0.w, m.chan.w, h.uv) : m.p0.w;
            }
            tr *= 1.0f - clamp(op, 0.0f, 1.0f);
            if (max3(tr) <= 0.0f) return 0.0f;
        }
        if ((vf & 1u) != 0u) vol_cross(st, obj_of(s, id.x, id.y), mi, dot(d, h.ng) < 0.0f);
        RayOrg np = org_through(h, d);
        tmax -= res.distance;
        if (tmax <= 0.0f) return tr;
        r = ray(np.p, d, 0.0f, tmax);
        self = np.self;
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
    uint2  bb;      // 黒体の温度と倍率（ふつうは GLight の ext.zw。薪の火では選んだ塊の煤の光で、倍率が負）
};

inline float spot_atten(GLight L, float3 to_point) {
    float c = dot(normalize(to_point), L.dir.xyz);
    float cs = L.spot.x, sm = L.spot.y;
    if (c <= cs) return 0.0f;
    if (sm <= 0.0f) return 1.0f;
    return smoothstep(0.0f, 1.0f, (c - cs) / sm);
}

// 炎の光源（段階 36）: しずく形の中が場所ごとに光り、光を遮らない（すすの薄い炎）。GLight の値は
//   pos 炎の真ん中, dir 炎の軸（上）の逆, dir.w 高さの半分, u.x 半径（一番太い所）,
//   u.yzw・v.xyz ゆらぎによる軸のずれ（高さ h で v h + u.yzw h²。軸に垂直）, v.w ずれの上限（段階 44）,
//   strength 高さの半分を半径とする球とみなしたときの放射輝度（光度 I / (π (高さ/2)²)。ライトツリー・光子は球として扱う）
// 高さ h（0 = 根元, 1 = 先）での半径は R √r2(h)、r2 = c h (1 − h)^2.4。光の量は高さでは P(h) = a b h^(a−1) (1 − h^a)^(b−1)
// （a = 2.5, b = 3.4。累積が式で解ける Kumaraswamy 分布）、断面では 2 (1 − s)（s = (軸からの距離 / 半径)²）に分ける。
// 根元は暗く、高さの 6〜7 割の所が一番明るい。体積での密度 p（積分すると 1）に光度を掛けたものが、場所ごとの発光になる
inline bool flame_bent(GLight L) { return FC_FLICK && L.v.w > 0.0f; }
inline float3 flame_shift(GLight L, float h) { return (L.v.xyz + L.u.yzw * h) * h; }
inline float flame_r2(float h) { return 7.8435f * h * pow(max(1.0f - h, 0.0f), 2.4f); }
// 体積の中の点を、光の量に比例して選ぶ
inline float3 flame_point(GLight L, float2 u) {
    // 3 つ目の乱数は 2 つの乱数のビットをかき混ぜて作る（hash_combine だけでは偏る）
    float u3 = float(hash_u(hash_combine(hash_u(as_type<uint>(u.x)), as_type<uint>(u.y))) >> 8) * 0x1p-24f;
    float h = pow(1.0f - pow(1.0f - u.x, 1.0f / 3.4f), 0.4f);
    float s = 1.0f - sqrt(1.0f - u.y);
    float r = L.u.x * sqrt(flame_r2(h) * s), ph = 2.0f * PI * u3;
    float3 up = -L.dir.xyz, t, b;
    make_frame(up, t, b);
    float3 y = L.pos.xyz + up * ((2.0f * h - 1.0f) * L.dir.w) + t * (r * cos(ph)) + b * (r * sin(ph));
    return flame_bent(L) ? y + flame_shift(L, h) : y;
}
// 点 o から d の向きの直線に沿った積分: x = 区間 t0〜t1 の ∫ p dt（× 光度で放射輝度）, y = o から先すべての ∫ p t² dt
// （flame_point で点を選んだときの、向きの立体角の pdf）。求積は 16 点の中点則（総量の誤差は 0.2% 以内）
inline float2 flame_line(GLight L, float3 o, float3 d, float t0, float t1) {
    float H = 2.0f * L.dir.w, R2 = L.u.x * L.u.x;
    float3 up = -L.dir.xyz;
    // 炎に一番近い点を基準にする（遠くから見たときに float の桁が落ちないように）
    float tc = dot(L.pos.xyz - o, d);
    float3 q = (o - L.pos.xyz) + tc * d;
    bool bent = flame_bent(L);
    float reach2 = L.dir.w * L.dir.w + R2;
    if (bent) { float r = sqrt(reach2) + L.v.w; reach2 = r * r; }
    if (dot(q, q) > reach2) return 0.0f;
    float qz = dot(q, up) + L.dir.w, dz = dot(d, up);
    float3 qp = q - (qz - L.dir.w) * up, dp = d - dz * up;
    float A = max(dot(dp, dp), 1e-12f), B = dot(qp, dp), C = dot(qp, qp);
    // 高さの範囲と円柱で区間を切り、その高さの範囲で一番太い半径に縮めてもう 2 回切る
    float iz = 1.0f / (abs(dz) < 1e-9f ? 1e-9f : dz);
    float za = -qz * iz, zb = (H - qz) * iz;
    float lo = min(za, zb), hi = max(za, zb), rm = R2;
    for (uint k = 0; k < 3u; k++) {
        if (bent) {
            // 曲がった炎: 今の区間の高さの真ん中で軸を直線に直し、傾いた直線として切る。残りの曲がりの分だけ太くしておく
            float h1 = saturate((qz + lo * dz) / H), h2 = saturate((qz + hi * dz) / H), hm = 0.5f * (h1 + h2);
            float3 sl = L.v.xyz + 2.0f * hm * L.u.yzw;
            float3 p0 = qp - flame_shift(L, hm) - sl * (qz / H - hm), p1 = dp - sl * (dz / H);
            A = max(dot(p1, p1), 1e-12f), B = dot(p0, p1), C = dot(p0, p0);
            float r = sqrt(rm) + length(L.u.yzw) * 0.25f * (h2 - h1) * (h2 - h1);
            rm = r * r;
        }
        float disc = B * B - A * (C - rm);
        if (disc <= 0.0f) return 0.0f;
        float sq = sqrt(disc);
        lo = max(lo, (-B - sq) / A);
        hi = min(hi, (-B + sq) / A);
        if (hi <= lo) return 0.0f;
        float h1 = saturate((qz + lo * dz) / H), h2 = saturate((qz + hi * dz) / H);
        rm = R2 * flame_r2(clamp(0.294118f, min(h1, h2), max(h1, h2))) * 1.0001f;
    }
    lo = max(lo, -tc);
    if (hi <= lo) return 0.0f;
    float dt = (hi - lo) / 16.0f;
    float2 sum = 0.0f;
    for (uint i = 0; i < 16u; i++) {
        float t = lo + (float(i) + 0.5f) * dt;
        float h = (qz + t * dz) / H;
        if (h <= 0.0f || h >= 1.0f) continue;
        float r2 = flame_r2(h);
        float s;
        if (bent) {
            float3 a = qp + t * dp - flame_shift(L, h);
            s = dot(a, a) / (R2 * r2);
        } else s = (C + t * (2.0f * B + t * A)) / (R2 * r2);
        if (s >= 1.0f) continue;
        float h15 = h * sqrt(h);
        float p = 8.5f * h15 * pow(max(1.0f - h15 * h, 0.0f), 2.4f) * (1.0f - s) / r2;
        float tw = t + tc;
        float part = saturate((min(tw + 0.5f * dt, t1) - max(tw - 0.5f * dt, t0)) / dt);   // 区間に入る割合
        sum += p * float2(part, tw * tw);
    }
    return sum * (dt * 2.0f / (PI * R2 * H));
}
// 炎の光度（向きによらない）
inline float3 flame_intensity(GLight L) { return L.strength.xyz * (PI * L.dir.w * L.dir.w); }

// 薪の火（段階 63）: 燃えるガスの塊（maki.rs）の集まり。塊は、動いた向き a に伸びたガウス形の発光（光を遮らない）。
// 塊 1 つは float4 が 4 つ: [0] 中心, 明るさの割合 f（ライトで和が 1）/ [1] a, 1/σ∥² − 1/σ⊥² / [2] 1/σ⊥², 1/((2π)^1.5 σ⊥² σ∥),
// 温度, 煤の光の倍率 / [3] 明るさ 1 の RGB, σ∥。ライトの u.x・u.y に、最初の球の番号と球の数（どちらも uint のビット）
constant uint MAKI_CHUNK = 32u;
// 誤差関数（Abramowitz–Stegun 7.1.26。誤差 1.5e−7）と標準正規分布の累積
inline float maki_erf(float x) {
    float a = abs(x), t = 1.0f / (1.0f + 0.3275911f * a);
    float y = 1.0f - (((((1.061405429f * t - 1.453152027f) * t) + 1.421413741f) * t - 0.284496736f) * t + 0.254829592f) * t * exp(-a * a);
    return x < 0.0f ? -y : y;
}
inline float maki_phi(float x) { return 0.5f + 0.5f * maki_erf(x * 0.70710678f); }
struct MakiLine {
    float3 e;       // 区間 t0〜t1 の Σ f ∫ G dt × 色（RGB、スペクトルなら 3 つの波長の値）。× 光度で放射輝度
};
// 光源サンプリングの向きの立体角の pdf の近似: 32 個ずつの塊を 1 つの丸いガウスにまとめ、o から先の Σ w ∫ G t² dt を求める。
// MIS の重みにだけ使う（光源サンプリングの見積もりは 光度 × 色 / 距離² で、pdf は打ち消し合う）ので、光源と BSDF の両方で
// この同じ近似を使えば偏らない。塊をすべて足すより 32 倍ほど速い
inline float maki_pdf(constant Scene& S, GLight L, float3 o, float3 d) {
    uint c0 = as_type<uint>(L.u.x), nc = as_type<uint>(L.u.y);
    float p = 0.0f;
    for (uint ci = 0; ci < nc; ci++) {
        float4 gc = S.maki_chunk[3u * (c0 + ci) + 1u], gk = S.maki_chunk[3u * (c0 + ci) + 2u];
        if (gk.x <= 0.0f) continue;
        float3 D = o - gc.xyz;
        float dd = dot(D, d);
        // 軸からのずれは、|D|² − dd² でなく、ずれのベクトルから求める（遠くからでは大きな数どうしの引き算で桁が落ちる）
        float3 P = D - dd * d;
        float qm = gk.y * dot(P, P);
        float sA = sqrt(gk.y), m = -dd;
        float g = gk.x * gk.z * exp(-0.5f * qm) * 2.5066283f / sA;
        float z = m * sA;
        // (m² + σ²)Φ(z) + mσφ(z) は負にならないが、塊が光線の後ろの遠く（z ≪ 0）では float の引き算で小さな負になることがある
        // （段階 66 で直した。煙の散乱の見積もりが負の確率で割り、−10¹⁵ ほどの値が出た）
        p += g * max((m * m + 1.0f / gk.y) * maki_phi(z) + (m / sA) * 0.39894228f * exp(-0.5f * z * z), 0.0f);
    }
    return p;
}
// 点 o から d の向きの直線。ガウスの直線に沿った積分は式で解ける（q(t) = A t² + 2 B t + C）。5σ より離れた塊は数えない
inline MakiLine maki_line(constant Scene& S, GLight L, float3 o, float3 d, float t0, float t1, bool wl_on, Wl w) {
    MakiLine r;
    r.e = 0.0f;
    float3 oc = L.pos.xyz - o;
    float tc = dot(oc, d), R = L.dir.w;
    if (dot(oc, oc) - tc * tc > R * R || tc + R < 0.0f) return r;
    uint c0 = as_type<uint>(L.u.x), nc = as_type<uint>(L.u.y);
    if (!(t1 > t0)) return r;
    for (uint ci = 0; ci < nc; ci++) {
        float4 ch = S.maki_chunk[3u * (c0 + ci)];
        float3 q = ch.xyz - o;
        float tq = dot(q, d);
        if (dot(q, q) - tq * tq > ch.w * ch.w || tq + ch.w < 0.0f) continue;
        uint b0 = (c0 + ci) * MAKI_CHUNK;
        for (uint j = 0; j < MAKI_CHUNK; j++) {
            device const float4* B = S.maki_blob + 4u * (b0 + j);
            float4 x0 = B[0];
            if (x0.w <= 0.0f) continue;
            float4 x1 = B[1], x2 = B[2];
            // 光線の原点を、塊の中心に一番近い光線上の点 o + tp d へずらしてから求める（段階 65）。o のままでは、細い塊（火の粉。
            // 1/σ² が 10⁶ ほど）を遠くから見ると、qm = C − B²/A が大きな数どうしの引き算になり、桁が落ちて負の大きな値になった
            float3 D0 = o - x0.xyz;
            float tp = -dot(D0, d);
            float3 D = D0 + tp * d;
            float ad = dot(x1.xyz, d), aD = dot(x1.xyz, D);
            float A = max(x2.x + x1.w * ad * ad, min(x2.x, x2.x + x1.w));
            float Bq = x2.x * dot(D, d) + x1.w * aD * ad;
            float C = x2.x * dot(D, D) + x1.w * aD * aD;
            float qm = max(C - Bq * Bq / A, 0.0f);
            if (qm > 25.0f) continue;
            float sA = sqrt(A), m = tp - Bq / A;
            float g = x0.w * x2.y * exp(-0.5f * qm) * 2.5066283f / sA;
            float lin = g * (maki_phi((t1 - m) * sA) - maki_phi((t0 - m) * sA));
            // 倍率が負の塊は火の粉（段階 65）の灰色体の光
            if (lin > 0.0f) r.e += lin * (wl_on ? (x2.w < 0.0f ? wl_planck(w, x2.z, -x2.w) : wl_soot(w, x2.z, x2.w)) : B[3].xyz);
        }
    }
    return r;
}
// 塊を明るさの割合で選び、その中の点を選ぶ。bi は選んだ塊の番号
inline float3 maki_point(constant Scene& S, GLight L, float2 u, thread uint& bi) {
    uint first = as_type<uint>(L.u.x) * MAKI_CHUNK, n = as_type<uint>(L.u.y) * MAKI_CHUNK;
    uint lo = first, hi = first + n - 1u;
    while (lo < hi) {
        uint mid = (lo + hi) >> 1;
        if (u.x < S.maki_cdf[mid]) hi = mid; else lo = mid + 1u;
    }
    bi = lo;
    device const float4* B = S.maki_blob + 4u * lo;
    // 残りの 3 つの乱数は、2 つの乱数のビットをかき混ぜて作る（flame_point と同じ）
    uint h = hash_u(hash_combine(hash_u(as_type<uint>(u.x)), as_type<uint>(u.y)));
    float u3 = float(h >> 8) * 0x1p-24f, u4 = float(hash_u(h ^ 0x68bc21ebu) >> 8) * 0x1p-24f, u5 = float(hash_u(h ^ 0x02e5be93u) >> 8) * 0x1p-24f;
    float r1 = sqrt(-2.0f * log(max(1.0f - u.y, 1e-7f))), r2 = sqrt(-2.0f * log(max(1.0f - u4, 1e-7f)));
    float n1 = r1 * cos(2.0f * PI * u3), n2 = r1 * sin(2.0f * PI * u3), n3 = r2 * cos(2.0f * PI * u5);
    float3 a = B[1].xyz, t, b;
    make_frame(a, t, b);
    float sp = rsqrt(B[2].x);
    return B[0].xyz + sp * (n1 * t + n2 * b) + B[3].w * n3 * a;
}

// 花火（段階 68）: 星の通り道の線分 1 つ（p0〜p1、1 m あたりの光の割合が w0 から w1 へ直線で変わる、太さ s のガウスの線）を、
// 光線 o + t d（t0〜t1）に沿って積分する。光線の向きには長いとして式で解き（線分に垂直な 2 次元のガウスを、線分に沿って
// 誤差関数で積分）、光線の区間から外れる分は、一番近い所の前後のガウスの割合で減らす。s は、カメラから見るとき
// 画素の角度 × 距離 まで太らせる（kap。光の量は変えない）
inline float hanabi_seg(float3 o, float3 d, float t0, float t1, float4 A, float4 B, float sg, float kap) {
    float3 e = B.xyz - A.xyz;
    float3 q = A.xyz - o;
    float ee = dot(e, e), ed = dot(e, d);
    // 線分の上の点 u の、光線からの距離² = a (u − u0)² + D
    float a = max(ee - ed * ed, 0.0f);
    bool par = a <= 1e-8f * ee;
    float u0 = par ? 0.5f : -(dot(q, e) - dot(q, d) * ed) / a;
    float uc = clamp(u0, 0.0f, 1.0f);
    float3 m = q + (par ? 0.5f : clamp(u0, -1e4f, 1e4f)) * e;
    float3 mp = m - dot(m, d) * d;
    float D = dot(mp, mp);
    float tc = dot(q + uc * e, d);
    float s2 = sg * sg + kap * kap * max(tc, 0.0f) * max(tc, 0.0f);
    float s = sqrt(s2);
    if (tc + 5.0f * s < t0 || tc - 5.0f * s > t1 || D > 36.0f * s2) return 0.0f;
    float g = exp(-0.5f * D / s2) / (2.0f * PI * s2);
    float L = sqrt(ee), l0 = A.w, dl = B.w - A.w;
    float al = 0.5f * a / s2;
    float v;
    if (par || al < 1e-6f) {
        v = l0 + 0.5f * dl;
    } else {
        float r = sqrt(al);
        float i0 = 0.88622693f / r * (maki_erf(r * (1.0f - u0)) - maki_erf(-r * u0));
        float i1 = (exp(-al * u0 * u0) - exp(-al * (1.0f - u0) * (1.0f - u0))) / (2.0f * al);
        v = (l0 + dl * u0) * i0 + dl * i1;
    }
    float c = maki_phi((t1 - tc) / s) - maki_phi((t0 - tc) / s);
    return max(L * g * v * c, 0.0f);
}
// 花火の線分の色: スペクトルでは炎色反応の帯（温度が −2 以下）か黒体、RGB では明るさ 1 の色
inline float3 hanabi_wl(Wl w, float T, float k) {
    return T < -1.5f ? wl_hanabi(w, uint(-T - 1.5f), k) : wl_planck(w, T, k);
}
// 花火の玉 1 つの光を、光線の区間 t0〜t1 で足す（星ごとのカプセルで間引いてから線分を数える。÷ 玉の光の量 の割合）
inline float3 hanabi_line(constant Scene& S, GLight L, float3 o, float3 d, float t0, float t1, bool wl_on, Wl w) {
    float R = L.dir.w, sg = L.v.x, kap = L.v.y;
    float3 oc = L.pos.xyz - o;
    float tc = dot(oc, d);
    float3 pc = oc - tc * d;
    float sm = sqrt(sg * sg + kap * kap * (max(tc, 0.0f) + R) * (max(tc, 0.0f) + R));
    if (tc + R + 5.0f * sm < t0 || tc - R - 5.0f * sm > t1 || dot(pc, pc) > (R + 5.0f * sm) * (R + 5.0f * sm)) return 0.0f;
    uint s0 = as_type<uint>(L.u.x), ns = as_type<uint>(L.u.y);
    float3 sum = 0.0f;
    for (uint j = s0; j < s0 + ns; j++) {
        device const float4* P = S.hanabi_star + 3u * j;
        // カプセルの軸 a〜b と光線の区間の、一番近い点。軸の上の点は、光線の直線に一番近い所を式で求めて端で止め、
        // 光線の区間の外なら、区間の端に一番近い軸の点にする（交互に寄せるだけでは、カメラの方へ飛ぶ星で収束しない）
        float3 a = P[0].xyz, ab = P[1].xyz - a;
        float l2 = max(dot(ab, ab), 1e-12f);
        float3 ao = a - o;
        float abd = dot(ab, d), den = l2 - abd * abd;
        float u = den > 1e-6f * l2 ? clamp((dot(ao, d) * abd - dot(ao, ab)) / den, 0.0f, 1.0f) : 0.5f;
        float t = dot(ao + u * ab, d);
        if (t < t0 || t > t1) {
            t = clamp(t, t0, t1);
            u = clamp(dot(o + t * d - a, ab) / l2, 0.0f, 1.0f);
        }
        float3 dv = o + t * d - (a + u * ab);
        float sh = sqrt(sg * sg + kap * kap * max(t, 0.0f) * max(t, 0.0f));
        float rr = P[0].w + 5.0f * sh;
        if (dot(dv, dv) > rr * rr) continue;
        uint f0 = as_type<uint>(P[2].x), n = as_type<uint>(P[2].y);
        for (uint k = f0; k < f0 + n; k++) {
            device const float4* Q = S.hanabi_seg + 4u * k;
            float v = hanabi_seg(o, d, t0, t1, Q[0], Q[1], sg, kap);
            if (v > 0.0f) sum += v * (wl_on ? hanabi_wl(w, Q[3].x, Q[3].y) : Q[2].xyz);
        }
    }
    return sum;
}
// 花火の光源サンプリングの点: 線分を光の量で選び、その中の位置を光の密度（直線）に比例して選ぶ。k は選んだ線分
inline float3 hanabi_point(constant Scene& S, GLight L, float2 u, thread uint& k) {
    uint f0 = as_type<uint>(L.u.z), n = as_type<uint>(L.u.w);
    uint lo = f0, hi = f0 + n - 1u;
    while (lo < hi) {
        uint mid = (lo + hi) >> 1;
        if (u.x < S.hanabi_cdf[mid]) hi = mid; else lo = mid + 1u;
    }
    k = lo;
    device const float4* Q = S.hanabi_seg + 4u * lo;
    float w0 = Q[0].w, w1 = Q[1].w;
    float x = abs(w1 - w0) <= 1e-4f * (w0 + w1) ? u.y : (sqrt(max(w0 * w0 + (w1 * w1 - w0 * w0) * u.y, 0.0f)) - w0) / (w1 - w0);
    return mix(Q[0].xyz, Q[1].xyz, clamp(x, 0.0f, 1.0f));
}

// n: 受ける点の法線（0 = 向きを問わない。ボリュームと透過のある面）。球の光源の中にいるときだけ使う
inline bool sample_light(constant Scene& S, GLight L, float3 x, float3 n, float2 u, thread LightSample& ls) {
    int type = int(L.pos.w);
    ls.bb = L.ext.zw;
    if (type == 1) {
        // サン
        float3 axis = -L.dir.xyz;
        float om = L.spot.w;
        if (om <= 0.0f) {
            ls.wi = axis; ls.pdf = 0.0f; ls.Li = L.strength.xyz;
        } else {
            ls.wi = sample_cone_om(u, om, axis);
            ls.pdf = 1.0f / (2.0f * PI * om);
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
    if (FC_FLAME && type == 4) {
        // 炎: 体積の中の点を選ぶ。1 回の見積もりは 光度 / 距離²（pdf は MIS のために、その向きの直線で積分したもの）
        float3 dv = flame_point(L, u) - x;
        float d2 = dot(dv, dv);
        if (d2 <= 1e-12f) return false;
        ls.dist = sqrt(d2);
        ls.wi = dv / ls.dist;
        ls.pdf = flame_line(L, x, ls.wi, 0.0f, INFINITY).y;
        ls.Li = flame_intensity(L) / d2;
        // 縁をかすめて求積が 0 になる向きは、反射で当たる側も 0 なので、pdf = 0（重み 1）のままこちらだけで数える
        if (ls.pdf > 0.0f) ls.Li *= ls.pdf;
        return true;
    }
    if (FC_FLAME && type == 5) {
        // 薪の火: 塊を選び、その中の点を選ぶ。色は選んだ塊の煤の光（どの塊を選んでも偏らない）。火の粉の塊は倍率が負で、
        // bb.y が正になり、wl_light が灰色体（プランクの式）にする
        uint bi;
        float3 dv = maki_point(S, L, u, bi) - x;
        float d2 = dot(dv, dv);
        if (d2 <= 1e-12f) return false;
        ls.dist = sqrt(d2);
        ls.wi = dv / ls.dist;
        ls.pdf = maki_pdf(S, L, x, ls.wi);
        device const float4* B = S.maki_blob + 4u * bi;
        // 光度 / 距離² は、選んだ点のすぐ近く（煙の中や、炎の中の薪）で値が跳ねる。本当の光の場は塊のガウスに広がった発光で、
        // 塊の中でも有限なので、距離² に塊の太さ² を足す（段階 66。塊から太さより離れた所ではほとんど変わらない）
        ls.Li = flame_intensity(L) / (d2 + 1.0f / B[2].x);
        if (FC_SPEC) {
            ls.bb = uint2(as_type<uint>(B[2].z), as_type<uint>(-B[2].w));
        } else {
            ls.Li *= B[3].xyz;
            ls.bb = uint2(0u);
        }
        if (ls.pdf > 0.0f) ls.Li *= ls.pdf;
        return true;
    }
    if (FC_FLAME && type == 6) {
        // 花火（段階 68）: 線分を光の量で選び、その中の点を選ぶ。星は遠くて小さいので点の光源と同じく扱い（pdf = 0）、
        // 反射の向きで当たった光は数えない（render の炎の区間で、光源サンプリングをした点からの光線では足さない）
        if (as_type<uint>(L.u.w) == 0u) return false;
        uint k;
        float3 dv = hanabi_point(S, L, u, k) - x;
        float d2 = dot(dv, dv);
        if (d2 <= 1e-12f) return false;
        ls.dist = sqrt(d2);
        ls.wi = dv / ls.dist;
        ls.pdf = 0.0f;
        device const float4* Q = S.hanabi_seg + 4u * k;
        ls.Li = flame_intensity(L) / (d2 + L.v.x * L.v.x);
        if (FC_SPEC) {
            ls.bb = uint2(as_type<uint>(Q[3].x), as_type<uint>(Q[3].y));
        } else {
            ls.Li *= Q[2].xyz;
            ls.bb = uint2(0u);
        }
        return true;
    }
    // 点・スポット
    float3 d = L.pos.xyz - x;
    float d2 = dot(d, d);
    float dist = sqrt(d2);
    float r = L.dir.w;
    float3 axis = d / dist;
    if (r <= 0.0f) {
        float att = type == 2 ? spot_atten(L, -axis) : 1.0f;
        if (att <= 0.0f) return false;
        ls.wi = axis; ls.dist = dist; ls.pdf = 0.0f;
        ls.Li = L.strength.xyz * att / d2;
        return true;
    }
    if (L.spot.w > 0.5f) {
        // Soft Falloff: 受ける点の方を向いた半径 r の円盤（Cycles の point.h / spot.h と同じ）
        float3 ln = -axis;
        float3 t, b;
        make_frame(ln, t, b);
        float2 q = sample_disk(u) * r;
        float3 dd = L.pos.xyz + t * q.x + b * q.y - x;
        float t2 = dot(dd, dd);
        if (t2 <= 1e-12f) return false;
        float dl = sqrt(t2);
        ls.wi = dd / dl;
        float c = -dot(ln, ls.wi);
        if (c <= 0.0f) return false;
        float att = type == 2 ? spot_atten(L, -ls.wi) : 1.0f;
        if (att <= 0.0f) return false;
        ls.dist = dl;
        ls.pdf = t2 / (PI * r * r * c);
        ls.Li = L.strength.xyz * att;
        return true;
    }
    if (dist <= r) {
        // 球の中: 法線のまわりの余弦分布（透過・ボリュームなら全方向）で向きを選ぶ（Cycles と同じ。スポットの減衰はかけない）
        if (all(n == 0.0f)) {
            float z = 1.0f - 2.0f * u.x;
            float sr = sqrt(max(0.0f, 1.0f - z * z));
            float ph = 2.0f * PI * u.y;
            ls.wi = float3(sr * cos(ph), sr * sin(ph), z);
            ls.pdf = 1.0f / (4.0f * PI);
        } else {
            float2 dk = sample_disk(u);
            float3 t, b;
            make_frame(n, t, b);
            float cz = sqrt(max(0.0f, 1.0f - dot(dk, dk)));
            ls.wi = normalize(t * dk.x + b * dk.y + n * cz);
            ls.pdf = cz / PI;
            if (ls.pdf <= 0.0f) return false;
        }
        float ct = dot(ls.wi, axis);
        ls.dist = dist * ct + sqrt(max(0.0f, r * r - d2 + d2 * ct * ct));
        ls.Li = L.strength.xyz;
        return true;
    }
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
    // スポットの減衰は選んだ向きで見る（Cycles と同じ）
    float att = type == 2 ? spot_atten(L, -ls.wi) : 1.0f;
    if (att <= 0.0f) return false;
    ls.Li = L.strength.xyz * att;
    return true;
}

// BSDF レイが光源に当たるか（カメラ・反射から光源が見える）
// n: 光線を出した点の法線（0 = 向きを問わない）。sample_light と同じ
inline bool hit_light(GLight L, float3 o, float3 d, float tmax, float3 n, thread float& t_hit, thread float3& Le, thread float& pdf) {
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
        float att = type == 2 ? spot_atten(L, -d) : 1.0f;
        if (att <= 0.0f) return false;
        if (L.spot.w > 0.5f) {
            // Soft Falloff: 光線の出発点を向いた円盤
            float3 ln = normalize(o - L.pos.xyz);
            float dn = dot(d, ln);
            if (dn >= 0.0f) return false;
            float t = dot(L.pos.xyz - o, ln) / dn;
            if (t <= 1e-5f || t >= tmax) return false;
            float3 y = o + d * t - L.pos.xyz;
            if (dot(y, y) > r * r) return false;
            t_hit = t;
            Le = L.strength.xyz * att;
            pdf = t * t / (PI * r * r * -dn);
            return true;
        }
        float3 oc = o - L.pos.xyz;
        float b = dot(oc, d);
        float cc = dot(oc, oc) - r * r;
        if (cc <= 0.0f) {
            // 球の中から: 内側の面に当たる
            float t = -b + sqrt(max(0.0f, b * b - cc));
            if (t <= 1e-5f || t >= tmax) return false;
            t_hit = t;
            Le = L.strength.xyz;
            pdf = all(n == 0.0f) ? 1.0f / (4.0f * PI) : max(dot(n, d), 0.0f) / PI;
            return pdf > 0.0f;
        }
        float disc = b * b - cc;
        if (disc < 0.0f) return false;
        float t = -b - sqrt(disc);
        if (t <= 1e-5f || t >= tmax) return false;
        float d2 = dot(oc, oc);
        float s2 = r * r / d2;
        float cmax = sqrt(max(0.0f, 1.0f - s2));
        float one_m = s2 / (1.0f + cmax);
        t_hit = t;
        Le = L.strength.xyz * att;
        pdf = 1.0f / (2.0f * PI * one_m);
        return true;
    }
    return false;
}

// サンを逃げたレイで評価
inline bool hit_sun(GLight L, float3 d, thread float3& Le, thread float& pdf) {
    float om = L.spot.w;
    if (om <= 0.0f) return false;
    // 1 − cos(d と軸の角度) = |d − 軸|² / 2（d は長さ 1）。内積と cos(半角) で比べると、小さな円盤で桁が落ちる
    float3 e = d + L.dir.xyz;
    if (0.5f * dot(e, e) > om) return false;
    Le = L.strength.xyz;
    pdf = 1.0f / (2.0f * PI * om);
    return true;
}

// ---------------------------------------------------------------------------
// ライトツリー（段階 9。Cycles の kernel/light/tree.h を移したもの）
// 受ける点 P（法線 N。N = 0 ならボリュームか透過のある面で、向きを問わない）から見た重要度の
// 上限と下限で子を選びながら下り、葉の中の光源を 1 つ選ぶ。recv は受け手のライトセット（64 以上 = 絞らない）
// ---------------------------------------------------------------------------

inline void lt_importance(float3 N, bool trans, float3 ptc, float cos_u, float3 axis, float4 trig,
                          float max_d, float min_d, float energy, thread float& mx, thread float& mn) {
    mx = 0.0f;
    mn = 0.0f;
    float sin_u = sqrt(max(0.0f, 1.0f - cos_u * cos_u));
    float cmin_i = 1.0f, cmax_i = 1.0f;
    if (any(N != 0.0f)) {
        float ci = trans ? abs(dot(ptc, N)) : dot(ptc, N);
        float si = sqrt(max(0.0f, 1.0f - ci * ci));
        cmin_i = ci >= cos_u ? 1.0f : ci * cos_u + si * sin_u;
        if (!trans && cmin_i < 0.0f) return;
        cmax_i = max(ci * cos_u - si * sin_u, 0.0f);
    }
    float ct = clamp(dot(axis, -ptc), -1.0f, 1.0f);
    float st = sqrt(max(0.0f, 1.0f - ct * ct));
    float ctmu = ct * cos_u + st * sin_u;
    float co = trig.x, so = trig.y;
    float cmin_o;
    if (ct >= cos_u || ctmu >= co) {
        cmin_o = 1.0f;
    } else if (ctmu > trig.z) {
        float stmu = sqrt(max(0.0f, 1.0f - ctmu * ctmu));
        cmin_o = ctmu * co + stmu * so;
    } else {
        return;
    }
    mx = abs(cmin_i * energy * cmin_o / (min_d * min_d));
    float ctpu = ct * cos_u - st * sin_u;
    if (ct < 0.0f || cos_u < 0.0f || ctpu < trig.w) {
        mn = 0.0f;
    } else {
        float stpu = sqrt(max(0.0f, 1.0f - ctpu * ctpu));
        float cmax_o = ctpu * co - stpu * so;
        mn = abs(cmax_i * energy * cmax_o / (max_d * max_d));
    }
}

inline void lt_node_imp(constant Scene& S, uint ni, float3 P, float3 N, bool trans, uint recv, thread float& mx, thread float& mn) {
    mx = 0.0f;
    mn = 0.0f;
    device const GLtNode& nd = S.lt_nodes[ni];
    if (!mask_has(nd.mask.xy, recv)) return;
    float3 c = 0.5f * (nd.bmin.xyz + nd.bmax.xyz);
    float3 ext = nd.bmax.xyz - c;
    if (!trans && !(dot(N, c - P) + dot(abs(N), abs(ext)) > 0.0f)) return;
    float3 d = c - P;
    float dist = length(d);
    float3 ptc = dist > 0.0f ? d / dist : float3(0.0f, 0.0f, 1.0f);
    float r2 = dot(ext, ext);
    float cos_u = dist * dist <= r2 ? -1.0f : sqrt(max(0.0f, 1.0f - r2 / (dist * dist)));
    dist = max(0.5f * sqrt(r2), dist);
    lt_importance(N, trans, ptc, cos_u, nd.axis.xyz, nd.trig, dist, dist, nd.bmin.w, mx, mn);
}

inline void lt_emit_imp(constant Scene& S, uint ei, float3 P, float3 N, bool trans, uint recv, thread float& mx, thread float& mn) {
    mx = 0.0f;
    mn = 0.0f;
    device const GLtEmitter& E = S.lt_emit[ei];
    if (!mask_has(E.mask.xy, recv)) return;
    float3 axis = E.axis.xyz;
    float theta_o = E.axis.w, energy = E.c.w;
    float3 centroid;
    float cos_u;
    float2 dist;
    float3 ptc;
    bool vis;
    if (E.info.x == 1u) {
        centroid = E.c.xyz;
        float3 d = centroid - P;
        float md = length(d);
        ptc = md > 0.0f ? d / md : float3(0.0f, 0.0f, 1.0f);
        dist = float2(md);
        cos_u = 1.0f;
        bool above = false;
        float3 vs[3] = {E.v0.xyz, E.v1.xyz, E.v2.xyz};
        for (uint i = 0; i < 3u; i++) {
            float3 dv = vs[i] - P;
            float lv = length(dv);
            float3 pc = lv > 0.0f ? dv / lv : ptc;
            cos_u = min(cos_u, dot(ptc, pc));
            above = above || dot(pc, N) > 0.0f;
            dist.x = max(dist.x, lv);
        }
        vis = (theta_o != 0.0f || dot(axis, ptc) < 0.0f) && above;
    } else {
        GLight L = S.lights[E.info.y];
        int type = int(L.pos.w);
        centroid = L.pos.xyz;
        float3 d = centroid - P;
        float md = length(d);
        ptc = md > 0.0f ? d / md : float3(0.0f, 0.0f, 1.0f);
        dist = float2(md);
        if (type == 3) {
            cos_u = 1.0f;
            for (uint i = 0; i < 4u; i++) {
                float3 corner = centroid + (float(i & 1u) - 0.5f) * L.u.xyz + (float((i >> 1) & 1u) - 0.5f) * L.v.xyz;
                float3 dv = corner - P;
                float lv = length(dv);
                float3 pc = lv > 0.0f ? dv / lv : ptc;
                cos_u = min(cos_u, dot(ptc, pc));
                dist.x = max(dist.x, lv);
            }
            bool front = dot(axis, ptc) < 0.0f;
            bool above = dot(N, centroid - P) + abs(dot(N, L.u.xyz)) + abs(dot(N, L.v.xyz)) > 0.0f;
            vis = front && above;
        } else {
            float r = L.dir.w;
            if (L.spot.w > 0.5f || r <= 0.0f) {
                float hyp = sqrt(r * r + md * md);
                cos_u = hyp > 0.0f ? md / hyp : 1.0f;
                dist.x = hyp;
            } else if (md > r) {
                cos_u = sqrt(max(0.0f, 1.0f - r * r / (md * md)));
                dist.x = md / max(cos_u, 1e-6f);
            } else {
                cos_u = -1.0f;
                dist = float2(r / M_SQRT2_F);
            }
            if (type != 2) {
                axis = md > 0.0f ? -ptc : float3(0.0f, 0.0f, 1.0f);
            } else {
                // スポットのぼかしの分だけ強さを下げる（Cycles と同じ）
                float cmo = cos(max(0.0f, acos(clamp(dot(axis, -ptc), -1.0f, 1.0f)) - acos(clamp(cos_u, -1.0f, 1.0f))));
                float sm = L.spot.y, ce = E.trig.z;
                energy *= sm > 0.0f ? smoothstep(0.0f, 1.0f, (cmo - ce) / sm) : (cmo > ce ? 1.0f : 0.0f);
            }
            vis = true;
        }
    }
    if (!(vis || trans)) return;
    lt_importance(N, trans, ptc, cos_u, axis, E.trig, dist.x, dist.y, energy, mx, mn);
}

inline void lt_child_imp(constant Scene& S, uint ni, float3 P, float3 N, bool trans, uint recv, thread float& mx, thread float& mn) {
    device const GLtNode& nd = S.lt_nodes[ni];
    if (nd.info.w != 0u && nd.info.y == 1u) lt_emit_imp(S, nd.info.x, P, N, trans, recv, mx, mn);
    else lt_node_imp(S, ni, P, N, trans, recv, mx, mn);
}

// 節 ni の左の子を選ぶ確率（上限と下限で求めた確率の平均）。どちらも 0 なら false
inline bool lt_left_prob(constant Scene& S, uint ni, float3 P, float3 N, bool trans, uint recv, thread float& pl) {
    device const GLtNode& nd = S.lt_nodes[ni];
    float lmx, lmn, rmx, rmn;
    lt_child_imp(S, nd.info.x, P, N, trans, recv, lmx, lmn);
    lt_child_imp(S, nd.info.y, P, N, trans, recv, rmx, rmn);
    float tmx = lmx + rmx;
    if (!(tmx > 0.0f)) return false;
    float tmn = lmn + rmn;
    float pmx = lmx / tmx;
    float pmn = tmn > 0.0f ? lmn / tmn : 0.5f * (float(lmx > 0.0f) + float(rmx == 0.0f));
    pl = 0.5f * (pmx + pmn);
    return true;
}

// 葉 ni の中で光源 target（-1 なら u で選ぶ）を選ぶ確率。選んだ光源を返す（無ければ -1）
inline int lt_leaf_pick(constant Scene& S, uint ni, float3 P, float3 N, bool trans, uint recv, int target, float u, thread float& p) {
    device const GLtNode& nd = S.lt_nodes[ni];
    uint first = nd.info.x, n = min(nd.info.y, 8u);
    float mx[8], mn[8];
    float tmx = 0.0f, tmn = 0.0f;
    uint nhas = 0;
    for (uint i = 0; i < n; i++) {
        lt_emit_imp(S, first + i, P, N, trans, recv, mx[i], mn[i]);
        tmx += mx[i];
        tmn += mn[i];
        nhas += mx[i] > 0.0f ? 1u : 0u;
    }
    p = 0.0f;
    if (!(tmx > 0.0f)) return -1;
    int pick = -1;
    float acc = 0.0f;
    for (uint i = 0; i < n; i++) {
        float pi = 0.5f * (mx[i] / tmx + (tmn > 0.0f ? mn[i] / tmn : (mx[i] > 0.0f ? 1.0f / float(nhas) : 0.0f)));
        if (target >= 0) {
            if (first + i == uint(target)) { p = pi; return target; }
        } else if (pi > 0.0f) {
            pick = int(first + i);
            p = pi;
            acc += pi;
            if (u < acc) return pick;
        }
    }
    return target >= 0 ? -1 : pick;
}

// 木から光源を 1 つ選ぶ。pdf は選ぶ確率
inline int lt_sample(constant Scene& S, float3 P, float3 N, bool trans, uint recv, float u, thread float& pdf) {
    trans = trans || all(N == 0.0f);
    uint ni = 0;
    pdf = 1.0f;
    for (uint guard = 0; guard < 64u; guard++) {
        device const GLtNode& nd = S.lt_nodes[ni];
        if (nd.info.w != 0u) {
            float pe;
            int e = lt_leaf_pick(S, ni, P, N, trans, recv, -1, u, pe);
            pdf *= pe;
            return pdf > 0.0f ? e : -1;
        }
        float pl;
        if (!lt_left_prob(S, ni, P, N, trans, recv, pl)) return -1;
        if (u < pl) {
            ni = nd.info.x;
            u = u / pl;
            pdf *= pl;
        } else {
            ni = nd.info.y;
            u = (u - pl) / (1.0f - pl);
            pdf *= 1.0f - pl;
        }
        u = clamp(u, 0.0f, 0.99999994f);
    }
    return -1;
}

// 光源 e が木から選ばれる確率（反射の光線が光源に当たったときの MIS 用）
__attribute__((noinline)) float lt_pdf(constant Scene& S, uint e, float3 P, float3 N, uint recv) {
    bool trans = all(N == 0.0f);
    uint child = S.lt_emit[e].info.z;
    float p;
    lt_leaf_pick(S, child, P, N, trans, recv, int(e), 0.0f, p);
    for (uint guard = 0; guard < 64u && p > 0.0f; guard++) {
        uint parent = S.lt_nodes[child].info.z;
        if (parent == 0xffffffffu) break;
        float pl;
        if (!lt_left_prob(S, parent, P, N, trans, recv, pl)) return 0.0f;
        p *= S.lt_nodes[parent].info.x == child ? pl : 1.0f - pl;
        child = parent;
    }
    return p;
}

// ---------------------------------------------------------------------------
// メインカーネル
// ---------------------------------------------------------------------------
inline float3 clamp_contrib(float3 c, float limit) {
    if (limit <= 0.0f) return c;
    float s = c.x + c.y + c.z;
    return s > limit ? c * (limit / s) : c;
}

// スペクトルのとき: Cycles と同じく「1 サンプルが足す RGB の和」で抑える（3 つの波長の値の和では比べない）
inline float3 clamp_wl(float3 c, float limit, bool on, Wl w) {
    if (!on) return clamp_contrib(c, limit);
    if (limit <= 0.0f) return c;
    float s = abs(dot(c, w.ws));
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

// 発光三角形の選び方（Cycles の triangle_light_sample / triangle_light_pdf と同じ）:
// 一番長い辺の 2 乗が「平面までの距離」の 2 乗より大きければ立体角で一様に（Arvo の球面三角形）、
// そうでなければ面積で一様に選ぶ。平面までの距離は Cycles と同じく正規化していない法線で割った値
// （= 距離 / (2·面積)）なので、ほとんどの三角形は立体角で選ぶ
inline bool tri_use_solid_angle(float3 q0, float3 q1, float3 q2, float3 x) {
    float3 e0 = q1 - q0, e1 = q2 - q0, e2 = q2 - q1;
    float le2 = max(dot(e0, e0), max(dot(e1, e1), dot(e2, e2)));
    float3 N = cross(e0, e1);
    float nn = dot(N, N);
    if (!(nn > 0.0f)) return false;
    float dtp = dot(N, q0 - x) / nn;
    return le2 > dtp * dtp;
}
inline float3 safe_normalize3(float3 v) { float l = length(v); return l > 0.0f ? v / l : float3(0.0f); }
inline float tri_solid_angle(float3 q0, float3 q1, float3 q2, float3 x) {
    float3 A = safe_normalize3(q0 - x), B = safe_normalize3(q1 - x), C = safe_normalize3(q2 - x);
    return 2.0f * atan2(abs(dot(A, cross(B, C))), 1.0f + dot(B, C) + dot(A, C) + dot(A, B));
}
// x から wi の向きに距離 t で三角形の上の点に当たったときの、立体角の pdf（選ぶ確率は含まない）
inline float tri_light_pdf(float3 q0, float3 q1, float3 q2, float3 x, float3 wi, float t) {
    if (tri_use_solid_angle(q0, q1, q2, x)) {
        float sa = tri_solid_angle(q0, q1, q2, x);
        return sa > 0.0f ? 1.0f / sa : 0.0f;
    }
    float3 N = cross(q1 - q0, q2 - q0);
    float ln = length(N);
    float cl = ln > 0.0f ? abs(dot(N, wi)) / ln : 0.0f;
    return cl > 0.0f ? t * t / (cl * 0.5f * ln) : 0.0f;
}

// 三角形 q0 q1 q2 の上の点を x から選ぶ（近くて大きいなら Arvo の立体角、そうでなければ面積で一様に）。
// N = 正規化していない法線、ln = その長さ。bu・bv は q1・q2 の重み、pdf は立体角の pdf
inline bool tri_sample_point(float3 q0, float3 q1, float3 q2, float3 N, float ln, float area, float3 x, float2 ub,
                             thread float& bu, thread float& bv, thread float3& wi, thread float& dist, thread float& pdf) {
    if (tri_use_solid_angle(q0, q1, q2, x)) {
        // Arvo, "Stratified Sampling of Spherical Triangles"（Cycles と同じ手順）
        float3 A = safe_normalize3(q0 - x), B = safe_normalize3(q1 - x), C = safe_normalize3(q2 - x);
        float cos_a = dot(B, C), cos_b = dot(A, C), cos_c = dot(A, B);
        float sa = 2.0f * atan2(abs(dot(A, cross(B, C))), 1.0f + cos_a + cos_b + cos_c);
        if (!(sa > 0.0f)) return false;
        float cos_alpha = dot(safe_normalize3(cross(A, B)), safe_normalize3(cross(A, C)));
        float sin_alpha = sqrt(max(1.0f - cos_alpha * cos_alpha, 0.0f));
        float alpha = acos(clamp(cos_alpha, -1.0f, 1.0f));
        float A_hat = ub.x * sa;
        float sin_phi = sin(A_hat - alpha), cos_phi = cos(A_hat - alpha);
        float u = cos_phi - cos_alpha;
        float v = sin_phi + sin_alpha * cos_c;
        float num = (v * cos_phi - u * sin_phi) * cos_alpha - v;
        float den = (v * sin_phi + u * cos_phi) * sin_alpha;
        float q = den == 0.0f ? 1.0f : num / den;
        float3 Uv = safe_normalize3(C - cos_b * A);
        float3 C_ = safe_normalize3(q * A + sqrt(max(1.0f - q * q, 0.0f)) * Uv);
        float z = 1.0f - ub.y * (1.0f - dot(C_, B));
        float3 D = z * B + sqrt(max(1.0f - z * z, 0.0f)) * safe_normalize3(C_ - dot(C_, B) * B);
        // 平面の三角形との交点（Möller–Trumbore）
        float3 e1 = q1 - q0, e2 = q2 - q0;
        float3 pv = cross(D, e2);
        float det = dot(e1, pv);
        if (det == 0.0f) return false;
        float inv = 1.0f / det;
        float3 tv = x - q0;
        bu = dot(tv, pv) * inv;
        float3 qv = cross(tv, e1);
        bv = dot(D, qv) * inv;
        float tt = dot(e2, qv) * inv;
        if (!(tt > 0.0f) || !isfinite(tt)) return false;
        bu = clamp(bu, 0.0f, 1.0f);
        bv = clamp(bv, 0.0f, 1.0f - bu);
        wi = D;
        dist = tt;
        pdf = 1.0f / sa;
    } else {
        float su = sqrt(ub.x);
        bu = ub.y * su;
        bv = su - bu;
        float3 y = q0 * (1.0f - bu - bv) + q1 * bu + q2 * bv;
        float3 d = y - x;
        float d2 = dot(d, d);
        if (!(d2 > 0.0f)) return false;
        dist = sqrt(d2);
        wi = d / dist;
        float cl = abs(dot(N, wi)) / ln;
        if (!(cl > 1e-6f)) return false;
        pdf = d2 / (cl * area);
    }
    return true;
}

// 発光三角形 k（emit_list の番号）の上の点を選ぶ
struct TriSample {
    float3 wi;
    float  dist;
    float  pdf;     // 立体角の pdf（三角形を選ぶ確率は含まない）
    float  area;    // 三角形の面積（ワールド）
    uint   inst, tri;
    float2 b;       // 重心座標（make_hit の形）
    float2 uvl;
    TM_FIELD
};
template <bool Inst>
inline bool emit_tri_point(constant Scene& S, uint k, float3 x, float2 ub, thread TriSample& ts TM_PARAM) {
    TM_SET(ts.tm, tm);
    uint2 et = S.emit_list[k];
    uint t = et.y;
    INST_REF(EI, S, et.x, tm);
    device const GMesh& EM = S.meshes[EI.info.x];
    float3 q0 = xf_point<Inst>(EI, VPOS(EM, 3 * t, tm));
    float3 q1 = xf_point<Inst>(EI, VPOS(EM, 3 * t + 1, tm));
    float3 q2 = xf_point<Inst>(EI, VPOS(EM, 3 * t + 2, tm));
    float3 N = cross(q1 - q0, q2 - q0);
    float ln = length(N);
    ts.area = 0.5f * ln;
    ts.inst = et.x;
    ts.tri = t;
    if (!(ln > 0.0f)) return false;
    // Emission Sampling が片面だけなら、x がサンプルしない面の側にあるときは光源として選ばない（Cycles と同じ。
    // その面に BSDF の光線で当たったときは MIS をかけずに数える）
    uint sides = (uint(S.mats[tri_material(S, EI, EM, t)].tex1.w) >> 3) & 3u;
    if (sides != 3u) {
        float3 Nf = (Inst && (EI.info.w & 1u) != 0u) ? -N : N;   // 鏡像のインスタンスは向きを戻す
        if ((sides & (dot(Nf, q0 - x) > 0.0f ? 2u : 1u)) == 0u) return false;
    }
    float bu, bv;   // q1・q2 の重み
    if (!tri_sample_point(q0, q1, q2, N, ln, ts.area, x, ub, bu, bv, ts.wi, ts.dist, ts.pdf)) return false;
    float b0 = 1.0f - bu - bv;
    ts.uvl = EM.uv[3 * t] * b0 + EM.uv[3 * t + 1] * bu + EM.uv[3 * t + 2] * bv;
    ts.b = float2(bu, bv);
    TM_SET(ts.area, tri_area_ref<Inst>(S, ts.inst, t));   // この後は、選ぶ確率にだけ使う
    return ts.pdf > 0.0f && isfinite(ts.pdf);
}
// 障子越しの光（段階 31）: x から rd の向きに距離 t で、インスタンス inst・三角形 tri の重心座標 b の点に当たったとき、
// その点を「Translucent の面のセルの上の点」として選んだ立体角の pdf（セルを選ぶ確率込み。Translucent でなければ 0）
inline float tl_pdf_at(constant Scene& S, uint inst, uint tri, float2 b, float3 x, float3 rd, float t) {
    device const GInstance& I = S.insts[inst];
    if (I.emit.z == 0xffffffffu) return 0.0f;
    uint2 tt = S.tl_tri[I.emit.z + tri];
    if (tt.y == 0u) return 0.0f;
    // セルの番号（translucent_cells と同じ並び）: i は q1 の向き、j は q2 の向き
    int n = int(tt.y);
    float su = b.x * float(n), sv = b.y * float(n);
    int i = clamp(int(floor(su)), 0, n - 1), j = clamp(int(floor(sv)), 0, n - 1);
    if (i + j > n - 1) j = n - 1 - i;
    float fs = su - float(i), ft = sv - float(j);
    uint down = (fs + ft > 1.0f && i + j < n - 1) ? 1u : 0u;
    device const GTlCell& C = S.tl_cells[tt.x + uint(i * n + j) * 2u + down];
    return C.v2.w > 0.0f ? C.v2.w * tri_light_pdf(C.v0.xyz, C.v1.xyz, C.v2.xyz, x, rd, t) : 0.0f;
}

// 点 p の、三角形 q0 q1 q2 の中の重心座標（q1・q2 の重み）
inline float2 tri_bary(float3 q0, float3 q1, float3 q2, float3 p) {
    float3 e1 = q1 - q0, e2 = q2 - q0, d = p - q0;
    float a = dot(e1, e1), b = dot(e1, e2), c = dot(e2, e2), d1 = dot(d, e1), d2 = dot(d, e2);
    float den = a * c - b * b;
    if (!(den != 0.0f)) return float2(1.0f / 3.0f);
    float u = (c * d1 - b * d2) / den, v = (a * d2 - b * d1) / den;
    u = clamp(u, 0.0f, 1.0f);
    v = clamp(v, 0.0f, 1.0f - u);
    return float2(u, v);
}

template <bool Inst>
inline float3 emit_tri_le(constant Scene& S, constant Uniforms& U, thread const TriSample& ts, PathInfo pi) {
    INST_REF(EI, S, ts.inst, ts.tm);
    device const GMesh& EM = S.meshes[EI.info.x];
    uint emi = tri_material(S, EI, EM, ts.tri);
    if (FC_NODES && S.mats[emi].prog.y > 0u) {
        Hit eh = make_hit<Inst>(S, ts.inst, ts.tri, ts.b TM_ARG(ts.tm));
        NoTrace nt;
        return eval_surface<Inst>(S, U, eh, -ts.wi, pi, 0.5f, nt).emission;
    }
    return eval_material(S, emi, ts.uvl).emission;
}

// emit_tri_le を、スペクトルで描くときは 3 つの波長の値にしたもの
template <bool Inst>
inline float3 emit_tri_wl(constant Scene& S, constant Uniforms& U, thread const TriSample& ts, PathInfo pi, bool wl_on, Wl wl) {
    float3 e = emit_tri_le<Inst>(S, U, ts, pi);
    if (!wl_on) return e;
    if (!FC_PLANCK) return wl_c(true, wl, e);
    INST_REF(EI, S, ts.inst, ts.tm);
    return wl_emit(true, wl, S.mats[tri_material(S, EI, S.meshes[EI.info.x], ts.tri)].mix.zw, e);
}

// ライトグループのパス（段階 9）: 光源のグループごとに、その光源から届いた光を足す。
// グループ g（1 から）は buf[(g - 1)·npx + pix]。scale・limit は medium_inscatter の中の寄与に掛ける倍率と上限
struct LgOut {
    device float4* buf;
    uint npx, pix, n;
    float3 scale;
    float limit;
    void add(uint g, float3 c) const {
        if (FC_LG && g != 0u && g <= n && all(isfinite(c))) buf[(g - 1u) * npx + pix] += float4(c, 0.0f);
    }
    // medium_inscatter の中: 倍率と上限を掛けて足す
    void add_s(uint g, float3 c, bool wl_on, Wl wl) const {
        if (g != 0u && g <= n) add(g, wl_o(wl_on, wl, clamp_wl(scale * c, limit, wl_on, wl)));
    }
};

// すべての時刻の空の光を、時刻ごとの組に足す（段階 92）。c は空の色に掛ける値、返すのは全時刻の和
inline float3 day_add(constant Scene& S, constant Uniforms& U, thread const LgOut& lg, float3 d, float3 c, float limit, bool wl_on, Wl wl,
                      thread const Pol* pol = nullptr) {
    DayAt a = day_at(d);
    DayWl w = day_wl(wl_on, wl);
    float3 sum = 0.0f;
    for (uint k = 0; k < U.day.x; k++) {
        float3 v = c * day_env(S, U, wl_on, w, a, k);
        if (pol != nullptr && sky_pol_on(U)) v *= max(1.0f + sky_pol(S, k, S.night[k] - 1.5f * PI, d, *pol, wl_on, wl), 0.0f);
        v = clamp_wl(v, limit, wl_on, wl);
        lg.add(k + 1u, wl_o(wl_on, wl, v));
        sum += v;
    }
    return sum;
}
// medium_inscatter の中: 倍率と上限は組に足すときに掛ける
inline float3 day_add_s(constant Scene& S, constant Uniforms& U, thread const LgOut& lg, float3 d, float3 c, bool wl_on, Wl wl) {
    DayAt a = day_at(d);
    DayWl w = day_wl(wl_on, wl);
    float3 sum = 0.0f;
    for (uint k = 0; k < U.day.x; k++) {
        float3 v = c * day_env(S, U, wl_on, w, a, k);
        lg.add_s(k + 1u, v, wl_on, wl);
        sum += v;
    }
    return sum;
}

// ライトツリーで選んだ光源の上の点（光源サンプリング）
struct EmitPick {
    float3 wi;
    float  dist;    // 影の光線の長さ
    float3 Le;      // 放射輝度（デルタ光源は放射照度）。三角形の発光は見えたときに求める
    float  pdf;     // 立体角の pdf × 選ぶ確率（デルタ光源は選ぶ確率）
    bool   delta;
    bool   tri;
    uint2  sm;      // 影を落とさせるシャドウセット（シャドウリンク）
    uint2  tgt;     // 影の光線で無視する光源の三角形（インスタンス, 三角形。無ければ全ビット 1）
    uint   lg;      // ライトグループ（0 = なし）
    uint2  bb;      // 黒体の温度と倍率（GLight の ext.zw。段階 36）
    TriSample ts;
};
template <bool Inst>
inline bool lt_pick(constant Scene& S, float3 P, float3 N, bool trans, uint recv, float2 us, float2 ul, thread EmitPick& ep TM_PARAM) {
    float sel;
    int e = lt_sample(S, P, N, trans, recv, us.x, sel);
    if (e < 0) return false;
    device const GLtEmitter& E = S.lt_emit[e];
    if (E.info.x == 0u) {
        LightSample ls;
        if (!sample_light(S, S.lights[E.info.y], P, trans ? float3(0.0f) : N, ul, ls)) return false;
        ep.wi = ls.wi;
        ep.dist = ls.dist * 0.9999f;
        ep.Le = ls.Li;
        ep.delta = ls.pdf == 0.0f;
        ep.pdf = ep.delta ? sel : ls.pdf * sel;
        ep.tri = false;
        ep.sm = S.lights[E.info.y].link.zw;
        ep.tgt = uint2(0xffffffffu);
        ep.lg = S.lights[E.info.y].ext.y;
        ep.bb = ls.bb;
        return true;
    }
    if (!emit_tri_point<Inst>(S, E.info.y, P, ul, ep.ts TM_ARG(tm))) return false;
    ep.wi = ep.ts.wi;
    ep.dist = ep.ts.dist;
    ep.tgt = uint2(ep.ts.inst, ep.ts.tri);
    ep.pdf = sel * ep.ts.pdf;
    ep.delta = false;
    ep.tri = true;
    uint eo = obj_of(S, ep.ts.inst, ep.ts.tri);
    ep.sm = S.objects[eo].mask.zw;
    ep.lg = S.objects[eo].link.z;
    return ep.pdf > 0.0f && isfinite(ep.pdf);
}

// 光源の候補選び（段階 128。Talbot ほか 2005 の Resampled Importance Sampling を、1 巡のリザーバーで行う）:
// ライトツリーは質感を見ずに、位置・向き・明るさだけで 1 つ選ぶ。候補を n 個選び、影のほかをすべて掛けた明るさ w に
// 比例して 1 つ残すと、影の光線は 1 本のまま、届いても暗い光源に使う無駄が減る。残した候補の値に Σw / (w n) を掛ける。
// 候補ごとの MIS の重みは 1 つだけ選ぶときと同じなので、平均は変わらない。影の光線に要る分だけを持つ
struct LightPick {
    float3 c;        // 影のほかをすべて掛けた値
    packed_float3 wi;
    float  dist, w, sum, u;
    uint2  sm, tgt;
    uint   lg;
    void init(float r) { w = 0.0f; sum = 0.0f; u = r; }
    void add(thread const EmitPick& ep, float3 v, float k) {
        if (!(k > 0.0f) || !isfinite(k)) return;
        sum += k;
        float q = k / sum;
        if (u < q) {
            u = u / q;
            c = v; w = k; wi = ep.wi; dist = ep.dist; sm = ep.sm; tgt = ep.tgt; lg = ep.lg;
        } else {
            u = (u - q) / (1.0f - q);
        }
        u = clamp(u, 0.0f, 0.99999994f);
    }
    float3 value(uint n) const { return c * (sum / (w * float(n))); }
};
inline uint ris_n(constant Uniforms& U) { return FC_RIS ? U.lt.y >> 8 : 0u; }
// k 番目の候補の乱数。木を選ぶ数は n 等分した区間から 1 つずつ、光源の上の点は黄金比（2 次元）でずらす
inline float2 ris_us(float2 us, uint k, uint n) { return float2((us.x + float(k)) / float(n), 0.0f); }
inline float2 ris_ul(float2 ul, uint k) { return fract(ul + float(k) * float2(0.7548777f, 0.5698403f)); }

// ---------------------------------------------------------------------------
// 光柱（段階 74）: 地面の近くに水平にそろって浮かぶ、板の形の氷の結晶（ダイヤモンドダスト）の層。板の上下の面が鏡になり、
// 灯の光を返して、灯の上と下に光の柱が立つ。板の向きは、鉛直からの傾き θ がレイリー分布（標準偏差 σ）。
// 板 1 枚（面積 A）が、放射照度 E の光を向き ωo へ返す放射強度は A·R·D(h)·E / 4（h は入る向きと出る向きの半分の向き、
// D は板の法線の立体角あたりの分布、R は板の両面の反射率）。体積あたりでは β·R·D(h)/4（β = 板の面積 × 数）。
// 薄い層なので、層で光が弱まる分と、板の側面での屈折（ハロ）は入れない
// ---------------------------------------------------------------------------

// 板の両面の反射率（中で何回も反射した分も足す）。氷の屈折率 1.31
inline float kouchu_R(float c) {
    float F = fresnel_dielectric(clamp(c, 0.0f, 1.0f), 1.31f);
    return 2.0f * F / (1.0f + F);
}
// 板の法線の分布（立体角あたり。傾き θ がレイリー分布になるもの）。hz = 法線の z（上向きにそろえたもの）
inline float kouchu_D(float hz, float sig) {
    float th = acos(clamp(hz, -1.0f, 1.0f));
    float s = sqrt(max(1.0f - hz * hz, 0.0f));
    float r = th > 1e-4f ? th / s : 1.0f;
    return exp(-0.5f * th * th / (sig * sig)) * r / (2.0f * PI * sig * sig);
}
// 体積あたりの散乱 β·R·D(h)/4（uc は点からカメラへ、ul は点から光源への向き）
inline float kouchu_f(float3 uc, float3 ul, float4 k) {
    float3 h = uc + ul;
    float hl = length(h);
    if (hl < 1e-6f) return 0.0f;
    h /= hl;
    if (h.z < 0.0f) h = -h;
    return k.x * kouchu_R(abs(dot(uc, h))) * kouchu_D(h.z, k.y) * 0.25f;
}
// 光線 ro + t·rd の、層の中の区間（t0〜t1 と、距離の上限で切る）
// 結晶の濃さのむら（段階 75）: 点 p の濃さの倍率（平均 1）。横 S・縦 S / 3 の格子の角ごとに、割合 c で「結晶がある」を
// ハッシュで決め、なめらかに補間して c で割る（補間の重みの和は 1 なので、倍率の平均はちょうど 1）。格子が見えないように、
// 位置をパーリンノイズで格子の半分ほどずらす
inline float kouchu_mura(float3 p, float4 k2) {
    float c = k2.z;
    if (c >= 0.999f) return 1.0f;
    float S = k2.w;
    float3 q = p / float3(S, S, S / 3.0f);
    q += 0.5f * float3(perlin_3d(q.x * 0.7f + 11.3f, q.y * 0.7f, q.z * 0.7f), perlin_3d(q.x * 0.7f, q.y * 0.7f + 23.1f, q.z * 0.7f),
                       perlin_3d(q.x * 0.7f, q.y * 0.7f, q.z * 0.7f + 37.7f));
    int X, Y, Z;
    float fx = nd_floorfrac(q.x, X), fy = nd_floorfrac(q.y, Y), fz = nd_floorfrac(q.z, Z);
    float u = nd_fade(fx), v = nd_fade(fy), w = nd_fade(fz);
    float a[8];
    for (int i = 0; i < 8; i++) {
        uint h = hash_uint3(hu(X + (i & 1)), hu(Y + ((i >> 1) & 1)), hu(Z + ((i >> 2) & 1)) ^ 0x6b6f7563u);
        a[i] = float(h) * (1.0f / 4294967296.0f) < c ? 1.0f : 0.0f;
    }
    return tri_mix(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], u, v, w) / c;
}
inline float2 kouchu_span(constant Uniforms& U, float3 ro, float3 rd, float t0, float t1) {
    t1 = min(t1, U.kouchu2.y);
    float a, b;
    if (abs(rd.z) < 1e-7f) {
        if (ro.z < U.kouchu.z || ro.z > U.kouchu.w) return float2(0.0f);
        a = -INFINITY; b = INFINITY;
    } else {
        a = (U.kouchu.z - ro.z) / rd.z;
        b = (U.kouchu.w - ro.z) / rd.z;
        if (a > b) { float x = a; a = b; b = x; }
    }
    return float2(max(a, t0), min(b, t1));
}
// 光源の点 L の光が、光線の上のどこで返ってカメラへ来るか: 光線 o + t·d と、L から向き −m（m = 鏡に映した d）へ伸ばした
// 直線のいちばん近い所の t。返る所の幅（t の標準偏差）を sw に入れる
inline float kouchu_tc(float3 o, float3 d, float3 L, float sig, thread float& sw) {
    float3 m = float3(d.x, d.y, -d.z);
    float3 w0 = o - L;
    float b = dot(d, m), dd = dot(d, w0), e = dot(m, w0);
    float den = 1.0f - b * b;
    float t = den > 1e-6f ? (b * e - dd) / den : -dd;
    // 傾きの角度の 2 乗が t でどれだけ増えるか（t の前後で求める）
    float3 uc = -d;
    float r = max(length(L - (o + d * t)), 1e-3f);
    float dt = 0.02f * r;
    float a2[2];
    for (int i = 0; i < 2; i++) {
        float3 p = o + d * (t + (i == 0 ? 0.0f : dt));
        float3 h = normalize(uc + normalize(L - p));
        float th = acos(clamp(abs(h.z), -1.0f, 1.0f));
        a2[i] = th * th;
    }
    float k = max((a2[1] - a2[0]) / (dt * dt), 1e-12f);
    sw = sig / sqrt(k);
    return t;
}

// 板で返して道を続ける点（区間 ta〜tb の中の t）を選ぶ。光線の上の点から板の鏡に映る向き m = (d.x, d.y, −d.z) は光線の上で
// 変わらないので、鏡に映る地面の点は、光線を進むと方位の向きにまっすぐ動く。光源の下の照らされた地面（層の下の高さにあるとする。
// 半径は光源の高さ × 0.8 をめやすにする）が映る所の近くを、照らされた所の明るさのめやす（光度 / 高さ²）で選ぶ（30% は一様）。
// 選んだ t の確率密度を pdf に入れる
inline float kouchu_gw(GLight Lt, float3 ro, float3 rd, float4 k, thread float& tc, thread float& sw) {
    int ty = int(Lt.pos.w);
    if (ty != 0 && ty != 2 && ty != 3) return 0.0f;
    float hg = max(Lt.pos.z - k.z, 0.1f);
    float3 G = float3(Lt.pos.xy, k.z);
    float rp = 0.8f * hg;
    float2 nh = normalize(float2(-rd.y, rd.x) + 1e-9f);
    float miss = abs(dot((G - ro).xy, nh));
    float lat = rp + 2.0f * k.y * length((G - ro).xy);
    if (miss > 4.0f * lat) return 0.0f;
    float swk;
    tc = kouchu_tc(ro, rd, G, k.y, swk);
    float dh = max(length(rd.xy), 1e-3f);
    sw = sqrt(swk * swk + sqr(rp / (2.0f * dh)));
    float I = dot(Lt.strength.xyz, float3(0.2126f, 0.7152f, 0.0722f)) * (ty == 3 ? Lt.v.w : 1.0f);
    float w = I / (hg * hg) * exp(-0.5f * sqr(miss / lat));
    return isfinite(w) ? w : 0.0f;
}
inline float kouchu_ind_pdf(constant Scene& S, constant Uniforms& U, float3 ro, float3 rd, float ta, float tb, float t, float sum) {
    float len = tb - ta;
    if (!(sum > 0.0f)) return 1.0f / len;
    float g = 0.0f;
    for (uint i = 0; i < U.dims.w; i++) {
        float tc, sw;
        float w = kouchu_gw(S.lights[i], ro, rd, U.kouchu, tc, sw);
        if (w <= 0.0f) continue;
        tc = clamp(tc, ta, tb);
        sw = max(sw, 1e-3f);
        float gz = max(smoke_phi((tb - tc) / sw) - smoke_phi((ta - tc) / sw), 1e-12f);
        float x = (t - tc) / sw;
        g += w / sum * exp(-0.5f * x * x) / (2.5066283f * sw * gz);
    }
    return 0.3f / len + 0.7f * g;
}
inline float kouchu_ind_t(constant Scene& S, constant Uniforms& U, float3 ro, float3 rd, float ta, float tb, float3 u, thread float& pdf) {
    float len = tb - ta;
    float sum = 0.0f;
    for (uint i = 0; i < U.dims.w; i++) {
        float tc, sw;
        sum += kouchu_gw(S.lights[i], ro, rd, U.kouchu, tc, sw);
    }
    float t = ta + u.y * len;
    if (sum > 0.0f && u.x >= 0.3f) {
        float target = (u.x - 0.3f) / 0.7f * sum, acc = 0.0f;
        for (uint i = 0; i < U.dims.w; i++) {
            float tc, sw;
            float w = kouchu_gw(S.lights[i], ro, rd, U.kouchu, tc, sw);
            if (w <= 0.0f) continue;
            acc += w;
            if (acc >= target) {
                tc = clamp(tc, ta, tb);
                sw = max(sw, 1e-3f);
                float ga = smoke_phi((ta - tc) / sw), gb = smoke_phi((tb - tc) / sw);
                float v = clamp(ga + u.z * max(gb - ga, 1e-12f), 1e-7f, 1.0f - 1e-7f);
                t = clamp(tc + sw * 1.41421356f * smoke_erfinv(2.0f * v - 1.0f), ta, tb);
                break;
            }
        }
    }
    pdf = kouchu_ind_pdf(S, U, ro, rd, ta, tb, t, sum);
    return t;
}

// 光の点 y の、光線の上でいちばん近い所（tl、距離 dp）のまわりの見込み: そこでの kouchu_f × (区間 ta〜tb での 1 / r² の積分)
inline float kouchu_near(float3 y, float3 ro, float3 rd, float ta, float tb, float4 k, thread float3& wl) {
    float tl = clamp(dot(y - ro, rd), ta, tb);
    float3 dl = y - (ro + rd * tl);
    float r2 = max(dot(dl, dl), 1e-6f);
    wl = dl * rsqrt(r2);
    float dp = max(length(y - (ro + rd * dot(y - ro, rd))), 1e-3f);
    float tl0 = dot(y - ro, rd);
    float ang = atan((tb - tl0) / dp) - atan((ta - tl0) / dp);
    return kouchu_f(-rd, wl, k) * ang / dp;
}
// 光源 Lt の光が板で返ってこの光線に入る見込み（光線の上で返る所の値 × 幅）。返る所 tc と幅 sw も返す。
// 光柱は、カメラと光源を通る鉛直な面の近く（傾きの 2 倍 × 距離 の幅）にしか立たないので、光線の方位がそこから 6 倍より外れていれば 0
inline float kouchu_dw(GLight Lt, float3 ro, float3 rd, float ta, float tb, float4 k, thread float& tc, thread float& sw) {
    int ty = int(Lt.pos.w);
    if (ty != 0 && ty != 2 && ty != 3) return 0.0f;
    float2 rh = rd.xy;
    float rl = length(rh);
    if (rl > 1e-3f) {
        float2 lh = (Lt.pos.xyz - ro).xy;
        float miss = abs(rh.x * lh.y - rh.y * lh.x) / rl;
        if (miss > 6.0f * 2.0f * k.y * length(lh) + 1.0f) return 0.0f;
    }
    tc = clamp(kouchu_tc(ro, rd, Lt.pos.xyz, k.y, sw), ta, tb);
    float3 p = ro + rd * tc;
    float3 dl = Lt.pos.xyz - p;
    float r2 = max(dot(dl, dl), 1e-4f);
    float I = dot(Lt.strength.xyz, float3(0.2126f, 0.7152f, 0.0722f)) * (ty == 3 ? Lt.v.w : 1.0f);
    if (ty == 2) I *= spot_atten(Lt, -dl);
    float w = kouchu_f(-rd, dl * rsqrt(r2), k) * I / r2 * 2.5066283f * min(sw, tb - ta);
    float3 wn;
    float wnr = kouchu_near(Lt.pos.xyz, ro, rd, ta, tb, k, wn) * I;
    if (ty == 2) wnr *= spot_atten(Lt, -wn);
    w += wnr;
    return isfinite(w) ? w : 0.0f;
}

// 光源から板で返ってカメラの光線に入る光（光源を 1 つ、光柱が通る見込みの大きさで選ぶ）。区間 ta〜tb
// 光柱の発光面の側: 発光三角形 k の上の点（重心座標 ub、面積で一様）と、その三角形のワールドの頂点
struct KqTri {
    float3 y, n;   // 点と、単位法線
    float area;
    uint inst, tri;
    float2 b, uvl;
};
template <bool Inst>
inline KqTri kouchu_tri(constant Scene& S, uint k, float2 ub TM_PARAM) {
    uint2 et = S.emit_list[k];
    uint t = et.y;
    INST_REF(EI, S, et.x, tm);
    device const GMesh& EM = S.meshes[EI.info.x];
    float3 q0 = xf_point<Inst>(EI, VPOS(EM, 3 * t, tm));
    float3 q1 = xf_point<Inst>(EI, VPOS(EM, 3 * t + 1, tm));
    float3 q2 = xf_point<Inst>(EI, VPOS(EM, 3 * t + 2, tm));
    float3 N = cross(q1 - q0, q2 - q0);
    float ln = length(N);
    KqTri r;
    r.area = 0.5f * ln;
    r.n = ln > 0.0f ? N / ln : float3(0.0f, 0.0f, 1.0f);
    float su = sqrt(ub.x);
    float bu = ub.y * su, bv = su - bu;
    r.y = q0 * (1.0f - bu - bv) + q1 * bu + q2 * bv;
    r.inst = et.x;
    r.tri = t;
    r.b = float2(bu, bv);
    r.uvl = EM.uv[3 * t] * (1.0f - bu - bv) + EM.uv[3 * t + 1] * bu + EM.uv[3 * t + 2] * bv;
    return r;
}
// 発光面の点 y の光が板で返ってこの光線に入る見込み（放射輝度を除いた幾何の分。光度の代わりに |cos| × 1 m²）
inline float kouchu_ew(float3 y, float3 n, float3 ro, float3 rd, float ta, float tb, float4 k, thread float& tc, thread float& sw) {
    float2 rh = rd.xy;
    float rl = length(rh);
    if (rl > 1e-3f) {
        float2 lh = (y - ro).xy;
        float miss = abs(rh.x * lh.y - rh.y * lh.x) / rl;
        if (miss > 6.0f * 2.0f * k.y * length(lh) + 1.0f) return 0.0f;
    }
    tc = clamp(kouchu_tc(ro, rd, y, k.y, sw), ta, tb);
    float3 dl = y - (ro + rd * tc);
    float r2 = max(dot(dl, dl), 1e-4f);
    float3 wl = dl * rsqrt(r2);
    float w = kouchu_f(-rd, wl, k) * abs(dot(n, wl)) / r2 * 2.5066283f * min(sw, tb - ta);
    float3 wn;
    float wnr = kouchu_near(y, ro, rd, ta, tb, k, wn);
    w += wnr * abs(dot(n, wn));
    return isfinite(w) ? max(w, 1e-30f) : 1e-30f;
}
// 距離を選ぶ: 60% は返る所 tc（幅 sw）を中心にしたガウス、30% は光の点 y からの距離² の逆数に比べて（equiangular。
// 光のすぐそばの結晶は距離² の逆数で明るく、返る所から外れていても効く）、10% は区間の中で一様。pdf を返す
inline float kouchu_pick_t(float tc, float sw, float3 y, float3 ro, float3 rd, float ta, float tb, float2 u, thread float& t) {
    float len = tb - ta;
    sw = max(sw, 1e-4f);
    float ga = smoke_phi((ta - tc) / sw), gb = smoke_phi((tb - tc) / sw);
    float gz = max(gb - ga, 1e-12f);
    float tl = dot(y - ro, rd);
    float dp = max(length(y - (ro + rd * tl)), 1e-3f);
    float ea = atan((ta - tl) / dp), eb = atan((tb - tl) / dp);
    float ez = max(eb - ea, 1e-9f);
    if (u.x < 0.6f) {
        float v = clamp(ga + u.y * gz, 1e-7f, 1.0f - 1e-7f);
        t = clamp(tc + sw * 1.41421356f * smoke_erfinv(2.0f * v - 1.0f), ta, tb);
    } else if (u.x < 0.9f) {
        t = clamp(tl + dp * tan(ea + u.y * ez), ta, tb);
    } else {
        t = ta + u.y * len;
    }
    float x = (t - tc) / sw;
    return 0.6f * exp(-0.5f * x * x) / (2.5066283f * sw * gz) + 0.3f * dp / (ez * (dp * dp + sqr(t - tl))) + 0.1f / len;
}
// 発光面（灯の頭・窓・看板）から板で返ってカメラの光線に入る光。発光三角形を光の強さ × 面積で 8 つ選び、
// その中から見込み（kouchu_ew）で 1 つを選び直す（resampled importance sampling）
constant uint KQ_M = 8u;
template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 kouchu_emit(constant Scene& S, constant Uniforms& U, Accel accel, float3 ro, float3 rd, float ta, float tb,
                                             thread Sampler& sp, thread const VolStack& vs, bool wl_on, Wl wl) {
    float4 k = U.kouchu;
    uint ne = U.misc.z;
    float wsum = 0.0f, wsel = 0.0f;
    uint ksel = 0u;
    float2 bsel = 0.0f;
    float tcs = 0.0f, sws = 1.0f;
    for (uint m = 0; m < KQ_M; m++) {
        float2 ut = sp.next();
        float2 ub = sp.next();
        uint kk = upper_bound(S.emit_cdf, ne, ut.x);
        KqTri c = kouchu_tri<Inst>(S, kk, ub TM_ARG(vs.tm));
        float tc, sw;
        float w = kouchu_ew(c.y, c.n, ro, rd, ta, tb, k, tc, sw);
        if (!(w > 0.0f)) continue;
        wsum += w;
        // 選び直し: ここまでの和に比べた確率で入れ替える（ut.y は CDF で使わない側）
        if (ut.y * wsum < w) { ksel = kk; bsel = ub; wsel = w; tcs = tc; sws = sw; }
    }
    if (!(wsum > 0.0f)) return 0.0f;
    KqTri c = kouchu_tri<Inst>(S, ksel, bsel TM_ARG(vs.tm));
    float t;
    float pt = kouchu_pick_t(tcs, sws, c.y, ro, rd, ta, tb, sp.next(), t);
    float3 p = ro + rd * t;
    float3 dl = c.y - p;
    float dist = length(dl);
    if (!(dist > 0.0f)) return 0.0f;
    float3 wi = dl / dist;
    float f = kouchu_f(-rd, wi, k) * kouchu_mura(p, U.kouchu2);
    if (!(f > 0.0f)) return 0.0f;
    uint eo = obj_of(S, c.inst, c.tri);
    float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), wi, dist * 0.9999f, vs, S.objects[eo].mask.zw, uint2(c.inst, c.tri));
    if (max3(vis) <= 0.0f) return 0.0f;
    TriSample ts;
    TM_SET(ts.tm, vs.tm);
    ts.wi = wi;
    ts.dist = dist;
    ts.pdf = 1.0f;
    ts.area = c.area;
    ts.inst = c.inst;
    ts.tri = c.tri;
    ts.b = c.b;
    ts.uvl = c.uvl;
    PathInfo pi = pi_fog(8u | 32u | 16u, 1u, 0u, 1u, 0u, 0u);
    float3 le = emit_tri_wl<Inst>(S, U, ts, pi, wl_on, wl);
    // 面の点を面積で選ぶ pdf（三角形を選ぶ確率 / 面積）= emit_pdf
    float pa = PA_REF(S, c);
    if (!(pa > 0.0f)) return 0.0f;
    float g = f * abs(dot(c.n, wi)) / (dist * dist);
    // RIS: 値 / (選び直しの目当て wsel) × (Σw / M)。目当ては pdf（pa）で割った幾何の見込み
    vis *= kouchu_tr(U, ro, rd, 0.0f, t);   // 結晶で弱まる光（段階 79）: カメラまで
    return g * le * vis * kuuki_tr(U, vs.ku, vs.kf, ro, rd, t, vs.seed + 1u) / (pt * pa) * (wsum / (wsel * float(KQ_M)));
}

template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 kouchu_direct(constant Scene& S, constant Uniforms& U, Accel accel, float3 ro, float3 rd, float ta, float tb,
                                               thread Sampler& sp, thread const VolStack& vs, bool wl_on, Wl wl) {
    uint nl = U.dims.w;
    float4 k = U.kouchu;
    // 1 巡で、見込み（kouchu_dw）に比べて光源を 1 つ選ぶ（重み付きのリザーバー）。見込みが 0 の光源もごく小さい重みで
    // 選ばれうるようにする（見込みは光柱の外では 0 だが、光は 0 でないことがある）
    float sum = 0.0f;
    uint pick = 0xffffffffu;
    float wp = 0.0f, tcp = 0.0f, swp = 1.0f;
    float2 u0 = sp.next();
    float ur = u0.x;
    for (uint i = 0; i < nl; i++) {
        GLight Lt = S.lights[i];
        int ty = int(Lt.pos.w);
        if (ty != 0 && ty != 2 && ty != 3) continue;
        float tc = 0.5f * (ta + tb), sw = tb - ta;
        float w = max(kouchu_dw(Lt, ro, rd, ta, tb, k, tc, sw), 1e-30f);
        sum += w;
        // 入れ替える確率 w / sum。ur をその中で引き伸ばして使い回す
        float pr = w / sum;
        if (ur < pr) {
            pick = i; wp = w; tcp = tc; swp = max(sw, 1e-4f);
            ur = ur / pr;
        } else {
            ur = (ur - pr) / (1.0f - pr);
        }
        ur = clamp(ur, 0.0f, 0.99999994f);
    }
    if (pick == 0xffffffffu) return 0.0f;
    float pl = wp / sum;
    GLight Lt = S.lights[pick];
    float t;
    float pt = kouchu_pick_t(tcp, swp, Lt.pos.xyz, ro, rd, ta, tb, sp.next(), t);
    float3 p = ro + rd * t;
    LightSample ls;
    if (!sample_light(S, Lt, p, float3(0.0f), sp.next(), ls)) return 0.0f;
    float f = kouchu_f(-rd, ls.wi, k) * kouchu_mura(p, U.kouchu2);
    if (!(f > 0.0f)) return 0.0f;
    float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), ls.wi, ls.dist * 0.9999f, vs, Lt.link.zw);
    if (max3(vis) <= 0.0f) return 0.0f;
    float3 li = wl_light(wl_on, wl, ls.bb, ls.Li);
    vis *= kouchu_tr(U, ro, rd, 0.0f, t);   // 結晶で弱まる光（段階 79）: カメラまで
    return f * li * vis * kuuki_tr(U, vs.ku, vs.kf, ro, rd, t, vs.seed + 1u) / ((ls.pdf > 0.0f ? ls.pdf : 1.0f) * pl * pt);
}

// ---------------------------------------------------------------------------
// 細氷のきらめき（段階 76）: カメラの近くでは、氷の結晶は画素ごとに数えられるほどしかなく、1 つずつが灯の光を鏡のように
// 返す光の点に見える（ダイヤモンドダスト）。向きのばらばらな結晶（数密度 n、1 つの面積 A）のうち、点 x で灯の光をカメラへ
// 返す向きのものは、法線が返す光の広がり Ω（回折 λ/d と灯の見かけの大きさ）の 1/4c の中にあるもので、割合は Ω/(8πc)
// （c は面への入射角の cos）。1 つが返す放射強度は J = E·A·c·R(c)/Ω なので、数 × 強さの平均は β·R(c)·E/(8π)
// （β = n·A。光柱の kouchu_f で板の向きの分布を一様 D = 1/(2π) にしたもの）になる。
// 世界に固定した升目ごとに、光りうる結晶の数をポアソン分布で決め（ハッシュなので、どのサンプルでも同じ所にある）、
// 位置と灯をハッシュで選び、間引きで本当の割合にする。カメラの光線が、結晶を中心とする半径 ρ（画素の半分の幅）の円盤を
// 通れば、放射輝度 J/(πρ²) の光を足す（円盤の上で積分すると、カメラに届く光はちょうど J/距離²）
// ---------------------------------------------------------------------------
constant float KIRA_CMIN = 0.1f;
constant float HALO_W = 0.26f;     // ハロのきらめき（段階 78）1 つが運ぶ、結晶に当たった光の割合（metal.rs の HALO_W と同じ）

// ---------------------------------------------------------------------------
// ハロ（段階 78）: 氷の結晶の中を通って曲がる光。表は halo.rs で、結晶の中で光線を追って作る
// ---------------------------------------------------------------------------
#define HALO_NT 720u
#define HALO_NP 251u
#define HALO_NA 720u
inline float halo_ice_n(float lam) { return 1.3015f + 2859.0f / (lam * lam); }
// 向きのばらばらな結晶で、光が曲がる角の cos が cd、波長 lam（nm）のときの、立体角あたりの割合（1/sr。結晶に当たった光 1 あたり）
inline float halo_r(constant Scene& S, float cd, float lam) {
    float th = clamp(acos(clamp(cd, -1.0f, 1.0f)) * (float(HALO_NT) / PI) - 0.5f, 0.0f, float(HALO_NT - 1u));
    uint b = min(uint(th), HALO_NT - 2u);
    float fb = th - float(b);
    float x = clamp((lam - 400.0f) * (7.0f / 300.0f), 0.0f, 7.0f);
    uint l = min(uint(x), 6u);
    float fl = x - float(l);
    device const float* t0 = S.halo_tab + l * HALO_NT + b;
    device const float* t1 = t0 + HALO_NT;
    return mix(mix(t0[0], t0[1], fb), mix(t1[0], t1[1], fb), fl);
}
// 水平な板の側面で、ブラベの屈折率 np のとき、方位が da（rad）ずれる割合（1/rad。左右の両方を合わせたもの）
inline float halo_p(constant Scene& S, float np, float da) {
    float x = clamp((np - 1.30f) * 250.0f, 0.0f, float(HALO_NP - 1u));
    uint r = min(uint(x), HALO_NP - 2u);
    float fr = x - float(r);
    float a = clamp(da * (float(HALO_NA) / PI) - 0.5f, 0.0f, float(HALO_NA - 1u));
    uint b = min(uint(a), HALO_NA - 2u);
    float fa = a - float(b);
    device const float* t0 = S.halo_tab + 8u * HALO_NT + r * HALO_NA + b;
    device const float* t1 = t0 + HALO_NA;
    return mix(mix(t0[0], t0[1], fa), mix(t1[0], t1[1], fa), fr);
}
   // 入射角の cos の下限（これより斜めは、数を増やさずに 1 つを明るくする。平均は同じ）
constant float KIRA_NEAR = 1.0f;   // カメラからこれより近い結晶は描かない（本当は大きくぼけるもの）

inline uint kira_next(thread uint& s) {
    s = s * 747796405u + 2891336453u;
    uint w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}
inline float kira_u(thread uint& s) { return float(kira_next(s) >> 8) * (1.0f / 16777216.0f); }

// 光源 Lt の、点 x から見た見かけの半径（rad）の 2 乗
inline float kira_src2(GLight Lt, float3 x) {
    int ty = int(Lt.pos.w);
    if (ty == 1) {
        float a = acos(clamp(1.0f - Lt.spot.w, -1.0f, 1.0f));
        return a * a;
    }
    float r = ty == 3 ? sqrt(Lt.v.w / PI) : Lt.dir.w;
    float3 d = Lt.pos.xyz - x;
    return r * r / max(dot(d, d), 1e-6f);
}

// 升目 c の中の、光りうる結晶を調べる。光線のいちばん近い所 tp が ti〜to にあるものだけを数える（隣の升目から拾うものを、
// 光線の区間ごとに 1 回だけ数えるため）
template <typename Accel, typename Isect, bool Inst>
inline float3 kira_cell(constant Scene& S, constant Uniforms& U, Accel accel, int3 c, float s, float lc, float e0, float3 ro, float3 rd,
                        float ti, float to, float2 rk, thread Sampler& sp, thread const VolStack& vs, bool wl_on, Wl wl) {
    uint nl = U.dims.w;
    float4 k4 = U.kouchu4;
    uint hs = hash_uint3(hu(c.x), hu(c.y), hu(c.z) ^ 0x6b697261u);
    // 升目の中の数（ポアソン分布を逆関数法で）
    float u = kira_u(hs);
    // 光りうる結晶のうち、返す光（きらめき）の候補の割合。残りはハロの候補（段階 78。段階 80 で、光の点で描く灯の分だけ）
    float kb = k4.w / (8.0f * KIRA_CMIN);
    float lr = kb / (kb + U.halo2.x * U.halo.z);
    float pk = e0, cdf = e0;
    int m = 0;
    if (lc < 40.0f) {
        // 数の上限は平均より十分に大きく（段階 78 でハロの候補が増え、升目あたりの平均が 20 を超えることがあるため）
        int mcap = int(lc + 10.0f * sqrt(lc)) + 24;
        while (u > cdf && m < mcap) { m++; pk *= lc / float(m); cdf += pk; }
    } else {
        // 平均がとても大きいときは（e^−λ が小さすぎて逆関数法が使えない）、正規分布で近づける
        float u2 = kira_u(hs);
        float z = sqrt(-2.0f * log(max(u, 1e-12f))) * cos(2.0f * PI * u2);
        m = max(int(floor(lc + sqrt(lc) * z + 0.5f)), 0);
    }
    float3 acc = 0.0f;
    float3 uc = -rd;
    for (int j = 0; j < m; j++) {
        // 乱数はいつも同じ順に引く（結晶ごとに決まった値にする）
        float3 q = (float3(c) + float3(kira_u(hs), kira_u(hs), kira_u(hs))) * s;
        float ul = kira_u(hs), ut = kira_u(hs);
        bool hal = U.halo2.x > 0.0f && kira_u(hs) >= lr;
        float3 v = q - ro;
        float tp = dot(v, rd);
        if (tp < ti || tp >= to) continue;
        float rho = rk.x + rk.y * tp;
        if (dot(v, v) - tp * tp > rho * rho) continue;
        // 灯を選ぶ（確率 pi）。ハロの候補は、光の点で描く灯の 64 の表から選ぶ（段階 80）
        uint slot = min(uint(ul * 256.0f), 255u);
        uint e = U.kira_tab[slot >> 2u][slot & 3u];
        uint li = (e >> 16u) > 0u ? (e & 0xffffu) : min(uint(ul * float(nl)), nl - 1u);
        float pi = (e >> 16u) > 0u ? float(e >> 16u) * (1.0f / 256.0f) : 1.0f / float(nl);
        if (hal) {
            uint hslot = min(uint(ul * 64.0f), 63u);
            uint he = U.halo_lt[hslot >> 2u][hslot & 3u];
            li = he & 0xffffu;
            pi = float(he >> 16u) * (1.0f / 64.0f);
        }
        GLight Lt = S.lights[li];
        int ty = int(Lt.pos.w);
        if (ty < 0 || ty > 3) continue;
        LightSample ls;
        if (!sample_light(S, Lt, q, float3(0.0f), sp.next(), ls)) continue;
        if (hal) {
            // ハロのきらめき（段階 78）: 結晶の中を通って曲がる光。この向き（曲がる角 θ）へ曲げて光る結晶は、本当は数で
            // n·π·a2·P(θ)/W（P は halo_r、W は 1 つが運ぶ光の割合）。選んだ数 n·π·B_h·pi·Pmax/W に比べて、波長ごとに間引く
            // （波長で P が違うので、ハロの縁の近くの結晶は色の付いた光の点になる）。1 つの放射強度は E·A'·W/Ω（A' は平均の影の面積）
            float a2 = min(k4.z + kira_src2(Lt, q), U.kouchu3.y);
            float cd = dot(ls.wi, rd);
            float3 lam = kuuki_lam(wl_on, wl.lam);
            float3 pr = float3(halo_r(S, cd, lam.x), halo_r(S, cd, lam.y), halo_r(S, cd, lam.z));
            float3 keep = select(float3(0.0f), float3(1.0f), ut * U.halo2.x * pi * U.halo.w < a2 * pr);
            if (max3(keep) <= 0.0f) continue;
            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(q), ls.wi, ls.dist * 0.9999f, vs, Lt.link.zw);
            if (max3(vis) <= 0.0f) continue;
            float3 lrad = wl_light(wl_on, wl, ls.bb, ls.Li);
            float J = k4.y * 1.655f * HALO_W / (PI * a2);
            vis *= kouchu_tr(U, ro, rd, 0.0f, tp);   // 結晶で弱まる光（段階 79）: カメラまで
            acc += lrad * vis * keep * kuuki_tr(U, vs.ku, vs.kf, ro, rd, tp, vs.seed + 1u) * (J / ((ls.pdf > 0.0f ? ls.pdf : 1.0f) * PI * rho * rho));
            continue;
        }
        float3 h = uc + ls.wi;
        float hl = length(h);
        if (hl < 1e-6f) continue;
        float cc = dot(uc, h) / hl;
        if (cc <= 0.0f) continue;
        float a2 = min(k4.z + kira_src2(Lt, q), U.kouchu3.y);
        // 間引き: この灯・この向きで本当に光る数 n·a2/(8·max(c, cmin)) と、選んだ数 n·B·pi/(8·cmin) の比
        if (ut * k4.w * pi * max(cc, KIRA_CMIN) > a2 * KIRA_CMIN) continue;
        float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(q), ls.wi, ls.dist * 0.9999f, vs, Lt.link.zw);
        if (max3(vis) <= 0.0f) continue;
        float3 lrad = wl_light(wl_on, wl, ls.bb, ls.Li);
        // J/(πρ²)。J = E·A·max(c, cmin)·R/Ω（Ω = π·a2。c が cmin より斜めのときは、数を cmin で止めた分だけ明るくする）
        float J = k4.y * max(cc, KIRA_CMIN) * kouchu_R(cc) / (PI * a2);
        vis *= kouchu_tr(U, ro, rd, 0.0f, tp);   // 結晶で弱まる光（段階 79）: カメラまで
        acc += lrad * vis * kuuki_tr(U, vs.ku, vs.kf, ro, rd, tp, vs.seed + 1u) * (J / ((ls.pdf > 0.0f ? ls.pdf : 1.0f) * PI * rho * rho));
    }
    return acc;
}

// カメラの光線 ro + t·rd（ta〜tb）が通るきらめきの光。rk: 円盤の半径 ρ = rk.x + rk.y·t
// （U.kouchu3: x β（1/m）, y 返す光の広がりの半径² の上限（rad²）, z 数える距離の上限（m）, w 升目の大きさ（m）。
//   U.kouchu4: x 数密度 n（1/m³）, y 1 つの面積 A（m²）, z 回折の広がりの半径²（rad²）, w 数の上限の重みの和 B（metal.rs の kira_table））
template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 kira_glint(constant Scene& S, constant Uniforms& U, Accel accel, float3 ro, float3 rd, float ta, float tb,
                                            float2 rk, thread Sampler& sp, thread const VolStack& vs, bool wl_on, Wl wl) {
    uint nl = U.dims.w;
    float4 k3 = U.kouchu3, k4 = U.kouchu4;
    float t0 = max(ta, KIRA_NEAR), t1 = min(tb, k3.z);
    if (nl == 0u || !(t1 > t0)) return 0.0f;
    // 升目は円盤の半径の 2 倍より大きくする（円盤にかかる結晶が、光線の通る升目かその隣にあるように）
    float s = max(k3.w, 2.0f * (rk.x + rk.y * k3.z));
    // 升目 1 つの、光りうる結晶の数の平均の上限（灯ごとに、いちばん広い Ω・いちばん斜めの c としたもの。間引いて本当の数にする）
    // （光の点で描く灯のないときは段階 79 までと同じ式。そのとき U.halo.z は使わない場面では 0）
    float lc = U.halo2.x > 0.0f ? k4.x * (k4.w * (1.0f / (8.0f * KIRA_CMIN)) + U.halo2.x * U.halo.z) * s * s * s
                                : k4.x * k4.w * (1.0f / (8.0f * KIRA_CMIN) + U.halo.z) * s * s * s;
    float e0 = exp(-lc);
    // 光線が通る升目を順にたどる（3D DDA）
    int3 c = int3(floor((ro + rd * t0) / s));
    int3 stp = int3(rd.x > 0.0f ? 1 : -1, rd.y > 0.0f ? 1 : -1, rd.z > 0.0f ? 1 : -1);
    bool3 flat = abs(rd) < 1e-12f;
    float3 tdel = select(s / abs(rd), float3(INFINITY), flat);
    float3 nb = (float3(c) + select(float3(0.0f), float3(1.0f), stp > 0)) * s;
    float3 tmx = select((nb - ro) / rd, float3(INFINITY), flat);
    float3 acc = 0.0f;
    float ti = t0;
    for (int it = 0; it < 4096 && ti < t1; it++) {
        float to = min(min(tmx.x, min(tmx.y, tmx.z)), t1);
        // この区間で、光線が升目の面に円盤の半径より近づく向きには、隣の升目も調べる
        float3 fa = (ro + rd * ti) / s - float3(c), fb = (ro + rd * to) / s - float3(c);
        float rr = (rk.x + rk.y * to) / s;
        int3 lo = select(int3(0), int3(-1), min(fa, fb) < rr);
        int3 hi = select(int3(0), int3(1), max(fa, fb) > 1.0f - rr);
        for (int dz = lo.z; dz <= hi.z; dz++)
            for (int dy = lo.y; dy <= hi.y; dy++)
                for (int dx = lo.x; dx <= hi.x; dx++)
                    acc += kira_cell<Accel, Isect, Inst>(S, U, accel, c + int3(dx, dy, dz), s, lc, e0, ro, rd, ti, to, rk, sp, vs, wl_on, wl);
        ti = to;
        if (tmx.x <= tmx.y && tmx.x <= tmx.z) { c.x += stp.x; tmx.x += tdel.x; }
        else if (tmx.y <= tmx.z) { c.y += stp.y; tmx.y += tdel.y; }
        else { c.z += stp.z; tmx.z += tdel.z; }
    }
    return acc;
}

// 灯のなめらかなハロ（段階 80）: カメラの光線の区間 ta〜tb（結晶の層の中）で、灯の光が向きのばらばらな結晶の中を通って曲がり、
// 視線に入る分の平均 U.halo.x × halo_r(θ, λ) × E。光の点（kira_cell）で描く灯（U.halo_g）は、きらめく距離より遠い所だけを数え、
// ほかの灯は 1 m より先のすべてを数える（光の点はほとんど見えないほど暗いので、平均で足しても見た目は変わらない）。
// 1 m より近い所は、光の点と同じく数えない。
// 1 巡で、灯の放射強度 × 光線の区間の見込み（∫ dt / 距離²）に比べて灯を 1 つ選び、その灯に向けた等角の分布で t を選ぶ
template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 halo_lamp(constant Scene& S, constant Uniforms& U, Accel accel, float3 ro, float3 rd, float ta, float tb,
                                           thread Sampler& sp, thread const VolStack& vs, bool wl_on, Wl wl) {
    uint nl = U.dims.w;
    float tk = max(ta, KIRA_NEAR);
    float tg = max(tk, U.kouchu3.z);
    float sum = 0.0f, wp = 0.0f;
    uint pick = 0xffffffffu;
    float pa = 0.0f, pb = 0.0f;
    float ur = sp.next().x;
    for (uint i = 0; i < nl; i++) {
        GLight Lt = S.lights[i];
        int ty = int(Lt.pos.w);
        if (ty != 0 && ty != 2 && ty != 3) continue;
        bool g = false;
        for (uint k = 0; k < 8u; k++) g = g || U.halo_g[k >> 2u][k & 3u] == i;
        float a = g ? tg : tk;
        if (!(tb > a)) continue;
        float I = max3(Lt.strength.xyz) * (ty == 3 ? Lt.v.w : (Lt.dir.w > 0.0f ? PI * Lt.dir.w * Lt.dir.w : 1.0f));
        float tl = dot(Lt.pos.xyz - ro, rd);
        float dp = max(length(Lt.pos.xyz - (ro + rd * tl)), 1e-3f);
        float w = I * (atan((tb - tl) / dp) - atan((a - tl) / dp)) / dp;
        if (!(w > 0.0f)) continue;
        sum += w;
        float pr = w / sum;
        if (ur < pr) {
            pick = i; wp = w; pa = a; pb = tb;
            ur = ur / pr;
        } else {
            ur = (ur - pr) / (1.0f - pr);
        }
        ur = clamp(ur, 0.0f, 0.99999994f);
    }
    if (pick == 0xffffffffu) return 0.0f;
    float pl = wp / sum;
    GLight Lt = S.lights[pick];
    // 灯に向けた等角の分布で t を選ぶ
    float tl = dot(Lt.pos.xyz - ro, rd);
    float dp = max(length(Lt.pos.xyz - (ro + rd * tl)), 1e-3f);
    float ea = atan((pa - tl) / dp), eb = atan((pb - tl) / dp);
    float ez = max(eb - ea, 1e-9f);
    float t = clamp(tl + dp * tan(ea + sp.next().x * ez), pa, pb);
    float pt = dp / (ez * (dp * dp + sqr(t - tl)));
    float3 p = ro + rd * t;
    LightSample ls;
    if (!sample_light(S, Lt, p, float3(0.0f), sp.next(), ls)) return 0.0f;
    float cd = dot(ls.wi, rd);
    float3 lam = kuuki_lam(wl_on, wl.lam);
    float3 f = U.halo.x * float3(halo_r(S, cd, lam.x), halo_r(S, cd, lam.y), halo_r(S, cd, lam.z));
    if (max3(f) <= 0.0f) return 0.0f;
    float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), ls.wi, ls.dist * 0.9999f, vs, Lt.link.zw);
    if (max3(vis) <= 0.0f) return 0.0f;
    float3 li = wl_light(wl_on, wl, ls.bb, ls.Li);
    vis *= kouchu_tr(U, ro, rd, 0.0f, t);   // 結晶で弱まる光（段階 79）: カメラまで
    return f * li * vis * kuuki_tr(U, vs.ku, vs.kf, ro, rd, t, vs.seed + 1u) / ((ls.pdf > 0.0f ? ls.pdf : 1.0f) * pl * pt);
}

// ハロ（段階 78）: カメラの光線の区間 ta〜tb（結晶の層の中）で、空の円盤（月か太陽）の光が結晶の中を通って曲がり、視線に入る分。
// 光は平行なので、曲がる角は光線の上のどこでも同じ。結晶で光が弱まる分（結晶の影の面積 × 数。kouchu_ext）を、カメラまでと、
// 円盤から結晶までの両方で数える（層が厚いと、地平線の近くは雲のように明るさが頭打ちになる）。光線の上の点は、カメラまでの
// 弱まり方に比べて選び、その点で影と結晶のむらを調べる。
// 円盤の上の向きは一様に選ぶ（円盤の模様と、幻月の縦の幅より大きな円盤の大きさが出る）。
// - 向きのばらばらな結晶: 体積あたり U.halo.x × halo_r（22°・46° のハロ）
// - 水平な板の側面: 光の高さ e のままで方位が Δφ ずれる。体積あたり U.halo.y·cos e × halo_p(n', Δφ)/2（左右の片側）
//   × 高さのずれ（板の傾きで散る。正規分布、幅は傾きの 0.4〜0.8 倍）/ cos（視線の高さ）（幻月と幻日環）
template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 halo_sky(constant Scene& S, constant Uniforms& U, Accel accel, float3 ro, float3 rd, float ta, float tb,
                                          thread Sampler& sp, thread const VolStack& vs, bool wl_on, Wl wl) {
    constant float* p = (constant float*)&U.sky[0];
    if (!FC_SKY || U.skyi.x < 3u || p[8] <= 0.0f) return 0.0f;
    float st = p[6] - 0.5f * PI, sr = p[7] - 0.5f * PI;
    float3 m = float3(sin(st) * cos(sr), sin(st) * sin(sr), cos(st));
    float ca = cos(0.5f * p[8]);
    float2 u = sp.next();
    float cz = 1.0f - u.x * (1.0f - ca), sz = sqrt(max(1.0f - cz * cz, 0.0f)), ph = 2.0f * PI * u.y;
    float3 bt, bb;
    make_frame(m, bt, bb);
    float3 w = normalize(bt * (sz * cos(ph)) + bb * (sz * sin(ph)) + m * cz);
    float3 E = (wl_on ? wl_env(S, U, true, wl, w) : env_eval(S, U, w)) * (2.0f * PI * (1.0f - ca));
    if (max3(E) <= 0.0f) return 0.0f;
    // カメラまでの弱まり方に比べて t を選ぶ。重みは ∫ e^(−σ(t − ta)) dt
    float sc = kouchu_ext(U, rd), D = tb - ta;
    float ed = 1.0f - exp(-sc * D);
    float span = sc * D > 1e-4f ? ed / sc : D;
    float ut = sp.next().x;
    float t = sc * D > 1e-4f ? ta - log(max(1.0f - ut * ed, 1e-30f)) / sc : ta + ut * D;
    float3 q = ro + rd * t;
    // 円盤から結晶までの、層の中の道で弱まる分（結晶で弱まる光（段階 79）を使うときは、影レイで数える）
    float lm = w.z > 1e-4f ? max(U.kouchu.w - q.z, 0.0f) / w.z : 0.0f;
    float tm = U.kouchu5.w > 0.0f ? 1.0f : exp(-kouchu_ext(U, w) * lm);
    float3 lam = kuuki_lam(wl_on, wl.lam);
    float3 f = 0.0f;
    if (U.halo.x > 0.0f) {
        float cd = dot(w, rd);
        f = U.halo.x * float3(halo_r(S, cd, lam.x), halo_r(S, cd, lam.y), halo_r(S, cd, lam.z));
    }
    float se = clamp(w.z, -1.0f, 1.0f), sv = clamp(rd.z, -1.0f, 1.0f);
    float ce = sqrt(1.0f - se * se), cv = sqrt(1.0f - sv * sv);
    if (U.halo.y > 0.0f && ce > 1e-3f && cv > 1e-3f) {
        float sg = U.kouchu.y * (0.4f + 0.4f * abs(se));
        float z = (asin(sv) - asin(se)) / sg;
        if (abs(z) < 6.0f) {
            float da = acos(clamp(dot(w.xy, rd.xy) / (ce * cv), -1.0f, 1.0f));
            float k = U.halo.y * ce * 0.5f * exp(-0.5f * z * z) / (2.5066283f * sg * cv) * kouchu_mura(q, U.kouchu2);
            for (uint i = 0; i < 3u; i++) {
                float n = halo_ice_n(lam[i]);
                f[i] += k * halo_p(S, sqrt(n * n - se * se) / ce, da);
            }
        }
    }
    if (max3(f) <= 0.0f) return 0.0f;
    float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(q), w, INFINITY, vs);
    return f * E * vis * kuuki_tr(U, vs.ku, vs.kf, ro, rd, t, vs.seed + 1u) * (tm * span);
}
// 灯のおよその半径
inline float lamp_r(GLight L) { return int(L.pos.w) == 3 ? 0.25f * (length(L.u.xyz) + length(L.v.xyz)) : L.dir.w; }

// 空気（段階 77）: カメラの光線の区間 ta〜tb で、灯の光が空気に散らされて視線に入る分（1 回散乱）。光源と発光面を半々に選び、
// 光線の上の距離は、選んだ光の点からの距離² の逆数に比べて選ぶ（equiangular。灯のまわりの光のにじみがよく収まる）。
// サンは区間の中で一様に選ぶ。光源は、光線にいちばん近い所での明るさ × 位相関数 × 見込む角度 に比べて、1 巡のリザーバーで選ぶ
inline float kuuki_eq(float3 y, float3 ro, float3 rd, float ta, float tb, thread float& tl, thread float& dp, thread float& ea, thread float& ez, float r = 0.0f) {
    tl = dot(y - ro, rd);
    // r は灯の大きさ（段階 102）: 灯の中を通るか、かすめる光線で、中心の近くばかり選ばないようにする
    dp = max(length(float2(length(y - (ro + rd * tl)), r)), 1e-3f);
    ea = atan((ta - tl) / dp);
    ez = max(atan((tb - tl) / dp) - ea, 1e-9f);
    return ez / dp;
}

// 続きの道の区間（段階 102）でも使う: kf はこの区間の霧の濃さ（影の光線は vs の濃さ）、local は太陽を除く、gid は選んだ灯のライトグループ
template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 kuuki_light(constant Scene& S, constant Uniforms& U, Accel accel, float3 ro, float3 rd, float ta, float tb,
                                             float3 sr, float3 sa, thread Sampler& sp, thread const VolStack& vs, bool wl_on, Wl wl,
                                             thread const KiriRun* run, float kf, bool local, thread uint& gid, Pol pol) {
    gid = 0u;
    device const float* tab = FC_KIRI ? kiri_of(S, U, kf) : nullptr;
    // 霧（段階 99）の中では、光がほとんど届かない遠くまで点を選ばないように、光学的厚さ 16 で区間を切る
    if (FC_KIRI && kuuki_seg(U, vs.ku, kf, ro, rd, ta, tb, run).y < 1.1e-7f) tb = kuuki_inv(U, vs.ku.y, kf, ro, rd, ta, tb, 16.0f, run);
    uint nl = U.dims.w;
    float sum = 0.0f, wp = 0.0f;
    uint pick = 0xffffffffu;
    float ur = sp.next().x;
    for (uint i = 0; i < nl; i++) {
        GLight Lt = S.lights[i];
        int ty = int(Lt.pos.w);
        if (ty < 0 || ty > 3 || (local && ty == 1)) continue;
        // 一日を一度に描くとき（段階 96）の時刻ごとの太陽は、kuuki_sky で数える
        if (day_on(U) && Lt.ext.y - 1u < U.day.x) continue;
        float lum = dot(Lt.strength.xyz, float3(0.2126f, 0.7152f, 0.0722f));
        float w;
        if (ty == 1) {
            float om = Lt.spot.w;
            float c = dot(-Lt.dir.xyz, rd);
            w = lum * (om > 0.0f ? 2.0f * PI * om : 1.0f) * (sr.y * 0.0596831f * (1.0f + c * c) + sa.y * hg_phase(c, U.kuuki2.x)) * (tb - ta);
            if (FC_KIRI) w += lum * (om > 0.0f ? 2.0f * PI * om : 1.0f) * kiri_gray(S.kiri_tab, c) * (1.0f - kuuki_seg(U, 0.0f, kf, ro, rd, ta, tb).y);
        } else {
            float tl, dp, ea, ez;
            float ang = kuuki_eq(Lt.pos.xyz, ro, rd, ta, tb, tl, dp, ea, ez, lamp_r(Lt));
            float3 pc = ro + rd * clamp(tl, ta, tb);
            float3 dl = Lt.pos.xyz - pc;
            float c = dot(normalize(dl), rd);
            float I = lum * (ty == 3 ? Lt.v.w : 1.0f);
            if (ty == 2) I *= max(spot_atten(Lt, -dl), 0.05f);
            w = I * (sr.y * 0.0596831f * (1.0f + c * c) + sa.y * hg_phase(c, U.kuuki2.x)) * ang;
            if (FC_KIRI) {
                // 霧の分は、曲がる角の範囲で積んだ位相関数で数える。灯までの霧で弱まる分も掛けておく
                w += I * kf * kiri_d(U, pc.z) * max(tab ? kiri_cdt(tab, 0.5f * PI + ea + ez) - kiri_cdt(tab, 0.5f * PI + ea) : 0.25f / PI * ez, 1e-4f) / dp;
                w *= max(exp(-kf * 0.5f * (kiri_d(U, ro.z) + kiri_d(U, Lt.pos.z)) * length(Lt.pos.xyz - ro)), 1e-4f);
            }
        }
        w = isfinite(w) ? max(w, 1e-30f) : 1e-30f;
        sum += w;
        float pr = w / sum;
        if (ur < pr) {
            pick = i; wp = w;
            ur = ur / pr;
        } else {
            ur = (ur - pr) / (1.0f - pr);
        }
        ur = clamp(ur, 0.0f, 0.99999994f);
    }
    if (pick == 0xffffffffu) return 0.0f;
    GLight Lt = S.lights[pick];
    float2 u = sp.next();
    float t, pt;
    if (int(Lt.pos.w) == 1) {
        t = ta + u.x * (tb - ta);
        pt = 1.0f / (tb - ta);
        if (FC_KIRI) {
            // 霧の濃さと透過率に比べて選ぶ
            float3 wt;
            kiri_free(U, vs.ku, kf, ro, rd, float2(ta, tb), float3(0.0f, 1.0f, 0.0f), true, float2(0.5f, u.x), t, wt, run);
            pt = kuuki_seg(U, vs.ku, kf, ro, rd, ta, t, run).y / max(wt.y, 1e-30f);
        }
    } else {
        float tl, dp, ea, ez;
        kuuki_eq(Lt.pos.xyz, ro, rd, ta, tb, tl, dp, ea, ez, lamp_r(Lt));
        if (FC_KIRI) {
            t = kiri_eq_t(tab, ta, tb, tl, dp, ea, ez, u, pt);
        } else {
            t = clamp(tl + dp * tan(ea + u.x * ez), ta, tb);
            pt = dp / (ez * (dp * dp + sqr(t - tl)));
        }
    }
    float3 p = ro + rd * t;
    LightSample ls;
    if (!sample_light(S, Lt, p, float3(0.0f), sp.next(), ls)) return 0.0f;
    float sf = kuuki_at(U, p, kf, sr, sa);
    float3 ph = kuuki_ph(S, U, sr, sa, sf, kuuki_lam(wl_on, wl.lam), dot(ls.wi, rd), kf);
    if (FC_POL) ph = kuuki_pol(sr, rd, ls.wi, pol, ph, pol);
    float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), ls.wi, ls.dist * 0.9999f, vs, Lt.link.zw);
    if (max3(vis) <= 0.0f) return 0.0f;
    float3 li = wl_light(wl_on, wl, ls.bb, ls.Li);
    vis *= kouchu_tr(U, ro, rd, 0.0f, t);   // 結晶で弱まる光（段階 79）: カメラまで
    if (FC_MURA) vis *= kiri_rt(U, kf, ro, rd, t, vs.seed + 2u, run, ta);
    gid = Lt.ext.y;
    return ph * li * vis * kuuki_seg(U, vs.ku, kf, ro, rd, ta, t, run) / ((ls.pdf > 0.0f ? ls.pdf : 1.0f) * (wp / sum) * pt);
}

template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 kuuki_emit(constant Scene& S, constant Uniforms& U, Accel accel, float3 ro, float3 rd, float ta, float tb,
                                            float3 sr, float3 sa, thread Sampler& sp, thread const VolStack& vs, bool wl_on, Wl wl,
                                            thread const KiriRun* run, float kf, thread uint& gid, Pol pol) {
    gid = 0u;
    device const float* tab = FC_KIRI ? kiri_of(S, U, kf) : nullptr;
    if (FC_KIRI && kuuki_seg(U, vs.ku, kf, ro, rd, ta, tb, run).y < 1.1e-7f) tb = kuuki_inv(U, vs.ku.y, kf, ro, rd, ta, tb, 16.0f, run);
    // 発光面の候補を明るさに比べて KE_M 個選び、視線の近くにあって届きやすいものを、重みに比べて 1 つに絞る（段階 101）。
    // 灯の並ぶ夜道のように、灯がたくさんあるとき、遠くの灯ばかり選んでノイズが増えるのを防ぐ
    // 重みは目安でよいが、届く光より小さすぎると、めったに選ばれない灯に大きな重みが付いて、実際のサンプル数では暗く出る。
    // そこで、濃さは区間の一番低い（濃い）所で、灯までの光学的厚さはまっすぐ測り、どの項にも下限を付ける
    KqTri c;
    float tl, dp, ea, ez, wsum = 0.0f, wsel = 0.0f;
    float zlo = min(ro.z + rd.z * ta, ro.z + rd.z * tb);
    float2 ut = float2(0.0f);
    for (uint i = 0u; i < KE_M; i++) {
        float2 uc = sp.next(), ub = sp.next();
        KqTri ci = kouchu_tri<Inst>(S, upper_bound(S.emit_cdf, U.misc.z, uc.x), ub TM_ARG(vs.tm));
        float tli, dpi, eai, ezi;
        float ang = kuuki_eq(ci.y, ro, rd, ta, tb, tli, dpi, eai, ezi);
        float3 pc = ro + rd * clamp(tli, ta, tb);
        float co = dot(normalize(ci.y - pc), rd), dl = length(ci.y - ro);
        float w = (zlo < U.kuuki.w ? sr.y * 0.0596831f * (1.0f + co * co) + sa.y * (hg_phase(co, U.kuuki2.x) + 0.01f) : 0.0f) * ang;
        float tau = vs.ku.y * dl;
        if (FC_KIRI) {
            w += kf * kiri_d(U, zlo) * (tab ? kiri_cdt(tab, 0.5f * PI + eai + ezi) - kiri_cdt(tab, 0.5f * PI + eai) + 0.02f * ezi : 0.25f / PI * ezi) / dpi;
            float2 l = kuuki_lens(U, ro, (ci.y - ro) / max(dl, 1e-6f), 0.0f, dl);
            tau = vs.ku.y * l.x + kf * l.y;
        }
        w *= exp(-tau) + 1e-3f;
        w = isfinite(w) ? max(w, 1e-30f) : 1e-30f;
        wsum += w;
        if (i == 0u || uc.y * wsum < w) {
            c = ci; tl = tli; dp = dpi; ea = eai; ez = ezi; wsel = w;
        }
    }
    ut.y = sp.next().x;
    float t = clamp(tl + dp * tan(ea + ut.y * ez), ta, tb);
    float pt = dp / (ez * (dp * dp + sqr(t - tl)));
    if (FC_KIRI) t = kiri_eq_t(tab, ta, tb, tl, dp, ea, ez, float2(ut.y, sp.next().x), pt);
    float3 p = ro + rd * t;
    float3 dl = c.y - p;
    float dist = length(dl);
    if (!(dist > 0.0f)) return 0.0f;
    float3 wi = dl / dist;
    uint eo = obj_of(S, c.inst, c.tri);
    float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), wi, dist * 0.9999f, vs, S.objects[eo].mask.zw, uint2(c.inst, c.tri));
    if (max3(vis) <= 0.0f) return 0.0f;
    TriSample ts;
    TM_SET(ts.tm, vs.tm);
    ts.wi = wi;
    ts.dist = dist;
    ts.pdf = 1.0f;
    ts.area = c.area;
    ts.inst = c.inst;
    ts.tri = c.tri;
    ts.b = c.b;
    ts.uvl = c.uvl;
    PathInfo pi = pi_fog(4u | 32u, 1u, 0u, 0u, 0u, 0u);
    float3 le = emit_tri_wl<Inst>(S, U, ts, pi, wl_on, wl);
    float pa = PA_REF(S, c);
    if (!(pa > 0.0f)) return 0.0f;
    float g = abs(dot(c.n, wi)) / (dist * dist);
    vis *= kouchu_tr(U, ro, rd, 0.0f, t);   // 結晶で弱まる光（段階 79）: カメラまで
    float sf = kuuki_at(U, p, kf, sr, sa);
    if (FC_MURA) vis *= kiri_rt(U, kf, ro, rd, t, vs.seed + 2u, run, ta);
    gid = S.objects[eo].link.z;
    float3 ph = kuuki_ph(S, U, sr, sa, sf, kuuki_lam(wl_on, wl.lam), dot(wi, rd), kf);
    if (FC_POL) ph = kuuki_pol(sr, rd, wi, pol, ph, pol);
    return ph * le * vis * g * kuuki_seg(U, vs.ku, kf, ro, rd, ta, t, run) * (wsum / (wsel * float(KE_M))) / (pa * pt);
}

// 空気（段階 97）: 光線の区間 ta〜tb で、空と、空の中の太陽の光が空気に散らされて視線に入る分（1 回散乱）。どこも同じように
// 照らされるので、距離は透過率に比べて選ぶ。向きは、空の明るさと位相関数の両方から選んで MIS で合わせる。
// 一日を一度に描くときの時刻ごとの太陽はライトなので、1 つずつ影の光線を飛ばす。w は道の重みで、上限を掛けて組に足した後の和を返す
template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 kuuki_sky(constant Scene& S, constant Uniforms& U, Accel accel, float3 ro, float3 rd, float ta, float tb,
                                           float3 sr, float3 sa, thread Sampler& sp, thread const VolStack& vs, LgOut lg, float3 w, float limit,
                                           bool wl_on, Wl wl, thread const KiriRun* run, Pol pol) {
    float2 u = sp.next(), ue = sp.next(), up = sp.next();
    // ごく薄い区間（部屋の中など）では、桁落ちしないように一様に選ぶ
    float k = vs.ku.y, len = tb - ta, s = u.x * len, pt = 1.0f / len;
    if (k * len > 0.01f) {
        float m = 1.0f - exp(-k * len);
        s = min(-log(1.0f - u.x * m) / k, len);
        pt = k * exp(-k * s) / m;
    }
    float t = ta + s;
    if (FC_KIRI) {
        float3 wt;
        kiri_free(U, vs.ku, vs.kf, ro, rd, float2(ta, tb), float3(0.0f, 1.0f, 0.0f), true, float2(0.5f, u.x), t, wt, run);
        w *= wt * kouchu_tr(U, ro, rd, 0.0f, t);
        if (FC_MURA) w *= kiri_rt(U, vs.kf, ro, rd, t, vs.seed + 2u, run);
    } else {
        w *= exp(-vs.ku * s) * kouchu_tr(U, ro, rd, 0.0f, t) / pt;
    }
    float3 p = ro + rd * t;
    float sf = kuuki_at(U, p, vs.kf, sr, sa);
    float qf = FC_KIRI ? sf / max(sr.y + sa.y + sf, 1e-20f) : 0.0f;   // 霧の水滴で向きを選ぶ割合
    float3 lam = kuuki_lam(wl_on, wl.lam);
    if (FC_KIRI) u.y = sp.next().x;
    float3 sum = 0.0f;
    // 位相関数の pdf: 分子の分は球の上で一様に、粒の分はヘニエイ・グリーンスタインのとおりに選ぶ
    float q = sr.y / max(sr.y + sa.y, 1e-20f), g = U.kuuki2.x;
    bool nee = env_light_on(U);
    for (uint i = nee ? 0u : 1u; i < 2u; i++) {
        float3 wi;
        float pe = 0.0f;
        if (i == 0u) {
            wi = env_sample(S, U, ue, pe);
            if (!(pe > 0.0f)) continue;
        } else {
            if (FC_KIRI && u.y < qf) wi = phase_dir(rd, kiri_sample_cos(S.kiri_tab, up.x), up.y);
            else wi = sample_hg(rd, (FC_KIRI ? (u.y - qf) / max(1.0f - qf, 1e-20f) : u.y) < q ? 0.0f : g, up);
            if (nee) pe = env_pdf(S, U, wi);
        }
        float c = dot(wi, rd);
        float pp = q * 0.0795774715f + (1.0f - q) * hg_phase(c, g);
        if (FC_KIRI) pp = mix(pp, kiri_gray(S.kiri_tab, c), qf);
        float mw = i == 0u ? power_heuristic(pe, pp) / pe : (nee ? power_heuristic(pp, pe) : 1.0f) / pp;
        float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), wi, INFINITY, vs);
        if (max3(vis) <= 0.0f) continue;
        float3 ph = kuuki_ph(S, U, sr, sa, sf, lam, c);
        Pol po;
        if (FC_POL) ph = kuuki_pol(sr, rd, wi, pol, ph, po);
        float3 v = w * ph * vis * mw;
        if (day_on(U)) {
            sum += day_add(S, U, lg, wi, v, limit, wl_on, wl, FC_POL ? &po : nullptr);
        } else {
            float3 le = wl_env(S, U, wl_on, wl, wi);
            if (FC_POL) le = env_pol(S, U, wl_on, wl, wi, le, po);
            v = clamp_wl(v * le, limit, wl_on, wl);
            if (FC_LG) lg.add(U.pass.w, wl_o(wl_on, wl, v));
            sum += v;
        }
    }
    if (day_on(U)) {
        for (uint i = 0; i < U.dims.w; i++) {
            GLight Lt = S.lights[i];
            if (Lt.ext.y - 1u >= U.day.x) continue;
            LightSample ls;
            if (!sample_light(S, Lt, p, float3(0.0f), sp.next(), ls)) continue;
            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), ls.wi, ls.dist * 0.9999f, vs, Lt.link.zw);
            if (max3(vis) <= 0.0f) continue;
            float3 li = wl_lamp(S, U, wl_on, wl, Lt.ext.y, ls.bb, ls.Li);
            float3 ph = kuuki_ph(S, U, sr, sa, sf, lam, dot(ls.wi, rd));
            Pol po;
            if (FC_POL) ph = kuuki_pol(sr, rd, ls.wi, pol, ph, po);
            float3 v = clamp_wl(w * ph * li * vis / (ls.pdf > 0.0f ? ls.pdf : 1.0f), limit, wl_on, wl);
            lg.add(Lt.ext.y, wl_o(wl_on, wl, v));
            sum += v;
        }
    }
    return sum;
}

// 霧・ボリュームの中の点 p で散乱して視線（向き rd）に入る直接光（光源・環境・発光面）。位相関数（異方性 g）を掛けたもの。
// vs は p のある媒質（影レイがボリュームを抜ける透過率に使う）。スペクトルで描くとき（wl_on）は、面の光源サンプリングと同じく
// 光源の色温度・煤の光（wl_light）、環境（wl_env）、発光面（emit_tri_wl）を 3 つの波長の値にする（段階 66 で直した。
// それまでは光源の色を掛けておらず、黒体の光源の光が D65 の白になっていた）
template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) float3 medium_inscatter(constant Scene& S, constant Uniforms& U, Accel accel, float3 p, float3 rd,
                               thread Sampler& sp, PathInfo pi, Phase g, thread const VolStack& vs, LgOut lg, bool wl_on, Wl wl,
                               bool env_path = false, bool no_local = false) {
    float3 c = 0.0f;
    uint nlights = U.dims.w;
    bool lt_l = FC_LT && (U.lt.y & 1u) != 0u;
    float n_light_inv = nlights > light_all(U) && !lt_l ? 1.0f / float(nlights) : 1.0f;
    uint first = 0, count = lt_l ? U.lt.z : nlights;
    if (nlights > light_all(U) && !lt_l) {
        float2 us = sp.next();
        first = min(uint(us.x * float(nlights)), nlights - 1u);
        count = 1;
    }
    for (uint k = 0; k < count; k++) {
        GLight Lt = S.lights[first + k];
        // no_local（段階 102）: 近くにある灯と発光面は、区間に沿って数えてある（kuuki_light・kuuki_emit）
        if (no_local && (int(Lt.pos.w) == 0 || int(Lt.pos.w) == 2 || int(Lt.pos.w) == 3)) continue;
        LightSample ls;
        float2 ulg = sp.next();
        if (!sample_light(S, Lt, p, float3(0.0f), ulg, ls)) continue;
        ls.Li = wl_lamp(S, U, wl_on, wl, Lt.ext.y, ls.bb, ls.Li);
        float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), ls.wi, ls.dist * 0.9999f, vs, Lt.link.zw);
        if (max3(vis) <= 0.0f) continue;
        float ph = phase_eval(g, dot(rd, ls.wi));
        float3 cl = ph * ls.Li * vis / ((ls.pdf > 0.0f ? ls.pdf : 1.0f) * n_light_inv);
        c += cl;
        if (FC_LG && lg.n > 0u) lg.add_s(Lt.ext.y, cl, wl_on, wl);
    }
    if (U.misc.y != 0u || max3(U.world.xyz) > 0.0f) {
        // 環境光: 環境の重点サンプリングと位相関数のサンプリングを MIS で合わせる
        // （前方散乱が強いと位相関数が鋭くなり、環境だけで選ぶとばらつく）
        // （ワールドを光源として選ばないときは、位相関数のサンプリングだけ）
        bool env_nee = env_light_on(U);
        float2 ue = sp.next();
        float pe = 0.0f;
        float3 wi = env_nee ? env_sample(S, U, ue, pe) : float3(0.0f, 0.0f, 1.0f);
        if (pe > 0.0f) {
            float ph = phase_eval(g, dot(rd, wi));
            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), wi, INFINITY, vs);
            if (max3(vis) > 0.0f) {
                float3 ce;
                if (day_on(U)) {
                    ce = day_add_s(S, U, lg, wi, ph * vis * power_heuristic(pe, ph) / pe, wl_on, wl);
                } else {
                    ce = ph * wl_env(S, U, wl_on, wl, wi) * vis * power_heuristic(pe, ph) / pe;
                    if (FC_LG && lg.n > 0u) lg.add_s(U.pass.w, ce, wl_on, wl);
                }
                c += ce;
            }
        }
        // env_path（段階 101）: 位相関数で選んだ向きの分は、続きの道が空へ抜けたときに数える（影の光線を 1 本省く）
        float2 up = env_path ? float2(0.0f) : sp.next();
        float3 wp = phase_sample(g, rd, up);
        float pp = phase_eval(g, dot(rd, wp));
        float3 vis = env_path ? float3(0.0f) : shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), wp, INFINITY, vs);
        if (max3(vis) > 0.0f) {
            if (day_on(U)) {
                c += day_add_s(S, U, lg, wp, vis * (env_nee ? power_heuristic(pp, env_pdf(S, U, wp)) : 1.0f), wl_on, wl);
            } else {
                float3 ce = wl_env(S, U, wl_on, wl, wp) * vis * (env_nee ? power_heuristic(pp, env_pdf(S, U, wp)) : 1.0f);
                c += ce;
                if (FC_LG && lg.n > 0u) lg.add_s(U.pass.w, ce, wl_on, wl);
            }
        }
    }
    if (no_local) return c;
    if (FC_LT && U.lt.x > 0u) {
        // ライトツリー（向きを問わない点として選ぶ）
        float2 us = sp.next();
        float2 ul = sp.next();
        EmitPick ep;
        uint nr = ris_n(U);
        if (nr > 1u) {
            // 候補を比べて 1 つに絞る（段階 128）
            LightPick lp;
            lp.init(us.y);
            for (uint k = 0; k < nr; k++) {
                if (!lt_pick<Inst>(S, p, float3(0.0f), true, 64u, ris_us(us, k, nr), ris_ul(ul, k), ep TM_ARG(vs.tm))) continue;
                float3 le = ep.tri ? emit_tri_wl<Inst>(S, U, ep.ts, pi, wl_on, wl) : wl_light(wl_on, wl, ep.bb, ep.Le);
                float3 v = phase_eval(g, dot(rd, ep.wi)) * le / ep.pdf;
                lp.add(ep, v, dot(abs(v), float3(1.0f)));
            }
            if (lp.w > 0.0f) {
                float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), lp.wi, lp.dist, vs, lp.sm, lp.tgt);
                if (max3(vis) > 0.0f) {
                    float3 ce = lp.value(nr) * vis;
                    c += ce;
                    if (FC_LG && lg.n > 0u) lg.add_s(lp.lg, ce, wl_on, wl);
                }
            }
        } else if (lt_pick<Inst>(S, p, float3(0.0f), true, 64u, us, ul, ep TM_ARG(vs.tm))) {
            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), ep.wi, ep.dist, vs, ep.sm, ep.tgt);
            if (max3(vis) > 0.0f) {
                float3 le = ep.tri ? emit_tri_wl<Inst>(S, U, ep.ts, pi, wl_on, wl) : wl_light(wl_on, wl, ep.bb, ep.Le);
                float3 ce = phase_eval(g, dot(rd, ep.wi)) * le * vis / ep.pdf;
                c += ce;
                if (FC_LG && lg.n > 0u) lg.add_s(ep.lg, ce, wl_on, wl);
            }
        }
    }
    if (FC_EMIT && U.misc.z > 0u && (!FC_LT || (U.lt.y & 2u) == 0u)) {
        float2 ut = sp.next();
        float2 ub = sp.next();
        uint k = upper_bound(S.emit_cdf, U.misc.z, ut.x);
        TriSample ts;
        if (emit_tri_point<Inst>(S, k, p, ub, ts TM_ARG(vs.tm))) {
            float pl = emit_pdf_of(S, ts.inst, ts.tri) * ts.area * ts.pdf;
            if (pl > 0.0f) {
                uint eo = obj_of(S, ts.inst, ts.tri);
                float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, org_free(p), ts.wi, ts.dist, vs, S.objects[eo].mask.zw, uint2(ts.inst, ts.tri));
                if (max3(vis) > 0.0f) {
                    float3 ce = phase_eval(g, dot(rd, ts.wi)) * emit_tri_wl<Inst>(S, U, ts, pi, wl_on, wl) * vis / pl;
                    c += ce;
                    if (FC_LG && lg.n > 0u) lg.add_s(S.objects[eo].link.z, ce, wl_on, wl);
                }
            }
        }
    }
    return c;
}

// ---------------------------------------------------------------------------
// サブサーフェス（段階 8。Cycles の subsurface_random_walk.h / bssrdf.h を移したもの）
// ---------------------------------------------------------------------------
// 出口の白い拡散面
inline Surf white_diffuse() {
    Surf o;
    o.base = 1.0f; o.metallic = 0.0f; o.alpha_r = 1.0f; o.ior = 1.5f; o.trans = 0.0f; o.opacity = 1.0f;
    o.spec_tint = 1.0f; o.spec_level = 0.0f; o.coat_tint = 1.0f; o.coat_w = 0.0f; o.coat_alpha = 1.0f;
    o.coat_ior = 1.5f; o.emission = 0.0f; o.sss_w = 0.0f;
    o.T = 0.0f; o.aniso = 0.0f; o.aniso_rot = 0.0f; o.flags = 0u; o.film_t = 0.0f; o.film_ior = 1.33f;
    o.sheen = 0.0f; o.sheen_r = 0.5f; o.diff_r = 0.0f; o.blur = 0.0f; o.bsdf_w = 1.0f;
    return o;
}

// white_diffuse だけの面の BsdfCtx（SSS の出口）。bsdf_setup に white_diffuse を渡し、拡散の重みと確率を 1 にしたものと同じ。
// 本体に bsdf_setup を 2 つ埋め込むと、Metal のコンパイラが誤ったコードを作ることがある（段階 52、9 章）
inline BsdfCtx bsdf_setup_white(float3 ns, float3 nsm, float3 ng_front, float3 wo, device const float* tab) {
    BsdfCtx c = {};
    c.tab = tab;
    bool front = dot(wo, ng_front) >= 0.0f;
    c.ng = front ? ng_front : -ng_front;
    float3 n = front ? ns : -ns;
    c.nd = n;
    n = ensure_valid_reflection(c.ng, wo, n);
    if (dot(n, wo) <= 1e-4f) n = c.ng;
    c.n = n;
    c.nsm = front ? nsm : -nsm;
    c.bumped = any(c.n != c.nsm);
    c.bumped_d = any(c.nd != c.nsm);
    c.bump_a2 = -1.0f;
    if (c.bumped_d) {
        float cd = abs(dot(c.nsm, c.nd));
        if (cd < 1.0f) c.bump_a2 = saturate(0.125f * (1.0f / (cd * cd) - 1.0f));
    }
    c.n_out = dot(ns, ng_front) < 0.0f ? -ns : ns;
    make_frame(c.n, c.t, c.b);
    make_frame(c.n_out, c.tg, c.bg);
    c.ax = c.ay = c.rough = 1.0f;
    c.eta = 1.5f;
    c.eta_spec = 1.0f;
    c.on_a = INV_PI;
    c.term_f = 1.0f;
    c.w[L_DIFFUSE] = 1.0f;
    c.p[L_DIFFUSE] = 1.0f;
    return c;
}

// 肌: 半径を IOR とアルベドで直す（双極子の式を二分法で解く）
inline float dipole_rd(float ap, float fa) {
    float s = sqrt(3.0f * (1.0f - ap));
    return 0.5f * ap * (1.0f + exp(-fa * s)) * exp(-s);
}
inline float dipole_alpha_prime(float rd, float fa) {
    if (rd < 1e-4f) return 0.0f;
    if (rd >= 0.995f) return 0.999999f;
    float x0 = 0.0f, x1 = 1.0f, xm = 0.5f;
    for (int i = 0; i < 12; i++) {
        xm = 0.5f * (x0 + x1);
        if (dipole_rd(xm, fa) < rd) x0 = xm; else x1 = xm;
    }
    return xm;
}

// 従来の対応（アルベドと平均自由行程 → 減衰係数と単散乱アルベド）
inline void sss_remap_legacy(float albedo, float d, float g, thread float& st, thread float& al) {
    float g2 = g * g, g3 = g2 * g, g4 = g3 * g, g5 = g4 * g, g6 = g5 * g, g7 = g6 * g;
    float A = 1.8260523782f - 1.28451056436f * g - 1.79904629312f * g2 + 9.19393289202f * g3
            - 22.8215585862f * g4 + 32.0234874259f * g5 - 23.6264803333f * g6 + 7.21067002658f * g7;
    float B = 4.98511194385f + 0.127355959438f * exp(31.1491581433f * g - 201.847017512f * g2 + 841.576016723f * g3
            - 2018.09288505f * g4 + 2731.71560286f * g5 - 1935.41424244f * g6 + 559.009054474f * g7);
    float C = 1.09686102424f - 0.394704063468f * g + 1.05258115941f * g2 - 8.83963712726f * g3
            + 28.8643230661f * g4 - 46.8802913581f * g5 + 38.5402837518f * g6 - 12.7181042538f * g7;
    float D = 0.496310210422f + 0.360146581622f * g - 2.15139309747f * g2 + 17.8896899217f * g3
            - 55.2984010333f * g4 + 82.065982243f * g5 - 58.5106008578f * g6 + 15.8478295021f * g7;
    float E = 4.23190299701f + 0.00310603949088f * exp(76.7316253952f * g - 594.356773233f * g2 + 2448.8834203f * g3
            - 5576.68528998f * g4 + 7116.60171912f * g5 - 4763.54467887f * g6 + 1303.5318055f * g7);
    float F = 2.40602999408f - 2.51814844609f * g + 9.18494908356f * g2 - 79.2191708682f * g3
            + 259.082868209f * g4 - 403.613804597f * g5 + 302.85712436f * g6 - 87.4370473567f * g7;
    float blend = pow(albedo, 0.25f);
    al = (1.0f - blend) * A * pow(atan(B * albedo), C) + blend * D * pow(atan(E * albedo), F);
    al = clamp(al, 0.0f, 0.999999f);
    st = (1.0f / max(d, 1e-16f)) / (1.0f - g);
}

// 同じオブジェクトの面だけと交差する（ほかのオブジェクトと、出発した三角形 self は通り抜ける）
template <typename Accel, typename Isect, bool Inst>
inline bool sss_isect(constant Scene& S, Accel accel, uint obj, float3 o, float3 d, float tmax, uint2 self,
                      thread float& th, thread uint2& id, thread float2& bary TM_PARAM) {
    Isect is;
    is.assume_geometry_type(geometry_type::triangle);
    is.force_opacity(forced_opacity::opaque);
    is.accept_any_intersection(false);
    if (!(tmax > 0.0f)) return false;
    ray r(o, d, 0.0f, tmax);
    for (uint k = 0; k < 8u; k++) {
        auto res = is.intersect(r, accel TM_RAY(tm));
        if (res.type == intersection_type::none) return false;
        uint2 hid = hit_id<Inst>(S, res);
        if (obj_of(S, hid.x, hid.y) == obj && any(hid != self)) {
            th = res.distance;
            id = hid;
            bary = res.triangle_barycentric_coord;
            return true;
        }
        r.min_distance = t_after(res.distance);
        if (!(r.min_distance < tmax)) return false;
    }
    return false;
}

// ---------------------------------------------------------------------------
// ノードの中でレイを飛ばす（Ambient Occlusion・Bevel。Cycles の kernel/svm/ao.h, bevel.h の移植）
// ---------------------------------------------------------------------------
template <typename Accel, typename Isect, bool Inst>
struct NodeTrace {
    Accel accel;
    uint seed;       // 画素の乱数の種
    uint index;      // サンプル番号
    uint dim;        // シェーディングした時点の乱数の次元（パスの乱数の並びは変えない）
    float min_pdf;   // ここまでの最小 BSDF pdf（Bevel はぼけた間接光線では法線を変えない）
    TM_FIELD
};
template <typename Accel, typename Isect, bool Inst>
inline NodeTrace<Accel, Isect, Inst> make_node_trace(Accel accel, thread const Sampler& sp, float min_pdf) {
    NodeTrace<Accel, Isect, Inst> t;
    t.accel = accel;
    t.seed = sp.pixel_seed;
    t.index = sp.index;
    t.dim = sp.dim;
    t.min_pdf = min_pdf;
    TM_SET(t.tm, sp.tm);
    return t;
}
template <typename Accel, typename Isect, bool Inst>
inline bool nd_rt(thread NodeTrace<Accel, Isect, Inst>&) { return true; }

// n 本のうち i 本めの乱数（Cycles の path_branched_rng_2D と同じく、サンプル番号 × n + i の列を使う）
inline float2 nd_branch_rng(uint seed, uint index, uint dim, uint i, uint n, uint kind) {
    Sampler b;
    b.pixel_seed = hash_u(seed ^ kind);
    b.index = index * n + i;
    b.dim = dim;
    return b.next();
}

// 同じオブジェクトの面だけを調べる（Cycles の scene_intersect_local）。intersection_query ですべての候補の三角形を
// 見て、ほかのオブジェクトは除く（近い順に当たりを追うと、ほかのオブジェクトの面と重なった面を飛ばしてしまう）
#ifdef MB
// intersection_query は動く形状に使えないので、近い順に当たりを追う（ほかのオブジェクトと重なった面は飛ばすことがある）
template <typename Isect, bool Inst, typename Accel>
inline bool nd_next(constant Scene& S, Accel accel, uint obj, thread ray& r, float tm, thread uint2& id, thread float2& b, thread float& t) {
    Isect is;
    is.assume_geometry_type(geometry_type::triangle);
    is.force_opacity(forced_opacity::opaque);
    is.accept_any_intersection(false);
    for (uint k = 0u; k < 32u && r.min_distance < r.max_distance; k++) {
        auto res = is.intersect(r, accel TM_RAY(tm));
        if (res.type == intersection_type::none) return false;
        r.min_distance = t_after(res.distance);
        id = hit_id<Inst>(S, res);
        if (obj_of(S, id.x, id.y) != obj) continue;
        b = res.triangle_barycentric_coord;
        t = res.distance;
        return true;
    }
    return false;
}
template <typename Accel, typename Isect, bool Inst>
inline bool nd_local_any(constant Scene& S, Accel accel, uint obj, RayOrg o, float3 d, float tmax, float tm) {
    ray r(o.p, d, 0.0f, tmax);
    uint2 id;
    float2 b;
    float t;
    for (uint k = 0u; k < 4u && nd_next<Isect, Inst>(S, accel, obj, r, tm, id, b, t); k++) {
        if (any(id != o.self)) return true;
    }
    return false;
}
#else
template <typename I> struct NdQuery;
template <> struct NdQuery<intersector<triangle_data>> { typedef intersection_query<triangle_data> Q; };
template <> struct NdQuery<intersector<triangle_data, instancing>> { typedef intersection_query<triangle_data, instancing> Q; };
inline uint2 nd_q_raw(thread intersection_query<triangle_data>& q) { return uint2(0u, q.get_candidate_primitive_id()); }
inline uint2 nd_q_raw(thread intersection_query<triangle_data, instancing>& q) {
    return uint2(q.get_candidate_instance_id(), q.get_candidate_primitive_id());
}
template <typename Accel, typename Isect, bool Inst>
inline bool nd_local_any(constant Scene& S, Accel accel, uint obj, RayOrg o, float3 d, float tmax) {
    intersection_params pr;
    pr.assume_geometry_type(geometry_type::triangle);
    pr.force_opacity(forced_opacity::non_opaque);
    pr.accept_any_intersection(false);
    typename NdQuery<Isect>::Q q(ray(o.p, d, 0.0f, tmax), accel, pr);
    while (q.next()) {
        if (q.get_candidate_intersection_type() != intersection_type::triangle) continue;
        uint2 raw = nd_q_raw(q);
        uint2 id = Inst ? resolve_hit(S, raw.x, raw.y) : raw;
        if (obj_of(S, id.x, id.y) == obj && any(id != o.self)) { q.abort(); return true; }
    }
    return false;
}
#endif

template <typename Accel, typename Isect, bool Inst>
inline float nd_ao(thread NodeTrace<Accel, Isect, Inst>& tr, constant Scene& S, thread const ShadeCtx& C, float3 P, float3 N,
                   float dist, uint mode) {
    uint ns = mode & 0xffu;
    if (!(dist > 0.0f) || ns < 1u || C.tri == 0xffffffffu) return 1.0f;
    if ((mode & 0x100u) != 0u) N = -N;
    bool local = (mode & 0x200u) != 0u;
    float3 T, B;
    make_frame(N, T, B);
    Isect is;
    is.assume_geometry_type(geometry_type::triangle);
    is.force_opacity(forced_opacity::opaque);
    is.accept_any_intersection(true);
    uint unocc = 0;
    float eps = tri_eps<Inst>(S, C.inst, C.tri TM_ARG(C.tm));
    for (uint i = 0; i < ns; i++) {
        // 法線のまわりの余弦分布（Cycles と同じく円盤の点を半球へ上げる）
        float2 d = sample_disk(nd_branch_rng(tr.seed, tr.index, tr.dim, i, ns, 0x9e3779b9u));
        float3 D = T * d.x + B * d.y + N * sqrt(max(1.0f - dot(d, d), 0.0f));
        // Cycles と同じく、当たった三角形自身を除く。向かう側へ少しずらすのは、隣の三角形に計算誤差で当たらないため
        RayOrg o = RayOrg{P + (dot(D, C.Ng) >= 0.0f ? eps : -eps) * C.Ng, uint2(C.inst, C.tri)};
        bool occ;
        if (local) {
            occ = nd_local_any<Accel, Isect, Inst>(S, tr.accel, C.obj, o, D, dist TM_ARG(tr.tm));
        } else {
            // Cycles と同じく、アルファ・透過に関係なく形状に当たれば遮られたとする
            occ = trace_from<Inst>(S, is, tr.accel, ray(o.p, D, 0.0f, dist), o.self TM_ARG(tr.tm)).type != intersection_type::none;
        }
        if (!occ) unocc++;
    }
    return float(unocc) / float(ns);
}

// Bevel の距離の分布（3 次の BSSRDF の形）
inline float bevel_cubic_eval(float radius, float r) {
    if (r >= radius) return 0.0f;
    float r5 = (radius * radius) * (radius * radius) * radius;
    float f = radius - r;
    return 10.0f * f * f * f / (r5 * PI);
}
// 10x^2 - 20x^3 + 15x^4 - 4x^5 = xi をニュートン法で解く
inline float bevel_cubic_root(float xi) {
    float x = 0.25f;
    for (int i = 0; i < 10; i++) {
        float x2 = x * x, x3 = x2 * x, nx = 1.0f - x;
        float f = 10.0f * x2 - 20.0f * x3 + 15.0f * x2 * x2 - 4.0f * x2 * x3 - xi;
        float fd = 20.0f * (x * nx) * (nx * nx);
        if (abs(f) < 1e-6f || fd == 0.0f) break;
        x = saturate(x - f / fd);
    }
    return x;
}

// 三角形の点・幾何法線・補間した法線（ワールド。make_hit と同じ式で、要るものだけ）
template <bool Inst>
inline void nd_tri_geom(constant Scene& s, uint2 id, float2 b, thread float3& p, thread float3& ng, thread float3& ns TM_PARAM) {
    INST_REF(I, s, id.x, tm);
    device const GMesh& M = s.meshes[I.info.x];
    uint t = id.y;
    float w0 = 1.0f - b.x - b.y;
    float3 p0 = xf_point<Inst>(I, VPOS(M, 3 * t, tm));
    float3 p1 = xf_point<Inst>(I, VPOS(M, 3 * t + 1, tm));
    float3 p2 = xf_point<Inst>(I, VPOS(M, 3 * t + 2, tm));
    p = p0 * w0 + p1 * b.x + p2 * b.y;
    float3 g = cross(p1 - p0, p2 - p0);
    if (Inst && (I.info.w & 1u) != 0u) g = -g;
    float lg = length(g);
    ng = lg > 0.0f ? g / lg : float3(0.0f, 0.0f, 1.0f);
    float3 n = xf_normal<Inst>(I, VNRM(M, 3 * t, tm) * w0 + VNRM(M, 3 * t + 1, tm) * b.x + VNRM(M, 3 * t + 2, tm) * b.y);
    float ln = length(n);
    ns = ln > 0.0f ? n / ln : ng;
}

// 近くの面の法線を、円盤から同じオブジェクトへ飛ばしたレイで集めて平均する
template <typename Accel, typename Isect, bool Inst>
inline float3 nd_bevel(thread NodeTrace<Accel, Isect, Inst>& tr, constant Scene& S, thread const ShadeCtx& C, float3 P,
                       float radius, uint ns) {
    if (!(radius > 0.0f) || ns < 1u || C.tri == 0xffffffffu) return C.N;
    // ぼけた間接光線では法線を変えない（Cycles と同じ）
    if (tr.min_pdf < 8.0f) return C.N;
    intersection_params pr;
    pr.assume_geometry_type(geometry_type::triangle);
    pr.force_opacity(forced_opacity::non_opaque);
    pr.accept_any_intersection(false);
    uint lcg = hash_u(hash_combine(hash_combine(tr.seed, tr.index), tr.dim ^ 0x64c6a40eu));
    float3 sum = 0.0f;
    for (uint i = 0; i < ns; i++) {
        float2 u = nd_branch_rng(tr.seed, tr.index, tr.dim, i, ns, 0x85ebca6bu);
        // 法線・2 つの接線のどれかを軸に選ぶ（法線 1/2、接線 1/4 ずつ）
        float3 dN = C.Ng, dT, dB;
        make_frame(dN, dT, dB);
        float pN, pT, pB;
        if (u.x < 0.5f) {
            pN = 0.5f; pT = 0.25f; pB = 0.25f;
            u.x *= 2.0f;
        } else if (u.x < 0.75f) {
            float3 tmp = dN; dN = dT; dT = tmp;
            pN = 0.25f; pT = 0.5f; pB = 0.25f;
            u.x = (u.x - 0.5f) * 4.0f;
        } else {
            float3 tmp = dN; dN = dB; dB = tmp;
            pN = 0.25f; pT = 0.25f; pB = 0.5f;
            u.x = (u.x - 0.75f) * 4.0f;
        }
        float phi = 2.0f * PI * u.x;
        float dr = bevel_cubic_root(u.y) * radius;
        float dh = sqrt(max(radius * radius - dr * dr, 0.0f));
        float disk_pdf = bevel_cubic_eval(radius, dr);
        if (!(disk_pdf > 0.0f)) continue;
        float3 o = P + dN * dh + dT * (dr * cos(phi)) + dB * (dr * sin(phi));
        float3 d = -dN;
        float tmax = 2.0f * dh;
        // 同じオブジェクトの当たりを集め、多ければ 4 つを無作為に残す（Cycles の LOCAL_MAX_HITS と同じ）
        uint nh = 0;
        uint2 hid[4];
        float2 hb[4];
#ifdef MB
        ray qr(o, d, 0.0f, tmax);
        uint2 id;
        float2 qb;
        float qt;
        while (nd_next<Isect, Inst>(S, tr.accel, C.obj, qr, tr.tm, id, qb, qt)) {
#else
        typename NdQuery<Isect>::Q q(ray(o, d, 0.0f, tmax), tr.accel, pr);
        while (q.next()) {
            if (q.get_candidate_intersection_type() != intersection_type::triangle) continue;
            uint2 raw = nd_q_raw(q);
            uint2 id = Inst ? resolve_hit(S, raw.x, raw.y) : raw;
            if (obj_of(S, id.x, id.y) != C.obj) continue;
            float2 qb = q.get_candidate_triangle_barycentric_coord();
#endif
            uint slot = nh;
            if (nh >= 4u) {
                lcg = lcg * 1103515245u + 12345u;
                slot = lcg % (nh + 1u);
            }
            nh++;
            if (slot < 4u) { hid[slot] = id; hb[slot] = qb; }
        }
        uint ne = min(nh, 4u);
        for (uint k = 0; k < ne; k++) {
            float3 hp, hng, hns;
            nd_tri_geom<Inst>(S, hid[k], hb[k], hp, hng, hns TM_ARG(tr.tm));
            // 3 つの軸の多重重点サンプリング（パワーヒューリスティック）
            float qN = pN * abs(dot(dN, hng)), qT = pT * abs(dot(dT, hng)), qB = pB * abs(dot(dB, hng));
            float w = qN / (qN * qN + qT * qT + qB * qB);
            if (nh > 4u) w *= float(nh) * 0.25f;
            w *= bevel_cubic_eval(radius, length(hp - P)) / disk_pdf;
            sum += w * hns;
        }
    }
    float3 N = safe_normalize3(sum);
    return all(N == 0.0f) ? C.N : (C.backfacing != 0u ? -N : N);
}

// 面の出っ張り（段階 46）: まわり（半径 r の円盤）の面が、平らな面よりどれだけ落ちているかの平均 / r。まっすぐな角の上で 0.5、
// 角から r 離れると 0、へこんだ隅では負。同じオブジェクトだけを見る。4 組のレイをサンプルごとに回して、サンプルの平均でなめらかにする
template <typename Accel, typename Isect, bool Inst>
inline float nd_convex(thread NodeTrace<Accel, Isect, Inst>& tr, constant Scene& S, thread const Hit& h, float3 n, float r) {
    if (tr.min_pdf < 8.0f) return 0.0f;     // ぼけた間接光線では見ない（Bevel と同じ）
    uint obj = obj_of(S, h.inst, h.tri);
    float3 t, b;
    make_frame(n, t, b);
    intersection_params pr;
    pr.assume_geometry_type(geometry_type::triangle);
    pr.force_opacity(forced_opacity::non_opaque);
    pr.accept_any_intersection(false);
    float2 u = nd_branch_rng(tr.seed, tr.index, tr.dim, 0u, 1u, 0x3c6ef372u);
    float sum = 0.0f;
    const float up = 0.1f * r;
    for (uint i = 0u; i < 4u; i++) {
        float phi = 2.0f * PI * (float(i) + u.x) * 0.25f;
        float rho = r * sqrt((float((i * 2u + i / 2u) & 3u) + u.y) * 0.25f);      // 円盤に一様（4 つの輪を 1 つずつ）
        float3 d = t * cos(phi) + b * sin(phi), o = h.p + n * up;
        // 横に壁があれば、へこんだ隅
        if (nd_local_any<Accel, Isect, Inst>(S, tr.accel, obj, RayOrg{o, uint2(h.inst, h.tri)}, d, rho TM_ARG(tr.tm))) { sum -= 1.0f; continue; }
        float best = 1.1f * r;
#ifdef MB
        ray qr(o + d * rho, -n, 0.0f, best);
        uint2 id;
        float2 qb;
        float qt;
        if (nd_next<Isect, Inst>(S, tr.accel, obj, qr, tr.tm, id, qb, qt)) best = min(best, qt);
#else
        typename NdQuery<Isect>::Q q(ray(o + d * rho, -n, 0.0f, best), tr.accel, pr);
        while (q.next()) {
            if (q.get_candidate_intersection_type() != intersection_type::triangle) continue;
            uint2 raw = nd_q_raw(q);
            uint2 id = Inst ? resolve_hit(S, raw.x, raw.y) : raw;
            if (obj_of(S, id.x, id.y) == obj) best = min(best, q.get_candidate_triangle_distance());
        }
#endif
        sum += (best - up) / r;
    }
    return 0.25f * sum;
}

// 中を歩いて同じオブジェクトの面から出るまで追う。P 入口の点, P0 歩き始める点（少し中）, N 入口の法線（外向き）,
// self 入口の三角形, D 入口で屈折した向き。thr は入口の重みを掛けた値を受け取り、出口までの重みにして返す。
// 出口に着いたら true と、その三角形・重心座標・出ていく向き
template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) bool sss_walk(constant Scene& S, Accel accel, thread Sampler& sp, uint obj, float3 P, RayOrg P0, float3 N,
                     float3 D, float3 albedo, float3 radius, float g, float ior, uint method, thread float3& thr,
                     thread uint2& xid, thread float2& xb, thread float3& xd) {
    // 半径が小さすぎる成分は使わない
    thr = select(thr, float3(0.0f), radius < 1e-8f);
    // 半径の調整（bssrdf_setup_radius）
    if (method == 4u) {
        radius *= 0.25f * INV_PI;
    } else if (method == 2u) {
        float inv_eta = 1.0f / ior;
        float F_dr = inv_eta * (-1.440f * inv_eta + 0.710f) + 0.668f + 0.0636f * ior;
        float fa = (4.0f / 3.0f) * (1.0f + F_dr) / (1.0f - F_dr);
        float3 ap = float3(dipole_alpha_prime(albedo.x, fa), dipole_alpha_prime(albedo.y, fa), dipole_alpha_prime(albedo.z, fa));
        radius *= sqrt(3.0f * (1.0f - ap));
    }
    // 係数（ランダムウォークは Van de Hulst の対応。肌と従来は多項式の対応で、異方性が負のときだけ Van de Hulst）
    float3 sigma_t, alpha;
    if (method == 1u || g < 0.0f) {
        float3 c = albedo;
        float3 sq = 4.20863f * c - sqrt(9.59217f + 41.6808f * c + 17.7126f * c * c) + 4.09712f;
        float3 s2 = sq * sq;
        float3 den = 1.0f - g * s2;
        alpha = select((1.0f - s2) / den, float3(0.0f), den == 0.0f);
        alpha = clamp(alpha, 0.0f, 0.999999f);
        sigma_t = 1.0f / max(radius, 1e-16f);
    } else {
        for (int i = 0; i < 3; i++) {
            float st, al;
            sss_remap_legacy(albedo[i], radius[i], g, st, al);
            sigma_t[i] = st;
            alpha[i] = al;
        }
    }
    // 入口の重みにはアルベドが入っているので割る（散乱のたびに掛かる）
    thr = select(thr / albedo, float3(0.0f), albedo <= 0.0f);
    // アルベドが小さいと拡散の長さが 1 になって位相関数が発散するので、α を上げて重みを下げる
    for (int i = 0; i < 3; i++) {
        if (alpha[i] < 0.2f) { thr[i] *= alpha[i] / 0.2f; alpha[i] = 0.2f; }
    }
    float3 sigma_s = sigma_t * alpha;
    float amax = max3(alpha);
    float dl = 1.0f / sqrt(1.0f - pow(amax, 2.44294f - 0.0215813f * amax + 0.578637f / amax));
    if (dl == 1.0f || !isfinite(dl)) return false;
    float phase_log = log((dl + 1.0f) / (dl - 1.0f));
    float gf_org = 1.0f - max(0.5f, pow(abs(g), 0.125f));
    float3 ss_star = sigma_s * (1.0f - g);
    float3 st_star = sigma_t - sigma_s + ss_star;

    bool hit = false, have_opp = false;
    float opp_d = 0.0f;
    float3 pos = P0.p, dir = D;
    for (uint b = 0; b < 256u; b++) {
        // 10 回より後は異方性を等方に置き換える（similarity relation）
        float gg = g, gf = gf_org;
        float3 st = sigma_t, ss = sigma_s;
        if (b > 9u) { gg = 0.0f; gf = 0.75f; st = st_star; ss = ss_star; }
        // 色の成分を選ぶ（バランスヒューリスティックで合わせる）
        float2 r1 = sp.next();
        float3 wts = abs(thr * alpha);
        float sw = wts.x + wts.y + wts.z;
        float3 cpdf = sw > 0.0f ? wts / sw : float3(1.0f / 3.0f);
        int ch = r1.x < cpdf.x ? 0 : (r1.x < cpdf.x + cpdf.y ? 1 : 2);
        float sst = st[ch];
        float back_frac = 0.0f, fwd_pf = 0.0f, fwd_str = 1.0f, back_pf = 0.0f, back_str = 1.0f;
        if (b > 0u) {
            // 向き: Dwivedi の誘導（入口の面へ戻りやすく）と通常の位相関数を混ぜる
            float2 r2 = sp.next();
            float2 r3 = sp.next();
            bool guided = r2.x < gf;
            bool gback = false;
            if (have_opp) {
                // 反対側の面が近ければ、そちらへ向かう誘導も混ぜる
                float x = clamp(dot(pos - P, -N), 0.0f, opp_d);
                back_frac = 1.0f / (1.0f + exp((opp_d - 2.0f * x) / dl));
                gback = r2.y < back_frac;
            }
            float cos_t;
            float3 nd;
            if (guided) {
                cos_t = dl - (dl + 1.0f) * exp(-r3.x * phase_log);
                if (gback) cos_t = -cos_t;
                float sin_t = sqrt(max(0.0f, 1.0f - cos_t * cos_t));
                float phi = 2.0f * PI * r3.y;
                float3 t2, b2;
                make_frame(N, t2, b2);
                nd = t2 * (sin_t * cos(phi)) + b2 * (sin_t * sin(phi)) + N * cos_t;
            } else {
                nd = sample_hg(dir, gg, r3);
                cos_t = dot(nd, N);
            }
            float hgp = hg_phase(dot(dir, nd), gg);
            dir = nd;
            fwd_pf = (0.5f * INV_PI) / ((dl - cos_t) * phase_log) / hgp;
            back_pf = (0.5f * INV_PI) / ((dl + cos_t) * phase_log) / hgp;
            fwd_str = 1.0f - cos_t / dl;
            back_str = 1.0f + cos_t / dl;
            if (guided) sst *= gback ? back_str : fwd_str;
        }
        // 距離
        float t = -log(max(1.0f - r1.y, 1e-30f)) / sst;
        // 最初の 1 歩では、反対側の面が近いかも調べる（平均自由行程の 10 倍まで）
        float tmax = b == 0u ? max(t, 10.0f / min(st.x, min(st.y, st.z))) : t;
        float th;
        uint2 hid;
        float2 hb;
        hit = sss_isect<Accel, Isect, Inst>(S, accel, obj, pos, dir, tmax, b == 0u ? P0.self : NO_TRI, th, hid, hb TM_ARG(sp.tm));
        if (hit) { tmax = th; xid = hid; xb = hb; }
        if (b == 0u) {
            if (hit) { have_opp = true; opp_d = dot(pos + tmax * dir - P, -N); }
            hit = tmax < t;
        }
        if (hit) t = tmax;
        pos += t * dir;
        float3 T = exp(-st * t);
        float3 pdfv = hit ? T : st * T;
        if (b > 0u) {
            float3 Tf = exp(-fwd_str * st * t);
            float3 gp = hit ? Tf : fwd_str * st * Tf;
            if (have_opp) {
                float3 Tb = exp(-back_str * st * t);
                float3 bp = hit ? Tb : back_str * st * Tb;
                gp = mix(gp * fwd_pf, bp * back_pf, back_frac);
            } else {
                gp *= fwd_pf;
            }
            pdfv = mix(pdfv, gp, gf);
        }
        thr *= (hit ? T : ss * T) / dot(cpdf, pdfv);
        if (hit) break;
        if (max3(thr) < 1e-6f) break;
    }
    if (!hit || !all(isfinite(thr))) return false;
    xd = dir;
    return true;
}

// Christensen-Burley（Cycles の subsurface_disk.h）: 入口のまわりの円盤から探り光線を飛ばし、同じオブジェクトの面を出口にする
inline float burley_root(float xi) {
    float r = xi <= 0.9f ? exp(xi * xi * 2.4f) - 1.0f : 15.0f;
    for (int i = 0; i < 10; i++) {
        float e3 = exp(-r / 3.0f);
        float e = e3 * e3 * e3;
        float f = 1.0f - 0.25f * e - 0.75f * e3 - xi;
        float fp = 0.25f * e + 0.25f * e3;
        if (abs(f) < 1e-6f || fp == 0.0f) break;
        r = max(r - f / fp, 0.0f);
    }
    return r;
}
inline float burley_pdf(float d, float r) {
    if (r == 0.0f || d <= 0.0f || r >= 16.0f * d) return 0.0f;
    float e3 = exp(-r / (3.0f * d));
    float e = e3 * e3 * e3;
    return (e + e3) / (4.0f * d) * (1.0f / 0.9963790093708328f);
}
inline float3 burley_eval3(float3 radius, float r) {
    return float3(burley_pdf(radius.x, r), burley_pdf(radius.y, r), burley_pdf(radius.z, r));
}

template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) bool sss_disk(constant Scene& S, Accel accel, thread Sampler& sp, uint obj, float3 P,
                                        float3 Ng, bool backfacing, float3 radius, thread float3& thr,
                                        thread uint2& xid, thread float2& xb, thread float3& xd) {
    radius = select(radius * (0.25f * INV_PI), float3(0.0f), radius < 1e-8f);
    float nch = float(radius.x > 0.0f) + float(radius.y > 0.0f) + float(radius.z > 0.0f);
    if (nch == 0.0f) return false;
    float2 rd = sp.next();
    // 円盤の向き: 法線・接線・従法線のどれかを選ぶ
    float3 dN = Ng, dT, dB;
    make_frame(dN, dT, dB);
    float pN, pT, pB;
    if (rd.y < 0.5f) {
        pN = 0.5f; pT = 0.25f; pB = 0.25f; rd.y *= 2.0f;
    } else if (rd.y < 0.75f) {
        float3 tmp = dN; dN = dT; dT = tmp;
        pN = 0.25f; pT = 0.5f; pB = 0.25f; rd.y = (rd.y - 0.5f) * 4.0f;
    } else {
        float3 tmp = dN; dN = dB; dB = tmp;
        pN = 0.25f; pT = 0.25f; pB = 0.5f; rd.y = (rd.y - 0.75f) * 4.0f;
    }
    // 半径を 1 つの成分の分布で選ぶ
    float xi = rd.x * nch;
    float sr = 0.0f, acc = 0.0f;
    for (int c = 0; c < 3; c++) {
        if (radius[c] > 0.0f) {
            if (xi < acc + 1.0f) { xi -= acc; sr = radius[c]; break; }
            acc += 1.0f;
        }
    }
    if (sr <= 0.0f) return false;
    float Rm = 16.0f * sr;
    float disk_r = burley_root(xi * 0.9963790093708328f) * sr;
    float hgt = sqrt(max(Rm * Rm - disk_r * disk_r, 0.0f));
    float phi = 2.0f * PI * rd.y;
    float3 o = P + dN * hgt + dT * (disk_r * cos(phi)) + dB * (disk_r * sin(phi));
    float3 d = -dN;
    float tmax = 2.0f * hgt;
    float3 e = burley_eval3(radius, disk_r);
    float pdf_disk = (e.x + e.y + e.z) / nch;
    if (!(pdf_disk > 0.0f)) return false;
    // 探り光線に沿った同じオブジェクトの面（近い順に 8 つまで）を重みに比例して 1 つ選ぶ
    float ur = sp.next().x;
    Isect is;
    is.assume_geometry_type(geometry_type::triangle);
    is.force_opacity(forced_opacity::opaque);
    is.accept_any_intersection(false);
    float3 ws[8];
    uint2 ids[8];
    float2 bs[8];
    float3 ngs[8];
    uint nh = 0;
    float sum = 0.0f;
    ray r(o, d, 0.0f, tmax);
    for (uint k = 0; k < 16u && nh < 8u && r.min_distance < tmax; k++) {
        auto res = is.intersect(r, accel TM_RAY(sp.tm));
        if (res.type == intersection_type::none) break;
        uint2 hid = hit_id<Inst>(S, res);
        if (obj_of(S, hid.x, hid.y) == obj) {
            Hit hh = make_hit<Inst>(S, hid.x, hid.y, res.triangle_barycentric_coord TM_ARG(sp.tm));
            float3 hn = backfacing ? -hh.ng : hh.ng;
            float qN = pN * abs(dot(dN, hn)), qT = pT * abs(dot(dT, hn)), qB = pB * abs(dot(dB, hn));
            float w = qN / max(qN * qN + qT * qT + qB * qB, 1e-30f);
            float3 wt = burley_eval3(radius, length(hh.p - P)) / pdf_disk * w;
            ws[nh] = wt; ids[nh] = hid; bs[nh] = res.triangle_barycentric_coord; ngs[nh] = hn;
            sum += (abs(wt.x) + abs(wt.y) + abs(wt.z)) / 3.0f;
            nh++;
        }
        r.min_distance = t_after(res.distance);
    }
    if (nh == 0u || !(sum > 0.0f)) return false;
    float rs = ur * sum, part = 0.0f;
    for (uint i = 0; i < nh; i++) {
        float sw = (abs(ws[i].x) + abs(ws[i].y) + abs(ws[i].z)) / 3.0f;
        if (rs < part + sw || i == nh - 1u) {
            if (!(sw > 0.0f)) return false;
            thr *= ws[i] * sum / sw;
            xid = ids[i]; xb = bs[i]; xd = ngs[i];
            return all(isfinite(thr));
        }
        part += sw;
    }
    return false;
}

// 本体。Accel / Isect は BLAS を直接たどる版とインスタンス AS 版の 2 通り

// ---------------------------------------------------------------------------
// コースティクスの光子（段階 22）
// 光源から鏡・ガラス（マテリアルの reg1.w = 1）だけを通って最初の拡散面（それ以外の面）に届いた光子を
// ハッシュの格子に入れ、カメラのパスが最初の拡散面で半径 r の中の光子を集める（Knaus-Zwicker の
// 漸進的な光子マップ。サンプルごとに光子を飛ばし直して半径を縮める）。
// 二重に数えないよう、集めた後のパスが鏡・ガラスだけを通って光源・環境に届いた光は足さない
// ---------------------------------------------------------------------------
struct Photon {
    packed_float3 p;
    uint next;          // 同じ升の次の光子（0xffffffff = 終わり）
    packed_float3 flux; // 光束（W。1 パスの光子の数で割ってある）
    uint wi;            // 光の来た向き（八面体 16+16 bit）
    uint n;             // 届いた側の幾何法線
};

inline uint oct_encode(float3 v) {
    v /= abs(v.x) + abs(v.y) + abs(v.z);
    float2 e = v.z >= 0.0f ? v.xy : (1.0f - abs(v.yx)) * select(float2(-1.0f), float2(1.0f), v.xy >= 0.0f);
    uint2 q = uint2(clamp(e * 0.5f + 0.5f, 0.0f, 1.0f) * 65535.0f + 0.5f);
    return q.x | (q.y << 16);
}
inline float3 oct_decode(uint u) {
    float2 e = float2(float(u & 0xffffu), float(u >> 16)) * (2.0f / 65535.0f) - 1.0f;
    float3 v = float3(e, 1.0f - abs(e.x) - abs(e.y));
    if (v.z < 0.0f) v.xy = (1.0f - abs(v.yx)) * select(float2(-1.0f), float2(1.0f), v.xy >= 0.0f);
    return normalize(v);
}
inline int3 ph_cell(constant Uniforms& U, float3 p) { return int3(floor(p * U.ph.y)); }
inline uint ph_hash(constant Uniforms& U, int3 c) {
    return hash_u(uint(c.x) * 73856093u ^ uint(c.y) * 19349663u ^ uint(c.z) * 83492791u) & U.ph_i.y;
}

// 水たまり（段階 42）の点は、鏡のような水面と、下の濡れた地面の 2 つの面の重なり（段階 91）。どちらか 1 つを確率で選んで、
// 選んだ方だけの面として扱う。水面なら鏡・ガラス、地面なら拡散面とみなせるので、光子とカメラのパスで数え方がそろう。
// 水面とみなすのは、光源を選んでもほとんど当たらないほどなめらかな膜だけ（smooth_only と同じ境目。粗い膜はパスで描ける）
inline bool ph_is_film(Surf sf) { return FC_NURE && (sf.flags & SF_NURE) != 0u && sf.film_t > 0.0f && sf.coat_alpha < 0.002f; }
// 水面すれすれに来た光が、波紋で高く返るとき、光子の重み（下の余弦の比）は大きくなり、1 個の光子が丸い点になって残る。
// 比が 10 を超える反射は光子では数えず、カメラのパスで数える。ng: 幾何法線, wl: 光の来る向き, wc: カメラの側の向き
inline bool ph_film_ok(float3 ng, float3 wl, float3 wc) { return abs(dot(wl, ng)) >= 0.1f * abs(dot(wc, ng)); }
// 選ばなかった方のローブを消す（選ぶ確率の逆数は、呼ぶ側で重みに掛ける）
inline void ph_pick(thread BsdfCtx& bc, bool film) {
    float k = film ? bc.p[L_COAT] : 1.0f - bc.p[L_COAT];
    for (int i = 0; i < 7; i++) bc.p[i] = (i == L_COAT) == film ? bc.p[i] / k : 0.0f;
}

// 最初の拡散面で光子を集める: Σ f(wo, wi_p)·Φ_p / (πr²)。bsdf_eval は f·cos（シェーディング法線）を返すので、
// 光束を測った面（幾何法線）の cos で割る
inline float3 ph_gather(constant Uniforms& U, device const Photon* map, device const uint* heads, float3 p,
                        thread const BsdfCtx& bc, Surf sf, float3 wo) {
    float r2 = U.ph.x * U.ph.x;
    int3 c0 = int3(floor(p * U.ph.y - 0.5f));   // 半径 r の球が触れる 2×2×2 の升（升の大きさは 2r）
    float3 sum = 0.0f;
    uint budget = 1u << 16;
    for (int k = 0; k < 8; k++) {
        int3 c = c0 + int3(k & 1, (k >> 1) & 1, k >> 2);
        uint i = heads[1u + ph_hash(U, c)];
        while (i != 0xffffffffu && budget > 0u) {
            budget--;
            Photon P = map[i];
            i = P.next;
            float3 q = float3(P.p);
            if (any(ph_cell(U, q) != c)) continue;   // ハッシュが同じ別の升（2 度数えない）
            float3 dv = q - p;
            if (dot(dv, dv) > r2) continue;
            if (abs(dot(oct_decode(P.n), bc.ng)) < 0.7f) continue;   // 向きの違う面（角の向こう）の光子
            float3 wi = oct_decode(P.wi);
            float pb;
            float3 fc = bsdf_eval(bc, sf, wo, wi, pb);
            sum += fc * float3(P.flux) / max(abs(dot(wi, bc.ng)), 1e-2f);
        }
    }
    return sum * U.ph.z;
}

// 一日を一度に描くとき（段階 95）の光子の印: ハッシュの表の後ろ（U.day.y 番から）に、光子ごとに 2 つ並べる。
// [光の組（1〜K 時刻ごとの太陽, K + 1 時刻によらない光, 0 空）][空のとき、光の来た元の向き（八面体）]。
// 空の光子は、空の色を掛けずに置き、集めるときに時刻ごとの空を引いて掛けるので、1 個の光子がすべての時刻で使える。
// 印の後ろ（U.day.z 番から）には、時刻ごとの半径の 2 乗（一番大きい時刻に対する比）を置く。半径は 1 枚ずつ描くときと同じになる
inline float3 ph_gather_day(constant Scene& S, constant Uniforms& U, device const Photon* map, device const uint* heads, thread const LgOut& lg,
                            float3 p, thread const BsdfCtx& bc, Surf sf, float3 wo, float3 thr) {
    float r2 = U.ph.x * U.ph.x;
    int3 c0 = int3(floor(p * U.ph.y - 0.5f));
    float3 dl[DAY_MAX + 1u];
    for (uint k = 0; k <= DAY_MAX; k++) dl[k] = 0.0f;
    device const float* rk = (device const float*)(heads + U.day.z);
    uint budget = 1u << 16;
    for (int k = 0; k < 8; k++) {
        int3 c = c0 + int3(k & 1, (k >> 1) & 1, k >> 2);
        uint i = heads[1u + ph_hash(U, c)];
        while (i != 0xffffffffu && budget > 0u) {
            budget--;
            Photon P = map[i];
            device const uint* tag = heads + U.day.y + 2u * i;
            i = P.next;
            float3 q = float3(P.p);
            if (any(ph_cell(U, q) != c)) continue;
            float3 dv = q - p;
            float d2 = dot(dv, dv);
            uint g = tag[0];
            bool one = g - 1u < U.day.x;
            if (d2 > (one ? r2 * rk[g - 1u] : r2)) continue;
            if (abs(dot(oct_decode(P.n), bc.ng)) < 0.7f) continue;
            float3 wi = oct_decode(P.wi);
            float pb;
            float3 v = bsdf_eval(bc, sf, wo, wi, pb) * float3(P.flux) / max(abs(dot(wi, bc.ng)), 1e-2f);
            if (one) {
                dl[g - 1u] += v;
            } else if (g != 0u) {
                // 時刻によらない光は、一番大きい半径で 1 度だけ数える
                dl[U.day.x] += v;
            } else {
                DayAt a = day_at(oct_decode(tag[1]));
                for (uint j = 0; j < U.day.x; j++) {
                    if (d2 <= r2 * rk[j]) dl[j] += v * day_sky(S, a, j);
                }
            }
        }
    }
    float3 sum = 0.0f;
    for (uint k = 0; k <= U.day.x; k++) {
        float3 v = thr * dl[k] * (U.ph.z / (k < U.day.x ? rk[k] : 1.0f));
        lg.add(k + 1u, v);
        sum += v;
    }
    return sum;
}

// ---------------------------------------------------------------------------
// 光の来る向きの学習（段階 43）
// ---------------------------------------------------------------------------
// 空間を升目（と面の向き 6 通り）に分け、升目ごとに、全部の向きを同じ立体角の 16 × 16 の枠に分けた表を持つ。表には、
// その向きへ進んだパスが持ち帰った光（BSDF・余弦・MIS の重みを含む）の 2 乗を積み、平方根に比例した確率で次の向きを選ぶ
constant uint GD_N = 16u;
constant uint GD_B = GD_N * GD_N;
constant uint GD_L = GD_B + 4u;        // 光源の調べ方ごとの値の始まり（段階 52）: 0 環境, 1 障子越し, 2 発光面かライトツリー, 3〜10 ライト
constant uint GD_LN = 12u;
constant uint GD_STRIDE = GD_L + GD_LN;   // 積む表: [枠 256][向きの数][着いた数][光の和][光の 2 乗の和]、選ぶ表: [確からしさ][累積 256][光の平均][2 乗平均の平方根]
constant uint GD_NONE = 0xffffffffu;
constant float GD_QMIN = 0.1f;          // 光源を調べる確率の下限（段階 52）

// 反射した点の覚え書き: 升目・選んだ向きの枠（GD_NONE = 向きは選ばなかった）・面に着いたときの重みとそれまでの光（打ち切り用）・
// 向きを選ぶ前の重みとそれまでの光・選んだ pdf
struct GdRec { uint slot, bin; float thr0, L0, thr1, L1, pdf; };

// 全部の向き → 単位正方形（面積の割合が立体角の割合になる、正八面体の展開）
inline float2 gd_square(float3 d) {
    float3 a = abs(d);
    float r = sqrt(max(1.0f - a.z, 0.0f));
    float ph = a.x + a.y > 0.0f ? atan2(a.y, a.x) * (2.0f * INV_PI) : 0.0f;
    float2 q = float2(r - ph * r, ph * r);
    if (d.z < 0.0f) q = 1.0f - q.yx;
    q = float2(d.x < 0.0f ? -q.x : q.x, d.y < 0.0f ? -q.y : q.y);
    return clamp(q * 0.5f + 0.5f, 0.0f, 0.9999999f);
}
inline float3 gd_dir(float2 s) {
    float2 q = s * 2.0f - 1.0f, a = abs(q);
    float sd = 1.0f - (a.x + a.y);
    float r = 1.0f - abs(sd);
    float ph = r > 0.0f ? ((a.y - a.x) / r + 1.0f) * (0.25f * PI) : 0.0f;
    float z = 1.0f - r * r, k = r * sqrt(max(2.0f - r * r, 0.0f));
    float2 c = float2(cos(ph), sin(ph)) * k;
    return normalize(float3(q.x < 0.0f ? -c.x : c.x, q.y < 0.0f ? -c.y : c.y, sd < 0.0f ? -z : z));
}
inline uint gd_bin(float3 d) {
    uint2 b = min(uint2(gd_square(d) * float(GD_N)), GD_N - 1u);
    return b.y * GD_N + b.x;
}

// 点 p（面の法線 n）の升目の表の番号。升目の大きさはカメラからの距離に比例する 2 の累乗で、境目が見えないよう、点を
// 升目の半分までずらして引く。なければ（学習中なら）場所を取る
inline uint gd_slot(constant Uniforms& U, device atomic_uint* keys, float3 p, float3 n, float2 u) {
    int lv = int(floor(log2(max(length(p - U.cam_pos.xyz) * U.gd.y, 1e-4f))));
    float s = exp2(float(lv));
    float3 t, b;
    make_frame(n, t, b);
    int3 c = int3(floor((p + n * (0.3f * s) + t * ((u.x - 0.5f) * s) + b * ((u.y - 0.5f) * s)) / s));
    float3 a = abs(n);
    uint ax = a.x >= a.y && a.x >= a.z ? (n.x < 0.0f ? 1u : 0u) : a.y >= a.z ? (n.y < 0.0f ? 3u : 2u) : (n.z < 0.0f ? 5u : 4u);
    uint h = hash_u(uint(c.x) * 0x9e3779b1u ^ hash_u(uint(c.y) * 0x85ebca6bu ^ hash_u(uint(c.z) * 0xc2b2ae35u ^ (ax + uint(lv + 64) * 8u))));
    uint key = max(hash_u(h ^ (uint(c.x) + uint(c.y) * 1619u + uint(c.z) * 31337u)), 1u);
    for (uint i = 0; i < 8u; i++) {
        uint k = (h + i) & U.gd_i.x;
        uint v = atomic_load_explicit(&keys[k], memory_order_relaxed);
        if (v == key) return k;
        if (v == 0u) {
            if (U.gd_i.y == 0u) return GD_NONE;
            uint e = 0u;
            while (!atomic_compare_exchange_weak_explicit(&keys[k], &e, key, memory_order_relaxed, memory_order_relaxed) && e == 0u) {}
            if (e == 0u || e == key) return k;
        }
    }
    return GD_NONE;
}
// 学習した分布で w を選ぶ pdf（立体角）
inline float gd_pdf(device const float* cdf, uint slot, float3 w) {
    uint b = gd_bin(w);
    device const float* c = cdf + slot * GD_STRIDE;
    return (c[b + 1u] - (b > 0u ? c[b] : 0.0f)) * (float(GD_B) * 0.25f * INV_PI);
}
inline float3 gd_sample(device const float* cdf, uint slot, float2 u) {
    device const float* c = cdf + slot * GD_STRIDE + 1u;
    uint lo = 0u, hi = GD_B - 1u;
    while (lo < hi) {
        uint m = (lo + hi) >> 1;
        if (u.x < c[m]) hi = m; else lo = m + 1u;
    }
    float c0 = lo > 0u ? c[lo - 1u] : 0.0f;
    float fx = clamp((u.x - c0) / max(c[lo] - c0, 1e-20f), 0.0f, 0.99999f);
    return gd_dir((float2(float(lo % GD_N), float(lo / GD_N)) + float2(fx, u.y)) / float(GD_N));
}
// BSDF の pdf pb に、学習した分布を割合 g で混ぜた pdf（g = 0 なら pb のまま）
inline float gd_mix(device const float* cdf, uint slot, float g, float3 w, float pb) {
    return FC_GUIDE && g > 0.0f ? mix(pb, gd_pdf(cdf, slot, w), g) : pb;
}

// この面で、学習した分布を混ぜる割合: 拡散の割合が大きい面ほど多く（鏡・サブサーフェスでは使わない）
inline float gd_frac(constant Uniforms& U, device const float* cdf, uint slot, thread const BsdfCtx& bc, thread const Surf& sf, bool smooth_only) {
    if (slot == GD_NONE || U.gd_i.z == 0u || smooth_only || bc.p[L_SSS] > 0.0f) return 0.0f;
    float pd = (sf.flags & SF_IGUSA) != 0u ? 1.0f : (bc.p[L_DIFFUSE] + bc.p[L_SHEEN]) * (1.0f - bc.mp);
    return pd > 0.05f ? U.gd.x * pd * cdf[slot * GD_STRIDE] : 0.0f;
}

// 光源の調べ方 s を行う確率（段階 52）: この升目で、重み 1 あたりに持ち帰った光の 2 乗平均の平方根（遮られたときは 0 として
// 数える）と、いまの重みから、絵に効く大きさに比例させる。まだ分からなければ 1
inline float gd_nee(constant Uniforms& U, device const float* cdf, uint slot, uint s, float3 thr, float I) {
    if (!FC_GUIDE || slot == GD_NONE || U.gd_i.z == 0u || !(I > 0.0f)) return 1.0f;
    return clamp(U.gd.w * (thr.x + thr.y + thr.z) / 3.0f * cdf[slot * GD_STRIDE + GD_L + s] / I, GD_QMIN, 1.0f);
}
// 光源を調べて持ち帰った光 c（重み thr と 1/q 込み）を覚える
inline void gd_nee_add(device atomic_float* acc, uint slot, uint s, float3 thr, float3 c, float q) {
    float t = thr.x + thr.y + thr.z, x = t > 0.0f ? (c.x + c.y + c.z) * q / t : 0.0f;
    float v = min(x * x / q, 1e12f);
    if (v > 0.0f && isfinite(v)) atomic_fetch_add_explicit(&acc[slot * GD_STRIDE + GD_L + s], v, memory_order_relaxed);
}

// 積んだ表から、選ぶ表を作る（サンプルの数が 1, 2, 4, 8… になるたび）。U.gd_i.w = 1 なら全部を空にする
kernel void guide_build(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                        device uint* keys [[buffer(15)]], device float* acc [[buffer(16)]], device float* cdf [[buffer(17)]]) {
    device float* a = acc + id * GD_STRIDE;
    device float* c = cdf + id * GD_STRIDE;
    if (U.gd_i.w != 0u) {
        keys[id] = 0u;
        for (uint i = 0; i < GD_STRIDE; i++) a[i] = 0.0f;
        for (uint i = 0; i < GD_STRIDE; i++) c[i] = i < GD_L ? 0.0f : 1e30f;
        return;
    }
    c[0] = 0.0f;
    c[GD_B + 1u] = 0.0f;
    c[GD_B + 2u] = 0.0f;
    if (keys[id] != 0u && a[GD_B + 1u] >= 16.0f) {
        c[GD_B + 1u] = a[GD_B + 2u] / a[GD_B + 1u];
        c[GD_B + 2u] = sqrt(a[GD_B + 3u] / a[GD_B + 1u]);
        if (a[GD_B + 1u] >= 64.0f) {
            for (uint i = GD_L; i < GD_STRIDE; i++) c[i] = sqrt(a[i] / a[GD_B + 1u]);
        }
    }
    float n = a[GD_B];
    if (keys[id] == 0u || n < 8.0f) return;
    float q[GD_B];
    float sum = 0.0f;
    for (uint i = 0; i < GD_B; i++) { q[i] = sqrt(max(a[i], 0.0f)); sum += q[i]; }
    if (!(sum > 0.0f) || !isfinite(sum)) return;
    // サンプルの少ない枠のむらを、隣へ少しにじませてならす
    float acc1 = 0.0f;
    for (uint i = 0; i < GD_B; i++) {
        uint x = i % GD_N, y = i / GD_N;
        float nb = q[x > 0u ? i - 1u : i] + q[x < GD_N - 1u ? i + 1u : i] + q[y > 0u ? i - GD_N : i] + q[y < GD_N - 1u ? i + GD_N : i];
        acc1 += (0.6f * q[i] + 0.1f * nb) / sum + 0.02f / float(GD_B);
        c[i + 1u] = acc1;
    }
    for (uint i = 1; i <= GD_B; i++) c[i] /= acc1;
    c[GD_B] = 1.0f;
    c[0] = n / (n + 128.0f);
}

// 障子越しの光（段階 31）: セル C の上の点 y（セルの中の重心座標 cu・cv、x から向き yw・距離 yd）から x の向きへ出る、
// 空・太陽の光の光源サンプリング 1 回ぶんの見積もり（y の面の BSDF の重み・MIS 込み）。
// 一日を一度に描くとき（段階 92）は、時刻ごとの分を dl[0..K)、時刻によらない光を dl[K] に入れる
// （noinline にして本体のカーネルの外に出すと 1 割遅かった）
template <typename Accel, typename Isect, bool Inst>
inline float3 tl_far(constant Scene& S, constant Uniforms& U, Accel accel, GTlCell C, float cu, float cv,
                     float3 yw, float yd, float2 ue2, float2 ul2, uint bounce, uint nd, uint ng, uint ntr, uint nt,
                     bool wl_on, Wl wl, device atomic_uint* gd_keys, device const float* gd_cdf, thread float3* dl TM_PARAM) {
    uint yi = as_type<uint>(C.v0.w), yt = as_type<uint>(C.v1.w);
    // y の面（障子）: 当たったときと同じように面を作り、x へ向かう向きを wo にする
    INST_REF(YI, S, yi, tm);
    device const GMesh& YM = S.meshes[YI.info.x];
    float3 y0 = xf_point<Inst>(YI, VPOS(YM, 3 * yt, tm));
    float3 y1 = xf_point<Inst>(YI, VPOS(YM, 3 * yt + 1, tm));
    float3 y2 = xf_point<Inst>(YI, VPOS(YM, 3 * yt + 2, tm));
    float3 ypos = C.v0.xyz * (1.0f - cu - cv) + C.v1.xyz * cu + C.v2.xyz * cv;
    Hit hy = make_hit<Inst>(S, yi, yt, tri_bary(y0, y1, y2, ypos) TM_ARG(tm));
    PathInfo piy = pi_fog(4u | 32u, bounce + 1u, nd + 1u, ng, ntr, nt);
    piy.path = 4u | 32u;
    piy.ray_length = yd;
    float uly = FC_MIX && S.mats[hy.mat].mix.y > 0u ? ul2.x : 0.5f;
    NoTrace ntr_y;
    Surf sy = eval_surface<Inst>(S, U, hy, -yw, piy, uly, ntr_y);
    if (wl_on) wl_surf(sy, wl);
    apply_normal_map(S, hy);
    BsdfCtx by = bsdf_setup(sy, hy.ns, hy.nsm, hy.ng, -yw, S.bsdf_tab, wl.lam);
    float2 ty = float2(S.objects[obj_of(S, yi, yt)].pass.w, S.objects[obj_of(S, yi, yt)].gsub.w);
    by.term_f = ty.y;
    // 向きの学習（段階 43）: 当たった側（本体）がこの面で使うのと同じ混ぜ方で、MIS の重みを決める
    uint gsl = GD_NONE;
    float ggy = 0.0f;
    if (FC_GUIDE && U.gd.x > 0.0f) {
        uint rs = hash_u(as_type<uint>(ue2.x) ^ hash_u(as_type<uint>(ul2.y)));
        gsl = gd_slot(U, gd_keys, hy.p, by.ng, float2(float(rs >> 16), float(rs & 0xffffu)) * (1.0f / 65536.0f));
        ggy = gd_frac(U, gd_cdf, gsl, by, sy, false);
    }
    float pe2 = 0.0f;
    float3 wi2 = float3(0.0f, 0.0f, 1.0f);
    if (env_light_on(U)) wi2 = env_sample(S, U, ue2, pe2);
    float pb2;
    Pol py;
    if (FC_POL) { by.pol_on = sky_pol_on(U); by.pol = pol_zero(); }
    float3 fy = bsdf_eval(by, sy, -yw, wi2, pb2, -1, FC_POL ? &py : nullptr);
    pb2 = gd_mix(gd_cdf, gsl, ggy, wi2, pb2);
    if (!(sy.bsdf_w > 0.0f)) return 0.0f;
    RayOrg po = org_from(hy, by.ng), pi_ = org_from(hy, -by.ng);
    VolStack vs;
    TM_SET(vs.tm, tm);
    vs.n = 0u;
    vs.ku = 0.0f;
    vs.kf = 0.0f;
    vs.seed = 0u;
    if (FC_KUUKI && U.kuuki.x > 0.0f) {
        // 障子の外の光も、空気（段階 77）で弱まる（段階 96 で直した）
        float3 sr, sa;
        vs.ku = kuuki_sig(U, kuuki_lam(wl_on, wl.lam), sr, sa);
        if (FC_KIRI) vs.kf = U.kiri.x;
    }
    vs.thit = U.misc.x;
    float3 ly = 0.0f;
    if (pe2 > 0.0f && max3(fy) > 0.0f) {
        RayOrg o2 = shadow_org<Inst>(S, hy, by, ty.x, wi2, po, pi_);
        float3 vis2 = shadow<Accel, Isect, Inst>(S, U, accel, o2, wi2, INFINITY, vs);
        if (max3(vis2) > 0.0f) {
            if (day_on(U)) {
                float3 c = sy.bsdf_w * fy * vis2 * (power_heuristic(pe2, pb2) / pe2);
                DayAt a = day_at(wi2);
                DayWl w = day_wl(wl_on, wl);
                for (uint k = 0; k < U.day.x; k++) {
                    float3 v = c * day_env(S, U, wl_on, w, a, k);
                    if (sky_pol_on(U)) v *= max(1.0f + sky_pol(S, k, S.night[k] - 1.5f * PI, wi2, py, wl_on, wl), 0.0f);
                    dl[k] += v;
                }
            } else {
                float3 le = wl_env(S, U, wl_on, wl, wi2);
                if (FC_POL) le = env_pol(S, U, wl_on, wl, wi2, le, py);
                ly += fy * le * vis2 * (power_heuristic(pe2, pb2) / pe2);
            }
        }
    }
    // サン（Sun ランプ）と炎（段階 36。行灯の紙越しの光）: 本体の光源のループと同じ MIS の重み（光源を 1 つ選ぶ確率も入れた
    // pdf と BSDF の pdf）で、すべて数える。ライトツリーで選ぶときは、炎は本体の側だけで数える
    uint nlights = U.dims.w;
    bool lt_l = FC_LT && (U.lt.y & 1u) != 0u;
    float n_light_inv = nlights > light_all(U) && !lt_l ? 1.0f / float(nlights) : 1.0f;
    uint count = lt_l ? U.lt.z : nlights;
    for (uint k = 0; k < count; k++) {
        GLight Lt = S.lights[k];
        if (Lt.pos.w != 1.0f && !(FC_FLAME && Lt.pos.w >= 4.0f)) continue;
        LightSample ls;
        float2 ul = float2(fract(ue2.x + 0.6180340f * float(k + 1u)), fract(ue2.y + 0.7548777f * float(k + 1u)));
        if (!sample_light(S, Lt, hy.p, float3(0.0f), ul, ls)) continue;
        ls.Li = wl_lamp(S, U, wl_on, wl, Lt.ext.y, ls.bb, ls.Li);
        float pb;
        float3 f = bsdf_eval(by, sy, -yw, ls.wi, pb);
        pb = gd_mix(gd_cdf, gsl, ggy, ls.wi, pb);
        if (max3(f) <= 0.0f) continue;
        RayOrg o2 = shadow_org<Inst>(S, hy, by, ty.x, ls.wi, po, pi_);
        float3 vis2 = shadow<Accel, Isect, Inst>(S, U, accel, o2, ls.wi, ls.dist * 0.9999f, vs);
        if (max3(vis2) <= 0.0f) continue;
        if (day_on(U)) dl[Lt.ext.y - 1u] += sy.bsdf_w * f * ls.Li * vis2 * (ls.pdf == 0.0f ? 1.0f : power_heuristic(ls.pdf * n_light_inv, pb) / ls.pdf);
        else ly += ls.pdf == 0.0f ? f * ls.Li * vis2 : f * ls.Li * vis2 * power_heuristic(ls.pdf * n_light_inv, pb) / ls.pdf;
    }
    return sy.bsdf_w * ly;
}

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
    device float4* acc_data,
    device float4* acc_lg,
    device const Photon* ph_map,
    device const uint* ph_heads,
    device atomic_uint* gd_keys,
    device atomic_float* gd_acc,
    device const float* gd_cdf, device const float* lb_a, device const uint* act)
{
    // dims は描く窓の大きさ。カメラと乱数は全体（win.zw）の画素で決める（ボーダー描画でも同じ絵になる）
    uint WW = U.dims.x, WH = U.dims.y;
    if (FC_ADAPT && act[0] > 0u) {   // まだ描く 8×8 の升目だけが詰めてある。升目の番号 → 画素
        uint ti = (gid.y >> 3) * act[1] + (gid.x >> 3);
        if (ti >= act[0]) return;
        uint tc = act[2u + ti];
        gid = uint2(tc & 0xffffu, tc >> 16) * 8u + (gid & 7u);
    }
    if (gid.x >= WW || gid.y >= WH) return;
    uint pix = gid.y * WW + gid.x;
    LgOut lgo = {acc_lg, WW * WH, pix, U.pass.z, float3(0.0f), 0.0f};   // ライトグループのパス
    bool lg_on = FC_LG && U.pass.z > 0u;
    bool links = FC_LINKS && (U.lt.w & 8u) != 0u;   // ライトリンク・シャドウリンクがある
    uint2 fpx = gid + U.win.xy;
    uint W = U.win.z, H = U.win.w;
    uint fpix = fpx.y * W + fpx.x;

    // 1 回の呼び出しで、この画素の ns 個のサンプルを続けて描く（段階 52）。パスが終わったら、待たずにその場で次のサンプルを
    // 始める。GPU は 32 本ずつ足並みをそろえて動き、サンプルごとに分けると、一番長いパスが終わるまで残りが遊ぶため
    // （足す順番は同じなので、絵はビットまで変わらない）。PATH_END は「このパスはここまで」
    uint ns = max(U.tl.w, 1u), ks = 0u, guard = 256u;
    bool started = false;
    bool wl_on = FC_SPEC && U.tl.y != 0u;
    Isect isect;
    isect.assume_geometry_type(geometry_type::triangle);
    isect.force_opacity(forced_opacity::opaque);
    isect.accept_any_intersection(false);
    uint nlights = U.dims.w;
    bool lt_l = FC_LT && (U.lt.y & 1u) != 0u;   // 点・スポット・エリアはライトツリーで選ぶ（サンだけ全部サンプル）
    float n_light_inv = nlights > light_all(U) && !lt_l ? 1.0f / float(nlights) : 1.0f;
    float pix_k = 2.0f * length(U.cam_right.xyz) / float(W);
    bool ortho = U.cam_shift.z > 0.5f;
    bool film_transparent = FC_FILM && (U.pass.x & 1u) != 0u;
    bool data_on = FC_FILM && (U.pass.x & 2u) != 0u;
    bool ph_on = FC_PHOTON && U.ph_i.x > 0u;
    GdRec grec[8];
    bool gd_on = FC_GUIDE && U.gd.x > 0.0f;
    Sampler sp;
    Wl wl;
    float3 ro, rd;
    bool blocked;   // 猫目ボケで絞りの欠けた所を通った（このサンプルは光が届かない）
    float tmin;
    float3 L;
    float3 L_pt;        // カメラから直に見える蛍の光（段階 56）と雪のきらめき（段階 72）。デノイズで消さないように、別に数える
    VolStack vs;            // いま中にいるボリューム
    CAM_VARS
    float3 thr;
    float3 aov_albedo, aov_normal;
    float3 aov_thr;     // 鏡面・ガラスを通り抜けたぶんの色（デノイズ用の手がかりは最初の粗い面で取る）
    bool aov_done;
    float prev_pdf;      // 直前の BSDF pdf（0 = カメラレイ）
    float3 prev_n;       // 直前に反射した面の法線（透過のある面・ボリュームでは 0）
    float3 prev_p;       // 直前に反射した点（ライトツリーの MIS 用）
    bool prev_nee;       // 直前の点で光源サンプリングをした（鏡に近い面ではしない。段階 36 の炎だけが見る）
    bool prev_tl;       // 直前の点で障子越しの光を選んだ（段階 31。ここで当たった障子の環境光の MIS の相手）
    uint prev_recv;       // 直前に反射した面の受け手のライトセット（ライトリンク。64 = 絞らない）
    float min_pdf;      // ここまでの最小 BSDF pdf（Filter Glossy 用）
    uint bounce, nd, ng, nt, ntr;
    bool last_transp;   // 直前にアルファで通り抜けた（ロシアンルーレットの下限を透明バウンスで数える）
    bool term_after;
    bool term_next;
    uint term;   // デバッグ: パスが終わった理由
    uint pflags;
    float path_len;
    float3 lam_one;   // レンズの色収差（段階 108）: 分散のあるガラスに当たって波長を 1 本にしぼるときに掛ける重み
    float lambda; // 分光: 分散のある面（とレンズ）で選んだ波長（nm。0 = まだ RGB のまま）
    bool after_scatter; // 霧・ボリュームの中で散乱してから、まだ面で反射していない
    bool env_hit;       // その続きで、空へ抜けたら空の光を数える（空気で散った後。段階 101）
    bool kq_skip;       // 光柱の板で返してから、まだ面で反射していない（発光面は kouchu_direct で数えたので、当たっても数えない）
    uint vb;            // ボリュームの中で散乱した回数
    bool vol_term;  // 散乱の上限を超えて散乱した: この先はボリュームの発光だけを拾って、次の面で終える（Cycles と同じ）
    float alpha_out;     // 透過フィルムで背景が見えたら 0
    float mist_acc;      // Σ (1 − ミスト) × 不透明度
    bool data_done;
    float4 d_normal, d_uv, d_pos, d_ids;
    uint ph_cs;
    bool ph_drop;
    uint2 self;    // 光線が出発した三角形（カメラ・媒質の中からは NO_TRI）
    float lit_t;     // この光線で、ここまでの光源はもう数えた（back も入れた距離）
    float back;      // 直前に反射した点から ro までの距離（途中で透明な面を抜けた分。光源の pdf は反射した点から測る）
    // 空気で 2 回以上散る光（段階 98）: カメラの道の途中で散る点を 1 つ選んでおき、カメラの道が終わってから、その続きをたどる
    bool kp_on;
    float kp_sum;        // 候補の重みの和（1 つに絞る重み付きの抽選）
    float3 kp_p, kp_rd, kp_thr;
    float kp_lam, kp_len, kp_pdf;
    float3 kp_one;
    VolStack kp_vs;
    uint4 kp_n;          // 反射の回数（bounce, nd, ng, nt）
    uint kp_ntr;
    uint kb;             // 空気の中で散った回数
    float kv;            // カメラの道で、最初の粗い面までの空気の透過率（デノイズの手がかりを、空気で隠れる分だけ薄める）
    uint gn;
    Pol pol;         // 偏光（段階 121）: いまの向き rd の先から来る光の偏りにかける重み（軸は pol_axis(rd)）
    float gd_I;      // カメラから見えた面の升目の、光の平均（打ち切りの目安。0 = まだ分からない）

#define PATH_END { guard = 1000u; continue; }
    for (;;) {
        if (guard >= 256u) {
            if (started) {
                // 向きの学習: それぞれの点から先で集めた光を、選んだ向きの枠に積む
                if (FC_GUIDE && gn > 0u && all(isfinite(L))) {
                    float Le = (L.x + L.y + L.z) / 3.0f;
                    for (uint i = 0; i < gn; i++) {
                        GdRec g = grec[i];
                        device atomic_float* a = gd_acc + g.slot * GD_STRIDE;
                        float y = g.thr0 > 0.0f ? min(max(Le - g.L0, 0.0f) / g.thr0, 1e6f) : 0.0f;
                        atomic_fetch_add_explicit(&a[GD_B + 1u], 1.0f, memory_order_relaxed);
                        if (y > 0.0f) {
                            atomic_fetch_add_explicit(&a[GD_B + 2u], y, memory_order_relaxed);
                            atomic_fetch_add_explicit(&a[GD_B + 3u], y * y, memory_order_relaxed);
                        }
                        if (g.bin == GD_NONE) continue;
                        atomic_fetch_add_explicit(&a[GD_B], 1.0f, memory_order_relaxed);
                        float x = g.thr1 > 0.0f ? max(Le - g.L1, 0.0f) / g.thr1 : 0.0f;
                        float v = min(x * x * g.pdf, 1e12f);
                        if (v > 0.0f && isfinite(v)) atomic_fetch_add_explicit(&a[g.bin], v, memory_order_relaxed);
                    }
                }

                // 空気で 2 回以上散る光（段階 98）: 選んでおいた点で散らして、もう 1 本の道をたどる。薄い空気では、重みに比べた確率でだけ
                // たどる（偏らない）。1 回めの散乱の直接光はもう数えてあるので、次に当たった光源・空は数えない（after_scatter）
                if (FC_KUUKI && kp_on) {
                    kp_on = false;
                    float q = min(kp_sum / 0.2f, 1.0f);
                    float2 uk = sp.next();
                    if (q > 0.0f && uk.x < q && all(isfinite(L))) {
                        float3 sr, sa;
                        kuuki_sig(U, kuuki_lam(wl_on, wl.lam), sr, sa);
                        thr = kp_thr * (kp_sum / q);
                        float sf = kuuki_at(U, kp_p, kp_vs.kf, sr, sa);
                        Phase ph = kuuki_pick(S, U, sr, sa, sf, kp_vs.kf, uk.y, thr);
                        ro = kp_p;
                        rd = phase_sample(ph, kp_rd, sp.next());
                        if (FC_POL) pol = pol_zero();
                        uint kseed = vs.seed;
                        vs = kp_vs;
                        vs.seed = hash_u(kseed + 0x9e3779b9u);
                        if (FC_KIRI) vs.kf = kiri_kcut(U);
                        lambda = kp_lam; lam_one = kp_one;
                        path_len = kp_len;
                        bounce = max(kp_n.x, 1u); nd = kp_n.y; ng = kp_n.z; nt = kp_n.w; ntr = kp_ntr;
                        prev_pdf = phase_eval(ph, dot(kp_rd, rd));
                        min_pdf = min(kp_pdf, prev_pdf);
                        prev_n = 0.0f; prev_p = ro; prev_nee = true; prev_tl = false; prev_recv = 64u;
                        pflags = 4u | 32u;
                        after_scatter = true;
                env_hit = false;
                        term_after = term_next = vol_term = kq_skip = last_transp = ph_drop = false;
                        ph_cs = ph_on && U.ph_n.w != 0u && kp_n.x == 0u ? 3u : 0u;
                        // 前へ散る山で散ったなら、もう一度空気で散るまでは、鏡・ガラスからの光をカメラの道で数える（ph_to_camera と同じ割合）。
                        // 乱数は別に作る（光子を使わない絵と、ノイズの模様を変えないため）
                        if (FC_KIRI && ph_cs == 3u && ph.xw == 2.0f && float(hash_u(vs.seed ^ 0x5bd1e995u) >> 8u) * 0x1p-24f >= kiri_share(S, U, dot(kp_rd, rd))) ph_cs = 4u;
                        vb = 0u;
                        kb = 1u;
                        // 続きの道は、最初の粗い面を過ぎたものとして扱う。前の道が真っ黒な面などで先に終わると、印が立っていないまま続きを
                        // 始めて、2 回めからの散乱を 1 回めとして数えていた（段階 107 で直した）
                        aov_done = true;
                        lit_t = back = tmin = 0.0f;
                        self = NO_TRI;
                        gn = 0u;
                        guard = 0u;
                        continue;
                    }
                }

                float rod = 0.0f;   // 桿体の明るさ（段階 37）
                if (FC_ROD && U.eye.x > 0.0f && all(isfinite(L))) rod = wl_on ? dot(L, wl_rod(wl)) : dot(L, ROD_RGB);
                if (wl_on) L = wl.dn * L;   // 3 つの波長の値 → RGB
                if (!all(isfinite(L))) L = 0.0f;
                float pt = 0.0f;
                if (any(L_pt != 0.0f)) {
                    if (wl_on) L_pt = wl.dn * L_pt;
                    pt = dot(L_pt, float3(0.2126f, 0.7152f, 0.0722f));
                    if (!isfinite(pt) || all(L == 0.0f)) pt = 0.0f;
                }
                acc_color[pix] += float4(L, 1.0f);
                acc_aux[pix] += float4(alpha_out, mist_acc, rod, pt);
                if (data_on) {
                    uint npx = WW * WH;
                    acc_data[pix] += d_normal;
                    acc_data[npx + pix] += d_uv;
                    // 位置・深度・インデックスは最初のサンプルだけ（Cycles と同じ）
                    if (sp.index == 0u) {
                        acc_data[2u * npx + pix] = d_pos;
                        acc_data[3u * npx + pix] = d_ids;
                    }
                }
                if (FC_KUUKI && kv < 1.0f) {
                    // かすみで見えない物の輪郭がデノイズで浮き出ないように、空気の色（白）と向きなしに近づける（段階 98）
                    aov_albedo = mix(float3(1.0f), aov_albedo, kv);
                    aov_normal *= kv;
                }
                if (U.env.w != 1u) acc_albedo[pix] += float4(aov_albedo, 1.0f);
                if (U.env.w == 1u) {
                    // 1 列目のヒットのマテリアルと終了理由を記録
                    acc_albedo[pix] += float4(float(term == 1), float(term == 2), float(term == 6), 1.0f);
                    acc_normal[pix] += float4(float(term == 3 || term == 4 || term == 5), float(term == 9), float(term == 7 || term == 8), 1.0f);
                } else {
                    // --noise: 法線の w（ふだんはサンプルの数。色の w と同じ値）に、輝度の二乗を足す
                    float nw = 1.0f;
                    if (FC_NOISE && (U.misc.w & 16u) != 0u) nw = sqr(luminance(L));
                    acc_normal[pix] += float4(aov_normal, nw);
                }
                if (++ks >= ns) return;
            }
            started = true;
            sp.pixel_seed = hash_u(fpix * 0x9e3779b1u + 0x85ebca6bu);
            sp.index = U.dims.z + ks;
            sp.dim = 0;
            TM_SET(sp.tm, path_time(S, sp));
            TM_SET(vs.tm, sp.tm);
            CAM_AT(S, U, sp.tm);
            // スペクトル（段階 32）: このパスの 3 つの波長（RGB で描くときは乱数を使わない）
            wl = wl_none();
            if (wl_on) wl = wl_make(sp.next().x, S.filter_tab + 256);

            // ピクセルフィルタ（Blackman-Harris を重点サンプリング）
            float2 uf = sp.next();
            float2 off = float2(filter_offset(S, uf.x), filter_offset(S, uf.y)) * U.clampv.z;
            float2 px = float2(fpx) + 0.5f + off;
            float sx = (px.x / float(W)) * 2.0f - 1.0f + U.cam_shift.x;
            float sy = 1.0f - (px.y / float(H)) * 2.0f + U.cam_shift.y;

            float2 ul = sp.next();
            blocked = false;
            float lam_cam = 0.0f;   // レンズの色収差で選んだ波長（0 = 選ばない）
            float3 lens_w = 1.0f;   // レンズを通った光の重み（周辺減光と波長の色）
            lam_one = 1.0f;
            if (U.cam_shift.z > 0.5f) {
                ro = CAM_P + CAM_R * sx + CAM_U * sy;
                rd = CAM_F;
            } else if (FC_LENS && U.lens_info.x > 0.0f) {
                // フィルムの点（レンズは像を倒立させるので、画面と逆向きに置く）から、後ろの面の頂点の平面にある
                // 射出瞳の範囲の点へ向けて光線を出し、レンズの面を順にたどる
                float2 pf = -float2(sx, sy) * U.lens_film.xy;
                float3 fq = float3(pf, U.lens_film.w);
                float tm = 0.0f;
                bool posed = lens_posed(U);
                if (posed) {
                    if (U.cam_right.w > 0.0f) tm = focus_time(U, FOCUS_U);
                    float3 fa = lens_film_at(U, tm);
                    fq = lens_from_cam(U, float3(pf + fa.xy, fa.z));
                    pf = fq.xy;
                }
                float2 cs;
                float4 bx = lens_pupil_at(U, pf, cs);
                if (U.lens_info2.y > 0.0f) lam_cam = wl_on ? wl.lam.x : 380.0f + 340.0f * sp.next().x;
                if (!(bx.z > bx.x)) {
                    blocked = true;
                    ro = CAM_P; rd = CAM_F;
                } else {
                    float2 q = mix(bx.xy, bx.zw, ul);
                    float2 pl = lens_from_tab(U, cs, q);
                    float3 o = fq;
                    float3 d = normalize(float3(pl, U.lens_info.z) - o);
                    // 放射照度の重み: cos⁴θ × 範囲の面積 / 距離²（中心の画素で 1 になるよう正規化）
                    float dz = fq.z - U.lens_info.z;
                    float c2 = d.z * d.z;
                    // 傾いたフィルムでは cos⁴θ が cosθ_f cos³θ になる
                    if (posed) c2 = sqrt(abs(dot(d, lens_rot(U.lens_pose[0].xy, float3(0.0f, 0.0f, 1.0f)))) * c2 * abs(d.z));
                    float w = c2 * c2 * (bx.z - bx.x) * (bx.w - bx.y) / (dz * dz) * U.lens_info.w;
                    float T;   // レンズの中で吸われずに残る割合（段階 117）
                    if (!lens_trace(U, o, d, lam_cam, T)) {
                        blocked = true;
                        ro = CAM_P; rd = CAM_F;
                    } else {
                        float3 R = normalize(CAM_R), Up = normalize(CAM_U), F = CAM_F;
                        // 重み: スペクトルで描くときは 1 本目の波長だけを残す（残りの 2 本の分を 3 倍で埋める。PBRT と同じ）
                        lens_w = w * T * (lam_cam > 0.0f ? (wl_on ? float3(3.0f, 0.0f, 0.0f) : spectral_weight(lam_cam)) : float3(1.0f));
                        if (lam_cam > 0.0f && !LENS_ONE) {
                            // 同じ光線を作れたほかの波長も合わせて数える（平均は変わらず、色の粒が減る）:
                            // 重み = Σ 色(λ_k) f_k / Σ (f_k / w_k)。RGB は等しい間隔の 8 本、スペクトルはこのパスの 3 本
                            float f0 = filter_pdf(S.filter_tab, off / U.clampv.z);
                            float3 num = (wl_on ? float3(3.0f * f0, 0.0f, 0.0f) : spectral_weight(lam_cam) * f0) * T;
                            float den = f0 / w;
                            for (uint k = 1u; k < (wl_on ? 3u : 8u); k++) {
                                float lk = wl_on ? wl.lam[k] : 380.0f + fmod(lam_cam - 380.0f + 42.5f * float(k), 340.0f);
                                float3 g = lens_reweight(U, S.filter_tab, o, -d, lk, float2(fpx) + 0.5f, float2(W, H), tm);
                                if (!(g.x > 0.0f)) continue;
                                if (wl_on) num[k] = 3.0f * g.x * g.z;
                                else num += spectral_weight(lk) * (g.x * g.z);
                                den += g.x / g.y;
                            }
                            if (den > 0.0f && w > 0.0f) {
                                float3 one = lens_w;
                                lens_w = num / den;
                                lam_one = select(float3(0.0f), one / lens_w, lens_w > 0.0f);
                            }
                        }
                        if (posed) {
                            o = lens_to_cam(U, o);
                            o.z += U.lens_info2.x;
                            d = lens_rot(-U.lens_pose[0].xy, d);
                        }
                        ro = CAM_P + R * o.x + Up * o.y - F * (o.z - U.lens_info2.x);
                        rd = normalize(R * d.x + Up * d.y - F * d.z);
                    }
                }
            } else {
                ro = CAM_P;
                rd = normalize(CAM_F + CAM_R * sx + CAM_U * sy);
                if (U.cam_shift.w > 0.0f) {
                    float3 fp = ro + rd * (U.cam_focus.x / dot(rd, CAM_F));
                    float2 ap = (U.lens.x >= 3.0f || U.lens.z != 1.0f) ? sample_aperture(U, ul) : sample_disk(ul);
                    if (U.lens.w > 0.0f) {
                        // 猫目ボケ: 画面の端ほど鏡筒の縁（絞りと同じ大きさの円）が中心からずれて、絞りを欠けさせる。
                        // 欠けた所を通る光は届かない（周辺減光にもなる）
                        float hw = length(CAM_R), hh = length(CAM_U);
                        float2 ndc = float2(px.x / float(W) * 2.0f - 1.0f, 1.0f - px.y / float(H) * 2.0f) * float2(hw, hh) / max(hw, hh);
                        ndc = ndc * U.gh2.y + U.gh2.zw;   // ビューポートの範囲の中の位置を、カメラの枠の中の位置にする
                        if (length(ap - ndc * U.lens.w) > 1.0f) blocked = true;
                    }
                    float2 lens = ap * U.cam_shift.w;
                    ro += normalize(CAM_R) * lens.x + normalize(CAM_U) * lens.y;
                    if (U.cam_up.w > 0.0f) {
                        // アオリとピント送り: 画面の点ごと（と時刻ごと）に、ピントの合う距離が変わる
                        float tm = U.cam_right.w > 0.0f ? focus_time(U, FOCUS_U) : 0.0f;
                        float2 st = float2(sx * length(CAM_R), sy * length(CAM_U));
                        float2 v = st - lens * focus_inv(U, st, tm);
                        rd = normalize(CAM_F + normalize(CAM_R) * v.x + normalize(CAM_U) * v.y);
                    } else
                    rd = normalize(fp - ro);
                }
            }
            tmin = U.cam_fwd.w / max(dot(rd, CAM_F), 1e-3f);

            if (FC_POL) {
                pol = pol_zero();
                if (U.pol.y > 0.0f) {
                    // PL フィルター: 吸う向き（と光の向き）に垂直な偏りだけを通す。偏りのない光は半分になるが、露出で補ったものとして 1 のままにする
                    float3 a = normalize(CAM_R) * U.pol.z + normalize(CAM_U) * U.pol.w;
                    float3 t = cross(a, rd);
                    float l = length(t);
                    pol.q1 = 1.0f;
                    if (l > 1e-6f) pol_rotate(pol.q1, pol.q2, -rd, t / l, pol_axis(rd));
                }
            }
            L = 0.0f;
            L_pt = 0.0f;
            vs.n = 0u;
            vs.thit = U.misc.x;
            vs.ku = 0.0f;
            vs.kf = 0.0f;
            vs.seed = hash_combine(sp.pixel_seed, sp.index);
            if (FC_KUUKI && U.kuuki.x > 0.0f) {
                float3 sr, sa;
                vs.ku = kuuki_sig(U, kuuki_lam(wl_on, wl.lam), sr, sa);
                if (FC_KIRI) vs.kf = U.kiri.x;
            }
            if (FC_VOL && U.vol.y != 0u && !blocked) {
                // カメラが入っているボリューム: Cycles と同じく、カメラの位置から +Z 向きに光線を飛ばし、
                // 表から入っていないのに裏から当たったボリュームのオブジェクトの中にいるとみなす
                uint enc_obj[8], enc_mat[8];
                uint ne = 0;
                RayOrg zo = org_free(ro);
                const float3 dz = float3(0.0f, 0.0f, 1.0f);
                for (uint k = 0; k < 32u; k++) {
                    ray vr(zo.p, dz, 0.0f, INFINITY);
                    auto vres = trace_from<Inst>(S, isect, accel, vr, zo.self TM_ARG(vs.tm));
                    if (vres.type == intersection_type::none) break;
                    uint2 vid = hit_id<Inst>(S, vres);
                    Hit vh = make_hit<Inst>(S, vid.x, vid.y, vres.triangle_barycentric_coord TM_ARG(vs.tm));
                    if ((vol_flags(S, vh.mat) & 1u) != 0u) {
                        uint ob = obj_of(S, vid.x, vid.y);
                        if (dot(dz, vh.ng) < 0.0f) {
                            if (ne < 8u) { enc_obj[ne] = ob; enc_mat[ne] = vh.mat; ne++; }
                        } else {
                            bool enc = false;
                            for (uint e = 0; e < ne; e++) enc = enc || (enc_obj[e] == ob && enc_mat[e] == vh.mat);
                            if (!enc) vol_cross(vs, ob, vh.mat, true);
                        }
                    }
                    zo = org_through(vh, dz);
                }
            }
            thr = 1.0f;
            aov_albedo = 0.0f; aov_normal = 0.0f;
            aov_thr = 1.0f;
            aov_done = false;
            prev_pdf = 0.0f;
            prev_n = 0.0f;
            prev_p = 0.0f;
            prev_nee = true;
            prev_tl = false;
            prev_recv = 64u;
            min_pdf = 1e30f;
            bounce = nd = ng = nt = ntr = 0u;
            last_transp = false;
            // バウンスの上限に届いた（Cycles の PATH_RAY_TERMINATE_AFTER_TRANSPARENT）: この光線の先では発光・光源・背景と
            // 透明な面の通り抜けだけを数えて終える（光源サンプリングの MIS の相手になる、反射で当たる側を落とさない）
            term_after = false;
            // 透明バウンスの上限の回数めに通り抜けた（Cycles の PATH_RAY_TERMINATE_ON_NEXT_SURFACE）: 次の面では発光だけを
            // 数えて終える（その面のアルファで通り抜けることも、データパスを取ることもしない）
            term_next = false;
            term = 0;
            // ノードプログラム用: Light Path の種類と、バンプの微分の大きさ（1 画素の広がり）
            pflags = 1u;
            path_len = 0.0f;
            lambda = lam_cam;
            after_scatter = false;
            env_hit = false;
            kq_skip = false;
            kp_on = false;
            kp_sum = 0.0f;
            kb = 0u;
            kv = 1.0f;
            vb = 0;
            vol_term = false;
            if (blocked) thr = 0.0f;
            else thr *= lens_w;
            // フィルム: 透過背景とデータパス（カメラから透明な面だけを抜けている間に取る）
            alpha_out = 1.0f;
            mist_acc = 0.0f;
            data_done = false;
            d_normal = 0.0f; d_uv = 0.0f; d_pos = 0.0f; d_ids = 0.0f;
            if (data_on) d_pos.w = 1e10f;   // 背景の深度
            // コースティクスの光子: ph_cs 0 = 最初の拡散面の前, 1 = そこで集めた後（鏡・ガラスと空気だけを通っている間）, 2 = それより後,
            // 3 = 最初の拡散面の前で、カメラからじかに空気に散った後（段階 106。この先の鏡・ガラスからの光は、光子をカメラへつないで数える）。
            // ph_drop: 直前の面が集めた後の鏡・ガラス（そこからの光源・環境の光は光子で数えたので足さない）
            ph_cs = 0u;
            ph_drop = false;
            self = NO_TRI;
            // 光源は光線を止めない（Cycles と同じ。影の光線も光源を素通りするので、止めると、光源の向こうの空や発光面を
            // 選ぶ側と当たる側で数え方が食い違う）。当たったら光を足して、同じ光線をその先から続ける
            lit_t = 0.0f;
            back = 0.0f;
            // 向きの学習（段階 43）: 反射した点ごとに、升目・向きの枠・その前の重みと、そこまでに足した光を覚えておく
            gn = 0u;
            gd_I = 0.0f;
            guard = 0u;
        }
        guard++;
        if (FC_KIRI) vs.seed = hash_u(vs.seed + 0x9e3779b9u);
        ray r(ro, rd, tmin, INFINITY);
        float t_start = tmin;
        float lit0 = lit_t;
        float seg0 = lit0 > 0.0f ? max(lit0 - back, 0.0f) : 0.0f;   // 霧・ボリューム・炎を数え始める距離（光源を抜けた続きなら、その光源から）
        tmin = 0.0f;
        lit_t = 0.0f;
        float th_best = 0.0f;
        auto res = trace_from<Inst>(S, isect, accel, r, self TM_ARG(vs.tm));
        float t_surf = res.type == intersection_type::none ? INFINITY : res.distance;
        // Cycles と同じく「1 回の反射で届いた光」までを直接光としてクランプ
        float limit_hit = bounce <= 1u ? U.clampv.x : U.clampv.y;   // 光源・環境・発光面に当たった
        float limit = bounce == 0u ? U.clampv.x : U.clampv.y;      // この点からの光源サンプリング

        // 光源オブジェクトが見えるか（エリア・球ライト）。Cycles と同じくカメラレイからは見えない
        float best = t_surf;
        float3 le_best = 0.0f;
        float pdf_best = 0.0f;
        uint best_i = 0xffffffffu;
        if (prev_pdf > 0.0f) {
            for (uint i = 0; i < nlights; i++) {
                float th; float3 le; float pl;
                if (links) {
                    uint4 lk = S.lights[i].link;
                    if (!mask_has(lk.xy, prev_recv) || !all(lk.zw == 0xffffffffu)) continue;
                }
                if (FC_FLAME && S.lights[i].pos.w >= 4.0f) continue;   // 炎は下で（光線を止めない）
                if (hit_light(S.lights[i], ro - rd * back, rd, back + best, prev_n, th, le, pl) && th > lit0 * 1.000002f) {
                    th_best = th; best = th - back; le_best = le; pdf_best = pl * n_light_inv; best_i = i;
                }
            }
            if (lt_l && best_i != 0xffffffffu) {
                uint e = S.lights[best_i].ext.x;
                pdf_best *= e != 0xffffffffu ? lt_pdf(S, e, prev_p, prev_n, prev_recv) : 0.0f;
            }
        }

        // 霧・ボリュームの中で散乱してから面で反射していなければ、この区間の先で光源・環境・発光面に当たっても足さない
        // （媒質の中の直接光は散乱点からの光源サンプリングだけで数える）
        float direct_w = after_scatter ? 0.0f : 1.0f;

        // 炎（段階 36）: 次の面（か光源）までの区間で炎を抜けた分の光を足す。光線は止めない（向こうが透ける）。ほかのライトと
        // 違って、カメラからも見える
        if (FC_FLAME && (U.tl.z & 1u) != 0u && direct_w > 0.0f && !ph_drop) {
            bool mis = prev_pdf > 0.0f;
            for (uint i = 0; i < nlights; i++) {
                GLight Lt = S.lights[i];
                if (Lt.pos.w < 4.0f) continue;
                if (links && mis && (!mask_has(Lt.link.xy, prev_recv) || !all(Lt.link.zw == 0xffffffffu))) continue;
                // 光源サンプリングの pdf は直前に反射した点から見たもの（途中で透明な面を抜けていてもよいように、そこから測る）
                float off = mis ? max(dot(ro - prev_p, rd), 0.0f) : 0.0f;
                float2 fl;
                float3 col = 1.0f;   // 薪の火（段階 63）: 塊ごとの色を足し合わせたもの（÷ fl.x）
                if (Lt.pos.w == 6.0f) {
                    // 花火（段階 68）: 点の光源と同じく、光源サンプリングをした点からの光線では足さない（カメラと鏡に近い面の先でだけ見える）
                    if (mis && prev_nee) continue;
                    col = hanabi_line(S, Lt, ro, rd, max(t_start, seg0), best, wl_on, wl);
                    fl = float2(max3(col) > 0.0f ? 1.0f : 0.0f, 0.0f);
                } else if (Lt.pos.w == 5.0f) {
                    MakiLine ml = maki_line(S, Lt, mis ? prev_p : ro, rd, off + max(t_start, seg0), off + best, wl_on, wl);
                    fl = float2(max3(ml.e) > 0.0f ? 1.0f : 0.0f, 0.0f);
                    if (fl.x > 0.0f && mis) fl.y = maki_pdf(S, Lt, prev_p, rd);
                    col = ml.e;
                } else {
                    fl = flame_line(Lt, mis ? prev_p : ro, rd, off + max(t_start, seg0), off + best);
                }
                if (fl.x <= 0.0f) continue;
                float w = 1.0f;
                if (FC_LB && U.lb.x > 0u && bounce == 0u && !mis && Lt.pos.w == 4.0f) w = 1.0f - lb_a[U.lb.z + i];
                if (mis && prev_nee) {
                    float pl = fl.y * n_light_inv;
                    if (lt_l) pl = Lt.ext.x != 0xffffffffu ? fl.y * lt_pdf(S, Lt.ext.x, prev_p, prev_n, prev_recv) : 0.0f;
                    w = power_heuristic(prev_pdf, pl);
                }
                float3 c = thr * wl_light(wl_on, wl, Lt.ext.zw, flame_intensity(Lt)) * col * (fl.x * w);
                // 炎までの霧・ボリュームで減る分
                float tf = clamp(dot(Lt.pos.xyz - ro, rd), 0.0f, best);
                if (FC_FOG && U.fog.x > 0.0f) c *= fog_tr(U, ro, rd, tf);
                if (FC_KUUKI) c *= kuuki_tr(U, vs.ku, vs.kf, ro, rd, tf, vs.seed + 1u);
                if (FC_KOUCHU && U.kouchu5.w > 0.0f) c *= kouchu_tr(U, ro, rd, 0.0f, tf);
                if (FC_VOL && (U.vol_wa.w > 0.0f || vs.n > 0u)) c *= vol_tr(S, U, vs, ro, rd, tf, 0.5f);
                if (FC_KEMURI) c *= exp(-smoke_tau(S, ro, rd, seg0, tf));
                c = clamp_wl(c, limit_hit, wl_on, wl);
                L += c;
                if (lg_on) lgo.add(Lt.ext.y, wl_o(wl_on, wl, c));
            }
        }

        // ボリューム（ワールド・オブジェクト）: 次の面（か光源）までの区間で
        //  (1) 区間の中の発光を足す
        //  (2) 1 回散乱した直接光を、区間の中の点を 1 つ選んでいつも見積もる（霧と同じ）
        //  (3) Volume Bounces の回数までは透過率の確率で散乱して、その先の間接光を追う。超えたら透過率を掛けて進む
        if (FC_VOL && (U.vol_wa.w > 0.0f || vs.n > 0u) && !blocked) {
            bool inf = !(best < 1e20f);
            VolStack vsg = vs;
            if (inf) vsg.n = 0u;   // 無限に遠くへ抜ける光線はワールドのボリュームだけ（Cycles と同じ）
            float t0 = inf ? seg0 : min(max(t_start, seg0), best);
            float len = inf ? INFINITY : best - t0;
            uint n = vol_steps(S, vsg, len);
            float dt = len / float(n);
            float2 uj = sp.next();   // x 歩の中の位置, y 直接光を見積もる点
            PathInfo vpi = pi_fog(pflags, bounce, nd, ng, ntr, nt);
            vpi.path = pflags;
            bool scat = max3(U.vol_ws.xyz) > 0.0f;
            for (uint i = 0; i < vsg.n; i++) scat = scat || (vol_flags(S, vsg.mat[i]) & 16u) != 0u;
            if (vol_term || term_after) scat = false;   // 上限で終える光線は減衰と発光だけ（Cycles の absorption only）
            // 上限を超えた散乱も、発光するボリュームがあれば行う（その先の区間の発光を拾うため）
            bool full = vb < U.vol.x && bounce < U.bounces.x;
            bool analog = scat && (full || U.vol.z != 0u);
            // (3) の散乱: 成分を thr に比例して選び、その成分の光学的厚さの目標を決めておく
            float3 pa = 0.0f;
            int a_ch = -1;
            float a_target = 0.0f;
            if (analog) {
                float3 wa = max(thr, 0.0f);
                float sw = wa.x + wa.y + wa.z;
                if (sw <= 0.0f) { term = 6; PATH_END; }
                pa = wa / sw;
                float2 ua = sp.next();
                a_ch = ua.x < pa.x ? 0 : (ua.x < pa.x + pa.y ? 1 : 2);
                a_target = -log(max(1.0f - ua.y, 1e-30f));
            }
            // 散乱した点（両方の方法で共通の後始末）
            bool sc_ok = false;
            float sc_t = 0.0f;
            VolCoef sc_c;
            sc_c.s = 0.0f; sc_c.a = 0.0f; sc_c.e = 0.0f; sc_c.gs = 0.0f; sc_c.xw = 0.0f; sc_c.xm = 0u;
            VolTrk vk = vol_trk(S, U, vsg);
            bool sc_het = false;
            if (!inf && vk.n > 0u && vk.ok) {
                sc_het = true;
                // 場所で変わるボリューム（段階 81）: ヌル衝突の方法で、偏りなく 1 回たどる
                bool emis = any(U.vol_we.xyz != 0.0f);
                for (uint i = 0; i < vsg.n; i++) emis = emis || (vol_flags(S, vsg.mat[i]) & 4u) != 0u;
                uint nb = emis ? n : (scat ? min(n, VOL_NEE_PTS) : 0u);
                uint seed = hash_u(as_type<uint>(sp.next().x) ^ hash_u(as_type<uint>(ro.x + rd.y)));
                VolTrack vt = vol_track(S, U, vk, vsg, ro, rd, t0, t0 + len, nb, uj.x, vpi, max(thr, 0.0f), scat, emis, analog, seed);
                if (any(vt.E != 0.0f)) {
                    L += clamp_wl(thr * vt.E, limit_hit, wl_on, wl);
                    if (day_on(U)) lgo.add(U.day.x + 1u, wl_o(wl_on, wl, clamp_wl(thr * vt.E, limit_hit, wl_on, wl)));
                }
                if (vt.f_ok && max3(vt.f_c.s) > 0.0f) {
                    PathInfo fpi = pi_fog(pflags, bounce, nd, ng, ntr, nt);
                    LgOut lgm = lgo;
                    lgm.scale = thr * vt.f_w;
                    lgm.limit = limit;
                    float3 ins = medium_inscatter<Accel, Isect, Inst>(S, U, accel, ro + rd * vt.f_t, rd, sp, fpi, vol_phase(S, U, vt.f_c), vsg, lgm, wl_on, wl);
                    L += clamp_wl(thr * vt.f_w * ins, limit, wl_on, wl);
                }
                // 上限の升目を超える係数があると重みが負になりうる。その分は捨てる（升目は余裕を持たせてあり、まれ）
                thr *= max(vt.beta, 0.0f);
                if (analog && vt.a_ok) { sc_ok = true; sc_t = vt.a_t; sc_c = vt.a_c; }
            } else {
                VolMarch vm = vol_march(S, U, vsg, ro, rd, t0, dt, n, uj.x, vpi, scat ? max(thr, 0.0f) : float3(0.0f),
                                        uj.y, a_ch, a_target);
                float3 T_end = exp(-vm.tau);
                if (any(vm.E != 0.0f)) {
                    L += clamp_wl(thr * vm.E, limit_hit, wl_on, wl);
                    if (day_on(U)) lgo.add(U.day.x + 1u, wl_o(wl_on, wl, clamp_wl(thr * vm.E, limit_hit, wl_on, wl)));
                }
                // (2) 区間の中の 1 点で散乱して届く直接光（点は thr·透過率の減り に比例して選んである）
                if (vm.f_ok && max3(vm.f.c.s) > 0.0f) {
                    PathInfo fpi = pi_fog(pflags, bounce, nd, ng, ntr, nt);
                    LgOut lgm = lgo;
                    lgm.scale = thr * vm.f.c.s * vm.f.T / vm.f_pdf;
                    lgm.limit = limit;
                    float3 ins = medium_inscatter<Accel, Isect, Inst>(S, U, accel, ro + rd * vm.f.t, rd, sp, fpi, vol_phase(S, U, vm.f.c), vsg, lgm, wl_on, wl);
                    L += clamp_wl(thr * vm.f.c.s * vm.f.T * ins / vm.f_pdf, limit, wl_on, wl);
                }
                if (analog) {
                    if (vm.a_ok) {
                        // 区間の中で散乱した
                        float3 st = vm.a.c.s + vm.a.c.a;
                        float pdf = dot(pa, st * vm.a.T);
                        if (pdf <= 0.0f) { term = 6; PATH_END; }
                        thr *= vm.a.c.s * vm.a.T / pdf;
                        sc_ok = true; sc_t = vm.a.t; sc_c = vm.a.c;
                    } else {
                        // 区間を通り抜けた
                        float pdf = dot(pa, T_end);
                        if (pdf <= 0.0f) { term = 6; PATH_END; }
                        thr *= T_end / pdf;
                    }
                } else {
                    thr *= T_end;
                }
            }
            if (sc_ok) {
                float3 st = sc_c.s + sc_c.a;
                float3 p = ro + rd * sc_t;
                path_len += sc_t;
                if (!aov_done) {
                    aov_albedo = clamp(aov_thr * sc_c.s / max(st, 1e-30f), 0.0f, 1.0f);
                    aov_normal = 0.0f;
                    aov_done = true;
                }
                Phase ph = vol_phase(S, U, sc_c);
                float2 uph = sp.next();
                float3 wi;
                float pmix = -1.0f;
                // 場所で変わるボリュームの中の散乱では、向きの一部を太陽の側の山から選ぶ（段階 85）。位相関数との混ぜた pdf で割る
                if (VOL_GUIDE_A > 0.0f && sc_het && U.dims.w > 0u && S.lights[0].pos.w == 1.0f) {
                    float3 sd = -S.lights[0].dir.xyz;
                    float ug = sp.next().x;
                    wi = ug < VOL_GUIDE_A ? sample_lobe(sd, VOL_GUIDE_N, uph) : phase_sample(ph, rd, uph);
                    float pp = phase_eval(ph, dot(rd, wi));
                    pmix = (1.0f - VOL_GUIDE_A) * pp + VOL_GUIDE_A * lobe_pdf(sd, VOL_GUIDE_N, wi);
                    if (!(pmix > 0.0f)) { term = 6; PATH_END; }
                    thr *= pp / pmix;
                } else {
                    wi = phase_sample(ph, rd, uph);
                }
                bounce++;
                vb++;
                if (bounce >= 4u) {
                    float q2 = min(max3(thr), 1.0f);
                    if (sp.next().x >= q2) { term = 6; PATH_END; }
                    thr /= q2;
                }
                if (max3(thr) <= 0.0f || !all(isfinite(thr))) { term = 6; PATH_END; }
                prev_pdf = pmix > 0.0f ? pmix : phase_eval(ph, dot(rd, wi));
                min_pdf = min(min_pdf, prev_pdf);   // Cycles と同じく位相関数の pdf も数える（Filter Glossy・Bevel）
                prev_n = 0.0f;
                prev_tl = false;   // 障子越しの光は、媒質の中の点では選んでいない（段階 98）
                prev_recv = 64u;
                pflags = 4u | 32u;
                after_scatter = true;
                env_hit = false;
                if (!full) vol_term = true;
                vs = vsg;
                ro = p;
                back = 0.0f;
                self = NO_TRI;
                if (FC_POL) pol = pol_zero();   // 媒質で散ると偏りは消えるとみなす
                rd = wi;
                continue;
            }
            if (max3(thr) <= 0.0f) { term = 6; PATH_END; }
        }

        // 霧: 次の面（か光源）までの区間で
        //  (1) 1 回散乱した直接光をいつも見積もって足す（光の筋。区間ごとに必ず取るのでノイズが少ない）
        //  (2) 透過率の確率で散乱して、そこから先の間接光を追う（多重散乱。白い霧は光を失わない）
        if (FC_FOG && U.fog.x > 0.0f && !blocked) {
            float2 span = fog_span(U, ro, rd, best);
            span.x = max(span.x, seg0);
            float len = span.y - span.x;
            if (len > 0.0f && term_after) {
                thr *= exp(-U.fog.x * len);   // 上限で終える光線は減衰だけ
            } else if (len > 0.0f) {
                float T = exp(-U.fog.x * len);
                float2 uf2 = sp.next();
                // 区間の中で、透過率に比例して散乱する点を選ぶ（切り詰めた指数分布）
                float t = span.x - log(1.0f - uf2.x * (1.0f - T)) / U.fog.x;
                PathInfo fpi = pi_fog(pflags, bounce, nd, ng, ntr, nt);
                LgOut lgm = lgo;
                lgm.scale = thr * (1.0f - T) * U.fog_color.xyz;
                lgm.limit = limit;
                float3 ins = medium_inscatter<Accel, Isect, Inst>(S, U, accel, ro + rd * t, rd, sp, fpi, phase_hg(U.fog.z), vs, lgm, wl_on, wl);
                L += clamp_wl(thr * (1.0f - T) * U.fog_color.xyz * ins, limit, wl_on, wl);
                if (uf2.y < 1.0f - T) {
                    // 区間の中で散乱した（切り詰めた指数分布の点）
                    float tb = span.x - log(1.0f - uf2.y) / U.fog.x;
                    float3 p = ro + rd * tb;
                    path_len += tb;
                    if (!aov_done) { aov_albedo = clamp(aov_thr * U.fog_color.xyz, 0.0f, 1.0f); aov_normal = 0.0f; aov_done = true; }
                    if (bounce >= U.bounces.x) { term = 9; PATH_END; }
                    float2 uph = sp.next();
                    float3 wi = sample_hg(rd, U.fog.z, uph);
                    thr *= U.fog_color.xyz;
                    bounce++;
                    if (bounce >= 4u) {
                        // 白い霧の中を何十回も散乱しても重みが膨らまないよう、上限は 1（面とは違う）
                        float q = min(max3(thr), 1.0f);
                        if (sp.next().x >= q) { term = 6; PATH_END; }
                        thr /= q;
                    }
                    if (max3(thr) <= 0.0f) { term = 6; PATH_END; }
                    prev_pdf = hg_phase(dot(rd, wi), U.fog.z);
                    min_pdf = min(min_pdf, prev_pdf);
                    prev_n = 0.0f;
                    prev_tl = false;   // 障子越しの光は、媒質の中の点では選んでいない（段階 98）
                    prev_recv = 64u;
                    pflags = 4u | 32u;
                    after_scatter = true;
                env_hit = false;
                    ro = p;
                    back = 0.0f;
                    self = NO_TRI;
                    if (FC_POL) pol = pol_zero();   // 媒質で散ると偏りは消えるとみなす
                    rd = wi;
                    continue;
                }
            }
        }

        // 煙（段階 66）: 区間の中で消散係数に比例して選んだ点で、1 回散乱した直接光を見積もって足し、区間の透過率を掛ける。
        // 薄い煙（光学的厚さ 0.1 ほど）なので、2 回目からの散乱は追わない
        if (FC_KEMURI && !blocked) {
            if (term_after) {
                thr *= exp(-smoke_tau(S, ro, rd, seg0, best));
            } else {
                float ts;
                float W = smoke_pick(S, ro, rd, seg0, best, sp.next(), ts);
                // 煙の薄い区間（ほとんどの光線は、煙の塊のすそをかすめるだけ）では、直接光の見積もりを確率 W / 0.05 でだけ行い、
                // 行ったときはその確率で割る（偏らない。影の光線を飛ばす数が減る）
                float q = min(W / 0.05f, 1.0f);
                if (W > 0.0f && sp.next().x < q) {
                    float k = exp(-smoke_tau(S, ro, rd, seg0, ts)) * SMOKE_ALBEDO * W / q;
                    PathInfo fpi = pi_fog(pflags, bounce, nd, ng, ntr, nt);
                    LgOut lgm = lgo;
                    lgm.scale = thr * k;
                    lgm.limit = limit;
                    float3 ins = medium_inscatter<Accel, Isect, Inst>(S, U, accel, ro + rd * ts, rd, sp, fpi, phase_hg(SMOKE_G), vs, lgm, wl_on, wl);
                    L += clamp_wl(thr * k * ins, limit, wl_on, wl);
                }
                thr *= exp(-W);
            }
        }

        // 空気（段階 77）: 最初の粗い面までの区間で、灯の光が空気に散らされて視線に入る分を足す（光柱より先に。光柱の板で返して
        // 道を続けると、この区間の残りは数えないため）。空気で弱まる分は、光柱の後でこの区間の分を掛ける
        float2 kua = float2(0.0f);
        KiriRun krun;                          // 霧のむらの近似（段階 100）
        thread const KiriRun* kr = nullptr;
        if (FC_KUUKI && max3(vs.ku) > 0.0f && !blocked) {
            kua = kuuki_span(U, ro, rd, seg0, best);
            bool kfirst = kua.y > kua.x && !aov_done && !term_after && direct_w > 0.0f;
            if (FC_MURA && kfirst) {
                kiri_run(U, vs.kf, ro, rd, kua.x, kua.y, sp.next().x, krun);
                kr = &krun;
                krun.en = 0u;
                krun.eend = INFINITY;
                kiri_res(U, vs.kf, ro, rd, kua.x, kua.y, vs.seed + 5u, kr, &krun);
            }
            if (kfirst) {
                bool kl = U.dims.w > (day_on(U) ? U.day.w : 0u), ke = FC_EMIT && U.misc.z > 0u;
                if (kl || ke) {
                    float3 sr, sa;
                    kuuki_sig(U, kuuki_lam(wl_on, wl.lam), sr, sa);
                    bool use_e = ke && (!kl || sp.next().x < 0.5f);
                    float sel = (kl && ke) ? 0.5f : 1.0f;
                    uint gid;
                    float3 ka = use_e ? kuuki_emit<Accel, Isect, Inst>(S, U, accel, ro, rd, kua.x, kua.y, sr, sa, sp, vs, wl_on, wl, kr, vs.kf, gid, pol)
                                      : kuuki_light<Accel, Isect, Inst>(S, U, accel, ro, rd, kua.x, kua.y, sr, sa, sp, vs, wl_on, wl, kr, vs.kf, false, gid, pol);
                    float3 kc = clamp_wl(thr * ka / sel, limit, wl_on, wl);
                    L += kc;
                    lgo.add(day_on(U) ? U.day.x + 1u : gid, wl_o(wl_on, wl, kc));   // 灯と発光面の光は、時刻によらない
                }
            }
            // 空と、空の中の太陽の光（段階 97）。最初の粗い面までの道なら、鏡・水面・窓ガラスの先の区間でも足す
            if (kfirst && (U.misc.y != 0u || max3(U.world.xyz) > 0.0f)) {
                float3 sr, sa;
                kuuki_sig(U, kuuki_lam(wl_on, wl.lam), sr, sa);
                L += kuuki_sky<Accel, Isect, Inst>(S, U, accel, ro, rd, kua.x, kua.y, sr, sa, sp, vs, lgo, thr, limit, wl_on, wl, kr, pol);
            }
            if (kfirst) kv *= kuuki_seg(U, vs.ku, vs.kf, ro, rd, kua.x, kua.y, kr).y;
            if (kfirst && U.bounces.x > 0u) {
                // 2 回以上散る光（段階 98）: 散る点の候補を 1 つ選び、この道の前の区間の候補と、重みに比べて 1 つに絞る
                float2 uk = sp.next();
                float s;
                float3 w;
                float t;
                if (FC_KIRI) {
                    kiri_free(U, vs.ku, vs.kf, ro, rd, kua, thr, true, uk, t, w, kr);
                    if (FC_MURA) w *= kiri_rt(U, vs.kf, ro, rd, t, vs.seed + 2u, kr);
                } else {
                    kuuki_free(vs.ku, thr, kua.y - kua.x, true, uk, s, w);
                    t = kua.x + s;
                }
                w *= thr * kouchu_tr(U, ro, rd, 0.0f, t);
                float3 sr, sa;
                kuuki_sig(U, kuuki_lam(wl_on, wl.lam), sr, sa);
                float sf = kuuki_at(U, ro + rd * t, vs.kf, sr, sa);
                float m = dot(abs(w) * (sr + sa + sf), 1.0f / 3.0f);
                kp_sum += m;
                if (m > 0.0f && sp.next().x * kp_sum < m) {
                    kp_on = true;
                    kp_p = ro + rd * t;
                    kp_rd = rd;
                    kp_thr = w / m;
                    kp_lam = lambda; kp_one = lam_one;
                    kp_len = path_len + t;
                    kp_pdf = min_pdf;
                    kp_vs = vs;
                    kp_n = uint4(bounce, nd, ng, nt);
                    kp_ntr = ntr;
                }
            } else if (kua.y > kua.x && !kfirst && !term_after) {
                // 霧のむらで透過率が 0 になった道は、ここで終える（段階 103）。重み 0 のまま進むと、kiri_free が 0 で割った大きな重みが
                // むらの中を進むたびに掛け重なって無限大になり、0 × 無限大 で、それまでに集めた光ごとサンプルが捨てられていた
                if (aov_done && !(max3(thr) > 1e-20f)) { term = 6; PATH_END; }
                // 粗い面で反射した後や、空気で散った後の区間（段階 98）: 透過率の確率で散らし、散った点で直接光を取って、道を続ける
                float s;
                float3 w;
                float t;
                bool hit_air;
                float kn = 1.0f;   // 散った点のむらの倍率
                // 近くにある灯と発光面の光（段階 102）: 散った 1 点から灯へつなぐと、灯のすぐそばで散ったときに距離の 2 乗で割って
                // まれにとても明るい点になる。カメラからの区間と同じく、区間に沿って灯の近くを狙って選んだ点で数える
                bool seg_l = U.dims.w <= SEG_NL;
                if (seg_l) {
                    bool kl = U.dims.w > (day_on(U) ? U.day.w : 0u), ke = FC_EMIT && U.misc.z > 0u;
                    float q = min((1.0f - kuuki_seg(U, vs.ku, vs.kf, ro, rd, kua.x, kua.y).y) / 0.1f, 1.0f);   // 薄い区間は確率で
                    if ((kl || ke) && q > 0.0f && (q >= 1.0f || sp.next().x < q)) {
                        float3 sr, sa;
                        kuuki_sig(U, kuuki_lam(wl_on, wl.lam), sr, sa);
                        bool use_e = ke && (!kl || sp.next().x < 0.5f);
                        float sel = ((kl && ke) ? 0.5f : 1.0f) * q, kf = vs.kf;
                        if (FC_KIRI && kb + 1u == KIRI_ISO) vs.kf = kiri_kiso(U);   // 下の切り替えと同じ（影の光線だけ）
                        uint gid;
                        float3 ka = use_e ? kuuki_emit<Accel, Isect, Inst>(S, U, accel, ro, rd, kua.x, kua.y, sr, sa, sp, vs, wl_on, wl, nullptr, kf, gid, pol)
                                          : kuuki_light<Accel, Isect, Inst>(S, U, accel, ro, rd, kua.x, kua.y, sr, sa, sp, vs, wl_on, wl, nullptr, kf, true, gid, pol);
                        vs.kf = kf;
                        float3 kc = clamp_wl(thr * ka / sel, limit, wl_on, wl);
                        L += kc;
                        lgo.add(day_on(U) ? U.day.x + 1u : gid, wl_o(wl_on, wl, kc));
                    }
                }
                if (FC_KIRI) {
                    hit_air = kiri_walk(U, vs.ku, vs.kf, ro, rd, kua, thr, sp, t, w, kn);
                } else {
                    hit_air = kuuki_free(vs.ku, thr, kua.y - kua.x, false, sp.next(), s, w);
                    t = kua.x + s;
                }
                thr *= w;
                if (hit_air) {
                    float3 p = ro + rd * t;
                    if (FC_KOUCHU && U.kouchu5.w > 0.0f) thr *= kouchu_tr(U, ro, rd, seg0, t);
                    float3 sr, sa;
                    kuuki_sig(U, kuuki_lam(wl_on, wl.lam), sr, sa);
                    float sf = kuuki_at(U, p, vs.kf, sr, sa, kn);
                    Phase ph = kuuki_pick(S, U, sr, sa, sf, vs.kf, sp.next().x, thr);
                    if (max3(thr) <= 0.0f || !all(isfinite(thr))) { term = 6; PATH_END; }
                    // 何度も散った後は、向きがほとんどばらばらになっている。水滴の霧は、前へ散る分を散らないとみなした (1 − g) 倍の濃さの、
                    // どの向きへも同じに散る霧に置き換える（相似の関係。濃い霧で散る回数が 6 分の 1 ほどになり、ノイズも減る）。
                    // この点の直接光と、続きの道の透過率が食い違わないように、直接光の前に切り替える
                    if (FC_KIRI && kb + 1u == KIRI_ISO) vs.kf = kiri_kiso(U);
                    PathInfo fpi = pi_fog(pflags, bounce, nd, ng, ntr, nt);
                    LgOut lgm = lgo;
                    lgm.scale = thr;
                    lgm.limit = limit;
                    float3 ins = medium_inscatter<Accel, Isect, Inst>(S, U, accel, p, rd, sp, fpi, ph, vs, lgm, wl_on, wl, true, seg_l);
                    L += clamp_wl(thr * ins, limit, wl_on, wl);
                    // 空気の中の散乱は、反射の上限には数えない（濃いかすみの中では何十回も散る）。4 回めからは、吸われる割合で打ち切る
                    kb++;
                    if (kb >= 4u) {
                        float q = min((sr.y + sa.y + sf) / ((p.z < U.kuuki.w || !FC_KIRI ? vs.ku.y : 0.0f) + sf), 0.99f);
                        if (kb >= 4000u || sp.next().x >= q) { term = 6; PATH_END; }
                        guard--;   // 深い霧の中では何百回も散るので、道の長さの上限には数えない
                        thr /= q;
                    }
                    float3 wi = phase_sample(ph, rd, sp.next());
                    path_len += t;
                    bounce = max(bounce, 1u);
                    prev_pdf = phase_eval(ph, dot(rd, wi));
                    min_pdf = min(min_pdf, prev_pdf);
                    prev_n = 0.0f;
                    prev_tl = false;   // 障子越しの光は、媒質の中の点では選んでいない（段階 98）
                    prev_recv = 64u;
                    pflags = 4u | 32u;
                    after_scatter = true;
                    env_hit = true;
                    ph_drop = false;   // 空気で散った点の光は、光子では数えていない（段階 106）
                    if (ph_cs == 4u) ph_cs = 3u;
                    ro = p;
                    back = 0.0f;
                    self = NO_TRI;
                    if (FC_POL) pol = pol_zero();   // 媒質で散ると偏りは消えるとみなす
                    rd = wi;
                    continue;
                }
                kua = float2(0.0f);   // 透過率は、もう掛けた
            }
        }

        // 光柱（段階 74）: カメラの光線が氷の板の層を抜ける区間で、(1) 光源から板で返って来る光を足し、(2) 確率 q で板で返して、
        // その向きの先（照らされた雪・灯の頭・空）から来る光を道を続けて数える（続けないときは 1 / (1 − q) を掛けて偏らないようにする）。
        // 続けた道では、その先の光源・発光面・空を重み 1 で数える（この点で光源の光は (1) で、エリアライトも含めて数えたので、
        // 当たったエリアライトは数えない: prev_pdf = 0 では光源の形に当たったかを調べない）
        if (FC_KOUCHU && (U.kouchu.x > 0.0f || U.kouchu3.x > 0.0f) && bounce == 0u && !blocked && !term_after && direct_w > 0.0f) {
            float2 ks = kouchu_span(U, ro, rd, seg0, best);
            // 細氷のきらめき（段階 76）: 画素より小さい光の点なので、デノイズで消さないように別にも数える
            if (U.kouchu3.x > 0.0f && ks.y > ks.x) {
                float2 rk = ortho ? float2(0.5f * pix_k, 0.0f) : float2(0.0f, 0.5f * pix_k);
                float3 kg = clamp_wl(thr * kira_glint<Accel, Isect, Inst>(S, U, accel, ro, rd, ks.x, ks.y, rk, sp, vs, wl_on, wl), limit, wl_on, wl);
                L += kg;
                L_pt += kg;
            }
            // ハロ（段階 78）: 月か太陽の光が結晶の中を通って曲がる分
            if ((U.halo.x > 0.0f || U.halo.y > 0.0f) && ks.y > ks.x)
                L += clamp_wl(thr * halo_sky<Accel, Isect, Inst>(S, U, accel, ro, rd, ks.x, ks.y, sp, vs, wl_on, wl), limit, wl_on, wl);
            // 灯のなめらかなハロ（段階 80）
            if (U.halo.z > 0.0f && U.dims.w > 0u && ks.y > ks.x)
                L += clamp_wl(thr * halo_lamp<Accel, Isect, Inst>(S, U, accel, ro, rd, ks.x, ks.y, sp, vs, wl_on, wl), limit, wl_on, wl);
            if (U.kouchu.x > 0.0f && ks.y > ks.x) {
                // 光源と発光面を半々で選ぶ（片方しか無ければその片方だけ）
                bool kl = U.dims.w > 0u, ke = FC_EMIT && U.misc.z > 0u;
                float3 kd = 0.0f;
                if (kl || ke) {
                    float ul = sp.next().x;
                    bool use_e = ke && (!kl || ul < 0.5f);
                    float sel = (kl && ke) ? 0.5f : 1.0f;
                    kd = (use_e ? kouchu_emit<Accel, Isect, Inst>(S, U, accel, ro, rd, ks.x, ks.y, sp, vs, wl_on, wl)
                                : kouchu_direct<Accel, Isect, Inst>(S, U, accel, ro, rd, ks.x, ks.y, sp, vs, wl_on, wl)) / sel;
                }
                L += clamp_wl(thr * kd, limit, wl_on, wl);
                float q = U.kouchu2.x;
                float2 uq = sp.next();
                if (uq.x < q) {
                    float ptk;
                    float2 ut2 = sp.next();
                    float tk = kouchu_ind_t(S, U, ro, rd, ks.x, ks.y, float3(ut2, uq.y), ptk);
                    float2 uh = sp.next();
                    float th = U.kouchu.y * sqrt(-2.0f * log(max(1.0f - uh.x, 1e-12f)));
                    float ph = 2.0f * PI * uh.y;
                    float3 h = float3(sin(th) * cos(ph), sin(th) * sin(ph), cos(th));
                    float3 uc = -rd;
                    float c = dot(uc, h);
                    if (c < 0.0f) { h = -h; c = -c; }
                    float3 wi = 2.0f * c * h - uc;
                    thr *= U.kouchu.x * kouchu_mura(ro + rd * tk, U.kouchu2) * kouchu_R(c) * c / (q * ptk);
                    if (FC_KUUKI) thr *= kuuki_tr(U, vs.ku, vs.kf, ro, rd, tk, vs.seed + 1u);
                    if (FC_KOUCHU && U.kouchu5.w > 0.0f) thr *= kouchu_tr(U, ro, rd, seg0, tk);
                    if (max3(thr) <= 0.0f) { term = 6; PATH_END; }
                    path_len += tk;
                    bounce++;
                    ng++;
                    prev_pdf = 0.0f;
                    prev_n = 0.0f;
                    prev_recv = 64u;
                    pflags = 8u | 32u | 16u;
                    kq_skip = true;
                    ro = ro + rd * tk;
                    back = 0.0f;
                    self = NO_TRI;
                    if (FC_POL) pol = pol_zero();   // 媒質で散ると偏りは消えるとみなす
                    rd = wi;
                    continue;
                }
                thr /= 1.0f - q;
            }
        }

        if (FC_KUUKI && kua.y > kua.x) {
            thr *= kuuki_seg(U, vs.ku, vs.kf, ro, rd, kua.x, kua.y, kr);
            if (FC_MURA) thr *= kr ? kiri_rt(U, vs.kf, ro, rd, kua.y, vs.seed + 2u, kr) : kiri_res(U, vs.kf, ro, rd, kua.x, kua.y, vs.seed + 2u);
        }
        // 結晶で弱まる光（段階 79）: この区間で結晶の層を抜ける分
        if (FC_KOUCHU && U.kouchu5.w > 0.0f && !blocked) thr *= kouchu_tr(U, ro, rd, seg0, best);

        if (best < t_surf) {
            float w = (prev_pdf > 0.0f ? power_heuristic(prev_pdf, pdf_best) : 1.0f) * direct_w * (ph_drop ? 0.0f : 1.0f);
            float3 cb = clamp_wl(thr * wl_light(wl_on, wl, S.lights[best_i].ext.zw, le_best) * w, limit_hit, wl_on, wl);
            L += cb;
            if (lg_on) lgo.add(S.lights[best_i].ext.y, wl_o(wl_on, wl, cb));
            if (!aov_done) { aov_albedo = 1.0f; aov_normal = -rd; aov_done = true; }
            lit_t = th_best;
            tmin = t_start;
            continue;
        }

        if (res.type == intersection_type::none) {
            if (bounce == 0u && film_transparent) {
                // カメラから（透明な面だけを抜けて）背景が見えた: 色を足さずに透明にする
                alpha_out = 0.0f;
                if (!aov_done) { aov_albedo = 0.0f; aov_normal = 0.0f; aov_done = true; }
                term = 7;
                PATH_END;
            }
            // スペクトルでは、デノイズ用のアルベドにだけ RGB の色を使う
            float3 le = !wl_on || !aov_done ? env_eval(S, U, rd) : float3(0.0f);
            float3 lew = day_on(U) ? float3(0.0f) : wl_on ? wl_env(S, U, true, wl, rd) : le;
            if (FC_POL && !day_on(U)) lew = env_pol(S, U, wl_on, wl, rd, lew, pol);
            if (FC_SKY && night_on(U) && (prev_pdf == 0.0f || (pflags & 16u) != 0u)) {
                lew += wl_c(wl_on, wl, night_stars(S, U, rd) * U.world.xyz);
                if (length(rd - U.night[5].xyz) < U.night[0].w) {
                    // 月の前の空の光（薄明）は暗くしない
                    float3 f = dusk_on(U) ? (wl_on ? dusk_wl(S, U, wl, rd) * U.world.x : dusk_rgb(S, U, rd) * U.world.xyz) : float3(0.0f);
                    lew = (lew - f) * U.night[2].w + f;
                }
            }
            float w = ph_drop ? 0.0f : env_hit ? 1.0f : direct_w;
            if (prev_pdf > 0.0f && env_light_on(U)) w *= power_heuristic(prev_pdf, env_pdf(S, U, rd));
            float3 c = thr * lew * w;
            if (day_on(U)) c = day_add(S, U, lgo, rd, thr * w, limit_hit, wl_on, wl, FC_POL ? &pol : nullptr);
            else if (lg_on) lgo.add(U.pass.w, wl_o(wl_on, wl, clamp_wl(c, limit_hit, wl_on, wl)));
            // サンの円盤
            for (uint i = 0; i < nlights; i++) {
                GLight Lt = S.lights[i];
                if (int(Lt.pos.w) != 1) continue;
                if (FC_LINKS && prev_pdf > 0.0f && (!mask_has(Lt.link.xy, prev_recv) || !all(Lt.link.zw == 0xffffffffu))) continue;
                float3 ls; float pl;
                if (hit_sun(Lt, rd, ls, pl) && !ph_drop) {
                    float ws = (prev_pdf > 0.0f ? power_heuristic(prev_pdf, pl * n_light_inv) : 1.0f) * direct_w;
                    ls = wl_lamp(S, U, wl_on, wl, Lt.ext.y, Lt.ext.zw, ls);
                    c += thr * ls * ws;
                    if (lg_on) lgo.add(Lt.ext.y, wl_o(wl_on, wl, clamp_wl(thr * ls * ws, limit_hit, wl_on, wl)));
                }
            }
            L += clamp_wl(c, limit_hit, wl_on, wl);
            if (!aov_done) { aov_albedo = clamp(aov_thr * le, 0.0f, 1.0f); aov_normal = 0.0f; aov_done = true; }
            term = 7;
            PATH_END;
        }

        uint2 id = hit_id<Inst>(S, res);
        Hit h = make_hit<Inst>(S, id.x, id.y, res.triangle_barycentric_coord TM_ARG(vs.tm));
        path_len += res.distance;
        uint vfl = FC_VOL ? vol_flags(S, h.mat) : 0u;
        if ((vfl & 8u) != 0u) {
            // ボリュームだけの面: 出入りを記録して通り抜ける（Cycles と同じく透明バウンスには数えない）
            if (term_next) { term = 9; PATH_END; }
            vol_cross(vs, obj_of(S, h.inst, h.tri), h.mat, dot(rd, h.ng) < 0.0f);
            RayOrg no = org_through(h, rd);
            back += res.distance;
            ro = no.p;
            self = no.self;
            continue;
        }
        PathInfo pi;
        pi.path = pflags;
        pi.ray_length = res.distance;
        pi.depth = uint4(bounce, nd, ng, ntr);
        pi.trans_depth = nt;
        pi.foot = ortho ? pix_k : path_len * pix_k;
        // 足し合わせる BSDF のあるマテリアルだけ、1 つ選ぶ乱数を使う（ないシーンの乱数の並びは変えない）
        float u_leaf = FC_MIX && S.mats[h.mat].mix.y > 0u ? sp.next().x : 0.5f;
        NodeTrace<Accel, Isect, Inst> ndt = make_node_trace<Accel, Isect, Inst>(accel, sp, min_pdf);
        Surf sf = eval_surface<Inst>(S, U, h, -rd, pi, u_leaf, ndt);
        if ((U.misc.w & 4u) != 0u) {
            // 段階 71: 当たった物と、実行したノードの命令の数（拡散の後はバンプのためだけの命令を飛ばす。prog.w の上位 16 ビット）
            uint ob = obj_of(S, h.inst, h.tri);
            hit_count(S, U, ob, bounce == 0u ? HIT_CAM : HIT_IND, 1u);
            uint4 pg = S.mats[h.mat].prog;
            hit_count(S, U, ob, HIT_INSTR, FC_NODES ? pg.y - (nd > 0u && (U.misc.w & 2u) == 0u ? min(pg.w >> 16, pg.y) : 0u) : 0u);
        }
        // スペクトル: デノイズ用のアルベドは RGB の色で求めておき、面の色を 3 つの波長の値にする
        float3 alb_rgb = 0.0f;
        if (wl_on) {
            if (!aov_done) alb_rgb = surf_albedo(sf);
            wl_surf(sf, wl);
            sf.emission = wl_emit(true, wl, S.mats[h.mat].mix.zw, sf.emission);
        }
        GMaterial gm = S.mats[h.mat];
        device const GMaterial& lm = S.mats[h.leaf];   // BSDF の値（分散・SSS）は選んだ葉のもの
        bool has_alpha = FC_ALPHA && (gm.tex1.w & 1) != 0;

        // データパス（Cycles と同じく、カメラから透明な面だけを抜けてきた最初の十分に不透明な面で取る）
        if (data_on && bounce == 0u && !term_next) {
            float op = has_alpha ? sf.opacity : 1.0f;
            float3 dp = h.p - CAM_P;
            float zd = dot(dp, CAM_F);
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

        if (blocked) { term = 1; PATH_END; }

        // ロシアンルーレット（Cycles と同じく面に当たるたびに、thr の最大値の平方根の確率で続ける。
        // 発光は割る前の thr で足してから終えるか割る。下限は直前が透明バウンスなら Min Transparent Bounces）
        float q_rr = 1.0f;
        bool rr_kill = false;
        if (last_transp ? ntr > (U.vol.w >> 16) : bounce > (U.vol.w & 0xffffu)) {
            q_rr = min(sqrt(max3(abs(thr))), 1.0f);
            if (!gd_on && q_rr < 1.0f) rr_kill = sp.next().x >= q_rr;
        }
        // 向きの学習（段階 43）: この升目の面に着いたパスが、そこから先で持ち帰る光（重み 1 あたり）の 2 乗平均の平方根を
        // 知っていれば、重みだけでなく「この先で絵に効く大きさ」で打ち切る（分散 × 時間が最小になる確率）
        uint gslot = GD_NONE;
        if (gd_on) {
            gslot = gd_slot(U, gd_keys, h.p, dot(rd, h.ng) > 0.0f ? -h.ng : h.ng, sp.next());
            if (gslot != GD_NONE && U.gd_i.z != 0u) {
                device const float* gc = gd_cdf + gslot * GD_STRIDE + GD_B + 1u;
                if (bounce == 0u) {
                    if (gd_I <= 0.0f) gd_I = gc[0];
                } else if (gd_I > 0.0f && gc[1] > 0.0f && !last_transp && bounce + 1u >= (U.vol.w & 0xffffu)) {
                    q_rr = clamp(U.gd.z * (thr.x + thr.y + thr.z) / 3.0f * gc[1] / gd_I, 0.05f, 1.0f);
                }
            }
            float ur = sp.next().x;
            rr_kill = q_rr < 1.0f && ur >= q_rr;
        }

        // アルファ（確率的に通り抜ける）
        if (has_alpha) {
            float2 ua = sp.next();
            if (ua.x >= sf.opacity) {
                if (rr_kill || term_next) { term = 6; PATH_END; }
                thr /= q_rr;
                last_transp = true;
                ntr++;
                if (ntr >= U.misc.x) term_next = true;
                vs.thit = U.misc.x > ntr ? U.misc.x - ntr : 0u;
                if ((vfl & 1u) != 0u) vol_cross(vs, obj_of(S, h.inst, h.tri), h.mat, dot(rd, h.ng) < 0.0f);
                RayOrg no = org_through(h, rd);
                back += res.distance;
                ro = no.p;
                self = no.self;
                continue;
            }
        }

        if (vol_term) { term = 9; PATH_END; }

        // 発光メッシュ（反射で当たったときは、ライトリンクで除かれたものとシャドウリンクのあるものは数えない）
        uint recv = 0u;      // 受け手のライトセット
        bool em_on = true;
        if (links) {
            uint h_obj = obj_of(S, h.inst, h.tri);
            recv = S.objects[h_obj].link.x;
            em_on = prev_pdf <= 0.0f ||
                    (mask_has(S.objects[h_obj].mask.xy, prev_recv) && all(S.objects[h_obj].mask.zw == 0xffffffffu));
        }
        if (FC_KOUCHU && kq_skip) em_on = false;
        if (FC_EMIT && max3(sf.emission) > 0.0f && direct_w > 0.0f && em_on) {
            float w = 1.0f;
            // 当たった面を光源としてサンプルしていなければ（Emission Sampling）、MIS をかけずにそのまま数える
            uint e_sides = (uint(gm.tex1.w) >> 3) & 3u;
            bool e_mis = (e_sides & (dot(rd, h.ng) > 0.0f ? 2u : 1u)) != 0u;
            // 灯のボケ（段階 113）: カメラからじかに見えた灯は、灯の側から飛ばす光線の受け持ち分を除いて数える
            if (FC_LB && U.lb.x > 0u && bounce == 0u && prev_pdf <= 0.0f && e_mis) {
                uint eb = S.insts[h.inst].emit.x;
                if (eb != 0xffffffffu) w = 1.0f - lb_a[eb + h.tri];
            }
            if (prev_pdf > 0.0f && e_mis) {
                // 光源サンプリングと同じ選び方の pdf（立体角か面積か）× 三角形を選ぶ確率
                INST_REF(HI, S, h.inst, h.tm);
                device const GMesh& HM = S.meshes[HI.info.x];
                float3 q0 = xf_point<Inst>(HI, VPOS(HM, 3 * h.tri, h.tm));
                float3 q1 = xf_point<Inst>(HI, VPOS(HM, 3 * h.tri + 1, h.tm));
                float3 q2 = xf_point<Inst>(HI, VPOS(HM, 3 * h.tri + 2, h.tm));
                float sel;
                if (FC_LT && (U.lt.y & 2u) != 0u) {
                    uint en = HI.emit.x == 0xffffffffu ? 0xffffffffu : S.emit_node[HI.emit.x + h.tri];
                    sel = en != 0xffffffffu ? lt_pdf(S, en, prev_p, prev_n, prev_recv) : 0.0f;
                } else {
                    sel = emit_pdf_of(S, h.inst, h.tri) * AREA_REF(S, h.inst, h.tri, 0.5f * length(cross(q1 - q0, q2 - q0)));
                }
                float pl = sel > 0.0f ? sel * tri_light_pdf(q0, q1, q2, prev_p, rd, length(h.p - prev_p)) : 0.0f;
                w = power_heuristic(prev_pdf, pl);
            }
            float3 ce = clamp_wl(thr * sf.emission * w, limit_hit, wl_on, wl);
            L += ce;
            if (FC_PLANCK && prev_pdf <= 0.0f && gm.mix.z != 0u && as_type<float>(gm.mix.z) < 0.0f && as_type<float>(gm.mix.z) > -19.5f) L_pt += ce;  // 灯（−20 以下）はふつうの面の光
            if (lg_on) lgo.add(S.objects[obj_of(S, h.inst, h.tri)].link.z, wl_o(wl_on, wl, ce));
        }

        if (term_after || term_next) { term = 9; PATH_END; }
        if (rr_kill) { term = 6; PATH_END; }
        thr /= q_rr;
        last_transp = false;
        uint grec_i = GD_NONE;
        if (gd_on && U.gd_i.y != 0u && gslot != GD_NONE && gn < 8u) {
            grec_i = gn++;
            grec[grec_i] = {gslot, GD_NONE, (thr.x + thr.y + thr.z) / 3.0f, (L.x + L.y + L.z) / 3.0f, 0.0f, 0.0f, 0.0f};
        }

        // 足し合わせる BSDF から 1 つ選んだときの重み（発光は足した後に掛ける）
        if (sf.bsdf_w != 1.0f) {
            if (!(sf.bsdf_w > 0.0f)) { term = 9; PATH_END; }
            thr *= sf.bsdf_w;
        }

        // 分光: 分散のある透過面に初めて当たったら波長を 1 つ選び、RGB をその波長の色に絞る。
        // 屈折率は波長ごとにコーシーの式で変える（以降の分散のある面も同じ波長）
        float disp = FC_DISP ? max(lm.emission.w, 0.0f) + U.fog.w : 0.0f;
        if (disp > 0.0f && sf.trans > 0.0f) {
            if (lambda == 0.0f) {
                if (wl_on) {
                    // スペクトルで描くときは 1 本目の波長だけを残す（残りの 2 本の分を 3 倍で埋める）
                    lambda = wl.lam.x;
                    thr *= float3(3.0f, 0.0f, 0.0f);
                } else {
                    float2 ulam = sp.next();
                    lambda = 380.0f + 340.0f * ulam.x;
                    thr *= spectral_weight(lambda);
                }
            } else if (FC_LENS) {
                thr *= lam_one;   // レンズで選んだ 1 本目の波長にしぼる
                lam_one = 1.0f;
            }
            sf.ior = dispersive_ior(sf.ior, disp, lambda);
        }

        apply_normal_map(S, h);
        bool ph_wet = ph_on && ph_is_film(sf);   // Filter Glossy でぼかす前の粗さで決める（光子の側と同じにする）
        // Filter Glossy: 粗い反射の後の光沢・ガラスをぼかしてコースティクスを収束させる（Cycles と同じ式）
        if (U.clampv.w > 0.0f) {
            float blur_pdf = U.clampv.w * min_pdf;
            if (blur_pdf < 1.0f) {
                float blur = sqrt(1.0f - blur_pdf) * 0.5f;
                // GGX の α は bsdf_setup で多重散乱の補正を決めてからぼかす（Cycles の bsdf_blur と同じ順）
                sf.coat_alpha = max(sf.coat_alpha, blur);
                sf.blur = blur;
            }
        }
        // Christensen-Burley は拡散反射を経たパスでは拡散面として扱う（Cycles と同じ）
        if (nd > 0u && uint(lm.sss2.w) == 3u) sf.sss_w = 0.0f;
        float3 wo = -rd;
        BsdfCtx bc = bsdf_setup(sf, h.ns, h.nsm, h.ng, wo, S.bsdf_tab, wl.lam);
        Pol pol_n;
        if (FC_POL) { bc.pol_on = U.pol.x > 0.0f; bc.pol = pol; }

        // Shadow Terminator（x Geometry Offset, y Shading Offset の倍率）
        float2 term = float2(S.objects[obj_of(S, h.inst, h.tri)].pass.w, S.objects[obj_of(S, h.inst, h.tri)].gsub.w);
        bc.term_f = term.y;
        // 光が両側から来うる面（透過・Translucent）。光源の選び方で面の裏を捨てない
        bool two_sided = sf.trans > 0.0f || bc.dt_p > 0.0f;
        RayOrg p_out = org_from(h, bc.ng);   // wo 側
        RayOrg p_in = org_from(h, -bc.ng);   // 裏側
        // 光沢がほぼ鏡面だけなら光源サンプリングは無駄なので省く
        bool smooth_only = (bc.p[L_DIFFUSE] == 0.0f) && (bc.p[L_SSS] == 0.0f) && (bc.p[L_SHEEN] == 0.0f) && bc.ax * bc.ay < 0.002f * 0.002f && (bc.p[L_COAT] == 0.0f || sf.coat_alpha < 0.002f) && !is_uru_g(sf.flags);

        // コースティクスの光子: 最初の拡散面で集める。その後の鏡・ガラスでは、光源・環境の光を足さない
        bool ph_film = false;
        if (ph_on) {
            // 水たまり（段階 91）: 水面の反射か、下の地面かを先に選ぶ
            if (ph_wet && bc.p[L_COAT] > 0.0f) {
                float q = bc.p[L_COAT];
                ph_film = sp.next().x < q;
                ph_pick(bc, ph_film);
                thr /= ph_film ? q : 1.0f - q;
                if (ph_film) smooth_only = true;
            }
            if (lm.reg1.w == 1u || ph_film) {
                ph_drop = (ph_cs == 1u || ph_cs == 3u) && (U.ph_n.z & 2u) == 0u;
            } else {
                if ((ph_cs == 0u || ph_cs >= 3u) && (U.ph_n.z & 1u) == 0u) {
                    if (day_on(U)) L += ph_gather_day(S, U, ph_map, ph_heads, lgo, h.p, bc, sf, wo, thr);
                    else L += thr * ph_gather(U, ph_map, ph_heads, h.p, bc, sf, wo);
                }
                ph_cs = ph_cs == 0u || ph_cs >= 3u ? 1u : 2u;
                ph_drop = false;
            }
        }

        if (!aov_done && (!smooth_only || ph_film || bounce >= 4u)) {
            float3 alb = wl_on ? alb_rgb : surf_albedo(sf);
            aov_albedo = clamp(aov_thr * sf.bsdf_w * alb, 0.0f, 1.0f);
            aov_normal = bc.n;
            if (FC_NURE && (sf.flags & SF_NURE) != 0u) aov_normal = normalize(mix(bc.nd, bc.n, sf.film_t));
            // 箔（段階 41）: 1 枚・1 片ごとの傾きは数度しかなく、デノイザーが境目をならしてしまうので、この手がかりだけ 6 倍に傾ける
            if (is_raden(sf.flags) || is_uru_g(sf.flags)) aov_normal = bc.mg.xyz;
            else if (FC_HAKU && (sf.flags & SF_HAKU) != 0u) aov_normal = normalize(bc.ng + 6.0f * (bc.n - bc.ng));
            aov_done = true;
        }

        // 光源サンプリングの影レイが裏へ抜けるときの媒質（この面にボリュームがあれば出入りする）
        VolStack vs_in = vs;
        if ((vfl & 1u) != 0u) vol_cross(vs_in, obj_of(S, h.inst, h.tri), h.mat, dot(rd, h.ng) < 0.0f);

        float3 wi, f;
        float pdf;
        int lobe;
        bool dead = false;
        // 向きの学習: 学習した分布を混ぜる割合
        float gg = gd_on ? gd_frac(U, gd_cdf, gslot, bc, sf, smooth_only) : 0.0f;
        float pdf_b = 0.0f;   // BSDF だけの pdf（Filter Glossy 用）
        // 障子越しの光（段階 31）: 直前の点が障子のセルを選べたなら、ここ（障子）からの環境光の光源サンプリングは
        // 直前の点の「障子の点を選ぶ」方と MIS で分ける（tl_wa はこちらの重み）
        float tl_wa = 1.0f;
        bool tl_here = false;
        if (FC_TL && prev_tl) {
            float pt = tl_pdf_at(S, h.inst, h.tri, h.bary, prev_p, rd, length(h.p - prev_p));
            if (pt > 0.0f) tl_wa = power_heuristic(prev_pdf, pt);
        }
        // 光源の届きやすさの学習（段階 52）: 調べ方ごとに、行うかどうかを決める乱数（1 つの値をずらして使う）
        bool gl_on = gd_on && gslot != GD_NONE, gl_add = gl_on && grec_i != GD_NONE;
        float ugl = gl_on ? sp.next().x : 0.0f;
        // サブサーフェスを選んだら、ランダムウォークで出た点を白い拡散面として、光源サンプリングと反射をもう一度する
        for (uint sss_pass = 0; sss_pass < 2u; sss_pass++) {
            if (!smooth_only) {
                // --- 解析的な光源（ライトツリーのときはサンだけ） ---
                uint first = 0, count = lt_l ? U.lt.z : nlights;
                if (nlights > light_all(U) && !lt_l) {
                    float2 us = sp.next();
                    first = min(uint(us.x * float(nlights)), nlights - 1u);
                    count = 1;
                }
                for (uint k = 0; k < count; k++) {
                    GLight Lt = S.lights[first + k];
                    LightSample ls;
                    float2 ulg = sp.next();
                    if (!mask_has(Lt.link.xy, recv) || ph_drop) continue;
                    uint gs = nlights > light_all(U) && !lt_l ? 3u : 3u + min(k, 7u);
                    float gq = gl_on ? gd_nee(U, gd_cdf, gslot, gs, thr, gd_I) : 1.0f;
                    if (gq < 1.0f && fract(ugl + 0.6180340f * float(gs)) >= gq) continue;
                    if (!sample_light(S, Lt, h.p, two_sided ? float3(0.0f) : bc.n, ulg, ls)) continue;
                    ls.Li = wl_lamp(S, U, wl_on, wl, Lt.ext.y, ls.bb, ls.Li);
                    float pb;
                    float3 f = bsdf_eval(bc, sf, wo, ls.wi, pb);
                    float fg = 0.0f;
                    if (is_yuki(sf.flags) && sss_pass == 0u && (Lt.pos.w == 1.0f ? Lt.spot.w < 1e-4f : Lt.pos.w != 3.0f && Lt.pos.w < 4.0f && Lt.dir.w < 0.014f * ls.dist)) {
                        fg = yuki_glint(bc, sf, wo, ls.wi);
                        f += fg;
                    }
                    pb = gd_mix(gd_cdf, gslot, gg, ls.wi, pb);
                    if (max3(f) <= 0.0f) continue;
                    RayOrg o = shadow_org<Inst>(S, h, bc, term.x, ls.wi, p_out, p_in);
                    float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, o, ls.wi, ls.dist * 0.9999f, dot(ls.wi, bc.ng) > 0.0f ? vs : vs_in, Lt.link.zw);
                    if (max3(vis) <= 0.0f) continue;
                    float3 c;
                    if (ls.pdf == 0.0f) {
                        c = f * ls.Li * vis / n_light_inv;
                    } else {
                        // シャドウリンクのある光源は反射で当たっても数えないので、光源サンプリングだけで数える
                        float pl = ls.pdf * n_light_inv;
                        float mw = all(Lt.link.zw == 0xffffffffu) ? power_heuristic(pl, pb) : 1.0f;
                        c = f * ls.Li * vis * mw / pl;
                    }
                    float3 cc = clamp_wl(thr * c * ((Lt.pos.w == 1.0f || (FC_FLAME && Lt.pos.w >= 4.0f)) && sss_pass == 0u ? tl_wa : 1.0f), limit, wl_on, wl) / gq;
                    if (FC_GUIDE && gl_add) gd_nee_add(gd_acc, gslot, gs, thr, cc, gq);
                    L += cc;
                    // カメラから直に見える雪のきらめき（段階 72）: 画素より小さい光の点なので、デノイズで消さないように別に数える
                    if (fg > 0.0f && bounce == 0u) L_pt += cc * (fg / max3(f));
                    if (lg_on) lgo.add(Lt.ext.y, wl_o(wl_on, wl, cc));
                }
                // --- 環境光 ---
                if (U.misc.y != 0u || max3(U.world.xyz) > 0.0f) {
                    float2 ue = sp.next();
                    // 光源として選ばないときは乱数だけ進める（pe = 0 で何もしない）
                    float pe = 0.0f;
                    float3 wi = float3(0.0f, 0.0f, 1.0f);
                    float gq = gl_on ? gd_nee(U, gd_cdf, gslot, 0u, thr, gd_I) : 1.0f;
                    if (env_light_on(U) && !(gq < 1.0f && ugl >= gq)) wi = env_sample(S, U, ue, pe);
                    if (pe > 0.0f && !ph_drop) {
                        float pb;
                        Pol pe_n;
                        float3 f = bsdf_eval(bc, sf, wo, wi, pb, -1, FC_POL && U.skypol.x > 0.0f ? &pe_n : nullptr);
                        float fg = 0.0f;
                        if (FC_SKY && is_yuki(sf.flags) && sss_pass == 0u && U.bg_sun.w > 0.0f && env_sun_pdf(U, wi) > 0.0f) {
                            fg = yuki_glint(bc, sf, wo, wi);
                            f += fg;
                        }
                        pb = gd_mix(gd_cdf, gslot, gg, wi, pb);
                        if (max3(f) > 0.0f) {
                            RayOrg o = shadow_org<Inst>(S, h, bc, term.x, wi, p_out, p_in);
                            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, o, wi, INFINITY, dot(wi, bc.ng) > 0.0f ? vs : vs_in);
                            if (max3(vis) > 0.0f) {
                                float3 ce;
                                if (day_on(U)) ce = day_add(S, U, lgo, wi, thr * f * vis * power_heuristic(pe, pb) * (sss_pass == 0u ? tl_wa : 1.0f) / (pe * gq), limit, wl_on, wl, FC_POL ? &pe_n : nullptr);
                                else {
                                    float3 le = wl_env(S, U, wl_on, wl, wi);
                                    if (FC_POL) le = env_pol(S, U, wl_on, wl, wi, le, pe_n);
                                    ce = clamp_wl(thr * f * le * vis * power_heuristic(pe, pb) * (sss_pass == 0u ? tl_wa : 1.0f) / pe, limit, wl_on, wl) / gq;
                                }
                                if (FC_GUIDE && gl_add) gd_nee_add(gd_acc, gslot, 0u, thr, ce, gq);
                                L += ce;
                                if (fg > 0.0f && bounce == 0u) L_pt += ce * (fg / max3(f));
                                if (lg_on && !day_on(U)) lgo.add(U.pass.w, wl_o(wl_on, wl, ce));
                            }
                        }
                    }
                }
                // --- ライトツリー（段階 9）: 点・スポット・エリア・発光三角形から 1 つ選ぶ ---
                if (FC_LT && U.lt.x > 0u) {
                    float2 us = sp.next();
                    float2 ul = sp.next();
                    bool tr = two_sided;
                    EmitPick ep;
                    float gq = gl_on ? gd_nee(U, gd_cdf, gslot, 2u, thr, gd_I) : 1.0f;
                    uint nr = ris_n(U);
                    if (nr > 1u) {
                        // 候補を比べて 1 つに絞る（段階 128）
                        if (!(gq < 1.0f && fract(ugl + 0.2360680f) >= gq)) {
                            LightPick lp;
                            lp.init(us.y);
                            for (uint k = 0; k < nr; k++) {
                                if (!lt_pick<Inst>(S, h.p, tr ? float3(0.0f) : bc.n, tr, recv, ris_us(us, k, nr), ris_ul(ul, k), ep TM_ARG(vs.tm)) ||
                                    (ep.tri && ep.ts.inst == h.inst && ep.ts.tri == h.tri) || (!ep.tri && ph_drop)) continue;
                                float pb;
                                float3 f = bsdf_eval(bc, sf, wo, ep.wi, pb);
                                if (!(max3(f) > 0.0f)) continue;
                                pb = gd_mix(gd_cdf, gslot, gg, ep.wi, pb);
                                float3 le = ep.tri ? emit_tri_wl<Inst>(S, U, ep.ts, pi, wl_on, wl) : wl_light(wl_on, wl, ep.bb, ep.Le);
                                float mw = ep.delta || !all(ep.sm == 0xffffffffu) ? 1.0f : power_heuristic(ep.pdf, pb);
                                float3 c = f * le * mw / ep.pdf;
                                lp.add(ep, c, dot(abs(thr * c), float3(1.0f)));
                            }
                            if (lp.w > 0.0f) {
                                float3 wi = lp.wi;
                                RayOrg o = shadow_org<Inst>(S, h, bc, term.x, wi, p_out, p_in);
                                float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, o, wi, lp.dist, dot(wi, bc.ng) > 0.0f ? vs : vs_in, lp.sm, lp.tgt);
                                if (max3(vis) > 0.0f) {
                                    float3 cc = clamp_wl(thr * lp.value(nr) * vis, limit, wl_on, wl) / gq;
                                    if (FC_GUIDE && gl_add) gd_nee_add(gd_acc, gslot, 2u, thr, cc, gq);
                                    L += cc;
                                    if (lg_on) lgo.add(lp.lg, wl_o(wl_on, wl, cc));
                                }
                            }
                        }
                    } else if (!(gq < 1.0f && fract(ugl + 0.2360680f) >= gq) && lt_pick<Inst>(S, h.p, tr ? float3(0.0f) : bc.n, tr, recv, us, ul, ep TM_ARG(vs.tm)) &&
                        !(ep.tri && ep.ts.inst == h.inst && ep.ts.tri == h.tri) && (ep.tri || !ph_drop)) {
                        float pb;
                        float3 f = bsdf_eval(bc, sf, wo, ep.wi, pb);
                    pb = gd_mix(gd_cdf, gslot, gg, ep.wi, pb);
                        if (max3(f) > 0.0f) {
                            RayOrg o = shadow_org<Inst>(S, h, bc, term.x, ep.wi, p_out, p_in);
                            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, o, ep.wi, ep.dist, dot(ep.wi, bc.ng) > 0.0f ? vs : vs_in, ep.sm, ep.tgt);
                            if (max3(vis) > 0.0f) {
                                float3 le = ep.tri ? emit_tri_wl<Inst>(S, U, ep.ts, pi, wl_on, wl) : wl_light(wl_on, wl, ep.bb, ep.Le);
                                float mw = ep.delta || !all(ep.sm == 0xffffffffu) ? 1.0f : power_heuristic(ep.pdf, pb);
                                float3 c = f * le * vis * mw / ep.pdf;
                                float3 cc = clamp_wl(thr * c, limit, wl_on, wl) / gq;
                                if (FC_GUIDE && gl_add) gd_nee_add(gd_acc, gslot, 2u, thr, cc, gq);
                                L += cc;
                                if (lg_on) lgo.add(ep.lg, wl_o(wl_on, wl, cc));
                            }
                        }
                    }
                }
                // --- 発光メッシュ（ライトツリーを使わないとき） ---
                if (FC_EMIT && U.misc.z > 0u && (!FC_LT || (U.lt.y & 2u) == 0u)) {
                    float2 ut = sp.next();
                    float2 ub = sp.next();
                    uint k = upper_bound(S.emit_cdf, U.misc.z, ut.x);
                    uint2 et = S.emit_list[k];
                    uint eo = obj_of(S, et.x, et.y);
                    uint4 em_mask = links ? S.objects[eo].mask : uint4(0xffffffffu);
                    TriSample ts;
                    float gq = gl_on ? gd_nee(U, gd_cdf, gslot, 2u, thr, gd_I) : 1.0f;
                    if (!(gq < 1.0f && fract(ugl + 0.2360680f) >= gq) && !(et.x == h.inst && et.y == h.tri) && mask_has(em_mask.xy, recv) && emit_tri_point<Inst>(S, k, h.p, ub, ts TM_ARG(vs.tm))) {
                        float pl = emit_pdf_of(S, et.x, et.y) * ts.area * ts.pdf;
                        float3 wi = ts.wi;
                        float pb;
                        float3 f = bsdf_eval(bc, sf, wo, wi, pb);
                        pb = gd_mix(gd_cdf, gslot, gg, wi, pb);
                        if (pl > 0.0f && max3(f) > 0.0f) {
                            RayOrg o = shadow_org<Inst>(S, h, bc, term.x, wi, p_out, p_in);
                            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, o, wi, ts.dist, dot(wi, bc.ng) > 0.0f ? vs : vs_in, em_mask.zw, uint2(et.x, et.y));
                            if (max3(vis) > 0.0f) {
                                float3 le = emit_tri_wl<Inst>(S, U, ts, pi, wl_on, wl);
                                float mw = all(em_mask.zw == 0xffffffffu) ? power_heuristic(pl, pb) : 1.0f;
                                float3 cc = clamp_wl(thr * f * le * vis * mw / pl, limit, wl_on, wl) / gq;
                                if (FC_GUIDE && gl_add) gd_nee_add(gd_acc, gslot, 2u, thr, cc, gq);
                                L += cc;
                                if (lg_on) lgo.add(S.objects[eo].link.z, wl_o(wl_on, wl, cc));
                            }
                        }
                    }
                }
            }

            // --- 障子越しの光（段階 31）: Translucent の面のセルの上の点 y を選び、y から空・太陽へもう 1 本影の光線を
            // 飛ばす。部屋の中の点から太陽への影の光線は必ず障子に遮られるので、BSDF でたまたま障子に当たって、そこで
            // 環境光を光源サンプリングするのを待つしかなかった分を、こちらからも数える（その分と MIS で分ける）。
            // 次の面で光源サンプリングができる（バウンスの上限に達していない）ときだけ
            // （ボリューム・霧・アルファはシーンにあるかで決める。関数定数で決めると、汎用のパイプラインと絵が変わる）
            tl_here = FC_TL && !(FC_VOL && (U.vol.y != 0u || U.vol_wa.w > 0.0f)) && !(FC_FOG && U.fog.x > 0.0f) && !FC_KEMURI &&
                      !(FC_ALPHA && (U.misc.w & 1u) != 0u) && !links && !ph_on && U.tl.x > 0u &&
                      !smooth_only && bc.p[L_SSS] == 0.0f &&
                      bounce < U.bounces.x && nd < U.bounces.y && ng < U.bounces.z && nt < U.bounces.w;
            if (tl_here) {
                float2 uc = sp.next(), up = sp.next(), ue2 = sp.next(), ul2 = sp.next();
                float gq = gl_on ? gd_nee(U, gd_cdf, gslot, 1u, thr, gd_I) : 1.0f;
                if (!(gq < 1.0f && fract(ugl + 0.6180340f) >= gq)) {
                uint c = upper_bound(S.tl_cdf, U.tl.x, uc.x);
                GTlCell C = S.tl_cells[c];
                uint yi = as_type<uint>(C.v0.w), yt = as_type<uint>(C.v1.w);
                float3 cn = cross(C.v1.xyz - C.v0.xyz, C.v2.xyz - C.v0.xyz);
                float cln = length(cn);
                float cu, cv, yd, yp_sa;
                float3 yw;
                if (C.v2.w > 0.0f && cln > 0.0f && !(yi == h.inst && yt == h.tri) &&
                    tri_sample_point(C.v0.xyz, C.v1.xyz, C.v2.xyz, cn, cln, 0.5f * cln, h.p, up, cu, cv, yw, yd, yp_sa)) {
                    float pB = C.v2.w * yp_sa;
                    float pa;
                    float3 fx = bsdf_eval(bc, sf, wo, yw, pa);
                    pa = gd_mix(gd_cdf, gslot, gg, yw, pa);
                    if (max3(fx) > 0.0f && pB > 0.0f && isfinite(pB)) {
                        RayOrg o = shadow_org<Inst>(S, h, bc, term.x, yw, p_out, p_in);
                        float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, o, yw, yd, dot(yw, bc.ng) > 0.0f ? vs : vs_in,
                                                                uint2(0xffffffffu), uint2(yi, yt));
                        if (max3(vis) > 0.0f) {
                            float3 dl[DAY_MAX + 1u];
                            if (FC_DAY) for (uint k = 0; k <= DAY_MAX; k++) dl[k] = 0.0f;
                            float3 ly = tl_far<Accel, Isect, Inst>(S, U, accel, C, cu, cv, yw, yd, ue2, ul2, bounce, nd, ng, ntr, nt, wl_on, wl, gd_keys, gd_cdf, dl TM_ARG(vs.tm));
                            if (day_on(U)) {
                                float3 c = thr * fx * vis * (power_heuristic(pB, pa) / pB);
                                float3 sum = 0.0f;
                                for (uint k = 0; k <= U.day.x; k++) {
                                    float3 v = clamp_wl(c * dl[k], U.clampv.y, wl_on, wl) / gq;
                                    lgo.add(k + 1u, wl_o(wl_on, wl, v));
                                    sum += v;
                                }
                                L += sum;
                                if (FC_GUIDE && gl_add) gd_nee_add(gd_acc, gslot, 1u, thr, sum, gq);
                            } else if (max3(ly) > 0.0f) {
                                float3 cc = clamp_wl(thr * fx * vis * ly * (power_heuristic(pB, pa) / pB), U.clampv.y, wl_on, wl) / gq;
                                L += cc;
                                if (FC_GUIDE && gl_add) gd_nee_add(gd_acc, gslot, 1u, thr, cc, gq);
                                if (lg_on) lgo.add(U.pass.w, wl_o(wl_on, wl, cc));
                            }
                        }
                    }
                }
                }
            }

            // --- BSDF サンプリングで次の方向 ---
            float2 ub = sp.next();
            float2 ulb = sp.next();
            if (FC_GUIDE && gg > 0.0f && ulb.y < gg) {
                // 学習した分布から選ぶ。バウンスの数え方（拡散か光沢か）は、BSDF から選んだときと同じ割合になるように決める
                wi = gd_sample(gd_cdf, gslot, ub);
                f = bsdf_eval(bc, sf, wo, wi, pdf, -1, &pol_n);
                float cd = dot(wi, bc.nd);
                float pl = (sf.flags & SF_IGUSA) != 0u ? bc.p[L_DIFFUSE] * pdf
                         : cd < 0.0f && bc.dt_p > 0.0f ? pdf   // 拡散透過の裏側（和紙のまっすぐ抜ける成分も拡散に数える）
                         : bc.p[L_DIFFUSE] * (1.0f - bc.mp) * (1.0f - bc.dt_p) * max(cd, 0.0f) * INV_PI;
                lobe = ulb.x * pdf <= pl ? L_DIFFUSE : bc.p[L_SHEEN] > 0.0f ? L_SHEEN : bc.p[L_GLASS] > 0.0f ? L_GLASS : L_SPEC;
                bool refr = lobe == L_DIFFUSE ? cd < 0.0f : lobe == L_GLASS && dot(wi, bc.n_out) * dot(wo, bc.n_out) < 0.0f;
                if (!(pdf > 0.0f) || max3(f) <= 0.0f || (dot(wi, bc.ng) < 0.0f) != refr) { dead = true; break; }
            } else if (!bsdf_sample(bc, sf, wo, ub, ulb.x, wi, f, pdf, lobe, &pol_n)) { dead = true; break; }
            pdf_b = pdf;
            if (lobe != L_SSS) {
                float pm = gd_mix(gd_cdf, gslot, gg, wi, pdf);
                // い草の面の f は「向きを選んだ重み × pdf」なので、混ぜた pdf で割れば、どちらから選んでも偏らない
                pdf = pm;
            }
            if (!FC_SSS || lobe != L_SSS) break;
            if (sss_pass > 0u) { dead = true; break; }

            // --- サブサーフェス（Cycles のランダムウォーク）---
            float3 alb = clamp(sf.base, 0.0f, 1.0f);
            thr *= bc.w[L_SSS] * alb / bc.p[L_SSS];
            if (FC_POL && bc.pol_on) thr *= pol_exit(bc, pol_top(bc, sf), wo);   // 出口は、このあと偏りのない拡散面
            uint method = uint(lm.sss2.w);
            float s_ior = clamp(lm.sss2.y, 1.01f, 3.8f);
            float s_alpha = method == 2u ? 1.0f : lm.sss2.z;
            float s_g = method == 1u ? clamp(lm.sss2.x, -0.99f, 0.99f) : clamp(lm.sss2.x, -0.99f, 0.9f);
            uint2 xid;
            float2 xb;
            float3 xd;
            if (method == 3u) {
                // Christensen-Burley: 円盤サンプリング（入口の屈折はしない）
                if (!sss_disk<Accel, Isect, Inst>(S, accel, sp, obj_of(S, h.inst, h.tri), h.p, bc.ng,
                                                  dot(wo, h.ng) < 0.0f, wl_c(wl_on, wl, lm.sss.xyz), thr, xid, xb, xd)) { dead = true; break; }
            } else {
            // 入口: 粗い誘電体の屈折で中へ進む向きを選ぶ（肌は半分の確率で拡散）
            float2 ue = sp.next();
            float3 D;
            if (method == 2u && ue.x < 0.5f) {
                float2 dd = sample_disk(float2(ue.x * 2.0f, ue.y));
                float3 t2, b2;
                make_frame(-bc.n, t2, b2);
                D = normalize(t2 * dd.x + b2 * dd.y - bc.n * sqrt(max(0.0f, 1.0f - dot(dd, dd))));
            } else {
                if (method == 2u) ue.x = 2.0f * (ue.x - 0.5f);
                if (dot(bc.n, wo) <= 0.0f) { dead = true; break; }
                float3 li = to_local(wo, bc.t, bc.b, bc.n);
                float3 H = to_world(ggx_sample_vndf(li, max(s_alpha, ALPHA_MIN), ue), bc.t, bc.b, bc.n);
                float neta = 1.0f / s_ior;
                float cos_hi = dot(H, wo);
                float arg = 1.0f - neta * neta * (1.0f - cos_hi * cos_hi);
                float nK = neta * cos_hi - max(sqrt(max(arg, 0.0f)), 1e-7f);
                D = normalize(-(neta * wo) + nK * H);
            }
            if (dot(bc.ng, D) >= 0.0f) { dead = true; break; }
            if (!sss_walk<Accel, Isect, Inst>(S, accel, sp, obj_of(S, h.inst, h.tri), h.p, p_in, bc.n, D, alb,
                                              wl_c(wl_on, wl, lm.sss.xyz), s_g, s_ior, method, thr, xid, xb, xd)) { dead = true; break; }
            }
            // 出口: 白い拡散面（法線マップ・ノードの法線は使う）。発光は足さない（Cycles と同じ）
            Hit hx = make_hit<Inst>(S, xid.x, xid.y, xb TM_ARG(vs.tm));
            if ((FC_NODES && S.mats[hx.mat].reg1.y != OPD_NONE && S.mats[hx.mat].prog.y > 0u) || (FC_MIX && S.mats[hx.mat].mix.y > 0u)) {
                NodeTrace<Accel, Isect, Inst> ntx = make_node_trace<Accel, Isect, Inst>(accel, sp, min_pdf);
                Surf tmp = eval_surface<Inst>(S, U, hx, xd, pi, 0.5f, ntx);
                (void)tmp;
            }
            apply_normal_map(S, hx);
            h = hx;
            sf = white_diffuse();
            wo = xd;
            bc = bsdf_setup_white(h.ns, h.nsm, h.ng, wo, S.bsdf_tab);
            term = float2(S.objects[obj_of(S, h.inst, h.tri)].pass.w, S.objects[obj_of(S, h.inst, h.tri)].gsub.w);
            bc.term_f = term.y;
            p_out = org_from(h, bc.ng);
            p_in = org_from(h, -bc.ng);
            smooth_only = false;
            vs_in = vs;
        }
        if (dead) { term = 1; PATH_END; }
        // 光子では数えなかった水面の反射（段階 91）: この先の光は、ふつうに足す
        if (ph_film && (ph_cs == 1u || ph_cs == 3u) && !ph_film_ok(h.ng, wi, wo)) { ph_cs = ph_cs == 1u ? 2u : 0u; ph_drop = false; }
        bool transmit = dot(wi, bc.ng) < 0.0f;
        {
            bool diffuse_lobe = lobe == L_DIFFUSE || lobe == L_SHEEN;   // シーンは Cycles でも拡散のラベル
            uint nf = diffuse_lobe ? 4u : transmit ? 64u : 8u;
            if (!transmit) nf |= 32u;
            float la = lobe == L_COAT ? sf.coat_alpha : sqrt(bc.ax * bc.ay);
            if (!diffuse_lobe && la <= 2.0f * ALPHA_MIN) nf |= 16u;
            pflags = nf;
        }
        float3 wgt = f / pdf;
        if (FC_GUIDE && grec_i != GD_NONE && bc.p[L_SSS] == 0.0f) {
            grec[grec_i].bin = gd_bin(wi);
            grec[grec_i].thr1 = (thr.x + thr.y + thr.z) / 3.0f;
            grec[grec_i].L1 = (L.x + L.y + L.z) / 3.0f;
            grec[grec_i].pdf = pdf;
        }
        thr *= wgt;
        if (FC_POL) pol = pol_n;
        if (!aov_done && !wl_on) aov_thr *= clamp(wgt, 0.0f, 1.0f);
        if (!all(isfinite(thr))) { term = 2; PATH_END; }

        // 上限を超えたら、この光線は次に当たった先の発光だけを数えて終える（Cycles と同じく、上限 N なら
        // N + 1 回めの散乱の光線まで発光を拾う）
        bounce++;
        if (bounce > U.bounces.x) term_after = true;
        if (lobe == L_DIFFUSE || lobe == L_SHEEN) { nd++; if (nd > U.bounces.y) term_after = true; }
        else if (transmit) { nt++; if (nt > U.bounces.w) term_after = true; }
        else { ng++; if (ng > U.bounces.z) term_after = true; }

        // ボリュームのある面を屈折で抜けたら出入りする
        if (transmit && (vfl & 1u) != 0u) vol_cross(vs, obj_of(S, h.inst, h.tri), h.mat, dot(rd, h.ng) < 0.0f);
        after_scatter = false;
        if (FC_KIRI) {
            vs.kf = aov_done ? kiri_kcut(U) : U.kiri.x;   // 面で反射したら、減らした霧の濃さを戻す（カメラからの鏡などの先は、もとの濃さ）
            kb = 0u;
        }
        kq_skip = false;
        prev_pdf = pdf;
        prev_n = two_sided ? float3(0.0f) : bc.n;
        prev_p = h.p;
        prev_tl = tl_here;
        prev_nee = !smooth_only;
        prev_recv = recv;
        min_pdf = min(min_pdf, FC_GUIDE ? pdf_b : pdf);
        RayOrg no = p_out;
        if (transmit) no = p_in;
        back = 0.0f;
        ro = no.p;
        self = no.self;
        rd = wi;
    }
#undef PATH_END
}

// 形状が 1 つ（単位行列のインスタンス 1 つ）のとき: BLAS を直接たどる（2 段の AS より 2 割ほど速い）
#ifndef MB
kernel void render_prim(
    uint2 gid [[thread_position_in_grid]],
    constant Uniforms& U [[buffer(0)]],
    primitive_acceleration_structure accel [[buffer(1)]],
    constant Scene& S [[buffer(2)]],
    device float4* acc_color [[buffer(3)]],
    device float4* acc_albedo [[buffer(4)]],
    device float4* acc_normal [[buffer(5)]],
    device float4* acc_aux [[buffer(6)]],
    device float4* acc_data [[buffer(7)]],
    device float4* acc_lg [[buffer(8)]],
    device const Photon* ph_map [[buffer(9)]],
    device const uint* ph_heads [[buffer(10)]],
    device atomic_uint* gd_keys [[buffer(15)]],
    device atomic_float* gd_acc [[buffer(16)]],
    device const float* gd_cdf [[buffer(17)]],
    device const float* lb_a [[buffer(18)]],
    device const uint* act [[buffer(19)]])
{
    render_impl<primitive_acceleration_structure, intersector<triangle_data>, false>(gid, U, accel, S, acc_color, acc_albedo, acc_normal, acc_aux, acc_data, acc_lg, ph_map, ph_heads, gd_keys, gd_acc, gd_cdf, lb_a, act);
}
#endif

// インスタンス AS をたどる
kernel void render_inst(
    uint2 gid [[thread_position_in_grid]],
    constant Uniforms& U [[buffer(0)]],
    INST_ACCEL accel [[buffer(1)]],
    constant Scene& S [[buffer(2)]],
    device float4* acc_color [[buffer(3)]],
    device float4* acc_albedo [[buffer(4)]],
    device float4* acc_normal [[buffer(5)]],
    device float4* acc_aux [[buffer(6)]],
    device float4* acc_data [[buffer(7)]],
    device float4* acc_lg [[buffer(8)]],
    device const Photon* ph_map [[buffer(9)]],
    device const uint* ph_heads [[buffer(10)]],
    device atomic_uint* gd_keys [[buffer(15)]],
    device atomic_float* gd_acc [[buffer(16)]],
    device const float* gd_cdf [[buffer(17)]],
    device const float* lb_a [[buffer(18)]],
    device const uint* act [[buffer(19)]])
{
    render_impl<INST_ACCEL, intersector<INST_TAGS>, true>(gid, U, accel, S, acc_color, acc_albedo, acc_normal, acc_aux, acc_data, acc_lg, ph_map, ph_heads, gd_keys, gd_acc, gd_cdf, lb_a, act);
}

// 止まっているオブジェクトをすべて合わせた形状 1 つのとき: 合わせた BLAS を直接たどり、
// 当たったら元のインスタンスと三角形に戻して陰影を計算する（インスタンス AS は 1 つでも 2 割ほど遅い）
#ifndef MB
kernel void render_merged(
    uint2 gid [[thread_position_in_grid]],
    constant Uniforms& U [[buffer(0)]],
    primitive_acceleration_structure accel [[buffer(1)]],
    constant Scene& S [[buffer(2)]],
    device float4* acc_color [[buffer(3)]],
    device float4* acc_albedo [[buffer(4)]],
    device float4* acc_normal [[buffer(5)]],
    device float4* acc_aux [[buffer(6)]],
    device float4* acc_data [[buffer(7)]],
    device float4* acc_lg [[buffer(8)]],
    device const Photon* ph_map [[buffer(9)]],
    device const uint* ph_heads [[buffer(10)]],
    device atomic_uint* gd_keys [[buffer(15)]],
    device atomic_float* gd_acc [[buffer(16)]],
    device const float* gd_cdf [[buffer(17)]],
    device const float* lb_a [[buffer(18)]],
    device const uint* act [[buffer(19)]])
{
    render_impl<primitive_acceleration_structure, intersector<triangle_data>, true>(gid, U, accel, S, acc_color, acc_albedo, acc_normal, acc_aux, acc_data, acc_lg, ph_map, ph_heads, gd_keys, gd_acc, gd_cdf, lb_a, act);
}
#endif

// ---------------------------------------------------------------------------
// コースティクスの光子を飛ばす（段階 22）
// ---------------------------------------------------------------------------

// 点 x から的 t（鏡・ガラスを囲む球。半径を grow だけ広げる）へ向かう円錐の 1 − cos(半角)（中にいれば 2 = 全方向）
inline float ph_cone(float3 x, float4 t, float grow, thread float3& axis) {
    float3 d = t.xyz - x;
    float d2 = dot(d, d);
    float R = t.w + grow;
    if (d2 <= R * R) { axis = float3(0.0f, 0.0f, 1.0f); return 2.0f; }
    axis = d * rsqrt(d2);
    float s2 = R * R / d2;
    return s2 / (1.0f + sqrt(1.0f - s2));
}

// x から出る向きを、的への円錐を立体角に比例して選んで合わせた分布から選ぶ。
// pdf = （向きを含む円錐の数）/ 立体角の和。どの的にも向かわない向きは鏡・ガラスに当たらないので選ばなくてよい
inline bool ph_sample_dir(constant Uniforms& U, device const float4* tg, float3 x, float grow, float2 u,
                          thread float3& w, thread float& pdf) {
    uint n = U.ph_n.x;
    float tot = 0.0f;
    float3 ax;
    for (uint j = 0; j < n; j++) tot += ph_cone(x, tg[j], grow, ax);
    if (!(tot > 0.0f)) return false;
    float target = u.x * tot, acc = 0.0f, om = 0.0f;
    float3 axis = float3(0.0f, 0.0f, 1.0f);
    for (uint j = 0; j < n; j++) {
        float o = ph_cone(x, tg[j], grow, ax);
        if (target < acc + o || j + 1u == n) { om = o; axis = ax; u.x = clamp((target - acc) / o, 0.0f, 0.99999994f); break; }
        acc += o;
    }
    float cos_t = 1.0f - u.x * om;
    float sin_t = sqrt(max(0.0f, 1.0f - cos_t * cos_t));
    float phi = 2.0f * PI * u.y;
    float3 t, b;
    make_frame(axis, t, b);
    w = normalize(t * (cos(phi) * sin_t) + b * (sin(phi) * sin_t) + axis * cos_t);
    uint cnt = 0;
    for (uint j = 0; j < n; j++) {
        float o = ph_cone(x, tg[j], grow, ax);
        float3 dd = w - ax;
        if (o >= 2.0f || 0.5f * dot(dd, dd) <= o * 1.0001f) cnt++;
    }
    pdf = float(max(cnt, 1u)) / (2.0f * PI * tot);
    return true;
}

// 平行な光（サン・環境）: 向き w に垂直な的の円盤から点を選び（円盤は半径の 2 乗に比例して選ぶ）、
// シーンを囲む球の外まで下げた点を出発点にする。pdf_a = （点を含む円盤の数）/ Σ πR²
inline bool ph_sample_disk(constant Uniforms& U, device const float4* tg, float3 w, float2 u, float ut,
                           thread float3& o, thread float& pdf_a) {
    uint n = U.ph_n.x;
    float tot = 0.0f;
    for (uint j = 0; j < n; j++) tot += tg[j].w * tg[j].w;
    if (!(tot > 0.0f)) return false;
    float target = ut * tot, acc = 0.0f;
    uint jj = n - 1u;
    for (uint j = 0; j < n; j++) {
        acc += tg[j].w * tg[j].w;
        if (target < acc) { jj = j; break; }
    }
    float3 t, b;
    make_frame(w, t, b);
    float2 q = sample_disk(u) * tg[jj].w;
    float3 p = tg[jj].xyz + t * q.x + b * q.y;
    uint cnt = 0;
    for (uint j = 0; j < n; j++) {
        float3 v = tg[j].xyz - p;
        float a = dot(v, w);
        if (dot(v, v) - a * a <= tg[j].w * tg[j].w * 1.0001f) cnt++;
    }
    pdf_a = float(max(cnt, 1u)) / (PI * tot);
    o = p + w * (dot(U.ph_b.xyz - p, w) - U.ph_b.w * 1.01f);
    return true;
}

// 空気と霧の中の光子（段階 106）: 鏡・ガラスを通った光子の道の区間 o + t·d（ta〜tb）で、空気に散った光をカメラへじかにつなぎ、写る画素に
// 足す。光子を集める半径がいらないので、ぼけない。w は区間の始まりでの光の量（W）。点は、画面に写る範囲の中から、カメラから見込む
// 角度で一様（equiangular）と、透過率に比べて の半々で選ぶ。
// 水滴の霧の、前へ散る山（段階 102）は、そのまま数えると、たまたまカメラの方へ進んだ光子が白い点になる。そこで、カメラまでの間に山で
// 散る光は、弱まったとみなさずに、散る回数と角度を選んで、写る場所をその分だけずらす（ph_nijimi。灯のまわりのにじみと同じもの）。
// 光の筋の色と形が出る、鏡・ガラスを出てから 1 回めの散乱（first）だけ、もとの濃さと色のついた位相関数を使う
inline float2 ph_nijimi(constant Scene& S, constant Uniforms& U, float3 p, float3 wc, float dist, thread Sampler& sp, thread bool& hit) {
    float kd = U.kiri.x - kiri_kcut(U);
    float2 k = kuuki_span(U, p, wc, 0.0f, dist), a = 0.0f;
    if (!(kd > 0.0f) || !(k.y > k.x)) return a;
    float tot = kd * kuuki_lens(U, p, wc, k.x, k.y).y, tau = 0.0f;
    for (uint i = 0u; i < 64u; i++) {
        float2 u = sp.next();
        tau -= log(max(1.0f - u.x, 1e-12f));
        if (tau >= tot) break;
        float f = kuuki_inv(U, 0.0f, kd, p, wc, k.x, k.y, tau) / dist;   // 散った点から、山で散る所までの割合
        for (uint j = 0u; j < 32u; j++) {
            // もとの位相関数で角度を選び、山の分だけ残す
            float2 v = sp.next();
            float c = kiri_sample_cos(S.kiri_tab, v.x);
            if (v.y * kiri_gray(S.kiri_tab, c) < U.mura.w * kiri_gray(S.kiri_tab + KIRI_CUT, c)) continue;
            float ph = 2.0f * PI * u.y;
            hit = true;
            a += acos(clamp(c, -1.0f, 1.0f)) * f * float2(cos(ph), sin(ph));
            break;
        }
    }
    return a;
}
inline float bh_filter(float x) {
    x *= 2.0f * PI;
    return (0.35875f + 0.48829f * cos(x) + 0.14128f * cos(2.0f * x) + 0.01168f * cos(3.0f * x)) * (1.0f / 0.35875f);
}
// 画素の中心からのずれで決まるフィルタの重みに比べて、画素を 1 つ選ぶ。w に重みの和を掛ける
inline int ph_pixel(float x, float width, float u, thread float& w) {
    int a = int(ceil(x - 0.5f - 0.5f * width)), b = int(floor(x - 0.5f + 0.5f * width));
    float sum = 0.0f;
    int k = a;
    for (int i = a; i <= b; i++) {
        float f = max(bh_filter((x - 0.5f - float(i)) / width), 0.0f) / width;
        if (!(f > 0.0f)) continue;
        sum += f;
        if (u * sum < f) { k = i; u = clamp(u * sum / f, 0.0f, 0.99999994f); } else { u = clamp((u - f / sum) / (1.0f - f / sum), 0.0f, 0.99999994f); }
    }
    w *= sum;
    return k;
}
template <typename Accel, typename Isect, bool Inst>
__attribute__((noinline)) void ph_to_camera(constant Scene& S, constant Uniforms& U, Accel accel, device atomic_float* acc, float3 o, float3 d,
                                            float ta, float tb, float3 w, bool first, bool aired, thread Sampler& sp, thread const VolStack& vs) {
    CAM_VARS
    CAM_AT(S, U, sp.tm);
    float2 ul = sp.next(), ut = sp.next(), uf = sp.next(), ur = sp.next();
    float3 F = CAM_F;
    float3 Rn = CAM_R / dot(CAM_R, CAM_R), Un = CAM_U / dot(CAM_U, CAM_U);
    // カメラの点（薄いレンズなら、絞りの中の 1 点）。描くときと同じ選び方
    float3 lo = 0.0f;
    float2 ap = 0.0f;
    bool dof = U.cam_shift.w > 0.0f;
    if (dof) {
        ap = (U.lens.x >= 3.0f || U.lens.z != 1.0f) ? sample_aperture(U, ul) : sample_disk(ul);
        lo = normalize(CAM_R) * (ap.x * U.cam_shift.w) + normalize(CAM_U) * (ap.y * U.cam_shift.w);
    }
    float3 C = CAM_P + lo;
    float2 full = float2(U.win.zw);
    float kf = FC_KIRI ? vs.kf : 0.0f;
    // 何度も散った光子がカメラのすぐそばを通ると、距離の 2 乗で割って、まれにとても明るい点になる。近くの球（半径 r0。散るまでの
    // 距離の 2%）の中で散る光だけは、球を通った光子の道の長さから光の強さを求め、どの画素にも同じに足す。足す所は、先頭の
    // 3 つの画素の 4 つめの値（Renderer::read が全体に配る）
    float r0 = 0.0f;
    if (!first) {
        float3 sr, sa;
        float3 ext = kuuki_sig(U, kuuki_lam(false, 0.0f), sr, sa);
        float sf = kuuki_at(U, C, kf, sr, sa);
        r0 = min(0.02f / max((!FC_KIRI || C.z < U.kuuki.w ? ext.y : 0.0f) + sf, 1e-9f), 0.25f);
        float3 oc = o - C;
        float b = dot(oc, d), h = r0 * r0 - dot(oc - b * d, oc - b * d);
        if (h > 0.0f) {
            float e0 = max(ta, -b - sqrt(h)), e1 = min(tb, -b + sqrt(h));
            if (e1 > e0) {
                float3 v = w * (sr + sa + sf) * kuuki_seg(U, vs.ku, kf, o, d, ta, e0) * kouchu_tr(U, o, d, 0.0f, e0) * ((e1 - e0) * 3.0f / (16.0f * PI * PI * r0 * r0));
                if (FC_MURA) v *= kiri_res(U, kf, o, d, ta, e0, vs.seed + 6u);
                if (all(isfinite(v))) for (uint i = 0u; i < 3u; i++) atomic_fetch_add_explicit(&acc[4u * i + 3u], v[i], memory_order_relaxed);
            }
        }
    }
    if (!dof) {
        // 描く窓に写る範囲だけに切る（窓の 4 辺の面。フィルタの幅だけ広げる）
        float2 m = 0.5f * U.clampv.z + 1.0f + (FC_KIRI ? 0.05f * full.x / length(CAM_R) : 0.0f);   // 霧では、にじみの分も
        float2 p0 = (float2(U.win.xy) - m) / full * 2.0f - 1.0f, p1 = (float2(U.win.xy + U.dims.xy) + m) / full * 2.0f - 1.0f;
        float3 q = o - C;
        float3 a = float3(dot(q, Rn), -dot(q, Un), dot(q, F)), b = float3(dot(d, Rn), -dot(d, Un), dot(d, F));
        p0 += float2(U.cam_shift.x, -U.cam_shift.y);
        p1 += float2(U.cam_shift.x, -U.cam_shift.y);
        float4 A = float4(a.xy - p0 * a.z, p1 * a.z - a.xy), B = float4(b.xy - p0 * b.z, p1 * b.z - b.xy);
        for (uint i = 0u; i < 4u; i++) {
            if (abs(B[i]) < 1e-12f) { if (A[i] < 0.0f) return; continue; }
            float t = -A[i] / B[i];
            if (B[i] > 0.0f) ta = max(ta, t); else tb = min(tb, t);
        }
        if (!(tb > ta)) return;
    }
    if (FC_KIRI && kuuki_seg(U, vs.ku, kf, o, d, ta, tb).y < 1.1e-7f) tb = kuuki_inv(U, vs.ku.y, kf, o, d, ta, tb, 16.0f);
    float tl, dp, ea, ez, t;
    kuuki_eq(C, o, d, ta, tb, tl, dp, ea, ez);
    if (ut.x < 0.5f) {
        t = clamp(tl + dp * tan(ea + ut.y * ez), ta, tb);
    } else {
        float3 wt;
        float s;
        if (FC_KIRI) {
            kiri_free(U, vs.ku, kf, o, d, float2(ta, tb), float3(0.0f, 1.0f, 0.0f), true, float2(0.5f, ut.y), t, wt);
        } else {
            kuuki_free(vs.ku, float3(0.0f, 1.0f, 0.0f), tb - ta, true, float2(0.5f, ut.y), s, wt);
            t = ta + s;
        }
    }
    float3 p = o + d * t;
    float2 l = FC_KIRI ? kuuki_lens(U, o, d, ta, tb) : float2(tb - ta, 0.0f);
    float tau = vs.ku.y * l.x + kf * l.y;
    float M = tau < 1e-3f ? tau * (1.0f - 0.5f * tau) : 1.0f - exp(-tau);
    float st = (!FC_KIRI || p.z < U.kuuki.w ? vs.ku.y : 0.0f) + (FC_KIRI ? kf * kiri_d(U, p.z) : 0.0f);
    float pt = 0.5f * dp / (ez * (dp * dp + sqr(t - tl))) + 0.5f * st * kuuki_seg(U, vs.ku, kf, o, d, ta, t).y / max(M, 1e-30f);
    // カメラから見た向きと、写る画素
    float3 wc = C - p;
    float dist = length(wc);
    if (!(dist > max(r0, 1e-6f)) || !(pt > 0.0f)) return;
    wc /= dist;
    float3 wv = -wc;   // カメラから見える向き
    if (FC_KIRI && vs.kf > 0.999f * kiri_kcut(U)) {
        // カメラまでの間に山で散ったなら、カメラから見て 1 回めの散乱はそちらで、この点は 2 回めになる。カメラの道は 2 回めからの山を
        // 「散らなかった」とみなすので、ここでも山を除く（除かないと、山で散る光を二重に数える）
        bool hit = false;
        float2 a = ph_nijimi(S, U, p, wc, dist, sp, hit);
        first = first && !hit;
        float3 t1, t2;
        make_frame(wv, t1, t2);
        wv = normalize(wv + t1 * a.x + t2 * a.y);
    }
    float c = dot(wv, F);
    if (!(c > 1e-4f)) return;
    float3 fp = dof ? (lo + wv * (U.cam_focus.x / c)) / U.cam_focus.x : wv / c;
    float jt = 1.0f;
    if (dof && U.cam_up.w > 0.0f) {
        // アオリとピント送り（段階 109）: 向き v = s − l·(ピントの距離の逆数 i(s)) を、画面の点 s について解く
        float tm = U.cam_right.w > 0.0f ? focus_time(U, FOCUS_U) : 0.0f;
        float3 rn = normalize(CAM_R), un = normalize(CAM_U);
        float2 l2 = ap * U.cam_shift.w;
        float2 r2 = float2(dot(wv, rn), dot(wv, un)) / c + l2 * focus_inv(U, 0.0f, tm);
        jt = 1.0f + dot(U.cam_focus.zw, l2);
        if (!(jt > 1e-3f)) return;
        float2 st = r2 - l2 * (dot(U.cam_focus.zw, r2) / jt);
        fp = rn * st.x + un * st.y;
    }
    float2 pf = (float2(dot(fp, Rn) - U.cam_shift.x, U.cam_shift.y - dot(fp, Un)) + 1.0f) * 0.5f * full;
    float wf = 1.0f;
    int2 ip = int2(ph_pixel(pf.x, U.clampv.z, uf.x, wf), ph_pixel(pf.y, U.clampv.z, uf.y, wf)) - int2(U.win.xy);
    if (!(wf > 0.0f) || any(ip < 0) || any(ip >= int2(U.dims.xy))) return;
    if (dof && U.lens.w > 0.0f) {
        float hw = length(CAM_R), hh = length(CAM_U);
        float2 ndc = float2(pf.x / full.x * 2.0f - 1.0f, 1.0f - pf.y / full.y * 2.0f) * float2(hw, hh) / max(hw, hh);
        if (length(ap - ndc * U.lens.w) > 1.0f) return;
    }
    // 鏡・ガラスは影の光線と同じく光を止める（ガラス越しに見える分は、カメラの道で数える）
    float kc = FC_KIRI ? (first ? U.kiri.x : vs.kf) : 0.0f;
    float3 T = kuuki_tr(U, vs.ku, kf, p, wc, dist, vs.seed + 7u) * kouchu_tr(U, p, wc, 0.0f, dist) * kouchu_tr(U, o, d, 0.0f, t);
    float2 k = kuuki_span(U, o, d, 0.0f, t);
    if (k.y > k.x) {
        T *= kuuki_seg(U, vs.ku, kf, o, d, k.x, k.y);
        if (FC_MURA) T *= kiri_res(U, kf, o, d, k.x, k.y, vs.seed + 6u);
    }
    float3 sr, sa, lam = kuuki_lam(false, 0.0f);
    kuuki_sig(U, lam, sr, sa);
    float sf = kuuki_at(U, p, kc, sr, sa);
    // 1 画素の立体角 = (画素の幅 × 高さ ÷ 距離 1 の平面での値) × cos³
    float apx = 4.0f * length(CAM_R) * length(CAM_U) / (full.x * full.y);
    float3 fph = kuuki_ph(S, U, sr, sa, sf, lam, dot(d, wc), kc);
    // 鏡・ガラスを出た光がほぼまっすぐカメラへ来るとき、山の値はとても大きく、まれに白い点になる。空気で一度も散っていない光子の
    // この分だけは、カメラの道で数える（ph_cs = 4）
    if (FC_KIRI && first && !aired) {
        float3 b = kuuki_ph(S, U, sr, sa, 0.0f, lam, dot(d, wc), kc);
        fph = b + (fph - b) * kiri_share(S, U, dot(d, wc));
    }
    float3 v = w * T * fph * (wf / (pt * dist * dist * apx * c * c * c * jt));
    float q = min(max3(T) * 20.0f, 1.0f);   // ほとんど届かない光は、確率で省く
    if (!(q > 0.0f) || !(max3(v) > 0.0f) || (q < 1.0f && ur.x >= q)) return;
    v *= shadow_geo<Accel, Isect, Inst>(S, U, accel, org_free(p), wc, dist * 0.9999f, vs, uint2(0xffffffffu), uint2(0xffffffffu)) / q;
    if (!all(isfinite(v)) || !(max3(v) > 0.0f)) return;
    uint j = (uint(ip.y) * U.dims.x + uint(ip.x)) * 4u;
    atomic_fetch_add_explicit(&acc[j], v.x, memory_order_relaxed);
    atomic_fetch_add_explicit(&acc[j + 1u], v.y, memory_order_relaxed);
    atomic_fetch_add_explicit(&acc[j + 2u], v.z, memory_order_relaxed);
}

template <typename Accel, typename Isect, bool Inst>
inline void photon_impl(uint id, constant Uniforms& U, Accel accel, constant Scene& S, device Photon* map,
                        device atomic_uint* heads, device const float4* tg, device const float4* src, device atomic_float* acc) {
    if (id >= U.ph_i.x) return;
    Sampler sp;
    sp.pixel_seed = hash_u(id * 0x9e3779b1u + 0x2545f491u);
    sp.index = U.dims.z;
    sp.dim = 0;
    TM_SET(sp.tm, path_time(S, sp));

    // 光源を選ぶ（src: x 種類（0 ライト, 1 環境）, y ライトの番号, z 選ぶ確率, w 累積）
    float2 us = sp.next();
    uint lo = 0, hi = U.ph_n.y - 1u;
    while (lo < hi) {
        uint mid = (lo + hi) >> 1;
        if (us.x < src[mid].w) hi = mid; else lo = mid + 1u;
    }
    float4 sk = src[lo];
    float2 u1 = sp.next(), u2 = sp.next();
    float3 o, d, flux;
    uint2 tag = 0u;   // 一日を一度に描くとき（段階 95）の光子の印
    if (sk.x == 1.0f) {
        // 環境
        float3 ws;
        float pe;
        if (env_light_on(U)) {
            // 沈んだ太陽の空（段階 39）は重点マップに入っていない。カメラのパスは BSDF で選んだ向きと MIS で補えるが、光子には
            // 補うものがなく、薄明の明るい向きがまれに大きな重みで選ばれてしまうので、半分は球の上で一様に選ぶ（段階 91）
            float un = dusk_on(U) ? 0.5f : 0.0f;
            if (u1.x < un) {
                float z = 1.0f - 4.0f * u1.x, rr = sqrt(max(0.0f, 1.0f - z * z)), ph = 2.0f * PI * u1.y;
                ws = float3(rr * cos(ph), rr * sin(ph), z);
                pe = env_pdf(S, U, ws);
            } else {
                if (un > 0.0f) u1.x = min((u1.x - un) / (1.0f - un), 0.99999994f);
                ws = env_sample(S, U, u1, pe);
            }
            if (un > 0.0f) pe = (1.0f - un) * pe + un / (4.0f * PI);
        } else {
            float z = 1.0f - 2.0f * u1.x, rr = sqrt(max(0.0f, 1.0f - z * z)), ph = 2.0f * PI * u1.y;
            ws = float3(rr * cos(ph), rr * sin(ph), z);
            pe = 1.0f / (4.0f * PI);
        }
        if (!(pe > 0.0f)) return;
        d = -ws;
        float pa;
        if (!ph_sample_disk(U, tg, d, u2, us.y, o, pa)) return;
        if (day_on(U)) {
            flux = 1.0f / (pe * pa);
            tag.y = oct_encode(ws);
        } else {
            flux = env_eval(S, U, ws) / (pe * pa);
        }
    } else {
        GLight L = S.lights[uint(sk.y)];
        tag.x = L.ext.y;
        int type = int(L.pos.w);
        if (type == 1) {
            // サン: 放射照度 E（円盤なら放射輝度 × 立体角）
            float om = L.spot.w;
            float3 ws = -L.dir.xyz;
            float3 E = L.strength.xyz;
            if (om > 0.0f) {
                ws = sample_cone_om(u1, om, ws);
                E *= 2.0f * PI * om;
            }
            d = -ws;
            float pa;
            if (!ph_sample_disk(U, tg, d, u2, us.y, o, pa)) return;
            flux = E / pa;
        } else if (type == 3) {
            // エリア（片面）: 放射輝度 × cos × 面積 / 向きの pdf
            float2 q = u1 - 0.5f;
            if (L.u.w > 0.5f) q = 0.5f * sample_disk(u1);
            float3 y = L.pos.xyz + L.u.xyz * q.x + L.v.xyz * q.y;
            float pd;
            if (!ph_sample_dir(U, tg, y, 0.0f, u2, d, pd)) return;
            float c = dot(d, L.dir.xyz);
            if (c <= 0.0f) return;
            flux = L.strength.xyz * (c * L.v.w / pd);
            o = offset_ray(y, L.dir.xyz);
        } else if (FC_FLAME && type == 4) {
            // 炎: 体積の中の点から、的を囲む向きへ
            float pd;
            if (!ph_sample_dir(U, tg, L.pos.xyz, L.dir.w, u1, d, pd)) return;
            flux = flame_intensity(L) / pd;
            o = flame_point(L, u2);
        } else if (FC_FLAME && type == 5) {
            // 薪の火: 塊を選んで、その中の点から（光子は RGB）
            float pd;
            if (!ph_sample_dir(U, tg, L.pos.xyz, L.dir.w, u1, d, pd)) return;
            uint bi;
            o = maki_point(S, L, u2, bi);
            flux = flame_intensity(L) * S.maki_blob[4u * bi + 3u].xyz / pd;
        } else if (FC_FLAME && type == 6) {
            // 花火: 線分を選んで、その中の点から（光子は RGB）
            if (as_type<uint>(L.u.w) == 0u) return;
            float pd;
            if (!ph_sample_dir(U, tg, L.pos.xyz, L.dir.w, u1, d, pd)) return;
            uint k;
            o = hanabi_point(S, L, u2, k);
            flux = flame_intensity(L) * S.hanabi_seg[4u * k + 2u].xyz / pd;
        } else {
            // 点・スポット: 放射強度（半径ありは放射輝度 × πr²）/ 向きの pdf。半径ありは向きに垂直な円盤から出す
            float r = max(L.dir.w, 0.0f);
            float pd;
            if (!ph_sample_dir(U, tg, L.pos.xyz, r, u1, d, pd)) return;
            float att = type == 2 ? spot_atten(L, d) : 1.0f;
            if (att <= 0.0f) return;
            flux = L.strength.xyz * (att * (r > 0.0f ? PI * r * r : 1.0f) / pd);
            o = L.pos.xyz;
            if (r > 0.0f) {
                float3 t, b;
                make_frame(d, t, b);
                float2 q = sample_disk(u2) * r;
                o += t * q.x + b * q.y;
            }
        }
    }
    flux /= sk.z * float(U.ph_i.x);
    if (!all(isfinite(flux)) || max3(flux) <= 0.0f) return;

    Isect isect;
    isect.assume_geometry_type(geometry_type::triangle);
    isect.force_opacity(forced_opacity::opaque);
    isect.accept_any_intersection(false);
    float3 beta = 1.0f;
    bool spec = false;
    float lambda = 0.0f;
    uint nb = 0, ntr = 0, ngp = 0, ntp = 0;
    uint pflags = 0u;
    uint2 self = NO_TRI;
    // 空気と霧（段階 106）: 鏡・ガラスに着くまでは弱まるだけ（空気で散ってから鏡・ガラスを通る光は、カメラの道が数える）。
    // 鏡・ガラスを通った後は、散った光をカメラへつなぎながら、透過率のとおりの確率で散って進む
    VolStack vs;
    vs.n = 0u; vs.thit = U.misc.x; vs.ku = 0.0f; vs.kf = 0.0f;
    TM_SET(vs.tm, sp.tm);
    uint kb = 0u;
    bool aired = false;   // 鏡・ガラスを通った後に、空気で散ったことがある
    if (FC_KUUKI) {
        vs.seed = hash_combine(sp.pixel_seed, sp.index);
        if (U.kuuki.x > 0.0f) {
            float3 sr, sa;
            vs.ku = kuuki_sig(U, kuuki_lam(false, 0.0f), sr, sa);
            if (FC_KIRI) vs.kf = kiri_kcut(U);
        }
    }
    // 光源から最初の鏡・ガラスまでの長さ。太陽と空の光子は場面のすぐ外から出しているが、光はもっと遠くから来る
    float len = sk.x == 1.0f || S.lights[uint(sk.y)].pos.w == 1.0f ? INFINITY : 0.0f;
    for (uint guard = 0; guard < 128u; guard++) {
        ray r(o, d, 0.0f, INFINITY);
        auto res = trace_from<Inst>(S, isect, accel, r, self TM_ARG(vs.tm));
        bool miss = res.type == intersection_type::none;
        if (miss && !(FC_KUUKI && spec)) return;
        float t_end = miss ? INFINITY : res.distance;
        if (FC_KUUKI && max3(vs.ku) > 0.0f) {
            vs.seed = hash_u(vs.seed + 0x9e3779b9u);
            float2 kua = kuuki_span(U, o, d, 0.0f, t_end);
            float tk = t_end;
            bool hit_air = false;
            if (kua.y > kua.x && spec) {   // 最初の鏡・ガラスまでに弱まる分は、着いてから掛ける
                if (U.ph_n.w != 0u && U.ph_i.z != 0u && (U.ph_n.z & 8u) == 0u) ph_to_camera<Accel, Isect, Inst>(S, U, accel, acc, o, d, kua.x, kua.y, flux * beta, kb == 0u, aired, sp, vs);
                float3 w = 1.0f;
                float t = 0.0f, kn = 1.0f;
                if (FC_KIRI) {
                    hit_air = kiri_walk(U, vs.ku, vs.kf, o, d, kua, beta, sp, t, w, kn);
                } else {
                    float s;
                    hit_air = kuuki_free(vs.ku, beta, kua.y - kua.x, false, sp.next(), s, w);
                    t = kua.x + s;
                }
                beta *= w;
                if (hit_air) {
                    aired = true;
                    if (U.ph_i.z == 0u) return;   // 半径を決める下見では、散らずに着いた光だけを見る
                    beta *= kouchu_tr(U, o, d, 0.0f, t);
                    o += d * t;
                    float3 sr, sa;
                    kuuki_sig(U, kuuki_lam(false, 0.0f), sr, sa);
                    float sf = kuuki_at(U, o, vs.kf, sr, sa, kn);
                    Phase ph = kuuki_pick(S, U, sr, sa, sf, vs.kf, sp.next().x, beta);
                    if (!all(isfinite(beta)) || !(max3(beta) > 0.0f)) return;
                    if (FC_KIRI && ++kb == KIRI_ISO) vs.kf = kiri_kiso(U);
                    else if (!FC_KIRI) kb++;
                    if (kb >= 4u) {
                        float q = min((sr.y + sa.y + sf) / ((o.z < U.kuuki.w || !FC_KIRI ? vs.ku.y : 0.0f) + sf), 0.99f);
                        if (kb >= 4000u || sp.next().x >= q) return;
                        guard--;
                        beta /= q;
                    }
                    d = phase_sample(ph, d, sp.next());
                    self = NO_TRI;
                    pflags = 4u | 32u;
                    continue;
                }
            }
            if (miss) return;
            if (spec) beta *= kouchu_tr(U, o, d, 0.0f, tk);
            if (!(max3(beta) > 0.0f)) return;
        }
        if (miss) return;
        len += res.distance;
        uint2 hid = hit_id<Inst>(S, res);
        Hit h = make_hit<Inst>(S, hid.x, hid.y, res.triangle_barycentric_coord TM_ARG(sp.tm));
        PathInfo pi;
        pi.path = pflags;
        pi.ray_length = res.distance;
        pi.depth = uint4(nb, 0u, nb, ntr);
        pi.trans_depth = nb;
        pi.foot = 0.0f;
        float u_leaf = FC_MIX && S.mats[h.mat].mix.y > 0u ? sp.next().x : 0.5f;
        NoTrace ntrace;
        Surf sf = eval_surface<Inst>(S, U, h, -d, pi, u_leaf, ntrace);
        // アルファ: 確率的に通り抜ける（反射の回数には数えない）
        if (FC_ALPHA && (S.mats[h.mat].tex1.w & 1) != 0 && sp.next().x >= sf.opacity) {
            if (++ntr > U.misc.x) return;
            RayOrg no = org_through(h, d);
            o = no.p;
            self = no.self;
            continue;
        }
        device const GMaterial& lm = S.mats[h.leaf];
        // 水たまり（段階 91）: 水面で反射するか、下の地面に着くかを選ぶ。まだ鏡・ガラスを通っていない光子は、地面に着いても
        // 置かないので、いつも水面で反射させる
        BsdfCtx bc;
        bool film = ph_is_film(sf);
        if (film) {
            apply_normal_map(S, h);
            bc = bsdf_setup(sf, h.ns, h.nsm, h.ng, -d, S.bsdf_tab);
            float q = bc.p[L_COAT];
            film = q > 0.0f;
            if (film && spec) {
                film = sp.next().x < q;
                beta /= film ? q : 1.0f - q;
            }
            if (film) ph_pick(bc, true);
        }
        if (lm.reg1.w != 1u && !film) {
            // 拡散面: 鏡・ガラスを通ってきた光子だけ置く
            if (!spec) return;
            uint idx = atomic_fetch_add_explicit(&heads[0], 1u, memory_order_relaxed);
            if (idx >= U.ph_i.w) return;
            Photon P;
            P.p = h.p;
            P.flux = flux * beta;
            P.wi = oct_encode(-d);
            P.n = oct_encode(dot(h.ng, d) < 0.0f ? h.ng : -h.ng);
            P.next = 0xffffffffu;
            if (U.ph_i.z != 0u) P.next = atomic_exchange_explicit(&heads[1u + ph_hash(U, ph_cell(U, h.p))], idx, memory_order_relaxed);
            map[idx] = P;
            if (day_on(U)) {
                atomic_store_explicit(&heads[U.day.y + 2u * idx], tag.x, memory_order_relaxed);
                atomic_store_explicit(&heads[U.day.y + 2u * idx + 1u], tag.y, memory_order_relaxed);
            }
            return;
        }
        // 鏡・ガラス: BSDF で次の向きを選ぶ（光の進む向きを wo の逆にして選ぶ。鏡・ガラスは向きを入れ替えても同じ）
        // 反射の上限: カメラから見た同じ経路（拡散面 → 鏡・ガラス k 回 → 光源）は、Cycles と同じく上限 N の
        // N + 1 回めの散乱の後の光線まで光源を拾うので、全体は拡散面の 1 回と合わせて k ≤ N、
        // 光沢・透過はそれぞれ上限 + 1 回まで（カメラから拡散面までの反射の数は数えない）
        if (!spec) {
            // 半径のある点・スポットの灯（段階 107 で直した）: 光子は進む向きに垂直な円盤から出しているが、カメラの道は、灯を
            // 「受ける点の方を向いた円盤」（Soft Falloff）か球として当たりを調べる。円盤のほうが見込む角が少し小さいので、
            // 着いた点から同じ関数で調べて、灯に当たらない光子を捨てる。空気で弱まる長さも、当たった所から測る
            if (sk.x != 1.0f) {
                GLight L = S.lights[uint(sk.y)];
                if ((L.pos.w == 0.0f || L.pos.w == 2.0f) && L.dir.w > 0.0f) {
                    float3 le;
                    float pl;
                    if (!hit_light(L, h.p, -d, INFINITY, float3(0.0f), len, le, pl)) return;
                }
            }
            if (FC_KUUKI) beta *= kuuki_tr(U, vs.ku, vs.kf, h.p, -d, len, vs.seed + 8u) * kouchu_tr(U, h.p, -d, 0.0f, len);
        }
        if (++nb > U.bounces.x) return;
        if (sf.bsdf_w != 1.0f) {
            if (!(sf.bsdf_w > 0.0f)) return;
            beta *= sf.bsdf_w;
        }
        float disp = FC_DISP ? max(lm.emission.w, 0.0f) + U.fog.w : 0.0f;
        if (disp > 0.0f && sf.trans > 0.0f) {
            if (lambda == 0.0f) {
                lambda = 380.0f + 340.0f * sp.next().x;
                beta *= spectral_weight(lambda);
            }
            sf.ior = dispersive_ior(sf.ior, disp, lambda);
        }
        float3 wo = -d;
        if (!film) {
            apply_normal_map(S, h);
            bc = bsdf_setup(sf, h.ns, h.nsm, h.ng, wo, S.bsdf_tab);
        }
        float2 ub = sp.next(), ulb = sp.next();
        float3 wi, f;
        float pdf;
        int lobe;
        if (!bsdf_sample(bc, sf, wo, ub, ulb.x, wi, f, pdf, lobe)) return;
        beta *= f / pdf;
        // 波紋で水面の法線が地面の形とちがうとき、光の側からたどると向きの入れ替えで値が変わる（Veach 1997 の 5.3 節）。
        // 鏡の反射では、法線との余弦は行きと帰りで同じなので、幾何法線との余弦の比だけが残る
        if (film) {
            if (!ph_film_ok(h.ng, wo, wi)) return;
            beta *= abs(dot(wi, h.ng)) / max(abs(dot(wo, h.ng)), 1e-6f);
        }
        if (!all(isfinite(beta)) || max3(beta) <= 0.0f) return;
        if (nb > 3u) {
            float q = min(max3(beta), 1.0f);
            if (sp.next().x >= q) return;
            beta /= q;
        }
        spec = true;
        bool transmit = dot(wi, bc.ng) < 0.0f;
        if (transmit ? ++ntp > U.bounces.w + 1u : ++ngp > U.bounces.z + 1u) return;
        if (FC_KIRI) vs.kf = kiri_kcut(U);   // カメラの道と同じく、面で濃さを戻す
        kb = 0u;
        pflags = transmit ? (64u | 16u) : (8u | 32u | 16u);
        o = h.p + (transmit ? -h.eps : h.eps) * bc.ng;
        self = uint2(h.inst, h.tri);
        d = wi;
    }
}

#ifndef MB
kernel void photon_prim(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                        primitive_acceleration_structure accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                        device Photon* map [[buffer(9)]], device atomic_uint* heads [[buffer(10)]],
                        device const float4* tg [[buffer(11)]], device const float4* src [[buffer(12)]],
                        device atomic_float* acc [[buffer(13)]]) {
    photon_impl<primitive_acceleration_structure, intersector<triangle_data>, false>(id, U, accel, S, map, heads, tg, src, acc);
}
#endif
kernel void photon_inst(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                        INST_ACCEL accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                        device Photon* map [[buffer(9)]], device atomic_uint* heads [[buffer(10)]],
                        device const float4* tg [[buffer(11)]], device const float4* src [[buffer(12)]],
                        device atomic_float* acc [[buffer(13)]]) {
    photon_impl<INST_ACCEL, intersector<INST_TAGS>, true>(id, U, accel, S, map, heads, tg, src, acc);
}
#ifndef MB
kernel void photon_merged(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                          primitive_acceleration_structure accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                          device Photon* map [[buffer(9)]], device atomic_uint* heads [[buffer(10)]],
                          device const float4* tg [[buffer(11)]], device const float4* src [[buffer(12)]],
                        device atomic_float* acc [[buffer(13)]]) {
    photon_impl<primitive_acceleration_structure, intersector<triangle_data>, true>(id, U, accel, S, map, heads, tg, src, acc);
}
#endif

// ---------------------------------------------------------------------------
// 障子越しの光の下見（段階 31）: セルごとに、太陽・空から届く照度（両面の和、輝度）を見積もる。
// ホストはこれに比例した確率でセルを選び直す（日の当たったセルを多く選ぶ。0 のセルも少しは選ぶので偏りはない）
// ---------------------------------------------------------------------------
inline float probe_u(uint x) { return float(hash_u(x) >> 8) * (1.0f / 16777216.0f); }

template <typename Accel, typename Isect, bool Inst>
inline void tl_probe_impl(uint id, constant Uniforms& U, Accel accel, constant Scene& S, device float* out) {
    if (id >= U.tl.x) return;
    GTlCell C = S.tl_cells[id];
    float3 N = cross(C.v1.xyz - C.v0.xyz, C.v2.xyz - C.v0.xyz);
    float ln = length(N);
    if (!(C.v2.w > 0.0f) || !(ln > 0.0f)) {
        if (!day_on(U)) out[id] = 0.0f;   // 一日を一度に描くときの表は、0 で始めてある
        return;
    }
    N /= ln;
    VolStack vs;
    TM_SET(vs.tm, 0.5f);
    vs.n = 0u;
    vs.ku = 0.0f;
    vs.kf = 0.0f;
    vs.seed = 0u;
    vs.thit = U.misc.x;
    const uint K = 32u;
    float sum = 0.0f;
    float ds[DAY_MAX];   // 一日を一度に描くとき（段階 92）: 時刻ごとの照度
    if (FC_DAY) for (uint k = 0; k < DAY_MAX; k++) ds[k] = 0.0f;
    uint2 ct = uint2(as_type<uint>(C.v0.w), as_type<uint>(C.v1.w));   // セルのある三角形
    float eps = tri_eps<Inst>(S, ct.x, ct.y TM_ARG(0.5f));
    for (uint k = 0; k < K; k++) {
        uint h = hash_combine(hash_u(id + 0x2545f491u), k);
        float su = sqrt(probe_u(h)), bu = probe_u(h ^ 0x68e31da4u) * su, bv = su - bu;
        float3 p = C.v0.xyz * (1.0f - bu - bv) + C.v1.xyz * bu + C.v2.xyz * bv;
        float pe = 0.0f;
        float3 wi = 0.0f;
        if (env_light_on(U)) wi = env_sample(S, U, float2(probe_u(h ^ 0xb5297a4du), probe_u(h ^ 0x1b56c4e9u)), pe);
        if (pe > 0.0f) {
            float c = dot(N, wi);
            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, RayOrg{p + (c > 0.0f ? eps : -eps) * N, ct}, wi, INFINITY, vs);
            if (max3(vis) > 0.0f) {
                if (day_on(U)) {
                    DayAt a = day_at(wi);
                    for (uint i = 0; i < U.day.x; i++) ds[i] += luminance(day_sky(S, a, i) * vis) * abs(c) / pe;
                } else {
                    sum += luminance(env_eval(S, U, wi) * vis) * abs(c) / pe;
                }
            }
        }
        for (uint i = 0; day_on(U) && i < U.dims.w; i++) {
            GLight Lt = S.lights[i];
            LightSample ls;
            if (Lt.pos.w != 1.0f || Lt.ext.y > U.day.x || !sample_light(S, Lt, p, float3(0.0f), float2(probe_u(h ^ 0x9e3779b9u), probe_u(h ^ 0x7f4a7c15u)), ls)) continue;
            float c = dot(N, ls.wi);
            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, RayOrg{p + (c > 0.0f ? eps : -eps) * N, ct}, ls.wi, INFINITY, vs);
            if (max3(vis) > 0.0f) ds[Lt.ext.y - 1u] += luminance(ls.Li * vis) * abs(c) / (ls.pdf > 0.0f ? ls.pdf : 1.0f);
        }
        // 炎（段階 36）。ライトツリーで選ぶときは tl_far が数えないので、ここでも見ない
        if (!FC_FLAME || (U.tl.z & 1u) == 0u || (U.lt.y & 1u) != 0u) continue;
        for (uint i = 0; i < U.dims.w; i++) {
            GLight Lt = S.lights[i];
            LightSample ls;
            if (Lt.pos.w < 4.0f || !sample_light(S, Lt, p, float3(0.0f), float2(probe_u(h ^ 0x9e3779b9u), probe_u(h ^ 0x7f4a7c15u)), ls)) continue;
            float c = dot(N, ls.wi);
            float3 vis = shadow<Accel, Isect, Inst>(S, U, accel, RayOrg{p + (c > 0.0f ? eps : -eps) * N, ct}, ls.wi, ls.dist * 0.9999f, vs);
            if (max3(vis) > 0.0f) sum += luminance(ls.Li * vis) * abs(c) / (ls.pdf > 0.0f ? ls.pdf : 1.0f);
        }
    }
    if (day_on(U)) {
        // 炎の光は時刻によらないので、どの時刻にも足す
        for (uint i = 0; i < U.day.x; i++) out[id * U.day.x + i] = isfinite(ds[i] + sum) ? (ds[i] + sum) / float(K) : 0.0f;
        return;
    }
    out[id] = isfinite(sum) ? sum / float(K) : 0.0f;
}

#ifndef MB
kernel void tl_probe_prim(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                          primitive_acceleration_structure accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                          device float* out [[buffer(9)]]) {
    tl_probe_impl<primitive_acceleration_structure, intersector<triangle_data>, false>(id, U, accel, S, out);
}
#endif
kernel void tl_probe_inst(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                          INST_ACCEL accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                          device float* out [[buffer(9)]]) {
    tl_probe_impl<INST_ACCEL, intersector<INST_TAGS>, true>(id, U, accel, S, out);
}
#ifndef MB
kernel void tl_probe_merged(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                            primitive_acceleration_structure accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                            device float* out [[buffer(9)]]) {
    tl_probe_impl<primitive_acceleration_structure, intersector<triangle_data>, true>(id, U, accel, S, out);
}
#endif

// 光子の表を空にする: heads[0] は置いた光子の数、heads[1..] はハッシュの升ごとの先頭
kernel void photon_clear(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                         device uint* heads [[buffer(10)]]) {
    if (id < U.ph_i.y + 2u) heads[id] = id == 0u ? 0u : 0xffffffffu;
}

// ---------------------------------------------------------------------------
// レンズのゴースト（段階 23）: レンズの面で 2 回反射してフィルムに届く光。光源から光線を出し、最初の面の前の円盤を
// 通ってレンズに入れ、面 a で反射、それより前の面 b でもう一度反射させてフィルムまでたどり、着いた画素に足す
// （レンズ座標は lens_trace と同じ。光はシーン側からフィルム側へ +z に進む）
// ---------------------------------------------------------------------------

// 面 i のフィルム側の媒質の屈折率（i < 0 はレンズの前の空気）
inline float lens_n(constant Uniforms& U, int i, float lam) {
    return i < 0 ? 1.0f : lens_ior(U, i, lam);
}

// 境界面の反射率（s と p の平均）。n0 は光が来る側、n2 は反対側、c0 は入射角の cos。coat 1 なら MgF2（1.38）を
// 550 nm の 1/4 波長つけた単層の反射防止膜、2 なら 3 層の膜があり、膜の中の干渉を含めて波長 lam ごとに求める
// （lens.rs の fresnel_coated と同じ式）。全反射なら 1
inline float lens_airy(float a, float b, float cp) {
    return (a * a + b * b + 2.0f * a * b * cp) / (1.0f + a * a * b * b + 2.0f * a * b * cp);
}
// 3 層の膜（空気の側から MgF2 1/4 波長・ZrO2 1/2 波長・1.70 の 1/4 波長。lens.rs の COAT_MULTI）を特性行列で。
// 光は屈折率 na（空気）の側から cos ca で入り、屈折率 ns の基板へ
inline float lens_multilayer(float na, float ns, float ca, float lam) {
    const float LN[3] = {1.38f, 2.05f, 1.70f};
    const float LQ[3] = {0.25f, 0.5f, 0.25f};
    float sa2 = max(0.0f, 1.0f - ca * ca) * na * na;
    float cs = sqrt(max(0.0f, 1.0f - sa2 / (ns * ns)));
    float r = 0.0f;
    for (int p = 0; p < 2; p++) {
        // 行列 [[a, i b], [i c, d]] の積
        float a = 1.0f, b = 0.0f, c = 0.0f, d = 1.0f;
        for (int j = 0; j < 3; j++) {
            float cj = sqrt(max(0.0f, 1.0f - sa2 / (LN[j] * LN[j])));
            float e = p == 1 ? LN[j] / cj : LN[j] * cj;
            float del = 2.0f * PI * LQ[j] * 550.0f / lam * cj;
            float cd = cos(del), sd = sin(del);
            float a2 = a * cd - b * e * sd, b2 = a * sd / e + b * cd;
            float c2 = c * cd + d * e * sd, d2 = -c * sd / e + d * cd;
            a = a2; b = b2; c = c2; d = d2;
        }
        float e0 = p == 1 ? na / ca : na * ca, es = p == 1 ? ns / cs : ns * cs;
        float num = (e0 * a - d * es) * (e0 * a - d * es) + (e0 * b * es - c) * (e0 * b * es - c);
        float den = (e0 * a + d * es) * (e0 * a + d * es) + (e0 * b * es + c) * (e0 * b * es + c);
        r += 0.5f * num / den;
    }
    return r;
}
inline float lens_fresnel(float n0, float n2, float c0, float lam, int coat) {
    float s0 = sqrt(max(0.0f, 1.0f - c0 * c0));
    float s2 = n0 * s0 / n2;
    if (s2 >= 1.0f) return 1.0f;
    float c2 = sqrt(1.0f - s2 * s2);
    if (coat == 2) return n0 <= n2 ? lens_multilayer(n0, n2, c0, lam) : lens_multilayer(n2, n0, c2, lam);
    const float n1 = 1.38f;
    float s1 = n0 * s0 / n1;
    if (coat == 0 || s1 >= 1.0f) {
        float rs = (n0 * c0 - n2 * c2) / (n0 * c0 + n2 * c2);
        float rp = (n2 * c0 - n0 * c2) / (n2 * c0 + n0 * c2);
        return 0.5f * (rs * rs + rp * rp);
    }
    float c1 = sqrt(1.0f - s1 * s1);
    float r01s = (n0 * c0 - n1 * c1) / (n0 * c0 + n1 * c1), r12s = (n1 * c1 - n2 * c2) / (n1 * c1 + n2 * c2);
    float r01p = (n1 * c0 - n0 * c1) / (n1 * c0 + n0 * c1), r12p = (n2 * c1 - n1 * c2) / (n2 * c1 + n1 * c2);
    float cp = cos(PI * 550.0f / lam * c1);   // 膜を往復する位相 4π n1 d cos θ1 / λ（d = 550 / (4 n1) nm）
    return 0.5f * (lens_airy(r01s, r12s, cp) + lens_airy(r01p, r12p, cp));
}

// 面 i（片側が空気なら反射防止膜つき）の反射率
inline float lens_surf_fresnel(constant Uniforms& U, float n1, float n2, float c, float lam) {
    int coat = (n1 == 1.0f) != (n2 == 1.0f) ? int(U.gh.y + 0.5f) : 0;
    return lens_fresnel(n1, n2, c, lam, coat);
}

// 光線（o, d）を面 i に当て、refl なら反射、そうでなければ屈折させる。w に反射率か透過率を掛ける。
// 有効径・絞りの外、当たらない、屈折のはずが全反射なら false。絞りは曲げずに形の中だけを通す（反射はしない）
inline bool lens_step(constant Uniforms& U, int i, thread float3& o, thread float3& d, float lam, bool refl, thread float& w) {
    float4 sf = U.lens_surf[i];
    if (sf.w < 0.0f) return !refl && lens_mirror(U, i, o, d);
    float R = sf.y, ap = sf.z;
    float2 ex = lens_extra(U, i);
    // 来た側の媒質が光を吸う（段階 117）
    float k = d.z < 0.0f ? ex.y : i > 0 ? lens_extra(U, i - 1).y : 0.0f;
    float3 p, nrm;
    if (lens_is_asph(U, i)) {
        if (!lens_hit_asph(U, i, sf, o, d, p, nrm)) return false;
    } else if (R == 0.0f) {
        if (d.z == 0.0f) return false;
        float t = (sf.x - o.z) / d.z;
        if (!(t > 0.0f)) return false;
        p = o + t * d;
        if (sf.w == 0.0f) {
            if (refl || !lens_in_stop(U, p.xy / U.lens_info.y) || length(p.xy) < ex.x) return false;
            o = p;
            return true;
        }
        if (dot(p.xy, p.xy) > ap * ap) return false;
        nrm = float3(0.0f, 0.0f, d.z < 0.0f ? 1.0f : -1.0f);
    } else {
        float3 c = float3(0.0f, 0.0f, sf.x + R);
        float3 oc = o - c;
        float b = dot(oc, d);
        float cc = dot(oc, oc) - R * R;
        float disc = b * b - cc;
        if (disc < 0.0f) return false;
        float q = -b - copysign(sqrt(disc), b);
        float ta = q, tb = q != 0.0f ? cc / q : 0.0f;
        // 頂点に近い方の交点（lens.rs の refract_at と同じ決め方）
        bool closer = (d.z > 0.0f) == (R > 0.0f);
        float t = closer ? min(ta, tb) : max(ta, tb);
        if (!(t > 0.0f)) return false;
        p = o + t * d;
        if (dot(p.xy, p.xy) > ap * ap) return false;
        nrm = normalize(p - c);
        if (dot(nrm, d) > 0.0f) nrm = -nrm;
    }
    if (ex.x > 0.0f && length(p.xy) < ex.x) return false;
    if (k > 0.0f) w *= exp(-k * distance(p, o));
    float na = lens_n(U, i - 1, lam), nb = lens_n(U, i, lam);
    float n1 = d.z > 0.0f ? na : nb, n2 = d.z > 0.0f ? nb : na;
    float cosi = -dot(d, nrm);
    float Rf = lens_surf_fresnel(U, n1, n2, cosi, lam);
    o = p;
    if (refl) {
        w *= Rf;
        d = d + 2.0f * cosi * nrm;
        return true;
    }
    float eta = n1 / n2;
    float sin2t = eta * eta * max(0.0f, 1.0f - cosi * cosi);
    if (sin2t >= 1.0f) return false;
    w *= 1.0f - Rf;
    d = normalize(eta * d + (eta * cosi - sqrt(1.0f - sin2t)) * nrm);
    return true;
}

template <typename Accel, typename Isect, bool Inst>
inline void ghost_impl(uint id, constant Uniforms& U, Accel accel, constant Scene& S, device atomic_float* acc,
                       device const float4* src) {
    if (id >= U.gh_i.x) return;
    Sampler sp;
    sp.pixel_seed = hash_u(id * 0x9e3779b1u + 0x68e31da4u);
    sp.index = U.dims.z;
    sp.dim = 0;
    TM_SET(sp.tm, path_time(S, sp));
    CAM_VARS
    CAM_AT(S, U, sp.tm);

    // 光源を選ぶ（src: x ライトの番号, y 選ぶ確率, z 累積）
    float2 us = sp.next();
    uint lo = 0, hi = U.gh_i.y - 1u;
    while (lo < hi) {
        uint mid = (lo + hi) >> 1;
        if (us.x < src[mid].z) hi = mid; else lo = mid + 1u;
    }
    float4 sk = src[lo];
    GLight L = S.lights[uint(sk.x)];
    int type = sk.w == 1.0f ? -1 : int(L.pos.w);   // -1 = ワールド
    if (FC_PLANCK && L.ext.z != 0u) L.strength.xyz *= max(blackbody_rec709(as_type<float>(L.ext.z)), 0.0f);   // ここは RGB のまま
    float2 u1 = sp.next(), u2 = sp.next(), u3 = sp.next();
    float lam = 380.0f + 340.0f * u3.x;

    // レンズの前の円盤の点（レンズ座標とワールド座標）
    float2 q = sample_disk(u2) * U.gh.w;
    float3 pl = float3(q, U.gh.z);
    float3 Rv = normalize(CAM_R), Uv = normalize(CAM_U), F = CAM_F;
    float3 pw = CAM_P + Rv * pl.x + Uv * pl.y - F * (pl.z - U.lens_info2.x);
    bool posed = lens_posed(U);
    float tm = 0.0f;
    if (posed) {
        if (U.cam_right.w > 0.0f) tm = focus_time(U, FOCUS_U);
        float3 pc = lens_to_cam(U, pl);
        pw = CAM_P + Rv * pc.x + Uv * pc.y - F * pc.z;
    }

    // 光の進む向き wd（ワールド）と、向きに垂直な面での放射照度 En
    float3 wd, En;
    float dist = INFINITY;
    if (type == -1) {
        // ワールド: 重点マップ（なければ球の上で一様）で向きを選ぶ
        float3 ws;
        float pe;
        if (env_light_on(U)) {
            ws = env_sample(S, U, u1, pe);
        } else {
            float z = 1.0f - 2.0f * u1.x, rr = sqrt(max(0.0f, 1.0f - z * z)), ph = 2.0f * PI * u1.y;
            ws = float3(rr * cos(ph), rr * sin(ph), z);
            pe = 1.0f / (4.0f * PI);
        }
        if (!(pe > 0.0f)) return;
        En = env_eval(S, U, ws) / pe;
        wd = -ws;
    } else if (type == 1) {
        float om = L.spot.w;
        float3 ws = -L.dir.xyz;
        En = L.strength.xyz;
        if (om > 0.0f) {
            ws = sample_cone_om(u1, om, ws);
            En *= 2.0f * PI * om;
        }
        wd = -ws;
    } else if (type == 3) {
        float2 a = u1 - 0.5f;
        if (L.u.w > 0.5f) a = 0.5f * sample_disk(u1);
        float3 y = L.pos.xyz + L.u.xyz * a.x + L.v.xyz * a.y;
        float3 dv = pw - y;
        dist = length(dv);
        wd = dv / dist;
        float c = dot(wd, L.dir.xyz);
        if (c <= 0.0f) return;
        En = L.strength.xyz * (c * L.v.w / (dist * dist));
    } else {
        float3 dv = pw - L.pos.xyz;
        dist = length(dv);
        wd = dv / dist;
        float att = type == 2 ? spot_atten(L, wd) : 1.0f;
        if (att <= 0.0f) return;
        float r = max(L.dir.w, 0.0f);
        En = L.strength.xyz * (att * (r > 0.0f ? PI * r * r : 1.0f) / (dist * dist));
    }
    float3 d0 = float3(dot(wd, Rv), dot(wd, Uv), -dot(wd, F));
    if (posed) d0 = lens_rot(U.lens_pose[0].xy, d0);
    if (d0.z <= 0.0f) return;
    // 円盤の上で一様に選んだので、この光線が運ぶ光の量 = En × cos × 円盤の面積 / (選ぶ確率 × 光線の数)
    float3 flux = En * (d0.z * PI * U.gh.w * U.gh.w / (sk.y * float(U.gh_i.x)));
    if (!all(isfinite(flux)) || max3(flux) <= 0.0f) return;

    // 光源からレンズの前まで遮るものがないか（不透明な面として調べる）
    {
        Isect isect;
        isect.assume_geometry_type(geometry_type::triangle);
        isect.force_opacity(forced_opacity::opaque);
        isect.accept_any_intersection(true);
        ray r(pw, -wd, 0.0f, isfinite(dist) ? dist * 0.9999f : INFINITY);
        auto res = isect.intersect(r, accel TM_RAY(sp.tm));
        if (res.type != intersection_type::none) return;
    }

    // ふだんの像の透過率（垂直に通るとき）で割って、レンズを通る光の損失はゴーストの分だけにする
    int n = int(U.lens_info.x);
    float t0 = 1.0f;
    for (int i = 0; i < n; i++) {
        if (U.lens_surf[i].w == 0.0f) continue;
        float n1 = lens_n(U, i - 1, lam), n2 = lens_n(U, i, lam);
        if (n1 != n2) t0 *= 1.0f - lens_surf_fresnel(U, n1, n2, 1.0f, lam);
    }
    float3 col = flux * spectral_weight(lam) * (U.gh.x / t0);
    // 画素の面積（フィルムの上）と、明るさの正規化（ふだんの像と同じ: 中心の画素で一様な空が 1）
    uint W = U.win.z, H = U.win.w;
    float apix = (2.0f * U.lens_film.x / float(W)) * (2.0f * U.lens_film.y / float(H));
    col *= U.lens_info.w / apix;

    // a = n はセンサー（フィルムの平面）での反射（段階 24）
    int amax = U.gh2.x > 0.0f ? n : n - 1;
    for (int a = 1; a <= amax; a++) {
        if (a < n && U.lens_surf[a].w <= 0.0f) continue;   // 絞りと鏡
        for (int b = 0; b < a; b++) {
            if (U.lens_surf[b].w <= 0.0f) continue;
            if (U.gh_i.w != 0u && U.gh_i.w != uint(a * 64 + b + 1)) continue;   // 確かめる用: 1 組だけ描く
            float3 o = pl, d = d0;
            float w = 1.0f;
            bool ok = true;
            for (int i = 0; i < a && ok; i++) ok = lens_step(U, i, o, d, lam, false, w);
            if (a == n) {
                // センサーで反射する（フィルムの範囲の中だけ。外は鏡筒に当たるとする）
                if (!ok || d.z <= 0.0f) continue;
                float t = (U.lens_film.w - o.z) / d.z;
                float3 fq = o + t * d;
                float2 pf = fq.xy;
                if (posed) pf = lens_film_hit(U, o, d, tm, fq);
                o = fq;
                float sx = -pf.x / U.lens_film.x - U.cam_shift.x, sy = -pf.y / U.lens_film.y - U.cam_shift.y;
                if (abs(sx) > 1.0f || abs(sy) > 1.0f) continue;
                if (posed) {
                    float3 nf = lens_rot(U.lens_pose[0].xy, float3(0.0f, 0.0f, 1.0f));
                    d -= 2.0f * dot(d, nf) * nf;
                } else d.z = -d.z;
                w *= U.gh2.x;
            } else {
                ok = ok && lens_step(U, a, o, d, lam, true, w);
            }
            for (int i = a - 1; i > b && ok; i--) ok = lens_step(U, i, o, d, lam, false, w);
            ok = ok && lens_step(U, b, o, d, lam, true, w);
            for (int i = b + 1; i < n && ok; i++) ok = lens_step(U, i, o, d, lam, false, w);
            if (!ok || d.z <= 0.0f || !(w > 0.0f)) continue;
            float t = (U.lens_film.w - o.z) / d.z;
            if (!(t > 0.0f)) continue;
            float2 pf = o.xy + t * d.xy;
            float3 fq;
            if (posed) pf = lens_film_hit(U, o, d, tm, fq);
            // フィルムの点 → 画素（カメラの光線の pf = −(sx, sy) × 半幅 の逆）
            float sx = -pf.x / U.lens_film.x, sy = -pf.y / U.lens_film.y;
            float px = (sx - U.cam_shift.x + 1.0f) * 0.5f * float(W);
            float py = (1.0f - (sy - U.cam_shift.y)) * 0.5f * float(H);
            if (!(px >= 0.0f && py >= 0.0f)) continue;
            int ix = int(px) - int(U.win.x), iy = int(py) - int(U.win.y);
            if (ix < 0 || iy < 0 || ix >= int(U.dims.x) || iy >= int(U.dims.y)) continue;
            uint k = (uint(iy) * U.dims.x + uint(ix)) * 4u;
            float3 v = col * w;
            atomic_fetch_add_explicit(&acc[k], v.x, memory_order_relaxed);
            atomic_fetch_add_explicit(&acc[k + 1u], v.y, memory_order_relaxed);
            atomic_fetch_add_explicit(&acc[k + 2u], v.z, memory_order_relaxed);
        }
    }
}

#ifndef MB
kernel void ghost_prim(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                       primitive_acceleration_structure accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                       device atomic_float* acc [[buffer(13)]], device const float4* src [[buffer(14)]]) {
    ghost_impl<primitive_acceleration_structure, intersector<triangle_data>, false>(id, U, accel, S, acc, src);
}
#endif
kernel void ghost_inst(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                       INST_ACCEL accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                       device atomic_float* acc [[buffer(13)]], device const float4* src [[buffer(14)]]) {
    ghost_impl<INST_ACCEL, intersector<INST_TAGS>, true>(id, U, accel, S, acc, src);
}
#ifndef MB
kernel void ghost_merged(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                         primitive_acceleration_structure accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                         device atomic_float* acc [[buffer(13)]], device const float4* src [[buffer(14)]]) {
    ghost_impl<primitive_acceleration_structure, intersector<triangle_data>, true>(id, U, accel, S, acc, src);
}
#endif

// ---------------------------------------------------------------------------
// 灯のボケ（段階 113）: 大きくボケる小さな灯は、カメラの光線がめったに当たらず、粒になる。そこで、灯の側から光線を出し、
// レンズを通してフィルムへ届いた画素に足す。灯（発光する三角形・炎）ごとに受け持ちの割合 α を決めておき（metal.rs の lamp_sources）、
// ここで α、カメラの光線がじかに当たったときに 1 − α を数えるので、二重にも不足にもならない。
// src: 先頭の U.lb.w 個は瞳の表（灯の見える向きの sin で引く、入射瞳の平面での範囲。灯の向きを +x に回した座標）、
// 続いて灯（x 番号（uint のビット）, y 選ぶ確率, z 累積, w 0 = 三角形, 1 = 炎）
// ---------------------------------------------------------------------------
template <typename Accel, typename Isect, bool Inst>
inline void lamp_impl(uint id, constant Uniforms& U, Accel accel, constant Scene& S, device atomic_float* acc,
                      device const float4* src, device const float* lb_a) {
    if (id >= U.lb.x) return;
    Sampler sp;
    sp.pixel_seed = hash_u(id * 0x9e3779b1u + 0x3c6ef372u);
    sp.index = U.dims.z;
    sp.dim = 0;
    TM_SET(sp.tm, path_time(S, sp));
    CAM_VARS
    CAM_AT(S, U, sp.tm);
    device const float4* tab = src;
    src += U.lb.w;
    float2 us = sp.next();
    uint lo = 0, hi = U.lb.y - 1u;
    while (lo < hi) {
        uint mid = (lo + hi) >> 1;
        if (us.x < src[mid].z) hi = mid; else lo = mid + 1u;
    }
    float4 sk = src[lo];
    uint k = as_type<uint>(sk.x);
    float2 u1 = sp.next(), uq = sp.next(), uf = sp.next(), uw = sp.next();
    bool wl_on = FC_SPEC && U.tl.y != 0u;
    Wl wl = wl_none();
    if (wl_on) wl = wl_make(uw.x, S.filter_tab + 256);

    float3 Rv = normalize(CAM_R), Uv = normalize(CAM_U), F = CAM_F;
    float3 C = CAM_P;
    // 灯の上の点 y。gy: 向きによらない分の重み（÷ 点を選んだ確率）, ny: 面の法線（炎は 0）
    float3 y, ny = 0.0f;
    float gy = 1.0f / (sk.y * float(U.lb.x)), alpha;
    TriSample ts;
    TM_SET(ts.tm, sp.tm);
    ts.inst = 0u;
    ts.tri = 0u;
    if (sk.w == 0.0f) {
        uint2 et = S.emit_list[k];
        INST_REF(EI, S, et.x, sp.tm);
        device const GMesh& EM = S.meshes[EI.info.x];
        uint t = et.y;
        float3 q0 = xf_point<Inst>(EI, VPOS(EM, 3 * t, sp.tm));
        float3 q1 = xf_point<Inst>(EI, VPOS(EM, 3 * t + 1, sp.tm));
        float3 q2 = xf_point<Inst>(EI, VPOS(EM, 3 * t + 2, sp.tm));
        float3 N = cross(q1 - q0, q2 - q0);
        float ln = length(N);
        if (!(ln > 0.0f)) return;
        float a = sqrt(u1.x), bu = a * (1.0f - u1.y), bv = a * u1.y, b0 = 1.0f - bu - bv;
        y = q0 * b0 + q1 * bu + q2 * bv;
        ny = N / ln;
        ts.area = 0.5f * ln;
        ts.inst = et.x;
        ts.tri = t;
        ts.pdf = 1.0f;
        ts.b = float2(bu, bv);
        ts.uvl = EM.uv[3 * t] * b0 + EM.uv[3 * t + 1] * bu + EM.uv[3 * t + 2] * bv;
        gy *= ts.area;
        alpha = lb_a[EI.emit.x + t];
    } else {
        y = flame_point(S.lights[k], u1);
        alpha = lb_a[U.lb.z + k];
    }
    if (!(alpha > 0.0f)) return;

    // レンズの上の点（ワールド）と、そこを通る光線
    bool design = FC_LENS && U.lens_info.x > 0.0f;
    float tm = U.cam_right.w > 0.0f ? focus_time(U, FOCUS_U) : 0.0f;
    float3 yc = float3(dot(y - C, Rv), dot(y - C, Uv), -dot(y - C, F));   // カメラ座標（z はフィルム側）
    float3 yl = 0.0f, ql = 0.0f, qw;
    float2 ap = 0.0f;
    float g;   // レンズの上の点を選んだ分の重み
    if (design) {
        yl = lens_from_cam(U, yc);
        float3 v = yl - float3(0.0f, 0.0f, U.lens_info2.x);
        float rv = length(v.xy), sn = rv / length(v);
        if (!(sn < U.lens_info2.z) || v.z >= 0.0f) return;
        uint bi = min(uint(sn / U.lens_info2.z * float(U.lb.w)), U.lb.w - 1u);
        float2 cs = rv > 0.0f ? v.xy / rv : float2(1.0f, 0.0f);
        if (U.lens_cell.x > 0.0f) {
            float2 e = abs(v.xy) / (length(v) * U.lens_cell.zw);
            if (any(e >= 1.0f)) return;
            bi = uint(e.y * 6.0f) * 8u + uint(e.x * 8.0f);
            cs = select(float2(1.0f), float2(-1.0f), v.xy < 0.0f);
        }
        float4 bx = tab[bi];
        if (!(bx.z > bx.x)) return;
        ql = float3(lens_from_tab(U, cs, mix(bx.xy, bx.zw, uq)), U.lens_info2.x);
        float3 qc = lens_to_cam(U, ql);
        qw = C + Rv * qc.x + Uv * qc.y - F * qc.z;
        g = (bx.z - bx.x) * (bx.w - bx.y);
    } else {
        ap = (U.lens.x >= 3.0f || U.lens.z != 1.0f) ? sample_aperture(U, uq) : sample_disk(uq);
        qw = C + (Rv * ap.x + Uv * ap.y) * U.cam_shift.w;
        g = 1.0f;
    }
    float3 wi = y - qw;
    float dist = length(wi);
    if (!(dist > 0.0f)) return;
    wi /= dist;
    float cc = dot(wi, F);
    if (!(cc > 1e-4f)) return;
    if (sk.w == 0.0f) {
        // Emission Sampling が片面だけの灯は、その面が見えているときだけ（反対の面は、カメラの側がすべて数える）
        INST_REF(EI, S, ts.inst, ts.tm);
        uint sides = (uint(S.mats[tri_material(S, EI, S.meshes[EI.info.x], ts.tri)].tex1.w) >> 3) & 3u;
        if (sides != 3u) {
            float3 Nf = (Inst && (EI.info.w & 1u) != 0u) ? -ny : ny;
            if ((sides & (dot(Nf, wi) > 0.0f ? 2u : 1u)) == 0u) return;
        }
        gy *= abs(dot(ny, wi));
    }
    gy /= dist * dist;

    float2 full = float2(U.win.zw);
    // 影の光線は、カメラの光線と同じ所（ニアクリップの先）から始める
    // 霧や空気は、カメラの側と同じく、レンズの前（tf）から数える
    float t0 = U.cam_fwd.w / cc, tf = 0.0f;
    int2 ip[4];
    float3 wt[4];
    uint nk = 1u;
    bool any_ok = false;
    float apx = 4.0f / (full.x * full.y);
    if (design) {
        // 波長ごとに屈折が違うので、等しい間隔の 4 本（スペクトルで描くときは、このパスの 3 本）を別々に通す
        bool disp = U.lens_info2.y > 0.0f;
        nk = disp ? (wl_on ? 3u : 4u) : 1u;
        float3 dl = normalize(ql - yl);
        float cl = dl.z;
        float3 os = ql + dl * ((U.lens_surf[0].x - ql.z) / cl);
        tf = dot(ql - os, dl);
        t0 += tf;
        g *= cl * U.lens_info.w / (apx * U.lens_film.x * U.lens_film.y);
        for (uint i = 0u; i < nk; i++) {
            ip[i] = -1;
            wt[i] = 0.0f;
            float lam = !disp ? 0.0f : wl_on ? wl.lam[i] : 380.0f + 85.0f * (float(i) + uw.x);
            float3 o = os - dl * 0.01f, d = dl;
            float T;
            if (!lens_fwd(U, o, d, lam, T) || !(d.z > 0.0f)) continue;
            float3 fq;
            float2 pf = lens_posed(U) ? lens_film_hit(U, o, d, tm, fq) : o.xy + d.xy * ((U.lens_film.w - o.z) / d.z);
            float2 s = -pf / U.lens_film.xy - U.cam_shift.xy;
            float2 px = float2(s.x + 1.0f, 1.0f - s.y) * 0.5f * full;
            float wf = 1.0f;
            ip[i] = int2(ph_pixel(px.x, U.clampv.z, uf.x, wf), ph_pixel(px.y, U.clampv.z, uf.y, wf)) - int2(U.win.xy);
            if (!(wf > 0.0f) || any(ip[i] < 0) || any(ip[i] >= int2(U.dims.xy))) continue;
            wt[i] = wf * T * (!disp ? float3(1.0f) : wl_on ? float3(i == 0u, i == 1u, i == 2u) : spectral_weight(lam) * 0.25f);
            any_ok = true;
        }
    } else {
        // 薄いレンズ: ピントの面での位置から画素を求める（ph_to_camera と同じ）
        float2 l2 = ap * U.cam_shift.w;
        float2 st = float2(dot(wi, Rv), dot(wi, Uv)) / cc;
        float jt = 1.0f;
        if (U.cam_up.w > 0.0f) {
            float2 r2 = st + l2 * focus_inv(U, 0.0f, tm);
            jt = 1.0f + dot(U.cam_focus.zw, l2);
            if (!(jt > 1e-3f)) return;
            st = r2 - l2 * (dot(U.cam_focus.zw, r2) / jt);
        } else {
            st += l2 / U.cam_focus.x;
        }
        float hw = length(CAM_R), hh = length(CAM_U);
        float2 px = (float2(st.x / hw - U.cam_shift.x, U.cam_shift.y - st.y / hh) + 1.0f) * 0.5f * full;
        float wf = 1.0f;
        ip[0] = int2(ph_pixel(px.x, U.clampv.z, uf.x, wf), ph_pixel(px.y, U.clampv.z, uf.y, wf)) - int2(U.win.xy);
        if (!(wf > 0.0f) || any(ip[0] < 0) || any(ip[0] >= int2(U.dims.xy))) return;
        if (U.lens.w > 0.0f) {
            float2 ndc = float2(px.x / full.x * 2.0f - 1.0f, 1.0f - px.y / full.y * 2.0f) * float2(hw, hh) / max(hw, hh);
            ndc = ndc * U.gh2.y + U.gh2.zw;
            if (length(ap - ndc * U.lens.w) > 1.0f) return;
        }
        wt[0] = wf;
        g /= apx * hw * hh * cc * cc * cc * jt;
        any_ok = true;
    }
    if (!any_ok || !(dist > t0)) return;

    VolStack vs;
    TM_SET(vs.tm, sp.tm);
    vs.n = 0u;
    vs.thit = U.misc.x;
    vs.ku = 0.0f;
    vs.kf = 0.0f;
    vs.seed = hash_combine(sp.pixel_seed, sp.index);
    if (FC_KUUKI && U.kuuki.x > 0.0f) {
        float3 sr, sa;
        vs.ku = kuuki_sig(U, kuuki_lam(wl_on, wl.lam), sr, sa);
    }
    float3 vis = shadow_geo<Accel, Isect, Inst>(S, U, accel, org_free(qw + wi * t0), wi, sk.w == 0.0f ? dist - t0 : (dist - t0) * 0.9999f, vs,
                                                uint2(0xffffffffu), sk.w == 0.0f ? uint2(ts.inst, ts.tri) : uint2(0xffffffffu));
    if (!(max3(vis) > 0.0f)) return;
    float3 of = qw + wi * tf;
    float df = dist - tf;
    if (FC_FOG && U.fog.x > 0.0f) vis *= fog_tr(U, of, wi, df);
    if (FC_KUUKI && max3(vs.ku) > 0.0f) vis *= kuuki_tr(U, vs.ku, vs.kf, of, wi, df, vs.seed);
    if (FC_KOUCHU && U.kouchu5.w > 0.0f) vis *= kouchu_tr(U, of, wi, 0.0f, df);
    if (FC_KEMURI) vis *= exp(-smoke_tau(S, of, wi, 0.0f, df));
    if (!(max3(vis) > 0.0f)) return;
    float3 le;
    if (sk.w == 0.0f) {
        PathInfo pi;
        pi.path = 1u; pi.ray_length = dist; pi.depth = 0u; pi.trans_depth = 0u; pi.foot = 0.0f;
        ts.wi = wi;
        ts.dist = dist;
        le = emit_tri_wl<Inst>(S, U, ts, pi, wl_on, wl);
    } else {
        GLight Lt = S.lights[k];
        le = wl_light(wl_on, wl, Lt.ext.zw, flame_intensity(Lt));
    }
    le *= vis * (alpha * gy * g);
    for (uint i = 0u; i < nk; i++) {
        if (!(max3(abs(wt[i])) > 0.0f)) continue;
        float3 v = le * wt[i];
        if (wl_on) v = wl.dn * v;
        if (!all(isfinite(v))) continue;
        uint j = (uint(ip[i].y) * U.dims.x + uint(ip[i].x)) * 4u;
        atomic_fetch_add_explicit(&acc[j], v.x, memory_order_relaxed);
        atomic_fetch_add_explicit(&acc[j + 1u], v.y, memory_order_relaxed);
        atomic_fetch_add_explicit(&acc[j + 2u], v.z, memory_order_relaxed);
    }
}
#ifndef MB
kernel void lamp_prim(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                      primitive_acceleration_structure accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                      device atomic_float* acc [[buffer(13)]], device const float4* src [[buffer(14)]], device const float* lb_a [[buffer(18)]]) {
    lamp_impl<primitive_acceleration_structure, intersector<triangle_data>, false>(id, U, accel, S, acc, src, lb_a);
}
#endif
kernel void lamp_inst(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                      INST_ACCEL accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                      device atomic_float* acc [[buffer(13)]], device const float4* src [[buffer(14)]], device const float* lb_a [[buffer(18)]]) {
    lamp_impl<INST_ACCEL, intersector<INST_TAGS>, true>(id, U, accel, S, acc, src, lb_a);
}
#ifndef MB
kernel void lamp_merged(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]],
                      primitive_acceleration_structure accel [[buffer(1)]], constant Scene& S [[buffer(2)]],
                      device atomic_float* acc [[buffer(13)]], device const float4* src [[buffer(14)]], device const float* lb_a [[buffer(18)]]) {
    lamp_impl<primitive_acceleration_structure, intersector<triangle_data>, true>(id, U, accel, S, acc, src, lb_a);
}
#endif

// ---------------------------------------------------------------------------
// 形を動かす変位（段階 25）: 頂点ごとにマテリアル出力の Displacement を評価する（Cycles の SHADER_EVAL_DISPLACE と
// shader_setup_from_displace）。頂点は、その頂点を使う最初の（変位のマテリアルの）三角形の角で評価する。
// Scene の meshes[0] は動かす前の形状、insts[0] はそれを置くオブジェクトの行列、objects は Object Info などが読む
// オブジェクト。items: x 三角形, y 角（0..2）, z プログラムの番号, w オブジェクトの番号。
// nrm: 評価に使う法線（形状の座標。スムーズな面は角の法線、フラットな面は頂点の法線）。
// progs: プログラムごとに [命令の位置・長さ・定数の位置・フラグ, (結果のオペランド, 0, 0, 0)]。
// out: 変位のベクトル（ワールド）
// ---------------------------------------------------------------------------
// 場所で変わるボリュームの上限の升目（段階 81）: 升目の 1 辺を k に分けた格子の点で、消散係数（3 色の大きいほう）を求める
struct VolMajJob {
    uint grid;
    uint nx, ny, nz;
    uint k;
    uint off;
    uint pad0, pad1;
};
kernel void vol_majorant(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]], constant Scene& S [[buffer(2)]],
                         constant VolMajJob& J [[buffer(3)]], device float* out [[buffer(4)]]) {
    if (id >= J.nx * J.ny * J.nz) return;
    uint ix = id % J.nx, iy = (id / J.nx) % J.ny, iz = id / (J.nx * J.ny);
    GVolGrid G = S.vgrids[J.grid];
    float3 p = G.lo.xyz + (float3(float(ix), float(iy), float(iz)) / float(J.k)) / G.inv.xyz;
    VolCoef c;
    c.s = 0.0f; c.a = 0.0f; c.e = 0.0f; c.gs = 0.0f; c.xw = 0.0f; c.xm = 0u;
    PathInfo pi = shadow_path_info();
    vol_coef_add(S, U, G.key.x, G.key.y, p, float3(0.0f, 0.0f, -1.0f), pi, c);
    float v = max3(c.s + c.a);
    out[J.off + id] = isfinite(v) ? v : 3.0e38f;
}

kernel void displace(uint id [[thread_position_in_grid]], constant Uniforms& U [[buffer(0)]], constant Scene& S [[buffer(2)]],
                     device const uint4* items [[buffer(3)]], device const float4* nrm [[buffer(4)]],
                     device const uint4* progs [[buffer(5)]], device float4* out [[buffer(6)]], constant uint& n [[buffer(7)]]) {
    if (id >= n) return;
    uint4 it = items[id];
    uint4 prog = progs[2u * it.z];
    uint res = progs[2u * it.z + 1u].x;
    device const GMesh& M = S.meshes[0];
    INST_REF(I, S, 0, 0.0f);
    uint t = it.x, k = it.y;
    float3 p[3];
    for (uint j = 0; j < 3u; j++) p[j] = xf_point<true>(I, VPOS(M, 3u * t + j, 0.0f));
    // 幾何法線（鏡像のオブジェクトでは裏返す。triangle_point_normal）
    float3 ng = cross(p[1] - p[0], p[2] - p[0]);
    if ((I.info.w & 1u) != 0u) ng = -ng;
    float lg = length(ng);
    ng = lg > 0.0f ? ng / lg : float3(0.0f, 0.0f, 1.0f);
    float3 nn = xf_normal<true>(I, nrm[id].xyz);
    float ln = length(nn);
    nn = ln > 0.0f ? nn / ln : ng;
    ShadeCtx C;
    TM_SET(C.tm, 0.0f);
    C.P = p[k];
    C.N = nn; C.Ng = ng; C.Ns = nn;
    // 視点への向きは無い（Cycles は wi = N にする）
    C.I = nn;
    float4 tl = M.tan[3u * t + k];
    float3 tw = xf_dir<true>(I, tl.xyz);
    float lt = length(tw);
    C.T = float4(lt > 0.0f ? tw / lt : float3(1.0f, 0.0f, 0.0f), (I.info.w & 1u) != 0u ? -tl.w : tl.w);
    C.uv = M.uv[3u * t + k];
    C.dPdx = 0.0f; C.dPdy = 0.0f; C.duvdx = 0.0f; C.duvdy = 0.0f;
    C.obj = it.w;
    C.backfacing = 0u;
    C.path = 0u;
    C.ray_length = 0.0f;
    C.depth = 0u;
    C.trans_depth = 0u;
    C.foot = 0.0f;
    C.inst = 0u; C.mesh = 0u; C.tri = t; C.xf = 1u;
    C.bary = k == 1u ? float2(1.0f, 0.0f) : k == 2u ? float2(0.0f, 1.0f) : float2(0.0f);
    C.dbx = 0.0f; C.dby = 0.0f;
    float4 R[MAX_REGS];
    for (uint j = 0; j < MAX_REGS; j++) R[j] = 0.0f;
    NoTrace tr;
    run_prog(S, U, C, prog, R, tr);
    float3 d = nd_fetch(R, S.prog_consts + prog.z, res).xyz;
    out[id] = float4(all(isfinite(d)) ? d : float3(0.0f), 0.0f);
}
