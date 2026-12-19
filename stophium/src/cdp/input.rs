mod keyboard;
mod keys;

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cdp::frame::Frame;
use crate::failure::Result;

/// The force sent while a button is down. A mouse senses no pressure, so Pointer Events
/// report 0.5 for it while a button is pressed; CDP's own default reports 0.
const PRESSED_FORCE: f64 = 0.5;
/// Pixels one notch of a mouse wheel scrolls in Chrome on Windows.
const NOTCH: f64 = 100.0;
const MAX_NOTCHES: f64 = 50.0;
const SCATTER: f64 = 0.35;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Point {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

/// A mouse button, named in events as it is on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
pub(crate) enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

impl Button {
    fn bit(self) -> u8 {
        match self {
            Self::Left => 1,
            Self::Right => 2,
            Self::Middle => 4,
        }
    }
}

/// The mouse and keyboard for one command. Events go through `Input.dispatchMouseEvent` and
/// `Input.dispatchKeyEvent` on the tab, so the page sees them as trusted, like a person's.
/// Points are in the tab's viewport.
pub(crate) struct Hand {
    pub(crate) mouse: Point,
    pub(crate) held: Option<Button>,
    pub(crate) keys: Vec<String>,
    /// Device pixels per CSS pixel, read once the mouse is first used. A real pointer only
    /// ever lands on whole device pixels.
    scale: Option<f64>,
    rng: u64,
}

impl Hand {
    pub(crate) fn new(frame: &mut Frame, last: Option<(Point, Option<Button>)>) -> Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| u64::from(since.subsec_nanos()));
        let mut hand = Self {
            mouse: Point { x: 0.0, y: 0.0 },
            held: None,
            keys: Vec::new(),
            scale: None,
            rng: (crate::browser::identity::random_seed() ^ nanos) | 1,
        };
        let (mouse, held) = if let Some(last) = last {
            last
        } else {
            let viewport = frame.viewport()?;
            let start = Point {
                x: viewport.width.min(2_000.0) * hand.between(0.3, 0.7),
                y: viewport.height.min(2_000.0) * hand.between(0.5, 0.9),
            };
            (frame.in_tab(start)?, None)
        };
        (hand.mouse, hand.held) = (mouse, held);
        Ok(hand)
    }

    fn scale(&mut self, frame: &mut Frame) -> Result<f64> {
        if let Some(scale) = self.scale {
            return Ok(scale);
        }
        let scale = pixel_ratio(frame)?;
        self.know_scale(scale);
        Ok(scale)
    }

    pub(crate) fn know_scale(&mut self, scale: f64) {
        if self.scale.is_none() {
            (self.scale, self.mouse) = (Some(scale), on_pixel(self.mouse, scale));
        }
    }

    pub(crate) fn move_to(&mut self, frame: &mut Frame, to: Point) -> Result<()> {
        let moved = self.moved(frame, to)?;
        frame.top_call("Input.dispatchMouseEvent", moved)?;
        Ok(())
    }

    pub(crate) fn move_sending(&mut self, frame: &mut Frame, to: Point) -> Result<()> {
        let moved = self.moved(frame, to)?;
        frame.top_send("Input.dispatchMouseEvent", moved)
    }

    fn moved(&mut self, frame: &mut Frame, to: Point) -> Result<Value> {
        let point = on_pixel(to, self.scale(frame)?);
        let button = self.held.map_or(json!("none"), |held| json!(held));
        let buttons = self.held.map_or(0, Button::bit);
        let moved = json!({"type": "mouseMoved", "x": point.x, "y": point.y, "button": button});
        self.mouse = point;
        Ok(self.mouse_event(moved, buttons))
    }

    pub(crate) fn aim(&mut self) -> Point {
        Point {
            x: self.scatter(),
            y: self.scatter(),
        }
    }

    pub(crate) fn clicks(&mut self, frame: &mut Frame, count: u8) -> Result<()> {
        self.scale(frame)?;
        let events = (1..=count).flat_map(|click| {
            let pressed = self.pressed(Button::Left, click);
            [pressed, self.released(Button::Left, click)]
        });
        let calls = events.map(|event| ("Input.dispatchMouseEvent", event));
        frame.top_calls(calls.collect())
    }

    pub(crate) fn down(&mut self, frame: &mut Frame, button: Button, count: u8) -> Result<()> {
        self.scale(frame)?;
        let pressed = self.pressed(button, count);
        frame.top_call("Input.dispatchMouseEvent", pressed)?;
        Ok(())
    }

    pub(crate) fn up(&mut self, frame: &mut Frame, button: Button, count: u8) -> Result<()> {
        self.scale(frame)?;
        let released = self.released(button, count);
        frame.top_call("Input.dispatchMouseEvent", released)?;
        Ok(())
    }

    fn pressed(&mut self, button: Button, count: u8) -> Value {
        self.held = Some(button);
        let pressed = self.button_event("mousePressed", button, count);
        self.mouse_event(pressed, button.bit())
    }

    fn released(&mut self, button: Button, count: u8) -> Value {
        self.held = None;
        let released = self.button_event("mouseReleased", button, count);
        self.mouse_event(released, 0)
    }

    fn button_event(&self, kind: &str, button: Button, count: u8) -> Value {
        let (x, y) = (self.mouse.x, self.mouse.y);
        json!({"type": kind, "x": x, "y": y, "button": button, "clickCount": count})
    }

    fn mouse_event(&self, mut event: Value, buttons: u8) -> Value {
        if let Some(fields) = event.as_object_mut() {
            fields.insert("buttons".to_owned(), buttons.into());
            fields.insert("modifiers".to_owned(), self.modifiers().into());
            let force = self
                .held
                .map(|_| ("force".to_owned(), PRESSED_FORCE.into()));
            fields.extend(force);
        }
        event
    }

    /// Turns the wheel where the mouse is by the whole number of notches nearest each delta:
    /// at least one for a delta that is not zero, and at most [`MAX_NOTCHES`]. Each notch waits
    /// for the one before to land: Chromium merges wheel events that queue up, and the page
    /// would see one event of several notches.
    pub(crate) fn wheel(&mut self, frame: &mut Frame, delta_x: f64, delta_y: f64) -> Result<()> {
        let (across, down) = (notches(delta_x), notches(delta_y));
        self.scale(frame)?;
        let mut turned = 0.0;
        while turned < across.abs().max(down.abs()) {
            let (x, y) = (self.mouse.x, self.mouse.y);
            let (step_x, step_y) = (notch(across, turned), notch(down, turned));
            let wheel = json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": step_x,
                "deltaY": step_y, "modifiers": self.modifiers()});
            frame.top_call("Input.dispatchMouseEvent", wheel)?;
            turned += 1.0;
        }
        Ok(())
    }

    fn between(&mut self, low: f64, high: f64) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        let bits = u32::try_from(self.rng >> 32).unwrap_or(0);
        low + (high - low) * f64::from(bits) / f64::from(u32::MAX)
    }

    fn scatter(&mut self) -> f64 {
        let (radius, turn) = (self.between(f64::EPSILON, 1.0), self.between(0.0, 1.0));
        let normal = (-2.0 * radius.ln()).sqrt() * (std::f64::consts::TAU * turn).cos();
        (normal * SCATTER).clamp(-1.0, 1.0)
    }
}

fn notches(delta: f64) -> f64 {
    if delta == 0.0 {
        return 0.0;
    }
    (delta.abs() / NOTCH)
        .round()
        .clamp(1.0, MAX_NOTCHES)
        .copysign(delta)
}

fn notch(notches: f64, turned: f64) -> f64 {
    if turned < notches.abs() {
        NOTCH.copysign(notches)
    } else {
        0.0
    }
}

fn on_pixel(point: Point, scale: f64) -> Point {
    Point {
        x: (point.x * scale).round() / scale,
        y: (point.y * scale).round() / scale,
    }
}

/// Device pixels per CSS pixel in the tab, to two places as device scale factors are; 1 when
/// Chromium does not say.
fn pixel_ratio(frame: &mut Frame) -> Result<f64> {
    let metrics = frame.top_call("Page.getLayoutMetrics", json!({}))?;
    Ok(ratio_of(&metrics))
}

pub(crate) fn ratio_of(metrics: &Value) -> f64 {
    let width = |name: &str| {
        let width = metrics.pointer(&format!("/{name}/clientWidth"));
        width.and_then(Value::as_f64).filter(|width| *width > 0.0)
    };
    width("visualViewport")
        .zip(width("cssVisualViewport"))
        .map_or(1.0, |(device, css)| (device / css * 100.0).round() / 100.0)
}

#[cfg(test)]
mod tests {
    use super::{Point, notches, on_pixel};

    #[test]
    fn the_wheel_turns_whole_notches_and_the_pointer_lands_on_pixels() {
        let turns = [0.0, 30.0, 250.0, -300.0, 99_999.0].map(notches);
        assert_eq!(turns, [0.0, 1.0, 3.0, -3.0, 50.0]);
        let point = Point { x: 100.3, y: 50.55 };
        assert_eq!(on_pixel(point, 1.0), Point { x: 100.0, y: 51.0 });
        assert_eq!(on_pixel(point, 1.25), Point { x: 100.0, y: 50.4 });
    }
}
