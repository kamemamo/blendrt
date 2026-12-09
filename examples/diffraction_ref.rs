//! 絞りの回折の核（段階 24）を、別の求め方と比べる。
//!
//! 1. 実際の大きさ（F 値と画素の大きさを指定）: 遠くの画素の近似（辺ごとの和・筋を横切る解析的な積分）を、辺どうしの
//!    干渉を入れたそのままの式を画素の中の細かい点で平均した値と比べる
//! 2. 円の絞り: 半径 ρ より外の光の量を、エアリーの式 J0² + J1² と比べる
//! 3. 拡大した大きさ（PSF が何画素にもなる）: 絞りを格子に置いた FFT（式を使わない）から作った核と比べる
//!
//! 使い方: diffraction_ref [羽根の数] [F 値] [画素の大きさ µm] [3 の F 値] [3 の画素の大きさ µm]

use blendrt::diffraction::{Aperture, bessel_j1, exact_pixel, kernel, reference_kernel};

fn bessel_j0(x: f64) -> f64 {
    // 級数（x < 20 で十分）
    let mut s = 0.0;
    let mut t = 1.0;
    for k in 0..80 {
        if k > 0 {
            t *= -(x * x / 4.0) / (k as f64 * k as f64);
        }
        s += t;
    }
    s
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let blades: u32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(6);
    let fstop: f32 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(4.0);
    let pix_um: f32 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(37.5);
    let ap = Aperture { fstop, blades, rotation: 0.2, inv_ratio: 1.0, pixel_mm: pix_um * 1e-3 };

    if a.get(1).map(|s| s.as_str()) == Some("time") {
        // 1920×1080 相当の核を作る時間
        let ap = Aperture { fstop: 4.0, blades: 6, rotation: 0.2, inv_ratio: 1.0, pixel_mm: 0.01875 };
        let t = std::time::Instant::now();
        let k = kernel(&ap, 1919, 967, 1.0);
        println!("核 {}×{}: {:.2} 秒", 2 * k.rx + 1, 2 * k.ry + 1, t.elapsed().as_secs_f64());
        let mut img = vec![[0.0f32, 0.0, 0.0, 1.0]; 1920 * 1080];
        img[540 * 1920 + 960] = [1000.0; 4];
        let t = std::time::Instant::now();
        blendrt::diffraction::apply(1920, 1080, &mut img, &ap, 1.0);
        println!("核を作ってたたみ込む: {:.2} 秒", t.elapsed().as_secs_f64());
        let t = std::time::Instant::now();
        blendrt::diffraction::apply(1920, 1080, &mut img, &ap, 1.0);
        println!("2 回目（核の変換を使い回す）: {:.2} 秒", t.elapsed().as_secs_f64());
        return;
    }
    println!("== 1. 遠くの画素: 近似と、そのままの式の細かい平均（羽根 {blades}、F{fstop}、画素 {pix_um} µm）");
    let r = 160;
    let k = kernel(&ap, r, r, 1.0);
    let c = k.at(0, 0);
    println!("中心の画素に残る光 {:.5} {:.5} {:.5}（外へ出る光 {:.4}）", c[0], c[1], c[2], 1.0 - c[1]);
    // 筋の向き: 辺の法線 = rotation + 2πi/n（絵では y が下向き）
    let ang = ap.rotation as f64;
    let mut pts: Vec<(i64, i64, &str)> = Vec::new();
    for &d in &[2.0, 5.0, 9.0, 13.0, 20.0, 40.0, 80.0, 150.0] {
        pts.push(((d * ang.cos()).round() as i64, (-d * ang.sin()).round() as i64, "筋の上"));
        let off = ang + 0.25;
        pts.push(((d * off.cos()).round() as i64, (-d * off.sin()).round() as i64, "筋の外"));
    }
    for (dx, dy, what) in pts {
        let ex = exact_pixel(&ap, dx, dy, 384);
        let v = k.at(dx, dy);
        println!("({dx:4},{dy:4}) {what}: 近似 {:.3e}  そのまま {:.3e}  比 {:.3}", v[1], ex[1], v[1] / ex[1]);
    }

    println!("\n== 2. 円の絞り: 半径 ρ の外の光（緑）とエアリーの式");
    let apc = Aperture { blades: 0, ..ap };
    let kc = kernel(&apc, r, r, 1.0);
    // 半径 ρ0〜ρ1 の輪の光（核の範囲の中だけで比べる）
    let lams: Vec<f64> = (0..16).map(|i| 380.0 + 340.0 * (i as f64 + 0.5) / 16.0).collect();
    let outside = |rho: f64| {
        // 波長ごとのエアリーの式を同じ重みで（σ = 2Nλ / 画素）。半径 1 の円で、u の半径 U の外は J0²(2πU) + J1²(2πU)
        let (mut ws, mut ana) = (0.0, 0.0);
        for &l in &lams {
            let w = spectral_g(l);
            let s = 2.0 * fstop as f64 * l / (pix_um as f64 * 1e3);
            let z = 2.0 * std::f64::consts::PI * rho / s;
            ana += w * if z < 20.0 { bessel_j0(z).powi(2) + bessel_j1(z).powi(2) } else { 2.0 / (std::f64::consts::PI * z) };
            ws += w;
        }
        ana / ws
    };
    for (r0, r1) in [(6.0f64, 15.0f64), (15.0, 40.0), (40.0, 100.0), (100.0, 160.0)] {
        let mut v = 0.0;
        for dy in -(r as i64)..=r as i64 {
            for dx in -(r as i64)..=r as i64 {
                let d = ((dx * dx + dy * dy) as f64).sqrt();
                if d >= r0 && d < r1 {
                    v += kc.at(dx, dy)[1];
                }
            }
        }
        let ana = outside(r0) - outside(r1);
        println!("半径 {r0:5}〜{r1:5} の輪: 核 {v:.4e}  エアリー {ana:.4e}  比 {:.3}", v / ana);
    }
    let c = kc.at(0, 0)[1];
    println!("中心の画素 {c:.5}（エアリーで半径 0.56 の円の中 {:.5}）", 1.0 - outside(0.5642));

    let zf: f32 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(16.0);
    let zp: f32 = a.get(5).and_then(|s| s.parse().ok()).unwrap_or(18.75);
    println!("\n== 3. F{zf}、画素 {zp} µm: 絞りの FFT から作った核と");
    let apz = Aperture { fstop: zf, pixel_mm: zp * 1e-3, ..ap };
    let rz = 40;
    let kz = kernel(&apz, rz, rz, 1.0);
    let rf = reference_kernel(&apz, rz, 4096, 24.0);
    let mut tot = [0.0; 2];
    for dy in -(rz as i64)..=rz as i64 {
        for dx in -(rz as i64)..=rz as i64 {
            tot[0] += kz.at(dx, dy)[1];
            tot[1] += rf.at(dx, dy)[1];
        }
    }
    println!("±{rz} 画素の和: 核 {:.5}  FFT {:.5}", tot[0], tot[1]);
    let ring = |k: &blendrt::diffraction::Kernel, r0: f64, r1: f64| {
        let mut s = 0.0;
        for dy in -(rz as i64)..=rz as i64 {
            for dx in -(rz as i64)..=rz as i64 {
                let d = ((dx * dx + dy * dy) as f64).sqrt();
                if d >= r0 && d < r1 {
                    s += k.at(dx, dy)[1];
                }
            }
        }
        s
    };
    for (r0, r1) in [(0.0, 2.0), (2.0, 5.0), (5.0, 10.0), (10.0, 13.0), (13.0, 20.0), (20.0, 30.0), (30.0, 40.0)] {
        let (a, b) = (ring(&kz, r0, r1), ring(&rf, r0, r1));
        println!("半径 {r0:4}〜{r1:4} の輪: 核 {a:.4e}  FFT {b:.4e}  比 {:.3}", a / b);
    }
    for (dx, dy) in [(0, 0), (1, 0), (3, -1), (8, -2), (15, -3), (25, -5), (15, 10)] {
        let (a, b) = (kz.at(dx, dy)[1], rf.at(dx, dy)[1]);
        println!("({dx:3},{dy:3}): 核 {a:.4e}  FFT {b:.4e}  比 {:.3}", a / b);
    }
}

/// 緑の重み（effects の spectral_weight と同じ式の G）
fn spectral_g(lam: f64) -> f64 {
    let lobe = |x: f64, m: f64, s1: f64, s2: f64| {
        let t = (x - m) / if x < m { s1 } else { s2 };
        (-0.5 * t * t).exp()
    };
    let x = 1.056 * lobe(lam, 599.8, 37.9, 31.0) + 0.362 * lobe(lam, 442.0, 16.0, 26.7) - 0.065 * lobe(lam, 501.1, 20.4, 26.2);
    let y = 0.821 * lobe(lam, 568.8, 46.9, 40.5) + 0.286 * lobe(lam, 530.9, 16.3, 31.1);
    let z = 1.217 * lobe(lam, 437.0, 11.8, 36.0) + 0.681 * lobe(lam, 459.0, 26.0, 13.8);
    (-0.9689 * x + 1.8758 * y + 0.0415 * z).max(0.0)
}
