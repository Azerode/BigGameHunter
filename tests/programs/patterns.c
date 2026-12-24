/* Code that optimising compilers translate in unusual ways. */
#include <stdio.h>
#include <string.h>

int grow(long long count, long long size, long long *total)
{
    long long bytes, more;
    if (__builtin_mul_overflow(count, size, &bytes))
        return -1;
    if (__builtin_add_overflow(bytes, 4096, &more))
        return -2;
    *total = more;
    return 0;
}

int narrow(int a, int b, int *out)
{
    if (__builtin_mul_overflow(a, b, out))
        return 1;
    return __builtin_sub_overflow(*out, 100, out) ? 2 : 0;
}

unsigned long long bits(unsigned long long set, unsigned n)
{
    set |= 1ULL << (n & 63);
    set ^= 1ULL << ((n + 7) & 63);
    set &= ~(1ULL << ((n + 3) & 63));
    return set >> ((n + 1) & 63) & 1 ? set : ~set;
}

const char *level(int n)
{
    switch (n) {
    case 0: return "none";
    case 1: return "low";
    case 2: return "medium";
    case 3: return "high";
    case 4: return "full";
    }
    return "?";
}

__attribute__((noinline)) int nine(int a, int b, int c, int d, int e, int f, int g, int h, int i)
{
    return a - b + c - d + e - f + g - h + i * 2;
}

__attribute__((noinline)) int swap_ends(int a, int b, int c, int d, int e, int f, int g, int h, int i)
{
    return nine(i, b, c, d, e, f, g, h, a);
}

int find(const int *values, int count, int wanted)
{
    int i;
    for (i = 0; i < count; i++) {
        if (values[i] == wanted)
            goto found;
        if (values[i] < 0)
            break;
    }
    return -1;
found:
    return i * 10;
}

long long weigh(const short *v, int n)
{
    long long sum = 0;
    for (int i = 0; i < n; i++)
        sum += v[i] * (i & 3);
    return sum;
}

int main(void)
{
    long long total = 0;
    int out = 0;
    int values[] = {4, 8, 15, 16, -23, 42};
    short weights[37];
    char copy[24];

    int first = grow(1000, 24, &total);
    printf("%d %lld\n", first, total);
    printf("%d %d\n", grow(1LL << 62, 4, &total), grow(0x7fffffffffffffffLL, 1, &total));
    first = narrow(70000, 3, &out);
    printf("%d %d\n", first, out);
    printf("%d %d\n", narrow(70000, 70000, &out), narrow(-2147483647, 1, &out));
    for (unsigned n = 0; n < 70; n += 23)
        printf("%llx ", bits(0x123456789abcdefULL * (n + 1), n));
    printf("\n");
    for (int i = 0; i < 6; i++)
        printf("%s ", level(i));
    printf("\n%d\n", swap_ends(1, 2, 3, 4, 5, 6, 7, 8, 9));
    printf("%d %d %d\n", find(values, 6, 15), find(values, 6, 42), find(values, 2, 15));
    for (int i = 0; i < 37; i++)
        weights[i] = (short)(i * 1777);
    printf("%lld\n", weigh(weights, 37));
    strcpy(copy, level(3));
    strcat(copy, level(1));
    printf("%s %d\n", copy, (int)strlen(copy));
    return 0;
}
