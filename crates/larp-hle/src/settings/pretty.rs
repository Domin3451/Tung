//! The settings menu's pretty look, the default: a floating window in the
//! middle of the picture (not over all of it), dark glass with an accent,
//! the sections as tabs along its top and the section's rows under them.
//!
//! How it is driven:
//! - Up and Down move between the rows; Up on the first row goes to the
//!   section tabs, where Left and Right switch the section and Down (or
//!   Enter) goes back into the rows.
//! - Left and Right change the row's value at once, and it is saved at once
//!   (no Enter needed): to the settings file, the menu's own file or
//!   `controls.ini`, as the row's option is kept.
//! - Q / E, Tab, Page Up / Page Down and the shoulders switch the section
//!   from anywhere; Space (X) puts the row back to its default, F (Y) the
//!   whole section, asked first; Esc (B) closes.
//! - Enter does what a row does on its own: rebinds a key, restarts the
//!   game (pressed twice), applies a preset (pressed twice).
//!
//! The rows, values and what changing them does are the menu's
//! (`super::menu`, `super::look`, `super::extra`); this file lays them out
//! and paints them, with the new look's canvas (GDI), into a picture the
//! size of the window only, which the overlay blends over the middle of the
//! game (`larp_gpu::overlay::show_painted`).

use std::sync::Arc;

use larp_game::settings::{Page, When};

use crate::modules::gameinput::mouse;

use super::State;
use super::look::{self, Canvas, Font, Item, Rgb, mix_rgb, t};
use super::menu::{
    self, BACK, CONFIRM, ControlRow, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, UP,
};

/// Where the cursor is in the pretty look.
#[derive(Default)]
pub(super) struct Place {
    tab: usize,
    /// Per tab: the row picked.
    row: Vec<usize>,
    /// The cursor is on the section tabs, not on a row.
    on_tabs: bool,
    /// Asking whether to put the section back to its defaults.
    ask_reset: bool,
    /// Enter was pressed once on a row that asks for it twice.
    armed: bool,
    /// F5 was pressed once: the next F5 restarts the game.
    f5_armed: bool,
    /// The preset the controls' preset row offers (1 GTA, 2 FPS).
    preset: usize,
    /// The menu's note is a "saved" confirmation (shown in green).
    saved: bool,
    /// Searching: the text typed so far, and the section and rows to go back to.
    search: Option<String>,
    before_search: (usize, Vec<usize>),
    /// The keyboard keys held at the last poll (typing reacts to new presses).
    keys_held: Vec<u8>,
}

impl Place {
    /// Forgets the keys held (the menu was closed).
    pub(super) fn reset_keys(&mut self) {
        self.keys_held.clear();
    }
}

/// The menu was closed: nothing is left half asked.
pub(super) fn closed(s: &mut State) {
    end_search(s);
    let p = &mut s.menu.pretty;
    p.ask_reset = false;
    p.armed = false;
    p.saved = false;
}

/// A row of the pretty look: one of the new look's, or a live control.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    Item(Item),
    Ctl(ControlRow),
}

struct Sec {
    title: &'static str,
    rows: Vec<Row>,
}

struct PTab {
    name: &'static str,
    sections: Vec<Sec>,
}

/// The sections, fewer than the new look's tabs: its tabs merged into
/// Display, Graphics, Controls and System, and every untested option in one
/// Untested tab (its old tabs as sections there).
fn tabs(s: &State) -> Vec<PTab> {
    match &s.menu.pretty.search {
        Some(q) => vec![results(s, q)],
        None => all_tabs(s),
    }
}

/// Text made plain for searching: lower case, Polish and other accents off.
fn plain(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'ą' | 'á' | 'à' | 'â' | 'ä' | 'ã' => 'a',
            'ć' | 'ç' => 'c',
            'ę' | 'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'ı' => 'i',
            'ł' => 'l',
            'ń' | 'ñ' => 'n',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ś' | 'ş' => 's',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ź' | 'ż' => 'z',
            'ğ' => 'g',
            c => c,
        })
        .collect()
}

/// Every row whose name (or its section's or tab's) holds every word typed.
fn results(s: &State, q: &str) -> PTab {
    let words: Vec<String> = plain(q).split_whitespace().map(str::to_owned).collect();
    let mut rows: Vec<Row> = Vec::new();
    if !words.is_empty() {
        for tab in all_tabs(s) {
            for sec in &tab.sections {
                for &row in &sec.rows {
                    let i = info(s, row);
                    let hay = plain(&format!(
                        "{} {} {} {}",
                        i.label,
                        i.value,
                        t(sec.title),
                        t(tab.name)
                    ));
                    if words.iter().all(|w| hay.contains(w.as_str())) && !rows.contains(&row) {
                        rows.push(row);
                    }
                }
            }
        }
    }
    let sections = if rows.is_empty() {
        Vec::new()
    } else {
        vec![Sec {
            title: "pretty.section.results",
            rows,
        }]
    };
    PTab {
        name: "pretty.tab.results",
        sections,
    }
}

/// Searching starts: the section and rows are kept to go back to.
fn begin_search(s: &mut State) {
    let p = &mut s.menu.pretty;
    if p.search.is_none() {
        p.before_search = (p.tab, p.row.clone());
        p.search = Some(String::new());
        p.tab = 0;
        p.row = vec![0];
        p.on_tabs = false;
    }
}

/// Searching ends: back to the section before.
fn end_search(s: &mut State) {
    let p = &mut s.menu.pretty;
    if p.search.take().is_some() {
        let (tab, rows) = std::mem::take(&mut p.before_search);
        p.tab = tab;
        p.row = rows;
        p.on_tabs = false;
    }
}

/// The keyboard's share while the pretty menu is open: `/` starts a search;
/// while searching, letters, digits and space type, Backspace deletes and
/// Esc ends it. True if the keys were taken (the menu's actions are not run).
pub(super) fn typing(s: &mut State, raw_vks: &[u8]) -> bool {
    let new: Vec<u8> = raw_vks
        .iter()
        .copied()
        .filter(|vk| !s.menu.pretty.keys_held.contains(vk))
        .collect();
    s.menu.pretty.keys_held = raw_vks.to_vec();
    // F5 restarts the game (pressed twice).
    if !new.is_empty() {
        if new.contains(&0x74) {
            if !s.menu.pretty.f5_armed {
                s.menu.pretty.f5_armed = true;
                s.menu.pretty.saved = false;
                s.menu.note = Some(t("pretty.restart.again").to_owned());
            } else {
                s.menu.pretty.f5_armed = false;
                if !super::extra::restart() {
                    s.menu.note = Some(t("look.restart.failed").to_owned());
                }
            }
            return true;
        }
        s.menu.pretty.f5_armed = false;
    }
    if new.is_empty() {
        return s.menu.pretty.search.is_some() && raw_vks.iter().any(|&vk| is_typed(vk));
    }
    if s.menu.pretty.search.is_none() {
        if new.iter().any(|&vk| vk == 0xBF || vk == 0x6F) {
            begin_search(s);
            s.menu.note = None;
            return true;
        }
        return false;
    }
    let mut took = false;
    for vk in new {
        match vk {
            0x1B => {
                end_search(s);
                return true;
            }
            0x08 => {
                if let Some(q) = s.menu.pretty.search.as_mut() {
                    q.pop();
                }
                took = true;
            }
            vk if is_typed(vk) => {
                let c = match vk {
                    0x20 => ' ',
                    0x60..=0x69 => char::from(b'0' + (vk - 0x60)),
                    v => char::from(v).to_ascii_lowercase(),
                };
                if let Some(q) = s.menu.pretty.search.as_mut()
                    && q.chars().count() < 32
                {
                    q.push(c);
                }
                took = true;
            }
            _ => {}
        }
    }
    if took {
        let p = &mut s.menu.pretty;
        p.tab = 0;
        p.row = vec![0];
        p.on_tabs = false;
    }
    took
}

/// A key that types while searching.
fn is_typed(vk: u8) -> bool {
    matches!(vk, 0x20 | 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x69)
}

fn all_tabs(s: &State) -> Vec<PTab> {
    const GROUPS: [(&str, &[&str]); 4] = [
        ("look.tab.display", &["look.tab.display"]),
        (
            "pretty.tab.graphics",
            &["look.tab.upscaling", "look.tab.frames"],
        ),
        ("look.tab.controls", &[]),
        ("pretty.tab.system", &["look.tab.hud", "look.tab.memory"]),
    ];
    let mut groups: Vec<PTab> = GROUPS
        .iter()
        .map(|(name, _)| PTab {
            name,
            sections: Vec::new(),
        })
        .collect();
    let mut untested = PTab {
        name: "pretty.tab.untested",
        sections: Vec::new(),
    };
    let mut menu_section = None;
    for tab in look::tabs(s) {
        let is_untested = tab
            .sections
            .iter()
            .all(|sec| sec.title == "look.section.untested");
        let into = GROUPS.iter().position(|(_, from)| from.contains(&tab.name));
        for sec in tab.sections {
            let title = if is_untested { tab.name } else { sec.title };
            let rows: Vec<Row> = sec.items.into_iter().map(Row::Item).collect();
            // The menu's own rows go to System.
            if sec.title == "look.section.menu" {
                menu_section = Some(Sec { title, rows });
                continue;
            }
            let target = if is_untested {
                &mut untested
            } else {
                match into {
                    Some(g) => &mut groups[g],
                    None => &mut groups[0],
                }
            };
            // Two sections of one title (Output twice in Display): one section.
            match target.sections.iter_mut().find(|x| x.title == title) {
                Some(x) => x.rows.extend(rows),
                None => target.sections.push(Sec { title, rows }),
            }
        }
    }
    groups[2] = controls_tab(s);
    groups[2].name = "look.tab.controls";
    if let Some(m) = menu_section {
        groups[3].sections.push(m);
    }
    groups.push(untested);
    groups.retain(|t| !t.sections.is_empty());
    groups
}

fn controls_tab(s: &State) -> PTab {
    let opt = |key: &str| {
        s.opts
            .iter()
            .position(|o| o.def.key == key && o.def.page == Page::Picture)
            .map(|o| Row::Item(Item::Opt(o)))
    };
    let start = |key: &str| super::extra::start(key).map(|i| Row::Item(Item::Start(i)));
    let mut binds: Vec<Row> = (0..mouse::CONTROLS.len())
        .map(|i| Row::Ctl(ControlRow::Bind(i)))
        .collect();
    binds.push(Row::Ctl(ControlRow::ResetDefaults));
    let sections = vec![
        Sec {
            title: "look.section.mouse",
            rows: vec![
                Row::Ctl(ControlRow::Enabled),
                Row::Ctl(ControlRow::Sensitivity),
                Row::Ctl(ControlRow::InvertY),
                Row::Ctl(ControlRow::WheelInvert),
            ],
        },
        Sec {
            title: "look.section.camera",
            rows: opt("first_person")
                .into_iter()
                .chain([Row::Ctl(ControlRow::VehicleAutoCenter)])
                .collect(),
        },
        Sec {
            title: "look.section.pad",
            rows: start("prompts")
                .into_iter()
                .chain(start("ds_triggers"))
                .collect(),
        },
        Sec {
            title: "pretty.section.bindings",
            rows: binds,
        },
    ];
    PTab {
        name: "look.tab.controls",
        sections: sections
            .into_iter()
            .filter(|s| !s.rows.is_empty())
            .collect(),
    }
}

fn rows(tab: &PTab) -> Vec<Row> {
    tab.sections
        .iter()
        .flat_map(|s| s.rows.iter().copied())
        .collect()
}

/// When a row's change takes effect.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Effect {
    Now,
    Restart,
    /// Fixed by the environment or the command line.
    Fixed,
    /// Not a value: Enter does something.
    Action,
}

/// What a row shows.
#[derive(Clone, Debug)]
struct Info {
    label: String,
    value: String,
    values: Vec<String>,
    /// The value's place in `values`.
    at: Option<usize>,
    /// Off or on: drawn as a switch.
    switch: Option<bool>,
    dim: bool,
    /// Chosen, but this run still has the value before (takes effect at the next start).
    pending: bool,
    about: String,
    effect: Effect,
    /// More lines for the help panel.
    extra: Vec<String>,
}

impl Info {
    fn new(
        label: impl Into<String>,
        about: impl Into<String>,
        values: Vec<String>,
        at: usize,
        effect: Effect,
    ) -> Info {
        let at = at.min(values.len().saturating_sub(1));
        Info {
            label: label.into(),
            value: values.get(at).cloned().unwrap_or_default(),
            at: (!values.is_empty()).then_some(at),
            values,
            switch: None,
            dim: false,
            pending: false,
            about: about.into(),
            effect,
            extra: Vec::new(),
        }
    }
}

/// A live control's label, translated where the language has it.
fn ctl_label(row: ControlRow, english: &'static str) -> String {
    let key = match row {
        ControlRow::Enabled => "pretty.ctl.enabled",
        ControlRow::Sensitivity => "pretty.ctl.sensitivity",
        ControlRow::InvertY => "pretty.ctl.invert_y",
        ControlRow::WheelInvert => "pretty.ctl.wheel_invert",
        ControlRow::VehicleAutoCenter => "pretty.ctl.vehicle_auto_center",
        ControlRow::ResetDefaults => "pretty.ctl.preset",
        ControlRow::Bind(_) => return english.to_owned(),
    };
    larp_core::i18n::lookup(&format!("{key}.label"))
        .unwrap_or(english)
        .to_owned()
}

fn ctl_about(row: ControlRow, english: &'static str) -> String {
    let key = match row {
        ControlRow::Enabled => "pretty.ctl.enabled",
        ControlRow::Sensitivity => "pretty.ctl.sensitivity",
        ControlRow::InvertY => "pretty.ctl.invert_y",
        ControlRow::WheelInvert => "pretty.ctl.wheel_invert",
        ControlRow::VehicleAutoCenter => "pretty.ctl.vehicle_auto_center",
        ControlRow::ResetDefaults => "pretty.ctl.preset",
        ControlRow::Bind(_) => return english.to_owned(),
    };
    larp_core::i18n::lookup(&format!("{key}.about"))
        .unwrap_or(english)
        .to_owned()
}

fn on_off(on: bool) -> String {
    t(if on {
        "menu.choice.on"
    } else {
        "menu.choice.off"
    })
    .to_owned()
}

fn preset_name(i: usize) -> String {
    t(if i == 2 {
        "pretty.preset.fps"
    } else {
        "pretty.preset.gta"
    })
    .to_owned()
}

fn info(s: &State, row: Row) -> Info {
    match row {
        Row::Item(Item::Opt(o)) => {
            let opt = &s.opts[o];
            let label = menu::setting_label(opt.def).to_owned();
            let about = menu::setting_about(opt.def).to_owned();
            if let Some((text, _)) = &opt.env {
                let mut i = Info::new(label, about, vec![text.clone()], 0, Effect::Fixed);
                i.dim = true;
                if let Some(var) = opt.def.env {
                    i.extra
                        .push(larp_core::i18n::format("menu.effect.env", &[&var, text]));
                }
                return i;
            }
            let values: Vec<String> = std::iter::once(None)
                .chain((0..opt.def.choices.len()).map(Some))
                .map(|p| look::with_size(s, opt, p, opt.display_text(p)))
                .collect();
            let when = opt.when(s.live);
            let effect = if matches!(when, When::Now | When::Reset) {
                Effect::Now
            } else {
                Effect::Restart
            };
            let mut i = Info::new(label, about, values, menu::index(opt.wanted), effect);
            let texts: Vec<&str> = opt.def.choices.iter().map(|c| c.text).collect();
            if let Some(k) = opt.wanted
                && texts == ["off", "on"]
            {
                i.switch = Some(k == 1);
            }
            i.dim = look::unused(s, opt);
            i.pending = opt.wanted != opt.running && effect == Effect::Restart;
            let status = if i.pending {
                larp_core::i18n::format("menu.status.this_run", &[&opt.display_text(opt.running)])
            } else {
                super::ours_status(opt.def.target)
            };
            if !status.is_empty() {
                i.extra.push(status);
            }
            if s.manager.is_none() && opt.def.target.in_block() {
                i.extra.push(t("menu.status.no_hooks").to_owned());
            }
            i
        }
        Row::Item(Item::Style) => {
            let values = menu::STYLES
                .iter()
                .map(|&st| menu::style_name(st).to_owned())
                .collect();
            Info::new(
                t("look.menu_style.label"),
                t("look.menu_style.about"),
                values,
                menu::style_index(s),
                Effect::Now,
            )
        }
        Row::Item(Item::Console) => {
            let chosen = menu::series_s(s);
            let running = crate::console::current() == crate::console::Console::SeriesS;
            let values = vec![
                look::console_name(false).to_owned(),
                look::console_name(true).to_owned(),
            ];
            let fixed = menu::console_fixed();
            let mut i = Info::new(
                t("look.console.label"),
                t("look.console.about"),
                values,
                usize::from(chosen),
                if fixed {
                    Effect::Fixed
                } else {
                    Effect::Restart
                },
            );
            i.dim = fixed;
            i.pending = !fixed && chosen != running;
            if fixed {
                i.extra.push(t("look.console.cli").to_owned());
            }
            i.extra.push(larp_core::i18n::format(
                "menu.status.this_run",
                &[&look::console_name(running)],
            ));
            i
        }
        Row::Item(Item::See) => {
            let values = menu::SEES.iter().map(|v| format!("{v} %")).collect();
            let at = menu::SEES
                .iter()
                .position(|&v| v == menu::see(s))
                .unwrap_or(0);
            Info::new(
                t("look.see.label"),
                t("look.see.about"),
                values,
                at,
                Effect::Now,
            )
        }
        Row::Item(Item::Text) => {
            let values = look::TEXTS.iter().map(|x| t(x.1).to_owned()).collect();
            let at = look::TEXTS
                .iter()
                .position(|x| x.0 == look::text_size(s).0)
                .unwrap_or(0);
            Info::new(
                t("look.text.label"),
                t("look.text.about"),
                values,
                at,
                Effect::Now,
            )
        }
        Row::Item(Item::Heap) => {
            let read = super::extra::heap();
            let asked = super::extra::asked();
            let shown = asked.or(read.flatten());
            let values = super::extra::HEAPS
                .iter()
                .map(|&mb| look::heap_name(Some(mb)))
                .collect();
            let at = super::extra::HEAPS
                .iter()
                .position(|&mb| Some(mb) == shown)
                .unwrap_or(0);
            let mut i = Info::new(
                t("look.heap.label"),
                t("look.heap.about"),
                values,
                at,
                Effect::Action,
            );
            if shown.is_none() {
                i.value = if read.is_none() {
                    t("look.heap.unknown").to_owned()
                } else {
                    look::heap_name(None)
                };
                i.at = None;
            }
            i.dim = read.is_none();
            i.pending = asked.is_some_and(|a| Some(Some(a)) != read);
            i.extra.push(t("pretty.heap.enter").to_owned());
            i.extra.push(t("look.heap.admin").to_owned());
            i
        }
        Row::Item(Item::Start(k)) => {
            let o = &super::extra::STARTS[k];
            let at = super::extra::current(s, k);
            let fixed = super::extra::fixed(k);
            let values: Vec<String> = o
                .values
                .iter()
                .map(|v| super::extra::name(v.1).to_owned())
                .collect();
            let effect = if fixed {
                Effect::Fixed
            } else if super::extra::at_once(k) {
                Effect::Now
            } else {
                Effect::Restart
            };
            let mut i = Info::new(
                t(&format!("look.start.{}.label", o.key)),
                t(&format!("look.start.{}.about", o.key)),
                values,
                at,
                effect,
            );
            if o.values.len() == 2 && o.values.iter().all(|v| v.1.starts_with("menu.choice.o")) {
                i.switch = Some(o.values[at].0 == "1");
            }
            i.dim = fixed;
            if fixed {
                i.extra.push(larp_core::i18n::format(
                    "look.start.fixed_by",
                    &[&o.first.unwrap_or("")],
                ));
            }
            if o.key == "ray_tracing" {
                let off_now = std::env::var("LARP_RAY_TRACING").is_ok_and(|v| v.trim() == "0");
                i.pending = !fixed && (o.values[at].0 == "0") != off_now;
            }
            i
        }
        Row::Item(Item::Restart) => {
            let mut i = Info::new(
                t("look.restart.label"),
                t("look.restart.about"),
                vec![t("look.restart.value").to_owned()],
                0,
                Effect::Action,
            );
            i.values.clear();
            i
        }
        Row::Ctl(c) => {
            let (label, value, tag, about) = menu::control_row_info(c);
            let effect = match tag {
                "env" => Effect::Fixed,
                "restart" => Effect::Restart,
                "rebind" | "action" => Effect::Action,
                _ => Effect::Now,
            };
            let mut i = match c {
                ControlRow::Bind(k) => {
                    let mut i = Info::new(label, about, Vec::new(), 0, effect);
                    i.value = value;
                    i.extra.push(larp_core::i18n::format(
                        "pretty.bind.default",
                        &[&mouse::CONTROLS[k].default_text],
                    ));
                    i.extra.push(t("pretty.bind.how").to_owned());
                    i
                }
                ControlRow::ResetDefaults => {
                    let p = s.menu.pretty.preset.clamp(1, 2);
                    let mut i = Info::new(
                        ctl_label(c, label),
                        ctl_about(c, about),
                        vec![preset_name(1), preset_name(2)],
                        p - 1,
                        effect,
                    );
                    i.extra.push(t("pretty.preset.how").to_owned());
                    i
                }
                _ => {
                    let n = menu::control_choice_count(c);
                    let values = (0..n)
                        .map(|k| menu::control_edit_choice_text(c, k))
                        .collect();
                    let mut i = Info::new(
                        ctl_label(c, label),
                        ctl_about(c, about),
                        values,
                        menu::control_current_edit_idx(c),
                        effect,
                    );
                    if matches!(
                        c,
                        ControlRow::Enabled | ControlRow::InvertY | ControlRow::WheelInvert
                    ) {
                        i.switch = Some(menu::control_current_edit_idx(c) == 1);
                        i.values = vec![on_off(false), on_off(true)];
                        i.value = i.values[usize::from(i.switch == Some(true))].clone();
                    }
                    i
                }
            };
            if c == ControlRow::Sensitivity {
                // The live value, which [ and ] move between the steps.
                i.value = format!("{:.2}", mouse::look_sensitivity());
            }
            i.dim = effect == Effect::Fixed;
            i
        }
    }
}

// ------------------------------------------------------------------ input

/// The index a row goes back to with Space / X.
fn default_index(row: Row) -> Option<usize> {
    match row {
        Row::Item(Item::See) => menu::SEES.iter().position(|&v| v == menu::SEE_DEFAULT),
        Row::Item(Item::Heap | Item::Restart) => None,
        Row::Item(_) => Some(0),
        Row::Ctl(ControlRow::Enabled) => Some(1),
        Row::Ctl(ControlRow::Sensitivity) => menu::SENS_STEPS
            .iter()
            .position(|&v| (v - 1.0).abs() < 1e-3),
        Row::Ctl(ControlRow::InvertY | ControlRow::WheelInvert) => Some(0),
        Row::Ctl(ControlRow::VehicleAutoCenter) => Some(2),
        Row::Ctl(ControlRow::Bind(_) | ControlRow::ResetDefaults) => None,
    }
}

/// The row's value moved one along (`back`: one back), or to its default
/// (`reset`), and saved. True if a value changed.
/// Whether "I own the Ultimate Edition" is on (`None`: not offered, or set
/// by the environment).
fn ultimate_on(s: &State) -> Option<bool> {
    let k = super::extra::start("ultimate")?;
    if super::extra::fixed(k) {
        return None;
    }
    Some(super::extra::STARTS[k].values[super::extra::current(s, k)].0 == "1")
}

/// Turns "I own the Ultimate Edition" on (it does not turn off). True if it changed.
fn activate_ultimate(s: &mut State) -> bool {
    let Some(k) = super::extra::start("ultimate") else { return false };
    if ultimate_on(s) != Some(false) {
        return false;
    }
    super::extra::set(s, k, 1);
    s.menu.pretty.saved = true;
    s.menu.note = Some(t("pretty.ultimate.done").to_owned());
    true
}

fn step(s: &mut State, row: Row, back: bool, reset: bool) -> bool {
    // "I own the Ultimate Edition" only turns on: once on, it stays.
    if let Row::Item(Item::Start(k)) = row
        && super::extra::STARTS[k].key == "ultimate"
    {
        if ultimate_on(s) == Some(true) {
            s.menu.pretty.saved = false;
            s.menu.note = Some(t("pretty.ultimate.stays").to_owned());
            return false;
        }
        return activate_ultimate(s);
    }
    match row {
        Row::Item(Item::Restart | Item::Heap) => false,
        Row::Item(item) => {
            let Some((n, now)) = look::values_of(s, &item) else {
                s.menu.note = Some(match item {
                    Item::Opt(o) => larp_core::i18n::format(
                        "menu.note.fixed_by_env",
                        &[&s.opts[o].def.env.unwrap_or("")],
                    ),
                    Item::Console => t("look.console.cli").to_owned(),
                    _ => t("look.start.fixed").to_owned(),
                });
                return false;
            };
            let to = if reset {
                match default_index(row) {
                    Some(d) => d,
                    None => return false,
                }
            } else if back {
                (now + n - 1) % n
            } else {
                (now + 1) % n
            };
            if to == now {
                return false;
            }
            look::set_to(s, item, to);
            true
        }
        Row::Ctl(ControlRow::Bind(_)) => false,
        Row::Ctl(ControlRow::ResetDefaults) => {
            let p = &mut s.menu.pretty;
            p.preset = if p.preset.clamp(1, 2) == 1 { 2 } else { 1 };
            p.armed = false;
            false
        }
        Row::Ctl(c) => {
            if c == ControlRow::Enabled && mouse::controls_mode() == mouse::ControlsMode::Pad {
                s.menu.note = Some(t("pretty.note.pad_env").to_owned());
                return false;
            }
            let n = menu::control_choice_count(c);
            let now = menu::control_current_edit_idx(c);
            let to = if reset {
                match default_index(row) {
                    Some(d) => d,
                    None => return false,
                }
            } else if back {
                (now + n - 1) % n
            } else {
                (now + 1) % n
            };
            if to == now {
                return false;
            }
            menu::apply_control_edit(s, c, to);
            true
        }
    }
}

/// The confirmation after a change: "Saved: label → value".
fn saved_note(s: &mut State, row: Row) {
    // A note the change gave itself (refused, not written) stays.
    if s.menu
        .note
        .as_deref()
        .is_some_and(|n| n.contains("fail") || n.contains("not "))
    {
        return;
    }
    let i = info(s, row);
    let mut note = larp_core::i18n::format("pretty.note.saved", &[&i.label, &i.value]);
    if i.effect == Effect::Restart {
        note.push_str(" · ");
        note.push_str(t("pretty.note.after_restart"));
    }
    s.menu.note = Some(note);
    s.menu.pretty.saved = true;
}

/// The pretty look's share of a press: `act`, the actions pressed or repeating.
pub(super) fn act_on(s: &mut State, act: u32) {
    let tabs = tabs(s);
    let n = tabs.len();
    if n == 0 {
        return;
    }
    let armed = std::mem::take(&mut s.menu.pretty.armed);
    s.menu.pretty.saved = false;
    s.menu.note = None;
    let p = &mut s.menu.pretty;
    p.row.resize(n, 0);
    p.tab = p.tab.min(n - 1);
    let tab = p.tab;
    let list = rows(&tabs[tab]);
    if list.is_empty() {
        p.on_tabs = true;
    }
    let at = p.row[tab].min(list.len().saturating_sub(1));
    p.row[tab] = at;

    // Put the section back to its defaults? Yes or no, nothing else.
    if p.ask_reset {
        if act & CONFIRM != 0 {
            s.menu.pretty.ask_reset = false;
            for &row in &list {
                if let Row::Item(Item::Opt(o)) = row {
                    if s.opts[o].env.is_none() {
                        menu::change(s, o, None);
                    }
                } else {
                    step(s, row, false, true);
                }
            }
            s.menu.note = Some(t("pretty.note.reset_done").to_owned());
            s.menu.pretty.saved = true;
        } else if act & BACK != 0 {
            s.menu.pretty.ask_reset = false;
        }
        return;
    }

    // The sections, from anywhere.
    if act & (PREV_PAGE | NEXT_PAGE) != 0 {
        p.tab = if act & PREV_PAGE != 0 {
            (tab + n - 1) % n
        } else {
            (tab + 1) % n
        };
        return;
    }
    if act & RESET_ALL != 0 {
        p.ask_reset = true;
        return;
    }
    if p.on_tabs {
        if act & LEFT != 0 {
            p.tab = (tab + n - 1) % n;
        } else if act & RIGHT != 0 {
            p.tab = (tab + 1) % n;
        } else if act & (DOWN | CONFIRM) != 0 && !list.is_empty() {
            p.on_tabs = false;
        } else if act & BACK != 0 {
            menu::close(s);
        }
        return;
    }
    let Some(&row) = list.get(at) else { return };
    if act & UP != 0 {
        if at == 0 {
            p.on_tabs = true;
        } else {
            p.row[tab] = at - 1;
        }
    } else if act & DOWN != 0 {
        if at + 1 < list.len() {
            p.row[tab] = at + 1;
        }
    } else if act & (LEFT | RIGHT | RESET) != 0 {
        if step(s, row, act & LEFT != 0, act & RESET != 0) {
            saved_note(s, row);
        }
    } else if act & CONFIRM != 0 {
        match row {
            Row::Item(Item::Restart) => {
                if !armed {
                    s.menu.pretty.armed = true;
                    s.menu.note = Some(t("look.restart.again").to_owned());
                } else if !super::extra::restart() {
                    s.menu.note = Some(t("look.restart.failed").to_owned());
                }
            }
            Row::Item(Item::Heap) => {
                let now = super::extra::asked().or(super::extra::heap().flatten());
                let to = if now == Some(1024) { 2048 } else { 1024 };
                if !super::extra::set_heap(to) {
                    s.menu.note = Some(t("look.heap.refused").to_owned());
                }
            }
            Row::Ctl(ControlRow::Bind(k)) => menu::begin_rebind(s, k),
            Row::Ctl(ControlRow::ResetDefaults) => {
                if !armed {
                    s.menu.pretty.armed = true;
                    s.menu.note = Some(t("pretty.preset.again").to_owned());
                } else {
                    let preset = s.menu.pretty.preset.clamp(1, 2);
                    menu::apply_control_edit(s, ControlRow::ResetDefaults, preset);
                    s.menu.pretty.saved = true;
                }
            }
            _ => {
                if step(s, row, false, false) {
                    saved_note(s, row);
                }
            }
        }
    } else if act & BACK != 0 {
        menu::close(s);
    }
}

// ------------------------------------------------------------------ view

#[derive(Clone, Debug)]
enum Line {
    Heading(String),
    Row(Info),
}

/// What the picture shows, read from the state under its lock, so that the
/// painting (at the present) needs nothing of it.
#[derive(Clone, Debug)]
struct View {
    chinese: bool,
    title: String,
    subtitle: String,
    tabs: Vec<String>,
    tab: usize,
    on_tabs: bool,
    lines: Vec<Line>,
    /// The line of the row picked.
    picked: usize,
    current: Option<Info>,
    note: Option<String>,
    note_good: bool,
    pending_restart: bool,
    rebinding: bool,
    armed: bool,
    pad: bool,
    ask_reset: bool,
    see: u8,
    text: f32,
    /// The search typed, if searching.
    search: Option<String>,
    /// The "I own the Ultimate Edition" button: `Some(on)`, `None` if not offered.
    ultimate: Option<bool>,
}

fn view(s: &State) -> View {
    let chinese = larp_core::i18n::language().starts_with("zh");
    let tabs = tabs(s);
    let p = &s.menu.pretty;
    let tab = p.tab.min(tabs.len().saturating_sub(1));
    let list = tabs.get(tab).map(rows).unwrap_or_default();
    let at = p
        .row
        .get(tab)
        .copied()
        .unwrap_or(0)
        .min(list.len().saturating_sub(1));
    let mut lines = Vec::new();
    let mut picked = 0;
    let mut n = 0;
    if let Some(ptab) = tabs.get(tab) {
        for sec in &ptab.sections {
            lines.push(Line::Heading(t(sec.title).to_owned()));
            for &row in &sec.rows {
                if n == at {
                    picked = lines.len();
                }
                n += 1;
                lines.push(Line::Row(info(s, row)));
            }
        }
    }
    let pending_restart = s
        .opts
        .iter()
        .any(|o| o.wanted != o.running && matches!(o.when(s.live), When::Start(_)))
        || (!menu::console_fixed()
            && menu::series_s(s)
                != (crate::console::current() == crate::console::Console::SeriesS));
    View {
        chinese,
        title: "LARP".to_owned(),
        subtitle: t("pretty.subtitle").to_owned(),
        tabs: tabs.iter().map(|x| t(x.name).to_owned()).collect(),
        tab,
        on_tabs: p.on_tabs,
        lines,
        picked,
        current: list.get(at).map(|&r| info(s, r)),
        note: s.menu.note.clone(),
        note_good: p.saved,
        pending_restart,
        rebinding: menu::rebinding(s).is_some(),
        armed: p.armed,
        pad: s.menu.look.pad,
        ask_reset: p.ask_reset,
        see: menu::see(s),
        text: look::text_size(s).2,
        search: p.search.clone(),
        ultimate: ultimate_on(s),
    }
}

/// Shows the menu as it stands in the pretty look, from the next present on.
/// False if it cannot be (the caller shows the classic panel).
pub(super) fn show(s: &State) -> bool {
    if s.opts.is_empty() {
        return false;
    }
    let v = view(s);
    // A first painting here, small, tells whether GDI paints at all.
    if paint(&v, 320, 180).is_none() {
        return false;
    }
    larp_gpu::overlay::show_painted(Arc::new(move |w, h| paint(&v, w, h)));
    true
}

// ----------------------------------------------------------------- mouse

/// What is under a point of the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Tab(usize),
    Row(usize),
    /// A row's left or right arrow (its switch is a right one).
    Left(usize),
    Right(usize),
    /// The search box.
    Search,
    /// The Ultimate Edition button.
    Ultimate,
}

/// The places of the last painting, as shares of the window (left, top,
/// right, bottom); the later ones lie over the earlier.
static HITS: std::sync::Mutex<Vec<([f32; 4], Hit)>> = std::sync::Mutex::new(Vec::new());

/// What the mouse did over the menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mouse {
    Move,
    Click,
    /// The wheel turned: up (`true`) or down.
    Wheel(bool),
}

fn hit_at(u: f32, v: f32) -> Option<Hit> {
    let hits = HITS.lock().unwrap_or_else(|e| e.into_inner());
    hits.iter()
        .rev()
        .find(|(r, _)| u >= r[0] && u <= r[2] && v >= r[1] && v <= r[3])
        .map(|&(_, h)| h)
}

/// The mouse at `(u, v)`, shares of the window: moving picks the row under
/// it, a click picks a section, changes a value by its arrows or switch (and
/// saves it), or does what Enter does on the row picked; the wheel moves
/// the cursor. True if anything changed.
pub(super) fn mouse(s: &mut State, what: Mouse, u: f32, v: f32) -> bool {
    if s.menu.pretty.ask_reset {
        return false;
    }
    if let Mouse::Wheel(up) = what {
        // At most one step a frame's worth of time: a fast wheel does not queue repaints.
        static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(33)) {
            return false;
        }
        *last = Some(now);
        act_on(s, if up { UP } else { DOWN });
        return true;
    }
    let Some(hit) = hit_at(u, v) else {
        return false;
    };
    let tab = s.menu.pretty.tab;
    let select = |s: &mut State, n: usize| {
        let p = &mut s.menu.pretty;
        let was = (p.on_tabs, p.row.get(tab).copied());
        if p.row.len() <= tab {
            p.row.resize(tab + 1, 0);
        }
        p.row[tab] = n;
        p.on_tabs = false;
        was != (false, Some(n))
    };
    match (what, hit) {
        // Hovering picks nothing: only a click does (no repaint while the mouse moves).
        (Mouse::Move, _) => false,
        (Mouse::Click, Hit::Ultimate) => activate_ultimate(s),
        (Mouse::Click, Hit::Search) => {
            begin_search(s);
            true
        }
        (Mouse::Click, Hit::Tab(i)) => {
            let p = &mut s.menu.pretty;
            p.tab = i;
            p.on_tabs = true;
            s.menu.note = None;
            true
        }
        (Mouse::Click, Hit::Left(n) | Hit::Right(n)) => {
            select(s, n);
            act_on(
                s,
                if matches!(hit, Hit::Left(_)) {
                    LEFT
                } else {
                    RIGHT
                },
            );
            true
        }
        (Mouse::Click, Hit::Row(n)) => {
            select(s, n);
            act_on(s, CONFIRM);
            true
        }
        (Mouse::Wheel(_), _) => false,
    }
}

// -------------------------------------------------------------- painting

const BG_TOP: Rgb = (24, 26, 38);
const BG_BOTTOM: Rgb = (12, 13, 20);
const ACCENT: Rgb = (139, 92, 246);
const ACCENT2: Rgb = (56, 189, 248);
const WHITE: Rgb = (244, 246, 251);
const TEXT: Rgb = (220, 224, 234);
const SUB: Rgb = (150, 158, 178);
const DIM: Rgb = (98, 106, 126);
const GOOD: Rgb = (74, 222, 128);
const WARN: Rgb = (251, 191, 36);
const BAD: Rgb = (248, 113, 113);

const FACE: &str = "Segoe UI";

/// The window's size on a 1920 x 1080 reference.
const CARD_W: f32 = 1160.0;
const CARD_H: f32 = 760.0;
const PAD: f32 = 32.0;

/// The signed distance to a rounded box (negative inside).
fn rounded(px: f32, py: f32, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32) -> f32 {
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
    let (qx, qy) = ((px - cx).abs() - hx, (py - cy).abs() - hy);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

fn round_rect(c: &mut Canvas, b: (f32, f32, f32, f32), r: f32, rgb: Rgb, a: f32) {
    c.shape(b, rgb, a, true, move |x, y| rounded(x, y, b, r));
}

fn round_ring(c: &mut Canvas, b: (f32, f32, f32, f32), r: f32, t: f32, rgb: Rgb, a: f32) {
    c.shape(b, rgb, a, true, move |x, y| {
        rounded(x, y, b, r).abs() - t / 2.0
    });
}

/// A check mark in a green disc, its middle at `(x, y)`.
fn check(c: &mut Canvas, x: f32, y: f32, r: f32) {
    c.disc(x, y, r, GOOD);
    let t = (r * 0.28).max(1.2);
    c.line(
        (x - r * 0.45, y + r * 0.02),
        (x - r * 0.1, y + r * 0.38),
        t,
        (16, 40, 24),
    );
    c.line(
        (x - r * 0.1, y + r * 0.38),
        (x + r * 0.48, y - r * 0.36),
        t,
        (16, 40, 24),
    );
}

/// A key drawn as a key cap ending at `right`, its word before it. Where it begins.
fn hint(c: &mut Canvas, right: f32, mid: f32, key: &str, word: &str, k: f32, ts: f32) -> f32 {
    let key_font: Font = (FACE, (13.0 * k * ts).round().max(8.0) as u32, 700);
    let word_font: Font = (FACE, (14.0 * k * ts).round().max(8.0) as u32, 400);
    let kw = c.width(key, key_font) + 14.0 * k;
    let h = 22.0 * k * ts.min(1.2);
    let b = (right - kw, mid - h / 2.0, right, mid + h / 2.0);
    round_rect(c, b, 5.0 * k, WHITE, 0.10);
    round_ring(c, b, 5.0 * k, k.max(1.0), WHITE, 0.18);
    c.text(right - kw + 7.0 * k, mid, key, key_font, WHITE);
    let ww = c.width(word, word_font);
    let x = right - kw - 7.0 * k - ww;
    c.text(x, mid, word, word_font, SUB);
    x
}

/// A small pill with `text` on it, from `x`, its middle at `mid`. Its width.
fn chip(c: &mut Canvas, x: f32, mid: f32, text: &str, rgb: Rgb, k: f32, ts: f32) -> f32 {
    let f: Font = (FACE, (11.5 * k * ts).round().max(7.0) as u32, 700);
    let w = c.width(text, f) + 14.0 * k;
    let h = 19.0 * k * ts.min(1.2);
    let b = (x, mid - h / 2.0, x + w, mid + h / 2.0);
    round_rect(c, b, h / 2.0, rgb, 0.16);
    round_ring(c, b, h / 2.0, k.max(1.0), rgb, 0.55);
    c.text(x + 7.0 * k, mid, text, f, rgb);
    w
}

fn effect_word(e: Effect) -> (&'static str, Rgb) {
    match e {
        Effect::Now => (t("pretty.effect.now"), GOOD),
        Effect::Restart => (t("pretty.effect.restart"), WARN),
        Effect::Fixed => (t("pretty.effect.fixed"), BAD),
        Effect::Action => (t("pretty.effect.action"), ACCENT2),
    }
}

/// The picture of `v` for an output `w` x `h`: the window only, its corners round.
fn paint(v: &View, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if w < 64 || h < 36 {
        return None;
    }
    let mut k = (w as f32 / 1920.0).min(h as f32 / 1080.0);
    // Never wider or higher than 94% of the output.
    k = k
        .min(w as f32 * 0.94 / CARD_W)
        .min(h as f32 * 0.94 / CARD_H);
    let (cw, ch) = (
        (CARD_W * k).round().max(32.0) as u32,
        (CARD_H * k).round().max(24.0) as u32,
    );
    let mut c = Canvas::new(cw, ch, v.chinese)?;
    let (fw, fh) = (cw as f32, ch as f32);
    let x = |v: f32| v * k;
    let mut hits: Vec<([f32; 4], Hit)> = Vec::new();
    let share = |b: (f32, f32, f32, f32)| [b.0 / fw, b.1 / fh, b.2 / fw, b.3 / fh];
    let ts = v.text;
    let font =
        |px: f32, weight: i32| -> Font { (FACE, (px * k * ts).round().max(7.0) as u32, weight) };
    let radius = 20.0 * k;

    // The glass: a dark gradient, a soft accent glow in the top left corner.
    {
        let alpha = (1.0 - f32::from(v.see) / 100.0).max(0.6);
        let a = (alpha * 255.0).round() as u8;
        let px = c.px();
        let (gx, gr) = (fw * 0.12, fw * 0.55);
        let row_bytes = cw as usize * 4;
        for yy in 0..ch as usize {
            let base = mix_rgb(BG_TOP, BG_BOTTOM, yy as f32 / fh.max(1.0));
            let dy2 = (yy as f32 / gr).powi(2);
            let row = &mut px[yy * row_bytes..(yy + 1) * row_bytes];
            if dy2 >= 1.0 {
                for p in row.chunks_exact_mut(4) {
                    p.copy_from_slice(&[base.2, base.1, base.0, a]);
                }
                continue;
            }
            for (xx, p) in row.chunks_exact_mut(4).enumerate() {
                // A soft glow, cheap: (1 - d²)² inside its radius.
                let d2 = ((xx as f32 - gx) / gr).powi(2) + dy2;
                let col = if d2 < 1.0 {
                    mix_rgb(base, ACCENT, (1.0 - d2).powi(2) * 0.2)
                } else {
                    base
                };
                p.copy_from_slice(&[col.2, col.1, col.0, a]);
            }
        }
    }
    round_ring(
        &mut c,
        (0.5, 0.5, fw - 0.5, fh - 0.5),
        radius,
        k.max(1.0),
        WHITE,
        0.12,
    );
    c.gradient(0.0, 0.0, fw, (3.0 * k).max(2.0), ACCENT, ACCENT2);

    // The head: the mark, the name and the key that closes.
    let head_mid = x(46.0);
    // The mark: an accent ring around a glowing disc with a light dot.
    let (mx, mr) = (x(PAD + 17.0), x(17.0));
    c.disc(mx, head_mid, mr, mix_rgb(ACCENT, BG_TOP, 0.55));
    c.ring(mx, head_mid, mr - x(2.0), x(3.0), ACCENT2);
    c.disc(mx, head_mid, mr * 0.52, ACCENT);
    c.disc(mx - mr * 0.14, head_mid - mr * 0.14, mr * 0.17, WHITE);
    let tf = font(24.0, 700);
    c.text(x(PAD + 48.0), head_mid, &v.title, tf, WHITE);
    let tw = c.width(&v.title, tf);
    c.text(
        x(PAD + 48.0) + tw + x(10.0),
        head_mid + x(1.0),
        &v.subtitle,
        font(16.0, 400),
        SUB,
    );
    let hide_left = hint(
        &mut c,
        fw - x(PAD),
        head_mid,
        "F2",
        t("pretty.hint.hide"),
        k,
        ts,
    );
    // The search box, between the name and the key that hides.
    {
        let sb = (
            x(330.0),
            head_mid - x(17.0),
            (hide_left - x(24.0)).max(x(420.0)),
            head_mid + x(17.0),
        );
        let active = v.search.is_some();
        round_rect(&mut c, sb, x(17.0), WHITE, if active { 0.10 } else { 0.05 });
        round_ring(
            &mut c,
            sb,
            x(17.0),
            k.max(1.0),
            if active { ACCENT2 } else { WHITE },
            if active { 0.9 } else { 0.12 },
        );
        // A magnifier.
        let (gx, gy, gr) = (sb.0 + x(20.0), head_mid - x(1.5), x(6.0));
        c.ring(
            gx,
            gy,
            gr,
            x(2.0).max(1.0),
            if active { ACCENT2 } else { SUB },
        );
        c.line(
            (gx + gr * 0.7, gy + gr * 0.7),
            (gx + gr * 1.6, gy + gr * 1.6),
            x(2.2).max(1.0),
            if active { ACCENT2 } else { SUB },
        );
        let sf = font(15.0, 400);
        let room = sb.2 - sb.0 - x(52.0);
        match &v.search {
            Some(q) => {
                let shown = format!("{q}|");
                let shown = if c.width(&shown, sf) > room {
                    let chars: Vec<char> = shown.chars().collect();
                    let mut k0 = 0;
                    while k0 < chars.len()
                        && c.width(&chars[k0..].iter().collect::<String>(), sf) > room
                    {
                        k0 += 1;
                    }
                    chars[k0..].iter().collect()
                } else {
                    shown
                };
                c.text(sb.0 + x(36.0), head_mid, &shown, sf, WHITE);
            }
            None => {
                let ph = c.fitted(t("pretty.search.placeholder"), sf, room);
                c.text(sb.0 + x(36.0), head_mid, &ph, sf, DIM);
            }
        }
        hits.push((share(sb), Hit::Search));
    }

    // The sections, as pills; the one shown filled, ringed while the cursor is on them.
    let tab_mid = x(104.0);
    let tab_font = font(15.5, 600);
    let (room0, mut room1) = (x(PAD), fw - x(PAD));
    // The Ultimate Edition button, at the row's right end.
    if let Some(on) = v.ultimate {
        let uf = font(14.0, 700);
        let text = if on { format!("★ {}  ✓", t("pretty.ultimate.owned")) } else { format!("★ {}", t("pretty.ultimate.activate")) };
        let bw = c.width(&text, uf) + x(32.0);
        let bh = x(34.0) * ts.min(1.25);
        let b = (room1 - bw, tab_mid - bh / 2.0, room1, tab_mid + bh / 2.0);
        if on {
            round_rect(&mut c, b, bh / 2.0, GOOD, 0.10);
            round_ring(&mut c, b, bh / 2.0, k.max(1.0), GOOD, 0.45);
            c.text(b.0 + x(16.0), tab_mid, &text, uf, GOOD);
        } else {
            round_rect(&mut c, b, bh / 2.0, WARN, 0.20);
            round_ring(&mut c, b, bh / 2.0, k.max(1.0), WARN, 0.85);
            c.text(b.0 + x(16.0), tab_mid, &text, uf, WARN);
            hits.push((share(b), Hit::Ultimate));
        }
        room1 = b.0 - x(12.0);
    }
    let (pad_x, gap) = (x(16.0), x(8.0));
    let widths: Vec<f32> = v
        .tabs
        .iter()
        .map(|n| c.width(n, tab_font) + 2.0 * pad_x)
        .collect();
    let mut starts = Vec::with_capacity(widths.len());
    let mut acc = 0.0;
    for wd in &widths {
        starts.push(acc);
        acc += wd + gap;
    }
    let row_len = (acc - gap).max(0.0);
    let room = room1 - room0;
    let shift = if row_len <= room || v.tabs.is_empty() {
        0.0
    } else {
        let want_end = starts[v.tab]
            + widths[v.tab]
            + if v.tab + 1 < widths.len() {
                x(60.0)
            } else {
                0.0
            };
        let want_start = starts[v.tab] - if v.tab > 0 { x(60.0) } else { 0.0 };
        let mut sh = (want_end - room).max(0.0);
        if want_start < sh {
            sh = want_start.max(0.0);
        }
        sh.min(row_len - room)
    };
    let tab_h = x(34.0) * ts.min(1.25);
    for (i, name) in v.tabs.iter().enumerate() {
        let x0 = room0 + starts[i] - shift;
        let x1 = x0 + widths[i];
        if x0 < room0 - 0.5 || x1 > room1 + 0.5 {
            continue;
        }
        let b = (x0, tab_mid - tab_h / 2.0, x1, tab_mid + tab_h / 2.0);
        hits.push((share(b), Hit::Tab(i)));
        let active = i == v.tab;
        if active {
            c.shape(b, ACCENT, 1.0, true, move |px, py| {
                rounded(px, py, b, tab_h / 2.0)
            });
            if v.on_tabs {
                let ring = (b.0 - x(3.0), b.1 - x(3.0), b.2 + x(3.0), b.3 + x(3.0));
                round_ring(
                    &mut c,
                    ring,
                    tab_h / 2.0 + x(3.0),
                    x(2.0).max(1.0),
                    WHITE,
                    0.9,
                );
            }
        } else {
            round_rect(&mut c, b, tab_h / 2.0, WHITE, 0.06);
        }
        let tw = c.width(name, tab_font);
        c.text(
            x0 + (widths[i] - tw) / 2.0,
            tab_mid,
            name,
            tab_font,
            if active { WHITE } else { SUB },
        );
    }
    // More sections hidden past an end: a fade and an arrow.
    if shift > 0.5 {
        c.chevron(room0 - x(14.0), tab_mid, x(12.0), false, SUB);
    }
    if row_len - shift > room + 0.5 {
        c.chevron(room1 + x(14.0), tab_mid, x(12.0), true, SUB);
    }
    c.rect(
        x(PAD),
        x(138.0),
        fw - x(PAD),
        x(138.0) + k.max(1.0),
        WHITE,
        0.08,
        true,
    );

    // The list.
    let (top, bottom) = (150.0f32, 566.0f32);
    let (head_h, row_h) = (34.0f32, 46.0f32);
    let mut ys: Vec<(f32, f32)> = Vec::with_capacity(v.lines.len());
    let mut y = top;
    for (i, l) in v.lines.iter().enumerate() {
        let hgt = if matches!(l, Line::Heading(_)) {
            if i > 0 {
                y += 8.0;
            }
            head_h
        } else {
            row_h
        };
        ys.push((y, y + hgt));
        y += hgt;
    }
    let content_end = y;
    let mut scroll = 0.0f32;
    if let Some(&(_, end)) = ys.get(v.picked) {
        let first = if v.picked > 0 && matches!(v.lines[v.picked - 1], Line::Heading(_)) {
            v.picked - 1
        } else {
            v.picked
        };
        // Keep a little of what follows in sight.
        let end = (end + row_h * 0.6).min(content_end);
        if end > bottom {
            scroll = end - bottom;
        }
        if ys[first].0 - scroll < top {
            scroll = ys[first].0 - top;
        }
    }
    scroll = scroll.clamp(0.0, (content_end - bottom).max(0.0));
    let label_font = font(16.5, 400);
    let label_sel = font(16.5, 600);
    let value_font = font(16.0, 600);
    let heading_font = font(12.5, 700);
    let (lx0, lx1) = (PAD, CARD_W - PAD - 14.0);
    let value_right = lx1 - 16.0;
    let mut row_no = 0usize;
    for (i, (l, &(y0, y1))) in v.lines.iter().zip(&ys).enumerate() {
        let n = row_no;
        if matches!(l, Line::Row(_)) {
            row_no += 1;
        }
        let (y0, y1) = (y0 - scroll, y1 - scroll);
        if y0 < top - 0.5 || y1 > bottom + 0.5 {
            continue;
        }
        if matches!(l, Line::Heading(_))
            && ys
                .get(i + 1)
                .is_some_and(|&(_, next)| next - scroll > bottom + 0.5)
        {
            continue;
        }
        let mid = x((y0 + y1) / 2.0);
        match l {
            Line::Heading(title) => {
                let title = if v.chinese {
                    title.clone()
                } else {
                    title.to_uppercase()
                };
                let hm = x(y0 + head_h * 0.62);
                c.text(x(lx0 + 4.0), hm, &title, heading_font, ACCENT2);
                let tw = c.width(&title, heading_font);
                c.rect(
                    x(lx0 + 4.0) + tw + x(12.0),
                    hm,
                    x(lx1),
                    hm + k.max(1.0),
                    WHITE,
                    0.07,
                    true,
                );
            }
            Line::Row(r) => {
                hits.push((share((x(lx0), x(y0), x(lx1), x(y1))), Hit::Row(n)));
                let picked = i == v.picked;
                if picked {
                    let b = (x(lx0), x(y0 + 3.0), x(lx1), x(y1 - 3.0));
                    let a = if v.on_tabs { 0.035 } else { 0.08 };
                    round_rect(&mut c, b, x(10.0), WHITE, a);
                    if !v.on_tabs {
                        let bar = (x(lx0), x(y0 + 11.0), x(lx0 + 4.0), x(y1 - 11.0));
                        round_rect(&mut c, bar, x(2.0), ACCENT, 1.0);
                    }
                }
                let ink = if r.dim {
                    DIM
                } else if picked && !v.on_tabs {
                    WHITE
                } else {
                    TEXT
                };
                if r.pending {
                    c.disc(x(lx0 + 11.0), mid, x(3.5), WARN);
                }
                let lf = if picked { label_sel } else { label_font };
                let label = c.fitted(&r.label, lf, x(520.0));
                let label_x = x(lx0 + 20.0);
                c.text(label_x, mid, &label, lf, ink);
                let mut label_end = label_x + c.width(&label, lf);
                if picked && (r.effect == Effect::Restart || r.pending) {
                    label_end += x(10.0);
                    label_end += chip(
                        &mut c,
                        label_end,
                        mid,
                        t("pretty.chip.restart"),
                        WARN,
                        k,
                        ts,
                    );
                }
                // The value at the right.
                let live = picked && !v.on_tabs;
                if picked && v.rebinding {
                    let txt = t("pretty.rebind.press");
                    c.text_right(x(value_right), mid, txt, value_font, WARN);
                    continue;
                }
                match r.switch {
                    Some(on) => {
                        let (sw, sh) = (x(44.0), x(24.0));
                        let sx = x(value_right) - sw;
                        let b = (sx, mid - sh / 2.0, sx + sw, mid + sh / 2.0);
                        if on {
                            round_rect(&mut c, b, sh / 2.0, if r.dim { DIM } else { ACCENT }, 1.0);
                        } else {
                            round_rect(&mut c, b, sh / 2.0, WHITE, 0.16);
                        }
                        hits.push((
                            share((sx - x(8.0), x(y0), sx + sw + x(8.0), x(y1))),
                            Hit::Right(n),
                        ));
                        let knob = if on {
                            sx + sw - sh / 2.0
                        } else {
                            sx + sh / 2.0
                        };
                        c.disc(
                            knob,
                            mid,
                            sh / 2.0 - x(3.5),
                            if on { WHITE } else { (205, 210, 222) },
                        );
                        let word = &r.value;
                        c.text_right(
                            sx - x(12.0),
                            mid,
                            word,
                            font(14.5, 400),
                            if on { TEXT } else { SUB },
                        );
                    }
                    None => {
                        let arrows = r.values.len() > 1 && r.effect != Effect::Fixed;
                        let vr = if arrows {
                            x(value_right - 20.0)
                        } else {
                            x(value_right)
                        };
                        let room = (vr - label_end - x(48.0)).max(x(120.0));
                        let shown = c.fitted(&r.value, value_font, room);
                        let vw = c.width(&shown, value_font);
                        let vink = if r.dim {
                            DIM
                        } else if live {
                            ACCENT2
                        } else if r.effect == Effect::Action && r.values.is_empty() {
                            SUB
                        } else {
                            TEXT
                        };
                        c.text(vr - vw, mid, &shown, value_font, vink);
                        if arrows {
                            hits.push((
                                share((x(value_right - 18.0), x(y0), x(value_right + 10.0), x(y1))),
                                Hit::Right(n),
                            ));
                            hits.push((
                                share((vr - vw - x(30.0), x(y0), vr - vw - x(4.0), x(y1))),
                                Hit::Left(n),
                            ));
                            let col = if live { WHITE } else { DIM };
                            c.chevron(x(value_right - 4.0), mid, x(13.0), true, col);
                            c.chevron(vr - vw - x(16.0), mid, x(13.0), false, col);
                            if live && let Some(at) = r.at {
                                let count = format!("{}/{}", at + 1, r.values.len());
                                let cf = font(12.0, 400);
                                c.text_right(vr - vw - x(32.0), mid, &count, cf, DIM);
                            }
                        }
                    }
                }
            }
        }
    }
    if v.lines.is_empty() {
        let msg = if v.search.as_deref().is_some_and(|q| !q.trim().is_empty()) {
            t("pretty.search.none")
        } else {
            t("pretty.search.type")
        };
        let mf = font(16.0, 400);
        let mw = c.width(msg, mf);
        c.text(fw / 2.0 - mw / 2.0, x(320.0), msg, mf, SUB);
    }
    // More above or below: a thin bar at the list's right.
    let total = content_end - top;
    if total > bottom - top + 0.5 {
        let (bx0, bx1) = (x(CARD_W - PAD - 4.0), x(CARD_W - PAD));
        let t0 = top + (bottom - top) * (scroll / total);
        let t1 = (t0 + (bottom - top) * ((bottom - top) / total)).min(bottom);
        round_rect(&mut c, (bx0, x(t0), bx1, x(t1)), x(2.0), WHITE, 0.25);
    }

    // What the row picked does.
    let ib = (x(PAD), x(578.0), fw - x(PAD), x(686.0));
    round_rect(&mut c, ib, x(12.0), WHITE, 0.045);
    round_ring(&mut c, ib, x(12.0), k.max(1.0), WHITE, 0.08);
    if let Some(cur) = &v.current {
        let (word, col) = effect_word(cur.effect);
        let title_font = font(15.5, 700);
        let title_mid = x(600.0);
        let cf: Font = (FACE, (11.5 * k * ts).round().max(7.0) as u32, 700);
        let chip_w = c.width(word, cf) + 14.0 * k;
        let title = c.fitted(&cur.label, title_font, ib.2 - ib.0 - x(40.0) - chip_w);
        c.text(x(PAD + 18.0), title_mid, &title, title_font, WHITE);
        chip(&mut c, ib.2 - x(18.0) - chip_w, title_mid, word, col, k, ts);
        let body = font(14.0, 400);
        let room = ib.2 - ib.0 - x(36.0);
        let mut lines: Vec<(String, Rgb)> = c
            .wrap(&cur.about, body, room)
            .into_iter()
            .map(|l| (l, SUB))
            .collect();
        lines.truncate(2);
        for e in &cur.extra {
            let warnish = cur.effect == Effect::Fixed || e.contains("LARP_") || e.contains("--");
            for l in c.wrap(e, body, room) {
                lines.push((l, if warnish { WARN } else { DIM }));
            }
        }
        let mut ly = x(626.0);
        for (l, col) in lines.into_iter().take(3) {
            let l = c.fitted(&l, body, room);
            c.text(x(PAD + 18.0), ly, &l, body, col);
            ly += x(21.0) * ts.min(1.25);
        }
    }

    // The foot: the note, and the keys.
    let foot_mid = x(722.0);
    let mut right = fw - x(PAD);
    let keys: Vec<(&str, String)> = if v.search.is_some() && !v.rebinding {
        vec![
            ("Esc", t("pretty.hint.end_search").to_owned()),
            ("← →", t("pretty.hint.change").to_owned()),
            ("↑ ↓", t("pretty.hint.move").to_owned()),
        ]
    } else if v.rebinding {
        vec![
            ("Esc", t("pretty.hint.cancel").to_owned()),
            ("Del", t("pretty.hint.clear").to_owned()),
        ]
    } else if v.on_tabs {
        let (lr, down, back) = if v.pad {
            ("D-pad ← →", "D-pad ↓", "B")
        } else {
            ("← →", "↓", "Esc")
        };
        vec![
            (back, t("pretty.hint.close").to_owned()),
            (down, t("pretty.hint.enter_list").to_owned()),
            (lr, t("pretty.hint.section").to_owned()),
        ]
    } else if v.pad {
        vec![
            ("B", t("pretty.hint.close").to_owned()),
            ("X", t("pretty.hint.default").to_owned()),
            ("LB RB", t("pretty.hint.section").to_owned()),
            ("D-pad ← →", t("pretty.hint.change").to_owned()),
            ("D-pad ↑ ↓", t("pretty.hint.move").to_owned()),
        ]
    } else {
        vec![
            ("Esc", t("pretty.hint.close").to_owned()),
            ("Space", t("pretty.hint.default").to_owned()),
            ("F5", t("pretty.hint.restart").to_owned()),
            ("/", t("pretty.hint.search").to_owned()),
            ("Q E", t("pretty.hint.section").to_owned()),
            ("← →", t("pretty.hint.change").to_owned()),
            ("↑ ↓", t("pretty.hint.move").to_owned()),
        ]
    };
    // A warning in the foot needs room: fewer keys then.
    let shown_keys = if v.note.is_some() && !v.note_good { 2 } else { keys.len() };
    for (key, word) in keys.iter().take(shown_keys) {
        right = hint(&mut c, right, foot_mid, key, word, k, ts) - x(18.0);
    }
    let note_font = font(14.5, 600);
    let note_x = x(PAD);
    let note_room = right - note_x - x(12.0);
    match (&v.note, v.pending_restart) {
        (Some(note), _) => {
            let (col, tick) = if v.note_good {
                (GOOD, true)
            } else if v.armed {
                (WARN, false)
            } else {
                (ACCENT2, false)
            };
            let mut tx = note_x;
            if tick {
                check(&mut c, note_x + x(8.0), foot_mid, x(8.0));
                tx += x(22.0);
            }
            let shown = c.fitted(note, note_font, note_room - (tx - note_x));
            c.text(tx, foot_mid, &shown, note_font, col);
        }
        (None, true) => {
            c.disc(note_x + x(5.0), foot_mid, x(4.0), WARN);
            let shown = c.fitted(
                t("look.pending_restart"),
                font(14.0, 400),
                note_room - x(16.0),
            );
            c.text(note_x + x(16.0), foot_mid, &shown, font(14.0, 400), WARN);
        }
        (None, false) => {
            let auto = c.fitted(t("pretty.autosave"), font(13.5, 400), note_room);
            c.text(note_x, foot_mid, &auto, font(13.5, 400), DIM);
        }
    }

    // Put the section back to its defaults? Over the window.
    if v.ask_reset {
        c.rect(0.0, 0.0, fw, fh, (6, 7, 12), 0.72, true);
        let b = (
            fw / 2.0 - x(300.0),
            fh / 2.0 - x(110.0),
            fw / 2.0 + x(300.0),
            fh / 2.0 + x(110.0),
        );
        round_rect(&mut c, b, x(16.0), (28, 30, 44), 1.0);
        round_ring(&mut c, b, x(16.0), k.max(1.0), ACCENT, 0.6);
        let bigf = font(22.0, 700);
        let title = c.fitted(t("pretty.reset.title"), bigf, x(540.0));
        c.text(b.0 + x(28.0), b.1 + x(44.0), &title, bigf, WHITE);
        let body = font(14.5, 400);
        let mut yy = b.1 + x(84.0);
        for l in c
            .wrap(t("pretty.reset.text"), body, x(540.0))
            .into_iter()
            .take(3)
        {
            c.text(b.0 + x(28.0), yy, &l, body, SUB);
            yy += x(22.0);
        }
        let (yes, no) = if v.pad { ("A", "B") } else { ("Enter", "Esc") };
        let r = hint(
            &mut c,
            b.2 - x(28.0),
            b.3 - x(32.0),
            no,
            t("look.reset.no"),
            k,
            ts,
        ) - x(18.0);
        hint(&mut c, r, b.3 - x(32.0), yes, t("look.reset.yes"), k, ts);
    }
    if !v.ask_reset {
        *HITS.lock().unwrap_or_else(|e| e.into_inner()) = hits;
    }
    Some((cw, ch, c.finish_rounded(radius)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(ask_reset: bool, on_tabs: bool) -> View {
        let row = |label: &str, switch: Option<bool>, effect| Info {
            label: label.into(),
            value: "Value".into(),
            values: vec!["a".into(), "Value".into(), "c".into()],
            at: Some(1),
            switch,
            dim: false,
            pending: effect == Effect::Restart,
            about: "Some help text that wraps over the width of the panel, maybe twice or more."
                .into(),
            effect,
            extra: vec!["LARP_SOMETHING=1 fixes it".into()],
        };
        let mut lines = vec![Line::Heading("Output".into())];
        for n in 0..14 {
            lines.push(Line::Row(row(
                &format!("Row {n}"),
                (n % 3 == 0).then_some(n % 2 == 0),
                if n % 4 == 1 {
                    Effect::Restart
                } else {
                    Effect::Now
                },
            )));
            if n == 6 {
                lines.push(Line::Heading("Second".into()));
            }
        }
        View {
            chinese: false,
            title: "LARP".into(),
            subtitle: "Settings".into(),
            tabs: (0..10).map(|i| format!("Section {i}")).collect(),
            tab: 7,
            on_tabs,
            current: match &lines[3] {
                Line::Row(i) => Some(i.clone()),
                Line::Heading(_) => None,
            },
            lines,
            picked: 3,
            note: Some("Saved: Row → Value".into()),
            note_good: true,
            pending_restart: true,
            rebinding: false,
            armed: false,
            pad: false,
            ask_reset,
            see: 20,
            text: 1.0,
            search: None,
            ultimate: Some(false),
        }
    }

    #[test]
    fn paints_a_window_not_the_whole_output() {
        for (ask, tabs) in [(false, false), (false, true), (true, false)] {
            let (w, h, px) = paint(&sample(ask, tabs), 1920, 1080).expect("painted");
            assert_eq!(px.len(), (w * h) as usize);
            assert!(
                w < 1920 && h < 1080,
                "the window is smaller than the output"
            );
            // The corners are see-through, the middle is not.
            assert_eq!(px[0][3], 0);
            assert!(px[(h / 2 * w + w / 2) as usize][3] > 100);
        }
        // Small outputs still get a window.
        assert!(paint(&sample(false, false), 1280, 720).is_some());
        assert!(paint(&sample(false, false), 320, 180).is_some());
    }

    #[test]
    fn rounded_box_distance() {
        let b = (0.0, 0.0, 100.0, 50.0);
        assert!(rounded(50.0, 25.0, b, 10.0) < 0.0);
        assert!(rounded(0.5, 0.5, b, 10.0) > 0.0);
        assert!(rounded(120.0, 25.0, b, 10.0) > 0.0);
    }

    /// A picture of the look in `LARP_PRETTY_SHOT` (a .ppm file, over grey).
    #[test]
    #[ignore = "writes a picture; run with LARP_PRETTY_SHOT"]
    fn pretty_picture() {
        let Some(path) = std::env::var_os("LARP_PRETTY_SHOT") else {
            return;
        };
        let (w, h, px) = paint(&sample(false, false), 1920, 1080).unwrap();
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
