# Third-party dependencies

| Dependency | Use | License and upstream |
| --- | --- | --- |
| Qt 6.12.x | Core, Gui, Widgets | LGPL-3.0. [Qt open-source licensing](https://www.qt.io/licensing/open-source-lgpl-obligations) |
| titania-ui v0.7.1 | Shared theme, settings, icons, build and installer tooling | The Unlicense |
| Catch2 v3 | Tests, through the vcpkg manifest | BSL-1.0. [Source](https://github.com/catchorg/Catch2) |
| vcpkg | Build-time dependency resolution | MIT. [Source](https://github.com/microsoft/vcpkg) |

Setup packages the Qt libraries as separate DLLs with the LGPL-3.0 and GPL-3.0 texts in `licenses`. The versioned Qt sources are available from the [Qt release archive](https://download.qt.io/archive/qt/6.12/). Setup also includes the x64 Microsoft Visual C++ runtime from the toolset's redistributable folder.
