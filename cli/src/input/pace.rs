//! How fast and along which path the hand moves: the numbers to tune input by.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{Pace, Point};

/// Pixels of travel per step of a mouse path; a path has 8 to 40 steps.
const PIXELS_PER_STEP: f64 = 14.0;
const MIN_STEPS: u32 = 8;
const MAX_STEPS: u32 = 40;
/// A move takes this long plus [`MS_PER_PIXEL`] for each pixel, up to [`MAX_MOVE_MS`].
const BASE_MOVE_MS: f64 = 110.0;
const MS_PER_PIXEL: f64 = 0.45;
const MAX_MOVE_MS: f64 = 650.0;
/// How far the path bows away from the straight line, as a share of its length.
const BOW: (f64, f64) = (0.06, 0.22);
/// The bow never exceeds this many pixels.
const MAX_BOW: f64 = 90.0;
/// How far a press lands from the element's middle: a normal spread with this standard
/// deviation, as a share of the way to its edge, cut off at the edge.
const SCATTER: f64 = 0.35;

/// How long a key stays down, in milliseconds. Across the 20,400 passwords typed for CMU's
/// keystroke-dynamics benchmark (Killourhy and Maxion, 2009), the 10th to 90th percentile
/// is 56 to 129 ms.
pub(super) const KEY_HOLD_MS: (f64, f64) = (60.0, 125.0);
/// The pause between clicking into a field and typing: the Keystroke-Level Model gives
/// 0.4 s for moving a hand from the mouse to the keyboard.
pub(super) const TO_KEYBOARD_MS: (f64, f64) = (300.0, 550.0);
/// Pixels one notch of a mouse wheel scrolls in Chrome on Windows.
pub(super) const NOTCH: f64 = 100.0;
/// The most notches one turn of the wheel takes.
pub(super) const MAX_NOTCHES: f64 = 50.0;

/// The share of a person's pauses `--pace fast` keeps: every event still happens in a
/// person's order, only closer together.
const FAST_SHARE: f64 = 0.02;
/// The steps of a mouse path at `--pace fast`.
const FAST_STEPS: u32 = 3;

/// Random numbers for timing and paths. Not for anything secret.
pub(super) struct Rng {
    state: u64,
    pace: Pace,
}

impl Rng {
    pub(super) fn new(pace: Pace) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| u64::from(since.subsec_nanos()));
        Self {
            state: (crate::identity::random_seed() ^ nanos) | 1,
            pace,
        }
    }

    /// A number in `low..high`.
    pub(super) fn between(&mut self, low: f64, high: f64) -> f64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        let bits = u32::try_from(self.state >> 32).unwrap_or(0);
        low + (high - low) * f64::from(bits) / f64::from(u32::MAX)
    }

    /// A pause of `low..high` milliseconds at a person's pace, shortened at `--pace fast`.
    pub(super) fn pause(&mut self, low: f64, high: f64) -> Duration {
        let share = match self.pace {
            Pace::Human => 1.0,
            Pace::Fast => FAST_SHARE,
        };
        Duration::from_secs_f64(self.between(low, high) * share / 1000.0)
    }

    /// A share from -1 to 1, mostly near 0: where along one axis a press lands, from the
    /// middle to the edge.
    pub(super) fn scatter(&mut self) -> f64 {
        let (radius, turn) = (self.between(f64::EPSILON, 1.0), self.between(0.0, 1.0));
        let normal = (-2.0 * radius.ln()).sqrt() * (std::f64::consts::TAU * turn).cos();
        (normal * SCATTER).clamp(-1.0, 1.0)
    }
}

/// The points a hand passes through from `from` to `to`, each with the pause before it: a
/// bowed curve that starts slow, speeds up and settles on the target.
pub(super) fn path(from: Point, to: Point, rng: &mut Rng) -> Vec<(Point, Duration)> {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let distance = dx.hypot(dy);
    if distance < 2.0 {
        return vec![(to, rng.pause(8.0, 20.0))];
    }
    let steps = match rng.pace {
        Pace::Human => (MIN_STEPS..MAX_STEPS)
            .find(|steps| f64::from(*steps) * PIXELS_PER_STEP >= distance)
            .unwrap_or(MAX_STEPS),
        Pace::Fast => FAST_STEPS,
    };
    let total = (BASE_MOVE_MS + distance * MS_PER_PIXEL).min(MAX_MOVE_MS) * rng.between(0.85, 1.2);
    let bow = |random: &mut Rng| (distance * random.between(BOW.0, BOW.1)).min(MAX_BOW);
    let side = if rng.between(0.0, 1.0) < 0.5 {
        -1.0
    } else {
        1.0
    };
    let (normal_x, normal_y) = (-dy / distance * side, dx / distance * side);
    let (first, second) = (bow(rng), bow(rng) * 0.6);
    let control = |share: f64, offset: f64| Point {
        x: from.x + dx * share + normal_x * offset,
        y: from.y + dy * share + normal_y * offset,
    };
    let (one, two) = (control(0.3, first), control(0.75, second));
    (1..=steps)
        .map(|step| {
            let t = smooth(f64::from(step) / f64::from(steps));
            let point = if step == steps {
                to
            } else {
                let jitter = rng.between(-0.4, 0.4);
                let on_curve = cubic([from, one, two, to], t);
                Point {
                    x: on_curve.x + jitter,
                    y: on_curve.y - jitter,
                }
            };
            let share = total / f64::from(steps);
            (point, rng.pause(share * 0.7, share * 1.3))
        })
        .collect()
}

/// Minimum-jerk easing: slow at both ends, fastest in the middle, as a reaching hand moves.
fn smooth(t: f64) -> f64 {
    t * t * t * (10.0 - 15.0 * t + 6.0 * t * t)
}

fn cubic([p0, p1, p2, p3]: [Point; 4], t: f64) -> Point {
    let u = 1.0 - t;
    let mix = |a: f64, b: f64, c: f64, d: f64| {
        u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
    };
    Point {
        x: mix(p0.x, p1.x, p2.x, p3.x),
        y: mix(p0.y, p1.y, p2.y, p3.y),
    }
}

#[cfg(test)]
mod tests {
    use super::{Pace, Point, Rng, path};

    #[test]
    fn a_path_bows_and_ends_on_the_target() {
        let mut rng = Rng::new(Pace::Human);
        let (from, to) = (Point { x: 0.0, y: 0.0 }, Point { x: 400.0, y: 0.0 });
        let points = path(from, to, &mut rng);
        assert!((8..=40).contains(&points.len()), "{}", points.len());
        assert_eq!(points.last().map(|(point, _)| *point), Some(to));
        let bowed = points
            .iter()
            .map(|(point, _)| point.y.abs())
            .fold(0.0, f64::max);
        assert!(bowed > 5.0, "the path should curve, bowed {bowed}px");
        let xs: Vec<f64> = points.iter().map(|(point, _)| point.x).collect();
        assert!(xs.windows(2).all(|pair| pair[0] <= pair[1] + 1.0), "{xs:?}");
        let total: f64 = points.iter().map(|(_, pause)| pause.as_secs_f64()).sum();
        assert!((0.1..1.0).contains(&total), "{total}s");
        assert_eq!(path(to, to, &mut rng).len(), 1);
    }

    #[test]
    fn a_fast_path_takes_a_few_short_steps_to_the_target() {
        let mut rng = Rng::new(Pace::Fast);
        let (from, to) = (Point { x: 0.0, y: 0.0 }, Point { x: 400.0, y: 0.0 });
        let points = path(from, to, &mut rng);
        assert_eq!(points.len(), 3);
        assert_eq!(points.last().map(|(point, _)| *point), Some(to));
        let total: f64 = points.iter().map(|(_, pause)| pause.as_secs_f64()).sum();
        assert!(total < 0.02, "{total}s");
    }
}
