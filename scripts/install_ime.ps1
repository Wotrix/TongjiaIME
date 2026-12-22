#requires -Version 5.1
<#
.SYNOPSIS
    安装并注册「桐家输入法」Windows TSF 文本服务，启动常驻引擎服务。
    使用独立 CLSID ({8A74C3E1-9B52-4F8A-A1D6-3E92C7B41058})，不会覆盖旧版输入法。
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

# 检查管理员权限（regsvr32 写入 HKCR/HKLM 需要提权）
$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "请使用「以管理员身份运行」的 PowerShell 执行此安装脚本。"
}

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$DistDir  = Join-Path $RepoRoot "dist"
$TsfDll   = Join-Path $DistDir "tj_win_tsf.dll"
$SvcExe   = Join-Path $DistDir "tj-win-svc.exe"

# 所有预检在停止旧服务前完成。现成的 dist 不需要源码和 Cargo。
if ($SkipBuild) {
    . (Join-Path $PSScriptRoot 'check_runtime.ps1')
    Assert-TongjiaData -Root (Join-Path $DistDir 'data')
    foreach ($name in 'tj_win_tsf.dll', 'tj-win-svc.exe', 'tj-win-ui.exe', 'tj-settings.exe', 'tj_ffi.dll', 'onnxruntime.dll') {
        Assert-TongjiaRuntimeFile -Path (Join-Path $DistDir $name)
    }
} else {
    & (Join-Path $PSScriptRoot 'package_dist.ps1') -CheckOnly
}

# 1. 若旧常驻进程或设置窗口仍在运行，先停止以便安全覆盖二进制
$existing = Get-Process -Name "tj-win-svc","tj-settings" -ErrorAction SilentlyContinue
if ($existing) {
    Write-Host "[1/4] 停止运行中的 tj-win-svc / tj-settings ..." -ForegroundColor Yellow
    $existing | Stop-Process -Force
    Start-Sleep -Milliseconds 200
}

# 2. 更新 dist 发行包并授予 AppContainer (Win11 记事本/Edge 沙箱) 读取执行权限
Write-Host "[2/5] 同步 dist 发行包..." -ForegroundColor Cyan
if (-not $SkipBuild) { & (Join-Path $PSScriptRoot "package_dist.ps1") -SkipBuild -SkipGate }

Write-Host "[3/5] 授予 ALL APPLICATION PACKAGES 读取执行权限..." -ForegroundColor Cyan
& icacls $DistDir /grant "*S-1-15-2-1:(OI)(CI)(RX)" /T /Q | Out-Null

# 3. 注册 TSF COM DLL
Write-Host "[4/5] 注册 Windows TSF 组件: $TsfDll" -ForegroundColor Cyan
$proc = Start-Process -FilePath "regsvr32.exe" -ArgumentList "/s", "`"$TsfDll`"" -Wait -PassThru
if ($proc.ExitCode -ne 0) {
    throw "regsvr32 注册失败，退出码: $($proc.ExitCode)"
}
Start-Sleep -Milliseconds 300

$ClsidKey = "HKLM:\SOFTWARE\Classes\CLSID\{8A74C3E1-9B52-4F8A-A1D6-3E92C7B41058}"
$TipKey   = "HKLM:\SOFTWARE\Microsoft\CTF\TIP\{8A74C3E1-9B52-4F8A-A1D6-3E92C7B41058}"
if (-not (Test-Path "$ClsidKey\InprocServer32")) {
    throw "未检测到 COM CLSID 注册项: $ClsidKey"
}
if (-not (Test-Path "$TipKey\LanguageProfile\0x00000804\{B2E91D40-6C83-4A27-9F15-7D48E2A63C91}")) {
    throw "未检测到 TSF LanguageProfile 注册项: $TipKey"
}

# 4. 加入 Windows 11 当前用户 zh-Hans-CN 输入法切换列表 (Win + Space 立即可见)
$TipEntry = "0804:{8A74C3E1-9B52-4F8A-A1D6-3E92C7B41058}{B2E91D40-6C83-4A27-9F15-7D48E2A63C91}"
$langs = Get-WinUserLanguageList
$zh = $langs | Where-Object { $_.LanguageTag -like "zh-Hans*" } | Select-Object -First 1
if ($zh -and ($zh.InputMethodTips -notcontains $TipEntry)) {
    $zh.InputMethodTips.Add($TipEntry)
    Set-WinUserLanguageList $langs -Force
}

# 5. 写入当前用户开机自启（确保即使系统停留在其他输入法，开机后也能直接按住右 Alt 使用桐家语音输入）
$RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
if (Test-Path $RunKey) {
    Set-ItemProperty -Path $RunKey -Name "TongjiaIME" -Value "`"$SvcExe`"" -Force
}

# 6. 启动常驻引擎 + 悬浮窗守护进程（通过 WMI 脱离当前控制台 Job，防止终端关闭时误杀）
Write-Host "[5/5] 启动常驻引擎服务: $SvcExe" -ForegroundColor Cyan
$wmiRes = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{
    CommandLine = "`"$SvcExe`""
    CurrentDirectory = $DistDir
}
if ($wmiRes.ReturnValue -ne 0) {
    Start-Process -FilePath $SvcExe -WorkingDirectory $DistDir -WindowStyle Hidden
}
Start-Sleep -Milliseconds 400

$svcProc = Get-Process -Name "tj-win-svc" -ErrorAction SilentlyContinue
if (-not $svcProc) {
    throw "tj-win-svc.exe 启动失败，请检查 dist\data 下是否存在 tongjia.tjdict 与 wanxiang-lts-zh-hans.gram。"
}

Write-Host ""
Write-Host "安装成功！「桐家输入法」已就绪。" -ForegroundColor Green
Write-Host ("  - 常驻进程 PID={0}, 私有内存={1:N2} MB" -f $svcProc[0].Id, ($svcProc[0].PrivateMemorySize64 / 1MB))
Write-Host "  - 请按 Win + Space 切换到「桐家输入法」开始体验。"
Write-Host "  - 如需卸载，请运行: .\scripts\uninstall_ime.ps1"
