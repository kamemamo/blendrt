// macOS で Python 拡張としてリンクする（Python の関数は読み込み時に Blender 側で解決する）
fn main() {
    pyo3_build_config::add_extension_module_link_args();
}
