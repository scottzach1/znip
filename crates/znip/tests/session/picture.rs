//! Pictures, and the colours that the test's window has in its quarters.

use std::fs;
use std::io::Cursor;
use std::os::unix::fs::PermissionsExt;

pub const RED: [u8; 3] = [255, 0, 0];
pub const GREEN: [u8; 3] = [0, 255, 0];
pub const BLUE: [u8; 3] = [0, 0, 255];
pub const WHITE: [u8; 3] = [255; 3];
pub const BLACK: [u8; 3] = [0; 3];

/// Whether it is the red part of the window, around what is being selected.
pub fn is_dark([red, green, blue]: [u8; 3]) -> bool {
    (120..200).contains(&red) && green == 0 && blue == 0
}

pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// Reads the file that a command says it has saved.
pub fn read(output: &str) -> Picture {
    let path = output.trim_end();
    let mode = fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    decode(&fs::read(path).unwrap())
}

pub fn decode(file: &[u8]) -> Picture {
    let mut reader = png::Decoder::new(Cursor::new(file)).read_info().unwrap();
    let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgb).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    Picture {
        width: info.width as usize,
        height: info.height as usize,
        rgb,
    }
}

impl Picture {
    /// The colour of a pixel.
    pub fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let place = (y * self.width + x) * 3;
        self.rgb[place..place + 3].try_into().unwrap()
    }

    /// Whether `part` is what this one has at a place.
    pub fn has_part(&self, part: &Picture, x: usize, y: usize) -> bool {
        let len = part.width * 3;
        (0..part.height).all(|row| {
            let from = ((y + row) * self.width + x) * 3;
            self.rgb[from..from + len] == part.rgb[row * len..(row + 1) * len]
        })
    }

    /// Checks every pixel for the four quarters of the test's window, which is at `x`
    /// and `y` with this size.
    pub fn has_window(&self, x: usize, y: usize, width: usize, height: usize) {
        assert!(x + width <= self.width && y + height <= self.height);
        for row in 0..height {
            for column in 0..width {
                let expected = match (column >= width / 2, row >= height / 2) {
                    (false, false) => RED,
                    (true, false) => GREEN,
                    (false, true) => BLUE,
                    (true, true) => WHITE,
                };
                let found = self.at(x + column, y + row);
                assert_eq!(found, expected, "at {column}, {row}");
            }
        }
    }
}
