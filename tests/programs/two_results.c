/* Results in several registers, and results that only a table of functions shows. */
#include <stdio.h>
#include <stddef.h>

struct text {
    const char *start;
    size_t size;
};
struct pair {
    long quotient, rest;
};
struct mixed {
    long sum;
    double mean;
};
struct point {
    double x, y;
};
struct three {
    int a, b, c;
};

#define APART __attribute__((noinline))

APART struct text cut(const char *s, char c)
{
    struct text t;
    const char *end = s;
    while (*end && *end != c)
        end++;
    t.start = s;
    t.size = (size_t)(end - s);
    return t;
}

APART struct pair divide(long a, long b)
{
    struct pair p;
    if (b == 0) {
        p.quotient = 0;
        p.rest = -1;
        return p;
    }
    p.quotient = a / b;
    p.rest = a % b;
    return p;
}

/* Gives at once what another function gives. */
APART struct pair again(long a)
{
    return divide(a * 3, 7);
}

APART long rest(long a)
{
    return divide(a, 5).rest;
}

APART struct mixed mean(const int *v, int n)
{
    struct mixed m = {0, 0};
    for (int i = 0; i < n; i++)
        m.sum += v[i];
    m.mean = (double)m.sum / n;
    return m;
}

APART struct point turn(struct point p, double k)
{
    struct point out = {p.x * k - p.y, p.y * k + p.x};
    return out;
}

APART struct three triple(int n)
{
    struct three t = {n, n * 2, n * 3};
    return t;
}

static long total;

/* Gives back what it has just stored. */
APART long add(long n)
{
    return total += n;
}

APART int put(int *list, int v)
{
    return list[1] = v;
}

long (*const table[])(long) = {add, rest};
int (*volatile store)(int *, int) = put;

volatile int one = 1;

int main(void)
{
    int n = one, i, last, v[4] = {1, 2, 3, n};
    struct text t = cut("name=value", '=');
    printf("%.*s %d\n", (int)t.size, t.start, (int)t.size);
    struct pair p = divide(n + 99, n + 6);
    printf("%ld %ld\n", p.quotient, p.rest);
    p = again(n + 20);
    printf("%ld %ld\n", p.quotient, p.rest);
    struct mixed m = mean(v, 4);
    printf("%ld %f\n", m.sum, m.mean);
    struct point r = {n, 2};
    r = turn(r, 1.5);
    printf("%f %f\n", r.y, r.x);
    struct three q = triple(n + 3);
    printf("%d %d %d\n", q.a, q.b, q.c);
    for (i = 0; i < 4; i++)
        printf("%ld\n", table[i & 1](i + n));
    last = store(v, 9);
    printf("%d %d\n", last, v[1]);
    return 0;
}
