//! blendrt を Blender のアドオンから呼ぶための Python モジュール（blendrt_core）。
//!
//! 使い方（Python）:
//!   sc = blendrt_core.Scene()
//!   m = sc.add_mesh(positions, corner_vert, tri_corners, corner_normals, uvs, tri_slot)  # numpy 配列
//!   sc.add_instance(m, matrix16, ["Material", None])
//!   sc.add_light(...); sc.set_camera(...); sc.set_settings(...); sc.load_materials(path, world)
//!   r = blendrt_core.Renderer(sc)      # GPU に載せる（sc は使い切り）
//!   r.render(8)                        # 8 サンプル足す（GIL を離すので UI は止まらない）
//!   px = r.read("auto")                # float32 RGBA（上の行から）の bytes
//!
//! ビューポートの更新:
//!   sc.add_mesh(..., key=12)           # 識別子を付けて渡した形状は GPU に残る
//!   sc2.add_mesh_ref(12)               # 次のシーンでは配列を渡さずに使い回す
//!   r.update(sc2)                      # 変わったところだけ載せ直す（マテリアルを読まなければ前回のまま）

use blendrt::host::{AdaptiveData, HostScene, MeshData};
use blendrt::scene::AdaptiveSpec;
use blendrt::scene::{LightKind, LightShape, MaterialLib};
use blendrt::{adaptive, denoise, double, part, post, share};
use pyo3::buffer::{Element, PyBuffer};
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn err(e: anyhow::Error) -> PyErr {
    PyRuntimeError::new_err(format!("{e:#}"))
}

/// numpy 配列など（バッファプロトコル）を Vec にコピーする
fn to_vec<T: Element + Copy>(py: Python<'_>, obj: &Bound<'_, PyAny>, what: &str) -> PyResult<Vec<T>> {
    let buf = PyBuffer::<T>::get(obj).map_err(|e| PyValueError::new_err(format!("{what}: {e}")))?;
    buf.to_vec(py)
}

fn chunks<const N: usize, T: Copy + Default>(v: Vec<T>, what: &str) -> PyResult<Vec<[T; N]>> {
    if v.len() % N != 0 {
        return Err(PyValueError::new_err(format!("{what} の長さが {N} の倍数ではありません")));
    }
    Ok(v.chunks_exact(N).map(|c| std::array::from_fn(|i| c[i])).collect())
}

fn mat16(v: Vec<f32>, what: &str) -> PyResult<[f32; 16]> {
    v.try_into().map_err(|_| PyValueError::new_err(format!("{what} は 16 個の数が必要です")))
}

fn lock<'a, T>(m: &'a Mutex<T>) -> std::sync::MutexGuard<'a, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Scene
// ---------------------------------------------------------------------------

/// レンダラーに渡す前のシーン（形状・ライト・カメラ・設定・マテリアル）
#[pyclass(name = "Scene")]
struct PyScene {
    inner: Mutex<Option<HostScene>>,
}

impl PyScene {
    fn with<R>(&self, f: impl FnOnce(&mut HostScene) -> PyResult<R>) -> PyResult<R> {
        let mut g = lock(&self.inner);
        let h = g.as_mut().ok_or_else(|| PyRuntimeError::new_err("この Scene はもう Renderer に渡しました"))?;
        f(h)
    }
}

#[pymethods]
impl PyScene {
    #[new]
    fn new() -> Self {
        PyScene { inner: Mutex::new(Some(HostScene::new())) }
    }

    /// メッシュを足して番号を返す。
    /// positions: float32 (頂点数×3), corner_vert: int32 (コーナー数),
    /// tri_corners: int32 (三角形数×3), corner_normals: float32 (コーナー数×3),
    /// uvs: float32 (コーナー数×2) か None, tri_slot: int32 (三角形数)。
    /// key（0 以外）を付けると、次からは add_mesh_ref(key) で GPU に載っている形状を使い回せる。
    /// attrs は Attribute / Color Attribute ノードが読む属性の（名前, float2, float32 (コーナー数×4)）の並び。
    /// 値は [x, y, z, アルファ]（float は (f, f, f, 1)、float2 は (x, y, 0, 1)、色はリニア）。
    /// tri_flat: int32 (三角形数) か None。0 以外の三角形はフラットな面で、Cycles と同じく三角形の幾何法線で陰影をつける
    /// texspace: Blender の評価後のメッシュのテクスチャ空間 ((中心), (半径)) か None（頂点の範囲から作る）
    #[pyo3(signature = (positions, corner_vert, tri_corners, corner_normals, uvs, tri_slot, key=0, attrs=None, tri_flat=None, texspace=None))]
    #[allow(clippy::too_many_arguments)]
    fn add_mesh(
        &self,
        py: Python<'_>,
        positions: &Bound<'_, PyAny>,
        corner_vert: &Bound<'_, PyAny>,
        tri_corners: &Bound<'_, PyAny>,
        corner_normals: &Bound<'_, PyAny>,
        uvs: Option<&Bound<'_, PyAny>>,
        tri_slot: &Bound<'_, PyAny>,
        key: u64,
        attrs: Option<Vec<(String, bool, Bound<'_, PyAny>)>>,
        tri_flat: Option<&Bound<'_, PyAny>>,
        texspace: Option<([f32; 3], [f32; 3])>,
    ) -> PyResult<usize> {
        let positions = chunks::<3, f32>(to_vec(py, positions, "positions")?, "positions")?;
        let corner_vert: Vec<u32> = to_vec::<i32>(py, corner_vert, "corner_vert")?.into_iter().map(|v| v.max(0) as u32).collect();
        let tri: Vec<u32> = to_vec::<i32>(py, tri_corners, "tri_corners")?.into_iter().map(|v| v.max(0) as u32).collect();
        let tri_corners = chunks::<3, u32>(tri, "tri_corners")?;
        let corner_normals = chunks::<3, f32>(to_vec(py, corner_normals, "corner_normals")?, "corner_normals")?;
        let uvs = match uvs {
            Some(u) => Some(chunks::<2, f32>(to_vec(py, u, "uvs")?, "uvs")?),
            None => None,
        };
        let tri_slot: Vec<u32> = to_vec::<i32>(py, tri_slot, "tri_slot")?.into_iter().map(|v| v.max(0) as u32).collect();
        let mut av = Vec::new();
        for (name, float2, data) in attrs.unwrap_or_default() {
            let d = chunks::<4, f32>(to_vec(py, &data, "attrs")?, "attrs")?;
            av.push((name, float2, d));
        }
        let tri_flat: Vec<bool> = match tri_flat {
            Some(t) => to_vec::<i32>(py, t, "tri_flat")?.into_iter().map(|v| v != 0).collect(),
            None => Vec::new(),
        };
        let m = MeshData { positions, corner_vert, tri_corners, corner_normals, uvs, tri_slot, tri_flat, attrs: av, adaptive: None, texspace, motion: Vec::new() };
        self.with(|h| h.add_mesh(m, key).map_err(err))
    }

    /// 適応的な細分化（段階 26）のメッシュを足して番号を返す。細分化する前のメッシュ（Blender の
    /// evaluated_geometry().mesh_base）を多角形のまま渡し、置くときにカメラ・オブジェクトの行列で三角形に分ける。
    /// face_sizes: int32 (面の数、面ごとの角の数), face_slot: int32 (面の数), face_smooth: int32 (面の数),
    /// edges: int32 (辺の数×2), edge_crease: float32 (辺の数) か None, vert_crease: float32 (頂点の数) か None。
    /// subdiv は (catmull, uv_smooth, boundary_smooth, use_creases, pixel, size)（uv_smooth・boundary_smooth は DNA の数）
    #[pyo3(signature = (positions, corner_vert, face_sizes, face_slot, face_smooth, uvs, edges, edge_crease, vert_crease, subdiv, key=0, attrs=None, texspace=None))]
    #[allow(clippy::too_many_arguments)]
    fn add_mesh_adaptive(
        &self,
        py: Python<'_>,
        positions: &Bound<'_, PyAny>,
        corner_vert: &Bound<'_, PyAny>,
        face_sizes: &Bound<'_, PyAny>,
        face_slot: &Bound<'_, PyAny>,
        face_smooth: &Bound<'_, PyAny>,
        uvs: Option<&Bound<'_, PyAny>>,
        edges: &Bound<'_, PyAny>,
        edge_crease: Option<&Bound<'_, PyAny>>,
        vert_crease: Option<&Bound<'_, PyAny>>,
        subdiv: (bool, i32, i32, bool, bool, f32),
        key: u64,
        attrs: Option<Vec<(String, bool, Bound<'_, PyAny>)>>,
        texspace: Option<([f32; 3], [f32; 3])>,
    ) -> PyResult<usize> {
        let positions = chunks::<3, f32>(to_vec(py, positions, "positions")?, "positions")?;
        let corner_vert: Vec<u32> = to_vec::<i32>(py, corner_vert, "corner_vert")?.into_iter().map(|v| v.max(0) as u32).collect();
        let mut face_off = vec![0u32];
        for n in to_vec::<i32>(py, face_sizes, "face_sizes")? {
            let last = *face_off.last().unwrap();
            face_off.push(last + n.max(0) as u32);
        }
        let face_slot: Vec<u32> = to_vec::<i32>(py, face_slot, "face_slot")?.into_iter().map(|v| v.max(0) as u32).collect();
        let face_smooth: Vec<bool> = to_vec::<i32>(py, face_smooth, "face_smooth")?.into_iter().map(|v| v != 0).collect();
        let uvs = match uvs {
            Some(u) => Some(chunks::<2, f32>(to_vec(py, u, "uvs")?, "uvs")?),
            None => None,
        };
        let e: Vec<u32> = to_vec::<i32>(py, edges, "edges")?.into_iter().map(|v| v.max(0) as u32).collect();
        let edges = chunks::<2, u32>(e, "edges")?;
        let edge_crease = match edge_crease {
            Some(c) => to_vec::<f32>(py, c, "edge_crease")?,
            None => Vec::new(),
        };
        let vert_crease = match vert_crease {
            Some(c) => to_vec::<f32>(py, c, "vert_crease")?,
            None => Vec::new(),
        };
        let mut av = Vec::new();
        for (name, float2, data) in attrs.unwrap_or_default() {
            let d = chunks::<4, f32>(to_vec(py, &data, "attrs")?, "attrs")?;
            av.push((name, float2, d));
        }
        let (catmull, uv_smooth, boundary_smooth, use_creases, pixel, size) = subdiv;
        let adaptive = AdaptiveData {
            face_off,
            face_slot,
            face_smooth,
            edges,
            edge_crease,
            vert_crease,
            spec: AdaptiveSpec { catmull, uv_smooth, boundary_smooth, use_creases, pixel, size },
        };
        let m = MeshData {
            positions,
            corner_vert,
            tri_corners: Vec::new(),
            corner_normals: Vec::new(),
            uvs,
            tri_slot: Vec::new(),
            tri_flat: Vec::new(),
            attrs: av,
            adaptive: Some(adaptive),
            texspace,
            motion: Vec::new(),
        };
        self.with(|h| h.add_mesh(m, key).map_err(err))
    }

    /// 適応的な細分化の細かさを決める視点（ビューポート）: 視点→ワールド行列・投影行列（行優先の 16 個）、
    /// ニアクリップ、画素数
    fn set_dicing_view(&self, view_to_world: Vec<f32>, proj: Vec<f32>, clip_start: f32, width: u32, height: u32) -> PyResult<()> {
        let v = mat16(view_to_world, "view_to_world")?;
        let p = mat16(proj, "proj")?;
        self.with(|h| {
            h.set_dicing_view(&v, &p, clip_start, width, height);
            Ok(())
        })
    }

    /// 適応的な細分化のシーンの設定: Dicing Rate（ビューポートでは Viewport の値）・Max Subdivisions・Offscreen Scale
    fn set_dicing(&self, rate: f32, max_subdivisions: i32, offscreen_scale: f32) -> PyResult<()> {
        self.with(|h| {
            h.set_dicing(rate, max_subdivisions, offscreen_scale);
            Ok(())
        })
    }

    /// 最後に add_instance で置いた物の、露光の間の動き（段階 122）: 露光の間を等しく分けた時刻のワールド行列（行優先の 16 個ずつ）
    fn set_instance_motion(&self, steps: Vec<Vec<f32>>) -> PyResult<()> {
        let s = steps.into_iter().map(|m| mat16(m, "steps")).collect::<PyResult<Vec<_>>>()?;
        self.with(|h| h.set_instance_motion(&s).map_err(err))
    }

    /// カメラの、露光の間の動き（段階 122）: 視点→ワールド行列（行優先の 16 個ずつ）。set_camera の後に呼ぶ
    fn set_camera_motion(&self, steps: Vec<Vec<f32>>) -> PyResult<()> {
        let s = steps.into_iter().map(|m| mat16(m, "steps")).collect::<PyResult<Vec<_>>>()?;
        self.with(|h| {
            h.set_camera_motion(&s);
            Ok(())
        })
    }

    /// 形状の、露光の間の変形（段階 122）: 時刻ごとの（頂点の位置 float32 (頂点数×3), コーナーの法線 float32 (コーナー数×3)）
    fn set_mesh_motion(&self, py: Python<'_>, mesh: usize, steps: Vec<(Bound<'_, PyAny>, Bound<'_, PyAny>)>) -> PyResult<()> {
        let mut v = Vec::with_capacity(steps.len());
        for (p, n) in steps {
            v.push((chunks::<3, f32>(to_vec(py, &p, "positions")?, "positions")?, chunks::<3, f32>(to_vec(py, &n, "corner_normals")?, "corner_normals")?));
        }
        self.with(|h| h.set_mesh_motion(mesh, v).map_err(err))
    }

    /// シャッターの開き方の曲線（段階 122）: 露光の始めから終わりまで、等しい間隔の値
    fn set_shutter_curve(&self, curve: Vec<f32>) -> PyResult<()> {
        self.with(|h| {
            h.set_shutter_curve(&curve);
            Ok(())
        })
    }

    /// レンダラーの GPU に載っている形状（前に key を付けて渡したもの）を使う。番号を返す
    fn add_mesh_ref(&self, key: u64) -> PyResult<usize> {
        self.with(|h| h.add_mesh_ref(key).map_err(err))
    }

    /// メッシュを置く。matrix は行優先の 16 個（mathutils の並び）、slots はスロットごとのマテリアル名。
    /// random_id は複製のインスタンスの乱数（DepsgraphObjectInstance.random_id）。無ければ name から Cycles と同じく作る
    /// pass_index はオブジェクトのパスインデックス（Object Index パス用）。
    /// name はライトリンクでも使う。lightgroup はライトグループの番号（0 = なし、1 から）。
    /// color はオブジェクトの色（Object Info の Color / Alpha）。
    /// terminator は Shadow Terminator の（Geometry Offset, Shading Offset）
    #[pyo3(signature = (mesh, matrix, slots, random_id=None, name=None, pass_index=0, lightgroup=0, color=[1.0, 1.0, 1.0, 1.0], terminator=(0.1, 0.0)))]
    #[allow(clippy::too_many_arguments)]
    fn add_instance(
        &self,
        mesh: usize,
        matrix: Vec<f32>,
        slots: Vec<Option<String>>,
        random_id: Option<u32>,
        name: Option<String>,
        pass_index: u32,
        lightgroup: u32,
        color: [f32; 4],
        terminator: (f32, f32),
    ) -> PyResult<()> {
        let m = mat16(matrix, "matrix")?;
        let random = random_id.unwrap_or_else(|| name.as_deref().map(blendrt::scene::object_random_id).unwrap_or(0));
        self.with(|h| h.add_instance(mesh, &m, slots, random, pass_index, name, lightgroup, color, [terminator.0, terminator.1]).map_err(err))
    }

    /// ライトリンク・シャドウリンク。emitter はライトか発光するオブジェクトの名前、
    /// receivers / blockers は（オブジェクト名, 含める）の並び（子コレクションまでたどったもの。None はリンクなし）
    #[pyo3(signature = (emitter, receivers=None, blockers=None))]
    fn add_light_link(&self, emitter: String, receivers: Option<Vec<(String, bool)>>, blockers: Option<Vec<(String, bool)>>) -> PyResult<()> {
        self.with(|h| {
            h.add_light_link(blendrt::scene::LinkDef { emitter, receivers, blockers });
            Ok(())
        })
    }

    /// ライトを足す。kind は POINT / SUN / SPOT / AREA、strength は 色 × 強さ（W, サンは W/m²）、temperature は色温度（K。0 = 使わない）。
    /// flame（高さ m, 太さ m, 光度 cd, 色温度 K）を渡すと、点のライトを炎にする（段階 36）。
    /// flicker（光度のゆらぎの大きさ, 空気の流れ m/s）は炎のゆらぎ（段階 44）。akari は灯のスペクトル（段階 73。0 = なし、1〜7）。
    /// hanabi は花火の玉の設定（段階 68。名前と値の並びの組。段階 90 でアドオンからも渡す）
    #[pyo3(signature = (name, kind, matrix, strength, radius=0.0, spot_size=0.785, spot_blend=0.15, sun_angle=0.00918, size_x=1.0, size_y=1.0, ellipse=false, soft_falloff=true, lightgroup=0, temperature=0.0, flame=None, flicker=None, akari=0, hanabi=None))]
    #[allow(clippy::too_many_arguments)]
    fn add_light(
        &self,
        name: String,
        kind: &str,
        matrix: Vec<f32>,
        strength: [f32; 3],
        radius: f32,
        spot_size: f32,
        spot_blend: f32,
        sun_angle: f32,
        size_x: f32,
        size_y: f32,
        ellipse: bool,
        soft_falloff: bool,
        lightgroup: u32,
        temperature: f32,
        flame: Option<[f32; 4]>,
        flicker: Option<[f32; 2]>,
        akari: u32,
        hanabi: Option<Vec<(String, Vec<f64>)>>,
    ) -> PyResult<()> {
        let kind = match kind {
            "POINT" => LightKind::Point,
            "SUN" => LightKind::Sun,
            "SPOT" => LightKind::Spot,
            "AREA" => LightKind::Area,
            k => return Err(PyValueError::new_err(format!("ライトの種類 {k} は未対応です"))),
        };
        let m = mat16(matrix, "matrix")?;
        let flame = flame.map(|f| blendrt::scene::Flame { height: f[0], width: f[1], candela: f[2], temperature: f[3], flicker: flicker.map_or(0.0, |k| k[0]), draught: flicker.map_or(0.0, |k| k[1]), ..Default::default() });
        let shape = LightShape { strength, radius, spot_size, spot_blend, sun_angle, size_x, size_y, ellipse, soft_falloff, temperature, akari, flame, hanabi: hanabi.and_then(|p| blendrt::hanabi::Shell::from_props(&p)) };
        self.with(|h| {
            h.add_light(name, kind, &m, shape, lightgroup);
            Ok(())
        })
    }

    /// 視点。view_to_world と proj（Blender の投影行列）は行優先の 16 個
    #[pyo3(signature = (view_to_world, proj, clip_start, aperture_radius=0.0, focus_distance=10.0))]
    fn set_camera(&self, view_to_world: Vec<f32>, proj: Vec<f32>, clip_start: f32, aperture_radius: f32, focus_distance: f32) -> PyResult<()> {
        let v = mat16(view_to_world, "view_to_world")?;
        let p = mat16(proj, "proj")?;
        self.with(|h| {
            h.set_camera(&v, &p, clip_start, aperture_radius, focus_distance);
            Ok(())
        })
    }

    /// 描く範囲（ビューポート）とカメラの枠の投影行列（段階 110。猫目ボケを枠の中の位置で決める）。set_camera の後に呼ぶ
    fn set_camera_frame(&self, view_proj: Vec<f32>, frame_proj: Vec<f32>) -> PyResult<()> {
        let v = mat16(view_proj, "view_proj")?;
        let f = mat16(frame_proj, "frame_proj")?;
        self.with(|h| {
            h.set_camera_frame(&v, &f);
            Ok(())
        })
    }

    /// アオリ（ピントの合う面の傾き。ラジアン、右・上）と露光中のピント送り（段階 109）
    #[pyo3(signature = (tilt, pull=0.0, hold=0.0))]
    fn set_focus_fx(&self, tilt: [f32; 2], pull: f32, hold: f32) -> PyResult<()> {
        self.with(|h| {
            h.set_focus_fx(tilt, pull, hold);
            Ok(())
        })
    }

    /// カメラの絞りの形（羽根の数・回転（ラジアン）・縦横比）と、絞りの回折に使う F 値・焦点距離（mm）。
    /// set_camera の後に呼ぶ
    #[pyo3(signature = (blades=0, rotation=0.0, ratio=1.0, fstop=0.0, focal_mm=0.0))]
    fn set_aperture_shape(&self, blades: u32, rotation: f32, ratio: f32, fstop: f32, focal_mm: f32) -> PyResult<()> {
        self.with(|h| {
            h.set_aperture_shape(blades, rotation, ratio, fstop, focal_mm);
            Ok(())
        })
    }

    /// カメラのレンズ（段階 21）: kind 0 なし, 5 = text、ほかは組み込み（lens.rs の PRESETS の番号）。text は（pbrt の .dat と同じ形）。set_camera の後に呼ぶ。
    /// ghost_rays はゴースト（段階 23）の 1 サンプルごとの光線の数（0 = 描かない）、ghost_coating 0 なし / 1 単層 / 2 3 層、
    /// ghost_sensor はセンサーの反射率（段階 24）、onion は玉ねぎボケの強さ（段階 112）
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (kind, text="", name="", dispersion=true, focal_mm=50.0, ghost_rays=0, ghost_coating=1, ghost_gain=1.0, ghost_sensor=0.0, onion=1.0))]
    fn set_lens(
        &self,
        kind: u32,
        text: &str,
        name: &str,
        dispersion: bool,
        focal_mm: f32,
        ghost_rays: u32,
        ghost_coating: u32,
        ghost_gain: f32,
        ghost_sensor: f32,
        onion: f32,
    ) -> PyResult<()> {
        self.with(|h| {
            let ghost = blendrt::lens::Ghost { rays: ghost_rays, coating: ghost_coating, gain: ghost_gain, sensor: ghost_sensor };
            h.set_lens(kind, text, name, dispersion, focal_mm, ghost, onion);
            Ok(())
        })
    }

    /// blendrt 独自の光（描画の中でかけるもの）: 霧（光の筋）・猫目ボケ・すべてのガラスに足す分散・
    /// コースティクスの光子（caustic_photons = 1 サンプルごとの光子の数。0 = 使わない）・スペクトルで描くか（spectral。段階 32）・
    /// 夜の目（段階 37。強さ・青み・ぼけ）・雨の波紋と炎のゆらぎの時刻（秒）・光の来る向きの学習（段階 43。学習した向きを選ぶ確率）・
    /// 1 フレームの長さ（秒。炎のゆらぎの露光時間に使う）・拡散の後でもバンプを計算するか（bump_all。段階 70）・
    /// 場所で変わるボリュームをレイマーチングで描くか（vol_march。段階 81）・
    /// 小さな灯のボケを灯の側から描くか（lamp_bokeh。段階 113）・ポジフィルムの番号と露出の補正・層どうしの影響・色補正フィルター・表示の露出（film。段階 115）・
    /// 偏光を計算するか（polar）と、PL フィルターの有無・向き（rad。段階 121）
    #[pyo3(signature = (fog_density=0.0, fog_color=[1.0, 1.0, 1.0], fog_anisotropy=0.0, fog_radius=100.0, cat_eye=0.0, dispersion=0.0,
                        caustic_photons=0, caustic_radius=1.0, caustic_roughness=0.1, spectral=false,
                        night_eye=0.0, night_blue=0.5, night_blur=1.0, time=0.0, guide=0.0, frame_len=0.0, bump_all=false,
                        vol_march=false, lamp_bokeh=true, film=0, film_ev=0.0, film_inter=1.0, film_kelvin=6500.0, film_view=0.0, film_push=0.0, film_grain=0.0, film_lowcon=0.0,
                        film_gate=36.0, polar=false, pl=true, pl_angle=0.0))]
    #[allow(clippy::too_many_arguments)]
    fn set_light_fx(
        &self,
        fog_density: f32,
        fog_color: [f32; 3],
        fog_anisotropy: f32,
        fog_radius: f32,
        cat_eye: f32,
        dispersion: f32,
        caustic_photons: u32,
        caustic_radius: f32,
        caustic_roughness: f32,
        spectral: bool,
        night_eye: f32,
        night_blue: f32,
        night_blur: f32,
        time: f32,
        guide: f32,
        frame_len: f32,
        bump_all: bool,
        vol_march: bool,
        lamp_bokeh: bool,
        film: u32,
        film_ev: f32,
        film_inter: f32,
        film_kelvin: f32,
        film_view: f32,
        film_push: f32,
        film_grain: f32,
        film_lowcon: f32,
        film_gate: f32,
        polar: bool,
        pl: bool,
        pl_angle: f32,
    ) -> PyResult<()> {
        self.with(|h| {
            h.settings_mut().light_fx = blendrt::scene::LightFx {
                fog_density,
                fog_color,
                fog_anisotropy,
                fog_radius,
                cat_eye,
                dispersion,
                caustic_photons,
                caustic_radius,
                caustic_roughness,
                spectral,
                night_eye,
                night_blue,
                night_blur,
                time,
                guide,
                frame_len,
                bump_all,
                vol_march,
                no_lamp_bokeh: !lamp_bokeh,
                film: blendrt::film::Setup {
                    id: film,
                    ev: film_ev,
                    inter: film_inter,
                    kelvin: film_kelvin,
                    view: film_view,
                    push: film_push,
                    grain: film_grain,
                    lowcon: film_lowcon,
                    gate: film_gate,
                    seed: blendrt::film::seed(time),
                },
                polar,
                pl,
                pl_angle,
            };
            Ok(())
        })
    }

    /// 描画の設定（Cycles の値）
    #[pyo3(signature = (width, height, samples=128, max_bounces=12, diffuse_bounces=4, glossy_bounces=4, transmission_bounces=12, transparent_bounces=8, clamp_direct=0.0, clamp_indirect=10.0, filter_width=1.5, filter_glossy=1.0, volume_bounces=0, volume_step_rate=1.0, use_light_tree=true, min_light_bounces=0, min_transparent_bounces=0))]
    #[allow(clippy::too_many_arguments)]
    fn set_settings(
        &self,
        width: u32,
        height: u32,
        samples: u32,
        max_bounces: u32,
        diffuse_bounces: u32,
        glossy_bounces: u32,
        transmission_bounces: u32,
        transparent_bounces: u32,
        clamp_direct: f32,
        clamp_indirect: f32,
        filter_width: f32,
        filter_glossy: f32,
        volume_bounces: u32,
        volume_step_rate: f32,
        use_light_tree: bool,
        min_light_bounces: u32,
        min_transparent_bounces: u32,
    ) -> PyResult<()> {
        self.with(|h| {
            let s = h.settings_mut();
            s.min_light_bounces = min_light_bounces;
            s.min_transparent_bounces = min_transparent_bounces;
            s.use_light_tree = use_light_tree;
            s.volume_bounces = volume_bounces;
            s.volume_step_rate = volume_step_rate.max(0.01);
            s.width = width.max(1);
            s.height = height.max(1);
            s.samples = samples.max(1);
            s.max_bounces = max_bounces;
            s.diffuse_bounces = diffuse_bounces;
            s.glossy_bounces = glossy_bounces;
            s.transmission_bounces = transmission_bounces;
            s.transparent_bounces = transparent_bounces;
            s.clamp_direct = clamp_direct;
            s.clamp_indirect = clamp_indirect;
            s.filter_width = filter_width;
            s.filter_glossy = filter_glossy;
            Ok(())
        })
    }

    /// 縦横 2 倍の大きさで、サンプルを 1/4 にして描き、デノイズしてから縮める（段階 130）。ほかの設定を全部入れてから呼ぶ
    fn set_double(&self) -> PyResult<()> {
        self.with(|h| {
            h.set_double();
            Ok(())
        })
    }

    /// ライトグループのパスを作る: count はグループの数、world はワールドのグループ（0 = なし、1 から）
    #[pyo3(signature = (count, world=0))]
    fn set_lightgroups(&self, count: u32, world: u32) -> PyResult<()> {
        self.with(|h| {
            let s = h.settings_mut();
            s.lightgroups = count.min(64);
            s.world_lightgroup = world;
            Ok(())
        })
    }

    /// マテリアルとワールドを .blend から読む（world はワールドの名前）
    #[pyo3(signature = (path, world=None))]
    fn load_materials(&self, py: Python<'_>, path: PathBuf, world: Option<String>) -> PyResult<()> {
        let mut g = lock(&self.inner);
        let h = g.as_mut().ok_or_else(|| PyRuntimeError::new_err("この Scene はもう Renderer に渡しました"))?;
        py.detach(|| h.load_materials(&path, world.as_deref())).map_err(err)
    }

    /// 手伝う Mac に送れるようにする（段階 87）。load_materials の前に呼ぶ
    fn keep_source(&self) -> PyResult<()> {
        self.with(|h| {
            h.keep_source();
            Ok(())
        })
    }

    /// 警告（未対応の機能など）
    fn add_warning(&self, text: String) -> PyResult<()> {
        self.with(|h| {
            h.warn(text);
            Ok(())
        })
    }

    fn warnings(&self) -> PyResult<Vec<String>> {
        self.with(|h| Ok(h.warnings().to_vec()))
    }

    fn triangle_count(&self) -> PyResult<usize> {
        self.with(|h| Ok(h.triangle_count()))
    }
}

// ---------------------------------------------------------------------------
// Renderer
// ---------------------------------------------------------------------------

/// Metal のオブジェクトはスレッドをまたいで使える。同時に使わないよう Mutex で守る
struct State {
    r: blendrt::metal::Renderer,
    /// 読むときにかける効果（ブルーム・光芒・色収差・周辺減光・絞りの回折）
    post: blendrt::effects::PostFx,
    /// 絞りの回折に使う絞り（F12 のときだけ。カメラから）
    aperture: Option<blendrt::diffraction::Aperture>,
    /// 前回読んだマテリアル（テクスチャは GPU にある）。マテリアルを読まない更新で使い回す
    lib: Option<MaterialLib>,
    /// 手伝う Mac に送る場面（段階 87。start_share まで持つ）と、そのときに合わせる描く窓・フィルム
    scene: Option<Vec<u8>>,
    window: Option<[u32; 4]>,
    film: Option<blendrt::metal::Film>,
    share: Option<Share>,
    /// きれいになった所から止めて描いている途中の状態（段階 129）
    early: Option<adaptive::Adaptive>,
    /// 縦横 2 倍で描いて縮める（段階 130）。size・窓・読む絵は、縮めた大きさ
    double: bool,
    /// 一日を一度に描く（段階 92）とき、Combined に入れる時刻の番号（0 から）
    day: Option<usize>,
    /// 視点のカメラの警告（段階 110）
    view_warnings: Vec<String>,
}

/// 何台かで分けて描いている途中の状態
struct Share {
    host: share::Host,
    key: u64,
    warnings: u32,
    /// 今もらっている番号（次に描く番号, 残り）
    now: (u32, u32),
    /// もらった数と、かかった秒
    got: (u32, f64),
    spp: u32,
}
unsafe impl Send for State {}

impl State {
    /// 仕上がりの大きさ
    fn out_size(&self) -> (usize, usize) {
        let (w, h) = self.r.size();
        if self.double { (w / 2, h / 2) } else { (w, h) }
    }

    /// 読むときの効果（回折の絞りはカメラから）
    fn post_fx(&self) -> blendrt::effects::PostFx {
        blendrt::effects::PostFx { aperture: self.aperture, ..self.post }
    }

    /// 今の累積のパス。一日を一度に描くときは、Combined を選んだ時刻の絵にして、全部の時刻の絵も返す
    fn passes(&self) -> (blendrt::metal::Passes, Vec<Vec<[f32; 4]>>) {
        let mut p = self.r.read_passes();
        let Some(show) = self.day else { return (p, Vec::new()) };
        let days = p.day_images();
        p.lightgroups.clear();
        p.keep.clear();
        p.combined = days[show].clone();
        (p, days)
    }
}

struct Info {
    warnings: Vec<String>,
    triangles: usize,
}

fn lib_without_textures(l: &MaterialLib) -> MaterialLib {
    MaterialLib {
        materials: l.materials.clone(),
        textures: Vec::new(),
        by_name: l.by_name.clone(),
        world: l.world.clone(),
        warnings: l.warnings.clone(),
    }
}

fn take_host(scene: &PyScene) -> PyResult<HostScene> {
    lock(&scene.inner).take().ok_or_else(|| PyRuntimeError::new_err("この Scene はもう Renderer に渡しました"))
}

#[pyclass(name = "Renderer")]
struct PyRenderer {
    inner: Mutex<State>,
    info: Mutex<Info>,
    device: String,
}

#[pymethods]
impl PyRenderer {
    /// Scene を GPU に載せる（アクセラレーション構造を作る）。Scene は使い切り。
    /// flatten=True ならインスタンスをワールド座標に展開して速く描く（大きくなりすぎるときは展開しない。F12 用）。
    /// share=True なら、start_share で手伝う Mac に送れるよう、場面を取っておく（flatten=True のときだけ）。
    /// day=(時刻の並び, Combined に入れる番号) なら、一日を一度に描く（段階 92。日付と場所はワールドの設定）
    #[new]
    #[pyo3(signature = (scene, flatten=false, share=false, day=None))]
    fn new(py: Python<'_>, scene: &PyScene, flatten: bool, share: bool, day: Option<(Vec<f64>, usize)>) -> PyResult<Self> {
        let host = take_host(scene)?;
        let (state, info) = py
            .detach(|| -> anyhow::Result<_> {
                let bytes = if share && flatten { Some(host.to_bytes()?) } else { None };
                let (mut sc, lib) = host.into_scene()?;
                if let Some((hours, show)) = &day {
                    anyhow::ensure!(*show < hours.len(), "見せる時刻の番号が、時刻の数を超えています");
                    let when = sc.world.when.unwrap_or_default();
                    sc.set_day(&when, hours)?;
                }
                let day = day.map(|d| d.1);
                sc.prepare();
                if flatten {
                    sc.flatten();
                }
                // F12 は使わない機能を消したパイプラインができるのを待ち、ビューポートは待たずに描き始める
                let r = blendrt::metal::Renderer::new_with(&sc, flatten)?;
                let info = Info { warnings: sc.warnings.clone(), triangles: r.triangle_count() };
                let k = if sc.settings.double { 2 } else { 1 };
                let aperture = if flatten {
                    blendrt::diffraction::Aperture::from_camera(&sc.camera, sc.settings.width / k, sc.settings.height / k)
                } else {
                    None
                };
                Ok((State { r, lib, post: Default::default(), aperture, scene: bytes, window: None, film: None, share: None, early: None, double: sc.settings.double, day, view_warnings: Vec::new() }, info))
            })
            .map_err(err)?;
        let device = state.r.device_name();
        Ok(PyRenderer { inner: Mutex::new(state), info: Mutex::new(info), device })
    }

    /// シーンを入れ替える（ビューポート用）。add_mesh_ref の形状は GPU のものを使い回し、
    /// マテリアルを読んでいない Scene なら前回のマテリアルとテクスチャをそのまま使う。
    /// 視点と画像の大きさはそのまま。何か変わって累積をやり直したら True
    fn update(&self, py: Python<'_>, scene: &PyScene) -> PyResult<bool> {
        let mut host = take_host(scene)?;
        let (changed, info) = py
            .detach(|| -> anyhow::Result<_> {
                let mut g = lock(&self.inner);
                if !host.has_materials() {
                    if let Some(l) = &g.lib {
                        host.reuse_materials(lib_without_textures(l));
                    }
                }
                let (mut sc, lib) = host.into_scene()?;
                sc.prepare();
                let changed = g.r.set_scene(&sc)?;
                if let Some(l) = lib {
                    g.lib = Some(l);
                }
                Ok((changed, Info { warnings: sc.warnings.clone(), triangles: g.r.triangle_count() }))
            })
            .map_err(err)?;
        *lock(&self.info) = info;
        Ok(changed)
    }

    /// ビューポート用: 視点と大きさを変える。変わって累積をやり直したら True
    /// camera: set_camera（視点は同じもの）と絞り・レンズを入れた Scene（段階 110。使い切り）。無ければボケのない視点
    /// draft: 操作中。設計データのレンズを粗く速く用意する
    #[pyo3(signature = (view_to_world, proj, clip_start, width, height, camera=None, draft=false))]
    #[allow(clippy::too_many_arguments)]
    fn set_view(&self, py: Python<'_>, view_to_world: Vec<f32>, proj: Vec<f32>, clip_start: f32, width: u32, height: u32, camera: Option<&PyScene>, draft: bool) -> PyResult<bool> {
        let v = mat16(view_to_world, "view_to_world")?;
        let p = mat16(proj, "proj")?;
        let host = camera.map(take_host).transpose()?;
        py.detach(|| {
            let (cam, warnings) = match host {
                Some(h) => h.into_view_camera(width, height, draft),
                None => {
                    let mut cam = blendrt::scene::Camera::default_view();
                    let to_rows = |a: &[f32; 16]| std::array::from_fn::<[f32; 4], 4, _>(|r| std::array::from_fn(|c| a[r * 4 + c]));
                    cam.set_viewport(&to_rows(&v), &to_rows(&p), clip_start);
                    (cam, Vec::new())
                }
            };
            let mut g = lock(&self.inner);
            g.view_warnings = warnings;
            g.r.set_view(&cam, width, height)
        })
        .map_err(err)
    }

    /// 最後の set_view で渡したカメラの警告（レンズの明るさや傾きの限りなど）
    fn view_warnings(&self) -> Vec<String> {
        lock(&self.inner).view_warnings.clone()
    }

    /// 累積を捨てる
    fn reset(&self) {
        lock(&self.inner).r.reset();
    }

    /// n サンプル足して、累計のサンプル数を返す。描いている間は GIL を離す
    fn render(&self, py: Python<'_>, n: u32) -> PyResult<u32> {
        py.detach(|| {
            let mut g = lock(&self.inner);
            g.r.render_more(n, |_| {})?;
            Ok(g.r.samples_done())
        })
        .map_err(err)
    }

    /// きれいになった所から止めながら、多くて spp サンプル描き始める（段階 129）。limit は許す差（0〜255 の明るさで）、
    /// denoise は仕上げのデノイズ、exposure は表示の露出（EV）
    fn start_adaptive(&self, spp: u32, limit: f32, denoise: &str, exposure: f32) {
        let mut g = lock(&self.inner);
        g.r.reset();
        let double = g.double;
        let a = adaptive::Adaptive::new(&mut g.r, 0, spp, limit, denoise, exposure, double);
        g.early = Some(a);
    }

    /// 多くて n サンプル描き、(描いたサンプルの数, まだ描いている所の割合, 1 サンプルの秒, 終わったときの説明) を返す
    fn adaptive_step(&self, py: Python<'_>, n: u32) -> PyResult<(u32, f32, f64, Option<String>)> {
        py.detach(|| {
            let mut g = lock(&self.inner);
            let State { r, early, .. } = &mut *g;
            let a = early.as_mut().ok_or_else(|| anyhow::anyhow!("start_adaptive を呼んでいません"))?;
            let s = a.step(r, n)?;
            let text = s.end.then(|| a.summary());
            if s.end {
                *early = None;
            }
            Ok((s.done, s.left, s.per_sample, text))
        })
        .map_err(err)
    }

    fn samples_done(&self) -> u32 {
        lock(&self.inner).r.samples_done()
    }

    /// 画像の大きさ (幅, 高さ)
    fn size(&self) -> (usize, usize) {
        lock(&self.inner).out_size()
    }

    /// 今の累積をリニアの float32 RGBA（上の行から）で返す。denoise は auto / oidn / atrous / off
    #[pyo3(signature = (denoise="off"))]
    fn read<'py>(&self, py: Python<'py>, denoise: &str) -> PyResult<Bound<'py, PyBytes>> {
        let color = py.detach(|| self.read_color(denoise)).map_err(err)?;
        let bytes: Vec<u8> = color.iter().flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes())).collect();
        Ok(PyBytes::new(py, &bytes))
    }

    /// 今の累積をデノイズしてリニア EXR で保存する（F12 の描画結果用）
    #[pyo3(signature = (path, denoise="auto"))]
    fn save_exr(&self, py: Python<'_>, path: PathBuf, denoise: &str) -> PyResult<()> {
        py.detach(|| -> anyhow::Result<()> {
            let color = self.read_color(denoise)?;
            let (w, h) = lock(&self.inner).out_size();
            post::save_exr(&path, w, h, &color)
        })
        .map_err(err)
    }

    /// 全体の画像のうち、左上 (x, y)（上の行から数える）から w × h だけを描く（ボーダー描画）。累積はやり直す
    fn set_window(&self, x: u32, y: u32, w: u32, h: u32) -> PyResult<()> {
        let mut g = lock(&self.inner);
        let [x, y, w, h] = [x, y, w, h].map(|v| if g.double { 2 * v } else { v });
        g.window = Some([x, y, w, h]);
        g.r.set_window(x, y, w, h).map_err(err)
    }

    /// フィルムの設定（F12 用）。mist_falloff は指数（Quadratic 2, Linear 1, Inverse Quadratic 0.5）。累積はやり直す
    #[pyo3(signature = (transparent=false, data_passes=false, mist_start=5.0, mist_depth=25.0, mist_falloff=2.0, alpha_threshold=0.5))]
    fn set_film(
        &self,
        transparent: bool,
        data_passes: bool,
        mist_start: f32,
        mist_depth: f32,
        mist_falloff: f32,
        alpha_threshold: f32,
    ) -> PyResult<()> {
        let film = blendrt::metal::Film { transparent, data_passes, mist_start, mist_depth, mist_falloff, alpha_threshold };
        let mut g = lock(&self.inner);
        g.r.set_film(&film).map_err(err)?;
        g.film = Some(film);
        Ok(())
    }

    /// spp サンプルを、手伝いに来た Mac と分けて描き始める（段階 87）。待ち受けられなければエラーで、そのまま render で描ける
    #[pyo3(signature = (spp, port=share::PORT))]
    fn start_share(&self, py: Python<'_>, spp: u32, port: u16) -> PyResult<()> {
        let warnings = lock(&self.info).warnings.len() as u32;
        py.detach(|| -> anyhow::Result<()> {
            let mut g = lock(&self.inner);
            let secret = share::stored_key()?;
            let scene = g.scene.take().ok_or_else(|| anyhow::anyhow!("share=True で作ったレンダラーではありません"))?;
            let body = share::SceneTask::body(scene, g.window, g.film);
            let key = part::hash(part::hash(0, &body), &blendrt::metal::shader_key().to_le_bytes());
            let (w, h) = g.r.size();
            let job = share::Job { build: share::build_key(), body };
            let host = share::Host::start(port, &secret, job, 0, spp, (w as u32, h as u32, key, warnings), g.r.planes())?;
            g.r.reset();
            g.share = Some(Share { host, key, warnings, now: (0, 0), got: (0, 0.0), spp });
            Ok(())
        })
        .map_err(err)
    }

    /// 自分の分を n サンプルまで描き、(全部の Mac で描けた数, この Mac が描いた数, 手伝っている Mac の数,
    /// その道（「Thunderbolt」など）, 終わったか, 知らせ [(文, うまくいかなかったか)]) を返す。
    /// 自分の分が済めば、手伝う Mac を 0.1 秒だけ待って戻る。終わったときには、手伝った分も累積に入っている
    fn share_step(&self, py: Python<'_>, n: u32) -> PyResult<(u32, u32, u32, String, bool, Vec<(String, bool)>)> {
        py.detach(|| {
            let mut g = lock(&self.inner);
            let State { r, share, .. } = &mut *g;
            let s = share.as_mut().ok_or_else(|| anyhow::anyhow!("start_share を呼んでいません"))?;
            let mut end = false;
            if s.now.1 == 0 {
                let last = (s.got.0 > 0).then_some(s.got);
                s.got = (0, 0.0);
                match s.host.step(last, Duration::from_millis(100)) {
                    share::Step::Paint(a, k) => {
                        s.now = (a, k);
                        s.got = (k, 0.0);
                    }
                    share::Step::Wait => {}
                    share::Step::End => end = true,
                }
            }
            if s.now.1 > 0 {
                let k = s.now.1.min(n.max(1));
                let t = Instant::now();
                r.render_range(s.now.0, k, |_| {})?;
                s.got.1 += t.elapsed().as_secs_f64();
                s.now = (s.now.0 + k, s.now.1 - k);
            }
            let mine = r.samples_done();
            let (all, helpers, way) = (s.host.progress(mine), s.host.helpers(), s.host.michi());
            let notes = s.host.notes().into_iter().map(|n| (n.text, n.bad)).collect();
            if end {
                let s = share.take().unwrap();
                if let Some(p) = s.host.finish() {
                    let mut sum = r.part(s.key, s.warnings);
                    sum.add(&p)?;
                    r.load_part(&sum)?;
                }
                anyhow::ensure!(r.samples_done() == s.spp, "サンプルが足りません（{} / {}）", r.samples_done(), s.spp);
            }
            Ok((all, mine, helpers, way, end, notes))
        })
        .map_err(err)
    }

    /// 分けて描くのを途中でやめ、手伝う Mac との接続を切る
    fn stop_share(&self, py: Python<'_>) {
        py.detach(|| {
            let s = lock(&self.inner).share.take();
            drop(s);
        });
    }

    /// 今の累積をパスごとの float32（上の行から）の bytes にして、パス名 → bytes の dict で返す。
    /// Combined（RGBA）は denoise でデノイズする。データパスを有効にしていれば
    /// Depth, Mist（1 個）, Normal, Position, UV（3 個）, Object Index, Material Index（1 個）も入る。
    /// Denoising Albedo / Denoising Normal（3 個）もいつも入る。
    /// 一日を一度に描いたときは、Day に時刻ごとの RGBA（デノイズと効果をかけたもの）が並び、Combined はその 1 つ
    #[pyo3(signature = (denoise="auto"))]
    fn read_passes<'py>(&self, py: Python<'py>, denoise: &str) -> PyResult<Bound<'py, pyo3::types::PyDict>> {
        let p_days = py
            .detach(|| -> anyhow::Result<_> {
                let (mut p, mut days, w, h, post, eye, show, film, view, dbl) = {
                    let g = lock(&self.inner);
                    let (w, h) = g.r.size();
                    let (p, days) = g.passes();
                    (p, days, w, h, g.post_fx(), g.r.night_eye(), g.day, g.r.film(), g.r.denoise_view(), g.double)
                };
                let ow = if dbl { w / 2 } else { w };
                let oh = if dbl { h / 2 } else { h };
                let (albedo, normal) = (std::mem::take(&mut p.albedo), std::mem::take(&mut p.denoise_normal));
                let guide = denoise::Guide::fine(denoise, w, h, &albedo, &normal, view);
                if let Some(show) = show {
                    for c in &mut days {
                        if denoise != "off" {
                            let alpha: Vec<f32> = c.iter().map(|c| c[3]).collect();
                            denoise::run_keep(denoise, w, h, c, &guide, &[])?;
                            c.iter_mut().zip(alpha).for_each(|(c, a)| c[3] = a);
                        }
                        if dbl {
                            *c = double::halve(w, h, c);
                        }
                        blendrt::effects::apply(ow, oh, c, &post);
                        film.develop(ow, c);
                    }
                    p.combined = days[show].clone();
                    drop(guide);
                    (p.albedo, p.denoise_normal) = (albedo, normal);
                    if dbl {
                        double::halve_passes(w, h, &mut p);
                    }
                    return Ok((p, days));
                }
                let mut keep_f = Vec::new();
                if denoise != "off" {
                    // アルファはデノイズしない（色は乗算済みのまま）
                    let alpha: Vec<f32> = p.combined.iter().map(|c| c[3]).collect();
                    keep_f = denoise::run_keep(denoise, w, h, &mut p.combined, &guide, &p.keep)?.1;
                    for (c, a) in p.combined.iter_mut().zip(alpha) {
                        c[3] = a;
                    }
                }
                blendrt::effects::with_night_eye(denoise, w, h, dbl, &mut p.combined, &guide, &p.rod, &keep_f, eye, |c| {
                    blendrt::effects::apply(ow, oh, c, &post)
                })?;
                film.develop(ow, &mut p.combined);
                drop(guide);
                (p.albedo, p.denoise_normal) = (albedo, normal);
                if dbl {
                    double::halve_passes(w, h, &mut p);
                }
                Ok((p, days))
            })
            .map_err(err);
        if denoise == "deyes" {
            // Blender を開いたままにしても、GPU のメモリーをふさがないように手放す
            blendrt::deyes::release();
        }
        let (p, days) = p_days?;
        fn to_bytes<const N: usize>(v: &[[f32; N]]) -> Vec<u8> {
            v.iter().flat_map(|p| p.iter().flat_map(|x| x.to_le_bytes())).collect()
        }
        fn to_bytes1(v: &[f32]) -> Vec<u8> {
            v.iter().flat_map(|x| x.to_le_bytes()).collect()
        }
        let rgb = |v: &[[f32; 4]]| -> Vec<u8> { v.iter().flat_map(|p| p[..3].iter().flat_map(|x| x.to_le_bytes())).collect() };
        let d = pyo3::types::PyDict::new(py);
        d.set_item("Combined", PyBytes::new(py, &to_bytes(&p.combined)))?;
        d.set_item("Denoising Albedo", PyBytes::new(py, &rgb(&p.albedo)))?;
        d.set_item("Denoising Normal", PyBytes::new(py, &rgb(&p.denoise_normal)))?;
        if !p.depth.is_empty() {
            d.set_item("Depth", PyBytes::new(py, &to_bytes1(&p.depth)))?;
            d.set_item("Mist", PyBytes::new(py, &to_bytes1(&p.mist)))?;
            d.set_item("Normal", PyBytes::new(py, &to_bytes(&p.normal)))?;
            d.set_item("Position", PyBytes::new(py, &to_bytes(&p.position)))?;
            d.set_item("UV", PyBytes::new(py, &to_bytes(&p.uv)))?;
            d.set_item("Object Index", PyBytes::new(py, &to_bytes1(&p.object_index)))?;
            d.set_item("Material Index", PyBytes::new(py, &to_bytes1(&p.material_index)))?;
        }
        // ライトグループ（グループ 1 から順に、RGBA。デノイズしない）
        let groups: Vec<Bound<'py, PyBytes>> = p.lightgroups.iter().map(|g| PyBytes::new(py, &to_bytes(g))).collect();
        d.set_item("Lightgroups", groups)?;
        if !days.is_empty() {
            d.set_item("Day", days.iter().map(|g| PyBytes::new(py, &to_bytes(g))).collect::<Vec<_>>())?;
        }
        Ok(d)
    }

    /// 読むときにかける効果（デノイズの後）。強さ 0 の効果はかけない。角度はラジアン
    #[pyo3(signature = (bloom=0.0, threshold=1.0, bloom_radius=0.7, glare=0.0, glare_streaks=6, glare_length=0.25, glare_rotation=0.0, chromatic=0.0, vignette=0.0, diffraction=0.0))]
    #[allow(clippy::too_many_arguments)]
    fn set_post(
        &self,
        bloom: f32,
        threshold: f32,
        bloom_radius: f32,
        glare: f32,
        glare_streaks: u32,
        glare_length: f32,
        glare_rotation: f32,
        chromatic: f32,
        vignette: f32,
        diffraction: f32,
    ) {
        lock(&self.inner).post = blendrt::effects::PostFx {
            bloom,
            threshold,
            bloom_radius,
            glare,
            glare_streaks,
            glare_length,
            glare_rotation,
            chromatic,
            vignette,
            diffraction,
            aperture: None,
        };
    }

    fn warnings(&self) -> Vec<String> {
        lock(&self.info).warnings.clone()
    }

    fn device_name(&self) -> String {
        self.device.clone()
    }

    /// 置かれている三角形の数
    fn triangle_count(&self) -> usize {
        lock(&self.info).triangles
    }
}

impl PyRenderer {
    fn read_color(&self, mode: &str) -> anyhow::Result<Vec<[f32; 4]>> {
        let (out, w, h, post, eye, film, dbl) = {
            let g = lock(&self.inner);
            let (w, h) = g.r.size();
            if g.day.is_some() {
                // 途中の絵（F12）用。デノイズと効果はかけない
                let mut c = g.passes().0.combined;
                if g.double {
                    c = double::halve(w, h, &c);
                }
                g.r.film().develop(g.out_size().0, &mut c);
                return Ok(c);
            }
            (g.r.read(), w, h, g.post_fx(), g.r.night_eye(), g.r.film(), g.double)
        };
        let (ow, oh) = if dbl { (w / 2, h / 2) } else { (w, h) };
        // ビューポートでは、手がかりを先にきれいにせず、速く出す
        let guide = denoise::Guide::raw(&out.albedo, &out.normal);
        let mut color = out.color;
        let mut keep_f = Vec::new();
        if mode != "off" {
            keep_f = denoise::run_keep(mode, w, h, &mut color, &guide, &out.keep)?.1;
        }
        blendrt::effects::with_night_eye(mode, w, h, dbl, &mut color, &guide, &out.rod, &keep_f, eye, |c| blendrt::effects::apply(ow, oh, c, &post))?;
        film.develop(ow, &mut color);
        Ok(color)
    }
}

/// 窯の焼き上がりの説明（段階 50）。値の順はアドオンの _kama_text と同じ
/// デノイズの DEYES が使えないわけ（使えるなら None）
#[pyfunction]
fn deyes_problem() -> Option<String> {
    blendrt::deyes::check().err().map(|e| format!("{e:#}"))
}

/// ダウンロードした DEYES の重みを、確かめてから置き場所に写す。返すのは置いた場所
#[pyfunction]
fn deyes_install(py: Python<'_>, path: std::path::PathBuf) -> PyResult<std::path::PathBuf> {
    py.detach(|| blendrt::deyes::install(&path)).map_err(err)
}

#[pyfunction]
fn kama_report(base: u32, v: [f32; 13], thick: f32) -> Vec<String> {
    let [fe, cu, co, temp, hold, cool, flame, dir, uneven, ash, body, spot, spot_size] = v;
    blendrt::kama::report(&blendrt::kama::Kama { base, fe, cu, co, temp, hold, cool, flame, dir, uneven, ash, body, spot, spot_size, ..Default::default() }, thick)
}

/// 日時と場所から求めた、太陽と月の向き（シーンの座標）。PL フィルターの向きを空に合わせるボタンが使う（段階 123）
#[pyfunction]
fn sun_moon(date: [i32; 3], hour: f64, utc_offset: f64, latitude: f64, longitude: f64, north: f64) -> ([f64; 3], [f64; 3]) {
    let inp = blendrt::night::NightInput { year: date[0], month: date[1], day: date[2], hour, utc_offset, latitude, longitude, north, ..Default::default() };
    let i = blendrt::night::build(&inp, (0.0, 0.0), &|_| [1.0; blendrt::sky::SPEC_N]).info;
    (i.sun_dir, i.dir)
}

/// 手伝う Mac で打つコマンド（段階 87。合言葉が入っている）
#[pyfunction]
fn worker_command() -> PyResult<String> {
    share::stored_key().map(|k| share::worker_command(&k, share::PORT)).map_err(err)
}

#[pymodule]
fn blendrt_core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(deyes_problem, m)?)?;
    m.add_function(wrap_pyfunction!(deyes_install, m)?)?;
    m.add_function(wrap_pyfunction!(kama_report, m)?)?;
    m.add_function(wrap_pyfunction!(worker_command, m)?)?;
    m.add_function(wrap_pyfunction!(sun_moon, m)?)?;
    m.add_class::<PyScene>()?;
    m.add_class::<PyRenderer>()?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
