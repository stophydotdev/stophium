//! The window a headless browser opens: maximized on the persona's screen, or on the most
//! common desktop screen when no persona gives one.

use std::fs;
use std::path::Path;

use serde::Deserialize;

/// A screen and the area windows may use, in CSS pixels as `window.screen` reports them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Screen {
    width: f64,
    height: f64,
    avail_left: f64,
    avail_top: f64,
    avail_width: f64,
    avail_height: f64,
    pixel_ratio: f64,
}

/// The desktop resolution Statcounter Global Stats counted most, at 32.21% of desktop page
/// views worldwide in November 2026, less Windows 11's 48-pixel taskbar along the bottom.
/// Detection pages count a screen with no taskbar, and a window as tall as its screen, as
/// signs of a headless browser.
const COMMON: Screen = Screen {
    width: 1920.0,
    height: 1080.0,
    avail_left: 0.0,
    avail_top: 0.0,
    avail_width: 1920.0,
    avail_height: 1032.0,
    pixel_ratio: 1.0,
};

/// The persona fields this reads. Chromium itself validates the record and reports what is
/// wrong with it, so a record this cannot read falls back to [`COMMON`] silently.
#[derive(Deserialize)]
struct Persona {
    screen: Option<Captured>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Captured {
    width: Option<u32>,
    height: Option<u32>,
    avail_left: Option<u32>,
    avail_top: Option<u32>,
    avail_width: Option<u32>,
    avail_height: Option<u32>,
    device_pixel_ratio: Option<f64>,
}

impl Screen {
    /// The screen the persona at `persona` was captured on, or [`COMMON`].
    pub(super) fn of(persona: Option<&Path>) -> Self {
        persona
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str::<Persona>(&text).ok())
            .and_then(|persona| persona.screen)
            .and_then(Self::captured)
            .unwrap_or(COMMON)
    }

    fn captured(screen: Captured) -> Option<Self> {
        let (width, height) = (f64::from(screen.width?), f64::from(screen.height?));
        let avail_left = f64::from(screen.avail_left.unwrap_or(0)).min(width - 1.0);
        let avail_top = f64::from(screen.avail_top.unwrap_or(0)).min(height - 1.0);
        let fits = |size: Option<u32>, start: f64, whole: f64| {
            size.map_or(whole - start, f64::from).min(whole - start)
        };
        Some(Self {
            width,
            height,
            avail_left,
            avail_top,
            avail_width: fits(screen.avail_width, avail_left, width),
            avail_height: fits(screen.avail_height, avail_top, height),
            pixel_ratio: screen
                .device_pixel_ratio
                .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
                .unwrap_or(1.0),
        })
    }

    /// Switches for a window maximized on this screen: as big as the available area and at
    /// its corner. Headless Chromium otherwise opens 780 by 580 at 10,10 on an 800 by 600
    /// screen, which no desktop has. `--screen-info` sets headless Chromium's own screen, in
    /// device pixels, so the window never outgrows the screen it is on.
    pub(super) fn switches(&self) -> [String; 3] {
        let device = |css: f64| format!("{:.0}", css * self.pixel_ratio);
        let right = self.width - self.avail_left - self.avail_width;
        let bottom = self.height - self.avail_top - self.avail_height;
        [
            format!(
                "--screen-info={{0,0 {}x{} devicePixelRatio={} workAreaLeft={} workAreaTop={} workAreaRight={} workAreaBottom={}}}",
                device(self.width),
                device(self.height),
                self.pixel_ratio,
                device(self.avail_left),
                device(self.avail_top),
                device(right),
                device(bottom),
            ),
            format!("--window-size={},{}", self.avail_width, self.avail_height),
            format!("--window-position={},{}", self.avail_left, self.avail_top),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::Screen;

    fn persona(json: &str) -> Screen {
        let path = std::env::temp_dir().join(format!(
            "stophium-persona-{:016x}.json",
            crate::identity::random_seed()
        ));
        std::fs::write(&path, json).unwrap();
        let screen = Screen::of(Some(&path));
        std::fs::remove_file(path).unwrap();
        screen
    }

    #[test]
    fn the_window_fills_the_personas_available_area() {
        let windows = persona(
            r#"{"id": "w", "screen": {"width": 1536, "height": 864, "availWidth": 1536,
                "availHeight": 816, "availLeft": 0, "availTop": 0, "devicePixelRatio": 1.25}}"#,
        );
        assert_eq!(
            windows.switches(),
            [
                "--screen-info={0,0 1920x1080 devicePixelRatio=1.25 workAreaLeft=0 workAreaTop=0 workAreaRight=0 workAreaBottom=60}",
                "--window-size=1536,816",
                "--window-position=0,0",
            ]
        );
        let mac =
            persona(r#"{"id": "m", "screen": {"width": 1440, "height": 900, "availTop": 25}}"#);
        assert_eq!(
            mac.switches()[1..],
            ["--window-size=1440,875", "--window-position=0,25"]
        );
    }

    #[test]
    fn without_a_screen_the_window_fills_a_common_desktop() {
        let common = [
            "--screen-info={0,0 1920x1080 devicePixelRatio=1 workAreaLeft=0 workAreaTop=0 workAreaRight=0 workAreaBottom=48}",
            "--window-size=1920,1032",
            "--window-position=0,0",
        ];
        assert_eq!(Screen::of(None).switches(), common);
        assert_eq!(persona(r#"{"id": "x"}"#).switches(), common);
        assert_eq!(persona("not json").switches(), common);
    }
}
