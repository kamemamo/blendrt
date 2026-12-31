# 借りたコード・データとライセンスの一覧

Utsuroi（リポジトリの中の名前は blendrt）そのもののライセンスは **GPL-3.0-or-later** です（全文は [LICENSE](LICENSE)）。
Blender（GPL-2.0-or-later）と Cycles（主に Apache-2.0）のコードを移した所があり、両方の条件に合うのがこのライセンスだからです。

この一覧には、ほかの人が作ったものと、その著作権表示とライセンス文を載せます。配るときは、この一覧と LICENSE を必ず付けます
（`addon/build.sh` がアドオンの zip に入れます）。移したコードの著作権は、元の作者にあります。

- 1〜5 章は手で書いたものです。コードやデータを借りたら、ここに足します
- 6 章から後は `python3 tools/licenses.py` が作ります。`Cargo.lock` を変えたら動かします

## 1. 移したコード

どれも、元の C++ などを Rust か Metal に書き直し、Utsuroi のデータの形に合わせて変えてあります（**元のままではありません**）。
「Blender の」は [Blender](https://projects.blender.org/blender/blender) 5.3 のソースの場所、「Cycles の」はその中の `intern/cycles/` からの
場所です。

| このリポジトリのファイル | 元 | 著作権表示 | ライセンス |
|---|---|---|---|
| `src/scene/modifiers.rs` | Blender の `modifiers/intern/MOD_*.cc`・`blenkernel/intern/mesh_mirror.cc` | Blender Authors | GPL-2.0-or-later |
| `src/scene/polyfill.rs` | Blender の `mesh_tessellate.cc`・`polyfill_2d.cc` | Blender Authors | GPL-2.0-or-later |
| `src/scene/curves.rs` | Blender の `blenkernel/intern/colortools.cc` | Blender Authors | GPL-2.0-or-later |
| `src/scene/curves.rs` | Cycles の `blender/util.h` | Blender Foundation | Apache-2.0 |
| `src/scene/dice.rs` | Cycles の `subd/split.cpp`・`subd/dice.cpp` | 2011-2022 Blender Foundation | Apache-2.0 |
| `src/scene/nodes.rs` | Cycles の `kernel/tables.h`（CIE 1931 の等色関数の表） | 2011-2022 Blender Foundation | Apache-2.0 |
| `src/scene/nodes.rs`・`src/scene.rs`・`src/shaders/nodes.metal` | Cycles の `kernel/svm/blackbody.h`・`wavelength.h`・`wireframe.h` | 2009-2010 Sony Pictures Imageworks Inc., et al. / 2011-2022 Blender Foundation | BSD-3-Clause |
| `src/lighttree.rs`・`src/shaders/pathtrace.metal` | Cycles の `scene/light_tree.cpp`・`kernel/light/tree.h` | 2011-2022 Blender Foundation | Apache-2.0 |
| `src/displace.rs` | Cycles の `scene/mesh_displace.cpp` | Blender Foundation | Apache-2.0 |
| `src/bsdf_tables.rs` | Cycles の `scene/shader.tables` | 2011-2022 Blender Foundation | Apache-2.0 |
| `src/mikktspace.rs` | Blender の `intern/mikktspace/mikktspace.hh` | 2011 Morten S. Mikkelsen / 2022 Blender Authors | Apache-2.0 |
| `src/mikktspace.rs`（`fast_acosf`） | Cycles の `util/math_fast.h`（OpenImageIO から） | 2004 NVIDIA Corporation / 2008-2014 Larry Gritz / 2009-2014 Sony Pictures Imageworks Inc., et al. | BSD-3-Clause |
| `src/sky.rs` | Cycles の `scene/shader_nodes.cpp` | Blender Foundation | Apache-2.0 |
| `src/sky.rs`・`src/sky_hosek_data.rs` | Blender の `intern/sky/source/sky_hosek.cpp`・`sky_hosek_data.h` | 2012-2013 Lukas Hosek and Alexander Wilkie. All rights reserved. | BSD-3-Clause |
| `src/sky.rs` | Blender の `intern/sky/source/sky_single_scattering.cpp` | 2011-2020 Blender Authors | Apache-2.0 |
| `src/sky.rs` | Blender の `intern/sky/source/sky_multiple_scattering.cpp` | 2022 Fernando García Liñán / 2011-2025 Blender Authors | MIT |
| `src/shaders/nodes.metal` | Cycles の `kernel/svm/*.h`・`kernel/geom/object.h`・`util/hash.h`・`util/color.h`（下の 3 行のほか） | 2011-2022 Blender Foundation（`gabor.h` は 2024） | Apache-2.0 |
| `src/shaders/nodes.metal`（パーリンノイズ） | Cycles の `kernel/svm/noise.h`（Open Shading Language から） | 2009-2010 Sony Pictures Imageworks Inc., et al. / 2011-2022 Blender Foundation | BSD-3-Clause |
| `src/shaders/nodes.metal`（誘電体のフレネル） | Cycles の `kernel/closure/bsdf_util.h`（Open Shading Language から） | 2009-2010 Sony Pictures Imageworks Inc., et al. / 2011-2022 Blender Foundation | BSD-3-Clause |
| `src/shaders/nodes.metal`（ボロノイ） | Cycles の `kernel/svm/voronoi.h` | 2011-2022 Blender Foundation / (c) 2013 Inigo Quilez | Apache-2.0 と MIT |
| `src/shaders/pathtrace.metal`（F82・導体・薄膜のフレネル、GGX の多重散乱の補正） | Cycles の `kernel/closure/bsdf_util.h`・`bsdf_microfacet.h`（Open Shading Language から） | 2009-2010 Sony Pictures Imageworks Inc., et al. / 2011-2022 Blender Foundation | BSD-3-Clause |
| `src/shaders/pathtrace.metal`（`shift_cos_in`） | Cycles の `kernel/closure/bsdf.h`（Appleseed から） | (c) 2019 Francois Beaune, The appleseedhq Organization | MIT |
| `src/shaders/pathtrace.metal`（Oren-Nayar・空・光源・サブサーフェス・影の境目・AO・ベベル） | Cycles の `kernel/closure/bsdf.h`・`bsdf_oren_nayar.h`・`bssrdf.h`、`kernel/svm/sky.h`・`ao.h`・`bevel.h`、`kernel/light/point.h`・`spot.h` ほか、`kernel/integrator/subsurface_random_walk.h`・`subsurface_disk.h` ほか | 2011-2022 Blender Foundation | Apache-2.0 |
| `src/deyes.rs`（ネットワークの形と、重みを絵に当てる計算） | [DEYES](https://github.com/vibe007/DEYES) の `deyes/network.py`・`backbone.py`・`buffers.py`・`temporal.py`・`pyramid.py`。このうち `pyramid.py` は [NPPD](https://github.com/balintio/nppd) から | 2026 The DEYES authors / 2024 Martin Bálint | Apache-2.0 |
| `src/post.rs`（AgX の近似） | [Minimal AgX Implementation](https://iolite-engine.com/blog_posts/minimal_agx_implementation)（元の値は Troy Sobotka の [AgX](https://github.com/sobotka/AgX)） | (c) 2024 Missing Deadlines (Benjamin Wrensch) | MIT |
| `src/post.rs`（PBR Neutral） | [KhronosGroup/ToneMapping](https://github.com/KhronosGroup/ToneMapping) の `PBR_Neutral/pbrNeutral.glsl` | 元のファイルに表示なし（The Khronos Group のリポジトリ） | Apache-2.0 |

次のものは、論文・公開された式・動き方に合わせて書いたもので、コードを写したものではありません（それぞれのファイルの注釈による）。

- `src/scene/subdiv.rs`・`patch.rs`: OpenSubdiv（Pixar）の細分化の規則
- `src/scene/boolean.rs`・`boolean_general.rs`: Blender の Exact ソルバーと同じ形になる方法
- `src/lens.rs`・`src/shaders/pathtrace.metal`: PBRT 第 4 版（Matt Pharr, Wenzel Jakob, and Greg Humphreys、Apache-2.0）のレンズのカメラ・ガラス・
  波長の選び方の考え方
- ほかの論文や本の式は、使っているファイルの注釈と README に名前を書いています

## 2. 入っているデータ

| ファイル | 元 | 条件 |
|---|---|---|
| `src/data/moon.png` | [CGI Moon Kit](https://svs.gsfc.nasa.gov/4720)。**NASA's Scientific Visualization Studio** | 出どころを書くよう求めている。NASA の素材はふつう米国で著作権の対象にならず、NASA がすすめているように見せる使い方はできない（[NASA の案内](https://www.nasa.gov/nasa-brand-center/images-and-media/)）。表側だけを 512 × 512 の灰色に直して使用 |
| `src/data/stars.bin` | Yale Bright Star Catalogue, 5th Revised Ed.（Hoffleit & Warren 1991）の位置・等級・色。9096 個 | **はっきりしない**（下の 3 章） |
| `src/lens.rs` の組み込みレンズ 4 本 | [pbrt-v4-scenes](https://github.com/mmp/pbrt-v4-scenes) の `lenses/*.dat` と同じ数値。元は特許の設計で、Warren J. Smith『Modern Lens Design』に載っているもの | **はっきりしない**（下の 3 章） |
| `src/film_data.rs`（ポジフィルム 4 本の感度・色素・特性曲線と、上映用フィルム 5383 の色素・特性曲線） | [spectral_film_lut](https://github.com/JanLohse/spectral_film_lut)（コミット `dd6b3ff`）の `data/`。**Copyright (c) 2026 Jan Lohse**。メーカーのデータシートのグラフを数値にしたもの。`tools/film_tables.py` で波長と露光の間隔をそろえて使用 | MIT（5 章） |
| `src/film_data.rs` の `EK5254_*`（5254 の感度・特性曲線） | R. L. Beeler, R. A. Morris, C. W. Simonds, "A New, Higher Speed Color Negative Film", *Journal of the SMPTE* 77 (1968), 988–990 の図 1・図 3 から読み取った値 | 測定値だけを使い、論文の図や文は入れていない |
| `src/data/kiri.png` | 自作（`tools/karakami_pattern.py`） | Utsuroi と同じ |
| `src/shaders/spectral.metal` | 自前の計算（`tools/spectral_basis.py`）。CIE の表と、太陽の分光の測定値（Thekaekara 1971）から | Utsuroi と同じ |
| `src/shaders/pathtrace.metal` の `FE_NK`（赤鉄鉱の n・k） | M. R. Querry の測定値（1985 年）。[refractiveindex.info](https://refractiveindex.info/?shelf=main&book=Fe2O3&page=Querry-o) から 10 nm おきに取った | refractiveindex.info のデータベースは CC0。この項目だけの条件は確かめていない |
| `src/shaders/pathtrace.metal` の `HA_TAB`（葉の屈折率と、色素・水・乾いた物質の吸収） | PROSPECT-D（Féret, Gitelson, Noble & Jacquemoud 2017）の係数。褐色の色素は Frédéric Baret による。[PROSAIL の Python 版](https://github.com/jgomezdans/prosail)の `prospect_d_spectra.txt` から 10 nm おきに取った | **はっきりしない**（下の 3 章） |

検証用の `scenes/test.blend` と `scenes/heavy.blend` は、Blender に付いている HDRI（Greg Zaal、[Poly Haven](https://polyhaven.com)、CC0）で照らします。
アドオンの zip には入りません。

## 3. 配る前に確かめること

この一覧は、元のファイルの表記と公開されているページを読んで作ったもので、法律の専門家が確かめたものではありません。次は、条件を
はっきり確かめられていません（2026 年 12 月 10 日）。

- **星の表**: NASA の HEASARC は[案内のページ](https://heasarc.gsfc.nasa.gov/W3Browse/star-catalog/bsc5p.html)で、第 5 版の著作権が Yale 大学天文台か作者に
  残っている可能性と、研究以外の使い方は自分たちでは決められないことを書いています。元を取った Harvard のページの条件は読めていません
- **レンズの数値**: pbrt-v4-scenes には、場面ごとのライセンスはありますが、`lenses/` とリポジトリ全体のライセンスは見つかりませんでした
- **葉の色素の係数**（2026 年 12 月 11 日）: 数値を取ったリポジトリのライセンスを読めていません。元の表には、褐色の色素の係数を作者の許しを得て使っていると書かれています

## 4. 同梱しないもの

次は、使う人の Mac（多くは Blender の中）にあるものを動かすときに読むだけで、配る物には入りません。

- Open Image Denoise（Intel、Apache-2.0）
- DEYES の重み `deyes_default.pt`（DINOv3 License）。Blender にも入っていないので、使う人が自分でダウンロードして置く。
  `src/data/deyes_default.txt` は、そのファイルの中の位置と形だけを書いた表で、重みの値は入っていない
- Blender の AgX の表（OpenColorIO の設定の LUT）
- macOS のフレームワーク（Metal など）

## 5. 移したコードのライセンス文

GPL の全文は [LICENSE](LICENSE) にあります（GPL-2.0-or-later のコードは、「以後の版」を選んで GPL-3.0 で使います）。

### MIT License

Fernando García Liñán・Blender Authors（空）、Inigo Quilez（ボロノイ）、Francois Beaune, The appleseedhq Organization（影の境目）、
Missing Deadlines (Benjamin Wrensch)（AgX）、Jan Lohse（ポジフィルムのデータ）。著作権表示は 1 章と 2 章の表のとおり。

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

### BSD 3-Clause License

Lukas Hosek and Alexander Wilkie（空）、Sony Pictures Imageworks Inc., et al.・NVIDIA Corporation・Larry Gritz・Blender Foundation
（Open Shading Language と OpenImageIO から Cycles に入ったもの）。著作権表示は 1 章の表のとおり。

```text
Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### Apache License 2.0

Blender Foundation・Blender Authors（Cycles と空）、Morten S. Mikkelsen（MikkTSpace）、The Khronos Group（PBR Neutral）、
The DEYES authors・Martin Bálint（DEYES）。

DEYES の `NOTICE` のうち、`src/deyes.rs` に関係する所を写します。`src/deyes.rs` は、DEYES の Python のコードを Rust と MPSGraph で書き直し、
一部を変えたものです（変えた所は、ファイルの先頭の注釈にあります）。

```text
DEYES
Copyright 2026 The DEYES authors

The DEYES source code is licensed under the Apache License, Version 2.0 (LICENSE).

This product includes software derived from the following third-party works, both
licensed under the Apache License, Version 2.0 (copy in LICENSE):

2. Neural Partitioning Pyramids for Denoising Monte Carlo Renderings (NPPD), https://github.com/balintio/nppd,
   Copyright 2024 Martin Bálint
   Modified for DEYES:
     deyes/pyramid.py          from src/partitioning_pyramid.py
```

```text
                                 Apache License
                           Version 2.0, January 2004
                        http://www.apache.org/licenses/

   TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION

   1. Definitions.

      "License" shall mean the terms and conditions for use, reproduction,
      and distribution as defined by Sections 1 through 9 of this document.

      "Licensor" shall mean the copyright owner or entity authorized by
      the copyright owner that is granting the License.

      "Legal Entity" shall mean the union of the acting entity and all
      other entities that control, are controlled by, or are under common
      control with that entity. For the purposes of this definition,
      "control" means (i) the power, direct or indirect, to cause the
      direction or management of such entity, whether by contract or
      otherwise, or (ii) ownership of fifty percent (50%) or more of the
      outstanding shares, or (iii) beneficial ownership of such entity.

      "You" (or "Your") shall mean an individual or Legal Entity
      exercising permissions granted by this License.

      "Source" form shall mean the preferred form for making modifications,
      including but not limited to software source code, documentation
      source, and configuration files.

      "Object" form shall mean any form resulting from mechanical
      transformation or translation of a Source form, including but
      not limited to compiled object code, generated documentation,
      and conversions to other media types.

      "Work" shall mean the work of authorship, whether in Source or
      Object form, made available under the License, as indicated by a
      copyright notice that is included in or attached to the work
      (an example is provided in the Appendix below).

      "Derivative Works" shall mean any work, whether in Source or Object
      form, that is based on (or derived from) the Work and for which the
      editorial revisions, annotations, elaborations, or other modifications
      represent, as a whole, an original work of authorship. For the purposes
      of this License, Derivative Works shall not include works that remain
      separable from, or merely link (or bind by name) to the interfaces of,
      the Work and Derivative Works thereof.

      "Contribution" shall mean any work of authorship, including
      the original version of the Work and any modifications or additions
      to that Work or Derivative Works thereof, that is intentionally
      submitted to Licensor for inclusion in the Work by the copyright owner
      or by an individual or Legal Entity authorized to submit on behalf of
      the copyright owner. For the purposes of this definition, "submitted"
      means any form of electronic, verbal, or written communication sent
      to the Licensor or its representatives, including but not limited to
      communication on electronic mailing lists, source code control systems,
      and issue tracking systems that are managed by, or on behalf of, the
      Licensor for the purpose of discussing and improving the Work, but
      excluding communication that is conspicuously marked or otherwise
      designated in writing by the copyright owner as "Not a Contribution."

      "Contributor" shall mean Licensor and any individual or Legal Entity
      on behalf of whom a Contribution has been received by Licensor and
      subsequently incorporated within the Work.

   2. Grant of Copyright License. Subject to the terms and conditions of
      this License, each Contributor hereby grants to You a perpetual,
      worldwide, non-exclusive, no-charge, royalty-free, irrevocable
      copyright license to reproduce, prepare Derivative Works of,
      publicly display, publicly perform, sublicense, and distribute the
      Work and such Derivative Works in Source or Object form.

   3. Grant of Patent License. Subject to the terms and conditions of
      this License, each Contributor hereby grants to You a perpetual,
      worldwide, non-exclusive, no-charge, royalty-free, irrevocable
      (except as stated in this section) patent license to make, have made,
      use, offer to sell, sell, import, and otherwise transfer the Work,
      where such license applies only to those patent claims licensable
      by such Contributor that are necessarily infringed by their
      Contribution(s) alone or by combination of their Contribution(s)
      with the Work to which such Contribution(s) was submitted. If You
      institute patent litigation against any entity (including a
      cross-claim or counterclaim in a lawsuit) alleging that the Work
      or a Contribution incorporated within the Work constitutes direct
      or contributory patent infringement, then any patent licenses
      granted to You under this License for that Work shall terminate
      as of the date such litigation is filed.

   4. Redistribution. You may reproduce and distribute copies of the
      Work or Derivative Works thereof in any medium, with or without
      modifications, and in Source or Object form, provided that You
      meet the following conditions:

      (a) You must give any other recipients of the Work or
          Derivative Works a copy of this License; and

      (b) You must cause any modified files to carry prominent notices
          stating that You changed the files; and

      (c) You must retain, in the Source form of any Derivative Works
          that You distribute, all copyright, patent, trademark, and
          attribution notices from the Source form of the Work,
          excluding those notices that do not pertain to any part of
          the Derivative Works; and

      (d) If the Work includes a "NOTICE" text file as part of its
          distribution, then any Derivative Works that You distribute must
          include a readable copy of the attribution notices contained
          within such NOTICE file, excluding those notices that do not
          pertain to any part of the Derivative Works, in at least one
          of the following places: within a NOTICE text file distributed
          as part of the Derivative Works; within the Source form or
          documentation, if provided along with the Derivative Works; or,
          within a display generated by the Derivative Works, if and
          wherever such third-party notices normally appear. The contents
          of the NOTICE file are for informational purposes only and
          do not modify the License. You may add Your own attribution
          notices within Derivative Works that You distribute, alongside
          or as an addendum to the NOTICE text from the Work, provided
          that such additional attribution notices cannot be construed
          as modifying the License.

      You may add Your own copyright statement to Your modifications and
      may provide additional or different license terms and conditions
      for use, reproduction, or distribution of Your modifications, or
      for any such Derivative Works as a whole, provided Your use,
      reproduction, and distribution of the Work otherwise complies with
      the conditions stated in this License.

   5. Submission of Contributions. Unless You explicitly state otherwise,
      any Contribution intentionally submitted for inclusion in the Work
      by You to the Licensor shall be under the terms and conditions of
      this License, without any additional terms or conditions.
      Notwithstanding the above, nothing herein shall supersede or modify
      the terms of any separate license agreement you may have executed
      with Licensor regarding such Contributions.

   6. Trademarks. This License does not grant permission to use the trade
      names, trademarks, service marks, or product names of the Licensor,
      except as required for reasonable and customary use in describing the
      origin of the Work and reproducing the content of the NOTICE file.

   7. Disclaimer of Warranty. Unless required by applicable law or
      agreed to in writing, Licensor provides the Work (and each
      Contributor provides its Contributions) on an "AS IS" BASIS,
      WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or
      implied, including, without limitation, any warranties or conditions
      of TITLE, NON-INFRINGEMENT, MERCHANTABILITY, or FITNESS FOR A
      PARTICULAR PURPOSE. You are solely responsible for determining the
      appropriateness of using or redistributing the Work and assume any
      risks associated with Your exercise of permissions under this License.

   8. Limitation of Liability. In no event and under no legal theory,
      whether in tort (including negligence), contract, or otherwise,
      unless required by applicable law (such as deliberate and grossly
      negligent acts) or agreed to in writing, shall any Contributor be
      liable to You for damages, including any direct, indirect, special,
      incidental, or consequential damages of any character arising as a
      result of this License or out of the use or inability to use the
      Work (including but not limited to damages for loss of goodwill,
      work stoppage, computer failure or malfunction, or any and all
      other commercial damages or losses), even if such Contributor
      has been advised of the possibility of such damages.

   9. Accepting Warranty or Additional Liability. While redistributing
      the Work or Derivative Works thereof, You may choose to offer,
      and charge a fee for, acceptance of support, warranty, indemnity,
      or other liability obligations and/or rights consistent with this
      License. However, in accepting such obligations, You may act only
      on Your own behalf and on Your sole responsibility, not on behalf
      of any other Contributor, and only if You agree to indemnify,
      defend, and hold each Contributor harmless for any liability
      incurred by, or claims asserted against, such Contributor by reason
      of your accepting any such warranty or additional liability.

   END OF TERMS AND CONDITIONS

   APPENDIX: How to apply the Apache License to your work.

      To apply the Apache License to your work, attach the following
      boilerplate notice, with the fields enclosed by brackets "[]"
      replaced with your own identifying information. (Don't include
      the brackets!)  The text should be enclosed in the appropriate
      comment syntax for the file format. We also recommend that a
      file or class name and description of purpose be included on the
      same "printed page" as the copyright notice for easier
      identification within third-party archives.

   Copyright [yyyy] [name of copyright owner]

   Licensed under the Apache License, Version 2.0 (the "License");
   you may not use this file except in compliance with the License.
   You may obtain a copy of the License at

       http://www.apache.org/licenses/LICENSE-2.0

   Unless required by applicable law or agreed to in writing, software
   distributed under the License is distributed on an "AS IS" BASIS,
   WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
   See the License for the specific language governing permissions and
   limitations under the License.
```

<!-- ここから下は tools/licenses.py が作る。手で直さない -->

## 6. Rust のライブラリ

アドオンの `blendrt_core.abi3.so` に入るものです。「選んだもの」は、いくつかのライセンスから選べるときに Utsuroi が使う方です。

| ライブラリ | 版 | ライセンス | 選んだもの |
|---|---|---|---|
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 | MIT |
| anyhow | 1.0.105 | MIT OR Apache-2.0 | MIT |
| bit_field | 0.10.4 | MIT OR Apache-2.0 | MIT |
| bitflags | 2.13.2 | MIT OR Apache-2.0 | MIT |
| block2 | 0.6.2 | MIT | MIT |
| bytemuck | 1.25.2 | Zlib OR Apache-2.0 OR MIT | MIT |
| byteorder-lite | 0.1.0 | Unlicense OR MIT | MIT |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 | MIT |
| crc32fast | 1.5.6 | MIT OR Apache-2.0 | MIT |
| crossbeam-deque | 0.8.8 | MIT OR Apache-2.0 | MIT |
| crossbeam-epoch | 0.9.21 | MIT OR Apache-2.0 | MIT |
| crossbeam-utils | 0.8.23 | MIT OR Apache-2.0 | MIT |
| dispatch2 | 0.3.1 | Zlib OR Apache-2.0 OR MIT | MIT |
| either | 1.19.0 | MIT OR Apache-2.0 | MIT |
| exr | 1.74.3 | BSD-3-Clause | BSD-3-Clause |
| fdeflate | 0.3.7 | MIT OR Apache-2.0 | MIT |
| flate2 | 1.1.11 | MIT OR Apache-2.0 | MIT |
| half | 2.7.1 | MIT OR Apache-2.0 | MIT |
| image | 0.25.10 | MIT OR Apache-2.0 | MIT |
| lebe | 0.5.3 | BSD-3-Clause | BSD-3-Clause |
| libc | 0.2.191 | MIT OR Apache-2.0 | MIT |
| libloading | 0.8.9 | ISC | ISC |
| miniz_oxide | 0.8.9 | MIT OR Zlib OR Apache-2.0 | MIT |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 | MIT |
| moxcms | 0.8.1 | BSD-3-Clause OR Apache-2.0 | BSD-3-Clause |
| num-traits | 0.2.19 | MIT OR Apache-2.0 | MIT |
| objc2 | 0.6.5 | MIT | MIT |
| objc2-core-foundation | 0.3.2 | Zlib OR Apache-2.0 OR MIT | MIT |
| objc2-encode | 4.1.0 | MIT | MIT |
| objc2-foundation | 0.3.2 | MIT | MIT |
| objc2-metal | 0.3.2 | Zlib OR Apache-2.0 OR MIT | MIT |
| once_cell | 1.21.4 | MIT OR Apache-2.0 | MIT |
| png | 0.18.1 | MIT OR Apache-2.0 | MIT |
| pxfm | 0.1.30 | BSD-3-Clause OR Apache-2.0 | BSD-3-Clause |
| pyo3 | 0.30.1 | MIT OR Apache-2.0 | MIT |
| pyo3-ffi | 0.30.1 | MIT OR Apache-2.0 | MIT |
| rayon | 1.12.0 | MIT OR Apache-2.0 | MIT |
| rayon-core | 1.13.0 | MIT OR Apache-2.0 | MIT |
| simd-adler32 | 0.3.10 | MIT | MIT |
| smallvec | 1.16.6 | MIT OR Apache-2.0 | MIT |
| zerocopy | 0.8.66 | BSD-2-Clause OR Apache-2.0 OR MIT | MIT |
| zlib-rs | 0.6.9 | Zlib | Zlib |
| zstd | 0.13.6 | BSD-3-Clause | BSD-3-Clause |
| zstd-safe | 7.4.2 | BSD-3-Clause | BSD-3-Clause |
| zstd-sys | 2.2.0+zstd.1.6.0 | BSD-3-Clause AND BSD-2-Clause | BSD-3-Clause AND BSD-2-Clause |
| zune-core | 0.5.4 | MIT OR Apache-2.0 OR Zlib | MIT |
| zune-inflate | 0.2.54 | MIT OR Apache-2.0 OR Zlib | MIT |
| zune-jpeg | 0.5.15 | MIT OR Apache-2.0 OR Zlib | MIT |

**Rust の標準ライブラリ**（1.99.1）: Apache-2.0 OR MIT（MIT を選ぶ）。Copyright (c) The Rust Project Developers（https://thanks.rust-lang.org ）。文字の表（`library/core/src/unicode`）は Unicode-3.0、Copyright © 1991-2024 Unicode, Inc.。下の crate も含みます（使われずに消えるものもあります）。このほか、addr2line（Copyright (c) 2016-2018 The gimli Developers）・object（Copyright (c) 2015 The Gimli Developers）を使います。どちらも Apache-2.0 OR MIT です（MIT を選ぶ）。

| ライブラリ | 版 | ライセンス | 選んだもの |
|---|---|---|---|
| cfg-if | 1.0.4 | MIT OR Apache-2.0 | MIT |
| gimli | 0.34.0 | MIT OR Apache-2.0 | MIT |
| hashbrown | 0.12.3 | MIT OR Apache-2.0 | MIT |
| hashbrown | 0.15.5 | MIT OR Apache-2.0 | MIT |
| hashbrown | 0.16.1 | MIT OR Apache-2.0 | MIT |
| hashbrown | 0.17.1 | MIT OR Apache-2.0 | MIT |
| libc | 0.2.184 | MIT OR Apache-2.0 | MIT |
| libc | 0.2.189 | MIT OR Apache-2.0 | MIT |
| memchr | 2.8.0 | Unlicense OR MIT | MIT |
| rustc-demangle | 0.1.28 | MIT/Apache-2.0 | MIT |

## 7. Rust のライブラリの著作権表示とライセンス文

同じ文はまとめています。「（作者）」は、ライセンス文の中に著作権者の名前がないので、crate の作者の欄を写したものです。

### MIT（1）

- **adler2 2.0.1**: Jonas Schievink, oyvindln（作者）
- **anyhow 1.0.105**: David Tolnay（作者）
- **bit_field 0.10.4**: Copyright (c) 2016 Philipp Oppermann
- **bitflags 2.13.2**: Copyright (c) 2014 The Rust Project Developers
- **byteorder-lite 0.1.0**: Copyright (c) 2015 Andrew Gallant
- **cfg-if 1.0.5**: Copyright (c) 2014 Alex Crichton
- **crc32fast 1.5.6**: Copyright (c) 2018 Sam Rijs, Alex Crichton and contributors
- **crossbeam-deque 0.8.8**: Copyright (c) 2019 The Crossbeam Project Developers
- **crossbeam-epoch 0.9.21**: Copyright (c) 2019 The Crossbeam Project Developers
- **crossbeam-utils 0.8.23**: Copyright (c) 2019 The Crossbeam Project Developers
- **either 1.19.0**: Copyright (c) 2015
- **fdeflate 0.3.7**: The image-rs Developers（作者）
- **flate2 1.1.11**: Copyright (c) 2014-2026 Alex Crichton
- **half 2.7.1**: Kathryn Long（作者）
- **image 0.25.10**: The image-rs Developers（作者）
- **libc 0.2.191**: Copyright (c) The Rust Project Developers
- **miniz_oxide 0.8.9**: Copyright 2013-2014 RAD Game Tools and Valve Software / Copyright 2010-2014 Rich Geldreich and Tenacious Software LLC / Copyright (c) 2017 Frommi / Copyright (c) 2017-2024 oyvindln
- **miniz_oxide 0.9.1**: Copyright 2013-2014 RAD Game Tools and Valve Software / Copyright 2010-2014 Rich Geldreich and Tenacious Software LLC / Copyright (c) 2017 Frommi / Copyright (c) 2017-2024 oyvindln
- **num-traits 0.2.19**: Copyright (c) 2014 The Rust Project Developers
- **once_cell 1.21.4**: Aleksey Kladov（作者）
- **png 0.18.1**: Copyright (c) 2015 nwin
- **pyo3 0.30.1**: Copyright (c) 2023-present PyO3 Project and Contributors.  https://github.com/PyO3
- **pyo3-ffi 0.30.1**: Copyright (c) 2023-present PyO3 Project and Contributors.  https://github.com/PyO3
- **rayon 1.12.0**: Copyright (c) 2010 The Rust Project Developers
- **rayon-core 1.13.0**: Copyright (c) 2010 The Rust Project Developers
- **simd-adler32 0.3.10**: Copyright (c) [2021] [Marvin Countryman]
- **smallvec 1.16.6**: Copyright (c) 2018 The Servo Project Developers
- **zerocopy 0.8.66**: Copyright 2023 The Fuchsia Authors
- **zune-core 0.5.4**: Copyright (c) zune-image developers
- **zune-jpeg 0.5.15**: Copyright (c) zune-image developers
- **cfg-if 1.0.4（標準ライブラリの中）**: Copyright (c) 2014 Alex Crichton
- **gimli 0.34.0（標準ライブラリの中）**: Copyright (c) 2015 The Rust Project Developers
- **hashbrown 0.12.3（標準ライブラリの中）**: Copyright (c) 2016 Amanieu d'Antras
- **hashbrown 0.15.5（標準ライブラリの中）**: Copyright (c) 2016 Amanieu d'Antras
- **hashbrown 0.16.1（標準ライブラリの中）**: Copyright (c) 2016 Amanieu d'Antras
- **hashbrown 0.17.1（標準ライブラリの中）**: Copyright (c) 2016 Amanieu d'Antras
- **libc 0.2.184（標準ライブラリの中）**: Copyright (c) The Rust Project Developers
- **libc 0.2.189（標準ライブラリの中）**: Copyright (c) The Rust Project Developers
- **memchr 2.8.0（標準ライブラリの中）**: Copyright (c) 2015 Andrew Gallant
- **rustc-demangle 0.1.28（標準ライブラリの中）**: Copyright (c) 2014 Alex Crichton

```text
Permission is hereby granted, free of charge, to any
person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the
Software without restriction, including without
limitation the rights to use, copy, modify, merge,
publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software
is furnished to do so, subject to the following
conditions:

The above copyright notice and this permission notice
shall be included in all copies or substantial portions
of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF
ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A
PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT
SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR
IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.
```

### MIT（2）

- **block2 0.6.2**: Mads Marquart（作者）
- **dispatch2 0.3.1**: Mads Marquart, Mary（作者）
- **objc2 0.6.5**: Mads Marquart（作者）
- **objc2-core-foundation 0.3.2**: https://github.com/madsmtm/objc2（作者）
- **objc2-encode 4.1.0**: Mads Marquart（作者）
- **objc2-foundation 0.3.2**: https://github.com/madsmtm/objc2（作者）
- **objc2-metal 0.3.2**: https://github.com/madsmtm/objc2（作者）
- **zune-inflate 0.2.54**: https://crates.io/crates/zune-inflate（作者）

crate の中にライセンス文のファイルがありません。文は 5 章の MIT License と同じです。

### MIT（3）

- **bytemuck 1.25.2**: Copyright (c) 2019 Daniel "Lokathor" Gee.

```text
Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice (including the next paragraph) shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

### BSD-3-Clause（1）

- **lebe 0.5.3**: Copyright (c) 2022 Contributors to the lebe Project. All rights reserved.
- **moxcms 0.8.1**: Copyright (c) Radzivon Bartoshyk. All rights reserved.
- **pxfm 0.1.30**: Copyright (c) Radzivon Bartoshyk. All rights reserved.
- **zstd 0.13.6**: Copyright (c) 2026, Alexandre Bury
- **zstd-safe 7.4.2**: Copyright (c) 2026, Alexandre Bury

```text
Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice,
this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
this list of conditions and the following disclaimer in the documentation
and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its contributors
may be used to endorse or promote products derived from this software without
specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### BSD-3-Clause（2）

- **exr 1.74.3**: Copyright (c) Contributors to the OpenEXR Project. All rights reserved. / Copyright (c) Contributors to the exrs Project. All rights reserved.

```text
# Licenses

This Rust implementation of the OpenEXR image format
and the exrs crate are not affiliated with the
[OpenEXR project](https://www.openexr.com/) or the
[ACADEMY SOFTWARE FOUNDATION](https://www.aswf.io/).

## The OpenEXR Image Format: [BSD-3-Clause](https://github.com/AcademySoftwareFoundation/openexr/blob/master/LICENSE.md)

Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the documentation and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote products derived from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

## The `exrs` Project, and independent Rust implementation of the official OpenEXR Image Format: Also [BSD-3-Clause](https://github.com/AcademySoftwareFoundation/openexr/blob/master/LICENSE.md)

Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the documentation and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote products derived from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### BSD-3-Clause AND BSD-2-Clause（1）

- **zstd-sys 2.2.0+zstd.1.6.0**: Copyright (c) 2026, Alexandre Bury

```text
Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### BSD-3-Clause AND BSD-2-Clause（2）

- **zstd-sys 2.2.0+zstd.1.6.0**: Copyright (C) 2013-2016, Yann Collet.

```text
The decoders for legacy formats, in zstd/lib/legacy/, include code under the
2-clause BSD license:

BSD 2-Clause License

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

    * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
    * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### BSD-3-Clause AND BSD-2-Clause（3）

- **zstd-sys 2.2.0+zstd.1.6.0**: Copyright (c) Meta Platforms, Inc. and affiliates. All rights reserved.

```text
The auto-generated bindings are under the 3-clause BSD license:

BSD License

For Zstandard software

Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:

 * Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

 * Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

 * Neither the name Facebook, nor Meta, nor the names of its contributors may
   be used to endorse or promote products derived from this software without
   specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
(INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### ISC（1）

- **libloading 0.8.9**: Copyright © 2015, Simonas Kazlauskas

```text
Permission to use, copy, modify, and/or distribute this software for any purpose with or without
fee is hereby granted, provided that the above copyright notice and this permission notice appear
in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS
SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE
AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT,
NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF
THIS SOFTWARE.
```

### Zlib（1）

- **zlib-rs 0.6.9**: (C) 2024 Trifecta Tech Foundation

```text
This software is provided 'as-is', without any express or implied
warranty. In no event will the authors be held liable for any damages
arising from the use of this software.

Permission is granted to anyone to use this software for any purpose,
including commercial applications, and to alter it and redistribute it
freely, subject to the following restrictions:

1. The origin of this software must not be misrepresented; you must not
   claim that you wrote the original software. If you use this software
   in a product, an acknowledgment in the product documentation would be
   appreciated but is not required.

2. Altered source versions must be plainly marked as such, and must not be
   misrepresented as being the original software.

3. This notice may not be removed or altered from any source distribution.
```

### Unicode-3.0（標準ライブラリの文字の表）

```text
UNICODE LICENSE V3

COPYRIGHT AND PERMISSION NOTICE

Copyright © 1991-2024 Unicode, Inc.

NOTICE TO USER: Carefully read the following legal agreement. BY
DOWNLOADING, INSTALLING, COPYING OR OTHERWISE USING DATA FILES, AND/OR
SOFTWARE, YOU UNEQUIVOCALLY ACCEPT, AND AGREE TO BE BOUND BY, ALL OF THE
TERMS AND CONDITIONS OF THIS AGREEMENT. IF YOU DO NOT AGREE, DO NOT
DOWNLOAD, INSTALL, COPY, DISTRIBUTE OR USE THE DATA FILES OR SOFTWARE.

Permission is hereby granted, free of charge, to any person obtaining a
copy of data files and any associated documentation (the "Data Files") or
software and any associated documentation (the "Software") to deal in the
Data Files or Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, and/or sell
copies of the Data Files or Software, and to permit persons to whom the
Data Files or Software are furnished to do so, provided that either (a)
this copyright and permission notice appear with all copies of the Data
Files or Software, or (b) this copyright and permission notice appear in
associated Documentation.

THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY
KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF
THIRD PARTY RIGHTS.

IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE
BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,
OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA
FILES OR SOFTWARE.

Except as contained in this notice, the name of a copyright holder shall
not be used in advertising or otherwise to promote the sale, use or other
dealings in these Data Files or Software without prior written
authorization of the copyright holder.
```
