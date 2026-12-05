//! The menu's Controls page: the mouse and keyboard actions (`gameinput::mouse::ACTIONS`)
//! and their keys, listed and changed there. Enter on an
//! action waits for the next key or mouse button and gives the action that one alone;
//! Insert adds one to its keys; Delete puts back its default. Each change is written to
//! `controls.ini` at once and used from the next poll. Keys are read for a change from the
//! keyboard's state (`GetAsyncKeyState`), so any key and the mouse's buttons can be taken.

use larp_gpu::overlay::{Band, Row, Span, Tone};

use crate::modules::gameinput::mouse::{self, ACTIONS};

/// A change waiting for its key.
pub(super) struct Capture {
    action: usize,
    /// Add the key to the action's (else it replaces them).
    add: bool,
    /// Keys down when the wait began or since, not yet let go: not taken.
    down: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Controls {
    pub(super) capture: Option<Capture>,
    /// Enter was pressed once on the reset line: the next Enter there resets every key.
    reset_armed: bool,
    /// Insert and Delete as they were at the last poll.
    insert_held: bool,
    delete_held: bool,
}

/// The page's lines: resetting every key, then every action.
pub(super) fn lines() -> usize {
    ACTIONS.len() + FIRST_ACTION
}

/// The lines before the actions: resetting every key.
pub(super) const FIRST_ACTION: usize = 1;
const RESET_LINE: usize = 0;

/// The action on line `cursor`, if one is.
fn action_at(cursor: usize) -> Option<usize> {
    cursor.checked_sub(FIRST_ACTION).filter(|&a| a < ACTIONS.len())
}

fn text(key: &str, english: &'static str) -> &'static str {
    larp_core::i18n::lookup(key).unwrap_or(english)
}

/// Whether `vk` can be bound: the keys a keyboard has and the mouse's buttons, not the
/// menu's own F9 and F10, the Windows keys, nor the generic Shift, Ctrl and Alt (their left
/// and right keys are read and taken as them).
fn bindable(vk: u8) -> bool {
    matches!(vk,
        0x01 | 0x02 | 0x04 | 0x05 | 0x06 | 0x08 | 0x09 | 0x0D | 0x14 | 0x1B
        | 0x20..=0x2E | 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0x70..=0x77 | 0x7A | 0x7B
        | 0xA0..=0xA5 | 0xBA..=0xC0 | 0xDB..=0xDE)
}

/// Left and right Shift, Ctrl and Alt as the one key: either works.
fn either_side(vk: u8) -> u8 {
    match vk {
        0xA0 | 0xA1 => 0x10,
        0xA2 | 0xA3 => 0x11,
        0xA4 | 0xA5 => 0x12,
        v => v,
    }
}

#[cfg(windows)]
fn down_now() -> Vec<u8> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let mut down: Vec<u8> = (1u8..=0xFE)
        .filter(|&vk| bindable(vk))
        // SAFETY: a plain query of the keyboard's state.
        .filter(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0)
        .map(either_side)
        .collect();
    down.dedup();
    down
}

#[cfg(not(windows))]
fn down_now() -> Vec<u8> {
    Vec::new()
}

#[cfg(windows)]
fn key_down(vk: u8) -> bool {
    // SAFETY: a plain query of the keyboard's state.
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(i32::from(vk)) < 0 }
}

#[cfg(not(windows))]
fn key_down(_: u8) -> bool {
    false
}

fn start(c: &mut Controls, action: usize, add: bool) {
    c.capture = Some(Capture { action, add, down: down_now() });
}

/// What the page did with a poll.
pub(super) enum Poll {
    /// Nothing: the menu's own actions go on.
    Pass,
    /// Waiting for a key: the menu does nothing else.
    Hold,
    /// Something changed: the panel is drawn again, with this note.
    Show(Option<String>),
}

/// The page's share of a poll while it shows, before the menu's own actions: a key taken
/// for a change, or Insert or Delete. `back` is whether the menu's back was pressed (a
/// pad's B cancels a change).
pub(super) fn poll(c: &mut Controls, cursor: usize, back: bool) -> Poll {
    let cancelled = || Poll::Show(Some(text("controls.note.cancelled", "Not changed.").to_owned()));
    if let Some(cap) = c.capture.as_mut() {
        let now = down_now();
        let new = now.iter().copied().find(|k| !cap.down.contains(k));
        cap.down = now;
        let action = cap.action;
        let Some(key) = new else {
            if back {
                c.capture = None;
                return cancelled();
            }
            return Poll::Hold;
        };
        let add = cap.add;
        c.capture = None;
        if key == 0x1B && ACTIONS[action].name != "Menu" {
            return cancelled();
        }
        let mut keys = if add { mouse::action_keys()[action].clone() } else { Vec::new() };
        if !keys.contains(&key) {
            keys.push(key);
        }
        return Poll::Show(Some(write(action, Some(&keys))));
    }
    if cursor != RESET_LINE {
        c.reset_armed = false;
    }
    let (insert, delete) = (key_down(0x2D), key_down(0x2E));
    let (insert_pressed, delete_pressed) = (insert && !c.insert_held, delete && !c.delete_held);
    (c.insert_held, c.delete_held) = (insert, delete);
    let Some(action) = action_at(cursor) else {
        return Poll::Pass;
    };
    if insert_pressed {
        start(c, action, true);
        return Poll::Show(None);
    }
    if delete_pressed {
        return Poll::Show(Some(write(action, None)));
    }
    Poll::Pass
}

/// The menu's confirm on line `cursor`: the re-centring changes, or a change of the action
/// begins. `Some(note)` when it changed something saved.
pub(super) fn confirm(c: &mut Controls, cursor: usize) -> Option<String> {
    if cursor == RESET_LINE {
        if !c.reset_armed {
            c.reset_armed = true;
            return Some(text("controls.reset.again", "Press Enter again to put every key back to its default.").to_owned());
        }
        c.reset_armed = false;
        return Some(match mouse::reset_all_actions() {
            Ok(path) => {
                println!("controls       menu: every key reset to its default; written to {}", path.display());
                format!("{}   (saved to {})", text("controls.reset.done", "Every key is back to its default."), path.display())
            }
            Err(e) => format!("{}: {e}", text("controls.reset.failed", "Not reset")),
        });
    }
    c.reset_armed = false;
    if let Some(action) = action_at(cursor) {
        start(c, action, false);
    }
    None
}

fn keys_text(keys: &[u8]) -> String {
    if keys.is_empty() {
        return text("controls.none", "(none)").to_owned();
    }
    keys.iter().map(|&k| mouse::vk_label(k)).collect::<Vec<_>>().join("  /  ")
}

fn write(action: usize, keys: Option<&[u8]>) -> String {
    let a = &ACTIONS[action];
    match mouse::set_action_keys(action, keys) {
        Ok(path) => {
            let now = keys_text(&mouse::action_keys()[action]);
            println!("controls       menu: {} = {now}; written to {}", a.name, path.display());
            format!("{}: {now}   (saved to {})", a.label, path.display())
        }
        Err(e) => format!("{}: not changed, {e}", a.label),
    }
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span { column, text: text.into(), tone }
}

fn row(band: Band, spans: Vec<Span>) -> Row {
    Row { band, spans }
}

const LABEL_AT: u16 = 2;
const KEYS_AT: u16 = 30;

/// The page's rows between the tabs and the hints: `cursor` the line picked, `top` the first
/// action shown in the list, `visible` the lines the list shows.
pub(super) fn rows(c: &Controls, cursor: usize, top: usize, visible: usize, note: Option<&str>) -> Vec<Row> {
    let keys = mouse::action_keys();
    let mut rows = Vec::new();
    let file = mouse::controls_file().map_or_else(String::new, |p| p.display().to_string());
    rows.push(row(
        Band::Plain,
        vec![
            span(1, text("controls.about", "Mouse and keyboard. Changes are saved at once; key prompts follow at the next start."), Tone::Dim),
        ],
    ));
    rows.push(row(Band::Rule, Vec::new()));
    let on_reset = cursor == RESET_LINE;
    rows.push(row(
        if on_reset { Band::Selected } else { Band::Plain },
        vec![
            span(LABEL_AT, text("controls.reset", "Reset all keys to default"), if on_reset { Tone::Heading } else { Tone::Text }),
            span(
                KEYS_AT,
                if c.reset_armed { text("controls.reset.armed", "Enter again to reset") } else { "" },
                Tone::Later,
            ),
        ],
    ));
    let waiting = c.capture.as_ref().map(|cap| cap.action);
    let waiting_text = |_action: usize| {
        let add = c.capture.as_ref().is_some_and(|cap| cap.add);
        if add {
            format!("{}  ({})", text("controls.press_add", "press a key or mouse button to add"), text("controls.esc", "Esc cancels"))
        } else {
            format!("{}  ({})", text("controls.press", "press a key or mouse button"), text("controls.esc", "Esc cancels"))
        }
    };
    let shown = visible.saturating_sub(FIRST_ACTION);
    for slot in 0..shown {
        let Some(action) = ACTIONS.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let i = top + slot;
        let selected = cursor == i + FIRST_ACTION;
        let (value, tone) = if waiting == Some(i) {
            (waiting_text(i), Tone::Later)
        } else {
            let tone = if keys[i].as_slice() == action.default { Tone::Value } else { Tone::Now };
            (keys_text(&keys[i]), tone)
        };
        rows.push(row(
            if selected { Band::Selected } else { Band::Plain },
            vec![
                span(LABEL_AT, action.label, if selected { Tone::Heading } else { Tone::Text }),
                span(KEYS_AT, value, tone),
            ],
        ));
    }
    rows.push(row(Band::Rule, Vec::new()));
    let about = match action_at(cursor) {
        Some(a) => {
            let a = &ACTIONS[a];
            format!("{}  {}: {}", a.about, text("controls.default", "Default"), keys_text(a.default))
        }
        None if cursor == RESET_LINE => text(
            "controls.reset.about",
            "Every action's keys back to the defaults (the GTA 6 Default-scheme layout). Enter, then Enter again.",
        )
        .to_owned(),
        None => String::new(),
    };
    rows.push(row(Band::Plain, vec![span(1, about, Tone::Text)]));
    rows.push(row(Band::Plain, vec![span(1, format!("{}: {file}", text("controls.file", "File")), Tone::Dim)]));
    rows.push(row(Band::Plain, vec![span(1, note.unwrap_or(""), Tone::Later)]));
    rows
}

pub(super) fn hints(c: &Controls) -> &'static str {
    if c.capture.is_some() {
        text("controls.hints.wait", "Press the key or mouse button   Esc / B cancels")
    } else {
        text("controls.hints", "Up/Down pick   Enter change   Ins add a key   Del default   Left/Right page   F10 hide")
    }
}
