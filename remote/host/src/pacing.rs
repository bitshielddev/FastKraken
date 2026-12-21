use std::time::{Duration, Instant};

use fk_remote_protocol::{FRAME_NUMBER_AT, FRAME_SEQ_AT, FRAME_WIDTH_AT};

pub const LONGEST_WAIT: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Pacing {
    sent: u32,
    handled: u32,
    in_flight: Option<Instant>,
    last: Vec<u8>,
    waiting: Option<Vec<u8>>,
    forced: bool,
}

impl Pacing {
    pub fn force(&mut self) {
        self.forced = true;
    }

    pub fn is_forced(&self) -> bool {
        self.forced
    }

    pub fn handled(&mut self, seq: u32) {
        self.handled = seq;
    }

    pub fn wait(&self, now: Instant) -> Duration {
        self.in_flight.map_or(Duration::ZERO, |sent| LONGEST_WAIT.saturating_sub(now.saturating_duration_since(sent)))
    }

    pub fn is_clear(&self, now: Instant) -> bool {
        self.wait(now).is_zero()
    }

    pub fn offer(&mut self, frame: Vec<u8>, now: Instant) -> Option<Vec<u8>> {
        if !self.forced && self.last.get(FRAME_WIDTH_AT..) == Some(&frame[FRAME_WIDTH_AT..]) {
            self.waiting = None;
            return None;
        }
        self.waiting = Some(frame);
        self.release(now)
    }

    pub fn release(&mut self, now: Instant) -> Option<Vec<u8>> {
        if !self.is_clear(now) {
            return None;
        }
        let mut frame = self.waiting.take()?;
        self.sent += 1;
        self.in_flight = Some(now);
        self.forced = false;
        frame[FRAME_NUMBER_AT..FRAME_NUMBER_AT + 4].copy_from_slice(&self.sent.to_le_bytes());
        frame[FRAME_SEQ_AT..FRAME_SEQ_AT + 4].copy_from_slice(&std::mem::take(&mut self.handled).to_le_bytes());
        self.last.clone_from(&frame);
        Some(frame)
    }

    pub fn acknowledge(&mut self, frame: u32, now: Instant) -> Option<Vec<u8>> {
        if frame != self.sent {
            return None;
        }
        self.in_flight = None;
        self.release(now)
    }

    pub fn settle(&mut self) {
        if self.waiting.is_none() {
            self.handled = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use fk_remote_protocol::{Binary, FrameEncoder, FrameHeader, decode};

    use super::*;

    fn frame(width: f32) -> Vec<u8> {
        FrameEncoder::new(FrameHeader { number: 0, seq: 0, width, height: 1., scale: 1. }).finish()
    }

    fn header(frame: Option<Vec<u8>>) -> Option<(u32, u32, f32)> {
        frame.map(|bytes| match decode(&bytes).unwrap() {
            Binary::Frame(frame) => (frame.header.number, frame.header.seq, frame.header.width),
            _ => panic!("not a frame"),
        })
    }

    #[test]
    fn one_frame_is_in_flight_until_it_is_acknowledged() {
        let start = Instant::now();
        let mut pacing = Pacing::default();
        assert!(pacing.is_clear(start));
        assert_eq!(header(pacing.offer(frame(1.), start)), Some((1, 0, 1.)));
        assert!(!pacing.is_clear(start));
        assert_eq!(header(pacing.acknowledge(1, start)), None);
        assert!(pacing.is_clear(start));
        assert_eq!(header(pacing.offer(frame(2.), start)), Some((2, 0, 2.)));
        assert_eq!(header(pacing.acknowledge(1, start)), None);
        assert_eq!(header(pacing.acknowledge(3, start)), None);
        assert!(!pacing.is_clear(start));
    }

    #[test]
    fn a_silent_browser_gets_one_frame_a_second() {
        let start = Instant::now();
        let mut pacing = Pacing::default();
        pacing.offer(frame(1.), start);
        let almost = start + LONGEST_WAIT - Duration::from_millis(1);
        assert!(!pacing.is_clear(almost));
        assert_eq!(pacing.wait(almost), Duration::from_millis(1));
        assert_eq!(header(pacing.release(almost)), None);
        let later = start + LONGEST_WAIT;
        assert!(pacing.is_clear(later));
        assert_eq!(header(pacing.offer(frame(2.), later)), Some((2, 0, 2.)));
        assert!(!pacing.is_clear(later));
    }

    #[test]
    fn only_the_newest_frame_waits_for_the_acknowledgement() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.offer(frame(1.), now);
        pacing.handled(7);
        assert_eq!(header(pacing.offer(frame(2.), now)), None);
        pacing.handled(8);
        assert_eq!(header(pacing.offer(frame(3.), now)), None);
        assert_eq!(header(pacing.acknowledge(1, now)), Some((2, 8, 3.)));
        assert_eq!(header(pacing.acknowledge(2, now)), None);
        pacing.offer(frame(4.), now);
        assert_eq!(header(pacing.offer(frame(5.), now)), None);
        assert_eq!(header(pacing.offer(frame(4.), now)), None);
        assert_eq!(header(pacing.acknowledge(3, now)), None);
    }

    #[test]
    fn repeats_are_dropped_unless_they_are_forced() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.offer(frame(1.), now);
        pacing.acknowledge(1, now);
        pacing.handled(4);
        assert_eq!(header(pacing.offer(frame(1.), now)), None);
        assert!(pacing.is_clear(now));
        pacing.force();
        assert!(pacing.is_forced());
        assert_eq!(header(pacing.offer(frame(1.), now)), Some((2, 4, 1.)));
        assert!(!pacing.is_forced());
    }

    #[test]
    fn a_forced_frame_waits_too() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.offer(frame(1.), now);
        pacing.force();
        assert_eq!(header(pacing.offer(frame(1.), now)), None);
        assert!(pacing.is_forced());
        assert_eq!(header(pacing.acknowledge(1, now)), Some((2, 0, 1.)));
        assert!(!pacing.is_forced());
    }

    #[test]
    fn an_input_is_named_once_and_only_by_the_frame_it_caused() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.handled(3);
        assert_eq!(header(pacing.offer(frame(1.), now)), Some((1, 3, 1.)));
        pacing.acknowledge(1, now);
        assert_eq!(header(pacing.offer(frame(2.), now)), Some((2, 0, 2.)));
        pacing.acknowledge(2, now);
        pacing.handled(4);
        pacing.settle();
        assert_eq!(header(pacing.offer(frame(3.), now)), Some((3, 0, 3.)));
        pacing.handled(5);
        pacing.offer(frame(4.), now);
        pacing.settle();
        assert_eq!(header(pacing.acknowledge(3, now)), Some((4, 5, 4.)));
    }
}
