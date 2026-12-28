//! A short-lived, thread-local GDI selection for filling a Bevy atlas page.
use super::Ink;
use bevy::prelude::*;
use std::ptr::null_mut;
use windows_sys::Win32::Graphics::Gdi::*;

pub(super) struct Face {
    dc: HDC,
    font: HFONT,
    format: GET_GLYPH_OUTLINE_FORMAT,
}

impl Drop for Face {
    fn drop(&mut self) {
        // Destroy the private DC before deleting its selected font.
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.font);
        }
    }
}

impl Face {
    pub(super) fn new(family: &str, px: i32) -> Option<Self> {
        // Use physical ppem so mixed spans share a raster mode after scaling.
        // The tiny analysis labels need gray coverage to retain thin strokes.
        // Preserve the approved 12 px monochrome interaction labels.
        let (quality, format) = if (11..14).contains(&px) {
            (NONANTIALIASED_QUALITY, GGO_BITMAP)
        } else {
            (ANTIALIASED_QUALITY, GGO_GRAY8_BITMAP)
        };
        let name: Vec<u16> = family.encode_utf16().chain([0]).collect();
        // SAFETY: the name is terminated and all handles stay on this thread.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let font = CreateFontW(
                -px,
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                OUT_TT_PRECIS.into(),
                0,
                quality.into(),
                0,
                name.as_ptr(),
            );
            if font.is_null() {
                DeleteDC(dc);
                return None;
            }
            let face = Self { dc, font, format };
            if SelectObject(dc, font).is_null() {
                return None;
            }
            // A substituted face would give different meanings to glyph IDs.
            let mut actual = [0u16; LF_FACESIZE as usize];
            let n = GetTextFaceW(dc, actual.len() as i32, actual.as_mut_ptr());
            (n > 0 && actual.starts_with(&name)).then_some(face)
        }
    }

    pub(super) fn glyph(&self, id: u16) -> Option<Ink> {
        let one = FIXED { value: 1, fract: 0 };
        let matrix = MAT2 {
            eM11: one,
            eM22: one,
            ..default()
        };
        let mut metrics = GLYPHMETRICS::default();
        // SAFETY: first query the required size, then pass exactly that many
        // writable bytes. Both formats pad each scanline to a DWORD.
        let mut read = |len, ptr| unsafe {
            GetGlyphOutlineW(
                self.dc,
                id.into(),
                self.format | GGO_GLYPH_INDEX,
                &mut metrics,
                len,
                ptr,
                &matrix,
            )
        };
        let len = read(0, null_mut());
        if len == 0 || len == GDI_ERROR as u32 {
            return None;
        }
        let mut bytes = vec![0u8; len as usize];
        if read(len, bytes.as_mut_ptr().cast()) != len {
            return None;
        }
        let width = metrics.gmBlackBoxX;
        let height = metrics.gmBlackBoxY;
        let gray = self.format == GGO_GRAY8_BITMAP;
        let row_bytes = if gray { width } else { width.div_ceil(8) };
        let stride = row_bytes.div_ceil(4) as usize * 4;
        if stride == 0 || bytes.len() != stride * height as usize {
            return None;
        }
        let mut coverage = Vec::with_capacity(width as usize * height as usize);
        for row in bytes.chunks_exact(stride) {
            if gray {
                // GGO_GRAY8_BITMAP reports coverage in 65 steps, inclusive.
                coverage.extend(
                    row[..width as usize]
                        .iter()
                        .map(|&a| ((u16::from(a) * 255 + 32) / 64) as u8),
                );
            } else {
                coverage.extend((0..width as usize).map(|x| {
                    if row[x / 8] & (0x80 >> (x % 8)) != 0 {
                        255
                    } else {
                        0
                    }
                }));
            }
        }
        let origin = metrics.gmptGlyphOrigin;
        Some(Ink {
            width,
            height,
            coverage,
            offset: vec2(origin.x as f32, -(origin.y as f32)),
        })
    }
}
