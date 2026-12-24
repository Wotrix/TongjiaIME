#requires -Version 5.1
# Run under Windows PowerShell in a separate process. All Windows writes are mocked.
$ErrorActionPreference='Stop'
. "$PSScriptRoot\manage.ps1" -Action LoadForTest -Isolated
$fake = @{tip=''; values=@{}; changes=0}
$old='0409:00000409'
$other='040c:0000040c'
$zh=[pscustomobject]@{LanguageTag='zh-CN';InputMethodTips=[Collections.Generic.List[string]]::new()}
$en=[pscustomobject]@{LanguageTag='en-US';InputMethodTips=@($old)}
$folder=Join-Path $versionDir '1.0.1-beta.1-1234567890ab'
function Get-WinUserLanguageList {return $zh,$en}
function Set-WinUserLanguageList($List,[switch]$Force) {if (!$Force) {throw 'Unexpected prompt'}}
function Get-WinDefaultInputMethodOverride {if ($fake.tip) {[pscustomobject]@{InputMethodTip=$fake.tip}}}
function Set-WinDefaultInputMethodOverride([string]$InputTip) {
    $fake.tip=$InputTip
    $fake.changes++
}
function Get-TongjiaService {[pscustomobject]@{Path=(Join-Path $folder 'tj-win-svc.exe')}}
function Start-Process {throw 'Unexpected process launch'}
function Start-Sleep {}
function Invoke-TongjiaPipe {}
function Initialize-TongjiaPreferences {}
function Test-Path {return $true}
function New-Item {throw 'Unexpected registry key creation'}
function New-ItemProperty($LiteralPath,$Name,$PropertyType,$Value,[switch]$Force) {
    if ($LiteralPath -ne $installerKey -or $Name -ne 'PreviousTip') {throw 'Unexpected preference write'}
    $fake.values[$Name]=$Value
}
function Get-TongjiaOptionalValue($Path,$Name) {return $fake.values[$Name]}
function Remove-ItemProperty($LiteralPath,$Name) {$fake.values.Remove($Name)}
function Set-ItemProperty {throw 'Startup registration is not allowed'}
function Assert-TongjiaState([bool]$Ok, [string]$Message) {
    if (!$Ok) {throw $Message}
}

foreach ($original in @('', $old)) {
    $fake.tip=$original
    $fake.values.TongjiaIME='"'+(Join-Path $folder 'tj-win-svc.exe')+'"'
    $MakeDefault=$true
    Set-TongjiaUser $folder
    Assert-TongjiaState ($fake.tip -eq $tip -and $zh.InputMethodTips.Contains($tip)) 'Fresh installation'
    Assert-TongjiaState (!$fake.values.TongjiaIME) 'Legacy startup retained'
    $MakeDefault=$false
    $count=$fake.changes
    Set-TongjiaUser $folder
    Assert-TongjiaState ($fake.changes -eq $count -and $zh.InputMethodTips.Count -eq 1) 'Repair changed input'
    Set-TongjiaUser $folder -Remove
    Assert-TongjiaState ($fake.tip -eq $original -and !$fake.values.PreviousTip -and !$zh.InputMethodTips.Count) 'Restore failed'
}
$fake.values.TongjiaIME='"D:\dev\dist\tj-win-svc.exe"'
$MakeDefault=$true
Set-TongjiaUser $folder
$fake.tip=$other
$MakeDefault=$false
Set-TongjiaUser $folder
Assert-TongjiaState ($fake.tip -eq $other) 'Upgrade changed user selection'
Set-TongjiaUser $folder -Remove
Assert-TongjiaState ($fake.tip -eq $other -and !$fake.values.PreviousTip) 'Uninstall changed user selection'
Assert-TongjiaState ($fake.values.TongjiaIME -eq '"D:\dev\dist\tj-win-svc.exe"') 'Unrelated startup entry changed'
$MakeDefault=$true
Set-TongjiaUser $folder
Set-TongjiaUser $folder -Remove
Assert-TongjiaState (!$fake.tip) 'Unavailable language profile restored'
Write-Output 'Default input tests passed (mocked Windows language, registry and service APIs)'
