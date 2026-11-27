#!/usr/bin/env bash
# devcontainer 初回作成時のセットアップ。
# Tauri (WebKitGTK) のビルド依存を apt で入れ、ツールチェーン (mise.toml の [tools]) を mise で導入する。
set -euo pipefail

# 平文 HTTP (80) が通らないネットワークもあるため、Ubuntu のミラーを HTTPS に切り替える
sudo sed -i "s|http://|https://|g" /etc/apt/sources.list.d/ubuntu.sources
sudo apt-get update
# Tauri v2 の Linux 前提パッケージ (公式 Prerequisites と同じ)
sudo apt-get install -y \
    build-essential curl wget file pkg-config \
    libssl-dev libxdo-dev libwebkit2gtk-4.1-dev libgtk-3-dev \
    libayatana-appindicator3-dev librsvg2-dev \
    clang lld llvm unzip
# clang / lld / llvm は cargo-xwin (Windows 向けクロスビルド) が使う。unzip は scripts/fetch-directml-lib.sh が使う

# 名前付きボリュームは root 所有で作られるため、作業ユーザーへ渡す
for dir in \
    "$WORKSPACE_FOLDER/target" \
    "$WORKSPACE_FOLDER/models" \
    /home/vscode/
do
    sudo chown -R "$(id -un):$(id -gn)" "$dir"
done

git config --global --add safe.directory "$WORKSPACE_FOLDER"

curl -fsSL https://mise.run | bash
echo 'eval "$($HOME/.local/bin/mise activate bash)"' >> ~/.bashrc

cd "$WORKSPACE_FOLDER"
~/.local/bin/mise trust --yes
~/.local/bin/mise install --yes
