# Third-party dependencies

Mix2DO's own code is in the public domain under [the Unlicense](LICENSE). What is listed here keeps its own license. Setup installs the texts in its `licenses` and `ffmpeg` folders.

| Dependency | Use | License and upstream |
| --- | --- | --- |
| Qt 6.12.x | Core, Gui, Widgets | LGPL-3.0. [Qt open-source licensing](https://www.qt.io/licensing/open-source-lgpl-obligations) |
| titania-ui v0.7.1 | Shared theme, settings, icons, build and installer tooling | The Unlicense |
| Qt Advanced Docking System 4.5.0 | The Library and Playlist panes, through `titania::ui_docking`; `qtadvanceddocking-qt6.dll` | LGPL-2.1. [Source](https://github.com/githubuser0xFFFF/Qt-Advanced-Docking-System/tree/4.5.0) |
| FFmpeg 8.0.4 | Reading formats other than WAV and 24-bit 96 kHz FLAC. `ffmpeg.exe` and `ffprobe.exe` run as separate programs from the `ffmpeg` folder; `tools\build-ffmpeg.ps1` builds them | LGPL-2.1 or later, installed as `ffmpeg\LICENSE.txt`. See [FFmpeg's source](#ffmpegs-source) |
| libFLAC 1.5.0 | Writing and reading FLAC, through `libflac-sys`; linked statically | BSD-3-Clause. [Source](https://github.com/xiph/flac) |
| SQLite | The library, through `rusqlite`; linked statically | Public domain |
| Catch2 v3 | Tests, through the vcpkg manifest | BSL-1.0. [Source](https://github.com/catchorg/Catch2) |
| vcpkg | Build-time dependency resolution | MIT. [Source](https://github.com/microsoft/vcpkg) |

Setup packages the Qt libraries as separate DLLs with the LGPL-3.0 and GPL-3.0 texts in `licenses`. The versioned Qt sources are available from the [Qt release archive](https://download.qt.io/archive/qt/6.12/). Setup also includes the x64 Microsoft Visual C++ runtime from the toolset's redistributable folder.

## FFmpeg's source

`ffmpeg.exe` and `ffprobe.exe` are built from FFmpeg 8.0.4, unmodified, by [`tools/build-ffmpeg.ps1`](tools/build-ffmpeg.ps1). They hold only what reading audio needs, with nothing under the GPL and no outside library. The source is the file `ffmpeg-8.0.4.tar.xz` beside Setup on each [release](https://github.com/ianrastall/mix2do/releases), the same one as on [ffmpeg.org](https://ffmpeg.org/releases/ffmpeg-8.0.4.tar.xz). `ffmpeg\README.txt` gives the build options and the hash of that file.

Mix2DO starts them as separate programs. They can be replaced with any other build of `ffmpeg.exe` and `ffprobe.exe`.

## Rust crates compiled into Mix2DO and mix2do-cli

Pinned by `Cargo.lock`. Regenerate this table with `cargo tree -e normal -p mix2do_bridge -p mix2do-cli --prefix none -f "{p}|{l}"` when dependencies change.

| Crate | License |
| --- | --- |
| audioadapter, audioadapter-buffers, audioadapter-sample, bitflags, cfg-if, dasp_frame, dasp_sample, fallible-iterator, fallible-streaming-iterator, fastrand, getrandom, hashbrown, hashlink, itoa, libc, num-complex, num-integer, num-traits, once_cell, primal-check, proc-macro2, quote, rubato, rustfft, serde_core, serde_json, smallvec, strength_reduce, syn, tempfile, transpose, windows, windows-collections, windows-core, windows-future, windows-implement, windows-interface, windows-link, windows-numerics, windows-result, windows-strings, windows-sys, windows-threading | MIT OR Apache-2.0 |
| ebur128, libsqlite3-sys, realfft, rusqlite, windowfunctions, zmij | MIT |
| cpal | Apache-2.0 |
| unicode-ident | (MIT OR Apache-2.0) AND Unicode-3.0 |
| libflac-sys | BSD-3-Clause |
| audio-codec-algorithms | 0BSD OR Apache-2.0 |
| visibility | Zlib OR MIT OR Apache-2.0 |
| foldhash | Zlib |
| memchr | Unlicense OR MIT |
| xxhash-rust | BSL-1.0 |
