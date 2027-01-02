/* Instructions of BMI1, BMI2, `lzcnt` and `movbe`, on ordinary numbers. */
#include <immintrin.h>
#include <stdint.h>
#include <stdio.h>

#define APART __attribute__((noinline))

APART uint32_t lowest(uint32_t x) { return x & -x; }
APART uint32_t without_lowest(uint32_t x) { return x & (x - 1); }
APART uint64_t up_to_lowest(uint64_t x) { return x ^ (x - 1); }
APART uint64_t only_first(uint64_t x, uint64_t y) { return ~x & y; }
APART int nothing_else(uint32_t x, uint32_t y) { return (~x & y) == 0 ? 10 : 20; }
APART uint32_t low_bits(uint32_t x, uint32_t n) { return _bzhi_u32(x, n); }
APART uint64_t low_bits_64(uint64_t x, unsigned n) { return _bzhi_u64(x, n); }
APART uint32_t part(uint32_t x) { return _bextr_u32(x, 5, 9); }
APART uint64_t part_of(uint64_t x, unsigned start, unsigned count) { return _bextr_u64(x, start, count); }
APART uint32_t gathered(uint32_t x, uint32_t mask) { return _pext_u32(x, mask); }
APART uint64_t spread(uint64_t x, uint64_t mask) { return _pdep_u64(x, mask); }
APART uint64_t left(uint64_t x, int n) { return x << n; }
APART uint32_t right(uint32_t x, int n) { return x >> n; }
APART int64_t with_sign(int64_t x, int n) { return x >> n; }
APART uint32_t turned(uint32_t x) { return x >> 7 | x << 25; }
APART uint64_t turned_64(uint64_t x) { return x << 13 | x >> 51; }
APART int zeros_before(uint32_t x) { return _lzcnt_u32(x); }
APART int zeros_before_64(uint64_t x) { return (int)_lzcnt_u64(x); }
APART int zeros_after(uint32_t x, int n) { return _tzcnt_u32(x >> n) + _pext_u32(x, 1); }
APART int count(uint64_t x) { int n = 0; for (; x; x &= x - 1) n += 2; return n; }
APART uint64_t high(uint64_t x, uint64_t y) { return (unsigned __int128)x * y >> 64; }
APART uint64_t both(uint64_t x, uint64_t y) { unsigned __int128 p = (unsigned __int128)x * y; return (uint64_t)p ^ (uint64_t)(p >> 64); }
APART uint32_t reversed(const uint32_t *p) { return __builtin_bswap32(*p) + 1; }
APART void store_reversed(uint64_t *p, uint64_t x) { *p = __builtin_bswap64(x); }

int main(void) {
    uint64_t numbers[] = {0, 1, 0x80000000, 0x123456789abcdef0, 0xffffffffffffffff, 0x00f0a500c3000000};
    for (int i = 0; i < 6; i++) {
        uint64_t x = numbers[i], y = numbers[(i + 3) % 6] ^ 0x5a5a;
        uint32_t w = (uint32_t)x, z = (uint32_t)y;
        uint64_t kept;
        store_reversed(&kept, x);
        printf("%x %x %llx %llx %d\n", lowest(w), without_lowest(w), (unsigned long long)up_to_lowest(x), (unsigned long long)only_first(x, y), nothing_else(w, z));
        printf("%x %x %llx %x %llx\n", low_bits(w, 7), low_bits(w, 40), (unsigned long long)low_bits_64(x, 37), part(w), (unsigned long long)part_of(x, 20, 30));
        printf("%x %llx %llx %x %lld\n", gathered(w, z), (unsigned long long)spread(x, y), (unsigned long long)left(x, 9), right(w, 11), (long long)with_sign(x, 15));
        printf("%x %llx %d %d %d %d\n", turned(w), (unsigned long long)turned_64(x), zeros_before(w), zeros_before_64(x), zeros_after(w, i), count(x));
        printf("%llx %llx %x %llx\n", (unsigned long long)high(x, y), (unsigned long long)both(x, y), reversed(&w), (unsigned long long)kept);
    }
    return 0;
}
