//! Lowercase hexadecimal helpers shared by the codecs.

use crate::error::{Error, Result};

/// Lowercase hexadecimal digits.
pub const DIGITS: &[u8; 16] = b"0123456789abcdef";

/// Value of a lowercase hexadecimal digit; uppercase is rejected.
#[inline]
pub const fn lower_digit_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

/// Value of a hexadecimal digit of either case.
#[inline]
pub const fn any_digit_value(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => lower_digit_value(c),
    }
}

/// Complement a lowercase hex digit (`d -> f - d`). Input must be valid.
#[inline]
pub const fn complement_digit(c: u8) -> u8 {
    match lower_digit_value(c) {
        Some(v) => DIGITS[(15 - v) as usize],
        None => c,
    }
}

/// Render bytes as lowercase hexadecimal into `out` (at least twice as long),
/// returning the digit count.
pub fn encode_into(bytes: &[u8], out: &mut [u8]) -> usize {
    let mut i = 0;
    while i < bytes.len() {
        out[2 * i] = DIGITS[(bytes[i] >> 4) as usize];
        out[2 * i + 1] = DIGITS[(bytes[i] & 15) as usize];
        i += 1;
    }
    2 * bytes.len()
}

/// Render bytes as lowercase hexadecimal, two digits per byte.
pub fn encode(bytes: &[u8]) -> String {
    let mut out = vec![0; bytes.len() * 2];
    encode_into(bytes, &mut out);
    out.into_iter().map(char::from).collect()
}

/// Parse lowercase hexadecimal (even length) into `out` (at least half as
/// long), returning the byte count.
pub fn decode_lower_into(t: &[u8], out: &mut [u8]) -> Result<usize> {
    if t.len() % 2 != 0 {
        return Err(Error::LengthMismatch);
    }
    let n = t.len() / 2;
    let mut i = 0;
    while i < n {
        let hi = lower_digit_value(t[2 * i]).ok_or(Error::BadDigit)?;
        let lo = lower_digit_value(t[2 * i + 1]).ok_or(Error::BadDigit)?;
        out[i] = hi << 4 | lo;
        i += 1;
    }
    Ok(n)
}

/// Parse lowercase hexadecimal (even length) into bytes.
pub fn decode_lower(text: &str) -> Result<Vec<u8>> {
    let mut out = vec![0; text.len() / 2];
    decode_lower_into(text.as_bytes(), &mut out)?;
    Ok(out)
}

/// Write the minimal lowercase hex digits of `v` into `out`, returning the
/// digit count (zero is `"0"`). `out` must hold at least 32 bytes.
pub fn write_u128(v: u128, out: &mut [u8]) -> usize {
    let n = if v == 0 { 1 } else { (128 - v.leading_zeros() as usize).div_ceil(4) };
    let mut i = 0;
    while i < n {
        let shift = 4 * (n - 1 - i);
        out[i] = DIGITS[((v >> shift) & 15) as usize];
        i += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        assert_eq!(encode(&[0, 1, 0xab, 0xff]), "0001abff");
        assert_eq!(decode_lower("0001abff").unwrap(), vec![0, 1, 0xab, 0xff]);
        assert_eq!(decode_lower("0A"), Err(Error::BadDigit));
        assert_eq!(decode_lower("abc"), Err(Error::LengthMismatch));
    }

    #[test]
    fn u128_digits() {
        let mut b = [0u8; 32];
        let n = write_u128(0, &mut b);
        assert_eq!(&b[..n], b"0");
        let n = write_u128(0x10, &mut b);
        assert_eq!(&b[..n], b"10");
        let n = write_u128(u128::MAX, &mut b);
        assert_eq!(&b[..n], &[b'f'; 32]);
    }
}
