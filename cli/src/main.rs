//! Mix2DO's command line.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mixcore::engine::export::ExportPhase;
use mixcore::library::TrackKind;
use mixcore::{Core, CoreConfig, EventKind, SAMPLE_RATE};

const USAGE: &str = "\
Usage: mix2do-cli --version
       mix2do-cli --help
       mix2do-cli mix --data <folder> <out.flac> <audio files...>

mix imports the files into a library in <folder>, plays them in the order given with their default
intros and outros, and writes the mix, its tracklist and its cue sheet. It prints how long each
step took. <folder> may be empty or hold an earlier library; its current mix is replaced.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let outcome = match words.as_slice() {
        ["--version"] => {
            println!("mix2do-cli {}", mixcore::VERSION);
            Ok(())
        }
        ["--help"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["mix", "--data", data, out, files @ ..] if !files.is_empty() => mix(data, out, files),
        _ => Err(USAGE.into()),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn mix(data: &str, out: &str, files: &[&str]) -> Result<(), String> {
    let text = |e: mixcore::CoreError| e.message().to_owned();
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let data = std::path::absolute(data).map_err(|e| e.to_string())?;
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_owned)).unwrap_or_default();
    let config = CoreConfig {
        cache_dir: data.join("cache"),
        data_dir: data,
        ffmpeg_dir: beside.join("ffmpeg"),
        import_threads: 0,
        null_audio: true,
    };
    let core = Core::new(
        config,
        std::sync::Arc::new(move |e| {
            let _ = tx.lock().map(|tx| tx.send(e));
        }),
    )
    .map_err(text)?;

    let started = Instant::now();
    let paths =
        files.iter().map(std::path::absolute).collect::<Result<Vec<PathBuf>, _>>().map_err(|e| e.to_string())?;
    let first = core.import(paths, TrackKind::Track).map_err(text)?;
    let mut tracks = vec![0u64; files.len()];
    let mut left = files.len();
    while left > 0 {
        let e = rx.recv().map_err(|e| e.to_string())?;
        if !e.ends_job() {
            continue;
        }
        if !matches!(e.kind, EventKind::ImportFinished | EventKind::ImportDuplicate) || e.track_id == 0 {
            return Err(format!("{}: {}", e.path, e.message));
        }
        tracks[(e.job_id - first) as usize] = e.track_id;
        left -= 1;
    }
    println!("import  {:8.2} s  {} files", started.elapsed().as_secs_f64(), files.len());

    core.new_project().map_err(text)?;
    core.insert_tracks(0, &tracks).map_err(text)?;
    let length = core.read(|d| d.layout().length);
    println!("mix     {:8.2} min", length as f64 / SAMPLE_RATE as f64 / 60.0);

    let mut phase = ExportPhase::Idle;
    let mut since = Instant::now();
    core.export_mix(std::path::absolute(out).map_err(|e| e.to_string())?, false).map_err(text)?;
    loop {
        let s = core.export_status();
        if s.phase != phase {
            if phase != ExportPhase::Idle {
                println!("{phase:<9?}{:7.2} s", since.elapsed().as_secs_f64());
            }
            (phase, since) = (s.phase, Instant::now());
        }
        match s.phase {
            ExportPhase::Completed => {
                println!("peak    {:8.2} dBTP, mix lowered {:.2} dB", s.true_peak_dbtp, s.master_reduction_db);
                return Ok(());
            }
            ExportPhase::Failed | ExportPhase::Cancelled => return Err(s.message),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}
