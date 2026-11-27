# devcontainer で作った Windows 版 exe を Windows 上で直接動かす (コンテナ内で動かすと WSL とメモリを取り合って極端に遅い)。
#   powershell -ExecutionPolicy Bypass -File scripts\run-windows.ps1                     # エージェント (既定のプロンプト)
#   powershell -ExecutionPolicy Bypass -File scripts\run-windows.ps1 "17 と 25 を掛けて"  # プロンプトを渡す
#   powershell -ExecutionPolicy Bypass -File scripts\run-windows.ps1 -Bench              # 計測 (prefill / tokens/s)
# 前提 (devcontainer 内で実行): mise run build:windows → dist\windows\*.exe、mise run model:export → .host-models\
param(
    [switch]$Bench,
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$Prompt
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$env:MODEL_DIR = Join-Path $root '.host-models\qwen3-4b-q4-k-m'
# exe の日本語出力をそのまま表示する
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$exe = Join-Path $root ($(if ($Bench) { 'dist\windows\bench.exe' } else { 'dist\windows\candle-agent.exe' }))
& $exe @Prompt
