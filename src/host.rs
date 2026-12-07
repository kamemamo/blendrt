//! ホストアプリ（Blender アドオン）から受け取ったデータでシーンを組み立てる。
//!
//! 形状・ライト・カメラは Blender が評価した後のもの（モディファイア・ジオメトリノード・
//! アニメーション込み）を受け取り、マテリアルとワールドだけを .blend から読む。

use crate::blend::BlendFile;
use crate::math::*;
use crate::scene::{
    compute_tangents, load_material_lib, make_light, Camera, Geometry, Light, LightKind, LightShape, MaterialLib,
    Scene, Settings, World,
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
}

struct Instance {
    mesh: usize,
    /// ワールド行列（列ごと）
    matrix: M4,
    /// スロットごとのマテリアル名
    slots: Vec<Option<String>>,
}

pub struct HostScene {
    meshes: Vec<MeshData>,
    instances: Vec<Instance>,
    lights: Vec<Light>,
    camera: Option<Camera>,
    settings: Settings,
    lib: Option<MaterialLib>,
    warnings: Vec<String>,
}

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
            camera: None,
            settings: Settings {
                width: 1920,
                height: 1080,
                samples: 128,
                max_bounces: 12,
                diffuse_bounces: 4,
                glossy_bounces: 4,
                transmission_bounces: 12,
                transparent_bounces: 8,
                clamp_direct: 0.0,
                clamp_indirect: 10.0,
                filter_width: 1.5,
                filter_glossy: 1.0,
                view_transform: "AgX".into(),
                look: String::new(),
                exposure: 0.0,
                gamma: 1.0,
            },
            lib: None,
            warnings: Vec::new(),
        }
    }

    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    pub fn warn(&mut self, s: String) {
        if !self.warnings.contains(&s) {
            self.warnings.push(s);
        }
    }

    /// メッシュを足して番号を返す。添字が範囲外ならエラー
    pub fn add_mesh(&mut self, m: MeshData) -> Result<usize> {
        let (nv, nc) = (m.positions.len() as u32, m.corner_vert.len() as u32);
        if m.corner_normals.len() != m.corner_vert.len() {
            bail!("コーナー法線の数がコーナー数と違います");
        }
        if let Some(uv) = &m.uvs {
            if uv.len() != m.corner_vert.len() {
                bail!("UV の数がコーナー数と違います");
            }
        }
        if m.tri_slot.len() != m.tri_corners.len() {
            bail!("三角形のマテリアル番号の数が三角形の数と違います");
        }
        if m.corner_vert.iter().any(|&v| v >= nv) || m.tri_corners.iter().flatten().any(|&c| c >= nc) {
            bail!("メッシュの添字が範囲外です");
        }
        self.meshes.push(m);
        Ok(self.meshes.len() - 1)
    }

    pub fn add_instance(&mut self, mesh: usize, matrix_row_major: &[f32; 16], slots: Vec<Option<String>>) -> Result<()> {
        if mesh >= self.meshes.len() {
            bail!("メッシュ番号 {mesh} がありません");
        }
        self.instances.push(Instance { mesh, matrix: m4_from_row_major(matrix_row_major), slots });
        Ok(())
    }

    pub fn add_light(&mut self, name: String, kind: LightKind, matrix_row_major: &[f32; 16], shape: LightShape) {
        let m = m4_from_row_major(matrix_row_major);
        self.lights.push(make_light(name, kind, &m, shape));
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

    /// マテリアルとワールドを .blend から読む
    pub fn load_materials(&mut self, path: &Path, world_name: Option<&str>) -> Result<()> {
        let f = BlendFile::open(path)?;
        let lib = load_material_lib(&f, world_name);
        for w in &lib.warnings {
            self.warn(w.clone());
        }
        self.lib = Some(lib);
        Ok(())
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn triangle_count(&self) -> usize {
        self.instances.iter().map(|i| self.meshes[i.mesh].tri_corners.len()).sum()
    }

    /// レンダラーに渡す Scene を作る（インスタンスをワールド座標の三角形に展開する）。
    /// テクスチャはコピーせずに移す
    pub fn into_scene(mut self) -> Result<Scene> {
        let mut sc = self.build()?;
        if let Some(lib) = self.lib.as_mut() {
            sc.textures = std::mem::take(&mut lib.textures);
        }
        Ok(sc)
    }

    fn build(&self) -> Result<Scene> {
        let empty = MaterialLib {
            materials: vec![Default::default()],
            textures: Vec::new(),
            by_name: Default::default(),
            world: World { color: [0.05; 3], strength: 1.0, env_tex: -1, rotation_z: 0.0 },
            warnings: Vec::new(),
        };
        let lib = self.lib.as_ref().unwrap_or(&empty);
        let mut warnings = self.warnings.clone();

        let mut geo = Geometry::default();
        let ntri = self.triangle_count();
        geo.positions.reserve(ntri * 3);
        geo.normals.reserve(ntri * 3);
        geo.uvs.reserve(ntri * 3);
        geo.tangents.reserve(ntri * 3);
        geo.tri_material.reserve(ntri);

        for inst in &self.instances {
            let me = &self.meshes[inst.mesh];
            let m = &inst.matrix;
            // スロット → マテリアル番号
            let slots: Vec<u32> = inst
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
            // 法線は逆転置行列で変換する（余因子行列 × 行列式の符号）
            let det = determinant3(m);
            let flip = det < 0.0;
            let sgn = if flip { -1.0 } else { 1.0 };
            let c = |r: usize, k: usize| m[k][r]; // 行 r, 列 k
            let cof = [
                [c(1, 1) * c(2, 2) - c(1, 2) * c(2, 1), c(1, 2) * c(2, 0) - c(1, 0) * c(2, 2), c(1, 0) * c(2, 1) - c(1, 1) * c(2, 0)],
                [c(0, 2) * c(2, 1) - c(0, 1) * c(2, 2), c(0, 0) * c(2, 2) - c(0, 2) * c(2, 0), c(0, 1) * c(2, 0) - c(0, 0) * c(2, 1)],
                [c(0, 1) * c(1, 2) - c(0, 2) * c(1, 1), c(0, 2) * c(1, 0) - c(0, 0) * c(1, 2), c(0, 0) * c(1, 1) - c(0, 1) * c(1, 0)],
            ];
            let xn = |n: V3| -> V3 {
                // cof[i] は元の行列の i 行目の余因子。逆転置 = cof / det
                normalize(mul(
                    [
                        cof[0][0] * n[0] + cof[0][1] * n[1] + cof[0][2] * n[2],
                        cof[1][0] * n[0] + cof[1][1] * n[1] + cof[1][2] * n[2],
                        cof[2][0] * n[0] + cof[2][1] * n[1] + cof[2][2] * n[2],
                    ],
                    sgn,
                ))
            };
            let wp: Vec<V3> = me.positions.iter().map(|&p| xform_point(m, p)).collect();
            let start = geo.positions.len();
            for (t, tc) in me.tri_corners.iter().enumerate() {
                let mut cs = *tc;
                if flip {
                    cs.swap(1, 2);
                }
                for &corner in &cs {
                    let corner = corner as usize;
                    geo.positions.push(wp[me.corner_vert[corner] as usize]);
                    geo.normals.push(xn(me.corner_normals[corner]));
                    geo.uvs.push(me.uvs.as_ref().map(|u| u[corner]).unwrap_or([0.0, 0.0]));
                }
                let si = me.tri_slot[t] as usize;
                geo.tri_material.push(if slots.is_empty() { 0 } else { slots[si.min(slots.len() - 1)] });
            }
            compute_tangents(&mut geo, start, me.uvs.is_some());
        }
        if geo.tri_count() == 0 {
            bail!("レンダリングできる三角形がありません");
        }

        let st = &self.settings;
        Ok(Scene {
            geometry: geo,
            materials: lib.materials.clone(),
            textures: Vec::new(), // into_scene で移す
            lights: self.lights.clone(),
            camera: self.camera.clone().unwrap_or_else(Camera::default_view),
            has_camera: self.camera.is_some(),
            world: lib.world.clone(),
            settings: Settings {
                width: st.width,
                height: st.height,
                samples: st.samples,
                max_bounces: st.max_bounces,
                diffuse_bounces: st.diffuse_bounces,
                glossy_bounces: st.glossy_bounces,
                transmission_bounces: st.transmission_bounces,
                transparent_bounces: st.transparent_bounces,
                clamp_direct: st.clamp_direct,
                clamp_indirect: st.clamp_indirect,
                filter_width: st.filter_width,
                filter_glossy: st.filter_glossy,
                view_transform: st.view_transform.clone(),
                look: st.look.clone(),
                exposure: st.exposure,
                gamma: st.gamma,
            },
            warnings,
            object_count: self.instances.len(),
        })
    }
}
