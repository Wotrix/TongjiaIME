#requires -Version 5.1
<#
.SYNOPSIS
    卸载「桐家输入法」Windows TSF 文本服务并停止常驻服务进程。
#>
[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "请使用「以管理员身份运行」的 PowerShell 执行此卸载脚本。"
}

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$TsfDll   = Join-Path $RepoRoot "dist\tj_win_tsf.dll"
if (-not (Test-Path $TsfDll)) {
    $TsfDll = Join-Path $RepoRoot "target\release\tj_win_tsf.dll"
}

Write-Host "[1/3] 从 Windows 语言列表移除「桐家输入法」..." -ForegroundColor Cyan
$TipEntry = "0804:{8A74C3E1-9B52-4F8A-A1D6-3E92C7B41058}{B2E91D40-6C83-4A27-9F15-7D48E2A63C91}"
$langs = Get-WinUserLanguageList
$zh = $langs | Where-Object { $_.LanguageTag -like "zh-Hans*" } | Select-Object -First 1
if ($zh -and ($zh.InputMethodTips -contains $TipEntry)) {
    [void]$zh.InputMethodTips.Remove($TipEntry)
    Set-WinUserLanguageList $langs -Force
}

Write-Host "[2/3] 停止 tj-win-svc.exe 常驻服务并移除开机自启..." -ForegroundColor Cyan
Get-Process -Name "tj-win-svc" -ErrorAction SilentlyContinue | Stop-Process -Force
$RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
if (Test-Path $RunKey) {
    Remove-ItemProperty -Path $RunKey -Name "TongjiaIME" -ErrorAction SilentlyContinue
}

if (Test-Path $TsfDll) {
    Write-Host "[3/3] 注销 Windows TSF 组件: $TsfDll" -ForegroundColor Cyan
    $proc = Start-Process -FilePath "regsvr32.exe" -ArgumentList "/u", "/s", "`"$TsfDll`"" -Wait -PassThru
    if ($proc.ExitCode -ne 0) {
        throw "regsvr32 注销失败，退出码: $($proc.ExitCode)"
    }
} else {
    Write-Warning "未找到 tj_win_tsf.dll，已跳过 regsvr32 /u。"
}

Write-Host "卸载完成，「桐家输入法」已从系统输入法列表移除。" -ForegroundColor Green
