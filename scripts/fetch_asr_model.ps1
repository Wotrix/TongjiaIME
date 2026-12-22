#requires -Version 5.1
<# 下载运行时使用的离线 X-ASR 中英标点 INT8 与 Silero VAD。
   模型来源 https://github.com/k2-fsa/sherpa/blob/master/docs/source/onnx/x-asr/index.rst
#>
[CmdletBinding()]
param([switch]$Force)
$ErrorActionPreference = 'Stop'
$AsrRoot = Join-Path (Split-Path -Parent $PSScriptRoot) 'data\asr'
$DstDir = Join-Path $AsrRoot 'x-asr'
$ArchiveName = 'sherpa-onnx-x-asr-zipformer-transducer-zh-en-punct-int8-2026-06-03'
$Files = [ordered]@{
    'encoder.int8.onnx' = 'encoder-epoch-99-avg-1.int8.onnx'
    'decoder.onnx' = 'decoder-epoch-99-avg-1.onnx'
    'joiner.int8.onnx' = 'joiner-epoch-99-avg-1.int8.onnx'
    'tokens.txt' = 'tokens.txt'
}
function Test-TongjiaModelFile([string]$FilePath) {
    (Test-Path -LiteralPath $FilePath -PathType Leaf) -and (Get-Item -LiteralPath $FilePath).Length -gt 0
}
$missing = @($Files.Keys | Where-Object { -not (Test-TongjiaModelFile (Join-Path $DstDir $_)) })
$VadDir = Join-Path $AsrRoot 'vad'
$VadFile = Join-Path $VadDir 'silero_vad.onnx'
if (-not $Force -and $missing.Count -eq 0 -and (Test-TongjiaModelFile $VadFile)) {
    Write-Host "X-ASR and Silero VAD already available in $AsrRoot"
    return
}
$work = Join-Path $AsrRoot ("fetch-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$stage = [ordered]@{}
if ($Force -or $missing.Count -gt 0) {
    $archive = Join-Path $work 'x-asr.tar.bz2'
    Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/$ArchiveName.tar.bz2" -OutFile $archive -TimeoutSec 1200
    $members = @($Files.Values | ForEach-Object { "$ArchiveName/$_" })
    & tar -xjf $archive -C $work @members
    if ($LASTEXITCODE -ne 0) { throw 'X-ASR extraction failed' }
    foreach ($name in $Files.Keys) {
        $stage[(Join-Path $DstDir $name)] = Join-Path $work "$ArchiveName\$($Files[$name])"
    }
}
if ($Force -or -not (Test-TongjiaModelFile $VadFile)) {
    $stage[$VadFile] = Join-Path $work 'silero_vad.onnx'
    Invoke-WebRequest -UseBasicParsing -Uri 'https://github.com/snakers4/silero-vad/raw/master/src/silero_vad/data/silero_vad.onnx' -OutFile $stage[$VadFile] -TimeoutSec 120
}
foreach ($source in $stage.Values) {
    if (-not (Test-TongjiaModelFile $source)) { throw "Incomplete model file $source" }
}
# 仅替换目录项，不覆盖可能已硬链接到 dist 的模型内容。
New-Item -ItemType Directory -Force -Path $DstDir,$VadDir | Out-Null
$done = @()
try {
    foreach ($dest in $stage.Keys) {
        $backup = Join-Path $work ("old-" + [IO.Path]::GetFileName($dest))
        if (Test-Path -LiteralPath $dest) { Move-Item -LiteralPath $dest -Destination $backup }
        $done += $dest
        Move-Item -LiteralPath $stage[$dest] -Destination $dest
    }
} catch {
    foreach ($dest in $done) {
        if (Test-Path -LiteralPath $dest) { Move-Item -LiteralPath $dest -Destination $stage[$dest] }
        $backup = Join-Path $work ("old-" + [IO.Path]::GetFileName($dest))
        if (Test-Path -LiteralPath $backup) { Move-Item -LiteralPath $backup -Destination $dest }
    }
    throw
}
if ($archive -and (Test-Path -LiteralPath $archive)) { Remove-Item -LiteralPath $archive }
Write-Host "X-ASR and VAD ready. Previous files, if any, are in $work."
