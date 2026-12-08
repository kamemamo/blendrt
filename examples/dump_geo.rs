//! 開発用: CLI が読んだ形状（三角形のコーナーごとの位置・UV・法線、ワールド座標）を
//! f32 の並び [x, y, z, u, v, nx, ny, nz] で書き出す（cargo run --example dump_geo -- file.blend out.bin）。
//! DUMP_TAN=1 なら UV と法線の代わりにタンジェント: [x, y, z, 向き, 0, tx, ty, tz]
use blendrt::blend::BlendFile;
use blendrt::math::xform_point;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let f = BlendFile::open(std::path::Path::new(&a[1])).unwrap();
    let sc = blendrt::scene::load(&f, None).unwrap();
    for w in &sc.warnings {
        eprintln!("警告: {w}");
    }
    let mut out: Vec<u8> = Vec::new();
    for inst in &sc.instances {
        let Some(geo) = sc.meshes[inst.mesh].geo.as_ref() else { continue };
        if std::env::var("DUMP_BOX").is_ok() {
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for &q in &geo.positions {
                let p = xform_point(&inst.matrix, q);
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            eprintln!("角 {:6}  {:?} – {:?}", geo.positions.len(), lo, hi);
        }
        for i in 0..geo.positions.len() {
            let p = xform_point(&inst.matrix, geo.positions[i]);
            let (uv, n) = if std::env::var("DUMP_TAN").is_ok() {
                let t = geo.tangents[i];
                let d = blendrt::math::normalize(blendrt::math::xform_dir(&inst.matrix, [t[0], t[1], t[2]]));
                ([t[3], 0.0], d)
            } else {
                (geo.uvs[i], geo.normals[i])
            };
            for v in [p[0], p[1], p[2], uv[0], uv[1], n[0], n[1], n[2]] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    std::fs::write(&a[2], out).unwrap();
}
