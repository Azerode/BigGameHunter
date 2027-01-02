# Jumps to an address taken from a table

## The problem

Interpreters often use an extension of GCC and Clang, `goto *table[x]`: the table holds the address of a label for each instruction of the interpreted language. The application takes such a jump for a call through a pointer that ends the function, so everything after it is lost. In Lua, `luaV_execute` has 11 lines instead of about 3,000, and nothing says that a part is missing.

A table of a `switch` is found today from the check before the jump (`cmp`, then `ja`), which also gives its size. Here the code has no check: the interpreter trusts its own instructions.

## What compilers write

| Compiler | Jumps in `luaV_execute` | Address of the table |
| --- | --- | --- |
| GCC, x64 | 5 | in a register for the whole function |
| GCC, ARM64 | 13 | in a register for the whole function |
| GCC, x86 on Linux | 13 | kept on the stack |
| MinGW, x86 and x64 | 6 | in the jump itself, or in a register |
| Clang | 1 | in the jump itself, or in a register |

GCC copies the jump at the end of several instructions of the interpreter, so one `goto *table[x]` of the source gives several jumps with the same table.

## The plan

1. **Find the table without a check.** Each entry must lead inside the function. The first one that does not ends the table. A mask of the index (`x & 0x7f`) gives its largest size.
2. **Find its address when the code before the jump does not show it**: among the addresses that the function computes, the only one where such a table starts.
3. **One `switch` instead of several.** Jumps with the same table become one again, with the lines before them that are the same: the `switch` is back in its loop, and each case ends with `continue` or `break`.
4. **Say so when it fails.** A jump to an address that stays unknown must not look like the end of the function, when it cannot be a call.

## How it is checked

- A small interpreter in the tests that compile the result again, on all the targets, with and without optimisation.
- `luaV_execute` of Lua for each compiler: number of lines, of `goto`, and cases found out of 83.
- No change for programs without such jumps, in particular for tables of functions, which must stay calls.

## Results

`luaV_execute` of Lua, built with `-O2`. All the 83 cases are found with every compiler, in one `switch`.

| Compiler | Lines before | Lines after | `goto` |
| --- | --- | --- | --- |
| GCC, x64 | 11 | 2,450 | 273 |
| GCC, x86 | 26 | 2,462 | 261 |
| GCC, ARM64 | 11 | 2,492 | 312 |
| MinGW, x64 | 11 | 2,351 | 273 |
| MinGW, x86 | 12 | 2,510 | 268 |
| Clang, x64 | 11 | 2,805 | 366 |
| Clang for Windows | 11 | 2,290 | 297 |

The `goto` that are left come from code that the compiler itself shares between several instructions of the interpreter, such as what it does for an error.

Ordinary `switch` had the same problem more often than expected, always without a word:

- a check against a byte above 127 (`cmp dl, 0xb8`) was read as a negative number. `sqlite3VdbeExec` in SQLite goes from 200 to 7,633 lines, and `sqlite3ExprCodeTarget` from 21 to 1,314;
- a check from below (`jb`) was not understood: functions of Perl and Bash;
- without a check, when the compiler knows that the other values never come: `propagatemark` in Lua built with Clang goes from 11 to about 540 lines.

On Windows, a jump that several places of a function share was also taken for the check that Windows adds before calls through a pointer.

A small interpreter is compiled by ten compilers at three levels in the trials: each of the 30 results, compiled again, prints what the original prints, with one `switch` and no `goto`.
