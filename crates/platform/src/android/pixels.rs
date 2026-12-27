/// Android may pad rows for alignment. The renderer wants tightly packed RGBA.
pub(super) fn pack(pixels: &mut Vec<u8>, width: u32, height: u32, stride: usize) {
    let row = width as usize * 4;
    if stride != row {
        for y in 1..height as usize {
            pixels.copy_within(y * stride..y * stride + row, y * row);
        }
        pixels.truncate(row * height as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_between_rows_never_appears_in_a_page() {
        let rgba: Vec<u8> = (0..36).collect();
        let mut bitmap = Vec::new();
        for row in rgba.as_chunks::<12>().0 {
            bitmap.extend_from_slice(row);
            bitmap.extend_from_slice(&[255; 4]);
        }
        pack(&mut bitmap, 3, 3, 16);
        assert_eq!(bitmap, rgba);
    }
}
