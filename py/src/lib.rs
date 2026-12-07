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

use blendrt::host::{HostScene, MeshData};
use blendrt::scene::{LightKind, LightShape};
use blendrt::{denoise, post};
use pyo3::buffer::{Element, PyBuffer};
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use std::path::PathBuf;
use std::sync::Mutex;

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
    /// uvs: float32 (コーナー数×2) か None, tri_slot: int32 (三角形数)
    #[pyo3(signature = (positions, corner_vert, tri_corners, corner_normals, uvs, tri_slot))]
    fn add_mesh(
        &self,
        py: Python<'_>,
        positions: &Bound<'_, PyAny>,
        corner_vert: &Bound<'_, PyAny>,
        tri_corners: &Bound<'_, PyAny>,
        corner_normals: &Bound<'_, PyAny>,
        uvs: Option<&Bound<'_, PyAny>>,
        tri_slot: &Bound<'_, PyAny>,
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
        let m = MeshData { positions, corner_vert, tri_corners, corner_normals, uvs, tri_slot };
        self.with(|h| h.add_mesh(m).map_err(err))
    }

    /// メッシュを置く。matrix は行優先の 16 個（mathutils の並び）、slots はスロットごとのマテリアル名
    fn add_instance(&self, mesh: usize, matrix: Vec<f32>, slots: Vec<Option<String>>) -> PyResult<()> {
        let m = mat16(matrix, "matrix")?;
        self.with(|h| h.add_instance(mesh, &m, slots).map_err(err))
    }

    /// ライトを足す。kind は POINT / SUN / SPOT / AREA、strength は 色 × 強さ（W, サンは W/m²）
    #[pyo3(signature = (name, kind, matrix, strength, radius=0.0, spot_size=0.785, spot_blend=0.15, sun_angle=0.00918, size_x=1.0, size_y=1.0, ellipse=false))]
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
    ) -> PyResult<()> {
        let kind = match kind {
            "POINT" => LightKind::Point,
            "SUN" => LightKind::Sun,
            "SPOT" => LightKind::Spot,
            "AREA" => LightKind::Area,
            k => return Err(PyValueError::new_err(format!("ライトの種類 {k} は未対応です"))),
        };
        let m = mat16(matrix, "matrix")?;
        let shape = LightShape { strength, radius, spot_size, spot_blend, sun_angle, size_x, size_y, ellipse };
        self.with(|h| {
            h.add_light(name, kind, &m, shape);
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

    /// 描画の設定（Cycles の値）
    #[pyo3(signature = (width, height, samples=128, max_bounces=12, diffuse_bounces=4, glossy_bounces=4, transmission_bounces=12, transparent_bounces=8, clamp_direct=0.0, clamp_indirect=10.0, filter_width=1.5, filter_glossy=1.0))]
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
    ) -> PyResult<()> {
        self.with(|h| {
            let s = h.settings_mut();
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

    /// マテリアルとワールドを .blend から読む（world はワールドの名前）
    #[pyo3(signature = (path, world=None))]
    fn load_materials(&self, py: Python<'_>, path: PathBuf, world: Option<String>) -> PyResult<()> {
        let mut g = lock(&self.inner);
        let h = g.as_mut().ok_or_else(|| PyRuntimeError::new_err("この Scene はもう Renderer に渡しました"))?;
        py.detach(|| h.load_materials(&path, world.as_deref())).map_err(err)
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
struct SendRenderer(blendrt::metal::Renderer);
unsafe impl Send for SendRenderer {}

#[pyclass(name = "Renderer")]
struct PyRenderer {
    inner: Mutex<SendRenderer>,
    warnings: Vec<String>,
    device: String,
    triangles: usize,
}

#[pymethods]
impl PyRenderer {
    /// Scene を GPU に載せる（アクセラレーション構造を作る）。Scene は使い切り
    #[new]
    fn new(py: Python<'_>, scene: &PyScene) -> PyResult<Self> {
        let host = lock(&scene.inner).take().ok_or_else(|| PyRuntimeError::new_err("この Scene はもう Renderer に渡しました"))?;
        let (r, warnings, triangles) = py
            .detach(|| -> anyhow::Result<_> {
                let sc = host.into_scene()?;
                let r = blendrt::metal::Renderer::new(&sc)?;
                Ok((SendRenderer(r), sc.warnings.clone(), sc.geometry.tri_count()))
            })
            .map_err(err)?;
        let device = r.0.device_name();
        Ok(PyRenderer { inner: Mutex::new(r), warnings, device, triangles })
    }

    /// ビューポート用: 視点と大きさを変える（累積はやり直し）
    fn set_view(&self, view_to_world: Vec<f32>, proj: Vec<f32>, clip_start: f32, width: u32, height: u32) -> PyResult<()> {
        let v = mat16(view_to_world, "view_to_world")?;
        let p = mat16(proj, "proj")?;
        let mut cam = blendrt::scene::Camera::default_view();
        let to_rows = |a: &[f32; 16]| std::array::from_fn::<[f32; 4], 4, _>(|r| std::array::from_fn(|c| a[r * 4 + c]));
        cam.set_viewport(&to_rows(&v), &to_rows(&p), clip_start);
        lock(&self.inner).0.set_view(&cam, width, height).map_err(err)
    }

    /// 累積を捨てる
    fn reset(&self) {
        lock(&self.inner).0.reset();
    }

    /// n サンプル足して、累計のサンプル数を返す。描いている間は GIL を離す
    fn render(&self, py: Python<'_>, n: u32) -> PyResult<u32> {
        py.detach(|| {
            let mut g = lock(&self.inner);
            g.0.render_more(n, |_| {})?;
            Ok(g.0.samples_done())
        })
        .map_err(err)
    }

    fn samples_done(&self) -> u32 {
        lock(&self.inner).0.samples_done()
    }

    /// 画像の大きさ (幅, 高さ)
    fn size(&self) -> (usize, usize) {
        lock(&self.inner).0.size()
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
            let (w, h) = lock(&self.inner).0.size();
            post::save_exr(&path, w, h, &color)
        })
        .map_err(err)
    }

    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }

    fn device_name(&self) -> String {
        self.device.clone()
    }

    fn triangle_count(&self) -> usize {
        self.triangles
    }
}

impl PyRenderer {
    fn read_color(&self, mode: &str) -> anyhow::Result<Vec<[f32; 4]>> {
        let (out, w, h) = {
            let g = lock(&self.inner);
            let (w, h) = g.0.size();
            (g.0.read(), w, h)
        };
        let mut color = out.color;
        if mode != "off" {
            denoise::run(mode, w, h, &mut color, &out.albedo, &out.normal)?;
        }
        Ok(color)
    }
}

#[pymodule]
fn blendrt_core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyScene>()?;
    m.add_class::<PyRenderer>()?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
