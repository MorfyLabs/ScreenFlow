; Instalador do ScreenFlow. Ele também atualiza a versão antiga (1.8.x, em C#): mesma pasta, mesmo AppId e mesmas
; configurações (que ficam em {localappdata}\ScreenFlow e não são tocadas).
#define MyAppName "ScreenFlow"
#ifndef MyAppVersion
  #define MyAppVersion "2.1.1"
#endif
#define MyAppPublisher "KaykyFerro"
#define MyAppExeName "ScreenFlow.exe"
; Portas padrão do app (as mesmas de AppInfo.cs). As regras têm os mesmos nomes que o app usa (FirewallManager.cs).
#define MediaPort "47800"
#define ControlPort "47801"
#define DiscoveryPort "47802"
#define FilePort "47803"
; Portas do servidor ScreenFlow embutido (AppInfo.cs): só liberadas no PC que é o servidor.
#define ServerControlPort "47810"
#define ServerMediaPort "47811"
#define ServerRoomPort "47812"
; O que o instalador pede ao ScreenFlow (StartupOptions.cs): o app lê na próxima vez que abrir e apaga o arquivo.
#define RequestsFile "{localappdata}\ScreenFlow\instalador.txt"
; Aceite dos termos na instalação: o app não pergunta de novo. O número é o de TERMS_VERSION no app.
#define TermsFile "{localappdata}\ScreenFlow\termos.txt"

[Setup]
; Termos de uso: a tela de aceite da instalação (a atualização feita pelo app é silenciosa; o app mostra os termos ao abrir).
; (2.1.1) Pergunta o idioma ao instalar; a atualização silenciosa usa o da vez anterior sem perguntar.
ShowLanguageDialog=yes
; Mesmo AppId da versão anterior (ScreenFlow Remote) para atualizar no lugar.
AppId={{C67E4FCB-DF9E-4E61-AFC2-8E70F66AA5B0}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL=https://github.com/Morfy3D/ScreenFlow
AppUpdatesURL=https://github.com/Morfy3D/ScreenFlow/releases
VersionInfoVersion={#MyAppVersion}
DefaultDirName={localappdata}\Programs\ScreenFlow
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesInstallIn64BitMode=x64compatible
ArchitecturesAllowed=x64compatible
MinVersion=10.0.19041
OutputDir=..\artifacts
OutputBaseFilename=ScreenFlow-Setup-win-x64
SetupIconFile=..\rust\crates\screenflow-app\assets\screenflow.ico
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes
; No estilo do app: escuro, com a logo e as cores dele (precisa do Inno Setup 6.6 ou mais novo).
WizardStyle=modern dark includetitlebar
WizardBackColor=#090E1C
WizardImageFile=imagens\lateral.png
WizardImageBackColor=#090E1C
WizardSmallImageFile=imagens\canto-58.png,imagens\canto-97.png,imagens\canto-159.png
WizardSmallImageBackColor=none
DisableWelcomePage=no
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
ChangesAssociations=yes
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"; LicenseFile: "..\TERMOS.md"
Name: "english"; MessagesFile: "compiler:Default.isl"; LicenseFile: "..\TERMS.md"

[CustomMessages]
brazilianportuguese.AddressMissing=Digite o IP do servidor (por exemplo 100.64.1.2 ou 26.12.34.56) ou o nome do PC no Tailscale.
english.AddressMissing=Type the server's IP (for example 100.64.1.2 or 26.12.34.56) or the PC's Tailscale name.
brazilianportuguese.ServiceStays=O serviço da Rede privada continua instalado neste PC (a remoção não foi autorizada ou falhou).%nPara tirar depois, abra o Prompt de Comando como administrador e rode:%nsc stop ScreenFlowNetwork%nsc delete ScreenFlowNetwork%ne apague a pasta "C:\Program Files\ScreenFlow Network".
english.ServiceStays=The Private Network service is still installed on this PC (removal was not allowed or failed).%nTo remove it later, open Command Prompt as administrator and run:%nsc stop ScreenFlowNetwork%nsc delete ScreenFlowNetwork%nand delete the folder "C:\Program Files\ScreenFlow Network".
brazilianportuguese.TaskFirewall=Liberar as portas do ScreenFlow no Firewall do Windows (recomendado; o Windows pede permissão uma vez)
english.TaskFirewall=Open ScreenFlow's ports in Windows Firewall (recommended; Windows asks permission once)
brazilianportuguese.GroupNet=Rede:
english.GroupNet=Network:
brazilianportuguese.TaskTailscale=Instalar o Tailscale junto: junta os PCs pela internet, sem abrir portas no roteador (cada pessoa entra na própria conta)
english.TaskTailscale=Install Tailscale too: joins the PCs over the internet without opening router ports (each person signs into their own account)
brazilianportuguese.TaskRadmin=Instalar o Radmin VPN junto: rede com nome e senha
english.TaskRadmin=Install Radmin VPN too: network with name and password
brazilianportuguese.GroupVpn=VPN para juntar os PCs (opcional; baixada do site oficial e conferida):
english.GroupVpn=VPN to join the PCs (optional; downloaded from the official site and verified):
brazilianportuguese.TaskSpeech=Baixar o reconhecimento de fala para transcrever áudios (466 MB; a transcrição é feita no seu PC)
english.TaskSpeech=Download speech recognition to transcribe audio (466 MB; transcription happens on your PC)
brazilianportuguese.GroupFeatures=Recursos:
english.GroupFeatures=Features:
brazilianportuguese.TaskAutostart=Abrir o ScreenFlow junto com o Windows (fica só na bandeja; dá para desligar no Perfil)
english.TaskAutostart=Open ScreenFlow with Windows (tray only; can be turned off in Profile)
brazilianportuguese.GroupStartup=Início:
english.GroupStartup=Startup:
brazilianportuguese.TaskDesktop=Criar atalho na área de trabalho
english.TaskDesktop=Create desktop shortcut
brazilianportuguese.GroupShortcuts=Atalhos adicionais:
english.GroupShortcuts=Additional shortcuts:
brazilianportuguese.RunOpen=Abrir o ScreenFlow
english.RunOpen=Open ScreenFlow
brazilianportuguese.Opening=Liberando as portas do ScreenFlow no Firewall do Windows...
english.Opening=Opening ScreenFlow's ports in Windows Firewall...
brazilianportuguese.ServerTitle=Servidor ScreenFlow
english.ServerTitle=ScreenFlow server
brazilianportuguese.ServerAsk=Como este PC vai usar o ScreenFlow?
english.ServerAsk=How will this PC use ScreenFlow?
brazilianportuguese.ServerHelp=Com um servidor, todo mundo entra num PC só (o seu PC servidor no Tailscale, por exemplo): o chat, a voz e as transmissões passam por ele. Dá para mudar depois em Configurações > Servidor.
english.ServerHelp=With a server, everyone joins a single PC (your server PC on Tailscale, for example): chat, voice and broadcasts go through it. You can change this later in Settings > Server.
brazilianportuguese.ServerDefault=Padrão (o que já está configurado; num PC novo, o servidor que vem com o instalador)
english.ServerDefault=Default (what is already configured; on a new PC, the server that comes with the installer)
brazilianportuguese.ServerJoin=Entrar num servidor ScreenFlow
english.ServerJoin=Join a ScreenFlow server
brazilianportuguese.ServerHost=Este PC é o servidor (ele precisa ficar ligado; os outros entram com o endereço dele)
english.ServerHost=This PC is the server (it must stay on; others join with its address)
brazilianportuguese.JoinTitle=Entrar num servidor
english.JoinTitle=Join a server
brazilianportuguese.JoinAsk=Qual é o endereço do servidor?
english.JoinAsk=What is the server address?
brazilianportuguese.JoinHelp=O IP do PC servidor no Tailscale (100.x) ou no Radmin VPN (26.x), ou o nome dele no Tailscale. Se o servidor usa outra porta, coloque depois de dois pontos (100.64.1.2:47810).
english.JoinHelp=The server PC's Tailscale (100.x) or Radmin VPN (26.x) IP, or its Tailscale name. If the server uses another port, add it after a colon (100.64.1.2:47810).
brazilianportuguese.JoinField=Endereço do servidor:
english.JoinField=Server address:
brazilianportuguese.SpeechTitle=Reconhecimento de fala
english.SpeechTitle=Speech recognition
brazilianportuguese.SpeechHelp=Baixando o que o botão "Transcrever" usa (466 MB).
english.SpeechHelp=Downloading what the "Transcribe" button uses (466 MB).
brazilianportuguese.SpeechFail=Não deu para baixar o reconhecimento de fala agora. A instalação continua e o ScreenFlow baixa depois.
english.SpeechFail=Couldn't download speech recognition now. Setup continues and ScreenFlow downloads it later.
brazilianportuguese.SpeechPrepare=Preparando o reconhecimento de fala (pode levar um minuto)...
english.SpeechPrepare=Preparing speech recognition (may take a minute)...

[Tasks]
Name: "firewall"; Description: "{cm:TaskFirewall}"; GroupDescription: "{cm:GroupNet}"
; (1.4.1) O ScreenFlow baixa do site oficial, confere a assinatura digital e instala quando abrir (o Windows pede permissão).
Name: "tailscale"; Description: "{cm:TaskTailscale}"; GroupDescription: "{cm:GroupVpn}"; Flags: unchecked
Name: "radmin"; Description: "{cm:TaskRadmin}"; GroupDescription: "{cm:GroupVpn}"; Flags: unchecked
; (1.7.5) Vem marcado: abrir o ScreenFlow junto com o Windows (só na bandeja). Dá para desligar aqui ou no Perfil, dentro do app.
; (2.1.1) O reconhecimento de fala (botão "Transcrever" dos áudios) já vem baixado na instalação.
Name: "transcricao"; Description: "{cm:TaskSpeech}"; GroupDescription: "{cm:GroupFeatures}"
Name: "autostart"; Description: "{cm:TaskAutostart}"; GroupDescription: "{cm:GroupStartup}"
Name: "desktopicon"; Description: "{cm:TaskDesktop}"; GroupDescription: "{cm:GroupShortcuts}"; Flags: unchecked

[InstallDelete]
; Remove o executável antigo (ScreenFlow.Remote.exe) de instalações anteriores.
Type: files; Name: "{app}\ScreenFlow.Remote.*"
; DLLs do FFmpeg que o app não usa mais (avformat, avfilter, avdevice).
Type: files; Name: "{app}\ffmpeg\avformat-*.dll"
Type: files; Name: "{app}\ffmpeg\avfilter-*.dll"
Type: files; Name: "{app}\ffmpeg\avdevice-*.dll"
; Da versão em C#: as pastas do serviço da rede privada e do Wintun (o resto dela sai em RemoveDotNetApp).
Type: filesandordirs; Name: "{app}\rede"
Type: filesandordirs; Name: "{app}\wintun"
Type: files; Name: "{app}\ScreenFlow*.pdb"

[Files]
Source: "..\artifacts\publish\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Registry]
; O nome do programa nas notificações do Windows (e em Configurações > Notificações).
Root: HKA; Subkey: "Software\Classes\AppUserModelId\Morfy3D.ScreenFlow"; ValueType: string; ValueName: "DisplayName"; ValueData: "ScreenFlow"; Flags: uninsdeletekey

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; AppUserModelID: "Morfy3D.ScreenFlow"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Links de convite da rede privada (screenflow://network/join/...). O Windows entrega o link inteiro como UM argumento; o app confere o formato
; exato e ignora qualquer outra opção (DeepLink.Parse). Só a conta de quem instalou (HKCU); sai junto na desinstalação.
Root: HKCU; Subkey: "Software\Classes\screenflow"; ValueType: string; ValueName: ""; ValueData: "URL:ScreenFlow"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\screenflow"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\screenflow\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Flags: uninsdeletekey
; Mesmo valor que o app grava (WindowsStartup): o app abre direto na bandeja. Atualização silenciosa não mexe (respeita o que a pessoa escolheu).
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "ScreenFlow"; ValueData: """{app}\{#MyAppExeName}"" --bandeja"; Tasks: autostart; Flags: uninsdeletevalue; Check: ShouldWriteAutostart

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:RunOpen}"; Flags: postinstall nowait skipifsilent
; Atualização silenciosa feita pelo próprio app: reabre o ScreenFlow no fim.
Filename: "{app}\{#MyAppExeName}"; Flags: nowait; Check: WizardSilent

[Code]
var
  ServerPage: TInputOptionWizardPage;
  AddressPage: TInputQueryWizardPage;
  SpeechPage: TDownloadWizardPage;
  SpeechReady: Boolean;

const
  RuleMedia = 'ScreenFlow mídia (UDP {#MediaPort})';
  RuleControl = 'ScreenFlow controle (TCP {#ControlPort})';
  RuleDiscovery = 'ScreenFlow descoberta (UDP {#DiscoveryPort})';
  RuleFiles = 'ScreenFlow arquivos (TCP {#FilePort})';
  RuleServer = 'ScreenFlow servidor (TCP {#ServerControlPort})';
  RuleServerMedia = 'ScreenFlow servidor mídia (UDP {#ServerMediaPort})';
  RuleServerRoom = 'ScreenFlow servidor sala (UDP {#ServerRoomPort})';
  { (Segurança) A regra geral das versões até a 1.7.8 liberava a entrada em qualquer porta para o ScreenFlow.exe. Ela não é
    mais criada: a instalação, a atualização e a desinstalação a apagam. }
  LegacyRuleApp = 'ScreenFlow (aplicativo)';

{ Instalação interativa: vale o que a pessoa marcou. Instalação silenciosa: só numa instalação nova (nas atualizações o app
  preserva o que a pessoa escolheu no Perfil). }
function ShouldWriteAutostart: Boolean;
begin
  Result := (not WizardSilent) or not (RegKeyExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{C67E4FCB-DF9E-4E61-AFC2-8E70F66AA5B0}_is1')
    or RegKeyExists(HKLM, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{C67E4FCB-DF9E-4E61-AFC2-8E70F66AA5B0}_is1'));
end;

function Netsh(const Arguments: String): Boolean;
var
  ResultCode: Integer;
begin
  Result := Exec(ExpandConstant('{sys}\netsh.exe'), Arguments, '', SW_HIDE, ewWaitUntilTerminated, ResultCode) and (ResultCode = 0);
end;

function RuleExists(const Name: String): Boolean;
begin
  Result := Netsh('advfirewall firewall show rule name="' + Name + '"');
end;

{ Este PC vai ser o servidor ScreenFlow (escolha da página do servidor). }
function HostsServer: Boolean;
begin
  Result := (ServerPage <> nil) and (ServerPage.SelectedValueIndex = 2);
end;

{ As regras de porta bastam: cada uma libera uma porta e só para o ScreenFlow.exe. A 1.5.0 traz a porta dos arquivos do
  chat (TCP 47803). O PC servidor recebe também as três portas do servidor (47810 a 47812). A regra geral antiga não pode
  continuar: enquanto ela existir, as regras são recriadas (um pedido de permissão, uma vez). }
function FirewallReady: Boolean;
begin
  Result := RuleExists(RuleMedia) and RuleExists(RuleControl) and RuleExists(RuleDiscovery) and RuleExists(RuleFiles)
            and ((not HostsServer) or (RuleExists(RuleServer) and RuleExists(RuleServerMedia) and RuleExists(RuleServerRoom)))
            and not RuleExists(LegacyRuleApp);
end;

function DeleteRule(const Name: String): String;
begin
  Result := 'netsh advfirewall firewall delete rule name="' + Name + '" >nul 2>&1 & ';
end;

function ReplaceRule(const Name, Details: String): String;
begin
  Result := 'netsh advfirewall firewall delete rule name="' + Name + '" >nul 2>&1 & ' +
            'netsh advfirewall firewall add rule name="' + Name + '" dir=in action=allow ' + Details + ' profile=any enable=yes >nul & ';
end;

{ Cria as regras de entrada com um único pedido de permissão (UAC). Se já existem, não pergunta nada. }
procedure ConfigureFirewall;
var
  Exe, Script: String;
  ResultCode: Integer;
begin
  if FirewallReady then
  begin
    Log('Regras do firewall já existem.');
    exit;
  end;
  Exe := ExpandConstant('{app}\{#MyAppExeName}');
  Script := ReplaceRule(RuleMedia, 'protocol=UDP localport={#MediaPort} program="' + Exe + '"') +
            ReplaceRule(RuleControl, 'protocol=TCP localport={#ControlPort} program="' + Exe + '"') +
            ReplaceRule(RuleDiscovery, 'protocol=UDP localport={#DiscoveryPort} program="' + Exe + '"') +
            ReplaceRule(RuleFiles, 'protocol=TCP localport={#FilePort} program="' + Exe + '"') +
            DeleteRule(LegacyRuleApp);
  { As do servidor só no PC servidor. Nos outros, ficam como estão (o app cuida delas quando o servidor liga ou desliga). }
  if HostsServer then
    Script := Script +
              ReplaceRule(RuleServer, 'protocol=TCP localport={#ServerControlPort} program="' + Exe + '"') +
              ReplaceRule(RuleServerMedia, 'protocol=UDP localport={#ServerMediaPort} program="' + Exe + '"') +
              ReplaceRule(RuleServerRoom, 'protocol=UDP localport={#ServerRoomPort} program="' + Exe + '"');
  Script := Script + 'exit /b 0';
  WizardForm.StatusLabel.Caption := CustomMessage('Opening');
  if not ShellExec('runas', ExpandConstant('{cmd}'), '/c ' + Script, '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    Log('Permissão para criar as regras do firewall recusada: ' + SysErrorMessage(ResultCode))
  else if FirewallReady then
    Log('Regras do firewall criadas.')
  else
    Log('As regras do firewall não foram confirmadas.');
end;

{ Tira todas as regras do ScreenFlow: as de porta, as do servidor, a geral antiga e, pelo caminho do programa, as que o app
  criou com portas mudadas nas Configurações (só regras deste ScreenFlow.exe; nenhuma de outro programa). }
{ Alguma regra de entrada aponta para este ScreenFlow.exe (ler as regras não pede permissão). }
function ProgramRulesExist(const Exe: String): Boolean;
var
  Path: String;
  ResultCode: Integer;
begin
  Path := Exe;
  StringChangeEx(Path, '''', '''''', True);
  Result := Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -Command "if (Get-NetFirewallApplicationFilter -Program ''' + Path + ''' -ErrorAction SilentlyContinue) { exit 0 } else { exit 1 }"',
    '', SW_HIDE, ewWaitUntilTerminated, ResultCode) and (ResultCode = 0);
end;

procedure RemoveFirewall;
var
  Exe, Script: String;
  ResultCode: Integer;
begin
  Exe := ExpandConstant('{app}\{#MyAppExeName}');
  { Sem nenhuma regra do ScreenFlow, não pede permissão à toa. }
  if not (RuleExists(RuleMedia) or RuleExists(RuleControl) or RuleExists(RuleDiscovery) or RuleExists(RuleFiles)
          or RuleExists(RuleServer) or RuleExists(LegacyRuleApp) or ProgramRulesExist(Exe)) then exit;
  Script := DeleteRule(RuleMedia) + DeleteRule(RuleControl) + DeleteRule(RuleDiscovery) + DeleteRule(RuleFiles) +
            DeleteRule(RuleServer) + DeleteRule(RuleServerMedia) + DeleteRule(RuleServerRoom) + DeleteRule(LegacyRuleApp) +
            'netsh advfirewall firewall delete rule name=all program="' + Exe + '" >nul 2>&1 & exit /b 0';
  ShellExec('runas', ExpandConstant('{cmd}'), '/c ' + Script, '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

{ ───────────── (1.4.1) Servidor ScreenFlow e VPN ───────────── }

// O texto dos termos em cor clara, para ler no fundo escuro: a cor vai dentro do próprio texto.
procedure LightTerms;
var
  I, C: Integer;
  Text, Rtf: String;
begin
  Text := WizardForm.LicenseMemo.Text;
  Rtf := '{\rtf1\ansi{\colortbl;\red230\green233\blue242;}\cf1\fs17 ';
  for I := 1 to Length(Text) do
  begin
    C := Ord(Text[I]);
    if (Text[I] = '\') or (Text[I] = '{') or (Text[I] = '}') then
      Rtf := Rtf + '\' + Text[I]
    else if C = 13 then
      Rtf := Rtf + '\par '
    else if C > 127 then
      Rtf := Rtf + '\u' + IntToStr(C) + '?'
    else if C <> 10 then
      Rtf := Rtf + Text[I];
  end;
  WizardForm.LicenseMemo.UseRichEdit := True;
  WizardForm.LicenseMemo.RTFText := AnsiString(Rtf + '}');
end;

procedure InitializeWizard;
begin
  LightTerms;
  ServerPage := CreateInputOptionPage(wpSelectTasks,
    CustomMessage('ServerTitle'), CustomMessage('ServerAsk'), CustomMessage('ServerHelp'),
    True, False);
  ServerPage.Add(CustomMessage('ServerDefault'));
  ServerPage.Add(CustomMessage('ServerJoin'));
  ServerPage.Add(CustomMessage('ServerHost'));
  ServerPage.SelectedValueIndex := 0;

  AddressPage := CreateInputQueryPage(ServerPage.ID,
    CustomMessage('JoinTitle'), CustomMessage('JoinAsk'), CustomMessage('JoinHelp'));
  AddressPage.Add(CustomMessage('JoinField'), False);

  SpeechPage := CreateDownloadPage(CustomMessage('SpeechTitle'), CustomMessage('SpeechHelp'), nil);
end;

{ ───────────── (2.1.1) Reconhecimento de fala ───────────── }

{ O mesmo pacote, endereço e conferência do app (speech_model.rs). }
const
  SpeechUrl = 'https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2';
  SpeechSha256 = 'a2bc508667e1016024d4a335627c1f3d866a0b9e70a2279fed299b18e756e3d1';
  SpeechFile = 'reconhecimento.tar.bz2';

function SpeechFolder: String;
begin
  Result := ExpandConstant('{localappdata}\ScreenFlow\transcricao\parakeet-v3');
end;

function SpeechInstalled: Boolean;
var
  Folder: String;
begin
  Folder := SpeechFolder;
  Result := FileExists(Folder + '\encoder.int8.onnx') and FileExists(Folder + '\decoder.int8.onnx')
    and FileExists(Folder + '\joiner.int8.onnx') and FileExists(Folder + '\tokens.txt');
end;

{ Falhou ou a pessoa parou: a instalação segue, e o app baixa depois em segundo plano. }
procedure DownloadSpeech;
begin
  SpeechPage.Clear;
  SpeechPage.Add(SpeechUrl, SpeechFile, SpeechSha256);
  SpeechPage.Show;
  try
    try
      SpeechPage.Download;
      SpeechReady := True;
    except
      Log('Reconhecimento de fala não baixado: ' + GetExceptionMessage);
      if not SpeechPage.AbortedByUser then
        SuppressibleMsgBox(CustomMessage('SpeechFail'), mbInformation, MB_OK, IDOK);
    end;
  finally
    SpeechPage.Hide;
  end;
end;

procedure InstallSpeech;
var
  ResultCode: Integer;
begin
  if not SpeechReady then exit;
  WizardForm.StatusLabel.Caption := CustomMessage('SpeechPrepare');
  if not Exec(ExpandConstant('{app}\ScreenFlow-Transcrever.exe'),
      'extrair "' + ExpandConstant('{tmp}\') + SpeechFile + '" "' + SpeechFolder + '"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode)
    or (ResultCode <> 0) then
    Log('O reconhecimento de fala não abriu; o ScreenFlow baixa depois.');
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (AddressPage <> nil) and (PageID = AddressPage.ID) and (ServerPage.SelectedValueIndex <> 1);
end;

{ Só letras, números, ponto, hífen, sublinhado e dois pontos (IP, nome do PC e porta), como o app aceita. }
function IsValidAddress(const Text: String): Boolean;
var
  I: Integer;
  C: Char;
begin
  Result := (Length(Text) > 0) and (Length(Text) <= 255);
  for I := 1 to Length(Text) do
  begin
    C := Text[I];
    if not (((C >= 'a') and (C <= 'z')) or ((C >= 'A') and (C <= 'Z')) or ((C >= '0') and (C <= '9'))
            or (C = '.') or (C = '-') or (C = '_') or (C = ':')) then
    begin
      Result := False;
      exit;
    end;
  end;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = wpReady) and not WizardSilent and WizardIsTaskSelected('transcricao') and not SpeechInstalled then
    DownloadSpeech;
  if (AddressPage <> nil) and (CurPageID = AddressPage.ID) then
  begin
    AddressPage.Values[0] := Trim(AddressPage.Values[0]);
    if not IsValidAddress(AddressPage.Values[0]) then
    begin
      MsgBox(CustomMessage('AddressMissing'), mbError, MB_OK);
      Result := False;
    end;
  end;
end;

{ O que o ScreenFlow faz quando abrir: os mesmos argumentos que a linha de comando aceita. }
function InstallerRequests: String;
begin
  Result := '';
  case ServerPage.SelectedValueIndex of
    1: Result := '--entrar-servidor ' + AddressPage.Values[0];
    2: Result := '--modo-servidor';
  end;
  { Na atualização silenciosa (pelo app), as tarefas lembradas da instalação anterior não pedem para instalar de novo. }
  if not WizardSilent then
  begin
    if WizardIsTaskSelected('tailscale') then Result := Result + ' --instalar-tailscale';
    if WizardIsTaskSelected('radmin') then Result := Result + ' --instalar-radmin';
  end;
  Result := Trim(Result);
end;

{ Fica num arquivo (e não nos argumentos do "Abrir o ScreenFlow"): vale mesmo se a pessoa desmarcar abrir agora. }
procedure SaveInstallerRequests;
var
  Requests, FileName: String;
begin
  Requests := InstallerRequests;
  if Requests = '' then exit;
  FileName := ExpandConstant('{#RequestsFile}');
  ForceDirectories(ExtractFileDir(FileName));
  if SaveStringToFile(FileName, Requests, False) then
    Log('Pedidos para o ScreenFlow: ' + Requests)
  else
    Log('Não deu para salvar os pedidos para o ScreenFlow.');
end;

{ Tira os arquivos da versão em C# antes de copiar os novos. Só sai o que o ScreenFlow.deps.json dela (a lista de tudo o que
  o .NET pôs na pasta) diz que é dela: nenhum outro arquivo da pasta é tocado. }
procedure RemoveDotNetApp;
var
  List: AnsiString;
  Names, Folder, Known: String;
  Found, Inner: TFindRec;
  Count: Integer;
begin
  Folder := ExpandConstant('{app}\');
  if not FileExists(Folder + 'ScreenFlow.deps.json') then exit;
  if not LoadStringFromFile(Folder + 'ScreenFlow.deps.json', List) then exit;
  Names := Lowercase(String(List));
  Count := 0;
  if FindFirst(Folder + '*', Found) then
  try
    repeat
      if Found.Attributes and FILE_ATTRIBUTE_DIRECTORY <> 0 then
      begin
        { As pastas dos idiomas ("pt-BR"): só os textos do .NET, e a pasta só sai se ficar vazia. }
        if (Found.Name <> '.') and (Found.Name <> '..') and FindFirst(Folder + Found.Name + '\*.resources.dll', Inner) then
        try
          repeat
            if Pos('/' + Lowercase(Inner.Name) + '"', Names) > 0 then DeleteFile(Folder + Found.Name + '\' + Inner.Name);
          until not FindNext(Inner);
        finally
          FindClose(Inner);
          RemoveDir(Folder + Found.Name);
        end;
      end
      else
      begin
        { Na lista, o nome aparece sozinho ("coreclr.dll") ou no fim de um caminho ("lib/net10.0/ScreenFlow.Core.dll"). }
        Known := Lowercase(Found.Name) + '"';
        if (Pos('"' + Known, Names) > 0) or (Pos('/' + Known, Names) > 0) then
        begin
          if DeleteFile(Folder + Found.Name) then Count := Count + 1
          else Log('Não saiu: ' + Found.Name);
        end;
      end;
    until not FindNext(Found);
  finally
    FindClose(Found);
  end;
  DeleteFile(Folder + 'ScreenFlow.dll');
  DeleteFile(Folder + 'ScreenFlow.runtimeconfig.json');
  DeleteFile(Folder + 'ScreenFlow.deps.json');
  Log('Versão em C#: ' + IntToStr(Count) + ' arquivos do .NET removidos.');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then RemoveDotNetApp;
  if (CurStep = ssPostInstall) and not WizardSilent then
  begin
    ForceDirectories(ExpandConstant('{localappdata}\ScreenFlow'));
    SaveStringToFile(ExpandConstant('{#TermsFile}'), '1', False);
  end;
  if (CurStep = ssPostInstall) and not WizardSilent then
  begin
    { Quem desmarcou: o app não baixa sozinho (o botão "Transcrever" ainda pergunta e baixa). }
    if WizardIsTaskSelected('transcricao') then
      DeleteFile(ExpandConstant('{localappdata}\ScreenFlow\sem-transcricao.txt'))
    else
      SaveStringToFile(ExpandConstant('{localappdata}\ScreenFlow\sem-transcricao.txt'), '1', False);
    InstallSpeech;
    { (2.1.1) O idioma escolhido aqui: o app lê ao abrir e apaga o arquivo. A atualização silenciosa não mexe (vale o
      que a pessoa escolheu dentro do app). }
    if not WizardSilent then
    begin
      ForceDirectories(ExpandConstant('{localappdata}\ScreenFlow'));
      if ActiveLanguage = 'english' then
        SaveStringToFile(ExpandConstant('{localappdata}\ScreenFlow\idioma.txt'), 'en', False)
      else
        SaveStringToFile(ExpandConstant('{localappdata}\ScreenFlow\idioma.txt'), 'pt', False);
    end;
  end;
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('firewall') then
      ConfigureFirewall;
    SaveInstallerRequests;
  end;
end;

{ O serviço da rede privada roda como SYSTEM em Arquivos de Programas e este desinstalador não é administrador: pede a permissão do
  Windows (UAC) para o próprio ScreenFlow.exe, que ainda está no disco neste passo, remover o serviço, a regra de firewall e o adaptador.
  Se a pessoa recusar (ou a desinstalação for silenciosa), o serviço fica e a mensagem diz como tirar. }
procedure RemovePrivateNetworkService;
var
  ResultCode: Integer;
begin
  if not RegKeyExists(HKLM, 'SYSTEM\CurrentControlSet\Services\ScreenFlowNetwork') then exit;
  if UninstallSilent then
  begin
    Log('Rede privada: o serviço continua instalado (a desinstalação silenciosa não pede permissão de administrador).');
    exit;
  end;
  { A versão em Rust não tem esse serviço: aqui sai o que a 1.8.5 deixou, com os mesmos nomes do ServiceSetup.cs dela. }
  if ShellExec('runas', ExpandConstant('{cmd}'),
      '/c sc stop ScreenFlowNetwork >nul 2>&1 & ping -n 6 127.0.0.1 >nul & sc delete ScreenFlowNetwork >nul 2>&1 & ' +
      'netsh advfirewall firewall delete rule name="ScreenFlow Network (serviço)" >nul 2>&1 & ' +
      'rmdir /s /q "%ProgramFiles%\ScreenFlow Network" & rmdir /s /q "%ProgramData%\ScreenFlow\Network" & exit /b 0',
      '', SW_HIDE, ewWaitUntilTerminated, ResultCode) and not RegKeyExists(HKLM, 'SYSTEM\CurrentControlSet\Services\ScreenFlowNetwork') then
    Log('Rede privada: serviço removido.')
  else
    MsgBox(CustomMessage('ServiceStays'), mbInformation, MB_OK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    RemovePrivateNetworkService;
    RemoveFirewall;
  end;
  { O valor que o app grava no Perfil também sai (senão o Windows tentaria abrir um ScreenFlow que não existe mais). }
  if CurUninstallStep = usPostUninstall then
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'ScreenFlow');
end;
