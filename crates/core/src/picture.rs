//! Decoded pixels, the one currency between the decoder, the GPU and the screen.
use crate::{Error, ErrorKind, Result, ensure};
use std::sync::Arc;

/// Straight alpha sRGB, eight bits per channel, rows top first. Cloning shares the
/// pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    width: u32,
    height: u32,
    pixels: Arc<[u8]>,
    opaque: bool,
    gray: bool,
}

impl Picture {
    /// `opaque` and `gray` are facts the decoder already knows; claiming either when it
    /// is not true gives wrong colours.
    pub fn new(
        width: u32,
        height: u32,
        pixels: impl Into<Arc<[u8]>>,
        opaque: bool,
        gray: bool,
    ) -> Result<Self> {
        let pixels = pixels.into();
        ensure!(width > 0 && height > 0, Corrupt, "empty picture");
        ensure!(
            (u64::from(width) * u64::from(height)).checked_mul(4) == Some(pixels.len() as u64),
            Internal,
            "{width}×{height} does not match {} bytes",
            pixels.len()
        );
        Ok(Self {
            width,
            height,
            pixels,
            opaque,
            gray,
        })
    }
    /// Like [`Picture::new`], finding out by looking at every pixel.
    pub fn inspect(width: u32, height: u32, pixels: impl Into<Arc<[u8]>>) -> Result<Self> {
        let pixels = pixels.into();
        let quads = pixels.as_chunks::<4>().0;
        let opaque = Self::all_opaque(&pixels);
        let gray = quads.iter().all(|p| p[0] == p[1] && p[1] == p[2]);
        Self::new(width, height, pixels, opaque, gray)
    }
    pub fn solid(width: u32, height: u32, color: [u8; 4]) -> Result<Self> {
        let count = usize::try_from(u64::from(width) * u64::from(height))
            .map_err(|e| Error::from_cause(ErrorKind::Invalid, e))?;
        ensure!(
            count <= isize::MAX as usize / 4,
            Invalid,
            "picture too large"
        );
        let [r, g, b, a] = color;
        Self::new(
            width,
            height,
            color.repeat(count),
            a == 255,
            r == g && g == b,
        )
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
    pub fn bytes(&self) -> u64 {
        self.pixels.len() as u64
    }
    /// Check RGBA in blocks so the compiler can combine whole words in parallel,
    /// without scanning an entire transparent page once a clear pixel is found.
    pub fn all_opaque(pixels: &[u8]) -> bool {
        pixels.as_chunks::<4>().0.chunks(1024).all(|block| {
            let rgba = block
                .iter()
                .fold(u32::MAX, |a, p| a & u32::from_ne_bytes(*p));
            rgba.to_ne_bytes()[3] == 255
        })
    }

    /// Every pixel has full alpha.
    pub fn is_opaque(&self) -> bool {
        self.opaque
    }
    /// Every pixel has equal red, green and blue.
    pub fn is_gray(&self) -> bool {
        self.gray
    }
    pub fn pixels(&self) -> &Arc<[u8]> {
        &self.pixels
    }
    pub fn into_pixels(self) -> Arc<[u8]> {
        self.pixels
    }
    pub fn quads(&self) -> &[[u8; 4]] {
        self.pixels.as_chunks::<4>().0
    }
    pub fn row(&self, y: u32) -> &[u8] {
        let stride = self.width as usize * 4;
        let from = y as usize * stride;
        &self.pixels[from..from + stride]
    }
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        self.quads()[y as usize * self.width as usize + x as usize]
    }
    /// A copy of a rectangle, clipped to the picture.
    pub fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> Result<Self> {
        let x = x.min(self.width);
        let y = y.min(self.height);
        let width = width.min(self.width - x);
        let height = height.min(self.height - y);
        if (x, y, width, height) == (0, 0, self.width, self.height) {
            return Ok(self.clone());
        }
        if width == self.width {
            let stride = width as usize * 4;
            let rows = &self.pixels[y as usize * stride..(y + height) as usize * stride];
            return Self::new(width, height, rows, self.opaque, self.gray);
        }
        let mut out = Vec::with_capacity(width as usize * height as usize * 4);
        for row in y..y + height {
            let line = self.row(row);
            out.extend_from_slice(&line[x as usize * 4..(x + width) as usize * 4]);
        }
        Self::new(width, height, out, self.opaque, self.gray)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translucent_pixels_at_block_boundaries_are_not_missed() {
        let mut pixels = vec![[0, 0, 0, 255]; 2051];
        assert!(Picture::all_opaque(pixels.as_flattened()));
        for index in [0, 1023, 1024, 2050] {
            pixels[index][3] = 254;
            assert!(!Picture::all_opaque(pixels.as_flattened()));
            pixels[index][3] = 255;
        }
    }

    #[test]
    fn crops_and_facts() {
        let raw: Vec<u8> = (0..4 * 3 * 4)
            .map(|n| if n % 4 == 3 { 255 } else { n })
            .collect();
        let p = Picture::inspect(4, 3, raw).unwrap();
        assert!(p.is_opaque() && !p.is_gray());
        let c = p.crop(1, 1, 2, 9).unwrap();
        assert_eq!(c.size(), (2, 2));
        assert_eq!(c.pixel(0, 0), p.pixel(1, 1));
        assert_eq!(c.pixel(1, 1), p.pixel(2, 2));
        assert!(p.crop(4, 0, 1, 1).is_err());
        let band = p.crop(0, 1, u32::MAX, u32::MAX).unwrap();
        assert_eq!(band.size(), (4, 2));
        assert_eq!(band.pixels().as_ref(), &p.pixels()[16..]);
        assert!(p.crop(0, 3, 4, 1).is_err());
        assert!(Picture::new(1 << 31, 1 << 31, Vec::new(), true, false).is_err());
        assert!(Picture::solid(u32::MAX, u32::MAX, [0; 4]).is_err());
        assert!(Picture::new(2, 2, vec![0; 15], true, true).is_err());
        assert!(Picture::solid(3, 3, [7, 7, 7, 9]).unwrap().is_gray());
    }
}
