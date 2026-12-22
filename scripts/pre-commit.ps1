#requires -Version 5.1
<#
.SYNOPSIS
    桐家输入法（Tongjia）本地 pre-commit 自动质量门禁。
    提交涉及引擎源码、测试或评测语料时，自动执行：
      1. 全套核心单测与端到端交互测试（tj-core / tj-lm / tj-userdb / tj-filter / tj-session）
      2. TSF 侧变更时额外校验 DLL COM 冒烟与崩溃隔离测试（com_smoke）
      3. 全量离线评测准确率 + 冷延迟硬红线（tj-eval --compare-baseline data/eval_baseline.json）
      4. 真实逐键连打增量门禁：414 次键入 0 差异 + 增量 avg<=6ms / p95<=12ms（tj-eval --gate-typing）
      5. 抗垃圾词红队硬门禁：150 项魔鬼场景 100% PASS（tj-eval --gate-cleanliness）
      6. 中英混输与专名大小写专项门禁（tj-eval --gate-mixed）
    任意一项失败均直接拦截提交。
#>
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RepoRoot

$staged = @(git diff --cached --name-only)
if ($staged.Count -eq 0) {
    exit 0
}

$needEngineGate = $false
$needTsfGate = $false
$needSettingsUiGate = $false
foreach ($f in $staged) {
    if ($f -match "^(crates/tj-(core|dict|lm|userdb|lattice|decoder|ranker|filter|session|eval|ipc|win-svc)/|data/eval/|Cargo\.toml|Cargo\.lock)") {
        $needEngineGate = $true
    }
    if ($f -match "^crates/tj-win-tsf/") {
        $needTsfGate = $true
        $needEngineGate = $true
    }
    if ($f -match "^crates/tj-settings/ui/index\.html$") {
        $needSettingsUiGate = $true
    }
}

if ($needSettingsUiGate) {
    Write-Host "[pre-commit] 校验设置页前端 JS 语法与演示脚本完整性..." -ForegroundColor Cyan
    $uiHtml = Get-Content -Raw -Encoding UTF8 (Join-Path $RepoRoot "crates\tj-settings\ui\index.html")
    $m = [regex]::Match($uiHtml, '<script>([\s\S]*?)</script>')
    if (-not $m.Success) {
        Write-Error "[pre-commit] 设置页 index.html 缺少 <script> 块。"
        exit 1
    }
    $tmpJs = Join-Path $env:TEMP "tj_precommit_settings_ui.js"
    [IO.File]::WriteAllText($tmpJs, $m.Groups[1].Value, [Text.UTF8Encoding]::new($false))
    & node --check $tmpJs
    if ($LASTEXITCODE -ne 0) {
        Write-Error "[pre-commit] 设置页前端 JS 语法校验失败，已阻止本次提交。"
        exit 1
    }
}

if (-not $needEngineGate) {
    Write-Host "[pre-commit] 未涉及引擎核心代码，跳过引擎评测门禁。" -ForegroundColor DarkGray
    exit 0
}

Write-Host "[pre-commit] 1/5 运行全套核心单测与回归测试 (-j 1)..." -ForegroundColor Cyan
& cargo test --release -j 1 -p tj-core -p tj-lm -p tj-userdb -p tj-filter -p tj-session
if ($LASTEXITCODE -ne 0) {
    Write-Error "[pre-commit] 核心测试失败，已阻止本次提交。"
    exit 1
}

if ($needTsfGate) {
    Write-Host "[pre-commit] 检测到 tj-win-tsf 变更，运行 TSF DLL 构建与崩溃隔离测试..." -ForegroundColor Cyan
    & cargo build --release -j 1 -p tj-win-tsf
    if ($LASTEXITCODE -ne 0) {
        Write-Error "[pre-commit] tj-win-tsf 编译失败，已阻止本次提交。"
        exit 1
    }
    & cargo test --release -j 1 -p tj-win-tsf --test com_smoke
    if ($LASTEXITCODE -ne 0) {
        Write-Error "[pre-commit] TSF COM 冒烟或崩溃隔离测试失败，已阻止本次提交。"
        exit 1
    }
}

Write-Host "[pre-commit] 2/5 构建评测器 tj-eval (-j 1)..." -ForegroundColor Cyan
& cargo build --release -j 1 -p tj-eval
if ($LASTEXITCODE -ne 0) {
    Write-Error "[pre-commit] tj-eval 编译失败，已阻止本次提交。"
    exit 1
}

Write-Host "[pre-commit] 3/5 运行全量离线准确率与冷延迟红线门禁..." -ForegroundColor Cyan
& .\target\release\tj-eval.exe --compare-baseline .\data\eval_baseline.json
if ($LASTEXITCODE -ne 0) {
    Write-Error "[pre-commit] 离线评测门禁未通过（存在准确率退化、冷延迟超限或缺失语料），已阻止本次提交。"
    exit 1
}

Write-Host "[pre-commit] 4/5 运行真实逐键连打增量等价性与硬延迟红线门禁..." -ForegroundColor Cyan
& .\target\release\tj-eval.exe --gate-typing
if ($LASTEXITCODE -ne 0) {
    Write-Error "[pre-commit] 真实连打增量门禁未通过（存在等价差异或增量延迟超红线），已阻止本次提交。"
    exit 1
}

Write-Host "[pre-commit] 5/6 运行抗垃圾词红队硬门禁 (150 cases)..." -ForegroundColor Cyan
& .\target\release\tj-eval.exe --gate-cleanliness
if ($LASTEXITCODE -ne 0) {
    Write-Error "[pre-commit] 抗垃圾词红队门禁未通过（存在垃圾词或误伤回退），已阻止本次提交。"
    exit 1
}

Write-Host "[pre-commit] 6/6 运行中英混输与专名大小写专项门禁..." -ForegroundColor Cyan
& .\target\release\tj-eval.exe --gate-mixed
if ($LASTEXITCODE -ne 0) {
    Write-Error "[pre-commit] 中英混输专项门禁未通过（存在混输回归或纯中文误伤），已阻止本次提交。"
    exit 1
}

foreach ($gate in 'personal', 'interactive') {
    & .\target\release\tj-eval.exe "--gate-$gate"
    if ($LASTEXITCODE -ne 0) { throw "$gate gate failed" }
}

Write-Host "[pre-commit] 全部门禁通过，允许提交。" -ForegroundColor Green
exit 0
