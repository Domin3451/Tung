//! Shareable shader/pipeline recording export, inspection, import, and offline
//! precompilation (`larp shaders ...`).

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use larp_pipeline::recording::{self, Recording, STAGE_NAMES};

use crate::shader::{MAX_FILE, sources};

#[derive(Subcommand)]
pub enum ShadersAction {
    /// Export recorded pipelines from your local cache (and/or merge existing
    /// `.hints` files) into a single shareable file containing NO copyrighted
    /// shader code.
    Export {
        /// Output path for the shareable recording file (e.g. `my-recording.hints`).
        output: PathBuf,
        /// Additional `.hints` recording files to merge into the export.
        #[arg(long = "from", value_name = "FILE")]
        from: Vec<PathBuf>,
        /// Do not include pipelines from the local `<cache_dir>/pipelines/` cache
        /// (useful when merging only `--from` files).
        #[arg(long)]
        no_local: bool,
        /// Optional build/version label to store in the recording header.
        #[arg(long, value_name = "LABEL")]
        build: Option<String>,
    },
    /// Inspect a shareable `.hints` shader recording file and verify its checksum.
    Info {
        /// Path to the `.hints` recording file.
        file: PathBuf,
    },
    /// Import a shared `.hints` recording into your local cache by resolving
    /// its shader hashes against your own game files (`LARP_GAME_DIR` or explicit paths).
    Import {
        /// Path to the shared `.hints` recording file.
        file: PathBuf,
        /// Game directories or files to scan for shader containers
        /// (defaults to `LARP_GAME_DIR`).
        paths: Vec<PathBuf>,
        /// Worker threads for scanning game files (default: logical core count).
        #[arg(long)]
        jobs: Option<usize>,
    },
    /// Precompile recorded shaders and host D3D12 pipelines offline into your
    /// local cache so the game launches with precompiled shaders.
    Precompile {
        /// Optional shared `.hints` recording file to import first before
        /// precompiling. Omit to precompile what is already in your local cache.
        file: Option<PathBuf>,
        /// Game directories or files to scan when importing `file`
        /// (defaults to `LARP_GAME_DIR`).
        #[arg(long = "game", value_name = "PATH")]
        game: Vec<PathBuf>,
        /// Worker threads (default: `LARP_PRELOAD_THREADS` or 3/4 of logical cores).
        #[arg(long)]
        jobs: Option<usize>,
        /// Only translate shaders into `<cache_dir>/shaders/`; skip host D3D12
        /// pipeline compilation.
        #[arg(long)]
        shaders_only: bool,
    },
}

pub fn run(action: ShadersAction) -> Result<()> {
    match action {
        ShadersAction::Export {
            output,
            from,
            no_local,
            build,
        } => export(&output, &from, no_local, build),
        ShadersAction::Info { file } => info(&file),
        ShadersAction::Import { file, paths, jobs } => import_recording(&file, paths, jobs),
        ShadersAction::Precompile {
            file,
            game,
            jobs,
            shaders_only,
        } => precompile(file.as_deref(), game, jobs, shaders_only),
    }
}

fn export(output: &Path, from: &[PathBuf], no_local: bool, build: Option<String>) -> Result<()> {
    let mut rec = if no_local {
        Recording::default()
    } else {
        let cfg = larp_core::Config::load()?;
        let pipelines_dir = cfg.cache_subdir("pipelines")?;
        Recording::from_cache_dir(&pipelines_dir)?
    };

    for path in from {
        let other = Recording::read_from(path)?;
        rec.merge(other);
    }

    if let Some(label) = build {
        rec.build = label;
    }

    if rec.pipelines.is_empty() {
        bail!(
            "no recorded pipelines found (play the game first so larp records pipelines into \
             your cache, or pass --from <file>)"
        );
    }

    let bytes_written = rec.write_to(output)?;
    let unique_shaders = rec.referenced_shaders().len();
    println!(
        "exported       {} ({:.1} KiB, no game shader code)",
        output.display(),
        bytes_written as f64 / 1024.0
    );
    if !rec.build.is_empty() {
        println!("build          {}", rec.build);
    }
    println!(
        "pipelines      {} ({} quad-mask variants)",
        rec.pipelines.len(),
        rec.quads.len()
    );
    println!("shaders        {unique_shaders} unique hashes referenced");
    Ok(())
}

fn info(file: &Path) -> Result<()> {
    let meta = std::fs::metadata(file).with_context(|| format!("reading {}", file.display()))?;
    let rec = Recording::read_from(file)?;
    let unique = rec.referenced_shaders().len();
    let by_stage = rec.unique_shaders_by_stage();

    println!(
        "file           {} ({:.1} KiB, checksum ok)",
        file.display(),
        meta.len() as f64 / 1024.0
    );
    if !rec.build.is_empty() {
        println!("build          {}", rec.build);
    }
    println!("pipelines      {}", rec.pipelines.len());
    println!("quad variants  {}", rec.quads.len());
    println!("shaders        {unique} unique hashes");
    for (stage, count) in STAGE_NAMES.iter().zip(by_stage) {
        if count > 0 {
            println!("  {stage:<12} {count}");
        }
    }
    Ok(())
}

fn import_recording(file: &Path, paths: Vec<PathBuf>, jobs: Option<usize>) -> Result<()> {
    let cfg = larp_core::Config::load()?;
    let pipelines_dir = cfg.cache_subdir("pipelines")?;
    let rec = Recording::read_from(file)?;
    let referenced = rec.referenced_shaders();
    let (existing_shaders, _) = recording::existing_shader_hashes(&pipelines_dir)?;

    let needed: HashSet<u64> = referenced
        .iter()
        .copied()
        .filter(|h| !existing_shaders.contains(h))
        .collect();

    let containers = if needed.is_empty() {
        println!(
            "shaders        all {} referenced shader(s) already in local cache",
            referenced.len()
        );
        HashMap::new()
    } else {
        let game_paths = crate::default_paths(paths)?;
        let began = Instant::now();
        let found = scan_game_shaders(&game_paths, &needed, jobs);
        println!(
            "scanned        matched {} of {} needed shader(s) in {:.1} s",
            found.len(),
            needed.len(),
            began.elapsed().as_secs_f64()
        );
        found
    };

    let report = recording::apply_to_cache_dir(&pipelines_dir, &rec, &containers)?;
    println!(
        "shaders        {} referenced ({} already cached, {} added, {} missing)",
        report.shaders_referenced,
        report.shaders_already_cached,
        report.shaders_added,
        report.shaders_missing
    );
    println!(
        "pipelines      {} in recording ({} resolved, {} added, {} skipped due to missing shaders)",
        report.pipelines_total,
        report.pipelines_resolved,
        report.pipelines_added,
        report.pipelines_missing_shader
    );
    if report.quads_added > 0 {
        println!("quad variants  {} added", report.quads_added);
    }
    Ok(())
}

fn precompile(
    file: Option<&Path>,
    game: Vec<PathBuf>,
    jobs: Option<usize>,
    shaders_only: bool,
) -> Result<()> {
    if let Some(recording_file) = file {
        import_recording(recording_file, game, jobs)?;
    }

    let cfg = larp_core::Config::load()?;
    larp_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?);
    larp_hle::modules::d3d12x::shader_replace::open().map_err(anyhow::Error::msg)?;

    let opts = larp_hle::modules::d3d12x::PrecompileOptions { jobs, shaders_only };
    let mut printed_progress = false;
    let report = larp_hle::modules::d3d12x::precompile(opts, |done, total| {
        if let Some(pct) = done.saturating_mul(100).checked_div(total) {
            print!("\rprecompiling   {done} / {total} ({pct}%)");
            let _ = std::io::stdout().flush();
            printed_progress = true;
        }
    })
    .map_err(anyhow::Error::msg)?;

    if printed_progress {
        println!();
    }

    if report.listed == 0 {
        println!(
            "no recorded pipelines in cache (play the game first, or pass a shared `.hints` file)"
        );
        return Ok(());
    }

    println!(
        "precompiled    {} / {} pipelines in {:.1} s",
        report.compiled + report.already_cached,
        report.total_items,
        report.elapsed_ms as f64 / 1000.0
    );
    println!(
        "  compiled     {} new, {} already cached, {} skipped, {} failed",
        report.compiled, report.already_cached, report.skipped, report.failed
    );
    if report.quad_variants > 0 {
        println!("  quad masks   {} included", report.quad_variants);
    }
    if report.without_shader > 0 {
        println!(
            "  missing      {} pipeline(s) had no stored shader container",
            report.without_shader
        );
    }
    println!(
        "  shaders      {} translated, {} from shader cache",
        report.shaders_translated, report.shaders_cached
    );
    Ok(())
}

/// Scans `paths` in parallel for shader containers (`SGD5` packed records and
/// raw `DXBC` containers) whose 64-bit BLAKE3 prefix is in `needed`.
fn scan_game_shaders(
    paths: &[PathBuf],
    needed: &HashSet<u64>,
    jobs: Option<usize>,
) -> HashMap<u64, Vec<u8>> {
    let mut files = Vec::new();
    for root in paths {
        for entry in walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(Result::ok)
        {
            if entry.file_type().is_file() && entry.metadata().map_or(0, |m| m.len()) <= MAX_FILE {
                files.push(entry.into_path());
            }
        }
    }
    if files.is_empty() || needed.is_empty() {
        return HashMap::new();
    }

    let threads = jobs
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
        .clamp(1, 64);
    let next_file = AtomicUsize::new(0);
    let all_found = AtomicBool::new(false);
    let found: Mutex<HashMap<u64, Vec<u8>>> = Mutex::new(HashMap::with_capacity(needed.len()));

    std::thread::scope(|scope| {
        for _ in 0..threads.min(files.len()) {
            scope.spawn(|| {
                while !all_found.load(Ordering::Relaxed) {
                    let Some(path) = files.get(next_file.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    let Ok(data) = std::fs::read(path) else {
                        continue;
                    };
                    let mut local_matches: Vec<(u64, Vec<u8>)> = Vec::new();
                    for src in sources(&data) {
                        if all_found.load(Ordering::Relaxed) {
                            break;
                        }
                        let Some(bytes) = src.bytes() else {
                            continue;
                        };
                        let hash = recording::short_hash_u64(&bytes);
                        if needed.contains(&hash) {
                            local_matches.push((hash, bytes.into_owned()));
                        }
                    }
                    if !local_matches.is_empty() {
                        let mut map = found.lock().unwrap_or_else(|e| e.into_inner());
                        for (hash, bytes) in local_matches {
                            map.entry(hash).or_insert(bytes);
                        }
                        if map.len() >= needed.len() {
                            all_found.store(true, Ordering::Relaxed);
                        }
                    }
                }
            });
        }
    });

    found.into_inner().unwrap_or_else(|e| e.into_inner())
}
