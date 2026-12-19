<#
.SYNOPSIS
    Writes the license texts of what is compiled into Mix2DO or shipped beside it to a folder.
.DESCRIPTION
    Setup installs them in its licenses folder. The texts come from the crates in Cargo.lock, the
    Rust toolchain and the docking library's sources in the build folder. A crate without a license
    file stops the script, unless the license it offers is listed here.
#>
param(
    [Parameter(Mandatory)] [string] $BuildDir,
    [Parameter(Mandatory)] [string] $OutputDir
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
New-Item -ItemType Directory -Force $OutputDir | Out-Null

Push-Location $root
try {
    $packages = (cargo metadata --locked --format-version 1 --filter-platform $target | ConvertFrom-Json).packages
    $used = cargo tree -p mix2do_bridge -p mix2do-cli -e normal --locked --prefix none --target $target --format '{p}'
    if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed.' }
    $sysroot = rustc --print sysroot
} finally {
    Pop-Location
}
$used = $used | Where-Object { $_ } | ForEach-Object { ($_ -split ' ')[0..1] -join ' ' } | Sort-Object -Unique

# Text -> the crates it belongs to.
$texts = [ordered]@{}
function Add-Text([string] $Crate, [string] $Path) {
    $text = ((Get-Content -Raw -LiteralPath $Path) -replace "`r`n", "`n").Trim()
    if (!$texts.Contains($text)) { $texts[$text] = [System.Collections.Generic.List[string]]::new() }
    if (!$texts[$text].Contains($Crate)) { $texts[$text].Add($Crate) }
}

$apache = Join-Path (Split-Path ($packages | Where-Object name -eq 'cpal').manifest_path) 'LICENSE'
foreach ($line in $used) {
    $name, $version = $line -split ' '
    $package = $packages | Where-Object { $_.name -eq $name -and "v$($_.version)" -eq $version }
    if (!$package.source) { continue } # Mix2DO's own
    $folder = Split-Path $package.manifest_path
    $files = @(Get-ChildItem -LiteralPath $folder -File | Where-Object Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)')
    # Where there is a choice, the MIT License; notices and terms that apply as well are kept.
    if ($package.license -match '\bMIT\b' -and $files.Name -match 'LICENSE-MIT') {
        $files = @($files | Where-Object Name -match 'LICENSE-MIT|LICENSE-UNICODE|NOTICE|^LICENSE\.txt$')
    }
    if ($files) {
        foreach ($file in $files) { Add-Text $line $file.FullName }
    } elseif ($package.license -match 'Apache-2.0') {
        Add-Text $line $apache
    } else {
        throw "$line has no license file."
    }
    if ($name -eq 'libflac-sys') {
        Add-Text 'libFLAC' (Join-Path $folder 'flac\COPYING.Xiph')
        Add-Text 'libogg' (Join-Path $folder 'ogg\COPYING')
    }
}
$rule = '=' * 78
$out = foreach ($entry in $texts.GetEnumerator()) { $rule; $entry.Value -join ', '; $rule; ''; $entry.Key; '' }
Set-Content -LiteralPath (Join-Path $OutputDir 'Rust crates.txt') -Encoding utf8 -Value $out

Copy-Item -LiteralPath (Join-Path $sysroot 'share\doc\rust\COPYRIGHT-library.html') (Join-Path $OutputDir 'Rust standard library.html') -Force
Copy-Item -LiteralPath (Join-Path $BuildDir '_deps\qtads-src\gnu-lgpl-v2.1.md') (Join-Path $OutputDir 'LGPL-2.1.txt') -Force
