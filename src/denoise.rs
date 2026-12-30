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

/// デノイズ（段階 56）。keep は、カメラから直に見える蛍の光の輝度（色と同じ単位。空なら run と同じ）。
/// 画素より小さい光の点は、デノイズでノイズとみなされ、まわりにならされて消える（蛍の画素の明るさが 1/10 ほどになった）。
/// そこで画素の色のうち蛍の光の割合（輝度の比）を分けておき、残りだけをデノイズしてから足し戻す
/// 返すのは、デノイズと、画素ごとに分けた割合（夜の目の桿体の明るさにも使う。分けなければ空）
pub fn run_keep(
    mode: &str,
    w: usize,
    h: usize,
    color: &mut [[f32; 4]],
    albedo: &[[f32; 4]],
    normal: &[[f32; 4]],
    keep: &[f32],
) -> Result<(Option<String>, Vec<f32>)> {
    if keep.len() != color.len() || matches!(mode, "off" | "none") {
        return Ok((run(mode, w, h, color, albedo, normal)?, Vec::new()));
    }
    let f: Vec<f32> = color
        .iter()
        .zip(keep)
        .map(|(c, k)| {
            let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            if *k > 0.0 && y > 0.0 { (k / y).clamp(0.0, 1.0) } else { 0.0 }
        })
        .collect();
    let pts: Vec<[f32; 3]> = color.iter().zip(&f).map(|(c, f)| [c[0] * f, c[1] * f, c[2] * f]).collect();
    for (c, f) in color.iter_mut().zip(&f) {
        for k in 0..3 {
            c[k] *= 1.0 - f;
        }
    }
    let r = run(mode, w, h, color, albedo, normal)?;
    for (c, p) in color.iter_mut().zip(&pts) {
        for k in 0..3 {
            c[k] += p[k];
        }
    }
    Ok((r, f))
}

// ----------------------------------------------------------------------------
// OIDN（dlopen）
// ----------------------------------------------------------------------------
mod oidn {
    //! ライブラリとデバイスは 1 回だけ作って使い回す。フィルタも画像の大きさごとに作って取っておく
    //! （作り直すと 0.1 秒ほどかかる。ビューポートは途中の絵も毎回デノイズし、操作中と止めたあとで大きさが変わる）
    use anyhow::{bail, Context, Result};
    use rayon::prelude::*;
    use std::ffi::{c_char, c_void, CStr};
    use std::sync::Mutex;

    type Dev = *mut c_void;
    type Filt = *mut c_void;
    type Buf = *mut c_void;

    const FORMAT_FLOAT3: i32 = 3;

    /// OIDN は負の値を 0 とみなす。ロウソクの炎や単色に近い光は sRGB の色域の外にあり、青などが負になるので、
    /// そのまま渡すと色が変わる（燭台の場面では壁が桃色に寄り、炎の緑が 25% 明るくなった）。
    /// そこで、広い色域（Rec.2020）の値に移してから渡し、結果を戻す。アルベドも同じ色域に移す。
    /// 白は動かず、係数の行ごとの和は 1（灰色と、桿体の明るさのような 3 つとも同じ値は変わらない）
    pub(super) const TO_WIDE: [[f32; 3]; 3] =
        [[0.627_403_9, 0.329_283_03, 0.043_313_066], [0.069_097_29, 0.919_540_4, 0.011_362_316], [0.016_391_44, 0.088_013_31, 0.895_595_25]];
    pub(super) const FROM_WIDE: [[f32; 3]; 3] =
        [[1.660_491, -0.587_641_1, -0.072_849_86], [-0.124_550_47, 1.132_899_9, -0.008_349_422], [-0.018_150_763, -0.100_578_9, 1.118_729_7]];

    pub(super) fn mul(m: &[[f32; 3]; 3], c: [f32; 3]) -> [f32; 3] {
        m.map(|r| r[0] * c[0] + r[1] * c[1] + r[2] * c[2])
    }
    /// 取っておくフィルタの数（大きさの種類）
    const MAX_FILTERS: usize = 3;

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

    /// 使う関数（ライブラリは読み込んだまま手放さない）
    struct Api {
        get_error: unsafe extern "C" fn(Dev, *mut *const c_char) -> i32,
        new_buffer: unsafe extern "C" fn(Dev, usize) -> Buf,
        write_buffer: unsafe extern "C" fn(Buf, usize, usize, *const c_void),
        read_buffer: unsafe extern "C" fn(Buf, usize, usize, *mut c_void),
        release_buffer: unsafe extern "C" fn(Buf),
        new_filter: unsafe extern "C" fn(Dev, *const c_char) -> Filt,
        set_image: unsafe extern "C" fn(Filt, *const c_char, Buf, i32, usize, usize, usize, usize, usize),
        set_bool: unsafe extern "C" fn(Filt, *const c_char, bool),
        commit_filter: unsafe extern "C" fn(Filt),
        execute: unsafe extern "C" fn(Filt),
        release_filter: unsafe extern "C" fn(Filt),
        release_device: unsafe extern "C" fn(Dev),
        label: String,
    }

    /// ある大きさ用のフィルタとバッファ（color / albedo / normal / output）
    struct Slot {
        size: (usize, usize),
        filt: Filt,
        bufs: [Buf; 4],
    }

    /// デバイスと、大きさごとのフィルタ（最近使った順）
    struct State {
        api: Api,
        dev: Dev,
        slots: Vec<Slot>,
    }

    // OIDN のオブジェクトはどのスレッドから使ってもよい。同時に使わないよう Mutex で守る
    unsafe impl Send for State {}

    static STATE: Mutex<Option<State>> = Mutex::new(None);

    impl State {
        fn check(&self) -> Result<()> {
            let mut msg: *const c_char = std::ptr::null();
            let e = unsafe { (self.api.get_error)(self.dev, &mut msg) };
            if e != 0 {
                let m = if msg.is_null() { "".into() } else { unsafe { CStr::from_ptr(msg) }.to_string_lossy().into_owned() };
                bail!("OIDN エラー {e}: {m}");
            }
            Ok(())
        }

        fn release(&self, s: Slot) {
            unsafe {
                (self.api.release_filter)(s.filt);
                for b in s.bufs {
                    (self.api.release_buffer)(b);
                }
            }
        }

        /// この大きさのフィルタを先頭に持ってくる（無ければ作る。多すぎたら古いものを捨てる）
        fn slot(&mut self, w: usize, h: usize) -> Result<&Slot> {
            if let Some(i) = self.slots.iter().position(|s| s.size == (w, h)) {
                let s = self.slots.remove(i);
                self.slots.insert(0, s);
                return Ok(&self.slots[0]);
            }
            while self.slots.len() >= MAX_FILTERS {
                let s = self.slots.pop().unwrap();
                self.release(s);
            }
            let a = &self.api;
            let bytes = w * h * 12;
            let s = unsafe {
                let bufs = [
                    (a.new_buffer)(self.dev, bytes),
                    (a.new_buffer)(self.dev, bytes),
                    (a.new_buffer)(self.dev, bytes),
                    (a.new_buffer)(self.dev, bytes),
                ];
                let filt = (a.new_filter)(self.dev, c"RT".as_ptr());
                for (name, b) in [(c"color", bufs[0]), (c"albedo", bufs[1]), (c"normal", bufs[2]), (c"output", bufs[3])] {
                    (a.set_image)(filt, name.as_ptr(), b, FORMAT_FLOAT3, w, h, 0, 0, 0);
                }
                (a.set_bool)(filt, c"hdr".as_ptr(), true);
                (a.commit_filter)(filt);
                Slot { size: (w, h), filt, bufs }
            };
            self.slots.insert(0, s);
            self.check()?;
            Ok(&self.slots[0])
        }
    }

    impl Drop for State {
        fn drop(&mut self) {
            for s in std::mem::take(&mut self.slots) {
                self.release(s);
            }
            unsafe { (self.api.release_device)(self.dev) };
        }
    }

    fn create() -> Result<State> {
        let mut found = None;
        for p in candidates() {
            if let Ok(l) = unsafe { libloading::Library::new(&p) } {
                found = Some((l, p));
                break;
            }
        }
        let (lib, path) = found.context("libOpenImageDenoise が見つかりません（BLENDRT_OIDN でパスを指定できます）")?;
        macro_rules! sym {
            ($n:literal) => {
                *unsafe { lib.get($n) }?
            };
        }
        let new_device: unsafe extern "C" fn(i32) -> Dev = sym!(b"oidnNewDevice");
        let commit_device: unsafe extern "C" fn(Dev) = sym!(b"oidnCommitDevice");
        let short = path.rsplit('/').nth(2).unwrap_or("").to_string();
        let api = Api {
            get_error: sym!(b"oidnGetDeviceError"),
            new_buffer: sym!(b"oidnNewBuffer"),
            write_buffer: sym!(b"oidnWriteBuffer"),
            read_buffer: sym!(b"oidnReadBuffer"),
            release_buffer: sym!(b"oidnReleaseBuffer"),
            new_filter: sym!(b"oidnNewFilter"),
            set_image: sym!(b"oidnSetFilterImage"),
            set_bool: sym!(b"oidnSetFilterBool"),
            commit_filter: sym!(b"oidnCommitFilter"),
            execute: sym!(b"oidnExecuteFilter"),
            release_filter: sym!(b"oidnReleaseFilter"),
            release_device: sym!(b"oidnReleaseDevice"),
            label: format!("OIDN（{}）", if short.is_empty() { path.clone() } else { short }),
        };
        // 関数ポインタを持ち続けるので、ライブラリはプロセスの終わりまで閉じない
        std::mem::forget(lib);

        let dev = unsafe { new_device(0) };
        if dev.is_null() {
            bail!("OIDN デバイスを作れません");
        }
        unsafe { commit_device(dev) };
        let st = State { api, dev, slots: Vec::new() };
        st.check()?;
        Ok(st)
    }

    fn run(st: &mut State, w: usize, h: usize, color: &mut [[f32; 4]], albedo: &[[f32; 4]], normal: &[[f32; 4]]) -> Result<()> {
        let n = w * h;
        let bytes = n * 12;
        let (filt, bufs) = {
            let s = st.slot(w, h)?;
            (s.filt, s.bufs)
        };
        let a = &st.api;
        let pack = |src: &[[f32; 4]], wide: bool| -> Vec<[f32; 3]> {
            src.par_iter().map(|p| [p[0], p[1], p[2]]).map(|c| if wide { mul(&TO_WIDE, c) } else { c }).collect()
        };
        for (src, b, wide) in [(&*color, bufs[0], true), (albedo, bufs[1], true), (normal, bufs[2], false)] {
            let v = pack(src, wide);
            unsafe { (a.write_buffer)(b, 0, bytes, v.as_ptr() as *const c_void) };
        }
        unsafe { (a.execute)(filt) };
        st.check()?;
        let mut out = vec![[0f32; 3]; n];
        unsafe { (a.read_buffer)(bufs[3], 0, bytes, out.as_mut_ptr() as *mut c_void) };
        st.check()?;
        color.par_iter_mut().zip(&out).for_each(|(p, o)| p[..3].copy_from_slice(&mul(&FROM_WIDE, *o)));
        Ok(())
    }

    pub fn denoise(w: usize, h: usize, color: &mut [[f32; 4]], albedo: &[[f32; 4]], normal: &[[f32; 4]]) -> Result<String> {
        let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(create()?);
        }
        let st = guard.as_mut().unwrap();
        match run(st, w, h, color, albedo, normal) {
            Ok(()) => Ok(st.api.label.clone()),
            Err(e) => {
                // 失敗したら作り直す（次の呼び出しでもう一度試す）
                *guard = None;
                Err(e)
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 色域を移して戻すと元に戻る。白は動かない
    #[test]
    fn wide_gamut_round_trip() {
        for c in [[1.0f32, 1.0, 1.0], [0.2, 0.7, 0.05], [1.0, 0.3, -0.06]] {
            let b = oidn::mul(&oidn::FROM_WIDE, oidn::mul(&oidn::TO_WIDE, c));
            assert!((0..3).all(|k| (b[k] - c[k]).abs() < 1e-6), "{c:?} -> {b:?}");
        }
        assert!(oidn::mul(&oidn::TO_WIDE, [1.0; 3]).iter().all(|v| (v - 1.0).abs() < 1e-6));
    }

    /// 一様な色は、sRGB の色域の外（青が負のロウソクの色）でも、デノイズで変わらない（OIDN のある環境だけ）
    #[test]
    fn keeps_out_of_gamut_color() {
        let (w, h) = (128, 128);
        let normal = vec![[0.0, 0.0, 1.0, 0.0]; w * h];
        let albedo = vec![[0.6, 0.6, 0.6, 1.0]; w * h];
        for c in [[1.0f32, 0.3, -0.06], [0.5, 0.5, 0.5]] {
            let mut color = vec![[c[0], c[1], c[2], 1.0]; w * h];
            if run("oidn", w, h, &mut color, &albedo, &normal).is_err() {
                return;
            }
            let m: [f32; 3] = std::array::from_fn(|k| color.iter().map(|p| p[k]).sum::<f32>() / (w * h) as f32);
            assert!((0..3).all(|k| (m[k] - c[k]).abs() < 0.02), "{c:?} -> {m:?}");
        }
    }
}
