#requires -Version 5.1
<#
.SYNOPSIS
    构建并打包桐家输入法自包含发行目录 (tongjia\dist)。
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$CheckOnly,
    [switch]$Staging,
    [switch]$SkipGate
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$BuildTarget = if ($env:CARGO_TARGET_DIR) { [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR) } else { Join-Path $RepoRoot 'target' }
$DistDir  = Join-Path $RepoRoot "dist"
if ($Staging) {
    $DistDir = Join-Path $RepoRoot 'target\local-learning-dist'
}
$DataDir  = Join-Path $DistDir "data"

# 先校验核心资源，再修改安装目录。语音的 ORT 旁路文件可选。
. (Join-Path $PSScriptRoot 'check_runtime.ps1')
Assert-TongjiaData -Root (Join-Path $RepoRoot 'data')
Assert-TongjiaRuntimeFile -Path (Join-Path $RepoRoot 'data\neural\onnxruntime.dll')
if (-not $SkipBuild) {
    Write-Host "[1/4] 构建 Release 二进制产物与评测器..." -ForegroundColor Cyan
    Push-Location $RepoRoot
    try {
        cargo build --release -j 1 -p tj-win-tsf -p tj-win-svc -p tj-settings -p tj-ffi -p tj-win-ui -p tj-eval
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}

if (-not $SkipGate) {
    Write-Host "[2/4] 执行发版前质量门禁（回归测试 + 离线基线 + 逐键增量 + 抗垃圾词）..." -ForegroundColor Cyan
    Push-Location $RepoRoot
    try {
        cargo test --release -j 1 -p tj-reranker
        if ($LASTEXITCODE -ne 0) { throw "local reranker gate failed" }
        cargo test --release -j 1 -p tj-session --test accuracy_regression
        if ($LASTEXITCODE -ne 0) { throw "accuracy_regression gate failed" }

        cargo test --release -j 1 -p tj-userdb -p tj-session -p tj-win-svc -p tj-win-tsf -- learning_v2 sequential_single_hit manual_deep_pick test_shared_userdb_jianpin personal_learning_opt_in journal_shadow_publish learning_scope_requires opt_in_still_requires ranking_v3
        if ($LASTEXITCODE -ne 0) { throw "personal learning gate failed" }

        $evalExe = Join-Path $BuildTarget "release\tj-eval.exe"
        if (-not (Test-Path $evalExe)) {
            cargo build --release -j 1 -p tj-eval
            if ($LASTEXITCODE -ne 0) { throw "tj-eval build failed" }
        }
        & $evalExe --compare-baseline (Join-Path $RepoRoot "data\eval_baseline.json")
        if ($LASTEXITCODE -ne 0) { throw "baseline eval gate failed" }
        & $evalExe --gate-typing
        if ($LASTEXITCODE -ne 0) { throw "typing incremental gate failed" }
        & $evalExe --gate-cleanliness
        if ($LASTEXITCODE -ne 0) { throw "cleanliness redteam gate failed" }
        foreach ($gate in 'personal', 'interactive', 'mixed') {
            & $evalExe "--gate-$gate"
            if ($LASTEXITCODE -ne 0) { throw "$gate gate failed" }
        }
    } finally {
        Pop-Location
    }
}

$ReleaseDir = Join-Path $BuildTarget "release"
$Binaries = @("tj_win_tsf.dll", "tj-win-svc.exe", "tj-settings.exe", "tj_ffi.dll", "tj-win-ui.exe")
foreach ($bin in $Binaries) {
    Assert-TongjiaRuntimeFile -Path (Join-Path $ReleaseDir $bin)
}
if ($CheckOnly) { return }
Write-Host "[3/4] 同步程序文件，保留历史备份" -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
foreach ($bin in $Binaries) {
    $src = Join-Path $ReleaseDir $bin
    $dst = Join-Path $DistDir $bin
    if (-not (Test-Path $src)) { throw "缺少构建产物: $src" }
    try {
        Copy-Item -Path $src -Destination $dst -Force -ErrorAction Stop
    } catch {
        # 若 DLL 正被其它桌面进程映射占用，先改名挪开再落新文件（Windows 支持热替换）
        $bak = "$dst.old.$(Get-Date -Format 'HHmmss')"
        Move-Item -Path $dst -Destination $bak -Force
        Copy-Item -Path $src -Destination $dst -Force
    }
}
Write-Host "[4/4] 准备词库与语言模型数据 (优先硬链接以节省磁盘空间)..." -ForegroundColor Cyan
$DictSrc = Join-Path $RepoRoot "data\tongjia.tjdict"
$WxGramSrc = Join-Path $RepoRoot "data\wanxiang-lts-zh-hans.gram"

function Link-OrCopy {
    param([string]$Source, [string]$Dest)
    if (-not (Test-Path $Source)) { throw "缺少数据文件: $Source" }
    if (Test-Path $Dest) { Remove-Item -Path $Dest -Force }
    try {
        New-Item -ItemType HardLink -Path $Dest -Target $Source -ErrorAction Stop | Out-Null
    } catch {
        Copy-Item -Path $Source -Destination $Dest -Force
    }
}

Link-OrCopy -Source $DictSrc -Dest (Join-Path $DataDir "tongjia.tjdict")
Link-OrCopy -Source $WxGramSrc -Dest (Join-Path $DataDir "wanxiang-lts-zh-hans.gram")

$RankDst = Join-Path $DataDir 'reranker'
New-Item -ItemType Directory -Force -Path $RankDst | Out-Null
foreach ($name in 'lib_lightgbm.dll', 'LightGBM-LICENSE.txt', 'base_reranker.txt') {
    $src = Join-Path $RepoRoot "data\reranker\$name"
    if (Test-Path -LiteralPath $src -PathType Leaf) {
        Link-OrCopy -Source $src -Dest (Join-Path $RankDst $name)
    }
}

# 同步离线英文释义/翻译词表、U 模式万字拆字表与分类词库
foreach ($auxFile in @("en_gloss.tsv", "umode_radicals.tsv")) {
    $auxSrc = Join-Path $RepoRoot "data\$auxFile"
    if (Test-Path $auxSrc) {
        Link-OrCopy -Source $auxSrc -Dest (Join-Path $DataDir $auxFile)
    }
}
$CellSrcDir = Join-Path $RepoRoot "data\cell_dicts"
$CellDstDir = Join-Path $DataDir "cell_dicts"
if (Test-Path $CellSrcDir) {
    New-Item -ItemType Directory -Force -Path $CellDstDir | Out-Null
    foreach ($f in Get-ChildItem -LiteralPath $CellSrcDir -File -Filter "*.dict.yaml") {
        Link-OrCopy -Source $f.FullName -Dest (Join-Path $CellDstDir $f.Name)
    }
}

# 同步离线神经候选重排模型 (data/neural/) 与 ONNX Runtime 动态库
$NeuralSrcDir = Join-Path $RepoRoot "data\neural"
$NeuralDstDir = Join-Path $DataDir "neural"
$LmModelName = if (Test-Path (Join-Path $NeuralSrcDir "lm_step_v2.ort")) { "lm_step_v2.ort" } else { "lm_step.ort" }
if (Test-Path (Join-Path $NeuralSrcDir $LmModelName)) {
    New-Item -ItemType Directory -Force -Path $NeuralDstDir | Out-Null
    foreach ($f in @($LmModelName, "model.json", "vocab.json")) {
        $srcFile = Join-Path $NeuralSrcDir $f
        if (Test-Path $srcFile) {
            Link-OrCopy -Source $srcFile -Dest (Join-Path $NeuralDstDir $f)
        }
    }
    # 增量部署也应当与新构建的文件清单一致。
    foreach ($name in @("disc_step.ort", "disc_vocab.txt")) {
        $obsolete = Join-Path $NeuralDstDir $name
        if (Test-Path -LiteralPath $obsolete -PathType Leaf) {
            Remove-Item -LiteralPath $obsolete -Force
        }
    }
    # 升级到 lm_step_v2.ort 后，若 dist 中残留旧版 lm_step.ort 则尝试清理以节省约 30 MB 空间
    if ($LmModelName -eq "lm_step_v2.ort") {
        $legacyDistLm = Join-Path $NeuralDstDir "lm_step.ort"
        if (Test-Path $legacyDistLm) {
            Remove-Item -Path $legacyDistLm -Force -ErrorAction SilentlyContinue
        }
    }
    $OrtDllSrc = Join-Path $NeuralSrcDir "onnxruntime.dll"
    $OrtDllDst = Join-Path $DistDir "onnxruntime.dll"
    if (Test-Path $OrtDllSrc) {
        $sameRuntime = (Test-Path -LiteralPath $OrtDllDst -PathType Leaf) -and
            ((Get-FileHash -LiteralPath $OrtDllDst).Hash -eq (Get-FileHash -LiteralPath $OrtDllSrc).Hash)
        if (-not $sameRuntime) {
            try {
                Copy-Item -Path $OrtDllSrc -Destination $OrtDllDst -Force -ErrorAction Stop
            } catch {
                $bak = "$OrtDllDst.old.$(Get-Date -Format 'HHmmss')"
                Move-Item -Path $OrtDllDst -Destination $bak -Force
                Copy-Item -Path $OrtDllSrc -Destination $OrtDllDst -Force
            }
        }
    }
}

# 简拼补词使用单独的小模型，缺少任一文件就跳过整包。
$InitialsSrc = Join-Path $NeuralSrcDir "initials"
$InitialsDst = Join-Path $NeuralDstDir "initials"
$InitialsFiles = @("model.json", "vocab.json", "lm_step.ort")
if (-not ($InitialsFiles | Where-Object { -not (Test-Path -LiteralPath (Join-Path $InitialsSrc $_) -PathType Leaf) })) {
    New-Item -ItemType Directory -Force -Path $InitialsDst | Out-Null
    if (Test-Path -LiteralPath (Join-Path $InitialsSrc "nouns.tsv") -PathType Leaf) {
        $InitialsFiles += "nouns.tsv"
    }
    foreach ($f in $InitialsFiles) {
        Link-OrCopy -Source (Join-Path $InitialsSrc $f) -Dest (Join-Path $InitialsDst $f)
    }
}

# 同步可选 NNLM 慢路径模型包 tons (data/neural/tons/)
$NnlmSrcDir = Join-Path $NeuralSrcDir "tons"
$NnlmDstDir = Join-Path $NeuralDstDir "tons"
if (Test-Path (Join-Path $NnlmSrcDir "nnlm.json")) {
    New-Item -ItemType Directory -Force -Path $NnlmDstDir | Out-Null
    foreach ($f in @("nnlm.json", "nnlm_step.ort", "nnlm_tokenizer.bin")) {
        $srcFile = Join-Path $NnlmSrcDir $f
        if (Test-Path $srcFile) {
            Link-OrCopy -Source $srcFile -Dest (Join-Path $NnlmDstDir $f)
        }
    }
}

# 同步离线语音识别模型 (data/asr/x-asr/) 与 Silero VAD (data/asr/vad/)
$VadSrc = Join-Path $RepoRoot "data\asr\vad\silero_vad.onnx"
$VadDstDir = Join-Path $DataDir "asr\vad"
if (Test-Path $VadSrc) {
    New-Item -ItemType Directory -Force -Path $VadDstDir | Out-Null
    Link-OrCopy -Source $VadSrc -Dest (Join-Path $VadDstDir "silero_vad.onnx")
}
$XAsrSrcDir = Join-Path $RepoRoot "data\asr\x-asr"
$XAsrDstDir = Join-Path $DataDir "asr\x-asr"
if (Test-Path (Join-Path $XAsrSrcDir "encoder.int8.onnx")) {
    New-Item -ItemType Directory -Force -Path $XAsrDstDir | Out-Null
    foreach ($f in @("encoder.int8.onnx", "decoder.onnx", "joiner.int8.onnx", "tokens.txt")) {
        $srcFile = Join-Path $XAsrSrcDir $f
        if (Test-Path $srcFile) {
            Link-OrCopy -Source $srcFile -Dest (Join-Path $XAsrDstDir $f)
        }
    }
}

# 可选的只读 ORT 映射文件与 ONNX 同目录。更新时替换目录项，避免写入运行中的映射。
$from = Join-Path $RepoRoot "data\asr\x-asr"
$to = Join-Path $DataDir "asr\x-asr"
if (Test-Path -LiteralPath $from) {
    $expectedOrt = @{}
    foreach ($graph in Get-ChildItem -LiteralPath $from -File -Filter "*.onnx.*.ort") {
        if ($graph.Name -notmatch '\.onnx\.\d+-\d+\.ort$') { continue }
        $expectedOrt[$graph.Name] = $true
        $dest = Join-Path $to $graph.Name
        if (!(Test-Path -LiteralPath $dest)) {
            Link-OrCopy -Source $graph.FullName -Dest $dest
        }
    }
    if (Test-Path -LiteralPath $to) {
        foreach ($oldGraph in Get-ChildItem -LiteralPath $to -File -Filter "*.onnx.*.ort") {
            if (-not $expectedOrt.ContainsKey($oldGraph.Name)) {
                Remove-Item -LiteralPath $oldGraph.FullName -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

$OpenCcSrcDir = Join-Path $RepoRoot "data\opencc"
$OpenCcDstDir = Join-Path $DataDir "opencc"
if (Test-Path $OpenCcSrcDir) {
    New-Item -ItemType Directory -Force -Path $OpenCcDstDir | Out-Null
    foreach ($f in @("STCharacters.txt", "STPhrases.txt")) {
        $srcFile = Join-Path $OpenCcSrcDir $f
        if (Test-Path $srcFile) {
            Link-OrCopy -Source $srcFile -Dest (Join-Path $OpenCcDstDir $f)
        }
    }
}

$WubiSrcDir = Join-Path $RepoRoot "data\wubi"
$WubiDstDir = Join-Path $DataDir "wubi"
if (Test-Path $WubiSrcDir) {
    New-Item -ItemType Directory -Force -Path $WubiDstDir | Out-Null
    foreach ($f in Get-ChildItem -LiteralPath $WubiSrcDir -File -Filter "*.dict.yaml") {
        Link-OrCopy -Source $f.FullName -Dest (Join-Path $WubiDstDir $f.Name)
    }
    $wubiNotice = Join-Path $WubiSrcDir "NOTICE.md"
    if (Test-Path $wubiNotice) {
        Copy-Item -Path $wubiNotice -Destination (Join-Path $WubiDstDir "NOTICE.md") -Force
    }
}

# 同步开源许可证、第三方版权声明与用户/隐私协议到发行根目录
foreach ($legalDoc in @("LICENSE", "NOTICE.md", "TERMS.md", "PRIVACY.md")) {
    $docSrc = Join-Path $RepoRoot $legalDoc
    if (Test-Path $docSrc) {
        Copy-Item -Path $docSrc -Destination (Join-Path $DistDir $legalDoc) -Force
    }
}

$allDistFiles = Get-ChildItem -LiteralPath $DistDir -Recurse -File
$totalMb = [math]::Round((($allDistFiles | Measure-Object Length -Sum).Sum) / 1MB, 1)
Write-Host ("打包完成: $DistDir (共 $($allDistFiles.Count) 个文件，合计 $totalMb MB)") -ForegroundColor Green
Get-ChildItem $DistDir -File | Select-Object Name, @{N='KB';E={[math]::Round($_.Length/1KB,1)}} | Format-Table -AutoSize
