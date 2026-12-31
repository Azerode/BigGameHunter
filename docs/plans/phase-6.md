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

## Part 2 in detail: objects in the code

### Goal

The body of a function should show objects the way the author used them:

```c
// before
func1 = (void *)*(int64_t *)(*ptr2 + 24);
str1 = (char *)((int64_t (*)())func1)(ptr2);
*(int *)(a1 + 12) = a3;

// after
str1 = shape->methods->name(shape);
this->field_12 = a3;
```

### Steps

1. **Which object is where.** Methods receive an object of their class, and constructors tell the class of new memory. From there, objects are followed through registers, the stack, calls, results, and fields of other objects, over the whole program. When callers give objects of different classes, their common base is kept, and nothing when they have none.
2. **Structures.** Each class becomes a `struct` with the fields that the code uses, by their distance from the start: `field_12`. Fields of the base classes come first, in the same structure, because compilers put the fields of a class in the unused end of its base.
3. **Tables.** Each table becomes a `struct` of functions with their names, so that a virtual call reads `shape->methods->area(shape)`. Its parameters and its result are those of the functions that it can reach.
4. **`this`.** The object that a method receives is named so.
5. **`dynamic_cast`.** Its result has the class that it asks for, and the descriptions of classes have names.
6. **Tests.** The program of part 1, in the same builds: every virtual call of the source must appear by name, with its parameters and its result. The C must still compile. Programs with symbols keep what the symbols say about their fields.

### Limits accepted in this part

- Fields have a number instead of a name, unless the symbols have names.
- The class of an object that comes from somewhere unknown, such as an array without a type, is not guessed from its uses.
- A method that receives another part of its object, for a second base, keeps a plain address.

### Results of part 2

- **Virtual calls.** The program of the tests is now compiled in 15 ways: GCC and Clang for Linux x64, MinGW, and the format of Visual C++ for x64, x86 and ARM64, with and without optimisation, then for the last three with Control Flow Guard. The calls of the source come back by name, with their parameters and their result. The C compiles, except for MinGW on Windows, where it was not checked. The exception is a call on a base shared by several others (virtual inheritance) in the format of Visual C++.
- **Control Flow Guard.** Most programs for Windows now check their calls through pointers. This hid nearly all the virtual calls of the libraries of Qt, which the first tests did not show. These checks are now followed. The machine code keeps them, with a note.
- **Real libraries.** In `Qt6Widgets.dll` (6.5 MB), about 3,400 lines call a method by name, against none before. About 4,600 other calls go through a pointer. Those that were looked at, in `Qt6Xml.dll`, use objects of classes that are in other libraries.
- **Time.** Following the objects does not change the time to decompile `Qt6Widgets.dll` in a measurable way, about 50 seconds in a test build. The list of its classes now takes 5 seconds instead of 22, because one check was made again for each table.
- **Found on the way.** On ARM64 and Linux, two parameters could be swapped when the compiler saved them in another order. This is corrected.
- **Functions like `printf`** that are inside a Windows x64 program are now recognised. Before, they gave false parameters to every function that calls them last. In `Qt6Core.dll`, 30 such functions are found instead of 4, and with Control Flow Guard this takes the incomplete functions from 1,160 to 701.
- **Not tried** on a real Windows computer, except by the automatic tests.

## Part 3 in detail: the C++ library

### Goal

The functions of the library should receive what the author gave them, with the usual types of the library. This function writes a list to a file:

```c
// before
std_ofstream_constructor(array2, a1, (int64_t)16, a1);
v3 = std_operator_shift_left(array2, v2, v2);
v4 = std_operator_shift_left(v3, (int64_t)59);

// after
std_ofstream_constructor(&stream, a1, 16);
ptr1 = std_operator_shift_left((struct std_ostream *)&stream, (struct std_string *)array1[2]);
ptr2 = std_operator_shift_left(ptr1, ';');
```

### Steps

1. **Declarations.** The encoded name of a function of the library contains the types of its parameters, and those of Visual C++ also the result. Each call then has the right arguments, no more and no less. For GCC and Clang, a short list gives the usual results.
2. **Usual types.** Texts, lists, maps, shared pointers and streams become structures. Those with a known layout show their fields, such as `text` and `length`. The others only have their size.
3. **Variables on the stack.** An object that a function gives to the library becomes a variable of this type: `struct std_string text1;`. Parameters get their type in the same way, from one function to the next.
4. **`std_cout` and the others** appear by name.
5. **Own functions with symbols.** The encoded name of a function of the program also has its types, even without symbols for debuggers.
6. **Tests.** A program with texts, lists, maps and streams, for Linux and Windows, with and without optimisation, and the format of Visual C++ for x64, x86 and ARM64.

### Limits accepted in this part

- The code of the library that the compiler copied into the program stays there. Adding to a text or to a list can take many lines, above all in optimised programs. (Since December 2026, the most common ones are one call again: see [what is missing](../missing.md).)
- Lists and maps have no function of their own in a library that is outside the program, so they are only recognised from symbols.
- Several C++ functions with the same name and other parameters have one name in C.

### Results of part 3

- **Test program.** Built by GCC and Clang for Linux x64 and by MinGW, with and without optimisation: `main` has its texts as `struct std_string`, and its calls to `std_cout`, `std_cin` and `std_cerr`. Without optimisation, the files and the streams that build a text have their type too. The C of the Linux programs compiles. With the names of functions, lists and texts are typed in the parameters. Trials with x86 and ARM64 for Linux give the same.
- **Format of Visual C++.** A small program gives the right arguments and variables on x64, x86 and ARM64. It was compiled by Clang, with declarations written for the test, because the real library is not public.
- **Real programs.** Functions that have a value or an instruction not recovered, before and after:

| Program of Qt | Incomplete before | Incomplete after |
| --- | --- | --- |
| `Qt6Xml.dll` | 10 | 8 of 393 |
| `linguist.exe` | 35 | 30 of 1,551 |
| `assistant.exe` | 625 | 633 of 3,068 |
| `Qt6Core.dll` | 701 | 727 of 13,626 |

  In `Qt6Core.dll`, 45 functions became incomplete and 19 are no longer. Most of the 45 call one same function, which now seems to have two parameters too many, because an object received a wrong class.
- **`switch`.** More tables of `switch` are read in Windows x64 programs, which this work needed: 341 `switch` in `Qt6Core.dll` instead of 223.
- **Damaged files.** 600 damaged versions of six C++ programs were read without a crash.
- **Time.** About a third longer for `assistant.exe` (20 seconds instead of 14, in a test build), and 48 seconds for `Qt6Core.dll`.
- **Not tried** with a program made by Visual C++ that uses its library for texts and streams, nor on a real Windows computer, except by the automatic tests.

## Part 4 in detail: exceptions

### Goal

The code that catches is in the file, but nothing in the normal code leads to it: only a table that the program reads when something is thrown. This part reads these tables, and writes what the author wrote:

```c
try {
    load(&text1);
} catch (struct std_exception *ptr1) {
    puts(std_exception_what(ptr1));
}
```

### Steps

1. **Tables of GCC and Clang.** For each call, where the program goes when it throws, and which types are caught there. The code at this place first destroys the objects of the function, then compares the type. It is followed for each type until the start of the `catch`.
2. **Tables of Visual C++.** Each call has a state, and each `try` covers some states. The body of a `catch` is a small function that uses the variables of the one around it. Its code goes back into this function. There are two formats, the older one and the compressed one of Visual C++ 2019 and later.
3. **Values.** A call that can throw has several ways out. The values that a `catch` reads are those at the time of the call, so they are followed through each of these ways.
4. **`try` around the right code.** The calls that lead to the same `catch` are put in one `try`, which starts just before the first one and ends after the last one.
5. **`throw`.** The object that is prepared and thrown becomes `throw std_runtime_error("bad size")`, or `throw 42`.
6. **Cleaning.** The code that only destroys objects before the exception goes on is what the compiler adds. It is no longer shown as separate functions.
7. **Tests.** A program with several `catch`, nested `try`, `try` in a loop, `throw` again, and values changed before the exception, with the compilers of the other parts. Each `catch` must be there with its type and its code.

### Choices

- C has no exceptions. `program.h` defines `try`, `catch` and `throw` so that a C compiler accepts them, without catching anything. This is only for reading: a program where an exception is thrown does not work after being compiled again.

### Limits accepted in this part

- Where a `try` starts and ends is only known by its calls. An assignment just before or after may have been inside.
- Objects destroyed by an exception are not shown. They follow the same rules as at the end of the block.
- 32-bit programs made by Visual C++ keep the state of each call in memory instead of in a table. They stay as before.
- Programs that contain the C++ library and have no symbols do not tell which functions start a `catch`.

### Results of part 4

- **Test program.** Built in ten ways: GCC and Clang for Linux x64, GCC for ARM64, MinGW for Windows x64 and x86, with and without optimisation. GCC for Linux x86 was tried too. Each `catch` has its type and its code, the calls are in the right `try`, and the values that a `catch` reads are those of the source. The C compiles, except for MinGW, where it was not checked.
- **Format of Visual C++.** A small program on x64 and ARM64, compiled by Clang, gives the same. The functions of the `catch` go back into the one around them, with its variables. The compressed tables were read in real libraries of Qt only.
- **Real programs.** Functions that have a value or an instruction not recovered, before and after. The pieces of code that only cleaned up are no longer functions, which is most of the difference:

| Program | Incomplete before | Incomplete after | `try` found |
| --- | --- | --- | --- |
| `libvips-cpp` | 359 of 914 | 1 of 491 | 6 |
| `libjsoncpp` | 114 of 515 | 8 of 381 | 22 |
| `libfreehand` | 111 of 380 | 49 of 305 | 20 |
| `libmspub` | 75 of 359 | 19 of 277 | 48 |
| `libwpg` | 48 of 179 | 5 of 133 | 14 |
| `libboost_thread` | 31 of 248 | 8 of 209 | 9 |
| `assistant.exe` (Qt) | 633 of 3,068 | 620 of 2,936 | 4 |
| `linguist.exe` (Qt) | 30 of 1,551 | 20 of 1,549 | 2 |
| `Qt6Core.dll` | 727 of 13,626 | 727 of 12,819 | 22 |

  No function of the 15 programs that were compared became incomplete.
- **Found on the way.** `switch` whose table is reached by the comparison itself, as Clang writes some, are now read.
- **Damaged files.** 600 damaged versions of six builds were read without a crash.
