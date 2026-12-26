// Texts, lists and streams of the library of C++.
#include <algorithm>
#include <fstream>
#include <iostream>
#include <map>
#include <sstream>
#include <string>
#include <vector>

#define APART __attribute__((noinline))

struct Item {
    std::string name;
    int price;
};

APART std::string greet(const std::string &who) { return "Hello, " + who + "!"; }

APART int total(const std::vector<Item> &items) {
    int sum = 0;
    for (const Item &i : items) sum += i.price;
    return sum;
}

APART int count(const std::string &text, char c) {
    int found = 0;
    for (char x : text) found += x == c;
    return found;
}

APART bool save(const std::string &path, const std::vector<Item> &items) {
    std::ofstream out(path);
    if (!out) return false;
    for (const Item &i : items) out << i.name << ';' << i.price << '\n';
    return true;
}

APART std::string join(const std::vector<std::string> &parts) {
    std::ostringstream out;
    for (const std::string &p : parts) out << p << ", ";
    return out.str();
}

APART void show(const std::map<std::string, int> &all) {
    for (const auto &p : all) std::cout << p.first << " = " << p.second << std::endl;
}

int main(int argc, char **argv) {
    std::string name = argc > 1 ? argv[1] : "world";
    std::cout << greet(name) << std::endl;
    std::vector<Item> items{{"apple", 3}, {"pear", argc}};
    std::cout << "total " << total(items) << " " << 1.5 << '\n';
    std::map<std::string, int> letters;
    letters["one"] = 1;
    letters[name] = count(name, 'o');
    show(letters);
    std::vector<std::string> parts(argv, argv + argc);
    std::sort(parts.begin(), parts.end());
    std::string line;
    std::getline(std::cin, line);
    if (!save(line, items)) std::cerr << "cannot save " << line << std::endl;
    std::cout << join(parts);
    return 0;
}
