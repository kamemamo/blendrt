//! 何台かの Mac でサンプルを分けて描く（段階 86）: 配る側（Host）と、手伝う側（work）。
//!
//! 手伝う Mac が、描いている Mac へつなぎに行く。合言葉をお互いに確かめてから、場面を受け取り、サンプルの番号を少しずつもらって
//! 描き、最後に累積（part::Part）を 1 回だけ返す。途中で切れた Mac に渡した番号は、ほかの Mac が描き直す。
//! 通信は暗号にしないので、家の中のネットワークや Thunderbolt の直結で使う。
use crate::part::Part;
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const PORT: u16 = 47600;
const HELLO: &[u8; 8] = b"UTSUSHR2";
/// これだけ何も届かなければ、切れたとみなす（手伝う側は 1 秒ごとに合図を送る）
const TIMEOUT: Duration = Duration::from_secs(15);
const BEAT: Duration = Duration::from_secs(1);
/// 速さがまだ分からない Mac に最初に渡す数
const FIRST: u32 = 4;
/// 1 回に渡す分の、短いほうの限り（秒）
const MIN_SECS: f64 = 0.25;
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

/// 相手が合言葉を知っているかを、お互いに確かめる
fn handshake(s: &mut TcpStream, key: &str, host: bool) -> Result<()> {
    let mine = random::<32>()?;
    s.write_all(HELLO)?;
    s.write_all(&mine)?;
    let (mut hello, mut theirs) = ([0u8; 8], [0u8; 32]);
    s.read_exact(&mut hello)?;
    s.read_exact(&mut theirs)?;
    ensure!(&hello == HELLO, "Utsuroi ではない相手です");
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
fn send(mut s: &TcpStream, kind: u8, body: &[&[u8]]) -> std::io::Result<()> {
    let mut h = [0u8; 9];
    h[0] = kind;
    h[1..].copy_from_slice(&(body.iter().map(|b| b.len() as u64).sum::<u64>()).to_le_bytes());
    s.write_all(&h)?;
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

/// 描く仕事: 場面のファイルと、絵を決める引数
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    /// 実行ファイルの印（違う版で描いたものを混ぜない）
    pub exe: u64,
    pub args: Vec<String>,
    pub blend: Vec<u8>,
}

impl Job {
    fn parse(mut b: Vec<u8>) -> Result<Job> {
        let mut at = 0;
        let mut u64s = |b: &[u8]| -> Result<u64> {
            let v = b.get(at..at + 8).context("仕事の形式が違います")?;
            at += 8;
            Ok(u64::from_le_bytes(v.try_into().unwrap()))
        };
        let (exe, n) = (u64s(&b)?, u64s(&b)? as usize);
        let end = 16usize.checked_add(n).filter(|&e| e <= b.len()).context("仕事の形式が違います")?;
        let t = std::str::from_utf8(&b[16..end])?;
        let args = if t.is_empty() { Vec::new() } else { t.split('\0').map(String::from).collect() };
        b.drain(..end);
        Ok(Job { exe, args, blend: b })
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
    notes: Vec<String>,
    closed: bool,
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
}

impl Host {
    /// 番号 start から spp 個を配り始める。want = (幅, 高さ, 場面の印, 警告の数)
    pub fn start(port: u16, key: &str, job: Job, start: u32, spp: u32, want: (u32, u32, u64, u32)) -> Result<Host> {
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
            closed: false,
        };
        let max_part = want.0 as u64 * want.1 as u64 * 16 * 5 + (1 << 20) + PROBE_BYTES as u64;
        let sh = Arc::new(Shared { pool: Mutex::new(pool), changed: Condvar::new(), job, key: key.into(), max_part, want });
        let s2 = sh.clone();
        std::thread::spawn(move || {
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
        Ok(Host { sh, port })
    }

    /// 配る側自身が次に描く分。last は前の分の（数, 秒）。None なら、手伝う Mac の分も含めて全部描けた
    pub fn next(&self, last: Option<(u32, f64)>) -> Option<(u32, u32)> {
        let mut p = self.sh.lock();
        if let Some((n, s)) = last {
            p.learn(0, n, s);
        }
        loop {
            if let Some(r) = p.take(0) {
                return Some(r);
            }
            if p.waiting == 0 {
                p.closed = true;
                return None;
            }
            // 手伝う Mac の累積を待つ。切れたら番号が戻ってくるので、また描く
            p = self.sh.changed.wait(p).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// 配る側が描けた数を入れ、全部の Mac の合計を返す
    pub fn progress(&self, mine: u32) -> u32 {
        let p = self.sh.lock();
        p.done[0].store(mine, Ordering::Relaxed);
        p.done.iter().map(|d| d.load(Ordering::Relaxed)).sum()
    }

    /// 手伝いの出入りの知らせ（前に取り出した後の分）
    pub fn notes(&self) -> Vec<String> {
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
    let note = |t: String| sh.lock().notes.push(t);
    let _ = s.set_nonblocking(false);
    if let Err(e) = setup(&s).and_then(|_| handshake(&mut s, &sh.key, true)) {
        note(format!("{name} の接続を断りました: {e:#}"));
        return;
    }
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
        p.notes.push(format!("{name} が手伝いに来ました"));
        p.rates.len() - 1
    };
    let mut granted: Vec<(u32, u32)> = Vec::new();
    let res = serve_loop(sh, &s, who, &mut granted);
    let _ = s.shutdown(Shutdown::Both);
    let mut p = sh.lock();
    p.rates[who] = None;
    let n: u32 = granted.iter().map(|r| r.1).sum();
    if !granted.is_empty() {
        p.waiting -= 1;
    }
    match res {
        Ok(()) if n > 0 => p.notes.push(format!("{name}: {n} サンプルを受け取りました")),
        Ok(()) => p.notes.push(format!("{name} は用意が間に合いませんでした")),
        Err(e) => {
            // 渡した番号を戻して、ほかの Mac に描かせる
            p.done[who].store(0, Ordering::Relaxed);
            p.left.extend(granted);
            p.notes.push(format!("{name} の分は使えません: {e:#}{}", if n > 0 { format!("（{n} サンプルを描き直します）") } else { String::new() }));
        }
    }
    sh.changed.notify_all();
}

fn serve_loop(sh: &Shared, s: &TcpStream, who: usize, granted: &mut Vec<(u32, u32)>) -> Result<()> {
    let args = sh.job.args.join("\0");
    send(s, JOB, &[&sh.job.exe.to_le_bytes(), &(args.len() as u64).to_le_bytes(), args.as_bytes(), &sh.job.blend]).context("場面を送れません")?;
    let done = sh.lock().done[who].clone();
    let mut last = 0;
    loop {
        let (kind, b, took) = recv_timed(s, sh.max_part)?;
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
                            return Ok(());
                        }
                    }
                }
            }
            PROBE => {
                // 重みと補助の面はたいてい 1 つの値になるので、送るのは 1 画素に 9 成分ほど
                let (w, h, ..) = sh.want;
                let t = took * (w as f64 * h as f64 * 36.0) / b.len().max(1) as f64;
                sh.lock().back[who] = t * 1.2 + 0.05;
            }
            SUM => {
                let (w, h, key, warn) = sh.want;
                let part = Part::unpack(&b, w, h)?;
                ensure!((part.width, part.height, part.key) == (w, h, key), "場面か設定が合いません");
                ensure!(part.warnings == warn, "場面の警告の数が違います（画像を .blend に埋め込んでください）");
                let mut want = granted.clone();
                crate::part::join(&mut want);
                ensure!(part.ranges == want, "描いた番号が、渡した番号と違います");
                let mut p = sh.lock();
                match &mut p.sum {
                    Some(x) => x.add(&part)?,
                    None => p.sum = Some(part),
                }
                return Ok(());
            }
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
}

/// 1 つの絵を手伝う。相手が待ち受けていなければすぐ戻る
pub fn work<P: Painter>(addrs: &[std::net::SocketAddr], key: &str, load: impl FnOnce(Job) -> Result<P>) -> Result<Worked> {
    let Some(mut s) = addrs.iter().find_map(|a| TcpStream::connect_timeout(a, Duration::from_secs(2)).ok()) else {
        return Ok(Worked::NoHost);
    };
    setup(&s)?;
    handshake(&mut s, key, false)?;
    let (kind, b) = recv(&s, u64::MAX)?;
    if kind == DONE {
        return Ok(Worked::Nothing);
    }
    ensure!(kind == JOB, "分からない知らせです");
    let job = Job::parse(b)?;
    // 生きている合図は別のスレッドから送る。知らせが混ざらないよう、送るときは鍵を取る
    let out = Mutex::new(s.try_clone()?);
    let put = |k: u8, b: &[&[u8]]| send(&out.lock().unwrap_or_else(|e| e.into_inner()), k, b);
    let (done, stop) = (AtomicU32::new(0), AtomicBool::new(false));
    std::thread::scope(|sc| {
        let beat = sc.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                if put(BEATING, &[&done.load(Ordering::Relaxed).to_le_bytes()]).is_err() {
                    break;
                }
                std::thread::park_timeout(BEAT);
            }
        });
        let res = (|| {
            put(PROBE, &[&vec![0x5a; PROBE_BYTES]])?;
            let mut p = match load(job) {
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
                        if let Err(e) = p.paint(a, n, &done) {
                            let _ = put(FAIL, &[format!("{e:#}").as_bytes()]);
                            return Err(e);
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
            closed: false,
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
        Job { exe: 5, args: vec!["--time".into(), "1.5".into()], blend: vec![1, 2, 3] }
    }

    /// 配る側（1 つ ms ミリ秒）と手伝う側（1 つあたりのミリ秒, 切れるまでの回数）を動かし、和と、手伝った数を返す
    fn run(ms: u64, workers: &[(u64, usize)], key: &str) -> (Part, u32) {
        let h = Host::start(0, "himitsu", job(), 10, 300, (2, 1, 9, 0)).unwrap();
        let addr = [std::net::SocketAddr::from(([127, 0, 0, 1], h.port))];
        let ts: Vec<_> = workers
            .iter()
            .map(|&(ms, f)| {
                let key = key.to_string();
                std::thread::spawn(move || {
                    let r = work(&addr, &key, |j| {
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
