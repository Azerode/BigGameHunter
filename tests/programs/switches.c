/* Dense, sparse and falling-through switch statements. */
#include <stdio.h>

const char *day_name(int day)
{
    switch (day) {
    case 1: return "Monday";
    case 2: return "Tuesday";
    case 3: return "Wednesday";
    case 4: return "Thursday";
    case 5: return "Friday";
    case 6: return "Saturday";
    case 7: return "Sunday";
    default: return "unknown";
    }
}

int calculate(char op, int a, int b)
{
    int result = 0;
    switch (op) {
    case '+': result = a + b; break;
    case '-': result = a - b; break;
    case '*': result = a * b; break;
    case '/':
        if (b == 0) {
            printf("division by zero\n");
            return -1;
        }
        result = a / b;
        break;
    default:
        printf("bad operator %c\n", op);
    }
    return result;
}

int sparse(int code)
{
    switch (code) {
    case 200: return 1;
    case 301:
    case 302: return 2;
    case 404: return 3;
    case 500: return 4;
    }
    return 0;
}

int fall(int n)
{
    int total = 0;
    switch (n) {
    case 5: total += 50;
    case 4: total += 40;
    case 3: total += 30; break;
    case 2: total += 20;
    case 1: total += 10;
    case 0: total += 1; break;
    default: total = -1;
    }
    return total;
}

int count_words(const char *s)
{
    int words = 0, inside = 0;
    for (; *s; s++) {
        switch (*s) {
        case ' ':
        case '\t':
        case '\n':
            inside = 0;
            continue;
        case '#':
            return words;
        default:
            break;
        }
        if (!inside) {
            inside = 1;
            words++;
        }
    }
    return words;
}

int main(void)
{
    for (int i = 0; i <= 8; i++)
        printf("%s ", day_name(i));
    printf("\n");
    printf("%d %d %d %d %d %d\n", calculate('+', 7, 5), calculate('-', 7, 5), calculate('*', 7, 5),
           calculate('/', 7, 5), calculate('/', 7, 0), calculate('%', 7, 5));
    int codes[] = {200, 301, 302, 303, 404, 500, -1};
    for (int i = 0; i < 7; i++)
        printf("%d ", sparse(codes[i]));
    printf("\n");
    for (int i = -1; i < 7; i++)
        printf("%d ", fall(i));
    printf("\n%d\n", count_words("one two\tthree\n four # five"));
    return 0;
}
