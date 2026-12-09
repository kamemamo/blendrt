//! 開発用（段階 23）: レンズのゴーストを CPU でフィルムの側から逆にたどって求め、GPU の絵と比べる。
//! cargo run --release --example ghost_ref -- <scene.blend> <格子の数> <x,y> [<x,y> ...]
//! シーンのサン（最初の 1 つ。無ければ一様な空）だけを光源とし、画素 (x, y)（画素の中心）のゴーストの値（gray）を 1 行ずつ出す
//! GHOST_REF_SPECTRAL=<波長の数> なら波長ごとに求めて GPU と同じ色の重みで平均し、G の値を出す（コーティングを比べる。段階 24）。
//! カメラの設定にセンサーの反射率があれば、センサーで反射するゴーストも足す
use blendrt::blend::BlendFile;
use blendrt::scene::{self, LightKind};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let f = BlendFile::open(std::path::Path::new(&a[1]))?;
    let mut sc = scene::load(&f, None)?;
    sc.prepare();
    let n: usize = a[2].parse()?;
    let cam = &sc.camera;
    let g = cam.lens_gpu.clone().expect("レンズがありません");
    let spec = cam.lens.clone().unwrap();
    let sun = sc.lights.iter().find(|l| l.kind == LightKind::Sun);
    // カメラの向き（metal.rs の camera_uniforms と同じ）
    let nrm = |v: [f32; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let w = cam.world;
    let right = nrm([w[0][0], w[0][1], w[0][2]]);
    let up = nrm([w[1][0], w[1][1], w[1][2]]);
    let fwd = nrm([-w[2][0], -w[2][1], -w[2][2]]);
    let dot = |x: [f32; 3], y: [f32; 3]| (x[0] * y[0] + x[1] * y[1] + x[2] * y[2]) as f64;
    // 光の進む向き sun.dir をレンズ座標にし、太陽の向きはその逆。サンが無ければ一様な空（ワールドの色 × 強さ）
    let (to_sun, cos_max, radiance) = match sun {
        Some(sun) => {
            let d = [dot(sun.dir, right), dot(sun.dir, up), -dot(sun.dir, fwd)];
            let half = sun.sun_angle as f64 * 0.5;
            ([-d[0], -d[1], -d[2]], half.cos(), sun.strength[0] as f64 / (std::f64::consts::PI * half.sin().powi(2)))
        }
        None => ([0.0, 0.0, -1.0], -1.0, (sc.world.color[0] * sc.world.strength) as f64),
    };
    let (ww, hh) = (sc.settings.width as f64, sc.settings.height as f64);
    let (fw, fh) = (g.film[0] as f64, g.film[1] as f64);
    let (sx0, sy0) = {
        let (hw, hh2, hmax) = cam.half_extent(sc.settings.width, sc.settings.height);
        ((cam.shift[0] * 2.0 * hmax / hw) as f64, (cam.shift[1] * 2.0 * hmax / hh2) as f64)
    };
    let mut pix = Vec::new();
    let mut pts = Vec::new();
    for s in &a[3..] {
        let (x, y) = s.split_once(',').unwrap();
        let (x, y): (f64, f64) = (x.parse()?, y.parse()?);
        let sx = (x + 0.5) / ww * 2.0 - 1.0 + sx0;
        let sy = 1.0 - (y + 0.5) / hh * 2.0 + sy0;
        pix.push((x, y));
        pts.push([-sx * fw, -sy * fh]);
    }
    let shape = blendrt::lens::StopShape {
        blades: if cam.blades >= 3 { cam.blades } else { 0 },
        rotation: cam.blade_rotation,
        inv_ratio: 1.0 / cam.aperture_ratio.max(1e-3),
    };
    let v = blendrt::lens::ghost_reference(&g, shape, spec.ghost.coating, spec.ghost.sensor as f64, std::env::var("GHOST_REF_SPECTRAL").ok().and_then(|s| s.parse().ok()).unwrap_or(0), to_sun, cos_max, &pts, n);
    for ((x, y), v) in pix.iter().zip(v) {
        println!("{x} {y} {}", v * radiance);
    }
    Ok(())
}
