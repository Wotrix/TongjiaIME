#ifndef AppVer
  #define AppVer "Preview"
#endif

; Preview only. There is no product payload or registration code.
[Setup]
AppName=桐家输入法
AppVersion={#AppVer}
AppId=TongjiaIME.Preview
AppPublisher=桐家
PrivilegesRequired=lowest
CreateAppDir=no
Uninstallable=no
CreateUninstallRegKey=no
UsePreviousAppDir=no
UsePreviousTasks=no
UsePreviousPrivileges=no
DisableWelcomePage=yes
DisableReadyPage=yes
DisableFinishedPage=no
DisableProgramGroupPage=yes
DisableDirPage=yes
WizardStyle=modern windows11 dynamic hidebevels
WizardBackColor=white
WizardBackColorDynamicDark=#202020
WizardResizable=no
WizardSizePercent=112,106
SetupIconFile=..\..\..\crates\tj-win-svc\res\tongjia_logo.ico
WizardSmallImageFile=..\..\..\docs\assets\logo.png
WizardImageFile=..\..\..\docs\assets\logo.png
OutputBaseFilename=Tongjia-Inno-Preview
CloseApplications=no
RestartApplications=no
[LangOptions]
LanguageName=简体中文
LanguageID=$0804
DialogFontName=Microsoft YaHei UI
DialogFontSize=9
TitleFontName=Microsoft YaHei UI
WelcomeFontName=Microsoft YaHei UI
[Messages]
SetupWindowTitle=桐家输入法 · 安装预览
ButtonCancel=取消
ButtonFinish=完成
ButtonOK=确定
ButtonYes=是
ButtonNo=否
ExitSetupTitle=退出预览
ExitSetupMessage=确定退出安装预览吗？
[Files]
Source: "..\..\..\TERMS.md"; DestName: "Terms.txt"; Flags: dontcopy
Source: "..\..\..\PRIVACY.md"; DestName: "Privacy.txt"; Flags: dontcopy

[Code]
var
  ScreenPage: TWizardPage;
  Consent, Voice, Context: TNewCheckBox;
  Policy: TNewLinkLabel;
  SchemeBox: TNewComboBox;
  Description: TNewStaticText;

procedure ShowDocument(Sender: TObject; const Link: String; LinkType: TSysLinkType);
var
  FileName: String;
  Doc: TSetupForm;
  Body: TNewMemo;
  Done: TNewButton;
  Text: AnsiString;
begin
  if Link = 'terms' then FileName := 'Terms.txt' else FileName := 'Privacy.txt';
  if not FileExists(ExpandConstant('{tmp}\') + FileName) then ExtractTemporaryFile(FileName);
  if not LoadStringFromFile(ExpandConstant('{tmp}\') + FileName, Text) then Exit;
  Doc := CreateCustomForm(ScaleX(530), ScaleY(360), False, True);
  try
    if Link = 'terms' then Doc.Caption := '用户协议' else Doc.Caption := '隐私政策';
    Body := TNewMemo.Create(Doc);
    Body.Parent := Doc;
    Body.SetBounds(ScaleX(12), ScaleY(12), Doc.ClientWidth - ScaleX(24), Doc.ClientHeight - ScaleY(62));
    Body.ReadOnly := True;
    Body.ScrollBars := ssVertical;
    Body.Text := UTF8Decode(Text);
    Done := TNewButton.Create(Doc);
    Done.Parent := Doc;
    Done.SetBounds(Doc.ClientWidth - ScaleX(98), Doc.ClientHeight - ScaleY(39), ScaleX(86), ScaleY(28));
    Done.Caption := '关闭';
    Done.ModalResult := mrOK;
    Done.Cancel := True;
    Doc.ShowModal;
  finally
    Doc.Free;
  end;
end;


function Field(Title: String; X, Y, W: Integer): TNewStaticText;
begin
  Result := TNewStaticText.Create(ScreenPage);
  Result.Parent := ScreenPage.Surface;
  Result.Caption := Title;
  Result.AutoSize := False;
  Result.SetBounds(ScaleX(X), ScaleY(Y), ScaleX(W), ScaleY(26));
  Result.Font.Size := 10;
end;

procedure Changed(Sender: TObject);
var
  Title: String;
begin
  if Voice.Checked and Context.Checked then Title := '完整版'
  else if Voice.Checked then Title := '语音版'
  else if Context.Checked then Title := '上下文版'
  else Title := '键盘版';
  Description.Caption := Title + '    ·    {#AppVer}';
  WizardForm.NextButton.Enabled := Consent.Checked;
end;

function Choice(Title: String; X, Y, W: Integer; Checked: Boolean): TNewCheckBox;
begin
  Result := TNewCheckBox.Create(ScreenPage);
  Result.Parent := ScreenPage.Surface;
  Result.SetBounds(ScaleX(X),ScaleY(Y),ScaleX(W),ScaleY(25));
  Result.Caption := Title;
  Result.Font.Size := 10;
  Result.Checked := Checked;
  Result.OnClick := @Changed;
end;

function InitializeSetup: Boolean;
begin
  Result := not WizardSilent;
end;

procedure InitializeWizard;
var
  Title, Prompt: TNewStaticText;
  Logo: TBitmapImage;
begin
  ScreenPage := CreateCustomPage(wpWelcome, '桐家输入法', '');
  Logo := WizardForm.WizardSmallBitmapImage;
  Logo.Parent := ScreenPage.Surface;
  Logo.Stretch := True;
  Logo.SetBounds(ScaleX(8), 0, ScaleX(54), ScaleY(54));
  Title := Field('桐家输入法', 79, 0, 260);
  Title.Font.Size := 16;
  Title.Font.Style := [fsBold];
  Title.Height := ScaleY(32);
  Description := Field('',79,32,300);
  Description.Font.Size := 9;
  Prompt := Field('输入方案',8,84,107);
  SchemeBox := TNewComboBox.Create(ScreenPage);
  SchemeBox.Parent := ScreenPage.Surface;
  SchemeBox.Style := csDropDownList;
  SchemeBox.Font.Size := 10;
  SchemeBox.DropDownCount := 14;
  SchemeBox.SetBounds(ScaleX(116),ScaleY(80),ScaleX(267),ScaleY(30));
  SchemeBox.Items.Add('全拼');
  SchemeBox.Items.Add('小鹤双拼');
  SchemeBox.Items.Add('自然码');
  SchemeBox.Items.Add('微软双拼');
  SchemeBox.Items.Add('首道双拼');
  SchemeBox.Items.Add('智能 ABC');
  SchemeBox.Items.Add('拼音加加');
  SchemeBox.Items.Add('小鹤音形');
  SchemeBox.Items.Add('五笔 86');
  SchemeBox.Items.Add('五笔 98');
  SchemeBox.Items.Add('新世纪五笔');
  SchemeBox.Items.Add('仓颉三代');
  SchemeBox.Items.Add('仓颉五代');
  SchemeBox.Items.Add('仓颉六代');
  SchemeBox.ItemIndex := 0;
  Field('安装模型',8,131,106);
  Voice := Choice('离线语音',116,126,133,False);
  Context := Choice('长上下文模型',270,126,150,True);
  Field('系统选项',8,175,106);
  Choice('设为默认输入法',116,170,145,True);
  Choice('桌面快捷方式',270,170,150,True);
  Consent := Choice('同意',8,220,48,False);
  Consent.Font.Size := 9;
  Policy := TNewLinkLabel.Create(ScreenPage);
  Policy.Parent := ScreenPage.Surface;
  Policy.Caption := '<a id="terms">用户协议</a> 和 <a id="privacy">隐私政策</a>';
  Policy.OnLinkClick := @ShowDocument;
  Policy.UseVisualStyle := HighContrastActive;
  Policy.AutoSize := False;
  Policy.SetBounds(ScaleX(54), ScaleY(224), ScaleX(245), ScaleY(23));
  WizardForm.MainPanel.Visible := False;
  WizardForm.Bevel1.Visible := False;
  WizardForm.InnerNotebook.Top := ScaleY(23);
  WizardForm.InnerNotebook.Height := ScaleY(265);
end;

procedure CurPageChanged(CurPageID: Integer);
var
  B: TNewButton;
begin
  if CurPageID = ScreenPage.ID then begin
    B := WizardForm.NextButton;
    B.Caption := '立即安装';
    B.SetBounds(WizardForm.CancelButton.Left - ScaleX(116), B.Top - ScaleY(3), ScaleX(104), ScaleY(29));
    WizardForm.CancelButton.Height := B.Height;
    WizardForm.CancelButton.Top := B.Top;
    Changed(nil);
    if Consent.CanFocus then WizardForm.ActiveControl := Consent;
    SendMessage(WizardForm.Handle, $0127, $10001, 0);
  end;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := CurPageID <> ScreenPage.ID;
  if (CurPageID = ScreenPage.ID) and Consent.Checked then
    MsgBox('预览完成，未安装或更改任何输入法。', mbInformation, MB_OK);
end;
