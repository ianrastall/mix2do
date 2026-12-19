//! Import: probe, decode (and resample) through ffmpeg, measure, and write the 24/96 FLAC cache
//! and its peak file.

pub mod analyzer;
pub mod beats;
pub mod decoder;
pub mod hash;
pub mod importer;
pub mod peaks;
pub mod probe;
pub mod process;
pub mod queue;

#[cfg(test)]
mod tests;
