//! The performance panel, in the output's top left corner
//! ([`super::show_in_corner`]): the title's frame rate and frame time over
//! the last second (with the rate frame generation presents at, while it
//! runs, in brackets after the title's) and a graph of the last frames'
//! times, the same pair
//! for the slowest hundredth and thousandth of the last minute's frames and
//! for its longest frame, how busy the card is and what a frame copies, the
//! process's and the card's memory (the card's as use / the limit of the
//! kept textures / budget), what of the card's memory each of the layer's
//! pools holds (`crate::hostmem`), and the host pipelines made and being
//! made. Toggled with F9 (`larp_hle`'s
//! gameinput), shown from the start with `LARP_PERF_OVERLAY=1`. The
//! settings menu, in the middle, shows beside it.
//!
//! Hidden, a present reads one atomic here. Shown, each of the title's
//! frames at the host's present notes its time ([`frame`]), and four times a
//! second the panel is made anew from counts kept elsewhere: atomics, the
//! frame line's per-second figures ([`second`]) and the system's memory
//! queries; no lock of the submission path is taken.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Toggles of the panel so far, odd while it shows; [`UNREAD`] until the
/// environment was read.
static TOGGLES: AtomicU32 = AtomicU32::new(UNREAD);
const UNREAD: u32 = u32::MAX;

/// [`TOGGLES`], read from the environment the first time.
fn toggles() -> u32 {
    let t = TOGGLES.load(Ordering::Acquire);
    if t != UNREAD {
        return t;
    }
    let on = std::env::var("LARP_PERF_OVERLAY").is_ok_and(|v| !matches!(v.trim(), "" | "0"));
    let _ = TOGGLES.compare_exchange(UNREAD, u32::from(on), Ordering::AcqRel, Ordering::Acquire);
    TOGGLES.load(Ordering::Acquire)
}

/// Shows the panel if it is hidden, hides it if it shows.
pub fn toggle() {
    toggles();
    // Under the sampler's lock, so that a panel being made as it is hidden
    // is not shown after.
    let _sampler = sampler::lock();
    if TOGGLES.fetch_add(1, Ordering::AcqRel).wrapping_add(1) % 2 == 0 {
        super::hide_corner();
        super::hide_top_right();
    }
}

/// Whether the panel is drawn in the pretty style (the default) rather
/// than the classic text panel; `LARP_PERF_STYLE=classic` or the F10 menu
/// picks the classic one.
static PRETTY: AtomicU32 = AtomicU32::new(UNREAD);

fn pretty() -> bool {
    let t = PRETTY.load(Ordering::Acquire);
    if t != UNREAD {
        return t == 1;
    }
    let on =
        !std::env::var("LARP_PERF_STYLE").is_ok_and(|v| v.trim().eq_ignore_ascii_case("classic"));
    let _ = PRETTY.compare_exchange(UNREAD, u32::from(on), Ordering::AcqRel, Ordering::Acquire);
    PRETTY.load(Ordering::Acquire) == 1
}

/// Whether the pretty style is drawn (and a painter for it is set).
fn stats_on() -> bool {
    toggles() % 2 == 1 && pretty() && STATS_SINK.get().is_some()
}

/// Picks the panel's style: pretty (`true`) or the classic text panel.
pub fn set_pretty(on: bool) {
    let _sampler = sampler::lock();
    PRETTY.store(u32::from(on), Ordering::Release);
    if on {
        super::hide_corner();
    } else {
        super::hide_top_right();
    }
}

/// Whether the panel is drawn in the pretty style.
pub fn is_pretty() -> bool {
    pretty()
}

/// What paints the stats HUD from a snapshot (set by `larp_hle::settings`).
pub type StatsPainter = fn(&Stats);

static STATS_SINK: std::sync::OnceLock<StatsPainter> = std::sync::OnceLock::new();

/// Sets what paints the stats HUD (once; later calls are ignored).
pub fn set_stats_painter(paint: StatsPainter) {
    let _ = STATS_SINK.set(paint);
}

/// A snapshot of what the stats HUD shows, made four times a second while
/// it shows.
#[derive(Debug, Clone, Default)]
pub struct Stats {
    /// The title's own frames: the last second's rate and mean frame time.
    pub fps: Option<f32>,
    pub frame_ms: Option<f32>,
    /// What the swap chain shows while frame generation runs (per second),
    /// the generated frames to each of the title's, and the generator's name.
    pub shown_fps: Option<f32>,
    pub generated_each: u32,
    pub generator: Option<&'static str>,
    /// The slowest hundredth and thousandth of the last minute, as rates.
    pub low_1: Option<f32>,
    pub low_01: Option<f32>,
    /// The last frames' times in ms, oldest first (at most 120).
    pub times: Vec<f32>,
    /// Frames in the last second longer than twice the median.
    pub hitches: u32,
    /// The card's busy share over the last second (0-100) and MB a frame copies.
    pub gpu_busy: Option<f32>,
    pub copied_mb: Option<f32>,
    /// The process's share of all cores (0-100).
    pub cpu: Option<f32>,
    pub cores: u32,
    /// The process's private memory resident, and the system's memory in use and in all.
    pub ram_process: u64,
    pub ram_used: u64,
    pub ram_total: u64,
    /// The card's memory: in use, the layer's target and the budget.
    pub vram_used: u64,
    pub vram_target: u64,
    pub vram_budget: u64,
    /// The system memory shared with the card in use and its budget.
    pub shared_used: u64,
    pub shared_budget: u64,
    /// Host pipelines made so far, being made and queued.
    pub pipelines: u64,
    pub compiling: u64,
    pub queued: u64,
    /// Host ray tracing: running, off (turned off or not supported), or not asked for yet.
    pub ray_tracing: Option<bool>,
    pub ray_tracing_off_by_user: bool,
}

/// The process's processor time so far, in 100 ns ticks.
fn process_ticks() -> Option<u64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut a, mut b, mut k, mut u) = (zero, zero, zero, zero);
    // SAFETY: the current process's pseudo handle and four times of ours.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) };
    let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    (ok != 0).then(|| ticks(k) + ticks(u))
}

/// The system's physical memory: in use and in all, in bytes.
fn system_memory() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a plain struct, zero is a valid value of it.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a struct of ours with its length set.
    let ok = unsafe { GlobalMemoryStatusEx(&mut m) };
    (ok != 0).then(|| {
        (
            m.ullTotalPhys.saturating_sub(m.ullAvailPhys),
            m.ullTotalPhys,
        )
    })
}

/// Swap chain presents so far, on either path (the title's frames, and
/// frame generation's own with them).
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// A swap chain present was made.
pub(crate) fn presented() {
    PRESENTS.fetch_add(1, Ordering::Relaxed);
}

/// The frame line's figures of its last second, as f32 bits (NaN before
/// the first): the card's busy share in percent, and the megabytes of title
/// memory a frame copied.
static BUSY: AtomicU32 = AtomicU32::new(u32::MAX);
static COPIED: AtomicU32 = AtomicU32::new(u32::MAX);

/// The frame line's figures of the second just counted (`host`'s meter).
pub(crate) fn second(busy_percent: f64, copied_mb: f64) {
    BUSY.store((busy_percent as f32).to_bits(), Ordering::Relaxed);
    COPIED.store((copied_mb as f32).to_bits(), Ordering::Relaxed);
}

pub(crate) use sampler::frame;

mod sampler {
    use std::collections::VecDeque;
    use std::sync::{Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use super::super::{Band, Panel, Row, Span, Tone};
    use super::{
        BUSY, COPIED, Ordering, PRESENTS, Stats, TOGGLES, process_ticks, stats_on, system_memory,
        toggles,
    };
    use crate::hostmem::{Place, Pool};

    /// The panel's width in characters. The graph has a bar for each three
    /// pixels of it before scaling ([`GRAPH`] frames).
    const COLUMNS: u16 = 30;
    const GRAPH: usize = COLUMNS as usize * 4;
    /// How often the panel is made anew.
    const REFRESH: Duration = Duration::from_millis(250);
    /// The frames the rate and the time are of: the last second's.
    const RATE_OVER_MS: f32 = 1000.0;
    /// The frames the lows and the longest frame are of: the last minute's.
    const LOWS_OVER_MS: f32 = 60_000.0;
    /// The lows have a figure from this many frames on.
    const LOWS_LEAST: usize = 100;
    /// The samples of the presents' count the presented rate is over (the
    /// last second's, at [`REFRESH`]).
    const PRESENT_SAMPLES: usize = 5;

    /// What the panel is made from, kept while it shows.
    pub(super) struct Sampler {
        /// The [`TOGGLES`] it was started at: shown again, it starts anew.
        toggles: u32,
        last: Instant,
        /// The last frames' times, milliseconds, oldest first.
        times: VecDeque<f32>,
        /// The times of the last [`LOWS_OVER_MS`] of frames, oldest first,
        /// and their sum.
        minute: VecDeque<f32>,
        minute_ms: f32,
        refreshed: Option<Instant>,
        /// The presents' count at the last refreshes, oldest first.
        presents: VecDeque<(Instant, u64)>,
        /// The process's processor time at the last refresh, and the share
        /// of all cores since the one before.
        cpu_at: Option<(Instant, u64)>,
        cpu: Option<f32>,
    }

    /// What starts the sampler anew: the panel's toggles.
    fn key() -> u32 {
        TOGGLES.load(Ordering::Acquire)
    }

    /// Whether the panel shows.
    fn wanted() -> bool {
        toggles() % 2 == 1
    }

    static SAMPLER: Mutex<Option<Sampler>> = Mutex::new(None);

    pub(super) fn lock() -> MutexGuard<'static, Option<Sampler>> {
        SAMPLER.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One of the title's frames reached the host's present (on either
    /// path).
    pub(crate) fn frame() {
        if !wanted() {
            return;
        }
        let mut held = lock();
        if !wanted() {
            return;
        }
        let t = key();
        let now = Instant::now();
        if held.as_ref().is_none_or(|s| s.toggles != t) {
            *held = Some(Sampler {
                toggles: t,
                last: now,
                times: VecDeque::with_capacity(GRAPH + 1),
                minute: VecDeque::new(),
                minute_ms: 0.0,
                refreshed: None,
                presents: VecDeque::with_capacity(PRESENT_SAMPLES + 1),
                cpu_at: None,
                cpu: None,
            });
        }
        let s = held.as_mut().expect("made above");
        if s.refreshed.is_some() {
            let ms = now.duration_since(s.last).as_secs_f32() * 1000.0;
            s.times.push_back(ms);
            if s.times.len() > GRAPH {
                s.times.pop_front();
            }
            s.minute.push_back(ms);
            s.minute_ms += ms;
            while s.minute.len() > 1 && s.minute_ms - s.minute[0] >= LOWS_OVER_MS {
                s.minute_ms -= s.minute.pop_front().unwrap_or(0.0);
            }
        }
        s.last = now;
        if s.refreshed
            .is_some_and(|at| now.duration_since(at) < REFRESH)
        {
            return;
        }
        s.refreshed = Some(now);
        s.presents
            .push_back((now, PRESENTS.load(Ordering::Relaxed)));
        if s.presents.len() > PRESENT_SAMPLES {
            s.presents.pop_front();
        }
        if let Some(ticks) = process_ticks() {
            if let Some((at, before)) = s.cpu_at {
                let wall = now.duration_since(at).as_secs_f64() * 1e7;
                let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
                if wall > 0.0 {
                    s.cpu = Some(
                        ((ticks.saturating_sub(before)) as f64 / wall / cores * 100.0)
                            .clamp(0.0, 100.0) as f32,
                    );
                }
            }
            s.cpu_at = Some((now, ticks));
        }
        if !stats_on() {
            super::super::show_in_corner(s.panel());
        } else if stats_on()
            && let Some(paint) = super::STATS_SINK.get()
        {
            paint(&s.stats());
        }
    }

    fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
        Span {
            column,
            text: text.into(),
            tone,
        }
    }

    /// A span that ends at the panel's right edge.
    fn right(text: impl Into<String>, tone: Tone) -> Span {
        let text = text.into();
        span(
            COLUMNS.saturating_sub(larp_core::i18n::display_width(&text) as u16),
            text,
            tone,
        )
    }

    /// A row of a label at the left and its value at the right.
    fn line(label: &str, value: impl Into<String>, tone: Tone) -> Row {
        Row {
            band: Band::Plain,
            spans: vec![span(0, label, Tone::Dim), right(value, tone)],
        }
    }

    /// A frame time as the rate it makes and itself, in the columns every
    /// such row shares: "<rate> fps  <time> ms", the time with a decimal
    /// under 100 ms.
    fn rate_and_time(ms: f32) -> String {
        let time = if ms < 99.95 {
            format!("{ms:.1}")
        } else {
            format!("{ms:.0}")
        };
        format!("{:>3.0} fps {time:>6} ms", 1000.0 / ms.max(0.001))
    }

    fn gb(bytes: u64) -> f64 {
        bytes as f64 / f64::from(1u32 << 30)
    }

    /// A size as the pools' rows give it: GB with a decimal from 1 GB on,
    /// else MB.
    fn size(bytes: u64) -> String {
        if bytes >= 1 << 30 {
            format!("{:.1} GB", gb(bytes))
        } else {
            format!("{} MB", bytes >> 20)
        }
    }

    /// A pool's colour, distinct from the others' on the panel's dark
    /// ground.
    fn colour(pool: Pool) -> [u8; 3] {
        match pool {
            Pool::Streamed => [86, 156, 255],
            Pool::Textures => [255, 146, 72],
            Pool::Copies => [96, 206, 124],
            Pool::FedHeap => [236, 206, 76],
            Pool::Geometry => [184, 124, 255],
            Pool::RayTracing => [255, 98, 124],
            Pool::Bind => [80, 214, 214],
            Pool::FrameGen => [244, 124, 206],
            Pool::Sharpen => [140, 232, 176],
            Pool::Upload => [168, 196, 92],
            Pool::ReadBack => [204, 164, 126],
            Pool::Diagnostics => [164, 164, 196],
            Pool::AliasPool => [226, 232, 120],
        }
    }

    /// The rate frame generation presents at, in the head.
    const GENERATED: [u8; 3] = [132, 204, 148];

    /// The free space of the layer's heaps, what is under [`ROW_LEAST`]
    /// together, and the card's memory no pool names.
    const FREE: [u8; 3] = [112, 132, 162];
    const OTHER: [u8; 3] = [136, 140, 150];
    const UNNAMED: [u8; 3] = [84, 92, 110];

    /// A pool with less than this on the card has no row of its own.
    const ROW_LEAST: u64 = 64 << 20;

    /// The card's memory by the layer's pools, under the `VRAM` row: a bar
    /// of the pools and the free space of the layer's heaps stacked,
    /// largest first, and the memory no pool names after them, on a scale
    /// whose whole width is the larger of `budget` and `used` (or of what
    /// the pools hold), with a mark at the budget; then, largest first, a
    /// row for each of these of [`ROW_LEAST`] or more, its name in its
    /// colour and its size, with a bar of its share of the same scale
    /// under it; the smaller ones, whatever they are, in one row.
    fn memory(rows: &mut Vec<Row>, budget: u64, used: u64) {
        let a = crate::hostmem::now();
        let mut parts: Vec<(&str, u64, [u8; 3])> = a
            .largest(Place::Card)
            .into_iter()
            .map(|(p, bytes)| (p.name(), bytes, colour(p)))
            .collect();
        if a.free[Place::Card as usize] > 0 {
            parts.push((
                larp_core::i18n::text("perf.heaps_free"),
                a.free[Place::Card as usize],
                FREE,
            ));
        }
        parts.sort_by_key(|&(_, bytes, _)| std::cmp::Reverse(bytes));
        let named = a.total(Place::Card);
        let unnamed = used.saturating_sub(named);
        let scale = budget.max(used).max(named).max(1);
        let share =
            |bytes: u64| (u128::from(bytes) * u128::from(u16::MAX) / u128::from(scale)) as u16;
        let meter = |parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8| Row {
            band: Band::Meter { parts, mark, thick },
            spans: Vec::new(),
        };
        let stacked = parts
            .iter()
            .map(|&(_, bytes, c)| (share(bytes), c))
            .chain([(share(unnamed), UNNAMED)])
            .collect();
        rows.push(meter(stacked, Some(share(budget)), 4));
        if unnamed > 0 {
            let at = parts
                .iter()
                .position(|p| p.1 < unnamed)
                .unwrap_or(parts.len());
            parts.insert(
                at,
                (larp_core::i18n::text("perf.unnamed_vram"), unnamed, UNNAMED),
            );
        }
        let small: u64 = parts.iter().filter(|p| p.1 < ROW_LEAST).map(|p| p.1).sum();
        parts.retain(|p| p.1 >= ROW_LEAST);
        if small > 0 {
            parts.push((larp_core::i18n::text("perf.smaller_pools"), small, OTHER));
        }
        for (name, bytes, c) in parts {
            // The remainder's name in the panel's dim tone: its colour is
            // dimmer, as its bar's place is.
            let tone = if c == UNNAMED {
                Tone::Dim
            } else {
                Tone::Rgb(c)
            };
            let spans = vec![span(0, name, tone), right(size(bytes), Tone::Text)];
            rows.push(Row {
                band: Band::Plain,
                spans,
            });
            rows.push(meter(vec![(share(bytes), c)], None, 2));
        }
    }

    impl Sampler {
        /// The title's frames over the last second: their count and their times' sum.
        fn last_second(&self) -> (u32, f32) {
            let (mut n, mut sum) = (0u32, 0.0f32);
            for &ms in self.times.iter().rev() {
                if sum >= RATE_OVER_MS {
                    break;
                }
                (n, sum) = (n + 1, sum + ms);
            }
            (n, sum)
        }

        /// The presents per second over the last refreshes.
        fn presented_rate(&self) -> Option<f32> {
            match (self.presents.front(), self.presents.back()) {
                (Some(&(t0, c0)), Some(&(t1, c1))) if t1 > t0 => {
                    Some(((c1 - c0) as f64 / t1.duration_since(t0).as_secs_f64()) as f32)
                }
                _ => None,
            }
        }

        fn stats(&self) -> Stats {
            let mut st = Stats::default();
            let (n, sum) = self.last_second();
            if n > 0 {
                st.fps = Some(n as f32 * 1000.0 / sum);
                st.frame_ms = Some(sum / n as f32);
            }
            st.generated_each = crate::dlssfg::generated_each();
            if st.generated_each > 0 {
                st.shown_fps = self.presented_rate();
                st.generator = crate::dlssfg::running().map(|g| g.name());
            }
            let mut slowest: Vec<f32> = self.minute.iter().copied().collect();
            slowest.sort_by(|a, b| b.total_cmp(a));
            if slowest.len() >= LOWS_LEAST {
                let low = |share: f32| {
                    let k = ((slowest.len() as f32 * share).ceil() as usize).max(1);
                    1000.0 / (slowest[..k].iter().sum::<f32>() / k as f32).max(0.001)
                };
                st.low_1 = Some(low(0.01));
                st.low_01 = Some(low(0.001));
            }
            let skip = self.times.len().saturating_sub(120);
            st.times = self.times.iter().skip(skip).copied().collect();
            let mut sorted: Vec<f32> = self.times.iter().rev().take(n as usize).copied().collect();
            sorted.sort_by(f32::total_cmp);
            let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
            st.hitches = sorted
                .iter()
                .filter(|&&ms| median > 0.0 && ms > 2.0 * median && ms > 20.0)
                .count() as u32;
            let [busy, copied] =
                [&BUSY, &COPIED].map(|v| f32::from_bits(v.load(Ordering::Relaxed)));
            st.gpu_busy = (!busy.is_nan()).then_some(busy);
            st.copied_mb = (!copied.is_nan()).then_some(copied);
            st.cpu = self.cpu;
            st.cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as u32;
            st.ram_process = crate::host::private_resident();
            if let Some((used, total)) = system_memory() {
                (st.ram_used, st.ram_total) = (used, total);
            }
            if let Some(g) = crate::host::host().and_then(|h| h.video_memory_groups()) {
                st.vram_budget = g[0][0];
                st.vram_used = g[0][1];
                st.vram_target = crate::cardmem::figures().map_or(g[0][0], |f| f.target());
                st.shared_budget = g[1][0];
                st.shared_used = g[1][1];
            }
            let [made, loaded, making, waiting] = crate::pipeline::host_counts();
            st.pipelines = made + loaded;
            st.compiling = making;
            st.queued = waiting.saturating_sub(making);
            st.ray_tracing = crate::rt::active();
            st.ray_tracing_off_by_user = crate::rt::disabled_by_user();
            st
        }

        fn panel(&self) -> Panel {
            // The title's frames: the last second's rate, large, and its
            // frame time; after the rate, in brackets, what the swap chain
            // was given while frame generation runs.
            let each = crate::dlssfg::generated_each();
            let shown = match (self.presents.front(), self.presents.back()) {
                (Some(&(t0, c0)), Some(&(t1, c1))) if each > 0 && t1 > t0 => {
                    Some((c1 - c0) as f64 / t1.duration_since(t0).as_secs_f64())
                }
                _ => None,
            };
            let (mut n, mut sum) = (0u32, 0.0f32);
            for &ms in self.times.iter().rev() {
                if sum >= RATE_OVER_MS {
                    break;
                }
                (n, sum) = (n + 1, sum + ms);
            }
            let longest = self.times.iter().copied().fold(0.0f32, f32::max);
            let mut head = Vec::new();
            if n > 0 {
                let rate = format!("{:.0}", n as f32 * 1000.0 / sum);
                let mut after = rate.chars().count() as u16 * 2 + 1;
                head.push(span(0, rate, Tone::Heading));
                if let Some(shown) = shown {
                    let shown = format!("({shown:.0})");
                    let width = shown.chars().count() as u16;
                    head.push(span(after, shown, Tone::Rgb(GENERATED)));
                    after += width + 1;
                }
                head.push(span(after, "fps", Tone::Dim));
                head.push(right(format!("{:.1} ms", sum / n as f32), Tone::Value));
            } else {
                head.push(span(0, "-", Tone::Dim));
                head.push(span(3, "fps", Tone::Dim));
            }
            let mut rows = vec![Row {
                band: Band::Head,
                spans: head,
            }];
            // The frames' times, a bar each, the top of the graph the
            // longest (at least 33.3 ms, a frame at 30 fps); one more than
            // half again as long as the median is a hitch.
            let mut sorted: Vec<f32> = self.times.iter().copied().collect();
            sorted.sort_by(f32::total_cmp);
            let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
            let top = longest.max(1000.0 / 30.0);
            let bars = self
                .times
                .iter()
                .map(|&ms| {
                    let tone = if ms > 1.5 * median {
                        Tone::Fixed
                    } else {
                        Tone::Value
                    };
                    ((ms / top * 255.0).clamp(0.0, 255.0) as u8, tone)
                })
                .collect();
            rows.push(Row {
                band: Band::Bars(bars),
                spans: Vec::new(),
            });
            // The last minute's frames: the slowest hundredth and the
            // slowest thousandth of them, each as the mean of those
            // frames' times (at least one frame), and the longest.
            let mut slowest: Vec<f32> = self.minute.iter().copied().collect();
            slowest.sort_by(|a, b| b.total_cmp(a));
            let low = |share: f32| {
                let k = ((slowest.len() as f32 * share).ceil() as usize).max(1);
                slowest[..k].iter().sum::<f32>() / k as f32
            };
            if slowest.len() >= LOWS_LEAST {
                rows.push(line(
                    larp_core::i18n::text("perf.1pct_low"),
                    rate_and_time(low(0.01)),
                    Tone::Value,
                ));
                rows.push(line(
                    larp_core::i18n::text("perf.01pct_low"),
                    rate_and_time(low(0.001)),
                    Tone::Value,
                ));
                rows.push(line(
                    larp_core::i18n::text("perf.longest"),
                    rate_and_time(slowest[0]),
                    Tone::Dim,
                ));
            } else {
                for key in ["perf.1pct_low", "perf.01pct_low", "perf.longest"] {
                    rows.push(line(larp_core::i18n::text(key), "-", Tone::Dim));
                }
            }
            // The card's last second, from the frame line.
            let [busy, copied] =
                [&BUSY, &COPIED].map(|v| f32::from_bits(v.load(Ordering::Relaxed)));
            if !busy.is_nan() {
                rows.push(line(
                    "GPU",
                    format!("{busy:.0}%  {copied:.0} MB/frame"),
                    Tone::Value,
                ));
            }
            // Memory: the process's private memory in the PC's physical
            // memory (`crate::host::private_resident`); the card's own memory in
            // use, the target the layer aims to stay under
            // (`crate::cardmem`) and the budget, then that memory by the
            // layer's pools ([`memory`]); and the PC's memory shared with
            // the card once it is used.
            rows.push(line(
                "RAM",
                format!("{:.1} GB", gb(crate::host::private_resident())),
                Tone::Value,
            ));
            if let Some(g) = crate::host::host().and_then(|h| h.video_memory_groups()) {
                let over = |group: [u64; 4]| {
                    if group[1] > group[0] {
                        Tone::Fixed
                    } else {
                        Tone::Value
                    }
                };
                let target = crate::cardmem::figures().map_or(g[0][0], |f| f.target());
                rows.push(line(
                    "VRAM",
                    format!(
                        "{:.1} / {:.1} / {:.1} GB",
                        gb(g[0][1]),
                        gb(target),
                        gb(g[0][0])
                    ),
                    over(g[0]),
                ));
                memory(&mut rows, g[0][0], g[0][1]);
                if g[1][1] >= 1 << 29 {
                    rows.push(line(
                        larp_core::i18n::text("perf.shared"),
                        format!("{:.1} / {:.1} GB", gb(g[1][1]), gb(g[1][0])),
                        over(g[1]),
                    ));
                }
            }
            // Host pipelines made and loaded so far; and, while any is being
            // made, those being made now and those queued behind them (the
            // queue's count holds both).
            let [made, loaded, making, waiting] = crate::pipeline::host_counts();
            rows.push(line(
                larp_core::i18n::text("perf.pipelines"),
                format!("{}", made + loaded),
                Tone::Value,
            ));
            if waiting > 0 {
                let queued = waiting.saturating_sub(making);
                rows.push(line(
                    larp_core::i18n::text("perf.compiling"),
                    larp_core::i18n::format("perf.compiling_detail", &[&making, &queued]),
                    Tone::Fixed,
                ));
            }
            Panel {
                columns: COLUMNS,
                rows,
            }
        }
    }
}
