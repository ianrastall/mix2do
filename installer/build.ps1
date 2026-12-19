# Builds build\installer\Mix2DOSetup.exe from the Release preset.
# Run inside D:\titania\toolchain\Enter-Toolchain.ps1 after building windows-msvc-release.
param([string] $Preset = 'windows-msvc-release')

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'app.ps1')
$root = Split-Path -Parent $PSScriptRoot
$build = Join-Path $root "build\$Preset"

& (Join-Path (Get-TitaniaUiRoot $build) 'tools\Build-TitaniaInstaller.ps1') @App `
    -BuildDir $build `
    -Files @('Mix2DO.exe', 'mix2do-cli.exe') `
    -SetupIcon (Join-Path $root 'app\resources\app.ico') `
    -OutputDir (Join-Path $root 'build\installer') `
    -Notices @((Join-Path $root 'LICENSE'), (Join-Path $root 'THIRD_PARTY.md'))
