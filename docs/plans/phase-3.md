# Phase 3 plan: desktop interface

Until now, BigGameHunter writes C and stops there. Understanding a program takes more: naming what has been understood, correcting types, writing notes, and going back and forth between the C and the machine code. This plan details the "Desktop interface" line of the [specification](../specification.md#roadmap). Each part is delivered in its own pull request and leaves the application usable.

## Starting point

- The command line decompiles a whole program, or one function, and forgets everything afterwards.
- Names, types and structures from debugging symbols already reach the C. What a user decides can take the same way.
- The C does not remember which instruction each line comes from.

## Parts, in order

| Part | Work | Done when |
| --- | --- | --- |
| 1. Projects | A file that keeps names, types, structures and comments chosen by the user, applied each time the program is read | Edits made once appear in the C, on Linux and on Windows, from the command line |
| 2. Links between C and machine code | Each line of C knows its instructions; comments inside functions; who calls what; search in names, strings and code | The command line gives, for any line, the instructions behind it, in JSON |
| 3. Window | List of functions, C and machine code side by side, search, following a call with a click | A user reads and explores a program without the command line |
| 4. Editing in the window | Renaming, types, prototypes and comments from the window, undo, export of the source | The exit test of the phase: a user loads a program, renames and retypes items, and exports the result without the command line |

The first two parts come before the window because the window only shows what they provide, and because every operation must also exist on the command line.

## Choices for the whole phase

- **Window toolkit.** egui, as the specification says. It is compiled into the executable and needs no installation.
- **The library keeps no dependency.** The toolkit is only used by the window. The command line can still be built alone, for servers.
- **One executable.** Opened without arguments, it shows the window. With arguments, it is the command line of today.
- **Isolation stays.** The window never reads the program itself. It asks the restricted process, like the command line does.

## Part 1 in detail: projects

### Approach

The specification proposed SQLite for projects. A plain text file is enough for what a user decides, and it is better here: it needs no dependency, can be read and corrected with any editor, can be compared between two versions, and moves between Windows and Linux without conversion. Results of the analysis are not stored, because they are computed again in seconds.

```
BigGameHunter project 1
program 48213 9f3c21d07a5be410

struct packet { int kind; char *text; struct packet *next; };

function 0x401136 int read_packet(struct packet *p, int size)
comment 0x401136 Called once for each message.
variable 0x404040 int packet_count
local 0x401136 v1 total
```

### Steps

1. **The file.** One line for each decision, sorted by address when BigGameHunter writes it. Declarations are written in C. An error gives the line and the reason, and nothing is applied by halves.
2. **The program it belongs to.** Size and hash of the program are kept. A project made for another program is refused.
3. **Declarations.** A small reader of C declarations: integers, floating point numbers, pointers, arrays, structures and unions, pointers to functions. Structures are laid out with the rules of the program's system.
4. **Functions and variables.** Names and types take the way of debugging symbols, and win over them. Without a declaration, `function 0x401136 read_packet` only gives a name.
5. **When the code disagrees.** The user knows better: a declaration is applied even when the code seems to read other parameters, and a message says so. Only a floating point result that contradicts x86 code is refused, because the C would be wrong.
6. **Local variables and parameters.** They are renamed by the name they have in the C: `local 0x401136 v1 total`.
7. **Comments.** Above a function or a variable. Those inside functions come with part 2.
8. **Commands.** `bgh project new app.exe --out app.bgh` starts one, and `--project app.bgh` applies it in every command. `bgh project set app.bgh "function 0x401136 read_packet"` adds or replaces one decision, so that scripts and the window use the same way.
9. **Tests.** Edits are applied to stripped programs on each processor, compared with what is expected in the C, and compiled again. Damaged projects join the test of damaged files.

### Limits accepted in this part

- A local variable is known by the name that this version gives it. Another version can number variables differently; a name that no longer exists gives a message.
- Types of local variables are not changed yet.
- Structures are neither passed nor returned by value, a structure inside another one needs its own line and a name, and bit fields are not accepted.
- Comments inside functions wait for part 2.

### Results of part 1

- The same 14 decisions are applied to a stripped program for x64, x86 and ARM64 on Linux, and for x64 and x86 on Windows, at two optimisation levels. The C then contains the structures, names, types and comments, and on x64 and x86 Linux it prints the same as the program once compiled again.
- Adding one variable to Bash (1.4 MB) first changed 12,244 lines that had nothing to do with it, because the presence of declarations changed how types were guessed everywhere. Only structures now travel before guesses are made: 3 lines change, those that use the variable.
- On x86, compilers pass parameters of `static` functions in registers. Declared parameters are now placed where the code reads them; before that, the C read variables that had no value.
- 600 projects with random types, wrong addresses and damaged text cause no crash.

## Part 2 in detail: links between C and machine code

### Approach

Each statement remembers the instructions that it comes from, from the moment they are read. When a value moves into the statement that uses it, its instructions go with it. The printer then knows the instructions of every line, and everything else of this part comes from that: showing them, placing comments, and later, in the window, selecting both sides together.

### Steps

1. **Origins.** The addresses that a statement, a condition or a `return` comes from follow it through every pass. An address that is far away, such as a constant prepared at the start of the function, is not repeated on each line that uses it.
2. **Lines.** `bgh decompile --json` gives, for each line of C, its addresses. `bgh decompile --asm` writes the instructions as comments under each line.
3. **Comments inside functions.** `comment 0x401152 text` appears above the line that this instruction belongs to. When the instruction has no line of its own, the comment goes to the closest one before it.
4. **Who calls what.** `bgh calls app.exe` lists, for each function, the functions and libraries that it calls and those that call it, with the address of each call.
5. **Search.** `bgh search app.exe text` looks in the names, the strings and the C, and gives the function, the address and the line.
6. **Tests.** Every call and every write to memory in the C must lead to instructions that do that, on each processor. Lines are compared with the line table that compilers write in their symbols.

### Limits accepted in this part

- An instruction that only prepares the function, saves a register or was removed by the simplification has no line.
- When two paths of a function meet, the C can need a copy, `v1 = v2;`, that is no instruction. It has no address.
- A call through a pointer that is not known until the program runs does not appear in the lists of calls.
- `search` and `calls` decompile the whole program first: 9 seconds for Bash.

### Results of part 2

- On four real programs without symbols (Make for x64, BusyBox for x86 and ARM64, a Windows version of zlib), between 99.3 and 99.6% of the statements lead to their instructions, about two for each line. All the 22,559 calls between their own functions lead to the instruction that makes the call.
- 66 to 82% of the instructions belong to a line. The others mostly save registers, prepare the function or jump from one block to the next.
- On a program with symbols, the functions and variables of each line of C are on the lines of the source that the compiler gives for the same addresses.
- The C of Bash and Make is exactly the same as before, 6% slower for Bash and with 23% more memory.

## Part 3 in detail: the window

### Approach

`bgh` without arguments opens the window. So does `bgh app.exe`, which is what happens when a file is dropped on the icon of `bgh.exe`. The window asks the restricted process once for everything that it shows: functions, C, machine code, calls and strings. Moving from one function to another then takes no time.

### Choices

- **Drawing.** On Windows, the window uses Direct3D, which has a software version in every virtual machine. OpenGL is often missing there, and studying malware needs a virtual machine. On Linux, it uses OpenGL.
- **Opening files.** The list of files is drawn by the window itself. The one of Linux systems would need a service that is not always there. Dropping a file on the window also works.
- **Nothing is written.** The window keeps no settings yet, neither in the registry nor in a folder.
- **The answer is not trusted.** The restricted process may have been taken over by the file under study. What it sends is checked, and names cannot contain control characters.

### Steps

1. **One answer with everything.** A `view` request gives a compact list, read again on the other side with checks at each step. It joins the tests with damaged data.
2. **Functions.** A list with a filter, the program's own functions first, those of libraries on request.
3. **C and machine code side by side.** Only the chosen function is shown. A click on a line selects its instructions, and a click on an instruction selects its lines. Colours tell keywords, texts, numbers and comments apart.
4. **Following.** A click on the name of a function opens it. Back and forward, with the buttons of the mouse too. A panel gives the callers and the functions called.
5. **Search.** In names, strings and C. A click on a result opens its place.
6. **Data and types.** The start of the source and the header, in one entry of the list.
7. **Waiting and errors.** The window stays usable while a program is read, shows for how long, and can give up. Errors appear in the window.
8. **Tests.** The window runs without a screen in the tests: they open a program, click and look at the result, on Linux and Windows. A real window is opened on both systems by the automatic checks.

### Limits accepted in this part

- The version for Linux that includes the window needs the usual C library (GNU). The one for servers, without window, still runs everywhere.
- Projects can be opened in the window, but changed only from the command line until part 4.

### Results of part 3

- Bash (1.4 MB, 2,320 functions) opens in about 10 seconds. The window then takes less than 180 MB, and changing function or searching takes no noticeable time.
- Every function of the program is found in the C with its comments, with nothing shared between two of them. This was checked on programs of the tests for each processor, on Bash and Make, and on 12 Windows libraries.
- Answers cut at any place, or with any byte changed, are refused or give a view that still holds together.
- Texts in Japanese, Chinese or Russian appear with the fonts of the system, read only when they are needed.
- The checks of each pull request open a real window on Linux and Windows, wait for a program to be shown and keep a picture of it.

## Part 4 in detail: changing things in the window

### Approach

Each change in the window is one decision of a project, the same as a line written by `bgh project set`. The window keeps the project in memory. After each change, the restricted process reads the program again with the new project and sends everything back, so the window never guesses what a type changes. A new name is shown at once, before that answer.

### Steps

1. **Pointing.** A right click on a name in the C, on an instruction or in the list opens a menu. `N` renames, `Y` changes the declaration and `;` comments what was clicked last. All the places where a name appears in the function are highlighted.
2. **Names.** Functions, global variables, parameters and local variables.
3. **Declarations.** Those of functions and global variables, written in C and filled in with what the window shows now.
4. **Structures.** A small window lists them. They can be added, changed and removed.
5. **Comments.** Above any line that comes from an instruction, above a function or a variable.
6. **Undo and redo.** Every change of the session, with `Ctrl+Z` and `Ctrl+Y`.
7. **When something cannot be used.** The reason appears in the window, next to a button that undoes the change.
8. **Saving.** `Ctrl+S`. The first time, the window asks where. It asks before replacing another file, and before losing changes when it closes or opens something else.
9. **Export.** The C and its header, into a new folder.
10. **Tests.** The same simulated clicks as in part 3, and a real program renamed, saved and opened again from the command line.

### Limits accepted in this part

- The type of a local variable cannot be changed. The declaration of the function gives those of its parameters.
- Each change reads the program again. This takes about a second for a small program, ten for one like Bash, and the window stays usable meanwhile.

### Results of part 4

- A new name appears at once, even in Bash, and the analysis confirms it about ten seconds later without moving the text.
- Changes made while the analysis runs are kept: it starts again with all of them.
- The tests rename, declare, comment, undo, save, open again and export with simulated clicks. One of them does it on a program compiled for the test, with the real analysis.
- A declaration that the analysis refuses stays in the project until it is undone, with the reason on screen.

Phase 3 is done.
