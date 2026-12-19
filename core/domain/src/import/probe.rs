//! What ffprobe says about a file's first audio stream.

use std::path::Path;

use serde_json::Value;

use super::process::ChildProcess;
use crate::error::{CoreError, Result};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProbeInfo {
    /// ffmpeg codec name: "flac", "mp3", "pcm_s16le", ...
    pub codec: String,
    pub sample_rate: i32,
    pub channels: i32,
    /// Bits per sample where meaningful (lossless), else 0.
    pub bits: i32,
    /// 0 when unknown.
    pub duration_s: f64,
    pub title: String,
    pub artist: String,
    pub album: String,
}

pub fn probe(ffprobe: &Path, file: &Path) -> Result<ProbeInfo> {
    let args: [&std::ffi::OsStr; 9] = [
        "-v".as_ref(),
        "error".as_ref(),
        "-select_streams".as_ref(),
        "a:0".as_ref(),
        "-show_entries".as_ref(),
        "stream=codec_name,sample_rate,channels,bits_per_raw_sample,bits_per_sample,duration:stream_tags:format=duration:format_tags"
            .as_ref(),
        "-of".as_ref(),
        "json".as_ref(),
        file.as_os_str(),
    ];
    let mut proc = ChildProcess::spawn(ffprobe, &args)?;
    let out = proc.read_all()?;
    if proc.wait()? != 0 {
        let message = proc.error_output();
        return Err(CoreError::internal(if message.is_empty() {
            "ffprobe could not read the file".to_owned()
        } else {
            message
        }));
    }
    parse_probe_json(&String::from_utf8_lossy(&out))
}

/// ffprobe reports most numbers as strings ("44100"); accept either.
fn number(obj: &Value, key: &str) -> f64 {
    match obj.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Tag keys vary in case between containers ("TITLE", "title", "Title").
fn tag(tags: Option<&Value>, name: &str) -> String {
    let Some(Value::Object(map)) = tags else { return String::new() };
    map.iter()
        .find(|(k, v)| k.eq_ignore_ascii_case(name) && v.is_string())
        .and_then(|(_, v)| v.as_str())
        .unwrap_or_default()
        .to_owned()
}

/// Container tags win over stream tags.
fn first_tag(format: &Value, stream: &Value, name: &str) -> String {
    let value = tag(format.get("tags"), name);
    if value.is_empty() { tag(stream.get("tags"), name) } else { value }
}

/// Parses `ffprobe -of json` output as produced by [`probe`].
pub fn parse_probe_json(text: &str) -> Result<ProbeInfo> {
    let doc: Value = serde_json::from_str(text).map_err(|e| CoreError::internal(format!("ffprobe output: {e}")))?;
    let stream = doc
        .get("streams")
        .and_then(Value::as_array)
        .and_then(|s| s.first())
        .ok_or_else(|| CoreError::internal("no audio stream"))?;
    let empty = Value::Object(Default::default());
    let format = doc.get("format").unwrap_or(&empty);

    let mut info = ProbeInfo {
        codec: stream.get("codec_name").and_then(Value::as_str).unwrap_or_default().to_owned(),
        sample_rate: number(stream, "sample_rate") as i32,
        channels: number(stream, "channels") as i32,
        bits: number(stream, "bits_per_raw_sample") as i32,
        duration_s: number(stream, "duration"),
        title: first_tag(format, stream, "title"),
        artist: first_tag(format, stream, "artist"),
        album: first_tag(format, stream, "album"),
    };
    if info.bits == 0 {
        info.bits = number(stream, "bits_per_sample") as i32;
    }
    if info.duration_s <= 0.0 {
        info.duration_s = number(format, "duration");
    }
    if info.sample_rate <= 0 || info.channels <= 0 {
        return Err(CoreError::internal("audio stream has no sample rate or channel count"));
    }
    Ok(info)
}

/// Short human description, e.g. "MP3, 44.1 kHz, stereo" or "FLAC, 96 kHz, 24-bit, mono".
pub fn describe_format(info: &ProbeInfo) -> String {
    let codec = if info.codec.starts_with("pcm_") { "PCM".to_owned() } else { info.codec.to_ascii_uppercase() };
    let rate = if info.sample_rate % 1000 == 0 {
        format!("{} kHz", info.sample_rate / 1000)
    } else {
        format!("{:.1} kHz", f64::from(info.sample_rate) / 1000.0)
    };
    let mut s = format!("{codec}, {rate}");
    let lossless = matches!(info.codec.as_str(), "flac" | "alac" | "wavpack" | "ape") || info.codec.starts_with("pcm_");
    if lossless && info.bits > 0 {
        s += &format!(", {}-bit", info.bits);
    }
    match info.channels {
        1 => s += ", mono",
        2 => s += ", stereo",
        n => s += &format!(", {n} ch"),
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::importer::is_cache_format;

    #[test]
    fn reads_stream_fields_and_tags_from_either_section() {
        let info = parse_probe_json(
            r#"{
            "streams": [{ "codec_name": "flac", "sample_rate": "96000", "channels": 2,
                          "bits_per_raw_sample": "24", "tags": { "TITLE": "Stream title", "ALBUM": "An album" } }],
            "format": { "duration": "123.450000", "tags": { "artist": "Format artist", "title": "Format title" } }
        }"#,
        )
        .unwrap();
        assert_eq!(info.codec, "flac");
        assert_eq!((info.sample_rate, info.channels, info.bits), (96000, 2, 24));
        assert!((info.duration_s - 123.45).abs() < 1e-9);
        assert_eq!(info.title, "Format title");
        assert_eq!(info.artist, "Format artist");
        assert_eq!(info.album, "An album");
        assert!(is_cache_format(&info));
    }

    #[test]
    fn falls_back_to_bits_per_sample_and_treats_lossy_as_0_bits() {
        let wav = parse_probe_json(
            r#"{"streams":[{"codec_name":"pcm_s16le","sample_rate":"44100","channels":1,"bits_per_sample":16}],"format":{}}"#,
        )
        .unwrap();
        assert_eq!(wav.bits, 16);
        assert!(!is_cache_format(&wav));
        let mp3 = parse_probe_json(
            r#"{"streams":[{"codec_name":"mp3","sample_rate":"44100","channels":2,"bits_per_raw_sample":"0","duration":"10.0"}]}"#,
        )
        .unwrap();
        assert_eq!(mp3.bits, 0);
        assert!((mp3.duration_s - 10.0).abs() < 1e-9);
    }

    #[test]
    fn rejects_files_without_audio() {
        assert_eq!(parse_probe_json(r#"{"streams":[],"format":{}}"#).unwrap_err().message(), "no audio stream");
        assert!(parse_probe_json(r#"{"streams":[{"codec_name":"mp3"}]}"#).is_err());
    }

    #[test]
    fn a_mono_24_96_flac_is_not_in_cache_format() {
        let info =
            ProbeInfo { codec: "flac".into(), sample_rate: 96000, channels: 1, bits: 24, ..ProbeInfo::default() };
        assert!(!is_cache_format(&info));
    }

    #[test]
    fn describes_formats() {
        let f = |codec: &str, rate, channels, bits| {
            describe_format(&ProbeInfo {
                codec: codec.into(),
                sample_rate: rate,
                channels,
                bits,
                ..ProbeInfo::default()
            })
        };
        assert_eq!(f("mp3", 44100, 2, 0), "MP3, 44.1 kHz, stereo");
        assert_eq!(f("flac", 96000, 1, 24), "FLAC, 96 kHz, 24-bit, mono");
        assert_eq!(f("pcm_s16le", 48000, 6, 16), "PCM, 48 kHz, 16-bit, 6 ch");
    }
}
