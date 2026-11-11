//! Safe decoding helpers for raw driver buffers.
//!
//! Every reader takes a byte slice and an offset and returns `None` instead of
//! panicking when the field does not fit, so a short or truncated buffer turns
//! into a missing value.

/// Returns `N` bytes starting at `offset`, or `None` if they do not all fit.
fn bytes_at<const N: usize>(buf: &[u8], offset: usize) -> Option<[u8; N]> {
    let end = offset.checked_add(N)?;
    buf.get(offset..end)?.try_into().ok()
}

/// Reads a little-endian `u16` at `offset`, or `None` if out of range.
pub fn read_u16_le(buf: &[u8], offset: usize) -> Option<u16> {
    bytes_at(buf, offset).map(u16::from_le_bytes)
}

/// Reads a little-endian `u32` at `offset`, or `None` if out of range.
pub fn read_u32_le(buf: &[u8], offset: usize) -> Option<u32> {
    bytes_at(buf, offset).map(u32::from_le_bytes)
}

/// Reads a little-endian `i32` at `offset`, or `None` if out of range.
pub fn read_i32_le(buf: &[u8], offset: usize) -> Option<i32> {
    bytes_at(buf, offset).map(i32::from_le_bytes)
}

/// Reads a little-endian `u64` at `offset`, or `None` if out of range.
pub fn read_u64_le(buf: &[u8], offset: usize) -> Option<u64> {
    bytes_at(buf, offset).map(u64::from_le_bytes)
}

/// Converts a signed Q8.8 fixed-point temperature (degrees C, 8 fractional
/// bits) to milli-degrees C, rounding to nearest with halves away from zero.
/// Results outside the `i32` range saturate.
pub fn q8_8_to_mc(raw: i32) -> i32 {
    let scaled = i64::from(raw) * 1000;
    let rounded = if scaled >= 0 { scaled + 128 } else { scaled - 128 } / 256;
    // Very large raw values (far beyond any real temperature) saturate.
    i32::try_from(rounded).unwrap_or(if rounded < 0 { i32::MIN } else { i32::MAX })
}

/// Iterator over the indices of the set bits of a mask, lowest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetBits {
    remaining: u64,
}

/// Returns an iterator over the indices (0..=63) of the set bits of `mask`.
pub fn set_bits(mask: u64) -> SetBits {
    SetBits { remaining: mask }
}

impl Iterator for SetBits {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        if self.remaining == 0 {
            return None;
        }
        let index = self.remaining.trailing_zeros();
        // Clears the lowest set bit.
        self.remaining &= self.remaining - 1;
        Some(index)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.remaining.count_ones() as usize;
        (n, Some(n))
    }
}

impl ExactSizeIterator for SetBits {}

#[cfg(test)]
mod tests {
    use super::*;

    const BUF: [u8; 9] = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0xFF];

    #[test]
    fn reads_little_endian_values() {
        assert_eq!(read_u16_le(&BUF, 0), Some(0x0201));
        assert_eq!(read_u16_le(&BUF, 7), Some(0xFF08));
        assert_eq!(read_u32_le(&BUF, 1), Some(0x0504_0302));
        assert_eq!(read_u64_le(&BUF, 0), Some(0x0807_0605_0403_0201));
        assert_eq!(read_i32_le(&[0xFE, 0xFF, 0xFF, 0xFF], 0), Some(-2));
    }

    #[test]
    fn out_of_range_is_none() {
        assert_eq!(read_u16_le(&BUF, 8), None);
        assert_eq!(read_u32_le(&BUF, 6), None);
        assert_eq!(read_i32_le(&BUF, 9), None);
        assert_eq!(read_u64_le(&BUF, 2), None);
        assert_eq!(read_u32_le(&[], 0), None);
        assert_eq!(read_u16_le(&BUF, usize::MAX), None);
        assert_eq!(read_u64_le(&BUF, usize::MAX - 3), None);
    }

    #[test]
    fn q8_8_converts_to_milli_degrees() {
        assert_eq!(q8_8_to_mc(0), 0);
        assert_eq!(q8_8_to_mc(256), 1_000);
        assert_eq!(q8_8_to_mc(0x4B80), 75_500);
        assert_eq!(q8_8_to_mc(-128), -500);
        assert_eq!(q8_8_to_mc(1), 4); // 3.90625 rounds to 4
        assert_eq!(q8_8_to_mc(-1), -4);
        assert_eq!(q8_8_to_mc(i32::MAX), i32::MAX);
        assert_eq!(q8_8_to_mc(i32::MIN), i32::MIN);
    }

    #[test]
    fn set_bits_yields_indices_lowest_first() {
        assert_eq!(set_bits(0).next(), None);
        assert_eq!(set_bits(0b1010_0001).collect::<Vec<_>>(), vec![0, 5, 7]);
        assert_eq!(set_bits(1 << 63).collect::<Vec<_>>(), vec![63]);
        assert_eq!(set_bits(u64::MAX).len(), 64);
        assert_eq!(set_bits(u64::MAX).last(), Some(63));
    }
}
