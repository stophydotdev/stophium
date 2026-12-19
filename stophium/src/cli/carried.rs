use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::cdp::World;
use crate::cdp::input::{Button, Point};
use crate::cli::overrides::Overrides;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Carried {
    #[serde(default)]
    pub(crate) mouse: Option<Pointer>,
    #[serde(default)]
    pub(crate) frames: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) dialogs: Vec<Answer>,
    #[serde(default, skip_serializing_if = "Overrides::is_empty")]
    pub(crate) overrides: Overrides,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) worlds: Vec<World>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pointer {
    pub(crate) tab: String,
    pub(crate) at: Point,
    pub(crate) held: Option<Button>,
    #[serde(default)]
    pub(crate) keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Answer {
    pub(crate) accept: bool,
    pub(crate) text: Option<String>,
}
