# ScreenFlow no celular (Android)

Aplicativo nativo Android (.NET 10) para o ScreenFlow 2.x: assistir e controlar o PC, transmitir o celular, salas, mensagens, voz e arquivos, com a logo, as cores e a fonte do app do PC.

## Estado desta versão

**2.0.0 (versionCode 6).** O que funciona, o que é parcial e o que não existe está em [docs/MOBILE_CHECKLIST.md](../docs/MOBILE_CHECKLIST.md). As notas da versão estão em [docs/NOTAS-ANDROID-2.0.0.md](../docs/NOTAS-ANDROID-2.0.0.md).

A lógica foi testada no Linux (inclusive contra o servidor Rust). As telas e as peças do Android **precisam ser conferidas em um celular de verdade**.

## Conectar ao PC

1. Celular e PC na mesma rede (ou VPN, ou um servidor ScreenFlow configurado nos dois).
2. Comece a transmitir no PC.
3. No celular, **Computadores** mostra quem respondeu. Se não aparecer, use **Por endereço**.
4. Na primeira vez, compare o código de identidade com o do PC e informe o PIN, se houver.

## Atualizações pelo aplicativo

Na tela **Mais → Configurações → Aplicativo**:

1. Toque em **Procurar atualização**. O app consulta a última release pública de `Morfy3D/ScreenFlow`.
2. Se existir uma versão superior, o app mostra a versão e o tamanho publicados.
3. Toque em **Baixar e instalar**. O download é feito por HTTPS e comparado com o asset `ScreenFlow-Android.apk.sha256`.
4. Depois da validação do hash, package id e versão interna, o app abre a instalação oficial do Android.
5. Confirme a atualização na janela do sistema. O Android pode pedir uma vez que o usuário permita instalações originadas pelo ScreenFlow nas configurações do aparelho.

O atualizador usa os três assets publicados na release mais recente:

- `ScreenFlow-Android.apk`
- `ScreenFlow-Android.apk.sha256`
- `ScreenFlow-Android-version.json`

### Limitações obrigatórias do Android

- O ScreenFlow não desinstala a si mesmo nem instala APK silenciosamente. Um app comum usa o PackageInstaller e o Android apresenta a confirmação do sistema.
- A atualização é feita **por cima** da instalação atual. O Android preserva os dados quando package id, versionCode crescente e certificado de assinatura correspondem.
- Todas as versões distribuídas precisam usar o mesmo keystore de release. Se a chave for perdida ou trocada, o Android não aceita atualizar a instalação existente.
- A chave de release é configurada em GitHub Actions Secrets; nunca deve ser commitada no repositório.

### Configurar a assinatura fixa no GitHub

No repositório `Morfy3D/ScreenFlow`, abra **Settings → Secrets and variables → Actions** e crie os quatro repository secrets:

| Secret | Conteúdo |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | Keystore PKCS#12 em Base64, em uma única linha |
| `ANDROID_KEYSTORE_PASSWORD` | Senha da keystore |
| `ANDROID_KEY_ALIAS` | Alias da chave |
| `ANDROID_KEY_PASSWORD` | Senha da chave |

O workflow Android valida a keystore antes de publicar. Builds de Pull Request podem usar a chave temporária do runner apenas para teste; builds de `main`, release e workflow_dispatch exigem os quatro secrets e publicam APK assinado com a chave fixa.

**Migração inicial da versão 0.3.0:** ela foi distribuída com uma assinatura temporária do CI. Ela não tem o certificado da nova keystore permanente. Portanto, para instalar a primeira versão assinada permanentemente, é necessário desinstalar a 0.3.0 e instalar a nova 0.4.0. Essa primeira remoção apaga os dados locais do app; depois que a 0.4.0 assinada estiver instalada, as atualizações seguintes serão feitas por cima e preservarão os dados.

Guarde uma cópia privada do arquivo PKCS#12 e de suas senhas. Não envie o keystore ao GitHub como arquivo do repositório e não o inclua nos artefatos públicos.


## Compilar

Precisa de .NET SDK 10 com o workload Android, JDK 17 ou mais novo e o Android SDK (platform 36, build-tools 36).

```bash
dotnet workload install android
```

```bash
dotnet build android/ScreenFlow.Android -t:InstallAndroidDependencies -f net10.0-android -p:AndroidSdkDirectory=$HOME/android-sdk -p:AcceptAndroidSDKLicenses=True
```

APK de teste:

```bash
dotnet build android/ScreenFlow.Android -c Debug -p:AndroidSdkDirectory=$HOME/android-sdk
```

APK de release (assinado com a chave de teste se nenhuma for informada):

```bash
dotnet publish android/ScreenFlow.Android -c Release -f net10.0-android -p:AndroidSdkDirectory=$HOME/android-sdk -o out
```

Gerar a chave fixa (uma vez só, guardada fora do repositório):

```bash
keytool -genkeypair -v -storetype PKCS12 -keystore ~/screenflow-release.p12 -alias screenflow -keyalg RSA -keysize 4096 -validity 10000
```

APK assinado com ela (o `env:` lê a senha da variável de ambiente, sem escrevê-la no comando):

```bash
dotnet publish android/ScreenFlow.Android -c Release -f net10.0-android -p:AndroidSdkDirectory=$HOME/android-sdk -p:AndroidKeyStore=true -p:AndroidSigningKeyStore=$HOME/screenflow-release.p12 -p:AndroidSigningKeyAlias=screenflow -p:AndroidSigningStorePass=env:SCREENFLOW_KEY_PASSWORD -p:AndroidSigningKeyPass=env:SCREENFLOW_KEY_PASSWORD -o out
```

Testes da lógica (o teste com servidor só roda se `SCREENFLOW_SERVIDOR` apontar para o `screenflow-servidor` compilado):

```bash
dotnet test android/ScreenFlow.Mobile.Tests
```

O workflow `Android` do GitHub roda os testes, gera o APK e o abre num emulador (API 34), passando pelas cinco abas. Emulador não substitui teste em aparelho.

## Código

- `ScreenFlow.Core/`: protocolo e segurança. O PC é escrito em Rust: mudanças de protocolo lá precisam ser repetidas aqui.
- `ScreenFlow.Mobile/`: a lógica do app, sem nada do Android (sessões, sala, arquivos, chamadas, configurações). É o que os testes cobrem.
- `ScreenFlow.Android/Platform/`: MediaCodec, captura de tela e câmera, áudio, serviços, notificações, atualização.
- `ScreenFlow.Android/Ui/`: as telas.
