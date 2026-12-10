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

cargo build --release            # CLI
cargo build --release -p blendrt_py
cp target/release/libblendrt_core.dylib addon/blendrt/blendrt_core.abi3.so
rm -rf addon/blendrt/bin         # 段階 1 の実行ファイルは使わない

# LICENSE と、借りたコード・データの一覧も zip に入れる（アドオンのフォルダには残さない）
trap 'rm -f addon/blendrt/LICENSE addon/blendrt/THIRD_PARTY_LICENSES.md' EXIT
cp LICENSE THIRD_PARTY_LICENSES.md addon/blendrt/

mkdir -p dist
"$BLENDER" --factory-startup --command extension build \
    --source-dir addon/blendrt --output-dir dist
