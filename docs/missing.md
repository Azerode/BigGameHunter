# What is missing

What the [specification](specification.md) asks for and the application does not do yet. Every pull request that adds something removes it here, and adds the limits it leaves.

Last update: 28 December 2026, with very large programs.

## Reading programs

- [ ] Recognition of the static runtime of Microsoft compilers: its files are not public. Anybody with Visual Studio can make the signatures with `bgh signatures`
- [ ] Recognition of other versions of the C library than those included (GNU 2.27, 2.31, 2.35 and 2.39, musl, MinGW), and of libraries compiled with other options
- [ ] Recognition of libraries built with link-time code generation (`/GL`), whose files contain no machine code
- [ ] Structures of programs without symbols: their fields still appear as offsets, such as `a1[3]` or `*(int *)(ptr1 + 52)`, until a project describes them
- [ ] Names of the local variables that an optimised program keeps in registers. Symbols give the others
- [ ] Enumerations by name: symbols describe them, but they appear as integers
- [ ] Parameters of functions called through a pointer: `func1(a, b)` works, but the pointer is declared without them
- [ ] Symbols split into `.dwo` or `dwz` files, and symbols downloaded from servers
- [ ] Named constants, such as `GENERIC_READ` instead of `0x80000000`
- [ ] Types of the parameters of most Windows functions. About 240 are declared; the others show their name, and sometimes lose arguments
- [ ] Detection of the compiler, and of packed or obfuscated files
- [ ] Windows resources: icons, texts and version data. Menus, dialogs and shortcuts are read

## Languages

- [ ] Windows that a C or C++ program makes with code, control by control, and those of toolkits such as Qt and GTK. The `Forms` tab shows the dialogs and menus of Windows, the windows of C# programs (Windows Forms and WPF) and the forms of VB6
- [ ] Language packs added as files, without building the application again. The [guide](packs.md) explains how to add one to the source
- [ ] Other languages, such as Delphi, Swift, Nim or D: their programs are shown as plain C

## C++ programs

The names, the classes, their inheritance and their virtual methods are read. Objects are followed in the code, so their fields and their virtual calls are shown. The functions of the C++ library have their parameters, and texts and streams their type. `try`, `catch` and `throw` are back. What is left, in the order of the [plan](plans/phase-6.md):

- [ ] Library: the code that the compiler copied from it into the program, such as adding to a list or to a map, stays there in full
- [ ] Library: without symbols, lists, maps and shared pointers are not recognised, because they are not functions of a library. Texts and streams are
- [ ] Library: the size of the streams of Visual C++ is not known, so those of a function stay arrays of bytes. Neither is anything in programs that contain the library, unless they have symbols
- [ ] Library: two variables of different types that share a place on the stack can appear as only one, with fields such as `text1.length` for the other
- [ ] Library: `std_cout` keeps an address for name (`g_40b338`) in 32-bit programs made with MinGW
- [ ] Library: functions with the same name and other parameters have the same name in C. Objects passed by value on Windows x64 appear as numbers
- [ ] An object that receives a wrong class can give parameters that do not exist to a function: 28 functions of `Qt6Core.dll` then have an unknown value
- [ ] Exceptions of 32-bit programs made by Visual C++: they keep their state in another way, so `try` and `catch` are not shown there
- [ ] Exceptions of programs that contain the C++ library and have no symbols: the functions that start a `catch` are not recognised
- [ ] Exceptions: where a `try` starts and ends is only known by its calls, so a line just before or after may have been inside. Objects that an exception destroys are not shown
- [ ] Exceptions: when the constructor of what is thrown was copied into the function, its fields are filled one by one before `throw *ptr1`
- [ ] The functions like `printf` that MinGW puts inside 32-bit programs appear without their parameters
- [ ] `new` and `delete` as creation and destruction: they appear as calls to `operator_new` and to the constructor
- [ ] Virtual calls on an object that comes from another library or from a list of the C++ library: its class is not known, so the call still appears as an address read from a table
- [ ] Virtual calls on a base that several bases share (virtual inheritance), in programs made by Visual C++
- [ ] Methods that receive the part of their object for a second base: their fields appear as places after an address
- [ ] Fields that are objects themselves, or arrays: they appear as separate numbers and addresses
- [ ] With symbols in a PDB or DWARF file, the tables of the classes keep the way that the symbols describe them, which makes virtual calls longer to read
- [ ] Control Flow Guard on ARM64, when the program was not optimised and the address of the check was kept on the stack
- [ ] Programs made with MinGW: functions of Windows whose parameters are not known are declared again in `program.h`, which can contradict the headers of the compiler
- [ ] Classes without any virtual method: only their names are in the symbols, and they are not in the list of classes
- [ ] Classes made for the work of a constructor (virtual inheritance) have only one constructor found, not the one that receives the tables from outside
- [ ] Without the description of the classes (`-fno-rtti`, `/GR-`), a class that inherits from several others keeps only the first one, and a base that the compiler optimised away is not found
- [ ] Two functions that do the same can be only one in the file. It then has the name of one of its classes, or none
- [ ] A destructor that has nothing of its own to do has the name of the class that it is based on, since the compiler leaves no trace of the difference
- [ ] Never tried on a program made by Visual C++ with its own optimisations across files, except the libraries of Qt and Microsoft

## Go programs

Functions have their name, file, line, parameters and results, constant texts end where they should, and only the author's code is written. Structures, methods, interfaces, maps and channels have the names of the source, even without symbols. What is left, in the order of the [plan](plans/phase-7.md):

- [ ] Texts and slices that are parameters, results or variables: a text is an address and a length, a slice an address and two numbers
- [ ] Types without a description in the program: the parameters of a function that is not a method are only typed when the code shows it, for instance `int64_t *a1` for a slice of structures
- [ ] `go` and `defer`: they appear as calls to `runtime_newproc` and as functions kept in an array until the end
- [ ] Tests of the type of an interface (`x.(T)`, `switch x.(type)`): the search in the table of the runtime appears as a loop
- [ ] Number of results: Go only writes it for methods. In a program without symbols, about 1 function in 9 has too many or too few
- [ ] Results too large for the registers, such as arrays and structures of more than nine words
- [ ] ARM64 programs made with Go before 1.18: what functions receive and return on the stack is not read
- [ ] Results of 8 bytes in 32-bit programs: they appear as two results
- [ ] Texts of one letter whose length is not next to them can appear as `&g_b94d8`
- [ ] C code inside a Go program (`cgo`) is read with the way of Go to call functions
- [ ] Names scrambled on purpose, for instance by `garble`

## Rust programs

Functions have readable names when the program has symbols. Without them, the places of the errors give the file and the line. Constant texts end where they should, `println!` and `format!` show what the author wrote with their values, calls to the methods of a trait have a name, and most of the library is left out. What is left:

- [ ] Texts and slices: they are still an address and a length, and a list (`Vec`) or a `String` is three numbers
- [ ] Structures, and enumerations such as `Option` and `Result`: they appear as offsets and tests of a number. The program does not keep the names of the fields and of the cases
- [ ] Without symbols, the types and the traits of the author have no name: a method is `ptr1->method2(…)`, by its position in the table
- [ ] When a method of a trait is read from its table before the call, or received as a parameter, the call has no name: `((int64_t (*)())a2)(a1)`. There are 691 such calls in `ripgrep`
- [ ] About 7 functions in 100 of `ripgrep` are incomplete, 15 in 100 of `typos` and 17 in 100 of `just`: they often have one value that could not be determined
- [ ] A text of a program whose names have the older form, inside `<&T as Display>::fmt`, can be left out with the library: this name does not tell the type
- [ ] On 32-bit Linux and Windows: the `Formatter` has no type, parameters that several branches push before one call are not shown, and results with a fraction are lost
- [ ] Without symbols, generic functions of the library made for the types of the author cannot be told from the author's. `ripgrep` then has 6,244 functions instead of 3,577
- [ ] Without symbols, a few functions of the author can be taken for the library: 2 of 3,577 in `ripgrep`, 61 of 2,236 in `just`
- [ ] Before Rust 1.93, `println!` keeps the pieces between the values, which appear as a table of texts, without the values in the call
- [ ] About 1 function in 100 has a second result that nothing sets
- [ ] What gives back the memory at the end of each function (`rust_dealloc`) is still there, although the author did not write it
- [ ] Programs made for the Microsoft tools: their names are in a PDB file. Only programs without it were tried

## Free Pascal programs

A small pack, made as an example for the guide. Names, constant texts and the start of the program are read, and the library is left out when there are symbols. What is left:

- [ ] Without symbols, the library is not told from the code of the author
- [ ] Texts and lists that are parameters or variables are only addresses, and the parts of a record are offsets
- [ ] Classes: their methods have a name, but the tables that describe them are not read, so virtual calls stay addresses
- [ ] `try`, `except` and `finally` appear as calls to `fpc_setjmp`
- [ ] Numbers with a fraction that are written on the screen use the old registers of the processor, whose instructions are shown as comments on x64
- [ ] Tried on x64 Linux only, with version 3.2.2

## C# programs

- [ ] Forms that stay longer than what was written: methods that are both `async` and `yield`, `await` inside `catch` and `finally`, `switch` on texts, patterns, `var (a, b) = …`, names of the elements of tuples, queries with `from` and `select`, generic functions inside methods
- [ ] `yield` and `async` of programs built with Mono: the code is there, with the classes that the compiler adds
- [ ] Texts with `$"{value}"` that are written to a buffer. The others are found
- [ ] Symbols of old versions of Mono (`.mdb`). PDB files are read, those of today and those of Windows. Without symbols, the names are made from the types
- [ ] Features: texts that the code decrypts are only found in machine code
- [ ] Windows: styles and other lists of resources of WPF that are in a file without a class, windows of Avalonia, MAUI and WinUI, and Windows Forms whose controls are made in a loop
- [ ] Windows: translations that are in separate files (`fr/App.resources.dll`). Only the texts inside the program are shown
- [ ] Projects: types cannot be changed, since the program says them. Neither can names that the language, a library or `dynamic` looks for
- [ ] Window: choosing another library inside a program published as a single file. `--inside NAME` does it from the command line
- [ ] Programs compiled in advance to machine code (Native AOT) are shown as C
- [ ] Export of one feature: 34 of 48 methods taken from real libraries compile at once
- [ ] `dynamic`: `x++` comes back as `x += 1`, an element of an array of `dynamic` keeps a conversion, and `Func<dynamic, dynamic>` for a local variable comes back as `Func<object, object>`
- [ ] Programs whose names or code were scrambled on purpose (obfuscated)
- [ ] Constants by name for libraries other than .NET, Windows Forms and WPF. The others appear as numbers
- [ ] The C# of large libraries does not compile at once: 0 to 74 errors each on twelve libraries of .NET, about half of them because C# only allows spans in `async` methods since version 13. The others are mostly the rules on references that must not outlive their variable
- [ ] About 1 method in 130 of the libraries of .NET still uses `goto`, and 9 of 110,644 are not complete. They say so
- [ ] Resources of .NET programs: images and other files cannot be saved. The texts that the windows use are shown

## VB6 programs

The project, the forms, the events and the code are read. What is left:

- [ ] Members of libraries and controls of other makers have no name: they appear as `member_7` or `method_24`. Neither have a few members of VB6 itself, whose place could not be checked with a real program. In the programs that were tried, this is about one member in three
- [ ] In 4 of about 700 functions of the large programs that were tried, the place of the stack is lost after a call to such a member, and what follows is hard to read. Of all the functions, 7 of 1,148 have a value that is not known, and say so
- [ ] `For Each` and `For` with variants appear as calls, such as `ForEachVar(…)`, with variables of the runtime
- [ ] `On Error GoTo` appears as `if (OnError(1)) { … }`, with the code of the label inside. `Resume` only as a call
- [ ] A value kept in a temporary variable to be passed by its address stays on its own line: `local1 = 5; f(&local1)`
- [ ] Texts are joined with `StrCat(a, b)` rather than an operator, since C has none
- [ ] Arrays of the program and structures (`Type`) appear with their descriptor and their offsets
- [ ] A few arguments that are left out in the source appear as numbers, such as `-2147352572`
- [ ] Names of private functions that answer no event, and of the variables: the program does not have them. Members declared `Friend` have no name either
- [ ] Programs compiled to P-Code: the project and the forms are shown, but not the code
- [ ] Controls of other makers: their name, their type, their position and their events are shown, but not their own properties. For those made by the project itself, some events are only a number
- [ ] Pictures of the forms are announced with their size, and cannot be saved
- [ ] When two modules follow each other in the project, the program does not say which one has a function. It is then called `sub_` with its address
- [ ] The window does not search the forms. `bgh search` does
- [ ] Texts of the forms are read with the code page of Western Europe, so those in Russian or Chinese are wrong
- [ ] Programs made with VB5, or by VB6 with rare controls such as those for databases, were not tried

## Using the application

- [ ] Types of local variables. Those of parameters come from the declaration of their function
- [ ] A change in the window reads the whole program again, about ten seconds for one like Bash. New names appear at once
- [ ] Window: opening symbols or signatures. For now they are options of `bgh window`
- [ ] Window: raw bytes, sections, and the machine code that belongs to no function
- [ ] Window: selecting and copying a part of the text. A button copies the whole function
- [ ] Window: list of all the comments and names of the project, and several changes at once
- [ ] Very large programs take minutes and gigabytes: this application itself, 27 MB with 40,000 functions, takes 3 to 5 minutes and 3 GB with four processors. The types and the functions that call each other are still read one after the other, and nothing is shown before the end
- [ ] Window: remembering the size, the last files and the place. Nothing is written for now
- [ ] Window: opened on one real Windows computer, but its tabs were only tried on virtual screens, and never with Wayland
- [ ] Projects: enumerations, bit fields, structures passed by value or declared inside another one
- [ ] Projects: a local variable is known by the name that this version gives it, such as `v1`, and another version can number them differently
- [ ] Calls through a pointer in the list of who calls what, and search with patterns
- [ ] Source written as several files, by feature or module. Everything is in one `program.c` for now
- [ ] Signature of the Windows program, so that Windows does not warn before the first start, and an icon
- [ ] Downloads for ARM64, and a check for new versions

## Finding features

- [ ] Map of features: a library built into the program without being recognised looks like its own code
- [ ] Map of features: on ARM64, cryptography that is only known by numbers in the code is not found. Tables in the data are
- [ ] Map of features: functions called through a pointer kept in a table are not linked to those that call them
- [ ] Triggers: menus and windows that a program builds without resources (those of .NET and VB6 are found), those of Qt, network messages, and options of command line programs
- [ ] Triggers: a command that a program passes on with `SendMessage`, or finds in a table of its own. Tables of the Microsoft Foundation Classes and signals of GTK are read, but were only tried on small programs made for the test
- [ ] Export of one feature: one that can report an error often needs a large part of the program. `--depth` limits it, but nothing chooses the limit
- [ ] Export of one feature: the C does not always compile when the program uses system functions or structures that are not declared yet
- [ ] Behaviours: programs that are packed, meaning that their code is itself encrypted in the file, only show the code that unpacks them
- [ ] Behaviours: texts whose key comes from outside the program, or that are decrypted by a method of an object, stay hidden
- [ ] Behaviours: never tried on real malware, only on small programs made for the test and on ordinary programs
- [ ] Behaviours: a program that calls the system directly, without its libraries, does not show them
- [ ] Behaviours: rules added by the user in a file, without building the application again
- [ ] Bundle for an AI: never tried with a real AI service, to see which size and which instructions give the best conversions
- [ ] Bundle for an AI: a very large function stays in one part, which can be too long for some AIs
- [ ] All the handles of Windows are `void *`. The real types, such as `HKEY` and `HHOOK`, would read better, and GCC 14 asks for them
- [ ] The C of real Windows programs with symbols does not compile, because it declares again structures that `windows.h` already has

## Known weaknesses

- [ ] On Windows, the analysis process is not cut off from files and the network
- [ ] Programs built with Microsoft compilers were read but never recompiled and compared, for want of the compiler: three small ones, and eight builds of zlib with their symbols
- [ ] Assignments of whole structures appear as several moves, each of a few bytes
- [ ] A type declared several times under the same name with different contents keeps only the largest one in PDB files
- [ ] About 3 to 4% of the functions of optimised programs have a value or an instruction that is not recovered (1% on ARM64 Linux). They say so
- [ ] 9 to 17% of the functions of optimised programs still use `goto`
- [ ] Functions that nothing refers to are not found when the program has no symbols and no table for exceptions
- [ ] Programs optimised for size (`-Os`) are less complete on x64 and x86, about 82%: a register saved only to align the stack can look like a parameter or a result
- [ ] Vectorised loops are correct but long
- [ ] 64-bit values in 32-bit programs sometimes appear as two halves
- [ ] A structure returned in two registers loses its second half
- [ ] ARM64: the SVE and SME instructions of recent processors, half precision numbers, and ARM64EC programs
- [ ] ARM64: atomic operations are shown as ordinary reads and writes
- [ ] ARM64 programs for Windows were read but never run here, so only their logic was checked, from programs compiled for the test
- [ ] A 32-bit Clang program at `-O1` gives C that does not compile again
- [ ] Results are not yet compared with other decompilers, nor names and types with the true source
