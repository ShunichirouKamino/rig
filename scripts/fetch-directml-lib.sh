#!/usr/bin/env bash
# cargo-xwin で fastembed (ONNX Runtime) を Windows 向けにリンクするための DirectML.lib を用意する。
#
# ort (pyke) の Windows 向けビルド済み onnxruntime.lib は DirectML へのリンクを必須にしているが、
# cargo-xwin が取得する Windows SDK には DirectML.lib が含まれない (DirectML は NuGet で配布)。
# NuGet の Microsoft.AI.DirectML からインポートライブラリだけを取り出し、xwin の SDK ライブラリ置き場に置く。
# 実行時の DirectML.dll は Windows 10 (1903) 以降の System32 に標準で入っている。
#
# あわせて onnxruntime.lib が要求する PathCch.lib の別名を作る。xwin の SDK には pathcch.lib / PATHCCH.lib しかなく、
# 大文字小文字を区別する Linux ではリンカが見つけられない。
set -euo pipefail

VERSION="1.15.4"
DEST="${HOME}/.cache/cargo-xwin/xwin/sdk/lib/um/x86_64"

[[ -d "$DEST" ]] || { echo "$DEST がありません。先に cargo xwin build を一度実行してください" >&2; exit 1; }

[[ -e "$DEST/PathCch.lib" ]] || ln -s pathcch.lib "$DEST/PathCch.lib"

if [[ -f "$DEST/DirectML.lib" ]]; then
    echo "DirectML.lib already present in $DEST"
    exit 0
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
curl --fail --location --retry 3 -o "$work/directml.nupkg" \
    "https://api.nuget.org/v3-flatcontainer/microsoft.ai.directml/${VERSION}/microsoft.ai.directml.${VERSION}.nupkg"
unzip -q -j "$work/directml.nupkg" "bin/x64-win/DirectML.lib" -d "$work"
cp "$work/DirectML.lib" "$DEST/DirectML.lib"
echo "installed $DEST/DirectML.lib (Microsoft.AI.DirectML ${VERSION})"
