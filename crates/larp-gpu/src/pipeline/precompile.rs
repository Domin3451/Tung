//! Offline precompilation of recorded shaders and host D3D12 pipelines.
//!
//! Reads the recorded catalog (`created-pipelines.bin`, `created-shaders.bin`,
//! `quad-pipelines.txt`) from the configured pipeline cache directory, translates
//! every referenced shader into the shader cache, and compiles every host
//! pipeline into the pipeline blob cache (`blobs*/`) without launching the
//! title. Pipelines whose cached blob is already on disk are skipped so an
//! interrupted run resumes immediately.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::Shader;
use super::host::{GraphicsState, HostPipeline};

/// Options for [`precompile`].
#[derive(Debug, Clone, Default)]
pub struct PrecompileOptions {
    /// Worker thread count; `None` uses the same default as live preload
    /// (`LARP_PRELOAD_THREADS`, else 3/4 of logical cores clamped to 2..=24).
    pub jobs: Option<usize>,
    /// Translate shaders into the shader cache only; skip host D3D12 pipeline
    /// creation.
    pub shaders_only: bool,
}

/// Summary of an offline [`precompile`] run.
#[derive(Debug, Clone, Default)]
pub struct PrecompileReport {
    /// Pipeline records read from `created-pipelines.bin`.
    pub listed: usize,
    /// Total work items queued (unique pipelines + quad-mask variants).
    pub total_items: usize,
    /// Quad-mask variants included in `total_items`.
    pub quad_variants: usize,
    /// Pipeline records skipped because a shader container was not in `created-shaders.bin`.
    pub without_shader: usize,
    /// Pipelines newly compiled and queued to the blob cache (or translated in `shaders_only`).
    pub compiled: u64,
    /// Pipelines skipped because their cached blob was already on disk.
    pub already_cached: u64,
    /// Pipelines skipped by `LARP_SKIP_PIPELINES`, `LARP_LEAVE_OUT`, or GPU workarounds.
    pub skipped: u64,
    /// Pipelines that failed to translate or create on the host GPU.
    pub failed: u64,
    /// Shader cache hits during this run.
    pub shaders_cached: u64,
    /// Shaders newly translated during this run.
    pub shaders_translated: u64,
    /// Wall-clock duration in milliseconds.
    pub elapsed_ms: u64,
}

struct WorkItem {
    shaders: Vec<Arc<Shader>>,
    graphics: Option<Box<GraphicsState>>,
    quad: bool,
}

// SAFETY: `GraphicsState` input elements point into its own `names` and are
// only read after creation; `Arc<Shader>` is `Send + Sync`.
unsafe impl Send for WorkItem {}
// SAFETY: as above.
unsafe impl Sync for WorkItem {}

/// Precompiles every pipeline listed in the configured pipeline cache directory.
///
/// The caller must configure the shader and pipeline caches first
/// (`use_shader_cache`, `use_pipeline_cache`) and open replacement shaders
/// (`shader_replace::open`).
pub fn precompile(
    options: PrecompileOptions,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PrecompileReport, String> {
    let began = Instant::now();
    if super::blobs::dir().is_none() {
        return Err("pipeline cache directory is not configured".to_owned());
    }

    // Initialize the host D3D12 device up front (probing wave size, descriptor
    // heap limits, and vkd3d-proton host folder before workers start).
    if crate::host::host().is_none() && !options.shaders_only {
        return Err("no host D3D12 device available for pipeline precompilation".to_owned());
    }

    let (hits_before, misses_before) = crate::shader_cache::counts();

    let list = super::created::list();
    let container_bytes = super::created::container_bytes();
    let mut stored = super::created::ListedShaders::new(&container_bytes);
    let with_quad = super::created::quads();

    let mut seen_keys = HashSet::with_capacity(list.len());
    let mut items = Vec::with_capacity(list.len());
    let mut without_shader = 0usize;
    let mut quad_variants = 0usize;

    for entry in &list {
        let shaders: Option<Vec<Arc<Shader>>> = entry
            .shaders
            .iter()
            .map(|(stage, hash)| stored.resolve(stage, hash))
            .collect();
        let Some(shaders) = shaders else {
            without_shader += 1;
            continue;
        };
        let graphics = entry.graphics();
        let key = super::make::key_of(
            shaders.iter().map(|s| (s.stage, s.hash.as_str())),
            graphics.as_deref(),
        );
        if !seen_keys.insert(key.clone()) {
            continue;
        }
        let has_quad = graphics.is_some() && with_quad.contains(&key);
        if has_quad {
            let quad_graphics = entry.graphics();
            items.push(WorkItem {
                shaders: shaders.clone(),
                graphics: quad_graphics,
                quad: true,
            });
            quad_variants += 1;
        }
        items.push(WorkItem {
            shaders,
            graphics,
            quad: false,
        });
    }
    drop(stored);
    drop(container_bytes);

    let total = items.len() as u64;
    let next = AtomicUsize::new(0);
    let done = AtomicU64::new(0);
    let compiled = AtomicU64::new(0);
    let already_cached = AtomicU64::new(0);
    let skipped = AtomicU64::new(0);
    let failed = AtomicU64::new(0);
    let workers_finished = AtomicUsize::new(0);

    let thread_count = options
        .jobs
        .map(|n| n.clamp(1, 64))
        .unwrap_or_else(super::make::worker_count)
        .min(items.len().max(1));
    let stack = super::make::worker_stack();

    if !items.is_empty() {
        on_progress(0, total);
        std::thread::scope(|scope| {
            let mut spawned = 0usize;
            for i in 0..thread_count {
                let mut builder =
                    std::thread::Builder::new().name(format!("larp-precompile-{i}"));
                if let Some(size) = stack {
                    builder = builder.stack_size(size);
                }
                let res = builder.spawn_scoped(scope, || {
                    while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if item.shaders.is_empty()
                            || super::skipped_shader(&item.shaders).is_some()
                            || super::make::left_out(&item.shaders).is_some()
                        {
                            skipped.fetch_add(1, Ordering::Relaxed);
                            done.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        if options.shaders_only {
                            let ok = item.shaders.iter().all(|s| {
                                if item.quad && s.stage == "pixel" {
                                    s.quad_translated().is_some()
                                } else {
                                    s.translated().is_some()
                                }
                            });
                            if ok {
                                compiled.fetch_add(1, Ordering::Relaxed);
                            } else {
                                failed.fetch_add(1, Ordering::Relaxed);
                            }
                        } else {
                            let (made, passed) = super::blobs::unless_on_disk_all(|| {
                                HostPipeline::new(
                                    &item.shaders,
                                    item.graphics.as_deref(),
                                    item.quad,
                                )
                            });
                            if passed {
                                already_cached.fetch_add(1, Ordering::Relaxed);
                            } else if made.is_some() {
                                // Release immediately; the compiled blob is queued for disk.
                                drop(made);
                                compiled.fetch_add(1, Ordering::Relaxed);
                            } else {
                                failed.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        done.fetch_add(1, Ordering::Relaxed);
                    }
                    workers_finished.fetch_add(1, Ordering::Relaxed);
                });
                if res.is_ok() {
                    spawned += 1;
                }
            }

            let mut last_reported = 0u64;
            while workers_finished.load(Ordering::Relaxed) < spawned {
                std::thread::sleep(Duration::from_millis(250));
                let cur = done.load(Ordering::Relaxed);
                if cur != last_reported {
                    last_reported = cur;
                    on_progress(cur, total);
                }
            }
            let cur = done.load(Ordering::Relaxed);
            if cur != last_reported {
                on_progress(cur, total);
            }
        });
    }

    if !options.shaders_only {
        super::blobs::flush();
    }

    let (hits_after, misses_after) = crate::shader_cache::counts();
    Ok(PrecompileReport {
        listed: list.len(),
        total_items: items.len(),
        quad_variants,
        without_shader,
        compiled: compiled.load(Ordering::Relaxed),
        already_cached: already_cached.load(Ordering::Relaxed),
        skipped: skipped.load(Ordering::Relaxed),
        failed: failed.load(Ordering::Relaxed),
        shaders_cached: hits_after.saturating_sub(hits_before),
        shaders_translated: misses_after.saturating_sub(misses_before),
        elapsed_ms: began.elapsed().as_millis() as u64,
    })
}
