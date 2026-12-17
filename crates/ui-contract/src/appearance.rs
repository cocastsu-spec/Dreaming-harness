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

/// Only the two rendered chat prose sizes; never a CSS value.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatTextSize {
    #[default]
    Standard,
    Large,
}

impl ChatTextSize {
    fn is_standard(&self) -> bool {
        *self == Self::Standard
    }
}

/// One existing navigation action, not a mechanism for capturing hotkeys.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuickSwitchShortcut {
    #[default]
    Default,
    F8,
    Off,
}

impl QuickSwitchShortcut {
    fn is_default(&self) -> bool {
        *self == Self::Default
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::F8 => "f8",
            Self::Off => "off",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Ctrl / Cmd + K",
            Self::F8 => "F8",
            Self::Off => "Off",
        }
    }

    pub fn aria_keys(self) -> Option<&'static str> {
        match self {
            Self::Default => Some("Control+K Meta+K"),
            Self::F8 => Some("F8"),
            Self::Off => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
    pub theme: Theme,
    pub motion: Motion,
    // Legacy two-field files retain their existing theme and motion. The
    // original serialized shape is kept unless larger chat text is chosen.
    #[serde(
        rename = "chatTextSize",
        default,
        skip_serializing_if = "ChatTextSize::is_standard"
    )]
    pub chat_text_size: ChatTextSize,
    #[serde(
        rename = "quickSwitchKey",
        default,
        skip_serializing_if = "QuickSwitchShortcut::is_default"
    )]
    pub quick_switch_key: QuickSwitchShortcut,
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
            motion: Motion::Reduce,
            chat_text_size: ChatTextSize::Standard,
            quick_switch_key: QuickSwitchShortcut::Default,
        })
    );
    let old = br#"{"theme":"dark","motion":"reduce"}"#;
    assert_eq!(
        serde_json::to_vec(&Appearance::decode(old).unwrap()).unwrap(),
        old
    );
    let larger = br#"{"theme":"dark","motion":"reduce","chatTextSize":"large"}"#;
    let selected = Appearance::decode(larger).unwrap();
    assert_eq!(selected.chat_text_size, ChatTextSize::Large);
    assert_eq!(serde_json::to_vec(&selected).unwrap(), larger);
    for (encoded, expected) in [
        (
            br#"{"theme":"dark","motion":"reduce","chatTextSize":"large","quickSwitchKey":"f8"}"#
                .as_slice(),
            QuickSwitchShortcut::F8,
        ),
        (
            br#"{"theme":"dark","motion":"reduce","quickSwitchKey":"off"}"#.as_slice(),
            QuickSwitchShortcut::Off,
        ),
    ] {
        let prefs = Appearance::decode(encoded).unwrap();
        assert_eq!(prefs.quick_switch_key, expected);
        assert_eq!(serde_json::to_vec(&prefs).unwrap(), encoded);
    }
    for bad in [
        br#"{"theme":"night","motion":"system"}"#.as_slice(),
        br#"{"theme":"light","motion":"allow"}"#,
        br#"{"theme":"light","motion":"system","project":"not allowed"}"#,
        br#"{"theme":"light","motion":"system","chatTextSize":18}"#,
        br#"{"theme":"light","motion":"system","chatTextSize":"18px"}"#,
        br#"{"theme":"light","motion":"system","quickSwitchKey":"ctrl+w"}"#,
        br#"{"theme":"light","motion":"system","quickSwitchKey":null}"#,
        br#"{"theme":"light","motion":"system","quickSwitchKey":"off","quickSwitchKey":"f8"}"#,
        br#"{"theme":"light","motion":"system","chatTextSize":"large","chatTextSize":"standard"}"#,
        br#"{"theme":"light"}"#,
        br#"{"theme":"light","theme":"dark","motion":"system"}"#,
        &[b' '; MAX_BYTES + 1],
    ] {
        assert!(Appearance::decode(bad).is_none());
    }
}
