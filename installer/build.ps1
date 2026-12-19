# Builds Mix2DOSetup.exe in the repository root from the Release preset.
# Run inside D:\titania\toolchain\Enter-Toolchain.ps1 after building windows-msvc-release.
param([string] $Preset = 'windows-msvc-release')

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'app.ps1')
$root = Split-Path -Parent $PSScriptRoot
$build = Join-Path $root "build\$Preset"

$licenses = Join-Path $root 'build\licenses'
& (Join-Path $root 'tools\collect-licenses.ps1') -BuildDir $build -OutputDir $licenses

# The Jupiter Mix2DO used the same install folder, so Setup runs its uninstaller first. Both keep their
# library in D:\Mix2DO, which no uninstaller touches.
& (Join-Path (Get-TitaniaUiRoot $build) 'tools\Build-TitaniaInstaller.ps1') @App `
    -BuildDir $build `
    -Files @('Mix2DO.exe', 'qtadvanceddocking-qt6.dll', 'mix2do-cli.exe', 'ffmpeg') `
    -SetupIcon (Join-Path $root 'app\resources\app.ico') `
    -OutputDir $root `
    -ReplacesAppId '3E4A4F8A-7218-48DE-AC55-279756288A53' -ReplacesName 'Mix2DO 0.5' `
    -Notices (@((Join-Path $root 'LICENSE'), (Join-Path $root 'THIRD_PARTY.md')) + @(Get-ChildItem -LiteralPath $licenses -File | ForEach-Object FullName))
