/* Instructions of AVX, AVX2 and FMA. */
#include <immintrin.h>
#include <stdio.h>
#include <string.h>

#define APART __attribute__((noinline))

/* Values that show signs, limits and order. */
unsigned char bytes[96] = {255, 49, 81, 115, 143, 0, 205, 63, 115, 9, 255, 219, 87, 69, 213, 0, 91, 161, 225, 163, 255, 173, 221, 79, 195, 0, 105, 43, 7, 117, 255, 71, 171, 145, 113, 0, 47, 61, 45, 95, 255, 105, 249, 123, 247, 0, 245, 119, 251, 65, 255, 67, 31, 77, 189, 0, 99, 249, 73, 11, 255, 85, 5, 167, 75, 0, 145, 51, 207, 157, 255, 255, 51, 73, 217, 0, 151, 5, 149, 23, 255, 97, 161, 227, 191, 0, 157, 15, 131, 25, 255, 107, 71, 181, 37, 0};
float reals[24] = {1.5f, -2.25f, 3.5f, -0.5f, 100.125f, 7.0f, -8.75f, 0.25f, 9.5f, -1.5f, 2.5f, 64.0f, -3.0f, 5.5f, 6.25f, 11.0f, 1.5f, 2.0f, 3.5f, -4.0f, 0.5f, -6.5f, 7.25f, 8.0f};
double doubles[12] = {1.5, -2.5, 3.75, 100.25, -7.5, 0.125, 9.0, -11.5, 1.5, 2.25, 3.0, -4.5};
unsigned char result[32];

APART void show(const char *name, int size) {
    printf("%s", name);
    for (int i = 0; i < size; i++) printf(" %02x", result[i]);
    printf("\n");
}

APART void shuffle_epi8(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_shuffle_epi8(a, b));
}
APART void hadd_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_hadd_epi16(a, b));
}
APART void hadd_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_hadd_epi32(a, b));
}
APART void mul_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_mul_epi32(a, b));
}
APART void cmpeq_epi8(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_cmpeq_epi8(a, b));
}
APART void cmpeq_epi64(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_cmpeq_epi64(a, b));
}
APART void packus_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_packus_epi32(a, b));
}
APART void packs_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_packs_epi16(a, b));
}
APART void cmpgt_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_cmpgt_epi32(a, b));
}
APART void min_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_min_epi32(a, b));
}
APART void max_epu16(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_max_epu16(a, b));
}
APART void mullo_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_mullo_epi32(a, b));
}
APART void adds_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_adds_epi16(a, b));
}
APART void add_epi8(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_add_epi8(a, b));
}
APART void sub_epi64(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_sub_epi64(a, b));
}
APART void subs_epu8(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_subs_epu8(a, b));
}
APART void avg_epu8(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_avg_epu8(a, b));
}
APART void sad_epu8(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_sad_epu8(a, b));
}
APART void unpacklo_epi8(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_unpacklo_epi8(a, b));
}
APART void unpackhi_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_unpackhi_epi32(a, b));
}
APART void and_si256(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_and_si256(a, b));
}
APART void andnot_si256(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_andnot_si256(a, b));
}
APART void xor_si256(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_xor_si256(a, b));
}
APART void mul_epu32(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_mul_epu32(a, b));
}
APART void madd_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_madd_epi16(a, b));
}
APART void add_ps(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_add_ps(a, b));
}
APART void sub_ps(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_sub_ps(a, b));
}
APART void mul_ps(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_mul_ps(a, b));
}
APART void div_ps(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_div_ps(a, b));
}
APART void min_ps(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_min_ps(a, b));
}
APART void max_ps(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_max_ps(a, b));
}
APART void addsub_ps(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_addsub_ps(a, b));
}
APART void hadd_ps(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_hadd_ps(a, b));
}
APART void unpacklo_ps(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_unpacklo_ps(a, b));
}
APART void add_pd(const double *p, const double *q, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    __m256d b = _mm256_loadu_pd(q);
    _mm256_storeu_pd((double *)to, _mm256_add_pd(a, b));
}
APART void mul_pd(const double *p, const double *q, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    __m256d b = _mm256_loadu_pd(q);
    _mm256_storeu_pd((double *)to, _mm256_mul_pd(a, b));
}
APART void hsub_pd(const double *p, const double *q, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    __m256d b = _mm256_loadu_pd(q);
    _mm256_storeu_pd((double *)to, _mm256_hsub_pd(a, b));
}
APART void unpackhi_pd(const double *p, const double *q, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    __m256d b = _mm256_loadu_pd(q);
    _mm256_storeu_pd((double *)to, _mm256_unpackhi_pd(a, b));
}
APART void max_pd(const double *p, const double *q, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    __m256d b = _mm256_loadu_pd(q);
    _mm256_storeu_pd((double *)to, _mm256_max_pd(a, b));
}
APART void widen_8_16(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_cvtepi8_epi16(a));
}
APART void widen_u8_32(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_cvtepu8_epi32(a));
}
APART void widen_16_64(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_cvtepi16_epi64(a));
}
APART void widen_u32_64(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_cvtepu32_epi64(a));
}
APART void shift_words(const unsigned char *p, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_slli_epi16(a, 3));
}
APART void shift_by(const unsigned char *p, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_srl_epi32(a, _mm_cvtsi32_si128(5)));
}
APART void shift_bytes(const unsigned char *p, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_srli_si256(a, 5));
}
APART void shift_each(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_sllv_epi32(a, _mm256_and_si256(b, _mm256_set1_epi32(63))));
}
APART void shift_each_right(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_srlv_epi64(a, _mm256_and_si256(b, _mm256_set1_epi64x(127))));
}
APART void shift_each_sign(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_srav_epi32(a, _mm256_and_si256(b, _mm256_set1_epi32(63))));
}
APART void align_halves(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_alignr_epi8(a, b, 6));
}
APART void swap_halves(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_permute2x128_si256(a, b, 0x21));
}
APART void zero_half(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_permute2x128_si256(a, b, 0x83));
}
APART void order_quarters(const unsigned char *p, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_permute4x64_epi64(a, 0x4e));
}
APART void order_eighths(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_permutevar8x32_epi32(a, b));
}
APART void order_words(const unsigned char *p, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_shuffle_epi32(a, 0x1b));
}
APART void mix_eighths(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_blend_epi32(a, b, 0x35));
}
APART void mix_words(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_blend_epi16(a, b, 0x35));
}
APART void mix_bytes(const unsigned char *p, const unsigned char *q, const unsigned char *r, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    __m256i c = _mm256_loadu_si256((const __m256i *)r);
    _mm256_storeu_si256((__m256i *)to, _mm256_blendv_epi8(a, b, c));
}
APART void upper(const unsigned char *p, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    _mm_storeu_si128((__m128i *)to, _mm256_extracti128_si256(a, 1));
}
APART void joined(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_inserti128_si256(_mm256_castsi128_si256(a), b, 1));
}
APART void repeat8(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_broadcastb_epi8(a));
}
APART void repeat16(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_broadcastw_epi16(a));
}
APART void repeat32(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_broadcastd_epi32(a));
}
APART void repeat64(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_broadcastq_epi64(a));
}
APART void repeat128(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm256_storeu_si256((__m256i *)to, _mm256_broadcastsi128_si256(a));
}
APART void signs8(const unsigned char *p, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    long long n = (unsigned)_mm256_movemask_epi8(a);
    memcpy(to, &n, 8);
}
APART void signs32(const float *p, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    long long n = _mm256_movemask_ps(a);
    memcpy(to, &n, 8);
}
APART void signs64(const double *p, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    long long n = _mm256_movemask_pd(a);
    memcpy(to, &n, 8);
}
APART void none(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    long long n = _mm256_testz_si256(a, b);
    memcpy(to, &n, 8);
}
APART void covers(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    long long n = _mm256_testc_si256(a, b);
    memcpy(to, &n, 8);
}
APART void to_doubles(const float *p, void *to) {
    __m128 a = _mm_loadu_ps(p);
    _mm256_storeu_pd((double *)to, _mm256_cvtps_pd(a));
}
APART void to_floats(const double *p, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    _mm_storeu_ps((float *)to, _mm256_cvtpd_ps(a));
}
APART void from_ints(const unsigned char *p, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    _mm256_storeu_ps((float *)to, _mm256_cvtepi32_ps(a));
}
APART void to_ints(const double *p, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    _mm_storeu_si128((__m128i *)to, _mm256_cvttpd_epi32(a));
}
APART void int_to_double(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm256_storeu_pd((double *)to, _mm256_cvtepi32_pd(a));
}
APART void greater(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_cmp_ps(a, b, _CMP_GT_OQ));
}
APART void not_less(const double *p, const double *q, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    __m256d b = _mm256_loadu_pd(q);
    _mm256_storeu_pd((double *)to, _mm256_cmp_pd(a, b, _CMP_NLT_UQ));
}
APART void unlike(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_cmp_ps(a, b, _CMP_NEQ_OQ));
}
APART void like_or_none(const double *p, const double *q, void *to) {
    __m128d a = _mm_loadu_pd(p);
    __m128d b = _mm_loadu_pd(q);
    _mm_storeu_pd((double *)to, _mm_cmp_pd(a, b, _CMP_EQ_UQ));
}
APART void mix_reals(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_blend_ps(a, b, 0xa6));
}
APART void mix_doubles(const double *p, const double *q, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    __m256d b = _mm256_loadu_pd(q);
    _mm256_storeu_pd((double *)to, _mm256_blend_pd(a, b, 6));
}
APART void pick_reals(const float *p, const float *q, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    _mm256_storeu_ps((float *)to, _mm256_shuffle_ps(a, b, 0xc6));
}
APART void pick_doubles(const double *p, const double *q, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    __m256d b = _mm256_loadu_pd(q);
    _mm256_storeu_pd((double *)to, _mm256_shuffle_pd(a, b, 9));
}
APART void turn_reals(const float *p, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    _mm256_storeu_ps((float *)to, _mm256_permute_ps(a, 0x39));
}
APART void turn_doubles(const double *p, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    _mm256_storeu_pd((double *)to, _mm256_permute_pd(a, 6));
}
APART void order_doubles(const double *p, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    _mm256_storeu_pd((double *)to, _mm256_permute4x64_pd(a, 0x93));
}
APART void round_all(const float *p, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    _mm256_storeu_ps((float *)to, _mm256_floor_ps(a));
}
APART void roots(const double *p, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    _mm256_storeu_pd((double *)to, _mm256_sqrt_pd(_mm256_mul_pd(a, a)));
}
APART void multiply_add(const float *p, const float *q, const float *r, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    __m256 c = _mm256_loadu_ps(r);
    _mm256_storeu_ps((float *)to, _mm256_fmadd_ps(a, b, c));
}
APART void multiply_subtract(const double *p, const double *q, const double *r, void *to) {
    __m256d a = _mm256_loadu_pd(p);
    __m256d b = _mm256_loadu_pd(q);
    __m256d c = _mm256_loadu_pd(r);
    _mm256_storeu_pd((double *)to, _mm256_fmsub_pd(a, b, c));
}
APART void less_product(const float *p, const float *q, const float *r, void *to) {
    __m128 a = _mm_loadu_ps(p);
    __m128 b = _mm_loadu_ps(q);
    __m128 c = _mm_loadu_ps(r);
    _mm_storeu_ps((float *)to, _mm_fnmadd_ps(a, b, c));
}
APART void less_all(const double *p, const double *q, const double *r, void *to) {
    __m128d a = _mm_loadu_pd(p);
    __m128d b = _mm_loadu_pd(q);
    __m128d c = _mm_loadu_pd(r);
    _mm_storeu_pd((double *)to, _mm_fnmsub_pd(a, b, c));
}
APART void in_turn(const float *p, const float *q, const float *r, void *to) {
    __m256 a = _mm256_loadu_ps(p);
    __m256 b = _mm256_loadu_ps(q);
    __m256 c = _mm256_loadu_ps(r);
    _mm256_storeu_ps((float *)to, _mm256_fmaddsub_ps(a, b, c));
}
APART void one_add(const double *p, const double *q, const double *r, void *to) {
    __m128d a = _mm_loadu_pd(p);
    __m128d b = _mm_loadu_pd(q);
    __m128d c = _mm_loadu_pd(r);
    _mm_storeu_pd((double *)to, _mm_fmadd_sd(a, b, c));
}
APART void one_less(const float *p, const float *q, const float *r, void *to) {
    __m128 a = _mm_loadu_ps(p);
    __m128 b = _mm_loadu_ps(q);
    __m128 c = _mm_loadu_ps(r);
    long long n = (long long)(_mm_cvtss_f32(_mm_fnmadd_ss(a, b, c)) * 8);
    memcpy(to, &n, 8);
}
APART void same_place(const unsigned char *p, const unsigned char *q, void *to) {
    __m256i a = _mm256_loadu_si256((const __m256i *)p);
    __m256i b = _mm256_loadu_si256((const __m256i *)q);
    _mm256_storeu_si256((__m256i *)to, _mm256_sub_epi32(b, _mm256_sub_epi32(a, b)));
}
/* Loops that a compiler writes with these instructions by itself. */
APART double product(const double *x, const double *y, int n) {
    double sum = 0;
    for (int i = 0; i < n; i++) sum += x[i] * y[i];
    return sum;
}
APART unsigned total(const unsigned char *p, int n) {
    unsigned sum = 0;
    for (int i = 0; i < n; i++) sum += p[i];
    return sum;
}
APART double mean(float a, int count) { return count ? a / count + 0.5 : -a; }

int main(void) {
    shuffle_epi8(bytes, bytes + 32, result);
    show("shuffle_epi8", 32);
    hadd_epi16(bytes, bytes + 32, result);
    show("hadd_epi16", 32);
    hadd_epi32(bytes, bytes + 32, result);
    show("hadd_epi32", 32);
    mul_epi32(bytes, bytes + 32, result);
    show("mul_epi32", 32);
    cmpeq_epi8(bytes, bytes + 32, result);
    show("cmpeq_epi8", 32);
    cmpeq_epi64(bytes, bytes + 32, result);
    show("cmpeq_epi64", 32);
    packus_epi32(bytes, bytes + 32, result);
    show("packus_epi32", 32);
    packs_epi16(bytes, bytes + 32, result);
    show("packs_epi16", 32);
    cmpgt_epi32(bytes, bytes + 32, result);
    show("cmpgt_epi32", 32);
    min_epi32(bytes, bytes + 32, result);
    show("min_epi32", 32);
    max_epu16(bytes, bytes + 32, result);
    show("max_epu16", 32);
    mullo_epi32(bytes, bytes + 32, result);
    show("mullo_epi32", 32);
    adds_epi16(bytes, bytes + 32, result);
    show("adds_epi16", 32);
    add_epi8(bytes, bytes + 32, result);
    show("add_epi8", 32);
    sub_epi64(bytes, bytes + 32, result);
    show("sub_epi64", 32);
    subs_epu8(bytes, bytes + 32, result);
    show("subs_epu8", 32);
    avg_epu8(bytes, bytes + 32, result);
    show("avg_epu8", 32);
    sad_epu8(bytes, bytes + 32, result);
    show("sad_epu8", 32);
    unpacklo_epi8(bytes, bytes + 32, result);
    show("unpacklo_epi8", 32);
    unpackhi_epi32(bytes, bytes + 32, result);
    show("unpackhi_epi32", 32);
    and_si256(bytes, bytes + 32, result);
    show("and_si256", 32);
    andnot_si256(bytes, bytes + 32, result);
    show("andnot_si256", 32);
    xor_si256(bytes, bytes + 32, result);
    show("xor_si256", 32);
    mul_epu32(bytes, bytes + 32, result);
    show("mul_epu32", 32);
    madd_epi16(bytes, bytes + 32, result);
    show("madd_epi16", 32);
    add_ps(reals, reals + 8, result);
    show("add_ps", 32);
    sub_ps(reals, reals + 8, result);
    show("sub_ps", 32);
    mul_ps(reals, reals + 8, result);
    show("mul_ps", 32);
    div_ps(reals, reals + 8, result);
    show("div_ps", 32);
    min_ps(reals, reals + 8, result);
    show("min_ps", 32);
    max_ps(reals, reals + 8, result);
    show("max_ps", 32);
    addsub_ps(reals, reals + 8, result);
    show("addsub_ps", 32);
    hadd_ps(reals, reals + 8, result);
    show("hadd_ps", 32);
    unpacklo_ps(reals, reals + 8, result);
    show("unpacklo_ps", 32);
    add_pd(doubles, doubles + 4, result);
    show("add_pd", 32);
    mul_pd(doubles, doubles + 4, result);
    show("mul_pd", 32);
    hsub_pd(doubles, doubles + 4, result);
    show("hsub_pd", 32);
    unpackhi_pd(doubles, doubles + 4, result);
    show("unpackhi_pd", 32);
    max_pd(doubles, doubles + 4, result);
    show("max_pd", 32);
    widen_8_16(bytes, result);
    show("widen_8_16", 32);
    widen_u8_32(bytes, result);
    show("widen_u8_32", 32);
    widen_16_64(bytes, result);
    show("widen_16_64", 32);
    widen_u32_64(bytes, result);
    show("widen_u32_64", 32);
    shift_words(bytes, result);
    show("shift_words", 32);
    shift_by(bytes, result);
    show("shift_by", 32);
    shift_bytes(bytes, result);
    show("shift_bytes", 32);
    shift_each(bytes, bytes + 32, result);
    show("shift_each", 32);
    shift_each_right(bytes, bytes + 32, result);
    show("shift_each_right", 32);
    shift_each_sign(bytes, bytes + 32, result);
    show("shift_each_sign", 32);
    align_halves(bytes, bytes + 32, result);
    show("align_halves", 32);
    swap_halves(bytes, bytes + 32, result);
    show("swap_halves", 32);
    zero_half(bytes, bytes + 32, result);
    show("zero_half", 32);
    order_quarters(bytes, result);
    show("order_quarters", 32);
    order_eighths(bytes, bytes + 32, result);
    show("order_eighths", 32);
    order_words(bytes, result);
    show("order_words", 32);
    mix_eighths(bytes, bytes + 32, result);
    show("mix_eighths", 32);
    mix_words(bytes, bytes + 32, result);
    show("mix_words", 32);
    mix_bytes(bytes, bytes + 32, bytes + 64, result);
    show("mix_bytes", 32);
    upper(bytes, result);
    show("upper", 16);
    joined(bytes, bytes + 16, result);
    show("joined", 32);
    repeat8(bytes, result);
    show("repeat8", 32);
    repeat16(bytes, result);
    show("repeat16", 32);
    repeat32(bytes, result);
    show("repeat32", 32);
    repeat64(bytes, result);
    show("repeat64", 16);
    repeat128(bytes, result);
    show("repeat128", 32);
    signs8(bytes, result);
    show("signs8", 8);
    signs32(reals, result);
    show("signs32", 8);
    signs64(doubles, result);
    show("signs64", 8);
    none(bytes, bytes + 32, result);
    show("none", 8);
    covers(bytes, bytes + 32, result);
    show("covers", 8);
    to_doubles(reals, result);
    show("to_doubles", 32);
    to_floats(doubles, result);
    show("to_floats", 16);
    from_ints(bytes, result);
    show("from_ints", 32);
    to_ints(doubles, result);
    show("to_ints", 16);
    int_to_double(bytes, result);
    show("int_to_double", 32);
    greater(reals, reals + 8, result);
    show("greater", 32);
    not_less(doubles, doubles + 4, result);
    show("not_less", 32);
    unlike(reals, reals + 8, result);
    show("unlike", 32);
    like_or_none(doubles, doubles + 2, result);
    show("like_or_none", 16);
    mix_reals(reals, reals + 8, result);
    show("mix_reals", 32);
    mix_doubles(doubles, doubles + 4, result);
    show("mix_doubles", 32);
    pick_reals(reals, reals + 8, result);
    show("pick_reals", 32);
    pick_doubles(doubles, doubles + 4, result);
    show("pick_doubles", 32);
    turn_reals(reals, result);
    show("turn_reals", 32);
    turn_doubles(doubles, result);
    show("turn_doubles", 32);
    order_doubles(doubles, result);
    show("order_doubles", 32);
    round_all(reals, result);
    show("round_all", 32);
    roots(doubles, result);
    show("roots", 32);
    multiply_add(reals, reals + 8, reals + 16, result);
    show("multiply_add", 32);
    multiply_subtract(doubles, doubles + 4, doubles + 8, result);
    show("multiply_subtract", 32);
    less_product(reals, reals + 4, reals + 8, result);
    show("less_product", 16);
    less_all(doubles, doubles + 2, doubles + 4, result);
    show("less_all", 16);
    in_turn(reals, reals + 8, reals + 16, result);
    show("in_turn", 32);
    one_add(doubles, doubles + 2, doubles + 4, result);
    show("one_add", 16);
    one_less(reals, reals + 4, reals + 8, result);
    show("one_less", 8);
    same_place(bytes, bytes + 32, result);
    show("same_place", 32);
    printf("%g %u %g %g\n", product(doubles, doubles + 4, 8), total(bytes, 90), mean(7.5f, 4), mean(2, 0));
    return 0;
}
