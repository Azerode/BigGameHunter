// Values that have a name: in lists of the program, with and without a name of
// their own, and those that functions of the system receive.
#include <stdio.h>
#include <stdlib.h>

enum color { RED, GREEN = 5, BLUE, LAST = -1 };
typedef enum { OPEN = 1, CLOSED = 2, LOCKED = 4, HIDDEN = 64 } state;
// The same name in two lists.
enum first { NOTHING, SAME = 7 };
enum second { NOBODY, SAMPLE, OTHER = 9 };

struct door {
    enum color color;
    state state;
    enum color many[3];
    enum second who;
};

struct door front = {BLUE, OPEN | LOCKED, {RED, GREEN, LAST}, OTHER};
enum color wanted = GREEN;

const char *name(enum color c)
{
    switch (c) {
    case RED:
        return "red";
    case GREEN:
        return "green";
    case BLUE:
        return "blue";
    default:
        return "none";
    }
}

enum color next(struct door *d)
{
    if (d->color == GREEN)
        return BLUE;
    d->state |= LOCKED;
    d->state &= ~HIDDEN;
    return d->state & CLOSED ? RED : GREEN;
}

int count(state s)
{
    int n = 0;
    if (s & OPEN)
        n++;
    if (s == (OPEN | CLOSED))
        n += 7;
    return n;
}

int main(int argc, char **argv)
{
    struct door *d = argc > 1 ? malloc(sizeof *d) : &front;
    enum first f = argc == 1 ? SAME : NOTHING;
    d->who = SAMPLE;
    d->many[1] = LAST;
    printf("%s %s\n", name(next(d)), name(wanted));
    d->state = OPEN | HIDDEN;
    printf("%d %d %d\n", count(d->state), d->who, f);
    return 0;
}
