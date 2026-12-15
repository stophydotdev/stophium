//! Capturing a whole page: scrolling it through so lazy content loads, then sizing the capture.
//! Scrolling is wheel events through `Input`, as a reader does it; no script runs in the page.

use std::thread::sleep;
use std::time::Duration;

use serde_json::json;
use stophium_core::screenshot::{
    MAX_BYTES, MAX_STEPS, capture_height, scroll_offsets, shrink_height,
};

use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};
use crate::tab::Attached;

/// How long lazy content gets to start loading after each scroll, and how long the page's own
/// scroll handlers get to put things back once it is at the top again.
const SETTLE: Duration = Duration::from_millis(250);
const FINISH: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(60);
/// Wheel turns beyond one per viewport of distance, for scrolls that fall short.
const SCROLL_TRIES: usize = 5;
/// How many polls a scroll gets to arrive, and how many polls without movement count as stopped:
/// a wheel's animation can take a few frames to start.
const ARRIVE_POLLS: usize = 25;
const STILL_POLLS: usize = 4;
/// How many times a page that grows as it scrolls gets scrolled through again.
const PASSES: usize = 3;

/// The page and its viewport, in CSS pixels.
#[derive(Debug, Clone, Copy)]
pub(super) struct Metrics {
    pub(super) width: f64,
    pub(super) height: f64,
    viewport_width: f64,
    viewport_height: f64,
    scrolled: f64,
}

pub(super) fn metrics(connection: &mut Connection, tab: &Attached) -> Result<Metrics> {
    let reply = connection.call("Page.getLayoutMetrics", json!({}), Some(&tab.session))?;
    let size = |pointer: &str| reply.pointer(pointer)?.as_f64();
    let read = || {
        Some(Metrics {
            width: size("/cssContentSize/width")?,
            height: size("/cssContentSize/height")?,
            viewport_width: size("/cssLayoutViewport/clientWidth")?,
            viewport_height: size("/cssLayoutViewport/clientHeight")?,
            scrolled: size("/cssLayoutViewport/pageY")?,
        })
    };
    read().ok_or_else(|| Failure::new(Code::Protocol, "Page.getLayoutMetrics returned no size"))
}

/// Scrolls the page through from the top, a viewport at a time, so content that loads when it
/// comes into view does, then back to where it was. Returns the page's metrics after.
pub(super) fn load_everything(connection: &mut Connection, tab: &Attached) -> Result<Metrics> {
    let start = metrics(connection, tab)?;
    if start.scrolled >= 1.0 {
        scroll_to(connection, tab, 0.0)?;
        sleep(SETTLE);
    }
    let mut page = metrics(connection, tab)?;
    for _ in 0..PASSES {
        let offsets = scroll_offsets(whole(page.height), whole(page.viewport_height));
        for offset in offsets
            .into_iter()
            .filter(|&y| f64::from(y) > page.scrolled)
        {
            scroll_to(connection, tab, f64::from(offset))?;
            sleep(SETTLE);
        }
        let after = metrics(connection, tab)?;
        if after.height <= page.height {
            break;
        }
        page = after;
    }
    scroll_to(connection, tab, start.scrolled)?;
    sleep(FINISH);
    metrics(connection, tab)
}

/// Turns the wheel until the page is at `target`, or stops short of it, waiting out smooth
/// scrolling. Chromium moves a page at most one viewport per wheel event, so each turn is at most
/// one viewport.
fn scroll_to(connection: &mut Connection, tab: &Attached, target: f64) -> Result<()> {
    for _ in 0..MAX_STEPS + SCROLL_TRIES {
        let now = metrics(connection, tab)?;
        let reach = now.viewport_height.max(1.0);
        let delta = (target - now.scrolled).clamp(-reach, reach);
        if delta.abs() < 1.0 {
            break;
        }
        let wheel = json!({"type": "mouseWheel", "x": now.viewport_width / 2.0,
            "y": now.viewport_height / 2.0, "deltaX": 0, "deltaY": delta});
        connection.call("Input.dispatchMouseEvent", wheel, Some(&tab.session))?;
        let at = arrive(connection, tab, now.scrolled, now.scrolled + delta)?;
        if (at - now.scrolled).abs() < 0.5 {
            break;
        }
    }
    Ok(())
}

/// Waits until a scroll from `from` reaches `target`, or stops moving short of it, as at the end
/// of the page, and returns where the page is.
fn arrive(connection: &mut Connection, tab: &Attached, from: f64, target: f64) -> Result<f64> {
    let (mut last, mut still) = (from, 0);
    for _ in 0..ARRIVE_POLLS {
        sleep(POLL);
        let at = metrics(connection, tab)?.scrolled;
        still = if (at - last).abs() < 0.5 {
            still + 1
        } else {
            0
        };
        last = at;
        if (at - target).abs() < 1.0 || still >= STILL_POLLS {
            break;
        }
    }
    Ok(last)
}

/// A PNG of the page `page` describes, as tall as the caps allow, and shorter when the first
/// capture comes out over the byte cap.
pub(super) fn capture(
    connection: &mut Connection,
    tab: &Attached,
    page: Metrics,
) -> Result<Vec<u8>> {
    let empty = || Failure::new(Code::Protocol, "the page has no size to capture");
    let (mut height, _) =
        capture_height(whole(page.width), whole(page.height)).ok_or_else(empty)?;
    loop {
        let clip = json!({"x": 0, "y": 0, "width": page.width, "height": height, "scale": 1});
        let params = json!({"format": "png", "optimizeForSpeed": true,
            "captureBeyondViewport": true, "clip": clip});
        let reply = connection.call("Page.captureScreenshot", params, Some(&tab.session))?;
        let png = super::decode(&reply, "Page.captureScreenshot", "screenshot")?;
        let bytes = u64::try_from(png.len()).unwrap_or(u64::MAX);
        match shrink_height(height, bytes) {
            Some(shorter) => height = shorter,
            None if bytes <= MAX_BYTES => return Ok(png),
            None => {
                return Err(Failure::new(
                    Code::Protocol,
                    "screenshot exceeds the PNG size limit",
                ));
            }
        }
    }
}

/// `value` rounded up to whole pixels, at least 0.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped into u32 first"
)]
fn whole(value: f64) -> u32 {
    value.ceil().clamp(0.0, f64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::path::Path;

    use crate::commands::screenshot;
    use crate::testing::Session;

    const LAZY: &str = "<style>body{margin:0}div{height:600px;background:#fff}</style>\
        <script>const seen = new IntersectionObserver(entries => entries.forEach(entry => {\
        if (entry.isIntersecting) entry.target.style.background = 'rgb(255,0,0)';}));\
        addEventListener('DOMContentLoaded', () => document.querySelectorAll('div')\
        .forEach(div => seen.observe(div)));</script>";

    /// The capture's height, and a reader of the RGB at a point in it.
    fn decoded(path: &Path) -> (u32, impl Fn(usize, usize) -> Vec<u8>) {
        let file = std::fs::read(path).unwrap();
        let mut reader = png::Decoder::new(Cursor::new(file)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut pixels).unwrap();
        let (line, channels) = (frame.line_size, frame.color_type.samples());
        let at = move |x: usize, y: usize| {
            let start = y * line + x * channels;
            pixels[start..start + 3].to_vec()
        };
        (frame.height, at)
    }

    #[test]
    fn a_full_capture_holds_content_that_loads_only_when_scrolled_into_view() {
        let session = Session::open(&format!("{LAZY}{}", "<div></div>".repeat(8)));
        let path = session.dir.join("full.png");
        screenshot(&session.context, &path, true).unwrap();
        let (height, at) = decoded(&path);
        assert_eq!(height, 4800);
        assert_eq!(at(10, 4500), [255, 0, 0], "the last block loaded");
        assert_eq!(at(10, 100), [255, 0, 0], "the first block loaded");
        assert_eq!(session.eval("scrollY"), 0);
    }

    #[test]
    fn a_growing_page_loads_each_section_without_backtracking() {
        let grow = "<script>let last = 0, additions = 0;
            addEventListener('scroll', () => {
                if (scrollY < last && additions < 2) document.body.dataset.backtracked = '1';
                last = scrollY;
                if (scrollY + innerHeight >= document.body.offsetHeight - 1 && additions < 2) {
                    additions++;
                    for (let i=0; i<3; i++) {
                        const block = document.createElement('div');
                        document.body.appendChild(block);
                        seen.observe(block);
                    }
                }
            });</script>";
        let session = Session::open(&format!("{LAZY}{grow}{}", "<div></div>".repeat(6)));
        let path = session.dir.join("growing.png");
        screenshot(&session.context, &path, true).unwrap();
        let (height, at) = decoded(&path);
        assert_eq!(height, 7200);
        for y in (300..7200).step_by(600) {
            assert_eq!(at(10, y), [255, 0, 0], "block at {y}");
        }
        assert_eq!(session.eval("scrollY"), 0);
        assert_eq!(
            session.eval("document.body.hasAttribute('data-backtracked')"),
            false
        );
    }

    #[test]
    fn a_long_smooth_page_is_back_at_the_top_and_settled_before_the_capture() {
        let pinned = "<p id=pin style='position:absolute;top:0;left:0;width:50px;height:100px;\
            margin:0;background:rgb(0,0,255)'></p><style>html{scroll-behavior:smooth}</style>\
            <script>let wait; addEventListener('scroll', () => { clearTimeout(wait);\
            wait = setTimeout(() => pin.style.top = scrollY + 'px', 150); });</script>";
        let session = Session::open(&format!("{LAZY}{pinned}{}", "<div></div>".repeat(14)));
        let path = session.dir.join("full.png");
        screenshot(&session.context, &path, true).unwrap();
        let (height, at) = decoded(&path);
        assert_eq!(height, 8400);
        assert_eq!(at(10, 50), [0, 0, 255], "the pinned box is at the top");
        assert_eq!(
            at(10, 8350),
            [255, 0, 0],
            "and not where the page was scrolled to"
        );
        assert_eq!(session.eval("scrollY"), 0);
    }

    #[test]
    fn a_page_that_starts_scrolled_down_loads_its_top_and_returns_there() {
        let down = "<script>addEventListener('DOMContentLoaded', () =>\
            scrollTo({top: 2400, behavior: 'instant'}), {capture: true});</script>";
        let session = Session::open(&format!("{down}{LAZY}{}", "<div></div>".repeat(8)));
        assert_eq!(session.eval("scrollY"), 2400);
        let path = session.dir.join("full.png");
        screenshot(&session.context, &path, true).unwrap();
        let (height, at) = decoded(&path);
        assert_eq!(height, 4800);
        assert_eq!(at(10, 100), [255, 0, 0], "the first block loaded");
        assert_eq!(at(10, 4700), [255, 0, 0], "the last block loaded");
        assert_eq!(session.eval("scrollY"), 2400);
    }
}
