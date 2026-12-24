//! Radiance Cascades を 2 次元で試す（調査用。レンダラー本体からは使わない）。
//!
//! 512x512 の升目に、光る升と遮る升を置き、すべての升に届く光（向きの平均）を 3 つの方法で求めて比べる。
//!   正解: 升ごとに 1024 本の光線を端まで追う
//!   MC:   升ごとに乱数の向きへ n 本
//!   RC:   段 i は間隔 2^i 升の点から 4·4^i 本を [L(4^i-1)/3, L(4^(i+1)-1)/3) だけ追い、遠い段から順に重ねる
//! 光線の進め方は 3 つとも同じなので、差は方法の差だけになる。
//!
//! 全部で 5 分ほどかかる（ほとんどは正解と MC の時間）。
//! 使い方: rustc -O --edition 2024 examples/radiance_cascades.rs -o <出力> && <出力> <絵を書くフォルダー>
use std::{f32::consts::TAU, io::Write, time::Instant};

const N: usize = 512;
const LEVELS: usize = 5;
const L0: f32 = 2.2;
const STEP: f32 = 0.5;
type V3 = [f32; 3];

/// 升の中身。負の値は「何もない」。光らない壁は [0, 0, 0]。
type Map = Vec<V3>;
const AIR: V3 = [-1.0, 0.0, 0.0];

/// from から to まで進む。当たれば (光, 0)、当たらなければ (0, 1)。
fn march(m: &Map, from: [f32; 2], to: [f32; 2]) -> (V3, f32) {
    let d = [to[0] - from[0], to[1] - from[1]];
    let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
    let n = (len / STEP).ceil().max(1.0) as usize;
    let s = [d[0] / n as f32, d[1] / n as f32];
    let mut p = [from[0] + 0.5 * s[0], from[1] + 0.5 * s[1]];
    for _ in 0..n {
        if p[0] >= 0.0 && p[1] >= 0.0 && p[0] < N as f32 && p[1] < N as f32 {
            let c = m[p[1] as usize * N + p[0] as usize];
            if c[0] >= 0.0 {
                return (c, 0.0);
            }
        } else if (p[0] < 0.0 && s[0] <= 0.0) || (p[1] < 0.0 && s[1] <= 0.0) || (p[0] >= N as f32 && s[0] >= 0.0) || (p[1] >= N as f32 && s[1] >= 0.0) {
            return ([0.0; 3], 1.0);
        }
        p[0] += s[0];
        p[1] += s[1];
    }
    ([0.0; 3], 1.0)
}

fn dir(k: usize, n: usize) -> [f32; 2] {
    let a = (k as f32 + 0.5) / n as f32 * TAU;
    [a.cos(), a.sin()]
}
fn at(p: [f32; 2], d: [f32; 2], t: f32) -> [f32; 2] {
    [p[0] + d[0] * t, p[1] + d[1] * t]
}

/// 行ごとにスレッドへ配って埋める。
fn rows(out: &mut [V3], width: usize, f: impl Fn(usize, &mut [V3]) + Sync) {
    let th = std::thread::available_parallelism().unwrap().get();
    let queue = std::sync::Mutex::new(out.chunks_mut(width).enumerate());
    std::thread::scope(|s| {
        for _ in 0..th {
            s.spawn(|| {
                loop {
                    let next = queue.lock().unwrap().next();
                    let Some((y, row)) = next else { break };
                    f(y, row)
                }
            });
        }
    });
}

fn reference(m: &Map, n: usize) -> Map {
    let mut out = vec![[0.0; 3]; N * N];
    rows(&mut out, N, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let p = [x as f32 + 0.5, y as f32 + 0.5];
            for k in 0..n {
                let c = march(m, p, at(p, dir(k, n), 750.0)).0;
                (0..3).for_each(|i| o[i] += c[i] / n as f32);
            }
        }
    });
    out
}

fn monte_carlo(m: &Map, n: usize, seed: u64) -> Map {
    let mut out = vec![[0.0; 3]; N * N];
    rows(&mut out, N, |y, row| {
        let mut r = (y as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seed;
        for (x, o) in row.iter_mut().enumerate() {
            let p = [x as f32 + 0.5, y as f32 + 0.5];
            for _ in 0..n {
                let a = rnd(&mut r) * TAU;
                let c = march(m, p, at(p, [a.cos(), a.sin()], 750.0)).0;
                (0..3).for_each(|i| o[i] += c[i] / n as f32);
            }
        }
    });
    out
}
fn rnd(r: &mut u64) -> f32 {
    *r ^= *r << 13;
    *r ^= *r >> 7;
    *r ^= *r << 17;
    (*r >> 40) as f32 / (1u64 << 24) as f32
}

/// fix: 上の段の 4 つの点それぞれへ向けて光線をつなぐ（bilinear fix、光線は 4 倍）。
fn cascades(m: &Map, levels: usize, fix: bool) -> Map {
    let start = |i: usize| L0 * (4f32.powi(i as i32) - 1.0) / 3.0;
    // upper[(y * w + x) * 向き + k]: 1 つ上の段の、下の段の向きごとに 4 本ずつ平均した光
    let mut upper: Map = vec![];
    for i in (0..levels).rev() {
        let (sp, nd, w) = (1usize << i, 4usize << (2 * i), N >> i);
        let (usp, uw) = ((sp * 2) as f32, w / 2);
        let store = if i == 0 { 1 } else { nd / 4 };
        let top = i == levels - 1;
        let mut cur = vec![[0.0; 3]; w * w * store];
        let up = &upper;
        rows(&mut cur, w * store, |y, row| {
            for x in 0..w {
                let p = [(x as f32 + 0.5) * sp as f32, (y as f32 + 0.5) * sp as f32];
                let g = [p[0] / usp - 0.5, p[1] / usp - 0.5];
                let (gx, gy) = (g[0].floor(), g[1].floor());
                let (fx, fy) = (g[0] - gx, g[1] - gy);
                // 4 つの上の点: (番号, 位置, 重み)
                let near = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(a, b)| {
                    let c = |v: f32, o: i32| (v as i32 + o).clamp(0, uw as i32 - 1) as usize;
                    let (cx, cy) = (c(gx, a), c(gy, b));
                    let wt = if a == 1 { fx } else { 1.0 - fx } * if b == 1 { fy } else { 1.0 - fy };
                    (cy * uw + cx, [(cx as f32 + 0.5) * usp, (cy as f32 + 0.5) * usp], wt)
                });
                for k in 0..nd {
                    let d = dir(k, nd);
                    let (a, b) = (start(i), start(i + 1));
                    let mut c = [0.0; 3];
                    if fix && !top {
                        for (id, q, wt) in near {
                            let (l, t) = march(m, at(p, d, a), at(q, d, b));
                            let u = up[id * nd + k];
                            (0..3).for_each(|j| c[j] += wt * (l[j] + t * u[j]));
                        }
                    } else {
                        let (l, t) = march(m, at(p, d, a), at(p, d, b));
                        c = l;
                        if t > 0.0 && !top {
                            for (id, _, wt) in near {
                                let u = up[id * nd + k];
                                (0..3).for_each(|j| c[j] += wt * u[j]);
                            }
                        }
                    }
                    let o = &mut row[x * store + if i == 0 { 0 } else { k / 4 }];
                    (0..3).for_each(|j| o[j] += c[j] * 0.25);
                }
            }
        });
        upper = cur;
    }
    upper
}

fn disc(m: &mut Map, cx: f32, cy: f32, r: f32, c: V3) {
    for y in 0..N {
        for x in 0..N {
            if (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) <= r {
                m[y * N + x] = c;
            }
        }
    }
}
fn rect(m: &mut Map, x0: usize, y0: usize, x1: usize, y1: usize, c: V3) {
    for y in y0..y1 {
        m[y * N + x0..y * N + x1].fill(c);
    }
}

fn scene(name: &str) -> Map {
    let mut m = vec![AIR; N * N];
    match name {
        // 大きな色つきの光源と壁
        "ookii" => {
            disc(&mut m, 110.0, 120.0, 26.0, [6.0, 1.6, 0.5]);
            disc(&mut m, 410.0, 150.0, 22.0, [0.5, 1.8, 6.0]);
            disc(&mut m, 270.0, 430.0, 18.0, [1.0, 5.0, 1.4]);
            rect(&mut m, 190, 170, 200, 300, [0.0; 3]);
            rect(&mut m, 300, 240, 390, 250, [0.0; 3]);
            disc(&mut m, 130.0, 360.0, 24.0, [0.0; 3]);
        }
        // 遠くの小さな灯と細い格子（書院の夜に近い条件）
        "chiisai" => {
            disc(&mut m, 40.5, 256.5, 2.0, [120.0, 70.0, 30.0]);
            for i in 0..12 {
                rect(&mut m, 200, 40 + i * 38, 202, 40 + i * 38 + 19, [0.0; 3]);
            }
        }
        _ => unreachable!(),
    }
    m
}
/// 1 升の光を n 個ばらまく。明るさの合計は n によらず同じ。
fn many(n: usize) -> Map {
    let mut m = vec![AIR; N * N];
    let mut r = 88172645463325252;
    for _ in 0..n {
        let (x, y) = ((rnd(&mut r) * N as f32) as usize, (rnd(&mut r) * N as f32) as usize);
        let k = 4000.0 / n as f32;
        m[y * N + x] = [k * (0.3 + rnd(&mut r)), k * (0.3 + rnd(&mut r)), k * (0.3 + rnd(&mut r))];
    }
    m
}

/// 何もない升だけで、|差| の平均 / 正解の平均 と、明るさの合計の比。
fn error(m: &Map, a: &Map, r: &Map) -> (f64, f64) {
    let (mut e, mut s, mut t) = (0.0, 0.0, 0.0);
    for i in (0..N * N).filter(|&i| m[i][0] < 0.0) {
        for j in 0..3 {
            e += (a[i][j] - r[i][j]).abs() as f64;
            s += r[i][j] as f64;
            t += a[i][j] as f64;
        }
    }
    (e / s, t / s)
}
fn save(dir: &str, name: &str, a: &Map) {
    let mut f = std::io::BufWriter::new(std::fs::File::create(format!("{dir}/{name}.f32")).unwrap());
    a.iter().flatten().for_each(|v| f.write_all(&v.to_le_bytes()).unwrap());
}
fn timed(f: impl Fn() -> Map) -> (Map, f64) {
    let out = f();
    // 3 回のうち一番速いもの
    let t = (0..3).map(|_| { let t = Instant::now(); std::hint::black_box(f()); t.elapsed().as_secs_f64() * 1e3 }).fold(f64::MAX, f64::min);
    (out, t)
}

fn main() {
    let out = std::env::args().nth(1).expect("絵を書くフォルダー");
    for name in ["ookii", "chiisai"] {
        let m = scene(name);
        let t = Instant::now();
        let r = reference(&m, 1024);
        println!("\n{name}: 正解 1024 本 {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
        save(&out, &format!("{name}_ref"), &r);
        // 正解そのものの粗さ（向きの数を 4 倍にして比べる）
        let e = error(&m, &r, &reference(&m, 4096));
        println!("  1024 本と 4096 本の差 {:.2}%", e.0 * 100.0);
        let runs: [(&str, Box<dyn Fn() -> Map>); 6] = [
            ("rc", Box::new(|| cascades(&m, LEVELS, false))),
            ("rcfix", Box::new(|| cascades(&m, LEVELS, true))),
            ("mc8", Box::new(|| monte_carlo(&m, 8, 1))),
            ("mc32", Box::new(|| monte_carlo(&m, 32, 1))),
            ("mc128", Box::new(|| monte_carlo(&m, 128, 1))),
            ("mc512", Box::new(|| monte_carlo(&m, 512, 1))),
        ];
        for (k, f) in runs {
            let (a, ms) = timed(f);
            let e = error(&m, &a, &r);
            println!("  {k:6} {ms:8.1} ms  誤差 {:6.2}%  明るさ {:.4}", e.0 * 100.0, e.1);
            save(&out, &format!("{name}_{k}"), &a);
        }
    }
    println!("\n光の数と時間（RC 5 段）");
    for n in [10, 100, 1000, 10000] {
        let m = many(n);
        let (a, ms) = timed(|| cascades(&m, LEVELS, false));
        let r = reference(&m, 1024);
        let e = error(&m, &a, &r);
        let e4 = error(&m, &r, &reference(&m, 4096));
        println!("  {n:6} 個 {ms:7.1} ms  誤差 {:6.2}%  （正解の粗さ {:.2}%）", e.0 * 100.0, e4.0 * 100.0);
        if n == 10000 {
            save(&out, "many_ref", &r);
            save(&out, "many_rc", &a);
        }
    }
    println!("\n小さな灯（半径 r）を 1 升ずつ 32 回動かし、離れた所の明るさ / 4·r/(TAU·d) の揺れ（標準偏差 / 平均）");
    for r in [1.5, 3.0, 6.0, 12.0] {
        let mut v = [vec![], vec![], vec![]];
        for s in 0..32 {
            let mut m = vec![AIR; N * N];
            let c = [100.5 + s as f32, 200.5 + 0.37 * s as f32];
            disc(&mut m, c[0], c[1], r, [1.0; 3]);
            let q = [360usize, 300usize];
            let p = [q[0] as f32 + 0.5, q[1] as f32 + 0.5];
            let k = (p[0] - c[0]).hypot(p[1] - c[1]) / r;
            let direct = (0..65536).map(|i| march(&m, p, at(p, dir(i, 65536), 750.0)).0[0]).sum::<f32>() / 65536.0;
            v[0].push((direct * k) as f64);
            v[1].push((cascades(&m, LEVELS, false)[q[1] * N + q[0]][0] * k) as f64);
            v[2].push((cascades(&m, LEVELS, true)[q[1] * N + q[0]][0] * k) as f64);
        }
        let st = v.map(|v| {
            let a = v.iter().sum::<f64>() / v.len() as f64;
            (a, (v.iter().map(|x| (x - a).powi(2)).sum::<f64>() / v.len() as f64).sqrt() / a * 100.0)
        });
        println!("  r={r:4}  正解 {:.1}%  RC {:.1}% (平均の比 {:.3})  RC+fix {:.1}% ({:.3})", st[0].1, st[1].1, st[1].0 / st[0].0, st[2].1, st[2].0 / st[0].0);
    }
}
