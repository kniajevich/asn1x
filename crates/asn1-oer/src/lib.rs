#![no_std]

//! Zero-dependency, `#![no_std]` ITU-T X.696 (OER / COER) codec primitives.

use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OerError {
    BufferTooSmall,
    UnexpectedEof,
    InvalidConstraint,
    ValueOutOfRange,
    NonCanonicalEncoding,
    InvalidTag,
    UnsupportedLength,
}

impl fmt::Display for OerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::BufferTooSmall => "output buffer too small",
            Self::UnexpectedEof => "unexpected end of input",
            Self::InvalidConstraint => "invalid constraint (lb > ub)",
            Self::ValueOutOfRange => "value out of range",
            Self::NonCanonicalEncoding => "non-canonical OER encoding",
            Self::InvalidTag => "invalid OER CHOICE tag",
            Self::UnsupportedLength => "unsupported OER length determinant",
        };
        f.write_str(msg)
    }
}

#[inline]
fn minimal_unsigned_be(val: u128) -> ([u8; 16], usize) {
    let bytes = val.to_be_bytes();
    let mut start = 0;
    while start < 15 && bytes[start] == 0 {
        start += 1;
    }
    (bytes, start)
}

#[inline]
fn minimal_signed_be(val: i128) -> ([u8; 16], usize) {
    let bytes = val.to_be_bytes();
    let mut start = 0;
    while start < 15 {
        let cur = bytes[start];
        let nm = bytes[start + 1] & 0x80;
        if (cur == 0x00 && nm == 0) || (cur == 0xFF && nm != 0) {
            start += 1;
        } else {
            break;
        }
    }
    (bytes, start)
}

#[inline]
fn fixed_int_width(lb: i128, ub: i128) -> Option<(usize, bool)> {
    if lb >= 0 {
        let u = ub as u128;
        if u <= 0xFF { Some((1, false)) }
        else if u <= 0xFFFF { Some((2, false)) }
        else if u <= 0xFFFF_FFFF { Some((4, false)) }
        else if u <= 0xFFFF_FFFF_FFFF_FFFF { Some((8, false)) }
        else { None }
    } else if lb >= i8::MIN as i128 && ub <= i8::MAX as i128 {
        Some((1, true))
    } else if lb >= i16::MIN as i128 && ub <= i16::MAX as i128 {
        Some((2, true))
    } else if lb >= i32::MIN as i128 && ub <= i32::MAX as i128 {
        Some((4, true))
    } else if lb >= i64::MIN as i128 && ub <= i64::MAX as i128 {
        Some((8, true))
    } else {
        None
    }
}

pub struct OerWriter<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl<'a> OerWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self { Self { buf, pos: 0 } }
    #[inline] pub fn pos(&self) -> usize { self.pos }
    #[inline] pub fn finish(self) -> &'a [u8] { &self.buf[..self.pos] }

    #[inline]
    pub fn write_u8(&mut self, b: u8) -> Result<(), OerError> {
        if self.pos >= self.buf.len() { return Err(OerError::BufferTooSmall); }
        self.buf[self.pos] = b;
        self.pos += 1;
        Ok(())
    }

    pub fn write_bytes(&mut self, data: &[u8]) -> Result<(), OerError> {
        let end = self.pos.checked_add(data.len()).ok_or(OerError::BufferTooSmall)?;
        if end > self.buf.len() { return Err(OerError::BufferTooSmall); }
        self.buf[self.pos..end].copy_from_slice(data);
        self.pos = end;
        Ok(())
    }

    /// X.696 §9: canonical BOOLEAN (`0x00` / `0xFF`).
    #[inline]
    pub fn write_bool(&mut self, val: bool) -> Result<(), OerError> {
        self.write_u8(if val { 0xFF } else { 0x00 })
    }

    /// X.696 §8.6: length determinant.
    pub fn write_length(&mut self, len: usize) -> Result<(), OerError> {
        if len <= 127 {
            self.write_u8(len as u8)
        } else {
            let (bytes, start) = minimal_unsigned_be(len as u128);
            let count = 16 - start;
            if count > 8 { return Err(OerError::UnsupportedLength); }
            self.write_u8(0x80 | (count as u8))?;
            self.write_bytes(&bytes[start..])
        }
    }

    /// X.696 §10: variable-size signed whole number (unconstrained or extensible).
    pub fn write_var_signed_int(&mut self, val: i128) -> Result<(), OerError> {
        let (bytes, start) = minimal_signed_be(val);
        let slice = &bytes[start..];
        self.write_length(slice.len())?;
        self.write_bytes(slice)
    }

    /// X.696 §10.2: constrained integer (falls back to var signed if extensible or > 8B).
    pub fn write_constrained_int(&mut self, val: i128, lb: i128, ub: i128, extensible: bool) -> Result<(), OerError> {
        if lb > ub { return Err(OerError::InvalidConstraint); }
        if extensible {
            return self.write_var_signed_int(val);
        }
        if val < lb || val > ub { return Err(OerError::ValueOutOfRange); }
        if let Some((width, signed)) = fixed_int_width(lb, ub) {
            let bytes = if signed { val.to_be_bytes() } else { (val as u128).to_be_bytes() };
            self.write_bytes(&bytes[16 - width..])
        } else {
            self.write_var_signed_int(val)
        }
    }

    /// X.696 §11: ENUMERATED by signed integer value.
    pub fn write_enumerated(&mut self, val: i128) -> Result<(), OerError> {
        if (0..=127).contains(&val) {
            self.write_u8(val as u8)
        } else {
            let (bytes, start) = minimal_signed_be(val);
            let slice = &bytes[start..];
            self.write_u8(0x80 | (slice.len() as u8))?;
            self.write_bytes(slice)
        }
    }

    /// X.696 §13: OCTET STRING (`fixed_len = Some(n)` omits length determinant).
    pub fn write_octet_string(&mut self, data: &[u8], fixed_len: Option<usize>) -> Result<(), OerError> {
        if let Some(n) = fixed_len {
            if data.len() != n { return Err(OerError::ValueOutOfRange); }
            self.write_bytes(data)
        } else {
            self.write_length(data.len())?;
            self.write_bytes(data)
        }
    }

    /// X.696 §12: BIT STRING (MSB-first packed bytes).
    pub fn write_bit_string(&mut self, data: &[u8], bit_len: usize, fixed_bits: Option<usize>) -> Result<(), OerError> {
        let nbytes = (bit_len + 7) / 8;
        if data.len() < nbytes { return Err(OerError::ValueOutOfRange); }
        if let Some(n) = fixed_bits {
            if bit_len != n { return Err(OerError::ValueOutOfRange); }
            self.write_bytes(&data[..nbytes])
        } else {
            let unused = ((8 - (bit_len % 8)) % 8) as u8;
            self.write_length(1 + nbytes)?;
            self.write_u8(unused)?;
            self.write_bytes(&data[..nbytes])
        }
    }

    /// X.696 §17.2: SEQUENCE OF quantity.
    pub fn write_sequence_of_len(&mut self, count: usize) -> Result<(), OerError> {
        let (bytes, start) = minimal_unsigned_be(count as u128);
        let slice = &bytes[start..];
        self.write_length(slice.len())?;
        self.write_bytes(slice)
    }

    /// X.696 §20: CHOICE context-specific tag (AUTOMATIC TAGS, tag < 63).
    pub fn write_choice_ctx_tag(&mut self, tag: u32) -> Result<(), OerError> {
        if tag < 63 {
            self.write_u8(0x80 | (tag as u8))
        } else {
            self.write_u8(0xBF)?;
            // Base-128 VLQ for high tag numbers
            let mut tmp = [0u8; 6];
            let mut idx = 0;
            let mut v = tag;
            tmp[idx] = (v & 0x7F) as u8;
            idx += 1;
            v >>= 7;
            while v > 0 {
                tmp[idx] = 0x80 | ((v & 0x7F) as u8);
                idx += 1;
                v >>= 7;
            }
            while idx > 0 {
                idx -= 1;
                self.write_u8(tmp[idx])?;
            }
            Ok(())
        }
    }

    /// X.696 §16: SEQUENCE preamble (ext bit + optional presence bitmap).
    pub fn write_seq_preamble(&mut self, ext_present: bool, has_ext_marker: bool, opt_bits: &[bool]) -> Result<(), OerError> {
        let total_bits = usize::from(has_ext_marker) + opt_bits.len();
        if total_bits == 0 { return Ok(()); }
        let total_bytes = (total_bits + 7) / 8;
        let mut cur = 0u8;
        let mut bit_idx = 0usize;
        if has_ext_marker {
            if ext_present { cur |= 0x80; }
            bit_idx += 1;
        }
        for &b in opt_bits {
            let in_byte = bit_idx % 8;
            if b { cur |= 1u8 << (7 - in_byte); }
            bit_idx += 1;
            if bit_idx % 8 == 0 {
                self.write_u8(cur)?;
                cur = 0;
            }
        }
        if bit_idx % 8 != 0 {
            self.write_u8(cur)?;
        }
        debug_assert_eq!(total_bytes, (bit_idx + 7) / 8);
        Ok(())
    }
}

pub struct OerReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> OerReader<'a> {
    pub fn new(buf: &'a [u8]) -> Self { Self { buf, pos: 0 } }
    #[inline] pub fn pos(&self) -> usize { self.pos }
    #[inline] pub fn remaining(&self) -> usize { self.buf.len().saturating_sub(self.pos) }

    #[inline]
    pub fn read_u8(&mut self) -> Result<u8, OerError> {
        if self.pos >= self.buf.len() { return Err(OerError::UnexpectedEof); }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(b)
    }

    pub fn read_bytes<'b>(&mut self, out: &'b mut [u8]) -> Result<(), OerError> {
        let end = self.pos.checked_add(out.len()).ok_or(OerError::UnexpectedEof)?;
        if end > self.buf.len() { return Err(OerError::UnexpectedEof); }
        out.copy_from_slice(&self.buf[self.pos..end]);
        self.pos = end;
        Ok(())
    }

    #[inline]
    pub fn read_bool(&mut self) -> Result<bool, OerError> {
        match self.read_u8()? {
            0x00 => Ok(false),
            0xFF => Ok(true),
            _ => Err(OerError::NonCanonicalEncoding),
        }
    }

    pub fn read_length(&mut self) -> Result<usize, OerError> {
        let first = self.read_u8()?;
        if (first & 0x80) == 0 {
            Ok(first as usize)
        } else {
            let count = (first & 0x7F) as usize;
            if count == 0 || count > core::mem::size_of::<usize>() {
                return Err(OerError::UnsupportedLength);
            }
            let mut val = 0usize;
            for _ in 0..count {
                val = (val << 8) | (self.read_u8()? as usize);
            }
            if val <= 127 { return Err(OerError::NonCanonicalEncoding); }
            Ok(val)
        }
    }

    pub fn read_var_signed_int(&mut self) -> Result<i128, OerError> {
        let len = self.read_length()?;
        if len == 0 || len > 16 { return Err(OerError::NonCanonicalEncoding); }
        let mut buf = [0u8; 16];
        let start = 16 - len;
        self.read_bytes(&mut buf[start..])?;
        if len > 1 {
            let (b0, nm) = (buf[start], buf[start + 1] & 0x80);
            if (b0 == 0x00 && nm == 0) || (b0 == 0xFF && nm != 0) {
                return Err(OerError::NonCanonicalEncoding);
            }
        }
        let fill = if (buf[start] & 0x80) != 0 { 0xFF } else { 0x00 };
        for slot in &mut buf[..start] { *slot = fill; }
        Ok(i128::from_be_bytes(buf))
    }

    pub fn read_constrained_int(&mut self, lb: i128, ub: i128, extensible: bool) -> Result<i128, OerError> {
        if lb > ub { return Err(OerError::InvalidConstraint); }
        if extensible {
            return self.read_var_signed_int();
        }
        if let Some((width, signed)) = fixed_int_width(lb, ub) {
            let mut buf = [0u8; 16];
            let start = 16 - width;
            self.read_bytes(&mut buf[start..])?;
            let val = if signed {
                let fill = if (buf[start] & 0x80) != 0 { 0xFF } else { 0x00 };
                for slot in &mut buf[..start] { *slot = fill; }
                i128::from_be_bytes(buf)
            } else {
                u128::from_be_bytes(buf) as i128
            };
            if val < lb || val > ub { return Err(OerError::ValueOutOfRange); }
            Ok(val)
        } else {
            let val = self.read_var_signed_int()?;
            if val < lb || val > ub { return Err(OerError::ValueOutOfRange); }
            Ok(val)
        }
    }

    pub fn read_enumerated(&mut self) -> Result<i128, OerError> {
        let first = self.read_u8()?;
        if (first & 0x80) == 0 {
            Ok(first as i128)
        } else {
            let count = (first & 0x7F) as usize;
            if count == 0 || count > 16 { return Err(OerError::NonCanonicalEncoding); }
            let mut buf = [0u8; 16];
            let start = 16 - count;
            self.read_bytes(&mut buf[start..])?;
            let fill = if (buf[start] & 0x80) != 0 { 0xFF } else { 0x00 };
            for slot in &mut buf[..start] { *slot = fill; }
            let val = i128::from_be_bytes(buf);
            if (0..=127).contains(&val) { return Err(OerError::NonCanonicalEncoding); }
            Ok(val)
        }
    }

    pub fn read_sequence_of_len(&mut self) -> Result<usize, OerError> {
        let len = self.read_length()?;
        if len == 0 || len > core::mem::size_of::<usize>() { return Err(OerError::UnsupportedLength); }
        let mut count = 0usize;
        for _ in 0..len { count = (count << 8) | (self.read_u8()? as usize); }
        Ok(count)
    }

    pub fn read_choice_ctx_tag(&mut self) -> Result<u32, OerError> {
        let first = self.read_u8()?;
        if (first & 0xC0) != 0x80 { return Err(OerError::InvalidTag); }
        let low = first & 0x3F;
        if low < 63 {
            Ok(low as u32)
        } else {
            let mut tag = 0u32;
            for _ in 0..5 {
                let b = self.read_u8()?;
                tag = (tag << 7) | ((b & 0x7F) as u32);
                if (b & 0x80) == 0 { return Ok(tag); }
            }
            Err(OerError::InvalidTag)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coer_length_and_integers() {
        let mut buf = [0u8; 64];
        let mut w = OerWriter::new(&mut buf);
        w.write_bool(true).unwrap();
        w.write_constrained_int(42, 0, 255, false).unwrap();
        w.write_constrained_int(-250, -1000, 16383, false).unwrap();
        w.write_constrained_int(100_000, 0, 100, true).unwrap();
        w.write_length(300).unwrap();
        w.write_sequence_of_len(2).unwrap();
        w.write_choice_ctx_tag(2).unwrap();
        let bytes = w.finish();
        assert_eq!(bytes, &[0xFF, 42, 0xFF, 0x06, 0x03, 0x01, 0x86, 0xA0, 0x82, 0x01, 0x2C, 0x01, 0x02, 0x82]);

        let mut r = OerReader::new(bytes);
        assert!(r.read_bool().unwrap());
        assert_eq!(r.read_constrained_int(0, 255, false).unwrap(), 42);
        assert_eq!(r.read_constrained_int(-1000, 16383, false).unwrap(), -250);
        assert_eq!(r.read_constrained_int(0, 100, true).unwrap(), 100_000);
        assert_eq!(r.read_length().unwrap(), 300);
        assert_eq!(r.read_sequence_of_len().unwrap(), 2);
        assert_eq!(r.read_choice_ctx_tag().unwrap(), 2);
    }

    #[test]
    fn coer_enumerated_and_bit_string() {
        let mut buf = [0u8; 32];
        let mut w = OerWriter::new(&mut buf);
        w.write_enumerated(5).unwrap();
        w.write_enumerated(300).unwrap();
        w.write_enumerated(-2).unwrap();
        w.write_bit_string(&[0xB0], 5, None).unwrap();
        let bytes = w.finish();
        assert_eq!(bytes, &[5, 0x82, 0x01, 0x2C, 0x81, 0xFE, 0x02, 0x03, 0xB0]);

        let mut r = OerReader::new(bytes);
        assert_eq!(r.read_enumerated().unwrap(), 5);
        assert_eq!(r.read_enumerated().unwrap(), 300);
        assert_eq!(r.read_enumerated().unwrap(), -2);
    }
}
