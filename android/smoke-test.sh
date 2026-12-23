#!/bin/sh
# Abre o APK num emulador, passa pelas cinco abas, sai, volta e confere se o app continua de pé (pega o "abre e fecha").
set -u
pkg=com.morfy3d.screenflow
adb install -r ScreenFlow-Android.apk || exit 1
adb logcat -c

# Toca no centro do elemento com esse texto ou descrição (se existir na tela).
tap() {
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
shot() { adb exec-out screencap -p > "smoke-$1.png" || true; }
missing=0
alive() {
  if ! adb shell pidof $pkg > /dev/null; then
    adb logcat -d > logcat.txt || true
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
# Sai (é quando o ícone do tema é aplicado) e volta pelo atalho da gaveta.
adb shell input keyevent KEYCODE_HOME
sleep 4
adb shell monkey -p $pkg -c android.intent.category.LAUNCHER 1 > /dev/null 2>&1 || { echo "FALHA: sem atalho na gaveta"; exit 1; }
sleep 5
alive "ao voltar"
# Um convite de fora pede confirmação em vez de conectar sozinho.
adb shell am start -W -a android.intent.action.VIEW -d "screenflow://assistir/192.168.250.250:47801" $pkg
sleep 4
alive "ao abrir um link"
shot link
adb logcat -d > logcat.txt || true
if grep -E "FATAL EXCEPTION|Unhandled Exception" logcat.txt; then echo "FALHA: exceção no log"; exit 1; fi
if [ "$missing" -gt 0 ]; then
  # As fotos vão no log (base64) para dar para ver a tela sem baixar o artefato.
  for f in smoke-0-boas-vindas.png smoke-aba-Mais.png; do
    [ -f "$f" ] && { echo "=== FOTO $f"; base64 "$f"; echo "=== FIM $f"; }
  done
  grep -E "monodroid|mono-rt|DOTNET|Exception|screenflow" logcat.txt | tail -80
  echo "FALHA: $missing elemento(s) não encontrados"; exit 1
fi
echo "OK: o app abriu, navegou pelas abas e continua aberto"
