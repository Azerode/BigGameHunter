// Classes with every kind of inheritance. The test compares what the
// application finds with this source.

extern "C" int printf(const char *format, ...);
extern "C" void *malloc(__SIZE_TYPE__ size);
extern "C" void free(void *place);

#ifdef _MSC_VER
void *operator new(__SIZE_TYPE__ size) { return malloc(size); }
void operator delete(void *place) noexcept { free(place); }
void operator delete(void *place, __SIZE_TYPE__) noexcept { free(place); }
#endif

#ifdef OWN_PRINTF
// Some programs have the function that writes inside them.
extern "C" int vprintf(const char *format, __builtin_va_list list);
extern "C" int printf(const char *format, ...) {
    __builtin_va_list list;
    __builtin_va_start(list, format);
    int count = vprintf(format, list);
    __builtin_va_end(list);
    return count;
}
#endif

#define APART __attribute__((noinline))

namespace draw {

class Shape {
public:
    APART Shape(int n) : number(n) { printf("shape %d\n", n); }
    virtual ~Shape() { printf("end of shape %d\n", number); }
    virtual int area() const = 0;
    virtual const char *name() const { return "shape"; }
    int number;
};

class Circle : public Shape {
public:
    APART Circle(int n, int r) : Shape(n), radius(r) { printf("circle\n"); }
    ~Circle() override { printf("end of circle %d\n", radius); }
    int area() const override { return 3 * radius * radius; }
    const char *name() const override { return "circle"; }
    int radius;
};

} // namespace draw

class Printer {
public:
    virtual void print() const { printf("printer %d\n", copies); }
    virtual void stop() { copies = 0; }
    int copies = 1;
};

class Square : public draw::Shape, private Printer {
public:
    APART Square(int n, int s) : Shape(n), side(s) { printf("square\n"); }
    ~Square() override { printf("end of square %d\n", side); }
    int area() const override { return side * side; }
    void print() const override { printf("square of side %d\n", side); }
    virtual void turn() { side = -side; }
    const Printer *printer() const { return this; }
    int side;
};

template <class T> class Box {
public:
    Box(T v) : value(v) {}
    virtual T get() const { return value; }
    T value;
};

class Device {
public:
    APART Device() { printf("device\n"); }
    virtual int power() const { return watts; }
    int watts = 5;
};

class Input : public virtual Device {
public:
    APART Input() { printf("input\n"); }
    virtual int read() { return watts + 1; }
    int lines = 2;
};

class Output : public virtual Device {
public:
    APART Output() { printf("output\n"); }
    virtual int write() { return watts + 2; }
    int pages = 3;
};

class Terminal : public Input, public Output {
public:
    APART Terminal() { printf("terminal\n"); }
    int power() const override { return watts * 2; }
    int read() override { return lines + pages; }
};

APART int total(draw::Shape **all, int count) {
    int sum = 0;
    for (int i = 0; i < count; i++) {
        printf("%s\n", all[i]->name());
        sum += all[i]->area();
    }
    return sum;
}

APART void use(const Printer *p) { p->print(); }

APART int work(Device *d, Input *i, Output *o) { return d->power() + i->read() * o->write(); }

int main(int argc, char **argv) {
    Square *square = new Square(2, 4);
    draw::Shape *all[] = {new draw::Circle(1, argc + 1), square};
    printf("%d\n", total(all, 2));
    use(square->printer());
    square->turn();
    Box<int> *box = new Box<int>(argc);
    Box<const char *> *text = new Box<const char *>(argv[0]);
    printf("%d %d\n", box->get(), text->get() != nullptr);
    Terminal *terminal = new Terminal;
    printf("%d\n", work(terminal, terminal, terminal));
    for (draw::Shape *s : all) {
        delete s;
    }
    return 0;
}
