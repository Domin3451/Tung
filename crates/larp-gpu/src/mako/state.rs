//! What MAKO says of itself: the record each of its contexts keeps under
//! `runtime-state\` beside its `conf.toml` (its
//! `engine/docs/RUNTIME-TRANSITIONS.md`: "an atomic schema-5
//! requested-versus-applied record"), one JSON object on one line:
//!
//! ```json
//! {"schema_version":5,...,"phase":"active",...,"applied_generated_capacity":2,
//!  "frame_generation_active":true,"frame_generation_unavailable":null,...,
//!  "requested":{"name":"Larp MAKO FG",...,"multiplier":3,...},
//!  "applied":{"name":"Larp MAKO FG",...,"multiplier":3,...}}
//! ```
//!
//! Read for the few values below alone, by their keys: no JSON parser.

/// The frames MAKO generates to each of the title's, as its record `text`
/// says: its applied rate less one while it generates; else why it does not,
/// short enough for a row of the performance panel.
pub(super) fn generated_each(text: &str) -> Result<u32, String> {
    if value(text, "frame_generation_active") != Some("true") {
        return Err(match value(text, "frame_generation_unavailable") {
            Some(why) if why != "null" && !why.is_empty() => why.chars().take(24).collect(),
            _ => "not generating".to_owned(),
        });
    }
    // The applied settings' rate; its capacity where the record has none.
    applied(text, "multiplier")
        .and_then(|rate| rate.parse::<u32>().ok())
        .filter(|rate| *rate >= 2)
        .map(|rate| rate - 1)
        .or_else(|| {
            value(text, "applied_generated_capacity")
                .and_then(|n| n.parse().ok())
                .filter(|n| *n > 0)
        })
        .ok_or_else(|| "no rate in its record".to_owned())
}

/// The name of the profile MAKO applied, as its record `text` says.
pub(super) fn profile(text: &str) -> Option<&str> {
    applied(text, "name")
}

/// The model MAKO generates with (`mako-fg`, `lossless-scaling`), as its
/// record `text` says.
pub(super) fn model(text: &str) -> Option<&str> {
    applied(text, "frame_generation_model")
}

/// A value of the record's applied settings.
fn applied<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    value(&text[text.find("\"applied\":{")?..], key)
}

/// The value of the first `"key":` of `text`, as written: a string's text
/// (one without escapes) or the number, `true`, `false` or `null`.
fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let named = format!("\"{key}\":");
    let rest = text[text.find(&named)? + named.len()..].trim_start();
    match rest.strip_prefix('"') {
        Some(string) => string.find('"').map(|end| &string[..end]),
        None => rest.find([',', '}']).map(|end| rest[..end].trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::{generated_each, model, profile};

    const ACTIVE: &str = r#"{"schema_version":5,"pid":1478699,"role":"frame-generation","state_revision":2,"phase":"active","reason":"swapchain-create","pending":{"frame_generation_private":false,"process_restart":false},"applied_generated_capacity":2,"frame_generation_active":true,"frame_generation_unavailable":null,"gpu_headroom_state":"off","spatial_scaling":{"active":false,"effective_factor":1},"requested":{"name":"Larp LSFG","gpu":null,"multiplier":4,"frame_generation_enabled":true},"applied":{"name":"Larp MAKO FG","gpu":null,"multiplier":3,"frame_generation_enabled":true,"scaling_factor":1.5}}"#;

    #[test]
    fn the_applied_rate_less_one() {
        assert_eq!(generated_each(ACTIVE), Ok(2));
        assert_eq!(
            generated_each(&ACTIVE.replace(
                r#""gpu":null,"multiplier":3"#,
                r#""gpu":null,"multiplier":5"#
            )),
            Ok(4)
        );
    }

    #[test]
    fn the_capacity_where_no_applied_rate_is_there() {
        let text = ACTIVE.split(r#","applied":{"#).next().unwrap().to_owned() + "}";
        assert_eq!(generated_each(&text), Ok(2));
    }

    #[test]
    fn not_generating_says_why() {
        let off = ACTIVE.replace(
            r#""frame_generation_active":true"#,
            r#""frame_generation_active":false"#,
        );
        assert_eq!(generated_each(&off), Err("not generating".to_owned()));
        let why = off.replace(r#""frame_generation_unavailable":null"#, r#""frame_generation_unavailable":"the swapchain is HDR10, which this build cannot generate for""#);
        assert_eq!(
            generated_each(&why),
            Err("the swapchain is HDR10, ".to_owned())
        );
        assert_eq!(generated_each("{}"), Err("not generating".to_owned()));
        assert_eq!(generated_each(""), Err("not generating".to_owned()));
    }

    #[test]
    fn the_applied_profile_not_the_requested_one() {
        assert_eq!(profile(ACTIVE), Some("Larp MAKO FG"));
        assert_eq!(profile("{}"), None);
    }

    #[test]
    fn the_applied_model() {
        assert_eq!(model(ACTIVE), None);
        let with = ACTIVE.replace(
            r#""scaling_factor":1.5"#,
            r#""frame_generation_model":"lossless-scaling","scaling_factor":1.5"#,
        );
        assert_eq!(model(&with), Some("lossless-scaling"));
    }
}
