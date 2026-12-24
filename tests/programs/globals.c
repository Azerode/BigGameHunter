/* Global data, static variables, tables and callbacks. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int counter = 5;
static int table[8] = {1, 1, 2, 3, 5, 8, 13, 21};
static const char *colors[] = {"red", "green", "blue"};
char message[32] = "status: ok";
double ratio = 1.25;
static int cache[50];

int next_id(void)
{
    static int id = 100;
    return id++;
}

int cached_square(int n)
{
    if (n < 0 || n >= 50)
        return -1;
    if (cache[n] == 0)
        cache[n] = n * n;
    return cache[n];
}

static int twice(int x)
{
    return 2 * x;
}

static int negate(int x)
{
    return -x;
}

static int (*const operations[])(int) = {twice, negate};

int apply(int (*f)(int), int n)
{
    return f(n);
}

int by_value(const void *a, const void *b)
{
    return *(const int *)a - *(const int *)b;
}

int main(void)
{
    counter += 3;
    printf("%d %d\n", counter, table[4]);
    for (int i = 0; i < 3; i++)
        printf("%s%c", colors[i], i < 2 ? ',' : '\n');
    message[0] = 'S';
    puts(message);
    ratio *= 2;
    printf("%.2f\n", ratio);
    next_id();
    printf("%d %d\n", next_id(), next_id());
    printf("%d %d %d\n", cached_square(7), cached_square(7), cached_square(70));
    printf("%d %d\n", apply(twice, 21), apply(operations[1], 5));
    int numbers[] = {9, -4, 7, 0, 3};
    qsort(numbers, 5, sizeof(int), by_value);
    for (int i = 0; i < 5; i++)
        printf("%d ", numbers[i]);
    printf("\n");
    int sum = 0;
    for (int i = 0; i < 8; i++)
        sum += table[i];
    printf("%d %d\n", sum, (int)strlen(message));
    return 0;
}
