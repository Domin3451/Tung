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
    let cfg = larp_core::Config::load()?;
    if let Some(recording_file) = file {
        import_recording(recording_file, game, jobs)?;
    } else if let Err(e) = auto_import_bundled_hints(&cfg, game.first().map(PathBuf::as_path)) {
        tracing::warn!(error = %e, "bundled shader hints auto-import failed");
        eprintln!("hints          auto-import skipped: {e}");
    }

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

const IMPORTED_HINTS_FILE: &str = "imported-hints.txt";

/// Discovers any bundled `.hints` shader recordings shipped alongside `larp.exe`
/// (or named by `LARP_SHADERS_HINTS`) and automatically imports any that have
/// not yet been applied to `<cache_dir>/pipelines/`.
///
/// Called automatically at startup by `larp run --execute` (before shader/pipeline
/// warmup begins) and by `larp shaders precompile` when no explicit file is given.
/// Already-imported `.hints` files are skipped in <1 ms by checking their 48-byte
/// `LRPSHD01` header checksum against `<cache_dir>/pipelines/imported-hints.txt`.
pub fn auto_import_bundled_hints(
    cfg: &larp_core::Config,
    fallback_game_dir: Option<&Path>,
) -> Result<bool> {
    let candidates = discover_bundled_hints();
    auto_import_bundled_hints_with(cfg, fallback_game_dir, candidates, |paths, needed| {
        scan_game_shaders(paths, needed, None)
    })
}

fn auto_import_bundled_hints_with(
    cfg: &larp_core::Config,
    fallback_game_dir: Option<&Path>,
    candidates: Vec<PathBuf>,
    scan: impl FnOnce(&[PathBuf], &HashSet<u64>) -> HashMap<u64, Vec<u8>>,
) -> Result<bool> {
    if candidates.is_empty() {
        return Ok(false);
    }

    let pipelines_dir = cfg.cache_subdir("pipelines")?;
    let stamp_path = pipelines_dir.join(IMPORTED_HINTS_FILE);
    let already_imported: HashSet<String> = std::fs::read_to_string(&stamp_path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();

    let mut pending: Vec<(PathBuf, String)> = Vec::new();
    for path in candidates {
        match Recording::read_header_checksum(&path) {
            Ok(checksum) => {
                let hex = format_checksum(&checksum);
                if !already_imported.contains(&hex) {
                    pending.push((path, hex));
                }
            }
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "ignoring invalid bundled hints file");
            }
        }
    }

    if pending.is_empty() {
        return Ok(false);
    }

    // Deduplicate candidate bundles only after full payload decode succeeds, so
    // an earlier truncated/corrupt copy with the same 48-byte header never hides
    // a later valid bundle.
    let mut merged = Recording::default();
    let mut seen_decoded: HashSet<String> = already_imported;
    let mut decoded_bundles: Vec<(String, HashSet<u64>)> = Vec::new();
    for (path, hex) in &pending {
        if seen_decoded.contains(hex) {
            continue;
        }
        match Recording::read_from(path) {
            Ok(rec) => {
                if seen_decoded.insert(hex.clone()) {
                    let refs = rec.referenced_shaders();
                    merged.merge(rec);
                    decoded_bundles.push((hex.clone(), refs));
                }
            }
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "failed to decode bundled hints file");
            }
        }
    }

    if merged.pipelines.is_empty() || decoded_bundles.is_empty() {
        return Ok(false);
    }

    let referenced = merged.referenced_shaders();
    let (existing_shaders, _) = recording::existing_shader_hashes(&pipelines_dir)?;
    let needed: HashSet<u64> = referenced
        .iter()
        .copied()
        .filter(|h| !existing_shaders.contains(h))
        .collect();

    let containers = if needed.is_empty() {
        HashMap::new()
    } else {
        let Some(game_dir) = cfg
            .game_dir
            .clone()
            .or_else(|| fallback_game_dir.map(Path::to_path_buf))
        else {
            tracing::warn!(
                "bundled hints found but neither LARP_GAME_DIR nor executable directory is available"
            );
            return Ok(false);
        };
        println!(
            "hints          importing {} bundled recording(s) ({} pipelines, scanning {} for {} shader(s))...",
            decoded_bundles.len(),
            merged.pipelines.len(),
            game_dir.display(),
            needed.len()
        );
        let began = Instant::now();
        let found = scan(&[game_dir], &needed);
        println!(
            "hints          matched {} / {} shader(s) in {:.1} s",
            found.len(),
            needed.len(),
            began.elapsed().as_secs_f64()
        );
        found
    };

    let report = recording::apply_to_cache_dir(&pipelines_dir, &merged, &containers)?;
    println!(
        "hints          imported {} pipeline(s) ({} already resolved, {} missing shaders, {} quad variants added)",
        report.pipelines_added,
        report.pipelines_resolved,
        report.pipelines_missing_shader,
        report.quads_added
    );

    // Only stamp bundles whose referenced shaders are all resolved; leave
    // partial/unresolved bundles unstamped so they retry if missing game files
    // become available on a later run.
    let completed_stamps: Vec<&str> = decoded_bundles
        .iter()
        .filter(|(_, refs)| {
            refs.iter()
                .all(|h| existing_shaders.contains(h) || containers.contains_key(h))
        })
        .map(|(hex, _)| hex.as_str())
        .collect();

    if !completed_stamps.is_empty() {
        let mut stamp_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&stamp_path)
            .with_context(|| format!("opening {}", stamp_path.display()))?;
        for hex in &completed_stamps {
            writeln!(stamp_file, "{hex}")?;
        }
        stamp_file.sync_data()?;
    }

    let unresolved_bundles = decoded_bundles.len() - completed_stamps.len();
    if unresolved_bundles > 0 {
        println!(
            "hints          {unresolved_bundles} bundle(s) still have missing shaders and will retry on next launch (set LARP_SHADERS_HINTS=0 to skip)"
        );
    }

    Ok(true)
}

fn discover_bundled_hints() -> Vec<PathBuf> {
    if let Ok(raw) = std::env::var("LARP_SHADERS_HINTS") {
        let val = raw.trim();
        if val.is_empty() {
            // fall through to default discovery
        } else if matches!(
            val.to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        ) {
            return Vec::new();
        } else {
            let p = PathBuf::from(val);
            if p.is_file() {
                return vec![p];
            }
            if p.is_dir() {
                return collect_hints_in_dir(&p);
            }
            tracing::warn!(path = %p.display(), "LARP_SHADERS_HINTS path does not exist");
            return Vec::new();
        }
    }

    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(bin_dir) = exe.parent()
    {
        if let Some(root) = bin_dir.parent() {
            dirs.push(root.join("hints"));
            dirs.push(root.to_path_buf());
        }
        dirs.push(bin_dir.join("hints"));
        dirs.push(bin_dir.to_path_buf());
    }

    let mut out = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for dir in dirs {
        for path in collect_hints_in_dir(&dir) {
            let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.insert(key) {
                out.push(path);
            }
        }
    }
    out
}

fn collect_hints_in_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("hints"))
        })
        .collect();
    found.sort();
    found
}

fn format_checksum(bytes: &[u8; 32]) -> String {
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_compute_recipe(container: &[u8]) -> Vec<u8> {
        let mut body = vec![1u8, 5u8];
        body.extend_from_slice(&recording::short_hash_u64(container).to_le_bytes());
        body.push(0u8);
        body
    }

    fn fixture_scan(paths: &[PathBuf], needed: &HashSet<u64>) -> HashMap<u64, Vec<u8>> {
        let mut out = HashMap::new();
        for dir in paths {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.filter_map(Result::ok) {
                let Ok(bytes) = std::fs::read(entry.path()) else {
                    continue;
                };
                let hash = recording::short_hash_u64(&bytes);
                if needed.contains(&hash) {
                    out.insert(hash, bytes);
                }
            }
        }
        out
    }

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "larp-shaders-cmd-test-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run_retry_case(mode: &str) {
        let root = temp_root(mode);
        let hints_dir = root.join("hints");
        let game_dir = root.join("game");
        let cache_dir = root.join("cache");
        std::fs::create_dir_all(&hints_dir).unwrap();
        std::fs::create_dir_all(&game_dir).unwrap();

        let cfg = larp_core::Config {
            game_dir: Some(game_dir.clone()),
            cache_dir,
            ..Default::default()
        };
        let pipelines_dir = cfg.cache_subdir("pipelines").unwrap();

        let rec = Recording {
            pipelines: vec![
                synthetic_compute_recipe(b"shader-a"),
                synthetic_compute_recipe(b"shader-b"),
            ],
            ..Default::default()
        };
        rec.write_to(&hints_dir.join("b.hints")).unwrap();

        if mode == "duplicate" {
            let encoded = rec.encode().unwrap();
            std::fs::write(hints_dir.join("a.hints"), &encoded[..48]).unwrap();
        }
        if mode != "empty" {
            std::fs::write(game_dir.join("a"), b"shader-a").unwrap();
        }
        if mode == "complete" || mode == "duplicate" {
            std::fs::write(game_dir.join("b"), b"shader-b").unwrap();
        }

        let mut observations = Vec::new();
        for run in 0..3 {
            if run == 1 {
                std::fs::write(game_dir.join("a"), b"shader-a").unwrap();
                std::fs::write(game_dir.join("b"), b"shader-b").unwrap();
            }
            let candidates = collect_hints_in_dir(&hints_dir);
            let imported =
                auto_import_bundled_hints_with(&cfg, None, candidates, fixture_scan).unwrap();
            let count = Recording::from_cache_dir(&pipelines_dir)
                .unwrap()
                .pipelines
                .len();
            let stamped = pipelines_dir.join(IMPORTED_HINTS_FILE).exists();
            observations.push((imported, count, stamped));
        }

        let _ = std::fs::remove_dir_all(&root);

        match mode {
            "complete" | "duplicate" => {
                assert_eq!(observations[0], (true, 2, true));
                assert_eq!(observations[1], (false, 2, true));
                assert_eq!(observations[2], (false, 2, true));
            }
            "partial" => {
                assert_eq!(observations[0], (true, 1, false));
                assert_eq!(observations[1], (true, 2, true));
                assert_eq!(observations[2], (false, 2, true));
            }
            "empty" => {
                assert_eq!(observations[0], (true, 0, false));
                assert_eq!(observations[1], (true, 2, true));
                assert_eq!(observations[2], (false, 2, true));
            }
            other => panic!("unknown mode {other}"),
        }
    }

    #[test]
    fn auto_import_complete_stamps_and_skips_repeat_runs() {
        run_retry_case("complete");
    }

    #[test]
    fn auto_import_partial_retries_until_complete() {
        run_retry_case("partial");
    }

    #[test]
    fn auto_import_empty_retries_until_complete() {
        run_retry_case("empty");
    }

    #[test]
    fn auto_import_truncated_duplicate_does_not_hide_valid_bundle() {
        run_retry_case("duplicate");
    }
}
