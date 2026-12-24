#requires -Version 5.1
# Real read-only Windows Registry provider, synthetic service and language writes.
[CmdletBinding()]
param([string]$Manager)
if (!$Manager) {$Manager=Join-Path $PSScriptRoot 'manage.ps1'}
$ErrorActionPreference='Stop'
. $Manager -Action LoadForTest -Isolated
$folder=Join-Path $versionDir '1.0.1-beta.1-001122334455'
$zh=[pscustomobject]@{LanguageTag='zh-Hans-CN';InputMethodTips=[Collections.Generic.List[string]]::new()}
function Get-WinUserLanguageList {return $zh}
function Set-WinUserLanguageList($List,[switch]$Force) {if (!$Force) {throw 'Unexpected prompt'}}
function Get-WinDefaultInputMethodOverride {return $null}
function Set-WinDefaultInputMethodOverride {throw 'Unexpected default input write'}
function Get-TongjiaService {[pscustomobject]@{Path=(Join-Path $folder 'tj-win-svc.exe')}}
function Start-Process {throw 'Unexpected process launch'}
function Start-Sleep {}
function Invoke-TongjiaPipe {}
function Initialize-TongjiaPreferences {}
function New-Item {throw 'Unexpected registry write'}
function New-ItemProperty {throw 'Unexpected registry write'}
function Remove-ItemProperty {throw 'Unexpected registry write'}
function Set-ItemProperty {throw 'Unexpected registry write'}
$MakeDefault=$false
$absent='HKCU:\Software\Tongjia-Registry-Test-'+[guid]::NewGuid().ToString('N')
foreach ($key in 'HKCU:\Software',$absent) {
    $runKey=$installerKey=$key
    if ($key -ne $absent) {
        $h=Get-Item -LiteralPath $key
        try {
            if ($h.GetValueNames() -contains 'TongjiaIME' -or $h.GetValueNames() -contains 'PreviousTip') {
                throw 'Read-only fixture requires absent property names'
            }
        } finally {$h.Dispose()}
    }
    Set-TongjiaUser $folder
    if (!$zh.InputMethodTips.Contains($tip)) {throw 'Language activation incomplete'}
    Set-TongjiaUser $folder -Remove
    if ($zh.InputMethodTips.Count) {throw 'Language recovery incomplete'}
}
Write-Output 'Clean account: missing values and missing keys passed startup and rollback'
