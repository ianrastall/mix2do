//! Source identity: XXH3-128 of the whole file.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use xxhash_rust::xxh3::Xxh3;

use crate::error::{CoreError, Result};

/// XXH3-128 of a file as 32 lowercase hex digits (high half first, as the C++ core wrote it).
/// `cancelled` is polled between reads.
pub fn hash_file(path: &Path, cancelled: &dyn Fn() -> bool) -> Result<String> {
    let mut file = File::open(path).map_err(|e| CoreError::internal(format!("cannot open {}: {e}", path.display())))?;
    let mut state = Xxh3::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        if cancelled() {
            return Err(CoreError::Cancelled);
        }
        let got =
            file.read(&mut buffer).map_err(|e| CoreError::internal(format!("cannot read {}: {e}", path.display())))?;
        if got == 0 {
            break;
        }
        state.update(&buffer[..got]);
    }
    Ok(format_hash(state.digest128()))
}

pub fn format_hash(h: u128) -> String {
    format!("{:016x}{:016x}", (h >> 64) as u64, h as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_reference_xxh3_128_of_known_input() {
        // XXH3_128bits("") from the xxHash reference implementation.
        assert_eq!(format_hash(xxhash_rust::xxh3::xxh3_128(b"")), "99aa06d3014798d86001c324468d497f");
    }
}
