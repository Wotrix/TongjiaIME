<#
.SYNOPSIS
    桐家输入法一键全量门禁与核心单测验收脚本（串行执行，避免 CPU 争抢干扰 P95 延迟）。
.PARAMETER SkipTests
    跳过 6 大核心 crate 单元测试，仅跑 10 大评测门禁。
.PARAMETER SkipStress
    跳过 10,040 条 ranking_stress 压测（用于快速迭代）。
.PARAMETER IncludeBench
    额外执行 TYPO_R2_1566 与 JP_134 专项基准（若 target/goal-bench 下存在对应 TSV）。
#>
[CmdletBinding()]
param(
    [switch]$SkipTests,
    [switch]$SkipStress,
    [switch]$IncludeBench
)

$ErrorActionPreference = 'Stop'
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $RepoRoot

$env:TJ_DATA_DIR = (Resolve-Path (Join-Path $RepoRoot 'data')).Path
$env:ORT_DYLIB_PATH = (Resolve-Path (Join-Path $RepoRoot 'data\neural\onnxruntime.dll')).Path

$results = [System.Collections.Generic.List[object]]::new()

function Invoke-Gate {
    param(
        [string]$Name,
        [scriptblock]$Action
    )
    Write-Host "`n=== [$Name] ===" -ForegroundColor Cyan
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $ok = $true
    try {
        & $Action
        if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) {
            $ok = $false
        }
    } catch {
        $ok = $false
        Write-Host $_ -ForegroundColor Red
    }
    $sw.Stop()
    $status = if ($ok) { 'PASS' } else { 'FAIL' }
    $color = if ($ok) { 'Green' } else { 'Red' }
    Write-Host ("--> [{0}] {1} ({2:N1}s)" -f $Name, $status, $sw.Elapsed.TotalSeconds) -ForegroundColor $color
    $results.Add([PSCustomObject]@{ Gate = $Name; Status = $status; Seconds = [math]::Round($sw.Elapsed.TotalSeconds, 1) })
}

# 0. 确保最新评测二进制已编译
Invoke-Gate 'build-eval' {
    cargo build --release --locked --offline -p tj-eval --bin tj-eval --example rank_probe
}

$evalExe = Join-Path $RepoRoot 'target\release\tj-eval.exe'
$probeExe = Join-Path $RepoRoot 'target\release\examples\rank_probe.exe'

# 1. tj-eval 6 大发版门禁（延迟敏感项最先串行执行）
Invoke-Gate 'gate-typing'       { & $evalExe --gate-typing }
Invoke-Gate 'compare-baseline'  { & $evalExe --compare-baseline (Join-Path $RepoRoot 'data\eval_baseline.json') }
Invoke-Gate 'gate-cleanliness'  { & $evalExe --gate-cleanliness }
Invoke-Gate 'gate-mixed'        { & $evalExe --gate-mixed }
Invoke-Gate 'gate-personal'     { & $evalExe --gate-personal }
Invoke-Gate 'gate-interactive'  { & $evalExe --gate-interactive }

# 2. 质量与上下文专项门禁
Invoke-Gate 'check-quality-nn'    { python -X utf8 scripts/check_quality.py --probe $probeExe --check --contexts }
Invoke-Gate 'check-quality-plain' { python -X utf8 scripts/check_quality.py --probe $probeExe --plain --check }
Invoke-Gate 'context-ranking-144' {
    $tmpOut = Join-Path $RepoRoot 'target\verify_ctx144.jsonl'
    & $probeExe (Join-Path $RepoRoot 'data\eval\context_ranking.tsv') $tmpOut (Join-Path $RepoRoot 'data\neural') full
    if ($LASTEXITCODE -ne 0) { return }
    python -X utf8 -c "import json, sys; rows=[json.loads(l) for l in open(r'$tmpOut', encoding='utf-8')]; ok=sum(1 for r in rows if r['rank']==1); print(f'context_ranking: {ok}/{len(rows)} ({ok/len(rows)*100:.2f}%)'); sys.exit(0 if ok==len(rows) else 1)"
    Remove-Item -Force -ErrorAction SilentlyContinue $tmpOut
}

# 3. 10,040 条压力回归
if (-not $SkipStress) {
    Invoke-Gate 'ranking-stress-10040' { python -X utf8 scripts/ranking_stress.py --probe $probeExe --check }
}

# 4. 6 大核心 crate 单元测试
if (-not $SkipTests) {
    Invoke-Gate 'core-unit-tests' {
        cargo test --release --locked --offline -p tj-lm -p tj-decoder -p tj-ranker -p tj-filter -p tj-session -p tj-win-svc -- --test-threads=4
    }
}

# 5. 可选专项基准对照
if ($IncludeBench) {
    $r2Tsv = Join-Path $RepoRoot 'target\goal-bench\before_r2.tsv'
    $jpTsv = Join-Path $RepoRoot 'target\goal-bench\before_jp134.tsv'
    if (Test-Path $r2Tsv) {
        Invoke-Gate 'bench-typo-r2-1566' {
            $out = Join-Path $RepoRoot 'target\verify_r2.jsonl'
            & $probeExe $r2Tsv $out (Join-Path $RepoRoot 'data\neural') full
            if ($LASTEXITCODE -ne 0) { return }
            python -X utf8 -c "import json; rows=[json.loads(l) for l in open(r'$out', encoding='utf-8')]; t1=sum(1 for r in rows if r['rank']==1); ms=sum(1 for r in rows if r['rank'] is None); print(f'TYPO_R2_1566: Top1={t1}/{len(rows)} ({t1/len(rows)*100:.2f}%), Miss={ms}')"
            Remove-Item -Force -ErrorAction SilentlyContinue $out
        }
    }
    if (Test-Path $jpTsv) {
        Invoke-Gate 'bench-jp-134' {
            $out = Join-Path $RepoRoot 'target\verify_jp134.jsonl'
            & $probeExe $jpTsv $out (Join-Path $RepoRoot 'data\neural') full
            if ($LASTEXITCODE -ne 0) { return }
            python -X utf8 -c "import json; rows=[json.loads(l) for l in open(r'$out', encoding='utf-8')]; t1=sum(1 for r in rows if r['rank']==1); print(f'JP_134: Top1={t1}/{len(rows)} ({t1/len(rows)*100:.2f}%)')"
            Remove-Item -Force -ErrorAction SilentlyContinue $out
        }
    }
}

Write-Host "`n================ GATE SUMMARY ================" -ForegroundColor Yellow
$results | Format-Table -AutoSize
$failed = ($results | Where-Object { $_.Status -ne 'PASS' }).Count
if ($failed -gt 0) {
    Write-Host "FAILED gates: $failed" -ForegroundColor Red
    exit 1
}
Write-Host "ALL GATES PASSED!" -ForegroundColor Green
exit 0
