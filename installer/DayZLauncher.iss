; Dummy-proof per-user Windows installer for DayZ Rust Launcher (Inno Setup 6).
; Parameters supplied by package.ps1: AppVersion, StageDir, AssetsDir, OutputDir.

#ifndef AppVersion
  #define AppVersion "1.0.1"
#endif
#ifndef StageDir
  #define StageDir "..\dist\DayZLauncher-Rust"
#endif
#ifndef AssetsDir
  #define AssetsDir "..\target\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

[Setup]
AppId={{8E9A7D6B-2F41-4A1E-9B0C-54E3C92D1A77}
AppName=DayZ Rust Launcher
AppVersion={#AppVersion}
AppVerName=DayZ Rust Launcher {#AppVersion}
AppPublisher=Smith2912
AppPublisherURL=https://github.com/Smith2912/dayz-rust-launcher
AppSupportURL=https://github.com/Smith2912/dayz-rust-launcher/issues
AppUpdatesURL=https://github.com/Smith2912/dayz-rust-launcher/releases
DefaultDirName={autopf}\DayZ Rust Launcher
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
DisableWelcomePage=no
WizardStyle=modern
WizardImageFile={#AssetsDir}\wizard_banner.bmp
WizardSmallImageFile={#AssetsDir}\wizard_small.bmp
WizardImageStretch=yes
SetupIconFile={#AssetsDir}\launcher.ico
UninstallDisplayIcon={app}\dayz-launcher-rs.exe
UninstallDisplayName=DayZ Rust Launcher
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename=DayZLauncher-Rust-Setup
CloseApplications=force
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a Desktop shortcut"; GroupDescription: "Shortcuts:"
Name: "dayzprotocol"; Description: "Open dayz:// server join links with DayZ Rust Launcher (optional)"; GroupDescription: "Optional integration:"; Flags: unchecked

[Files]
Source: "{#StageDir}\dayz-launcher-rs.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\steam_api64.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\SECURITY.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\SHA256SUMS.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\DayZ Rust Launcher"; Filename: "{app}\dayz-launcher-rs.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\DayZ Rust Launcher"; Filename: "{app}\dayz-launcher-rs.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\dayz"; ValueType: string; ValueName: ""; ValueData: "URL:DayZ Launcher Protocol"; Tasks: dayzprotocol
Root: HKCU; Subkey: "Software\Classes\dayz"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""; Tasks: dayzprotocol
Root: HKCU; Subkey: "Software\Classes\dayz\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\dayz-launcher-rs.exe"",0"; Tasks: dayzprotocol
Root: HKCU; Subkey: "Software\Classes\dayz\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\dayz-launcher-rs.exe"" ""%1"""; Tasks: dayzprotocol

[Run]
Filename: "{app}\dayz-launcher-rs.exe"; Description: "Launch DayZ Rust Launcher now"; Flags: nowait postinstall skipifsilent
Filename: "{app}\dayz-launcher-rs.exe"; Flags: nowait postinstall; Check: ShouldSilentRelaunch

[Code]
function FindSteamPath(): string;
var
  P: string;
begin
  Result := '';
  if RegQueryStringValue(HKCU, 'Software\Valve\Steam', 'SteamPath', P) and (P <> '') then
  begin
    StringChangeEx(P, '/', '\', True);
    Result := RemoveBackslashUnlessRoot(P);
    Exit;
  end;
  if RegQueryStringValue(HKLM, 'SOFTWARE\WOW6432Node\Valve\Steam', 'InstallPath', P) and (P <> '') then
  begin
    StringChangeEx(P, '/', '\', True);
    Result := RemoveBackslashUnlessRoot(P);
    Exit;
  end;
end;

function IsSteamInstalled(): Boolean;
var
  SteamDir: string;
begin
  SteamDir := FindSteamPath();
  Result := (SteamDir <> '') and DirExists(SteamDir);
end;

function CheckDayZInLibrary(LibRoot: string): Boolean;
begin
  Result := FileExists(AddBackslash(LibRoot) + 'steamapps\common\DayZ\DayZ_x64.exe');
end;

function IsDayZInstalled(): Boolean;
var
  SteamDir, VdfPath, Line, LibPath, Drive: string;
  Lines: TArrayOfString;
  I, KeyPos, Q1, Q2: Integer;
begin
  Result := False;
  SteamDir := FindSteamPath();
  if SteamDir <> '' then
  begin
    if CheckDayZInLibrary(SteamDir) then
    begin
      Result := True;
      Exit;
    end;
    VdfPath := AddBackslash(SteamDir) + 'steamapps\libraryfolders.vdf';
    if FileExists(VdfPath) and LoadStringsFromFile(VdfPath, Lines) then
    begin
      for I := 0 to GetArrayLength(Lines) - 1 do
      begin
        Line := Trim(Lines[I]);
        KeyPos := Pos('"path"', Lowercase(Line));
        if KeyPos = 1 then
        begin
          Delete(Line, 1, 6);
          Q1 := Pos('"', Line);
          if Q1 > 0 then
          begin
            Delete(Line, 1, Q1);
            Q2 := Pos('"', Line);
            if Q2 > 1 then
            begin
              LibPath := Copy(Line, 1, Q2 - 1);
              StringChangeEx(LibPath, '\\', '\', True);
              if CheckDayZInLibrary(LibPath) then
              begin
                Result := True;
                Exit;
              end;
            end;
          end;
        end;
      end;
    end;
  end;

  for I := Ord('C') to Ord('G') do
  begin
    Drive := Chr(I) + ':\';
    if CheckDayZInLibrary(Drive + 'SteamLibrary') or
       CheckDayZInLibrary(Drive + 'Program Files (x86)\Steam') or
       CheckDayZInLibrary(Drive + 'Games\Steam') then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

function IsUpgradeInstall(): Boolean;
begin
  Result := RegKeyExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{8E9A7D6B-2F41-4A1E-9B0C-54E3C92D1A77}_is1');
end;

procedure CloseRunningLauncher();
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM dayz-launcher-rs.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  if ResultCode = 0 then
  begin
    Sleep(350);
  end;
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM dayz-launcher-rs.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  if ResultCode = 0 then
  begin
    Sleep(250);
  end;
end;

procedure InitializeWizard();
var
  SteamOk, DayZOk, IsUpgrade: Boolean;
  StatusText: string;
begin
  SteamOk := IsSteamInstalled();
  DayZOk := IsDayZInstalled();
  IsUpgrade := IsUpgradeInstall();

  if IsUpgrade then
  begin
    WizardForm.WelcomeLabel1.Caption := 'Update DayZ Rust Launcher to v{#AppVersion}';
    StatusText :=
      'An existing installation was found. Setup will safely update it in place.' + #13#10 +
      'Your mod presets, favorites, notes, and settings stay intact.' + #13#10 + #13#10;
  end
  else
  begin
    WizardForm.WelcomeLabel1.Caption := 'Install DayZ Rust Launcher v{#AppVersion}';
    StatusText :=
      'Setup installs right into your Windows user folder — no administrator prompt and no ZIP extraction needed.' + #13#10 + #13#10;
  end;

  if SteamOk and DayZOk then
    StatusText := StatusText + 'Ready check: Steam and DayZ detected — ready to play!'
  else if SteamOk and (not DayZOk) then
    StatusText := StatusText + 'Note: Steam was found, but DayZ was not detected yet. You can still install now and launch after installing DayZ in Steam.'
  else
    StatusText := StatusText + 'Note: Steam was not detected yet. You can still install now — just sign in to Steam with DayZ installed before playing.';

  StatusText := StatusText + #13#10 + #13#10 + 'Click Next to continue.';
  WizardForm.WelcomeLabel2.Caption := StatusText;
end;

function ShouldSilentRelaunch(): Boolean;
begin
  Result := WizardSilent and (Pos('/relaunch', Lowercase(GetCmdTail)) > 0);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  CloseRunningLauncher();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  CloseRunningLauncher();
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  CmdVal, AppExe, DataDir: string;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    AppExe := Lowercase(ExpandConstant('{app}\dayz-launcher-rs.exe'));
    if RegQueryStringValue(HKCU, 'Software\Classes\dayz\shell\open\command', '', CmdVal) then
    begin
      if Pos(AppExe, Lowercase(CmdVal)) > 0 then
        RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\dayz');
    end;

    if not UninstallSilent then
    begin
      DataDir := ExpandConstant('{localappdata}\dayz-launcher-rs');
      if DirExists(DataDir) then
      begin
        if MsgBox(
          'Do you also want to remove your saved launcher settings, server notes, and caches?' + #13#10 + #13#10 +
          'Choose No to keep them for a future reinstall.' + #13#10 +
          '(Your DayZ game and Steam Workshop mods are never touched.)',
          mbConfirmation,
          MB_YESNO or MB_DEFBUTTON2
        ) = IDYES then
        begin
          DelTree(DataDir, True, True, True);
        end;
      end;
    end;
  end;
end;
