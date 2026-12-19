<#
.SYNOPSIS
    Copies ffmpeg.exe, ffprobe.exe and the ffmpeg licence into third_party\ffmpeg\.
.DESCRIPTION
    Mix2DO ships ffmpeg (see THIRD_PARTY.md). The binaries are not kept in git; the build, the
    tests and the installer all take them from third_party\ffmpeg\. By default
    this copies the Chocolatey "ffmpeg" package's build (gyan.dev essentials); pass -Source to
    use another folder containing ffmpeg.exe and ffprobe.exe.
#>
param(
    [string]$Source = 'C:\ProgramData\chocolatey\lib\ffmpeg\tools\ffmpeg'
)

$ErrorActionPreference = 'Stop'

$bin = if (Test-Path (Join-Path $Source 'bin\ffmpeg.exe')) { Join-Path $Source 'bin' } else { $Source }
foreach ($exe in 'ffmpeg.exe', 'ffprobe.exe') {
    if (-not (Test-Path (Join-Path $bin $exe))) { throw "$exe not found in $bin." }
}

$dest = Join-Path (Split-Path $PSScriptRoot -Parent) 'third_party\ffmpeg'
New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item (Join-Path $bin 'ffmpeg.exe'), (Join-Path $bin 'ffprobe.exe') $dest -Force

$license = @(Join-Path $Source 'LICENSE'), @(Join-Path (Split-Path $bin -Parent) 'LICENSE') | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($license) { Copy-Item $license (Join-Path $dest 'LICENSE.txt') -Force }

$version = (& (Join-Path $dest 'ffmpeg.exe') -hide_banner -version | Select-Object -First 1)
Set-Content (Join-Path $dest 'VERSION.txt') $version
"Copied to ${dest}: $version"
