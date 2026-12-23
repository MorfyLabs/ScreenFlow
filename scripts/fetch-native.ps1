# Baixa as duas DLLs que o ScreenFlow em Rust carrega ao lado do programa, dos pacotes oficiais do NuGet e com o SHA-256
# conferido (os mesmos pacotes da 1.8.5): rnnoise.dll (cancelamento de ruído) e onnxruntime.dll (fundo da câmera).
param([string]$Destination = (Join-Path $PSScriptRoot "..\third_party\native"))
$ErrorActionPreference = "Stop"

$packages = @(
    @{
        Id = "yellowdogman.rrnoise.net"; Version = "0.1.9"
        Sha256 = "87d80ab74efe86f89f7f963937d675cc7b01f68a617a3a9baede4ab0fb793f14"
        Files = @{ "runtimes/win-x64/native/rnnoise.dll" = "rnnoise.dll" }
    },
    @{
        Id = "microsoft.ml.onnxruntime"; Version = "1.29.0"
        Sha256 = "4557021fec4da3924e2e12ff44b1cc50b176de0d2c5c7daa89ab11c208b3a454"
        Files = @{
            "runtimes/win-x64/native/onnxruntime.dll" = "onnxruntime.dll"
            "LICENSE" = "licenses/OnnxRuntime-LICENSE.txt"
            "ThirdPartyNotices.txt" = "licenses/OnnxRuntime-ThirdPartyNotices.txt"
        }
    }
)

New-Item -ItemType Directory -Force -Path (Join-Path $Destination "licenses") | Out-Null
foreach ($package in $packages) {
    $name = "$($package.Id).$($package.Version)"
    $zip = Join-Path ([IO.Path]::GetTempPath()) "$name.zip"
    Write-Host "Baixando $name..."
    Invoke-WebRequest -Uri "https://api.nuget.org/v3-flatcontainer/$($package.Id)/$($package.Version)/$name.nupkg" -OutFile $zip -MaximumRetryCount 3 -RetryIntervalSec 5
    $hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    if ($hash -ne $package.Sha256) { throw "$name não confere: esperado $($package.Sha256), veio $hash" }
    $extract = Join-Path ([IO.Path]::GetTempPath()) "$name-extract"
    if (Test-Path $extract) { Remove-Item $extract -Recurse -Force }
    Expand-Archive $zip -DestinationPath $extract
    foreach ($file in $package.Files.GetEnumerator()) {
        Copy-Item (Join-Path $extract $file.Key) (Join-Path $Destination $file.Value) -Force
    }
}
Get-ChildItem $Destination -Recurse -File | ForEach-Object { Write-Host "  $($_.Name)" }

# A biblioteca do reconhecimento de fala (sherpa-onnx), que o ScreenFlow-Transcrever liga por dentro: baixada aqui para ser
# conferida, e a compilação usa este arquivo (SHERPA_ONNX_ARCHIVE_DIR) em vez de baixar sozinha.
$version = "2.0.4"
$sha256 = "e20324f24f74efd6977b7b17bd21f0304e019c49f57f03fc81b40302c29a2be3"
$sherpa = Join-Path $Destination "sherpa"
$archive = Join-Path $sherpa "sherpa-onnx-v$version-win-x64-static-MT-Release-lib.tar.bz2"
New-Item -ItemType Directory -Force -Path $sherpa | Out-Null
if (-not (Test-Path $archive)) {
    Write-Host "Baixando o sherpa-onnx $version..."
    Invoke-WebRequest -Uri "https://github.com/k2-fsa/sherpa-onnx/releases/download/v$version/$(Split-Path $archive -Leaf)" -OutFile $archive -MaximumRetryCount 3 -RetryIntervalSec 5
}
$hash = (Get-FileHash $archive -Algorithm SHA256).Hash.ToLower()
if ($hash -ne $sha256) { Remove-Item $archive; throw "O sherpa-onnx não confere: esperado $sha256, veio $hash" }
$env:SHERPA_ONNX_ARCHIVE_DIR = (Resolve-Path $sherpa).Path
if ($env:GITHUB_ENV) { "SHERPA_ONNX_ARCHIVE_DIR=$env:SHERPA_ONNX_ARCHIVE_DIR" | Out-File -Encoding utf8 -Append $env:GITHUB_ENV }
