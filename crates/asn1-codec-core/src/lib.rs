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
    TooManyExtensions,
    UnsupportedExtension,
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
            Self::TooManyExtensions => "sequence extension count exceeds zero-alloc limit (128)",
            Self::UnsupportedExtension => "cannot re-encode unknown extension value",
        };
        f.write_str(msg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeConstraint {
    pub min: usize,
    pub max: usize,
    pub extensible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OctetStringHeader {
    pub len: usize,
    pub align_before_bytes: bool,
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

#[inline]
pub fn minimal_signed_twos_complement(val: i128) -> ([u8; 16], usize) {
    let bytes = val.to_be_bytes();
    let mut start = 0;
    while start < 15 {
        let cur = bytes[start];
        let next_msb = bytes[start + 1] & 0x80;
        if (cur == 0x00 && next_msb == 0) || (cur == 0xFF && next_msb != 0) {
            start += 1;
        } else {
            break;
        }
    }
    (bytes, start)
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

    pub fn write_bytes_raw(&mut self, data: &[u8]) -> Result<(), CodecError> {
        if data.len().saturating_mul(8) > self.bits_remaining() {
            return Err(CodecError::BufferTooSmall);
        }
        for &b in data {
            self.write_bits(b as u64, 8)?;
        }
        Ok(())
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

    /// Encode an unconstrained signed whole number per ITU-T X.691 §11.8.
    pub fn write_unconstrained_int(
        &mut self,
        rule: EncodingRule,
        value: i128,
    ) -> Result<(), CodecError> {
        let (bytes, start) = minimal_signed_twos_complement(value);
        let slice = &bytes[start..];
        self.write_length_determinant(rule, slice.len())?;
        self.write_bytes_raw(slice)
    }

    /// Encode an extensible constrained whole number per ITU-T X.691 §13.2.1.
    pub fn write_extensible_constrained_int(
        &mut self,
        rule: EncodingRule,
        value: i128,
        lb: i128,
        ub: i128,
    ) -> Result<(), CodecError> {
        if lb > ub {
            return Err(CodecError::InvalidConstraint);
        }
        if value >= lb && value <= ub {
            self.write_bit(false)?;
            self.write_constrained_int(rule, value, lb, ub)
        } else {
            self.write_bit(true)?;
            self.write_unconstrained_int(rule, value)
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

    /// Encode an OCTET STRING per ITU-T X.691 §17.
    pub fn write_octet_string(
        &mut self,
        rule: EncodingRule,
        data: &[u8],
        size: Option<SizeConstraint>,
    ) -> Result<(), CodecError> {
        let len = data.len();
        match size {
            Some(sc) => {
                if sc.min > sc.max {
                    return Err(CodecError::InvalidConstraint);
                }
                if sc.extensible {
                    if len >= sc.min && len <= sc.max {
                        self.write_bit(false)?;
                    } else {
                        self.write_bit(true)?;
                        self.write_length_determinant(rule, len)?;
                        return self.write_bytes_raw(data);
                    }
                } else if len < sc.min || len > sc.max {
                    return Err(CodecError::ValueOutOfRange);
                }

                if sc.min == sc.max {
                    if sc.min == 0 {
                        Ok(())
                    } else if sc.min <= 2 {
                        self.write_bytes_raw(data)
                    } else if sc.min < 65_536 {
                        if matches!(rule, EncodingRule::Aper) {
                            self.align_to_octet()?;
                        }
                        self.write_bytes_raw(data)
                    } else {
                        Err(CodecError::FragmentationNotSupported)
                    }
                } else if sc.max < 65_536 {
                    self.write_constrained_int(rule, len as i128, sc.min as i128, sc.max as i128)?;
                    if matches!(rule, EncodingRule::Aper) && len > 0 {
                        self.align_to_octet()?;
                    }
                    self.write_bytes_raw(data)
                } else {
                    self.write_length_determinant(rule, len)?;
                    self.write_bytes_raw(data)
                }
            }
            None => {
                self.write_length_determinant(rule, len)?;
                self.write_bytes_raw(data)
            }
        }
    }

    /// Encode a SEQUENCE OF length per ITU-T X.691 §20.
    pub fn write_sequence_of_len(
        &mut self,
        rule: EncodingRule,
        len: usize,
        size: Option<SizeConstraint>,
    ) -> Result<(), CodecError> {
        match size {
            Some(sc) => {
                if sc.min > sc.max {
                    return Err(CodecError::InvalidConstraint);
                }
                if sc.extensible {
                    if len >= sc.min && len <= sc.max {
                        self.write_bit(false)?;
                    } else {
                        self.write_bit(true)?;
                        return self.write_length_determinant(rule, len);
                    }
                } else if len < sc.min || len > sc.max {
                    return Err(CodecError::ValueOutOfRange);
                }
                if sc.min == sc.max {
                    Ok(())
                } else if sc.max < 65_536 {
                    self.write_constrained_int(rule, len as i128, sc.min as i128, sc.max as i128)
                } else {
                    self.write_length_determinant(rule, len)
                }
            }
            None => self.write_length_determinant(rule, len),
        }
    }

    /// Encode an open type wrapper per ITU-T X.691 §11.2.
    pub fn write_open_type(
        &mut self,
        rule: EncodingRule,
        payload: &[u8],
    ) -> Result<(), CodecError> {
        if payload.is_empty() {
            self.write_length_determinant(rule, 1)?;
            self.write_bits(0, 8)
        } else {
            self.write_length_determinant(rule, payload.len())?;
            self.write_bytes_raw(payload)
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

    pub fn read_bytes_raw(&mut self, out: &mut [u8]) -> Result<(), CodecError> {
        if out.len().saturating_mul(8) > self.bits_remaining() {
            return Err(CodecError::UnexpectedEof);
        }
        for slot in out.iter_mut() {
            *slot = self.read_bits(8)? as u8;
        }
        Ok(())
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

    /// Decode an unconstrained signed whole number per ITU-T X.691 §11.8.
    pub fn read_unconstrained_int(&mut self, rule: EncodingRule) -> Result<i128, CodecError> {
        let len = self.read_length_determinant(rule)?;
        if len == 0 || len > 16 {
            return Err(CodecError::NonCanonicalEncoding);
        }
        let mut buf = [0u8; 16];
        let start = 16 - len;
        self.read_bytes_raw(&mut buf[start..])?;
        if len > 1 {
            let b0 = buf[start];
            let b1_msb = buf[start + 1] & 0x80;
            if (b0 == 0x00 && b1_msb == 0) || (b0 == 0xFF && b1_msb != 0) {
                return Err(CodecError::NonCanonicalEncoding);
            }
        }
        let fill = if (buf[start] & 0x80) != 0 { 0xFF } else { 0x00 };
        for slot in &mut buf[..start] {
            *slot = fill;
        }
        Ok(i128::from_be_bytes(buf))
    }

    /// Decode an extensible constrained whole number per ITU-T X.691 §13.2.1.
    pub fn read_extensible_constrained_int(
        &mut self,
        rule: EncodingRule,
        lb: i128,
        ub: i128,
    ) -> Result<i128, CodecError> {
        if lb > ub {
            return Err(CodecError::InvalidConstraint);
        }
        if !self.read_bit()? {
            self.read_constrained_int(rule, lb, ub)
        } else {
            self.read_unconstrained_int(rule)
        }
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

    /// Decode an OCTET STRING header (extension bit + length + alignment flag) per ITU-T X.691 §17.
    pub fn read_octet_string_header(
        &mut self,
        rule: EncodingRule,
        size: Option<SizeConstraint>,
    ) -> Result<OctetStringHeader, CodecError> {
        match size {
            Some(sc) => {
                if sc.min > sc.max {
                    return Err(CodecError::InvalidConstraint);
                }
                if sc.extensible && self.read_bit()? {
                    let len = self.read_length_determinant(rule)?;
                    return Ok(OctetStringHeader {
                        len,
                        align_before_bytes: false,
                    });
                }
                if sc.min == sc.max {
                    if sc.min >= 65_536 {
                        return Err(CodecError::FragmentationNotSupported);
                    }
                    Ok(OctetStringHeader {
                        len: sc.min,
                        align_before_bytes: matches!(rule, EncodingRule::Aper) && sc.min > 2,
                    })
                } else if sc.max < 65_536 {
                    let len = self.read_constrained_int(rule, sc.min as i128, sc.max as i128)?
                        as usize;
                    Ok(OctetStringHeader {
                        len,
                        align_before_bytes: matches!(rule, EncodingRule::Aper) && len > 0,
                    })
                } else {
                    let len = self.read_length_determinant(rule)?;
                    Ok(OctetStringHeader {
                        len,
                        align_before_bytes: false,
                    })
                }
            }
            None => {
                let len = self.read_length_determinant(rule)?;
                Ok(OctetStringHeader {
                    len,
                    align_before_bytes: false,
                })
            }
        }
    }

    /// Decode OCTET STRING bytes using a header returned by `read_octet_string_header`.
    pub fn read_octet_string_body(
        &mut self,
        header: OctetStringHeader,
        out: &mut [u8],
    ) -> Result<(), CodecError> {
        if out.len() != header.len {
            return Err(CodecError::BufferTooSmall);
        }
        if header.align_before_bytes {
            self.align_to_octet()?;
        }
        self.read_bytes_raw(out)
    }

    /// Decode a SEQUENCE OF length per ITU-T X.691 §20.
    pub fn read_sequence_of_len(
        &mut self,
        rule: EncodingRule,
        size: Option<SizeConstraint>,
    ) -> Result<usize, CodecError> {
        match size {
            Some(sc) => {
                if sc.min > sc.max {
                    return Err(CodecError::InvalidConstraint);
                }
                if sc.extensible && self.read_bit()? {
                    return self.read_length_determinant(rule);
                }
                if sc.min == sc.max {
                    Ok(sc.min)
                } else if sc.max < 65_536 {
                    Ok(self.read_constrained_int(rule, sc.min as i128, sc.max as i128)? as usize)
                } else {
                    self.read_length_determinant(rule)
                }
            }
            None => self.read_length_determinant(rule),
        }
    }

    /// Skip an open type wrapper without allocating (ITU-T X.691 §11.2).
    pub fn skip_open_type(&mut self, rule: EncodingRule) -> Result<(), CodecError> {
        let len = self.read_length_determinant(rule)?;
        let bits = len.checked_mul(8).ok_or(CodecError::UnexpectedEof)?;
        if bits > self.bits_remaining() {
            return Err(CodecError::UnexpectedEof);
        }
        self.bit_pos += bits;
        Ok(())
    }

    /// Skip unknown SEQUENCE extension additions without allocating (ITU-T X.691 §19.9).
    pub fn skip_sequence_extensions(&mut self, rule: EncodingRule) -> Result<(), CodecError> {
        let count_m1 = self.read_normally_small_nonneg(rule)?;
        if count_m1 >= 128 {
            return Err(CodecError::TooManyExtensions);
        }
        let count = (count_m1 as usize) + 1;
        let mut bitmap = 0u128;
        for i in 0..count {
            if self.read_bit()? {
                bitmap |= 1u128 << i;
            }
        }
        for i in 0..count {
            if (bitmap & (1u128 << i)) != 0 {
                self.skip_open_type(rule)?;
            }
        }
        Ok(())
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
    fn unconstrained_signed_int_vectors() {
        for rule in [EncodingRule::Uper, EncodingRule::Aper] {
            for (val, expected_tail) in [
                (0i128, &[0x01, 0x00][..]),
                (127, &[0x01, 0x7F][..]),
                (128, &[0x02, 0x00, 0x80][..]),
                (-1, &[0x01, 0xFF][..]),
                (-128, &[0x01, 0x80][..]),
                (-129, &[0x02, 0xFF, 0x7F][..]),
                (100_000, &[0x03, 0x01, 0x86, 0xA0][..]),
            ] {
                let mut buf = [0u8; 32];
                let mut w = BitWriter::new(&mut buf);
                w.write_unconstrained_int(rule, val).unwrap();
                let bytes = w.finish().unwrap();
                assert_eq!(bytes, expected_tail, "val={val} rule={rule:?}");
                let mut r = BitReader::new(bytes);
                assert_eq!(r.read_unconstrained_int(rule).unwrap(), val);
            }
        }
    }

    #[test]
    fn extensible_int_roundtrip() {
        for rule in [EncodingRule::Uper, EncodingRule::Aper] {
            for val in [0i128, 42, 100, 101, -5, 100_000] {
                let mut buf = [0u8; 32];
                let mut w = BitWriter::new(&mut buf);
                w.write_extensible_constrained_int(rule, val, 0, 100).unwrap();
                let bytes = w.finish().unwrap();
                let mut r = BitReader::new(bytes);
                assert_eq!(r.read_extensible_constrained_int(rule, 0, 100).unwrap(), val);
            }
        }
    }

    #[test]
    fn octet_string_fixed_alignment_rules() {
        let fixed2 = Some(SizeConstraint { min: 2, max: 2, extensible: false });
        let fixed4 = Some(SizeConstraint { min: 4, max: 4, extensible: false });

        // SIZE(2) never aligns in APER.
        let mut buf2 = [0u8; 8];
        let mut w2 = BitWriter::new(&mut buf2);
        w2.write_bit(true).unwrap();
        w2.write_octet_string(EncodingRule::Aper, &[0xDE, 0xAD], fixed2).unwrap();
        assert_eq!(w2.bit_pos(), 17);

        // SIZE(4) aligns in APER.
        let mut buf4 = [0u8; 8];
        let mut w4 = BitWriter::new(&mut buf4);
        w4.write_bit(true).unwrap();
        w4.write_octet_string(EncodingRule::Aper, &[1, 2, 3, 4], fixed4).unwrap();
        assert_eq!(w4.bit_pos(), 40);
        assert_eq!(w4.finish().unwrap(), &[0x80, 1, 2, 3, 4]);
    }

    #[test]
    fn length_determinant_and_normally_small_roundtrip() {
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
    fn skips_unknown_sequence_extensions() {
        for rule in [EncodingRule::Uper, EncodingRule::Aper] {
            let mut buf = [0u8; 32];
            let mut w = BitWriter::new(&mut buf);
            w.write_normally_small_nonneg(rule, 2).unwrap(); // 3 ext slots
            w.write_bit(true).unwrap();
            w.write_bit(false).unwrap();
            w.write_bit(true).unwrap();
            w.write_open_type(rule, &[0xAA, 0xBB]).unwrap();
            w.write_open_type(rule, &[0xCC]).unwrap();
            w.write_bits(0b101, 3).unwrap(); // trailing sentinel
            let bytes = w.finish().unwrap();

            let mut r = BitReader::new(bytes);
            r.skip_sequence_extensions(rule).unwrap();
            assert_eq!(r.read_bits(3).unwrap(), 0b101);
        }
    }
}
