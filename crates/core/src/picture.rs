//! Pictures, and making them from what the compositor captured.

use crate::geometry::{Rect, Size};

/// Always the right way up, with a byte each for red, green and blue, and nothing
/// between the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub size: Size,
    pub rgb: Vec<u8>,
}

/// How a compositor writes a pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub bytes: u8,
    /// How far red, green and blue are from the end of the pixel, when its bytes are
    /// read as one little-endian number. In bits, and for the upper 8 of each colour.
    shifts: [u8; 3],
}

impl Format {
    /// Finds a format by its code in `wl_shm`. Transparency is ignored, because wlroots
    /// captures on an opaque background.
    pub fn from_code(code: u32) -> Option<Self> {
        let (bytes, shifts) = match &code.to_le_bytes() {
            // These two have codes of their own.
            [0 | 1, 0, 0, 0] | b"AR24" | b"XR24" => (4, [16, 8, 0]),
            b"AB24" | b"XB24" => (4, [0, 8, 16]),
            // With 10 bits for each colour.
            b"AR30" | b"XR30" => (4, [22, 12, 2]),
            b"AB30" | b"XB30" => (4, [2, 12, 22]),
            b"RG24" => (3, [16, 8, 0]),
            b"BG24" => (3, [0, 8, 16]),
            _ => return None,
        };
        Some(Self { bytes, shifts })
    }

    /// The bytes of a row. Without any padding, because wlroots refuses rows that are not
    /// a multiple of the pixel, and needs exactly this to read them all at once.
    pub fn row(self, size: Size) -> Option<usize> {
        usize::try_from(size.width)
            .ok()?
            .checked_mul(self.bytes.into())
    }

    /// The bytes of a frame, or nothing if it is empty or too large for Wayland.
    pub fn len(self, size: Size) -> Option<usize> {
        let len = self
            .row(size)?
            .checked_mul(usize::try_from(size.height).ok()?)?;
        (len > 0 && i32::try_from(len).is_ok()).then_some(len)
    }
}

/// How the compositor turned a frame, as in `wl_output.transform`: counter-clockwise
/// by quarter turns, after a flip around the vertical axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transform {
    turns: u32,
    is_flipped: bool,
}

impl Transform {
    pub fn from_code(code: u32) -> Option<Self> {
        (code < 8).then_some(Self {
            turns: code % 4,
            is_flipped: code >= 4,
        })
    }

    /// The size of a frame the right way up.
    pub fn upright(self, Size { width, height }: Size) -> Size {
        if self.turns % 2 == 1 {
            Size {
                width: height,
                height: width,
            }
        } else {
            Size { width, height }
        }
    }

    /// Whether rows and columns are swapped, and whether to count the columns and the
    /// rows of the frame from their end.
    fn steps(self) -> (bool, bool, bool) {
        match (self.turns, self.is_flipped) {
            (0, false) => (false, false, false),
            (1, false) => (true, false, true),
            (2, false) => (false, true, true),
            (_, false) => (true, true, false),
            (0, true) => (false, true, false),
            (1, true) => (true, false, false),
            (2, true) => (false, false, true),
            (_, true) => (true, true, true),
        }
    }
}

impl Picture {
    /// Reads a frame that was captured with [`Format::row`] bytes for each row.
    pub fn read(
        frame: &[u8],
        size: Size,
        format: Format,
        transform: Transform,
    ) -> Result<Self, String> {
        let whole = transform.upright(size).rect();
        Self::read_part(frame, size, format, transform, whole)
    }

    /// Reads a part of such a frame, or as much of it as there is. The part is where it is
    /// the right way up.
    pub fn read_part(
        frame: &[u8],
        size: Size,
        format: Format,
        transform: Transform,
        part: Rect,
    ) -> Result<Self, String> {
        let (len, row) = format
            .len(size)
            .zip(format.row(size))
            .ok_or("the picture is empty or too large")?;
        let frame = frame.get(..len).ok_or("the picture is not complete")?;
        let pixel = usize::from(format.bytes);
        let colour = |bytes: &[u8]| {
            let mut number = [0; 4];
            number[..pixel].copy_from_slice(bytes);
            let number = u32::from_le_bytes(number);
            format.shifts.map(|shift| (number >> shift) as u8)
        };
        let part = part.intersection(transform.upright(size).rect());
        let number = |number: i32| usize::try_from(number).unwrap_or(0);
        let (left, top) = (number(part.x), number(part.y));
        let (width, height) = (number(part.width), number(part.height));
        let mut rgb = Vec::with_capacity(width * height * 3);
        if transform == Transform::default() {
            let rows = frame.chunks_exact(row).skip(top).take(height);
            for row in rows {
                let row = &row[left * pixel..(left + width) * pixel];
                if format.bytes == 3 && format.shifts == [0, 8, 16] {
                    rgb.extend_from_slice(row);
                } else {
                    rgb.extend(row.chunks_exact(pixel).flat_map(colour));
                }
            }
        } else {
            let (is_swapped, from_right, from_bottom) = transform.steps();
            let (columns, rows) = (row / pixel, len / row);
            for y in top..top + height {
                for x in left..left + width {
                    let (x, y) = if is_swapped { (y, x) } else { (x, y) };
                    let x = if from_right { columns - 1 - x } else { x };
                    let y = if from_bottom { rows - 1 - y } else { y };
                    let place = y * row + x * pixel;
                    rgb.extend(colour(&frame[place..place + pixel]));
                }
            }
        }
        let size = Size {
            width: part.width.unsigned_abs(),
            height: part.height.unsigned_abs(),
        };
        Ok(Self { size, rgb })
    }

    /// Cuts out a part, or as much of it as there is.
    pub fn crop(&self, part: Rect) -> Self {
        let part = part.intersection(self.size.rect());
        let number = |number: i32| usize::try_from(number).unwrap_or(0);
        let row = self.size.width as usize * 3;
        let (from, len) = (number(part.x) * 3, number(part.width) * 3);
        let rows = self.rgb.chunks_exact(row.max(1));
        let rows = rows.skip(number(part.y)).take(number(part.height));
        Self {
            size: Size {
                width: part.width.unsigned_abs(),
                height: part.height.unsigned_abs(),
            },
            rgb: rows
                .flat_map(|row| row.get(from..from + len).unwrap_or_default())
                .copied()
                .collect(),
        }
    }

    /// Scales down to `size`, where each pixel is the average of those it stands for.
    /// Sides that are not smaller stay as they are.
    pub fn shrink(&self, size: Size) -> Self {
        if self.rgb.is_empty() {
            return self.clone();
        }
        let sides = |from: u32, to: u32| (from as usize, to.clamp(1, from.max(1)) as usize);
        let (from_width, width) = sides(self.size.width, size.width);
        let (from_height, height) = sides(self.size.height, size.height);
        let mut rgb = Vec::with_capacity(width * height * 3);
        let mut sums = vec![[0_u32; 3]; width];
        for y in 0..height {
            sums.fill([0; 3]);
            let rows = y * from_height / height..(y + 1) * from_height / height;
            let count = rows.len();
            for row in self
                .rgb
                .chunks_exact(from_width * 3)
                .take(rows.end)
                .skip(rows.start)
            {
                for (x, sum) in sums.iter_mut().enumerate() {
                    let columns = x * from_width / width..(x + 1) * from_width / width;
                    for pixel in row[columns.start * 3..columns.end * 3].as_chunks::<3>().0 {
                        for (sum, &colour) in sum.iter_mut().zip(pixel) {
                            *sum += u32::from(colour);
                        }
                    }
                }
            }
            for (x, sum) in sums.iter().enumerate() {
                let columns = (x + 1) * from_width / width - x * from_width / width;
                let count = (count * columns) as u32;
                rgb.extend(sum.map(|sum| (sum / count.max(1)) as u8));
            }
        }
        let size = Size {
            width: width as u32,
            height: height as u32,
        };
        Self { size, rgb }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(code: &[u8; 4]) -> Format {
        Format::from_code(u32::from_le_bytes(*code)).unwrap()
    }

    fn size(width: u32, height: u32) -> Size {
        Size { width, height }
    }

    #[test]
    fn what_is_outside_of_a_picture_is_empty() {
        let rgb = vec![7; 4 * 3 * 3];
        let picture = Picture {
            size: size(4, 3),
            rgb,
        };
        let part = |x, y, width, height| {
            let rect = Rect {
                x,
                y,
                width,
                height,
            };
            picture.crop(rect)
        };
        for part in [
            part(9, 0, 2, 2),
            part(0, 9, 2, 2),
            part(i32::MAX, 1, 9, 9),
            part(1, 1, 0, 2),
        ] {
            assert!(part.rgb.is_empty());
            assert!(part.shrink(size(2, 2)).rgb.is_empty());
        }
        assert_eq!(part(-1, -1, 3, 3).size, size(2, 2));
    }

    #[test]
    fn every_format_gives_the_same_colours() {
        let expected = [200, 100, 50, 0, 1, 255];
        for (code, frame) in [
            (b"BG24", &[200, 100, 50, 0, 1, 255][..]),
            (b"RG24", &[50, 100, 200, 255, 1, 0]),
            (b"XR24", &[50, 100, 200, 9, 255, 1, 0, 9]),
            (&[0, 0, 0, 0], &[50, 100, 200, 9, 255, 1, 0, 9]),
            (&[1, 0, 0, 0], &[50, 100, 200, 9, 255, 1, 0, 9]),
            (b"AR24", &[50, 100, 200, 9, 255, 1, 0, 9]),
            (b"AB24", &[200, 100, 50, 9, 0, 1, 255, 9]),
            (b"XB24", &[200, 100, 50, 9, 0, 1, 255, 9]),
        ] {
            let picture = Picture::read(frame, size(2, 1), format(code), Transform::default());
            assert_eq!(picture.unwrap().rgb, expected, "{code:?}");
        }
        // 10 bits each, of which the upper 8 count.
        let number = (200 << 22) | (100 << 12) | (50 << 2) | (3 << 30) | 1_u32;
        let read = |code, number: u32| {
            let frame = number.to_le_bytes();
            let picture = Picture::read(&frame, size(1, 1), format(code), Transform::default());
            picture.unwrap().rgb
        };
        for code in [b"XR30", b"AR30"] {
            assert_eq!(read(code, number), [200, 100, 50]);
        }
        for code in [b"XB30", b"AB30"] {
            assert_eq!(read(code, number), [50, 100, 200]);
        }
        assert_eq!(Format::from_code(u32::from_le_bytes(*b"NV12")), None);
    }

    #[test]
    fn a_part_can_be_cut_out() {
        let rgb: Vec<_> = (0..5 * 4 * 3).collect();
        let picture = Picture {
            size: size(5, 4),
            rgb,
        };
        let crop = |x, y, width, height| {
            picture.crop(Rect {
                x,
                y,
                width,
                height,
            })
        };
        let part = crop(3, 1, 2, 2);
        assert_eq!(part.size, size(2, 2));
        assert_eq!(part.rgb, [24, 25, 26, 27, 28, 29, 39, 40, 41, 42, 43, 44]);
        assert_eq!(crop(0, 0, 5, 4), picture);
        assert_eq!(crop(-3, -3, 99, 99), picture);
        assert_eq!(crop(4, 3, 9, 9).rgb, [57, 58, 59]);
        assert!(crop(5, 0, 1, 1).rgb.is_empty());
    }

    #[test]
    fn rows_have_no_padding() {
        let bg24 = format(b"BG24");
        for width in 1..=5120 {
            assert_eq!(bg24.row(size(width, 9)), Some(width as usize * 3));
        }
        assert_eq!(bg24.len(size(5120, 1440)), Some(22_118_400));
    }

    #[test]
    fn odd_sizes_are_errors() {
        let xr24 = format(b"XR24");
        for (width, height) in [(0, 5), (5, 0), (u32::MAX, u32::MAX), (1 << 15, 1 << 15)] {
            assert_eq!(xr24.len(size(width, height)), None);
            let picture = Picture::read(&[0; 64], size(width, height), xr24, Transform::default());
            assert!(picture.is_err());
        }
        // One byte is missing.
        assert!(Picture::read(&[0; 15], size(2, 2), xr24, Transform::default()).is_err());
    }

    #[test]
    fn turned_frames_are_turned_back() {
        // Upright: 1 2 3
        //          4 5 6
        // As it is after each transform, in the order of wl_output.transform.
        let frames = [
            (3, [1, 2, 3, 4, 5, 6]),
            (2, [3, 6, 2, 5, 1, 4]),
            (3, [6, 5, 4, 3, 2, 1]),
            (2, [4, 1, 5, 2, 6, 3]),
            (3, [3, 2, 1, 6, 5, 4]),
            (2, [1, 4, 2, 5, 3, 6]),
            (3, [4, 5, 6, 1, 2, 3]),
            (2, [6, 3, 5, 2, 4, 1]),
        ];
        for (code, (width, pixels)) in (0..).zip(frames) {
            let frame: Vec<u8> = pixels.iter().flat_map(|&p| [p, 0, 0]).collect();
            let transform = Transform::from_code(code).unwrap();
            let size_then = size(width, 6 / width);
            let picture = Picture::read(&frame, size_then, format(b"BG24"), transform).unwrap();
            assert_eq!(picture.size, size(3, 2), "{code}");
            let reds: Vec<u8> = picture.rgb.iter().step_by(3).copied().collect();
            assert_eq!(reds, [1, 2, 3, 4, 5, 6], "{code}");
        }
        assert_eq!(Transform::from_code(8), None);
    }

    #[test]
    fn shrinking_averages() {
        let grey = |levels: &[u8]| levels.iter().flat_map(|&l| [l; 3]).collect::<Vec<_>>();
        let picture = Picture {
            size: size(4, 2),
            rgb: grey(&[0, 10, 100, 200, 20, 30, 100, 200]),
        };
        let small = picture.shrink(size(2, 1));
        assert_eq!((small.size, small.rgb), (size(2, 1), grey(&[15, 150])));
        assert_eq!(picture.shrink(size(9, 9)), picture);
        // Sizes that do not divide use every pixel once, and never none.
        let white = Picture {
            size: size(101, 37),
            rgb: vec![255; 101 * 37 * 3],
        };
        for (width, height) in [(100, 36), (7, 5), (1, 1), (101, 1)] {
            let small = white.shrink(size(width, height));
            assert_eq!(small.size, size(width, height));
            assert!(small.rgb.iter().all(|&colour| colour == 255));
        }
    }
}
