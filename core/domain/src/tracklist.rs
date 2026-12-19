//! The text files that go with a mix: a tracklist in YouTube's chapter format and a cue sheet.
//! Both cut the mix where each track takes over: at its live start, and at 0 for the first.

use std::fmt::Write;

use crate::SAMPLE_RATE;
use crate::library::TrackRecord;
use crate::model::{Frames, Project, TrackId, compute_layout};

struct Line {
    start: Frames,
    artist: String,
    title: String,
}

fn lines(project: &Project, find: impl Fn(TrackId) -> Option<TrackRecord>) -> Vec<Line> {
    let layout = compute_layout(project);
    project
        .playlist
        .iter()
        .zip(&layout.entries)
        .enumerate()
        .map(|(i, (e, at))| {
            let (artist, title) =
                find(e.track).map_or((String::new(), "(missing track)".into()), |t| (t.artist, t.title));
            Line { start: if i == 0 { 0 } else { at.start + e.intro - e.r#in }, artist, title }
        })
        .collect()
}

/// "0:03:24 Artist - Title" for each track.
pub fn tracklist(project: &Project, brackets: bool, find: impl Fn(TrackId) -> Option<TrackRecord>) -> String {
    let mut text = String::new();
    for l in lines(project, find) {
        let s = (l.start + SAMPLE_RATE / 2) / SAMPLE_RATE;
        let time = format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
        let time = if brackets { format!("[{time}]") } else { time };
        let artist = if l.artist.is_empty() { String::new() } else { format!("{} - ", l.artist) };
        let _ = writeln!(text, "{time} {artist}{}", l.title);
    }
    text
}

/// `None` when the playlist does not fit the format: more than 99 tracks, or indexes that would
/// not be in order.
pub fn cue_sheet(project: &Project, audio_file: &str, find: impl Fn(TrackId) -> Option<TrackRecord>) -> Option<String> {
    const UNIT: Frames = SAMPLE_RATE / 75;
    let lines = lines(project, find);
    if lines.is_empty() || lines.len() > 99 {
        return None;
    }
    let clean = |s: &str| s.replace('"', "'").replace(['\r', '\n', '\0'], " ");
    let length = compute_layout(project).length;
    let mut text = format!("FILE \"{audio_file}\" WAVE\r\n");
    let mut previous = -1;
    for (i, l) in lines.iter().enumerate() {
        let index = (l.start + UNIT / 2) / UNIT;
        if index <= previous || index * UNIT >= length {
            return None;
        }
        previous = index;
        let _ = write!(text, "  TRACK {:02} AUDIO\r\n    TITLE \"{}\"\r\n", i + 1, clean(&l.title));
        if !l.artist.is_empty() {
            let _ = write!(text, "    PERFORMER \"{}\"\r\n", clean(&l.artist));
        }
        let _ = write!(text, "    INDEX 01 {:02}:{:02}:{:02}\r\n", index / 4500, index / 75 % 60, index % 75);
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Entry;

    #[test]
    fn tracks_are_listed_where_they_take_over() {
        const S: Frames = SAMPLE_RATE;
        let entry = |id, track| Entry {
            id,
            track,
            length: 200 * S,
            r#in: 2 * S,
            intro: 10 * S,
            outro: 190 * S,
            out: 195 * S,
            ..Entry::default()
        };
        let project = Project { playlist: vec![entry(1, 1), entry(2, 2)], next_id: 3, ..Project::default() };
        let find = |id| {
            (id == 1).then(|| TrackRecord { artist: "Rush".into(), title: "\"YYZ\"".into(), ..TrackRecord::default() })
        };
        assert_eq!(tracklist(&project, false, find), "0:00:00 Rush - \"YYZ\"\n0:03:08 (missing track)\n");
        assert!(tracklist(&project, true, find).starts_with("[0:00:00] Rush"));
        let cue = cue_sheet(&project, "mix.flac", find).unwrap();
        assert!(cue.contains("TITLE \"'YYZ'\"\r\n    PERFORMER \"Rush\"\r\n    INDEX 01 00:00:00"));
        assert!(cue.contains("INDEX 01 03:08:00"));
        assert!(cue_sheet(&Project::default(), "mix.flac", find).is_none());
    }
}
