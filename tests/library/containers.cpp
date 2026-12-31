// Code of the library that compilers copy into the program.

#include <cstdio>
#include <list>
#include <map>
#include <string>
#include <vector>

#define APART __attribute__((noinline))

struct Item {
    std::string name;
    long price;
};

APART void numbers(std::vector<int> &list, int count) {
    for (int i = 0; i < count; i++) list.push_back(i * 3);
}

APART void names(std::vector<std::string> &list, const std::string &name) {
    list.push_back(name);
    list.push_back("end");
}

APART void items(std::vector<Item> &list, const char *name) {
    list.push_back({name, 4321});
}

APART int lookup(const std::map<std::string, int> &map, const std::string &name) {
    auto found = map.find(name);
    return found == map.end() ? -1 : found->second;
}

APART bool before(const std::string &a, const std::string &b) { return a < b; }

APART int sum(const std::list<int> &list) {
    int total = 0;
    for (int x : list) total += x;
    return total;
}

APART std::string cut(const std::string &line) {
    auto at = line.find('=');
    return at == std::string::npos ? line : line.substr(at + 1);
}

APART std::vector<std::string> split(const std::string &line) {
    std::vector<std::string> out;
    std::string word;
    for (char c : line) {
        if (c == ',') {
            out.push_back(word);
            word.clear();
        } else {
            word += c;
        }
    }
    out.push_back(word);
    return out;
}

int main(int argc, char **argv) {
    std::vector<int> v;
    numbers(v, argc);
    std::vector<std::string> n;
    names(n, argv[0]);
    std::vector<Item> i;
    items(i, argv[0]);
    std::map<std::string, int> m;
    m["a"] = 1;
    std::list<int> l{argc, 4};
    printf("%zu %ld %d %d %d %s %zu\n", v.size(), i[0].price, lookup(m, "a"), before(n[0], n[1]), sum(l), cut("a=b").c_str(), split("a,b").size());
    return 0;
}
