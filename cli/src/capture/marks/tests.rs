use png::ColorType;

use super::{Canvas, Code, Rect, WHITE, colour, draw, encode};

fn mark(number: usize, [x, y, width, height]: [f64; 4]) -> (usize, Rect) {
    let rect = Rect {
        x,
        y,
        width,
        height,
    };
    (number, rect)
}

fn white(width: u32, height: u32) -> Vec<u8> {
    let samples = vec![255; usize::try_from(width * height * 4).unwrap()];
    encode(width, height, ColorType::Rgba, &samples).unwrap()
}

/// The colour of each of `points` once `marks` are drawn into `png`, opaque when the image
/// has no alpha channel.
fn drawn(png: &[u8], marks: &[(usize, Rect)], scale: f64, points: &[(i64, i64)]) -> Vec<[u8; 4]> {
    let canvas = Canvas::decode(&draw(png, marks, scale).unwrap()).unwrap();
    let channels = canvas.channels;
    let at = |&(x, y): &(i64, i64)| usize::try_from(y * canvas.width + x).unwrap() * channels;
    let pixel = |point| {
        let mut colour = [255; 4];
        colour[..channels].copy_from_slice(&canvas.samples[at(point)..at(point) + channels]);
        colour
    };
    points.iter().map(pixel).collect()
}

#[test]
fn boxes_are_outlined_inside_and_tagged_with_white_digits_above_or_inside() {
    let png = white(200, 100);
    let two = [
        mark(1, [20.0, 30.0, 60.0, 40.0]),
        mark(2, [120.0, 50.0, 50.0, 30.0]),
    ];
    let first = [(20, 30), (79, 30), (20, 69), (79, 69), (21, 50), (50, 31)];
    let tag = [(20, 16), (29, 29), (22, 18)];
    assert_eq!(
        drawn(&png, &two, 1.0, &[&first[..], &tag].concat()),
        [colour(1); 9]
    );
    assert_eq!(drawn(&png, &two, 1.0, &[(120, 50)]), [colour(2)]);
    let blank = [
        (22, 50),
        (50, 50),
        (19, 50),
        (80, 50),
        (24, 18),
        (30, 16),
        (20, 15),
    ];
    assert_eq!(drawn(&png, &two, 1.0, &blank), [WHITE; 7]);

    let near_top = [mark(1, [20.0, 5.0, 60.0, 40.0])];
    assert_eq!(
        drawn(&png, &near_top, 1.0, &[(20, 5), (22, 7)]),
        [colour(1); 2]
    );
    assert_eq!(drawn(&png, &near_top, 1.0, &[(24, 7), (20, 4)]), [WHITE; 2]);

    let doubled = [mark(3, [30.0, 40.0, 50.0, 30.0])];
    let big = white(400, 200);
    let outline = [
        (60, 80),
        (63, 100),
        (159, 139),
        (156, 139),
        (60, 52),
        (79, 79),
    ];
    assert_eq!(drawn(&big, &doubled, 2.0, &outline), [colour(3); 6]);
    let digits = [(64, 100), (110, 110), (65, 57), (75, 59)];
    assert_eq!(drawn(&big, &doubled, 2.0, &digits), [WHITE; 4]);
}

#[test]
fn boxes_outside_change_nothing_and_crossing_ones_are_clipped() {
    let png = white(200, 100);
    let outside = [
        mark(1, [300.0, 30.0, 60.0, 40.0]),
        mark(2, [20.0, 100.0, 60.0, 40.0]),
        mark(3, [-80.0, 30.0, 60.0, 40.0]),
        mark(4, [20.0, -50.0, 60.0, 40.0]),
    ];
    let unchanged = Canvas::decode(&draw(&png, &outside, 1.0).unwrap()).unwrap();
    assert_eq!(unchanged.samples, Canvas::decode(&png).unwrap().samples);
    let crossing = [
        mark(12, [-10.0, -10.0, 30.0, 30.0]),
        mark(345, [190.0, 90.0, 40.0, 40.0]),
    ];
    let points = [(19, 18), (190, 95), (195, 91), (199, 99)];
    let expected = [colour(12), colour(345), colour(345), WHITE];
    assert_eq!(drawn(&png, &crossing, 1.0, &points), expected);
}

#[test]
fn images_without_alpha_are_drawn_on_and_stay_without_it_and_other_bytes_fail() {
    for (colour_type, samples) in [(ColorType::Rgb, 3), (ColorType::Grayscale, 1)] {
        let png = encode(20, 20, colour_type, &vec![255; 20 * 20 * samples]).unwrap();
        let points = [(2, 10), (16, 10), (15, 10)];
        let expected = [colour(4), colour(4), WHITE];
        assert_eq!(
            drawn(&png, &[mark(4, [2.0, 2.0, 16.0, 16.0])], 1.0, &points),
            expected
        );
        let marked = draw(&png, &[mark(4, [2.0, 2.0, 16.0, 16.0])], 1.0).unwrap();
        let canvas = Canvas::decode(&marked).unwrap();
        assert_eq!(
            (canvas.width, canvas.height, canvas.samples.len()),
            (20, 20, 1200)
        );
    }
    let failure = draw(b"not a png", &[], 1.0).unwrap_err();
    assert!(
        failure.code == Code::Protocol && failure.message.starts_with("screenshot: "),
        "{failure}"
    );
}
