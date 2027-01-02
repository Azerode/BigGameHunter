/* Calls through a pointer whose arguments several branches prepare, and a
   structure of functions. */
#include <stdio.h>
#define APART __attribute__((noinline))
volatile int one = 1;
APART int add(int a, int b) { return a + b; }
APART int mul(int a, int b) { return a * b; }
APART int show(const char *s, int n, int k) { printf("%s %d %d\n", s, n, k); return n; }
struct ops { int (*two)(int, int); int (*say)(const char *, int, int); };
struct ops plain = {add, show}, other = {mul, show};
APART int pick(struct ops *o, int k, int v)
{
    int r;
    if (k == 0) r = o->two(v, 3);
    else if (k == 1) { one = 1; r = o->two(v + k, v); }
    else r = o->two(7, k);
    return r + 1;
}
APART int say(struct ops *o, int k)
{
    if (k > 5) return o->say("large", k, 1);
    if (k < 0) { k = -k; return o->say("negative", k, 2); }
    return o->say("small", k, k * 2);
}
APART void tell(struct ops *o, int k)
{
    const char *s;
    int n;
    switch (k) {
    case 1: s = "first"; n = 10; break;
    case 2: s = "second"; n = one; break;
    case 3: s = "third"; n = k * k; break;
    default: return;
    }
    o->say(s, n, k);
    o->say("again", k, n);
}
int main(void)
{
    for (int i = 0; i < 4; i++) { printf("%d\n", pick(i & 1 ? &plain : &other, i, i + 5)); tell(&plain, i); }
    printf("%d\n", say(&plain, 9 * one) + say(&other, -4 * one) + say(&plain, 2 * one));
    return 0;
}
