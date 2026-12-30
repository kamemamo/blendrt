//! デノイズ。
//!  - OIDN: Blender に同梱の Open Image Denoise（Cycles と同じもの）を実行時に読み込む
//!  - deyes: 画像認識のモデルを土台にした、仕上げ用の DEYES（deyes.rs）。重みのファイルは使う人が置く
//!  - atrous: アルベドと法線を手がかりにした À-Trous ウェーブレットフィルタ（自前、CPU）

use anyhow::{bail, Result};
use rayon::prelude::*;
use std::borrow::Cow;

/// デノイズの手がかり（最初の粗い面のアルベドと法線）
pub struct Guide<'a> {
    pub albedo: Cow<'a, [[f32; 4]]>,
    pub normal: Cow<'a, [[f32; 4]]>,
    /// 手がかりのノイズを先に取ってある（OIDN にそう伝えると、手がかりの細部をそのまま信じて使う）
    clean: bool,
    /// DEYES に要る、カメラの向きとサンプル数（無ければ、DEYES を選んでも OIDN にする）
    view: Option<View>,
}

/// カメラの向き（前・右・上。長さ 1）と、1 画素あたりのサンプル数
#[derive(Clone, Copy)]
pub struct View {
    pub axes: [[f32; 3]; 3],
    pub spp: f32,
}

impl<'a> Guide<'a> {
    /// 描いたままの手がかり。速いので、ビューポートで使う
    pub fn raw(albedo: &'a [[f32; 4]], normal: &'a [[f32; 4]]) -> Self {
        Guide { albedo: albedo.into(), normal: normal.into(), clean: false, view: None }
    }

    /// 仕上げ用（段階 126）: 手がかりのノイズを、先に OIDN で取っておく。大きなボケでは手がかりにもノイズが多く、
    /// そのまま渡すと、その模様が絵に残る。OIDN を使わないとき、メモリーが足りないなどでできないときは、描いたままを使う
    /// DEYES は、描いたままの手がかりの方がよい結果になる（段階 127）
    pub fn fine(mode: &str, w: usize, h: usize, albedo: &'a [[f32; 4]], normal: &'a [[f32; 4]], view: View) -> Self {
        Guide { view: Some(view), ..Self::filtered(mode, w, h, albedo, normal) }
    }

    fn filtered(mode: &str, w: usize, h: usize, albedo: &'a [[f32; 4]], normal: &'a [[f32; 4]]) -> Self {
        if !matches!(mode, "auto" | "oidn") {
            return Self::raw(albedo, normal);
        }
        match oidn::clean_guide(w, h, albedo, normal) {
            Ok(Some((a, n))) => Guide { albedo: a.into(), normal: n.into(), clean: true, view: None },
            Ok(None) => Self::raw(albedo, normal),
            Err(e) => {
                eprintln!("警告: デノイズの手がかりを先にきれいにできないので、描いたままの手がかりを使います（{e}）");
                Self::raw(albedo, normal)
            }
        }
    }
}

/// 描き始める前に、そのデノイズが使えるかを確かめる
pub fn check(mode: &str) -> Result<()> {
    match mode {
        "auto" | "oidn" | "fast" | "atrous" | "off" | "none" => Ok(()),
        #[cfg(target_os = "macos")]
        "deyes" => crate::deyes::check(),
        m => bail!("--denoise は auto / oidn / fast / deyes / atrous / off のどれかです（{m}）"),
    }
}

/// DEYES（段階 127）。OIDN と同じく、色もアルベドも広い色域で渡す
#[cfg(target_os = "macos")]
fn deyes(w: usize, h: usize, color: &mut [[f32; 4]], guide: &Guide, view: View) -> Result<()> {
    let wide = |src: &[[f32; 4]]| -> Vec<[f32; 3]> { src.par_iter().map(|p| oidn::mul(&oidn::TO_WIDE, [p[0], p[1], p[2]])).collect() };
    let (mut c, albedo) = (wide(color), wide(&guide.albedo));
    let normal: Vec<_> = guide.normal.par_iter().map(|n| oidn::mul(&view.axes, [n[0], n[1], n[2]])).collect();
    crate::deyes::denoise(crate::deyes::Input { w, h, color: &mut c, albedo: &albedo, normal: &normal, spp: view.spp })?;
    color.par_iter_mut().zip(&c).for_each(|(p, c)| p[..3].copy_from_slice(&oidn::mul(&oidn::FROM_WIDE, *c)));
    Ok(())
}

/// mode は auto / oidn / fast / deyes / atrous / off。fast は OIDN で、手がかりを先にきれいにしない（Guide::fine が何もしない）
pub fn run(mode: &str, w: usize, h: usize, color: &mut [[f32; 4]], guide: &Guide) -> Result<Option<String>> {
    match mode {
        "off" | "none" => Ok(None),
        "atrous" => {
            atrous(w, h, color, &guide.albedo, &guide.normal);
            Ok(Some("À-Trous（自前）".into()))
        }
        #[cfg(target_os = "macos")]
        "deyes" => {
            let Some(view) = guide.view else { return run("auto", w, h, color, guide) };
            match deyes(w, h, color, guide, view) {
                Ok(()) => Ok(Some("DEYES".into())),
                Err(e) => {
                    eprintln!("警告: DEYES が使えないので、OIDN にします（{e:#}）");
                    run("auto", w, h, color, &Guide::filtered("auto", w, h, &guide.albedo, &guide.normal))
                }
            }
        }
        "oidn" | "fast" => Ok(Some(oidn::denoise(w, h, color, guide)?)),
        "auto" => match oidn::denoise(w, h, color, guide) {
            Ok(name) => Ok(Some(name)),
            Err(e) => {
                eprintln!("OIDN が使えないため自前のフィルタにします（{e}）");
                atrous(w, h, color, &guide.albedo, &guide.normal);
                Ok(Some("À-Trous（自前）".into()))
            }
        },
        m => check(m).map(|_| None),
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
    guide: &Guide,
    keep: &[f32],
) -> Result<(Option<String>, Vec<f32>)> {
    if keep.len() != color.len() || matches!(mode, "off" | "none") {
        return Ok((run(mode, w, h, color, guide)?, Vec::new()));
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
    let r = run(mode, w, h, color, guide)?;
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

    /// ある大きさ用のフィルタとバッファ（color / albedo / normal / output）。clean は、手がかりのノイズを先に取ってあるときのもの
    struct Slot {
        size: (usize, usize),
        clean: bool,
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
        fn slot(&mut self, w: usize, h: usize, clean: bool) -> Result<&Slot> {
            if let Some(i) = self.slots.iter().position(|s| s.size == (w, h) && s.clean == clean) {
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
                (a.set_bool)(filt, c"cleanAux".as_ptr(), clean);
                (a.commit_filter)(filt);
                Slot { size: (w, h), clean, filt, bufs }
            };
            self.slots.insert(0, s);
            self.check()?;
            Ok(&self.slots[0])
        }

        /// 手がかりの 1 枚（albedo か normal）のノイズを取る。メモリーを抑えるため、フィルタは取っておかずにすぐ捨てる
        fn aux(&self, name: &CStr, w: usize, h: usize, mut img: Vec<[f32; 3]>) -> Result<Vec<[f32; 3]>> {
            let a = &self.api;
            let bytes = w * h * 12;
            unsafe {
                let bufs = [(a.new_buffer)(self.dev, bytes), (a.new_buffer)(self.dev, bytes)];
                (a.write_buffer)(bufs[0], 0, bytes, img.as_ptr() as *const c_void);
                let filt = (a.new_filter)(self.dev, c"RT".as_ptr());
                (a.set_image)(filt, name.as_ptr(), bufs[0], FORMAT_FLOAT3, w, h, 0, 0, 0);
                (a.set_image)(filt, c"output".as_ptr(), bufs[1], FORMAT_FLOAT3, w, h, 0, 0, 0);
                (a.commit_filter)(filt);
                (a.execute)(filt);
                (a.read_buffer)(bufs[1], 0, bytes, img.as_mut_ptr() as *mut c_void);
                (a.release_filter)(filt);
                for b in bufs {
                    (a.release_buffer)(b);
                }
            }
            self.check()?;
            Ok(img)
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

    /// 手がかり（アルベドと法線）のノイズを取ったもの。OIDN が見つからなければ None
    #[allow(clippy::type_complexity)]
    pub fn clean_guide(w: usize, h: usize, albedo: &[[f32; 4]], normal: &[[f32; 4]]) -> Result<Option<(Vec<[f32; 4]>, Vec<[f32; 4]>)>> {
        let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            let Ok(st) = create() else { return Ok(None) };
            *guard = Some(st);
        }
        let st = guard.as_ref().unwrap();
        let go = || -> Result<_> {
            // アルベドは、色と同じ広い色域で 0〜1 にして渡し、sRGB の値に戻しておく（denoise がまた移す）
            let four = |c: [f32; 3]| [c[0], c[1], c[2], 1.0];
            let a = st.aux(c"albedo", w, h, albedo.par_iter().map(|p| mul(&TO_WIDE, [p[0], p[1], p[2]]).map(|v| v.clamp(0.0, 1.0))).collect())?;
            let a = a.into_par_iter().map(|c| four(mul(&FROM_WIDE, c))).collect();
            let n = st.aux(c"normal", w, h, normal.par_iter().map(|p| [p[0], p[1], p[2]]).collect())?;
            Ok((a, n.into_par_iter().map(four).collect()))
        };
        match go() {
            Ok(v) => Ok(Some(v)),
            Err(e) => {
                // 失敗したら作り直す（取っておいたフィルタのメモリーも空く）
                *guard = None;
                Err(e)
            }
        }
    }

    fn run(st: &mut State, w: usize, h: usize, color: &mut [[f32; 4]], guide: &super::Guide) -> Result<()> {
        let n = w * h;
        let bytes = n * 12;
        let (filt, bufs) = {
            let s = st.slot(w, h, guide.clean)?;
            (s.filt, s.bufs)
        };
        let a = &st.api;
        let pack = |src: &[[f32; 4]], wide: bool| -> Vec<[f32; 3]> {
            src.par_iter().map(|p| [p[0], p[1], p[2]]).map(|c| if wide { mul(&TO_WIDE, c) } else { c }).collect()
        };
        for (src, b, wide) in [(&*color, bufs[0], true), (&*guide.albedo, bufs[1], true), (&*guide.normal, bufs[2], false)] {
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

    pub fn denoise(w: usize, h: usize, color: &mut [[f32; 4]], guide: &super::Guide) -> Result<String> {
        let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(create()?);
        }
        let st = guard.as_mut().unwrap();
        match run(st, w, h, color, guide) {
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

    const VIEW: View = View { axes: [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], spp: 16.0 };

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
        for (c, mode) in [([1.0f32, 0.3, -0.06], "oidn"), ([1.0, 0.3, -0.06], "fast"), ([0.5, 0.5, 0.5], "oidn")] {
            let mut color = vec![[c[0], c[1], c[2], 1.0]; w * h];
            if run(mode, w, h, &mut color, &Guide::fine(mode, w, h, &albedo, &normal, VIEW)).is_err() {
                return;
            }
            let m: [f32; 3] = std::array::from_fn(|k| color.iter().map(|p| p[k]).sum::<f32>() / (w * h) as f32);
            assert!((0..3).all(|k| (m[k] - c[k]).abs() < 0.02), "{c:?} -> {m:?}");
        }
    }

    /// 手がかりを先にきれいにするのは、OIDN で仕上げるときだけ。ノイズは減り、平均は変わらない（OIDN のある環境だけ）
    #[test]
    fn fine_guide_is_less_noisy() {
        let (w, h) = (128, 128);
        // 規則的な並びだと、OIDN が模様として残すので、よく混ぜた乱数（SplitMix64）にする
        let noise = |i: usize| {
            let z = (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32 - 0.5
        };
        let albedo: Vec<_> = (0..w * h).map(|i| [0.5 + 0.4 * noise(i), 0.5 + 0.4 * noise(i + 77777), 0.5, 1.0]).collect();
        let normal: Vec<_> = (0..w * h).map(|i| [0.6 * noise(i), 0.0, 0.9, 1.0]).collect();
        for mode in ["fast", "atrous", "off"] {
            let g = Guide::fine(mode, w, h, &albedo, &normal, VIEW);
            assert!(!g.clean && *g.albedo == albedo[..] && *g.normal == normal[..]);
        }
        let g = Guide::fine("oidn", w, h, &albedo, &normal, VIEW);
        if !g.clean {
            return;
        }
        let stat = |v: &[[f32; 4]]| {
            let m = v.iter().map(|p| p[0]).sum::<f32>() / v.len() as f32;
            (m, (v.iter().map(|p| (p[0] - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt())
        };
        for (a, b) in [(&albedo, &g.albedo), (&normal, &g.normal)] {
            let ((m0, s0), (m1, s1)) = (stat(a), stat(b));
            assert!((m0 - m1).abs() < 0.02 && s1 < 0.3 * s0, "平均 {m0} -> {m1}、ばらつき {s0} -> {s1}");
        }
    }
}
