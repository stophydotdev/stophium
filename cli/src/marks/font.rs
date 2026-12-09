//! A 3x5 bitmap font for the digits 0 to 9.

pub(super) const COLUMNS: i64 = 3;
pub(super) const ROWS: i64 = 5;

const GLYPHS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// The lit cells of `digit` as (column, row) from the glyph's top left; none for a non-digit.
pub(super) fn lit_cells(digit: char) -> impl Iterator<Item = (i64, i64)> {
    let rows = digit
        .to_digit(10)
        .and_then(|value| usize::try_from(value).ok())
        .and_then(|index| GLYPHS.get(index))
        .copied()
        .unwrap_or_default();
    (0..).zip(rows).flat_map(|(row, bits)| {
        (0..COLUMNS)
            .filter(move |column| (bits >> (COLUMNS - 1 - column)) & 1 == 1)
            .map(move |column| (column, row))
    })
}
