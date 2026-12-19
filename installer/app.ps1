# Installer identity. AppId and AppUserModelId were generated once and must never change:
# they connect upgrades, the uninstaller, the Start shortcut and taskbar pins.
$App = @{
    AppName        = 'Mix2DO'
    AppExe         = 'Mix2DO.exe'
    AppId          = '009D3DB9-FF1D-47AF-A7CB-A99CD944A0F2'
    AppUserModelId = 'Titania.Mix2DO'
}

# The titania-ui checkout this build used: a FETCHCONTENT_SOURCE_DIR override or the pinned copy.
function Get-TitaniaUiRoot([string] $BuildDir) {
    $cache = Join-Path $BuildDir 'CMakeCache.txt'
    if (!(Test-Path -LiteralPath $cache)) { throw "Configure and build $BuildDir first." }
    $override = Select-String -LiteralPath $cache -Pattern '^FETCHCONTENT_SOURCE_DIR_TITANIA_UI:\w+=(.+)$' | Select-Object -First 1
    if ($override) { return $override.Matches[0].Groups[1].Value }
    return Join-Path $BuildDir '_deps\titania_ui-src'
}
