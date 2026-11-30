#!/usr/bin/env bash
# 決定モデル d1-2B (GGUF) と、それを動かす llama.cpp の Windows CPU 版を取得する (検証 6)。
# 使い方: bash scripts/fetch-decider.sh [保存先 (既定: .host-models)]
# 量子化は DECIDER_QUANTS で足せる (例: DECIDER_QUANTS="Q4_K_M Q8_0")
# llama.cpp は d1 に b11960 以降が必要。版は検証時の安定版に固定している。
set -euo pipefail

dest="${1:-.host-models}"
llama_tag="b12774" # llama.cpp v1.1.0
read -r -a quants <<<"${DECIDER_QUANTS:-Q4_K_M}"

mkdir -p "$dest/d1-2b" "$dest/llama.cpp"

for q in "${quants[@]}"; do
  file="$dest/d1-2b/d1-2B-$q.gguf"
  if [[ ! -f "$file" ]]; then
    echo "取得: d1-2B-$q.gguf"
    curl -fL --retry 3 -o "$file.part" "https://huggingface.co/LiquidAI/d1-2B-GGUF/resolve/main/d1-2B-$q.gguf"
    mv "$file.part" "$file"
  fi
done
curl -fsSL -o "$dest/d1-2b/LICENSE" "https://huggingface.co/LiquidAI/d1-2B-GGUF/resolve/main/LICENSE"

if [[ ! -d "$dest/llama.cpp/$llama_tag" ]]; then
  zip="$dest/llama.cpp/llama-$llama_tag-bin-win-cpu-x64.zip"
  echo "取得: llama.cpp $llama_tag (Windows CPU x64)"
  curl -fL --retry 3 -o "$zip" "https://github.com/ggml-org/llama.cpp/releases/download/$llama_tag/llama-$llama_tag-bin-win-cpu-x64.zip"
  unzip -q -o "$zip" -d "$dest/llama.cpp/$llama_tag"
  rm "$zip"
fi
echo "完了: $dest/d1-2b, $dest/llama.cpp/$llama_tag"
