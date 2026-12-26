# Phase 6: C++

Phase 6 of the [roadmap](../specification.md#roadmap). Its exit test: class hierarchies match the true source on the test set.

## Starting point

C++ programs are shown as plain C. The code is right, but what the author wrote as classes is hard to see:

- A virtual call is an address read from a table read from an object: `func1 = (void *)*(int64_t *)(*ptr4 + 24); func1(ptr4);`.
- Names of functions are the codes that compilers use, such as `_ZNSt16invalid_argumentC1EPKc`.
- The code that catches an exception is not shown, and the code that cleans up after one appears as a function of its own.

## Parts, in order

Each part is one pull request, with its own plan below, written before the work starts.

| Part | What it brings |
| --- | --- |
| 1. Classes | Names of C++ made readable. The classes of the program with their inheritance and virtual methods, in a command and in the window. Methods, constructors and destructors are named after their class |
| 2. Objects in the code | Virtual calls by name, fields of each class, creation and destruction of objects, `dynamic_cast` |
| 3. The C++ library | Declarations of the functions of the library, and the usual types: texts, lists, streams |
| 4. Exceptions | `try`, `catch` and `throw`, for programs made with GCC, Clang and Visual C++. The code that only cleans up is hidden |

## Choices for the whole phase

- **Shown as C.** The result stays C, as for the other languages with machine code. A method is a function that receives its object first, `Circle_area(Circle *this)`, and its full name, `Circle::area() const`, is in the comment above.
- **Two families.** GCC and Clang share one format for names, classes and exceptions, on Linux and with MinGW. Visual C++ has its own. Both are read.
- **What the program says, first.** Most programs keep the names and the inheritance of their classes that have virtual methods, because `dynamic_cast` and exceptions need them. Without this information, classes are found by their tables, and receive a number instead of a name.
- **Nothing to install.** The application decodes the names itself. The tools that decode them are only used by the tests, to compare.

## Part 1 in detail: classes

### Steps

1. **Names.** Both ways to encode names, with templates, operators, function pointers and local classes. Each gives the full name for the reader, and a short one that is valid in C: `std::vector<int>::push_back(int const&)` becomes `std_vector_push_back`.
2. **Tables of classes, GCC and Clang.** The description of each class (its name, and its base classes with their place) and the tables of its virtual methods, one for each base that has some.
3. **Tables of classes, Visual C++.** The same information, in its own format, for x86, x64 and ARM64.
4. **Classes without a description.** Tables of methods that the code puts at the start of an object, in programs built without this information.
5. **Methods.** A virtual method belongs to the highest class whose table has it. Methods that replace the same one share its name. Constructors and destructors are found by the table that they put in the object.
6. **Command and window.** `bgh classes`, a `Classes` tab, and `classes.txt` in the source and in the bundle for an AI.
7. **Tests.** A program with simple, multiple and virtual inheritance, built by the available compilers in both formats, with and without names. The hierarchy must be the one of the source. Damaged tables must never crash.

### Limits accepted in this part

- Classes without any virtual method leave nothing in the program, except in names and symbols.
- Virtual methods have the name of their class and their position, `Circle_method_2`, unless symbols give the real one.
- A function shared by several classes, because it does the same for each, can only have one name.

### Results of part 1

- **Names.** 85,412 names of LLVM, Clang and the C++ library, compared with `llvm-cxxfilt`: 99.6% are the same. 33,139 names of Qt and of the library of Visual C++, compared with `llvm-undname`: all are read, and the only differences are chosen (`Box<int>::Box()` instead of `Box<int>::Box<int>()`).
- **Hierarchies.** The program of the tests has simple, multiple, private and virtual inheritance. Its ten builds (GCC and Clang for Linux x64, and the format of Visual C++ for x64, x86 and ARM64, with and without optimisation) all give the hierarchy of the source. Without any description of the classes, the main hierarchy comes back in the ten builds too.
- **Methods.** Real libraries keep their names, so the class found for each function can be compared with the true one:

| Library | Virtual methods | Constructors | Destructors |
| --- | --- | --- | --- |
| C++ library of GCC | 431 of 439 | 343 of 349 | 393 of 395 |
| LLVM 18 | 4,155 of 4,170 | 157 of 159 | 153 of 153 |
| Qt 6 (Core, Gui, Widgets), Visual C++ | 3,145 of 3,199 | 945 of 989 | 428 of 474 |

  Destructors that do the same as the one of their base cannot be told apart from it. Other differences are functions shared by several classes, and functions that Visual C++ adds to call a constructor. Only functions that the application gave to a class are counted.
- **Large programs.** LLVM, with 130 MB and 6,850 classes, takes 30 seconds in a test build. The libraries of Qt take 1 to 4 seconds.
- **Damaged files.** 1,000 damaged versions of four builds were read without a crash.
- **Not tried** on a real Windows computer, except by the automatic tests.
