# Mix2DO

A desktop app for making continuous music mixes: a library, a playlist, and a timeline where each song's intro and outro are set. Part of Titania.

## Making a mix

1. Import songs (Ctrl+I, or drop files or folders on the window). Files are played from where they are and never changed. If one is moved or deleted, its song is marked **File missing** and plays as silence; import it again from its new place to bring it back.
2. Choose songs in the library and press Enter, or drag them to the playlist. Drag playlist rows to change the order. Intros and outros that meet a different song go back to where they started; the other changes stay as you set them, and undo brings the old ones back.
3. In the timeline, drag a song's **Intro** and **Outro** lines in its upper half. A song's intro plays at the outro of the one before, so moving either moves everything after it. Drag a song's ends in its lower half to trim it. Songs themselves cannot be dragged.
4. Double-click a song to add a point to its volume line. Drag the circle on a fade to bend it.
5. Import sounds as samples and drop them on the lane under the songs.
6. Turn on **Snap** in the toolbar to make everything you drag, click or set go to the beat, and choose the step beside it: a bar, 1/2, 1/4, 1/8, 1/16, 1/32 or a triplet. Hold Shift to place something freely. See [Bars and beats](#bars-and-beats).
7. Press **Preview segue** to hear one song go into the next: it plays from 8 seconds before they overlap to 8 seconds after, then stops. **Previous segue** and **Next segue** step through the mix.
8. Export to a 24-bit 96 kHz FLAC. The tracklist and cue sheet are saved beside it.

| Key | Does |
| --- | --- |
| Space | Play or stop |
| P | Preview the segue into the chosen song, or stop it |
| J, K | Preview the segue before, or the next one |
| I, O | Set the intro or outro at the cursor |
| [, ] | Start or end the song at the cursor |
| V | Add a volume point at the cursor |
| S | Turn snapping to the beat on or off |
| B | Start a bar at the cursor |
| Left, Right | Move the last marker or volume point 10 ms (with Shift, 100 ms) |
| Ctrl+Left, Ctrl+Right | Move it, or the cursor, to the next line of the snapping step |
| Ctrl+wheel, Ctrl+0, Ctrl+1, Ctrl+2 | Zoom; the whole mix; the chosen song; its segue |

Every song is leveled to -16 LUFS unless that is turned off in File > Settings. The mix is kept between runs without saving; **Save mix** writes it to a `.mix2do` file of its own.

## Bars and beats

Mix2DO finds the beats of a song when it is imported, and shows the song's bars under the times. The lines follow the song where it speeds up or slows down. When they are not right, choose the song and change them in the row under the timeline:

- The bars start on the wrong beat: put the cursor on the first beat of a bar and press B. Hold Shift while clicking to put the cursor between the lines.
- There are twice as many beats as there should be, or half as many: **Halve** or **Double**.
- The song is in 3/4 or 7/4: change **Beats in a bar**.
- The song has one exact tempo: choose **Steady tempo**, or type the tempo.

## Install

Download `Mix2DOSetup.exe` from the [latest release](https://github.com/ianrastall/mix2do/releases/latest) and run it on 64-bit Windows 10 (1809 or later) or Windows 11. Setup installs for the current user without administrator rights and adds **Mix2DO** to Start. To keep it on the taskbar, right-click the running icon and choose **Pin to taskbar**.

The CLI is installed beside the app:

```powershell
& "$env:LOCALAPPDATA\Programs\Mix2DO\mix2do-cli.exe" --version
```

## Build

```powershell
. D:\titania\toolchain\Enter-Toolchain.ps1
.\tools\build-ffmpeg.ps1   # once; about five minutes
cmake --preset windows-msvc-release
cmake --build --preset windows-msvc-release
ctest --preset windows-msvc-release
.\installer\build.ps1
.\installer\test.ps1
```

`build\windows-msvc-release\bin` holds the app, the CLI, the C ABI DLL and the tests. Setup is written to `Mix2DOSetup.exe` in the repository root. See [architecture](docs/architecture.md), [handoff](HANDOFF.md) and [third-party dependencies](THIRD_PARTY.md). Mix2DO's own code is in the public domain under [the Unlicense](LICENSE): use it for anything, with no conditions. The libraries and programs it ships with keep their own licenses.
