//! Edge ring of the round trackpad: circling a finger along the pad's edge
//! gives rotation steps, like a jog wheel. The middle stays a mouse.
//!
//! Where a touch starts decides what it is until the finger lifts. In the
//! middle it is a mouse, also when it slides over the edge later. In the ring
//! it is undecided until the finger has moved a little: motion along the edge
//! makes it a ring touch, motion inward or outward a mouse.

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
    Undecided {
        start: (i32, i32),
    },
    /// `travel` is the rotation not yet given out as steps
    Ring {
        angle: u16,
        travel: i32,
    },
}

/// Follows one touch at a time. Call [`EdgeRing::start_touch`] when a finger
/// lands, then [`EdgeRing::on_sample`] with every position.
pub struct EdgeRing {
    touch: Touch,
}

impl EdgeRing {
    pub const fn new() -> Self {
        Self { touch: Touch::New }
    }

    /// Forgets the last touch.
    pub fn start_touch(&mut self) {
        self.touch = Touch::New;
    }

    /// Makes the current touch a mouse until the finger lifts.
    pub fn force_mouse(&mut self) {
        self.touch = Touch::Mouse;
    }

    /// Takes the finger's next position, 0 to 1024 on both axes.
    pub fn on_sample(&mut self, x: i32, y: i32) -> Motion {
        let pos = (x - CENTER, y - CENTER);
        if let Touch::New = self.touch {
            self.touch = if is_within(pos, RING_INNER) {
                Touch::Mouse
            } else {
                Touch::Undecided { start: pos }
            };
        }
        if let Touch::Undecided { start } = self.touch {
            let step = (pos.0 - start.0, pos.1 - start.1);
            if is_within(step, DECIDE_DISTANCE) {
                return Motion::Undecided;
            }
            let along_edge = (start.0 * step.1 - start.1 * step.0).abs();
            let across_edge = (start.0 * step.0 + start.1 * step.1).abs();
            self.touch = if along_edge > across_edge {
                Touch::Ring {
                    angle: angle_of(start),
                    travel: 0,
                }
            } else {
                Touch::Mouse
            };
        }
        match &mut self.touch {
            Touch::Ring { angle, travel } => {
                let new_angle = angle_of(pos);
                if !is_within(pos, TRACK_INNER) {
                    *travel += i32::from(new_angle.wrapping_sub(*angle) as i16);
                }
                *angle = new_angle;
                // Rounds towards zero, so undoing a step takes a whole step back
                let steps = *travel / STEP;
                *travel -= steps * STEP;
                Motion::Ring(steps)
            }
            _ => Motion::Mouse,
        }
    }
}

impl Default for EdgeRing {
    fn default() -> Self {
        Self::new()
    }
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
            .map(|(x, y)| ring.on_sample(x, y))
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
        assert_eq!(ring.on_sample(512, 512), Motion::Mouse);
        ring.start_touch();
        let (x, y) = at(0.0, 470.0);
        assert_eq!(ring.on_sample(x, y), Motion::Undecided);
        ring.force_mouse();
        assert_eq!(ring.on_sample(x, y), Motion::Mouse);
    }
}
