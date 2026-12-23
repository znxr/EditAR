use std::{
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};

use gpui::{Animation, AnimationElement, AnimationExt, IntoElement};

pub const LENGTH: Duration = Duration::from_millis(220);
const GLIDE: Duration = Duration::from_millis(340);

fn ease(delta: f32) -> f32 {
    1. - (1. - delta.clamp(0., 1.)).powi(3)
}

pub fn lerp(from: f32, to: f32, delta: f32) -> f32 {
    from + (to - from) * delta
}

fn progress(started: Instant, length: Duration) -> f32 {
    (started.elapsed().as_secs_f32() / length.as_secs_f32()).min(1.)
}

#[derive(Clone, Copy)]
pub struct Motion {
    turn: usize,
    from: f32,
    to: f32,
    started: Option<Instant>,
}

impl Motion {
    pub fn new(value: f32) -> Self {
        Self {
            turn: 0,
            from: value,
            to: value,
            started: None,
        }
    }

    pub fn value(&self) -> f32 {
        lerp(
            self.from,
            self.to,
            self.started
                .map_or(1., |started| ease(progress(started, LENGTH))),
        )
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn rests_at(&self, value: f32) -> bool {
        self.to == value
            && self
                .started
                .is_none_or(|started| progress(started, LENGTH) >= 1.)
    }

    pub fn set(&mut self, target: f32) -> bool {
        if self.to == target {
            return false;
        }
        let calm = theme::CALM.load(Relaxed);
        *self = Self {
            turn: self.turn + 1,
            from: if calm { target } else { self.value() },
            to: target,
            started: (!calm).then(Instant::now),
        };
        true
    }

    pub fn animate<E: IntoElement + 'static>(
        self,
        id: &'static str,
        element: E,
        change: impl Fn(E, f32) -> E + 'static,
    ) -> AnimationElement<E> {
        element.with_animation(
            (id, self.turn),
            Animation::new(LENGTH).with_easing(ease),
            move |element, delta| change(element, lerp(self.from, self.to, delta)),
        )
    }
}

#[derive(Clone, Copy)]
pub struct Glide {
    started: Instant,
    from: f32,
}

impl Glide {
    pub fn new(from: f32) -> Self {
        Self {
            started: Instant::now(),
            from,
        }
    }

    pub fn left(&self) -> Option<f32> {
        let progress = progress(self.started, GLIDE);
        (progress < 1. && !theme::CALM.load(Relaxed)).then(|| self.from * (1. - ease(progress)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_motion_turns_around_from_where_it_is() {
        let mut motion = Motion::new(1.);
        assert!(motion.rests_at(1.) && !motion.set(1.));
        assert!(motion.set(0.) && !motion.rests_at(0.) && motion.value() > 0.9);
        motion.started = Instant::now().checked_sub(LENGTH);
        assert!(motion.rests_at(0.) && motion.value() == 0.);
    }
}
