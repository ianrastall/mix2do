//! File replacement that tolerates the scanners Windows runs on new files.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use crate::error::{CoreError, Result};

const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_SHARING_VIOLATION: i32 = 32;
const ERROR_LOCK_VIOLATION: i32 = 33;

/// Renames `from` over `to`. A file that was just written is often held open for a moment by an
/// antivirus scanner or the search indexer, so sharing and access errors are retried for about
/// two seconds.
pub fn rename_replacing(from: &Path, to: &Path) -> Result<()> {
    let mut last = None;
    for _ in 0..40 {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let retry = matches!(
                    e.raw_os_error(),
                    Some(ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED | ERROR_LOCK_VIOLATION)
                );
                last = Some(e);
                if !retry {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    let e = last.expect("at least one attempt");
    Err(CoreError::internal(format!("cannot replace {}: {e}", to.display())))
}

/// Writes beside, then swaps in, so a crash never leaves half a file.
pub fn write_replacing(path: &Path, bytes: &[u8]) -> Result<()> {
    let save_error = |e| CoreError::internal(format!("cannot save {}: {e}", path.display()));
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(save_error)?;
    file.write_all(bytes).and_then(|()| file.as_file().sync_data()).map_err(save_error)?;
    let temp = file.into_temp_path();
    rename_replacing(&temp, path)
}
