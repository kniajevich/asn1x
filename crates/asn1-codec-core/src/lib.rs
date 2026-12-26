#![no_std]

//! Zero-dependency, `#![no_std]` ITU-T X.691 (PER: UPER & APER) bit cursor
//! and encoding primitives.

use core::fmt;

/// ITU-T X.680 Table 8 permitted alphabet for `NumericString` (ascending ASCII).
pub const NUMERIC_STRING_ALPHABET: &[u8] = b" 0123456789";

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
            Self::FragmentationNotSupported => "PER length fragmentation (>= 16384) not supported in single-chunk API",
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
pub struct LengthDeterminant {
    pub len: usize,
    pub fragmented: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OctetStringHeader {
    pub len: usize,
    pub align_before_bytes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitStringHeader {
    pub bit_len: usize,
    pub byte_len: usize,
    pub align_before_bits: bool,
}

#[inline]
pub const fn min_bits_for_range_m1(range_m1: u128) -> u32 {
    if range_m1 == 0 { 0 } else { 128 - range_m1.leading_zeros() }
}

/// Smallest power of 2 >= `min_bits` (ITU-T X.691 §30.5.3 for APER known-multiplier strings).
#[inline]
pub const fn next_pow2_char_bits(min_bits: u32) -> u32 {
    if min_bits == 0 {
        0
    } else {
        let mut p = 1u32;
        while p < min_bits {
            p <<= 1;
        }
        p
    }
}

#[inline]
pub const fn min_octets_for_u128(val: u128) -> u32 {
    if val == 0 { 1 } else { ((128 - val.leading_zeros()) + 7) / 8 }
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

/// Trim trailing zero bits down to `min_len` (ITU-T X.691 §16.2 for NamedBitList).
#[inline]
pub fn trim_trailing_zero_bits(data: &[u8], bit_len: usize, min_len: usize) -> usize {
    let mut len = bit_len;
    while len > min_len {
        let idx = len - 1;
        let bit = (data[idx / 8] >> (7 - (idx % 8))) & 1;
        if bit == 0 { len -= 1; } else { break; }
    }
    len
}

#[inline]
fn alphabet_char_params(rule: EncodingRule, alphabet: &[u8]) -> Result<(u32, bool), CodecError> {
    if alphabet.is_empty() { return Err(CodecError::InvalidConstraint); }
    let b = min_bits_for_range_m1((alphabet.len() - 1) as u128);
    let char_bits = match rule {
        EncodingRule::Uper => b,
        EncodingRule::Aper => next_pow2_char_bits(b),
    };
    let max_val = alphabet[alphabet.len() - 1] as u32;
    let use_raw = char_bits > 0 && char_bits < 32 && max_val < (1u32 << char_bits);
    Ok((char_bits, use_raw))
}

#[inline]
fn alphabet_index_of(alphabet: &[u8], ch: u8) -> Option<usize> {
    alphabet.iter().position(|&c| c == ch)
}

#[inline]
fn next_frag_chunk(rem: usize) -> usize {
    if rem >= 65_536 { 65_536 }
    else if rem >= 49_152 { 49_152 }
    else if rem >= 32_768 { 32_768 }
    else { 16_384 }
}

pub struct BitWriter<'a> {
    buf: &'a mut [u8],
    bit_pos: usize,
}

impl<'a> BitWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self { Self { buf, bit_pos: 0 } }

    #[inline]
    pub fn bit_pos(&self) -> usize { self.bit_pos }

    #[inline]
    pub fn byte_len(&self) -> usize { (self.bit_pos + 7) / 8 }

    pub fn as_bytes(&self) -> &[u8] { &self.buf[..self.byte_len()] }

    #[inline]
    pub fn bits_remaining(&self) -> usize {
        self.buf.len().saturating_mul(8).saturating_sub(self.bit_pos)
    }

    #[inline]
    pub fn write_bit(&mut self, bit: bool) -> Result<(), CodecError> {
        let byte_idx = self.bit_pos / 8;
        if byte_idx >= self.buf.len() { return Err(CodecError::BufferTooSmall); }
        let mask = 1u8 << (7 - (self.bit_pos % 8));
        if bit { self.buf[byte_idx] |= mask; } else { self.buf[byte_idx] &= !mask; }
        self.bit_pos += 1;
        Ok(())
    }

    pub fn write_bits(&mut self, val: u64, count: u32) -> Result<(), CodecError> {
        if count == 0 { return Ok(()); }
        if count > 64 { return Err(CodecError::InvalidBitCount); }
        if count as usize > self.bits_remaining() { return Err(CodecError::BufferTooSmall); }
        for i in (0..count).rev() { self.write_bit(((val >> i) & 1) != 0)?; }
        Ok(())
    }

    pub fn write_bits_u128(&mut self, val: u128, count: u32) -> Result<(), CodecError> {
        if count == 0 { return Ok(()); }
        if count > 128 { return Err(CodecError::InvalidBitCount); }
        if count as usize > self.bits_remaining() { return Err(CodecError::BufferTooSmall); }
        if count > 64 {
            self.write_bits((val >> 64) as u64, count - 64)?;
            self.write_bits(val as u64, 64)
        } else {
            self.write_bits(val as u64, count)
        }
    }

    pub fn write_bytes_raw(&mut self, data: &[u8]) -> Result<(), CodecError> {
        if data.len().saturating_mul(8) > self.bits_remaining() { return Err(CodecError::BufferTooSmall); }
        for &b in data { self.write_bits(b as u64, 8)?; }
        Ok(())
    }

    pub fn write_bits_slice(&mut self, data: &[u8], bit_len: usize) -> Result<(), CodecError> {
        if bit_len > data.len().saturating_mul(8) { return Err(CodecError::ValueOutOfRange); }
        if bit_len > self.bits_remaining() { return Err(CodecError::BufferTooSmall); }
        for idx in 0..bit_len {
            let bit = ((data[idx / 8] >> (7 - (idx % 8))) & 1) != 0;
            self.write_bit(bit)?;
        }
        Ok(())
    }

    #[inline]
    pub fn align_to_octet(&mut self) -> Result<(), CodecError> {
        let rem = self.bit_pos % 8;
        if rem != 0 { self.write_bits(0, (8 - rem) as u32)?; }
        Ok(())
    }

    pub fn write_constrained_int(&mut self, rule: EncodingRule, value: i128, lb: i128, ub: i128) -> Result<(), CodecError> {
        if lb > ub { return Err(CodecError::InvalidConstraint); }
        if value < lb || value > ub { return Err(CodecError::ValueOutOfRange); }
        let range_m1 = ub.wrapping_sub(lb) as u128;
        if range_m1 == 0 { return Ok(()); }
        let offset = value.wrapping_sub(lb) as u128;
        match rule {
            EncodingRule::Uper => self.write_bits_u128(offset, min_bits_for_range_m1(range_m1)),
            EncodingRule::Aper => {
                if range_m1 < 255 {
                    self.write_bits_u128(offset, min_bits_for_range_m1(range_m1))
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

    pub fn write_unconstrained_int(&mut self, rule: EncodingRule, value: i128) -> Result<(), CodecError> {
        let (bytes, start) = minimal_signed_twos_complement(value);
        let slice = &bytes[start..];
        self.write_length_determinant(rule, slice.len())?;
        self.write_bytes_raw(slice)
    }

    pub fn write_extensible_constrained_int(&mut self, rule: EncodingRule, value: i128, lb: i128, ub: i128) -> Result<(), CodecError> {
        if lb > ub { return Err(CodecError::InvalidConstraint); }
        if value >= lb && value <= ub {
            self.write_bit(false)?;
            self.write_constrained_int(rule, value, lb, ub)
        } else {
            self.write_bit(true)?;
            self.write_unconstrained_int(rule, value)
        }
    }

    pub fn write_length_determinant(&mut self, rule: EncodingRule, len: usize) -> Result<(), CodecError> {
        if matches!(rule, EncodingRule::Aper) { self.align_to_octet()?; }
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

    /// Write a fragmented length determinant prefix `11xxxxxx` where `m` is in `1..=4` (X.691 §11.9.3.8).
    pub fn write_fragment_length_header(&mut self, rule: EncodingRule, mult_16k: u8) -> Result<(), CodecError> {
        if !(1..=4).contains(&mult_16k) { return Err(CodecError::ValueOutOfRange); }
        if matches!(rule, EncodingRule::Aper) { self.align_to_octet()?; }
        self.write_bits(0b11, 2)?;
        self.write_bits(mult_16k as u64, 6)
    }

    /// Write octets with full ITU-T X.691 §11.9.3.8 fragmentation for `len >= 16384`.
    pub fn write_fragmented_octets(&mut self, rule: EncodingRule, data: &[u8]) -> Result<(), CodecError> {
        let mut pos = 0usize;
        while data.len() - pos >= 16_384 {
            let chunk = next_frag_chunk(data.len() - pos);
            self.write_fragment_length_header(rule, (chunk / 16_384) as u8)?;
            self.write_bytes_raw(&data[pos..pos + chunk])?;
            pos += chunk;
        }
        let rem = data.len() - pos;
        self.write_length_determinant(rule, rem)?;
        self.write_bytes_raw(&data[pos..])
    }

    /// Write bits with full ITU-T X.691 §11.9.3.8 fragmentation for `bit_len >= 16384`.
    pub fn write_fragmented_bits(&mut self, rule: EncodingRule, data: &[u8], bit_len: usize) -> Result<(), CodecError> {
        if bit_len > data.len().saturating_mul(8) { return Err(CodecError::ValueOutOfRange); }
        let mut pos_bits = 0usize;
        while bit_len - pos_bits >= 16_384 {
            let chunk_bits = next_frag_chunk(bit_len - pos_bits);
            let byte_off = pos_bits / 8;
            let byte_cnt = chunk_bits / 8;
            self.write_fragment_length_header(rule, (chunk_bits / 16_384) as u8)?;
            self.write_bytes_raw(&data[byte_off..byte_off + byte_cnt])?;
            pos_bits += chunk_bits;
        }
        let rem_bits = bit_len - pos_bits;
        self.write_length_determinant(rule, rem_bits)?;
        if rem_bits > 0 {
            self.write_bits_slice(&data[pos_bits / 8..], rem_bits)?;
        }
        Ok(())
    }

    pub fn write_normally_small_nonneg(&mut self, rule: EncodingRule, value: u128) -> Result<(), CodecError> {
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

    pub fn write_octet_string(&mut self, rule: EncodingRule, data: &[u8], size: Option<SizeConstraint>) -> Result<(), CodecError> {
        let len = data.len();
        match size {
            Some(sc) => {
                if sc.min > sc.max { return Err(CodecError::InvalidConstraint); }
                if sc.extensible {
                    if len >= sc.min && len <= sc.max { self.write_bit(false)?; }
                    else {
                        self.write_bit(true)?;
                        return self.write_fragmented_octets(rule, data);
                    }
                } else if len < sc.min || len > sc.max { return Err(CodecError::ValueOutOfRange); }
                if sc.min == sc.max {
                    if sc.min == 0 { Ok(()) }
                    else if sc.min <= 2 { self.write_bytes_raw(data) }
                    else if sc.min < 65_536 {
                        if matches!(rule, EncodingRule::Aper) { self.align_to_octet()?; }
                        self.write_bytes_raw(data)
                    } else {
                        self.write_fragmented_octets(rule, data)
                    }
                } else if sc.max < 65_536 {
                    self.write_constrained_int(rule, len as i128, sc.min as i128, sc.max as i128)?;
                    if matches!(rule, EncodingRule::Aper) && len > 0 { self.align_to_octet()?; }
                    self.write_bytes_raw(data)
                } else {
                    self.write_fragmented_octets(rule, data)
                }
            }
            None => self.write_fragmented_octets(rule, data),
        }
    }

    pub fn write_bit_string(&mut self, rule: EncodingRule, data: &[u8], bit_len: usize, size: Option<SizeConstraint>, has_named_bits: bool) -> Result<(), CodecError> {
        if bit_len > data.len().saturating_mul(8) { return Err(CodecError::ValueOutOfRange); }
        let eff_len = if has_named_bits && !matches!(size, Some(sc) if sc.min == sc.max && !sc.extensible) {
            let min_keep = size.map(|sc| sc.min).unwrap_or(0);
            trim_trailing_zero_bits(data, bit_len, min_keep)
        } else {
            bit_len
        };
        match size {
            Some(sc) => {
                if sc.min > sc.max { return Err(CodecError::InvalidConstraint); }
                if sc.extensible {
                    if eff_len >= sc.min && eff_len <= sc.max { self.write_bit(false)?; }
                    else {
                        self.write_bit(true)?;
                        return self.write_fragmented_bits(rule, data, eff_len);
                    }
                } else if eff_len < sc.min || eff_len > sc.max { return Err(CodecError::ValueOutOfRange); }
                if sc.min == sc.max {
                    if sc.min == 0 { Ok(()) }
                    else if sc.min <= 16 { self.write_bits_slice(data, eff_len) }
                    else if sc.min < 65_536 {
                        if matches!(rule, EncodingRule::Aper) { self.align_to_octet()?; }
                        self.write_bits_slice(data, eff_len)
                    } else {
                        self.write_fragmented_bits(rule, data, eff_len)
                    }
                } else if sc.max < 65_536 {
                    self.write_constrained_int(rule, eff_len as i128, sc.min as i128, sc.max as i128)?;
                    if matches!(rule, EncodingRule::Aper) && eff_len > 0 { self.align_to_octet()?; }
                    self.write_bits_slice(data, eff_len)
                } else {
                    self.write_fragmented_bits(rule, data, eff_len)
                }
            }
            None => self.write_fragmented_bits(rule, data, eff_len),
        }
    }

    pub fn write_utf8_string(&mut self, rule: EncodingRule, s: &str) -> Result<(), CodecError> {
        self.write_fragmented_octets(rule, s.as_bytes())
    }

    fn write_ia5_chars(&mut self, bytes: &[u8], char_bits: u32) -> Result<(), CodecError> {
        for &b in bytes { self.write_bits(b as u64, char_bits)?; }
        Ok(())
    }

    pub fn write_ia5_string(&mut self, rule: EncodingRule, bytes: &[u8], size: Option<SizeConstraint>) -> Result<(), CodecError> {
        for &b in bytes { if b > 127 { return Err(CodecError::ValueOutOfRange); } }
        let len = bytes.len();
        let char_bits: u32 = match rule { EncodingRule::Uper => 7, EncodingRule::Aper => 8 };
        let mut fragmented = false;
        match size {
            Some(sc) => {
                if sc.min > sc.max { return Err(CodecError::InvalidConstraint); }
                if sc.extensible {
                    if len >= sc.min && len <= sc.max { self.write_bit(false)?; }
                    else { self.write_bit(true)?; fragmented = true; }
                } else if len < sc.min || len > sc.max { return Err(CodecError::ValueOutOfRange); }
                if !fragmented {
                    if sc.min == sc.max {
                        if sc.min >= 65_536 { fragmented = true; }
                        else if matches!(rule, EncodingRule::Aper) && (sc.min * 8 > 16) { self.align_to_octet()?; }
                    } else if sc.max < 65_536 {
                        self.write_constrained_int(rule, len as i128, sc.min as i128, sc.max as i128)?;
                        if matches!(rule, EncodingRule::Aper) && len > 0 && (sc.max * 8 >= 16) { self.align_to_octet()?; }
                    } else { fragmented = true; }
                }
            }
            None => { fragmented = true; }
        }
        if !fragmented {
            return self.write_ia5_chars(bytes, char_bits);
        }
        let mut pos = 0usize;
        while bytes.len() - pos >= 16_384 {
            let chunk = next_frag_chunk(bytes.len() - pos);
            self.write_fragment_length_header(rule, (chunk / 16_384) as u8)?;
            self.write_ia5_chars(&bytes[pos..pos + chunk], char_bits)?;
            pos += chunk;
        }
        let rem = bytes.len() - pos;
        self.write_length_determinant(rule, rem)?;
        self.write_ia5_chars(&bytes[pos..], char_bits)
    }

    fn write_alphabet_chars(&mut self, bytes: &[u8], alphabet: &[u8], char_bits: u32, use_raw: bool) -> Result<(), CodecError> {
        for &b in bytes {
            let idx = alphabet_index_of(alphabet, b).ok_or(CodecError::ValueOutOfRange)?;
            if char_bits > 0 {
                let v = if use_raw { b as u64 } else { idx as u64 };
                self.write_bits(v, char_bits)?;
            }
        }
        Ok(())
    }

    /// Encode a known-multiplier restricted string with ascending permitted `alphabet` (X.691 §30.5).
    pub fn write_alphabet_string(&mut self, rule: EncodingRule, bytes: &[u8], size: Option<SizeConstraint>, alphabet: &[u8]) -> Result<(), CodecError> {
        let (char_bits, use_raw) = alphabet_char_params(rule, alphabet)?;
        for &b in bytes {
            if alphabet_index_of(alphabet, b).is_none() { return Err(CodecError::ValueOutOfRange); }
        }
        let len = bytes.len();
        let mut fragmented = false;
        match size {
            Some(sc) => {
                if sc.min > sc.max { return Err(CodecError::InvalidConstraint); }
                if sc.extensible {
                    if len >= sc.min && len <= sc.max { self.write_bit(false)?; }
                    else { self.write_bit(true)?; fragmented = true; }
                } else if len < sc.min || len > sc.max { return Err(CodecError::ValueOutOfRange); }
                if !fragmented {
                    if sc.min == sc.max {
                        if sc.min >= 65_536 { fragmented = true; }
                        else if matches!(rule, EncodingRule::Aper) && (sc.min * (char_bits as usize) > 16) { self.align_to_octet()?; }
                    } else if sc.max < 65_536 {
                        self.write_constrained_int(rule, len as i128, sc.min as i128, sc.max as i128)?;
                        if matches!(rule, EncodingRule::Aper) && len > 0 && (sc.max * (char_bits as usize) >= 16) { self.align_to_octet()?; }
                    } else { fragmented = true; }
                }
            }
            None => { fragmented = true; }
        }
        if !fragmented {
            return self.write_alphabet_chars(bytes, alphabet, char_bits, use_raw);
        }
        let mut pos = 0usize;
        while bytes.len() - pos >= 16_384 {
            let chunk = next_frag_chunk(bytes.len() - pos);
            self.write_fragment_length_header(rule, (chunk / 16_384) as u8)?;
            self.write_alphabet_chars(&bytes[pos..pos + chunk], alphabet, char_bits, use_raw)?;
            pos += chunk;
        }
        let rem = bytes.len() - pos;
        self.write_length_determinant(rule, rem)?;
        self.write_alphabet_chars(&bytes[pos..], alphabet, char_bits, use_raw)
    }

    /// Encode a `NumericString` (4 bits/char in both UPER and APER, X.691 §30.5).
    pub fn write_numeric_string(&mut self, rule: EncodingRule, bytes: &[u8], size: Option<SizeConstraint>) -> Result<(), CodecError> {
        self.write_alphabet_string(rule, bytes, size, NUMERIC_STRING_ALPHABET)
    }

    pub fn write_sequence_of_len(&mut self, rule: EncodingRule, len: usize, size: Option<SizeConstraint>) -> Result<(), CodecError> {
        match size {
            Some(sc) => {
                if sc.min > sc.max { return Err(CodecError::InvalidConstraint); }
                if sc.extensible {
                    if len >= sc.min && len <= sc.max { self.write_bit(false)?; }
                    else { self.write_bit(true)?; return self.write_length_determinant(rule, len); }
                } else if len < sc.min || len > sc.max { return Err(CodecError::ValueOutOfRange); }
                if sc.min == sc.max { Ok(()) }
                else if sc.max < 65_536 { self.write_constrained_int(rule, len as i128, sc.min as i128, sc.max as i128) }
                else { self.write_length_determinant(rule, len) }
            }
            None => self.write_length_determinant(rule, len),
        }
    }

    pub fn write_open_type(&mut self, rule: EncodingRule, payload: &[u8]) -> Result<(), CodecError> {
        if payload.is_empty() {
            self.write_length_determinant(rule, 1)?;
            self.write_bits(0, 8)
        } else {
            self.write_fragmented_octets(rule, payload)
        }
    }

    pub fn finish(mut self) -> Result<&'a [u8], CodecError> {
        self.align_to_octet()?;
        Ok(&self.buf[..self.bit_pos / 8])
    }
}

pub struct BitReader<'a> {
    buf: &'a [u8],
    bit_pos: usize,
    bit_len: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(buf: &'a [u8]) -> Self { Self { buf, bit_pos: 0, bit_len: buf.len().saturating_mul(8) } }

    #[inline]
    pub fn bit_pos(&self) -> usize { self.bit_pos }

    #[inline]
    pub fn bits_remaining(&self) -> usize { self.bit_len.saturating_sub(self.bit_pos) }

    #[inline]
    pub fn read_bit(&mut self) -> Result<bool, CodecError> {
        if self.bit_pos >= self.bit_len { return Err(CodecError::UnexpectedEof); }
        let bit = ((self.buf[self.bit_pos / 8] >> (7 - (self.bit_pos % 8))) & 1) != 0;
        self.bit_pos += 1;
        Ok(bit)
    }

    pub fn read_bits(&mut self, count: u32) -> Result<u64, CodecError> {
        if count == 0 { return Ok(0); }
        if count > 64 { return Err(CodecError::InvalidBitCount); }
        if count as usize > self.bits_remaining() { return Err(CodecError::UnexpectedEof); }
        let mut out = 0u64;
        for _ in 0..count { out = (out << 1) | u64::from(self.read_bit()?); }
        Ok(out)
    }

    pub fn read_bits_u128(&mut self, count: u32) -> Result<u128, CodecError> {
        if count == 0 { return Ok(0); }
        if count > 128 { return Err(CodecError::InvalidBitCount); }
        if count as usize > self.bits_remaining() { return Err(CodecError::UnexpectedEof); }
        if count > 64 {
            let hi = self.read_bits(count - 64)? as u128;
            let lo = self.read_bits(64)? as u128;
            Ok((hi << 64) | lo)
        } else { Ok(self.read_bits(count)? as u128) }
    }

    pub fn read_bytes_raw(&mut self, out: &mut [u8]) -> Result<(), CodecError> {
        if out.len().saturating_mul(8) > self.bits_remaining() { return Err(CodecError::UnexpectedEof); }
        for slot in out.iter_mut() { *slot = self.read_bits(8)? as u8; }
        Ok(())
    }

    pub fn read_bits_slice(&mut self, out: &mut [u8], bit_len: usize) -> Result<(), CodecError> {
        let need = (bit_len + 7) / 8;
        if out.len() < need { return Err(CodecError::BufferTooSmall); }
        if bit_len > self.bits_remaining() { return Err(CodecError::UnexpectedEof); }
        for slot in &mut out[..need] { *slot = 0; }
        for idx in 0..bit_len {
            if self.read_bit()? { out[idx / 8] |= 1u8 << (7 - (idx % 8)); }
        }
        Ok(())
    }

    #[inline]
    pub fn align_to_octet(&mut self) -> Result<(), CodecError> {
        let rem = self.bit_pos % 8;
        if rem != 0 {
            let pad = self.read_bits((8 - rem) as u32)?;
            if pad != 0 { return Err(CodecError::NonZeroPadding); }
        }
        Ok(())
    }

    pub fn read_constrained_int(&mut self, rule: EncodingRule, lb: i128, ub: i128) -> Result<i128, CodecError> {
        if lb > ub { return Err(CodecError::InvalidConstraint); }
        let range_m1 = ub.wrapping_sub(lb) as u128;
        if range_m1 == 0 { return Ok(lb); }
        let offset = match rule {
            EncodingRule::Uper => self.read_bits_u128(min_bits_for_range_m1(range_m1))?,
            EncodingRule::Aper => {
                if range_m1 < 255 { self.read_bits_u128(min_bits_for_range_m1(range_m1))? }
                else if range_m1 == 255 { self.align_to_octet()?; self.read_bits(8)? as u128 }
                else if range_m1 <= 65_535 { self.align_to_octet()?; self.read_bits(16)? as u128 }
                else {
                    let max_octets = min_bits_for_range_m1(range_m1).div_ceil(8);
                    let needed = self.read_constrained_int(rule, 1, max_octets as i128)? as u32;
                    self.align_to_octet()?;
                    let val = self.read_bits_u128(needed * 8)?;
                    if min_octets_for_u128(val) != needed { return Err(CodecError::NonCanonicalEncoding); }
                    val
                }
            }
        };
        if offset > range_m1 { return Err(CodecError::ValueOutOfRange); }
        Ok(lb.wrapping_add(offset as i128))
    }

    pub fn read_unconstrained_int(&mut self, rule: EncodingRule) -> Result<i128, CodecError> {
        let len = self.read_length_determinant(rule)?;
        if len == 0 || len > 16 { return Err(CodecError::NonCanonicalEncoding); }
        let mut buf = [0u8; 16];
        let start = 16 - len;
        self.read_bytes_raw(&mut buf[start..])?;
        if len > 1 {
            let (b0, b1_msb) = (buf[start], buf[start + 1] & 0x80);
            if (b0 == 0x00 && b1_msb == 0) || (b0 == 0xFF && b1_msb != 0) {
                return Err(CodecError::NonCanonicalEncoding);
            }
        }
        let fill = if (buf[start] & 0x80) != 0 { 0xFF } else { 0x00 };
        for slot in &mut buf[..start] { *slot = fill; }
        Ok(i128::from_be_bytes(buf))
    }

    pub fn read_extensible_constrained_int(&mut self, rule: EncodingRule, lb: i128, ub: i128) -> Result<i128, CodecError> {
        if lb > ub { return Err(CodecError::InvalidConstraint); }
        if !self.read_bit()? { self.read_constrained_int(rule, lb, ub) } else { self.read_unconstrained_int(rule) }
    }

    /// Read one PER length determinant part (supports X.691 §11.9.3.8 `11xxxxxx` fragmentation).
    pub fn read_length_det_part(&mut self, rule: EncodingRule) -> Result<LengthDeterminant, CodecError> {
        if matches!(rule, EncodingRule::Aper) { self.align_to_octet()?; }
        if !self.read_bit()? {
            Ok(LengthDeterminant { len: self.read_bits(7)? as usize, fragmented: false })
        } else if !self.read_bit()? {
            let len = self.read_bits(14)? as usize;
            if len < 128 { return Err(CodecError::NonCanonicalEncoding); }
            Ok(LengthDeterminant { len, fragmented: false })
        } else {
            let m = self.read_bits(6)? as usize;
            if m == 0 || m > 4 { return Err(CodecError::NonCanonicalEncoding); }
            Ok(LengthDeterminant { len: m * 16_384, fragmented: true })
        }
    }

    pub fn read_length_determinant(&mut self, rule: EncodingRule) -> Result<usize, CodecError> {
        let part = self.read_length_det_part(rule)?;
        if part.fragmented { Err(CodecError::FragmentationNotSupported) } else { Ok(part.len) }
    }

    /// Read octets with full X.691 §11.9.3.8 fragmentation into caller-provided `out`.
    pub fn read_fragmented_octets(&mut self, rule: EncodingRule, out: &mut [u8]) -> Result<usize, CodecError> {
        let mut pos = 0usize;
        loop {
            let part = self.read_length_det_part(rule)?;
            if out.len() - pos < part.len { return Err(CodecError::BufferTooSmall); }
            self.read_bytes_raw(&mut out[pos..pos + part.len])?;
            pos += part.len;
            if !part.fragmented { break; }
        }
        Ok(pos)
    }

    /// Read bits with full X.691 §11.9.3.8 fragmentation into caller-provided `out`.
    pub fn read_fragmented_bits(&mut self, rule: EncodingRule, out: &mut [u8]) -> Result<usize, CodecError> {
        let mut pos_bits = 0usize;
        loop {
            let part = self.read_length_det_part(rule)?;
            let byte_off = pos_bits / 8;
            let need_bytes = (part.len + 7) / 8;
            if out.len() - byte_off < need_bytes { return Err(CodecError::BufferTooSmall); }
            if part.fragmented {
                self.read_bytes_raw(&mut out[byte_off..byte_off + need_bytes])?;
            } else {
                self.read_bits_slice(&mut out[byte_off..byte_off + need_bytes], part.len)?;
            }
            pos_bits += part.len;
            if !part.fragmented { break; }
        }
        Ok(pos_bits)
    }

    pub fn read_normally_small_nonneg(&mut self, rule: EncodingRule) -> Result<u128, CodecError> {
        if !self.read_bit()? { Ok(self.read_bits(6)? as u128) }
        else {
            let octets = self.read_length_determinant(rule)? as u32;
            if octets == 0 || octets > 16 { return Err(CodecError::NonCanonicalEncoding); }
            let val = self.read_bits_u128(octets * 8)?;
            if min_octets_for_u128(val) != octets || val <= 63 { return Err(CodecError::NonCanonicalEncoding); }
            Ok(val)
        }
    }

    pub fn read_octet_string_header(&mut self, rule: EncodingRule, size: Option<SizeConstraint>) -> Result<OctetStringHeader, CodecError> {
        match size {
            Some(sc) => {
                if sc.min > sc.max { return Err(CodecError::InvalidConstraint); }
                if sc.extensible && self.read_bit()? {
                    return Ok(OctetStringHeader { len: self.read_length_determinant(rule)?, align_before_bytes: false });
                }
                if sc.min == sc.max {
                    if sc.min >= 65_536 { return Err(CodecError::FragmentationNotSupported); }
                    Ok(OctetStringHeader { len: sc.min, align_before_bytes: matches!(rule, EncodingRule::Aper) && sc.min > 2 })
                } else if sc.max < 65_536 {
                    let len = self.read_constrained_int(rule, sc.min as i128, sc.max as i128)? as usize;
                    Ok(OctetStringHeader { len, align_before_bytes: matches!(rule, EncodingRule::Aper) && len > 0 })
                } else {
                    Ok(OctetStringHeader { len: self.read_length_determinant(rule)?, align_before_bytes: false })
                }
            }
            None => Ok(OctetStringHeader { len: self.read_length_determinant(rule)?, align_before_bytes: false }),
        }
    }

    pub fn read_octet_string_body(&mut self, header: OctetStringHeader, out: &mut [u8]) -> Result<(), CodecError> {
        if out.len() != header.len { return Err(CodecError::BufferTooSmall); }
        if header.align_before_bytes { self.align_to_octet()?; }
        self.read_bytes_raw(out)
    }

    pub fn read_bit_string_header(&mut self, rule: EncodingRule, size: Option<SizeConstraint>) -> Result<BitStringHeader, CodecError> {
        let (bit_len, align_before_bits) = match size {
            Some(sc) => {
                if sc.min > sc.max { return Err(CodecError::InvalidConstraint); }
                if sc.extensible && self.read_bit()? { (self.read_length_determinant(rule)?, false) }
                else if sc.min == sc.max {
                    if sc.min >= 65_536 { return Err(CodecError::FragmentationNotSupported); }
                    (sc.min, matches!(rule, EncodingRule::Aper) && sc.min > 16)
                } else if sc.max < 65_536 {
                    let l = self.read_constrained_int(rule, sc.min as i128, sc.max as i128)? as usize;
                    (l, matches!(rule, EncodingRule::Aper) && l > 0)
                } else { (self.read_length_determinant(rule)?, false) }
            }
            None => (self.read_length_determinant(rule)?, false),
        };
        Ok(BitStringHeader { bit_len, byte_len: (bit_len + 7) / 8, align_before_bits })
    }

    pub fn read_bit_string_body(&mut self, header: BitStringHeader, out: &mut [u8]) -> Result<(), CodecError> {
        if out.len() != header.byte_len { return Err(CodecError::BufferTooSmall); }
        if header.align_before_bits { self.align_to_octet()?; }
        self.read_bits_slice(out, header.bit_len)
    }

    pub fn read_utf8_string_len(&mut self, rule: EncodingRule) -> Result<usize, CodecError> {
        self.read_length_determinant(rule)
    }

    pub fn read_ia5_string_header(&mut self, rule: EncodingRule, size: Option<SizeConstraint>) -> Result<OctetStringHeader, CodecError> {
        match size {
            Some(sc) => {
                if sc.min > sc.max { return Err(CodecError::InvalidConstraint); }
                if sc.extensible && self.read_bit()? {
                    return Ok(OctetStringHeader { len: self.read_length_determinant(rule)?, align_before_bytes: false });
                }
                if sc.min == sc.max {
                    if sc.min >= 65_536 { return Err(CodecError::FragmentationNotSupported); }
                    Ok(OctetStringHeader { len: sc.min, align_before_bytes: matches!(rule, EncodingRule::Aper) && (sc.min * 8 > 16) })
                } else if sc.max < 65_536 {
                    let len = self.read_constrained_int(rule, sc.min as i128, sc.max as i128)? as usize;
                    Ok(OctetStringHeader { len, align_before_bytes: matches!(rule, EncodingRule::Aper) && len > 0 && (sc.max * 8 >= 16) })
                } else {
                    Ok(OctetStringHeader { len: self.read_length_determinant(rule)?, align_before_bytes: false })
                }
            }
            None => Ok(OctetStringHeader { len: self.read_length_determinant(rule)?, align_before_bytes: false }),
        }
    }

    pub fn read_ia5_string_body(&mut self, rule: EncodingRule, header: OctetStringHeader, out: &mut [u8]) -> Result<(), CodecError> {
        if out.len() != header.len { return Err(CodecError::BufferTooSmall); }
        if header.align_before_bytes { self.align_to_octet()?; }
        let char_bits: u32 = match rule { EncodingRule::Uper => 7, EncodingRule::Aper => 8 };
        for slot in out.iter_mut() {
            let ch = self.read_bits(char_bits)?;
            if ch > 127 { return Err(CodecError::ValueOutOfRange); }
            *slot = ch as u8;
        }
        Ok(())
    }

    fn read_alphabet_chars(&mut self, alphabet: &[u8], char_bits: u32, use_raw: bool, out: &mut [u8]) -> Result<(), CodecError> {
        for slot in out.iter_mut() {
            if char_bits == 0 {
                *slot = alphabet[0];
            } else {
                let v = self.read_bits(char_bits)?;
                if use_raw {
                    let b = v as u8;
                    if alphabet_index_of(alphabet, b).is_none() { return Err(CodecError::ValueOutOfRange); }
                    *slot = b;
                } else {
                    let idx = v as usize;
                    *slot = *alphabet.get(idx).ok_or(CodecError::ValueOutOfRange)?;
                }
            }
        }
        Ok(())
    }

    /// Decode a known-multiplier restricted string with ascending permitted `alphabet` (supports fragmentation).
    pub fn read_alphabet_string_into(&mut self, rule: EncodingRule, size: Option<SizeConstraint>, alphabet: &[u8], out: &mut [u8]) -> Result<usize, CodecError> {
        let (char_bits, use_raw) = alphabet_char_params(rule, alphabet)?;
        let mut fragmented = false;
        let mut single_len = 0usize;
        let mut align = false;
        match size {
            Some(sc) => {
                if sc.min > sc.max { return Err(CodecError::InvalidConstraint); }
                if sc.extensible && self.read_bit()? {
                    fragmented = true;
                } else if sc.min == sc.max {
                    if sc.min >= 65_536 { fragmented = true; }
                    else {
                        single_len = sc.min;
                        align = matches!(rule, EncodingRule::Aper) && (sc.min * (char_bits as usize) > 16);
                    }
                } else if sc.max < 65_536 {
                    single_len = self.read_constrained_int(rule, sc.min as i128, sc.max as i128)? as usize;
                    align = matches!(rule, EncodingRule::Aper) && single_len > 0 && (sc.max * (char_bits as usize) >= 16);
                } else { fragmented = true; }
            }
            None => { fragmented = true; }
        }
        if !fragmented {
            if out.len() < single_len { return Err(CodecError::BufferTooSmall); }
            if align { self.align_to_octet()?; }
            self.read_alphabet_chars(alphabet, char_bits, use_raw, &mut out[..single_len])?;
            return Ok(single_len);
        }
        let mut pos = 0usize;
        loop {
            let part = self.read_length_det_part(rule)?;
            if out.len() - pos < part.len { return Err(CodecError::BufferTooSmall); }
            self.read_alphabet_chars(alphabet, char_bits, use_raw, &mut out[pos..pos + part.len])?;
            pos += part.len;
            if !part.fragmented { break; }
        }
        Ok(pos)
    }

    /// Decode a `NumericString` into caller-provided `out` (4 bits/char in both UPER and APER).
    pub fn read_numeric_string_into(&mut self, rule: EncodingRule, size: Option<SizeConstraint>, out: &mut [u8]) -> Result<usize, CodecError> {
        self.read_alphabet_string_into(rule, size, NUMERIC_STRING_ALPHABET, out)
    }

    pub fn read_sequence_of_len(&mut self, rule: EncodingRule, size: Option<SizeConstraint>) -> Result<usize, CodecError> {
        match size {
            Some(sc) => {
                if sc.min > sc.max { return Err(CodecError::InvalidConstraint); }
                if sc.extensible && self.read_bit()? { return self.read_length_determinant(rule); }
                if sc.min == sc.max { Ok(sc.min) }
                else if sc.max < 65_536 { Ok(self.read_constrained_int(rule, sc.min as i128, sc.max as i128)? as usize) }
                else { self.read_length_determinant(rule) }
            }
            None => self.read_length_determinant(rule),
        }
    }

    pub fn skip_open_type(&mut self, rule: EncodingRule) -> Result<(), CodecError> {
        loop {
            let part = self.read_length_det_part(rule)?;
            let bits = part.len.checked_mul(8).ok_or(CodecError::UnexpectedEof)?;
            if bits > self.bits_remaining() { return Err(CodecError::UnexpectedEof); }
            self.bit_pos += bits;
            if !part.fragmented { break; }
        }
        Ok(())
    }

    pub fn skip_sequence_extensions(&mut self, rule: EncodingRule) -> Result<(), CodecError> {
        let count_m1 = self.read_normally_small_nonneg(rule)?;
        if count_m1 >= 128 { return Err(CodecError::TooManyExtensions); }
        let count = (count_m1 as usize) + 1;
        let mut bitmap = 0u128;
        for i in 0..count { if self.read_bit()? { bitmap |= 1u128 << i; } }
        for i in 0..count { if (bitmap & (1u128 << i)) != 0 { self.skip_open_type(rule)?; } }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_string_named_bits_trims_trailing_zeros() {
        for rule in [EncodingRule::Uper, EncodingRule::Aper] {
            let mut buf = [0u8; 8];
            let mut w = BitWriter::new(&mut buf);
            w.write_bit_string(rule, &[0xA0], 4, None, true).unwrap();
            let bytes = w.finish().unwrap();
            let mut r = BitReader::new(bytes);
            let hdr = r.read_bit_string_header(rule, None).unwrap();
            assert_eq!(hdr.bit_len, 3);
            let mut out = [0u8; 1];
            r.read_bit_string_body(hdr, &mut out).unwrap();
            assert_eq!(out[0], 0xA0);
        }
    }

    #[test]
    fn ia5_string_7bit_uper_vs_8bit_aper() {
        let sc = Some(SizeConstraint { min: 1, max: 32, extensible: false });
        let mut ubuf = [0u8; 16];
        let mut uw = BitWriter::new(&mut ubuf);
        uw.write_ia5_string(EncodingRule::Uper, b"HI", sc).unwrap();
        assert_eq!(uw.bit_pos(), 5 + 14);

        let mut abuf = [0u8; 16];
        let mut aw = BitWriter::new(&mut abuf);
        aw.write_ia5_string(EncodingRule::Aper, b"HI", sc).unwrap();
        assert_eq!(aw.bit_pos(), 8 + 16);
        assert_eq!(aw.finish().unwrap(), &[0x08, b'H', b'I']);
    }

    #[test]
    fn utf8_string_roundtrip() {
        for rule in [EncodingRule::Uper, EncodingRule::Aper] {
            let mut buf = [0u8; 32];
            let mut w = BitWriter::new(&mut buf);
            w.write_utf8_string(rule, "caf\u{00e9}").unwrap();
            let bytes = w.finish().unwrap();
            let mut r = BitReader::new(bytes);
            let len = r.read_utf8_string_len(rule).unwrap();
            let mut out = [0u8; 16];
            r.read_bytes_raw(&mut out[..len]).unwrap();
            assert_eq!(core::str::from_utf8(&out[..len]).unwrap(), "caf\u{00e9}");
        }
    }

    #[test]
    fn uper_vs_aper_range_256() {
        let mut ubuf = [0u8; 8];
        let mut uw = BitWriter::new(&mut ubuf);
        uw.write_bit(true).unwrap();
        uw.write_constrained_int(EncodingRule::Uper, 0xA5, 0, 255).unwrap();
        assert_eq!(uw.finish().unwrap(), &[0xD2, 0x80]);

        let mut abuf = [0u8; 8];
        let mut aw = BitWriter::new(&mut abuf);
        aw.write_bit(true).unwrap();
        aw.write_constrained_int(EncodingRule::Aper, 0xA5, 0, 255).unwrap();
        assert_eq!(aw.finish().unwrap(), &[0x80, 0xA5]);
    }

    #[test]
    fn fragmentation_16384_and_16385_roundtrip() {
        let mut src = [0u8; 16_385];
        for (i, b) in src.iter_mut().enumerate() { *b = (i as u8).wrapping_mul(37); }
        let mut wire = [0u8; 16_400];
        let mut out = [0u8; 16_385];

        for rule in [EncodingRule::Uper, EncodingRule::Aper] {
            for n in [16_384usize, 16_385usize] {
                let mut w = BitWriter::new(&mut wire);
                w.write_bit(true).unwrap();
                w.write_fragmented_octets(rule, &src[..n]).unwrap();
                let enc = w.finish().unwrap();
                if matches!(rule, EncodingRule::Aper) {
                    assert_eq!(enc[0], 0x80);
                    assert_eq!(enc[1], 0xC1);
                    assert_eq!(enc[2 + 16_384], if n == 16_384 { 0x00 } else { 0x01 });
                }
                let mut r = BitReader::new(enc);
                assert!(r.read_bit().unwrap());
                let got = r.read_fragmented_octets(rule, &mut out).unwrap();
                assert_eq!(got, n);
                assert_eq!(&out[..n], &src[..n]);
            }
        }
    }

    #[test]
    fn fragmentation_bit_string_and_reject_invalid_multiplier() {
        let mut src = [0u8; 2_049];
        src[0] = 0xA5;
        src[2_047] = 0x5A;
        src[2_048] = 0x80;
        let mut wire = [0u8; 2_064];
        let mut out = [0u8; 2_049];
        for rule in [EncodingRule::Uper, EncodingRule::Aper] {
            let mut w = BitWriter::new(&mut wire);
            w.write_fragmented_bits(rule, &src, 16_385).unwrap();
            let enc = w.finish().unwrap();
            assert_eq!(enc[0], 0xC1);
            let mut r = BitReader::new(enc);
            let bl = r.read_fragmented_bits(rule, &mut out).unwrap();
            assert_eq!(bl, 16_385);
            assert_eq!(out[0], 0xA5);
            assert_eq!(out[2_047], 0x5A);
            assert_eq!(out[2_048], 0x80);
        }
        let mut r0 = BitReader::new(&[0xC0]);
        assert_eq!(r0.read_length_det_part(EncodingRule::Uper), Err(CodecError::NonCanonicalEncoding));
        let mut r5 = BitReader::new(&[0xC5]);
        assert_eq!(r5.read_length_det_part(EncodingRule::Aper), Err(CodecError::NonCanonicalEncoding));
    }

    #[test]
    fn numeric_string_and_from_alphabet_roundtrip() {
        let mut buf = [0u8; 16];
        let mut out = [0u8; 16];
        for rule in [EncodingRule::Uper, EncodingRule::Aper] {
            let mut w = BitWriter::new(&mut buf);
            w.write_numeric_string(rule, b" 019", None).unwrap();
            let enc = w.finish().unwrap();
            // len=4 (0x04), indices: ' '=0, '0'=1, '1'=2, '9'=10 (0xA) -> 0x01, 0x2A
            assert_eq!(enc, &[0x04, 0x01, 0x2A]);
            let mut r = BitReader::new(enc);
            let n = r.read_numeric_string_into(rule, None, &mut out).unwrap();
            assert_eq!(&out[..n], b" 019");
        }
        let mut w_bad = BitWriter::new(&mut buf);
        assert_eq!(w_bad.write_numeric_string(EncodingRule::Uper, b"12A", None), Err(CodecError::ValueOutOfRange));

        let alpha = b"ABCDE";
        let mut ub = [0u8; 8];
        let mut uw = BitWriter::new(&mut ub);
        uw.write_alphabet_string(EncodingRule::Uper, b"AE", Some(SizeConstraint { min: 2, max: 2, extensible: false }), alpha).unwrap();
        assert_eq!(uw.bit_pos(), 6); // 3 bits/char in UPER
        let mut ab = [0u8; 8];
        let mut aw = BitWriter::new(&mut ab);
        aw.write_alphabet_string(EncodingRule::Aper, b"AE", Some(SizeConstraint { min: 2, max: 2, extensible: false }), alpha).unwrap();
        assert_eq!(aw.bit_pos(), 8); // 4 bits/char in APER (next pow2 >= 3)
    }
}
