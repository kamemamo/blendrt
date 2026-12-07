//! .blend からレンダリング用のシーンを組み立てる。
//!
//! 出力はワールド座標に展開した三角形と、マテリアル・テクスチャ・ライト・カメラ・ワールド。
//! Blender の「評価済み」データではなく保存されているメッシュを読むので、
//! モディファイアは適用されない（警告を出す）。

use crate::blend::{BlendFile, View};
use crate::math::*;
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};

// ----------------------------------------------------------------------------
// 出力データ
// ----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TexRef {
    pub tex: i32,
    /// 0 = Color(rgb), 1 = Alpha
    pub channel: u32,
}

/// マテリアル入力: 定数かテクスチャ
#[derive(Clone, Copy, Debug)]
pub enum Input {
    Const([f32; 4]),
    Tex(TexRef),
}

impl Input {
    fn c(v: f32) -> Self {
        Input::Const([v, v, v, 1.0])
    }
    fn rgb(v: V3) -> Self {
        Input::Const([v[0], v[1], v[2], 1.0])
    }
    pub fn scalar(&self) -> f32 {
        match self {
            Input::Const(v) => v[0],
            Input::Tex(_) => 0.5,
        }
    }
    pub fn color(&self) -> V3 {
        match self {
            Input::Const(v) => [v[0], v[1], v[2]],
            Input::Tex(_) => [0.5, 0.5, 0.5],
        }
    }
    pub fn tex(&self) -> i32 {
        match self {
            Input::Const(_) => -1,
            Input::Tex(t) => t.tex,
        }
    }
    pub fn channel(&self) -> u32 {
        match self {
            Input::Const(_) => 0,
            Input::Tex(t) => t.channel,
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
    pub transmission: f32,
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
    /// ノーマルマップ（Normal Map ノード経由のテクスチャ）
    pub normal_map: i32,
    pub normal_strength: f32,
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
            transmission: 0.0,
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
            normal_map: -1,
            normal_strength: 1.0,
        }
    }
}

impl Material {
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
            transmission: l(a.transmission, b.transmission),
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
            normal_map: if t < 0.5 { a.normal_map } else { b.normal_map },
            normal_strength: l(a.normal_strength, b.normal_strength),
        }
    }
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
}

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
    pub focus_distance: f32,
}

impl Camera {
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
            focus_distance: 10.0,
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
    }
}

#[derive(Clone, Debug)]
pub struct World {
    pub color: V3,
    pub strength: f32,
    pub env_tex: i32,
    /// 環境テクスチャの Z 軸回転（Mapping ノード）
    pub rotation_z: f32,
}

#[derive(Default)]
pub struct Geometry {
    /// 頂点（三角形のコーナーごと）
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub tangents: Vec<[f32; 4]>,
    pub tri_material: Vec<u32>,
}

impl Geometry {
    pub fn tri_count(&self) -> usize {
        self.tri_material.len()
    }
}

impl Scene {
    /// インスタンスをワールド座標の 1 つの形状に展開する。BLAS を直接たどれるので
    /// インスタンス AS より 2 割ほど速く描ける。展開すると大きくなりすぎるとき
    /// （同じ形状の複製が多いとき）と、形状をレンダラーから使い回すときは展開しない。
    /// 展開したら true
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

        let mut geo = Geometry::default();
        geo.positions.reserve(placed * 3);
        geo.normals.reserve(placed * 3);
        geo.uvs.reserve(placed * 3);
        geo.tangents.reserve(placed * 3);
        geo.tri_material.reserve(placed);
        for inst in &self.instances {
            let Some(src) = self.meshes[inst.mesh].geo.as_ref() else { continue };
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
            for t in 0..src.tri_count() {
                let order = if flip { [0, 2, 1] } else { [0, 1, 2] };
                for k in order {
                    let i = 3 * t + k;
                    geo.positions.push(xform_point(m, src.positions[i]));
                    geo.normals.push(xn(src.normals[i]));
                    geo.uvs.push(src.uvs[i]);
                    let tg = src.tangents[i];
                    let d = normalize(xform_dir(m, [tg[0], tg[1], tg[2]]));
                    geo.tangents.push([d[0], d[1], d[2], tg[3]]);
                }
                let slot = (src.tri_material[t] as usize).min(ns - 1);
                geo.tri_material.push(inst.materials.get(slot).copied().unwrap_or(0));
            }
        }
        let nmat = self.materials.len().max(1) as u32;
        self.meshes = vec![SceneMesh { key: 0, geo: Some(geo) }];
        self.instances = vec![SceneInstance { mesh: 0, matrix: identity(), materials: (0..nmat).collect() }];
        true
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

pub struct Settings {
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    pub max_bounces: u32,
    pub diffuse_bounces: u32,
    pub glossy_bounces: u32,
    pub transmission_bounces: u32,
    pub transparent_bounces: u32,
    pub clamp_direct: f32,
    pub clamp_indirect: f32,
    pub filter_width: f32,
    pub filter_glossy: f32,
    pub view_transform: String,
    pub look: String,
    pub exposure: f32,
    pub gamma: f32,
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
}

pub struct Scene {
    pub meshes: Vec<SceneMesh>,
    pub instances: Vec<SceneInstance>,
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
    // Blender と同じく整数で割る（BKE_render_resolution）。アドオンで描画結果の大きさを合わせるため
    let pct = r.i32_or("size", 100).max(1);
    let width = (r.i32_or("xsch", 1920) * pct / 100).max(1) as u32;
    let height = (r.i32_or("ysch", 1080) * pct / 100).max(1) as u32;
    let cy = cycles_props(&sc);
    let prop_i = |k: &str, d: i32| cy.get(k).map(|v| *v as i32).unwrap_or(d);
    let prop_f = |k: &str, d: f32| cy.get(k).map(|v| *v as f32).unwrap_or(d);
    let vs = sc.sub("view_settings");
    let settings = Settings {
        width,
        height,
        samples: prop_i("samples", 4096).max(1) as u32,
        max_bounces: prop_i("max_bounces", 12) as u32,
        diffuse_bounces: prop_i("diffuse_bounces", 4) as u32,
        glossy_bounces: prop_i("glossy_bounces", 4) as u32,
        transmission_bounces: prop_i("transmission_bounces", 12) as u32,
        transparent_bounces: prop_i("transparent_max_bounces", 8) as u32,
        clamp_direct: prop_f("sample_clamp_direct", 0.0),
        clamp_indirect: prop_f("sample_clamp_indirect", 10.0),
        filter_width: prop_f("filter_width", 1.5),
        filter_glossy: prop_f("blur_glossy", 1.0),
        view_transform: vs.and_then(|v| v.string("view_transform")).unwrap_or_else(|| "AgX".into()),
        look: vs.and_then(|v| v.string("look")).unwrap_or_default(),
        exposure: vs.map(|v| v.f32_or("exposure", 0.0)).unwrap_or(0.0),
        gamma: vs.map(|v| v.f32_or("gamma", 1.0)).unwrap_or(1.0),
    };

    // --- オブジェクトを集める ---
    let mut instances: Vec<(View, M4)> = Vec::new();
    let mut seen = HashSet::new();
    if let Some(master) = sc.deref("master_collection") {
        collect_collection(&mut ld, master, &identity(), &mut instances, &mut seen, 0, true);
    } else {
        // 古い形式: すべてのオブジェクト
        for ob in f.ids("OB") {
            let m = object_world(&ob, 0);
            instances.push((ob, m));
        }
    }

    // --- カメラ ---
    // カメラが無くても読む（ビューポート描画では視点を外から渡すため）。CLI 側で確かめる
    let (camera, has_camera) = match sc.deref("camera") {
        Some(cam_ob) => (read_camera(&mut ld, &cam_ob)?, true),
        None => (Camera::default_view(), false),
    };

    // --- メッシュ・ライト ---
    let mut geo = Geometry::default();
    let mut lights = Vec::new();
    let mut object_count = 0;
    for (ob, m) in &instances {
        let ty = ob.i32_or("type", -1);
        match ty {
            OB_MESH => {
                object_count += 1;
                add_mesh_object(&mut ld, ob, m, &mut geo);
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

    // --- ワールド ---
    let world = match sc.deref("world") {
        Some(w) => read_world(&mut ld, &w),
        None => World { color: [0.0; 3], strength: 1.0, env_tex: -1, rotation_z: 0.0 },
    };

    if geo.tri_count() == 0 {
        bail!("レンダリングできる三角形がありません");
    }

    // CLI はワールド座標に展開した 1 つの形状をそのまま置く（スロット番号 = マテリアル番号）
    let nmat = ld.materials.len().max(1) as u32;
    Ok(Scene {
        meshes: vec![SceneMesh { key: 0, geo: Some(geo) }],
        instances: vec![SceneInstance { mesh: 0, matrix: identity(), materials: (0..nmat).collect() }],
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
    };
    let mut by_name = HashMap::new();
    for ma in f.ids("MA") {
        let i = material_index(&mut ld, &ma);
        by_name.insert(ma.id_name(), i);
    }
    let world = world_name
        .and_then(|n| f.ids("WO").into_iter().find(|w| w.id_name() == n))
        .map(|w| read_world(&mut ld, &w))
        .unwrap_or(World { color: [0.0; 3], strength: 1.0, env_tex: -1, rotation_z: 0.0 });
    MaterialLib { materials: ld.materials, textures: ld.textures, by_name, world, warnings: ld.warnings }
}

/// Scene の Cycles 設定（IDProperty "cycles"）を数値として読む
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

fn idprop_children<'a>(p: &View<'a>) -> Vec<View<'a>> {
    if p.i32_or("type", -1) != 6 {
        return vec![];
    }
    p.sub("data").map(|d| d.listbase("group")).unwrap_or_default()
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
        let m = mat_mul(xf, &object_world(&ob, 0));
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

/// オブジェクトのワールド行列（親をたどる）
fn object_world(ob: &View, depth: u32) -> M4 {
    let loc = add(ob.f32s::<3>("loc").unwrap_or([0.0; 3]), ob.f32s::<3>("dloc").unwrap_or([0.0; 3]));
    let size = ob.f32s::<3>("size").unwrap_or([1.0; 3]);
    let dsc = ob.f32s::<3>("dscale").unwrap_or([1.0; 3]);
    let s = [size[0] * dsc[0], size[1] * dsc[1], size[2] * dsc[2]];
    let mode = ob.i32_or("rotmode", 1);
    let r = rotation(
        mode,
        ob.f32s::<3>("rot").unwrap_or([0.0; 3]),
        ob.f32s::<4>("quat").unwrap_or([1.0, 0.0, 0.0, 0.0]),
        ob.f32s::<3>("rotAxis").unwrap_or([0.0, 1.0, 0.0]),
        ob.f32_or("rotAngle", 0.0),
    );
    let dr = rotation(
        mode,
        ob.f32s::<3>("drot").unwrap_or([0.0; 3]),
        ob.f32s::<4>("dquat").unwrap_or([1.0, 0.0, 0.0, 0.0]),
        ob.f32s::<3>("drotAxis").unwrap_or([0.0, 1.0, 0.0]),
        ob.f32_or("drotAngle", 0.0),
    );
    let local = mat_mul(&translation(loc), &mat_mul(&mat_mul(&dr, &r), &scale(s)));
    if depth < 32 {
        if let Some(parent) = ob.deref("parent") {
            let pinv = read_m4(ob, "parentinv").unwrap_or(identity());
            let pw = object_world(&parent, depth + 1);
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

fn read_camera(ld: &mut Loader, ob: &View) -> Result<Camera> {
    let ca = ob.deref("data").context("カメラデータがありません")?;
    let world = object_world(ob, 0);
    let ty = ca.i32_or("type", 0);
    if ty == 2 {
        ld.warn("パノラマカメラは未対応のため透視投影で描画します".into());
    }
    let lens = ca.f32_or("lens", 50.0);
    let mut aperture_radius = 0.0;
    let mut focus_distance = 10.0;
    if let Some(dof) = ca.sub("dof") {
        if dof.i32_or("flag", 0) & 1 != 0 {
            let fstop = dof.f32_or("aperture_fstop", 2.8).max(1e-3);
            // Blender: 絞り半径 = 焦点距離 / (2 * F値)（mm → m）
            aperture_radius = lens * 1e-3 / (2.0 * fstop);
            focus_distance = dof.f32_or("focus_distance", 10.0);
            if let Some(fo) = dof.deref("focus_object") {
                let fw = object_world(&fo, 0);
                let cpos = [world[3][0], world[3][1], world[3][2]];
                let fpos = [fw[3][0], fw[3][1], fw[3][2]];
                let fwd = normalize(mul([world[2][0], world[2][1], world[2][2]], -1.0));
                focus_distance = dot(sub(fpos, cpos), fwd).max(1e-3);
            }
        }
    }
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
        focus_distance,
    })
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
        },
    ))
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
}

/// ワールド行列 m（列ごと）とライトの値から Light を作る
pub fn make_light(name: String, kind: LightKind, m: &M4, s: LightShape) -> Light {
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

impl<'a> Attr<'a> {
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

fn add_mesh_object(ld: &mut Loader, ob: &View, m: &M4, geo: &mut Geometry) {
    let name = ob.id_name();
    let Some(me) = ob.deref("data") else { return };
    if me.type_name() != "Mesh" {
        return;
    }
    let mods = ob.listbase("modifiers");
    if !mods.is_empty() {
        let names: Vec<String> = mods.iter().filter_map(|m| m.string("name")).collect();
        ld.warn(format!(
            "オブジェクト「{}」: モディファイア（{}）は適用されません。適用してから保存してください",
            name,
            names.join(", ")
        ));
    }

    let nv = me.i32_or("totvert", 0).max(0) as usize;
    let nf = me.i32_or("totpoly", me.i32_or("faces_num", 0)).max(0) as usize;
    let nl = me.i32_or("totloop", me.i32_or("corners_num", 0)).max(0) as usize;
    if nv == 0 || nf == 0 {
        return;
    }
    let attrs = MeshAttrs { me };
    let Some(pos) = attrs.get("position") else {
        ld.warn(format!("メッシュ「{}」: 頂点位置が読めません（Blender 3.4 より古い形式？）", me.id_name()));
        return;
    };
    let Some(cv) = attrs.get(".corner_vert") else {
        ld.warn(format!("メッシュ「{}」: 面の頂点が読めません", me.id_name()));
        return;
    };
    let Some(offs) = me.deref_bytes("poly_offset_indices").or_else(|| me.deref_bytes("face_offset_indices")) else {
        return;
    };
    let face_off = |i: usize| -> usize {
        if i == nf {
            return nl;
        }
        let o = i * 4;
        if o + 4 > offs.len() { nl } else { i32::from_le_bytes(offs[o..o + 4].try_into().unwrap()).max(0) as usize }
    };
    let sharp_face = attrs.get("sharp_face");
    if attrs.get("sharp_edge").is_some() {
        ld.warn(format!("メッシュ「{}」: シャープ辺は無視して、面ごとのスムーズ設定だけを使います", me.id_name()));
    }
    let mat_idx = attrs.get("material_index");
    let uv_name = me
        .deref_cstr("default_uv_map_attribute")
        .or_else(|| me.deref_cstr("active_uv_map_attribute"))
        .filter(|s| !s.is_empty());
    let uv = uv_name
        .and_then(|n| attrs.get(&n))
        .or_else(|| attrs.uv_names().first().and_then(|n| attrs.get(n)));

    // マテリアルスロット
    let totcol = ob.i32_or("totcol", 0).max(me.i32_or("totcol", 0)).max(0) as usize;
    let matbits = ob.deref_bytes("matbits");
    let ob_mats = ob.ptr_bytes(ob.ptr("mat"));
    let me_mats = me.ptr_bytes(me.ptr("mat"));
    let mut slots: Vec<u32> = Vec::with_capacity(totcol.max(1));
    for i in 0..totcol {
        let use_ob = matbits.map(|b| i < b.len() && b[i] != 0).unwrap_or(false);
        let (src, owner_view) = if use_ob { (ob_mats, ob) } else { (me_mats, &me) };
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

    // ワールド座標の頂点と、頂点法線（スムーズ用）
    let wp: Vec<V3> = (0..nv).map(|i| xform_point(m, [pos.f32x(i, 0, 3), pos.f32x(i, 1, 3), pos.f32x(i, 2, 3)])).collect();
    let flip = determinant3(m) < 0.0;
    let mut vn = vec![[0.0f32; 3]; nv];
    let mut face_n = Vec::with_capacity(nf);
    for f in 0..nf {
        let (s, e) = (face_off(f), face_off(f + 1));
        // Newell 法で面法線
        let mut n = [0.0f32; 3];
        for c in s..e {
            let a = wp[(cv.i32(c).max(0) as usize).min(nv - 1)];
            let b = wp[(cv.i32(if c + 1 == e { s } else { c + 1 }).max(0) as usize).min(nv - 1)];
            n[0] += (a[1] - b[1]) * (a[2] + b[2]);
            n[1] += (a[2] - b[2]) * (a[0] + b[0]);
            n[2] += (a[0] - b[0]) * (a[1] + b[1]);
        }
        let n = normalize(n);
        face_n.push(n);
        // 角度で重み付けした頂点法線（Blender と同じ）
        let k = e - s;
        for c in s..e {
            let vi = cv.i32(c).max(0) as usize;
            let vp = cv.i32(if c == s { e - 1 } else { c - 1 }).max(0) as usize;
            let vx = cv.i32(if c + 1 == e { s } else { c + 1 }).max(0) as usize;
            if vi >= nv || vp >= nv || vx >= nv || k < 3 {
                continue;
            }
            let d1 = normalize(sub(wp[vp], wp[vi]));
            let d2 = normalize(sub(wp[vx], wp[vi]));
            let ang = dot(d1, d2).clamp(-1.0, 1.0).acos();
            vn[vi] = add(vn[vi], mul(n, ang));
        }
    }
    for n in vn.iter_mut() {
        *n = normalize(*n);
    }

    // 三角形化（Blender と同じく四角形は 0-2 対角線、凹なら 1-3。5 角形以上は耳切り法）
    let has_uv = uv.is_some();
    let start = geo.positions.len();
    let mut tris: Vec<[usize; 3]> = Vec::new();
    for f in 0..nf {
        let (s, e) = (face_off(f), face_off(f + 1));
        if e < s + 3 {
            continue;
        }
        let smooth = !sharp_face.as_ref().map(|a| a.bool(f)).unwrap_or(false);
        let mi = mat_idx.as_ref().map(|a| a.i32(f)).unwrap_or(0).max(0) as usize;
        let mat = slots[mi.min(slots.len() - 1)];
        let corners: Vec<usize> = (s..e).collect();
        let pts: Vec<V3> = corners.iter().map(|&c| wp[(cv.i32(c).max(0) as usize).min(nv - 1)]).collect();
        tris.clear();
        triangulate(&pts, face_n[f], &mut tris);
        for t in &tris {
            let mut cs = [corners[t[0]], corners[t[1]], corners[t[2]]];
            if flip {
                cs.swap(1, 2);
            }
            for &c in &cs {
                let vi = (cv.i32(c).max(0) as usize).min(nv - 1);
                geo.positions.push(wp[vi]);
                geo.normals.push(if smooth { vn[vi] } else { face_n[f] });
                let u = match &uv {
                    Some(a) => [a.f32x(c, 0, 2), a.f32x(c, 1, 2)],
                    None => [0.0, 0.0],
                };
                geo.uvs.push(u);
            }
            geo.tri_material.push(mat);
        }
    }
    compute_tangents(geo, start, has_uv);
}

/// geo の start 以降の三角形にタンジェントを付ける（ノーマルマップ用。
/// 三角形ごとに UV から求め、法線に直交化）
pub fn compute_tangents(geo: &mut Geometry, start: usize, has_uv: bool) {
    let end = geo.positions.len();
    for t in (start..end).step_by(3) {
        let mut tan = [1.0, 0.0, 0.0, 1.0];
        if has_uv {
            let (p0, p1, p2) = (geo.positions[t], geo.positions[t + 1], geo.positions[t + 2]);
            let (u0, u1, u2) = (geo.uvs[t], geo.uvs[t + 1], geo.uvs[t + 2]);
            let e1 = sub(p1, p0);
            let e2 = sub(p2, p0);
            let (du1, dv1, du2, dv2) = (u1[0] - u0[0], u1[1] - u0[1], u2[0] - u0[0], u2[1] - u0[1]);
            let det = du1 * dv2 - du2 * dv1;
            if det.abs() > 1e-12 {
                let r = 1.0 / det;
                let tv = mul(sub(mul(e1, dv2), mul(e2, dv1)), r);
                let bv = mul(sub(mul(e2, du1), mul(e1, du2)), r);
                let n = normalize(cross(e1, e2));
                let tv = normalize(sub(tv, mul(n, dot(n, tv))));
                let sign = if dot(cross(n, tv), bv) < 0.0 { -1.0 } else { 1.0 };
                tan = [tv[0], tv[1], tv[2], sign];
            }
        }
        for _ in 0..3 {
            geo.tangents.push(tan);
        }
    }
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

fn material_index(ld: &mut Loader, ma: &View) -> u32 {
    if let Some(&i) = ld.mat_index.get(&ma.off) {
        return i;
    }
    let mut mat = read_material(ld, ma);
    mat.name = ma.id_name();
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
    /// 入力ソケットに繋がっている (ノード, 出力ソケット名)
    fn link_into(&self, node: &View<'a>, sock: &str) -> Option<(View<'a>, String)> {
        let l = self.links.iter().find(|l| l.2 == node.off && l.3 == sock)?;
        let n = self.node(l.0)?;
        // リルートはたどる
        if n.string("idname").as_deref() == Some("NodeReroute") {
            let ins = n.listbase("inputs");
            let id = ins.first()?.string("identifier")?;
            return self.link_into(&n, &id);
        }
        Some((n, l.1.clone()))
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

/// 入力ソケットの値（定数かテクスチャ）を求める
fn eval_input(ld: &mut Loader, g: &Graph, node: &View, sock: &str, default: [f32; 4]) -> Input {
    if let Some((src, out)) = g.link_into(node, sock) {
        let id = node_idname(&src);
        match id.as_str() {
            "ShaderNodeTexImage" => {
                if let Some(t) = image_node_texture(ld, &src) {
                    return Input::Tex(TexRef { tex: t, channel: if out == "Alpha" { 1 } else { 0 } });
                }
            }
            "ShaderNodeRGB" | "ShaderNodeValue" => {
                if let Some(v) = socket_default(&src, &out, true) {
                    return Input::Const(v);
                }
            }
            _ => {
                ld.warn(format!("ノード「{}」は未対応のため、入力の値をそのまま使います", id));
            }
        }
    }
    Input::Const(socket_default(node, sock, false).unwrap_or(default))
}

fn eval_float(ld: &mut Loader, g: &Graph, node: &View, sock: &str, default: f32) -> f32 {
    match eval_input(ld, g, node, sock, [default; 4]) {
        Input::Const(v) => v[0],
        Input::Tex(_) => {
            ld.warn(format!("ソケット「{}」へのテクスチャ接続は未対応です（既定値を使います）", sock));
            socket_default(node, sock, false).map(|v| v[0]).unwrap_or(default)
        }
    }
}

fn eval_rgb(ld: &mut Loader, g: &Graph, node: &View, sock: &str, default: V3) -> V3 {
    match eval_input(ld, g, node, sock, [default[0], default[1], default[2], 1.0]) {
        Input::Const(v) => [v[0], v[1], v[2]],
        Input::Tex(_) => default,
    }
}

fn read_normal_map(ld: &mut Loader, g: &Graph, node: &View, m: &mut Material) {
    let Some((src, _)) = g.link_into(node, "Normal") else { return };
    if node_idname(&src) != "ShaderNodeNormalMap" {
        ld.warn(format!("Normal 入力への「{}」は未対応です", node_idname(&src)));
        return;
    }
    if src.i32_or("custom1", 0) != 0 {
        // space != tangent
        ld.warn("ノーマルマップはタンジェント空間のみ対応です".into());
    }
    if let Input::Tex(t) = eval_input(ld, g, &src, "Color", [0.5, 0.5, 1.0, 1.0]) {
        m.normal_map = t.tex;
        m.normal_strength = eval_float(ld, g, &src, "Strength", 1.0);
    }
}

fn eval_shader(ld: &mut Loader, g: &Graph, node: &View, depth: u32) -> Material {
    let mut m = Material::default();
    if depth > 8 {
        return m;
    }
    let id = node_idname(node);
    match id.as_str() {
        "ShaderNodeBsdfPrincipled" => {
            m.base_color = eval_input(ld, g, node, "Base Color", [0.8, 0.8, 0.8, 1.0]);
            m.metallic = eval_input(ld, g, node, "Metallic", [0.0; 4]);
            m.roughness = eval_input(ld, g, node, "Roughness", [0.5; 4]);
            m.ior = eval_float(ld, g, node, "IOR", 1.5);
            m.alpha = eval_input(ld, g, node, "Alpha", [1.0; 4]);
            m.transmission = eval_float(ld, g, node, "Transmission Weight", 0.0);
            m.specular_level = eval_float(ld, g, node, "Specular IOR Level", 0.5);
            m.specular_tint = eval_rgb(ld, g, node, "Specular Tint", [1.0; 3]);
            m.coat_weight = eval_float(ld, g, node, "Coat Weight", 0.0);
            m.coat_roughness = eval_float(ld, g, node, "Coat Roughness", 0.03);
            m.coat_ior = eval_float(ld, g, node, "Coat IOR", 1.5);
            m.coat_tint = eval_rgb(ld, g, node, "Coat Tint", [1.0; 3]);
            m.sheen_weight = eval_float(ld, g, node, "Sheen Weight", 0.0);
            m.sheen_tint = eval_rgb(ld, g, node, "Sheen Tint", [1.0; 3]);
            m.emission_color = eval_input(ld, g, node, "Emission Color", [1.0; 4]);
            m.emission_strength = eval_float(ld, g, node, "Emission Strength", 0.0);
            if eval_float(ld, g, node, "Subsurface Weight", 0.0) > 0.0 {
                ld.warn("サブサーフェスは拡散反射として扱います".into());
            }
            read_normal_map(ld, g, node, &mut m);
        }
        "ShaderNodeBsdfDiffuse" => {
            m.base_color = eval_input(ld, g, node, "Color", [0.8, 0.8, 0.8, 1.0]);
            m.specular_level = 0.0;
            m.roughness = Input::c(1.0);
            read_normal_map(ld, g, node, &mut m);
        }
        "ShaderNodeBsdfGlossy" | "ShaderNodeBsdfAnisotropic" => {
            m.base_color = eval_input(ld, g, node, "Color", [0.8, 0.8, 0.8, 1.0]);
            m.metallic = Input::c(1.0);
            m.roughness = eval_input(ld, g, node, "Roughness", [0.5; 4]);
            read_normal_map(ld, g, node, &mut m);
        }
        "ShaderNodeBsdfGlass" | "ShaderNodeBsdfRefraction" => {
            m.base_color = eval_input(ld, g, node, "Color", [1.0; 4]);
            m.roughness = eval_input(ld, g, node, "Roughness", [0.0; 4]);
            m.ior = eval_float(ld, g, node, "IOR", 1.45);
            m.transmission = 1.0;
            read_normal_map(ld, g, node, &mut m);
        }
        "ShaderNodeEmission" => {
            m.black_diffuse_off();
            m.emission_color = eval_input(ld, g, node, "Color", [1.0; 4]);
            m.emission_strength = eval_float(ld, g, node, "Strength", 1.0);
        }
        "ShaderNodeBsdfTransparent" => {
            m.alpha = Input::c(0.0);
        }
        "ShaderNodeMixShader" => {
            let fac = eval_float(ld, g, node, "Fac", 0.5).clamp(0.0, 1.0);
            let a = match g.link_into(node, "Shader") {
                Some((n, _)) => eval_shader(ld, g, &n, depth + 1),
                None => {
                    let mut x = Material::default();
                    x.black_diffuse_off();
                    x
                }
            };
            let b = match g.link_into(node, "Shader_001") {
                Some((n, _)) => eval_shader(ld, g, &n, depth + 1),
                None => {
                    let mut x = Material::default();
                    x.black_diffuse_off();
                    x
                }
            };
            // 透明 BSDF との混合はアルファとして扱う
            let at = node_is(g, node, "Shader", "ShaderNodeBsdfTransparent");
            let bt = node_is(g, node, "Shader_001", "ShaderNodeBsdfTransparent");
            if at && !bt {
                let mut r = b;
                r.alpha = Input::c(r.alpha.scalar() * fac);
                return r;
            }
            if bt && !at {
                let mut r = a;
                r.alpha = Input::c(r.alpha.scalar() * (1.0 - fac));
                return r;
            }
            if !(0.02..=0.98).contains(&fac) {
                return if fac < 0.5 { a } else { b };
            }
            ld.warn("Mix Shader はパラメータの線形補間で近似します".into());
            return Material::lerp(&a, &b, fac);
        }
        "ShaderNodeAddShader" => {
            let a = g.link_into(node, "Shader").map(|(n, _)| eval_shader(ld, g, &n, depth + 1));
            let b = g.link_into(node, "Shader_001").map(|(n, _)| eval_shader(ld, g, &n, depth + 1));
            return match (a, b) {
                (Some(a), Some(b)) => {
                    // よくある「BSDF + 発光」は発光を足す
                    let (base, emit) = if a.emission_strength > 0.0 && is_black(&a) { (b, a) } else { (a, b) };
                    let mut r = base;
                    if emit.emission_strength > 0.0 {
                        let e = add(mul(r.emission_color.color(), r.emission_strength), mul(emit.emission_color.color(), emit.emission_strength));
                        let mx = e[0].max(e[1]).max(e[2]).max(1e-8);
                        r.emission_color = if let Input::Tex(_) = emit.emission_color { emit.emission_color } else { Input::rgb(mul(e, 1.0 / mx)) };
                        r.emission_strength = if let Input::Tex(_) = emit.emission_color { emit.emission_strength } else { mx };
                    }
                    r
                }
                (Some(a), None) | (None, Some(a)) => a,
                _ => m,
            };
        }
        other => {
            ld.warn(format!("シェーダー「{}」は未対応のため、灰色の拡散反射にします", other));
        }
    }
    m
}

fn is_black(m: &Material) -> bool {
    matches!(m.base_color, Input::Const(c) if c[0] + c[1] + c[2] < 1e-6) && m.specular_level == 0.0
}

fn node_is(g: &Graph, node: &View, sock: &str, idname: &str) -> bool {
    g.link_into(node, sock).map(|(n, _)| node_idname(&n) == idname).unwrap_or(false)
}

fn read_material(ld: &mut Loader, ma: &View) -> Material {
    if let Some(nt) = ma.deref("nodetree") {
        let g = Graph::new(&nt);
        if let Some(out) = g.output_node(&["ShaderNodeOutputMaterial"]) {
            if let Some((sh, _)) = g.link_into(&out, "Surface") {
                return eval_shader(ld, &g, &sh, 0);
            }
            // サーフェス未接続 = 黒
            let mut m = Material::default();
            m.black_diffuse_off();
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

fn read_world(ld: &mut Loader, w: &View) -> World {
    let mut world = World {
        color: [w.f32_or("horr", 0.05), w.f32_or("horg", 0.05), w.f32_or("horb", 0.05)],
        strength: 1.0,
        env_tex: -1,
        rotation_z: 0.0,
    };
    let Some(nt) = w.deref("nodetree") else { return world };
    let g = Graph::new(&nt);
    let Some(out) = g.output_node(&["ShaderNodeOutputWorld"]) else { return world };
    let Some((bg, _)) = g.link_into(&out, "Surface") else {
        world.color = [0.0; 3];
        return world;
    };
    if node_idname(&bg) != "ShaderNodeBackground" {
        ld.warn(format!("ワールドの「{}」は未対応です（Background ノードのみ）", node_idname(&bg)));
        return world;
    }
    world.strength = eval_float(ld, &g, &bg, "Strength", 1.0);
    match g.link_into(&bg, "Color") {
        Some((src, _)) if node_idname(&src) == "ShaderNodeTexEnvironment" => {
            if let Some(t) = image_node_texture(ld, &src) {
                world.env_tex = t;
                world.color = [1.0; 3];
            }
            // Mapping ノードの Z 回転だけ拾う
            if let Some((mp, _)) = g.link_into(&src, "Vector") {
                if node_idname(&mp) == "ShaderNodeMapping" {
                    if let Some(r) = socket_default(&mp, "Rotation", false) {
                        world.rotation_z = r[2];
                    }
                }
            }
        }
        _ => {
            world.color = eval_rgb(ld, &g, &bg, "Color", world.color);
        }
    }
    world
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
        image::open(&path).with_context(|| format!("{}", path.display()))?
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
