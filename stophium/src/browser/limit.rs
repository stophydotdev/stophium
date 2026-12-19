mod budget;
#[cfg(test)]
mod tests;

use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub(crate) use budget::Budget;

pub(crate) const SIZES: [(&str, u64); 3] = [("gb", 1 << 30), ("mb", 1 << 20), ("kb", 1 << 10)];
const TIMES: [(&str, u64); 3] = [("m", 60_000), ("s", 1_000), ("ms", 1)];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Limits {
    #[serde(default)]
    pub(crate) time: Option<Duration>,
    #[serde(default)]
    pub(crate) bytes: Option<u64>,
    #[serde(default)]
    pub(crate) memory: Option<u64>,
}

impl FromStr for Limits {
    type Err = String;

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
            let value = amount(&value.trim().to_ascii_lowercase(), &units).filter(|n| *n > 0);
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

pub(crate) fn amount(value: &str, units: &[(&str, u64)]) -> Option<u64> {
    let (number, suffix) = value.split_at(value.find(|c: char| !c.is_ascii_digit())?);
    let (_, scale) = units.iter().find(|(name, _)| *name == suffix)?;
    number.parse::<u64>().ok()?.checked_mul(*scale)
}

pub(crate) fn written(amount: u64, units: &[(&str, u64)]) -> String {
    let unit = units.iter().find(|(name, scale)| {
        amount.is_multiple_of(*scale) && !(*name == "kb" && amount >= 1 << 20)
    });
    let Some((name, scale)) = unit else {
        let kb = f64::from(u32::try_from(amount >> 10).unwrap_or(u32::MAX));
        return format!("{:.1}mb", kb / 1024.0);
    };
    format!("{}{name}", amount / scale)
}
