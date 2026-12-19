# Mix2DO plan

Mix2DO replaces MixMeister for Ian, who has used it daily for twenty years. The first job is redoing the Rush mix by hand: 20 songs, about 2 h 20 min, at 24 bits and up to 196 kHz, which MixMeister 7 and Audacity could not work with.

## Decisions

- **How a mix works** (Ian, 19 December 2026): import into the library, add to the playlist, rearrange there. Intros and outros are set inside the songs. Songs snap to them and cannot be dragged.
- **Reordering resets** the intros and outros that meet a different song (Ian, 19 December 2026).
- **First tools**: trim and fades, the volume line, the samples lane.
- **Leveling** to -16 LUFS is a setting, on by default.
- **The Rust core of the Jupiter app carries over**, extended with in-place playback, the volume line, sample trims and removing tracks. The Jupiter interface does not.
- **Files are played in place.** The Rush songs would otherwise take a second 10 GB.
- **Deliverables go in the project root**, at most one subfolder deep.

## Done in 0.1.0

Library, playlist, timeline, samples, volume lines, fades, undo, saved mixes, playback, export with tracklist and cue sheet, settings, installer.

## Open

- Export at 192 kHz. Export is 24-bit 96 kHz.
- Splitting and cutting a song. Not chosen for the first version.
- Tempo and beat matching, which MixMeister has. Not asked for yet.
- Editing titles and artists in the library.
