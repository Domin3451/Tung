//! Darner-styled F9 performance panel renderer (`PerfStyle::Darner`).
//!
//! Renders Larp's exact [`super::Panel`] rows, labels, and metrics inside
//! Darner's dark-plum translucent GDI shell.
//!
//! Copyright (C) 2026 Larp contributors (GPL-3.0-or-later).
//! Visual design, color palette, typography, DPI scaling, and GDI canvas
//! layout ported from Darner (`crates/darner-gpu/src/host/panel.rs` and
//! `crates/darner-gpu/src/host/font.rs`, GPL-3.0-or-later).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

use super::{Band, Panel, Row, Span, Tone};

type Rgb = (u8, u8, u8);

const BG: Rgb = (17, 13, 28);
const BG_ALPHA: u8 = 232;
const BORDER: Rgb = (58, 43, 82);
const DIVIDER: Rgb = (42, 32, 61);
const GRAPH_BG: Rgb = (24, 18, 40);
const PINK: Rgb = (255, 79, 163);
const CYAN: Rgb = (92, 235, 255);
const MINT: Rgb = (92, 255, 184);
const AMBER: Rgb = (255, 184, 92);
const CORAL: Rgb = (255, 110, 140);
const TEXT: Rgb = (232, 226, 244);
const LABEL: Rgb = (198, 190, 218);
const MUTED: Rgb = (146, 136, 172);
const SHADOW: Rgb = (5, 3, 10);

const MONO_FACE: &str = "Consolas";
const CJK_FACE: &str = "Microsoft YaHei UI";
const CJK_TW_FACE: &str = "Microsoft JhengHei UI";

const fn scale_px(base: u32, pct: u32) -> u32 {
    (base * pct + 50) / 100
}

const fn text_px(base: u32, pct: u32) -> u32 {
    let px = scale_px(base, pct);
    if px < 8 { 8 } else { px }
}

const fn border_px(pct: u32) -> u32 {
    if pct < 200 { 1 } else { pct / 100 }
}

const fn shadow_px(pct: u32) -> i32 {
    if pct < 220 { 1 } else { (pct / 110) as i32 }
}

fn colorref((r, g, b): Rgb) -> u32 {
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
}

#[derive(Clone, Copy)]
struct Measures {
    width: u32,
    pad: u32,
    top_bar: u32,
    top: u32,
    bottom: u32,
    head_face: u32,
    head_step: u32,
    face: u32,
    step: u32,
    small_face: u32,
    small_step: u32,
    divider: u32,
    divider_at: u32,
    graph: u32,
    graph_gap: u32,
    meter_thick: u32,
    meter_thin: u32,
    meter_gap: u32,
    gap: u32,
    border: u32,
    shadow: i32,
    margin: u32,
}

impl Measures {
    fn for_output(output_height: u32) -> Self {
        let pct = ((output_height * 117) / 1080).clamp(95, 275);
        let top_bar = scale_px(3, pct);
        Self {
            width: scale_px(308, pct),
            pad: scale_px(11, pct),
            top_bar,
            top: top_bar + scale_px(7, pct),
            bottom: scale_px(7, pct),
            head_face: text_px(18, pct),
            head_step: scale_px(23, pct),
            face: text_px(12, pct),
            step: scale_px(16, pct),
            small_face: text_px(10, pct),
            small_step: scale_px(13, pct),
            divider: scale_px(7, pct),
            divider_at: scale_px(3, pct),
            graph: scale_px(22, pct),
            graph_gap: scale_px(5, pct),
            meter_thick: scale_px(6, pct),
            meter_thin: scale_px(3, pct),
            meter_gap: scale_px(4, pct),
            gap: scale_px(6, pct),
            border: border_px(pct),
            shadow: shadow_px(pct),
            margin: scale_px(10, pct),
        }
    }
}

fn cjk_face_for_locale() -> &'static str {
    let lang = larp_core::i18n::language();
    if lang.eq_ignore_ascii_case("zh-TW") || lang.eq_ignore_ascii_case("zh-Hant") {
        CJK_TW_FACE
    } else {
        CJK_FACE
    }
}

fn tone_rgb(tone: Tone, is_left_label: bool) -> Rgb {
    match tone {
        Tone::Heading => CYAN,
        Tone::Text => TEXT,
        Tone::Dim => if is_left_label { LABEL } else { MUTED },
        Tone::Value => TEXT,
        Tone::Fixed => CORAL,
        Tone::Now => MINT,
        Tone::Later => AMBER,
        Tone::Rgb([r, g, b]) => (r, g, b),
    }
}

fn row_is_meter(rows: &[Row], idx: usize) -> bool {
    matches!(rows.get(idx).map(|r| &r.band), Some(Band::Meter { .. }))
}

fn row_height(rows: &[Row], idx: usize, m: Measures) -> u32 {
    let row = &rows[idx];
    match &row.band {
        Band::Head | Band::Title => m.head_step,
        Band::Bars(_) => m.graph + m.graph_gap + m.divider,
        Band::Rule => m.divider,
        Band::Plain | Band::Selected => {
            if row_is_meter(rows, idx + 1) {
                m.small_step
            } else {
                m.step
            }
        }
        Band::Meter { thick, .. } => {
            let h = if *thick >= 4 { m.meter_thick } else { m.meter_thin };
            h + m.meter_gap
        }
    }
}

fn total_height(panel: &Panel, m: Measures) -> u32 {
    let body: u32 = (0..panel.rows.len()).map(|i| row_height(&panel.rows, i, m)).sum();
    m.top + body + m.bottom
}

/// Renders `panel` (Larp's exact [`super::perf`] rows and metrics) in Darner's visual shell.
pub(super) fn paint(panel: &Panel, output_width: u32, output_height: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    let m = Measures::for_output(output_height);
    let width = m.width;
    let height = total_height(panel, m);
    if width == 0 || height == 0 {
        return None;
    }
    if output_width < width + 2 * m.margin || output_height < height + 2 * m.margin {
        return None;
    }

    let mut canvas = Canvas::new(width, height, cjk_face_for_locale())?;
    canvas.clear_translucent(BG, BG_ALPHA);
    canvas.stroke_border(m.border, height, BORDER);
    canvas.top_gradient_bar(width, m.top_bar, PINK, CYAN);

    let left = m.pad;
    let right = width.saturating_sub(m.pad);
    let mut y = m.top;

    for (idx, row) in panel.rows.iter().enumerate() {
        match &row.band {
            Band::Head => {
                draw_head(&mut canvas, &row.spans, panel.columns, left, right, y, m);
            }
            Band::Title => {
                if let Some(first) = row.spans.first() {
                    let fitted = canvas.fitted(&first.text, m.face, true, (right - left) as i32).to_owned();
                    canvas.text(left as i32, y as i32, &fitted, m.face, true, CYAN, m.shadow);
                }
            }
            Band::Bars(bars) => {
                draw_bars(&mut canvas, bars, panel.columns, left, y, right - left, m.graph);
                let div_y = y + m.graph + m.graph_gap + m.divider_at;
                canvas.fill_rect(left, div_y, right, div_y + m.border, DIVIDER);
            }
            Band::Rule => {
                let div_y = y + m.divider_at;
                canvas.fill_rect(left, div_y, right, div_y + m.border, DIVIDER);
            }
            Band::Selected => {
                canvas.fill_rect(left / 2, y, width.saturating_sub(left / 2), y + m.step, DIVIDER);
                draw_plain(&mut canvas, &row.spans, panel.columns, left, right, y, m.face, m);
            }
            Band::Plain => {
                let px = if row_is_meter(&panel.rows, idx + 1) { m.small_face } else { m.face };
                draw_plain(&mut canvas, &row.spans, panel.columns, left, right, y, px, m);
            }
            Band::Meter { parts, mark, thick } => {
                let bar_h = if *thick >= 4 { m.meter_thick } else { m.meter_thin };
                draw_meter(&mut canvas, parts, *mark, left, y, right - left, bar_h, m);
            }
        }
        y += row_height(&panel.rows, idx, m);
    }

    Some((width, height, canvas.finish()))
}

fn draw_head(
    canvas: &mut Canvas,
    spans: &[Span],
    columns: u16,
    left: u32,
    right: u32,
    y: u32,
    m: Measures,
) {
    if spans.is_empty() {
        return;
    }
    let right_span = spans
        .last()
        .filter(|last| spans.len() >= 2 && last.column >= columns / 2);
    let left_count = if right_span.is_some() { spans.len() - 1 } else { spans.len() };

    let mut right_edge = right as i32;
    if let Some(rs) = right_span {
        let rw = canvas.text_width(&rs.text, m.face, true);
        let ry = y + m.head_face.saturating_sub(m.face);
        canvas.text_right(right as i32, ry as i32, &rs.text, m.face, true, tone_rgb(rs.tone, false), m.shadow);
        right_edge -= rw + m.gap as i32;
    }

    let mut x = left as i32;
    for (i, sp) in spans[..left_count].iter().enumerate() {
        let is_hero = i == 0 && sp.tone == Tone::Heading;
        let px = if is_hero { m.head_face } else { m.face };
        let bold = i == 0 || matches!(sp.tone, Tone::Rgb(_));
        let sy = if is_hero { y } else { y + m.head_face.saturating_sub(px) };
        let room = right_edge - x;
        if room <= 0 {
            break;
        }
        let fitted = canvas.fitted(&sp.text, px, bold, room).to_owned();
        if fitted.is_empty() {
            break;
        }
        canvas.text(x, sy as i32, &fitted, px, bold, tone_rgb(sp.tone, false), m.shadow);
        x += canvas.text_width(&fitted, px, bold) + m.gap as i32;
    }
}

fn draw_bars(
    canvas: &mut Canvas,
    bars: &[(u8, Tone)],
    columns: u16,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
) {
    if w <= 2 || h <= 2 {
        return;
    }
    let x1 = x0 + w;
    let y1 = y0 + h;
    canvas.fill_rect(x0, y0, x1, y1, GRAPH_BG);
    // Recessed border around the graph well.
    canvas.fill_rect(x0, y0, x1, y0 + 1, BORDER);
    canvas.fill_rect(x0, y1 - 1, x1, y1, BORDER);
    canvas.fill_rect(x0, y0, x0 + 1, y1, BORDER);
    canvas.fill_rect(x1 - 1, y0, x1, y1, BORDER);

    if bars.is_empty() {
        return;
    }
    let inner_x0 = x0 + 1;
    let inner_x1 = x1 - 1;
    let inner_y0 = y0 + 1;
    let inner_y1 = y1 - 1;
    let inner_w = inner_x1.saturating_sub(inner_x0);
    let inner_h = inner_y1.saturating_sub(inner_y0);
    if inner_w == 0 || inner_h == 0 {
        return;
    }

    let slots = (usize::from(columns) * 4).max(bars.len()).max(1);
    let offset = slots - bars.len();

    for (i, &(raw_h, tone)) in bars.iter().enumerate() {
        if raw_h == 0 {
            continue;
        }
        let bar_h = ((u32::from(raw_h) * inner_h) / 255).max(1).min(inner_h);
        let x_from = inner_x0 + ((offset + i) * inner_w as usize / slots) as u32;
        let x_to = (inner_x0 + ((offset + i + 1) * inner_w as usize / slots) as u32)
            .max(x_from + 1)
            .min(inner_x1);
        let col = match tone {
            Tone::Fixed => CORAL,
            Tone::Later => AMBER,
            Tone::Now => MINT,
            Tone::Rgb([r, g, b]) => (r, g, b),
            _ => CYAN,
        };
        canvas.fill_rect(x_from, inner_y1 - bar_h, x_to, inner_y1, col);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_plain(
    canvas: &mut Canvas,
    spans: &[Span],
    columns: u16,
    left: u32,
    right: u32,
    y: u32,
    px: u32,
    m: Measures,
) {
    if spans.is_empty() {
        return;
    }
    if spans.len() == 2 && spans[0].column == 0 && spans[1].column > 0 {
        let right_span = &spans[1];
        let right_bold = !matches!(right_span.tone, Tone::Dim);
        let rw = canvas.text_width(&right_span.text, px, right_bold);
        canvas.text_right(
            right as i32,
            y as i32,
            &right_span.text,
            px,
            right_bold,
            tone_rgb(right_span.tone, false),
            m.shadow,
        );

        let left_span = &spans[0];
        let room = (right as i32 - left as i32) - rw - m.gap as i32;
        if room > 0 {
            let fitted = canvas.fitted(&left_span.text, px, false, room).to_owned();
            canvas.text(
                left as i32,
                y as i32,
                &fitted,
                px,
                false,
                tone_rgb(left_span.tone, true),
                m.shadow,
            );
        }
        return;
    }

    let col_w = (right - left) as f32 / f32::from(columns.max(1));
    for (idx, sp) in spans.iter().enumerate() {
        let x = left as i32 + (f32::from(sp.column) * col_w).round() as i32;
        let room = right as i32 - x;
        if room <= 0 {
            break;
        }
        let bold = idx > 0 && !matches!(sp.tone, Tone::Dim);
        let fitted = canvas.fitted(&sp.text, px, bold, room).to_owned();
        canvas.text(x, y as i32, &fitted, px, bold, tone_rgb(sp.tone, idx == 0 && sp.column == 0), m.shadow);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_meter(
    canvas: &mut Canvas,
    parts: &[(u16, [u8; 3])],
    mark: Option<u16>,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    m: Measures,
) {
    if w == 0 || h == 0 {
        return;
    }
    let x1 = x0 + w;
    let y1 = y0 + h;
    canvas.fill_rect(x0, y0, x1, y1, GRAPH_BG);

    let mut cur = x0;
    let mut sum_share: u32 = 0;
    let gap = if parts.len() > 1 { 1 } else { 0 };
    for (i, &(share, [r, g, b])) in parts.iter().enumerate() {
        if share == 0 || cur >= x1 {
            continue;
        }
        sum_share = sum_share.saturating_add(u32::from(share));
        let target_x = x0 + ((u64::from(sum_share.min(u32::from(u16::MAX))) * u64::from(w)) / u64::from(u16::MAX)) as u32;
        let end_x = if i + 1 < parts.len() {
            target_x.saturating_sub(gap).max(cur).min(x1)
        } else {
            target_x.min(x1)
        };
        if end_x > cur {
            canvas.fill_rect(cur, y0, end_x, y1, (r, g, b));
        }
        cur = target_x.min(x1);
    }

    if let Some(mark_share) = mark {
        let mx = x0 + ((u64::from(mark_share) * u64::from(w)) / u64::from(u16::MAX)) as u32;
        let mx = mx.min(x1.saturating_sub(m.border));
        canvas.fill_rect(mx, y0, (mx + m.border).min(x1), y1, TEXT);
    }
}

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels_per_meter: i32,
    y_pels_per_meter: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
struct GdiSize {
    cx: i32,
    cy: i32,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, object: *mut c_void) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> *mut c_void;
    fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
    fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
    fn TextOutW(hdc: *mut c_void, x: i32, y: i32, text: *const u16, count: i32) -> i32;
    fn GetTextExtentPoint32W(hdc: *mut c_void, text: *const u16, count: i32, size: *mut GdiSize) -> i32;
    fn GetTextExtentExPointW(
        hdc: *mut c_void,
        text: *const u16,
        count: i32,
        room: i32,
        fit: *mut i32,
        widths: *mut i32,
        size: *mut GdiSize,
    ) -> i32;
    fn GetTextFaceW(hdc: *mut c_void, count: i32, face: *mut u16) -> i32;
    fn GdiFlush() -> i32;
}

const TRANSPARENT: i32 = 1;
const ANTIALIASED_QUALITY: u32 = 4;
const DEFAULT_CHARSET: u32 = 1;
const FW_NORMAL: i32 = 400;
const FW_BOLD: i32 = 700;

fn probe_mono_face() -> &'static Vec<u16> {
    static FACE: OnceLock<Vec<u16>> = OnceLock::new();
    FACE.get_or_init(|| {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let candidates = [MONO_FACE, "Courier New", "Lucida Console"];
        // SAFETY: temporary compatible DC and fonts released before return.
        let found = unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return wide(MONO_FACE);
            }
            let hit = candidates.into_iter().find(|&family| {
                let asked = wide(family);
                let font = CreateFontW(-16, 0, 0, 0, FW_NORMAL, 0, 0, 0, DEFAULT_CHARSET, 0, 0, 0, 0, asked.as_ptr());
                if font.is_null() {
                    return false;
                }
                let old = SelectObject(dc, font);
                let mut got = [0u16; 64];
                let len = GetTextFaceW(dc, got.len() as i32, got.as_mut_ptr());
                SelectObject(dc, old);
                DeleteObject(font);
                let len = usize::try_from(len).unwrap_or(0).min(got.len());
                String::from_utf16_lossy(&got[..len]).trim_end_matches('\0').eq_ignore_ascii_case(family)
            });
            DeleteDC(dc);
            hit
        };
        wide(found.unwrap_or(MONO_FACE))
    })
}

fn with_text_utf16<R>(text: &str, use_text: impl FnOnce(&[u16]) -> R) -> R {
    let mut short = [0u16; 128];
    if text.len() >= short.len() {
        let mut long = Vec::with_capacity(text.len() + 1);
        long.extend(text.encode_utf16().chain([0]));
        return use_text(&long);
    }
    let mut count = 0;
    for unit in text.encode_utf16() {
        short[count] = unit;
        count += 1;
    }
    use_text(&short[..=count])
}

struct Canvas {
    dc: *mut c_void,
    bitmap: *mut c_void,
    old: *mut c_void,
    bits: *mut u8,
    width: u32,
    height: u32,
    cjk_face: &'static str,
    fonts: HashMap<(bool, u32, bool), *mut c_void>,
}

impl Canvas {
    fn new(width: u32, height: u32, cjk_face: &'static str) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: size_of::<BitmapInfoHeader>() as u32,
                width: width as i32,
                height: -(height as i32),
                planes: 1,
                bit_count: 32,
                compression: 0,
                size_image: 0,
                x_pels_per_meter: 0,
                y_pels_per_meter: 0,
                clr_used: 0,
                clr_important: 0,
            },
            colors: [0],
        };
        // SAFETY: owns the DC and DIB section; both cleaned up in Drop.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &info, 0, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT);
            Some(Self {
                dc,
                bitmap,
                old,
                bits: bits.cast::<u8>(),
                width,
                height,
                cjk_face,
                fonts: HashMap::new(),
            })
        }
    }

    fn pixels_mut(&mut self) -> &mut [u8] {
        // SAFETY: DIB pixel buffer sized width * height * 4; flushed before slice access.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.width as usize * self.height as usize * 4)
        }
    }

    fn clear_translucent(&mut self, (r, g, b): Rgb, alpha: u8) {
        let px = [b, g, r, alpha];
        for chunk in self.pixels_mut().chunks_exact_mut(4) {
            chunk.copy_from_slice(&px);
        }
    }

    fn fill_rect(&mut self, x0: u32, y0: u32, x1: u32, y1: u32, (r, g, b): Rgb) {
        let (x0, x1) = (x0.min(self.width), x1.min(self.width));
        let (y0, y1) = (y0.min(self.height), y1.min(self.height));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let w = self.width as usize;
        let px = [b, g, r, 0xFF];
        let buf = self.pixels_mut();
        for y in y0..y1 {
            let row = y as usize * w * 4;
            for chunk in buf[row + x0 as usize * 4..row + x1 as usize * 4].chunks_exact_mut(4) {
                chunk.copy_from_slice(&px);
            }
        }
    }

    fn stroke_border(&mut self, thickness: u32, height: u32, col: Rgb) {
        let t = thickness.max(1);
        let (w, h) = (self.width, height.min(self.height));
        self.fill_rect(0, 0, w, t, col);
        self.fill_rect(0, h.saturating_sub(t), w, h, col);
        self.fill_rect(0, 0, t, h, col);
        self.fill_rect(w.saturating_sub(t), 0, w, h, col);
    }

    fn top_gradient_bar(&mut self, width: u32, bar_h: u32, left: Rgb, right: Rgb) {
        let w = width.min(self.width);
        let span = w.saturating_sub(1).max(1) as f32;
        let mix = |a: u8, b: u8, t: f32| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
        for x in 0..w {
            let t = x as f32 / span;
            self.fill_rect(
                x,
                0,
                x + 1,
                bar_h,
                (mix(left.0, right.0, t), mix(left.1, right.1, t), mix(left.2, right.2, t)),
            );
        }
    }

    fn font(&mut self, non_ascii: bool, px: u32, bold: bool) -> *mut c_void {
        let px = px.max(8);
        let cjk_face = self.cjk_face;
        *self.fonts.entry((non_ascii, px, bold)).or_insert_with(|| {
            let weight = if bold { FW_BOLD } else { FW_NORMAL };
            let wide_buf;
            let ptr = if non_ascii {
                wide_buf = cjk_face.encode_utf16().chain([0]).collect::<Vec<u16>>();
                wide_buf.as_ptr()
            } else {
                probe_mono_face().as_ptr()
            };
            // SAFETY: created HFONT owned by Canvas and freed in Drop.
            unsafe {
                CreateFontW(
                    -(px as i32),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    0,
                    0,
                    ANTIALIASED_QUALITY,
                    0,
                    ptr,
                )
            }
        })
    }

    fn text_width(&mut self, text: &str, px: u32, bold: bool) -> i32 {
        if text.is_empty() {
            return 0;
        }
        let non_ascii = !text.is_ascii();
        let font = self.font(non_ascii, px, bold);
        with_text_utf16(text, |utf16| {
            let mut size = GdiSize { cx: 0, cy: 0 };
            // SAFETY: valid DC, selected font, NUL-terminated UTF-16 string.
            unsafe {
                if !font.is_null() {
                    SelectObject(self.dc, font);
                }
                GetTextExtentPoint32W(self.dc, utf16.as_ptr(), (utf16.len() - 1) as i32, &mut size);
            }
            size.cx
        })
    }

    fn fitted<'a>(&mut self, text: &'a str, px: u32, bold: bool, room: i32) -> &'a str {
        if text.is_empty() || room <= 0 {
            return "";
        }
        let non_ascii = !text.is_ascii();
        let font = self.font(non_ascii, px, bold);
        let fit = with_text_utf16(text, |utf16| {
            let mut fit = 0;
            let mut size = GdiSize { cx: 0, cy: 0 };
            // SAFETY: valid DC, selected font, NUL-terminated UTF-16 string.
            unsafe {
                if !font.is_null() {
                    SelectObject(self.dc, font);
                }
                GetTextExtentExPointW(
                    self.dc,
                    utf16.as_ptr(),
                    (utf16.len() - 1) as i32,
                    room,
                    &mut fit,
                    std::ptr::null_mut(),
                    &mut size,
                );
            }
            fit.max(0) as usize
        });
        let mut left = fit;
        let end = text
            .char_indices()
            .find_map(|(at, c)| {
                let units = c.len_utf16();
                if units > left {
                    return Some(at);
                }
                left -= units;
                None
            })
            .unwrap_or(text.len());
        &text[..end]
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, x: i32, y: i32, text: &str, px: u32, bold: bool, color: Rgb, shadow: i32) {
        self.text_from(x, y, text, px, bold, color, shadow, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn text_right(&mut self, right: i32, y: i32, text: &str, px: u32, bold: bool, color: Rgb, shadow: i32) {
        self.text_from(right, y, text, px, bold, color, shadow, true);
    }

    #[allow(clippy::too_many_arguments)]
    fn text_from(&mut self, x: i32, y: i32, text: &str, px: u32, bold: bool, color: Rgb, shadow: i32, from_right: bool) {
        if text.is_empty() {
            return;
        }
        let non_ascii = !text.is_ascii();
        let font = self.font(non_ascii, px, bold);
        with_text_utf16(text, |utf16| {
            let count = (utf16.len() - 1) as i32;
            // SAFETY: valid DC, selected font, valid UTF-16 buffer.
            unsafe {
                if !font.is_null() {
                    SelectObject(self.dc, font);
                }
                let draw_x = if from_right {
                    let mut size = GdiSize { cx: 0, cy: 0 };
                    GetTextExtentPoint32W(self.dc, utf16.as_ptr(), count, &mut size);
                    x - size.cx
                } else {
                    x
                };
                if shadow > 0 {
                    SetTextColor(self.dc, colorref(SHADOW));
                    TextOutW(self.dc, draw_x + shadow, y + shadow, utf16.as_ptr(), count);
                }
                SetTextColor(self.dc, colorref(color));
                TextOutW(self.dc, draw_x, y, utf16.as_ptr(), count);
            }
        });
    }

    /// Converts DIB BGRA into RGBA; GDI sets touched glyph alpha bytes to 0, which become opaque (255).
    fn finish(mut self) -> Vec<[u8; 4]> {
        self.pixels_mut()
            .chunks_exact(4)
            .map(|p| [p[2], p[1], p[0], if p[3] == 0 { 255 } else { p[3] }])
            .collect()
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: deselects and deletes owned GDI objects.
        unsafe {
            SelectObject(self.dc, self.old);
            for &f in self.fonts.values() {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn darner_perf_panel_renders_larp_rows_with_top_gradient() {
        let bars = (0..120)
            .map(|i| if i % 15 == 0 { (220, Tone::Fixed) } else { (120, Tone::Value) })
            .collect();
        let panel = Panel {
            columns: 30,
            rows: vec![
                Row {
                    band: Band::Head,
                    spans: vec![
                        Span { column: 0, text: "60".into(), tone: Tone::Heading },
                        Span { column: 5, text: "(120)".into(), tone: Tone::Rgb([132, 204, 148]) },
                        Span { column: 11, text: "fps".into(), tone: Tone::Dim },
                        Span { column: 23, text: "16.7 ms".into(), tone: Tone::Value },
                    ],
                },
                Row {
                    band: Band::Bars(bars),
                    spans: Vec::new(),
                },
                Row {
                    band: Band::Plain,
                    spans: vec![
                        Span { column: 0, text: "1% low".into(), tone: Tone::Dim },
                        Span { column: 20, text: " 50 fps   20.0 ms".into(), tone: Tone::Value },
                    ],
                },
                Row {
                    band: Band::Plain,
                    spans: vec![
                        Span { column: 0, text: "VRAM".into(), tone: Tone::Dim },
                        Span { column: 17, text: "7.0 / 10.0 / 12.0 GB".into(), tone: Tone::Value },
                    ],
                },
                Row {
                    band: Band::Meter {
                        parts: vec![(22000, [255, 146, 72]), (11000, [86, 156, 255])],
                        mark: Some(55000),
                        thick: 4,
                    },
                    spans: Vec::new(),
                },
                Row {
                    band: Band::Plain,
                    spans: vec![
                        Span { column: 0, text: "Textures".into(), tone: Tone::Rgb([255, 146, 72]) },
                        Span { column: 28, text: "4.0 GB".into(), tone: Tone::Text },
                    ],
                },
                Row {
                    band: Band::Meter { parts: vec![(22000, [255, 146, 72])], mark: None, thick: 2 },
                    spans: Vec::new(),
                },
            ],
        };
        let (w, h, pixels) = paint(&panel, 1920, 1080).expect("panel paints on 1080p");
        assert!(w > 250 && h > 120);
        assert_eq!(pixels.len(), (w * h) as usize);
        assert_eq!(pixels[0], [PINK.0, PINK.1, PINK.2, 255]);
        assert_eq!(pixels[(w - 1) as usize], [CYAN.0, CYAN.1, CYAN.2, 255]);
    }
}
