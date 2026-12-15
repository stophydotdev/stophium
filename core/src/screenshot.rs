//! Planning a full-page screenshot: where to scroll so lazy content loads, how tall a capture
//! may be, and how to shrink one that came out too large.

/// The tallest capture, in CSS pixels.
pub const MAX_HEIGHT: u32 = 15_000;

/// The most pixels a capture may hold, as Chromium's encoder and a reader's memory allow.
pub const MAX_PIXELS: u64 = 60_000_000;

/// The largest PNG, in bytes, a capture may come out as.
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// The most scroll steps one pass takes, however tall the page is.
pub const MAX_STEPS: usize = 40;

/// The offsets to scroll a page `page` pixels tall through, in a viewport `viewport` pixels
/// tall: one viewport at a time, down to the last offset that shows the bottom or the height
/// cap. The offset 0 is not listed; the page is already there.
#[must_use]
pub fn scroll_offsets(page: u32, viewport: u32) -> Vec<u32> {
    let viewport = viewport.max(1);
    let last = page.min(MAX_HEIGHT).saturating_sub(viewport);
    let mut offsets = Vec::new();
    let mut at = 0_u32;
    while at < last && offsets.len() < MAX_STEPS {
        at = at.saturating_add(viewport).min(last);
        offsets.push(at);
    }
    offsets
}

/// How tall to capture a page `page` pixels tall and `width` wide, and whether that is less
/// than the whole page. `None` when there is nothing to capture.
#[must_use]
pub fn capture_height(width: u32, page: u32) -> Option<(u32, bool)> {
    if width == 0 || page == 0 {
        return None;
    }
    let by_pixels = u32::try_from(MAX_PIXELS / u64::from(width)).unwrap_or(u32::MAX);
    let height = page.min(MAX_HEIGHT).min(by_pixels);
    (height > 0).then_some((height, height < page))
}

/// A shorter height to capture again at when a capture `height` pixels tall came out as
/// `bytes`, over [`MAX_BYTES`]. `None` when it fits, or cannot get shorter.
#[must_use]
pub fn shrink_height(height: u32, bytes: u64) -> Option<u32> {
    if bytes <= MAX_BYTES {
        return None;
    }
    let kept = u128::from(height) * u128::from(MAX_BYTES) * 9 / (u128::from(bytes) * 10);
    let kept = u32::try_from(kept).ok()?;
    (kept > 0 && kept < height).then_some(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_fits_the_viewport_needs_no_scrolling() {
        for page in [800, 500] {
            assert_eq!(scroll_offsets(page, 800).len(), 0);
        }
    }

    #[test]
    fn scrolling_goes_a_viewport_at_a_time_and_ends_on_the_bottom() {
        assert_eq!(scroll_offsets(2500, 1000), [1000, 1500]);
        assert_eq!(scroll_offsets(3000, 1000), [1000, 2000]);
    }

    #[test]
    fn scrolling_stops_at_the_height_cap_and_the_step_limit() {
        let offsets = scroll_offsets(1_000_000, 800);
        assert!(offsets.len() <= MAX_STEPS);
        assert_eq!(scroll_offsets(1_000_000, 100).len(), MAX_STEPS);
        assert_eq!(scroll_offsets(1_000_000, 7000), [7000, 8000]);
    }

    #[test]
    fn a_capture_is_capped_by_height_and_by_pixels() {
        assert_eq!(capture_height(1280, 3000), Some((3000, false)));
        assert_eq!(capture_height(1280, 100_000), Some((MAX_HEIGHT, true)));
        assert_eq!(capture_height(10_000, 14_000), Some((6000, true)));
        assert_eq!(capture_height(0, 100), None);
        assert_eq!(capture_height(100, 0), None);
        assert_eq!(capture_height(100_000_000, 10), None);
    }

    #[test]
    fn a_capture_over_the_byte_cap_shrinks_in_proportion() {
        assert_eq!(shrink_height(10_000, MAX_BYTES), None);
        assert_eq!(shrink_height(10_000, MAX_BYTES * 2), Some(4500));
        assert_eq!(shrink_height(1, MAX_BYTES * 3), None);
    }
}
