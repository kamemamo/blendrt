#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[cfg(target_os = "macos")]
use blendrt::metal;
use blendrt::{blend, denoise, post, scene};

use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::time::Instant;

struct Args {
    input: PathBuf,
    output: PathBuf,
    spp: Option<u32>,
    scale: Option<f32>,
    denoise: String,
    info: bool,
    exr: Option<PathBuf>,
    scene: Option<String>,
    progress: bool,
    no_png: bool,
    size: Option<(u32, u32)>,
    view: Option<View>,
    raw: Option<PathBuf>,
    /// 物ごとに当たった回数の表（段階 71）
    hits: Option<PathBuf>,
    caustics: Option<u32>,
    caustic_radius: Option<f32>,
    guide: Option<f32>,
    time: Option<f32>,
    ghosts: Option<u32>,
    diffraction: Option<f32>,
    spectral: bool,
    rgb: bool,
    vol_march: bool,
    /// 夜の目の強さ
    night_eye: Option<f32>,
}

/// --view で渡すビューポートの視点
struct View {
    view_to_world: [[f32; 4]; 4],
    proj: [[f32; 4]; 4],
    clip_start: f32,
}

fn parse_view(s: &str) -> Result<View> {
    let v: Vec<f32> = s.split(',').map(|t| t.trim().parse::<f32>()).collect::<Result<_, _>>().context("--view の数値")?;
    if v.len() != 33 {
        bail!("--view には 33 個の数（視点→ワールド行列 16、投影行列 16、ニアクリップ）が必要です（{} 個）", v.len());
    }
    let m = |o: usize| {
        let mut a = [[0f32; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                a[r][c] = v[o + r * 4 + c];
            }
        }
        a
    };
    Ok(View { view_to_world: m(0), proj: m(16), clip_start: v[32] })
}

const USAGE: &str = "\
blendrt — .blend を Metal レイトレーシングでレンダリングする Cycles 風パストレーサー

使い方:
  blendrt <scene.blend> [-o out.png] [オプション]

オプション:
  -o, --output <file>    出力 PNG（既定: render.png）
  -s, --samples <n>      サンプル数（既定: .blend の Cycles 設定。未設定なら 4096 → 上限 1024）
      --scale <pct>      解像度の倍率（%）。例: --scale 50
      --denoise <mode>   auto | oidn | atrous | off（既定: auto = OIDN があれば OIDN）
      --exr <file>       トーンマップ前のリニア画像も保存（.exr）
      --info             シーンの中身を表示するだけ（レンダリングしない）
      --scene <name>     描画するシーンの名前（既定: ファイル内の最初のシーン）
      --progress         進捗を「PROGRESS 済み 全体」の行で標準エラーに出す（アドオン用）
      --no-png           PNG を保存しない（--exr か --raw と一緒に使う）
      --size <w> <h>     出力のピクセル数を直接指定
      --caustics <n>     コースティクスを光子で描く。1 サンプルごとの光子の数（0 = 使わない。既定: .blend の設定）
      --caustic-radius <x>  光子を集める半径の倍率（既定 1）
      --time <秒>        雨の波紋と炎のゆらぎの時刻（既定: .blend の今のフレーム）。ほかのアニメーションは動かない
      --guide <x>        光の来る向きを学習しながら描く。x は学習した向きを選ぶ確率（0 = 使わない。
                         既定: .blend の設定。「自動」なら、障子のような透ける面か炎のある場面で使う）
      --ghosts <n>       レンズの設計で描くとき、ゴーストを描く。1 サンプルごとに光源から飛ばす光線の数
                         （0 = 描かない。既定: .blend の設定）
      --diffraction <x>  絞りの回折（光芒）をかける。x は強さ（1 = 物理的な量）。絞りはカメラの F 値と羽根
      --spectral         スペクトルで描く（RGB でなく、パスごとに選んだ 3 つの波長で光を運ぶ。既定: .blend の設定）
      --rgb              .blend の設定がスペクトルでも RGB で描く
      --vol-march        場所で変わるボリュームを、段階 80 までのレイマーチングで描く（速いが、細かい模様では偏る）
      --night-eye <x>    夜の目をかける。x は強さ（0〜1。既定: .blend の設定）
      --view <33 個の数> カメラの代わりにこの視点で描く（アドオンのビューポート用）
                         視点→ワールド行列 16、投影行列 16（どちらも行優先）、ニアクリップ をカンマ区切りで
      --raw <file>       リニア画像を float32 RGBA の生データで保存（上の行から）
      --hits <file.csv>  物ごとに、光線が当たった回数・影の光線を遮った回数・実行したノードの命令の数を数えて
                         CSV に書き、名前の頭（数字の前まで）でまとめた表を出す（数えると描くのは遅くなる）
  -h, --help             このヘルプ
";

fn parse_args() -> Result<Args> {
    let mut it = std::env::args().skip(1);
    let mut a = Args {
        input: PathBuf::new(),
        output: PathBuf::from("render.png"),
        spp: None,
        scale: None,
        denoise: "auto".into(),
        info: false,
        exr: None,
        scene: None,
        progress: false,
        no_png: false,
        size: None,
        view: None,
        raw: None,
        hits: None,
        caustics: None,
        caustic_radius: None,
        guide: None,
        time: None,
        ghosts: None,
        diffraction: None,
        spectral: false,
        rgb: false,
        vol_march: false,
        night_eye: None,
    };
    let mut have_input = false;
    while let Some(s) = it.next() {
        match s.as_str() {
            "-o" | "--output" => a.output = it.next().context("-o の後にファイル名")?.into(),
            "-s" | "--samples" => a.spp = Some(it.next().context("-s の後に数")?.parse()?),
            "--scale" => a.scale = Some(it.next().context("--scale の後に数")?.parse()?),
            "--denoise" => a.denoise = it.next().context("--denoise の後にモード")?,
            "--exr" => a.exr = Some(it.next().context("--exr の後にファイル名")?.into()),
            "--info" => a.info = true,
            "--scene" => a.scene = Some(it.next().context("--scene の後にシーン名")?),
            "--progress" => a.progress = true,
            "--no-png" => a.no_png = true,
            "--size" => {
                let w = it.next().context("--size の後に幅")?.parse()?;
                let h = it.next().context("--size の後に高さ")?.parse()?;
                a.size = Some((w, h));
            }
            "--view" => a.view = Some(parse_view(&it.next().context("--view の後に数値")?)?),
            "--raw" => a.raw = Some(it.next().context("--raw の後にファイル名")?.into()),
            "--hits" => a.hits = Some(it.next().context("--hits の後にファイル名")?.into()),
            "--caustics" => a.caustics = Some(it.next().context("--caustics の後に光子の数")?.parse()?),
            "--time" => a.time = Some(it.next().context("--time の後に秒")?.parse()?),
            "--guide" => a.guide = Some(it.next().context("--guide の後に確率")?.parse()?),
            "--caustic-radius" => a.caustic_radius = Some(it.next().context("--caustic-radius の後に倍率")?.parse()?),
            "--ghosts" => a.ghosts = Some(it.next().context("--ghosts の後に光線の数")?.parse()?),
            "--diffraction" => a.diffraction = Some(it.next().context("--diffraction の後に強さ")?.parse()?),
            "--spectral" => a.spectral = true,
            "--rgb" => a.rgb = true,
            "--vol-march" => a.vol_march = true,
            "--night-eye" => a.night_eye = Some(it.next().context("--night-eye の後に強さ")?.parse()?),
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            _ if !s.starts_with('-') && !have_input => {
                a.input = s.into();
                have_input = true;
            }
            _ => bail!("不明な引数: {s}\n\n{USAGE}"),
        }
    }
    if !have_input {
        bail!("{USAGE}");
    }
    if a.no_png && a.exr.is_none() && a.raw.is_none() && !a.info {
        bail!("--no-png のときは --exr か --raw で出力先を指定してください");
    }
    Ok(a)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("エラー: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = parse_args()?;
    let t0 = Instant::now();
    let file = blend::BlendFile::open(&args.input)?;
    let mut sc = scene::load(&file, args.scene.as_deref())?;
    drop(file);
    let t_load = t0.elapsed();

    if let Some(p) = args.scale {
        sc.settings.width = ((sc.settings.width as f32) * p / 100.0).round().max(1.0) as u32;
        sc.settings.height = ((sc.settings.height as f32) * p / 100.0).round().max(1.0) as u32;
    }
    if let Some((w, h)) = args.size {
        sc.settings.width = w.max(1);
        sc.settings.height = h.max(1);
    }
    match &args.view {
        Some(v) => sc.camera.set_viewport(&v.view_to_world, &v.proj, v.clip_start),
        None if !sc.has_camera => bail!("シーンにアクティブカメラがありません"),
        None => {}
    }
    match args.spp {
        Some(n) => sc.settings.samples = n.max(1),
        None => sc.settings.samples = sc.settings.samples.min(1024),
    }

    if let Some(n) = args.caustics {
        let fx = &mut sc.settings.light_fx;
        fx.caustic_photons = n;
        if fx.caustic_roughness <= 0.0 {
            fx.caustic_roughness = scene::CAUSTIC_ROUGHNESS_DEFAULT;
        }
    }
    if let Some(r) = args.caustic_radius {
        sc.settings.light_fx.caustic_radius = r;
    }
    if let Some(t) = args.time {
        sc.set_time(t);
    }
    if let Some(x) = args.guide {
        sc.settings.light_fx.guide = x;
    }
    if args.vol_march {
        sc.settings.light_fx.vol_march = true;
    }
    if args.spectral || args.rgb {
        sc.settings.light_fx.spectral = args.spectral;
    }
    if let Some(x) = args.night_eye {
        let fx = &mut sc.settings.light_fx;
        if fx.night_eye <= 0.0 {
            (fx.night_blue, fx.night_blur) = (scene::NIGHT_BLUE_DEFAULT, 1.0);
        }
        fx.night_eye = x;
    }
    if let (Some(n), Some(l)) = (args.ghosts, sc.camera.lens.as_mut()) {
        l.ghost.rays = n;
    }
    sc.prepare();
    print_summary(&sc, t_load.as_secs_f64());
    if let (Some(l), Some(g)) = (&sc.camera.lens, &sc.camera.lens_gpu) {
        println!(
            "レンズ: {}（{} 面）焦点距離 {:.1} mm、F{:.2}、ピントの位置は近軸より {:+.3} mm{}",
            l.design.name,
            g.surf.len(),
            g.efl * 1e3,
            g.fstop,
            g.focus_shift * 1e3,
            if g.info2[1] > 0.0 { "、色収差あり" } else { "" }
        );
    }
    for w in &sc.warnings {
        eprintln!("警告: {w}");
    }
    if args.info {
        return Ok(());
    }

    render(&sc, &args)
}

fn print_summary(sc: &scene::Scene, load_s: f64) {
    let s = &sc.settings;
    println!(
        "シーン: {} オブジェクト, {} 三角形, {} マテリアル, {} テクスチャ, {} ライト（読み込み {:.2} 秒）",
        sc.object_count,
        sc.tri_count(),
        sc.materials.len(),
        sc.textures.len(),
        sc.lights.len(),
        load_s
    );
    if sc.instances.len() > 1 {
        let own = sc.meshes[0].geo.as_ref().map_or(0, |g| g.tri_count());
        println!(
            "インスタンス: {} 個（使い回す形状 {} 個、{} 三角形）。持つ三角形は展開した分と合わせて {}",
            sc.instances.len() - 1,
            sc.meshes.len() - 1,
            sc.mesh_tri_count() - own,
            sc.mesh_tri_count()
        );
    }
    println!(
        "出力: {}x{}, {} spp, 表示変換 {}{}",
        s.width,
        s.height,
        s.samples,
        s.view_transform,
        if s.look.is_empty() || s.look == "None" { String::new() } else { format!(" / {}", s.look) }
    );
    if let Some(n) = sc.world.sky.as_ref().and_then(|s| s.night.as_ref()) {
        let i = &n.info;
        println!(
            "月夜: 月の高さ {:.1}°・方位 {:.1}°、位相角 {:.1}°（{}）、大気の外の照度 {:.3} lx、太陽の高さ {:.1}°、星 {} 個",
            i.elevation.to_degrees(),
            i.azimuth.to_degrees(),
            i.phase.to_degrees(),
            if i.waxing { "満ちていく" } else { "欠けていく" },
            i.lux,
            i.sun_elevation.to_degrees(),
            i.stars
        );
    }
    if std::env::var("BLENDRT_VERBOSE").is_ok() {
        for m in &sc.materials {
            println!("  マテリアル {:?}", m);
        }
        for l in &sc.lights {
            println!("  ライト {:?}", l);
        }
        for t in &sc.textures {
            println!("  テクスチャ {} {}x{} srgb={}", t.name, t.width, t.height, t.srgb);
        }
        println!("  カメラ {:?}", sc.camera);
        println!("  ワールド {:?}", sc.world);
    }
}

#[cfg(target_os = "macos")]
fn render(sc: &scene::Scene, args: &Args) -> Result<()> {
    let t0 = Instant::now();
    let mut r = metal::Renderer::new_opts(sc, true, args.hits.is_some())?;
    r.prepare()?;
    let t_build = t0.elapsed();
    println!("GPU: {}（準備 {:.2} 秒、メモリ {:.2} GB）", r.device_name(), t_build.as_secs_f64(), r.gpu_bytes() as f64 / 1e9);

    let t1 = Instant::now();
    let out = r.render(sc.settings.samples, |done, total| {
        if args.progress {
            eprintln!("PROGRESS {done} {total}");
        } else if done % 32 == 0 || done == total {
            eprint!("\r  サンプル {done}/{total}");
        }
    })?;
    let t_render = t1.elapsed();
    if !args.progress {
        eprintln!();
    }
    println!(
        "レンダリング: {:.2} 秒（{:.1} M サンプル/秒）",
        t_render.as_secs_f64(),
        (sc.settings.width as f64 * sc.settings.height as f64 * sc.settings.samples as f64) / t_render.as_secs_f64() / 1e6
    );
    if let Some(path) = &args.hits {
        write_hits(path, &r.hit_stats())?;
    }

    if std::env::var("BLENDRT_DEBUG").is_ok() {
        // 領域 x0,y0,x1,y1 の終了理由の割合を表示
        let reg: Vec<usize> = std::env::var("BLENDRT_REGION").unwrap_or("0,0,99999,99999".into()).split(',').map(|v| v.parse().unwrap()).collect();
        let w = sc.settings.width as usize;
        let h = sc.settings.height as usize;
        let mut sum = [0f64; 6];
        let mut n = 0f64;
        for y in reg[1]..reg[3].min(h) {
            for x in reg[0]..reg[2].min(w) {
                let a = out.albedo[y * w + x];
                let b = out.normal[y * w + x];
                for k in 0..3 { sum[k] += a[k] as f64; sum[3 + k] += b[k] as f64; }
                n += 1.0;
            }
        }
        let names = ["BSDF 失敗", "非有限", "ロシアンルーレット", "種類別上限", "最大バウンス", "光源/環境に到達"];
        for k in 0..6 { println!("  {}: {:.1}%", names[k], sum[k] / n * 100.0); }
    }
    let t2 = Instant::now();
    let w = sc.settings.width as usize;
    let h = sc.settings.height as usize;
    let mut color = out.color;
    let (used, keep_f) = denoise::run_keep(&args.denoise, w, h, &mut color, &out.albedo, &out.normal, &out.keep)?;
    if let Some(u) = used {
        println!("デノイズ: {u}（{:.2} 秒）", t2.elapsed().as_secs_f64());
    }
    let eye = r.night_eye();
    let t3 = Instant::now();
    blendrt::effects::with_night_eye(&args.denoise, w, h, &mut color, &out.albedo, &out.normal, &out.rod, &keep_f, eye, |color| {
        if let Some(g) = args.diffraction.filter(|&g| g > 0.0) {
            let t = Instant::now();
            match blendrt::diffraction::Aperture::from_camera(&sc.camera, sc.settings.width, sc.settings.height) {
                Some(ap) => {
                    blendrt::diffraction::apply(w, h, color, &ap, g);
                    let shape = if ap.blades >= 3 { format!("羽根 {} 枚", ap.blades) } else { "円".into() };
                    println!("絞りの回折: F{} {shape}、画素 {:.1} µm（{:.2} 秒）", ap.fstop, ap.pixel_mm * 1e3, t.elapsed().as_secs_f64());
                }
                None => eprintln!("警告: 平行投影のカメラには絞りの回折をかけません"),
            }
        }
    })?;
    if let Some(e) = eye {
        println!("夜の目: 強さ {}、青み {}、ぼけ {}、{:.1} 画素/度（{:.2} 秒）", e.strength, e.blue, e.blur, e.px_per_deg, t3.elapsed().as_secs_f64());
    }
    if let Some(p) = &args.exr {
        post::save_exr(p, w, h, &color)?;
        println!("リニア画像: {}", p.display());
    }
    if let Some(p) = &args.raw {
        post::save_raw(p, &color)?;
    }
    if !args.no_png {
        post::save_png(&args.output, w, h, &color, &sc.settings)?;
        println!("保存: {}", args.output.display());
    }
    println!("合計 {:.2} 秒", t0.elapsed().as_secs_f64());
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn render(_sc: &scene::Scene, _args: &Args) -> Result<()> {
    bail!("レンダリングは macOS（Metal）でのみ動きます。--info でシーンの確認だけできます")
}

/// 物ごとに当たった回数（段階 71。--hits）を CSV に書き、名前の頭でまとめた表を出す。
/// まとめ方: 名前の数字の並びを # にする（Momiji3Ha.001 → Momiji#Ha.#）
#[cfg(target_os = "macos")]
fn write_hits(path: &std::path::Path, st: &[(String, [u64; 4])]) -> Result<()> {
    use std::collections::HashMap;
    use std::fmt::Write as _;
    let mut rows: Vec<&(String, [u64; 4])> = st.iter().filter(|(_, c)| c.iter().any(|&v| v > 0)).collect();
    rows.sort_by_key(|(_, c)| std::cmp::Reverse(c[0] + c[1]));
    let mut csv = String::from("名前,カメラの光線,跳ね返った後,影の光線を遮った,ノードの命令\n");
    for (n, c) in &rows {
        let q = if n.contains(',') || n.contains('"') { format!("\"{}\"", n.replace('"', "\"\"")) } else { n.clone() };
        writeln!(csv, "{q},{},{},{},{}", c[0], c[1], c[2], c[3])?;
    }
    std::fs::write(path, csv).with_context(|| format!("{} に書けません", path.display()))?;
    let key = |n: &str| {
        let mut k = String::new();
        for ch in n.chars() {
            if ch.is_ascii_digit() {
                if !k.ends_with('#') {
                    k.push('#');
                }
            } else {
                k.push(ch);
            }
        }
        k
    };
    let mut groups: HashMap<String, (usize, [u64; 4])> = HashMap::new();
    for (n, c) in &rows {
        let g = groups.entry(key(n)).or_default();
        g.0 += 1;
        for k in 0..4 {
            g.1[k] += c[k];
        }
    }
    let mut gs: Vec<(String, (usize, [u64; 4]))> = groups.into_iter().collect();
    gs.sort_by_key(|(_, (_, c))| std::cmp::Reverse(c[0] + c[1]));
    let tot: [u64; 4] = std::array::from_fn(|k| gs.iter().map(|(_, (_, c))| c[k]).sum());
    let pct = |v: u64, t: u64| if t > 0 { 100.0 * v as f64 / t as f64 } else { 0.0 };
    println!("物ごとに当たった回数（{} 件を {} に書きました。名前の頭でまとめた上位 25）", rows.len(), path.display());
    println!("  {:<24} {:>6} {:>7} {:>7} {:>7} {:>7} {:>8}", "名前", "物の数", "当たり%", "カメラ%", "影%", "命令%", "命令/当り");
    for (n, (cnt, c)) in gs.iter().take(25) {
        let h = c[0] + c[1];
        println!(
            "  {:<24} {:>6} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>8.1}",
            n,
            cnt,
            pct(h, tot[0] + tot[1]),
            pct(c[0], tot[0]),
            pct(c[2], tot[2]),
            pct(c[3], tot[3]),
            if h > 0 { c[3] as f64 / h as f64 } else { 0.0 }
        );
    }
    println!(
        "  合計: 当たり {}（カメラ {}）、影を遮った {}、ノードの命令 {}",
        tot[0] + tot[1],
        tot[0],
        tot[2],
        tot[3]
    );
    Ok(())
}
