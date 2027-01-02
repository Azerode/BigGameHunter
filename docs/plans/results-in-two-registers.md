# Structures returned in two registers

## The problem

On Linux, and on Windows for ARM64, a function that returns a small structure leaves its parts in two registers, or more. The application only knew the first one, in programs in C. Two functions of a small test:

```c
// source                                        // before
struct pair divide(long a, long b);              int64_t divide(int64_t a1, int64_t a2)
p = divide(100, 7);                              v4 = divide(v3, v2);
printf("%ld %ld\n", p.quotient, p.rest);         printf("%ld %ld\n", v4, 0 /* not set */);
```

The second part was lost in both functions: in the one that returns it, without a word, and in the one that calls it.

| Convention | Where the parts are |
| --- | --- |
| Linux, x64 | `rax` and `rdx` for whole numbers, `xmm0` and `xmm1` for floating-point numbers, or one of each |
| ARM64 | `x0` and `x1`, or `v0` to `v3` when all are floating-point numbers of the same size |
| Linux, x86; Windows, x86 and x64 | in memory, at an address that the caller gives. Windows for x86 uses `eax` and `edx` for 8 bytes |

Languages with several results, such as Go and Rust, already had a way to show them: the caller gives the address where it wants each result after the first one. Programs in C++ had it for two whole numbers.

## The difficulty

Few functions of C do it, and nearly all of them leave something in the other registers. So only what the code reads after a call shows a second result, and there are many false ones:

- GCC knows which registers its own functions leave alone, and goes on using what they held before the call;
- `push rdx` can be a way to move the stack, whatever the register holds;
- `or edx, -1`, `sbb edx, edx` and `cvtsi2sd xmm0, eax` do not depend on what the register holds;
- a function such as `printf` saves all the registers that can hold a parameter;
- the code after a call that never comes back is that of something else.

Without these rules, 521 functions of SQLite had a second result. None has one in its source.

## The plan

1. Look at what the code reads after each call, with the rules above, and at what it gives at once to another function: `f(g())`.
2. A function that returns what another one returns has the same results.
3. Floating-point numbers, and structures with both kinds of numbers.
4. Results that only a table of functions shows: `table[i](x)`.
5. Names of the parameters when one of them is a structure, from the symbols: each part has the name of its field.

## Results

```c
int64_t divide(int64_t a, int64_t b, int64_t *result2)
v5 = divide(v4, v3, &v6);
printf("%ld %ld\n", v5, v6);

double turn(double p_x, double p_y, double k, double *result2)
```

`tests/programs/two_results.c` has six functions that return structures. Its C, compiled again, prints what the original prints in all the 52 trials: 13 compilers or targets at four levels. Before, 11 of them did.

| Program | Functions that return two parts | Functions shown with two parts |
| --- | --- | --- |
| SQLite, x64, GCC | 0 | 0 |
| Lua, x64, GCC | 0 | 0 |
| Bash, x64 | not known | 0 |
| Perl, x64 | not known | 2, probably wrong |

Other defects found on the way:

- a function that is only called through a table was shown as `void` when it also stored its result;
- 32-bit programs of GCC: the stack was lost in a loop when the arguments of a call through a pointer stayed there for the next call;
- 32-bit programs of Clang: a call through a pointer lost some arguments when the next call used their room;
- Windows for x64: the second field of a structure written by another function kept its old value;
- with symbols, a structure received as a parameter gave its name and those of the next parameters to the wrong ones;
- GCC goes on using what a register holds when its own function leaves it alone. The application took this for the result of the function;
- the instructions of SSE3, such as `addsubpd`, were shown as comments. The newest GCC for Windows uses one of them in the test program;
- a structure on the stack took the room after its last field, for the alignment of what looked like one large number. This could be the start of the array that follows.
