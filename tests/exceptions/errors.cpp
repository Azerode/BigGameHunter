// Exceptions of every common shape.
#include <cstdio>
#include <cstdlib>
#include <new>
#include <stdexcept>
#include <string>

#define APART __attribute__((noinline))

struct Problem {
    int code;
    explicit Problem(int c) : code(c) {}
    virtual ~Problem() {}
    virtual const char *text() const { return "problem"; }
};

struct Bigger : Problem {
    explicit Bigger(int c) : Problem(c) {}
    const char *text() const override { return "bigger"; }
};

struct Guard {
    const char *name;
    explicit Guard(const char *n) : name(n) { std::printf("open %s\n", name); }
    APART ~Guard() { std::printf("close %s\n", name); }
};

APART void check(int n) {
    if (n == 1) throw std::runtime_error("bad size");
    if (n == 2) throw 42;
    if (n == 3) throw Bigger(7);
    if (n == 4) throw "a text";
    std::printf("checked %d\n", n);
}

// Several types, and the rest.
APART int several(int n) {
    try {
        check(n);
    } catch (const std::exception &e) {
        std::printf("standard: %s\n", e.what());
        return 1;
    } catch (int v) {
        std::printf("number: %d\n", v);
        return 2;
    } catch (const Problem &p) {
        std::printf("own: %s %d\n", p.text(), p.code);
        return 3;
    } catch (...) {
        std::puts("something else");
        return 4;
    }
    return 0;
}

// The value at the time of the exception matters.
APART int stages(int n) {
    int stage = 0;
    try {
        check(0);
        stage = 1;
        check(n);
        stage = 2;
        check(n - 1);
        stage = 3;
    } catch (...) {
        std::printf("stopped at %d\n", stage);
    }
    return stage;
}

// One try inside another, and an exception that goes on.
APART int nested(int n) {
    try {
        Guard outer("outer");
        try {
            Guard inner("inner");
            check(n);
        } catch (int v) {
            std::printf("inside: %d\n", v);
            throw;
        }
        std::puts("after inside");
    } catch (int v) {
        std::printf("outside: %d\n", v);
        return v;
    }
    return 0;
}

// One try for each turn.
APART int turns(int count) {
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

// One try for all the turns.
APART int until(int count) {
    int i = 0;
    try {
        for (; i < count; i++) check(i);
        std::puts("all done");
    } catch (const std::runtime_error &e) {
        std::printf("turn %d: %s\n", i, e.what());
    }
    return i;
}

// Nothing is caught: the compiler only cleans.
APART void cleans(int n) {
    Guard one("one");
    std::string name = "a rather long name, on the heap";
    check(n);
    std::puts(name.c_str());
}

APART int *room(size_t n) {
    try {
        return new int[n];
    } catch (const std::bad_alloc &) {
        std::puts("no room");
        return nullptr;
    }
}

int main(int argc, char **argv) {
    int n = argc > 1 ? std::atoi(argv[1]) : 0;
    std::printf("%d %d %d %d %d\n", several(n), stages(n), nested(n == 2 ? 2 : 0), turns(n), until(n));
    try {
        cleans(n);
    } catch (Problem &p) {
        std::puts(p.text());
    } catch (...) {
        std::puts("last");
    }
    std::free(room(8));
    return 0;
}
