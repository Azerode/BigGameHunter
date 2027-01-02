/* A small interpreter that jumps to an address taken from a table. */
#include <stdio.h>

enum { PUSH, ADD, MUL, DUP, SWAP, LESS, JUMP_IF, PRINT, DROP, STOP };

static int steps;

int run(const unsigned char *code, int *stack) {
    static const void *const places[] = {&&push, &&add, &&mul, &&dup, &&swap, &&less, &&jump_if, &&print, &&drop, &&stop};
    const unsigned char *at = code;
    int *top = stack;
#define NEXT steps++; goto *places[*at++ & 15]
    NEXT;
push:
    *top++ = *at++;
    NEXT;
add:
    top--;
    top[-1] += top[0];
    NEXT;
mul:
    top--;
    top[-1] *= top[0];
    NEXT;
dup:
    top[0] = top[-1];
    top++;
    NEXT;
swap: {
    int first = top[-1];
    top[-1] = top[-2];
    top[-2] = first;
    NEXT;
}
less:
    top--;
    top[-1] = top[-1] < top[0];
    NEXT;
jump_if:
    if (*--top)
        at = code + *at;
    else
        at++;
    NEXT;
print:
    printf("%d\n", top[-1]);
    NEXT;
drop:
    top--;
    NEXT;
stop:
    return top[-1];
}

int main(void) {
    /* Prints the powers of 3 under 1000, then gives the next one. */
    static const unsigned char code[] = {PUSH, 1, PRINT, PUSH, 3, MUL, DUP, PUSH, 250, PUSH, 4, MUL, LESS, JUMP_IF, 2, STOP};
    int stack[16];
    int last = run(code, stack);
    printf("last %d, %d steps\n", last, steps);
    return 0;
}
