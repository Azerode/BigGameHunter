# Phase 4: finding features

Phase 4 of the [roadmap](../specification.md#roadmap). Its exit test: a user finds a known feature in an unfamiliar program and exports it alone.

## Starting point

The application gives readable C, knows who calls what and who uses which data, and shows all of it in a window. In a program of 2,000 functions, nothing says yet where to start reading.

## Parts, in order

Each part is one pull request, with its own plan below, written before the work starts.

| Part | What it brings |
| --- | --- |
| 1. Feature map | Functions grouped by what they do: files, network, cryptography and others, with the evidence. The user can correct the groups |
| 2. One feature alone | From a menu, a button or an exported function to the code behind it. Export of a feature with all that it needs, and nothing else |
| 3. Behaviours | What matters for malware: starting with the system, entering other programs, addresses contacted, hidden strings |
| 4. Bundle for an AI | The code, types, strings, features and doubts, in pieces small enough to be converted one at a time |

## Choices for the whole phase

- **Evidence first.** A group is never just a claim. Each function says why it is there: a call, a string, a known table, or the functions around it.
- **Rules in a text file.** What tells a feature is a list that anybody can read and extend, not code.
- **No network, no AI.** Everything is computed from the program, as before.

## Part 1 in detail: feature map

### Steps

1. **Rules.** For each feature, the names of library functions, the libraries, the strings, the tables and the numbers that tell it. Tables and numbers find cryptography and compression inside programs without symbols: those of AES, SHA, MD5, CRC and others are fixed by their standards.
2. **Direct evidence.** A function that calls `connect` belongs to the network. One string alone proves little: a help text can contain a web address. It only counts when something else in the program shows the same feature.
3. **Neighbours.** A function that only functions of one feature call belongs to it. So does one that mostly calls functions of one feature. These are marked as deduced.
4. **Several features.** A function that downloads a file belongs to both.
5. **Corrections.** Two new lines in projects. `feature 0x401136 Licence check` puts a function in a group, new or not, and `feature 0x401136 none` takes it out of all. `group network Updates` gives a group another name; two groups with the same name become one.
6. **Command.** `bgh features app.exe` lists the groups, their functions and the evidence. `--function NAME` gives those of one function.
7. **Window.** A tab lists the groups. Choosing one shows its functions and the evidence, and keeps only them in the list on the left. A right click puts a function in another group.
8. **Tests.** A program with known features, compiled for each processor and system, with and without symbols. Real programs whose features are known.

### Limits accepted in this part

- Menus and buttons wait for part 2, because they need the resources of Windows programs.
- Libraries included in the program without being recognised look like its own functions.

### Results of part 1

- In a program made for the test, each function is in its group on every processor and system, optimised or not, with and without names. A function that only computes is in none.
- Bash: 3 functions out of 2,320 are about the network, and they are the right ones: `/dev/tcp`, the check for a remote shell, and the name of the machine. Terminal and files come first, with 62 and 101.
- GnuPG: 21 functions about its SQLite database, out of about 1,000. The `zlib` library for Windows: 10 about compression, found by the tables and messages of the standard, without any name.
- The first version put 48 more functions of Bash in the network, because a long function that asks for the name of the machine also calls everything else. Only functions that are mostly about a feature now bring in those that they call.

## Part 2 in detail: one feature alone

### Steps

1. **Resources.** The menus, the dialogs and the keyboard shortcuts of Windows programs, for each architecture, with the number of the command that each item sends.
2. **Procedures.** The functions that receive the messages of the windows. The program gives the one of a dialog to the system when it opens it. The others are the functions that nothing calls directly and that react to a command.
3. **From the command to the code.** Instead of looking for a test on the number of the command, the application computes what the procedure does when it receives this command, and compares with a command that does not exist. The difference is the code of the menu item. This works with `if`, `switch`, tables of jumps, and with a procedure that passes the command to another function.
4. **Tables of commands.** Many programs made with the Microsoft Foundation Classes keep a table of commands and functions in their data. It is read directly.
5. **Other triggers.** The exported functions of a library, and the signals of GTK programs.
6. **Export alone.** `bgh export app.exe --out DIR` with `--feature`, `--trigger` or `--function`. It writes the chosen functions in `feature.c`, and in `needed.c` everything that they need, step by step: functions, data, and functions that this data points to. The header only has the types, libraries and declarations in use. The procedure of a window is written with only the part that answers the chosen command; otherwise it would bring in the whole program.
7. **Window.** A tab lists the triggers. A choice shows the code. A right click on a trigger, a feature or a function exports it alone.
8. **Tests.** A Windows program with menus, a dialog and shortcuts, compiled for x64 and x86, optimised or not. What is exported compiles, contains the right functions and none of the others.

### Limits accepted in this part

- Menus and windows that the program builds itself, without resources, are not found. Neither are those of Qt.
- A network message is not a trigger yet.

### Results of part 2

- The program made for the test has 14 menu items and buttons with code, and one without: 10 menu items of a window, one of a table of commands, and 3 buttons. In 16 builds of it, x64 and x86, from `-O0` to `-O2` and `-Os`, with and without names, all of them lead to the right place. In two stripped x86 builds, a function of a few instructions is shown as part of its caller, as the compiler wrote it.
- Notepad of Wine, optimised, x64 and x86: its 29 menu items and buttons all lead to their code: the function called has a name that says the same as the menu. "Time/Date" exports 2 functions out of 45. In its registry editor, 54 out of 60 are found; the 6 others are check boxes that the program only reads later.
- A function exported from a library, compiled again without the library, gives the same results as the original.
- Looking at Notepad showed a wrong reading of some tables of jumps: `switch` appeared on the content of the table instead of the index. It is corrected for all programs.
- What a feature needs can be large. One command of Bash needs 1,207 functions, because reporting an error can end up almost anywhere in the program. `--depth N` stops after N calls, and only declares the rest.
- Nearly 80 functions of Windows interfaces are now declared, so their arguments appear in the C.

## Part 3 in detail: behaviours

### Steps

1. **Behaviours.** A second text file of rules. A behaviour is a combination: entering another program takes a call that opens it, one that writes into it and one that runs code there, in one function or in those that it calls. For each behaviour, the application says what it means, why honest programs do it too, and where the evidence is.
2. **Names looked up at run time.** A program that wants to hide a function asks for it by name with `GetProcAddress` or `dlsym`. The name then counts as a call.
3. **Values of arguments.** `VirtualAlloc` is ordinary, and memory that is both writable and executable is not. Rules can ask for the value of an argument.
4. **Hidden texts.** Malware keeps its addresses encrypted, or builds them letter by letter. The application already has each function in a form that it can compute, so it computes those that transform data, step by step, on the data that the program gives them. Nothing of the program runs: no instruction reaches the processor, and there is no file or network to reach. The texts found appear in the C, in a comment next to the call.
5. **Traces.** Web addresses, names of machines, IP addresses and ports, registry keys, files, commands, names of pipes and locks. Each one with the functions that use it, whether it was visible or hidden.
6. **Command and window.** `bgh behaviours app.exe`, and a tab in the window.
7. **Tests.** Small programs that contain the evidence of each behaviour without any harmful effect: they are compiled and read, never run. Ordinary programs, to count the false alarms.

### Choices

- **No verdict.** The application never says that a program is malicious, and gives no score. It says what it saw, and the user decides.
- **Rules anybody can extend**, as for features.

### Limits accepted in this part

- Only data that the program itself gives to its functions is computed. A text encrypted with a key that comes from the network or from the command line stays hidden, and so does one whose place is computed by the rest of the program.
- A packed program, whose code is itself encrypted in the file, shows only the code that unpacks it.
- A behaviour spread over functions that do not call each other is not seen as one.

### Results of part 3

- **Behaviours.** There are 21 of them, in `src/features/behaviours.txt`, each with what it needs, why it matters and who else does it. On twelve ordinary programs (Bash, GnuPG, OpenSSL, curl, tar, and Notepad, Regedit, Explorer, Cmd, Wineboot and two libraries of Wine), only Wineboot shows some: it writes the keys that start programs, and stops the other programs. Both are true, since that is its work.
- **Hidden texts.** A program that hides ten texts in eight ways (one repeated byte, a repeated key, rotations, RC4, a table, letters of two bytes, letter by letter, and on the spot) was built with six compilers at five levels: all ten are found in the thirty builds. The search stops after a fixed number of steps, whatever the program does.
- **Partly known values.** Compilers often change one byte of a register and leave the rest. The computation follows which bits are known, or programs optimised for size would hide most of their texts.
- **Clearer C.** More than 100 other functions of Windows are declared. Without them, the C lost every argument after the fourth. Arguments passed on the stack now appear in the call itself, instead of in a small array that all the calls shared.
