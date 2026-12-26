//! 一日を一度に描く（段階 92）: 太陽が動いても、部屋の形とカメラは変わらない。光の道を全部の時刻で共有し、道の各点で
//! K 個の時刻の太陽と空の光を同時に足して、1 回の描画で K 枚の絵を作る。
//!
//! - 太陽: 時刻ごとのサンのライトにする（光源サンプリングでは、すべてのサンへ影の光線を 1 本ずつ飛ばす）
//! - 空: 影の光線 1 本で、すべての時刻の空の表を引く。向きは、時刻ごとの空を同じ明るさにそろえて足した分布から選ぶ
//! - 分ける所: ライトグループの面。グループ 1〜K が時刻ごとの光、K + 1 が時刻によらない光（灯など。各時刻に足す）

use crate::night::NightInput;
use crate::scene::ObjLink;
use crate::scene::{Light, LightKind, Scene};
use crate::sky::{SKY_SINGLE_SCATTERING, Sky, SkyInput, sun_guide};
use anyhow::{Result, bail};
use rayon::prelude::*;
use std::f32::consts::PI;
use std::sync::Arc;

/// 時刻の数の上限
pub const DAY_MAX: usize = 16;
/// 空の表の大きさ（左半分。右半分は鏡写し）
const TAB: usize = 256;

#[derive(Debug)]
pub struct Day {
    /// 地方時（時）
    pub hours: Vec<f64>,
    pub skies: Vec<Sky>,
    /// シェーダーの表: 時刻ごとの空の回転が DAY_MAX 個、続けて時刻ごとの空の色（TAB × TAB × RGB、行 0 が真下）
    pub table: Vec<f32>,
}

/// 地方時を「0630」の形にする（ファイル名用）
pub fn clock(hour: f64) -> String {
    let m = (hour * 60.0).round() as i64;
    format!("{:02}{:02}", m.div_euclid(60), m.rem_euclid(60))
}

/// 始めから終わりまでを等しく分けた n 個の時刻
pub fn hours(from: f64, to: f64, n: usize) -> Vec<f64> {
    (0..n).map(|i| if n > 1 { from + (to - from) * i as f64 / (n - 1) as f64 } else { from }).collect()
}

/// その時刻の太陽の空の設定（場面の Sky Texture の空気・塵・強さを使い、太陽の向きだけを替える）
fn input_at(base: &SkyInput, moon: bool, when: &NightInput, hour: f64) -> SkyInput {
    let d = crate::night::sun_dir(&NightInput { hour, ..*when });
    let mut inp = SkyInput { sun_elevation: d[2].clamp(-1.0, 1.0).asin() as f32, sun_rotation: d[0].atan2(d[1]) as f32, ..*base };
    if moon {
        // 月夜の場面では、円盤の大きさが月のものになっている
        inp.sun_size = 0.009512;
    }
    inp
}

impl Scene {
    /// 場面の空の設定。使えなければその理由
    fn day_base(&self) -> Result<(SkyInput, bool)> {
        let Some(sky) = &self.world.sky else { bail!("一日を一度に描くには、ワールドの Sky Texture が要ります") };
        if sky.kind < SKY_SINGLE_SCATTERING {
            bail!("一日を一度に描けるのは、Single / Multiple Scattering の Sky Texture だけです");
        }
        Ok((*sky.input(), sky.night.is_some()))
    }

    /// 1 つの時刻だけの、ふつうの空にする（1 枚ずつ描いて比べる用）
    pub fn set_hour(&mut self, when: &NightInput, hour: f64) -> Result<()> {
        let (base, moon) = self.day_base()?;
        let inp = input_at(&base, moon, when, hour);
        let sky = Sky::new(&inp);
        let guided = inp.sun_disc && inp.sun_size > 0.0 && inp.sun_elevation > 0.0 && (inp.twilight.is_none() || sky.disc_guided());
        self.world.sky_sun = if guided { sun_guide(&inp) } else { [0.0; 4] };
        if let Some(t) = sky.lut_texture() {
            self.textures[self.world.sky_tex as usize] = t;
        }
        self.world.sky = Some(Arc::new(sky));
        Ok(())
    }

    /// すべての時刻を一度に描く用意をする。prepare より先に呼ぶ
    pub fn set_day(&mut self, when: &NightInput, hours: &[f64]) -> Result<()> {
        let n = hours.len();
        if n == 0 || n > DAY_MAX {
            bail!("一日を一度に描く時刻の数は 1〜{DAY_MAX} です");
        }
        let (base, moon) = self.day_base()?;
        if self.world.sampling == 0 {
            bail!("ワールドの Sampling が None の場面は、一日を一度に描けません");
        }
        if self.world.kouchu.is_some() {
            bail!("光柱・細氷・ハロのある場面は、まだ一日を一度に描けません");
        }
        let glow = |v: &[f32; 3]| v.iter().any(|&x| x != 0.0);
        if self.world.volume.as_ref().is_some_and(|v| glow(&v.emission)) {
            bail!("光るボリュームのある場面は、まだ一日を一度に描けません");
        }
        let fx = &mut self.settings.light_fx;
        if fx.spectral {
            fx.spectral = false;
            self.warnings.push("一日を一度に描くときは、RGB で描きます".into());
        }
        if fx.caustic_photons > 0 {
            fx.caustic_photons = 0;
            self.warnings.push("一日を一度に描くときは、コースティクスの光子を使いません".into());
        }
        fx.night_eye = 0.0;

        let inputs: Vec<SkyInput> = hours.iter().map(|&h| input_at(&base, moon, when, h)).collect();
        let skies: Vec<Sky> = inputs.par_iter().map(Sky::new).collect();

        // 時刻によらない光は、最後のグループに入れる
        let rest = n as u32 + 1;
        self.lights.iter_mut().for_each(|l| l.link.lightgroup = rest);
        self.objects.iter_mut().for_each(|o| o.link.lightgroup = rest);
        self.instances.iter_mut().for_each(|i| i.link.lightgroup = rest);
        self.settings.lightgroups = rest;
        self.settings.world_lightgroup = 0;

        // 太陽
        let k = self.world.strength;
        for (i, (inp, sky)) in inputs.iter().zip(&skies).enumerate() {
            if !inp.sun_disc || inp.sun_size <= 0.0 {
                continue;
            }
            let g = sun_guide(inp);
            let e = disc_radiance(sky, [g[0], g[1], g[2]], g[3]).map(|v| v * k * PI * g[3].sin().powi(2));
            if e.iter().all(|&v| v <= 0.0) {
                continue;
            }
            self.lights.push(Light {
                name: format!("太陽 {}", clock(hours[i])),
                kind: LightKind::Sun,
                pos: [0.0; 3],
                dir: [-g[0], -g[1], -g[2]],
                axis_u: [1.0, 0.0, 0.0],
                axis_v: [0.0, 1.0, 0.0],
                size_u: 0.0,
                size_v: 0.0,
                ellipse: false,
                strength: e,
                radius: 0.0,
                spot_size: 0.0,
                spot_blend: 0.0,
                sun_angle: 2.0 * g[3],
                soft_falloff: false,
                temperature: 0.0,
                akari: 0,
                link: ObjLink { lightgroup: i as u32 + 1, ..Default::default() },
            });
        }

        // 空の表
        let mut table = vec![0f32; DAY_MAX];
        for (i, s) in skies.iter().enumerate() {
            table[i] = s.p[7];
            table.extend(s.half_rgb().iter().flatten().map(|v| v * k));
        }
        debug_assert_eq!(table.len(), DAY_MAX + n * TAB * TAB * 3);
        self.world.sky_sun = [0.0; 4];
        // ワールドの空は、表のないときの見積もりにだけ使う（円盤は消しておく）
        self.world.sky = Some(Arc::new(Sky::new(&SkyInput { sun_disc: false, ..inputs[n / 2] })));
        self.world.day = Some(Arc::new(Day { hours: hours.to_vec(), skies, table }));
        Ok(())
    }
}

/// 太陽の円盤の平均の色（周辺減光と、地平線に隠れた分を含む）
fn disc_radiance(sky: &Sky, m: [f32; 3], half: f32) -> [f32; 3] {
    let t = if m[2].abs() < 0.9 { [-m[1], m[0], 0.0] } else { [0.0, -m[2], m[1]] };
    let l = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
    let t = t.map(|v| v / l);
    let b = [m[1] * t[2] - m[2] * t[1], m[2] * t[0] - m[0] * t[2], m[0] * t[1] - m[1] * t[0]];
    let (nr, na) = (32, 64);
    let mut s = [0f64; 3];
    for i in 0..nr * na {
        let r = half * (((i / na) as f32 + 0.5) / nr as f32).sqrt();
        let (sa, ca) = (2.0 * PI * ((i % na) as f32 + 0.5) / na as f32).sin_cos();
        let d: [f32; 3] = std::array::from_fn(|k| m[k] * r.cos() + (t[k] * ca + b[k] * sa) * r.sin());
        let (a, c) = (sky.eval_ex(d, true), sky.eval_ex(d, false));
        (0..3).for_each(|k| s[k] += (a[k] - c[k]) as f64);
    }
    s.map(|v| (v / (nr * na) as f64) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_dir_matches_night() {
        // 月夜の計算（段階 37）と同じ太陽の向き
        for hour in [6.0, 9.5, 12.0, 17.25] {
            let n = NightInput { year: 2026, month: 3, day: 21, hour, north: 0.4, ..Default::default() };
            let a = crate::night::sun_dir(&n);
            let b = crate::night::build(&n, (0.0, 0.0), &|_| [1.0; crate::sky::SPEC_N]).info.sun_dir;
            assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-9), "{a:?} {b:?}");
        }
    }

    #[test]
    fn clock_text() {
        assert_eq!(clock(6.5), "0630");
        assert_eq!(hours(6.0, 18.0, 5), [6.0, 9.0, 12.0, 15.0, 18.0]);
    }
}
