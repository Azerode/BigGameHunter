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

### Results of part 2

- The seven test programs and a new one for the calling conventions give the same results after decompilation at `-O0`, `-O1` and `-O2` with GCC and MinGW, and at `-O0` and `-O2` with Clang. At `-O1` with Clang, one of the eight does not compile again: a loop starts one element before its table, on the end of another table.
- 12 programs and libraries of 32-bit Linux (`bash`, `tar`, `make`, `grep` and others) were read without a crash: 5,004 functions, 97% complete, 87% without `goto`.
- 39 programs and libraries of 32-bit Windows, those of Wine, were read without a crash: 10,239 functions, 96% complete, 91% without `goto`.
- In a test program without symbols, every function is still found, on 32-bit Linux and Windows as on x64. 5,000 damaged files, x86 and x64, caused no crash.

Beyond the plan:

- A list of the 12,000 functions of the Windows libraries tells how many bytes each one removes from the stack. It comes from the names in the MinGW-w64 import libraries.
- Pointers to library functions are followed through registers and the stack, so calls that reuse a pointer show their function and its arguments.
- The data of the current thread appears as `NtCurrentTeb()` on Windows and `__builtin_thread_pointer()` on Linux, on x64 too.
- The result no longer changes from one run to the next.

Known limits:

- Programs built with Microsoft compilers were not tested, because none is available here. Their conventions and support functions are handled, but only checked with GCC, Clang and MinGW.
- A 64-bit value is sometimes still shown as two halves, mostly in optimised code.
- When the code does not tell how much an unknown function removes from the stack, the arguments of the calls that follow can be missing. This was seen in 22 functions of the seven Windows files checked for it, which hold several thousand.

## Part 3 in detail: ARM64

### Approach

ARM64 gets its own decoder, in `src/arm64`, because nothing of its encoding is shared with x86. It fills the same instruction record: branches, calls and returns carry the same names on every processor, so the search for functions, the control flow and everything after the translation stay common. A separate translator turns the other instructions into the intermediate representation.

### Steps

1. **Instructions.** Integer, branch, load and store, floating point, and the vector instructions that compilers produce. The rest is shown by its code and marked as not translated. Checked against `objdump` on real programs.
2. **Files.** ARM64 ELF and PE files: relocations, import stubs (`adrp`, `ldr`, `br`), and the function table of Windows, which differs from that of x64.
3. **Functions.** No return address on the stack: `bl` leaves it in `x30`. Calls in tail position, functions that only jump, `BTI` and pointer authentication marks, addresses built in two instructions (`adrp` then `add` or `ldr`).
4. **Calls.** Eight integer and eight floating point registers, then the stack. Windows passes the variable arguments of `printf` in integer registers, Linux in both kinds. Large results go through `x8`.
5. **Translation.** Conditional selection (`csel`, `cset`, `cinc`), conditional comparison (`ccmp`), bit fields (`ubfx`, `bfi`), pairs (`ldp`, `stp`), addresses that move with the access, multiply and add, and conversions between integers and floats.
6. **Switches.** Tables of 1, 2 or 4-byte distances, scaled by four.
7. **Tests.** The round trip runs on ARM64 programs from GCC and Clang with QEMU, and the output is compiled for the machine that runs the tests.

### Limits accepted in this part

- SVE, SME and ARM64EC are not analysed.
- Windows programs are read, but cannot be run here: neither Wine nor MinGW is available for ARM64 in Ubuntu.
- `char` is unsigned on ARM64 Linux. The output always says which one it means.

### Results of part 3

- The eight test programs, one of them new, give the same results after decompilation on ARM64 Linux at `-O0`, `-O1`, `-O2`, `-O3` and `-Os` with GCC and at `-O0`, `-O1` and `-O2` with Clang: 64 round trips.
- The same programs compiled for Windows on ARM64 with Clang at `-O0`, `-O1` and `-O2` give the text of the original source: 24 round trips. The Windows program itself is not run.
- 25 programs of ARM64 Linux (`bash`, `tar`, `make`, `grep` and others) were read without a crash: 4,386 functions, 99% complete, 83% without `goto`.
- Two small Windows ARM64 programs built with Microsoft compilers were read without a crash: 1,011 functions, 92% complete. More than half of the others are support functions of the compiler that set up the floating point unit or stop the program.
- On a program that contains the whole C library, 103,000 instructions, the names match those of `objdump`. The 0.3% that are not known belong to SVE, SME and memory tags.

Beyond the plan:

- `ld2`, `ld3`, `ld4` and their opposites, which compilers use for arrays of small records, and table lookups (`tbl`).
- Tests done in one block and used in another are now done where the values are known. This also removed unknown values on x64.
- A loop that stops at the end of a global array names that array, not the variable that happens to follow it.

Known limits:

- Atomic operations are shown as ordinary reads and writes.
- A fused multiply and add is shown as `a + b * c`, which rounds once more.
- A structure returned in two registers loses its second half, as on x64.

## Part 4 in detail: symbols

### Approach

A new module, `src/symbols`, reads both formats into one description of the program: functions with their parameters and local variables, global variables, and structures. The rest of the application never knows whether it came from DWARF or PDB. Everything in it stays optional: a program without symbols needs none of it.

Symbols are untrusted like the program itself, so they are read inside the restricted process, with the same checks on every size and offset.

### Steps

1. **DWARF.** Versions 2 to 5, in ELF files and in the PE files that MinGW produces, compressed (`zlib`) or not. Entries are read when they are needed, because these tables are often larger than the program.
2. **PDB.** The container, the types, the functions, the global data and the names that Microsoft and LLVM linkers write.
3. **Finding the symbols.** Inside the program, then in a file beside it: `program.pdb` or `program.debug`. `--symbols FILE` names another place. The identifiers stored in both files are compared, so that the symbols of another version are never used.
4. **Functions.** Names, parameters, result type. A compiler can remove parameters from a function it optimises; the declaration is not used when the file says so or when the code shows otherwise.
5. **Variables.** Names and types of parameters, of global variables, and of local variables kept on the stack.
6. **Structures.** Definitions in the header, and accesses written `p->next`, `list[i].name` or `a.b[3]` instead of offsets. Nested structures, unions, arrays and bit fields included. An access that matches no field keeps its present form.
7. **Tests.** The round trip runs on programs with symbols, stripped of nothing. A new test compares the names, types and fields of the output with the source. Damaged symbols join the test of damaged files.

### Limits accepted in this part

- Local variables that an optimised program keeps in registers get their type from use, not their name.
- Enumerations appear as integers.
- C++ classes appear as plain structures.
- Symbols split into `.dwo` or `dwz` files are not read, and nothing is downloaded from symbol servers.

### Results of part 4

- 116 round trips of programs with DWARF symbols give the same results: Linux on x64, x86 and ARM64 and Windows on x64, with GCC and Clang, from `-O0` to `-O3`.
- 34 round trips of Windows programs with a PDB file give the same results, on x64 and x86, with Clang and the LLVM linker.
- Eight builds of zlib made with Visual Studio 2013 and 2015, on x64 and x86, optimised or not, were read with their PDB files: 1,289 functions, 96% complete, 22 `goto` in all. Structures such as `struct internal_state` come back with their fields.
- A new test compares the output with the source: definitions of structures, declarations of functions, accesses to fields, names of variables, initial values. It runs on DWARF 4, DWARF 5 and PDB.
- 3,000 files of damaged symbols were read without a crash.

Beyond the plan:

- What Microsoft compilers add to debug builds is no longer shown: the checks of the stack, and the `0xcc` bytes that fill the variables. The check of the return address is hidden in all their programs.
- Functions that these compilers split into several pieces are whole again. A step that only jumps to a function is shown as that function.
- On x86, an array that ends where its section does is recognised when a loop counts up to its end.

Known limits: those accepted above, and the ones in [what is missing](../missing.md).

## Part 5 in detail: library recognition

### Approach

A program linked statically contains the C library: often a thousand functions around ten of its own. Without symbols they all look alike. Signatures recognise the library ones, so that they get their real name and stay out of the output.

A signature describes one function of a library: its length, a hash of its bytes, the places a linker changes, and what each of these places refers to. The bytes at those places are left out of the hash. Nothing of the library itself is stored.

A new module, `src/signatures`, holds all of it. The rest of the application only learns which functions belong to a library, and their names.

### Steps

1. **Reading libraries.** Archives (`.a`, `.lib`) of ELF and COFF objects for x64, x86 and ARM64. Object files say exactly which bytes the linker changes. The instructions that linkers rewrite are left out as well.
2. **A signature file.** Small, and read with the same care as any other untrusted file. `bgh signatures LIBRARY... --out FILE` makes one, so that anybody can teach BigGameHunter a library it does not know.
3. **Finding candidates.** Every function found in the program is compared with the signatures of its processor and format.
4. **Choosing.** Short functions are often identical. What a function calls decides between them: a match must agree with the names of the functions it leads to. A recognised function also names the ones it calls, even those too short to have a signature. When several names remain possible, none is given.
5. **Using the result.** Recognised functions are named and hidden like the present support code, and calls to them use the declarations of the C library. What library code calls directly is library code too. `main` is found in static programs.
6. **Included signatures.** The GNU C library of several distributions, musl, and the support code of MinGW and GCC. Each comes from public packages, and the script that made them is kept in the repository.
7. **Other libraries.** `--signatures FILE` adds one for a run. `identify` lists the libraries recognised.
8. **Tests.** Static programs are built, stripped and read, and the names found are compared with the symbols that were removed. A wrong name counts as a failure; a missing one lowers the score. Damaged libraries and signature files join the test of damaged files.

### Limits accepted in this part

- The static runtime of Microsoft compilers is not public, so its signatures cannot be made here. Anybody with Visual Studio can make them with the command above.
- A library compiled with other options has other bytes, and is not recognised.
- C++ libraries wait for the phase that reads C++.

### Results of part 5

Fifteen static programs of Debian and Ubuntu (`bash`, `busybox`, `zsh` and `sash`, on x64, x86 and ARM64), stripped by their distribution, were compared with the symbols that it publishes separately.

- 19,596 library functions get a name, 723 to 1,884 in each program. 24 of these names are wrong: 0 to 3 in each program, and 9 in one built with a version of the library that is not included. In `busybox`, which only contains the C library, 91 to 95% of the library functions are named.
- One function of these programs, out of about 21,000, was taken for a library function and hidden.
- `bash` for Ubuntu 22.04 was built with version 2.34 of the GNU C library, which is not included. Only 40% of its library functions are named, and the rest is shown.
- Lua, taught with `bgh signatures` from its public `.lib` files, is recognised in its DLL: 1,144 functions with Clang, 979 with Visual Studio 2022 in a debug build with incremental linking.
- The search takes less than a second. The signatures add 2.3 MB to the executable.

These programs showed other weaknesses, now corrected:

- Functions whose address is only in the data, such as those of a table of commands, are found. `busybox` went from 3% of its functions to 85% on x86, 95% on ARM64 and 98% on x64.
- `main` is found in static programs for x86 and ARM64.
- A function that copies memory with vector registers is no longer thought to return a floating point number when many callers read an integer. 92% of the functions of `zsh` are complete, against 68% before.
- When a program has its own `malloc` or `free`, they get the standard declaration.
- The support functions of Linux programs are named and hidden without symbols.

Known limits: those accepted above, and the ones in [what is missing](../missing.md).

## Results of phase 2

The exit test asks for 95% of the functions found and 80% written without `goto` on each architecture. On the fifteen programs above:

| | Found | Without `goto` | Complete |
| --- | --- | --- | --- |
| x64 | 99% | 83% | 88% |
| x86 | 94.5% | 87% | 86% |
| ARM64 | 98% | 80% | 96% |

On x86, all the missing functions are in `busybox`. Two thirds of those that are not found there are never used: nothing in the program refers to them. `bash` and `zsh` are at 100% on every architecture. ARM64 only just reaches the target for `goto`, and `bash` and `zsh` alone are at 76%.
