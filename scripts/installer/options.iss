var
  Profile, Scheme: String;
  SchemeKeys: TStringList;
  FirstInstall, MakeDefault, DefaultBlocked, ActivationComplete: Boolean;
  Submitted, Closing, Checking, AwaitingRetry: Boolean;
  AppProcess: THandle;
  TimerID: LongWord;
  StartTicks, LastStatus, ManagerCode, FailureStatus: Integer;

function DevelopmentUpdate: Boolean;
begin
  Result := ExpandConstant('{param:DEVUPDATE|0}') = '1';
end;

function UseProfile(Name: String): Boolean;
begin
  Result := Profile = Name;
end;

function HasModel(Name: String): Boolean;
begin
  Result := (Profile = 'full') or (Profile = Name);
end;

procedure ProfileInfo(var Build, Digest: String);
begin
  Build := '{#Id_keyboard}';
  Digest := '{#Hash_keyboard}';
#if Edition == "full"
  if Profile = 'voice' then begin
    Build := '{#Id_voice}';
    Digest := '{#Hash_voice}';
  end else if Profile = 'context' then begin
    Build := '{#Id_context}';
    Digest := '{#Hash_context}';
  end else if Profile = 'full' then begin
    Build := '{#Id_full}';
    Digest := '{#Hash_full}';
  end;
#endif
end;

function SelectedBuild(Param: String): String;
var
  Digest: String;
begin
  ProfileInfo(Result, Digest);
end;

function SelectedProfile(Param: String): String;
begin
  Result := Profile;
end;

function CanCreateShortcut: Boolean;
begin
  Result := ActivationComplete and IsAdminInstallMode;
end;

function RemoveOldShortcut: Boolean;
begin
  Result := ActivationComplete and IsAdminInstallMode and not WizardIsTaskSelected('desktop') and
    (GetPreviousData('Desktop', '0') = '1');
end;

function Flag(Value: Boolean): String;
begin
  if Value then Result := '1' else Result := '0';
end;

procedure RegisterPreviousData(Key: Integer);
begin
  SetPreviousData(Key, 'Desktop', Flag(WizardIsTaskSelected('desktop')));
end;

procedure SyncSelection;
begin
  Profile := 'keyboard';
#if Edition == "full"
  if WizardIsTaskSelected('voice') then begin
    if WizardIsTaskSelected('context') then Profile := 'full' else Profile := 'voice';
  end else if WizardIsTaskSelected('context') then Profile := 'context';
#endif
end;


{ The WPF process draws the wizard only. Inno owns all paths and actions.
  Both run from Setup's private temporary directory. }
function CurrentPid: LongWord;
  external 'GetCurrentProcessId@kernel32.dll stdcall';
function WatchProcess(Access: LongWord; Inherit: Boolean; Pid: LongWord): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitProcess(Process: THandle; Milliseconds: LongWord): LongWord;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function ReleaseProcess(Process: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';
function StartTimer(Wnd, ID, Interval, Callback: LongWord): LongWord;
  external 'SetTimer@user32.dll stdcall';
function StopTimer(Wnd, ID: LongWord): Boolean;
  external 'KillTimer@user32.dll stdcall';

function ReadStyle(Wnd: HWND; Index: Integer): LongWord;
  external 'GetWindowLongW@user32.dll stdcall';
function ApplyStyle(Wnd: HWND; Index: Integer; Flags: LongWord): LongWord;
  external 'SetWindowLongW@user32.dll stdcall';

function ExchangeFile(Name: String): String;
begin
  Result := ExpandConstant('{tmp}\') + Name;
end;

procedure Report(Value: Integer);
begin
  if WizardSilent or (Value = LastStatus) then Exit;
  if SaveStringToFile(ExchangeFile('progress'), IntToStr(Value), False) then
    LastStatus := Value;
end;

#include "prerequisites.iss"
#ifdef OnlineSetup
  #include "online.iss"
#endif

procedure CurInstallProgressChanged(CurProgress, MaxProgress: Integer);
var
  N: Int64;
begin
  if WizardSilent or (MaxProgress <= 0) or (LastStatus >= 94) then Exit;
  N := CurProgress;
#ifdef OnlineSetup
  Report(75 + N * 18 div MaxProgress);
#else
  Report(N * 93 div MaxProgress);
#endif
end;

procedure InstallationStatus(Title: String; Percent: Integer);
begin
  WizardForm.StatusLabel.Caption := Title;
  Report(Percent);
end;

procedure Task(Name: String; Selected: Boolean);
begin
  if not Selected then Name := '!' + Name;
  WizardSelectTasks(Name);
end;

function ReadOptions: Boolean;
var
  Data: AnsiString;
  S: String;
  Index, I: Integer;
begin
  Result := False;
  if not LoadStringFromFile(ExchangeFile('selection'), Data) then Exit;
  S := Data;
  { The only accepted input is four flags and a two-digit scheme index. }
  if Length(S) <> 6 then Exit;
  for I := 1 to 4 do
    if (S[I] <> '0') and (S[I] <> '1') then Exit;
  for I := 5 to 6 do
    if (S[I] < '0') or (S[I] > '9') then Exit;
  Index := StrToInt(Copy(S,5,2));
  if (Index < 0) or (Index >= SchemeKeys.Count) then Exit;
#if Edition == "full"
  Task('voice', S[1] = '1');
  Task('context', S[2] = '1');
#else
  if Copy(S, 1, 2) <> '00' then Exit;
#endif
  Task('desktop', S[3] = '1');
  MakeDefault := FirstInstall and (S[4] = '1');
  if Scheme <> 'keep' then Scheme := SchemeKeys[Index];
  Result := True;
end;

procedure CloseSetup;
begin
  if not Closing then begin
    Closing := True;
    Log('Wizard requested cancellation');
    WizardForm.Close;
  end;
end;

procedure PollWindow(Wnd, Msg, ID, Tick: LongWord);
var
  PID: AnsiString;
  Ended: Boolean;
begin
  if (ID <> TimerID) or Closing or Checking or (WizardForm = nil) then Exit;
  if AppProcess = 0 then begin
    if FileExists(ExchangeFile('exit')) then begin
      CloseSetup;
      Exit;
    end;
    Inc(StartTicks);
    if LoadStringFromFile(ExchangeFile('ready'), PID) then
      AppProcess := WatchProcess($100000, False, StrToIntDef(PID, 0));
    if AppProcess <> 0 then Log('Connected to WPF wizard');
    if AppProcess = 0 then begin
      if StartTicks >= 300 then begin
        StopTimer(0, TimerID);
        MsgBox('安装界面未能启动。请检查 .NET Framework 后重试。', mbError, MB_OK);
        CloseSetup;
      end;
      Exit;
    end;
  end;
  Ended := WaitProcess(AppProcess, 0) <> 258;
  if WizardForm.CurPageID = wpFinished then begin
    if Ended then begin
      Closing := True;
      if IsAdminInstallMode and (WizardForm.RunList.Items.Count > 0) then
        WizardForm.RunList.Checked[0] := FileExists(ExchangeFile('open-settings'));
      PostMessage(WizardForm.NextButton.Handle, $00F5, 0, 0);
    end;
  end else if not Submitted then begin
    if Ended then CloseSetup
    else if FileExists(ExchangeFile('selection')) then begin
      if not ReadOptions then begin
        StopTimer(0, TimerID);
        MsgBox('安装选项无效，请重新启动安装程序。', mbError, MB_OK);
        CloseSetup;
        Exit;
      end;
      Submitted := True;
      PostMessage(WizardForm.NextButton.Handle, $00F5, 0, 0);
    end;
  end else if (LastStatus < 94) and WizardForm.CancelButton.Enabled and
    (Ended or FileExists(ExchangeFile('cancel'))) then CloseSetup
  else if AwaitingRetry and FileExists(ExchangeFile('retry')) then begin
    AwaitingRetry := False;
    if DeleteFile(ExchangeFile('retry')) then
      PostMessage(WizardForm.NextButton.Handle, $00F5, 0, 0)
    else CloseSetup;
  end;
end;

procedure CancelButtonClick(CurPageID: Integer; var Cancel, Confirm: Boolean);
begin
  if not WizardSilent and (TimerID <> 0) then begin
    Cancel := Closing;
    Confirm := False;
  end;
end;

procedure LaunchWindow;
var
  Params: String;
  Code: Integer;
begin
  FirstInstall := not FileExists(ExpandConstant('{app}\active.json'));
  Params := IntToStr(CurrentPid) + ' {#Edition} ' +
    Flag(HasModel('voice')) + Flag(HasModel('context')) +
    Flag(WizardIsTaskSelected('desktop')) + Flag(FirstInstall) +
    Flag(IsAdminInstallMode) + ' ' + IntToStr(SchemeKeys.IndexOf(Scheme));
  ExtractTemporaryFile('TongjiaWizard.exe');
  if not Exec(ExchangeFile('TongjiaWizard.exe'), Params, ExpandConstant('{tmp}'),
    SW_SHOWNORMAL, ewNoWait, Code) then
    RaiseException('无法打开安装界面。' + SysErrorMessage(Code));
  TimerID := StartTimer(0, 0, 100, CreateCallback(@PollWindow));
  if TimerID = 0 then RaiseException('无法连接安装界面。');
end;

{ Avoid painting the native wizard before the first timer tick. Inno owns
  this region until the window is destroyed. Message boxes remain independent. }
function CreateRegion(Left, Top, Right, Bottom: Integer): THandle;
  external 'CreateRectRgn@gdi32.dll stdcall';
function SetRegion(Wnd: HWND; Region: THandle; Repaint: Boolean): Integer;
  external 'SetWindowRgn@user32.dll stdcall';

procedure InitializeWizard;
begin
  if DevelopmentUpdate then WizardForm.DirEdit.Text := ExpandConstant('{tmp}\runtime');
  Profile := '{#Edition}';
  SchemeKeys := TStringList.Create;
  SchemeKeys.CommaText := '{#SchemeKeys}';
  Scheme := ExpandConstant('{param:SCHEME|full}');
  if SchemeKeys.IndexOf(Scheme) < 0 then Scheme := 'full';
  if IsAdminInstallMode and FileExists(ExpandConstant('{userappdata}\Tongjia\prefs.ini')) then
    Scheme := 'keep';
  MakeDefault := True;
  LastStatus := -1;
  if not WizardSilent then begin
    { Keep VCL navigation active without a second taskbar entry. }
    ApplyStyle(WizardForm.Handle, -20, (ReadStyle(WizardForm.Handle, -20) and (not $40000)) or $80);
    SetRegion(WizardForm.Handle, CreateRegion(0,0,0,0), False);
  end;
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if WizardSilent then Exit;
  if (CurPageID = wpSelectTasks) and (TimerID = 0) then begin
    SyncSelection;
    LaunchWindow;
  end else if CurPageID = wpInstalling then
#ifdef OnlineSetup
    Report(75)
#else
    Report(0)
#endif
  else if CurPageID = wpFinished then begin
    if FailureStatus <> 0 then Report(FailureStatus)
    else if not ActivationComplete then Report(-2)
    else if DefaultBlocked then Report(102)
    else if FirstInstall and MakeDefault and IsAdminInstallMode then Report(101)
    else Report(100);
  end;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if WizardSilent or (CurPageID <> wpSelectTasks) then Exit;
  Result := Submitted and not Checking and not AwaitingRetry;
  if not Result then Exit;
  Checking := True;
  try
    Result := RunPreflight = 0;
#ifdef OnlineSetup
    if Result then begin
      Result := FetchParts;
      if Result then Report(75)
      else if not DownloadCancelled then Report(-17);
    end;
#else
    if Result then Report(0);
#endif
    AwaitingRetry := not Result;
  finally
    Checking := False;
  end;
end;

procedure DeinitializeSetup;
begin
  if TimerID <> 0 then begin
    StopTimer(0, TimerID);
    TimerID := 0;
    Report(-3);
  end;
  if AppProcess <> 0 then begin
    WaitProcess(AppProcess, 1800);
    ReleaseProcess(AppProcess);
  end;
  if SchemeKeys <> nil then SchemeKeys.Free;
end;
