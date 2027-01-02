#include <stdio.h>
/* A structure of three numbers just before an array. One function writes two
   of its numbers at once, so it looks larger than it is. */
typedef long long __attribute__((may_alias)) both;
struct three { int a, b, c; };
struct frame { struct three q; int v[5]; };
__attribute__((noinline)) void triple(struct three *t, int n) { *(both *)t = (unsigned)n | (long long)(n * 2) << 32; t->c = n * 3; }
__attribute__((noinline)) int sum(const int *v, int n) { int s = 0; for (int i = 0; i < n; i++) s += v[i]; return s; }
volatile int one = 1;
int main(void) {
    struct frame f;
    int n = one;
    f.v[0] = 1; f.v[1] = 2; f.v[2] = 3; f.v[3] = n; f.v[4] = 7;
    printf("%d\n", sum(f.v, 5));
    triple(&f.q, n + 3);
    printf("%d %d %d\n", f.q.a, f.q.b, f.q.c);
    printf("%d\n", sum(f.v, 4));
    return 0;
}
