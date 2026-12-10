//! Chrome stable releases from Google's Version History API, and how long stable has been ahead of a version.

use std::fmt;

use serde::Deserialize;

const SECONDS_PER_DAY: i64 = 86_400;

/// A Chrome version compared component by component: major, minor, build, patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Version([u64; 4]);

impl Version {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let bad = || format!("{text:?} is not a four part version like 158.0.8127.107");
        let parts = text
            .trim()
            .split('.')
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| bad())?;
        <[u64; 4]>::try_from(parts).map(Self).map_err(|_| bad())
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, build, patch] = self.0;
        write!(formatter, "{major}.{minor}.{build}.{patch}")
    }
}

/// How long stable has been ahead of our version.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Behind {
    pub(crate) since: String,
    pub(crate) days: i64,
}

/// Our version set against the newest stable release.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Comparison {
    pub(crate) ours: Version,
    pub(crate) stable: Version,
    pub(crate) stable_since: String,
    pub(crate) behind: Option<Behind>,
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    releases: Vec<Release>,
}

#[derive(Deserialize)]
struct Release {
    version: String,
    serving: Serving,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Serving {
    start_time: String,
}

/// Compares `ours` with the stable releases in one API page.
///
/// Days behind count from the first release newer than `ours` that started serving, so they
/// measure how long stable has been ahead. A page that stops short of that release undercounts.
pub(crate) fn compare(page: &str, ours: Version, now: i64) -> Result<Comparison, String> {
    let page: Page = serde_json::from_str(page).map_err(|error| format!("releases: {error}"))?;
    let mut releases = Vec::new();
    for release in &page.releases {
        let start = unix_seconds(&release.serving.start_time)?;
        releases.push((
            Version::parse(&release.version)?,
            start,
            &release.serving.start_time,
        ));
    }
    let (stable, _, stable_since) = releases
        .iter()
        .max_by_key(|(version, start, _)| (*version, *start))
        .ok_or("the releases list is empty")?;
    let behind = releases
        .iter()
        .filter(|(version, _, _)| *version > ours)
        .min_by_key(|(_, start, _)| *start)
        .map(|(_, start, text)| Behind {
            since: (*text).clone(),
            days: ((now - start) / SECONDS_PER_DAY).max(0),
        });
    Ok(Comparison {
        ours,
        stable: *stable,
        stable_since: (*stable_since).clone(),
        behind,
    })
}

/// Seconds since the Unix epoch for an RFC 3339 UTC timestamp such as `2026-12-08T19:47:09.111927Z`.
fn unix_seconds(text: &str) -> Result<i64, String> {
    let bad = || format!("{text:?} is not an RFC 3339 UTC timestamp");
    let (date, time) = text.split_once('T').ok_or_else(bad)?;
    let time = time.strip_suffix('Z').ok_or_else(bad)?;
    let time = time.split_once('.').map_or(time, |(whole, _)| whole);
    let number = |part: &str| part.parse::<i64>().map_err(|_| bad());
    let date = date.split('-').map(number).collect::<Result<Vec<_>, _>>()?;
    let time = time.split(':').map(number).collect::<Result<Vec<_>, _>>()?;
    let (&[year, month, day], &[hour, minute, second]) = (date.as_slice(), time.as_slice()) else {
        return Err(bad());
    };
    Ok(days_from_civil(year, month, day) * SECONDS_PER_DAY + hour * 3600 + minute * 60 + second)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::{Behind, Version, compare, unix_seconds};

    const PAGE: &str = r#"{"releases":[
        {"version":"159.0.8154.58","serving":{"startTime":"2026-12-08T19:47:09.111927Z"}},
        {"version":"158.0.8127.107","serving":{"startTime":"2026-12-01T19:42:46.722360Z","endTime":"2026-12-08T19:47:09.111927Z"}},
        {"version":"158.0.8127.88","serving":{"startTime":"2026-11-23T20:45:37.426203Z"}}
    ],"nextPageToken":"1"}"#;
    const DAY: i64 = 86_400;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn versions_compare_by_number_not_text() {
        assert!(version("158.0.8127.107") > version("158.0.8127.88"));
        assert!(version("159.0.1.0") > version("158.9.9999.9999"));
        assert_eq!(version("158.0.8127.107").to_string(), "158.0.8127.107");
        assert!(Version::parse("158.0.8127").is_err());
        assert!(Version::parse("158.0.8127.x").is_err());
    }

    #[test]
    fn timestamps_become_unix_seconds() {
        assert_eq!(unix_seconds("1970-01-01T00:00:00Z"), Ok(0));
        assert_eq!(
            unix_seconds("2026-12-08T19:47:09.111927Z"),
            Ok(1_796_759_229)
        );
        assert_eq!(unix_seconds("2024-02-29T00:00:01Z"), Ok(1_709_164_801));
        assert!(unix_seconds("2026-12-08T19:47:09+01:00").is_err());
    }

    #[test]
    fn days_count_from_the_first_newer_release_not_the_age_of_our_version() {
        let now = unix_seconds("2026-12-16T20:00:00Z").unwrap();
        let comparison = compare(PAGE, version("158.0.8127.107"), now).unwrap();
        assert_eq!(comparison.stable, version("159.0.8154.58"));
        assert_eq!(
            comparison.behind,
            Some(Behind {
                since: "2026-12-08T19:47:09.111927Z".to_owned(),
                days: 8,
            })
        );
        let older = compare(PAGE, version("158.0.8127.88"), now).unwrap();
        assert_eq!(older.behind.map(|behind| behind.days), Some(15));
    }

    #[test]
    fn current_or_ahead_is_zero_days_behind() {
        let now = unix_seconds("2026-12-16T20:00:00Z").unwrap();
        assert_eq!(
            compare(PAGE, version("159.0.8154.58"), now).unwrap().behind,
            None
        );
        assert_eq!(
            compare(PAGE, version("160.0.0.0"), now).unwrap().behind,
            None
        );
    }

    #[test]
    fn a_clock_before_the_release_never_goes_negative() {
        let now = unix_seconds("2026-12-08T00:00:00Z").unwrap() - DAY;
        let behind = compare(PAGE, version("158.0.8127.107"), now)
            .unwrap()
            .behind;
        assert_eq!(behind.map(|behind| behind.days), Some(0));
    }

    #[test]
    fn a_page_without_releases_is_an_error() {
        assert!(compare("{}", version("158.0.8127.107"), 0).is_err());
        assert!(compare("not json", version("158.0.8127.107"), 0).is_err());
    }
}
