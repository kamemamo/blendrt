//! Metal レンダラー: シーンを GPU バッファに詰め、アクセラレーション構造を作り、
//! パストレーサーのカーネルをサンプル数ぶん実行する。

use crate::lighttree;
use crate::math::*;
use crate::scene::{
    blackbody_rec709, hotaru_scale, invert_affine, ha_ok, ita_ok, haku_ok, karakami_ok, nure_ok, ori_ok, planck_scale, raden_ok, urushi_ok, yu_ok, Camera, Input, LightKind, Material, ObjLink, Scene, TexData, BSDF_DTRANS, BSDF_HAKU, BSDF_HAKU_SHIFT, BSDF_NURE, BSDF_RADEN, BSDF_METAL_CONDUCTOR, BSDF_WASHI, BSDF_IGUSA, BSDF_IGUSA_DIR_SHIFT, BSDF_ITA, BSDF_KARAKAMI, BSDF_TSUCHI, BSDF_SHAPE_SHIFT, BSDF_REFR_ONLY, BSDF_METAL_MASK, BSDF_TRANSLUCENT, OPD_NONE,
    PROG_GABOR, PROG_RT, PROG_SKY,
};
use anyhow::{anyhow, bail, Context, Result};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSArray, NSString};
use objc2_metal::*;
use rayon::prelude::*;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

const SHADER: &str = include_str!("shaders/pathtrace.metal");
/// ノードプログラムの実行器（pathtrace.metal の `// @NODES@` の所に入れる）
const NODES: &str = include_str!("shaders/nodes.metal");
/// スペクトルの表（`tools/spectral_basis.py` で作る。pathtrace.metal の `// @SPECTRAL@` の所に入れる）
const SPECTRAL: &str = include_str!("shaders/spectral.metal");

/// シェーダーの版の印（段階 86。違う版で描いた途中結果を足さないため）
pub fn shader_key() -> u64 {
    [SHADER, NODES, SPECTRAL].iter().fold(0, |h, s| crate::part::hash(h, s.as_bytes()))
}

type Buf = Retained<ProtocolObject<dyn MTLBuffer>>;

// --- GPU 構造体（pathtrace.metal と同じ並び） ---

#[repr(C)]
#[derive(Clone, Copy)]
struct Uniforms {
    cam_pos: [f32; 4],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
    cam_fwd: [f32; 4],
    cam_shift: [f32; 4],
    cam_focus: [f32; 4],
    dims: [u32; 4],
    bounces: [u32; 4],
    misc: [u32; 4],
    world: [f32; 4],
    clampv: [f32; 4],
    env: [u32; 4],
    /// x, y 描く窓の左上（全体の画素）, z, w 全体の幅・高さ（ボーダー描画用）
    win: [u32; 4],
    /// x ミストの開始, y 1/ミストの深さ, z ミストの減衰の指数, w アルファの閾値（データパス用）
    film: [f32; 4],
    /// x フラグ（bit0 透過フィルム, bit1 データパス）
    pass: [u32; 4],
    /// 霧: x 濃さ（1/m, 0 = なし）, y 範囲（カメラからの半径）, z 前方散乱 g, w すべてのガラスに足す分散
    fog: [f32; 4],
    /// 霧の色（散乱の割合）
    fog_color: [f32; 4],
    /// レンズ: x 絞りの羽根の数, y 羽根の回転, z 1/縦横比, w 猫目ボケの強さ
    lens: [f32; 4],
    /// ワールドのボリューム: rgb 散乱係数, w 異方性
    vol_ws: [f32; 4],
    /// rgb 吸収係数, w 1 = ワールドのボリュームあり
    vol_wa: [f32; 4],
    /// rgb 発光
    vol_we: [f32; 4],
    /// x ボリュームの散乱の上限（Volume Bounces）, y 1 = オブジェクトのボリュームあり, z 1 = 発光するボリュームあり
    vol: [u32; 4],
    /// ライトツリー（段階 9）: x 節の数（0 = なし）, y フラグ（bit0 点・スポット・エリアを木で選ぶ, bit1 発光三角形を木で選ぶ, bit8〜 比べる候補の数（段階 128））,
    /// z 先頭に並べたサンの数（bit0 のとき）, w 作るときの指定（bit0 点・スポット・エリアも入れる, bit2 ライトツリーを使う）
    lt: [u32; 4],
    /// Sky Texture のワールド（段階 19）: Sky::p の 32 個
    sky: [[f32; 4]; 8],
    /// x 種類 + 1（0 = 空でない）, y 表のテクスチャ番号（-1 = なし）
    skyi: [u32; 4],
    /// ワールドの太陽（sun guiding）: xyz 向き, w 円盤の半径（0 = 使わない）
    bg_sun: [f32; 4],
    /// 太陽の円盤の下端・上端の波長ごとの値（段階 35。SkySpec::sun。18 個ずつ + 余り 2 つ）
    sky_sun: [[f32; 4]; 10],
    /// レンズ（段階 21）: x フィルムの半幅（m）, y 半高, z 射出瞳の表の半径の上限, w フィルムの z
    lens_film: [f32; 4],
    /// x 面の数（0 = レンズなし）, y 絞りの半径, z 後ろの面の頂点の z, w 明るさの正規化
    lens_info: [f32; 4],
    /// x 入射瞳の z（カメラの位置）, y 1 = 波長を選ぶ（色収差）
    lens_info2: [f32; 4],
    /// 面ごとに (頂点の z, 曲率半径, 有効径の半径, d 線の屈折率)。絞りは半径 0・屈折率 0
    lens_surf: [[f32; 4]; crate::lens::LENS_MAX],
    /// 面ごとの分散の係数 (b × 16, c × 1024) を半精度 2 つで（4 面ずつ）
    lens_iv: [[f32; 4]; crate::lens::LENS_MAX / 4],
    /// 面ごとの非球面の形（段階 112）: [0] (円錐定数, a4, a6, a8), [1] (a10〜a16), [2] (削り跡の傾き, 2π/輪の間隔, 0, 1 = 非球面)
    lens_asph: [[[f32; 4]; 3]; crate::lens::LENS_MAX],
    /// アオリとピント送り（段階 109）: [0] レンズの傾き（軸 × sin）・フィルムの中心のずれ, [1] 送った先のフィルムの z・ずれ, 1 = 使う
    lens_pose: [[f32; 4]; 2],
    /// 横と縦で違うレンズの表の範囲（段階 114。LensGpu::cell。0 = 丸いレンズ）
    lens_cell: [f32; 4],
    /// フィルムの中心からの距離ごとの射出瞳の範囲 (x0, y0, x1, y1)
    lens_pupil: [[f32; 4]; crate::lens::PUPIL_N],
    /// コースティクスの光子（段階 22）: x 集める半径 r, y 1/セルの大きさ（2r）, z 1/(πr²), w 半径の倍率
    ph: [f32; 4],
    /// x 1 パスの光子の数（0 = 使わない）, y ハッシュの表の大きさ − 1, z 1 = 表に入れる, w 光子の表の容量
    ph_i: [u32; 4],
    /// x 的の数, y 光子を出す光源の数
    ph_n: [u32; 4],
    /// シーンを囲む球: xyz 中心, w 半径
    ph_b: [f32; 4],
    /// レンズのゴースト（段階 23）: x 明るさの倍率, y コーティング（0 なし, 1 単層）, z 光線を出す平面の z（レンズ座標）,
    /// w その円盤の半径
    gh: [f32; 4],
    /// x 1 サンプルの光線の数（0 = 描かない）, y 光源の数, z カメラが指定した光線の数
    gh_i: [u32; 4],
    /// x センサーの反射率（段階 24）, yzw 猫目ボケに使う、描く範囲とカメラの枠の関係（Camera::frame）
    gh2: [f32; 4],
    /// 障子越しの光（段階 31）: x Translucent の面のセルの数（0 = 使わない）, y 1 = スペクトルで描く（段階 32）,
    /// z bit0 炎の光源がある, bit1 黒体のライトがある（段階 36）, w 1 回の呼び出しで続けて描くサンプルの数（段階 52）
    tl: [u32; 4],
    /// 月夜の空（段階 37）: Night::uniform
    night: [[f32; 4]; 8],
    /// 夜の目（段階 37）: x 強さ（0 = 使わない）, y 青み, z ぼけ
    eye: [f32; 4],
    gd: [f32; 4],
    /// 灯のボケ（段階 113）: x 1 サンプルの光線の数（0 = 使わない）, y 灯の数, z 受け持ちの表の中の、炎の始まり, w 瞳の表の数
    lb: [u32; 4],
    gd_i: [u32; 4],
    /// 光柱（段階 74）: x 板の面積 × 数（1/m。0 = なし）, y 傾きの標準偏差（rad）, z 層の下の高さ, w 層の上の高さ
    kouchu: [f32; 4],
    /// x 板で返して道を続ける確率, y 数える距離の上限（m）, z 結晶のある所の割合, w むらの横の大きさ（m）
    kouchu2: [f32; 4],
    /// 細氷のきらめき（段階 76）: x 向きのばらばらな結晶の面積 × 数（1/m。0 = なし）, y 返す光の広がりの半径² の上限（rad²）,
    /// z 数える距離の上限（m）, w 升目の大きさ（m）
    kouchu3: [f32; 4],
    /// x 結晶の数密度（1/m³）, y 1 つの面積（m²）, z 回折の広がりの半径²（rad²）, w 光りうる結晶の数の上限の重みの和 B（kira_table）
    kouchu4: [f32; 4],
    /// 灯を選ぶ 256 の表（4 つずつ）。下位 16 ビット 光源の番号, 上位 16 ビット その灯の欄の数（0 = 表を使わず一様に選ぶ）
    kira_tab: [[u32; 4]; 64],
    /// 空気（段階 77）: x 分子の散乱係数（550 nm、1/m。0 = なし）, y 粒の散乱係数, z 粒の吸収係数, w 層の上の高さ（m）
    kuuki: [f32; 4],
    /// x 粒の位相関数の g, y 粒のオングストローム指数, z カメラからの半径（m）
    kuuki2: [f32; 4],
    /// ハロ（段階 78）: x 向きのばらばらな結晶の、体積あたりの平均の影の面積（1/m。0 = なし）, y そろった板の側面の
    /// 面積の係数（1/m。光の高さ e で cos e を掛ける）, z 灯のハロのきらめきの、結晶の数の上限の係数 π·Pmax/W（0 = なし）, w Pmax
    halo: [f32; 4],
    /// 結晶で弱まる光（段階 79）: x 向きのばらばらな結晶の平均の影の面積 × 数（1/m）, y そろった板の側面の係数（1/m。
    /// 水平の成分を掛ける）, z 板の上下の面（1/m。|d.z| を掛ける）, w 1 = 光柱・きらめき・空気と、層の向こうの光を弱める
    kouchu5: [f32; 4],
    /// 灯のハロ（段階 80）: 光の点で描く灯を選ぶ 64 の表（4 つずつ。kira_tab と同じ形）
    halo_lt: [[u32; 4]; 16],
    /// 光の点で描く灯の番号（8 つまで。u32::MAX = なし）。ほかの灯と、きらめく距離の外は、なめらかなハロで数える
    halo_g: [[u32; 4]; 2],
    /// x 光の点で描く灯の、結晶の数の上限の重みの和 B_h（0 = 光の点なし）, y その灯の数
    halo2: [f32; 4],
    /// ワールドのボリュームの HG でない位相関数（段階 82。scene::Volume::phase と同じ形）
    vol_wp: [f32; 4],
    /// 一日を一度に描く（段階 92）: x 時刻の数
    day: [u32; 4],
    /// 水滴の霧（段階 99）: x 消散係数（1/m。0 = なし）, y この高さまで濃さ 1, z この高さで消える（ワールドの z、m）, w 位相関数の g
    kiri: [f32; 4],
    /// 霧のむら（段階 100）: x 強さ（0 = なし）, y・z 1 ÷ 横と縦の大きさ（1/m）
    mura: [f32; 4],
    /// むらの 3 つの細かさ: xyz ノイズの座標のずれ, w 座標の倍率
    mura_o: [[f32; 4]; 3],
    /// 偏光（段階 121）: x 1 = 偏りも運ぶ, y 1 = PL フィルターあり, zw フィルターが吸う向き（カメラの右と上の成分）
    pol: [f32; 4],
    /// 青空の偏り（段階 123）: x 1 = 使う, y 太陽（か月）の方位, z 1 = 沈んだ太陽の空の表もある, w その太陽の方位
    skypol: [f32; 4],
}

impl Default for Uniforms {
    fn default() -> Self {
        // すべて数の並びなので、0 で埋めたものが既定値
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GMaterial {
    base: [f32; 4],
    p0: [f32; 4],
    spec: [f32; 4],
    coat: [f32; 4],
    p1: [f32; 4],
    emission: [f32; 4],
    tex0: [i32; 4],
    tex1: [i32; 4],
    chan: [i32; 4],
    /// ノードプログラムのレジスタ（OPD_NONE = 使わない）: ベースカラー, メタリック, ラフネス, アルファ
    reg0: [u32; 4],
    /// 発光, 法線, 透過, -
    reg1: [u32; 4],
    /// x 命令の先頭, y 命令数, z 定数の先頭, w フラグ
    prog: [u32; 4],
    /// サブサーフェス: rgb 半径（Scale 込み）, w 重み
    sss: [f32; 4],
    /// x 異方性, y 入口の IOR, z 入口の粗さ α, w 方式（0 なし, 1 ランダムウォーク, 2 肌, 3 Christensen-Burley, 4 旧ランダムウォーク）
    sss2: [f32; 4],
    /// ボリューム: rgb 散乱係数, w 異方性
    vol_s: [f32; 4],
    /// rgb 吸収係数, w フラグ（bit0 あり, bit1 場所で変わる, bit2 発光あり, bit3 サーフェスなし, bit4 散乱あり）
    vol_a: [f32; 4],
    /// rgb 発光
    vol_e: [f32; 4],
    /// ボリュームのプログラム（prog と同じ形）
    vprog: [u32; 4],
    /// x 散乱, y 吸収, z 発光 のレジスタ（OPD_NONE = 定数）
    vreg: [u32; 4],
    /// x 異方性, y 回転, z フラグ（BSDF_*）, w 拡散の粗さ
    aniso: [f32; 4],
    /// x 薄膜の厚さ（nm）, y 薄膜の IOR, z シーンの粗さ
    film: [f32; 4],
    /// rgb シーン（重み × ティント）
    sheen: [f32; 4],
    /// ノードプログラムのレジスタ: 接線, 異方性, 回転, 葉の重み
    reg2: [u32; 4],
    /// 足し合わせる BSDF（葉）: x 最初の葉のマテリアル番号, y 葉の数（0 = なし）。z 発光の黒体の温度（float。0 = 黒体でない）,
    /// w 発光の赤の値に掛けて明るさにする倍率（float。段階 36）
    mix: [u32; 4],
    /// 和紙（段階 33。BSDF_WASHI のとき）: x まっすぐ抜ける割合, y 広がりの κ（von Mises-Fisher）, z 繊維のむらの強さ,
    /// w 繊維の長さ（m）
    washi: [f32; 4],
    /// い草（段階 34。BSDF_IGUSA のとき）: x 莖の太さ（m）, y 目の幅（m）, z 目のくぼみ, w 色のばらつき
    igusa: [f32; 4],
    /// 唐紙（段階 38。BSDF_KARAKAMI のとき）: x 雲母の重なり τ, y 傾きの σ, z 薄片の差し渡し（m）, w 摺りむら | x 文様, y 紋の大きさ, z 間隔
    kara: [f32; 4],
    kara2: [f32; 4],
    /// 磨いた板（段階 40。BSDF_ITA のとき）: 板の幅, 板の長さ, 年輪の幅（m）, 木目の濃さ | 繊維の反射 k, 広がり β, 杢, 磨き |
    /// 人の通る幅の半分（m）, 磨きのむら, うねり, 目やせ（m）。
    /// 土壁（BSDF_TSUCHI のとき）: 砂の粒（m）, ざらつき, こてむら, 色むら | 藁の量, 藁の長さ（m）, 藁の繊維の反射 k, 広がり β。
    /// 箔（段階 41。BSDF_HAKU のとき）: 1 辺, 箔足（m）, GGX の α, 皺 | 擦れのしきい値, 箔ごとのちがい, 0 箔押し 1 砂子, 砂子の覆う割合 |
    /// 切箔の 1 辺（m）, 野毛の割合, 霞。
    /// 濡れ（段階 42。BSDF_NURE のとき）: 膜のしきい値, まだらの大きさ（m）, しみ込み, 膜のなめらかさ | 膜の GGX の α,
    /// 水たまりのしきい値, 水たまりの大きさ（m）。
    /// 螺鈿（段階 45。BSDF_RADEN のとき）: 1 周期の厚さ（nm）, 場所のちがい, うねり, うねりの大きさ（m） | GGX の α, ばらつきの表の番号,
    /// 0 全面 1 割貝 2 微塵貝, 地の白さ | 1 片の大きさ（m）, すき間（m）, 微塵貝の重なり τ。
    /// 透き漆（段階 46。BSDF_RADEN で ita[1][2] が 3 以上）: 厚さ × 濃さ（µm）, 角の幅（m）, 角に残る割合, むら | 粒の大きさ（m）, 傾き,
    /// 3 粉なし 4 丸粉 5 梨地粉, 覆う割合 | 研ぎ出し, 霞, 金属, 濃さ。
    /// 釉薬（段階 47。ita[1][2] が 6）: 厚さ（mm）, 角の幅（m）, 角に残る割合, むら | 濃さ, 濁り（1/mm）, 6, 散乱の波長の指数 |
    /// 貫入の間隔（m）, 太さ（m）, 染まり方, 金属。kara = 釉際の Z, 波（m）, 溜まり, 黄み（1/mm）。kara2 = 柚肌。
    /// 板の風化（段階 69）: kara = 晩材の頂の色抜け, 谷の汚れ, 節の数（1/m²）, すき間（m）。kara2 = 雨の風化, その上の端の Z, ぼかし（m）, 干割れの数（1/m）
    ita: [[f32; 4]; 3],
    /// 雪（段階 53。tex1[3] の bit 6 のとき）: 厚さ X, 吸収の長さ（m）, 煤の吸収（1/m）, きらめきの面の面積（m²） | 傾きの限りの余弦
    /// （-2 = 全体が雪）, むら, むらの大きさ（m）, ざらつき
    yuki: [[f32; 4]; 2],
    /// ボリュームの HG でない位相関数（段階 82）: xyz 係数, w 散乱のうちその割合（0 = HG だけ。負なら Fournier-Forand、正なら Draine）
    vol_p: [f32; 4],
}

/// シェーダーの `GObject`: Texture Coordinate / Object Info が使うオブジェクトの情報
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GObject {
    /// ローカル → ワールド（3 行）
    m: [[f32; 4]; 3],
    /// ワールド → ローカル（3 行）
    i: [[f32; 4]; 3],
    /// xyz Generated の倍率, w Random（0..1）
    gmul: [f32; 4],
    /// xyz Generated の引く量
    gsub: [f32; 4],
    /// x パスインデックス, y UV マップあり（1 / 0）
    pass: [f32; 4],
    /// ライトリンク（段階 9）: x 受け手のライトセット, y 遮る側のシャドウセット, z ライトグループ（0 = なし）
    link: [u32; 4],
    /// 発光するオブジェクトとして: xy 照らすライトセット（64 bit）, zw 影を落とすシャドウセット（64 bit）
    mask: [u32; 4],
    /// オブジェクトの色（Object Info の Color / Alpha）
    color: [f32; 4],
}

#[allow(clippy::too_many_arguments)]
fn make_object(
    m: &M4,
    loc: V3,
    size: V3,
    random: u32,
    pass_index: u32,
    has_uv: bool,
    step_rate: f32,
    link: &ObjLink,
    color: [f32; 4],
    terminator: [f32; 2],
) -> GObject {
    let inv = invert_affine(m);
    let mut o = GObject::default();
    for r in 0..3 {
        o.m[r] = [m[0][r], m[1][r], m[2][r], m[3][r]];
        o.i[r] = [inv[0][r], inv[1][r], inv[2][r], inv[3][r]];
    }
    let mul: V3 = std::array::from_fn(|k| 0.5 / size[k]);
    o.gmul = [mul[0], mul[1], mul[2], random as f32 * (1.0 / u32::MAX as f32)];
    // w は Shadow Terminator の Shading Offset の周波数の倍率（Cycles の object.cpp と同じ 1 / (1 - 0.5 s)）
    o.gsub = [loc[0] * mul[0] - 0.5, loc[1] * mul[1] - 0.5, loc[2] * mul[2] - 0.5, 1.0 / (1.0 - 0.5 * terminator[1])];
    // 場所で変わるボリュームを進む歩幅: ワールドでの大きさの平均の 1/40（Cycles の偏りのある方式は 1/10）
    let world_size: f32 = (0..3).map(|k| 2.0 * size[k].abs() * (m[k][0] * m[k][0] + m[k][1] * m[k][1] + m[k][2] * m[k][2]).sqrt()).sum::<f32>() / 3.0;
    let step = (world_size * 0.025 * step_rate).max(1e-5);
    // w は Shadow Terminator の Geometry Offset（段階 29）
    o.pass = [pass_index as f32, if has_uv { 1.0 } else { 0.0 }, step, terminator[0]];
    o.link = [link.receiver_set, link.blocker_set, link.lightgroup, 0];
    o.mask = mask_words(link);
    o.color = color;
    o
}

/// リンクのマスク（照らすセット, 影を落とさせるセット）をシェーダーの 4 語にする
fn mask_words(link: &ObjLink) -> [u32; 4] {
    [link.light_mask as u32, (link.light_mask >> 32) as u32, link.shadow_mask as u32, (link.shadow_mask >> 32) as u32]
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GTexture {
    info: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GLight {
    pos: [f32; 4],
    dir: [f32; 4],
    u: [f32; 4],
    v: [f32; 4],
    strength: [f32; 4],
    spot: [f32; 4],
    /// x ライトツリーの光源番号（u32::MAX = 木に入っていない）, y ライトグループ（0 = なし）
    ext: [u32; 4],
    /// xy 照らすライトセット（64 bit）, zw 影を落とすシャドウセット（64 bit）
    link: [u32; 4],
}

/// シェーダーの `GLtNode`: ライトツリーの節
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GLtNode {
    /// xyz 箱の最小, w 強さ
    bmin: [f32; 4],
    /// xyz 箱の最大, w 円錐の theta_o
    bmax: [f32; 4],
    /// xyz 円錐の軸, w theta_e
    axis: [f32; 4],
    /// 葉: x 光源の先頭, y 数 / 内側: x 左の子, y 右の子。z 親（u32::MAX = 根）, w 1 = 葉
    info: [u32; 4],
    /// xy 照らすライトセット（子と光源の和）
    mask: [u32; 4],
    /// 円錐の三角関数（cone_trig）
    trig: [f32; 4],
}

/// 重要度の計算で毎回使う円錐の三角関数: cos θo, sin θo, cos(θo+θe)（π を超えれば −2）, cos(θe−θo)（負なら 2）
fn cone_trig(theta_o: f32, theta_e: f32) -> [f32; 4] {
    let oe = theta_o + theta_e;
    [
        theta_o.cos(),
        theta_o.sin(),
        if oe > std::f32::consts::PI { -2.0 } else { oe.cos() },
        if theta_e < theta_o { 2.0 } else { (theta_e - theta_o).cos() },
    ]
}

/// シェーダーの `GLtEmitter`: ライトツリーの光源（点・スポット・エリア・発光三角形）
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GLtEmitter {
    /// xyz 中心, w 強さ
    c: [f32; 4],
    /// xyz 円錐の軸, w theta_o
    axis: [f32; 4],
    /// 三角形の頂点（ワールド）。v0.w = theta_e, v1.w = 1/面積
    v0: [f32; 4],
    v1: [f32; 4],
    v2: [f32; 4],
    /// x 種類（0 ライト, 1 三角形）, y ライトの番号か発光三角形の表の番号, z 入っている葉
    info: [u32; 4],
    /// xy 照らすライトセット
    mask: [u32; 4],
    /// 円錐の三角関数（cone_trig。点・スポットは θo = 0 として）
    trig: [f32; 4],
}

/// シェーダーの `Scene`（各バッファの GPU アドレス）
#[repr(C)]
#[derive(Clone, Copy)]
struct SceneTable {
    ptrs: [u64; 44],
}

impl Default for SceneTable {
    fn default() -> Self {
        SceneTable { ptrs: [0; 44] }
    }
}

/// シェーダーの `GVolGrid`: 場所で変わるボリュームの上限の升目（段階 81）
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GVolGrid {
    /// xyz 箱の下の角（ワールド）, w 太陽までの透過率の表の先頭（段階 84。負 = なし）
    lo: [f32; 4],
    /// xyz 升目の数 / 箱の大きさ, w 細かい上限の升目の割り方 F（升目 1 辺を F に分ける。段階 83）
    inv: [f32; 4],
    /// xyz 升目の数, w 上限の表の先頭
    dims: [u32; 4],
    /// x オブジェクト（GObject）, y マテリアル, z 同じオブジェクトの次の升目（u32::MAX = なし）, w 細かい上限の表の先頭（段階 83）
    key: [u32; 4],
}

/// シェーダーの `VolMajJob`: 上限の升目 1 つの格子の点で係数を求める仕事
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VolMajJob {
    grid: u32,
    n: [u32; 3],
    k: u32,
    off: u32,
    pad: [u32; 2],
}

/// 上限の升目の 1 辺を、係数を調べる格子でいくつに分けるか（段階 81）
const VOL_MAJ_SUB: u32 = 8;
/// 上限の升目の 1 辺の長さ（オブジェクトの歩幅の何倍か）と、1 辺の升目の数の上限
const VOL_MAJ_CELL: f32 = 2.0;
const VOL_MAJ_DIM: u32 = 32;
/// 升目の上限 = （格子の点の最大 + となり合う格子の点の差の最大）× 余裕 + 床（箱全体の最大に対する割合）。
/// 格子の点の間に細い山があっても、そのまわりで値が大きく変わるので、差を足すと山を越えやすい。
/// 上限を超える係数があると、その分だけ明るく偏る（重みが負になる分を捨てるため）
const VOL_MAJ_MARGIN: f32 = 1.1;
const VOL_MAJ_FLOOR: f32 = 0.02;
/// 細かい上限の升目（段階 83）: 升目 1 辺を何に分けるか（VOL_MAJ_SUB を割り切る数）と、1 つのボリュームの細かい升目の数の上限。
/// 仮の衝突の所で細かい上限を読み、細かい上限 / 升目の上限 の確率でだけ係数を求める（ほかは係数を求めずに仮の衝突とする）
const VOL_MAJ_FINE: u32 = 4;
const VOL_MAJ_FINE_MAX: u64 = 1 << 21;

/// シェーダーの `GMesh`: 1 つの形状のバッファ（ローカル座標、三角形のコーナーごと）
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GMesh {
    pos: u64,
    nrm: u64,
    uv: u64,
    tan: u64,
    slot: u64,
    /// 三角形ごとの元のオブジェクト（GObject の番号）。無ければ 0
    src: u64,
    ntri: u32,
    /// bit0 src あり
    flags: u32,
    /// 属性（属性ごとに三角形のコーナーの値 [f32; 4]）と、属性ごとの（名前のハッシュ, bit0 float2）
    attr: u64,
    ainfo: u64,
    nattr: u32,
    /// 露光の間に変形する形状の、時刻の数（段階 122。0 = 変形しない）
    nkey: u32,
    /// 形を動かす前の位置（コーナーごと。段階 25）。動かしていなければ 0
    orig: u64,
    /// 時刻ごとの位置（コーナーごと × nkey）と、その後ろに法線
    mot: u64,
}

/// シェーダーの `GInstance`: 形状を置く行列とマテリアル
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GInstance {
    /// ローカル → ワールド（3 行）
    m: [[f32; 4]; 3],
    /// 法線の変換（逆転置 = 余因子行列 × 行列式の符号。3 行）
    n: [[f32; 4]; 3],
    /// x 形状の番号, y スロット表の先頭, z スロット数, w フラグ（bit0 鏡像）
    info: [u32; 4],
    /// x 発光三角形の pdf 表の先頭（u32::MAX = 発光なし）, y オブジェクト（GObject）の番号, w 動く物の行列の場所（0 = 動かない）
    emit: [u32; 4],
}

/// MTLAccelerationStructureInstanceDescriptor と同じ並び（64 バイト）
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct InstDesc {
    /// 列ごとの 4x3 行列
    m: [[f32; 3]; 4],
    options: u32,
    mask: u32,
    ift_offset: u32,
    accel_index: u32,
}

/// MTLAccelerationStructureMotionInstanceDescriptor と同じ並び（44 バイト。段階 122）
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct MotionInstDesc {
    options: u32,
    mask: u32,
    ift_offset: u32,
    accel_index: u32,
    user_id: u32,
    /// 行列の並びの先頭と数（MotionXf。露光の始め 0 から終わり 1 までを等しく分ける）
    first: u32,
    count: u32,
    /// 範囲の外の時刻（0 = 端で止まる）
    border: [u32; 2],
    time: [f32; 2],
}

/// 時刻ごとの行列（列ごとの 4x3）
type MotionXf = [[f32; 3]; 4];

type Accel = Retained<ProtocolObject<dyn MTLAccelerationStructure>>;
type Pipeline = Retained<ProtocolObject<dyn MTLComputePipelineState>>;

/// 向きの学習（段階 43）: 升目の表の大きさ（2 の累乗）と、升目 1 つの数の個数（シェーダーの GD_STRIDE）
const GUIDE_SLOTS: usize = 1 << 16;
const GUIDE_STRIDE: usize = 272;
/// 升目の大きさ ÷ カメラからの距離（この大きさ以下の 2 の累乗にする）
const GUIDE_CELL: f32 = 0.08;
/// 打ち切りの強さ（大きいほどパスを長く残す）。書院の 5 場面で、誤差 × 時間が小さかった値
const GUIDE_ROULETTE: f32 = 1.5;
/// 学習を続けるサンプルの数（2 の累乗）
const GUIDE_TRAIN: u32 = 1024;
/// 初めにすべてのパスで学習するサンプルの数。そのあとは、書き込みの時間を減らすため 4 回に 1 回の呼び出しだけで学習する（段階 52）
const GUIDE_WARMUP: u32 = 64;
/// 光源を調べる確率の強さ（段階 52）: 小さいほど、絵に効かない光源を多く飛ばす。これより小さいとノイズが増えて割に合わない
const GUIDE_NEE: f32 = 4.0;
/// 選ぶ表を作るカーネル（guide_build）の番号
const GUIDE_MODE: usize = 13;

// シェーダーの関数定数（段階 16）。シーンで使う機能のビット。番号は pathtrace.metal の FEATURE と同じ
const FC_LT: u64 = 1 << 0; // ライトツリー
const FC_LINKS: u64 = 1 << 1; // ライトリンク・シャドウリンク
const FC_LG: u64 = 1 << 2; // ライトグループのパス
const FC_VOL: u64 = 1 << 3; // ボリューム
const FC_FOG: u64 = 1 << 4; // 霧
const FC_ALPHA: u64 = 1 << 5; // アルファ・影レイの遅い経路
const FC_EMIT: u64 = 1 << 6; // 発光する面
const FC_NODES: u64 = 1 << 7; // ノードプログラム
const FC_MIX: u64 = 1 << 8; // 足し合わせる BSDF
const FC_SSS: u64 = 1 << 9; // サブサーフェス
const FC_EXT: u64 = 1 << 10; // 段階 12 の BSDF
const FC_DISP: u64 = 1 << 11; // 分散
const FC_FILM: u64 = 1 << 12; // 透過フィルム・データパス
const FC_RT: u64 = 1 << 13; // ノードの中でレイを飛ばす（Ambient Occlusion・Bevel）
const FC_SKY: u64 = 1 << 14; // Sky Texture（ワールド・マテリアル）
const FC_GABOR: u64 = 1 << 15; // Gabor Texture
const FC_LENS: u64 = 1 << 16; // レンズの設計データで描くカメラ
const FC_PHOTON: u64 = 1 << 17; // コースティクスの光子を集める
const FC_TL: u64 = 1 << 18; // 障子越しの光（Translucent の面を光源として選ぶ。段階 31）
const FC_SPEC: u64 = 1 << 19; // スペクトルで描く（段階 32）
const FC_FLAME: u64 = 1 << 20; // 炎の光源（段階 36）
const FC_PLANCK: u64 = 1 << 21; // 黒体の光（スペクトルで描くときの色温度。段階 36）
const FC_NIGHT: u64 = 1 << 22; // 月夜の空（段階 37）
const FC_ROD: u64 = 1 << 23; // 桿体の明るさも足し込む（夜の目。段階 37）
const FC_KARA: u64 = 1 << 24; // 唐紙の雲母（段階 38）
const FC_DUSK: u64 = 1 << 25; // 沈んだ太陽の空（段階 39）
const FC_ITA: u64 = 1 << 26; // 磨いた板と土壁（段階 40）
const FC_HAKU: u64 = 1 << 27; // 箔（段階 41）
const FC_NURE: u64 = 1 << 28; // 濡れ（段階 42）
const FC_GUIDE: u64 = 1 << 29; // 光の来る向きの学習（段階 43）
const FC_FLICK: u64 = 1 << 30; // 曲がった炎（段階 44）
const FC_RADEN: u64 = 1 << 31; // 螺鈿の貝（段階 45）
const FC_URU: u64 = 1 << 32; // 透き漆と蒔絵（段階 46）
const FC_YU: u64 = 1 << 33; // 釉薬（段階 47）
const FC_ORI: u64 = 1 << 34; // 織物（段階 49）
const FC_YUTEKI: u64 = 1 << 35; // 油滴と曜変の斑点（段階 51）
const FC_YUKI: u64 = 1 << 36; // 雪（段階 53）
const FC_HA: u64 = 1 << 37; // 葉（段階 54）
const FC_KEMURI: u64 = 1 << 38; // 煙（段階 66）
const FC_KOUCHU: u64 = 1 << 39; // 光柱（段階 74）
const FC_KUUKI: u64 = 1 << 40; // 空気の澄み具合（段階 77）
const FC_PHASE: u64 = 1 << 41; // HG でない位相関数（段階 82）
const FC_DAY: u64 = 1 << 42; // 一日を一度に描く（段階 92）
const FC_KIRI: u64 = 1 << 43; // 水滴の霧（段階 99）
const FC_MURA: u64 = 1 << 44; // 霧のむら（段階 100）
const FC_LB: u64 = 1 << 45; // 灯のボケ（段階 113）
const FC_POL: u64 = 1 << 46; // 偏光（段階 121）
const FC_NOISE: u64 = 1 << 47; // 画素ごとのノイズの大きさを測る（--noise）
const FC_RIS: u64 = 1 << 48; // ライトツリーで選んだ候補を何個か比べる（段階 128）
const FC_ADAPT: u64 = 1 << 49; // きれいになった升目を飛ばす（段階 129）
const FC_COUNT: usize = 50;
const FC_ALL: u64 = (1 << FC_COUNT) - 1;
/// Uniforms をつなぐ。setBytes は 4 KB までと決まっているので、小さなバッファにする（使い終わるまでコマンドバッファが持つ）
fn set_uniforms(enc: &ProtocolObject<dyn MTLComputeCommandEncoder>, u: &Uniforms) {
    let n = std::mem::size_of::<Uniforms>();
    let b = unsafe { enc.device().newBufferWithBytes_length_options(NonNull::from(u).cast(), n, MTLResourceOptions::StorageModeShared) };
    let b = b.expect("定数のバッファを作れません");
    unsafe { enc.setBuffer_offset_atIndex(Some(&b), 0, 0) };
}

const _: () = assert!(FC_ADAPT == 1 << (FC_COUNT - 1), "FC_COUNT は、いちばん大きい FC_* の番号 + 1 にする");

/// ライトツリーで選ぶ光源の候補の数（段階 128）。点・スポット・エリアのライトを木で選ぶとき（9 個以上）だけ比べる。
/// 候補を増やすとノイズは減るが、木をたどり直すぶん遅くなる。空気の中の光（霧・ボリューム・光柱など）を計算する場面は
/// 1 サンプルが重く、増やした分が目立たないので多くする。BLENDRT_RIS=n で変える（1 = 比べない。確かめる用）
fn light_candidates(lt_flags: u32, air: bool) -> u32 {
    if let Some(n) = std::env::var("BLENDRT_RIS").ok().and_then(|v| v.parse::<u32>().ok()) {
        return n.clamp(1, 64);
    }
    match (lt_flags & 1 != 0, air) {
        (false, _) => 1,
        (true, false) => 3,
        (true, true) => 8,
    }
}

/// カーネルのパイプラインを作る。feats が None なら関数定数を与えない汎用の版（すべての機能が使える）、
/// Some なら使わない機能のコードを消した版
fn make_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
    mode: usize,
    feats: Option<u64>,
) -> Result<Pipeline> {
    // 3〜5 はコースティクスの光子を飛ばすカーネル（段階 22）、6〜8 はレンズのゴースト（段階 23）、9 は形を動かす変位（段階 25）、
    // 10〜12 は障子越しの光の下見（段階 31）、13 は向きの学習の表を作る（段階 43）
    let name = NSString::from_str(
        [
            "render_prim",
            "render_inst",
            "render_merged",
            "photon_prim",
            "photon_inst",
            "photon_merged",
            "ghost_prim",
            "ghost_inst",
            "ghost_merged",
            "displace",
            "tl_probe_prim",
            "tl_probe_inst",
            "tl_probe_merged",
            "guide_build",
            "vol_majorant",
            "lamp_prim",
            "lamp_inst",
            "lamp_merged",
        ][mode],
    );
    // 関数定数を使う関数は、値を 1 つも与えないとき（汎用の版）も constantValues つきで取り出す
    let values = MTLFunctionConstantValues::new();
    if let Some(f) = feats {
        for i in 0..FC_COUNT {
            let on = (f >> i) & 1 != 0;
            unsafe { values.setConstantValue_type_atIndex(NonNull::from(&on).cast(), MTLDataType::Bool, i) };
        }
    }
    let func = library
        .newFunctionWithName_constantValues_error(&name, &values)
        .map_err(|e| anyhow!("{name} 関数を作れません: {}", e.localizedDescription()))?;
    let t0 = Instant::now();
    let p = device
        .newComputePipelineStateWithFunction_error(&func)
        .map_err(|e| anyhow!("パイプライン作成に失敗: {}", e.localizedDescription()))?;
    if std::env::var_os("BLENDRT_VERBOSE").is_some() {
        let which = feats.map_or("汎用".to_string(), |f| format!("機能 {f:#06x}"));
        eprintln!("パイプライン {name}（{which}）: {:.2} 秒", t0.elapsed().as_secs_f64());
    }
    Ok(p)
}

/// マテリアルが使う機能のビット（FC_*）
fn material_features(gmats: &[GMaterial]) -> u64 {
    let mut f = 0u64;
    for m in gmats {
        if m.tex1[3] & 1 != 0 {
            f |= FC_ALPHA;
        }
        if m.emission[..3].iter().any(|&e| e != 0.0) {
            f |= FC_EMIT;
        }
        if m.emission[3] > 0.0 {
            f |= FC_DISP;
        }
        if m.prog[1] > 0 {
            f |= FC_NODES;
        }
        if m.vol_p[3] != 0.0 {
            f |= FC_PHASE;
        }
        // 面とボリュームのプログラムが使う機能
        let pf = (if m.prog[1] > 0 { m.prog[3] } else { 0 }) | (if m.vprog[1] > 0 { m.vprog[3] } else { 0 });
        if pf & PROG_RT != 0 {
            f |= FC_RT;
        }
        if pf & PROG_SKY != 0 {
            f |= FC_SKY;
        }
        if pf & PROG_GABOR != 0 {
            f |= FC_GABOR;
        }
        if m.mix[1] > 0 {
            f |= FC_MIX;
        }
        if m.mix[2] != 0 {
            f |= FC_PLANCK;
        }
        if m.sss[3] > 0.0 {
            f |= FC_SSS;
        }
        if m.tex1[3] & 64 != 0 {
            f |= FC_YUKI;
        }
        if m.tex1[3] & 128 != 0 {
            f |= FC_HA;
        }
        if m.tex1[3] & 4 != 0 {
            f |= FC_EXT;
            if m.aniso[2] as u32 & BSDF_KARAKAMI != 0 {
                f |= FC_KARA;
            }
            if m.aniso[2] as u32 & (BSDF_ITA | BSDF_TSUCHI) != 0 {
                f |= FC_ITA;
            }
            if m.aniso[2] as u32 & BSDF_RADEN == BSDF_RADEN {
                if m.ita[1][2] > 6.5 {
                    // 箔の糸は箔と同じ金属の面になる
                    f |= FC_ORI | if m.ita[1][3] > 2.5 { FC_HAKU } else { 0 };
                } else if m.ita[1][2] > 5.5 {
                    f |= FC_YU | if m.igusa[0] > 0.0 { FC_YUTEKI } else { 0 };
                } else if m.ita[1][2] > 2.5 {
                    // 研ぎ出した丸粉は箔と同じ金属の面になる
                    f |= FC_URU | if m.ita[1][2] == 4.0 { FC_HAKU } else { 0 };
                } else {
                    f |= FC_RADEN;
                }
            } else if m.aniso[2] as u32 & BSDF_HAKU != 0 {
                f |= FC_HAKU;
            }
            if m.aniso[2] as u32 & BSDF_NURE != 0 {
                f |= FC_NURE;
            }
        }
    }
    f
}

/// 裏のスレッドで作っている、使わない機能を消したパイプライン
struct SpecJob {
    mode: usize,
    feats: u64,
    handle: std::thread::JoinHandle<Result<SendBox<Pipeline>>>,
}

/// GPU に載せた形状（BLAS 付き）。key が同じなら次の更新でも使い回す
#[derive(Clone)]
struct GpuMesh {
    key: u64,
    ntri: usize,
    buf: Buf,
    blas: Accel,
    table: GMesh,
    /// テクスチャ空間（中心, 半径）。展開していない形状の Generated 座標に使う
    texspace: (V3, V3),
    /// UV マップがある（UV パス用）
    has_uv: bool,
    /// 露光の間に変形する形状の、時刻ごとの頂点と法線（段階 122）
    mot: Option<Buf>,
    /// 形を動かす変位（段階 25）の中身の指紋（0 = 動かしていない）
    disp_sig: u64,
    /// 動かす前の形状（ビューポートで、マテリアルが変わったときに動かし直す用。最終レンダリングでは持たない）
    base: Option<std::sync::Arc<crate::scene::Geometry>>,
}

impl GpuMesh {
    /// CPU から見た頂点（ローカル座標、コーナーごと）
    fn positions(&self) -> &[[f32; 3]] {
        unsafe { std::slice::from_raw_parts(self.buf.contents().as_ptr() as *const [f32; 3], self.ntri * 3) }
    }

    fn slots(&self) -> &[u32] {
        let off = (self.table.slot - self.table.pos) as usize;
        unsafe { std::slice::from_raw_parts((self.buf.contents().as_ptr() as *const u8).add(off) as *const u32, self.ntri) }
    }

    /// 三角形ごとの元のオブジェクト（展開した形状だけ）
    fn srcs(&self) -> Option<&[u32]> {
        if self.table.flags & 1 == 0 {
            return None;
        }
        let off = (self.table.src - self.table.pos) as usize;
        Some(unsafe { std::slice::from_raw_parts((self.buf.contents().as_ptr() as *const u8).add(off) as *const u32, self.ntri) })
    }
}

/// テクスチャと環境マップの表（マテリアルが変わらない間は使い回す）
#[derive(Clone)]
struct TexState {
    texs: Buf,
    ldr: Buf,
    hdr: Buf,
    /// テクスチャごとの平均色（発光の見積もり用）
    avg: Vec<V3>,
    marg: Buf,
    cond: Buf,
    env_pdf: Buf,
    env_info: [u32; 4],
}

/// 前回の更新の中身（変わっていなければ累積をやり直さない）。
/// インスタンスとライトは並び順によらずに比べる（選択を変えただけでも depsgraph の順番は変わる）
#[derive(PartialEq)]
struct Snapshot {
    /// インスタンスごとに（形状の識別子, 行列, マテリアル）を並べて整列したもの
    insts: Vec<Vec<u8>>,
    mats: Vec<u8>,
    lights: Vec<Vec<u8>>,
    uniforms: Vec<u8>,
}

/// 行列の 3 行
fn xf_rows(m: &M4) -> [[f32; 4]; 3] {
    std::array::from_fn(|r| [m[0][r], m[1][r], m[2][r], m[3][r]])
}

/// 今のシーンのインスタンス（シーンの順）と、それを GPU に並べるのに要るもの。
/// 合わせた形状ができたときに、シーンを受け取り直さずに並べ直すために持っておく
struct Frame {
    ginsts: Vec<GInstance>,
    descs: Vec<InstDesc>,
    /// インスタンスごとの中身（形状の識別子・行列・スロット・オブジェクト）。合わせた形状と突き合わせる
    keys: Vec<Vec<u8>>,
    slots: Vec<u32>,
    gobjs: Vec<GObject>,
    gmats: Vec<GMaterial>,
    mat_emit: Vec<Option<V3>>,
    prog_code: Vec<[u32; crate::scene::INST_WORDS]>,
    prog_consts: Vec<[f32; 4]>,
    glights: Vec<GLight>,
    /// 灯の種類ごとのライトの光の量（段階 73。W の輝度。波長を選ぶ表の重み。スペクトルで描かないなら 0）
    akari_pow: [f64; 7],
    /// 灯の種類（0 なし、1〜7）をマテリアルごとに（スペクトルで描かないなら 0）
    mat_akari: Vec<u32>,
    /// 薪の火（段階 63）の塊
    maki: MakiData,
    /// 物ごとの、露光の間の行列（段階 122。空 = 動かない）と、シェーダーの Scene::mkeys
    motion: Vec<Vec<M4>>,
    mkeys: Vec<[f32; 4]>,
    /// 単位行列のインスタンス 1 つ（BLAS を直接たどる）
    direct: bool,
    /// マテリアルが使う機能（FC_*）
    mat_feats: u64,
}

/// 止まっているインスタンスをワールド座標の 1 つの形状に合わせたもの（段階 5）。
/// インスタンス AS は 2 段をたどるぶん遅いので、動いていないものはこれ 1 つにまとめて置く。
/// 三角形ごとに（何番目のメンバーか, 元の三角形番号）を持ち、当たったら元のインスタンスで陰影を計算する
struct Merged {
    /// メンバーの中身（Frame::keys と同じもの）。この順に GInstance を並べる
    members: Vec<Vec<u8>>,
    /// ワールド座標の頂点 | （メンバー番号, 三角形番号）
    buf: Buf,
    blas: Accel,
    table: GMesh,
}

/// 裏のスレッドで作っている合わせた形状
struct MergeJob {
    members: Vec<Vec<u8>>,
    handle: std::thread::JoinHandle<Result<SendBox<(Buf, Accel, GMesh)>>>,
}

/// Metal のデバイスとバッファはどのスレッドから使ってもよい
struct SendBox<T>(T);
unsafe impl<T> Send for SendBox<T> {}

/// 合わせた形状を作る: メンバーの頂点をワールド座標にして 1 つのバッファに詰め、BLAS を作る
fn merge_geometry(
    device: &ProtocolObject<dyn MTLDevice>,
    items: &[(Buf, usize, [[f32; 4]; 3])],
) -> Result<(Buf, Accel, GMesh)> {
    let ntri: usize = items.iter().map(|i| i.1).sum();
    let pos_bytes = (ntri * 36).div_ceil(16) * 16;
    let buf = device
        .newBufferWithLength_options((pos_bytes + ntri * 8).max(16), MTLResourceOptions::StorageModeShared)
        .context("GPU バッファを確保できません")?;
    let base = buf.contents().as_ptr() as *mut u8;
    let pos = unsafe { std::slice::from_raw_parts_mut(base as *mut [f32; 3], ntri * 3) };
    let map = unsafe { std::slice::from_raw_parts_mut(base.add(pos_bytes) as *mut [u32; 2], ntri) };
    // メンバーごとに書き込む場所を切り分けて、並列に変換する
    let mut parts = Vec::with_capacity(items.len());
    let (mut pos_rest, mut map_rest) = (pos, map);
    for (k, it) in items.iter().enumerate() {
        let (p, pr) = pos_rest.split_at_mut(it.1 * 3);
        let (m, mr) = map_rest.split_at_mut(it.1);
        pos_rest = pr;
        map_rest = mr;
        parts.push(SendBox((k as u32, it, p, m)));
    }
    parts.into_par_iter().for_each(|part| {
        let (k, (src, n, m), p, mp) = part.0;
        let src = unsafe { std::slice::from_raw_parts(src.contents().as_ptr() as *const [f32; 3], n * 3) };
        for (d, s) in p.iter_mut().zip(src) {
            *d = std::array::from_fn(|r| m[r][0] * s[0] + m[r][1] * s[1] + m[r][2] * s[2] + m[r][3]);
        }
        for (t, e) in mp.iter_mut().enumerate() {
            *e = [k, t as u32];
        }
    });
    let queue = device.newCommandQueue().context("コマンドキューを作れません")?;
    let blas = build_blas(device, &queue, &[(&buf, ntri, None)])?.pop().context("BLAS を作れません")?;
    let a = buf.gpuAddress();
    let table = GMesh { pos: a, nrm: 0, uv: 0, tan: 0, slot: 0, src: a + pos_bytes as u64, ntri: ntri as u32, flags: 2, ..Default::default() };
    Ok((buf, blas, table))
}

/// 合わせた形状のメンバーを、今のシーンのインスタンスに 1 つずつ当てる（シーンの番号をメンバーの順に返す）。
/// 1 つでも見つからなければ None（動いた・消えた）
fn match_members(members: &[Vec<u8>], keys: &[Vec<u8>]) -> Option<Vec<usize>> {
    let mut by: HashMap<&[u8], Vec<usize>> = HashMap::new();
    for (i, k) in keys.iter().enumerate().rev() {
        by.entry(k.as_slice()).or_default().push(i);
    }
    members.iter().map(|m| by.get_mut(m.as_slice()).and_then(|v| v.pop())).collect()
}

fn sorted_keys(keys: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut v = keys.to_vec();
    v.sort_unstable();
    v
}

fn bytes_of<T: Copy>(v: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}

pub struct Output {
    pub color: Vec<[f32; 4]>,
    pub albedo: Vec<[f32; 4]>,
    pub normal: Vec<[f32; 4]>,
    /// 桿体の明るさ（夜の目を使うときだけ。段階 37）
    pub rod: Vec<f32>,
    /// カメラから直に見える蛍の光の輝度（色と同じ単位。蛍のない場面では空。段階 56）
    pub keep: Vec<f32>,
}

/// F12 の描画結果のパス（どれも窓の大きさ、上の行から）
pub struct Passes {
    /// 色（透過フィルムならアルファで乗算済み）と アルファ
    pub combined: Vec<[f32; 4]>,
    pub albedo: Vec<[f32; 4]>,
    /// デノイズ用の法線
    pub denoise_normal: Vec<[f32; 4]>,
    /// 桿体の明るさ（夜の目を使うときだけ）
    pub rod: Vec<f32>,
    /// カメラから直に見える蛍の光の輝度（Output と同じ）
    pub keep: Vec<f32>,
    /// 以下はデータパスを有効にしたときだけ（無ければ空）
    pub depth: Vec<f32>,
    pub mist: Vec<f32>,
    pub position: Vec<[f32; 3]>,
    pub normal: Vec<[f32; 3]>,
    /// u, v, 当たった割合
    pub uv: Vec<[f32; 3]>,
    pub object_index: Vec<f32>,
    pub material_index: Vec<f32>,
    /// ライトグループごとの色（Combined_<名前>。グループ 1 から順に）
    pub lightgroups: Vec<Vec<[f32; 4]>>,
}

impl Passes {
    /// 一日を一度に描いた（段階 92）絵を、時刻ごとに取り出す（最後のグループは、時刻によらない光）
    pub fn day_images(&self) -> Vec<Vec<[f32; 4]>> {
        let Some((rest, times)) = self.lightgroups.split_last() else { return Vec::new() };
        times.iter().map(|t| t.iter().zip(rest).map(|(a, b)| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3]]).collect()).collect()
    }
}

/// フィルムの設定（F12 用）
#[derive(Clone, Copy, Debug, Default)]
pub struct Film {
    /// 背景を透明にする
    pub transparent: bool,
    /// 深度・ミスト・位置・法線・UV・インデックスのパスを作る
    pub data_passes: bool,
    pub mist_start: f32,
    pub mist_depth: f32,
    /// ミストの減衰の指数（Quadratic 2, Linear 1, Inverse Quadratic 0.5）
    pub mist_falloff: f32,
    /// これより不透明な面でデータパスを取る（Cycles の pass_alpha_threshold）
    pub alpha_threshold: f32,
}

pub struct Renderer {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    /// モーションブラーのカーネル（段階 122）。作るときの場面で決まる
    mb: bool,
    library: Retained<ProtocolObject<dyn MTLLibrary>>,
    /// [BLAS を直接たどる版, インスタンス AS 版, 合わせた形状の BLAS を直接たどる版]（使うときに作る）
    pipelines: [Option<Pipeline>; 14],
    /// 使わない機能を消したパイプライン（版, 機能のビット, パイプライン）
    spec: Vec<(usize, u64, Pipeline)>,
    /// 裏で作っているもの
    spec_jobs: Vec<SpecJob>,
    /// 作れなかったもの（版, 機能のビット）。作り直さない
    spec_failed: Vec<(usize, u64)>,
    /// 使わない機能を消したパイプラインができるのを待つ（最終レンダリング）
    wait_spec: bool,
    /// 今描いている版（版, 機能のビット。汎用の版は u32::MAX）。BLENDRT_VERBOSE で切り替えを表示する
    cur_pipe: Option<(usize, u64)>,
    /// 今使う版（0 = BLAS を直接, 1 = インスタンス AS, 2 = 合わせた形状の BLAS を直接）
    mode: usize,
    /// たどる AS（BLAS そのもの、またはインスタンス AS）
    accel: Option<Accel>,
    /// 載せている形状（シェーダーの形状番号の順）
    meshes: Vec<GpuMesh>,
    tex: Option<TexState>,
    filter: Buf,
    /// filter の中身（波長を選ぶ表が変わったかを見る）
    filter_data: Vec<f32>,
    /// ポジフィルム（段階 115）の設定
    film: crate::film::Setup,
    /// Cycles のマイクロファセットのアルベド表（bsdf_tables）
    bsdf_tab: Buf,
    /// bsdf_tab の後ろに唐紙の表（karakami::table）を足してある
    kara_tab: bool,
    /// そのさらに後ろに足した、雨の波紋の表（ame::table。段階 42）の雨（None = 足していない）
    nure_tab: Option<Option<crate::ame::Rain>>,
    /// 波長ごとの空の表（段階 35）と、その GPU のバッファ
    sky_spec: Option<(std::sync::Arc<crate::sky::SkySpec>, Buf)>,
    /// 月夜の空の表（段階 37）
    night: Option<(std::sync::Arc<crate::night::Night>, Buf)>,
    /// 一日を一度に描く（段階 92）の空の表。月夜の空の表と同じ場所（S.night）に置く
    day: Option<(std::sync::Arc<crate::day::Day>, Buf)>,
    /// シェーダーの Scene の順に並べたバッファ
    scene_bufs: Vec<Buf>,
    table: SceneTable,
    /// 物ごとに当たった回数を数える（段階 71。CLI の --hits）。数える物の名前（GObject の並び）と、数のバッファ
    hit_on: bool,
    hit_names: Vec<String>,
    hit_buf: Option<Buf>,
    /// 画素ごとのノイズの大きさを測る（CLI の --noise）。法線の累積の w に、輝度の二乗の和が入る
    noise_on: bool,
    /// きれいになった升目を飛ばす（段階 129）か。act はまだ描く升目の表（数、並べる列の数、升目の x | y << 16 …）と、その数。なければ全部描く
    adapt_on: bool,
    act: Option<(Buf, usize)>,
    /// 続けて GPU に渡すサンプルの数。2 倍の大きさで描くとき（段階 130）は、画素が 4 倍になるので減らす
    chunk: u32,
    last: Option<Snapshot>,
    /// 置かれている三角形の数
    triangles: usize,
    uniforms: Uniforms,
    /// 累積バッファ: 色, アルベド, 法線, (アルファ, ミスト), データパス（4 面）
    /// 色, アルベド, 法線, 補助, データパス, ライトグループ
    acc: [Buf; 6],
    /// 描く窓の大きさ
    width: usize,
    height: usize,
    /// 累積バッファに入っているサンプル数
    samples_done: u32,
    /// サンプルの番号 − 累積で何番目か（段階 86。1 枚の絵のサンプルを分けて描くとき。ふつうは 0）と、累積に入っている番号
    sample_start: u32,
    ranges: Vec<(u32, u32)>,
    /// 今のシーン（並べ直し用）
    frame: Option<Frame>,
    /// 止まっているインスタンスを合わせた形状（今のシーンで使えるとは限らない）
    merged: Option<Merged>,
    /// 合わせた形状を今のインスタンス AS に入れている
    merged_in_use: bool,
    /// 合わせた形状に入っていないインスタンスの数
    n_loose: usize,
    /// 裏で作っている合わせた形状
    job: Option<MergeJob>,
    /// 最後に作り始めた合わせた形状のメンバー（整列済み。同じものを何度も作らない）
    last_job: Option<Vec<Vec<u8>>>,
    /// 最後にシーンが変わった時刻
    changed_at: Instant,
    /// コースティクスの光子（段階 22。使わなければ None）
    photon: Option<PhotonState>,
    /// 灯のボケ（段階 113）: 場面の小さな灯、瞳の表、使わない設定、視点に合わせて作った（灯の表, 受け持ちの表）。
    /// lamp_dirty: 場面か視点が変わったので、描く前に作り直す
    lamps: Lamps,
    lens_front: Vec<[f32; 4]>,
    lamp_off: bool,
    lamp_bufs: Option<(Buf, Buf)>,
    lamp_dirty: bool,
    /// 光子を使わないときにつなぐ小さなバッファ
    ph_dummy: Buf,
    /// 向きの学習（段階 43）: 升目の鍵・積む表・選ぶ表（使うときに作る）
    guide: Option<[Buf; 3]>,
    /// 光子の表を空にするパイプライン
    ph_clear: Option<Pipeline>,
    /// 障子越しの光（段階 31）: セルの面積と、下見で選ぶ確率を直したか
    tl_areas: Vec<f64>,
    tl_probed: bool,
    /// 形を動かす変位のパイプライン（段階 25。使うときに作る）
    disp_pipe: Option<Pipeline>,
    /// 場所で変わるボリュームの上限の升目を作るカーネル（段階 81）
    vmaj_pipe: Option<Pipeline>,
    /// レンズのゴースト（段階 23。描かなければ None）
    ghost: Option<GhostState>,
    /// 細氷のきらめき（段階 76）: 光源ごとの位置・大きさ（半径 m。サンは見かけの半径 rad）・種類（カメラが動いたら表を作り直す）
    kira_lights: Vec<[f32; 10]>,
    /// ワールドの明るさの平均（ゴーストの光源を選ぶのに使う。視点が変わると選び直す）
    gh_env: f32,
    /// ハロ（段階 78）の表（halo::table）。使う場面になって初めて作る
    halo_buf: Option<Buf>,
    /// 水滴の霧（段階 99）の表（kiri::table）と、それを作った水滴の大きさ・ばらつき
    kiri_buf: Option<(Buf, [f32; 2])>,
    /// 青空の偏り（段階 123）の表と、作った設定
    skypol_buf: Option<(Buf, Vec<crate::twilight::pol::PolSky>)>,
}

/// レンズのゴースト（段階 23）
struct GhostState {
    /// 光線を出す光源 (ライトの番号, 選ぶ確率, 累積, 0)
    sources: Buf,
    /// フィルムに足した光（画素ごとに rgb と使わない 1 つ。サンプルの数で割る前）。描き始めるときに作る
    acc: Option<Buf>,
}

/// コースティクスの光子（段階 22）の用意
struct PhotonState {
    /// 1 サンプル（パス）ごとに飛ばす光子の数
    n: u32,
    /// 自動で決めた半径に掛ける倍率
    radius_scale: f32,
    /// 的（鏡・ガラスを囲む球）
    targets: Buf,
    n_targets: u32,
    /// 光子を出す光源（種類, 番号, 選ぶ確率, 累積）
    sources: Buf,
    n_sources: u32,
    /// シーンを囲む球
    bound: [f32; 4],
    /// 光子の表とハッシュの表（先頭は置いた数）。描き始めるときに作る
    map: Option<(Buf, Buf, u32)>,
    /// 最初の半径の 2 乗（0 = まだ決めていない）
    r0_2: f32,
    /// サンプルごとの r² / r0²（Knaus-Zwicker の縮め方。使う所まで伸ばす）
    shrink: Vec<f32>,
}

/// 画面の中央の 1 画素の見込む角（ラジアン）。平行投影では、画面の幅を 50° とみなす
fn pixel_angle(u: &Uniforms) -> f32 {
    let w = u.win[2].max(1) as f32;
    if u.cam_shift[2] != 0.0 {
        return 50f32.to_radians() / w;
    }
    let r = u.cam_right;
    2.0 * (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt() / w
}

/// 細氷のきらめき（段階 76）: 灯ごとに、光る結晶の数の上限の重み w（返す光の広がりの半径² の上限。灯の見かけの大きさは、
/// きらめく範囲でいちばん灯に近い所から見たもの）を出し、w に比べた数の欄を灯に配った 256 の表を作る。シェーダーは表から灯を
/// 選び（確率 欄の数 / 256）、本当の数の割合で間引く。灯が 256 より多いときは表を使わず、どの灯も上限の重みで一様に選ぶ。
/// 升目の大きさも、ここで光りうる結晶の数の上限（1 m³ に Λ 個）から、たどる数と升目の中の数の手間が釣り合う (1/2Λ)^(1/3) にする
fn kira_table(u: &mut Uniforms, lights: &[[f32; 10]]) {
    u.kira_tab = [[0; 4]; 64];
    u.halo_lt = [[0; 4]; 16];
    u.halo_g = [[u32::MAX; 4]; 2];
    u.halo2 = [0.0; 4];
    if u.kouchu3[0] <= 0.0 {
        return;
    }
    let cam = [u.cam_pos[0], u.cam_pos[1], u.cam_pos[2]];
    let (range, ad2, cap2) = (u.kouchu3[2], u.kouchu4[2], u.kouchu3[1]);
    let w: Vec<f32> = lights
        .iter()
        .map(|l| match l[4] as i32 {
            1 => (ad2 + l[3] * l[3]).min(cap2),
            0 | 2 | 3 => {
                let d = ((l[0] - cam[0]).powi(2) + (l[1] - cam[1]).powi(2) + (l[2] - cam[2]).powi(2)).sqrt();
                let dmin = (d - range - 0.1).max(1e-4);
                (ad2 + (l[3] / dmin).powi(2)).min(cap2)
            }
            _ => 0.0,
        })
        .collect();
    let ne = w.iter().filter(|&&x| x > 0.0).count();
    let b = if ne == 0 || ne > 256 || lights.len() > 65535 {
        lights.len().max(1) as f32 * cap2
    } else {
        let sum: f32 = w.iter().sum();
        let mut slots: Vec<u32> = w.iter().map(|&x| if x > 0.0 { ((x / sum * 256.0).floor() as u32).max(1) } else { 0 }).collect();
        let mut tot: u32 = slots.iter().sum();
        // 欄の数を 256 にそろえる（減らすのは欄の多すぎる灯から、増やすのは足りない灯から）
        while tot > 256 {
            let i = (0..w.len()).filter(|&i| slots[i] > 1).max_by(|&a, &b| (slots[a] as f32 / w[a]).total_cmp(&(slots[b] as f32 / w[b]))).unwrap();
            slots[i] -= 1;
            tot -= 1;
        }
        while tot < 256 {
            let i = (0..w.len()).filter(|&i| w[i] > 0.0).max_by(|&a, &b| (w[a] / slots[a] as f32).total_cmp(&(w[b] / slots[b] as f32))).unwrap();
            slots[i] += 1;
            tot += 1;
        }
        let mut k = 0usize;
        for (i, &n) in slots.iter().enumerate() {
            for _ in 0..n {
                u.kira_tab[k / 4][k % 4] = i as u32 | (n << 16);
                k += 1;
            }
        }
        (0..w.len()).filter(|&i| w[i] > 0.0).map(|i| w[i] * 256.0 / slots[i] as f32).fold(0.0, f32::max)
    };
    u.kouchu4[3] = b;
    // 灯のハロ（段階 80）: 光の点で描く灯を選ぶ。結晶 1 つの光の点の明るさは、灯の放射強度 I、結晶から灯までの距離 x、
    // 灯の半径 r で I / (x²·(回折の広がり²) + r²) に比べたもので、きらめく距離の中でいちばん灯に近い所の値を目安にする。
    // いちばん明るい灯の HALO_GLINT_F 倍より暗い灯は、光の点がほとんど見えないので、点で描かずに平均（なめらかなハロ）で数える
    let mut hb = 0.0f32;
    let mut ng = 0usize;
    if u.halo[2] > 0.0 {
        let g: Vec<f32> = lights
            .iter()
            .zip(&w)
            .map(|(l, &wl)| {
                if wl <= 0.0 {
                    return 0.0;
                }
                let d = ((l[0] - cam[0]).powi(2) + (l[1] - cam[1]).powi(2) + (l[2] - cam[2]).powi(2)).sqrt();
                let x = (d - range).max(0.0);
                // スポットの円錐が、きらめく所（カメラのまわりの半径 range の球）に届かない灯は、光の点を出さない
                if l[9] > -1.0 && d > range {
                    let to_cam = [(cam[0] - l[0]) / d, (cam[1] - l[1]) / d, (cam[2] - l[2]) / d];
                    let ang = (to_cam[0] * l[6] + to_cam[1] * l[7] + to_cam[2] * l[8]).clamp(-1.0, 1.0).acos();
                    if ang - (range / d).min(1.0).asin() > l[9].clamp(-1.0, 1.0).acos() {
                        return 0.0;
                    }
                }
                let r = if l[4] as i32 == 1 { 0.0 } else { l[3] };
                l[5] / (x * x * ad2 + r * r).max(1e-12)
            })
            .collect();
        let gmax = g.iter().cloned().fold(0.0, f32::max);
        // 光の点の出る数の目安は、灯ごとの上限 w（返す光の広がり²）。数の少ない灯の光の点は、まれにしか出ないので平均で数える
        let wmax = (0..g.len()).filter(|&i| g[i] > 0.0).map(|i| w[i]).fold(0.0, f32::max);
        let mut gi: Vec<usize> =
            (0..g.len()).filter(|&i| gmax > 0.0 && g[i] >= HALO_GLINT_F * gmax && w[i] >= HALO_GLINT_N * wmax).collect();
        gi.sort_by(|&a, &b| g[b].total_cmp(&g[a]));
        gi.truncate(8);
        ng = gi.len();
        if ng > 0 {
            for (k, &i) in gi.iter().enumerate() {
                u.halo_g[k / 4][k % 4] = i as u32;
            }
            // 64 の欄を、灯ごとの上限 w に比べて配る
            let sum: f32 = gi.iter().map(|&i| w[i]).sum();
            let mut slots: Vec<u32> = gi.iter().map(|&i| ((w[i] / sum * 64.0).floor() as u32).max(1)).collect();
            let mut tot: u32 = slots.iter().sum();
            while tot > 64 {
                let k = (0..ng).filter(|&k| slots[k] > 1).max_by(|&a, &b| (slots[a] as f32 / w[gi[a]]).total_cmp(&(slots[b] as f32 / w[gi[b]]))).unwrap();
                slots[k] -= 1;
                tot -= 1;
            }
            while tot < 64 {
                let k = (0..ng).max_by(|&a, &b| (w[gi[a]] / slots[a] as f32).total_cmp(&(w[gi[b]] / slots[b] as f32))).unwrap();
                slots[k] += 1;
                tot += 1;
            }
            let mut j = 0usize;
            for (k, &n) in slots.iter().enumerate() {
                for _ in 0..n {
                    u.halo_lt[j / 4][j % 4] = gi[k] as u32 | (n << 16);
                    j += 1;
                }
            }
            hb = (0..ng).map(|k| w[gi[k]] * 64.0 / slots[k] as f32).fold(0.0, f32::max);
        }
    }
    u.halo2 = [hb, ng as f32, 0.0, 0.0];
    // ハロのきらめき（段階 78）の分も足す
    // （光の点がないときは段階 79 までと同じ式。升目の大きさをビットまで同じにするため）
    let lam = if hb > 0.0 { u.kouchu4[0] * (b * (1.0 / (8.0 * 0.1)) + hb * u.halo[2]) } else { u.kouchu4[0] * b * (1.0 / (8.0 * 0.1)) };
    u.kouchu3[3] = (0.5 / lam.max(1e-6)).cbrt().clamp(0.03, 2.0);
}

/// 霧のむら（段階 100）: 3 つの細かさのノイズの、座標のずれと倍率。むらは風で流れる。流れの乱れで、大きさの違う渦は少し違う速さと向きに
/// 動くとみなし（風の速さの 2 割ほど）、形も少しずつ変わるようにする。縦の大きさは横の 0.4 倍（霧は平たく層になる）
fn mura_uniforms(k: &crate::scene::Kuuki) -> ([f32; 4], [[f32; 4]; 3]) {
    let (l, lz) = (k.mura_size as f64, k.mura_size as f64 * 0.4);
    let (s, c) = (k.wind_dir as f64).sin_cos();
    let d = k.wind as f64 * k.time as f64;
    // 細かさごとの: 倍率, 乱れ（風に沿う・風を横切る・上）, 模様をずらす値
    let oct = [(1.0, [0.0, 0.0, 0.0], [11.3, 7.9, 3.1]), (2.07, [0.12, 0.2, 0.05], [41.7, 23.3, 17.9]), (4.31, [-0.1, -0.16, 0.08], [83.1, 61.7, 37.3])];
    let o = oct.map(|(f, e, o)| {
        let (a, b) = (d * (1.0 + e[0]), d * e[1]);
        let v = [a * c - b * s, a * s + b * c, d * e[2]];
        [(o[0] - v[0] / l * f) as f32, (o[1] - v[1] / l * f) as f32, (o[2] - v[2] / lz * f) as f32, f as f32]
    });
    ([k.mura, (1.0 / l) as f32, (1.0 / lz) as f32, 0.0], o)
}

/// 空気の澄み具合（段階 77）: 気温・湿度・乾いた空気の見通しから、550 nm での係数を決める（波長による変わり方はシェーダーの kuuki_sig）。
/// - 分子（レイリー散乱）: 海面・15 ℃ で 520 nm に 13.2×10⁻⁶ /m（見通し 296 km）。波長の −4.08 乗。密度は気温（K）に反比例
/// - 粒（エアロゾル）: 湿度 40% 以下の乾いた空気の見通し V から、消散係数 3.912 / V（コシュミーダーの式。目のコントラストの閾 2%）の
///   分子でない分が粒。その 9 割が散乱、1 割が吸収（すす）とする。湿度が上がると、水を吸って粒がふくらみ、散乱が
///   f(RH) = ((1 − RH) / 0.6)^(−0.6) 倍になる（湿度による散乱の増え方のべき乗の式。γ = 0.6 は中くらいに水を吸う粒。湿度は 97% で止める）。
///   吸収はふくらんでも変わらないとする（散乱の割合が湿度で上がる）。ふくらんだ粒ほど前へ散らすので、位相関数の g を 0.6 から少し上げる。
///   オングストローム指数は 1.3 で一定
fn kuuki_uniforms(k: crate::scene::Kuuki) -> ([f32; 4], [f32; 4]) {
    let br = 13.2e-6 * (520.0f32 / 550.0).powf(4.08) * (288.15 / (k.temp + 273.15)).clamp(0.5, 2.0);
    let dry = (3.912 / k.vis_dry - br).max(0.0);
    let rh = k.humidity.clamp(0.0, 0.97);
    let f = if rh > 0.4 { ((1.0 - rh) / 0.6).powf(-0.6) } else { 1.0 };
    let g = 0.6 + 0.1 * (1.0 - 1.0 / f);
    ([br, 0.9 * dry * f, 0.1 * dry, k.top], [g, 1.3, k.radius, 0.0])
}

/// 星のぼかし（段階 37）: 画素の半分の σ のガウス（目の点像 0.5 分角より細くはしない）
fn star_sigma(u: &mut Uniforms) {
    u.night[3][3] = (0.5 * pixel_angle(u)).clamp(1.5e-4, crate::night::STAR_SIGMA_MAX);
}

/// カメラを GPU の値（位置・右・上・前・シフト・焦点）にする
fn camera_uniforms(u: &mut Uniforms, cam: &Camera, width: u32, height: u32) {
    let right = normalize([cam.world[0][0], cam.world[0][1], cam.world[0][2]]);
    let up = normalize([cam.world[1][0], cam.world[1][1], cam.world[1][2]]);
    let fwd = normalize(mul([cam.world[2][0], cam.world[2][1], cam.world[2][2]], -1.0));
    let pos = [cam.world[3][0], cam.world[3][1], cam.world[3][2]];
    // センサーフィット
    let (half_w, half_h, half_max) = cam.half_extent(width, height);
    // シフトは長い辺に対する割合
    let shift = [cam.shift[0] * 2.0 * half_max / half_w, cam.shift[1] * 2.0 * half_max / half_h];
    u.cam_pos = [pos[0], pos[1], pos[2], 0.0];
    u.cam_right = [right[0] * half_w, right[1] * half_w, right[2] * half_w, 0.0];
    u.cam_up = [up[0] * half_h, up[1] * half_h, up[2] * half_h, 0.0];
    u.cam_fwd = [fwd[0], fwd[1], fwd[2], if cam.ortho { 0.0 } else { cam.clip_start }];
    u.cam_shift = [shift[0], shift[1], if cam.ortho { 1.0 } else { 0.0 }, cam.aperture_radius];
    u.cam_focus = [cam.focus_distance, 0.0, 0.0, 0.0];
    // アオリとピント送り（段階 109）
    if let Some(fx) = cam.focus_fx() {
        let d = cam.focus_distance;
        u.cam_focus = [d, fx.pull.map_or(1.0 / d, |p| 1.0 / p), fx.tilt[0] / d, fx.tilt[1] / d];
        u.cam_up[3] = 1.0;
        u.cam_right[3] = if fx.pull.is_some() { 1.0 + cam.focus_hold.clamp(0.0, 1.0) } else { 0.0 };
    }
    u.lens[0] = if cam.blades >= 3 { cam.blades as f32 } else { 0.0 };
    u.lens[1] = cam.blade_rotation;
    u.lens[2] = 1.0 / cam.aperture_ratio.max(1e-3);
    // レンズの設計データ（段階 21）。表は Scene::prepare_lens が同じ解像度で作ったもの
    u.lens_info = [0.0; 4];
    if let Some(g) = cam.lens_gpu.as_deref().filter(|_| !cam.ortho) {
        u.lens_film = g.film;
        u.lens_info = g.info;
        u.lens_info2 = g.info2;
        u.lens_pose = g.pose;
        u.lens_cell = g.cell;
        if g.round {
            (u.lens[0], u.lens[1], u.lens[2]) = (0.0, 0.0, 1.0);
        }
        u.lens_surf = [[0.0; 4]; crate::lens::LENS_MAX];
        u.lens_iv = [[0.0; 4]; crate::lens::LENS_MAX / 4];
        for (i, (s, iv)) in g.surf.iter().zip(&g.disp).enumerate() {
            u.lens_surf[i] = *s;
            // 2 つの係数を半精度で 1 つの float に詰める
            u.lens_iv[i / 4][i % 4] = pack_half2(iv[0] * 16.0, iv[1] * 1024.0);
        }
        u.lens_asph = [[[0.0; 4]; 3]; crate::lens::LENS_MAX];
        let onion = cam.lens.as_ref().map_or(1.0, |l| l.onion.max(0.0) as f64);
        for (i, a) in g.asph.iter().enumerate() {
            let Some(a) = a else {
                // 非球面でない面: 中央の遮りの半径と、後ろの媒質の濃さ（段階 117）
                u.lens_asph[i][0] = [g.extra[i][0], g.extra[i][1], 0.0, 0.0];
                continue;
            };
            let v = a.a;
            let kr = if a.turn[0] > 0.0 { 2.0 * std::f64::consts::PI / a.turn[0] } else { 0.0 };
            // 深さ（山から谷まで）の半分 × 2π / 間隔 = 傾きの振幅
            u.lens_asph[i] = [[a.k, v[0], v[1], v[2]], [v[3], v[4], v[5], v[6]], [0.5 * a.turn[1] * kr * onion, kr, a.cyl as u32 as f64, 1.0]].map(|r| r.map(|x| x as f32));
        }
        for (i, b) in g.pupil.iter().enumerate() {
            u.lens_pupil[i] = *b;
        }
    }
    // ゴースト（段階 23）: 最初の面の前に、面を覆う円盤を置いてそこから光線を入れる
    u.gh = [0.0; 4];
    u.gh_i = [0; 4];
    u.gh2 = [0.0, cam.frame[0], cam.frame[1], cam.frame[2]];
    if let (Some(g), Some(l)) = (cam.lens_gpu.as_deref().filter(|_| !cam.ortho), cam.lens.as_ref())
        && l.ghost.rays > 0
    {
        let [z0, r, ap, _] = g.surf[0];
        let sag = if r != 0.0 { r - r.signum() * (r * r - ap * ap).max(0.0).sqrt() } else { 0.0 };
        let z_e = (z0 + sag.min(0.0)) - 1e-3 * ap;
        let dz = (z0 + sag.max(0.0)) - z_e;
        u.gh = [l.ghost.gain.max(0.0), l.ghost.coating as f32, z_e, ap + 2.0 * dz];
        u.gh_i[2] = l.ghost.rays;
        u.gh2[0] = l.ghost.sensor.clamp(0.0, 1.0);
    }
    u.dims[0] = width;
    u.dims[1] = height;
    u.win = [0, 0, width, height];
}

/// 累積バッファを作る。データパスの面とライトグループの面は使うときだけ画素数ぶん取る
fn new_acc(device: &ProtocolObject<dyn MTLDevice>, npx: usize, data: bool, groups: u32) -> Result<[Buf; 6]> {
    let zeros = vec![[0f32; 4]; npx.max(1)];
    let data_buf = if data { new_buffer(device, &vec![[0f32; 4]; 4 * npx.max(1)])? } else { new_buffer(device, &[[0f32; 4]])? };
    let lg_buf = new_buffer(device, &vec![[0f32; 4]; (groups as usize * npx).max(1)])?;
    Ok([new_buffer(device, &zeros)?, new_buffer(device, &zeros)?, new_buffer(device, &zeros)?, new_buffer(device, &zeros)?, data_buf, lg_buf])
}

fn f32_to_f16(v: f32) -> u16 {
    let x = v.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    if v.is_nan() {
        return 0x7e00;
    }
    let a = v.abs();
    if a >= 65504.0 {
        return sign | 0x7bff;
    }
    if a < 6.1e-5 {
        // 非正規化数
        let m = (a / 5.960_464_5e-8).round() as u16;
        return sign | m;
    }
    let e = ((x >> 23) & 0xff) as i32 - 127 + 15;
    let m = x & 0x7f_ffff;
    let mut h = ((e as u32) << 10) | (m >> 13);
    // 丸め
    if m & 0x1000 != 0 {
        h += 1;
    }
    sign | (h as u16)
}

fn srgb_to_lin(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

impl Renderer {
    pub fn device_name(&self) -> String {
        self.device.name().to_string()
    }

    pub fn new(sc: &Scene) -> Result<Self> {
        Self::new_with(sc, true)
    }

    /// wait_spec: 使わない機能を消したパイプラインができるのを待つ（最終レンダリング）。
    /// false（ビューポート）なら、機能が変わったときは、できるまで機能を多く含む版で描く
    pub fn new_with(sc: &Scene, wait_spec: bool) -> Result<Self> {
        Self::new_opts(sc, wait_spec, false, false)
    }

    /// hits: 物ごとに当たった回数を数える（段階 71。CLI の --hits。hit_stats で読む）
    /// noise: 画素ごとのノイズの大きさを測る（CLI の --noise。noise で読む）
    pub fn new_opts(sc: &Scene, wait_spec: bool, hits: bool, noise: bool) -> Result<Self> {
        let device = MTLCreateSystemDefaultDevice().context("Metal デバイスがありません")?;
        if !device.supportsRaytracing() {
            bail!("この GPU は Metal のレイトレーシングに対応していません");
        }
        let queue = device.newCommandQueue().context("コマンドキューを作れません")?;

        // --- シェーダー ---
        let opts = MTLCompileOptions::new();
        opts.setLanguageVersion(MTLLanguageVersion::Version3_1);
        // Relaxed（段階 52）: 式の並べ替えを許す。無限大と NaN の扱いは Safe と同じ。どの場面も 2〜3 割速い
        opts.setMathMode(match std::env::var("BLENDRT_FASTMATH").as_deref() {
            Ok("0") => MTLMathMode::Safe,
            Ok(_) => MTLMathMode::Fast,
            Err(_) => MTLMathMode::Relaxed,
        });
        // 露光の間に動くもの（段階 122）があるときだけ、時刻を通すカーネルにする
        // BLENDRT_MB=1: 動かない場面も、動く場面のカーネルで描く（確かめる用）
        let mb = sc.has_motion() || std::env::var("BLENDRT_MB").is_ok_and(|v| v == "1");
        if mb && !device.supportsPrimitiveMotionBlur() {
            bail!("この GPU はモーションブラーに対応していません");
        }
        let src = SHADER.replace("// @NODES@", NODES).replace("// @SPECTRAL@", SPECTRAL);
        let src = if mb { format!("#define MB 1\n{src}") } else { src };
        let lib = device
            .newLibraryWithSource_options_error(&NSString::from_str(&src), Some(&opts))
            .map_err(|e| anyhow!("シェーダーのコンパイルに失敗:\n{}", e.localizedDescription()))?;
        // --- ピクセルフィルタ表（Blackman-Harris） ---
        let filter_data = filter_wl_table(&[0.0; 7], 0);
        let filter = new_buffer(&device, &filter_data)?;
        let bsdf_tab = new_buffer(&device, &crate::bsdf_tables::all())?;
        let ph_dummy = new_buffer(&device, &[0u32; 16])?;

        let st = &sc.settings;
        let acc = new_acc(&device, (st.width * st.height) as usize, false, 0)?;
        let mut r = Renderer {
            device,
            queue,
            library: lib,
            mb,
            pipelines: [const { None }; 14],
            spec: Vec::new(),
            spec_jobs: Vec::new(),
            spec_failed: Vec::new(),
            wait_spec,
            cur_pipe: None,
            mode: 0,
            accel: None,
            meshes: Vec::new(),
            tex: None,
            filter,
            filter_data,
            film: Default::default(),
            bsdf_tab,
            kara_tab: false,
            nure_tab: None,
            sky_spec: None,
            night: None,
            day: None,
            scene_bufs: Vec::new(),
            table: SceneTable::default(),
            hit_on: false,
            hit_names: Vec::new(),
            hit_buf: None,
            noise_on: false,
            adapt_on: false,
            act: None,
            chunk: if st.double { 2 } else { u32::MAX },
            last: None,
            triangles: 0,
            uniforms: Uniforms::default(),
            acc,
            width: st.width as usize,
            height: st.height as usize,
            samples_done: 0,
            sample_start: 0,
            ranges: Vec::new(),
            frame: None,
            merged: None,
            merged_in_use: false,
            n_loose: 0,
            job: None,
            last_job: None,
            changed_at: Instant::now(),
            photon: None,
            lamps: Lamps::default(),
            lens_front: Vec::new(),
            lamp_off: true,
            lamp_bufs: None,
            lamp_dirty: true,
            ph_dummy,
            guide: None,
            ghost: None,
            ph_clear: None,
            tl_areas: Vec::new(),
            tl_probed: true,
            disp_pipe: None,
            vmaj_pipe: None,
            kira_lights: Vec::new(),
            halo_buf: None,
            kiri_buf: None,
            skypol_buf: None,
            gh_env: 0.0,
        };
        camera_uniforms(&mut r.uniforms, &sc.camera, st.width, st.height);
        r.set_lens_front(&sc.camera);
        r.hit_on = hits;
        r.noise_on = noise;
        r.set_scene(sc)?;
        Ok(r)
    }

    /// カーネルのパイプライン（0 = BLAS を直接たどる版, 1 = インスタンス AS 版, 2 = 合わせた形状の BLAS を直接たどる版）
    fn pipeline(&mut self, mode: usize) -> Result<Pipeline> {
        if let Some(p) = &self.pipelines[mode] {
            return Ok(p.clone());
        }
        let p = make_pipeline(&self.device, &self.library, mode, None)?;
        self.pipelines[mode] = Some(p.clone());
        Ok(p)
    }

    /// 今のシーンが使う機能（FC_*）
    fn features(&self) -> u64 {
        let u = &self.uniforms;
        let mut f = self.frame.as_ref().map_or(FC_ALL, |f| f.mat_feats);
        if u.lt[0] > 0 {
            f |= FC_LT;
        }
        if u.lt[1] >> 8 > 1 {
            f |= FC_RIS;
        }
        if u.lt[3] & 8 != 0 {
            f |= FC_LINKS;
        }
        if u.pass[2] > 0 {
            f |= FC_LG;
        }
        if u.vol[1] != 0 || u.vol_wa[3] > 0.0 {
            f |= FC_VOL;
        }
        if u.fog[0] > 0.0 {
            f |= FC_FOG;
        }
        if u.misc[3] & 1 != 0 {
            f |= FC_ALPHA;
        }
        if u.misc[2] > 0 {
            f |= FC_EMIT;
        }
        if u.fog[3] > 0.0 {
            f |= FC_DISP;
        }
        if u.pass[0] & 3 != 0 {
            f |= FC_FILM;
        }
        if u.skyi[0] != 0 {
            f |= FC_SKY;
        }
        if u.lens_info[0] > 0.0 {
            f |= FC_LENS;
        }
        if u.ph_i[0] > 0 {
            f |= FC_PHOTON;
        }
        if u.tl[0] > 0 {
            f |= FC_TL;
        }
        if u.tl[1] != 0 {
            f |= FC_SPEC;
        }
        if u.tl[2] & 1 != 0 {
            f |= FC_FLAME;
        }
        if u.tl[2] & 4 != 0 {
            f |= FC_FLICK;
        }
        if u.tl[2] & 8 != 0 {
            f |= FC_KEMURI;
        }
        if u.tl[2] & 2 != 0 {
            f |= FC_PLANCK;
        }
        if u.skyi[3] != 0 {
            f |= FC_NIGHT;
            if u.night[7][2] != 0.0 {
                f |= FC_DUSK;
            }
        }
        if u.eye[0] > 0.0 {
            f |= FC_ROD;
        }
        if u.lb[0] > 0 {
            f |= FC_LB;
        }
        if u.pol[0] > 0.0 {
            f |= FC_POL;
        }
        if u.misc[3] & 16 != 0 {
            f |= FC_NOISE;
        }
        if u.gd[0] > 0.0 {
            f |= FC_GUIDE;
        }
        if u.kouchu[0] > 0.0 || u.kouchu3[0] > 0.0 {
            f |= FC_KOUCHU;
        }
        if u.kuuki[0] > 0.0 {
            // 何度も散る光（段階 98）は、分子の散乱の向きをレイリーの位相関数で選ぶ
            f |= FC_KUUKI | FC_PHASE;
            if u.kiri[0] > 0.0 {
                f |= FC_KIRI;
                if u.mura[0] > 0.0 {
                    f |= FC_MURA;
                }
            }
        }
        if u.vol_wp[3] != 0.0 {
            f |= FC_PHASE;
        }
        if u.day[0] != 0 {
            f |= FC_DAY;
        }
        if self.adapt_on {
            f |= FC_ADAPT;
        }
        f
    }

    /// 裏で作っていたパイプラインができていれば取り込む
    fn poll_spec(&mut self) {
        let mut i = 0;
        while i < self.spec_jobs.len() {
            if !self.spec_jobs[i].handle.is_finished() {
                i += 1;
                continue;
            }
            let job = self.spec_jobs.swap_remove(i);
            self.finish_spec(job);
        }
    }

    fn finish_spec(&mut self, job: SpecJob) {
        match job.handle.join() {
            Ok(Ok(SendBox(p))) => self.spec.push((job.mode, job.feats, p)),
            Ok(Err(e)) => {
                eprintln!("パイプラインを作れません（汎用の版で描きます）: {e}");
                self.spec_failed.push((job.mode, job.feats));
            }
            Err(_) => {
                eprintln!("パイプラインを作るスレッドが落ちました");
                self.spec_failed.push((job.mode, job.feats));
            }
        }
    }

    /// 使わない機能を消したパイプラインを裏で作り始める（もうあるか作っている途中なら何もしない）
    fn start_spec(&mut self, mode: usize, feats: u64) {
        if self.spec.iter().any(|(m, f, _)| *m == mode && *f == feats)
            || self.spec_jobs.iter().any(|j| j.mode == mode && j.feats == feats)
            || self.spec_failed.contains(&(mode, feats))
            || std::env::var_os("BLENDRT_GENERIC").is_some()
        {
            return;
        }
        let ctx = SendBox((self.device.clone(), self.library.clone()));
        let handle = std::thread::spawn(move || {
            let ctx = ctx;
            let (device, library) = &ctx.0;
            make_pipeline(device, library, mode, Some(feats)).map(SendBox)
        });
        self.spec_jobs.push(SpecJob { mode, feats, handle });
    }

    /// 今のシーンを描くパイプライン。使わない機能を消した版のうち、シーンの機能を含む一番小さいものを使う。
    /// ちょうどの版がまだなければ裏で作り始め、できるまでは含む版（すべての機能を入れた版 FC_ALL を含む）で描く。
    /// 含む版が 1 つも無いとき（最初）と wait_spec のときは、ちょうどの版ができるのを待つ（すべての機能を入れた版を
    /// 作るより速い）。どの版で描いても同じ絵になるので、切り替えても累積は続ける
    fn current_pipeline(&mut self) -> Result<Pipeline> {
        let mode = self.mode;
        if std::env::var_os("BLENDRT_GENERIC").is_some() {
            return self.pipeline(mode);
        }
        self.poll_spec();
        let want = self.features();
        let find = |s: &Self| {
            s.spec
                .iter()
                .filter(|(m, f, _)| *m == mode && want & !f == 0)
                .min_by_key(|(_, f, _)| f.count_ones())
                .map(|(_, f, p)| (*f, p.clone()))
        };
        let mut best = find(self);
        if best.as_ref().is_none_or(|(f, _)| *f != want) {
            self.start_spec(mode, want);
            let waiting = self.spec_jobs.iter().position(|j| j.mode == mode && j.feats == want);
            if let Some(i) = waiting.filter(|_| self.wait_spec || best.is_none()) {
                let job = self.spec_jobs.swap_remove(i);
                self.finish_spec(job);
                best = find(self);
            }
        }
        let (f, p) = match best {
            Some((f, p)) => {
                // ビューポート: 後で機能が増えたときに待たずに描けるよう、すべての機能を入れた版を裏で作っておく
                if f == want && !self.wait_spec {
                    self.start_spec(mode, FC_ALL);
                }
                (f, p)
            }
            // 作れなかったときは汎用の版
            None => (u64::MAX, self.pipeline(mode)?),
        };
        if self.cur_pipe != Some((mode, f)) {
            self.cur_pipe = Some((mode, f));
            if std::env::var_os("BLENDRT_VERBOSE").is_some() {
                eprintln!("描くパイプライン: 版 {mode}・機能 {f:#06x}（シーンの機能 {want:#06x}）");
            }
        }
        Ok(p)
    }

    /// 描き始める前にパイプラインを用意する（CLI の準備の時間に入れる）
    pub fn prepare(&mut self) -> Result<()> {
        self.current_pipeline().map(|_| ())
    }

    /// 物ごとに当たった回数を数えるか（段階 71。CLI の --hits）。シーンを渡す前に決める。数えると描くのは遅くなる
    pub fn set_hit_stats(&mut self, on: bool) {
        self.hit_on = on;
    }

    /// 物ごとに当たった回数: (名前, [カメラの光線が当たった, 跳ね返った後の光線が当たった, 影の光線を遮った, 実行したノードの命令の数])。
    /// 描き終えてから読む。数えていなければ空
    pub fn hit_stats(&self) -> Vec<(String, [u64; 4])> {
        let Some(b) = &self.hit_buf else { return Vec::new() };
        let n = self.hit_names.len().min(b.length() / 32);
        let w = unsafe { std::slice::from_raw_parts(b.contents().as_ptr() as *const u32, n * 8) };
        (0..n).map(|i| (self.hit_names[i].clone(), std::array::from_fn(|k| w[i * 8 + 2 * k] as u64 | (w[i * 8 + 2 * k + 1] as u64) << 32))).collect()
    }

    /// いま GPU に確保しているメモリ（バイト。加速構造・形状・テクスチャ・画像のバッファなど）
    pub fn gpu_bytes(&self) -> usize {
        self.device.currentAllocatedSize()
    }

    /// 置かれている三角形の数
    pub fn triangle_count(&self) -> usize {
        self.triangles
    }

    /// シーン（形状・インスタンス・マテリアル・ライト・設定）を入れ替える。視点と画像の大きさはそのまま。
    /// 同じ識別子の形状は GPU に載せたまま使い回し、インスタンスの行列が変わっただけなら
    /// インスタンス AS と発光三角形の表だけを作り直す。
    /// 何も変わっていなければ累積を続けて false を返す
    pub fn set_scene(&mut self, sc: &Scene) -> Result<bool> {
        let device_rc = self.device.clone();
        let device = &*device_rc;

        // --- 形を動かす変位（段階 25）: マテリアルの変位のプログラムの表と、そのパイプライン ---
        let dtab = DispTable::new(sc);
        let kama = crate::kama::used(sc);
        let disp_pipe = if dtab.any() {
            if self.disp_pipe.is_none() {
                self.disp_pipe = Some(make_pipeline(device, &self.library, 9, None)?);
            }
            self.disp_pipe.clone()
        } else {
            None
        };

        // --- テクスチャ（マテリアルが変わったときだけ載せ直す。変位でも読むので形状より先に） ---
        let new_tex = if sc.keep_textures { None } else { Some(upload_textures(device, sc)?) };
        let tex = match (&new_tex, &self.tex) {
            (Some(t), _) | (None, Some(t)) => t,
            (None, None) => bail!("テクスチャがまだ GPU にありません"),
        };

        // --- 波長ごとの空（段階 35）: スペクトルで描く Single / Multiple Scattering の空だけ ---
        let spec = if sc.settings.light_fx.spectral && sc.world.day.is_none() { sc.world.sky.as_ref().and_then(|s| s.spectral()) } else { None };
        if spec.as_ref().map(std::sync::Arc::as_ptr) != self.sky_spec.as_ref().map(|s| std::sync::Arc::as_ptr(&s.0)) {
            self.sky_spec = match spec {
                Some(s) => {
                    let b = new_buffer(device, &s.lut)?;
                    Some((s, b))
                }
                None => None,
            };
        }

        // 唐紙（段階 38）: 使うマテリアルが初めて出てきたら、BSDF の表の後ろに唐紙の表を足す
        // 濡れ（段階 42）: 使うマテリアルがあれば、さらに後ろに雨の波紋の表を足す（雨が変わったら作り直す）
        let nure = sc.materials.iter().any(|m| m.nure.is_some());
        let rain = if nure { sc.world.rain } else { None };
        // 螺鈿の表（段階 45）と釉薬の表（段階 47）も、唐紙の表と一緒に足す
        if (!self.kara_tab && (nure || sc.materials.iter().any(|m| m.raden.is_some() || m.yu.is_some() || m.ori.is_some() || m.leaves.iter().any(|l| l.m.raden.is_some() || l.m.yu.is_some() || l.m.ori.is_some())) || sc.materials.iter().any(|m| m.karakami.is_some()))) || (nure && self.nure_tab != Some(rain)) {
            let mut t = [crate::bsdf_tables::all(), crate::karakami::table(), crate::raden::table(), crate::yu::table()].concat();
            if nure {
                t.extend(crate::ame::table(rain));
                self.nure_tab = Some(rain);
            }
            self.bsdf_tab = new_buffer(device, &t)?;
            self.kara_tab = true;
        }

        let night = sc.world.sky.as_ref().and_then(|s| s.night.clone());
        if night.as_ref().map(std::sync::Arc::as_ptr) != self.night.as_ref().map(|s| std::sync::Arc::as_ptr(&s.0)) {
            self.night = match night {
                Some(n) => {
                    let b = new_buffer(device, &n.table)?;
                    Some((n, b))
                }
                None => None,
            };
        }

        if sc.world.day.as_ref().map(std::sync::Arc::as_ptr) != self.day.as_ref().map(|s| std::sync::Arc::as_ptr(&s.0)) {
            self.day = match sc.world.day.clone() {
                Some(d) => {
                    let b = new_buffer(device, &d.table)?;
                    Some((d, b))
                }
                None => None,
            };
        }

        // --- 形状（新しいものだけ GPU に載せて BLAS を作る） ---
        enum Src {
            Old(usize),
            New(usize),
        }
        let dk = DispKit {
            device,
            queue: &self.queue,
            tex,
            uniforms: &self.uniforms,
            filter: &self.filter,
            bsdf_tab: &self.bsdf_tab,
            dummy: &self.ph_dummy,
            tab: &dtab,
            keep_base: !self.wait_spec,
            mb: self.mb,
        };
        let mut srcs = Vec::with_capacity(sc.meshes.len());
        let mut uploads: Vec<NewMesh> = Vec::new();
        for (mi, m) in sc.meshes.iter().enumerate() {
            let inst = sc.instances.iter().position(|i| i.mesh == mi);
            let dsig = match (&disp_pipe, inst) {
                (Some(_), Some(ii)) => dtab.signature(sc, ii),
                _ => 0,
            };
            // 窯（段階 50）も形を動かすので、指紋に混ぜる
            let sig = match inst {
                Some(ii) if kama => dsig ^ crate::kama::signature(sc, ii),
                _ => dsig,
            };
            match &m.geo {
                Some(g) if g.tri_count() > 0 => {
                    uploads.push(dk.upload(disp_pipe.as_ref().filter(|_| dsig != 0), sc, inst, g, m.key, sig)?);
                    srcs.push(Some(Src::New(uploads.len() - 1)));
                }
                Some(_) => srcs.push(None),
                None => {
                    let j = self
                        .meshes
                        .iter()
                        .position(|g| g.key == m.key)
                        .with_context(|| format!("形状 {} が GPU にありません", m.key))?;
                    // ビューポート: 変位のマテリアルや置き方が変わったら、持っておいた動かす前の形状から動かし直す
                    match &self.meshes[j].base {
                        Some(base) if self.meshes[j].disp_sig != sig => {
                            let base = base.clone();
                            uploads.push(dk.upload(disp_pipe.as_ref().filter(|_| dsig != 0), sc, inst, &base, m.key, sig)?);
                            srcs.push(Some(Src::New(uploads.len() - 1)));
                        }
                        _ => srcs.push(Some(Src::Old(j))),
                    }
                }
            }
        }
        let uploaded = !uploads.is_empty();
        let blas = {
            let items: Vec<BlasItem> = uploads.iter().map(|u| (&u.buf, u.ntri, u.mot.as_ref().map(|b| (b, u.table.nkey as usize)))).collect();
            build_blas(device, &self.queue, &items)?
        };
        let mut fresh: Vec<Option<GpuMesh>> = uploads
            .into_iter()
            .zip(blas)
            .map(|(u, blas)| {
                Some(GpuMesh {
                    key: u.key,
                    ntri: u.ntri,
                    buf: u.buf,
                    blas,
                    table: u.table,
                    texspace: u.texspace,
                    has_uv: u.has_uv,
                    mot: u.mot,
                    disp_sig: u.disp_sig,
                    base: u.base,
                })
            })
            .collect();
        // Scene の形状 → GPU の形状番号
        let mut gpu: Vec<GpuMesh> = Vec::new();
        let mut mesh_map: Vec<Option<u32>> = Vec::with_capacity(srcs.len());
        for src in srcs {
            let m = match src {
                None => {
                    mesh_map.push(None);
                    continue;
                }
                Some(Src::Old(j)) => self.meshes[j].clone(),
                Some(Src::New(k)) => fresh[k].take().unwrap(),
            };
            mesh_map.push(Some(gpu.len() as u32));
            gpu.push(m);
        }

        // --- マテリアル ---
        let (gmats, mat_emit, any_alpha, prog_code, prog_consts) = build_materials(sc, &tex.avg);
        let nmat = gmats.len() as u32;

        // --- インスタンス ---
        let mut ginsts = Vec::with_capacity(sc.instances.len());
        let mut descs = Vec::with_capacity(sc.instances.len());
        let mut slots: Vec<u32> = Vec::new();
        let mut triangles = 0usize;
        // 露光の間の動き（段階 122）。先頭はカメラの行列とシャッターの表の場所
        let mut mkeys: Vec<[f32; 4]> = vec![[0.0; 4]];
        let mut motion: Vec<Vec<M4>> = Vec::new();
        if self.mb {
            let (cam, sh) = (&sc.camera.motion, &sc.settings.shutter);
            let n = if cam.len() >= 2 { cam.len() } else { 0 };
            mkeys[0] = [1, n as u32, 1 + 3 * n as u32, sh.len() as u32].map(f32::from_bits);
            mkeys.extend(cam.iter().take(n).flat_map(xf_rows));
            mkeys.extend(sh.chunks(4).map(|c| std::array::from_fn(|i| c.get(i).copied().unwrap_or(0.0))));
        }
        // オブジェクト: 展開した形状の元のオブジェクトの後に、インスタンスごとのものを置く
        let mut gobjs: Vec<GObject> = sc.objects.iter().map(|o| make_object(&o.matrix, o.tex_loc, o.tex_size, o.random, o.pass_index, o.has_uv, sc.settings.volume_step_rate, &o.link, o.color, o.terminator)).collect();
        // 段階 71: GObject の並びの名前（--hits の表）
        let mut gnames: Vec<String> = (0..sc.objects.len()).map(|i| sc.object_names.get(i).cloned().unwrap_or_else(|| format!("物 {i}"))).collect();
        for (k, inst) in sc.instances.iter().enumerate() {
            let Some(&Some(mi)) = mesh_map.get(inst.mesh) else { continue };
            let m = &inst.matrix;
            if !m.iter().flatten().all(|v| v.is_finite()) {
                continue;
            }
            let slot_off = slots.len() as u32;
            slots.extend(inst.materials.iter().map(|&k| if k < nmat { k } else { 0 }));
            if inst.materials.is_empty() {
                slots.push(0);
            }
            let nslot = slots.len() as u32 - slot_off;
            let det = determinant3(m);
            let sgn = if det < 0.0 { -1.0 } else { 1.0 };
            let c = |r: usize, k: usize| m[k][r]; // 行 r, 列 k
            let cof = [
                [c(1, 1) * c(2, 2) - c(1, 2) * c(2, 1), c(1, 2) * c(2, 0) - c(1, 0) * c(2, 2), c(1, 0) * c(2, 1) - c(1, 1) * c(2, 0)],
                [c(0, 2) * c(2, 1) - c(0, 1) * c(2, 2), c(0, 0) * c(2, 2) - c(0, 2) * c(2, 0), c(0, 1) * c(2, 0) - c(0, 0) * c(2, 1)],
                [c(0, 1) * c(1, 2) - c(0, 2) * c(1, 1), c(0, 2) * c(1, 0) - c(0, 0) * c(1, 2), c(0, 0) * c(1, 1) - c(0, 1) * c(1, 0)],
            ];
            let mut gi = GInstance::default();
            for r in 0..3 {
                gi.m[r] = [m[0][r], m[1][r], m[2][r], m[3][r]];
                gi.n[r] = [cof[r][0] * sgn, cof[r][1] * sgn, cof[r][2] * sgn, 0.0];
            }
            gi.info = [mi, slot_off, nslot, (det < 0.0) as u32];
            let (tl, ts) = gpu[mi as usize].texspace;
            gi.emit = [u32::MAX, gobjs.len() as u32, 0, 0];
            // 露光の間の動き（段階 122）
            let mv: &[M4] = if self.mb && inst.motion.len() >= 2 { &inst.motion } else { &[] };
            if !mv.is_empty() {
                gi.emit[3] = mkeys.len() as u32;
                mkeys.push([f32::from_bits(mv.len() as u32), 0.0, 0.0, 0.0]);
                mkeys.extend(mv.iter().flat_map(xf_rows));
            }
            motion.push(mv.to_vec());
            gobjs.push(make_object(m, tl, ts, inst.random, inst.pass_index, gpu[mi as usize].has_uv, sc.settings.volume_step_rate, &inst.link, inst.color, inst.terminator));
            gnames.push(sc.instance_names.get(k).cloned().unwrap_or_else(|| format!("インスタンス {k}")));
            ginsts.push(gi);
            descs.push(InstDesc {
                m: [
                    [m[0][0], m[0][1], m[0][2]],
                    [m[1][0], m[1][1], m[1][2]],
                    [m[2][0], m[2][1], m[2][2]],
                    [m[3][0], m[3][1], m[3][2]],
                ],
                options: MTLAccelerationStructureInstanceOptions::Opaque.0,
                mask: 0xff,
                ift_offset: 0,
                accel_index: mi,
            });
            triangles += gpu[mi as usize].ntri;
        }
        if ginsts.is_empty() {
            bail!("レンダリングできる三角形がありません");
        }

        // --- ライト ---
        let (mut glights, maki) = build_lights(sc);
        let nlights = glights.len() as u32;
        // 点・スポット・エリアが 8 個より多ければライトツリーで選ぶ（8 個までは毎回全部サンプルする）。
        // そのときはサンを先頭に並べる（サンはいつも全部サンプルする）
        let n_sun = glights.iter().filter(|l| l.pos[3] == 1.0).count() as u32;
        let lights_in_tree = sc.settings.use_light_tree && nlights - n_sun > 8;
        if lights_in_tree {
            glights.sort_by_key(|l| l.pos[3] != 1.0);
        }
        if glights.is_empty() {
            glights.push(GLight::default());
        }

        // --- 定数（視点と画像の大きさは今のまま） ---
        let st = &sc.settings;
        let w = &sc.world;
        let mut u = self.uniforms;
        u.dims[2] = 0;
        u.dims[3] = nlights;
        u.bounces = [st.max_bounces, st.diffuse_bounces, st.glossy_bounces, st.transmission_bounces];
        // misc.z（発光三角形の数）は並べるとき（layout）に入れる
        // ボリューム（段階 8）。影の光線はボリュームの境界やボリュームの中を通るので、アルファと同じ遅い経路にする
        let obj_volumes = sc.materials.iter().any(|m| m.volume.is_some());
        let world_volume = w.volume.is_some();
        u.misc = [st.transparent_bounces, (w.env_tex + 1).max(0) as u32, 0, (any_alpha || obj_volumes || world_volume) as u32 | (st.light_fx.bump_all as u32) << 1 | (self.hit_on as u32) << 2 | (st.light_fx.vol_march as u32) << 3 | (self.noise_on as u32) << 4];
        match &w.volume {
            Some(v) => {
                u.vol_ws = [v.scatter[0].max(0.0), v.scatter[1].max(0.0), v.scatter[2].max(0.0), v.anisotropy.clamp(-0.999, 0.999)];
                u.vol_wa = [v.absorb[0].max(0.0), v.absorb[1].max(0.0), v.absorb[2].max(0.0), 1.0];
                u.vol_we = [v.emission[0], v.emission[1], v.emission[2], 0.0];
                u.vol_wp = v.phase;
            }
            None => {
                u.vol_ws = [0.0; 4];
                u.vol_wa = [0.0; 4];
                u.vol_we = [0.0; 4];
                u.vol_wp = [0.0; 4];
            }
        }
        // AO ノードの既定の距離（ワールドの AO の Distance）
        u.vol_we[3] = w.ao_distance;
        // 発光するボリューム（散乱の上限を超えて散乱した先の発光を拾う必要がある）
        let emissive_volumes = sc.materials.iter().any(|m| {
            m.volume.as_ref().is_some_and(|v| match &v.emission {
                Input::Const(c) => c[..3].iter().any(|&x| x != 0.0),
                _ => true,
            })
        })
            || w.volume.as_ref().is_some_and(|v| v.emission.iter().any(|&x| x != 0.0));
        u.vol = [st.volume_bounces, obj_volumes as u32, emissive_volumes as u32, (st.min_light_bounces + 1).min(0xffff) | ((st.min_transparent_bounces + 1).min(0xffff) << 16)];
        // ライトツリー: x, y は並べるとき（layout）に入れる
        // ライトリンク・シャドウリンクがあるか（無ければシェーダーはオブジェクトのセットを読まない）
        let full = ObjLink::default();
        let any_link = sc.lights.iter().any(|l| l.link.light_mask != u64::MAX || l.link.shadow_mask != u64::MAX)
            || sc.objects.iter().map(|o| &o.link).chain(sc.instances.iter().map(|i| &i.link)).any(|k| {
                k.receiver_set != full.receiver_set
                    || k.blocker_set != full.blocker_set
                    || k.light_mask != full.light_mask
                    || k.shadow_mask != full.shadow_mask
            });
        u.lt = [0, 0, n_sun, lights_in_tree as u32 | if st.use_light_tree { 4 } else { 0 } | if any_link { 8 } else { 0 }];
        // ライトグループのパス: z グループ数, w ワールドのグループ
        u.pass[2] = st.lightgroups;
        u.pass[3] = if st.world_lightgroup <= st.lightgroups { st.world_lightgroup } else { 0 };
        u.day = [self.day.as_ref().map_or(0, |d| d.0.hours.len() as u32), 0, 0, 0];
        // 時刻ごとの太陽の数（段階 96）
        u.day[3] = glights[..nlights as usize].iter().filter(|l| (1..=u.day[0]).contains(&l.ext[1])).count() as u32;
        u.world = [w.color[0] * w.strength, w.color[1] * w.strength, w.color[2] * w.strength, w.rotation_z];
        match &w.sky {
            Some(sky) => {
                for i in 0..8 {
                    u.sky[i] = [sky.p[i * 4], sky.p[i * 4 + 1], sky.p[i * 4 + 2], sky.p[i * 4 + 3]];
                }
                u.skyi = [sky.kind + 1, w.sky_tex as u32, self.sky_spec.is_some() as u32, self.night.is_some() as u32];
                if let Some((n, _)) = &self.night {
                    u.night = n.uniform;
                }
                u.bg_sun = w.sky_sun;
                if let Some((s, _)) = &self.sky_spec {
                    for (i, v) in s.sun.iter().flatten().enumerate() {
                        u.sky_sun[i / 4][i % 4] = *v;
                    }
                }
            }
            None => {
                u.skyi = [0; 4];
                u.bg_sun = [0.0; 4];
            }
        }
        // クランプは RGB の和と比べるので、Cycles と同じく 3 倍にしておく（1 色あたりの値になる）
        u.clampv = [
            st.clamp_direct * 3.0,
            st.clamp_indirect * 3.0,
            st.filter_width * 2.0,
            if st.filter_glossy > 0.0 { 1.0 / st.filter_glossy } else { 0.0 },
        ];
        let fx = &st.light_fx;
        let fog_on = fx.fog_density > 0.0 && fx.fog_radius > 0.0;
        // 光柱（段階 74）
        u.kouchu = [0.0; 4];
        u.kouchu2 = [0.0; 4];
        u.kouchu3 = [0.0; 4];
        u.kouchu4 = [0.0; 4];
        u.halo = [0.0; 4];
        u.kouchu5 = [0.0; 4];
        if let Some(k) = sc.world.kouchu {
            u.kouchu = [k.density, k.tilt, k.bottom, k.top];
            u.kouchu2 = [KOUCHU_SCATTER, k.range, k.cover, k.patch];
            // 細氷のきらめき（段階 76）。結晶は差し渡し d の六角の板（面積 3√3/8·d²）。返す光の広がりは回折 λ/d（λ = 0.55 µm）と
            // 灯の見かけの大きさを合わせたもので、升目の数の上限のために KIRA_SPREAD で止める
            if k.kira > 0.0 {
                let d = k.kira_size;
                let a = 0.6495 * d * d;
                let ad = 0.55e-6 / d;
                let amax = ad.max(KIRA_SPREAD);
                u.kouchu3 = [k.kira, amax * amax, k.kira_range, 0.0];
                u.kouchu4 = [k.kira / a, a, ad * ad, 0.0];
            }
            // ハロ（段階 78）。向きのばらばらな結晶は、差し渡しと長さの等しい六角柱（平均の影の面積は 1.075·d²、
            // きらめきの面積 0.6495·d² の 1.655 倍）。そろった板の側面は、光の高さ e から見て、平均で
            // 厚さ × 周の長さ / π × cos e（上から見た面積に比べて 1.470 × 厚さ / 差し渡し × cos e）
            if k.halo {
                let pm = crate::halo::random_max();
                let glint = if k.kira > 0.0 { std::f32::consts::PI * pm / HALO_W } else { 0.0 };
                u.halo = [k.kira * 1.655, k.density * 1.470 * k.thick, glint, pm];
                if self.halo_buf.is_none() {
                    self.halo_buf = Some(new_buffer(device, crate::halo::table())?);
                }
            }
            // 結晶で弱まる光（段階 79）。影の面積 × 数 × 2° より大きく向きを変える割合（ハロのカメラまでの道も、この値で弱める）。
            // 割合は halo.rs と同じ光線の追い方で数えたもの: 向きのばらばらな六角柱は、中を通って曲がる 0.695 と、最初の面で返す
            // 0.063 を合わせた 0.76（残りは向かい合う面を抜けてほとんど曲がらない）。板の側面は、高さの低い光（n′ = 1.31）で 0.66
            // （高い光では 0.55 まで減るが、側面の影も cos で小さくなる）。上下の面は、シェーダーで返す割合を掛ける
            u.kouchu5 = [k.kira * 1.655 * KOUCHU_EXT_R, k.density * 1.470 * k.thick * KOUCHU_EXT_P, k.density, k.ext as u32 as f32];
        }
        self.kira_lights = glights[..nlights as usize]
            .iter()
            .map(|l| {
                let size = match l.pos[3] as i32 {
                    1 => (1.0 - l.spot[3]).clamp(-1.0, 1.0).acos(),
                    3 => (l.v[3] / std::f32::consts::PI).sqrt(),
                    _ => l.dir[3],
                };
                // 光の強さの目安（放射強度。段階 80 で、灯のハロを光の点で描く灯を選ぶのに使う）
                let li = l.strength[0].max(l.strength[1]).max(l.strength[2])
                    * match l.pos[3] as i32 {
                        3 => l.v[3],
                        0 | 2 if l.dir[3] > 0.0 => std::f32::consts::PI * l.dir[3] * l.dir[3],
                        _ => 1.0,
                    };
                // スポットの向きと、照らす円錐の半角の cos（スポットでなければ −1 = どの向きも照らす）
                let sc = if l.pos[3] as i32 == 2 { l.spot[0] } else { -1.0 };
                [l.pos[0], l.pos[1], l.pos[2], size, l.pos[3], li, l.dir[0], l.dir[1], l.dir[2], sc]
            })
            .collect();
        kira_table(&mut u, &self.kira_lights);
        // 空気の澄み具合（段階 77）
        (u.kuuki, u.kuuki2) = sc.world.kuuki.map(kuuki_uniforms).unwrap_or(([0.0; 4], [0.0; 4]));
        // 水滴の霧（段階 99）。消散係数は空気の粒と同じくコシュミーダーの式。水滴は波長よりずっと大きいので、波長によらない
        u.kiri = [0.0; 4];
        (u.mura, u.mura_o) = ([0.0; 4], [[0.0; 4]; 3]);
        if let Some(k) = sc.world.kuuki.filter(|k| k.kiri[0] > 0.0) {
            let [vis, top, soft, size, spread] = k.kiri;
            let (tab, g, keep) = crate::kiri::table(size, spread);
            u.kiri = [3.912 / vis, top - soft, top, g];
            if k.mura > 0.0 {
                (u.mura, u.mura_o) = mura_uniforms(&k);
            }
            u.mura[3] = keep;
            if self.kiri_buf.as_ref().is_none_or(|b| b.1 != [size, spread]) {
                self.kiri_buf = Some((new_buffer(device, &tab)?, [size, spread]));
            }
            self.table.ptrs[41] = self.kiri_buf.as_ref().map_or(0, |b| b.0.gpuAddress());
        }
        u.fog = [if fog_on { fx.fog_density } else { 0.0 }, fx.fog_radius, fx.fog_anisotropy.clamp(-0.95, 0.95), fx.dispersion.max(0.0)];
        u.fog_color = [fx.fog_color[0], fx.fog_color[1], fx.fog_color[2], 0.0];
        u.lens[3] = fx.cat_eye.clamp(0.0, 1.0);
        u.pol = [fx.polar as u32 as f32, (fx.polar && fx.pl) as u32 as f32, fx.pl_angle.cos(), -fx.pl_angle.sin()];
        // 青空の偏り（段階 123）: 偏光を使うときだけ、空に合わせた表を作る（大気の設定が同じなら、解いた大気は使い回す）
        u.skypol = [0.0; 4];
        if fx.polar {
            use crate::twilight::pol::PolSky;
            let mut skies: Vec<PolSky> = Vec::new();
            if let Some(d) = &sc.world.day {
                skies.extend(d.skies.iter().map(PolSky::new));
            } else if let Some(s) = &sc.world.sky {
                skies.push(PolSky::new(s));
                if let Some(k) = s.night.as_ref().and_then(|n| PolSky::dusk(s, n)) {
                    (u.skypol[2], u.skypol[3]) = (1.0, k.az);
                    skies.push(k);
                }
            }
            if let Some(s) = skies.first() {
                (u.skypol[0], u.skypol[1]) = (1.0, s.az);
                if self.skypol_buf.as_ref().is_none_or(|b| b.1 != skies) {
                    let t: Vec<f32> = skies.iter().flat_map(|s| s.table()).collect();
                    self.skypol_buf = Some((new_buffer(device, &t)?, skies));
                }
                self.table.ptrs[43] = self.skypol_buf.as_ref().map_or(0, |b| b.0.gpuAddress());
            }
        }
        // 向きの学習の割合が負なら「自動」（段階 52）: 光が小さな所から何度も跳ねて届く、障子（透ける面）か炎のある場面だけで使う
        let guide_on = fx.guide >= 0.0 || glights.iter().any(|l| l.pos[3] >= 4.0) || {
            let tl = translucent_mats(&gmats);
            slots.iter().any(|&k| tl.get(k as usize).copied().unwrap_or(false))
        };
        u.gd = [if guide_on { fx.guide.abs().min(0.95) } else { 0.0 }, GUIDE_CELL, GUIDE_ROULETTE, GUIDE_NEE];
        u.gd_i = [GUIDE_SLOTS as u32 - 1, 0, 0, 0];
        u.tl[1] = fx.spectral as u32;
        self.film = fx.film;
        u.eye = [fx.night_eye.clamp(0.0, 1.0), fx.night_blue.clamp(0.0, 1.0), fx.night_blur.max(0.0), 0.0];
        // スペクトルで描くときは、フィルムを替えると足し込む重みが変わる。同じ場面とみなさないように印を入れておく（シェーダーは読まない）
        u.eye[3] = if fx.spectral { fx.film.id as f32 } else { 0.0 };
        star_sigma(&mut u);
        u.tl[2] = glights.iter().any(|l| l.pos[3] >= 4.0) as u32
            | (glights.iter().any(|l| l.ext[2] != 0 || (fx.spectral && l.pos[3] >= 5.0)) as u32) << 1
            | (glights.iter().any(|l| l.pos[3] == 4.0 && l.v[3] > 0.0) as u32) << 2
            | (!maki.smoke_puff.is_empty() as u32) << 3;
        let debug = std::env::var("BLENDRT_DEBUG").map(|v| v.parse().unwrap_or(1)).unwrap_or(0);
        u.env = [tex.env_info[0], tex.env_info[1], tex.env_info[2], debug];
        // コースティクスの光子（段階 22）: 的と光子を出す光源
        // 動く鏡・ガラス（段階 122）は、露光の間に通る所をすべて的にする
        let mut ph_insts = ginsts.clone();
        for (gi, mv) in ginsts.iter().zip(&motion).filter(|(_, mv)| !mv.is_empty()) {
            ph_insts.extend((0..5).map(|k| GInstance { m: xf_rows(&crate::motion::at(mv, k as f32 / 4.0)), ..*gi }));
        }
        let ph_setup = if fx.caustic_photons > 0 { photon_setup(&gpu, &ph_insts, &slots, &gmats, &glights[..nlights as usize], sc, tex, self.night.as_ref().map(|n| &*n.0), fx.caustic_photons) } else { None };
        u.ph = [0.0, 0.0, 0.0, if fx.caustic_radius > 0.0 { fx.caustic_radius } else { 1.0 }];
        u.ph_i = [0; 4];
        u.ph_n = [0; 4];
        u.ph_b = [0.0; 4];
        // レンズのゴースト（段階 23）: 光線を出す光源
        self.gh_env = env_average(sc, tex);
        // BLENDRT_GH_PAIR=a,b: 面 a と b で反射するゴーストだけを描く（確かめる用）
        u.gh_i[3] = std::env::var("BLENDRT_GH_PAIR")
            .ok()
            .and_then(|v| v.split_once(',').and_then(|(a, b)| Some(a.trim().parse::<u32>().ok()? * 64 + b.trim().parse::<u32>().ok()? + 1)))
            .unwrap_or(0);
        if let Some(p) = &ph_setup {
            u.ph_i[0] = p.n;
            if u.day[0] > 0 {
                // 光子の印（段階 95）を置く所: ハッシュの表の後ろ
                u.day[1] = photon_cells(p.n) as u32 + 1;
                u.day[2] = u.day[1] + 2 * p.n;
            }
            // BLENDRT_PH_DEBUG: bit0 集めない, bit1 光源の光を落とさない（確かめる用）
            let dbg = std::env::var("BLENDRT_PH_DEBUG").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
            u.ph_n = [p.targets.len() as u32, p.sources.len() as u32, dbg, 0];
            u.ph_b = p.bound;
        }
        let gh_src = view_light(&mut u, &glights[..nlights as usize], self.gh_env, self.width * self.height);

        // --- 前回と同じなら何もしない ---
        let mut inst_keys: Vec<Vec<u8>> = ginsts
            .iter()
            .enumerate()
            .map(|(i, gi)| {
                let mut k = gpu[gi.info[0] as usize].key.to_le_bytes().to_vec();
                // 形を動かし直した形状は、同じ識別子でも別物（合わせた形状を使い回さない）
                k.extend_from_slice(&gpu[gi.info[0] as usize].disp_sig.to_le_bytes());
                k.extend_from_slice(bytes_of(&gi.m));
                k.extend_from_slice(bytes_of(&motion[i]));
                k.extend_from_slice(bytes_of(&slots[gi.info[1] as usize..(gi.info[1] + gi.info[2]) as usize]));
                k.extend_from_slice(bytes_of(std::slice::from_ref(&gobjs[gi.emit[1] as usize])));
                k
            })
            .collect();
        let scene_keys = inst_keys.clone();
        inst_keys.sort_unstable();
        let mut light_keys: Vec<Vec<u8>> = glights.iter().map(|l| bytes_of(std::slice::from_ref(l)).to_vec()).collect();
        light_keys.sort_unstable();
        // 薪の火の塊は時刻で変わる
        light_keys.push(bytes_of(&maki.blob).to_vec());
        light_keys.push(bytes_of(&maki.smoke_puff).to_vec());
        light_keys.push(bytes_of(&maki.hseg).to_vec());
        let snap = Snapshot {
            insts: inst_keys,
            mats: [bytes_of(&gmats), bytes_of(&prog_code), bytes_of(&prog_consts), bytes_of(&gobjs[..sc.objects.len()])].concat(),
            lights: light_keys,
            uniforms: {
                // 視点と画像の大きさは set_view で変わるので比べない
                let mut k = u;
                k.cam_pos = [0.0; 4];
                k.cam_right = [0.0; 4];
                k.cam_up = [0.0; 4];
                k.cam_fwd = [0.0; 4];
                k.cam_shift = [0.0; 4];
                k.cam_focus = [0.0; 4];
                // カメラのレンズとボケ（段階 110）。w の猫目ボケだけは場面の設定
                k.lens = [0.0, 0.0, 0.0, k.lens[3]];
                k.lens_film = [0.0; 4];
                k.lens_info = [0.0; 4];
                k.lens_info2 = [0.0; 4];
                k.lens_surf = [[0.0; 4]; crate::lens::LENS_MAX];
                k.lens_iv = [[0.0; 4]; crate::lens::LENS_MAX / 4];
                k.lens_asph = [[[0.0; 4]; 3]; crate::lens::LENS_MAX];
                k.lens_pose = [[0.0; 4]; 2];
                k.lens_cell = [0.0; 4];
                k.lens_pupil = [[0.0; 4]; crate::lens::PUPIL_N];
                k.gh = [0.0; 4];
                k.gh_i = [0, 0, 0, k.gh_i[3]];
                k.gh2 = [0.0; 4];
                k.ph_n[3] = 0;
                k.lb = [sc.settings.light_fx.no_lamp_bokeh as u32, 0, 0, 0];
                k.dims[0] = 0;
                k.dims[1] = 0;
                k.night[3][3] = 0.0;
                bytes_of(std::slice::from_ref(&k)).to_vec()
            },
        };
        // 形状を送ってきたとき（識別子の無い形状は毎回送られてくる）は中身が同じか分からないので作り直す
        let same = !uploaded && new_tex.is_none() && self.last.as_ref() == Some(&snap);
        if same {
            return Ok(false);
        }

        // --- たどる AS: 単位行列のインスタンス 1 つなら BLAS を直接、それ以外はインスタンス AS ---
        let direct = !self.mb && sc.instances.len() == 1 && ginsts.len() == 1 && sc.instances[0].matrix == identity();
        let tex = new_tex.clone().or_else(|| self.tex.clone()).unwrap();
        // 前回のシーンのインスタンス（変わらなかったものを、合わせた形状の候補にする）
        let prev_keys = self.frame.as_ref().map(|f| f.keys.clone());
        let mat_feats = material_features(&gmats);
        self.hit_names = gnames;
        self.frame = Some(Frame {
            ginsts,
            descs,
            keys: scene_keys,
            slots,
            gobjs,
            gmats,
            mat_emit,
            prog_code,
            prog_consts,
            glights,
            akari_pow: {
                let mut a = [0.0f64; 7];
                if sc.settings.light_fx.spectral {
                    for l in sc.lights.iter().filter(|l| l.akari > 0) {
                        a[(l.akari - 1) as usize] += luminance(l.strength).max(0.0) as f64;
                    }
                }
                a
            },
            mat_akari: sc.materials.iter().map(|m| if sc.settings.light_fx.spectral { m.akari } else { 0 }).collect(),
            maki,
            motion,
            mkeys,
            direct,
            mat_feats,
        });
        self.photon = match ph_setup {
            Some(p) => Some(PhotonState {
                n: u.ph_i[0],
                radius_scale: u.ph[3],
                targets: new_buffer(&self.device, &p.targets)?,
                n_targets: p.targets.len() as u32,
                sources: new_buffer(&self.device, &p.sources)?,
                n_sources: p.sources.len() as u32,
                bound: p.bound,
                map: None,
                r0_2: 0.0,
                shrink: Vec::new(),
            }),
            None => None,
        };
        // 空気で散った光子も、ゴーストと同じ入れ物に足す（どちらかしか使わない）
        self.ghost = if gh_src.is_empty() && u.ph_n[3] == 0 { None } else { Some(GhostState { sources: new_buffer(&self.device, &gh_src)?, acc: None }) };
        self.meshes = gpu;
        self.tex = Some(tex);
        let groups_changed = u.pass[2] != self.uniforms.pass[2];
        self.uniforms = u;
        self.lamp_off = fx.no_lamp_bokeh;
        self.lamp_dirty = true;
        if groups_changed {
            self.acc = new_acc(&self.device, self.width * self.height, self.data_passes(), u.pass[2])?;
        }
        self.last = Some(snap);
        self.triangles = triangles;
        self.layout()?;
        self.reset();
        self.changed_at = Instant::now();
        self.schedule_merge(prev_keys);
        Ok(true)
    }

    /// 今のシーン（frame）を GPU に並べる: 合わせた形状が使えればそれ 1 つと残りのインスタンスで
    /// インスタンス AS を作り、発光三角形の表とバッファを作る。累積には触らない
    fn layout(&mut self) -> Result<()> {
        let device_rc = self.device.clone();
        let device = &*device_rc;
        let f = self.frame.as_ref().context("シーンがありません")?;
        let gpu = &self.meshes;
        let n = f.ginsts.len();

        // --- 並べ方: [合わせた形状, 残りのインスタンス…, 合わせたメンバー…]（合わせた形状が使えるとき） ---
        let stat = if f.direct { None } else { self.merged.as_ref().and_then(|m| match_members(&m.members, &f.keys)) };
        let mut accels: Vec<Accel> = gpu.iter().map(|g| g.blas.clone()).collect();
        let mut gmesh: Vec<GMesh> = gpu.iter().map(|g| g.table).collect();
        // order: AS に置く並び → シーンのインスタンスの番号（usize::MAX = 合わせた形状）
        let (mut ginsts, descs, n_loose, order) = match &stat {
            Some(stat) => {
                let m = self.merged.as_ref().unwrap();
                let mut is_stat = vec![false; n];
                for &i in stat {
                    is_stat[i] = true;
                }
                let loose: Vec<usize> = (0..n).filter(|&i| !is_stat[i]).collect();
                let mut pseudo = GInstance::default();
                for r in 0..3 {
                    pseudo.m[r][r] = 1.0;
                    pseudo.n[r][r] = 1.0;
                }
                // info: x 形状（合わせた形状）, y メンバーの先頭のインスタンス番号, w bit1 合わせた形状
                pseudo.info = [gpu.len() as u32, (1 + loose.len()) as u32, 0, 2];
                pseudo.emit = [u32::MAX, 0, 0, 0];
                let mut gi = vec![pseudo];
                let mut ds = vec![InstDesc {
                    m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]],
                    options: MTLAccelerationStructureInstanceOptions::Opaque.0,
                    mask: 0xff,
                    ift_offset: 0,
                    accel_index: gpu.len() as u32,
                }];
                for &i in &loose {
                    gi.push(f.ginsts[i]);
                    ds.push(f.descs[i]);
                }
                gi.extend(stat.iter().map(|&i| f.ginsts[i]));
                accels.push(m.blas.clone());
                gmesh.push(m.table);
                let order: Vec<usize> = std::iter::once(usize::MAX).chain(loose.iter().copied()).collect();
                (gi, ds, loose.len(), order)
            }
            None => (f.ginsts.clone(), f.descs.clone(), n, (0..n).collect()),
        };

        // --- 発光三角形（メッシュライト）。面積はワールド座標で測る ---
        let slots = &f.slots;
        let mat_emit = &f.mat_emit;
        let mut emit_list: Vec<[u32; 2]> = Vec::new();
        let mut emit_pow: Vec<f32> = Vec::new();
        let mut emit_area: Vec<f32> = Vec::new();
        let mut emit_pdf: Vec<f32> = Vec::new();
        // 発光三角形: 頂点（ワールド）, 発光の見積もり, 照らすライトセット, 光源としてサンプルする面の向き
        // （両面なら None、片面ならその面の法線の向き）
        let mut emit_tri: Vec<([V3; 3], V3, u64, Option<V3>)> = Vec::new();
        // 灯の種類ごとの光の量（段階 73）: ライトの分に、発光三角形の分（輝度 × 面積。Cycles の W と同じ尺度）を足す
        let mut akari_pow = f.akari_pow;
        for (ii, gi) in ginsts.iter_mut().enumerate() {
            if gi.info[3] & 2 != 0 {
                continue; // 合わせた形状（発光はメンバーのほうで数える）
            }
            let ms = &slots[gi.info[1] as usize..(gi.info[1] + gi.info[2]) as usize];
            if !ms.iter().any(|&k| mat_emit[k as usize].is_some()) {
                continue;
            }
            let g = &gpu[gi.info[0] as usize];
            let base = emit_pdf.len();
            gi.emit[0] = base as u32;
            emit_pdf.resize(base + g.ntri, 0.0);
            let xf = |p: [f32; 3]| -> V3 {
                std::array::from_fn(|r| gi.m[r][0] * p[0] + gi.m[r][1] * p[1] + gi.m[r][2] * p[2] + gi.m[r][3])
            };
            let pos = g.positions();
            let tri_slot = g.slots();
            let srcs = g.srcs();
            for t in 0..g.ntri {
                let k = ms[(tri_slot[t] as usize).min(ms.len() - 1)];
                let Some(e) = mat_emit[k as usize] else { continue };
                let (p0, p1, p2) = (xf(pos[3 * t]), xf(pos[3 * t + 1]), xf(pos[3 * t + 2]));
                let area = 0.5 * length(cross(sub(p1, p0), sub(p2, p0)));
                if area.is_nan() || area <= 0.0 {
                    continue;
                }
                emit_list.push([ii as u32, t as u32]);
                emit_pow.push(luminance(e).max(1e-6) * area);
                if let Some(&a) = f.mat_akari.get(k as usize).filter(|&&a| a > 0) {
                    akari_pow[(a - 1) as usize] += (luminance(e).max(0.0) * area) as f64;
                }
                emit_area.push(area);
                // ライトリンクで照らすセット
                let ob = srcs.map(|s| s[t]).unwrap_or(gi.emit[1]) as usize;
                let lm = f.gobjs.get(ob).map(|o| o.mask[0] as u64 | (o.mask[1] as u64) << 32).unwrap_or(u64::MAX);
                // 片面だけサンプルする（Emission Sampling が Front か Back）なら、その面の向き。
                // 鏡像のインスタンスは三角形の向きが裏返るので戻す（シェーダーの make_hit と同じ）
                let sides = (f.gmats[k as usize].tex1[3] >> 3) & 3;
                let face = (sides != 3).then(|| {
                    let n = cross(sub(p1, p0), sub(p2, p0));
                    let flip = (gi.info[3] & 1 != 0) != (sides == 2);
                    if flip { mul(n, -1.0) } else { n }
                });
                emit_tri.push(([p0, p1, p2], e, lm, face));
            }
        }
        // 波長を選ぶ表（段階 73）: 場面で光っている灯の種類から作り、フィルターの表の後ろに置く。変わったときだけ載せ直す
        let ft = filter_wl_table(&akari_pow, if self.uniforms.tl[1] != 0 { self.film.id } else { 0 });
        if ft != self.filter_data {
            self.filter = new_buffer(device, &ft)?;
            self.filter_data = ft;
        }
        // 灯のボケ（段階 113）: 形状ごと（合わせた形状は元の物ごと）にまとめて覚えておく
        let mut lamps = Lamps { n_emit: emit_pdf.len(), ..Default::default() };
        if emit_list.len() <= LAMP_TRI_MAX {
            let mut last = u32::MAX;
            for (k, (v, e, _, face)) in emit_tri.iter().enumerate() {
                let [ii, t] = emit_list[k];
                let gi = &ginsts[ii as usize];
                // 蛍などの光の点（デノイズで消さずに分けておくもの）は、カメラの側だけで数える
                let ms = &slots[gi.info[1] as usize..(gi.info[1] + gi.info[2]) as usize];
                let slot = gpu[gi.info[0] as usize].slots()[t as usize] as usize;
                let mz = f32::from_bits(f.gmats[ms[slot.min(ms.len() - 1)] as usize].mix[2]);
                if mz < 0.0 && mz > -19.5 {
                    continue;
                }
                if last != ii {
                    last = ii;
                    lamps.groups.push(LampGroup::default());
                }
                let n = cross(sub(v[1], v[0]), sub(v[2], v[0]));
                lamps.groups.last_mut().unwrap().items.push(Lamp {
                    index: k as u32,
                    slot: gi.emit[0] + t,
                    flame: false,
                    p: std::array::from_fn(|i| (v[0][i] + v[1][i] + v[2][i]) / 3.0),
                    n: mul(n, 0.5),
                    area: emit_area[k],
                    lum: luminance(*e).max(0.0),
                    face: *face,
                });
            }
        }
        for (i, l) in f.glights.iter().enumerate().take(self.uniforms.dims[3] as usize) {
            lamps.n_lights = i + 1;
            if l.pos[3] == 4.0 {
                // 炎: 横から見た大きさの、向きのない灯
                let (h, r) = (l.dir[3], l.u[0]);
                let area = 2.4 * h * r;
                let i0 = std::f32::consts::PI * h * h * (l.strength[0] + l.strength[1] + l.strength[2]) / 3.0;
                let item = Lamp { index: i as u32, slot: i as u32, flame: true, p: [l.pos[0], l.pos[1], l.pos[2]], n: [0.0; 3], area, lum: i0 / area, face: None };
                lamps.groups.push(LampGroup { items: vec![item] });
            }
        }
        self.lamps = lamps;
        self.lamp_dirty = true;
        let total: f64 = emit_pow.iter().map(|&p| p as f64).sum();
        let mut emit_cdf = vec![0f32];
        let mut acc = 0f64;
        for (k, &[ii, t]) in emit_list.iter().enumerate() {
            let p = emit_pow[k] as f64 / total;
            acc += p;
            emit_cdf.push(acc as f32);
            let base = ginsts[ii as usize].emit[0] as usize;
            emit_pdf[base + t as usize] = (p / emit_area[k] as f64) as f32;
        }
        if let Some(l) = emit_cdf.last_mut() {
            *l = 1.0;
        }
        let n_emit = emit_list.len() as u32;
        if emit_list.is_empty() {
            emit_list.push([0, 0]);
        }
        if emit_pdf.is_empty() {
            emit_pdf.push(0.0);
        }

        // --- 障子越しの光（段階 31）: Translucent の面のセル ---
        let tl = translucent_cells(&mut ginsts, gpu, slots, &f.gmats);

        // --- ライトツリー（段階 9） ---
        let lt_req = self.uniforms.lt[3];
        let mut glights = f.glights.clone();
        let mut emit_node = vec![u32::MAX; emit_pdf.len()];
        let (gnodes, gemit, lt_flags) = if lt_req & 4 != 0 {
            let lights_in_tree = lt_req & 1 != 0;
            let mut prims: Vec<lighttree::Prim> = Vec::new();
            if lights_in_tree {
                for (i, l) in glights.iter().enumerate() {
                    if let Some(p) = light_prim(l, i as u32) {
                        prims.push(p);
                    }
                }
            }
            let n_light_prims = prims.len();
            for (k, (v, e, lm, face)) in emit_tri.iter().enumerate() {
                let n = cross(sub(v[1], v[0]), sub(v[2], v[0]));
                let area = 0.5 * length(n);
                let energy = (e[0] + e[1] + e[2]) / 3.0 * area;
                if energy > 0.0 {
                    use std::f32::consts::FRAC_PI_2;
                    // 両面をサンプルする: 面の中の向きを軸にして theta_o = π/2。
                    // 片面だけ: その面の法線を軸にして theta_o = 0（Cycles と同じ）
                    let c = match face {
                        None => lighttree::cone(sub(v[0], v[1]), FRAC_PI_2, FRAC_PI_2),
                        Some(d) => lighttree::cone(*d, 0.0, FRAC_PI_2),
                    };
                    prims.push(lighttree::Prim::new(v, c, energy, *lm, TRI_BIT | k as u32));
                }
            }
            let flags = (n_light_prims > 0) as u32 | ((prims.len() > n_light_prims) as u32) << 1;
            let (nodes, order) = lighttree::build(&prims);
            let mut gemit: Vec<GLtEmitter> = vec![GLtEmitter::default(); order.len()];
            let mut gnodes: Vec<GLtNode> = Vec::with_capacity(nodes.len());
            for (id, nd) in nodes.iter().enumerate() {
                let m = nd.mask;
                gnodes.push(GLtNode {
                    bmin: [nd.bmin[0], nd.bmin[1], nd.bmin[2], nd.energy],
                    bmax: [nd.bmax[0], nd.bmax[1], nd.bmax[2], nd.cone.theta_o],
                    axis: [nd.cone.axis[0], nd.cone.axis[1], nd.cone.axis[2], nd.cone.theta_e],
                    info: [nd.a, nd.b, nd.parent, nd.leaf as u32],
                    mask: [m as u32, (m >> 32) as u32, 0, 0],
                    trig: cone_trig(nd.cone.theta_o, nd.cone.theta_e),
                });
                if !nd.leaf {
                    continue;
                }
                for e in nd.a..nd.a + nd.b {
                    let p = &prims[order[e as usize] as usize];
                    let ge = &mut gemit[e as usize];
                    ge.c = [p.centroid[0], p.centroid[1], p.centroid[2], p.energy];
                    ge.axis = [p.cone.axis[0], p.cone.axis[1], p.cone.axis[2], p.cone.theta_o];
                    ge.v0[3] = p.cone.theta_e;
                    ge.mask = [p.mask as u32, (p.mask >> 32) as u32, 0, 0];
                    ge.trig = cone_trig(if p.payload & TRI_BIT != 0 { p.cone.theta_o } else { 0.0 }, p.cone.theta_e);
                    if p.payload & TRI_BIT != 0 {
                        let k = (p.payload & !TRI_BIT) as usize;
                        let v = &emit_tri[k].0;
                        ge.v0 = [v[0][0], v[0][1], v[0][2], p.cone.theta_e];
                        ge.v1 = [v[1][0], v[1][1], v[1][2], 1.0 / emit_area[k]];
                        ge.v2 = [v[2][0], v[2][1], v[2][2], 0.0];
                        ge.info = [1, k as u32, id as u32, 0];
                        let [ii, t] = emit_list[k];
                        emit_node[ginsts[ii as usize].emit[0] as usize + t as usize] = e;
                    } else {
                        ge.info = [0, p.payload, id as u32, 0];
                        glights[p.payload as usize].ext[0] = e;
                    }
                }
            }
            (gnodes, gemit, flags)
        } else {
            (Vec::new(), Vec::new(), 0)
        };
        let n_nodes = gnodes.len() as u32;
        let gnodes = if gnodes.is_empty() { vec![GLtNode::default()] } else { gnodes };
        let gemit = if gemit.is_empty() { vec![GLtEmitter::default()] } else { gemit };

        // --- たどる AS: 全部が合わせた形状に入っていれば、その BLAS を直接たどる ---
        let (accel, mode) = if f.direct {
            (gpu[f.ginsts[0].info[0] as usize].blas.clone(), 0)
        } else if stat.is_some() && n_loose == 0 {
            (self.merged.as_ref().unwrap().blas.clone(), 2)
        } else {
            let mot: Vec<&[M4]> = order.iter().map(|&i| if i == usize::MAX { &[][..] } else { &f.motion[i][..] }).collect();
            (build_tlas(device, &self.queue, &accels, &descs, self.mb.then_some(&mot[..]))?, 1)
        };

        // --- 場所で変わるボリュームの上限の升目（段階 81）: （オブジェクト, マテリアル）ごとのワールドの箱 ---
        // （段階 80 までのレイマーチングで描く設定なら作らない。シェーダーは升目のないボリュームをレイマーチングで描く）
        let (vgrids, gobjs) = if self.uniforms.misc[3] & 8 != 0 { (Vec::new(), f.gobjs.clone()) } else { vol_grids(f, gpu, &ginsts) };

        // --- バッファ（シェーダーの Scene の順） ---
        let tex = self.tex.as_ref().context("テクスチャがまだ GPU にありません")?;
        let bufs = vec![
            new_buffer(device, &gmesh)?,
            new_buffer(device, &ginsts)?,
            new_buffer(device, &f.slots)?,
            new_buffer(device, &f.gmats)?,
            tex.texs.clone(),
            tex.ldr.clone(),
            tex.hdr.clone(),
            new_buffer(device, &glights)?,
            new_buffer(device, &emit_list)?,
            new_buffer(device, &emit_cdf)?,
            new_buffer(device, &emit_pdf)?,
            tex.marg.clone(),
            tex.cond.clone(),
            tex.env_pdf.clone(),
            self.filter.clone(),
            new_buffer(device, &f.prog_code)?,
            new_buffer(device, &f.prog_consts)?,
            new_buffer(device, &gobjs)?,
            self.bsdf_tab.clone(),
            new_buffer(device, &gnodes)?,
            new_buffer(device, &gemit)?,
            new_buffer(device, &emit_node)?,
            new_buffer(device, &tl.cells)?,
            new_buffer(device, &tl.cdf)?,
            new_buffer(device, &tl.tri)?,
            self.sky_spec.as_ref().map_or(&self.ph_dummy, |s| &s.1).clone(),
            self.day.as_ref().map(|s| &s.1).or(self.night.as_ref().map(|s| &s.1)).unwrap_or(&self.ph_dummy).clone(),
            new_buffer(device, &f.maki.blob)?,
            new_buffer(device, &f.maki.gpu_chunks())?,
            new_buffer(device, &f.maki.cdf)?,
            new_buffer(device, &f.maki.smoke_puff)?,
            new_buffer(device, &f.maki.smoke_chunk)?,
            new_buffer(device, &f.maki.hseg)?,
            new_buffer(device, &f.maki.hstar)?,
            new_buffer(device, &f.maki.hcdf)?,
            self.halo_buf.as_ref().unwrap_or(&self.ph_dummy).clone(),
        ];
        let mut table = SceneTable::default();
        for (i, b) in bufs.iter().enumerate() {
            table.ptrs[i] = b.gpuAddress();
        }
        // 段階 71: 物ごとに当たった回数（物ごとに u32 が 8 つ）。数えないときは読まない空のバッファ
        self.hit_buf = if self.hit_on { Some(new_buffer(device, &vec![0u32; f.gobjs.len().max(1) * 8])?) } else { None };
        table.ptrs[bufs.len()] = self.hit_buf.as_ref().unwrap_or(&self.ph_dummy).gpuAddress();
        let nvg = vgrids.len();
        let mut bufs = bufs;
        if nvg > 0 {
            bufs.push(new_buffer(device, &vgrids)?);
        } else {
            bufs.push(self.ph_dummy.clone());
        }
        table.ptrs[37] = bufs.last().unwrap().gpuAddress();
        table.ptrs[38] = self.ph_dummy.gpuAddress();
        table.ptrs[39] = self.ph_dummy.gpuAddress();
        table.ptrs[40] = self.ph_dummy.gpuAddress();
        bufs.push(new_buffer(device, &f.mkeys)?);
        table.ptrs[42] = bufs.last().unwrap().gpuAddress();
        table.ptrs[43] = self.skypol_buf.as_ref().map_or(&self.ph_dummy, |k| &k.0).gpuAddress();
        table.ptrs[41] = self.kiri_buf.as_ref().map_or(&self.ph_dummy, |k| &k.0).gpuAddress();
        let in_use = stat.is_some();
        self.accel = Some(accel);
        self.mode = mode;
        self.scene_bufs = bufs;
        self.table = table;
        if nvg > 0 {
            // いちばん強い太陽へ向かう向き（段階 84。直接光を見積もる点を、太陽までのおおよその透過率で選ぶのに使う）
            let sun = f
                .glights
                .iter()
                .filter(|l| l.pos[3] == 1.0)
                .max_by(|a, b| (a.strength[0] + a.strength[1] + a.strength[2]).total_cmp(&(b.strength[0] + b.strength[1] + b.strength[2])))
                .map(|l| [-l.dir[0], -l.dir[1], -l.dir[2]]);
            self.vol_majorants(&vgrids, sun)?;
        }
        self.uniforms.misc[2] = n_emit;
        self.uniforms.tl[0] = tl.n;
        self.tl_probed = tl.n == 0;
        self.tl_areas = tl.areas;
        self.uniforms.lt[0] = n_nodes;
        let u = &self.uniforms;
        // 霧・ボリュームのほか、光柱・ハロ（kouchu）と空気の散乱（kuuki）も、1 サンプルごとに空気の中の光を計算する
        let air = u.fog[0] > 0.0 || u.vol[1] != 0 || u.vol_wa[3] > 0.0 || u.kouchu[0] > 0.0 || u.kouchu3[0] > 0.0 || u.kuuki[0] > 0.0;
        self.uniforms.lt[1] = lt_flags | (light_candidates(lt_flags, air) << 8);
        self.merged_in_use = in_use;
        self.n_loose = n_loose;
        // ビューポート: 使わない機能を消したパイプラインを、描き始めるまでに裏で作っておく。
        // インスタンス AS で描くときは、後で使う合わせた形状の版も作っておく
        // （最終レンダリングはこの後にフィルムの設定が変わるので、描き始めるときに作る）
        if !self.wait_spec {
            let feats = self.features();
            self.start_spec(mode, feats);
            if mode == 1 {
                self.start_spec(2, feats);
            }
        }
        Ok(())
    }

    /// シーンが変わったあと: 前回から変わらなかったインスタンスを合わせた形状を裏で作り始める
    /// （動かし始めたオブジェクトだけを外す。前回が無ければ全部）
    fn schedule_merge(&mut self, prev_keys: Option<Vec<Vec<u8>>>) {
        let Some(f) = &self.frame else { return };
        if f.direct {
            self.merged = None;
            self.merged_in_use = false;
            self.job = None;
            self.last_job = None;
            return;
        }
        let cands: Vec<usize> = match prev_keys {
            None => (0..f.keys.len()).collect(),
            Some(prev) => {
                let mut count: HashMap<&[u8], usize> = HashMap::new();
                for k in &prev {
                    *count.entry(k.as_slice()).or_default() += 1;
                }
                (0..f.keys.len())
                    .filter(|&i| match count.get_mut(f.keys[i].as_slice()) {
                        Some(c) if *c > 0 => {
                            *c -= 1;
                            true
                        }
                        _ => false,
                    })
                    .collect()
            }
        };
        self.start_merge(cands);
    }

    /// 合わせた形状を裏のスレッドで作り始める（cands はシーンのインスタンス番号）
    fn start_merge(&mut self, mut cands: Vec<usize>) {
        /// 合わせた形状の三角形がこれを超え、しかも複製で 1.25 倍以上に増えるときは、複製されている形状を外す
        const SMALL: usize = 4_000_000;
        let Some(f) = &self.frame else { return };
        let gpu = &self.meshes;
        let mesh_of = |i: usize| f.ginsts[i].info[0] as usize;
        // 識別子の無い形状（毎回送られてくる）は中身が同じか分からないので入れない
        // 露光の間に動く物（段階 122）も入れない
        cands.retain(|&i| gpu[mesh_of(i)].key != 0 && gpu[mesh_of(i)].mot.is_none() && f.motion[i].is_empty());
        let placed: usize = cands.iter().map(|&i| gpu[mesh_of(i)].ntri).sum();
        let mut uses: HashMap<usize, usize> = HashMap::new();
        for &i in &cands {
            *uses.entry(mesh_of(i)).or_default() += 1;
        }
        let unique: usize = uses.keys().map(|&m| gpu[m].ntri).sum();
        if placed > SMALL && placed * 4 > unique * 5 {
            cands.retain(|&i| uses[&mesh_of(i)] == 1);
        }
        let members: Vec<Vec<u8>> = cands.iter().map(|&i| f.keys[i].clone()).collect();
        let sorted = sorted_keys(&members);
        if self.last_job.as_ref() == Some(&sorted) {
            return; // 同じものを作っている（作った・作れなかった）
        }
        let same_as_merged = self.merged.as_ref().is_some_and(|m| sorted_keys(&m.members) == sorted);
        self.last_job = Some(sorted);
        let placed: usize = cands.iter().map(|&i| gpu[mesh_of(i)].ntri).sum();
        // 1 つだけなら合わせても速くならない。BLAS 1 つに入りきらないものは合わせない
        if same_as_merged || cands.len() < 2 || placed >= (1 << 24) {
            return;
        }
        let items: Vec<(Buf, usize, [[f32; 4]; 3])> =
            cands.iter().map(|&i| (gpu[mesh_of(i)].buf.clone(), gpu[mesh_of(i)].ntri, f.ginsts[i].m)).collect();
        let input = SendBox((self.device.clone(), items));
        let handle = std::thread::spawn(move || {
            let input = input; // 包みごと持っていく（中身だけを取り込むと Send にならない）
            let (device, items) = &input.0;
            merge_geometry(device, items).map(SendBox)
        });
        // 前のものを作っている途中なら、終わるのを待たずに捨てる（スレッドは終われば消える）
        self.job = Some(MergeJob { members, handle });
    }

    /// 裏で作っていた合わせた形状ができていれば使う。シーンがしばらく変わっていなければ、
    /// 動いていたオブジェクトも含めて合わせ直す。並べ直しても絵は変わらないので累積は続ける
    fn poll_merge(&mut self) -> Result<()> {
        if self.job.as_ref().is_some_and(|j| j.handle.is_finished()) {
            let job = self.job.take().unwrap();
            match job.handle.join() {
                Ok(Ok(SendBox((buf, blas, table)))) => {
                    self.merged = Some(Merged { members: job.members, buf, blas, table });
                    let usable = self.frame.as_ref().is_some_and(|f| {
                        !f.direct && match_members(&self.merged.as_ref().unwrap().members, &f.keys).is_some()
                    });
                    if usable {
                        self.layout()?;
                    }
                }
                Ok(Err(e)) => eprintln!("合わせた形状を作れません: {e}"),
                Err(_) => eprintln!("合わせた形状を作るスレッドが落ちました"),
            }
        }
        const SETTLE: Duration = Duration::from_millis(500);
        if self.job.is_none() && self.n_loose > 0 && self.changed_at.elapsed() >= SETTLE {
            if let Some(f) = &self.frame {
                if !f.direct {
                    let all = (0..f.keys.len()).collect();
                    self.start_merge(all);
                }
            }
        }
        Ok(())
    }

    fn set_lens_front(&mut self, cam: &Camera) {
        let f = cam.lens_gpu.as_deref().map_or(&[][..], |g| &g.front[..]);
        if self.lens_front != f {
            self.lens_front = f.to_vec();
            self.lamp_dirty = true;
        }
    }

    /// 視点と画像の大きさを変える（ビューポート用）。変わったら累積をやり直して true を返す
    pub fn set_view(&mut self, cam: &Camera, width: u32, height: u32) -> Result<bool> {
        let (width, height) = (width.max(1), height.max(1));
        let mut u = self.uniforms;
        camera_uniforms(&mut u, cam, width, height);
        star_sigma(&mut u);
        kira_table(&mut u, &self.kira_lights);
        let gh_src = match &self.frame {
            Some(f) => view_light(&mut u, &f.glights[..self.uniforms.dims[3] as usize], self.gh_env, (width * height) as usize),
            None => Vec::new(),
        };
        self.set_lens_front(cam);
        let same_size = width as usize == self.width && height as usize == self.height;
        if same_size && bytes_of(std::slice::from_ref(&u)) == bytes_of(std::slice::from_ref(&self.uniforms)) {
            return Ok(false);
        }
        self.ghost = if gh_src.is_empty() && u.ph_n[3] == 0 { None } else { Some(GhostState { sources: new_buffer(&self.device, &gh_src)?, acc: None }) };
        self.uniforms = u;
        self.lamp_dirty = true;
        if !same_size {
            self.acc = new_acc(&self.device, (width * height) as usize, self.data_passes(), self.uniforms.pass[2])?;
            self.width = width as usize;
            self.height = height as usize;
        }
        self.reset();
        Ok(true)
    }

    fn data_passes(&self) -> bool {
        self.uniforms.pass[0] & 2 != 0
    }

    /// 全体（カメラの画像）のうち、左上 (x, y) から w × h の窓だけを描く（ボーダー描画）。
    /// 窓の外にはみ出す分は切り詰める。累積はやり直す
    pub fn set_window(&mut self, x: u32, y: u32, w: u32, h: u32) -> Result<()> {
        let (fw, fh) = (self.uniforms.win[2], self.uniforms.win[3]);
        let x = x.min(fw - 1);
        let y = y.min(fh - 1);
        let w = w.clamp(1, fw - x);
        let h = h.clamp(1, fh - y);
        self.uniforms.win[0] = x;
        self.uniforms.win[1] = y;
        self.uniforms.dims[0] = w;
        self.uniforms.dims[1] = h;
        self.lamp_dirty = true;
        if w as usize != self.width || h as usize != self.height {
            self.acc = new_acc(&self.device, (w * h) as usize, self.data_passes(), self.uniforms.pass[2])?;
            self.width = w as usize;
            self.height = h as usize;
        }
        self.reset();
        Ok(())
    }

    /// フィルムの設定（透過・データパス）を変える。累積はやり直す
    pub fn set_film(&mut self, film: &Film) -> Result<()> {
        let had = self.data_passes();
        let mut flags = 0;
        if film.transparent {
            flags |= 1;
        }
        if film.data_passes {
            flags |= 2;
        }
        self.uniforms.pass[0] = flags;
        let inv_depth = if film.mist_depth > 0.0 { 1.0 / film.mist_depth } else { 0.0 };
        self.uniforms.film = [film.mist_start, inv_depth, film.mist_falloff, film.alpha_threshold];
        if had != film.data_passes {
            self.acc = new_acc(&self.device, self.width * self.height, film.data_passes, self.uniforms.pass[2])?;
        }
        self.reset();
        Ok(())
    }

    /// 累積を捨てて最初のサンプルからやり直す
    pub fn reset(&mut self) {
        for b in &self.acc {
            unsafe { std::ptr::write_bytes(b.contents().as_ptr() as *mut u8, 0, b.length()) };
        }
        // ゴーストの累積は描き始めるときに大きさを合わせて作り直す
        if let Some(g) = self.ghost.as_mut() {
            g.acc = None;
        }
        self.samples_done = 0;
        self.sample_start = 0;
        self.ranges.clear();
        self.act = None;
    }

    pub fn samples_done(&self) -> u32 {
        self.samples_done
    }

    /// デノイズ（DEYES）に渡す、カメラの向き（前・右・上）とサンプル数
    pub fn denoise_view(&self) -> crate::denoise::View {
        let v = |a: [f32; 4]| normalize([a[0], a[1], a[2]]);
        let u = &self.uniforms;
        crate::denoise::View { axes: [v(u.cam_fwd), v(u.cam_right), v(u.cam_up)], spp: self.mean_samples() }
    }

    /// 画素あたりのサンプルの平均
    fn mean_samples(&self) -> f32 {
        if self.act.is_none() {
            return self.samples_done as f32;
        }
        let n = self.width * self.height;
        let c = unsafe { std::slice::from_raw_parts(self.acc[0].contents().as_ptr() as *const [f32; 4], n) };
        (c.iter().map(|c| c[3] as f64).sum::<f64>() / n.max(1) as f64) as f32
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// 最初から spp サンプル描いて結果を返す（CLI 用）
    pub fn render(&mut self, spp: u32, mut progress: impl FnMut(u32, u32)) -> Result<Output> {
        self.reset();
        self.render_more(spp, |done| progress(done, spp))?;
        Ok(self.read())
    }

    /// 今の累積に n サンプル足す。progress には累計のサンプル数が渡る
    /// 光子を飛ばすパイプライン（今の版と機能。できるまで待つ）
    fn photon_pipeline(&mut self) -> Result<Pipeline> {
        let mode = self.mode + 3;
        let feats = self.features();
        if let Some((_, _, p)) = self.spec.iter().find(|(m, f, _)| *m == mode && *f == feats) {
            return Ok(p.clone());
        }
        let p = make_pipeline(&self.device, &self.library, mode, Some(feats))?;
        self.spec.push((mode, feats, p.clone()));
        Ok(p)
    }

    /// 灯のボケ（段階 113）: 今の場面と視点で、灯の表と受け持ちの割合を作る
    fn lamp_prepare(&mut self) -> Result<()> {
        if !std::mem::take(&mut self.lamp_dirty) {
            return Ok(());
        }
        self.uniforms.lb = [0; 4];
        self.lamp_bufs = None;
        if self.lamp_off || std::env::var("BLENDRT_LAMP").is_ok_and(|v| v == "0") {
            return Ok(());
        }
        let Some((rays, src, alpha)) = lamp_sources(&self.lamps, &self.uniforms, &self.lens_front) else { return Ok(()) };
        let head = if self.uniforms.lens_info[0] > 0.0 { self.lens_front.len() } else { 0 };
        self.uniforms.lb = [rays, (src.len() - head) as u32, self.lamps.n_emit as u32, head as u32];
        if std::env::var_os("BLENDRT_VERBOSE").is_some() {
            eprintln!("灯のボケ: 光線を出す灯 {}（三角形と炎の数。まとまり {} つから）・1 サンプルの光線 {rays}", src.len() - head, self.lamps.groups.len());
        }
        self.lamp_bufs = Some((new_buffer(&self.device, &src)?, new_buffer(&self.device, &alpha)?));
        if self.ghost.is_none() {
            // フィルムに足す入れ物は、ゴーストと同じものを使う
            self.ghost = Some(GhostState { sources: new_buffer(&self.device, &[[0f32; 4]])?, acc: None });
        }
        Ok(())
    }

    /// 灯のボケを描くパイプライン（段階 113）
    fn lamp_pipeline(&mut self) -> Result<Pipeline> {
        self.side_pipeline(self.mode + 15)
    }

    /// レンズのゴーストを描くパイプライン（今の版と機能。できるまで待つ）
    fn ghost_pipeline(&mut self) -> Result<Pipeline> {
        self.side_pipeline(self.mode + 6)
    }

    fn side_pipeline(&mut self, mode: usize) -> Result<Pipeline> {
        let feats = self.features();
        if let Some((_, _, p)) = self.spec.iter().find(|(m, f, _)| *m == mode && *f == feats) {
            return Ok(p.clone());
        }
        let p = make_pipeline(&self.device, &self.library, mode, Some(feats))?;
        self.spec.push((mode, feats, p.clone()));
        Ok(p)
    }

    /// 障子越しの光の下見（段階 31）: セルごとの照度を GPU で見積もり、セルを選ぶ確率を「面積 ×（照度 + 平均の 5%）」に
    /// 作り直す。照度が 0 のセルも少しは選ぶので偏りは出ない（シェーダーは選んだ確率で割る）
    fn tl_prepare(&mut self) -> Result<()> {
        if self.tl_probed {
            return Ok(());
        }
        self.tl_probed = true;
        let n = self.uniforms.tl[0] as usize;
        if n == 0 || self.tl_areas.len() != n || self.scene_bufs.len() < 25 {
            return Ok(());
        }
        let mode = self.mode + 10;
        let feats = self.features();
        let pipe = match self.spec.iter().find(|(m, f, _)| *m == mode && *f == feats) {
            Some((_, _, p)) => p.clone(),
            None => {
                let p = make_pipeline(&self.device, &self.library, mode, Some(feats))?;
                self.spec.push((mode, feats, p.clone()));
                p
            }
        };
        let out = new_buffer(&self.device, &vec![0f32; n * self.uniforms.day[0].max(1) as usize])?;
        let cb = self.queue.commandBuffer().context("コマンドバッファを作れません")?;
        let enc = cb.computeCommandEncoder().context("エンコーダを作れません")?;
        enc.setComputePipelineState(&pipe);
        unsafe {
            set_uniforms(&enc, &self.uniforms);
            enc.setAccelerationStructure_atBufferIndex(self.accel.as_deref(), 1);
            enc.setBytes_length_atIndex(NonNull::from(&self.table).cast(), std::mem::size_of::<SceneTable>(), 2);
            enc.setBuffer_offset_atIndex(Some(&out), 0, 9);
        }
        self.use_scene_resources(&enc);
        enc.dispatchThreads_threadsPerThreadgroup(MTLSize { width: n, height: 1, depth: 1 }, MTLSize { width: 64, height: 1, depth: 1 });
        enc.endEncoding();
        cb.commit();
        cb.waitUntilCompleted();
        check_cb(&cb)?;
        // 一日を一度に描くとき（段階 92）は時刻ごとの照度なので、時刻ごとの平均で割ってから足す（そろえないと、明るい時刻に
        // 日の当たるセルばかりを選ぶ）
        let nt = self.uniforms.day[0].max(1) as usize;
        let raw = unsafe { std::slice::from_raw_parts(out.contents().as_ptr() as *const f32, n * nt) };
        let area: f64 = self.tl_areas.iter().sum();
        let day: Vec<f32> = if self.uniforms.day[0] > 0 {
            let m: Vec<f64> = (0..nt).map(|k| (0..n).map(|i| self.tl_areas[i] * raw[i * nt + k].max(0.0) as f64).sum::<f64>() / area.max(1e-30)).collect();
            (0..n).map(|i| (0..nt).filter(|&k| m[k] > 0.0).map(|k| (raw[i * nt + k].max(0.0) as f64 / m[k]) as f32).sum()).collect()
        } else {
            Vec::new()
        };
        let e = if day.is_empty() { raw } else { &day[..] };
        let mean = self.tl_areas.iter().zip(e).map(|(&a, &v)| a * v.max(0.0) as f64).sum::<f64>() / area.max(1e-30);
        if !mean.is_finite() || mean <= 0.0 {
            return Ok(()); // 光が届いていない: 面積で選ぶまま
        }
        let w: Vec<f64> = self.tl_areas.iter().zip(e).map(|(&a, &v)| a * (v.max(0.0) as f64 + 0.05 * mean)).collect();
        let total: f64 = w.iter().sum();
        // セル（v2.w が選ぶ確率）と累積をその場で書き換える（描く前なので GPU はまだ読んでいない）
        let cells = unsafe { std::slice::from_raw_parts_mut(self.scene_bufs[22].contents().as_ptr() as *mut [[f32; 4]; 3], n) };
        let cdf = unsafe { std::slice::from_raw_parts_mut(self.scene_bufs[23].contents().as_ptr() as *mut f32, n + 1) };
        let mut acc = 0f64;
        cdf[0] = 0.0;
        for i in 0..n {
            let p = w[i] / total;
            acc += p;
            cells[i][2][3] = p as f32;
            cdf[i + 1] = acc as f32;
        }
        cdf[n] = 1.0;
        if std::env::var_os("BLENDRT_VERBOSE").is_some() {
            let lit = e.iter().filter(|&&v| v as f64 > mean).count();
            eprintln!("障子越しの光: セル {n} 個、平均の照度 {mean:.3}、平均より明るいセル {lit} 個");
        }
        Ok(())
    }

    /// 光子の表を空にするパイプライン
    fn photon_clear_pipeline(&mut self) -> Result<Pipeline> {
        if let Some(p) = &self.ph_clear {
            return Ok(p.clone());
        }
        let f = self.library.newFunctionWithName(&NSString::from_str("photon_clear")).context("photon_clear 関数がありません")?;
        let p = self
            .device
            .newComputePipelineStateWithFunction_error(&f)
            .map_err(|e| anyhow!("パイプライン作成に失敗: {}", e.localizedDescription()))?;
        self.ph_clear = Some(p.clone());
        Ok(p)
    }

    /// 光子の表を作り、最初の半径がまだなら 1 回光子を飛ばして置いた広がりから決める
    fn photon_prepare(&mut self, photon: &Pipeline, clear: &Pipeline) -> Result<()> {
        let Some(ph) = self.photon.as_mut() else { return Ok(()) };
        if ph.map.is_none() {
            let cap = ph.n as usize;
            let h = photon_cells(ph.n);
            let tags = if self.uniforms.day[0] > 0 { 2 * cap + crate::day::DAY_MAX } else { 0 };
            let opts = MTLResourceOptions::StorageModeShared;
            let map = self.device.newBufferWithLength_options(cap.max(1) * PHOTON_BYTES, opts).context("光子の表を作れません")?;
            let heads = self.device.newBufferWithLength_options((h + 1 + tags) * 4, opts).context("光子のハッシュの表を作れません")?;
            ph.map = Some((map, heads, h as u32 - 1));
        }
        if ph.r0_2 > 0.0 {
            return Ok(());
        }
        let (map, heads, _) = ph.map.clone().unwrap();
        let n = ph.n;
        let mut u = self.uniforms;
        u.dims[2] = 0x4000_0000;
        u.ph_i = [n, 0, 0, n];
        let cb = self.queue.commandBuffer().context("コマンドバッファを作れません")?;
        let enc = cb.computeCommandEncoder().context("エンコーダを作れません")?;
        self.bind_photon(&enc, &u, Some((&map, &heads)));
        enc.setComputePipelineState(clear);
        enc.dispatchThreads_threadsPerThreadgroup(MTLSize { width: 2, height: 1, depth: 1 }, MTLSize { width: 2, height: 1, depth: 1 });
        enc.setComputePipelineState(photon);
        enc.dispatchThreads_threadsPerThreadgroup(MTLSize { width: n as usize, height: 1, depth: 1 }, MTLSize { width: 64, height: 1, depth: 1 });
        enc.endEncoding();
        cb.commit();
        cb.waitUntilCompleted();
        check_cb(&cb)?;
        let count = unsafe { *(heads.contents().as_ptr() as *const u32) }.min(n) as usize;
        let pos: Vec<[f32; 3]> = (0..count)
            .map(|i| unsafe { *((map.contents().as_ptr() as *const u8).add(i * PHOTON_BYTES) as *const [f32; 3]) })
            .collect();
        let ph = self.photon.as_mut().unwrap();
        ph.r0_2 = match u.day[0] {
            0 => photon_r0_2(&pos, ph.bound, ph.radius_scale),
            // 一日を一度に描くとき（段階 95）: 時刻ごとに、その時刻に使う光子だけで半径を決める。
            // 表の升は一番大きい半径に合わせる（桁ちがいに大きい時刻があると遅くなるので、相乗平均の 3 倍まで）
            k => {
                let tag = |i: usize| unsafe { *(heads.contents().as_ptr() as *const u32).add(u.day[1] as usize + 2 * i) };
                let tags: Vec<u32> = (0..count).map(tag).collect();
                let r2: Vec<f32> = (1..=k)
                    .into_par_iter()
                    .map(|g| {
                        let p: Vec<[f32; 3]> = pos.iter().zip(&tags).filter(|(_, t)| **t == g || **t == 0 || **t > k).map(|(p, _)| *p).collect();
                        photon_r0_2(&p, ph.bound, ph.radius_scale)
                    })
                    .collect();
                let mean = (r2.iter().map(|v| v.ln()).sum::<f32>() / k as f32).exp();
                let max = r2.iter().fold(0.0f32, |a, &b| a.max(b)).min(9.0 * mean);
                for (j, v) in r2.iter().enumerate() {
                    unsafe { *(heads.contents().as_ptr() as *mut f32).add(u.day[2] as usize + j) = v.min(max) / max };
                }
                max
            }
        };
        if std::env::var_os("BLENDRT_VERBOSE").is_some() {
            eprintln!(
                "光子: 1 パス {} 個のうち {} 個が拡散面に届いた・的 {} 個・光源 {} 個・最初の半径 {:.4} m",
                ph.n,
                count,
                ph.n_targets,
                ph.n_sources,
                ph.r0_2.sqrt()
            );
        }
        Ok(())
    }

    /// エンコーダに光子のバッファ（9 光子の表, 10 ハッシュの表, 11 的, 12 光源）と定数をつなぐ
    fn bind_photon(&self, enc: &ProtocolObject<dyn MTLComputeCommandEncoder>, u: &Uniforms, map: Option<(&Buf, &Buf)>) {
        unsafe {
            set_uniforms(enc, u);
            enc.setAccelerationStructure_atBufferIndex(self.accel.as_deref(), 1);
            enc.setBytes_length_atIndex(NonNull::from(&self.table).cast(), std::mem::size_of::<SceneTable>(), 2);
            let (m, h) = map.unwrap_or((&self.ph_dummy, &self.ph_dummy));
            enc.setBuffer_offset_atIndex(Some(m), 0, 9);
            enc.setBuffer_offset_atIndex(Some(h), 0, 10);
            enc.setBuffer_offset_atIndex(Some(&self.ph_dummy), 0, 13);
            match &self.photon {
                Some(p) => {
                    enc.setBuffer_offset_atIndex(Some(&p.targets), 0, 11);
                    enc.setBuffer_offset_atIndex(Some(&p.sources), 0, 12);
                }
                None => {
                    enc.setBuffer_offset_atIndex(Some(&self.ph_dummy), 0, 11);
                    enc.setBuffer_offset_atIndex(Some(&self.ph_dummy), 0, 12);
                }
            }
        }
        self.use_scene_resources(enc);
    }

    /// 場所で変わるボリュームの上限の升目（段階 81）: 升目の 1 辺を VOL_MAJ_SUB に分けた格子の点で係数を GPU で求め、
    /// 升目ごとに（その升目の角と中の格子の点の）（最大 + となりとの差の最大）× 余裕 + 床 を上限、最小 × 0.9 を下限の見積もりにする
    fn vol_majorants(&mut self, grids: &[GVolGrid], sun: Option<[f32; 3]>) -> Result<()> {
        let t0 = Instant::now();
        if self.vmaj_pipe.is_none() {
            self.vmaj_pipe = Some(make_pipeline(&self.device, &self.library, 14, None)?);
        }
        let pipe = self.vmaj_pipe.clone().unwrap();
        let k = VOL_MAJ_SUB;
        let mut jobs = Vec::with_capacity(grids.len());
        let mut total = 0usize;
        for (i, g) in grids.iter().enumerate() {
            let n = [g.dims[0] * k + 1, g.dims[1] * k + 1, g.dims[2] * k + 1];
            jobs.push(VolMajJob { grid: i as u32, n, k, off: total as u32, pad: [0; 2] });
            total += (n[0] * n[1] * n[2]) as usize;
        }
        let out = new_buffer(&self.device, &vec![0f32; total.max(1)])?;
        let cb = self.queue.commandBuffer().context("コマンドバッファを作れません")?;
        let enc = cb.computeCommandEncoder().context("エンコーダを作れません")?;
        enc.setComputePipelineState(&pipe);
        unsafe {
            set_uniforms(&enc, &self.uniforms);
            enc.setBytes_length_atIndex(NonNull::from(&self.table).cast(), std::mem::size_of::<SceneTable>(), 2);
            enc.setBuffer_offset_atIndex(Some(&out), 0, 4);
        }
        self.use_scene_resources(&enc);
        for j in &jobs {
            unsafe { enc.setBytes_length_atIndex(NonNull::from(j).cast(), std::mem::size_of::<VolMajJob>(), 3) };
            let n = (j.n[0] * j.n[1] * j.n[2]) as usize;
            enc.dispatchThreads_threadsPerThreadgroup(MTLSize { width: n, height: 1, depth: 1 }, MTLSize { width: 64, height: 1, depth: 1 });
        }
        enc.endEncoding();
        cb.commit();
        cb.waitUntilCompleted();
        check_cb(&cb)?;
        let v = unsafe { std::slice::from_raw_parts(out.contents().as_ptr() as *const f32, total) };
        let mut maj: Vec<[f32; 2]> = Vec::new();
        let mut majf: Vec<f32> = Vec::new();
        let mut sunt: Vec<f32> = Vec::new();
        let mut sun_off: Vec<f32> = Vec::new();
        for (g, j) in grids.iter().zip(&jobs) {
            let [nx, ny, nz] = j.n.map(|x| x as usize);
            let d = g.dims.map(|x| x as usize);
            let ku = k as usize;
            let fine = g.inv[3] as usize;
            let kf = ku / fine;   // 細かい升目 1 辺の格子の間の数
            let lat = &v[j.off as usize..];
            let at = |x: usize, y: usize, z: usize| lat[(z * ny + y) * nx + x];
            // 格子の点の範囲（両端を含む）の（最大 + となりとの差の最大, 最小）。差は範囲の外のとなりも見る
            let range = |x0: usize, y0: usize, z0: usize, n: usize| {
                let (mut m, mut mn, mut df) = (0f32, f32::INFINITY, 0f32);
                for z in z0..=z0 + n {
                    for y in y0..=y0 + n {
                        for x in x0..=x0 + n {
                            let v = at(x, y, z);
                            m = m.max(v);
                            mn = mn.min(v);
                            if x + 1 < nx {
                                df = df.max((at(x + 1, y, z) - v).abs());
                            }
                            if y + 1 < ny {
                                df = df.max((at(x, y + 1, z) - v).abs());
                            }
                            if z + 1 < nz {
                                df = df.max((at(x, y, z + 1) - v).abs());
                            }
                        }
                    }
                }
                (m + df, mn)
            };
            let mut cells = vec![[0f32; 2]; d[0] * d[1] * d[2]];
            for cz in 0..d[2] {
                for cy in 0..d[1] {
                    for cx in 0..d[0] {
                        let (m, mn) = range(cx * ku, cy * ku, cz * ku, ku);
                        // 下限（比の残りのトラッキングの見積もり）は、格子の点の最小を少し控えめに
                        cells[(cz * d[1] + cy) * d[0] + cx] = [m, (mn * 0.9).max(0.0)];
                    }
                }
            }
            let gmax = cells.iter().map(|c| c[0]).fold(0f32, f32::max);
            // 上限 = 値 × 余裕 + 床。床は格子の点がどれも 0 の升目（段階 83 から）には足さない
            let hi_of = |m: f32| if m > 0.0 { (m * VOL_MAJ_MARGIN + gmax * VOL_MAJ_FLOOR).min(3.0e38) } else { 0.0 };
            let base = maj.len();
            maj.extend(cells.iter().map(|&[m, mn]| {
                let hi = hi_of(m);
                [hi, mn.min(hi)]
            }));
            // 細かい上限（升目の上限を超えない）
            let fd = [d[0] * fine, d[1] * fine, d[2] * fine];
            let fbase = majf.len();
            majf.resize(fbase + fd[0] * fd[1] * fd[2], 0.0);
            for fz in 0..fd[2] {
                for fy in 0..fd[1] {
                    for fx in 0..fd[0] {
                        let (m, _) = range(fx * kf, fy * kf, fz * kf, kf);
                        let c = maj[base + ((fz / fine) * d[1] + fy / fine) * d[0] + fx / fine][0];
                        majf[fbase + (fz * fd[1] + fy) * fd[0] + fx] = hi_of(m).min(c);
                    }
                }
            }
            // 太陽までの透過率（段階 84）: 升目の角ごとに、格子の点の係数を 2 目ずつたどって箱の外まで光学的厚さを足す。
            // 箱の中のこのボリュームだけを見たおおよその値（ほかの物の影は数えない）で、点を選ぶ重みにだけ使う
            match sun {
                Some(sd) => {
                    sun_off.push(sunt.len() as f32);
                    let lat_at = |r: [f32; 3]| {
                        // 格子の単位の位置で三重線形補間
                        let c = [0, 1, 2].map(|a| r[a].clamp(0.0, [nx, ny, nz][a] as f32 - 1.0001));
                        let i = c.map(|x| x.floor() as usize);
                        let f = [c[0] - i[0] as f32, c[1] - i[1] as f32, c[2] - i[2] as f32];
                        let mut s = 0.0;
                        for dz in 0..2 {
                            for dy in 0..2 {
                                for dx in 0..2 {
                                    let w = (if dx == 1 { f[0] } else { 1.0 - f[0] })
                                        * (if dy == 1 { f[1] } else { 1.0 - f[1] })
                                        * (if dz == 1 { f[2] } else { 1.0 - f[2] });
                                    s += w * at(i[0] + dx, i[1] + dy, i[2] + dz);
                                }
                            }
                        }
                        s
                    };
                    // 格子の単位での向きと、1 歩（格子 2 目）のワールドの長さ
                    let sc = [0, 1, 2].map(|a| g.inv[a] * ku as f32);
                    let v = [sd[0] * sc[0], sd[1] * sc[1], sd[2] * sc[2]];
                    let vm = v.iter().fold(0f32, |m, x| m.max(x.abs())).max(1e-12);
                    let dl = 2.0 / vm;   // ワールドの長さ
                    let vs = [v[0] * dl, v[1] * dl, v[2] * dl];
                    let lim = [(nx - 1) as f32, (ny - 1) as f32, (nz - 1) as f32];
                    for cz in 0..=d[2] {
                        for cy in 0..=d[1] {
                            for cx in 0..=d[0] {
                                let mut r = [(cx * ku) as f32, (cy * ku) as f32, (cz * ku) as f32];
                                let mut tau = 0.0;
                                // 半歩ずらした所から
                                for a in 0..3 {
                                    r[a] += vs[a] * 0.5;
                                }
                                for _ in 0..4096 {
                                    if (0..3).any(|a| r[a] < 0.0 || r[a] > lim[a]) {
                                        break;
                                    }
                                    tau += lat_at(r) * dl;
                                    for a in 0..3 {
                                        r[a] += vs[a];
                                    }
                                }
                                sunt.push((-tau).exp());
                            }
                        }
                    }
                }
                None => sun_off.push(-1.0),
            }
        }
        let b = new_buffer(&self.device, &maj)?;
        self.table.ptrs[38] = b.gpuAddress();
        self.scene_bufs.push(b);
        let bf = new_buffer(&self.device, &majf)?;
        self.table.ptrs[39] = bf.gpuAddress();
        self.scene_bufs.push(bf);
        // 太陽までの透過率の表の先頭は、升目の lo.w に入れ直す
        let mut gs = grids.to_vec();
        for (g, o) in gs.iter_mut().zip(&sun_off) {
            g.lo[3] = *o;
        }
        let gb = new_buffer(&self.device, &gs)?;
        self.table.ptrs[37] = gb.gpuAddress();
        self.scene_bufs.push(gb);
        let sb = new_buffer(&self.device, if sunt.is_empty() { &[0f32][..] } else { &sunt })?;
        self.table.ptrs[40] = sb.gpuAddress();
        self.scene_bufs.push(sb);
        if std::env::var_os("BLENDRT_VERBOSE").is_some() {
            // 格子の点の係数の平均と、升目の上限の平均（上限が平均よりずっと大きいほど、仮の衝突が無駄になる）
            let lm = v.iter().sum::<f32>() / v.len().max(1) as f32;
            let mean = maj.iter().map(|m| m[0]).sum::<f32>() / maj.len().max(1) as f32;
            let fmean = majf.iter().sum::<f32>() / majf.len().max(1) as f32;
            eprintln!(
                "ボリュームの上限の升目: {} 個、升目 {} 個、格子の点 {} 個（{:.3} 秒）。係数の平均 {lm:.3}、上限の平均 {mean:.3}、細かい上限の平均 {fmean:.3}",
                grids.len(),
                maj.len(),
                total,
                t0.elapsed().as_secs_f64()
            );
        }
        Ok(())
    }

    /// シェーダーがアドレスで読むバッファと、インスタンス AS から辿る BLAS を使うと宣言する
    fn use_scene_resources(&self, enc: &ProtocolObject<dyn MTLComputeCommandEncoder>) {
        let mut res: Vec<NonNull<ProtocolObject<dyn MTLResource>>> = Vec::with_capacity(self.scene_bufs.len() + self.meshes.len() * 2);
        for b in self.scene_bufs.iter().chain(self.kiri_buf.iter().map(|k| &k.0)).chain(self.skypol_buf.iter().map(|k| &k.0)) {
            res.push(NonNull::from(ProtocolObject::<dyn MTLResource>::from_ref(&**b)));
        }
        for m in &self.meshes {
            res.push(NonNull::from(ProtocolObject::<dyn MTLResource>::from_ref(&*m.buf)));
            res.push(NonNull::from(ProtocolObject::<dyn MTLResource>::from_ref(&*m.blas)));
            if let Some(b) = &m.mot {
                res.push(NonNull::from(ProtocolObject::<dyn MTLResource>::from_ref(&**b)));
            }
        }
        if let Some(m) = self.merged.as_ref().filter(|_| self.merged_in_use) {
            res.push(NonNull::from(ProtocolObject::<dyn MTLResource>::from_ref(&*m.buf)));
            res.push(NonNull::from(ProtocolObject::<dyn MTLResource>::from_ref(&*m.blas)));
        }
        unsafe {
            enc.useResources_count_usage(NonNull::new(res.as_mut_ptr()).unwrap(), res.len(), MTLResourceUsage::Read);
            if let Some(b) = &self.hit_buf {
                enc.useResource_usage(ProtocolObject::<dyn MTLResource>::from_ref(&**b), MTLResourceUsage::Read | MTLResourceUsage::Write);
            }
        }
    }

    pub fn render_more(&mut self, n: u32, mut progress: impl FnMut(u32)) -> Result<()> {
        const CHUNK: u32 = 8;
        self.poll_merge()?;
        self.lamp_prepare()?;
        let pipeline = self.current_pipeline()?;
        // コースティクスの光子（段階 22）: サンプルごとに表を空にして光子を飛ばしてから描く
        let ph_pipes = if self.photon.is_some() {
            let p = self.photon_pipeline()?;
            let c = self.photon_clear_pipeline()?;
            self.photon_prepare(&p, &c)?;
            Some((p, c))
        } else {
            None
        };
        if let Some(ph) = self.photon.as_mut() {
            kz_extend(&mut ph.shrink, (self.sample_start.wrapping_add(self.samples_done) + n) as usize);
        }
        let ph_map = self.photon.as_ref().and_then(|p| p.map.clone());
        self.tl_prepare()?;
        // レンズのゴースト（段階 23）: サンプルごとに光源から光線を飛ばしてフィルムに足す
        let gh_pipe = if self.ghost.is_some() && self.uniforms.gh_i[0] > 0 { Some(self.ghost_pipeline()?) } else { None };
        let lb_pipe = if self.lamp_bufs.is_some() { Some(self.lamp_pipeline()?) } else { None };
        let npx = self.width * self.height;
        let gh_bufs = match self.ghost.as_mut() {
            Some(g) => {
                if g.acc.as_ref().is_none_or(|b| b.length() < npx * 16) {
                    g.acc = Some(new_buffer(&self.device, &vec![[0f32; 4]; npx.max(1)])?);
                }
                Some((g.acc.clone().unwrap(), g.sources.clone()))
            }
            None => None,
        };
        // 向きの学習（段階 43）
        let gd_pipe = if self.uniforms.gd[0] > 0.0 {
            if self.guide.is_none() {
                let n = GUIDE_SLOTS * GUIDE_STRIDE;
                self.guide = Some([
                    new_buffer(&self.device, &vec![0u32; GUIDE_SLOTS])?,
                    new_buffer(&self.device, &vec![0f32; n])?,
                    new_buffer(&self.device, &vec![0f32; n])?,
                ]);
            }
            Some(self.pipeline(GUIDE_MODE)?)
        } else {
            None
        };
        let base = self.samples_done;
        let spp = n;
        let tg = MTLSize { width: 8, height: 8, depth: 1 };
        let grid = match &self.act {
            Some((_, n)) => {
                let c = act_columns(*n);
                MTLSize { width: 8 * c, height: 8 * n.div_ceil(c), depth: 1 }
            }
            None => MTLSize { width: self.width, height: self.height, depth: 1 },
        };
        let mut pending: Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>> = None;
        let mut s = 0;
        while s < spp {
            let n = CHUNK.min(self.chunk).min(spp - s);
            let cb = self.queue.commandBuffer().context("コマンドバッファを作れません")?;
            let enc = cb.computeCommandEncoder().context("エンコーダを作れません")?;
            enc.setComputePipelineState(&pipeline);
            self.bind_photon(&enc, &self.uniforms, ph_map.as_ref().map(|(m, h, _)| (m, h)));
            unsafe {
                for (i, b) in self.acc.iter().enumerate() {
                    enc.setBuffer_offset_atIndex(Some(b), 0, 3 + i);
                }
                for i in 0..3 {
                    enc.setBuffer_offset_atIndex(Some(self.guide.as_ref().map_or(&self.ph_dummy, |g| &g[i])), 0, 15 + i);
                }
                if let Some((a, src)) = &gh_bufs {
                    enc.setBuffer_offset_atIndex(Some(a), 0, 13);
                    enc.setBuffer_offset_atIndex(Some(src), 0, 14);
                }
                enc.setBuffer_offset_atIndex(Some(self.lamp_bufs.as_ref().map_or(&self.ph_dummy, |b| &b.1)), 0, 18);
                enc.setBuffer_offset_atIndex(Some(self.act.as_ref().map_or(&self.ph_dummy, |b| &b.0)), 0, 19);
            }
            let mut k = 0;
            while k < n {
                let mut u = self.uniforms;
                // 乱数と光子の半径は絵を通した番号で、向きの学習はこの累積で何番目かで決める（学習の表は分けた描画ごとに作る）
                let i = base + s + k;
                u.dims[2] = self.sample_start.wrapping_add(i);
                // 1 回の呼び出しで続けて描くサンプルの数（段階 52。パスが終わった席で、すぐ次のサンプルを始める）。光子は
                // サンプルごとに飛ばし直すので 1 つずつ、向きの学習は表を作り直す所で区切る
                let mut m = if ph_pipes.is_some() { 1 } else { n - k };
                if gd_pipe.is_some() && i < GUIDE_TRAIN {
                    // 下の learn は CHUNK ごとに決めるので、その境でも区切る（何サンプルずつ頼まれても、同じサンプルで学習する）
                    m = m.min((i + 1).next_power_of_two() - i).min(CHUNK - i % CHUNK);
                }
                u.tl[3] = m;
                k += m;
                if let Some(gp) = &gd_pipe {
                    // 最初に表を空にし、サンプルの数が 2 の累乗になるたびに、積んだ分から選ぶ表を作り直す
                    if i == 0 || (i.is_power_of_two() && i <= GUIDE_TRAIN) {
                        u.gd_i[3] = (i == 0) as u32;
                        set_uniforms(&enc, &u);
                        enc.setComputePipelineState(gp);
                        enc.dispatchThreads_threadsPerThreadgroup(
                            MTLSize { width: GUIDE_SLOTS, height: 1, depth: 1 },
                            MTLSize { width: 32, height: 1, depth: 1 },
                        );
                        enc.setComputePipelineState(&pipeline);
                    }
                    let learn = i < GUIDE_WARMUP || (i < GUIDE_TRAIN && i / CHUNK % 4 == 0);
                    u.gd_i = [GUIDE_SLOTS as u32 - 1, learn as u32, (i > 0) as u32, 0];
                }
                if let (Some((pp, cp)), Some(ph), Some((_, _, mask))) = (&ph_pipes, &self.photon, &ph_map) {
                    let r2 = ph.r0_2 * ph.shrink[u.dims[2] as usize];
                    let r = r2.sqrt();
                    u.ph[0] = r;
                    u.ph[1] = 0.5 / r;
                    u.ph[2] = 1.0 / (std::f32::consts::PI * r2);
                    u.ph_i = [ph.n, *mask, 1, ph.n];
                    set_uniforms(&enc, &u);
                    enc.setComputePipelineState(cp);
                    enc.dispatchThreads_threadsPerThreadgroup(
                        MTLSize { width: *mask as usize + 2, height: 1, depth: 1 },
                        MTLSize { width: 256, height: 1, depth: 1 },
                    );
                    enc.setComputePipelineState(pp);
                    enc.dispatchThreads_threadsPerThreadgroup(
                        MTLSize { width: ph.n as usize, height: 1, depth: 1 },
                        MTLSize { width: 64, height: 1, depth: 1 },
                    );
                    enc.setComputePipelineState(&pipeline);
                } else {
                    set_uniforms(&enc, &u);
                }
                enc.dispatchThreads_threadsPerThreadgroup(grid, tg);
                if let Some(gp) = &gh_pipe {
                    enc.setComputePipelineState(gp);
                    for j in 0..m {
                        let mut u = u;
                        u.dims[2] += j;
                        set_uniforms(&enc, &u);
                        enc.dispatchThreads_threadsPerThreadgroup(
                            MTLSize { width: u.gh_i[0] as usize, height: 1, depth: 1 },
                            MTLSize { width: 64, height: 1, depth: 1 },
                        );
                    }
                    enc.setComputePipelineState(&pipeline);
                }
                if let (Some(lp), Some((src, _)), Some((_, gsrc))) = (&lb_pipe, &self.lamp_bufs, &gh_bufs) {
                    enc.setComputePipelineState(lp);
                    unsafe { enc.setBuffer_offset_atIndex(Some(src), 0, 14) };
                    for j in 0..m {
                        let mut u = u;
                        u.dims[2] += j;
                        set_uniforms(&enc, &u);
                        enc.dispatchThreads_threadsPerThreadgroup(
                            MTLSize { width: u.lb[0] as usize, height: 1, depth: 1 },
                            MTLSize { width: 64, height: 1, depth: 1 },
                        );
                    }
                    unsafe { enc.setBuffer_offset_atIndex(Some(gsrc), 0, 14) };
                    enc.setComputePipelineState(&pipeline);
                }
            }
            enc.endEncoding();
            cb.commit();
            if let Some(p) = pending.take() {
                p.waitUntilCompleted();
                check_cb(&p)?;
            }
            pending = Some(cb);
            s += n;
            self.samples_done = base + s;
            progress(base + s);
        }
        if let Some(p) = pending.take() {
            p.waitUntilCompleted();
            check_cb(&p)?;
        }
        if let Some(g) = self.guide.as_ref().filter(|_| std::env::var_os("BLENDRT_VERBOSE").is_some()) {
            let keys = unsafe { std::slice::from_raw_parts(g[0].contents().as_ptr() as *const u32, GUIDE_SLOTS) };
            eprintln!("向きの学習: 升目 {} / {GUIDE_SLOTS}", keys.iter().filter(|&&k| k != 0).count());
        }
        Ok(())
    }

    /// ポジフィルム（段階 115）の設定。デノイズと効果の後に `develop` をかける
    pub fn film(&self) -> crate::film::Setup {
        self.film
    }

    /// 夜の目（段階 37）の設定。使わなければ None
    pub fn night_eye(&self) -> Option<crate::effects::NightEye> {
        let e = &self.uniforms.eye;
        (e[0] > 0.0).then(|| crate::effects::NightEye {
            strength: e[0],
            blue: e[1],
            blur: e[2],
            px_per_deg: 1f32.to_radians() / pixel_angle(&self.uniforms),
        })
    }

    /// start 番から n 個のサンプルを累積に足す（段階 86）。番号は続いていなくてよい。progress には累積に入っている数が渡る
    pub fn render_range(&mut self, start: u32, n: u32, progress: impl FnMut(u32)) -> Result<()> {
        self.sample_start = start.wrapping_sub(self.samples_done);
        self.render_more(n, progress)?;
        self.ranges.push((start, n));
        crate::part::join(&mut self.ranges);
        Ok(())
    }

    fn data_planes(&self) -> usize {
        if self.data_passes() { 4 } else { 0 }
    }

    /// 途中結果に入る面の数
    pub fn planes(&mut self) -> usize {
        // 灯のボケ（段階 113）の面があるかは、灯の準備をして初めて決まる
        if let Err(e) = self.lamp_prepare() {
            eprintln!("灯のボケの準備に失敗: {e}");
        }
        4 + self.ghost.is_some() as usize + self.data_planes() + self.uniforms.pass[2] as usize
    }

    /// 今の累積（サンプルの和。render_range で描いたもの）を途中結果にする（段階 86）。key と警告の数は呼ぶ側が入れる
    pub fn part(&self, key: u64, warnings: u32) -> crate::part::Part {
        let npx = self.width * self.height;
        let get = |b: &Buf| unsafe { std::slice::from_raw_parts(b.contents().as_ptr() as *const [f32; 4], npx) }.to_vec();
        let mut planes: Vec<_> = self.acc[..4].iter().map(get).collect();
        if let Some(g) = &self.ghost {
            planes.push(g.acc.as_ref().map_or_else(|| vec![[0f32; 4]; npx], get));
        }
        // データパスとライトグループ（段階 87）。位置とインデックスは 0 番のサンプルだけが書くので、これも足すだけでよい
        for (b, n) in [(&self.acc[4], self.data_planes()), (&self.acc[5], self.uniforms.pass[2] as usize)] {
            let v = unsafe { std::slice::from_raw_parts(b.contents().as_ptr() as *const [f32; 4], n * npx) };
            planes.extend(v.chunks_exact(npx).map(|p| p.to_vec()));
        }
        crate::part::Part {
            width: self.width as u32,
            height: self.height as u32,
            key,
            warnings,
            ranges: self.ranges.clone(),
            planes,
        }
    }

    /// 途中結果を累積に入れる（段階 86）。このあと read で、描いたときと同じように読める
    pub fn load_part(&mut self, p: &crate::part::Part) -> Result<()> {
        let npx = self.width * self.height;
        let want = self.planes();
        if (p.width as usize, p.height as usize) != (self.width, self.height) || p.planes.len() != want {
            anyhow::bail!("途中結果の大きさか面の数が、この場面と合いません");
        }
        self.reset();
        for (b, v) in self.acc[..4].iter().zip(&p.planes) {
            unsafe { std::ptr::copy_nonoverlapping(v.as_ptr(), b.contents().as_ptr() as *mut [f32; 4], npx) };
        }
        if let Some(g) = self.ghost.as_mut() {
            g.acc = Some(new_buffer(&self.device, &p.planes[4])?);
        }
        let rest = &p.planes[4 + self.ghost.is_some() as usize..];
        let (data, groups) = rest.split_at(self.data_planes());
        for (b, ps) in [(&self.acc[4], data), (&self.acc[5], groups)] {
            for (i, v) in ps.iter().enumerate() {
                unsafe { std::ptr::copy_nonoverlapping(v.as_ptr(), (b.contents().as_ptr() as *mut [f32; 4]).add(i * npx), npx) };
            }
        }
        self.samples_done = p.samples();
        self.ranges = p.ranges.clone();
        Ok(())
    }

    /// きれいになった升目を飛ばす版のシェーダーを使うか（段階 129）。描き始める前に決める
    pub fn set_adaptive(&mut self, on: bool) {
        self.adapt_on = on;
        self.act = None;
    }

    /// このあとは、渡した 8×8 の升目（x, y）だけを描く（段階 129。reset で全部に戻る）
    pub fn set_active(&mut self, tiles: &[(u32, u32)]) -> Result<()> {
        anyhow::ensure!(self.adapt_on, "set_adaptive を呼んでいません");
        let mut v = vec![tiles.len() as u32, act_columns(tiles.len()) as u32];
        v.extend(tiles.iter().map(|t| t.0 | t.1 << 16));
        self.act = Some((new_buffer(&self.device, &v)?, tiles.len()));
        Ok(())
    }

    /// 今の累積の和（段階 129）。色には、別に足す光（ゴースト・灯のボケなど）も入れる。全部のサンプルを描いた画素でだけ正しい
    pub fn sums(&self) -> crate::adaptive::Sums {
        let npx = self.width * self.height;
        let view = |b: &Buf| unsafe { std::slice::from_raw_parts(b.contents().as_ptr() as *const [f32; 4], npx) };
        let mut color = view(&self.acc[0]).to_vec();
        if let Some(g) = self.ghost.as_ref().and_then(|g| g.acc.as_ref()) {
            let gh = view(g);
            let near = self.near_splat(gh);
            color.iter_mut().zip(gh).for_each(|(c, v)| (0..3).for_each(|k| c[k] += v[k] + near[k]));
        }
        let aux = view(&self.acc[3]);
        let keep = if aux.iter().any(|a| a[3] != 0.0) { aux.iter().map(|a| a[3]).collect() } else { Vec::new() };
        (color, keep)
    }

    /// デノイズの手がかり（アルベドと法線の平均）
    pub fn guides(&self) -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
        let out = self.read();
        (out.albedo, out.normal)
    }

    /// カメラのすぐそばの空気で散った光子の光（段階 106）は、先頭の 3 つの画素の 4 つめの値にあり、どの画素にも同じに足す
    fn near_splat(&self, gh: &[[f32; 4]]) -> [f32; 3] {
        std::array::from_fn(|k| if self.uniforms.ph_n[3] != 0 { gh[k][3] } else { 0.0 })
    }

    /// 今の累積の平均（色・アルベド・法線）を読む
    pub fn read(&self) -> Output {
        let npx = self.width * self.height;
        let read = |b: &Buf| -> Vec<[f32; 4]> {
            let p = b.contents().as_ptr() as *const [f32; 4];
            let sl = unsafe { std::slice::from_raw_parts(p, npx) };
            sl.iter()
                .map(|v| {
                    let n = v[3].max(1.0);
                    [v[0] / n, v[1] / n, v[2] / n, 1.0]
                })
                .collect()
        };
        let mut color = read(&self.acc[0]);
        let mut rod = Vec::new();
        if self.uniforms.eye[0] > 0.0 {
            let aux = unsafe { std::slice::from_raw_parts(self.acc[3].contents().as_ptr() as *const [f32; 4], npx) };
            let cnt = unsafe { std::slice::from_raw_parts(self.acc[0].contents().as_ptr() as *const [f32; 4], npx) };
            rod = aux.iter().zip(cnt).map(|(a, n)| a[2] / n[3].max(1.0)).collect();
        }
        // レンズのゴースト（段階 23）は画素とは別に足してあるので、描いたサンプルの数で割って足す（早く止めた画素でも同じ。段階 129）
        if let Some(g) = self.ghost.as_ref().and_then(|g| g.acc.as_ref()) {
            let gh = unsafe { std::slice::from_raw_parts(g.contents().as_ptr() as *const [f32; 4], npx) };
            let near = self.near_splat(gh);
            let n = self.samples_done.max(1) as f32;
            let inv = 1.0 / n;
            for (c, v) in color.iter_mut().zip(gh) {
                for k in 0..3 {
                    c[k] += (v[k] + near[k]) * inv;
                }
            }
            for (r, v) in rod.iter_mut().zip(gh) {
                *r += (0..3).map(|k| (v[k] + near[k]) * crate::effects::ROD_RGB[k]).sum::<f32>() / n;
            }
        }
        let keep = {
            let aux = unsafe { std::slice::from_raw_parts(self.acc[3].contents().as_ptr() as *const [f32; 4], npx) };
            let cnt = unsafe { std::slice::from_raw_parts(self.acc[0].contents().as_ptr() as *const [f32; 4], npx) };
            if aux.iter().any(|a| a[3] != 0.0) { aux.iter().zip(cnt).map(|(a, n)| a[3] / n[3].max(1.0)).collect() } else { Vec::new() }
        };
        let mut normal = read(&self.acc[2]);
        if self.noise_on {
            // 法線の w は輝度の二乗の和なので、サンプルの数は色から取る
            let view = |b: &Buf| unsafe { std::slice::from_raw_parts(b.contents().as_ptr() as *const [f32; 4], npx) };
            normal = view(&self.acc[2]).iter().zip(view(&self.acc[0])).map(|(v, c)| [v[0], v[1], v[2], c[3]].map(|x| x / c[3].max(1.0))).collect();
        }
        Output { rod, color, albedo: read(&self.acc[1]), normal, keep }
    }

    /// 画素ごとの、輝度の平均の標準誤差（new_opts の noise を頼んだときだけ。頼んでいなければ空）。
    /// サンプルどうしが独立だとみなした値なので、実際の誤差より大きめに出る（サンプル列が低食い違い列のため）。
    /// 別に足すゴーストと灯のボケのノイズは入らない
    pub fn noise(&self) -> Vec<f32> {
        if !self.noise_on {
            return Vec::new();
        }
        let npx = self.width * self.height;
        let view = |b: &Buf| unsafe { std::slice::from_raw_parts(b.contents().as_ptr() as *const [f32; 4], npx) };
        view(&self.acc[0]).iter().zip(view(&self.acc[2])).map(|(c, v)| crate::noise::std_error(c, v[3])).collect()
    }

    /// カメラの道とは別に足す光（ゴースト・灯のボケ・空気で散った光子）がある
    pub fn has_splats(&self) -> bool {
        self.ghost.is_some() || self.lamp_bufs.is_some()
    }

    /// 今の累積から F12 用のパスを読む
    pub fn read_passes(&self) -> Passes {
        let npx = self.width * self.height;
        let view = |b: &Buf, n: usize| -> &[[f32; 4]] {
            unsafe { std::slice::from_raw_parts(b.contents().as_ptr() as *const [f32; 4], n) }
        };
        let out = self.read();
        let aux = view(&self.acc[3], npx);
        let cnt = view(&self.acc[0], npx);
        let inv = |i: usize| 1.0 / cnt[i][3].max(1.0);
        let combined = out.color.iter().enumerate().map(|(i, c)| [c[0], c[1], c[2], aux[i][0] * inv(i)]).collect();
        let mut p = Passes {
            combined,
            albedo: out.albedo,
            denoise_normal: out.normal,
            rod: out.rod,
            keep: out.keep,
            depth: Vec::new(),
            mist: Vec::new(),
            position: Vec::new(),
            normal: Vec::new(),
            uv: Vec::new(),
            object_index: Vec::new(),
            material_index: Vec::new(),
            lightgroups: Vec::new(),
        };
        {
            let ng = self.uniforms.pass[2] as usize;
            let lg = view(&self.acc[5], ng * npx);
            let transparent = self.uniforms.pass[0] & 1 != 0;
            p.lightgroups = (0..ng)
                .map(|g| {
                    (0..npx)
                        .map(|i| {
                            let v = lg[g * npx + i];
                            let a = if transparent { aux[i][0] * inv(i) } else { 1.0 };
                            [v[0] * inv(i), v[1] * inv(i), v[2] * inv(i), a]
                        })
                        .collect()
                })
                .collect();
        }
        if self.data_passes() {
            let d = view(&self.acc[4], 4 * npx);
            let (nrm, rest) = d.split_at(npx);
            let (uv, rest) = rest.split_at(npx);
            let (pos, ids) = rest.split_at(npx);
            // ミストは「1 − ミスト」をアルファで重み付けして足してあるので、裏返して戻す（Cycles と同じ）
            p.mist = (0..npx).map(|i| (1.0 - aux[i][1] * inv(i)).clamp(0.0, 1.0)).collect();
            p.normal = (0..npx).map(|i| std::array::from_fn(|k| nrm[i][k] * inv(i))).collect();
            p.uv = (0..npx).map(|i| std::array::from_fn(|k| uv[i][k] * inv(i))).collect();
            p.position = pos.iter().map(|v| [v[0], v[1], v[2]]).collect();
            p.depth = pos.iter().map(|v| v[3]).collect();
            p.object_index = ids.iter().map(|v| v[0]).collect();
            p.material_index = ids.iter().map(|v| v[1]).collect();
        }
        p
    }
}

/// 残った升目を、ほぼ正方形に並べるときの列の数
fn act_columns(n: usize) -> usize {
    ((n as f64).sqrt().ceil() as usize).max(1)
}

fn check_cb(cb: &ProtocolObject<dyn MTLCommandBuffer>) -> Result<()> {
    if let Some(e) = cb.error() {
        bail!("GPU エラー: {}", e.localizedDescription());
    }
    Ok(())
}

fn new_buffer<T: Copy>(device: &ProtocolObject<dyn MTLDevice>, data: &[T]) -> Result<Buf> {
    let bytes = std::mem::size_of_val(data);
    let opts = MTLResourceOptions::StorageModeShared;
    let b = if bytes == 0 {
        device.newBufferWithLength_options(16, opts)
    } else {
        unsafe {
            device.newBufferWithBytes_length_options(
                NonNull::new(data.as_ptr() as *mut c_void).unwrap(),
                bytes,
                opts,
            )
        }
    };
    b.context("GPU バッファを確保できません")
}

/// 場所で変わるボリューム（段階 81）: （オブジェクト, マテリアル）ごとに、その三角形を囲むワールドの箱を升目に分けた表の頭を作る。
/// 升目の 1 辺はオブジェクトの歩幅（大きさ × 0.025 × Volume Step Rate）の VOL_MAJ_CELL 倍（1 辺 VOL_MAJ_DIM まで）。
/// オブジェクトの link[3] に最初の升目の番号 + 1 を入れた GObject の並びも返す
fn vol_grids(f: &Frame, gpu: &[GpuMesh], ginsts: &[GInstance]) -> (Vec<GVolGrid>, Vec<GObject>) {
    let mut gobjs = f.gobjs.clone();
    let het: Vec<bool> = f.gmats.iter().map(|m| m.vol_a[3] as u32 & 2 != 0).collect();
    if !het.iter().any(|&h| h) {
        return (Vec::new(), gobjs);
    }
    let mut boxes: std::collections::BTreeMap<(u32, u32), ([f32; 3], [f32; 3])> = std::collections::BTreeMap::new();
    for gi in ginsts {
        if gi.info[3] & 2 != 0 {
            continue; // 合わせた形状（メンバーのほうで数える）
        }
        let ms = &f.slots[gi.info[1] as usize..(gi.info[1] + gi.info[2]) as usize];
        if ms.is_empty() || !ms.iter().any(|&k| het.get(k as usize) == Some(&true)) {
            continue;
        }
        let g = &gpu[gi.info[0] as usize];
        let pos = g.positions();
        let ts = g.slots();
        let srcs = g.srcs();
        for t in 0..g.ntri {
            let k = ms[(ts[t] as usize).min(ms.len() - 1)];
            if het.get(k as usize) != Some(&true) {
                continue;
            }
            let ob = srcs.map(|s| s[t]).unwrap_or(gi.emit[1]);
            let e = boxes.entry((ob, k)).or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
            for c in 0..3 {
                let p = pos[3 * t + c];
                for r in 0..3 {
                    let w = gi.m[r][0] * p[0] + gi.m[r][1] * p[1] + gi.m[r][2] * p[2] + gi.m[r][3];
                    if w.is_finite() {
                        e.0[r] = e.0[r].min(w);
                        e.1[r] = e.1[r].max(w);
                    }
                }
            }
        }
    }
    let mut grids: Vec<GVolGrid> = Vec::new();
    let mut off = 0u32;
    let mut foff = 0u32;
    for ((ob, k), (mut lo, mut hi)) in boxes {
        if !(lo[0] <= hi[0] && lo[1] <= hi[1] && lo[2] <= hi[2]) || ob as usize >= gobjs.len() {
            continue;
        }
        let step = gobjs[ob as usize].pass[2].max(1e-5);
        let ext = (0..3).map(|r| hi[r] - lo[r]).fold(0f32, f32::max);
        let pad = ext * 1e-3 + 1e-5;
        let mut dims = [1u32; 4];
        let mut inv = [0f32; 4];
        for r in 0..3 {
            lo[r] -= pad;
            hi[r] += pad;
            dims[r] = ((hi[r] - lo[r]) / (VOL_MAJ_CELL * step)).ceil().clamp(1.0, VOL_MAJ_DIM as f32) as u32;
            inv[r] = dims[r] as f32 / (hi[r] - lo[r]);
        }
        dims[3] = off;
        let cells = dims[0] * dims[1] * dims[2];
        off += cells;
        // 細かい上限の升目（段階 83）: 升目 1 辺を F に分ける（表が大きくなりすぎないよう、細かい升目は VOL_MAJ_FINE_MAX 個まで）
        let mut fine = VOL_MAJ_FINE;
        while fine > 1 && cells as u64 * (fine as u64).pow(3) > VOL_MAJ_FINE_MAX {
            fine /= 2;
        }
        inv[3] = fine as f32;
        let fo = foff;
        foff += cells * fine * fine * fine;
        let first = gobjs[ob as usize].link[3];
        let next = if first == 0 { u32::MAX } else { first - 1 };
        gobjs[ob as usize].link[3] = grids.len() as u32 + 1;
        grids.push(GVolGrid { lo: [lo[0], lo[1], lo[2], 0.0], inv, dims, key: [ob, k, next, fo] });
    }
    (grids, gobjs)
}

/// 形状を 1 つのバッファ（頂点 | 法線 | UV | 接線 | スロット番号 | 元のオブジェクト）に載せる
/// orig: 形を動かす前の（位置, 法線）。動かした形状だけ（段階 25。位置の後ろに法線を続けて置く）
fn upload_mesh(device: &ProtocolObject<dyn MTLDevice>, g: &crate::scene::Geometry, orig: Option<(&[[f32; 3]], &[[f32; 3]])>) -> Result<(Buf, GMesh)> {
    let n = g.tri_count();
    let nc = n * 3;
    if g.positions.len() != nc || g.normals.len() != nc || g.uvs.len() != nc || g.tangents.len() != nc {
        bail!("形状の配列の長さがそろっていません");
    }
    let has_src = g.tri_object.len() == n && n > 0;
    if g.attrs.iter().any(|a| a.data.len() != nc) {
        bail!("形状の属性の長さがコーナー数と違います");
    }
    // 属性の情報（名前のハッシュ, bit0 float2）
    let ainfo: Vec<[u32; 2]> = g.attrs.iter().map(|a| [crate::scene::attr_hash(&a.name), a.float2 as u32]).collect();
    // 各部分の先頭は 16 バイト境界にそろう（36n, 72n, 96n, 144n）。属性（float4）はその後ろに置くので、
    // 16 バイト境界にそろえる詰め物を挟む
    let mut parts: Vec<&[u8]> = vec![
        bytes_of(&g.positions),
        bytes_of(&g.normals),
        bytes_of(&g.uvs),
        bytes_of(&g.tangents),
        bytes_of(&g.tri_material),
    ];
    if has_src {
        parts.push(bytes_of(&g.tri_object));
    }
    let orig = orig.filter(|(p, n)| p.len() == nc && n.len() == nc);
    let orig_part = parts.len();
    if let Some((p, n)) = orig {
        parts.push(bytes_of(p));
        parts.push(bytes_of(n));
    }
    let head: usize = parts.iter().map(|p| p.len()).sum();
    let pad = [0u8; 16];
    parts.push(&pad[..(16 - head % 16) % 16]);
    for a in &g.attrs {
        parts.push(bytes_of(&a.data));
    }
    parts.push(bytes_of(&ainfo));
    let total: usize = parts.iter().map(|p| p.len()).sum();
    let buf = device
        .newBufferWithLength_options(total.max(16), MTLResourceOptions::StorageModeShared)
        .context("GPU バッファを確保できません")?;
    let base = buf.contents().as_ptr() as *mut u8;
    let mut offs = vec![0u64; parts.len()];
    let mut off = 0usize;
    for (i, p) in parts.iter().enumerate() {
        offs[i] = off as u64;
        unsafe { std::ptr::copy_nonoverlapping(p.as_ptr(), base.add(off), p.len()) };
        off += p.len();
    }
    let a = buf.gpuAddress();
    let table = GMesh {
        pos: a + offs[0],
        nrm: a + offs[1],
        uv: a + offs[2],
        tan: a + offs[3],
        slot: a + offs[4],
        src: if has_src { a + offs[5] } else { 0 },
        ntri: n as u32,
        flags: has_src as u32,
        attr: if g.attrs.is_empty() { 0 } else { a + offs[parts.len() - 1 - g.attrs.len()] },
        ainfo: a + offs[parts.len() - 1],
        nattr: g.attrs.len() as u32,
        nkey: 0,
        orig: if orig.is_some() { a + offs[orig_part] } else { 0 },
        mot: 0,
    };
    Ok((buf, table))
}

/// GPU の GInstance（行列と法線の変換）を行列から作る
fn make_ginst(m: &M4) -> GInstance {
    let det = determinant3(m);
    let sgn = if det < 0.0 { -1.0 } else { 1.0 };
    let c = |r: usize, k: usize| m[k][r];
    let cof = [
        [c(1, 1) * c(2, 2) - c(1, 2) * c(2, 1), c(1, 2) * c(2, 0) - c(1, 0) * c(2, 2), c(1, 0) * c(2, 1) - c(1, 1) * c(2, 0)],
        [c(0, 2) * c(2, 1) - c(0, 1) * c(2, 2), c(0, 0) * c(2, 2) - c(0, 2) * c(2, 0), c(0, 1) * c(2, 0) - c(0, 0) * c(2, 1)],
        [c(0, 1) * c(1, 2) - c(0, 2) * c(1, 1), c(0, 2) * c(1, 0) - c(0, 0) * c(1, 2), c(0, 0) * c(1, 1) - c(0, 1) * c(1, 0)],
    ];
    let mut gi = GInstance::default();
    for r in 0..3 {
        gi.m[r] = [m[0][r], m[1][r], m[2][r], m[3][r]];
        gi.n[r] = [cof[r][0] * sgn, cof[r][1] * sgn, cof[r][2] * sgn, 0.0];
    }
    gi.info = [0, 0, 1, (det < 0.0) as u32];
    gi
}

/// 形を動かす変位のプログラムの表（段階 25）。マテリアルの描画のプログラムとは別に、変位のものだけを並べる
struct DispTable {
    code: Vec<[u32; crate::scene::INST_WORDS]>,
    consts: Vec<[f32; 4]>,
    /// プログラムごとに 2 つ: [命令の位置, 長さ, 定数の位置, フラグ | レジスタの数 << 8], [結果のオペランド, 0, 0, 0]
    progs: Vec<[u32; 4]>,
    /// マテリアル → (プログラムの番号, Displacement and Bump)
    mat: Vec<Option<(u32, bool)>>,
    /// マテリアルごとの変位の指紋
    hash: Vec<u64>,
}

impl DispTable {
    fn new(sc: &Scene) -> Self {
        use std::hash::{Hash, Hasher};
        let mut t = DispTable { code: Vec::new(), consts: Vec::new(), progs: Vec::new(), mat: Vec::new(), hash: Vec::new() };
        for m in &sc.materials {
            match &m.disp {
                Some(d) => {
                    let p = &d.prog;
                    let idx = (t.progs.len() / 2) as u32;
                    t.progs.push([t.code.len() as u32, p.code.len() as u32, t.consts.len() as u32, p.flags | (p.nregs << 8)]);
                    t.progs.push([d.out, 0, 0, 0]);
                    t.code.extend_from_slice(&p.code);
                    t.consts.extend_from_slice(&p.consts);
                    t.mat.push(Some((idx, d.both)));
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    bytes_of(&p.code).hash(&mut h);
                    bytes_of(&p.consts).hash(&mut h);
                    (d.out, d.both, p.flags, p.nregs).hash(&mut h);
                    t.hash.push(h.finish());
                }
                None => {
                    t.mat.push(None);
                    t.hash.push(0);
                }
            }
        }
        if t.code.is_empty() {
            t.code.push([0; crate::scene::INST_WORDS]);
        }
        if t.consts.is_empty() {
            t.consts.push([0.0; 4]);
        }
        t
    }

    fn any(&self) -> bool {
        self.mat.iter().any(Option::is_some)
    }

    /// インスタンス ii の形状を動かす変位の指紋（0 = 動かさない）。スロットのマテリアルの変位と、評価する
    /// オブジェクトの行列が同じなら同じ
    fn signature(&self, sc: &Scene, ii: usize) -> u64 {
        use std::hash::{Hash, Hasher};
        let inst = &sc.instances[ii];
        let mats: Vec<usize> = if inst.materials.is_empty() { vec![0] } else { inst.materials.iter().map(|&k| k as usize).collect() };
        if !mats.iter().any(|&k| self.mat.get(k).is_some_and(Option::is_some)) {
            return 0;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for &k in &mats {
            self.hash.get(k).copied().unwrap_or(0).hash(&mut h);
        }
        bytes_of(&inst.matrix).hash(&mut h);
        for o in &sc.objects {
            bytes_of(&o.matrix).hash(&mut h);
        }
        h.finish().max(1)
    }
}

/// GPU に載せる新しい形状
struct NewMesh {
    key: u64,
    ntri: usize,
    buf: Buf,
    table: GMesh,
    texspace: (V3, V3),
    has_uv: bool,
    mot: Option<Buf>,
    disp_sig: u64,
    base: Option<std::sync::Arc<crate::scene::Geometry>>,
}

/// 形状を GPU に載せる道具（形を動かす変位を含む）
struct DispKit<'a> {
    device: &'a ProtocolObject<dyn MTLDevice>,
    queue: &'a ProtocolObject<dyn MTLCommandQueue>,
    tex: &'a TexState,
    uniforms: &'a Uniforms,
    filter: &'a Buf,
    bsdf_tab: &'a Buf,
    dummy: &'a Buf,
    tab: &'a DispTable,
    /// 動かす前の形状を持っておく（ビューポート）
    keep_base: bool,
    /// モーションブラーのカーネルで描く（段階 122）
    mb: bool,
}

impl DispKit<'_> {
    /// 形状を載せる。pipe があれば、インスタンス inst のスロットのマテリアルで形を動かしてから載せる
    fn upload(&self, pipe: Option<&Pipeline>, sc: &Scene, inst: Option<usize>, g: &crate::scene::Geometry, key: u64, sig: u64) -> Result<NewMesh> {
        let texspace = g.texspace();
        let displaced = match (pipe, inst) {
            (Some(p), Some(ii)) => {
                let t0 = Instant::now();
                let d = self.displace(p, sc, ii, g)?;
                if d.is_some() && std::env::var_os("BLENDRT_VERBOSE").is_some() {
                    eprintln!("形を動かす変位: 三角形 {} 個（{:.3} 秒）", g.tri_count(), t0.elapsed().as_secs_f64());
                }
                d
            }
            _ => None,
        };
        // 窯（段階 50）: 釉を流して、その厚さの分だけ形をふくらませる
        let displaced = match inst.and_then(|ii| crate::kama::glaze(sc, ii, displaced.as_ref().unwrap_or(g))) {
            Some(k) => Some(k),
            None => displaced,
        };
        let (buf, mut table) = match &displaced {
            Some(d) => upload_mesh(self.device, d, Some((&g.positions, &g.normals)))?,
            None => upload_mesh(self.device, g, None)?,
        };
        // 露光の間の変形（段階 122）。形を動かす変位の面は、時刻ごとに動かし直さないので、止めて描く
        let mot = match &g.deform {
            Some(d) if self.mb && displaced.is_none() && d.positions.iter().chain(&d.normals).all(|v| v.len() == g.positions.len()) => {
                let b = new_buffer(self.device, &d.positions.iter().chain(&d.normals).flatten().copied().collect::<Vec<_>>())?;
                table.nkey = d.positions.len() as u32;
                table.mot = b.gpuAddress();
                Some(b)
            }
            Some(_) if self.mb => {
                eprintln!("モーションブラー: 形を動かす変位の面は、変形させずに描きます");
                None
            }
            _ => None,
        };
        let base = (self.keep_base && displaced.is_some()).then(|| std::sync::Arc::new(g.clone()));
        Ok(NewMesh { key, ntri: g.tri_count(), buf, table, texspace, has_uv: g.has_uv, mot, disp_sig: sig, base })
    }

    /// 頂点ごとに変位を GPU で評価して、動かした形状を作る。動かす三角形が無ければ None
    fn displace(&self, pipe: &Pipeline, sc: &Scene, ii: usize, g: &crate::scene::Geometry) -> Result<Option<crate::scene::Geometry>> {
        use crate::displace::{apply, plan, TriDisp};
        let inst = &sc.instances[ii];
        let ntri = g.tri_count();
        // 展開した形状（ワールド座標、三角形ごとに元のオブジェクト）か、インスタンスで置く形状（ローカル座標）か
        let world = g.tri_object.len() == ntri;
        let nmat = sc.materials.len().max(1) as u32;
        let ns = inst.materials.len();
        let mat_of = |t: usize| -> usize {
            let k = if ns == 0 { 0 } else { inst.materials[(g.tri_material[t] as usize).min(ns - 1)] };
            if k < nmat { k as usize } else { 0 }
        };
        let Some(plan) = plan(g, |t| {
            let (prog, both) = (*self.tab.mat.get(mat_of(t))?)?;
            Some(TriDisp { prog, both, obj: if world { g.tri_object[t] } else { 0 } })
        }) else {
            return Ok(None);
        };
        let step = sc.settings.volume_step_rate;
        let gobjs: Vec<GObject> = if world {
            sc.objects.iter().map(|o| make_object(&o.matrix, o.tex_loc, o.tex_size, o.random, o.pass_index, o.has_uv, step, &o.link, o.color, o.terminator)).collect()
        } else {
            let (tl, tsz) = g.texspace();
            vec![make_object(&inst.matrix, tl, tsz, inst.random, inst.pass_index, g.has_uv, step, &inst.link, inst.color, inst.terminator)]
        };
        let device = self.device;
        let (mbuf, table) = upload_mesh(device, g, None)?;
        let n = plan.items.len();
        let meshes = new_buffer(device, &[table])?;
        let insts = new_buffer(device, &[make_ginst(&inst.matrix)])?;
        let objs = new_buffer(device, &gobjs)?;
        let code = new_buffer(device, &self.tab.code)?;
        let consts = new_buffer(device, &self.tab.consts)?;
        let items = new_buffer(device, &plan.items)?;
        let nrm = new_buffer(device, &plan.nrm)?;
        let progs = new_buffer(device, &self.tab.progs)?;
        let out = new_buffer(device, &vec![[0f32; 4]; n.max(1)])?;
        // シェーダーの Scene の順（変位が読まないものは空のバッファ）
        let d = self.dummy;
        let tex = self.tex;
        let order: [&Buf; 27] = [
            &meshes, &insts, d, d, &tex.texs, &tex.ldr, &tex.hdr, d, d, d, d, &tex.marg, &tex.cond, &tex.env_pdf, self.filter, &code, &consts, &objs,
            self.bsdf_tab, d, d, d, d, d, d, d, d,
        ];
        let mut st = SceneTable::default();
        for (i, b) in order.iter().enumerate() {
            st.ptrs[i] = b.gpuAddress();
        }
        let cb = self.queue.commandBuffer().context("コマンドバッファを作れません")?;
        let enc = cb.computeCommandEncoder().context("エンコーダを作れません")?;
        enc.setComputePipelineState(pipe);
        let nn = n as u32;
        unsafe {
            set_uniforms(&enc, self.uniforms);
            enc.setBytes_length_atIndex(NonNull::from(&st).cast(), std::mem::size_of::<SceneTable>(), 2);
            enc.setBuffer_offset_atIndex(Some(&items), 0, 3);
            enc.setBuffer_offset_atIndex(Some(&nrm), 0, 4);
            enc.setBuffer_offset_atIndex(Some(&progs), 0, 5);
            enc.setBuffer_offset_atIndex(Some(&out), 0, 6);
            enc.setBytes_length_atIndex(NonNull::from(&nn).cast(), 4, 7);
            let mut res: Vec<NonNull<ProtocolObject<dyn MTLResource>>> =
                order.iter().copied().chain([&mbuf]).map(|b| NonNull::from(ProtocolObject::<dyn MTLResource>::from_ref(&**b))).collect();
            enc.useResources_count_usage(NonNull::new(res.as_mut_ptr()).unwrap(), res.len(), MTLResourceUsage::Read);
        }
        enc.dispatchThreads_threadsPerThreadgroup(MTLSize { width: n.max(1), height: 1, depth: 1 }, MTLSize { width: 64, height: 1, depth: 1 });
        enc.endEncoding();
        cb.commit();
        cb.waitUntilCompleted();
        check_cb(&cb)?;
        let res = unsafe { std::slice::from_raw_parts(out.contents().as_ptr() as *const [f32; 4], n) };
        // ワールドの変位を形状の座標へ（Cycles の object_inverse_dir_transform）
        let inv = crate::scene::invert_affine(&inst.matrix);
        let offsets: Vec<V3> = res.iter().map(|d| xform_dir(&inv, [d[0], d[1], d[2]])).collect();
        let has_uv = |t: usize| if world { sc.objects.get(g.tri_object[t] as usize).is_some_and(|o| o.has_uv) } else { g.has_uv };
        Ok(Some(apply(g, &plan, &offsets, has_uv)))
    }
}

/// 露光の間に変形する形状（段階 122）: 時刻ごとの頂点が続けて入ったバッファから
fn motion_triangle_descriptor(buf: &Buf, ntri: usize, nkey: usize) -> Retained<MTLPrimitiveAccelerationStructureDescriptor> {
    let geo = MTLAccelerationStructureMotionTriangleGeometryDescriptor::descriptor();
    let keys: Vec<_> = (0..nkey)
        .map(|k| {
            let d = MTLMotionKeyframeData::data();
            unsafe {
                d.setBuffer(Some(buf));
                d.setOffset(k * ntri * 36);
            }
            d
        })
        .collect();
    geo.setVertexBuffers(&NSArray::from_retained_slice(&keys));
    unsafe {
        geo.setVertexStride(12);
        geo.setTriangleCount(ntri);
    }
    geo.setOpaque(true);
    let desc = MTLPrimitiveAccelerationStructureDescriptor::descriptor();
    let arr = NSArray::from_retained_slice(&[geo.into_super()]);
    desc.setGeometryDescriptors(Some(&arr));
    unsafe { desc.setMotionKeyframeCount(nkey) };
    desc.setMotionStartTime(0.0);
    desc.setMotionEndTime(1.0);
    if ntri > (1 << 24) {
        desc.setUsage(MTLAccelerationStructureUsage::ExtendedLimits);
    }
    desc
}

fn triangle_descriptor(buf: &Buf, ntri: usize) -> Retained<MTLPrimitiveAccelerationStructureDescriptor> {
    let geo = MTLAccelerationStructureTriangleGeometryDescriptor::descriptor();
    geo.setVertexBuffer(Some(buf));
    geo.setVertexStride(12);
    geo.setTriangleCount(ntri);
    geo.setOpaque(true);
    let desc = MTLPrimitiveAccelerationStructureDescriptor::descriptor();
    let arr = NSArray::from_retained_slice(&[geo.into_super()]);
    desc.setGeometryDescriptors(Some(&arr));
    if ntri > (1 << 24) {
        desc.setUsage(MTLAccelerationStructureUsage::ExtendedLimits);
    }
    desc
}

/// 形状の頂点, 三角形の数, 露光の間に変形するときの（時刻ごとの頂点, 時刻の数）
type BlasItem<'a> = (&'a Buf, usize, Option<(&'a Buf, usize)>);

/// 形状ごとの BLAS をまとめて作る（スクラッチは 256 MB ずつ区切る）
fn build_blas(
    device: &ProtocolObject<dyn MTLDevice>,
    queue: &ProtocolObject<dyn MTLCommandQueue>,
    items: &[BlasItem],
) -> Result<Vec<Accel>> {
    const BUDGET: usize = 256 << 20;
    let mut out = Vec::with_capacity(items.len());
    let mut i = 0;
    while i < items.len() {
        let mut batch = Vec::new();
        let mut scratch_total = 0usize;
        while i < items.len() {
            let desc = match items[i].2 {
                Some((b, n)) => motion_triangle_descriptor(b, items[i].1, n),
                None => triangle_descriptor(items[i].0, items[i].1),
            };
            let sizes = device.accelerationStructureSizesWithDescriptor(&desc);
            if !batch.is_empty() && scratch_total + sizes.buildScratchBufferSize > BUDGET {
                break;
            }
            let accel = device
                .newAccelerationStructureWithSize(sizes.accelerationStructureSize)
                .context("アクセラレーション構造を確保できません")?;
            batch.push((desc, accel, scratch_total));
            scratch_total += sizes.buildScratchBufferSize.div_ceil(256) * 256;
            i += 1;
        }
        let scratch = device
            .newBufferWithLength_options(scratch_total.max(16), MTLResourceOptions::StorageModePrivate)
            .context("スクラッチバッファを確保できません")?;
        let cb = queue.commandBuffer().context("コマンドバッファ")?;
        let enc = cb.accelerationStructureCommandEncoder().context("AS エンコーダ")?;
        for (desc, accel, off) in &batch {
            enc.buildAccelerationStructure_descriptor_scratchBuffer_scratchBufferOffset(accel, desc, &scratch, *off);
        }
        enc.endEncoding();
        cb.commit();
        cb.waitUntilCompleted();
        check_cb(&cb)?;
        out.extend(batch.into_iter().map(|(_, a, _)| a));
    }
    Ok(out)
}

/// インスタンス AS（TLAS）を作る
fn build_tlas(
    device: &ProtocolObject<dyn MTLDevice>,
    queue: &ProtocolObject<dyn MTLCommandQueue>,
    blas: &[Accel],
    descs: &[InstDesc],
    motion: Option<&[&[M4]]>,
) -> Result<Accel> {
    let desc_buf = new_buffer(device, descs)?;
    // 動く場面（段階 122）では、止まっている物も、行列を 1 つだけ持つ動く物として置く
    let mut xfs: Vec<MotionXf> = Vec::new();
    let mut mdescs: Vec<MotionInstDesc> = Vec::new();
    if let Some(mot) = motion {
        for (d, m) in descs.iter().zip(mot) {
            let first = xfs.len() as u32;
            if m.len() < 2 {
                xfs.push(d.m);
            } else {
                xfs.extend(m.iter().map(|m| m.map(|c| [c[0], c[1], c[2]])));
            }
            let count = xfs.len() as u32 - first;
            mdescs.push(MotionInstDesc { options: d.options, mask: d.mask, accel_index: d.accel_index, first, count, time: [0.0, 1.0], ..Default::default() });
        }
    }
    let motion_bufs = if motion.is_some() { Some((new_buffer(device, &mdescs)?, new_buffer(device, &xfs)?)) } else { None };
    let desc = MTLInstanceAccelerationStructureDescriptor::descriptor();
    let arr = NSArray::from_retained_slice(blas);
    desc.setInstancedAccelerationStructures(Some(&arr));
    desc.setInstanceCount(descs.len());
    desc.setInstanceDescriptorBuffer(Some(&desc_buf));
    unsafe { desc.setInstanceDescriptorStride(std::mem::size_of::<InstDesc>()) };
    desc.setInstanceDescriptorType(MTLAccelerationStructureInstanceDescriptorType::Default);
    if let Some((d, x)) = &motion_bufs {
        desc.setInstanceDescriptorBuffer(Some(d));
        unsafe {
            desc.setInstanceDescriptorStride(std::mem::size_of::<MotionInstDesc>());
            desc.setMotionTransformBuffer(Some(x));
            desc.setMotionTransformCount(xfs.len());
        }
        desc.setInstanceDescriptorType(MTLAccelerationStructureInstanceDescriptorType::Motion);
    }

    let sizes = device.accelerationStructureSizesWithDescriptor(&desc);
    let accel = device
        .newAccelerationStructureWithSize(sizes.accelerationStructureSize)
        .context("アクセラレーション構造を確保できません")?;
    let scratch = device
        .newBufferWithLength_options(sizes.buildScratchBufferSize.max(16), MTLResourceOptions::StorageModePrivate)
        .context("スクラッチバッファを確保できません")?;
    let cb = queue.commandBuffer().context("コマンドバッファ")?;
    let enc = cb.accelerationStructureCommandEncoder().context("AS エンコーダ")?;
    enc.buildAccelerationStructure_descriptor_scratchBuffer_scratchBufferOffset(&accel, &desc, &scratch, 0);
    enc.endEncoding();
    cb.commit();
    cb.waitUntilCompleted();
    check_cb(&cb)?;
    Ok(accel)
}

/// テクスチャと環境マップの重点サンプリング表を GPU に載せる
fn upload_textures(device: &ProtocolObject<dyn MTLDevice>, sc: &Scene) -> Result<TexState> {
    let mut gtex = Vec::new();
    let mut ldr: Vec<u32> = Vec::new();
    let mut hdr: Vec<u16> = Vec::new();
    let mut tex_avg = Vec::new();
    for (i, t) in sc.textures.iter().enumerate() {
        let mut flags = 0u32;
        let offset;
        let avg;
        match &t.data {
            TexData::Ldr(px) => {
                offset = ldr.len() as u32;
                ldr.extend_from_slice(px);
                let step = (px.len() / 4096).max(1);
                let mut s = [0f32; 3];
                let mut n = 0.0;
                for p in px.iter().step_by(step) {
                    let b = p.to_le_bytes();
                    for k in 0..3 {
                        let c = b[k] as f32 / 255.0;
                        s[k] += if t.srgb { srgb_to_lin(c) } else { c };
                    }
                    n += 1.0;
                }
                avg = mul(s, 1.0 / n);
                if t.srgb {
                    flags |= 2;
                }
            }
            TexData::Hdr(px) => {
                offset = (hdr.len() / 4) as u32;
                flags |= 1;
                let mut s = [0f32; 3];
                for p in px {
                    for k in 0..4 {
                        hdr.push(f32_to_f16(p[k]));
                    }
                    for k in 0..3 {
                        s[k] += p[k];
                    }
                }
                avg = mul(s, 1.0 / px.len().max(1) as f32);
            }
        }
        if t.closest {
            flags |= 4;
        }
        let ext = if i as i32 == sc.world.env_tex { 4 } else { t.extension };
        flags |= ext << 4;
        gtex.push(GTexture { info: [offset, t.width, t.height, flags] });
        tex_avg.push(avg);
    }
    if ldr.is_empty() {
        ldr.push(0);
    }
    if hdr.is_empty() {
        hdr.extend_from_slice(&[0; 4]);
    }
    if gtex.is_empty() {
        gtex.push(GTexture::default());
    }

    // --- 環境マップの重点サンプリング表 ---
    let w = &sc.world;
    let mut env_info = [0u32; 4];
    let mut env_marg = vec![0f32; 2];
    let mut env_cond = vec![0f32; 2];
    let mut env_pdf = vec![0f32; 1];
    // Cycles と同じく、ワールドが場所で変わる（環境テクスチャか空）ときだけ重点マップを作って光源として選ぶ。
    // Sampling が None なら光源として選ばない（env_info.z = 2）。一様な色のワールドは一様に選ぶ（z = 0）
    let varying = w.sky.is_some() || w.env_tex >= 0;
    if varying && w.sampling == 0 {
        env_info = [0, 0, 2, 0];
    } else if varying {
        // 大きさ: Manual なら Map Resolution。Auto は Cycles の device_update_background と同じく、
        // 太陽の円盤で sun guiding する空なら 512×256、それ以外（環境テクスチャ・円盤の無い空）は
        // 少なくとも 4096×2048（環境テクスチャはその画像の大きさと比べて大きい方）。
        // 画像より細かいマップで Linear 補間の広がりを捉えるので、明るい画素の隣でとがった値が出ない
        let (mw, mh) = if w.sampling == 2 {
            (w.map_resolution as usize, (w.map_resolution / 2).max(1) as usize)
        } else if w.sky.is_some() {
            if w.sky_sun[3] > 0.0 || w.day.is_some() { (512, 256) } else { (4096, 2048) }
        } else {
            let t = &sc.textures[w.env_tex as usize];
            ((t.width as usize).max(4096), (t.height as usize).max(2048))
        };
        let map = match &w.sky {
            _ if w.day.is_some() => day_importance(&w.day.as_ref().unwrap().skies, mw, mh),
            Some(sky) => sky_importance(sky, w.sky_sun[3] > 0.0, mw, mh),
            None => env_importance(&sc.textures[w.env_tex as usize], w.rotation_z, mw, mh),
        };
        match map {
            Some((ew, eh, m, c, p)) => {
                env_info = [ew, eh, 1, 0];
                env_marg = m;
                env_cond = c;
                env_pdf = p;
            }
            // 真っ黒（Cycles は pdf 0 で、光源として選ばれない）
            None => env_info = [0, 0, 2, 0],
        }
    }
    Ok(TexState {
        texs: new_buffer(device, &gtex)?,
        ldr: new_buffer(device, &ldr)?,
        hdr: new_buffer(device, &hdr)?,
        avg: tex_avg,
        marg: new_buffer(device, &env_marg)?,
        cond: new_buffer(device, &env_cond)?,
        env_pdf: new_buffer(device, &env_pdf)?,
        env_info,
    })
}

/// マテリアルを GPU の形にする。
/// 戻り値: (マテリアル, 発光するものの平均の発光色, アルファを使うものがあるか, 全マテリアルの命令, 全マテリアルの定数)
#[allow(clippy::type_complexity)]
fn build_materials(sc: &Scene, tex_avg: &[V3]) -> (Vec<GMaterial>, Vec<Option<V3>>, bool, Vec<[u32; crate::scene::INST_WORDS]>, Vec<[f32; 4]>) {
    let mut any_alpha = false;
    let mut gmats = Vec::new();
    let mut emit = Vec::new();
    let mut code = Vec::new();
    let mut consts = Vec::new();
    let mut leaf_jobs = Vec::new();
    let tau = sc.settings.light_fx.caustic_roughness;
    for m in &sc.materials {
        let has_alpha = matches!(m.alpha, Input::Tex(_) | Input::Reg(_)) || m.alpha.scalar() < 0.999;
        any_alpha |= has_alpha;
        let emit_tex = m.emission_color.tex();
        let emit_reg = matches!(m.emission_color, Input::Reg(_));
        let emission = if emit_tex >= 0 || emit_reg {
            [m.emission_strength; 3]
        } else {
            m.emission_estimate()
        };
        // 灯のスペクトル（段階 73）を RGB で描くときは、発光を 輝度 × 灯の色 にする（スペクトルなら、シェーダーが輝度 × 灯のスペクトルにする）
        let emission = if m.akari > 0 && !sc.settings.light_fx.spectral && emit_tex < 0 && !emit_reg {
            let y = 0.2126 * emission[0] + 0.7152 * emission[1] + 0.0722 * emission[2];
            crate::akari::rgb((m.akari - 1) as usize).map(|c| y * c.max(0.0))
        } else {
            emission
        };
        // 光源としてサンプルする面（Emission Sampling）。どちらの面もサンプルしないものは発光三角形の表に入れない
        // （当たったときの発光は数える）
        let sides = m.emission_sides();
        let emissive = m.emission_strength > 0.0 && (emission[0] + emission[1] + emission[2]) > 0.0 && sides != 0;
        let mut flags = 0;
        if has_alpha {
            flags |= 1;
        }
        if emissive {
            flags |= 2 | (sides as i32) << 3;
        }
        // 光源として選ぶ確率に使う発光の見積もり（テクスチャは平均色、ノードは強さだけ）
        emit.push(emissive.then(|| {
            if emit_tex >= 0 {
                let a = tex_avg.get(emit_tex as usize).copied().unwrap_or([0.5; 3]);
                mul(a, m.emission_strength)
            } else if emit_reg {
                [m.emission_strength * 0.5; 3]
            } else {
                m.emission_estimate()
            }
        }));
        // ノードプログラム（命令と定数は全マテリアルで 1 つの表にまとめる）
        let prog = match &m.prog {
            Some(p) if !p.code.is_empty() => {
                // w: 機能のフラグ | レジスタの数 << 8 | バンプのためだけの命令の数 << 16（段階 71。--hits で数える）
                let r = [code.len() as u32, p.code.len() as u32, consts.len() as u32, p.flags | (p.nregs << 8) | (p.bump_only_count().min(0xffff) << 16)];
                code.extend_from_slice(&p.code);
                consts.extend_from_slice(&p.consts);
                r
            }
            _ => [0; 4],
        };
        let mut g = pack_bsdf(m, prog, flags);
        g.reg1[3] = m.caustic_specular(tau) as u32;
        g.emission = [emission[0], emission[1], emission[2], m.dispersion.max(0.0)];
        // 発光が黒体（段階 36）: 発光の赤の値 → 明るさ → プランクの式の倍率
        if m.emission_temp > 0.0 && m.emission_strength > 0.0 {
            let k = planck_scale(m.emission_temp) / blackbody_rec709(m.emission_temp)[0];
            g.mix[2] = m.emission_temp.to_bits();
            g.mix[3] = k.to_bits();
        }
        // 蛍の光（段階 56）: 温度の代わりに −1 を入れ、発光の赤の値 → 輝度 → 蛍のスペクトルの倍率
        let ey = 0.2126 * emission[0] + 0.7152 * emission[1] + 0.0722 * emission[2];
        if m.hotaru && emission[0] > 0.0 && ey > 0.0 {
            g.mix[2] = (-1.0f32).to_bits();
            g.mix[3] = (hotaru_scale() * ey / emission[0]).to_bits();
        }
        // 花火の色（段階 58）: 温度の代わりに −2 − 色の番号を入れる。シェーダーは発光の RGB の輝度 × 炎色反応のスペクトルの倍率にする
        // （緑や青の発光は赤の値が 0 なので、蛍のように赤の値から明るさを出せない）
        if m.hanabi > 0 && ey > 0.0 {
            let iro = (m.hanabi - 1) as usize;
            g.mix[2] = (-2.0f32 - iro as f32).to_bits();
            g.mix[3] = crate::hanabi::scale(iro).to_bits();
        }
        // 灯のスペクトル（段階 73）: 温度の代わりに −20 − 灯の番号を入れる。シェーダーは発光の RGB の輝度 × 灯のスペクトルの倍率にする
        // （RGB で描くときの色は、発光を輝度 × 灯の色にする。pack の前の emission で）
        if m.akari > 0 && ey > 0.0 {
            let i = (m.akari - 1) as usize;
            g.mix[2] = (-20.0f32 - i as f32).to_bits();
            g.mix[3] = crate::akari::scale(i).to_bits();
        }
        g.tex1[0] = emit_tex;
        if prog[1] > 0 {
            g.reg1[0] = m.emission_color.reg();
        }
        if !m.leaves.is_empty() {
            // 葉を持つマテリアル自身の BSDF の値は使わない（アルファと発光だけ読む）
            g.tex0[0] = -1;
            g.tex0[1] = -1;
            g.tex0[2] = -1;
            g.tex1[1] = -1;
            leaf_jobs.push((gmats.len(), prog, m.leaves.clone()));
        }
        gmats.push(g);
        // ボリューム: 定数の係数と、場所で変わる係数のプログラム
        if let Some(v) = &m.volume {
            let g = gmats.last_mut().unwrap();
            let vp = match &v.prog {
                Some(p) if !p.code.is_empty() => {
                    let r = [code.len() as u32, p.code.len() as u32, consts.len() as u32, p.flags | (p.nregs << 8)];
                    code.extend_from_slice(&p.code);
                    consts.extend_from_slice(&p.consts);
                    r
                }
                _ => [0; 4],
            };
            let vreg = |i: &Input| if vp[1] > 0 { i.reg() } else { OPD_NONE };
            let cst = |i: &Input| match i {
                Input::Const(c) => [c[0], c[1], c[2]],
                _ => [0.0; 3],
            };
            let (s, a, e) = (cst(&v.scatter), cst(&v.absorb), cst(&v.emission));
            let hetero = vp[1] > 0 && (vreg(&v.scatter) != OPD_NONE || vreg(&v.absorb) != OPD_NONE || vreg(&v.emission) != OPD_NONE);
            let emissive = e.iter().any(|&x| x != 0.0) || vreg(&v.emission) != OPD_NONE;
            let scatters = s.iter().any(|&x| x > 0.0) || vreg(&v.scatter) != OPD_NONE;
            let mut f = 1u32;
            if hetero {
                f |= 2;
            }
            if emissive {
                f |= 4;
            }
            if m.volume_only {
                f |= 8;
            }
            if scatters {
                f |= 16;
            }
            g.vol_s = [s[0].max(0.0), s[1].max(0.0), s[2].max(0.0), v.anisotropy];
            g.vol_a = [a[0].max(0.0), a[1].max(0.0), a[2].max(0.0), f as f32];
            g.vol_e = [e[0], e[1], e[2], 0.0];
            g.vol_p = v.phase;
            g.vprog = vp;
            g.vreg = [vreg(&v.scatter), vreg(&v.absorb), vreg(&v.emission), OPD_NONE];
        } else {
            let g = gmats.last_mut().unwrap();
            g.vreg = [OPD_NONE; 4];
        }
    }
    if gmats.is_empty() {
        gmats.push(GMaterial { reg0: [OPD_NONE; 4], reg1: [OPD_NONE; 4], vreg: [OPD_NONE; 4], reg2: [OPD_NONE; 4], ..Default::default() });
        emit.push(None);
    }
    // 葉はマテリアルの後ろに並べる（三角形からは指さない）。プログラムは親のものを使う
    for (parent, prog, leaves) in leaf_jobs {
        gmats[parent].mix[0] = gmats.len() as u32;
        gmats[parent].mix[1] = leaves.len() as u32;
        for l in &leaves {
            let mut g = pack_bsdf(&l.m, prog, 0);
            g.reg1[3] = l.m.caustic_specular(tau) as u32;
            g.emission = [0.0, 0.0, 0.0, l.m.dispersion.max(0.0)];
            g.tex1[0] = -1;
            g.vreg = [OPD_NONE; 4];
            match l.weight {
                Input::Const(v) => g.film[3] = v[0].max(0.0),
                w => g.reg2[3] = if prog[1] > 0 { w.reg() } else { OPD_NONE },
            }
            gmats.push(g);
            emit.push(None);
        }
    }
    if code.is_empty() {
        code.push([0; crate::scene::INST_WORDS]);
    }
    if consts.is_empty() {
        consts.push([0.0; 4]);
    }
    (gmats, emit, any_alpha, code, consts)
}

/// 障子越しの光（段階 31）のセルの表
struct TlCells {
    /// セル（ワールドの頂点）。v0.w = インスタンス番号, v1.w = 三角形番号（どちらもビットのまま）, v2.w = 選ぶ確率
    cells: Vec<[[f32; 4]; 3]>,
    /// 選ぶ確率の累積（セルの数 + 1）
    cdf: Vec<f32>,
    /// インスタンスごとの三角形の表（GInstance.emit[2] から）: x 最初のセル, y 1 辺の分け方の数（0 = Translucent でない）
    tri: Vec<[u32; 2]>,
    /// セルの数（0 = 使わない）
    n: u32,
    /// セルの面積（下見の後に選ぶ確率を作り直すとき使う）
    areas: Vec<f64>,
}

/// セルの大きさの目安（m）と、セルの数の上限
const TL_CELL: f32 = 0.12;
const TL_MAX_CELLS: usize = 1 << 16;

/// マテリアルごとに、Translucent BSDF か拡散透過を持つか（葉も見る）
fn translucent_mats(gmats: &[GMaterial]) -> Vec<bool> {
    let is_tl = |g: &GMaterial| g.tex1[3] & 4 != 0 && (g.aniso[2] as u32) & (BSDF_TRANSLUCENT | BSDF_DTRANS) != 0;
    gmats.iter().map(|m| is_tl(m) || (0..m.mix[1]).any(|i| gmats.get((m.mix[0] + i) as usize).is_some_and(is_tl))).collect()
}

/// Translucent BSDF を持つマテリアル（葉も見る）の三角形を、1 辺を n 等分した n² 個の小さな三角形（セル）に分け、
/// 面積に比例した確率で選ぶ表を作る。シェーダーは、部屋の中の点からこのセルの上の点を選び、そこから空・太陽へ
/// もう 1 本影の光線を飛ばす（障子越しの光を、BSDF でたまたま障子に当たるのを待たずに数える）
fn translucent_cells(ginsts: &mut [GInstance], gpu: &[GpuMesh], slots: &[u32], gmats: &[GMaterial]) -> TlCells {
    let mat_tl = translucent_mats(gmats);
    let mut cells: Vec<[[f32; 4]; 3]> = Vec::new();
    let mut tri: Vec<[u32; 2]> = Vec::new();
    let mut areas: Vec<f64> = Vec::new();
    let mut over = false;
    for (ii, gi) in ginsts.iter_mut().enumerate() {
        gi.emit[2] = u32::MAX;
        if gi.info[3] & 2 != 0 || over {
            continue; // 合わせた形状（メンバーのほうで数える）
        }
        if gi.emit[3] != 0 || gpu[gi.info[0] as usize].mot.is_some() {
            continue; // 露光の間に動く面（段階 122）は、セルの場所が決まらないので、ふつうの面として描く
        }
        let ms = &slots[gi.info[1] as usize..(gi.info[1] + gi.info[2]) as usize];
        if !ms.iter().any(|&k| mat_tl.get(k as usize).copied().unwrap_or(false)) {
            continue;
        }
        let g = &gpu[gi.info[0] as usize];
        let base = tri.len();
        gi.emit[2] = base as u32;
        tri.resize(base + g.ntri, [0, 0]);
        let xf = |p: [f32; 3]| -> V3 { std::array::from_fn(|r| gi.m[r][0] * p[0] + gi.m[r][1] * p[1] + gi.m[r][2] * p[2] + gi.m[r][3]) };
        let pos = g.positions();
        let tri_slot = g.slots();
        for t in 0..g.ntri {
            let k = ms[(tri_slot[t] as usize).min(ms.len() - 1)];
            if !mat_tl.get(k as usize).copied().unwrap_or(false) {
                continue;
            }
            let (p0, p1, p2) = (xf(pos[3 * t]), xf(pos[3 * t + 1]), xf(pos[3 * t + 2]));
            let area = 0.5 * length(cross(sub(p1, p0), sub(p2, p0)));
            if area.is_nan() || area <= 0.0 {
                continue;
            }
            let n = ((area.sqrt() / TL_CELL).ceil() as usize).clamp(1, 16);
            if cells.len() + 2 * n * n > TL_MAX_CELLS {
                over = true;
                break;
            }
            tri[base + t] = [cells.len() as u32, n as u32];
            let (e1, e2) = (sub(p1, p0), sub(p2, p0));
            let at = |i: usize, j: usize| -> V3 { add(p0, add(mul(e1, i as f32 / n as f32), mul(e2, j as f32 / n as f32))) };
            // セルの番号 = 最初のセル + (i·n + j)·2 + 下向き。i は p1 の向き、j は p2 の向き
            for i in 0..n {
                for j in 0..n {
                    for down in 0..2 {
                        let v = if down == 0 && i + j < n {
                            [at(i, j), at(i + 1, j), at(i, j + 1)]
                        } else if down == 1 && i + j + 1 < n {
                            [at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]
                        } else {
                            [p0; 3] // 使わない番号（選ばれない）
                        };
                        let a = 0.5 * length(cross(sub(v[1], v[0]), sub(v[2], v[0]))) as f64;
                        cells.push([
                            [v[0][0], v[0][1], v[0][2], f32::from_bits(ii as u32)],
                            [v[1][0], v[1][1], v[1][2], f32::from_bits(t as u32)],
                            [v[2][0], v[2][1], v[2][2], 0.0],
                        ]);
                        areas.push(if a.is_finite() { a } else { 0.0 });
                    }
                }
            }
        }
    }
    let total: f64 = areas.iter().sum();
    let mut cdf = vec![0f32];
    let mut n = 0;
    if !over && total > 0.0 {
        let mut acc = 0f64;
        for (c, &a) in cells.iter_mut().zip(&areas) {
            let p = a / total;
            acc += p;
            cdf.push(acc as f32);
            c[2][3] = p as f32;
        }
        *cdf.last_mut().unwrap() = 1.0;
        n = cells.len() as u32;
    } else {
        for gi in ginsts.iter_mut() {
            gi.emit[2] = u32::MAX;
        }
    }
    if cells.is_empty() {
        cells.push([[0.0; 4]; 3]);
        cdf.push(1.0);
    }
    if tri.is_empty() {
        tri.push([0, 0]);
    }
    TlCells { cells, cdf, tri, n, areas }
}

/// BSDF の値を GMaterial に詰める（マテリアル自身と葉で共通。発光・アルファのフラグは flags で渡す）
fn pack_bsdf(m: &Material, prog: [u32; 4], mut flags: i32) -> GMaterial {
    let tex = |i: &Input| i.tex();
    let ch = |i: &Input| i.channel() as i32;
    // 段階 12 で足した BSDF の値（異方性・薄膜・シーン・Oren-Nayar・フラグ）を使うか。使わなければシェーダーは読まない
    if m.bsdf_flags != 0
        || !matches!(m.anisotropic, Input::Const(_))
        || m.anisotropic.scalar_or(0.0) != 0.0
        || !matches!(m.aniso_rotation, Input::Const(_))
        || m.aniso_rotation.scalar_or(0.0) != 0.0
        || m.diffuse_roughness != 0.0
        || m.thin_film_thickness > 0.0
        || m.sheen_weight > 1e-5
        || m.diffuse_transmission.iter().any(|&v| v > 0.0)
    {
        flags |= 4;
    }
    if !m.bump_correction {
        flags |= 32;
    }
    let reg = |i: &Input| if prog[1] > 0 { i.reg() } else { OPD_NONE };
    let nrm = if prog[1] > 0 { m.normal.unwrap_or(OPD_NONE) } else { OPD_NONE };
    // 導体（Physical Conductor）は n をベースカラー、k をスペキュラーティントの場所に入れて送る
    // （Mix Shader でほかと混ざってメタリックが 1 でないときは、拡散がベースカラーを使うので F82 に戻す）
    let mut bsdf_flags = m.bsdf_flags;
    // 拡散透過（段階 31）: 色はスペキュラーティントの場所に入れる（merge_lambert で作る、スペキュラーのない拡散だけの
    // BSDF なので空いている。GPU の面の値を増やさないため）
    let dtrans = m.diffuse_transmission.iter().any(|&v| v > 0.0);
    if dtrans {
        bsdf_flags |= BSDF_DTRANS;
    }
    // 和紙（段階 33）: 拡散透過（Translucent だけの BSDF も）があるときだけ
    let mut washi = [0.0f32; 4];
    if let Some(w) = m.washi.filter(|_| dtrans || bsdf_flags & BSDF_TRANSLUCENT != 0) {
        bsdf_flags |= BSDF_WASHI;
        // 広がり σ（標準偏差）の von Mises-Fisher 分布の κ = 1 / σ²（小さな角度では 2 次元の正規分布と同じ）
        washi = [w.direct, 1.0 / (w.spread * w.spread), w.fiber, w.fiber_size];
    }
    // い草（段階 34）: 拡散透過・Translucent・Refraction のない BSDF だけ（金属・ガラス・コート・シーンの値は使わない）
    let mut igusa = [0.0f32; 4];
    if let Some(g) = m.igusa.filter(|_| !dtrans && bsdf_flags & (BSDF_TRANSLUCENT | BSDF_REFR_ONLY) == 0) {
        bsdf_flags |= BSDF_IGUSA | (g.dir << BSDF_IGUSA_DIR_SHIFT);
        flags |= 4;
        igusa = [g.diameter, g.me, g.depth, g.var];
    }
    // 唐紙（段階 38）: 拡散透過・透過・サブサーフェス・コートのない、不透明な BSDF だけ（薄膜の場所に値を入れるので、薄膜は使わない）
    let (mut kara, mut kara2) = ([0.0f32; 4], [0.0f32; 4]);
    // い草の織りのゆらぎ（段階 48）。唐紙とは一緒に使わないので、その場所に入れる
    if bsdf_flags & BSDF_IGUSA != 0 {
        kara[0] = m.igusa.map_or(0.0, |g| g.yure);
    }
    if let Some(k) = m.karakami.filter(|_| karakami_ok(m)) {
        bsdf_flags |= BSDF_KARAKAMI;
        flags |= 4;
        kara = [k.amount, k.spread, k.flake, k.mura];
        kara2 = [k.pattern as f32, k.size, k.pitch, 0.0];
    }
    // 磨いた板と土壁（段階 40）: 唐紙と同じく、不透明な BSDF だけ（両方が入っていれば板）
    let mut ita = [[0.0f32; 4]; 3];
    if ita_ok(m) {
        if let Some(g) = m.ita {
            bsdf_flags |= BSDF_ITA | (g.dir << BSDF_IGUSA_DIR_SHIFT);
            flags |= 4;
            ita = [[g.width, g.length, g.ring, g.contrast], [g.fiber, g.spread, g.figure, g.polish], [g.path, g.mura, g.warp, g.yase]];
            // 風化（段階 69）: 板は唐紙と一緒に使わないので、その場所に入れる
            kara = [g.bleach, g.dirt, g.knots, g.gap];
            kara2 = [g.ame, g.ame_top, g.ame_fade, g.ware];
        } else if let Some(g) = m.tsuchi {
            bsdf_flags |= BSDF_TSUCHI;
            flags |= 4;
            ita = [[g.grain, g.relief, g.trowel, g.mura], [g.straw, g.straw_size, 0.2, 12f32.to_radians()], [0.0; 4]];
        }
    }
    // 箔（段階 41）: 板・土壁がなければ。下地は不透明な BSDF だけ
    if let Some(g) = m.haku.filter(|_| haku_ok(m)) {
        bsdf_flags |= BSDF_HAKU | (g.metal << BSDF_HAKU_SHIFT);
        flags |= 4;
        // 微小面の傾きの標準偏差（1 方向）σ → GGX の α = √2 tan σ
        let alpha = (std::f32::consts::SQRT_2 * g.spread.tan()).clamp(1e-3, 1.0);
        let thr = if g.wear > 0.0 { crate::karakami::quantile(1.0 - g.wear as f64) as f32 } else { 1e9 };
        ita = [[g.size, g.ashi, alpha, g.wrinkle.tan()], [thr, g.mura, g.pattern as f32, g.amount], [g.piece, g.noge, g.kasumi, 0.0]];
    }
    // 釉薬（段階 47）
    if let Some(g) = m.yu.filter(|_| yu_ok(m)) {
        bsdf_flags |= BSDF_RADEN;
        flags |= 4;
        ita = [[g.thick, g.edge, g.edge_min, g.mura], [g.dense, g.scatter, 6.0, 4.0 * g.fine], [g.crack, g.crack_width, g.stain, g.metal as f32]];
        kara = [g.foot.unwrap_or(-1e30), g.wave, g.bead, g.yellow];
        kara2 = [g.pit, 0.0, 0.0, 0.0];
        // 窯（段階 50）: 厚さ・色・黄みは形状の属性から読み、濁り・貫入・面の粗さは焼き方から決まる
        if let Some(k) = &g.kama {
            let f = k.fire();
            let thick = (g.thick + k.ash).max(0.1) as f64 * 1e-3;
            let metal = if k.co > 0.0 { 2 } else if k.cu > 0.0 { 1 } else { 0 };
            ita = [[g.thick, 0.0, 1.0, 0.0], [0.0, f.scatter as f32, 6.0, f.power as f32], [f.crack_spacing(k.body as f64, thick) as f32, g.crack_width, g.stain, metal as f32]];
            kara = [-1e30, 0.0, 0.0, 0.0];
            kara2 = [g.pit, f.matte as f32, 1.0, f.crack_min(k.body as f64) as f32 * 1e3];
            // 油滴（段階 51）
            let n = f.spots * k.spot as f64;
            if n > 1e-3 {
                let size = k.spot_size.max(0.1) * 1e-3;
                igusa = [size, n.min(3.0) as f32, f.stretch(thick, size as f64) as f32, k.film];
                // 高さの差 d の波の標準偏差は d / (2√2)
                washi = [k.halo * 1e-3, k.core, k.wrinkle.max(100.0), k.depth / 8f32.sqrt()];
            }
        }
    }
    // 織物（段階 49）: い草とは一緒に使わないので、その場所にも入れる
    if let Some(g) = m.ori.filter(|_| ori_ok(m)) {
        bsdf_flags |= BSDF_RADEN;
        flags |= 4;
        let alpha = (std::f32::consts::SQRT_2 * g.foil_spread.tan()).clamp(1e-3, 1.0);
        ita = [
            [g.warp, g.weft, g.bend.tan(), g.round.tan()],
            [g.n as f32, g.step as f32, 7.0, g.thread as f32],
            [g.pattern as f32, g.size, g.line, g.yure],
        ];
        let wc = g.weft_color.unwrap_or([-1.0; 3]);
        kara = [wc[0], wc[1], wc[2], (g.dir + if g.uv { 4 } else { 0 }) as f32];
        kara2 = [g.color[0], g.color[1], g.color[2], g.uv_scale];
        washi = [g.hata, g.fushi, 0.0, 0.0];
        // θh の標準偏差 γv → 出る角度の標準偏差 2 γv
        igusa = [g.lustre, 2.0 * g.spread, alpha, g.foil_twist.tan()];
    }
    // 透き漆と蒔絵（段階 46）
    if let Some(g) = m.urushi.filter(|_| urushi_ok(m)) {
        bsdf_flags |= BSDF_RADEN;
        flags |= 4;
        ita = [
            [g.thick * g.dense, g.edge, g.edge_min, g.mura],
            [g.size, g.tilt.tan(), (3 + g.powder) as f32, g.amount],
            [g.polish, g.kasumi, g.metal as f32, g.dense],
        ];
    }
    // 螺鈿の貝（段階 45）
    if let Some(g) = m.raden.filter(|_| raden_ok(m)) {
        bsdf_flags |= BSDF_RADEN;
        flags |= 4;
        let alpha = (std::f32::consts::SQRT_2 * g.spread.tan()).clamp(1e-3, 1.0);
        ita = [
            [g.period, g.var, g.wave.tan(), g.wave_size],
            [alpha, crate::raden::sigma_coord(g.sigma), g.pattern as f32, g.body],
            [g.piece, g.gap, -(1.0 - g.amount).ln(), 0.0],
        ];
    }
    // 濡れ（段階 42）: 割合は、標準正規分布に近い雑音のしきい値にする
    if let Some(g) = m.nure.filter(|_| nure_ok(m)) {
        bsdf_flags |= BSDF_NURE;
        flags |= 4;
        let thr = |p: f32| match p {
            p if p <= 0.0 => -1e9,
            p if p >= 1.0 => 1e9,
            p => crate::karakami::quantile(p as f64) as f32,
        };
        ita = [[thr(g.amount), g.patch, g.soak, g.smooth], [(g.rough * g.rough).max(1e-4), thr(g.puddle), g.puddle_size, 0.0], [0.0; 4]];
    }
    // 雪（段階 53）: ほかの素材の上に載る
    let mut yuki = [[0.0; 4]; 2];
    if let Some(g) = m.yuki {
        flags |= 64;
        yuki = g.gpu();
    }
    // 葉（段階 54）: ほかの素材の設定がなければ。面の艶はコートのローブで描く
    let (mut coat, mut p1) = ([m.coat_tint[0], m.coat_tint[1], m.coat_tint[2], m.coat_weight], [m.coat_roughness, m.coat_ior, m.sheen_weight, m.normal_strength]);
    let ha = m.ha.map(|g| g.gpu()).or(m.hana.map(|g| g.gpu())).filter(|_| ha_ok(m));     // 花びら（段階 55）も同じ場所に入れる
    if let Some(g) = ha {
        bsdf_flags &= !(BSDF_DTRANS | BSDF_WASHI | BSDF_TRANSLUCENT | BSDF_METAL_MASK | BSDF_REFR_ONLY);
        flags |= 128 | 4;
        ita = g;
        coat = [1.0; 4];
        p1 = [m.roughness.scalar_or(0.4), m.ior, 0.0, m.normal_strength];
    }
    // 分光反射率の形（段階 35）
    if m.spec_shape != 0 && ha.is_none() {
        bsdf_flags |= m.spec_shape << BSDF_SHAPE_SHIFT;
        flags |= 4;
    }
    let conductor = bsdf_flags & BSDF_METAL_MASK == BSDF_METAL_CONDUCTOR;
    let conductor = conductor && matches!(m.metallic, Input::Const(v) if v[0] >= 1.0);
    if bsdf_flags & BSDF_METAL_MASK == BSDF_METAL_CONDUCTOR && !conductor {
        bsdf_flags &= !BSDF_METAL_MASK;
    }
    let bc = if conductor { m.conductor_n } else { m.base_color.color() };
    let st = if conductor {
        m.conductor_k
    } else if dtrans {
        m.diffuse_transmission
    } else {
        m.specular_tint
    };
    GMaterial {
        base: [bc[0], bc[1], bc[2], m.metallic.scalar()],
        p0: [m.roughness.scalar(), m.ior, m.transmission.scalar(), m.alpha.scalar()],
        spec: [st[0], st[1], st[2], m.specular_level],
        coat,
        p1,
        emission: [0.0, 0.0, 0.0, m.dispersion.max(0.0)],
        tex0: [tex(&m.base_color), tex(&m.metallic), tex(&m.roughness), tex(&m.alpha)],
        tex1: [-1, m.normal_map, m.pass_index as i32, flags],
        chan: [ch(&m.base_color), ch(&m.metallic), ch(&m.roughness), ch(&m.alpha)],
        reg0: [reg(&m.base_color), reg(&m.metallic), reg(&m.roughness), reg(&m.alpha)],
        reg1: [OPD_NONE, nrm, reg(&m.transmission), OPD_NONE],
        prog,
        sss: [m.sss.radius[0], m.sss.radius[1], m.sss.radius[2], if m.sss.method > 0 { m.sss.weight } else { 0.0 }],
        sss2: [m.sss.anisotropy, m.sss.ior, m.sss.alpha, m.sss.method as f32],
        aniso: [m.anisotropic.scalar_or(0.0), m.aniso_rotation.scalar_or(0.0), bsdf_flags as f32, m.diffuse_roughness],
        film: [m.thin_film_thickness, m.thin_film_ior, m.sheen_roughness, 0.0],
        sheen: {
            // Cycles: Sheen Weight が CLOSURE_WEIGHT_CUTOFF（1e-5）以下ならシーンなし
            let w = if m.sheen_weight > 1e-5 { m.sheen_weight } else { 0.0 };
            [w * m.sheen_tint[0].max(0.0), w * m.sheen_tint[1].max(0.0), w * m.sheen_tint[2].max(0.0), 0.0]
        },
        reg2: [
            if prog[1] > 0 { m.tangent.unwrap_or(OPD_NONE) } else { OPD_NONE },
            reg(&m.anisotropic),
            reg(&m.aniso_rotation),
            OPD_NONE,
        ],
        washi,
        igusa,
        kara,
        kara2,
        ita,
        yuki,
        ..Default::default()
    }
}

/// ライトツリーの光源の番号で「三角形」を表す印
const TRI_BIT: u32 = 1 << 31;

/// 点・スポット・エリアのライトをライトツリーの光源にする（サンは入れない）
fn light_prim(l: &GLight, index: u32) -> Option<lighttree::Prim> {
    use std::f32::consts::{FRAC_PI_2, PI};
    let pos = [l.pos[0], l.pos[1], l.pos[2]];
    let dir = [l.dir[0], l.dir[1], l.dir[2]];
    let avg = (l.strength[0] + l.strength[1] + l.strength[2]) / 3.0;
    let mask = l.link[0] as u64 | (l.link[1] as u64) << 32;
    match l.pos[3] as i32 {
        // 炎（4）は高さの半分を半径とする球、薪の火（5。段階 63）と花火（6。段階 68）は塊・線分を囲む球として扱う
        6 if avg <= 0.0 => None,
        0 | 2 | 4 | 5 | 6 => {
            // 放射強度 I（半径ありは放射輝度 × πr²）
            let r = l.dir[3];
            let energy = if r > 0.0 { avg * PI * r * r } else { avg };
            let pts = [sub(pos, [r; 3]), add(pos, [r; 3])];
            let c = if l.pos[3] != 2.0 {
                lighttree::cone([0.0, 0.0, 1.0], PI, FRAC_PI_2)
            } else {
                lighttree::cone(dir, 0.0, l.spot[0].clamp(-1.0, 1.0).acos())
            };
            let mut p = lighttree::Prim::new(&pts, c, energy, mask, index);
            p.centroid = pos;
            Some(p)
        }
        3 => {
            // 片面のエリア: 正面の放射強度 L·A
            let u = [l.u[0] * 0.5, l.u[1] * 0.5, l.u[2] * 0.5];
            let v = [l.v[0] * 0.5, l.v[1] * 0.5, l.v[2] * 0.5];
            let pts = [add(add(pos, u), v), add(sub(pos, u), v), sub(add(pos, u), v), sub(sub(pos, u), v)];
            let mut p = lighttree::Prim::new(&pts, lighttree::cone(dir, 0.0, FRAC_PI_2), avg * l.v[3], mask, index);
            p.centroid = pos;
            Some(p)
        }
        _ => None,
    }
}

/// 薪の火（段階 63）の塊を GPU に並べたもの（シェーダーの maki_blob・maki_chunk・maki_cdf）
#[derive(Default)]
struct MakiData {
    blob: Vec<[f32; 4]>,
    /// 球 1 つに 2 つ: 囲む球（中心, 半径）, まとめたガウスの中心
    chunk: Vec<[f32; 4]>,
    /// まとめたガウスの（明るさの和, 1/σ², 正規化の係数）。chunk の後ろに足して GPU に送る
    chunk_g: Vec<[f32; 4]>,
    cdf: Vec<f32>,
    /// 煙（段階 66）の塊（ワールド）。build_lights の最後に smoke_gpu で並べる
    puffs: Vec<crate::maki::Puff>,
    /// シェーダーの smoke_puff: 塊 1 つに float4 が 2 つ（中心, σ / 断面積, 0, 0, 0）
    smoke_puff: Vec<[f32; 4]>,
    /// シェーダーの smoke_chunk: [0] = (球の数（uint のビット）, 0, 0, 0)、[1] = 全体を囲む球、[2..] = 32 個ずつを囲む球
    smoke_chunk: Vec<[f32; 4]>,
    /// 花火（段階 68）の線分: 1 つに float4 が 4 つ（p0, 光の割合 w0）, (p1, w1), (RGB の色, 0), (温度か −2 − 色の番号, 倍率, 0, 0)。
    /// w は 1 m あたりの光の量を、玉全体の光の量で割ったもの
    hseg: Vec<[f32; 4]>,
    /// 星（か昇り曲導）のまとまり: 1 つに float4 が 3 つ（カプセルの端 a, 半径）, (端 b, 0), (最初の線分の番号, 線分の数（uint のビット）, 0, 0)
    hstar: Vec<[f32; 4]>,
    /// 線分を光の量で選ぶ累積分布（玉ごとに 0〜1）
    hcdf: Vec<f32>,
}

impl MakiData {
    /// 花火の玉 1 発を並べる。返り値は (最初の星, 星の数, 最初の線分, 線分の数)
    fn push_hanabi(&mut self, f: &crate::hanabi::Fire) -> [u32; 4] {
        let (s0, g0) = ((self.hstar.len() / 3) as u32, (self.hseg.len() / 4) as u32);
        let total = f.candela.max(1e-30);
        let mut acc = 0.0f64;
        for q in &f.segs {
            let (rgb, t, k) = crate::hanabi::code_color(q.code);
            self.hseg.push([q.p0[0], q.p0[1], q.p0[2], (q.w0 as f64 / total) as f32]);
            self.hseg.push([q.p1[0], q.p1[1], q.p1[2], (q.w1 as f64 / total) as f32]);
            self.hseg.push([rgb[0], rgb[1], rgb[2], 0.0]);
            self.hseg.push([t, k, 0.0, 0.0]);
            acc += 0.5 * (q.w0 + q.w1) as f64 * crate::hanabi::seg_len(q);
            self.hcdf.push((acc / total) as f32);
        }
        if let Some(c) = self.hcdf.last_mut().filter(|_| !f.segs.is_empty()) {
            *c = 1.0;
        }
        for st in &f.stars {
            self.hstar.push([st.a[0], st.a[1], st.a[2], st.r]);
            self.hstar.push([st.b[0], st.b[1], st.b[2], 0.0]);
            self.hstar.push([f32::from_bits(g0 + st.first), f32::from_bits(st.count), 0.0, 0.0]);
        }
        [s0, f.stars.len() as u32, g0, f.segs.len() as u32]
    }

    /// 煙の塊を、近いものが同じ組に入るように並べ（モートン順）、32 個ずつを囲む球を作る
    fn smoke_gpu(&mut self) {
        const N: usize = 32;
        let mut b: Vec<crate::maki::Puff> = self.puffs.iter().copied().filter(|p| p.e > 0.0).collect();
        self.smoke_chunk = vec![[f32::from_bits(0), 0.0, 0.0, 0.0], [0.0; 4]];
        self.smoke_puff.clear();
        if b.is_empty() {
            return;
        }
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for x in &b {
            for i in 0..3 {
                lo[i] = lo[i].min(x.c[i]);
                hi[i] = hi[i].max(x.c[i]);
            }
        }
        let spread = |mut v: u64| {
            v = (v | (v << 16)) & 0x0300_00ff;
            v = (v | (v << 8)) & 0x0300_f00f;
            v = (v | (v << 4)) & 0x030c_30c3;
            (v | (v << 2)) & 0x0924_9249
        };
        let q = |c: [f32; 3], i: usize| (((c[i] - lo[i]) / (hi[i] - lo[i]).max(1e-6)) * 1023.0).clamp(0.0, 1023.0) as u64;
        b.sort_by_key(|x| spread(q(x.c, 0)) | spread(q(x.c, 1)) << 1 | spread(q(x.c, 2)) << 2);
        while b.len() % N != 0 {
            b.push(crate::maki::Puff { c: b[b.len() - 1].c, s: 0.01, e: 0.0 });
        }
        // 4σ より離れた塊は数えない（シェーダーの smoke_one の q > 16）
        let dist = |a: [f32; 3], c: [f32; 3]| ((a[0] - c[0]).powi(2) + (a[1] - c[1]).powi(2) + (a[2] - c[2]).powi(2)).sqrt();
        let mut all = Vec::new();
        for ch in b.chunks(N) {
            let live: Vec<&crate::maki::Puff> = ch.iter().filter(|x| x.e > 0.0).collect();
            let n = live.len() as f32;
            let c: [f32; 3] = std::array::from_fn(|i| live.iter().map(|x| x.c[i]).sum::<f32>() / n);
            let r = live.iter().map(|x| dist(x.c, c) + 4.0 * x.s).fold(0.0f32, f32::max);
            self.smoke_chunk.push([c[0], c[1], c[2], r]);
            all.push([c[0], c[1], c[2], r]);
        }
        let n = all.len() as f32;
        let c: [f32; 3] = std::array::from_fn(|i| all.iter().map(|x| x[i]).sum::<f32>() / n);
        let r = all.iter().map(|x| dist([x[0], x[1], x[2]], c) + x[3]).fold(0.0f32, f32::max);
        self.smoke_chunk[0][0] = f32::from_bits(all.len() as u32);
        self.smoke_chunk[1] = [c[0], c[1], c[2], r];
        for x in &b {
            self.smoke_puff.push([x.c[0], x.c[1], x.c[2], x.s]);
            self.smoke_puff.push([x.e, 0.0, 0.0, 0.0]);
        }
    }

    /// シェーダーの maki_chunk: 球 1 つに float4 が 3 つ（囲む球, ガウスの中心, ガウスの係数）
    fn gpu_chunks(&self) -> Vec<[f32; 4]> {
        (0..self.chunk_g.len()).flat_map(|i| [self.chunk[2 * i], self.chunk[2 * i + 1], self.chunk_g[i]]).collect()
    }

    /// 1 つのライトの塊を足し、最初の球の番号と球の数を返す
    fn push(&mut self, fire: &crate::maki::Fire) -> (u32, u32) {
        let c0 = (self.chunk.len() / 2) as u32;
        // 球ごとに、中の塊をまとめた 1 つの丸いガウス（明るさの和, 1/σ², 正規化の係数）も入れる。光源サンプリングの確率の近似に使う
        // （MIS の重みは、光源と BSDF の両方で同じ近似を使えば偏らない）
        for (ch, bs) in fire.chunks.iter().zip(fire.blobs.chunks(crate::maki::CHUNK)) {
            let ws: f64 = bs.iter().map(|b| b.w as f64).sum();
            let mut m = [0.0f64; 3];
            for b in bs {
                for i in 0..3 {
                    m[i] += b.w as f64 * b.c[i] as f64;
                }
            }
            let m = m.map(|x| x / ws.max(1e-30));
            let var: f64 = bs
                .iter()
                .map(|b| {
                    let d2: f64 = (0..3).map(|i| (b.c[i] as f64 - m[i]).powi(2)).sum();
                    b.w as f64 * (d2 + 2.0 * (b.s_perp as f64).powi(2) + (b.s_par as f64).powi(2))
                })
                .sum::<f64>()
                / (3.0 * ws.max(1e-30));
            let var = var.max(1e-8);
            let norm = (2.0 * std::f64::consts::PI * var).powf(-1.5);
            self.chunk.push(*ch);
            self.chunk.push([m[0] as f32, m[1] as f32, m[2] as f32, 0.0]);
            self.chunk_g.push([ws as f32, (1.0 / var) as f32, norm as f32, 0.0]);
        }
        let mut acc = 0.0f64;
        let total: f64 = fire.blobs.iter().map(|b| b.w as f64).sum();
        for b in &fire.blobs {
            let (sp, sa) = (b.s_perp.max(1e-5), b.s_par.max(1e-5));
            let norm = 1.0 / ((2.0 * std::f32::consts::PI).powf(1.5) * sp * sp * sa);
            // 火の粉は灰色体の光（段階 65）。シェーダーには、倍率の符号で知らせる（負なら灰色体、プランクの式の倍率）
            let (rgb, k) = if b.gray {
                (crate::maki::gray_rgb(b.t), -crate::scene::planck_scale(b.t))
            } else {
                (crate::maki::soot_rgb(b.t), crate::maki::soot_scale(b.t))
            };
            let rgb = rgb.map(|c| c.max(0.0));
            self.blob.push([b.c[0], b.c[1], b.c[2], b.w]);
            self.blob.push([b.a[0], b.a[1], b.a[2], 1.0 / (sa * sa) - 1.0 / (sp * sp)]);
            self.blob.push([1.0 / (sp * sp), norm, b.t, k]);
            self.blob.push([rgb[0], rgb[1], rgb[2], sa]);
            acc += b.w as f64;
            self.cdf.push(if b.w > 0.0 { (acc / total) as f32 } else { (acc / total).max(1.0) as f32 });
        }
        // 最後の明るさのある塊を 1 にそろえる（後ろの埋めた塊も 1）
        if let Some(i) = fire.blobs.iter().rposition(|b| b.w > 0.0) {
            let base = self.cdf.len() - fire.blobs.len();
            for v in &mut self.cdf[base + i..] {
                *v = 1.0;
            }
        }
        (c0, fire.chunks.len() as u32)
    }
}

/// ライトを GPU の形にする（Cycles と同じ単位換算）
fn build_lights(sc: &Scene) -> (Vec<GLight>, MakiData) {
    let mut glights = Vec::new();
    let mut maki = MakiData::default();
    for l in &sc.lights {
        let mut gl = GLight { ext: [u32::MAX, l.link.lightgroup, 0, 0], link: mask_words(&l.link), ..Default::default() };
        // 色温度（段階 36）: スペクトルで描くときは温度を渡してシェーダーがプランクの式で求める。RGB なら温度の色を掛ける
        let mut s = l.strength;
        if l.akari > 0 {
            // 灯のスペクトル（段階 73）: スペクトルで描くときは −20 − 灯の番号を温度の所に入れる。RGB なら灯の色を掛ける
            let i = (l.akari - 1) as usize;
            if sc.settings.light_fx.spectral {
                gl.ext[2] = (-20.0f32 - i as f32).to_bits();
                gl.ext[3] = crate::akari::scale(i).to_bits();
            } else {
                let c = crate::akari::rgb(i);
                s = std::array::from_fn(|k| s[k] * c[k].max(0.0));
            }
        } else if l.temperature > 0.0 {
            if sc.settings.light_fx.spectral {
                gl.ext[2] = l.temperature.to_bits();
                gl.ext[3] = planck_scale(l.temperature).to_bits();
            } else {
                let c = blackbody_rec709(l.temperature);
                s = std::array::from_fn(|i| s[i] * c[i].max(0.0));
            }
        }
        gl.pos = [l.pos[0], l.pos[1], l.pos[2], 0.0];
        gl.dir = [l.dir[0], l.dir[1], l.dir[2], 0.0];
        match l.kind {
            LightKind::Point | LightKind::Spot => {
                gl.pos[3] = if l.kind == LightKind::Point { 0.0 } else { 2.0 };
                // 放射強度 I = P / 4π [W/sr]
                let i = mul(s, 1.0 / (4.0 * std::f32::consts::PI));
                let r = l.radius;
                gl.dir[3] = r;
                let v = if r > 0.0 { mul(i, 1.0 / (std::f32::consts::PI * r * r)) } else { i };
                gl.strength = [v[0], v[1], v[2], 0.0];
                let ch = (l.spot_size * 0.5).cos();
                gl.spot = [ch, (1.0 - ch) * l.spot_blend, 1.0, if l.soft_falloff { 1.0 } else { 0.0 }];
            }
            LightKind::Sun => {
                gl.pos[3] = 1.0;
                let half = l.sun_angle * 0.5;
                if half < 1e-4 {
                    gl.strength = [s[0], s[1], s[2], 0.0];
                    gl.spot = [0.0, 0.0, 1.0, 0.0];
                } else {
                    // 放射照度 S を出す一様な円盤の放射輝度
                    let k = 1.0 / (std::f32::consts::PI * half.sin().powi(2));
                    gl.strength = [s[0] * k, s[1] * k, s[2] * k, 0.0];
                    // w: 1 − cos(半角) を 2 sin²(半角 / 2) で求める（角度が小さいとき、float の 1 − cos は桁が落ちる。段階 33 の直し）
                    let om = 2.0 * (half as f64 * 0.5).sin().powi(2);
                    gl.spot = [0.0, 0.0, half.cos(), om as f32];
                }
            }
            LightKind::Area => {
                gl.pos[3] = 3.0;
                let area = if l.ellipse {
                    std::f32::consts::PI * 0.25 * l.size_u * l.size_v
                } else {
                    l.size_u * l.size_v
                }
                .max(1e-8);
                let u = mul(l.axis_u, l.size_u);
                let v = mul(l.axis_v, l.size_v);
                gl.u = [u[0], u[1], u[2], if l.ellipse { 1.0 } else { 0.0 }];
                gl.v = [v[0], v[1], v[2], area];
                // 放射輝度 L = P / (π A)
                let k = 1.0 / (std::f32::consts::PI * area);
                gl.strength = [s[0] * k, s[1] * k, s[2] * k, 0.0];
            }
            LightKind::Flame(f) if f.maki => {
                // 薪の火（段階 63）: 塊を、今の時刻と露光時間で動かして並べる。色は塊ごとの煤の光なので、ライトは色のない光度にする
                let fx = &sc.settings.light_fx;
                let nz = |v: V3| {
                    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
                    v.map(|x| x / n)
                };
                let up = nz([-l.dir[0], -l.dir[1], -l.dir[2]]);
                let fire = crate::maki::fire(&f, f.sources, fx.time as f64, 0.5 * fx.frame_len as f64, l.pos, up, nz(l.axis_u), nz(l.axis_v));
                let (c0, nc) = maki.push(&fire);
                // 煙（段階 66）
                maki.puffs.extend(crate::maki::smoke(&f, f.sources, fx.time as f64, l.pos, up, nz(l.axis_u), nz(l.axis_v)));
                gl.pos = [fire.center[0], fire.center[1], fire.center[2], 5.0];
                gl.dir[3] = fire.radius;
                gl.u = [f32::from_bits(c0), f32::from_bits(nc), 0.0, 0.0];
                gl.v = [0.0; 4];
                gl.ext[2] = 0;
                gl.ext[3] = 0;
                let s = l.strength;
                let k = 1.0 / (std::f32::consts::PI * fire.radius * fire.radius);
                gl.strength = [s[0] * k, s[1] * k, s[2] * k, 0.0];
            }
            LightKind::Hanabi(h) => {
                // 花火（段階 68）: 描く時刻とシャッターの間の、玉の打ち上げと星の通り道の線分。色は線分ごとなので、ライトは色のない光度にする
                let fx = &sc.settings.light_fx;
                let n = (l.dir[0] * l.dir[0] + l.dir[1] * l.dir[1] + l.dir[2] * l.dir[2]).sqrt().max(1e-12);
                let up = [-l.dir[0] / n, -l.dir[1] / n, -l.dir[2] / n];
                let exposure = if h.exposure > 0.0 { h.exposure } else { 0.5 * fx.frame_len };
                let fire = crate::hanabi::fire(&h, fx.time as f64, exposure as f64, l.pos, up);
                let r = fire.radius.max(1e-3);
                let ids = maki.push_hanabi(&fire);
                gl.pos = [fire.center[0], fire.center[1], fire.center[2], 6.0];
                gl.dir[3] = r;
                gl.u = ids.map(f32::from_bits);
                // 遠くの星は画素より細いので、カメラから見るときは、画素の半分の角度 × 距離 まで太らせる（光の量は変えない）
                let cam = &sc.camera;
                let (w, hw) = (sc.settings.width.max(1), cam.half_extent(sc.settings.width.max(1), sc.settings.height.max(1)).0);
                let kappa = if cam.ortho { 0.0 } else { hw / w as f32 };
                gl.v = [h.flame, kappa, 0.0, 0.0];
                gl.ext[2] = 0;
                gl.ext[3] = 0;
                let i = fire.candela as f32 / crate::scene::LUMINOUS_EFFICACY;
                let k = 1.0 / (std::f32::consts::PI * r * r);
                gl.strength = [i * k, i * k, i * k, 0.0];
            }
            LightKind::Flame(f) => {
                // ライトの原点が根元、ローカルの +Z（dir の逆）が上。位置は炎の真ん中にして、高さの半分を半径とする球の形で渡す
                // ゆらぎ（段階 44）: 高さと光度に倍率を掛け、軸の曲がりを u.yzw（h² の係数）と v（h の係数, w ずれの上限）に入れる
                let half = 0.5 * f.height * f.pose.scale;
                gl.pos = [l.pos[0] - l.dir[0] * half, l.pos[1] - l.dir[1] * half, l.pos[2] - l.dir[2] * half, 4.0];
                gl.dir[3] = half;
                let [b1, b2] = crate::honoo::bend_world(&f.pose, l.axis_u, l.axis_v);
                let len = |a: [f32; 3]| (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
                gl.u = [0.5 * f.width, b2[0], b2[1], b2[2]];
                gl.v = [b1[0], b1[1], b1[2], len(b1) + len(b2)];
                let s = s.map(|s| s * f.pose.scale);
                let k = 1.0 / (std::f32::consts::PI * half * half);
                gl.strength = [s[0] * k, s[1] * k, s[2] * k, 0.0];
            }
        }
        glights.push(gl);
    }
    maki.smoke_gpu();
    (glights, maki)
}

/// 環境テクスチャの重点マップ（w×h の正距円筒、行 0 が上、向きの空間）。Cycles の shade_background_pixels と
/// background_cdf と同じく、画素の中心の向きでワールドを評価し（GPU の env_eval と同じ回転と補間）、
/// RGB の絶対値の平均 × sin θ にする
fn env_importance(t: &crate::scene::Texture, rot: f32, w: usize, h: usize) -> Option<(u32, u32, Vec<f32>, Vec<f32>, Vec<f32>)> {
    use std::f32::consts::PI;
    let (tw, th) = (t.width as i64, t.height as i64);
    let fetch = |x: i64, y: i64| -> [f32; 3] {
        let i = (y * tw + x) as usize;
        match &t.data {
            TexData::Hdr(p) => [p[i][0], p[i][1], p[i][2]],
            TexData::Ldr(p) => {
                let b = p[i].to_le_bytes();
                let f = |c: u8| {
                    let c = c as f32 / 255.0;
                    if t.srgb { srgb_to_lin(c) } else { c }
                };
                [f(b[0]), f(b[1]), f(b[2])]
            }
        }
    };
    // pathtrace.metal の tex_sample_mode（mode 4: 横は繰り返し、縦はクランプ）と同じ
    let sample = |u: f32, v: f32| -> [f32; 3] {
        let fx = u * tw as f32;
        let fy = (1.0 - v) * th as f32;
        let wx = |x: i64| x.rem_euclid(tw);
        let cy = |y: i64| y.clamp(0, th - 1);
        if t.closest {
            return fetch(wx(fx.floor() as i64), cy(fy.floor() as i64));
        }
        let (fx, fy) = (fx - 0.5, fy - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (ax, ay) = (fx - x0, fy - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let (c00, c10) = (fetch(wx(x0), cy(y0)), fetch(wx(x0 + 1), cy(y0)));
        let (c01, c11) = (fetch(wx(x0), cy(y0 + 1)), fetch(wx(x0 + 1), cy(y0 + 1)));
        std::array::from_fn(|k| {
            let a = c00[k] + (c10[k] - c00[k]) * ax;
            let b = c01[k] + (c11[k] - c01[k]) * ax;
            a + (b - a) * ay
        })
    };
    let (cr, sr) = ((-rot).cos(), (-rot).sin());
    let lum: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let (u, v) = ((x as f32 + 0.5) / w as f32, 1.0 - (y as f32 + 0.5) / h as f32);
            let (phi, th) = ((0.5 - u) * 2.0 * PI, (v - 0.5) * PI);
            let d = [th.cos() * phi.cos(), th.cos() * phi.sin(), th.sin()];
            // 回転（env_eval の rotate_z(d, -rotation_z)）→ 正距円筒の UV（dir_to_equirect）
            let dl = [cr * d[0] - sr * d[1], sr * d[0] + cr * d[1], d[2]];
            let tu = 0.5 - dl[1].atan2(dl[0]) * (0.5 / PI);
            let tv = 0.5 + dl[2].clamp(-1.0, 1.0).asin() / PI;
            let c = sample(tu - tu.floor(), tv);
            (c[0].abs() + c[1].abs() + c[2].abs()) / 3.0 * th.cos().max(0.0)
        })
        .collect();
    if !(lum.iter().map(|&v| v as f64).sum::<f64>() > 0.0) {
        return None;
    }
    Some(importance_cdf(w, h, lum))
}

/// Sky Texture の重点マップ（w×h、行 0 が上）。Cycles と同じく画素の中心で評価し、RGB の平均 × sin θ にする。
/// sun guiding のときは太陽の円盤を除く（円盤は別に円錐から選ぶ）
fn sky_importance(sky: &crate::sky::Sky, sun_guiding: bool, w: usize, h: usize) -> Option<(u32, u32, Vec<f32>, Vec<f32>, Vec<f32>)> {
    use std::f32::consts::PI;
    let lum: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let (u, v) = ((x as f32 + 0.5) / w as f32, 1.0 - (y as f32 + 0.5) / h as f32);
            let (phi, th) = ((0.5 - u) * 2.0 * PI, (v - 0.5) * PI);
            let c = sky.eval_ex([th.cos() * phi.cos(), th.cos() * phi.sin(), th.sin()], !sun_guiding);
            (c[0].abs() + c[1].abs() + c[2].abs()) / 3.0 * th.cos().max(0.0)
        })
        .collect();
    if !(lum.iter().map(|&v| v as f64).sum::<f64>() > 0.0) {
        return None;
    }
    Some(importance_cdf(w, h, lum))
}

/// 一日を一度に描く（段階 92）ときの重点マップ: 時刻ごとの空（円盤を除く）を、同じ明るさにそろえて足す
/// （そろえないと、暗い朝夕の時刻に合った向きへ光線が回らない）
fn day_importance(skies: &[crate::sky::Sky], w: usize, h: usize) -> Option<(u32, u32, Vec<f32>, Vec<f32>, Vec<f32>)> {
    let mut lum = vec![0f32; w * h];
    for s in skies {
        let Some((.., pdf)) = sky_importance(s, true, w, h) else { continue };
        lum.iter_mut().zip(&pdf).for_each(|(a, b)| *a += b);
    }
    lum.iter().any(|&v| v > 0.0).then(|| importance_cdf(w, h, lum))
}

/// 明るさ × sin θ の表（w×h、行 0 が上）から、周辺分布・条件付き分布の CDF と画素の pdf を作る
fn importance_cdf(w: usize, h: usize, lum: Vec<f32>) -> (u32, u32, Vec<f32>, Vec<f32>, Vec<f32>) {
    let total: f64 = lum.iter().map(|&v| v as f64).sum();
    let mut marg = vec![0f32; h + 1];
    let mut cond = vec![0f32; h * (w + 1)];
    let mut acc = 0f64;
    for y in 0..h {
        let row: f64 = lum[y * w..(y + 1) * w].iter().map(|&v| v as f64).sum();
        let mut racc = 0f64;
        for x in 0..w {
            racc += lum[y * w + x] as f64;
            cond[y * (w + 1) + x + 1] = if row > 0.0 { (racc / row) as f32 } else { (x + 1) as f32 / w as f32 };
        }
        cond[y * (w + 1) + w] = 1.0;
        acc += row;
        marg[y + 1] = (acc / total) as f32;
    }
    marg[h] = 1.0;
    let scale = (w * h) as f64 / total;
    let pdf: Vec<f32> = lum.iter().map(|&v| (v as f64 * scale) as f32).collect();
    (w as u32, h as u32, marg, cond, pdf)
}

/// Blackman-Harris 窓の逆 CDF（x は [-0.5, 0.5]）
/// 光柱（段階 74）: カメラの光線が層を抜けるとき、板で返して道を続ける確率（地面の雪や灯の頭から来る光を数える）
const KOUCHU_SCATTER: f32 = 0.1;
/// 細氷のきらめきの、結晶が光を返す広がりの半径の上限（rad）。これより大きい灯の見かけの大きさは、ここで止める（平均は変わらない）
const KIRA_SPREAD: f32 = 0.01;
/// ハロ（段階 78）: 灯のハロのきらめき 1 つが運ぶ、結晶に当たった光の割合。六角柱の 1 つの向きで 22° の近くへ出る光の束
/// （出る向きが 1° 以内のもの）の割合を、光線を追って数え、光の量で重みを付けて平均したもの
const HALO_W: f32 = 0.26;
/// 灯のハロ（段階 80）: 光の点の明るさの目安が、いちばん明るい灯のこの倍より暗い灯は、光の点で描かずに平均で数える
const HALO_GLINT_F: f32 = 0.1;
/// 灯のハロ（段階 80）: 光の点の出る数の目安（kira_table の灯ごとの上限 w）が、いちばん多い灯のこの倍より少ない灯も、平均で数える
const HALO_GLINT_N: f32 = 0.25;
/// 結晶で弱まる光（段階 79）: 結晶に当たる光のうち、2° より大きく向きを変える割合（向きのばらばらな六角柱と、板の側面）
const KOUCHU_EXT_R: f32 = 0.76;
const KOUCHU_EXT_P: f32 = 0.66;

/// フィルターの表（256 個）の後ろに、波長を選ぶ表（段階 73）を足す: [256] = 表の点の数（0 = 表なし。ふだんの選び方）、[257..] = 累積。
/// pow は灯の種類ごとの光の量（0 より大きい種類を使う）。BLENDRT_WL_TAB=0 なら表を使わない（比べる用）
///
/// フィルム（段階 115）なら [256] を負の数（-(点の数)、表なしは -1）にし、累積の後ろに波長 → 色の重み（69 × 3）を足す
fn filter_wl_table(pow: &[f64; 7], film: u32) -> Vec<f32> {
    let mut t = filter_table();
    let off = std::env::var("BLENDRT_WL_TAB").as_deref() == Ok("0");
    // 灯の種類ごとに同じ重み: 光の量で重みをつけると、遠くの強い街灯に寄って近くの弱い灯（踏切の灯など）のノイズが増える
    let eq: [f64; 7] = std::array::from_fn(|i| if pow[i] > 0.0 { 1.0 } else { 0.0 });
    match crate::akari::wl_table(&eq).filter(|_| !off) {
        Some(c) => {
            t.push(c.len() as f32);
            t.extend(c);
        }
        None => t.push(0.0),
    }
    if let Some(w) = crate::film::weights(film) {
        if t[256] == 0.0 {
            t.push(0.0);    // 点の数 1 は「表なし」と同じ
        }
        t[256] = -t[256].max(1.0);
        t.extend(w.iter().flatten());
    }
    t
}

/// 2 つの値を半精度にして 1 つの float のビットに詰める（シェーダーの as_type<half2>。小さすぎる値は 0）
fn pack_half2(a: f32, b: f32) -> f32 {
    let h = |v: f32| -> u32 {
        let bits = v.to_bits();
        let e = ((bits >> 23) & 0xff) as i32 - 112;
        if e <= 0 {
            return 0;
        }
        let m = ((bits & 0x7f_ffff) + 0x1000) >> 13; // 四捨五入（桁上がりは指数に足される）
        ((bits >> 16) & 0x8000) | ((((e.min(30) as u32) << 10) + m).min(0x7bff))
    };
    f32::from_bits(h(a) | h(b) << 16)
}

fn filter_table() -> Vec<f32> {
    const N: usize = 2048;
    let f = |x: f64| {
        let t = 2.0 * std::f64::consts::PI * (x + 0.5);
        0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
    };
    let mut cdf = vec![0f64; N + 1];
    for i in 0..N {
        let x = -0.5 + (i as f64 + 0.5) / N as f64;
        cdf[i + 1] = cdf[i] + f(x).max(0.0);
    }
    let total = cdf[N];
    let mut tab = Vec::with_capacity(256);
    let mut j = 0;
    for k in 0..256 {
        let u = k as f64 / 255.0 * total;
        while j < N && cdf[j + 1] < u {
            j += 1;
        }
        let seg = (cdf[j + 1] - cdf[j]).max(1e-12);
        let fr = ((u - cdf[j]) / seg).clamp(0.0, 1.0);
        tab.push((-0.5 + (j as f64 + fr) / N as f64) as f32);
    }
    tab
}

// ---------------------------------------------------------------------------
// コースティクスの光子（段階 22）
// ---------------------------------------------------------------------------

/// 的（鏡・ガラスを囲む球）の数の上限。光子を出すたびに全部の円錐を見るので多くしない
const PH_TARGETS_MAX: usize = 64;
/// シェーダーの Photon の大きさ（位置 12, 次 4, 光束 12, 向き 4, 法線 4）
const PHOTON_BYTES: usize = 36;

/// 的と光子を出す光源とシーンを囲む球。鏡・ガラスか光源がなければ None
struct PhotonSetup {
    targets: Vec<[f32; 4]>,
    sources: Vec<[f32; 4]>,
    bound: [f32; 4],
    /// 1 サンプルごとに飛ばす数
    n: u32,
}

/// 光子のハッシュの表の升の数
fn photon_cells(n: u32) -> usize {
    (2 * n as usize).next_power_of_two().clamp(1 << 16, 1 << 24)
}

/// 点 x から中心 c・半径 r の球が占める立体角
fn solid_angle(x: V3, c: V3, r: f32) -> f32 {
    use std::f32::consts::PI;
    let d = sub(c, x);
    let d2 = dot(d, d);
    if d2 <= r * r {
        return 4.0 * PI;
    }
    let s2 = r * r / d2;
    2.0 * PI * s2 / (1.0 + (1.0 - s2).sqrt())
}

/// 箱（最小, 最大）を囲む球
fn bbox_sphere(lo: V3, hi: V3) -> [f32; 4] {
    let c = mul(add(lo, hi), 0.5);
    [c[0], c[1], c[2], length(sub(hi, lo)) * 0.5]
}

/// 球を空間で分けて PH_TARGETS_MAX 個以下にまとめる（中心の広がりが一番大きい軸の中央値で割っていく）
fn cluster_spheres(spheres: Vec<[f32; 4]>) -> Vec<[f32; 4]> {
    if spheres.len() <= PH_TARGETS_MAX {
        return spheres;
    }
    let mut groups = vec![spheres];
    while groups.len() < PH_TARGETS_MAX {
        // 一番大きいグループを割る
        let (gi, _) = groups.iter().enumerate().max_by_key(|(_, g)| g.len()).unwrap();
        if groups[gi].len() < 2 {
            break;
        }
        let mut g = groups.swap_remove(gi);
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for s in &g {
            for k in 0..3 {
                lo[k] = lo[k].min(s[k]);
                hi[k] = hi[k].max(s[k]);
            }
        }
        let ax = (0..3).max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b]))).unwrap();
        let mid = g.len() / 2;
        g.select_nth_unstable_by(mid, |a, b| a[ax].total_cmp(&b[ax]));
        let right = g.split_off(mid);
        groups.push(g);
        groups.push(right);
    }
    groups
        .into_iter()
        .map(|g| {
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for s in &g {
                for k in 0..3 {
                    lo[k] = lo[k].min(s[k] - s[3]);
                    hi[k] = hi[k].max(s[k] + s[3]);
                }
            }
            let c = mul(add(lo, hi), 0.5);
            let r = g.iter().map(|s| length(sub([s[0], s[1], s[2]], c)) + s[3]).fold(0.0f32, f32::max);
            [c[0], c[1], c[2], r]
        })
        .collect()
}

/// 的・光源・シーンを囲む球を作る
fn photon_setup(
    gpu: &[GpuMesh],
    ginsts: &[GInstance],
    slots: &[u32],
    gmats: &[GMaterial],
    glights: &[GLight],
    sc: &Scene,
    tex: &TexState,
    night: Option<&crate::night::Night>,
    n_photons: u32,
) -> Option<PhotonSetup> {
    use std::f32::consts::PI;
    // 鏡・ガラスのマテリアル（足し合わせる BSDF は葉のどれかが鏡・ガラスなら的に入れる）
    let is_spec: Vec<bool> = gmats
        .iter()
        .map(|g| g.reg1[3] == 1 || (g.mix[1] > 0 && (g.mix[0]..g.mix[0] + g.mix[1]).any(|l| gmats.get(l as usize).is_some_and(|m| m.reg1[3] == 1))))
        .collect();
    // 濡れ（段階 91）: 2 = 膜の全体が水面のようになめらか, 1 = 水たまりだけ（上を向いた面にだけできる）
    let film_of = |g: &GMaterial| match () {
        _ if g.aniso[2] as u32 & BSDF_NURE == 0 => 0,
        _ if g.ita[0][0] > -1e8 && g.ita[1][0] < 0.002 => 2,
        _ if g.ita[1][1] > -1e8 => 1,
        _ => 0,
    };
    let film: Vec<u8> = gmats
        .iter()
        .map(|g| (g.mix[0]..g.mix[0] + g.mix[1]).filter_map(|l| gmats.get(l as usize)).map(film_of).fold(film_of(g), u8::max))
        .collect();
    let xf = |m: &[[f32; 4]; 3], p: [f32; 3]| -> V3 {
        let r = |k: usize| m[k][0] * p[0] + m[k][1] * p[1] + m[k][2] * p[2] + m[k][3];
        [r(0), r(1), r(2)]
    };
    let mut mesh_box: Vec<Option<(V3, V3)>> = vec![None; gpu.len()];
    let mut scene_lo = [f32::INFINITY; 3];
    let mut scene_hi = [f32::NEG_INFINITY; 3];
    let mut spheres = Vec::new();
    for gi in ginsts {
        let g = &gpu[gi.info[0] as usize];
        let pos = g.positions();
        // シーンの箱: 形状の箱の角を変換する
        let (blo, bhi) = *mesh_box[gi.info[0] as usize].get_or_insert_with(|| {
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for p in pos {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            (lo, hi)
        });
        if blo[0] > bhi[0] {
            continue;
        }
        for c in 0..8 {
            let p = [if c & 1 == 0 { blo[0] } else { bhi[0] }, if c & 2 == 0 { blo[1] } else { bhi[1] }, if c & 4 == 0 { blo[2] } else { bhi[2] }];
            let w = xf(&gi.m, p);
            for k in 0..3 {
                scene_lo[k] = scene_lo[k].min(w[k]);
                scene_hi[k] = scene_hi[k].max(w[k]);
            }
        }
        // 的: このインスタンスの鏡・ガラスの三角形を囲む箱
        let ms = &slots[gi.info[1] as usize..(gi.info[1] + gi.info[2]) as usize];
        if !ms.iter().any(|&k| is_spec[k as usize] || film[k as usize] > 0) {
            continue;
        }
        let tsl = g.slots();
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for t in 0..g.ntri {
            let sl = (tsl[t] as usize).min(ms.len() - 1);
            let k = ms[sl] as usize;
            if !is_spec[k] && film[k] == 0 {
                continue;
            }
            if !is_spec[k] && film[k] == 1 {
                // 水たまりは、なめらかな法線がほぼ真上（z > 0.94）の所にだけできる。形の法線では少し広めに取る
                let [a, b, c] = [0, 1, 2].map(|j| xf(&gi.m, pos[3 * t + j]));
                let n = cross(sub(b, a), sub(c, a));
                if n[2].abs() < 0.85 * length(n) {
                    continue;
                }
            }
            for p in &pos[3 * t..3 * t + 3] {
                let w = xf(&gi.m, *p);
                for k in 0..3 {
                    lo[k] = lo[k].min(w[k]);
                    hi[k] = hi[k].max(w[k]);
                }
            }
        }
        if lo[0] <= hi[0] {
            let mut s = bbox_sphere(lo, hi);
            s[3] = s[3].max(1e-4);
            spheres.push(s);
        }
    }
    if spheres.is_empty() || scene_lo[0] > scene_hi[0] {
        return None;
    }
    let targets = cluster_spheres(spheres);
    let bound = bbox_sphere(scene_lo, scene_hi);
    let sum_r2: f32 = targets.iter().map(|t| t[3] * t[3]).sum();
    let lum = |c: &[f32]| (c[0] + c[1] + c[2]) / 3.0;

    // 光源ごとに、的へ向かう光の強さを見積もって選ぶ確率にする（見積もりは粗くてよいが、届く光源は 0 にしない）
    let mut srcs: Vec<(f32, f32, f32)> = Vec::new(); // (種類, 番号, 見積もり)
    for (i, l) in glights.iter().enumerate() {
        let avg = lum(&l.strength);
        if avg <= 0.0 {
            continue;
        }
        let pos = [l.pos[0], l.pos[1], l.pos[2]];
        let dir = [l.dir[0], l.dir[1], l.dir[2]];
        let p = match l.pos[3] as i32 {
            1 => {
                let om = l.spot[3];
                let e = if om <= 0.0 { avg } else { avg * 2.0 * PI * om };
                e * PI * sum_r2
            }
            3 => {
                let om: f32 = targets
                    .iter()
                    .filter(|t| dot(sub([t[0], t[1], t[2]], pos), dir) > -t[3] - length(l.u[..3].try_into().unwrap()) - length(l.v[..3].try_into().unwrap()))
                    .map(|t| solid_angle(pos, [t[0], t[1], t[2]], t[3]))
                    .sum();
                avg * l.v[3] * om * 0.5
            }
            ty => {
                let r = l.dir[3].max(0.0);
                let i_ = if r > 0.0 { avg * PI * r * r } else { avg };
                let half = l.spot[0].clamp(-1.0, 1.0).acos();
                let om: f32 = targets
                    .iter()
                    .filter(|t| {
                        if ty != 2 {
                            return true;
                        }
                        // スポットの円錐と的が重なるか
                        let d = sub([t[0], t[1], t[2]], pos);
                        let dl = length(d);
                        if dl <= t[3] + r {
                            return true;
                        }
                        let ang = (dot(d, dir) / dl).clamp(-1.0, 1.0).acos();
                        ang - ((t[3] + r) / dl).min(1.0).asin() < half
                    })
                    .map(|t| solid_angle(pos, [t[0], t[1], t[2]], t[3] + r))
                    .sum();
                i_ * om
            }
        };
        if p > 0.0 && p.is_finite() {
            srcs.push((0.0, i as f32, p));
        }
    }
    // 環境: 平均の放射輝度 × 4π × Σ πR²
    let env_p = 4.0 * PI * PI * sum_r2;
    let mut n_photons = n_photons;
    if let Some(day) = &sc.world.day {
        // 一日を一度に描くとき（段階 95）: どの時刻も、1 枚ずつ描くときと同じ数の光子を受け取るようにする。時刻ごとに分けた割合の、
        // 太陽はそのまま、空と灯は最も多い時刻のものを取り、その和の分だけ全体の数を増やす
        let env: Vec<f32> = day.skies.iter().map(|s| sphere_mean(|d| s.eval_ex(d, false)) * sc.world.strength * env_p).collect();
        let k = env.len();
        let mut total = env.clone();
        let group = |i: f32| glights[i as usize].ext[1] as usize;
        for s in &srcs {
            let g = group(s.1);
            (1..=k).filter(|&t| g > k || g == t).for_each(|t| total[t - 1] += s.2);
        }
        let share = |p: f32, t: usize| if total[t] > 0.0 { p / total[t] } else { 0.0 };
        for s in &mut srcs {
            let g = group(s.1);
            s.2 = if g > k { (0..k).map(|t| share(s.2, t)).fold(0.0, f32::max) } else { share(s.2, g - 1) };
        }
        let e = (0..k).map(|t| share(env[t], t)).fold(0.0, f32::max);
        if e > 0.0 {
            srcs.push((1.0, 0.0, e));
        }
        let sum: f32 = srcs.iter().map(|s| s.2).sum();
        n_photons = ((n_photons as f64 * sum.max(1.0) as f64) as u32).min(n_photons.max(1 << 24));
    } else {
        let env_l = sky_average(sc, night).unwrap_or_else(|| env_average(sc, tex));
        if env_l > 0.0 {
            srcs.push((1.0, 0.0, env_l * env_p));
        }
    }
    let total: f32 = srcs.iter().map(|s| s.2).sum();
    if srcs.is_empty() || total.is_nan() || total <= 0.0 {
        return None;
    }
    let mut acc = 0.0;
    let n = srcs.len();
    let sources = srcs
        .iter()
        .enumerate()
        .map(|(k, &(kind, idx, p))| {
            let q = p / total;
            acc += q;
            [kind, idx, q, if k + 1 == n { 1.0 } else { acc }]
        })
        .collect();
    Some(PhotonSetup { targets, sources, bound, n: n_photons })
}

/// 球の上の平均（RGB の平均）
fn sphere_mean(f: impl Fn(V3) -> V3) -> f32 {
    let (nw, nh) = (128, 128);
    let mut sum = 0.0f32;
    for i in 0..nw * nh {
        // 球の上で一様な升目
        let z: f32 = 1.0 - 2.0 * ((i / nw) as f32 + 0.5) / nh as f32;
        let (r, ph) = ((1.0 - z * z).sqrt(), 2.0 * std::f32::consts::PI * ((i % nw) as f32 + 0.5) / nw as f32);
        let c = f([r * ph.cos(), r * ph.sin(), z]);
        sum += (c[0].max(0.0) + c[1].max(0.0) + c[2].max(0.0)) / 3.0;
    }
    sum / (nw * nh) as f32
}

/// Knaus-Zwicker の半径の縮め方（α = 2/3）: r²_{i+1} = r²_i (i + α) / (i + 1)。
/// サンプル 0..n の r² / r0² を表 t に伸ばす
fn kz_extend(t: &mut Vec<f32>, n: usize) {
    const ALPHA: f64 = 2.0 / 3.0;
    while t.len() < n {
        let i = t.len();
        let v = if i == 0 { 1.0 } else { t[i - 1] as f64 * (i as f64 + ALPHA) / (i as f64 + 1.0) };
        t.push(v as f32);
    }
}

/// 空（Sky Texture・月夜・薄明）の平均の放射輝度（RGB の平均。太陽・月の円盤を含む）。env_average は空の明るさを見ないので、
/// 夜空を 10 万倍ほど明るく見積もってしまい、灯の光子がほとんど飛ばなくなる（段階 91）
fn sky_average(sc: &Scene, night: Option<&crate::night::Night>) -> Option<f32> {
    let w = &sc.world;
    let sky = w.sky.as_ref()?;
    let mean = |c: V3| (c[0].max(0.0) + c[1].max(0.0) + c[2].max(0.0)) / 3.0;
    let scale = night.map_or([1.0; 3], |n| n.scale());
    let mut avg = sphere_mean(|d| {
        let c = sky.eval_ex(d, false);
        let mut c: V3 = std::array::from_fn(|k| c[k] * scale[k]);
        if let Some(n) = night {
            c = add(c, add(n.glow(d), n.dusk(d)));
        }
        c
    });
    // 円盤（周辺減光・欠け方は見ない）
    let sun = w.sky_sun;
    if sun[3] > 0.0 {
        let d = [sun[0], sun[1], sun[2]];
        let (a, b) = (sky.eval_ex(d, true), sky.eval_ex(d, false));
        avg += mean(std::array::from_fn(|k| (a[k] - b[k]) * scale[k])) * 0.5 * (1.0 - sun[3].cos());
    }
    Some(avg * (w.color[0] + w.color[1] + w.color[2]) / 3.0 * w.strength)
}

/// ワールドの平均の放射輝度（RGB の平均）
fn env_average(sc: &Scene, tex: &TexState) -> f32 {
    let lum = |c: &[f32]| (c[0] + c[1] + c[2]) / 3.0;
    let w = &sc.world;
    let world = lum(&[w.color[0] * w.strength, w.color[1] * w.strength, w.color[2] * w.strength]);
    if w.sky.is_some() {
        if w.sky_tex >= 0 { tex.avg.get(w.sky_tex as usize).map_or(world, |a| lum(a) * world) } else { world }
    } else if w.env_tex >= 0 {
        tex.avg.get(w.env_tex as usize).map_or(world, |a| lum(a) * world)
    } else {
        world
    }
}

/// カメラとレンズで変わる光の設定（場面を載せるときと、視点を変えるときの両方で決める。段階 110）: ゴーストの光源（段階 23）と、
/// 空気と霧で散った光子を、カメラへじかにつなぐか（段階 106）。レンズの設計・平行投影・一日を一度に描くときは、つながずに
/// カメラの道で数える。BLENDRT_PH_DEBUG の bit2 も、つながない（確かめる用）
fn view_light(u: &mut Uniforms, lights: &[GLight], env_l: f32, npx: usize) -> Vec<[f32; 4]> {
    let gh = if u.gh_i[2] > 0 && u.lens_info[0] > 0.0 { ghost_sources(lights, u, env_l) } else { Vec::new() };
    u.gh_i[0] = if gh.is_empty() { 0 } else { u.gh_i[2] };
    u.gh_i[1] = gh.len() as u32;
    let air = u.ph_i[0] > 0 && u.kuuki[0] > 0.0 && u.lens_info[0] == 0.0 && u.cam_shift[2] < 0.5 && u.day[0] == 0 && u.ph_n[2] & 4 == 0 && npx >= 3;
    u.ph_n[3] = air as u32;
    gh
}

/// レンズのゴースト（段階 23）の光線を出す光源 (ライトの番号, 選ぶ確率, 累積, 1 = ワールド)。カメラの位置での放射照度の
/// 見積もり（ワールドは π × 平均の放射輝度）に比例して選ぶ（多ければ明るい方から 64 個）。カメラの後ろ（前の向きから
/// 110° より外）の光源は入れない
fn ghost_sources(lights: &[GLight], u: &Uniforms, env_l: f32) -> Vec<[f32; 4]> {
    const MAX: usize = 64;
    let cam = [u.cam_pos[0], u.cam_pos[1], u.cam_pos[2]];
    let fwd = [u.cam_fwd[0], u.cam_fwd[1], u.cam_fwd[2]];
    let dot3 = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let front = |to_light: [f32; 3]| {
        let c = dot3(to_light, fwd);
        if c < -0.35 { 0.0 } else { c.max(0.05) }
    };
    let mut w: Vec<(usize, f32)> = Vec::new();
    for (i, l) in lights.iter().enumerate() {
        let lum = (l.strength[0] + l.strength[1] + l.strength[2]) / 3.0;
        if lum.is_nan() || lum <= 0.0 {
            continue;
        }
        let dir = [l.dir[0], l.dir[1], l.dir[2]];
        let e = match l.pos[3] as i32 {
            1 => {
                let om = l.spot[3];
                let e = if om <= 0.0 { lum } else { lum * 2.0 * std::f32::consts::PI * om };
                e * front([-dir[0], -dir[1], -dir[2]])
            }
            ty => {
                let d = [cam[0] - l.pos[0], cam[1] - l.pos[1], cam[2] - l.pos[2]];
                let d2 = dot3(d, d).max(1e-8);
                let dn = d.map(|x| x / d2.sqrt());
                let f = front(dn.map(|x| -x));
                if ty == 3 {
                    let c = dot3(dn, dir);
                    if c <= 0.0 { 0.0 } else { lum * l.v[3] * c / d2 * f }
                } else {
                    let r = l.dir[3].max(0.0);
                    let i0 = lum * if r > 0.0 { std::f32::consts::PI * r * r } else { 1.0 };
                    let att = if ty == 2 && dot3(dn, dir) <= l.spot[0] { 0.0 } else { 1.0 };
                    i0 * att / d2 * f
                }
            }
        };
        if e > 0.0 && e.is_finite() {
            w.push((i, e));
        }
    }
    w.sort_by(|a, b| b.1.total_cmp(&a.1));
    w.truncate(MAX);
    // ワールドは番号 usize::MAX で入れる
    if env_l > 0.0 && env_l.is_finite() {
        w.push((usize::MAX, std::f32::consts::PI * env_l));
    }
    let total: f32 = w.iter().map(|x| x.1).sum();
    let mut acc = 0.0;
    w.iter()
        .map(|&(i, e)| {
            let p = e / total;
            acc += p;
            if i == usize::MAX { [0.0, p, acc, 1.0] } else { [i as f32, p, acc, 0.0] }
        })
        .collect()
}

/// 灯のボケ（段階 113）で調べる、発光する三角形の数の上限
const LAMP_TRI_MAX: usize = 2_000_000;

/// 灯 1 つ（発光する三角形か炎）
#[derive(Clone)]
struct Lamp {
    /// emit_list か lights の番号
    index: u32,
    /// 受け持ちの表の番号（炎は、三角形の後ろに続けて置く）
    slot: u32,
    flame: bool,
    p: V3,
    /// 法線 × 面積（炎は 0）
    n: V3,
    area: f32,
    lum: f32,
    face: Option<V3>,
}
/// ひとまとまりの灯（形状 1 つ、炎 1 つ）
#[derive(Default)]
struct LampGroup {
    items: Vec<Lamp>,
}
#[derive(Default)]
struct Lamps {
    groups: Vec<LampGroup>,
    /// 受け持ちの表のうち三角形の分の長さと、その後ろに置くライトの数
    n_emit: usize,
    n_lights: usize,
}

/// 灯のボケ（段階 113）: 灯の側から光線を出す灯を選び、(1 サンプルの光線の数, 瞳の表 + 灯の表, 受け持ちの割合の表) を返す。
/// 使わないほうがよい（ボケる小さな灯がない、霧の中など）なら None。
///
/// 受け持ちの割合 α は、灯の側とカメラの側が、同じ光の道を 1 サンプルで何本作るかの比 r から r² / (r² + 1) で決める。
/// 灯ごとに 1 つの値なので、両方の側で同じ値を引け、瞳や波長による違いがあっても合計はいつも 1 になる
fn lamp_sources(lamps: &Lamps, u: &Uniforms, front: &[[f32; 4]]) -> Option<(u32, Vec<[f32; 4]>, Vec<f32>)> {
    use std::f32::consts::PI;
    let design = u.lens_info[0] > 0.0;
    let ortho = u.cam_shift[2] > 0.5;
    if lamps.groups.is_empty() || ortho || (design && front.is_empty()) || (!design && u.cam_shift[3] <= 0.0) {
        return None;
    }
    // ライトグループの面には分けて足せない。霧の前へ散る光（にじみ）と、物の形のボリュームは、カメラの道だけが扱える
    if u.pass[2] > 0 || u.kiri[0] > 0.0 || u.vol[1] != 0 || u.day[0] != 0 || u.env[3] != 0 {
        return None;
    }
    let len = |v: [f32; 4]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let dot3 = |a: V3, b: [f32; 4]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (hw, hh) = (len(u.cam_right), len(u.cam_up));
    let full = [u.win[2] as f32, u.win[3] as f32];
    let ap = if design { PI / 4.0 * (front[0][2] - front[0][0]) * (front[0][3] - front[0][1]) } else { PI * u.cam_shift[3] * u.cam_shift[3] };
    let dia = (4.0 * ap / PI).sqrt();
    let focus = u.cam_focus[0].max(1e-6);
    let near = if design { u.lens_info2[3] } else { 0.0 };
    // カメラの側が作る道の、光の広がり（面積 × 立体角）あたりの本数
    let nc = if design { u.lens_info[3] / (4.0 * u.lens_film[0] * u.lens_film[1] / (full[0] * full[1])) } else { full[0] * full[1] / (4.0 * hw * hh * ap) };
    // 描く窓（画面の割合）
    let win = [u.win[0] as f32 / full[0], u.win[1] as f32 / full[1], (u.win[0] + u.dims[0]) as f32 / full[0], (u.win[1] + u.dims[1]) as f32 / full[1]];
    let loose = if u.cam_up[3] > 0.0 || (design && u.lens_pose[1][3] > 0.0) { 0.4 } else { 0.12 };
    // 灯ごとの、カメラに届く光（輝度 × 見かけの面積 / 距離²）。写らないものは 0
    let flux = |l: &Lamp| -> (f32, f32, f32) {
        let v: V3 = std::array::from_fn(|i| l.p[i] - u.cam_pos[i]);
        let z = dot3(v, u.cam_fwd);
        let d2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
        if z <= 0.1 * d2.sqrt() || d2.sqrt() - l.area.sqrt() < near || !(l.lum > 0.0) {
            return (0.0, 0.0, 0.0);
        }
        if l.face.is_some_and(|f| f[0] * v[0] + f[1] * v[1] + f[2] * v[2] >= 0.0) {
            return (0.0, 0.0, 0.0);
        }
        let blur = dia * (1.0 / z - 1.0 / focus).abs() + l.area.sqrt() / z;
        let sx = ((dot3(v, u.cam_right) / (hw * hw * z) - u.cam_shift[0]) + 1.0) * 0.5;
        let sy = 1.0 - ((dot3(v, u.cam_up) / (hh * hh * z) - u.cam_shift[1]) + 1.0) * 0.5;
        let (mx, my) = (loose + blur / hw, loose + blur / hh);
        if sx < win[0] - mx || sx > win[2] + mx || sy < win[1] - my || sy > win[3] + my {
            return (0.0, 0.0, 0.0);
        }
        let a = if l.flame { l.area } else { 0.5 * ((l.n[0] * v[0] + l.n[1] * v[1] + l.n[2] * v[2]).abs() / d2.sqrt()).max(0.02 * l.area) };
        (l.lum * a / d2, a, z)
    };
    // まとまりごとに、ボケの円の大きさに比べて灯が小さいほど、多くの光線を割り当てる
    let w: Vec<(f32, Vec<f32>)> = lamps
        .groups
        .iter()
        .map(|g| {
            let f: Vec<(f32, f32, f32)> = g.items.iter().map(flux).collect();
            let (e, a) = f.iter().fold((0.0, 0.0), |s, x| (s.0 + x.0, s.1 + x.1));
            if !(e > 0.0) {
                return (0.0, Vec::new());
            }
            let z = f.iter().map(|x| x.2 * x.0).sum::<f32>() / e;
            let blur = PI / 4.0 * (dia * (1.0 / z - 1.0 / focus)).powi(2);
            let size = a / (z * z);
            let px = (blur + size) * full[0] * full[1] / (4.0 * hw * hh);
            // 画素ごとの相対的な粒が、暗い灯でも荒れすぎないように、光の量とボケの面積の間を取る
            ((e * px).sqrt() * blur / (blur + size), f.iter().map(|x| x.0 / e).collect())
        })
        .collect();
    let rays = (u.dims[0] * u.dims[1]) as f32 * LAMP_RAYS;
    let mut alpha = vec![0f32; lamps.n_emit + lamps.n_lights.max(1)];
    let mut on: Vec<bool> = w.iter().map(|g| g.0 > 0.0).collect();
    // BLENDRT_LAMP=all: 灯の側だけで数える（確かめる用）
    let all = std::env::var("BLENDRT_LAMP").is_ok_and(|v| v == "all");
    // 受け持ちの割合を決める。カメラの側だけで足りる灯は外し、残りで割り当て直す
    for pass in 0..2 {
        let total: f64 = w.iter().zip(&on).filter(|x| *x.1).map(|x| x.0.0 as f64).sum();
        if !(total > 0.0) {
            return None;
        }
        let share = |g: usize, i: usize| w[g].0 as f64 / total * w[g].1[i] as f64;
        let ratio = |g: usize, i: usize| {
            let l = &lamps.groups[g].items[i];
            let v: V3 = std::array::from_fn(|k| l.p[k] - u.cam_pos[k]);
            let d2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
            let r = rays as f64 * share(g, i) * d2 as f64 / (l.area as f64 * ap as f64 * nc as f64);
            if all { 1.0 } else { r * r / (r * r + 1.0) }
        };
        if pass == 0 {
            for g in 0..w.len() {
                if on[g] {
                    let a: f64 = (0..w[g].1.len()).map(|i| ratio(g, i) * w[g].1[i] as f64).sum();
                    on[g] = a > 0.3;
                }
            }
            continue;
        }
        let mut src: Vec<[f32; 4]> = if design { front.to_vec() } else { Vec::new() };
        let mut acc = 0f64;
        let mut last = 0f32;
        for g in 0..w.len() {
            if !on[g] {
                continue;
            }
            for (i, l) in lamps.groups[g].items.iter().enumerate() {
                acc += share(g, i);
                let c = (acc as f32).min(1.0);
                if c > last {
                    // 選ばれる確率は、丸めた後の累積の差（重みと必ず合う）
                    src.push([f32::from_bits(l.index), c - last, c, l.flame as u32 as f32]);
                    alpha[if l.flame { lamps.n_emit } else { 0 } + l.slot as usize] = ratio(g, i) as f32;
                    last = c;
                }
            }
        }
        if let Some(s) = src.last_mut() {
            s[1] += 1.0 - s[2];
            s[2] = 1.0;
        }
        return Some((rays as u32, src, alpha));
    }
    None
}

/// 灯のボケの、1 サンプルの光線の数（画素の数に対する割合）
const LAMP_RAYS: f32 = 0.25;

/// 最初の半径の 2 乗: 置いた光子の広がり（各軸の 2〜98% の範囲の、大きい 2 辺の積）を面積とし、
/// 半径の円に平均で PH_K 個入る大きさ
fn photon_r0_2(pos: &[[f32; 3]], bound: [f32; 4], scale: f32) -> f32 {
    const PH_K: f32 = 20.0;
    let fallback = (bound[3] * 0.01).powi(2);
    if pos.len() < 16 {
        return fallback * scale * scale;
    }
    let mut ext = [0.0f32; 3];
    for (k, e) in ext.iter_mut().enumerate() {
        let mut v: Vec<f32> = pos.iter().map(|p| p[k]).collect();
        let n = v.len();
        let a = *v.select_nth_unstable_by(n / 50, f32::total_cmp).1;
        let b = *v.select_nth_unstable_by(n - 1 - n / 50, f32::total_cmp).1;
        *e = (b - a).max(0.0);
    }
    ext.sort_by(|a, b| b.total_cmp(a));
    let area = (ext[0] * ext[1]).max(ext[0] * ext[0] * 1e-4).max(1e-12);
    let r2 = PH_K * area / (std::f32::consts::PI * pos.len() as f32);
    let r2 = if r2.is_finite() && r2 > 0.0 { r2 } else { fallback };
    r2 * scale * scale
}

#[cfg(test)]
mod tests {
    use super::SPECTRAL;

    /// スペクトルの表（段階 32・35）: 基底は 0〜1 で和が 1。重みで RGB に戻すと、平らなスペクトルは白、基底は単位ベクトル、
    /// 素材の形をつけた反射率は元の RGB になる（D65 の下）
    #[test]
    fn spectral_basis() {
        let tab = |name: &str| -> Vec<f64> {
            let s = SPECTRAL.split(&format!(" {name}[")).nth(1).unwrap().split("= {").nth(1).unwrap().split("};").next().unwrap();
            s.split(|c: char| "(), \n".contains(c)).filter_map(|t| t.strip_suffix('f')?.parse().ok()).collect()
        };
        let (b, cmf, d65, shape, inv) = (tab("WL_BASIS"), tab("WL_CMF"), tab("WL_D65"), tab("WL_SHAPE"), tab("WL_SHAPE_INV"));
        let ns = crate::scene::SPEC_SHAPES as usize;
        assert_eq!([b.len(), cmf.len(), d65.len(), tab("WL_SUN").len(), shape.len(), inv.len()], [207, 207, 35, 35, 69 * ns, 9 * ns]);
        for r in b.chunks(3) {
            assert!(r.iter().all(|&v| (0.0..=1.0).contains(&v)));
            assert!((r.iter().sum::<f64>() - 1.0).abs() < 1e-5);
        }
        let lerp = |t: &[f64], stride: usize, c: usize, x: f64| {
            let j = (x as usize).min(t.len() / stride - 2);
            let f = x - j as f64;
            t[j * stride + c] * (1.0 - f) + t[(j + 1) * stride + c] * f
        };
        // 0.01 nm 刻みの中点則で (1/340) ∫ v(λ) w_k(λ) dλ
        let back = |v: &dyn Fn(f64) -> f64| -> [f64; 3] {
            let n = 34000;
            let mut o = [0.0f64; 3];
            for i in 0..n {
                let nm = 340.0 * (i as f64 + 0.5) / n as f64;
                let y = v(nm) * lerp(&d65, 1, 0, nm / 10.0) / n as f64;
                for (k, o) in o.iter_mut().enumerate() {
                    *o += y * lerp(&cmf, 3, k, nm / 5.0);
                }
            }
            o
        };
        let near = |got: [f64; 3], want: [f64; 3], what: &str| {
            assert!((0..3).all(|k| (got[k] - want[k]).abs() < 1e-4), "{what}: {got:?}（答え {want:?}）");
        };
        near(back(&|_| 1.0), [1.0; 3], "白");
        for c in 0..3 {
            let mut unit = [0.0; 3];
            unit[c] = 1.0;
            near(back(&|nm| lerp(&b, 3, c, nm / 5.0)), unit, "基底");
        }
        let rgb = [0.4, 0.3, 0.2];
        for i in 0..ns {
            let m = &inv[9 * i..9 * i + 9];
            let v: [f64; 3] = std::array::from_fn(|r| (0..3).map(|c| m[3 * c + r] * rgb[c]).sum());
            let s = &shape[69 * i..69 * i + 69];
            near(back(&|nm| lerp(s, 1, 0, nm / 5.0) * (0..3).map(|c| lerp(&b, 3, c, nm / 5.0) * v[c]).sum::<f64>()), rgb, "素材の形");
        }
        // 花火の色（段階 58）: シェーダーの帯の表は hanabi.rs と同じ。スペクトル × scale / D65 を RGB に戻すと、明るさ 1 の花火の色になる
        {
            let sh = super::SHADER.split("HANABI_BANDS[").nth(1).unwrap().split("= {").nth(1).unwrap().split("};").next().unwrap();
            let v: Vec<f64> = sh.split(|c: char| "(), \n".contains(c)).filter_map(|t| t.strip_suffix('f')?.parse().ok()).collect();
            let want: Vec<f64> =
                crate::hanabi::BANDS.iter().flat_map(|b| b.iter().flat_map(|&(c, w, a)| [c, 2.354_820_045 / w, a])).collect();
            assert_eq!(v.len(), want.len(), "花火の帯の数");
            assert!(v.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-5 * b.abs().max(1.0)), "花火の帯の表がシェーダーと違う");
            for iro in 0..6 {
                let k = crate::hanabi::scale(iro) as f64;
                let got = back(&|nm| k * crate::hanabi::spec(iro, 380.0 + nm) / lerp(&d65, 1, 0, nm / 10.0));
                let want = crate::hanabi::rgb(iro);
                let y = 0.2126 * got[0] + 0.7152 * got[1] + 0.0722 * got[2];
                assert!((y - 1.0).abs() < 5e-3, "花火の{}の明るさ {y}", crate::hanabi::IRO[iro]);
                assert!((0..3).all(|c| (got[c] - want[c] as f64).abs() < 0.02 * want[c].abs().max(1.0) as f64), "花火の{}: {got:?}（{want:?}）", crate::hanabi::IRO[iro]);
            }
        }
        // 灯のスペクトル（段階 73）: シェーダーの帯の表は akari.rs と同じ。スペクトル × scale / D65 を RGB に戻すと、明るさ 1 の灯の色になる
        {
            let sh = super::SHADER.split("AKARI_BANDS[").nth(1).unwrap().split("= {").nth(1).unwrap().split("};").next().unwrap();
            let v: Vec<f64> = sh.split(|c: char| "(), \n".contains(c)).filter_map(|t| t.strip_suffix('f')?.parse().ok()).collect();
            let want: Vec<f64> = crate::akari::BANDS.iter().flat_map(|b| b.iter().flat_map(|&(c, w, a)| [c, 2.354_820_045 / w, a])).collect();
            assert_eq!(v.len(), want.len(), "灯の帯の数");
            assert!(v.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-5 * b.abs().max(1.0)), "灯の帯の表がシェーダーと違う");
            let st = super::SHADER.split("AKARI_START[8] = {").nth(1).unwrap().split('}').next().unwrap();
            let st: Vec<usize> = st.split(',').map(|t| t.trim().trim_end_matches('u').parse().unwrap()).collect();
            let mut n = 0;
            for (i, b) in crate::akari::BANDS.iter().enumerate() {
                assert_eq!(st[i], n, "灯の帯の始まり");
                n += b.len();
            }
            assert_eq!(st[7], n);
            for i in 0..crate::akari::NAME.len() {
                let k = crate::akari::scale(i) as f64;
                let got = back(&|nm| k * crate::akari::spec(i, 380.0 + nm) / lerp(&d65, 1, 0, nm / 10.0));
                let want = crate::akari::rgb(i);
                let y = 0.2126 * got[0] + 0.7152 * got[1] + 0.0722 * got[2];
                assert!((y - 1.0).abs() < 1e-2, "{}の明るさ {y}", crate::akari::NAME[i]);
                assert!((0..3).all(|c| (got[c] - want[c] as f64).abs() < 0.03 * want[c].abs().max(1.0) as f64), "{}: {got:?}（{want:?}）", crate::akari::NAME[i]);
            }
        }
        // 蛍の光（段階 56）: スペクトル × hotaru_scale / D65 を RGB に戻すと、明るさ 1 の蛍の色（hotaru_rgb）になる
        {
            let got = back(&|nm| crate::scene::hotaru_scale() as f64 * crate::scene::hotaru_spec(380.0 + nm) / lerp(&d65, 1, 0, nm / 10.0));
            let want = crate::scene::hotaru_rgb();
            let y = 0.2126 * got[0] + 0.7152 * got[1] + 0.0722 * got[2];
            assert!((y - 1.0).abs() < 2e-3, "蛍の光の明るさ {y}");
            assert!((0..3).all(|k| (got[k] - want[k] as f64).abs() < 0.01), "蛍の光: {got:?}（{want:?}）");
            eprintln!("蛍の光の色 {want:?}");
        }
        // 黒体の光（段階 36）: プランクの式 × planck_scale / D65 を RGB に戻すと、明るさ 1 の黒体の色（Blender の近似式）になる
        use crate::scene::{blackbody_rec709, planck_scale};
        for t in [1500.0f32, 1900.0, 2700.0, 6500.0, 10000.0] {
            let c = |nm: f64| (560.0 / nm).powi(5) * (14387768.8 / (560.0 * t as f64)).exp_m1() / (14387768.8 / (nm * t as f64)).exp_m1();
            let got = back(&|nm| planck_scale(t) as f64 * c(380.0 + nm) / lerp(&d65, 1, 0, nm / 10.0));
            let want = blackbody_rec709(t);
            let y = 0.2126 * got[0] + 0.7152 * got[1] + 0.0722 * got[2];
            assert!((y - 1.0).abs() < 2e-3, "{t} K の明るさ {y}");
            assert!((0..3).all(|k| (got[k] - want[k] as f64).abs() < 0.02), "{t} K: {got:?}（近似式 {want:?}）");
        }
    }
}
