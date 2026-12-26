// Uses the library of C++ as Visual C++ sees it. Its headers are not needed: only
// what a program imports is declared here.
extern "C" int printf(const char *, ...);

namespace std {
template <class C> struct char_traits;
template <class C> class allocator;

template <class C, class T> class __declspec(dllimport) basic_ostream {
public:
    basic_ostream &operator<<(int);
    basic_ostream &operator<<(double);
    basic_ostream &flush();
};
typedef basic_ostream<char, char_traits<char>> ostream;
extern __declspec(dllimport) ostream cout;

template <class C, class T, class A> class __declspec(dllimport) basic_string {
public:
    basic_string(const C *);
    ~basic_string();
    unsigned length() const;

private:
    union {
        C small[16];
        C *text;
    };
    decltype(sizeof(0)) used, capacity;
};
typedef basic_string<char, char_traits<char>, allocator<char>> string;

class __declspec(dllimport) locale {
public:
    static const locale &classic();
    string name() const;
};
}

// A class of another library. What its functions give is in their names.
class __declspec(dllimport) Counter {
public:
    explicit Counter(int start);
    int next(int step, const std::string &why);

private:
    void *hidden;
};

int main(int argc, char **) {
    std::cout << argc << 2.5;
    std::string name = std::locale::classic().name();
    std::string reason("no reason");
    printf("%d\n", name.length());
    Counter counter(40);
    return counter.next(argc, reason);
}
