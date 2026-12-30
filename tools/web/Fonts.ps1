#requires -Version 7.4
param(
    [Parameter(Mandatory)][string] $Packs,
    [Parameter(Mandatory)][string] $Output,
    [Parameter(Mandatory)][string] $Compiler
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$revision = 'd50d12f162efc7bde4ce60f64b03949c56c9f317'
$source = "https://raw.githubusercontent.com/google/fonts/$revision/ofl"
$song = 'https://raw.githubusercontent.com/AmusementClub/WenQuanYi-Bitmap-Song-TTF/7724da71817090ba92e76d9d40e3dd43afef25de'
$fusion = 'https://github.com/TakWolf/fusion-pixel-font/releases/download/2026.11.10'
$cache = Join-Path $PSScriptRoot '../../.build/web-fonts'

# Pin the source files and preserve the license notices for each font.
$files = @(
    @("$source/arimo/Arimo%5Bwght%5D.ttf", 'Arimo.ttf',
      'E43898B143EC826AC8CB4034816458A7047FBE0836558DE2A1F8C6223AE3E0CA'),
    @("$source/arimo/OFL.txt", 'Arimo-OFL.txt',
      '11CCE536CD2F3864D767003AF5DCD739E2E15818CF2279B6175EDEADD3960992'),
    @("$source/notoserifsc/NotoSerifSC%5Bwght%5D.ttf", 'NotoSerifSC.ttf',
      '050080D9255A86808F2945BFFAC582B31EF32BC36411CE29563B4961670C66F9'),
    @("$source/notoserifsc/OFL.txt", 'NotoSerifSC-OFL.txt',
      '5E0DA210FB04058A8C0087985D2D456B931C2579811A49655721D3CF0C36B6D6'),
    @("$source/notosanssymbols/NotoSansSymbols%5Bwght%5D.ttf", 'NotoSansSymbols.ttf',
      'F7E7E04B4A24B6C78893D50CBFD2B2F6CAE49617AB047BFEF668D252ADB128F7'),
    @("$source/notosanssymbols/OFL.txt", 'NotoSansSymbols-OFL.txt',
      'B118DD41337806A5D4797052C77CAF3BD096AED783E5EB21B4D11154351E1AC0'),
    @("$source/notosansethiopic/NotoSansEthiopic%5Bwdth,wght%5D.ttf", 'NotoSansEthiopic.ttf',
      '0DBCCC00B22D180EBD6A4BD8A733918A29E709FA6798023ADC3E6CD40DA65077'),
    @("$source/notosansethiopic/OFL.txt", 'NotoSansEthiopic-OFL.txt',
      '72606B23F312CB25973958F2892D4D2C2012DEABADBF0F763232624A9649FC69'),
    @("$fusion/fusion-pixel-font-12px-proportional-ttf-v2026.11.10.zip", 'FusionPixel.zip',
      'AA6B4DA3F80D95AF45F41D74B37DB0FA3A832D7F428ADEB7234B4758D50BBAE9'),
    @("$song/WenQuanYi%20Bitmap%20Song%2014px.ttf", 'WenQuanYi-14.ttf',
      '1DA8CB17ABB4FD34D4CFC83BE7E16BAEB49F3822F9236499D29CD9CA7A4F68F6'),
    @("$song/WenQuanYi%20Bitmap%20Song%2016px.ttf", 'WenQuanYi-16.ttf',
      '09EBD60AA1900D8D09B61DFC786CBE51454C38B26F0374EAD786D7AB96DE51BE'),
    @("$song/Original%20Fonts/AUTHORS", 'WenQuanYi-AUTHORS.txt',
      '19004996468F89A55F43A72D7AD9D3B82802819DA38BC66C2BB8C5B1CD83E076'),
    @("$song/Original%20Fonts/COPYING", 'WenQuanYi-COPYING.txt',
      '871C2A85E6BBF7BEC65043820B706A265ED95D4E58C577FBB2C9F60C39C26CA7'),
    @("$song/Original%20Fonts/README", 'WenQuanYi-README.txt',
      'A342B6425F2645C00BB6A28334FD77DE5357CD587A0AE57F6DC43B2F0A94416B')
)

New-Item -ItemType Directory -Force -Path $cache | Out-Null
foreach ($file in $files) {
    $path, $name, $sha256 = $file
    $cached = Join-Path $cache $name
    if ((Test-Path -LiteralPath $cached -PathType Leaf) -and
        (Get-FileHash -LiteralPath $cached -Algorithm SHA256).Hash -eq $sha256) {
        continue
    }
    $temp = Join-Path $cache "$([guid]::NewGuid()).tmp"
    try {
        Invoke-WebRequest -Uri $path -OutFile $temp -ProgressAction SilentlyContinue
        if ((Get-FileHash -LiteralPath $temp -Algorithm SHA256).Hash -ne $sha256) {
            throw "SHA-256 mismatch for $name at $path"
        }
        Move-Item -LiteralPath $temp -Destination $cached -Force
    } finally {
        if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp }
    }
}

$archive = [IO.Compression.ZipFile]::OpenRead("$cache/FusionPixel.zip")
try {
    $face = $archive.GetEntry('fusion-pixel-12px-proportional-zh_hans.ttf')
    [IO.Compression.ZipFileExtensions]::ExtractToFile($face, "$cache/FusionPixel-12.ttf", $true)
    foreach ($notice in $archive.Entries | Where-Object FullName -Like '*.txt') {
        $name = 'FusionPixel-' + ($notice.FullName -replace '^LICENSES/|/', '-').TrimStart('-')
        [IO.Compression.ZipFileExtensions]::ExtractToFile($notice, "$cache/$name", $true)
    }
} finally {
    $archive.Dispose()
}

& $Compiler $Packs $cache $Output
Copy-Item -Path "$cache/*-OFL.txt", "$cache/FusionPixel-*.txt", "$cache/WenQuanYi-*.txt" -Destination $Output -Force
