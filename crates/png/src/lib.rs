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
