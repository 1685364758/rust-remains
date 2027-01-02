#requires -Version 7.4
[CmdletBinding()]
param(
    [string] $Packs = '.build/play',
    [string] $Bindgen = '.tool/wasm-bindgen.exe',
    [string] $Site = '.build/site',
    [switch] $Solo,
    [switch] $Optimized
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$previous = @{
    CC_wasm32_unknown_unknown = $env:CC_wasm32_unknown_unknown
    AR_wasm32_unknown_unknown = $env:AR_wasm32_unknown_unknown
    CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS = $env:CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS
}
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    $data = "$site/data"
    $names = 'gameplay.rrpack',
        'lang/zh.rrpack','lang/en.rrpack','lang/ru.rrpack'
    if (!(Test-Path -LiteralPath $Bindgen)) { $Bindgen = (Get-Command wasm-bindgen).Source }

    $env:CC_wasm32_unknown_unknown = 'clang'
    $env:AR_wasm32_unknown_unknown = 'llvm-ar'
    $env:CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS = '-C target-feature=+simd128 -C link-arg=-zstack-size=8388608'
    $target = (cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).target_directory
    $profileArgs = @()
    if ($Optimized) { $profileArgs = @('--config', 'profile.release.codegen-units=1') }
    if ($Solo) { $profileArgs += @('--no-default-features', '--features', 'client') }
    cargo build --locked --release @profileArgs --bin rust-remains --target wasm32-unknown-unknown
    cargo build --locked --release -p rr-pack -p rr-web-fonts

    New-Item -ItemType Directory -Force "$data/lang" | Out-Null
    if (Test-Path -LiteralPath "$data/pages") {
        Get-ChildItem -LiteralPath "$data/pages" -Filter '*.rrpart' -File | Remove-Item
    }
    & "$target/release/rr-pack.exe" web $Packs $Site
    & "$PSScriptRoot/Fonts.ps1" -Packs $Packs -Output $data -Compiler "$target/release/rr-web-fonts.exe"
    & $Bindgen --target web --remove-name-section --no-typescript --out-dir $site --out-name remains `
        "$target/wasm32-unknown-unknown/release/rust-remains.wasm"
    Copy-Item web/*.js,web/index.html,content/remains.ico -Destination $site -Force
    $files = [ordered]@{}
    foreach ($name in $names) {
        $file = Copy-Item -LiteralPath (Join-Path $Packs $name) -Destination "$data/$name" -Force -PassThru
        $files["data/$name"] = $file.Length
    }
    foreach ($font in Get-ChildItem "$data/*.ttf","$data/*.strike") { $files["data/$($font.Name)"] = $font.Length }
    # Exact decoded sizes also work when a server compresses the response.
    "export const wasmSize = $((Get-Item "$site/remains_bg.wasm").Length);",
    "export default $($files | ConvertTo-Json);" | Set-Content "$site/files.js" -Encoding utf8NoBOM
    Write-Host "Web build ready in $site"
} finally {
    foreach ($entry in $previous.GetEnumerator()) {
        [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value, 'Process')
    }
    Pop-Location
}
