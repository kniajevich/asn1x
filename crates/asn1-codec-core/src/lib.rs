#![no_std]

//! Zero-dependency, `#![no_std]` ITU-T X.691 (PER: UPER & APER) bit cursor
//! and encoding primitives.

use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodingRule {
    /// Unaligned Packed Encoding Rules (X.691).
    Uper,
    /// Aligned Packed Encoding Rules (X.691).
    Aper,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecError {
    BufferTooSmall,
    UnexpectedEof,
    InvalidBitCount,
    InvalidConstraint,
    ValueOutOfRange,
    NonZeroPadding,
    NonCanonicalEncoding,
    FragmentationNotSupported,
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::BufferTooSmall => "output buffer too small",
            Self::UnexpectedEof => "unexpected end of input buffer",
            Self::InvalidBitCount => "bit count out of supported bounds",
            Self::InvalidConstraint => "invalid constraint bounds (lb > ub)",
            Self::ValueOutOfRange => "value out of constrained range",
            Self::NonZeroPadding => "non-zero alignment padding bits",
            Self::NonCanonicalEncoding => "non-canonical encoding rejected",
            Self::FragmentationNotSupported => "PER length fragmentation (>= 16384) not yet supported",
        };
        f.write_str(msg)
    }
}

#[inline]
pub const fn min_bits_for_range_m1(range_m1: u128) -> u32 {
    if range_m1 == 0 {
        0
    } else {
        128 - range_m1.leading_zeros()
    }
}

#[inline]
pub const fn min_octets_for_u128(val: u128) -> u32 {
    if val == 0 {
        1
    } else {
        ((128 - val.leading_zeros()) + 7) / 8
    }
}

pub struct BitWriter<'a> {
    buf: &'a mut [u8],
    bit_pos: usize,
}

impl<'a> BitWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, bit_pos: 0 }
    }

    #[inline]
    pub fn bit_pos(&self) -> usize {
        self.bit_pos
    }

    #[inline]
    pub fn byte_len(&self) -> usize {
        (self.bit_pos + 7) / 8
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.byte_len()]
    }

    #[inline]
    pub fn bits_remaining(&self) -> usize {
        self.buf.len().saturating_mul(8).saturating_sub(self.bit_pos)
    }

    #[inline]
    pub fn write_bit(&mut self, bit: bool) -> Result<(), CodecError> {
        let byte_idx = self.bit_pos / 8;
        if byte_idx >= self.buf.len() {
            return Err(CodecError::BufferTooSmall);
        }
        let shift = 7 - (self.bit_pos % 8);
        let mask = 1u8 << shift;
        if bit {
            self.buf[byte_idx] |= mask;
        } else {
            self.buf[byte_idx] &= !mask;
        }
        self.bit_pos += 1;
        Ok(())
    }

    pub fn write_bits(&mut self, val: u64, count: u32) -> Result<(), CodecError> {
        if count == 0 {
            return Ok(());
        }
        if count > 64 {
            return Err(CodecError::InvalidBitCount);
        }
        if count as usize > self.bits_remaining() {
            return Err(CodecError::BufferTooSmall);
        }
        for i in (0..count).rev() {
            self.write_bit(((val >> i) & 1) != 0)?;
        }
        Ok(())
    }

    pub fn write_bits_u128(&mut self, val: u128, count: u32) -> Result<(), CodecError> {
        if count == 0 {
            return Ok(());
        }
        if count > 128 {
            return Err(CodecError::InvalidBitCount);
        }
        if count as usize > self.bits_remaining() {
            return Err(CodecError::BufferTooSmall);
        }
        if count > 64 {
            self.write_bits((val >> 64) as u64, count - 64)?;
            self.write_bits(val as u64, 64)
        } else {
            self.write_bits(val as u64, count)
        }
    }

    #[inline]
    pub fn align_to_octet(&mut self) -> Result<(), CodecError> {
        let rem = self.bit_pos % 8;
        if rem != 0 {
            self.write_bits(0, (8 - rem) as u32)?;
        }
        Ok(())
    }

    /// Encode a constrained whole number per ITU-T X.691 §11.5.6 (UPER) / §11.5.7 (APER).
    pub fn write_constrained_int(
        &mut self,
        rule: EncodingRule,
        value: i128,
        lb: i128,
        ub: i128,
    ) -> Result<(), CodecError> {
        if lb > ub {
            return Err(CodecError::InvalidConstraint);
        }
        if value < lb || value > ub {
            return Err(CodecError::ValueOutOfRange);
        }
        let range_m1 = ub.wrapping_sub(lb) as u128;
        if range_m1 == 0 {
            return Ok(());
        }
        let offset = value.wrapping_sub(lb) as u128;

        match rule {
            EncodingRule::Uper => {
                let bits = min_bits_for_range_m1(range_m1);
                self.write_bits_u128(offset, bits)
            }
            EncodingRule::Aper => {
                if range_m1 < 255 {
                    let bits = min_bits_for_range_m1(range_m1);
                    self.write_bits_u128(offset, bits)
                } else if range_m1 == 255 {
                    self.align_to_octet()?;
                    self.write_bits(offset as u64, 8)
                } else if range_m1 <= 65_535 {
                    self.align_to_octet()?;
                    self.write_bits(offset as u64, 16)
                } else {
                    let max_octets = min_bits_for_range_m1(range_m1).div_ceil(8);
                    let needed = min_octets_for_u128(offset);
                    self.write_constrained_int(rule, needed as i128, 1, max_octets as i128)?;
                    self.align_to_octet()?;
                    self.write_bits_u128(offset, needed * 8)
                }
            }
        }
    }

    /// Encode an unconstrained length determinant per ITU-T X.691 §11.9 (< 16384).
    pub fn write_length_determinant(
        &mut self,
        rule: EncodingRule,
        len: usize,
    ) -> Result<(), CodecError> {
        if matches!(rule, EncodingRule::Aper) {
            self.align_to_octet()?;
        }
        if len < 128 {
            self.write_bit(false)?;
            self.write_bits(len as u64, 7)
        } else if len <= 16_383 {
            self.write_bits(0b10, 2)?;
            self.write_bits(len as u64, 14)
        } else {
            Err(CodecError::FragmentationNotSupported)
        }
    }

    /// Encode a normally small non-negative whole number per ITU-T X.691 §11.6.
    pub fn write_normally_small_nonneg(
        &mut self,
        rule: EncodingRule,
        value: u128,
    ) -> Result<(), CodecError> {
        if value <= 63 {
            self.write_bit(false)?;
            self.write_bits(value as u64, 6)
        } else {
            self.write_bit(true)?;
            let octets = min_octets_for_u128(value);
            self.write_length_determinant(rule, octets as usize)?;
            self.write_bits_u128(value, octets * 8)
        }
    }

    /// Pad trailing partial octet with zero bits and return written byte slice.
    pub fn finish(mut self) -> Result<&'a [u8], CodecError> {
        self.align_to_octet()?;
        let byte_len = self.bit_pos / 8;
        Ok(&self.buf[..byte_len])
    }
}

pub struct BitReader<'a> {
    buf: &'a [u8],
    bit_pos: usize,
    bit_len: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            bit_pos: 0,
            bit_len: buf.len().saturating_mul(8),
        }
    }

    #[inline]
    pub fn bit_pos(&self) -> usize {
        self.bit_pos
    }

    #[inline]
    pub fn bits_remaining(&self) -> usize {
        self.bit_len.saturating_sub(self.bit_pos)
    }

    #[inline]
    pub fn read_bit(&mut self) -> Result<bool, CodecError> {
        if self.bit_pos >= self.bit_len {
            return Err(CodecError::UnexpectedEof);
        }
        let byte_idx = self.bit_pos / 8;
        let shift = 7 - (self.bit_pos % 8);
        let bit = ((self.buf[byte_idx] >> shift) & 1) != 0;
        self.bit_pos += 1;
        Ok(bit)
    }

    pub fn read_bits(&mut self, count: u32) -> Result<u64, CodecError> {
        if count == 0 {
            return Ok(0);
        }
        if count > 64 {
            return Err(CodecError::InvalidBitCount);
        }
        if count as usize > self.bits_remaining() {
            return Err(CodecError::UnexpectedEof);
        }
        let mut out = 0u64;
        for _ in 0..count {
            out = (out << 1) | u64::from(self.read_bit()?);
        }
        Ok(out)
    }

    pub fn read_bits_u128(&mut self, count: u32) -> Result<u128, CodecError> {
        if count == 0 {
            return Ok(0);
        }
        if count > 128 {
            return Err(CodecError::InvalidBitCount);
        }
        if count as usize > self.bits_remaining() {
            return Err(CodecError::UnexpectedEof);
        }
        if count > 64 {
            let hi = self.read_bits(count - 64)? as u128;
            let lo = self.read_bits(64)? as u128;
            Ok((hi << 64) | lo)
        } else {
            Ok(self.read_bits(count)? as u128)
        }
    }

    #[inline]
    pub fn align_to_octet(&mut self) -> Result<(), CodecError> {
        let rem = self.bit_pos % 8;
        if rem != 0 {
            let pad = self.read_bits((8 - rem) as u32)?;
            if pad != 0 {
                return Err(CodecError::NonZeroPadding);
            }
        }
        Ok(())
    }

    /// Decode a constrained whole number per ITU-T X.691 §11.5.6 (UPER) / §11.5.7 (APER).
    pub fn read_constrained_int(
        &mut self,
        rule: EncodingRule,
        lb: i128,
        ub: i128,
    ) -> Result<i128, CodecError> {
        if lb > ub {
            return Err(CodecError::InvalidConstraint);
        }
        let range_m1 = ub.wrapping_sub(lb) as u128;
        if range_m1 == 0 {
            return Ok(lb);
        }

        let offset = match rule {
            EncodingRule::Uper => {
                let bits = min_bits_for_range_m1(range_m1);
                self.read_bits_u128(bits)?
            }
            EncodingRule::Aper => {
                if range_m1 < 255 {
                    let bits = min_bits_for_range_m1(range_m1);
                    self.read_bits_u128(bits)?
                } else if range_m1 == 255 {
                    self.align_to_octet()?;
                    self.read_bits(8)? as u128
                } else if range_m1 <= 65_535 {
                    self.align_to_octet()?;
                    self.read_bits(16)? as u128
                } else {
                    let max_octets = min_bits_for_range_m1(range_m1).div_ceil(8);
                    let needed = self.read_constrained_int(rule, 1, max_octets as i128)? as u32;
                    self.align_to_octet()?;
                    let val = self.read_bits_u128(needed * 8)?;
                    if min_octets_for_u128(val) != needed {
                        return Err(CodecError::NonCanonicalEncoding);
                    }
                    val
                }
            }
        };

        if offset > range_m1 {
            return Err(CodecError::ValueOutOfRange);
        }
        Ok(lb.wrapping_add(offset as i128))
    }

    /// Decode an unconstrained length determinant per ITU-T X.691 §11.9 (< 16384).
    pub fn read_length_determinant(&mut self, rule: EncodingRule) -> Result<usize, CodecError> {
        if matches!(rule, EncodingRule::Aper) {
            self.align_to_octet()?;
        }
        if !self.read_bit()? {
            Ok(self.read_bits(7)? as usize)
        } else if !self.read_bit()? {
            let len = self.read_bits(14)? as usize;
            if len < 128 {
                return Err(CodecError::NonCanonicalEncoding);
            }
            Ok(len)
        } else {
            Err(CodecError::FragmentationNotSupported)
        }
    }

    /// Decode a normally small non-negative whole number per ITU-T X.691 §11.6.
    pub fn read_normally_small_nonneg(&mut self, rule: EncodingRule) -> Result<u128, CodecError> {
        if !self.read_bit()? {
            Ok(self.read_bits(6)? as u128)
        } else {
            let octets = self.read_length_determinant(rule)? as u32;
            if octets == 0 || octets > 16 {
                return Err(CodecError::NonCanonicalEncoding);
            }
            let val = self.read_bits_u128(octets * 8)?;
            if min_octets_for_u128(val) != octets || val <= 63 {
                return Err(CodecError::NonCanonicalEncoding);
            }
            Ok(val)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uper_vs_aper_range_256() {
        let mut ubuf = [0u8; 8];
        let mut uw = BitWriter::new(&mut ubuf);
        uw.write_bit(true).unwrap();
        uw.write_constrained_int(EncodingRule::Uper, 0xA5, 0, 255).unwrap();
        assert_eq!(uw.bit_pos(), 9);
        assert_eq!(uw.finish().unwrap(), &[0xD2, 0x80]);

        let mut abuf = [0u8; 8];
        let mut aw = BitWriter::new(&mut abuf);
        aw.write_bit(true).unwrap();
        aw.write_constrained_int(EncodingRule::Aper, 0xA5, 0, 255).unwrap();
        assert_eq!(aw.bit_pos(), 16);
        assert_eq!(aw.finish().unwrap(), &[0x80, 0xA5]);

        let mut ur = BitReader::new(&[0xD2, 0x80]);
        assert!(ur.read_bit().unwrap());
        assert_eq!(ur.read_constrained_int(EncodingRule::Uper, 0, 255).unwrap(), 0xA5);

        let mut ar = BitReader::new(&[0x80, 0xA5]);
        assert!(ar.read_bit().unwrap());
        assert_eq!(ar.read_constrained_int(EncodingRule::Aper, 0, 255).unwrap(), 0xA5);
    }

    #[test]
    fn uper_vs_aper_range_65536() {
        let mut ubuf = [0u8; 8];
        let mut uw = BitWriter::new(&mut ubuf);
        uw.write_bits(0b101, 3).unwrap();
        uw.write_constrained_int(EncodingRule::Uper, 0x1234, 0, 65_535).unwrap();
        assert_eq!(uw.bit_pos(), 19);
        assert_eq!(uw.finish().unwrap(), &[0xA2, 0x46, 0x80]);

        let mut abuf = [0u8; 8];
        let mut aw = BitWriter::new(&mut abuf);
        aw.write_bits(0b101, 3).unwrap();
        aw.write_constrained_int(EncodingRule::Aper, 0x1234, 0, 65_535).unwrap();
        assert_eq!(aw.bit_pos(), 24);
        assert_eq!(aw.finish().unwrap(), &[0xA0, 0x12, 0x34]);
    }

    #[test]
    fn uper_vs_aper_large_constrained_int() {
        let mut ubuf = [0u8; 8];
        let mut uw = BitWriter::new(&mut ubuf);
        uw.write_bit(true).unwrap();
        uw.write_constrained_int(EncodingRule::Uper, 500_000, 0, 1_000_000).unwrap();
        assert_eq!(uw.bit_pos(), 21);
        assert_eq!(uw.finish().unwrap(), &[0xBD, 0x09, 0x00]);

        let mut abuf = [0u8; 8];
        let mut aw = BitWriter::new(&mut abuf);
        aw.write_bit(true).unwrap();
        aw.write_constrained_int(EncodingRule::Aper, 500_000, 0, 1_000_000).unwrap();
        assert_eq!(aw.bit_pos(), 32);
        assert_eq!(aw.finish().unwrap(), &[0xC0, 0x07, 0xA1, 0x20]);

        let mut abuf2 = [0u8; 8];
        let mut aw2 = BitWriter::new(&mut abuf2);
        aw2.write_bit(true).unwrap();
        aw2.write_constrained_int(EncodingRule::Aper, 5, 0, 1_000_000).unwrap();
        assert_eq!(aw2.bit_pos(), 16);
        assert_eq!(aw2.finish().unwrap(), &[0x80, 0x05]);

        let mut ar = BitReader::new(&[0xC0, 0x07, 0xA1, 0x20]);
        assert!(ar.read_bit().unwrap());
        assert_eq!(ar.read_constrained_int(EncodingRule::Aper, 0, 1_000_000).unwrap(), 500_000);
    }

    #[test]
    fn length_determinant_roundtrip() {
        for rule in [EncodingRule::Uper, EncodingRule::Aper] {
            for len in [0usize, 1, 5, 127, 128, 300, 16_383] {
                let mut buf = [0u8; 8];
                let mut w = BitWriter::new(&mut buf);
                w.write_bit(true).unwrap();
                w.write_length_determinant(rule, len).unwrap();
                let encoded = w.finish().unwrap();

                let mut r = BitReader::new(encoded);
                assert!(r.read_bit().unwrap());
                assert_eq!(r.read_length_determinant(rule).unwrap(), len);
            }
        }
    }

    #[test]
    fn normally_small_nonneg_roundtrip() {
        for rule in [EncodingRule::Uper, EncodingRule::Aper] {
            for val in [0u128, 1, 63, 64, 255, 1024, u64::MAX as u128] {
                let mut buf = [0u8; 32];
                let mut w = BitWriter::new(&mut buf);
                w.write_normally_small_nonneg(rule, val).unwrap();
                let encoded = w.finish().unwrap();

                let mut r = BitReader::new(encoded);
                assert_eq!(r.read_normally_small_nonneg(rule).unwrap(), val);
            }
        }
    }

    #[test]
    fn rejects_out_of_range_and_non_zero_padding() {
        let mut buf = [0u8; 4];
        let mut w = BitWriter::new(&mut buf);
        assert_eq!(
            w.write_constrained_int(EncodingRule::Uper, 7, 0, 6),
            Err(CodecError::ValueOutOfRange)
        );

        let mut r = BitReader::new(&[0xFF, 0x05]);
        assert!(r.read_bit().unwrap());
        assert_eq!(r.align_to_octet(), Err(CodecError::NonZeroPadding));
    }

    #[test]
    fn signed_range_full_width_and_singleton() {
        let mut buf = [0u8; 32];
        let mut w = BitWriter::new(&mut buf);
        w.write_constrained_int(EncodingRule::Uper, 42, 42, 42).unwrap();
        assert_eq!(w.bit_pos(), 0);
        w.write_constrained_int(EncodingRule::Uper, -100, -1000, 1000).unwrap();
        let bytes = w.finish().unwrap();

        let mut r = BitReader::new(bytes);
        assert_eq!(r.read_constrained_int(EncodingRule::Uper, 42, 42).unwrap(), 42);
        assert_eq!(r.read_constrained_int(EncodingRule::Uper, -1000, 1000).unwrap(), -100);
    }
}
