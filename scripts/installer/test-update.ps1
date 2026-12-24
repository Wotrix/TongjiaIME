#requires -Version 5.1
# Run the real Settings launcher against an isolated, previously installed build.
param([Parameter(Mandatory)][string]$PreviousStage, [Parameter(Mandatory)][string]$Stage)
$ErrorActionPreference='Stop'
$base=(Resolve-Path -LiteralPath $Stage).Path
$prior=(Resolve-Path -LiteralPath $PreviousStage).Path
$test=Join-Path $base ('sandbox-'+[guid]::NewGuid().ToString('N'))
$log="$test.log"
$meta=Get-Content -LiteralPath (Join-Path $prior 'release.json') -Encoding utf8 -Raw | ConvertFrom-Json
$setup=Join-Path $prior $meta.file
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $setup).Hash -ne $meta.sha256) {throw 'Unexpected old installer'}
$opts=@('/CURRENTUSER','/ISOLATED=1','/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART',
        '/TASKS=desktop','/SCHEME=xiaohe',('/DIR="'+$test+'"'),('/LOG="'+$log+'"'))
$proc=Start-Process -FilePath $setup -ArgumentList $opts -WindowStyle Hidden -Wait -PassThru
if ($proc.ExitCode) {throw "Isolated setup failed, see $log"}
$record=Get-Content -LiteralPath $log -Raw
if (!$record.Contains('Administrative install mode: No') -or !$record.Contains('/ISOLATED=1') -or !$record.Contains($test)) {
    throw 'Expected isolated user installation'
}
$oldStage=$env:TJ_UPGRADE_STAGE
$oldSandbox=$env:TJ_UPGRADE_SANDBOX
try {
    $env:TJ_UPGRADE_STAGE=$base
    $env:TJ_UPGRADE_SANDBOX=$test
    Push-Location (Join-Path $PSScriptRoot '..\..')
    try {
        cargo test --locked --offline -p tj-settings updates::tests::isolated_installer_handoff -- --ignored --exact
        if ($LASTEXITCODE) {throw 'Settings handoff failed'}
    } finally {Pop-Location}
    $state=Get-Content -LiteralPath (Join-Path $test 'active.json') -Raw | ConvertFrom-Json
    $expected=Get-Content -LiteralPath (Join-Path $base 'release.json') -Raw | ConvertFrom-Json
    if ($state.previous -ne $meta.profiles.keyboard.build -or $state.active -ne $expected.profiles.keyboard.build) {
        throw 'Unexpected installed version'
    }
    $prefs=Get-Content -LiteralPath (Join-Path $test 'sandbox-prefs.ini') -Raw
    if ($prefs.Trim() -ne 'shuangpin=xiaohe') {throw 'Preferences changed'}
    $installed=Join-Path $test ("versions\"+$state.active)
    python -X utf8 "$PSScriptRoot\package.py" --audit $installed --edition keyboard --profile keyboard
    if ($LASTEXITCODE) {throw 'Updated files did not pass verification'}
    $trace=Get-Content -LiteralPath (Join-Path $base 'handoff.log') -Raw
    if (!$trace.Contains('models=keyboard default=0') -or $trace.Contains(' -MakeDefault')) {throw 'Profile reset'}
    Write-Output "Verified update $($state.previous) -> $($state.active)"
} finally {
    $env:TJ_UPGRADE_STAGE=$oldStage
    $env:TJ_UPGRADE_SANDBOX=$oldSandbox
    $uninstaller=Join-Path $test 'uninstall\unins000.exe'
    $logOut="$test-uninstall.log"
    $un=Start-Process -FilePath $uninstaller -ArgumentList @('/VERYSILENT','/NORESTART','/SUPPRESSMSGBOXES',('/LOG="'+$logOut+'"')) -Wait -PassThru -WindowStyle Hidden
    if ($un.ExitCode -or (Test-Path -LiteralPath (Join-Path $test 'active.json'))) {
        Get-Content -LiteralPath $logOut -Tail 10
        throw "Isolated uninstall failed ($($un.ExitCode))"
    }
    Write-Output 'Isolated uninstall passed'
}
