//! The window a headless browser opens: maximized on the device's screen, or on the most
//! common desktop screen when no device gives one.

use std::fs;
use std::path::Path;

use serde::Deserialize;

/// A screen and the area windows may use, in CSS pixels as `window.screen` reports them and
/// a device record keeps them.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Screen {
    width: u32,
    height: u32,
    avail_left: Option<u32>,
    avail_top: Option<u32>,
    avail_width: Option<u32>,
    avail_height: Option<u32>,
    device_pixel_ratio: Option<f64>,
}

/// The desktop resolution Statcounter Global Stats counted most, at 32.21% of desktop page
/// views worldwide in November 2026, less Windows 11's 48-pixel taskbar along the bottom.
/// Detection pages count a screen with no taskbar, and a window as tall as its screen, as
/// signs of a headless browser.
const COMMON: Screen = Screen {
    width: 1920,
    height: 1080,
    avail_left: None,
    avail_top: None,
    avail_width: None,
    avail_height: Some(1032),
    device_pixel_ratio: None,
};

/// Switches for a headless window maximized on the screen the device at `device` was captured
/// on, else on [`COMMON`]: as big as the available area and at its corner. Headless Chromium
/// otherwise opens 780 by 580 at 10,10 on an 800 by 600 screen, which no desktop has.
/// `--screen-info` sets headless Chromium's own screen, in device pixels, so the window never
/// outgrows the screen it is on. Chromium itself validates the record and reports what is
/// wrong with it, so a record this cannot read falls back to [`COMMON`] silently.
pub(super) fn switches(device: Option<&Path>) -> [String; 3] {
    #[derive(Deserialize)]
    struct Device {
        screen: Option<Screen>,
    }
    let read = |path| {
        serde_json::from_slice::<Device>(&fs::read(path).ok()?)
            .ok()?
            .screen
    };
    let screen = device.and_then(read).unwrap_or(COMMON);
    let (width, height) = (f64::from(screen.width), f64::from(screen.height));
    let left = f64::from(screen.avail_left.unwrap_or(0)).min(width - 1.0);
    let top = f64::from(screen.avail_top.unwrap_or(0)).min(height - 1.0);
    let fits = |size: Option<u32>, start: f64, whole: f64| {
        size.map_or(whole - start, f64::from).min(whole - start)
    };
    let (inner_width, inner_height) = (
        fits(screen.avail_width, left, width),
        fits(screen.avail_height, top, height),
    );
    let ratio = screen
        .device_pixel_ratio
        .filter(|ratio| ratio.is_finite() && *ratio > 0.0);
    let ratio = ratio.unwrap_or(1.0);
    let pixels = |css: f64| format!("{:.0}", css * ratio);
    [
        format!(
            "--screen-info={{0,0 {}x{} devicePixelRatio={ratio} workAreaLeft={} workAreaTop={} \
             workAreaRight={} workAreaBottom={}}}",
            pixels(width),
            pixels(height),
            pixels(left),
            pixels(top),
            pixels(width - left - inner_width),
            pixels(height - top - inner_height),
        ),
        format!("--window-size={inner_width},{inner_height}"),
        format!("--window-position={left},{top}"),
    ]
}

#[cfg(test)]
mod tests {
    fn window(json: &str) -> [String; 3] {
        let seed = crate::browser::identity::random_seed();
        let path = std::env::temp_dir().join(format!("stophium-device-{seed:016x}.json"));
        std::fs::write(&path, json).unwrap();
        let switches = super::switches(Some(&path));
        std::fs::remove_file(path).unwrap();
        switches
    }

    #[test]
    fn the_window_fills_the_devices_available_area() {
        let windows = window(
            r#"{"id": "w", "screen": {"width": 1536, "height": 864, "availWidth": 1536,
                "availHeight": 816, "availLeft": 0, "availTop": 0, "devicePixelRatio": 1.25}}"#,
        );
        assert_eq!(
            windows,
            [
                "--screen-info={0,0 1920x1080 devicePixelRatio=1.25 workAreaLeft=0 workAreaTop=0 workAreaRight=0 workAreaBottom=60}",
                "--window-size=1536,816",
                "--window-position=0,0",
            ]
        );
        let mac =
            window(r#"{"id": "m", "screen": {"width": 1440, "height": 900, "availTop": 25}}"#);
        assert_eq!(
            mac[1..],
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
        assert_eq!(super::switches(None), common);
        for json in [
            r#"{"id": "x"}"#,
            "not json",
            r#"{"screen": {"height": 900}}"#,
        ] {
            assert_eq!(window(json), common, "{json}");
        }
    }
}
