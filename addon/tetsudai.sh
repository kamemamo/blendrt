#!/bin/sh
# 手伝う Mac へ渡す一式 out/tetsudai.zip を、今のソースで作り直す（blendrt を入れ替えて署名し、zip にまとめる）。
#   ./addon/tetsudai.sh
# 署名は、キーチェーンにある Developer ID Application の証明書を使う（別のものは SIGN_ID で指定）。
# 段階 118 からは、一式を渡すのは初めの 1 回だけでよい。その後は、これを動かしておけば、描くときに手伝う Mac が自動で新しくなる。
# いつも同じ署名者・同じ名前なので、入れ替えても macOS には同じプログラムに見える。
# 続けて Apple の公証を受ける。先に 1 回だけ、App 用パスワードをキーチェーンに登録しておく（名前は NOTARY_PROFILE で変えられる）:
#   xcrun notarytool store-credentials blendrt --team-id <チーム ID>
# 登録がなければ、公証なしで作る。Apple に送るのは blendrt だけ（合言葉は送らない）
# out/tetsudai には合言葉（share_key）が入っているので、配るのは自分の Mac だけにする
set -eu
cd "$(dirname "$0")/.."
KIT=out/tetsudai
[ -f "$KIT/tetsudau.sh" ] || { echo "エラー: $KIT がありません" >&2; exit 1; }
ID="${SIGN_ID:-$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: .*\)"/\1/p' | head -n 1)}"
[ -n "$ID" ] || { echo "エラー: Developer ID Application の証明書が見つかりません" >&2; exit 1; }

cargo build --release
# 動いている実行ファイルに上書きすると署名違反で落ちるので、新しいファイルに署名してから入れ替える
cp target/release/blendrt "$KIT/blendrt.new"
codesign --force --sign "$ID" --identifier blendrt --options runtime --timestamp "$KIT/blendrt.new"
codesign --verify --strict "$KIT/blendrt.new"
mv -f "$KIT/blendrt.new" "$KIT/blendrt"

PROFILE="${NOTARY_PROFILE:-blendrt}"
if xcrun notarytool history --keychain-profile "$PROFILE" >/dev/null 2>&1; then
    TMP="$(mktemp -d)"
    trap 'rm -rf "$TMP"' EXIT
    ditto -c -k "$KIT/blendrt" "$TMP/blendrt.zip"
    xcrun notarytool submit "$TMP/blendrt.zip" --keychain-profile "$PROFILE" --wait --timeout 30m | tee "$TMP/log"
    if ! grep -q 'status: Accepted' "$TMP/log"; then
        echo "エラー: 公証を受けられませんでした（上の id で xcrun notarytool log <id> --keychain-profile $PROFILE）" >&2
        exit 1
    fi
else
    echo "注意: キーチェーンに $PROFILE の登録がない（か Apple につながらない）ので、公証なしで作ります"
fi
# 手伝う Mac が自動で新しくなるように（段階 118）、描くときに送る blendrt を、版の印を名前にしてしまう。古い版の分は消す
HAIFU="$HOME/Library/Application Support/blendrt/haifu"
mkdir -p "$HAIFU"
NAME="blendrt-$("$KIT/blendrt" --build-key)"
cp "$KIT/blendrt" "$HAIFU/new"
mv -f "$HAIFU/new" "$HAIFU/$NAME"
find "$HAIFU" -type f -name 'blendrt-*' ! -name "$NAME" -delete
echo "しまいました: 手伝う Mac は、次に描くときに自動でこの版になります"
rm -f out/tetsudai.zip
(cd out && zip -qr tetsudai.zip tetsudai -x '*.DS_Store')
echo "作りました: out/tetsudai.zip"
