/* The ways 32-bit code passes arguments, and 64-bit values in two registers. */
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#include <windows.h>
#else
#define __stdcall __attribute__((stdcall))
#define __fastcall __attribute__((fastcall))
#endif
#define KEEP __attribute__((noinline))

typedef int (__stdcall *operation)(int, int, int);

KEEP int __stdcall three(int a, int b, int c) { return a * 100 + b * 10 + c; }
KEEP int __fastcall fast(int a, int b, int c) { return a * 100 - b * 10 + c; }
KEEP __attribute__((thiscall)) int method(int *self, int x) { *self += x; return *self * 2; }
KEEP static int local(int a, int b, int c) { return a * 7 + b * 5 - c * 3; }
KEEP static double half(double x, float y) { return x / 2 + y; }
KEEP long long __stdcall big(long long x, int k) { return x * 3 + k; }
KEEP int compare(const void *a, const void *b) { return *(const int *)a - *(const int *)b; }

KEEP int through(operation f, int n)
{
    int total = 0;
    for (int i = 0; i < n; i++)
        total += f(i, n, 1);
    return total;
}

#ifdef _WIN32
/* Calls the same functions often enough for their pointers to stay in registers. */
KEEP int lengths(const char **names, int n)
{
    char text[64];
    int total = 0;
    for (int i = 0; i < n; i++) {
        lstrcpyA(text, names[i]);
        lstrcatA(text, "32");
        lstrcatA(text, names[n - 1 - i]);
        total = total * 10 + lstrlenA(text);
    }
    return total;
}
#endif

int main(int argc, char **argv)
{
    int state = argc + 4;
    int v[5] = {4, 2, 9, argc, 7};
    int a = three(1, 2, 3), b = fast(4, 5, 6);
    printf("%d %d\n", a, b);
    a = method(&state, 6);
    printf("%d %d\n", a, state);
    printf("%d %.2f\n", local(argc, 2, 3), half(argc * 3.0, 1.5f));
    printf("%lld\n", big(1234567890123LL, argc));
    printf("%d\n", through(three, argc + 3));
    qsort(v, 5, sizeof *v, compare);
    printf("%d %d %d\n", v[0], v[2], v[4]);
#ifdef _WIN32
    const char *names[] = {"win", "kernel", "a"};
    SetLastError(argc + 41);
    printf("%lu %d\n", GetLastError(), lengths(names, 3));
    void *p = VirtualAlloc(NULL, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    printf("%d\n", p != NULL);
    VirtualFree(p, 0, MEM_RELEASE);
#endif
    return 0;
}
