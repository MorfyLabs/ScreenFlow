#!/bin/sh
# Abre o APK num emulador, passa pelas cinco abas, sai, volta e confere se o app continua de pé (pega o "abre e fecha").
set -u
pkg=com.morfy3d.screenflow
# Logo após ligar o Android ainda está iniciando os próprios serviços.
sleep 30
# O APK já vem com o login do servidor: o teste não pode conectar nele. Corta a rede do emulador (o adb não usa a rede dele).
adb root > /dev/null 2>&1
timeout 60 adb wait-for-device
adb shell "iptables -I OUTPUT ! -o lo -j DROP && ip6tables -I OUTPUT ! -o lo -j DROP" || { echo "FALHA: não consegui cortar a rede do emulador"; exit 1; }
adb install -r ScreenFlow-Android.apk || exit 1
# Controle: um app do próprio Android desenhando a tela. Se o emulador cair aqui, o problema não é o ScreenFlow.
adb shell am start -W -a android.settings.SETTINGS > /dev/null
sleep 10
adb shell true || { echo "FALHA: o emulador caiu abrindo os Ajustes do Android"; sudo -n dmesg | tail -15; exit 1; }
echo "OK: o emulador desenhou os Ajustes do Android"
adb shell input keyevent KEYCODE_HOME
adb logcat -c
# Gravado ao vivo: se o emulador morrer, sobra o log até aquele instante.
adb logcat > logcat.txt 2>&1 &

# O emulador às vezes morre sozinho; sem isto o teste ficava esperando até o limite do job.
responds() {
  for attempt in 1 2 3; do
    timeout 30 adb shell true > /dev/null 2>&1 && return 0
    echo "(o emulador não respondeu, tentativa $attempt: reconectando)"
    adb reconnect offline > /dev/null 2>&1
    timeout 30 adb wait-for-device > /dev/null 2>&1
  done
  return 1
}
device_ok() {
  if ! responds; then
    echo "FALHA: o emulador morreu ($1)."
    echo "--- processo do emulador:"; pgrep -af qemu-system || echo "não está mais rodando"
    echo "--- sistema do runner:"; sudo -n dmesg 2>&1 | tail -15
    echo "--- memória:"; free -m
    echo "--- falhas do emulador:"; ls -la /tmp/android-runner /tmp/android-runner/emu-crash* 2>/dev/null | head -20
    echo "--- fim do log do Android:"; tail -60 logcat.txt
    exit 1
  fi
}

# Toca no centro do elemento com esse texto ou descrição (se existir na tela).
tap() {
  device_ok "antes de tocar em $1"
  adb shell rm -f /sdcard/ui.xml
  adb shell uiautomator dump /sdcard/ui.xml
  bounds=$(adb shell cat /sdcard/ui.xml | tr '>' '\n' | grep -E "(text|content-desc)=\"$1\"" | head -1 | sed -n 's/.*bounds="\[\([0-9]*\),\([0-9]*\)\]\[\([0-9]*\),\([0-9]*\)\]".*/\1 \2 \3 \4/p')
  if [ -z "$bounds" ]; then
    if [ "${2:-}" = "optional" ]; then echo "(opcional) '$1' não está na tela"; return 0; fi
    echo "FALTOU: não achei '$1' na tela"
    missing=$((missing + 1))
    adb shell dumpsys window | grep -E "mCurrentFocus|mFocusedApp"
    echo "Textos na tela:"
    adb shell cat /sdcard/ui.xml 2>/dev/null | tr '>' '\n' | grep -oE '(text|content-desc)="[^"]+"' | head -40
    return 1
  fi
  set -- $bounds
  adb shell input tap $((($1 + $3) / 2)) $((($2 + $4) / 2))
  sleep 3
}
# Rola a tela até o texto aparecer e toca nele (o emulador é pequeno).
tap_scrolling() {
  for try in 1 2 3 4 5 6; do
    adb shell rm -f /sdcard/ui.xml
    adb shell uiautomator dump /sdcard/ui.xml
    adb shell cat /sdcard/ui.xml | grep -qE "(text|content-desc)=\"$1\"" && break
    adb shell input swipe 160 480 160 220 300
    sleep 1
  done
  tap "$1"
}
# A primeira miniatura do seletor do Android. O toque vai no canto de baixo, à esquerda: no de cima há um botão de ampliar
# que abre a galeria em vez de escolher a imagem.
tap_thumb() {
  adb shell rm -f /sdcard/ui.xml
  adb shell uiautomator dump /sdcard/ui.xml
  # "Recentes" vem vazio neste emulador: entra na pasta Downloads pelo menu do seletor.
  if ! adb shell cat /sdcard/ui.xml | grep -q 'id/icon_thumb"'; then
    tap "Show roots"
    tap "Downloads"
    adb shell rm -f /sdcard/ui.xml
    adb shell uiautomator dump /sdcard/ui.xml
  fi
  bounds=$(adb shell cat /sdcard/ui.xml | tr '>' '\n' | grep -E 'id/icon_thumb"|content-desc="smoke-foto.png,' | head -1 | sed -n 's/.*bounds="\[\([0-9]*\),\([0-9]*\)\]\[\([0-9]*\),\([0-9]*\)\]".*/\1 \2 \3 \4/p')
  if [ -z "$bounds" ]; then echo "FALTOU: nenhuma imagem no seletor"; missing=$((missing + 1)); return 0; fi
  set -- $bounds
  adb shell input tap $(((3 * $1 + $3) / 4)) $((($2 + 3 * $4) / 4))
  sleep 3
}
shot() { adb exec-out screencap -p > "smoke-$1.png" || true; }
missing=0
alive() {
  device_ok "$1"
  if ! adb shell pidof $pkg > /dev/null; then
    sleep 2
    grep -E "AndroidRuntime|monodroid|mono-rt|DOTNET|FATAL|Exception|screenflow" logcat.txt | tail -150
    echo "FALHA: o app fechou ($1)"; exit 1
  fi
}

adb shell am start -W -n $pkg/$pkg.MainActivity
sleep 25
alive "ao abrir"
shot 0-boas-vindas
# O Android mostra os botões de diálogo em maiúsculas.
# O diálogo de boas-vindas só aparece na primeira abertura: não é erro se não estiver lá.
tap "(Começar|COMEÇAR)" optional
for tab in Computadores Rede Conversas Mais Início; do
  tap "$tab"
  alive "na aba $tab"
  shot "aba-$tab"
  if [ "$tab" = "Conversas" ]; then
    # A aba tem as conversas diretas e a lista de servidores (sem chat geral).
    tap "Servidores" optional
    alive "na lista de servidores"
    shot servidores
  fi
done
# Foto de perfil: escolhe uma imagem (um print do próprio emulador) e passa pelo ajuste.
adb shell screencap -p /sdcard/Download/smoke-foto.png
adb shell am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d file:///sdcard/Download/smoke-foto.png > /dev/null
adb shell content call --uri content://media --method scan_volume --arg external_primary > /dev/null 2>&1 || true
tap "Seu perfil" optional
tap "Trocar foto" optional
shot seletor
tap_thumb
# Se o seletor do Android continuar na frente, volta para o app.
adb shell dumpsys window | grep mCurrentFocus | grep -q $pkg || adb shell input keyevent KEYCODE_BACK
sleep 3
alive "ao escolher a foto"
shot editor
adb shell input swipe 160 250 110 300 300
tap "Girar"
alive "no ajuste da foto"
shot editor-girado
tap "Usar foto"
alive "ao usar a foto"
shot perfil-com-foto
tap "Ajustar foto" optional
alive "ao ajustar de novo"
shot ajustar-de-novo
adb shell input keyevent KEYCODE_BACK
sleep 2
# Sai (é quando o ícone do tema é aplicado) e volta pelo atalho da gaveta.
adb shell input keyevent KEYCODE_HOME
sleep 4
adb shell monkey -p $pkg -c android.intent.category.LAUNCHER 1 > /dev/null 2>&1 || { echo "FALHA: sem atalho na gaveta"; exit 1; }
sleep 5
alive "ao voltar"
# O serviço de toque (controle pelo PC) precisa ligar sem derrubar o app.
adb shell settings put secure enabled_accessibility_services $pkg/com.morfy3d.screenflow.RemoteTouchService
adb shell settings put secure accessibility_enabled 1
sleep 4
alive "ao ligar o serviço de acessibilidade"
# Só a lista dos serviços ligados de fato ("Bound services") vale: a dos habilitados repete o que acabamos de escrever.
adb shell dumpsys accessibility > acessibilidade.txt
grep -E "Bound services|Enabled services|Binding services|Crashed services" acessibilidade.txt
grep "Bound services" acessibilidade.txt | grep -q "controlar o celular pelo PC\|RemoteTouchService" || { echo "FALHA: o serviço de toque não ligou"; head -60 acessibilidade.txt; exit 1; }
# Transmitir a tela e usar o aviso com botões (permissões dadas por fora para não depender dos diálogos do Android).
adb shell pm grant $pkg android.permission.POST_NOTIFICATIONS > /dev/null 2>&1 || true
adb shell pm grant $pkg android.permission.RECORD_AUDIO > /dev/null 2>&1 || true
adb shell appops set $pkg PROJECT_MEDIA allow > /dev/null 2>&1 || true
# Abre a tela de transmitir pelo mesmo caminho do aviso "Transmitir de novo".
adb shell am start -W -n $pkg/$pkg.MainActivity --es screenflow.action transmitir > /dev/null
sleep 3
shot tela-transmitir
# Liga o microfone para o aviso ter os quatro botões.
tap "Microfone"
tap_scrolling "Começar a transmitir"
tap "(Start now|Start|Iniciar agora)" optional
sleep 5
alive "ao começar a transmitir"
shot transmitindo
adb shell cmd statusbar expand-notifications
sleep 3
shot aviso
tap "(Microfone|Mic mudo)"
alive "ao usar o microfone do aviso"
shot aviso-mudo
tap "(Pausar|Continuar)" optional
alive "ao pausar pelo aviso"
shot aviso-pausado
tap "Parar"
sleep 2
alive "ao parar pelo aviso"
shot aviso-encerrado
adb shell cmd statusbar collapse
sleep 2
# Um convite de fora pede confirmação em vez de conectar sozinho.
adb shell am start -W -a android.intent.action.VIEW -d "screenflow://assistir/192.168.250.250:47801" $pkg
sleep 4
alive "ao abrir um link"
shot link
sleep 2
if grep -E "FATAL EXCEPTION|Unhandled Exception|Bad notification|Couldn't inflate|RemoteViews\$ActionException" logcat.txt; then echo "FALHA: exceção no log"; exit 1; fi
if [ "$missing" -gt 0 ]; then
  # As fotos vão no log (base64) para dar para ver a tela sem baixar o artefato.
  for f in smoke-0-boas-vindas.png smoke-aba-Mais.png; do
    [ -f "$f" ] && { echo "=== FOTO $f"; base64 "$f"; echo "=== FIM $f"; }
  done
  grep -E "monodroid|mono-rt|DOTNET|Exception|screenflow" logcat.txt | tail -80
  echo "FALHA: $missing elemento(s) não encontrados"; exit 1
fi
# TEMPORÁRIO (imagem do README; sai antes de juntar): telas em tamanho de aparelho real, depois de todos os testes.
adb shell wm size 1080x2340; adb shell wm density 420
adb shell settings put global sysui_demo_allowed 1
demo() { adb shell am broadcast -a com.android.systemui.demo -e command "$@" > /dev/null; }
demo enter; demo clock -e hhmm 1124; demo battery -e level 100 -e plugged false; demo notifications -e visible false; demo network -e wifi show -e level 4
adb shell pm clear $pkg
adb shell am start -W -n $pkg/$pkg.MainActivity
sleep 25
tap "Android SDK built for x86_64" optional
adb shell input keyevent KEYCODE_MOVE_END
for i in $(seq 1 40); do adb shell input keyevent KEYCODE_DEL; done
adb shell input text Kayky
tap "(Começar|COMEÇAR)" optional
sleep 4
shot readme-inicio
tap "Mais" optional; shot readme-mais
tap "Conversas" optional; shot readme-conversas
adb shell am start -W -n $pkg/$pkg.MainActivity --es screenflow.action transmitir > /dev/null
sleep 3
shot readme-transmitir
echo "OK: o app abriu, navegou pelas abas e continua aberto"
