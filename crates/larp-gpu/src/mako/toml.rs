//! The two values of a MAKO Renderer profile the layer sets, in the text of
//! MAKO's `conf.toml` (its `engine/docs/CONFIGURATION-REFERENCE.md`):
//!
//! ```toml
//! [[profile]]
//! name = "Larp MAKO FG"
//! active_in = ["larp.exe"]
//! frame_generation_provisioned = true
//! frame_generation_enabled = false   # MAKO's live state: false is its 0x
//! multiplier = 2                     # the total output rate, 2 to 5
//! ```
//!
//! Only those two lines of the profile of the name asked for change; every
//! other line, every other profile, and the file's line endings stay as they
//! are. No TOML parser: the file is MAKO's, written by its own tools one
//! `key = value` to a line.

const NAME: &str = "name";
const ENABLED: &str = "frame_generation_enabled";
const MULTIPLIER: &str = "multiplier";

/// What the layer sets of a profile: `enabled` always, its rate where one is
/// given.
pub(super) struct Values {
    pub enabled: bool,
    pub multiplier: Option<u32>,
}

/// A line without its ending.
fn body(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

/// A line's key and its value as written, unless it is a comment or a
/// header.
fn key_value(line: &str) -> Option<(&str, &str)> {
    let trimmed = body(line).trim();
    if trimmed.starts_with('#') || trimmed.starts_with('[') {
        return None;
    }
    trimmed
        .split_once('=')
        .map(|(key, value)| (key.trim(), value.trim()))
}

/// A string value's text: what is between its quotes.
fn unquoted(value: &str) -> &str {
    match value.chars().next() {
        Some(quote @ ('"' | '\'')) => value[1..].split(quote).next().unwrap_or_default(),
        _ => value,
    }
}

/// `text` with the values of the profile named `profile` set to `values`: a
/// line that is there is rewritten (its indentation and line ending kept, a
/// comment after the value dropped), one that is not is put right under the
/// profile's header. `None` where the text has no profile of that name.
pub(super) fn with_frame_generation(text: &str, profile: &str, values: &Values) -> Option<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    // Each profile's own table: from the line after its `[[profile]]` to the
    // next header of any kind (`[profile.handheld]`, the next `[[profile]]`).
    let mut tables: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        if body(lines[at]).trim() != "[[profile]]" {
            at += 1;
            continue;
        }
        let start = at + 1;
        let end = (start..lines.len())
            .find(|&i| body(lines[i]).trim_start().starts_with('['))
            .unwrap_or(lines.len());
        tables.push((start, end));
        at = end;
    }
    let (start, end) = tables.into_iter().find(|&(start, end)| {
        lines[start..end].iter().any(
            |line| matches!(key_value(line), Some((NAME, value)) if unquoted(value) == profile),
        )
    })?;
    // The header's line ending, for the lines put under it; the header may
    // be the file's last line, with none.
    let header = lines[start - 1];
    let ending = match &header[body(header).len()..] {
        "" => "\n",
        ending => ending,
    };
    // Each key with its value as the file writes it, and whether a line of
    // the profile had it.
    let mut wanted = [
        (ENABLED, Some(values.enabled.to_string()), false),
        (
            MULTIPLIER,
            values.multiplier.map(|rate| rate.to_string()),
            false,
        ),
    ];
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 2);
    for (i, line) in lines.iter().enumerate() {
        let key = (start..end)
            .contains(&i)
            .then(|| key_value(line))
            .flatten()
            .map(|(key, _)| key);
        match wanted
            .iter_mut()
            .find(|(name, value, _)| Some(*name) == key && value.is_some())
        {
            Some((name, value, seen)) => {
                let text = body(line);
                let indent = &text[..text.len() - text.trim_start().len()];
                out.push(format!(
                    "{indent}{name} = {}{}",
                    value.as_deref().unwrap_or_default(),
                    &line[text.len()..]
                ));
                *seen = true;
            }
            None => out.push((*line).to_owned()),
        }
    }
    if !out[start - 1].ends_with('\n') {
        out[start - 1].push_str(ending);
    }
    let added: Vec<String> = wanted
        .iter()
        .filter(|(_, _, seen)| !seen)
        .filter_map(|(name, value, _)| {
            value
                .as_ref()
                .map(|value| format!("{name} = {value}{ending}"))
        })
        .collect();
    out.splice(start..start, added);
    Some(out.concat())
}

#[cfg(test)]
mod tests {
    use super::{Values, with_frame_generation};

    fn set(text: &str, enabled: bool, multiplier: Option<u32>) -> Option<String> {
        with_frame_generation(
            text,
            "Larp",
            &Values {
                enabled,
                multiplier,
            },
        )
    }

    const FILE: &str = "version = 2\n\n[global]\nallow_fp16 = true\n\n[[profile]]\nname = \"Larp\"\nactive_in = [\"larp.exe\"]\nframe_generation_provisioned = true\nframe_generation_enabled = false\nmultiplier = 2\n\nscaling_enabled = false\n";

    #[test]
    fn turns_on_with_a_multiplier() {
        let out = set(FILE, true, Some(4)).unwrap();
        // Those two lines alone differ.
        assert_eq!(
            out,
            FILE.replace(
                "frame_generation_enabled = false\nmultiplier = 2\n",
                "frame_generation_enabled = true\nmultiplier = 4\n"
            )
        );
    }

    #[test]
    fn turning_off_keeps_the_multiplier() {
        let on = set(FILE, true, Some(3)).unwrap();
        let off = set(&on, false, None).unwrap();
        assert!(
            off.contains("\nframe_generation_enabled = false\nmultiplier = 3\n"),
            "{off}"
        );
    }

    #[test]
    fn unchanged_text_comes_back_the_same() {
        assert_eq!(set(FILE, false, Some(2)).unwrap(), FILE);
        assert_eq!(set(FILE, false, None).unwrap(), FILE);
    }

    #[test]
    fn missing_lines_go_under_the_header() {
        let out = set("[[profile]]\nname = \"Larp\"\n", true, Some(2)).unwrap();
        assert_eq!(
            out,
            "[[profile]]\nframe_generation_enabled = true\nmultiplier = 2\nname = \"Larp\"\n"
        );
        let out = set("version = 2\n[[profile]]\nname = 'Larp'", false, None).unwrap();
        assert_eq!(
            out,
            "version = 2\n[[profile]]\nframe_generation_enabled = false\nname = 'Larp'"
        );
    }

    #[test]
    fn only_the_named_profiles_own_table_changes() {
        let text = "[global]\nmultiplier = 9\n[[profile]]\nname = \"Larp MAKO FG\"\nmultiplier = 2\nframe_generation_enabled = true\n[profile.handheld]\nmultiplier = 5\n[[profile]]\nname = \"Larp LSFG\" # Lossless Scaling's model\nframe_generation_model = \"lossless-scaling\"\nmultiplier = 2\nframe_generation_enabled = false\n[profile.docked]\nframe_generation_enabled = false\n";
        let values = Values {
            enabled: true,
            multiplier: Some(4),
        };
        let out = with_frame_generation(text, "Larp LSFG", &values).unwrap();
        assert_eq!(
            out,
            "[global]\nmultiplier = 9\n[[profile]]\nname = \"Larp MAKO FG\"\nmultiplier = 2\nframe_generation_enabled = true\n[profile.handheld]\nmultiplier = 5\n[[profile]]\nname = \"Larp LSFG\" # Lossless Scaling's model\nframe_generation_model = \"lossless-scaling\"\nmultiplier = 4\nframe_generation_enabled = true\n[profile.docked]\nframe_generation_enabled = false\n"
        );
        let first = with_frame_generation(
            text,
            "Larp MAKO FG",
            &Values {
                enabled: false,
                multiplier: None,
            },
        )
        .unwrap();
        assert_eq!(
            first,
            text.replacen(
                "frame_generation_enabled = true",
                "frame_generation_enabled = false",
                1
            )
        );
    }

    #[test]
    fn keeps_indentation_line_endings_and_other_keys() {
        let text = "[[profile]]\r\n  name = \"Larp\"\r\n  frame_generation_enabled=true # live\r\n  multiplier   =   2\r\n  adaptive_max_multiplier = 3\r\n# multiplier = 7\r\n";
        let out = set(text, false, Some(4)).unwrap();
        assert_eq!(
            out,
            "[[profile]]\r\n  name = \"Larp\"\r\n  frame_generation_enabled = false\r\n  multiplier = 4\r\n  adaptive_max_multiplier = 3\r\n# multiplier = 7\r\n"
        );
    }

    #[test]
    fn no_profile_of_the_name_is_no_text() {
        assert_eq!(
            set("version = 2\n[global]\nmultiplier = 2\n", true, Some(2)),
            None
        );
        assert_eq!(
            set(
                "[[profile]]\nname = \"Other\"\nmultiplier = 2\n",
                true,
                Some(2)
            ),
            None
        );
        assert_eq!(set("[[profile]]\nmultiplier = 2\n", true, Some(2)), None);
        assert_eq!(set("", true, Some(2)), None);
    }
}
