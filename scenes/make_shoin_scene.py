# 段階 30（障子の和紙: Translucent）の検証用シーン。桂離宮の古書院の二の間を参考にした、簡略化した書院の一室。
# 寸法は京間（1 畳 = 1.91 × 0.955 m）の 12 畳で、実物の間取り・寸法を写したものではない。
# 東の障子の外に広縁と軒があり、低い朝の太陽（Sky Texture の Multiple Scattering）が軒の下から障子の下の方に当たる。
# 部屋の中には太陽の光が直接は入らず、障子の和紙を透かした光と、その照り返しだけで明るくなる。
# 段階 33: 障子紙の反射と透過を市販の障子紙の測定値（可視光で反射 57%・透過 42% ほど）に合わせ、blendrt の「和紙」
# （まっすぐ抜ける成分と繊維のむら）を入れる。
# 段階 34: 畳を blendrt の「い草」（並んだい草の莖の層。莖の丸みと隣の莖の影・照り返しの艶、目のくぼみ、莖ごとの色）にする。
# 段階 35: スペクトルで描く設定を入れ、素材に分光反射率の形（和紙・い草・木・土・苔）を選ぶ（白い光の下の色は同じ）。
# 段階 36: yoru を付けると夜にする。畳に角行灯（菜種油の灯心の炎 0.5 cd・1850 K を、和紙で囲んだもの）を 1 つ置き、外は
# 満月に近い月（0.15 lx・4100 K）だけにする。既定の出力は shoin_yoru.blend
# 段階 37: tsukimi を付けると、障子を外して月見をする夜にする。月は 2026 年 9 月 27 日 19 時 15 分の京都の空（中秋の名月の
# 二晩あとの立待月。高さ 16°）を blendrt の「月夜」で計算し、夜の目をかける。広縁の先に竹の月見台、池、向こう岸の木立を
# 置く（どれも簡略化したもの）。行灯は部屋に残す。既定の出力は shoin_tsukimi.blend
# 段階 38: karakami を付けると、行灯の夜に、カメラを南の襖へ向ける。襖紙は、胡粉を引いた紙に桐紋を雲母で摺った唐紙（blendrt の
# 「唐紙」）にする。行灯の光を鏡のように返す所の桐は紙より明るく光り、ほかの所の桐は沈む。既定の出力は shoin_karakami.blend
# 段階 39: yugure を付けると、月見の部屋と庭で、その前の晩（2026 年 9 月 26 日）の日没のすぐ後にする。空は blendrt の「薄明」と
# 「月夜」で計算し、出たばかりの月と行灯を同じ絵に入れる。既定の出力は shoin_yugure.blend
# 段階 40: hiroen を付けると、同じ夕暮れの広縁に座って、板の木目に沿って北を見る。広縁の板・柱・障子の枠を blendrt の
# 「磨いた板」、壁を「土壁」にし、行灯を奥の土壁のそばに置く。既定の出力は shoin_hiroen.blend（ほかの場面の素材は変えない）
# 段階 41: kinbyobu を付けると、行灯の夜に、西の土壁の前へ六曲の金屏風を立て、南の襖に金の砂子を霞の形に撒く（どちらも
# blendrt の「箔」）。木と土壁は段階 40 の素材にする。既定の出力は shoin_kinbyobu.blend
# 段階 42: amaagari を付けると、雨上がりの夕暮れに、庭から灯のともった障子を見る。庭の土・苔・石を blendrt の「濡れ」にし、
# 水たまりに、軒や木から落ちるしずくの波紋を立てる（ワールドの「雨」）。既定の出力は shoin_amaagari.blend
# 段階 44: shokudai を付けると、金屏風の前に和ろうそくの燭台を 1 本立て、はだかの炎をゆらす（blendrt の炎の「ゆらぎ」）。
# アニメーション用に 24 fps で 96 フレーム（4 秒）にしてある。既定の出力は shoin_shokudai.blend
# 段階 45: raden を付けると、朝の障子のそばの畳に、桜と流水の螺鈿の手箱（blendrt の「螺鈿」）を置く。既定の出力は shoin_raden.blend
# 段階 46: makie を付けると、同じ場所に、溜塗の角盆と、芒に月の蒔絵の棗（blendrt の「漆」）を置く。既定の出力は shoin_makie.blend
# 段階 47: chawan を付けると、同じ盆に、棗と、抹茶の入った志野の茶碗（blendrt の「釉薬」）を置く（盆略点前）。既定の出力は shoin_chawan.blend
# 段階 49: ikou を付けると、障子のそばに黒漆の衣桁を立て、金襴の帯と緞子と繻子の絹（blendrt の「織物」）を掛ける。畳縁も織物にする。
# 既定の出力は shoin_ikou.blend
# 段階 50: tsubo を付けると、障子のそばの薄板に、灰をかぶった焼き締めの壺（blendrt の「釉薬」を「窯の焼き方で決める」にしたもの）を置く。
# 既定の出力は shoin_tsubo.blend
# 段階 51: tenmoku を付けると、障子のそばの畳に、黒漆の天目台にのせた曜変天目の茶碗を置く。既定の出力は shoin_tenmoku.blend
# 段階 53: yukiasa を付けると、障子を開けた部屋から、晴れた朝の雪の庭を見る。日は部屋に入らず、庭の雪の照り返し（雪明かり）が、
# 下から軒裏と天井を照らす。yukiyo を付けると、満月の夜に、雪の庭から灯のともった障子を見る。どちらも庭はほぼ同じで（夜は木を 1 本、縁のそばへ移す）、雪見灯籠・
# 飛石・刈り込み・四つ目垣・裸の木に、アドオンの「雪を積もらせる」と同じ処理で雪を載せる。
# 既定の出力は shoin_yukiasa.blend・shoin_yukiyo.blend
# 段階 54: momiji を付けると、晩秋の朝（11 月 20 日 8 時 45 分ごろの京都の日の高さ）に、開けた障子から紅葉の庭を見る。黒光りする広縁の板に、
# 日を透かした葉の色が映る（床もみじ）。庭の作りは雪の庭と同じで、雪の代わりに苔と、アドオンの「もみじの木」「落ち葉を散らす」と
# 同じ処理の木と落ち葉を置く。既定の出力は shoin_momiji.blend
# 段階 55: sakura を付けると、春の朝（2026 年 4 月 1 日 9 時半の京都の日）に、開けた障子から満開の桜の庭を見る。yozakura を付けると、
# 同じ日の 19 時、日の沈んだあとの薄明に、篝火で下から照らした桜を見る（部屋には行灯）。花と散った花びらは addon/blendrt/ha.py の
# 処理で置く。既定の出力は shoin_sakura.blend・shoin_yozakura.blend
# 段階 56: ajisai を付けると、初夏の朝（2026 年 6 月 15 日 8 時半の京都の日）に、開けた障子から、青もみじと紫陽花の庭を見る。hotaru を付けると、
# 同じ日の 21 時（新月で、日は 18° 沈んで薄明が終わるところ）に、紫陽花のまわりを飛ぶゲンジボタルを見る（灯は消してある）。nagaku も付けると、
# 4 秒の長い露光で、蛍の飛んだ軌跡を写す（軌跡の明るさは露光の長さに反比例し、止まった物は比例して明るく写るので、長すぎると軌跡が埋もれる）。紫陽花と蛍は addon/blendrt/ha.py・hotaru.py の処理で置く。
# 既定の出力は shoin_ajisai.blend・shoin_hotaru.blend（nagaku なら shoin_hotaru_nagaku.blend）
# 段階 58: hanabi を付けると、夏の夜（2026 年 7 月 18 日 20 時半）に、広縁に低く構えて、庭の木立の上に開く花火を見る（段階 68 から、目で見たように描く）。
# 玉は尺玉（10 号）の変化菊と、5 号の牡丹・変化菊。段階 68 から、玉は花火の光源（addon/blendrt/hanabi.py の hanabi_light）で、
# 打ち上げと星の飛び方・燃え方はレンダラーが描く時刻とシャッターから求める（src/hanabi.rs）。既定の出力は shoin_hanabi.blend
# 使い方: Blender --background --factory-startup --python scenes/make_shoin_scene.py [-- 出力.blend [nowashi] [noigusa] [noita] [rgb] [yoru | tsukimi | yugure | karakami | hiroen | kinbyobu | amaagari | shokudai | raden | makie | chawan | ikou | tsubo | tenmoku | yukiasa | yukiyo | momiji | sakura | yozakura | ajisai | hotaru [nagaku] | hanabi]]
#   nowashi: 和紙の設定（blendrt）を入れない（反射と透過は同じ）
#   noigusa: い草の設定を入れず、段階 33 までの畳（Wave の縞で色を変えた Principled）にする
#   noita: 磨いた板と土壁の設定を入れない（hiroen・kinbyobu で、段階 39 までの素材と比べる）
#   nohaku: 箔の設定を入れない（kinbyobu で、屏風を一様な金色の金属、襖を無地の紙にして比べる）
#   nonure: 濡れの設定を入れない（amaagari で、乾いた庭と比べる）
#   noyuki: 雪を積もらせない（yukiasa・yukiyo で、雪のない庭と比べる）
#   nosuke: 葉の裏へ抜ける光をなくす（momiji で、色は同じで透けない葉と比べる。sakura・yozakura では花びら）
#   rgb: スペクトルの設定を入れず、RGB で描く
#   yoru・tsukimi・yugure・karakami・hiroen・kinbyobu・amaagari・shokudai・raden・makie・chawan・ikou・tsubo・tenmoku・yukiasa・yukiyo・momiji: 夜・月見・夕暮れ・夜の襖・夕暮れの広縁・夜の金屏風・雨上がりの庭・燭台の炎・螺鈿の手箱・蒔絵の棗・志野の茶碗・衣桁の絹・自然釉の壺・曜変天目・雪の朝・雪の夜・紅葉の朝・桜の朝・夜桜・紫陽花の朝・蛍の夜（出力の名前を省いて、これだけを書いてもよい）
import bpy, os, math, random, sys
from mathutils import Matrix, Vector, noise

here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
karakami = "karakami" in args
hiroen = "hiroen" in args
shokudai = "shokudai" in args
raden = "raden" in args
chawan = "chawan" in args
makie = "makie" in args or chawan
ikou = "ikou" in args
tsubo = "tsubo" in args
tenmoku = "tenmoku" in args
kinbyobu = "kinbyobu" in args or shokudai
amaagari = "amaagari" in args
yukiasa, yukiyo = "yukiasa" in args, "yukiyo" in args
yuki = yukiasa or yukiyo
momiji = "momiji" in args
sakura, yozakura = "sakura" in args, "yozakura" in args
haru = sakura or yozakura
ajisai, hotaru, hanabi = "ajisai" in args, "hotaru" in args, "hanabi" in args
nagaku = hotaru and "nagaku" in args
natsu = ajisai or hotaru or hanabi
niwa_ki = momiji or haru or natsu        # もみじか桜の木を植えた庭（段階 54・55・56）
# 庭石の型（段階 57）: iwa=ryoan（龍安寺にならった 15 石）|yama|ao|kawa|mae（前の形）。紅葉・桜・夏の庭の既定は ryoan、ほかは前の形。
# 石灯籠は、紅葉・桜・夏の庭には置かない（toro=ari で前の雪見灯籠）。雪の庭は前のまま
toro_kata = next((a[5:] for a in args if a.startswith("toro=")), "nashi" if niwa_ki else None)      # 木を植えた庭には、石灯籠を置かない
iwa_kata = next((a[4:] for a in args if a.startswith("iwa=")), "ryoan" if niwa_ki else None)      # 木を植えた庭は、龍安寺にならった石組
iwa_kata = None if iwa_kata == "mae" else iwa_kata
args = [a for a in args if not a.startswith(("toro=", "iwa="))]
yugure = "yugure" in args or hiroen
yoru, tsukimi = "yoru" in args or karakami or kinbyobu, "tsukimi" in args or yugure
args = [a for a in args if a not in ("yoru", "tsukimi", "yugure", "karakami", "hiroen", "kinbyobu", "amaagari", "shokudai", "raden", "makie", "chawan", "ikou", "tsubo", "tenmoku", "yukiasa", "yukiyo", "momiji", "sakura", "yozakura", "ajisai", "hotaru", "nagaku", "hanabi")]
out_path = args[0] if args else os.path.join(here, "shoin_hanabi.blend" if hanabi else "shoin_ajisai.blend" if ajisai else "shoin_hotaru_nagaku.blend" if nagaku else "shoin_hotaru.blend" if hotaru else "shoin_sakura.blend" if sakura else "shoin_yozakura.blend" if yozakura else "shoin_momiji.blend" if momiji else "shoin_yukiasa.blend" if yukiasa else "shoin_yukiyo.blend" if yukiyo else "shoin_tenmoku.blend" if tenmoku else "shoin_tsubo.blend" if tsubo else "shoin_ikou.blend" if ikou else "shoin_chawan.blend" if chawan else "shoin_makie.blend" if makie else "shoin_raden.blend" if raden else "shoin_shokudai.blend" if shokudai else "shoin_hiroen.blend" if hiroen else "shoin_yugure.blend" if yugure else "shoin_tsukimi.blend" if tsukimi else "shoin_karakami.blend" if karakami else "shoin_kinbyobu.blend" if kinbyobu else "shoin_amaagari.blend" if amaagari else "shoin_yoru.blend" if yoru else "shoin.blend")
use_washi = "nowashi" not in args[1:]
use_igusa = "noigusa" not in args[1:]
sozai = hiroen or kinbyobu or amaagari or ikou or tsubo or tenmoku or yuki or niwa_ki      # 段階 40 からの素材を使う場面
use_ita = sozai and "noita" not in args[1:]
use_haku = kinbyobu and "nohaku" not in args[1:]
use_nure = amaagari and "nonure" not in args[1:]
use_yuki = yuki and "noyuki" not in args[1:]
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.render.resolution_x = 1280
sc.render.resolution_y = 720
sc.cycles.samples = 1024
sc.cycles.max_bounces = 12
sc.cycles.diffuse_bounces = 8
sc.cycles.sample_clamp_indirect = 0.0   # 物理的に正しい明るさで比べる（クランプは光を捨てる）
sc.view_settings.view_transform = "AgX"

KEN = 1.91          # 1 間
W = 2 * KEN         # 部屋の奥行き（x。東の障子が x = W）
L = 3 * KEN         # 部屋の幅（y）
H = 3.0             # 天井の高さ
UCHI = 1.76         # 内法（鴨居の下まで）
EN = KEN            # 広縁の奥行き
GROUND = -0.6 if amaagari or yuki or niwa_ki else -1.2       # 庭の地面（床は高い。雨上がりの庭では、飛石から上がれる高さにする）


# ---------------------------------------------------------------------------
# マテリアル
# ---------------------------------------------------------------------------
def blendrt(idb, **kw):
    """blendrt のアドオンの設定を書く。Blender 5 ではアドオンの設定はカスタムプロパティ（idb["…"]）とは別の所に保存される
    ので、そこへ書く（アドオンのパネルにも出る。CLI はどちらも読む）"""
    g = idb.bl_system_properties_get(do_create=True)
    g["blendrt"] = {**(g["blendrt"].to_dict() if "blendrt" in g else {}), **kw}


def principled(name, color, rough, **kw):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    for k, v in kw.items():
        b.inputs[k].default_value = v
    return m


def washi(name, refl=(0.99, 0.98, 0.95), trans=(1.0, 0.98, 0.92), fac=0.42):
    """障子紙: 拡散の反射と Translucent（裏へ通す拡散）の Mix。反射 0.57・透過 0.41 ほど（市販の障子紙の可視光の
    測定値。島津のアプリケーションニュース A507）で、吸収は少ない。わずかに黄みがかった白"""
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.remove(nt.nodes["Principled BSDF"])
    d = nt.nodes.new("ShaderNodeBsdfDiffuse")
    d.inputs["Color"].default_value = (*refl, 1)
    t = nt.nodes.new("ShaderNodeBsdfTranslucent")
    t.inputs["Color"].default_value = (*trans, 1)
    mx = nt.nodes.new("ShaderNodeMixShader")
    mx.inputs["Fac"].default_value = fac
    nt.links.new(d.outputs[0], mx.inputs[1])
    nt.links.new(t.outputs[0], mx.inputs[2])
    nt.links.new(mx.outputs[0], nt.nodes["Material Output"].inputs["Surface"])
    if use_washi:
        # blendrt の和紙（段階 33）: 透過の 5% がまっすぐ抜け（広がり 5°）、楮の繊維（長さ 1 cm）のむら
        blendrt(m, use_washi=True, washi_direct=0.05, washi_spread=math.radians(5.0), washi_fiber=0.5, washi_fiber_size=0.01)
    return m


def tatami(name):
    """畳: 長い辺が x で、い草の莖は短い辺（y）の向きに並ぶ。
    い草（段階 34）: 莖の表面は少し艶のある Principled（ラフネス 0.35）で、莖の太さ 1.3 mm・目の幅 1.5 cm。
    段階 48 で、目ごとに見える莖が入れ替わる織りと、莖と目のゆらぎを足した。
    noigusa: 段階 33 までの、い草の目（Wave の縞）で色を少し変えたラフネス 0.55 の Principled"""
    if use_igusa:
        m = principled(name, (0.52, 0.47, 0.28), 0.35)
        blendrt(m, use_igusa=True, igusa_dir=1, igusa_diameter=0.0013, igusa_me=0.015, igusa_depth=0.5, igusa_var=0.2, igusa_yure=1.0)
        return m
    m = principled(name, (0.52, 0.47, 0.28), 0.55)
    nt = m.node_tree
    b = nt.nodes["Principled BSDF"]
    tc = nt.nodes.new("ShaderNodeTexCoord")
    wv = nt.nodes.new("ShaderNodeTexWave")
    wv.wave_type = "BANDS"
    wv.bands_direction = "X"
    wv.inputs["Scale"].default_value = 60.0
    wv.inputs["Distortion"].default_value = 0.0
    ramp = nt.nodes.new("ShaderNodeMixRGB")
    ramp.inputs["Color1"].default_value = (0.46, 0.42, 0.24, 1)
    ramp.inputs["Color2"].default_value = (0.56, 0.51, 0.31, 1)
    nt.links.new(tc.outputs["Object"], wv.inputs["Vector"])
    nt.links.new(wv.outputs["Fac"], ramp.inputs["Fac"])
    nt.links.new(ramp.outputs[0], b.inputs["Base Color"])
    return m


M_TATAMI = tatami("Tatami")
M_HERI = principled("TatamiHeri", (0.06, 0.055, 0.05), 0.6)         # 畳縁
M_WOOD = principled("Hinoki", (0.50, 0.37, 0.24), 0.45)             # 柱・鴨居・敷居・框
M_KUMIKO = principled("Kumiko", (0.62, 0.50, 0.36), 0.5)            # 組子（白っぽい杉）
M_CEIL = principled("Tenjo", (0.36, 0.26, 0.17), 0.5)               # 竿縁天井の板
M_TSUCHI = principled("Tsuchikabe", (0.60, 0.50, 0.36), 1.0)        # 土壁
M_FUSUMA = principled("Fusuma", (0.74, 0.71, 0.62), 0.7)            # 襖紙
if karakami:
    blendrt(M_FUSUMA, use_karakami=True, karakami_pattern=1, karakami_size=0.135, karakami_pitch=0.191, karakami_amount=4.0,
            karakami_spread=math.radians(8.0), karakami_flake=0.0001, karakami_mura=0.3)
if use_haku:
    # 金の砂子: 霞の形に、粉・8 mm 角の切箔・野毛を撒く
    blendrt(M_FUSUMA, use_haku=True, haku_metal=0, haku_pattern=1, haku_amount=0.3, haku_piece=0.008, haku_noge=0.08, haku_kasumi=1.0)
M_EN = principled("Engawa", (0.42, 0.30, 0.19), 0.3)                # 広縁の板（磨いた床）
M_NOKI = principled("Noki", (0.30, 0.22, 0.15), 0.6)                # 軒裏
M_GROUND = principled("Niwa", (0.16, 0.20, 0.09), 0.9)              # 庭（苔）
M_WASHI = washi("Washi")
NAGAME = {}         # 木目が長い辺に沿う材（磨いた板）: 素材の名前 → 軸ごとの素材
if use_ita:
    # 磨いた板と土壁（段階 40）。広縁の板は、幅 24 cm・長さ 2 間の桧を、人の通る真ん中ほどよく磨いたもの
    M_EN = principled("Engawa", (0.40, 0.23, 0.11), 0.45)
    blendrt(M_EN, use_ita=True, ita_dir=1, ita_width=0.24, ita_length=2 * KEN, ita_ring=0.003, ita_contrast=0.4, ita_polish=0.95, ita_path=0.8,
            ita_mura=0.5, ita_warp=math.radians(0.35), ita_yase=6e-6)
    if niwa_ki:
        # 庭に開いた縁は、雨と日と足で風化した板（段階 69。桂離宮の縁を見本に）: 柔らかい早材が削れて 0.8 mm ほどの谷になり、
        # 堅い晩材の頂は色が抜けて白っぽい線に、谷は汚れと雨で赤茶に濃い。年輪は広く（7 mm）、節があり、すき間は 3 mm。つやはない
        M_EN.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.25, 0.115, 0.075, 1)
        M_EN.node_tree.nodes["Principled BSDF"].inputs["Roughness"].default_value = 0.7
        blendrt(M_EN, ita_width=0.25, ita_ring=0.007, ita_contrast=0.5, ita_fiber=0.1, ita_polish=0.2, ita_path=0.0, ita_mura=0.3,
                ita_warp=math.radians(0.3), ita_yase=0.0008, ita_figure=math.radians(0.5), ita_bleach=0.8, ita_dirt=1.0, ita_knots=2.0,
                ita_gap=0.003)
    blendrt(M_NOKI, use_ita=True, ita_dir=1, ita_width=0.3, ita_contrast=0.35, ita_polish=0.0)
    blendrt(M_TSUCHI, use_tsuchi=True)
    M_TSUCHI.node_tree.nodes["Principled BSDF"].inputs["Diffuse Roughness"].default_value = 1.0
    for m, ring, polish in ((M_WOOD, 0.002, 0.4), (M_KUMIKO, 0.0012, 0.2)):
        NAGAME[m.name] = []
        for axis in range(3):
            c = m.copy()
            c.name = f"{m.name}{'XYZ'[axis]}"
            blendrt(c, use_ita=True, ita_dir=axis, ita_width=0.0, ita_ring=ring, ita_contrast=0.35, ita_polish=polish, ita_warp=math.radians(0.2))
            NAGAME[m.name].append(c)

# 縁の外の柱（段階 69。桂離宮の古書院を見本に）: 庭に開いた縁では、軒の下で赤茶に焼けた古い桧にする。浮いた晩材は少し色が抜け、
# 谷は濃い。地面から 30 cm ほどは雨の跳ね返りで灰色になり、面には干割れがある
M_HASHIRA_EN = None
if use_ita and niwa_ki:
    M_HASHIRA_EN = principled("HashiraEn", (0.15, 0.08, 0.05), 0.65)
    blendrt(M_HASHIRA_EN, use_ita=True, ita_dir=2, ita_width=0.0, ita_ring=0.004, ita_contrast=0.4, ita_fiber=0.1, ita_polish=0.1,
            ita_mura=0.3, ita_warp=math.radians(0.2), ita_yase=0.0003, ita_bleach=0.1, ita_dirt=0.6, ita_ame=0.7, ita_ame_top=GROUND + 0.45,
            ita_ame_fade=0.35, ita_ware=0.6)
    # 縁の板の木口を隠す縁框（縁の外の端に沿う、同じ古い桧の角材の面）
    M_KAMACHI_EN = M_HASHIRA_EN.copy()
    M_KAMACHI_EN.name = "KamachiEn"
    blendrt(M_KAMACHI_EN, ita_dir=1, ita_ware=0.3)

# 分光反射率の形（段階 35。スペクトルで描くときだけ効く。番号はアドオンの spec_shape と同じ）
WASHI, IGUSA, WOOD, EARTH, LEAF = 1, 2, 3, 4, 5
for m, shape in ((M_WASHI, WASHI), (M_FUSUMA, WASHI), (M_TATAMI, IGUSA), (M_WOOD, WOOD), (M_KUMIKO, WOOD), (M_CEIL, WOOD),
                 (M_EN, WOOD), (M_NOKI, WOOD), *(((M_HASHIRA_EN, WOOD), (M_KAMACHI_EN, WOOD)) if M_HASHIRA_EN else ()), (M_TSUCHI, EARTH), (M_GROUND, LEAF), *((m, WOOD) for v in NAGAME.values() for m in v)):
    blendrt(m, spec_shape=shape)
if "rgb" not in args[1:]:
    blendrt(sc, use_spectral=True)


# ---------------------------------------------------------------------------
# 形
# ---------------------------------------------------------------------------
def box(name, x0, x1, y0, y1, z0, z1, mat, ito=0.0):
    """軸に沿った直方体。ito > 0 なら、縦（Z）の 4 つの角を ito の幅で 45° に落とす（柱の糸面）"""
    if ito > 0.0:
        c = ito
        ring = [(x0 + c, y0), (x1 - c, y0), (x1, y0 + c), (x1, y1 - c), (x1 - c, y1), (x0 + c, y1), (x0, y1 - c), (x0, y0 + c)]
        v = [(x, y, z) for z in (z0, z1) for (x, y) in ring]
        f = [tuple(range(7, -1, -1)), tuple(range(8, 16))] + [(i, (i + 1) % 8, 8 + (i + 1) % 8, 8 + i) for i in range(8)]
    else:
        v = [(x, y, z) for z in (z0, z1) for y in (y0, y1) for x in (x0, x1)]
        f = [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)]
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    me.update()
    ob = bpy.data.objects.new(name, me)
    sc.collection.objects.link(ob)
    if sozai:
        # 材の真ん中を原点にし（木目と、磨かれる通り道の基準）、木目を長い辺に沿わせる
        c = Vector(((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2))
        me.transform(Matrix.Translation(-c))
        ob.location = c
        if mat.name in NAGAME:
            d = (x1 - x0, y1 - y0, z1 - z0)
            mat = NAGAME[mat.name][d.index(max(d))]
    ob.data.materials.append(mat)
    return ob


def quad(name, verts, mat):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], [(0, 1, 2, 3)])
    me.update()
    ob = bpy.data.objects.new(name, me)
    sc.collection.objects.link(ob)
    ob.data.materials.append(mat)
    return ob


# 畳 12 枚（長い辺が x。縁は長い辺に沿う）と、床の下地
HERI = 0.028
k = 0
for ix in range(2):
    for iy in range(6):
        x0, x1 = ix * KEN, (ix + 1) * KEN
        y0, y1 = iy * KEN / 2, (iy + 1) * KEN / 2
        ob = box(f"Tatami{k}", x0 + 0.002, x1 - 0.002, y0 + HERI, y1 - HERI, 0.0, 0.055, M_TATAMI)
        box(f"Heri{k}a", x0 + 0.002, x1 - 0.002, y0 + 0.002, y0 + HERI, 0.0, 0.054, M_HERI)
        box(f"Heri{k}b", x0 + 0.002, x1 - 0.002, y1 - HERI, y1 - 0.002, 0.0, 0.054, M_HERI)
        k += 1
if sozai:
    box("YukaHeya", -0.2, W, -0.2, L + 0.2, -0.3, 0.0, M_WOOD)
    if M_HASHIRA_EN is None:
        box("Yuka", W, W + EN + 0.2, -0.2, L + 0.2, -0.3, 0.0, M_EN)
    else:
        # 庭に開いた縁（段階 69。桂離宮の古書院の縁を見本に）: 厚さ 4 cm の縁板を、外の端の縁框（12 cm 角の古い桧）に載せる。
        # 縁の下は吹き放しで、束と柱だけが見える
        box("Yuka", W, W + EN + 0.08, -0.2, L + 0.2, -0.04, 0.0, M_EN)
        box("EnKamachi", W + EN + 0.08, W + EN + 0.2, -0.2, L + 0.2, -0.12, 0.0, M_KAMACHI_EN)
        for j in range(5):
            y = -0.2 + j * (L + 0.4) / 4
            box(f"EnTsuka{j}", W + EN + 0.09, W + EN + 0.19, min(max(y, -0.15), L + 0.05), min(max(y, -0.15), L + 0.05) + 0.1,
                GROUND, -0.12, M_HASHIRA_EN)
else:
    box("Yuka", -0.2, W + EN + 0.2, -0.2, L + 0.2, -0.3, 0.0, M_EN)

# 柱（4 寸角）: 部屋の四隅と 1 間ごと、広縁の外の側
P = 0.06
posts = [(x, y) for x in (0.0, W) for y in (0.0, KEN, 2 * KEN, L)] + [(x, y) for x in (KEN,) for y in (0.0, L)]
posts += [(W + EN, y) for y in (0.0, KEN, 2 * KEN, L)]
for i, (x, y) in enumerate(posts):
    if x > W + 1 and M_HASHIRA_EN is not None:
        # 縁の外の柱（段階 69）: 風化した桧に、3 mm の糸面
        box(f"Hashira{i}", x - P, x + P, y - P, y + P, GROUND, 2.55, M_HASHIRA_EN, ito=0.003)
    else:
        box(f"Hashira{i}", x - P, x + P, y - P, y + P, GROUND if x > W + 1 else 0.0, H if x <= W else 2.55, M_WOOD)

# 天井（竿縁天井: 板と、x の向きに通る竿縁）
quad("Tenjo", [(0, 0, H), (0, L, H), (W, L, H), (W, 0, H)], M_CEIL)
for i in range(1, 13):
    y = i * L / 13
    box(f"Saobuchi{i}", 0.0, W, y - 0.02, y + 0.02, H - 0.04, H, M_WOOD)

# 東: 敷居・鴨居・長押、その上の小壁
box("Shikii", W - 0.07, W + 0.02, 0.0, L, 0.0, 0.045, M_WOOD)
box("Kamoi", W - 0.07, W + 0.02, 0.0, L, UCHI, UCHI + 0.06, M_WOOD)
# 小壁の面は、柱の面（W - P）より 5 mm 引っ込める（段階 86。同じ位置だと、柱と壁のどちらに当たるかが丸めで変わり、色が混ざる）。
# 長押は、小壁との間にすき間ができないように、その分だけ奥へ延ばす
CHIRI = 0.005
box("Nageshi", W - 0.10, W - P + CHIRI, 0.0, L, UCHI + 0.06, UCHI + 0.16, M_WOOD)
box("KokabeE", W - P + CHIRI, W + 0.02, 0.0, L, UCHI + 0.06, H, M_TSUCHI)


# 障子 6 枚（腰付き。紙は外側の面、組子は部屋の側）
def shoji(i, y0, y1, x):
    KAMACHI, KOSHI = 0.03, 0.30
    z0, z1 = 0.045, UCHI
    box(f"Kamachi{i}L", x - 0.03, x, y0, y0 + KAMACHI, z0, z1, M_WOOD)
    box(f"Kamachi{i}R", x - 0.03, x, y1 - KAMACHI, y1, z0, z1, M_WOOD)
    box(f"Kamachi{i}T", x - 0.03, x, y0, y1, z1 - KAMACHI, z1, M_WOOD)
    box(f"Koshi{i}", x - 0.03, x, y0, y1, z0, z0 + KOSHI, M_WOOD)
    # 紙: 外側の面（x）に 1 枚
    quad(f"Washi{i}", [(x, y0, z0 + KOSHI), (x, y1, z0 + KOSHI), (x, y1, z1), (x, y0, z1)], M_WASHI)
    # 組子: 縦 3 本、横 9 本
    for j in range(1, 4):
        y = y0 + (y1 - y0) * j / 4
        box(f"KumikoV{i}_{j}", x - 0.022, x, y - 0.006, y + 0.006, z0 + KOSHI, z1, M_KUMIKO)
    for j in range(1, 10):
        z = z0 + KOSHI + (z1 - z0 - KOSHI) * j / 10
        box(f"KumikoH{i}_{j}", x - 0.022, x, y0, y1, z - 0.006, z + 0.006, M_KUMIKO)


for i in range(6):
    # 2 本の溝に交互に入れ、隣と框の幅だけ重ねる（すき間から日が差し込まない）
    y0 = max(i * KEN / 2 - 0.015, 0.0)
    y1 = min((i + 1) * KEN / 2 + 0.015, L)
    akeru = (tsukimi and not hiroen) or yukiasa or niwa_ki
    if akeru and i in (2, 3):
        continue        # 月見と雪の朝: 真ん中の 1 間の 2 枚は外す
    if akeru and i == 1:
        y0, y1 = 0.015, KEN / 2 + 0.015     # 南の 1 間は、片側に寄せて半分開ける
    shoji(i, y0, y1, W - (0.005 if i % 2 == 0 else 0.04))

# 北: 土壁（内法の上は小壁）。南: 襖 4 枚と小壁。西: 土壁
quad("KabeN", [(0, L, 0), (W, L, 0), (W, L, H), (0, L, H)], M_TSUCHI)
quad("KabeW", [(0, 0, 0), (0, L, 0), (0, L, H), (0, 0, H)], M_TSUCHI)
for i in range(4):
    x0, x1 = i * W / 4, (i + 1) * W / 4
    box(f"Fusuma{i}", x0 + 0.01, x1 - 0.01, -0.02, 0.0, 0.0, UCHI, M_FUSUMA)
    box(f"FusumaWaku{i}", x0, x0 + 0.018, -0.005, 0.012, 0.0, UCHI, M_WOOD)
box("KamoiS", 0.0, W, -0.02, 0.06, UCHI, UCHI + 0.06, M_WOOD)
box("NageshiS", 0.0, W, 0.06, 0.10, UCHI + 0.06, UCHI + 0.16, M_WOOD)
box("NageshiN", 0.0, W, L - 0.10, L - 0.06, UCHI + 0.06, UCHI + 0.16, M_WOOD)
box("KokabeS", 0.0, W, -0.02, 0.0, UCHI + 0.06, H, M_TSUCHI)

# 広縁: 板の床は上で敷いた。軒は外へ下がる。広縁の天井は 2.55 m
quad("EnTenjo", [(W, -0.2, 2.55), (W, L + 0.2, 2.55), (W + EN + 0.1, L + 0.2, 2.55), (W + EN + 0.1, -0.2, 2.55)], M_NOKI)
NOKI = 0.9 if tsukimi else 1.3      # 軒の出（月見では、部屋の中から月が見えるように浅くする）
quad("Noki", [(W + EN + 0.1, -1.0, 2.55), (W + EN + 0.1, L + 1.0, 2.55), (W + EN + NOKI, L + 1.0, 2.35), (W + EN + NOKI, -1.0, 2.35)] if tsukimi else
     [(W + EN + 0.1, -1.0, 2.55), (W + EN + 0.1, L + 1.0, 2.55), (W + EN + 1.3, L + 1.0, 2.25), (W + EN + 1.3, -1.0, 2.25)], M_NOKI)
box("Yane", W, W + EN + NOKI, -1.0, L + 1.0, 2.6, 2.7, M_NOKI)
box("EnGeta", W + EN - 0.05, W + EN + 0.08, -0.2, L + 0.2, -0.3, -0.18, M_KAMACHI_EN if M_HASHIRA_EN else M_WOOD)
# 広縁の両端は壁で閉じる
quad("EnKabeS", [(W, -0.2, 0), (W, -0.2, 2.55), (W + EN + 0.1, -0.2, 2.55), (W + EN + 0.1, -0.2, 0)], M_TSUCHI)
quad("EnKabeN", [(W, L + 0.2, 0), (W + EN + 0.1, L + 0.2, 0), (W + EN + 0.1, L + 0.2, 2.55), (W, L + 0.2, 2.55)], M_TSUCHI)
# 庭
if not tsukimi and not amaagari and not yuki and not niwa_ki:
    quad("Niwa", [(-30, -30, GROUND), (60, -30, GROUND), (60, 60, GROUND), (-30, 60, GROUND)], M_GROUND)


def tsukimi_niwa():
    """月見台（竹の簀子）と、池・向こう岸の木立"""
    rng = random.Random(37)
    take = principled("Take", (0.50, 0.43, 0.24), 0.35)
    blendrt(take, spec_shape=IGUSA)
    # 月見台: 広縁から東へ 2.9 m、幅 3.8 m。直径 6 cm の竹を x の向きに並べる
    x0, x1, y0, n, r = W + EN + 0.14, W + EN + 3.04, 3.05, 60, 0.030
    for i in range(n):
        y = y0 + (i + 0.5) * 3.8 / n
        bpy.ops.mesh.primitive_cylinder_add(vertices=24, radius=r * rng.uniform(0.93, 1.0), depth=x1 - x0, location=((x0 + x1) / 2, y, -0.05), rotation=(0, math.pi / 2, 0))
        o = bpy.context.object
        o.name = f"Take{i}"
        o.data.materials.append(take)
        for poly in o.data.polygons:
            poly.use_smooth = len(poly.vertices) == 4
    for j, x in enumerate((x0 + 0.3, x1 - 0.2)):
        box(f"DaiGeta{j}", x - 0.04, x + 0.04, y0, y0 + 3.8, -0.16, -0.08, M_WOOD)
        for k, y in enumerate((y0 + 0.2, y0 + 1.9, y0 + 3.6)):
            box(f"DaiTsuka{j}{k}", x - 0.05, x + 0.05, y - 0.05, y + 0.05, GROUND - 0.3, -0.16, M_WOOD)
    # 手前の岸（苔）と向こう岸。間が池
    box("KishiTemae", -30, 10.4, -40, 60, GROUND - 0.5, GROUND, M_GROUND)
    # 夕暮れは残照が向こう岸に正面から当たるので、葉の重なりの影の分だけ暗い色にする（でこぼこの球では影が足りない）
    box("KishiMukou", 30.0, 160, -120, 140, GROUND - 0.5, GROUND + 0.1, principled("Kishi", (0.020, 0.022, 0.012), 0.9) if yugure else M_GROUND)
    # 池: 水（屈折率 1.33）。細かい波は Bump
    m = bpy.data.materials.new("Ike")
    m.use_nodes = True
    nt = m.node_tree
    b = nt.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (0.006, 0.010, 0.008, 1)
    b.inputs["Roughness"].default_value = 0.03
    b.inputs["IOR"].default_value = 1.33
    tc, nz, bp = nt.nodes.new("ShaderNodeTexCoord"), nt.nodes.new("ShaderNodeTexNoise"), nt.nodes.new("ShaderNodeBump")
    nz.inputs["Scale"].default_value, nz.inputs["Detail"].default_value = 1.6, 2.0
    bp.inputs["Strength"].default_value, bp.inputs["Distance"].default_value = 1.0, 0.018
    nt.links.new(tc.outputs["Object"], nz.inputs["Vector"])
    nt.links.new(nz.outputs["Fac"], bp.inputs["Height"])
    nt.links.new(bp.outputs["Normal"], b.inputs["Normal"])
    quad("Ike", [(10, -120, GROUND - 0.22), (31, -120, GROUND - 0.22), (31, 140, GROUND - 0.22), (10, 140, GROUND - 0.22)], m)
    # 木立: でこぼこの球を重ねた木を、向こう岸に並べる
    ha = principled("Ha", (0.018, 0.028, 0.011) if yugure else (0.05, 0.075, 0.03), 0.7)
    blendrt(ha, spec_shape=LEAF)
    if yugure:
        ha.node_tree.nodes["Principled BSDF"].inputs["Specular IOR Level"].default_value = 0.1
    crowns = []
    for i in range(3):
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=5, radius=1.0, location=(0, 0, -50))
        o = bpy.context.object
        o.name = f"Kodachi{i}"
        o.data.materials.append(ha)
        for v in o.data.vertices:
            p = v.co.copy()
            v.co = p * (1 + 0.30 * noise.noise(p * 2.1 + Vector((i * 9, 0, 0))) + 0.22 * noise.noise(p * 5.0 + Vector((0, i * 7, 0))) + 0.16 * noise.noise(p * 12.0))
        crowns.append(o.data)
        bpy.data.objects.remove(o)
    for i in range(150):
        y = -55 + 115 * (i + rng.random()) / 150
        x = rng.uniform(33, 48)
        h = rng.uniform(1.6, 3.2) + 1.4 * max(0.0, math.sin(y * 0.11 + 1.0)) + (x - 33) * 0.05
        for k in range(3):
            o = bpy.data.objects.new(f"Ki{i}_{k}", crowns[(i + k) % 3])
            s = h * (0.42, 0.36, 0.26)[k]
            o.scale = (s * rng.uniform(0.9, 1.3), s * rng.uniform(0.9, 1.3), s)
            o.rotation_euler = (0, 0, rng.uniform(0, 6.28))
            o.location = (x + rng.uniform(-0.6, 0.6), y + rng.uniform(-0.6, 0.6), GROUND + h * (0.40, 0.72, 0.98)[k])
            sc.collection.objects.link(o)
    if hiroen:
        # 北も岸と木立で囲む（板に沿って北を見るので）
        box("KishiKita", -30, 160, 46, 400, GROUND - 0.4, GROUND + 0.12, bpy.data.materials["Kishi"])
        for i in range(110):
            x, y = -15 + 60 * (i + rng.random()) / 110, rng.uniform(48, 62)
            h = rng.uniform(1.8, 3.4) + 1.2 * max(0.0, math.sin(x * 0.17 + 2.0)) + (y - 48) * 0.06
            for k in range(3):
                o = bpy.data.objects.new(f"KiKita{i}_{k}", crowns[(i + k) % 3])
                s = h * (0.42, 0.36, 0.26)[k]
                o.scale = (s * rng.uniform(0.9, 1.3), s * rng.uniform(0.9, 1.3), s)
                o.rotation_euler = (0, 0, rng.uniform(0, 6.28))
                o.location = (x + rng.uniform(-0.6, 0.6), y + rng.uniform(-0.6, 0.6), GROUND + h * (0.40, 0.72, 0.98)[k])
                sc.collection.objects.link(o)
        # 床下を閉じる壁（西の残照が床下を抜けて、月見台の杭に当たらないように）
        box("Yukashita", -0.2, 0.0, -0.2, L + 0.2, GROUND - 0.3, -0.3, M_TSUCHI)


def nuno(m, scale, dist, color=None, detail=6.0):
    """Noise で、細かい凹凸（Bump）と色のまだらを付ける"""
    nt = m.node_tree
    b = nt.nodes["Principled BSDF"]
    tc, nz, bp = nt.nodes.new("ShaderNodeTexCoord"), nt.nodes.new("ShaderNodeTexNoise"), nt.nodes.new("ShaderNodeBump")
    nz.inputs["Scale"].default_value, nz.inputs["Detail"].default_value = scale, detail
    bp.inputs["Strength"].default_value, bp.inputs["Distance"].default_value = 1.0, dist
    nt.links.new(tc.outputs["Object"], nz.inputs["Vector"])
    nt.links.new(nz.outputs["Fac"], bp.inputs["Height"])
    nt.links.new(bp.outputs["Normal"], b.inputs["Normal"])
    if color:
        r = nt.nodes.new("ShaderNodeValToRGB")
        r.color_ramp.elements[0].position, r.color_ramp.elements[1].position = 0.38, 0.62
        r.color_ramp.elements[0].color = b.inputs["Base Color"].default_value
        r.color_ramp.elements[1].color = (*color, 1)
        nt.links.new(nz.outputs["Fac"], r.inputs["Fac"])
        nt.links.new(r.outputs["Color"], b.inputs["Base Color"])


def koke_jimen(m):
    """苔の地面（段階 60）。平らな面に色のまだらを付けただけだと、フェルトか人工芝に見えるので、苔の茎の先が作る細かな粒、
    株（クッション）の盛り上がり、種類ごとのまだら、苔の切れ目の土を、色と陰影（バンプ）で重ねる。形は動かさない（地面を細かく
    割ると三角形が増え、桜の書院が上限を超える）。値はどれも見積もり:
      - 茎の先: スギゴケ・ハイゴケの茎は 3〜5 mm おきに立ち、先は明るく、間は暗い影になる（茎の間隔は写真から見積もり）
      - 株: 20〜30 cm の盛り上がりが 1〜2 cm。盛り上がった所は日が当たって明るい
      - 種類: 濃い緑のスギゴケと、黄緑のハイゴケ（日向で黄色くなる）が 1 m ほどのまだらに分かれる
      - 切れ目: 苔の薄い所に土が少し出る（1 割ほど）
    縁から見る角度では茎の先が光を返すので、細かい毛のような光沢（Sheen）を少し付ける"""
    nt = m.node_tree
    N, L = nt.nodes, nt.links
    b = N["Principled BSDF"]

    def node(t, **kw):
        n = N.new(t)
        for k, v in kw.items():
            setattr(n, k, v)
        return n

    def inp(sock, v):
        if isinstance(v, (int, float)):
            sock.default_value = v
        elif isinstance(v, tuple):
            sock.default_value = (*v, 1.0) if len(v) == 3 and sock.type == "RGBA" else v
        else:
            L.new(v, sock)

    def math_(op, x, y=0.0, z=None):
        n = node("ShaderNodeMath", operation=op)
        inp(n.inputs[0], x)
        inp(n.inputs[1], y)
        if z is not None:
            inp(n.inputs[2], z)
        return n.outputs[0]

    def rng(x, a, c, lo=0.0, hi=1.0):
        n = node("ShaderNodeMapRange", clamp=True)
        inp(n.inputs["Value"], x)
        n.inputs["From Min"].default_value, n.inputs["From Max"].default_value = a, c
        n.inputs["To Min"].default_value, n.inputs["To Max"].default_value = lo, hi
        return n.outputs["Result"]

    def mix(fac, a, c):
        n = node("ShaderNodeMix", data_type="RGBA", clamp_result=True)
        inp(n.inputs[0], fac)
        inp(n.inputs[6], a)
        inp(n.inputs[7], c)
        return n.outputs[2]

    tc = node("ShaderNodeTexCoord")
    P = tc.outputs["Object"]

    def noise(scale, detail=4.0, r=0.55):
        n = node("ShaderNodeTexNoise")
        n.inputs["Scale"].default_value, n.inputs["Detail"].default_value, n.inputs["Roughness"].default_value = scale, detail, r
        L.new(P, n.inputs["Vector"])
        return n.outputs["Fac"]

    # 茎の先（3〜5 mm おき）と、その中の葉先（1 mm ほど）
    v = node("ShaderNodeTexVoronoi", feature="F1")
    v.inputs["Scale"].default_value = 240.0
    v.inputs["Randomness"].default_value = 0.9
    L.new(P, v.inputs["Vector"])
    saki = rng(v.outputs["Distance"], 0.55, 0.05)                  # 茎の真上で 1
    hasaki = noise(900.0, 2.0, 0.6)
    # 株（クッション）: 丸い盛り上がりが寄り集まり、間は曲がった細い溝になる。ノイズから 0.5 を引いた絶対値（billow）は、
    # 丸い頂と V 字の谷を作るので、それを 25 cm と 8 cm の大きさで重ねる
    def billow(scale, seed):
        n = node("ShaderNodeTexNoise")
        n.inputs["Scale"].default_value, n.inputs["Detail"].default_value, n.inputs["Roughness"].default_value = scale, 2.0, 0.5
        q = node("ShaderNodeVectorMath", operation="ADD")
        L.new(P, q.inputs[0])
        q.inputs[1].default_value = (seed * 3.1, seed * 1.7, 0.0)
        L.new(q.outputs[0], n.inputs["Vector"])
        return math_("ABSOLUTE", math_("SUBTRACT", n.outputs["Fac"], 0.5))
    b1, b2 = billow(4.0, 1.3), billow(12.0, 4.7)
    kabu = math_("MULTIPLY_ADD", b1, 1.3, math_("MULTIPLY", b2, 0.7))    # 0〜1 ほど
    mizo = math_("MULTIPLY", rng(b1, 0.035, 0.0), rng(noise(2.6, 3.0, 0.6), 0.45, 0.6))   # 大きな株の境の溝（半分ほど）
    shu = noise(0.9, 5.0, 0.6)                                       # 種類のまだら
    kire = noise(1.7, 6.0, 0.65)                                     # 苔の切れ目
    sugi, hai = (0.020, 0.042, 0.009), (0.075, 0.082, 0.014)
    c = mix(rng(shu, 0.42, 0.58), sugi, hai)
    c = mix(math_("MULTIPLY", mizo, 0.8), c, tuple(x * 0.35 for x in sugi))        # 株の境の溝は暗い
    c = mix(rng(kabu, 0.4, 0.0, 0.0, 0.4), c, tuple(x * 0.6 for x in sugi))        # 低い所は影と湿りで暗い
    # 茎の先は明るく、間は暗い
    lit = math_("MULTIPLY_ADD", saki, 0.9, 0.45)
    lit = math_("MULTIPLY_ADD", hasaki, 0.25, math_("SUBTRACT", lit, 0.12))
    cm = node("ShaderNodeVectorMath", operation="SCALE")
    L.new(c, cm.inputs[0])
    L.new(lit, cm.inputs["Scale"])
    c = cm.outputs[0]
    # 枯れた茶色の点と、苔の切れ目の土
    c = mix(math_("MULTIPLY", rng(noise(12.0, 3.0, 0.6), 0.66, 0.72), 0.7), c, (0.055, 0.045, 0.022))
    tsuchi = math_("MULTIPLY", rng(kire, 0.66, 0.72), rng(saki, 0.7, 0.2, 0.55, 1.0))
    c = mix(tsuchi, c, (0.075, 0.058, 0.040))
    L.new(c, b.inputs["Base Color"])
    # 凹凸（バンプ。形は動かさない）: 株の盛り上がり 2 cm ほど、小さな塊 4 mm ほど、株の境の溝と苔の切れ目は低く、茎の先 2 mm
    ko = noise(14.0, 3.0, 0.6)
    h = math_("MULTIPLY_ADD", kabu, 0.022, math_("MULTIPLY", ko, 0.004))
    h = math_("SUBTRACT", h, math_("MULTIPLY", mizo, 0.008))
    h = math_("SUBTRACT", h, math_("MULTIPLY", rng(kire, 0.6, 0.72), 0.012))
    h = math_("MULTIPLY_ADD", saki, math_("MULTIPLY", math_("SUBTRACT", 1.0, tsuchi), 0.002), h)
    bp = node("ShaderNodeBump")
    bp.inputs["Strength"].default_value, bp.inputs["Distance"].default_value = 1.0, 1.0
    L.new(h, bp.inputs["Height"])
    L.new(bp.outputs["Normal"], b.inputs["Normal"])
    # 苔は茎と葉が重なり合っていて、なめらかな面のように空を映さない。浅い角度での映り込み（フレネル）を弱くする
    b.inputs["Roughness"].default_value = 1.0
    b.inputs["Specular IOR Level"].default_value = 0.15
    b.inputs["Sheen Weight"].default_value = 0.12
    b.inputs["Sheen Roughness"].default_value = 0.45
    b.inputs["Sheen Tint"].default_value = (0.45, 0.65, 0.2, 1.0)


def amaagari_niwa():
    """雨上がりの庭（段階 42）: 濡れた土と水たまり、苔の盛り上がり、沓脱石から続く飛石、軒先の雨落ちの小石"""
    rng = random.Random(42)

    tsuchi = principled("NureTsuchi", (0.20, 0.145, 0.095), 0.95)
    nuno(tsuchi, 45.0, 0.005, (0.29, 0.22, 0.15))
    koke = principled("Koke", (0.085, 0.13, 0.03), 0.9)
    nuno(koke, 160.0, 0.006, (0.19, 0.25, 0.07), 3.0)
    ishi = [principled(f"Ishi{i}", c, 0.75) for i, c in enumerate(((0.17, 0.17, 0.165), (0.21, 0.20, 0.18), (0.14, 0.15, 0.155)))]
    for m, c in zip(ishi, ((0.36, 0.355, 0.34), (0.40, 0.38, 0.34), (0.30, 0.31, 0.31))):
        nuno(m, 55.0, 0.0018, c)
    for m, shape in ((tsuchi, EARTH), (koke, LEAF), *((m, EARTH) for m in ishi)):
        blendrt(m, spec_shape=shape if m not in ishi else 0)
    if use_nure:
        blendrt(tsuchi, use_nure=True, nure_soak=0.4, nure_smooth=0.45, nure_rough=0.42, nure_puddle=0.5, nure_puddle_size=1.1)
        blendrt(koke, use_nure=True, nure_soak=0.15, nure_smooth=0.0, nure_rough=0.45)
        for m in ishi:
            blendrt(m, use_nure=True, nure_amount=0.97, nure_patch=0.12, nure_soak=0.2, nure_smooth=0.75, nure_rough=0.16, nure_puddle=0.12, nure_puddle_size=0.12)
    XE = W + EN + 0.2
    quad("Tsuchi", [(XE + 0.55, -14, GROUND), (30, -14, GROUND), (30, 20, GROUND), (XE + 0.55, 20, GROUND)], tsuchi)
    # 軒の下と床下は、雨がかからず乾いている
    kawaki = tsuchi.copy()
    kawaki.name = "KawakiTsuchi"
    blendrt(kawaki, use_nure=False)
    quad("KawakiTsuchi", [(XE - 3, -14, GROUND), (XE + 0.55, -14, GROUND), (XE + 0.55, 20, GROUND), (XE - 3, 20, GROUND)], kawaki)

    # 飛石: 沓脱石から、ゆるく曲がって手前へ
    michi = [(7.62, 2.75, 0.31), (8.20, 2.40, 0.27), (8.76, 2.62, 0.28), (9.30, 2.22, 0.26), (9.86, 2.52, 0.31), (10.45, 2.20, 0.30), (11.1, 2.45, 0.32)]
    # 土が見える所（飛石のまわりと、低くて水のたまる所）
    hikui = michi + [(8.3, 3.15, 0.40), (9.0, 3.20, 0.42), (9.7, 3.25, 0.30), (7.4, 1.9, 0.3), (7.4, 3.6, 0.35)]

    def stone(name, x, y, r, top, sx, sy, mat, k, flat=True):
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=6, radius=1.0, location=(x, y, 0.0))
        o = bpy.context.object
        o.name = name
        for v in o.data.vertices:
            p = v.co.copy()
            s = 1 + 0.30 * noise.noise(p * 1.3 + Vector((k * 7.3, 0, 0))) + 0.07 * noise.noise(p * 4.0 + Vector((0, k * 5.1, 0)))
            q = Vector((p.x * sx * r, p.y * sy * r, p.z * 0.75 * r)) * s
            z = GROUND + q.z
            if flat:    # 上は、ほぼ平らでゆるくくぼんだ面にする。角は丸める
                lim = GROUND + top + 0.010 * noise.noise(Vector((q.x * 7 + k, q.y * 7, 0))) + 0.003 * noise.noise(Vector((q.x * 30, q.y * 30, k)))
                t = 0.012
                d = max(-60.0, min(60.0, (z - lim) / t))
                z = lim - t * math.log(1 + math.exp(-d))
            v.co = (q.x, q.y, z)
        for q in o.data.polygons:
            q.use_smooth = True
        o.rotation_euler = (0, 0, k * 1.7 if not name.startswith("Kutsu") else 0.0)
        o.data.materials.append(mat)
        return o

    for i, (x, y, r) in enumerate(michi):
        stone(f"Tobiishi{i}", x, y, r, 0.055 + 0.012 * (i % 3), 1.0 + 0.1 * (i % 2), 0.92, ishi[i % 3], i + 1)
    # 沓脱石: 大きく平たい石
    stone("Kutsunugi", XE + 0.42, 2.80, 0.62, 0.27, 0.62, 1.35, ishi[0], 9)

    # 苔: 道からはなれるほど盛り上がる。土の面より下がった所は土が見える
    n0, n1 = 520, 620
    X0, X1, Y0, Y1 = XE + 1.35, 12.6, -2.2, 7.8
    verts, faces = [], []
    for j in range(n1 + 1):
        for i in range(n0 + 1):
            x, y = X0 + (X1 - X0) * i / n0, Y0 + (Y1 - Y0) * j / n1
            d = min(math.hypot(x - a, y - b) - r for a, b, r in hikui)
            p = Vector((x, y, 0))
            h = 0.15 * (1 - math.exp(-max(d - 0.25, 0.0) / 0.6)) - 0.055 + 0.07 * noise.noise(p * 1.3) + 0.02 * noise.noise(p * 5.0)
            h -= 0.10 * max(0.0, 1 - (x - X0) / 0.35)
            if h > -0.02:      # こんもりした株
                h += 0.016 * abs(noise.noise(p * 13.0)) + 0.008 * noise.noise(p * 34.0) + 0.004 * noise.noise(p * 80.0)
            verts.append((x, y, GROUND + h))
    for j in range(n1):
        for i in range(n0):
            a = j * (n0 + 1) + i
            if max(verts[k][2] for k in (a, a + 1, a + n0 + 2, a + n0 + 1)) > GROUND - 0.01:
                faces.append((a, a + 1, a + n0 + 2, a + n0 + 1))
    me = bpy.data.meshes.new("Koke")
    me.from_pydata(verts, [], faces)
    for q in me.polygons:
        q.use_smooth = True
    me.materials.append(koke)
    sc.collection.objects.link(bpy.data.objects.new("Koke", me))

    # 雨落ち: 軒先の真下に並べた小石
    kata = []
    for k in range(4):
        o = stone(f"Koishi{k}", 0, 0, 1.0, 9.0, 1.0, 0.8, ishi[k % 3], 20 + k, flat=False)
        o.data.transform(Matrix.Translation((0, 0, -GROUND)))
        kata.append(o.data)
        bpy.data.objects.remove(o)
    XN = W + EN + NOKI
    for i in range(1500):
        o = bpy.data.objects.new(f"Koishi_{i}", kata[i % 4])
        s = rng.uniform(0.018, 0.036)
        o.location = (XN + rng.uniform(-0.15, 0.15), rng.uniform(-2.0, L + 2.0), GROUND + rng.uniform(-0.006, 0.022))
        o.scale = (s * rng.uniform(0.9, 1.4), s, s)
        o.rotation_euler = (rng.uniform(-0.3, 0.3), rng.uniform(-0.3, 0.3), rng.uniform(0, 6.28))
        sc.collection.objects.link(o)
    # 刈り込み: 壁の前の、丸く刈った低い木
    ha = principled("KarikomiHa", (0.045, 0.075, 0.025), 0.7)
    nuno(ha, 70.0, 0.03, (0.09, 0.13, 0.045), 4.0)
    blendrt(ha, spec_shape=LEAF)
    if use_nure:
        blendrt(ha, use_nure=True, nure_soak=0.0, nure_smooth=0.0, nure_rough=0.4)
    for k, (x, y, r, h) in enumerate(((6.55, -0.95, 0.62, 0.62), (6.75, -2.0, 0.75, 0.85), (6.5, -3.2, 0.8, 0.7), (6.7, L + 1.15, 0.6, 0.7))):
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=7, radius=1.0, location=(x, y, GROUND))
        o = bpy.context.object
        o.name = f"Karikomi{k}"
        for v in o.data.vertices:
            c = v.co.copy()
            f = 1 + 0.10 * noise.noise(c * 2.0 + Vector((k * 9, 0, 0))) + 0.09 * noise.noise(c * 14.0) + 0.07 * noise.noise(c * 37.0)
            v.co = Vector((c.x * r, c.y * r, c.z * h)) * f
        for q in o.data.polygons:
            q.use_smooth = True
        o.data.materials.append(ha)
    for j, (a, c) in enumerate(((-0.26, 0.0), (L, L + 0.26))):      # 広縁の両端の、障子の脇の壁
        box(f"WakiKabe{j}", W - 0.05, W, a, c, -0.1, 2.6, M_TSUCHI)
    # 床下を閉じる板と、両脇の壁の続き・植え込み
    box("Yukashita", W + 0.6, W + 0.65, -3.0, L + 3.0, GROUND - 0.1, -0.3, M_TSUCHI)
    for s0, s1, nm in ((-6.0, -0.26, "S"), (L + 0.26, L + 6.0, "N")):
        box(f"Sode{nm}", W + EN - 0.05, W + EN + 0.05, s0, s1, GROUND, 2.6, M_TSUCHI)
        box(f"Ura{nm}", W + 0.6, W + 0.65, s0, s1, GROUND, 2.6, M_TSUCHI)      # 壁の裏（床下から空が見えないように）
        a, c = (-7.0, -1.0) if nm == "S" else (L + 1.0, L + 7.0)
        box(f"Yane{nm}", W, XN, a, c, 2.6, 2.7, M_NOKI)
        quad(f"Noki{nm}", [(W + EN, a, 2.56), (W + EN, c, 2.56), (XN, c, 2.25), (XN, a, 2.25)], M_NOKI)


def momiji_wo_ueru(Y, oka, ki, jimen, ishis, toro, kaki, maru, XE):
    """もみじの木を植え、落ち葉を散らす（段階 54）"""
    import importlib.util

    sys.modules["yuki"] = Y
    spec = importlib.util.spec_from_file_location("ha", os.path.join(here, "../addon/blendrt/ha.py"))
    A = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(A)
    iro = {"Aka": dict(ha_turn=0.94, ha_ant=20.0), "Daidai": dict(ha_turn=0.92, ha_ant=4.0), "Irozuki": dict(ha_turn=0.72, ha_ant=14.0)}
    iro = {k: A.ha_material(k, ha_mura=0.22, ha_mura_size=0.9, ha_layers=1.25, **v) for k, v in iro.items()}
    ki = A.juhi_material("MomijiKihada", A.IROHA)      # 段階 61: 育ち方から作る幹と、種類と樹齢から決める樹皮
    blendrt(ki, spec_shape=WOOD)
    if "nosuke" in args[1:]:
        for (k, m), c in zip(iro.items(), ((0.248, 0.063, 0.043), (0.329, 0.169, 0.044), (0.091, 0.052, 0.040))):    # 葉の式の反射率（むらのないとき）
            m.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (*c, 1)
            blendrt(m, use_ha=False)
    trees = []
    for k, (x, y, h, c, lean) in enumerate(((10.9, 5.9, 4.6, "Aka", (-0.10, -0.15)), (12.7, 2.3, 5.2, "Daidai", (-0.05, 0.05)), (10.3, -0.9, 4.7, "Aka", (-0.12, 0.10)),
                                           (14.2, -2.6, 5.4, "Irozuki", (0.0, 0.1)), (15.2, 5.4, 5.8, "Aka", (0.0, -0.1)), (9.0, -3.4, 5.0, "Aka", (0.02, 0.22)), (15.8, 1.6, 5.6, "Irozuki", (0.0, 0.0)),
                                           (12.6, 9.4, 5.2, "Daidai", (0.0, -0.1)), (15.5, 10.5, 5.6, "Aka", (0.0, 0.0)))):
        o = A.momiji_ki(f"Momiji{k}", height=h, size=0.058, detail=1 if x < 12 else 0, seed=k + 11, ha=iro[c], ki=ki, density=0.9, lean=lean, shu=A.IROHA)
        o.location = (x, y, oka(x, y))
        trees.append(o)
        print("もみじ", k, "葉", o["blendrt_leaves"])
    bpy.context.view_layer.update()
    ochiba = A.ha_material("Ochiba", ha_turn=0.95, ha_ant=17.0, ha_brown=0.25, ha_mura=0.40, ha_mura_size=0.25)
    ochiba.node_tree.nodes["Principled BSDF"].inputs["Roughness"].default_value = 0.6
    tate = [o for o in sc.collection.objects if o.type == "MESH" and o.name.startswith(("Yane", "Noki", "Yuka", "EnTenjo", "Sode", "Kabe", "EnKabe", "Hashira"))]
    yuka = [bpy.data.objects["Yuka"]]
    niwa = [jimen, *ishis]
    every = [*niwa, *toro, *kaki, *maru, *trees, *tate]
    w = A.under_trees(trees)
    for nm, obs, kw in (("Niwa", niwa, dict(density=420, detail=1, bounds=(XE - 0.4, 12.0, -3.5, 11.5), weight=lambda x, y: 0.14 + 0.86 * w(x, y))),
                        ("Oku", niwa, dict(density=300, detail=0, bounds=(12.0, 19.0, -7.0, 13.0), weight=lambda x, y: 0.1 + 0.9 * w(x, y))),
                        ("Toro", toro, dict(density=160, detail=1, mura=0.0)), ("Karikomi", maru, dict(density=90, detail=1, slope=62.0)),
                        ("En", yuka, dict(density=60, detail=2, wind=80.0, mura=0.3, bounds=(W + EN - 1.2, XE, 0.0, L)))):
        o = A.chirasu(obs, [q for q in every if q not in obs], size=0.055, seed=54, name="Ochiba" + nm, material=ochiba, **kw)
        print("落ち葉", nm, o and o["blendrt_leaves"], "枚")


# 桜 1 本に花の小枝を付ける所の数（段階 61）。ソメイヨシノは太い枝が何度も分かれて樹冠いっぱいに広がるので、1000 か所では枝が透ける。
# 段階 59 から CLI は使い回す小枝をインスタンスで置くので、増やしても GPU に持つ三角形はほとんど増えない
HANA_KAZU = 2500


def sakura_wo_ueru(Y, oka, jimen, ishis, toro, kaki, maru, XE):
    """満開の桜を植え、散った花びらを置く（段階 55）"""
    import importlib.util

    sys.modules["yuki"] = Y
    spec = importlib.util.spec_from_file_location("ha", os.path.join(here, "../addon/blendrt/ha.py"))
    A = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(A)
    # ソメイヨシノ: 樹皮は種類と樹齢から決める（段階 61）。萼と花柄は赤茶、雄しべは白から淡い紅、葯は黄
    ki = A.juhi_material("SakuraKihada", A.SOMEI)
    blendrt(ki, spec_shape=WOOD)
    gaku = principled("Gaku", (0.20, 0.045, 0.035), 0.5)
    shibe = A.hana_material("Shibe", hana_ant=1.2, hana_ura=1.0, hana_moto=0.0, hana_inner=0.0, hana_thick=0.08, hana_size=0.009)
    yaku = principled("Yaku", (0.60, 0.40, 0.09), 0.6)
    hana = A.hana_material("Hanabira", hana_mura=0.3, hana_mura_size=0.6)
    trees = []
    for k, (x, y, h, sp, lean, det) in enumerate(((10.3, 5.7, 5.4, 1.7, (-0.25, -0.10), 1), (12.4, -0.2, 5.8, 1.6, (-0.10, 0.12), 1), (15.6, 8.6, 6.2, 1.5, (0.0, -0.1), 0),
                                                  (16.2, 2.6, 6.0, 1.5, (0.0, 0.0), 0), (15.0, -4.6, 5.6, 1.5, (0.0, 0.1), 0))):
        o = A.sakura_ki(f"Sakura{k}", height=h, spread=sp, detail=det, seed=k + 55, hana=hana, ki=ki, gaku=gaku, shibe=shibe, yaku=yaku, density=1.5, lean=lean, shu=A.SOMEI, ha_kazu=HANA_KAZU)
        o.location = (x, y, oka(x, y))
        trees.append(o)
        print("桜", k, "花びら", o["blendrt_leaves"])
    bpy.context.view_layer.update()
    chiru = A.hana_material("Chiru", hana_hiraki=0.9, hana_brown=0.04, hana_mura=0.45, hana_mura_size=0.3)
    if "nosuke" in args[1:]:
        for m, c in ((hana, (0.439, 0.367, 0.373)), (chiru, (0.433, 0.376, 0.375)), (shibe, (0.439, 0.33, 0.34))):     # 花びらの式の表の反射率（付け根の濃さ・むらのないとき）
            m.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (*c, 1)
            blendrt(m, use_hana=False)
    tate = [o for o in sc.collection.objects if o.type == "MESH" and o.name.startswith(("Yane", "Noki", "Yuka", "EnTenjo", "Sode", "Kabe", "EnKabe", "Hashira"))]
    yuka = [bpy.data.objects["Yuka"]]
    niwa = [jimen, *ishis]
    every = [*niwa, *toro, *kaki, *maru, *trees, *tate]
    w = A.under_trees(trees)
    for nm, obs, kw in (("Niwa", niwa, dict(density=2400, detail=0, bounds=(XE - 0.4, 12.5, -3.5, 11.5), weight=lambda x, y: 0.06 + 0.94 * w(x, y))),
                        ("Toro", toro, dict(density=500, detail=1, mura=0.0)), ("Karikomi", maru, dict(density=300, detail=0, slope=62.0)),
                        ("En", yuka, dict(density=90, detail=2, wind=80.0, mura=0.4, bounds=(W + EN - 1.2, XE, 0.0, L)))):
        o = A.chirasu(obs, [q for q in every if q not in obs], size=0.016, kind=A.HANA, dry=0.25, seed=55, name="Chiru" + nm, material=chiru, maximum=600_000, **kw)
        print("花びら", nm, o and o["blendrt_leaves"], "枚")
    return trees


def natsu_wo_ueru(Y, oka, ki, jimen, ishis, toro, kaki, maru, XE):
    """青もみじと紫陽花を植える（段階 56）。hotaru なら、紫陽花のまわりと庭の上に蛍を飛ばす"""
    import importlib.util

    sys.modules["yuki"] = Y
    spec = importlib.util.spec_from_file_location("ha", os.path.join(here, "../addon/blendrt/ha.py"))
    A = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(A)
    # 青もみじ: 紅葉の庭と同じ木を、夏の緑の葉で
    iro = {"Ao": dict(ha_turn=0.0, ha_ant=1.5), "AoKi": dict(ha_turn=0.22, ha_ant=1.0)}
    iro = {k: A.ha_material(k, ha_mura=0.22, ha_mura_size=0.9, ha_layers=1.25, **v) for k, v in iro.items()}
    ki = A.juhi_material("MomijiKihada", A.IROHA)
    blendrt(ki, spec_shape=WOOD)
    for k, (x, y, h, c, lean) in enumerate(((10.9, 5.9, 4.6, "Ao", (-0.10, -0.15)), (12.7, 2.3, 5.2, "AoKi", (-0.05, 0.05)), (10.3, -0.9, 4.7, "Ao", (-0.12, 0.10)),
                                           (14.2, -2.6, 5.4, "AoKi", (0.0, 0.1)), (15.2, 5.4, 5.8, "Ao", (0.0, -0.1)), (9.0, -3.4, 5.0, "Ao", (0.02, 0.22)), (15.8, 1.6, 5.6, "AoKi", (0.0, 0.0)),
                                           (12.6, 9.4, 5.2, "Ao", (0.0, -0.1)), (15.5, 10.5, 5.6, "Ao", (0.0, 0.0)))):
        o = A.momiji_ki(f"Momiji{k}", height=h, size=0.058, detail=1 if x < 12 else 0, seed=k + 11, ha=iro[c], ki=ki, density=0.9, lean=lean, shu=A.IROHA)
        o.location = (x, y, oka(x, y))
        print("青もみじ", k, "葉", o["blendrt_leaves"])
    # 紫陽花: 萼の色は、土のアルミニウムで決まる（アドオンの見本と同じ値）
    def gaku(name, al, kasen=False):
        return A.hana_material(name, use_ajisai=True, hana_ant=9.6 * (1.5 if kasen else 1.0), hana_al=al, hana_ura=1.0 if kasen else 0.6, hana_thick=0.3 if kasen else 0.2,
                               hana_hiraki=0.55, hana_moto=0.0, hana_inner=0.0 if kasen else 0.35, hana_mura=0.25, hana_mura_size=0.4, hana_size=0.0045 if kasen else 0.016)
    iro = {k: (gaku(f"Ajisai{k}", al), gaku(f"AjisaiKasen{k}", al, True)) for k, al in (("Ao", 1.0), ("Murasaki", 0.3), ("Beni", 0.03))}
    leaf = A.ha_material("AjisaiHa", ha_kind=2, ha_turn=0.0, ha_ant=1.0, ha_layers=1.8, ha_size=0.16, ha_mura=0.15, ha_mura_size=0.5)
    kuki = principled("AjisaiKuki", (0.13, 0.17, 0.07), 0.6)
    kabu = []
    for k, (x, y, h, wd, c, kind) in enumerate(((7.2, 5.0, 1.2, 1.8, "Ao", A.TEMARI), (7.0, 0.4, 1.1, 1.7, "Murasaki", A.TEMARI), (10.0, 7.9, 1.2, 1.6, "Ao", A.GAKU),
                                                (11.7, 1.4, 1.1, 1.5, "Ao", A.TEMARI), (12.6, 5.6, 1.2, 1.6, "Murasaki", A.GAKU), (8.1, 7.4, 1.0, 1.3, "Beni", A.TEMARI))):
        g, ks = iro[c]
        o = A.ajisai_kabu(f"Ajisai{k}", height=h, width=wd, kind=kind, seed=k + 56, gaku=g, ha=leaf, kuki=kuki, shin=ks, kasen=ks, detail=1 if x < 11 else 0)
        o.location = (x, y, oka(x, y))
        kabu.append(o)
        print("紫陽花", k, "萼", o["blendrt_leaves"])
    if hanabi:
        hanabi_wo_utsu()
    if not hotaru:
        return
    # 蛍: 1.5 割は広縁の先の近い所、5 割は紫陽花のまわり（葉の上を、低く）、3.5 割は庭の上を飛ぶ。半分ほどは、明滅の消えている間で写らない
    spec = importlib.util.spec_from_file_location("hotaru", os.path.join(here, "../addon/blendrt/hotaru.py"))
    HO = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(HO)
    rng = random.Random(56)
    pts = []
    for i in range(110 if nagaku else 160):
        u = rng.random()
        if u < 0.15:        # 広縁の先の、近い所（見る人から 3〜5 m）
            x, y = rng.uniform(XE + 0.3, 8.0), rng.uniform(0.5, 6.0)
            z = oka(x, y) + rng.uniform(0.4, 1.6)
        elif u < 0.65:
            o = rng.choice(kabu)
            a, r = rng.uniform(0, 2 * math.pi), rng.uniform(0.3, 1.1)
            x, y = o.location.x + r * math.cos(a), o.location.y + r * math.sin(a)
            z = oka(x, y) + rng.uniform(0.3, 1.5)
        else:
            x, y = rng.uniform(XE + 0.8, 14.0), rng.uniform(-3.0, 8.5)
            z = oka(x, y) + 0.3 + 2.2 * rng.random() ** 1.5
        pts.append(Vector((x, y, z)))
    o = HO.hotaru_tobasu("Hotaru", pts, photons=3e10, period=2.0, on=1.0, exposure=4.0 if nagaku else 0.0, speed=0.3, seed=56)
    print("蛍", len(pts), "匹、明滅の山の輝度", o["blendrt_hotaru_cd_m2"], "cd/m²")


def hanabi_wo_utsu():
    """夏の夜の花火（段階 58。段階 68 から光源）: 庭の木立の上に開く割物を、目で見たように（残像 0.1 秒）描く。筒は開く所の真下の地面"""
    import importlib.util

    spec = importlib.util.spec_from_file_location("hanabi", os.path.join(here, "../addon/blendrt/hanabi.py"))
    HB = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(HB)
    # 方位と距離は、見る人（縁ぎわに座った所）から
    for k, (az, dist, gou, kata, iro, shin, t0) in enumerate(HANABI):
        a = math.radians(az)
        c = (W + EN - 1.2 + dist * math.cos(a), 2.4 + dist * math.sin(a), 0.0)
        # シーンの時刻が、開いてから t0 秒になるように打ち上げる
        now = sc.frame_current / sc.render.fps
        v0, t_rise = HB.shell_rise(gou)
        HB.hanabi_light(f"Hanabi{k}", tsutsu=c, gou=gou, kata=kata, iro=iro, shin=shin, launch=now - t_rise - t0, eye=HB.EYE)
        print("花火", k, f"{gou} 号", kata, iro, "打ち出し", round(v0), "m/s、開くまで", round(t_rise, 2), "秒")


# 花火の玉: (方位 °（+x から +y へ）, 距離 m, 号数, 型, 親星の色, 芯の色, 見る時刻（開いてからの秒）)
HANABI = ((4.0, 700.0, 10, "kiku", ("aka", "midori"), ("ki",), 1.6),
          (25.0, 450.0, 5, "botan", ("murasaki",), ("midori",), 0.8),
          (-12.0, 480.0, 5, "kiku", ("ao", "daidai"), (), 1.1))
HANABI_EV = 7.0


def kagaribi(x, y, z0):
    """篝火（段階 55）: 3 本の脚の上の鉄の籠に、割った松を燃やす。炎は blendrt の炎の光源。
    光度は見積もり: 煤の多い炎の輝度を 1.5×10⁴ cd/m²（ろうそくの炎と同じほど）、高さ 0.45 m・幅 0.25 m の炎の見かけの面積を 0.03 m² として 450 cd。
    段階 62: 薪の火は 1 つのなめらかな炎ではなく、割った松の 1 本ずつから立つ何本もの炎の舌が、外へ傾きながらゆらぐ。真ん中の太い炎と、
    まわりの細い舌に分け、舌は外側ほど薄く（光を出す煤が少なく）低い温度にする。1 つの雫の形だと、白い電球のように見えた。
    段階 63: 炎を薪の火（燃えるガスの塊の集まり。src/maki.rs）にし、薪を籠に投げ入れた置き方を渡す"""
    tetsu = principled("Tetsu", (0.03, 0.028, 0.026), 0.6)
    maki = principled("Maki", (0.05, 0.03, 0.02), 0.85)
    # 熾（おき）: 燃えている薪の下の方は赤く光る（段階 62）。光は見積もりで、炎の光に比べてずっと暗く、橙のまま見える明るさにする
    oki = principled("Oki", (0.05, 0.03, 0.02), 0.85, **{"Emission Color": (1.0, 0.22, 0.03, 1.0), "Emission Strength": 0.12})
    H = 1.15
    for k in range(3):
        a = 2 * math.pi * k / 3
        p, q = Vector((x + 0.32 * math.cos(a), y + 0.32 * math.sin(a), z0)), Vector((x + 0.12 * math.cos(a), y + 0.12 * math.sin(a), z0 + H))
        bpy.ops.mesh.primitive_cylinder_add(vertices=8, radius=0.012, depth=(q - p).length, location=(p + q) / 2)
        o = bpy.context.object
        o.name = f"KagariAshi{k}"
        o.rotation_euler = (q - p).to_track_quat("Z", "Y").to_euler()
        o.data.materials.append(tetsu)
    for j in range(12):         # 籠: 縦の鉄の棒と輪
        a = 2 * math.pi * j / 12
        p = Vector((x + 0.16 * math.cos(a), y + 0.16 * math.sin(a), z0 + H))
        q = Vector((x + 0.24 * math.cos(a), y + 0.24 * math.sin(a), z0 + H + 0.30))
        bpy.ops.mesh.primitive_cylinder_add(vertices=6, radius=0.006, depth=(q - p).length, location=(p + q) / 2)
        o = bpy.context.object
        o.name = f"KagariKago{j}"
        o.rotation_euler = (q - p).to_track_quat("Z", "Y").to_euler()
        o.data.materials.append(tetsu)
    for r, z in ((0.16, H), (0.20, H + 0.15), (0.24, H + 0.30)):
        bpy.ops.mesh.primitive_torus_add(major_radius=r, minor_radius=0.007, major_segments=48, minor_segments=6, location=(x, y, z0 + z))
        bpy.context.object.data.materials.append(tetsu)
    rng = random.Random(int(x * 100 + y * 10))
    # 割った松を籠に投げ入れる（段階 63）。横に寝た薪が重なり、炎は籠いっぱいから立つ
    zb = z0 + H
    base = Vector((x, y, zb))
    logs = []
    for j in range(12):
        a, c = rng.uniform(0, 2 * math.pi), rng.uniform(0, 2 * math.pi)
        rr, h = 0.05 * math.sqrt(rng.uniform(0, 1)), zb + 0.04 + 0.16 * j / 12
        half, tilt, rad = rng.uniform(0.12, 0.15), rng.uniform(-0.35, 0.35), rng.uniform(0.022, 0.032)
        m = Vector((x + rr * math.cos(c), y + rr * math.sin(c), h))
        dv = Vector((math.cos(a) * math.cos(tilt), math.sin(a) * math.cos(tilt), math.sin(tilt))) * half
        bpy.ops.mesh.primitive_cylinder_add(vertices=7, radius=rad, depth=2 * half, location=m)
        o = bpy.context.object
        o.rotation_euler = dv.to_track_quat("Z", "Y").to_euler()
        o.data.materials.append(oki if j % 2 == 0 else maki)
        logs += [*(m - dv - base), *(m + dv - base), rad]
    # 炎は薪の火（段階 63）: 燃えるガスの塊が薪の表面から立つ。火床の径 0.32 m、炎の高さ 0.6 m（燃えている面から）、光度は前と同じ 450 cd
    l = bpy.data.lights.new("Kagaribi", "POINT")
    l.energy, l.color, l.shadow_soft_size = 4 * math.pi * 450.0 / LM, (1.0, 0.62, 0.30), 0.03
    blendrt(l, use_flame=True, flame_height=0.6, flame_width=0.32, flame_candela=450.0, flame_temperature=1900.0, use_flicker=True,
            flame_flicker=0.3, flame_draught=0.3, use_maki=True, maki_logs=logs)
    o = bpy.data.objects.new("Kagaribi", l)
    o.location = base
    sc.collection.objects.link(o)


def yuki_niwa():
    """雪の庭（段階 53）と紅葉の庭（段階 54）: 沓脱石と飛石、雪見灯籠、刈り込み、四つ目垣、裸の木かもみじ、遠くの木立"""
    import importlib.util

    spec = importlib.util.spec_from_file_location("yuki", os.path.join(here, "../addon/blendrt/yuki.py"))
    Y = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(Y)
    rng = random.Random(53)
    XE = W + EN + 0.2
    tsuchi = principled("Tsuchi", (0.15, 0.11, 0.07), 0.95)
    ishi = principled("Ishi", (0.23, 0.23, 0.22), 0.85)
    take = principled("Take", (0.36, 0.30, 0.15), 0.4)
    ki = principled("Ki", (0.075, 0.055, 0.042), 0.85)
    ha = principled("KarikomiHa", (0.035, 0.060, 0.022), 0.7)
    for m, shape in ((tsuchi, EARTH), (take, IGUSA), (ki, WOOD), (ha, LEAF)):
        blendrt(m, spec_shape=shape)
    if niwa_ki:      # 地面を苔にする
        koke = principled("Koke", (0.045, 0.062, 0.012), 0.9)
        koke_jimen(koke)
        blendrt(koke, spec_shape=LEAF)
        nuno(ha, 70.0, 0.03, (0.07, 0.11, 0.035), 4.0)
        nuno(ishi, 55.0, 0.0018, (0.34, 0.335, 0.32))

    def mesh(name, v, f, mat, loc=(0, 0, 0)):
        me = bpy.data.meshes.new(name)
        me.from_pydata([tuple(p) for p in v], [], f)
        me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
        me.materials.append(mat)
        o = bpy.data.objects.new(name, me)
        o.location = loc
        sc.collection.objects.link(o)
        return o

    def grid(name, x0, x1, y0, y1, nx, ny, h, mat):
        return mesh(name, [(x0 + (x1 - x0) * i / nx, y0 + (y1 - y0) * j / ny, h(x0 + (x1 - x0) * i / nx, y0 + (y1 - y0) * j / ny)) for j in range(ny + 1) for i in range(nx + 1)],
                    [(j * (nx + 1) + i, j * (nx + 1) + i + 1, (j + 1) * (nx + 1) + i + 1, (j + 1) * (nx + 1) + i) for j in range(ny) for i in range(nx)], mat)

    def kuru(name, prof, n, mat, loc, kaku=0):
        """まわした形。prof は（半径, 高さ）。kaku が 6 なら六角にする"""
        def r(a):
            return math.cos(math.pi / kaku) / math.cos((a % (2 * math.pi / kaku)) - math.pi / kaku) if kaku else 1.0
        v = [(q * r(2 * math.pi * k / n) * math.cos(2 * math.pi * k / n), q * r(2 * math.pi * k / n) * math.sin(2 * math.pi * k / n), z) for q, z in prof for k in range(n)]
        o = mesh(name, v, [(i * n + k, i * n + (k + 1) % n, (i + 1) * n + (k + 1) % n, (i + 1) * n + k) for i in range(len(prof) - 1) for k in range(n)], mat, loc)
        o.data.set_sharp_from_angle(angle=math.radians(35.0))
        return o

    def oka(x, y):
        """地面の高さ: 奥へ向かって、ゆるく上がる築山"""
        return GROUND + 0.75 * math.exp(-((x - 15.0) / 3.2) ** 2 - ((y - 6.8) / 3.6) ** 2) + 0.45 * math.exp(-((x - 15.5) / 3.0) ** 2 - ((y + 2.0) / 2.6) ** 2) + 0.03 * noise.noise(Vector((x * 0.7, y * 0.7, 1)))

    def iwa(name, x, y, rx, ry, rz, sink, k, flat=None):
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=5, radius=1.0)
        o = bpy.context.object
        o.name = name
        for q in o.data.vertices:
            c = q.co.copy()
            f = 1 + 0.30 * noise.noise(c * 1.3 + Vector((k * 7.3, 0, 0))) + 0.08 * noise.noise(c * 3.7 + Vector((0, k * 5.1, 0)))
            z = c.z * rz * f
            q.co = (c.x * rx * f, c.y * ry * f, z if flat is None else min(z, flat + 0.01 * noise.noise(c * 4)))
        o.data.polygons.foreach_set("use_smooth", [True] * len(o.data.polygons))
        o.location = (x, y, oka(x, y) - sink)
        o.data.materials.append(ishi)
        return o

    if iwa_kata:
        spec = importlib.util.spec_from_file_location("ishi", os.path.join(here, "../addon/blendrt/ishi.py"))
        I = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(I)
        iwa_mae = iwa
        mats = {}

        def furu(m, scale, color, lo=0.40, hi=0.62):
            """古びたむら: 大きな Noise で、地の色を暗い色（汚れ・地衣類）へ寄せる"""
            nt = m.node_tree
            b = nt.nodes["Principled BSDF"]
            src = b.inputs["Base Color"].links[0].from_socket if b.inputs["Base Color"].links else None
            tc, nz, r, mx = (nt.nodes.new(t) for t in ("ShaderNodeTexCoord", "ShaderNodeTexNoise", "ShaderNodeValToRGB", "ShaderNodeMix"))
            mx.data_type = "RGBA"
            nz.inputs["Scale"].default_value, nz.inputs["Detail"].default_value = scale, 8.0
            nt.links.new(tc.outputs["Object"], nz.inputs["Vector"])
            nt.links.new(nz.outputs["Fac"], r.inputs["Fac"])
            r.color_ramp.elements[0].position, r.color_ramp.elements[1].position = lo, hi
            nt.links.new(r.outputs["Color"], mx.inputs[0])
            if src:
                nt.links.new(src, mx.inputs[6])
            else:
                mx.inputs[6].default_value = b.inputs["Base Color"].default_value
            mx.inputs[7].default_value = (*color, 1)
            nt.links.new(mx.outputs[2], b.inputs["Base Color"])

        # 段階 60: 石は来歴（岩石・採り方・庭に据えてからの年数）から形と表面を決める（ishi.raireki・ishi.sozai_raireki）
        NEN = 120.0
        RAIREKI = {"chert": ("chert", "yama"), "tanba": ("kurama", "yama"), "yama": ("kurama", "yama"), "ao": ("ao", "yama"), "kawa": ("kakou", "kawa")}

        def raireki_ishi(name, kind, size, seed, loc, yaw):
            gan, tori = RAIREKI[kind]
            key = ("r", gan, tori)
            if key not in mats:
                mats[key] = I.sozai_raireki(f"{gan.capitalize()}{tori.capitalize()}", gan, tori, NEN, kita=(0.0, 1.0, 0.0), seed=len(mats))
                blendrt(mats[key], spec_shape=0)
            v, f, at = I.raireki(gan, tori, size, seed=seed)
            o = I.mesh(name, v, f, mats[key], loc, sharp=0, attrs=at)
            o.rotation_euler = (0, 0, yaw)
            return o

        def sozai(kind):
            if kind not in mats:
                if kind == "chert":         # チャート: 硬く、黒みのある灰色に、鉄さびの茶のすじ
                    m = principled("Chert", (0.085, 0.082, 0.078), 0.6)
                    nuno(m, 9.0, 0.0015, (0.20, 0.15, 0.11), 6.0)
                    furu(m, 2.0, (0.16, 0.16, 0.14), 0.5, 0.7)
                elif kind == "tanba":       # 丹波の山石: 茶色がかった灰色
                    m = principled("Tanba", (0.16, 0.14, 0.12), 0.8)
                    nuno(m, 7.0, 0.002, (0.26, 0.20, 0.14), 5.0)
                    furu(m, 2.0, (0.08, 0.08, 0.065))
                elif kind == "yama":        # 鞍馬石のような山石: 鉄さびの茶のむら
                    m = principled("Yamaishi", (0.15, 0.13, 0.11), 0.85)
                    nuno(m, 5.0, 0.0025, (0.30, 0.19, 0.10), 5.0)
                    furu(m, 1.8, (0.07, 0.07, 0.055))
                elif kind == "ao":          # 伊予や秩父の青石（緑泥片岩）
                    m = principled("Aoishi", (0.10, 0.135, 0.125), 0.65)
                    nuno(m, 12.0, 0.0015, (0.20, 0.25, 0.22), 6.0)
                    furu(m, 2.2, (0.06, 0.075, 0.065))
                else:                       # 川石（丸くなった御影石）
                    m = principled("Kawaishi", (0.18, 0.18, 0.17), 0.8)
                    nuno(m, 400.0, 0.0006, (0.29, 0.28, 0.265), 2.0)
                    furu(m, 2.5, (0.09, 0.09, 0.08))
                blendrt(m, spec_shape=0)
                mats[kind] = m
            return mats[kind]

        def iwa(name, x, y, rx, ry, rz, sink, k, flat=None):
            """景石を型の形にする。飛石（flat あり）は前の形のまま"""
            if flat is not None:
                # 飛石・沓脱石（段階 60）: 飛石は天端の平らな御影石の川石、沓脱石は石切り場で割った鞍馬石。天端は踏まれて
                # 地衣類が付かない。飛石は地面から 6 cm（利休）
                gan, tori = ("kurama", "wari") if name == "Kutsunugi" else ("kakou", "kawa")
                key = ("tobi", gan)
                if key not in mats:
                    mats[key] = I.sozai_raireki(f"Tobi{gan.capitalize()}", gan, tori, NEN, kita=(0.0, 1.0, 0.0), fumu=True, seed=9 + len(mats))
                    blendrt(mats[key], spec_shape=0)
                v, f, at = I.raireki(gan, tori, (rx, ry, 0.06 if name != "Kutsunugi" else flat - 0.01), seed=590 + k, tilt=0.0)
                o = I.mesh(name, v, f, mats[key], (x, y, oka(x, y)), sharp=0, attrs=at)
                o.rotation_euler = (0, 0, k * 2.3)
                return o
            # もみじの幹（10.9, 5.9）に食い込まないよう、主石と脇石を幹から離す
            x, y = {"Iwa0": (10.3, 5.2), "Iwa1": (11.45, 6.5)}.get(name, (x, y))
            lay = (0.25, 1.0, 0.1) if (iwa_kata == "ao" and rz > 0.5) else (0.0, 0.0, 1.0)
            size = (rx * 0.95, ry * 0.95, rz * 0.95) if lay[2] < 0.5 else (rx, ry, rz)
            if lay[2] < 0.5:
                size = (rx * 0.75, ry * 0.5, rz * 1.15)          # 青石の主石は、層を立てた立石
            v, f = I.iwa(iwa_kata, size, seed=k, layer=lay)
            o = I.mesh(name, v, f, sozai(iwa_kata), (x, y, oka(x, y) - 0.02), sharp=40.0 if iwa_kata != "kawa" else 0)
            o.rotation_euler = (0, 0, k * 1.7)
            return o

    jimen = grid("Jimen", XE - 3.2, 24.0, -14.0, 20.0, 110, 140, oka, koke if niwa_ki else tsuchi)
    ishis = [iwa(f"Tobiishi{i}", x, y, r, r * 0.9, 0.22, 0.02, i, 0.09) for i, (x, y, r) in enumerate(((7.75, 2.75, 0.31), (8.38, 2.38, 0.28), (9.02, 2.62, 0.29), (9.66, 2.25, 0.27), (10.30, 2.55, 0.31)))]
    ishis.append(iwa("Kutsunugi", XE + 0.45, 2.85, 0.40, 0.85, 0.40, 0.02, 9, 0.28))
    if iwa_kata == "ryoan":
        # 龍安寺の石庭にならう: 15 の石を、縁から見て左（+y、龍安寺の方丈から見た東）から 5・2・3・2・3 の 5 群に組む。
        # 大きな 4 石はチャート（黒みのある山石）、細長い 2 石は丹波の山石、ほかの 9 石は緑色片岩（青石）。どれも低く、横に寝かせる。
        # 群は奥行きを変えて不等辺の三角に置き、群の中の石も不等辺の三角に組む（龍安寺の石庭は、どこから見ても 1 つの石が隠れる）
        kumi = (((11.0, 4.4), (("chert", 0.0, 0.0, 0.62, 0.45, 0.52, 0.3), ("chert", -0.58, 0.55, 0.36, 0.30, 0.27, 1.9), ("ao", 0.47, 0.66, 0.30, 0.24, 0.14, 0.7),
                                ("ao", -0.36, -0.62, 0.28, 0.22, 0.11, 2.6), ("ao", 0.58, -0.36, 0.20, 0.17, 0.07, 1.2))),
                ((8.9, 5.6), (("chert", 0.0, 0.0, 0.46, 0.36, 0.36, 0.9), ("ao", 0.36, -0.52, 0.25, 0.20, 0.10, 2.2))),
                ((9.9, 3.35), (("tanba", 0.0, 0.0, 0.44, 0.24, 0.28, 1.4), ("ao", -0.46, 0.36, 0.22, 0.19, 0.10, 0.2), ("ao", 0.40, 0.46, 0.18, 0.15, 0.07, 2.9))),
                ((11.7, 0.25), (("tanba", 0.0, 0.0, 0.58, 0.21, 0.24, 1.7), ("ao", -0.42, 0.50, 0.22, 0.18, 0.08, 0.6))),
                ((8.6, 0.3), (("chert", 0.0, 0.0, 0.48, 0.40, 0.40, 2.4), ("ao", 0.50, 0.32, 0.30, 0.22, 0.12, 1.0), ("ao", -0.22, -0.56, 0.22, 0.20, 0.08, 0.4))))
        n = 0
        for (gx, gy), ishi_kumi in kumi:
            for kind, dx, dy, rx, ry, rz, yaw in ishi_kumi:
                # 群の石は寄せて組む（龍安寺の石は、群ごとに寄り添って据えられている）。青石も板にならないよう厚くする
                x, y = gx + 0.72 * dx, gy + 0.72 * dy
                rz *= 1.8 if kind == "ao" else 0.8        # どれも低く据える
                o = raireki_ishi(f"Iwa{n}", kind, (rx, ry, rz), 570 + n, (x, y, oka(x, y) - 0.02), yaw)
                ishis.append(o)
                n += 1
    else:
        ishis += [iwa("Iwa0", 10.6, 5.5, 0.55, 0.42, 0.62, 0.1, 21), iwa("Iwa1", 11.35, 5.95, 0.36, 0.40, 0.30, 0.05, 22), iwa("Iwa2", 10.2, 0.2, 0.42, 0.5, 0.34, 0.06, 23), iwa("Iwa3", 12.8, 1.2, 0.6, 0.8, 0.5, 0.1, 24)]
    # 雪見灯籠: 脚・中台・火袋・笠・宝珠
    tx, ty = 11.1, 4.35
    tz = oka(tx, ty)
    toro = [kuru("ToroChudai", [(0.0, 0.36), (0.16, 0.36), (0.25, 0.41), (0.25, 0.46), (0.17, 0.49), (0.0, 0.49)], 96, ishi, (tx, ty, tz), 6),
            kuru("ToroHibukuroUe", [(0.0, 0.70), (0.155, 0.70), (0.155, 0.74), (0.0, 0.74)], 96, ishi, (tx, ty, tz), 6),
            kuru("ToroKasa", [(0.0, 0.73), (0.40, 0.73), (0.435, 0.75), (0.43, 0.785), (0.30, 0.83), (0.16, 0.885), (0.07, 0.92), (0.0, 0.92)], 192, ishi, (tx, ty, tz), 6),
            kuru("ToroHoju", [(0.0, 0.90), (0.05, 0.91), (0.07, 0.95), (0.055, 0.99), (0.015, 1.03), (0.0, 1.04)], 48, ishi, (tx, ty, tz))]
    for k in range(6):
        a = math.pi * k / 3
        toro.append(kuru(f"ToroHashira{k}", [(0.022, 0.48), (0.022, 0.71)], 24, ishi, (tx + 0.135 * math.cos(a), ty + 0.135 * math.sin(a), tz)))
    for k in range(4):
        a = math.pi * (0.25 + 0.5 * k)
        pr = [(0.16, 0.40), (0.23, 0.30), (0.26, 0.16), (0.285, -0.06)]
        v, f = [], []
        for q, z in pr:
            for dr, dt in ((-0.035, -0.045), (0.035, -0.045), (0.035, 0.045), (-0.035, 0.045)):
                v.append(((q + dr) * math.cos(a) - dt * math.sin(a), (q + dr) * math.sin(a) + dt * math.cos(a), z))
        f = [(i * 4 + j, i * 4 + (j + 1) % 4, i * 4 + 4 + (j + 1) % 4, i * 4 + 4 + j) for i in range(3) for j in range(4)]
        o = mesh(f"ToroAshi{k}", v, f, ishi, (tx, ty, tz))
        o.data.set_sharp_from_angle(angle=math.radians(35.0))
        toro.append(o)
    if toro_kata == "nashi":
        # 石灯籠を置かない（作ってから除くので、ほかの物の乱数の並びは変わらない）
        for o in toro:
            bpy.data.objects.remove(o)
        toro = []
    # 四つ目垣
    kaki = []

    def saki(p, q, r):
        bpy.ops.mesh.primitive_cylinder_add(vertices=24, radius=r, depth=(q - p).length, location=(p + q) / 2, rotation=(q - p).to_track_quat("Z", "Y").to_euler())
        o = bpy.context.object
        o.name = f"Kaki{len(kaki)}"
        o.data.materials.append(take)
        for g in o.data.polygons:
            g.use_smooth = len(g.vertices) == 4
        kaki.append(o)

    ka, kb = Vector((13.0, -5.0, 0)), Vector((13.9, 10.5, 0))
    for k in range(52):
        c = ka.lerp(kb, k / 51)
        g = oka(c.x, c.y)
        saki(Vector((c.x, c.y, g - 0.1)), Vector((c.x, c.y, g + 0.98 + rng.uniform(-0.01, 0.01))), rng.uniform(0.013, 0.016))
    for z in (0.28, 0.56, 0.84):
        for k in range(13):
            a, c = ka.lerp(kb, k / 13), ka.lerp(kb, (k + 1.02) / 13)
            saki(Vector((a.x - 0.028, a.y, oka(a.x, a.y) + z)), Vector((c.x - 0.028, c.y, oka(c.x, c.y) + z)), 0.014)
    # 刈り込み
    # 刈ったあとに伸びた枝の長さの平均（m）と、伸びた枝先の割合。サツキは花の後（6 月）に刈り、秋まで「刈り込みの線条美」が
    # 見られる（大池寺）ので、秋には少しだけ伸びた枝が出ているとする（値は見積もり。伸びる長さの資料は見つからず）
    KARI_NOBI, KARI_NOBI_WARI = 0.025, 0.15
    maru = []
    for k, (x, y, r, h) in enumerate(((9.9, 6.6, 0.75, 0.72), (11.9, 7.2, 1.0, 1.0), (9.1, -1.1, 0.80, 0.75), (10.9, -1.9, 1.05, 1.0), (12.4, 3.1, 0.65, 0.55), (6.75, -2.2, 0.75, 0.85), (6.7, L + 1.3, 0.6, 0.7))):
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=6, radius=1.0, location=(x, y, oka(x, y)))
        o = bpy.context.object
        o.name = f"Karikomi{k}"
        for q in o.data.vertices:
            c = q.co.copy()
            if niwa_ki:
                # 段階 57: 丸く刈った玉物（サツキやツツジ）は、地面から半球が出ているのではなく、上が少し平たい饅頭の形で、
                # 裾は内へ丸く回りこむ（下の枝は日が当たらず葉が少ないので、地面の近くは幹が見えて暗い）。
                # 球の中心を高さの 3 割に上げ、上下の半径を高さの 7 割にする（地面での幅は、いちばん広い所の 9 割ほど）。
                # 表の葉は、あとで karikomi_ha で付ける。中の暗い所として、葉の層の厚さだけ小さくする
                zz = c.z * 0.7 * h * (1.0 - 0.10 * max(c.z, 0.0))
                q.co = Vector((c.x * r, c.y * r, zz + 0.3 * h)) * (1 + 0.05 * noise.noise(c * 1.4 + Vector((k * 9, 0, 0))) + 0.012 * noise.noise(c * 4.0)) - c * 0.03
            else:
                q.co = Vector((c.x * r, c.y * r, c.z * h)) * (1 + 0.10 * noise.noise(c * 2.0 + Vector((k * 9, 0, 0))) + 0.08 * noise.noise(c * 14.0) + 0.05 * noise.noise(c * 33.0))
        o.data.polygons.foreach_set("use_smooth", [True] * len(o.data.polygons))
        o.data.materials.append(ha)
        maru.append(o)
    if niwa_ki:
        # 刈り込みの表の葉（サツキのような、長さ 3 cm ほどの葉）
        sys.modules["yuki"] = Y
        spec = importlib.util.spec_from_file_location("ha", os.path.join(here, "../addon/blendrt/ha.py"))
        A = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(A)
        satsuki = A.ha_material("Satsuki", ha_kind=2, ha_turn=0.12 if momiji else 0.0, ha_ant=1.0, ha_layers=1.6, ha_size=0.03, ha_mura=0.25, ha_mura_size=0.3)
        bpy.context.view_layer.update()
        for k, o in enumerate(maru):
            # 裾の下（地面から 8 cm）には葉を付けず、短い幹を何本か見せる
            # 段階 60: 葉は枝先ごとに輪で付き、刈ったあとに伸びた枝が面から出る。刈った面はうねる
            q = A.karikomi_ha(f"KarikomiHa{k}", o, satsuki, size=0.03, density=10000.0, depth=0.035, seed=57 + k, ground=o.location.z + 0.08,
                              fusa=6, nobi=KARI_NOBI, nobi_wari=KARI_NOBI_WARI, kobu=0.012, kobu_size=0.12)
            print("刈り込み", k, "葉", q["blendrt_leaves"] if q else 0)
            rk = random.Random(970 + k)
            r0 = o.dimensions.x * 0.5
            for j in range(7):
                a, d = rk.uniform(0, 6.283), r0 * math.sqrt(rk.uniform(0.04, 0.45))
                p0 = Vector((o.location.x + d * math.cos(a), o.location.y + d * math.sin(a), o.location.z - 0.05))
                p1 = p0 + Vector((0.12 * d * math.cos(a) + rk.gauss(0, 0.03), 0.12 * d * math.sin(a) + rk.gauss(0, 0.03), 0.30))
                bpy.ops.mesh.primitive_cylinder_add(vertices=8, radius=rk.uniform(0.010, 0.018), depth=(p1 - p0).length, location=(p0 + p1) / 2,
                                                    rotation=(p1 - p0).to_track_quat("Z", "Y").to_euler())
                m = bpy.context.object
                m.name = f"KarikomiMiki{k}_{j}"
                m.data.materials.append(ki)

    # 裸の木: 枝を 5 回分ける
    def eda(p, q, r0, r1, n, m, v, f):
        d = (q - p).normalized()
        t = d.cross(Vector((0, 0, 1)) if abs(d.z) < 0.9 else Vector((1, 0, 0))).normalized()
        b, s, w, o = d.cross(t), rng.uniform(0, 50), (q - p).length * 0.22, len(v)
        for i in range(n + 1):
            u = i / n
            c = p.lerp(q, u) + (t * noise.noise((s, u * 2.5, 0)) + b * noise.noise((0, s, u * 2.5))) * w * math.sin(math.pi * u)
            r = r0 + (r1 - r0) * u
            v += [c + (t * math.cos(2 * math.pi * k / m) + b * math.sin(2 * math.pi * k / m)) * r for k in range(m)]
        f += [(o + i * m + k, o + i * m + (k + 1) % m, o + (i + 1) * m + (k + 1) % m, o + (i + 1) * m + k) for i in range(n) for k in range(m)]

    def edawake(p, d, l, r, g, v, f):
        q = p + d * l
        eda(p, q, r, r * 0.66, 8, 10 if g > 2 else 6, v, f)
        if g == 0:
            return
        for k in range(3):
            a = Vector((rng.gauss(0, 0.55), rng.gauss(0, 0.55), rng.gauss(0.05, 0.28)))
            e = (d + a).normalized()
            e.z = max(e.z, -0.05)
            edawake(p.lerp(q, 1.0 if k == 0 else rng.uniform(0.5, 0.95)), e.normalized(), l * rng.uniform(0.60, 0.82), r * (0.60 if k == 0 else 0.46), g - 1, v, f)

    kis = []
    for k, (x, y, l, r, lean) in enumerate(() if niwa_ki else ((*((9.2, 5.55) if yukiyo else (11.9, 5.25)), 1.15, 0.085, (-0.22, -0.30)), (12.3, -0.4, 1.05, 0.075, (-0.15, 0.22)))):
        v, f = [], []
        edawake(Vector((0, 0, -0.1)), Vector((*lean, 1.0)).normalized(), l, r, 5, v, f)
        kis.append(mesh(f"HadakaGi{k}", v, f, ki, (x, y, oka(x, y))))

    # 壁の続きと屋根（夜の絵で、建物の両脇に見える所）
    for j, (a, c) in enumerate(((-0.26, 0.0), (L, L + 0.26))):
        box(f"WakiKabe{j}", W - 0.05, W, a, c, -0.1, 2.6, M_TSUCHI)
    box("Yukashita", W + 0.6, W + 0.65, -3.0, L + 3.0, GROUND - 0.1, -0.3, M_TSUCHI)
    XN = W + EN + NOKI
    for s0, s1, nm in ((-6.0, -0.26, "S"), (L + 0.26, L + 6.0, "N")):
        box(f"Sode{nm}", W + EN - 0.05, W + EN + 0.05, s0, s1, GROUND - 0.1, 2.6, M_TSUCHI)
        box(f"Ura{nm}", W + 0.6, W + 0.65, s0, s1, GROUND - 0.1, 2.6, M_TSUCHI)
        a, c = (-7.0, -1.0) if nm == "S" else (L + 1.0, L + 7.0)
        box(f"Yane{nm}", W, XN, a, c, 2.6, 2.7, M_NOKI)
        quad(f"Noki{nm}", [(W + EN, a, 2.56), (W + EN, c, 2.56), (XN, c, 2.25), (XN, a, 2.25)], M_NOKI)
    yane = [bpy.data.objects[n] for n in ("Yane", "YaneS", "YaneN")]

    # 遠くの木立: 雪をかぶった葉のかたまり。形は変えずに、上を向いた所を雪で覆う
    tooku = principled("Kodachi", (0.030, 0.045, 0.020), 0.8)
    if momiji:
        tooku.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.050, 0.062, 0.016, 1)
    if haru:        # 芽吹いたばかりの明るい緑
        tooku.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.060, 0.085, 0.022, 1)
    if natsu:       # 夏の濃い緑
        tooku.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.030, 0.052, 0.016, 1)
    blendrt(tooku, spec_shape=LEAF)
    fuyu = dict(yuki_density=120.0, yuki_grain=0.2)
    if use_yuki:
        blendrt(tooku, use_yuki=True, yuki_mode=1, yuki_depth=0.06, yuki_slope=math.radians(62.0), yuki_mura=0.8, yuki_mura_size=0.35, **fuyu)
    def kanmuri(i, ha_size, ha_density, ha_fusa, name):
        """樹冠のメッシュ（大きさ 1 ほど）。ha_fusa を 1 以上にすると、葉を枝先ごとの輪で付ける（karikomi_ha）"""
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=6, radius=1.0, location=(0, 0, -50))
        o = bpy.context.object
        o.data.materials.append(tooku)
        for q in o.data.vertices:
            p = q.co.copy()
            if niwa_ki:
                # 段階 57: 樹冠を、葉のかたまり（大きなうねり）の上に葉を重ねた形にする。細かいでこぼこは、葉が作る
                q.co = p * (0.92 + 0.30 * noise.noise(p * 2.1 + Vector((i * 9, 0, 0))) + 0.16 * noise.noise(p * 4.2 + Vector((0, i * 7, 0))))
            else:
                q.co = p * (1 + 0.30 * noise.noise(p * 2.1 + Vector((i * 9, 0, 0))) + 0.22 * noise.noise(p * 5.0 + Vector((0, i * 7, 0))) + 0.17 * noise.noise(p * 12.0) + 0.10 * noise.noise(p * 26.0))
        o.data.polygons.foreach_set("use_smooth", [True] * len(o.data.polygons))
        if niwa_ki:
            # 遠くから見た樹冠は、葉の付いた小枝のかたまり（房）の集まり。房の上は明るく、房のあいだは暗くすき間がある。
            # 房（少し平たい小さな球）を樹冠の表に 60 個並べ、その表に大きめの葉（小枝の先の葉の束の代わり。木の高さ 3 m で 30 cm ほど）を
            # 散らしてから、房を小さくして葉の下の暗い芯にする。CLI はインスタンスを展開するので、1 本 2 万三角形ほど（前と同じ）に抑える
            import bmesh
            rk = random.Random(5700 + i)
            bm = bmesh.new()
            bmesh.ops.create_icosphere(bm, subdivisions=3, radius=0.8)
            bm.verts.index_update()
            fusa = []
            for _ in range(60):
                d = Vector((rk.gauss(0, 1), rk.gauss(0, 1), rk.gauss(0, 1) * 0.8 + 0.25)).normalized()
                rr = 0.92 + 0.30 * noise.noise(d * 2.1 + Vector((i * 9, 0, 0))) + 0.16 * noise.noise(d * 4.2 + Vector((0, i * 7, 0)))
                g = rk.uniform(0.16, 0.32)
                ret = bmesh.ops.create_icosphere(bm, subdivisions=2, radius=1.0)
                m = Matrix.Translation(d * rr) @ Matrix.Rotation(rk.uniform(0, 6.3), 4, "Z") @ Matrix.Rotation(rk.gauss(0, 0.3), 4, "X") @ Matrix.Diagonal((g * rk.uniform(1.0, 1.4), g, g * 0.62, 1.0))
                for vv in ret["verts"]:
                    vv.co = m @ (vv.co * (1 + 0.12 * noise.noise(vv.co * 3.0 + d * 11)))
                bm.verts.index_update()
                fusa.append((d * rr, [vv.index for vv in ret["verts"]]))
            for fa in bm.faces:
                fa.smooth = True
            bm.to_mesh(o.data)
            bm.free()
            o.location = (0, 0, 0)
            bpy.context.view_layer.update()
            sys.modules["yuki"] = Y
            spec = importlib.util.spec_from_file_location("ha", os.path.join(here, "../addon/blendrt/ha.py"))
            A = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(A)
            lf = A.karikomi_ha(f"{name}Ha{i}", o, tooku, size=ha_size, density=ha_density, depth=0.08, seed=530 + i, tilt=0.9, fusa=ha_fusa)
            bm = bmesh.new()
            bm.from_mesh(o.data)
            bm.verts.ensure_lookup_table()
            for c0, vs in fusa:
                for k in vs:
                    bm.verts[k].co = c0 + (bm.verts[k].co - c0) * 0.72
            bm.from_mesh(lf.data)
            bm.to_mesh(o.data)
            bm.free()
            print(name, i, "葉", lf["blendrt_leaves"], "三角形", len(o.data.polygons))
            bpy.data.objects.remove(lf)
        me = o.data
        bpy.data.objects.remove(o)
        return me

    # 段階 60: 葉を 1 割減らす（60 → 54 枚/m²）。庭石と刈り込みの三角形が増え、桜の書院が GPU のメモリに収まらなくなったため
    crowns = [kanmuri(i, 0.26, 54.0, 0, "Kodachi") for i in range(3)]
    aki = []
    if haru:        # 遠くの木立に、山桜と、色の淡い新芽の木を混ぜる
        for i, c in enumerate(((0.36, 0.28, 0.28), (0.30, 0.25, 0.22), (0.10, 0.12, 0.035))):
            me = crowns[i].copy()
            me.materials.clear()
            me.materials.append(principled(f"KodachiHaru{i}", c, 0.8))
            aki.append(me)
    if natsu:       # 遠くの木立に、明るい緑と黒みのある緑を混ぜる
        for i, c in enumerate(((0.050, 0.075, 0.022), (0.022, 0.036, 0.014), (0.040, 0.062, 0.024))):
            me = crowns[i].copy()
            me.materials.clear()
            me.materials.append(principled(f"KodachiNatsu{i}", c, 0.8))
            aki.append(me)
    if momiji:      # 遠くの木立に、色づいた木を混ぜる
        for i, c in enumerate(((0.20, 0.060, 0.010), (0.24, 0.135, 0.015), (0.13, 0.060, 0.016))):
            me = crowns[i].copy()
            me.materials.clear()
            me.materials.append(principled(f"KodachiAki{i}", c, 0.8))
            aki.append(me)

    def yama(x, y):
        return GROUND + 0.10 + max(x - 23.0, 0.0) * 0.10 + 0.4 * noise.noise(Vector((x * 0.05, y * 0.05, 3)))

    ochi = [(rng.uniform(27, 52), -55 + 115 * (i + rng.random()) / 230) for i in range(230)]
    if yukiyo:      # 建物の南の、庭の向こう
        ochi += [(-30 + 55 * (i + rng.random()) / 90, rng.uniform(-34, -18)) for i in range(90)]
    for i, (x, y) in enumerate(ochi):
        h = rng.uniform(2.0, 4.4) + 1.2 * max(0.0, math.sin(y * 0.13 + 1.0))
        iro = aki[i % 3] if aki and noise.noise(Vector((x * 0.15, y * 0.15, 9))) > 0.05 else None
        for k in range(3):
            o = bpy.data.objects.new(f"Ki{i}_{k}", iro or crowns[(i + k) % 3])
            s = h * (0.40, 0.32, 0.21)[k]
            o.scale = (s * rng.uniform(0.85, 1.15), s * rng.uniform(0.85, 1.15), s)
            o.rotation_euler = (0, 0, rng.uniform(0, 6.28))
            o.location = (x + rng.uniform(-0.3, 0.3), y + rng.uniform(-0.3, 0.3), yama(x, y) + h * (0.32, 0.68, 0.98)[k])
            sc.collection.objects.link(o)
    if niwa_ki:      # 庭の奥の植え込み（遠くの地面との境を隠す）
        for i in range(64):
            me = (crowns + crowns + aki)[rng.randrange(9)]
            o = bpy.data.objects.new(f"Ueki{i}", me)
            y = -22 + 52 * (i + rng.random()) / 64
            x, t = rng.uniform(18.5, 21.5), rng.uniform(0.8, 1.5)
            o.scale, o.rotation_euler, o.location = (t * 1.2, t * 1.2, t), (0, 0, rng.uniform(0, 6.28)), (x, y, oka(x, y) + 0.35 * t)
            sc.collection.objects.link(o)
    bpy.context.view_layer.update()
    if niwa_ki:
        grid("Tooku", 22.0, 160.0, -120.0, 140.0, 140, 130, yama, koke)
        if natsu:
            natsu_wo_ueru(Y, oka, ki, jimen, ishis, toro, kaki, maru, XE)
        elif haru:
            sakura_wo_ueru(Y, oka, jimen, ishis, toro, kaki, maru, XE)
        else:
            momiji_wo_ueru(Y, oka, ki, jimen, ishis, toro, kaki, maru, XE)
        return
    if not use_yuki:
        grid("Tooku", 22.0, 160.0, -120.0, 140.0, 140, 130, yama, tsuchi)
        return
    m = Y.yuki_material("Yuki", yuki_depth=0.2, yuki_rough=math.radians(5.0), **fuyu)
    grid("Tooku", 22.0, 160.0, -120.0, 140.0, 140, 130, yama, m)
    if yukiyo:
        grid("MinamiNoWaki", -60.0, XE - 0.95, -13.6, -6.1, 60, 8, lambda x, y: GROUND + 0.14 + 0.02 * noise.noise(Vector((x * 0.5, y * 0.5, 7))), m)
        grid("TookuMinami", -60.0, 24.0, -90.0, -13.5, 60, 60, lambda x, y: GROUND + 0.12 + 0.3 * noise.noise(Vector((x * 0.05, y * 0.05, 5))), m)
    tate = [o for o in sc.collection.objects if o.type == "MESH" and o.name.startswith(("Yane", "Noki", "Yuka", "EnTenjo", "Sode", "Kabe", "EnKabe", "Hashira"))]
    every = [jimen, *ishis, *toro, *kaki, *maru, *kis, *tate]
    for nm, obs, kw in (("Niwa", [jimen, *ishis], dict(depth=0.17, res=0.025, bounds=(XE - 1.0, 16.5, -8.0, 13.0), mura=0.2, mura_size=1.1)),
                        ("Oku", [jimen], dict(depth=0.20, res=0.10, bounds=(16.4, 24.0, -14.0, 20.0), mura_size=1.1)),
                        ("WakiS", [jimen], dict(depth=0.17, res=0.06, bounds=(XE - 1.0, 16.5, -14.0, -7.95), mura_size=1.1)), ("WakiN", [jimen], dict(depth=0.17, res=0.06, bounds=(XE - 1.0, 16.5, 12.95, 20.0), mura_size=1.1)),
                        ("Toro", toro, dict(depth=0.13, res=0.008)), ("Kaki", kaki, dict(depth=0.035, res=0.005)),
                        ("Karikomi", maru, dict(depth=0.12, res=0.015, slope=66.0)), ("Eda", kis, dict(depth=0.06, res=0.004, slope=52.0)), ("Yane", yane, dict(depth=0.22, res=0.03, mura_size=1.5))):
        o = Y.tsumoru(obs, [q for q in every if q not in obs], name="Yuki" + nm, material=m, **kw)
        print("雪", nm, o and len(o.data.polygons), "面")


if amaagari:
    amaagari_niwa()


if yuki or niwa_ki:
    yuki_niwa()


if tsukimi:
    tsukimi_niwa()

# ---------------------------------------------------------------------------
# 空と太陽: 東南東から仰角 22° の朝の太陽（Sky Texture の Multiple Scattering）
# ---------------------------------------------------------------------------
w = bpy.data.worlds.new("Sora")
sc.world = w
w.use_nodes = True
nt = w.node_tree
YUKI_AZ = 143.0      # 雪の朝の日の方位（北から東回りの°）
SUN_EL, SUN_ROT = math.radians(22.0), math.radians(70.0)     # 東（+x）から少し南（Cycles で影の向きを確かめた）
if not yoru:
    sky = nt.nodes.new("ShaderNodeTexSky")
    sky.sky_type = "MULTIPLE_SCATTERING"
    sky.sun_elevation = SUN_EL
    sky.sun_rotation = SUN_ROT
    nt.links.new(sky.outputs["Color"], nt.nodes["Background"].inputs["Color"])
    nt.nodes["Background"].inputs["Strength"].default_value = 1.0
    if tsukimi:
        # 月夜（段階 37）: Sky Texture の太陽を、日時と場所から求めた月に替える
        blendrt(w, use_moon=True, moon_auto=True, year=2026, month=9, day=27, hour=19.25, utc_offset=9.0, latitude=34.98, longitude=135.71)
        if yugure:
            # 薄明（段階 39）: 太陽は 5.6° 沈み、ほぼ満ちた月が向かいの木立の上に出たところ
            blendrt(w, use_twilight=True, day=26, hour=18.2)
        blendrt(sc, use_night_eye=True, night_eye=0.5)      # 行灯の明かりの色も残るように半分
    if yukiasa:
        # 冬の朝: 南東の低い日。軒が浅い角度の日をさえぎり、日は広縁までしか入らない
        sky.sun_elevation, sky.sun_rotation = math.radians(21.0), math.radians(YUKI_AZ)
    if momiji:
        # 2026 年 11 月 20 日 8 時 45 分ごろの京都の日（高さ 20.6°、方位 135°）
        sky.sun_elevation, sky.sun_rotation = math.radians(20.6), math.radians(135.0)
    if sakura:
        # 2026 年 4 月 1 日 9 時半の京都の日（高さ 43.6°、方位 122°）
        sky.sun_elevation, sky.sun_rotation = math.radians(43.6), math.radians(122.4)
    if ajisai:
        # 2026 年 6 月 15 日 8 時半の京都の日（高さ 43.7°、方位 90°）
        sky.sun_elevation, sky.sun_rotation = math.radians(43.7), math.radians(90.1)
    if hanabi:
        # 2026 年 7 月 18 日 20 時半の京都（日は 17° 沈み、細い月は沈んでいる）
        blendrt(w, use_moon=True, moon_auto=True, use_twilight=True, year=2026, month=7, day=18, hour=20.5, utc_offset=9.0, latitude=34.98, longitude=135.71)
    if hotaru:
        # 同じ日の 21 時（蛍がいちばんよく飛ぶ 20 時 15 分〜21 時半のうち）: 新月で月はなく、日は 18° 沈んで薄明が終わるところ
        blendrt(w, use_moon=True, moon_auto=True, use_twilight=True, year=2026, month=6, day=15, hour=21.0, utc_offset=9.0, latitude=34.98, longitude=135.71)
        # 夜の目は使わない: 色の抜け方を画素の明るさで決めるので、画素より小さい蛍の光（光る所の輝度は 0.17 cd/m²）が、
        # 画素に薄まった明るさ（その 1/20 ほど）で桿体だけの灰色にされてしまう
    if yozakura:
        # 同じ日の 19 時: 日は 9° 沈み（航海薄明）、満月の前の晩の月が東の空に出たところ
        blendrt(w, use_moon=True, moon_auto=True, use_twilight=True, year=2026, month=4, day=1, hour=19.0, utc_offset=9.0, latitude=34.98, longitude=135.71)
        blendrt(sc, use_night_eye=True, night_eye=0.5)
    if yukiyo:
        # 満月の夜: 2027 年 1 月 22 日 22 時の京都
        blendrt(w, use_moon=True, moon_auto=True, year=2027, month=1, day=22, hour=22.0, utc_offset=9.0, latitude=34.98, longitude=135.71)
        blendrt(sc, use_night_eye=True, night_eye=0.5)
    if amaagari:
        # 薄明: 日没の 40 分ほど後。月は使わない。庭には、軒や木からしずくが落ち続けている（1 m² に毎秒 2 粒ほど）
        blendrt(w, use_moon=True, moon_auto=True, use_twilight=True, year=2026, month=9, day=26, hour=18.37, utc_offset=9.0, latitude=34.98, longitude=135.71)
        blendrt(w, use_rain=True, rain_rate=0.4, rain_drop=4.5, rain_height=3.0)

# ---------------------------------------------------------------------------
# 夜（段階 36）: 月と行灯。シーンの値の 1 は輝度 683 cd/m²（照度なら 683 lx）なので、実際の灯火と月の明るさで置く
# ---------------------------------------------------------------------------
LM = 683.0


def andon(x, y, z0):
    """角行灯: 黒漆の枠の四方に和紙を貼り、上は開いている。中の油皿の灯心に炎（blendrt の炎の光源）を灯す"""
    S, T, HT, ZP = 0.13, 0.012, 0.80, 0.24     # 幅の半分, 枠の太さ, 高さ, 紙の下の端
    m = principled("Urushi", (0.018, 0.012, 0.010), 0.25)
    # 行灯の紙: 障子紙より厚く、少し吸う（反射 0.52・透過 0.30 ほど）。行灯にすると照度が約 50% に下がるという測定
    # （Yamasaki & Nagai 1997）に、枠と紙を合わせた減り方が揃うように決めた
    paper = washi("WashiAndon", (0.82, 0.80, 0.74), (0.82, 0.79, 0.71), 0.37)
    blendrt(paper, spec_shape=WASHI)
    dish = principled("Hizara", (0.30, 0.22, 0.15), 0.4)
    blendrt(dish, spec_shape=EARTH)
    wick = principled("Toshin", (0.05, 0.04, 0.03), 0.9)

    def b(name, x0, x1, y0, y1, z_0, z_1, mat=m):
        box(f"Andon{name}", x + x0, x + x1, y + y0, y + y1, z0 + z_0, z0 + z_1, mat)

    for i, (sx, sy) in enumerate(((-1, -1), (1, -1), (1, 1), (-1, 1))):
        cx, cy = sx * (S - T / 2), sy * (S - T / 2)
        b(f"Post{i}", cx - T / 2, cx + T / 2, cy - T / 2, cy + T / 2, 0.0, HT)
    b("Dai", -S - 0.01, S + 0.01, -S - 0.01, S + 0.01, 0.03, 0.13)     # 台（引き出しの箱）
    R = 0.004
    for j, z in enumerate((ZP, (ZP + HT) / 2, HT - 0.006)):
        for k, sgn in enumerate((-1, 1)):
            c = sgn * (S - T / 2)
            b(f"RailX{j}{k}", -S + T, S - T, c - R, c + R, z - R, z + R)
            b(f"RailY{j}{k}", c - R, c + R, -S + T, S - T, z - R, z + R)
    # 和紙: 枠の内側。下の端から上の端まで
    a, lo, hi = S - T - 0.0005, z0 + ZP, z0 + HT - 0.006
    for i, (p, q) in enumerate((((-a, -a), (a, -a)), ((a, -a), (a, a)), ((a, a), (-a, a)), ((-a, a), (-a, -a)))):
        quad(f"AndonWashi{i}", [(x + p[0], y + p[1], lo), (x + q[0], y + q[1], lo), (x + q[0], y + q[1], hi), (x + p[0], y + p[1], hi)], paper)
    # 蜘蛛手（油皿を載せる横木）と油皿、皿の縁から出る灯心
    ZD = 0.40
    b("KumodeX", -S + T, S - T, -0.005, 0.005, ZD - 0.01, ZD)
    b("KumodeY", -0.005, 0.005, -S + T, S - T, ZD - 0.01, ZD)
    for name, mat, r1, r2, d, z in (("Hizara", dish, 0.030, 0.045, 0.012, ZD + 0.006), ("Toshin", wick, 0.0015, 0.001, 0.016, ZD + 0.018)):
        bpy.ops.mesh.primitive_cone_add(vertices=48, radius1=r1, radius2=r2, depth=d, location=(x, y, z0 + z))
        o = bpy.context.object
        o.name = f"Andon{name}"
        o.data.materials.append(mat)
        for poly in o.data.polygons:
            poly.use_smooth = len(poly.vertices) == 4
    # 炎: 植物油の灯の照度は 1 m で 0.30〜0.62 lx（同じ論文）なので、光度は 0.5 cd にする。根元はライトの原点
    l = bpy.data.lights.new("Honoo", "POINT")
    l.energy, l.color, l.shadow_soft_size = 4 * math.pi * 0.5 / LM, (1.0, 0.68, 0.35), 0.01     # blendrt 以外で描くときの値
    blendrt(l, use_flame=True, flame_height=0.032, flame_width=0.010, flame_candela=0.5, flame_temperature=1850.0)
    o = bpy.data.objects.new("Honoo", l)
    o.location = (x, y, z0 + ZD + 0.022)
    sc.collection.objects.link(o)




def shokudai_at(x, y, z0):
    """燭台: 鉄の台と柄と受け皿に、上の方が太い碇型の和ろうそく（長さ 15 cm）を立てる"""
    tetsu = principled("Tetsu", (0.030, 0.026, 0.024), 0.45, Metallic=0.6)
    rou = principled("Rou", (0.86, 0.80, 0.66), 0.45)
    b = rou.node_tree.nodes["Principled BSDF"]      # 櫨の蝋: 炎のすぐ下が少し透ける
    b.inputs["Subsurface Weight"].default_value = 1.0
    b.inputs["Subsurface Radius"].default_value = (1.0, 0.6, 0.35)
    b.inputs["Subsurface Scale"].default_value = 0.006
    wick = principled("Toshin", (0.02, 0.016, 0.014), 0.9)

    def spin(name, mat, prof, n=64):
        """断面 (半径, 高さ) の並びを軸のまわりに回す"""
        v = [(x + r * math.cos(2 * math.pi * k / n), y + r * math.sin(2 * math.pi * k / n), z0 + z) for r, z in prof for k in range(n)]
        f = [(i * n + k, i * n + (k + 1) % n, (i + 1) * n + (k + 1) % n, (i + 1) * n + k) for i in range(len(prof) - 1) for k in range(n)]
        f += [tuple(range(n))[::-1], tuple((len(prof) - 1) * n + k for k in range(n))]
        me = bpy.data.meshes.new(name)
        me.from_pydata(v, [], f)
        me.materials.append(mat)
        for q in me.polygons:
            q.use_smooth = len(q.vertices) == 4
        me.set_sharp_from_angle(angle=math.radians(40.0))
        sc.collection.objects.link(bpy.data.objects.new(name, me))

    spin("ShokudaiDai", tetsu, [(0.095, 0.0), (0.095, 0.008), (0.085, 0.014), (0.030, 0.026), (0.012, 0.045), (0.007, 0.07), (0.006, 0.28), (0.010, 0.29),
                                (0.010, 0.30), (0.006, 0.31), (0.006, 0.500), (0.012, 0.512)])
    spin("ShokudaiSara", tetsu, [(0.012, 0.512), (0.045, 0.516), (0.056, 0.524), (0.054, 0.525), (0.043, 0.519), (0.004, 0.518)])
    spin("Rosoku", rou, [(0.0095, 0.520), (0.0100, 0.56), (0.0115, 0.61), (0.0135, 0.655), (0.0138, 0.664), (0.0128, 0.669), (0.0060, 0.6665)])
    spin("RosokuShin", wick, [(0.0030, 0.664), (0.0030, 0.676), (0.0018, 0.681)], 24)
    l = bpy.data.lights.new("Honoo", "POINT")
    l.energy, l.color, l.shadow_soft_size = 4 * math.pi * 1.1 / LM, (1.0, 0.68, 0.35), 0.01     # blendrt 以外で描くときの値
    blendrt(l, use_flame=True, flame_height=0.045, flame_width=0.012, flame_candela=1.1, flame_temperature=1900.0,
            use_flicker=True, flame_flicker=0.15, flame_draught=0.15)
    o = bpy.data.objects.new("Honoo", l)
    o.location = (x, y, z0 + 0.674)
    sc.collection.objects.link(o)


def tebako(x, y, z0, rot):
    """手箱: 黒漆の箱（26 × 20 × 12 cm、蓋は 8 mm の甲盛り）に、桜と流水の螺鈿。花びら 1 枚・流水の切貝 1 片ごとに別のオブジェクトに
    するので、貝の向きと色が片ごとに変わる。側面には微塵貝を撒く"""
    from mathutils.geometry import delaunay_2d_cdt
    A, B, HB, DOME, RC = 0.13, 0.10, 0.12, 0.008, 0.018       # 半分の幅, 半分の奥行き, 高さ, 甲盛り, 角の丸み
    rnd = random.Random(45)
    urushi = principled("Roiro", (0.0045, 0.0035, 0.003), 0.10)
    mijin = principled("RoiroMijin", (0.0045, 0.0035, 0.003), 0.10)
    blendrt(mijin, use_raden=True, raden_pattern=2, raden_period=350.0, raden_var=0.07, raden_piece=0.0016, raden_amount=0.10, raden_wave=math.radians(7.0))
    def kai(name, period, wave=5.0, body=0.12):
        m = principled(name, (0.0045, 0.0035, 0.003), 0.10)
        blendrt(m, use_raden=True, raden_pattern=0, raden_period=period, raden_var=0.05, raden_sigma=0.05, raden_wave=math.radians(wave),
                raden_wave_size=0.006, raden_spread=math.radians(3.5), raden_body=body)
        return m
    hana = [kai("YakogaiMomo", 402.0), kai("YakogaiMidori", 380.0), kai("AwabiMurasaki", 428.0)]
    mizu = [kai("AwabiAo", 340.0), kai("AwabiMidori", 362.0)]
    M = Matrix.Translation((x, y, z0)) @ Matrix.Rotation(rot, 4, "Z")

    def top(u, v):      # 蓋の上の面の高さと法線（縁で 0、中央で DOME）
        s, t2 = u / A, v / B
        z = HB + DOME * (1 - s ** 4) * (1 - t2 ** 4)
        return z, Vector((DOME * 4 * s ** 3 / A * (1 - t2 ** 4), DOME * 4 * t2 ** 3 / B * (1 - s ** 4), 1.0)).normalized()

    def patch(name, poly, mat, lift, step):
        """2 次元の輪郭（反時計回り）の中を細かい三角形に分け、蓋の曲面に貼る"""
        pts = [Vector(p) for p in poly]
        x0, x1, y0, y1 = (f(p[k] for p in pts) for k in (0, 1) for f in (min, max))
        n = len(pts)
        for i in range(int((x1 - x0) / step) + 1):
            for j in range(int((y1 - y0) / step) + 1):
                pts.append(Vector((x0 + (i + 0.5 * (j % 2)) * step, y0 + j * step)))
        v, _, f, *_ = delaunay_2d_cdt(pts, [], [list(range(n))], 1, 1e-7)
        zs = [top(p[0], p[1]) for p in v]
        me = bpy.data.meshes.new(name)
        me.from_pydata([(p[0], p[1], z[0] + lift) for p, z in zip(v, zs)], [], f)
        me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
        me.normals_split_custom_set_from_vertices([z[1] for z in zs])
        me.materials.append(mat)
        o = bpy.data.objects.new(name, me)
        o.matrix_world = M
        sc.collection.objects.link(o)

    def rounded(a, b2, r, n=12):
        return [(sx * (a - r) + r * math.cos(t), sy * (b2 - r) + r * math.sin(t))
                for q, (sx, sy) in enumerate(((1, 1), (-1, 1), (-1, -1), (1, -1))) for t in [math.pi / 2 * (q + k / n) for k in range(n + 1)]]

    # 蓋の上の面と、側面（蓋と身の合わせ目は細い溝）
    ring = rounded(A - 0.002, B - 0.002, RC - 0.002)
    patch("TebakoKou", ring, urushi, 0.0, 0.004)
    side = [(0.0, 0.0), (0.0, 0.082), (-0.0012, 0.0825), (-0.0012, 0.0835), (0.0, 0.084), (0.0, HB - 0.002), (-0.0006, HB - 0.0006), (-0.002, None)]
    v, f, N = [], [], len(ring)
    for d, z in side:
        for p in rounded(A + d, B + d, RC + d):
            v.append((p[0], p[1], top(*p)[0] if z is None else z))
    for i in range(len(side) - 1):
        f += [(i * N + k, i * N + (k + 1) % N, (i + 1) * N + (k + 1) % N, (i + 1) * N + k) for k in range(N)]
    me = bpy.data.meshes.new("TebakoMi")
    me.from_pydata(v, [], f)
    me.materials.append(mijin)
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    me.set_sharp_from_angle(angle=math.radians(35.0))
    o = bpy.data.objects.new("TebakoMi", me)
    o.matrix_world = M
    sc.collection.objects.link(o)

    inside = lambda p, m=0.006: abs(p[0]) < A - m and abs(p[1]) < B - m

    def petal(name, cx, cy, r, ang, mat):
        """桜の花びら 1 枚: 先に切れ込み。根元は (cx, cy) から少し離す"""
        out = []
        for k in range(49):
            q = math.pi * k / 48
            u = 0.56 - 0.44 * math.cos(q)                              # 根元 0.12 から先 1.0 まで
            out.append((u * r, 0.345 * r * math.sin(q) ** 0.85 * (0.62 + 0.55 * u)))
        pts = [(u, -w) for u, w in out] + [(u, w) for u, w in reversed(out[1:-1])]
        pts = [(u - 0.11 * r * max(0.0, 1 - abs(v2) / (0.10 * r)) if u > 0.85 * r else u, v2) for u, v2 in pts]
        c, s = math.cos(ang), math.sin(ang)
        pts = [(cx + c * u - s * v2, cy + s * u + c * v2) for u, v2 in pts]
        if all(inside(p, 0.003) for p in pts):
            patch(name, pts, mat, 0.00004, 0.0016)

    flowers = [(-0.062, 0.030, 0.030, 0.3, 0), (-0.012, 0.056, 0.022, 1.0, 1), (-0.093, -0.018, 0.019, 0.7, 2), (-0.026, 0.006, 0.017, 0.1, 0),
               (0.078, -0.052, 0.024, 0.5, 2), (0.036, -0.066, 0.016, 0.9, 1)]
    for i, (cx, cy, r, a, m) in enumerate(flowers):
        for k in range(5):
            petal(f"Sakura{i}_{k}", cx, cy, r, a + 2 * math.pi * k / 5, hana[m])
    for i in range(11):     # 散る花びら
        petal(f"Chiru{i}", rnd.uniform(-0.04, 0.11), rnd.uniform(-0.05, 0.08), rnd.uniform(0.009, 0.013), rnd.uniform(0, 6.28), hana[i % 3])
    # 流水: 並んだ波の線を、長さ 6〜11 mm の細い切貝でつなぐ
    near = lambda p: any(math.hypot(p[0] - cx, p[1] - cy) < r * 1.06 for cx, cy, r, _, _ in flowers)
    for i in range(7):
        line = lambda s: (s, -0.030 + 0.0052 * i + 0.016 * math.sin(s * 34.0 + 0.10 * i) + 0.35 * s + 0.006 * math.sin(s * 71.0 + 1.0 + 0.2 * i))
        s = -A
        j = 0
        while s < A:
            e = s + rnd.uniform(0.006, 0.011)
            ps = [line(s + (e - s - 0.0004) * k / 8) for k in range(9)]
            if all(inside(p) and not near(p) for p in ps):
                w = 0.0011 if i % 3 else 0.0018
                nrm = []
                for k in range(9):
                    d = Vector(ps[min(k + 1, 8)]) - Vector(ps[max(k - 1, 0)])
                    nrm.append(Vector((-d.y, d.x)).normalized() * w * 0.5)
                patch(f"Ryusui{i}_{j}", [(p[0] - q.x, p[1] - q.y) for p, q in zip(ps, nrm)] + [(p[0] + q.x, p[1] + q.y) for p, q in reversed(list(zip(ps, nrm)))],
                      mizu[(i + j) % 2], 0.00004, 0.0012)
            s, j = e, j + 1


def makie_natsume(x, y, z0, rot, at_xy=(0.004, -0.002), turn=0.0):
    """溜塗の角盆（22 cm 角）と、芒に月の蒔絵の棗（径 6.9 cm、高さ 6.9 cm）。蒔絵の葉 1 枚・穂 1 本ごとに、棗の面に沿う薄い面を貼る"""
    from mathutils.geometry import delaunay_2d_cdt
    rnd = random.Random(46)
    KURO = (0.0045, 0.0035, 0.003)
    def urushi(name, base, rough=0.08, **kw):
        m = principled(name, base, rough)
        m.node_tree.nodes["Principled BSDF"].inputs["IOR"].default_value = 1.53
        blendrt(m, use_urushi=True, **kw)
        return m
    def add(name, v, f, mat, M, sharp=None):
        me = bpy.data.meshes.new(name)
        me.from_pydata(v, [], f)
        me.materials.append(mat)
        me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
        if sharp:
            me.set_sharp_from_angle(angle=math.radians(sharp))
        o = bpy.data.objects.new(name, me)
        o.matrix_world = M
        sc.collection.objects.link(o)
        return me
    # --- 溜塗の角盆: 朱の下塗りに透き漆。縁の角では漆が薄く、朱が透ける
    tame = urushi("Tamenuri", (0.60, 0.055, 0.022), urushi_thick=75.0, urushi_edge=0.0035, urushi_edge_min=0.10, urushi_mura=0.05)
    H, RB, N = 0.110, 0.018, 10
    prof = [(-0.006, 0.0), (-0.0015, 0.0006), (0.0, 0.003), (0.0, 0.0170), (-0.0004, 0.0184), (-0.0014, 0.0190), (-0.0036, 0.0190), (-0.0046, 0.0184),
            (-0.0050, 0.0170), (-0.0056, 0.0080), (-0.0066, 0.0062), (-0.0086, 0.0055)]
    def ring(d):
        a, r = H + d, RB + d
        return [(sx * (a - r) + r * math.cos(t), sy * (a - r) + r * math.sin(t)) for q, (sx, sy) in enumerate(((1, 1), (-1, 1), (-1, -1), (1, -1)))
                for t in [math.pi / 2 * (q + k / N) for k in range(N + 1)]]
    v, f, K = [], [], 4 * (N + 1)
    for d, z in prof:
        v += [(px, py, z) for px, py in ring(d)]
    for i in range(len(prof) - 1):
        f += [(i * K + k, i * K + (k + 1) % K, (i + 1) * K + (k + 1) % K, (i + 1) * K + k) for k in range(K)]
    f += [tuple(reversed(range(K))), tuple((len(prof) - 1) * K + k for k in range(K))]
    M = Matrix.Translation((x, y, z0)) @ Matrix.Rotation(rot, 4, "Z")
    add("Bon", v, f, tame, M, sharp=40.0)
    # --- 棗: 輪郭（半径, 高さ）を、道のり s で引ける滑らかな曲線にする
    key = [(0.0, 0.0), (0.0195, 0.0), (0.0235, 0.0010), (0.0290, 0.0060), (0.0328, 0.0150), (0.0343, 0.0260), (0.0345, 0.0380), (0.0343, 0.0480),
           (0.0330, 0.0560), (0.0300, 0.0620), (0.0240, 0.0662), (0.0150, 0.0684), (0.0070, 0.0690), (0.0, 0.0691)]
    P = []
    for i in range(len(key) - 1):
        p0, p1, p2, p3 = (Vector(key[min(max(i + j, 0), len(key) - 1)]) for j in (-1, 0, 1, 2))
        for k in range(12):
            u = k / 12
            P.append(0.5 * (2 * p1 + (p2 - p0) * u + (2 * p0 - 5 * p1 + 4 * p2 - p3) * u * u + (3 * p1 - p0 - 3 * p2 + p3) * u ** 3))
    P.append(Vector(key[-1]))
    S = [0.0]
    for a, b in zip(P, P[1:]):
        S.append(S[-1] + (b - a).length)
    def at(s):
        s = min(max(s, 0.0), S[-1] - 1e-7)
        i = max(j for j in range(len(S) - 1) if S[j] <= s)
        u = (s - S[i]) / (S[i + 1] - S[i])
        g = lambda j: (P[min(j + 1, len(P) - 1)] - P[max(j - 1, 0)]).normalized()
        d = g(i).lerp(g(i + 1), u)
        return P[i].lerp(P[i + 1], u), Vector((d.y, -d.x)).normalized()
    s_of = lambda z: next(S[i] for i in range(len(P)) if P[i].y >= z and P[i].x > 0.02)
    MN = M @ Matrix.Translation((*at_xy, 0.0056)) @ Matrix.Rotation(turn, 4, "Z")
    roiro = principled("RoiroNatsume", KURO, 0.08)
    seam, seg = s_of(0.0420), 128
    ss = [s for s in S if abs(s - seam) > 0.0006]
    prof2 = sorted([(s, 0.0) for s in ss] + [(seam - 0.0003, 0.0), (seam - 0.0002, -0.0005), (seam + 0.0002, -0.0005), (seam + 0.0003, 0.0)])
    v, f = [], []
    for s, d in prof2:
        p, _ = at(s)
        v += [((p.x + d) * math.cos(2 * math.pi * k / seg), (p.x + d) * math.sin(2 * math.pi * k / seg), p.y) for k in range(seg)]
    for i in range(len(prof2) - 1):
        f += [(i * seg + k, i * seg + (k + 1) % seg, (i + 1) * seg + (k + 1) % seg, (i + 1) * seg + k) for k in range(seg)]
    add("Natsume", v, f, roiro, MN, sharp=60.0)
    # 蒔絵: 面の座標（角度 × 半径 R0, 輪郭の道のり s）の輪郭を三角形に分けて、棗の面に貼る
    R0 = 0.0345
    def patch(name, poly, mat, lift=0.00004, step=0.0012):
        pts = [Vector(p) for p in poly]
        if sum(a.x * b.y - b.x * a.y for a, b in zip(pts, pts[1:] + pts[:1])) < 0:
            pts.reverse()
        x0, x1, y0, y1 = (g(p[k] for p in pts) for k in (0, 1) for g in (min, max))
        n = len(pts)
        for i in range(int((x1 - x0) / step) + 1):
            for j in range(int((y1 - y0) / step) + 1):
                pts.append(Vector((x0 + (i + 0.5 * (j % 2)) * step, y0 + j * step)))
        vv, _, ff, *_ = delaunay_2d_cdt(pts, [], [list(range(n))], 1, 1e-7)
        co, no = [], []
        for q in vv:
            p, m = at(q[1])
            c, s = math.cos(q[0] / R0), math.sin(q[0] / R0)
            co.append(((p.x + m.x * lift) * c, (p.x + m.x * lift) * s, p.y + m.y * lift))
            no.append((m.x * c, m.x * s, m.y))
        add(name, co, ff, mat, MN).normals_split_custom_set_from_vertices(no)
    def stroke(name, a, b, c, w, mat, n=22, root=0.35):
        """2 次のベジエ a → b → c に沿う、先の細い筆の線（w は一番太い所の幅）"""
        a, b, c = Vector(a), Vector(b), Vector(c)
        L, R = [], []
        for k in range(n + 1):
            u = k / n
            p, d = a * (1 - u) ** 2 + b * 2 * u * (1 - u) + c * u * u, (b - a) * (1 - u) + (c - b) * u
            h = 0.5 * w * max((root + (1 - root) * math.sin(math.pi * min(u * 1.25, 1.0) * 0.5)) * (1 - u) ** 0.6, 0.06)
            m = Vector((-d.y, d.x)).normalized() * h
            L.append(p - m)
            R.append(p + m)
        patch(name, [tuple(q) for q in L + R[::-1]], mat)
    fun = dict(urushi_thick=12.0, urushi_edge=0.0, urushi_mura=0.0, urushi_powder=1, urushi_kasumi=0.0)
    kin = urushi("KinMakie", KURO, urushi_amount=0.88, urushi_size=0.00013, urushi_polish=0.75, **fun)
    usu = urushi("KinMakieUsu", KURO, urushi_amount=0.55, urushi_size=0.00013, urushi_polish=0.55, **fun)
    gin = urushi("GinMakie", KURO, urushi_amount=0.80, urushi_size=0.00013, urushi_polish=0.7, urushi_metal=1, **fun)
    tsuyu = principled("Tsuyu", KURO, 0.08)
    blendrt(tsuyu, use_raden=True, raden_pattern=0, raden_period=350.0, raden_var=0.08, raden_wave=math.radians(6.0), raden_wave_size=0.002, raden_spread=math.radians(4.0))
    # 月（銀）は、草の後ろに沈める
    mu, ms = -0.012, 0.0755
    patch("Tsuki", [(mu + 0.0105 * math.cos(2 * math.pi * k / 72), ms + 0.0105 * math.sin(2 * math.pi * k / 72)) for k in range(72)], gin, lift=0.00002)
    g0 = 0.0215
    for i in range(64):      # 葉: 根元の株から弓なりに伸び、先が垂れる。株は棗を一回りする
        stem = rnd.choice((-0.085, -0.052, -0.022, 0.010, 0.030, 0.062, 0.092))
        u = stem + rnd.gauss(0, 0.0035)
        lean = rnd.gauss(0.004, 0.014)
        top = rnd.uniform(0.022, 0.046)
        droop = rnd.uniform(0.0, 0.010)
        stroke(f"Ha{i}", (u, g0), (u + 0.25 * lean, g0 + top), (u + 1.5 * lean, g0 + top - droop), rnd.uniform(0.0007, 0.0013), kin if i % 3 else usu)
    for i, (u, lean, top) in enumerate(((-0.023, 0.016, 0.054), (-0.019, 0.027, 0.047), (0.011, -0.013, 0.057), (0.013, 0.012, 0.050), (0.031, 0.014, 0.055),
                                        (-0.053, -0.012, 0.052), (-0.084, 0.013, 0.053), (0.062, -0.012, 0.054), (0.093, 0.012, 0.050))):
        a, b, c = Vector((u, g0)), Vector((u + 0.15 * lean, g0 + 0.75 * top)), Vector((u + lean, g0 + top))
        stroke(f"Kuki{i}", a, b, c, 0.00045, kin, root=0.9)
        for k in range(34):      # 穂: 茎の先から、細い毛が片側へなびく
            q = 0.60 + 0.40 * k / 33
            p = a * (1 - q) ** 2 + b * 2 * q * (1 - q) + c * q * q
            s = (1 if lean > 0 else -1) * (1 if k % 3 else -0.5)
            e = Vector((s * rnd.uniform(0.0026, 0.0056), rnd.uniform(0.0010, 0.0040)))
            stroke(f"Ho{i}_{k}", p, p + Vector((0.45 * e.x, 0.9 * e.y)), p + e, 0.00042, usu if k % 2 else kin, n=8)
    for i in range(16):      # 露（螺鈿）
        u, s, r = rnd.uniform(-0.1, 0.1), g0 + rnd.uniform(0.004, 0.036), rnd.uniform(0.00045, 0.0008)
        patch(f"Tsuyu{i}", [(u + r * math.cos(2 * math.pi * k / 16), s + r * math.sin(2 * math.pi * k / 16)) for k in range(16)], tsuyu, lift=0.00007, step=0.0005)


def shino_chawan(x, y, z0, rot):
    """志野の茶碗（径 12 cm、高さ 8 cm の半筒形）に抹茶。鉄の多い赤い土に、白く濁った長石の釉を厚く掛けたもの。縁では釉が薄く、土の色が透ける"""
    m = principled("Shino", (0.62, 0.30, 0.15), 0.10)
    m.node_tree.nodes["Principled BSDF"].inputs["IOR"].default_value = 1.5
    blendrt(m, use_yu=True, yu_thick=1.5, yu_metal=0, yu_dense=0.0, yu_yellow=0.02, yu_scatter=5.0, yu_mura=0.22, yu_pit=0.7, yu_edge=0.005, yu_edge_min=0.06,
            yu_crack=0.009, yu_crack_width=0.00005, yu_stain=0.5, yu_use_foot=True, yu_foot=0.0115, yu_wave=0.0025, yu_bead=0.9)
    key = [(0.0, 0.005), (0.019, 0.005), (0.0225, 0.0042), (0.0235, 0.0), (0.0278, 0.0), (0.0288, 0.0012), (0.0292, 0.0075), (0.036, 0.0100), (0.0490, 0.0150),
           (0.0570, 0.0245), (0.0590, 0.0400), (0.0585, 0.0600), (0.0597, 0.0770), (0.0588, 0.0797), (0.0568, 0.0797), (0.0548, 0.0770), (0.0530, 0.0600), (0.0530, 0.0400),
           (0.0500, 0.0260), (0.0410, 0.0170), (0.0220, 0.0130), (0.0, 0.0120)]
    P = []
    for i in range(len(key) - 1):
        p0, p1, p2, p3 = (Vector(key[min(max(i + j, 0), len(key) - 1)]) for j in (-1, 0, 1, 2))
        l1 = (p2 - p1).length
        t1 = (p2 - p0) / max((p2 - p0).length, 1e-9) * min(l1, 1.2 * (p1 - p0).length if i else l1)
        t2 = (p3 - p1) / max((p3 - p1).length, 1e-9) * min(l1, 1.2 * (p3 - p2).length if i < len(key) - 2 else l1)
        P += [p1 * (2 * u**3 - 3 * u**2 + 1) + t1 * (u**3 - 2 * u**2 + u) + p2 * (3 * u**2 - 2 * u**3) + t2 * (u**3 - u**2) for u in (k / 8 for k in range(8))]
    P.append(Vector(key[-1]))
    rnd, seg = random.Random(47), 192
    ph = [(rnd.uniform(0, 6.28), rnd.uniform(0, 6.28), k, 0.011 / k) for k in (2, 3, 5, 7)]      # 手で作った歪み
    def at(px, pz, a):
        w = pz / 0.08
        r = px * (1 + w * sum(q * math.cos(n * a + b + c * w) for b, c, n, q in ph))
        return (r * math.cos(a), r * math.sin(a), pz + 0.0018 * w * w * (math.cos(2 * a + ph[0][1]) + 0.5 * math.cos(3 * a + ph[1][0])))
    M = Matrix.Translation((x, y, z0)) @ Matrix.Rotation(rot, 4, "Z")
    def add(name, v, f, mat):
        me = bpy.data.meshes.new(name)
        me.from_pydata(v, [], f)
        me.materials.append(mat)
        me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
        o = bpy.data.objects.new(name, me)
        o.matrix_world = M
        sc.collection.objects.link(o)
    A = [2 * math.pi * k / seg for k in range(seg)]
    n = len(P) - 2
    v = [at(p.x, p.y, a) for p in P[1:-1] for a in A] + [(0, 0, P[0].y), (0, 0, P[-1].y)]
    f = [(i * seg + k, i * seg + (k + 1) % seg, (i + 1) * seg + (k + 1) % seg, (i + 1) * seg + k) for i in range(n - 1) for k in range(seg)]
    f += [(n * seg, (k + 1) % seg, k) for k in range(seg)] + [(n * seg + 1, (n - 1) * seg + k, (n - 1) * seg + (k + 1) % seg) for k in range(seg)]
    add("ShinoChawan", v, f, m)
    # 抹茶: 点てた泡の、細かいでこぼこの面。縁は茶碗の中に少しめり込ませる
    ma = principled("Matcha", (0.26, 0.36, 0.055), 0.55)
    nt = ma.node_tree
    tc, no, vo, mx, bu = (nt.nodes.new(k) for k in ("ShaderNodeTexCoord", "ShaderNodeTexNoise", "ShaderNodeTexVoronoi", "ShaderNodeMath", "ShaderNodeBump"))
    no.inputs["Scale"].default_value, no.inputs["Detail"].default_value = 260.0, 4.0
    vo.inputs["Scale"].default_value = 900.0
    mx.operation = "MULTIPLY_ADD"
    mx.inputs[1].default_value = 0.35
    bu.inputs["Strength"].default_value, bu.inputs["Distance"].default_value = 0.9, 0.0008
    nt.links.new(tc.outputs["Object"], no.inputs["Vector"])
    nt.links.new(tc.outputs["Object"], vo.inputs["Vector"])
    nt.links.new(vo.outputs["Distance"], mx.inputs[0])
    nt.links.new(no.outputs[0], mx.inputs[2])
    nt.links.new(mx.outputs[0], bu.inputs["Height"])
    nt.links.new(bu.outputs["Normal"], nt.nodes["Principled BSDF"].inputs["Normal"])
    # 泡の濃淡
    big, ramp = nt.nodes.new("ShaderNodeTexNoise"), nt.nodes.new("ShaderNodeValToRGB")
    big.inputs["Scale"].default_value, big.inputs["Detail"].default_value, big.inputs["Distortion"].default_value = 55.0, 8.0, 1.2
    ramp.color_ramp.elements[0].position, ramp.color_ramp.elements[1].position = 0.38, 0.66
    ramp.color_ramp.elements[0].color, ramp.color_ramp.elements[1].color = (0.17, 0.27, 0.03, 1), (0.38, 0.47, 0.13, 1)
    nt.links.new(tc.outputs["Object"], big.inputs["Vector"])
    nt.links.new(big.outputs[0], ramp.inputs[0])
    nt.links.new(ramp.outputs[0], nt.nodes["Principled BSDF"].inputs["Base Color"])
    h = 0.044
    R = [at(0.0536, h, a) for a in A]
    v, f = [(0, 0, h)], []
    for j in range(1, 25):
        u = j / 24
        v += [(q[0] * u, q[1] * u, h + 0.0012 * max(u - 0.9, 0) / 0.1 * max(u - 0.9, 0) / 0.1) for q in R]      # 縁は表面張力で少し上がる
    f = [(0, 1 + k, 1 + (k + 1) % seg) for k in range(seg)]
    f += [(1 + (j - 1) * seg + k, 1 + j * seg + k, 1 + j * seg + (k + 1) % seg, 1 + (j - 1) * seg + (k + 1) % seg) for j in range(1, 24) for k in range(seg)]
    add("Matcha", v, f, ma)


def tsubo_at(x, y, z0, rot):
    """自然釉の壺（高さ 25 cm）を、黒漆の薄板に置く。釉は掛けず、肩に積もった灰が溶けて流れたもの。炎は、カメラから見て左手前から来る"""
    ita = principled("Usuita", (0.012, 0.009, 0.008), 0.12)
    h, r, b = 0.012, 0.19, 0.0015
    me = bpy.data.meshes.new("Usuita")
    n, ring = 256, [(0.0, 0.0), (r - b, 0.0), (r, b), (r, h - b), (r - 0.3 * b, h - 0.3 * b), (r - b, h), (0.0, h)]
    v = [(a * math.cos(2 * math.pi * k / n), a * math.sin(2 * math.pi * k / n), z) for a, z in ring[1:-1] for k in range(n)]
    m = len(ring) - 2
    f = [(i * n + k, i * n + (k + 1) % n, (i + 1) * n + (k + 1) % n, (i + 1) * n + k) for i in range(m - 1) for k in range(n)]
    f += [tuple(range(n))[::-1], tuple((m - 1) * n + k for k in range(n))]
    me.from_pydata(v, [], f)
    me.materials.append(ita)
    o = bpy.data.objects.new("Usuita", me)
    o.location = (x, y, z0)
    sc.collection.objects.link(o)

    m = principled("Yakishime", (0.42, 0.25, 0.15), 0.08)
    m.node_tree.nodes["Principled BSDF"].inputs["IOR"].default_value = 1.5
    blendrt(m, use_yu=True, use_kama=True, yu_thick=0.0, yu_mura=0.15, yu_crack_width=0.00005, yu_stain=0.12, yu_pit=0.2, kama_base=4, kama_fe=2.0, kama_temp=1225.0,
            kama_hold=1.0, kama_cool=100.0, kama_flame=1.5, kama_uneven=1.0, kama_dir=0.0, kama_ash=2.0, kama_body=6.0)
    key = [(0.0, 0.004), (0.050, 0.003), (0.0565, 0.0), (0.0600, 0.0015), (0.0680, 0.020), (0.0850, 0.060), (0.0990, 0.105), (0.1030, 0.140), (0.0960, 0.172), (0.0760, 0.195),
           (0.0540, 0.208), (0.0440, 0.218), (0.0425, 0.232), (0.0500, 0.246), (0.0530, 0.2495), (0.0525, 0.2525), (0.0480, 0.2515), (0.0400, 0.240), (0.0360, 0.226),
           (0.0370, 0.212), (0.0600, 0.196), (0.0880, 0.165), (0.0940, 0.135), (0.0880, 0.100), (0.0720, 0.050), (0.0540, 0.016), (0.0, 0.012)]
    P = []
    for i in range(len(key) - 1):
        p0, p1, p2, p3 = (Vector(key[min(max(i + j, 0), len(key) - 1)]) for j in (-1, 0, 1, 2))
        l1 = (p2 - p1).length
        t1 = (p2 - p0) / max((p2 - p0).length, 1e-9) * min(l1, 1.2 * (p1 - p0).length if i else l1)
        t2 = (p3 - p1) / max((p3 - p1).length, 1e-9) * min(l1, 1.2 * (p3 - p2).length if i < len(key) - 2 else l1)
        k = max(int(l1 / 0.0019), 2)
        P += [p1 * (2 * u**3 - 3 * u**2 + 1) + t1 * (u**3 - 2 * u**2 + u) + p2 * (3 * u**2 - 2 * u**3) + t2 * (u**3 - u**2) for u in (j / k for j in range(k))]
    P.append(Vector(key[-1]))
    seg, sd = 360, Vector((3.1, 7.7, 1.9))
    def at(p, a):
        d = Vector((math.cos(a), math.sin(a), 0.0))
        w = min(p.y / 0.07, 1.0)
        q = p.x * (1 + 0.022 * w * noise.noise(d * 0.9 + sd + Vector((0, 0, p.y * 5))) + 0.0035 * w * math.sin(2 * math.pi * p.y / 0.011 + a + 3 * noise.noise(d + sd)))      # 歪みと、ろくろ目
        return (q * d.x, q * d.y, p.y + 0.003 * max(p.y - 0.2, 0.0) / 0.05 * noise.noise(d * 1.2 - sd))
    A = [2 * math.pi * k / seg for k in range(seg)]
    n = len(P) - 2
    v = [at(p, a) for p in P[1:-1] for a in A] + [(0, 0, P[0].y), (0, 0, P[-1].y)]
    f = [(i * seg + k, i * seg + (k + 1) % seg, (i + 1) * seg + (k + 1) % seg, (i + 1) * seg + k) for i in range(n - 1) for k in range(seg)]
    f += [(n * seg, (k + 1) % seg, k) for k in range(seg)] + [(n * seg + 1, (n - 1) * seg + k, (n - 1) * seg + (k + 1) % seg) for k in range(seg)]
    me = bpy.data.meshes.new("Tsubo")
    me.from_pydata(v, [], f)
    me.materials.append(m)
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    o = bpy.data.objects.new("Tsubo", me)
    o.matrix_world = Matrix.Translation((x, y, z0 + h)) @ Matrix.Rotation(rot, 4, "Z")
    sc.collection.objects.link(o)


def rokuro(name, key, seg, step, mat, M):
    """輪郭（半径, 高さ）の点をなめらかにつなぎ、Z のまわりに回した面。下の中心から、外側を通って、上の中心へ"""
    P = []
    for i in range(len(key) - 1):
        p0, p1, p2, p3 = (Vector(key[min(max(i + j, 0), len(key) - 1)]) for j in (-1, 0, 1, 2))
        l1 = (p2 - p1).length
        t1 = (p2 - p0) / max((p2 - p0).length, 1e-9) * min(l1, 1.2 * (p1 - p0).length if i else l1)
        t2 = (p3 - p1) / max((p3 - p1).length, 1e-9) * min(l1, 1.2 * (p3 - p2).length if i < len(key) - 2 else l1)
        k = max(int(l1 / step), 3)
        P += [p1 * (2 * u**3 - 3 * u**2 + 1) + t1 * (u**3 - 2 * u**2 + u) + p2 * (3 * u**2 - 2 * u**3) + t2 * (u**3 - u**2) for u in (j / k for j in range(k))]
    P.append(Vector(key[-1]))
    n = len(P) - 2
    v = [(p.x * math.cos(2 * math.pi * k / seg), p.x * math.sin(2 * math.pi * k / seg), p.y) for p in P[1:-1] for k in range(seg)] + [(0, 0, P[0].y), (0, 0, P[-1].y)]
    f = [(i * seg + k, i * seg + (k + 1) % seg, (i + 1) * seg + (k + 1) % seg, (i + 1) * seg + k) for i in range(n - 1) for k in range(seg)]
    f += [(n * seg, (k + 1) % seg, k) for k in range(seg)] + [(n * seg + 1, (n - 1) * seg + k, (n - 1) * seg + (k + 1) % seg) for k in range(seg)]
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    me.materials.append(mat)
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    o = bpy.data.objects.new(name, me)
    o.matrix_world = M
    sc.collection.objects.link(o)


def tenmoku_at(x, y, z0, rot):
    """曜変天目（径 12 cm、高さ 7 cm）を、黒漆の天目台（高さ 8 cm）にのせて置く"""
    M = Matrix.Translation((x, y, z0)) @ Matrix.Rotation(rot, 4, "Z")
    kuro = principled("KuroUrushi", (0.012, 0.009, 0.008), 0.12)
    # 高台・羽（まわりの皿）・酸漿（碗を受ける筒）
    rokuro("TenmokuDai", [(0.0, 0.020), (0.036, 0.018), (0.0400, 0.0), (0.0440, 0.0), (0.0440, 0.0020), (0.0370, 0.0220), (0.0400, 0.0285), (0.0600, 0.0320), (0.0800, 0.0385),
                          (0.0825, 0.0400), (0.0818, 0.0418), (0.0600, 0.0362), (0.0400, 0.0345), (0.0385, 0.0390), (0.0425, 0.0530), (0.0430, 0.0660), (0.0405, 0.0785),
                          (0.0392, 0.0795), (0.0382, 0.0780), (0.0400, 0.0660), (0.0390, 0.0520), (0.0250, 0.0430), (0.0, 0.0420)], 192, 0.002, kuro, M)
    m = principled("Yohen", (0.045, 0.030, 0.024), 0.05)
    m.node_tree.nodes["Principled BSDF"].inputs["IOR"].default_value = 1.5
    blendrt(m, use_yu=True, use_kama=True, yu_thick=1.2, yu_mura=0.10, yu_stain=0.0, kama_base=3, kama_fe=9.0, kama_temp=1240.0, kama_hold=0.5, kama_cool=400.0, kama_flame=-5.0,
            kama_body=6.0, yu_use_foot=True, yu_foot=0.0105, yu_wave=0.003, kama_spot=0.6, kama_spot_size=5.0, kama_film=50.0, kama_halo=5.0, kama_core=1.0, kama_wrinkle=900.0, kama_depth=70.0)
    # 天目形: すぼまった小さな高台から、すり鉢の形に開き、口の下で少しくびれる
    rokuro("YohenTenmoku", [(0.0, 0.005), (0.013, 0.005), (0.0160, 0.0040), (0.0170, 0.0), (0.0195, 0.0), (0.0202, 0.0010), (0.0205, 0.0085), (0.0240, 0.0115), (0.0370, 0.0270),
                            (0.0500, 0.0455), (0.0572, 0.0580), (0.0588, 0.0630), (0.0590, 0.0665), (0.0608, 0.0700), (0.0604, 0.0712), (0.0590, 0.0705), (0.0570, 0.0670), (0.0562, 0.0625),
                            (0.0480, 0.0480), (0.0350, 0.0300), (0.0200, 0.0165), (0.0090, 0.0118), (0.0, 0.0110)], 96, 0.0025, m, M @ Matrix.Translation((0, 0, 0.0500)))


def byobu(x, y, rot, n=6, pw=0.62, ph=1.55, fold=math.radians(20.0)):
    """屏風: n 曲。1 扇の幅 pw・高さ ph を、fold ずつ互い違いに折って立てる。(x, y) は右の端、rot は並ぶ向き（床の面の角度）。
    おもては金箔（109 mm 角）を、朱がかった下地の紙に押したもの。まわりに黒漆の縁"""
    urushi = principled("UrushiByobu", (0.015, 0.010, 0.009), 0.22)
    if use_haku:
        gold = principled("Kinpaku", (0.42, 0.20, 0.09), 0.8)
        blendrt(gold, use_haku=True, haku_metal=0, haku_pattern=0, haku_size=0.109, haku_ashi=0.003, haku_spread=math.radians(7.0),
                haku_wrinkle=math.radians(2.2), haku_mura=1.0, haku_wear=0.05)
    else:
        gold = principled("Kinpaku", (1.0, 0.728, 0.365), 0.47, Metallic=1.0)
    F, D = 0.016, 0.018     # 縁の幅と、屏風の厚さ
    for i in range(n):
        a = rot + (fold if i % 2 == 0 else -fold)
        m = Matrix.Translation((x, y, 0.055)) @ Matrix.Rotation(a, 4, "Z")
        def part(name, x0, x1, y0, y1, z0, z1, mat):
            v = [(p, q, r) for r in (z0, z1) for q in (y0, y1) for p in (x0, x1)]
            me = bpy.data.meshes.new(name)
            me.from_pydata(v, [], [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)])
            me.materials.append(mat)
            o = bpy.data.objects.new(name, me)
            o.matrix_world = m
            sc.collection.objects.link(o)
        e = 0.0008          # 隣の扇とのすき間
        part(f"ByobuKin{i}", F, pw - F, -0.5 * D + 0.002, 0.5 * D - 0.002, F, ph - F, gold)
        part(f"ByobuFuchi{i}L", e, F, -0.5 * D, 0.5 * D, 0.0, ph, urushi)
        part(f"ByobuFuchi{i}R", pw - F, pw - e, -0.5 * D, 0.5 * D, 0.0, ph, urushi)
        part(f"ByobuFuchi{i}B", F, pw - F, -0.5 * D, 0.5 * D, 0.0, F, urushi)
        part(f"ByobuFuchi{i}T", F, pw - F, -0.5 * D, 0.5 * D, ph - F, ph, urushi)
        x, y = x + pw * math.cos(a), y + pw * math.sin(a)


# ---------------------------------------------------------------------------
# 衣桁と絹（段階 49）
# ---------------------------------------------------------------------------
def kinu(name, base, rough=0.35, **kw):
    """絹の織物: 繊維の表面の粗さ 0.35（傾きの標準偏差 5°）、IOR 1.54。糸の向きは UV（V が経糸、1 = 1 m）"""
    m = principled(name, base, rough, IOR=1.54)
    blendrt(m, use_ori=True, ori_coord=1, ori_dir=1, ori_uv_scale=1.0, **kw)
    return m


def nuno(name, M, mat, xc, width, path, fold, waves, phase=0.0):
    """布: path は (奥行き y, 高さ z) の点の列（奥から、竿の上を越えて、手前へ）。fold(l) は長さ l での襞の深さ（m）、
    waves は幅の中の襞の数。襞は path に垂直な向きへ動かす。UV は布の上の長さ（m。上が +V）"""
    # 点の列を 1 cm ごとに取り直す（Catmull-Rom）
    P = [Vector(p) for p in path]
    Q = []
    for i in range(len(P) - 1):
        a, b, c, d = P[max(i - 1, 0)], P[i], P[i + 1], P[min(i + 2, len(P) - 1)]
        n = max(int((c - b).length / 0.012), 1)
        l1 = (c - b).length
        t1 = (c - a) / max((c - a).length, 1e-9) * l1
        t2 = (d - b) / max((d - b).length, 1e-9) * l1
        for k in range(n):
            t = k / n
            Q.append(b * (2 * t**3 - 3 * t**2 + 1) + t1 * (t**3 - 2 * t**2 + t) + c * (3 * t**2 - 2 * t**3) + t2 * (t**3 - t**2))
    Q.append(P[-1])
    L_ = [0.0]
    for a, b in zip(Q, Q[1:]):
        L_.append(L_[-1] + (b - a).length)
    NX = 96
    amp = max(fold(l) for l in L_)

    def wave(u, l):
        return math.sin(2 * math.pi * waves * u + phase + 0.8 * math.sin(2.1 * l + phase)) * (0.75 + 0.25 * math.sin(2 * math.pi * 0.7 * u + 2 * phase))

    # 襞の分だけ、布の幅が縮む（一番深い所の長さで合わせる）
    k = 2 * math.pi * waves * amp / width
    shrink = 1 / (1 + 0.25 * k * k) if k < 1 else 0.8
    v, f, uv = [], [], []
    for i, (p, l) in enumerate(zip(Q, L_)):
        t = Q[min(i + 1, len(Q) - 1)] - Q[max(i - 1, 0)]
        n = Vector((t.y, -t.x)).normalized()
        for j in range(NX + 1):
            u = j / NX
            d = fold(l) * wave(u, l)
            q = p + n * d
            v.append(tuple(M @ Vector((xc + width * shrink * (u - 0.5), q.x, max(q.y, 0.0016)))))
            uv.append((width * (u - 0.5), -l))
    f = [(i * (NX + 1) + j, (i + 1) * (NX + 1) + j, (i + 1) * (NX + 1) + j + 1, i * (NX + 1) + j + 1) for i in range(len(Q) - 1) for j in range(NX)]
    me = bpy.data.meshes.new(name)
    me.from_pydata(v, [], f)
    lay = me.uv_layers.new(name="UV")
    for lp in me.loops:
        lay.data[lp.index].uv = uv[lp.vertex_index]
    me.materials.append(mat)
    me.shade_smooth()
    o = bpy.data.objects.new(name, me)
    sc.collection.objects.link(o)


def ikou_at(x, y, rot):
    """衣桁: 2 本の柱（高さ 1.45 m）に、上と中ほどと下の竿を渡した、黒漆の台。竿の端に金具。絹を 3 枚掛ける"""
    M = Matrix.Translation((x, y, 0.055)) @ Matrix.Rotation(rot, 4, "Z")
    kuro = principled("IkouUrushi", (0.012, 0.011, 0.010), 0.10, IOR=1.53)
    kane = principled("IkouKanagu", (0.9, 0.6, 0.2), 0.3)
    blendrt(kane, use_haku=True, haku_metal=0, haku_pattern=0, haku_size=10.0, haku_wear=0.0, haku_wrinkle=0.0, haku_spread=math.radians(6.0))

    def b(name, cx, cy, cz, sx, sy, sz, mat, bev=0.003):
        o = box(name, -sx / 2, sx / 2, -sy / 2, sy / 2, -sz / 2, sz / 2, mat)
        o.matrix_world = M @ Matrix.Translation((cx, cy, cz))
        md = o.modifiers.new("Men", "BEVEL")
        md.width, md.segments = min(bev, 0.3 * min(sx, sy, sz)), 3
        return o

    HW, TOP = 0.74, 1.42
    for sx in (-1, 1):
        b(f"IkouHashira{sx}", sx * HW, 0, TOP / 2 + 0.02, 0.034, 0.034, TOP - 0.04, kuro)
        b(f"IkouDodai{sx}", sx * HW, 0, 0.032, 0.052, 0.40, 0.052, kuro, 0.010)
        b(f"IkouDaiwa{sx}", sx * HW, 0, 0.075, 0.046, 0.14, 0.040, kuro, 0.008)
    for name, z, ex, t in (("Kami", TOP, 0.14, 0.032), ("Naka", 0.60, 0.0, 0.024), ("Shimo", 0.17, 0.0, 0.024)):
        b(f"Ikou{name}", 0, 0, z, 2 * (HW + ex), t, t, kuro, 0.006)
        if ex:
            for sx in (-1, 1):
                b(f"IkouKanagu{sx}", sx * (HW + ex - 0.018), 0, z, 0.042, t + 0.003, t + 0.003, kane, 0.006)
                b(f"IkouKanaguH{sx}", sx * HW, 0, z, 0.060, t + 0.003, t + 0.003, kane, 0.006)

    r = 0.021       # 竿の半分の太さ + 布のすき間
    over = [(r * math.cos(a), TOP + r * math.sin(a)) for a in [math.radians(d) for d in range(0, 181, 20)]]
    # 帯（金襴・幅 31 cm）: 手前へ垂れ、畳の上を前へ伸びる
    obi = kinu("ObiKinran", (0.012, 0.016, 0.052), ori_weave=0, ori_warp=0.00013, ori_weft=0.0003, ori_thread=3, ori_pattern=6, ori_size=0.078, ori_line=0.06)
    drape = [(r, 0.55)] + over + [(-r - 0.004, 1.0), (-r - 0.010, 0.5), (-r - 0.030, 0.17), (-r - 0.085, 0.045), (-0.20, 0.006), (-0.33, 0.010), (-0.44, 0.022), (-0.55, 0.008), (-0.66, 0.003)]
    nuno("Obi", M, obi, 0.03, 0.31, [(a, c + 0.0) for a, c in drape], lambda l: 0.004 * min(max((l - 0.95) / 0.7, 0.0), 1.0), 1.3, 0.7)
    # 緞子（幅 37 cm）: 見る向きで七宝が浮き沈みする
    don = kinu("DonsuShippo", (0.30, 0.030, 0.030), ori_weave=1, ori_warp=0.0001, ori_weft=0.0002, ori_round=0.35, ori_thread=1, ori_pattern=2, ori_size=0.062, ori_line=0.13)
    drape = [(r, 0.35)] + over + [(-r - 0.006, 1.0), (-r - 0.016, 0.5), (-r - 0.05, 0.13), (-r - 0.12, 0.030), (-0.24, 0.008), (-0.34, 0.018), (-0.43, 0.007), (-0.50, 0.005)]
    nuno("Donsu", M, don, -0.45, 0.37, drape, lambda l: 0.012 * min(max((l - 1.08) / 0.5, 0.0), 1.0) * (1.0 - 0.7 * min(max((l - 2.45) / 0.25, 0.0), 1.0)), 2.3, 2.1)
    # 繻子（幅 37 cm。やわらかく、襞が多い）
    shu = kinu("ShusuHiwa", (0.36, 0.40, 0.20), ori_weave=1, ori_warp=0.0001, ori_weft=0.00022, ori_round=0.35)
    drape = [(r, 0.45)] + over + [(-r - 0.008, 1.0), (-r - 0.016, 0.6), (-r - 0.020, 0.36)]
    nuno("Shusu", M, shu, 0.47, 0.37, drape, lambda l: 0.004 + 0.018 * min(max((l - 0.97) / 0.5, 0.0), 1.0), 3.4, 0.3)


if ikou:
    # 畳縁: 綾の地に、小さな七宝
    M_HERI.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.028, 0.026, 0.030, 1)
    M_HERI.node_tree.nodes["Principled BSDF"].inputs["Roughness"].default_value = 0.5
    blendrt(M_HERI, use_ori=True, ori_coord=0, ori_dir=0, ori_weave=2, ori_warp=0.0003, ori_weft=0.0005, ori_lustre=0.7, ori_spread=math.radians(20.0),
            ori_thread=2, ori_pattern=2, ori_size=0.013, ori_line=0.15, ori_color=(0.16, 0.13, 0.07))
    ikou_at(2.38, 4.72, math.radians(18.0))

AX, AY = 3.35, 0.85       # 唐紙の絵の行灯（襖の近く）
if tenmoku:
    tenmoku_at(2.95, 3.05, 0.055, math.radians(25.0))
elif tsubo:
    tsubo_at(2.80, 3.35, 0.055, math.radians(-95.0))
elif chawan:
    # 盆の上に、棗と茶碗（盆略点前）。盆の向きはカメラに少し斜め
    r = math.radians(28.0)
    makie_natsume(2.95, 3.05, 0.055, r, (-0.056, 0.052), math.radians(-97.0) - r)
    d = Matrix.Rotation(r, 4, "Z") @ Vector((0.034, -0.034, 0.0))
    shino_chawan(2.95 + d.x, 3.05 + d.y, 0.0606, math.radians(40.0))
elif makie:
    makie_natsume(2.95, 3.05, 0.055, math.radians(-97.0))
elif raden:
    tebako(2.95, 3.05, 0.055, math.radians(62.0))
elif hiroen:
    andon(W + 0.62, L - 0.22, 0.0)
elif tsukimi:
    andon(3.30, 3.45, 0.055)
elif yukiyo:
    andon(3.05, 1.45, 0.055)
    andon(3.05, 4.25, 0.055)
    # 雪見灯籠の火: 火皿の灯心の炎
    tx, ty = 11.1, 4.35
    l = bpy.data.lights.new("ToroHi", "POINT")
    l.energy, l.color, l.shadow_soft_size = 4 * math.pi * 0.5 / LM, (1.0, 0.68, 0.35), 0.01
    blendrt(l, use_flame=True, flame_height=0.032, flame_width=0.010, flame_candela=0.5, flame_temperature=1850.0)
    o = bpy.data.objects.new("ToroHi", l)
    if toro_kata != "nashi":
        o.location = (tx, ty, next(q for q in sc.collection.objects if q.name == "ToroChudai").location.z + 0.53)
        sc.collection.objects.link(o)
elif yozakura:
    # 部屋の奥に行灯、庭に篝火 2 つと、雪見灯籠の火
    andon(2.35, 4.55, 0.055)
    # 篝火は、桜の枝の下を避け、まわり 1.5 m に地面から 2.8 m の高さまで枝も花もなく、真上も空いた所に置く（段階 62。前は枝の下で、
    # 地面から 1.5 m の枝に炎が届いていた）。円山公園の夜桜の篝火も、乾燥や強風の注意報が出た日は焚かない
    for x, y in ((8.1, -0.15), (10.1, 9.0)):
        kagaribi(x, y, GROUND - 0.02)
    tx, ty = 11.1, 4.35
    l = bpy.data.lights.new("ToroHi", "POINT")
    l.energy, l.color, l.shadow_soft_size = 4 * math.pi * 0.5 / LM, (1.0, 0.68, 0.35), 0.01
    blendrt(l, use_flame=True, flame_height=0.032, flame_width=0.010, flame_candela=0.5, flame_temperature=1850.0)
    o = bpy.data.objects.new("ToroHi", l)
    if toro_kata != "nashi":
        o.location = (tx, ty, next(q for q in sc.collection.objects if q.name == "ToroChudai").location.z + 0.53)
        sc.collection.objects.link(o)
elif amaagari:
    # 部屋に 2 つと、広縁の沓脱石のそばに 1 つ
    andon(2.75, 1.30, 0.055)
    andon(2.60, 4.30, 0.055)
    andon(W + EN - 0.25, 2.28, 0.0)
elif yoru:
    nt.nodes["Background"].inputs["Color"].default_value = (0, 0, 0, 1)
    if karakami:
        andon(AX, AY, 0.055)
    elif kinbyobu:
        byobu(0.42, 0.75, math.radians(90.0))
        if shokudai:
            shokudai_at(1.15, 2.30, 0.055)
        else:
            andon(1.35, 1.65, 0.055)
    else:
        andon(2.35, 2.75, 0.055)
    # 月: 朝の太陽と同じ向きから
    l = bpy.data.lights.new("Tsuki", "SUN")
    l.energy, l.angle, l.use_temperature, l.temperature = 0.15 / LM, math.radians(0.52), True, 4100.0
    o = bpy.data.objects.new("Tsuki", l)
    d = Vector((math.cos(SUN_EL) * math.sin(SUN_ROT), math.cos(SUN_EL) * math.cos(SUN_ROT), math.sin(SUN_EL)))
    o.rotation_euler = d.to_track_quat("Z", "Y").to_euler()
    sc.collection.objects.link(o)

# ---------------------------------------------------------------------------
# カメラ: 座った目の高さで、西の側から障子を見る
# ---------------------------------------------------------------------------
cam = bpy.data.cameras.new("Cam")
cam.lens = 18.0
co = bpy.data.objects.new("Cam", cam)
sc.collection.objects.link(co)
co.location = (0.45, 0.9, 1.0)
look = Vector((W, 3.4, 1.15))
if tsukimi:
    # 部屋の中で、縁に近い所に座って、東の空を見る
    cam.lens = 19.0
    co.location = (1.85, 2.60, 0.85)
    look = Vector((1.85 + 4, 2.60 + 4 * 0.14, 0.85 + 4 * 0.04))
if hiroen:
    # 広縁の南の端に座って、板に沿って北を見る
    cam.lens = 22.0
    co.location = (W + 1.05, 0.05, 0.62)
    look = Vector((W + 0.98, 4.0, 0.42))
if karakami:
    # 部屋の中ほどに座って、南の襖を斜めに見る
    cam.lens = 26.0
    co.location = (2.0, 2.75, 0.95)
    look = Vector((2.80, 0.0, 0.80))
if kinbyobu:
    # 部屋の東の奥に座って、南西の隅の金屏風と襖を見る
    cam.lens = 24.0
    co.location = (3.35, 3.95, 0.80)
    look = Vector((0.55, 1.55, 0.72))
if shokudai:
    # 燭台の近くに座って、炎の高さで金屏風を見る
    cam.lens = 58.0
    co.location = (2.70, 2.95, 0.80)
    look = Vector((0.70, 2.16, 0.735))
    sc.render.fps, sc.frame_start, sc.frame_end = 24, 1, 96
if amaagari:
    # 庭に立って、飛石の先の広縁と障子を見る
    cam.lens = 27.0
    co.location = (11.6, 3.85, GROUND + 1.05)
    look = Vector((6.6, 2.62, GROUND + 0.27))
if yukiasa:
    # 部屋の中ほどに座って、開けた障子から雪の庭を見る
    cam.lens = 19.0
    co.location = (0.45, 1.75, 1.00)
    look = Vector((0.45 + 4, 1.75 + 4 * 0.21, 1.00 + 4 * 0.06))
if niwa_ki:
    # 部屋の縁ぎわに低く座って、黒光りする板ごしに庭を見る
    cam.lens = 21.0
    co.location = (3.05, 2.62, 0.50)
    look = Vector((3.05 + 4, 2.62 + 4 * 0.10, 0.50 - 4 * 0.02))
    if hanabi:
        # 花火: 広縁に低く構えて、木立の上の空と、黒光りする板に映る花火を見る
        cam.lens = 16.0
        co.location = (W + EN - 1.2, 2.4, 0.30)
        look = Vector((W + EN - 1.2 + 4, 2.4 + 4 * 0.10, 0.30 + 4 * 0.09))
if yukiyo:
    # 庭の奥から、灯籠ごしに灯のともった障子を見る
    cam.lens = 23.0
    co.location = (13.0, 6.05, GROUND + 1.70)
    look = Vector((6.6, 2.35, GROUND + 0.55))
if makie:
    # 盆の前に座って、棗を見下ろす
    cam.lens = 78.0
    co.location = (2.70, 2.56, 0.33)
    look = Vector((2.952, 3.04, 0.084))
if chawan:
    cam.lens = 66.0
    co.location = (2.68, 2.56, 0.40)
    look = Vector((2.952, 3.035, 0.090))
if raden:
    # 手箱の前に座って、障子の方を見る
    cam.lens = 47.0
    co.location = (2.42, 2.86, 0.74)
    look = Vector((2.945, 3.045, 0.108))
if ikou:
    # 衣桁の前に座って、北を見る（右が障子）
    cam.lens = 30.0
    co.location = (2.78, 1.72, 0.92)
    look = Vector((2.46, 4.6, 0.69))
if tsubo:
    # 壺の前に座って、北東を見る（右が障子）
    cam.lens = 62.0
    co.location = (2.28, 2.28, 0.46)
    look = Vector((2.83, 3.35, 0.190))
if tenmoku:
    # 天目台の前に座って、碗の中をのぞき込む
    cam.lens = 70.0
    co.location = (2.66, 2.60, 0.53)
    look = Vector((2.952, 3.045, 0.128))
    # 見る人の肩ごしに、昼の色の小さな灯。障子越しの広い光では色が重なって白くなる光彩が、小さな光では分かれて見える
    l = bpy.data.lights.new("Akari", "AREA")
    l.shape, l.size, l.energy = "DISK", 0.03, 8.0
    o = bpy.data.objects.new("Akari", l)
    o.location = (2.36, 2.74, 0.86)
    o.rotation_euler = (o.location - Vector((2.95, 3.05, 0.14))).to_track_quat("Z", "Y").to_euler()
    sc.collection.objects.link(o)
co.rotation_euler = (look - co.location).to_track_quat("-Z", "Y").to_euler()
sc.camera = co
if kinbyobu:
    # 1850 K の灯に目が半ば慣れた色にする（Blender のホワイトバランス）。値は、金が金に見えるように選んだ
    sc.view_settings.use_white_balance = True
    sc.view_settings.white_balance_temperature = 3000.0
    sc.view_settings.white_balance_tint = -40.0
if yozakura:
    sc.view_settings.use_white_balance = True       # 篝火（1900 K）に、目が少し慣れた色にする
    sc.view_settings.white_balance_temperature = 3200.0
    # 段階 62: 篝火の写真では、炎は白い芯から淡い黄・橙の縁へ移る（明るい橙は、赤が先に飽和し、次に緑が飽和して黄になる）。AgX は明るい色を
    # 黄を通さずに白へ寄せるので、炎が白い電球のように見えた。夜桜だけ Standard にする
    sc.view_settings.view_transform = "Standard"
if yukiyo:
    sc.view_settings.use_white_balance = True       # 月の光（4100 K）を、わずかに青い白にする
    sc.view_settings.white_balance_temperature = 4000.0
sc.view_settings.exposure = HANABI_EV if hanabi else -2.3 if sakura else -2.7 if ajisai else 19.5 if nagaku else 17.0 if hotaru else 7.8 if yozakura else -1.3 if momiji else -1.9 if yukiasa else 11.2 if yukiyo else -1.6 if ikou or tsubo or tenmoku else -1.2 if makie else -1.7 if raden else 8.6 if shokudai else 11.0 if kinbyobu else 10.8 if amaagari else 7.8 if hiroen else 7.7 if yugure else 12.5 if tsukimi else 10.5 if yoru else -2.5

bpy.ops.wm.save_as_mainfile(filepath=out_path, compress=ikou or tsubo or tenmoku or yuki or niwa_ki)
