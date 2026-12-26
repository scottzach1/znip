//! Pictures, and making them from what the compositor captured.

use crate::geometry::Size;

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
        let (len, row) = format
            .len(size)
            .zip(format.row(size))
            .ok_or("the picture is empty or too large")?;
        let frame = frame.get(..len).ok_or("the picture is not complete")?;
        let pixel = usize::from(format.bytes);
        let colour = |place: usize| {
            let mut bytes = [0; 4];
            bytes[..pixel].copy_from_slice(&frame[place..place + pixel]);
            let number = u32::from_le_bytes(bytes);
            format.shifts.map(|shift| (number >> shift) as u8)
        };
        let mut rgb = Vec::with_capacity(len / pixel * 3);
        if transform == Transform::default() {
            if format.bytes == 3 && format.shifts == [0, 8, 16] {
                rgb.extend_from_slice(frame);
            } else {
                rgb.extend((0..len).step_by(pixel).flat_map(colour));
            }
            return Ok(Self { size, rgb });
        }
        let (is_swapped, from_right, from_bottom) = transform.steps();
        let (columns, rows) = (row / pixel, len / row);
        let (width, height) = if is_swapped {
            (rows, columns)
        } else {
            (columns, rows)
        };
        for y in 0..height {
            for x in 0..width {
                let (x, y) = if is_swapped { (y, x) } else { (x, y) };
                let x = if from_right { columns - 1 - x } else { x };
                let y = if from_bottom { rows - 1 - y } else { y };
                rgb.extend(colour(y * row + x * pixel));
            }
        }
        let size = if is_swapped {
            Size {
                width: size.height,
                height: size.width,
            }
        } else {
            size
        };
        Ok(Self { size, rgb })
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
}
