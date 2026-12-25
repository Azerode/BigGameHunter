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
