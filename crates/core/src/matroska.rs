//! A stream of frames that each have a time, as `ffmpeg` reads it: Matroska, with the
//! pixels as they are, and maybe with sound. An element of it has a kind, a length, and what is in it.

use crate::geometry::Size;
use crate::sound::RATE;

/// What a part of the stream is.
#[derive(Clone, Copy)]
pub enum Track {
    Video = 1,
    Sound = 2,
}

/// What comes before the first frame. `rate` is how many come in a second at most.
pub fn start(size: Size, rate: u32, has_sound: bool) -> Vec<u8> {
    let kind = element(&[0x42, 0x82], b"matroska");
    let mut stream = element(&[0x1a, 0x45, 0xdf, 0xa3], &kind);
    // All the rest is in this one, whose length nobody knows yet.
    stream.extend([0x18, 0x53, 0x80, 0x67, 0x01]);
    stream.extend([0xff; 7]);
    // Times are in milliseconds.
    let unit = number(&[0x2a, 0xd7, 0xb1], 1_000_000);
    stream.extend(element(&[0x15, 0x49, 0xa9, 0x66], &unit));
    let video = [
        number(&[0xb0], size.width.into()),
        number(&[0xba], size.height.into()),
        // Three bytes for each pixel.
        element(&[0x2e, 0xb5, 0x24], b"RGB\x18"),
    ];
    let track = [
        // Its number, its name, and that it is a video.
        number(&[0xd7], 1),
        number(&[0x73, 0xc5], 1),
        number(&[0x83], 1),
        // How long a frame is, in nanoseconds. Only the last one needs it.
        number(&[0x23, 0xe3, 0x83], 1_000_000_000 / u64::from(rate.max(1))),
        element(&[0x86], b"V_UNCOMPRESSED"),
        element(&[0xe0], &video.concat()),
    ];
    let mut tracks = element(&[0xae], &track.concat());
    if has_sound {
        let sound = [
            element(&[0xb5], &(1000.0 * RATE as f64).to_be_bytes()),
            // Left and right, each with 16 bits.
            number(&[0x9f], 2),
            number(&[0x62, 0x64], 16),
        ];
        let track = [
            number(&[0xd7], 2),
            number(&[0x73, 0xc5], 2),
            number(&[0x83], 2),
            element(&[0x86], b"A_PCM/INT/LIT"),
            element(&[0xe1], &sound.concat()),
        ];
        tracks.extend(element(&[0xae], &track.concat()));
    }
    stream.extend(element(&[0x16, 0x54, 0xae, 0x6b], &tracks));
    stream
}

/// What comes before the pixels of a frame, or before samples.
pub fn before(track: Track, milliseconds: u64, length: usize) -> Vec<u8> {
    let time = number(&[0xe7], milliseconds);
    // Of that track, at that time, and complete without others.
    let block = [0x80 | track as u8, 0, 0, 0x80];
    let length = block.len() + length;
    let mut inner = time;
    inner.push(0xa3);
    inner.extend(long(length));
    let mut start = vec![0x1f, 0x43, 0xb6, 0x75];
    start.extend(long(inner.len() + length));
    start.extend(inner);
    start.extend(block);
    start
}

fn number(kind: &[u8], number: u64) -> Vec<u8> {
    element(kind, &number.to_be_bytes())
}

fn element(kind: &[u8], inner: &[u8]) -> Vec<u8> {
    [kind, &long(inner.len()), inner].concat()
}

/// A length in the longest form, which has one bit for that and 56 for the number.
fn long(length: usize) -> [u8; 8] {
    let length = u64::try_from(length).unwrap_or(u64::MAX);
    (length & ((1 << 56) - 1) | 1 << 56).to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_stream_with_sound_has_a_second_track() {
        let size = Size {
            width: 4,
            height: 2,
        };
        let count = |has_sound, what: &[u8]| {
            let stream = start(size, 0, has_sound);
            stream
                .windows(what.len())
                .filter(|part| *part == what)
                .count()
        };
        assert_eq!(
            [
                count(false, b"V_UNCOMPRESSED"),
                count(true, b"V_UNCOMPRESSED")
            ],
            [1; 2]
        );
        assert_eq!(
            [
                count(false, b"A_PCM/INT/LIT"),
                count(true, b"A_PCM/INT/LIT")
            ],
            [0, 1]
        );
        assert_eq!(count(true, &48000_f64.to_be_bytes()), 1);
        let block = |track| before(track, 0, 0)[26 + 12];
        assert_eq!([block(Track::Video), block(Track::Sound)], [0x81, 0x82]);
    }

    #[test]
    fn lengths_include_all_that_follows() {
        let start = before(Track::Video, 1500, 6);
        let (cluster, inner) = start.split_at(12);
        assert_eq!(cluster[..4], [0x1f, 0x43, 0xb6, 0x75]);
        assert_eq!(cluster[4..], long(inner.len() + 6));
        // A time of 10 bytes with the kind and length before it, then the block.
        assert_eq!(inner[1..9], long(8));
        assert_eq!(inner[9..17], 1500_u64.to_be_bytes());
        assert_eq!(inner[17], 0xa3);
        assert_eq!(inner[18..26], long(4 + 6));
        assert_eq!(inner.len(), 30);
    }
}
