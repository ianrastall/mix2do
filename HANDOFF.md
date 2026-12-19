# Handoff

## 19 December 2026 · 0.1.5

FFmpeg is now built here from its 8.0.4 source by `tools/build-ffmpeg.ps1`, under the LGPL, in place of the GPL build of 8.0.1 from gyan.dev. The two programs take 14 MB instead of 198 MB. The source goes on each GitHub release beside Setup.

Compared on 55 generated files, from MP3 to video: the same length, format and tags, and the same sound to within -130 dBFS or exactly. Left out, because they need outside libraries or a network: tracker modules, game music, DASH and IMF packages, and network streams. None of them was in the app's list of file types. `core/domain/testdata` has a small file of each type that is, and the tests read them all.

## 19 December 2026 · 0.1.4

Mix2DO's own code moves from the MIT License to the Unlicense. Setup now carries the license texts of everything in it, collected by `tools/collect-licenses.ps1`. The first release on GitHub.

## 19 December 2026 · 0.1.3

Songs and samples whose file is gone are marked in the timeline, the playlist and the library while the app runs, with a message that lists them. The marks go when the files are back. Before, a missing file was mentioned only when a mix was opened.

Two faults fixed: a song imported again from its new place stayed silent until the next edit, and a song that could not be read once stayed silent until the app was restarted.

## 19 December 2026 · 0.1.2

A segue previewer on the toolbar and in the Playback menu. J and K now step through the segues; P previews the one into the chosen song.

## 19 December 2026 · 0.1.1

Reordering the playlist resets the intros and outros that meet a different song. Before, they kept places set for the old neighbour.

## 19 December 2026 · 0.1.0

The first working version on Titania. See [the plan](docs/plan.md) for decisions and what is open, and [the architecture](docs/architecture.md) for how it fits together. It replaces the Jupiter Mix2DO 0.5.0 and opens its library and mixes (file format 1; this version writes format 2).

The Rush songs in `D:\music-vid\rush-mix` carry a sample rate of 196,000 Hz, which is not a standard rate. Pitch and length are right. Copies at 192,000 Hz are in `D:\music-vid\rush-mix\24-192`. Whether the odd rate is what stopped MixMeister and Audacity has not been tested.

Not verified: a long listening session, and dragging by hand in the installed app beyond the automated mouse tests.

## Performance

Release build, 19 December 2026, Ian's desktop. Corpus: the 20 Rush songs, 10 GB of 24-bit WAV, 19 at 196 kHz and one at 96 kHz; the mix is 142 minutes.

| Step | Time |
| --- | --- |
| Import and analyze all 20 | 26.9 s |
| Export, measuring | 58.0 s |
| Export, writing the FLAC | 205.9 s |
| Export, checking it | 35.1 s |

Command: `mix2do-cli mix --data <folder> <out.flac> <files...>`, with the automatic import thread count. The library and waveforms for it take 27 MB on disk. The app used 95 MB of memory with the mix open.
