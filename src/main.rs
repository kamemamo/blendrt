#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[cfg(target_os = "macos")]
use blendrt::metal;
use blendrt::{blend, denoise, noise, part, post, scene};
#[cfg(target_os = "macos")]
use blendrt::share;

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
    /// 画素ごとのノイズの大きさ（段階 125）
    noise: Option<PathBuf>,
    adaptive: Option<f32>,
    double: bool,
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
    film: Option<u32>,
    film_ev: Option<f32>,
    film_inter: Option<f32>,
    film_kelvin: Option<f32>,
    film_push: Option<f32>,
    film_grain: Option<f32>,
    film_lowcon: Option<f32>,
    /// 偏光（段階 121）: Some(None) = フィルターなしで偏りだけ運ぶ、Some(Some(度)) = PL フィルターつき
    polar: Option<Option<f32>>,
    polar_off: bool,
    /// 一日を一度に描く（段階 92）: 始めと終わりの時刻と数
    day: Option<(f64, f64, usize)>,
    hour: Option<f64>,
    date: Option<(i32, i32, i32)>,
    place: Option<[f64; 3]>,
    north: Option<f64>,
    /// 1 枚の絵のサンプルを分けて描く（段階 86）: 最初の番号、途中結果の出力先、足し合わせる途中結果
    start: Option<u32>,
    part: Option<PathBuf>,
    merge: Vec<PathBuf>,
    /// 手伝う Mac にサンプルを配りながら描く / 描いている Mac（名前かアドレス）を手伝う
    share: bool,
    worker: Option<String>,
    port: u16,
}

impl Args {
    /// 描く値を変える設定の印（段階 86）。サンプルの数や出力先のように、分けた描画どうしで違ってよいものは入れない
    fn image_key(&self) -> String {
        let view = self.view.as_ref().map(|v| (v.view_to_world, v.proj, v.clip_start));
        format!(
            "{:?}",
            (
                &self.scene,
                view,
                (self.caustics, self.caustic_radius, self.guide, self.time, self.ghosts),
                (self.spectral, self.rgb, self.vol_march, self.night_eye, self.film),
                (self.polar, self.polar_off, self.double)
            )
        )
    }
}

impl Args {
    /// 手伝う Mac に渡す引数（段階 86）。絵の値を決めるものだけで、image_key が同じになるように作る。w × h は描いている大きさ
    fn image_args(&self, w: u32, h: u32) -> Vec<String> {
        let (w, h) = if self.double { (w / 2, h / 2) } else { (w, h) };
        let mut v: Vec<String> = vec!["--size".into(), w.to_string(), h.to_string()];
        let mut put = |k: &str, x: Option<String>| {
            if let Some(x) = x {
                v.extend([k.to_string(), x]);
            }
        };
        put("--scene", self.scene.clone());
        put("--caustics", self.caustics.map(|x| x.to_string()));
        put("--caustic-radius", self.caustic_radius.map(|x| x.to_string()));
        put("--guide", self.guide.map(|x| x.to_string()));
        put("--time", self.time.map(|x| x.to_string()));
        put("--ghosts", self.ghosts.map(|x| x.to_string()));
        put("--film", self.film.map(|x| x.to_string()));
        put("--night-eye", self.night_eye.map(|x| x.to_string()));
        put("--pl", self.polar.flatten().map(|x| x.to_string()).or(self.polar_off.then(|| "off".into())));
        put(
            "--view",
            self.view.as_ref().map(|v| {
                let n: Vec<String> =
                    v.view_to_world.iter().chain(&v.proj).flatten().chain([&v.clip_start]).map(|x| x.to_string()).collect();
                n.join(",")
            }),
        );
        for (k, on) in [("--spectral", self.spectral), ("--rgb", self.rgb), ("--vol-march", self.vol_march), ("--polar", self.polar == Some(None)), ("--double", self.double)] {
            if on {
                v.push(k.into());
            }
        }
        v
    }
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

/// 版の番号
const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "\
blendrt — .blend を Metal レイトレーシングでレンダリングする Cycles 風パストレーサー

使い方:
  blendrt <scene.blend> [-o out.png] [オプション]

オプション:
  -o, --output <file>    出力 PNG（既定: render.png）
  -s, --samples <n>      サンプル数（既定: .blend の Cycles 設定。未設定なら 4096 → 上限 1024）
      --scale <pct>      解像度の倍率（%）。例: --scale 50
      --denoise <mode>   auto | oidn | fast | deyes | atrous | off（既定: auto = OIDN があれば OIDN。fast = 速い OIDN。
                         deyes = 重いがきれい。重みのファイルが要る）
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
      --day <始め> <終わり> <数>  一日を一度に描く。始めから終わりの時刻（地方時。6.5 = 6 時半）を等しく分けた時刻
                         （16 まで）の絵を、1 回の描画でまとめて作る。絵の名前には時刻が付く（render_0630.png）
      --hour <時>        ワールドの空を、その時刻の太陽の空にして 1 枚だけ描く
      --date <年-月-日>  --day・--hour の日付（既定: .blend のワールドの日付）
      --place <緯度> <経度> <時差>  --day・--hour の場所（既定: .blend のワールドの場所。なければ京都）
      --north <度>       --day・--hour の北の向き（0 = +Y、上から見て時計回り。既定: .blend の設定）
      --film <名前>      フィルムで撮る: k64（コダクローム 64 型）・e100d（エクタクローム 100D 型）・v50（ベルビア 50 型）・
                         p100f（プロビア 100F 型）・5254（イーストマンカラー 5254 型のネガ。上映用のポジに焼き付ける）・
                         none（既定: .blend の設定）。--spectral と一緒に使うと正確になる
      --film-ev <x>      フィルムの露出の補正（EV）
      --film-kelvin <K>  色補正フィルター: 無彩色に写る光の色温度（6500 = なし。電球 2800、ロウソク 2000 くらい。
                         5254 は電球用なので、--film 5254 だけを書くと 3200）
      --film-inter <x>   フィルムの層どうしの影響の倍率（1 = そのフィルムの既定、0 = なし）
      --film-push <段>   増感（ネガだけ）: その段数だけ光を減らして撮り、現像を延ばす
      --film-grain <x>   フィルムの粒子の強さ（1 = データどおり、0 = なし）
      --film-lowcon <x>  ローコントラストフィルターの番号（1〜5。0 = なし）
      --pl <度>          偏光も計算し、レンズの前に PL フィルターを付ける。0 = 水面や床の映り込みを消す向き、
                         90 = 横から見た窓や壁の映り込みを消す向き。off で使わない（既定: .blend の設定）
      --polar            フィルターなしで、偏光だけを計算する（続けて反射する光の明るさが正確になる）
      --night-eye <x>    夜の目をかける。x は強さ（0〜1。既定: .blend の設定）
      --view <33 個の数> カメラの代わりにこの視点で描く（アドオンのビューポート用）
                         視点→ワールド行列 16、投影行列 16（どちらも行優先）、ニアクリップ をカンマ区切りで
      --raw <file>       リニア画像を float32 RGBA の生データで保存（上の行から）
      --hits <file.csv>  物ごとに、光線が当たった回数・影の光線を遮った回数・実行したノードの命令の数を数えて
                         CSV に書き、名前の頭（数字の前まで）でまとめた表を出す（数えると描くのは遅くなる）
      --noise <file.exr> 画素ごとのノイズの大きさを測る。EXR の R = 輝度の平均の標準誤差、G = 明るさに対する相対誤差
                         （とても暗い所は下限の明るさで割る）、B = 平均の輝度。同じ名前の .png に相対誤差の色分け
                         （対数で 0.1% 黒 〜 1% 紫 〜 10% 橙 〜 100% 淡い黄）を書き、要約を表示する
      --adaptive <x>     きれいになった所から描くのを止める。x は許す差（0〜255 の明るさで。目安 1。小さいほどきれいで遅い）。
                         -s の数が上限になる。32 サンプルより多いときに効く
      --double           縦横 2 倍の大きさでサンプルを 1/4 にして描き、デノイズしてから縮める。細い線や模様が残りやすい
                         （時間は 1 割ほど増えることがある。メモリも多く使う。段階 130。7 章）
      --start <n>        描き始めるサンプルの番号（既定 0）。1 枚の絵のサンプルを何台かで分けて描くときに使う
      --part <file>      平均にする前の途中結果だけを保存する（デノイズも PNG もしない）
      --merge <file>     描かずに、--part で保存した途中結果を足して仕上げる（何度でも指定できる）
                         例: 1 台目 -s 192 --part a.part、2 台目 --start 192 -s 64 --part b.part、
                             仕上げ --merge a.part --merge b.part -o out.png
      --share            手伝いに来た Mac にサンプルを配りながら描く。だれも来なければ 1 台で描く
      --worker <相手>    描いている Mac（名前かアドレス。例: mymac.local）を手伝う。止めるまで、絵が変わっても手伝い続ける。
                         合言葉（--share が初めに作って表示する）を環境変数 BLENDRT_SHARE_KEY で渡す
      --port <n>         --share と --worker の使うポート（既定 47600）
  -V, --version          版の番号と、版の印（手伝う Mac と比べるもの）
  -h, --help             このヘルプ
";

fn parse_args(mut it: impl Iterator<Item = String>) -> Result<Args> {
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
        noise: None,
        adaptive: None,
        double: false,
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
        film: None,
        film_ev: None,
        film_inter: None,
        film_kelvin: None,
        film_push: None,
        film_grain: None,
        film_lowcon: None,
        polar: None,
        polar_off: false,
        day: None,
        hour: None,
        date: None,
        place: None,
        north: None,
        start: None,
        part: None,
        merge: Vec::new(),
        share: false,
        worker: None,
        port: 47600,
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
            "--noise" => a.noise = Some(it.next().context("--noise の後にファイル名（.exr）")?.into()),
            "--double" => a.double = true,
            "--adaptive" => a.adaptive = Some(it.next().context("--adaptive の後に許す差（目安 1）")?.parse()?),
            "--caustics" => a.caustics = Some(it.next().context("--caustics の後に光子の数")?.parse()?),
            "--time" => a.time = Some(it.next().context("--time の後に秒")?.parse()?),
            "--guide" => a.guide = Some(it.next().context("--guide の後に確率")?.parse()?),
            "--caustic-radius" => a.caustic_radius = Some(it.next().context("--caustic-radius の後に倍率")?.parse()?),
            "--ghosts" => a.ghosts = Some(it.next().context("--ghosts の後に光線の数")?.parse()?),
            "--diffraction" => a.diffraction = Some(it.next().context("--diffraction の後に強さ")?.parse()?),
            "--spectral" => a.spectral = true,
            "--rgb" => a.rgb = true,
            "--vol-march" => a.vol_march = true,
            "--film" => {
                let k = it.next().context("--film の後にフィルムの名前")?;
                a.film = Some(blendrt::film::parse(&k).with_context(|| format!("知らないフィルムです: {k}（k64・e100d・v50・p100f・5254・none）"))?);
            }
            "--film-ev" => a.film_ev = Some(it.next().context("--film-ev の後に EV")?.parse()?),
            "--film-kelvin" => a.film_kelvin = Some(it.next().context("--film-kelvin の後に色温度")?.parse()?),
            "--film-inter" => a.film_inter = Some(it.next().context("--film-inter の後に倍率")?.parse()?),
            "--film-push" => a.film_push = Some(it.next().context("--film-push の後に段数")?.parse()?),
            "--film-grain" => a.film_grain = Some(it.next().context("--film-grain の後に強さ")?.parse()?),
            "--film-lowcon" => a.film_lowcon = Some(it.next().context("--film-lowcon の後に番号")?.parse()?),
            "--polar" => (a.polar, a.polar_off) = (Some(None), false),
            "--pl" => {
                let v = it.next().context("--pl の後に角度（度）か off")?;
                (a.polar, a.polar_off) = if v == "off" { (None, true) } else { (Some(Some(v.parse()?)), false) };
            }
            "--night-eye" => a.night_eye = Some(it.next().context("--night-eye の後に強さ")?.parse()?),
            "--day" => {
                let mut v = [0f64; 3];
                for x in &mut v {
                    *x = it.next().context("--day の後に、始めの時刻・終わりの時刻・数")?.parse()?;
                }
                a.day = Some((v[0], v[1], v[2] as usize));
            }
            "--hour" => a.hour = Some(it.next().context("--hour の後に時刻")?.parse()?),
            "--date" => {
                let s = it.next().context("--date の後に 年-月-日")?;
                let v: Vec<i32> = s.split('-').map(str::parse).collect::<Result<_, _>>().context("--date は 2026-03-21 の形で書いてください")?;
                match v[..] {
                    [y, m @ 1..=12, d @ 1..=31] => a.date = Some((y, m, d)),
                    _ => bail!("--date は 2026-03-21 の形で書いてください"),
                }
            }
            "--place" => {
                let mut v = [0f64; 3];
                for x in &mut v {
                    *x = it.next().context("--place の後に、緯度・経度・時差")?.parse()?;
                }
                a.place = Some(v);
            }
            "--north" => a.north = Some(it.next().context("--north の後に角度")?.parse()?),
            "--start" => a.start = Some(it.next().context("--start の後に番号")?.parse()?),
            "--part" => a.part = Some(it.next().context("--part の後にファイル名")?.into()),
            "--share" => a.share = true,
            "--worker" => a.worker = Some(it.next().context("--worker の後に、描いている Mac の名前かアドレス")?),
            "--port" => a.port = it.next().context("--port の後に番号")?.parse()?,
            "--merge" => a.merge.push(it.next().context("--merge の後にファイル名")?.into()),
            // 版の印（手伝う Mac の自動の入れ替えと addon/tetsudai.sh が使う。段階 118）
            "--version" | "-V" => {
                println!("Utsuroi {VERSION}（版の印 {}）", blendrt::share::build_key());
                std::process::exit(0);
            }
            "--build-key" => {
                println!("{}", share::build_key());
                std::process::exit(0);
            }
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
    if a.worker.is_some() {
        if have_input || a.share {
            bail!("--worker は手伝うだけなので、.blend や --share とは一緒に使えません");
        }
        return Ok(a);
    }
    if !have_input {
        bail!("{USAGE}");
    }
    denoise::check(&a.denoise)?;
    if a.share && (!a.merge.is_empty() || a.hits.is_some()) {
        bail!("--share は --merge・--hits とは一緒に使えません");
    }
    if !a.merge.is_empty() && (a.start.is_some() || a.spp.is_some() || a.hits.is_some()) {
        bail!("--merge は途中結果を足すだけなので、--start・-s・--hits とは一緒に使えません");
    }
    if a.part.is_some() && (a.exr.is_some() || a.raw.is_some() || a.no_png) {
        bail!("--part は途中結果だけを書くので、--exr・--raw・--no-png とは一緒に使えません");
    }
    if a.no_png && a.exr.is_none() && a.raw.is_none() && !a.info {
        bail!("--no-png のときは --exr か --raw で出力先を指定してください");
    }
    if a.noise.is_some() && (a.share || a.part.is_some() || !a.merge.is_empty() || a.day.is_some()) {
        bail!("--noise は、--share・--part・--merge・--day とは一緒に使えません（途中結果にはノイズの記録が入らないため）");
    }
    if a.adaptive.is_some() && (a.share || a.part.is_some() || !a.merge.is_empty() || a.day.is_some()) {
        bail!("--adaptive は、--share・--part・--merge・--day とは一緒に使えません");
    }
    if a.double && a.noise.is_some() {
        bail!("--double は、--noise とは一緒に使えません");
    }
    if a.double && (a.start.unwrap_or(0) % 4 != 0 || a.part.is_some() && a.spp.is_none_or(|n| n % 4 != 0)) {
        bail!("--double で分けて描くときは、--start と -s を 4 の倍数で指定してください");
    }
    if a.adaptive.is_some_and(|x| !(x > 0.0)) {
        bail!("--adaptive の値は 0 より大きくしてください（目安 1）");
    }
    if a.noise.is_some() && std::env::var_os("BLENDRT_DEBUG").is_some() {
        bail!("--noise は、環境変数 BLENDRT_DEBUG とは一緒に使えません（同じ場所に別の値を記録するため）");
    }
    if a.noise.as_ref().is_some_and(|p| p.extension().is_none_or(|e| !e.eq_ignore_ascii_case("exr"))) {
        bail!("--noise のファイル名は .exr にしてください（色分けの絵を、同じ名前の .png に書きます）");
    }
    if a.day.is_some() && (a.hour.is_some() || a.share || a.part.is_some() || !a.merge.is_empty() || a.hits.is_some() || a.raw.is_some() || a.diffraction.is_some()) {
        bail!("--day は、--hour・--share・--part・--merge・--hits・--raw・--diffraction とは一緒に使えません");
    }
    if a.hour.is_some() && (a.share || a.part.is_some() || !a.merge.is_empty()) {
        bail!("--hour は、--share・--part・--merge とは一緒に使えません");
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
    let args = parse_args(std::env::args().skip(1))?;
    #[cfg(target_os = "macos")]
    if let Some(host) = &args.worker {
        return worker(host, args.port);
    }
    let (sc, key, files) = load_scene(&args, None)?;
    if args.info {
        return Ok(());
    }
    render(&sc, &args, key, files)
}

/// .blend を読み、引数の設定を入れて、描ける形にする。途中結果に付ける印と、--share なら読んだ外のファイルも返す。
/// given は、送られてきた外のファイル（手伝う側）
fn load_scene(args: &Args, given: Option<blend::Files>) -> Result<(scene::Scene, u64, blend::Files)> {
    let t0 = Instant::now();
    let mut file = blend::BlendFile::open(&args.input)?;
    match given {
        Some(f) => file.give_files(f),
        None if args.share => file.keep_files(),
        None => {}
    }
    let mut sc = scene::load(&file, args.scene.as_deref())?;
    let files = file.take_files();
    drop(file);
    // 途中結果（段階 86）に付ける印: .blend の中身と、描く値を変える設定
    let key = if args.part.is_some() || !args.merge.is_empty() || args.share || args.worker.is_some() {
        let blend = std::fs::read(&args.input)?;
        part::hash(part::hash(0, &blend), args.image_key().as_bytes())
    } else {
        0
    };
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

    // 2^30 番から後は、光子の最初の半径を決める下見が使う
    if args.start.unwrap_or(0) as u64 + sc.settings.samples as u64 > 1 << 30 {
        bail!("サンプルの番号（--start + -s）は 2^30 までです");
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
    {
        let (gate, seed) = (sc.camera.film_gate(sc.settings.width, sc.settings.height), blendrt::film::seed(sc.settings.light_fx.time));
        let f = &mut sc.settings.light_fx.film;
        f.id = args.film.unwrap_or(f.id);
        f.ev = args.film_ev.unwrap_or(f.ev);
        f.inter = args.film_inter.unwrap_or(f.inter);
        f.kelvin = args.film_kelvin.unwrap_or(if args.film.is_some() { f.made_for() } else { f.kelvin });
        f.push = args.film_push.unwrap_or(f.push);
        f.grain = args.film_grain.unwrap_or(f.grain);
        f.lowcon = args.film_lowcon.unwrap_or(f.lowcon);
        (f.gate, f.seed) = (gate, seed);
        f.view = sc.settings.exposure;
        if f.id > 0 {
            // 調子はフィルムが決めるので、AgX などを重ねない
            (sc.settings.view_transform, sc.settings.look) = ("Standard".into(), "None".into());
            // 「合わせる光」と二重に補正すると、白く飛ぶはずの灯が水色になる
            sc.settings.white_balance = None;
        }
    }
    if args.polar_off {
        sc.settings.light_fx.polar = false;
    }
    if let Some(p) = args.polar {
        let fx = &mut sc.settings.light_fx;
        (fx.polar, fx.pl, fx.pl_angle) = (true, p.is_some(), p.unwrap_or(0.0).to_radians());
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
    if args.day.is_some() || args.hour.is_some() {
        let mut when = sc.world.when.unwrap_or_default();
        if let Some((y, m, d)) = args.date {
            (when.year, when.month, when.day) = (y, m, d);
        }
        if let Some([lat, lon, off]) = args.place {
            (when.latitude, when.longitude, when.utc_offset) = (lat, lon, off);
        }
        if let Some(n) = args.north {
            when.north = n.to_radians();
        }
        let hours = args.day.map_or(vec![args.hour.unwrap_or(12.0)], |(a, b, n)| blendrt::day::hours(a, b, n));
        println!("太陽: {}-{:02}-{:02}、北緯 {:.2}°・東経 {:.2}°", when.year, when.month, when.day, when.latitude, when.longitude);
        for &h in &hours {
            let d = blendrt::night::sun_dir(&blendrt::night::NightInput { hour: h, ..when });
            println!("  {} 高さ {:5.1}°、方位 {:5.1}°", blendrt::day::clock(h), d[2].asin().to_degrees(), (d[0].atan2(d[1]) - when.north).to_degrees().rem_euclid(360.0));
        }
        match args.hour {
            Some(h) => sc.set_hour(&when, h)?,
            None => sc.set_day(&when, &hours)?,
        }
    }
    if args.double {
        #[cfg(target_os = "macos")]
        blendrt::double::setup(&mut sc.settings, &mut sc.camera);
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
        if g.tstop > g.fstop * 1.01 {
            println!("  本当に通る光の量: T{:.1}（絵の明るさは、この分を補ってそろえる）", g.tstop);
        }
        if g.tilt_deg > 0.0 {
            println!("アオリ: レンズの傾き {:.1} 度", g.tilt_deg);
        }
    }
    for w in &sc.warnings {
        eprintln!("警告: {w}");
    }
    Ok((sc, key, files))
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
    if s.double {
        println!("2 倍で描いて縮める: 上の大きさとサンプル数で描き、{}x{} にする", s.width / 2, s.height / 2);
    }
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
fn render(sc: &scene::Scene, args: &Args, key: u64, files: blend::Files) -> Result<()> {
    let t0 = Instant::now();
    let mut r = metal::Renderer::new_opts(sc, true, args.hits.is_some(), args.noise.is_some())?;
    let start = args.start.unwrap_or(0) / if args.double { blendrt::double::SAMPLES } else { 1 };
    let mut early = args.adaptive.map(|x| blendrt::adaptive::Adaptive::new(&mut r, start, sc.settings.samples, x, &args.denoise, sc.settings.exposure, sc.settings.double));
    if args.merge.is_empty() {
        r.prepare()?;
    }
    let t_build = t0.elapsed();
    println!("GPU: {}（準備 {:.2} 秒、メモリ {:.2} GB）", r.device_name(), t_build.as_secs_f64(), r.gpu_bytes() as f64 / 1e9);

    let t1 = Instant::now();
    let key = part::hash(key, &metal::shader_key().to_le_bytes());
    let warnings = sc.warnings.len() as u32;
    if args.merge.is_empty() {
        let total = sc.settings.samples;
        let show = |done: u32, last: bool| {
            if args.progress {
                eprintln!("PROGRESS {done} {total}");
            } else if done % 32 == 0 || last {
                eprint!("\r  サンプル {done}/{total}");
            }
        };
        if let Some(a) = &mut early {
            loop {
                let s = a.step(&mut r, 32)?;
                show(if s.end { total } else { s.done }, true);
                if s.end {
                    break;
                }
            }
        } else if args.share {
            share_render(&mut r, args, files, start, total, (sc.settings.width, sc.settings.height, key, warnings), |done| show(done, true))?;
        } else {
            r.render_range(start, total, |done| show(done, done == total))?;
        }
        let t_render = t1.elapsed();
        if !args.progress {
            eprintln!();
        }
        println!(
            "レンダリング: {:.2} 秒（{:.1} M サンプル/秒）",
            t_render.as_secs_f64(),
            (sc.settings.width as f64 * sc.settings.height as f64 * early.as_ref().map_or(total as f64, |a| a.mean())) / t_render.as_secs_f64() / 1e6
        );
        if let Some(a) = &early {
            println!("{}", a.summary());
        }
    }
    if args.part.is_some() || !args.merge.is_empty() {
        r.planes(); // 描かずに足すだけのときも、面の数を決めておく
        let mut sum = r.part(key, warnings);
        if let Some((first, rest)) = args.merge.split_first() {
            // この Mac で読んだ場面と合うかも確かめるため、1 つも入っていない途中結果に足していく
            sum.ranges.clear();
            for p in std::iter::once(first).chain(rest) {
                let q = part::Part::load(p)?;
                sum.add(&q).with_context(|| format!("{} を足せません", p.display()))?;
                let r: Vec<String> = q.ranges.iter().map(|&r| part::show(r)).collect();
                println!("途中結果: {}（{}）", p.display(), r.join("、"));
            }
            println!("合成: {} spp（{:.2} 秒）", sum.samples(), t1.elapsed().as_secs_f64());
            if !sum.is_contiguous() {
                eprintln!("警告: サンプルの番号に抜けがあります（絵は正しいが、足りない途中結果があるかもしれません）");
            }
            r.load_part(&sum)?;
        }
        if let Some(p) = &args.part {
            sum.save(p)?;
            println!("途中結果を保存: {}（{} spp、{:.0} MB）", p.display(), sum.samples(), std::fs::metadata(p)?.len() as f64 / 1e6);
            println!("合計 {:.2} 秒", t0.elapsed().as_secs_f64());
            return Ok(());
        }
    }
    if let Some(day) = &sc.world.day {
        write_day(&r, day, sc, args)?;
        println!("合計 {:.2} 秒", t0.elapsed().as_secs_f64());
        return Ok(());
    }
    let out = r.read();
    if let Some(path) = &args.hits {
        write_hits(path, &r.hit_stats())?;
    }
    if let Some(path) = &args.noise {
        // デノイズと効果をかける前の、描いたままの値で測る
        let (w, h) = (sc.settings.width, sc.settings.height);
        let map = noise::map(&r.noise(), &out.color, sc.settings.exposure);
        post::save_exr(path, w as usize, h as usize, &map)?;
        let png = path.with_extension("png");
        image::save_buffer(&png, &noise::heat(&map), w, h, image::ExtendedColorType::Rgb8)?;
        println!("{}", noise::summary(&map));
        if r.has_splats() {
            eprintln!("警告: カメラの道とは別に足す光（ゴースト・灯のボケなど）のノイズは、--noise の値に入っていません");
        }
        println!("ノイズの大きさ: {}、{}", path.display(), png.display());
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
    // 2 倍で描いたときは、デノイズの後に縮める。効果と保存は縮めた大きさ
    let (fw, fh) = if sc.settings.double { (w / 2, h / 2) } else { (w, h) };
    let guide = denoise::Guide::fine(&args.denoise, w, h, &out.albedo, &out.normal, r.denoise_view());
    let (used, keep_f) = denoise::run_keep(&args.denoise, w, h, &mut color, &guide, &out.keep)?;
    if let Some(u) = used {
        println!("デノイズ: {u}（{:.2} 秒）", t2.elapsed().as_secs_f64());
    }
    let eye = r.night_eye();
    let t3 = Instant::now();
    blendrt::effects::with_night_eye(&args.denoise, w, h, sc.settings.double, &mut color, &guide, &out.rod, &keep_f, eye, |color| {
        if let Some(g) = args.diffraction.filter(|&g| g > 0.0) {
            let t = Instant::now();
            match blendrt::diffraction::Aperture::from_camera(&sc.camera, fw as u32, fh as u32) {
                Some(ap) => {
                    blendrt::diffraction::apply(fw, fh, color, &ap, g);
                    let shape = if ap.blades >= 3 { format!("羽根 {} 枚", ap.blades) } else { "円".into() };
                    println!("絞りの回折: F{} {shape}、画素 {:.1} µm（{:.2} 秒）", ap.fstop, ap.pixel_mm * 1e3, t.elapsed().as_secs_f64());
                }
                None => eprintln!("警告: 平行投影のカメラには絞りの回折をかけません"),
            }
        }
    })?;
    if let Some(e) = eye {
        println!("夜の目: 強さ {}、青み {}、ぼけ {}、{:.1} 画素/度（{:.2} 秒）", e.strength, e.blue, e.blur, e.px_per_deg * fw as f32 / w as f32, t3.elapsed().as_secs_f64());
    }
    let film = r.film();
    if film.id > 0 {
        let t = Instant::now();
        film.develop(fw, &mut color);
        let glass = if film.kelvin == film.made_for() { "フィルターなし".into() } else { format!("{:.0} K の光に合わせるフィルター", film.kelvin) };
        let more = [(film.push, "増感"), (film.grain, "粒子"), (film.lowcon, "ローコントラスト")];
        let more: String = more.iter().filter(|m| m.0 > 0.0).map(|(v, n)| format!("、{n} {v}")).collect();
        println!("フィルム: {}、露出 {:+} EV、{glass}{more}（{:.2} 秒）", film.name(), film.ev, t.elapsed().as_secs_f64());
    }
    if let Some(p) = &args.exr {
        post::save_exr(p, fw, fh, &color)?;
        println!("リニア画像: {}", p.display());
    }
    if let Some(p) = &args.raw {
        post::save_raw(p, &color)?;
    }
    if !args.no_png {
        post::save_png(&args.output, fw, fh, &color, &sc.settings)?;
        println!("保存: {}", args.output.display());
    }
    println!("合計 {:.2} 秒", t0.elapsed().as_secs_f64());
    Ok(())
}

/// 一日を一度に描いた（段階 92）絵を、時刻ごとにデノイズして保存する
#[cfg(target_os = "macos")]
fn write_day(r: &metal::Renderer, day: &blendrt::day::Day, sc: &scene::Scene, args: &Args) -> Result<()> {
    let t = Instant::now();
    let (w, h) = (sc.settings.width as usize, sc.settings.height as usize);
    let p = r.read_passes();
    let guide = denoise::Guide::fine(&args.denoise, w, h, &p.albedo, &p.denoise_normal, r.denoise_view());
    for (hour, mut color) in day.hours.iter().zip(p.day_images()) {
        denoise::run_keep(&args.denoise, w, h, &mut color, &guide, &[])?;
        let (w, h) = if sc.settings.double {
            color = blendrt::double::halve(w, h, &color);
            (w / 2, h / 2)
        } else {
            (w, h)
        };
        r.film().develop(w, &mut color);
        let name = |f: &std::path::Path| {
            let s = |x: Option<&std::ffi::OsStr>| x.unwrap_or_default().to_string_lossy().into_owned();
            f.with_file_name(format!("{}_{}.{}", s(f.file_stem()), blendrt::day::clock(*hour), s(f.extension())))
        };
        if let Some(f) = &args.exr {
            post::save_exr(&name(f), w, h, &color)?;
        }
        if !args.no_png {
            post::save_png(&name(&args.output), w, h, &color, &sc.settings)?;
            println!("保存: {}", name(&args.output).display());
        }
    }
    println!("デノイズと保存: {} 枚（{:.2} 秒）", day.hours.len(), t.elapsed().as_secs_f64());
    Ok(())
}

/// 手伝いに来た Mac にサンプルを配りながら描く（段階 86）
#[cfg(target_os = "macos")]
fn share_render(
    r: &mut metal::Renderer,
    args: &Args,
    files: blend::Files,
    start: u32,
    spp: u32,
    want: (u32, u32, u64, u32),
    mut show: impl FnMut(u32),
) -> Result<()> {
    let key = share::stored_key()?;
    let task = share::FileTask { args: args.image_args(want.0, want.1), blend: std::fs::read(&args.input)?, files };
    let job = share::Job { build: share::build_key(), body: task.body() };
    let host = share::Host::start(args.port, &key, job, start, spp, want, r.planes())?;
    println!("手伝いを待ちながら描きます。手伝う Mac で: {}", share::worker_command(&key, host.port));
    let say = |show: &mut dyn FnMut(u32), mine: u32| {
        for n in host.notes() {
            eprintln!("\r  {}", n.text);
        }
        show(host.progress(mine));
    };
    let mut last = None;
    while let Some((a, n)) = host.next(last) {
        let t = Instant::now();
        r.render_range(a, n, |mine| say(&mut show, mine))?;
        last = Some((n, t.elapsed().as_secs_f64()));
    }
    let mine = r.samples_done();
    say(&mut show, mine);
    if let Some(p) = host.finish() {
        eprintln!("\n  この Mac {mine} サンプル、手伝い {} サンプル", p.samples());
        let mut sum = r.part(want.2, want.3);
        sum.add(&p)?;
        r.load_part(&sum)?;
    }
    if r.samples_done() != spp {
        bail!("サンプルが足りません（{} / {spp}）", r.samples_done());
    }
    Ok(())
}

/// 手伝う側の描き手
#[cfg(target_os = "macos")]
struct Helper {
    r: metal::Renderer,
    key: u64,
    warnings: u32,
}

#[cfg(target_os = "macos")]
impl share::Painter for Helper {
    fn paint(&mut self, start: u32, n: u32, done: &std::sync::atomic::AtomicU32) -> Result<()> {
        self.r.render_range(start, n, |d| done.store(d, std::sync::atomic::Ordering::Relaxed))
    }
    fn part(&self) -> part::Part {
        self.r.part(self.key, self.warnings)
    }
}

/// 送られてきた場面を読んで、描く用意をする
#[cfg(target_os = "macos")]
fn load_job(job: share::Job) -> Result<Helper> {
    let (mut r, key, warnings) = match job.task()? {
        share::Task::File(t) => load_file_task(t)?,
        share::Task::Scene(t) => {
            // Blender の F12（段階 87）。拡張（py/src/lib.rs）の Renderer と同じ手順で組み立てる
            let key = part::hash(0, &job.body);
            drop(job);
            let (mut sc, _) = t.scene.into_scene()?;
            sc.prepare();
            sc.flatten();
            println!("Blender の場面: {} 三角形、{}x{}", sc.tri_count(), sc.settings.width, sc.settings.height);
            let mut r = metal::Renderer::new_with(&sc, true)?;
            if let Some([x, y, w, h]) = t.window {
                r.set_window(x, y, w, h)?;
            }
            if let Some(f) = &t.film {
                r.set_film(f)?;
            }
            (r, key, sc.warnings.len())
        }
    };
    r.prepare()?;
    Ok(Helper { r, key: part::hash(key, &metal::shader_key().to_le_bytes()), warnings: warnings as u32 })
}

#[cfg(target_os = "macos")]
fn load_file_task(t: share::FileTask) -> Result<(metal::Renderer, u64, usize)> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let path = std::env::temp_dir().join(format!("blendrt_share_{}.blend", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let load = || {
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?.write_all(&t.blend)?;
        // 使うのは絵を決める引数だけ。出力先などが入っていても見ない
        let mut a = parse_args([path.to_string_lossy().into_owned()].into_iter().chain(t.args))?;
        a.share = true;
        load_scene(&a, Some(t.files))
    };
    let got = load();
    let _ = std::fs::remove_file(&path);
    let (sc, key, _) = got?;
    Ok((metal::Renderer::new_opts(&sc, true, false, false)?, key, sc.warnings.len()))
}

/// 描いている Mac を手伝い続ける（段階 86。Ctrl+C で止める）
#[cfg(target_os = "macos")]
fn worker(host: &str, port: u16) -> Result<()> {
    use std::net::ToSocketAddrs as _;
    let key = std::env::var("BLENDRT_SHARE_KEY").context("合言葉を環境変数 BLENDRT_SHARE_KEY で渡してください（--share が表示します）")?;
    let exe = blendrt::update::current()?;
    // 手伝っている間は眠らせない
    let _awake = std::process::Command::new("/usr/bin/caffeinate").args(["-i", "-w", &std::process::id().to_string()]).spawn();
    println!("Utsuroi {VERSION}（版の印 {}）", share::build_key());
    println!("{host} が描き始めるのを待っています（Ctrl+C で止める）");
    loop {
        let addrs: Vec<_> = (host, port).to_socket_addrs().map(|a| a.collect()).unwrap_or_default();
        let t = Instant::now();
        let install = |body: &[u8], build: u64| {
            println!("描いている Mac と版が違うので、新しい blendrt に入れ替えます（{:.1} MB）", body.len() as f64 / 1e6);
            blendrt::update::install(&exe, body, build)
        };
        let wait = match share::work(&addrs, key.trim(), install, |job, way| {
            println!("場面を受け取りました（{}、{:.1} MB、{:.2} 秒）", way.name(), job.body.len() as f64 / 1e6, t.elapsed().as_secs_f64());
            load_job(job)
        }) {
            Ok(share::Worked::NoHost) => 1,
            Ok(share::Worked::Nothing) => 2,
            Ok(share::Worked::Done(n)) => {
                println!("Utsuroi {VERSION}: {n} サンプルを描いて返しました（{:.2} 秒）", t.elapsed().as_secs_f64());
                1
            }
            Ok(share::Worked::Updated) => {
                println!("入れ替えました。新しい版で動き直します");
                blendrt::update::restart(&exe)?;
                1
            }
            Err(e) => {
                eprintln!("手伝えませんでした: {e:#}");
                5
            }
        };
        std::thread::sleep(std::time::Duration::from_secs(wait));
    }
}

#[cfg(not(target_os = "macos"))]
fn render(_sc: &scene::Scene, _args: &Args, _key: u64, _files: blend::Files) -> Result<()> {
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
