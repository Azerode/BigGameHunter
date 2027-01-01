/* Functions whose result is easy to miss: numbers go through registers that
   also serve for something else, and some ways out leave no result. */
#include <math.h>
#include <stdio.h>

#if defined(__x86_64__) || defined(__i386__)
typedef long double wide;
#else
typedef double wide;
#endif

/* Laid out in the same way by every system. */
struct value {
    double number;
    long long whole;
    int kind;
    int unused;
};

struct counter {
    int left;
    int freed;
    double total;
};

static volatile int sink;

/* The number goes through a pointer: the result only says whether there is one. */
__attribute__((noinline)) int to_number(const struct value *v, double *out)
{
    if (v->kind == 1) {
        *out = v->number;
        return 1;
    }
    if (v->kind == 2) {
        *out = (double)v->whole;
        return 1;
    }
    return 0;
}

/* The caller wants the number, and gets the other answer through a pointer. */
__attribute__((noinline)) double number_or_zero(const struct value *v, int *found)
{
    double n = 0.0;
    int is = to_number(v, &n);
    if (found)
        *found = is;
    return is ? n : 0.0;
}

__attribute__((noinline)) void finish(struct counter *c)
{
    c->freed = 1;
    sink = c->freed;
}

/* No result, and one way out after a call. */
__attribute__((noinline)) void release(struct counter *c)
{
    if (--c->left == 0)
        finish(c);
}

/* No result, but the last thing it computes is a number. */
__attribute__((noinline)) void add(struct counter *c, double n)
{
    c->total += n;
    if (c->total > 100.0)
        c->total -= 100.0;
}

/* Sum that keeps more digits, as SQLite does to read numbers. */
__attribute__((noinline)) double scaled(long long mantissa, int exponent)
{
    wide r = (wide)mantissa;
    while (exponent > 0) {
        r *= (wide)10;
        exponent--;
    }
    while (exponent < 0) {
        r /= (wide)10;
        exponent++;
    }
    return (double)r;
}

__attribute__((noinline)) int compare(double a, double b)
{
    wide x = a, y = b;
    if (x < y)
        return -1;
    return x > y;
}

__attribute__((noinline)) double rest(double a, double b)
{
    double m = fmod(a, b);
    if (m * b < 0)
        m += b;
    return m;
}

__attribute__((noinline)) long long down(double x)
{
    return (long long)floor(x);
}

__attribute__((noinline)) long long up(double x)
{
    return (long long)ceil(x);
}

int main(void)
{
    struct value values[] = {{2.5, 0, 1, 0}, {0.0, -7, 2, 0}, {9.0, 9, 3, 0}};
    struct counter c = {2, 0, 99.0};
    for (int i = 0; i < 3; i++) {
        int found = -1;
        double n = number_or_zero(&values[i], &found);
        double m = -1.0;
        int is = to_number(&values[i], &m);
        printf("%d %.3f %d %.3f\n", found, n, is, m);
        add(&c, n);
    }
    release(&c);
    printf("%d %d %.3f\n", c.left, c.freed, c.total);
    release(&c);
    printf("%d %d %.3f\n", c.left, c.freed, c.total);
    printf("%.6f %.6f %.1f\n", scaled(123456, -3), scaled(-5, -2), scaled(7, 3));
    printf("%d %d %d\n", compare(1.5, 2.5), compare(2.5, 1.5), compare(3.0, 3.0));
    printf("%.3f %.3f %.3f\n", rest(7.5, 2.0), rest(-7.5, 2.0), rest(7.5, -2.0));
    printf("%d %d %d %d\n", (int)down(2.7), (int)down(-2.7), (int)up(2.2), (int)up(-2.2));
    return 0;
}
