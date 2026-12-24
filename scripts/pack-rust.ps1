# Junta numa pasta tudo o que o ScreenFlow em Rust precisa para abrir: o ScreenFlow.exe já compilado, as DLLs do FFmpeg
# (scripts/fetch-ffmpeg.ps1), as do scripts/fetch-native.ps1 e as licenças. É o que o instalador e a versão de teste levam.
# Com -Version, confere se é essa mesma versão que está no código: o atualizador se guia por ela.
param(
    [string]$Destination = (Join-Path $PSScriptRoot "..\artifacts\publish"),
    [string]$Version = ""
)
$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")

if ($Version) {
    $places = @{
        "rust/crates/screenflow-app/Cargo.toml" = '(?m)^version = "([^"]+)"'
        "rust/crates/screenflow-session/src/lib.rs" = 'DISPLAY_VERSION: &str = "([^"]+)"'
        "rust/crates/screenflow-server/src/options.rs" = 'DISPLAY_VERSION: &str = "([^"]+)"'
    }
    foreach ($place in $places.GetEnumerator()) {
        $found = [regex]::Match((Get-Content (Join-Path $root $place.Key) -Raw), $place.Value).Groups[1].Value
        if ($found -ne $Version) { throw "A versão em $($place.Key) é '$found', e não '$Version'. Mude lá antes de lançar." }
    }
}

if (Test-Path $Destination) { Remove-Item $Destination -Recurse -Force }
New-Item -ItemType Directory -Force -Path (Join-Path $Destination "ffmpeg"), (Join-Path $Destination "licenses") | Out-Null
Copy-Item (Join-Path $root "rust/target/release/ScreenFlow.exe") $Destination
Copy-Item (Join-Path $root "rust/target/release/ScreenFlow-Transcrever.exe") $Destination
Copy-Item (Join-Path $root "installer/licencas/*") (Join-Path $Destination "licenses")
Copy-Item (Join-Path $root "LICENSE") (Join-Path $Destination "licenses/ScreenFlow-LICENSE.txt")
Copy-Item (Join-Path $root "TERMOS.md") (Join-Path $Destination "licenses/ScreenFlow-TERMOS.txt")
Copy-Item (Join-Path $root "TERMS.md") (Join-Path $Destination "licenses/ScreenFlow-TERMS.txt")
Copy-Item (Join-Path $root "third_party/native/*.dll") $Destination
Copy-Item (Join-Path $root "third_party/native/licenses/*") (Join-Path $Destination "licenses")
Copy-Item (Join-Path $root "rust/crates/screenflow-app/assets/fonts/OFL.txt") (Join-Path $Destination "licenses/Inter-OFL.txt")
# O app só usa estas quatro bibliotecas do FFmpeg.
foreach ($name in "avcodec", "avutil", "swscale", "swresample") {
    Copy-Item (Join-Path $root "third_party/ffmpeg/bin/$name-*.dll") (Join-Path $Destination "ffmpeg")
}
Copy-Item (Join-Path $root "third_party/ffmpeg/*.txt") (Join-Path $Destination "ffmpeg")

foreach ($file in "ScreenFlow.exe", "ScreenFlow-Transcrever.exe", "rnnoise.dll", "onnxruntime.dll", "ffmpeg/avcodec-61.dll", "ffmpeg/avutil-59.dll", "ffmpeg/swscale-8.dll", "ffmpeg/swresample-5.dll") {
    if (-not (Test-Path (Join-Path $Destination $file))) { throw "Faltou $file no que vai para o instalador." }
}
# A lista que o "Reparar arquivos" do app confere (sha256 e caminho de cada arquivo instalado).
$base = (Resolve-Path $Destination).Path.TrimEnd('\') + '\'
$lines = Get-ChildItem $Destination -Recurse -File | ForEach-Object {
    "{0}  {1}" -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.FullName.Substring($base.Length).Replace('\', '/')
}
[IO.File]::WriteAllLines((Join-Path $base "arquivos.sha256"), [string[]]$lines)

Get-ChildItem $Destination -Recurse -File | ForEach-Object { Write-Host ("{0,12}  {1}" -f $_.Length, $_.Name) }
