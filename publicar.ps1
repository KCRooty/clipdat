# Compila la version final y deja en target/publicar el zip y su SHA-256.
# Comprueba que el exe no pida bibliotecas de fuera ni lleve rutas del PC donde se compila.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$env:RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=. --remap-path-prefix=$PSScriptRoot=clipdat"
$env:CARGO_TARGET_DIR = "$PSScriptRoot\target\publicar\obj"
cargo build --release
if ($LASTEXITCODE) { exit 1 }
$exe = "$env:CARGO_TARGET_DIR\release\clipdat.exe"
$v = (Get-Item $exe).VersionInfo.ProductVersion.Trim()
$text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($exe))
foreach ($p in $env:USERPROFILE, $env:USERPROFILE.Replace('\', '/')) {
    if ($text.Contains($p, 'OrdinalIgnoreCase')) { throw "El exe lleva dentro la ruta $p" }
}
if ($text -match '(VCRUNTIME140|libgcc_s|libwinpthread|libstdc)[\w.+-]*\.dll') { throw "El exe necesita $($Matches[0])" }
$out = "$PSScriptRoot\target\publicar"
$zip = "$out\Clipdat-$v-windows-x64.zip"
Compress-Archive -Force -Path $exe, LICENSE, README.md, CHANGELOG.md -DestinationPath $zip
$h = (Get-FileHash $zip).Hash.ToLower()
"$h  $(Split-Path $zip -Leaf)" | Set-Content "$out\SHA256.txt"
"$zip  $([math]::Round((Get-Item $zip).Length / 1MB, 1)) MB  $h"
