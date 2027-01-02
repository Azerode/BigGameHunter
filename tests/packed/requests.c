/* A program that asks Linux without the C library. */
#include <sys/syscall.h>
#include <stdio.h>
#include <string.h>
#define APART __attribute__((noinline))
#if defined(__x86_64__)
static long ask(long n, long a, long b, long c) { long r; __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c) : "rcx", "r11", "memory"); return r; }
#elif defined(__i386__)
static long ask(long n, long a, long b, long c) { long r; __asm__ volatile("int $0x80" : "=a"(r) : "a"(n), "b"(a), "c"(b), "d"(c) : "memory"); return r; }
#else
static long ask(long n, long a, long b, long c) { register long x8 __asm__("x8") = n, x0 __asm__("x0") = a, x1 __asm__("x1") = b, x2 __asm__("x2") = c; __asm__ volatile("svc 0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2) : "memory"); return x0; }
#endif
APART long say(const char *text) { return ask(SYS_write, 1, (long)text, strlen(text)); }
APART long wrong(void) { return ask(SYS_close, 999, 0, 0); }
APART int same(void) { char where[200]; long n = ask(SYS_getcwd, (long)where, sizeof where, 0); return n > 1 && where[0] == '/' && strlen(where) == (size_t)n - 1; }
APART long any(int which, long a) { return ask(which ? SYS_getpid : SYS_close, a, 0, 0); }
int main(void) {
    long n = say("straight to the system\n");
    printf("%ld %ld %d %d %ld\n", n, wrong(), same(), any(1, 0) > 0, any(0, 777));
    return 0;
}
