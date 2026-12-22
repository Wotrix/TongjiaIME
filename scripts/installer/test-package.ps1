#requires -Version 5.1
param([Parameter(Mandatory)][string]$Stage, [switch]$Hosts, [string]$UpgradeStage)
$ErrorActionPreference='Stop'
$base=(Resolve-Path -LiteralPath $Stage).Path
function Get-TongjiaDesktopState {
    $registered=Get-Item -LiteralPath $regkey -ErrorAction SilentlyContinue
    if ($registered) { $registered.GetValue('') }
    Get-ItemPropertyValue -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name TongjiaIME -ErrorAction SilentlyContinue
}
$test=Join-Path $base ("sandbox-"+[guid]::NewGuid().ToString('N'))
$regkey='HKLM:\Software\Classes\CLSID\{8A74C3E1-9B52-4F8A-A1D6-3E92C7B41058}\InprocServer32'
$before=(Get-TongjiaDesktopState | ConvertTo-Json -Compress)
function Install-TongjiaSandbox([string]$source, [string]$log, [string]$previous) {
    $meta=Get-Content -LiteralPath (Join-Path $source 'release.json') -Raw |ConvertFrom-Json
    if ($meta.file -notmatch '^TongjiaIME-(Keyboard-)?Setup-\d+\.\d+\.\d+(-(beta|rc)\.\d+)?-x64\.exe$'){throw 'Unexpected installer name'}
    $exe=Join-Path $source $meta.file
    if ((Get-FileHash -Algorithm SHA256 -LiteralPath $exe).Hash -ne $meta.sha256){throw 'Hash mismatch'}
    $proc=Start-Process -FilePath $exe -ArgumentList @('/CURRENTUSER','/ISOLATED=1','/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART',('/DIR="'+$test+'"'),('/LOG="'+$log+'"')) -PassThru -WindowStyle Hidden -Wait
    if((Get-TongjiaDesktopState | ConvertTo-Json -Compress) -ne $before){throw 'Unexpected registration change'}
    Write-Output "setup $($proc.ExitCode) path $test"
    if($proc.ExitCode -ne 0) {Get-Content -LiteralPath $log -Tail 20;throw "Setup failed ($($proc.ExitCode))"}
    $state=Get-Content -LiteralPath (Join-Path $test 'active.json') -Raw |ConvertFrom-Json
    $active=$state.active
    if ($state.previous -ne $previous) {throw 'Unexpected previous build'}
    if ($active -ne $meta.build) {throw 'Unexpected version'}
    $installed=Join-Path $test "versions\$active"
    $edition=if ($meta.file -like 'TongjiaIME-Keyboard-*') {'keyboard'} else {'full'}
    if ($meta.edition -and $meta.edition -ne $edition) {throw 'Unexpected installer edition'}
    python -X utf8 "$PSScriptRoot\package.py" --audit $installed --edition $edition
    if($LASTEXITCODE){throw 'Installed file audit failed'}
    if ($Hosts) {
        python -X utf8 "$PSScriptRoot\test-hosts.py" $installed --scratch $base
        if ($LASTEXITCODE) {throw 'Host test failed'}
    }
}
Install-TongjiaSandbox $base "$test.log" ''
try {
    if ($UpgradeStage) {
        $from=(Get-Content -LiteralPath (Join-Path $test 'active.json') -Raw |ConvertFrom-Json).active
        Install-TongjiaSandbox (Resolve-Path -LiteralPath $UpgradeStage).Path "$test-upgrade.log" $from
        if (!(Test-Path -LiteralPath (Join-Path $test "versions\$from\manifest.json"))) {throw 'Previous installation missing'}
        Write-Output 'Upgrade preserved previous version'
    }
} finally {
    $ErrorActionPreference='Stop'
    $dir=(Resolve-Path -LiteralPath $test).Path
    $root=(Resolve-Path -LiteralPath $base).Path
    if ((Split-Path -Parent $dir) -ne $root -or (Split-Path -Leaf $dir) -notmatch '^sandbox-[0-9a-f]{32}$' -or !(Test-Path -LiteralPath "$dir.log")) {throw 'Not an isolated test directory'}
    $record=Get-Content -LiteralPath "$dir.log" -Raw
    if (!$record.Contains('Administrative install mode: No') -or !$record.Contains('/ISOLATED=1') -or !$record.Contains($dir)) {throw 'Not an isolated installation'}
    $marker=Join-Path $base ('user-backup-test-'+[guid]::NewGuid().ToString('N'))
    $sample='{"words":[{"word":"测试","pinyin":"ce''shi"}]}'
    [IO.File]::WriteAllText($marker,$sample)
    $uninstaller=Join-Path $dir 'uninstall\unins000.exe'
    $logOut="$dir-uninstall.log"
    $proc=Start-Process -FilePath $uninstaller -ArgumentList @('/VERYSILENT','/NORESTART','/SUPPRESSMSGBOXES',('/LOG="'+$logOut+'"')) -Wait -PassThru -WindowStyle Hidden
    Start-Sleep -Milliseconds 800
    if ($proc.ExitCode -ne 0 -or (Test-Path -LiteralPath (Join-Path $dir 'active.json')) -or (Test-Path -LiteralPath (Join-Path $dir 'versions'))) {
        Get-Content -LiteralPath $logOut -Tail 14
        throw "Uninstall did not complete: $($proc.ExitCode)"
    }
    if((Get-TongjiaDesktopState | ConvertTo-Json -Compress) -ne $before){throw 'Unexpected registration change'}
    if([IO.File]::ReadAllText($marker) -cne $sample){throw 'External file changed'}
    Write-Output "Isolated uninstall passed, registration unchanged"
}
