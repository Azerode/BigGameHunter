/* Integer sizes, signs, shifts, divisions and floating point. */
#include <math.h>
#include <stdio.h>

typedef unsigned char u8;
typedef unsigned short u16;
typedef unsigned int u32;
typedef unsigned long long u64;

int divisions(int x)
{
    return x / 10 + x % 7 + x / 8 - x % 16 + x / -3;
}

u32 unsigned_divisions(u32 x)
{
    return x / 10 + x % 7 + x / 8 - x % 16;
}

long long wide(long long x, long long y)
{
    return x * y / 1000 + x % y;
}

u8 mix_bytes(u8 a, u8 b)
{
    u8 sum = a + b;
    return sum ^ (a >> 3) ^ (u8)(b << 2);
}

short clamp(int x)
{
    if (x > 32767)
        return 32767;
    if (x < -32768)
        return -32768;
    return (short)x;
}

u32 rotate(u32 x, int n)
{
    return x << n | x >> (32 - n);
}

u64 hash(const char *s)
{
    u64 h = 14695981039346656037ull;
    while (*s) {
        h ^= (u8)*s++;
        h *= 1099511628211ull;
    }
    return h;
}

int bits(u32 x)
{
    int n = 0;
    for (; x; x &= x - 1)
        n++;
    return n;
}

double average(const int *v, int n)
{
    double sum = 0;
    for (int i = 0; i < n; i++)
        sum += v[i];
    return n ? sum / n : 0.0;
}

float scale(float x, float factor)
{
    return x * factor + 0.5f;
}

double newton(double x)
{
    double guess = x / 2;
    for (int i = 0; i < 20; i++)
        guess = (guess + x / guess) / 2;
    return guess;
}

int compare(double a, double b)
{
    if (a < b)
        return -1;
    if (a > b)
        return 1;
    return a == b ? 0 : 2;
}

double mixed(int a, double b, float c, long long d)
{
    return a * b - c + (double)d;
}

/* Processors divide and multiply bytes with instructions of their own. */
int bytes(u8 a, u8 b, signed char c, signed char d)
{
    if (b == 0 || d == 0)
        __builtin_trap();
    return (u8)(a / b) + (u8)(a % b) * 3 + (signed char)(c / d) * 5 + (u8)(a * b) * 7 + (signed char)(c % d) * 11;
}

/* The bits that leave one half enter the other one. */
u64 across(u64 high, u64 low, int n)
{
    return n ? high << n | low >> (64 - n) : high;
}

int main(void)
{
    int samples[] = {0, 1, -1, 99, -99, 123456, -2147483647};
    for (int i = 0; i < 7; i++)
        printf("%d %u ", divisions(samples[i]), unsigned_divisions((u32)samples[i]));
    printf("\n%lld %lld\n", wide(123456789, 1000), wide(-5000000000ll, 77));
    printf("%d %d %d %d\n", mix_bytes(200, 100), clamp(40000), clamp(-40000), clamp(-5));
    printf("%u %llu %d\n", rotate(0x80000001u, 5), hash("BigGameHunter"), bits(0xf0f0f0f1u));
    printf("%.3f %.3f %.6f\n", average(samples, 6), scale(2.5f, 3.0f), newton(2.0));
    printf("%d %d %d %d\n", compare(1, 2), compare(2, 1), compare(1, 1), compare(NAN, 1));
    printf("%.3f %.3f %.3f\n", mixed(3, 1.5, 0.25f, -7), fabs(-3.25), sqrt(16.0));
    printf("%d %u %d\n", (int)3.99, (u32)-1 >> 28, (int)(signed char)200);
    printf("%d %d\n", bytes(200, 7, -100, 9), bytes(13, 13, 127, -1));
    printf("%llu %llu\n", across(1234567890123ull, ~0ull / 3, 13), across(77, 1ull << 63, 1));
    printf("%d %d\n", (u16)70000, (short)40000);
    return 0;
}
