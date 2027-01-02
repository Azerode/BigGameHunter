/* Variables that an optimised program only keeps in registers. */
#include <stdio.h>
#include <stdlib.h>

struct item {
    struct item *next;
    int price;
    int count;
};

#define APART __attribute__((noinline))

/* Each name belongs to one value, and two of them change in the loop. */
APART int total(struct item *list, int limit) {
    int sum = 0;
    struct item *best = list;
    for (struct item *now = list; now; now = now->next) {
        int cost = now->price * now->count;
        if (cost > limit)
            sum += cost - limit;
        if (now->price > best->price)
            best = now;
    }
    printf("best %d\n", best->count);
    return sum;
}

static void reverse(int *first, int *last) {
    while (first < last) {
        int kept = *first;
        *first++ = *last;
        *last-- = kept;
    }
}

/* The function copied inside this one has names too. */
APART void turn(int *numbers, int size) {
    printf("turn %d\n", size);
    reverse(numbers, numbers + size - 1);
}

APART double mean(const double *values, int size) {
    double whole = 0;
    for (int at = 0; at < size; at++)
        whole += values[at] * values[at];
    return whole / size;
}

int main(int argc, char **argv) {
    struct item items[3] = {{0, 5 + argc, 2}, {0, 9, argc}, {0, 1, 7}};
    int numbers[5] = {1, 2, 3, 4, argc};
    double values[3] = {1.5, argc, 2.5};
    items[0].next = &items[1];
    items[1].next = &items[2];
    printf("%d\n", total(items, 8));
    turn(numbers, 5);
    for (int i = 0; i < 5; i++)
        printf("%d ", numbers[i]);
    printf("%.3f\n", mean(values, 3));
    return 0;
}
