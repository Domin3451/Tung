//! MAKO's two frame generators of the menu: MAKO Renderer
//! (github.com/eugeniosegala/MAKO), a Vulkan layer outside the layer, between
//! vkd3d-proton and the screen, which generates pictures between the
//! finished frames the title presents. It takes nothing from the layer (no
//! depth, no motion vectors, no picture without the interface) and the layer
//! loads nothing of it: the game is started through MAKO's `mako-launch`,
//! which puts the Vulkan layer into the process.
//!
//! The menu has two entries for it, and each is a profile of its own in
//! MAKO's `conf.toml` ([`Kind`]): `mako`, MAKO's own model (MAKO FG), and
//! `lsfg`, Lossless Scaling's model, which MAKO runs from the user's own
//! `Lossless.dll`. The profiles keep their own settings (flow scale, modes,
//! the model), which are the user's to edit; the layer sets the rate alone.
//!
//! MAKO reads its file again within a quarter of a second of a change (its
//! `last_write_time`), and two of a profile's values are live:
//! `frame_generation_enabled` (false is MAKO's 0x: the title's frames go
//! through as they are) and `multiplier` (the total output rate). The
//! profile of the entry asked for gets the rate; the other is switched off.
//! Which profile MAKO runs, and with it the model, is fixed when the game
//! starts: the launcher names it (`MAKO_PROFILE`) by the generator the
//! settings ask for. So a change of rate is live, and a change from one
//! entry to the other is taken at the game's next start.
//!
//! The file is named by `LARP_MAKO_CONFIG`, a Windows path as the process
//! sees it (`Z:\home\...\mako.toml`); the launcher that starts the game
//! through `mako-launch` sets it, and gives MAKO the same file
//! (`MAKO_CONFIG`). Without the variable MAKO is not there: nothing says the
//! Vulkan layer is in the process.
//!
//! What MAKO then does it says itself, in a record under `runtime-state\`
//! beside that file ([`state`]): the menu's status line and the performance
//! panel show what that record says, not what was asked for.
//!
//! While one of the two is the generator asked for, none of the layer's own
//! generates ([`crate::dlssfg`]): two generators would generate from
//! generated frames.

mod state;
mod toml;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The most frames asked of MAKO to one of the title's: the menu's 4x.
/// (MAKO's own most is 5x.)
const MOST: u32 = 3;

/// MAKO's record is read again this long after it was last read.
const READ_AGAIN: Duration = Duration::from_secs(1);

/// What the record says while MAKO runs the other entry's profile.
const NEXT_START: &str = "at the next start";

/// MAKO's name for Lossless Scaling's model (`frame_generation_model`).
const LSFG_MODEL: &str = "lossless-scaling";

/// One of the menu's two entries that MAKO generates for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// MAKO's own model, MAKO FG.
    Mako,
    /// Lossless Scaling's model, run by MAKO from the user's `Lossless.dll`.
    Lsfg,
}

impl Kind {
    const ALL: [Kind; 2] = [Kind::Mako, Kind::Lsfg];

    /// The name of its profile in MAKO's file.
    pub(crate) fn profile(self) -> &'static str {
        match self {
            Kind::Mako => "Larp MAKO FG",
            Kind::Lsfg => "Larp LSFG",
        }
    }

    /// Its name in a row of the performance panel.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Mako => "MAKO",
            Kind::Lsfg => "LSFG",
        }
    }

    /// Its name in a sentence.
    fn long(self) -> &'static str {
        match self {
            Kind::Mako => "MAKO FG",
            Kind::Lsfg => "Lossless Scaling's model (LSFG), run by MAKO,",
        }
    }
}

/// What was asked of MAKO, and how that went.
struct Asked {
    /// The count last asked for (0: none, MAKO's 0x) of which entry, and
    /// when that changed.
    count: u32,
    kind: Option<Kind>,
    changed: Option<Instant>,
    /// What the file was last given, and why the last write failed.
    written: Option<(u32, Option<Kind>)>,
    failed: Option<String>,
    /// MAKO's record as last read, and when.
    said: Option<(Instant, Result<u32, String>)>,
}

static ASKED: Mutex<Asked> = Mutex::new(Asked {
    count: 0,
    kind: None,
    changed: None,
    written: None,
    failed: None,
    said: None,
});

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// MAKO's file, or why MAKO is not there.
fn config() -> Result<PathBuf, String> {
    let named = std::env::var_os("LARP_MAKO_CONFIG")
        .filter(|v| !v.is_empty())
        .ok_or("LARP_MAKO_CONFIG is not set (a launcher that starts the game through MAKO's mako-launch sets it)")?;
    let path = PathBuf::from(named);
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!(
            "LARP_MAKO_CONFIG names no file: {}",
            path.display()
        ))
    }
}

/// The line for the run's summary.
pub(crate) fn prepared() -> String {
    match config() {
        Ok(path) => format!(
            "frame generation by MAKO available (mako: MAKO FG; lsfg: Lossless Scaling's model): outside the layer, on the finished frames, at most {MOST} generated to each frame of the title ({}x); the rate is set in {}, profiles \"{}\" and \"{}\"",
            MOST + 1,
            path.display(),
            Kind::Mako.profile(),
            Kind::Lsfg.profile()
        ),
        Err(why) => format!("frame generation by MAKO not there: {why}"),
    }
}

/// Sets MAKO's rate: `count` frames generated to each of the title's by the
/// entry `kind` (none, or a count of 0: MAKO's 0x, the title's frames as
/// they are). From any thread at any time; MAKO takes it within a quarter
/// of a second. Nothing is written where the file already says so, or where
/// MAKO is not there.
pub(crate) fn ask(count: u32, kind: Option<Kind>) {
    let count = if kind.is_some() { count.min(MOST) } else { 0 };
    let mut asked = held(&ASKED);
    if (asked.count, asked.kind) != (count, kind) {
        (asked.count, asked.kind, asked.changed, asked.said) =
            (count, kind, Some(Instant::now()), None);
    }
    if asked.written == Some((count, kind)) {
        return;
    }
    let Ok(path) = config() else {
        (asked.written, asked.failed) = (None, None);
        return;
    };
    match write(&path, count, kind) {
        Ok(changed) => {
            (asked.written, asked.failed) = (Some((count, kind)), None);
            tracing::info!(path = %path.display(), generated_each = count, entry = ?kind, changed, "MAKO: the profiles' rates are set");
        }
        Err(why) => {
            tracing::warn!(path = %path.display(), generated_each = count, entry = ?kind, why = %why, "MAKO: the profiles' rates could not be set");
            (asked.written, asked.failed) = (None, Some(why));
        }
    }
}

/// Writes the rate into the profile of the entry asked for and switches the
/// other entry's off: whether the text changed. A profile that is not in
/// the file is an error only where it is the one asked for. The new text
/// goes to a file beside it that then takes its name, so MAKO never reads
/// half of it.
fn write(path: &Path, count: u32, kind: Option<Kind>) -> Result<bool, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("not read: {e}"))?;
    let mut new = text.clone();
    for entry in Kind::ALL {
        let on = Some(entry) == kind && count != 0;
        let values = toml::Values {
            enabled: on,
            multiplier: on.then_some(count + 1),
        };
        match toml::with_frame_generation(&new, entry.profile(), &values) {
            Some(set) => new = set,
            None if Some(entry) == kind => {
                return Err(format!("it has no profile named \"{}\"", entry.profile()));
            }
            None => {}
        }
    }
    if new == text {
        return Ok(false);
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".larp-new");
    let part = PathBuf::from(part);
    std::fs::write(&part, new).map_err(|e| format!("{} not written: {e}", part.display()))?;
    std::fs::rename(&part, path).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("not replaced: {e}")
    })?;
    Ok(true)
}

/// What MAKO generates now, while frames are asked of one of its entries:
/// the entry, and the frames to each of the title's as MAKO's own record
/// says, or why it generates none (short: a row of the performance panel
/// holds it; [`NEXT_START`] while MAKO runs the other entry's profile).
/// `None` while nothing is asked of it. The record is read once a second at
/// most; for a second after the rate was asked for, MAKO is taken at its
/// word to be on its way.
pub(crate) fn generating() -> Option<(Kind, Result<u32, String>)> {
    let mut asked = held(&ASKED);
    let kind = asked.kind.filter(|_| asked.count != 0)?;
    if asked.failed.is_some() {
        return Some((kind, Err("its file is not written".to_owned())));
    }
    if asked.changed.is_some_and(|at| at.elapsed() < READ_AGAIN) {
        return Some((kind, Ok(asked.count)));
    }
    if let Some((at, said)) = &asked.said
        && at.elapsed() < READ_AGAIN
    {
        return Some((kind, said.clone()));
    }
    let said = match config() {
        Ok(path) => record(&path).and_then(|text| match state::profile(&text) {
            Some(runs) if runs != kind.profile() => Err(NEXT_START.to_owned()),
            // Without a Lossless.dll it can use, MAKO starts with its own
            // model in Lossless Scaling's place.
            _ if kind == Kind::Lsfg
                && state::model(&text).is_some_and(|model| model != LSFG_MODEL) =>
            {
                Err("MAKO FG runs instead".to_owned())
            }
            _ => state::generated_each(&text),
        }),
        Err(_) => Err("not there".to_owned()),
    };
    asked.said = Some((Instant::now(), said.clone()));
    Some((kind, said))
}

/// The text of the newest record MAKO keeps for a context of this file's:
/// `runtime-state\<pid>-<ticks>-frame-generation-<context>.json` beside it.
fn record(config: &Path) -> Result<String, String> {
    let folder = config
        .parent()
        .map(|d| d.join("runtime-state"))
        .ok_or("no record")?;
    let newest = std::fs::read_dir(&folder)
        .map_err(|_| "no record (not loaded?)".to_owned())?
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.contains("-frame-generation-") && name.ends_with(".json")
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .max_by_key(|(modified, _)| *modified)
        .ok_or("no record (not loaded?)")?;
    std::fs::read_to_string(&newest.1).map_err(|_| "record not read".to_owned())
}

/// For the settings menu, while one of MAKO's entries is the generator
/// asked for and `count` frames are asked for to each of the title's.
pub(crate) fn status(count: u32) -> String {
    if count == 0 {
        return String::new();
    }
    if let Err(why) = config() {
        return larp_core::i18n::format("status.not_there", &[&format!("MAKO: {why}")]);
    }
    if let Some(why) = &held(&ASKED).failed {
        return larp_core::i18n::format("status.not_there", &[&format!("MAKO's file: {why}")]);
    }
    match generating() {
        Some((kind, Ok(each))) => {
            larp_core::i18n::format("status.fg_mako_runs", &[&kind.long(), &each, &(each + 1)])
        }
        Some((kind, Err(why))) if why == NEXT_START => larp_core::i18n::format(
            "status.fg_mako_next_start",
            &[&kind.long(), &kind.profile()],
        ),
        Some((kind, Err(why))) => {
            larp_core::i18n::format("status.not_there", &[&format!("{}: {why}", kind.name())])
        }
        None => String::new(),
    }
}
