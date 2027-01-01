/* Calls through pointers, whose arguments only the registers tell. */
#include <stdio.h>

struct table {
    void (*release)(void *);
    int (*compare)(const char *, const char *);
    long (*move)(void *, long, int);
    void (*rest)(void);
};

static int released;
__attribute__((noinline)) void release(void *p) { released += p != 0; }
__attribute__((noinline)) int compare(const char *a, const char *b) { return *a - *b; }
__attribute__((noinline)) long move(void *p, long by, int how) { return *(int *)p + by * how; }
struct table *volatile current;

/* The argument is already in its register, and the function reads it. */
__attribute__((noinline)) void drop(void *p)
{
    if (p)
        current->release(p);
}

/* The arguments are ready before the code that chooses. */
__attribute__((noinline)) long choose(struct table *t, int *p, int how)
{
    if (how > 5)
        return t->move(p, 7, how + 1);
    return t->move(p, 9, 3);
}

/* Two functions, one variable. */
__attribute__((noinline)) int find(int (*order)(const char *, const char *), const char **list, const char *what)
{
    int i = 0;
    while (list[i] && order(list[i], what) != 0)
        i++;
    return i;
}

int main(int argc, char **argv)
{
    static struct table t = {release, compare, move, 0};
    const char *list[] = {"one", "two", "three", 0};
    int x = argc;
    current = &t;
    drop(&x);
    printf("%ld %ld %d %d\n", choose(&t, &x, argc), choose(&t, &x, argc + 9), find(t.compare, list, "two"), released);
    return 0;
}
