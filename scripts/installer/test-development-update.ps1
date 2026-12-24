#requires -Version 5.1
# Exercise in-place update and rollback in a disposable dist, with no real service or registry calls.
param([Parameter(Mandatory)][string]$Stage)
$ErrorActionPreference='Stop'
$source=Join-Path $Stage 'payload'
$meta=Get-Content -LiteralPath (Join-Path $source 'manifest.json') -Raw | ConvertFrom-Json
. (Join-Path $PSScriptRoot 'manage.ps1') -Action LoadForTest -Isolated
$root=Join-Path $Stage ('sandbox-'+[guid]::NewGuid().ToString('N'))
$test=Join-Path $root 'dist'
[void][IO.Directory]::CreateDirectory($test)
function Stop-TongjiaVersion([string]$dir) {
    if ($dir -ne $test) {throw 'Unexpected service path'}
}
function Start-TongjiaDevelopmentService([string]$dir) {
    if ($dir -ne $test) {throw 'Unexpected service path'}
    if ($script:failStart) {
        $script:failStart=$false
        throw 'Simulated service start failure'
    }
}
foreach($name in $developmentFiles) {
    [IO.File]::WriteAllText((Join-Path $test $name),'previous')
}
[IO.File]::WriteAllText((Join-Path $test 'prefs.ini'),'sample')
$script:failStart=$true
try {
    Update-TongjiaDevelopmentFiles $test $source $meta
    throw 'Missing failure notification'
} catch {
    if ($_.Exception.Message -ne 'Simulated service start failure') {throw}
}
foreach ($name in $developmentFiles) {
    if ([IO.File]::ReadAllText((Join-Path $test $name)) -ne 'previous') {throw "Rollback failed $name"}
}
Update-TongjiaDevelopmentFiles $test $source $meta
foreach ($name in $developmentFiles) {
    if ((Get-FileHash -LiteralPath (Join-Path $test $name)).Hash -ne $meta.files.$name) {throw "Upgrade failed $name"}
}
if ([IO.File]::ReadAllText((Join-Path $test 'prefs.ini')) -ne 'sample') {throw 'Overwrote preferences'}
Write-Output 'Verified in-place update, service failure rollback and preservation of local files'
