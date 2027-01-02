# Utsuroi (blendrt): a Rust + Metal path tracer for the light of Japanese rooms

[日本語](README.md) | **English**

**Utsuroi** (うつろい, "gradual change", as of light or seasons) is a renderer for the light of Japan: morning sun through paper screens, the flame of a paper lantern, moonlight.
It runs on Apple Silicon Macs and works inside Blender as a render engine add-on, for final renders (F12) and the rendered viewport.

It computes materials such as washi paper, tatami, lacquer and gold leaf, and fog, snow and moonlit skies, from how light behaves.
Lens models based on real designs and the colors of film stocks let you shoot a scene the way you would with a camera.

For the final image, you can choose between two denoisers: OIDN, and the AI denoiser DEYES. DEYES takes longer, but keeps fine detail such as the thin bars of a paper screen or the weave of tatami
(you download its weights file separately). Denoising runs entirely on your Mac, and no image is sent over the internet. Night scenes with many lamps also start out with less noise before denoising.

Under the hood, Utsuroi is a path tracer written in Rust, using Metal hardware ray tracing. It reads `.blend` files directly, so it can also render from the command line without opening Blender.
Light units, materials and color handling started out matched to Cycles, so many scenes made for Cycles render as they are.

![A shoin room lit by morning sun through paper screens](docs/shoin.png)

Denoising at 16 samples per pixel (enlarged). From left: no denoising, OIDN, DEYES, and a 768-sample reference. DEYES keeps the bars of the paper screen better; OIDN is closer to the reference on the fine colors of the mother-of-pearl flowers.

![From left: no denoising, OIDN, DEYES, reference](docs/deyes.png)

The add-on is on the [releases page](https://github.com/kamemamo/blendrt/releases/latest). To use the command line:

```bash
cargo build --release
./target/release/blendrt scenes/test.blend -o render.png -s 256
```

> **Names.** "Utsuroi" is the name shown in Blender. The command, the files and the saved settings are still called `blendrt`, so that older `.blend` files keep working.

This page is an overview. The [Japanese README](README.md) is the full document, with the design notes, formulas, measurements and known differences for every feature.
The [manual](https://kamemamo.github.io/blendrt/) shows what each add-on setting does, with pictures. It is in Japanese only.

## Gallery

The main test scene is a *shoin*, a traditional reception room, loosely based on a room in the Katsura Imperial Villa in Kyoto.

**Morning.** The picture at the top of this page. The only light is sunlight coming through the paper screens (*shōji*).

**Night.** One oil lamp in a paper lantern (a 0.5 cd flame) and the moon outside, at real-world brightness.

![The same room at night, lit by a paper lantern](docs/shoin_yoru.png)

**Gold screen.** The same lantern, reflected by a folding screen covered in gold leaf.

![A gold folding screen in lantern light](docs/shoin_kinbyobu.png)

**Lacquer and mother-of-pearl.** The colors of the shell come from thin-film interference, computed per wavelength.

![A black lacquer box inlaid with mother-of-pearl](docs/shoin_raden.png)

**Autumn.** Leaf colors are computed from the amounts of chlorophyll, carotenoids and anthocyanin. The polished veranda reflects the garden.

![An autumn garden seen from the room](docs/shoin_momiji.png)

**Winter in Hokkaido.** Full moon over a railroad crossing. Each lamp type has its own spectrum, and ice crystals in the air form light pillars.

![A snowy railroad crossing at night](docs/fumikiri.png)

**Motion blur.** Pinwheels turning at different speeds. From top: frozen, 1/60 s, 1/15 s.

![Pinwheels at three shutter speeds](docs/motion.png)

There are more pictures in the [Japanese README](README.md) and in [`docs/`](docs).

## Requirements

- An Apple Silicon Mac. M3 or later has hardware ray tracing. It has been run on M1 Max, M3 Max and M6; M2 is untested. On surface-only scenes, M1 Max ran at about a quarter of the speed of M3 Max.
- Rust 1.85 or later.
- Blender is optional for the command line. If it is installed, Utsuroi uses the OIDN library and AgX tables that ship with it.
  Without it, a built-in À-Trous denoiser and an AgX approximation are used instead.
- Optional: the weights of the [DEYES](https://github.com/vibe007/DEYES) denoiser. They are not included. Download `deyes_default.pt` (215 MB) from
  [Hugging Face](https://huggingface.co/vv1233/DEYES) and put it in `~/Library/Application Support/blendrt/`, or pick the file in the add-on. The weights are under the DINOv3 License, which has its own restrictions.
  DEYES runs on the GPU of your Mac, without PyTorch, and is used for final renders only.
- Blender is needed to build and use the add-on. Development and testing are done on Blender 5.3.

## Command line

```bash
blendrt scene.blend -o out.png                 # use the settings saved in the file
blendrt scene.blend -o out.png -s 512          # set the number of samples
blendrt scene.blend --size 1920 1080 --exr out.exr
blendrt scene.blend --info                     # list the scene contents, no rendering
```

The most useful options are below. `blendrt --help` prints all of them, in Japanese.

| Option | Meaning |
|---|---|
| `-o, --output <file>` | Output PNG (default `render.png`) |
| `-s, --samples <n>` | Samples per pixel (default: the Cycles setting in the file) |
| `--size <w> <h>`, `--scale <pct>` | Output size in pixels, or as a percentage |
| `--denoise <mode>` | `auto`, `oidn`, `fast`, `deyes`, `atrous` or `off`. `auto` and `oidn` clean the albedo and normal guides first for a better result; `fast` skips that step. `deyes` is slower and usually keeps more detail, but needs a weights file (see Requirements) |
| `--exr <file>`, `--raw <file>` | Also save the linear image, before the view transform |
| `--no-png` | Do not write a PNG (use with `--exr` or `--raw`) |
| `--scene <name>` | Which scene to render (default: the first one in the file) |
| `--spectral`, `--rgb` | Force spectral or RGB rendering |
| `--caustics <n>` | Photon-mapped caustics, with `n` photons per sample |
| `--guide <x>` | Path guiding. `x` is the probability of using the learned direction (0 = off) |
| `--ghosts <n>` | Lens ghosts, when the camera uses a lens design |
| `--diffraction <x>` | Aperture diffraction (starbursts). 1 = the physical amount |
| `--film <name>` | Film look: `k64`, `e100d`, `v50`, `p100f`, `5254` or `none` |
| `--pl <degrees>` | Compute polarization and put a polarizing filter on the lens. 0 removes reflections from water and floors. Other angles can darken a blue Sky Texture sky |
| `--night-eye <x>` | How the eye sees in the dark (0 to 1) |
| `--day <start> <end> <n>` | Render up to 16 times of day in one run |
| `--noise <file.exr>` | Measure the noise of each pixel. Prints a summary, and writes an EXR and a color-coded PNG |
| `--adaptive <x>` | Stop early where the image is already clean, and keep sampling the rest. `x` is the allowed difference on a 0–255 scale (start with 1; lower is cleaner and slower). `-s` becomes the upper limit. Cannot be combined with `--share` or `--day` |
| `--double` | Render at twice the width and height with a quarter of the samples, denoise, then scale down. Keeps thin lines and patterns better in fairly clean scenes; can be worse in noisy scenes at low sample counts. May take about 10% longer and uses more memory (about 2× at 1920×1080). Cannot be combined with `--noise`. |
| `--share`, `--worker <host>` | Split one image across several Macs |
| `--version` | Version number and build key. Macs that render together need the same build key |

Options whose default is not listed here generally follow what is saved in the `.blend` file.

### Sample scenes

`scenes/` contains small test scenes and several versions of the shoin room. The heavier ones, such as the seasonal gardens, are not in the repository. Generate them with the scripts in the same folder:

```bash
/Applications/Blender.app/Contents/MacOS/Blender -b --factory-startup -P scenes/make_motion_scene.py -- pinwheels.blend 15
./target/release/blendrt pinwheels.blend -o pinwheels.png -s 256
```

## Blender add-on

Download `blendrt-0.2.5.zip` from the [releases page](https://github.com/kamemamo/blendrt/releases/latest), or build it yourself:

```bash
./addon/build.sh        # builds dist/blendrt-0.2.5.zip
```

1. In Blender, open **Edit > Preferences > Get Extensions**, open the menu at the top right, choose **Install from Disk**, and pick the zip.
2. In the render properties, set the render engine to **Utsuroi**.

Then use F12, animation rendering (Ctrl+F12) and the Rendered viewport as usual.

- **Geometry, lights and cameras** come from Blender after evaluation, so modifiers, geometry nodes, curves, text and animation all work.
- **Materials and the world** are read by the same node code as the command line.
- **Cycles settings** are reused where they exist: samples, bounces, clamping, light tree, motion blur, light linking and so on.
- **Early stopping** (off by default) ends sampling where the denoised image has settled. At equal error it was about 2.2 times faster in a daylight room and 1.6 times faster on a lacquer box, but gave no gain in a night scene with many small lights.
- **Passes**: combined, depth, mist, position, normal, UV, object and material index, denoising data and light groups. Transparent film and render borders work too.

### Panel names

The panels that Utsuroi adds are **in Japanese only**. These are the main ones. In Blender, most labels end with （Utsuroi）.

| Where | Label | What it is |
|---|---|---|
| Render | Utsuroi の光 | Utsuroi light effects (the parent of the next ones) |
| | 霧（光の筋） | Fog with light shafts |
| | ブルーム / 光芒 | Bloom / starburst streaks |
| | 絞りの回折 | Aperture diffraction |
| | レンズと分光 | Lens effects and dispersion |
| | スペクトル | Spectral rendering |
| | 偏光（PL フィルター） | Polarization and polarizing filter (cuts reflections, darkens the blue sky) |
| | フィルムで撮る | Film stocks |
| | 夜の目 | Night vision of the eye |
| | コースティクス（光子） | Caustics (photons) |
| Render | モーションブラー | Motion blur |
| Render > サンプリング (Sampling) | 早く止める | Early stopping |
| Render > サンプリング (Sampling) | 2 倍で描いて縮める | Render at 2× and scale down |
| Render > サンプリング (Sampling) | 光の来る向きの学習 | Path guiding |
| | 一日を一度に描く | Several times of day in one render |
| | ほかの Mac と分けて描く | Share the render with other Macs |
| Camera | レンズの設計 | Lens designs |
| Camera | ピントの工夫 | Tilt, and focus pull during the exposure |
| World | 月夜 / 薄明 | Moonlit sky / twilight sky |
| World | 空気 / 光柱 / 雨 | Air clarity and fog / light pillars / rain ripples |
| Material | 和紙 / い草 / 織物 | Washi paper / tatami rush / woven cloth |
| | 磨いた板 / 土壁 | Polished wood / earthen wall |
| | 漆 / 螺鈿 / 箔 / 唐紙 | Lacquer / mother-of-pearl / metal leaf / mica-printed paper |
| | 釉薬 | Ceramic glaze |
| | 雪 / 濡れ | Snow / wet surfaces |
| | 葉 / 花びら / 蛍の光 | Leaves / petals / firefly glow |
| Material, Light | 灯の種類 | Lamp type (its spectrum) |

## Features

### Shared with Cycles
- Principled BSDF: Oren–Nayar diffuse, GGX with multiple-scattering compensation, F82 metal, glass, coat, sheen, thin film, anisotropy, and three subsurface methods
- Point, spot, sun and area lights, emissive meshes, HDRI, all four Sky Texture models, light tree, light and shadow linking, light groups
- With nine or more lights, several light candidates are compared (including the surface's material) before the shadow ray is traced, which reduces noise in night scenes with many lamps
- Homogeneous and procedural volumes, with the five Cycles phase functions
- Procedural and image textures, bump, normal maps, ambient occlusion, bevel, displacement and adaptive subdivision
- Motion blur for moving, rotating, scaling and deforming objects and for camera movement
- Depth of field with polygonal bokeh

### Only in Utsuroi
- **Japanese materials**, computed from their structure: washi, tatami, woven silk, polished and weathered wood, earthen walls, urushi lacquer, mother-of-pearl, gold and silver leaf, mica printing, and ceramic glazes, including a model of the kiln firing
- **Nature and seasons**: snow, wet ground and puddles, autumn leaves, cherry blossoms, hydrangeas, fireflies and fireworks
- **Skies and air**: moonlight with 9,096 stars, twilight, air clarity from temperature and humidity, fog, light pillars and ice halos
- **Light sources**: candle and oil flames that flicker, and the spectra of real lamp types (sodium, mercury, fluorescent, LED)
- **Lenses**: 15 built-in lens designs traced surface by surface, with aberrations, vignetting, dispersion and ghosts. If the sensor is larger than the image circle of a built-in lens, the panel warns you and offers a button that shrinks the sensor to fit. Other designs can be loaded from pbrt-style `.dat` files
- **Film**: models of Kodachrome 64, Ektachrome 100D, Velvia 50, Provia 100F and the Eastman 5254 motion picture negative. They are approximations, not official profiles
- **Rendering methods**: spectral rendering, photon-mapped caustics, path guiding, sampling of light through paper screens, and polarization

Some material settings are based on measurements or published models. Others were chosen by eye. The Japanese README says which is which for each feature.

## Speed

![Left: Utsuroi. Right: Cycles](docs/compare.png)

Measured on an M3 Max with macOS 27 and Blender 5.3. Times include loading, denoising and saving. The Cycles time is a second render in the same session, on the GPU.

| Scene | Utsuroi | Cycles | Mean absolute difference (0–255) |
|---|---|---|---|
| `test.blend`, 960×540, 256 spp | 2.96 s | **2.27 s** | 1.03 |
| `features.blend`, 960×540, 256 spp | **2.11 s** | 2.27 s | 0.58 |
| `heavy.blend`, 1920×1080, 128 spp, 1.62 M triangles | **3.80 s** | 5.26 s | 0.64 |

The Utsuroi and Cycles times were measured at different points in development. Which renderer is faster depends on the scene.

## Sharing a render between Macs

One image can be split across several Macs on the same network, from the command line or from F12.

```bash
# On each helping Mac. The rendering Mac shows the key when you use --share
BLENDRT_SHARE_KEY=<key> ./blendrt --worker mymac.local
# On the rendering Mac
blendrt scene.blend --share -o out.png
```

Samples are handed out according to each Mac's speed, and helpers can join or drop out at any time. All Macs need the same version of `blendrt`.
Helpers try Thunderbolt first, then wired Ethernet, USB and Wi-Fi, and both sides show which one is in use.
**The traffic is not encrypted**, so use this only on a home network you trust or over a direct Thunderbolt connection.

## Limitations

- macOS on Apple Silicon only. The interface, command-line help and manual are in Japanese.
- Not supported: OSL, hair, point clouds, Grease Pencil, OpenVDB volumes, panoramic cameras, Cryptomatte, AOVs, vector passes, and separate light passes such as diffuse and glossy.
- The command line applies only common mesh modifiers (subdivision, mirror, array, solidify, boolean, weld and a few others). It skips geometry nodes and does not render curves or text. The add-on handles all of these.
- Motion blur does not cover moving lights, changing focal length or the viewport. From the command line it covers keyframed objects, their parents and the camera, but not deformation.
- Some Utsuroi effects cannot be combined. When this happens, a warning usually says what was skipped.

## How it is organized

| Path | Contents |
|---|---|
| `src/blend.rs`, `src/scene.rs`, `src/scene/` | Reading `.blend` files, modifiers and shader nodes |
| `src/metal.rs`, `src/shaders/` | GPU setup and the path tracing kernels |
| `src/lens.rs`, `src/film.rs`, `src/night.rs`, … | One file per feature |
| `addon/`, `py/` | The Blender add-on and its Python module |
| `scenes/`, `tools/` | Scene generators, and scripts that check results against independent calculations |

Code comments and commit messages are in Japanese. In the Japanese README, 段階 N ("stage N") is the number of the development step in which a feature was added.

[Pinto](https://github.com/kamemamo/pinto) is a sister add-on with just the click-to-focus camera tool. It works with Cycles and EEVEE.

## License

**GPL-3.0-or-later**. See [LICENSE](LICENSE).

Parts of the code are ported from Blender (GPL-2.0-or-later) and Cycles (mostly Apache-2.0).
[THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) (in Japanese) lists the ported code, bundled data and Rust libraries with their copyright notices. It also notes the data whose terms are not yet confirmed: the star catalog and some lens data.

Product names such as Kodachrome, Velvia and Blender belong to their owners. This project is not affiliated with them.
