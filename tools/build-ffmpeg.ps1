<#
.SYNOPSIS
    Builds the ffmpeg.exe and ffprobe.exe that Mix2DO ships, into third_party\ffmpeg\.
.DESCRIPTION
    Run once, inside D:\titania\toolchain\Enter-Toolchain.ps1. The binaries are not kept in git; the
    build, the tests and the installer all take them from third_party\ffmpeg\.

    The source is FFmpeg's own release, unmodified, checked against the hash below. Only what reading
    audio needs is built: every container format, every audio decoder FFmpeg has itself, files and
    pipes, and raw 32-bit float output. Nothing under the GPL and no outside library is in it, so it
    is under the LGPL, version 2.1 or later. Uses the bash, make and nasm that vcpkg downloaded.

    The source archive is left in build\ffmpeg\. Attach it to each GitHub release beside Setup.
#>
$ErrorActionPreference = 'Stop'

$version = '8.0.4'
# Checked on 19 December 2026 against the signature of FFmpeg's release key,
# FCF9 86EA 15E6 E293 A564 4F10 B432 2F04 D676 58D8.
$sha256 = '4ac09a40b68b0d5328c195b264ed92021d821bfc26dfba80c3be25c47aec2e3a'

$root = Split-Path -Parent $PSScriptRoot
$work = Join-Path $root 'build\ffmpeg'
$dest = Join-Path $root 'third_party\ffmpeg'
$archive = Join-Path $work "ffmpeg-$version.tar.xz"
$source = Join-Path $work "ffmpeg-$version"
$out = Join-Path $work 'out'

if (!$env:VCToolsInstallDir -or !$env:VCPKG_ROOT) { throw 'Run this inside Enter-Toolchain.ps1.' }
$tools = Join-Path $env:VCPKG_ROOT 'downloads\tools'
$make = Get-ChildItem (Join-Path $tools 'msys2\*\usr\bin\make.exe') | Select-Object -First 1
$nasm = Get-ChildItem (Join-Path $tools 'nasm\*\nasm.exe') | Select-Object -First 1
if (!$make -or !$nasm) { throw "make and nasm were not found in $tools." }

New-Item -ItemType Directory -Force $work, $dest | Out-Null
if (!(Test-Path -LiteralPath $archive)) {
    Invoke-WebRequest "https://ffmpeg.org/releases/ffmpeg-$version.tar.xz" -OutFile $archive
}
if ((Get-FileHash -LiteralPath $archive).Hash -ne $sha256) { throw "$archive is not the expected file." }
foreach ($old in $source, $out) { if (Test-Path -LiteralPath $old) { Remove-Item -LiteralPath $old -Recurse -Force } }
& "$env:SystemRoot\System32\tar.exe" -xf $archive -C $work
if ($LASTEXITCODE -ne 0) { throw 'The source could not be unpacked.' }
New-Item -ItemType Directory $out | Out-Null

# FFmpeg's own audio decoders, from its list of codecs. A few are listed there among the video ones.
$codecs = Get-Content -Raw -LiteralPath (Join-Path $source 'libavcodec\allcodecs.c')
$begin = $codecs.IndexOf('/* audio codecs */')
$end = $codecs.IndexOf('/* subtitles */')
if ($begin -lt 0 -or $end -le $begin) { throw 'The audio section of allcodecs.c was not found.' }
$decoders = [regex]::Matches($codecs.Substring($begin, $end - $begin), 'ff_(\w+)_decoder\b') | ForEach-Object { $_.Groups[1].Value }
$decoders = @($decoders) + 'anull', 'comfortnoise', 'dvaudio', 'eightsvx_exp', 'eightsvx_fib', 'rka', 's302m', 'speex'

$options = @(
    '--toolchain=msvc', '--arch=x86_64', '--target-os=win64'
    '--disable-autodetect', '--disable-everything', '--disable-network', '--disable-doc', '--disable-debug'
    '--disable-ffplay', '--disable-swscale', '--disable-avdevice', '--enable-w32threads'
    '--enable-demuxers', '--enable-parsers', "--enable-decoder=$($decoders -join ',')"
    '--enable-protocol=file,pipe', '--enable-encoder=pcm_f32le', '--enable-muxer=pcm_f32le'
    '--enable-filter=aformat,anull,aresample,atrim,pan'
)

$path = $env:Path
Push-Location $out
try {
    $env:Path = @((Join-Path $env:VCToolsInstallDir 'bin\Hostx64\x64'), (Join-Path $env:WindowsSdkDir "bin\$($env:WindowsSDKVersion)x64"),
        $nasm.DirectoryName, $make.DirectoryName, "$env:SystemRoot\System32") -join ';'
    $bash = Join-Path $make.DirectoryName 'bash.exe'
    & $bash "../ffmpeg-$version/configure" @options
    if ($LASTEXITCODE -ne 0) { throw 'configure failed; see build\ffmpeg\out\ffbuild\config.log.' }
    & $make.FullName "-j$env:NUMBER_OF_PROCESSORS" ffmpeg.exe ffprobe.exe *> (Join-Path $work 'make.log')
    if ($LASTEXITCODE -ne 0) { throw 'make failed; see build\ffmpeg\make.log.' }
} finally {
    $env:Path = $path
    Pop-Location
}

if ((Get-Content -Raw (Join-Path $out 'config.h')) -notmatch '#define FFMPEG_LICENSE "LGPL version 2.1 or later"') {
    throw 'The build is not under the LGPL 2.1.'
}

Get-ChildItem -LiteralPath $dest -File | Remove-Item -Force
Copy-Item (Join-Path $out 'ffmpeg.exe'), (Join-Path $out 'ffprobe.exe') $dest
Copy-Item (Join-Path $source 'COPYING.LGPLv2.1') (Join-Path $dest 'LICENSE.txt')
Set-Content (Join-Path $dest 'README.txt') -Encoding utf8 -Value @(
    "FFmpeg $version, unmodified, under the GNU Lesser General Public License, version 2.1 or later (LICENSE.txt)."
    "Source: https://ffmpeg.org/releases/ffmpeg-$version.tar.xz (SHA-256 $sha256)"
    'The same file is beside Setup at https://github.com/ianrastall/mix2do/releases'
    'Built by tools\build-ffmpeg.ps1 in https://github.com/ianrastall/mix2do with these options:'
    ''
    $options
)
"Built $(& (Join-Path $dest 'ffmpeg.exe') -hide_banner -version | Select-Object -First 1) into $dest"
