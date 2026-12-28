//! Making one sound of several that come in pieces, each with the time when it was heard.

use std::collections::VecDeque;

/// Pairs of samples, for left and right, in a millisecond.
pub const RATE: u64 = 48;

/// How late a piece may come, after others were on time. What comes with it is not lost then.
const LATE: u64 = 180 * RATE;
/// How early, in the same way. Some send a lot at the start.
const EARLY: u64 = 80 * RATE;
/// How far a source may be from the time for a whole second. Its clock is never exact, and
/// moving it can be heard.
const DRIFT: i64 = 40 * RATE as i64;

/// How much may be ahead of what was taken, in pairs of samples. More is a mistake.
const MAX_AHEAD: u64 = 60_000 * RATE;

pub struct Mixer {
    /// How many pairs were taken.
    taken: u64,
    /// The sums of those after that.
    ahead: VecDeque<[i32; 2]>,
    sources: Vec<Option<Source>>,
}

/// One that has sent something since the last pause.
#[derive(Clone)]
struct Source {
    /// Where its next piece goes.
    next: u64,
    /// How late its pieces came at least, in the second under way.
    least: i64,
    /// When that second began.
    since: u64,
    /// How much to leave out, as it was early all the time.
    extra: u64,
}

impl Mixer {
    pub fn new(sources: usize) -> Self {
        Self {
            taken: 0,
            ahead: VecDeque::new(),
            sources: vec![None; sources],
        }
    }

    /// Adds what a source has sent until this time.
    pub fn add(&mut self, source: usize, milliseconds: u64, samples: &[[i16; 2]]) {
        let Some(source) = self.sources.get_mut(source) else {
            return;
        };
        let length = samples.len() as u64;
        let heard = milliseconds.saturating_mul(RATE).saturating_sub(length);
        if heard > self.taken.saturating_add(MAX_AHEAD) {
            return;
        }
        // More than time has passed for would sound twice.
        let is_early = |source: &Source| source.next > heard + EARLY;
        if source.as_ref().is_some_and(is_early) {
            return;
        }
        let close = source.take().filter(|source| heard <= source.next + LATE);
        let mut now = close.unwrap_or(Source {
            next: heard,
            least: i64::MAX,
            since: heard,
            extra: 0,
        });
        now.least = now.least.min(heard as i64 - now.next as i64);
        if heard >= now.since + 1000 * RATE {
            // All of that second was late or early, so this is no accident.
            if now.least > DRIFT {
                now.next += now.least.unsigned_abs();
            } else if now.least < -DRIFT {
                // Moving it back would let it sound twice.
                now.extra = now.least.unsigned_abs();
            }
            (now.least, now.since) = (i64::MAX, heard);
        }
        if now.extra > 0 {
            now.extra = now.extra.saturating_sub(length);
            *source = Some(now);
            return;
        }
        let start = now.next;
        now.next += length;
        *source = Some(now);
        // Too late for what was taken already.
        let late = self.taken.saturating_sub(start);
        let at = start.saturating_sub(self.taken) as usize;
        let samples = samples.iter().skip(late as usize);
        let needed = at + samples.len();
        if self.ahead.len() < needed {
            self.ahead.resize(needed, [0; 2]);
        }
        for (sum, sample) in self.ahead.range_mut(at..needed).zip(samples) {
            sum[0] += i32::from(sample[0]);
            sum[1] += i32::from(sample[1]);
        }
    }

    /// The next piece of each source has nothing to do with the last.
    pub fn pause(&mut self) {
        self.sources.fill(None);
    }

    /// Takes what comes before this time, as bytes, and tells at which it starts. It is
    /// silent where nothing was heard. Nothing if that was taken before.
    pub fn take(&mut self, milliseconds: u64) -> Option<(u64, Vec<u8>)> {
        let start = self.taken / RATE;
        let count = milliseconds.checked_sub(start).filter(|count| *count > 0)? * RATE;
        let known = self.ahead.len().min(count as usize);
        let mut bytes = Vec::with_capacity(count as usize * 4);
        for sample in self.ahead.drain(..known).flatten() {
            let sample = sample.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
            bytes.extend(sample.to_le_bytes());
        }
        bytes.resize(count as usize * 4, 0);
        self.taken += count;
        Some((start, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(bytes: &[u8]) -> Vec<i16> {
        let pairs = bytes.as_chunks::<2>().0.iter();
        pairs.map(|bytes| i16::from_le_bytes(*bytes)).collect()
    }

    fn piece(milliseconds: u64, value: i16) -> Vec<[i16; 2]> {
        vec![[value, -value]; (milliseconds * RATE) as usize]
    }

    #[test]
    fn sources_add_up_and_stay_in_range() {
        let mut mixer = Mixer::new(2);
        mixer.add(0, 20, &piece(20, 300));
        mixer.add(1, 20, &piece(10, 40));
        mixer.add(0, 40, &piece(20, 30_000));
        mixer.add(1, 30, &piece(10, 30_000));
        let (start, bytes) = mixer.take(40).unwrap();
        let samples = self::samples(&bytes);
        assert_eq!((start, samples.len()), (0, 40 * 48 * 2));
        let at = |time: usize| [samples[time * 96], samples[time * 96 + 1]];
        // The first piece of a source is where it was heard.
        assert_eq!(at(5), [300, -300]);
        assert_eq!(at(12), [340, -340]);
        assert_eq!(at(25), [i16::MAX, i16::MIN]);
        assert_eq!(at(35), [30_000, -30_000]);
        mixer.add(0, 60, &piece(20, i16::MAX));
        mixer.add(1, 160, &piece(120, i16::MAX));
        let samples = self::samples(&mixer.take(50).unwrap().1);
        assert_eq!(samples[..2], [i16::MAX, i16::MIN]);
    }

    #[test]
    fn small_delays_leave_no_gap_but_long_ones_do() {
        let mut mixer = Mixer::new(1);
        for count in 1..=50_u64 {
            // Each comes up to 15 milliseconds late.
            mixer.add(0, count * 20 + (count - 1) % 4 * 5, &piece(20, 7));
        }
        let (_, bytes) = mixer.take(1000).unwrap();
        assert!(samples(&bytes).iter().all(|&sample| sample.abs() == 7));
        // Nothing for a second, and then again.
        mixer.add(0, 2020, &piece(20, 7));
        let (start, bytes) = mixer.take(2020).unwrap();
        let samples = samples(&bytes);
        assert_eq!((start, samples.len()), (1000, 1020 * 96));
        assert!(samples[..1000 * 96].iter().all(|&sample| sample == 0));
        assert!(samples[1000 * 96..].iter().all(|&sample| sample != 0));
    }

    #[test]
    fn a_short_wait_loses_nothing() {
        let mut mixer = Mixer::new(1);
        for count in 1..=100_u64 {
            // For a moment nothing comes, and then all of it at once.
            let time = if (40..48).contains(&count) { 48 } else { count };
            mixer.add(0, time * 20, &piece(20, 7));
        }
        let (_, bytes) = mixer.take(2000).unwrap();
        assert!(samples(&bytes).iter().all(|&sample| sample.abs() == 7));
    }

    #[test]
    fn a_source_with_another_clock_stays_close() {
        // A piece is 20 milliseconds long, but comes every 19 or 21.
        for every in [19, 21_u64] {
            let mut mixer = Mixer::new(1);
            let mut loudest = 0;
            for count in 1..=2000 {
                mixer.add(0, count * every, &piece(20, 7));
                let source = mixer.sources[0].as_ref().unwrap();
                let off = (count * every * RATE).abs_diff(source.next);
                assert!(off <= 110 * RATE, "{every} {count} {off}");
                let taken = mixer.take((count * every).saturating_sub(200));
                let taken = taken.map(|(_, bytes)| samples(&bytes));
                loudest = loudest.max(taken.into_iter().flatten().max().unwrap_or(0));
            }
            assert_eq!(loudest, 7);
        }
    }

    #[test]
    fn a_source_never_overlaps_itself() {
        let mut mixer = Mixer::new(1);
        // Half a second at once, and then in time.
        for count in 1..=50_u64 {
            mixer.add(0, 20.max((count * 20).saturating_sub(500)), &piece(20, 7));
        }
        let (_, bytes) = mixer.take(500).unwrap();
        assert!(samples(&bytes).iter().all(|&sample| sample.abs() == 7));
    }

    #[test]
    fn a_pause_changes_the_delay() {
        let mut mixer = Mixer::new(1);
        mixer.add(0, 20, &piece(20, 7));
        mixer.pause();
        mixer.add(0, 70, &piece(20, 7));
        let samples = samples(&mixer.take(70).unwrap().1);
        let at = |time: usize| samples[time * 96];
        assert_eq!([10, 30, 60].map(at), [7, 0, 7]);
    }

    #[test]
    fn what_is_late_or_senseless_is_left_out() {
        let mut mixer = Mixer::new(1);
        assert_eq!(mixer.take(0), None);
        assert_eq!(mixer.take(500).unwrap().1.len(), 500 * 48 * 4);
        assert_eq!(mixer.take(500), None);
        mixer.add(0, 510, &piece(20, 7));
        mixer.add(0, u64::MAX, &piece(20, 7));
        mixer.add(5, 510, &piece(20, 7));
        mixer.pause();
        mixer.add(0, 400, &piece(20, 7));
        let (start, bytes) = mixer.take(520).unwrap();
        let samples = samples(&bytes);
        assert_eq!(start, 500);
        assert_eq!(samples.iter().filter(|&&sample| sample != 0).count(), 960);
        assert_eq!(samples[959].abs(), 7);
    }
}
