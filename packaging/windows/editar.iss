#define AppVersion GetEnv("EDITAR_VERSION")
#if AppVersion == ""
  #define AppVersion "0.1.0"
#endif

[Setup]
AppId={{A7F855AB-85DB-464F-A824-C3CBF9C04215}
AppName=EditAR
AppVersion={#AppVersion}
AppVerName=EditAR {#AppVersion}
AppPublisher=Mauricio Orquin
DefaultDirName={autopf}\EditAR
DefaultGroupName=EditAR
DisableProgramGroupPage=yes
DisableWelcomePage=no
DisableDirPage=no
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=EditAR-{#AppVersion}-windows-x64-setup
SetupIconFile=..\..\assets\windows\editar.ico
UninstallDisplayIcon={app}\editar.exe
UninstallDisplayName=EditAR
WizardStyle=modern
#if VER >= EncodeVer(6,7,0)
RedirectionGuard=no
#endif
CloseApplications=yes
RestartApplications=no
WizardImageFile=wizard.bmp,wizard@2x.bmp
WizardSmallImageFile=wizard-small.bmp,wizard-small@2x.bmp
WizardImageStretch=no
Compression=lzma2/max
SolidCompression=yes
ChangesEnvironment=yes
ShowLanguageDialog=auto

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "portuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"

[CustomMessages]
english.CommandLine=Command line:
english.AddToPath=Add the editar command to PATH (open files and folders from any terminal)
spanish.CommandLine=Línea de comandos:
spanish.AddToPath=Agregar el comando editar al PATH (abrir archivos y carpetas desde cualquier terminal)
portuguese.CommandLine=Linha de comando:
portuguese.AddToPath=Adicionar o comando editar ao PATH (abrir arquivos e pastas em qualquer terminal)
russian.CommandLine=Командная строка:
russian.AddToPath=Добавить команду editar в PATH (открывать файлы и папки из любого терминала)
japanese.CommandLine=コマンドライン:
japanese.AddToPath=editar コマンドを PATH に追加（どのターミナルからでもファイルやフォルダーを開けます）

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "addtopath"; Description: "{cm:AddToPath}"; GroupDescription: "{cm:CommandLine}"

[Files]
Source: "..\..\target\release\editar.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\EditAR"; Filename: "{app}\editar.exe"
Name: "{autodesktop}\EditAR"; Filename: "{app}\editar.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\editar.exe"; Description: "{cm:LaunchProgram,EditAR}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\editar.exe"; Flags: nowait runasoriginaluser; Check: RelaunchAfterUpdate

[Code]
const
  UserEnvironment = 'Environment';
  MachineEnvironment = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';

function RelaunchAfterUpdate: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:RELAUNCH|0}') = '1');
end;

function PathRoot: Integer;
begin
  if IsAdminInstallMode then
    Result := HKEY_LOCAL_MACHINE
  else
    Result := HKEY_CURRENT_USER;
end;

function PathKey: String;
begin
  if IsAdminInstallMode then
    Result := MachineEnvironment
  else
    Result := UserEnvironment;
end;

function SameDir(A, B: String): Boolean;
begin
  Result := CompareText(RemoveBackslashUnlessRoot(Trim(A)), RemoveBackslashUnlessRoot(Trim(B))) = 0;
end;

function PathWith(Current, Dir: String; Add: Boolean): String;
var
  Rest, Part: String;
  Found, Keep: Boolean;
  Split: Integer;
begin
  Result := '';
  Found := False;
  Rest := Current;
  while Rest <> '' do
  begin
    Split := Pos(';', Rest);
    if Split = 0 then
    begin
      Part := Rest;
      Rest := '';
    end
    else
    begin
      Part := Copy(Rest, 1, Split - 1);
      Rest := Copy(Rest, Split + 1, Length(Rest));
    end;
    if Trim(Part) <> '' then
    begin
      Keep := True;
      if SameDir(Part, Dir) then
      begin
        Found := True;
        Keep := Add;
      end;
      if Keep then
      begin
        if Result = '' then
          Result := Part
        else
          Result := Result + ';' + Part;
      end;
    end;
  end;
  if Add and not Found then
  begin
    if Result = '' then
      Result := Dir
    else
      Result := Result + ';' + Dir;
  end;
end;

procedure UpdatePath(Add: Boolean);
var
  Current, Next, Dir: String;
begin
  Dir := ExpandConstant('{app}');
  if not RegQueryStringValue(PathRoot, PathKey, 'Path', Current) then
    Current := '';
  Next := PathWith(Current, Dir, Add);
  if Next <> Current then
    RegWriteExpandStringValue(PathRoot, PathKey, 'Path', Next);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    UpdatePath(True);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    UpdatePath(False);
end;
