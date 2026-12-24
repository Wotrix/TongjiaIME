{ Negative status codes are consumed by Wizard.cs before Inno starts extracting.
  Query HKCU and language settings as the launching user, not the UAC account. }
function CheckEnvironment: Integer;
var
  Params: String;
  Code: Integer;
begin
  Result := -13;
  Params := '-NoProfile -NonInteractive -Command "' +
    '$ErrorActionPreference=''Stop''; try { ' +
    '$env:PSModulePath=[IO.Path]::Combine($PSHOME,''Modules''); ' +
    '$langs=Get-WinUserLanguageList; ' +
    'if (!$langs) {exit 33}; ' +
    'if (!($langs | Where-Object {$_.LanguageTag -in ''zh-Hans-CN'',''zh-CN'',''zh-Hans''})) {exit 31}; ' +
    '$machine=if ([Environment]::Is64BitProcess) {''HKLM:\SOFTWARE\WOW6432Node''} else {''HKLM:\SOFTWARE''}; ' +
    'foreach ($root in $machine,''HKCU:\SOFTWARE'') { ' +
    '$key=$root+''\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}''; ' +
    'if (Test-Path -LiteralPath $key) { $v=(Get-Item -LiteralPath $key).GetValue(''pv''); ' +
    'if ($v -and ([version]$v -gt [version]''0.0.0.0'')) {exit 0} } }; exit 32 ' +
    '} catch {exit 33}"';
  if not ExecAsOriginalUser(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    Params, ExpandConstant('{sys}'), SW_HIDE, ewWaitUntilTerminated, Code) then begin
    Log(Format('Tongjia environment query failed to start (%d)', [Code]));
    Exit;
  end;
  Log(Format('Tongjia environment result %d', [Code]));
  case Code of
    0: Result := 0;
    31: Result := -12;
    32: Result := -14;
  end;
end;

function InstallWebView2: Boolean;
var
  Path: String;
  Code: Integer;
begin
  Result := False;
  Path := ExchangeFile('{#WebViewFile}');
  if not FileExists(Path) then ExtractTemporaryFile('{#WebViewFile}');
  if CompareText(GetSHA256OfFile(Path), '{#WebViewHash}') <> 0 then begin
    Log('WebView2 package verification failed');
    Exit;
  end;
  Result := True;
  if Exec(Path, '/silent /install', ExpandConstant('{tmp}'), SW_HIDE, ewWaitUntilTerminated, Code) then
    Log(Format('Microsoft WebView2 setup exit %d', [Code]))
  else Log(Format('Microsoft WebView2 setup could not start (%d)', [Code]));
end;

function PrepareEnvironment: Integer;
var
  Registered, Versions: String;
begin
  Result := 0;
  if not IsAdminInstallMode then Exit;
  Report(-10);
  Versions := ExpandConstant('{app}\versions\');
  if RegQueryStringValue(HKLM64, 'SOFTWARE\Classes\CLSID\{8A74C3E1-9B52-4F8A-A1D6-3E92C7B41058}\InprocServer32',
    '', Registered) and (Registered <> '') and
    (CompareText(Copy(Registered, 1, Length(Versions)), Versions) <> 0) then begin
    Result := -15;
    Exit;
  end;
  Result := CheckEnvironment;
  if Result <> -14 then Exit;
  Report(-11);
  { Recheck even for a nonzero result, e.g. another installer completed first. }
  if InstallWebView2 then Result := CheckEnvironment
  else Result := -16;
end;

function RunPreflight: Integer;
begin
  try
    Result := PrepareEnvironment;
  except
    Log('Tongjia prerequisite error: ' + GetExceptionMessage);
    Result := -13;
  end;
  if Result < 0 then begin
    Log(Format('Tongjia prerequisite status %d', [Result]));
    Report(Result);
  end;
end;
