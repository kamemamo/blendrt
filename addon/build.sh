#!/bin/sh
# blendrt をビルドしてアドオンに同梱し、Blender のエクステンション（zip）にまとめる。
#   ./addon/build.sh            → dist/blendrt-<版>.zip
#   BLENDER=/path/to/Blender ./addon/build.sh
set -eu
cd "$(dirname "$0")/.."
BLENDER="${BLENDER:-/Applications/Blender.app/Contents/MacOS/Blender}"

cargo build --release
mkdir -p addon/blendrt/bin dist
cp target/release/blendrt addon/blendrt/bin/blendrt
chmod 755 addon/blendrt/bin/blendrt

"$BLENDER" --factory-startup --command extension build \
    --source-dir addon/blendrt --output-dir dist
