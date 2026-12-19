# Installs Mix2DOSetup.exe into a temporary folder, verifies the Start shortcut,
# AppUserModelID, app smoke test and CLI without the Qt SDK on PATH, then uninstalls.
param([string] $Preset = 'windows-msvc-release')

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'app.ps1')
$root = Split-Path -Parent $PSScriptRoot

& (Join-Path (Get-TitaniaUiRoot (Join-Path $root "build\$Preset")) 'tools\Test-TitaniaInstall.ps1') @App `
    -Setup (Join-Path $root 'Mix2DOSetup.exe') `
    -WorkDir (Join-Path $root 'build') `
    -CliExe 'mix2do-cli.exe'
