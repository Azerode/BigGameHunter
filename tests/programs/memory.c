/* Arrays, strings, pointers, structures and the heap. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct point {
    int x, y;
};

struct item {
    char name[16];
    int count;
    double price;
    struct item *next;
};

void sort(int *values, int count)
{
    for (int i = 0; i < count - 1; i++) {
        for (int j = 0; j < count - 1 - i; j++) {
            if (values[j] > values[j + 1]) {
                int swap = values[j];
                values[j] = values[j + 1];
                values[j + 1] = swap;
            }
        }
    }
}

void reverse(char *text)
{
    int left = 0, right = (int)strlen(text) - 1;
    while (left < right) {
        char c = text[left];
        text[left++] = text[right];
        text[right--] = c;
    }
}

size_t my_length(const char *s)
{
    const char *p = s;
    while (*p)
        p++;
    return p - s;
}

struct item *push(struct item *list, const char *name, int count, double price)
{
    struct item *item = malloc(sizeof *item);
    if (!item)
        exit(1);
    strcpy(item->name, name);
    item->count = count;
    item->price = price;
    item->next = list;
    return item;
}

double total(const struct item *list)
{
    double sum = 0;
    for (; list; list = list->next)
        sum += list->count * list->price;
    return sum;
}

void move(struct point *p, int dx, int dy)
{
    p->x += dx;
    p->y += dy;
}

void swap(int *a, int *b)
{
    int t = *a;
    *a = *b;
    *b = t;
}

int matrix_trace(void)
{
    int m[4][4];
    for (int i = 0; i < 4; i++)
        for (int j = 0; j < 4; j++)
            m[i][j] = i * 4 + j;
    int trace = 0;
    for (int i = 0; i < 4; i++)
        trace += m[i][i];
    return trace;
}

unsigned checksum(const unsigned char *data, int size)
{
    unsigned sum = 0;
    while (size-- > 0)
        sum = (sum << 1 | sum >> 31) ^ *data++;
    return sum;
}

int main(void)
{
    int values[] = {5, 2, 9, 1, 7, 3};
    sort(values, 6);
    for (int i = 0; i < 6; i++)
        printf("%d ", values[i]);
    printf("\n");

    char text[32];
    strcpy(text, "decompiler");
    reverse(text);
    printf("%s %d\n", text, (int)my_length(text));

    char greeting[] = "hello, world";
    greeting[0] = 'H';
    printf("%s %u\n", greeting, checksum((const unsigned char *)greeting, 12));

    struct item *list = NULL;
    list = push(list, "apple", 3, 0.5);
    list = push(list, "pear", 2, 0.75);
    printf("%.2f %s\n", total(list), list->name);
    while (list) {
        struct item *next = list->next;
        free(list);
        list = next;
    }

    struct point p = {1, 2};
    move(&p, 10, 20);
    int a = 1, b = 2;
    swap(&a, &b);
    printf("%d %d %d %d\n", p.x, p.y, a, b);
    printf("%d\n", matrix_trace());

    int *heap = calloc(10, sizeof(int));
    for (int i = 0; i < 10; i++)
        heap[i] = i * i;
    int sum = 0;
    for (int *q = heap; q < heap + 10; q++)
        sum += *q;
    printf("%d\n", sum);
    free(heap);
    return 0;
}
