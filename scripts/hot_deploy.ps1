<#
.SYNOPSIS
    桐家输入法本机热部署脚本（编译 release -> 优雅停服 -> 安全替换 -> 拉起服务 -> SHA256 与 PID 核验）。
.PARAMETER All
    同时编译并更新 tj_win_tsf.dll 与 tj-settings.exe（默认仅更新 tj-win-svc.exe）。
.PARAMETER SkipBuild
    跳过 cargo build，直接部署现有 target\release 产物。
#>
[CmdletBinding()]
param(
    [switch]$All,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $RepoRoot

if (-not $SkipBuild) {
    if ($All) {
        Write-Host '[build] Building tj-win-svc, tj-win-tsf, tj-settings (release, locked, offline)...' -ForegroundColor Cyan
        cargo build --release --locked --offline -p tj-win-svc --bin tj-win-svc -p tj-win-tsf -p tj-settings --bin tj-settings
    } else {
        Write-Host '[build] Building tj-win-svc (release, locked, offline)...' -ForegroundColor Cyan
        cargo build --release --locked --offline -p tj-win-svc --bin tj-win-svc
    }
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }
}

$distDir = Join-Path $RepoRoot 'dist'
if (-not (Test-Path $distDir)) {
    throw "dist directory not found: $distDir"
}

Write-Host '[deploy] Stopping running tj-win-svc...' -ForegroundColor Cyan
Get-Process -Name tj-win-svc -ErrorAction SilentlyContinue | Stop-Process -Force
if ($All) {
    Get-Process -Name tj-settings -ErrorAction SilentlyContinue | Stop-Process -Force
}
Start-Sleep -Milliseconds 600

Copy-Item -Force (Join-Path $RepoRoot 'target\release\tj-win-svc.exe') (Join-Path $distDir 'tj-win-svc.exe')

if ($All) {
    Copy-Item -Force (Join-Path $RepoRoot 'target\release\tj-settings.exe') (Join-Path $distDir 'tj-settings.exe')
    $dllSrc = Join-Path $RepoRoot 'target\release\tj_win_tsf.dll'
    $dllDst = Join-Path $distDir 'tj_win_tsf.dll'
    try {
        Copy-Item -Force $dllSrc $dllDst
    } catch {
        # 宿主进程占用旧 DLL 时走 rename-swap，绝不删除既有备份
        $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
        $oldPath = "$dllDst.old.$stamp"
        Write-Host "[deploy] tj_win_tsf.dll locked by host, rename-swapping to $oldPath" -ForegroundColor Yellow
        Move-Item -Force $dllDst $oldPath
        Copy-Item -Force $dllSrc $dllDst
    }
}

Write-Host '[deploy] Starting dist\tj-win-svc.exe...' -ForegroundColor Cyan
$svc = Start-Process -FilePath (Join-Path $distDir 'tj-win-svc.exe') -WorkingDirectory $distDir -WindowStyle Hidden -PassThru
Start-Sleep -Milliseconds 1200

$live = Get-Process -Id $svc.Id -ErrorAction SilentlyContinue
if (-not $live) {
    throw 'tj-win-svc.exe exited immediately after launch!'
}

function Assert-HashMatch([string]$Src, [string]$Dst) {
    $h1 = (Get-FileHash $Src -Algorithm SHA256).Hash
    $h2 = (Get-FileHash $Dst -Algorithm SHA256).Hash
    Write-Host ("  {0} : {1}" -f (Split-Path $Dst -Leaf), $h2)
    if ($h1 -ne $h2) {
        throw "SHA256 mismatch for $Dst ($h1 != $h2)"
    }
}

Write-Host "`n[verify] Live PID: $($live.Id)" -ForegroundColor Green
Assert-HashMatch (Join-Path $RepoRoot 'target\release\tj-win-svc.exe') (Join-Path $distDir 'tj-win-svc.exe')
if ($All) {
    Assert-HashMatch (Join-Path $RepoRoot 'target\release\tj_win_tsf.dll') (Join-Path $distDir 'tj_win_tsf.dll')
    Assert-HashMatch (Join-Path $RepoRoot 'target\release\tj-settings.exe') (Join-Path $distDir 'tj-settings.exe')
}
Write-Host '[verify] Hot deployment succeeded!' -ForegroundColor Green
