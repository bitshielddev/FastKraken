use std::collections::VecDeque;
use std::time::{Duration, Instant};

use fk_remote_protocol::{FRAME_NUMBER_AT, FRAME_SEQ_AT, FRAME_WIDTH_AT};

const MOST_ON_THE_WAY: usize = 4;
const QUEUED: Duration = Duration::from_millis(24);
const DRIFT: u32 = 32;

struct Sent {
    number: u32,
    at: Instant,
}

pub struct Pacing {
    sent: u32,
    handled: u32,
    on_the_way: VecDeque<Sent>,
    room: usize,
    quickest: Option<Duration>,
    last: Vec<u8>,
    waiting: Option<Vec<u8>>,
    forced: bool,
}

impl Default for Pacing {
    fn default() -> Self {
        Self {
            sent: 0,
            handled: 0,
            on_the_way: VecDeque::new(),
            room: 1,
            quickest: None,
            last: Vec::new(),
            waiting: None,
            forced: false,
        }
    }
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

    pub fn is_urgent(&self) -> bool {
        self.forced || self.handled != 0
    }

    pub fn is_clear(&self) -> bool {
        self.on_the_way.len() < self.room
    }

    pub fn changes(&self, frame: &[u8]) -> bool {
        self.waiting.as_ref().unwrap_or(&self.last).get(FRAME_WIDTH_AT..) != Some(&frame[FRAME_WIDTH_AT..])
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
        if !self.is_clear() {
            return None;
        }
        let mut frame = self.waiting.take()?;
        self.sent += 1;
        self.on_the_way.push_back(Sent { number: self.sent, at: now });
        self.forced = false;
        frame[FRAME_NUMBER_AT..FRAME_NUMBER_AT + 4].copy_from_slice(&self.sent.to_le_bytes());
        frame[FRAME_SEQ_AT..FRAME_SEQ_AT + 4].copy_from_slice(&std::mem::take(&mut self.handled).to_le_bytes());
        self.last.clone_from(&frame);
        Some(frame)
    }

    pub fn acknowledge(&mut self, frame: u32, now: Instant) -> Option<Vec<u8>> {
        if frame > self.sent {
            return None;
        }
        while let Some(sent) = self.on_the_way.pop_front_if(|sent| sent.number <= frame) {
            if sent.number == frame {
                self.adapt(now.saturating_duration_since(sent.at));
            }
        }
        self.release(now)
    }

    fn adapt(&mut self, took: Duration) {
        let quickest = self.quickest.map_or(took, |quickest| took.min(quickest + took.saturating_sub(quickest) / DRIFT));
        self.quickest = Some(quickest);
        self.room = if took > quickest + QUEUED { self.room - 1 } else { self.room + 1 }.clamp(1, MOST_ON_THE_WAY);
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

    struct Road {
        delay: Duration,
        frame_takes: Duration,
        free_at: Instant,
        answers: VecDeque<(Instant, u32)>,
        longest: Duration,
        delivered: u32,
    }

    impl Road {
        fn carry(&mut self, frame: Option<Vec<u8>>, now: Instant) {
            let Some((number, ..)) = header(frame) else { return };
            self.free_at = self.free_at.max(now) + self.frame_takes;
            self.answers.push_back((self.free_at + self.delay, number));
            self.longest = self.longest.max(self.free_at + self.delay - now);
            self.delivered += 1;
        }
    }

    fn drive(delays: &[Duration], frame_takes: Duration, time: Duration) -> (Road, Pacing) {
        let start = Instant::now();
        let mut pacing = Pacing::default();
        let mut road = Road {
            delay: Duration::ZERO,
            frame_takes,
            free_at: start,
            answers: VecDeque::new(),
            longest: Duration::ZERO,
            delivered: 0,
        };
        for step in 0..time.as_millis() as u32 {
            let now = start + Duration::from_millis(step as u64);
            let part = step as usize * delays.len() / time.as_millis() as usize;
            if road.delay != delays[part] {
                (road.delay, road.longest, road.delivered) = (delays[part], Duration::ZERO, 0);
            }
            while let Some((_, number)) = road.answers.pop_front_if(|(at, _)| *at <= now) {
                road.carry(pacing.acknowledge(number, now), now);
            }
            if step % 16 == 0 {
                road.carry(pacing.offer(frame(step as f32 + 1.), now), now);
            }
        }
        (road, pacing)
    }

    #[test]
    fn the_first_frame_is_alone_until_it_is_acknowledged() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        assert!(pacing.is_clear());
        assert_eq!(header(pacing.offer(frame(1.), now)), Some((1, 0, 1.)));
        assert!(!pacing.is_clear());
        assert_eq!(header(pacing.offer(frame(2.), now)), None);
        assert_eq!(header(pacing.acknowledge(2, now)), None);
        assert_eq!(header(pacing.acknowledge(1, now)), Some((2, 0, 2.)));
        assert!(pacing.is_clear());
    }

    #[test]
    fn a_silent_browser_gets_no_more_than_the_room_allows() {
        let start = Instant::now();
        let mut pacing = Pacing::default();
        for number in 1..=20 {
            pacing.offer(frame(number as f32), start);
            pacing.acknowledge(number, start);
        }
        let sent = |step: u32| {
            let now = start + Duration::from_secs(step as u64);
            pacing.offer(frame(100. + step as f32), now).is_some() as usize
        };
        assert_eq!((0..100).map(sent).sum::<usize>(), MOST_ON_THE_WAY);
        assert_eq!(header(pacing.acknowledge(pacing.sent, start)).map(|(.., width)| width), Some(199.));
    }

    #[test]
    fn an_answer_to_an_older_frame_is_progress() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.offer(frame(1.), now);
        pacing.acknowledge(1, now);
        for number in 2..=3 {
            assert!(pacing.offer(frame(number as f32), now).is_some());
        }
        assert_eq!(header(pacing.offer(frame(4.), now)), None);
        assert_eq!(header(pacing.acknowledge(2, now)), Some((4, 0, 4.)));
        assert_eq!(pacing.on_the_way.len(), 2);
    }

    #[test]
    fn only_the_newest_frame_waits() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.offer(frame(1.), now);
        pacing.handled(7);
        assert_eq!(header(pacing.offer(frame(2.), now)), None);
        pacing.handled(8);
        assert_eq!(header(pacing.offer(frame(3.), now)), None);
        assert_eq!(header(pacing.acknowledge(1, now)), Some((2, 8, 3.)));
        assert_eq!(header(pacing.acknowledge(2, now)), None);
    }

    #[test]
    fn a_waiting_frame_is_dropped_when_the_picture_is_back_to_the_last_one() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.offer(frame(1.), now);
        assert_eq!(header(pacing.offer(frame(2.), now)), None);
        assert_eq!(header(pacing.offer(frame(1.), now)), None);
        assert_eq!(header(pacing.acknowledge(1, now)), None);
    }

    #[test]
    fn a_slow_link_never_has_a_growing_queue() {
        for frame_takes in [100, 400, 1500, 3000].map(Duration::from_millis) {
            let delay = Duration::from_millis(10);
            let (road, _) = drive(&[delay], frame_takes, Duration::from_secs(120));
            assert!(road.longest <= delay + 3 * frame_takes, "{:?} with frames of {frame_takes:?}", road.longest);
            let possible = Duration::from_secs(120).as_secs_f32() / frame_takes.as_secs_f32();
            assert!(road.delivered as f32 > 0.8 * possible, "{} of {possible} frames", road.delivered);
        }
    }

    #[test]
    fn a_long_way_is_filled_with_frames() {
        let (road, pacing) = drive(&[Duration::from_millis(40)], Duration::from_millis(1), Duration::from_secs(10));
        assert!(road.delivered > 550, "{} frames in 10 seconds", road.delivered);
        assert!(road.longest <= Duration::from_millis(45), "{:?}", road.longest);
        assert_eq!(pacing.room, MOST_ON_THE_WAY);
    }

    #[test]
    fn a_way_that_becomes_longer_is_filled_again() {
        let delays = [5, 80].map(Duration::from_millis);
        let (road, pacing) = drive(&delays, Duration::from_millis(1), Duration::from_secs(20));
        assert!(road.delivered > 300, "{} frames in 10 seconds", road.delivered);
        assert_eq!(pacing.room, MOST_ON_THE_WAY);
    }

    #[test]
    fn repeats_are_dropped_unless_they_are_forced() {
        let now = Instant::now();
        let mut pacing = Pacing::default();
        pacing.offer(frame(1.), now);
        pacing.acknowledge(1, now);
        pacing.handled(4);
        assert_eq!(header(pacing.offer(frame(1.), now)), None);
        assert!(pacing.is_clear());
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
        assert!(pacing.is_urgent());
        assert_eq!(header(pacing.offer(frame(1.), now)), Some((1, 3, 1.)));
        assert!(!pacing.is_urgent());
        pacing.acknowledge(1, now);
        assert_eq!(header(pacing.offer(frame(2.), now)), Some((2, 0, 2.)));
        pacing.acknowledge(2, now);
        pacing.handled(4);
        pacing.settle();
        assert!(!pacing.is_urgent());
        assert_eq!(header(pacing.offer(frame(3.), now)), Some((3, 0, 3.)));
        assert_eq!(header(pacing.offer(frame(4.), now)), Some((4, 0, 4.)));
        assert_eq!(header(pacing.offer(frame(5.), now)), Some((5, 0, 5.)));
        pacing.handled(5);
        assert_eq!(header(pacing.offer(frame(6.), now)), None);
        pacing.settle();
        assert_eq!(header(pacing.acknowledge(3, now)), Some((6, 5, 6.)));
    }
}
