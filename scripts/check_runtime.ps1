#requires -Version 5.1
function Assert-TongjiaRuntimeFile {
    param([Parameter(Mandatory)][string]$Path)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf) -or
        (Get-Item -LiteralPath $Path).Length -eq 0) {
        throw "Required Tongjia data file missing or empty - $Path"
    }
}

function Assert-TongjiaData {
    param([Parameter(Mandatory)][string]$Root)
    $lgb = Join-Path $Root 'reranker\lib_lightgbm.dll'
    if (!(Test-Path -LiteralPath $lgb -PathType Leaf)) {
        throw "LightGBM missing. Run scripts\fetch_lightgbm.ps1 before packaging."
    }
    if ((Get-FileHash -LiteralPath $lgb -Algorithm SHA256).Hash -ne 'D2A41567E16B127B2486B417CC25813588FE015A0481E06FE8CE662EBED1EC61') {
        throw "Unexpected LightGBM x64 runtime at $lgb"
    }
    foreach ($name in @(
        'reranker\LightGBM-LICENSE.txt',
        'tongjia.tjdict', 'wanxiang-lts-zh-hans.gram',
        'neural\model.json', 'neural\vocab.json', 'neural\lm_step_v2.ort',
        'asr\x-asr\encoder.int8.onnx', 'asr\x-asr\decoder.onnx',
        'asr\x-asr\joiner.int8.onnx', 'asr\x-asr\tokens.txt', 'asr\vad\silero_vad.onnx'
    )) {
        Assert-TongjiaRuntimeFile -Path (Join-Path $Root $name)
    }
}
