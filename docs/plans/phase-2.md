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
- For any program, `bgh decompile` counts the functions that are incomplete and those that use `goto`. The exit test of the phase is at least 95% of functions found and 80% written without `goto` on each architecture.

## Results of part 1

- The seven test programs, one of them new, give the same results after decompilation at `-O0`, `-O1`, `-O2`, `-O3` and `-Os` with GCC and Clang, and at `-O0`, `-O1` and `-O2` with MinGW. The automatic tests cover `-O0`, `-O1` and `-O2`, and `-O0` and `-O2` for Windows programs.
- On `ls`, `gzip`, `make` and `bash`, 2,902 functions in all, 97% are complete, against 53 to 65% per program before, and 84% have no `goto`. `gzip` alone is at 69% without `goto`, below the 80% of the exit test.
- `bgh decompile` prints these two counts for any program, so no separate measuring command was needed.
- `goto` no longer marks a function as incomplete, because nothing is missing. A comment and the report give the number instead.

Known limits:

- Small pieces of code are sometimes written twice to avoid a `goto`.
- x87 instructions are shown as comments. They are rare in x64 programs and come with part 2.
- Some functions show parameters they do not use, when they pass their registers on to a function with variable arguments.
- A signed addition is assumed not to overflow when only the sign of its result is tested, as C itself does.
- Vectorised loops are correct but long: one line per lane, not the original loop.

## Part 2 in detail: x86

### Approach

The x64 decoder and translator are extended with a 32-bit mode rather than copied: most instructions are the same. The size of an address becomes a property of the program (`word`, 4 or 8 bytes), carried by each function and by the calling convention instead of being written as `8` in the code.

### Steps

1. **Files.** Read 32-bit ELF and PE files: headers, imports, exports, relocations, `.eh_frame`. Follow the import stubs, including the position independent ones that go through `ebx`.
2. **Instructions.** 32-bit mode of the decoder: no REX prefix, `inc` and `dec` in one byte, absolute addresses instead of addresses relative to the instruction pointer, `pusha`, and the complete x87 set. Checked against `objdump` on real programs, as for x64.
3. **Position independent code.** `call` to the next instruction and the `__x86.get_pc_thunk` helpers give the current address. They become constants, so that accesses to data show the data.
4. **Calls.** Parameters come from the stack. The convention of each function is found from its code: `ret n` means the callee removes its parameters (`stdcall`), and a read of `ecx` or `edx` before any write means `fastcall` or `thiscall`. The stack pointer after a call follows from it.
5. **x87.** The depth of the register stack is followed through each function, so that each register becomes an ordinary variable. Values are shown as `double`; the extra precision of the processor is not reproduced.
6. **64-bit values.** Two registers that hold the halves of one number (`add` then `adc`, `edx:eax` results, helper functions such as `__divdi3`) become one variable where both halves are always used together. Elsewhere, the two halves stay visible and correct.
7. **Tests.** The round trip runs on 32-bit programs from GCC, Clang and MinGW, recompiled with `-m32`.

### Limits accepted in this part

- 16-bit code and segments other than `fs` and `gs` are not analysed.
- Structured exception handling of Windows is shown as the code that installs it.
