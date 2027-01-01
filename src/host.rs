//! ホストアプリ（Blender アドオン）から受け取ったデータでシーンを組み立てる。
//!
//! 形状・ライト・カメラは Blender が評価した後のもの（モディファイア・ジオメトリノード・
//! アニメーション込み）を受け取り、マテリアルとワールドだけを .blend から読む。

use crate::blend::{BlendFile, Files};
use crate::wire::{Rd, Wire, wire};
use crate::math::*;
use crate::scene::{
    adaptive_geometry, compute_tangents, dice::DiceCamera, load_material_lib, make_light, resolve_links, AdaptiveMeshIn, AdaptiveSpec,
    Camera, Dicing, GeoAttr, Geometry, Light, LightKind, LightShape, LinkDef, MaterialLib, ObjLink, Scene, SceneInstance, SceneMesh,
    Settings, World,
};
use anyhow::{bail, Result};
use std::path::Path;

/// 1 つのメッシュ（ローカル座標）。三角形は Blender の loop_triangles そのまま
pub struct MeshData {
    pub positions: Vec<V3>,
    /// コーナー → 頂点
    pub corner_vert: Vec<u32>,
    /// 三角形 → 3 つのコーナー
    pub tri_corners: Vec<[u32; 3]>,
    /// コーナーごとの法線（シャープ辺・カスタム法線込み）
    pub corner_normals: Vec<V3>,
    /// コーナーごとの UV
    pub uvs: Option<Vec<[f32; 2]>>,
    /// 三角形ごとのマテリアルスロット番号
    pub tri_slot: Vec<u32>,
    /// 三角形ごとのフラットな面か（空ならすべてスムーズとして扱う）。フラットな三角形は Cycles と同じく幾何法線で陰影をつける
    pub tri_flat: Vec<bool>,
    /// 属性（名前, float2, コーナーごとの [x, y, z, アルファ]）
    pub attrs: Vec<(String, bool, Vec<[f32; 4]>)>,
    /// 適応的な細分化（段階 26）で、置くときに三角形に分けるメッシュ。あれば三角形・法線は使わない
    pub adaptive: Option<AdaptiveData>,
    /// テクスチャ空間（中心・半径。Blender の評価後のメッシュのもの）。無ければ頂点の範囲
    pub texspace: Option<(V3, V3)>,
    /// 露光の間に変形するとき（段階 122）: 時刻ごとの（頂点の位置, コーナーの法線）。時刻は露光の間を等しく分けたもの
    pub motion: Vec<(Vec<V3>, Vec<V3>)>,
}

/// 適応的な細分化のメッシュ（多角形のまま）と、サブディビジョンモディファイアの設定
pub struct AdaptiveData {
    /// 面の最初のコーナー（面の数 + 1 個）
    pub face_off: Vec<u32>,
    pub face_slot: Vec<u32>,
    pub face_smooth: Vec<bool>,
    pub edges: Vec<[u32; 2]>,
    pub edge_crease: Vec<f32>,
    pub vert_crease: Vec<f32>,
    pub spec: AdaptiveSpec,
}

struct Instance {
    mesh: usize,
    /// ワールド行列（列ごと）
    matrix: M4,
    /// スロットごとのマテリアル名
    slots: Vec<Option<String>>,
    /// Object Info の Random の元
    random: u32,
    /// パスインデックス
    pass_index: u32,
    /// オブジェクト名（ライトリンクで使う）
    name: Option<String>,
    /// オブジェクトの色（Object Info の Color / Alpha）
    color: [f32; 4],
    /// ライトグループ（0 = なし、1 から）
    lightgroup: u32,
    /// Shadow Terminator の（Geometry Offset, Shading Offset）
    terminator: [f32; 2],
    /// 露光の間の動き（段階 122。motion::keys）
    motion: Vec<M4>,
}

/// 形状。data が None なら、レンダラーが持っている同じ key の形状を使う
struct HostMesh {
    key: u64,
    data: Option<MeshData>,
}

pub struct HostScene {
    meshes: Vec<HostMesh>,
    instances: Vec<Instance>,
    lights: Vec<Light>,
    /// ライトリンク・シャドウリンクの指定
    links: Vec<LinkDef>,
    camera: Option<Camera>,
    settings: Settings,
    lib: Option<MaterialLib>,
    /// lib は前回レンダラーに渡したものと同じ（テクスチャを載せ直さない）
    keep_textures: bool,
    warnings: Vec<String>,
    /// 適応的な細分化の Dicing Rate・Max Subdivisions・Offscreen Scale
    dicing: (f32, i32, f32),
    /// 適応的な細分化の細かさを決める視点と画素数（ビューポート。無ければシーンのカメラと出力の画素数）
    dicing_view: Option<(Camera, u32, u32)>,
    /// 手伝う Mac に送れるよう、読んだマテリアルの元を取っておく（段階 87）
    keep_source: bool,
    source: Option<MatSource>,
}

/// マテリアルとワールドの元: .blend の中身・ワールドの名前・外のファイル
struct MatSource {
    blend: Vec<u8>,
    world: Option<String>,
    files: Files,
}

wire!(MeshData { positions, corner_vert, tri_corners, corner_normals, uvs, tri_slot, tri_flat, attrs, adaptive, texspace, motion });
wire!(AdaptiveData { face_off, face_slot, face_smooth, edges, edge_crease, vert_crease, spec });
wire!(Instance { mesh, matrix, slots, random, pass_index, name, color, lightgroup, terminator, motion });
wire!(HostMesh { key, data });
wire!(MatSource { blend, world, files });
// マテリアルは元から読み直す
wire!(HostScene { meshes, instances, lights, links, camera, settings, warnings, dicing, dicing_view, source } skip { lib: None, keep_textures: false, keep_source: false });

/// 行優先の 16 個（mathutils.Matrix の並び）を列ごとの M4 にする
pub fn m4_from_row_major(a: &[f32; 16]) -> M4 {
    let mut m = [[0.0; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            m[c][r] = a[r * 4 + c];
        }
    }
    m
}

impl Default for HostScene {
    fn default() -> Self {
        Self::new()
    }
}

impl HostScene {
    pub fn new() -> Self {
        HostScene {
            meshes: Vec::new(),
            instances: Vec::new(),
            lights: Vec::new(),
            links: Vec::new(),
            camera: None,
            settings: Settings {
                double: false,
                light_fx: Default::default(),
                width: 1920,
                height: 1080,
                samples: 128,
                max_bounces: 12,
                diffuse_bounces: 4,
                glossy_bounces: 4,
                transmission_bounces: 12,
                transparent_bounces: 8,
                min_light_bounces: 0,
                min_transparent_bounces: 0,
                volume_bounces: 0,
                volume_step_rate: 1.0,
                use_light_tree: true,
                clamp_direct: 0.0,
                clamp_indirect: 10.0,
                filter_width: 1.5,
                filter_glossy: 1.0,
                view_transform: "AgX".into(),
                look: String::new(),
                exposure: 0.0,
                gamma: 1.0,
                white_balance: None,
                lightgroups: 0,
                world_lightgroup: 0,
                shutter: Vec::new(),
            },
            lib: None,
            keep_textures: false,
            warnings: Vec::new(),
            dicing: (1.0, 12, 4.0),
            dicing_view: None,
            keep_source: false,
            source: None,
        }
    }

    /// 手伝う Mac に送れるようにする（段階 87）。load_materials の前に呼ぶ
    pub fn keep_source(&mut self) {
        self.keep_source = true;
    }

    /// 手伝う Mac に送る形
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.lib.is_some() && self.source.is_none() || self.meshes.iter().any(|m| m.data.is_none()) {
            bail!("この場面は送れません（使い回した形状かマテリアルがあります）");
        }
        let mut b = Vec::new();
        self.put(&mut b);
        Ok(b)
    }

    /// to_bytes の逆。マテリアルも読む
    pub fn read(r: &mut Rd) -> Result<HostScene> {
        let mut h = HostScene::get(r)?;
        if let Some(s) = h.source.take() {
            let mut f = BlendFile::from_bytes(Path::new("materials.blend"), s.blend)?;
            f.give_files(s.files);
            // 警告は、送った側のものがもう入っている
            h.lib = Some(load_material_lib(&f, s.world.as_deref()));
        }
        Ok(h)
    }

    /// 縦横 2 倍で描いて縮める（段階 130）。設定とカメラを入れ終えてから呼ぶ。適応的な細分化の細かさは、仕上がりの大きさで決める
    #[cfg(target_os = "macos")]
    pub fn set_double(&mut self) {
        let Some(cam) = self.camera.as_mut().filter(|_| !self.settings.double) else { return };
        if self.dicing_view.is_none() {
            self.dicing_view = Some((cam.clone(), self.settings.width, self.settings.height));
        }
        crate::double::setup(&mut self.settings, cam);
    }

    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    pub fn warn(&mut self, s: String) {
        if !self.warnings.contains(&s) {
            self.warnings.push(s);
        }
    }

    /// メッシュを足して番号を返す。添字が範囲外ならエラー。
    /// key（0 以外）を付けると、レンダラーは次からその形状を add_mesh_ref で使い回せる
    /// 適応的な細分化のシーンの設定（Cycles の Dicing Rate（ビューポートでは Viewport の値）・Max Subdivisions・
    /// Offscreen Scale）
    pub fn set_dicing(&mut self, rate: f32, max_level: i32, offscreen_scale: f32) {
        self.dicing = (rate, max_level, offscreen_scale);
    }

    /// 適応的な細分化の細かさを決める視点（ビューポートの視点→ワールド行列・投影行列）と画素数
    pub fn set_dicing_view(&mut self, view_to_world: &[f32; 16], proj: &[f32; 16], clip_start: f32, width: u32, height: u32) {
        let mut cam = Camera::default_view();
        let to_rows = |a: &[f32; 16]| std::array::from_fn(|r| std::array::from_fn(|c| a[r * 4 + c]));
        cam.set_viewport(&to_rows(view_to_world), &to_rows(proj), clip_start);
        self.dicing_view = Some((cam, width.max(1), height.max(1)));
    }

    pub fn add_mesh(&mut self, m: MeshData, key: u64) -> Result<usize> {
        let (nv, nc) = (m.positions.len() as u32, m.corner_vert.len() as u32);
        if let Some(a) = &m.adaptive {
            let nf = a.face_off.len().saturating_sub(1);
            if a.face_off.first() != Some(&0) || a.face_off.last() != Some(&nc) || a.face_off.windows(2).any(|w| w[0] > w[1]) {
                bail!("面のコーナーの並びが合いません");
            }
            if a.face_slot.len() != nf || a.face_smooth.len() != nf {
                bail!("面のマテリアル番号・スムーズの数が面の数と違います");
            }
            if (!a.edge_crease.is_empty() && a.edge_crease.len() != a.edges.len()) || (!a.vert_crease.is_empty() && a.vert_crease.len() != nv as usize)
            {
                bail!("折り目の数が辺・頂点の数と違います");
            }
            if m.corner_vert.iter().any(|&v| v >= nv) || a.edges.iter().flatten().any(|&v| v >= nv) {
                bail!("メッシュの添字が範囲外です");
            }
            if m.uvs.as_ref().is_some_and(|u| u.len() != nc as usize) || m.attrs.iter().any(|a| a.2.len() != nc as usize) {
                bail!("UV・属性の数がコーナー数と違います");
            }
            self.meshes.push(HostMesh { key, data: Some(m) });
            return Ok(self.meshes.len() - 1);
        }
        if m.corner_normals.len() != m.corner_vert.len() {
            bail!("コーナー法線の数がコーナー数と違います");
        }
        if let Some(uv) = &m.uvs {
            if uv.len() != m.corner_vert.len() {
                bail!("UV の数がコーナー数と違います");
            }
        }
        if m.attrs.iter().any(|a| a.2.len() != m.corner_vert.len()) {
            bail!("属性の数がコーナー数と違います");
        }
        if m.tri_slot.len() != m.tri_corners.len() {
            bail!("三角形のマテリアル番号の数が三角形の数と違います");
        }
        if !m.tri_flat.is_empty() && m.tri_flat.len() != m.tri_corners.len() {
            bail!("フラットな面の印の数が三角形の数と違います");
        }
        if m.corner_vert.iter().any(|&v| v >= nv) || m.tri_corners.iter().flatten().any(|&c| c >= nc) {
            bail!("メッシュの添字が範囲外です");
        }
        self.meshes.push(HostMesh { key, data: Some(m) });
        Ok(self.meshes.len() - 1)
    }

    /// レンダラーがすでに持っている形状（前に add_mesh で key を付けて渡したもの）を使う
    pub fn add_mesh_ref(&mut self, key: u64) -> Result<usize> {
        if key == 0 {
            bail!("形状の識別子 0 は使い回せません");
        }
        self.meshes.push(HostMesh { key, data: None });
        Ok(self.meshes.len() - 1)
    }

    /// random は Object Info の Random の元（Cycles の random_id）。
    /// name はライトリンクで受け手・遮る側・発光するものを探す名前、lightgroup はライトグループ（0 = なし）
    #[allow(clippy::too_many_arguments)]
    pub fn add_instance(
        &mut self,
        mesh: usize,
        matrix_row_major: &[f32; 16],
        slots: Vec<Option<String>>,
        random: u32,
        pass_index: u32,
        name: Option<String>,
        lightgroup: u32,
        color: [f32; 4],
        terminator: [f32; 2],
    ) -> Result<()> {
        if mesh >= self.meshes.len() {
            bail!("メッシュ番号 {mesh} がありません");
        }
        self.instances.push(Instance { mesh, matrix: m4_from_row_major(matrix_row_major), slots, random, pass_index, name, lightgroup, color, terminator, motion: Vec::new() });
        Ok(())
    }

    /// 最後に置いた物の、露光の間の動き（段階 122）。露光の間を等しく分けた時刻の、ワールド行列（行優先）の並び
    pub fn set_instance_motion(&mut self, steps: &[[f32; 16]]) -> Result<()> {
        let Some(i) = self.instances.last_mut() else { bail!("動かす物がありません") };
        i.motion = crate::motion::keys(&steps.iter().map(m4_from_row_major).collect::<Vec<_>>());
        Ok(())
    }

    /// 形状 mesh の、露光の間の変形（段階 122）。時刻ごとの（頂点の位置, コーナーの法線）
    pub fn set_mesh_motion(&mut self, mesh: usize, steps: Vec<(Vec<V3>, Vec<V3>)>) -> Result<()> {
        let Some(m) = self.meshes.get_mut(mesh).and_then(|m| m.data.as_mut()) else { bail!("メッシュ番号 {mesh} がありません") };
        if m.adaptive.is_some() || steps.len() < 2 || steps.iter().any(|s| s.0.len() != m.positions.len() || s.1.len() != m.corner_vert.len()) {
            bail!("変形の頂点・コーナーの数が形状と違います");
        }
        m.motion = steps;
        Ok(())
    }

    /// カメラの、露光の間の動き（段階 122）。視点→ワールド行列（行優先）の並び。set_camera の後に呼ぶ
    pub fn set_camera_motion(&mut self, steps: &[[f32; 16]]) {
        if let Some(c) = &mut self.camera {
            c.motion = crate::motion::keys(&steps.iter().map(m4_from_row_major).collect::<Vec<_>>());
        }
    }

    /// シャッターの開き方の曲線（段階 122。露光の始めから終わりまで、等しい間隔の値）
    pub fn set_shutter_curve(&mut self, curve: &[f32]) {
        self.settings.shutter = crate::motion::shutter_table(curve);
    }

    /// lightgroup はライトグループ（0 = なし、1 から）
    pub fn add_light(&mut self, name: String, kind: LightKind, matrix_row_major: &[f32; 16], shape: LightShape, lightgroup: u32) {
        let m = m4_from_row_major(matrix_row_major);
        let mut l = make_light(name, kind, &m, shape);
        l.link.lightgroup = lightgroup;
        self.lights.push(l);
    }

    /// ライトリンク・シャドウリンク: emitter（ライトか発光するオブジェクトの名前）が照らす・影を落とさせる
    /// オブジェクトの（名前, 含める）の並び。None はリンクなし
    pub fn add_light_link(&mut self, def: LinkDef) {
        self.links.push(def);
    }

    /// カメラ（またはビューポート）の視点を、視点→ワールド行列と投影行列で決める
    pub fn set_camera(&mut self, view_to_world: &[f32; 16], proj: &[f32; 16], clip_start: f32, aperture_radius: f32, focus_distance: f32) {
        let mut cam = Camera::default_view();
        let to_rows = |a: &[f32; 16]| {
            let mut m = [[0.0; 4]; 4];
            for r in 0..4 {
                for c in 0..4 {
                    m[r][c] = a[r * 4 + c];
                }
            }
            m
        };
        cam.set_viewport(&to_rows(view_to_world), &to_rows(proj), clip_start);
        cam.aperture_radius = aperture_radius;
        cam.focus_distance = focus_distance;
        self.camera = Some(cam);
    }

    /// カメラの絞りの形（羽根の数・回転・縦横比）と、絞りの回折に使う F 値・焦点距離（mm。0 なら変えない）。
    /// set_camera の後に呼ぶ
    pub fn set_aperture_shape(&mut self, blades: u32, rotation: f32, ratio: f32, fstop: f32, focal_mm: f32) {
        if let Some(cam) = &mut self.camera {
            cam.blades = blades;
            cam.blade_rotation = rotation;
            cam.aperture_ratio = ratio.max(1e-3);
            if fstop > 0.0 {
                cam.fstop = fstop;
            }
            if focal_mm > 0.0 {
                cam.focal_mm = focal_mm;
            }
        }
    }

    /// 描く範囲（ビューポート）とカメラの枠の関係（Camera::frame）を、2 つの投影行列（行優先）から決める。set_camera の後に呼ぶ
    pub fn set_camera_frame(&mut self, view_proj: &[f32; 16], frame_proj: &[f32; 16]) {
        if let Some(cam) = &mut self.camera
            && !cam.ortho
        {
            // 長い辺の半分（tan）と、範囲の中心（tan）
            let half = |p: &[f32; 16]| (1.0 / p[0]).max(1.0 / p[5]);
            let mid = |p: &[f32; 16]| [p[2] / p[0], p[6] / p[5]];
            let (m, a, b) = (half(frame_proj), mid(view_proj), mid(frame_proj));
            cam.frame = [half(view_proj) / m, (a[0] - b[0]) / m, (a[1] - b[1]) / m];
        }
    }

    /// ビューポートの視点のカメラ（段階 110）: カメラだけを取り出し、レンズを画像の大きさにあわせて用意する。警告も返す
    pub fn into_view_camera(self, width: u32, height: u32, draft: bool) -> (Camera, Vec<String>) {
        let mut cam = self.camera.unwrap_or_else(Camera::default_view);
        let mut warnings = self.warnings;
        warnings.extend(cam.prepare_lens(width, height, draft));
        (cam, warnings)
    }

    /// アオリ（ピントの合う面の傾き。ラジアン、右・上）と露光中のピント送り（先の距離。0 = なし、止める時間の割合）。段階 109。set_camera の後に呼ぶ
    pub fn set_focus_fx(&mut self, tilt: [f32; 2], pull: f32, hold: f32) {
        if let Some(cam) = &mut self.camera {
            cam.focus_tilt = tilt.map(|a| crate::scene::tilt_tan(a as f64));
            cam.focus_pull = pull;
            cam.focus_hold = hold;
        }
    }

    /// カメラのレンズ（段階 21）: kind 1〜4 は組み込み、5 は text（pbrt の .dat と同じ形）。set_camera の後に呼ぶ
    pub fn set_lens(&mut self, kind: u32, text: &str, name: &str, dispersion: bool, focal_mm: f32, ghost: crate::lens::Ghost, onion: f32) {
        let design = match kind {
            0 => return,
            5 => match crate::lens::parse(text) {
                Ok(mut d) => {
                    d.name = name.to_string();
                    d
                }
                Err(e) => {
                    self.warn(format!("レンズのファイル {name} を読めないので、薄いレンズで描きます（{e:#}）"));
                    return;
                }
            },
            k => match crate::lens::preset(k) {
                Some(d) => d,
                None => return,
            },
        };
        if let Some(cam) = &mut self.camera {
            cam.lens = Some(crate::lens::LensSpec { design, dispersion, focal_mm, ghost, onion });
        }
    }

    /// マテリアルとワールドを .blend から読む
    pub fn load_materials(&mut self, path: &Path, world_name: Option<&str>) -> Result<()> {
        let mut f = BlendFile::open(path)?;
        if self.keep_source {
            f.keep_files();
        }
        let lib = load_material_lib(&f, world_name);
        self.source = self.keep_source.then(|| {
            let files = f.take_files();
            MatSource { blend: std::mem::take(&mut f.data), world: world_name.map(String::from), files }
        });
        for w in &lib.warnings {
            self.warn(w.clone());
        }
        self.lib = Some(lib);
        self.keep_textures = false;
        Ok(())
    }

    /// 前回レンダラーに渡したマテリアル（テクスチャは GPU に載っている）をもう一度使う
    pub fn reuse_materials(&mut self, lib: MaterialLib) {
        self.lib = Some(lib);
        self.keep_textures = true;
    }

    /// マテリアルを読んだか（load_materials か reuse_materials）
    pub fn has_materials(&self) -> bool {
        self.lib.is_some()
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// 置かれている三角形の数（使い回す形状は数えない）
    pub fn triangle_count(&self) -> usize {
        self.instances
            .iter()
            .filter_map(|i| self.meshes[i.mesh].data.as_ref())
            .map(|m| m.tri_corners.len())
            .sum()
    }

    /// レンダラーに渡す Scene を作る。形状はローカル座標のまま、インスタンスは行列で置く。
    /// テクスチャはコピーせずに移し、テクスチャを抜いたマテリアルの表を返す（次の更新で使い回す）
    pub fn into_scene(mut self) -> Result<(Scene, Option<MaterialLib>)> {
        let mut sc = self.build()?;
        let lib = self.lib.take().map(|mut lib| {
            sc.textures = std::mem::take(&mut lib.textures);
            lib
        });
        Ok((sc, lib))
    }

    fn build(&mut self) -> Result<Scene> {
        let empty = MaterialLib {
            materials: vec![Default::default()],
            textures: Vec::new(),
            by_name: Default::default(),
            world: World { color: [0.05; 3], strength: 1.0, env_tex: -1, rotation_z: 0.0, volume: None, ao_distance: crate::scene::NO_WORLD_AO_DISTANCE, sky: None, sky_tex: -1, sky_sun: [0.0; 4], sampling: 1, map_resolution: 1024, rain: None, kouchu: None, kuuki: None, when: None, day: None },
            warnings: Vec::new(),
        };
        let lib = self.lib.as_ref().unwrap_or(&empty);
        let mut warnings = self.warnings.clone();

        // 形状: コーナーごとに展開する（ローカル座標）。tri_material はスロット番号。
        // 適応的な細分化のメッシュは、置く最初のインスタンスの行列とカメラで三角形に分ける
        let (dcam, dw, dh) = self.dicing_view.clone().unwrap_or_else(|| {
            (self.camera.clone().unwrap_or_else(Camera::default_view), self.settings.width, self.settings.height)
        });
        let dicing = Dicing {
            camera: DiceCamera::new(&dcam, dw, dh, self.dicing.2),
            rate: self.dicing.0,
            max_level: self.dicing.1,
        };
        let meshes = std::mem::take(&mut self.meshes)
            .into_iter()
            .enumerate()
            .map(|(mi, hm)| {
                let geo = hm.data.map(|m| {
                    let mut g = match &m.adaptive {
                    Some(a) => {
                        let mat = self.instances.iter().find(|i| i.mesh == mi).map(|i| i.matrix).unwrap_or_else(identity);
                        let inp = AdaptiveMeshIn {
                            positions: &m.positions,
                            face_off: &a.face_off,
                            corner_vert: &m.corner_vert,
                            face_slot: &a.face_slot,
                            face_smooth: &a.face_smooth,
                            uvs: m.uvs.as_deref(),
                            attrs: &m.attrs,
                            edges: &a.edges,
                            edge_crease: &a.edge_crease,
                            vert_crease: &a.vert_crease,
                        };
                        adaptive_geometry(&inp, &a.spec, &dicing, &mat)
                    }
                    None => mesh_geometry(&m),
                    };
                    if m.texspace.is_some() {
                        g.texspace = m.texspace;
                    }
                    g
                });
                SceneMesh { key: hm.key, geo }
            })
            .collect();

        // ライトリンク: 名前 → セットとマスク
        let link_table: std::collections::HashMap<String, ObjLink> = if self.links.is_empty() {
            Default::default()
        } else {
            let names: Vec<&str> = self.instances.iter().filter_map(|i| i.name.as_deref()).collect();
            resolve_links(&self.links, &names, &mut warnings)
        };
        let instances = self
            .instances
            .iter()
            .map(|inst| {
                // スロット → マテリアル番号
                let mut materials: Vec<u32> = inst
                    .slots
                    .iter()
                    .map(|n| match n {
                        Some(n) => match lib.by_name.get(n) {
                            Some(&i) => i,
                            None => {
                                let w = format!("マテリアル「{n}」が読めないので既定のマテリアルで描きます");
                                if !warnings.contains(&w) {
                                    warnings.push(w);
                                }
                                0
                            }
                        },
                        None => 0,
                    })
                    .collect();
                if materials.is_empty() {
                    materials.push(0);
                }
                let mut link = inst.name.as_deref().and_then(|n| link_table.get(n)).copied().unwrap_or_default();
                link.lightgroup = inst.lightgroup;
                SceneInstance { mesh: inst.mesh, matrix: inst.matrix, materials, random: inst.random, pass_index: inst.pass_index, link, color: inst.color, terminator: inst.terminator, motion: inst.motion.clone() }
            })
            .collect();
        for l in &mut self.lights {
            if let Some(k) = link_table.get(&l.name) {
                l.link.light_mask = k.light_mask;
                l.link.shadow_mask = k.shadow_mask;
            }
        }

        let st = &self.settings;
        Ok(Scene {
            meshes,
            instances,
            objects: Vec::new(),
            object_names: Vec::new(),
            instance_names: Vec::new(),
            keep_textures: self.keep_textures,
            materials: lib.materials.clone(),
            textures: Vec::new(), // into_scene で移す
            lights: self.lights.clone(),
            camera: self.camera.clone().unwrap_or_else(Camera::default_view),
            has_camera: self.camera.is_some(),
            // 雨の波紋と霧のむらの時刻（マテリアルの .blend にはフレームがないので、アドオンが渡した秒を使う）
            world: World {
                rain: lib.world.rain.map(|r| crate::ame::Rain { time: self.settings.light_fx.time, ..r }),
                kuuki: lib.world.kuuki.map(|k| crate::scene::Kuuki { time: self.settings.light_fx.time, ..k }),
                ..lib.world.clone()
            },
            settings: Settings {
                double: st.double,
                light_fx: st.light_fx,
                width: st.width,
                height: st.height,
                samples: st.samples,
                max_bounces: st.max_bounces,
                diffuse_bounces: st.diffuse_bounces,
                glossy_bounces: st.glossy_bounces,
                transmission_bounces: st.transmission_bounces,
                transparent_bounces: st.transparent_bounces,
                min_light_bounces: st.min_light_bounces,
                min_transparent_bounces: st.min_transparent_bounces,
                volume_bounces: st.volume_bounces,
                volume_step_rate: st.volume_step_rate,
                use_light_tree: st.use_light_tree,
                clamp_direct: st.clamp_direct,
                clamp_indirect: st.clamp_indirect,
                filter_width: st.filter_width,
                filter_glossy: st.filter_glossy,
                view_transform: st.view_transform.clone(),
                look: st.look.clone(),
                exposure: st.exposure,
                gamma: st.gamma,
                white_balance: st.white_balance,
                lightgroups: st.lightgroups,
                world_lightgroup: st.world_lightgroup,
                shutter: st.shutter.clone(),
            },
            warnings,
            object_count: self.instances.len(),
        })
    }
}

/// メッシュを三角形のコーナーごとの配列（ローカル座標）にする
fn mesh_geometry(me: &MeshData) -> Geometry {
    let ntri = me.tri_corners.len();
    let mut geo = Geometry::default();
    geo.positions.reserve(ntri * 3);
    geo.normals.reserve(ntri * 3);
    geo.uvs.reserve(ntri * 3);
    geo.tangents.reserve(ntri * 3);
    geo.tri_material.reserve(ntri);
    for (t, tc) in me.tri_corners.iter().enumerate() {
        // フラットな面は三角形の幾何法線（平らでない n 角形では Blender のコーナー法線＝面法線と違う）
        let tri_n = if me.tri_flat.get(t).copied().unwrap_or(false) {
            let p = tc.map(|c| me.positions[me.corner_vert[c as usize] as usize]);
            let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            (length(n) > 0.0).then(|| normalize(n))
        } else {
            None
        };
        for &corner in tc {
            let corner = corner as usize;
            geo.verts.push(me.corner_vert[corner]);
            geo.positions.push(me.positions[me.corner_vert[corner] as usize]);
            geo.normals.push(tri_n.unwrap_or_else(|| normalize(me.corner_normals[corner])));
            geo.uvs.push(me.uvs.as_ref().map(|u| u[corner]).unwrap_or([0.0, 0.0]));
        }
        geo.tri_material.push(me.tri_slot[t]);
        geo.flat.push(me.tri_flat.get(t).copied().unwrap_or(false));
    }
    if me.motion.len() >= 2 {
        let mut d = crate::motion::Deform::default();
        for (pos, cn) in &me.motion {
            let (mut p, mut n) = (Vec::with_capacity(ntri * 3), Vec::with_capacity(ntri * 3));
            for (t, tc) in me.tri_corners.iter().enumerate() {
                let q = tc.map(|c| pos[me.corner_vert[c as usize] as usize]);
                let f = cross(sub(q[1], q[0]), sub(q[2], q[0]));
                let flat = me.tri_flat.get(t).copied().unwrap_or(false) && length(f) > 0.0;
                p.extend(q);
                n.extend(tc.map(|c| normalize(if flat { f } else { cn[c as usize] })));
            }
            d.positions.push(p);
            d.normals.push(n);
        }
        geo.deform = Some(d);
    }
    geo.nverts = me.positions.len() as u32;
    compute_tangents(&mut geo, 0, me.uvs.is_some());
    geo.has_uv = me.uvs.is_some();
    geo.attrs = me
        .attrs
        .iter()
        .map(|(name, float2, vals)| GeoAttr {
            name: name.clone(),
            float2: *float2,
            data: me.tri_corners.iter().flat_map(|tc| tc.map(|c| vals[c as usize])).collect(),
        })
        .collect();
    geo
}
