//! 何台かの Mac でサンプルを分けて描く（段階 86）: 配る側（Host）と、手伝う側（work）。
//!
//! 手伝う Mac が、描いている Mac へつなぎに行く。合言葉をお互いに確かめてから、場面を受け取り、サンプルの番号を少しずつもらって
//! 描き、最後に累積（part::Part）を 1 回だけ返す。途中で切れた Mac に渡した番号は、ほかの Mac が描き直す。
//! 通信は暗号にしないので、家の中のネットワークや Thunderbolt の直結で使う。
use crate::blend::Files;
use crate::michi::{self, Michi};
use crate::part::Part;
use crate::wire::{Rd, Wire};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const PORT: u16 = 47600;
/// はじめの挨拶。変えると、手伝う Mac が自動で新しくなれない（挨拶で断られる）。挨拶と合言葉の確かめ方、JOB の頭の版の印、
/// WANT・NEW・READY の形は、版が違っても通じるように変えないこと（段階 118）
const HELLO: &[u8; 8] = b"UTSUSHR3";
/// これだけ何も届かなければ、切れたとみなす（手伝う側は 1 秒ごとに合図を送る）
const TIMEOUT: Duration = Duration::from_secs(15);
const BEAT: Duration = Duration::from_secs(1);
/// 速さがまだ分からない Mac に最初に渡す数
const FIRST: u32 = 4;
/// 1 回に渡す分の、短いほうの限り（秒）
const MIN_SECS: f64 = 0.25;
/// 手伝う側が、やめたかどうかを確かめずに続けて描く数
const PIECE: u32 = 16;
/// 送る速さを測る荷物の大きさ（バイト）
const PROBE_BYTES: usize = 4 << 20;

// 1 つの知らせ = 種類 1 バイト、長さ 8 バイト、中身
const JOB: u8 = b'J'; // 配る側 → 手伝う側: 場面と設定
const ASK: u8 = b'R'; // 番号がほしい（中身: 前にもらった分にかかった秒）
const GRANT: u8 = b'G'; // 番号（始まり, 数）
const DONE: u8 = b'D'; // もう配る分がない
const BEATING: u8 = b'P'; // 生きている合図（中身: 描けた数）
const SUM: u8 = b'S'; // 累積
const PROBE: u8 = b'T'; // 送る速さを測るための、中身のない荷物
const FAIL: u8 = b'E'; // 描けない理由
const WANT: u8 = b'U'; // 手伝う側 → 配る側: 版が違うので、そちらの版の blendrt がほしい（段階 118）
const NEW: u8 = b'N'; // その返事: 署名した blendrt の中身（用意がなければ空）
const READY: u8 = b'V'; // 入れ替えたので、つなぎ直す
/// blendrt の大きさの上限と、同じ版をもらい直す回数（うまくいかないときに、いつまでも送らせない）
const NEW_MAX: u64 = 256 << 20;
const TRIES: u32 = 3;

// ---------------------------------------------------------------------------
// 合言葉（SHA-256 の HMAC で、合言葉そのものは送らずに確かめる）
// ---------------------------------------------------------------------------
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be,
        0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa,
        0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85,
        0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3,
        0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f,
        0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut m = data.to_vec();
    m.push(0x80);
    while m.len() % 64 != 56 {
        m.push(0);
    }
    m.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for b in m.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (w, c) in w.iter_mut().zip(b.chunks_exact(4)) {
            *w = u32::from_be_bytes(c.try_into().unwrap());
        }
        for i in 16..64 {
            let (a, b) = (w[i - 15], w[i - 2]);
            let s0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
            let s1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let t1 = v[7].wrapping_add(s1).wrapping_add((v[4] & v[5]) ^ (!v[4] & v[6])).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let t2 = s0.wrapping_add((v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]));
            v = [t1.wrapping_add(t2), v[0], v[1], v[2], v[3].wrapping_add(t1), v[4], v[5], v[6]];
        }
        for (a, b) in h.iter_mut().zip(v) {
            *a = a.wrapping_add(b);
        }
    }
    let mut out = [0u8; 32];
    for (o, v) in out.chunks_exact_mut(4).zip(h) {
        o.copy_from_slice(&v.to_be_bytes());
    }
    out
}

fn hmac(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&sha256(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let inner = sha256(&[&k.map(|b| b ^ 0x36)[..], msg].concat());
    sha256(&[&k.map(|b| b ^ 0x5c)[..], &inner].concat())
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

/// 新しい合言葉（80 ビット。読み違えやすい字は使わない）
pub fn new_key() -> Result<String> {
    const C: &[u8; 32] = b"abcdefghjkmnpqrstuvwxyz23456789w";
    Ok(random::<16>()?.iter().map(|b| C[(b & 31) as usize] as char).collect())
}

/// この Mac の合言葉。環境変数 BLENDRT_SHARE_KEY がなければ、初めに作ってしまっておいたもの
pub fn stored_key() -> Result<String> {
    use std::os::unix::fs::OpenOptionsExt as _;
    if let Ok(k) = std::env::var("BLENDRT_SHARE_KEY") {
        ensure!(k.trim().len() >= 8, "BLENDRT_SHARE_KEY は 8 文字以上にしてください");
        return Ok(k.trim().into());
    }
    let dir = crate::update::home()?;
    let path = dir.join("share_key");
    if let Ok(k) = std::fs::read_to_string(&path) {
        if k.trim().len() >= 8 {
            return Ok(k.trim().into());
        }
    }
    std::fs::create_dir_all(&dir)?;
    let k = new_key()?;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path)?;
    writeln!(f, "{k}")?;
    Ok(k)
}

/// 手伝う Mac で打つコマンド
pub fn worker_command(key: &str, port: u16) -> String {
    let name = std::process::Command::new("scutil").args(["--get", "LocalHostName"]).output();
    let name = name.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let port = if port == PORT { String::new() } else { format!(" --port {port}") };
    format!("BLENDRT_SHARE_KEY={key} ./blendrt --worker {name}.local{port}")
}

/// 相手が合言葉を知っているかを、お互いに確かめる
fn handshake(s: &mut TcpStream, key: &str, host: bool) -> Result<()> {
    let mine = random::<32>()?;
    s.write_all(HELLO)?;
    s.write_all(&mine)?;
    let (mut hello, mut theirs) = ([0u8; 8], [0u8; 32]);
    s.read_exact(&mut hello)?;
    s.read_exact(&mut theirs)?;
    ensure!(hello[..7] == HELLO[..7], "Utsuroi ではない相手です");
    ensure!(&hello == HELLO, "Utsuroi の版が違います（手伝う Mac の blendrt を、この Mac と同じ版に入れ替えてください）");
    let both = if host { [mine, theirs].concat() } else { [theirs, mine].concat() };
    let proof = |who: &[u8]| hmac(key.as_bytes(), &[who, &both].concat());
    let (me, you) = if host { (proof(b"host"), proof(b"work")) } else { (proof(b"work"), proof(b"host")) };
    let mut got = [0u8; 32];
    // 手伝う側が先に証を出す（合言葉を知らない相手に、配る側の証を渡さない）
    if !host {
        s.write_all(&me)?;
    }
    s.read_exact(&mut got).context("合言葉が違います")?;
    ensure!(got.iter().zip(you).fold(0, |a, (x, y)| a | (x ^ y)) == 0, "合言葉が違います");
    if host {
        s.write_all(&me)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 知らせのやり取り
// ---------------------------------------------------------------------------
fn send_head(mut s: &TcpStream, kind: u8, len: u64) -> std::io::Result<()> {
    let mut h = [0u8; 9];
    h[0] = kind;
    h[1..].copy_from_slice(&len.to_le_bytes());
    s.write_all(&h)
}

fn send(mut s: &TcpStream, kind: u8, body: &[&[u8]]) -> std::io::Result<()> {
    send_head(s, kind, body.iter().map(|b| b.len() as u64).sum())?;
    body.iter().try_for_each(|b| s.write_all(b))
}

fn recv(s: &TcpStream, max: u64) -> Result<(u8, Vec<u8>)> {
    recv_timed(s, max).map(|(k, b, _)| (k, b))
}

/// 知らせと、中身が届くのにかかった秒
fn recv_timed(mut s: &TcpStream, max: u64) -> Result<(u8, Vec<u8>, f64)> {
    let mut h = [0u8; 9];
    s.read_exact(&mut h).context("接続が切れました")?;
    let n = u64::from_le_bytes(h[1..].try_into().unwrap());
    ensure!(n <= max, "知らせが大きすぎます（{n} バイト）");
    let t = Instant::now();
    // 長さをうのみにして確保せず、届いた分だけ広げる
    let mut b = Vec::new();
    s.take(n).read_to_end(&mut b).context("接続が切れました")?;
    ensure!(b.len() as u64 == n, "接続が切れました");
    Ok((h[0], b, t.elapsed().as_secs_f64()))
}

fn setup(s: &TcpStream) -> Result<()> {
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(TIMEOUT))?;
    s.set_write_timeout(Some(TIMEOUT))?;
    Ok(())
}

/// 版の印（build.rs がソースから作る）。CLI と Blender の拡張でも、同じソースなら同じ
pub fn build_key() -> u64 {
    env!("BLENDRT_BUILD_KEY").parse().unwrap()
}

/// 描く仕事
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    /// 版の印（違う版で描いたものを混ぜない）
    pub build: u64,
    /// CLI なら FileTask、Blender なら SceneTask をバイト列にしたもの。最後の 1 バイトで見分ける
    pub body: Vec<u8>,
}

/// CLI の仕事: 場面のファイル、絵を決める引数、.blend の外のファイル
#[derive(Clone, Debug, PartialEq)]
pub struct FileTask {
    pub args: Vec<String>,
    pub blend: Vec<u8>,
    pub files: Files,
}
crate::wire::wire!(FileTask { args, blend, files });

/// Blender の F12 の仕事（段階 87）: Blender が計算し終えた場面と、描く窓・フィルムの設定
#[cfg(target_os = "macos")]
pub struct SceneTask {
    pub scene: crate::host::HostScene,
    pub window: Option<[u32; 4]>,
    pub film: Option<crate::metal::Film>,
}

#[cfg(target_os = "macos")]
impl SceneTask {
    /// scene は HostScene::to_bytes の結果
    pub fn body(mut scene: Vec<u8>, window: Option<[u32; 4]>, film: Option<crate::metal::Film>) -> Vec<u8> {
        window.put(&mut scene);
        film.put(&mut scene);
        scene.push(1);
        scene
    }
}

pub enum Task {
    File(FileTask),
    #[cfg(target_os = "macos")]
    Scene(Box<SceneTask>),
}

impl FileTask {
    pub fn body(&self) -> Vec<u8> {
        let mut b = Vec::new();
        self.put(&mut b);
        b.push(0);
        b
    }
}

impl Job {
    fn parse(mut b: Vec<u8>) -> Result<Job> {
        let build = u64::from_le_bytes(b.first_chunk().copied().context("仕事の形式が違います")?);
        b.drain(..8);
        Ok(Job { build, body: b })
    }

    /// 中身を読む。版の違うものは断る
    pub fn task(&self) -> Result<Task> {
        ensure!(self.build == build_key(), "Utsuroi の版が違います（描いている Mac と同じ版の blendrt を、手伝う Mac にコピーしてください）");
        // 種類は最後の 1 バイト（場面をコピーせずに書き足せるように）
        let (kind, b) = self.body.split_last().context("仕事の形式が違います")?;
        let mut r = Rd::new(b);
        let t = match kind {
            0 => Task::File(FileTask::get(&mut r)?),
            #[cfg(target_os = "macos")]
            1 => Task::Scene(Box::new(SceneTask {
                scene: crate::host::HostScene::read(&mut r)?,
                window: Wire::get(&mut r)?,
                film: Wire::get(&mut r)?,
            })),
            _ => bail!("仕事の形式が違います"),
        };
        r.end()?;
        Ok(t)
    }
}

// ---------------------------------------------------------------------------
// 番号の配り方
// ---------------------------------------------------------------------------
struct Pool {
    /// まだ配っていない番号（始まり, 数）
    left: Vec<(u32, u32)>,
    /// 描いている Mac ごとの速さ（サンプル/秒。0 番は配る側。まだ分からなければ None）と、描けた数
    rates: Vec<Option<f64>>,
    done: Vec<Arc<AtomicU32>>,
    /// 累積を送り返すのにかかる見込み（秒。0 番は 0）
    back: Vec<f64>,
    /// 番号を渡して、累積がまだ返っていない Mac の数
    waiting: usize,
    sum: Option<Part>,
    refused: HashSet<IpAddr>,
    notes: Vec<Note>,
    /// 今つながっている、手伝う Mac の数と、それぞれの道
    helpers: u32,
    michi: Vec<Michi>,
    /// もう新しい Mac を受け付けない
    closed: bool,
    /// 途中でやめた。手伝う Mac との接続を切る
    cancelled: bool,
}

/// 手伝いの出入りの知らせ
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub text: String,
    /// うまくいかなかった知らせか
    pub bad: bool,
}

/// 配る側が次にすること
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// この番号を描く（始まり, 数）
    Paint(u32, u32),
    /// 手伝う Mac の累積を待っている
    Wait,
    /// 手伝う Mac の分も含めて、全部描けた
    End,
}

impl Pool {
    fn remaining(&self) -> u32 {
        self.left.iter().map(|r| r.1).sum()
    }

    /// who に渡す分を決める。残りを速さの比で分けた分の半分ずつ渡し、終わりに近づくほど細かくする
    fn take(&mut self, who: usize) -> Option<(u32, u32)> {
        let left = self.remaining();
        if left == 0 {
            return None;
        }
        // 手伝う側がこれから 1 つ描いて送り返す間に、ほかの Mac が残りを全部描けるなら渡さない（最後に遅い Mac や送るのを待たない）
        let all: f64 = self.rates.iter().flatten().sum();
        let rest = all - self.rates[who].unwrap_or(0.0);
        let spare = if who > 0 && rest > 0.0 { left as f64 / rest - self.back[who] } else { f64::INFINITY };
        if spare <= self.rates[who].map_or(MIN_SECS, |r| 1.0 / r) {
            return None;
        }
        let n = match self.rates[who] {
            None => FIRST,
            Some(r) => {
                // 送り返す時間の分だけ、手伝う側は早く終える
                let t = (left as f64 / all - self.back[who]) / 2.0;
                ((r * t.max(MIN_SECS).min(spare)).ceil() as u32).min(if who > 0 { (r * spare) as u32 } else { u32::MAX })
            }
        };
        let f = &mut self.left[0];
        let n = n.clamp(1, f.1);
        let got = (f.0, n);
        *f = (f.0 + n, f.1 - n);
        if f.1 == 0 {
            self.left.remove(0);
        }
        Some(got)
    }

    fn learn(&mut self, who: usize, n: u32, secs: f64) {
        let r = n as f64 / secs.max(1e-4);
        let v = &mut self.rates[who];
        *v = Some(v.map_or(r, |o| 0.5 * (o + r)));
    }
}

struct Shared {
    pool: Mutex<Pool>,
    changed: Condvar,
    job: Job,
    key: String,
    /// 累積の大きさの上限（バイト）と、合うはずの印
    max_part: u64,
    want: (u32, u32, u64, u32),
    planes: usize,
    /// 版の違う手伝う Mac へ送る blendrt（段階 118）
    bundle: Option<std::path::PathBuf>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Pool> {
        self.pool.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// 配る側。描いている間だけ待ち受ける
pub struct Host {
    sh: Arc<Shared>,
    pub port: u16,
    accept: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Host {
    /// 途中でやめたら、手伝う Mac との接続も切る。待ち受けをやめるまで待つので、すぐに次の描画を始められる
    fn drop(&mut self) {
        {
            let mut p = self.sh.lock();
            p.cancelled = p.waiting > 0 || p.remaining() > 0;
            p.closed = true;
            p.left.clear();
        }
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
    }
}

impl Host {
    /// 番号 start から spp 個を配り始める。want = (幅, 高さ, 場面の印, 警告の数)、planes は累積の面の数
    pub fn start(port: u16, key: &str, job: Job, start: u32, spp: u32, want: (u32, u32, u64, u32), planes: usize) -> Result<Host> {
        Host::start_with(port, key, job, start, spp, want, planes, crate::update::bundle())
    }

    #[allow(clippy::too_many_arguments)]
    fn start_with(
        port: u16,
        key: &str,
        job: Job,
        start: u32,
        spp: u32,
        want: (u32, u32, u64, u32),
        planes: usize,
        bundle: Option<std::path::PathBuf>,
    ) -> Result<Host> {
        let l = TcpListener::bind(("::", port))
            .or_else(|_| TcpListener::bind(("0.0.0.0", port)))
            .with_context(|| format!("ポート {port} で待ち受けられません（ほかの描画が使っているかもしれません）"))?;
        let port = l.local_addr()?.port();
        l.set_nonblocking(true)?;
        let pool = Pool {
            left: vec![(start, spp)],
            rates: vec![None],
            done: vec![Arc::default()],
            back: vec![0.0],
            waiting: 0,
            sum: None,
            refused: HashSet::new(),
            notes: Vec::new(),
            helpers: 0,
            michi: Vec::new(),
            closed: false,
            cancelled: false,
        };
        let max_part = want.0 as u64 * want.1 as u64 * 16 * planes as u64 + (1 << 20) + PROBE_BYTES as u64;
        let sh = Arc::new(Shared { pool: Mutex::new(pool), changed: Condvar::new(), job, key: key.into(), max_part, want, planes, bundle });
        let s2 = sh.clone();
        let accept = std::thread::spawn(move || {
            while !s2.lock().closed {
                match l.accept() {
                    Ok((s, from)) => {
                        let s3 = s2.clone();
                        std::thread::spawn(move || serve(&s3, s, from.ip()));
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                    Err(_) => std::thread::sleep(Duration::from_millis(500)),
                }
            }
        });
        Ok(Host { sh, port, accept: Some(accept) })
    }

    /// 配る側自身が次に描く分。last は前の分の（数, 秒）。None なら、手伝う Mac の分も含めて全部描けた
    pub fn next(&self, mut last: Option<(u32, f64)>) -> Option<(u32, u32)> {
        loop {
            match self.step(last.take(), Duration::from_secs(1)) {
                Step::Paint(a, n) => return Some((a, n)),
                Step::Wait => {}
                Step::End => return None,
            }
        }
    }

    /// next と同じだが、手伝う Mac を待つのは wait まで（Blender が中止を確かめられるように）
    pub fn step(&self, last: Option<(u32, f64)>, wait: Duration) -> Step {
        let mut p = self.sh.lock();
        if let Some((n, s)) = last {
            p.learn(0, n, s);
        }
        let end = Instant::now() + wait;
        loop {
            if let Some((a, n)) = p.take(0) {
                return Step::Paint(a, n);
            }
            if p.waiting == 0 {
                p.closed = true;
                return Step::End;
            }
            // 手伝う Mac の累積を待つ。切れたら番号が戻ってくるので、また描く
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Step::Wait;
            }
            p = self.sh.changed.wait_timeout(p, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// 今つながっている、手伝う Mac の数
    pub fn helpers(&self) -> u32 {
        self.sh.lock().helpers
    }

    /// 今つながっている、手伝う Mac の道（「Thunderbolt・Wi-Fi」のように、速い順に種類ごとに 1 回）
    pub fn michi(&self) -> String {
        let mut v = self.sh.lock().michi.clone();
        v.sort();
        v.dedup();
        v.iter().map(|m| m.name()).collect::<Vec<_>>().join("・")
    }

    /// 配る側が描けた数を入れ、全部の Mac の合計を返す
    pub fn progress(&self, mine: u32) -> u32 {
        let p = self.sh.lock();
        p.done[0].store(mine, Ordering::Relaxed);
        p.done.iter().map(|d| d.load(Ordering::Relaxed)).sum()
    }

    /// 手伝いの出入りの知らせ（前に取り出した後の分）
    pub fn notes(&self) -> Vec<Note> {
        std::mem::take(&mut self.sh.lock().notes)
    }

    /// 手伝う Mac の累積の和
    pub fn finish(self) -> Option<Part> {
        self.sh.lock().sum.take()
    }
}

/// 手伝う Mac 1 台の相手をする
fn serve(sh: &Shared, mut s: TcpStream, ip: IpAddr) {
    // 名前は累積や失敗の知らせに使うだけなので、アドレスで足りる
    let name = ip.to_canonical().to_string();
    let _ = s.set_nonblocking(false);
    if let Err(e) = setup(&s).and_then(|_| handshake(&mut s, &sh.key, true)) {
        sh.lock().notes.push(Note { text: format!("{name} の接続を断りました: {e:#}"), bad: true });
        return;
    }
    let way = s.local_addr().map_or(Michi::Unknown, |a| michi::of(&a));
    let who = {
        let mut p = sh.lock();
        if p.refused.contains(&ip) || p.remaining() == 0 {
            drop(p);
            let _ = send(&s, DONE, &[]);
            return;
        }
        p.rates.push(None);
        p.done.push(Arc::default());
        p.back.push(0.0);
        p.helpers += 1;
        p.michi.push(way);
        p.notes.push(Note { text: format!("{name} が手伝いに来ました（{}）", way.name()), bad: false });
        p.rates.len() - 1
    };
    let mut granted: Vec<(u32, u32)> = Vec::new();
    let res = serve_loop(sh, &s, who, &mut granted);
    let _ = s.shutdown(Shutdown::Both);
    let mut p = sh.lock();
    p.rates[who] = None;
    p.helpers -= 1;
    if let Some(i) = p.michi.iter().position(|&m| m == way) {
        p.michi.swap_remove(i);
    }
    let n: u32 = granted.iter().map(|r| r.1).sum();
    if !granted.is_empty() {
        p.waiting -= 1;
    }
    match res {
        Ok(true) => p.notes.push(Note { text: format!("{name} の blendrt を、この Mac と同じ版に入れ替えました。つなぎ直して手伝います"), bad: false }),
        Ok(_) if n > 0 => p.notes.push(Note { text: format!("{name}: {n} サンプルを受け取りました"), bad: false }),
        Ok(_) => p.notes.push(Note { text: format!("{name} は用意が間に合いませんでした"), bad: false }),
        Err(_) if p.cancelled || p.closed && n == 0 => {}
        Err(e) => {
            // 渡した番号を戻して、ほかの Mac に描かせる
            p.done[who].store(0, Ordering::Relaxed);
            p.left.extend(granted);
            let again = if n > 0 { format!("（{n} サンプルを描き直します）") } else { String::new() };
            p.notes.push(Note { text: format!("{name} の分は使えません: {e:#}{again}"), bad: true });
        }
    }
    sh.changed.notify_all();
}

/// 戻り値は、描く代わりに新しい版に入れ替わったか
fn serve_loop(sh: &Shared, s: &TcpStream, who: usize, granted: &mut Vec<(u32, u32)>) -> Result<bool> {
    // 大きな場面は細かく分けて送り、途中でやめたらすぐ止める
    send_head(s, JOB, 8 + sh.job.body.len() as u64).and_then(|_| (&*s).write_all(&sh.job.build.to_le_bytes())).context("場面を送れません")?;
    for c in sh.job.body.chunks(16 << 20) {
        ensure!(!sh.lock().cancelled, "描画をやめました");
        (&*s).write_all(c).context("場面を送れません")?;
    }
    let done = sh.lock().done[who].clone();
    let mut last = 0;
    loop {
        let (kind, b, took) = recv_timed(s, sh.max_part)?;
        ensure!(!sh.lock().cancelled, "描画をやめました");
        match kind {
            BEATING if b.len() == 4 => done.store(u32::from_le_bytes(b[..].try_into().unwrap()), Ordering::Relaxed),
            ASK if b.len() == 8 => {
                let secs = f64::from_le_bytes(b[..].try_into().unwrap());
                let got = {
                    let mut p = sh.lock();
                    if last > 0 && secs.is_finite() {
                        p.learn(who, last, secs);
                    }
                    let got = p.take(who);
                    if let Some(r) = got {
                        if granted.is_empty() {
                            p.waiting += 1;
                        }
                        granted.push(r);
                        last = r.1;
                    }
                    got
                };
                match got {
                    Some((a, n)) => send(s, GRANT, &[&a.to_le_bytes(), &n.to_le_bytes()])?,
                    None => {
                        send(s, DONE, &[])?;
                        if granted.is_empty() {
                            return Ok(false);
                        }
                    }
                }
            }
            PROBE => {
                // 重みと補助の面はたいてい 1 つの値になるので、送るのは 1 画素に 9 成分ほど。ほかの面は 3 成分ずつ
                let (w, h, ..) = sh.want;
                let t = took * (w as f64 * h as f64 * (36.0 + 12.0 * (sh.planes - 4) as f64)) / b.len().max(1) as f64;
                sh.lock().back[who] = t * 1.2 + 0.05;
            }
            SUM => {
                let (w, h, key, warn) = sh.want;
                let part = Part::unpack(&b, w, h)?;
                ensure!((part.width, part.height, part.key) == (w, h, key), "場面か設定が合いません");
                ensure!(part.warnings == warn && part.planes.len() == sh.planes, "場面を読んだ結果が違います（警告かパスの数）");
                let mut want = granted.clone();
                crate::part::join(&mut want);
                ensure!(part.ranges == want, "描いた番号が、渡した番号と違います");
                let mut p = sh.lock();
                match &mut p.sum {
                    Some(x) => x.add(&part)?,
                    None => p.sum = Some(part),
                }
                return Ok(false);
            }
            WANT if granted.is_empty() => {
                // 読めないときも空で返し、手伝う側に断らせる
                let b = sh.bundle.as_ref().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
                send(s, NEW, &[&b]).context("新しい版を送れません")?;
            }
            READY if granted.is_empty() => return Ok(true),
            FAIL => {
                sh.lock().refused.insert(ip_of(s)?);
                bail!("{}", String::from_utf8_lossy(&b[..b.len().min(1000)]));
            }
            _ => bail!("分からない知らせです"),
        }
    }
}

fn ip_of(s: &TcpStream) -> Result<IpAddr> {
    Ok(s.peer_addr()?.ip())
}

// ---------------------------------------------------------------------------
// 手伝う側
// ---------------------------------------------------------------------------
/// 手伝う側の描き手
pub trait Painter {
    /// start 番から n 個を足す。描けた数の合計を done に入れていく
    fn paint(&mut self, start: u32, n: u32, done: &AtomicU32) -> Result<()>;
    fn part(&self) -> Part;
}

pub enum Worked {
    /// 相手がまだ描き始めていない
    NoHost,
    /// 配る分が残っていなかった
    Nothing,
    /// 描いた数
    Done(u32),
    /// 描いている Mac と同じ版に入れ替えた。動かし直す（段階 118）
    Updated,
}

/// 版が違うとき: 描いている Mac の版をもらって install に渡す。だめなら理由を伝えて断る
fn renew(s: &TcpStream, build: u64, install: impl FnOnce(&[u8], u64) -> Result<()>) -> Result<Worked> {
    static TRIED: Mutex<(u64, u32)> = Mutex::new((0, 0));
    let n = {
        let mut t = TRIED.lock().unwrap_or_else(|e| e.into_inner());
        *t = if t.0 == build { (build, t.1 + 1) } else { (build, 1) };
        t.1
    };
    let res = (|| {
        ensure!(n <= TRIES, "Utsuroi の版が違います（自動の入れ替えは {TRIES} 回うまくいかなかったので、やめています）");
        send(s, WANT, &[])?;
        let (kind, b) = recv(s, NEW_MAX)?;
        ensure!(kind == NEW, "分からない知らせです");
        ensure!(!b.is_empty(), "Utsuroi の版が違います（描いている Mac に、送れる blendrt がありません。addon/tetsudai.sh で用意してください）");
        install(&b, build).context("新しい版に入れ替えられません")
    })();
    if let Err(e) = res {
        let _ = send(s, FAIL, &[format!("{e:#}").as_bytes()]);
        return Err(e);
    }
    let _ = send(s, READY, &[]);
    Ok(Worked::Updated)
}

/// 描いている Mac へ、速い道から順につなぐ。断られたら、相手はいるがまだ描いていないので、ほかの道は試さずに戻る。
/// 続けて試すと、断られるのに 1 つ 0.2〜1 秒かかる間に描画が始まって、遅い道につながってしまう
fn reach(addrs: &[std::net::SocketAddr]) -> Option<TcpStream> {
    for a in michi::sort(addrs) {
        match TcpStream::connect_timeout(&a, Duration::from_secs(2)) {
            Ok(s) => return Some(s),
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => return None,
            Err(_) => {}
        }
    }
    None
}

/// 1 つの絵を手伝う。相手が待ち受けていなければすぐ戻る。速い道から順につなぐ。版が違えば、もらった blendrt を install に渡す
pub fn work<P: Painter>(
    addrs: &[std::net::SocketAddr],
    key: &str,
    install: impl FnOnce(&[u8], u64) -> Result<()>,
    load: impl FnOnce(Job, Michi) -> Result<P>,
) -> Result<Worked> {
    let Some(mut s) = reach(addrs) else {
        return Ok(Worked::NoHost);
    };
    let way = michi::of(&s.local_addr()?);
    setup(&s)?;
    handshake(&mut s, key, false)?;
    let (kind, b) = recv(&s, u64::MAX)?;
    if kind == DONE {
        return Ok(Worked::Nothing);
    }
    ensure!(kind == JOB, "分からない知らせです");
    let job = Job::parse(b)?;
    if job.build != build_key() {
        return renew(&s, job.build, install);
    }
    // 生きている合図は別のスレッドから送る。知らせが混ざらないよう、送るときは鍵を取る
    let out = Mutex::new(s.try_clone()?);
    let put = |k: u8, b: &[&[u8]]| send(&out.lock().unwrap_or_else(|e| e.into_inner()), k, b);
    let (done, stop) = (AtomicU32::new(0), AtomicBool::new(false));
    std::thread::scope(|sc| {
        let beat = sc.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                if put(BEATING, &[&done.load(Ordering::Relaxed).to_le_bytes()]).is_err() {
                    // 相手がいなくなった（描画をやめたなど）。描きかけの分もやめる
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
                std::thread::park_timeout(BEAT);
            }
        });
        let res = (|| {
            put(PROBE, &[&vec![0x5a; PROBE_BYTES]])?;
            let mut p = match load(job, way) {
                Ok(p) => p,
                Err(e) => {
                    let _ = put(FAIL, &[format!("{e:#}").as_bytes()]);
                    return Err(e);
                }
            };
            let (mut total, mut secs) = (0u32, 0f64);
            loop {
                put(ASK, &[&secs.to_le_bytes()])?;
                let (kind, b) = recv(&s, 64)?;
                match kind {
                    GRANT if b.len() == 8 => {
                        let (a, n) = (u32::from_le_bytes(b[..4].try_into().unwrap()), u32::from_le_bytes(b[4..].try_into().unwrap()));
                        let t = Instant::now();
                        for i in (0..n).step_by(PIECE as usize) {
                            ensure!(!stop.load(Ordering::Relaxed), "描いている Mac が、途中でやめました");
                            if let Err(e) = p.paint(a + i, PIECE.min(n - i), &done) {
                                let _ = put(FAIL, &[format!("{e:#}").as_bytes()]);
                                return Err(e);
                            }
                        }
                        secs = t.elapsed().as_secs_f64();
                        total += n;
                    }
                    DONE if total == 0 => return Ok(Worked::Nothing),
                    DONE => {
                        put(SUM, &[&p.part().pack()])?;
                        // 相手が受け取って閉じるまで待つ
                        let _ = (&s).read(&mut [0u8; 1]);
                        return Ok(Worked::Done(total));
                    }
                    _ => bail!("分からない知らせです"),
                }
            }
        })();
        stop.store(true, Ordering::Relaxed);
        beat.thread().unpark();
        res
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(left: u32, rates: Vec<Option<f64>>, back: Vec<f64>) -> Pool {
        Pool {
            left: vec![(0, left)],
            done: rates.iter().map(|_| Arc::default()).collect(),
            rates,
            back,
            waiting: 0,
            sum: None,
            refused: HashSet::new(),
            notes: Vec::new(),
            helpers: 0,
            michi: Vec::new(),
            closed: false,
            cancelled: false,
        }
    }

    #[test]
    fn take_allows_for_sending_back() {
        // 配る側だけで 2 秒で終わる: 送り返しに 3 秒かかる相手には渡さず、0.5 秒なら渡すが、送り終わるのは 2 秒より前
        assert_eq!(pool(200, vec![Some(100.0), Some(50.0)], vec![0.0, 3.0]).take(1), None);
        assert_eq!(pool(200, vec![Some(100.0), None], vec![0.0, 3.0]).take(1), None);
        let (_, n) = pool(200, vec![Some(100.0), Some(50.0)], vec![0.0, 0.5]).take(1).unwrap();
        assert!(n > 0 && n as f64 / 50.0 + 0.5 < 2.0);
        // 配る側はいつでももらえる
        assert_eq!(pool(1, vec![Some(0.01), Some(50.0)], vec![0.0, 0.5]).take(0), Some((0, 1)));
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|v| format!("{v:02x}")).collect()
    }

    #[test]
    fn sha256_and_hmac_vectors() {
        // FIPS 180-4 と RFC 4231（2 番）の値
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(hex(&hmac(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }

    /// 番号の和を描くだけの描き手。fail_after 回目で切れる
    struct Fake {
        p: Part,
        ms: u64,
        fail_after: usize,
    }

    impl Fake {
        fn new(ms: u64, fail_after: usize) -> Fake {
            Fake { p: Part { width: 2, height: 1, key: 9, warnings: 0, ranges: vec![], planes: vec![vec![[0.0; 4]; 2]; 4] }, ms, fail_after }
        }
    }

    impl Painter for Fake {
        fn paint(&mut self, start: u32, n: u32, done: &AtomicU32) -> Result<()> {
            ensure!(self.fail_after > 0, "わざと失敗");
            self.fail_after -= 1;
            std::thread::sleep(Duration::from_millis(self.ms * n as u64));
            for pl in &mut self.p.planes {
                for v in pl {
                    v[0] += (start..start + n).map(|i| i as f32).sum::<f32>();
                    v[3] += n as f32;
                }
            }
            self.p.ranges.push((start, n));
            crate::part::join(&mut self.p.ranges);
            done.fetch_add(n, Ordering::Relaxed);
            Ok(())
        }
        fn part(&self) -> Part {
            self.p.clone()
        }
    }

    fn job() -> Job {
        Job { build: build_key(), body: vec![1, 2, 3] }
    }

    /// 配る側（1 つ ms ミリ秒）と手伝う側（1 つあたりのミリ秒, 切れるまでの回数）を動かし、和と、手伝った数を返す
    fn run(ms: u64, workers: &[(u64, usize)], key: &str) -> (Part, u32) {
        let h = Host::start(0, "himitsu", job(), 10, 300, (2, 1, 9, 0), 4).unwrap();
        let addr = [std::net::SocketAddr::from(([127, 0, 0, 1], h.port))];
        let ts: Vec<_> = workers
            .iter()
            .map(|&(ms, f)| {
                let key = key.to_string();
                std::thread::spawn(move || {
                    let r = work(&addr, &key, |_, _| panic!(), |j, _| {
                        assert_eq!(j, job());
                        Ok(Fake::new(ms, f))
                    });
                    if let Ok(Worked::Done(n)) = r { n } else { 0 }
                })
            })
            .collect();
        let mut me = Fake::new(ms, usize::MAX);
        let d = AtomicU32::new(0);
        let mut last = None;
        while let Some((a, n)) = h.next(last) {
            let t = Instant::now();
            me.paint(a, n, &d).unwrap();
            last = Some((n, t.elapsed().as_secs_f64()));
        }
        let mut sum = me.p;
        if let Some(p) = h.finish() {
            sum.add(&p).unwrap();
        }
        (sum, ts.into_iter().map(|t| t.join().unwrap()).sum())
    }

    fn check(p: &Part) {
        assert_eq!(p.ranges, [(10, 300)]);
        assert_eq!(p.planes[0][0], [(10..310).sum::<u32>() as f32, 0.0, 0.0, 300.0]);
    }

    #[test]
    fn shares_work() {
        let (p, n) = run(8, &[(8, usize::MAX), (24, usize::MAX)], "himitsu");
        check(&p);
        assert!(n > 60, "手伝った数 {n}");
    }

    #[test]
    fn stops_midway() {
        // 描いている途中でやめると、手伝う側も描き終える前にやめ、同じポートですぐ次を始められる
        let h = Host::start(0, "himitsu", job(), 0, 4000, (2, 1, 9, 0), 4).unwrap();
        let port = h.port;
        let addr = [std::net::SocketAddr::from(([127, 0, 0, 1], port))];
        let t = std::thread::spawn(move || work(&addr, "himitsu", |_, _| panic!(), |_, _| Ok(Fake::new(5, usize::MAX))).is_err());
        let mut last = None;
        for _ in 0..3 {
            let Step::Paint(_, n) = h.step(last, Duration::ZERO) else { panic!() };
            let n = n.min(40);
            std::thread::sleep(Duration::from_millis(5 * n as u64));
            last = Some((n, 0.005 * n as f64));
        }
        assert_eq!(h.helpers(), 1);
        assert_eq!(h.michi(), "この Mac の中");
        drop(h);
        let t0 = Instant::now();
        Host::start(port, "himitsu", job(), 0, 1, (2, 1, 9, 0), 4).unwrap();
        assert!(t.join().unwrap());
        assert!(t0.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn refused_route_ends_the_round() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let open = l.local_addr().unwrap();
        // だれも待ち受けていない番号
        let shut = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(reach(&[shut, open]).is_none());
        assert!(reach(&[open, shut]).is_some());
        assert!(reach(&[]).is_none());
    }

    #[test]
    fn file_task_round_trip() {
        let f = FileTask {
            args: vec!["--time".into(), "1.5".into()],
            blend: vec![1, 2, 3],
            files: vec![("//a.png".into(), Some(vec![4])), ("b".into(), None)],
        };
        let j = Job { build: build_key(), body: f.body() };
        let Ok(Task::File(g)) = j.task() else { panic!() };
        assert_eq!(f, g);
        assert!(Job { build: 5, ..j }.task().is_err());
    }

    #[test]
    fn sends_new_version() {
        // 版の違う手伝う Mac は、描く代わりに blendrt をもらう。用意がないときと、入れ替えられないときは断る
        let f = std::env::temp_dir().join(format!("blendrt-share-{}", std::process::id()));
        std::fs::write(&f, b"atarashii").unwrap();
        for (build, bundle, ok) in [(1, Some(f.clone()), true), (2, None, false), (3, Some(f.clone()), false)] {
            let j = Job { build, body: vec![1; 100_000] };
            let h = Host::start_with(0, "himitsu", j, 0, 100, (2, 1, 9, 0), 4, bundle).unwrap();
            let addr = [std::net::SocketAddr::from(([127, 0, 0, 1], h.port))];
            let r = work(
                &addr,
                "himitsu",
                |b, k| {
                    assert_eq!((b, k), (&b"atarashii"[..], build));
                    ensure!(ok, "わざと失敗");
                    Ok(())
                },
                |_, _| -> Result<Fake> { panic!() },
            );
            assert_eq!(matches!(r, Ok(Worked::Updated)), ok);
            while h.helpers() > 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
            let n = h.notes();
            assert_eq!(n.last().unwrap().bad, !ok, "{n:?}");
            // 断った Mac にはもう配らず、入れ替わった Mac はつなぎ直せる
            assert_eq!(h.sh.lock().refused.is_empty(), ok);
        }
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn failed_worker_is_redone() {
        let (p, _) = run(4, &[(4, 2)], "himitsu");
        check(&p);
    }

    #[test]
    fn wrong_key_is_refused() {
        let (p, n) = run(1, &[(1, usize::MAX)], "chigau");
        check(&p);
        assert_eq!(n, 0);
    }
}
