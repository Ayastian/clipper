; Instalador de Clipper (Inno Setup 6).
;   iscc /DAppVersion=0.2.0 installer\clipper.iss   ->  dist\Clipper-Setup-0.2.0.exe
; Instalacion por usuario (sin admin) en %LOCALAPPDATA%\Programs\Clipper. El idioma elegido en
; el wizard queda en HKCU\Software\Clipper\Language y la app lo usa mientras su config diga
; language = "auto".

#ifndef AppVersion
  #define AppVersion "0.0.0-dev"
#endif

[Setup]
AppId={{693A5BDF-0198-4686-98C7-436CC6FEDC3F}
AppName=Clipper
AppVersion={#AppVersion}
AppVerName=Clipper {#AppVersion}
AppPublisher=Ayastian
AppPublisherURL=https://github.com/Ayastian/clipper
AppSupportURL=https://github.com/Ayastian/clipper/issues
AppUpdatesURL=https://github.com/Ayastian/clipper/releases
DefaultDirName={localappdata}\Programs\Clipper
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 2004 o superior (captura de ventanas y bordes de WGC).
MinVersion=10.0.19041
LicenseFile=..\LICENSE
SetupIconFile=..\assets\clipper.ico
UninstallDisplayIcon={app}\clipper.exe
UninstallDisplayName=Clipper
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir=..\dist
OutputBaseFilename=Clipper-Setup-{#AppVersion}
ShowLanguageDialog=yes
UsePreviousLanguage=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[CustomMessages]
english.StartupTask=Start Clipper when Windows starts
spanish.StartupTask=Iniciar Clipper junto con Windows
english.LaunchClipper=Start Clipper now
spanish.LaunchClipper=Iniciar Clipper ahora

[Tasks]
; En una actualizacion automatica no se toca: se respeta lo elegido en la app.
Name: "startup"; Description: "{cm:StartupTask}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\clipper.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"
Source: "..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; DestName: "THIRD_PARTY_NOTICES.txt"

[Icons]
Name: "{autoprograms}\Clipper"; Filename: "{app}\clipper.exe"
Name: "{autodesktop}\Clipper"; Filename: "{app}\clipper.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Clipper"; ValueType: string; ValueName: "Language"; ValueData: "en"; Languages: english; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Clipper"; ValueType: string; ValueName: "Language"; ValueData: "es"; Languages: spanish; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Clipper"; ValueData: """{app}\clipper.exe"""; Tasks: startup; Flags: uninsdeletevalue; Check: not IsUpdate

[Run]
Filename: "{app}\clipper.exe"; Description: "{cm:LaunchClipper}"; Flags: nowait postinstall skipifsilent
; Actualizacion automatica (Clipper ejecuta el Setup con /SILENT /UPDATE=1): se vuelve a abrir.
Filename: "{app}\clipper.exe"; Flags: nowait; Check: IsUpdate

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM clipper.exe"; Flags: runhidden; RunOnceId: "KillClipper"

[Code]
function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

// "Iniciar con Windows" tambien se puede activar desde la app: al desinstalar se borra siempre.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Clipper');
end;

// Cierra Clipper si esta corriendo (es una app de bandeja: no tiene ventana que cerrar).
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM clipper.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
end;
