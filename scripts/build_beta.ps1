#requires -Version 5.1
# Build from pre-fetched dependencies and models. The only installation is isolated.
[CmdletBinding()]
param(
    [switch]$Hosts,
    [switch]$FastExtract,
    [switch]$OfflineWebView2,
    [switch]$Online,
    [ValidateRange(1,32)][int]$Jobs=2,
    [ValidateSet('full','keyboard')][string]$Edition='keyboard'
)
if ($Online -and $OfflineWebView2) {throw 'Choose either online or offline WebView2 setup'}
if ($Online) {$Edition='full'}
$Edition=$Edition.ToLowerInvariant()
$ErrorActionPreference='Stop'
$vars='CARGO_TARGET_DIR','CARGO_NET_OFFLINE','CARGO_ENCODED_RUSTFLAGS','RUST_TEST_THREADS'
$original=@{}
foreach ($key in $vars) { $original[$key]=[Environment]::GetEnvironmentVariable($key) }
function Assert-TongjiaExit([string]$step) {
    if ($LASTEXITCODE -ne 0) {throw "$step failed ($LASTEXITCODE)"}
}
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $root=(Resolve-Path '.').Path
    $env:CARGO_NET_OFFLINE='true'
    $env:RUST_TEST_THREADS='1'
    $map=@("--remap-path-prefix=$root=/tongjia","--remap-path-prefix=$env:USERPROFILE=/home/builder")
    if($env:CARGO_HOME){$map+="--remap-path-prefix=$env:CARGO_HOME=/cargo"}
    if($env:RUSTUP_HOME){$map+="--remap-path-prefix=$env:RUSTUP_HOME=/rustup"}
    $env:CARGO_ENCODED_RUSTFLAGS=$map -join [char]31
    $env:CARGO_TARGET_DIR=Join-Path $root 'target\beta-build'

    python -X utf8 scripts/installer/test-audit.py
    Assert-TongjiaExit 'Package privacy and version checks'
    & "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -NonInteractive -NoProfile -ExecutionPolicy RemoteSigned -File .\scripts\installer\test-clean-user.ps1
    Assert-TongjiaExit 'Clean user registry regression'
    & "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -NonInteractive -NoProfile -ExecutionPolicy RemoteSigned -File .\scripts\installer\test-default.ps1
    Assert-TongjiaExit 'Default input policy checks'
    cargo build --locked --offline --release -j $Jobs -p tj-win-tsf -p tj-win-svc -p tj-settings -p tj-ffi -p tj-win-ui -p tj-eval
    Assert-TongjiaExit 'Build'
    cargo build --locked --offline --release -j $Jobs -p tj-eval --example rank_probe
    Assert-TongjiaExit 'Ranking probe'
    cargo test --locked --offline --release -j $Jobs --no-fail-fast -p tj-ipc -p tj-settings -p tj-userdb -p tj-session -p tj-win-svc -p tj-win-tsf -p tj-filter -p tj-decoder -p tj-reranker
    Assert-TongjiaExit 'Tests'
    $probe=Join-Path $env:CARGO_TARGET_DIR 'release\examples\rank_probe.exe'
    python -X utf8 scripts/ranking_stress.py --probe $probe --suite target/beta-build/suite.tsv --check
    Assert-TongjiaExit 'Ranking'
    python -X utf8 scripts/check_quality.py --probe $probe --check --contexts
    Assert-TongjiaExit 'Top-five and compact candidate quality'
    python -X utf8 scripts/check_quality.py --probe $probe --plain --check
    Assert-TongjiaExit 'Top-five and compact candidate quality without neural scoring'
    python -X utf8 scripts/ranking_stress.py --probe $probe --validation --suite target/beta-build/validation.tsv
    Assert-TongjiaExit 'Validation'
    & $probe data/eval/context_ranking.tsv target/beta-build/context.jsonl data/neural full
    Assert-TongjiaExit 'Context ranking'
    $cases=@(Get-Content -Encoding UTF8 target/beta-build/context.jsonl | ConvertFrom-Json)
    if ($cases.Count -lt 144 -or @($cases | Where-Object rank -ne 1).Count) {throw 'Context ranking regression'}
    & .\scripts\package_dist.ps1 -CheckOnly -SkipBuild
    $staged=@(python -X utf8 scripts/installer/package.py --edition $Edition)
    Assert-TongjiaExit 'Payload audit'
    $base=$staged[-1]
    $staged
    & .\scripts\installer\test-lifecycle.ps1 -Stage $base
    $compileArgs=@('--compile',$base,'--edition',$Edition)
    if ($FastExtract) {$compileArgs+='--fast'}
    if ($Online) {$compileArgs+='--online'}
    if ($OfflineWebView2) {$compileArgs+='--offline-webview2'}
    python -X utf8 scripts/installer/package.py @compileArgs
    Assert-TongjiaExit 'Installer compilation'
    & .\scripts\installer\test-package.ps1 -Stage $base -Hosts:$Hosts
    if ($Edition -eq 'full') {
        foreach ($choice in 'keyboard','voice','full') {
            & .\scripts\installer\test-package.ps1 -Stage $base -Selection $choice
        }
    }
    Write-Output "Verified installer in $base"
} finally {
    foreach ($key in $vars) { [Environment]::SetEnvironmentVariable($key,$original[$key]) }
    Pop-Location
}
