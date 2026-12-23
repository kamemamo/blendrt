//! 途中結果（段階 86）: 1 枚の絵のサンプルを分けて描いた累積（サンプルの和）を、ファイルに書き、読み、足し合わせる。
//! 平均にする前の和なので、足す順や分け方によらず、サンプルの数で正しく重みがつく。
use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Write};
use std::path::Path;

const MAGIC: &[u8; 8] = b"UTSUPART";
const VERSION: u32 = 1;
/// 面の数の範囲（ゴースト・データパス・64 個までのライトグループ）
const PLANES: std::ops::RangeInclusive<u32> = 4..=4 + 1 + 4 + 64;

/// 累積（色・アルベド・法線・補助、レンズのゴースト）と、それが何番のサンプルの和か
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub width: u32,
    pub height: u32,
    /// 場面・絵を変える設定・シェーダーから作った印。違うものどうしは足さない
    pub key: u64,
    /// 場面を読んだときの警告の数（画像が足りない Mac で描いたものを見つける）
    pub warnings: u32,
    /// 入っているサンプルの番号（始まり, 数）。始まりの順
    pub ranges: Vec<(u32, u32)>,
    /// 色・アルベド・法線・補助の 4 枚。続けて、あればゴースト 1 枚、データパス 4 枚、ライトグループの数だけ
    pub planes: Vec<Vec<[f32; 4]>>,
}

/// FNV-1a（8 バイトずつ）。中身が同じかどうかを見るだけで、改ざんは防がない
pub fn hash(seed: u64, data: &[u8]) -> u64 {
    let mut h = seed ^ 0xcbf2_9ce4_8422_2325;
    let mut put = |v: u64| {
        h = (h ^ v).wrapping_mul(0x0000_0100_0000_01b3);
        h ^= h >> 32;
    };
    let mut it = data.chunks_exact(8);
    for c in &mut it {
        put(u64::from_le_bytes(c.try_into().unwrap()));
    }
    let mut last = [0u8; 8];
    last[..it.remainder().len()].copy_from_slice(it.remainder());
    put(u64::from_le_bytes(last));
    put(data.len() as u64);
    h
}

fn as_bytes(p: &[[f32; 4]]) -> &[u8] {
    // f32 の並びはどのビット列もバイト列として読める（対象はリトルエンディアンの Mac だけ）
    unsafe { std::slice::from_raw_parts(p.as_ptr().cast(), std::mem::size_of_val(p)) }
}

impl Part {
    pub fn samples(&self) -> u32 {
        self.ranges.iter().map(|r| r.1).sum()
    }

    /// 番号の抜けがなく 0 番から続いているか
    pub fn is_contiguous(&self) -> bool {
        self.ranges.iter().try_fold(0u32, |at, r| (r.0 == at).then_some(at + r.1)).is_some()
    }

    fn header(&self) -> Vec<u8> {
        let mut b = Vec::new();
        for v in [VERSION, self.width, self.height, self.warnings, self.planes.len() as u32, self.ranges.len() as u32] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&self.key.to_le_bytes());
        for r in &self.ranges {
            b.extend_from_slice(&r.0.to_le_bytes());
            b.extend_from_slice(&r.1.to_le_bytes());
        }
        b
    }

    pub fn write(&self, f: &mut impl Write) -> Result<()> {
        let head = self.header();
        let sum = self.planes.iter().fold(hash(0, &head), |h, p| hash(h, as_bytes(p)));
        f.write_all(MAGIC)?;
        f.write_all(&head)?;
        for p in &self.planes {
            f.write_all(as_bytes(p))?;
        }
        f.write_all(&sum.to_le_bytes())?;
        Ok(())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        // 読む側が書きかけを読まないよう、別名で書いてから置き換える
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let write = || -> Result<()> {
            self.write(&mut std::fs::File::create(&tmp)?)?;
            std::fs::rename(&tmp, path)?;
            Ok(())
        };
        write().with_context(|| format!("{} に書けません", path.display()))
    }

    pub fn load(path: &Path) -> Result<Part> {
        let f = std::fs::File::open(path).with_context(|| format!("{} を開けません", path.display()))?;
        let len = f.metadata()?.len();
        Self::read(std::io::BufReader::new(f), len).with_context(|| format!("途中結果 {} を読めません", path.display()))
    }

    pub fn read(mut f: impl Read, len: u64) -> Result<Part> {
        let mut magic = [0u8; 8];
        f.read_exact(&mut magic).context("短すぎます")?;
        ensure!(&magic == MAGIC, "途中結果（--part）のファイルではありません");
        let mut u32s = |n: usize| -> Result<Vec<u32>> {
            let mut b = vec![0u8; n * 4];
            f.read_exact(&mut b).context("途中で切れています")?;
            Ok(b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect())
        };
        let h = u32s(8)?;
        ensure!(h[0] == VERSION, "形式の版が違います（{}、この版は {VERSION}）", h[0]);
        let (width, height, warnings, np, nr) = (h[1], h[2], h[3], h[4] as u64, h[5] as u64);
        let key = h[6] as u64 | (h[7] as u64) << 32;
        // 大きさを確かめてからメモリーを取る（壊れたファイルで大きすぎる確保をしない）
        let npx = width as u64 * height as u64;
        let want = npx.checked_mul(16 * np).and_then(|v| v.checked_add(8 + 32 + nr * 8 + 8));
        ensure!(PLANES.contains(&h[4]) && nr > 0 && want == Some(len), "大きさが合いません（転送が途中で切れたかもしれません）");
        let ranges: Vec<(u32, u32)> = u32s(nr as usize * 2)?.chunks_exact(2).map(|c| (c[0], c[1])).collect();
        let mut planes = Vec::new();
        for _ in 0..np {
            let mut p = vec![[0f32; 4]; npx as usize];
            // どのビット列も f32 として正しいので、そのまま読み込める
            let b = unsafe { std::slice::from_raw_parts_mut(p.as_mut_ptr().cast::<u8>(), p.len() * 16) };
            f.read_exact(b).context("途中で切れています")?;
            planes.push(p);
        }
        let mut sum = [0u8; 8];
        f.read_exact(&mut sum).context("途中で切れています")?;
        let part = Part { width, height, key, warnings, ranges, planes };
        let got = part.planes.iter().fold(hash(0, &part.header()), |h, p| hash(h, as_bytes(p)));
        ensure!(got == u64::from_le_bytes(sum), "中身が壊れています（もう一度転送してください）");
        Ok(part)
    }

    /// ネットワークで送る形。16〜20 個の成分のうち、どの画素でも同じ値のもの（重み・使わない成分）は 1 つの値にする（値は変えない）
    pub fn pack(&self) -> Vec<u8> {
        let head = self.header();
        let mut b = Vec::with_capacity(self.planes.len() * self.planes[0].len() * 16 + 256);
        b.extend_from_slice(&(head.len() as u32).to_le_bytes());
        b.extend_from_slice(&head);
        for p in &self.planes {
            for k in 0..4 {
                let v = p.first().map_or(0, |v| v[k].to_bits());
                if p.iter().all(|x| x[k].to_bits() == v) {
                    b.push(1);
                    b.extend_from_slice(&v.to_le_bytes());
                } else {
                    b.push(0);
                    b.extend(p.iter().flat_map(|x| x[k].to_le_bytes()));
                }
            }
        }
        let sum = hash(0, &b);
        b.extend_from_slice(&sum.to_le_bytes());
        b
    }

    /// pack の逆。大きさが (w, h) と違うものは断る
    pub fn unpack(b: &[u8], w: u32, h: u32) -> Result<Part> {
        ensure!(b.len() > 12, "短すぎます");
        let (b, sum) = b.split_at(b.len() - 8);
        ensure!(hash(0, b) == u64::from_le_bytes(sum.try_into().unwrap()), "中身が壊れています");
        let mut at = 0usize;
        let mut get = |n: usize| -> Result<&[u8]> {
            let v = at.checked_add(n).and_then(|e| b.get(at..e)).context("途中で切れています")?;
            at += n;
            Ok(v)
        };
        let u = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
        let n = u(get(4)?) as usize;
        let head: Vec<u32> = get(n)?.chunks_exact(4).map(u).collect();
        ensure!(head.len() >= 8 && head[0] == VERSION && head.len() == 8 + 2 * head[5] as usize, "形式が違います");
        ensure!((head[1], head[2]) == (w, h) && PLANES.contains(&head[4]), "絵の大きさが違います");
        let npx = w as usize * h as usize;
        let mut planes = vec![vec![[0f32; 4]; npx]; head[4] as usize];
        for p in &mut planes {
            for k in 0..4 {
                if get(1)?[0] == 1 {
                    let v = f32::from_bits(u(get(4)?));
                    p.iter_mut().for_each(|x| x[k] = v);
                } else {
                    p.iter_mut().zip(get(npx * 4)?.chunks_exact(4)).for_each(|(x, c)| x[k] = f32::from_bits(u(c)));
                }
            }
        }
        let ranges = head[8..].chunks_exact(2).map(|c| (c[0], c[1])).collect();
        Ok(Part { width: w, height: h, key: head[6] as u64 | (head[7] as u64) << 32, warnings: head[3], ranges, planes })
    }

    /// ほかの途中結果を足す。同じ場面の、番号の重ならないものだけ
    pub fn add(&mut self, o: &Part) -> Result<()> {
        ensure!(
            (self.width, self.height) == (o.width, o.height),
            "絵の大きさが違います（{}x{} と {}x{}）",
            self.width,
            self.height,
            o.width,
            o.height
        );
        ensure!(self.key == o.key, "場面のファイル・描く設定・レンダラーの版のどれかが違います");
        ensure!(self.warnings == o.warnings, "場面を読んだときの警告の数が違います（片方の Mac に画像などが足りないかもしれません）");
        ensure!(self.planes.len() == o.planes.len(), "面の数（ゴースト・パスの有無）が違います");
        let mut r = [&self.ranges[..], &o.ranges[..]].concat();
        r.sort_unstable();
        for w in r.windows(2) {
            if w[0].0 as u64 + w[0].1 as u64 > w[1].0 as u64 {
                bail!("サンプルの番号が重なっています（{} と {}）", show(w[0]), show(w[1]));
            }
        }
        for (a, b) in self.planes.iter_mut().zip(&o.planes) {
            for (x, y) in a.iter_mut().zip(b) {
                for k in 0..4 {
                    x[k] += y[k];
                }
            }
        }
        join(&mut r);
        self.ranges = r;
        Ok(())
    }
}

/// 番号の範囲を始まりの順に並べ、続いているものをつなぐ
pub fn join(r: &mut Vec<(u32, u32)>) {
    r.sort_unstable();
    r.dedup_by(|b, a| {
        let next = a.0 as u64 + a.1 as u64 == b.0 as u64;
        if next {
            a.1 += b.1;
        }
        next
    });
}

/// 番号の範囲の書き方（0〜127 番）
pub fn show(r: (u32, u32)) -> String {
    format!("{}〜{} 番", r.0, r.0 as u64 + r.1 as u64 - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(start: u32, n: u32, v: f32) -> Part {
        Part { width: 3, height: 2, key: 7, warnings: 0, ranges: vec![(start, n)], planes: vec![vec![[v, 2.0 * v, 0.0, n as f32]; 6]; 4] }
    }

    fn bytes(p: &Part, name: &str) -> Vec<u8> {
        let f = std::env::temp_dir().join(format!("blendrt_{}_{name}", std::process::id()));
        p.save(&f).unwrap();
        let b = std::fs::read(&f).unwrap();
        std::fs::remove_file(&f).unwrap();
        b
    }

    #[test]
    fn save_and_load() {
        let p = part(5, 3, 1.5);
        let b = bytes(&p, "rt");
        assert_eq!(Part::read(&b[..], b.len() as u64).unwrap(), p);
    }

    #[test]
    fn pack_and_unpack() {
        let mut p = part(5, 3, 1.5);
        p.planes[1][4][2] = -7.25;
        let b = p.pack();
        assert!(b.len() < 6 * 16 * 4);
        assert_eq!(Part::unpack(&b, 3, 2).unwrap(), p);
        assert!(Part::unpack(&b, 2, 3).is_err());
        assert!(Part::unpack(&b[..b.len() - 1], 3, 2).is_err());
    }

    #[test]
    fn broken_file_is_refused() {
        let b = bytes(&part(0, 3, 1.5), "broken");
        assert!(Part::read(&b[..b.len() - 9], b.len() as u64 - 9).is_err());
        let mut c = b.clone();
        c[100] ^= 1;
        assert!(Part::read(&c[..], c.len() as u64).is_err());
    }

    #[test]
    fn add_sums_and_checks() {
        let mut a = part(4, 4, 1.0);
        a.add(&part(0, 4, 2.0)).unwrap();
        assert_eq!(a.ranges, [(0, 8)]);
        assert_eq!(a.planes[0][0], [3.0, 6.0, 0.0, 8.0]);
        assert!(a.is_contiguous() && a.samples() == 8);
        assert!(a.clone().add(&part(7, 2, 1.0)).is_err());
        let mut other = part(8, 2, 1.0);
        other.key = 8;
        assert!(a.clone().add(&other).is_err());
        a.add(&part(9, 1, 1.0)).unwrap();
        assert!(!a.is_contiguous());
    }
}
