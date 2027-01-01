// Structures that the functions of Linux receive, and the values of their fields.
#define _GNU_SOURCE
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <dirent.h>
#include <poll.h>
#include <signal.h>
#include <termios.h>
#include <unistd.h>
#include <pwd.h>

struct stat last;
struct tm today;

__attribute__((noinline)) int age(const struct tm *t) { return 2027 - (t->tm_year + 1900) + (t->tm_mon > 5); }
__attribute__((noinline)) long size(const char *name)
{
    struct stat st;
    if (stat(name, &st) != 0) return -1;
    if (S_ISDIR(st.st_mode)) return 0;
    if (st.st_mode & S_IXUSR) puts("program");
    return st.st_size;
}
__attribute__((noinline)) int join(const char *host, int port)
{
    struct sockaddr_in to;
    int s = socket(AF_INET, SOCK_STREAM, 0);
    memset(&to, 0, sizeof to);
    to.sin_family = AF_INET;
    to.sin_port = htons(port);
    to.sin_addr.s_addr = inet_addr(host);
    if (connect(s, (struct sockaddr *)&to, sizeof to) < 0) { close(s); return -1; }
    struct pollfd p = { s, POLLIN, 0 };
    if (poll(&p, 1, 1000) > 0 && (p.revents & POLLIN)) return s;
    return 0;
}
static void stop(int n) { _exit(n); }
__attribute__((noinline)) void raw(void)
{
    struct termios t;
    struct sigaction a;
    tcgetattr(0, &t);
    t.c_lflag &= ~(ECHO | ICANON);
    tcsetattr(0, TCSANOW, &t);
    memset(&a, 0, sizeof a);
    a.sa_handler = stop;
    a.sa_flags = SA_RESTART;
    sigaction(SIGINT, &a, NULL);
}
__attribute__((noinline)) int list(const char *dir)
{
    DIR *d = opendir(dir);
    struct dirent *e;
    int n = 0;
    while ((e = readdir(d)) != NULL) if (e->d_type == DT_DIR) { puts(e->d_name); n++; }
    closedir(d);
    return n;
}
int main(int argc, char **argv)
{
    time_t now = time(NULL);
    struct timeval a, b;
    localtime_r(&now, &today);
    gettimeofday(&a, NULL);
    struct passwd *p = getpwuid(getuid());
    printf("%d %ld %s\n", age(&today), size(argv[0]), p->pw_dir);
    if (fstat(0, &last) == 0) printf("%ld\n", (long)last.st_mtime);
    raw();
    gettimeofday(&b, NULL);
    printf("%ld\n", (b.tv_sec - a.tv_sec) * 1000 + (b.tv_usec - a.tv_usec) / 1000);
    return join("127.0.0.1", 80) + list("/");
}
