/* Conditions, loops and jumps. */
#include <stdio.h>

int classify(int c)
{
    if (c < 0)
        return -1;
    else if (c == 0)
        return 0;
    return c > 100 ? 2 : 1;
}

int both(int a, int b)
{
    if (a > 0 && b > 0)
        return 1;
    if (a < 0 || b < -5)
        return 2;
    return 3;
}

int count_primes(int limit)
{
    int count = 0;
    for (int n = 2; n < limit; n++) {
        int prime = 1;
        for (int d = 2; d * d <= n; d++) {
            if (n % d == 0) {
                prime = 0;
                break;
            }
        }
        if (prime)
            count++;
    }
    return count;
}

int skip_some(int n)
{
    int sum = 0;
    for (int i = 0; i < n; i++) {
        if (i % 3 == 0)
            continue;
        if (i > 50)
            break;
        sum += i;
    }
    return sum;
}

int digits(unsigned n)
{
    int count = 0;
    do {
        n /= 10;
        count++;
    } while (n != 0);
    return count;
}

int collatz(long n)
{
    int steps = 0;
    while (n != 1) {
        if (n & 1)
            n = 3 * n + 1;
        else
            n = n / 2;
        steps++;
    }
    return steps;
}

int find_pair(int target)
{
    int i, j;
    for (i = 1; i < 30; i++)
        for (j = i; j < 30; j++)
            if (i * j == target)
                goto found;
    return -1;
found:
    return i * 100 + j;
}

int forever(int start)
{
    int turns = 0;
    while (1) {
        start = start * 7 % 101;
        turns++;
        if (start == 1)
            return turns;
        if (turns > 500)
            break;
    }
    return -turns;
}

int gcd(int a, int b)
{
    return b == 0 ? a : gcd(b, a % b);
}

int main(void)
{
    int values[] = {-7, 0, 5, 100, 101};
    for (int i = 0; i < 5; i++)
        printf("%d ", classify(values[i]));
    printf("\n%d %d %d %d\n", both(1, 1), both(-1, 1), both(1, -9), both(1, -2));
    printf("%d %d %d\n", count_primes(100), skip_some(20), skip_some(100));
    printf("%d %d %d\n", digits(0), digits(12345), digits(4000000000u));
    printf("%d %d\n", collatz(27), collatz(1));
    printf("%d %d\n", find_pair(35), find_pair(997));
    printf("%d %d\n", forever(3), forever(0));
    printf("%d\n", gcd(1071, 462));
    return 0;
}
