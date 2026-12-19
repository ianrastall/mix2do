# Mix2DO

Part of Titania.

## Install

Run `Mix2DOSetup.exe` on 64-bit Windows 10 (1809 or later) or Windows 11. Setup installs for the current user without administrator rights and adds **Mix2DO** to Start. To keep it on the taskbar, right-click the running icon and choose **Pin to taskbar**.

The CLI is installed beside the app:

```powershell
& "$env:LOCALAPPDATA\Programs\Mix2DO\mix2do-cli.exe" --version
```

## Build

```powershell
. D:\titania\toolchain\Enter-Toolchain.ps1
cmake --preset windows-msvc-release
cmake --build --preset windows-msvc-release
ctest --preset windows-msvc-release
.\installer\build.ps1
.\installer\test.ps1
```

`build\windows-msvc-release\bin` holds the app, the CLI, the C ABI DLL and the tests. Setup is written to `build\installer\Mix2DOSetup.exe`. See [architecture](docs/architecture.md), [handoff](HANDOFF.md) and [third-party dependencies](THIRD_PARTY.md). Mix2DO is licensed under the [MIT License](LICENSE).
