//! PNG files as znip writes them, for the daemon and the editor.

use std::io::{BufRead, Seek, Write};
use znip_core::geometry::Size;
use znip_core::picture::Picture;

/// The largest picture to read again, in bytes. Enough for 8K with some room.
const MAX_PICTURE: usize = 256 << 20;

/// The size of a picture that znip wrote, without reading the rest.
pub fn size(from: impl BufRead + Seek) -> Result<Size, String> {
    let reader = png::Decoder::new(from).read_info();
    let reader = reader.map_err(|error| error.to_string())?;
    let info = reader.info();
    check(info.color_type, info.bit_depth)?;
    let (width, height) = info.size();
    Ok(Size { width, height })
}

/// Reads a picture that znip wrote. Takes a moment, so only for workers.
pub fn read(from: impl BufRead + Seek) -> Result<Picture, String> {
    let error = |error: png::DecodingError| error.to_string();
    let limits = png::Limits { bytes: MAX_PICTURE };
    let mut reader = png::Decoder::new_with_limits(from, limits)
        .read_info()
        .map_err(error)?;
    let size = reader.output_buffer_size();
    let size = size.filter(|&size| size <= MAX_PICTURE);
    let mut rgb = vec![0; size.ok_or("it is too large")?];
    let info = reader.next_frame(&mut rgb).map_err(error)?;
    check(info.color_type, info.bit_depth)?;
    let (width, height) = (info.width, info.height);
    let size = Size { width, height };
    Ok(Picture { size, rgb })
}

/// Compresses a picture. Takes a moment, so only for workers.
pub fn write(picture: &Picture, to: impl Write) -> Result<(), String> {
    let write = || {
        let mut encoder = png::Encoder::new(to, picture.size.width, picture.size.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&picture.rgb)?;
        writer.finish()
    };
    write().map_err(|error: png::EncodingError| format!("cannot write the picture: {error}"))
}

fn check(colour: png::ColorType, depth: png::BitDepth) -> Result<(), String> {
    if (colour, depth) == (png::ColorType::Rgb, png::BitDepth::Eight) {
        Ok(())
    } else {
        Err("it is not from znip".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A file with no more pixels than there are bytes.
    fn file(width: u32, height: u32, colour: png::ColorType, depth: png::BitDepth) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, width, height);
        encoder.set_color(colour);
        encoder.set_depth(depth);
        let mut writer = encoder.write_header().unwrap();
        if width < 9 {
            let row = colour.samples() * width as usize * depth as usize / 8;
            writer
                .write_image_data(&vec![7; row * height as usize])
                .unwrap();
            writer.finish().unwrap();
        } else {
            // Without any pixels, but a reader sees the size first.
            writer.write_chunk(png::chunk::IDAT, &[]).unwrap();
            drop(writer);
        }
        file
    }

    #[test]
    fn what_was_written_can_be_read() {
        let size_of = Size {
            width: 3,
            height: 2,
        };
        let rgb = (1..=18).collect();
        let picture = Picture { size: size_of, rgb };
        let mut file = Vec::new();
        write(&picture, &mut file).unwrap();
        assert_eq!(size(Cursor::new(&file)), Ok(size_of));
        assert_eq!(read(Cursor::new(&file)), Ok(picture));
        // Unfinished.
        file.truncate(file.len() / 2);
        assert!(read(Cursor::new(&file)).is_err());
        assert!(read(Cursor::new(b"")).is_err() && size(Cursor::new(b"")).is_err());
    }

    #[test]
    fn other_kinds_are_refused() {
        use png::{BitDepth, ColorType};
        let znip = file(4, 4, ColorType::Rgb, BitDepth::Eight);
        assert!(read(Cursor::new(znip)).is_ok());
        for (colour, depth) in [
            (ColorType::Rgba, BitDepth::Eight),
            (ColorType::Grayscale, BitDepth::Eight),
            (ColorType::Rgb, BitDepth::Sixteen),
        ] {
            let other = file(4, 4, colour, depth);
            let expected = "it is not from znip";
            assert_eq!(size(Cursor::new(&other)).unwrap_err(), expected);
            assert_eq!(read(Cursor::new(&other)).unwrap_err(), expected);
        }
    }

    #[test]
    fn a_huge_picture_is_refused_before_it_takes_memory() {
        use png::{BitDepth, ColorType};
        for side in [10_000, 0x7fff_ffff] {
            let huge = file(side, side, ColorType::Rgb, BitDepth::Eight);
            let error = read(Cursor::new(huge)).unwrap_err();
            // From here, or from the PNG library.
            let expected = ["it is too large", "limits are exceeded"];
            assert!(expected.contains(&error.as_str()), "{error}");
        }
    }
}
