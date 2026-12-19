//! Numbered boxes drawn into a screenshot after capture, so nothing is added to the page.

use std::fmt::Display;
use std::io::Cursor;

use png::{BitDepth, ColorType, DeflateCompression, Filter, Transformations};

use crate::cdp::element::Rect;
use crate::failure::{Code, Failure, Result};

const WHITE: [u8; 4] = [255; 4];
const PALETTE: [[u8; 4]; 8] = [
    [220, 38, 38, 255],
    [37, 99, 235, 255],
    [21, 128, 61, 255],
    [180, 83, 9, 255],
    [147, 51, 234, 255],
    [8, 145, 178, 255],
    [219, 39, 119, 255],
    [30, 41, 59, 255],
];

/// The digits 0 to 9 in a font three cells wide and five high: one octal digit per row, top
/// first, whose bits are the row's lit cells from the left.
const DIGITS: [u32; 10] = [
    0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71222, 0o75757, 0o75717,
];

/// Decodes `png`, outlines each numbered box, given in CSS pixels from the image's top left,
/// puts its number in a filled tag at the box's top-left corner, and encodes the result as
/// PNG, with an alpha channel only when the screenshot had one. `scale` is image pixels per
/// CSS pixel.
pub(crate) fn draw(png: &[u8], marks: &[(usize, Rect)], scale: f64) -> Result<Vec<u8>> {
    let mut canvas = Canvas::decode(png)?;
    for (number, rect) in marks {
        canvas.mark(*number, *rect, scale);
    }
    let size = |value: i64| u32::try_from(value).map_err(protocol);
    let (width, height) = (size(canvas.width)?, size(canvas.height)?);
    let colour = if canvas.channels == 4 {
        ColorType::Rgba
    } else {
        ColorType::Rgb
    };
    encode(width, height, colour, &canvas.samples)
}

/// Encodes with zlib's fastest level and the Paeth filter: about six times faster than the
/// default level on a full-window screenshot, in a file about the size Chromium's own
/// screenshot of the page takes.
fn encode(width: u32, height: u32, colour: ColorType, samples: &[u8]) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(colour);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_deflate_compression(DeflateCompression::Level(1));
    encoder.set_filter(Filter::Paeth);
    let mut writer = encoder.write_header().map_err(protocol)?;
    writer.write_image_data(samples).map_err(protocol)?;
    writer.finish().map_err(protocol)?;
    Ok(bytes)
}

fn protocol(error: impl Display) -> Failure {
    Failure::new(Code::Protocol, format!("screenshot: {error}"))
}

fn colour(number: usize) -> [u8; 4] {
    let colour = PALETTE.get(number % PALETTE.len());
    colour.copied().unwrap_or(WHITE)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "the value is rounded and clamped to the i32 range first"
)]
fn pixel(value: f64) -> i64 {
    let limit = f64::from(i32::MAX);
    value.round().clamp(-limit, limit) as i64
}

/// The lit cells of each digit of `number` in the font of [`DIGITS`], as columns from the
/// left of the first digit, a cell apart between digits, and rows from the top.
fn cells(number: usize) -> impl Iterator<Item = (i64, i64)> {
    let digits = number.to_string().into_bytes();
    let glyphs = digits.into_iter().map(|digit| {
        let glyph = DIGITS.get(usize::from(digit.saturating_sub(b'0')));
        glyph.copied().unwrap_or_default()
    });
    (0..).zip(glyphs).flat_map(|(index, glyph)| {
        let lit = (0..15).filter(move |cell| (glyph >> (14 - cell)) & 1 == 1);
        lit.map(move |cell| (index * 4 + i64::from(cell % 3), i64::from(cell / 3)))
    })
}

/// An image as RGB or RGBA rows, as the screenshot came, and its size in pixels.
struct Canvas {
    width: i64,
    height: i64,
    channels: usize,
    samples: Vec<u8>,
}

impl Canvas {
    fn decode(bytes: &[u8]) -> Result<Self> {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(protocol)?;
        let size = reader.output_buffer_size();
        let mut samples = vec![0; size.ok_or_else(|| protocol("image too large"))?];
        let info = reader.next_frame(&mut samples).map_err(protocol)?;
        samples.truncate(info.buffer_size());
        let (channels, samples) = match info.color_type {
            ColorType::Rgb => (3, samples),
            ColorType::Rgba => (4, samples),
            ColorType::Grayscale => (3, samples.iter().flat_map(|&grey| [grey; 3]).collect()),
            ColorType::GrayscaleAlpha => {
                let pairs = samples.as_chunks::<2>().0.iter();
                let rgba = pairs.flat_map(|&[grey, alpha]| [grey, grey, grey, alpha]);
                (4, rgba.collect())
            }
            ColorType::Indexed => return Err(protocol("a palette the decoder did not expand")),
        };
        Ok(Self {
            width: i64::from(info.width),
            height: i64::from(info.height),
            channels,
            samples,
        })
    }

    /// Paints `[left, top, width, height]`, clipped to the image, in `colour`.
    fn fill(&mut self, [left, top, width, height]: [i64; 4], colour: [u8; 4]) {
        let (start, end) = (
            left.clamp(0, self.width),
            (left + width).clamp(0, self.width),
        );
        let (channels, image_width) = (self.channels, self.width);
        let colour = colour.get(..channels).unwrap_or_default();
        let at = |row: i64, column: i64| {
            usize::try_from(row * image_width + column).unwrap_or_default() * channels
        };
        for row in top.clamp(0, self.height)..(top + height).clamp(0, self.height) {
            let span = self.samples.get_mut(at(row, start)..at(row, end));
            let pixels = span.unwrap_or_default().chunks_exact_mut(channels);
            pixels.for_each(|pixel| pixel.copy_from_slice(colour));
        }
    }

    /// Outlines the box just inside, and puts its number in white in a tag of the same colour
    /// above the box, or inside it when the box is too near the top.
    fn mark(&mut self, number: usize, rect: Rect, scale: f64) {
        let (left, top) = (pixel(rect.x * scale), pixel(rect.y * scale));
        let width = (pixel((rect.x + rect.width) * scale) - left).max(1);
        let height = (pixel((rect.y + rect.height) * scale) - top).max(1);
        if left + width <= 0 || top + height <= 0 || left >= self.width || top >= self.height {
            return;
        }
        let colour = colour(number);
        let edge = pixel(2.0 * scale).min(width / 2).min(height / 2).max(1);
        self.fill([left, top, width, edge], colour);
        self.fill([left, top + height - edge, width, edge], colour);
        self.fill([left, top, edge, height], colour);
        self.fill([left + width - edge, top, edge, height], colour);
        let unit = pixel(scale.round().max(1.0)) * 2;
        let digits = i64::try_from(number.to_string().len()).unwrap_or_default();
        let (tag_width, tag_height) = (digits * 4 * unit + unit, 7 * unit);
        let above = if top >= tag_height {
            top - tag_height
        } else {
            top
        };
        let tag_left = left.clamp(0, (self.width - tag_width).max(0));
        let tag_top = above.clamp(0, (self.height - tag_height).max(0));
        self.fill([tag_left, tag_top, tag_width, tag_height], colour);
        for (column, row) in cells(number) {
            let (x, y) = (tag_left + unit + column * unit, tag_top + unit + row * unit);
            self.fill([x, y, unit, unit], WHITE);
        }
    }
}

#[cfg(test)]
mod tests;
