//! ソースから版の印を作る（段階 87）。CLI と Blender の拡張は別のファイルだが、同じソースなら同じ印になるので、
//! 何台かで分けて描くとき（share.rs）に、違う版が混ざらないようにできる
use std::path::{Path, PathBuf};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        // Finder などが作る隠しファイルは数えない
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn main() {
    let mut files = vec![PathBuf::from("Cargo.lock")];
    walk(Path::new("src"), &mut files);
    files.sort();
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for f in &files {
        let body = std::fs::read(f).unwrap();
        for b in f.to_string_lossy().bytes().chain((body.len() as u64).to_le_bytes()).chain(body) {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    println!("cargo:rustc-env=BLENDRT_BUILD_KEY={h}");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.lock");
    println!("cargo:rerun-if-changed=build.rs");
}
