/* Instructions that do one step of AES, SHA-1, SHA-256 and GCM. */
#include <immintrin.h>
#include <stdio.h>

#define APART __attribute__((noinline))

unsigned char block[16] = {0x32, 0x43, 0xf6, 0xa8, 0x88, 0x5a, 0x30, 0x8d, 0x31, 0x31, 0x98, 0xa2, 0xe0, 0x37, 0x07, 0x34};
unsigned char secret[16] = {0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c};
unsigned char result[16];

APART void show(const char *name) {
    printf("%s", name);
    for (int i = 0; i < 16; i++) printf(" %02x", result[i]);
    printf("\n");
}


APART void encrypt(const unsigned char *from, const unsigned char *key, unsigned char *to) {
    __m128i x = _mm_loadu_si128((const __m128i *)from), k = _mm_loadu_si128((const __m128i *)key);
    x = _mm_xor_si128(x, k);
    k = _mm_xor_si128(k, _mm_shuffle_epi32(_mm_aeskeygenassist_si128(k, 1), 0xff));
    x = _mm_aesenc_si128(x, k);
    k = _mm_xor_si128(k, _mm_shuffle_epi32(_mm_aeskeygenassist_si128(k, 0x1b), 0xaa));
    x = _mm_aesenclast_si128(x, k);
    _mm_storeu_si128((__m128i *)to, x);
}

APART void decrypt(const unsigned char *from, const unsigned char *key, unsigned char *to) {
    __m128i x = _mm_loadu_si128((const __m128i *)from), k = _mm_loadu_si128((const __m128i *)key);
    x = _mm_aesdec_si128(x, _mm_aesimc_si128(k));
    _mm_storeu_si128((__m128i *)to, _mm_aesdeclast_si128(x, k));
}

APART void sha256(const unsigned char *state, const unsigned char *words, unsigned char *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)state), w = _mm_loadu_si128((const __m128i *)words);
    __m128i b = _mm_shuffle_epi32(a, 0x1b), m = _mm_sha256msg2_epu32(_mm_sha256msg1_epu32(w, a), b);
    b = _mm_sha256rnds2_epu32(b, a, m);
    _mm_storeu_si128((__m128i *)to, _mm_sha256rnds2_epu32(a, b, _mm_shuffle_epi32(m, 0x0e)));
}

APART void sha1(const unsigned char *state, const unsigned char *words, unsigned char *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)state), w = _mm_loadu_si128((const __m128i *)words);
    __m128i e = _mm_sha1nexte_epu32(a, w);
    a = _mm_sha1rnds4_epu32(a, e, 0);
    w = _mm_sha1msg2_epu32(_mm_sha1msg1_epu32(w, e), a);
    _mm_storeu_si128((__m128i *)to, _mm_sha1rnds4_epu32(a, w, 2));
}

APART void carryless(const unsigned char *p, const unsigned char *q, unsigned char *to) {
    __m128i a = _mm_loadu_si128((const __m128i *)p), b = _mm_loadu_si128((const __m128i *)q);
    __m128i low = _mm_clmulepi64_si128(a, b, 0x00), high = _mm_clmulepi64_si128(a, b, 0x11);
    __m128i middle = _mm_xor_si128(_mm_clmulepi64_si128(a, b, 0x10), _mm_clmulepi64_si128(a, b, 0x01));
    _mm_storeu_si128((__m128i *)to, _mm_xor_si128(_mm_xor_si128(low, high), middle));
}

int main(void) {
    encrypt(block, secret, result);
    show("encrypt");
    decrypt(block, secret, result);
    show("decrypt");
    sha256(block, secret, result);
    show("sha256");
    sha1(block, secret, result);
    show("sha1");
    carryless(block, secret, result);
    show("carryless");
    return 0;
}
