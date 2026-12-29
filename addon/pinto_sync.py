#!/usr/bin/env python3
"""ピント合わせの共通の部分（Pinto の pinto/core.py）の写しを、addon/blendrt/pinto_core.py に入れる。build.sh が呼ぶ。

- 隣に Pinto のフォルダ（../pinto。PINTO_DIR で変えられる）がなければ、今ある写しをそのまま使う
- 写しの 1 行目に中身の SHA-256 を書いておき、写しの側を直してしまったときは、上書きせずに止める
"""
import hashlib
import os
import pathlib
import sys

root = pathlib.Path(__file__).resolve().parent.parent
copy = root / "addon/blendrt/pinto_core.py"
src = pathlib.Path(os.environ.get("PINTO_DIR", root.parent / "pinto")) / "pinto/core.py"
MARK = "# 写し（直すのは Pinto の pinto/core.py）。sha256: "


def digest(b):
    return hashlib.sha256(b).hexdigest()


if copy.exists():
    first, _, body = copy.read_bytes().partition(b"\n")
    if first.decode() != MARK + digest(body):
        sys.exit(f"エラー: {copy.relative_to(root)} が直されています。直した所を Pinto の pinto/core.py に移してから、このファイルを消してやり直してください")
elif not src.exists():
    sys.exit(f"エラー: {copy.relative_to(root)} も、もとの {src} もありません")
if not src.exists():
    print("Pinto のフォルダがないので、今ある写しを使います")
    sys.exit()
new = src.read_bytes()
new = (MARK + digest(new)).encode() + b"\n" + new
if copy.exists() and copy.read_bytes() == new:
    print("ピント合わせの写しは最新です")
else:
    copy.write_bytes(new)
    print("ピント合わせの写しを新しくしました（Pinto と一緒に、Utsuroi もコミットしてください）")
