"""Run real Inno prerequisite logic against simulated Windows state, without elevation."""
from pathlib import Path
import subprocess
import os
import tempfile
import hashlib

HERE = Path(__file__).resolve().parent
ISCC = Path(os.environ["ProgramFiles(x86)"]) / "Inno Setup 6/ISCC.exe"

HEADER = r"""
[Setup]
AppName=Tongjia prerequisites test
AppVersion=1
DefaultDirName={tmp}\tjchecks
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CreateAppDir=no
Uninstallable=no
UsePreviousAppDir=no
OutputBaseFilename=TestPrerequisites
OutputDir=.
[Files]
Source: "fixture.txt"; Flags: dontcopy
[Code]
var
  Calls, Attempt, Outcome: Integer;
  Scenario: String;

function ExchangeFile(Name: String): String;
begin
  Result := ExpandConstant('{tmp}\') + Name;
end;

procedure Report(Value: Integer);
begin
  Log(Format('Stage %d',[Value]));
end;

function FakeInstall(Path, Params, Dir: String; Show: Integer;
                     Wait: TExecWait; var Code: Integer): Boolean;
begin
  Inc(Calls);
  if (Params <> '/silent /install') or (Path <> ExchangeFile('fixture.txt')) then
    RaiseException('Incorrect invocation');
  Code := 0;
  if Scenario = 'fail' then Code := 1;
  Result := True;
end;
"""

FOOTER = r"""
function InitializeSetup: Boolean;
begin
  Result := True;
  Scenario := ExpandConstant('{param:CASE|host}');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Outcome := RunPreflight;
  if (Scenario = 'retry') and (Outcome = -14) then begin
    Inc(Attempt);
    Outcome := RunPreflight;
  end;
  Log(Format('TEST outcome=%d calls=%d', [Outcome, Calls]));
  Result := '';
end;
"""

def harness():
    source = (HERE / "prerequisites.iss").read_text("utf-8-sig")
    # Only the test executable changes eligibility. No real runtime installer is embedded.
    source = source.replace("if not IsAdminInstallMode then Exit;", "")
    pos = source.index("  Versions :=")
    source = source[:pos] + source[source.index("  Result := CheckEnvironment;", pos):]
    source = source.replace("if Exec(Path,", "if FakeInstall(Path,")
    assert "if FakeInstall(Path," in source and "Exec(" not in source
    # Retain the actual PowerShell command, substituting the platform data it reads.
    pos = source.index("  if not ExecAsOriginalUser")
    source = source[:pos] + r"""
  if Scenario <> 'host' then begin
    if Scenario = 'language' then
      StringChangeEx(Params,'$langs=Get-WinUserLanguageList;', '$langs=[pscustomobject]@{LanguageTag=''en-US''};',True)
    else if Scenario = 'error' then
      StringChangeEx(Params,'$langs=Get-WinUserLanguageList;', 'throw ''no language access'';',True)
    else
      StringChangeEx(Params,'$langs=Get-WinUserLanguageList;', '$langs=[pscustomobject]@{LanguageTag=''zh-Hans-CN''};',True);
    if (Scenario = 'present') or ((Scenario = 'missing') and (Calls = 1)) or
      ((Scenario = 'retry') and (Attempt = 1) and (Calls = 2)) then begin
      StringChangeEx(Params,'Test-Path -LiteralPath $key','$root.StartsWith(''HKCU'')',True);
      StringChangeEx(Params,'(Get-Item -LiteralPath $key).GetValue(''pv'')','''120.0.0.1''',True);
    end else begin
      StringChangeEx(Params,'Test-Path -LiteralPath $key','$true',True);
      StringChangeEx(Params,'(Get-Item -LiteralPath $key).GetValue(''pv'')','''0.0.0.0''',True);
    end;
  end;
""" + source[pos:]
    return source


def main():
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        sample = b"test only"
        (base / "fixture.txt").write_bytes(sample)
        source = HEADER + harness() + FOOTER
        source = source.replace("{#WebViewFile}", "fixture.txt").replace(
            "{#WebViewHash}", hashlib.sha256(sample).hexdigest())
        (base / "test.iss").write_text(source, "utf-8-sig")
        subprocess.run([ISCC, "/Q", base / "test.iss"], cwd=base, check=True)
        for name, code, count in [("present", 0, 0), ("language", -12, 0), ("error", -13, 0),
                                  ("missing", 0, 1), ("fail", -14, 1), ("retry", 0, 2), ("host", None, None)]:
            log = base / (name + ".log")
            subprocess.run([base / "TestPrerequisites.exe", "/VERYSILENT", "/NORESTART",
                            "/SUPPRESSMSGBOXES", "/LOG=" + str(log), "/CASE=" + name],
                           cwd=base, timeout=45, check=True)
            lines = log.read_text("utf-8-sig").splitlines()
            actual = next((x.split("TEST ")[-1] for x in lines if "TEST outcome" in x), "")
            print(name, actual)
            if not actual or (code is not None and actual != f"outcome={code} calls={count}"):
                raise AssertionError([line for line in lines if "Tongjia" in line or "TEST " in line])


if __name__ == "__main__":
    main()
