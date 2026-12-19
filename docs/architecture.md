# Mix2DO architecture

| Target | Links | Responsibility |
| --- | --- | --- |
| `core/domain` (`mixcore`, Rust) | libFLAC, SQLite | The library, import and loudness analysis, the mix and its rules, undo, playback, export |
| `core/bridge` (`mix2do_bridge`, Rust static library) | `mixcore` | The internal C interface, `core/include/mix2do/core.h` |
| `cli` (`mix2do-cli`, Rust) | `mixcore` | Headless mixes and timings |
| `core` (C++) | Standard library | The release version, and the headers of the internal interface |
| `core_c` | `core` | Versioned C ABI (`mix2do_c.dll`) for consumers outside this repository; version only so far |
| `viewmodels` | `mix2do_bridge`, Qt Core and Gui | State, commands and item models |
| `app` | `viewmodels`, `titania::ui`, `titania::ui_docking`, Qt Widgets | The `Mix2DO.exe` desktop app |

`cmake/Cargo.cmake` builds the Rust parts inside the CMake build. The app's AppUserModelID is `Titania.Mix2DO`. Settings live under `HKCU\Software\Titania\Mix2DO`. The library, the working mix and converted audio live in `D:\Mix2DO`.

## Rules of a mix

- Time is counted in frames at 96 kHz. Markers are in the song's own time: In <= Intro <= Outro <= Out.
- A song's intro plays at the outro of the song before it. Places in the mix are always worked out from the order and the markers, never stored, so songs cannot be dragged. At most two songs play at once.
- Reordering puts an intro back to its default when the song before it changes, and an outro when the song after it changes. Trims, fades, gain and volume lines stay.
- A volume line has points with a linear gain of 0 to 2. Between points the square root of the gain moves in a straight line, which is also how the line is drawn.
- A drag is one undo step.

## Bars and beats

- `import/beats.rs` finds the place of every beat and stores it in the song's `.peaks` file. It measures how suddenly the spectrum gets louder every 5 ms, follows the likeliest tempo through the song, and then picks the run of beats that meets the most of those moments while keeping near that tempo.
- `model/beats.rs` turns those places and the entry's settings (steady tempo, half or double, where a bar starts, beats in a bar) into the beats of the whole song. The settings belong to the playlist entry, so they are undone and saved with the mix.
- `BeatGrid` in the view models counts bars and finds the nearest line of a step. A beat is a quarter note. Steps start again with every bar.
- Where two songs overlap, the chosen one's beats count, else those of the song that starts later.

## Sound

WAV at any sample rate and 24-bit 96 kHz stereo FLAC are read in place, resampled while they play. Other formats are converted once, through ffmpeg, to a 24-bit 96 kHz FLAC in the cache. Songs are leveled to -16 LUFS (a setting) and samples to -6 dBTP. The limiter holds -1 dBTP; a song that would need more than 2 dB of limiting turns the whole mix down instead.

## Threads

Edits run on the GUI thread and are written to disk by the core's saving thread. Opening, importing, adding songs, playback commands and export go through the view model's one worker, in order. Waveforms are read by a core thread and drawn when they arrive. A second worker looks for the library's audio files every three seconds, so a slow drive never holds up playback.

## Tests

| Test | Covers |
| --- | --- |
| `core.version`, `c_abi.version`, `cli.version` | Versions agree |
| `core.rust`, `core.lint`, `core.format` | The Rust core, Clippy without warnings, formatting |
| `viewmodels.main` | Files to a mix, edits, undo, saving and opening, leveling, samples, folders, bad files, beats, the steps of a bar |
| `app.timeline` | Mouse drags on the timeline, snapping |
| `app.smoke` | The app starts offscreen, opens Settings and exits |
| `style.check` | `app` and `viewmodels` follow the Titania style rules |
