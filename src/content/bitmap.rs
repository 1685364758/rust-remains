//! RBM1 is lossless RGBA. RJM1 keeps source JPEG bytes and a lossless mask.
//! Both start with magic, width and height (little-endian
//! u32). RBM1 contains one Zstd frame of four planes in R-G, G, B-G, A order.
use std::io::{Error, ErrorKind::InvalidData, Result};

const MAGIC: &[u8; 4] = b"RBM1";
const MAX_BYTES: usize = 256 * 1024 * 1024;

fn byte_len(width: u32, height: u32) -> Result<usize> {
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|n| (1..=MAX_BYTES).contains(n))
        .ok_or_else(|| Error::new(InvalidData, "invalid bitmap dimensions"))
}

pub fn encode(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let len = byte_len(width, height)?;
    if rgba.len() != len {
        return Err(Error::new(InvalidData, "wrong RGBA length"));
    }
    let mut planes = vec![0u8; len];
    let n = len / 4;
    for (i, &[r, g, b, a]) in rgba.as_chunks::<4>().0.iter().enumerate() {
        planes[i] = r.wrapping_sub(g);
        planes[n + i] = g;
        planes[2 * n + i] = b.wrapping_sub(g);
        planes[3 * n + i] = a;
    }
    // Work upwards to leave the predictor intact. Keep each first row verbatim.
    for plane in planes.chunks_exact_mut(n) {
        let mut rows = plane.rchunks_exact_mut(width as usize);
        let mut row = rows.next().unwrap();
        for above in rows {
            for (dst, &src) in row.iter_mut().zip(above.iter()) {
                *dst = dst.wrapping_sub(src);
            }
            row = above;
        }
    }
    let frame = zstd::bulk::compress(&planes, 9)?;
    let mut out = Vec::with_capacity(12 + frame.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&frame);
    Ok(out)
}

const JPEG: &[u8; 4] = b"RJM1";

/// Preserve the source DCT stream. Only alpha is re-packed, losslessly.
pub fn encode_jpeg(width: u32, height: u32, jpeg: &[u8], rgba: &[u8]) -> Result<Vec<u8>> {
    if byte_len(width, height)? != rgba.len() || jpeg.len() > MAX_BYTES {
        return Err(Error::new(InvalidData, "invalid JPEG sheet size"));
    }
    let alpha: Vec<_> = rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    let mut out = Vec::with_capacity(16 + jpeg.len());
    out.extend_from_slice(JPEG);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&(jpeg.len() as u32).to_le_bytes());
    out.extend_from_slice(jpeg);
    out.extend(zstd::bulk::compress(&alpha, 9)?);
    Ok(out)
}

fn decode_jpeg(bytes: &[u8], w: u32, h: u32, len: usize) -> Result<Vec<u8>> {
    use zune_jpeg::{
        JpegDecoder,
        zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
    };
    let invalid = || Error::new(InvalidData, "invalid JPEG sheet");
    let (size, body) = bytes.split_first_chunk::<4>().ok_or_else(invalid)?;
    let (jpeg, mask) = body
        .split_at_checked(u32::from_le_bytes(*size) as usize)
        .ok_or_else(invalid)?;
    let options = DecoderOptions::default()
        .set_max_width(w as usize)
        .set_max_height(h as usize)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    decoder.decode_headers().map_err(|_| invalid())?;
    let info = decoder.info().ok_or_else(invalid)?;
    if u32::from(info.width) != w || u32::from(info.height) != h {
        return Err(invalid());
    }
    let mut pixels = decoder.decode().map_err(|_| invalid())?;
    let alpha = zstd::bulk::decompress(mask, len / 4)?;
    if pixels.len() != len || alpha.len() != len / 4 {
        return Err(invalid());
    }
    for (p, a) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(alpha) {
        p[3] = a;
        super::terrain::alpha::straight(p);
    }
    Ok(pixels)
}

pub fn decode(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    if bytes.len() < 12 || !(bytes.starts_with(MAGIC) || bytes.starts_with(JPEG)) {
        return Err(Error::new(InvalidData, "invalid bitmap header"));
    }
    let width = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let height = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    let len = byte_len(width, height)?;
    if bytes.starts_with(JPEG) {
        return Ok((
            width,
            height,
            decode_jpeg(&bytes[12..], width, height, len)?,
        ));
    }
    let mut planes = zstd::bulk::decompress(&bytes[12..], len)?;
    if planes.len() != len {
        return Err(Error::new(InvalidData, "incomplete bitmap"));
    }
    let n = len / 4;
    // Vertical prediction leaves every byte within a row independent.
    for plane in planes.chunks_exact_mut(n) {
        let mut rows = plane.chunks_exact_mut(width as usize);
        let mut above = rows.next().unwrap();
        for row in rows {
            for (dst, &src) in row.iter_mut().zip(above.iter()) {
                *dst = dst.wrapping_add(src);
            }
            above = row;
        }
    }
    let (r, rest) = planes.split_at(n);
    let (g, rest) = rest.split_at(n);
    let (b, a) = rest.split_at(n);
    // Collect whole pixels so LLVM can interleave channels in SIMD lanes.
    let rgba = (0..n)
        .map(|i| [r[i].wrapping_add(g[i]), g[i], b[i].wrapping_add(g[i]), a[i]])
        .collect::<Vec<_>>()
        .into_flattened();
    Ok((width, height, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_every_channel_and_checks_size() {
        let rgba: Vec<u8> = (0..17 * 7 * 4).map(|i| (i * 73) as u8).collect();
        let mut blob = encode(17, 7, &rgba).unwrap();
        assert_eq!(decode(&blob).unwrap(), (17, 7, rgba));
        assert!(decode(&blob[..blob.len() - 1]).is_err());
        blob[8..12].copy_from_slice(&8u32.to_le_bytes());
        assert!(decode(&blob).is_err());
        let broken = encode_jpeg(1, 1, &[1, 2, 3], &[0; 4]).unwrap();
        for n in 0..=broken.len() {
            assert!(decode(&broken[..n]).is_err());
        }
        assert!(encode(0, 1, &[]).is_err());
        assert!(encode(u32::MAX, u32::MAX, &[]).is_err());
    }
}
