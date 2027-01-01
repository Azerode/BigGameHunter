/* Calls through the tables of Windows interfaces, whose functions remove their
 * own arguments on 32-bit x86. */
#ifndef _WIN32
#define __stdcall
#endif
#include <stdio.h>

struct shape;
struct table {
    int(__stdcall *grow)(struct shape *, int);
    int(__stdcall *release)(struct shape *);
};
struct shape {
    const struct table *methods;
    int size, used;
};

static int __stdcall grow(struct shape *s, int by) { return s->size += by; }
static int __stdcall release(struct shape *s) { return --s->used; }
static const struct table METHODS = {grow, release};

/* Hands its own parameters to another object, with a jump. */
__attribute__((noinline)) int __stdcall grow_second(struct shape *s, int by)
{
    return s[1].methods->grow(s + 1, by);
}

/* The argument is ready before the code that chooses. */
__attribute__((noinline)) int close_shape(struct shape *s, int how)
{
    if (s->methods->grow(s, how) < 0) {
        s->methods->release(s);
        return -1;
    }
    s->methods->release(s);
    return s->used + how;
}

/* Hands one value to a function that leaves its argument there. */
static void (*volatile hook)(int *);
static void count(int *n) { ++*n; }
__attribute__((noinline)) void resize(struct shape *s, int size, int used)
{
    void (*call)(int *) = hook;
    s->size = size;
    s->used = used;
    call(&s->used);
}

int main(int argc, char **argv)
{
    struct shape two[2] = {{&METHODS, argc, 4}, {&METHODS, 5, 6}};
    int (__stdcall *volatile call)(struct shape *, int) = grow_second;
    hook = count;
    resize(two + 1, 8, argc);
    printf("%d %d %d\n", call(two, argc), close_shape(two, 3), close_shape(two + 1, -90));
    return 0;
}
