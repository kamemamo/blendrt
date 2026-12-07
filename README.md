# blendrt — Rust + Metal で書いた Cycles 風パストレーサー

Blender の `.blend` ファイルを **Blender を通さずに Rust で直接読み**、Apple Silicon の
**Metal ハードウェアレイトレーシング**でレンダリングするパストレーサーです。
光源の単位、BSDF、色管理（AgX）、デノイザー（OIDN）を Cycles に合わせてあり、
同じ `.blend` から Cycles とほぼ同じ絵が出ます。

```
cargo build --release
./target/release/blendrt scenes/test.blend -o render.png -s 256
```

![左: blendrt / 右: Cycles](docs/compare.png)

---

## 1. 結果（M3 Max / macOS 27 / Blender 5.3）

| シーン | blendrt 描画のみ | blendrt 合計（読み込み〜デノイズ〜保存） | Cycles（デノイズあり、2 回目の計測） | 画像の差（0〜255 の平均絶対誤差） |
|---|---|---|---|---|
| `test.blend` 960×540・256 spp・2.8 万三角形・HDRI | 1.64 秒 | 2.43 秒 | 2.36 秒 | **1.85** |
| `features.blend` 960×540・256 spp | 1.50 秒 | 1.74 秒 | 2.44 秒 | 3.43 |
| `heavy.blend` 1920×1080・128 spp・**162 万三角形** | 2.73 秒 | **3.21 秒** | 5.73 秒 | 2.78 |

- Cycles の時間は同じ Blender の中で 2 回描画した **2 回目**（カーネル読み込みを除外）。
  シーン同期と画像保存を含みます。デノイズなしの Cycles は `test.blend` で 1.78 秒。
- 小さいシーンではほぼ同じ速さ、三角形が多いシーンでは blendrt が約 1.8 倍速い、という結果です。
- 光源ごとの明るさ（リニア値）は Cycles と **0〜1.7% 以内** で一致（後述の校正）。

速くなる理由は、Cycles の方がはるかに多くの機能（ライトツリー、ボリューム、OSL、
SSS、ヘアなど）を毎サンプル考慮しているのに対し、blendrt は必要なものだけを
1 つのカーネルにまとめているためです。機能を増やせばその分遅くなります。

---

## 2. 使い方

```
blendrt <scene.blend> [-o out.png] [オプション]

  -o, --output <file>    出力 PNG（既定: render.png）
  -s, --samples <n>      サンプル数（既定: .blend の Cycles 設定。未設定なら上限 1024）
      --scale <pct>      解像度の倍率（%）
      --denoise <mode>   auto | oidn | atrous | off（既定 auto）
      --exr <file>       トーンマップ前のリニア画像を EXR で保存
      --info             シーンの中身を表示するだけ
      --scene <name>     描画するシーンの名前（既定: ファイル内の最初のシーン）
      --progress         進捗を「PROGRESS 済み 全体」の行で標準エラーに出す（アドオン用）
      --no-png           PNG を保存しない（--exr か --raw と一緒に使う）
      --size <w> <h>     出力のピクセル数を直接指定
      --view <33 個の数> カメラの代わりにこの視点で描く（アドオンのビューポート用）
                         視点→ワールド行列 16、投影行列 16（どちらも行優先）、ニアクリップ
      --raw <file>       リニア画像を float32 RGBA の生データで保存（上の行から）
```

環境変数:

| 変数 | 意味 |
|---|---|
| `BLENDRT_OIDN` | `libOpenImageDenoise.dylib` の場所（既定は Blender.app 同梱のもの） |
| `BLENDRT_OCIO_LUTS` | AgX の LUT があるフォルダ（既定は Blender.app 同梱のもの） |
| `BLENDRT_VERBOSE=1` | `--info` でマテリアル・ライト・カメラの中身も表示 |
| `BLENDRT_DEBUG=1` + `BLENDRT_REGION=x0,y0,x1,y1` | パスが終わった理由の割合を表示（デバッグ用） |
| `BLENDRT_FASTMATH=1` | シェーダーを fast-math でコンパイル（既定は safe） |

### Blender のアドオンとして使う

レンダーエンジンの一覧に「blendrt」が増え、F12 の描画結果がそのまま Blender の画像エディタに出ます。
3D ビューのシェーディングを「レンダー」にすると、ビューポートにも blendrt の絵が出ます。

```
./addon/build.sh        # Rust をビルドして dist/blendrt-0.1.0.zip を作る
```

Blender の「編集 → プリファレンス → エクステンション → ▼ → ディスクからインストール」で
`dist/blendrt-0.1.0.zip` を選び、レンダープロパティのレンダーエンジンを **blendrt** にします。

仕組み（段階 2）: Rust の blendrt を Python モジュール **`blendrt_core`**（PyO3、abi3）にして
Blender の中で動かします。

- **形状・ライト・カメラは Blender が評価した後のもの**を depsgraph から集め、numpy 配列のまま渡します
  （`addon/blendrt/export.py`）。メッシュは `to_mesh()` / 評価後のメッシュの `loop_triangles` と
  `corner_normals` を使うので、**モディファイア・ジオメトリノード・カーブ・テキスト・メタボール、
  シャープ辺・カスタム法線、アニメーション（Ctrl+F12）**がそのまま反映されます。
  三角形化も Blender と同じです。同じメッシュは 1 回だけ渡し、インスタンスは行列で置きます。
- **マテリアルとワールド**だけは、使われているものを小さな `.blend` に書き出し
  （`bpy.data.libraries.write`、画像は絶対パス）、CLI と同じノード解釈（scene.rs）で読みます。
- F12: 16 サンプルずつ描いて進捗を出し（Esc で中止）、デノイズしたリニア EXR を描画結果に読み込みます。
  表示変換（AgX など）・露出・ガンマは **Blender 側の色管理**がかけます。
- **レンダープレビュー**: GPU のシーン（アクセラレーション構造）を持ち続け、視点が変わったときは
  累積だけやり直して 1, 2, 4, 8, 16 … サンプルと足しながら表示し、最後にデノイズします。
  シーンが変わったときだけ集め直します（形状が変わっていないメッシュの配列は使い回す）。
  透視・平行投影・カメラ視点（ズームやずらしを含む）に対応。
  サンプル数（既定 64）と解像度（100 / 50 / 25%）はサンプリングパネルで変えられます。
- サンプル数・バウンス数・クランプ・Filter Glossy・ピクセルフィルタ幅は **Cycles の設定をそのまま使います**
  （blendrt 用のパネルに同じ値が出ます）。デノイズの方式は blendrt 用の設定です。
- OIDN と AgX の LUT は、動いている Blender に同梱のものを自動で使います。

速さ（M3 Max、Blender 5.3）:

| | 段階 1（実行ファイルを起動） | 段階 2（Blender の中で動かす） |
|---|---|---|
| test.blend F12（960×540・64 spp） | 約 1.2 秒 | 約 0.7 秒 |
| heavy.blend F12（1920×1080・128 spp・162 万三角形） | — | 3.8 秒（集める 0.49・GPU 準備 0.14・描画 2.73・デノイズ 0.28） |
| レンダープレビュー: 視点を変えてから最初の絵 | 約 0.7 秒（16 spp を描き終えるまで出ない） | **約 0.12 秒**（1 spp）、64 spp + デノイズまで 1.6 秒 |
| レンダープレビュー: オブジェクトを動かしてから最初の絵 | 約 0.7 秒 | 約 0.15 秒 |

Cycles との差（0〜255 の平均絶対誤差）は CLI と同じです（test 1.76、features 3.42、heavy 2.69）。

アドオンの制限:
- **マテリアル・ワールドの値のアニメーション**は入りません（元データを書き出すため。形状・ライト・カメラは入る）。
- ヘア（Curves）、ポイントクラウド、ボリューム、グリースペンシルは描きません（警告を出す）。
- ボーダー描画、ビューレイヤーごとの描画、パス（法線・深度など）、透過フィルムには未対応です。
- マテリアルプレビュー表示は EEVEE で代用し、マテリアルのプレビュー球は描きません。
- `blendrt_core` を作り直したら Blender を再起動してください（読み込み済みの Python 拡張は入れ替えられない）。

### 必要なもの
- Apple Silicon の Mac（M3 以降でハードウェア RT。M1/M2 でも Metal のレイトレーシング API 自体は使えるはずですが未検証）
- Rust 1.85 以降
- Blender（任意）: インストールされていれば **OIDN と AgX の LUT を自動で借ります**。
  無くても自前の À-Trous デノイザーと AgX 近似式で動きます。

---

## 3. 全体の構成

```
src/
  main.rs                 CLI、全体の流れ
  blend.rs                .blend の汎用リーダー（SDNA を読む）
  scene.rs                .blend → レンダリング用シーン（メッシュ・マテリアル・ライト…）
  math.rs                 行列・ベクトル
  metal.rs                GPU バッファ、アクセラレーション構造、ライトの単位換算、ディスパッチ
  shaders/pathtrace.metal パストレーサー本体（MSL、約 1,200 行）
  denoise.rs              OIDN（dlopen）と À-Trous
  post.rs                 表示変換（AgX / Standard / PBR Neutral）と PNG/EXR 保存
  host.rs                 アドオンから受け取った形状・ライト・カメラでシーンを組み立てる
  lib.rs                  ライブラリとしての入口（CLI と py/ から使う）
py/
  src/lib.rs              Python モジュール blendrt_core（PyO3）: Scene / Renderer
addon/
  blendrt/__init__.py     Blender アドオン（レンダーエンジン、F12、レンダープレビュー、パネル）
  blendrt/export.py       評価後のシーン（depsgraph）を blendrt_core.Scene に詰める
  blendrt/blender_manifest.toml
  build.sh                blendrt_core をビルドしてエクステンションの zip を作る
scenes/
  make_test_scene.py      検証用シーンを Blender で作るスクリプト
  make_features_scene.py  機能テスト用シーン
  make_heavy_scene.py     速度比較用シーン
  make_calib.py           光源の単位校正用シーン（Cycles の画像も出す）
  render_cycles.py        Cycles で参考画像を出し、時間を測る
```

処理の流れ:

```
.blend ──(blend.rs)──> ブロック + SDNA
        ──(scene.rs)──> ワールド座標の三角形 / Principled パラメータ / ライト / カメラ / ワールド
        ──(metal.rs)──> GPU バッファ + MTLAccelerationStructure
        ──(pathtrace.metal × spp 回)──> 累積バッファ（色・アルベド・法線）
        ──(denoise.rs)──> OIDN
        ──(post.rs)──> AgX → PNG
```

---

## 4. .blend の読み方（blend.rs）

.blend は「ファイルブロック」の並びです。各ブロックに「中身が何の構造体か（SDNA 番号）」と
「保存時のメモリアドレス」が付いていて、最後の `DNA1` ブロックに**全構造体のレイアウト表（SDNA）**
が入っています。SDNA を読めば、Blender のどのバージョンでもフィールドを名前で引けます。

```rust
let me = ob.deref("data")?;                 // Object.data → Mesh
let n  = me.i32_or("totvert", 0);
let mats = me.deref_bytes("mat");           // Material** の配列
for n in nodetree.listbase("nodes") { ... } // ListBase をたどる
```

Blender 5.x で変わった点（実ファイルを解析して対応）:

1. **ヘッダ**が `BLENDER17-01v0503`（17 バイト）になり、ブロックヘッダが 32 バイト（長さが 64bit）に。
   旧形式 `BLENDER-v405`（24 バイトのヘッダ）にも対応しています。
2. **ポインタ値が「ID の中でだけ一意」**になった。同じアドレスが別のメッシュにも出てくるので、
   ポインタ解決は「参照元と同じ ID に属するブロック」→「ファイル全体」の順に探します。
   （これに気づかず最初は別のメッシュの頂点を読んでいました）
3. メッシュの頂点・UV などが `CustomData` から **`AttributeStorage`** に移った。
   `position`（float3/頂点）、`.corner_vert`（int/コーナー）、`UVMap`（float2/コーナー）、
   `sharp_face`（bool/面、単一値の場合あり）、`material_index` などを名前で読みます。
   4.x の `CustomData` 形式も読めます。
4. ライトの強さは `energy_new` に入っている（`energy` は旧バージョン互換用の別の値）。

zstd 圧縮された .blend もそのまま読めます。

---

## 5. シーン抽出（scene.rs）

- **オブジェクト**: シーンのマスターコレクションから再帰的に集める。`hide_render` のオブジェクト、
  レンダリング無効のコレクションは除外。**コレクションインスタンス**は展開。
- **変換**: `loc/rot/scale` とデルタ変換、全回転モード（オイラー 6 種・クォータニオン・軸角）、
  親子（`parentinv` 込み）を Blender と同じ順で合成。
- **メッシュ**: 角度重み付きの頂点法線（Blender と同じ）、面ごとのスムーズ/フラット、
  負のスケールでの巻き順反転、複数マテリアルスロット、オブジェクトリンクのマテリアル。
  多角形は Blender と同じく **四角形は 0-2 対角線（凹なら 1-3）、5 角形以上は耳切り法**で三角形化。
- **マテリアル**: ノードツリーをたどって Principled BSDF 相当のパラメータにまとめる。

| ノード | 扱い |
|---|---|
| Principled BSDF | ベースカラー・メタリック・ラフネス・IOR・アルファ・透過・スペキュラー（レベル/ティント）・コート・発光 |
| Diffuse / Glossy / Glass / Refraction / Emission / Transparent | Principled の特殊な場合として変換 |
| Mix Shader | 透明 BSDF との混合はアルファに、それ以外はパラメータの線形補間で近似 |
| Add Shader | 「BSDF + 発光」の形を正しく扱う |
| Image Texture | ベースカラー・メタリック・ラフネス・アルファ・発光色に接続可。パック画像・sRGB/Non-Color・補間（最近傍/線形）・拡張（繰り返し/延長/クリップ/ミラー） |
| Normal Map | タンジェント空間 |
| RGB / Value / Reroute | 値として評価 |
| World: Background + Environment Texture | 正距円筒 HDRI、Mapping ノードの Z 回転 |

---

## 6. レンダラー（pathtrace.metal）

### 交差判定
全三角形をワールド座標に展開して 1 つの `MTLPrimitiveAccelerationStructure` にし、
カーネル内で `intersector<triangle_data>` を使います。M3 以降は GPU のレイトレーシング
ハードウェアがそのまま効きます。影レイは `accept_any_intersection(true)` で最初の当たりで打ち切り。

### サンプリング
Owen スクランブル付き Sobol（Burley 2020 のハッシュ法）。次元ごとに独立にスクランブルするので
低ディスクレパンシーの恩恵を受けつつ相関が出ません。ピクセルフィルタは Cycles と同じ
Blackman-Harris（幅 1.5 px、Cycles と同様に 2 倍の範囲）を逆 CDF 表で重点サンプリング。

### BSDF（Principled 風）
| ローブ | モデル |
|---|---|
| 拡散 | Lambert（スペキュラーで反射された分を差し引く） |
| 誘電体スペキュラー | GGX + Schlick。F0 = ((IOR−1)/(IOR+1))² × 2 × スペキュラーレベル × ティント |
| 金属 | GGX + Schlick（F0 = ベースカラー） |
| ガラス | GGX 誘電体 BSDF（Walter 2007 / PBRT-v4）、正確なフレネル、反射と屈折を確率で選択 |
| コート | GGX 誘電体を上に重ね、下の層をフレネル分だけ減衰 |

- GGX は可視法線分布のサンプリング（Dupuy & Benyoub 2023 の球冠法）。
- 多重散乱によるエネルギー損失を補正（Cycles の multiscatter GGX に相当する明るさにする）。
- ラフネス 0 も含めて全部を同じ式で扱う（α の下限 10⁻⁴）。
  → **注意点**: α² = 10⁻⁸ だと float32 では `c²(α²−1)+1` が 0 に潰れて D = ∞ になる。
  `sin² + cos²·α²` の形で計算して回避（最初はこれでガラスのパスの 9 割が死んでいました）。

### 光源
| 種類 | 実装（Cycles と同じ単位換算） |
|---|---|
| 点光源 | 放射強度 I = P / 4π。半径ありは球光源（放射輝度 I/πr²、見える立体角で円錐サンプリング） |
| スポット | 点光源 + 円錐の減衰（smoothstep でぼかし） |
| サン | 放射照度 S。角度ありは円錐内一様（放射輝度 S / (π sin²θ)） |
| エリア | 放射輝度 P / (πA)、片面。矩形・正方形・円・楕円 |
| 発光メッシュ | 三角形を「面積 × 発光の明るさ」で重点選択 |
| 環境マップ | 輝度 × sinθ の 2D 分布で重点サンプリング |

光源サンプリングと BSDF サンプリングを**多重重点サンプリング（パワーヒューリスティック）**で合成。
ライト・環境・発光面それぞれに MIS の重みを付けています。

### Cycles に合わせた細部
- ライトはカメラから直接は見えない（反射・屈折には映る）
- **Filter Glossy**（既定 1.0）: 粗い反射の後のガラス・光沢をぼかしてコースティクスを収束させる。
  Cycles と同じ式 `α ≥ ½·√(1 − pdf_min)`。
- **クランプ**: 間接光 10（既定）。「1 回の反射で届いた光」までを直接光として扱う（Cycles と同じ分類）。
- **ensure_valid_specular_reflection**: ノーマルマップで法線が傾いても反射方向が面の下に潜らないよう補正。
- バウンス上限: 全体 12、拡散 4、光沢 4、透過 12、透明 8（.blend の設定を読む）。
- 4 バウンス目以降はロシアンルーレット。
- 自己交差回避は Wächter & Binder（Ray Tracing Gems 6 章）の整数オフセット。

### デノイズ用の補助画像
アルベドと法線は「最初の粗い面」で取る（鏡面やガラスは通り抜けて、その先の面の色に
通過した色を掛ける）。Cycles と同じ考え方で、ガラス越しの細部が OIDN でつぶれにくくなります。

---

## 7. 色管理（post.rs）

- **AgX**: Blender の設定（`config.ocio`）と同じ処理を自前で実行します。
  `Rec.709 → E-Gamut 行列 → log2 割り当て [−12.47393, 12.52607] → AgX_Base_sRGB.cube（四面体補間）→ Rec.1886 デコード → sRGB`。
  LUT は Blender.app から読むので、**AgX の出力は Blender と一致**します（暗部の空で 60.9 vs 60.8）。
  見つからない場合は Troy Sobotka の AgX を多項式で近似した式を使います。
- Standard、Khronos PBR Neutral、Raw にも対応。露出・ガンマも反映。
- Filmic は AgX で代用。ルック（Punchy など）は未対応。

---

## 8. 検証方法

1. `scenes/make_test_scene.py` などで Blender から .blend を作る
2. `scenes/render_cycles.py` で Cycles の参考画像と時間を取る
3. blendrt で同じファイルを描画し、領域ごとの平均値と全体の平均絶対誤差を比べる

光源の単位は `scenes/make_calib.py` で、灰色の床を真上から平行投影で撮り、
Standard 変換のリニア値を比較しました:

| 光源 | blendrt / Cycles |
|---|---|
| 点（半径 0） | 0.998〜1.006 |
| 点（半径 0.5） | 1.014〜1.032（Cycles の Soft Falloff 分） |
| スポット | 1.000〜1.006 |
| サン（角度 0 / 20°） | 0.998〜1.005 |
| エリア（正方形） | 0.999〜1.006 |
| エリア（円） | 0.983〜1.002 |
| 発光メッシュ | 1.000〜1.006 |

---

## 9. できないこと・既知の差

- **CLI では**モディファイア（サブディビジョン、ミラー、配列…）は適用されない。.blend には評価前のメッシュ
  しか入っていないため。読み込み時に警告を出します → Blender で適用してから保存するか、アドオンを使ってください
  （アドオンは評価後の形状を受け取るので効きます）。
- CLI ではカーブ・テキスト・メタボールも未対応（アドオンでは描ける）。ポイントクラウド・ボリューム・ヘアはどちらも未対応
- 未対応のシェーダー: SSS（拡散として扱う）、シーン、異方性、薄膜、ボリューム、OSL、
  ベイク以外の手続き型テクスチャ（Noise / Voronoi / Mix など）。ノードの値は既定値で代用します。
- CLI ではシャープ辺・カスタム法線は無視（面ごとのスムーズ設定のみ）。アドオンでは Blender が解決したコーナー法線を使う
- タンジェントは三角形ごとに UV から計算（MikkTSpace ではない）
- ライトの Soft Falloff、ライトリンク、ライトグループ、モーションブラー、パノラマカメラは未対応
- 光源が 9 個以上のときは一様に 1 個選ぶ（Cycles はライトツリー）ので、多光源シーンはノイズが多め
- アルファの影はアルファ付きマテリアルがあるときだけ考慮
- テクスチャはミップマップなし（サンプル数で平均されるので通常は問題なし）

---

## 10. これから足すなら

- **サブディビジョンサーフェスの実装**（Catmull-Clark。実ファイルで一番効く）
- 手続き型テクスチャ（Noise / Voronoi / Gradient）と Mix / Math ノードを GPU 側の小さなノード VM に
- ライトツリー（多光源）
- MikkTSpace タンジェント
- インスタンスを `MTLInstanceAccelerationStructure` で持つ（大量の複製でメモリ節約）
- ウィンドウを開いてプログレッシブ表示
