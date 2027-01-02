/* Instructions of SSSE3 and SSE4. */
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
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_shuffle_epi8(a, b));
}
APART void hadd_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_hadd_epi16(a, b));
}
APART void hadd_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_hadd_epi32(a, b));
}
APART void hadds_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_hadds_epi16(a, b));
}
APART void maddubs_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_maddubs_epi16(a, b));
}
APART void hsub_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_hsub_epi16(a, b));
}
APART void hsub_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_hsub_epi32(a, b));
}
APART void hsubs_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_hsubs_epi16(a, b));
}
APART void sign_epi8(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_sign_epi8(a, b));
}
APART void sign_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_sign_epi16(a, b));
}
APART void sign_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_sign_epi32(a, b));
}
APART void mulhrs_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_mulhrs_epi16(a, b));
}
APART void mul_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_mul_epi32(a, b));
}
APART void cmpeq_epi64(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_cmpeq_epi64(a, b));
}
APART void packus_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_packus_epi32(a, b));
}
APART void cmpgt_epi64(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_cmpgt_epi64(a, b));
}
APART void min_epi8(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_min_epi8(a, b));
}
APART void min_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_min_epi32(a, b));
}
APART void min_epu16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_min_epu16(a, b));
}
APART void min_epu32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_min_epu32(a, b));
}
APART void max_epi8(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_max_epi8(a, b));
}
APART void max_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_max_epi32(a, b));
}
APART void max_epu16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_max_epu16(a, b));
}
APART void max_epu32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_max_epu32(a, b));
}
APART void mullo_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_mullo_epi32(a, b));
}
APART void adds_epi8(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_adds_epi8(a, b));
}
APART void adds_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_adds_epi16(a, b));
}
APART void adds_epu8(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_adds_epu8(a, b));
}
APART void adds_epu16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_adds_epu16(a, b));
}
APART void subs_epi8(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_subs_epi8(a, b));
}
APART void subs_epi16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_subs_epi16(a, b));
}
APART void subs_epu8(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_subs_epu8(a, b));
}
APART void avg_epu8(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_avg_epu8(a, b));
}
APART void avg_epu16(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_avg_epu16(a, b));
}
APART void sad_epu8(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_sad_epu8(a, b));
}
APART void sll_epi32(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_sll_epi32(a, b));
}
APART void abs_epi8(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_abs_epi8(a));
}
APART void abs_epi16(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_abs_epi16(a));
}
APART void abs_epi32(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_abs_epi32(a));
}
APART void cvtepi8_epi16(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepi8_epi16(a));
}
APART void cvtepi8_epi32(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepi8_epi32(a));
}
APART void cvtepi8_epi64(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepi8_epi64(a));
}
APART void cvtepi16_epi32(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepi16_epi32(a));
}
APART void cvtepi16_epi64(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepi16_epi64(a));
}
APART void cvtepi32_epi64(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepi32_epi64(a));
}
APART void cvtepu8_epi16(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepu8_epi16(a));
}
APART void cvtepu8_epi32(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepu8_epi32(a));
}
APART void cvtepu8_epi64(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepu8_epi64(a));
}
APART void cvtepu16_epi32(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepu16_epi32(a));
}
APART void cvtepu16_epi64(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepu16_epi64(a));
}
APART void cvtepu32_epi64(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_cvtepu32_epi64(a));
}
APART void shift_sign(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_sra_epi16(a, _mm_srli_epi64(b, 61)));
}
APART void align3(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_alignr_epi8(a, b, 3));
}
APART void align8(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_alignr_epi8(a, b, 8));
}
APART void align20(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_alignr_epi8(a, b, 20));
}
APART void reverse(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_shuffle_epi8(a, _mm_setr_epi8(15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0)));
}
APART void reverse_each(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_shuffle_epi8(a, _mm_setr_epi8(3, 2, 1, 0, 7, 6, 5, 4, 11, 10, 9, 8, 15, 14, 13, 12)));
}
APART void spread(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_shuffle_epi8(a, _mm_setr_epi8(0, -1, 5, -1, 2, 3, 9, 8, -1, -1, -1, -1, 4, 12, 7, 1)));
}
APART void blend_bytes(const unsigned char *p, const unsigned char *q, const unsigned char *r, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    __m128i c = _mm_loadu_si128((const __m128i *)r);
    _mm_storeu_si128((__m128i *)to, _mm_blendv_epi8(a, b, c));
}
APART void blend_words(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    _mm_storeu_si128((__m128i *)to, _mm_blend_epi16(a, b, 0x5a));
}
APART void all_zeros(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    long long n = _mm_testz_si128(a, b);
    memcpy(to, &n, 8);
}
APART void all_ones(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    long long n = _mm_testc_si128(a, b);
    memcpy(to, &n, 8);
}
APART void mixed(const unsigned char *p, const unsigned char *q, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    __m128i b = _mm_loadu_si128((const __m128i *)q);
    long long n = _mm_testnzc_si128(a, b);
    memcpy(to, &n, 8);
}
APART void get8(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    long long n = _mm_extract_epi8(a, 11);
    memcpy(to, &n, 8);
}
APART void get16(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    long long n = _mm_extract_epi16(a, 5);
    memcpy(to, &n, 8);
}
APART void get32(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    long long n = _mm_extract_epi32(a, 2);
    memcpy(to, &n, 8);
}
APART void put8(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_insert_epi8(a, 77, 9));
}
APART void put32(const unsigned char *p, void *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p);
    _mm_storeu_si128((__m128i *)to, _mm_insert_epi32(a, 123456, 3));
}
APART void round_near(const float *p, void *to) {
    __m128 a = _mm_loadu_ps(p);
    _mm_storeu_ps((float *)to, _mm_round_ps(a, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC));
}
APART void floors(const float *p, void *to) {
    __m128 a = _mm_loadu_ps(p);
    _mm_storeu_ps((float *)to, _mm_floor_ps(a));
}
APART void ceils(const double *p, void *to) {
    __m128d a = _mm_loadu_pd(p);
    _mm_storeu_pd((double *)to, _mm_ceil_pd(a));
}
APART void truncs(const double *p, void *to) {
    __m128d a = _mm_loadu_pd(p);
    _mm_storeu_pd((double *)to, _mm_round_pd(a, _MM_FROUND_TO_ZERO | _MM_FROUND_NO_EXC));
}
APART void floor_one(const double *p, const double *q, void *to) {
    __m128d a = _mm_loadu_pd(p);
    __m128d b = _mm_loadu_pd(q);
    _mm_storeu_pd((double *)to, _mm_floor_sd(a, b));
}
APART void ceil_one(const float *p, const float *q, void *to) {
    __m128 a = _mm_loadu_ps(p);
    __m128 b = _mm_loadu_ps(q);
    long long n = (long long)_mm_cvtss_f32(_mm_ceil_ss(a, b));
    memcpy(to, &n, 8);
}
APART void blend_reals(const float *p, const float *q, void *to) {
    __m128 a = _mm_loadu_ps(p);
    __m128 b = _mm_loadu_ps(q);
    _mm_storeu_ps((float *)to, _mm_blend_ps(a, b, 5));
}
APART void blend_doubles(const double *p, const double *q, void *to) {
    __m128d a = _mm_loadu_pd(p);
    __m128d b = _mm_loadu_pd(q);
    _mm_storeu_pd((double *)to, _mm_blend_pd(a, b, 2));
}
APART void blend_by(const float *p, const float *q, const float *r, void *to) {
    __m128 a = _mm_loadu_ps(p);
    __m128 b = _mm_loadu_ps(q);
    __m128 c = _mm_loadu_ps(r);
    _mm_storeu_ps((float *)to, _mm_blendv_ps(a, b, c));
}
APART void blend_by_double(const double *p, const double *q, const double *r, void *to) {
    __m128d a = _mm_loadu_pd(p);
    __m128d b = _mm_loadu_pd(q);
    __m128d c = _mm_loadu_pd(r);
    _mm_storeu_pd((double *)to, _mm_blendv_pd(a, b, c));
}
APART void insert_real(const float *p, const float *q, void *to) {
    __m128 a = _mm_loadu_ps(p);
    __m128 b = _mm_loadu_ps(q);
    _mm_storeu_ps((float *)to, _mm_insert_ps(a, b, 0x98));
}
APART void insert_zero(const float *p, const float *q, void *to) {
    __m128 a = _mm_loadu_ps(p);
    __m128 b = _mm_loadu_ps(q);
    _mm_storeu_ps((float *)to, _mm_insert_ps(a, b, 0x41));
}
APART unsigned checksum(const char *text, size_t length) {
    unsigned long long crc = ~0u;
    for (; length >= 8; length -= 8, text += 8) {
        unsigned long long part;
        memcpy(&part, text, 8);
        crc = _mm_crc32_u64(crc, part);
    }
    unsigned last = (unsigned)crc;
    while (length--) last = _mm_crc32_u8(last, *text++);
    return ~last;
}

int main(void) {
    shuffle_epi8(bytes, bytes + 16, result);
    show("shuffle_epi8", 16);
    hadd_epi16(bytes, bytes + 16, result);
    show("hadd_epi16", 16);
    hadd_epi32(bytes, bytes + 16, result);
    show("hadd_epi32", 16);
    hadds_epi16(bytes, bytes + 16, result);
    show("hadds_epi16", 16);
    maddubs_epi16(bytes, bytes + 16, result);
    show("maddubs_epi16", 16);
    hsub_epi16(bytes, bytes + 16, result);
    show("hsub_epi16", 16);
    hsub_epi32(bytes, bytes + 16, result);
    show("hsub_epi32", 16);
    hsubs_epi16(bytes, bytes + 16, result);
    show("hsubs_epi16", 16);
    sign_epi8(bytes, bytes + 16, result);
    show("sign_epi8", 16);
    sign_epi16(bytes, bytes + 16, result);
    show("sign_epi16", 16);
    sign_epi32(bytes, bytes + 16, result);
    show("sign_epi32", 16);
    mulhrs_epi16(bytes, bytes + 16, result);
    show("mulhrs_epi16", 16);
    mul_epi32(bytes, bytes + 16, result);
    show("mul_epi32", 16);
    cmpeq_epi64(bytes, bytes + 16, result);
    show("cmpeq_epi64", 16);
    packus_epi32(bytes, bytes + 16, result);
    show("packus_epi32", 16);
    cmpgt_epi64(bytes, bytes + 16, result);
    show("cmpgt_epi64", 16);
    min_epi8(bytes, bytes + 16, result);
    show("min_epi8", 16);
    min_epi32(bytes, bytes + 16, result);
    show("min_epi32", 16);
    min_epu16(bytes, bytes + 16, result);
    show("min_epu16", 16);
    min_epu32(bytes, bytes + 16, result);
    show("min_epu32", 16);
    max_epi8(bytes, bytes + 16, result);
    show("max_epi8", 16);
    max_epi32(bytes, bytes + 16, result);
    show("max_epi32", 16);
    max_epu16(bytes, bytes + 16, result);
    show("max_epu16", 16);
    max_epu32(bytes, bytes + 16, result);
    show("max_epu32", 16);
    mullo_epi32(bytes, bytes + 16, result);
    show("mullo_epi32", 16);
    adds_epi8(bytes, bytes + 16, result);
    show("adds_epi8", 16);
    adds_epi16(bytes, bytes + 16, result);
    show("adds_epi16", 16);
    adds_epu8(bytes, bytes + 16, result);
    show("adds_epu8", 16);
    adds_epu16(bytes, bytes + 16, result);
    show("adds_epu16", 16);
    subs_epi8(bytes, bytes + 16, result);
    show("subs_epi8", 16);
    subs_epi16(bytes, bytes + 16, result);
    show("subs_epi16", 16);
    subs_epu8(bytes, bytes + 16, result);
    show("subs_epu8", 16);
    avg_epu8(bytes, bytes + 16, result);
    show("avg_epu8", 16);
    avg_epu16(bytes, bytes + 16, result);
    show("avg_epu16", 16);
    sad_epu8(bytes, bytes + 16, result);
    show("sad_epu8", 16);
    sll_epi32(bytes, bytes + 16, result);
    show("sll_epi32", 16);
    abs_epi8(bytes, result);
    show("abs_epi8", 16);
    abs_epi16(bytes, result);
    show("abs_epi16", 16);
    abs_epi32(bytes, result);
    show("abs_epi32", 16);
    cvtepi8_epi16(bytes, result);
    show("cvtepi8_epi16", 16);
    cvtepi8_epi32(bytes, result);
    show("cvtepi8_epi32", 16);
    cvtepi8_epi64(bytes, result);
    show("cvtepi8_epi64", 16);
    cvtepi16_epi32(bytes, result);
    show("cvtepi16_epi32", 16);
    cvtepi16_epi64(bytes, result);
    show("cvtepi16_epi64", 16);
    cvtepi32_epi64(bytes, result);
    show("cvtepi32_epi64", 16);
    cvtepu8_epi16(bytes, result);
    show("cvtepu8_epi16", 16);
    cvtepu8_epi32(bytes, result);
    show("cvtepu8_epi32", 16);
    cvtepu8_epi64(bytes, result);
    show("cvtepu8_epi64", 16);
    cvtepu16_epi32(bytes, result);
    show("cvtepu16_epi32", 16);
    cvtepu16_epi64(bytes, result);
    show("cvtepu16_epi64", 16);
    cvtepu32_epi64(bytes, result);
    show("cvtepu32_epi64", 16);
    shift_sign(bytes, bytes + 16, result);
    show("shift_sign", 16);
    align3(bytes, bytes + 16, result);
    show("align3", 16);
    align8(bytes, bytes + 16, result);
    show("align8", 16);
    align20(bytes, bytes + 16, result);
    show("align20", 16);
    reverse(bytes, result);
    show("reverse", 16);
    reverse_each(bytes, result);
    show("reverse_each", 16);
    spread(bytes, result);
    show("spread", 16);
    blend_bytes(bytes, bytes + 16, bytes + 32, result);
    show("blend_bytes", 16);
    blend_words(bytes, bytes + 16, result);
    show("blend_words", 16);
    all_zeros(bytes, bytes + 16, result);
    show("all_zeros", 8);
    all_ones(bytes, bytes + 16, result);
    show("all_ones", 8);
    mixed(bytes, bytes + 16, result);
    show("mixed", 8);
    get8(bytes, result);
    show("get8", 8);
    get16(bytes, result);
    show("get16", 8);
    get32(bytes, result);
    show("get32", 8);
    put8(bytes, result);
    show("put8", 16);
    put32(bytes, result);
    show("put32", 16);
    round_near(reals, result);
    show("round_near", 16);
    floors(reals, result);
    show("floors", 16);
    ceils(doubles, result);
    show("ceils", 16);
    truncs(doubles, result);
    show("truncs", 16);
    floor_one(doubles, doubles + 2, result);
    show("floor_one", 16);
    ceil_one(reals, reals + 4, result);
    show("ceil_one", 8);
    blend_reals(reals, reals + 4, result);
    show("blend_reals", 16);
    blend_doubles(doubles, doubles + 2, result);
    show("blend_doubles", 16);
    blend_by(reals, reals + 4, reals + 8, result);
    show("blend_by", 16);
    blend_by_double(doubles, doubles + 2, doubles + 4, result);
    show("blend_by_double", 16);
    insert_real(reals, reals + 4, result);
    show("insert_real", 16);
    insert_zero(reals, reals + 4, result);
    show("insert_zero", 16);
    printf("checksum %x\n", checksum("the quick brown fox jumps", 25));
    return 0;
}
