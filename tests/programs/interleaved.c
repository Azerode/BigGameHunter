/* Arrays of small records, which compilers read and write several at a time. */
#include <stdio.h>

#define COUNT 67

unsigned char colours[3 * COUNT], grey[COUNT];
short stereo[2 * COUNT], left[COUNT], right[COUNT];
int records[4 * COUNT], totals[COUNT];

__attribute__((noinline)) void to_grey(unsigned char *restrict out, unsigned char *restrict in, int n)
{
    for (int i = 0; i < n; i++)
        out[i] = (in[3 * i] * 77 + in[3 * i + 1] * 150 + in[3 * i + 2] * 29) >> 8;
}

__attribute__((noinline)) void split(short *restrict a, short *restrict b, short *restrict in, int n)
{
    for (int i = 0; i < n; i++) {
        a[i] = in[2 * i];
        b[i] = in[2 * i + 1];
    }
}

__attribute__((noinline)) void join_swapped(short *restrict a, short *restrict b, short *restrict out, int n)
{
    for (int i = 0; i < n; i++) {
        out[2 * i] = b[i];
        out[2 * i + 1] = a[i];
    }
}

__attribute__((noinline)) void add_fields(int *restrict out, int *restrict in, int n)
{
    for (int i = 0; i < n; i++)
        out[i] = in[4 * i] + in[4 * i + 1] * 2 - in[4 * i + 2] + (in[4 * i + 3] ^ 5);
}

__attribute__((noinline)) void fill_fields(int *restrict out, int *restrict in, int n)
{
    for (int i = 0; i < n; i++) {
        out[4 * i] = in[i];
        out[4 * i + 1] = in[i] + 1;
        out[4 * i + 2] = -in[i];
        out[4 * i + 3] = 7;
    }
}

int main(void)
{
    unsigned int hash = 0;
    for (int i = 0; i < 3 * COUNT; i++)
        colours[i] = i * 37;
    for (int i = 0; i < 2 * COUNT; i++)
        stereo[i] = i * 311;
    for (int i = 0; i < 4 * COUNT; i++)
        records[i] = i * i - 5;
    to_grey(grey, colours, COUNT);
    split(left, right, stereo, COUNT);
    join_swapped(left, right, stereo, COUNT);
    add_fields(totals, records, COUNT);
    fill_fields(records, totals, COUNT);
    for (int i = 0; i < COUNT; i++)
        hash = hash * 31 + grey[i] + left[i] * 3 + right[i] * 5 + stereo[2 * i] + totals[i];
    for (int i = 0; i < 4 * COUNT; i++)
        hash = hash * 33 + records[i];
    printf("%u %d %d %d\n", hash, grey[5], totals[9], records[17]);
    return 0;
}
