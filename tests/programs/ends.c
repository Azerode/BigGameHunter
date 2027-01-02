/* Loops that stop at the end, or at the start, of a text. */
#include <stdio.h>
volatile int one = 1;
static const char keys[] = "abcdef";
int main(void) {
    unsigned h = 7;
    for (const char *s = "BigGameHunter"; *s; s++) { h = h * 31 + *s; printf("%d ", h & 15); }
    printf("\n%u\n", h);
    for (const char *s = keys; s < keys + sizeof keys - 1; s++) printf("%c-", *s + one);
    const char *last = "one/two";
    for (const char *s = last + 6; s != last; s--) printf("%c", *s);
    printf("\n");
    return 0;
}
