// The same for Visual C++, without any header.

extern "C" int printf(const char *format, ...);
extern "C" int puts(const char *text);

struct Problem {
    int code;
    Problem(int code) : code(code) {}
    virtual ~Problem() { puts("problem gone"); }
    virtual const char *text() { return "a problem"; }
};

struct Bigger : Problem {
    Bigger(int code) : Problem(code) {}
    const char *text() override { return "a bigger problem"; }
};

void operator delete(void *) noexcept {}
// Newer versions of Clang give the size too.
void operator delete(void *, decltype(sizeof 0)) noexcept {}

struct Guard {
    const char *name;
    __declspec(noinline) Guard(const char *name) : name(name) { printf("open %s\n", name); }
    __declspec(noinline) ~Guard() { printf("close %s\n", name); }
};

__declspec(noinline) void check(int value) {
    switch (value) {
    case 2: throw 42;
    case 3: throw Bigger(7);
    case 4: throw "a text";
    }
    printf("checked %d\n", value);
}

__declspec(noinline) int several(int value) {
    try {
        check(value);
        return 0;
    } catch (int number) {
        printf("number: %d\n", number);
        return 2;
    } catch (Problem &problem) {
        printf("own: %s %d\n", problem.text(), problem.code);
        return 3;
    } catch (...) {
        puts("something else");
    }
    return 4;
}

__declspec(noinline) int nested(int value) {
    Guard outer("outer");
    try {
        try {
            check(value);
        } catch (int number) {
            printf("inside: %d\n", number);
            throw;
        }
        puts("after inside");
    } catch (...) {
        puts("outside");
        return 1;
    }
    return 0;
}

__declspec(noinline) int turns(int count) {
    int failed = 0;
    for (int i = 0; i < count; i++) {
        try {
            check(i);
        } catch (...) {
            failed++;
        }
    }
    return failed;
}

int main(int argc, char **argv) {
    int value = argc - 1;
    printf("%d %d %d\n", several(value), nested(value), turns(value));
    return 0;
}
