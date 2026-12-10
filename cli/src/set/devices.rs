//! The devices `set device` emulates: agent-browser's list, with each one's viewport and scale
//! as its browser reports them, and the model of the ones that run Chrome on Android.

use serde_json::{Value, json};

use super::{AGENT, Changes, METRICS, TOUCH};
use crate::cdp::{Connection, text};
use crate::failure::{Code, Failure, Result};

/// Each device: its name, viewport in CSS pixels, device pixels per CSS pixel, and the model
/// Chrome on Android reports for it; `None` for a device that runs Safari.
const DEVICES: &[(&str, u32, u32, f64, Option<&str>)] = &[
    ("iPhone 15", 393, 852, 3.0, None),
    ("iPhone 16", 393, 852, 3.0, None),
    ("iPhone 16 Pro", 402, 874, 3.0, None),
    ("iPhone 17", 402, 874, 3.0, None),
    ("iPad", 820, 1180, 2.0, None),
    ("iPad Pro", 1024, 1366, 2.0, None),
    ("Pixel 9", 412, 923, 2.625, Some("Pixel 9")),
    ("Galaxy S25", 360, 800, 3.0, Some("SM-S931B")),
];

/// The calls that emulate the device `name`. The user agent is Chrome's on Android at this
/// browser's own version, reduced as Chrome sends it, with the model in its client hints and
/// this browser's own brands, so the user agent and the engine agree.
pub(super) fn device(connection: &mut Connection, name: &str) -> Result<Changes> {
    let found = DEVICES
        .iter()
        .find(|(known, ..)| known.eq_ignore_ascii_case(name));
    let Some(&(device, width, height, scale, model)) = found else {
        let known: Vec<&str> = DEVICES.iter().map(|(known, ..)| *known).collect();
        let message = format!("no device `{name}`; known: {}", known.join(", "));
        return Err(Failure::new(Code::Usage, message));
    };
    let Some(model) = model else {
        let message = format!(
            "{device} runs Safari, and a page tells its engine from Chromium's, so stophium cannot \
             pass for it; `set viewport {width} {height} {scale}` emulates its viewport alone"
        );
        return Err(Failure::new(Code::Usage, message));
    };
    let version = connection.call("Browser.getVersion", json!({}), None)?;
    let own = text(&version, "/userAgent").unwrap_or_default();
    let major = own.split("Chrome/").nth(1).unwrap_or_default();
    let major = major.split('.').next().unwrap_or_default();
    let agent = json!({
        "userAgent": format!("Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like \
            Gecko) Chrome/{major}.0.0.0 Mobile Safari/537.36"),
        "platform": "Linux armv81",
        "userAgentMetadata": {"platform": "Android", "platformVersion": "15.0.0",
            "architecture": "", "model": model, "mobile": true},
    });
    let metrics = json!({"width": width, "height": height, "deviceScaleFactor": scale,
        "mobile": true, "screenWidth": width, "screenHeight": height});
    let touch: Value = json!({"enabled": true, "maxTouchPoints": 5});
    let text = format!("device {device}: {width}x{height} at {scale}x, touch, Chrome on Android");
    let changes = vec![
        (METRICS, Some(metrics)),
        (TOUCH, Some(touch)),
        (AGENT, Some(agent)),
    ];
    Ok(("device", text, changes))
}
