//! 開発用: Sky Texture を CPU で評価して、正距円筒の画像（float32 RGB の生データ、行 0 が下）に書く。
//! cargo run --release --example sky_eval -- out.raw 幅 高さ 種類 太陽x 太陽y 太陽z 濁度 地面 円盤 大きさ 強さ 高度 回転 標高 空気 エアロゾル オゾン [向き.raw]
//! 向き.raw（float32 xyz、画素ごと）を渡すと、正距円筒の代わりにその向きで評価する
use blendrt::sky::{Sky, SkyInput};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let f = |i: usize| a[i].parse::<f32>().unwrap();
    let (w, h) = (f(2) as usize, f(3) as usize);
    let inp = SkyInput {
        kind: f(4) as u32,
        sun_direction: [f(5), f(6), f(7)],
        turbidity: f(8),
        ground_albedo: f(9),
        sun_disc: f(10) != 0.0,
        sun_size: f(11),
        sun_intensity: f(12),
        sun_elevation: f(13),
        sun_rotation: f(14),
        altitude: f(15),
        air_density: f(16),
        aerosol_density: f(17),
        ozone_density: f(18),
        twilight: None,
    };
    let sky = Sky::new(&inp);
    let ss = 4;
    let mut out = Vec::with_capacity(w * h * 3);
    if let Some(p) = a.get(19) {
        let b = std::fs::read(p).unwrap();
        let d: Vec<f32> = b.chunks(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        for i in 0..w * h {
            let v = [d[i * 3], d[i * 3 + 1], d[i * 3 + 2]];
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            out.extend_from_slice(&sky.eval([v[0] / l, v[1] / l, v[2] / l]));
        }
        let bytes: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(&a[1], bytes).unwrap();
        return;
    }
    for y in 0..h {
        for x in 0..w {
            let mut c = [0f32; 3];
            for sy in 0..ss {
                for sx in 0..ss {
                    let u = (x as f32 + (sx as f32 + 0.5) / ss as f32) / w as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / ss as f32) / h as f32;
                    let phi = (u * 2.0 - 1.0) * std::f32::consts::PI;
                    let e = (v - 0.5) * std::f32::consts::PI;
                    let d = [e.cos() * phi.cos(), e.cos() * phi.sin(), e.sin()];
                    let r = sky.eval(d);
                    for k in 0..3 {
                        c[k] += r[k] / (ss * ss) as f32;
                    }
                }
            }
            out.extend_from_slice(&c);
        }
    }
    let bytes: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(&a[1], bytes).unwrap();
}
