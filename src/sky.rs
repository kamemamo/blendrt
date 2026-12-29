//! Sky Texture（段階 19）: Cycles と同じ値になるよう、空の 4 つのモデルの事前計算を移植したもの。
//!
//! - Preetham・Hosek-Wilkie: Cycles の `scene/shader_nodes.cpp`（`sky_texture_precompute_preetham` /
//!   `_hosek`。Apache-2.0）と Blender の `intern/sky/source/sky_hosek.cpp`（BSD-3-Clause, Lukas Hosek and
//!   Alexander Wilkie）。係数表は `sky_hosek_data.rs`。
//! - Single Scattering（旧 Nishita）: `intern/sky/source/sky_single_scattering.cpp`（Apache-2.0, Blender Authors）。
//! - Multiple Scattering: `intern/sky/source/sky_multiple_scattering.cpp`（MIT, Fernando García Liñán / Blender Authors）。
//!
//! どれも Blender 5.3（02f0899d78e3）のソースから。GPU での評価は `pathtrace.metal` の `sky_eval`
//! （Cycles の `kernel/svm/sky.h`）で、ここの `Sky::eval` は同じ計算を CPU で行う（環境の重点サンプリング用）。

use crate::math::V3;
use crate::scene::{TexData, Texture, XYZ_TO_REC709};
use crate::sky_hosek_data::*;
use rayon::prelude::*;
use std::f32::consts::{FRAC_PI_2, PI};

pub const SKY_PREETHAM: u32 = 0;
pub const SKY_HOSEK: u32 = 1;
pub const SKY_SINGLE_SCATTERING: u32 = 2;
pub const SKY_MULTIPLE_SCATTERING: u32 = 3;

/// Single / Multiple Scattering の空の表（Cycles の SkyLoader と同じ大きさ）
pub const LUT_W: usize = 512;
pub const LUT_H: usize = 256;

const TAU: f32 = 2.0 * PI;

/// Sky Texture ノードの設定（Blender の NodeTexSky）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyInput {
    pub kind: u32,
    pub sun_direction: V3,
    pub turbidity: f32,
    pub ground_albedo: f32,
    pub sun_disc: bool,
    pub sun_size: f32,
    pub sun_intensity: f32,
    pub sun_elevation: f32,
    pub sun_rotation: f32,
    pub altitude: f32,
    pub air_density: f32,
    pub aerosol_density: f32,
    pub ozone_density: f32,
    /// 薄明の空（段階 39、`twilight.rs`）で計算する。値は成層圏の塵の倍率
    pub twilight: Option<f32>,
}

/// 事前計算した空。p の並び:
/// - Preetham / Hosek: [phi, theta, radiance xyz, config_x × 9, config_y × 9, config_z × 9]
/// - Single / Multiple Scattering: [太陽の下端の XYZ, 上端の XYZ, 高度, 回転, 角直径（円盤なしなら −1）, 強さ,
///   地平線より下の角度]
#[derive(Clone, Debug)]
pub struct Sky {
    pub kind: u32,
    pub p: [f32; 32],
    /// Single / Multiple Scattering の空の表（XYZ。行 0 が下 = 真下、Cycles の画像と同じ並び）
    pub lut: Option<Vec<[f32; 4]>>,
    /// 作った設定と、スペクトル（段階 35）の空の表。スペクトルで描くときに初めて作る
    inp: SkyInput,
    /// 月夜の空（段階 37）。あれば、太陽を月に替え、星と大気光を足す
    pub night: Option<std::sync::Arc<crate::night::Night>>,
    spec: std::sync::OnceLock<std::sync::Arc<SkySpec>>,
}

/// スペクトルの空（段階 35）の波長: 380〜720 nm を 20 nm ごと
pub const SPEC_N: usize = 18;
/// 波長の列（nm）
pub fn spec_lambda(i: usize) -> f32 {
    380.0 + 20.0 * i as f32
}

/// シェーダーの `spectral.metal` の 10 nm ごとの表（WL_SUN・WL_D65）
pub fn spectral_table(name: &str) -> Vec<f64> {
    let t = include_str!("shaders/spectral.metal");
    let s = t.split(&format!(" {name}[")).nth(1).and_then(|s| s.split("= {").nth(1)).and_then(|s| s.split("};").next()).expect("スペクトルの表");
    s.split(|c: char| "(), \n".contains(c)).filter_map(|t| t.strip_suffix('f')?.parse().ok()).collect()
}

/// 波長ごとの空と太陽（段階 35）。どちらも、大気の外の太陽の分光放射照度を 1 としたときの放射輝度（1/sr）。
/// 太陽のスペクトルの細かい形（吸収線）を掛けるのはシェーダー（`WL_SUN`）なので、表は波長についてなめらか
#[derive(Debug)]
pub struct SkySpec {
    /// 表の左半分（右半分は鏡写し）: [行 y（0 = 真下）][列 x（LUT_W / 2）][波長]
    pub lut: Vec<[f32; SPEC_N]>,
    /// 太陽の円盤の下端・上端
    pub sun: [[f32; SPEC_N]; 2],
}

impl Sky {
    pub fn new(inp: &SkyInput) -> Sky {
        let mut p = [0f32; 32];
        match inp.kind {
            SKY_PREETHAM => {
                precompute_preetham(&mut p, normalize3(inp.sun_direction), inp.turbidity);
                Sky { kind: SKY_PREETHAM, p, lut: None, inp: *inp, night: None, spec: Default::default() }
            }
            SKY_HOSEK => {
                precompute_hosek(&mut p, normalize3(inp.sun_direction), inp.turbidity, inp.ground_albedo);
                Sky { kind: SKY_HOSEK, p, lut: None, inp: *inp, night: None, spec: Default::default() }
            }
            k => {
                let multiple = k != SKY_SINGLE_SCATTERING;
                let (elev, rot) = simplify_sun(inp.sun_elevation, inp.sun_rotation);
                let (bottom, top) = if multiple {
                    ms::precompute_sun(elev, inp.sun_size, inp.altitude, inp.air_density, inp.aerosol_density, inp.ozone_density)
                } else {
                    ss::precompute_sun(elev, inp.sun_size, inp.altitude, inp.air_density, inp.aerosol_density)
                };
                p[0..3].copy_from_slice(&bottom);
                p[3..6].copy_from_slice(&top);
                p[6] = elev;
                p[7] = rot;
                p[8] = if inp.sun_disc { inp.sun_size } else { -1.0 };
                p[9] = inp.sun_intensity;
                p[10] = -earth_intersection_angle(inp.altitude);
                if let Some(strat) = inp.twilight {
                    let s = twilight(inp, strat, elev, inp.sun_size);
                    for (i, s) in s.sun.iter().enumerate() {
                        p[i * 3..i * 3 + 3].copy_from_slice(&spec_xyz(s));
                    }
                    let mut lut = vec![[0f32, 0.0, 0.0, 1.0]; LUT_W * LUT_H];
                    for (row, h) in lut.chunks_mut(LUT_W).zip(s.lut.chunks(LUT_W / 2)) {
                        for (x, l) in h.iter().enumerate() {
                            let c = spec_xyz(l);
                            row[x] = [c[0], c[1], c[2], 1.0];
                            row[LUT_W - x - 1] = row[x];
                        }
                    }
                    let kind = if multiple { SKY_MULTIPLE_SCATTERING } else { SKY_SINGLE_SCATTERING };
                    return Sky { kind, p, lut: Some(lut), inp: *inp, night: None, spec: std::sync::Arc::new(s).into() };
                }
                let lut = if multiple {
                    ms::precompute_texture(elev, inp.altitude, inp.air_density, inp.aerosol_density, inp.ozone_density)
                } else {
                    ss::precompute_texture(elev, inp.altitude, inp.air_density, inp.aerosol_density, inp.ozone_density)
                };
                let kind = if multiple { SKY_MULTIPLE_SCATTERING } else { SKY_SINGLE_SCATTERING };
                Sky { kind, p, lut: Some(lut), inp: *inp, night: None, spec: Default::default() }
            }
        }
    }

    /// 月夜の空（段階 37）: 太陽を、場所・日時から求めた月に替える。空気・塵・オゾンと標高は inp のまま。
    /// 薄明の空（段階 39）なら、太陽の円盤が沈みきるまでは太陽の空を、沈んだ後は、月夜の空に沈んだ太陽の空を足したものを作る
    pub fn night(inp: &SkyInput, n: &crate::night::NightInput) -> (Sky, SkyInput) {
        let g = sun_guide(inp);
        let trans = ms::transmittances(inp.altitude, inp.air_density, inp.aerosol_density, inp.ozone_density);
        let inp = &SkyInput { twilight: n.twilight.map(|v| v as f32), ..*inp };
        if !n.moon && !n.auto {
            return (Sky::new(inp), *inp);
        }
        let mut night = crate::night::build(n, (g[2].clamp(-1.0, 1.0).asin() as f64, g[0].atan2(g[1]) as f64), &trans);
        let i = &night.info;
        let (sun_elevation, sun_rotation) = (i.sun_elevation as f32, i.sun_dir[0].atan2(i.sun_dir[1]) as f32);
        if let Some(strat) = inp.twilight {
            if !n.moon || sun_elevation + inp.sun_size * 0.5 > -earth_intersection_angle(inp.altitude) {
                let inp = SkyInput { sun_elevation, sun_rotation, ..*inp };
                return (Sky::new(&inp), inp);
            }
            // −18.5° より下では、どの向きも大気光の 1/1000 より暗い
            if sun_elevation > -18.5f32.to_radians() {
                let (elev, rot) = simplify_sun(sun_elevation, sun_rotation);
                let s = twilight(inp, strat, elev, inp.sun_size);
                let rgb: Vec<V3> = s.lut.iter().map(|l| xyz_to_rgb_clamped(spec_xyz(l))).collect();
                night.add_dusk(rot, &rgb, &s.lut);
            }
        }
        let i = &night.info;
        let inp = SkyInput {
            sun_elevation: i.elevation as f32,
            sun_rotation: i.dir[0].atan2(i.dir[1]) as f32,
            sun_size: 2.0 * i.radius as f32,
            ..*inp
        };
        let mut sky = Sky::new(&inp);
        sky.night = Some(std::sync::Arc::new(night));
        (sky, inp)
    }

    /// 作った設定
    pub fn input(&self) -> &SkyInput {
        &self.inp
    }

    /// 空の表の左半分（256 × 256、右半分は鏡写し）の RGB（段階 92）。Single / Multiple Scattering だけ
    pub fn half_rgb(&self) -> Vec<V3> {
        let Some(lut) = &self.lut else { return Vec::new() };
        lut.chunks(LUT_W).flat_map(|r| r[..LUT_W / 2].iter().map(|c| xyz_to_rgb_clamped([c[0], c[1], c[2]]))).collect()
    }

    /// 円盤（太陽か月）の光が空の明るさの半分より明るければ、円盤を別に選ぶ（sun guiding）。薄明の空だけで使う
    pub fn disc_guided(&self) -> bool {
        let p = &self.p;
        if p[8] <= 0.0 || p[6] + 0.5 * p[8] < p[10] {
            return false;
        }
        let sum = |c: V3| c[0] + c[1] + c[2];
        let (n, m) = (64, 256);
        let mut sky = 0.0;
        for i in 0..n * m {
            let (z, a) = (((i / m) as f32 + 0.5) / n as f32, TAU * ((i % m) as f32 + 0.5) / m as f32);
            let s = (1.0 - z * z).sqrt();
            sky += sum(self.eval_ex([s * a.cos(), s * a.sin(), z], false)) * z * TAU / (n * m) as f32;
        }
        let xyz: V3 = std::array::from_fn(|i| 0.5 * (p[i] + p[3 + i]) * p[9] * PI * sq(0.5 * p[8]));
        let k = self.night.as_ref().map_or([1.0; 3], |n| n.scale());
        let c = xyz_to_rgb_clamped(xyz);
        sum([c[0] * k[0], c[1] * k[1], c[2] * k[2]]) > 0.5 * sky
    }

    /// 波長ごとの空（段階 35）。Preetham・Hosek-Wilkie は XYZ の係数しかないので None
    pub fn spectral(&self) -> Option<std::sync::Arc<SkySpec>> {
        if self.kind < SKY_SINGLE_SCATTERING {
            return None;
        }
        let i = &self.inp;
        let elev = self.p[6];
        Some(
            self.spec
                .get_or_init(|| {
                    std::sync::Arc::new(if self.kind == SKY_MULTIPLE_SCATTERING {
                        ms::spectral(elev, i.sun_size, i.altitude, i.air_density, i.aerosol_density, i.ozone_density)
                    } else {
                        ss::spectral(elev, i.sun_size, i.altitude, i.air_density, i.aerosol_density, i.ozone_density)
                    })
                })
                .clone(),
        )
    }

    /// 表を GPU のテクスチャにする（線形補間・端は伸ばす。blendrt のテクスチャは上の行から並ぶので上下を返す）
    pub fn lut_texture(&self) -> Option<Texture> {
        let lut = self.lut.as_ref()?;
        let mut data = Vec::with_capacity(LUT_W * LUT_H);
        for y in (0..LUT_H).rev() {
            data.extend_from_slice(&lut[y * LUT_W..(y + 1) * LUT_W]);
        }
        Some(Texture {
            name: "Sky Texture".into(),
            width: LUT_W as u32,
            height: LUT_H as u32,
            data: TexData::Hdr(data),
            srgb: false,
            closest: false,
            extension: 1,
        })
    }

    /// 方向 dir の空の色（シーンリニア）。Cycles の `svm_node_tex_sky` と同じ
    pub fn eval(&self, dir: V3) -> V3 {
        self.eval_ex(dir, true)
    }

    /// sun = false なら太陽の円盤を除く（Cycles が sun guiding のときに重点マップを作る評価）
    pub fn eval_ex(&self, dir: V3, sun: bool) -> V3 {
        let p = &self.p;
        let (theta0, phi0) = direction_to_spherical(dir);
        match self.kind {
            SKY_PREETHAM | SKY_HOSEK => {
                let phi = -phi0 + FRAC_PI_2;
                let gamma = sky_angle_between(theta0, phi, p[1], p[0]);
                let theta = theta0.min(FRAC_PI_2 - 0.001);
                let (cx, cy, cz) = (&p[5..14], &p[14..23], &p[23..32]);
                if self.kind == SKY_PREETHAM {
                    let x = p[3] * perez(cy, theta, gamma);
                    let y = p[4] * perez(cz, theta, gamma);
                    let yy = p[2] * perez(cx, theta, gamma);
                    xyz_to_rgb_clamped(xyy_to_xyz(x, y, yy))
                } else {
                    let x = hosek_internal(cx, theta, gamma) * p[2];
                    let y = hosek_internal(cy, theta, gamma) * p[3];
                    let z = hosek_internal(cz, theta, gamma) * p[4];
                    let c = xyz_to_rgb_clamped([x, y, z]);
                    let k = TAU / 683.0;
                    [c[0] * k, c[1] * k, c[2] * k]
                }
            }
            _ => {
                let (sun_elevation, sun_rotation, angular, intensity, earth_angle) = (p[6], p[7], p[8], p[9], p[10]);
                let mut xyz = [0f32; 3];
                let sun_dir = spherical_to_direction(sun_elevation - FRAC_PI_2, sun_rotation - FRAC_PI_2);
                let sun_dir_angle = precise_angle(dir, sun_dir);
                let half = angular * 0.5;
                let dir_elevation = FRAC_PI_2 - theta0;
                if sun && angular >= 0.0 && sun_dir_angle < half && dir_elevation > earth_angle {
                    let y = (dir_elevation - sun_elevation) / angular + 0.5;
                    let limb = match &self.night {
                        Some(n) => n.disc(dir),
                        None => 1.0 - 0.6 * (1.0 - (1.0 - sq(sun_dir_angle / half)).sqrt()),
                    };
                    for i in 0..3 {
                        xyz[i] = (p[i] + (p[3 + i] - p[i]) * y) * intensity * limb;
                    }
                }
                let x = fract((-phi0 - FRAC_PI_2 + sun_rotation) * 0.1591549430918953);
                let y = (dir_elevation.abs() * std::f32::consts::FRAC_2_PI).sqrt().copysign(dir_elevation) * 0.5 + 0.5;
                if let Some(lut) = &self.lut {
                    let c = lut_interp(lut, x, y);
                    for i in 0..3 {
                        xyz[i] += c[i];
                    }
                }
                let c = xyz_to_rgb_clamped(xyz);
                match &self.night {
                    Some(n) => {
                        let (k, g) = (n.scale(), n.glow(dir));
                        let d = n.dusk(dir);
                        std::array::from_fn(|i| c[i] * k[i] + g[i] + d[i])
                    }
                    None => c,
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 共通
// ---------------------------------------------------------------------------

fn sq(x: f32) -> f32 {
    x * x
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

fn normalize3(v: V3) -> V3 {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0.0 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        v
    }
}

fn direction_to_spherical(d: V3) -> (f32, f32) {
    (d[2].clamp(-1.0, 1.0).acos(), d[1].atan2(d[0]))
}

fn spherical_to_direction(theta: f32, phi: f32) -> V3 {
    [theta.sin() * phi.cos(), theta.sin() * phi.sin(), theta.cos()]
}

fn precise_angle(a: V3, b: V3) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let s = [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
    let len = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    2.0 * len(d).atan2(len(s))
}

fn sky_angle_between(thetav: f32, phiv: f32, theta: f32, phi: f32) -> f32 {
    let cospsi = thetav.sin() * theta.sin() * (phi - phiv).cos() + thetav.cos() * theta.cos();
    cospsi.clamp(-1.0, 1.0).acos()
}

fn perez(lam: &[f32], theta: f32, gamma: f32) -> f32 {
    let ct = theta.cos();
    let cg = gamma.cos();
    (1.0 + lam[0] * (lam[1] / ct).exp()) * (1.0 + lam[2] * (lam[3] * gamma).exp() + lam[4] * cg * cg)
}

fn hosek_internal(c: &[f32], theta: f32, gamma: f32) -> f32 {
    let ct = theta.cos();
    let cg = gamma.cos();
    let exp_m = (c[4] * gamma).exp();
    let ray_m = cg * cg;
    let mie_m = (1.0 + ray_m) / (1.0 + c[8] * c[8] - 2.0 * c[8] * cg).powf(1.5);
    let zenith = ct.sqrt();
    (1.0 + c[0] * (c[1] / (ct + 0.01)).exp()) * (c[2] + c[3] * exp_m + c[5] * ray_m + c[6] * mie_m + c[7] * zenith)
}

fn xyy_to_xyz(x: f32, y: f32, yy: f32) -> V3 {
    let xx = if y != 0.0 { (x / y) * yy } else { 0.0 };
    let zz = if y != 0.0 && yy != 0.0 { (1.0 - x - y) / y * yy } else { 0.0 };
    [xx, yy, zz]
}

fn xyz_to_rgb_clamped(c: V3) -> V3 {
    let m = &XYZ_TO_REC709;
    std::array::from_fn(|k| (m[k][0] * c[0] + m[k][1] * c[1] + m[k][2] * c[2]).max(0.0))
}

/// 薄明の空（段階 39）の表
fn twilight(inp: &SkyInput, strat: f32, elev: f32, angular: f32) -> SkySpec {
    let a = crate::twilight::Air { air: inp.air_density, aerosol: inp.aerosol_density, ozone: inp.ozone_density, strat };
    crate::twilight::Atmos::get(a).table(elev, angular, inp.altitude)
}

/// 波長ごとの値（太陽の分光放射照度との比）→ XYZ。RGB の空の太陽の明るさは、ほかの Sky Texture とそろえる
pub(crate) fn spec_xyz(l: &[f32; SPEC_N]) -> V3 {
    static W: std::sync::OnceLock<[V3; SPEC_N]> = std::sync::OnceLock::new();
    let w = W.get_or_init(|| {
        let sun = spectral_table("WL_SUN");
        let k = crate::night::SUN_LUX_RGB / crate::night::SUN_LUX_SPEC;
        // 20 nm ごとの値の間を直線でつないだときの、5 nm ごとの積分の重み
        std::array::from_fn(|j| {
            crate::night::to_xyz(|i| {
                let (x, y) = (i as f64 * 0.5, i as f64 * 0.25);
                let a = (x as usize).min(33);
                let s = sun[a] * (1.0 - (x - a as f64)) + sun[a + 1] * (x - a as f64);
                s * (1.0 - (y - j as f64).abs()).max(0.0) * k
            })
            .map(|v| v as f32)
        })
    });
    let mut o = [0f32; 3];
    for (l, w) in l.iter().zip(w) {
        for k in 0..3 {
            o[k] += l * w[k];
        }
    }
    o
}

/// 左半分の表（256 × 256、右半分は鏡写し）を引く場所: 4 つの画素の番号と、横・縦の割合。rot は `Sky::p` の 7
pub fn half_lut_at(dir: V3, rot: f32) -> ([usize; 4], f32, f32) {
    let (theta0, phi0) = direction_to_spherical(dir);
    let e = FRAC_PI_2 - theta0;
    let fx = fract((-phi0 - FRAC_PI_2 + rot) * 0.1591549430918953) * LUT_W as f32 - 0.5;
    let fy = ((e.abs() * std::f32::consts::FRAC_2_PI).sqrt().copysign(e) * 0.5 + 0.5) * LUT_H as f32 - 0.5;
    let (x0, y0) = (fx.floor(), fy.floor());
    let cx = |i: f32| {
        let i = i.clamp(0.0, LUT_W as f32 - 1.0) as usize;
        if i < LUT_W / 2 { i } else { LUT_W - 1 - i }
    };
    let cy = |i: f32| i.clamp(0.0, LUT_H as f32 - 1.0) as usize * (LUT_W / 2);
    ([cy(y0) + cx(x0), cy(y0) + cx(x0 + 1.0), cy(y0 + 1.0) + cx(x0), cy(y0 + 1.0) + cx(x0 + 1.0)], fx - x0, fy - y0)
}

/// Cycles の画像の線形補間（端は伸ばす。行 0 が v = 0）
fn lut_interp(lut: &[[f32; 4]], u: f32, v: f32) -> [f32; 4] {
    let fx = u * LUT_W as f32 - 0.5;
    let fy = v * LUT_H as f32 - 0.5;
    let x0 = fx.floor();
    let y0 = fy.floor();
    let (ax, ay) = (fx - x0, fy - y0);
    let cx = |i: i32| i.clamp(0, LUT_W as i32 - 1) as usize;
    let cy = |i: i32| i.clamp(0, LUT_H as i32 - 1) as usize;
    let (x0, y0) = (x0 as i32, y0 as i32);
    let at = |x: usize, y: usize| lut[y * LUT_W + x];
    let (a, b, c, d) = (at(cx(x0), cy(y0)), at(cx(x0 + 1), cy(y0)), at(cx(x0), cy(y0 + 1)), at(cx(x0 + 1), cy(y0 + 1)));
    std::array::from_fn(|i| {
        let top = a[i] + (b[i] - a[i]) * ax;
        let bot = c[i] + (d[i] - c[i]) * ax;
        top + (bot - top) * ay
    })
}

/// Cycles の `SkyTextureNode::simplify_settings`: 太陽の高度を [−π/2, π/2] に、回転を逆向きの [0, 2π] にする
/// Cycles の sun guiding の太陽の向き（xyz）と円盤の半径（w）。Cycles は simplify_settings で書き換えたあとの
/// 標高・回転から求める（light.cpp の device_update_background）
pub fn sun_guide(inp: &SkyInput) -> [f32; 4] {
    let (lat, rot) = simplify_sun(inp.sun_elevation, inp.sun_rotation);
    let lon = rot + FRAC_PI_2;
    [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin(), inp.sun_size * 0.5]
}

pub(crate) fn simplify_sun(elevation: f32, rotation: f32) -> (f32, f32) {
    let mut e = elevation % TAU;
    let mut r = rotation;
    if e.abs() >= PI {
        e -= 2.0f32.copysign(e) * PI;
    }
    if e >= FRAC_PI_2 || e <= -FRAC_PI_2 {
        e = PI.copysign(e) - e;
        r += PI;
    }
    r %= TAU;
    if r < 0.0 {
        r += TAU;
    }
    (e, TAU - r)
}

fn earth_intersection_angle(altitude: f32) -> f32 {
    FRAC_PI_2 - (ms::EARTH_RADIUS / (ms::EARTH_RADIUS + altitude / 1000.0)).asin()
}

// ---------------------------------------------------------------------------
// Preetham
// ---------------------------------------------------------------------------

fn precompute_preetham(p: &mut [f32; 32], dir: V3, t: f32) {
    let theta = dir[2].acos();
    let phi = dir[0].atan2(dir[1]);
    p[0] = phi;
    p[1] = theta;
    let theta2 = theta * theta;
    let theta3 = theta2 * theta;
    let t2 = t * t;
    let chi = (4.0 / 9.0 - t / 120.0) * (PI - 2.0 * theta);
    let mut rx = (4.0453 * t - 4.9710) * chi.tan() - 0.2155 * t + 2.4192;
    rx *= 0.06;
    let mut ry = (0.00166 * theta3 - 0.00375 * theta2 + 0.00209 * theta) * t2
        + (-0.02903 * theta3 + 0.06377 * theta2 - 0.03202 * theta + 0.00394) * t
        + (0.11693 * theta3 - 0.21196 * theta2 + 0.06052 * theta + 0.25886);
    let mut rz = (0.00275 * theta3 - 0.00610 * theta2 + 0.00317 * theta) * t2
        + (-0.04214 * theta3 + 0.08970 * theta2 - 0.04153 * theta + 0.00516) * t
        + (0.15346 * theta3 - 0.26756 * theta2 + 0.06670 * theta + 0.26688);
    let cx = [0.1787 * t - 1.4630, -0.3554 * t + 0.4275, -0.0227 * t + 5.3251, 0.1206 * t - 2.5771, -0.0670 * t + 0.3703];
    let cy = [-0.0193 * t - 0.2592, -0.0665 * t + 0.0008, -0.0004 * t + 0.2125, -0.0641 * t - 0.8989, -0.0033 * t + 0.0452];
    let cz = [-0.0167 * t - 0.2608, -0.0950 * t + 0.0092, -0.0079 * t + 0.2102, -0.0441 * t - 1.6537, -0.0109 * t + 0.0529];
    p[5..10].copy_from_slice(&cx);
    p[14..19].copy_from_slice(&cy);
    p[23..28].copy_from_slice(&cz);
    rx /= perez(&cx, 0.0, theta);
    ry /= perez(&cy, 0.0, theta);
    rz /= perez(&cz, 0.0, theta);
    p[2] = rx;
    p[3] = ry;
    p[4] = rz;
}

// ---------------------------------------------------------------------------
// Hosek-Wilkie（元のコードと同じく double で計算する）
// ---------------------------------------------------------------------------

fn hosek_blend(m: &[f64], stride: usize, i: usize, e: f64) -> f64 {
    (1.0 - e).powf(5.0) * m[i]
        + 5.0 * (1.0 - e).powf(4.0) * e * m[i + stride]
        + 10.0 * (1.0 - e).powf(3.0) * e.powf(2.0) * m[i + 2 * stride]
        + 10.0 * (1.0 - e).powf(2.0) * e.powf(3.0) * m[i + 3 * stride]
        + 5.0 * (1.0 - e) * e.powf(4.0) * m[i + 4 * stride]
        + e.powf(5.0) * m[i + 5 * stride]
}

/// `ArHosekSkyModel_CookConfiguration`（n = 9）と `_CookRadianceConfiguration`（n = 1）
fn hosek_cook(dataset: &[f64], n: usize, turbidity: f64, albedo: f64, solar_elevation: f64, out: &mut [f64]) {
    let it = turbidity as i32;
    let rem = turbidity - it as f64;
    let e = (solar_elevation / (std::f64::consts::PI / 2.0)).powf(1.0 / 3.0);
    let block = n * 6;
    let add = |base: usize, w: f64, out: &mut [f64]| {
        let m = &dataset[base..];
        for i in 0..n {
            out[i] += w * hosek_blend(m, n, i, e);
        }
    };
    for v in out.iter_mut() {
        *v = 0.0;
    }
    let lo = (it - 1).max(0) as usize;
    add(block * lo, (1.0 - albedo) * (1.0 - rem), out);
    add(block * 10 + block * lo, albedo * (1.0 - rem), out);
    if it == 10 {
        return;
    }
    let hi = it.max(0) as usize;
    add(block * hi, (1.0 - albedo) * rem, out);
    add(block * 10 + block * hi, albedo * rem, out);
}

fn precompute_hosek(p: &mut [f32; 32], dir: V3, turbidity: f32, albedo: f32) {
    let theta = dir[2].acos().clamp(0.0, FRAC_PI_2);
    let phi = dir[0].atan2(dir[1]);
    // Cycles は [0, 10] に抑えるが、1 未満は表の外を読むので Blender の下限の 1 にする
    let turbidity = turbidity.clamp(1.0, 10.0);
    p[0] = phi;
    p[1] = theta;
    let elevation = (FRAC_PI_2 - theta) as f64;
    let sets: [(&[f64], &[f64]); 3] = [(&DATASET_XYZ1, &DATASET_XYZ_RAD1), (&DATASET_XYZ2, &DATASET_XYZ_RAD2), (&DATASET_XYZ3, &DATASET_XYZ_RAD3)];
    for (ch, (cfg, rad)) in sets.iter().enumerate() {
        let mut c = [0f64; 9];
        hosek_cook(cfg, 9, turbidity as f64, albedo as f64, elevation, &mut c);
        let mut r = [0f64; 1];
        hosek_cook(rad, 1, turbidity as f64, albedo as f64, elevation, &mut r);
        for i in 0..9 {
            p[5 + ch * 9 + i] = c[i] as f32;
        }
        p[2 + ch] = r[0] as f32;
    }
}

// ---------------------------------------------------------------------------
// Single Scattering（`sky_single_scattering.cpp`）
// ---------------------------------------------------------------------------

mod ss {
    use super::*;

    const RAYLEIGH_SCALE: f32 = 8e3;
    const MIE_SCALE: f32 = 1.2e3;
    const MIE_COEFF: f32 = 2e-5;
    const MIE_G: f32 = 0.76;
    const SQR_G: f32 = MIE_G * MIE_G;
    const EARTH_RADIUS: f32 = 6360e3;
    const ATMOSPHERE_RADIUS: f32 = 6420e3;
    const STEPS: usize = 32;
    const NUM_WAVELENGTHS: usize = 21;
    const STEP_LAMBDA: f32 = 20.0;
    const IRRADIANCE: [f32; 21] = [
        1.45756829855592995315, 1.56596305559738380175, 1.65148449067670455293,
        1.71496242737209314555, 1.75797983805020541226, 1.78256407885924539336,
        1.79095108475838560302, 1.78541550133410664714, 1.76815554864306845317,
        1.74122069647250410362, 1.70647127164943679389, 1.66556087452739887134,
        1.61993437242451854274, 1.57083597368892080581, 1.51932335059305478886,
        1.46628494965214395407, 1.41245852740172450623, 1.35844961970384092709,
        1.30474913844739281998, 1.25174963272610817455, 1.19975998755420620867,
    ];
    const RAYLEIGH_COEFF: [f32; 21] = [
        0.00005424820087636473, 0.00004418549866505454, 0.00003635151910165377,
        0.00003017929012024763, 0.00002526320226989157, 0.00002130859310621843,
        0.00001809838025320633, 0.00001547057129129042, 0.00001330284977336850,
        0.00001150184784075764, 0.00000999557429990163, 0.00000872799973630707,
        0.00000765513700977967, 0.00000674217203751443, 0.00000596134125832052,
        0.00000529034598065810, 0.00000471115687557433, 0.00000420910481110487,
        0.00000377218381260133, 0.00000339051255477280, 0.00000305591531679811,
    ];
    pub const OZONE_COEFF: [f32; 21] = [
        0.00000000325126849861, 0.00000000585395365047, 0.00000001977191155085,
        0.00000007309568762914, 0.00000020084561514287, 0.00000040383958096161,
        0.00000063551335912363, 0.00000096707041180970, 0.00000154797400424410,
        0.00000209038647223331, 0.00000246128056164565, 0.00000273551299461512,
        0.00000215125863128643, 0.00000159051840791988, 0.00000112356197979857,
        0.00000073527551487574, 0.00000046450130357806, 0.00000033096079921048,
        0.00000022512612292678, 0.00000014879129266490, 0.00000016828623364192,
    ];
    const CMF_XYZ: [[f32; 3]; 21] = [
        [0.00136800000, 0.00003900000, 0.00645000100],
        [0.01431000000, 0.00039600000, 0.06785001000],
        [0.13438000000, 0.00400000000, 0.64560000000],
        [0.34828000000, 0.02300000000, 1.74706000000],
        [0.29080000000, 0.06000000000, 1.66920000000],
        [0.09564000000, 0.13902000000, 0.81295010000],
        [0.00490000000, 0.32300000000, 0.27200000000],
        [0.06327000000, 0.71000000000, 0.07824999000],
        [0.29040000000, 0.95400000000, 0.02030000000],
        [0.59450000000, 0.99500000000, 0.00390000000],
        [0.91630000000, 0.87000000000, 0.00165000100],
        [1.06220000000, 0.63100000000, 0.00080000000],
        [0.85444990000, 0.38100000000, 0.00019000000],
        [0.44790000000, 0.17500000000, 0.00002000000],
        [0.16490000000, 0.06100000000, 0.00000000000],
        [0.04677000000, 0.01700000000, 0.00000000000],
        [0.01135916000, 0.00410200000, 0.00000000000],
        [0.00289932700, 0.00104700000, 0.00000000000],
        [0.00069007860, 0.00024920000, 0.00000000000],
        [0.00016615050, 0.00006000000, 0.00000000000],
        [0.00004150994, 0.00001499000, 0.00000000000],
    ];
    const QUADRATURE_NODES: [f32; 8] = [
        0.006811185292, 0.03614807107, 0.09004346519, 0.1706680068,
        0.2818362161, 0.4303406404, 0.6296271457, 0.9145252695,
    ];
    const QUADRATURE_WEIGHTS: [f32; 8] = [
        0.01750893642, 0.04135477391, 0.06678839063, 0.09507698807,
        0.1283416365, 0.1707430204, 0.2327233347, 0.3562490486,
    ];

    type F3 = [f32; 3];
    fn add(a: F3, b: F3) -> F3 {
        [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
    }
    fn scale(a: F3, s: f32) -> F3 {
        [a[0] * s, a[1] * s, a[2] * s]
    }
    fn mul(a: F3, b: F3) -> F3 {
        [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
    }
    fn dot(a: F3, b: F3) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
    fn len(a: F3) -> f32 {
        dot(a, a).sqrt()
    }
    fn len_sq(a: F3) -> f32 {
        dot(a, a)
    }
    fn reduce_add(a: F3) -> f32 {
        a[0] + a[1] + a[2]
    }

    fn geographical_to_direction(lat: f32, lon: f32) -> F3 {
        [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
    }

    fn spec_to_xyz(spectrum: &[f32; NUM_WAVELENGTHS]) -> F3 {
        let mut xyz = [0f32; 3];
        for i in 0..NUM_WAVELENGTHS {
            xyz[0] += CMF_XYZ[i][0] * spectrum[i];
            xyz[1] += CMF_XYZ[i][1] * spectrum[i];
            xyz[2] += CMF_XYZ[i][2] * spectrum[i];
        }
        scale(xyz, STEP_LAMBDA)
    }

    fn density_rayleigh(h: f32) -> f32 {
        (-h / RAYLEIGH_SCALE).exp()
    }
    fn density_mie(h: f32) -> f32 {
        (-h / MIE_SCALE).exp()
    }
    fn density_ozone(h: f32) -> f32 {
        // 元のコードは double で計算する
        (1.0 - ((h as f64 - 25000.0).abs() / 15000.0)).max(0.0) as f32
    }
    fn phase_rayleigh(mu: f32) -> f32 {
        (0.1875 * std::f32::consts::FRAC_1_PI) * (1.0 + sq(mu))
    }
    fn phase_mie(mu: f32) -> f32 {
        (3.0 * (1.0 - SQR_G) * (1.0 + sq(mu))) / (8.0 * PI * (2.0 + SQR_G) * (1.0 + SQR_G - 2.0 * MIE_G * mu).powf(1.5))
    }

    fn surface_intersection(pos: F3, dir: F3) -> bool {
        if dir[2] >= 0.0 {
            return false;
        }
        let b = -2.0 * dot(dir, scale(pos, -1.0));
        let c = len_sq(pos) - sq(EARTH_RADIUS);
        b * b - 4.0 * c >= 0.0
    }

    fn atmosphere_intersection(pos: F3, dir: F3) -> F3 {
        let b = -2.0 * dot(dir, scale(pos, -1.0));
        let c = len_sq(pos) - sq(ATMOSPHERE_RADIUS);
        let t = (-b + (b * b - 4.0 * c).sqrt()) / 2.0;
        [pos[0] + dir[0] * t, pos[1] + dir[1] * t, pos[2] + dir[2] * t]
    }

    fn distance(a: F3, b: F3) -> f32 {
        len([a[0] - b[0], a[1] - b[1], a[2] - b[2]])
    }

    fn ray_optical_depth(origin: F3, dir: F3) -> F3 {
        let end = atmosphere_intersection(origin, dir);
        let ray_length = distance(origin, end);
        let segment = scale(dir, ray_length);
        let mut od = [0f32; 3];
        for i in 0..8 {
            let p = add(origin, scale(segment, QUADRATURE_NODES[i]));
            let h = len(p) - EARTH_RADIUS;
            let d = [density_rayleigh(h), density_mie(h), density_ozone(h)];
            od = add(od, scale(d, QUADRATURE_WEIGHTS[i]));
        }
        scale(od, ray_length)
    }

    #[allow(clippy::too_many_arguments)]
    fn single_scattering(ray_dir: F3, sun_dir: F3, origin: F3, air: f32, aerosol: f32, ozone: f32, out: &mut [f32; NUM_WAVELENGTHS]) {
        let end = atmosphere_intersection(origin, ray_dir);
        let ray_length = distance(origin, end);
        let seg_len = ray_length / STEPS as f32;
        let segment = scale(ray_dir, seg_len);
        let mut od = [0f32; 3];
        out.fill(0.0);
        let mu = dot(ray_dir, sun_dir);
        let phase = [phase_rayleigh(mu), phase_mie(mu), 0.0];
        let dscale = [air, aerosol, ozone];
        let mut p = add(origin, scale(segment, 0.5));
        for _ in 0..STEPS {
            let h = len(p) - EARTH_RADIUS;
            let density = mul(dscale, [density_rayleigh(h), density_mie(h), density_ozone(h)]);
            od = add(od, scale(density, seg_len));
            if !surface_intersection(p, sun_dir) {
                let lod = mul(dscale, ray_optical_depth(p, sun_dir));
                let tod = add(od, lod);
                for wl in 0..NUM_WAVELENGTHS {
                    let ext = mul(tod, [RAYLEIGH_COEFF[wl], 1.11 * MIE_COEFF, OZONE_COEFF[wl]]);
                    let att = (-reduce_add(ext)).exp();
                    let sd = mul(density, [RAYLEIGH_COEFF[wl], MIE_COEFF, 0.0]);
                    out[wl] += att * reduce_add(mul(phase, sd)) * IRRADIANCE[wl] * seg_len;
                }
            }
            p = add(p, segment);
        }
    }

    pub fn precompute_texture(sun_elevation: f32, altitude: f32, air: f32, aerosol: f32, ozone: f32) -> Vec<[f32; 4]> {
        let half = half_table(sun_elevation, altitude, air, aerosol, ozone, spec_to_xyz);
        let mut px = vec![[0f32, 0.0, 0.0, 1.0]; LUT_W * LUT_H];
        for (row, h) in px.chunks_mut(LUT_W).zip(half.chunks(LUT_W / 2)) {
            for (x, c) in h.iter().enumerate() {
                row[x] = [c[0], c[1], c[2], 1.0];
                row[LUT_W - x - 1] = row[x];
            }
        }
        px
    }

    /// 波長ごとの表と太陽（段階 35）。元のコードは 380〜780 nm の 20 nm ごとに計算するので、その 720 nm までを使い、
    /// 太陽の放射照度（5778 K の黒体のなめらかな形）で割る
    pub fn spectral(sun_elevation: f32, angular: f32, altitude: f32, air: f32, aerosol: f32, ozone: f32) -> SkySpec {
        let unit = |sp: &[f32; NUM_WAVELENGTHS]| -> [f32; SPEC_N] { std::array::from_fn(|i| sp[i] / IRRADIANCE[i]) };
        let lut = half_table(sun_elevation, altitude, air, aerosol, ozone, unit);
        let (b, t) = sun_spectra(sun_elevation, angular, altitude, air, aerosol);
        SkySpec { lut, sun: [unit(&b), unit(&t)] }
    }

    /// 表の左半分（行 0 = 真下）。conv で波長ごとの放射輝度を入れる値にする
    fn half_table<const N: usize>(
        sun_elevation: f32,
        altitude: f32,
        air: f32,
        aerosol: f32,
        ozone: f32,
        conv: impl Fn(&[f32; NUM_WAVELENGTHS]) -> [f32; N] + Sync,
    ) -> Vec<[f32; N]> {
        let (width, height) = (LUT_W, LUT_H);
        let altitude = altitude.clamp(1.0, 59999.0);
        let half_w = width / 2;
        let half_h = height / 2;
        let cam = [0.0, 0.0, EARTH_RADIUS + altitude];
        let sun_dir = geographical_to_direction(sun_elevation, 0.0);
        let lon_step = TAU / width as f32;
        let mut px = vec![[0f32; N]; half_w * height];
        px[half_h * half_w..].par_chunks_mut(half_w).enumerate().for_each(|(i, row)| {
            let y = half_h + i;
            let lat = FRAC_PI_2 * sq(y as f32 / half_h as f32 - 1.0);
            for (x, out) in row.iter_mut().enumerate() {
                let lon = lon_step * x as f32 - PI;
                let dir = geographical_to_direction(lat, lon);
                let mut sp = [0f32; NUM_WAVELENGTHS];
                single_scattering(dir, sun_dir, cam, air, aerosol, ozone, &mut sp);
                *out = conv(&sp);
            }
        });
        let horizon: Vec<[f32; N]> = px[half_h * half_w..(half_h + 1) * half_w].to_vec();
        for y in 0..half_h {
            let lat = FRAC_PI_2 * sq(y as f32 / half_h as f32 - 1.0);
            let dir = geographical_to_direction(lat, 0.0);
            let mut fade = 0.0;
            if dir[2] < 0.4 {
                fade = 1.0 - dir[2] * 2.5;
                fade = sq(fade) * fade;
            }
            for (out, h) in px[y * half_w..(y + 1) * half_w].iter_mut().zip(&horizon) {
                *out = h.map(|v| v * fade);
            }
        }
        px
    }

    fn sun_radiation(cam_dir: F3, altitude: f32, air: f32, aerosol: f32, solid_angle: f32, out: &mut [f32; NUM_WAVELENGTHS]) {
        let cam = [0.0, 0.0, EARTH_RADIUS + altitude];
        let od = ray_optical_depth(cam, cam_dir);
        for i in 0..NUM_WAVELENGTHS {
            let t = RAYLEIGH_COEFF[i] * od[0] * air + 1.11 * MIE_COEFF * od[1] * aerosol;
            out[i] = IRRADIANCE[i] * (-t).exp() / solid_angle;
        }
    }

    pub fn precompute_sun(sun_elevation: f32, angular: f32, altitude: f32, air: f32, aerosol: f32) -> (F3, F3) {
        let (b, t) = sun_spectra(sun_elevation, angular, altitude, air, aerosol);
        (spec_to_xyz(&b), spec_to_xyz(&t))
    }

    /// 太陽の円盤の下端・上端の波長ごとの放射輝度（地平線の下なら 0）
    fn sun_spectra(sun_elevation: f32, angular: f32, altitude: f32, air: f32, aerosol: f32) -> ([f32; NUM_WAVELENGTHS], [f32; NUM_WAVELENGTHS]) {
        let altitude = altitude.clamp(1.0, 59999.0);
        let half = angular / 2.0;
        let solid_angle = TAU * (1.0 - half.cos());
        let bottom = sun_elevation - half;
        let top = sun_elevation + half;
        let eb = if bottom > 0.0 { bottom } else { 0.0 };
        let et = if top > 0.0 { top } else { 0.0 };
        if et > 0.0 {
            let mut b = [0f32; NUM_WAVELENGTHS];
            let mut t = [0f32; NUM_WAVELENGTHS];
            sun_radiation(geographical_to_direction(eb, 0.0), altitude, air, aerosol, solid_angle, &mut b);
            sun_radiation(geographical_to_direction(et, 0.0), altitude, air, aerosol, solid_angle, &mut t);
            (b, t)
        } else {
            ([0.0; NUM_WAVELENGTHS], [0.0; NUM_WAVELENGTHS])
        }
    }
}

// ---------------------------------------------------------------------------
// Multiple Scattering（`sky_multiple_scattering.cpp`。単位は km）
// ---------------------------------------------------------------------------

pub(crate) mod ms {
    use super::*;

    type F4 = [f32; 4];
    type F3 = [f32; 3];

    const GROUND_ALBEDO: f32 = 0.3;
    const PHASE_ISOTROPIC: f32 = 0.0795774715459476; // 1/(4π)
    const RAYLEIGH_PHASE_SCALE: f32 = (3.0 / 16.0) * std::f32::consts::FRAC_1_PI;
    const G: f32 = 0.8;
    const SQR_G: f32 = G * G;
    pub const EARTH_RADIUS: f32 = 6371.0;
    const ATMOSPHERE_THICKNESS: f32 = 100.0;
    const ATMOSPHERE_RADIUS: f32 = EARTH_RADIUS + ATMOSPHERE_THICKNESS;
    const TRANSMITTANCE_STEPS: usize = 64;
    const IN_SCATTERING_STEPS: usize = 64;
    const TRES_X: usize = 256;
    const TRES_Y: usize = 64;
    const SUN_SPECTRAL_IRRADIANCE: F4 = [1.679, 1.828, 1.986, 1.307];
    const MOLECULAR_SCATTERING_COEFFICIENT_BASE: F4 = [6.605e-3, 1.067e-2, 1.842e-2, 3.156e-2];
    const OZONE_ABSORPTION_CROSS_SECTION: F4 = [3.472e-25, 3.914e-25, 1.349e-25, 11.03e-27];
    const OZONE_MEAN_DOBSON: f32 = 334.5;
    const AEROSOL_ABSORPTION_CROSS_SECTION: F4 = [2.8722e-24, 4.6168e-24, 7.9706e-24, 1.3578e-23];
    const AEROSOL_SCATTERING_CROSS_SECTION: F4 = [1.5908e-22, 1.7711e-22, 2.0942e-22, 2.4033e-22];
    const AEROSOL_BASE_DENSITY: f32 = 1.3681e20;
    const AEROSOL_BACKGROUND_DENSITY: f32 = 2e6;
    const AEROSOL_HEIGHT_SCALE: f32 = 0.73;
    const SPECTRAL_XYZ: [F3; 4] = [
        [53.386917738564668023, 22.981337506691024754, 0.0],
        [43.904844466369358263, 71.347795700053393866, 0.102506867965741307],
        [1.6137278251608962005, 18.422960591455485011, 31.742921188390805758],
        [20.762668673810577145, 2.3614213523314368527, 110.48009643252140334],
    ];

    /// 波長ごとの係数
    #[derive(Clone, Copy)]
    struct Coef<const N: usize> {
        sun: [f32; N],
        molecular: [f32; N],
        ozone: [f32; N],
        aerosol_abs: [f32; N],
        aerosol_sca: [f32; N],
        /// 多重散乱の近似の、波長ごとの割合
        multi: [f32; N],
    }

    /// 元のコードの 4 波長（630・560・490・430 nm）
    const C4: Coef<4> = Coef {
        sun: SUN_SPECTRAL_IRRADIANCE,
        molecular: MOLECULAR_SCATTERING_COEFFICIENT_BASE,
        ozone: OZONE_ABSORPTION_CROSS_SECTION,
        aerosol_abs: AEROSOL_ABSORPTION_CROSS_SECTION,
        aerosol_sca: AEROSOL_SCATTERING_CROSS_SECTION,
        multi: [0.217, 0.347, 0.594, 1.0],
    };

    /// 380〜720 nm の 20 nm ごとの係数（段階 35。太陽は 1）。空気と塵の係数は、4 波長の値を両対数で直線に結ぶ
    /// （外は端の傾きで延ばす。空気は λ⁻⁴ 、塵はオングストロームの式の形）。オゾンは Single Scattering の表の形を、
    /// 560・630 nm で 4 波長の値に合うように割ったもの（吸収の山が 600 nm）。多重散乱の割合は (430 / λ)⁴
    fn coef_spec() -> Coef<SPEC_N> {
        const L4: [f64; 4] = [630.0, 560.0, 490.0, 430.0];
        let fit = |v: &F4| -> [f32; SPEC_N] {
            std::array::from_fn(|i| {
                let l = spec_lambda(i) as f64;
                let k = if l > 560.0 { 0 } else if l > 490.0 { 1 } else { 2 };
                let t = (l / L4[k]).ln() / (L4[k + 1] / L4[k]).ln();
                ((v[k] as f64).ln() * (1.0 - t) + (v[k + 1] as f64).ln() * t).exp() as f32
            })
        };
        let o = &super::ss::OZONE_COEFF;
        let k = 0.5 * (o[9] / OZONE_ABSORPTION_CROSS_SECTION[1] + 0.5 * (o[12] + o[13]) / OZONE_ABSORPTION_CROSS_SECTION[0]);
        Coef {
            sun: [1.0; SPEC_N],
            molecular: fit(&MOLECULAR_SCATTERING_COEFFICIENT_BASE),
            ozone: std::array::from_fn(|i| o[i] / k),
            aerosol_abs: fit(&AEROSOL_ABSORPTION_CROSS_SECTION),
            aerosol_sca: fit(&AEROSOL_SCATTERING_CROSS_SECTION),
            multi: std::array::from_fn(|i| (430.0 / spec_lambda(i)).powi(4)),
        }
    }

    /// 薄明の空（段階 39、`twilight.rs`）に渡す、密度 1 あたりの係数（1/km）
    pub(crate) struct Scatter {
        pub air: [f32; SPEC_N],
        pub aer_sca: [f32; SPEC_N],
        pub aer_abs: [f32; SPEC_N],
        pub ozone: [f32; SPEC_N],
    }
    pub(crate) fn scatter() -> Scatter {
        let c = coef_spec();
        Scatter {
            air: c.molecular,
            aer_sca: s4(c.aerosol_sca, AEROSOL_BASE_DENSITY),
            aer_abs: s4(c.aerosol_abs, AEROSOL_BASE_DENSITY),
            ozone: molecular_absorption(c.ozone, 25.0),
        }
    }
    /// 高さ h（km）での、`scatter` の係数に掛ける密度: 空気, 塵, オゾン
    pub(crate) fn densities(h: f32) -> [f32; 3] {
        let o = molecular_absorption([1.0f32], h)[0] / molecular_absorption([1.0f32], 25.0)[0];
        [molecular_scattering([1.0f32], h)[0], aerosol_density(h) / AEROSOL_BASE_DENSITY, o]
    }

    fn s4<const N: usize>(a: [f32; N], s: f32) -> [f32; N] {
        std::array::from_fn(|i| a[i] * s)
    }
    fn m4<const N: usize>(a: [f32; N], b: [f32; N]) -> [f32; N] {
        std::array::from_fn(|i| a[i] * b[i])
    }
    fn a4<const N: usize>(a: [f32; N], b: [f32; N]) -> [f32; N] {
        std::array::from_fn(|i| a[i] + b[i])
    }
    fn sub4<const N: usize>(a: [f32; N], b: [f32; N]) -> [f32; N] {
        std::array::from_fn(|i| a[i] - b[i])
    }
    fn d4<const N: usize>(a: [f32; N], b: [f32; N]) -> [f32; N] {
        std::array::from_fn(|i| a[i] / b[i])
    }
    fn exp4<const N: usize>(a: [f32; N]) -> [f32; N] {
        a.map(f32::exp)
    }
    fn mix4<const N: usize>(x: [f32; N], y: [f32; N], a: f32) -> [f32; N] {
        a4(x, s4(sub4(y, x), a))
    }
    fn dot3(a: F3, b: F3) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
    fn len3(a: F3) -> f32 {
        dot3(a, a).sqrt()
    }

    fn sun_direction(cos_theta: f32) -> F3 {
        [-(1.0 - cos_theta * cos_theta).sqrt(), 0.0, cos_theta]
    }

    fn ray_sphere_intersection(pos: F3, dir: F3, radius: f32) -> f32 {
        let b = dot3(pos, dir);
        let c = dot3(pos, pos) - radius * radius;
        if c > 0.0 && b > 0.0 {
            return -1.0;
        }
        let d = b * b - c;
        if d < 0.0 {
            return -1.0;
        }
        if d >= b * b {
            return -b + d.sqrt();
        }
        -b - d.sqrt()
    }

    fn molecular_phase(c: f32) -> f32 {
        RAYLEIGH_PHASE_SCALE * (1.0 + sq(c))
    }
    fn aerosol_phase(c: f32) -> f32 {
        let den = 1.0 + SQR_G + 2.0 * G * c;
        PHASE_ISOTROPIC * (1.0 - SQR_G) / (den * den.sqrt())
    }
    fn molecular_scattering<const N: usize>(base: [f32; N], h: f32) -> [f32; N] {
        s4(base, (-0.07771971 * h.powf(1.16364243)).exp())
    }
    fn molecular_absorption<const N: usize>(ozone: [f32; N], h: f32) -> [f32; N] {
        let log_h = h.max(1e-4).ln();
        let density = 3.78547397e20 * (-sq(log_h - 3.22261) * 5.55555555 - log_h).exp();
        s4(s4(ozone, OZONE_MEAN_DOBSON), density)
    }
    fn aerosol_density(h: f32) -> f32 {
        let division = AEROSOL_BACKGROUND_DENSITY / AEROSOL_BASE_DENSITY;
        AEROSOL_BASE_DENSITY * ((-h / AEROSOL_HEIGHT_SCALE).exp() + division)
    }
    fn spectral_to_xyz(l: F4) -> F3 {
        let mut xyz = [0f32; 3];
        for i in 0..4 {
            for k in 0..3 {
                xyz[k] += SPECTRAL_XYZ[i][k] * l[i];
            }
        }
        xyz
    }

    struct Sms<const N: usize> {
        c: Coef<N>,
        lut: Vec<[f32; N]>,
        air: f32,
        aerosol: f32,
        ozone: f32,
    }

    impl<const N: usize> Sms<N> {
        fn new(c: Coef<N>, air: f32, aerosol: f32, ozone: f32) -> Self {
            Sms { c, lut: Vec::new(), air, aerosol, ozone }
        }

        /// 吸収・散乱係数: (エアロゾルの吸収, エアロゾルの散乱, 分子の吸収, 分子の散乱)
        fn coeffs(&self, alt: f32) -> ([f32; N], [f32; N], [f32; N], [f32; N]) {
            let d = aerosol_density(alt) * self.aerosol;
            (
                s4(self.c.aerosol_abs, d),
                s4(self.c.aerosol_sca, d),
                s4(molecular_absorption(self.c.ozone, alt), self.ozone),
                s4(molecular_scattering(self.c.molecular, alt), self.air),
            )
        }

        fn transmittance(&self, cos_theta: f32, norm_alt: f32) -> [f32; N] {
            let sun_dir = sun_direction(cos_theta);
            let r = EARTH_RADIUS + (ATMOSPHERE_RADIUS - EARTH_RADIUS) * norm_alt;
            let o = [0.0, 0.0, r];
            let t_d = ray_sphere_intersection(o, sun_dir, ATMOSPHERE_RADIUS);
            let dt = t_d / TRANSMITTANCE_STEPS as f32;
            let mut res = [0f32; N];
            for s in 0..TRANSMITTANCE_STEPS {
                let t = (s as f32 + 0.5) * dt;
                let x = [o[0] + sun_dir[0] * t, o[1] + sun_dir[1] * t, o[2] + sun_dir[2] * t];
                let alt = (len3(x) - EARTH_RADIUS).max(0.0);
                let (aa, as_, ma, msc) = self.coeffs(alt);
                let ext = a4(a4(a4(aa, as_), ma), msc);
                res = a4(res, s4(ext, dt));
            }
            exp4(s4(res, -1.0))
        }

        fn precompute_lut(&mut self) {
            let lut: Vec<[f32; N]> = (0..TRES_Y * TRES_X)
                .into_par_iter()
                .map(|i| {
                    let (x, y) = (i % TRES_X, i / TRES_X);
                    let u = x as f32 / (TRES_X - 1) as f32;
                    let v = y as f32 / (TRES_Y - 1) as f32;
                    self.transmittance(u * 2.0 - 1.0, v)
                })
                .collect();
            self.lut = lut;
        }

        fn at(&self, x: usize, y: usize) -> [f32; N] {
            self.lut[y * TRES_X + x]
        }

        fn lookup(&self, cos_theta: f32, norm_alt: f32) -> [f32; N] {
            let u = (cos_theta * 0.5 + 0.5).clamp(0.0, 1.0);
            let v = norm_alt.clamp(0.0, 1.0);
            let x = (TRES_X - 1) as f32 * u;
            let y = (TRES_Y - 1) as f32 * v;
            let (x1, y1) = (x as usize, y as usize);
            let x2 = (x1 + 1).min(TRES_X - 1);
            let y2 = (y1 + 1).min(TRES_Y - 1);
            let (fx, fy) = (x - x1 as f32, y - y1 as f32);
            let bottom = mix4(self.at(x1, y1), self.at(x2, y1), fx);
            let top = mix4(self.at(x1, y2), self.at(x2, y2), fx);
            mix4(bottom, top, fy)
        }

        fn lookup_at_ground(&self, cos_theta: f32) -> [f32; N] {
            let u = (cos_theta * 0.5 + 0.5).clamp(0.0, 1.0);
            let x = (TRES_X - 1) as f32 * u;
            let x1 = x as usize;
            let x2 = (x1 + 1).min(TRES_X - 1);
            mix4(self.at(x1, 0), self.at(x2, 0), x - x1 as f32)
        }

        fn lookup_to_sun(&self, norm_alt: f32) -> [f32; N] {
            let v = norm_alt.clamp(0.0, 1.0);
            let y = (TRES_Y - 1) as f32 * v;
            let y1 = y as usize;
            let y2 = (y1 + 1).min(TRES_Y - 1);
            mix4(self.at(TRES_X - 1, y1), self.at(TRES_X - 1, y2), y - y1 as f32)
        }

        fn lookup_multiscattering(&self, cos_theta: f32, norm_h: f32, d: f32) -> [f32; N] {
            let omega = TAU * (1.0 - (1.0 - sq(EARTH_RADIUS / d)).max(0.0).sqrt());
            let t_to_ground = self.lookup_at_ground(cos_theta);
            let t_ground_to_sample = d4(self.lookup_to_sun(0.0), self.lookup_to_sun(norm_h));
            let k = PHASE_ISOTROPIC * omega;
            let l_ground = s4(m4(m4(s4(s4([GROUND_ALBEDO; N], std::f32::consts::FRAC_1_PI), k), t_to_ground), t_ground_to_sample), cos_theta);
            let f = 1.0 / (1.0 + 5.0 * (-17.92 * cos_theta).exp());
            let l_ms = s4(s4(self.c.multi, 0.02), f);
            a4(l_ms, l_ground)
        }

        fn inscattering(&self, sun_dir: F3, o: F3, dir: F3, t_d: f32) -> [f32; N] {
            let cos_theta = -dot3(dir, sun_dir);
            let mp = molecular_phase(cos_theta);
            let ap = aerosol_phase(cos_theta);
            let dt = t_d / IN_SCATTERING_STEPS as f32;
            let mut l = [0f32; N];
            let mut tr = [1f32; N];
            for i in 0..IN_SCATTERING_STEPS {
                let t = (i as f32 + 0.5) * dt;
                let x = [o[0] + dir[0] * t, o[1] + dir[1] * t, o[2] + dir[2] * t];
                let d = len3(x);
                let zenith = [x[0] / d, x[1] / d, x[2] / d];
                let alt = (d - EARTH_RADIUS).max(0.0);
                let norm_alt = alt / ATMOSPHERE_THICKNESS;
                let sc = dot3(zenith, sun_dir);
                let (aa, as_, ma, msc) = self.coeffs(alt);
                let ext = a4(a4(a4(aa, as_), ma), msc);
                let t_sun = self.lookup(sc, norm_alt);
                let msv = self.lookup_multiscattering(sc, norm_alt, d);
                let s = m4(self.c.sun, a4(m4(msc, a4(s4(t_sun, mp), msv)), m4(as_, a4(s4(t_sun, ap), msv))));
                let step_tr = exp4(s4(ext, -dt));
                let cut = ext.map(|e| e.max(1e-7));
                let s_int = d4(sub4(s, m4(s, step_tr)), cut);
                l = a4(l, m4(tr, s_int));
                tr = m4(tr, step_tr);
            }
            l
        }
    }

    pub fn precompute_texture(sun_elevation: f32, altitude: f32, air: f32, aerosol: f32, ozone: f32) -> Vec<[f32; 4]> {
        let half = half_table(C4, sun_elevation, altitude, air, aerosol, ozone);
        let mut px = vec![[0f32, 0.0, 0.0, 1.0]; LUT_W * LUT_H];
        for (row, h) in px.chunks_mut(LUT_W).zip(half.chunks(LUT_W / 2)) {
            for (x, l) in h.iter().enumerate() {
                let c = spectral_to_xyz(*l);
                row[x] = [c[0], c[1], c[2], 1.0];
                row[LUT_W - x - 1] = row[x];
            }
        }
        px
    }

    /// 波長ごとの表と太陽（段階 35）
    pub fn spectral(sun_elevation: f32, angular: f32, altitude: f32, air: f32, aerosol: f32, ozone: f32) -> SkySpec {
        let c = coef_spec();
        let (b, t) = sun_spectra(c, sun_elevation, angular, altitude, air, aerosol, ozone);
        SkySpec { lut: half_table(c, sun_elevation, altitude, air, aerosol, ozone), sun: [b, t] }
    }

    /// 表の左半分（行 0 = 真下）の波長ごとの放射輝度
    fn half_table<const N: usize>(c: Coef<N>, sun_elevation: f32, altitude: f32, air: f32, aerosol: f32, ozone: f32) -> Vec<[f32; N]> {
        let mut sms = Sms::new(c, air, aerosol, ozone);
        sms.precompute_lut();
        let (width, height) = (LUT_W, LUT_H);
        let altitude = altitude.clamp(1.0, 99999.0) / 1000.0;
        let sun_dir = sun_direction((FRAC_PI_2 - sun_elevation).cos());
        let mut px = vec![[0f32; N]; width / 2 * height];
        px.par_chunks_mut(width / 2).enumerate().for_each(|(y, row)| {
            for (x, out) in row.iter_mut().enumerate() {
                let u = (x as f32 + 0.5) / width as f32;
                let v = (y as f32 + 0.5) / height as f32;
                let azimuth = TAU * u;
                let l = v * 2.0 - 1.0;
                let elev = sq(l).copysign(l) * FRAC_PI_2;
                let dir = [elev.cos() * azimuth.cos(), elev.cos() * azimuth.sin(), elev.sin()];
                let o = [0.0, 0.0, EARTH_RADIUS + altitude];
                let atmos = ray_sphere_intersection(o, dir, ATMOSPHERE_RADIUS);
                let ground = ray_sphere_intersection(o, dir, EARTH_RADIUS);
                let t_d = if ground < 0.0 { atmos } else { ground };
                *out = sms.inscattering(sun_dir, o, dir, t_d);
            }
        });
        px
    }

    pub fn precompute_sun(sun_elevation: f32, angular: f32, altitude: f32, air: f32, aerosol: f32, ozone: f32) -> (F3, F3) {
        let (b, t) = sun_spectra(C4, sun_elevation, angular, altitude, air, aerosol, ozone);
        (spectral_to_xyz(b), spectral_to_xyz(t))
    }

    /// 高さ（ラジアン）→ 大気の外からの光の、波長ごとの透過率（段階 37。星の光に掛ける）
    pub fn transmittances(altitude: f32, air: f32, aerosol: f32, ozone: f32) -> impl Fn(f32) -> [f32; SPEC_N] {
        let sms = Sms::new(coef_spec(), air, aerosol, ozone);
        let norm_alt = altitude.clamp(1.0, 99999.0) / 1000.0 / ATMOSPHERE_THICKNESS;
        move |e| sms.transmittance((FRAC_PI_2 - e).cos(), norm_alt)
    }

    /// 太陽の円盤の下端・上端の波長ごとの放射輝度
    fn sun_spectra<const N: usize>(c: Coef<N>, sun_elevation: f32, angular: f32, altitude: f32, air: f32, aerosol: f32, ozone: f32) -> ([f32; N], [f32; N]) {
        let sms = Sms::new(c, air, aerosol, ozone);
        let altitude = altitude.clamp(1.0, 99999.0) / 1000.0;
        let half = angular / 2.0;
        let solid_angle = TAU * (1.0 - half.cos());
        let norm_alt = altitude / ATMOSPHERE_THICKNESS;
        let get = |e: f32| m4(c.sun, sms.transmittance((FRAC_PI_2 - e).cos(), norm_alt)).map(|v| v / solid_angle);
        (get(sun_elevation - half), get(sun_elevation + half))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplify_wraps_like_cycles() {
        let (e, r) = simplify_sun(0.3, 0.5);
        assert!((e - 0.3).abs() < 1e-6 && (r - (TAU - 0.5)).abs() < 1e-5);
        // 天頂を越えたら反対側から
        let (e, r) = simplify_sun(2.0, 0.0);
        assert!((e - (PI - 2.0)).abs() < 1e-5 && (r - (TAU - PI)).abs() < 1e-5);
    }
}
