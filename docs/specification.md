# BigGameHunter: decompiler specification

Last updated: 2026-12-24

## Summary

BigGameHunter turns the machine code of a compiled program into C-like source code that a person can read. It runs on Windows and Linux, opens programs and libraries from both systems, and reads x86, x64 and ARM64. It recognises programs written in C, C++, C# and native VB6. Native programs are shown as C, and .NET programs as C#.

The purpose is reverse engineering: understanding what a program does and extracting its features. It serves three kinds of program equally: the user's own older applications, third-party software and malware samples.

Three choices shape the design:

- **Everything is built in.** The loaders, disassemblers, decompilers and code generators are the project's own, in one portable executable. There is nothing to install.
- **Languages are plug-ins.** Every language is a separate pack around a shared program model, so Rust, Go or another language can be added without changing the core.
- **Readability comes first.** The output does not have to compile. Converting it to another language, or into a program that builds, is left to an AI tool chosen by the user.

Original source code cannot be recovered exactly. Compilation discards comments, most local names, macros and part of the type information, so the goal is clear and faithful code, not the original text.

## Scope

| Area | Version 1 | Later |
| --- | --- | --- |
| File formats | Windows PE (EXE, DLL, OCX) and Linux ELF (executables, .so libraries) | macOS Mach-O, static libraries, raw firmware images |
| Architectures | x86 (32-bit), x64, ARM64 | ARM32, RISC-V, ARM64EC and other mixed Windows binaries |
| Source languages recognised | C, C++, C#, native VB6 | Rust, Go, VB6 P-Code, Delphi |
| Output languages | Readable C for native programs, C# for .NET | None planned: AI tools handle other languages |
| Host systems | Windows and Linux, on x64 | macOS, ARM64 hosts |

VB6 only ever produced 32-bit x86 programs, so VB6 support applies to x86 alone. Ordinary .NET assemblies contain intermediate language, not machine code, so C# recovery works the same way on every architecture.

### Windows and Linux

Both systems have equal status: either host can analyse files from either system, and every release is tested on both.

| Topic | Windows programs | Linux programs |
| --- | --- | --- |
| Files | PE: EXE, DLL, OCX | ELF: executables, position-independent executables, `.so` libraries |
| Symbols | PDB | DWARF, inside the file or in a separate debug file |
| Calling conventions | cdecl, stdcall, fastcall, thiscall, Microsoft x64, Windows ARM64 | System V for x86 and x64, AAPCS64 for ARM64 |
| C++ class data | Microsoft format | Itanium format, used by GCC and Clang |
| Dynamic linking | Import and export tables, ordinals | Dynamic symbol table, PLT and GOT, symbol versions |
| Compilers recognised | MSVC, Clang, MinGW | GCC or Clang |

**Out of scope:** rebuilding an EXE or DLL, converting code to other languages, and defeating licence checks, DRM or commercial protectors. Packed or obfuscated files are detected and reported, then analysed only as far as their visible code allows.

## What "readable C" means

The output uses C syntax and stays faithful to the machine code, but favours clarity over strict C rules. For example, this x64 Linux function:

```
401120:  test  edi, edi
401122:  jle   40112b
401124:  imul  edi, esi
401127:  lea   eax, [rdi+rdi*4]
40112a:  ret
40112b:  xor   eax, eax
40112d:  ret
```

becomes:

```c
// 0x401120
int sub_401120(int count, int value)
{
    if (count <= 0)
        return 0;
    return count * value * 5;
}
```

Names such as `count` are suggestions when no symbols exist, and the application marks them as such.

### Output rules

- Use `if`, `while`, `for` and `switch` instead of jumps. `goto` is a last resort.
- Replace registers and stack offsets with variables, structures and arrays.
- Show known library and system calls by name, with named constants, such as `CreateFileW(path, GENERIC_READ, ...)`.
- Remove compiler noise, such as stack checks and register saving, unless the user asks to see it.
- Keep the original address of every function and block, so each line can be traced back to the machine code.
- Never hide doubt. An unclear instruction appears as a comment with its disassembly, not as a guess.

### Recovery levels

Every function shows how far its recovery went.

| Level | Name | Meaning |
| --- | --- | --- |
| L0 | Disassembled | Instructions and function boundaries found |
| L1 | Structured | Written as C with normal control flow |
| L2 | Typed | Parameters, structures and strings identified |
| L3 | Explained | Named, assigned to a feature and checked by the user |

## Architecture

One shared program model sits between the compiled program and the readable source code. Supporting a new language means writing one pack, with no change to the engines or the interface.

```mermaid
flowchart TD
    input["<b>Compiled program</b><br/>Windows PE or Linux ELF, for x86, x64 or ARM64"]
    loader["<b>Loader and identification</b><br/>Finds the format, architecture, compiler, language and any packer"]
    native["<b>Native engine</b><br/>Disassembly, control flow and data flow<br/>Built in, for x86, x64 and ARM64"]
    dotnet["<b>.NET engine</b><br/>.NET metadata and intermediate code<br/>Built in, for C# programs"]
    subgraph packs["Language packs: recover what is specific to each language"]
        direction LR
        c["C"] ~~~ cpp["C++"] ~~~ csharp["C#"] ~~~ vb6["VB6"] ~~~ rust["Rust"] ~~~ go["Go"]
    end
    model["<b>Shared program model</b><br/>Functions, types, data, resources and calls, independent of any language<br/>Every item keeps its original address and a confidence score"]
    writers["<b>Code writers</b><br/>Produce readable C and C#"]
    out["<b>Export</b><br/>Source files, feature map, and a bundle an AI tool can convert"]

    input --> loader
    loader --> native
    loader --> dotnet
    native --> packs
    dotnet --> packs
    packs --> model
    model --> writers
    writers --> out
    writers -. "user renames and type edits" .-> model

    classDef later stroke-dasharray: 4 4
    class rust,go later
```

Solid packs belong to version 1, and dashed packs come later. VB6, C++, Rust and Go programs are all shown as C.

### Proposed technology

| Component | Choice | Reason |
| --- | --- | --- |
| Application language | Rust | Produces one native executable with no runtime to install; memory safety matters when opening malware |
| Native engine | Own loaders, decoders and decompiler for x86, x64 and ARM64 | No Java, no Ghidra installation, full control of the results |
| .NET engine | Own metadata and intermediate language reader, and C# writer | No .NET installation needed to analyse a C# program |
| Language packs | Version 1 packs compiled in; extra packs loaded as WebAssembly files | The same pack file works on Windows and Linux and runs in a sandbox |
| Desktop interface | egui, compiled into the executable | No browser engine or separate interface framework to ship |
| Project storage | One text file per analysed program, with what the user decided | Easy to copy, to read and to compare. Results are not stored: computing them again takes seconds. SQLite, planned at first, was not needed |

### Independence rules

- The application never calls another analysis tool, and never requires one to be installed.
- The analysis engines are written in this project. [Ghidra](https://github.com/NationalSecurityAgency/ghidra), [ILSpy](https://github.com/icsharpcode/ILSpy) and [RetDec](https://github.com/avast/retdec) serve as references for features and methods.
- Code may be adapted from an open-source project only if its licence is compatible with this project's MIT licence. Its notice is kept and its source lives in this repository.
- General-purpose libraries, such as the window toolkit, are allowed when they are permissively licensed and compiled into the executable.

### Conversion by AI

The application exports a bundle that an AI tool can work from: the readable code, the types, the feature map, the strings and a list of uncertain points. The bundle is split into parts small enough to process one at a time. The application itself contains no AI and contacts no service.

Converted code needs checking. In [DecompileBench](https://arxiv.org/html/2505.11340v1), which covers 23,400 functions, the best general AI model tested produced code that behaved like the original for 34.6% of them. The addresses and doubt markers in the bundle help the user check the result.

## Language packs

A language can be added by dropping a pack into the `packs` folder, with no change to the core. A pack teaches the application to recognise a language and recover its structures. The [guide](packs.md) explains how to write one, with an example.

### Pack contract

| Part | What a pack provides |
| --- | --- |
| Manifest | Name, version, supported architectures and systems, contract version |
| Detector | A confidence score that the program uses this language, with the evidence |
| Recovery | Names, types, strings, classes and calls to the language's runtime |
| Signatures | Patterns that identify the language's standard library, so it can be hidden |
| Presentation | How the language's own constructs should appear in C |

Rules that keep the core independent:

- The core contains no test for a specific language name. An automated check enforces this.
- The contract is versioned. A pack built for version 1.x keeps working across all 1.x releases.
- A construct with no generic equivalent is stored as a named extension with a plain fallback, so it can always be shown in C.
- A pack that crashes is disabled for that analysis, and the program continues as plain C.
- Each pack must pass a shared conformance suite of sample programs before release.

### Languages in version 1

| Language | What can be recovered | Main limit |
| --- | --- | --- |
| C | Functions, control flow, structures, library calls; names when PDB or DWARF symbols exist | Without symbols, names and many types are inferred |
| C++ | Classes, virtual tables, inheritance and exceptions, using run-time type information when present | Templates and inlined code appear expanded |
| C# | Near-complete C# projects from normal .NET assemblies | Native AOT binaries contain machine code and follow the native route to C |
| VB6 (native) | Forms, controls, event handlers, modules, COM classes and calls to `MSVBVM60.DLL` | Procedure bodies are x86 code, so private names and most local variables are lost |

VB6 is the least documented of the four: its file structures were reverse engineered and never published. The Apache-licensed [`visualbasic`](https://docs.rs/crate/visualbasic/0.2.1/source/README.md) library is a useful reference for forms, objects and event handlers. Calls to the VB6 runtime appear in the C output under descriptive names.

### Adding Rust and Go

These two packs are the proof that the design is extensible, because both differ sharply from C.

- **Go:** binaries carry a function table and type descriptions, which usually give function names even without symbols. The pack must model Go's calling convention, goroutines, slices and interfaces.
- **Rust:** symbols and panic messages can reveal crate and file names. The pack must model enums, slices, trait objects and panic paths, and it must cope with heavily inlined generic code.

## Requirements

### Functions

| ID | The application must |
| --- | --- |
| F1 | Identify format, architecture, compiler, language and packer before analysis, and show the evidence |
| F2 | Show disassembly and readable source side by side, linked by address |
| F3 | Let the user rename items, change types, edit prototypes and add comments, then refresh the affected code |
| F4 | Keep user edits when an analysis is run again |
| F5 | Load PDB and DWARF symbols when available |
| F6 | Separate known library code from the program's own code |
| F7 | Extract embedded Windows resources: icons, dialogs, version data and VB6 forms |
| F8 | List imported and exported functions, and show who calls each function and what it calls |
| F9 | Search names, strings, constants and code |
| F10 | Export the source as organised files, grouped by feature or module |
| F11 | Export the AI conversion bundle for the whole program or one feature |
| F12 | Offer every operation from the command line, with JSON output |

```
bgh identify app.exe
bgh decompile app.exe --out ./app-src
bgh features app.exe
bgh triggers app.exe
bgh behaviours app.exe
bgh export app.exe --feature network --out ./network
bgh export app.exe --for-ai --feature network
bgh packs list
```

### Feature discovery

Readable code alone does not explain a large program, so the application also builds a map of its features.

| ID | The application must |
| --- | --- |
| F13 | Group functions into features such as file access, network, cryptography, database, user interface and printing, using their calls, strings and resources |
| F14 | Show the evidence for each group, and let the user rename, merge or split groups |
| F15 | Trace a feature from its trigger, such as a menu item, button, exported function or network message, to the code that implements it |
| F16 | Export one feature with the functions, types and data it depends on, as a separate source folder |
| F17 | List behaviours that matter for malware: persistence, process injection, contacted addresses and encrypted strings |

### Portability

| ID | The application must |
| --- | --- |
| P1 | Ship as one executable per host system, started by copying it and opening it |
| P2 | Need no installer, administrator rights, Java, .NET, Python or compiler |
| P3 | Keep settings and packs in its own folder, and write nothing to the Windows registry |
| P4 | Work fully offline |
| P5 | Open a project copied from another machine, including from Windows to Linux and back |
| P6 | Stay under 100 MB (proposed limit) |

On Linux, the graphical interface relies only on the standard desktop libraries. The command line has no such dependency and also runs on servers.

### Quality and security

- **Untrusted input.** The executable runs its engines in restricted copies of itself, with memory and time limits and no network access. A malformed file must never crash the main application. Because malware is in scope, this isolation is required from phase 1.
- **No execution.** The application never runs the program it analyses.
- **Private.** Files and exports stay on the user's computer. The user decides whether to give a bundle to an AI service.
- **Repeatable.** The same input, settings and version give the same output.
- **Honest.** Uncertain code is marked with its original address and the reason for the doubt.

### Testing

The test set is built from open-source programs compiled by the project, so the true source is always known. It covers each language, operating system, architecture and compiler at several optimisation levels, with and without symbols. Harmless programs that imitate malware techniques test the malware features, so no live malware is stored in the repository.

Every release publishes four measures for each combination:

- the share of functions found
- the share written without `goto`
- the share of parameters and types that match the true source
- the share of functions whose recovered logic matches the true source, checked on a sample

A drop against the previous release blocks publication. During development, results are also compared with Ghidra and ILSpy, which are never shipped.

### Legal use

The application asks the user to confirm their right to analyse a file. In the EU, a lawful purchaser may decompile a program to correct errors, [within conditions set by the Court of Justice](https://cms.law/en/gbr/legal-updates/decompilation-defences-and-copyright-cjeu-top-system-decision), and the result may be used only for that purpose. Rules differ elsewhere, and redistributing recovered code generally needs the rights holder's permission. This is general information, not legal advice.

## Roadmap

Each phase ends with something usable, and the next one starts only when its exit test passes. The percentages are proposed targets, to be adjusted after phase 1 gives a baseline.

| Phase | Delivers | Exit test |
| --- | --- | --- |
| 1. Foundation | PE and ELF loaders, x64 disassembler and decompiler, program model, readable C, isolated engine processes, command line on Windows and Linux | Small C programs compiled without optimisation, as PE and as ELF, give C whose logic matches the true source |
| 2. Three architectures | x86 and ARM64, optimised code, library recognition, symbols | At least 95% of functions found and 80% written without `goto` on each architecture |
| 3. Desktop interface | Side-by-side views, renaming, type editing, search | A user loads a program, renames and retypes items, and exports the result without the command line |
| 4. Features | Feature map, tracing, malware behaviours, AI bundle | A user finds a known feature in an unfamiliar program and exports it alone |
| 5. C# and VB6 | Own .NET engine, VB6 forms and events | C# classes and methods, and VB6 event handlers, match the true source on the test set |
| 6. C++ | Classes, inheritance, virtual calls, exceptions | Class hierarchies match the true source on the test set |
| 7. Extensibility proof | Rust and Go packs, public pack guide | Both packs ship without a change to the core |

The pack contract is in place from phase 1, with C as its first user. Version 1 is complete at the end of phase 6.

## Main risks

**Writing the engines is the largest risk.** It adds far more work than embedding Ghidra and ILSpy, and early results will be weaker. The response is to deliver one architecture first, measure against the existing tools, and publish the results of every release.

| Risk | Response |
| --- | --- |
| Optimised code is hard to turn into clear C | Show the disassembly beside it, mark doubts, and improve on measured cases |
| Clean-looking code can be wrong | Check recovered logic against known source, and keep every line traceable |
| Native VB6 structures are poorly documented | Build a VB6 test set early; limit version 1 to standard controls |
| Scope grows with each language | New languages arrive only as packs that pass the conformance suite |

## Decisions

| Topic | Decision |
| --- | --- |
| Goal | C-like code that people can read; it does not have to compile |
| Conversion to other languages | Done afterwards with an AI tool, outside the application |
| Programs targeted | Own older applications, third-party software and malware, with equal priority |
| VB6 output | C |
| C# output | C# |
| Application language | Rust |
| Distribution | Portable: copied from machine to machine, with no heavy environment to install |
| Existing tools | As independent as possible; open-source projects may inspire features, but the work happens inside the application |
