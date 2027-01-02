/* Results of calls through a pointer that are floating-point numbers. */
#include <stdio.h>

struct shape {
    double (*area)(struct shape *);
    float (*scale)(int);
    int (*next)(int);
    const char *name;
    double side;
};

#define APART __attribute__((noinline))

/* The result joins another value before the code reads it. */
APART double either(struct shape *s, int way) {
    double one;
    if (way)
        one = s->area(s);
    else
        one = s->side * 2;
    printf("%.2f\n", one + 1);
    return one;
}

/* The result is only what the function returns. */
APART double last(struct shape *s, int way) {
    if (way)
        return s->area(s);
    return s->side * 2;
}

APART float scaled(struct shape *s, int way, float by) {
    float one;
    if (way)
        one = s->scale(way);
    else
        one = by * 2;
    puts("scaled");
    return one * by;
}

/* This one is a whole number, which the code converts. */
APART void each(struct shape *s, int n, double *list) {
    int i;
    for (i = 0; i < n; i++) {
        double one = list[i];
        if (n == 3)
            one = s->next(i);
        list[i] = one + 1;
    }
}

static int told;
static int tell(int n) { told += n; return n * 3; }
static double square(struct shape *s) { return s->side * s->side; }
static float half(int n) { return n / 2.0f; }

int main(int argc, char **argv) {
    struct shape s;
    double list[3] = {1, 2, 3};
    int i;
    s.area = square;
    s.side = 3.5;
    s.scale = half;
    s.next = tell;
    s.name = "square";
    for (i = 0; i < 6; i += 2)
        printf("%.2f %.2f %.2f\n", either(&s, i), last(&s, i), scaled(&s, i, 1.5f));
    each(&s, 3, list);
    printf("%s %.2f %d\n", s.name, list[2], told);
    return 0;
}
