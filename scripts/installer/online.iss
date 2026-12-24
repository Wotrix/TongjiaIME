{ All file names, lengths, digests and the sole download origin are compiled
  into the installer. No remote metadata is used as installation instructions. }
type
  TOnlinePart = record
    Tag, FileName, Digest: String;
    Size, Index: Integer;
  end;

var
  Parts: array of TOnlinePart;
  TotalBytes, CompletedBytes: Int64;
  ActivePart: Integer;
  Reusable: array[0..4] of Boolean;
  OldBuild: String;

function PreviousFile(Name: String): String;
begin
  Result := ExpandConstant('{app}\versions\') + OldBuild + '\' + Name;
end;

function UseExisting(Index: Integer): Boolean;
begin
  Result := Reusable[Index];
end;

function MayReuse: Boolean;
var
  I: Integer;
begin
  Result := False;
  if not WizardSilent or (ExpandConstant('{param:UPDATE|0}') <> '1') then Exit;
  OldBuild := ExpandConstant('{param:FROM|}');
  if (Length(OldBuild) < 14) or (Length(OldBuild) > 60) or
     (Pos('..', OldBuild) > 0) or (OldBuild = SelectedBuild('')) then Exit;
  for I := 1 to Length(OldBuild) do
    if Pos(OldBuild[I], 'abcdefghijklmnopqrstuvwxyz0123456789.-') = 0 then Exit;
  Result := FileExists(PreviousFile('manifest.json')) and
    FileExists(ExpandConstant('{app}\active.json'));
end;

procedure RequireMember(Index: Integer; Name, Digest: String);
var
  Path: String;
begin
  if not Reusable[Index] then Exit;
  Path := PreviousFile(Name);
  try
    Reusable[Index] := FileExists(Path) and (CompareText(GetSHA256OfFile(Path), Digest) = 0);
  except
    Reusable[Index] := False;
  end;
end;

procedure AddDownload(Tag, FileName, Digest: String; Size, Index: Integer);
var
  I: Integer;
begin
  I := GetArrayLength(Parts);
  SetArrayLength(Parts, I+1);
  Parts[I].Tag := Tag;
  Parts[I].FileName := FileName;
  Parts[I].Digest := Digest;
  Parts[I].Size := Size;
  Parts[I].Index := Index;
  TotalBytes := TotalBytes + Size;
end;

function DownloadCancelled: Boolean;
begin
  Result := not WizardSilent and (FileExists(ExchangeFile('cancel')) or
    ((AppProcess <> 0) and (WaitProcess(AppProcess,0) <> 258)));
end;

procedure DownloadProgress(Bytes: Int64);
var
  Percent: Integer;
begin
  Percent := ((CompletedBytes + Bytes) * 100) div TotalBytes;
  Report(-1000 - Parts[ActivePart].Index * 1000 - Percent);
end;

function TransferProgress(const URL, FileName: String; const Progress, ProgressMax: Int64): Boolean;
begin
  Result := not DownloadCancelled and (Progress <= Parts[ActivePart].Size);
  if Result then DownloadProgress(Progress);
end;

function FetchParts: Boolean;
var
  I: Integer;
  Item: TOnlinePart;
  URL, Path: String;
begin
  Result := False;
  SetArrayLength(Parts, 0);
  TotalBytes := 0;
  CompletedBytes := 0;
  SyncSelection;
  for I := 0 to 4 do Reusable[I] := False;
  #include Stage + "\downloads.iss"
  try
    for I := 0 to GetArrayLength(Parts)-1 do begin
      if DownloadCancelled then Exit;
      Item := Parts[I];
      ActivePart := I;
      DownloadProgress(0);
      URL := '{#OnlineOrigin}/' + Item.Tag + '/' + Item.FileName;
      Path := ExchangeFile(Item.FileName);
      if FileExists(Path) and (CompareText(GetSHA256OfFile(Path), Item.Digest) <> 0) then
        if not DeleteFile(Path) then Exit;
      if not FileExists(Path) then
        DownloadTemporaryFile(URL, Item.FileName, Item.Digest, @TransferProgress);
      Log('Tongjia verified ' + Item.FileName);
      DownloadProgress(Item.Size);
      CompletedBytes := CompletedBytes + Item.Size;
    end;
    Result := not DownloadCancelled;
  except
    Log('Tongjia online transfer failed: ' + GetExceptionMessage);
  end;
end;
