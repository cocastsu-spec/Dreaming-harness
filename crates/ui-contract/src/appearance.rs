//! Finite, device-local presentation settings. Never include workspace data.
use serde::{Deserialize, Serialize};

pub const MAX_BYTES: usize = 128;
pub const DESKTOP_PATH: &str = "/api/v1/local-appearance";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    #[default]
    System,
    Reduce,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
    pub theme: Theme,
    pub motion: Motion,
}

impl Appearance {
    pub fn decode(raw: &[u8]) -> Option<Self> {
        (raw.len() <= MAX_BYTES)
            .then(|| serde_json::from_slice(raw).ok())
            .flatten()
    }
}

#[test]
fn accepts_only_versioned_presentation_fields() {
    assert_eq!(
        Appearance::decode(br#"{"theme":"dark","motion":"reduce"}"#),
        Some(Appearance {
            theme: Theme::Dark,
            motion: Motion::Reduce
        })
    );
    for bad in [
        br#"{"theme":"night","motion":"system"}"#.as_slice(),
        br#"{"theme":"light","motion":"allow"}"#,
        br#"{"theme":"light","motion":"system","project":"not allowed"}"#,
        br#"{"theme":"light"}"#,
        br#"{"theme":"light","theme":"dark","motion":"system"}"#,
        &[b' '; MAX_BYTES + 1],
    ] {
        assert!(Appearance::decode(bad).is_none());
    }
}
