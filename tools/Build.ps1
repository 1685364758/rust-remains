#requires -Version 7.4
[CmdletBinding(DefaultParameterSetName = 'Import')]
param(
    [Parameter(ParameterSetName = 'Import', Mandatory, Position = 0)]
    [Parameter(ParameterSetName = 'Check', Mandatory, Position = 0)]
    [string] $Source,
    [Parameter(ParameterSetName = 'Check', Mandatory)]
    [switch] $CheckOnly,
    [Parameter(ParameterSetName = 'Import')]
    [switch] $ReuseArt,
    [Parameter(ParameterSetName = 'Staged', Mandatory)]
    [switch] $FromStage,
    [Parameter(ParameterSetName = 'Import')]
    [Parameter(ParameterSetName = 'Staged')]
    [switch] $Optimized,
    [Parameter(ParameterSetName = 'Import')]
    [Parameter(ParameterSetName = 'Staged')]
    [switch] $Verify,
    [Parameter(ParameterSetName = 'Import')]
    [Parameter(ParameterSetName = 'Staged')]
    [switch] $Zip
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path -Parent $PSScriptRoot
$languages = 'zh', 'en', 'ru'
if (!$FromStage) {
    $Source = (Resolve-Path -LiteralPath $Source).ProviderPath
}

# Use each exporter's own outputs as the cache markers. A partial import
# must still build missing sheets before the vector and media compilers run.
function Test-ExportedArt([string] $exporter, [string[]] $outputs, [string[]] $dependencies = @()) {
    if (!$ReuseArt) { return $false }
    $scripts = @("tools/export_$exporter.py") + $dependencies
    $changed = (Get-Item -LiteralPath $scripts | Measure-Object LastWriteTimeUtc -Maximum).Maximum
    foreach ($name in $outputs) {
        $file = Get-Item -LiteralPath ".build/reference/$name" -ErrorAction SilentlyContinue
        if (!$file -or $file.PSIsContainer -or !$file.Length -or $file.LastWriteTimeUtc -lt $changed) {
            return $false
        }
    }
    return $true
}

function Test-CreatureArt {
    $folder = 'art/creatures'
    $outputs = @('creature-jpeg.bin', "$folder/units.csv", "$folder/frames.csv", "$folder/motion.csv",
                 "$folder/turrets.csv", "$folder/secretions.csv", "$folder/effects.csv")
    # The vector canvases and their frame coordinates share one exporter.
    if (!(Test-ExportedArt creature $outputs @('tools/vector_creature.py', 'tools/stage_population.py'))) {
        return $false
    }
    $dir = ".build/reference/$folder"
    $units = @(Import-Csv -LiteralPath "$dir/units.csv")
    if (!$units.Count) { return $false }
    $unitFields = $units[0].PSObject.Properties.Name
    $shotFields = (Get-Content -LiteralPath "$dir/secretions.csv" -First 1) -split ','
    $required = @('corpse', 'levit_attack', 'armor_hp', 'heal_bonus', 'no_stroll', 'death_throw',
                  'roost', 'pony', 'female', 'contact_radiation', 'bleed', 'damwall', 'observ', 'overlook')
    if ($required | Where-Object { $_ -notin $unitFields }) { return $false }
    if ('penetration', 'pierce', 'crit', 'crit_damage', 'screen', 'shell' | Where-Object { $_ -notin $shotFields }) { return $false }

    # Some bosses only have fixed placements. Some units only have vector art.
    $sheets = @('eqd', 'sentinel', 'bloat4', 'zebra5', 'zombie6') + @(1..6 | ForEach-Object { "slaver$_" })
    $requiredUnits = $sheets + @('bossraider1', 'bossultra', 'bossnecr') + @(
        Import-Csv -LiteralPath '.build/reference/scene/encounters.csv' |
            Where-Object kind -eq 'creature' | Select-Object -ExpandProperty id
    )
    $unitIds = $units.id
    if ($requiredUnits | Where-Object { $_ -notin $unitIds }) { return $false }
    $effects = (Import-Csv -LiteralPath "$dir/effects.csv").id
    $requiredEffects = 'magsymbol', 'unlock', 'explw', 'plaexpl', 'schep'
    if ($requiredEffects | Where-Object { $_ -notin $effects }) { return $false }
    foreach ($name in $sheets + $requiredEffects) {
        if (!(Test-Path -LiteralPath "$dir/$name.png" -PathType Leaf)) { return $false }
    }
    return $true
}

function Update-Assets {
    $region = 'rooms_begin'
    $lands = @(
        'rooms_surf', 'rooms_rbl', 'rooms_plant', 'rooms_nio', 'rooms_raiders', 'rooms_stable', 'rooms_core',
        'rooms_sewer', 'rooms_garages', 'rooms_mane', 'rooms_mtn', 'rooms_way', 'rooms_covert', 'rooms_canter',
        'rooms_src', 'rooms_minst', 'random_mbase', 'rooms_workshop', 'rooms_hql', 'rooms_post', 'rooms_encl',
        'rooms_comm', 'rooms_art', 'stable_pi', 'rooms_pis', 'rooms_thunder', 'rooms_grave'
    )
    $rooms = @('all') + @($lands | ForEach-Object { '--land'; $_; 'all' })
    python -B -X utf8 -m tools.import_sources $Source
    python -B -X utf8 -m tools.audit_inventory
    python -B -X utf8 -m tools.stage_room $region @rooms
    python -B -X utf8 -m tools.stage_story
    $roomArt = 'terrain.bin', 'art/room/knop2-open.png', 'art/room/indoor2-enter.png'
    if (!(Test-ExportedArt room $roomArt @('tools/stage_room.py', 'tools/terrain.py'))) {
        python -B -X utf8 -m tools.export_room $region @rooms
    }
    $hazards = if (Test-ExportedArt hazards @('art/hazards.csv', 'art/hazards.png')) {
        (Import-Csv -LiteralPath '.build/reference/art/hazards.csv').clip
    }
    if ('vistriglaser' -notin $hazards -or 'visualHealBonus' -notin $hazards) {
        python -B -X utf8 -m tools.export_hazards
    }
    $missingPulse = $true
    if ((Test-ExportedArt pulse @('pulse/emit.csv', 'pulse/effects.csv')) -and
        'expl' -in (Import-Csv -LiteralPath '.build/reference/pulse/effects.csv').id) {
        $symbols = (Import-Csv -LiteralPath '.build/reference/pulse/emit.csv').symbol
        $inventory = @{}
        Import-Csv -LiteralPath '.build/reference/inventory.csv' | Where-Object kind -EQ 'weapon' |
            ForEach-Object { $inventory[$_.id] = $_.symbol }
        $missingPulse = Import-Csv -LiteralPath '.build/reference/scene/ranged.csv' | Where-Object {
            $model = if ($_.cast) { $_.cast } else { $inventory[$_.id] }
            # NPC-only actions have no entry in the player inventory.
            $model -and $model -notin $symbols
        }
        $missingPulse = $missingPulse -or 'visualRainbow' -notin $symbols
    }
    if ($missingPulse) {
        python -B -X utf8 -m tools.export_pulse
    }
    $storyArt = 'art/story/layout.csv', 'art/story/fields.csv', 'art/story/lesson_sphera.png', 'art/story/info_help.png'
    $missingPortrait = $true
    if (Test-ExportedArt story $storyArt) {
        $layers = (Import-Csv -LiteralPath '.build/reference/art/story/layout.csv').name
        $tables = $languages | ForEach-Object { ".build/reference/story/$_.csv" }
        $portraits = @('lpa') + (Import-Csv -LiteralPath $tables).portrait
        $missingPortrait = $portraits | Sort-Object -Unique | Where-Object {
            $_ -and ("face_$_" -notin $layers -or
                !(Test-Path -LiteralPath ".build/reference/art/story/face_$_.png" -PathType Leaf))
        }
    }
    if ($missingPortrait -or 'info_help' -notin $layers -or 'shade' -in $layers -or 'imp' -in $layers -or
        'lesson_sphera' -notin $layers) {
        python -B -X utf8 -m tools.export_story
    }
    if (!(Test-ExportedArt sign @('art/hud/sign.csv', 'art/hud/sign.png'))) {
        python -B -X utf8 -m tools.export_sign
    }
    if (!(Test-ExportedArt sats @('art/sats/layout.csv', 'sats/text.csv'))) {
        python -B -X utf8 -m tools.export_sats
    }
    if (!(Test-ExportedArt cursor @('art/cursors/100.png', 'art/cursors/500.png'))) {
        python -B -X utf8 -m tools.export_cursor
    }
    if (!(Test-ExportedArt equipped @('art/hud/equipped.csv', 'art/hud/reload.png'))) {
        python -B -X utf8 -m tools.export_equipped
    }
    if (Test-ExportedArt pip @('art/pip/page_border.png', 'art/pip/layout.csv')) {
        python -B -X utf8 -m tools.export_pip --fields-only
    } else {
        python -B -X utf8 -m tools.export_pip
    }
    if (!(Test-ExportedArt details 'art/details/index.csv')) {
        python -B -X utf8 -m tools.export_details
    }
    if (!(Test-ExportedArt sounds 'audio/sounds.txt')) {
        python -B -X utf8 -m tools.export_sounds
    }
    if (!(Test-CreatureArt)) {
        python -B -X utf8 -m tools.export_creature
    }
    if (!(Test-ExportedArt hud @('art/hud/quick_item.csv', 'art/hud/layout.csv'))) {
        python -B -X utf8 -m tools.export_hud
    }
    if (!(Test-ExportedArt held @('art/held/index.csv', 'art/held/masks.csv'))) {
        python -B -X utf8 -m tools.export_held
    }
    if (!(Test-ExportedArt title @('art/title/layout.csv', 'art/title/fields.csv'))) {
        python -B -X utf8 -m tools.export_title
    }
    # The compiler uses staged sheets for their dimensions. Reusing the
    # sheets still requires a fresh vector library and matching path list.
    python -B -X utf8 -m tools.vector_shapes
}

function Install-GameFiles([string] $stage, [string] $destination, [string[]] $files) {
    # Leave saves and other user files in place. Never swap a whole directory.
    foreach ($folder in (Split-Path $destination -Parent), $destination, (Join-Path $destination 'data'), (Join-Path $destination 'data/lang')) {
        $dir = [IO.Directory]::CreateDirectory($folder)
        if ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Refusing to publish through a linked directory: $folder"
        }
    }
    $exe = Join-Path $destination 'rust-remains.exe'
    if ([IO.File]::Exists($exe)) {
        try {
            [IO.File]::Open($exe, 'Open', 'ReadWrite', 'None').Dispose()
        } catch {
            throw "Cannot update $exe. Close the game and check write access."
        }
    }
    # Retire the executable first and publish it last so it cannot start
    # against a mix of versions.
    $previous = [Collections.Generic.Stack[string]]::new()
    $installed = [Collections.Generic.Stack[string]]::new()
    try {
        foreach ($name in $files) {
            $live = Join-Path $destination $name
            if ([IO.File]::Exists($live)) {
                [IO.File]::Move($live, (Join-Path $stage "$name.previous"))
                $previous.Push($name)
            }
        }
        for ($i = $files.Length - 1; $i -ge 0; $i--) {
            $name = $files[$i]
            [IO.File]::Move((Join-Path $stage $name), (Join-Path $destination $name))
            $installed.Push($name)
        }
    } catch {
        foreach ($name in $installed) {
            [IO.File]::Move((Join-Path $destination $name), (Join-Path $stage $name))
        }
        foreach ($name in $previous) {
            [IO.File]::Move((Join-Path $stage "$name.previous"), (Join-Path $destination $name))
        }
        throw
    }
    foreach ($name in $previous) {
        [IO.File]::Delete((Join-Path $stage "$name.previous"))
    }
}

function Write-GameArchive([string] $folder, [string[]] $files, [string] $output) {
    # Only ship the verified file list. The installed folder may also contain saves.
    $temporary = "$output.$([guid]::NewGuid()).tmp"
    try {
        $archive = [IO.Compression.ZipFile]::Open($temporary, 'Create')
        try {
            foreach ($name in $files) {
                [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $archive, (Join-Path $folder $name), "Rust-Remains/$name"
                ) | Out-Null
            }
        } finally {
            $archive.Dispose()
        }
        [IO.File]::Move($temporary, $output, $true)
        Write-Host "Packed $output"
    } finally {
        [IO.File]::Delete($temporary)
    }
}

$stage = $null
Push-Location -LiteralPath $root
try {
    if ($CheckOnly) {
        python -B -X utf8 -m tools.import_sources --check-only $Source
        return
    }
    $archivePath = Join-Path $root '.build/Rust-Remains.zip'
    if ($Zip -and $Source -eq $archivePath) {
        throw 'The input ZIP would be overwritten. Move it outside .build before using -Zip.'
    }
    if (!$FromStage) {
        if (!(Test-Path -LiteralPath '.tool/ffdec/ffdec.jar' -PathType Leaf)) {
            throw 'Missing .tool/ffdec/ffdec.jar. See tools/README.md for build dependencies.'
        }
        Get-Command python, java, node, ffmpeg, cargo | Out-Null
        python -B -c 'from PIL import Image'
        Update-Assets
    } else {
        # The packer reads the complete Chinese catalog directly.
        foreach ($lang in ($languages -ne 'zh')) {
            $csv = Get-Item -LiteralPath "content/lang/$lang.csv"
            $table = Get-Item -LiteralPath ".build/reference/scene/$lang.csv"
            if ($csv.LastWriteTimeUtc -gt $table.LastWriteTimeUtc) {
                Write-Warning "$lang translations are newer than their staged table. Use -ReuseArt to refresh."
            }
        }
    }
    foreach ($file in 'terrain.bin', 'vector.bin', 'vector-assets.csv') {
        if ((Get-Item -LiteralPath (Join-Path '.build/reference' $file)).Length -eq 0) {
            throw "Empty staged input: $file"
        }
    }

    python -B -X utf8 -m tools.encode_music
    if ($LASTEXITCODE) { throw "Music encoding failed" }

    # Build the client and packers together so Cargo can share dependencies.
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    $target = Join-Path $metadata.target_directory 'x86_64-pc-windows-msvc'
    $version = $metadata.packages[0].version
    $packers = 'pack_game', 'pack_media'
    $examples = foreach ($packer in $packers) { '--example'; $packer }
    $profileArgs = @()
    if ($Optimized) { $profileArgs = @('--config', 'profile.release.codegen-units=1') }
    cargo rr-release @profileArgs --bin rust-remains @examples
    foreach ($packer in $packers) {
        & (Join-Path $target "release/examples/$packer.exe")
    }
    if ($Verify) {
        python -B -X utf8 -m unittest discover -s tests
        # Reuse the regular test profile. Only the shipped binaries need single-unit codegen.
        cargo check --locked --all-targets
        $suite = @('--include-ignored')
        if (!$env:FLASH_SAVE_DIR) {
            Write-Host 'No FLASH_SAVE_DIR set. Skipping external Flash saves.'
            $suite += '--skip', 'external_flash_saves_restore'
        }
        cargo test --locked --lib --test simulation @examples -- @suite
        cargo test --locked --doc
    }

    $checks = Join-Path $root '.build/temp'
    $destination = Join-Path $root ".build/Rust-Remains-v$version"
    $packs = 'gameplay.rrpack', 'graphics.rrpack', 'terrain.rrpack', 'audio.rrpack'
    $packs += $languages | ForEach-Object { "lang/$_.rrpack" }
    $notices = 'LICENSE.txt', 'CREDITS.txt', 'THIRD_PARTY_NOTICES.txt'
    $manual = 'Rust-Remains-Manual.pdf'
    $files = @('rust-remains.exe', $manual) + $notices + @($packs | ForEach-Object { "data/$_" })
    $stage = (New-Item -ItemType Directory -Path (Join-Path $checks "staging-$([guid]::NewGuid())")).FullName
    $data = Join-Path $stage 'data'
    $play = (Resolve-Path -LiteralPath '.build/play').Path
    New-Item -ItemType Directory -Path (Join-Path $data 'lang') -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $target 'release/rust-remains.exe') -Destination $stage
    Copy-Item -LiteralPath (Join-Path $root $manual) -Destination $stage
    if (Test-Path -LiteralPath '.build/README.txt' -PathType Leaf) {
        $files += 'README.txt'
        $readme = @("Rust Remains  |  v$version", '') + (Get-Content -LiteralPath '.build/README.txt')
        Set-Content -LiteralPath (Join-Path $stage 'README.txt') -Value $readme -Encoding utf8
    }
    Copy-Item -LiteralPath (Join-Path $play 'debug.rrsav') -Destination $stage
    foreach ($notice in $notices) {
        $file = if ($notice -eq 'LICENSE.txt') { 'LICENSE' } else { $notice }
        Copy-Item -LiteralPath (Join-Path $root $file) -Destination (Join-Path $stage $notice)
    }
    foreach ($name in $packs) {
        Copy-Item -LiteralPath (Join-Path $play $name) -Destination (Join-Path $data $name)
    }
    # Exercise the executable next to the files that will actually ship.
    # Replace the installed files only after all three startup checks pass.
    $probes = [ordered]@{
        tutorial = @('--check-startup', '--zh')
        camp = @('--check-startup', '--en', '--skip-tutorial')
        debug = @('--check-startup', '--ru', '--debug-save')
    }
    foreach ($start in $probes.Keys) {
        $probe = $probes[$start]
        $errors = Join-Path $checks "startup-$start.stderr"
        $client = Start-Process -FilePath (Join-Path $stage 'rust-remains.exe') -ArgumentList $probe `
            -WorkingDirectory $stage -WindowStyle Hidden -RedirectStandardError $errors -PassThru
        if (!$client.WaitForExit(60000)) {
            $client.Kill()
            $client.WaitForExit()
            Get-Content -LiteralPath $errors -Tail 32
            throw "Packaged client startup check timed out ($start). See $errors"
        }
        if ($client.ExitCode -ne 0) {
            Get-Content -LiteralPath $errors -Tail 32
            throw "Packaged client startup check failed ($start) with exit code $($client.ExitCode). See $errors"
        }
        Write-Host "Packaged client startup check passed ($start)."
    }
    Install-GameFiles $stage $destination $files
    Write-Host "Built $destination"
    if ($Zip) { Write-GameArchive $destination $files $archivePath }
} finally {
    Pop-Location
    if ($stage) {
        # Only discard this run's candidates. Keep unexpected files and any
        # backups left by an interrupted rollback for manual recovery.
        foreach ($name in ($files + 'debug.rrsav')) {
            $path = Join-Path $stage $name
            if ([IO.File]::Exists($path)) { [IO.File]::Delete($path) }
        }
        foreach ($dir in (Join-Path $data 'lang'), $data, $stage) {
            if ([IO.Directory]::Exists($dir) -and !(Get-ChildItem -LiteralPath $dir -Force)) {
                [IO.Directory]::Delete($dir)
            }
        }
    }
}
