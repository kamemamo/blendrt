//! .blend ファイルの汎用リーダー。
//!
//! .blend は「ファイルブロック」の並びで、最後に SDNA（全構造体のレイアウト表）が入っている。
//! SDNA を読めば Blender のバージョンに関係なく構造体のフィールドを名前で引けるので、
//! このモジュールは特定の構造体を知らない。どのフィールドを読むかは scene.rs が決める。
//!
//! 対応: リトルエンディアン・64bit ポインタ。
//!   - Blender 5.x の新ヘッダ (`BLENDER17-01v0503`, 32 バイトの BHead)
//!   - Blender 2.8〜4.x の旧ヘッダ (`BLENDER-v405`, 24 バイトの BHead)
//!   - zstd 圧縮ファイル
//!
//! Blender 5.x ではポインタ値が「ID ごとにだけ一意」なので、
//! ポインタ解決は「同じ ID に属するブロック」→「ファイル全体」の順に探す。

use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Block {
    pub code: [u8; 4],
    pub sdna: u32,
    pub old: u64,
    pub len: usize,
    pub nr: usize,
    pub off: usize,
    /// このブロックが属する ID ブロックの番号
    pub owner: u32,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Field {
    pub name: String,
    pub ty: String,
    pub offset: usize,
    pub size: usize,
    pub is_ptr: bool,
    /// 配列要素の数（多次元配列は総数）。配列でなければ 1
    pub count: usize,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub name: String,
    pub size: usize,
    pub fields: Vec<Field>,
    by_name: HashMap<String, usize>,
}

impl StructDef {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.by_name.get(name).map(|&i| &self.fields[i])
    }
}

pub struct Sdna {
    pub structs: Vec<StructDef>,
    by_name: HashMap<String, usize>,
}

impl Sdna {
    pub fn index(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }
}

pub struct BlendFile {
    pub path: PathBuf,
    pub data: Vec<u8>,
    pub version: u32,
    pub blocks: Vec<Block>,
    pub sdna: Sdna,
    local: HashMap<(u32, u64), usize>,
    global: HashMap<u64, usize>,
    ext: External,
}

/// .blend の外のファイル（画像・レンズ・Mesh Cache）の、.blend に書いてある名前と中身。読めなかったものは None
pub type Files = Vec<(String, Option<Vec<u8>>)>;

/// 外のファイルの読み方（段階 87）
enum External {
    /// ディスクから読む
    Disk,
    /// ディスクから読み、手伝う Mac に送れるよう覚えておく
    Keep(std::sync::Mutex<Files>),
    /// 送られてきたものだけを使う（この Mac のファイルは見ない）
    Given(Files),
}

fn rd_u32(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}
fn rd_i32(d: &[u8], o: usize) -> i32 {
    i32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}
fn rd_u64(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}
fn rd_i64(d: &[u8], o: usize) -> i64 {
    i64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}
fn rd_i16(d: &[u8], o: usize) -> i16 {
    i16::from_le_bytes(d[o..o + 2].try_into().unwrap())
}

impl BlendFile {
    pub fn open(path: &Path) -> Result<Self> {
        Self::from_bytes(path, std::fs::read(path).with_context(|| format!("{} を読めません", path.display()))?)
    }

    /// 中身から読む。path は「//」で始まる名前の元になる場所
    pub fn from_bytes(path: &Path, raw: Vec<u8>) -> Result<Self> {
        let data = if raw.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
            zstd::decode_all(&raw[..]).context("zstd の展開に失敗")?
        } else if raw.starts_with(&[0x1f, 0x8b]) {
            bail!("gzip 圧縮の .blend（Blender 2.x 時代）には対応していません。Blender で圧縮なしで保存し直してください");
        } else {
            raw
        };
        Self::parse(path.to_path_buf(), data)
    }

    fn parse(path: PathBuf, data: Vec<u8>) -> Result<Self> {
        if data.len() < 12 || &data[0..7] != b"BLENDER" {
            bail!(".blend ファイルではありません");
        }
        // ヘッダ形式の判定
        let (hdr_len, large, version) = if &data[7..9] == b"17" {
            // BLENDER17-01v0503
            if data[9] != b'-' {
                bail!("32bit ポインタのファイルには対応していません");
            }
            if data[12] != b'v' {
                bail!("ビッグエンディアンのファイルには対応していません");
            }
            let v: u32 = std::str::from_utf8(&data[13..17])?.parse()?;
            (17usize, true, v)
        } else {
            // BLENDER-v405
            if data[7] != b'-' {
                bail!("32bit ポインタのファイルには対応していません");
            }
            if data[8] != b'v' {
                bail!("ビッグエンディアンのファイルには対応していません");
            }
            let v: u32 = std::str::from_utf8(&data[9..12])?.parse()?;
            (12usize, false, v)
        };

        let mut blocks = Vec::new();
        let mut off = hdr_len;
        let mut owner: u32 = 0;
        loop {
            let need = if large { 32 } else { 24 };
            if off + need > data.len() {
                bail!("ファイルが途中で終わっています");
            }
            let code: [u8; 4] = data[off..off + 4].try_into().unwrap();
            let (sdna, old, len, nr) = if large {
                (
                    rd_u32(&data, off + 4),
                    rd_u64(&data, off + 8),
                    rd_i64(&data, off + 16) as usize,
                    rd_i64(&data, off + 24) as usize,
                )
            } else {
                (
                    rd_u32(&data, off + 16),
                    rd_u64(&data, off + 8),
                    rd_i32(&data, off + 4) as usize,
                    rd_i32(&data, off + 20) as usize,
                )
            };
            off += need;
            if &code == b"ENDB" {
                break;
            }
            if off + len > data.len() {
                bail!("ブロックがファイル末尾を超えています");
            }
            if &code != b"DATA" {
                owner = blocks.len() as u32;
            }
            blocks.push(Block { code, sdna, old, len, nr, off, owner });
            off += len;
        }

        let dna = blocks
            .iter()
            .find(|b| &b.code == b"DNA1")
            .context("SDNA ブロックがありません")?;
        let sdna = parse_sdna(&data[dna.off..dna.off + dna.len])?;

        let mut local = HashMap::with_capacity(blocks.len());
        let mut global = HashMap::with_capacity(blocks.len());
        for (i, b) in blocks.iter().enumerate() {
            if b.old == 0 {
                continue;
            }
            local.insert((b.owner, b.old), i);
            global.entry(b.old).or_insert(i);
        }

        Ok(BlendFile { path, data, version, blocks, sdna, local, global, ext: External::Disk })
    }

    pub fn block_bytes(&self, b: &Block) -> &[u8] {
        &self.data[b.off..b.off + b.len]
    }

    /// ポインタ値からブロックを引く。`owner` は参照元が属する ID。
    pub fn find_block(&self, ptr: u64, owner: u32) -> Option<&Block> {
        if ptr == 0 {
            return None;
        }
        if let Some(&i) = self.local.get(&(owner, ptr)) {
            return Some(&self.blocks[i]);
        }
        self.global.get(&ptr).map(|&i| &self.blocks[i])
    }

    /// 指定コード（"OB", "ME" など）の ID ブロックすべて
    pub fn ids(&self, code: &str) -> Vec<View<'_>> {
        let mut c = [0u8; 4];
        c[..code.len()].copy_from_slice(code.as_bytes());
        self.blocks
            .iter()
            .filter(|b| b.code == c)
            .filter_map(|b| self.view_of_block(b))
            .collect()
    }

    pub fn view_of_block(&self, b: &Block) -> Option<View<'_>> {
        let st = b.sdna as usize;
        if st >= self.sdna.structs.len() {
            return None;
        }
        Some(View { file: self, st, off: b.off, owner: b.owner, end: b.off + b.len })
    }

    pub fn view_as(&self, b: &Block, struct_name: &str) -> Option<View<'_>> {
        let st = self.sdna.index(struct_name)?;
        Some(View { file: self, st, off: b.off, owner: b.owner, end: b.off + b.len })
    }

    /// "//" で始まる相対パスを .blend の場所からの絶対パスにする
    /// これから読む外のファイルを覚えておく（take_files で取り出す）
    pub fn keep_files(&mut self) {
        self.ext = External::Keep(Default::default());
    }

    /// 外のファイルとして、送られてきたものを使う
    pub fn give_files(&mut self, files: Files) {
        self.ext = External::Given(files);
    }

    pub fn take_files(&mut self) -> Files {
        match &mut self.ext {
            External::Keep(m) => std::mem::take(m.get_mut().unwrap_or_else(|e| e.into_inner())),
            _ => Vec::new(),
        }
    }

    /// .blend に書いてある名前のファイルを読む
    pub fn read_file(&self, name: &str) -> std::io::Result<Vec<u8>> {
        let find = |f: &Files| f.iter().find(|x| x.0 == name).map(|x| x.1.clone().ok_or_else(|| std::io::ErrorKind::NotFound.into()));
        match &self.ext {
            External::Disk => std::fs::read(self.resolve_path(name)),
            External::Keep(m) => {
                let mut m = m.lock().unwrap_or_else(|e| e.into_inner());
                find(&m).unwrap_or_else(|| {
                    let r = std::fs::read(self.resolve_path(name));
                    m.push((name.to_string(), r.as_ref().ok().cloned()));
                    r
                })
            }
            External::Given(f) => find(f).unwrap_or_else(|| Err(std::io::ErrorKind::NotFound.into())),
        }
    }

    pub fn resolve_path(&self, p: &str) -> PathBuf {
        if let Some(rest) = p.strip_prefix("//") {
            let base = self.path.parent().unwrap_or(Path::new("."));
            base.join(rest.replace('\\', "/"))
        } else {
            PathBuf::from(p)
        }
    }
}

fn parse_sdna(d: &[u8]) -> Result<Sdna> {
    let mut p = 0usize;
    let expect = |p: &mut usize, tag: &[u8]| -> Result<()> {
        if &d[*p..*p + 4] != tag {
            bail!("SDNA が壊れています ({:?})", String::from_utf8_lossy(tag));
        }
        *p += 4;
        Ok(())
    };
    let read_strings = |p: &mut usize| -> Vec<String> {
        let n = rd_i32(d, *p) as usize;
        *p += 4;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            let e = d[*p..].iter().position(|&c| c == 0).unwrap() + *p;
            v.push(String::from_utf8_lossy(&d[*p..e]).into_owned());
            *p = e + 1;
        }
        *p = (*p + 3) & !3;
        v
    };
    expect(&mut p, b"SDNA")?;
    expect(&mut p, b"NAME")?;
    let names = read_strings(&mut p);
    expect(&mut p, b"TYPE")?;
    let types = read_strings(&mut p);
    expect(&mut p, b"TLEN")?;
    let tlen: Vec<usize> = (0..types.len()).map(|i| rd_i16(d, p + i * 2) as u16 as usize).collect();
    p += types.len() * 2;
    p = (p + 3) & !3;
    expect(&mut p, b"STRC")?;
    let n = rd_i32(d, p) as usize;
    p += 4;

    let mut structs = Vec::with_capacity(n);
    let mut by_name = HashMap::new();
    for si in 0..n {
        let t = rd_i16(d, p) as usize;
        let nf = rd_i16(d, p + 2) as usize;
        p += 4;
        let mut fields = Vec::with_capacity(nf);
        let mut fmap = HashMap::new();
        let mut o = 0usize;
        for _ in 0..nf {
            let ft = rd_i16(d, p) as usize;
            let fname = &names[rd_i16(d, p + 2) as usize];
            p += 4;
            let is_ptr = fname.starts_with('*') || fname.starts_with("(*");
            let mut count = 1usize;
            let mut rest = fname.as_str();
            while let Some(s) = rest.find('[') {
                let e = rest[s..].find(']').unwrap() + s;
                count *= rest[s + 1..e].parse::<usize>().unwrap_or(1);
                rest = &rest[e + 1..];
            }
            let base: String = fname
                .split('[')
                .next()
                .unwrap()
                .chars()
                .filter(|c| !matches!(c, '*' | '(' | ')'))
                .collect();
            // 関数ポインタ "(*func)()" の後ろの "()" も除く
            let base = base.trim_end_matches("()").to_string();
            let size = if is_ptr { 8 * count } else { tlen[ft] * count };
            fmap.insert(base.clone(), fields.len());
            fields.push(Field { name: base, ty: types[ft].clone(), offset: o, size, is_ptr, count });
            o += size;
        }
        by_name.insert(types[t].clone(), si);
        structs.push(StructDef { name: types[t].clone(), size: tlen[t], fields, by_name: fmap });
    }
    Ok(Sdna { structs, by_name })
}

/// ファイル内の構造体 1 つへのビュー。フィールドを名前で読む。
/// 存在しないフィールドは None / 既定値を返すので、Blender のバージョン差に強い。
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub file: &'a BlendFile,
    pub st: usize,
    pub off: usize,
    pub owner: u32,
    end: usize,
}

impl<'a> View<'a> {
    pub fn def(&self) -> &'a StructDef {
        &self.file.sdna.structs[self.st]
    }
    pub fn type_name(&self) -> &'a str {
        &self.def().name
    }
    pub fn has(&self, name: &str) -> bool {
        self.def().field(name).is_some()
    }

    fn bytes(&self, name: &str) -> Option<(&'a [u8], &'a Field)> {
        let f = self.def().field(name)?;
        let s = self.off + f.offset;
        let e = s + f.size;
        if e > self.file.data.len() || e > self.end {
            return None;
        }
        Some((&self.file.data[s..e], f))
    }

    /// 数値フィールドを f64 として読む（型は SDNA に従って解釈）
    fn num_at(&self, name: &str, idx: usize) -> Option<f64> {
        let (b, f) = self.bytes(name)?;
        let es = f.size / f.count.max(1);
        if idx >= f.count {
            return None;
        }
        let o = idx * es;
        let v = match f.ty.as_str() {
            "float" => f32::from_le_bytes(b[o..o + 4].try_into().ok()?) as f64,
            "double" => f64::from_le_bytes(b[o..o + 8].try_into().ok()?),
            "int" | "int32_t" => i32::from_le_bytes(b[o..o + 4].try_into().ok()?) as f64,
            "uint" | "uint32_t" => u32::from_le_bytes(b[o..o + 4].try_into().ok()?) as f64,
            "short" | "int16_t" => i16::from_le_bytes(b[o..o + 2].try_into().ok()?) as f64,
            "ushort" | "uint16_t" => u16::from_le_bytes(b[o..o + 2].try_into().ok()?) as f64,
            "char" | "int8_t" => b[o] as i8 as f64,
            "uchar" | "uint8_t" | "bool" => b[o] as f64,
            "int64_t" => i64::from_le_bytes(b[o..o + 8].try_into().ok()?) as f64,
            "uint64_t" => u64::from_le_bytes(b[o..o + 8].try_into().ok()?) as f64,
            _ => return None,
        };
        Some(v)
    }

    pub fn f32(&self, name: &str) -> Option<f32> {
        self.num_at(name, 0).map(|v| v as f32)
    }
    pub fn f32_or(&self, name: &str, d: f32) -> f32 {
        self.f32(name).unwrap_or(d)
    }
    pub fn i32(&self, name: &str) -> Option<i32> {
        self.num_at(name, 0).map(|v| v as i32)
    }
    pub fn i32_or(&self, name: &str, d: i32) -> i32 {
        self.i32(name).unwrap_or(d)
    }
    pub fn f32s<const N: usize>(&self, name: &str) -> Option<[f32; N]> {
        let mut out = [0f32; N];
        for (i, o) in out.iter_mut().enumerate() {
            *o = self.num_at(name, i)? as f32;
        }
        Some(out)
    }
    /// 固定長 char 配列を文字列として読む
    pub fn string(&self, name: &str) -> Option<String> {
        let (b, _) = self.bytes(name)?;
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        Some(String::from_utf8_lossy(&b[..n]).into_owned())
    }
    /// ID 名（先頭 2 文字のコードを除く）
    pub fn id_name(&self) -> String {
        self.sub("id")
            .and_then(|id| id.string("name"))
            .map(|s| s.get(2..).unwrap_or("").to_string())
            .unwrap_or_default()
    }

    pub fn ptr(&self, name: &str) -> u64 {
        self.ptr_at(name, 0)
    }
    pub fn ptr_at(&self, name: &str, idx: usize) -> u64 {
        match self.bytes(name) {
            Some((b, f)) if f.is_ptr && idx < f.count => {
                u64::from_le_bytes(b[idx * 8..idx * 8 + 8].try_into().unwrap())
            }
            _ => 0,
        }
    }

    /// リストの次の要素へのポインタ。モディファイアのように next が先頭の埋め込み構造体
    /// （ModifierData modifier など）の中にあるときは、その中を見る
    pub fn link_next(&self) -> u64 {
        let mut v = *self;
        for _ in 0..4 {
            if v.def().field("next").is_some() {
                return v.ptr("next");
            }
            let Some(f) = v.def().fields.first() else { return 0 };
            if f.is_ptr || f.offset != 0 {
                return 0;
            }
            let Some(s) = v.sub(&f.name.clone()) else { return 0 };
            v = s;
        }
        0
    }

    /// 埋め込み構造体フィールド
    pub fn sub(&self, name: &str) -> Option<View<'a>> {
        let f = self.def().field(name)?;
        if f.is_ptr {
            return None;
        }
        let st = self.file.sdna.index(&f.ty)?;
        Some(View { file: self.file, st, off: self.off + f.offset, owner: self.owner, end: self.end })
    }

    /// 埋め込み構造体の配列フィールドの i 番目
    pub fn sub_at(&self, name: &str, i: usize) -> Option<View<'a>> {
        let f = self.def().field(name)?;
        if f.is_ptr || i >= f.count {
            return None;
        }
        let st = self.file.sdna.index(&f.ty)?;
        let es = f.size / f.count.max(1);
        Some(View { file: self.file, st, off: self.off + f.offset + i * es, owner: self.owner, end: self.end })
    }

    pub fn block_of(&self, ptr: u64) -> Option<&'a Block> {
        self.file.find_block(ptr, self.owner)
    }

    /// ポインタフィールドの指す先（ブロックに記録された構造体型で）
    pub fn deref(&self, name: &str) -> Option<View<'a>> {
        let b = self.block_of(self.ptr(name))?;
        self.file.view_of_block(b)
    }

    /// ポインタフィールドの指す先を、指定した構造体型として読む
    pub fn deref_as(&self, name: &str, ty: &str) -> Option<View<'a>> {
        self.ptr_as(self.ptr(name), ty)
    }

    pub fn ptr_as(&self, ptr: u64, ty: &str) -> Option<View<'a>> {
        let b = self.block_of(ptr)?;
        self.file.view_as(b, ty)
    }

    /// ポインタが指すブロックの生データ
    pub fn deref_bytes(&self, name: &str) -> Option<&'a [u8]> {
        self.ptr_bytes(self.ptr(name))
    }
    pub fn ptr_bytes(&self, ptr: u64) -> Option<&'a [u8]> {
        let b = self.block_of(ptr)?;
        Some(self.file.block_bytes(b))
    }
    /// char* が指す C 文字列
    pub fn deref_cstr(&self, name: &str) -> Option<String> {
        let b = self.deref_bytes(name)?;
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        Some(String::from_utf8_lossy(&b[..n]).into_owned())
    }

    /// 配列ブロックの i 番目の要素として別のビューを作る（例: Attribute の配列）
    pub fn array_elem(&self, ptr: u64, ty: &str, i: usize) -> Option<View<'a>> {
        let b = self.block_of(ptr)?;
        let st = self.file.sdna.index(ty)?;
        let size = self.file.sdna.structs[st].size;
        if (i + 1) * size > b.len {
            return None;
        }
        Some(View { file: self.file, st, off: b.off + i * size, owner: b.owner, end: b.off + b.len })
    }

    /// ListBase フィールドをたどる。各要素の型はブロックの SDNA 番号から。
    pub fn listbase(&self, name: &str) -> Vec<View<'a>> {
        let mut out = Vec::new();
        let Some(lb) = self.sub(name) else { return out };
        let mut p = lb.ptr("first");
        let mut guard = 0;
        while p != 0 && guard < 1_000_000 {
            let Some(b) = self.block_of(p) else { break };
            let Some(v) = self.file.view_of_block(b) else { break };
            p = v.link_next();
            out.push(v);
            guard += 1;
        }
        out
    }
}
