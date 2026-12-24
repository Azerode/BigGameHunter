# Phase 1 plan: first readable C

Phase 1 delivers `bgh`, a command line program that opens an x64 Windows or Linux program and writes readable C. This plan details the "Foundation" line of the [specification](../specification.md#roadmap).

## Result expected

```
bgh identify app.exe            format, architecture, entry point, sections, language
bgh functions app.exe           every function found, and how it was found
bgh disasm app.exe --function main
bgh decompile app.exe --out ./app-src
bgh packs list
```

Every command accepts `--json`. The program is one Rust executable with no dependency outside the Rust standard library.

## Parts, in order

| Part | Work | Done when |
| --- | --- | --- |
| 1. Loaders | Read PE and ELF: sections, symbols, imports, exports, unwind tables. Every read is bounds-checked. | Names and addresses agree with `objdump`, and damaged files give an error, never a crash |
| 2. Disassembler | Decode x64 instructions and print them in Intel syntax | Instruction lengths agree with `objdump` on real programs |
| 3. Function discovery | Start from the entry point, symbols, exports, unwind tables and call targets, then follow the control flow, including `switch` tables | Functions of a stripped program are still found |
| 4. Program model | Functions, calls, data and names, independent of the source language | The disassembler, the decompiler and the commands all read the same model |
| 5. Decompiler | Turn instructions into expressions, remove registers and stack bookkeeping, find parameters, results and types, then rebuild `if`, `while`, `for`, `do` and `switch` | The output rules of the specification hold on the test programs |
| 6. Language packs | Pack contract, with C as the first pack: known functions, start-up code to hide | The core names no language |
| 7. Isolation | Analyse the file in a restricted copy of the program, with time and memory limits | A crash or endless loop in the analysis gives a clean error |
| 8. Tests | See below | The exit test passes on both formats |

## How correctness is checked

Readable output does not have to compile, but compiling it is the strictest available test. For each small C program of the test set:

1. Compile it without optimisation, once for Linux and once for Windows.
2. Decompile the result.
3. Compile the decompiled C, run it, and compare what it prints with the original program.

Only the tests do this. The application itself never runs or compiles anything.

## Limits of this phase

- Only x64 is decompiled. x86 and ARM64 files are identified, and decompiled in phase 2.
- Optimised code is accepted, but its quality is a phase 2 subject.
- Vector and x87 instructions are shown as disassembly comments.
- Compiled C++ and other languages are shown as C, because C is the only language pack so far.
- On Linux the analysis process cannot open files, use the network or start programs. On Windows it only has memory, time and process limits: it is not yet cut off from files and the network.
- PDB and DWARF symbols come in phase 2. Phase 1 uses the names stored in the file itself.

## Results

Measured on the finished phase, on a 4-core Linux machine.

| Check | Result |
| --- | --- |
| Six C programs, without optimisation, built with GCC, Clang and MinGW (Windows) | All 18 decompiled programs print exactly what the originals print, without `goto` and without unknown values |
| Instruction lengths against `objdump` | No difference on the 150,000 instructions of a statically linked program |
| Damaged files | 2,600 randomly altered programs: no crash and no endless analysis |
| Large real programs (optimised, so outside the goal of this phase) | `ls` (184 functions) in 0.5 s, `bash` (2,353 functions) in 5 s. 53 to 65% of the functions are complete; the others mark what is missing |
