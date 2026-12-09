//! Numbered boxes drawn into a screenshot after capture, so nothing is added to the page.

mod font;

use std::fmt::Display;
use std::io::Cursor;

use crate::failure::{Code, Failure, Result};

type Colour = [u8; 4];

const WHITE: Colour = [255, 255, 255, 255];
const FALLBACK: Colour = [220, 38, 38, 255];
const PALETTE: [Colour; 8] = [
    FALLBACK,
    [37, 99, 235, 255],
    [21, 128, 61, 255],
    [180, 83, 9, 255],
    [147, 51, 234, 255],
    [8, 145, 178, 255],
    [219, 39, 119, 255],
    [30, 41, 59, 255],
];
const COORDINATE_LIMIT: f64 = 2_147_483_647.0;

/// One box to draw, in CSS pixels from the top left of the screenshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Mark {
    pub(crate) number: usize,
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

/// Decodes `png`, outlines each mark and puts its number in a filled tag at the box's top-left
/// corner, and encodes the result as PNG. `scale` is image pixels per CSS pixel.
pub(crate) fn draw(png: &[u8], marks: &[Mark], scale: f64) -> Result<Vec<u8>> {
    let mut canvas = Canvas::decode(png)?;
    for mark in marks {
        canvas.draw_mark(mark, scale);
    }
    canvas.encode()
}

fn protocol(error: impl Display) -> Failure {
    Failure::new(Code::Protocol, format!("screenshot: {error}"))
}

fn colour(number: usize) -> Colour {
    PALETTE
        .get(number % PALETTE.len())
        .copied()
        .unwrap_or(FALLBACK)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "the value is rounded and clamped to the i32 range first"
)]
fn pixel(value: f64) -> i64 {
    value.round().clamp(-COORDINATE_LIMIT, COORDINATE_LIMIT) as i64
}

fn to_index(value: i64) -> usize {
    usize::try_from(value).unwrap_or_default()
}

#[derive(Debug, Clone, Copy)]
struct Rect {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

impl Rect {
    fn sized(left: i64, top: i64, width: i64, height: i64) -> Self {
        Self {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }
}

struct Canvas {
    width: i64,
    height: i64,
    rgba: Vec<u8>,
}

impl Canvas {
    fn decode(bytes: &[u8]) -> Result<Self> {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(protocol)?;
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| protocol("image too large"))?;
        let mut buffer = vec![0; size];
        let info = reader.next_frame(&mut buffer).map_err(protocol)?;
        let samples = buffer
            .get(..info.buffer_size())
            .ok_or_else(|| protocol("image data short"))?;
        Ok(Self {
            width: i64::from(info.width),
            height: i64::from(info.height),
            rgba: to_rgba(info.color_type, samples)?,
        })
    }

    fn encode(&self) -> Result<Vec<u8>> {
        let width = u32::try_from(self.width).map_err(protocol)?;
        let height = u32::try_from(self.height).map_err(protocol)?;
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(protocol)?;
        writer.write_image_data(&self.rgba).map_err(protocol)?;
        writer.finish().map_err(protocol)?;
        Ok(bytes)
    }

    fn fill(&mut self, rect: Rect, colour: Colour) {
        let stride = to_index(self.width);
        let left = to_index(rect.left.clamp(0, self.width));
        let right = to_index(rect.right.clamp(0, self.width));
        for row in rect.top.clamp(0, self.height)..rect.bottom.clamp(0, self.height) {
            let start = to_index(row) * stride;
            self.rgba
                .get_mut((start + left) * 4..(start + right) * 4)
                .into_iter()
                .flat_map(|span| span.as_chunks_mut::<4>().0.iter_mut())
                .for_each(|pixel| pixel.copy_from_slice(&colour));
        }
    }

    fn draw_mark(&mut self, mark: &Mark, scale: f64) {
        let left = pixel(mark.x * scale);
        let top = pixel(mark.y * scale);
        let width = (pixel((mark.x + mark.width) * scale) - left).max(1);
        let height = (pixel((mark.y + mark.height) * scale) - top).max(1);
        let rect = Rect::sized(left, top, width, height);
        if rect.right <= 0 || rect.bottom <= 0 || rect.left >= self.width || rect.top >= self.height
        {
            return;
        }
        self.outline(rect, colour(mark.number), pixel(2.0 * scale));
        self.tag(rect, mark.number, pixel(scale.round().max(1.0)) * 2);
    }

    fn outline(&mut self, rect: Rect, colour: Colour, thickness: i64) {
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let edge = thickness.min(width / 2).min(height / 2).max(1);
        for side in [
            Rect::sized(rect.left, rect.top, width, edge),
            Rect::sized(rect.left, rect.bottom - edge, width, edge),
            Rect::sized(rect.left, rect.top, edge, height),
            Rect::sized(rect.right - edge, rect.top, edge, height),
        ] {
            self.fill(side, colour);
        }
    }

    fn tag(&mut self, rect: Rect, number: usize, unit: i64) {
        let text = number.to_string();
        let advance = (font::COLUMNS + 1) * unit;
        let width = text.chars().map(|_| advance).sum::<i64>() - unit + 2 * unit;
        let height = font::ROWS * unit + 2 * unit;
        let above = if rect.top >= height {
            rect.top - height
        } else {
            rect.top
        };
        let left = rect.left.clamp(0, (self.width - width).max(0));
        let top = above.clamp(0, (self.height - height).max(0));
        self.fill(Rect::sized(left, top, width, height), colour(number));
        for (index, digit) in (0..).zip(text.chars()) {
            self.glyph(digit, (left + unit + index * advance, top + unit), unit);
        }
    }

    fn glyph(&mut self, digit: char, origin: (i64, i64), unit: i64) {
        for (column, row) in font::lit_cells(digit) {
            let left = origin.0 + column * unit;
            let top = origin.1 + row * unit;
            self.fill(Rect::sized(left, top, unit, unit), WHITE);
        }
    }
}

fn to_rgba(color_type: png::ColorType, samples: &[u8]) -> Result<Vec<u8>> {
    Ok(match color_type {
        png::ColorType::Rgba => samples.to_vec(),
        png::ColorType::Rgb => samples
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[red, green, blue]| [red, green, blue, 255])
            .collect(),
        png::ColorType::Grayscale => samples
            .iter()
            .flat_map(|&grey| [grey, grey, grey, 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => samples
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[grey, alpha]| [grey, grey, grey, alpha])
            .collect(),
        png::ColorType::Indexed => return Err(protocol("palette not expanded")),
    })
}

#[cfg(test)]
mod tests {
    use png::ColorType;

    use super::{Canvas, Code, Mark, WHITE, colour, draw};

    fn mark(number: usize, [x, y, width, height]: [f64; 4]) -> Mark {
        Mark {
            number,
            x,
            y,
            width,
            height,
        }
    }

    fn encode(width: u32, height: u32, color_type: ColorType, samples: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(color_type);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(samples).unwrap();
        writer.finish().unwrap();
        bytes
    }

    fn white(width: u32, height: u32) -> Vec<u8> {
        encode(
            width,
            height,
            ColorType::Rgba,
            &vec![255; usize::try_from(width * height * 4).unwrap()],
        )
    }

    fn drawn(png: &[u8], marks: &[Mark], scale: f64) -> Canvas {
        Canvas::decode(&draw(png, marks, scale).unwrap()).unwrap()
    }

    fn assert_pixels(canvas: &Canvas, expected: [u8; 4], points: &[(i64, i64)]) {
        for &(x, y) in points {
            let start = usize::try_from((y * canvas.width + x) * 4).unwrap();
            assert_eq!(canvas.rgba[start..start + 4], expected, "({x}, {y})");
        }
    }

    #[test]
    fn boxes_are_outlined_just_inside_and_their_middle_is_untouched() {
        let marks = [
            mark(1, [20.0, 30.0, 60.0, 40.0]),
            mark(2, [120.0, 50.0, 50.0, 30.0]),
        ];
        let canvas = drawn(&white(200, 100), &marks, 1.0);
        let first = [(20, 30), (79, 30), (20, 69), (79, 69), (21, 50), (50, 31)];
        assert_pixels(&canvas, colour(1), &first);
        assert_pixels(&canvas, colour(2), &[(120, 50)]);
        assert_pixels(&canvas, WHITE, &[(22, 50), (50, 50), (19, 50), (80, 50)]);
    }

    #[test]
    fn the_tag_sits_above_the_box_with_white_digits() {
        let canvas = drawn(&white(200, 100), &[mark(1, [20.0, 30.0, 60.0, 40.0])], 1.0);
        assert_pixels(&canvas, colour(1), &[(20, 16), (29, 29), (22, 18)]);
        assert_pixels(&canvas, WHITE, &[(24, 18), (30, 16), (20, 15)]);
    }

    #[test]
    fn a_box_too_near_the_top_gets_its_tag_inside() {
        let canvas = drawn(&white(200, 100), &[mark(1, [20.0, 5.0, 60.0, 40.0])], 1.0);
        assert_pixels(&canvas, colour(1), &[(20, 5), (22, 7)]);
        assert_pixels(&canvas, WHITE, &[(24, 7), (20, 4)]);
    }

    #[test]
    fn scale_two_doubles_the_outline_and_the_digits() {
        let canvas = drawn(&white(400, 200), &[mark(3, [30.0, 40.0, 50.0, 30.0])], 2.0);
        let outline = [(60, 80), (63, 100), (159, 139), (156, 139)];
        assert_pixels(&canvas, colour(3), &outline);
        assert_pixels(&canvas, colour(3), &[(60, 52), (79, 79)]);
        assert_pixels(&canvas, WHITE, &[(64, 100), (110, 110), (65, 57), (75, 59)]);
    }

    #[test]
    fn outside_boxes_change_nothing_and_edge_crossing_boxes_are_clipped() {
        let png = white(200, 100);
        let outside = [
            mark(1, [300.0, 30.0, 60.0, 40.0]),
            mark(2, [20.0, 100.0, 60.0, 40.0]),
            mark(3, [-80.0, 30.0, 60.0, 40.0]),
            mark(4, [20.0, -50.0, 60.0, 40.0]),
        ];
        assert_eq!(
            drawn(&png, &outside, 1.0).rgba,
            Canvas::decode(&png).unwrap().rgba
        );

        let crossing = [
            mark(12, [-10.0, -10.0, 30.0, 30.0]),
            mark(345, [190.0, 90.0, 40.0, 40.0]),
        ];
        let canvas = drawn(&png, &crossing, 1.0);
        assert_pixels(&canvas, colour(12), &[(19, 18)]);
        assert_pixels(&canvas, colour(345), &[(190, 95), (195, 91)]);
        assert_pixels(&canvas, WHITE, &[(199, 99)]);
    }

    #[test]
    fn images_without_alpha_decode_and_come_back_as_rgba() {
        let rgb = encode(20, 20, ColorType::Rgb, &[255; 20 * 20 * 3]);
        let grey = encode(20, 20, ColorType::Grayscale, &[255; 20 * 20]);
        for png in [rgb, grey] {
            let canvas = drawn(&png, &[mark(4, [2.0, 2.0, 16.0, 16.0])], 1.0);
            assert_eq!((canvas.width, canvas.height), (20, 20));
            assert_pixels(&canvas, colour(4), &[(2, 10), (16, 10)]);
            assert_pixels(&canvas, WHITE, &[(15, 10)]);
        }
    }

    #[test]
    fn bytes_that_are_not_a_png_fail_as_a_protocol_error() {
        let failure = draw(b"not a png", &[], 1.0).unwrap_err();
        assert_eq!(failure.code, Code::Protocol);
        assert!(failure.message.starts_with("screenshot: "));
    }
}
