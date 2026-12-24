// Bit fields, packed structures, nested tables and unions.
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define KEPT __attribute__((noinline))

struct flags { unsigned a : 1, b : 3; int c : 5; unsigned d : 12; uint16_t e : 9; unsigned long long w : 40; };
struct vector { double x, y, z; float w[4]; };
struct inner { struct vector v[2]; char tag; short s[3][2]; };
#pragma pack(push, 1)
struct packed { char c; int i; double d; short s; };
#pragma pack(pop)
struct flexible { int n; int data[]; };
typedef enum { RED, GREEN = 3, BLUE } color;
typedef struct {
    color c;
    const char *name;
    int (*op)(int, int);
    union { int i; float f; char b[8]; };
} entry;

static int add(int a, int b) { return a + b; }
static int sub(int a, int b) { return a - b; }

entry entries[] = {{RED, "red", add, {1}}, {GREEN, "green", sub, {.f = 2.5f}}, {BLUE, "blue", 0, {3}}};
struct inner grid[2][3];
int matrix[3][4] = {{1, 2}, {0}, {9, 8, 7, 6}};
struct packed one = {'x', 77, 1.25, -3};
struct flags start = {1, 5, -3, 1000, 300, 0x123456789a};
char big[100];
int *where = &matrix[1][2];
struct vector *away = &grid[1][2].v[1];

KEPT int bits(struct flags *p, int v)
{
    p->b = v;
    p->c = -v;
    p->d++;
    if (p->a)
        p->a = 0;
    if (p->b == 3)
        p->e = 7;
    p->w += 5;
    return p->b + p->c + p->d + p->e;
}

KEPT double geometry(struct inner *g, int i, int j)
{
    g->v[i].w[j] += 1.5f;
    g->v[i].x = g->v[1 - i].y * 2;
    g->s[j % 3][i] = j;
    return g->v[i].x + g->v[i].w[j] + g->s[j % 3][i];
}

KEPT long long unaligned(struct packed *p)
{
    p->i *= 2;
    p->d += 1;
    p->s--;
    return p->i + (long long)p->d + p->s + p->c;
}

KEPT int sum(struct flexible *f)
{
    int s = 0;
    for (int i = 0; i < f->n; i++)
        s += f->data[i];
    return s;
}

KEPT int row(int r)
{
    int s = 0;
    for (int c = 0; c < 4; c++)
        s += matrix[r][c] * (c + 1);
    return s;
}

KEPT const entry *find(color c)
{
    for (int i = 0; i < 3; i++)
        if (entries[i].c == c)
            return &entries[i];
    return 0;
}

int main(void)
{
    struct { struct flexible f; int room[5]; } u = {{5}, {1, 2, 3, 4, 5}};
    struct inner local;
    struct flags copy = start;
    struct packed many[3];
    int products[2][5];
    memset(&local, 0, sizeof local);
    local.v[0].y = 1;
    local.v[1].y = 2;
    local.tag = 'q';
    grid[1][2] = local;
    grid[1][2].v[1].z = 9;
    printf("%g %g\n", geometry(&local, 0, 1), geometry(&local, 1, 2));
    for (int i = 0; i < 3; i++) {
        many[i] = one;
        many[i].i += i;
        printf("%d\n", (int)unaligned(&many[i]));
    }
    for (int i = 0; i < 2; i++)
        for (int j = 0; j < 5; j++)
            products[i][j] = i * j;
    printf("%d %d\n", products[1][4], row(0) + row(2));
    printf("%d %d %d %d\n", bits(&copy, 3), bits(&copy, 6), copy.a, (int)(copy.w >> 4));
    printf("%d\n", sum(&u.f));
    const entry *e = find(GREEN);
    printf("%s %d %g %s\n", e->name, e->op(9, 4), e->f, find(BLUE)->name);
    if (!find(7))
        puts("none");
    printf("%d %g %c %s\n", *where, away->z, local.tag, strcpy(big, "abc"));
    return 0;
}
