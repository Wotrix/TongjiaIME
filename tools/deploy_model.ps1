<#
.SYNOPSIS
    Deploy nian.nrgm from training assets to runtime resource directory.

.DESCRIPTION
    Copies models/production/nian.nrgm to data/language/nian.nrgm.
    This establishes the release boundary between training artifacts and
    runtime resources.

    Usage:
        .\tools\deploy_model.ps1                    # default deploy
        .\tools\deploy_model.ps1 -Force             # overwrite without prompt
        .\tools\deploy_model.ps1 -Source <path>     # custom source
        .\tools\deploy_model.ps1 -Destination <path> # custom destination

.PARAMETER Source
    Path to the source .nrgm file. Default: models/production/nian.nrgm

.PARAMETER Destination
    Path to the destination .nrgm file. Default: data/language/nian.nrgm

.PARAMETER CopyReport
    Also copy the corresponding .report.json file.

.PARAMETER Force
    Overwrite existing destination without confirmation.

.EXAMPLE
    # Standard deploy
    .\tools\deploy_model.ps1

    # Deploy with report
    .\tools\deploy_model.ps1 -CopyReport

    # Deploy a custom experiment model
    .\tools\deploy_model.ps1 -Source models/experiments/nian-v2/nian.nrgm -Destination data/language/nian.nrgm -Force
#>

param(
    [string]$Source = "models/production/nian.nrgm",
    [string]$Destination = "data/language/nian.nrgm",
    [switch]$CopyReport,
    [switch]$Force
)

$ErrorActionPreference = "Stop"

function Get-ReportPath {
    param([string]$ModelPath)
    $dir = Split-Path -Parent $ModelPath
    $base = [System.IO.Path]::GetFileNameWithoutExtension($ModelPath)
    return Join-Path $dir "$base.nrgm.report.json"
}

# --- Resolve paths relative to workspace root ---
# Script lives in <root>/tools/, so workspace root is one level up.
$workspaceRoot = Split-Path -Parent $PSScriptRoot
$sourcePath = Join-Path $workspaceRoot $Source
$destPath = Join-Path $workspaceRoot $Destination

Write-Host "=== NianIME Model Deploy ===" -ForegroundColor Cyan
Write-Host "Source:      $sourcePath"
Write-Host "Destination: $destPath"
Write-Host ""

# --- Validate source ---
if (-not (Test-Path $sourcePath)) {
    Write-Error "Source not found: $sourcePath"
    exit 1
}

$sourceInfo = Get-Item $sourcePath
Write-Host "Source size: $($sourceInfo.Length) bytes"
Write-Host "Source modified: $($sourceInfo.LastWriteTime)"

# --- Confirm overwrite if destination exists ---
if (Test-Path $destPath) {
    $destInfo = Get-Item $destPath
    Write-Host ""
    Write-Host "Destination exists: $($destInfo.Length) bytes, modified $($destInfo.LastWriteTime)"

    if (-not $Force) {
        $response = Read-Host "Overwrite destination? [y/N]"
        if ($response -notmatch '^[yY]$') {
            Write-Host "Deploy cancelled."
            exit 0
        }
    }

    # Create backup
    $backupPath = "$destPath.backup"
    Copy-Item $destPath $backupPath -Force
    Write-Host "Backup created: $backupPath"
}

# --- Ensure destination directory exists ---
$destDir = Split-Path -Parent $destPath
if (-not (Test-Path $destDir)) {
    New-Item -ItemType Directory -Path $destDir -Force | Out-Null
    Write-Host "Created directory: $destDir"
}

# --- Copy model file ---
Write-Host ""
Write-Host "Copying model..."
Copy-Item $sourcePath $destPath -Force

# --- Verify copy ---
$destInfo = Get-Item $destPath
if ($destInfo.Length -ne $sourceInfo.Length) {
    Write-Error "Size mismatch after copy! Source: $($sourceInfo.Length), Dest: $($destInfo.Length)"
    exit 1
}

Write-Host "OK - Copied $($sourceInfo.Length) bytes"

# --- Optionally copy report ---
if ($CopyReport) {
    $reportSource = Get-ReportPath -ModelPath $sourcePath
    if (Test-Path $reportSource) {
        $reportDest = Get-ReportPath -ModelPath $destPath
        Copy-Item $reportSource $reportDest -Force
        $reportInfo = Get-Item $reportSource
        Write-Host "OK - Copied report $($reportInfo.Length) bytes -> $reportDest"
    } else {
        Write-Host "INFO - No report file found at $reportSource"
    }
}

# --- Summary ---
Write-Host ""
Write-Host "=== Deploy Complete ===" -ForegroundColor Green
Write-Host "Model deployed to: $destPath"
Write-Host ""
Write-Host "Runtime usage:"
Write-Host '  config.language_model_resource = "data/language/nian.nrgm";'
