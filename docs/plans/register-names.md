# Names of the variables kept in registers

A point of the [list of what is missing](../missing.md), priority P2.

## Starting point

An optimised program keeps most of its local variables in registers. Its symbols still say where each variable is, but as a list: from this instruction to that one, `i` is in `rbx`, then it is in `rcx`. Only the variables with one fixed place on the stack were read, so the code shows `v1` and `ptr3` where the symbols know `i` and `node`.

In Lua, zlib and SQLite, built with `-O2 -g`, 1 to 5% of the local variables shown had their name from the source. The [results](#results) give the numbers before and after.

## Steps

1. **Read the places.** Linux and MinGW: lists of places of DWARF 2 to 4 (`.debug_loc`) and 5 (`.debug_loclists`), and places that are one register for the whole function. Visual C++ and Clang for Windows: the ranges of registers in the PDB file. Both give the same thing: name, type, register, first and last address.
2. **Join them to the values.** In the code being analysed, each value written to a register is a variable of its own. At each instruction, the value that a register has at that moment takes the name of the source variable that the symbols put there.
3. **Keep the names.** The analysis then removes copies and joins values. The name goes to the value that stays. Two values of the same source variable become one again when they are never needed at the same time. Two different variables of the function are not joined into one.
4. **Use them.** The name and the type of the source are used before any invented name. When two variables have the same name, the second gets `_2`.
5. **Inlined functions.** The symbols also name the variables of a function copied inside another one. They are used when the function itself has no name for the value, and they never make a copy of it necessary.

## Choices

- **What the symbols say first, and only when they say it.** A value for which they have no name keeps an invented name. No name is guessed.
- **Names that the user gives stay first.** So do the names of the parameters.
- **No language in the core.** The symbols give places and names. Nothing depends on the compiler.
- **Left out.** Values that the symbols describe by a calculation, and structures spread over several registers.

## Checks

- The share of named variables, before and after, with the number of lines and of `goto`.
- Tests with GCC and Clang, for the three architectures, on Linux and Windows.
- The functions of some programs compared with their source, to see that a name is on the right value.
- Damaged symbols: the reader gives less, and never stops the program.

## Results

Share of the local variables shown with a name from the source:

| Program | Before | After | Lines | `goto` |
| --- | --- | --- | --- | --- |
| Lua, GCC, x64 | 5% | 42% | 26,974 → 26,880 | 264 → 261 |
| Lua, GCC, x86 | 5% | 39% | 26,912 → 26,732 | 249 → 246 |
| Lua, GCC, ARM64 | 5% | 40% | 27,178 → 27,078 | 231 → 231 |
| Lua, Clang, x64 | 3% | 36% | 31,591 → 31,351 | 246 → 246 |
| Lua, MinGW, x64 | 4% | 42% | 26,876 → 26,769 | 273 → 270 |
| Lua, Clang for Windows (PDB) | 3% | 34% | 31,327 → 31,114 | 267 → 265 |
| zlib, GCC, x64 | 1% | 22% | 11,165 → 11,250 | 221 → 223 |
| zlib, Clang for Windows (PDB) | 1% | 17% | 12,393 → 12,345 | 187 → 196 |
| SQLite, GCC, x64 | 5% | 43% | 144,739 → 143,823 | 3414 → 3422 |
| SQLite, Clang, x64 | 3% | 37% | 189,692 → 188,536 | 3911 → 3912 |

- **The variables that a function names itself** are shown in 87% of the cases in zlib (10% before), 85% in SQLite (18%) and 80% in Lua (11%), for GCC and x64. The others share their value with a parameter, or went into an expression.
- **What keeps an invented name** is mostly not in the source: parts of a calculation, or a field read once and used twice.
- **Programs without symbols** give exactly the same source as before.
- **Time**: 7.9 seconds instead of 7.7 for SQLite, with 5% more memory.
- **Limits**: variables on the stack of the old coprocessor (x87), in two registers, or described by a calculation.
