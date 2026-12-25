//! `syncprobe`: capture the first minutes of several live Twitch
//! broadcasts that share a room, decode their audio (and video), and
//! measure how the feeds line up — by PDT first, then by measured
//! cross-correlation, window by window.
//!
//! Subcommands:
//!
//! - `capture` — DVR playlist + segment download + PDT manifest per login
//! - `decode` — ffmpeg: audio track → mono 16 kHz PCM, video → mp4 (copy)
//! - `analyze` — envelope coarse lag + GCC-PHAT window tracking + robust
//!   offset/drift fit + shared→split transition detection, per pair
//! - `frames` — grab a still from each feed at one wall-clock instant, for
//!   eyeballing visual sync
//!
//! The DSP and its conventions live in `dsp` and `analyze`; the capture
//! layout (`<out>/<login>/{audio,video}/segs`, `manifest.json`,
//! `audio.pcm`, `video.mp4`) is documented in `notes/audio-sync.md`.
// Casts between sample counts (f64 seconds ↔ i64 samples) are the DSP
// norm here and are allowed crate-wide rather than fought per line.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    // Sample/index casts are bounded by in-memory buffers (minutes of
    // 16 kHz audio), never by untrusted values near usize::MAX.
    clippy::cast_possible_wrap,
    // Textbook DSP formulas stay in textbook form: FMA contraction
    // would make results differ between targets with and without FMA.
    clippy::suboptimal_flops
)]

mod analyze;
mod capture;
mod dsp;
mod playlist;
mod sha1;

use std::collections::BTreeMap;
use std::error::Error;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use clap::Args;
use clap::Parser;
use clap::Subcommand;

use crate::analyze::CapturedAudio;
use crate::analyze::Params;
use crate::capture::SAMPLE_RATE;

#[derive(Parser, Debug)]
#[command(
    author,
    version,
    about = "Cross-correlate live room-mates' audio to sync their feeds"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Download the first N minutes of audio (+ video) DVR per login,
    /// with a PDT manifest per broadcast.
    Capture(CaptureArgs),
    /// Decode captured tracks: audio.pcm (16 kHz mono f32le) and
    /// video.mp4 (stream copy).
    Decode(DecodeArgs),
    /// Cross-correlate decoded pairs: coarse lag, per-window GCC-PHAT
    /// track, offset/drift fit, transition time. Writes report.json.
    Analyze(AnalyzeArgs),
    /// Extract one still per feed at a single wall-clock instant.
    Frames(FramesArgs),
    /// Resample feed B onto A's timeline using the tracked offset(t)
    /// from analyze's report.json (continuous drift correction).
    Warp(WarpArgs),
}

#[derive(Args, Debug)]
struct WarpArgs {
    /// Capture root containing <login>/ directories and report.json
    dir: PathBuf,
    /// Pair to warp, `a:b` (B is warped onto A); must match an analyzed pair
    pair: String,
    /// Output PCM path (default <dir>/<b>-synced-to-<a>.pcm)
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Args, Debug)]
struct CaptureArgs {
    /// Channel logins (twitch.tv/<login>)
    logins: Vec<String>,
    /// Capture root; each login lands in <out>/<login>/
    #[arg(long, default_value = "captures/sync")]
    out: PathBuf,
    /// Minutes from broadcast start to capture
    #[arg(long, default_value_t = 15)]
    minutes: u64,
    /// Audio variant preference (repeatable); default:
    /// `audio_only`, `chunked`, `720p60`, `480p30`, `360p30`
    #[arg(long = "audio-variant")]
    audio_variants: Vec<String>,
    /// Video variant preference (repeatable); default:
    /// 720p60, chunked, 480p30, 360p30
    #[arg(long = "video-variant")]
    video_variants: Vec<String>,
    /// Skip the video track
    #[arg(long)]
    no_video: bool,
}

#[derive(Args, Debug)]
struct DecodeArgs {
    /// Capture root containing <login>/ directories
    dir: PathBuf,
    /// Logins to decode (default: every captured login)
    logins: Vec<String>,
}

#[derive(Args, Debug)]
struct AnalyzeArgs {
    /// Capture root containing <login>/ directories
    dir: PathBuf,
    /// One pair per flag, `a:b` logins. Default: all unordered pairs.
    #[arg(long)]
    pair: Vec<String>,
    #[arg(long, default_value_t = 8.0)]
    window: f64,
    #[arg(long, default_value_t = 4.0)]
    hop: f64,
    /// GCC-PHAT search half-width around the coarse lag, seconds
    #[arg(long, default_value_t = 1.0)]
    search: f64,
}

#[derive(Args, Debug)]
struct FramesArgs {
    /// Capture root containing <login>/ directories
    dir: PathBuf,
    /// Logins (default: every captured login with video.mp4)
    logins: Vec<String>,
    /// Wall-clock instant for every feed, ISO-8601 UTC
    /// (e.g. 2026-12-14T20:07:00Z)
    #[arg(long)]
    at: String,
    /// Output directory for the stills
    #[arg(long)]
    out: Option<PathBuf>,
}

fn main() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse();
    match &cli.command {
        Command::Capture(args) => capture(args),
        Command::Decode(args) => decode(args),
        Command::Analyze(args) => analyze(args),
        Command::Frames(args) => frames(args),
        Command::Warp(args) => warp(args),
    }
}

fn capture(args: &CaptureArgs) -> Result<(), Box<dyn Error>> {
    let audio_variants = if args.audio_variants.is_empty() {
        vec![
            "audio_only".to_owned(),
            "chunked".to_owned(),
            "720p60".to_owned(),
            "480p30".to_owned(),
            "360p30".to_owned(),
        ]
    } else {
        args.audio_variants.clone()
    };
    let default_video = if args.video_variants.is_empty() {
        vec![
            "720p60".to_owned(),
            "chunked".to_owned(),
            "480p30".to_owned(),
            "360p30".to_owned(),
        ]
    } else {
        args.video_variants.clone()
    };
    let (video_variants, label) = if args.no_video {
        (None, "audio only")
    } else {
        (Some(default_video.as_slice()), "audio+video")
    };
    let mut failures = 0usize;
    for login in &args.logins {
        match capture::capture_stream(
            login,
            &args.out,
            args.minutes,
            &audio_variants,
            video_variants,
        ) {
            Ok(_) => println!("capture: {login} done ({label}, {} min)", args.minutes),
            Err(error) => {
                failures += 1;
                eprintln!("capture: {login} FAILED: {error}");
            }
        }
    }
    if failures > 0 {
        return Err(format!("{failures} capture(s) failed").into());
    }
    Ok(())
}

fn decode(args: &DecodeArgs) -> Result<(), Box<dyn Error>> {
    let logins = selected_logins(&args.dir, &args.logins);
    if logins.is_empty() {
        return Err(format!("no captured logins under {}", args.dir.display()).into());
    }
    let mut failures = 0usize;
    for login in &logins {
        if let Err(error) = capture::decode_stream(&args.dir.join(login)) {
            failures += 1;
            eprintln!("decode: {login} FAILED: {error}");
        }
    }
    if failures > 0 {
        return Err(format!("{failures} decode(s) failed").into());
    }
    Ok(())
}

fn selected_logins(dir: &std::path::Path, requested: &[String]) -> Vec<String> {
    if !requested.is_empty() {
        return requested
            .iter()
            .map(|login| login.to_ascii_lowercase())
            .collect();
    }
    capture::captured_logins(dir)
}

/// Threads worth starting for CPU-bound work.
fn worker_count() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

/// `work` over `items` on every core, results in input order. Workers take
/// the next item as they finish one, so uneven items still balance.
fn parallel_map<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if let [item] = items {
        return vec![work(item)];
    }
    let next = AtomicUsize::new(0);
    let worker = || {
        let mut done = Vec::new();
        while let Some((index, item)) = {
            let index = next.fetch_add(1, Ordering::Relaxed);
            items.get(index).map(|item| (index, item))
        } {
            done.push((index, work(item)));
        }
        done
    };
    let mut results: Vec<(usize, R)> = std::thread::scope(|scope| {
        // Collected so every worker is running before the first join.
        #[allow(clippy::needless_collect)]
        let handles: Vec<_> = (0..worker_count().min(items.len()))
            .map(|_| scope.spawn(worker))
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| match handle.join() {
                Ok(done) => done,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

fn analyze(args: &AnalyzeArgs) -> Result<(), Box<dyn Error>> {
    let logins = capture::captured_logins(&args.dir);
    let mut streams: BTreeMap<String, CapturedAudio> = BTreeMap::new();
    let loads = parallel_map(&logins, |login| {
        let login_dir = args.dir.join(login);
        login_dir
            .join("audio.pcm")
            .exists()
            .then(|| CapturedAudio::load(&login_dir))
    });
    for (login, load) in logins.iter().zip(loads) {
        let Some(load) = load else {
            eprintln!("analyze: {login} has no audio.pcm (run decode); skipped");
            continue;
        };
        match load {
            Ok(loaded) => {
                println!(
                    "analyze: {login} {} samples ({:.1} s @ {SAMPLE_RATE} Hz)",
                    loaded.pcm.len(),
                    loaded.pcm.len() as f64 / f64::from(SAMPLE_RATE)
                );
                streams.insert(login.clone(), loaded);
            }
            Err(error) => eprintln!("analyze: {login} FAILED to load: {error}"),
        }
    }
    if streams.len() < 2 {
        return Err("analyze needs at least two decoded streams".into());
    }

    let pairs: Vec<(String, String)> = if args.pair.is_empty() {
        let names: Vec<String> = streams.keys().cloned().collect();
        let mut all = Vec::new();
        for (index, a) in names.iter().enumerate() {
            for b in &names[index + 1..] {
                all.push((a.clone(), b.clone()));
            }
        }
        all
    } else {
        args.pair
            .iter()
            .map(|spec| {
                spec.split_once(':')
                    .map(|(a, b)| (a.to_ascii_lowercase(), b.to_ascii_lowercase()))
                    .ok_or_else(|| format!("bad --pair {spec:?} (want a:b)").into())
            })
            .collect::<Result<Vec<_>, Box<dyn Error>>>()?
    };

    let params = Params {
        window_secs: args.window,
        hop_secs: args.hop,
        search_secs: args.search,
        ..Params::default()
    };
    let started = std::time::Instant::now();
    let mut reports = Vec::new();
    let analyzed = parallel_map(&pairs, |(a, b)| {
        let (audio_a, audio_b) = (streams.get(a)?, streams.get(b)?);
        Some(analyze::analyze_pair(audio_a, audio_b, &params))
    });
    for ((a, b), report) in pairs.iter().zip(analyzed) {
        let Some(report) = report else {
            eprintln!("analyze: pair {a}:{b} not loaded; skipped");
            continue;
        };
        print_pair(&report);
        reports.push(report);
    }
    if reports.len() < pairs.len() {
        eprintln!(
            "analyze: {}/{} pair(s) reported",
            reports.len(),
            pairs.len()
        );
    }
    let report_path = args.dir.join("report.json");
    let json = sonic_rs::to_string_pretty(&reports)?;
    std::fs::write(&report_path, json)?;
    let elapsed = started.elapsed();
    if let Some(first) = streams.values().next() {
        let audio_secs = first.pcm.len() as f64 / f64::from(SAMPLE_RATE);
        println!(
            "analyze: {} pair(s) in {:.1}s for {:.0}s of audio ({:.0}x realtime)",
            reports.len(),
            elapsed.as_secs_f64(),
            audio_secs,
            audio_secs * reports.len() as f64 / elapsed.as_secs_f64().max(1e-9)
        );
    }
    println!("analyze: report -> {}", report_path.display());
    Ok(())
}

fn print_pair(report: &analyze::PairReport) {
    use std::fmt::Write as _;
    let transition = report
        .transition_t_s
        .map_or_else(|| "none".to_owned(), |t| format!("{t:.1}s"));
    println!(
        "pair {} vs {}: pdt_aligned={} coarse={:+.3}s (env_corr {:.3}) \
         acquisition={:+.4}s offset@0={:+.4}s drift={:+.1}ppm \
         residual={:.2}ms \
         inliers={}/{} early_corr={:.3} late_corr={:.3} transition={}",
        report.a,
        report.b,
        report.pdt_aligned,
        report.coarse_lag_s,
        report.envelope_corr,
        report.acquisition_lag_s,
        report.offset_s,
        report.drift_ppm,
        report.fit_residual_ms,
        report.inlier_windows,
        report.total_windows,
        report.early_corr,
        report.late_corr,
        transition,
    );
    // Compact per-window track: t, lag ms relative to fitted line, corr.
    // Reading the residuals is how a lag step at the feed switch shows up.
    let mut line = String::from("  windows: ");
    for window in &report.windows {
        if window.usable && !window.has_ad {
            let fitted = report.offset_s + report.drift_ppm * 1e-6 * window.t_rel_s;
            let residual_ms = (window.lag_s - fitted) * 1000.0;
            let _ = write!(
                line,
                "[{:.0}s lag{:+.0}ms c{:.2}]",
                window.t_rel_s, residual_ms, window.corr
            );
        }
    }
    println!("{line}");
}

fn frames(args: &FramesArgs) -> Result<(), Box<dyn Error>> {
    let wall_ms = playlist::parse_iso8601_millis(&args.at)
        .ok_or_else(|| format!("bad --at {:?} (ISO-8601 UTC)", args.at))?;
    let out_dir = args.out.clone().unwrap_or_else(|| args.dir.join("frames"));
    std::fs::create_dir_all(&out_dir)?;
    let mut taken = 0usize;
    for login in selected_logins(&args.dir, &args.logins) {
        let login_dir = args.dir.join(&login);
        let Ok(manifest) = capture::load_manifest(&login_dir) else {
            continue;
        };
        let mp4 = login_dir.join("video.mp4");
        if !mp4.exists() {
            eprintln!("frames: {login} has no video.mp4; skipped");
            continue;
        }
        let Some(track) = manifest.video.as_ref() else {
            eprintln!("frames: {login} has no video track; skipped");
            continue;
        };
        let Some(first) = track.segments.first() else {
            continue;
        };
        // Same wall instant in this feed's broadcast-relative timeline:
        // video.mp4 t=0 is the first captured video segment.
        let first_start = i64::try_from(first.start_ms).unwrap_or(0);
        let seek_ms = first.pdt_ms.map_or(first_start, |pdt| {
            first_start + (wall_ms - i64::try_from(pdt).unwrap_or(0))
        });
        if seek_ms < 0 {
            eprintln!("frames: {login} instant is before its video starts; skipped");
            continue;
        }
        let seek = format!("{:.3}", seek_ms as f64 / 1000.0);
        let dest = out_dir.join(format!("{login}-{wall_ms}.jpg"));
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-ss",
                &seek,
                "-i",
                mp4.to_str().ok_or("non-utf8 path")?,
                "-frames:v",
                "1",
                dest.to_str().ok_or("non-utf8 path")?,
            ])
            .status()?;
        if status.success() {
            taken += 1;
            println!("frames: {} -> {} (seek {seek}s)", login, dest.display());
        } else {
            eprintln!("frames: {login} ffmpeg failed at seek {seek}s");
        }
    }
    if taken == 0 {
        return Err("no frames extracted".into());
    }
    Ok(())
}

fn warp(args: &WarpArgs) -> Result<(), Box<dyn Error>> {
    let (a_login, b_login) = args
        .pair
        .split_once(':')
        .ok_or_else(|| format!("bad pair {:?} (want a:b)", args.pair))?;
    let (a_login, b_login) = (a_login.to_ascii_lowercase(), b_login.to_ascii_lowercase());
    let report_text = std::fs::read_to_string(args.dir.join("report.json"))?;
    let reports: Vec<analyze::PairReport> = sonic_rs::from_str(&report_text)?;
    let report = reports
        .iter()
        .find(|report| report.a == a_login && report.b == b_login)
        .ok_or_else(|| {
            format!("no analyzed pair {a_login}:{b_login} in report.json (run analyze --pair)")
        })?;
    let audio_a = CapturedAudio::load(&args.dir.join(&a_login))?;
    let audio_b = CapturedAudio::load(&args.dir.join(&b_login))?;
    let sr = f64::from(SAMPLE_RATE);
    let first_start_s = audio_a.manifest.audio_first_start_ms() as f64 / 1000.0;
    // Warp along the robust line fit (offset@0 + drift), which the
    // envelope probes validate across the whole capture — the sparse
    // post-split Kalman nodes are not an offset(t) to trust between
    // measurements. The wall lag must be converted to a sample-index
    // offset in B's PCM: idx_b = idx_a + (anchor_a - anchor_b) + lag,
    // where anchor is each stream's wall-clock origin (PDT-based,
    // mirroring analyze::CapturedAudio::wall_offset_samples).
    let anchor_ms = |manifest: &playlist::StreamManifest| -> i64 {
        let first = i64::try_from(manifest.audio_first_start_ms()).unwrap_or(0);
        manifest
            .audio_pdt_ms()
            .map_or(first, |pdt| i64::try_from(pdt).unwrap_or(0) - first)
    };
    let pdt_diff_samples = (anchor_ms(&audio_a.manifest) - anchor_ms(&audio_b.manifest))
        * i64::from(SAMPLE_RATE)
        / 1000;
    let (offset_s, drift_ppm) = (report.offset_s, report.drift_ppm);
    let lag_at = |sample: f64| -> f64 {
        let t_rel = first_start_s + sample / sr;
        let wall_lag_s = offset_s + drift_ppm * 1e-6 * t_rel;
        pdt_diff_samples as f64 + wall_lag_s * sr
    };
    let warped = analyze::warp_pcm(&audio_b.pcm, audio_a.pcm.len(), lag_at);
    let out = args
        .out
        .clone()
        .unwrap_or_else(|| args.dir.join(format!("{b_login}-synced-to-{a_login}.pcm")));
    let mut bytes = Vec::with_capacity(warped.len() * 4);
    for value in &warped {
        bytes.extend_from_slice(&(value.clamp(-1.0, 1.0) as f32).to_le_bytes());
    }
    std::fs::write(&out, bytes)?;
    println!(
        "warp: {} -> {} ({} samples on {}'s timeline)",
        b_login,
        out.display(),
        warped.len(),
        a_login
    );
    Ok(())
}
