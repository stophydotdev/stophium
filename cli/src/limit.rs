//! `--limit`: caps on what each command of a session may spend, so one heavy page cannot stall
//! the machine. There is no daemon, so every cap holds while a command runs, and the page runs
//! unchecked between commands.

mod budget;
#[cfg(test)]
mod tests;

use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub(crate) use budget::Budget;

const SIZES: [(&str, u64); 3] = [("gb", 1 << 30), ("mb", 1 << 20), ("kb", 1 << 10)];
const TIMES: [(&str, u64); 3] = [("m", 60_000), ("s", 1_000), ("ms", 1)];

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
            let wrong = || format!("`{pair}`: write key=value, such as time=30s");
            let (key, value) = pair.split_once('=').ok_or_else(wrong)?;
            let (units, names) = match key.trim() {
                "time" => (TIMES, "ms, s or m"),
                _ => (SIZES, "kb, mb or gb"),
            };
            let value = amount(&value.trim().to_ascii_lowercase(), &units);
            let value = value
                .ok_or_else(|| format!("`{pair}`: give a whole number above 0 and one of {names}"));
            match key.trim() {
                "time" => limits.time = Some(Duration::from_millis(value?)),
                "bytes" => limits.bytes = Some(value?),
                "memory" => limits.memory = Some(value?),
                other => return Err(format!("`{other}`: the limits are time, bytes and memory")),
            }
        }
        Ok(limits)
    }
}

/// A whole number above 0 followed by one of `units`, times that unit's size.
fn amount(value: &str, units: &[(&str, u64)]) -> Option<u64> {
    let (number, suffix) = value.split_at(value.find(|c: char| !c.is_ascii_digit())?);
    let (_, scale) = units.iter().find(|(name, _)| *name == suffix)?;
    let total = number.parse::<u64>().ok()?.checked_mul(*scale)?;
    (total > 0).then_some(total)
}

/// `amount` as `--limit` writes it: in the largest of `units` that divides it. A size no unit
/// divides, or that only `kb` divides past a megabyte, is written in MB with one decimal.
fn written(amount: u64, units: &[(&str, u64)]) -> String {
    let unit = units.iter().find(|(name, scale)| {
        amount.is_multiple_of(*scale) && !(*name == "kb" && amount >= 1 << 20)
    });
    match unit {
        Some((name, scale)) => format!("{}{name}", amount / scale),
        None => format!(
            "{:.1}mb",
            f64::from(u32::try_from(amount >> 10).unwrap_or(u32::MAX)) / 1024.0
        ),
    }
}
