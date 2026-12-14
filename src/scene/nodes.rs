//! ノード木を GPU で評価する小さな命令列（ノードプログラム）に変換する。
//!
//! マテリアルの入力（ベースカラー・ラフネスなど）につながるノードを、Cycles の SVM と同じ
//! 計算をする命令の列にする。値はすべて 4 成分のレジスタに入れ、スカラーは 4 成分に
//! 同じ値を入れる（float → ベクトル・色の変換がいらない）。
//!
//! 命令の引数（オペランド）は 32 ビットで、
//! - bit31: 1 なら定数（マテリアルの定数表の番号）、0 ならレジスタ
//! - bit28-30: 0 ならそのまま、1-4 なら x/y/z/w の 1 成分を 4 成分に広げる
//! - bit0-27: 番号
//!
//! コンパイル中はレジスタ番号の代わりに値の通し番号（SSA）を使い、最後に
//! 生きている範囲を見て実際のレジスタを割り当てる。

use super::*;

// --- 命令（GPU 側 pathtrace.metal の OP_* と同じ番号） ---
pub const OP_MATH: u32 = 1;
pub const OP_VMATH: u32 = 2;
pub const OP_MIX_F: u32 = 3;
pub const OP_MIX_V: u32 = 4;
pub const OP_MIX_C: u32 = 5;
pub const OP_CONV: u32 = 6;
pub const OP_MAPRANGE: u32 = 7;
pub const OP_CLAMP: u32 = 8;
pub const OP_RAMP: u32 = 9;
pub const OP_SEPCOL: u32 = 10;
pub const OP_COMBCOL: u32 = 11;
pub const OP_COMBXYZ: u32 = 12;
pub const OP_INVERT: u32 = 13;
pub const OP_HSV: u32 = 14;
pub const OP_BRICON: u32 = 15;
pub const OP_GAMMA: u32 = 16;
pub const OP_MAPPING: u32 = 17;
pub const OP_TEXCO: u32 = 18;
pub const OP_GEOM: u32 = 19;
pub const OP_OBJINFO: u32 = 20;
pub const OP_LIGHTPATH: u32 = 21;
pub const OP_IMAGE: u32 = 22;
pub const OP_NOISE: u32 = 23;
pub const OP_VORONOI: u32 = 24;
pub const OP_GRADIENT: u32 = 25;
pub const OP_CHECKER: u32 = 26;
pub const OP_WAVE: u32 = 27;
pub const OP_MAGIC: u32 = 28;
pub const OP_WHITE: u32 = 29;
pub const OP_BRICK: u32 = 30;
pub const OP_FRESNEL: u32 = 31;
pub const OP_LAYERW: u32 = 32;
pub const OP_BUMP: u32 = 33;
pub const OP_NORMALMAP: u32 = 34;
pub const OP_ATTR: u32 = 35;
pub const OP_VROT: u32 = 36;
pub const OP_VXFORM: u32 = 37;
pub const OP_BLACKBODY: u32 = 38;
pub const OP_LUT: u32 = 39;
pub const OP_LFALLOFF: u32 = 40;
pub const OP_CAMDATA: u32 = 41;
pub const OP_SETN: u32 = 42;
pub const OP_DISP: u32 = 43;
pub const OP_VDISP: u32 = 44;
pub const OP_CURVES: u32 = 45;
pub const OP_TANGENT: u32 = 46;
pub const OP_WIRE: u32 = 47;
pub const OP_AO: u32 = 48;
pub const OP_BEVEL: u32 = 49;
pub const OP_SKY: u32 = 50;
pub const OP_GABOR: u32 = 51;
/// 形を動かした面で、バンプの評価の間だけ位置を動かす前の位置にする（mode 1 入る, 0 出る。段階 25）
pub const OP_UNDISP: u32 = 52;

/// GPU のレジスタ数
pub const MAX_REGS: usize = 32;
/// 1 命令の語数: 命令, 出力 1, 出力 2, 引数 13 個
pub const INST_WORDS: usize = 16;
const NARGS: usize = INST_WORDS - 3;

pub const OPD_CONST: u32 = 1 << 31;
/// 「なし」
pub const OPD_NONE: u32 = u32::MAX;
const CH_SHIFT: u32 = 28;
const IDX_MASK: u32 = (1 << 28) - 1;
/// 命令の語 0 の最上位ビット: バンプのためだけの命令（段階 70。拡散で跳ね返った後の点では飛ばす）
pub const INST_BUMP_ONLY: u32 = 1 << 31;

/// プログラムが使う機能（GPU 側で準備が要るもの）
pub const PROG_BUMP: u32 = 1;
/// ノードの中でレイを飛ばす（Ambient Occlusion・Bevel。Cycles の SD_HAS_RAYTRACE）
pub const PROG_RT: u32 = 2;
/// Sky Texture を使う
pub const PROG_SKY: u32 = 4;
/// Gabor Texture を使う
pub const PROG_GABOR: u32 = 8;

/// 1 つのマテリアルのプログラム
#[derive(Clone, Debug, Default)]
pub struct Prog {
    pub code: Vec<[u32; INST_WORDS]>,
    pub consts: Vec<[f32; 4]>,
    pub nregs: u32,
    pub flags: u32,
}

impl Prog {
    /// バンプのためだけの命令の数（段階 71。拡散の後の点で飛ばす分。--hits で実行した命令を数えるのに使う）
    pub fn bump_only_count(&self) -> u32 {
        self.code.iter().filter(|w| w[0] & INST_BUMP_ONLY != 0).count() as u32
    }
}

/// オペランドの 1 成分（ch = 0..3）を 4 成分に広げたもの
pub fn opd_ch(o: u32, ch: u32) -> u32 {
    (o & !(7 << CH_SHIFT)) | ((ch + 1) << CH_SHIFT)
}

/// 値の種類（ソケットの型）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ty {
    F,
    V,
    C,
}

#[derive(Clone, Copy, Debug)]
pub struct Val {
    pub o: u32,
    pub ty: Ty,
}

#[derive(Clone, Copy)]
enum Arg {
    /// オペランド
    O(u32),
    /// 命令がそのまま読む数（テクスチャ番号など）
    Raw(u32),
}

struct PInst {
    op: u32,
    dst: [u32; 2],
    args: Vec<Arg>,
}

#[derive(Default)]
pub struct Builder {
    insts: Vec<PInst>,
    consts: Vec<[f32; 4]>,
    kmap: HashMap<[u32; 4], u32>,
    nval: u32,
    pub flags: u32,
    /// 結果を読まれなくても残す命令の値（シェーディング法線を書き換える命令など）
    keep: Vec<u32>,
}

impl Builder {
    pub fn konst(&mut self, v: [f32; 4]) -> u32 {
        let key = v.map(f32::to_bits);
        if let Some(&i) = self.kmap.get(&key) {
            return OPD_CONST | i;
        }
        let i = self.consts.len() as u32;
        self.consts.push(v);
        self.kmap.insert(key, i);
        OPD_CONST | i
    }
    pub fn kf(&mut self, v: f32) -> u32 {
        self.konst([v; 4])
    }
    /// 表（カラーランプなど）を定数表に置き、先頭の番号を返す
    fn table(&mut self, vs: &[[f32; 4]]) -> u32 {
        let i = self.consts.len() as u32;
        self.consts.extend_from_slice(vs);
        i
    }
    /// 定数オペランドなら値
    pub fn const_value(&self, o: u32) -> Option<[f32; 4]> {
        if o == OPD_NONE || o & OPD_CONST == 0 {
            return None;
        }
        let v = self.consts[(o & IDX_MASK) as usize];
        let ch = (o >> CH_SHIFT) & 7;
        Some(if ch != 0 { [v[(ch - 1) as usize]; 4] } else { v })
    }
    fn emit(&mut self, op: u32, mode: u32, args: &[Arg], ndst: usize) -> [u32; 2] {
        assert!(args.len() <= NARGS);
        let mut dst = [OPD_NONE; 2];
        for d in dst.iter_mut().take(ndst) {
            *d = self.nval;
            self.nval += 1;
        }
        self.insts.push(PInst { op: op | (mode << 8), dst, args: args.to_vec() });
        dst
    }
    /// 命令を 1 つ出す（引数はすべてオペランド）
    pub fn emit_op(&mut self, op: u32, mode: u32, args: &[u32]) -> u32 {
        self.emit1(op, mode, args)
    }
    /// 結果を読まれなくても命令を残す
    pub fn keep(&mut self, o: u32) {
        self.keep.push(o);
    }
    fn emit1(&mut self, op: u32, mode: u32, args: &[u32]) -> u32 {
        let a: Vec<Arg> = args.iter().map(|&o| Arg::O(o)).collect();
        self.emit(op, mode, &a, 1)[0]
    }

    /// 命令列を仕上げる。outputs は最後まで残す値。
    /// 返り値はプログラムと、SSA のオペランドを実際のオペランドにする関数用の表
    pub fn finish(self, outputs: &[u32]) -> Option<(Prog, Vec<u32>)> {
        let is_val = |o: u32| o != OPD_NONE && o & OPD_CONST == 0;
        let idx = |o: u32| (o & IDX_MASK) as usize;
        // 使われない命令を除く
        let mut need = vec![false; self.nval as usize];
        let outputs: Vec<u32> = outputs.iter().chain(self.keep.iter()).copied().collect();
        let outputs = outputs.as_slice();
        for &o in outputs {
            if is_val(o) {
                need[idx(o)] = true;
            }
        }
        let mut keep = vec![false; self.insts.len()];
        for (i, ins) in self.insts.iter().enumerate().rev() {
            if ins.dst.iter().any(|&d| d != OPD_NONE && need[d as usize]) {
                keep[i] = true;
                for a in &ins.args {
                    if let Arg::O(o) = *a {
                        if is_val(o) {
                            need[idx(o)] = true;
                        }
                    }
                }
            }
        }
        let insts: Vec<&PInst> = self.insts.iter().zip(&keep).filter(|(_, k)| **k).map(|(i, _)| i).collect();
        // 段階 70: バンプのためだけの命令（高さの 3 点と、Bump の強さ・距離）に印を付ける。拡散で跳ね返った後の点では
        // バンプを省き、印の付いた命令を飛ばす。Bump の命令が読む引数を、入力の法線（7 番目）だけとして読まれる値をたどり直す
        let mut need2 = vec![false; self.nval as usize];
        for &o in outputs {
            if is_val(o) {
                need2[idx(o)] = true;
            }
        }
        let mut bump_only = vec![false; insts.len()];
        for (i, ins) in insts.iter().enumerate().rev() {
            if !ins.dst.iter().any(|&d| d != OPD_NONE && need2[d as usize]) {
                bump_only[i] = true;
                continue;
            }
            let is_bump = ins.op & 0xff == OP_BUMP;
            for (k, a) in ins.args.iter().enumerate() {
                if let Arg::O(o) = *a {
                    if is_val(o) && (!is_bump || k == 6) {
                        need2[idx(o)] = true;
                    }
                }
            }
        }
        // 最後に読まれる命令（None = 読まれない、usize::MAX = 最後まで残す）
        let mut last: Vec<Option<usize>> = vec![None; self.nval as usize];
        for (i, ins) in insts.iter().enumerate() {
            for a in &ins.args {
                if let Arg::O(o) = *a {
                    if is_val(o) {
                        last[idx(o)] = Some(i);
                    }
                }
            }
        }
        for &o in outputs {
            if is_val(o) {
                last[idx(o)] = Some(usize::MAX);
            }
        }
        // レジスタの割り当て（引数を読んでから結果を書くので、ここで読み終わる引数のレジスタは結果に使える）
        let mut phys = vec![u32::MAX; self.nval as usize];
        let mut free: Vec<u32> = (0..MAX_REGS as u32).rev().collect();
        let mut nregs = 0;
        let mut code = Vec::with_capacity(insts.len());
        for (i, ins) in insts.iter().enumerate() {
            let mut w = [OPD_NONE; INST_WORDS];
            debug_assert!(ins.op & INST_BUMP_ONLY == 0);
            w[0] = ins.op | if bump_only[i] { INST_BUMP_ONLY } else { 0 };
            for (k, a) in ins.args.iter().enumerate() {
                w[3 + k] = match *a {
                    Arg::O(o) => remap(o, &phys),
                    Arg::Raw(r) => r,
                };
            }
            for a in &ins.args {
                if let Arg::O(o) = *a {
                    if is_val(o) && last[idx(o)] == Some(i) {
                        let p = phys[idx(o)];
                        if !free.contains(&p) {
                            free.push(p);
                        }
                    }
                }
            }
            free.sort_unstable_by(|a, b| b.cmp(a));
            let mut unused = Vec::new();
            for (k, &d) in ins.dst.iter().enumerate() {
                if d == OPD_NONE {
                    continue;
                }
                let p = free.pop()?;
                nregs = nregs.max(p + 1);
                phys[d as usize] = p;
                w[1 + k] = p;
                if last[d as usize].is_none() {
                    unused.push(p);
                }
            }
            // 誰も読まない出力のレジスタはすぐ空ける
            free.extend(unused);
            free.sort_unstable_by(|a, b| b.cmp(a));
            code.push(w);
        }
        Some((Prog { code, consts: self.consts, nregs, flags: self.flags }, phys))
    }
}

/// SSA のオペランドを実際のレジスタのオペランドにする
pub fn remap(o: u32, phys: &[u32]) -> u32 {
    if o == OPD_NONE || o & OPD_CONST != 0 {
        o
    } else {
        (o & !IDX_MASK) | phys[(o & IDX_MASK) as usize]
    }
}

// ----------------------------------------------------------------------------
// ノード木をたどる
// ----------------------------------------------------------------------------

/// ノード木 1 つ（マテリアル本体か、ノードグループの中身）
pub struct Frame<'a> {
    pub g: Graph<'a>,
    /// グループの中なら (親のフレーム, グループノード)
    parent: Option<(usize, View<'a>)>,
}

/// 入力ソケットの値の出どころ
pub enum Src<'a> {
    /// ノードの出力 (フレーム, ノード, 出力ソケット)
    Out(usize, View<'a>, String),
    /// つながっていない入力ソケットの値（ノード, 入力ソケット）
    Default(View<'a>, String),
}

/// 1 つのマテリアルをコンパイルする間の状態
pub struct Cx<'a, 'l> {
    pub ld: &'l mut Loader<'a>,
    pub b: Builder,
    pub frames: Vec<Frame<'a>>,
    children: HashMap<(usize, usize), usize>,
    memo: HashMap<(usize, usize, String, u8), Val>,
    /// バンプ用: 0 = その点, 1/2 = 少しずらした点で評価する
    pub variant: u8,
    /// Attribute / Color Attribute ノードが読む属性の名前
    pub attrs: Vec<String>,
}

impl<'a, 'l> Cx<'a, 'l> {
    pub fn new(ld: &'l mut Loader<'a>, g: Graph<'a>) -> Self {
        Cx {
            ld,
            b: Builder::default(),
            frames: vec![Frame { g, parent: None }],
            children: HashMap::new(),
            memo: HashMap::new(),
            variant: 0,
            attrs: Vec::new(),
        }
    }

    /// 求めた値の覚えを捨てる（シェーディング法線を書き換えた後は、同じノードも計算し直す）
    pub fn reset_memo(&mut self) {
        self.memo.clear();
    }

    /// 属性を読む命令（[色・ベクトル + Fac, アルファ]）。missing_alpha0 は無いときのアルファを 0 にする
    fn attr_op(&mut self, fr: usize, n: &View<'a>, name: String, missing_alpha0: bool) -> [u32; 2] {
        let key0 = (fr, n.off, "__attr0".to_string(), self.variant);
        let key1 = (fr, n.off, "__attr1".to_string(), self.variant);
        if let (Some(a), Some(b)) = (self.memo.get(&key0), self.memo.get(&key1)) {
            return [a.o, b.o];
        }
        if !self.attrs.contains(&name) {
            self.attrs.push(name.clone());
        }
        let mode = self.variant as u32 | ((missing_alpha0 as u32) << 2);
        let d = self.b.emit(OP_ATTR, mode, &[Arg::Raw(attr_hash(&name))], 2);
        self.memo.insert(key0, Val { o: d[0], ty: Ty::C });
        self.memo.insert(key1, Val { o: d[1], ty: Ty::F });
        d
    }

    /// カーブ（RGB / Vector / Float Curves）の命令
    fn curves_op(&mut self, n: &View<'a>, fac: u32, inp: u32, kind: u32) -> u32 {
        let Some(st) = n.deref("storage") else { return inp };
        let map = super::curves::Mapping::read(&st);
        let ncurves = [4, 3, 1][kind as usize];
        let (lo, hi) = map.minmax(ncurves);
        let range = hi - lo;
        let size = super::curves::RAMP_TABLE_SIZE;
        let table: Vec<[f32; 4]> = (0..=size)
            .map(|i| {
                let t = lo + i as f32 / size as f32 * range;
                match kind {
                    0 => {
                        let ti = map.eval(3, t);
                        [map.eval(0, ti), map.eval(1, ti), map.eval(2, ti), 0.0]
                    }
                    1 => [map.eval(0, t), map.eval(1, t), map.eval(2, t), 0.0],
                    _ => [map.eval(0, t); 4],
                }
            })
            .collect();
        let k = self.b.table(&table);
        let mn = self.b.kf(lo);
        let rg = self.b.kf(range);
        let mode = map.extrapolate() as u32 | (((kind == 2) as u32) << 1);
        self.b.emit(OP_CURVES, mode, &[Arg::O(fac), Arg::O(inp), Arg::O(mn), Arg::O(rg), Arg::Raw(k)], 1)[0]
    }

    pub fn warn(&mut self, s: String) {
        self.ld.warn(s);
    }

    /// グループノードの中身のフレーム
    fn child(&mut self, fr: usize, n: &View<'a>) -> Option<usize> {
        if let Some(&c) = self.children.get(&(fr, n.off)) {
            return Some(c);
        }
        let nt = n.deref("id")?;
        if self.frames.len() > 64 {
            return None;
        }
        let c = self.frames.len();
        self.frames.push(Frame { g: Graph::new(&nt), parent: Some((fr, *n)) });
        self.children.insert((fr, n.off), c);
        Some(c)
    }

    /// 入力ソケットの値の出どころ（リルート・ノードグループの出入りをたどる）
    pub fn resolve(&mut self, fr: usize, node: &View<'a>, sock: &str) -> Src<'a> {
        self.resolve_d(fr, node, sock, 0)
    }

    fn resolve_d(&mut self, fr: usize, node: &View<'a>, sock: &str, depth: u32) -> Src<'a> {
        let dflt = || Src::Default(*node, sock.to_string());
        if depth > 64 {
            return dflt();
        }
        let g = &self.frames[fr].g;
        let Some(l) = g.links.iter().find(|l| l.2 == node.off && l.3 == sock) else { return dflt() };
        let (from_off, from_sock) = (l.0, l.1.clone());
        let Some(n) = g.node(from_off) else { return dflt() };
        match node_idname(&n).as_str() {
            "NodeReroute" => match n.listbase("inputs").first().and_then(|s| s.string("identifier")) {
                Some(id) => self.resolve_d(fr, &n, &id, depth + 1),
                None => dflt(),
            },
            "NodeGroupInput" => match self.frames[fr].parent {
                Some((pf, gn)) => self.resolve_d(pf, &gn, &from_sock, depth + 1),
                None => dflt(),
            },
            "ShaderNodeGroup" => {
                let Some(cf) = self.child(fr, &n) else { return dflt() };
                match self.frames[cf].g.output_node(&["NodeGroupOutput"]) {
                    Some(out) => self.resolve_d(cf, &out, &from_sock, depth + 1),
                    None => dflt(),
                }
            }
            _ => Src::Out(fr, n, from_sock),
        }
    }

    pub fn linked(&mut self, fr: usize, node: &View<'a>, sock: &str) -> bool {
        matches!(self.resolve(fr, node, sock), Src::Out(..))
    }

    /// 出どころの値
    pub fn value(&mut self, src: Src<'a>) -> Val {
        match src {
            Src::Default(n, s) => self.default_val(&n, &s),
            Src::Out(fr, n, s) => {
                let key = (fr, n.off, s.clone(), self.variant);
                if let Some(v) = self.memo.get(&key) {
                    return *v;
                }
                let v = self.node_out(fr, &n, &s);
                self.memo.insert(key, v);
                v
            }
        }
    }

    /// つながっていない入力ソケットの値（定数）
    fn default_val(&mut self, n: &View, sock: &str) -> Val {
        let ty = sock_ty(n, sock, false);
        let v = socket_default(n, sock, false).unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let v = match ty {
            Ty::F => [v[0]; 4],
            Ty::V => [v[0], v[1], v[2], 0.0],
            Ty::C => v,
        };
        Val { o: self.b.konst(v), ty }
    }

    /// 値を欲しい型にする（Cycles と同じ暗黙の変換）
    pub fn conv(&mut self, v: Val, want: Ty) -> u32 {
        match (v.ty, want) {
            (Ty::C, Ty::F) => self.unary_conv(v.o, 0),
            (Ty::V, Ty::F) => self.unary_conv(v.o, 1),
            _ => v.o,
        }
    }

    fn unary_conv(&mut self, o: u32, mode: u32) -> u32 {
        if let Some(c) = self.b.const_value(o) {
            let f = if mode == 0 { 0.2126729 * c[0] + 0.7151522 * c[1] + 0.072175 * c[2] } else { (c[0] + c[1] + c[2]) / 3.0 };
            return self.b.kf(f);
        }
        self.b.emit1(OP_CONV, mode, &[o])
    }

    /// 入力ソケットの値（型を合わせたオペランド）
    pub fn inp(&mut self, fr: usize, n: &View<'a>, sock: &str, ty: Ty) -> u32 {
        let s = self.resolve(fr, n, sock);
        let v = self.value(s);
        self.conv(v, ty)
    }

    /// テクスチャの Vector 入力。つながっていなければ既定の座標（Cycles と同じく Generated か UV）
    fn vector_in(&mut self, fr: usize, n: &View<'a>, sock: &str, default_texco: u32) -> u32 {
        if self.linked(fr, n, sock) {
            self.inp(fr, n, sock, Ty::V)
        } else {
            self.texco(default_texco)
        }
    }

    pub fn texco(&mut self, kind: u32) -> u32 {
        let v = self.variant as u32;
        self.b.emit(OP_TEXCO, kind | (v << 4), &[Arg::Raw(OPD_NONE)], 1)[0]
    }

    /// シェーディング法線（N）
    pub fn shading_normal(&mut self) -> u32 {
        self.b.emit1(OP_GEOM, 1, &[])
    }

    pub fn math(&mut self, op: u32, a: u32, b: u32) -> u32 {
        if let (Some(x), Some(y)) = (self.b.const_value(a), self.b.const_value(b)) {
            let r = match op {
                0 => x[0] + y[0],
                1 => x[0] - y[0],
                2 => x[0] * y[0],
                _ => 0.0,
            };
            return self.b.kf(r);
        }
        let z = self.b.kf(0.0);
        self.b.emit1(OP_MATH, op, &[a, b, z])
    }

    /// ベクトル（色）の掛け算
    pub fn vmul(&mut self, a: u32, b: u32) -> u32 {
        if let (Some(x), Some(y)) = (self.b.const_value(a), self.b.const_value(b)) {
            return self.b.konst([x[0] * y[0], x[1] * y[1], x[2] * y[2], x[3] * y[3]]);
        }
        let z = self.b.kf(0.0);
        self.b.emit1(OP_VMATH, 2, &[a, b, z, z])
    }

    /// ベクトル（色）の足し算
    pub fn vadd(&mut self, a: u32, b: u32) -> u32 {
        let z = self.b.kf(0.0);
        self.b.emit1(OP_VMATH, 0, &[a, b, z, z])
    }

    /// ベクトル演算（Cycles の Vector Math の番号: 0 足す, 1 引く, 2 掛ける, 19 最大, 27 べき）。定数どうしはここで計算する
    pub fn vmath(&mut self, mode: u32, a: u32, b: u32) -> u32 {
        if let (Some(x), Some(y)) = (self.b.const_value(a), self.b.const_value(b)) {
            let f = |p: f32, q: f32| match mode {
                0 => p + q,
                1 => p - q,
                2 => p * q,
                19 => p.max(q),
                27 => {
                    if p >= 0.0 {
                        p.powf(q)
                    } else {
                        0.0
                    }
                }
                _ => 0.0,
            };
            return self.b.konst([f(x[0], y[0]), f(x[1], y[1]), f(x[2], y[2]), 0.0]);
        }
        let z = self.b.kf(0.0);
        self.b.emit1(OP_VMATH, mode, &[a, b, z, z])
    }

    /// 0..1 に収める
    pub fn saturate(&mut self, a: u32) -> u32 {
        if let Some(x) = self.b.const_value(a) {
            return self.b.kf(x[0].clamp(0.0, 1.0));
        }
        let z = self.b.kf(0.0);
        self.b.emit1(OP_MATH, 1 << 8, &[a, z, z])
    }

    /// タンジェント空間のノーマルマップ（色 c, 強さ s）
    pub fn b_emit_normal_map(&mut self, s: u32, c: u32) -> u32 {
        self.b.emit1(OP_NORMALMAP, 0, &[s, c])
    }

    /// a + t (b - a)（t はスカラー）
    pub fn lerp(&mut self, t: u32, a: u32, b: u32) -> u32 {
        if a == b {
            return a;
        }
        self.b.emit1(OP_MIX_V, 0, &[t, a, b])
    }

    /// 画像テクスチャを UV で読む命令（ミックスシェーダーで速い経路のテクスチャを混ぜるとき）
    pub fn image_uv(&mut self, tex: i32, channel: u32) -> u32 {
        let uv = self.texco(2);
        let d = self.b.emit(OP_IMAGE, 0, &[Arg::O(uv), Arg::Raw(tex as u32)], 1)[0];
        if channel == 1 {
            opd_ch(d, 3)
        } else {
            d
        }
    }

    /// ノードの出力の値を求める命令を出す
    fn node_out(&mut self, fr: usize, n: &View<'a>, out: &str) -> Val {
        use Ty::*;
        let id = node_idname(n);
        let st = n.deref("storage");
        let c1 = n.i32_or("custom1", 0).max(0) as u32;
        let c2 = n.i32_or("custom2", 0).max(0) as u32;
        let sti = |name: &str, d: i32| st.map(|s| s.i32_or(name, d)).unwrap_or(d).max(0) as u32;
        let val = |o: u32, ty: Ty| Val { o, ty };
        match id.as_str() {
            "ShaderNodeValue" | "ShaderNodeRGB" => {
                let ty = sock_ty(n, out, true);
                let v = socket_default(n, out, true).unwrap_or([0.0, 0.0, 0.0, 1.0]);
                let v = if ty == F { [v[0]; 4] } else { v };
                val(self.b.konst(v), ty)
            }
            "ShaderNodeMath" => {
                let a = self.inp(fr, n, "Value", F);
                let b = self.inp(fr, n, "Value_001", F);
                let c = self.inp(fr, n, "Value_002", F);
                val(self.b.emit1(OP_MATH, c1 | ((c2 & 1) << 8), &[a, b, c]), F)
            }
            "ShaderNodeVectorMath" => {
                let a = self.inp(fr, n, "Vector", V);
                let b = self.inp(fr, n, "Vector_001", V);
                let c = self.inp(fr, n, "Vector_002", V);
                let s = self.inp(fr, n, "Scale", F);
                let is_float = matches!(c1, 7..=9);
                let d = self.b.emit1(OP_VMATH, c1, &[a, b, c, s]);
                match (out, is_float) {
                    ("Value", true) => val(d, F),
                    ("Vector", false) => val(d, V),
                    ("Value", false) => val(self.b.kf(0.0), F),
                    _ => val(self.b.konst([0.0; 4]), V),
                }
            }
            "ShaderNodeMix" => {
                let fm = sti("factor_mode", 0);
                let cf = sti("clamp_factor", 1).min(1);
                let cr = sti("clamp_result", 0).min(1);
                let bt = sti("blend_type", 0);
                match out {
                    "Result_Vector" => {
                        let fac = if fm == 1 { self.inp(fr, n, "Factor_Vector", V) } else { self.inp(fr, n, "Factor_Float", F) };
                        let a = self.inp(fr, n, "A_Vector", V);
                        let b = self.inp(fr, n, "B_Vector", V);
                        val(self.b.emit1(OP_MIX_V, cf | (fm.min(1) << 1), &[fac, a, b]), V)
                    }
                    "Result_Color" => {
                        let fac = self.inp(fr, n, "Factor_Float", F);
                        let a = self.inp(fr, n, "A_Color", C);
                        let b = self.inp(fr, n, "B_Color", C);
                        val(self.b.emit1(OP_MIX_C, bt | (cf << 8) | (cr << 9), &[fac, a, b]), C)
                    }
                    "Result_Float" => {
                        let fac = self.inp(fr, n, "Factor_Float", F);
                        let a = self.inp(fr, n, "A_Float", F);
                        let b = self.inp(fr, n, "B_Float", F);
                        val(self.b.emit1(OP_MIX_F, cf, &[fac, a, b]), F)
                    }
                    _ => self.unsupported(n, out, "回転の Mix"),
                }
            }
            "ShaderNodeMixRGB" => {
                // 古い MixRGB は係数を常に 0..1 にする（Cycles の svm_node_mix）
                let fac = self.inp(fr, n, "Fac", F);
                let a = self.inp(fr, n, "Color1", C);
                let b = self.inp(fr, n, "Color2", C);
                let clamp_res = (c2 >> 1) & 1;
                val(self.b.emit1(OP_MIX_C, c1 | (1 << 8) | (clamp_res << 9), &[fac, a, b]), C)
            }
            "ShaderNodeMapRange" => {
                let interp = sti("interpolation_type", 0);
                let clamp = sti("clamp", 1).min(1);
                if out == "Vector" {
                    let names = ["Vector", "From_Min_FLOAT3", "From_Max_FLOAT3", "To_Min_FLOAT3", "To_Max_FLOAT3", "Steps_FLOAT3"];
                    let a: Vec<u32> = names.iter().map(|s| self.inp(fr, n, s, V)).collect();
                    val(self.b.emit1(OP_MAPRANGE, interp | (clamp << 4) | (1 << 8), &a), V)
                } else {
                    let names = ["Value", "From Min", "From Max", "To Min", "To Max", "Steps"];
                    let a: Vec<u32> = names.iter().map(|s| self.inp(fr, n, s, F)).collect();
                    val(self.b.emit1(OP_MAPRANGE, interp | (clamp << 4), &a), F)
                }
            }
            "ShaderNodeClamp" => {
                let a = self.inp(fr, n, "Value", F);
                let lo = self.inp(fr, n, "Min", F);
                let hi = self.inp(fr, n, "Max", F);
                val(self.b.emit1(OP_CLAMP, c1, &[a, lo, hi]), F)
            }
            "ShaderNodeValToRGB" => {
                let (table, interp) = match st.filter(|s| s.type_name() == "ColorBand") {
                    Some(cb) => self.color_ramp(&cb),
                    None => (vec![[0.0, 0.0, 0.0, 1.0], [1.0; 4]], 1),
                };
                let k = self.b.table(&table);
                let fac = self.inp(fr, n, "Fac", F);
                let d = self.b.emit(OP_RAMP, interp | ((table.len() as u32) << 4), &[Arg::O(fac), Arg::Raw(k)], 1)[0];
                if out == "Alpha" {
                    val(opd_ch(d, 3), F)
                } else {
                    val(d, C)
                }
            }
            "ShaderNodeSeparateXYZ" => {
                let v = self.inp(fr, n, "Vector", V);
                let ch = match out {
                    "Y" => 1,
                    "Z" => 2,
                    _ => 0,
                };
                val(opd_ch(v, ch), F)
            }
            "ShaderNodeCombineXYZ" => {
                let x = self.inp(fr, n, "X", F);
                let y = self.inp(fr, n, "Y", F);
                let z = self.inp(fr, n, "Z", F);
                val(self.b.emit1(OP_COMBXYZ, 0, &[x, y, z]), V)
            }
            "ShaderNodeSeparateColor" | "ShaderNodeSeparateRGB" | "ShaderNodeSeparateHSV" => {
                let mode = match id.as_str() {
                    "ShaderNodeSeparateRGB" => 0,
                    "ShaderNodeSeparateHSV" => 1,
                    _ => sti("mode", 0).min(2),
                };
                let sock = if id == "ShaderNodeSeparateColor" { "Color" } else { "Image" };
                let c = self.inp(fr, n, sock, C);
                let d = if mode == 0 { c } else { self.b.emit1(OP_SEPCOL, mode, &[c]) };
                let ch = match out {
                    "Green" | "G" | "S" => 1,
                    "Blue" | "B" | "V" => 2,
                    _ => 0,
                };
                val(opd_ch(d, ch), F)
            }
            "ShaderNodeCombineColor" | "ShaderNodeCombineRGB" | "ShaderNodeCombineHSV" => {
                let (mode, names) = match id.as_str() {
                    "ShaderNodeCombineRGB" => (0, ["R", "G", "B"]),
                    "ShaderNodeCombineHSV" => (1, ["H", "S", "V"]),
                    _ => (sti("mode", 0).min(2), ["Red", "Green", "Blue"]),
                };
                let a: Vec<u32> = names.iter().map(|s| self.inp(fr, n, s, F)).collect();
                val(self.b.emit1(OP_COMBCOL, mode, &a), C)
            }
            "ShaderNodeRGBToBW" => {
                let c = self.inp(fr, n, "Color", C);
                val(self.unary_conv(c, 0), F)
            }
            "ShaderNodeInvert" => {
                let fac = self.inp(fr, n, "Fac", F);
                let c = self.inp(fr, n, "Color", C);
                val(self.b.emit1(OP_INVERT, 0, &[fac, c]), C)
            }
            "ShaderNodeHueSaturation" => {
                let names = ["Hue", "Saturation", "Value", "Fac"];
                let mut a: Vec<u32> = names.iter().map(|s| self.inp(fr, n, s, F)).collect();
                a.push(self.inp(fr, n, "Color", C));
                val(self.b.emit1(OP_HSV, 0, &a), C)
            }
            "ShaderNodeBrightContrast" => {
                let c = self.inp(fr, n, "Color", C);
                let b = self.inp(fr, n, "Bright", F);
                let k = self.inp(fr, n, "Contrast", F);
                val(self.b.emit1(OP_BRICON, 0, &[c, b, k]), C)
            }
            "ShaderNodeGamma" => {
                let c = self.inp(fr, n, "Color", C);
                let g = self.inp(fr, n, "Gamma", F);
                val(self.b.emit1(OP_GAMMA, 0, &[c, g]), C)
            }
            "ShaderNodeMapping" => {
                let v = self.inp(fr, n, "Vector", V);
                let l = self.inp(fr, n, "Location", V);
                let r = self.inp(fr, n, "Rotation", V);
                let s = self.inp(fr, n, "Scale", V);
                val(self.b.emit1(OP_MAPPING, c1.min(3), &[v, l, r, s]), V)
            }
            "ShaderNodeTexCoord" => {
                let kind = match out {
                    "Generated" => 0,
                    "Normal" => 1,
                    "UV" => 2,
                    "Object" => 3,
                    "Camera" => 4,
                    "Window" => 5,
                    _ => 6,
                };
                // 別のオブジェクトを基準にした Object 座標
                if kind == 3 {
                    if let Some(ob) = n.deref("id").filter(|o| o.type_name() == "Object") {
                        let m = invert_affine(&object_world(&ob, 0));
                        let rows: Vec<[f32; 4]> = (0..3).map(|r| [m[0][r], m[1][r], m[2][r], m[3][r]]).collect();
                        let k = self.b.table(&rows);
                        let v = self.variant as u32;
                        return val(self.b.emit(OP_TEXCO, kind | (v << 4), &[Arg::Raw(k)], 1)[0], V);
                    }
                }
                if kind == 5 {
                    self.warn("Texture Coordinate の Window は未対応です（Camera で代用します）".into());
                }
                val(self.texco(kind), V)
            }
            "ShaderNodeUVMap" => val(self.texco(2), V),
            "ShaderNodeNewGeometry" => {
                let names = ["Position", "Normal", "Tangent", "True Normal", "Incoming", "Parametric", "Backfacing", "Pointiness", "Random Per Island"];
                let kind = names.iter().position(|s| *s == out).unwrap_or(0) as u32;
                match kind {
                    7 => {
                        self.warn("Geometry の Pointiness は未対応です（0.5 にします）".into());
                        val(self.b.kf(0.5), F)
                    }
                    8 => {
                        self.warn("Geometry の Random Per Island は未対応です（0 にします）".into());
                        val(self.b.kf(0.0), F)
                    }
                    _ => {
                        let v = self.variant as u32;
                        let d = self.b.emit(OP_GEOM, kind | (v << 4), &[], 1)[0];
                        val(d, if kind == 6 { F } else { V })
                    }
                }
            }
            "ShaderNodeObjectInfo" => match out {
                "Location" => val(self.b.emit1(OP_OBJINFO, 0, &[]), V),
                "Random" => val(self.b.emit1(OP_OBJINFO, 5, &[]), F),
                "Color" => val(self.b.emit1(OP_OBJINFO, 1, &[]), C),
                "Alpha" => val(self.b.emit1(OP_OBJINFO, 2, &[]), F),
                _ => val(self.b.kf(0.0), F),
            },
            "ShaderNodeLightPath" => {
                let names = [
                    "Is Camera Ray",
                    "Is Shadow Ray",
                    "Is Diffuse Ray",
                    "Is Glossy Ray",
                    "Is Singular Ray",
                    "Is Reflection Ray",
                    "Is Transmission Ray",
                    "Is Volume Scatter Ray",
                    "Ray Length",
                    "Ray Depth",
                    "Diffuse Depth",
                    "Glossy Depth",
                    "Transparent Depth",
                    "Transmission Depth",
                    "Portal Depth",
                ];
                let kind = names.iter().position(|s| *s == out).unwrap_or(0) as u32;
                val(self.b.emit1(OP_LIGHTPATH, kind, &[]), F)
            }
            "ShaderNodeFresnel" => {
                let ior = self.inp(fr, n, "IOR", F);
                let has_n = self.linked(fr, n, "Normal");
                let nn = if has_n { self.inp(fr, n, "Normal", V) } else { OPD_NONE };
                let na = if has_n { Arg::O(nn) } else { Arg::Raw(OPD_NONE) };
                val(self.b.emit(OP_FRESNEL, has_n as u32, &[Arg::O(ior), na], 1)[0], F)
            }
            "ShaderNodeLayerWeight" => {
                let blend = self.inp(fr, n, "Blend", F);
                let has_n = self.linked(fr, n, "Normal");
                let nn = if has_n { self.inp(fr, n, "Normal", V) } else { OPD_NONE };
                let key = (fr, n.off, "__lw".to_string(), self.variant);
                let d = match self.memo.get(&key) {
                    Some(v) => v.o,
                    None => {
                        let d = self.b.emit(OP_LAYERW, has_n as u32, &[Arg::O(blend), if has_n { Arg::O(nn) } else { Arg::Raw(OPD_NONE) }], 1)[0];
                        self.memo.insert(key, Val { o: d, ty: V });
                        d
                    }
                };
                val(opd_ch(d, if out == "Facing" { 1 } else { 0 }), F)
            }
            "ShaderNodeTexImage" => {
                let proj = st.map(|s| s.i32_or("projection", 0)).unwrap_or(0);
                if proj != 0 {
                    self.warn(format!("画像テクスチャ「{}」: Flat 以外の投影は未対応です", n.string("name").unwrap_or_default()));
                }
                let v = self.vector_in(fr, n, "Vector", 2);
                match image_node_texture(self.ld, n) {
                    Some(t) => {
                        let d = self.b.emit(OP_IMAGE, 0, &[Arg::O(v), Arg::Raw(t as u32)], 1)[0];
                        if out == "Alpha" {
                            val(opd_ch(d, 3), F)
                        } else {
                            val(d, C)
                        }
                    }
                    // 読めない画像は Cycles と同じくピンク
                    None => {
                        if out == "Alpha" {
                            val(self.b.kf(1.0), F)
                        } else {
                            val(self.b.konst([1.0, 0.0, 1.0, 1.0]), C)
                        }
                    }
                }
            }
            "ShaderNodeTexNoise" => {
                let dims = sti("dimensions", 3).clamp(1, 4);
                let ty = sti("type", 1).min(4);
                let norm = sti("normalize", 1).min(1);
                let v = self.vector_in(fr, n, "Vector", 0);
                let names = ["W", "Scale", "Detail", "Roughness", "Lacunarity", "Offset", "Gain", "Distortion"];
                let mut a = vec![v];
                for s in names {
                    a.push(self.inp(fr, n, s, F));
                }
                // Fac だけ使うなら色（あと 2 回のノイズ）は求めない
                let value_only = (out == "Fac") as u32;
                let d = self.b.emit1(OP_NOISE, dims | (ty << 4) | (norm << 8) | (value_only << 9), &a);
                if out == "Fac" {
                    val(opd_ch(d, 3), F)
                } else {
                    val(d, C)
                }
            }
            "ShaderNodeTexVoronoi" => {
                let mut dims = sti("dimensions", 3).clamp(1, 4);
                if dims == 1 || dims == 4 {
                    self.warn(format!("Voronoi の {}D は未対応です（3D で描きます）", dims));
                    dims = 3;
                }
                let feature = sti("feature", 0).min(4);
                let metric = sti("distance", 0).min(3);
                let norm = sti("normalize", 0).min(1);
                let v = self.vector_in(fr, n, "Vector", 0);
                let names = ["W", "Scale", "Detail", "Roughness", "Lacunarity", "Smoothness", "Exponent", "Randomness"];
                let mut a = vec![Arg::O(v)];
                for s in names {
                    a.push(Arg::O(self.inp(fr, n, s, F)));
                }
                // 出力が 2 つの命令なので、どの出力から来ても同じ命令を使う
                let k0 = (fr, n.off, "__vor0".to_string(), self.variant);
                let k1 = (fr, n.off, "__vor1".to_string(), self.variant);
                let (d0, d1) = match (self.memo.get(&k0), self.memo.get(&k1)) {
                    (Some(x), Some(y)) => (x.o, y.o),
                    _ => {
                        let d = self.b.emit(OP_VORONOI, dims | (feature << 4) | (metric << 8) | (norm << 12), &a, 2);
                        self.memo.insert(k0, Val { o: d[0], ty: C });
                        self.memo.insert(k1, Val { o: d[1], ty: V });
                        (d[0], d[1])
                    }
                };
                match out {
                    "Distance" | "Radius" => val(opd_ch(d0, 3), F),
                    "Color" => val(d0, C),
                    "Position" => val(d1, V),
                    _ => val(opd_ch(d1, 3), F),
                }
            }
            "ShaderNodeTexGradient" => {
                let v = self.vector_in(fr, n, "Vector", 0);
                let d = self.b.emit1(OP_GRADIENT, sti("gradient_type", 0).min(6), &[v]);
                val(d, if out == "Fac" { F } else { C })
            }
            "ShaderNodeTexChecker" => {
                let v = self.vector_in(fr, n, "Vector", 0);
                let a = self.inp(fr, n, "Color1", C);
                let b = self.inp(fr, n, "Color2", C);
                let s = self.inp(fr, n, "Scale", F);
                let d = self.b.emit1(OP_CHECKER, 0, &[v, a, b, s]);
                if out == "Fac" {
                    val(opd_ch(d, 3), F)
                } else {
                    val(d, C)
                }
            }
            "ShaderNodeTexWave" => {
                let mode = sti("wave_type", 0).min(1) | (sti("bands_direction", 0).min(3) << 4) | (sti("rings_direction", 0).min(3) << 8) | (sti("wave_profile", 0).min(2) << 12);
                let v = self.vector_in(fr, n, "Vector", 0);
                let names = ["Scale", "Distortion", "Detail", "Detail Scale", "Detail Roughness", "Phase Offset"];
                let mut a = vec![v];
                for s in names {
                    a.push(self.inp(fr, n, s, F));
                }
                let d = self.b.emit1(OP_WAVE, mode, &a);
                val(d, if out == "Fac" { F } else { C })
            }
            "ShaderNodeTexMagic" => {
                let v = self.vector_in(fr, n, "Vector", 0);
                let s = self.inp(fr, n, "Scale", F);
                let dist = self.inp(fr, n, "Distortion", F);
                let d = self.b.emit1(OP_MAGIC, sti("depth", 2).min(10), &[v, s, dist]);
                if out == "Fac" {
                    val(opd_ch(d, 3), F)
                } else {
                    val(d, C)
                }
            }
            "ShaderNodeTexSky" => {
                let Some(st) = st else { return val(self.b.konst([0.0, 0.0, 0.0, 1.0]), C) };
                let inp = crate::scene::sky_input(&st);
                // Single / Multiple Scattering には Vector の入力が無い（Cycles は Generated を使う）
                let v = if inp.kind >= crate::sky::SKY_SINGLE_SCATTERING {
                    self.texco(0)
                } else {
                    self.vector_in(fr, n, "Vector", 0)
                };
                let sky = crate::sky::Sky::new(&inp);
                let lut = match sky.lut_texture() {
                    Some(t) => {
                        self.ld.textures.push(t);
                        (self.ld.textures.len() - 1) as u32
                    }
                    None => u32::MAX,
                };
                let rows: Vec<[f32; 4]> = sky.p.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
                let k = self.b.table(&rows);
                self.b.flags |= PROG_SKY;
                let d = self.b.emit(OP_SKY, sky.kind, &[Arg::O(v), Arg::Raw(k), Arg::Raw(lut)], 1)[0];
                val(d, C)
            }
            "ShaderNodeTexGabor" => {
                let ty = sti("type", 0).min(1);
                let v = self.vector_in(fr, n, "Vector", 0);
                let mut a = vec![v];
                for (s, t) in [("Scale", F), ("Frequency", F), ("Anisotropy", F), ("Orientation 2D", F), ("Orientation 3D", V)] {
                    a.push(self.inp(fr, n, s, t));
                }
                self.b.flags |= PROG_GABOR;
                let d = self.b.emit1(OP_GABOR, ty, &a);
                match out {
                    "Phase" => val(opd_ch(d, 1), F),
                    "Intensity" => val(opd_ch(d, 2), F),
                    _ => val(opd_ch(d, 0), F),
                }
            }
            "ShaderNodeTexWhiteNoise" => {
                let v = self.vector_in(fr, n, "Vector", 0);
                let w = self.inp(fr, n, "W", F);
                let d = self.b.emit1(OP_WHITE, c1.clamp(1, 4), &[v, w]);
                if out == "Value" {
                    val(opd_ch(d, 3), F)
                } else {
                    val(d, C)
                }
            }
            "ShaderNodeTexBrick" => {
                let v = self.vector_in(fr, n, "Vector", 0);
                let mut a = vec![Arg::O(v)];
                for s in ["Color1", "Color2", "Mortar"] {
                    a.push(Arg::O(self.inp(fr, n, s, C)));
                }
                for s in ["Scale", "Mortar Size", "Mortar Smooth", "Bias", "Brick Width", "Row Height"] {
                    a.push(Arg::O(self.inp(fr, n, s, F)));
                }
                let off = st.map(|s| s.f32_or("offset", 0.5)).unwrap_or(0.5);
                let sq = st.map(|s| s.f32_or("squash", 1.0)).unwrap_or(1.0);
                a.push(Arg::Raw(off.to_bits()));
                a.push(Arg::Raw(sq.to_bits()));
                let mode = sti("offset_freq", 2).min(255) | (sti("squash_freq", 2).min(255) << 8);
                let d = self.b.emit(OP_BRICK, mode, &a, 1)[0];
                if out == "Fac" {
                    val(opd_ch(d, 3), F)
                } else {
                    val(d, C)
                }
            }
            "ShaderNodeBump" => {
                let has_n = self.linked(fr, n, "Normal");
                let nin = if has_n { self.inp(fr, n, "Normal", V) } else { self.shading_normal() };
                if !self.linked(fr, n, "Height") {
                    return val(nin, V);
                }
                if self.variant != 0 {
                    self.warn("バンプの高さの中のバンプは無視します".into());
                    return val(nin, V);
                }
                let strength = self.inp(fr, n, "Strength", F);
                let distance = self.inp(fr, n, "Distance", F);
                let fw = if n.listbase("inputs").iter().any(|s| s.string("identifier").as_deref() == Some("Filter Width")) {
                    self.inp(fr, n, "Filter Width", F)
                } else {
                    self.b.kf(0.1)
                };
                let mut h = [0u32; 3];
                for (v, hv) in h.iter_mut().enumerate() {
                    self.variant = v as u8;
                    *hv = self.inp(fr, n, "Height", F);
                }
                self.variant = 0;
                self.b.flags |= PROG_BUMP;
                val(self.b.emit1(OP_BUMP, c1 & 1, &[strength, distance, fw, h[0], h[1], h[2], nin]), V)
            }
            "ShaderNodeNormalMap" => {
                let space = sti("space", 0);
                if space != 0 {
                    self.warn("ノーマルマップはタンジェント空間のみ対応です".into());
                }
                let dx = st.map(|s| s.i32_or("convention", 0)).unwrap_or(0) == 1;
                let s = self.inp(fr, n, "Strength", F);
                let c = self.inp(fr, n, "Color", C);
                val(self.b.emit1(OP_NORMALMAP, dx as u32, &[s, c]), V)
            }
            "ShaderNodeAttribute" => {
                let name = st.and_then(|s| s.string("name")).unwrap_or_default();
                let ty = sti("type", 0);
                if ty != 0 {
                    // オブジェクト・インスタンサーの属性は Object の色だけ
                    if (ty == 1 || ty == 2) && name == "color" {
                        let c = self.b.emit1(OP_OBJINFO, 1, &[]);
                        return match out {
                            "Fac" => {
                                let t = self.b.kf(1.0 / 3.0);
                                let z = self.b.kf(0.0);
                                let s3 = self.b.emit1(OP_VMATH, 7, &[c, t, z, z]);
                                val(s3, F)
                            }
                            "Alpha" => val(self.b.emit1(OP_OBJINFO, 2, &[]), F),
                            "Vector" => val(c, V),
                            _ => val(c, C),
                        };
                    }
                    self.warn(format!("Attribute ノードの属性「{}」（オブジェクト・ビューレイヤーの種類）は未対応です（0 にします）", name));
                    return match out {
                        "Alpha" => val(self.b.kf(1.0), F),
                        "Fac" => val(self.b.kf(0.0), F),
                        _ => val(self.b.konst([0.0, 0.0, 0.0, 1.0]), sock_ty(n, out, true)),
                    };
                }
                let d = self.attr_op(fr, n, name, false);
                match out {
                    "Fac" => val(opd_ch(d[0], 3), F),
                    "Alpha" => val(d[1], F),
                    "Vector" => val(d[0], V),
                    _ => val(d[0], C),
                }
            }
            "ShaderNodeVertexColor" => {
                let name = st.and_then(|s| s.string("layer_name")).unwrap_or_default();
                let name = if name.is_empty() { DEFAULT_COLOR_ATTR.to_string() } else { name };
                let d = self.attr_op(fr, n, name, true);
                if out == "Alpha" {
                    val(d[1], F)
                } else {
                    val(d[0], C)
                }
            }
            "ShaderNodeVectorRotate" => {
                let v = self.inp(fr, n, "Vector", V);
                let c = self.inp(fr, n, "Center", V);
                let a = self.inp(fr, n, "Axis", V);
                let ang = self.inp(fr, n, "Angle", F);
                let r = self.inp(fr, n, "Rotation", V);
                val(self.b.emit1(OP_VROT, c1.min(4) | ((c2 & 1) << 3), &[v, c, a, ang, r]), V)
            }
            "ShaderNodeVectorTransform" => {
                let v = self.inp(fr, n, "Vector", V);
                let (ty, from, to) = (sti("type", 0).min(2), sti("convert_from", 0).min(2), sti("convert_to", 1).min(2));
                val(self.b.emit1(OP_VXFORM, ty | (from << 2) | (to << 4), &[v]), V)
            }
            "ShaderNodeBlackbody" => {
                let t = self.inp(fr, n, "Temperature", F);
                if let Some(k) = self.b.const_value(t) {
                    let c = super::blackbody_rec709(k[0]).map(|x| x.max(0.0));
                    return val(self.b.konst([c[0], c[1], c[2], 1.0]), C);
                }
                val(self.b.emit1(OP_BLACKBODY, 0, &[t]), C)
            }
            "ShaderNodeWavelength" => {
                let l = self.inp(fr, n, "Wavelength", F);
                let rows: Vec<[f32; 4]> = CIE_COLOR_MATCH
                    .iter()
                    .map(|x| {
                        let r: [f32; 3] = std::array::from_fn(|k| (XYZ_TO_REC709[k][0] * x[0] + XYZ_TO_REC709[k][1] * x[1] + XYZ_TO_REC709[k][2] * x[2]) / 2.52);
                        [r[0], r[1], r[2], 1.0]
                    })
                    .collect();
                let k = self.b.table(&rows);
                let nres = (rows.len() - 1) as u32;
                val(self.b.emit(OP_LUT, nres, &[Arg::O(l), Arg::Raw(k), Arg::Raw(380f32.to_bits()), Arg::Raw(0.2f32.to_bits())], 1)[0], C)
            }
            "ShaderNodeLightFalloff" => {
                let st_ = self.inp(fr, n, "Strength", F);
                let sm = self.inp(fr, n, "Smooth", F);
                let mode = match out {
                    "Linear" => 1,
                    "Constant" => 2,
                    _ => 0,
                };
                val(self.b.emit1(OP_LFALLOFF, mode, &[st_, sm]), F)
            }
            "ShaderNodeCameraData" => match out {
                "View Z Depth" => val(self.b.emit1(OP_CAMDATA, 1, &[]), F),
                "View Distance" => val(self.b.emit1(OP_CAMDATA, 2, &[]), F),
                _ => val(self.b.emit1(OP_CAMDATA, 0, &[]), V),
            },
            "ShaderNodeNormal" => {
                let d = socket_default(n, "Normal", true).unwrap_or([0.0, 0.0, 1.0, 0.0]);
                let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                let dir = if l > 0.0 { [d[0] / l, d[1] / l, d[2] / l, 0.0] } else { [0.0; 4] };
                let k = self.b.konst(dir);
                if out == "Dot" {
                    let nin = self.inp(fr, n, "Normal", V);
                    let z = self.b.kf(0.0);
                    let nn = self.b.emit1(OP_VMATH, 11, &[nin, z, z, z]);
                    val(self.b.emit1(OP_VMATH, 7, &[k, nn, z, z]), F)
                } else {
                    val(k, V)
                }
            }
            "ShaderNodeTangent" => {
                let dir = sti("direction_type", 0);
                let axis = sti("axis", 2).min(2);
                if dir == 1 {
                    let uv = st.and_then(|s| s.string("uv_map")).unwrap_or_default();
                    if !uv.is_empty() {
                        self.warn(format!("Tangent ノードの UV マップ「{}」は既定の UV マップで代用します", uv));
                    }
                }
                val(self.b.emit1(OP_TANGENT, if dir == 1 { 3 } else { axis }, &[]), V)
            }
            "ShaderNodeWireframe" => {
                let size = self.inp(fr, n, "Size", F);
                let v = self.variant as u32;
                val(self.b.emit1(OP_WIRE, (c1 & 1) | (v << 4), &[size]), F)
            }
            "ShaderNodeAmbientOcclusion" => {
                // 1 つの命令で [AO, 色] を出す（AO と Color の両方を使っても 1 回だけレイを飛ばす）
                let key0 = (fr, n.off, "__ao0".to_string(), self.variant);
                let key1 = (fr, n.off, "__ao1".to_string(), self.variant);
                let d = match (self.memo.get(&key0), self.memo.get(&key1)) {
                    (Some(a), Some(b)) => [a.o, b.o],
                    _ => {
                        let color = self.inp(fr, n, "Color", C);
                        let dist_linked = self.linked(fr, n, "Distance");
                        let dist = self.inp(fr, n, "Distance", F);
                        let has_n = self.linked(fr, n, "Normal");
                        let nn = if has_n { self.inp(fr, n, "Normal", V) } else { self.b.kf(0.0) };
                        // Cycles と同じく、Distance がつながっていなくて 0 ならワールドの AO の距離を使う
                        let global = !dist_linked && self.b.const_value(dist).is_some_and(|v| v[0] == 0.0);
                        // custom1 = サンプル数, custom2 bit0 Inside, bit1 Only Local
                        let mode = c1.clamp(1, 255)
                            | ((c2 & 3) << 8)
                            | ((global as u32) << 10)
                            | ((has_n as u32) << 11)
                            | ((self.variant as u32) << 12);
                        self.b.flags |= PROG_RT;
                        let d = self.b.emit(OP_AO, mode, &[Arg::O(color), Arg::O(dist), Arg::O(nn)], 2);
                        self.memo.insert(key0, Val { o: d[0], ty: F });
                        self.memo.insert(key1, Val { o: d[1], ty: C });
                        d
                    }
                };
                if out == "AO" {
                    val(d[0], F)
                } else {
                    val(d[1], C)
                }
            }
            "ShaderNodeBevel" => {
                let radius = self.inp(fr, n, "Radius", F);
                let has_n = self.linked(fr, n, "Normal");
                let nn = if has_n { self.inp(fr, n, "Normal", V) } else { self.b.kf(0.0) };
                // custom1 = サンプル数
                let mode = c1.clamp(1, 255) | ((has_n as u32) << 8) | ((self.variant as u32) << 12);
                self.b.flags |= PROG_RT;
                val(self.b.emit1(OP_BEVEL, mode, &[radius, nn]), V)
            }
            "ShaderNodeDisplacement" => {
                let h = self.inp(fr, n, "Height", F);
                let mid = self.inp(fr, n, "Midlevel", F);
                let sc = self.inp(fr, n, "Scale", F);
                let has_n = self.linked(fr, n, "Normal");
                let nn = if has_n { self.inp(fr, n, "Normal", V) } else { self.b.kf(0.0) };
                let mode = (c1 == 1) as u32 | ((has_n as u32) << 1);
                val(self.b.emit1(OP_DISP, mode, &[h, mid, sc, nn]), V)
            }
            "ShaderNodeVectorDisplacement" => {
                let v = self.inp(fr, n, "Vector", C);
                let mid = self.inp(fr, n, "Midlevel", F);
                let sc = self.inp(fr, n, "Scale", F);
                val(self.b.emit1(OP_VDISP, c1.min(2), &[v, mid, sc]), V)
            }
            "ShaderNodeRGBCurve" => {
                let fac = self.inp(fr, n, "Fac", F);
                let c = self.inp(fr, n, "Color", C);
                val(self.curves_op(n, fac, c, 0), C)
            }
            "ShaderNodeVectorCurve" => {
                let fac = self.inp(fr, n, "Fac", F);
                let v = self.inp(fr, n, "Vector", V);
                val(self.curves_op(n, fac, v, 1), V)
            }
            "ShaderNodeFloatCurve" => {
                let fac = self.inp(fr, n, "Factor", F);
                let v = self.inp(fr, n, "Value", F);
                val(self.curves_op(n, fac, v, 2), F)
            }
            other => self.unsupported(n, out, other),
        }
    }

    /// 未対応のノード: 出力ソケットの既定値（無ければ 0）
    fn unsupported(&mut self, n: &View, out: &str, what: &str) -> Val {
        self.warn(format!("ノード「{}」は未対応のため、出力を既定値にします", what));
        let ty = sock_ty(n, out, true);
        let v = socket_default(n, out, true).unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let v = if ty == Ty::F { [v[0]; 4] } else { v };
        Val { o: self.b.konst(v), ty }
    }

    /// カラーランプを Cycles と同じく 256 段の表にする（BKE_colorband_evaluate）
    fn color_ramp(&mut self, cb: &View) -> (Vec<[f32; 4]>, u32) {
        let tot = cb.i32_or("tot", 0).clamp(0, 32) as usize;
        let ipo = cb.i32_or("ipotype", 0);
        if cb.i32_or("color_mode", 0) != 0 {
            self.warn("カラーランプの HSV/HSL 補間は RGB で近似します".into());
        }
        // 0 線形, 1 イーズ, 2 B スプライン, 3 カーディナル, 4 一定
        if ipo == 2 || ipo == 3 {
            self.warn("カラーランプの B スプライン/カーディナル補間は線形で近似します".into());
        }
        let mut stops: Vec<([f32; 4], f32)> = (0..tot)
            .filter_map(|i| cb.sub_at("data", i))
            .map(|d| ([d.f32_or("r", 0.0), d.f32_or("g", 0.0), d.f32_or("b", 0.0), d.f32_or("a", 1.0)], d.f32_or("pos", 0.0)))
            .collect();
        stops.sort_by(|a, b| a.1.total_cmp(&b.1));
        if stops.is_empty() {
            stops.push(([0.0, 0.0, 0.0, 1.0], 0.0));
        }
        const N: usize = 256;
        let table = (0..N)
            .map(|i| {
                let x = i as f32 / (N - 1) as f32;
                if stops.len() == 1 || x <= stops[0].1 {
                    return stops[0].0;
                }
                let a = stops.iter().position(|s| s.1 > x).unwrap_or(stops.len());
                if a == stops.len() {
                    return stops[a - 1].0;
                }
                let (lo, hi) = (&stops[a - 1], &stops[a]);
                if ipo == 4 {
                    return lo.0;
                }
                let mut f = if hi.1 != lo.1 { (x - lo.1) / (hi.1 - lo.1) } else { 0.0 };
                if ipo == 1 {
                    f = f * f * (3.0 - 2.0 * f);
                }
                std::array::from_fn(|k| lo.0[k] + (hi.0[k] - lo.0[k]) * f)
            })
            .collect();
        (table, (ipo != 4) as u32)
    }
}

/// ソケットの型（bNodeSocket.type: 0 float, 1 vector, 2 rgba, 4 boolean, 6 int）
pub fn sock_ty(n: &View, sock: &str, outputs: bool) -> Ty {
    let list = n.listbase(if outputs { "outputs" } else { "inputs" });
    match list.into_iter().find(|s| s.string("identifier").as_deref() == Some(sock)).map(|s| s.i32_or("type", 0)) {
        Some(1) => Ty::V,
        Some(2) => Ty::C,
        _ => Ty::F,
    }
}

/// アフィン行列（列ごと）の逆
pub fn invert_affine(m: &M4) -> M4 {
    let c = |r: usize, k: usize| m[k][r];
    let det = determinant3(m);
    let inv_det = if det.abs() > 1e-20 { 1.0 / det } else { 0.0 };
    // 3x3 の逆（余因子 / 行列式）
    let mut r3 = [[0f32; 3]; 3];
    for (i, row) in r3.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            let (a0, a1) = ((j + 1) % 3, (j + 2) % 3);
            let (b0, b1) = ((i + 1) % 3, (i + 2) % 3);
            *v = (c(a0, b0) * c(a1, b1) - c(a0, b1) * c(a1, b0)) * inv_det;
        }
    }
    let t = [c(0, 3), c(1, 3), c(2, 3)];
    let mut out = identity();
    for r in 0..3 {
        for k in 0..3 {
            out[k][r] = r3[r][k];
        }
        out[3][r] = -(r3[r][0] * t[0] + r3[r][1] * t[1] + r3[r][2] * t[2]);
    }
    out
}

/// CIE 1931 等色関数（380〜780 nm、5 nm 刻み。Cycles の kernel/tables.h。
/// SPDX-FileCopyrightText: 2011-2022 Blender Foundation, SPDX-License-Identifier: Apache-2.0）
pub(super) const CIE_COLOR_MATCH: [[f32; 3]; 81] = [
    [0.0014, 0.0, 0.0065], [0.0022, 0.0001, 0.0105], [0.0042, 0.0001, 0.0201], [0.0076, 0.0002, 0.0362],
    [0.0143, 0.0004, 0.0679], [0.0232, 0.0006, 0.1102], [0.0435, 0.0012, 0.2074], [0.0776, 0.0022, 0.3713],
    [0.1344, 0.004, 0.6456], [0.2148, 0.0073, 1.0391], [0.2839, 0.0116, 1.3856], [0.3285, 0.0168, 1.623],
    [0.3483, 0.023, 1.7471], [0.3481, 0.0298, 1.7826], [0.3362, 0.038, 1.7721], [0.3187, 0.048, 1.7441],
    [0.2908, 0.06, 1.6692], [0.2511, 0.0739, 1.5281], [0.1954, 0.091, 1.2876], [0.1421, 0.1126, 1.0419],
    [0.0956, 0.139, 0.813], [0.058, 0.1693, 0.6162], [0.032, 0.208, 0.4652], [0.0147, 0.2586, 0.3533],
    [0.0049, 0.323, 0.272], [0.0024, 0.4073, 0.2123], [0.0093, 0.503, 0.1582], [0.0291, 0.6082, 0.1117],
    [0.0633, 0.71, 0.0782], [0.1096, 0.7932, 0.0573], [0.1655, 0.862, 0.0422], [0.2257, 0.9149, 0.0298],
    [0.2904, 0.954, 0.0203], [0.3597, 0.9803, 0.0134], [0.4334, 0.995, 0.0087], [0.5121, 1.0, 0.0057],
    [0.5945, 0.995, 0.0039], [0.6784, 0.9786, 0.0027], [0.7621, 0.952, 0.0021], [0.8425, 0.9154, 0.0018],
    [0.9163, 0.87, 0.0017], [0.9786, 0.8163, 0.0014], [1.0263, 0.757, 0.0011], [1.0567, 0.6949, 0.001],
    [1.0622, 0.631, 0.0008], [1.0456, 0.5668, 0.0006], [1.0026, 0.503, 0.0003], [0.9384, 0.4412, 0.0002],
    [0.8544, 0.381, 0.0002], [0.7514, 0.321, 0.0001], [0.6424, 0.265, 0.0], [0.5419, 0.217, 0.0],
    [0.4479, 0.175, 0.0], [0.3608, 0.1382, 0.0], [0.2835, 0.107, 0.0], [0.2187, 0.0816, 0.0],
    [0.1649, 0.061, 0.0], [0.1212, 0.0446, 0.0], [0.0874, 0.032, 0.0], [0.0636, 0.0232, 0.0],
    [0.0468, 0.017, 0.0], [0.0329, 0.0119, 0.0], [0.0227, 0.0082, 0.0], [0.0158, 0.0057, 0.0],
    [0.0114, 0.0041, 0.0], [0.0081, 0.0029, 0.0], [0.0058, 0.0021, 0.0], [0.0041, 0.0015, 0.0],
    [0.0029, 0.001, 0.0], [0.002, 0.0007, 0.0], [0.0014, 0.0005, 0.0], [0.001, 0.0004, 0.0],
    [0.0007, 0.0002, 0.0], [0.0005, 0.0002, 0.0], [0.0003, 0.0001, 0.0], [0.0002, 0.0001, 0.0],
    [0.0002, 0.0001, 0.0], [0.0001, 0.0, 0.0], [0.0001, 0.0, 0.0], [0.0001, 0.0, 0.0],
    [0.0, 0.0, 0.0],
];

/// 380 + 5 i nm の等色関数
pub(crate) fn cie_color_match(i: usize) -> [f32; 3] {
    CIE_COLOR_MATCH[i]
}

/// Blender の XYZ → シーンリニア（Linear Rec.709）。Cycles 5.3 と同じく、OCIO の aces_interchange → scene_linear に
/// ACES AP0 → CIE XYZ D65（Bradford）の逆を掛けたもの
pub(crate) const XYZ_TO_REC709: [[f32; 3]; 3] = [
    [3.240_970, -1.537_384_4, -0.498_611_4],
    [-0.969_243_47, 1.875_967, 0.041_554_68],
    [0.055_629_88, -0.203_976_5, 1.056_971_1],
];
