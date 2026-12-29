#!/bin/sh
# blendrt の Python モジュール（blendrt_core）をビルドしてアドオンに入れ、
# Blender のエクステンション（zip）にまとめる。
#   ./addon/build.sh            → dist/blendrt-<版>.zip
#   BLENDER=/path/to/Blender ./addon/build.sh
set -eu
cd "$(dirname "$0")/.."
BLENDER="${BLENDER:-/Applications/Blender.app/Contents/MacOS/Blender}"

# PyO3 の設定には Blender 同梱の Python を使う（abi3 なので 3.11 以降ならどれでも同じ .so になる）
RES="$(dirname "$BLENDER")/../Resources"
PY="$(ls "$RES"/*/python/bin/python3.* 2>/dev/null | head -n 1 || true)"
if [ -n "$PY" ]; then
    export PYO3_PYTHON="$PY"
fi

# ピント合わせの共通の部分を、隣の Pinto から写す（なければ、今ある写しを使う）
python3 addon/pinto_sync.py

cargo build --release            # CLI
# 配る .so には、ビルドした人のフォルダ名（エラー表示用に埋め込まれるソースの場所）を残さない。
# リンカーが書き込む .so 自身の置き場所（install name）も、フォルダ名のないものにする。
# 設定が違うとライブラリを作り直すことになるので、ふだんの target/release とは別の場所に作る
SEP="$(printf '\037')"
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=~${SEP}--remap-path-prefix=$PWD=blendrt" \
    cargo rustc --release -p blendrt_py --target-dir target/dist -- -C link-arg=-Wl,-install_name,@rpath/blendrt_core.abi3.so
if LC_ALL=C grep -qF "$HOME" target/dist/release/libblendrt_core.dylib; then
    echo "エラー: .so に $HOME が残っています" >&2
    exit 1
fi
cp target/dist/release/libblendrt_core.dylib addon/blendrt/blendrt_core.abi3.so
rm -rf addon/blendrt/bin         # 段階 1 の実行ファイルは使わない

# LICENSE と、借りたコード・データの一覧も zip に入れる（アドオンのフォルダには残さない）
trap 'rm -f addon/blendrt/LICENSE addon/blendrt/THIRD_PARTY_LICENSES.md' EXIT
cp LICENSE THIRD_PARTY_LICENSES.md addon/blendrt/

mkdir -p dist
"$BLENDER" --factory-startup --command extension build \
    --source-dir addon/blendrt --output-dir dist
