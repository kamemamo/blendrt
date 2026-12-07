//! デノイズ。
//!  - OIDN: Blender に同梱の Open Image Denoise（Cycles と同じもの）を実行時に読み込む
//!  - atrous: アルベドと法線を手がかりにした À-Trous ウェーブレットフィルタ（自前、CPU）

use anyhow::{bail, Result};
use rayon::prelude::*;

pub fn run(
    mode: &str,
    w: usize,
    h: usize,
    color: &mut [[f32; 4]],
    albedo: &[[f32; 4]],
    normal: &[[f32; 4]],
) -> Result<Option<String>> {
    match mode {
        "off" | "none" => Ok(None),
        "atrous" => {
            atrous(w, h, color, albedo, normal);
            Ok(Some("À-Trous（自前）".into()))
        }
        "oidn" => {
            let name = oidn::denoise(w, h, color, albedo, normal)?;
            Ok(Some(name))
        }
        "auto" => match oidn::denoise(w, h, color, albedo, normal) {
            Ok(name) => Ok(Some(name)),
            Err(e) => {
                eprintln!("OIDN が使えないため自前のフィルタにします（{e}）");
                atrous(w, h, color, albedo, normal);
                Ok(Some("À-Trous（自前）".into()))
            }
        },
        m => bail!("--denoise は auto / oidn / atrous / off のどれかです（{m}）"),
    }
}

// ----------------------------------------------------------------------------
// OIDN（dlopen）
// ----------------------------------------------------------------------------
mod oidn {
    use anyhow::{bail, Context, Result};
    use std::ffi::{c_char, c_void, CStr, CString};

    type Dev = *mut c_void;
    type Filt = *mut c_void;
    type Buf = *mut c_void;

    const FORMAT_FLOAT3: i32 = 3;

    fn candidates() -> Vec<String> {
        let mut v = Vec::new();
        if let Ok(p) = std::env::var("BLENDRT_OIDN") {
            v.push(p);
        }
        v.push("/Applications/Blender.app/Contents/Resources/lib/libOpenImageDenoise.dylib".into());
        v.push("/opt/homebrew/lib/libOpenImageDenoise.dylib".into());
        v.push("/usr/local/lib/libOpenImageDenoise.dylib".into());
        v.push("libOpenImageDenoise.so.2".into());
        v
    }

    pub fn denoise(w: usize, h: usize, color: &mut [[f32; 4]], albedo: &[[f32; 4]], normal: &[[f32; 4]]) -> Result<String> {
        let mut lib = None;
        let mut path_used = String::new();
        for p in candidates() {
            if let Ok(l) = unsafe { libloading::Library::new(&p) } {
                lib = Some(l);
                path_used = p;
                break;
            }
        }
        let lib = lib.context("libOpenImageDenoise が見つかりません（BLENDRT_OIDN でパスを指定できます）")?;
        unsafe {
            let new_device: libloading::Symbol<unsafe extern "C" fn(i32) -> Dev> = lib.get(b"oidnNewDevice")?;
            let commit_device: libloading::Symbol<unsafe extern "C" fn(Dev)> = lib.get(b"oidnCommitDevice")?;
            let get_error: libloading::Symbol<unsafe extern "C" fn(Dev, *mut *const c_char) -> i32> = lib.get(b"oidnGetDeviceError")?;
            let new_buffer: libloading::Symbol<unsafe extern "C" fn(Dev, usize) -> Buf> = lib.get(b"oidnNewBuffer")?;
            let write_buffer: libloading::Symbol<unsafe extern "C" fn(Buf, usize, usize, *const c_void)> = lib.get(b"oidnWriteBuffer")?;
            let read_buffer: libloading::Symbol<unsafe extern "C" fn(Buf, usize, usize, *mut c_void)> = lib.get(b"oidnReadBuffer")?;
            let release_buffer: libloading::Symbol<unsafe extern "C" fn(Buf)> = lib.get(b"oidnReleaseBuffer")?;
            let new_filter: libloading::Symbol<unsafe extern "C" fn(Dev, *const c_char) -> Filt> = lib.get(b"oidnNewFilter")?;
            let set_image: libloading::Symbol<
                unsafe extern "C" fn(Filt, *const c_char, Buf, i32, usize, usize, usize, usize, usize),
            > = lib.get(b"oidnSetFilterImage")?;
            let set_bool: libloading::Symbol<unsafe extern "C" fn(Filt, *const c_char, bool)> = lib.get(b"oidnSetFilterBool")?;
            let commit_filter: libloading::Symbol<unsafe extern "C" fn(Filt)> = lib.get(b"oidnCommitFilter")?;
            let execute: libloading::Symbol<unsafe extern "C" fn(Filt)> = lib.get(b"oidnExecuteFilter")?;
            let release_filter: libloading::Symbol<unsafe extern "C" fn(Filt)> = lib.get(b"oidnReleaseFilter")?;
            let release_device: libloading::Symbol<unsafe extern "C" fn(Dev)> = lib.get(b"oidnReleaseDevice")?;

            let check = |dev: Dev| -> Result<()> {
                let mut msg: *const c_char = std::ptr::null();
                let e = get_error(dev, &mut msg);
                if e != 0 {
                    let m = if msg.is_null() { "".into() } else { CStr::from_ptr(msg).to_string_lossy().into_owned() };
                    bail!("OIDN エラー {e}: {m}");
                }
                Ok(())
            };

            let dev = new_device(0);
            if dev.is_null() {
                bail!("OIDN デバイスを作れません");
            }
            commit_device(dev);
            check(dev)?;

            let n = w * h;
            let bytes = n * 12;
            let pack = |src: &[[f32; 4]]| -> Vec<f32> { src.iter().flat_map(|p| [p[0], p[1], p[2]]).collect() };
            let c = pack(color);
            let a = pack(albedo);
            let nn = pack(normal);
            let bc = new_buffer(dev, bytes);
            let ba = new_buffer(dev, bytes);
            let bn = new_buffer(dev, bytes);
            let bo = new_buffer(dev, bytes);
            check(dev)?;
            write_buffer(bc, 0, bytes, c.as_ptr() as *const c_void);
            write_buffer(ba, 0, bytes, a.as_ptr() as *const c_void);
            write_buffer(bn, 0, bytes, nn.as_ptr() as *const c_void);

            let f = new_filter(dev, c"RT".as_ptr());
            let name = |s: &str| CString::new(s).unwrap();
            set_image(f, name("color").as_ptr(), bc, FORMAT_FLOAT3, w, h, 0, 0, 0);
            set_image(f, name("albedo").as_ptr(), ba, FORMAT_FLOAT3, w, h, 0, 0, 0);
            set_image(f, name("normal").as_ptr(), bn, FORMAT_FLOAT3, w, h, 0, 0, 0);
            set_image(f, name("output").as_ptr(), bo, FORMAT_FLOAT3, w, h, 0, 0, 0);
            set_bool(f, name("hdr").as_ptr(), true);
            commit_filter(f);
            check(dev)?;
            execute(f);
            check(dev)?;
            let mut out = vec![0f32; n * 3];
            read_buffer(bo, 0, bytes, out.as_mut_ptr() as *mut c_void);
            check(dev)?;
            for (i, p) in color.iter_mut().enumerate() {
                p[0] = out[i * 3];
                p[1] = out[i * 3 + 1];
                p[2] = out[i * 3 + 2];
            }
            release_filter(f);
            for b in [bc, ba, bn, bo] {
                release_buffer(b);
            }
            release_device(dev);
            let short = path_used.rsplit('/').nth(2).unwrap_or("").to_string();
            Ok(format!("OIDN（{}）", if short.is_empty() { path_used } else { short }))
        }
    }
}

// ----------------------------------------------------------------------------
// À-Trous（Dammertz et al. 2010 をアルベド分離つきで）
// ----------------------------------------------------------------------------
fn atrous(w: usize, h: usize, color: &mut [[f32; 4]], albedo: &[[f32; 4]], normal: &[[f32; 4]]) {
    const K: [f32; 3] = [3.0 / 8.0, 1.0 / 4.0, 1.0 / 16.0];
    let eps = 1e-3;
    // 照明成分 = 色 / アルベド
    let mut illum: Vec<[f32; 3]> = color
        .iter()
        .zip(albedo)
        .map(|(c, a)| [c[0] / (a[0] + eps), c[1] / (a[1] + eps), c[2] / (a[2] + eps)])
        .collect();
    let lum = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    // 輝度の大まかな分散（3x3）で色の重みの幅を決める
    let mut sigma_l = 0.0f64;
    for v in &illum {
        sigma_l += lum(*v) as f64;
    }
    let mean = (sigma_l / illum.len() as f64) as f32;
    let mut sigma_c = (mean * 0.5).max(1e-3);
    for it in 0..5 {
        let step = 1i64 << it;
        let src = illum.clone();
        illum.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for x in 0..w {
                let i = y * w + x;
                let c0 = src[i];
                let n0 = normal[i];
                let a0 = albedo[i];
                let mut sum = [0.0f32; 3];
                let mut ws = 0.0f32;
                for dy in -2i64..=2 {
                    for dx in -2i64..=2 {
                        let xx = x as i64 + dx * step;
                        let yy = y as i64 + dy * step;
                        if xx < 0 || yy < 0 || xx >= w as i64 || yy >= h as i64 {
                            continue;
                        }
                        let j = yy as usize * w + xx as usize;
                        let k = K[dx.unsigned_abs() as usize] * K[dy.unsigned_abs() as usize];
                        let c = src[j];
                        let dl = lum(c) - lum(c0);
                        let wc = (-(dl * dl) / (sigma_c * sigma_c)).exp();
                        let n = normal[j];
                        let nd = (n0[0] * n[0] + n0[1] * n[1] + n0[2] * n[2]).max(0.0);
                        let wn = nd.powf(64.0);
                        let a = albedo[j];
                        let da = (a[0] - a0[0]).abs() + (a[1] - a0[1]).abs() + (a[2] - a0[2]).abs();
                        let wa = (-da * 8.0).exp();
                        let wgt = k * wc * wn * wa;
                        sum[0] += c[0] * wgt;
                        sum[1] += c[1] * wgt;
                        sum[2] += c[2] * wgt;
                        ws += wgt;
                    }
                }
                row[x] = if ws > 0.0 { [sum[0] / ws, sum[1] / ws, sum[2] / ws] } else { c0 };
            }
        });
        sigma_c *= 0.5;
    }
    for ((c, a), l) in color.iter_mut().zip(albedo).zip(&illum) {
        c[0] = l[0] * (a[0] + eps);
        c[1] = l[1] * (a[1] + eps);
        c[2] = l[2] * (a[2] + eps);
    }
}
