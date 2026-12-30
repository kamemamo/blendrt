//! DEYES（https://github.com/vibe007/DEYES、Apache-2.0）を 1 枚の絵のデノイズに使う（段階 127）。
//!
//! 画像認識の大きなモデル（DINOv3 ConvNeXt-S）を土台に、画素ごとの「ならし方の重み」を 6 段の解像度で決めるネットワーク。
//! 絵を直に作らず、描いた画素の重みつきの和だけを返すので、無い物を描き足さない。
//!
//! PyTorch は使わず、同じ計算を macOS の MPSGraph で組み、GPU で動かす。学習済みの重み（deyes_default.pt、205 MB）は
//! DINOv3 License で配られているので Utsuroi には入れず、使う人が置いたものを読む。
//!
//! 元の実装と違えたところ:
//!  - 動画用の入力（前のコマ、前後 3 コマ）は使わない。奥行きも渡さない（比べた 5 場面で差がなかった）
//!  - 広げてから縮める最初の 2 つの畳み込みは、重みを先に掛けて 1 つにまとめる。結果は同じで、メモリーが大きく減る
//!  - 絵を区切って 1 枚ずつ計算する。端の MARGIN 画素は隣と重ねて捨てる
//!  - 負の色を 0 で切らない。色は OIDN と同じく Rec.2020 で扱う（sRGB の外の色を保つため）
use anyhow::{Context, Result, bail, ensure};
use objc2::msg_send;
use objc2::rc::{Allocated, Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2_foundation::{NSArray, NSData, NSNumber, NSString};
use objc2_metal::*;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 重みのファイル名と、公開されているもの（Hugging Face の vv1233/DEYES）の大きさと SHA-256
pub const FILE: &str = "deyes_default.pt";
const SIZE: u64 = 214_889_655;
const SHA256: &str = "cf963b05fdcea6deedef311ef620a7116e65f0ca53b844ff528aa8eb164f911c";
/// 使う重みの、名前・ファイルの中の位置・形・並び（.pt は無圧縮の zip なので、位置が決まっている）
const TABLE: &str = include_str!("data/deyes_default.txt");

/// 1 枚の区切りの大きさの上限と、隣と重ねて捨てる幅（どちらも 32 の倍数）
const TILE: usize = 960;
const MARGIN: usize = 96;

/// 解像度の段の数と、土台のモデルの段ごとのブロックの数
const K: usize = 6;
const DEPTHS: [usize; 4] = [3, 3, 27, 3];
/// ネットワークの 36 の入力のうち、0 でないもの。最後の 1 枚は 27〜34（前後のコマが無いときはどこも同じ値）をまとめたもの
const INPUTS: [usize; 11] = [0, 1, 2, 4, 5, 6, 7, 8, 9, 17, 26];
const CH: usize = INPUTS.len() + 1;
/// 1 段目の出力: 7×7 の重み 49、段への分け方 6、強さ 1。2 段目から: 5×5 の重み 25、広げる重み 16
const OUT0: usize = 49 + K + 1;
const OUT1: usize = 25 + 16;
/// とても明るく平らな所（太陽、光源）を、ならさずに残すしきい値
const HDR_TAU: f32 = 0.5212;

type Obj = Retained<AnyObject>;

/// 重みのファイルの場所（BLENDRT_DEYES で変えられる）
pub fn path() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("BLENDRT_DEYES") {
        return Ok(p.into());
    }
    Ok(PathBuf::from(std::env::var("HOME").context("HOME がありません")?).join("Library/Application Support/blendrt").join(FILE))
}

/// 使えるか。描き始める前に確かめるためのもので、中身までは調べない
pub fn check() -> Result<()> {
    let p = path()?;
    let n = std::fs::metadata(&p).map(|m| m.len()).ok();
    let n = n.with_context(|| format!("DEYES の重み {FILE} がありません。{} に置いてください（手に入れ方は README）", p.display()))?;
    ensure!(n == SIZE, "{} の大きさが違います（{n} バイト。正しくは {SIZE}）", p.display());
    Ok(())
}

/// ダウンロードした重みのファイルを、中身を確かめてから、置き場所に写す
pub fn install(from: &Path) -> Result<PathBuf> {
    let b = std::fs::read(from).with_context(|| format!("{} を読めません", from.display()))?;
    ensure!(sha256(&b) == SHA256, "{} は、公開されている {FILE} と中身が違います", from.display());
    let to = path()?;
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&to, b).with_context(|| format!("{} に書けません", to.display()))?;
    Ok(to)
}

// ----------------------------------------------------------------------------
// 重み
// ----------------------------------------------------------------------------

/// 重みの 1 つ。畳み込みは OIHW の順
#[derive(Clone)]
struct Tensor {
    dim: Vec<usize>,
    v: Vec<f32>,
}

impl Tensor {
    /// 先頭の軸から rows の番号だけを取り出す
    fn rows(&self, rows: impl Iterator<Item = usize>) -> Tensor {
        let n = self.v.len() / self.dim[0];
        let v: Vec<f32> = rows.flat_map(|r| self.v[r * n..][..n].iter().copied()).collect();
        let mut dim = self.dim.clone();
        dim[0] = v.len() / n;
        Tensor { dim, v }
    }
}

struct Weights(HashMap<&'static str, Tensor>);

impl Weights {
    fn load(path: &Path) -> Result<Weights> {
        let file = std::fs::read(path).with_context(|| format!("{} を読めません", path.display()))?;
        ensure!(sha256(&file) == SHA256, "{} の中身が、公開されているものと違います（ダウンロードし直してください）", path.display());
        let one = |l: &'static str| -> Result<(&'static str, Tensor)> {
            let f: Vec<&str> = l.split(' ').collect();
            let at: usize = f[1].parse()?;
            let dim: Vec<usize> = f[2].split(',').map(|d| Ok(d.parse()?)).collect::<Result<_>>()?;
            let n = dim.iter().product::<usize>();
            let b = file.get(at..at + 4 * n).context("重みのファイルが短すぎます")?;
            let mut v: Vec<f32> = b.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            if f[3] == "OHWI" {
                let (i, hw) = (dim[1], dim[2] * dim[3]);
                v = v.chunks_exact(i * hw).flat_map(|o| (0..i).flat_map(move |c| (0..hw).map(move |p| o[p * i + c]))).collect();
            }
            Ok((f[0], Tensor { dim, v }))
        };
        Ok(Weights(TABLE.lines().map(one).collect::<Result<_>>()?))
    }

    fn get(&self, name: &str) -> &Tensor {
        self.0.get(name).unwrap_or_else(|| panic!("DEYES の重み {name} が表にありません"))
    }

    /// どこも同じ値になる 8 枚の入力（前後のコマをまとめる小さなネットワークに、0 を渡したときの答え）
    fn window(&self) -> Vec<f32> {
        let (b, w, c) = (self.get("window_fuser.0.bias"), self.get("window_fuser.2.weight"), self.get("window_fuser.2.bias"));
        let gelu = |x: f64| 0.5 * x * (1.0 + unsafe { erf(x * std::f64::consts::FRAC_1_SQRT_2) });
        let row = |(w, c): (&[f32], &f32)| (w.iter().zip(&b.v).map(|(w, b)| *w as f64 * gelu(*b as f64)).sum::<f64>() + *c as f64) as f32;
        w.v.chunks_exact(b.v.len()).zip(&c.v).map(row).collect()
    }

    /// 36 の入力を受ける畳み込みの重みを、0 でない CH 枚の入力だけのものにする
    fn narrow(&self, t: &Tensor) -> Tensor {
        let (n, k) = (t.dim[1], t.dim[2] * t.dim[3]);
        let win = self.window();
        let mut v = Vec::with_capacity(t.dim[0] * CH * k);
        for o in t.v.chunks_exact(n * k) {
            INPUTS.iter().for_each(|i| v.extend(&o[i * k..][..k]));
            v.extend((0..k).map(|p| win.iter().enumerate().map(|(j, w)| w * o[(27 + j) * k + p]).sum::<f32>()));
        }
        Tensor { dim: vec![t.dim[0], CH, t.dim[2], t.dim[3]], v }
    }

    /// 「3×3 の畳み込みで 16 倍の枚数にし、縦横 4 倍に並べ直し（PixelShuffle）、4×4 を 4 画素おきに畳み込む」を、
    /// 1 つの 3×3 の畳み込みにまとめる。並べ直した 4×4 画素は元の 1 画素の 16 枚なので、2 つ目は 1×1 と同じ。
    /// stem は 2 つ目の名前、first はその入力が並べ直した後の何枚目から始まるか
    fn fold(&self, stem: &str, first: usize) -> (Tensor, Tensor) {
        let (u, ub) = (self.narrow(self.get("up_ps.conv.weight")), self.get("up_ps.conv.bias"));
        let (s, sb) = (self.get(&format!("{stem}.weight")), self.get(&format!("{stem}.bias")));
        let (n, m) = (s.v.len() / s.dim[0], u.v.len() / u.dim[0]);
        let mut b = Vec::with_capacity(s.dim[0]);
        let mut v = Vec::with_capacity(s.dim[0] * m);
        for (o, bias) in s.v.chunks_exact(n).zip(&sb.v) {
            let mut row = vec![0.0f64; m];
            let mut sum = *bias as f64;
            for (d, w) in o.iter().enumerate() {
                let d = first * 16 + d;
                sum += (*w * ub.v[d]) as f64;
                row.iter_mut().zip(&u.v[d * m..][..m]).for_each(|(r, u)| *r += *w as f64 * *u as f64);
            }
            b.push(sum as f32);
            v.extend(row.iter().map(|x| *x as f32));
        }
        (Tensor { dim: vec![s.dim[0], CH, 3, 3], v }, Tensor { dim: vec![s.dim[0]], v: b })
    }
}

unsafe extern "C" {
    // どちらも macOS の libSystem にある
    fn erf(x: f64) -> f64;
    fn CC_SHA256(data: *const u8, len: u32, md: *mut u8) -> *mut u8;
}

fn sha256(b: &[u8]) -> String {
    let mut md = [0u8; 32];
    unsafe { CC_SHA256(b.as_ptr(), b.len() as u32, md.as_mut_ptr()) };
    md.iter().map(|b| format!("{b:02x}")).collect()
}

// ----------------------------------------------------------------------------
// ネットワーク（MPSGraph）
// ----------------------------------------------------------------------------
const F32: u32 = 0x1000_0000 | 32;
const F16: u32 = 0x1000_0000 | 16;

fn class(name: &std::ffi::CStr) -> Result<&'static AnyClass> {
    if AnyClass::get(c"MPSGraph").is_none() {
        // デノイズを使わないときの起動を遅くしないよう、要るときに読み込む
        let p = "/System/Library/Frameworks/MetalPerformanceShadersGraph.framework/MetalPerformanceShadersGraph";
        std::mem::forget(unsafe { libloading::Library::new(p) }.context("MetalPerformanceShadersGraph を読み込めません")?);
    }
    AnyClass::get(name).with_context(|| format!("{name:?} がありません（macOS が古いようです）"))
}

fn numbers(v: impl IntoIterator<Item = usize>) -> Retained<NSArray<NSNumber>> {
    NSArray::from_retained_slice(&v.into_iter().map(NSNumber::new_usize).collect::<Vec<_>>())
}

const NONE: Option<&NSString> = None;

/// グラフを組む道具。テンソルは NCHW
struct Net<'a> {
    g: Obj,
    w: &'a Weights,
}

impl Net<'_> {
    fn constant(&self, t: &Tensor, dim: &[usize], ty: u32) -> Obj {
        let data = if ty == F16 {
            NSData::with_bytes(&t.v.iter().flat_map(|v| half::f16::from_f32(*v).to_le_bytes()).collect::<Vec<u8>>())
        } else {
            NSData::with_bytes(&t.v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>())
        };
        unsafe { msg_send![&*self.g, constantWithData: &*data, shape: &*numbers(dim.iter().copied()), dataType: ty] }
    }
    fn scalar(&self, v: f64, ty: u32) -> Obj {
        unsafe { msg_send![&*self.g, constantWithScalar: v, dataType: ty] }
    }
    fn add(&self, a: &Obj, b: &Obj) -> Obj {
        unsafe { msg_send![&*self.g, additionWithPrimaryTensor: &**a, secondaryTensor: &**b, name: NONE] }
    }
    fn mul(&self, a: &Obj, b: &Obj) -> Obj {
        unsafe { msg_send![&*self.g, multiplicationWithPrimaryTensor: &**a, secondaryTensor: &**b, name: NONE] }
    }
    fn cast(&self, x: &Obj, ty: u32) -> Obj {
        unsafe { msg_send![&*self.g, castTensor: &**x, toType: ty, name: NONE] }
    }
    fn sigmoid(&self, x: &Obj) -> Obj {
        unsafe { msg_send![&*self.g, sigmoidWithTensor: &**x, name: NONE] }
    }
    fn silu(&self, x: &Obj) -> Obj {
        self.mul(x, &self.sigmoid(x))
    }
    fn gelu(&self, x: &Obj) -> Obj {
        let e: Obj = unsafe { msg_send![&*self.g, erfWithTensor: &*self.mul(x, &self.scalar(std::f64::consts::FRAC_1_SQRT_2, F16)), name: NONE] };
        self.mul(&self.mul(x, &self.scalar(0.5, F16)), &self.add(&e, &self.scalar(1.0, F16)))
    }

    fn conv_with(&self, x: &Obj, w: &Tensor, b: &Tensor, stride: usize, pad: usize) -> Obj {
        let (o, i) = (w.dim[0], w.dim[1]);
        // 入力 1 枚ずつの畳み込み（深さ方向に分けたもの）は、重みの 2 つ目の軸が 1 になっている
        let groups = if i == 1 && o > 1 { o } else { 1 };
        let (h, k) = if w.dim.len() == 4 { (w.dim[2], w.dim[3]) } else { (1, 1) };
        let weights = self.constant(w, &[o, i, h, k], F16);
        let y: Obj = unsafe {
            let d: Obj = msg_send![class(c"MPSGraphConvolution2DOpDescriptor").unwrap(), descriptorWithStrideInX: stride, strideInY: stride,
                dilationRateInX: 1usize, dilationRateInY: 1usize, groups: groups, paddingLeft: pad, paddingRight: pad, paddingTop: pad,
                paddingBottom: pad, paddingStyle: 0usize, dataLayout: 0usize, weightsLayout: 2usize];
            msg_send![&*self.g, convolution2DWithSourceTensor: &**x, weightsTensor: &*weights, descriptor: &*d, name: NONE]
        };
        self.add(&y, &self.constant(b, &[1, o, 1, 1], F16))
    }
    fn conv(&self, x: &Obj, name: &str, stride: usize, pad: usize) -> Obj {
        self.conv_with(x, self.w.get(&format!("{name}.weight")), self.w.get(&format!("{name}.bias")), stride, pad)
    }

    /// 画素ごとに、枚数の方向の平均を 0、ばらつきを 1 にそろえる。2 乗が 16 ビットからあふれないよう 32 ビットで計算する
    fn norm(&self, x: &Obj, name: &str) -> Obj {
        let (w, b) = (self.w.get(&format!("{name}.weight")), self.w.get(&format!("{name}.bias")));
        let x = self.cast(x, F32);
        let axes = numbers([1]);
        let dim = [1, w.v.len(), 1, 1];
        let y: Obj = unsafe {
            let m: Obj = msg_send![&*self.g, meanOfTensor: &*x, axes: &*axes, name: NONE];
            let v: Obj = msg_send![&*self.g, varianceOfTensor: &*x, meanTensor: &*m, axes: &*axes, name: NONE];
            msg_send![&*self.g, normalizationWithTensor: &*x, meanTensor: &*m, varianceTensor: &*v, gammaTensor: &*self.constant(w, &dim, F32),
                betaTensor: &*self.constant(b, &dim, F32), epsilon: 1e-6f32, name: NONE]
        };
        self.cast(&y, F16)
    }

    /// ConvNeXt のブロック。names は 7×7・正規化・1×1・1×1 の名前（土台のモデルとデコーダーで違う）
    fn block(&self, x: &Obj, name: &str, names: [&str; 4]) -> Obj {
        let n = names.map(|s| format!("{name}.{s}"));
        let y = self.norm(&self.conv(x, &n[0], 1, 3), &n[1]);
        let y = self.conv(&self.gelu(&self.conv(&y, &n[2], 1, 0)), &n[3], 1, 0);
        let g = self.w.get(&format!("{name}.gamma"));
        self.add(x, &self.mul(&y, &self.constant(g, &[1, g.v.len(), 1, 1], F16)))
    }
    fn small(&self, x: &Obj, name: &str) -> Obj {
        self.block(x, name, ["dwconv", "norm", "pwconv1", "pwconv2"])
    }

    /// 縦横 2 倍に広げて 3×3。(h, w) は広げた後の大きさ
    fn up(&self, x: &Obj, name: &str, (h, w): (usize, usize)) -> Obj {
        let y: Obj = unsafe {
            msg_send![&*self.g, resizeTensor: &**x, size: &*numbers([h, w]), mode: 0usize, centerResult: true, alignCorners: false,
                layout: 0usize, name: NONE]
        };
        self.conv(&y, &format!("{name}.conv"), 1, 1)
    }

    /// 土台のモデル。色を通し、色のほかの入力（法線など）は別の小さな塔に通して段ごとに足す
    fn encoder(&self, x: &Obj) -> Vec<Obj> {
        let (w, b) = self.w.fold("encoder.stages.0.downsample_layers.0", 0);
        let mut h = self.norm(&self.conv_with(x, &w, &b, 1, 1), "encoder.stages.0.downsample_layers.1");
        let (w, b) = self.w.fold("encoder.aux.stem.0", 3);
        let mut a = self.gelu(&self.conv(&self.gelu(&self.conv_with(x, &w, &b, 1, 1)), "encoder.aux.stem.2", 1, 1));
        let mut out = Vec::new();
        for (i, depth) in DEPTHS.iter().enumerate() {
            let s = format!("encoder.stages.{i}");
            if i > 0 {
                h = self.conv(&self.norm(&h, &format!("{s}.downsample_layers.0")), &format!("{s}.downsample_layers.1"), 2, 0);
                a = self.gelu(&self.conv(&a, &format!("encoder.aux.down{}.0", 4 << i), 2, 0));
            }
            for j in 0..*depth {
                h = self.block(&h, &format!("{s}.layers.{j}"), ["depthwise_conv", "layer_norm", "pointwise_conv1", "pointwise_conv2"]);
            }
            h = self.add(&h, &self.conv(&a, &format!("encoder.aux.proj.{i}"), 1, 0));
            out.push(h.clone());
        }
        out
    }

    /// 段ごとの出口。使う枚数だけを取り出し、重みは足して 1 になるようにする。返すのは [1, 高さ, 幅, 枚数]
    fn head(&self, x: &Obj, i: usize) -> Obj {
        let y = self.silu(&self.conv(x, &format!("heads.{i}.conv1"), 1, 1));
        let y = self.silu(&self.conv(&y, &format!("heads.{i}.conv2"), 1, 1));
        let (w, b) = (self.w.get(&format!("heads.{i}.conv3.weight")), self.w.get(&format!("heads.{i}.conv3.bias")));
        // 1 段目の 49〜75 は、前のコマの混ぜ方
        let rows = |t: &Tensor| if i == 0 { t.rows((0..49).chain(76..83)) } else { t.clone() };
        let y = self.cast(&self.conv_with(&y, &rows(w), &rows(b), 1, 1), F32);
        let cut = |from: usize, n: usize| -> Obj {
            unsafe { msg_send![&*self.g, sliceTensor: &*y, dimension: 1usize, start: from as isize, length: n as isize, name: NONE] }
        };
        let soft = |t: Obj| -> Obj { unsafe { msg_send![&*self.g, softMaxWithTensor: &*t, axis: 1isize, name: NONE] } };
        let parts = if i == 0 {
            vec![soft(cut(0, 49)), soft(cut(49, K)), self.sigmoid(&cut(49 + K, 1))]
        } else {
            vec![soft(cut(0, 25)), self.mul(&soft(cut(25, 16)), &self.scalar(4.0, F32))]
        };
        unsafe {
            let t: Obj = msg_send![&*self.g, concatTensors: &*NSArray::from_retained_slice(&parts), dimension: 1isize, name: NONE];
            msg_send![&*self.g, transposeTensor: &*t, permutation: &*numbers([0, 2, 3, 1]), name: NONE]
        }
    }

    fn build(&self, x: &Obj, (h, w): (usize, usize)) -> Vec<Obj> {
        let size = |i: usize| (h >> i, w >> i);
        let enc = self.encoder(x);
        let mut lat: Vec<Obj> =
            enc.iter().enumerate().map(|(i, f)| self.norm(&self.conv(f, &format!("lat.{i}.0"), 1, 0), &format!("lat.{i}.1"))).collect();
        lat.push(self.conv(&lat[3], "enc_down", 2, 0));
        lat.push(self.conv(&lat[4], "enc_down2", 2, 0));
        // 元の解像度と半分の解像度では、入力そのものからも足す
        let bypass = |name: &str, stride: usize, pad: usize| {
            let w = self.w.narrow(self.w.get(&format!("{name}.0.weight")));
            let y = self.conv_with(x, &w, self.w.get(&format!("{name}.0.bias")), stride, pad);
            self.small(&self.norm(&y, &format!("{name}.1")), &format!("{name}.2.0"))
        };
        let mut d = self.small(&lat[5], "top.0");
        let mut out = vec![self.head(&d, 5)];
        for i in (0..5).rev() {
            let mut u = self.up(&d, &format!("ups.{i}"), size(i));
            match i {
                0 => u = self.add(&u, &bypass("bypass1", 1, 1)),
                1 => u = self.add(&u, &bypass("bypass2", 2, 0)),
                _ => {}
            }
            d = self.small(&self.add(&u, &lat[i]), &format!("dec.{i}.0"));
            out.push(self.head(&d, i));
        }
        out.reverse();
        out
    }
}

type Buffer = Retained<ProtocolObject<dyn MTLBuffer>>;

/// 決まった大きさの区切り 1 枚を計算するもの
struct Engine {
    size: (usize, usize),
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    exe: Obj,
    input: Buffer,
    output: Vec<Buffer>,
}

// 同時に使わないよう Mutex で守る
unsafe impl Send for Engine {}

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

impl Engine {
    fn new(w: &Weights, (h, wd): (usize, usize)) -> Result<Engine> {
        autoreleasepool(|_| {
            let dev = MTLCreateSystemDefaultDevice().context("Metal の GPU がありません")?;
            let queue = dev.newCommandQueue().context("コマンドキューを作れません")?;
            let net = Net { g: unsafe { msg_send![class(c"MPSGraph")?, new] }, w };
            let dim = numbers([1, CH, h, wd]);
            let out;
            let exe: Obj = unsafe {
                let x: Obj = msg_send![&*net.g, placeholderWithShape: &*dim, dataType: F32, name: NONE];
                out = NSArray::from_retained_slice(&net.build(&net.cast(&x, F16), (h, wd)));
                let a: Allocated<AnyObject> = msg_send![class(c"MPSGraphShapedType")?, alloc];
                let ty: Obj = msg_send![a, initWithShape: &*dim, dataType: F32];
                let feeds: Obj = msg_send![class(c"NSDictionary")?, dictionaryWithObject: &*ty, forKey: &*x];
                let gd: Obj = msg_send![class(c"MPSGraphDevice")?, deviceWithMTLDevice: &*dev];
                let none: Option<&AnyObject> = None;
                let opt: Obj = msg_send![class(c"MPSGraphCompilationDescriptor")?, new];
                // 標準の段階 1 は、Neural Engine で動かす準備を始めて、初めてのときに 1 分近くかかり、メモリーも 11 GB 使う
                let _: () = msg_send![&*opt, setOptimizationLevel: 0u64];
                msg_send![&*net.g, compileWithDevice: &*gd, feeds: &*feeds, targetTensors: &*out, targetOperations: none,
                    compilationDescriptor: &*opt]
            };
            let buffer =
                |n: usize| dev.newBufferWithLength_options(n * 4, MTLResourceOptions::StorageModeShared).context("GPU のメモリーが足りません");
            let output = (0..K).map(|i| buffer((h >> i) * (wd >> i) * if i == 0 { OUT0 } else { OUT1 })).collect::<Result<_>>()?;
            Ok(Engine { size: (h, wd), queue, exe, input: buffer(CH * h * wd)?, output })
        })
    }

    fn input(&mut self) -> &mut [f32] {
        unsafe { std::slice::from_raw_parts_mut(self.input.contents().as_ptr() as *mut f32, CH * self.size.0 * self.size.1) }
    }

    fn output(&self, i: usize) -> &[f32] {
        let n = (self.size.0 >> i) * (self.size.1 >> i) * if i == 0 { OUT0 } else { OUT1 };
        unsafe { std::slice::from_raw_parts(self.output[i].contents().as_ptr() as *const f32, n) }
    }

    fn run(&mut self) -> Result<()> {
        let (h, w) = self.size;
        autoreleasepool(|_| -> Result<()> {
            let data = |b: &Buffer, dim: [usize; 4]| -> Result<Obj> {
                unsafe {
                    let a: Allocated<AnyObject> = msg_send![class(c"MPSGraphTensorData")?, alloc];
                    Ok(msg_send![a, initWithMTLBuffer: &**b, shape: &*numbers(dim), dataType: F32])
                }
            };
            let x = NSArray::from_retained_slice(&[data(&self.input, [1, CH, h, w])?]);
            let y = self.output.iter().enumerate().map(|(i, b)| data(b, [1, h >> i, w >> i, if i == 0 { OUT0 } else { OUT1 }]));
            let y = NSArray::from_retained_slice(&y.collect::<Result<Vec<_>>>()?);
            let none: Option<&AnyObject> = None;
            let _: Retained<NSArray> = unsafe {
                msg_send![&*self.exe, runWithMTLCommandQueue: &*self.queue, inputsArray: &*x, resultsArray: &*y, executionDescriptor: none]
            };
            Ok(())
        })?;
        // GPU の失敗（メモリー不足など）は知らされないので、答えで確かめる。どの画素でも、重みの和は 1
        for i in 0..K {
            let (n, m) = if i == 0 { (OUT0, 49) } else { (OUT1, 25) };
            let ok = |p: &[f32]| p.iter().all(|v| v.is_finite()) && (p[..m].iter().sum::<f32>() - 1.0).abs() < 1e-3;
            ensure!(self.output(i).par_chunks_exact(n).all(ok), "DEYES の計算が正しく終わりませんでした（GPU のメモリーが足りないようです）");
        }
        Ok(())
    }
}

// ----------------------------------------------------------------------------
// 重みを絵に当てる
// ----------------------------------------------------------------------------

/// 段ごとの絵と、広げる重みと、強さ。区切りごとに書き足す
struct Canvas {
    w: usize,
    h: usize,
    level: Vec<Vec<[f32; 3]>>,
    /// i 番目は、i + 1 段目を i 段目の大きさに広げる重み
    up: Vec<Vec<[f32; 16]>>,
    gate: Vec<f32>,
}

impl Canvas {
    fn new(w: usize, h: usize) -> Canvas {
        let area = |i: usize| (w >> i) * (h >> i);
        Canvas {
            w,
            h,
            level: (0..K).map(|i| vec![[0.0; 3]; area(i)]).collect(),
            up: (1..K).map(|i| vec![[0.0; 16]; area(i)]).collect(),
            gate: vec![0.0; w * h],
        }
    }

    /// 区切り 1 枚の答え out（幅 tw）のうち、(x0, y0)〜(x1, y1) の画素の分を足す。(tx, ty) は区切りの左上、hdr は残す割合
    #[allow(clippy::type_complexity)]
    fn paste(
        &mut self,
        (tw, out): (usize, &[&[f32]]),
        img: &[[f32; 3]],
        hdr: &[f32],
        (tx, ty): (usize, usize),
        (x0, y0, x1, y1): (usize, usize, usize, usize),
    ) {
        let (w, h) = (self.w, self.h);
        let k0 = out[0];
        self.gate.par_chunks_mut(w).enumerate().skip(y0).take(y1 - y0).for_each(|(y, row)| {
            for x in x0..x1 {
                row[x] = k0[((y - ty) * tw + x - tx) * OUT0 + 49 + K];
            }
        });
        for i in 0..K {
            // この段に回す色（2^i 画素四方の平均）と、その散らし方
            let s = 1 << i;
            let (cx0, cy0, cx1, cy1) = (x0 / s, y0 / s, x1 / s, y1 / s);
            let cw = cx1 - cx0;
            let part = |x: usize, y: usize| {
                let p = k0[((y - ty) * tw + x - tx) * OUT0 + 49 + i];
                let g = hdr[y * w + x];
                (1.0 - g) * p + if i == 0 { g } else { 0.0 }
            };
            let src: Vec<[f32; 3]> = (0..cw * (cy1 - cy0))
                .into_par_iter()
                .with_min_len(1024)
                .map(|j| {
                    let (bx, by) = ((cx0 + j % cw) * s, (cy0 + j / cw) * s);
                    let mut c = [0.0; 3];
                    for y in by..by + s {
                        for x in bx..bx + s {
                            let p = part(x, y);
                            (0..3).for_each(|k| c[k] += p * img[y * w + x][k]);
                        }
                    }
                    c.map(|v| v / (s * s) as f32)
                })
                .collect();
            let (out, n, size) = (out[i], if i == 0 { OUT0 } else { OUT1 }, if i == 0 { 7 } else { 5 });
            let at = |x: usize, y: usize| ((y - ty / s) * (tw / s) + x - tx / s) * n;
            // 画素 (sx, sy) の色を、まわりの size 四方に散らす。書く先の行ごとに分けて、並べて計算する
            let r = size / 2;
            let lw = w >> i;
            let rows = cy0.saturating_sub(r)..(cy1 + r).min(h >> i);
            self.level[i].par_chunks_mut(lw).enumerate().skip(rows.start).take(rows.len()).for_each(|(y, row)| {
                for sy in y.saturating_sub(r).max(cy0)..(y + r + 1).min(cy1) {
                    let dy = sy + r - y;
                    for sx in cx0..cx1 {
                        let c = src[(sy - cy0) * cw + sx - cx0];
                        let k = &out[at(sx, sy) + dy * size..][..size];
                        let g = if i == 0 { hdr[sy * w + sx] } else { 0.0 };
                        for (dx, k) in k.iter().enumerate() {
                            // 行き先は sx + r - dx
                            let x = sx + r;
                            if x < dx || x - dx >= lw {
                                continue;
                            }
                            let k = (1.0 - g) * k + if dx == r && dy == r { g } else { 0.0 };
                            let t = &mut row[x - dx];
                            (0..3).for_each(|j| t[j] += k * c[j]);
                        }
                    }
                }
            });
            if i > 0 {
                self.up[i - 1].par_chunks_mut(lw).enumerate().skip(cy0).take(cy1 - cy0).for_each(|(y, row)| {
                    for (x, u) in row.iter_mut().enumerate().take(cx1).skip(cx0) {
                        u.copy_from_slice(&out[at(x, y) + 25..][..16]);
                    }
                });
            }
        }
    }

    /// 粗い段から順に、広げて足していく
    fn finish(mut self, img: &mut [[f32; 3]]) {
        for i in (0..K - 1).rev() {
            let (fine, coarse) = self.level.split_at_mut(i + 1);
            let (src, up, cw, ch) = (&coarse[0], &self.up[i], self.w >> (i + 1), self.h >> (i + 1));
            fine[i].par_chunks_mut(cw * 2).enumerate().for_each(|(y, row)| {
                // 粗い画素 (cx, cy) は、細かい画素の 2cx - 1 〜 2cx + 2 に広がる
                for cy in (y.saturating_sub(2)).div_ceil(2)..((y + 1) / 2 + 1).min(ch) {
                    let a = y + 1 - 2 * cy;
                    for cx in 0..cw {
                        let (c, k) = (src[cy * cw + cx], &up[cy * cw + cx][a * 4..][..4]);
                        for (b, k) in k.iter().enumerate() {
                            let x = 2 * cx + b;
                            if x == 0 || x > cw * 2 {
                                continue;
                            }
                            (0..3).for_each(|j| row[x - 1][j] += k * c[j]);
                        }
                    }
                }
            });
        }
        img.par_iter_mut().zip(&self.level[0]).zip(&self.gate).for_each(|((c, d), g)| (0..3).for_each(|k| c[k] += g * (d[k] - c[k])));
    }
}

/// 32 の倍数に広げるとき、はみ出した所は折り返した画素を使う
fn mirror(i: usize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let j = i % (2 * n - 2);
    if j < n { j } else { 2 * n - 2 - j }
}

/// 長さ n（32 の倍数）を、TILE までの大きさで何枚かに分けるときの、重ねる無駄がいちばん少ない 1 枚の大きさ
fn fit(n: usize) -> usize {
    (1..).map(|k| (n + 2 * MARGIN * (k - 1)).div_ceil(k).next_multiple_of(32)).find(|s| *s <= TILE).unwrap()
}

/// 長さ n（32 の倍数）を size ずつに区切る。(区切りの始まり, 使う所の始まり, 使う所の終わり)
fn split(n: usize, size: usize) -> Vec<(usize, usize, usize)> {
    if n <= size {
        return vec![(0, 0, n)];
    }
    let mut v = Vec::new();
    let mut from = 0;
    while from < n {
        let at = from.saturating_sub(MARGIN).min(n - size);
        let to = if at + size == n { n } else { at + size - MARGIN };
        v.push((at, from, to));
        from = to;
    }
    v
}

/// 描いた絵の情報。normal は (前, 右, 上) の向き、albedo は 0〜1 を超えてもよい。どちらも Rec.2020 の色と同じ並び
pub struct Input<'a> {
    pub w: usize,
    pub h: usize,
    /// 負の値のない広い色域の色（結果もここに返す）
    pub color: &'a mut [[f32; 3]],
    pub albedo: &'a [[f32; 3]],
    pub normal: &'a [[f32; 3]],
    /// 1 画素あたりのサンプル数
    pub spp: f32,
}

/// GPU に置いたネットワーク（重みと途中の計算の場所）を手放す
pub fn release() {
    *ENGINE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub fn denoise(i: Input) -> Result<()> {
    let mut guard = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let r = go(&mut guard, i);
    if r.is_err() {
        *guard = None; // 次の呼び出しでもう一度試す
    }
    r
}

fn go(engine: &mut Option<Engine>, i: Input) -> Result<()> {
    if i.color.is_empty() {
        bail!("絵の大きさが 0 です");
    }
    let (w, h) = (i.w.next_multiple_of(32), i.h.next_multiple_of(32));
    let size = (fit(h), fit(w));
    if engine.as_ref().is_none_or(|e| e.size != size) {
        *engine = None;
        *engine = Some(Engine::new(&Weights::load(&path()?)?, size)?);
    }
    let engine = engine.as_mut().unwrap();

    // 明るさは絵全体の平均で割ってそろえる（区切りごとではない）
    let src = |x: usize, y: usize| mirror(y, i.h) * i.w + mirror(x, i.w);
    let n = i.color.len() as f64;
    let mean = (i.color.par_iter().map(|c| c.iter().map(|v| *v as f64).sum::<f64>()).sum::<f64>() / (3.0 * n) + 1e-8) as f32;
    let lum = |c: &[f32; 3]| ((c[0] + c[1] + c[2]) / 3.0).max(0.0);
    let bright = (i.color.par_iter().map(|c| lum(c) as f64).sum::<f64>() / n).max(1e-8) as f32;
    let mut img: Vec<[f32; 3]> = (0..w * h).into_par_iter().map(|j| i.color[src(j % w, j / w)]).collect();
    let log: Vec<f32> = img.par_iter().map(|c| (lum(c).max(1e-12) / bright).log2().clamp(-16.0, 24.0) / 8.0).collect();
    let hdr: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|j| {
            let (x, y) = (j % w, j / w);
            let near = |y: usize| log[y * w + x.saturating_sub(1)..y * w + (x + 2).min(w)].iter().copied().fold(f32::MAX, f32::min);
            let m = (y.saturating_sub(1)..(y + 2).min(h)).map(near).fold(f32::MAX, f32::min);
            ((m - HDR_TAU) / 0.5).clamp(0.0, 1.0)
        })
        .collect();
    let spp = 2.0 * i.spp.clamp(1.0, 128.0).log2() / 9.0 - 1.0;

    let mut canvas = Canvas::new(w, h);
    for (ty, y0, y1) in split(h, size.0) {
        for (tx, x0, x1) in split(w, size.1) {
            let area = size.0 * size.1;
            engine.input().par_chunks_mut(area).enumerate().for_each(|(ch, plane)| {
                for (j, v) in plane.iter_mut().enumerate() {
                    let (x, y) = (tx + j % size.1, ty + j / size.1);
                    let p = y * w + x;
                    *v = match ch {
                        0..=2 => ((1.0 + 16.0 * (img[p][ch] / mean).max(0.0)).ln() / 17f32.ln() / 0.5 - 1.0).clamp(-1.0, 3.0),
                        3..=5 => {
                            let n = i.normal[src(x, y)];
                            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                            if l > 1e-6 { n[ch - 3] / l } else { 0.0 }
                        }
                        6..=8 => 2.0 * i.albedo[src(x, y)][ch - 6].clamp(0.0, 1.0) - 1.0,
                        9 => spp,
                        10 => log[p],
                        _ => 1.0,
                    };
                }
            });
            engine.run()?;
            let out: Vec<&[f32]> = (0..K).map(|i| engine.output(i)).collect();
            canvas.paste((size.1, &out), &img, &hdr, (tx, ty), (x0, y0, x1, y1));
        }
    }
    canvas.finish(&mut img);
    let ok = img.par_iter().flatten().all(|v| v.is_finite());
    ensure!(ok, "DEYES の答えに数でない値があります");
    for (row, out) in img.chunks_exact(w).zip(i.color.chunks_exact_mut(i.w)) {
        out.copy_from_slice(&row[..i.w]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 決まった並びの乱数（0〜1）
    fn noise(i: usize) -> f32 {
        let z = (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    /// 重みの表: 数、名前、位置がファイルに収まること
    #[test]
    fn table_fits_the_file() {
        let mut n = 0;
        let mut names = std::collections::HashSet::new();
        for l in TABLE.lines() {
            let f: Vec<&str> = l.split(' ').collect();
            let len = f[2].split(',').map(|d| d.parse::<usize>().unwrap()).product::<usize>();
            assert!(f.len() == 4 && f[1].parse::<usize>().unwrap() + 4 * len <= SIZE as usize && names.insert(f[0]), "{l}");
            n += len;
        }
        assert_eq!((names.len(), n > 53_000_000), (510, true));
    }

    /// 区切りは、隙間も重なりもなく全体を覆い、使う所は端から MARGIN 以上離れている（絵の端は別）
    #[test]
    fn tiles_cover_the_image() {
        for n in (32..=8192).step_by(32) {
            let size = fit(n);
            assert!(size.is_multiple_of(32) && size <= TILE);
            let mut at = 0;
            for (t, a, b) in split(n, size) {
                assert!(a == at && b > a && t % 32 == 0 && a % 32 == 0 && t + size <= n, "{n}");
                assert!((t == 0 || a >= t + MARGIN) && (t + size == n || b + MARGIN <= t + size), "{n}");
                at = b;
            }
            assert_eq!(at, n);
        }
        assert_eq!((0..7).map(|i| mirror(i, 3)).collect::<Vec<_>>(), [0, 1, 2, 1, 0, 1, 2]);
        assert_eq!(mirror(31, 1), 0);
    }

    /// 全体の答え（NHWC）から、区切りの分を切り出す
    fn cut(all: &[Vec<f32>], w: usize, (tx, ty): (usize, usize), (tw, th): (usize, usize)) -> Vec<Vec<f32>> {
        let one = |(i, v): (usize, &Vec<f32>)| {
            let n = if i == 0 { OUT0 } else { OUT1 };
            (0..th >> i).flat_map(|y| v[(((ty >> i) + y) * (w >> i) + (tx >> i)) * n..][..(tw >> i) * n].to_vec()).collect()
        };
        all.iter().enumerate().map(one).collect()
    }

    /// 重みを当てる所: 区切って足しても全体で足したのと同じで、一様な色は（端を除いて）一様のまま
    #[test]
    fn kernels_apply_the_same_in_tiles() {
        let (w, h) = (256usize, 224usize);
        let all: Vec<Vec<f32>> = (0..K)
            .map(|i| {
                let n = if i == 0 { OUT0 } else { OUT1 };
                let mut v: Vec<f32> = (0..(w >> i) * (h >> i) * n).map(|j| noise(j + (i << 40))).collect();
                for p in v.chunks_exact_mut(n) {
                    let groups = if i == 0 { vec![(0, 49, 1.0), (49, 55, 1.0)] } else { vec![(0, 25, 1.0), (25, 41, 4.0)] };
                    for (a, b, sum) in groups {
                        let s: f32 = p[a..b].iter().sum();
                        p[a..b].iter_mut().for_each(|v| *v *= sum / s);
                    }
                }
                v
            })
            .collect();
        let hdr: Vec<f32> = (0..w * h).map(|j| (noise(j + 9) * 3.0 - 2.0).max(0.0)).collect();
        let run = |img: &[[f32; 3]], tiles: &[(usize, usize)]| {
            let mut c = Canvas::new(w, h);
            for &(x0, x1) in tiles {
                // 使う所の左右に 32 画素の余りを付けた区切り
                let (tx, tw) = (x0.saturating_sub(32), (x1 + 32).min(w) - x0.saturating_sub(32));
                let t = cut(&all, w, (tx, 0), (tw, h));
                c.paste((tw, &t.iter().map(|v| &v[..]).collect::<Vec<_>>()), img, &hdr, (tx, 0), (x0, 0, x1, h));
            }
            let mut out = img.to_vec();
            c.finish(&mut out);
            out
        };
        let img: Vec<[f32; 3]> = (0..w * h).map(|j| [noise(j), 2.0 * noise(j + 5), -noise(j + 7)]).collect();
        let (a, b) = (run(&img, &[(0, w)]), run(&img, &[(0, 96), (96, 160), (160, w)]));
        assert!(a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-5));
        // 散らす重みは画素ごとに違うので、1 画素ずつは揺れるが、合計は（外へ出る端の分を除いて）変わらない
        let flat = run(&vec![[1.0, 0.5, -0.1]; w * h], &[(0, w)]);
        let mut sum = [0.0f32; 3];
        let mid: Vec<usize> = (0..w * h).filter(|j| (96..w - 96).contains(&(j % w)) && (96..h - 96).contains(&(j / w))).collect();
        mid.iter().for_each(|&j| (0..3).for_each(|k| sum[k] += flat[j][k] / mid.len() as f32));
        assert!((sum[0] - 1.0).abs() < 0.03 && (sum[1] - 0.5).abs() < 0.02 && (sum[2] + 0.1).abs() < 0.01, "{sum:?}");
    }

    /// 重みのファイルがある環境だけ: ノイズが減り、色が変わらず、半端な大きさでも動く
    #[test]
    fn network_removes_noise() {
        if check().is_err() {
            return;
        }
        for (w, h) in [(150, 101), (20, 7)] {
            let want = [0.6f32, 0.3, 0.02];
            let mut color: Vec<[f32; 3]> = (0..w * h).map(|j| want.map(|c| c * 2.0 * noise(j))).collect();
            let (albedo, normal) = (vec![[0.5; 3]; w * h], vec![[-1.0, 0.0, 0.0]; w * h]);
            let stat = |c: &[[f32; 3]]| {
                let m = c.iter().map(|c| c[0]).sum::<f32>() / c.len() as f32;
                (m, (c.iter().map(|c| (c[0] - m).powi(2)).sum::<f32>() / c.len() as f32).sqrt())
            };
            let (m0, s0) = stat(&color);
            denoise(Input { w, h, color: &mut color, albedo: &albedo, normal: &normal, spp: 1.0 }).unwrap();
            let (m1, s1) = stat(&color);
            assert!((m1 / m0 - 1.0).abs() < 0.1 && s1 < 0.3 * s0, "{w}x{h} 平均 {m0} -> {m1}、ばらつき {s0} -> {s1}");
            assert!(color.iter().all(|c| (c[1] / c[0] - 0.5).abs() < 1e-3));
        }
        release();
    }
}
