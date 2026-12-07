//! Metal レンダラー: シーンを GPU バッファに詰め、アクセラレーション構造を作り、
//! パストレーサーのカーネルをサンプル数ぶん実行する。

use crate::math::*;
use crate::scene::{Camera, Input, LightKind, Scene, TexData};
use anyhow::{anyhow, bail, Context, Result};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSArray, NSString};
use objc2_metal::*;
use std::ffi::c_void;
use std::ptr::NonNull;

const SHADER: &str = include_str!("shaders/pathtrace.metal");

type Buf = Retained<ProtocolObject<dyn MTLBuffer>>;

// --- GPU 構造体（pathtrace.metal と同じ並び） ---

#[repr(C)]
#[derive(Clone, Copy, Default)]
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
}

/// シェーダーの `Scene`（各バッファの GPU アドレス）
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SceneTable {
    ptrs: [u64; 17],
}

pub struct Output {
    pub color: Vec<[f32; 4]>,
    pub albedo: Vec<[f32; 4]>,
    pub normal: Vec<[f32; 4]>,
}

pub struct Renderer {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    pipeline: Retained<ProtocolObject<dyn MTLComputePipelineState>>,
    accel: Retained<ProtocolObject<dyn MTLAccelerationStructure>>,
    scene_bufs: Vec<Buf>,
    table: SceneTable,
    uniforms: Uniforms,
    acc: [Buf; 3],
    width: usize,
    height: usize,
    /// 累積バッファに入っているサンプル数
    samples_done: u32,
}

/// カメラを GPU の値（位置・右・上・前・シフト・焦点）にする
fn camera_uniforms(u: &mut Uniforms, cam: &Camera, width: u32, height: u32) {
    let (wf, hf) = (width as f32, height as f32);
    let right = normalize([cam.world[0][0], cam.world[0][1], cam.world[0][2]]);
    let up = normalize([cam.world[1][0], cam.world[1][1], cam.world[1][2]]);
    let fwd = normalize(mul([cam.world[2][0], cam.world[2][1], cam.world[2][2]], -1.0));
    let pos = [cam.world[3][0], cam.world[3][1], cam.world[3][2]];
    // センサーフィット
    let horizontal = match cam.sensor_fit {
        1 => true,
        2 => false,
        _ => wf >= hf,
    };
    let (half_w, half_h, half_max) = if cam.ortho {
        let s = cam.ortho_scale * 0.5;
        if horizontal { (s, s * hf / wf, s) } else { (s * wf / hf, s, s) }
    } else {
        let sensor = if cam.sensor_fit == 2 { cam.sensor_y } else { cam.sensor_x };
        let t = 0.5 * sensor / cam.lens_mm;
        if horizontal { (t, t * hf / wf, t) } else { (t * wf / hf, t, t) }
    };
    // シフトは長い辺に対する割合
    let shift = [cam.shift[0] * 2.0 * half_max / half_w, cam.shift[1] * 2.0 * half_max / half_h];
    u.cam_pos = [pos[0], pos[1], pos[2], 0.0];
    u.cam_right = [right[0] * half_w, right[1] * half_w, right[2] * half_w, 0.0];
    u.cam_up = [up[0] * half_h, up[1] * half_h, up[2] * half_h, 0.0];
    u.cam_fwd = [fwd[0], fwd[1], fwd[2], if cam.ortho { 0.0 } else { cam.clip_start }];
    u.cam_shift = [shift[0], shift[1], if cam.ortho { 1.0 } else { 0.0 }, cam.aperture_radius];
    u.cam_focus = [cam.focus_distance, 0.0, 0.0, 0.0];
    u.dims[0] = width;
    u.dims[1] = height;
}

fn new_acc(device: &ProtocolObject<dyn MTLDevice>, npx: usize) -> Result<[Buf; 3]> {
    let zeros = vec![[0f32; 4]; npx.max(1)];
    Ok([new_buffer(device, &zeros)?, new_buffer(device, &zeros)?, new_buffer(device, &zeros)?])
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
        let device = MTLCreateSystemDefaultDevice().context("Metal デバイスがありません")?;
        if !device.supportsRaytracing() {
            bail!("この GPU は Metal のレイトレーシングに対応していません");
        }
        let queue = device.newCommandQueue().context("コマンドキューを作れません")?;

        // --- シェーダー ---
        let opts = MTLCompileOptions::new();
        opts.setLanguageVersion(MTLLanguageVersion::Version3_1);
        opts.setMathMode(if std::env::var("BLENDRT_FASTMATH").is_ok() { MTLMathMode::Fast } else { MTLMathMode::Safe });
        let lib = device
            .newLibraryWithSource_options_error(&NSString::from_str(SHADER), Some(&opts))
            .map_err(|e| anyhow!("シェーダーのコンパイルに失敗:\n{}", e.localizedDescription()))?;
        let func = lib.newFunctionWithName(&NSString::from_str("render")).context("render 関数がありません")?;
        let pipeline = device
            .newComputePipelineStateWithFunction_error(&func)
            .map_err(|e| anyhow!("パイプライン作成に失敗: {}", e.localizedDescription()))?;

        let g = &sc.geometry;
        let ntri = g.tri_count();

        // --- ジオメトリ ---
        let pos: Vec<f32> = g.positions.iter().flatten().copied().collect();
        let nrm: Vec<f32> = g.normals.iter().flatten().copied().collect();
        let pos_buf = new_buffer(&device, &pos)?;
        let nrm_buf = new_buffer(&device, &nrm)?;
        let uv_buf = new_buffer(&device, &g.uvs)?;
        let tan_buf = new_buffer(&device, &g.tangents)?;
        let tri_mat_buf = new_buffer(&device, &g.tri_material)?;

        // --- アクセラレーション構造 ---
        let accel = build_accel(&device, &queue, &pos_buf, ntri)?;

        // --- テクスチャ ---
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

        // --- マテリアル ---
        let mut any_alpha = false;
        let mut gmats = Vec::new();
        for m in &sc.materials {
            let tex = |i: &Input| i.tex();
            let ch = |i: &Input| i.channel() as i32;
            let has_alpha = matches!(m.alpha, Input::Tex(_)) || m.alpha.scalar() < 0.999;
            any_alpha |= has_alpha;
            let emit_tex = m.emission_color.tex();
            let emission = if emit_tex >= 0 {
                [m.emission_strength; 3]
            } else {
                m.emission_estimate()
            };
            let emissive = m.emission_strength > 0.0 && (emission[0] + emission[1] + emission[2]) > 0.0;
            let mut flags = 0;
            if has_alpha {
                flags |= 1;
            }
            if emissive {
                flags |= 2;
            }
            let bc = m.base_color.color();
            gmats.push(GMaterial {
                base: [bc[0], bc[1], bc[2], m.metallic.scalar()],
                p0: [m.roughness.scalar(), m.ior, m.transmission, m.alpha.scalar()],
                spec: [m.specular_tint[0], m.specular_tint[1], m.specular_tint[2], m.specular_level],
                coat: [m.coat_tint[0], m.coat_tint[1], m.coat_tint[2], m.coat_weight],
                p1: [m.coat_roughness, m.coat_ior, m.sheen_weight, m.normal_strength],
                emission: [emission[0], emission[1], emission[2], 0.0],
                tex0: [tex(&m.base_color), tex(&m.metallic), tex(&m.roughness), tex(&m.alpha)],
                tex1: [emit_tex, m.normal_map, 0, flags],
                chan: [ch(&m.base_color), ch(&m.metallic), ch(&m.roughness), ch(&m.alpha)],
            });
        }

        // --- 発光三角形（メッシュライト） ---
        let mut emit_tri = Vec::new();
        let mut emit_pow = Vec::new();
        let mut tri_pdf = vec![0f32; ntri.max(1)];
        let mut tri_area = vec![0f32; ntri];
        for t in 0..ntri {
            let m = &sc.materials[g.tri_material[t] as usize];
            let gm = &gmats[g.tri_material[t] as usize];
            if gm.tex1[3] & 2 == 0 {
                continue;
            }
            let e = if m.emission_color.tex() >= 0 {
                let a = tex_avg.get(m.emission_color.tex() as usize).copied().unwrap_or([0.5; 3]);
                mul(a, m.emission_strength)
            } else {
                m.emission_estimate()
            };
            let (p0, p1, p2) = (g.positions[3 * t], g.positions[3 * t + 1], g.positions[3 * t + 2]);
            let area = 0.5 * length(cross(sub(p1, p0), sub(p2, p0)));
            if area <= 0.0 {
                continue;
            }
            tri_area[t] = area;
            emit_tri.push(t as u32);
            emit_pow.push(luminance(e).max(1e-6) * area);
        }
        let total: f64 = emit_pow.iter().map(|&p| p as f64).sum();
        let mut emit_cdf = vec![0f32];
        let mut acc = 0f64;
        for (k, &t) in emit_tri.iter().enumerate() {
            let p = emit_pow[k] as f64 / total;
            acc += p;
            emit_cdf.push(acc as f32);
            tri_pdf[t as usize] = (p / tri_area[t as usize] as f64) as f32;
        }
        if let Some(l) = emit_cdf.last_mut() {
            *l = 1.0;
        }
        let n_emit = emit_tri.len() as u32;
        if emit_tri.is_empty() {
            emit_tri.push(0);
        }

        // --- ライト（Cycles と同じ単位換算） ---
        let mut glights = Vec::new();
        for l in &sc.lights {
            let mut gl = GLight::default();
            let s = l.strength;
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
                    gl.spot = [ch, (1.0 - ch) * l.spot_blend, 1.0, 0.0];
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
                        gl.spot = [0.0, 0.0, half.cos(), 0.0];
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
            }
            glights.push(gl);
        }
        let nlights = glights.len() as u32;
        if glights.is_empty() {
            glights.push(GLight::default());
        }

        // --- 環境マップの重点サンプリング表 ---
        let w = &sc.world;
        let mut env_info = [0u32; 4];
        let mut env_marg = vec![0f32; 2];
        let mut env_cond = vec![0f32; 2];
        let mut env_pdf = vec![0f32; 1];
        if w.env_tex >= 0 {
            let t = &sc.textures[w.env_tex as usize];
            let (ew, eh, m, c, p) = env_importance(t);
            env_info = [ew, eh, 1, 0];
            env_marg = m;
            env_cond = c;
            env_pdf = p;
        }

        // --- ピクセルフィルタ表（Blackman-Harris） ---
        let filter = filter_table();

        // --- バッファ ---
        let mut bufs = Vec::new();
        let mut table = SceneTable::default();
        let mats_buf = new_buffer(&device, &gmats)?;
        let texs_buf = new_buffer(&device, &gtex)?;
        let ldr_buf = new_buffer(&device, &ldr)?;
        let hdr_buf = new_buffer(&device, &hdr)?;
        let lights_buf = new_buffer(&device, &glights)?;
        let emit_tri_buf = new_buffer(&device, &emit_tri)?;
        let emit_cdf_buf = new_buffer(&device, &emit_cdf)?;
        let tri_pdf_buf = new_buffer(&device, &tri_pdf)?;
        let marg_buf = new_buffer(&device, &env_marg)?;
        let cond_buf = new_buffer(&device, &env_cond)?;
        let envpdf_buf = new_buffer(&device, &env_pdf)?;
        let filter_buf = new_buffer(&device, &filter)?;
        for (i, b) in [
            pos_buf, nrm_buf, uv_buf, tan_buf, tri_mat_buf, mats_buf, texs_buf, ldr_buf, hdr_buf, lights_buf,
            emit_tri_buf, emit_cdf_buf, tri_pdf_buf, marg_buf, cond_buf, envpdf_buf, filter_buf,
        ]
        .into_iter()
        .enumerate()
        {
            table.ptrs[i] = b.gpuAddress();
            bufs.push(b);
        }

        let st = &sc.settings;
        let mut uniforms = Uniforms {
            dims: [st.width, st.height, 0, nlights],
            bounces: [st.max_bounces, st.diffuse_bounces, st.glossy_bounces, st.transmission_bounces],
            misc: [st.transparent_bounces, (w.env_tex + 1).max(0) as u32, n_emit, any_alpha as u32],
            world: [w.color[0] * w.strength, w.color[1] * w.strength, w.color[2] * w.strength, w.rotation_z],
            clampv: [
                st.clamp_direct,
                st.clamp_indirect,
                st.filter_width * 2.0,
                if st.filter_glossy > 0.0 { 1.0 / st.filter_glossy } else { 0.0 },
            ],
            env: [env_info[0], env_info[1], env_info[2], std::env::var("BLENDRT_DEBUG").map(|v| v.parse().unwrap_or(1)).unwrap_or(0)],
            ..Default::default()
        };
        camera_uniforms(&mut uniforms, &sc.camera, st.width, st.height);

        let acc = new_acc(&device, (st.width * st.height) as usize)?;

        Ok(Renderer {
            device,
            queue,
            pipeline,
            accel,
            scene_bufs: bufs,
            table,
            uniforms,
            acc,
            width: st.width as usize,
            height: st.height as usize,
            samples_done: 0,
        })
    }

    /// 視点と画像の大きさを変える（ビューポート用）。累積はやり直しになる
    pub fn set_view(&mut self, cam: &Camera, width: u32, height: u32) -> Result<()> {
        let (width, height) = (width.max(1), height.max(1));
        camera_uniforms(&mut self.uniforms, cam, width, height);
        if width as usize != self.width || height as usize != self.height {
            self.acc = new_acc(&self.device, (width * height) as usize)?;
            self.width = width as usize;
            self.height = height as usize;
        }
        self.reset();
        Ok(())
    }

    /// 累積を捨てて最初のサンプルからやり直す
    pub fn reset(&mut self) {
        let npx = self.width * self.height;
        for b in &self.acc {
            unsafe { std::ptr::write_bytes(b.contents().as_ptr() as *mut [f32; 4], 0, npx) };
        }
        self.samples_done = 0;
    }

    pub fn samples_done(&self) -> u32 {
        self.samples_done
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
    pub fn render_more(&mut self, n: u32, mut progress: impl FnMut(u32)) -> Result<()> {
        const CHUNK: u32 = 8;
        let base = self.samples_done;
        let spp = n;
        let tg = MTLSize { width: 8, height: 8, depth: 1 };
        let grid = MTLSize { width: self.width, height: self.height, depth: 1 };
        let mut pending: Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>> = None;
        let mut s = 0;
        while s < spp {
            let n = CHUNK.min(spp - s);
            let cb = self.queue.commandBuffer().context("コマンドバッファを作れません")?;
            let enc = cb.computeCommandEncoder().context("エンコーダを作れません")?;
            enc.setComputePipelineState(&self.pipeline);
            unsafe {
                enc.setAccelerationStructure_atBufferIndex(Some(&self.accel), 1);
                enc.setBytes_length_atIndex(
                    NonNull::from(&self.table).cast(),
                    std::mem::size_of::<SceneTable>(),
                    2,
                );
                for (i, b) in self.acc.iter().enumerate() {
                    enc.setBuffer_offset_atIndex(Some(b), 0, 3 + i);
                }
            }
            for b in &self.scene_bufs {
                enc.useResource_usage(ProtocolObject::from_ref(&**b), MTLResourceUsage::Read);
            }
            for k in 0..n {
                let mut u = self.uniforms;
                u.dims[2] = base + s + k;
                unsafe {
                    enc.setBytes_length_atIndex(NonNull::from(&u).cast(), std::mem::size_of::<Uniforms>(), 0);
                }
                enc.dispatchThreads_threadsPerThreadgroup(grid, tg);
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
        Ok(())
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
        Output { color: read(&self.acc[0]), albedo: read(&self.acc[1]), normal: read(&self.acc[2]) }
    }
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

fn build_accel(
    device: &ProtocolObject<dyn MTLDevice>,
    queue: &ProtocolObject<dyn MTLCommandQueue>,
    pos: &Buf,
    ntri: usize,
) -> Result<Retained<ProtocolObject<dyn MTLAccelerationStructure>>> {
    let geo = MTLAccelerationStructureTriangleGeometryDescriptor::descriptor();
    geo.setVertexBuffer(Some(pos));
    geo.setVertexStride(12);
    geo.setTriangleCount(ntri);
    geo.setOpaque(true);
    let desc = MTLPrimitiveAccelerationStructureDescriptor::descriptor();
    let arr = NSArray::from_retained_slice(&[geo.into_super()]);
    desc.setGeometryDescriptors(Some(&arr));
    if ntri > (1 << 24) {
        desc.setUsage(MTLAccelerationStructureUsage::ExtendedLimits);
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

/// 環境マップの重点サンプリング表: (幅, 高さ, 行の CDF, 行ごとの列 CDF, pdf_uv)
fn env_importance(t: &crate::scene::Texture) -> (u32, u32, Vec<f32>, Vec<f32>, Vec<f32>) {
    let sw = t.width as usize;
    let sh = t.height as usize;
    let w = sw.clamp(1, 1024);
    let h = sh.clamp(1, 512);
    let px = |x: usize, y: usize| -> [f32; 3] {
        let i = y * sw + x;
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
    let mut lum = vec![0f32; w * h];
    for y in 0..h {
        let y0 = y * sh / h;
        let y1 = ((y + 1) * sh / h).max(y0 + 1);
        let v = 1.0 - (y as f32 + 0.5) / h as f32;
        let sin_t = ((v - 0.5) * std::f32::consts::PI).cos();
        for x in 0..w {
            let x0 = x * sw / w;
            let x1 = ((x + 1) * sw / w).max(x0 + 1);
            let mut s = 0.0f32;
            let mut n = 0.0f32;
            for yy in y0..y1.min(sh) {
                for xx in x0..x1.min(sw) {
                    s += luminance(px(xx, yy)).max(0.0);
                    n += 1.0;
                }
            }
            lum[y * w + x] = (s / n.max(1.0) + 1e-4) * sin_t.max(0.0);
        }
    }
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
