//! Edge ring of the round trackpad: circling a finger along the pad's edge
//! gives rotation steps, like a jog wheel. The middle stays a mouse.
//!
//! Where a touch starts decides what it is until the finger lifts. In the
//! middle it is a mouse, also when it slides over the edge later. In the ring
//! it is undecided until the finger has moved a little: motion along the edge
//! makes it a ring touch, motion inward or outward a mouse.
//!
//! When the finger lifts while circling, the ring glides: it keeps stepping
//! and slows down until it stops or a new touch lands.

#![no_std]

use core::f32::consts::PI;

/// Centre of the pad on both axes. Positions run from 0 to 1024, X to the
/// right and Y down, so the pad's edge is 512 from here.
const CENTER: i32 = 512;
/// Where the ring starts, as the distance from the centre. Lower it for a
/// wider ring, raise it if mouse moves that start near the edge get caught.
const RING_INNER: i32 = 410;
/// Motion needed to tell a ring touch from a mouse move. More than a landing
/// finger shifts by itself; none of it reaches the cursor.
const DECIDE_DISTANCE: i32 = 32;
/// A ring touch closer to the centre than this turns nothing: small moves are
/// large angles there.
const TRACK_INNER: i32 = 200;
/// Angles are in 1/65536ths of a turn, so differences wrap by themselves.
const TURN: i32 = 1 << 16;
/// Rotation steps per full turn. Lower is slower.
const STEPS_PER_TURN: i32 = 24;
const STEP: i32 = TURN / STEPS_PER_TURN;

/// Time between two glide frames, matching the pad's ~100 Hz sample rate.
pub const GLIDE_FRAME_MS: u32 = 10;
/// Minimum speed at the lift for a glide, in steps per second (24 is one turn
/// per second). Raise it if slow, exact circling glides on after the lift.
const GLIDE_START_SPEED: i32 = 12;
/// Speed at which a glide stops, in steps per second. Keep it well under
/// `GLIDE_START_SPEED`. Without it the last steps would trickle in late.
const GLIDE_STOP_SPEED: i32 = 4;
/// Per mille of glide speed lost per frame. Lower glides longer.
const GLIDE_DECAY_PER_MILLE: i32 = 40;
/// Number of recent samples the lift speed is averaged over. The newest one
/// is left out when there are enough (see [`Recent::speed`]).
const SPEED_WINDOW: usize = 5;

/// What one touch sample means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// Move the cursor
    Mouse,
    /// Not known yet: send nothing
    Undecided,
    /// Rotation steps since the last sample, clockwise positive
    Ring(i32),
}

#[derive(Clone, Copy)]
enum Touch {
    /// No sample yet
    New,
    Mouse,
    /// `elapsed` is the time in ms since the sample at `start`
    Undecided {
        start: (i32, i32),
        elapsed: u32,
    },
    /// `travel` is the rotation not yet given out as steps
    Ring {
        angle: u16,
        travel: i32,
        recent: Recent,
    },
    /// The finger is off the pad, `speed` is the rotation per glide frame
    Gliding {
        speed: i32,
        travel: i32,
    },
}

/// The latest samples of a ring touch as (rotation, ms), newest last
#[derive(Clone, Copy)]
struct Recent {
    samples: [(i32, u32); SPEED_WINDOW],
    len: usize,
}

impl Recent {
    const fn new() -> Self {
        Self {
            samples: [(0, 0); SPEED_WINDOW],
            len: 0,
        }
    }

    fn push(&mut self, turned: i32, dt: u32) {
        self.samples.rotate_left(1);
        self.samples[SPEED_WINDOW - 1] = (turned, dt);
        self.len = (self.len + 1).min(SPEED_WINDOW);
    }

    /// Rotation per glide frame, when the last sample was `silent` ms ago
    fn speed(&self, silent: u32) -> i32 {
        let samples = &self.samples[SPEED_WINDOW - self.len..];
        // The last sample before the lift is skewed as the contact patch
        // shrinks: leave it out
        let samples = if samples.len() >= 3 {
            &samples[..samples.len() - 1]
        } else {
            samples
        };
        let (turned, time) = samples
            .iter()
            .fold((0, 0), |(turned, time), &(t, dt)| (turned + t, time + dt));
        // A finger that rested before the lift was slower than its samples say
        let time = time.max(silent * samples.len() as u32).max(1);
        turned * GLIDE_FRAME_MS as i32 / time as i32
    }
}

/// Follows one touch at a time. Call [`EdgeRing::start_touch`] when a finger
/// lands, then [`EdgeRing::on_sample`] with every position, and
/// [`EdgeRing::on_lift`] when it leaves.
pub struct EdgeRing {
    touch: Touch,
}

impl EdgeRing {
    pub const fn new() -> Self {
        Self { touch: Touch::New }
    }

    /// Forgets the last touch and stops its glide.
    pub fn start_touch(&mut self) {
        self.touch = Touch::New;
    }

    /// Makes the current touch a mouse until the finger lifts.
    pub fn force_mouse(&mut self) {
        self.touch = Touch::Mouse;
    }

    /// Takes the finger's next position, 0 to 1024 on both axes, `dt` ms after
    /// the last one.
    pub fn on_sample(&mut self, x: i32, y: i32, mut dt: u32) -> Motion {
        let pos = (x - CENTER, y - CENTER);
        if let Touch::New = self.touch {
            self.touch = if is_within(pos, RING_INNER) {
                Touch::Mouse
            } else {
                Touch::Undecided {
                    start: pos,
                    elapsed: 0,
                }
            };
        } else if let Touch::Undecided { elapsed, .. } = &mut self.touch {
            *elapsed += dt;
        }
        if let Touch::Undecided { start, elapsed } = self.touch {
            let step = (pos.0 - start.0, pos.1 - start.1);
            if is_within(step, DECIDE_DISTANCE) {
                return Motion::Undecided;
            }
            let along_edge = (start.0 * step.1 - start.1 * step.0).abs();
            let across_edge = (start.0 * step.0 + start.1 * step.1).abs();
            self.touch = if along_edge > across_edge {
                // The rotation below counts from `start`, so its time does too
                dt = elapsed;
                Touch::Ring {
                    angle: angle_of(start),
                    travel: 0,
                    recent: Recent::new(),
                }
            } else {
                Touch::Mouse
            };
        }
        match &mut self.touch {
            Touch::Ring {
                angle,
                travel,
                recent,
            } => {
                let new_angle = angle_of(pos);
                let turned = if is_within(pos, TRACK_INNER) {
                    0
                } else {
                    i32::from(new_angle.wrapping_sub(*angle) as i16)
                };
                *angle = new_angle;
                recent.push(turned, dt);
                *travel += turned;
                Motion::Ring(take_steps(travel))
            }
            _ => Motion::Mouse,
        }
    }

    /// Ends the touch, `silent` ms after its last sample. Returns whether the
    /// ring glides on: then call [`EdgeRing::on_glide_frame`] every
    /// [`GLIDE_FRAME_MS`].
    pub fn on_lift(&mut self, silent: u32) -> bool {
        let glide = match &self.touch {
            Touch::Ring { travel, recent, .. } => {
                let speed = recent.speed(silent);
                (speed.abs() >= per_frame(GLIDE_START_SPEED)).then_some(Touch::Gliding {
                    speed,
                    travel: *travel,
                })
            }
            _ => None,
        };
        self.touch = glide.unwrap_or(Touch::New);
        glide.is_some()
    }

    /// Rotation steps of the next glide frame, clockwise positive, or `None`
    /// once the glide is over.
    pub fn on_glide_frame(&mut self) -> Option<i32> {
        let Touch::Gliding { speed, travel } = &mut self.touch else {
            return None;
        };
        *speed = *speed * (1000 - GLIDE_DECAY_PER_MILLE) / 1000;
        if speed.abs() < per_frame(GLIDE_STOP_SPEED) {
            self.touch = Touch::New;
            return None;
        }
        *travel += *speed;
        Some(take_steps(travel))
    }
}

impl Default for EdgeRing {
    fn default() -> Self {
        Self::new()
    }
}

/// Takes the whole steps out of `travel`. Rounds towards zero, so undoing a
/// step takes a whole step back.
fn take_steps(travel: &mut i32) -> i32 {
    let steps = *travel / STEP;
    *travel -= steps * STEP;
    steps
}

/// Rotation per glide frame at a speed in steps per second
const fn per_frame(steps_per_second: i32) -> i32 {
    steps_per_second * STEP * GLIDE_FRAME_MS as i32 / 1000
}

/// Whether the vector is shorter than `length`
fn is_within((x, y): (i32, i32), length: i32) -> bool {
    x * x + y * y < length * length
}

/// Direction from the centre, growing clockwise (Y points down)
fn angle_of((x, y): (i32, i32)) -> u16 {
    let turns = libm::atan2f(y as f32, x as f32) / (2.0 * PI);
    (turns * TURN as f32) as i32 as u16
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::vec::Vec;

    /// Position at `degrees` clockwise from the right, `radius` from the centre
    fn at(degrees: f32, radius: f32) -> (i32, i32) {
        let radians = degrees.to_radians();
        (
            512 + (radius * radians.cos()).round() as i32,
            512 + (radius * radians.sin()).round() as i32,
        )
    }

    /// One touch through all positions
    fn touch(positions: impl IntoIterator<Item = (i32, i32)>) -> Vec<Motion> {
        let mut ring = EdgeRing::new();
        positions
            .into_iter()
            .map(|(x, y)| ring.on_sample(x, y, 10))
            .collect()
    }

    fn steps(motions: &[Motion]) -> i32 {
        motions
            .iter()
            .map(|motion| {
                if let Motion::Ring(steps) = motion {
                    *steps
                } else {
                    0
                }
            })
            .sum()
    }

    /// Two degrees per sample from `from` to `to` degrees
    fn arc(from: i32, to: i32, radius: f32) -> impl Iterator<Item = (i32, i32)> {
        let count = (to - from).abs() / 2;
        let sign = (to - from).signum();
        (0..=count).map(move |i| at((from + sign * i * 2) as f32, radius))
    }

    #[test]
    fn clockwise_turn_gives_24_steps() {
        // Two degrees over, against rounding of the positions
        assert_eq!(steps(&touch(arc(0, 362, 470.0))), 24);
    }

    #[test]
    fn counterclockwise_turn_gives_minus_24_steps() {
        assert_eq!(steps(&touch(arc(0, -362, 470.0))), -24);
    }

    #[test]
    fn steps_do_not_depend_on_the_start_angle() {
        for start in (0..360).step_by(10) {
            assert_eq!(
                steps(&touch(arc(start, start + 92, 450.0))),
                6,
                "from {start} degrees"
            );
        }
    }

    #[test]
    fn every_step_comes_alone_at_normal_speed() {
        let motions = touch(arc(0, 720, 470.0));
        assert!(
            motions
                .iter()
                .all(|m| !matches!(m, Motion::Ring(steps) if *steps > 1))
        );
    }

    #[test]
    fn middle_start_stays_a_mouse_on_the_edge() {
        let slide = (0..=480).step_by(20).map(|radius| at(0.0, radius as f32));
        let motions = touch(slide.chain(arc(0, 180, 480.0)));
        assert!(motions.iter().all(|m| *m == Motion::Mouse));
    }

    #[test]
    fn inward_move_from_the_edge_becomes_a_mouse() {
        for angle in (0..360).step_by(30) {
            let inward = (0..=400)
                .step_by(10)
                .map(|moved| at(angle as f32, 480.0 - moved as f32));
            let motions = touch(inward);
            assert_eq!(motions[0], Motion::Undecided);
            assert_eq!(motions[2], Motion::Undecided);
            assert!(
                motions[5..].iter().all(|m| *m == Motion::Mouse),
                "from {angle} degrees"
            );
        }
    }

    #[test]
    fn tap_on_the_edge_sends_nothing() {
        let motions = touch([at(45.0, 470.0), at(46.0, 465.0), at(45.0, 472.0)]);
        assert!(motions.iter().all(|m| *m == Motion::Undecided));
    }

    #[test]
    fn resting_finger_does_not_flicker() {
        // Stops right after a step, then jitters by two degrees
        let jitter = (0..50).map(|i| at(if i % 2 == 0 { 45.0 } else { 47.0 }, 470.0));
        let motions = touch(arc(0, 46, 470.0).chain(jitter));
        assert_eq!(steps(&motions), 3);
        assert_eq!(steps(&motions[24..]), 0);
    }

    #[test]
    fn crossing_the_centre_does_not_turn() {
        let approach = arc(0, 20, 470.0);
        let across = (-190..=190)
            .step_by(10)
            .map(|radius| at(20.0, -radius as f32));
        let motions = touch(approach.chain(across));
        assert_eq!(steps(&motions), 1);
    }

    #[test]
    fn a_new_touch_is_judged_again() {
        let mut ring = EdgeRing::new();
        assert_eq!(ring.on_sample(512, 512, 10), Motion::Mouse);
        ring.start_touch();
        let (x, y) = at(0.0, 470.0);
        assert_eq!(ring.on_sample(x, y, 10), Motion::Undecided);
        ring.force_mouse();
        assert_eq!(ring.on_sample(x, y, 10), Motion::Mouse);
    }

    /// A ring after circling 90 degrees at `speed` degrees per 10 ms sample
    fn circled(speed: f32) -> EdgeRing {
        let mut ring = EdgeRing::new();
        for i in 0..=(90.0 / speed.abs()) as i32 {
            let (x, y) = at(i as f32 * speed, 470.0);
            ring.on_sample(x, y, 10);
        }
        ring
    }

    /// Steps of each frame until the glide ends
    fn glide(ring: &mut EdgeRing) -> Vec<i32> {
        let frames: Vec<i32> = core::iter::from_fn(|| ring.on_glide_frame())
            .take(1000)
            .collect();
        assert!(frames.len() < 1000, "the glide does not end");
        frames
    }

    #[test]
    fn lift_while_circling_glides_on_in_the_same_direction() {
        // One turn per second
        for (speed, expected) in [(3.6, 4..=6), (-3.6, -6..=-4)] {
            let mut ring = circled(speed);
            assert!(ring.on_lift(10));
            let steps = glide(&mut ring).iter().sum::<i32>();
            assert!(expected.contains(&steps), "{steps} steps at {speed}");
        }
    }

    #[test]
    fn faster_circling_glides_further() {
        let mut slow = circled(3.6);
        let mut fast = circled(7.2);
        assert!(slow.on_lift(10) && fast.on_lift(10));
        assert!(glide(&mut fast).iter().sum::<i32>() > glide(&mut slow).iter().sum());
    }

    #[test]
    fn glide_slows_down() {
        let mut ring = circled(7.2);
        assert!(ring.on_lift(10));
        let frames = glide(&mut ring);
        let at: Vec<usize> = (0..frames.len()).filter(|&i| frames[i] != 0).collect();
        let gaps: Vec<usize> = at.windows(2).map(|pair| pair[1] - pair[0]).collect();
        // One frame of rounding
        assert!(gaps.windows(2).all(|pair| pair[1] + 1 >= pair[0]));
        assert!(gaps[gaps.len() - 1] > 2 * gaps[0], "{gaps:?}");
    }

    #[test]
    fn slow_circling_does_not_glide() {
        // A quarter turn per second, 6 steps
        assert!(!circled(0.9).on_lift(10));
    }

    #[test]
    fn finger_that_rests_before_the_lift_does_not_glide() {
        let mut ring = circled(3.6);
        let (x, y) = at(90.0, 470.0);
        for _ in 0..SPEED_WINDOW {
            ring.on_sample(x, y, 10);
        }
        assert!(!ring.on_lift(10));
        // Also when the pad sends no samples meanwhile
        assert!(!circled(3.6).on_lift(100));
    }

    #[test]
    fn skewed_last_sample_does_not_change_the_glide() {
        let mut ring = circled(3.6);
        let (x, y) = at(60.0, 470.0);
        ring.on_sample(x, y, 10);
        assert!(ring.on_lift(10));
        assert!(glide(&mut ring).iter().sum::<i32>() > 0);
    }

    #[test]
    fn undecided_time_counts_for_the_lift_speed() {
        // Creeps along the edge for 100 ms, and lifts right after it is a ring
        let mut ring = EdgeRing::new();
        let motions: Vec<Motion> = (0..=10)
            .map(|i| at(i as f32 * 0.4, 470.0))
            .map(|(x, y)| ring.on_sample(x, y, 10))
            .collect();
        assert_eq!(motions[9], Motion::Undecided);
        assert_eq!(motions[10], Motion::Ring(0));
        assert!(!ring.on_lift(10));
    }

    #[test]
    fn new_touch_stops_the_glide() {
        let mut ring = circled(7.2);
        assert!(ring.on_lift(10));
        assert!(ring.on_glide_frame().is_some());
        ring.start_touch();
        assert_eq!(ring.on_glide_frame(), None);
        assert_eq!(ring.on_sample(512, 512, 10), Motion::Mouse);
    }

    #[test]
    fn mouse_and_tap_do_not_glide() {
        let mut ring = EdgeRing::new();
        assert!(!ring.on_lift(10));
        for x in [400, 450, 500] {
            ring.on_sample(x, 512, 10);
        }
        assert!(!ring.on_lift(10));
        ring.start_touch();
        let (x, y) = at(45.0, 470.0);
        ring.on_sample(x, y, 10);
        assert!(!ring.on_lift(10));
    }
}
