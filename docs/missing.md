# What is missing

What the [specification](specification.md) asks for and the application does not do yet, with what was asked for since. Every pull request that adds something removes it here, and adds the limits it leaves.

Last update: 2 January 2027, with the instructions of recent x64 processors (SSSE3, SSE4, AVX, AVX2, AES, SHA) and the direct calls to Linux. Before it, the end of a text in loops, the arguments that several branches prepare for one call, and tables of functions and names that were shown as letters. Then the structures returned in two registers, and the names of the parameters when one of them is a structure. Then the jumps to an address taken from a table, as in interpreters, and the large `switch` that were cut without a word, the floating-point results of calls through a pointer and virtual calls, and arrays on the stack that were cut to their first element in programs with symbols, the names of the variables that optimised programs keep in registers, from their symbols, the other versions of the C library, the arguments of the calls through a pointer on 32-bit x86, those on x64 and ARM64, and the declaration of these pointers, the parameters that functions only seemed to have, which marked 1 function of Perl in 4 as incomplete, the functions of Linux and their structures, such as `struct stat`, the structures that the functions of Windows receive, such as `RECT` and `STARTUPINFO`, the enumerations of the symbols and the constants of Windows and Linux by their name, the names of the members of other makers' controls and libraries in VB6, the classes of Free Pascal and their virtual calls, three times fewer `goto` in C#, shorter checks on GitHub for each pull request, the libraries inside a program, now apart from its own code in the map of features, very large programs: faster, with less memory, and a percentage while they are read, the functions that had a value or an instruction missing, now under 1%, the analysis process of Windows, cut off from files and the network, the changes made in the window, which no longer read the whole program again, the structures of programs without symbols, the lists and the texts of Rust, the code of the C++ library that compilers copy into programs, the variables of C++ that share a place of the stack, and the exceptions of 32-bit programs of Visual C++, `switch` on texts, `await` in `catch`, tuples and patterns of C#, the texts of Rust, and `go` and `defer`.

- **[For all programs](#for-all-programs)**: reading, using the application, finding features
- **[For one language](#for-one-language)**: C++, Go, Rust, Free Pascal, C#, VB6

Priorities:

- **P1**: gets in the way with ordinary programs, or can mislead the reader
- **P2**: makes the result easier to read or to use
- **P3**: rare programs, details, and checks that nobody has done yet

## For all programs

### Reading programs

- [ ] **P2** Structures of programs without symbols are found from what the functions do with them, so some are only partly right. Compared with the symbols of SQLite and Lua, 81 to 88% of the parameters that lead to a structure have one. Two structures that begin the same can be shown as one, and a structure can appear under several names when no call links its functions
- [ ] **P2** Structures of programs without symbols that are still offsets: arrays of them on the stack, in global variables, or read with a counter as Clang does (`a1 + v2 * 8`), and those whose fields all have the same size and no pointer, which look like arrays
- [ ] **P2** Structures of programs without symbols: the size of one on the stack comes from some of the functions that receive it, so it can be too small for what the others write. In programs compiled without optimisation, two structures next to each other can then be mixed
- [ ] **P2** 32-bit GCC programs: the functions that only their file uses receive their parameters in registers, and most of their structures are not found: 60% of the parameters that lead to one have it in Lua, and 16% in SQLite
- [ ] **P3** Structures of programs without symbols: a field used with several types appears as `*(double *)&a->field_8`, and a pointer that starts at a field and then follows a list keeps the type of the field
- [ ] **P3** Jumps to an address taken from a table (see the [plan and its results](plans/jumps-to-tables.md)): when the size of the table is not found, the function says that a part is missing. This is rare on x64, and more likely on ARM64, where nothing but the check before the jump tells the size. An address that comes from elsewhere, such as a parameter, still looks like a call at the end of the function
- [ ] **P3** Names of the variables kept in registers, in programs with symbols (see the [plan and its results](plans/register-names.md)): those on the stack of the old coprocessor (x87), those in two registers, and those that the symbols describe by a calculation keep an invented name
- [ ] **P3** Calls through a pointer on x64 and ARM64: about 8% have an argument too few or too many, mostly one that the function only passes on. On 32-bit x86 it is about 1%: a function that ends with a jump to another one does not show the parameters that it passes on without reading them. Floating-point arguments are not shown, and the pointers in structures and global variables are declared without their parameters
- [ ] **P3** Calls through a pointer in 32-bit programs: when several branches prepare the arguments for one call, all those after the first one are only found if the code moves the stack pointer for the call, as Clang does
- [ ] **P2** A function that gives back the value that it has just stored (`return total += n;`) is shown as `void` when it is only called through a pointer that is not in a table. On the other hand, without symbols, 1 function in 9 of SQLite is shown with a result that its source does not have
- [ ] **P3** ARM64 programs for Linux with symbols: a constant that GCC puts at the start of the data is shown under the name `__dso_handle`
- [ ] **P3** Constants by name: about 400 functions of Windows and Linux have them. Some numbers stay: the messages that dialog procedures receive and the keys of `WM_KEYDOWN`
- [ ] **P3** Enumerations by name: without symbols, a function that gives back a value of a list does not say so, two comparisons that the compiler made one (`a1 - 1 <= 1`) keep their numbers, and so do values that the source keeps in an `int`
- [ ] **P3** Functions of Linux: about 1,800 of the GNU C library are declared, with their structures for x86, x64 and ARM64. Those of musl that are not the same, and other libraries such as libcurl or zlib, are not. `struct sockaddr` only becomes a `struct sockaddr_in` on the stack, and on Linux
- [ ] **P3** Structures of Windows functions: a place on the stack that a structure shares with another value still shows casts, the `lParam` of a window procedure too, every handle is a `HANDLE` (no `HWND` or `HDC`), and what `NtCurrentTeb()` leads to has no fields. Arrays of structures, such as several `RECT`, are not recognised
- [ ] **P3** Functions of Windows: about 6,800 are declared. The 80 that receive a structure by value, and those that the headers of MinGW do not have, only show their name
- [ ] **P3** Compiler: read from what the tools wrote in the file. Programs whose author removed it show nothing, the version of the linker of MinGW and of old compilers is not told, and nothing checks that the texts are true
- [ ] **P3** Packed and scrambled files: UPX was tried with real files, the others only by the names that they are known to leave. Tools that hide their name are noticed when the code looks encrypted and the program imports 40 functions or fewer
- [ ] **P3** Recognition of the C library: every version in Ubuntu since 2014 is included (GNU 2.19 to 2.43, musl, MinGW). When another system built the library, such as Red Hat, 2 to 4 functions in 10 keep their name. Most of the others are set apart with the library, but 1 to 4 in 10 are still shown as if they were the program's. `bgh signatures` on the `libc.a` of that system solves it
- [ ] **P3** Recognition of the static runtime of Microsoft compilers: its files are not public. Anybody with Visual Studio can make the signatures with `bgh signatures`
- [ ] **P3** Recognition of libraries built with link-time code generation (`/GL`), whose files contain no machine code
- [ ] **P3** Symbols split into `.dwo` or `dwz` files, and symbols downloaded from servers
- [ ] **P3** Windows resources: icons, texts and version data. Menus, dialogs and shortcuts are read

### Known weaknesses

- [ ] **P3** On Windows, the analysis process can still open files on a disk without permissions, such as a USB stick in FAT32 or exFAT. With Wine, it cannot be isolated, so `--no-isolation` is needed
- [ ] **P2** Up to 1% of the functions of optimised programs still have a value or an instruction that is not recovered: 0.7% in SQLite and Lua for 32 bits, 0 to 0.7% for 64 bits. They say so. What remains is mostly results that only some ways out of a function give
- [ ] **P3** `long double` is read as `double`, without its extra digits. On ARM64 Linux, its operations are calls to functions of the compiler such as `__multf3`, without their values
- [ ] **P2** Assignments of whole structures appear as several moves, each of a few bytes
- [ ] **P2** 9 to 17% of the functions of optimised programs still use `goto`
- [ ] **P2** Functions that nothing refers to are not found when the program has no symbols and no table for exceptions
- [ ] **P2** 64-bit values in 32-bit programs sometimes appear as two halves
- [ ] **P3** A loop that goes back through a text from a place inside it, and that counts its turns, shows that place as another text
- [ ] **P3** Structures returned in several registers (see the [plan and its results](plans/results-in-two-registers.md)): the parts after the first one appear as `result2`, not as one structure. Calls through a pointer only show a part when the code right after them reads it. Two `float` in one register appear as the bits of a `double` on x64, and 32-bit floating-point numbers that Clang puts there together can lose the second one
- [ ] **P3** Programs built with Microsoft compilers were read but never recompiled and compared, for want of the compiler: three small ones, and eight builds of zlib with their symbols
- [ ] **P3** A type declared several times under the same name with different contents keeps only the largest one in PDB files
- [ ] **P3** Programs optimised for size (`-Os`) are less complete on x64 and x86, about 82%: a register saved only to align the stack can look like a parameter or a result
- [ ] **P3** Vectorised loops are correct but long
- [ ] **P3** x64, recent instructions (see the [plan and its results](plans/recent-instructions.md)): those of AVX-512, the reads and writes of AVX2 that a mask or a list of indexes chooses, the ones that compare texts (`pcmpistri`), and a few rare ones (`mpsadbw`, `phminposuw`, `dpps`, `adcx`, `vcvtph2ps`) are shown as comments
- [ ] **P3** x64, vectors: a parameter of 128 bits (`__m128`) loses its upper half, an operation on one floating-point number clears the others of the register, the approximate results of `rcpps` and `rsqrtps` are shown as exact, and `tzcnt` of zero is only exact in functions that use other recent instructions
- [ ] **P3** Direct calls to Linux, in programs without the C library: when the number of the call is not known, all six values are shown, even those that it does not use
- [ ] **P3** An address that only marks the end of an array, to stop a loop, can be shown as the variable that comes after it in memory. This is right in the original program, and wrong if the C is compiled again with another order
- [ ] **P3** ARM64: the SVE and SME instructions of recent processors, half precision numbers, and ARM64EC programs
- [ ] **P3** ARM64: atomic operations are shown as ordinary reads and writes
- [ ] **P3** ARM64 programs for Windows were read but never run here, so only their logic was checked, from programs compiled for the test
- [ ] **P3** A 32-bit Clang program at `-O1` gives C that does not compile again
- [ ] **P3** Results are not yet compared with other decompilers, nor names and types with the true source

### Using the application

- [ ] **P2** A change of type or of structure in the window, and the first name given to a global variable that had none, analyse all the functions again: about 7 seconds for a program like Bash. After other names and comments, only the text is written again, in 2 seconds, and new names appear at once. Programs with more than 2 million instructions, .NET programs, and exports are always read whole
- [ ] **P2** Very large programs take minutes and gigabytes: this application itself, 24 MB with 22,000 functions, takes 2 minutes and 2 GB with four processors. The functions that call each other are still read one after the other, and the percentage is all that is shown before the end
- [ ] **P2** Classes in the list: namespaces are not a level of their own, and a method that the compiler copied into its callers has no function to show. A class cannot be exported alone
- [ ] **P2** Graph of the calls: calls through a pointer or a virtual method are not in it, nor the functions that a new thread starts. It shows who a function calls, not who calls it, and cannot be saved as a picture or made smaller
- [ ] **P2** Types of local variables. Those of parameters come from the declaration of their function
- [ ] **P2** Window: raw bytes, sections, and the machine code that belongs to no function
- [ ] **P2** Window: list of all the comments and names of the project, and several changes at once
- [ ] **P2** Calls through a pointer in the list of who calls what, and search with patterns
- [ ] **P2** Source written as several files, by feature or module. Everything is in one `program.c` for now
- [ ] **P2** Signature of the Windows program, so that Windows does not warn before the first start, and an icon
- [ ] **P3** Whole program on one page: past about 700,000 lines, the scrolling is less exact. Code of libraries is not in it, as in the source that is written to files
- [ ] **P3** Window: the place on the screen is not remembered, only the size. Symbols given on the command line cannot be removed from the menu
- [ ] **P3** Window to choose files: it is laid out as the one of Windows, but it is not the one of the system. It cannot make, rename or delete a folder, and does not show the network or the last files
- [ ] **P3** Window: opened on one real Windows computer, but its tabs were only tried on virtual screens, and never with Wayland
- [ ] **P3** Projects: new enumerations (those of the symbols can be used), bit fields, structures passed by value or declared inside another one
- [ ] **P3** Projects: a local variable is known by the name that this version gives it, such as `v1`, and another version can number them differently
- [ ] **P3** Downloads for ARM64, and a check for new versions

### Finding features

- [ ] **P1** Behaviours: never tried on real malware, only on small programs made for the test and on ordinary programs
- [ ] **P2** Map of features: a library inside the program is found by its texts, for 107 C and C++ libraries. One with few texts, such as Zstandard, or that is not in the list, still looks like the code of the program, and a few functions at its edge can be given to the wrong side
- [ ] **P2** Map of features: functions called through a pointer kept in a table are not linked to those that call them
- [ ] **P2** Triggers: menus and windows that a program builds without resources (those of .NET and VB6 are found), those of Qt, network messages, and options of command line programs
- [ ] **P2** Export of one feature: the C does not always compile when the program uses system functions or structures that are not declared yet
- [ ] **P2** Programs that are packed are recognised, but not unpacked: the source is that of the code that unpacks them. UPX would be the first one, since its format is public
- [ ] **P2** Behaviours: texts whose key comes from outside the program, or that are decrypted by a method of an object, stay hidden
- [ ] **P2** Bundle for an AI: never tried with a real AI service, to see which size and which instructions give the best conversions
- [ ] **P2** Windows that a C or C++ program makes with code, control by control, and those of toolkits such as Qt and GTK. The `Forms` tab shows the dialogs and menus of Windows, the windows of C# programs (Windows Forms and WPF) and the forms of VB6
- [ ] **P3** Map of features: on ARM64, cryptography that is only known by numbers in the code is not found. Tables in the data are
- [ ] **P3** Triggers: a command that a program passes on with `SendMessage`, or finds in a table of its own. Tables of the Microsoft Foundation Classes and signals of GTK are read, but were only tried on small programs made for the test
- [ ] **P3** Export of one feature: one that can report an error often needs a large part of the program. `--depth` limits it, but nothing chooses the limit
- [ ] **P3** Behaviours: a program that calls the system directly, without its libraries, does not show them
- [ ] **P3** Behaviours: rules added by the user in a file, without building the application again
- [ ] **P3** Bundle for an AI: a very large function stays in one part, which can be too long for some AIs
- [ ] **P3** All the handles of Windows are `void *`. The real types, such as `HKEY` and `HHOOK`, would read better, and GCC 14 asks for them
- [ ] **P3** The C of real Windows programs with symbols does not compile, because it declares again structures that `windows.h` already has

## For one language

### C++ programs

The names, the classes, their inheritance and their virtual methods are read. Objects are followed in the code, so their fields and their virtual calls are shown. The functions of the C++ library have their parameters, and texts and streams their type. `try`, `catch` and `throw` are back, also in 32-bit programs of Visual C++. Making, comparing and destroying a text, and adding a value to a list, are one call again when the compiler copied their code. What is left (see also the [plan](plans/phase-6.md)):

- [ ] **P2** `new` of a class whose constructor was copied into its caller: it appears as `operator_new`, then what the constructor does. `new` of an array, of a list or of a number too. In programs of Visual C++ without symbols, that function has no name either. The test `if (p != NULL)` stays before `delete`
- [ ] **P2** Library: other code that the compiler copied stays there in full: `map[key]`, moving a text, `+=` of one character, the counters of `shared_ptr`, destroying a whole list. In programs of Visual C++, so do making and destroying a text
- [ ] **P2** Library: the key and the value of a map have no name: they appear as `ptr1 + 1` and `ptr1[2].color`, a field of the element that follows
- [ ] **P2** Library: the `struct` that a list keeps has no fields, so what follows a text in the same object appears as `*(int64_t *)((char *)&text + 32)`
- [ ] **P2** Library: when the code of two objects that share a place of the stack is too mixed, they stay one array
- [ ] **P2** Exceptions of 32-bit programs of Visual C++: functions that start with `__EH_prolog`, as in MFC and ATL, do not show their `try`.
- [ ] **P2** Library: without symbols, lists, maps and shared pointers are not recognised, because they are not functions of a library. Texts and streams are
- [ ] **P2** Library: functions with the same name and other parameters have the same name in C. Objects passed by value on Windows x64 appear as numbers
- [ ] **P2** Exceptions of programs that contain the C++ library and have no symbols: the functions that start a `catch` are not recognised
- [ ] **P2** Virtual calls on an object that comes from another library or from a list of the C++ library: its class is not known, so the call still appears as an address read from a table
- [ ] **P2** Methods that receive the part of their object for a second base: their fields appear as places after an address
- [ ] **P2** Fields that are objects themselves, or arrays: they appear as separate numbers and addresses
- [ ] **P2** Classes without any virtual method: only their names are in the symbols, and they are not in the list of classes
- [ ] **P2** Without the description of the classes (`-fno-rtti`, `/GR-`), a class that inherits from several others keeps only the first one, and a base that the compiler optimised away is not found
- [ ] **P3** Classes in the list: names made by GCC and Clang do not tell a class from a namespace. One with only static methods, and that no other function mentions, stays outside the classes
- [ ] **P3** Library: the size of the streams of Visual C++ is not known, so those of a function stay arrays of bytes. Neither is anything in programs that contain the library, unless they have symbols
- [ ] **P3** Library: `std_cout` keeps an address for name (`g_40b338`) in 32-bit programs made with MinGW
- [ ] **P3** Exceptions: where a `try` starts and ends is only known by its calls, so a line just before or after may have been inside. Objects that an exception destroys are not shown
- [ ] **P3** Exceptions: when the constructor of what is thrown was copied into the function, its fields are filled one by one before `throw *ptr1`
- [ ] **P3** The functions like `printf` that MinGW puts inside 32-bit programs appear without their parameters
- [ ] **P3** Virtual calls on a base that several bases share (virtual inheritance), in programs made by Visual C++
- [ ] **P3** With symbols in a PDB or DWARF file, the tables of the classes keep the way that the symbols describe them, which makes virtual calls longer to read
- [ ] **P3** Control Flow Guard on ARM64, when the program was not optimised and the address of the check was kept on the stack
- [ ] **P3** Programs made with MinGW: functions of Windows whose parameters are not known are declared again in `program.h`, which can contradict the headers of the compiler
- [ ] **P3** Classes made for the work of a constructor (virtual inheritance) have only one constructor found, not the one that receives the tables from outside
- [ ] **P3** Two functions that do the same can be only one in the file. It then has the name of one of its classes, or none
- [ ] **P3** A destructor that has nothing of its own to do has the name of the class that it is based on, since the compiler leaves no trace of the difference
- [ ] **P3** Never tried on a program made by Visual C++ with its own optimisations across files, except the libraries of Qt and Microsoft

### C# programs

- [ ] **P2** Forms that stay longer than what was written: a `switch` on types comes back as several `if (x is Circle circle)`, `switch` expressions and patterns on properties or lists as plain tests, `x == y` between tuples as one test for each value
- [ ] **P2** Queries with `from` and `select` come back as calls: `.Where(p => p.Age > 20).Select(…)`. They do the same
- [ ] **P2** Text made from values of a generic type (`"" + value`) shows the test for `null` that the compiler adds
- [ ] **P3** About 1 method in 380 of the libraries of .NET still uses `goto`, for example to start an outer loop again, which C# cannot write in another way. 9 of 110,531 are not complete. They say so
- [ ] **P3** `switch` on more than 6 texts in programs built with Mono: a dictionary appears instead
- [ ] **P3** Names of the elements of tuples: only declarations have them. A local variable that nothing named gives a value to keeps `Item1` and `Item2`
- [ ] **P2** Windows: styles and other lists of resources of WPF that are in a file without a class, windows of Avalonia, MAUI and WinUI, and Windows Forms whose controls are made in a loop
- [ ] **P2** Window: choosing another library inside a program published as a single file. `--inside NAME` does it from the command line
- [ ] **P2** Programs compiled in advance to machine code (Native AOT) are shown as C
- [ ] **P2** Export of one feature: 34 of 48 methods taken from real libraries compile at once
- [ ] **P2** Programs whose names or code were scrambled on purpose (obfuscated)
- [ ] **P3** `yield` and `async` of programs built with Mono: the code is there, with the classes that the compiler adds
- [ ] **P3** Texts with `$"{value}"` that are written to a buffer. The others are found
- [ ] **P3** Symbols of old versions of Mono (`.mdb`). PDB files are read, those of today and those of Windows. Without symbols, the names are made from the types
- [ ] **P3** Features: texts that the code decrypts are only found in machine code
- [ ] **P3** Windows: translations that are in separate files (`fr/App.resources.dll`). Only the texts inside the program are shown
- [ ] **P3** Projects: types cannot be changed, since the program says them. Neither can names that the language, a library or `dynamic` looks for
- [ ] **P3** `dynamic`: `x++` comes back as `x += 1`, an element of an array of `dynamic` keeps a conversion, and `Func<dynamic, dynamic>` for a local variable comes back as `Func<object, object>`
- [ ] **P3** Constants by name for libraries other than .NET, Windows Forms and WPF. The others appear as numbers
- [ ] **P3** The C# of large libraries does not compile at once: 0 to 74 errors each on twelve libraries of .NET, about half of them because C# only allows spans in `async` methods since version 13. The others are mostly the rules on references that must not outlive their variable
- [ ] **P3** Resources of .NET programs: images and other files cannot be saved. The texts that the windows use are shown

### VB6 programs

The project, the forms, the events and the code are read. What is left:

- [ ] **P2** Members of libraries and controls of other makers have a name when their library is one of the common ones that the application contains (controls of `MSCOMCTL.OCX`, file dialogs, `RichTextBox`, `Winsock`, `Scripting`, Windows Script Host, ADO, MSXML), or when their file (`.ocx`, `.dll`, `.tlb`, `.olb`) is next to the program or given with `--symbols`. The others appear as `member_7` or `method_24`, such as those of Office and of the editor of VB6. In the 20 programs that were tried, 551 are left of 2,202, without any file next to them
- [ ] **P3** A few members of VB6 itself have no name either, such as those of `Clipboard` and the menus of user controls: their place could not be checked with a real program
- [ ] **P2** Arrays of the program and structures (`Type`) appear with their descriptor and their offsets
- [ ] **P2** `On Error GoTo`: the `catch` also answers the errors of the lines after the `try`, which only a comment says. `if (OnError(1))` and `Resume(1)` stay where the code of the label is mixed with the rest, or goes back to another label: 6 of about 90 in the programs that were tried
- [ ] **P3** A loop with a counter that can hold any value writes the counter before it, `v1 = Empty`, and `for each` can show its variable as a part of an array, `array1[2]`, when others are next to it
- [ ] **P3** Five functions of about 1,100 have a value that is not known, and say so
- [ ] **P2** The list groups the functions by form, module and class, but the page of one starts at its functions: its variables are not described
- [ ] **P2** Programs compiled to P-Code: the project and the forms are shown, but not the code
- [ ] **P2** Controls of other makers: their name, their type, their position and their events are shown, but not their own properties. For those made by the project itself, some events are only a number
- [ ] **P3** A value kept in a temporary variable to be passed by its address stays on its own line: `local1 = 5; f(&local1)`
- [ ] **P3** Texts are joined with `StrCat(a, b)` rather than an operator, since C has none
- [ ] **P3** A few arguments that are left out in the source appear as numbers, such as `-2147352572`
- [ ] **P3** Names of private functions that answer no event, and of the variables: the program does not have them. Members declared `Friend` have no name either
- [ ] **P3** Pictures of the forms are announced with their size, and cannot be saved
- [ ] **P3** When two modules follow each other in the project, the program does not say which one has a function. It is then called `sub_` with its address
- [ ] **P3** The window does not search the forms. `bgh search` does
- [ ] **P3** Texts of the forms are read with the code page of Western Europe, so those in Russian or Chinese are wrong
- [ ] **P3** Programs made with VB5, or by VB6 with rare controls such as those for databases, were not tried

### Go programs

Functions have their name, file, line, parameters and results, constant texts end where they should, and only the author's code is written. Structures, methods, interfaces, maps and channels have the names of the source, even without symbols. What is left (see also the [plan](plans/phase-7.md)):

- [ ] **P2** Texts and slices are written as one value in parameters, results, variables and calls. When the compiler keeps their parts in different places, such as the address on the stack and the length in a register, the line shows both: `text(array1[4], str2.length)`. The same goes for calls through a pointer, whose results stay apart
- [ ] **P2** Values given to `fmt.Println` and the like appear as a list built line by line, with the type of each one: `array1[0] = type_int; array1[1] = v1;`
- [ ] **P2** Interfaces, such as errors, and structures given by value are still shown as several parameters or results
- [ ] **P2** Number of results: Go only writes it for methods, and the application knows it for the functions of the standard library. For the others it looks at the code: about 1 in 11 has too many or too few, mostly functions that are only called through a pointer
- [ ] **P2** Types without a description in the program: the parameters of a function that is not a method are only typed when the code shows it, for instance `int64_t *a1` for a slice of structures
- [ ] **P2** `go` and `defer`: when the compiler copied the function into the one that it puts around the call, the line shows that one, such as `defer main_Store_add_deferwrap1(array1)`, with what it receives in the lines before. Programs made before Go 1.18 still show calls to `runtime_newproc` and `runtime_deferproc`
- [ ] **P2** Tests of the type of an interface (`x.(T)`, `switch x.(type)`): the search in the table of the runtime appears as a loop
- [ ] **P3** Results too large for the registers, such as arrays and structures of more than nine words
- [ ] **P3** ARM64 programs made with Go before 1.18: what functions receive and return on the stack is not read
- [ ] **P3** Results of 8 bytes in 32-bit programs: they appear as two results
- [ ] **P3** Texts of one letter whose length is not next to them can appear as `&g_b94d8`
- [ ] **P3** C code inside a Go program (`cgo`) is read with the way of Go to call functions
- [ ] **P3** Names scrambled on purpose, for instance by `garble`

### Rust programs

Functions have readable names when the program has symbols. Without them, the places of the errors give the file and the line. Constant texts end where they should, `println!` and `format!` show what the author wrote with their values, calls to the methods of a trait have a name, a `str` is one value, a `String` and a `Vec` have a type, fields and one line for each work on them, and most of the library is left out. What is left:

- [ ] **P2** A slice is an address and a length, or looks like a text when it goes where a text can go
- [ ] **P2** Lists that a function only reads, and lists inside other lists or structures, are often still offsets: nothing in the code says that they are lists
- [ ] **P2** Without symbols, a list is named after the size of its elements, such as `Vec_24_bytes`, and what they are is not found
- [ ] **P2** A function received as a parameter, or kept in a variable, has no name when it is called: `((int64_t (*)())a2)(a1)`. There are 109 such calls in `ripgrep`
- [ ] **P2** 11 functions of `ripgrep` are incomplete, 2 in 100 of `typos` and of `just`, mostly because one of their values is not found
- [ ] **P2** Structures, and enumerations such as `Option` and `Result`: they appear as offsets and tests of a number. The program does not keep the names of the fields and of the cases
- [ ] **P2** Without symbols, the types and the traits of the author have no name: a method is `ptr1->method2(…)`, by its position in the table
- [ ] **P2** Without symbols, generic functions of the library made for the types of the author cannot be told from the author's. `ripgrep` then has 6,244 functions instead of 3,577
- [ ] **P2** About 1 function in 100 has a second result that nothing sets
- [ ] **P2** What gives back the memory at the end of each function (`String_free`, `rust_dealloc`) is still there, although the author did not write it. For an optional text, it stays in full, with its test
- [ ] **P3** Some additions to a list stay in full: when the compiler writes the new length further on, for several ways at once, or several additions of ARM64 programs one inside the other
- [ ] **P3** In 32-bit programs, fewer lists are found, and `Vec_free` is rare
- [ ] **P3** A text of a program whose names have the older form, inside `<&T as Display>::fmt`, can be left out with the library: this name does not tell the type
- [ ] **P3** On 32-bit Linux and Windows: the `Formatter` has no type, parameters that several branches push before one call are not shown, and results with a fraction are lost
- [ ] **P3** Without symbols, a few functions of the author can be taken for the library: 2 of 3,577 in `ripgrep`, 61 of 2,236 in `just`
- [ ] **P3** Before Rust 1.93, `println!` keeps the pieces between the values, which appear as a table of texts, without the values in the call
- [ ] **P3** Programs made for the Microsoft tools: their names are in a PDB file. Only programs without it were tried

### Free Pascal programs

A small pack, made as an example for the guide. Names, constant texts, classes with their virtual calls, and the start of the program are read, and the library is left out when there are symbols. What is left:

- [ ] **P2** Without symbols, the library is not told from the code of the author
- [ ] **P2** Texts and lists that are parameters or variables are only addresses, and the parts of a record are offsets
- [ ] **P2** `try`, `except` and `finally` appear as calls to `fpc_setjmp`. Each constructor has one that the compiler adds, with what asks for the memory of the object
- [ ] **P2** Without symbols, virtual methods have the real name of their class, but a number in place of their own name: `zoo_TBird_method_15`. The 13 that all classes have keep their name
- [ ] **P2** A parameter after one of a type that is not a class, a number or a text, such as a record, is only found from the code
- [ ] **P3** Numbers with a fraction that are written on the screen use the old registers of the processor, whose instructions are shown as comments on x64
- [ ] **P3** Tried on x64 Linux only, with version 3.2.2

### Other languages

- [ ] **P2** Language packs added as files, without building the application again. The [guide](packs.md) explains how to add one to the source
- [ ] **P3** Other languages, such as Delphi, Swift, Nim or D: their programs are shown as plain C

## Ideas for afterwards

New features, to start once all the points above are done.

- [ ] Comparison of two versions of one program: which functions are new, gone or changed, with both sources side by side
- [ ] Suggested names for functions and variables, without any AI in the application: from the texts that a function shows, the files that it opens and the functions of the system that it calls
- [ ] Names from an AI outside the application: the parts made for an AI go out, but a list of names cannot come back to be checked and added to the project
