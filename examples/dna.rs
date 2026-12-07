//! 開発用: .blend の SDNA から構造体の定義を表示する（cargo run --example dna -- file.blend 名前...）
use blendrt::blend::BlendFile;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let f = BlendFile::open(std::path::Path::new(&a[1])).unwrap();
    for n in &a[2..] {
        match f.sdna.index(n) {
            Some(i) => {
                let s = &f.sdna.structs[i];
                println!("{} ({} bytes)", s.name, s.size);
                for fl in &s.fields {
                    println!("  {:>4} {} {}{}", fl.offset, fl.ty, if fl.is_ptr { "*" } else { "" }, fl.name);
                }
            }
            None => println!("{n}: なし"),
        }
    }
}
