//! 場面をバイト列にして、手伝う Mac へ送る（段階 87）。同じ版どうしだけでやり取りするので、版の違いは考えない。
//! 欄を書き漏らすとコンパイルできないよう、`wire!` は構造体のすべての欄を挙げさせる。
use crate::scene::{AdaptiveSpec, Camera, Flame, LightFx, LightKind, LinkDef, ObjLink, Settings};
use anyhow::{Context, Result, bail, ensure};

/// 読む側
pub struct Rd<'a> {
    b: &'a [u8],
}

impl<'a> Rd<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Rd { b }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, rest) = self.b.split_at_checked(n).context("送られてきた場面が途中で切れています")?;
        self.b = rest;
        Ok(a)
    }

    /// 全部読んだか
    pub fn end(&self) -> Result<()> {
        ensure!(self.b.is_empty(), "送られてきた場面の形式が違います");
        Ok(())
    }
}

pub trait Wire: Sized {
    fn put(&self, b: &mut Vec<u8>);
    fn get(r: &mut Rd) -> Result<Self>;

    /// 並びをまとめて書く・読む（数の並びはまとめて写す）
    fn put_all(v: &[Self], b: &mut Vec<u8>) {
        v.iter().for_each(|x| x.put(b));
    }
    fn get_all(n: usize, r: &mut Rd) -> Result<Vec<Self>> {
        // 数をうのみにして確保しない
        let mut v = Vec::new();
        for _ in 0..n {
            v.push(Self::get(r)?);
        }
        Ok(v)
    }
}

macro_rules! num {
    ($($t:ty),*) => {$(
        impl Wire for $t {
            fn put(&self, b: &mut Vec<u8>) {
                b.extend_from_slice(&self.to_le_bytes());
            }
            fn get(r: &mut Rd) -> Result<Self> {
                Ok(<$t>::from_le_bytes(r.take(size_of::<$t>())?.try_into().unwrap()))
            }
            fn put_all(v: &[Self], b: &mut Vec<u8>) {
                // 数の並びはそのままバイト列として読める（対象はリトルエンディアンの Mac だけ）
                b.extend_from_slice(unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), size_of_val(v)) });
            }
            fn get_all(n: usize, r: &mut Rd) -> Result<Vec<Self>> {
                let b = r.take(n.checked_mul(size_of::<$t>()).context("送られてきた場面の形式が違います")?)?;
                Ok(b.chunks_exact(size_of::<$t>()).map(|c| <$t>::from_le_bytes(c.try_into().unwrap())).collect())
            }
        }
    )*};
}
num!(u8, u32, i32, u64, f32, f64);

impl Wire for bool {
    fn put(&self, b: &mut Vec<u8>) {
        b.push(*self as u8);
    }
    fn get(r: &mut Rd) -> Result<Self> {
        Ok(r.take(1)?[0] != 0)
    }
}

impl Wire for usize {
    fn put(&self, b: &mut Vec<u8>) {
        (*self as u64).put(b);
    }
    fn get(r: &mut Rd) -> Result<Self> {
        Ok(u64::get(r)? as usize)
    }
}

impl<T: Wire, const N: usize> Wire for [T; N] {
    fn put(&self, b: &mut Vec<u8>) {
        T::put_all(self, b);
    }
    fn get(r: &mut Rd) -> Result<Self> {
        T::get_all(N, r)?.try_into().ok().context("送られてきた場面の形式が違います")
    }
    fn put_all(v: &[Self], b: &mut Vec<u8>) {
        T::put_all(v.as_flattened(), b);
    }
    fn get_all(n: usize, r: &mut Rd) -> Result<Vec<Self>> {
        let mut it = T::get_all(n.checked_mul(N).context("送られてきた場面の形式が違います")?, r)?.into_iter();
        Ok((0..n).map(|_| std::array::from_fn(|_| it.next().unwrap())).collect())
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn put(&self, b: &mut Vec<u8>) {
        self.len().put(b);
        T::put_all(self, b);
    }
    fn get(r: &mut Rd) -> Result<Self> {
        let n = usize::get(r)?;
        T::get_all(n, r)
    }
}

impl Wire for String {
    fn put(&self, b: &mut Vec<u8>) {
        self.len().put(b);
        b.extend_from_slice(self.as_bytes());
    }
    fn get(r: &mut Rd) -> Result<Self> {
        let n = usize::get(r)?;
        Ok(std::str::from_utf8(r.take(n)?)?.to_string())
    }
}

impl<T: Wire> Wire for Option<T> {
    fn put(&self, b: &mut Vec<u8>) {
        self.is_some().put(b);
        if let Some(x) = self {
            x.put(b);
        }
    }
    fn get(r: &mut Rd) -> Result<Self> {
        Ok(if bool::get(r)? { Some(T::get(r)?) } else { None })
    }
}

macro_rules! tuple {
    ($($t:ident $i:tt),*) => {
        impl<$($t: Wire),*> Wire for ($($t,)*) {
            fn put(&self, b: &mut Vec<u8>) {
                $(self.$i.put(b);)*
            }
            fn get(r: &mut Rd) -> Result<Self> {
                Ok(($($t::get(r)?,)*))
            }
        }
    };
}
tuple!(A 0, B 1);
tuple!(A 0, B 1, C 2);

/// 構造体のすべての欄を順に書く。skip の欄は送らず、読む側で決めた値を入れる
macro_rules! wire {
    ($($t:ident)::+ { $($f:ident),* $(,)? } $(skip { $($s:ident: $v:expr),* })?) => {
        impl $crate::wire::Wire for $($t)::+ {
            fn put(&self, b: &mut Vec<u8>) {
                let $($t)::+ { $($f,)* $($($s: _,)*)? } = self;
                $($crate::wire::Wire::put($f, b);)*
            }
            fn get(r: &mut $crate::wire::Rd) -> anyhow::Result<Self> {
                $(let $f = $crate::wire::Wire::get(r)?;)*
                Ok($($t)::+ { $($f,)* $($($s: $v,)*)? })
            }
        }
    };
}
pub(crate) use wire;

wire!(AdaptiveSpec { catmull, uv_smooth, boundary_smooth, use_creases, pixel, size });
wire!(LinkDef { emitter, receivers, blockers });
wire!(ObjLink { receiver_set, blocker_set, lightgroup, light_mask, shadow_mask });
wire!(crate::honoo::Pose { scale, bend });
wire!(Flame { height, width, candela, temperature, flicker, draught, seed, pose, maki, sources, logs, n_logs, sparks, smoke });
wire!(crate::hanabi::Shell {
    gou, kiku, iro, n_iro, shin, n_shin, launch, efficacy, flame, seed, kyokudo, exposure, eye
});
wire!(crate::scene::Light {
    name, kind, pos, dir, axis_u, axis_v, size_u, size_v, ellipse, strength, radius, spot_size, spot_blend, sun_angle, soft_falloff, temperature,
    akari, link
});
wire!(crate::lens::Asph { k, a, turn, cyl });
wire!(crate::lens::Surface { radius, thick, n, disp, ap, asph, slide, mirror, hole, absorb, fixed, focus, core });
wire!(crate::lens::LensDesign { name, surf });
wire!(crate::lens::Ghost { rays, coating, gain, sensor });
wire!(crate::lens::LensSpec { design, dispersion, focal_mm, ghost, onion });
// 用意したレンズは、手伝う側が Scene::prepare で作る
wire!(Camera {
    ortho, world, lens_mm, sensor_x, sensor_y, sensor_fit, shift, ortho_scale, clip_start, aperture_radius, fstop, focal_mm, focus_distance, focus_tilt, focus_pull, focus_hold, blades,
    blade_rotation, aperture_ratio, lens, motion
} skip { lens_gpu: None, frame: [1.0, 0.0, 0.0] });
wire!(crate::film::Setup { id, ev, inter, kelvin, view, push, grain, lowcon, gate, seed });
wire!(LightFx {
    fog_density, fog_color, fog_anisotropy, fog_radius, cat_eye, dispersion, caustic_photons, caustic_radius, caustic_roughness, spectral, night_eye,
    night_blue, night_blur, time, frame_len, guide, bump_all, vol_march, no_lamp_bokeh, film, polar, pl, pl_angle
});
wire!(Settings {
    light_fx, width, height, samples, max_bounces, diffuse_bounces, glossy_bounces, transmission_bounces, transparent_bounces, min_light_bounces,
    min_transparent_bounces, volume_bounces, volume_step_rate, use_light_tree, clamp_direct, clamp_indirect, filter_width, filter_glossy,
    view_transform, look, exposure, gamma, white_balance, lightgroups, world_lightgroup, shutter, double
});
#[cfg(target_os = "macos")]
wire!(crate::metal::Film { transparent, data_passes, mist_start, mist_depth, mist_falloff, alpha_threshold });

impl Wire for LightKind {
    fn put(&self, b: &mut Vec<u8>) {
        match self {
            LightKind::Point => b.push(0),
            LightKind::Sun => b.push(1),
            LightKind::Spot => b.push(2),
            LightKind::Area => b.push(3),
            LightKind::Flame(f) => {
                b.push(4);
                f.put(b);
            }
            LightKind::Hanabi(s) => {
                b.push(5);
                s.put(b);
            }
        }
    }
    fn get(r: &mut Rd) -> Result<Self> {
        Ok(match u8::get(r)? {
            0 => LightKind::Point,
            1 => LightKind::Sun,
            2 => LightKind::Spot,
            3 => LightKind::Area,
            4 => LightKind::Flame(Wire::get(r)?),
            5 => LightKind::Hanabi(Wire::get(r)?),
            _ => bail!("送られてきた場面の形式が違います"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_truncated() {
        type T = (Vec<[f32; 3]>, Option<Vec<(String, Option<Vec<u8>>)>>, [[u32; 2]; 2]);
        let v: T = (vec![[1.0, -0.0, f32::INFINITY]; 5], Some(vec![("絵.png".into(), Some(vec![1, 2, 3])), (String::new(), None)]), [[1, 2], [3, 4]]);
        let mut b = Vec::new();
        v.put(&mut b);
        let mut r = Rd::new(&b);
        assert_eq!(T::get(&mut r).unwrap(), v);
        r.end().unwrap();
        for n in 0..b.len() {
            assert!(T::get(&mut Rd::new(&b[..n])).is_err());
        }
        // 大きすぎる数を書いてあっても、確保せずに断る
        assert!(Vec::<f32>::get(&mut Rd::new(&u64::MAX.to_le_bytes())).is_err());
    }
}
