# What is missing

What the [specification](specification.md) asks for and the application does not do yet. Every pull request that adds something removes it here, and adds the limits it leaves.

Last update: 24 December 2026, with ARM64.

## Reading programs

- [ ] Names, types and structures from debugging symbols: PDB and DWARF (next)
- [ ] Recognition of library code included in a program, so that it is named and hidden
- [ ] Structures: their fields still appear as offsets, such as `a1[3]` or `*(int *)(ptr1 + 52)`
- [ ] Named constants, such as `GENERIC_READ` instead of `0x80000000`
- [ ] Types of the parameters of most Windows functions. Only about 50 are declared; the others show their name and arguments
- [ ] Detection of the compiler, and of packed or obfuscated files
- [ ] Windows resources: icons, dialogs, version data

## Languages

- [ ] C# (.NET programs)
- [ ] Native VB6
- [ ] C++: classes, inheritance, virtual calls, exceptions. C++ programs are shown as plain C for now
- [ ] Rust and Go, to prove that languages can be added
- [ ] Language packs added as files, without building the application again

## Using the application

- [ ] Desktop interface: machine code and C side by side, search
- [ ] Renaming, changing types and comments, kept when the analysis runs again
- [ ] Projects that can be copied from one machine to another
- [ ] List of who calls each function
- [ ] Source written as several files, by feature or module. Everything is in one `program.c` for now
- [ ] Published version to download

## Finding features

- [ ] Map of features: files, network, cryptography, interface and others
- [ ] Tracing a feature from a menu, a button or an exported function
- [ ] Export of one feature alone
- [ ] List of behaviours that matter for malware
- [ ] Bundle for conversion by an AI

## Known weaknesses

- [ ] On Windows, the analysis process is not cut off from files and the network
- [ ] Programs built with Microsoft compilers are hardly tested: three small ones were read, and their source was not available to compare
- [ ] About 3 to 4% of the functions of optimised programs have a value or an instruction that is not recovered (1% on ARM64 Linux). They say so
- [ ] 9 to 17% of the functions of optimised programs still use `goto`
- [ ] Vectorised loops are correct but long
- [ ] 64-bit values in 32-bit programs sometimes appear as two halves
- [ ] A structure returned in two registers loses its second half
- [ ] ARM64: the SVE and SME instructions of recent processors, half precision numbers, and ARM64EC programs
- [ ] ARM64: atomic operations are shown as ordinary reads and writes
- [ ] ARM64 programs for Windows were read but never run here, so only their logic was checked, from programs compiled for the test
- [ ] A 32-bit Clang program at `-O1` gives C that does not compile again
- [ ] Results are not yet compared with other decompilers, nor names and types with the true source
