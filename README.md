# BigGameHunter

BigGameHunter turns compiled programs into C that people can read, and .NET programs into C#. It opens Windows (PE) and Linux (ELF) programs, finds their functions, and rebuilds expressions, variables, types, loops and `switch` statements from the machine code.

It is one executable. It needs nothing else installed, never runs the program it studies, and does not use other decompilers.

```c
// bgh decompile program.exe --function gcd
int gcd(int a1, int a2)
{
    if (a2 == 0)
        return a1;
    return gcd(a2, a1 % a2);
}
```

The goal is reading and understanding a program. The C is not guaranteed to compile.

![The window, with Bash open](docs/window.png)

## State

Phase 1 of the [roadmap](docs/specification.md#roadmap) is done: see its [plan, limits and results](docs/plans/phase-1.md). So is [phase 2](docs/plans/phase-2.md), with x86, ARM64, optimised programs, debugging symbols and library recognition. [Phase 3](docs/plans/phase-3.md), the desktop interface, is done: a window shows C and machine code side by side, and names, types and comments are changed there. [Phase 4](docs/plans/phase-4.md), finding features, is done: functions are grouped by what they do, and one feature can be exported alone, starting from a menu, a button or an exported function. [Phase 5](docs/plans/phase-5.md) has started: .NET programs come back as C#, close to how it was written, with `foreach`, lambdas, `async`, `await`, tuples and patterns. Features, exports, bundles for an AI and projects work for them too. For programs made with Visual Basic 6, it shows the forms, the function that answers each event, and code such as `Me->txtName->Text = L"";`. The windows of C# programs, and the dialogs and menus of other Windows programs, are shown in the same way. [Phase 6](docs/plans/phase-6.md), C++, is done: names are readable, and the classes of a program are listed with their inheritance, their virtual methods and what creates and destroys them. Calls to the C++ library show texts and streams with their types, and `try`, `catch` and `throw` are where the author wrote them. [Phase 7](docs/plans/phase-7.md), Go and Rust, is done: the functions of Go programs have their names, parameters and results even without symbols, the library that every Go program contains is left out, texts and slices are one value, as in `main_Till_sell(ptr1, "pen", 3)`, and `go f(x)` and `defer f(x)` are written as in the source. Rust programs have readable names, the texts of `println!`, and the file and line of their errors. A [guide](docs/packs.md) explains how to add another language. [What is missing](docs/missing.md) lists the rest.

| | Now | Later |
| --- | --- | --- |
| Processors | x64, x86, ARM64 | |
| Symbols | DWARF, PDB | |
| Libraries recognised | GNU C library, musl, MinGW, and those you add | Microsoft runtime, C++ libraries |
| Languages | C, C++ (classes, objects, virtual calls, exceptions, and the texts and streams of its library), C#, VB6, Go, Rust, and the basics of Free Pascal, with its classes | Structures and enumerations of Rust, and others through language packs |
| Interface | Window and command line | |
| Optimised programs | Supported; about 1 function in 30 is incomplete and says so | Fewer `goto`, better names and types |

## Download

The [releases](https://github.com/Azerode/BigGameHunter/releases) have an archive for Windows and two for Linux. Extract it anywhere and open `bgh.exe` or `./bgh`: nothing has to be installed. The archive whose name ends with `command-line` has no window, and runs on any Linux.

## Use

Start `bgh` without arguments, or drop a program on it. The window lists the functions on the left, with the C of the chosen one in the middle and its machine code on the right. For a .NET program, it shows C# and the intermediate code.

- Classes are one more level in the list. A click on a class shows it whole, its arrow shows its methods, and a click on a method shows only that one. This works for the classes of C#, C++ and Free Pascal, the types of Go and Rust, and the forms, modules and classes of Visual Basic 6.
- `Whole program`, above the list, shows all the source on one page.
- `Graph of the calls` starts at `main`, with a box for each function that it calls. A click on a box opens it to show those that it calls in turn, with its source on the right, and a double click goes to its source. A right click on a function, or the button above its source, starts the graph from it.
- A click on a line selects its instructions, and a click on an instruction selects its lines.
- A click on the name of a function opens it. `Alt+Left` and `Alt+Right`, or the side buttons of the mouse, go back and forward.
- Dragging over the lines, or `Shift` and a click, selects them, and `Ctrl+C` copies them. `Ctrl+A` selects all the text.
- `Ctrl+F` searches in names, strings and source. `Ctrl+O` opens another program. The last ones are in `File > Last programs` and on the first page, and open where you left them. BigGameHunter keeps this list and the size of the window in `%APPDATA%\BigGameHunter\window.txt`, or `~/.config/BigGameHunter/window.txt` on Linux.
- `File > Open symbols…` and `File > Add signatures of a library…` do what `--symbols` and `--signatures` do on the command line.
- A right click on a name, an instruction or a function changes it: `N` renames, `Y` changes the declaration, `;` writes a comment. `Edit > Structures` describes structures that declarations can use. Without symbols, the structures that a program uses are found from its code, as `struct s_1` with fields such as `field_8`: declaring one parameter with your own structure gives it to the functions that share it.
- The `Features` tab groups functions by what they do, such as files, network or cryptography, and says why. A click on a group limits the list to it.
- The `Forms` tab shows the windows of the program with their controls, texts and properties: dialogs and menus of Windows programs, windows of C# programs (Windows Forms and WPF), forms of Visual Basic 6. A click on the function of an event opens it.
- The `Classes` tab lists the classes of a C++ program, each one under those that it is based on. The page of a class has its constructors, its destructor and its virtual methods, with the class that each one comes from. A click opens the function.
- `Ctrl+Z` undoes and `Ctrl+Y` does again. `Ctrl+S` saves the project, and `File > Export the C` writes the source.
- The `File` menu opens a program, then a project with its names, types and comments. So does dropping the files on the window, or `bgh window app.exe --project app.bgh`.

Everything also works from the command line:

```
bgh identify app.exe                     format, architecture, sections, language, compiler, packing
bgh functions app.exe                    every function found, and how it was found
bgh disasm app.exe --function main       machine code of one function
bgh decompile app.exe --out ./app-src    write the source
bgh packs list                           supported languages
bgh signatures lua.lib --out lua.sig     learn to recognise a static library
bgh calls app.exe                        who calls what
bgh features app.exe                     group functions by what they do
bgh triggers app.exe                     menus, buttons and exported functions, and their code
bgh forms app.exe                        windows, dialogs and menus with their controls, and the
                                         function that answers each event
bgh classes app.exe                      classes of a C++ program, their bases and their methods
bgh behaviours app.exe                   what matters when a program may be harmful
bgh export app.exe --trigger menu-101-40002 --out ./save
                                         write what one menu runs, with all that it needs
bgh export app.exe --for-ai --out ./for-ai
                                         small parts and explanations, to convert with an AI
bgh search app.exe password              look in names, strings and C
bgh project new app.exe --out app.bgh    keep names, types and comments in a file
```

`bgh behaviours` looks for what matters in a program that may be harmful: starting with the system, entering other programs, watching the keyboard, looking for a debugger, deleting backups. It lists the addresses, files, registry keys and commands that the program uses, and the texts that it hides by encrypting them. Each finding leads to the code. It is a list of places to read, not a verdict: honest programs do these things too. BigGameHunter never runs the program under study.

`bgh export --for-ai` prepares a folder that an AI can work from, to convert the program into another language: the code in parts small enough to be read one at a time, what is known about each function, its doubts, and instructions. Add `--feature`, `--trigger` or `--function` to take only one part of the program. `--part-size` changes the size of the parts; the window asks for it too. BigGameHunter contains no AI and sends nothing: you choose whom to give the folder to.

`bgh identify` also tells the compiler, when it left its name, and whether the file was packed or protected, with UPX, ASPack, VMProtect or others. The source of such a program is mostly that of the code that unpacks it, so every command and the window say so. For .NET programs, it tells when the names were scrambled.

When a program comes with debugging symbols, the C uses its real names, types, structures and enumerations. BigGameHunter reads DWARF and PDB, inside the program or in a file next to it (`app.pdb`, `app.debug`). `--symbols FILE` gives another place. Symbols of another version of the program are refused. For .NET programs, they give the names of the local variables.

With or without symbols, the numbers that common functions of Windows and Linux receive have their name, as in `CreateFileA(a1, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL)`.

A VB6 program does not contain the names of what it calls in the controls and libraries of other makers. BigGameHunter knows the most common ones, and reads the others from their own files: put the `.ocx`, `.dll`, `.tlb` or `.olb` next to the program, or give one with `--symbols FILE`.

A program can include whole libraries. BigGameHunter recognises the functions of common C libraries, names them and hides them, so that only the program's own code is left. `--all` shows them. To recognise another library, make its signatures once from its `.a` or `.lib` file, then add `--signatures lua.sig` to any command.

Each line of C knows the instructions that it comes from. `bgh decompile app.exe --asm` writes them under it:

```c
made->count = v1;
//   0x1202  mov dword ptr [rax+0x10], edx
```

With `--json`, they come as a list for other tools.

What you understand about a program goes in a project, a small text file:

```
bgh project new app.exe --out app.bgh
bgh project set app.bgh "struct packet { int kind; char *text; };"
bgh project set app.bgh "function 0x401136 int read_packet(struct packet *p)"
bgh project set app.bgh "local 0x401136 v1 total" "comment 0x401136 Called once for each message."
bgh decompile app.exe --project app.bgh --out ./app-src
```

Declarations are written in C, and the whole program follows them. A comment can have the address of any instruction, and appears above its line. The file can also be changed with any editor, and works the same on Windows and Linux.

`features` also puts the C and C++ libraries built into the program apart, such as SQLite, OpenSSL or zlib, when it knows some of their texts. Their functions are then not mixed with those of the program.

`export` also takes `--feature network`, from the list of `bgh features`, or `--function NAME`. It writes `feature.c`, what was asked for, and `needed.c`, what that needs. `--depth 2` stops after two calls. In the window, a right click on a menu item, a feature or a function does the same.

.NET programs work the same way, with the same commands and the same window. A project can rename their types, methods, fields, properties, parameters and variables (`type 0xADDRESS NewName`, `function`, `variable`, `local`), and the source stays correct. `bgh identify` lists the libraries inside a program published as a single file. The main one is opened; `--inside NAME` opens another.

`decompile` writes `program.c`, `program.h` and `report.json`, which says what could not be recovered in each function and how many `goto` it has. Every command accepts `--json`. `bgh --help` lists all options.

## Untrusted files

The file is analysed in a separate process with limited memory and time. That process cannot open files, use the network or start programs, on Linux and on Windows. On Windows, it can still reach the files of a disk without permissions, such as a USB stick in FAT32 or exFAT. A virtual machine is still the best place to keep malware.

The limits are 5 minutes and 4 GB, and more for programs above 10 MB: a program of 24 MB with 22,000 functions takes 2 minutes and 2 GB with four processors. Meanwhile, the window and the console show how much is done. `--time-limit` and `--memory-limit` change them, also for the window: `bgh window --memory-limit 8192 program.exe`.

## Build

With [Rust](https://rustup.rs) 1.95 or later:

```
cargo build --release
cargo test
```

The result is `target/release/bgh`. On Windows it is a single file that needs nothing else. On Linux, the window needs a desktop with OpenGL, and a system at least as recent as the one that built it. For a Linux server, `cargo build --release --no-default-features --target x86_64-unknown-linux-musl` gives a version without window that runs on any distribution. The tests compile small C programs, so they need GCC or Clang. Those for 32-bit programs need the 32-bit libraries (`gcc-multilib`, or `gcc-13-multilib` next to the ARM64 compiler), those for Windows need MinGW and Wine, and those for ARM64 need its GCC (`gcc-aarch64-linux-gnu`), QEMU and LLD. Those for .NET programs need the .NET kit (version 8 or later), and use the compiler of Mono too when it is there (`mono-mcs`). Those for PDB files need Clang, LLD and `llvm-dlltool`. Those for Go programs need Go 1.21 or later. Tests whose tools are missing are skipped.

### Make a release

1. Change the version in `Cargo.toml`, and write what is new in `docs/releases/VERSION.md`.
2. Once this is on `main`, start the `Release` workflow on GitHub. It makes the archives, tries them, and puts them in a draft.
3. Try the files of the draft, then publish it.

## Add a language

Everything that depends on a language is in a pack that implements the `LanguagePack` trait of [`src/packs/mod.rs`](src/packs/mod.rs). The [guide](docs/packs.md) explains how to write one, and [`src/packs/pascal`](src/packs/pascal) is its example. .NET programs have an engine of their own in [`src/dotnet`](src/dotnet), and [`src/packs/csharp`](src/packs/csharp) writes them.

## Licence

[MIT](LICENSE)
