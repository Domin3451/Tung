//! The performance panel's pretty style (F9; the default, `perf_style` in
//! the F10 menu or `LARP_PERF_STYLE=classic` picks the classic text panel),
//! in the top right corner: the frame rate the game renders
//! ("clean"), the rate shown with frame generation, the lows, a graph of the
//! last frames, how busy the card and the processor are, the system's and
//! the card's memory, and a plain verdict of what slows the game down.
//!
//! The numbers come from `larp_gpu::overlay::perf` four times a second
//! ([`paint`] is its painter); this file paints them with the menu's
//! canvas (GDI) into a small see-through card that the overlay blends over
//! the top right corner.

use std::sync::Arc;

use larp_gpu::overlay::perf::Stats;

use super::look::{Canvas, Font, Rgb, mix_rgb, t};

const BG: Rgb = (14, 15, 22);
const ACCENT: Rgb = (139, 92, 246);
const ACCENT2: Rgb = (56, 189, 248);
const WHITE: Rgb = (244, 246, 251);
const SUB: Rgb = (150, 158, 178);
const DIM: Rgb = (98, 106, 126);
const GOOD: Rgb = (74, 222, 128);
const WARN: Rgb = (251, 191, 36);
const BAD: Rgb = (248, 113, 113);
const FACE: &str = "Segoe UI";

/// What holds the frame rate back, as far as the numbers tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Limit {
    /// Pipelines are being compiled: hitches until they are done.
    Shaders,
    /// The card's memory is over its budget: textures stream in and out.
    Vram,
    /// The card is busy all the time.
    Gpu,
    /// The system's memory is nearly full.
    Ram,
    /// The card waits: the game's own threads (or a frame cap) hold it back.
    Cpu,
    /// Nothing stands out.
    Balanced,
    /// Not enough numbers yet.
    Unknown,
}

/// The verdict for `st`.
pub(super) fn limit(st: &Stats) -> Limit {
    if st.compiling > 0 {
        return Limit::Shaders;
    }
    if st.vram_budget > 0 && st.vram_used > st.vram_budget {
        return Limit::Vram;
    }
    let Some(busy) = st.gpu_busy else {
        return Limit::Unknown;
    };
    if busy >= 92.0 {
        return Limit::Gpu;
    }
    if st.ram_total > 0 && st.ram_used as f64 / st.ram_total as f64 >= 0.93 {
        return Limit::Ram;
    }
    if busy < 75.0 {
        return Limit::Cpu;
    }
    Limit::Balanced
}

fn limit_words(l: Limit) -> (&'static str, &'static str, Rgb) {
    match l {
        Limit::Shaders => (
            t("stats.limit.shaders"),
            t("stats.limit.shaders_about"),
            WARN,
        ),
        Limit::Vram => (t("stats.limit.vram"), t("stats.limit.vram_about"), BAD),
        Limit::Gpu => (t("stats.limit.gpu"), t("stats.limit.gpu_about"), ACCENT2),
        Limit::Ram => (t("stats.limit.ram"), t("stats.limit.ram_about"), BAD),
        Limit::Cpu => (t("stats.limit.cpu"), t("stats.limit.cpu_about"), WARN),
        Limit::Balanced => (
            t("stats.limit.balanced"),
            t("stats.limit.balanced_about"),
            GOOD,
        ),
        Limit::Unknown => (t("stats.limit.unknown"), "", DIM),
    }
}

/// A frame rate's colour: green from 60, amber from 30, red below.
fn rate_colour(fps: f32) -> Rgb {
    if fps >= 58.0 {
        GOOD
    } else if fps >= 30.0 {
        WARN
    } else {
        BAD
    }
}

/// A share's colour: calm, then amber from 75%, red from 92%.
fn load_colour(share: f32) -> Rgb {
    if share >= 0.92 {
        BAD
    } else if share >= 0.75 {
        WARN
    } else {
        ACCENT2
    }
}

fn gb(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

/// The stats HUD painted from `st` and shown from the next present on
/// (`larp_gpu::overlay::perf`'s painter).
pub(super) fn paint(st: &Stats) {
    let st = st.clone();
    let chinese = larp_core::i18n::language().starts_with("zh");
    larp_gpu::overlay::show_painted_top_right(Arc::new(move |w, h| picture(&st, chinese, w, h)));
}

fn rounded(px: f32, py: f32, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32) -> f32 {
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
    let (qx, qy) = ((px - cx).abs() - hx, (py - cy).abs() - hy);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

fn round_rect(c: &mut Canvas, b: (f32, f32, f32, f32), r: f32, rgb: Rgb, a: f32) {
    c.shape(b, rgb, a, true, move |x, y| rounded(x, y, b, r));
}

/// A meter: a dim track and the share filled, from `x0` to `x1`, its middle at `mid`.
#[allow(clippy::too_many_arguments)]
fn meter(
    c: &mut Canvas,
    x0: f32,
    x1: f32,
    mid: f32,
    h: f32,
    share: f32,
    rgb: Rgb,
    mark: Option<f32>,
) {
    let b = (x0, mid - h / 2.0, x1, mid + h / 2.0);
    round_rect(c, b, h / 2.0, WHITE, 0.10);
    let share = share.clamp(0.0, 1.0);
    if share > 0.0 {
        let fb = (x0, b.1, x0 + (x1 - x0) * share.max(h / (x1 - x0)), b.3);
        round_rect(c, fb, h / 2.0, rgb, 1.0);
    }
    if let Some(m) = mark {
        let mx = x0 + (x1 - x0) * m.clamp(0.0, 1.0);
        c.rect(
            mx - 0.75,
            b.1 - h * 0.6,
            mx + 0.75,
            b.3 + h * 0.6,
            WHITE,
            0.85,
            true,
        );
    }
}

/// The lines the card shows, so its height is known before painting.
fn rows_of(st: &Stats) -> usize {
    // fps, fg, graph, lows, gpu, cpu, ram, vram, verdict + its line.
    let mut n = 9;
    if st.shown_fps.is_some() {
        n += 1;
    }
    if st.compiling > 0 || st.hitches > 0 {
        n += 1;
    }
    n
}

fn picture(st: &Stats, chinese: bool, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if w < 200 || h < 120 {
        return None;
    }
    let k = (h as f32 / 1080.0).clamp(0.55, 3.0);
    let x = |v: f32| v * k;
    let font = |px: f32, weight: i32| -> Font { (FACE, (px * k).round().max(7.0) as u32, weight) };
    let width = 330.0f32;
    let pad = 16.0f32;
    // Heights on the reference: the head 52, the graph 46, each line 24.
    let lines = rows_of(st);
    let height = 52.0 + 54.0 + (lines as f32 - 3.0) * 25.0 + 46.0;
    let (cw, ch) = ((width * k).round() as u32, (height * k).round() as u32);
    if cw + 8 > w || ch + 8 > h {
        return None;
    }
    let mut c = Canvas::new(cw, ch, chinese)?;
    let (fw, fh) = (cw as f32, ch as f32);
    {
        let a = (0.82 * 255.0f32).round() as u8;
        let px = c.px();
        for yy in 0..ch as usize {
            let base = mix_rgb(mix_rgb(BG, ACCENT, 0.10), BG, (yy as f32 / fh).min(1.0));
            for xx in 0..cw as usize {
                let i = (yy * cw as usize + xx) * 4;
                px[i..i + 4].copy_from_slice(&[base.2, base.1, base.0, a]);
            }
        }
    }
    c.gradient(0.0, 0.0, fw, (2.0 * k).max(1.5), ACCENT, ACCENT2);
    let (l, r) = (x(pad), fw - x(pad));

    // The head: the rendered rate, large, and its frame time.
    let mut y = 32.0f32;
    match st.fps {
        Some(fps) => {
            let big = font(34.0, 700);
            let txt = format!("{fps:.0}");
            c.text(l, x(y), &txt, big, rate_colour(fps));
            let bw = c.width(&txt, big);
            c.text(l + bw + x(6.0), x(y + 5.0), "FPS", font(13.0, 700), SUB);
            let cap = t("stats.rendered");
            c.text(l + bw + x(6.0), x(y - 11.0), cap, font(10.5, 400), DIM);
        }
        None => {
            c.text(l, x(y), "—", font(30.0, 700), DIM);
        }
    }
    if let Some(ms) = st.frame_ms {
        c.text_right(
            r,
            x(y - 6.0),
            &format!("{ms:.1} ms"),
            font(17.0, 600),
            WHITE,
        );
        c.text_right(r, x(y + 12.0), t("stats.frame_time"), font(10.5, 400), DIM);
    }
    y += 30.0;

    // With frame generation: what the screen shows.
    if let Some(shown) = st.shown_fps {
        let label = match st.generator {
            Some(g) => format!("{} {g} ×{}", t("stats.with_fg"), st.generated_each + 1),
            None => format!("{} ×{}", t("stats.with_fg"), st.generated_each + 1),
        };
        c.text(l, x(y), &label, font(13.0, 600), ACCENT2);
        c.text_right(r, x(y), &format!("{shown:.0} FPS"), font(15.0, 700), WHITE);
        y += 25.0;
    }

    // The last frames, a bar each; a hitch red; lines at 60 and 30 fps.
    {
        let (gy0, gy1) = (x(y - 6.0), x(y + 40.0));
        round_rect(&mut c, (l, gy0, r, gy1), x(6.0), WHITE, 0.05);
        let top_ms = st
            .times
            .iter()
            .copied()
            .fold(1000.0f32 / 30.0, f32::max)
            .min(250.0);
        let base = gy1 - x(3.0);
        let span = gy1 - gy0 - x(6.0);
        for (ms, a) in [(1000.0f32 / 60.0, 0.16), (1000.0 / 30.0, 0.10)] {
            let yy = base - span * (ms / top_ms);
            c.rect(
                l + x(4.0),
                yy,
                r - x(4.0),
                yy + k.max(1.0) * 0.8,
                WHITE,
                a,
                true,
            );
        }
        let n = st.times.len().max(1);
        let slot = (r - l - x(8.0)) / 120.0f32.max(n as f32);
        let mut sorted = st.times.clone();
        sorted.sort_by(f32::total_cmp);
        let median = sorted.get(sorted.len() / 2).copied().unwrap_or(16.7);
        let start = r - x(4.0) - slot * n as f32;
        for (i, &ms) in st.times.iter().enumerate() {
            let hgt = (span * (ms / top_ms)).clamp(k, span);
            let bx = start + slot * i as f32;
            let col = if ms > 2.0 * median && ms > 20.0 {
                BAD
            } else {
                mix_rgb(ACCENT, ACCENT2, 0.5 + 0.5 * (i as f32 / n as f32))
            };
            c.rect(
                bx,
                base - hgt,
                bx + (slot * 0.7).max(1.0),
                base,
                col,
                0.95,
                true,
            );
        }
        y += 54.0;
    }

    let label_font = font(12.5, 400);
    let value_font = font(13.0, 600);
    let line = |c: &mut Canvas, y: f32, label: &str, value: &str, col: Rgb| {
        c.text(l, x(y), label, label_font, SUB);
        c.text_right(r, x(y), value, value_font, col);
    };
    // The lows of the last minute.
    let lows = match (st.low_1, st.low_01) {
        (Some(a), Some(b)) => format!("{a:.0}  ·  {b:.0}"),
        _ => "—".to_owned(),
    };
    let low_col = match (st.low_1, st.fps) {
        (Some(a), Some(f)) if a < 0.5 * f => WARN,
        (Some(_), _) => WHITE,
        _ => DIM,
    };
    line(&mut c, y, t("stats.lows"), &lows, low_col);
    y += 25.0;

    // The card, the processor, the memory: a value, and a meter under the label's line.
    let mx0 = l + x(96.0);
    let mx1 = r - x(108.0);
    let mh = x(5.0);
    let gpu = st.gpu_busy.map(|b| b / 100.0);
    c.text(l, x(y), "GPU", label_font, SUB);
    if let Some(g) = gpu {
        meter(&mut c, mx0, mx1, x(y), mh, g, load_colour(g), None);
        c.text_right(r, x(y), &format!("{:.0}%", g * 100.0), value_font, WHITE);
    } else {
        c.text_right(r, x(y), "—", value_font, DIM);
    }
    y += 25.0;
    c.text(l, x(y), "CPU", label_font, SUB);
    if let Some(cpu) = st.cpu {
        let share = cpu / 100.0;
        meter(&mut c, mx0, mx1, x(y), mh, share, load_colour(share), None);
        c.text_right(
            r,
            x(y),
            &format!("{cpu:.0}% · {}T", st.cores),
            value_font,
            WHITE,
        );
    } else {
        c.text_right(r, x(y), "—", value_font, DIM);
    }
    y += 25.0;
    c.text(l, x(y), "RAM", label_font, SUB);
    if st.ram_total > 0 {
        let share = st.ram_used as f32 / st.ram_total as f32;
        let game = st.ram_process as f32 / st.ram_total as f32;
        meter(
            &mut c,
            mx0,
            mx1,
            x(y),
            mh,
            share,
            load_colour(share),
            Some(game),
        );
        c.text_right(
            r,
            x(y),
            &format!("{:.1}/{:.0} GB", gb(st.ram_used), gb(st.ram_total)),
            value_font,
            WHITE,
        );
    } else {
        c.text_right(
            r,
            x(y),
            &format!("{:.1} GB", gb(st.ram_process)),
            value_font,
            WHITE,
        );
    }
    y += 25.0;
    c.text(l, x(y), "VRAM", label_font, SUB);
    if st.vram_budget > 0 {
        let share = st.vram_used as f32 / st.vram_budget as f32;
        let target = st.vram_target as f32 / st.vram_budget as f32;
        meter(
            &mut c,
            mx0,
            mx1,
            x(y),
            mh,
            share,
            load_colour(share),
            (target < 0.999).then_some(target),
        );
        c.text_right(
            r,
            x(y),
            &format!("{:.1}/{:.1} GB", gb(st.vram_used), gb(st.vram_budget)),
            value_font,
            WHITE,
        );
    } else {
        c.text_right(r, x(y), "—", value_font, DIM);
    }
    y += 25.0;

    // Hitches and pipelines.
    if st.compiling > 0 {
        let v = larp_core::i18n::format("stats.compiling_detail", &[&st.compiling, &st.queued]);
        line(&mut c, y, t("stats.compiling"), &v, WARN);
        y += 25.0;
    } else if st.hitches > 0 {
        line(
            &mut c,
            y,
            t("stats.hitches"),
            &format!("{}/s", st.hitches),
            WARN,
        );
        y += 25.0;
    }

    // What slows it down.
    c.rect(
        l,
        x(y - 10.0),
        r,
        x(y - 10.0) + k.max(1.0) * 0.8,
        WHITE,
        0.08,
        true,
    );
    y += 6.0;
    let (word, about, col) = limit_words(limit(st));
    c.text(l, x(y), t("stats.limited_by"), label_font, SUB);
    let wf = font(13.5, 700);
    let ww = c.width(word, wf);
    let pill = (r - ww - x(16.0), x(y - 10.0), r, x(y + 10.0));
    round_rect(&mut c, pill, x(10.0), col, 0.18);
    c.text(pill.0 + x(8.0), x(y), word, wf, col);
    y += 22.0;
    let small = font(11.0, 400);
    let about = c.fitted(about, small, r - l);
    c.text(l, x(y), &about, small, DIM);
    let rt = match (st.ray_tracing, st.ray_tracing_off_by_user) {
        (_, true) => Some(t("stats.rt_off_user")),
        (Some(true), _) => Some("RT"),
        _ => None,
    };
    let foot = match rt {
        Some(rt) => format!("{rt}  ·  F9"),
        None => "F9".to_owned(),
    };
    c.text_right(r, x(y + 18.0), &foot, small, DIM);
    Some((cw, ch, c.finish_rounded(x(12.0))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Stats {
        Stats {
            fps: Some(72.0),
            frame_ms: Some(13.9),
            shown_fps: Some(140.0),
            generated_each: 1,
            generator: Some("DLSS"),
            low_1: Some(51.0),
            low_01: Some(40.0),
            times: (0..120)
                .map(|i| {
                    if i % 37 == 0 {
                        45.0
                    } else {
                        13.0 + (i % 5) as f32
                    }
                })
                .collect(),
            hitches: 2,
            gpu_busy: Some(96.0),
            copied_mb: Some(3.0),
            cpu: Some(23.0),
            cores: 16,
            ram_process: 6 << 30,
            ram_used: 18 << 30,
            ram_total: 32 << 30,
            vram_used: 7 << 30,
            vram_target: 7 << 30,
            vram_budget: 8 << 30,
            shared_used: 0,
            shared_budget: 16 << 30,
            pipelines: 4000,
            compiling: 0,
            queued: 0,
            ray_tracing: Some(true),
            ray_tracing_off_by_user: false,
        }
    }

    #[test]
    fn verdicts() {
        let mut s = sample();
        assert_eq!(limit(&s), Limit::Gpu);
        s.gpu_busy = Some(50.0);
        assert_eq!(limit(&s), Limit::Cpu);
        s.gpu_busy = Some(85.0);
        assert_eq!(limit(&s), Limit::Balanced);
        s.vram_used = 9 << 30;
        assert_eq!(limit(&s), Limit::Vram);
        s.compiling = 3;
        assert_eq!(limit(&s), Limit::Shaders);
        let none = Stats::default();
        assert_eq!(limit(&none), Limit::Unknown);
    }

    #[test]
    fn paints_a_small_corner_card() {
        let (w, h, px) = picture(&sample(), false, 1920, 1080).expect("painted");
        assert!(w < 500 && h < 500);
        assert_eq!(px.len(), (w * h) as usize);
        assert_eq!(px[0][3], 0, "round corner");
        assert!(picture(&Stats::default(), false, 1280, 720).is_some());
    }

    /// A picture of the HUD in `LARP_STATS_SHOT` (a .ppm file, over grey).
    #[test]
    #[ignore = "writes a picture; run with LARP_STATS_SHOT"]
    fn stats_picture() {
        let Some(path) = std::env::var_os("LARP_STATS_SHOT") else {
            return;
        };
        let (w, h, px) = picture(&sample(), false, 1920, 1080).unwrap();
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in px {
            let a = f32::from(p[3]) / 255.0;
            for ch in &p[..3] {
                ppm.push((f32::from(*ch) * a + 90.0 * (1.0 - a)).round() as u8);
            }
        }
        std::fs::write(path, ppm).unwrap();
    }
}
