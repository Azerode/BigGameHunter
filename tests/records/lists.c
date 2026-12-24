// Structures reached through pointers, tables and local variables.
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct point { int x, y; };

enum kind { KIND_A, KIND_B = 5 };

typedef struct {
    char name[16];
    double value;
    struct point at[2];
    union { int whole; float part; } u;
    union { long a; void *b; };
    unsigned flag : 1, mode : 3;
    enum kind kind;
    bool on;
} Item;

struct node {
    struct node *next;
    Item *item;
    int count;
    int (*check)(int);
};

static struct node *head;
Item table[3] = {{"one", 1.5, {{1, 2}, {3, 4}}, {7}, {9}, 1, 5, KIND_B, true}};
const char *names[] = {"a", "b", 0};

static int positive(int x)
{
    return x > 0;
}

static struct node *push(struct node *list, Item *item)
{
    struct node *made = malloc(sizeof *made);
    made->next = list;
    made->item = item;
    made->count = list ? list->count + 1 : 1;
    made->check = positive;
    return made;
}

static double total(const struct node *n)
{
    double sum = 0;
    for (; n; n = n->next)
        sum += n->item->value * n->count + n->item->at[1].y;
    return sum;
}

int main(int argc, char **argv)
{
    Item local;
    struct point corners[3];
    static int calls;
    memset(&local, 0, sizeof local);
    strcpy(local.name, "local");
    local.value = 2.25;
    local.at[1].x = argc;
    local.at[1].y = 6;
    local.u.whole = 3;
    local.kind = KIND_A;
    local.flag = 1;
    for (int i = 0; i < 3; i++) {
        corners[i].x = i;
        corners[i].y = i * i;
        table[i].at[0].x += corners[i].y;
        calls++;
    }
    head = push(head, &table[0]);
    head = push(head, &local);
    printf("%.2f %d %s %d %d\n", total(head), head->check(calls), head->item->name, table[2].at[0].x, corners[2].y);
    return 0;
}
