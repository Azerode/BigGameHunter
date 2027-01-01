// Functions with checks, as distributions compile their programs, and the names
// that `stat` had before version 2.33 of the library.
#undef _FORTIFY_SOURCE
#define _FORTIFY_SOURCE 2
#define _GNU_SOURCE
#include <stdio.h>
#include <stdarg.h>
#include <string.h>
#include <syslog.h>
#include <unistd.h>
#include <sys/stat.h>
int __xstat(int, const char *, struct stat *);
__attribute__((noinline)) int say(char *out, int n, const char *f, ...) { char b[200]; va_list a; va_start(a, f); int r = vsnprintf(b, n, f, a); va_end(a); memcpy(out, b, n); return r; }
int main(int argc, char **argv) { char o[300], *p; struct stat s; int n = read(0, o, argc * 7); say(o, argc, "%d %s", n, argv[0]);
 if (asprintf(&p, "%d-%s", n, o) < 0) return 2; syslog(LOG_ERR, "x %s", p); readlink(argv[1], o, argc * 9); fgets(o, argc + 20, stdin); return __xstat(1, o, &s) + s.st_size; }
