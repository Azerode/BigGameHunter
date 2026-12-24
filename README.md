# BigGameHunter

BigGameHunter turns compiled programs into C that people can read. It opens Windows (PE) and Linux (ELF) programs, finds their functions, and rebuilds expressions, variables, types, loops and `switch` statements from the machine code.

It is one executable. It needs nothing else installed, never runs the program it studies, and does not use other decompilers.

```c
// bgh decompile program.exe --function gcd
int gcd(int a1, int a2)
{
    if (a2 == 0)
        return a1;
    return gcd(a2, a1 % a2);
}
```

The goal is reading and understanding a program. The C is not guaranteed to compile.

## State

Phase 1 of the [roadmap](docs/specification.md#roadmap) is done: see its [plan, limits and results](docs/plans/phase-1.md). [Phase 2](docs/plans/phase-2.md) is in progress. [What is missing](docs/missing.md) lists the rest.

| | Now | Later |
| --- | --- | --- |
| Processors | x64, x86, ARM64 | |
| Symbols | DWARF, PDB | |
| Languages | C | C++, C#, VB6, and others through language packs |
| Interface | Command line | Desktop application |
| Optimised programs | Supported; about 1 function in 30 is incomplete and says so | Fewer `goto`, better names and types |

## Use

```
bgh identify app.exe                     format, architecture, sections, language
bgh functions app.exe                    every function found, and how it was found
bgh disasm app.exe --function main       machine code of one function
bgh decompile app.exe --out ./app-src    write the C source
bgh packs list                           supported languages
```

When a program comes with debugging symbols, the C uses its real names, types and structures. BigGameHunter reads DWARF and PDB, inside the program or in a file next to it (`app.pdb`, `app.debug`). `--symbols FILE` gives another place. Symbols of another version of the program are refused.

`decompile` writes `program.c`, `program.h` and `report.json`, which says what could not be recovered in each function and how many `goto` it has. Every command accepts `--json`. `bgh --help` lists all options.

## Untrusted files

The file is analysed in a separate process with limited memory and time. On Linux that process cannot open files, use the network or start programs. On Windows it cannot start programs, but it is not yet cut off from files and the network, so study malware in a virtual machine there.

## Build

With [Rust](https://rustup.rs) 1.82 or later:

```
cargo build --release
cargo test
```

The result is `target/release/bgh`. For a Linux executable that runs on any distribution, add `--target x86_64-unknown-linux-musl`. The tests compile small C programs, so they need GCC or Clang. Those for 32-bit programs need the 32-bit libraries (`gcc-multilib`, or `gcc-13-multilib` next to the ARM64 compiler), those for Windows need MinGW and Wine, and those for ARM64 need its GCC (`gcc-aarch64-linux-gnu`), QEMU and LLD. Those for PDB files need Clang, LLD and `llvm-dlltool`. Tests whose tools are missing are skipped.

## Add a language

Everything that depends on a language is in a pack that implements the `LanguagePack` trait of [`src/packs/mod.rs`](src/packs/mod.rs). [`src/packs/c`](src/packs/c) is the first one.

## Licence

[MIT](LICENSE)
