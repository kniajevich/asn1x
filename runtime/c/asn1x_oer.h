#ifndef ASN1X_OER_H
#define ASN1X_OER_H

/* Zero-allocation, strict ISO C99 ITU-T X.696 (OER / COER) runtime. */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef enum {
    ASN1X_OER_OK = 0,
    ASN1X_OER_ERR_BUF_TOO_SMALL,
    ASN1X_OER_ERR_EOF,
    ASN1X_OER_ERR_INVALID_CONSTRAINT,
    ASN1X_OER_ERR_OUT_OF_RANGE,
    ASN1X_OER_ERR_NON_CANONICAL,
    ASN1X_OER_ERR_INVALID_TAG,
    ASN1X_OER_ERR_UNSUPPORTED_LEN
} asn1x_oer_err_t;

typedef struct {
    uint8_t *buf;
    size_t cap;
    size_t pos;
} asn1x_oer_writer_t;

typedef struct {
    const uint8_t *buf;
    size_t len;
    size_t pos;
} asn1x_oer_reader_t;

static inline void asn1x_ow_init(asn1x_oer_writer_t *w, uint8_t *buf, size_t cap) {
    w->buf = buf; w->cap = cap; w->pos = 0U;
}

static inline void asn1x_or_init(asn1x_oer_reader_t *r, const uint8_t *buf, size_t len) {
    r->buf = buf; r->len = len; r->pos = 0U;
}

static inline size_t asn1x_oer_min_unsigned_be(uint64_t val, uint8_t out[8]) {
    for (size_t i = 0U; i < 8U; i++) out[i] = (uint8_t)(val >> (56U - (uint32_t)(i * 8U)));
    size_t start = 0U;
    while (start < 7U && out[start] == 0U) start++;
    return start;
}

static inline size_t asn1x_oer_min_signed_be(int64_t val, uint8_t out[8]) {
    uint64_t uval = (uint64_t)val;
    for (size_t i = 0U; i < 8U; i++) out[i] = (uint8_t)(uval >> (56U - (uint32_t)(i * 8U)));
    size_t start = 0U;
    while (start < 7U) {
        uint8_t cur = out[start];
        uint8_t nm = (uint8_t)(out[start + 1U] & 0x80U);
        if ((cur == 0x00U && nm == 0U) || (cur == 0xFFU && nm != 0U)) start++;
        else break;
    }
    return start;
}

static inline size_t asn1x_oer_fixed_width(int64_t lb, int64_t ub, bool *is_signed) {
    if (lb >= 0) {
        uint64_t u = (uint64_t)ub;
        *is_signed = false;
        if (u <= 0xFFU) return 1U;
        if (u <= 0xFFFFU) return 2U;
        if (u <= 0xFFFFFFFFU) return 4U;
        return 8U;
    }
    *is_signed = true;
    if (lb >= -128 && ub <= 127) return 1U;
    if (lb >= -32768 && ub <= 32767) return 2U;
    if (lb >= (-2147483647LL - 1LL) && ub <= 2147483647LL) return 4U;
    return 8U;
}

static inline asn1x_oer_err_t asn1x_oer_write_u8(asn1x_oer_writer_t *w, uint8_t b) {
    if (w->pos >= w->cap) return ASN1X_OER_ERR_BUF_TOO_SMALL;
    w->buf[w->pos++] = b;
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_write_bytes(asn1x_oer_writer_t *w, const uint8_t *data, size_t len) {
    if (len > w->cap - w->pos) return ASN1X_OER_ERR_BUF_TOO_SMALL;
    if (len > 0U) memcpy(&w->buf[w->pos], data, len);
    w->pos += len;
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_read_u8(asn1x_oer_reader_t *r, uint8_t *out) {
    if (r->pos >= r->len) return ASN1X_OER_ERR_EOF;
    *out = r->buf[r->pos++];
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_read_bytes(asn1x_oer_reader_t *r, uint8_t *out, size_t len) {
    if (len > r->len - r->pos) return ASN1X_OER_ERR_EOF;
    if (len > 0U) memcpy(out, &r->buf[r->pos], len);
    r->pos += len;
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_write_bool(asn1x_oer_writer_t *w, bool val) {
    return asn1x_oer_write_u8(w, val ? 0xFFU : 0x00U);
}

static inline asn1x_oer_err_t asn1x_oer_read_bool(asn1x_oer_reader_t *r, bool *out) {
    uint8_t b = 0U;
    asn1x_oer_err_t err = asn1x_oer_read_u8(r, &b);
    if (err != ASN1X_OER_OK) return err;
    if (b == 0x00U) { *out = false; return ASN1X_OER_OK; }
    if (b == 0xFFU) { *out = true; return ASN1X_OER_OK; }
    return ASN1X_OER_ERR_NON_CANONICAL;
}

static inline asn1x_oer_err_t asn1x_oer_write_length(asn1x_oer_writer_t *w, size_t len) {
    if (len <= 127U) return asn1x_oer_write_u8(w, (uint8_t)len);
    uint8_t tmp[8];
    size_t start = asn1x_oer_min_unsigned_be((uint64_t)len, tmp);
    size_t count = 8U - start;
    asn1x_oer_err_t err = asn1x_oer_write_u8(w, (uint8_t)(0x80U | (uint8_t)count));
    return (err != ASN1X_OER_OK) ? err : asn1x_oer_write_bytes(w, &tmp[start], count);
}

static inline asn1x_oer_err_t asn1x_oer_read_length(asn1x_oer_reader_t *r, size_t *out) {
    uint8_t first = 0U;
    asn1x_oer_err_t err = asn1x_oer_read_u8(r, &first);
    if (err != ASN1X_OER_OK) return err;
    if ((first & 0x80U) == 0U) { *out = (size_t)first; return ASN1X_OER_OK; }
    size_t count = (size_t)(first & 0x7FU);
    if (count == 0U || count > sizeof(size_t)) return ASN1X_OER_ERR_UNSUPPORTED_LEN;
    size_t val = 0U;
    for (size_t i = 0U; i < count; i++) {
        uint8_t b = 0U;
        err = asn1x_oer_read_u8(r, &b);
        if (err != ASN1X_OER_OK) return err;
        val = (val << 8) | (size_t)b;
    }
    if (val <= 127U) return ASN1X_OER_ERR_NON_CANONICAL;
    *out = val;
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_write_var_signed_i64(asn1x_oer_writer_t *w, int64_t val) {
    uint8_t tmp[8];
    size_t start = asn1x_oer_min_signed_be(val, tmp);
    size_t count = 8U - start;
    asn1x_oer_err_t err = asn1x_oer_write_length(w, count);
    return (err != ASN1X_OER_OK) ? err : asn1x_oer_write_bytes(w, &tmp[start], count);
}

static inline asn1x_oer_err_t asn1x_oer_read_var_signed_i64(asn1x_oer_reader_t *r, int64_t *out) {
    size_t len = 0U;
    asn1x_oer_err_t err = asn1x_oer_read_length(r, &len);
    if (err != ASN1X_OER_OK) return err;
    if (len == 0U || len > 8U) return ASN1X_OER_ERR_NON_CANONICAL;
    uint8_t tmp[8];
    size_t start = 8U - len;
    err = asn1x_oer_read_bytes(r, &tmp[start], len);
    if (err != ASN1X_OER_OK) return err;
    if (len > 1U) {
        uint8_t b0 = tmp[start];
        uint8_t bm = (uint8_t)(tmp[start + 1U] & 0x80U);
        if ((b0 == 0x00U && bm == 0U) || (b0 == 0xFFU && bm != 0U)) return ASN1X_OER_ERR_NON_CANONICAL;
    }
    uint8_t fill = ((tmp[start] & 0x80U) != 0U) ? 0xFFU : 0x00U;
    for (size_t i = 0U; i < start; i++) tmp[i] = fill;
    uint64_t uval = 0U;
    for (size_t i = 0U; i < 8U; i++) uval = (uval << 8) | (uint64_t)tmp[i];
    *out = (int64_t)uval;
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_write_constrained_i64(asn1x_oer_writer_t *w, int64_t val, int64_t lb, int64_t ub, bool ext) {
    if (lb > ub) return ASN1X_OER_ERR_INVALID_CONSTRAINT;
    if (ext) return asn1x_oer_write_var_signed_i64(w, val);
    if (val < lb || val > ub) return ASN1X_OER_ERR_OUT_OF_RANGE;
    bool is_signed = false;
    size_t width = asn1x_oer_fixed_width(lb, ub, &is_signed);
    uint64_t uval = (uint64_t)val;
    uint8_t tmp[8];
    for (size_t i = 0U; i < 8U; i++) tmp[i] = (uint8_t)(uval >> (56U - (uint32_t)(i * 8U)));
    return asn1x_oer_write_bytes(w, &tmp[8U - width], width);
}

static inline asn1x_oer_err_t asn1x_oer_read_constrained_i64(asn1x_oer_reader_t *r, int64_t lb, int64_t ub, bool ext, int64_t *out) {
    if (lb > ub) return ASN1X_OER_ERR_INVALID_CONSTRAINT;
    if (ext) return asn1x_oer_read_var_signed_i64(r, out);
    bool is_signed = false;
    size_t width = asn1x_oer_fixed_width(lb, ub, &is_signed);
    uint8_t tmp[8];
    size_t start = 8U - width;
    asn1x_oer_err_t err = asn1x_oer_read_bytes(r, &tmp[start], width);
    if (err != ASN1X_OER_OK) return err;
    uint8_t fill = (is_signed && ((tmp[start] & 0x80U) != 0U)) ? 0xFFU : 0x00U;
    for (size_t i = 0U; i < start; i++) tmp[i] = fill;
    uint64_t uval = 0U;
    for (size_t i = 0U; i < 8U; i++) uval = (uval << 8) | (uint64_t)tmp[i];
    int64_t val = (int64_t)uval;
    if (val < lb || val > ub) return ASN1X_OER_ERR_OUT_OF_RANGE;
    *out = val;
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_write_constrained_u64(asn1x_oer_writer_t *w, uint64_t val, uint64_t lb, uint64_t ub) {
    if (lb > ub) return ASN1X_OER_ERR_INVALID_CONSTRAINT;
    if (val < lb || val > ub) return ASN1X_OER_ERR_OUT_OF_RANGE;
    size_t width = (ub <= 0xFFU) ? 1U : (ub <= 0xFFFFU) ? 2U : (ub <= 0xFFFFFFFFU) ? 4U : 8U;
    uint8_t tmp[8];
    for (size_t i = 0U; i < 8U; i++) tmp[i] = (uint8_t)(val >> (56U - (uint32_t)(i * 8U)));
    return asn1x_oer_write_bytes(w, &tmp[8U - width], width);
}

static inline asn1x_oer_err_t asn1x_oer_read_constrained_u64(asn1x_oer_reader_t *r, uint64_t lb, uint64_t ub, uint64_t *out) {
    if (lb > ub) return ASN1X_OER_ERR_INVALID_CONSTRAINT;
    size_t width = (ub <= 0xFFU) ? 1U : (ub <= 0xFFFFU) ? 2U : (ub <= 0xFFFFFFFFU) ? 4U : 8U;
    uint8_t tmp[8];
    size_t start = 8U - width;
    asn1x_oer_err_t err = asn1x_oer_read_bytes(r, &tmp[start], width);
    if (err != ASN1X_OER_OK) return err;
    for (size_t i = 0U; i < start; i++) tmp[i] = 0U;
    uint64_t val = 0U;
    for (size_t i = 0U; i < 8U; i++) val = (val << 8) | (uint64_t)tmp[i];
    if (val < lb || val > ub) return ASN1X_OER_ERR_OUT_OF_RANGE;
    *out = val;
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_write_enum(asn1x_oer_writer_t *w, int64_t val) {
    if (val >= 0 && val <= 127) return asn1x_oer_write_u8(w, (uint8_t)val);
    uint8_t tmp[8];
    size_t start = asn1x_oer_min_signed_be(val, tmp);
    size_t count = 8U - start;
    asn1x_oer_err_t err = asn1x_oer_write_u8(w, (uint8_t)(0x80U | (uint8_t)count));
    return (err != ASN1X_OER_OK) ? err : asn1x_oer_write_bytes(w, &tmp[start], count);
}

static inline asn1x_oer_err_t asn1x_oer_read_enum(asn1x_oer_reader_t *r, int64_t *out) {
    uint8_t first = 0U;
    asn1x_oer_err_t err = asn1x_oer_read_u8(r, &first);
    if (err != ASN1X_OER_OK) return err;
    if ((first & 0x80U) == 0U) { *out = (int64_t)first; return ASN1X_OER_OK; }
    size_t count = (size_t)(first & 0x7FU);
    if (count == 0U || count > 8U) return ASN1X_OER_ERR_NON_CANONICAL;
    uint8_t tmp[8];
    size_t start = 8U - count;
    err = asn1x_oer_read_bytes(r, &tmp[start], count);
    if (err != ASN1X_OER_OK) return err;
    uint8_t fill = ((tmp[start] & 0x80U) != 0U) ? 0xFFU : 0x00U;
    for (size_t i = 0U; i < start; i++) tmp[i] = fill;
    uint64_t uval = 0U;
    for (size_t i = 0U; i < 8U; i++) uval = (uval << 8) | (uint64_t)tmp[i];
    int64_t val = (int64_t)uval;
    if (val >= 0 && val <= 127) return ASN1X_OER_ERR_NON_CANONICAL;
    *out = val;
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_write_octet_string(asn1x_oer_writer_t *w, const uint8_t *data, size_t len, bool is_fixed, size_t fixed_len) {
    if (is_fixed) {
        if (len != fixed_len) return ASN1X_OER_ERR_OUT_OF_RANGE;
        return asn1x_oer_write_bytes(w, data, len);
    }
    asn1x_oer_err_t err = asn1x_oer_write_length(w, len);
    return (err != ASN1X_OER_OK) ? err : asn1x_oer_write_bytes(w, data, len);
}

static inline asn1x_oer_err_t asn1x_oer_read_octet_string(asn1x_oer_reader_t *r, uint8_t *out, size_t cap, size_t *out_len, bool is_fixed, size_t fixed_len) {
    size_t len = fixed_len;
    if (!is_fixed) { asn1x_oer_err_t err = asn1x_oer_read_length(r, &len); if (err != ASN1X_OER_OK) return err; }
    if (len > cap) return ASN1X_OER_ERR_BUF_TOO_SMALL;
    asn1x_oer_err_t err = asn1x_oer_read_bytes(r, out, len);
    if (err == ASN1X_OER_OK) *out_len = len;
    return err;
}

static inline asn1x_oer_err_t asn1x_oer_write_bit_string(asn1x_oer_writer_t *w, const uint8_t *data, size_t bit_len, bool is_fixed, size_t fixed_bits) {
    size_t nbytes = (bit_len + 7U) / 8U;
    if (is_fixed) {
        if (bit_len != fixed_bits) return ASN1X_OER_ERR_OUT_OF_RANGE;
        return asn1x_oer_write_bytes(w, data, nbytes);
    }
    uint8_t unused = (uint8_t)((8U - (bit_len % 8U)) % 8U);
    asn1x_oer_err_t err = asn1x_oer_write_length(w, 1U + nbytes);
    if (err != ASN1X_OER_OK) return err;
    err = asn1x_oer_write_u8(w, unused);
    return (err != ASN1X_OER_OK) ? err : asn1x_oer_write_bytes(w, data, nbytes);
}

static inline asn1x_oer_err_t asn1x_oer_read_bit_string(asn1x_oer_reader_t *r, uint8_t *out, size_t cap_bytes, size_t *out_bit_len, bool is_fixed, size_t fixed_bits) {
    if (is_fixed) {
        size_t nb = (fixed_bits + 7U) / 8U;
        if (nb > cap_bytes) return ASN1X_OER_ERR_BUF_TOO_SMALL;
        asn1x_oer_err_t err = asn1x_oer_read_bytes(r, out, nb);
        if (err == ASN1X_OER_OK) *out_bit_len = fixed_bits;
        return err;
    }
    size_t total = 0U;
    asn1x_oer_err_t err = asn1x_oer_read_length(r, &total);
    if (err != ASN1X_OER_OK) return err;
    if (total == 0U) return ASN1X_OER_ERR_NON_CANONICAL;
    uint8_t unused = 0U;
    err = asn1x_oer_read_u8(r, &unused);
    if (err != ASN1X_OER_OK) return err;
    if (unused > 7U) return ASN1X_OER_ERR_NON_CANONICAL;
    size_t nb = total - 1U;
    if (nb > cap_bytes) return ASN1X_OER_ERR_BUF_TOO_SMALL;
    if (nb == 0U && unused != 0U) return ASN1X_OER_ERR_NON_CANONICAL;
    err = asn1x_oer_read_bytes(r, out, nb);
    if (err == ASN1X_OER_OK) *out_bit_len = (nb * 8U) - (size_t)unused;
    return err;
}

static inline asn1x_oer_err_t asn1x_oer_write_seq_of_len(asn1x_oer_writer_t *w, size_t count) {
    uint8_t tmp[8];
    size_t start = asn1x_oer_min_unsigned_be((uint64_t)count, tmp);
    size_t len = 8U - start;
    asn1x_oer_err_t err = asn1x_oer_write_length(w, len);
    return (err != ASN1X_OER_OK) ? err : asn1x_oer_write_bytes(w, &tmp[start], len);
}

static inline asn1x_oer_err_t asn1x_oer_read_seq_of_len(asn1x_oer_reader_t *r, size_t *out_count) {
    size_t len = 0U;
    asn1x_oer_err_t err = asn1x_oer_read_length(r, &len);
    if (err != ASN1X_OER_OK) return err;
    if (len == 0U || len > sizeof(size_t)) return ASN1X_OER_ERR_UNSUPPORTED_LEN;
    size_t count = 0U;
    for (size_t i = 0U; i < len; i++) {
        uint8_t b = 0U;
        err = asn1x_oer_read_u8(r, &b);
        if (err != ASN1X_OER_OK) return err;
        count = (count << 8) | (size_t)b;
    }
    *out_count = count;
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_write_choice_ctx_tag(asn1x_oer_writer_t *w, uint32_t tag) {
    if (tag < 63U) return asn1x_oer_write_u8(w, (uint8_t)(0x80U | (uint8_t)tag));
    asn1x_oer_err_t err = asn1x_oer_write_u8(w, 0xBFU);
    if (err != ASN1X_OER_OK) return err;
    uint8_t tmp[6]; size_t idx = 0U; uint32_t v = tag;
    tmp[idx++] = (uint8_t)(v & 0x7FU); v >>= 7;
    while (v > 0U) { tmp[idx++] = (uint8_t)(0x80U | (uint8_t)(v & 0x7FU)); v >>= 7; }
    while (idx > 0U) { err = asn1x_oer_write_u8(w, tmp[--idx]); if (err != ASN1X_OER_OK) return err; }
    return ASN1X_OER_OK;
}

static inline asn1x_oer_err_t asn1x_oer_read_choice_ctx_tag(asn1x_oer_reader_t *r, uint32_t *out_tag) {
    uint8_t first = 0U;
    asn1x_oer_err_t err = asn1x_oer_read_u8(r, &first);
    if (err != ASN1X_OER_OK) return err;
    if ((first & 0xC0U) != 0x80U) return ASN1X_OER_ERR_INVALID_TAG;
    uint8_t low = (uint8_t)(first & 0x3FU);
    if (low < 63U) { *out_tag = (uint32_t)low; return ASN1X_OER_OK; }
    uint32_t tag = 0U;
    for (size_t i = 0U; i < 5U; i++) {
        uint8_t b = 0U;
        err = asn1x_oer_read_u8(r, &b);
        if (err != ASN1X_OER_OK) return err;
        tag = (tag << 7) | (uint32_t)(b & 0x7FU);
        if ((b & 0x80U) == 0U) { *out_tag = tag; return ASN1X_OER_OK; }
    }
    return ASN1X_OER_ERR_INVALID_TAG;
}

#endif /* ASN1X_OER_H */
