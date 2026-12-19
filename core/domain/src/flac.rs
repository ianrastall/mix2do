//! The FLAC cache through libFLAC (libflac-sys, built into this DLL): a writer for 24-bit /
//! 96 kHz stereo and a seekable reader. Files are reached through Rust's `File`, so paths are
//! never handed to C as text.
//!
//! This module and `import::process` hold the core's unsafe code. Each libFLAC call's
//! preconditions are noted where it is made.

use std::ffi::{CStr, CString, c_void};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use libflac_sys as flac;

use crate::SAMPLE_RATE;
use crate::error::{CoreError, Result};

const MAX_SAMPLE: i32 = 8_388_607; // 2^23 - 1
const MIN_SAMPLE: i32 = -8_388_608;

fn encoder_error(encoder: *mut flac::FLAC__StreamEncoder) -> String {
    // SAFETY: `encoder` is a live encoder; the state strings are static and NUL-terminated, and
    // the state indexes them by construction.
    unsafe {
        let state = flac::FLAC__stream_encoder_get_state(encoder);
        let text = *flac::FLAC__StreamEncoderStateString.as_ptr().add(state as usize);
        format!("FLAC encoder: {}", CStr::from_ptr(text).to_string_lossy())
    }
}

struct Sink {
    file: BufWriter<File>,
    failed: Option<std::io::Error>,
}

unsafe extern "C" fn write_cb(
    _: *const flac::FLAC__StreamEncoder,
    buffer: *const flac::FLAC__byte,
    bytes: usize,
    _: u32,
    _: u32,
    client: *mut c_void,
) -> flac::FLAC__StreamEncoderWriteStatus {
    // SAFETY: `client` is the boxed Sink owned by the FlacWriter that registered this callback,
    // and libFLAC passes `bytes` readable bytes at `buffer`.
    let sink = unsafe { &mut *client.cast::<Sink>() };
    let data = unsafe { std::slice::from_raw_parts(buffer, bytes) };
    match sink.file.write_all(data) {
        Ok(()) => flac::FLAC__STREAM_ENCODER_WRITE_STATUS_OK,
        Err(e) => {
            sink.failed = Some(e);
            flac::FLAC__STREAM_ENCODER_WRITE_STATUS_FATAL_ERROR
        }
    }
}

unsafe extern "C" fn seek_cb(
    _: *const flac::FLAC__StreamEncoder,
    offset: flac::FLAC__uint64,
    client: *mut c_void,
) -> flac::FLAC__StreamEncoderSeekStatus {
    // SAFETY: as in `write_cb`.
    let sink = unsafe { &mut *client.cast::<Sink>() };
    match sink.file.seek(SeekFrom::Start(offset)) {
        Ok(_) => flac::FLAC__STREAM_ENCODER_SEEK_STATUS_OK,
        Err(e) => {
            sink.failed = Some(e);
            flac::FLAC__STREAM_ENCODER_SEEK_STATUS_ERROR
        }
    }
}

unsafe extern "C" fn tell_cb(
    _: *const flac::FLAC__StreamEncoder,
    offset: *mut flac::FLAC__uint64,
    client: *mut c_void,
) -> flac::FLAC__StreamEncoderTellStatus {
    // SAFETY: as in `write_cb`; libFLAC passes a writable `offset`.
    let sink = unsafe { &mut *client.cast::<Sink>() };
    match sink.file.stream_position() {
        Ok(p) => {
            unsafe { *offset = p };
            flac::FLAC__STREAM_ENCODER_TELL_STATUS_OK
        }
        Err(_) => flac::FLAC__STREAM_ENCODER_TELL_STATUS_ERROR,
    }
}

/// Writes 24-bit / 96 kHz stereo FLAC (compression level 5, verified while encoding) with a
/// seek table every 10 seconds.
pub struct FlacWriter {
    encoder: *mut flac::FLAC__StreamEncoder,
    metadata: Vec<*mut flac::FLAC__StreamMetadata>,
    /// Owned (from `Box::into_raw`); reached by the callbacks during libFLAC calls only.
    sink: *mut Sink,
    buffer: Vec<i32>,
    clipped: i64,
    finished: bool,
}

// SAFETY: the encoder and its metadata are owned by this value alone and libFLAC keeps no
// thread affinity; the writer is used from one thread at a time.
unsafe impl Send for FlacWriter {}

impl FlacWriter {
    pub fn create(path: &Path, frames_estimate: i64, tags: &[(&str, &str)]) -> Result<Self> {
        let file =
            File::create(path).map_err(|e| CoreError::internal(format!("cannot write {}: {e}", path.display())))?;
        let sink = Box::into_raw(Box::new(Sink { file: BufWriter::with_capacity(1 << 20, file), failed: None }));
        // SAFETY: a fresh encoder; null is checked.
        let encoder = unsafe { flac::FLAC__stream_encoder_new() };
        if encoder.is_null() {
            return Err(CoreError::internal("FLAC encoder: out of memory"));
        }
        let mut writer = Self { encoder, metadata: Vec::new(), sink, buffer: Vec::new(), clipped: 0, finished: false };
        // SAFETY: `encoder` is live and not yet initialised, which is when these may be set. The
        // metadata objects are created by libFLAC, outlive the encoder (freed in Drop after it)
        // and are handed over as an array that stays valid until init.
        unsafe {
            flac::FLAC__stream_encoder_set_verify(encoder, 1);
            flac::FLAC__stream_encoder_set_compression_level(encoder, 5);
            flac::FLAC__stream_encoder_set_channels(encoder, 2);
            flac::FLAC__stream_encoder_set_bits_per_sample(encoder, 24);
            flac::FLAC__stream_encoder_set_sample_rate(encoder, SAMPLE_RATE as u32);
            if frames_estimate > 0 {
                flac::FLAC__stream_encoder_set_total_samples_estimate(encoder, frames_estimate as u64);
            }

            let comments = flac::FLAC__metadata_object_new(flac::FLAC__METADATA_TYPE_VORBIS_COMMENT);
            if !comments.is_null() {
                writer.metadata.push(comments);
                for (name, value) in tags {
                    if value.is_empty() {
                        continue;
                    }
                    let (Ok(n), Ok(v)) = (CString::new(*name), CString::new(*value)) else { continue };
                    let mut entry: flac::FLAC__StreamMetadata_VorbisComment_Entry = std::mem::zeroed();
                    if flac::FLAC__metadata_object_vorbiscomment_entry_from_name_value_pair(
                        &mut entry,
                        n.as_ptr(),
                        v.as_ptr(),
                    ) != 0
                    {
                        // copy = false: the object takes the entry's buffer.
                        flac::FLAC__metadata_object_vorbiscomment_append_comment(comments, entry, 0);
                    }
                }
            }
            if frames_estimate > 0 {
                // Placeholders the encoder fills in when it finishes.
                let seek = flac::FLAC__metadata_object_new(flac::FLAC__METADATA_TYPE_SEEKTABLE);
                if !seek.is_null() {
                    writer.metadata.push(seek);
                    flac::FLAC__metadata_object_seektable_template_append_spaced_points_by_samples(
                        seek,
                        10 * SAMPLE_RATE as u32,
                        frames_estimate as u64,
                    );
                    flac::FLAC__metadata_object_seektable_template_sort(seek, 1);
                }
            }
            flac::FLAC__stream_encoder_set_metadata(
                encoder,
                writer.metadata.as_mut_ptr(),
                writer.metadata.len() as u32,
            );

            let client = writer.sink.cast::<c_void>();
            let status = flac::FLAC__stream_encoder_init_stream(
                encoder,
                Some(write_cb),
                Some(seek_cb),
                Some(tell_cb),
                None,
                client,
            );
            if status != flac::FLAC__STREAM_ENCODER_INIT_STATUS_OK {
                writer.finished = true; // nothing to finish
                return Err(CoreError::internal(format!("{} ({})", encoder_error(encoder), path.display())));
            }
        }
        Ok(writer)
    }

    /// Multiplies by `gain` and stores 24-bit samples. Values beyond full scale are clamped and
    /// counted in [`Self::clipped_samples`].
    pub fn write(&mut self, interleaved: &[f32], gain: f32) -> Result<()> {
        self.buffer.clear();
        for &v in interleaved {
            let x = f64::from(v) * f64::from(gain) * f64::from(MAX_SAMPLE);
            let s = if x > f64::from(MAX_SAMPLE) {
                self.clipped += 1;
                MAX_SAMPLE
            } else if x < f64::from(MIN_SAMPLE) {
                self.clipped += 1;
                MIN_SAMPLE
            } else {
                x.round() as i32
            };
            self.buffer.push(s);
        }
        let frames = (self.buffer.len() / 2) as u32;
        // SAFETY: a live, initialised encoder and `frames * 2` samples in the buffer.
        let ok = unsafe { flac::FLAC__stream_encoder_process_interleaved(self.encoder, self.buffer.as_ptr(), frames) };
        if ok == 0 {
            return Err(self.failure());
        }
        Ok(())
    }

    fn sink(&mut self) -> &mut Sink {
        // SAFETY: owned by this writer; no libFLAC call is running while this reference lives.
        unsafe { &mut *self.sink }
    }

    fn failure(&mut self) -> CoreError {
        match self.sink().failed.take() {
            Some(e) => CoreError::internal(format!("cannot write FLAC: {e}")),
            None => CoreError::internal(encoder_error(self.encoder)),
        }
    }

    /// Completes the file. Fails if encoding or verification failed.
    pub fn finish(mut self) -> Result<i64> {
        self.finished = true;
        // SAFETY: a live, initialised encoder, finished once.
        let ok = unsafe { flac::FLAC__stream_encoder_finish(self.encoder) };
        if ok == 0 {
            return Err(self.failure());
        }
        self.sink().file.flush().map_err(|e| CoreError::internal(format!("cannot write FLAC: {e}")))?;
        Ok(self.clipped)
    }

    pub fn clipped_samples(&self) -> i64 {
        self.clipped
    }
}

impl Drop for FlacWriter {
    fn drop(&mut self) {
        // SAFETY: the encoder and metadata were created by libFLAC and are freed once, the
        // metadata after the encoder that refers to it.
        unsafe {
            if !self.finished {
                flac::FLAC__stream_encoder_finish(self.encoder);
            }
            flac::FLAC__stream_encoder_delete(self.encoder);
            for m in self.metadata.drain(..) {
                flac::FLAC__metadata_object_delete(m);
            }
            drop(Box::from_raw(self.sink));
        }
    }
}

// ---- Reader ------------------------------------------------------------------------------------

struct Source {
    file: BufReader<File>,
    length: u64,
    total: i64,
    bits: u32,
    pending: Vec<f32>,
    decode_error: bool,
}

unsafe extern "C" fn read_cb(
    _: *const flac::FLAC__StreamDecoder,
    buffer: *mut flac::FLAC__byte,
    bytes: *mut usize,
    client: *mut c_void,
) -> flac::FLAC__StreamDecoderReadStatus {
    // SAFETY: `client` is the boxed Source owned by the TrackReader; libFLAC passes a writable
    // buffer of `*bytes` bytes.
    let source = unsafe { &mut *client.cast::<Source>() };
    let want = unsafe { *bytes };
    let out = unsafe { std::slice::from_raw_parts_mut(buffer, want) };
    match source.file.read(out) {
        Ok(0) => {
            unsafe { *bytes = 0 };
            flac::FLAC__STREAM_DECODER_READ_STATUS_END_OF_STREAM
        }
        Ok(n) => {
            unsafe { *bytes = n };
            flac::FLAC__STREAM_DECODER_READ_STATUS_CONTINUE
        }
        Err(_) => flac::FLAC__STREAM_DECODER_READ_STATUS_ABORT,
    }
}

unsafe extern "C" fn dec_seek_cb(
    _: *const flac::FLAC__StreamDecoder,
    offset: flac::FLAC__uint64,
    client: *mut c_void,
) -> flac::FLAC__StreamDecoderSeekStatus {
    // SAFETY: as in `read_cb`.
    let source = unsafe { &mut *client.cast::<Source>() };
    match source.file.seek(SeekFrom::Start(offset)) {
        Ok(_) => flac::FLAC__STREAM_DECODER_SEEK_STATUS_OK,
        Err(_) => flac::FLAC__STREAM_DECODER_SEEK_STATUS_ERROR,
    }
}

unsafe extern "C" fn dec_tell_cb(
    _: *const flac::FLAC__StreamDecoder,
    offset: *mut flac::FLAC__uint64,
    client: *mut c_void,
) -> flac::FLAC__StreamDecoderTellStatus {
    // SAFETY: as in `read_cb`; `offset` is writable.
    let source = unsafe { &mut *client.cast::<Source>() };
    match source.file.stream_position() {
        Ok(p) => {
            unsafe { *offset = p };
            flac::FLAC__STREAM_DECODER_TELL_STATUS_OK
        }
        Err(_) => flac::FLAC__STREAM_DECODER_TELL_STATUS_ERROR,
    }
}

unsafe extern "C" fn length_cb(
    _: *const flac::FLAC__StreamDecoder,
    length: *mut flac::FLAC__uint64,
    client: *mut c_void,
) -> flac::FLAC__StreamDecoderLengthStatus {
    // SAFETY: as in `read_cb`; `length` is writable.
    let source = unsafe { &*client.cast::<Source>() };
    unsafe { *length = source.length };
    flac::FLAC__STREAM_DECODER_LENGTH_STATUS_OK
}

unsafe extern "C" fn eof_cb(_: *const flac::FLAC__StreamDecoder, client: *mut c_void) -> flac::FLAC__bool {
    // SAFETY: as in `read_cb`.
    let source = unsafe { &mut *client.cast::<Source>() };
    let at = source.file.stream_position().unwrap_or(source.length);
    i32::from(at >= source.length)
}

unsafe extern "C" fn dec_write_cb(
    _: *const flac::FLAC__StreamDecoder,
    frame: *const flac::FLAC__Frame,
    buffer: *const *const flac::FLAC__int32,
    client: *mut c_void,
) -> flac::FLAC__StreamDecoderWriteStatus {
    // SAFETY: as in `read_cb`; libFLAC passes a decoded frame with one buffer of `blocksize`
    // samples per channel.
    let source = unsafe { &mut *client.cast::<Source>() };
    let header = unsafe { &(*frame).header };
    let n = header.blocksize as usize;
    let channels = header.channels as usize;
    let left = unsafe { std::slice::from_raw_parts(*buffer, n) };
    let right = unsafe { std::slice::from_raw_parts(*buffer.add(if channels > 1 { 1 } else { 0 }), n) };
    let scale = 1.0 / (1u32 << (source.bits.max(1) - 1)) as f32;
    source.pending.reserve(n * 2);
    for i in 0..n {
        source.pending.push(left[i] as f32 * scale);
        source.pending.push(right[i] as f32 * scale);
    }
    flac::FLAC__STREAM_DECODER_WRITE_STATUS_CONTINUE
}

unsafe extern "C" fn dec_metadata_cb(
    _: *const flac::FLAC__StreamDecoder,
    metadata: *const flac::FLAC__StreamMetadata,
    client: *mut c_void,
) {
    // SAFETY: as in `read_cb`; a STREAMINFO block carries the stream_info member.
    let source = unsafe { &mut *client.cast::<Source>() };
    let m = unsafe { &*metadata };
    if m.type_ == flac::FLAC__METADATA_TYPE_STREAMINFO {
        let info = unsafe { m.data.stream_info };
        source.total = info.total_samples as i64;
        source.bits = info.bits_per_sample;
    }
}

unsafe extern "C" fn dec_error_cb(
    _: *const flac::FLAC__StreamDecoder,
    _: flac::FLAC__StreamDecoderErrorStatus,
    client: *mut c_void,
) {
    // SAFETY: owned by the reader that registered this callback.
    unsafe { (*client.cast::<Source>()).decode_error = true };
}

/// Reads a cached FLAC as interleaved stereo float, sequentially or from any frame. One per
/// voice; not shared between threads.
pub struct TrackReader {
    decoder: *mut flac::FLAC__StreamDecoder,
    /// Owned (from `Box::into_raw`); reached by the callbacks during libFLAC calls only.
    source: *mut Source,
    position: i64,
    /// Frames of `source.pending` already read.
    pending_at: usize,
}

// SAFETY: the decoder is owned by this value alone and libFLAC keeps no thread affinity.
unsafe impl Send for TrackReader {}

impl TrackReader {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|e| CoreError::internal(format!("cannot open {}: {e}", path.display())))?;
        let length = file.metadata().map(|m| m.len()).unwrap_or(0);
        // Large reads keep two tracks streaming from a spinning disk without stalls.
        let source = Box::into_raw(Box::new(Source {
            file: BufReader::with_capacity(1 << 20, file),
            length,
            total: 0,
            bits: 24,
            pending: Vec::new(),
            decode_error: false,
        }));
        // SAFETY: a fresh decoder; null is checked.
        let decoder = unsafe { flac::FLAC__stream_decoder_new() };
        if decoder.is_null() {
            // SAFETY: from Box::into_raw above, not shared yet.
            drop(unsafe { Box::from_raw(source) });
            return Err(CoreError::internal("FLAC decoder: out of memory"));
        }
        let reader = Self { decoder, source, position: 0, pending_at: 0 };
        let client = source.cast::<c_void>();
        // SAFETY: a live decoder; the callbacks use `client`, which the reader owns and keeps at
        // a fixed address (boxed) for the decoder's life.
        let ok = unsafe {
            flac::FLAC__stream_decoder_init_stream(
                decoder,
                Some(read_cb),
                Some(dec_seek_cb),
                Some(dec_tell_cb),
                Some(length_cb),
                Some(eof_cb),
                Some(dec_write_cb),
                Some(dec_metadata_cb),
                Some(dec_error_cb),
                client,
            ) == flac::FLAC__STREAM_DECODER_INIT_STATUS_OK
                && flac::FLAC__stream_decoder_process_until_end_of_metadata(decoder) != 0
        };
        if !ok || reader.src().total <= 0 {
            return Err(CoreError::internal(format!("unreadable FLAC: {}", path.display())));
        }
        Ok(reader)
    }

    fn src(&self) -> &Source {
        // SAFETY: owned by this reader; no libFLAC call is running while this reference lives.
        unsafe { &*self.source }
    }

    fn src_mut(&mut self) -> &mut Source {
        // SAFETY: as in `src`.
        unsafe { &mut *self.source }
    }

    pub fn frames(&self) -> i64 {
        self.src().total
    }

    /// The frame the next read starts at.
    pub fn position(&self) -> i64 {
        self.position
    }

    pub fn had_decode_error(&self) -> bool {
        self.src().decode_error
    }

    /// Fills `out` (interleaved stereo) with up to `out.len() / 2` frames; returns how many
    /// (fewer only at the end of the file).
    pub fn read(&mut self, out: &mut [f32]) -> usize {
        let count = out.len() / 2;
        let mut done = 0;
        while done < count {
            let available = self.src().pending.len() / 2 - self.pending_at;
            if available > 0 {
                let take = available.min(count - done);
                let from = 2 * self.pending_at;
                out[2 * done..2 * (done + take)].copy_from_slice(&self.src().pending[from..from + 2 * take]);
                self.pending_at += take;
                done += take;
                self.position += take as i64;
                continue;
            }
            self.src_mut().pending.clear();
            self.pending_at = 0;
            // SAFETY: a live, initialised decoder.
            let more = unsafe {
                flac::FLAC__stream_decoder_get_state(self.decoder) != flac::FLAC__STREAM_DECODER_END_OF_STREAM
                    && flac::FLAC__stream_decoder_process_single(self.decoder) != 0
            };
            if !more {
                break; // the end, or a broken stream: the rest plays as silence
            }
        }
        done
    }

    pub fn seek(&mut self, frame: i64) -> Result<()> {
        let total = self.src().total;
        let frame = frame.clamp(0, total);
        self.src_mut().pending.clear();
        self.pending_at = 0;
        self.position = frame;
        if frame >= total {
            return Ok(()); // reads return nothing
        }
        // SAFETY: a live, initialised decoder. The write callback delivers the target frame
        // trimmed to start at `frame`.
        unsafe {
            if flac::FLAC__stream_decoder_seek_absolute(self.decoder, frame as u64) == 0 {
                // After a failed seek the decoder must be flushed before it can try again.
                flac::FLAC__stream_decoder_flush(self.decoder);
                (*self.source).pending.clear();
                if flac::FLAC__stream_decoder_seek_absolute(self.decoder, frame as u64) == 0 {
                    return Err(CoreError::internal("FLAC seek failed"));
                }
            }
        }
        Ok(())
    }
}

impl Drop for TrackReader {
    fn drop(&mut self) {
        // SAFETY: the decoder was created by libFLAC and is freed once.
        unsafe {
            flac::FLAC__stream_decoder_finish(self.decoder);
            flac::FLAC__stream_decoder_delete(self.decoder);
            drop(Box::from_raw(self.source));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::analyzer::tests::stereo_sine;

    fn write(path: &Path, audio: &[f32], gain: f32) -> i64 {
        let mut w = FlacWriter::create(path, (audio.len() / 2) as i64, &[("TITLE", "A title")]).unwrap();
        w.write(audio, gain).unwrap();
        w.finish().unwrap()
    }

    #[test]
    fn stores_24_96_stereo_at_the_given_gain_under_a_non_ascii_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tëst 日本.flac");
        let audio = stereo_sine(96000.0, 1.0, 440.0, 0.9);
        assert_eq!(write(&path, &audio, 0.5), 0);

        let mut r = TrackReader::open(&path).unwrap();
        assert_eq!(r.frames(), 96000);
        let mut back = vec![0.0f32; audio.len()];
        assert_eq!(r.read(&mut back), 96000);
        for i in (0..audio.len()).step_by(997) {
            assert!((f64::from(back[i]) * 8388608.0 / 8388607.0 - f64::from(audio[i]) * 0.5).abs() <= 2.0 / 8388607.0);
        }
    }

    #[test]
    fn clamps_and_counts_samples_beyond_full_scale() {
        let dir = tempfile::tempdir().unwrap();
        let audio = stereo_sine(96000.0, 0.1, 440.0, 1.5);
        assert!(write(&dir.path().join("hot.flac"), &audio, 1.0) > 0);
    }

    #[test]
    fn reads_exactly_sequentially_and_after_seeks() {
        let dir = tempfile::tempdir().unwrap();
        let audio = stereo_sine(96000.0, 3.0, 440.0, 0.5);
        let path = dir.path().join("t.flac");
        write(&path, &audio, 1.0);

        let mut r = TrackReader::open(&path).unwrap();
        assert_eq!(r.frames(), 3 * 96000);
        let mut all = vec![0.0f32; audio.len()];
        assert_eq!(r.read(&mut all), 3 * 96000);
        for i in (0..all.len()).step_by(4099) {
            assert!((all[i] - audio[i]).abs() <= 1e-5 * (1.0 + audio[i].abs()));
        }
        let mut tail = [0.0f32; 20];
        assert_eq!(r.read(&mut tail), 0);

        let mut chunk = vec![0.0f32; 200];
        for at in [123_457i64, 5, 2 * 96000 + 77, 0, 3 * 96000 - 50] {
            r.seek(at).unwrap();
            assert_eq!(r.position(), at);
            let got = r.read(&mut chunk);
            assert_eq!(got as i64, 100.min(3 * 96000 - at));
            for i in 0..got * 2 {
                assert_eq!(chunk[i], all[at as usize * 2 + i]);
            }
        }
    }
}
