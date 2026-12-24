#requires -Version 5.1
param([Parameter(Mandatory)][string]$Stage)
$ErrorActionPreference='Stop'
$base=Join-Path $Stage ('lifecycle-'+[guid]::NewGuid().ToString('N'))
$payload=Join-Path $Stage 'payload'
$manifest=Join-Path $payload 'manifest.json'
$meta=[IO.File]::ReadAllText($manifest)|ConvertFrom-Json
$id=$meta.version+'-'+(Get-FileHash -LiteralPath $manifest).Hash.Substring(0,12).ToLowerInvariant()
$dir=Join-Path $base "versions\$id"
New-Item -ItemType Directory -Path $dir -Force | Out-Null
Copy-Item -LiteralPath (Get-ChildItem -LiteralPath $payload).FullName -Destination $dir -Recurse
function Invoke-LocalManager([string]$folder,[string]$action,[switch]$ExpectFailure) {
    $scriptPath=Join-Path $folder 'manage.ps1'
    # Windows PowerShell 5.1 treats redirected stderr as a terminating error
    # with Stop, even for the intentionally rejected damaged manifest.
    $priorPreference=$ErrorActionPreference
    try {
        $ErrorActionPreference='Continue'
        & "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -NonInteractive -NoProfile -ExecutionPolicy RemoteSigned -File $scriptPath -Action $action -Isolated *> (Join-Path $base 'last.log')
        $code=$LASTEXITCODE
    } finally {$ErrorActionPreference=$priorPreference}
    if (($code -ne 0) -ne $ExpectFailure.IsPresent) {
        Get-Content -LiteralPath (Join-Path $base 'last.log') -Tail 12
        throw "Unexpected result for $action"
    }
}
$pointer=Join-Path $base 'active.json'
function Assert-Active([string]$id) {
    if ((Get-Content -LiteralPath $pointer -Raw|ConvertFrom-Json).active -ne $id) {throw "Expected active $id"}
}
Invoke-LocalManager $dir Activate
Assert-Active $id
Invoke-LocalManager $dir Activate
Assert-Active $id
Write-Output 'Fresh install / repair OK'
$extra='test rebuild'
$doc=Join-Path $dir 'NOTICE.md'
# Simulate a rebuilt package, use copies so the payload cannot change.
$buf=[IO.File]::ReadAllBytes($doc)
$extended=[Text.Encoding]::UTF8.GetBytes([Text.Encoding]::UTF8.GetString($buf)+$extra)
$sha=[Security.Cryptography.SHA256]::Create()
$meta.files.'NOTICE.md'=([BitConverter]::ToString($sha.ComputeHash($extended))).Replace('-','').ToLowerInvariant()
$newJson=$meta|ConvertTo-Json -Depth 5 -Compress
$next=$meta.version+'-'+([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($newJson)))).Replace('-','').Substring(0,12).ToLowerInvariant()
$other=Join-Path $base "versions\$next"
Copy-Item -LiteralPath $dir -Destination $other -Recurse
[IO.File]::WriteAllText((Join-Path $other 'manifest.json'),$newJson,[Text.UTF8Encoding]::new($false))
Invoke-LocalManager $other Activate -ExpectFailure
Assert-Active $id
Write-Output 'Rejected damaged payload, kept active version'
[IO.File]::WriteAllBytes((Join-Path $other 'NOTICE.md'),$extended)
Invoke-LocalManager $other Activate
Assert-Active $next
Invoke-LocalManager $other Rollback
Assert-Active $id
# Simulate an installed newer release and verify downgrade protection.
$oldManifest=Join-Path $dir 'manifest.json'
$original=[IO.File]::ReadAllBytes($oldManifest)
$higher=[IO.File]::ReadAllText($oldManifest)|ConvertFrom-Json
$higher.numeric='65535.0.0.0'
try {
    [IO.File]::WriteAllText($oldManifest,($higher|ConvertTo-Json -Depth 5),[Text.UTF8Encoding]::new($false))
    Invoke-LocalManager $other Activate -ExpectFailure
    if (!(Select-String -Path (Join-Path $base 'last.log') -Pattern 'Downgrade refused' -Quiet)) {throw 'Unexpected activation failure'}
    Assert-Active $id
} finally {
    [IO.File]::WriteAllBytes($oldManifest,$original)
}
Write-Output 'Simulated downgrade refused'
Invoke-LocalManager $other Remove
if (Test-Path -LiteralPath $pointer) {throw 'Active pointer survived uninstall'}
Write-Output 'Side-by-side rebuild / rollback / remove OK'
