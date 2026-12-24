# Phase 2 plan: optimised code and three architectures

Phase 1 reads x64 C programs compiled without optimisation. Most real programs are optimised, and many are x86 or ARM64. This plan details the "Three architectures" line of the [specification](../specification.md#roadmap). Each part is delivered in its own pull request and leaves the application usable.

## Starting point

Measured at the end of phase 1 on `ls`, `gzip`, `make` and `bash`, all optimised x64 programs:

- 53 to 65% of the functions are complete. The others say what is missing, mostly vector instructions.
- `goto` is common: about 4 per function.
- Of the six test programs, some still behave differently after decompilation when they were built with `-O1` or `-O2`.

## Parts, in order

| Part | Work | Done when |
| --- | --- | --- |
| 1. Optimised x64 | Vector (SSE) instructions, function parts moved away by the compiler, calls that keep more registers than the convention promises, stack addresses computed in registers, fewer `goto` | The six test programs give the same results at `-O1` and `-O2`, with GCC and Clang |
| 2. x86 | 32-bit decoder, stack parameters, `stdcall`, `fastcall` and `thiscall`, x87 numbers, 64-bit values in two registers | The same tests pass on 32-bit programs, PE and ELF |
| 3. ARM64 | Decoder, calling convention, conditional selection, Windows and Linux files | The same tests pass on ARM64 programs |
| 4. Symbols | DWARF in ELF files, PDB beside PE files: names, types, parameters, local variables, structures | Names and types of a program with symbols match its source |
| 5. Library recognition | Signatures of the common C runtimes, so that statically linked library code is named and hidden | The runtime functions of a stripped static program are recognised |

x86 comes before ARM64 because it shares most of its instructions with x64.

## How it is measured

- The round trip of phase 1 (decompile, compile, run, compare) also runs on optimised programs and on each new architecture.
- A measuring command for developers counts, on any program, the functions that are complete and those without `goto`. The exit test of the phase is at least 95% of functions found and 80% written without `goto` on each architecture.
