//! .blend からレンダリング用のシーンを組み立てる。
//!
//! 出力はワールド座標に展開した三角形（同じ形状を多く使い回す場面では、使い回す形状をローカル座標で 1 回だけ持ち
//! インスタンスで置く。段階 59）と、マテリアル・テクスチャ・ライト・カメラ・ワールド。
//! Blender の「評価済み」データではなく保存されているメッシュを読み、
//! 主なモディファイア（scene/modifiers.rs）は自前でかける。

use crate::blend::{BlendFile, View};
use crate::math::*;
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};

mod anim;
mod boolean;
mod curves;
pub mod dice;
mod links;
mod mesh;
mod modifiers;
mod nodes;
mod patch;
pub mod polyfill;
pub(crate) use nodes::{cie_color_match, XYZ_TO_REC709};
mod subdiv;
pub use links::{resolve as resolve_links, LinkDef, ObjLink};
pub use nodes::{invert_affine, Prog, INST_WORDS, OPD_NONE, PROG_BUMP, PROG_GABOR, PROG_RT, PROG_SKY};
use nodes::{Cx, Src, Ty};

// ----------------------------------------------------------------------------
// 出力データ
// ----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TexRef {
    pub tex: i32,
    /// 0 = Color(rgb), 1 = Alpha
    pub channel: u32,
}

/// マテリアル入力: 定数、UV で読むテクスチャ、ノードプログラムの値
#[derive(Clone, Copy, Debug)]
pub enum Input {
    Const([f32; 4]),
    Tex(TexRef),
    /// マテリアルのノードプログラム（Material::prog）が求める値のオペランド
    Reg(u32),
}

impl Input {
    fn c(v: f32) -> Self {
        Input::Const([v, v, v, 1.0])
    }
    fn rgb(v: V3) -> Self {
        Input::Const([v[0], v[1], v[2], 1.0])
    }
    /// 定数の値（場所で変わるものは大まかな見積もり）
    pub fn scalar(&self) -> f32 {
        match self {
            Input::Const(v) => v[0],
            _ => 0.5,
        }
    }
    /// 定数ならその値、場所で変わるなら d（ノードプログラムが上書きする）
    pub fn scalar_or(&self, d: f32) -> f32 {
        match self {
            Input::Const(v) => v[0],
            _ => d,
        }
    }
    pub fn color(&self) -> V3 {
        match self {
            Input::Const(v) => [v[0], v[1], v[2]],
            _ => [0.5, 0.5, 0.5],
        }
    }
    pub fn tex(&self) -> i32 {
        match self {
            Input::Tex(t) => t.tex,
            _ => -1,
        }
    }
    pub fn channel(&self) -> u32 {
        match self {
            Input::Tex(t) => t.channel,
            _ => 0,
        }
    }
    /// ノードプログラムのオペランド（なければ OPD_NONE）
    pub fn reg(&self) -> u32 {
        match self {
            Input::Reg(o) => *o,
            _ => OPD_NONE,
        }
    }
    fn lerp(a: Input, b: Input, t: f32) -> Input {
        match (a, b) {
            (Input::Const(x), Input::Const(y)) => {
                Input::Const([0, 1, 2, 3].map(|i| x[i] + (y[i] - x[i]) * t))
            }
            _ => {
                if t < 0.5 { a } else { b }
            }
        }
    }
}

/// Principled BSDF 相当のパラメータ
#[derive(Clone, Debug)]
pub struct Material {
    pub name: String,
    pub base_color: Input,
    pub metallic: Input,
    pub roughness: Input,
    pub ior: f32,
    pub alpha: Input,
    pub transmission: Input,
    pub specular_level: f32,
    pub specular_tint: V3,
    pub coat_weight: f32,
    pub coat_roughness: f32,
    pub coat_ior: f32,
    pub coat_tint: V3,
    pub sheen_weight: f32,
    pub sheen_tint: V3,
    pub emission_color: Input,
    pub emission_strength: f32,
    /// 発光の色が Blackbody ノード（温度が一定）そのものなら、その温度（K）。0 = 違う。スペクトルで描くときだけ使う（段階 36）
    pub emission_temp: f32,
    /// ノーマルマップ（Normal Map ノード経由のテクスチャ）
    pub normal_map: i32,
    pub normal_strength: f32,
    /// ノードプログラムが求めるシェーディング法線（ワールド座標）のオペランド
    pub normal: Option<u32>,
    /// 場所で変わる入力（Input::Reg）を求めるノードプログラム
    pub prog: Option<Prog>,
    /// 形を動かす変位（段階 25。Displacement Only / Displacement and Bump）。None = 動かさない
    pub disp: Option<DispProg>,
    /// パスインデックス（Material Index パス用）
    pub pass_index: u32,
    /// 分散（アッベ数の逆数。Principled / Glass の Dispersion）
    pub dispersion: f32,
    /// サブサーフェス（段階 8）
    pub sss: Subsurface,
    /// ボリューム（マテリアル出力の Volume）。None = なし
    pub volume: Option<Volume>,
    /// サーフェスが未接続でボリュームだけある（面は光をそのまま通す）
    pub volume_only: bool,
    /// ノードプログラムが読む属性の名前（形状から GPU に載せるもの）
    pub attrs: Vec<String>,
    /// 異方性（Principled・Metallic は 0..1、Glossy・Glass は −1..1）と接線の回転（1 で 1 周）
    pub anisotropic: Input,
    pub aniso_rotation: Input,
    /// 異方性の接線（ワールド座標）を求めるノードプログラムのオペランド
    pub tangent: Option<u32>,
    /// BSDF の方式のフラグ（BSDF_*）
    pub bsdf_flags: u32,
    /// 薄膜（Thin Film）の厚さ（nm）と IOR
    pub thin_film_thickness: f32,
    pub thin_film_ior: f32,
    pub sheen_roughness: f32,
    /// 拡散の粗さ（Oren-Nayar）
    pub diffuse_roughness: f32,
    /// 拡散透過の色（裏へ通す拡散。段階 31）。拡散と Translucent を Mix Shader で混ぜたとき、1 つの BSDF にまとめる
    pub diffuse_transmission: V3,
    /// Metallic BSDF の Physical Conductor の n, k
    pub conductor_n: V3,
    pub conductor_k: V3,
    /// Mix / Add Shader で足し合わせる BSDF（Cycles のクロージャ）。空なら自分自身が 1 つの BSDF。
    /// 葉があるとき、このマテリアル自身の値で使うのはアルファ・発光・ボリューム・パスインデックスだけ
    pub leaves: Vec<Leaf>,
    /// Cycles の Emission Sampling（EMISSION_SAMPLING_*: 0 None, 1 Auto, 2 Front, 3 Back, 4 Front & Back）
    pub emission_sampling: u8,
    /// Cycles の Bump Map Correction（既定 true）。切ると曲げた法線の反射を直さず、拡散の遮蔽の項もかけない
    pub bump_correction: bool,
    /// 和紙（blendrt 独自、段階 33）: 拡散透過のうちまっすぐ抜ける成分と繊維のむら。拡散透過のある BSDF だけに効く
    pub washi: Option<Washi>,
    /// い草（blendrt 独自、段階 34）: 面を、並んだい草の莖（細い円柱）の層として描く。拡散と誘電体のスペキュラーだけの BSDF に効く
    pub igusa: Option<Igusa>,
    /// 唐紙（blendrt 独自、段階 38）: 面の上に、雲母の薄片の層で文様を摺る。不透明な BSDF だけに効く
    pub karakami: Option<Karakami>,
    /// 磨いた板（Utsuroi 独自、段階 40）: 板の割り付け・年輪と、面の下の繊維の反射。不透明な BSDF だけに効く
    pub ita: Option<Ita>,
    /// 土壁（Utsuroi 独自、段階 40）: 砂のざらつき・こてむらと、塗り込んだ藁。不透明な BSDF だけに効く
    pub tsuchi: Option<Tsuchi>,
    /// 箔（段階 41）。板・土壁があれば使わない
    pub haku: Option<Haku>,
    /// 濡れ（段階 42。アドオンの設定）
    pub nure: Option<Nure>,
    /// 雪（段階 53。アドオンの設定）
    pub yuki: Option<Yuki>,
    /// 葉（段階 54。アドオンの設定）。ほかの素材の設定があれば使わない
    pub ha: Option<Ha>,
    /// 花びら（段階 55。アドオンの設定）。葉と同じく、ほかの素材の設定があれば使わない
    pub hana: Option<Hana>,
    /// 蛍の光（段階 56）: 発光のスペクトルを蛍の光にする（明るさは発光の RGB の輝度）
    pub hotaru: bool,
    /// 花火の色（段階 58）: 0 でなし、1〜6 で発光のスペクトルを炎色反応の光にする（赤・緑・青・黄・橙・紫。明るさは発光の RGB の輝度）
    pub hanabi: u32,
    /// 灯のスペクトル（段階 73）: 0 でなし、1〜7 で発光のスペクトルを灯の種類のものにする（明るさは発光の RGB の輝度）
    pub akari: u32,
    /// 螺鈿の貝（段階 45。アドオンの設定）。板・土壁・箔があれば使わない
    pub raden: Option<Raden>,
    /// 透き漆と蒔絵の粉（段階 46。アドオンの設定）。螺鈿があれば使わない
    pub urushi: Option<Urushi>,
    /// 釉薬（段階 47。アドオンの設定）。螺鈿・透き漆があれば使わない
    pub yu: Option<Yu>,
    /// 織物（段階 49）
    pub ori: Option<Ori>,
    /// 分光反射率の形（段階 35。スペクトルで描くときだけ）: 0 = RGB の基底のまま、1〜 = `tools/spectral_basis.py` の
    /// shapes() の順（和紙・い草・木・土・苔と葉）
    pub spec_shape: u32,
}

/// 和紙の設定（段階 33。マテリアルのアドオンの設定 "blendrt" から読む）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Washi {
    /// 面に垂直に当たった光の透過のうち、散乱せずにまっすぐ抜ける割合（斜めの光は紙の中の道のりの分だけ減る）
    pub direct: f32,
    /// まっすぐ抜ける光の広がり（ラジアン。進む向きのまわりの標準偏差）
    pub spread: f32,
    /// 繊維のむらの強さ（紙の厚さの変わり方。0 = なし）
    pub fiber: f32,
    /// 繊維の長さ（m。オブジェクトの座標で）
    pub fiber_size: f32,
}

impl Default for Washi {
    fn default() -> Self {
        Washi { direct: 0.05, spread: 5f32.to_radians(), fiber: 0.5, fiber_size: 0.01 }
    }
}

/// い草の設定（段階 34。マテリアルのアドオンの設定 "blendrt" から読む）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Igusa {
    /// 莖の向き（オブジェクトの軸。0 X, 1 Y, 2 Z）
    pub dir: u32,
    /// 莖の太さ（m。オブジェクトの座標で。莖ごとの色とゆがみの単位）
    pub diameter: f32,
    /// 目の幅（m。経糸の間隔）
    pub me: f32,
    /// 目のくぼみ（経糸のところで莖が沈む強さ。0 = なし、1 で最大 34°）
    pub depth: f32,
    /// 莖ごとの色のばらつき（0 = なし）
    pub var: f32,
    /// 織りのゆらぎ（段階 48。0 で、まっすぐな莖とまっすぐな目）
    pub yure: f32,
}

impl Default for Igusa {
    fn default() -> Self {
        Igusa { dir: 1, diameter: 0.0013, me: 0.015, depth: 0.5, var: 0.2, yure: 1.0 }
    }
}

/// 唐紙の設定（段階 38。マテリアルのアドオンの設定 "blendrt" から読む）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Karakami {
    /// 文様（0 全面に引く, 1 桐紋）
    pub pattern: u32,
    /// 紋の大きさと、横に並ぶ紋の間隔（m。オブジェクトの座標で）。段の間隔は横の間隔と同じで、1 段ごとに半分ずらす
    pub size: f32,
    pub pitch: f32,
    /// 雲母の重なり τ（真上から見た薄片の面積の和 / 紙の面積）
    pub amount: f32,
    /// 薄片の傾きのばらつき（ラジアン。1 方向の標準偏差）
    pub spread: f32,
    /// 薄片の差し渡し（m）。0 なら 1 枚ずつのきらめきを出さない
    pub flake: f32,
    /// 摺りむら（雲母の量の変わり方。0 = なし）
    pub mura: f32,
}

impl Default for Karakami {
    fn default() -> Self {
        Karakami { pattern: 1, size: 0.12, pitch: 0.16, amount: 4.0, spread: 8f32.to_radians(), flake: 1e-4, mura: 0.3 }
    }
}

/// 磨いた板の設定（段階 40。マテリアルのアドオンの設定 "blendrt" から読む）。長さはオブジェクトの座標で、傾きはラジアン
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ita {
    /// 木目の向き（オブジェクトの軸。0 X, 1 Y, 2 Z）
    pub dir: u32,
    /// 板の幅（m。0 = 割り付けず、1 本の材とみなす）と長さ（m。0 = 継がない）
    pub width: f32,
    pub length: f32,
    /// 年輪の幅（m）
    pub ring: f32,
    /// 木目の濃さ（晩材と早材、板ごとの色の差。0 = なし）
    pub contrast: f32,
    /// 繊維の反射の強さ k（0 = なし）と、広がり β（ラジアン）
    pub fiber: f32,
    pub spread: f32,
    /// 杢（繊維の向きの波。ラジアン）
    pub figure: f32,
    /// 磨き（0 = マテリアルのラフネスのまま、1 で、よく踏まれた所のラフネスが 1/5 になる）
    pub polish: f32,
    /// 人の通る幅の半分（m。オブジェクトの原点を通る木目に沿った線から。0 = 全体が同じように磨かれる）
    pub path: f32,
    /// 磨きのむら
    pub mura: f32,
    /// うねり（板の反りと、かんなと足でできた波。ラジアン）
    pub warp: f32,
    /// 目やせ（晩材が早材より浮く高さ。m）。風化して早材が削れた板（段階 69）では 0.3〜1 mm
    pub yase: f32,
    /// 風化（段階 69）: 浮いた晩材の頂の色抜け（日と足で灰色に抜ける。0 = なし、1 = 抜けきる）
    pub bleach: f32,
    /// 谷（削れた早材）にたまる汚れと陰り（0 = なし、1 = 谷が光を 7 割吸う）
    pub dirt: f32,
    /// 節の数（1 m² あたり）
    pub knots: f32,
    /// 板と板のすき間の幅（m。0 なら 0.3 mm。角の丸みは、すき間の 4 倍か 1.5 mm の大きい方）
    pub gap: f32,
    /// 雨の風化（段階 69）: 雨と跳ね返りの当たる所が、日の光で崩れた木の表が流されて銀灰色になる割合（0〜1）
    pub ame: f32,
    /// 雨の当たる高さの上の端（ワールドの Z。m）。ここから ame_fade だけ下で、色の変わり方がいっぱいになる
    pub ame_top: f32,
    /// 雨の当たる所と当たらない所の境のぼかしの幅（m）
    pub ame_fade: f32,
    /// 干割れ（段階 69）: 面ごと・1 m あたりの、繊維に沿った割れの数
    pub ware: f32,
}

impl Default for Ita {
    fn default() -> Self {
        Ita {
            dir: 1,
            width: 0.24,
            length: 0.0,
            ring: 0.0025,
            contrast: 0.5,
            fiber: 0.2,
            spread: 12f32.to_radians(),
            figure: 3f32.to_radians(),
            polish: 0.7,
            path: 0.0,
            mura: 0.5,
            warp: 0.4f32.to_radians(),
            yase: 5e-6,
            bleach: 0.0,
            dirt: 0.0,
            knots: 0.0,
            gap: 0.0,
            ame: 0.0,
            ame_top: 0.0,
            ame_fade: 0.5,
            ware: 0.0,
        }
    }
}

/// 土壁の設定（段階 40。マテリアルのアドオンの設定 "blendrt" から読む）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tsuchi {
    /// 砂の粒の大きさ（m）と、ざらつき（粒の傾きの標準偏差。ラジアン）
    pub grain: f32,
    pub relief: f32,
    /// こてむら（ゆるい傾きの標準偏差。ラジアン）
    pub trowel: f32,
    /// 色むら（0 = なし）
    pub mura: f32,
    /// 藁の量（0 = なし、1 で藁の長さ四方に 4 本）と、藁の長さ（m）
    pub straw: f32,
    pub straw_size: f32,
}

impl Default for Tsuchi {
    fn default() -> Self {
        Tsuchi { grain: 0.001, relief: 7f32.to_radians(), trowel: 2.9f32.to_radians(), mura: 0.3, straw: 0.3, straw_size: 0.02 }
    }
}

/// 箔（段階 41。アドオンの設定）: 面に押した金箔・銀箔・銅箔と、細かく切って撒いた砂子。箔のない所は元の BSDF
#[derive(Clone, Copy, Debug)]
pub struct Haku {
    /// 金属（0 金, 1 銀, 2 銅）
    pub metal: u32,
    /// 0 箔押し, 1 砂子
    pub pattern: u32,
    /// 箔の 1 辺と、重ねる幅（箔足）（m）
    pub size: f32,
    pub ashi: f32,
    /// 見えない細かい凹凸の傾き（標準偏差。ラジアン）と、皺・砂子の 1 片ごとの傾き（標準偏差。ラジアン）
    pub spread: f32,
    pub wrinkle: f32,
    /// 箔ごとの向きと艶のちがい
    pub mura: f32,
    /// 箔 1 枚の、擦れて抜けた面積の割合
    pub wear: f32,
    /// 砂子: 覆う割合, 切箔の 1 辺（m）, 野毛の割合, 霞（撒く量の濃淡）
    pub amount: f32,
    pub piece: f32,
    pub noge: f32,
    pub kasumi: f32,
}

impl Default for Haku {
    fn default() -> Self {
        Haku { metal: 0, pattern: 0, size: 0.109, ashi: 0.003, spread: 8f32.to_radians(), wrinkle: 3f32.to_radians(), mura: 0.5, wear: 0.03,
               amount: 0.35, piece: 0.005, noge: 0.1, kasumi: 1.0 }
    }
}

/// 濡れ（段階 42。アドオンの設定）: 面にしみ込んだ水と、面を覆う水の膜と、水たまり
#[derive(Clone, Copy, Debug)]
pub struct Nure {
    /// 水の膜がある面積の割合と、乾いた所のまだらの大きさ（m）
    pub amount: f32,
    pub patch: f32,
    /// しみ込み: 粒の間のすき間が水で埋まる割合
    pub soak: f32,
    /// 膜のなめらかさ（元の面の凹凸を埋める割合）と、膜の粗さ（GGX のラフネス）
    pub smooth: f32,
    pub rough: f32,
    /// 上を向いた面のうち、水たまりになる割合と、その大きさ（m）
    pub puddle: f32,
    pub puddle_size: f32,
}

impl Default for Nure {
    fn default() -> Self {
        Nure { amount: 1.0, patch: 0.3, soak: 0.3, smooth: 0.7, rough: 0.2, puddle: 0.0, puddle_size: 0.5 }
    }
}

/// 雪（段階 53。アドオンの設定）: どの素材の上にも載る、氷の粒の層
#[derive(Clone, Copy, Debug)]
pub struct Yuki {
    /// 全体が雪（false なら、上を向いた面に積もる）
    pub all: bool,
    /// 厚さ（m）と密度（kg/m³）
    pub depth: f32,
    pub density: f32,
    /// 粒の径（m。体積 / 投影面積の 1.5 倍）
    pub grain: f32,
    /// 煤（雪 1 g の中の ng）
    pub soot: f32,
    /// 積もる傾きの限り（ラジアン）、積もり方のむらとその大きさ（m）
    pub slope: f32,
    pub mura: f32,
    pub mura_size: f32,
    /// 面のざらつき（傾き。ラジアン）
    pub rough: f32,
    /// きらめく結晶の面の差し渡し（m。0 = きらめきなし）
    pub glint: f32,
    /// 全体が雪のとき、ベースカラーの明るさで煤の量を場所ごとに変える（段階 72）。明るさ 0.95 で設定どおり、
    /// 暗いほど多く（明るさに反比例）。頂点の色やテクスチャで、汚れをなめらかに変えられる
    pub soot_map: bool,
}

impl Default for Yuki {
    fn default() -> Self {
        Yuki { all: true, depth: 0.1, density: 150.0, grain: 2e-4, soot: 0.0, slope: 50f32.to_radians(), mura: 0.3, mura_size: 0.2, rough: 6f32.to_radians(), glint: 8e-4, soot_map: false }
    }
}

impl Yuki {
    /// 粒の形（頂点をゆがめたコッホのフラクタル結晶）を光線で追って求めた、幾何光学の非対称因子と吸収の増え方
    pub const GG: f32 = 0.5171;
    pub const B: f32 = 1.614;
    /// GPU のマテリアルの値（metal.rs の GMaterial::yuki）
    pub fn gpu(&self) -> [[f32; 4]; 2] {
        // 光学的厚さ τ = 1.5 c z / d（c は氷の体積の割合）。輸送の厚さの 3/4 が X
        let x = 0.75 * (1.0 - Self::GG) * 1.5 * (self.density / 917.0) * self.depth / self.grain;
        // y² = 16 B α d / (9 (1 − g))、回折も数えた g = (1 + gG) / 2
        let l = 16.0 * Self::B / (9.0 * 0.5 * (1.0 - Self::GG)) * self.grain;
        // 煤: 質量吸収係数 7.5 m²/g（550 nm。Bond & Bergstrom 2006）。氷の吸収だけが粒の形で B 倍になるので、その分を割っておく
        let soot = 7500.0 * self.soot * 1e-9 * 917.0 / Self::B;
        // 全体が雪なら -2（煤をベースカラーで変えるなら -3）
        let cos = if self.all { if self.soot_map { -3.0 } else { -2.0 } } else { self.slope.cos() };
        [[x, l, soot, 0.25 * std::f32::consts::PI * self.glint * self.glint], [cos, self.mura, self.mura_size, self.rough.tan()]]
    }
}

/// 葉（段階 54。アドオンの設定）: 色素の量から、反射と裏へ抜ける光を決める
#[derive(Clone, Copy, Debug)]
pub struct Ha {
    /// 緑の葉の葉緑素と、カロテノイド（µg/cm²）、いちばん赤いときのアントシアニン（µg/cm²）
    pub chl: f32,
    pub car: f32,
    pub ant: f32,
    /// 色づきの進み（0 = 緑、1 = 散る前）、そのむらと、むらの大きさ（m）、葉の中のむら
    pub turn: f32,
    pub mura: f32,
    pub mura_size: f32,
    pub inner: f32,
    /// 枯れ（褐色の色素。0〜1）
    pub brown: f32,
    /// 葉の中の板の数（PROSPECT の N。大きいほど透けにくい）
    pub layers: f32,
    /// 葉の長さ（m）と、葉脈の形（0 もみじ, 1 いちょう, 2 桜・欅など）
    pub size: f32,
    pub kind: u32,
}

impl Default for Ha {
    fn default() -> Self {
        Ha { chl: 47.0, car: 9.0, ant: 22.0, turn: 0.85, mura: 0.35, mura_size: 0.5, inner: 0.35, brown: 0.0, layers: 1.35, size: 0.055, kind: 0 }
    }
}

impl Ha {
    /// GPU のマテリアルの値（metal.rs の GMaterial::ita）
    pub fn gpu(&self) -> [[f32; 4]; 3] {
        [[self.chl, self.car, self.ant, self.turn], [self.mura, self.mura_size, self.brown, self.layers], [self.size, self.kind as f32, self.inner, 0.0]]
    }
}

/// 花びら（段階 55。アドオンの設定）: 表皮のアントシアニンと、葉肉の散乱から、反射と裏へ抜ける光を決める
#[derive(Clone, Copy, Debug)]
pub struct Hana {
    /// 満開のときの、上の表皮のアントシアニン（µg/cm²）と、下の表皮のその割合
    pub ant: f32,
    pub ura: f32,
    /// 咲き進み（0 = 蕾、0.5 = 満開、1 = 散りぎわ）と、付け根の濃さ（付け根で何倍足すか）
    pub hiraki: f32,
    pub moto: f32,
    /// 花ごと・花びらごとのむらと、むらの大きさ（m）、花びらの中のむら
    pub mura: f32,
    pub mura_size: f32,
    pub inner: f32,
    /// しおれ（褐色の色素。0〜1）
    pub brown: f32,
    /// 紫陽花（段階 56）: デルフィニジン 3-グルコシドのうち Al³⁺ と結んだ割合（0 = 赤、1 = 青）。負なら紫陽花でない（桜などの花びら）
    pub al: f32,
    /// 厚さ（mm）と、散乱の係数（1/mm）
    pub thick: f32,
    pub scatter: f32,
    /// 花びらの長さ（m）
    pub size: f32,
}

impl Default for Hana {
    fn default() -> Self {
        Hana { ant: 0.8, ura: 0.5, hiraki: 0.5, moto: 1.0, mura: 0.35, mura_size: 0.3, inner: 0.35, brown: 0.0, al: -1.0, thick: 0.12, scatter: 6.0, size: 0.016 }
    }
}

impl Hana {
    /// GPU のマテリアルの値（葉と同じ場所。3 つ目の 2 番目の 3 が花びらの印）
    pub fn gpu(&self) -> [[f32; 4]; 3] {
        // 紫陽花は、褐色の色素の代わりに 2 + Al³⁺ と結んだ割合を入れる（シェーダーの hana_rt）
        let br = if self.al >= 0.0 { 2.0 + self.al.min(1.0) } else { self.brown };
        [[self.ant, self.ura, self.hiraki, self.moto], [self.mura, self.mura_size, br, self.thick], [self.size, 3.0, self.inner, self.scatter]]
    }
}

/// 釉薬（段階 47。アドオンの設定）: 素地（元の BSDF の拡散）の上に、光を吸い、散らすガラスの層を掛ける
#[derive(Clone, Copy, Debug)]
pub struct Yu {
    /// 釉の厚さ（mm）、角で薄くなる幅（m。0 = なし）、角に残る割合、流れのむら（厚さの標準偏差の割合）
    pub thick: f32,
    pub edge: f32,
    pub edge_min: f32,
    pub mura: f32,
    /// 0 鉄（還元）, 1 銅（酸化）, 2 コバルト, 3 銅（還元。コロイド）と、その濃さ（1/mm）
    pub metal: u32,
    pub dense: f32,
    /// 酸化した鉄の黄み（450 nm での吸収。1/mm）
    pub yellow: f32,
    /// 濁り（550 nm での減らした散乱係数。1/mm）と、粒の細かさ（0 泡や結晶〜1 波長よりずっと小さい液滴）
    pub scatter: f32,
    pub fine: f32,
    /// 貫入の間隔（m。0 = なし）、太さ（m）、染まり方
    pub crack: f32,
    pub crack_width: f32,
    pub stain: f32,
    /// 柚肌（小さなくぼみの深さ。0〜1）
    pub pit: f32,
    /// 釉際（オブジェクトの Z。これより下は土見せ。なければ全体に掛ける）、その波の高さ（m）、釉際に溜まる厚さ（割合）
    pub foot: Option<f32>,
    pub wave: f32,
    pub bead: f32,
    /// 窯の焼き方（段階 50）。あれば、色・濁り・貫入の間隔は焼き方から求め、釉を形の上で流す
    pub kama: Option<crate::kama::Kama>,
}

impl Default for Yu {
    fn default() -> Self {
        Yu {
            thick: 0.6,
            edge: 0.004,
            edge_min: 0.35,
            mura: 0.08,
            metal: 0,
            dense: 0.5,
            yellow: 0.15,
            scatter: 0.6,
            fine: 0.0,
            crack: 0.0,
            crack_width: 0.00006,
            stain: 0.7,
            pit: 0.0,
            foot: None,
            wave: 0.001,
            bead: 0.8,
            kama: None,
        }
    }
}

/// 透き漆（段階 46。アドオンの設定）: 下地（元の BSDF の拡散）の上に、飴色に光を吸う漆の層を掛け、その中に金銀の粉を沈める
#[derive(Clone, Copy, Debug)]
pub struct Urushi {
    /// 透き漆の層の厚さ（µm）と、色の濃さ（1 = 測定値から作った吸収）
    pub thick: f32,
    pub dense: f32,
    /// 角で薄くなる幅（m。0 = なし）と、角に残る厚さの割合
    pub edge: f32,
    pub edge_min: f32,
    /// 刷毛のむら（厚さの標準偏差の割合）
    pub mura: f32,
    /// 0 なし, 1 丸粉（研出蒔絵）, 2 梨地粉
    pub powder: u32,
    /// 0 金, 1 銀, 2 銅
    pub metal: u32,
    /// 粉が覆う割合、1 粒の大きさ（m）、梨地粉の傾き（標準偏差。ラジアン）、丸粉の研ぎ出しの深さ（0〜1）、霞
    pub amount: f32,
    pub size: f32,
    pub tilt: f32,
    pub polish: f32,
    pub kasumi: f32,
}

impl Default for Urushi {
    fn default() -> Self {
        Urushi {
            thick: 30.0,
            dense: 1.0,
            edge: 0.004,
            edge_min: 0.3,
            mura: 0.06,
            powder: 0,
            metal: 0,
            amount: 0.5,
            size: 0.0002,
            tilt: 8f32.to_radians(),
            polish: 0.6,
            kasumi: 0.0,
        }
    }
}

/// 螺鈿の貝（段階 45。アドオンの設定）: 漆の面に、研いで平らに埋めた貝の薄片。貝のない所は元の BSDF
#[derive(Clone, Copy, Debug)]
pub struct Raden {
    /// 0 全面, 1 割貝（細かく割って並べる）, 2 微塵貝（細かい片を撒く）
    pub pattern: u32,
    /// 真珠層の 1 周期の厚さ（nm）と、場所によるちがい（標準偏差の割合）
    pub period: f32,
    pub var: f32,
    /// 板 1 枚ごとの厚さのばらつき（ln の標準偏差）
    pub sigma: f32,
    /// 層のうねり（傾きの標準偏差。ラジアン）と、その大きさ（m）
    pub wave: f32,
    pub wave_size: f32,
    /// 層の細かい傾き（標準偏差。ラジアン）
    pub spread: f32,
    /// 貝の地の白さ（層を抜けた光を散らして返す割合）
    pub body: f32,
    /// 割貝・微塵貝: 1 片の大きさ（m）、割貝のすき間（m）、微塵貝の覆う割合
    pub piece: f32,
    pub gap: f32,
    pub amount: f32,
}

impl Default for Raden {
    fn default() -> Self {
        Raden {
            pattern: 0,
            period: 350.0,
            var: 0.06,
            sigma: 0.06,
            wave: 5f32.to_radians(),
            wave_size: 0.008,
            spread: 3f32.to_radians(),
            body: 0.12,
            piece: 0.004,
            gap: 0.0002,
            amount: 0.3,
        }
    }
}

/// 織物（段階 49。アドオンの設定）: 経糸の色はベースカラー、繊維の表面の粗さと IOR は Principled の値を使う
#[derive(Clone, Copy, Debug)]
pub struct Ori {
    /// 経糸の向き（0 X・U, 1 Y・V, 2 Z）、UV の向きと座標を使うか、UV の 1 の長さ（m）
    pub dir: u32,
    pub uv: bool,
    pub uv_scale: f32,
    /// 経糸・緯糸の間隔（m）
    pub warp: f32,
    pub weft: f32,
    /// 地の組織の循環と飛び（平 2・1、綾 4・1、五枚繻子 5・2、八枚繻子 8・3、1 なら並んだ経糸だけ）
    pub n: u32,
    pub step: u32,
    /// 浮きの端で糸が沈む角度と、糸の幅の端の傾き（ラジアン）
    pub bend: f32,
    pub round: f32,
    /// 色の付いた艶の割合（1 − kd）と、その広がり（Sadeghi らの γv。ラジアン）
    pub lustre: f32,
    pub spread: f32,
    /// 地の緯糸の色（None = 経糸と同じ）と、文様の緯糸の色
    pub weft_color: Option<[f32; 3]>,
    pub color: [f32; 3],
    /// 文様の糸（0 文様なし, 1 地の緯糸, 2 色の緯糸, 3 金箔, 4 銀箔）、文様の番号、大きさ（m）、線の太さ（大きさに対する割合）
    pub thread: u32,
    pub pattern: u32,
    pub size: f32,
    pub line: f32,
    /// 箔の面の細かい傾き（標準偏差）と、糸のねじれ（ラジアン）
    pub foil_spread: f32,
    pub foil_twist: f32,
    /// 糸と織りのゆらぎ（0 で、まっすぐで同じ糸）
    pub yure: f32,
    /// 織り機のむら（織段・筬筋）と、緯糸の節
    pub hata: f32,
    pub fushi: f32,
}

impl Default for Ori {
    fn default() -> Self {
        Ori {
            dir: 1,
            uv: false,
            uv_scale: 1.0,
            warp: 0.00013,
            weft: 0.00025,
            n: 5,
            step: 2,
            bend: 30f32.to_radians(),
            round: 25f32.to_radians(),
            lustre: 0.8,
            spread: 10f32.to_radians(),
            weft_color: None,
            color: [0.6, 0.35, 0.08],
            thread: 0,
            pattern: 2,
            size: 0.03,
            line: 0.12,
            foil_spread: 8f32.to_radians(),
            foil_twist: 5f32.to_radians(),
            yure: 1.0,
            hata: 0.5,
            fushi: 0.0,
        }
    }
}

/// 足し合わせる BSDF の 1 つ。重み（定数かノードプログラムの値）にはその BSDF のアルファも掛けてある
#[derive(Clone, Debug)]
pub struct Leaf {
    pub weight: Input,
    pub m: Material,
}

impl Material {
    /// コースティクスの光子（段階 22）で「鏡・ガラス」（光子が反射・屈折して進む面）とみなすか。
    /// 拡散がなく（メタリック 1 か透過 1）、粗さ・コートの粗さが tau 以下の定数で、SSS・シーンがないもの。
    /// ノードやテクスチャで決まる値があれば、場所で変わるので鏡・ガラスとはみなさない（光子はそこで止まる）。
    /// 足し合わせる BSDF は葉ごとに決める（このマテリアル自身は鏡・ガラスでない）
    pub fn caustic_specular(&self, tau: f32) -> bool {
        let konst = |i: &Input| matches!(i, Input::Const(_));
        let rough_ok = konst(&self.roughness) && self.roughness.scalar() <= tau;
        let no_diffuse = (konst(&self.metallic) && self.metallic.scalar() >= 1.0) || (konst(&self.transmission) && self.transmission.scalar() >= 1.0);
        let coat_ok = self.coat_weight <= 0.0 || self.coat_roughness <= tau;
        let no_sss = self.sss.method == 0 || self.sss.weight <= 0.0;
        self.haku.is_none() && self.raden.is_none() && self.urushi.is_none() && self.yu.is_none() && self.ori.is_none() && rough_ok && no_diffuse && coat_ok && no_sss && self.sheen_weight <= 1e-5 && self.leaves.is_empty() && self.volume.is_none()
    }
}

impl Material {
    /// 濡れ（段階 42）の水面で光子が反射するか（段階 91）: 水たまりがあるか、膜がほぼ鏡のようになめらか（GGX の α < 0.002）
    pub fn caustic_film(&self) -> bool {
        nure_ok(self) && self.nure.is_some_and(|g| g.puddle > 0.0 || (g.amount > 0.0 && g.rough * g.rough < 0.002))
    }
}

/// 1 つのマテリアルで足し合わせる BSDF の数の上限（シェーダーの選び方の都合）
pub const MAX_LEAVES: usize = 8;

/// 異方性を Glossy / Glass の式で（α_x = r(1−a), α_y = r/(1−a)）。なければ Principled の式
pub const BSDF_GLOSSY_ANISO: u32 = 1;
/// 多重散乱の補正なし（GGX。既定の Multiscatter GGX なら補正する）
pub const BSDF_NO_MS: u32 = 2;
/// ガラスは反射・屈折とも色を掛ける（Glass ノード。Principled は屈折に √ベースカラー）
pub const BSDF_GLASS_TINT: u32 = 4;
/// 金属のフレネル（bit4-5）: 0 F82 ティント, 1 一定の色（Glossy）, 2 導体の n, k
pub const BSDF_METAL_CONST: u32 = 1 << 4;
pub const BSDF_METAL_CONDUCTOR: u32 = 2 << 4;
pub const BSDF_METAL_MASK: u32 = 3 << 4;
/// 屈折だけでフレネルを掛けない（Refraction BSDF。Cycles の fresnel_type NONE: 透過は 1、全反射なら 0）
pub const BSDF_REFR_ONLY: u32 = 1 << 6;
/// 拡散を裏側へ通す（Translucent BSDF。段階 30）: 拡散のローブが、光が来た側と反対の面の側へ出る
pub const BSDF_TRANSLUCENT: u32 = 1 << 8;
/// 拡散透過（段階 31。拡散と Translucent をまとめたもの）。色は GPU ではスペキュラーティントの場所に入れる
pub const BSDF_DTRANS: u32 = 1 << 9;
/// 和紙（段階 33）: 拡散透過にまっすぐ抜ける成分と繊維のむらを足す。値は GPU のマテリアルの washi に入れる
pub const BSDF_WASHI: u32 = 1 << 10;
/// い草（段階 34）: 面を莖（円柱）の層として描く。bit 12-13 に莖の向きの軸。値は GPU のマテリアルの igusa に入れる
pub const BSDF_IGUSA: u32 = 1 << 11;
pub const BSDF_IGUSA_DIR_SHIFT: u32 = 12;
/// 唐紙（段階 38）: 上に雲母の薄片の層を載せる。値は GPU のマテリアルの kara・kara2 に入れる
pub const BSDF_KARAKAMI: u32 = 1 << 17;
/// 磨いた板（段階 40）: 木目の軸は、い草と同じ bit 12-13。値は GPU のマテリアルの ita に入れる
pub const BSDF_ITA: u32 = 1 << 18;
/// 土壁（段階 40）: 値は GPU のマテリアルの ita に入れる
pub const BSDF_TSUCHI: u32 = 1 << 19;
/// 箔（段階 41）。bit 21-22 に金属の種類
pub const BSDF_HAKU: u32 = 1 << 20;
pub const BSDF_HAKU_SHIFT: u32 = 21;
/// 螺鈿の貝（段階 45）: フラグの空きがないので、箔の金属の種類 3 で表す。透き漆（段階 46）も同じ値で、ita2 の 3 番目が 3 以上なら漆、6 なら釉薬（段階 47）
pub const BSDF_RADEN: u32 = BSDF_HAKU | (3 << BSDF_HAKU_SHIFT);
/// 濡れ（段階 42）。フラグは f32 に入れて運ぶので、ここ（bit 23）が最後
pub const BSDF_NURE: u32 = 1 << 23;
/// 分光反射率の形（段階 35）の番号を入れる場所（bit 14〜16）
pub const BSDF_SHAPE_SHIFT: u32 = 14;
/// 分光反射率の形の数
pub const SPEC_SHAPES: u32 = 5;

/// サブサーフェス散乱（Cycles のランダムウォーク）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Subsurface {
    /// 拡散のうちサブサーフェスにする割合（0 = なし）
    pub weight: f32,
    /// 平均自由行程（Radius × Scale）
    pub radius: V3,
    pub anisotropy: f32,
    /// 入口の屈折の IOR（Principled は IOR、肌の方式は Subsurface IOR）
    pub ior: f32,
    /// 入口の屈折の粗さ α
    pub alpha: f32,
    /// 0 なし, 1 ランダムウォーク, 2 ランダムウォーク（肌）, 3 Christensen-Burley, 4 旧ランダムウォーク
    pub method: u32,
}

impl Default for Subsurface {
    fn default() -> Self {
        Subsurface { weight: 0.0, radius: [0.0; 3], anisotropy: 0.0, ior: 1.4, alpha: 1.0, method: 0 }
    }
}

/// ボリュームの係数（1 m あたり）。場所で変わるものは volume のプログラムが求める
#[derive(Clone, Debug)]
pub struct Volume {
    /// 散乱係数 σs
    pub scatter: Input,
    /// 吸収係数 σa
    pub absorb: Input,
    /// 発光（放射輝度 / m）
    pub emission: Input,
    /// 位相関数（Henyey-Greenstein）の異方性
    pub anisotropy: f32,
    /// HG でない位相関数（段階 82）: xyz 係数, w 散乱のうちその位相関数の割合（0 = HG だけ。負なら Fournier-Forand、正なら Draine）。
    /// Draine は (g, α, -)、Fournier-Forand は (n, ν, (δ180^−ν − 1)/(δ180 − 1))。Rayleigh は Draine の (0, 1)、Mie は HG と Draine の和
    pub phase: [f32; 4],
    /// 場所で変わる係数を求めるプログラム
    pub prog: Option<Prog>,
}

impl Default for Material {
    fn default() -> Self {
        Material {
            name: "Default".into(),
            base_color: Input::rgb([0.8, 0.8, 0.8]),
            metallic: Input::c(0.0),
            roughness: Input::c(0.5),
            ior: 1.5,
            alpha: Input::c(1.0),
            transmission: Input::c(0.0),
            specular_level: 0.5,
            specular_tint: [1.0; 3],
            coat_weight: 0.0,
            coat_roughness: 0.03,
            coat_ior: 1.5,
            coat_tint: [1.0; 3],
            sheen_weight: 0.0,
            sheen_tint: [1.0; 3],
            emission_color: Input::rgb([0.0; 3]),
            emission_strength: 0.0,
            emission_temp: 0.0,
            normal_map: -1,
            normal_strength: 1.0,
            normal: None,
            prog: None,
            disp: None,
            pass_index: 0,
            dispersion: 0.0,
            sss: Subsurface::default(),
            volume: None,
            volume_only: false,
            attrs: Vec::new(),
            anisotropic: Input::c(0.0),
            aniso_rotation: Input::c(0.0),
            tangent: None,
            bsdf_flags: 0,
            thin_film_thickness: 0.0,
            thin_film_ior: 1.33,
            sheen_roughness: 0.5,
            diffuse_roughness: 0.0,
            diffuse_transmission: [0.0; 3],
            conductor_n: [0.0; 3],
            conductor_k: [0.0; 3],
            leaves: Vec::new(),
            emission_sampling: EMISSION_SAMPLING_AUTO,
            bump_correction: true,
            washi: None,
            igusa: None,
            karakami: None,
            ita: None,
            tsuchi: None,
            haku: None,
            nure: None,
            yuki: None,
            ha: None,
            hana: None,
            hotaru: false,
            hanabi: 0,
            akari: 0,
            raden: None,
            urushi: None,
            yu: None,
            ori: None,
            spec_shape: 0,
        }
    }
}

/// 形を動かす変位を求めるプログラム（段階 25）。頂点ごとに 1 回評価し、変位のベクトル（ワールド座標）を out に得る
#[derive(Clone, Debug)]
pub struct DispProg {
    pub prog: Prog,
    /// 変位のベクトルのオペランド（レジスタか定数）
    pub out: u32,
    /// Displacement and Bump（形を動かしたうえで、変位をバンプとしても足す）
    pub both: bool,
}

pub const EMISSION_SAMPLING_NONE: u8 = 0;
pub const EMISSION_SAMPLING_AUTO: u8 = 1;
pub const EMISSION_SAMPLING_FRONT: u8 = 2;
pub const EMISSION_SAMPLING_BACK: u8 = 3;
pub const EMISSION_SAMPLING_FRONT_BACK: u8 = 4;

impl Material {
    /// 光源としてサンプルする面（bit0 表, bit1 裏。0 = 光源としてサンプルしない）。
    /// Auto は Cycles と同じく、発光の見積もり（色 × 強さ。色がテクスチャやノードならその色を 1 とみなす）の
    /// RGB の最大が 0.5 を超えるときだけ両面をサンプルする（Mix Shader は係数を掛け、Add Shader は足したもの）
    pub fn emission_sides(&self) -> u8 {
        let c = match self.emission_color {
            Input::Const(v) => [v[0], v[1], v[2]],
            _ => [1.0; 3],
        };
        let est = mul(c, self.emission_strength);
        let mx = est[0].max(est[1]).max(est[2]);
        if !(mx > 0.0) {
            return 0;
        }
        match self.emission_sampling {
            EMISSION_SAMPLING_NONE => 0,
            EMISSION_SAMPLING_FRONT => 1,
            EMISSION_SAMPLING_BACK => 2,
            EMISSION_SAMPLING_FRONT_BACK => 3,
            _ => {
                if mx > 0.5 {
                    3
                } else {
                    0
                }
            }
        }
    }

    /// 発光の大まかな強さ（メッシュライトの選択確率に使う）
    pub fn emission_estimate(&self) -> V3 {
        let c = self.emission_color.color();
        mul(c, self.emission_strength)
    }
    fn black_diffuse_off(&mut self) {
        self.base_color = Input::rgb([0.0; 3]);
        self.specular_level = 0.0;
        self.metallic = Input::c(0.0);
    }
    fn lerp(a: &Material, b: &Material, t: f32) -> Material {
        let l = |x: f32, y: f32| x + (y - x) * t;
        let lv = |x: V3, y: V3| [l(x[0], y[0]), l(x[1], y[1]), l(x[2], y[2])];
        // 発光は「色×強さ」で混ぜる
        let ea = mul(a.emission_color.color(), a.emission_strength);
        let eb = mul(b.emission_color.color(), b.emission_strength);
        let e = lv(ea, eb);
        let emax = e[0].max(e[1]).max(e[2]);
        let emission_color = match (a.emission_color, b.emission_color) {
            (Input::Tex(_), _) if t < 0.5 => a.emission_color,
            (_, Input::Tex(_)) if t >= 0.5 => b.emission_color,
            _ if emax > 0.0 => Input::rgb(mul(e, 1.0 / emax)),
            _ => Input::rgb([0.0; 3]),
        };
        let emission_strength = match emission_color {
            Input::Tex(_) => l(a.emission_strength, b.emission_strength),
            _ => emax,
        };
        Material {
            name: a.name.clone(),
            base_color: Input::lerp(a.base_color, b.base_color, t),
            metallic: Input::lerp(a.metallic, b.metallic, t),
            roughness: Input::lerp(a.roughness, b.roughness, t),
            ior: l(a.ior, b.ior),
            alpha: Input::lerp(a.alpha, b.alpha, t),
            transmission: Input::lerp(a.transmission, b.transmission, t),
            specular_level: l(a.specular_level, b.specular_level),
            specular_tint: lv(a.specular_tint, b.specular_tint),
            coat_weight: l(a.coat_weight, b.coat_weight),
            coat_roughness: l(a.coat_roughness, b.coat_roughness),
            coat_ior: l(a.coat_ior, b.coat_ior),
            coat_tint: lv(a.coat_tint, b.coat_tint),
            sheen_weight: l(a.sheen_weight, b.sheen_weight),
            sheen_tint: lv(a.sheen_tint, b.sheen_tint),
            emission_color,
            emission_strength,
            emission_temp: mixed_temp(a, b),
            normal_map: if t < 0.5 { a.normal_map } else { b.normal_map },
            normal_strength: l(a.normal_strength, b.normal_strength),
            normal: if t < 0.5 { a.normal } else { b.normal },
            prog: None,
            disp: None,
            pass_index: a.pass_index,
            dispersion: l(a.dispersion, b.dispersion),
            sss: {
                // 方式・半径はサブサーフェスのある方のものを使い、重みだけ混ぜる
                let src = if a.sss.weight > 0.0 || b.sss.weight <= 0.0 { a.sss } else { b.sss };
                Subsurface { weight: l(a.sss.weight, b.sss.weight), ..src }
            },
            volume: None,
            volume_only: false,
            attrs: Vec::new(),
            anisotropic: Input::lerp(a.anisotropic, b.anisotropic, t),
            aniso_rotation: Input::lerp(a.aniso_rotation, b.aniso_rotation, t),
            tangent: match (a.tangent, b.tangent) {
                (Some(x), Some(y)) => Some(if t < 0.5 { x } else { y }),
                (x, y) => x.or(y),
            },
            bsdf_flags: mix_bsdf_flags(a, b, t),
            thin_film_thickness: l(a.thin_film_thickness, b.thin_film_thickness),
            thin_film_ior: l(a.thin_film_ior, b.thin_film_ior),
            sheen_roughness: if a.sheen_weight > 0.0 && b.sheen_weight <= 0.0 {
                a.sheen_roughness
            } else if b.sheen_weight > 0.0 && a.sheen_weight <= 0.0 {
                b.sheen_roughness
            } else {
                l(a.sheen_roughness, b.sheen_roughness)
            },
            diffuse_roughness: l(a.diffuse_roughness, b.diffuse_roughness),
            diffuse_transmission: lv(a.diffuse_transmission, b.diffuse_transmission),
            conductor_n: lv(a.conductor_n, b.conductor_n),
            conductor_k: lv(a.conductor_k, b.conductor_k),
            leaves: Vec::new(),
            emission_sampling: EMISSION_SAMPLING_AUTO,
            bump_correction: true,
            washi: None,
            igusa: None,
            karakami: None,
            ita: None,
            tsuchi: None,
            haku: None,
            nure: None,
            yuki: None,
            ha: None,
            hana: None,
            hotaru: false,
            hanabi: 0,
            akari: 0,
            raden: None,
            urushi: None,
            yu: None,
            ori: None,
            spec_shape: 0,
        }
    }
}

/// 混ぜた発光の黒体の温度: 片方だけが光るか、どちらも同じ温度のときだけ残る
fn mixed_temp(a: &Material, b: &Material) -> f32 {
    match (a.emission_strength > 0.0, b.emission_strength > 0.0) {
        (true, false) => a.emission_temp,
        (false, true) => b.emission_temp,
        _ if a.emission_temp == b.emission_temp => a.emission_temp,
        _ => 0.0,
    }
}

/// 混ぜた BSDF の方式: 金属のフレネルは金属の多い方、ほかは混ぜる割合の多い方のもの
fn mix_bsdf_flags(a: &Material, b: &Material, t: f32) -> u32 {
    let main = if t < 0.5 { a.bsdf_flags } else { b.bsdf_flags };
    let (ma, mb) = (a.metallic.scalar() * (1.0 - t), b.metallic.scalar() * t);
    let metal = if ma >= mb { a.bsdf_flags } else { b.bsdf_flags };
    (main & !BSDF_METAL_MASK) | (metal & BSDF_METAL_MASK)
}

pub enum TexData {
    /// RGBA8 を u32 に詰めたもの
    Ldr(Vec<u32>),
    /// RGBA float
    Hdr(Vec<[f32; 4]>),
}

pub struct Texture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub data: TexData,
    /// LDR のとき sRGB → リニア変換が必要か
    pub srgb: bool,
    pub closest: bool,
    /// 0 repeat, 1 extend, 2 clip, 3 mirror
    pub extension: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightKind {
    Point,
    Sun,
    Spot,
    Area,
    /// 炎（段階 36。blendrt 独自）: 点のライトに炎の設定を入れたもの
    Flame(Flame),
    /// 花火（段階 68。blendrt 独自）: 点のライトに花火の玉の設定を入れたもの。ライトの原点が筒の口、ローカルの +Z へ打ち上げる
    Hanabi(crate::hanabi::Shell),
}

/// 炎の光源（段階 36）。しずく形の中が場所ごとに光り、向こうが透ける。ライトの原点が根元、ローカルの +Z が上
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flame {
    /// 高さ・一番太い所の太さ（m）
    pub height: f32,
    pub width: f32,
    /// 光度（cd）
    pub candela: f32,
    /// 色温度（K）
    pub temperature: f32,
    /// ゆらぎ（段階 44）: 光度のゆらぎの大きさ（ln の標準偏差。0 = 止まった炎）・部屋の空気の流れの速さ（m/s）・乱数の種
    pub flicker: f32,
    pub draught: f32,
    pub seed: u32,
    /// 今の時刻の形（Scene::set_time が決める）
    pub pose: crate::honoo::Pose,
    /// 薪の火（段階 63）: 燃えるガスの塊の集まりで描く。太さは火床の径、高さは炎の高さ（50% の高さ）、sources は燃えている薪の数
    pub maki: bool,
    pub sources: u32,
    /// 薪の置き方: 1 本ずつ、ライトのローカル座標の両端と半径（m）。燃えるガスは薪の表面から出る
    pub logs: [[f32; 7]; crate::maki::MAX_LOGS],
    pub n_logs: u32,
    /// 火の粉の多さ（段階 65。はぜる回数に掛ける。0 で火の粉なし）
    pub sparks: f32,
    /// 煙の多さ（段階 66。煙の粒の量に掛ける。0 で煙なし）
    pub smoke: f32,
}

impl Default for Flame {
    /// 和ろうそくの炎（光度は 1 m で 1.12 lx という測定値から。形と色温度は、ろうそくのおよその値）
    fn default() -> Self {
        Flame { height: 0.045, width: 0.012, candela: 1.1, temperature: 1900.0, flicker: 0.0, draught: 0.0, seed: 0, pose: Default::default(), maki: false, sources: crate::maki::SOURCES_DEFAULT, logs: [[0.0; 7]; crate::maki::MAX_LOGS], n_logs: 0, sparks: 1.0, smoke: 1.0 }
    }
}

/// 炎のゆらぎ（段階 44）の既定: 光度のゆらぎの大きさと、空気の流れの速さ（m/s）
pub const FLICKER_DEFAULT: (f32, f32) = (0.15, 0.05);

/// 最大の視感効果度（lm/W）。シーンの値の 1 は「∫ L ȳ dλ = 1 W」の白で、輝度にすると 683 cd/m²（Sky Texture の空と同じ単位）
pub const LUMINOUS_EFFICACY: f32 = 683.0;

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Light {
    pub name: String,
    pub kind: LightKind,
    pub pos: V3,
    /// 光が向く方向（ライトの -Z）
    pub dir: V3,
    /// エリアライトの X/Y 軸（単位ベクトル）
    pub axis_u: V3,
    pub axis_v: V3,
    pub size_u: f32,
    pub size_v: f32,
    pub ellipse: bool,
    /// 色 × 強さ（W、サンは W/m²）
    pub strength: V3,
    pub radius: f32,
    pub spot_size: f32,
    pub spot_blend: f32,
    pub sun_angle: f32,
    /// Soft Falloff（点・スポット）: 半径の球ではなく、受ける点の方を向いた円盤として光る（Cycles の既定）
    pub soft_falloff: bool,
    /// 色温度（K。0 = 使わない。段階 36）。strength には温度の色を掛けていない
    pub temperature: f32,
    /// 灯のスペクトル（段階 73。0 = 使わない、1〜7 = akari.rs の灯の種類）。色温度より先に使う。strength には灯の色を掛けていない
    pub akari: u32,
    /// ライトリンク・シャドウリンク（照らすセット・影を落とすセット）とライトグループ
    pub link: ObjLink,
}

#[derive(Clone, Debug)]
pub struct Camera {
    pub ortho: bool,
    pub world: M4,
    pub lens_mm: f32,
    pub sensor_x: f32,
    pub sensor_y: f32,
    /// 0 auto, 1 horizontal, 2 vertical
    pub sensor_fit: i32,
    pub shift: [f32; 2],
    pub ortho_scale: f32,
    pub clip_start: f32,
    pub aperture_radius: f32,
    /// 絞りの F 値（被写界深度を切っていても入れる。絞りの回折に使う。0 = 分からない）
    pub fstop: f32,
    /// 本当の焦点距離（mm。set_viewport は lens_mm を 1 にするので、回折の画素の大きさはこれで求める）
    pub focal_mm: f32,
    pub focus_distance: f32,
    /// ピントの合う面の傾き（段階 109。tan。[0] は右、[1] は上ほど遠くに合う）
    pub focus_tilt: [f32; 2],
    /// 露光中のピント送りの先の距離（0 = 送らない）と、はじめのピントに止めておく時間の割合
    pub focus_pull: f32,
    pub focus_hold: f32,
    /// 絞りの羽根の数（3 未満は円）
    pub blades: u32,
    /// 羽根の回転（ラジアン）
    pub blade_rotation: f32,
    /// 絞りの縦横比（1 より大きいと縦長のボケ）
    pub aperture_ratio: f32,
    /// 描く範囲とカメラの枠の関係（段階 110。ビューポートはカメラの枠より広い・狭い範囲を映す）: 長い辺の半分の比と、
    /// 中心のずれ（枠の長い辺の半分を 1 とする）。猫目ボケの強さを、枠の中の位置で決めるのに使う
    pub frame: [f32; 3],
    /// レンズの設計データで描く（段階 21。None なら Cycles と同じ薄いレンズ）
    pub lens: Option<crate::lens::LensSpec>,
    /// 露光の間の動き（段階 122）: world の、時刻ごとの並び（motion::keys。空 = 動かない）
    pub motion: Vec<M4>,
    /// 用意したレンズ（Scene::prepare_lens が解像度とあわせて作る）
    pub lens_gpu: Option<std::sync::Arc<crate::lens::LensGpu>>,
}

impl Camera {
    /// アオリ・ピント送りの設定。使わない（被写界深度を切ってある・平行投影・どちらも 0）なら None
    pub fn focus_fx(&self) -> Option<crate::lens::FocusFx> {
        if self.ortho || self.aperture_radius <= 0.0 || self.focus_distance <= 0.0 {
            return None;
        }
        let pull = (self.focus_pull > 0.0).then_some(self.focus_pull);
        (self.focus_tilt != [0.0; 2] || pull.is_some()).then_some(crate::lens::FocusFx { tilt: self.focus_tilt, pull })
    }

    /// カメラが無いときの仮の値（--view で上書きされる前提）
    pub fn default_view() -> Self {
        Camera {
            ortho: false,
            world: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
            lens_mm: 50.0,
            sensor_x: 36.0,
            sensor_y: 24.0,
            sensor_fit: 0,
            shift: [0.0, 0.0],
            ortho_scale: 6.0,
            clip_start: 0.1,
            aperture_radius: 0.0,
            fstop: 0.0,
            focal_mm: 50.0,
            focus_distance: 10.0,
            focus_tilt: [0.0; 2],
            focus_pull: 0.0,
            focus_hold: 0.0,
            blades: 0,
            blade_rotation: 0.0,
            aperture_ratio: 1.0,
            frame: [1.0, 0.0, 0.0],
            lens: None,
            motion: Vec::new(),
            lens_gpu: None,
        }
    }

    /// 画面の半幅・半高（透視は tan、平行投影はワールドの長さ）と、長い方の値。センサーフィットを入れる
    pub fn half_extent(&self, width: u32, height: u32) -> (f32, f32, f32) {
        let (wf, hf) = (width as f32, height as f32);
        let horizontal = match self.sensor_fit {
            1 => true,
            2 => false,
            _ => wf >= hf,
        };
        let s = if self.ortho {
            self.ortho_scale * 0.5
        } else {
            let sensor = if self.sensor_fit == 2 { self.sensor_y } else { self.sensor_x };
            0.5 * sensor / self.lens_mm
        };
        if horizontal { (s, s * hf / wf, s) } else { (s * wf / hf, s, s) }
    }

    /// 絵の幅にあたるフィルムの幅（mm）。粒子の大きさを決める（addon の export.film_gate と同じ）
    pub fn film_gate(&self, width: u32, height: u32) -> f32 {
        let k = width as f32 / height.max(1) as f32;
        match self.sensor_fit {
            2 => self.sensor_y * k,
            1 => self.sensor_x,
            _ => self.sensor_x * k.min(1.0),
        }
    }

    /// カメラのレンズ（段階 21）を、解像度とピント・絞りにあわせて用意し、警告を返す。
    /// 用意できなければ警告して、Cycles と同じ薄いレンズで描く。draft: 粗く速く（LensParams::draft）
    pub fn prepare_lens(&mut self, width: u32, height: u32, draft: bool) -> Vec<String> {
        self.lens_gpu = None;
        let Some(spec) = self.lens.clone() else { return Vec::new() };
        if self.ortho {
            return vec!["平行投影のカメラにはレンズを使えないので、そのまま描きます".into()];
        }
        let (w, h) = (width.max(1), height.max(1));
        let (hw, hh, hmax) = self.half_extent(w, h);
        let f = spec.focal_mm.max(1e-3) * 1e-3;
        // シフトはフィルムの点を動かす（センサーを動かすのと同じ）ので、射出瞳の表はその分まで作る
        let sx = (self.shift[0] * 2.0 * hmax / hw).abs();
        let sy = (self.shift[1] * 2.0 * hmax / hh).abs();
        let params = crate::lens::LensParams {
            spec,
            fstop: if self.aperture_radius > 0.0 { Some(f / (2.0 * self.aperture_radius)) } else { None },
            focus: self.focus_distance,
            fx: self.focus_fx().unwrap_or_default(),
            shape: crate::lens::StopShape {
                blades: if self.blades >= 3 { self.blades } else { 0 },
                rotation: self.blade_rotation,
                inv_ratio: 1.0 / self.aperture_ratio.max(1e-3),
            },
            film_half: [hw * f, hh * f],
            film_extent: [hw * f * (1.0 + sx), hh * f * (1.0 + sy)],
            draft,
        };
        match crate::lens::prepare(&params) {
            Ok(g) => {
                let warnings = g.warnings.clone();
                self.lens_gpu = Some(std::sync::Arc::new(g));
                warnings
            }
            Err(e) => vec![format!("レンズを用意できないので、薄いレンズで描きます（{e:#}）")],
        }
    }

    /// Blender のビューポートの視点で置き換える。
    /// `view_to_world` と `proj`（region_3d.window_matrix）は mathutils と同じ行優先。
    /// 画像の縦横比は proj と同じであること（P00 / P11 = 高さ / 幅）。
    pub fn set_viewport(&mut self, view_to_world: &M4, proj: &M4, clip_start: f32) {
        // M4 は列（軸）ごとに持つ: world[i] = i 番目の軸, world[3] = 位置
        for i in 0..4 {
            for r in 0..4 {
                self.world[i][r] = view_to_world[r][i];
            }
        }
        self.ortho = (proj[3][3] - 1.0).abs() < 1e-6;
        let half_w = 1.0 / proj[0][0];
        let half_h = 1.0 / proj[1][1];
        // 画面空間のシフト: 透視は P02, P12、平行投影は -P03, -P13
        let (sx, sy) = if self.ortho { (-proj[0][3], -proj[1][3]) } else { (proj[0][2], proj[1][2]) };
        // metal.rs の換算（横基準のセンサーフィット）に合わせて逆算する
        self.sensor_fit = 1;
        self.lens_mm = 1.0;
        self.sensor_x = 2.0 * half_w;
        self.ortho_scale = 2.0 * half_w;
        self.shift = [sx * 0.5, sy * half_h / (2.0 * half_w)];
        self.clip_start = clip_start;
        self.aperture_radius = 0.0;
        self.lens = None;
        self.lens_gpu = None;
    }
}

#[derive(Clone, Debug)]
pub struct World {
    pub color: V3,
    pub strength: f32,
    pub env_tex: i32,
    /// 環境テクスチャの Z 軸回転（Mapping ノード）
    pub rotation_z: f32,
    /// ワールドのボリューム（一様なものだけ）: 散乱係数, 吸収係数, 発光, 異方性
    pub volume: Option<WorldVolume>,
    /// AO の Distance（Ambient Occlusion ノードの Distance が 0 のときに使う。Cycles と同じ）
    pub ao_distance: f32,
    /// Background の Color につないだ Sky Texture（color は 1 にする）
    pub sky: Option<std::sync::Arc<crate::sky::Sky>>,
    /// その表（Single / Multiple Scattering）のテクスチャ番号（-1 = なし）
    pub sky_tex: i32,
    /// 太陽の向きと円盤の半径（Cycles の sun guiding。w = 0 なら使わない）
    pub sky_sun: [f32; 4],
    /// World の Sampling（Cycles の sampling_method）: 0 None（光源として選ばない）, 1 Auto, 2 Manual
    pub sampling: u32,
    /// Manual のときの重点マップの幅（Map Resolution。高さは半分）
    pub map_resolution: u32,
    /// 雨（段階 42。アドオンの設定）: 濡れた面の水たまりに波紋を立てる
    pub rain: Option<crate::ame::Rain>,
    /// 光柱（段階 74。アドオンの設定）: 水平に浮かぶ板の形の氷の結晶の層
    pub kouchu: Option<Kouchu>,
    /// 空気の澄み具合（段階 77。アドオンの設定）
    pub kuuki: Option<Kuuki>,
    /// ワールドの場所と日時の設定（月夜・薄明を使わなくても読む。段階 92）
    pub when: Option<crate::night::NightInput>,
    /// 一日を一度に描く（段階 92。CLI の --day）
    pub day: Option<std::sync::Arc<crate::day::Day>>,
}

/// 空気の澄み具合（段階 77）: 気温・湿度・乾いた空気の見通しから、空気の分子と細かい粒が光を散らす量を決める（metal.rs の kuuki_uniforms）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kuuki {
    /// 気温（℃）
    pub temp: f32,
    /// 相対湿度（0〜1）
    pub humidity: f32,
    /// 湿度 40% 以下の乾いた空気での見通し（m。粒の量を決める）
    pub vis_dry: f32,
    /// 空気の層の上の高さ（ワールドの z、m）と、カメラからの半径（m）
    pub top: f32,
    pub radius: f32,
    /// 水滴の霧（段階 99）: 見通し（m。0 = 霧なし）, 上の高さ（ワールドの z、m）, 上の端のぼけ（m。この高さの幅で薄くなって消える）,
    /// 水滴の有効直径（µm）, 大きさのばらつき（有効分散）
    pub kiri: [f32; 5],
    /// 霧のむら（段階 100）: 強さ（0〜1。0 = なし）, 大きさ（m）, 風の速さ（m/s）, 風の吹いて行く向き（ラジアン。0 = +X、90° = +Y）, 時刻（秒）
    pub mura: f32,
    pub mura_size: f32,
    pub wind: f32,
    pub wind_dir: f32,
    pub time: f32,
}

impl Default for Kuuki {
    fn default() -> Self {
        Kuuki { temp: 10.0, humidity: 0.6, vis_dry: 50_000.0, top: 1000.0, radius: 20_000.0, kiri: [0.0, 100.0, 30.0, 15.0, 0.1], mura: 0.0, mura_size: 60.0, wind: 1.0, wind_dir: 0.0, time: 0.0 }
    }
}

/// 光柱（段階 74）: 地面の近くに水平にそろって浮かぶ、板の形の氷の結晶（ダイヤモンドダスト）の層。
/// 結晶の上下の面が鏡になって灯の光を返し、灯の上と下に光の柱が立つ
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kouchu {
    /// そろった板の、上から見た面積 × 数（1/m）
    pub density: f32,
    /// 板の傾きの標準偏差（rad）
    pub tilt: f32,
    /// 層の下と上の高さ（ワールドの z、m）
    pub bottom: f32,
    pub top: f32,
    /// 数えるカメラからの距離の上限（m）
    pub range: f32,
    /// むら（段階 75）: 結晶のある所の割合（0〜1。1 なら一様）と、ひとかたまりの横の大きさ（m）
    pub cover: f32,
    pub patch: f32,
    /// 細氷のきらめき（段階 76）: 向きのばらばらな結晶の、面積 × 数（1/m。0 = なし）、結晶の差し渡し（m）、数える距離の上限（m）
    pub kira: f32,
    pub kira_size: f32,
    pub kira_range: f32,
    /// ハロ（段階 78）: 結晶の中を通って曲がる光（22°・46° のハロ、幻月、幻日環）を描くか。板の厚さ / 差し渡し（側面の広さ）
    pub halo: bool,
    pub thick: f32,
    /// 結晶で弱まる光（段階 79）: 光柱・きらめき・空気と、層の向こうの物の光を、結晶の影の面積 × 数で弱めるか
    pub ext: bool,
}

impl Default for Kouchu {
    fn default() -> Self {
        Kouchu { density: 3e-3, tilt: 0.5f32.to_radians(), bottom: 0.0, top: 100.0, range: 3000.0, cover: 1.0, patch: 150.0, kira: 0.0, kira_size: 3e-4, kira_range: 30.0, halo: false, thick: 0.2, ext: true }
    }
}

/// ワールドが無いときの AO の距離（Cycles と同じく、どこまでも遮るものを探す）
pub const NO_WORLD_AO_DISTANCE: f32 = 1e30;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldVolume {
    pub scatter: V3,
    pub absorb: V3,
    pub emission: V3,
    pub anisotropy: f32,
    /// HG でない位相関数（Volume::phase と同じ形。段階 82）
    pub phase: [f32; 4],
}

#[derive(Default, Clone)]
pub struct Geometry {
    /// 頂点（三角形のコーナーごと）
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub tangents: Vec<[f32; 4]>,
    pub tri_material: Vec<u32>,
    /// 三角形ごとの元のオブジェクト（Scene::objects の番号）。展開した形状だけが持つ
    pub tri_object: Vec<u32>,
    /// UV マップがある（無ければ UV パスは 0）
    pub has_uv: bool,
    /// Attribute / Color Attribute ノードが読む属性（コーナーごと）
    pub attrs: Vec<GeoAttr>,
    /// コーナーごとの頂点の番号（形を動かす変位で、同じ頂点のコーナーを同じだけ動かすため）。
    /// 長さが合わなければ、位置が同じコーナーを同じ頂点とみなす
    pub verts: Vec<u32>,
    /// 頂点の番号の数（verts の最大 + 1。次のオブジェクトの番号の始まり）
    pub nverts: u32,
    /// 三角形ごとのフラットな面か（空ならすべてスムーズ）
    pub flat: Vec<bool>,
    /// 適応的な細分化のメッシュのコーナーの、細分化で求めた頂点の法線（段階 26）。形を動かす変位はフラットな面でも
    /// この向きに動かす（Cycles は細分化したメッシュに頂点の法線だけを持たせる）。NaN か範囲外のコーナーは使わない
    pub disp_normals: Vec<[f32; 3]>,
    /// 自動のテクスチャ空間（中心・半径）。None なら頂点の範囲から求める（適応的な細分化では細分化する前の範囲）
    pub texspace: Option<(V3, V3)>,
    /// 露光の間に変形する形状の、時刻ごとの頂点と法線（段階 122）
    pub deform: Option<crate::motion::Deform>,
}

/// 形状の属性 1 つ。コーナーごとに [x, y, z, アルファ]（float は (f, f, f, 1)、float2 は (x, y, 0, 1)）。
/// そのオブジェクトに無い属性のコーナーはアルファのビットを 0xffffffff にする（ATTR_MISSING）
#[derive(Clone, Debug)]
pub struct GeoAttr {
    pub name: String,
    /// float2（Fac は x。それ以外は 3 成分の平均）
    pub float2: bool,
    pub data: Vec<[f32; 4]>,
}

/// そのオブジェクトに無い属性の値
pub const ATTR_MISSING: [f32; 4] = [0.0, 0.0, 0.0, f32::from_bits(0xffff_ffff)];

/// Color Attribute ノードの名前なし（既定のカラー属性）を表す名前
pub const DEFAULT_COLOR_ATTR: &str = "\u{1}default_color";

/// 属性の名前のハッシュ（FNV-1a。ノードプログラムと形状の属性で同じもの）
pub fn attr_hash(name: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in name.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

impl Geometry {
    /// start 以降のコーナーに属性を足す（new の各 data は start 以降の分）。
    /// 前のコーナーに無い属性・今回無い属性は ATTR_MISSING で埋める
    pub fn append_attrs(&mut self, start: usize, new: Vec<GeoAttr>) {
        let end = self.positions.len();
        for n in new {
            match self.attrs.iter_mut().find(|a| a.name == n.name) {
                Some(a) => {
                    a.data.resize(start, ATTR_MISSING);
                    a.data.extend(n.data);
                }
                None => {
                    let mut data = vec![ATTR_MISSING; start];
                    data.extend(n.data);
                    self.attrs.push(GeoAttr { name: n.name, float2: n.float2, data });
                }
            }
        }
        for a in &mut self.attrs {
            a.data.resize(end, ATTR_MISSING);
        }
    }
}

/// 展開した形状の元のオブジェクト（Object 座標・Generated 座標・Object Info に使う）
#[derive(Clone, Debug)]
pub struct ObjectInfo {
    /// ローカル → ワールド（列ごと）
    pub matrix: M4,
    /// テクスチャ空間（Generated 座標の範囲）の中心と半径
    pub tex_loc: V3,
    pub tex_size: V3,
    /// Object Info の Random の元（Cycles の random_id）
    pub random: u32,
    /// パスインデックス（Object Index パス用）
    pub pass_index: u32,
    /// UV マップがある
    pub has_uv: bool,
    /// ライトリンク（受け手・遮る側のセット、発光するときのマスク）とライトグループ
    pub link: ObjLink,
    /// オブジェクトの色（Object Info の Color / Alpha）
    pub color: [f32; 4],
    /// Shadow Terminator の（Geometry Offset, Shading Offset）。段階 29
    pub terminator: [f32; 2],
}

/// Shadow Terminator の既定値（Blender の DNA と同じ。Geometry Offset 0.1、Shading Offset 0）
pub const TERMINATOR_DEFAULT: [f32; 2] = [0.1, 0.0];

/// 形状の範囲から Blender の自動テクスチャ空間（中心・半径）を求める（BKE_mesh_texspace_calc）
pub fn texspace_of(points: impl Iterator<Item = V3>) -> (V3, V3) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for p in points {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    if lo[0] > hi[0] {
        return ([0.0; 3], [1.0; 3]);
    }
    let loc = std::array::from_fn(|k| (lo[k] + hi[k]) * 0.5);
    let size = std::array::from_fn(|k| {
        let s = (hi[k] - lo[k]) * 0.5;
        if s == 0.0 {
            1.0
        } else if s > 0.0 && s < 1e-5 {
            1e-5
        } else {
            s
        }
    });
    (loc, size)
}

/// Cycles と同じオブジェクトの random_id（hash_uint2(hash_string(名前), 0)）
pub fn object_random_id(name: &str) -> u32 {
    let mut h: u32 = 0;
    for c in name.bytes() {
        h = h.wrapping_mul(37).wrapping_add(c as u32);
    }
    hash_uint2(h, 0)
}

/// Jenkins lookup3（Cycles の hash_uint2）
pub fn hash_uint2(kx: u32, ky: u32) -> u32 {
    let rot = |x: u32, k: u32| x.rotate_left(k);
    let mut a = 0xdeadbeefu32.wrapping_add(2 << 2).wrapping_add(13);
    let mut b = a;
    let mut c = a;
    b = b.wrapping_add(ky);
    a = a.wrapping_add(kx);
    c ^= b;
    c = c.wrapping_sub(rot(b, 14));
    a ^= c;
    a = a.wrapping_sub(rot(c, 11));
    b ^= a;
    b = b.wrapping_sub(rot(a, 25));
    c ^= b;
    c = c.wrapping_sub(rot(b, 16));
    a ^= c;
    a = a.wrapping_sub(rot(c, 4));
    b ^= a;
    b = b.wrapping_sub(rot(a, 14));
    c ^= b;
    c = c.wrapping_sub(rot(b, 24));
    c
}

impl Geometry {
    pub fn tri_count(&self) -> usize {
        self.tri_material.len()
    }
    /// 自動のテクスチャ空間（中心・半径）
    pub fn texspace(&self) -> (V3, V3) {
        self.texspace.unwrap_or_else(|| texspace_of(self.positions.iter().copied()))
    }
}

impl Scene {
    /// インスタンスをワールド座標の 1 つの形状に展開する。BLAS を直接たどれるので
    /// インスタンス AS より 2 割ほど速く描ける。展開すると大きくなりすぎるとき
    /// （同じ形状の複製が多いとき）と、形状をレンダラーから使い回すときは展開しない。
    /// 展開したら true。露光の間に動く物（段階 122）は展開せず、後ろにインスタンスのまま残す
    pub fn flatten(&mut self) -> bool {
        const SMALL: usize = 4_000_000;
        if self.instances.len() <= 1 && self.instances.first().is_none_or(|i| i.matrix == identity()) {
            return false;
        }
        if self.meshes.iter().any(|m| m.geo.is_none()) {
            return false;
        }
        let unique: usize = self.meshes.iter().filter_map(|m| m.geo.as_ref()).map(|g| g.tri_count()).sum();
        let placed = self.tri_count();
        if placed > SMALL && placed * 4 > unique * 5 {
            return false;
        }
        let moving: Vec<bool> = self.instances.iter().map(|i| self.moves(i)).collect();
        if moving.iter().all(|&m| m) {
            return false;
        }

        let mut geo = Geometry::default();
        geo.positions.reserve(placed * 3);
        geo.normals.reserve(placed * 3);
        geo.uvs.reserve(placed * 3);
        geo.tangents.reserve(placed * 3);
        geo.tri_material.reserve(placed);
        geo.tri_object.reserve(placed);
        let mut objects = Vec::with_capacity(self.instances.len());
        let mut names = Vec::new();
        let mut texspaces: HashMap<usize, (V3, V3)> = HashMap::new();
        for (k, inst) in self.instances.iter().enumerate() {
            let Some(src) = self.meshes[inst.mesh].geo.as_ref() else { continue };
            if moving[k] {
                continue;
            }
            if let Some(n) = self.instance_names.get(k) {
                names.push(n.clone());
            }
            let (tex_loc, tex_size) = *texspaces.entry(inst.mesh).or_insert_with(|| src.texspace());
            let oi = objects.len() as u32;
            objects.push(ObjectInfo {
                matrix: inst.matrix,
                tex_loc,
                tex_size,
                random: inst.random,
                pass_index: inst.pass_index,
                has_uv: src.has_uv,
                link: inst.link,
                color: inst.color,
                terminator: inst.terminator,
            });
            let m = &inst.matrix;
            // 法線は逆転置行列（余因子行列 × 行列式の符号）で変換し、鏡像なら三角形の向きを戻す
            let det = determinant3(m);
            let flip = det < 0.0;
            let sgn = if flip { -1.0 } else { 1.0 };
            let c = |r: usize, k: usize| m[k][r]; // 行 r, 列 k
            let cof = [
                [c(1, 1) * c(2, 2) - c(1, 2) * c(2, 1), c(1, 2) * c(2, 0) - c(1, 0) * c(2, 2), c(1, 0) * c(2, 1) - c(1, 1) * c(2, 0)],
                [c(0, 2) * c(2, 1) - c(0, 1) * c(2, 2), c(0, 0) * c(2, 2) - c(0, 2) * c(2, 0), c(0, 1) * c(2, 0) - c(0, 0) * c(2, 1)],
                [c(0, 1) * c(1, 2) - c(0, 2) * c(1, 1), c(0, 2) * c(1, 0) - c(0, 0) * c(1, 2), c(0, 0) * c(1, 1) - c(0, 1) * c(1, 0)],
            ];
            let xn = |n: V3| -> V3 { normalize(mul(std::array::from_fn(|r| cof[r][0] * n[0] + cof[r][1] * n[1] + cof[r][2] * n[2]), sgn)) };
            let ns = inst.materials.len().max(1);
            let start = geo.positions.len();
            // 頂点の番号はインスタンスごとにずらす（番号が無い形状は、位置で同じ頂点とみなす印として MAX）
            let has_verts = src.verts.len() == src.positions.len();
            let vbase = geo.nverts;
            for t in 0..src.tri_count() {
                let order = if flip { [0, 2, 1] } else { [0, 1, 2] };
                for k in order {
                    let i = 3 * t + k;
                    geo.verts.push(if has_verts { vbase + src.verts[i] } else { u32::MAX });
                    geo.positions.push(xform_point(m, src.positions[i]));
                    geo.normals.push(xn(src.normals[i]));
                    geo.uvs.push(src.uvs[i]);
                    let tg = src.tangents[i];
                    let d = normalize(xform_dir(m, [tg[0], tg[1], tg[2]]));
                    // 鏡像では cross(N, T) が逆向きになるので、従接線の符号も裏返す
                    geo.tangents.push([d[0], d[1], d[2], tg[3] * sgn]);
                }
                let slot = (src.tri_material[t] as usize).min(ns - 1);
                geo.tri_material.push(inst.materials.get(slot).copied().unwrap_or(0));
                geo.tri_object.push(oi);
                geo.flat.push(src.flat.get(t).copied().unwrap_or(false));
                if src.disp_normals.len() > 3 * t {
                    geo.disp_normals.resize(start + 3 * t, [f32::NAN; 3]);
                    for k in order {
                        let n = src.disp_normals[3 * t + k];
                        geo.disp_normals.push(if n[0].is_nan() { n } else { xn(n) });
                    }
                }
            }
            geo.nverts = vbase + if has_verts { src.nverts } else { 0 };
            if !src.attrs.is_empty() || !geo.attrs.is_empty() {
                let order = if flip { [0, 2, 1] } else { [0, 1, 2] };
                let new = src
                    .attrs
                    .iter()
                    .map(|a| GeoAttr {
                        name: a.name.clone(),
                        float2: a.float2,
                        data: (0..src.tri_count()).flat_map(|t| order.map(|k| a.data[3 * t + k])).collect(),
                    })
                    .collect();
                geo.append_attrs(start, new);
            }
        }
        let nmat = self.materials.len().max(1) as u32;
        let all = std::mem::take(&mut self.instances);
        let all_names = std::mem::take(&mut self.instance_names);
        let mut old: Vec<Option<SceneMesh>> = std::mem::take(&mut self.meshes).into_iter().map(Some).collect();
        self.meshes = vec![SceneMesh { key: 0, geo: Some(geo) }];
        self.instances = vec![SceneInstance { mesh: 0, matrix: identity(), materials: (0..nmat).collect(), random: 0, pass_index: 0, link: ObjLink::default(), color: [1.0; 4], terminator: TERMINATOR_DEFAULT, motion: Vec::new() }];
        self.objects = objects;
        self.object_names = if names.len() == self.objects.len() { names } else { Vec::new() };
        self.instance_names = vec!["（展開した形状）".to_string()];
        let mut at: HashMap<usize, usize> = HashMap::new();
        for (k, mut inst) in all.into_iter().enumerate().filter(|(k, _)| moving[*k]) {
            inst.mesh = *at.entry(inst.mesh).or_insert_with(|| {
                self.meshes.push(old[inst.mesh].take().unwrap());
                self.meshes.len() - 1
            });
            self.instances.push(inst);
            self.instance_names.push(all_names.get(k).cloned().unwrap_or_else(|| format!("動く物 {k}")));
        }
        true
    }

    /// 持っている形状の三角形の数（使い回す形状は 1 回だけ数える）
    pub fn mesh_tri_count(&self) -> usize {
        self.meshes.iter().filter_map(|m| m.geo.as_ref()).map(|g| g.tri_count()).sum()
    }

    /// 置かれている三角形の数（形状を使い回すものは数えない）
    pub fn tri_count(&self) -> usize {
        self.instances
            .iter()
            .filter_map(|i| self.meshes[i.mesh].geo.as_ref())
            .map(|g| g.tri_count())
            .sum()
    }
}

/// blendrt 独自の光の表現（描画の中でかけるもの）。既定はすべて無効
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LightFx {
    /// 霧の濃さ（1/m。0 = 霧なし）
    pub fog_density: f32,
    /// 霧の色（散乱の割合。白ほど明るい霧、残りは吸収）
    pub fog_color: V3,
    /// 霧の前方散乱（Henyey-Greenstein の g。正で光の来る方向に明るい）
    pub fog_anisotropy: f32,
    /// 霧の範囲（カメラからの半径 m）
    pub fog_radius: f32,
    /// 猫目ボケ（鏡筒で絞りが欠ける強さ。0..1、被写界深度があるときだけ効く）
    pub cat_eye: f32,
    /// すべてのガラス・透過に足す分散（アッベ数の逆数。マテリアルの Dispersion に足す）
    pub dispersion: f32,
    /// 灯のボケ（段階 113）: 小さな灯のボケを、灯の側からレンズを通して描かない（ふつうは自動で使う）
    pub no_lamp_bokeh: bool,
    /// コースティクスの光子（段階 22）: 1 サンプルごとに飛ばす光子の数（0 = 使わない）
    pub caustic_photons: u32,
    /// 光子を集める半径の倍率（自動で決めた半径に掛ける。0 は 1 と同じ）
    pub caustic_radius: f32,
    /// 鏡・ガラスとみなす粗さの上限（Blender の Roughness）
    pub caustic_roughness: f32,
    /// スペクトルで描く（段階 32）。RGB でなく、パスごとに選んだ 3 つの波長で光を運ぶ
    pub spectral: bool,
    /// 夜の目（段階 37）の強さ（0 = 使わない）・青み・ぼけの倍率
    pub night_eye: f32,
    pub night_blue: f32,
    pub night_blur: f32,
    /// 今のフレームの時刻（秒）。雨の波紋（段階 42）と炎のゆらぎ（段階 44）に使う
    pub time: f32,
    /// 1 フレームの長さ（秒）。炎のゆらぎは、この半分の間（180° のシャッター）の平均にする
    pub frame_len: f32,
    /// 向きの学習（段階 43）: 学習した向きを選ぶ確率（0 = 使わない。負 = 自動で、絶対値が確率。段階 52）
    pub guide: f32,
    /// 拡散で跳ね返った後の点でもバンプを計算する（段階 70。既定では省く）
    pub bump_all: bool,
    /// 場所で変わるボリュームを、段階 80 までのレイマーチング（速いが、細かい模様では明るく偏る）で描く（段階 81。既定では偏りのない方法）
    pub vol_march: bool,
    /// ポジフィルムで撮る（段階 115）
    pub film: crate::film::Setup,
    /// 偏光（段階 121）: 反射・屈折で生まれる光の偏りも運ぶ
    pub polar: bool,
    /// PL フィルター（polar のときだけ）と、その向き（rad。0 = 縦の偏りを通す = 水面や床の映り込みを消す）
    pub pl: bool,
    pub pl_angle: f32,
}

/// 向きの学習で、学習した向きを選ぶ確率の既定
pub const GUIDE_DEFAULT: f32 = 0.75;
/// 光子の数の既定（1 サンプルごと）
pub const CAUSTIC_PHOTONS_DEFAULT: u32 = 1 << 18;
/// 鏡・ガラスとみなす粗さの既定
pub const CAUSTIC_ROUGHNESS_DEFAULT: f32 = 0.1;

/// 夜の目の青みの既定: 暗い所の色度が D65 と (0.25, 0.25) の真ん中（Jensen ら 2000 が測った夜の絵 10 枚の平均に近い）
pub const NIGHT_BLUE_DEFAULT: f32 = 0.5;

pub struct Settings {
    /// blendrt 独自の光の表現
    pub light_fx: LightFx,
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    pub max_bounces: u32,
    pub diffuse_bounces: u32,
    pub glossy_bounces: u32,
    pub transmission_bounces: u32,
    pub transparent_bounces: u32,
    /// ロシアンルーレットをしない反射の回数（Cycles の Min Light Bounces）と透明バウンスの回数（Min Transparent Bounces）
    pub min_light_bounces: u32,
    pub min_transparent_bounces: u32,
    /// ボリュームの中で散乱を続ける回数（Cycles の Volume Bounces）
    pub volume_bounces: u32,
    /// 場所で変わるボリュームの歩幅の倍率（Cycles の Step Rate）
    pub volume_step_rate: f32,
    /// ライトツリーで光源を選ぶ（Cycles の Light Tree）
    pub use_light_tree: bool,
    pub clamp_direct: f32,
    pub clamp_indirect: f32,
    pub filter_width: f32,
    pub filter_glossy: f32,
    pub view_transform: String,
    pub look: String,
    pub exposure: f32,
    pub gamma: f32,
    /// ホワイトバランスの色温度（K）と色かぶり（段階 41）。使わなければ None
    pub white_balance: Option<[f32; 2]>,
    /// ライトグループの数（パスを作るもの。0 = なし）と、ワールドのライトグループ（0 = なし、1 から）
    pub lightgroups: u32,
    pub world_lightgroup: u32,
    /// シャッターの開き方の表（段階 122。motion::shutter_table。空 = 露光の間ずっと同じだけ開いている）
    pub shutter: Vec<f32>,
    /// 縦横 2 倍で描いて縮める（段階 130。double::setup）。width・height・samples は、描くときの値になっている
    pub double: bool,
}

/// 1 つの形状（ローカル座標）。tri_material はマテリアルスロットの番号
pub struct SceneMesh {
    /// 形状の識別子（0 = なし）。レンダラーは同じ識別子の形状を GPU に載せたまま使い回す
    pub key: u64,
    /// None なら、レンダラーがすでに持っている同じ識別子の形状を使う
    pub geo: Option<Geometry>,
}

/// 形状を置く 1 つのインスタンス
pub struct SceneInstance {
    pub mesh: usize,
    /// ローカル → ワールドの行列（列ごと）
    pub matrix: M4,
    /// スロットごとのマテリアル番号（1 個以上）
    pub materials: Vec<u32>,
    /// Object Info の Random の元（Cycles の random_id）
    pub random: u32,
    /// パスインデックス（Object Index パス用）
    pub pass_index: u32,
    /// ライトリンクとライトグループ
    pub link: ObjLink,
    /// オブジェクトの色（Object Info の Color / Alpha）
    pub color: [f32; 4],
    /// Shadow Terminator の（Geometry Offset, Shading Offset）
    pub terminator: [f32; 2],
    /// 露光の間の動き（段階 122）: matrix の、時刻ごとの並び（motion::keys。空 = 動かない）
    pub motion: Vec<M4>,
}

pub struct Scene {
    pub meshes: Vec<SceneMesh>,
    pub instances: Vec<SceneInstance>,
    /// 展開した形状の元のオブジェクト（Geometry::tri_object の指す先。展開していなければ空）
    pub objects: Vec<ObjectInfo>,
    /// 物の名前（段階 71。--hits の表に使う）。objects と instances と同じ並び。空なら名前なし（アドオン）
    pub object_names: Vec<String>,
    pub instance_names: Vec<String>,
    /// テクスチャ（とワールドの環境マップ）は前回レンダラーに載せたものを使う（ビューポートの更新用）
    pub keep_textures: bool,
    pub materials: Vec<Material>,
    pub textures: Vec<Texture>,
    pub lights: Vec<Light>,
    pub camera: Camera,
    /// シーンにアクティブカメラがあるか
    pub has_camera: bool,
    pub world: World,
    pub settings: Settings,
    pub warnings: Vec<String>,
    pub object_count: usize,
}

impl Scene {
    /// 描く前の用意（レンズ・コースティクスの光子）。カメラ・解像度・設定が決まった後に呼ぶ
    pub fn prepare(&mut self) {
        self.prepare_motion();
        self.prepare_lens();
        self.prepare_caustics();
        self.prepare_spectral();
        self.prepare_flames();
    }

    /// 露光の間に動くもの（カメラ・物・変形する形状）があるか（段階 122）
    pub fn has_motion(&self) -> bool {
        !self.camera.motion.is_empty() || self.instances.iter().any(|i| self.moves(i))
    }

    /// 動く物か（置き方が動くか、形状が変形する）
    pub fn moves(&self, i: &SceneInstance) -> bool {
        !i.motion.is_empty() || self.meshes[i.mesh].geo.as_ref().is_some_and(|g| g.deform.is_some())
    }

    /// 場所で変わるボリュームの物は、上限の升目がワールドに置いてあるので、動かさずに描く（段階 122）
    fn prepare_motion(&mut self) {
        let vol: Vec<bool> = self.materials.iter().map(|m| m.volume.as_ref().is_some_and(|v| v.prog.is_some())).collect();
        if !vol.contains(&true) {
            return;
        }
        let mut hit = false;
        for i in 0..self.instances.len() {
            let ins = &self.instances[i];
            if self.moves(ins) && ins.materials.iter().any(|&k| vol.get(k as usize).copied().unwrap_or(false)) {
                let mesh = ins.mesh;
                self.instances[i].motion.clear();
                if let Some(g) = &mut self.meshes[mesh].geo {
                    g.deform = None;
                }
                hit = true;
            }
        }
        if hit {
            self.warnings.push("モーションブラー: 場所で変わるボリュームの物は、動かさずに描きます".into());
        }
    }

    /// 時刻（秒）を変える（CLI の --time）。雨の波紋・炎のゆらぎ・霧のむらだけが動く
    pub fn set_time(&mut self, time: f32) {
        self.settings.light_fx.time = time;
        if let Some(r) = &mut self.world.rain {
            r.time = time;
        }
        if let Some(k) = &mut self.world.kuuki {
            k.time = time;
        }
    }

    /// 炎のゆらぎ（段階 44）: 今の時刻の炎の高さ・光度・曲がりを決める
    pub fn prepare_flames(&mut self) {
        let fx = &self.settings.light_fx;
        let (time, shutter) = (fx.time as f64, 0.5 * fx.frame_len as f64);
        for l in &mut self.lights {
            if let LightKind::Flame(f) = &mut l.kind {
                f.pose = crate::honoo::pose(f, time, shutter);
            }
        }
    }

    /// スペクトルで描けるか確かめる（段階 32）。ボリューム・霧・コースティクスの光子とは一緒に使えないので、警告して RGB で描く
    pub fn prepare_spectral(&mut self) {
        self.check_spectral();
        let fx = &mut self.settings.light_fx;
        if fx.film.id > 0 && fx.night_eye > 0.0 {
            // 夜の目は人の目、フィルムはカメラの見え方なので、重ねない
            fx.night_eye = 0.0;
            self.warnings.push("フィルムで撮るときは、夜の目をかけません".into());
        }
        // RGB で描くときは素材の分光反射率（段階 35）と発光の黒体の温度（段階 36）を外す（絵もパイプラインも、設定がないときと同じにする）
        if !self.settings.light_fx.spectral {
            for m in &mut self.materials {
                m.spec_shape = 0;
                m.emission_temp = 0.0;
                for l in &mut m.leaves {
                    l.m.spec_shape = 0;
                }
            }
        }
    }

    pub(crate) fn check_spectral(&mut self) {
        let fx = &mut self.settings.light_fx;
        if !fx.spectral {
            return;
        }
        let volumes = self.world.volume.is_some() || self.materials.iter().any(|m| m.volume.is_some());
        let msg = if volumes {
            "ボリュームのあるシーンはスペクトルで描けないので、RGB で描きます"
        } else if fx.fog_density > 0.0 && fx.fog_radius > 0.0 {
            "霧のあるシーンはスペクトルで描けないので、RGB で描きます"
        } else if fx.caustic_photons > 0 {
            "コースティクスの光子とスペクトルは一緒に使えないので、RGB で描きます"
        } else {
            return;
        };
        fx.spectral = false;
        self.warnings.push(msg.to_string());
    }

    /// コースティクスの光子（段階 22）を使えるか確かめる。使えなければ警告して切る
    pub fn prepare_caustics(&mut self) {
        let fx = &mut self.settings.light_fx;
        if fx.caustic_photons == 0 {
            return;
        }
        let full = crate::scene::links::ObjLink::default();
        let links = self.lights.iter().any(|l| l.link.light_mask != u64::MAX || l.link.shadow_mask != u64::MAX)
            || self.objects.iter().map(|o| &o.link).chain(self.instances.iter().map(|i| &i.link)).any(|k| {
                k.receiver_set != full.receiver_set
                    || k.blocker_set != full.blocker_set
                    || k.light_mask != full.light_mask
                    || k.shadow_mask != full.shadow_mask
            });
        let volumes = self.world.volume.is_some() || self.materials.iter().any(|m| m.volume.is_some()) || (fx.fog_density > 0.0 && fx.fog_radius > 0.0);
        let tau = fx.caustic_roughness;
        let any_spec = self.materials.iter().any(|m| {
            let ok = |m: &Material| m.caustic_specular(tau) || m.caustic_film();
            ok(m) || m.leaves.iter().any(|l| ok(&l.m))
        });
        let msg = if volumes {
            "ボリューム・霧のあるシーンではコースティクスの光子を使えないので、使わずに描きます"
        } else if links {
            "ライトリンク・シャドウリンクのあるシーンではコースティクスの光子を使えないので、使わずに描きます"
        } else if !any_spec {
            "鏡・ガラス（粗さが小さく拡散のないマテリアル）も水たまりもないので、コースティクスの光子は使いません"
        } else {
            return;
        };
        fx.caustic_photons = 0;
        self.warnings.push(msg.to_string());
    }

    /// カメラのレンズ（段階 21）を用意する（Camera::prepare_lens）。カメラと解像度が決まった後に呼ぶ
    pub fn prepare_lens(&mut self) {
        for w in self.camera.prepare_lens(self.settings.width, self.settings.height, false) {
            if !self.warnings.contains(&w) {
                self.warnings.push(w);
            }
        }
    }
}

// ----------------------------------------------------------------------------
// 読み込み
// ----------------------------------------------------------------------------

const OB_EMPTY: i32 = 0;
const OB_MESH: i32 = 1;
const OB_LAMP: i32 = 10;
const OB_CAMERA: i32 = 11;
const OB_HIDE_RENDER: i32 = 1 << 2;
const OB_DUPLICOLLECTION: i32 = 1 << 8;
const COLLECTION_HIDE_RENDER: i32 = 1 << 3;

struct Loader<'a> {
    f: &'a BlendFile,
    materials: Vec<Material>,
    mat_index: HashMap<usize, u32>,
    textures: Vec<Texture>,
    tex_index: HashMap<(usize, bool, u32), i32>,
    warnings: Vec<String>,
    warned: HashSet<String>,
    /// モディファイアをかけた後のメッシュ（オブジェクト, 読む属性）
    evaluated: HashMap<(usize, Vec<String>), std::rc::Rc<mesh::PolyMesh>>,
    /// 今のフレーム（サブフレーム込み）と 1 秒あたりのフレーム数（Mesh Cache 用）
    frame: f32,
    fps: f32,
    /// 適応的な細分化の細かさを決めるカメラと設定（段階 26）
    dicing: Option<Dicing>,
    /// モーションブラー（段階 122）で描くときの、露光の中央と、今読んでいる時刻（フレーム）。None なら保存されている位置のまま
    shutter_mid: Option<f64>,
    at: Option<f64>,
    anims: HashMap<usize, std::rc::Rc<anim::ObjectAnim>>,
}

impl<'a> Loader<'a> {
    /// オブジェクトの F カーブ
    fn anim(&mut self, ob: &View<'a>) -> std::rc::Rc<anim::ObjectAnim> {
        if let Some(a) = self.anims.get(&ob.off) {
            return a.clone();
        }
        let (a, skip) = anim::ObjectAnim::read(ob);
        if let Some(what) = skip {
            self.warn(format!("モーションブラー: 「{}」の動きのうち、{what}は .blend からは読めません（F12 では効きます）", ob.id_name()));
        }
        let a = std::rc::Rc::new(a);
        self.anims.insert(ob.off, a.clone());
        a
    }

    /// 今の時刻のワールド行列。オブジェクトか親の Motion Blur が切ってあれば、露光の中央の行列
    fn world(&mut self, ob: &View<'a>) -> M4 {
        let at = if self.at.is_some() && !motion_on(ob) { self.shutter_mid } else { self.at };
        object_world(self, ob, at, 0)
    }
}

/// オブジェクトと親のすべてで、Cycles の Motion Blur が有効か
fn motion_on(ob: &View) -> bool {
    let mut o = Some(*ob);
    for _ in 0..32 {
        let Some(v) = o else { return true };
        if cycles_props(&v).get("use_motion_blur") == Some(&0.0) {
            return false;
        }
        o = v.deref("parent");
    }
    true
}

/// 適応的な細分化のモディファイアの設定（サブディビジョンモディファイアの値。列挙は DNA の数）
#[derive(Clone, Debug)]
pub struct AdaptiveSpec {
    /// Catmull-Clark（false ならシンプル）
    pub catmull: bool,
    /// UV Smooth（0 None 〜 5 All）
    pub uv_smooth: i32,
    /// Boundary Smooth（0 All, 1 Keep Corners）
    pub boundary_smooth: i32,
    pub use_creases: bool,
    /// 画素で測る（false なら物体の長さで測る）
    pub pixel: bool,
    /// Pixel Size または Object Edge Length
    pub size: f32,
}

/// アドオンから受け取る、細分化する前のメッシュ（ローカル座標。属性はコーナーごと）
pub struct AdaptiveMeshIn<'a> {
    pub positions: &'a [V3],
    /// 面の最初のコーナー（面の数 + 1 個）
    pub face_off: &'a [u32],
    pub corner_vert: &'a [u32],
    pub face_slot: &'a [u32],
    pub face_smooth: &'a [bool],
    pub uvs: Option<&'a [[f32; 2]]>,
    pub attrs: &'a [(String, bool, Vec<[f32; 4]>)],
    pub edges: &'a [[u32; 2]],
    /// 辺の折り目（edges と同じ並び。空なら無し）
    pub edge_crease: &'a [f32],
    /// 頂点の折り目（空なら無し）
    pub vert_crease: &'a [f32],
}

/// アドオンの適応的な細分化: 細分化する前のメッシュを、matrix（ローカル → ワールド）で置いたときの細かさで
/// 三角形に分け、ローカル座標の形状にする（tri_material はスロット番号）
pub fn adaptive_geometry(inp: &AdaptiveMeshIn, spec: &AdaptiveSpec, dicing: &Dicing, matrix: &M4) -> Geometry {
    let mut edge_crease = HashMap::new();
    for (e, &c) in inp.edges.iter().zip(inp.edge_crease) {
        if c > 0.0 {
            edge_crease.insert(mesh::ekey(e[0], e[1]), c);
        }
    }
    let pm = mesh::PolyMesh {
        pos: inp.positions.to_vec(),
        face_off: inp.face_off.to_vec(),
        corner_vert: inp.corner_vert.to_vec(),
        face_mat: inp.face_slot.to_vec(),
        face_smooth: inp.face_smooth.to_vec(),
        uv: inp.uvs.map(|u| u.to_vec()),
        attrs: inp.attrs.iter().map(|(name, float2, data)| mesh::PAttr { name: name.clone(), float2: *float2, domain: 3, data: data.clone() }).collect(),
        edge_crease,
        vert_crease: inp.vert_crease.to_vec(),
        ..Default::default()
    };
    let tess = subdiv::tessellate_adaptive(&pm, &subdiv::Adaptive::new(spec), dicing, matrix);
    let nslot = inp.face_slot.iter().copied().max().unwrap_or(0) + 1;
    let slots: Vec<u32> = (0..nslot).collect();
    let mut geo = Geometry::default();
    tess.emit(&mut geo, &identity(), &slots, 0);
    geo.tri_object.clear();
    geo.has_uv = inp.uvs.is_some();
    geo.texspace = tess.texspace;
    geo
}

/// 適応的な細分化のシーンの設定（Cycles の Dicing Rate・Max Subdivisions と、細かさを決めるカメラ）
#[derive(Clone)]
pub struct Dicing {
    pub camera: dice::DiceCamera,
    pub rate: f32,
    pub max_level: i32,
}

impl<'a> Loader<'a> {
    fn warn(&mut self, s: String) {
        if self.warned.insert(s.clone()) {
            self.warnings.push(s);
        }
    }
}

pub fn load(f: &BlendFile, scene_name: Option<&str>) -> Result<Scene> {
    let scenes = f.ids("SC");
    let sc = match scene_name {
        Some(n) => scenes.into_iter().find(|s| s.id_name() == n).with_context(|| format!("シーン「{n}」がありません"))?,
        None => scenes.into_iter().next().context("シーンがありません")?,
    };
    let mut ld = Loader {
        f,
        materials: vec![Material::default()],
        mat_index: HashMap::new(),
        textures: Vec::new(),
        tex_index: HashMap::new(),
        warnings: Vec::new(),
        warned: HashSet::new(),
        evaluated: HashMap::new(),
        frame: 1.0,
        fps: 24.0,
        dicing: None,
        shutter_mid: None,
        at: None,
        anims: HashMap::new(),
    };
    if f.version < 405 {
        ld.warn(format!(
            "Blender {}.{} のファイルです。4.5 以降を想定しているので、一部が読めない可能性があります",
            f.version / 100,
            f.version % 100
        ));
    }

    // --- 設定 ---
    let r = sc.sub("r").context("RenderData がありません")?;
    ld.frame = r.i32_or("cfra", 1) as f32 + r.f32_or("subframe", 0.0);
    ld.fps = r.i32_or("frs_sec", 24) as f32 / r.f32_or("frs_sec_base", 1.0).max(1e-6);
    // Blender と同じく整数で割る（BKE_render_resolution）。アドオンで描画結果の大きさを合わせるため
    let pct = r.i32_or("size", 100).max(1);
    let width = (r.i32_or("xsch", 1920) * pct / 100).max(1) as u32;
    let height = (r.i32_or("ysch", 1080) * pct / 100).max(1) as u32;
    let cy = cycles_props(&sc);
    let prop_i = |k: &str, d: i32| cy.get(k).map(|v| *v as i32).unwrap_or(d);
    let prop_f = |k: &str, d: f32| cy.get(k).map(|v| *v as f32).unwrap_or(d);
    let vs = sc.sub("view_settings");
    // アドオンの設定（IDProperty "blendrt"）のうち、CLI が読むのはコースティクスの光子（段階 22）・スペクトル（段階 32）・夜の目（段階 37）・向きの学習（段階 43）・拡散の後のバンプ（段階 70）・ボリュームのレイマーチング（段階 81）だけ
    let mut light_fx = LightFx { time: ld.frame / ld.fps, frame_len: 1.0 / ld.fps, guide: -GUIDE_DEFAULT, pl: true, ..Default::default() };
    if let Some(g) = idprop_group(&sc, "blendrt") {
        let mut on = false;
        let mut spectral = false;
        // 向きの学習: guide_mode 0 自動, 1 使う, 2 使わない（段階 52）。use_guide は段階 43〜51 の .blend の設定
        let (mut guide_on, mut guide, mut guide_mode) = (false, GUIDE_DEFAULT, 0.0);
        let mut eye_on = false;
        let mut bump_all = false;
        let mut vol_march = false;
        let mut eye = [1.0, NIGHT_BLUE_DEFAULT, 1.0];
        let (mut n, mut r, mut rough) = (CAUSTIC_PHOTONS_DEFAULT as f64, 1.0, CAUSTIC_ROUGHNESS_DEFAULT as f64);
        for p in idprop_children(&g) {
            let v = idprop_number(&p);
            match (p.string("name").as_deref(), v) {
                (Some("use_caustics"), Some(v)) => on = v != 0.0,
                (Some("caustic_photons"), Some(v)) => n = v,
                (Some("caustic_radius"), Some(v)) => r = v,
                (Some("caustic_roughness"), Some(v)) => rough = v,
                (Some("use_lamp_bokeh"), Some(v)) => light_fx.no_lamp_bokeh = v == 0.0,
                (Some("use_guide"), Some(v)) => guide_on = v != 0.0,
                (Some("guide"), Some(v)) => guide = v as f32,
                (Some("guide_mode"), Some(v)) => guide_mode = v,
                (Some("use_spectral"), Some(v)) => spectral = v != 0.0,
                (Some("use_night_eye"), Some(v)) => eye_on = v != 0.0,
                (Some("night_eye"), Some(v)) => eye[0] = v as f32,
                (Some("night_blue"), Some(v)) => eye[1] = v as f32,
                (Some("night_blur"), Some(v)) => eye[2] = v as f32,
                (Some("film"), Some(v)) => light_fx.film.id = if v >= 1.0 && v as usize <= crate::film::STOCKS.len() { v as u32 } else { 0 },
                (Some("film_ev"), Some(v)) => light_fx.film.ev = v as f32,
                (Some("film_inter"), Some(v)) => light_fx.film.inter = v as f32,
                (Some("film_kelvin"), Some(v)) => light_fx.film.kelvin = v as f32,
                (Some("film_push"), Some(v)) => light_fx.film.push = v as f32,
                (Some("film_grain"), Some(v)) => light_fx.film.grain = v as f32,
                (Some("film_lowcon"), Some(v)) => light_fx.film.lowcon = v as f32,
                (Some("use_polar"), Some(v)) => light_fx.polar = v != 0.0,
                (Some("use_pl"), Some(v)) => light_fx.pl = v != 0.0,
                (Some("pl_angle"), Some(v)) => light_fx.pl_angle = v as f32,
                (Some("bump_all"), Some(v)) => bump_all = v != 0.0,
                (Some("vol_march"), Some(v)) => vol_march = v != 0.0,
                _ => {}
            }
        }
        if eye_on {
            [light_fx.night_eye, light_fx.night_blue, light_fx.night_blur] = eye;
        }
        light_fx.spectral = spectral;
        light_fx.bump_all = bump_all;
        light_fx.vol_march = vol_march;
        light_fx.guide = match guide_mode as i32 {
            2 => 0.0,
            0 if !guide_on => -guide,
            _ => guide,
        };
        if on {
            light_fx.caustic_photons = n.max(1.0) as u32;
            light_fx.caustic_radius = r as f32;
            light_fx.caustic_roughness = rough as f32;
        }
    }
    let mut settings = Settings {
        double: false,
        light_fx,
        width,
        height,
        samples: prop_i("samples", 4096).max(1) as u32,
        max_bounces: prop_i("max_bounces", 12) as u32,
        diffuse_bounces: prop_i("diffuse_bounces", 4) as u32,
        glossy_bounces: prop_i("glossy_bounces", 4) as u32,
        transmission_bounces: prop_i("transmission_bounces", 12) as u32,
        transparent_bounces: prop_i("transparent_max_bounces", 8) as u32,
        min_light_bounces: prop_i("min_light_bounces", 0).max(0) as u32,
        min_transparent_bounces: prop_i("min_transparent_bounces", 0).max(0) as u32,
        volume_bounces: prop_i("volume_bounces", 0).max(0) as u32,
        volume_step_rate: prop_f("volume_step_rate", 1.0).max(0.01),
        use_light_tree: prop_i("use_light_tree", 1) != 0,
        clamp_direct: prop_f("sample_clamp_direct", 0.0),
        clamp_indirect: prop_f("sample_clamp_indirect", 10.0),
        filter_width: prop_f("filter_width", 1.5),
        filter_glossy: prop_f("blur_glossy", 1.0),
        view_transform: vs.and_then(|v| v.string("view_transform")).unwrap_or_else(|| "AgX".into()),
        look: vs.and_then(|v| v.string("look")).unwrap_or_default(),
        exposure: vs.map(|v| v.f32_or("exposure", 0.0)).unwrap_or(0.0),
        gamma: vs.map(|v| v.f32_or("gamma", 1.0)).unwrap_or(1.0),
        // flag の bit 2 = COLORMANAGE_VIEW_USE_WHITE_BALANCE
        white_balance: vs.filter(|v| v.i32_or("flag", 0) & 4 != 0).map(|v| [v.f32_or("temperature", 6500.0), v.f32_or("tint", 10.0)]),
        lightgroups: 0,
        world_lightgroup: 0,
        shutter: Vec::new(),
    };

    // --- モーションブラー（段階 122） ---
    // 露光の中央の行列で場面を作る（Cycles と同じ）。明かりとピントの合う距離も、中央のもの
    let shutter = motion_shutter(&sc, &r);
    if let Some((len, shift)) = shutter {
        let mid = ld.frame as f64 + shift * len;
        ld.shutter_mid = Some(mid);
        ld.at = Some(mid);
        settings.shutter = r.sub("mblur_shutter_curve").map(|c| motion_curve(&c)).unwrap_or_default();
    }

    // --- オブジェクトを集める ---
    let instances = collect_objects(&mut ld, &sc);
    let cam_ob = sc.deref("camera");
    let motion = match shutter {
        Some((len, _)) => collect_motion(&mut ld, &sc, &instances, cam_ob.as_ref(), len),
        None => ObjectMotion { of: vec![Vec::new(); instances.len()], camera: Vec::new() },
    };

    // --- カメラ ---
    // カメラが無くても読む（ビューポート描画では視点を外から渡すため）。CLI 側で確かめる
    let (mut camera, has_camera) = match cam_ob {
        Some(cam_ob) => (read_camera(&mut ld, &cam_ob)?, true),
        None => (Camera::default_view(), false),
    };
    camera.motion = motion.camera;
    ld.dicing = Some(Dicing {
        camera: dice::DiceCamera::new(&camera, width, height, prop_f("offscreen_dicing_scale", 4.0)),
        rate: prop_f("dicing_rate", 1.0),
        max_level: prop_i("max_subdivisions", 12),
    });

    // --- メッシュ・ライト ---
    // 段階 59: 同じ形状を使い回すオブジェクト（リンク複製・コレクションインスタンス）は、使い回しで三角形が大きく増える
    // ときだけ、形状をローカル座標で 1 回だけ持ち、GPU のインスタンスで置く。それ以外はワールド座標の 1 つの形状に展開する
    // 動く物は、使い回さなくてもインスタンスで置く
    let share = plan_sharing(&mut ld, &instances, &motion.of);
    let mut shared: Vec<Option<Geometry>> = (0..share.count).map(|_| None).collect();
    let mut placed: Vec<SceneInstance> = Vec::new();
    let mut placed_names: Vec<String> = Vec::new();
    let mut geo = Geometry::default();
    let mut objects = Vec::new();
    let mut lights = Vec::new();
    let mut object_count = 0;
    let mut obj_names: Vec<String> = Vec::new();
    for (i, (ob, m)) in instances.iter().enumerate() {
        let ty = ob.i32_or("type", -1);
        match ty {
            OB_MESH => {
                object_count += 1;
                let p = object_props(ob);
                if let Some(g) = share.of[i] {
                    if let Some(slots) = add_shared_instance(&mut ld, ob, &mut shared[g]) {
                        let (random, pass_index, color, terminator) = p;
                        placed.push(SceneInstance { mesh: 1 + g, matrix: *m, materials: slots, random, pass_index, link: ObjLink::default(), color, terminator, motion: motion.of[i].clone() });
                        placed_names.push(ob.id_name());
                    }
                    continue;
                }
                if !motion.of[i].is_empty() {
                    ld.warn(format!("モーションブラー: 「{}」は、ディスプレイスメント・適応的な細分化・ブーリアンのどれかで形を作るので、動かさずに描きます（F12 では動きます）", ob.id_name()));
                }
                let oi = objects.len() as u32;
                if let Some((tex_loc, tex_size, has_uv)) = add_mesh_object(&mut ld, ob, m, &mut geo, oi) {
                    let (random, pass_index, color, terminator) = p;
                    objects.push(ObjectInfo { matrix: *m, tex_loc, tex_size, random, pass_index, has_uv, link: ObjLink::default(), color, terminator });
                    obj_names.push(ob.id_name());
                }
            }
            OB_LAMP => {
                if let Some(l) = read_light(&mut ld, ob, m) {
                    lights.push(l);
                }
            }
            OB_CAMERA | OB_EMPTY => {}
            2 | 3 | 4 => ld.warn(format!("オブジェクト「{}」: カーブ/サーフェス/テキストは未対応です（メッシュに変換してください）", ob.id_name())),
            _ => ld.warn(format!("オブジェクト「{}」: 種類 {} は未対応です", ob.id_name(), ty)),
        }
    }

    // --- ライトリンク・シャドウリンク（Object.light_linking のコレクション） ---
    let mut defs: Vec<LinkDef> = Vec::new();
    let mut seen_em = HashSet::new();
    for (ob, _) in &instances {
        let ty = ob.i32_or("type", -1);
        if (ty != OB_MESH && ty != OB_LAMP) || !seen_em.insert(ob.off) {
            continue;
        }
        let Some(ll) = ob.deref("light_linking") else { continue };
        let receivers = ll.deref("receiver_collection").map(|c| link_members(&c));
        let blockers = ll.deref("blocker_collection").map(|c| link_members(&c));
        if receivers.is_some() || blockers.is_some() {
            defs.push(LinkDef { emitter: ob.id_name(), receivers, blockers });
        }
    }
    if !defs.is_empty() {
        let names: Vec<&str> = obj_names.iter().chain(&placed_names).map(|s| s.as_str()).collect();
        let t = resolve_links(&defs, &names, &mut ld.warnings);
        for (o, n) in objects.iter_mut().zip(&obj_names) {
            if let Some(l) = t.get(n) {
                o.link = *l;
            }
        }
        for (o, n) in placed.iter_mut().zip(&placed_names) {
            if let Some(l) = t.get(n) {
                o.link = *l;
            }
        }
        for l in &mut lights {
            if let Some(k) = t.get(&l.name) {
                l.link.light_mask = k.light_mask;
                l.link.shadow_mask = k.shadow_mask;
            }
        }
    }

    // --- ワールド ---
    let world = match sc.deref("world") {
        Some(w) => read_world(&mut ld, &w),
        None => World { color: [0.0; 3], strength: 1.0, env_tex: -1, rotation_z: 0.0, volume: None, ao_distance: NO_WORLD_AO_DISTANCE, sky: None, sky_tex: -1, sky_sun: [0.0; 4], sampling: 1, map_resolution: 1024, rain: None, kouchu: None, kuuki: None, when: None, day: None },
    };

    let shared: Vec<Geometry> = shared.into_iter().map(Option::unwrap_or_default).collect();
    if geo.tri_count() == 0 && placed.iter().all(|p| shared[p.mesh - 1].tri_count() == 0) {
        bail!("レンダリングできる三角形がありません");
    }

    // CLI はワールド座標に展開した形状を単位行列で置き（スロット番号 = マテリアル番号）、その後に使い回す形状の
    // インスタンスを置く。識別子は 0（レンダラーが裏で合わせ直さないように）
    let nmat = ld.materials.len().max(1) as u32;
    let mut meshes = vec![SceneMesh { key: 0, geo: Some(geo) }];
    meshes.extend(shared.into_iter().map(|g| SceneMesh { key: 0, geo: Some(g) }));
    let mut scene_instances = vec![SceneInstance { mesh: 0, matrix: identity(), materials: (0..nmat).collect(), random: 0, pass_index: 0, link: ObjLink::default(), color: [1.0; 4], terminator: TERMINATOR_DEFAULT, motion: Vec::new() }];
    scene_instances.extend(placed);
    let instance_names: Vec<String> = std::iter::once("（展開した形状）".to_string()).chain(placed_names).collect();
    Ok(Scene {
        meshes,
        instances: scene_instances,
        objects,
        object_names: obj_names,
        instance_names,
        keep_textures: false,
        materials: ld.materials,
        textures: ld.textures,
        lights,
        camera,
        has_camera,
        world,
        settings,
        warnings: ld.warnings,
        object_count,
    })
}

/// .blend から読んだマテリアルとワールド（アドオン用。形状は別に Blender から受け取る）
pub struct MaterialLib {
    /// 0 番は既定のマテリアル
    pub materials: Vec<Material>,
    pub textures: Vec<Texture>,
    /// マテリアル名 → materials の番号
    pub by_name: HashMap<String, u32>,
    pub world: World,
    pub warnings: Vec<String>,
}

/// .blend の全マテリアルと、名前で指定したワールドを読む
pub fn load_material_lib(f: &BlendFile, world_name: Option<&str>) -> MaterialLib {
    let mut ld = Loader {
        f,
        materials: vec![Material::default()],
        mat_index: HashMap::new(),
        textures: Vec::new(),
        tex_index: HashMap::new(),
        warnings: Vec::new(),
        warned: HashSet::new(),
        evaluated: HashMap::new(),
        frame: 1.0,
        fps: 24.0,
        dicing: None,
        shutter_mid: None,
        at: None,
        anims: HashMap::new(),
    };
    let mut by_name = HashMap::new();
    for ma in f.ids("MA") {
        let i = material_index(&mut ld, &ma);
        by_name.insert(ma.id_name(), i);
    }
    let world = world_name
        .and_then(|n| f.ids("WO").into_iter().find(|w| w.id_name() == n))
        .map(|w| read_world(&mut ld, &w))
        .unwrap_or(World { color: [0.0; 3], strength: 1.0, env_tex: -1, rotation_z: 0.0, volume: None, ao_distance: NO_WORLD_AO_DISTANCE, sky: None, sky_tex: -1, sky_sun: [0.0; 4], sampling: 1, map_resolution: 1024, rain: None, kouchu: None, kuuki: None, when: None, day: None });
    MaterialLib { materials: ld.materials, textures: ld.textures, by_name, world, warnings: ld.warnings }
}

/// Scene・Material などの Cycles 設定（IDProperty "cycles"）を数値として読む（既定値のままのものは入っていない）
fn cycles_props(sc: &View) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    let Some(id) = sc.sub("id") else { return out };
    for key in ["system_properties", "properties"] {
        let Some(root) = id.deref_as(key, "IDProperty") else { continue };
        for g in idprop_children(&root) {
            if g.string("name").as_deref() == Some("cycles") {
                for p in idprop_children(&g) {
                    if let (Some(n), Some(v)) = (p.string("name"), idprop_number(&p)) {
                        out.entry(n).or_insert(v);
                    }
                }
            }
        }
    }
    out
}

/// ID のアドオンの設定のグループ（IDProperty。system_properties を先に見る）
fn idprop_group<'a>(sc: &View<'a>, name: &str) -> Option<View<'a>> {
    let id = sc.sub("id")?;
    for key in ["system_properties", "properties"] {
        let Some(root) = id.deref_as(key, "IDProperty") else { continue };
        for g in idprop_children(&root) {
            if g.string("name").as_deref() == Some(name) {
                return Some(g);
            }
        }
    }
    None
}

fn idprop_children<'a>(p: &View<'a>) -> Vec<View<'a>> {
    if p.i32_or("type", -1) != 6 {
        return vec![];
    }
    p.sub("data").map(|d| d.listbase("group")).unwrap_or_default()
}

/// 色の設定（実数 3 つの配列）
fn idprop_rgb(p: &View) -> Option<[f32; 3]> {
    if p.i32_or("type", -1) != 5 || p.i32_or("len", 0) < 3 {
        return None;
    }
    let d = p.sub("data")?;
    let b = d.deref_bytes("pointer")?;
    match p.i32_or("subtype", -1) {
        2 if b.len() >= 12 => Some(std::array::from_fn(|i| f32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap()))),
        8 if b.len() >= 24 => Some(std::array::from_fn(|i| f64::from_le_bytes(b[8 * i..8 * i + 8].try_into().unwrap()) as f32)),
        _ => None,
    }
}

/// 実数の配列の設定（長さは問わない）
fn idprop_floats(p: &View) -> Vec<f32> {
    if p.i32_or("type", -1) != 5 {
        return vec![];
    }
    let n = p.i32_or("len", 0).max(0) as usize;
    let Some(b) = p.sub("data").and_then(|d| d.deref_bytes("pointer")) else { return vec![] };
    match p.i32_or("subtype", -1) {
        // 整数の配列（花火の色の並び。段階 68）
        1 => b.chunks_exact(4).take(n).map(|c| i32::from_le_bytes(c.try_into().unwrap()) as f32).collect(),
        2 => b.chunks_exact(4).take(n).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect(),
        8 => b.chunks_exact(8).take(n).map(|c| f64::from_le_bytes(c.try_into().unwrap()) as f32).collect(),
        _ => vec![],
    }
}

fn idprop_number(p: &View) -> Option<f64> {
    let d = p.sub("data")?;
    let val = d.i32("val")?;
    let val2 = d.i32("val2").unwrap_or(0);
    match p.i32_or("type", -1) {
        1 | 10 => Some(val as f64),
        2 => Some(f32::from_bits(val as u32) as f64),
        8 => {
            let bits = (val as u32 as u64) | ((val2 as u32 as u64) << 32);
            Some(f64::from_bits(bits))
        }
        _ => None,
    }
}

/// 描くオブジェクトを、今の時刻（Loader::at）の行列と一緒に集める
fn collect_objects<'a>(ld: &mut Loader<'a>, sc: &View<'a>) -> Vec<(View<'a>, M4)> {
    let mut out = Vec::new();
    if let Some(master) = sc.deref("master_collection") {
        collect_collection(ld, master, &identity(), &mut out, &mut HashSet::new(), 0, true);
    } else {
        // 古い形式: すべてのオブジェクト
        for ob in ld.f.ids("OB") {
            let m = ld.world(&ob);
            out.push((ob, m));
        }
    }
    out
}

/// モーションブラーの設定（Render の Motion Blur）: 露光の長さと、露光の中央が今のフレームからずれる割合。
/// レンダー設定とビューレイヤーの両方で有効なとき
fn motion_shutter(sc: &View, r: &View) -> Option<(f64, f64)> {
    const R_MBLUR: i32 = 1 << 14;
    const SCE_LAY_MOTION_BLUR: i32 = 1 << 9;
    let layer = sc.listbase("view_layers").first().is_none_or(|v| v.i32_or("layflag", -1) & SCE_LAY_MOTION_BLUR != 0);
    let len = r.f32_or("blurfac", 0.5) as f64;
    if r.i32_or("mode", 0) & R_MBLUR == 0 || !layer || len <= 0.0 {
        return None;
    }
    // 0 = 中央、1 = 始まり、2 = 終わり
    let shift = match r.i32_or("motion_blur_position", 0) {
        1 => 0.5,
        2 => -0.5,
        _ => 0.0,
    };
    Some((len, shift))
}

/// シャッターの開き方の曲線（アドオンの motion.py と同じ 65 か所で読む）
fn motion_curve(c: &View) -> Vec<f32> {
    const N: usize = 65;
    let m = curves::Mapping::read(c);
    let v: Vec<f32> = (0..N).map(|i| m.eval(0, i as f32 / (N - 1) as f32)).collect();
    crate::motion::shutter_table(&v)
}

/// 露光の間の行列の並び（motion::keys。動かない物は空）
struct ObjectMotion {
    of: Vec<Vec<M4>>,
    camera: Vec<M4>,
}

/// 露光の間の動きを集める。時刻の数はオブジェクトごと（Cycles の Steps。1 なら 3 か所）
fn collect_motion<'a>(ld: &mut Loader<'a>, sc: &View<'a>, instances: &[(View<'a>, M4)], cam: Option<&View<'a>>, len: f64) -> ObjectMotion {
    let steps = |ob: &View| cycles_props(ob).get("motion_steps").map_or(1, |v| (*v as i32).clamp(1, 7)) as u32;
    let mid = ld.shutter_mid.unwrap_or(0.0);
    let lv: Vec<u32> = instances.iter().map(|(ob, _)| steps(ob)).collect();
    let cam_lv = cam.map_or(1, |c| steps(c));
    let max = lv.iter().copied().max().unwrap_or(1).max(cam_lv);
    let mut mats: Vec<Vec<M4>> = vec![Vec::new(); instances.len()];
    let mut cams = Vec::new();
    for k in 0..=1u32 << max {
        // 時刻 k / 2^max を使うか（2^v に分ける物は、2^(max − v) おき）
        let used = |v: u32| k % (1 << (max - v)) == 0;
        if !used(cam_lv) && !lv.iter().any(|&v| used(v)) {
            continue;
        }
        ld.at = Some(mid + (k as f64 / (1u32 << max) as f64 - 0.5) * len);
        if used(cam_lv) {
            if let Some(c) = cam {
                // 視線の向きは正規化して使うので、拡大縮小は落とす
                let mut m = ld.world(c);
                for a in m.iter_mut().take(3) {
                    let n = normalize([a[0], a[1], a[2]]);
                    *a = [n[0], n[1], n[2], 0.0];
                }
                cams.push(m);
            }
        }
        for (i, (_, m)) in collect_objects(ld, sc).iter().enumerate() {
            if used(lv[i]) {
                mats[i].push(*m);
            }
        }
    }
    ld.at = ld.shutter_mid;
    ObjectMotion { of: mats.iter().map(|m| crate::motion::keys(m)).collect(), camera: crate::motion::keys(&cams) }
}

fn collect_collection<'a>(
    ld: &mut Loader<'a>,
    coll: View<'a>,
    xf: &M4,
    out: &mut Vec<(View<'a>, M4)>,
    seen: &mut HashSet<usize>,
    depth: u32,
    top: bool,
) {
    if depth > 16 {
        return;
    }
    if coll.i32_or("flag", 0) & COLLECTION_HIDE_RENDER != 0 {
        return;
    }
    for co in coll.listbase("gobject") {
        let Some(ob) = co.deref("ob") else { continue };
        if top && !seen.insert(ob.off) {
            continue;
        }
        if ob.i32_or("restrictflag", 0) & OB_HIDE_RENDER != 0 {
            continue;
        }
        let m = mat_mul(xf, &ld.world(&ob));
        // コレクションインスタンス
        if ob.i32_or("transflag", 0) & OB_DUPLICOLLECTION != 0 {
            if let Some(ic) = ob.deref("instance_collection").or_else(|| ob.deref("dup_group")) {
                let ofs = ic.f32s::<3>("instance_offset").or_else(|| ic.f32s::<3>("dupli_ofs")).unwrap_or([0.0; 3]);
                let im = mat_mul(&m, &translation(mul(ofs, -1.0)));
                collect_collection(ld, ic, &im, out, seen, depth + 1, false);
            }
        }
        out.push((ob, m));
    }
    for ch in coll.listbase("children") {
        if let Some(c) = ch.deref("collection") {
            collect_collection(ld, c, xf, out, seen, depth + 1, top);
        }
    }
}

/// ライトリンクのコレクションの中身を（オブジェクト名, 含める）に並べる。
/// 子コレクションの中は、その子コレクションの状態（含める / 除く）がすべてに効く（Blender と同じ）
fn link_members(c: &View) -> Vec<(String, bool)> {
    fn state(v: &View) -> bool {
        v.sub("light_linking").map(|l| l.i32_or("link_state", 0) == 0).unwrap_or(true)
    }
    fn all(c: &View, inc: bool, out: &mut Vec<(String, bool)>, depth: u32) {
        if depth > 16 {
            return;
        }
        for co in c.listbase("gobject") {
            if let Some(ob) = co.deref("ob") {
                out.push((ob.id_name(), inc));
            }
        }
        for ch in c.listbase("children") {
            if let Some(cc) = ch.deref("collection") {
                all(&cc, inc, out, depth + 1);
            }
        }
    }
    let mut out = Vec::new();
    for co in c.listbase("gobject") {
        if let Some(ob) = co.deref("ob") {
            out.push((ob.id_name(), state(&co)));
        }
    }
    for ch in c.listbase("children") {
        if let Some(cc) = ch.deref("collection") {
            all(&cc, state(&ch), &mut out, 1);
        }
    }
    out
}

/// オブジェクトのワールド行列（親をたどる）。at があれば、その時刻の F カーブの値を使う（段階 122）
fn object_world<'a>(ld: &mut Loader<'a>, ob: &View<'a>, at: Option<f64>, depth: u32) -> M4 {
    let an = at.map(|t| (ld.anim(ob), t)).filter(|(a, _)| !a.is_empty());
    let get = |name: &str, d: [f32; 3]| -> V3 {
        let mut v = ob.f32s::<3>(name).unwrap_or(d);
        if let Some((a, t)) = &an {
            a.apply(name, *t, &mut v);
        }
        v
    };
    let quat = |name: &str| -> [f32; 4] {
        let mut v = ob.f32s::<4>(name).unwrap_or([1.0, 0.0, 0.0, 0.0]);
        if let Some((a, t)) = &an {
            a.apply(name, *t, &mut v);
        }
        v
    };
    let loc = add(get("loc", [0.0; 3]), get("dloc", [0.0; 3]));
    let (size, dsc) = (get("size", [1.0; 3]), get("dscale", [1.0; 3]));
    let s = [size[0] * dsc[0], size[1] * dsc[1], size[2] * dsc[2]];
    let mode = ob.i32_or("rotmode", 1);
    let ax = ob.f32s::<3>("rotAxis").unwrap_or([0.0, 1.0, 0.0]);
    let mut aa = [ob.f32_or("rotAngle", 0.0), ax[0], ax[1], ax[2]];
    if let Some((a, t)) = &an {
        a.apply("axis_angle", *t, &mut aa);
    }
    let r = rotation(mode, get("rot", [0.0; 3]), quat("quat"), [aa[1], aa[2], aa[3]], aa[0]);
    let dr = rotation(
        mode,
        get("drot", [0.0; 3]),
        quat("dquat"),
        ob.f32s::<3>("drotAxis").unwrap_or([0.0, 1.0, 0.0]),
        ob.f32_or("drotAngle", 0.0),
    );
    let local = mat_mul(&translation(loc), &mat_mul(&mat_mul(&dr, &r), &scale(s)));
    if depth < 32 {
        if let Some(parent) = ob.deref("parent") {
            let pinv = read_m4(ob, "parentinv").unwrap_or(identity());
            let pw = object_world(ld, &parent, at, depth + 1);
            return mat_mul(&pw, &mat_mul(&pinv, &local));
        }
    }
    local
}

fn read_m4(v: &View, name: &str) -> Option<M4> {
    let a = v.f32s::<16>(name)?;
    let mut m = [[0.0; 4]; 4];
    for c in 0..4 {
        for r in 0..4 {
            m[c][r] = a[c * 4 + r];
        }
    }
    Some(m)
}

fn read_camera<'a>(ld: &mut Loader<'a>, ob: &View<'a>) -> Result<Camera> {
    let ca = ob.deref("data").context("カメラデータがありません")?;
    let world = ld.world(ob);
    let ty = ca.i32_or("type", 0);
    if ty == 2 {
        ld.warn("パノラマカメラは未対応のため透視投影で描画します".into());
    }
    let lens = ca.f32_or("lens", 50.0);
    let mut aperture_radius = 0.0;
    let mut fstop = 0.0;
    let mut focus_distance = 10.0;
    let (mut blades, mut blade_rotation, mut aperture_ratio) = (0, 0.0, 1.0);
    if let Some(dof) = ca.sub("dof") {
        blades = dof.i32_or("aperture_blades", 0).max(0) as u32;
        blade_rotation = dof.f32_or("aperture_rotation", 0.0);
        aperture_ratio = dof.f32_or("aperture_ratio", 1.0).max(1e-3);
        fstop = dof.f32_or("aperture_fstop", 2.8).max(1e-3);
        if dof.i32_or("flag", 0) & 1 != 0 {
            // Blender: 絞り半径 = 焦点距離 / (2 * F値)（mm → m）
            aperture_radius = lens * 1e-3 / (2.0 * fstop);
            focus_distance = dof.f32_or("focus_distance", 10.0);
            if let Some(fo) = dof.deref("focus_object") {
                let fw = ld.world(&fo);
                let cpos = [world[3][0], world[3][1], world[3][2]];
                let fpos = [fw[3][0], fw[3][1], fw[3][2]];
                let fwd = normalize(mul([world[2][0], world[2][1], world[2][2]], -1.0));
                focus_distance = dot(sub(fpos, cpos), fwd).max(1e-3);
            }
        }
    }
    let (focus_tilt, focus_pull, focus_hold) = read_focus_fx(&ca);
    Ok(Camera {
        ortho: ty == 1,
        world,
        lens_mm: lens,
        sensor_x: ca.f32_or("sensor_x", 36.0),
        sensor_y: ca.f32_or("sensor_y", 24.0),
        sensor_fit: ca.i32_or("sensor_fit", 0),
        shift: [ca.f32_or("shiftx", 0.0), ca.f32_or("shifty", 0.0)],
        ortho_scale: ca.f32_or("ortho_scale", 6.0),
        clip_start: ca.f32_or("clipsta", 0.1),
        aperture_radius,
        fstop,
        focal_mm: lens,
        focus_distance,
        focus_tilt,
        focus_pull,
        focus_hold,
        blades,
        blade_rotation,
        aperture_ratio,
        lens: if ty == 0 { read_lens(ld, &ca, lens) } else { None },
        frame: [1.0, 0.0, 0.0],
        motion: Vec::new(),
        lens_gpu: None,
    })
}

/// カメラデータのアドオンの設定から、アオリ（傾きの tan）と露光中のピント送り（先の距離・止める割合）を読む（段階 109）
fn read_focus_fx(ca: &View) -> ([f32; 2], f32, f32) {
    let (mut on, mut ang, mut pull_on, mut to, mut hold) = (false, [0.0f64; 2], false, 3.0, 0.5);
    if let Some(g) = idprop_group(ca, "blendrt") {
        for p in idprop_children(&g) {
            let v = idprop_number(&p);
            match p.string("name").as_deref() {
                Some("use_focus_tilt") => on = v.unwrap_or(0.0) != 0.0,
                Some("focus_tilt_y") => ang[1] = v.unwrap_or(0.0),
                Some("focus_tilt_x") => ang[0] = v.unwrap_or(0.0),
                Some("use_focus_pull") => pull_on = v.unwrap_or(0.0) != 0.0,
                Some("focus_pull_distance") => to = v.unwrap_or(to),
                Some("focus_pull_hold") => hold = v.unwrap_or(hold),
                _ => {}
            }
        }
    }
    let tilt = if on { ang.map(tilt_tan) } else { [0.0; 2] };
    (tilt, if pull_on { to.max(1e-3) as f32 } else { 0.0 }, hold as f32)
}

/// ピントの合う面の傾き（ラジアン）→ tan（光軸と平行になる 90° の手前で止める）
pub fn tilt_tan(a: f64) -> f32 {
    a.clamp(-1.5533, 1.5533).tan() as f32
}

/// カメラデータのアドオンの設定（IDProperty "blendrt"）からレンズを読む（段階 21）
fn read_lens(ld: &mut Loader, ca: &View, focal_mm: f32) -> Option<crate::lens::LensSpec> {
    let g = idprop_group(ca, "blendrt")?;
    let mut kind = 0;
    let mut file = String::new();
    let mut dispersion = true;
    // ゴースト（段階 23）: use_ghosts が入っていなければ描かない
    let mut ghost = crate::lens::Ghost::default();
    let mut ghost_on = false;
    let mut onion = 1.0;
    let mut ghost_rays = crate::lens::GHOST_RAYS_DEFAULT;
    for p in idprop_children(&g) {
        match p.string("name").as_deref() {
            Some("lens_type") => kind = idprop_number(&p).unwrap_or(0.0) as u32,
            Some("lens_onion") => onion = idprop_number(&p).unwrap_or(1.0) as f32,
            Some("lens_dispersion") => dispersion = idprop_number(&p).unwrap_or(1.0) != 0.0,
            Some("lens_ghosts") => ghost_on = idprop_number(&p).unwrap_or(0.0) != 0.0,
            Some("lens_ghost_rays") => ghost_rays = idprop_number(&p).unwrap_or(ghost_rays as f64).max(0.0) as u32,
            Some("lens_coating") => ghost.coating = idprop_number(&p).unwrap_or(1.0) as u32,
            Some("lens_ghost_gain") => ghost.gain = idprop_number(&p).unwrap_or(1.0) as f32,
            Some("lens_sensor_reflect") => ghost.sensor = idprop_number(&p).unwrap_or(0.0) as f32,
            Some("lens_file") if p.i32_or("type", -1) == 0 => {
                file = p.sub("data").and_then(|d| d.deref_cstr("pointer")).unwrap_or_default();
            }
            _ => {}
        }
    }
    let design = match kind {
        0 => return None,
        5 => {
            if file.is_empty() {
                ld.warn("レンズのファイルが指定されていないので、薄いレンズで描きます".into());
                return None;
            }
            let path = ld.f.resolve_path(&file);
            let read = ld.f.read_file(&file).and_then(|b| String::from_utf8(b).map_err(|_| std::io::ErrorKind::InvalidData.into()));
            let text = match read {
                Ok(t) => t,
                Err(e) => {
                    ld.warn(format!("レンズのファイル {} を読めないので、薄いレンズで描きます（{e}）", path.display()));
                    return None;
                }
            };
            match crate::lens::parse(&text) {
                Ok(mut d) => {
                    d.name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    d
                }
                Err(e) => {
                    ld.warn(format!("レンズのファイル {} を読めないので、薄いレンズで描きます（{e:#}）", path.display()));
                    return None;
                }
            }
        }
        k => crate::lens::preset(k)?,
    };
    ghost.rays = if ghost_on { ghost_rays } else { 0 };
    Some(crate::lens::LensSpec { design, dispersion, focal_mm, ghost, onion })
}

fn read_light(ld: &mut Loader, ob: &View, m: &M4) -> Option<Light> {
    let la = ob.deref("data")?;
    // Blender 5.x は energy_new が UI の値。古いファイルは energy。
    let energy = if la.has("energy_new") { la.f32_or("energy_new", 10.0) } else { la.f32_or("energy", 10.0) };
    let exposure = la.f32_or("exposure", 0.0);
    let col = [la.f32_or("r", 1.0), la.f32_or("g", 1.0), la.f32_or("b", 1.0)];
    let strength = mul(col, energy * 2f32.powf(exposure));
    let kind = match la.i32_or("type", 0) {
        0 => LightKind::Point,
        1 => LightKind::Sun,
        2 => LightKind::Spot,
        4 => LightKind::Area,
        t => {
            ld.warn(format!("ライト「{}」: 種類 {} は未対応です", ob.id_name(), t));
            return None;
        }
    };
    let shape = la.i32_or("area_shape", 0);
    let sx = la.f32_or("area_size", 1.0);
    let sy = if shape == 1 || shape == 3 { la.f32_or("area_sizey", 1.0) } else { sx };
    Some(make_light(
        ob.id_name(),
        kind,
        m,
        LightShape {
            strength,
            radius: la.f32_or("radius", 0.0),
            spot_size: la.f32_or("spotsize", 0.785),
            spot_blend: la.f32_or("spotblend", 0.15),
            sun_angle: la.f32_or("sun_angle", 0.00918),
            size_x: sx,
            size_y: sy,
            ellipse: shape == 2 || shape == 3,
            // Light::mode の LA_USE_SOFT_FALLOFF（1 << 21）
            soft_falloff: la.i32_or("mode", 1 << 21) & (1 << 21) != 0,
            // LA_USE_TEMPERATURE（1 << 24）
            temperature: if la.i32_or("mode", 0) & (1 << 24) != 0 { la.f32_or("temperature", 6500.0) } else { 0.0 },
            akari: read_akari(&la),
            flame: if kind == LightKind::Point { read_flame(&la) } else { None },
            hanabi: if kind == LightKind::Point { read_hanabi_shell(&la) } else { None },
        },
    ))
}

/// 炎の設定（段階 36）を読む。名前はアドオンの BlendrtLightSettings と同じ
/// 灯のスペクトル（段階 73）: アドオンの設定 akari（0 = なし、1〜7）。ライトとマテリアルで同じ名前
fn read_akari(v: &View) -> u32 {
    let Some(g) = idprop_group(v, "blendrt") else { return 0 };
    let a = idprop_children(&g).iter().find(|p| p.string("name").as_deref() == Some("akari")).and_then(idprop_number).unwrap_or(0.0);
    if (1.0..=crate::akari::NAME.len() as f64).contains(&a) { a as u32 } else { 0 }
}

fn read_flame(la: &View) -> Option<Flame> {
    let g = idprop_group(la, "blendrt")?;
    let mut f = Flame::default();
    let (mut on, mut flicker_on) = (false, false);
    let (mut flicker, mut draught) = FLICKER_DEFAULT;
    for p in idprop_children(&g) {
        if p.string("name").as_deref() == Some("maki_logs") {
            let v = idprop_floats(&p);
            for (i, c) in v.chunks_exact(7).take(crate::maki::MAX_LOGS).enumerate() {
                f.logs[i] = std::array::from_fn(|k| c[k]);
                f.n_logs = i as u32 + 1;
            }
            continue;
        }
        let Some(v) = idprop_number(&p) else { continue };
        match p.string("name").as_deref() {
            Some("use_flame") => on = v != 0.0,
            Some("flame_height") => f.height = v as f32,
            Some("flame_width") => f.width = v as f32,
            Some("flame_candela") => f.candela = v as f32,
            Some("flame_temperature") => f.temperature = v as f32,
            Some("use_flicker") => flicker_on = v != 0.0,
            Some("flame_flicker") => flicker = v as f32,
            Some("flame_draught") => draught = v as f32,
            Some("use_maki") => f.maki = v != 0.0,
            Some("maki_sources") => f.sources = (v as i64).clamp(1, 64) as u32,
            Some("maki_sparks") => f.sparks = (v as f32).clamp(0.0, 100.0),
            Some("maki_smoke") => f.smoke = (v as f32).clamp(0.0, 100.0),
            _ => {}
        }
    }
    if flicker_on {
        (f.flicker, f.draught) = (flicker, draught);
    }
    on.then_some(f)
}

/// 花火の玉の設定（段階 68）を読む
fn read_hanabi_shell(la: &View) -> Option<crate::hanabi::Shell> {
    let g = idprop_group(la, "blendrt")?;
    let props: Vec<_> = idprop_children(&g)
        .iter()
        .filter_map(|p| {
            let v = idprop_number(p).map_or_else(|| idprop_floats(p).iter().map(|&x| x as f64).collect(), |v| vec![v]);
            Some((p.string("name")?, v))
        })
        .collect();
    crate::hanabi::Shell::from_props(&props)
}

/// ライトの形と強さ（Blender の UI の値）
pub struct LightShape {
    /// 色 × 強さ × 2^露出
    pub strength: V3,
    pub radius: f32,
    pub spot_size: f32,
    pub spot_blend: f32,
    pub sun_angle: f32,
    pub size_x: f32,
    pub size_y: f32,
    pub ellipse: bool,
    pub soft_falloff: bool,
    /// 色温度（K。0 = 使わない）
    pub temperature: f32,
    /// 灯のスペクトル（段階 73。0 = 使わない、1〜7）
    pub akari: u32,
    /// 炎にする（点のライトだけ）。強さ・色・半径・色温度の代わりに、炎の値を使う
    pub flame: Option<Flame>,
    /// 花火にする（点のライトだけ。段階 68）。光の強さは玉の設定と時刻から決める
    pub hanabi: Option<crate::hanabi::Shell>,
}

/// ワールド行列 m（列ごと）とライトの値から Light を作る
pub fn make_light(name: String, mut kind: LightKind, m: &M4, mut s: LightShape) -> Light {
    if let (LightKind::Point, Some(f)) = (kind, s.flame) {
        let f = Flame {
            height: f.height.max(1e-4),
            width: f.width.max(1e-5),
            candela: f.candela.max(0.0),
            temperature: f.temperature.max(800.0),
            flicker: f.flicker.clamp(0.0, 1.0),
            draught: f.draught.clamp(0.0, 5.0),
            seed: crate::honoo::seed(&name),
            pose: Default::default(),
            maki: f.maki,
            sources: f.sources,
            logs: f.logs,
            n_logs: f.n_logs,
            sparks: f.sparks,
            smoke: f.smoke,
        };
        kind = LightKind::Flame(f);
        s.strength = [f.candela / LUMINOUS_EFFICACY; 3]; // 光度（W/sr）
        s.temperature = f.temperature;
    }
    if let (LightKind::Point, Some(h)) = (kind, s.hanabi) {
        // 星の向きの乱数の種: ライトの名前と、設定の種（hanabi_seed）から
        kind = LightKind::Hanabi(crate::hanabi::Shell { seed: crate::honoo::seed(&name) ^ h.seed.wrapping_mul(0x9e37_79b9), ..h });
        s.strength = [0.0; 3];
        s.temperature = 0.0;
    }
    let pos = [m[3][0], m[3][1], m[3][2]];
    let xa = xform_dir(m, [1.0, 0.0, 0.0]);
    let ya = xform_dir(m, [0.0, 1.0, 0.0]);
    let dir = normalize(xform_dir(m, [0.0, 0.0, -1.0]));
    Light {
        name,
        kind,
        pos,
        dir,
        axis_u: normalize(xa),
        axis_v: normalize(ya),
        size_u: s.size_x * length(xa),
        size_v: s.size_y * length(ya),
        ellipse: s.ellipse,
        strength: s.strength,
        radius: s.radius.max(0.0),
        spot_size: s.spot_size,
        spot_blend: s.spot_blend,
        sun_angle: s.sun_angle,
        soft_falloff: s.soft_falloff,
        temperature: if s.temperature > 0.0 { s.temperature.max(800.0) } else { 0.0 },
        akari: if matches!(kind, LightKind::Flame(_) | LightKind::Hanabi(_)) { 0 } else { s.akari },
        link: ObjLink::default(),
    }
}

// ----------------------------------------------------------------------------
// メッシュ
// ----------------------------------------------------------------------------

/// 属性 1 つ分の生データ
struct Attr<'a> {
    bytes: &'a [u8],
    single: bool,
}

/// sRGB（0..1）→ リニア
fn srgb_to_linear(c: f32) -> f32 {
    if c < 0.04045 {
        if c < 0.0 { 0.0 } else { c * (1.0 / 12.92) }
    } else {
        ((c + 0.055) * (1.0 / 1.055)).powf(2.4)
    }
}

impl<'a> Attr<'a> {
    /// i 番目の値を属性の値 [x, y, z, アルファ] にする（ty は AttrType の番号）。読めない型は None
    fn value(&self, i: usize, ty: i32) -> Option<[f32; 4]> {
        Some(match ty {
            0 => {
                let f = self.bool(i) as u32 as f32;
                [f, f, f, 1.0]
            }
            1 => {
                let e = self.elem(i, 1);
                let f = e.first().map(|&b| b as i8 as f32).unwrap_or(0.0);
                [f, f, f, 1.0]
            }
            3 => {
                let f = self.i32(i) as f32;
                [f, f, f, 1.0]
            }
            4 => {
                let e = self.elem(i, 8);
                if e.len() < 8 {
                    return Some([0.0, 0.0, 0.0, 1.0]);
                }
                let x = i32::from_le_bytes(e[0..4].try_into().unwrap()) as f32;
                let y = i32::from_le_bytes(e[4..8].try_into().unwrap()) as f32;
                [x, y, 0.0, 1.0]
            }
            5 => {
                let f = self.f32x(i, 0, 1);
                [f, f, f, 1.0]
            }
            6 => [self.f32x(i, 0, 2), self.f32x(i, 1, 2), 0.0, 1.0],
            7 => [self.f32x(i, 0, 3), self.f32x(i, 1, 3), self.f32x(i, 2, 3), 1.0],
            9 => {
                let e = self.elem(i, 4);
                if e.len() < 4 {
                    return Some([0.0, 0.0, 0.0, 1.0]);
                }
                let c = |k: usize| srgb_to_linear(e[k] as f32 / 255.0);
                [c(0), c(1), c(2), e[3] as f32 / 255.0]
            }
            10 | 13 => [self.f32x(i, 0, 4), self.f32x(i, 1, 4), self.f32x(i, 2, 4), self.f32x(i, 3, 4)],
            // 四元数（w, x, y, z）
            11 => [self.f32x(i, 1, 4), self.f32x(i, 2, 4), self.f32x(i, 3, 4), self.f32x(i, 0, 4)],
            _ => return None,
        })
    }

    fn elem(&self, i: usize, size: usize) -> &'a [u8] {
        let i = if self.single { 0 } else { i };
        let s = i * size;
        if s + size <= self.bytes.len() { &self.bytes[s..s + size] } else { &[] }
    }
    fn f32x(&self, i: usize, k: usize, n: usize) -> f32 {
        let e = self.elem(i, 4 * n);
        if e.len() < 4 * n {
            return 0.0;
        }
        f32::from_le_bytes(e[k * 4..k * 4 + 4].try_into().unwrap())
    }
    fn i32(&self, i: usize) -> i32 {
        let e = self.elem(i, 4);
        if e.len() < 4 { 0 } else { i32::from_le_bytes(e.try_into().unwrap()) }
    }
    fn bool(&self, i: usize) -> bool {
        let e = self.elem(i, 1);
        !e.is_empty() && e[0] != 0
    }
}

struct MeshAttrs<'a> {
    me: View<'a>,
}

impl<'a> MeshAttrs<'a> {
    /// 名前で属性を探す（5.x の AttributeStorage と 4.x の CustomData の両方）
    fn get(&self, name: &str) -> Option<Attr<'a>> {
        let me = &self.me;
        // Blender 5.x
        if let Some(st) = me.sub("attribute_storage") {
            let n = st.i32_or("dna_attributes_num", 0).max(0) as usize;
            let arr = st.ptr("dna_attributes");
            for i in 0..n {
                let Some(a) = me.array_elem(arr, "Attribute", i) else { break };
                if a.deref_cstr("name").as_deref() != Some(name) {
                    continue;
                }
                let storage = a.i32_or("storage_type", 0);
                if storage == 0 {
                    let d = a.deref_as("data", "AttributeArray")?;
                    let bytes = d.deref_bytes("data")?;
                    return Some(Attr { bytes, single: false });
                } else {
                    let d = a.deref_as("data", "AttributeSingle")?;
                    let bytes = d.deref_bytes("data")?;
                    return Some(Attr { bytes, single: true });
                }
            }
        }
        // Blender 3.x / 4.x
        for cd in ["vdata", "edata", "pdata", "ldata"] {
            let Some(c) = me.sub(cd) else { continue };
            let n = c.i32_or("totlayer", 0).max(0) as usize;
            let lp = c.ptr("layers");
            for i in 0..n {
                let Some(l) = me.array_elem(lp, "CustomDataLayer", i) else { break };
                if l.string("name").as_deref() == Some(name) {
                    let bytes = l.deref_bytes("data")?;
                    return Some(Attr { bytes, single: false });
                }
            }
        }
        None
    }

    /// 名前で属性を探し、型（5.x の AttrType の番号）と領域（0 点, 1 辺, 2 面, 3 コーナー）も返す
    fn typed(&self, name: &str) -> Option<(Attr<'a>, i32, i32)> {
        let me = &self.me;
        if let Some(st) = me.sub("attribute_storage") {
            let n = st.i32_or("dna_attributes_num", 0).max(0) as usize;
            let arr = st.ptr("dna_attributes");
            for i in 0..n {
                let Some(a) = me.array_elem(arr, "Attribute", i) else { break };
                if a.deref_cstr("name").as_deref() != Some(name) {
                    continue;
                }
                let (ty, dom) = (a.i32_or("data_type", -1), a.i32_or("domain", -1));
                return self.get(name).map(|at| (at, ty, dom));
            }
        }
        for (k, cd) in ["vdata", "edata", "pdata", "ldata"].iter().enumerate() {
            let Some(c) = me.sub(cd) else { continue };
            let n = c.i32_or("totlayer", 0).max(0) as usize;
            let lp = c.ptr("layers");
            for i in 0..n {
                let Some(l) = me.array_elem(lp, "CustomDataLayer", i) else { break };
                if l.string("name").as_deref() != Some(name) {
                    continue;
                }
                // CustomData の型 → AttrType
                let ty = match l.i32_or("type", -1) {
                    10 => 5,
                    11 => 3,
                    17 => 9,
                    45 => 1,
                    46 => 4,
                    47 => 10,
                    48 => 7,
                    49 => 6,
                    50 => 0,
                    52 => 11,
                    _ => -1,
                };
                let dom = [0, 1, 2, 3][k];
                return l.deref_bytes("data").map(|b| (Attr { bytes: b, single: false }, ty, dom));
            }
        }
        None
    }

    /// コーナー領域の float2 属性（UV）の名前一覧
    fn uv_names(&self) -> Vec<String> {
        let me = &self.me;
        let mut out = Vec::new();
        if let Some(st) = me.sub("attribute_storage") {
            let n = st.i32_or("dna_attributes_num", 0).max(0) as usize;
            let arr = st.ptr("dna_attributes");
            for i in 0..n {
                let Some(a) = me.array_elem(arr, "Attribute", i) else { break };
                // data_type 6 = float2, domain 3 = corner
                if a.i32_or("data_type", -1) == 6 && a.i32_or("domain", -1) == 3 {
                    if let Some(nm) = a.deref_cstr("name") {
                        if !nm.starts_with('.') {
                            out.push(nm);
                        }
                    }
                }
            }
        }
        if let Some(c) = me.sub("ldata") {
            let n = c.i32_or("totlayer", 0).max(0) as usize;
            let lp = c.ptr("layers");
            for i in 0..n {
                let Some(l) = me.array_elem(lp, "CustomDataLayer", i) else { break };
                // CD_PROP_FLOAT2 = 49
                if l.i32_or("type", -1) == 49 {
                    if let Some(nm) = l.string("name") {
                        if !nm.starts_with('.') {
                            out.push(nm);
                        }
                    }
                }
            }
        }
        out
    }
}

/// オブジェクトのマテリアルスロット（スロット番号 → マテリアル番号）
fn object_slots<'a>(ld: &mut Loader<'a>, ob: &View<'a>, me: &View<'a>) -> Vec<u32> {
    let totcol = ob.i32_or("totcol", 0).max(me.i32_or("totcol", 0)).max(0) as usize;
    let matbits = ob.deref_bytes("matbits");
    let ob_mats = ob.ptr_bytes(ob.ptr("mat"));
    let me_mats = me.ptr_bytes(me.ptr("mat"));
    let mut slots: Vec<u32> = Vec::with_capacity(totcol.max(1));
    for i in 0..totcol {
        let use_ob = matbits.map(|b| i < b.len() && b[i] != 0).unwrap_or(false);
        let (src, owner_view) = if use_ob { (ob_mats, ob) } else { (me_mats, me) };
        let ptr = src
            .filter(|b| (i + 1) * 8 <= b.len())
            .map(|b| u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap()))
            .unwrap_or(0);
        let idx = match owner_view.ptr_as(ptr, "Material") {
            Some(mv) => material_index(ld, &mv),
            None => 0,
        };
        slots.push(idx);
    }
    if slots.is_empty() {
        slots.push(0);
    }
    slots
}

/// オブジェクトのメッシュにモディファイアをかけたもの（ローカル座標）。同じオブジェクトは 1 回だけ作る
fn evaluated_mesh<'a>(ld: &mut Loader<'a>, ob: &View<'a>, wanted: &[String], depth: u32) -> Option<std::rc::Rc<mesh::PolyMesh>> {
    let key = (ob.off, wanted.to_vec());
    if let Some(pm) = ld.evaluated.get(&key) {
        return Some(pm.clone());
    }
    let me = ob.deref("data")?;
    if me.type_name() != "Mesh" {
        return None;
    }
    let mut pm = mesh::read_poly_mesh(ld, &me, wanted)?;
    // テクスチャ空間はモディファイアをかける前のメッシュのもの（Blender の BKE_mesh_eval_geometry が
    // メッシュのデータで計算し、モディファイアの結果はそれを引き継ぐ）。自動でなければ設定した値
    let auto = me.i32("texspace_flag").or_else(|| me.i32("texflag")).map(|f| f & 1 != 0).unwrap_or(true);
    let fixed = (me.f32s::<3>("texspace_location").or_else(|| me.f32s::<3>("loc")), me.f32s::<3>("texspace_size").or_else(|| me.f32s::<3>("size")));
    let texspace = match (auto, fixed) {
        (false, (Some(l), Some(s))) => (l, s),
        _ => texspace_of(pm.pos.iter().copied()),
    };
    modifiers::apply(ld, ob, &mut pm, wanted, depth);
    pm.texspace = Some(texspace);
    let pm = std::rc::Rc::new(pm);
    ld.evaluated.insert(key, pm.clone());
    Some(pm)
}

/// メッシュのオブジェクトをワールド座標で geo に足す（三角形の元のオブジェクトは obj）。
/// 足したらテクスチャ空間（中心・半径）を返す
fn add_mesh_object<'a>(ld: &mut Loader<'a>, ob: &View<'a>, m: &M4, geo: &mut Geometry, obj: u32) -> Option<(V3, V3, bool)> {
    let me = ob.deref("data")?;
    if me.type_name() != "Mesh" {
        return None;
    }
    let slots = object_slots(ld, ob, &me);
    let wanted = wanted_attrs(ld, &slots);
    let pm = evaluated_mesh(ld, ob, &wanted, 0)?;
    if pm.nf() == 0 {
        return None;
    }
    // 適応的な細分化（段階 26）: 細かさはオブジェクトの行列とカメラで決まるので、ここで三角形に分ける
    let tess;
    let pm: &mesh::PolyMesh = match &pm.adaptive {
        Some(a) => match &ld.dicing {
            Some(d) => {
                tess = subdiv::tessellate_adaptive(&pm, a, d, m);
                &tess
            }
            None => &pm,
        },
        None => &pm,
    };
    pm.emit(geo, m, pm.slots.as_deref().unwrap_or(&slots), obj);
    // テクスチャ空間（モディファイアをかける前のメッシュのもの。Blender の評価後のメッシュと同じ）
    let (loc, size) = pm.texspace.unwrap_or_else(|| texspace_of(pm.pos.iter().copied()));
    Some((loc, size, pm.uv.is_some()))
}

/// マテリアルの Attribute / Color Attribute ノードが読む属性
fn wanted_attrs(ld: &Loader, slots: &[u32]) -> Vec<String> {
    let mut wanted: Vec<String> = Vec::new();
    for &si in slots {
        for n in &ld.materials[si as usize].attrs {
            if !wanted.contains(n) {
                wanted.push(n.clone());
            }
        }
    }
    wanted
}

/// オブジェクトごとの値（Object Info の Random、パスインデックス、色、Shadow Terminator）
fn object_props(ob: &View) -> (u32, u32, [f32; 4], [f32; 2]) {
    (
        object_random_id(&ob.id_name()),
        ob.i32_or("index", 0).max(0) as u32,
        ob.f32s::<4>("col").or_else(|| ob.f32s::<4>("color")).unwrap_or([1.0; 4]),
        [ob.f32_or("shadow_terminator_geometry_offset", TERMINATOR_DEFAULT[0]), ob.f32_or("shadow_terminator_shading_offset", TERMINATOR_DEFAULT[1])],
    )
}

/// 形を動かすマテリアル（変位・窯）か。形を動かす形状は、置いた所のオブジェクトで動かすので使い回さない
fn deforms(m: &Material) -> bool {
    let kama = |m: &Material| m.yu.is_some_and(|y| y.kama.is_some());
    m.disp.is_some() || kama(m) || m.leaves.iter().any(|l| kama(&l.m))
}

/// 三角形に分けたときの数（n 角形は n - 2 個）
fn tri_estimate(pm: &mesh::PolyMesh) -> usize {
    (0..pm.nf()).map(|f| pm.face(f).len().saturating_sub(2)).sum()
}

/// 同じ形状になるオブジェクトの印（段階 59）。モディファイアが無ければメッシュのデータ、あればオブジェクト
/// （コレクションインスタンスで同じオブジェクトが何度も置かれるとき）と、読む属性で決まる
#[derive(Clone, PartialEq, Eq, Hash)]
enum ShareKey {
    Mesh(usize, Vec<String>),
    Object(usize, Vec<String>),
}

/// 形状の使い回し方（段階 59）
struct SharePlan {
    /// オブジェクト（load の instances と同じ並び）ごとの、使い回す形状の番号。None はワールド座標に展開する
    of: Vec<Option<usize>>,
    /// 使い回す形状の数
    count: usize,
}

/// 使い回す形状を決める（段階 59）。使い回しで増える三角形が少ないとき（置いた三角形が 400 万以下か、
/// 使い回しを除いた数の 1.25 倍以下。Scene::flatten と同じ）は、すべて展開する（BLAS を直接たどれて 2 割ほど速い）。
/// マテリアルは今までと同じ順に読む（オブジェクトの順に object_slots を呼ぶ）
fn plan_sharing<'a>(ld: &mut Loader<'a>, instances: &[(View<'a>, M4)], motion: &[Vec<M4>]) -> SharePlan {
    const SMALL: usize = 4_000_000;
    struct Group {
        tris: usize,
        uses: usize,
        /// 使い回せる（適応的な細分化やブーリアンで決まるマテリアルが無い）
        ok: bool,
    }
    let mut keys: HashMap<ShareKey, usize> = HashMap::new();
    let mut groups: Vec<Group> = Vec::new();
    let mut of: Vec<Option<usize>> = vec![None; instances.len()];
    let mut solo = 0usize;
    for (i, (ob, _)) in instances.iter().enumerate() {
        if ob.i32_or("type", -1) != OB_MESH {
            continue;
        }
        let Some(me) = ob.deref("data") else { continue };
        if me.type_name() != "Mesh" {
            continue;
        }
        let slots = object_slots(ld, ob, &me);
        let wanted = wanted_attrs(ld, &slots);
        let deform = slots.iter().any(|&s| deforms(&ld.materials[s as usize]));
        let key = if modifiers::has_render(ob) { ShareKey::Object(ob.off, wanted.clone()) } else { ShareKey::Mesh(me.off, wanted.clone()) };
        let gi = match keys.get(&key) {
            Some(&g) => g,
            None => {
                let (tris, ok) = match evaluated_mesh(ld, ob, &wanted, 0) {
                    Some(pm) => (tri_estimate(&pm), pm.adaptive.is_none() && pm.slots.is_none() && pm.nf() > 0),
                    None => (0, false),
                };
                groups.push(Group { tris, uses: 0, ok });
                keys.insert(key, groups.len() - 1);
                groups.len() - 1
            }
        };
        if deform || !groups[gi].ok {
            solo += groups[gi].tris;
        } else {
            groups[gi].uses += 1;
            of[i] = Some(gi);
        }
    }
    let unique = solo + groups.iter().filter(|g| g.uses > 0).map(|g| g.tris).sum::<usize>();
    let placed = solo + groups.iter().map(|g| g.uses * g.tris).sum::<usize>();
    // 動く物の形状は、必ずインスタンスで置く（段階 122）
    let mut moving = vec![false; groups.len()];
    for (g, _) in of.iter().zip(motion).filter(|(_, m)| !m.is_empty()) {
        if let Some(g) = g {
            moving[*g] = true;
        }
    }
    if placed <= SMALL || placed * 4 <= unique * 5 {
        // 同じ形状でも、動かない物は展開する
        let mut index: HashMap<usize, usize> = HashMap::new();
        let of = of
            .iter()
            .zip(motion)
            .map(|(g, m)| {
                let g = (*g).filter(|_| !m.is_empty())?;
                let n = index.len();
                Some(*index.entry(g).or_insert(n))
            })
            .collect();
        return SharePlan { of, count: index.len() };
    }
    // 小さな形状は、持つ三角形が FLAT_BUDGET を超えない範囲で展開に戻す（増える分の少ないものから）。インスタンスは 1 つごとに
    // たどる手間がかかり、小さな形状をたくさん置くと遅い（紅葉の書院の 728・2936 三角形の落ち葉 9000 個で描画が 3 割遅くなり、
    // 展開に戻すと 5% に縮んだ。1 万〜3 万 7000 三角形の樹冠は展開に戻しても 2% しか速くならない）
    const SMALL_MESH: usize = 5000;
    const FLAT_BUDGET: usize = 30_000_000;
    let mut held = solo + groups.iter().filter(|g| g.uses > 0).map(|g| g.tris).sum::<usize>();
    let mut small: Vec<usize> = (0..groups.len()).filter(|&g| groups[g].uses >= 2 && groups[g].tris < SMALL_MESH && !moving[g]).collect();
    small.sort_by_key(|&g| groups[g].tris * groups[g].uses);
    let mut flat = vec![false; groups.len()];
    for g in small {
        let more = groups[g].tris * (groups[g].uses - 1);
        if held + more > FLAT_BUDGET {
            break;
        }
        held += more;
        flat[g] = true;
    }
    if std::env::var_os("BLENDRT_VERBOSE").is_some() {
        for (g, gr) in groups.iter().enumerate().filter(|(_, g)| g.uses >= 2) {
            eprintln!("使い回す形状: {} 三角形 × {} 回{}", gr.tris, gr.uses, if flat[g] { "（展開する）" } else { "" });
        }
    }
    // 2 回以上使う形状だけをインスタンスにする（1 回だけの物は展開した形状に入れる）
    let mut index: Vec<Option<usize>> = vec![None; groups.len()];
    let mut count = 0;
    for (g, gr) in groups.iter().enumerate() {
        if (gr.uses >= 2 && !flat[g]) || moving[g] {
            index[g] = Some(count);
            count += 1;
        }
    }
    SharePlan { of: of.into_iter().map(|g| g.and_then(|g| index[g])).collect(), count }
}

/// 使い回す形状のオブジェクトを 1 つ置く（段階 59）。形状がまだ無ければ、このオブジェクトのメッシュから
/// ローカル座標で作る（tri_material はスロット番号）。置けたらスロットごとのマテリアル番号を返す
fn add_shared_instance<'a>(ld: &mut Loader<'a>, ob: &View<'a>, shared: &mut Option<Geometry>) -> Option<Vec<u32>> {
    let me = ob.deref("data")?;
    let slots = object_slots(ld, ob, &me);
    if shared.is_none() {
        let wanted = wanted_attrs(ld, &slots);
        let pm = evaluated_mesh(ld, ob, &wanted, 0)?;
        let nslot = pm.face_mat.iter().copied().max().unwrap_or(0) + 1;
        let ids: Vec<u32> = (0..nslot).collect();
        let mut g = Geometry::default();
        pm.emit(&mut g, &identity(), &ids, 0);
        g.tri_object.clear();
        g.has_uv = pm.uv.is_some();
        g.texspace = Some(pm.texspace.unwrap_or_else(|| texspace_of(pm.pos.iter().copied())));
        *shared = Some(g);
    }
    Some(slots)
}

/// geo の start 以降の三角形に MikkTSpace のタンジェントを付ける（角ごと。Cycles と同じく
/// 三角形にした後のメッシュで、角の法線と UV から求める。UV が無ければ位置を球に写した座標）
pub fn compute_tangents(geo: &mut Geometry, start: usize, has_uv: bool) {
    let end = geo.positions.len();
    let uvs = if has_uv { Some(&geo.uvs[start..end]) } else { None };
    let t = crate::mikktspace::tangents(&geo.positions[start..end], &geo.normals[start..end], uvs);
    geo.tangents.extend(t);
}

/// 多角形を三角形に分ける。pts は多角形の頂点、n は面法線。
/// 結果は pts の添字の三つ組（巻き方向は元の多角形と同じ）。
fn triangulate(pts: &[V3], n: V3, out: &mut Vec<[usize; 3]>) {
    let k = pts.len();
    if k == 3 {
        out.push([0, 1, 2]);
        return;
    }
    // 法線の一番大きい成分の軸を捨てて 2D に投影（向きをそろえる）
    let ax = if n[0].abs() > n[1].abs() && n[0].abs() > n[2].abs() { 0 } else if n[1].abs() > n[2].abs() { 1 } else { 2 };
    let (i0, i1) = match ax {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    };
    let sgn = if n[ax] < 0.0 { -1.0 } else { 1.0 };
    let p2: Vec<[f32; 2]> = pts.iter().map(|p| [p[i0], p[i1] * sgn]).collect();
    let cross2 = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if k == 4 {
        // 0-2 の対角線で分けると凹になるなら 1-3
        let flip02 = cross2(p2[0], p2[1], p2[2]) <= 0.0 || cross2(p2[0], p2[2], p2[3]) <= 0.0;
        if flip02 {
            out.push([0, 1, 3]);
            out.push([1, 2, 3]);
        } else {
            out.push([0, 1, 2]);
            out.push([0, 2, 3]);
        }
        return;
    }
    // 耳切り法
    let mut idx: Vec<usize> = (0..k).collect();
    let mut guard = 0;
    while idx.len() > 3 && guard < k * k {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for i in 0..m {
            let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            if cross2(p2[a], p2[b], p2[c]) <= 0.0 {
                continue; // 凹の頂点
            }
            let inside = idx.iter().any(|&j| {
                j != a && j != b && j != c && {
                    let p = p2[j];
                    cross2(p2[a], p2[b], p) >= 0.0 && cross2(p2[b], p2[c], p) >= 0.0 && cross2(p2[c], p2[a], p) >= 0.0
                }
            });
            if inside {
                continue;
            }
            out.push([a, b, c]);
            idx.remove(i);
            clipped = true;
            break;
        }
        if !clipped {
            break; // 自己交差など: 残りは扇形で
        }
    }
    for t in 1..idx.len().saturating_sub(1) {
        out.push([idx[0], idx[t], idx[t + 1]]);
    }
}

// ----------------------------------------------------------------------------
// マテリアル（ノードツリー）
// ----------------------------------------------------------------------------

fn material_index<'a>(ld: &mut Loader<'a>, ma: &View<'a>) -> u32 {
    if let Some(&i) = ld.mat_index.get(&ma.off) {
        return i;
    }
    let mut mat = read_material(ld, ma);
    mat.name = ma.id_name();
    mat.pass_index = ma.i32_or("index", 0).max(0) as u32;
    let i = ld.materials.len() as u32;
    ld.materials.push(mat);
    ld.mat_index.insert(ma.off, i);
    i
}

struct Graph<'a> {
    nodes: Vec<View<'a>>,
    /// (from_node, from_socket_identifier, to_node, to_socket_identifier)
    links: Vec<(usize, String, usize, String)>,
}

impl<'a> Graph<'a> {
    fn new(nt: &View<'a>) -> Self {
        let nodes = nt.listbase("nodes");
        let mut links = Vec::new();
        for l in nt.listbase("links") {
            // NODE_LINK_MUTED = 1 << 4
            if l.i32_or("flag", 0) & (1 << 4) != 0 {
                continue;
            }
            let (Some(fnode), Some(tnode), Some(fs), Some(ts)) =
                (l.deref("fromnode"), l.deref("tonode"), l.deref("fromsock"), l.deref("tosock"))
            else {
                continue;
            };
            links.push((
                fnode.off,
                fs.string("identifier").unwrap_or_default(),
                tnode.off,
                ts.string("identifier").unwrap_or_default(),
            ));
        }
        Graph { nodes, links }
    }
    fn node(&self, off: usize) -> Option<View<'a>> {
        self.nodes.iter().find(|n| n.off == off).copied()
    }
    fn output_node(&self, idnames: &[&str]) -> Option<View<'a>> {
        // NODE_DO_OUTPUT = 1 << 6 のものを優先
        let cands: Vec<_> = self
            .nodes
            .iter()
            .filter(|n| n.string("idname").map(|s| idnames.contains(&s.as_str())).unwrap_or(false))
            .copied()
            .collect();
        cands.iter().find(|n| n.i32_or("flag", 0) & (1 << 6) != 0).copied().or(cands.first().copied())
    }
}

fn socket_default(node: &View, sock: &str, outputs: bool) -> Option<[f32; 4]> {
    let list = node.listbase(if outputs { "outputs" } else { "inputs" });
    let s = list.into_iter().find(|s| s.string("identifier").as_deref() == Some(sock))?;
    let dv = s.deref("default_value")?;
    match dv.type_name() {
        "bNodeSocketValueFloat" | "bNodeSocketValueInt" | "bNodeSocketValueBoolean" => {
            let v = dv.f32("value")?;
            Some([v, v, v, 1.0])
        }
        "bNodeSocketValueRGBA" => dv.f32s::<4>("value"),
        "bNodeSocketValueVector" => {
            let v = dv.f32s::<3>("value")?;
            Some([v[0], v[1], v[2], 1.0])
        }
        _ => None,
    }
}

fn node_idname(n: &View) -> String {
    n.string("idname").unwrap_or_default()
}

/// 入力ソケットの値（定数・UV で読むテクスチャ・ノードプログラムの値）を求める
fn eval_input<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>, sock: &str, default: [f32; 4]) -> Input {
    match cx.resolve(fr, node, sock) {
        Src::Default(n, s) => Input::Const(socket_default(&n, &s, false).unwrap_or(default)),
        Src::Out(sfr, src, out) => {
            // 速い経路: UV でそのまま読む画像テクスチャ
            if node_idname(&src) == "ShaderNodeTexImage"
                && !cx.linked(sfr, &src, "Vector")
                && src.deref("storage").map(|s| s.i32_or("projection", 0)).unwrap_or(0) == 0
            {
                if let Some(t) = image_node_texture(cx.ld, &src) {
                    return Input::Tex(TexRef { tex: t, channel: if out == "Alpha" { 1 } else { 0 } });
                }
            }
            let want = nodes::sock_ty(node, sock, false);
            let v = cx.value(Src::Out(sfr, src, out));
            let o = cx.conv(v, want);
            match cx.b.const_value(o) {
                Some(c) => Input::Const(c),
                None => Input::Reg(o),
            }
        }
    }
}

/// 色の入力に、温度が一定の Blackbody ノードが直接つながっていれば、その温度（K）。なければ 0（段階 36）
fn blackbody_temp<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>, sock: &str) -> f32 {
    let Src::Out(f, n, _) = cx.resolve(fr, node, sock) else { return 0.0 };
    if node_idname(&n) != "ShaderNodeBlackbody" {
        return 0.0;
    }
    match eval_input(cx, f, &n, "Temperature", [1500.0; 4]) {
        Input::Const(t) => t[0].max(800.0),
        _ => 0.0,
    }
}

/// 定数で読みたい入力。場所で変わる値がつながっていたら警告して既定値
fn eval_float<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>, sock: &str, default: f32) -> f32 {
    match eval_input(cx, fr, node, sock, [default; 4]) {
        Input::Const(v) => v[0],
        _ => {
            cx.warn(format!("ソケット「{}」の値が場所で変わるのは未対応です（既定値を使います）", sock));
            socket_default(node, sock, false).map(|v| v[0]).unwrap_or(default)
        }
    }
}

fn eval_rgb<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>, sock: &str, default: V3) -> V3 {
    match eval_input(cx, fr, node, sock, [default[0], default[1], default[2], 1.0]) {
        Input::Const(v) => [v[0], v[1], v[2]],
        _ => {
            cx.warn(format!("ソケット「{}」の値が場所で変わるのは未対応です（既定値を使います）", sock));
            socket_default(node, sock, false).map(|v| [v[0], v[1], v[2]]).unwrap_or(default)
        }
    }
}

/// 入力をノードプログラムのオペランドにする（ミックスシェーダーなどで混ぜるとき）
fn input_opd(cx: &mut Cx, i: Input) -> u32 {
    match i {
        Input::Const(v) => cx.b.konst(v),
        Input::Tex(t) => cx.image_uv(t.tex, t.channel),
        Input::Reg(o) => o,
    }
}

/// 発光（色 × 強さ）のオペランド
fn emission_opd(cx: &mut Cx, m: &Material) -> u32 {
    let c = input_opd(cx, m.emission_color);
    if m.emission_strength == 1.0 {
        return c;
    }
    let s = cx.b.kf(m.emission_strength);
    cx.vmul(c, s)
}

/// 法線のオペランド（ノーマルマップのテクスチャも命令にする）
fn normal_opd(cx: &mut Cx, m: &Material) -> u32 {
    if let Some(n) = m.normal {
        return n;
    }
    if m.normal_map >= 0 {
        let c = cx.image_uv(m.normal_map, 0);
        let s = cx.b.kf(m.normal_strength);
        return cx.b_emit_normal_map(s, c);
    }
    cx.shading_normal()
}

fn read_normal<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>, m: &mut Material) {
    let Src::Out(sfr, src, out) = cx.resolve(fr, node, "Normal") else { return };
    // 速い経路: 画像をそのままつないだタンジェント空間（OpenGL）のノーマルマップ
    if node_idname(&src) == "ShaderNodeNormalMap" {
        let st = src.deref("storage");
        let space = st.map(|s| s.i32_or("space", 0)).unwrap_or(0);
        let dx = st.map(|s| s.i32_or("convention", 0)).unwrap_or(0) == 1;
        if space == 0 && !dx {
            if let (Input::Tex(t), Input::Const(s)) =
                (eval_input(cx, sfr, &src, "Color", [0.5, 0.5, 1.0, 1.0]), eval_input(cx, sfr, &src, "Strength", [1.0; 4]))
            {
                m.normal_map = t.tex;
                m.normal_strength = s[0];
                return;
            }
        }
    }
    let v = cx.value(Src::Out(sfr, src, out));
    let o = cx.conv(v, Ty::V);
    if cx.b.const_value(o).is_none() {
        m.normal = Some(o);
    }
}

fn black_material() -> Material {
    let mut m = Material::default();
    m.black_diffuse_off();
    m
}

fn eval_shader<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>, depth: u32) -> Material {
    let mut m = Material::default();
    if depth > 8 {
        return m;
    }
    let id = node_idname(node);
    match id.as_str() {
        "ShaderNodeBsdfPrincipled" => {
            m.base_color = eval_input(cx, fr, node, "Base Color", [0.8, 0.8, 0.8, 1.0]);
            m.metallic = eval_input(cx, fr, node, "Metallic", [0.0; 4]);
            m.roughness = eval_input(cx, fr, node, "Roughness", [0.5; 4]);
            m.ior = eval_float(cx, fr, node, "IOR", 1.5);
            m.alpha = eval_input(cx, fr, node, "Alpha", [1.0; 4]);
            m.transmission = eval_input(cx, fr, node, "Transmission Weight", [0.0; 4]);
            // 分散: Blender 5 は「倍率 / アッベ数」、4.x は Dispersion（= 1/アッベ数）
            let scale = eval_float(cx, fr, node, "Transmission Dispersion Scale", 0.0);
            m.dispersion = if scale > 0.0 {
                scale / eval_float(cx, fr, node, "Transmission Dispersion Abbe Number", 20.0).max(1e-3)
            } else {
                eval_float(cx, fr, node, "Dispersion", 0.0)
            };
            m.specular_level = eval_float(cx, fr, node, "Specular IOR Level", 0.5);
            m.specular_tint = eval_rgb(cx, fr, node, "Specular Tint", [1.0; 3]);
            m.coat_weight = eval_float(cx, fr, node, "Coat Weight", 0.0);
            m.coat_roughness = eval_float(cx, fr, node, "Coat Roughness", 0.03);
            m.coat_ior = eval_float(cx, fr, node, "Coat IOR", 1.5);
            m.coat_tint = eval_rgb(cx, fr, node, "Coat Tint", [1.0; 3]);
            m.sheen_weight = eval_float(cx, fr, node, "Sheen Weight", 0.0);
            m.sheen_tint = eval_rgb(cx, fr, node, "Sheen Tint", [1.0; 3]);
            m.sheen_roughness = eval_float(cx, fr, node, "Sheen Roughness", 0.5);
            m.diffuse_roughness = eval_float(cx, fr, node, "Diffuse Roughness", 0.0);
            m.thin_film_thickness = eval_float(cx, fr, node, "Thin Film Thickness", 0.0);
            m.thin_film_ior = eval_float(cx, fr, node, "Thin Film IOR", 1.33);
            read_aniso(cx, fr, node, &mut m, "Anisotropic", "Anisotropic Rotation", false);
            m.bsdf_flags |= distribution_flags(cx, node, "Principled BSDF");
            if eval_float(cx, fr, node, "Thin Wall", 0.0) > 0.5 {
                cx.warn("Principled BSDF の Thin Wall は未対応です（厚みのある面として描きます）".into());
            }
            m.emission_color = eval_input(cx, fr, node, "Emission Color", [1.0; 4]);
            m.emission_temp = blackbody_temp(cx, fr, node, "Emission Color");
            match eval_input(cx, fr, node, "Emission Strength", [0.0; 4]) {
                Input::Const(v) => m.emission_strength = v[0],
                es => {
                    // 場所で変わる強さ: 色 × 強さを命令で求める
                    let c = input_opd(cx, m.emission_color);
                    let s = input_opd(cx, es);
                    m.emission_color = Input::Reg(cx.vmul(c, s));
                    m.emission_strength = 1.0;
                }
            }
            let ssw = eval_float(cx, fr, node, "Subsurface Weight", 0.0).clamp(0.0, 1.0);
            if ssw > 1e-9 {
                let method = sss_method(node.i32_or("custom2", 6));
                let radius = eval_rgb(cx, fr, node, "Subsurface Radius", [1.0, 0.2, 0.1]);
                let scale = eval_float(cx, fr, node, "Subsurface Scale", 0.05);
                // Cycles と同じく、入口の屈折はスペキュラーの強さで直した IOR と、ラフネス² の粗さ
                let ior = if method == 2 {
                    eval_float(cx, fr, node, "Subsurface IOR", 1.4)
                } else {
                    let f0 = ((m.ior - 1.0) / (m.ior + 1.0)).powi(2) * 2.0 * m.specular_level.max(0.0);
                    let sf = f0.clamp(0.0, 0.9999).sqrt();
                    let eta = (1.0 + sf) / (1.0 - sf);
                    if m.ior < 1.0 { 1.0 / eta } else { eta }
                };
                let r = m.roughness.scalar().clamp(0.0, 1.0);
                m.sss = Subsurface {
                    weight: ssw,
                    radius: radius.map(|v| (v * scale).max(0.0)),
                    anisotropy: eval_float(cx, fr, node, "Subsurface Anisotropy", 0.0),
                    ior,
                    alpha: r * r,
                    method,
                };
            }
            read_normal(cx, fr, node, &mut m);
        }
        "ShaderNodeSubsurfaceScattering" => {
            // BSSRDF だけ（スペキュラーなし）。半径が小さすぎるチャンネルは拡散になる
            m.base_color = eval_input(cx, fr, node, "Color", [0.8, 0.8, 0.8, 1.0]);
            m.specular_level = 0.0;
            m.roughness = Input::c(1.0);
            let radius = eval_rgb(cx, fr, node, "Radius", [1.0, 0.2, 0.1]);
            let scale = eval_float(cx, fr, node, "Scale", 0.05);
            m.sss = Subsurface {
                weight: 1.0,
                radius: radius.map(|v| (v * scale).max(0.0)),
                anisotropy: eval_float(cx, fr, node, "Anisotropy", 0.0),
                ior: eval_float(cx, fr, node, "IOR", 1.4),
                alpha: eval_float(cx, fr, node, "Roughness", 1.0).clamp(0.0, 1.0),
                method: sss_method(node.i32_or("custom1", 6)),
            };
            read_normal(cx, fr, node, &mut m);
        }
        "ShaderNodeBsdfDiffuse" => {
            m.base_color = eval_input(cx, fr, node, "Color", [0.8, 0.8, 0.8, 1.0]);
            m.specular_level = 0.0;
            m.roughness = Input::c(1.0);
            // Cycles 4.3 以降: Roughness > 0 なら Oren-Nayar
            m.diffuse_roughness = eval_float(cx, fr, node, "Roughness", 0.0);
            read_normal(cx, fr, node, &mut m);
        }
        "ShaderNodeBsdfTranslucent" => {
            // 裏へ通す拡散（Cycles の bsdf_translucent: 余弦 / π で、光と見る向きが面の反対の側）。障子の和紙など
            m.base_color = eval_input(cx, fr, node, "Color", [0.8, 0.8, 0.8, 1.0]);
            m.specular_level = 0.0;
            m.roughness = Input::c(1.0);
            m.bsdf_flags |= BSDF_TRANSLUCENT;
            read_normal(cx, fr, node, &mut m);
        }
        "ShaderNodeBsdfGlossy" | "ShaderNodeBsdfAnisotropic" => {
            // フレネルは一定（色そのもの）。多重散乱の補正は Multiscatter GGX のとき
            m.base_color = eval_input(cx, fr, node, "Color", [0.8, 0.8, 0.8, 1.0]);
            m.metallic = Input::c(1.0);
            m.roughness = eval_input(cx, fr, node, "Roughness", [0.5; 4]);
            m.bsdf_flags |= BSDF_GLOSSY_ANISO | BSDF_METAL_CONST | distribution_flags(cx, node, "Glossy BSDF");
            read_aniso(cx, fr, node, &mut m, "Anisotropy", "Rotation", true);
            read_normal(cx, fr, node, &mut m);
        }
        "ShaderNodeBsdfMetallic" => {
            m.metallic = Input::c(1.0);
            m.roughness = eval_input(cx, fr, node, "Roughness", [0.5; 4]);
            m.bsdf_flags |= distribution_flags(cx, node, "Metallic BSDF");
            // fresnel_type（custom2）: 0 Physical Conductor, 1 F82
            if node.i32_or("custom2", 1) == 0 {
                m.bsdf_flags |= BSDF_METAL_CONDUCTOR;
                m.conductor_n = eval_rgb(cx, fr, node, "IOR", [2.757, 2.513, 2.231]);
                m.conductor_k = eval_rgb(cx, fr, node, "Extinction", [3.867, 3.404, 3.009]);
            } else {
                m.base_color = eval_input(cx, fr, node, "Base Color", [0.617, 0.577, 0.540, 1.0]);
                m.specular_tint = eval_rgb(cx, fr, node, "Edge Tint", [0.695, 0.726, 0.770]);
            }
            m.thin_film_thickness = eval_float(cx, fr, node, "Thin Film Thickness", 0.0);
            m.thin_film_ior = eval_float(cx, fr, node, "Thin Film IOR", 1.33);
            read_aniso(cx, fr, node, &mut m, "Anisotropy", "Rotation", false);
            read_normal(cx, fr, node, &mut m);
        }
        "ShaderNodeBsdfSheen" => {
            // シーンだけ（下の層なし）
            m.black_diffuse_off();
            m.sheen_weight = 1.0;
            m.sheen_tint = eval_rgb(cx, fr, node, "Color", [0.8, 0.8, 0.8]);
            m.sheen_roughness = eval_float(cx, fr, node, "Roughness", 0.5);
            if node.i32_or("custom1", 1) == 0 {
                cx.warn("Sheen BSDF の Ashikhmin は未対応です（Microfiber で描きます）".into());
            }
            read_normal(cx, fr, node, &mut m);
        }
        "ShaderNodeBsdfGlass" | "ShaderNodeBsdfRefraction" => {
            m.base_color = eval_input(cx, fr, node, "Color", [1.0; 4]);
            m.roughness = eval_input(cx, fr, node, "Roughness", [0.0; 4]);
            m.ior = eval_float(cx, fr, node, "IOR", 1.45);
            m.transmission = Input::c(1.0);
            m.dispersion = eval_float(cx, fr, node, "Dispersion", 0.0);
            m.bsdf_flags |= BSDF_GLOSSY_ANISO | BSDF_GLASS_TINT;
            if id == "ShaderNodeBsdfGlass" {
                m.bsdf_flags |= distribution_flags(cx, node, "Glass BSDF");
            } else {
                // Refraction BSDF は屈折だけで、フレネルも多重散乱の補正もなし（Cycles の bsdf_microfacet_ggx_refraction_setup）
                m.bsdf_flags |= BSDF_NO_MS | BSDF_REFR_ONLY;
            }
            if id == "ShaderNodeBsdfGlass" {
                m.thin_film_thickness = eval_float(cx, fr, node, "Thin Film Thickness", 0.0);
                m.thin_film_ior = eval_float(cx, fr, node, "Thin Film IOR", 1.33);
                read_aniso(cx, fr, node, &mut m, "Anisotropy", "Rotation", true);
            }
            read_normal(cx, fr, node, &mut m);
        }
        "ShaderNodeEmission" => {
            m.black_diffuse_off();
            m.emission_color = eval_input(cx, fr, node, "Color", [1.0; 4]);
            m.emission_temp = blackbody_temp(cx, fr, node, "Color");
            match eval_input(cx, fr, node, "Strength", [1.0; 4]) {
                Input::Const(v) => m.emission_strength = v[0],
                es => {
                    let c = input_opd(cx, m.emission_color);
                    let s = input_opd(cx, es);
                    m.emission_color = Input::Reg(cx.vmul(c, s));
                    m.emission_strength = 1.0;
                }
            }
        }
        "ShaderNodeBsdfTransparent" => {
            m.alpha = Input::c(0.0);
        }
        "ShaderNodeMixShader" => {
            let fac_in = eval_input(cx, fr, node, "Fac", [0.5; 4]);
            let a = match cx.resolve(fr, node, "Shader") {
                Src::Out(f2, n, _) => eval_shader(cx, f2, &n, depth + 1),
                Src::Default(..) => black_material(),
            };
            let b = match cx.resolve(fr, node, "Shader_001") {
                Src::Out(f2, n, _) => eval_shader(cx, f2, &n, depth + 1),
                Src::Default(..) => black_material(),
            };
            // 透明 BSDF との混合はアルファとして扱う（足し合わせる BSDF の重みにも同じ係数を掛ける）
            let at = shader_is(cx, fr, node, "Shader", "ShaderNodeBsdfTransparent");
            let bt = shader_is(cx, fr, node, "Shader_001", "ShaderNodeBsdfTransparent");
            let fac = match fac_in {
                Input::Const(v) => v[0].clamp(0.0, 1.0),
                _ => {
                    // 場所で変わる係数: 入力を命令で混ぜる
                    let f = input_opd(cx, fac_in);
                    let f = cx.saturate(f);
                    if at && !bt {
                        let mut r = b;
                        let al = input_opd(cx, r.alpha);
                        r.alpha = Input::Reg(cx.math(2, al, f));
                        scale_leaves(cx, &mut r.leaves, Fac::Op(f));
                        return r;
                    }
                    if bt && !at {
                        let mut r = a;
                        let one = cx.b.kf(1.0);
                        let inv = cx.math(1, one, f);
                        let al = input_opd(cx, r.alpha);
                        r.alpha = Input::Reg(cx.math(2, al, inv));
                        scale_leaves(cx, &mut r.leaves, Fac::Op(inv));
                        return r;
                    }
                    if let Some(r) = mix_leaves(cx, &a, &b, Fac::Op(f)) {
                        return r;
                    }
                    return lerp_prog(cx, &a, &b, f);
                }
            };
            if at && !bt {
                let mut r = b;
                r.alpha = scale_input(cx, r.alpha, fac);
                scale_leaves(cx, &mut r.leaves, Fac::C(fac));
                return r;
            }
            if bt && !at {
                let mut r = a;
                r.alpha = scale_input(cx, r.alpha, 1.0 - fac);
                scale_leaves(cx, &mut r.leaves, Fac::C(1.0 - fac));
                return r;
            }
            if fac <= 0.0 {
                return a;
            }
            if fac >= 1.0 {
                return b;
            }
            // 拡散と拡散透過（Translucent）どうしは、1 つの BSDF の表と裏にまとめる（段階 31。足し合わせと同じ値で、
            // 当たるたびに片方を選んで捨てる分のノイズがない）
            if let Some(r) = merge_lambert(&a, &b, fac) {
                return r;
            }
            // BSDF を足し合わせる（Cycles と同じ）。数が多すぎるときだけパラメータを混ぜて近似する
            if let Some(r) = mix_leaves(cx, &a, &b, Fac::C(fac)) {
                return r;
            }
            if has_prog_inputs(&a) || has_prog_inputs(&b) {
                let f = cx.b.kf(fac);
                return lerp_prog(cx, &a, &b, f);
            }
            return Material::lerp(&a, &b, fac);
        }
        "ShaderNodeAddShader" => {
            let a = match cx.resolve(fr, node, "Shader") {
                Src::Out(f2, n, _) => Some(eval_shader(cx, f2, &n, depth + 1)),
                Src::Default(..) => None,
            };
            let b = match cx.resolve(fr, node, "Shader_001") {
                Src::Out(f2, n, _) => Some(eval_shader(cx, f2, &n, depth + 1)),
                Src::Default(..) => None,
            };
            return match (a, b) {
                (Some(a), Some(b)) => {
                    // BSDF どうしは足し合わせる（Cycles と同じ）。発光は下で足す
                    let mut leaves = take_leaves(cx, &a);
                    leaves.extend(take_leaves(cx, &b));
                    let both = !is_black_bsdf(&a) && !is_black_bsdf(&b);
                    // よくある「BSDF + 発光」は発光を足す
                    let (base, emit) = if a.emission_strength > 0.0 && is_black(&a) { (b, a) } else { (a, b) };
                    let temp = mixed_temp(&base, &emit);
                    let mut r = base;
                    r.emission_temp = temp;
                    if both {
                        if leaves.len() <= MAX_LEAVES {
                            strip_bsdf(&mut r);
                            r.leaves = leaves;
                        } else {
                            cx.warn(format!("Add Shader で足す BSDF が {} 個を超えるので、最初の側だけを描きます", MAX_LEAVES));
                        }
                    }
                    if emit.emission_strength > 0.0 {
                        let consts = matches!(r.emission_color, Input::Const(_)) && matches!(emit.emission_color, Input::Const(_));
                        if consts {
                            let e = add(mul(r.emission_color.color(), r.emission_strength), mul(emit.emission_color.color(), emit.emission_strength));
                            let mx = e[0].max(e[1]).max(e[2]).max(1e-8);
                            r.emission_color = Input::rgb(mul(e, 1.0 / mx));
                            r.emission_strength = mx;
                        } else if r.emission_strength <= 0.0 {
                            r.emission_color = emit.emission_color;
                            r.emission_strength = emit.emission_strength;
                        } else {
                            let ea = emission_opd(cx, &r);
                            let eb = emission_opd(cx, &emit);
                            r.emission_color = Input::Reg(cx.vadd(ea, eb));
                            r.emission_strength = 1.0;
                        }
                    }
                    r
                }
                (Some(a), None) | (None, Some(a)) => a,
                _ => m,
            };
        }
        other => {
            cx.warn(format!("シェーダー「{}」は未対応のため、灰色の拡散反射にします", other));
        }
    }
    m
}

/// 拡散（Lambert）だけの BSDF なら、表で反射する色と裏へ通す色（どちらも定数）
fn lambert_colors(m: &Material) -> Option<(V3, V3)> {
    let Input::Const(c) = m.base_color else { return None };
    let zero = |i: &Input| matches!(i, Input::Const(v) if v[0] == 0.0);
    let plain = m.leaves.is_empty()
        && m.prog.is_none()
        && m.normal.is_none()
        && m.normal_map < 0
        && zero(&m.metallic)
        && zero(&m.transmission)
        && matches!(m.alpha, Input::Const(v) if v[0] >= 1.0)
        && m.specular_level == 0.0
        && m.coat_weight == 0.0
        && m.sheen_weight <= 1e-5
        && m.sss.weight == 0.0
        && m.emission_strength == 0.0
        && m.diffuse_roughness == 0.0
        && m.thin_film_thickness <= 0.0
        && m.bsdf_flags & !BSDF_TRANSLUCENT == 0
        && m.volume.is_none()
        && m.disp.is_none();
    if !plain {
        return None;
    }
    let c = [c[0], c[1], c[2]];
    Some(if m.bsdf_flags & BSDF_TRANSLUCENT != 0 { ([0.0; 3], c) } else { (c, m.diffuse_transmission) })
}

/// Mix Shader の拡散と拡散透過（Translucent）を 1 つの BSDF にまとめる（段階 31）。どちらにも拡散透過がなければ None
fn merge_lambert(a: &Material, b: &Material, fac: f32) -> Option<Material> {
    let (ra, ta) = lambert_colors(a)?;
    let (rb, tb) = lambert_colors(b)?;
    if ta == [0.0; 3] && tb == [0.0; 3] {
        return None;
    }
    let l = |x: V3, y: V3| -> V3 { std::array::from_fn(|i| x[i] * (1.0 - fac) + y[i] * fac) };
    let mut r = a.clone();
    r.base_color = Input::rgb(l(ra, rb));
    r.diffuse_transmission = l(ta, tb);
    r.bsdf_flags = 0;
    Some(r)
}

/// 入力に定数を掛ける
fn scale_input(cx: &mut Cx, i: Input, k: f32) -> Input {
    match i {
        Input::Const(v) => Input::c(v[0] * k),
        _ => {
            let o = input_opd(cx, i);
            let kk = cx.b.kf(k);
            Input::Reg(cx.math(2, o, kk))
        }
    }
}

fn has_prog_inputs(m: &Material) -> bool {
    [m.base_color, m.metallic, m.roughness, m.alpha, m.transmission, m.emission_color, m.anisotropic, m.aniso_rotation]
        .iter()
        .any(|i| matches!(i, Input::Reg(_)))
        || m.normal.is_some()
        || m.tangent.is_some()
        || m.leaves.iter().any(|l| matches!(l.weight, Input::Reg(_)) || has_prog_inputs(&l.m))
}

/// 場所で変わってよい入力（UV で読む画像もプログラムの値にする）
fn eval_input_prog<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>, sock: &str, default: f32) -> Input {
    match eval_input(cx, fr, node, sock, [default; 4]) {
        Input::Tex(t) => Input::Reg(cx.image_uv(t.tex, t.channel)),
        i => i,
    }
}

/// 異方性・接線の回転・接線を読む。接線が未接続なら Cycles と同じく Geometry の Tangent（Generated の Z 軸まわり）
fn read_aniso<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>, m: &mut Material, aniso: &str, rot: &str, signed: bool) {
    m.anisotropic = eval_input_prog(cx, fr, node, aniso, 0.0);
    m.aniso_rotation = eval_input_prog(cx, fr, node, rot, 0.0);
    if let Input::Const(v) = m.anisotropic {
        let off = if signed { v[0].abs() <= 1e-4 } else { v[0] <= 0.0 };
        if off {
            return;
        }
    }
    m.tangent = Some(if cx.linked(fr, node, "Tangent") {
        cx.inp(fr, node, "Tangent", Ty::V)
    } else {
        cx.b.emit_op(nodes::OP_GEOM, 2, &[])
    });
}

/// 微小面分布（custom1: 0 Beckmann, 2 GGX, 3 Ashikhmin-Shirley, 4 Multiscatter GGX）のフラグ
fn distribution_flags(cx: &mut Cx, node: &View, what: &str) -> u32 {
    match node.i32_or("custom1", 4) {
        4 => 0,
        2 => BSDF_NO_MS,
        d => {
            let name = if d == 0 { "Beckmann" } else { "Ashikhmin-Shirley" };
            cx.warn(format!("{} の {} は未対応です（GGX で描きます）", what, name));
            BSDF_NO_MS
        }
    }
}

/// 係数 f（オペランド）でマテリアルを混ぜる。場所で変わる入力は命令で、数値のパラメータは平均で
fn lerp_prog(cx: &mut Cx, a: &Material, b: &Material, f: u32) -> Material {
    let mut r = Material::lerp(a, b, 0.5);
    let differs = |x: f32, y: f32| (x - y).abs() > 1e-6;
    if differs(a.ior, b.ior)
        || differs(a.specular_level, b.specular_level)
        || differs(a.coat_weight, b.coat_weight)
        || differs(a.coat_roughness, b.coat_roughness)
        || differs(a.sheen_weight, b.sheen_weight)
    {
        cx.warn("場所で変わる係数の Mix Shader では、IOR・スペキュラー・コートなどの数値は平均で近似します".into());
    }
    let mix = |cx: &mut Cx, x: Input, y: Input| -> Input {
        if let (Input::Const(p), Input::Const(q)) = (x, y) {
            if p == q {
                return x;
            }
        }
        let ox = input_opd(cx, x);
        let oy = input_opd(cx, y);
        Input::Reg(cx.lerp(f, ox, oy))
    };
    r.base_color = mix(cx, a.base_color, b.base_color);
    r.metallic = mix(cx, a.metallic, b.metallic);
    r.roughness = mix(cx, a.roughness, b.roughness);
    r.alpha = mix(cx, a.alpha, b.alpha);
    r.transmission = mix(cx, a.transmission, b.transmission);
    r.anisotropic = mix(cx, a.anisotropic, b.anisotropic);
    r.aniso_rotation = mix(cx, a.aniso_rotation, b.aniso_rotation);
    if a.emission_strength > 0.0 || b.emission_strength > 0.0 {
        let ea = emission_opd(cx, a);
        let eb = emission_opd(cx, b);
        r.emission_color = Input::Reg(cx.lerp(f, ea, eb));
        r.emission_strength = 1.0;
        r.emission_temp = mixed_temp(a, b);
    }
    if a.normal.is_some() || b.normal.is_some() || a.normal_map >= 0 || b.normal_map >= 0 {
        let na = normal_opd(cx, a);
        let nb = normal_opd(cx, b);
        r.normal = Some(cx.lerp(f, na, nb));
        r.normal_map = -1;
    }
    r
}

/// 足し合わせの係数（定数か、ノードプログラムのオペランド）
#[derive(Clone, Copy)]
enum Fac {
    C(f32),
    Op(u32),
}

/// 光を返さない BSDF（Emission・Holdout の BSDF 側や未接続の入力）。足し合わせる BSDF にしない
fn is_black_bsdf(m: &Material) -> bool {
    m.leaves.is_empty()
        && is_black(m)
        && matches!(m.metallic, Input::Const(v) if v[0] == 0.0)
        && matches!(m.transmission, Input::Const(v) if v[0] == 0.0)
        && m.coat_weight <= 0.0
        && m.sheen_weight <= 1e-5
        && m.sss.weight <= 0.0
}

/// 足し合わせる BSDF の並び。葉があればそれ、なければ自分自身（重みはアルファ）。黒い BSDF は入れない
fn take_leaves(cx: &mut Cx, m: &Material) -> Vec<Leaf> {
    if !m.leaves.is_empty() {
        return m.leaves.clone();
    }
    if is_black_bsdf(m) {
        return Vec::new();
    }
    let weight = match m.alpha {
        Input::Tex(_) => Input::Reg(input_opd(cx, m.alpha)),
        w => w,
    };
    let mut leaf = m.clone();
    leaf.alpha = Input::c(1.0);
    leaf.emission_color = Input::rgb([0.0; 3]);
    leaf.emission_strength = 0.0;
    leaf.volume = None;
    leaf.volume_only = false;
    vec![Leaf { weight, m: leaf }]
}

/// 葉の重みに係数を掛ける
fn scale_leaves(cx: &mut Cx, leaves: &mut [Leaf], f: Fac) {
    for l in leaves.iter_mut() {
        l.weight = match (f, l.weight) {
            (Fac::C(k), Input::Const(v)) => Input::c(v[0] * k),
            (Fac::C(k), w) => scale_input(cx, w, k),
            (Fac::Op(o), w) => {
                let wo = input_opd(cx, w);
                Input::Reg(cx.math(2, wo, o))
            }
        };
    }
}

/// 葉を持つマテリアル自身の BSDF の値は使わないので、プログラムの値やテクスチャを読まないようにする
fn strip_bsdf(m: &mut Material) {
    let k = |i: Input| if matches!(i, Input::Const(_)) { i } else { Input::c(0.5) };
    m.base_color = if matches!(m.base_color, Input::Const(_)) { m.base_color } else { Input::rgb([0.5; 3]) };
    m.metallic = k(m.metallic);
    m.roughness = k(m.roughness);
    m.transmission = k(m.transmission);
    m.anisotropic = Input::c(0.0);
    m.aniso_rotation = Input::c(0.0);
    m.normal = None;
    m.normal_map = -1;
    m.tangent = None;
}

/// Mix Shader: 両側の BSDF を (1 − f) と f の重みで足し合わせる。発光・アルファは混ぜる。葉が多すぎれば None
fn mix_leaves(cx: &mut Cx, a: &Material, b: &Material, f: Fac) -> Option<Material> {
    let mut la = take_leaves(cx, a);
    let mut lb = take_leaves(cx, b);
    if la.len() + lb.len() > MAX_LEAVES {
        cx.warn(format!("Mix Shader で足す BSDF が {} 個を超えるので、パラメータを混ぜて近似します", MAX_LEAVES));
        return None;
    }
    let consts = |m: &Material| matches!(m.alpha, Input::Const(_)) && matches!(m.emission_color, Input::Const(_));
    let mut r = match f {
        Fac::C(t) if consts(a) && consts(b) => {
            scale_leaves(cx, &mut la, Fac::C(1.0 - t));
            scale_leaves(cx, &mut lb, Fac::C(t));
            Material::lerp(a, b, t)
        }
        _ => {
            // 場所で変わるアルファ・発光は命令で混ぜる（Material::lerp は片側を選んでしまう）
            let (o, inv) = match f {
                Fac::C(t) => (cx.b.kf(t), cx.b.kf(1.0 - t)),
                Fac::Op(o) => {
                    let one = cx.b.kf(1.0);
                    (o, cx.math(1, one, o))
                }
            };
            scale_leaves(cx, &mut la, Fac::Op(inv));
            scale_leaves(cx, &mut lb, Fac::Op(o));
            let mut r = Material::lerp(a, b, 0.5);
            if !matches!((a.alpha, b.alpha), (Input::Const(x), Input::Const(y)) if x == y) {
                let x = input_opd(cx, a.alpha);
                let y = input_opd(cx, b.alpha);
                r.alpha = Input::Reg(cx.lerp(o, x, y));
            }
            if a.emission_strength > 0.0 || b.emission_strength > 0.0 {
                let ea = emission_opd(cx, a);
                let eb = emission_opd(cx, b);
                r.emission_color = Input::Reg(cx.lerp(o, ea, eb));
                r.emission_strength = 1.0;
            }
            r
        }
    };
    strip_bsdf(&mut r);
    la.extend(lb);
    r.leaves = la;
    Some(r)
}

fn is_black(m: &Material) -> bool {
    matches!(m.base_color, Input::Const(c) if c[0] + c[1] + c[2] < 1e-6) && m.specular_level == 0.0
}

fn shader_is<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>, sock: &str, idname: &str) -> bool {
    match cx.resolve(fr, node, sock) {
        Src::Out(_, n, _) => node_idname(&n) == idname,
        Src::Default(..) => false,
    }
}

fn read_material<'a>(ld: &mut Loader<'a>, ma: &View<'a>) -> Material {
    let mut m = read_material_nodes(ld, ma);
    // Emission Sampling（Cycles の設定。既定は Auto）
    let props = cycles_props(ma);
    if let Some(v) = props.get("emission_sampling") {
        m.emission_sampling = (*v as i64).clamp(0, 4) as u8;
    }
    // Bump Map Correction（足し合わせる BSDF の葉にも同じ値を入れる）
    if let Some(v) = props.get("use_bump_map_correction") {
        m.bump_correction = *v != 0.0;
        for l in &mut m.leaves {
            l.m.bump_correction = m.bump_correction;
        }
    }
    // 和紙（段階 33。アドオンの設定。足し合わせる BSDF の葉にも同じ値を入れ、拡散透過のある葉だけに効く）
    if let Some(w) = read_washi(ma) {
        m.washi = Some(w);
        for l in &mut m.leaves {
            l.m.washi = Some(w);
        }
    }
    // い草（段階 34。アドオンの設定。葉にも同じ値を入れる）
    if let Some(g) = read_igusa(ma) {
        m.igusa = Some(g);
        for l in &mut m.leaves {
            l.m.igusa = Some(g);
        }
    }
    // 唐紙（段階 38。アドオンの設定。葉にも同じ値を入れる）
    if let Some(g) = read_karakami(ma) {
        m.karakami = Some(g);
        for l in &mut m.leaves {
            l.m.karakami = Some(g);
        }
        if !karakami_ok(&m) && !m.leaves.iter().any(|l| karakami_ok(&l.m)) {
            ld.warn(format!("マテリアル「{}」: 唐紙は、透過・サブサーフェス・コート・い草のない不透明な面だけで使えます（雲母を載せずに描きます）", m.name));
        }
    }
    // 磨いた板と土壁（段階 40。アドオンの設定。葉にも同じ値を入れる）
    (m.ita, m.tsuchi) = (read_ita(ma), read_tsuchi(ma));
    if m.ita.is_some() || m.tsuchi.is_some() {
        let (ita, tsuchi) = (m.ita, m.tsuchi);
        for l in &mut m.leaves {
            (l.m.ita, l.m.tsuchi) = (ita, tsuchi);
        }
        if !ita_ok(&m) && !m.leaves.iter().any(|l| ita_ok(&l.m)) {
            let name = if ita.is_some() { "磨いた板" } else { "土壁" };
            ld.warn(format!("マテリアル「{}」: {name}は、透過・サブサーフェス・コート・い草・唐紙のない不透明な面だけで使えます（ふつうの面として描きます）", m.name));
        }
    }
    // 箔（段階 41。アドオンの設定。葉にも同じ値を入れる）
    m.haku = read_haku(ma);
    if m.haku.is_some() {
        for l in &mut m.leaves {
            l.m.haku = m.haku;
        }
        if !haku_ok(&m) && !m.leaves.iter().any(|l| haku_ok(&l.m)) {
            ld.warn(format!("マテリアル「{}」: 箔は、透過・サブサーフェス・コート・い草・唐紙・磨いた板・土壁のない不透明な面だけで使えます（下地だけを描きます）", m.name));
        }
    }
    // 濡れ（段階 42。アドオンの設定。葉にも同じ値を入れる）
    m.nure = read_nure(ma);
    if m.nure.is_some() {
        for l in &mut m.leaves {
            l.m.nure = m.nure;
        }
        if !nure_ok(&m) && !m.leaves.iter().any(|l| nure_ok(&l.m)) {
            ld.warn(format!("マテリアル「{}」: 濡れは、透過・サブサーフェス・コート・い草・唐紙・磨いた板・土壁・箔のない不透明な面だけで使えます（乾いた面として描きます）", m.name));
        }
    }
    // 螺鈿の貝（段階 45。アドオンの設定。葉にも同じ値を入れる）
    m.raden = read_raden(ma);
    if m.raden.is_some() {
        for l in &mut m.leaves {
            l.m.raden = m.raden;
        }
        if !raden_ok(&m) && !m.leaves.iter().any(|l| raden_ok(&l.m)) {
            ld.warn(format!("マテリアル「{}」: 螺鈿は、透過・サブサーフェス・コート・い草・唐紙・磨いた板・土壁・箔のない不透明な面だけで使えます（下地だけを描きます）", m.name));
        }
    }
    // 透き漆と蒔絵（段階 46。アドオンの設定。葉にも同じ値を入れる）
    m.urushi = read_urushi(ma);
    if m.urushi.is_some() {
        for l in &mut m.leaves {
            l.m.urushi = m.urushi;
        }
        if !urushi_ok(&m) && !m.leaves.iter().any(|l| urushi_ok(&l.m)) {
            ld.warn(format!("マテリアル「{}」: 漆は、透過・サブサーフェス・コート・い草・唐紙・磨いた板・土壁・箔・螺鈿のない不透明な面だけで使えます（下地だけを描きます）", m.name));
        }
    }
    // 釉薬（段階 47。アドオンの設定。葉にも同じ値を入れる）
    m.yu = read_yu(ma);
    if m.yu.is_some() {
        for l in &mut m.leaves {
            l.m.yu = m.yu;
        }
        if !yu_ok(&m) && !m.leaves.iter().any(|l| yu_ok(&l.m)) {
            ld.warn(format!("マテリアル「{}」: 釉薬は、透過・サブサーフェス・コート・い草・唐紙・磨いた板・土壁・箔・螺鈿・漆のない不透明な面だけで使えます（素地だけを描きます）", m.name));
        }
    }
    // 織物（段階 49。アドオンの設定。葉にも同じ値を入れる）
    m.ori = read_ori(ma);
    if m.ori.is_some() {
        for l in &mut m.leaves {
            l.m.ori = m.ori;
        }
        if !ori_ok(&m) && !m.leaves.iter().any(|l| ori_ok(&l.m)) {
            ld.warn(format!("マテリアル「{}」: 織物は、透過・サブサーフェス・コート・い草・唐紙・磨いた板・土壁・箔・螺鈿・漆・釉薬のない不透明な面だけで使えます（ふつうの面として描きます）", m.name));
        }
    }
    // 葉（段階 54。アドオンの設定。Mix の葉にも同じ値を入れる）
    m.ha = read_ha(ma);
    for l in &mut m.leaves {
        l.m.ha = m.ha;
    }
    // 蛍の光（段階 56。アドオンの設定）: 発光のスペクトルを蛍の光にする
    m.hotaru = read_hotaru(ma);
    // 花火の色（段階 58。アドオンの設定 hanabi_iro）
    m.hanabi = if m.hotaru { 0 } else { read_hanabi(ma) };
    // 灯のスペクトル（段階 73。アドオンの設定 akari）
    m.akari = if m.hotaru || m.hanabi > 0 { 0 } else { read_akari(ma) };
    for l in &mut m.leaves {
        l.m.hotaru = m.hotaru;
        l.m.hanabi = m.hanabi;
        l.m.akari = m.akari;
    }
    // 花びら（段階 55）: 葉の設定があれば、そちらを使う
    m.hana = if m.ha.is_none() { read_hana(ma) } else { None };
    for l in &mut m.leaves {
        l.m.hana = m.hana;
    }
    if (m.ha.is_some() || m.hana.is_some()) && !ha_ok(&m) {
        ld.warn(format!("マテリアル「{}」: 葉と花びらは、和紙・い草・唐紙・磨いた板・土壁・箔・濡れ・螺鈿・漆・釉薬・織物とは一緒に使えません（葉の設定を使わずに描きます）", m.name));
    }
    // 雪（段階 53。アドオンの設定。葉にも同じ値を入れる）
    m.yuki = read_yuki(ma);
    for l in &mut m.leaves {
        l.m.yuki = m.yuki;
    }
    // 分光反射率の形（段階 35。アドオンの設定。葉にも同じ値を入れる）
    m.spec_shape = read_spec_shape(ma);
    for l in &mut m.leaves {
        l.m.spec_shape = m.spec_shape;
    }
    m
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から分光反射率の形を読む（段階 35）。なければ 0
/// 蛍の光（段階 56）: アドオンの設定 use_hotaru
fn read_hotaru(ma: &View) -> bool {
    let Some(g) = idprop_group(ma, "blendrt") else { return false };
    idprop_children(&g).iter().find(|p| p.string("name").as_deref() == Some("use_hotaru")).and_then(idprop_number).is_some_and(|v| v != 0.0)
}

/// 花火の色（段階 58）: アドオンの設定 hanabi_iro（0 = なし、1〜6）
fn read_hanabi(ma: &View) -> u32 {
    let Some(g) = idprop_group(ma, "blendrt") else { return 0 };
    let v = idprop_children(&g).iter().find(|p| p.string("name").as_deref() == Some("hanabi_iro")).and_then(idprop_number).unwrap_or(0.0);
    if (1.0..=6.0).contains(&v) {
        v as u32
    } else {
        0
    }
}

fn read_spec_shape(ma: &View) -> u32 {
    let Some(g) = idprop_group(ma, "blendrt") else { return 0 };
    idprop_children(&g)
        .iter()
        .find(|p| p.string("name").as_deref() == Some("spec_shape"))
        .and_then(idprop_number)
        .map_or(0, |v| (v as i64).clamp(0, SPEC_SHAPES as i64) as u32)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）からい草を読む（段階 34）。use_igusa が入っていなければ None
fn read_igusa(ma: &View) -> Option<Igusa> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Igusa::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        match p.string("name").as_deref() {
            Some("use_igusa") => on = v != 0.0,
            Some("igusa_dir") => w.dir = (v as i64).clamp(0, 2) as u32,
            Some("igusa_diameter") => w.diameter = v as f32,
            Some("igusa_me") => w.me = v as f32,
            Some("igusa_depth") => w.depth = v as f32,
            Some("igusa_var") => w.var = v as f32,
            Some("igusa_yure") => w.yure = v as f32,
            _ => {}
        }
    }
    w.diameter = w.diameter.max(1e-5);
    w.me = w.me.max(1e-4);
    w.depth = w.depth.clamp(0.0, 1.0);
    w.var = w.var.clamp(0.0, 1.0);
    w.yure = w.yure.clamp(0.0, 3.0);
    on.then_some(w)
}

/// 唐紙（段階 38）の雲母を載せられる BSDF か
pub fn karakami_ok(m: &Material) -> bool {
    m.igusa.is_none()
        && m.bsdf_flags & (BSDF_TRANSLUCENT | BSDF_REFR_ONLY) == 0
        && m.diffuse_transmission.iter().all(|&v| v <= 0.0)
        && matches!(m.transmission, Input::Const(_))
        && m.transmission.scalar() <= 0.0
        && (m.sss.method == 0 || m.sss.weight <= 0.0)
        && m.coat_weight <= 0.0
}

/// 磨いた板・土壁（段階 40）を使える BSDF か（唐紙と同じ条件で、唐紙でないもの）
pub fn ita_ok(m: &Material) -> bool {
    m.karakami.is_none() && karakami_ok(m)
}

/// 箔（段階 41）を押せる BSDF か（磨いた板・土壁と同じ条件で、そのどちらでもないもの）
pub fn haku_ok(m: &Material) -> bool {
    m.ita.is_none() && m.tsuchi.is_none() && ita_ok(m)
}

/// 螺鈿の貝（段階 45）を使える BSDF か（箔と同じ条件で、箔でないもの）
pub fn raden_ok(m: &Material) -> bool {
    m.haku.is_none() && haku_ok(m)
}

/// 透き漆（段階 46）を使える BSDF か（箔と同じ条件で、箔・螺鈿でないもの）
pub fn urushi_ok(m: &Material) -> bool {
    m.raden.is_none() && raden_ok(m)
}

/// 釉薬（段階 47）を使える BSDF か（箔と同じ条件で、箔・螺鈿・透き漆でないもの）
pub fn yu_ok(m: &Material) -> bool {
    m.urushi.is_none() && urushi_ok(m)
}

/// 織物（段階 49）を使える BSDF か（箔と同じ条件で、箔・螺鈿・透き漆・釉薬でないもの）
pub fn ori_ok(m: &Material) -> bool {
    m.yu.is_none() && yu_ok(m)
}

/// 濡れ（段階 42）を使える BSDF か（箔と同じ条件で、箔・螺鈿・透き漆・釉薬・織物でないもの）
pub fn nure_ok(m: &Material) -> bool {
    m.ori.is_none() && ori_ok(m)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から織物を読む（段階 49）。use_ori が入っていなければ None
fn read_ori(ma: &View) -> Option<Ori> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Ori::default();
    let (mut on, mut same, mut weft) = (false, true, [0.3, 0.05, 0.04]);
    for p in idprop_children(&g) {
        let name = p.string("name");
        if let Some(c) = idprop_rgb(&p) {
            match name.as_deref() {
                Some("ori_weft_color") => weft = c.map(|v| v.max(0.0)),
                Some("ori_color") => w.color = c.map(|v| v.max(0.0)),
                _ => {}
            }
            continue;
        }
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match name.as_deref() {
            Some("use_ori") => on = v != 0.0,
            Some("ori_weft_same") => same = v != 0.0,
            Some("ori_dir") => w.dir = (v as i64).clamp(0, 2) as u32,
            Some("ori_coord") => w.uv = v != 0.0,
            Some("ori_uv_scale") => w.uv_scale = f,
            Some("ori_warp") => w.warp = f,
            Some("ori_weft") => w.weft = f,
            Some("ori_weave") => (w.n, w.step) = [(5, 2), (8, 3), (4, 1), (2, 1), (1, 1)][(v as i64).clamp(0, 4) as usize],
            Some("ori_bend") => w.bend = f,
            Some("ori_round") => w.round = f,
            Some("ori_lustre") => w.lustre = f,
            Some("ori_spread") => w.spread = f,
            Some("ori_thread") => w.thread = (v as i64).clamp(0, 4) as u32,
            Some("ori_pattern") => w.pattern = (v as i64).clamp(1, 7) as u32,
            Some("ori_size") => w.size = f,
            Some("ori_line") => w.line = f,
            Some("ori_foil_spread") => w.foil_spread = f,
            Some("ori_foil_twist") => w.foil_twist = f,
            Some("ori_yure") => w.yure = f,
            Some("ori_hata") => w.hata = f,
            Some("ori_fushi") => w.fushi = f,
            _ => {}
        }
    }
    w.weft_color = (!same).then_some(weft);
    w.uv_scale = w.uv_scale.max(1e-6);
    w.warp = w.warp.max(1e-5);
    w.weft = w.weft.max(1e-5);
    w.bend = w.bend.clamp(0.0, 60f32.to_radians());
    w.round = w.round.clamp(0.0, 60f32.to_radians());
    w.lustre = w.lustre.clamp(0.0, 1.0);
    w.spread = w.spread.clamp(1f32.to_radians(), 40f32.to_radians());
    w.size = w.size.max(1e-4);
    w.line = w.line.clamp(0.0, 1.0);
    w.foil_spread = w.foil_spread.clamp(0.1f32.to_radians(), 30f32.to_radians());
    w.foil_twist = w.foil_twist.clamp(0.0, 45f32.to_radians());
    w.hata = w.hata.clamp(0.0, 3.0);
    w.fushi = w.fushi.clamp(0.0, 3.0);
    w.yure = w.yure.clamp(0.0, 3.0);
    on.then_some(w)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から釉薬を読む（段階 47）。use_yu が入っていなければ None
fn read_yu(ma: &View) -> Option<Yu> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Yu::default();
    let (mut on, mut foot, mut z) = (false, false, 0.01);
    let (mut kama, mut k) = (false, crate::kama::Kama::default());
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_kama") => kama = v != 0.0,
            Some("kama_base") => k.base = (v as i64).clamp(0, crate::kama::BASES.len() as i64 - 1) as u32,
            Some("kama_fe") => k.fe = f.clamp(0.0, 20.0),
            Some("kama_cu") => k.cu = f.clamp(0.0, 10.0),
            Some("kama_co") => k.co = f.clamp(0.0, 5.0),
            Some("kama_temp") => k.temp = f.clamp(1000.0, 1400.0),
            Some("kama_hold") => k.hold = f.clamp(0.0, 200.0),
            Some("kama_cool") => k.cool = f.clamp(1.0, 2000.0),
            Some("kama_flame") => k.flame = f.clamp(-20.0, 10.0),
            Some("kama_dir") => k.dir = f,
            Some("kama_uneven") => k.uneven = f.clamp(0.0, 10.0),
            Some("kama_ash") => k.ash = f.clamp(0.0, 10.0),
            Some("kama_body") => k.body = f.clamp(1.0, 15.0),
            Some("kama_spot") => k.spot = f.clamp(0.0, 3.0),
            Some("kama_spot_size") => k.spot_size = f.clamp(0.1, 50.0),
            Some("kama_film") => k.film = f.clamp(0.0, 1000.0),
            Some("kama_halo") => k.halo = f.clamp(0.0, 50.0),
            Some("kama_core") => k.core = f.clamp(0.0, 1.0),
            Some("kama_wrinkle") => k.wrinkle = f.clamp(100.0, 10000.0),
            Some("kama_depth") => k.depth = f.clamp(0.0, 1000.0),
            Some("use_yu") => on = v != 0.0,
            Some("yu_thick") => w.thick = f,
            Some("yu_edge") => w.edge = f,
            Some("yu_edge_min") => w.edge_min = f,
            Some("yu_mura") => w.mura = f,
            Some("yu_metal") => w.metal = (v as i64).clamp(0, 3) as u32,
            Some("yu_dense") => w.dense = f,
            Some("yu_yellow") => w.yellow = f,
            Some("yu_scatter") => w.scatter = f,
            Some("yu_fine") => w.fine = f,
            Some("yu_crack") => w.crack = f,
            Some("yu_crack_width") => w.crack_width = f,
            Some("yu_stain") => w.stain = f,
            Some("yu_pit") => w.pit = f,
            Some("yu_use_foot") => foot = v != 0.0,
            Some("yu_foot") => z = f,
            Some("yu_wave") => w.wave = f,
            Some("yu_bead") => w.bead = f,
            _ => {}
        }
    }
    w.thick = w.thick.clamp(0.0, 20.0);
    w.edge = w.edge.max(0.0);
    w.edge_min = w.edge_min.clamp(0.0, 1.0);
    w.mura = w.mura.clamp(0.0, 0.5);
    w.dense = w.dense.clamp(0.0, 100.0);
    w.yellow = w.yellow.clamp(0.0, 100.0);
    w.scatter = w.scatter.clamp(0.0, 100.0);
    w.fine = w.fine.clamp(0.0, 1.0);
    w.crack = w.crack.max(0.0);
    w.crack_width = w.crack_width.max(0.0);
    w.stain = w.stain.clamp(0.0, 1.0);
    w.pit = w.pit.clamp(0.0, 1.0);
    w.wave = w.wave.max(0.0);
    w.bead = w.bead.clamp(0.0, 4.0);
    w.foot = foot.then_some(z);
    w.kama = kama.then_some(k);
    on.then_some(w)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から透き漆と蒔絵を読む（段階 46）。use_urushi が入っていなければ None
fn read_urushi(ma: &View) -> Option<Urushi> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Urushi::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_urushi") => on = v != 0.0,
            Some("urushi_thick") => w.thick = f,
            Some("urushi_dense") => w.dense = f,
            Some("urushi_edge") => w.edge = f,
            Some("urushi_edge_min") => w.edge_min = f,
            Some("urushi_mura") => w.mura = f,
            Some("urushi_powder") => w.powder = (v as i64).clamp(0, 2) as u32,
            Some("urushi_metal") => w.metal = (v as i64).clamp(0, 2) as u32,
            Some("urushi_amount") => w.amount = f,
            Some("urushi_size") => w.size = f,
            Some("urushi_tilt") => w.tilt = f,
            Some("urushi_polish") => w.polish = f,
            Some("urushi_kasumi") => w.kasumi = f,
            _ => {}
        }
    }
    w.thick = w.thick.clamp(0.0, 1000.0);
    w.dense = w.dense.clamp(0.0, 10.0);
    w.edge = w.edge.max(0.0);
    w.edge_min = w.edge_min.clamp(0.0, 1.0);
    w.mura = w.mura.clamp(0.0, 0.5);
    // 1 升に置ける粉の数で、覆える割合の上限が決まる
    w.amount = w.amount.clamp(0.0, if w.powder == 2 { 0.8 } else { 0.89 });
    w.size = w.size.max(1e-6);
    w.tilt = w.tilt.clamp(0.0, 0.6);
    w.polish = w.polish.clamp(0.0, 1.0);
    w.kasumi = w.kasumi.clamp(0.0, 1.0);
    on.then_some(w)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から螺鈿の貝を読む（段階 45）。use_raden が入っていなければ None
fn read_raden(ma: &View) -> Option<Raden> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Raden::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_raden") => on = v != 0.0,
            Some("raden_pattern") => w.pattern = (v as i64).clamp(0, 2) as u32,
            Some("raden_period") => w.period = f,
            Some("raden_var") => w.var = f,
            Some("raden_sigma") => w.sigma = f,
            Some("raden_wave") => w.wave = f,
            Some("raden_wave_size") => w.wave_size = f,
            Some("raden_spread") => w.spread = f,
            Some("raden_body") => w.body = f,
            Some("raden_piece") => w.piece = f,
            Some("raden_gap") => w.gap = f,
            Some("raden_amount") => w.amount = f,
            _ => {}
        }
    }
    w.period = w.period.clamp(200.0, 600.0);
    w.var = w.var.clamp(0.0, 0.5);
    w.sigma = w.sigma.clamp(0.01, 0.2);
    w.wave = w.wave.clamp(0.0, 0.4);
    w.wave_size = w.wave_size.max(1e-5);
    w.spread = w.spread.clamp(2e-3, 0.4);
    w.body = w.body.clamp(0.0, 0.95);
    w.piece = w.piece.max(1e-5);
    w.gap = w.gap.clamp(0.0, 0.5 * w.piece);
    w.amount = w.amount.clamp(0.0, 0.6);
    on.then_some(w)
}

/// 葉（段階 54）が使えるか: ほかの素材の設定が 1 つもないこと
pub fn ha_ok(m: &Material) -> bool {
    m.washi.is_none() && m.igusa.is_none() && m.karakami.is_none() && m.ita.is_none() && m.tsuchi.is_none() && m.haku.is_none()
        && m.nure.is_none() && m.raden.is_none() && m.urushi.is_none() && m.yu.is_none() && m.ori.is_none()
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から葉を読む（段階 54）。use_ha が入っていなければ None
fn read_ha(ma: &View) -> Option<Ha> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Ha::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_ha") => on = v != 0.0,
            Some("ha_kind") => w.kind = (v as i64).clamp(0, 2) as u32,
            Some("ha_chl") => w.chl = f,
            Some("ha_car") => w.car = f,
            Some("ha_ant") => w.ant = f,
            Some("ha_turn") => w.turn = f,
            Some("ha_mura") => w.mura = f,
            Some("ha_mura_size") => w.mura_size = f,
            Some("ha_inner") => w.inner = f,
            Some("ha_brown") => w.brown = f,
            Some("ha_layers") => w.layers = f,
            Some("ha_size") => w.size = f,
            _ => {}
        }
    }
    for v in [&mut w.chl, &mut w.car, &mut w.ant] {
        *v = v.clamp(0.0, 200.0);
    }
    for v in [&mut w.turn, &mut w.brown] {
        *v = v.clamp(0.0, 1.0);
    }
    for v in [&mut w.mura, &mut w.inner] {
        *v = v.clamp(0.0, 2.0);
    }
    w.mura_size = w.mura_size.max(1e-3);
    w.layers = w.layers.clamp(1.0, 4.0);
    w.size = w.size.max(1e-3);
    on.then_some(w)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から花びらを読む（段階 55）。use_hana が入っていなければ None
fn read_hana(ma: &View) -> Option<Hana> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Hana::default();
    let (mut on, mut aj, mut al) = (false, false, 1.0f32);
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_hana") => on = v != 0.0,
            Some("use_ajisai") => aj = v != 0.0,
            Some("hana_al") => al = f,
            Some("hana_ant") => w.ant = f,
            Some("hana_ura") => w.ura = f,
            Some("hana_hiraki") => w.hiraki = f,
            Some("hana_moto") => w.moto = f,
            Some("hana_mura") => w.mura = f,
            Some("hana_mura_size") => w.mura_size = f,
            Some("hana_inner") => w.inner = f,
            Some("hana_brown") => w.brown = f,
            Some("hana_thick") => w.thick = f,
            Some("hana_scatter") => w.scatter = f,
            Some("hana_size") => w.size = f,
            _ => {}
        }
    }
    w.ant = w.ant.clamp(0.0, 50.0);
    for v in [&mut w.ura, &mut w.hiraki, &mut w.brown] {
        *v = v.clamp(0.0, 1.0);
    }
    for v in [&mut w.mura, &mut w.inner] {
        *v = v.clamp(0.0, 2.0);
    }
    w.moto = w.moto.clamp(0.0, 10.0);
    w.mura_size = w.mura_size.max(1e-3);
    w.thick = w.thick.clamp(0.01, 2.0);
    w.scatter = w.scatter.clamp(0.0, 100.0);
    w.size = w.size.max(1e-3);
    w.al = if aj { al.clamp(0.0, 1.0) } else { -1.0 };
    on.then_some(w)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から雪を読む（段階 53）。use_yuki が入っていなければ None
fn read_yuki(ma: &View) -> Option<Yuki> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Yuki::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_yuki") => on = v != 0.0,
            Some("yuki_mode") => w.all = v == 0.0,
            Some("yuki_depth") => w.depth = f,
            Some("yuki_density") => w.density = f,
            Some("yuki_grain") => w.grain = f * 1e-3,
            Some("yuki_soot") => w.soot = f,
            Some("yuki_slope") => w.slope = f,
            Some("yuki_mura") => w.mura = f,
            Some("yuki_mura_size") => w.mura_size = f,
            Some("yuki_rough") => w.rough = f,
            Some("yuki_glint") => w.glint = f * 1e-3,
            Some("yuki_soot_map") => w.soot_map = v != 0.0,
            _ => {}
        }
    }
    w.depth = w.depth.max(0.0);
    w.density = w.density.clamp(10.0, 917.0);
    w.grain = w.grain.clamp(2e-5, 5e-3);
    w.soot = w.soot.clamp(0.0, 1e6);
    w.slope = w.slope.clamp(1f32.to_radians(), 89f32.to_radians());
    w.mura = w.mura.clamp(0.0, 2.0);
    w.mura_size = w.mura_size.max(1e-3);
    w.rough = w.rough.clamp(0.0, 45f32.to_radians());
    w.glint = w.glint.clamp(0.0, 0.01);
    (on && w.depth > 0.0).then_some(w)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から濡れを読む（段階 42）。use_nure が入っていなければ None
fn read_nure(ma: &View) -> Option<Nure> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Nure::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_nure") => on = v != 0.0,
            Some("nure_amount") => w.amount = f,
            Some("nure_patch") => w.patch = f,
            Some("nure_soak") => w.soak = f,
            Some("nure_smooth") => w.smooth = f,
            Some("nure_rough") => w.rough = f,
            Some("nure_puddle") => w.puddle = f,
            Some("nure_puddle_size") => w.puddle_size = f,
            _ => {}
        }
    }
    for v in [&mut w.amount, &mut w.soak, &mut w.smooth, &mut w.rough, &mut w.puddle] {
        *v = v.clamp(0.0, 1.0);
    }
    w.patch = w.patch.max(1e-4);
    w.puddle_size = w.puddle_size.max(1e-4);
    on.then_some(w)
}

/// ワールドのアドオンの設定から雨を読む（段階 42）。use_rain が入っていなければ None。time は秒
/// 光柱（段階 74）: ワールドのアドオンの設定 use_kouchu と kouchu_*
fn read_kouchu(w: &View) -> Option<Kouchu> {
    let g = idprop_group(w, "blendrt")?;
    let mut k = Kouchu::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_kouchu") => on = v != 0.0,
            // 設定は 1/km
            Some("kouchu_density") => k.density = (f * 1e-3).max(0.0),
            Some("kouchu_tilt") => k.tilt = f.to_radians().clamp(0.05f32.to_radians(), 20f32.to_radians()),
            Some("kouchu_bottom") => k.bottom = f,
            Some("kouchu_top") => k.top = f,
            Some("kouchu_range") => k.range = f.max(1.0),
            Some("kouchu_cover") => k.cover = f.clamp(0.02, 1.0),
            Some("kouchu_patch") => k.patch = f.max(1.0),
            Some("kouchu_kira") => k.kira = (f * 1e-3).max(0.0),
            // 設定は mm
            Some("kouchu_kira_size") => k.kira_size = (f * 1e-3).clamp(2e-5, 5e-3),
            Some("kouchu_kira_range") => k.kira_range = f.max(2.0),
            Some("kouchu_halo") => k.halo = v != 0.0,
            Some("kouchu_thick") => k.thick = f.clamp(0.02, 1.0),
            Some("kouchu_ext") => k.ext = v != 0.0,
            _ => {}
        }
    }
    k.top = k.top.max(k.bottom);
    (on && (k.density > 0.0 || k.kira > 0.0) && k.top > k.bottom).then_some(k)
}

/// 空気の澄み具合（段階 77）: ワールドのアドオンの設定 use_kuuki と kuuki_*
fn read_kuuki(w: &View, time: f32) -> Option<Kuuki> {
    let g = idprop_group(w, "blendrt")?;
    let mut k = Kuuki { time, ..Default::default() };
    let mut on = false;
    let (mut kiri_on, mut kiri_vis) = (false, 200.0f32);
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_kuuki") => on = v != 0.0,
            Some("kuuki_temp") => k.temp = f.clamp(-60.0, 50.0),
            // 設定は %
            Some("kuuki_humidity") => k.humidity = (f * 0.01).clamp(0.0, 1.0),
            // 設定は km
            Some("kuuki_vis") => k.vis_dry = (f * 1000.0).clamp(100.0, 300_000.0),
            Some("kuuki_top") => k.top = f,
            Some("kuuki_radius") => k.radius = (f * 1000.0).max(10.0),
            Some("use_kiri") => kiri_on = v != 0.0,
            Some("kiri_vis") => kiri_vis = f.clamp(5.0, 10_000.0),
            Some("kiri_top") => k.kiri[1] = f,
            Some("kiri_soft") => k.kiri[2] = f.max(0.0),
            Some("kiri_size") => k.kiri[3] = f.clamp(2.0, 60.0),
            Some("kiri_spread") => k.kiri[4] = f.clamp(0.02, 0.3),
            Some("kiri_mura") => k.mura = f.clamp(0.0, 1.0),
            Some("kiri_mura_size") => k.mura_size = f.clamp(0.5, 5000.0),
            Some("kiri_wind") => k.wind = f.max(0.0),
            Some("kiri_wind_dir") => k.wind_dir = f,
            _ => {}
        }
    }
    if kiri_on {
        k.kiri[0] = kiri_vis;
    }
    on.then_some(k)
}

fn read_rain(w: &View, time: f32) -> Option<crate::ame::Rain> {
    let g = idprop_group(w, "blendrt")?;
    let mut r = crate::ame::Rain { time, ..Default::default() };
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        match p.string("name").as_deref() {
            Some("use_rain") => on = v != 0.0,
            Some("rain_rate") => r.rate = (v as f32).clamp(0.0, 300.0),
            Some("rain_drop") => r.drop = (v as f32).clamp(0.2, 8.0),
            Some("rain_height") => r.height = (v as f32).max(0.0),
            _ => {}
        }
    }
    on.then_some(r)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から箔を読む（段階 41）。use_haku が入っていなければ None
fn read_haku(ma: &View) -> Option<Haku> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Haku::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_haku") => on = v != 0.0,
            Some("haku_metal") => w.metal = (v as i64).clamp(0, 2) as u32,
            Some("haku_pattern") => w.pattern = (v as i64).clamp(0, 1) as u32,
            Some("haku_size") => w.size = f,
            Some("haku_ashi") => w.ashi = f,
            Some("haku_spread") => w.spread = f,
            Some("haku_wrinkle") => w.wrinkle = f,
            Some("haku_mura") => w.mura = f,
            Some("haku_wear") => w.wear = f,
            Some("haku_amount") => w.amount = f,
            Some("haku_piece") => w.piece = f,
            Some("haku_noge") => w.noge = f,
            Some("haku_kasumi") => w.kasumi = f,
            _ => {}
        }
    }
    w.size = w.size.max(1e-4);
    w.ashi = w.ashi.clamp(0.0, 0.4 * w.size);
    w.spread = w.spread.clamp(1e-3, 0.6);
    w.wrinkle = w.wrinkle.clamp(0.0, 0.5);
    w.mura = w.mura.clamp(0.0, 1.0);
    w.wear = w.wear.clamp(0.0, 0.95);
    w.amount = w.amount.clamp(0.0, 0.95);
    w.piece = w.piece.max(1e-5);
    w.noge = w.noge.clamp(0.0, 1.0);
    w.kasumi = w.kasumi.clamp(0.0, 1.0);
    on.then_some(w)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から磨いた板を読む（段階 40）。use_ita が入っていなければ None
fn read_ita(ma: &View) -> Option<Ita> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Ita::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_ita") => on = v != 0.0,
            Some("ita_dir") => w.dir = (v as i64).clamp(0, 2) as u32,
            Some("ita_width") => w.width = f,
            Some("ita_length") => w.length = f,
            Some("ita_ring") => w.ring = f,
            Some("ita_contrast") => w.contrast = f,
            Some("ita_fiber") => w.fiber = f,
            Some("ita_spread") => w.spread = f,
            Some("ita_figure") => w.figure = f,
            Some("ita_polish") => w.polish = f,
            Some("ita_path") => w.path = f,
            Some("ita_mura") => w.mura = f,
            Some("ita_warp") => w.warp = f,
            Some("ita_yase") => w.yase = f,
            Some("ita_bleach") => w.bleach = f,
            Some("ita_dirt") => w.dirt = f,
            Some("ita_knots") => w.knots = f,
            Some("ita_gap") => w.gap = f,
            Some("ita_ame") => w.ame = f,
            Some("ita_ame_top") => w.ame_top = f,
            Some("ita_ame_fade") => w.ame_fade = f,
            Some("ita_ware") => w.ware = f,
            _ => {}
        }
    }
    w.width = w.width.max(0.0);
    w.length = w.length.max(0.0);
    w.ring = w.ring.max(1e-5);
    w.contrast = w.contrast.clamp(0.0, 2.0);
    w.fiber = w.fiber.clamp(0.0, 1.0);
    w.spread = w.spread.clamp(0.02, 0.6);
    w.figure = w.figure.clamp(0.0, 0.5);
    w.polish = w.polish.clamp(0.0, 1.0);
    w.path = w.path.max(0.0);
    w.mura = w.mura.clamp(0.0, 1.0);
    w.warp = w.warp.clamp(0.0, 0.2);
    w.yase = w.yase.clamp(0.0, 0.002);
    w.bleach = w.bleach.clamp(0.0, 1.0);
    w.dirt = w.dirt.clamp(0.0, 1.0);
    w.knots = w.knots.clamp(0.0, 50.0);
    w.gap = w.gap.clamp(0.0, 0.01);
    w.ame = w.ame.clamp(0.0, 1.0);
    w.ame_fade = w.ame_fade.max(0.01);
    w.ware = w.ware.clamp(0.0, 20.0);
    on.then_some(w)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から土壁を読む（段階 40）。use_tsuchi が入っていなければ None
fn read_tsuchi(ma: &View) -> Option<Tsuchi> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Tsuchi::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        let f = v as f32;
        match p.string("name").as_deref() {
            Some("use_tsuchi") => on = v != 0.0,
            Some("tsuchi_grain") => w.grain = f,
            Some("tsuchi_relief") => w.relief = f,
            Some("tsuchi_trowel") => w.trowel = f,
            Some("tsuchi_mura") => w.mura = f,
            Some("tsuchi_straw") => w.straw = f,
            Some("tsuchi_straw_size") => w.straw_size = f,
            _ => {}
        }
    }
    w.grain = w.grain.max(1e-5);
    w.relief = w.relief.clamp(0.0, 0.8);
    w.trowel = w.trowel.clamp(0.0, 0.3);
    w.mura = w.mura.clamp(0.0, 2.0);
    w.straw = w.straw.clamp(0.0, 1.0);
    w.straw_size = w.straw_size.max(1e-4);
    on.then_some(w)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から唐紙を読む（段階 38）。use_karakami が入っていなければ None
fn read_karakami(ma: &View) -> Option<Karakami> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Karakami::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        match p.string("name").as_deref() {
            Some("use_karakami") => on = v != 0.0,
            Some("karakami_pattern") => w.pattern = (v as i64).clamp(0, 1) as u32,
            Some("karakami_size") => w.size = v as f32,
            Some("karakami_pitch") => w.pitch = v as f32,
            Some("karakami_amount") => w.amount = v as f32,
            Some("karakami_spread") => w.spread = v as f32,
            Some("karakami_flake") => w.flake = v as f32,
            Some("karakami_mura") => w.mura = v as f32,
            _ => {}
        }
    }
    w.size = w.size.max(1e-4);
    w.pitch = w.pitch.max(w.size);
    w.amount = w.amount.clamp(0.0, 16.0);
    w.spread = w.spread.clamp(0.02, 0.5);
    w.flake = if w.flake > 0.0 { w.flake.max(1e-6) } else { 0.0 };
    w.mura = w.mura.clamp(0.0, 1.0);
    on.then_some(w)
}

/// マテリアルのアドオンの設定（IDProperty "blendrt"）から和紙を読む（段階 33）。use_washi が入っていなければ None
fn read_washi(ma: &View) -> Option<Washi> {
    let g = idprop_group(ma, "blendrt")?;
    let mut w = Washi::default();
    let mut on = false;
    for p in idprop_children(&g) {
        let Some(v) = idprop_number(&p) else { continue };
        match p.string("name").as_deref() {
            Some("use_washi") => on = v != 0.0,
            Some("washi_direct") => w.direct = v as f32,
            Some("washi_spread") => w.spread = v as f32,
            Some("washi_fiber") => w.fiber = v as f32,
            Some("washi_fiber_size") => w.fiber_size = v as f32,
            _ => {}
        }
    }
    w.direct = w.direct.clamp(0.0, 1.0);
    // 広がりはアドオンの角度の値（ラジアン）。小さすぎると float の精度が足りないので 0.05° で止める
    w.spread = w.spread.clamp(0.05f32.to_radians(), 60f32.to_radians());
    w.fiber = w.fiber.max(0.0);
    w.fiber_size = w.fiber_size.max(1e-4);
    on.then_some(w)
}

fn read_material_nodes<'a>(ld: &mut Loader<'a>, ma: &View<'a>) -> Material {
    if let Some(nt) = ma.deref("nodetree") {
        let g = Graph::new(&nt);
        if let Some(out) = g.output_node(&["ShaderNodeOutputMaterial"]) {
            let mut cx = Cx::new(ld, g);
            let has_volume = cx.linked(0, &out, "Volume");
            // displacement_method: 0 バンプのみ, 1 変位のみ, 2 両方。バンプのみと両方は、変位をバンプとしても描く
            // （Cycles の bump_from_displacement）。サーフェスより先に法線を書き換える
            let method = ma.i32_or("displacement_method", 0);
            let disp_n = if cx.linked(0, &out, "Displacement") && cx.linked(0, &out, "Surface") && method != 1 {
                displacement_bump(&mut cx, &out, method == 2)
            } else {
                None
            };
            let mut m = match cx.resolve(0, &out, "Surface") {
                Src::Out(fr, sh, _) => eval_shader(&mut cx, fr, &sh, 0),
                // サーフェス未接続: ボリュームがあれば面は光を通す（Cycles と同じ）。なければ黒
                Src::Default(..) => {
                    let mut b = black_material();
                    b.volume_only = has_volume;
                    b
                }
            };
            if let Some(n) = disp_n {
                // 法線を書き換えていないマテリアルは、変位のバンプの法線を使う（画像のノーマルマップは Cycles と同じく変位より優先）
                if m.normal.is_none() && m.normal_map < 0 && m.leaves.is_empty() {
                    m.normal = Some(n);
                }
                for l in &mut m.leaves {
                    if l.m.normal.is_none() && l.m.normal_map < 0 {
                        l.m.normal = Some(n);
                    }
                }
            }
            finish_program(cx, &mut m, &ma.id_name());
            // 形を動かす変位（段階 25）: 頂点ごとに評価するプログラムを別に作る
            if method == 1 || method == 2 {
                m.disp = read_displacement(ld, &nt, &ma.id_name(), method == 2, &mut m.attrs);
            }
            if has_volume {
                // ボリュームは別のプログラムにする（場所ごとに何度も評価するので、サーフェスの命令を含めない）
                let g2 = Graph::new(&nt);
                if let Some(out2) = g2.output_node(&["ShaderNodeOutputMaterial"]) {
                    let vcx = Cx::new(ld, g2);
                    m.volume = read_volume(vcx, &out2, &ma.id_name());
                }
                if m.volume.is_none() {
                    m.volume_only = false;
                }
            }
            return m;
        }
    }
    // ノードなし（古いファイル）
    let mut m = Material::default();
    m.base_color = Input::rgb([ma.f32_or("r", 0.8), ma.f32_or("g", 0.8), ma.f32_or("b", 0.8)]);
    m.metallic = Input::c(ma.f32_or("metallic", 0.0));
    m.roughness = Input::c(ma.f32_or("roughness", 0.5));
    m
}

/// マテリアル出力の Displacement をバンプにする（Cycles の ShaderGraph::bump_from_displacement）。
/// 3 点（その点・少しずらした 2 点）で変位を法線方向の高さにし、Bump（距離 1、強さ 1）で法線を作って
/// シェーディング法線を書き換える命令を出す。法線のオペランドを返す。
/// undisplaced: 形を動かしたうえでのバンプ（Displacement and Bump）。Cycles の svm_node_enter_bump_eval と同じく、
/// バンプの評価の間は位置（と微分）を動かす前の面のものにする
fn displacement_bump<'a>(cx: &mut Cx<'a, '_>, out: &View<'a>, undisplaced: bool) -> Option<u32> {
    let enter = undisplaced.then(|| cx.b.emit_op(nodes::OP_UNDISP, 1, &[]));
    let mut h = [0u32; 3];
    for (v, hv) in h.iter_mut().enumerate() {
        cx.variant = v as u8;
        let d = cx.inp(0, out, "Displacement", Ty::V);
        let n = cx.shading_normal();
        let z = cx.b.kf(0.0);
        *hv = cx.b.emit_op(nodes::OP_VMATH, 7, &[d, n, z, z]);
    }
    cx.variant = 0;
    if h.iter().all(|&o| cx.b.const_value(o).is_some()) {
        cx.reset_memo();
        return None;
    }
    let nin = cx.shading_normal();
    let one = cx.b.kf(1.0);
    let fw = cx.b.kf(0.1);
    cx.b.flags |= PROG_BUMP;
    let bn = cx.b.emit_op(nodes::OP_BUMP, 0, &[one, one, fw, h[0], h[1], h[2], nin]);
    if let Some(e) = enter {
        // 法線を書き換える前に位置を戻す（命令は出した順に実行される）
        cx.b.keep(e);
        let leave = cx.b.emit_op(nodes::OP_UNDISP, 0, &[bn]);
        cx.b.keep(leave);
    }
    let setn = cx.b.emit_op(nodes::OP_SETN, 0, &[bn]);
    cx.b.keep(setn);
    // サーフェスのノードは書き換えた法線で計算し直す
    cx.reset_memo();
    Some(setn)
}

/// 形を動かす変位のプログラム（段階 25）。マテリアル出力の Displacement を、頂点の位置・法線・UV で評価して
/// 変位のベクトル（ワールド座標）を出す（Cycles の SHADER_EVAL_DISPLACE）。読む属性は attrs に足す
fn read_displacement<'a>(ld: &mut Loader<'a>, nt: &View<'a>, name: &str, both: bool, attrs: &mut Vec<String>) -> Option<DispProg> {
    let g = Graph::new(nt);
    let out = g.output_node(&["ShaderNodeOutputMaterial"])?;
    let mut cx = Cx::new(ld, g);
    if !cx.linked(0, &out, "Displacement") {
        return None;
    }
    let d = cx.inp(0, &out, "Displacement", Ty::V);
    let Cx { ld, b, attrs: da, .. } = cx;
    for a in da {
        if !attrs.contains(&a) {
            attrs.push(a);
        }
    }
    match b.finish(&[d]) {
        Some((prog, phys)) => Some(DispProg { prog, out: nodes::remap(d, &phys), both }),
        None => {
            ld.warn(format!("マテリアル「{name}」の変位のノードが複雑すぎて GPU で評価できません（形を動かしません）"));
            None
        }
    }
}

/// DNA のサブサーフェスの方式（3 Christensen-Burley, 4 旧ランダムウォーク, 5 肌, 6 ランダムウォーク）
/// → 1 ランダムウォーク, 2 肌, 3 Christensen-Burley, 4 旧ランダムウォーク
fn sss_method(v: i32) -> u32 {
    match v {
        3 => 3,
        4 => 4,
        5 => 2,
        _ => 1,
    }
}

/// ボリュームの係数（ノードプログラムのオペランド。定数のこともある）
#[derive(Clone, Copy)]
struct VolC {
    s: u32,
    a: u32,
    e: u32,
    /// 異方性と、混ぜるときの重み（散乱の強さの見積もり）
    g: f32,
    gw: f32,
    /// HG でない位相関数（段階 82）: xyz 係数, w 0 = Draine、1 = Fournier-Forand。xf は散乱のうちその位相関数の割合（g は残りの HG のもの）
    xp: [f32; 4],
    xf: f32,
}

fn vol_zero(cx: &mut Cx) -> VolC {
    let z = cx.b.konst([0.0; 4]);
    VolC { s: z, a: z, e: z, g: 0.0, gw: 0.0, xp: [0.0; 4], xf: 0.0 }
}

/// Mie の位相関数を、水滴の直径 d（µm）から HG と Draine の和で近づける係数（Jendersie・d'Eon 2023。Cycles の phase_mie_fitted_parameters と同じ式）。
/// 返すのは (HG の g, Draine の g, Draine の α, Draine の重み)
pub fn mie_fit(d: f32) -> (f32, f32, f32, f32) {
    let d = d.max(0.0);
    if d <= 0.1 {
        (13.8 * d * d, 1.1456 * d * (9.29044 * d).sin(), 250.0, 0.252977 - 312.983 * d.powf(4.3))
    } else if d < 1.5 {
        let l = d.ln();
        let a = (l - 0.238604) * (l + 1.00667);
        let b = 0.507522 - 0.15677 * l;
        let c = 1.19692 * (a / b).cos() + 1.37932 * l + 0.0625835;
        (0.862 - 0.143 * l * l, 0.379685 * c.cos() + 0.344213, 250.0, 0.146209 * (3.38707 * l + 2.11193).cos() + 0.316072 + 0.0778917 * l)
    } else if d < 5.0 {
        let l = d.ln();
        let t = (5.68947 * (l.ln() - 0.0292149)).cos();
        (0.0604931 * l.ln() + 0.940256, 0.500411 - 0.081287 / (-2.0 * l + l.tan() + 1.27551), 7.30354 * l + 6.31675, 0.026914 * (l - t) + 0.3764)
    } else {
        (
            (-0.0990567 / (d - 1.67154)).exp(),
            (-2.20679 / (d + 3.91029) - 0.428934).exp(),
            (3.62489 - 8.29288 / (d + 5.52825)).exp(),
            (-0.599085 / (d - 0.641583) - 0.665888).exp(),
        )
    }
}

/// Fournier-Forand の係数 (n, ν, (δ180^−ν − 1)/(δ180 − 1))（後方散乱の割合 B と粒の屈折率 n から。Cycles の phase_fournier_forand_coeffs と同じ式）
pub fn ff_coeffs(b: f32, ior: f32) -> [f32; 3] {
    let b = b.abs().min(0.5 - 1e-3) as f64;
    let n = ior.max(1.0 + 1e-3) as f64;
    let delta = |s2: f64| 4.0 * s2 / (3.0 * (n - 1.0) * (n - 1.0));
    let (d90, d180) = (delta(0.5), delta(1.0));
    let v = -(2.0 * b * (d90 - 1.0) + 1.0).ln() / d90.ln();
    [n as f32, v as f32, ((d180.powf(-v) - 1.0) / (d180 - 1.0)) as f32]
}

/// Volume Scatter・Volume Coefficients の位相関数（custom1: 0 HG, 1 Fournier-Forand, 2 Draine, 3 Rayleigh, 4 Mie）を
/// (HG の g, HG でない位相関数の係数, その割合) にする（段階 82）
fn scatter_phase<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>) -> (f32, [f32; 4], f32) {
    // Cycles と同じく、異方性は ±(1 − 10⁻³) までにする
    let clamp_g = |g: f32| g.signum() * g.abs().min(1.0 - 1e-3);
    match node.i32_or("custom1", 0) {
        1 => {
            let ior = eval_float(cx, fr, node, "IOR", 1.33);
            let b = eval_float(cx, fr, node, "Backscatter", 0.1);
            let c = ff_coeffs(b, ior);
            (0.0, [c[0], c[1], c[2], 1.0], 1.0)
        }
        2 => {
            let g = clamp_g(eval_float(cx, fr, node, "Anisotropy", 0.0));
            let alpha = eval_float(cx, fr, node, "Alpha", 0.5);
            if alpha.abs() < 1e-3 { (g, [0.0; 4], 0.0) } else { (0.0, [g, alpha, 0.0, 0.0], 1.0) }
        }
        3 => (0.0, [0.0, 1.0, 0.0, 0.0], 1.0),
        4 => {
            let (gh, gd, alpha, w) = mie_fit(eval_float(cx, fr, node, "Diameter", 20.0));
            (clamp_g(gh), [clamp_g(gd), alpha, 0.0, 0.0], w.clamp(0.0, 1.0))
        }
        _ => (eval_float(cx, fr, node, "Anisotropy", 0.0), [0.0; 4], 0.0),
    }
}

/// 2 つのボリュームの位相関数を、散乱の重み wp・wq で混ぜる（HG でない位相関数は 1 種類まで。違うものが重なれば先のものを使う）
fn mix_phase(cx: &mut Cx, p: &VolC, q: &VolC, wp: f32, wq: f32) -> (f32, [f32; 4], f32) {
    let (hp, hq) = (wp * (1.0 - p.xf), wq * (1.0 - q.xf));
    let g = if hp + hq > 0.0 { (p.g * hp + q.g * hq) / (hp + hq) } else { 0.0 };
    let (xp, xq) = (wp * p.xf, wq * q.xf);
    if xp > 0.0 && xq > 0.0 && p.xp != q.xp {
        cx.warn("違う種類の位相関数（HG でないもの）を混ぜたボリュームは、片方の位相関数で代用します".into());
    }
    let x = if xp > 0.0 { p.xp } else { q.xp };
    (g, x, if wp + wq > 0.0 && xp + xq > 0.0 { (xp + xq) / (wp + wq) } else { 0.0 })
}

/// 散乱の強さの見積もり（異方性を混ぜる重み）
fn vol_weight(cx: &Cx, s: u32) -> f32 {
    match cx.b.const_value(s) {
        Some(v) => (v[0] + v[1] + v[2]).max(0.0) / 3.0,
        None => 1.0,
    }
}

/// 蛍の光（段階 56）の 1 nm あたりの放射輝度の形（シェーダーの wl_hotaru と同じ式。560 nm 付近の山がおよそ 22.6 × 2.2³）
pub fn hotaru_spec(nm: f64) -> f64 {
    let e = 1239.84 / nm;
    let g = |e0: f64| (-0.5 * ((e - e0) / 0.1035).powi(2)).exp();
    (22.6 * g(2.21400) + 9.9 * g(2.03921) + 5.2 * g(1.89578)) * e * e * e
}

/// 蛍の光の明るさを 1（∫ L ȳ dλ = 1）にする倍率（段階 56。planck_scale と同じ範囲と刻み）
pub fn hotaru_scale() -> f32 {
    let y: f64 = (0..69)
        .map(|i| {
            let w = if i == 0 || i == 68 { 2.5 } else { 5.0 };
            w * nodes::CIE_COLOR_MATCH[i][1] as f64 * hotaru_spec(380.0 + 5.0 * i as f64)
        })
        .sum();
    (1.0 / y) as f32
}

/// 明るさ 1 の蛍の光の色（リニアの Rec.709。段階 56）
pub fn hotaru_rgb() -> V3 {
    let k = hotaru_scale() as f64;
    let mut xyz = [0.0f64; 3];
    for i in 0..69 {
        let w = if i == 0 || i == 68 { 2.5 } else { 5.0 };
        let s = w * k * hotaru_spec(380.0 + 5.0 * i as f64);
        for c in 0..3 {
            xyz[c] += s * nodes::CIE_COLOR_MATCH[i][c] as f64;
        }
    }
    std::array::from_fn(|r| (0..3).map(|c| XYZ_TO_REC709[r][c] as f64 * xyz[c]).sum::<f64>() as f32)
}

/// 黒体の光の明るさを 1（∫ L ȳ dλ = 1）にする倍率。L は 560 nm の値を 1 としたプランクの式で、シェーダーの wl_planck に渡す
/// （段階 36）。`blackbody_rec709` も明るさがほぼ 1 なので、RGB で描いた絵と明るさが揃う
pub fn planck_scale(t: f32) -> f32 {
    const C2: f64 = 14387768.8; // hc/k（nm·K）
    let t = t as f64;
    let e0 = (C2 / (560.0 * t)).exp_m1();
    // 380〜720 nm の台形則（5 nm。シェーダーの等色関数の表と同じ範囲と刻み）
    let y: f64 = (0..69)
        .map(|i| {
            let l = 380.0 + 5.0 * i as f64;
            let w = if i == 0 || i == 68 { 2.5 } else { 5.0 };
            w * nodes::CIE_COLOR_MATCH[i][1] as f64 * (560.0 / l).powi(5) * e0 / (C2 / (l * t)).exp_m1()
        })
        .sum();
    (1.0 / y) as f32
}

/// Cycles の svm_math_blackbody_color_rec709（明るさは 1。Blender のライトの色温度も同じ式で、負は 0 にする）。
/// kernel/svm/blackbody.h（BSD-3-Clause, 2009-2010 Sony Pictures Imageworks Inc., et al. / 2011-2022 Blender Foundation）
pub fn blackbody_rec709(t: f32) -> V3 {
    const R: [[f32; 3]; 7] = [
        [1.61919106e+03, -2.05010916e-03, 5.02995757e+00],
        [2.48845471e+03, -1.11330907e-03, 3.22621544e+00],
        [3.34143193e+03, -4.86551192e-04, 1.76486769e+00],
        [4.09461742e+03, -1.27446582e-04, 7.25731635e-01],
        [4.67028036e+03, 2.91258199e-05, 1.26703442e-01],
        [4.59509185e+03, 2.87495649e-05, 1.50345020e-01],
        [3.78717450e+03, 9.35907826e-06, 3.99075871e-01],
    ];
    const G: [[f32; 3]; 7] = [
        [-4.88999748e+02, 6.04330754e-04, -7.55807526e-02],
        [-7.55994277e+02, 3.16730098e-04, 4.78306139e-01],
        [-1.02363977e+03, 1.20223470e-04, 9.36662319e-01],
        [-1.26571316e+03, 4.87340896e-06, 1.27054498e+00],
        [-1.42529332e+03, -4.01150431e-05, 1.43972784e+00],
        [-1.17554822e+03, -2.16378048e-05, 1.30408023e+00],
        [-5.00799571e+02, -4.59832026e-06, 1.09098763e+00],
    ];
    const B: [[f32; 4]; 7] = [
        [5.96945309e-11, -4.85742887e-08, -9.70622247e-05, -4.07936148e-03],
        [2.40430366e-11, 5.55021075e-08, -1.98503712e-04, 2.89312858e-02],
        [-1.40949732e-11, 1.89878968e-07, -3.56632824e-04, 9.10767778e-02],
        [-3.61460868e-11, 2.84822009e-07, -4.93211319e-04, 1.56723440e-01],
        [-1.97075738e-11, 1.75359352e-07, -2.50542825e-04, -2.22783266e-02],
        [-1.61997957e-13, -1.64216008e-08, 3.86216271e-04, -7.38077418e-01],
        [6.72650283e-13, -2.73078809e-08, 4.24098264e-04, -7.52335691e-01],
    ];
    if t >= 12000.0 {
        return [0.8262954810464208, 0.9945080501520986, 1.566307710274283];
    }
    if t < 800.0 {
        return [5.413294490189271, -0.20319390035873933, -0.0822535242887164];
    }
    let i = [965.0, 1167.0, 1449.0, 1902.0, 3315.0, 6365.0].iter().filter(|&&b| t >= b).count();
    let (r, g, b) = (R[i], G[i], B[i]);
    let ti = 1.0 / t;
    [r[0] * ti + r[1] * t + r[2], g[0] * ti + g[1] * t + g[2], ((b[0] * t + b[1]) * t + b[2]) * t + b[3]]
}

/// ボリュームのシェーダーノードを係数にする（Cycles の svm_node_principled_volume などと同じ式）
fn eval_volume<'a>(cx: &mut Cx<'a, '_>, fr: usize, node: &View<'a>, depth: u32) -> Option<VolC> {
    if depth > 8 {
        return None;
    }
    let id = node_idname(node);
    let one = cx.b.konst([1.0; 4]);
    let zero = cx.b.konst([0.0; 4]);
    match id.as_str() {
        "ShaderNodeVolumePrincipled" => {
            let col = cx.inp(fr, node, "Color", Ty::C);
            let d = cx.inp(fr, node, "Density", Ty::F);
            let d = cx.vmath(19, d, zero);
            let absc = cx.inp(fr, node, "Absorption Color", Ty::C);
            let s = cx.vmath(2, col, d);
            // 吸収 = max(1 − 色, 0) × max(1 − √吸収色, 0) × 密度
            let a1 = cx.vmath(1, one, col);
            let a1 = cx.vmath(19, a1, zero);
            let ac = cx.vmath(19, absc, zero);
            let half = cx.b.kf(0.5);
            let sq = cx.vmath(27, ac, half);
            let a2 = cx.vmath(1, one, sq);
            let a2 = cx.vmath(19, a2, zero);
            let a = cx.vmath(2, a1, a2);
            let a = cx.vmath(2, a, d);
            // 発光は密度を掛けない（Cycles と同じ）
            let es = cx.inp(fr, node, "Emission Strength", Ty::F);
            let ec = cx.inp(fr, node, "Emission Color", Ty::C);
            let mut e = cx.vmath(2, ec, es);
            let bi = eval_float(cx, fr, node, "Blackbody Intensity", 0.0);
            if bi > 0.0 {
                let t = eval_float(cx, fr, node, "Temperature", 1000.0).max(0.0);
                let tint = eval_rgb(cx, fr, node, "Blackbody Tint", [1.0; 3]);
                let t4 = t.powi(4);
                let sigma = 5.670373e-8 * 1e-6 / std::f32::consts::PI;
                let k = sigma * (1.0 + (t4 - 1.0) * bi);
                let c = blackbody_rec709(t);
                let bb = cx.b.konst([tint[0] * k * c[0].max(0.0), tint[1] * k * c[1].max(0.0), tint[2] * k * c[2].max(0.0), 0.0]);
                e = cx.vmath(0, e, bb);
            }
            let g = eval_float(cx, fr, node, "Anisotropy", 0.0);
            let gw = vol_weight(cx, s);
            Some(VolC { s, a, e, g, gw, xp: [0.0; 4], xf: 0.0 })
        }
        "ShaderNodeVolumeScatter" => {
            let col = cx.inp(fr, node, "Color", Ty::C);
            let d = cx.inp(fr, node, "Density", Ty::F);
            let d = cx.vmath(19, d, zero);
            let s = cx.vmath(2, col, d);
            let (g, xp, xf) = scatter_phase(cx, fr, node);
            let gw = vol_weight(cx, s);
            Some(VolC { s, a: zero, e: zero, g, gw, xp, xf })
        }
        "ShaderNodeVolumeAbsorption" => {
            let col = cx.inp(fr, node, "Color", Ty::C);
            let d = cx.inp(fr, node, "Density", Ty::F);
            let d = cx.vmath(19, d, zero);
            let a = cx.vmath(1, one, col);
            let a = cx.vmath(2, a, d);
            Some(VolC { s: zero, a, e: zero, g: 0.0, gw: 0.0, xp: [0.0; 4], xf: 0.0 })
        }
        "ShaderNodeVolumeCoefficients" => {
            let s = cx.inp(fr, node, "Scatter Coefficients", Ty::V);
            let a = cx.inp(fr, node, "Absorption Coefficients", Ty::V);
            let e = cx.inp(fr, node, "Emission Coefficients", Ty::V);
            let (g, xp, xf) = scatter_phase(cx, fr, node);
            let gw = vol_weight(cx, s);
            Some(VolC { s, a, e, g, gw, xp, xf })
        }
        "ShaderNodeEmission" => {
            let c = cx.inp(fr, node, "Color", Ty::C);
            let st = cx.inp(fr, node, "Strength", Ty::F);
            let e = cx.vmath(2, c, st);
            Some(VolC { s: zero, a: zero, e, g: 0.0, gw: 0.0, xp: [0.0; 4], xf: 0.0 })
        }
        "ShaderNodeAddShader" => {
            let mut r: Option<VolC> = None;
            for sock in ["Shader", "Shader_001"] {
                let Src::Out(f2, n, _) = cx.resolve(fr, node, sock) else { continue };
                let Some(v) = eval_volume(cx, f2, &n, depth + 1) else { continue };
                r = Some(match r {
                    None => v,
                    Some(p) => {
                        let gw = p.gw + v.gw;
                        let (g, xp, xf) = mix_phase(cx, &p, &v, p.gw, v.gw);
                        VolC { s: cx.vmath(0, p.s, v.s), a: cx.vmath(0, p.a, v.a), e: cx.vmath(0, p.e, v.e), g, gw, xp, xf }
                    }
                });
            }
            r
        }
        "ShaderNodeMixShader" => {
            let fac = cx.inp(fr, node, "Fac", Ty::F);
            let fac = cx.saturate(fac);
            let mut v = [vol_zero(cx), vol_zero(cx)];
            let mut any = false;
            for (k, sock) in ["Shader", "Shader_001"].iter().enumerate() {
                if let Src::Out(f2, n, _) = cx.resolve(fr, node, sock) {
                    if let Some(x) = eval_volume(cx, f2, &n, depth + 1) {
                        v[k] = x;
                        any = true;
                    }
                }
            }
            if !any {
                return None;
            }
            let [p, q] = v;
            let f = cx.b.const_value(fac).map(|c| c[0]);
            let mix = |cx: &mut Cx<'a, '_>, x: u32, y: u32| -> u32 {
                match f {
                    Some(t) => {
                        let kt = cx.b.kf(t);
                        let k1 = cx.b.kf(1.0 - t);
                        let xa = cx.vmath(2, x, k1);
                        let yb = cx.vmath(2, y, kt);
                        cx.vmath(0, xa, yb)
                    }
                    None => cx.lerp(fac, x, y),
                }
            };
            let t = f.unwrap_or(0.5);
            let (wp, wq) = (p.gw * (1.0 - t), q.gw * t);
            let (g, xp, xf) = mix_phase(cx, &p, &q, wp, wq);
            Some(VolC { s: mix(cx, p.s, q.s), a: mix(cx, p.a, q.a), e: mix(cx, p.e, q.e), g, gw: wp + wq, xp, xf })
        }
        other => {
            cx.warn(format!("ボリュームのシェーダー「{}」は未対応です", other));
            None
        }
    }
}

/// マテリアル出力の Volume を読み、場所で変わる係数はプログラムにする
fn read_volume<'a>(mut cx: Cx<'a, '_>, out: &View<'a>, name: &str) -> Option<Volume> {
    let Src::Out(fr, n, _) = cx.resolve(0, out, "Volume") else { return None };
    let v = eval_volume(&mut cx, fr, &n, 0)?;
    let anisotropy = v.g.clamp(-0.999, 0.999);
    // HG でない位相関数: w は割合（Fournier-Forand なら負にする）
    let phase = if v.xf > 0.0 { [v.xp[0], v.xp[1], v.xp[2], if v.xp[3] > 0.5 { -v.xf } else { v.xf }] } else { [0.0; 4] };
    let ops = [v.s, v.a, v.e];
    let consts: Vec<Option<[f32; 4]>> = ops.iter().map(|&o| cx.b.const_value(o)).collect();
    if consts.iter().all(|c| c.is_some()) {
        let c = |i: usize| consts[i].unwrap();
        return Some(Volume {
            scatter: Input::Const(c(0)),
            absorb: Input::Const(c(1)),
            emission: Input::Const(c(2)),
            anisotropy,
            phase,
            prog: None,
        });
    }
    let outs: Vec<u32> = ops.iter().copied().filter(|&o| cx.b.const_value(o).is_none()).collect();
    let Cx { ld, b, .. } = cx;
    let to_input = |o: u32, phys: &[u32], b: &[Option<[f32; 4]>], i: usize| match b[i] {
        Some(c) => Input::Const(c),
        None => Input::Reg(nodes::remap(o, phys)),
    };
    match b.finish(&outs) {
        Some((prog, phys)) => Some(Volume {
            scatter: to_input(ops[0], &phys, &consts, 0),
            absorb: to_input(ops[1], &phys, &consts, 1),
            emission: to_input(ops[2], &phys, &consts, 2),
            anisotropy,
            phase,
            prog: Some(prog),
        }),
        None => {
            ld.warn(format!("マテリアル「{}」のボリュームのノードが複雑すぎて GPU で評価できません", name));
            None
        }
    }
}

/// マテリアルの命令列を仕上げて、場所で変わる入力を実際のレジスタにする
fn finish_program(cx: Cx, m: &mut Material, name: &str) {
    m.attrs = cx.attrs.clone();
    // プログラムが求める値: マテリアル自身と、足し合わせる BSDF（葉）のもの
    fn bsdf_outs(m: &Material, outs: &mut Vec<u32>, cx: &Cx) {
        outs.extend(
            [m.base_color, m.metallic, m.roughness, m.alpha, m.transmission, m.emission_color, m.anisotropic, m.aniso_rotation]
                .iter()
                .map(|i| i.reg())
                .filter(|&o| o != OPD_NONE),
        );
        if let Some(n) = m.normal {
            outs.push(n);
        }
        if let Some(t) = m.tangent
            && cx.b.const_value(t).is_none()
        {
            outs.push(t);
        }
    }
    fn remap_inputs(m: &mut Material, phys: &[u32]) {
        for i in [
            &mut m.base_color,
            &mut m.metallic,
            &mut m.roughness,
            &mut m.alpha,
            &mut m.transmission,
            &mut m.emission_color,
            &mut m.anisotropic,
            &mut m.aniso_rotation,
        ] {
            if let Input::Reg(o) = *i {
                *i = Input::Reg(nodes::remap(o, phys));
            }
        }
        m.normal = m.normal.map(|o| nodes::remap(o, phys));
        m.tangent = m.tangent.map(|o| nodes::remap(o, phys));
    }
    fn drop_regs(m: &mut Material) {
        for i in [&mut m.base_color, &mut m.metallic, &mut m.roughness, &mut m.alpha, &mut m.transmission, &mut m.emission_color] {
            if let Input::Reg(_) = *i {
                *i = Input::Const([0.5, 0.5, 0.5, 1.0]);
            }
        }
        for i in [&mut m.anisotropic, &mut m.aniso_rotation] {
            if let Input::Reg(_) = *i {
                *i = Input::c(0.0);
            }
        }
        m.normal = None;
        m.tangent = None;
    }
    let mut outs = Vec::new();
    bsdf_outs(m, &mut outs, &cx);
    for l in &m.leaves {
        bsdf_outs(&l.m, &mut outs, &cx);
        if let Input::Reg(o) = l.weight {
            outs.push(o);
        }
    }
    if outs.is_empty() {
        return;
    }
    let Cx { ld, b, .. } = cx;
    match b.finish(&outs) {
        Some((prog, phys)) => {
            remap_inputs(m, &phys);
            for l in &mut m.leaves {
                remap_inputs(&mut l.m, &phys);
                if let Input::Reg(o) = l.weight {
                    l.weight = Input::Reg(nodes::remap(o, &phys));
                }
            }
            m.prog = Some(prog);
        }
        None => {
            ld.warn(format!("マテリアル「{}」のノードが複雑すぎて GPU で評価できません（場所で変わる値は平均的な値にします）", name));
            drop_regs(m);
            for l in &mut m.leaves {
                drop_regs(&mut l.m);
                if let Input::Reg(_) = l.weight {
                    l.weight = Input::c(0.5);
                }
            }
        }
    }
}

fn read_world<'a>(ld: &mut Loader<'a>, w: &View<'a>) -> World {
    let mut world = World {
        rain: read_rain(w, ld.frame / ld.fps),
        kouchu: read_kouchu(w),
        kuuki: read_kuuki(w, ld.frame / ld.fps),
        color: [w.f32_or("horr", 0.05), w.f32_or("horg", 0.05), w.f32_or("horb", 0.05)],
        strength: 1.0,
        env_tex: -1,
        rotation_z: 0.0,
        volume: None,
        ao_distance: w.f32_or("aodist", 10.0),
        sky: None,
        sky_tex: -1,
        sky_sun: [0.0; 4],
        sampling: 1,
        map_resolution: 1024,
        when: world_when(w),
        day: None,
    };
    {
        let cy = cycles_props(w);
        world.sampling = cy.get("sampling_method").map_or(1, |&v| v as u32).min(2);
        world.map_resolution = cy.get("sample_map_resolution").map_or(1024, |&v| v.max(4.0) as u32);
    }
    let Some(nt) = w.deref("nodetree") else { return world };
    // ボリューム（一様なものだけ。Cycles もワールドのボリュームでは属性を読まない）
    {
        let g = Graph::new(&nt);
        if let Some(out) = g.output_node(&["ShaderNodeOutputWorld"]) {
            let vcx = Cx::new(ld, g);
            if let Some(v) = read_volume(vcx, &out, &w.id_name()) {
                match (v.scatter, v.absorb, v.emission) {
                    (Input::Const(s), Input::Const(a), Input::Const(e)) => {
                        world.volume = Some(WorldVolume {
                            scatter: [s[0], s[1], s[2]],
                            absorb: [a[0], a[1], a[2]],
                            emission: [e[0], e[1], e[2]],
                            anisotropy: v.anisotropy,
                            phase: v.phase,
                        })
                    }
                    _ => ld.warn("ワールドのボリュームの場所で変わる値は未対応です（ボリュームなしにします）".into()),
                }
            }
        }
    }
    let g = Graph::new(&nt);
    let Some(out) = g.output_node(&["ShaderNodeOutputWorld"]) else { return world };
    let mut cx = Cx::new(ld, g);
    let Src::Out(fr, bg, _) = cx.resolve(0, &out, "Surface") else {
        world.color = [0.0; 3];
        return world;
    };
    if node_idname(&bg) != "ShaderNodeBackground" {
        cx.warn(format!("ワールドの「{}」は未対応です（Background ノードのみ）", node_idname(&bg)));
        return world;
    }
    world.strength = eval_float(&mut cx, fr, &bg, "Strength", 1.0);
    match cx.resolve(fr, &bg, "Color") {
        Src::Out(efr, src, _) if node_idname(&src) == "ShaderNodeTexEnvironment" => {
            if let Some(t) = image_node_texture(cx.ld, &src) {
                world.env_tex = t;
                world.color = [1.0; 3];
            }
            // Mapping ノードの Z 回転だけ拾う。rotation_z は「向きを −rotation_z 回してから画像を引く」角度。
            // Point・Vector・Normal は向きを +回転 で回し、Texture は逆（−回転）に回す（Cycles の mapping）
            if let Src::Out(_, mp, _) = cx.resolve(efr, &src, "Vector") {
                if node_idname(&mp) == "ShaderNodeMapping" {
                    if let Some(r) = socket_default(&mp, "Rotation", false) {
                        let texture = mp.i32_or("custom1", 0) == 1;
                        world.rotation_z = if texture { r[2] } else { -r[2] };
                        let loc = socket_default(&mp, "Location", false).unwrap_or([0.0; 4]);
                        if r[0] != 0.0 || r[1] != 0.0 || loc[..3].iter().any(|&v| v != 0.0) {
                            cx.warn("ワールドの Mapping は Z 回転だけ使います（X・Y 回転と移動は無視）".into());
                        }
                    }
                }
            }
        }
        Src::Out(sfr, src, _) if node_idname(&src) == "ShaderNodeTexSky" => {
            let linked = matches!(cx.resolve(sfr, &src, "Vector"), Src::Out(..));
            if let Some(st) = src.deref("storage") {
                let mut inp = sky_input(&st);
                // 月夜（段階 37）: 太陽を月に替える。薄明（段階 39）: 太陽が沈んでも続く空で計算する
                let mut night_sky = None;
                if let Some(n) = night_input(w) {
                    if inp.kind < crate::sky::SKY_SINGLE_SCATTERING {
                        cx.warn("月夜・薄明の空は Single / Multiple Scattering の Sky Texture だけで使えます".into());
                    } else {
                        let (s, i) = crate::sky::Sky::night(&inp, &n);
                        inp = i;
                        if let Some(info) = s.night.as_ref().map(|n| &n.info) {
                            if n.twilight.is_none() && info.sun_elevation > -18f64.to_radians() {
                                cx.warn(format!("月夜の空: 太陽の高さが {:.1}° で、まだ暗くなっていません（太陽の光は入れません）", info.sun_elevation.to_degrees()));
                            }
                            if info.elevation < 0.0 {
                                cx.warn(format!("月夜の空: 月は地平線の下にあります（高さ {:.1}°）", info.elevation.to_degrees()));
                            }
                        }
                        night_sky = Some(s);
                    }
                }
                let moon_up = night_sky.is_none() || inp.sun_elevation > 0.0;
                // Cycles と同じく、Sun Disc が入っていれば種類によらず、光の 8 割を太陽の円盤の向きから選ぶ
                if inp.sun_disc && !linked && inp.sun_size > 0.0 && moon_up {
                    world.sky_sun = crate::sky::sun_guide(&inp);
                }
                let sky = night_sky.unwrap_or_else(|| crate::sky::Sky::new(&inp));
                // 薄明では、円盤が空より暗い（か、沈んでいる）ことがある。そのときは空と一緒に重点マップから選ぶ
                if inp.twilight.is_some() && !sky.disc_guided() {
                    world.sky_sun = [0.0; 4];
                }
                if let Some(t) = sky.lut_texture() {
                    world.sky_tex = cx.ld.textures.len() as i32;
                    cx.ld.textures.push(t);
                }
                world.sky = Some(std::sync::Arc::new(sky));
                world.color = [1.0; 3];
            }
            if linked {
                cx.warn("ワールドの Sky Texture の Vector の入力は未対応です（光線の向きを使います）".into());
            }
        }
        _ => {
            world.color = eval_rgb(&mut cx, fr, &bg, "Color", world.color);
        }
    }
    world
}

/// ワールドの「月夜」（段階 37）と「薄明」（段階 39）の設定（アドオンの IDProperty）
fn night_input(w: &View) -> Option<crate::night::NightInput> {
    world_when(w).filter(|n| n.moon || n.twilight.is_some())
}

/// ワールドの場所と日時（段階 92。月夜・薄明を使わない場面でも読む）
fn world_when(w: &View) -> Option<crate::night::NightInput> {
    let g = idprop_group(w, "blendrt")?;
    let mut n = crate::night::NightInput::default();
    let (mut twilight, mut strat) = (false, 1.0);
    n.moon = false;
    for p in idprop_children(&g) {
        let (Some(k), Some(v)) = (p.string("name"), idprop_number(&p)) else { continue };
        match k.as_str() {
            "use_moon" => n.moon = v != 0.0,
            "use_twilight" => twilight = v != 0.0,
            "volcanic" => strat = v.max(0.0),
            "moon_auto" => n.auto = v != 0.0,
            "year" => n.year = v as i32,
            "month" => n.month = v as i32,
            "day" => n.day = v as i32,
            "hour" => n.hour = v,
            "utc_offset" => n.utc_offset = v,
            "latitude" => n.latitude = v,
            "longitude" => n.longitude = v,
            "north" => n.north = v,
            "moon_age" => n.age = v,
            "stars" => n.stars = v,
            "glow" => n.glow = v,
            "moon_size" => n.size = v,
            "moon_seen" => n.seen = v,
            _ => {}
        }
    }
    n.twilight = twilight.then_some(strat);
    Some(n)
}

/// Sky Texture ノードの設定（DNA の NodeTexSky）
pub(crate) fn sky_input(st: &View) -> crate::sky::SkyInput {
    crate::sky::SkyInput {
        kind: st.i32_or("sky_model", 3).clamp(0, 3) as u32,
        sun_direction: st.f32s::<3>("sun_direction").unwrap_or([0.0, 0.0, 1.0]),
        turbidity: st.f32_or("turbidity", 2.2),
        ground_albedo: st.f32_or("ground_albedo", 0.3),
        sun_disc: st.i32_or("sun_disc", 1) != 0,
        sun_size: st.f32_or("sun_size", 0.009512),
        sun_intensity: st.f32_or("sun_intensity", 1.0),
        sun_elevation: st.f32_or("sun_elevation", 15f32.to_radians()),
        sun_rotation: st.f32_or("sun_rotation", 0.0),
        altitude: st.f32_or("altitude", 0.0),
        air_density: st.f32_or("air_density", 1.0),
        aerosol_density: st.f32_or("dust_density", 1.0),
        ozone_density: st.f32_or("ozone_density", 1.0),
        twilight: None,
    }
}

// ----------------------------------------------------------------------------
// 画像
// ----------------------------------------------------------------------------

fn image_node_texture(ld: &mut Loader, node: &View) -> Option<i32> {
    let ima = node.deref("id")?;
    let st = node.deref("storage");
    let (closest, extension) = match st {
        Some(s) if s.type_name() == "NodeTexImage" => {
            (s.i32_or("interpolation", 0) == 1, s.i32_or("extension", 0).clamp(0, 3) as u32)
        }
        Some(s) => (s.i32_or("interpolation", 0) == 1, 0),
        None => (false, 0),
    };
    let key = (ima.off, closest, extension);
    if let Some(&i) = ld.tex_index.get(&key) {
        return Some(i);
    }
    let tex = match load_image(ld, &ima, closest, extension) {
        Ok(t) => t,
        Err(e) => {
            ld.warn(format!("画像「{}」を読めません: {}", ima.id_name(), e));
            return None;
        }
    };
    let i = ld.textures.len() as i32;
    ld.textures.push(tex);
    ld.tex_index.insert(key, i);
    Some(i)
}

fn load_image(ld: &mut Loader, ima: &View, closest: bool, extension: u32) -> Result<Texture> {
    let name = ima.id_name();
    let cs = ima.sub("colorspace_settings").and_then(|c| c.string("name")).unwrap_or_default();
    let source = ima.i32_or("source", 1);
    if source == 4 {
        // 生成画像（単色）
        let c = ima.f32s::<4>("gen_color").unwrap_or([0.0, 0.0, 0.0, 1.0]);
        return Ok(Texture {
            name,
            width: 1,
            height: 1,
            data: TexData::Hdr(vec![c]),
            srgb: false,
            closest,
            extension,
        });
    }
    let dynimg = if let Some(pf) = ima.deref_as("packedfile", "PackedFile") {
        let size = pf.i32_or("size", 0).max(0) as usize;
        let bytes = pf.deref_bytes("data").context("パックされた画像データがありません")?;
        image::load_from_memory(&bytes[..size.min(bytes.len())])?
    } else {
        let p = ima.string("name").or_else(|| ima.string("filepath")).unwrap_or_default();
        let path = ld.f.resolve_path(&p);
        // image::open と同じく、形式は名前の拡張子で決める
        ld.f.read_file(&p)
            .map_err(anyhow::Error::from)
            .and_then(|b| Ok(image::load_from_memory_with_format(&b, image::ImageFormat::from_path(&path)?)?))
            .with_context(|| format!("{}", path.display()))?
    };
    let (w, h) = (dynimg.width(), dynimg.height());
    let is_float = matches!(dynimg, image::DynamicImage::ImageRgb32F(_) | image::DynamicImage::ImageRgba32F(_));
    let non_color = {
        let l = cs.to_lowercase();
        l.contains("non-color") || l.contains("linear") || l.contains("raw") || l.contains("data")
    };
    let data = if is_float {
        TexData::Hdr(dynimg.to_rgba32f().pixels().map(|p| p.0).collect())
    } else {
        TexData::Ldr(dynimg.to_rgba8().pixels().map(|p| u32::from_le_bytes(p.0)).collect())
    };
    Ok(Texture { name, width: w, height: h, data, srgb: !is_float && !non_color, closest, extension })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(pts: &[V3], tris: &[[usize; 3]]) -> f32 {
        tris.iter()
            .map(|t| {
                let c = cross(sub(pts[t[1]], pts[t[0]]), sub(pts[t[2]], pts[t[0]]));
                // 向きも確認: +Z を向いていること
                assert!(c[2] > 0.0, "三角形が裏返っています");
                0.5 * length(c)
            })
            .sum()
    }

    #[test]
    fn concave_l_shape() {
        // L 字（面積 3）
        let pts = vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 2.0, 0.0], [0.0, 2.0, 0.0]];
        let mut t = Vec::new();
        triangulate(&pts, [0.0, 0.0, 1.0], &mut t);
        assert_eq!(t.len(), 4);
        assert!((area(&pts, &t) - 3.0).abs() < 1e-5);
    }

    #[test]
    fn concave_quad() {
        // 0-2 の対角線が外に出る凹四角形（面積 0.75）
        let pts = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.25, 0.25, 0.0], [0.0, 1.0, 0.0]];
        let mut t = Vec::new();
        triangulate(&pts, [0.0, 0.0, 1.0], &mut t);
        assert!((area(&pts, &t) - 0.25).abs() < 1e-5, "{:?}", t);
    }

    #[test]
    fn star_downward_normal() {
        // 下向き法線の星形 10 角形
        let mut pts = Vec::new();
        for i in 0..10 {
            let a = -(i as f32) * std::f32::consts::PI / 5.0;
            let r = if i % 2 == 0 { 1.0 } else { 0.4 };
            pts.push([r * a.cos(), r * a.sin(), 0.0]);
        }
        let mut t = Vec::new();
        triangulate(&pts, [0.0, 0.0, -1.0], &mut t);
        assert_eq!(t.len(), 8);
        let a: f32 = t.iter().map(|t| 0.5 * length(cross(sub(pts[t[1]], pts[t[0]]), sub(pts[t[2]], pts[t[0]])))).sum();
        // 星の面積 = 10 * 0.5 * 1.0 * 0.4 * sin(36°)
        let expect = 10.0 * 0.5 * 0.4 * (std::f32::consts::PI / 5.0).sin();
        assert!((a - expect).abs() < 1e-4, "{a} vs {expect}");
        for tri in &t {
            let c = cross(sub(pts[tri[1]], pts[tri[0]]), sub(pts[tri[2]], pts[tri[0]]));
            assert!(c[2] < 0.0);
        }
    }
}
