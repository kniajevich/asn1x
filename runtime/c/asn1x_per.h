#ifndef ASN1X_PER_H
#define ASN1X_PER_H

/* Zero-allocation, strict ISO C99 ITU-T X.691 (UPER & APER) runtime. */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef enum {
    ASN1X_UPER = 0,
    ASN1X_APER = 1
} asn1x_rule_t;

typedef enum {
    ASN1X_OK = 0,
    ASN1X_ERR_BUF_TOO_SMALL,
    ASN1X_ERR_EOF,
    ASN1X_ERR_INVALID_BIT_COUNT,
    ASN1X_ERR_INVALID_CONSTRAINT,
    ASN1X_ERR_OUT_OF_RANGE,
    ASN1X_ERR_NON_ZERO_PAD,
    ASN1X_ERR_NON_CANONICAL,
    ASN1X_ERR_FRAG_UNSUPPORTED,
    ASN1X_ERR_TOO_MANY_EXT,
    ASN1X_ERR_UNSUPPORTED_EXT
} asn1x_err_t;

typedef struct {
    bool has_constraint;
    size_t min;
    size_t max;
    bool extensible;
} asn1x_size_constraint_t;

typedef struct {
    size_t len;
    bool align_before_bytes;
} asn1x_octet_header_t;

typedef struct {
    uint8_t *buf;
    size_t cap_bytes;
    size_t bit_pos;
} asn1x_bitwriter_t;

typedef struct {
    const uint8_t *buf;
    size_t bit_len;
    size_t bit_pos;
} asn1x_bitreader_t;

static inline uint32_t asn1x_min_bits_u64(uint64_t range_m1) {
    uint32_t bits = 0U;
    while (range_m1 > 0U) {
        bits++;
        range_m1 >>= 1;
    }
    return bits;
}

static inline uint32_t asn1x_min_octets_u64(uint64_t val) {
    uint32_t octets = 1U;
    while (val > 0xFFU) {
        octets++;
        val >>= 8;
    }
    return octets;
}

static inline void asn1x_bw_init(asn1x_bitwriter_t *w, uint8_t *buf, size_t cap_bytes) {
    w->buf = buf;
    w->cap_bytes = cap_bytes;
    w->bit_pos = 0U;
}

static inline void asn1x_br_init(asn1x_bitreader_t *r, const uint8_t *buf, size_t len_bytes) {
    r->buf = buf;
    r->bit_len = len_bytes * 8U;
    r->bit_pos = 0U;
}

static inline size_t asn1x_bw_bits_rem(const asn1x_bitwriter_t *w) {
    size_t cap_bits = w->cap_bytes * 8U;
    return (w->bit_pos <= cap_bits) ? (cap_bits - w->bit_pos) : 0U;
}

static inline size_t asn1x_br_bits_rem(const asn1x_bitreader_t *r) {
    return (r->bit_pos <= r->bit_len) ? (r->bit_len - r->bit_pos) : 0U;
}

static inline asn1x_err_t asn1x_write_bit(asn1x_bitwriter_t *w, bool bit) {
    size_t byte_idx = w->bit_pos / 8U;
    if (byte_idx >= w->cap_bytes) {
        return ASN1X_ERR_BUF_TOO_SMALL;
    }
    uint8_t mask = (uint8_t)(1U << (7U - (uint32_t)(w->bit_pos % 8U)));
    if (bit) {
        w->buf[byte_idx] |= mask;
    } else {
        w->buf[byte_idx] &= (uint8_t)(~mask);
    }
    w->bit_pos++;
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_write_bits_u64(asn1x_bitwriter_t *w, uint64_t val, uint32_t count) {
    if (count == 0U) {
        return ASN1X_OK;
    }
    if (count > 64U) {
        return ASN1X_ERR_INVALID_BIT_COUNT;
    }
    if ((size_t)count > asn1x_bw_bits_rem(w)) {
        return ASN1X_ERR_BUF_TOO_SMALL;
    }
    for (uint32_t i = count; i > 0U; i--) {
        asn1x_err_t err = asn1x_write_bit(w, ((val >> (i - 1U)) & 1U) != 0U);
        if (err != ASN1X_OK) {
            return err;
        }
    }
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_write_bytes_raw(asn1x_bitwriter_t *w, const uint8_t *data, size_t len) {
    if (len > asn1x_bw_bits_rem(w) / 8U) {
        return ASN1X_ERR_BUF_TOO_SMALL;
    }
    for (size_t i = 0U; i < len; i++) {
        asn1x_err_t err = asn1x_write_bits_u64(w, (uint64_t)data[i], 8U);
        if (err != ASN1X_OK) {
            return err;
        }
    }
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_align_write(asn1x_bitwriter_t *w) {
    size_t rem = w->bit_pos % 8U;
    if (rem != 0U) {
        return asn1x_write_bits_u64(w, 0U, (uint32_t)(8U - rem));
    }
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_bw_finish(asn1x_bitwriter_t *w, size_t *out_len) {
    asn1x_err_t err = asn1x_align_write(w);
    if (err != ASN1X_OK) {
        return err;
    }
    *out_len = w->bit_pos / 8U;
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_read_bit(asn1x_bitreader_t *r, bool *out) {
    if (r->bit_pos >= r->bit_len) {
        return ASN1X_ERR_EOF;
    }
    size_t byte_idx = r->bit_pos / 8U;
    uint32_t shift = 7U - (uint32_t)(r->bit_pos % 8U);
    *out = ((r->buf[byte_idx] >> shift) & 1U) != 0U;
    r->bit_pos++;
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_read_bits_u64(asn1x_bitreader_t *r, uint32_t count, uint64_t *out) {
    if (count == 0U) {
        *out = 0U;
        return ASN1X_OK;
    }
    if (count > 64U) {
        return ASN1X_ERR_INVALID_BIT_COUNT;
    }
    if ((size_t)count > asn1x_br_bits_rem(r)) {
        return ASN1X_ERR_EOF;
    }
    uint64_t acc = 0U;
    for (uint32_t i = 0U; i < count; i++) {
        bool b = false;
        asn1x_err_t err = asn1x_read_bit(r, &b);
        if (err != ASN1X_OK) {
            return err;
        }
        acc = (acc << 1) | (uint64_t)(b ? 1U : 0U);
    }
    *out = acc;
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_read_bytes_raw(asn1x_bitreader_t *r, uint8_t *out, size_t len) {
    if (len > asn1x_br_bits_rem(r) / 8U) {
        return ASN1X_ERR_EOF;
    }
    for (size_t i = 0U; i < len; i++) {
        uint64_t v = 0U;
        asn1x_err_t err = asn1x_read_bits_u64(r, 8U, &v);
        if (err != ASN1X_OK) {
            return err;
        }
        out[i] = (uint8_t)v;
    }
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_align_read(asn1x_bitreader_t *r) {
    size_t rem = r->bit_pos % 8U;
    if (rem != 0U) {
        uint64_t pad = 0U;
        asn1x_err_t err = asn1x_read_bits_u64(r, (uint32_t)(8U - rem), &pad);
        if (err != ASN1X_OK) {
            return err;
        }
        if (pad != 0U) {
            return ASN1X_ERR_NON_ZERO_PAD;
        }
    }
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_write_constrained_i64(
    asn1x_bitwriter_t *w,
    asn1x_rule_t rule,
    int64_t value,
    int64_t lb,
    int64_t ub
) {
    if (lb > ub) {
        return ASN1X_ERR_INVALID_CONSTRAINT;
    }
    if (value < lb || value > ub) {
        return ASN1X_ERR_OUT_OF_RANGE;
    }
    uint64_t range_m1 = (uint64_t)ub - (uint64_t)lb;
    if (range_m1 == 0U) {
        return ASN1X_OK;
    }
    uint64_t offset = (uint64_t)value - (uint64_t)lb;

    if (rule == ASN1X_UPER) {
        return asn1x_write_bits_u64(w, offset, asn1x_min_bits_u64(range_m1));
    }
    if (range_m1 < 255U) {
        return asn1x_write_bits_u64(w, offset, asn1x_min_bits_u64(range_m1));
    }
    if (range_m1 == 255U) {
        asn1x_err_t err = asn1x_align_write(w);
        if (err != ASN1X_OK) return err;
        return asn1x_write_bits_u64(w, offset, 8U);
    }
    if (range_m1 <= 65535U) {
        asn1x_err_t err = asn1x_align_write(w);
        if (err != ASN1X_OK) return err;
        return asn1x_write_bits_u64(w, offset, 16U);
    }
    uint32_t max_octets = (asn1x_min_bits_u64(range_m1) + 7U) / 8U;
    uint32_t needed = asn1x_min_octets_u64(offset);
    asn1x_err_t err = asn1x_write_constrained_i64(w, rule, (int64_t)needed, 1, (int64_t)max_octets);
    if (err != ASN1X_OK) return err;
    err = asn1x_align_write(w);
    if (err != ASN1X_OK) return err;
    return asn1x_write_bits_u64(w, offset, needed * 8U);
}

static inline asn1x_err_t asn1x_read_constrained_i64(
    asn1x_bitreader_t *r,
    asn1x_rule_t rule,
    int64_t lb,
    int64_t ub,
    int64_t *out
) {
    if (lb > ub) {
        return ASN1X_ERR_INVALID_CONSTRAINT;
    }
    uint64_t range_m1 = (uint64_t)ub - (uint64_t)lb;
    if (range_m1 == 0U) {
        *out = lb;
        return ASN1X_OK;
    }
    uint64_t offset = 0U;
    asn1x_err_t err = ASN1X_OK;

    if (rule == ASN1X_UPER) {
        err = asn1x_read_bits_u64(r, asn1x_min_bits_u64(range_m1), &offset);
    } else if (range_m1 < 255U) {
        err = asn1x_read_bits_u64(r, asn1x_min_bits_u64(range_m1), &offset);
    } else if (range_m1 == 255U) {
        err = asn1x_align_read(r);
        if (err == ASN1X_OK) err = asn1x_read_bits_u64(r, 8U, &offset);
    } else if (range_m1 <= 65535U) {
        err = asn1x_align_read(r);
        if (err == ASN1X_OK) err = asn1x_read_bits_u64(r, 16U, &offset);
    } else {
        uint32_t max_octets = (asn1x_min_bits_u64(range_m1) + 7U) / 8U;
        int64_t needed_i = 0;
        err = asn1x_read_constrained_i64(r, rule, 1, (int64_t)max_octets, &needed_i);
        if (err == ASN1X_OK) err = asn1x_align_read(r);
        if (err == ASN1X_OK) {
            uint32_t needed = (uint32_t)needed_i;
            err = asn1x_read_bits_u64(r, needed * 8U, &offset);
            if (err == ASN1X_OK && asn1x_min_octets_u64(offset) != needed) {
                return ASN1X_ERR_NON_CANONICAL;
            }
        }
    }
    if (err != ASN1X_OK) {
        return err;
    }
    if (offset > range_m1) {
        return ASN1X_ERR_OUT_OF_RANGE;
    }
    *out = (int64_t)((uint64_t)lb + offset);
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_write_length_determinant(
    asn1x_bitwriter_t *w,
    asn1x_rule_t rule,
    size_t len
) {
    if (rule == ASN1X_APER) {
        asn1x_err_t err = asn1x_align_write(w);
        if (err != ASN1X_OK) return err;
    }
    if (len < 128U) {
        asn1x_err_t err = asn1x_write_bit(w, false);
        if (err != ASN1X_OK) return err;
        return asn1x_write_bits_u64(w, (uint64_t)len, 7U);
    }
    if (len <= 16383U) {
        asn1x_err_t err = asn1x_write_bits_u64(w, 2U, 2U);
        if (err != ASN1X_OK) return err;
        return asn1x_write_bits_u64(w, (uint64_t)len, 14U);
    }
    return ASN1X_ERR_FRAG_UNSUPPORTED;
}

static inline asn1x_err_t asn1x_read_length_determinant(
    asn1x_bitreader_t *r,
    asn1x_rule_t rule,
    size_t *out_len
) {
    if (rule == ASN1X_APER) {
        asn1x_err_t err = asn1x_align_read(r);
        if (err != ASN1X_OK) return err;
    }
    bool b0 = false;
    asn1x_err_t err = asn1x_read_bit(r, &b0);
    if (err != ASN1X_OK) return err;
    if (!b0) {
        uint64_t v = 0U;
        err = asn1x_read_bits_u64(r, 7U, &v);
        if (err != ASN1X_OK) return err;
        *out_len = (size_t)v;
        return ASN1X_OK;
    }
    bool b1 = false;
    err = asn1x_read_bit(r, &b1);
    if (err != ASN1X_OK) return err;
    if (!b1) {
        uint64_t v = 0U;
        err = asn1x_read_bits_u64(r, 14U, &v);
        if (err != ASN1X_OK) return err;
        if (v < 128U) {
            return ASN1X_ERR_NON_CANONICAL;
        }
        *out_len = (size_t)v;
        return ASN1X_OK;
    }
    return ASN1X_ERR_FRAG_UNSUPPORTED;
}

static inline asn1x_err_t asn1x_write_unconstrained_i64(
    asn1x_bitwriter_t *w,
    asn1x_rule_t rule,
    int64_t value
) {
    uint64_t uval = (uint64_t)value;
    uint8_t bytes[8];
    for (size_t i = 0U; i < 8U; i++) {
        bytes[i] = (uint8_t)(uval >> (56U - (uint32_t)(i * 8U)));
    }
    size_t start = 0U;
    while (start < 7U) {
        uint8_t cur = bytes[start];
        uint8_t next_msb = (uint8_t)(bytes[start + 1U] & 0x80U);
        if ((cur == 0x00U && next_msb == 0U) || (cur == 0xFFU && next_msb != 0U)) {
            start++;
        } else {
            break;
        }
    }
    size_t len = 8U - start;
    asn1x_err_t err = asn1x_write_length_determinant(w, rule, len);
    if (err != ASN1X_OK) return err;
    return asn1x_write_bytes_raw(w, &bytes[start], len);
}

static inline asn1x_err_t asn1x_read_unconstrained_i64(
    asn1x_bitreader_t *r,
    asn1x_rule_t rule,
    int64_t *out
) {
    size_t len = 0U;
    asn1x_err_t err = asn1x_read_length_determinant(r, rule, &len);
    if (err != ASN1X_OK) return err;
    if (len == 0U || len > 8U) {
        return ASN1X_ERR_NON_CANONICAL;
    }
    uint8_t bytes[8];
    size_t start = 8U - len;
    err = asn1x_read_bytes_raw(r, &bytes[start], len);
    if (err != ASN1X_OK) return err;
    if (len > 1U) {
        uint8_t b0 = bytes[start];
        uint8_t b1_msb = (uint8_t)(bytes[start + 1U] & 0x80U);
        if ((b0 == 0x00U && b1_msb == 0U) || (b0 == 0xFFU && b1_msb != 0U)) {
            return ASN1X_ERR_NON_CANONICAL;
        }
    }
    uint8_t fill = ((bytes[start] & 0x80U) != 0U) ? 0xFFU : 0x00U;
    for (size_t i = 0U; i < start; i++) {
        bytes[i] = fill;
    }
    uint64_t uval = 0U;
    for (size_t i = 0U; i < 8U; i++) {
        uval = (uval << 8) | (uint64_t)bytes[i];
    }
    *out = (int64_t)uval;
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_write_extensible_constrained_i64(
    asn1x_bitwriter_t *w,
    asn1x_rule_t rule,
    int64_t value,
    int64_t lb,
    int64_t ub
) {
    if (lb > ub) {
        return ASN1X_ERR_INVALID_CONSTRAINT;
    }
    if (value >= lb && value <= ub) {
        asn1x_err_t err = asn1x_write_bit(w, false);
        if (err != ASN1X_OK) return err;
        return asn1x_write_constrained_i64(w, rule, value, lb, ub);
    }
    asn1x_err_t err = asn1x_write_bit(w, true);
    if (err != ASN1X_OK) return err;
    return asn1x_write_unconstrained_i64(w, rule, value);
}

static inline asn1x_err_t asn1x_read_extensible_constrained_i64(
    asn1x_bitreader_t *r,
    asn1x_rule_t rule,
    int64_t lb,
    int64_t ub,
    int64_t *out
) {
    if (lb > ub) {
        return ASN1X_ERR_INVALID_CONSTRAINT;
    }
    bool is_ext = false;
    asn1x_err_t err = asn1x_read_bit(r, &is_ext);
    if (err != ASN1X_OK) return err;
    if (!is_ext) {
        return asn1x_read_constrained_i64(r, rule, lb, ub, out);
    }
    return asn1x_read_unconstrained_i64(r, rule, out);
}

static inline asn1x_err_t asn1x_write_normally_small_nonneg(
    asn1x_bitwriter_t *w,
    asn1x_rule_t rule,
    uint64_t value
) {
    if (value <= 63U) {
        asn1x_err_t err = asn1x_write_bit(w, false);
        if (err != ASN1X_OK) return err;
        return asn1x_write_bits_u64(w, value, 6U);
    }
    asn1x_err_t err = asn1x_write_bit(w, true);
    if (err != ASN1X_OK) return err;
    uint32_t octets = asn1x_min_octets_u64(value);
    err = asn1x_write_length_determinant(w, rule, (size_t)octets);
    if (err != ASN1X_OK) return err;
    return asn1x_write_bits_u64(w, value, octets * 8U);
}

static inline asn1x_err_t asn1x_read_normally_small_nonneg(
    asn1x_bitreader_t *r,
    asn1x_rule_t rule,
    uint64_t *out
) {
    bool large = false;
    asn1x_err_t err = asn1x_read_bit(r, &large);
    if (err != ASN1X_OK) return err;
    if (!large) {
        return asn1x_read_bits_u64(r, 6U, out);
    }
    size_t octets = 0U;
    err = asn1x_read_length_determinant(r, rule, &octets);
    if (err != ASN1X_OK) return err;
    if (octets == 0U || octets > 8U) {
        return ASN1X_ERR_NON_CANONICAL;
    }
    uint64_t val = 0U;
    err = asn1x_read_bits_u64(r, (uint32_t)(octets * 8U), &val);
    if (err != ASN1X_OK) return err;
    if (asn1x_min_octets_u64(val) != (uint32_t)octets || val <= 63U) {
        return ASN1X_ERR_NON_CANONICAL;
    }
    *out = val;
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_write_octet_string(
    asn1x_bitwriter_t *w,
    asn1x_rule_t rule,
    const uint8_t *data,
    size_t len,
    asn1x_size_constraint_t sc
) {
    if (sc.has_constraint) {
        if (sc.min > sc.max) {
            return ASN1X_ERR_INVALID_CONSTRAINT;
        }
        if (sc.extensible) {
            if (len >= sc.min && len <= sc.max) {
                asn1x_err_t err = asn1x_write_bit(w, false);
                if (err != ASN1X_OK) return err;
            } else {
                asn1x_err_t err = asn1x_write_bit(w, true);
                if (err != ASN1X_OK) return err;
                err = asn1x_write_length_determinant(w, rule, len);
                if (err != ASN1X_OK) return err;
                return asn1x_write_bytes_raw(w, data, len);
            }
        } else if (len < sc.min || len > sc.max) {
            return ASN1X_ERR_OUT_OF_RANGE;
        }
        if (sc.min == sc.max) {
            if (sc.min == 0U) {
                return ASN1X_OK;
            }
            if (sc.min <= 2U) {
                return asn1x_write_bytes_raw(w, data, len);
            }
            if (sc.min < 65536U) {
                if (rule == ASN1X_APER) {
                    asn1x_err_t err = asn1x_align_write(w);
                    if (err != ASN1X_OK) return err;
                }
                return asn1x_write_bytes_raw(w, data, len);
            }
            return ASN1X_ERR_FRAG_UNSUPPORTED;
        }
        if (sc.max < 65536U) {
            asn1x_err_t err = asn1x_write_constrained_i64(w, rule, (int64_t)len, (int64_t)sc.min, (int64_t)sc.max);
            if (err != ASN1X_OK) return err;
            if (rule == ASN1X_APER && len > 0U) {
                err = asn1x_align_write(w);
                if (err != ASN1X_OK) return err;
            }
            return asn1x_write_bytes_raw(w, data, len);
        }
    }
    asn1x_err_t err = asn1x_write_length_determinant(w, rule, len);
    if (err != ASN1X_OK) return err;
    return asn1x_write_bytes_raw(w, data, len);
}

static inline asn1x_err_t asn1x_read_octet_string(
    asn1x_bitreader_t *r,
    asn1x_rule_t rule,
    asn1x_size_constraint_t sc,
    uint8_t *out,
    size_t cap,
    size_t *out_len
) {
    asn1x_octet_header_t hdr;
    hdr.len = 0U;
    hdr.align_before_bytes = false;

    if (sc.has_constraint) {
        if (sc.min > sc.max) {
            return ASN1X_ERR_INVALID_CONSTRAINT;
        }
        bool handled_ext = false;
        if (sc.extensible) {
            bool is_ext = false;
            asn1x_err_t err = asn1x_read_bit(r, &is_ext);
            if (err != ASN1X_OK) return err;
            if (is_ext) {
                err = asn1x_read_length_determinant(r, rule, &hdr.len);
                if (err != ASN1X_OK) return err;
                handled_ext = true;
            }
        }
        if (!handled_ext) {
            if (sc.min == sc.max) {
                if (sc.min >= 65536U) {
                    return ASN1X_ERR_FRAG_UNSUPPORTED;
                }
                hdr.len = sc.min;
                hdr.align_before_bytes = (rule == ASN1X_APER) && (sc.min > 2U);
            } else if (sc.max < 65536U) {
                int64_t l = 0;
                asn1x_err_t err = asn1x_read_constrained_i64(r, rule, (int64_t)sc.min, (int64_t)sc.max, &l);
                if (err != ASN1X_OK) return err;
                hdr.len = (size_t)l;
                hdr.align_before_bytes = (rule == ASN1X_APER) && (hdr.len > 0U);
            } else {
                asn1x_err_t err = asn1x_read_length_determinant(r, rule, &hdr.len);
                if (err != ASN1X_OK) return err;
            }
        }
    } else {
        asn1x_err_t err = asn1x_read_length_determinant(r, rule, &hdr.len);
        if (err != ASN1X_OK) return err;
    }

    if (hdr.len > cap) {
        return ASN1X_ERR_BUF_TOO_SMALL;
    }
    if (hdr.align_before_bytes) {
        asn1x_err_t err = asn1x_align_read(r);
        if (err != ASN1X_OK) return err;
    }
    asn1x_err_t err = asn1x_read_bytes_raw(r, out, hdr.len);
    if (err != ASN1X_OK) return err;
    *out_len = hdr.len;
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_write_sequence_of_len(
    asn1x_bitwriter_t *w,
    asn1x_rule_t rule,
    size_t len,
    asn1x_size_constraint_t sc
) {
    if (sc.has_constraint) {
        if (sc.min > sc.max) {
            return ASN1X_ERR_INVALID_CONSTRAINT;
        }
        if (sc.extensible) {
            if (len >= sc.min && len <= sc.max) {
                asn1x_err_t err = asn1x_write_bit(w, false);
                if (err != ASN1X_OK) return err;
            } else {
                asn1x_err_t err = asn1x_write_bit(w, true);
                if (err != ASN1X_OK) return err;
                return asn1x_write_length_determinant(w, rule, len);
            }
        } else if (len < sc.min || len > sc.max) {
            return ASN1X_ERR_OUT_OF_RANGE;
        }
        if (sc.min == sc.max) {
            return ASN1X_OK;
        }
        if (sc.max < 65536U) {
            return asn1x_write_constrained_i64(w, rule, (int64_t)len, (int64_t)sc.min, (int64_t)sc.max);
        }
    }
    return asn1x_write_length_determinant(w, rule, len);
}

static inline asn1x_err_t asn1x_read_sequence_of_len(
    asn1x_bitreader_t *r,
    asn1x_rule_t rule,
    asn1x_size_constraint_t sc,
    size_t *out_len
) {
    if (sc.has_constraint) {
        if (sc.min > sc.max) {
            return ASN1X_ERR_INVALID_CONSTRAINT;
        }
        if (sc.extensible) {
            bool is_ext = false;
            asn1x_err_t err = asn1x_read_bit(r, &is_ext);
            if (err != ASN1X_OK) return err;
            if (is_ext) {
                return asn1x_read_length_determinant(r, rule, out_len);
            }
        }
        if (sc.min == sc.max) {
            *out_len = sc.min;
            return ASN1X_OK;
        }
        if (sc.max < 65536U) {
            int64_t l = 0;
            asn1x_err_t err = asn1x_read_constrained_i64(r, rule, (int64_t)sc.min, (int64_t)sc.max, &l);
            if (err != ASN1X_OK) return err;
            *out_len = (size_t)l;
            return ASN1X_OK;
        }
    }
    return asn1x_read_length_determinant(r, rule, out_len);
}

static inline asn1x_err_t asn1x_skip_open_type(asn1x_bitreader_t *r, asn1x_rule_t rule) {
    size_t len = 0U;
    asn1x_err_t err = asn1x_read_length_determinant(r, rule, &len);
    if (err != ASN1X_OK) return err;
    if (len > asn1x_br_bits_rem(r) / 8U) {
        return ASN1X_ERR_EOF;
    }
    r->bit_pos += len * 8U;
    return ASN1X_OK;
}

static inline asn1x_err_t asn1x_skip_sequence_extensions(asn1x_bitreader_t *r, asn1x_rule_t rule) {
    uint64_t count_m1 = 0U;
    asn1x_err_t err = asn1x_read_normally_small_nonneg(r, rule, &count_m1);
    if (err != ASN1X_OK) return err;
    if (count_m1 >= 64U) {
        return ASN1X_ERR_TOO_MANY_EXT;
    }
    uint32_t count = (uint32_t)count_m1 + 1U;
    uint64_t bitmap = 0U;
    for (uint32_t i = 0U; i < count; i++) {
        bool present = false;
        err = asn1x_read_bit(r, &present);
        if (err != ASN1X_OK) return err;
        if (present) {
            bitmap |= (1ULL << i);
        }
    }
    for (uint32_t i = 0U; i < count; i++) {
        if ((bitmap & (1ULL << i)) != 0U) {
            err = asn1x_skip_open_type(r, rule);
            if (err != ASN1X_OK) return err;
        }
    }
    return ASN1X_OK;
}

#endif /* ASN1X_PER_H */
