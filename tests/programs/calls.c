/* Many parameters, recursion, output parameters and large frames. */
#include <stdio.h>
#include <string.h>

int nine(int a, int b, int c, int d, int e, int f, int g, int h, int i)
{
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h + 9 * i;
}

double blend(double a, int n, double b, char c, double d)
{
    return a * n + b * c + d;
}

int parse(const char *text, int *value)
{
    int sign = 1, result = 0;
    if (*text == '-') {
        sign = -1;
        text++;
    }
    if (*text < '0' || *text > '9')
        return 0;
    while (*text >= '0' && *text <= '9')
        result = result * 10 + (*text++ - '0');
    *value = sign * result;
    return 1;
}

int is_even(unsigned n);

int is_odd(unsigned n)
{
    return n == 0 ? 0 : is_even(n - 1);
}

int is_even(unsigned n)
{
    return n == 0 ? 1 : is_odd(n - 1);
}

int large_frame(int seed)
{
    char buffer[10000];
    memset(buffer, seed, sizeof buffer);
    int sum = 0;
    for (int i = 0; i < 10000; i += 100)
        sum += buffer[i];
    return sum;
}

void hanoi(int n, char from, char to, char other, int *moves)
{
    if (n == 0)
        return;
    hanoi(n - 1, from, other, to, moves);
    ++*moves;
    if (n == 3)
        printf("%c->%c ", from, to);
    hanoi(n - 1, other, to, from, moves);
}

void print_bits(unsigned n)
{
    char out[33];
    for (int i = 31; i >= 0; i--)
        out[31 - i] = (n >> i & 1) ? '1' : '0';
    out[32] = '\0';
    printf("%s\n", out);
}

int main(void)
{
    int value = 0, moves = 0;
    char line[64];
    printf("%d\n", nine(1, 2, 3, 4, 5, 6, 7, 8, 9));
    printf("%.2f\n", blend(1.5, 2, 2.5, 3, 4.5));
    if (parse("-1234", &value))
        printf("%d\n", value);
    printf("%d %d\n", parse("x", &value), is_odd(7));
    printf("%d\n", large_frame(3));
    hanoi(4, 'A', 'C', 'B', &moves);
    printf("%d\n", moves);
    print_bits(0xa5a5u);
    sprintf(line, "%s-%03d-%x", "id", 7, 255);
    printf("%s %d\n", line, (int)strlen(line));
    if (sscanf("12 34", "%d %d", &value, &moves) == 2)
        printf("%d\n", value + moves);
    fprintf(stdout, "done %c\n", 'x');
    return 0;
}
