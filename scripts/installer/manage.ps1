#requires -Version 5.1
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('Activate','StartUser','Rollback','Remove','Check','LoadForTest','UpdateDevelopment')][string]$Action,
    [switch]$MakeDefault,
    [ValidateSet('keep','full','xiaohe','xiaohe_yinxing','ziranma','microsoft','shoudao','zhineng_abc','pinyin_jiajia','wubi86','wubi98','wubi06','cangjie3','cangjie5','cangjie6')][string]$Scheme='keep',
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
$developmentFiles = @('tj-settings.exe','tj_win_tsf.dll','tj_ffi.dll','tj-win-ui.exe','tj-win-svc.exe')
function Read-TongjiaManifest([string]$id, [switch]$ProgramOnly) {
    $dir=Get-TongjiaVersionPath $id
    $file=Join-Path $dir 'manifest.json'
    $hash=(Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
    $m=[IO.File]::ReadAllText($file) | ConvertFrom-Json
    if ($id -ne ($m.version+'-'+$hash.Substring(0,12))) { throw 'Manifest identifier mismatch' }
    $expected=@('tj-win-svc.exe','tj_win_tsf.dll','tj-settings.exe','onnxruntime.dll','manage.ps1','data/tongjia.tjdict','data/wanxiang-lts-zh-hans.gram')
    foreach ($key in $expected) {
        if (!$m.files.PSObject.Properties[$key]) { throw "Missing required file $key" }
    }
    if ($ProgramOnly) {
        foreach ($name in $developmentFiles) {
            if (!$m.files.PSObject.Properties[$name]) { throw "Missing program file $name" }
        }
    }
    foreach ($file in $m.files.PSObject.Properties) {
        if ($ProgramOnly -and $file.Name -notin ($developmentFiles + 'manage.ps1')) {continue}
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
# Seed only a brand-new profile. Never replace existing settings, even if the
# original user's account differs from the one granting elevation.
function Initialize-TongjiaPreferences([string]$file) {
    if ($Scheme -in 'keep','full' -or [IO.File]::Exists($file)) {return}
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($file))
    $bytes=$utf8.GetBytes("shuangpin=$Scheme" + [Environment]::NewLine)
    $stream=[IO.File]::Open($file,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
    try {$stream.Write($bytes,0,$bytes.Length)} finally {$stream.Dispose()}
}
# Saved per user, independent of the elevated installation directory.
$installerKey = 'HKCU:\Software\TongjiaIME\Installer'
# Windows PowerShell 5.1 throws for a missing property of an existing key
# even with Get-ItemPropertyValue -ErrorAction SilentlyContinue.
function Get-TongjiaOptionalValue([string]$Path,[string]$Name) {
    $key = Get-Item -LiteralPath $Path -ErrorAction SilentlyContinue
    if ($null -eq $key) {return}
    try {return $key.GetValue($Name,$null,[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)}
    finally {$key.Dispose()}
}
function Get-TongjiaDefaultTip {
    $setting = Get-WinDefaultInputMethodOverride -ErrorAction Stop
    if (!$setting) {return ''}
    if (!$setting.InputMethodTip) {throw 'Unexpected default input method'}
    return [string]$setting.InputMethodTip
}
function Save-TongjiaDefault {
    $prior = Get-TongjiaDefaultTip
    if ($prior -eq $tip) {return}
    if (!$prior) {$prior = 'auto'}
    if (!(Test-Path -LiteralPath $installerKey)) {
        New-Item -Path $installerKey -Force | Out-Null
    }
    New-ItemProperty -LiteralPath $installerKey -Name PreviousTip -PropertyType String -Value $prior -Force | Out-Null
}
function Restore-TongjiaDefault($languages) {
    $prior = Get-TongjiaOptionalValue $installerKey 'PreviousTip'
    if (!$prior) {return}
    if ((Get-TongjiaDefaultTip) -eq $tip) {
        # A layout removed since installation must not be re-added.
        if ($prior -ne $tip -and $prior -in $languages.InputMethodTips) {
            Set-WinDefaultInputMethodOverride -InputTip $prior -ErrorAction Stop
        } else {
            Set-WinDefaultInputMethodOverride -ErrorAction Stop
        }
    }
    Remove-ItemProperty -LiteralPath $installerKey -Name PreviousTip
}
function Remove-TongjiaLegacyStartup {
    # The optional legacy value is absent on a clean machine.
    $prior = Get-TongjiaOptionalValue $runKey 'TongjiaIME'
    $prefix = [regex]::Escape('"' + $versionDir + '\')
    if ($prior -and $prior -match ('^' + $prefix + '\d+\.\d+\.\d+(-(beta|rc)\.\d+)?-[a-f0-9]{12}\\tj-win-svc\.exe"$')) {
        Remove-ItemProperty -LiteralPath $runKey -Name TongjiaIME
    }
}
function Clear-TongjiaLegacyStartup {
    # An optional migration must not undo registration or block rollback.
    try {Remove-TongjiaLegacyStartup} catch {Write-Warning 'Legacy startup cleanup skipped'}
}
function Set-TongjiaUser([string]$dir,[switch]$Remove) {
    $exe=Join-Path $dir 'tj-win-svc.exe'
    $script:failureCode=41
    $langs=Get-WinUserLanguageList
    $zh=$langs|Where-Object {$_.LanguageTag -in 'zh-Hans-CN','zh-CN','zh-Hans'}|Select-Object -First 1
    if ($Remove) {
        Restore-TongjiaDefault $langs
        if ($zh -and $zh.InputMethodTips.Contains($tip)) {
            [void]$zh.InputMethodTips.Remove($tip)
            Set-WinUserLanguageList $langs -Force
        }
        Clear-TongjiaLegacyStartup
        return
    }
    if (!$zh) {throw 'Add Simplified Chinese to Windows before installation'}
    $script:failureCode=42
    Initialize-TongjiaPreferences (Join-Path $env:APPDATA 'Tongjia\prefs.ini')
    $script:failureCode=43
    if (!(Get-TongjiaService)) {
        Start-Process -FilePath $exe -WorkingDirectory $dir -WindowStyle Hidden
    }
    $script:failureCode=44
    $ok=$false
    $clock=[Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt 30) {
        Start-Sleep -Milliseconds 300
        try {
            Invoke-TongjiaPipe 'Ping'
            if ((Get-TongjiaService).Path -eq $exe) {$ok=$true;break}
        } catch {}
    }
    if (!$ok) {throw 'Service health check failed'}
    $script:failureCode=45
    # Only the original user's first installation may change the override.
    $canSelect = $MakeDefault
    if ($canSelect) {
        try {Save-TongjiaDefault} catch {$canSelect = $false}
    }
    if (!$zh.InputMethodTips.Contains($tip)) {
        [void]$zh.InputMethodTips.Add($tip)
        Set-WinUserLanguageList $langs -Force
    }
    Clear-TongjiaLegacyStartup
    if ($canSelect) {
        try {
            Set-WinDefaultInputMethodOverride -InputTip $tip -ErrorAction Stop
            $canSelect = (Get-TongjiaDefaultTip) -eq $tip
        } catch {$canSelect = $false}
    }
    if ($MakeDefault -and !$canSelect) {exit 21}
}
# A registered development directory has no Inno installation or uninstall state.
# Only replace the shipped executables. Local dictionaries and model files stay put.
function Start-TongjiaDevelopmentService([string]$dir) {
    $exe=Join-Path $dir 'tj-win-svc.exe'
    if (!(Get-TongjiaService)) {
        Start-Process -FilePath $exe -WorkingDirectory $dir -WindowStyle Hidden
    }
    $clock=[Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt 20) {
        Start-Sleep -Milliseconds 250
        try {
            Invoke-TongjiaPipe 'Ping'
            if ((Get-TongjiaService).Path -eq $exe) {return}
        } catch {}
    }
    throw 'Updated service did not start'
}

function Update-TongjiaDevelopmentFiles([string]$dir, [string]$source, $manifest) {
    if (![IO.Path]::IsPathRooted($dir) -or (Split-Path -Leaf $dir) -ne 'dist' -or
        ((Get-Item -LiteralPath $dir).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Invalid development folder'
    }
    $work=Join-Path $dir ('.update-'+[guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($work)
    $changed=@()
    $stopped=$false
    try {
        foreach ($file in $developmentFiles) {
            $dest=Join-Path $dir $file
            if ((Get-Item -LiteralPath $dest).Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw "Linked file $file"
            }
            $new=Join-Path $work $file
            [IO.File]::Copy((Join-Path $source $file),$new)
            if ((Get-FileHash -LiteralPath $new -Algorithm SHA256).Hash -ne $manifest.files.$file) {
                throw "Invalid update file $file"
            }
        }
        Stop-TongjiaVersion $dir
        $stopped=$true
        foreach ($file in $developmentFiles) {
            $dest=Join-Path $dir $file
            [IO.File]::Move($dest,(Join-Path $work "$file.previous"))
            $changed+=$file
            [IO.File]::Move((Join-Path $work $file),$dest)
        }
        Start-TongjiaDevelopmentService $dir
    } catch {
        if ($stopped) {
            Stop-TongjiaVersion $dir
            [array]::Reverse($changed)
            foreach ($file in $changed) {
                $dest=Join-Path $dir $file
                if ([IO.File]::Exists($dest)) {[IO.File]::Move($dest,(Join-Path $work $file))}
                [IO.File]::Move((Join-Path $work "$file.previous"),$dest)
            }
            Start-TongjiaDevelopmentService $dir
        }
        throw
    } finally {
        foreach ($file in $developmentFiles) {
            try {[IO.File]::Delete((Join-Path $work $file))} catch {}
        }
        try {[IO.Directory]::Delete($work)} catch {}
    }
    # Keep the previous binaries while processes still hold them open.
    foreach ($file in $developmentFiles) {
        try {[IO.File]::Delete((Join-Path $work "$file.previous"))} catch {}
    }
    try {[IO.Directory]::Delete($work)} catch {}
}

if ($Action -eq 'UpdateDevelopment') {
    $manifest=Read-TongjiaManifest $build -ProgramOnly
    if ($Isolated) {Write-Output "Isolated development verification passed";return}
    $principal=[Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {throw 'Run Settings without elevation'}
    $dll=(Get-Item -LiteralPath $clsidKey).GetValue('')
    if (!$dll -or (Split-Path -Leaf $dll) -ne 'tj_win_tsf.dll') {throw 'No development registration'}
    $dir=Split-Path -Parent $dll
    $currentExe=Get-Item -LiteralPath (Join-Path $dir 'tj-settings.exe')
    $prior=$currentExe.VersionInfo
    $oldVersion=[version]"$($prior.FileMajorPart).$($prior.FileMinorPart).$($prior.FileBuildPart).$($prior.FilePrivatePart)"
    if ([version]$manifest.numeric -le $oldVersion) {throw 'Expected newer program files'}
    Update-TongjiaDevelopmentFiles $dir $PSScriptRoot $manifest
    return
}
if ($Action -eq 'LoadForTest') {
    if (!$Isolated) {throw 'Only available in isolated tests'}
    return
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
if ($Action -eq 'StartUser') {
    if (!$active) {throw 'Missing active installation'}
    if ($Isolated) {
        if ((Split-Path -Leaf $base) -notlike 'sandbox-*') {throw 'Not an installer sandbox'}
        Initialize-TongjiaPreferences (Join-Path $base 'sandbox-prefs.ini')
    } else {
        $script:failureCode=40
        try {Set-TongjiaUser $current} catch {exit $script:failureCode}
    }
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
    if ($Isolated -and (Split-Path -Leaf $base) -like 'sandbox-*') {
        [IO.File]::Delete((Join-Path $base 'sandbox-prefs.ini'))
    }
    [IO.File]::Delete($pointer)
    [IO.File]::Delete($pointer+'.previous')
    return
}
$target=if ($Action -eq 'Rollback') {$previous} else {$build}
$next=Get-TongjiaVersionPath $target
$manifest=Read-TongjiaManifest $target
if ($current -and $Action -eq 'Activate') {
    $oldPath=Join-Path $current 'manifest.json'
    if ([IO.File]::Exists($oldPath)) {
        $old=[IO.File]::ReadAllText($oldPath)|ConvertFrom-Json
        if ([version]$old.numeric -gt [version]$manifest.numeric) {throw 'Downgrade refused'}
        if ($target -eq $active) {return}
    } elseif (!$previous -and ![IO.File]::Exists((Join-Path $current 'tj_win_tsf.dll')) -and
              ![IO.File]::Exists((Join-Path $current 'tj-win-svc.exe')) -and
              $active.StartsWith($manifest.version+'-')) {
        # Leftover metadata after an interrupted first install of this release.
        # No binaries to restore. Never call code from the abandoned directory.
        $current=''
        $active=''
    } else {throw 'Cannot verify previous version'}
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
