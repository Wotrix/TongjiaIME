#ifndef Stage
  #error Use scripts/installer/package.py to generate the file list.
#endif
#include Stage + "\profiles.iss"
[Setup]
#ifdef OnlineSetup
ArchiveExtraction=full
#endif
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
#ifdef FastExtract
Compression=zip/6
#else
Compression=lzma2/normal
#endif
SolidCompression=yes
WizardStyle=modern
WizardSizePercent=100,100
WizardResizable=no
WizardSmallImageFile=..\..\docs\assets\logo.png
DisableWelcomePage=yes
DisableReadyPage=yes
UsePreviousTasks=yes
SetupIconFile=..\..\crates\tj-win-svc\res\tongjia_logo.ico
VersionInfoVersion={#FileVer}
VersionInfoProductVersion={#FileVer}
VersionInfoProductTextVersion={#AppVer}
VersionInfoTextVersion={#AppVer}
CloseApplications=no
RestartApplications=no
Uninstallable=not DevelopmentUpdate
CreateUninstallRegKey=IsAdminInstallMode
UninstallDisplayIcon={app}\versions\{code:SelectedBuild}\tj-settings.exe
UninstallFilesDir={app}\uninstall
UninstallLogMode=append
SetupMutex=TongjiaInstall.x64
[LangOptions]
LanguageName=简体中文
LanguageID=$0804
DialogFontName=Microsoft YaHei UI
DialogFontSize=9
WelcomeFontName=Microsoft YaHei UI
TitleFontName=Microsoft YaHei UI
[Messages]
UninstallAppTitle=卸载桐家输入法
UninstallAppFullTitle=卸载 %1
ConfirmTitle=确认
ErrorTitle=安装错误
SetupAppRunningError=另一个桐家安装程序正在运行。请先关闭它再重试。
ExitSetupTitle=取消安装
ExitSetupMessage=确定退出安装吗？
ButtonOK=确定
ButtonYes=是
ButtonNo=否
WizardPreparing=准备安装
PreparingDesc=正在检查安装环境
StatusCreateDirs=正在创建文件夹
StatusCreateIcons=正在创建快捷方式
StatusCreateIniEntries=正在保存安装选项
StatusCreateRegistryEntries=正在更新系统设置
StatusRegisterFiles=正在注册输入法
StatusSavingUninstall=正在保存卸载信息
StatusRunProgram=正在完成安装
WizardUninstalling=正在卸载
DiskSpaceWarningTitle=磁盘空间不足
DiskSpaceWarning=需要 %1 KB，当前可用 %2 KB。是否继续？
SetupWindowTitle=安装桐家输入法
SetupAppTitle=桐家输入法
ButtonBack=上一步(&B)
ButtonNext=下一步(&N)
ButtonInstall=安装(&I)
ButtonCancel=取消
ButtonFinish=完成(&F)
#if Edition == "full"
WizardSelectTasks=桐家输入法 · 自定义安装
#else
WizardSelectTasks=桐家输入法 · 键盘版
#endif
SelectTasksDesc=安装选项
SelectTasksLabel2=输入方案
ClickNext=选择完成后点击“安装”。
WizardInstalling=正在安装
InstallingLabel=桐家输入法    ·    {#AppVer}
StatusExtractFiles=正在解压
StatusRollback=正在恢复原有版本
StatusUninstalling=正在卸载
FinishedHeadingLabel=安装完成
FinishedLabelNoIcons=桐家输入法已安装。
FinishedLabel=桐家输入法已安装。
ConfirmUninstall=确定卸载 %1 吗？个人词库和应用偏好将保留。
UninstalledAll=%1 已卸载。
[Tasks]
#if Edition == "full"
Name: "voice"; Description: "离线语音识别"; GroupDescription: "可选模型"; Flags: unchecked
#ifdef KeyboardDefault
Name: "context"; Description: "长上下文模型"; GroupDescription: "可选模型"; Flags: unchecked
#else
Name: "context"; Description: "长上下文模型"; GroupDescription: "可选模型"
#endif
#endif
Name: "desktop"; Description: "创建桌面快捷方式"; GroupDescription: "系统选项"

[Files]
Source: "{#Stage}\TongjiaWizard.exe"; Flags: dontcopy solidbreak
Source: "{#Stage}\{#WebViewFile}"; Flags: dontcopy solidbreak nocompression
#include Stage + "\files.iss"
[INI]
Filename: "{app}\uninstall\install.ini"; Section: "Installer"; Key: "Profile"; String: "{code:SelectedProfile}"; Flags: uninsdeletesectionifempty uninsdeleteentry
[InstallDelete]
Type: files; Name: "{commondesktop}\桐家输入法设置.lnk"; Check: RemoveOldShortcut
[Icons]
Name: "{commondesktop}\桐家输入法设置"; Filename: "{app}\versions\{code:SelectedBuild}\tj-settings.exe"; AppUserModelID: "Tongjia.IME.Settings"; Tasks: desktop; Check: CanCreateShortcut
Name: "{commonprograms}\桐家输入法"; Filename: "{app}\versions\{code:SelectedBuild}\tj-settings.exe"; AppUserModelID: "Tongjia.IME.Settings"; Check: CanCreateShortcut

[Run]
Filename: "{app}\versions\{code:SelectedBuild}\tj-settings.exe"; Description: "打开桐家输入法设置"; Flags: postinstall nowait skipifsilent unchecked runasoriginaluser; Check: CanCreateShortcut

[UninstallDelete]
Type: files; Name: "{app}\uninstall\install.ini"

[Code]
#include "options.iss"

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
  if DevelopmentUpdate then begin
    Result := IsTest and WizardSilent and (ExpandConstant('{param:UPDATE|0}') <> '1');
    Exit;
  end;
  Result := (IsTest = (ExpandConstant('{param:ISOLATED|0}') = '1'));
  if not Result then
    SuppressibleMsgBox('正式安装需要管理员权限。', mbError, MB_OK, IDOK);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  SyncSelection;
  if DevelopmentUpdate then begin
    Profile := 'keyboard';
    if CompareText(ExpandConstant('{app}'), ExpandConstant('{tmp}\runtime')) <> 0 then
      Result := '更新暂存目录无效。';
    Exit;
  end;
  FirstInstall := not FileExists(ExpandConstant('{app}\active.json'));
  if ExpandConstant('{param:UPDATE|0}') = '1' then begin
    if FirstInstall then begin
      Result := '找不到要更新的桐家输入法，请重新运行安装包。';
      Exit;
    end;
    Scheme := 'keep';
    MakeDefault := False;
    Profile := GetIniString('Installer', 'Profile', '', ExpandConstant('{app}\uninstall\install.ini'));
    if (Profile <> 'full') and (Profile <> 'voice') and (Profile <> 'context') and
       (Profile <> 'keyboard') then begin
      Result := '无法读取原有模型选项，请重新运行安装包。';
      Exit;
    end;
    Task('voice', HasModel('voice'));
    Task('context', HasModel('context'));
    Task('desktop', GetPreviousData('Desktop', '1') = '1');
  end;
  Log('Tongjia options models=' + Profile + ' default=' + Flag(FirstInstall and MakeDefault) +
      ' desktop=' + Flag(WizardIsTaskSelected('desktop')) + ' scheme=' + Scheme);
  if IsTest then begin
    if Pos('sandbox-', ExtractFileName(ExpandConstant('{app}'))) <> 1 then
      Result := '请为隔离测试指定一个 sandbox- 目录。';
#ifdef OnlineSetup
    if WizardSilent and (Result = '') then
      if not FetchParts then Result := '下载或校验失败，请检查网络后重试。';
#endif
  end else if CompareText(ExpandConstant('{app}'), ExpandConstant('{pf64}\TongjiaIME')) <> 0 then
    Result := '请使用默认安装位置。'
  else if WizardSilent then begin
    case -RunPreflight of
      12: Result := '请在 Windows 语言设置中添加中文（简体，中国）。';
      13: Result := '无法检查安装环境，请检查 Windows PowerShell 和系统语言设置。';
      14: Result := '未能安装 Microsoft Edge WebView2 运行时。请手动安装后重试。';
      15: Result := '另一目录已注册桐家输入法，请先处理旧版注册。';
      16: Result := 'WebView2 安装文件校验失败，请重新获取安装包。';
    end;
#ifdef OnlineSetup
    if Result = '' then
      if not FetchParts then Result := '下载或校验失败，请检查网络后重试。';
#endif
  end;
end;

function Manage(Action: String; AsUser, ApplyOptions: Boolean): Boolean;
var
  Params, Exe, Base: String;
  Code: Integer;
begin
  Base := ExpandConstant('{app}\versions\') + SelectedBuild('');
  Exe := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  Params := '-NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File "' + Base + '\manage.ps1" -Action ' + Action;
  if ApplyOptions then begin
    Params := Params + ' -Scheme ' + Scheme;
    if FirstInstall and MakeDefault then Params := Params + ' -MakeDefault';
    Log('Tongjia user options' + Copy(Params, Pos(' -Scheme ', Params), Length(Params)));
  end;
  if IsTest and ((Action <> 'UpdateDevelopment') or
     (ExpandConstant('{param:ISOLATED|0}') = '1')) then Params := Params + ' -Isolated';
  if AsUser and not IsTest then
    Result := ExecAsOriginalUser(Exe, Params, Base, SW_HIDE, ewWaitUntilTerminated, Code)
  else
    Result := Exec(Exe, Params, Base, SW_HIDE, ewWaitUntilTerminated, Code);
  if Result then ManagerCode := Code else ManagerCode := -1;
  if Result and ApplyOptions and FirstInstall and MakeDefault and (Code = 21) then
    DefaultBlocked := True
  else
    Result := Result and (Code = 0);
  Log(Format('Tongjia %s result %d', [Action, Code]));
end;

procedure ActivationFailed(Code: Integer);
begin
  { AfterInstall exceptions create an internal-error popup but do not undo file
    extraction. Activation owns its rollback. Return a nonzero setup code and
    let the existing window display the failed stage. }
  FailureStatus := Code;
  Log(Format('Tongjia activation failed, status %d', [Code]));
end;

procedure ActivatePackage;
var
  Base, Build, Digest: String;
  Stage: Integer;
  Recovered: Boolean;
begin
    ProfileInfo(Build, Digest);
    InstallationStatus('正在校验安装文件', 94);
    Base := ExpandConstant('{app}\versions\') + SelectedBuild('');
    if CompareText(GetSHA256OfFile(Base + '\manifest.json'), Digest) <> 0 then begin
      ActivationFailed(201);
      Exit;
    end;
    if DevelopmentUpdate then begin
      ActivationComplete := Manage('UpdateDevelopment', False, False);
      if not ActivationComplete then ActivationFailed(202);
      Exit;
    end;
    InstallationStatus('正在注册输入法', 96);
    if not Manage('Activate', False, False) then begin
      if FileExists(ExpandConstant('{app}\active.json')) then Manage('StartUser', True, False);
      ActivationFailed(202);
      Exit;
    end;
    InstallationStatus('正在启动桐家输入法', 98);
    if not Manage('StartUser', True, True) then begin
      Stage := ManagerCode;
      if (Stage < 40) or (Stage > 45) then Stage := 40;
      Recovered := Manage('Rollback', False, False);
      if Recovered and FileExists(ExpandConstant('{app}\active.json')) then
        Recovered := Manage('StartUser', True, False);
      if Recovered then ActivationFailed(200 + Stage)
      else ActivationFailed(300 + Stage);
      Exit;
    end;
    ActivationComplete := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then begin
    Profile := GetIniString('Installer', 'Profile', '{#Edition}', ExpandConstant('{app}\uninstall\install.ini'));
    if not Manage('Remove', False, False) then
      RaiseException('无法注销当前输入法，请关闭使用它的应用后重试。');
  end;
end;
