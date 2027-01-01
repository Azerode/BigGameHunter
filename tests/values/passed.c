/* Functions that leave something in the register of floating point numbers, and
   that only pass it on to each other. None of them has such a parameter. */
#include <stdio.h>

struct node { struct node *left, *right; long count; double weight; };
typedef void handler(struct node *);

__attribute__((noinline)) void leave(struct node *n, int depth);
__attribute__((noinline)) void nothing(struct node *n) { n->count++; }
__attribute__((noinline)) void twice(struct node *n) { n->count *= 2; }
handler *volatile handlers[2] = {nothing, twice};

/* Ends with a copy of the weight. */
__attribute__((noinline)) void refresh(struct node *n)
{
    if (n->count > 5)
        n->weight = n->left ? n->left->weight * 2.0 : 0.5;
}

/* Ends with a call through a pointer. */
__attribute__((noinline)) void handle(struct node *n, int depth)
{
    if (n->count & 1)
        leave(n->left, depth + 1);
    handlers[depth & 1](n);
}

__attribute__((noinline)) void visit(struct node *n, int depth)
{
    if (n->count & 1)
        refresh(n);
    else
        handle(n, depth);
}

__attribute__((noinline)) void leave(struct node *n, int depth)
{
    if (!n || depth > 20)
        return;
    n->count++;
    visit(n, depth);
}

/* Nobody uses what this one leaves. */
__attribute__((noinline)) void clear(struct node *n) { n->count = 0; leave(n, 0); }

/* Has a parameter on the stack. */
__attribute__((noinline)) void seven(struct node *n, long a, long b, long c, long d, long e, long f)
{
    n->count += b * c - d * e + f;
    visit(n, (int)a);
}

/* This one does have such parameters, which it only gives back. */
__attribute__((noinline)) double either(int which, double x, double y) { return which ? x : y; }

int main(int argc, char **argv)
{
    struct node a = {0, 0, argc, 1.5}, b = {&a, 0, 3, 2.5};
    clear(&b);
    seven(&b, argc, 2, 3, 4, 5, 6);
    printf("%ld %g %g\n", b.count, b.weight, either(argc, a.weight, 4.0));
    return 0;
}
