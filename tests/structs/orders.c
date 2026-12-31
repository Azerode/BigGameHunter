/* Structures that several functions share, for a program without symbols. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct item {
    struct item *next;
    char *name;
    int count;
    double price;
};

struct order {
    int number;
    short state;
    struct item *first;
    void (*done)(int);
    long long total;
};

struct point {
    short x, y;
    int colour;
};

__attribute__((noinline)) void add(struct order *o, char *name, int count, double price)
{
    struct item *i = malloc(sizeof *i);
    i->name = name;
    i->count = count;
    i->price = price;
    i->next = o->first;
    o->first = i;
    o->total += count;
}

__attribute__((noinline)) struct item *find(struct order *o, const char *name)
{
    for (struct item *i = o->first; i; i = i->next)
        if (strcmp(i->name, name) == 0)
            return i;
    return NULL;
}

__attribute__((noinline)) void show(struct item *i)
{
    printf("%d %s %.2f\n", i->count, i->name, i->price);
}

__attribute__((noinline)) void finish(struct order *o)
{
    o->state = 2;
    if (o->done)
        o->done(o->number);
}

__attribute__((noinline)) int colours(struct point *p, int n)
{
    int sum = 0;
    for (int i = 0; i < n; i++)
        sum += p[i].colour * p[i].x - p[i].y;
    return sum;
}

__attribute__((noinline)) int sum(int *list, int n)
{
    int all = list[0] + list[1] * 2;
    for (int i = 2; i < n; i++)
        all += list[i];
    return all;
}

__attribute__((noinline)) void told(int number)
{
    printf("order %d\n", number);
}

struct point points[5] = {{1, 2, 3}, {4, 5, 6}, {7, 8, 9}, {10, 11, 12}, {13, 14, 15}};
int numbers[6] = {5, 4, 3, 2, 1, 7};

int main(int argc, char **argv)
{
    struct order o = {argc, 1, NULL, told, 0};
    add(&o, "pear", 3, 1.5);
    add(&o, argv[0], 1, 9.25);
    struct item *i = find(&o, "pear");
    if (i)
        show(i);
    finish(&o);
    printf("%lld %d %d %d\n", o.total, o.state, colours(points, argc + 3), sum(numbers, argc + 4));
    return 0;
}
