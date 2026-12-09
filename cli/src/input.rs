//! Real input: trusted mouse and keyboard events, paced like a person's. [`pace`] holds the
//! numbers to tune; [`keyboard`] holds the keyboard's half of the hand, and [`keys`] the keys.

mod keyboard;
mod keys;
mod pace;

use std::thread;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::failure::Result;
use crate::frame::Frame;
use pace::{MAX_NOTCHES, NOTCH, Rng};

/// The force sent while a button is down. A mouse senses no pressure, so Pointer Events
/// report 0.5 for it while a button is pressed; CDP's own default reports 0.
const PRESSED_FORCE: f64 = 0.5;

/// A point in the frame's viewport, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Point {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

/// How fast a session's hand moves. Either way every event is trusted and comes in a
/// person's order: a move before each press, one key event per character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Pace {
    /// Curved moves and typing at a person's speed, for pages that time their visitors.
    #[default]
    Human,
    /// The same events with pauses of a few milliseconds, for pages that do not.
    Fast,
}

/// A mouse button, named in events as it is on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum, Serialize, Deserialize)]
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
    /// Where the mouse is now. Saved in the session so the next command starts here.
    pub(crate) mouse: Point,
    /// The button held down, which stays held between commands until `mouse up`.
    pub(crate) held: Option<Button>,
    /// The keys held down, by name, which stay held between commands until `keyup`. Held
    /// modifiers go with every mouse and key event, as Shift does with a click.
    pub(crate) keys: Vec<String>,
    /// Device pixels per CSS pixel. A real pointer only ever lands on whole device pixels.
    scale: f64,
    rng: Rng,
}

impl Hand {
    /// A hand whose mouse is where the last command left it, holding what it held, or
    /// somewhere in the frame when no command moved it on this tab.
    pub(crate) fn new(
        frame: &mut Frame,
        last: Option<(Point, Option<Button>)>,
        pace: Pace,
    ) -> Result<Self> {
        let mut rng = Rng::new(pace);
        let scale = pixel_ratio(frame)?;
        let (mouse, held) = if let Some(last) = last {
            last
        } else {
            let viewport = frame.viewport()?;
            let start = Point {
                x: viewport.width.min(2_000.0) * rng.between(0.3, 0.7),
                y: viewport.height.min(2_000.0) * rng.between(0.5, 0.9),
            };
            (frame.in_tab(start)?, None)
        };
        let mouse = on_pixel(mouse, scale);
        Ok(Self {
            mouse,
            held,
            keys: Vec::new(),
            scale,
            rng,
        })
    }

    /// Moves the mouse to `to` along a curved path.
    pub(crate) fn move_to(&mut self, frame: &mut Frame, to: Point) -> Result<()> {
        for (point, pause) in pace::path(self.mouse, to, &mut self.rng) {
            let point = on_pixel(point, self.scale);
            thread::sleep(pause);
            let button = self.held.map_or(json!("none"), |held| json!(held));
            let buttons = self.held.map_or(0, Button::bit);
            let moved = json!({"type": "mouseMoved", "x": point.x, "y": point.y, "button": button});
            self.send(frame, moved, buttons)?;
            self.mouse = point;
        }
        Ok(())
    }

    /// Where in an element the next press lands, as a share of the way from its middle to
    /// each edge, from -1 to 1. People aim for the middle and land around it, never twice on
    /// the same pixel.
    pub(crate) fn aim(&mut self) -> Point {
        Point {
            x: self.rng.scatter(),
            y: self.rng.scatter(),
        }
    }

    /// Rests a moment, then clicks where the mouse is `count` times: twice is a double click.
    pub(crate) fn clicks(&mut self, frame: &mut Frame, count: u8) -> Result<()> {
        thread::sleep(self.rng.pause(40.0, 110.0));
        (1..=count).try_for_each(|click| self.click(frame, click))
    }

    /// One press and release of the left button; the `count`th in a row pauses first.
    fn click(&mut self, frame: &mut Frame, count: u8) -> Result<()> {
        if count > 1 {
            thread::sleep(self.rng.pause(70.0, 130.0));
        }
        self.down(frame, Button::Left, count)?;
        thread::sleep(self.rng.pause(45.0, 110.0));
        self.up(frame, Button::Left, count)
    }

    /// Presses `button` where the mouse is, the `count`th time in a row.
    pub(crate) fn down(&mut self, frame: &mut Frame, button: Button, count: u8) -> Result<()> {
        self.held = Some(button);
        let pressed = self.button_event("mousePressed", button, count);
        self.send(frame, pressed, button.bit())
    }

    /// Releases `button` where the mouse is, the `count`th time in a row.
    pub(crate) fn up(&mut self, frame: &mut Frame, button: Button, count: u8) -> Result<()> {
        self.held = None;
        let released = self.button_event("mouseReleased", button, count);
        self.send(frame, released, 0)
    }

    fn button_event(&self, kind: &str, button: Button, count: u8) -> Value {
        let (x, y) = (self.mouse.x, self.mouse.y);
        json!({"type": kind, "x": x, "y": y, "button": button, "clickCount": count})
    }

    /// Sends a mouse event with the `buttons` held, and the force of a held button when one is.
    fn send(&self, frame: &mut Frame, mut event: Value, buttons: u8) -> Result<()> {
        if let Some(fields) = event.as_object_mut() {
            fields.insert("buttons".to_owned(), buttons.into());
            fields.insert("modifiers".to_owned(), self.modifiers().into());
            let force = self
                .held
                .map(|_| ("force".to_owned(), PRESSED_FORCE.into()));
            fields.extend(force);
        }
        frame.top_call("Input.dispatchMouseEvent", event)?;
        Ok(())
    }

    /// Turns the wheel where the mouse is by the whole number of notches nearest each delta:
    /// at least one for a delta that is not zero, and at most [`MAX_NOTCHES`].
    pub(crate) fn wheel(&mut self, frame: &mut Frame, delta_x: f64, delta_y: f64) -> Result<()> {
        let (across, down) = (notches(delta_x), notches(delta_y));
        let mut turned = 0.0;
        while turned < across.abs().max(down.abs()) {
            let (x, y) = (self.mouse.x, self.mouse.y);
            let (step_x, step_y) = (notch(across, turned), notch(down, turned));
            let wheel = json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": step_x,
                "deltaY": step_y, "modifiers": self.modifiers()});
            frame.top_call("Input.dispatchMouseEvent", wheel)?;
            turned += 1.0;
            thread::sleep(self.rng.pause(30.0, 90.0));
        }
        Ok(())
    }
}

/// How many notches of the wheel come closest to `delta` pixels, signed.
fn notches(delta: f64) -> f64 {
    if delta == 0.0 {
        return 0.0;
    }
    (delta.abs() / NOTCH)
        .round()
        .clamp(1.0, MAX_NOTCHES)
        .copysign(delta)
}

/// The pixels the notch after `turned` others scrolls, on the way to `notches` notches.
fn notch(notches: f64, turned: f64) -> f64 {
    if turned < notches.abs() {
        NOTCH.copysign(notches)
    } else {
        0.0
    }
}

/// `point` moved to the nearest whole device pixel.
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
    let width = |name: &str| {
        let width = metrics.pointer(&format!("/{name}/clientWidth"));
        width.and_then(Value::as_f64).filter(|width| *width > 0.0)
    };
    Ok(width("visualViewport")
        .zip(width("cssVisualViewport"))
        .map_or(1.0, |(device, css)| (device / css * 100.0).round() / 100.0))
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
