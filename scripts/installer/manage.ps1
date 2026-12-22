#requires -Version 5.1
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('Activate','StartUser','Rollback','Remove','Check','Preflight')][string]$Action,
    [switch]$Isolated
)
$ErrorActionPreference='Stop'
# Windows PowerShell can inherit PowerShell 7's module path from the launcher.
$env:PSModulePath = [IO.Path]::Combine($PSHOME,'Modules')
Import-Module Microsoft.PowerShell.Management,Microsoft.PowerShell.Utility -ErrorAction Stop
$versionDir = Split-Path -Parent $PSScriptRoot
$base = Split-Path -Parent $versionDir
$build = Split-Path -Leaf $PSScriptRoot
$pointer = Join-Path $base 'active.json'
$clsid = '{8A74C3E1-9B52-4F8A-A1D6-3E92C7B41058}'
$profile = '{B2E91D40-6C83-4A27-9F15-7D48E2A63C91}'
$tip = '0804:' + $clsid + $profile
$clsidKey = "HKLM:\Software\Classes\CLSID\$clsid\InprocServer32"
$tipKey = "HKLM:\Software\Microsoft\CTF\TIP\$clsid\LanguageProfile\0x00000804\$profile"
$runKey='HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$utf8 = [Text.UTF8Encoding]::new($false)
function Get-TongjiaVersionPath([string]$id) {
    if ($id -notmatch '^\d+\.\d+\.\d+(-(beta|rc)\.\d+)?-[a-f0-9]{12}$') { throw 'Invalid build identifier' }
    Join-Path $versionDir $id
}
function Read-TongjiaManifest([string]$id) {
    $dir=Get-TongjiaVersionPath $id
    $file=Join-Path $dir 'manifest.json'
    $hash=(Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
    $m=[IO.File]::ReadAllText($file) | ConvertFrom-Json
    if ($id -ne ($m.version+'-'+$hash.Substring(0,12))) { throw 'Manifest identifier mismatch' }
    $expected=@('tj-win-svc.exe','tj_win_tsf.dll','tj-settings.exe','onnxruntime.dll','manage.ps1','data/tongjia.tjdict','data/wanxiang-lts-zh-hans.gram')
    foreach ($key in $expected) {
        if (!$m.files.PSObject.Properties[$key]) { throw "Missing required file $key" }
    }
    foreach ($file in $m.files.PSObject.Properties) {
        if ($file.Name -notmatch '^[a-zA-Z0-9._/-]+$' -or $file.Name -match '(^/|\.\.)') {throw 'Bad manifest path'}
        $p=Join-Path $dir $file.Name
        if ((Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash -ne $file.Value) { throw "Invalid file $($file.Name)" }
    }
    foreach($bin in 'tj-win-svc.exe','tj_win_tsf.dll','tj-settings.exe','tj-win-ui.exe') {
        $v=(Get-Item -LiteralPath (Join-Path $dir $bin)).VersionInfo
        if ($v.ProductVersion -ne $m.version -or "$($v.FileMajorPart).$($v.FileMinorPart).$($v.FileBuildPart).$($v.FilePrivatePart)" -ne $m.numeric) {throw "Version mismatch $bin"}
    }
    return $m
}
function Set-TongjiaPointer([string]$active,[string]$previous) {
    $temp=Join-Path $base ("active-" + [guid]::NewGuid().ToString('N') + '.tmp')
    [IO.File]::WriteAllText($temp,(@{active=$active;previous=$previous} | ConvertTo-Json -Compress),$utf8)
    if ([IO.File]::Exists($pointer)) {[IO.File]::Replace($temp,$pointer,($pointer+'.previous'))}
    else {[IO.File]::Move($temp,$pointer)}
}
function Invoke-TongjiaPipe([string]$command) {
    $p=[IO.Pipes.NamedPipeClientStream]::new('.','TongjiaRustImeSvcV1',[IO.Pipes.PipeDirection]::InOut,[IO.Pipes.PipeOptions]::Asynchronous)
    try {
        $p.Connect(650)
        $bytes=$utf8.GetBytes((ConvertTo-Json -InputObject $command -Compress))
        $p.Write([BitConverter]::GetBytes([int]$bytes.Length),0,4)
        $p.Write($bytes,0,$bytes.Length)
        $p.Flush()
        $length=4
        foreach ($phase in 0,1) {
            $buf=New-Object byte[] $length
            $at=0
            while ($at -lt $length) {
                $op=$p.ReadAsync($buf,$at,$length-$at)
                if (!$op.Wait(2000) -or !$op.Result) {throw 'No reply from service'}
                $at+=$op.Result
            }
            if ($phase -eq 0) {
                $length=[BitConverter]::ToUInt32($buf,0)
                if ($length -lt 1 -or $length -gt 524288) {throw 'Invalid service response'}
            }
        }
        if (($utf8.GetString($buf)|ConvertFrom-Json).kind -ne 'Pong') {throw 'Service rejected request'}
    } finally {$p.Dispose()}
}
function Get-TongjiaService {
    Get-Process -Name 'tj-win-svc' -ErrorAction SilentlyContinue | Where-Object {$_.SessionId -eq [Diagnostics.Process]::GetCurrentProcess().SessionId}
}
function Stop-TongjiaVersion([string]$dir) {
    $process=@(Get-TongjiaService)
    if (!$process.Count) {return}
    if (!$dir -or $process.Count -ne 1 -or $process[0].Path -ne (Join-Path $dir 'tj-win-svc.exe')) {throw 'Another installation is active'}
    Invoke-TongjiaPipe 'Shutdown'
    if (!$process[0].WaitForExit(12000)) {throw 'Service did not exit'}
}
function Register-TongjiaVersion([string]$dir,[switch]$Remove) {
    $dll=Join-Path $dir 'tj_win_tsf.dll'
    $argsList=@('/s',('"'+$dll+'"'))
    if ($Remove) {$argsList=@('/u')+$argsList}
    $reg=Start-Process -FilePath "$env:SystemRoot\System32\regsvr32.exe" -ArgumentList $argsList -WindowStyle Hidden -PassThru -Wait
    if ($reg.ExitCode -ne 0) {throw 'TSF registration failed'}
    if (!$Remove -and (!(Test-Path -LiteralPath $tipKey) -or (Get-Item -LiteralPath $clsidKey).GetValue('') -ne $dll)) {throw 'TSF registration mismatch'}
}
function Set-TongjiaUser([string]$dir,[switch]$Remove) {
    $exe=Join-Path $dir 'tj-win-svc.exe'
    $langs=Get-WinUserLanguageList
    $zh=$langs|Where-Object {$_.LanguageTag -in 'zh-Hans-CN','zh-CN','zh-Hans'}|Select-Object -First 1
    if ($Remove) {
        if ($zh -and $zh.InputMethodTips.Contains($tip)) {
            [void]$zh.InputMethodTips.Remove($tip)
            Set-WinUserLanguageList $langs -Force
        }
        if ((Get-ItemPropertyValue -LiteralPath $runKey -Name TongjiaIME -ErrorAction SilentlyContinue) -eq ('"'+$exe+'"')) {
            Remove-ItemProperty -LiteralPath $runKey -Name TongjiaIME
        }
        return
    }
    if (!$zh) {throw 'Add Simplified Chinese to Windows before installation'}
    if (!(Get-TongjiaService)) {
        Start-Process -FilePath $exe -WorkingDirectory $dir -WindowStyle Hidden
    }
    $ok=$false
    for ($i=0;$i -lt 12;$i++) {
        Start-Sleep -Milliseconds 300
        try {
            Invoke-TongjiaPipe 'Ping'
            if ((Get-TongjiaService).Path -eq $exe) {$ok=$true;break}
        } catch {}
    }
    if (!$ok) {throw 'Service health check failed'}
    if (!$zh.InputMethodTips.Contains($tip)) {
        [void]$zh.InputMethodTips.Add($tip)
        Set-WinUserLanguageList $langs -Force
    }
    if (!(Test-Path -LiteralPath $runKey)) {New-Item -Path $runKey -Force | Out-Null}
    Set-ItemProperty -LiteralPath $runKey -Name TongjiaIME -Value ('"'+$exe+'"')
}
if ($Action -eq 'Check') {Read-TongjiaManifest $build |Select-Object version,numeric;return}
if (!$Isolated -and ($base -ne (Join-Path $env:ProgramFiles 'TongjiaIME') -or ![Environment]::Is64BitProcess)) {throw 'Unexpected installation path'}
$active=''
$previous=''
if (Test-Path -LiteralPath $pointer) {
    $state=[IO.File]::ReadAllText($pointer)|ConvertFrom-Json
    $active=[string]$state.active
    $previous=[string]$state.previous
}
$current=if ($active) {Get-TongjiaVersionPath $active} else {''}
if ($Action -eq 'Preflight') {
    if (!$Isolated) {
        $zh=Get-WinUserLanguageList | Where-Object {$_.LanguageTag -in 'zh-Hans-CN','zh-CN','zh-Hans'}
        if (!$zh) {throw 'Missing Simplified Chinese'}
        $runtime=@($env:ProgramFiles,[Environment]::GetEnvironmentVariable('ProgramFiles(x86)'),$env:LOCALAPPDATA) | Where-Object {
            $_ -and (Test-Path -Path (Join-Path $_ 'Microsoft\EdgeWebView\Application\*\msedgewebview2.exe'))
        }
        if (!$runtime) {throw 'Missing WebView2 Runtime'}
    }
    return
}
if ($Action -eq 'StartUser') {
    if (!$active) {throw 'Missing active installation'}
    if (!$Isolated) {Set-TongjiaUser $current}
    return
}
if (!$Isolated) {
    $principal=[Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {throw 'Administrator required'}
    if (Test-Path -LiteralPath $clsidKey) {
        $registered=(Get-Item -LiteralPath $clsidKey).GetValue('')
        if (!$current -or $registered -ne (Join-Path $current 'tj_win_tsf.dll')) {throw 'Different TSF installation detected'}
    }
}
if ($Action -eq 'Remove' -or ($Action -eq 'Rollback' -and !$previous)) {
    if (!$active) {return}
    if (!$Isolated) {
        Stop-TongjiaVersion $current
        Set-TongjiaUser $current -Remove
        Register-TongjiaVersion $current -Remove
    }
    [IO.File]::Delete($pointer)
    [IO.File]::Delete($pointer+'.previous')
    return
}
$target=if ($Action -eq 'Rollback') {$previous} else {$build}
$next=Get-TongjiaVersionPath $target
$manifest=Read-TongjiaManifest $target
if ($current -and $Action -eq 'Activate') {
    $old=[IO.File]::ReadAllText((Join-Path $current 'manifest.json'))|ConvertFrom-Json
    if ([version]$old.numeric -gt [version]$manifest.numeric) {throw 'Downgrade refused'}
    if ($target -eq $active) {return}
}
if (!$Isolated) {
    & "$env:SystemRoot\System32\icacls.exe" $next /grant '*S-1-15-2-1:(OI)(CI)(RX)' /T /Q | Out-Null
    if ($LASTEXITCODE) {throw 'Could not grant read access to app containers'}
    Stop-TongjiaVersion $current
}
try {
    if (!$Isolated) {Register-TongjiaVersion $next}
    Set-TongjiaPointer $target $active
} catch {
    if (!$Isolated) {
        if ($current) {Register-TongjiaVersion $current}
        else {Register-TongjiaVersion $next -Remove}
    }
    throw
}
