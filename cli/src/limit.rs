//! `--limit`: caps on what each command of a session may spend, so one heavy page cannot stall
//! the machine. There is no daemon, so every cap holds while a command runs, and the page runs
//! unchecked between commands.

mod budget;
mod memory;
#[cfg(test)]
mod tests;

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub(crate) use budget::Budget;

const KB: u64 = 1 << 10;
const MB: u64 = 1 << 20;
const GB: u64 = 1 << 30;

/// The caps a session started with, any of them unset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Limits {
    /// How long one command may take, wall clock, from when it first reaches the browser.
    #[serde(default)]
    pub(crate) time: Option<Duration>,
    /// How many bytes the network may deliver to the command's tab during one command. Past
    /// it, the tab's later requests are refused and its loads stopped until the command ends.
    #[serde(default)]
    pub(crate) bytes: Option<u64>,
    /// How much memory, resident or swapped out, one renderer process may hold while a command
    /// runs. A renderer past it is killed, as Chromium does when a tab runs out of memory.
    #[serde(default)]
    pub(crate) memory: Option<u64>,
}

impl FromStr for Limits {
    type Err = String;

    /// Reads `time=30s,bytes=20mb,memory=1gb`, any subset in any order. Times take `ms`, `s`
    /// or `m`; sizes take `kb`, `mb` or `gb`, each 1,024 of the one before.
    fn from_str(text: &str) -> Result<Self, String> {
        let mut limits = Self::default();
        for pair in text
            .split(',')
            .map(str::trim)
            .filter(|pair| !pair.is_empty())
        {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| format!("`{pair}`: write key=value, such as time=30s"))?;
            let value = value.trim().to_ascii_lowercase();
            let size = || size(&value).ok_or_else(|| unit(pair, "kb, mb or gb"));
            match key.trim() {
                "time" => limits.time = Some(time(&value).ok_or_else(|| unit(pair, "ms, s or m"))?),
                "bytes" => limits.bytes = Some(size()?),
                "memory" => limits.memory = Some(size()?),
                other => return Err(format!("`{other}`: the limits are time, bytes and memory")),
            }
        }
        Ok(limits)
    }
}

fn unit(pair: &str, units: &str) -> String {
    format!("`{pair}`: give a whole number above 0 and one of {units}")
}

/// A positive whole number followed by one of `units`, times that unit's size.
fn amount(value: &str, units: &[(&str, u64)]) -> Option<u64> {
    let digits = value.find(|c: char| !c.is_ascii_digit())?;
    let (number, suffix) = value.split_at(digits);
    let (_, scale) = units.iter().find(|(name, _)| *name == suffix)?;
    number
        .parse::<u64>()
        .ok()?
        .checked_mul(*scale)
        .filter(|total| *total > 0)
}

fn time(value: &str) -> Option<Duration> {
    amount(value, &[("ms", 1), ("s", 1_000), ("m", 60_000)]).map(Duration::from_millis)
}

fn size(value: &str) -> Option<u64> {
    amount(value, &[("kb", KB), ("mb", MB), ("gb", GB)])
}

/// A number of bytes as `--limit` writes it: in the largest unit that divides it, else in MB.
pub(crate) struct Size(pub(crate) u64);

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            bytes if bytes % GB == 0 => write!(f, "{}gb", bytes / GB),
            bytes if bytes % MB == 0 => write!(f, "{}mb", bytes / MB),
            bytes if bytes < MB && bytes % KB == 0 => write!(f, "{}kb", bytes / KB),
            bytes => write!(
                f,
                "{:.1}mb",
                f64::from(u32::try_from(bytes / KB).unwrap_or(u32::MAX)) / 1024.0
            ),
        }
    }
}

/// A time as `--limit` writes it.
pub(crate) struct Time(pub(crate) Duration);

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ms = self.0.as_millis();
        match ms {
            ms if ms % 60_000 == 0 => write!(f, "{}m", ms / 60_000),
            ms if ms % 1_000 == 0 => write!(f, "{}s", ms / 1_000),
            ms => write!(f, "{ms}ms"),
        }
    }
}
