#!/bin/sh
# Abre o APK num emulador, passa pelas cinco abas, sai, volta e confere se o app continua de pé (pega o "abre e fecha").
set -u
pkg=com.morfy3d.screenflow
adb install -r ScreenFlow-Android.apk || exit 1
adb logcat -c

# Toca no centro do elemento com esse texto ou descrição (se existir na tela).
tap() {
  adb shell uiautomator dump /sdcard/ui.xml > /dev/null 2>&1 || return 1
  bounds=$(adb shell cat /sdcard/ui.xml | tr '>' '\n' | grep -E "(text|content-desc)=\"$1\"" | head -1 | sed -n 's/.*bounds="\[\([0-9]*\),\([0-9]*\)\]\[\([0-9]*\),\([0-9]*\)\]".*/\1 \2 \3 \4/p')
  [ -n "$bounds" ] || { echo "AVISO: não achei '$1' na tela"; return 1; }
  set -- $bounds
  adb shell input tap $((($1 + $3) / 2)) $((($2 + $4) / 2))
  sleep 3
}
shot() { adb exec-out screencap -p > "smoke-$1.png" || true; }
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
tap "Começar"
for tab in Computadores Rede Sala Mais Início; do
  tap "$tab"
  alive "na aba $tab"
  shot "aba-$tab"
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
echo "OK: o app abriu, navegou e continua aberto"
