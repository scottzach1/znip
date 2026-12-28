//! Making one sound of several that come in pieces, each with the time when it was heard.

use std::collections::VecDeque;

/// Pairs of samples, for left and right, in a millisecond.
pub const RATE: u64 = 48;

/// How far a piece may be from where the one before it ended, in pairs of samples. The time
/// that it comes is never exact, and moving it for that could be heard.
const TOLERANCE: u64 = 80 * RATE;

/// How much may be ahead of what was taken, in pairs of samples. More is a mistake.
const MAX_AHEAD: u64 = 60_000 * RATE;

pub struct Mixer {
    /// How many pairs were taken.
    taken: u64,
    /// The sums of those after that.
    ahead: VecDeque<[i32; 2]>,
    /// Where the next piece of each source goes, once it has sent one.
    next: Vec<Option<u64>>,
}

impl Mixer {
    pub fn new(sources: usize) -> Self {
        Self {
            taken: 0,
            ahead: VecDeque::new(),
            next: vec![None; sources],
        }
    }

    /// Adds what a source has sent until this time.
    pub fn add(&mut self, source: usize, milliseconds: u64, samples: &[[i16; 2]]) {
        let Some(next) = self.next.get_mut(source) else {
            return;
        };
        let length = samples.len() as u64;
        let heard = milliseconds.saturating_mul(RATE).saturating_sub(length);
        // More than time has passed for, as some send at the start. It would sound twice.
        if next.is_some_and(|next| next > heard.saturating_add(TOLERANCE)) {
            return;
        }
        let close = next.filter(|next| next.abs_diff(heard) <= TOLERANCE);
        let start = close.unwrap_or(heard);
        if start.saturating_add(length) > self.taken.saturating_add(MAX_AHEAD) {
            return;
        }
        *next = Some(start + length);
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
        self.next.fill(None);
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
