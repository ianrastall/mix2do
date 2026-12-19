//! Streams a file's first audio stream through ffmpeg as interleaved stereo 32-bit float at the
//! file's own sample rate. ffmpeg does the channel handling; resampling is ours
//! (`engine::resampler`).

use std::ffi::{OsStr, OsString};
use std::path::Path;

use super::process::ChildProcess;
use crate::error::{CoreError, Result};

/// ffmpeg's filter that turns `channels` into stereo: mono is copied to both sides at full
/// level (dual mono), wider layouts use ffmpeg's standard downmix. Empty for stereo.
pub fn stereo_filter(channels: i32) -> &'static str {
    match channels {
        1 => "pan=stereo|c0=c0|c1=c0",
        c if c > 2 => "aformat=channel_layouts=stereo",
        _ => "",
    }
}

pub struct Decoder {
    process: ChildProcess,
    bytes: Vec<u8>,
    /// Bytes at the start of `bytes` that belong to a frame not yet complete.
    partial: usize,
}

const FRAME_BYTES: usize = 2 * size_of::<f32>();

impl Decoder {
    pub fn new(ffmpeg: &Path, file: &Path, channels: i32) -> Result<Self> {
        let filter = stereo_filter(channels);
        let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-v", "error", "-i"].map(OsString::from).to_vec();
        args.push(file.as_os_str().to_owned());
        args.extend(["-map", "0:a:0", "-vn", "-sn", "-dn"].map(OsString::from));
        if !filter.is_empty() {
            args.push("-af".into());
            args.push(filter.into());
        }
        args.extend(["-c:a", "pcm_f32le", "-f", "f32le", "pipe:1"].map(OsString::from));
        let refs: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
        Ok(Self { process: ChildProcess::spawn(ffmpeg, &refs)?, bytes: Vec::new(), partial: 0 })
    }

    /// Fills `out` (interleaved stereo) with up to `out.len() / 2` frames. Returns the number of
    /// frames read; 0 at the end.
    pub fn read(&mut self, out: &mut [f32]) -> Result<usize> {
        let max_frames = out.len() / 2;
        let capacity = max_frames * FRAME_BYTES;
        self.bytes.resize(capacity.max(FRAME_BYTES), 0);
        let mut have = self.partial;
        while have < FRAME_BYTES {
            let got = self.process.read(&mut self.bytes[have..capacity])?;
            if got == 0 {
                return Ok(0); // f32le stereo never ends in a partial frame
            }
            have += got;
        }
        let whole = have - have % FRAME_BYTES;
        for (o, chunk) in out.iter_mut().zip(self.bytes[..whole].as_chunks::<4>().0) {
            *o = f32::from_le_bytes(*chunk);
        }
        self.bytes.copy_within(whole..have, 0);
        self.partial = have - whole;
        Ok(whole / FRAME_BYTES)
    }

    /// Waits for ffmpeg and fails with its message if it failed.
    pub fn finish(&mut self) -> Result<()> {
        if self.process.wait()? != 0 {
            let message = self.process.error_output();
            return Err(CoreError::internal(if message.is_empty() {
                "ffmpeg could not decode the file".to_owned()
            } else {
                format!("ffmpeg: {message}")
            }));
        }
        Ok(())
    }

    pub fn kill(&mut self) {
        self.process.kill();
    }
}
