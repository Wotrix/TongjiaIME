#ifndef Stage
  #error Use scripts/installer/package.py to generate the file list.
#endif
[Setup]
AppId=TongjiaIME.x64
#if Edition == "keyboard"
AppName=桐家输入法 · 键盘版
AppVerName=桐家输入法 · 键盘版 {#AppVer}
#else
AppName=桐家输入法
AppVerName=桐家输入法 {#AppVer}
#endif
AppVersion={#AppVer}
AppPublisher=桐家
DefaultDirName={autopf}\TongjiaIME
DisableDirPage=yes
DisableProgramGroupPage=yes
UsePreviousAppDir=no
UsePreviousPrivileges=no
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
WizardSizePercent=110
SetupIconFile=..\..\crates\tj-win-svc\res\tongjia_logo.ico
VersionInfoVersion={#FileVer}
VersionInfoProductVersion={#FileVer}
VersionInfoProductTextVersion={#AppVer}
VersionInfoTextVersion={#AppVer}
CloseApplications=no
RestartApplications=no
CreateUninstallRegKey=IsAdminInstallMode
UninstallDisplayIcon={app}\versions\{#BuildId}\tj-settings.exe
UninstallFilesDir={app}\uninstall
UninstallLogMode=append
SetupMutex=TongjiaInstall.x64
[Messages]
SetupWindowTitle=安装 %1
SetupAppTitle=桐家输入法
ButtonBack=上一步(&B)
ButtonNext=下一步(&N)
ButtonInstall=安装(&I)
ButtonCancel=取消
ButtonFinish=完成(&F)
WizardReady=准备安装
#if Edition == "keyboard"
ReadyLabel1=键盘版不含离线语音和后台大模型。需要这两项功能时可安装完整版。
#else
ReadyLabel1=准备在这台电脑上安装 [name]。
#endif
ReadyLabel2a=点击“安装”开始。已有个人词库和应用偏好将保留。
ReadyLabel2b=点击“安装”开始。已有个人词库和应用偏好将保留。
WizardInstalling=正在安装
InstallingLabel=请稍候，正在安装 [name]。
StatusExtractFiles=正在解压
StatusRollback=正在恢复原有版本
StatusUninstalling=正在卸载
FinishedHeadingLabel=已安装 [name]
FinishedLabelNoIcons=按 Win + 空格切换到桐家输入法。已打开的应用可能需要重新启动。
FinishedLabel=按 Win + 空格切换到桐家输入法。已打开的应用可能需要重新启动。
ConfirmUninstall=确定卸载 %1 吗？个人词库和应用偏好将保留。
UninstalledAll=%1 已卸载。
[Files]
#include Stage + "\files.iss"
[Icons]
Name: "{commonprograms}\桐家输入法"; Filename: "{app}\versions\{#BuildId}\tj-settings.exe"; AppUserModelID: "Tongjia.IME.Settings"; Check: IsAdminInstallMode

[Code]
var
  ActivationComplete: Boolean;

function GetCustomSetupExitCode: Integer;
begin
  if ActivationComplete then Result := 0 else Result := 17;
end;

function IsTest: Boolean;
begin
  Result := not IsAdminInstallMode;
end;

function InitializeSetup: Boolean;
begin
  Result := (IsTest = (ExpandConstant('{param:ISOLATED|0}') = '1'));
  if not Result then
    SuppressibleMsgBox('正式安装需要管理员权限。', mbError, MB_OK, IDOK);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if IsTest then begin
    if Pos('sandbox-', ExtractFileName(ExpandConstant('{app}'))) <> 1 then
      Result := '请为隔离测试指定一个 sandbox- 目录。';
  end else if CompareText(ExpandConstant('{app}'), ExpandConstant('{pf64}\TongjiaIME')) <> 0 then
    Result := '请使用默认安装位置。';
end;

function Manage(Action: String; AsUser: Boolean): Boolean;
var
  Params, Exe, Base: String;
  Code: Integer;
begin
  Base := ExpandConstant('{app}\versions\{#BuildId}');
  Exe := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  Params := '-NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File "' + Base + '\manage.ps1" -Action ' + Action;
  if IsTest then Params := Params + ' -Isolated';
  if AsUser and not IsTest then
    Result := ExecAsOriginalUser(Exe, Params, Base, SW_HIDE, ewWaitUntilTerminated, Code)
  else
    Result := Exec(Exe, Params, Base, SW_HIDE, ewWaitUntilTerminated, Code);
  Result := Result and (Code = 0);
  Log(Format('Tongjia %s result %d', [Action, Code]));
end;

procedure ActivatePackage;
var
  Base: String;
begin
    WizardForm.StatusLabel.Caption := '正在校验安装文件';
    Base := ExpandConstant('{app}\versions\{#BuildId}');
    if CompareText(GetSHA256OfFile(Base + '\manifest.json'), '{#ManifestHash}') <> 0 then
      RaiseException('安装文件校验失败。');
    if not Manage('Preflight', True) then
      RaiseException('请先在 Windows 中添加简体中文并安装 Microsoft Edge WebView2 运行时。');
    if not Manage('Activate', False) then begin
      if FileExists(ExpandConstant('{app}\active.json')) then Manage('StartUser', True);
      RaiseException('无法切换版本。请确认已安装简体中文，关闭其他位置的桐家输入法后重试。');
    end;
    if not Manage('StartUser', True) then begin
      if Manage('Rollback', False) then begin
        if FileExists(ExpandConstant('{app}\active.json')) then Manage('StartUser', True);
        RaiseException('启动检查失败，已撤销本次切换。请检查 Windows 简体中文语言设置。');
      end;
      RaiseException('启动与自动恢复失败，请重新运行上一版安装包。');
    end;
    ActivationComplete := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    if not Manage('Remove', False) then
      RaiseException('无法注销当前输入法，请关闭使用它的应用后重试。');
end;
