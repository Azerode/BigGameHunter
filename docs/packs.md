# Adding a language

Everything that depends on a language is in a pack: a folder of [`src/packs`](../src/packs) with a type that implements the `LanguagePack` trait. The rest of the application does not know which languages exist, and a test checks it.

[`src/packs/pascal`](../src/packs/pascal) is the example. It reads the programs of Free Pascal, in three files and about 600 lines, tests included. This page follows it.

A pack is compiled into the application for now. Packs added as files are on the [list of what is missing](missing.md).

## Before writing code

Make a small program in the language, with a function that takes a list, one that takes a text, a class and a few texts to print. Compile it twice, with and without symbols, then look at what the application already shows:

```
bgh identify shop
bgh functions shop
bgh decompile shop --out before
```

Then look for what the language leaves in the file. The answers decide what the pack does:

| Question | Free Pascal |
| --- | --- |
| What is in every program of this language, even without symbols? | The version of the compiler, `FPC 3.2.2` |
| How are the names written? | `P$SHOP_$$_TOTAL$TITEMS$$LONGINT` for `total(items: TItems): longint` |
| Which functions are not the author's? | Those of units such as `SYSTEM`, and those that start with `fpc_` |
| How does the program know where a text ends? | A length before the letters |
| Where does the author's code start? | A table that the entry point gives to the library |
| How do functions receive and return values? | As in C |

## The smallest pack

Only two methods are required. All the others say "as in C", so a pack writes what is different and nothing else.

```rust
pub struct PascalPack;

impl LanguagePack for PascalPack {
    fn manifest(&self) -> Manifest {
        Manifest { name: "Free Pascal", version: "1.0", contract: CONTRACT, architectures: &["x64"], systems: &["Linux"] }
    }

    fn detect(&self, image: &Image) -> Detection {
        // A score from 0 to 100, and what the user reads as the reason.
    }
}
```

Add the module and the pack to `PACKS`, in [`src/packs/mod.rs`](../src/packs/mod.rs). Nothing else changes outside the folder.

- **The best score wins.** Plain C gives between 30 and 80, so it is chosen when no other pack is sure.
- **0 without evidence.** A pack that recognises nothing gives 0 and an empty list. Any other score comes with a sentence for the user.
- **More than 80 only when sure.** A name that a C program can also have is not enough.
- **`manifest` says what was tried.** Not what could work.

## What a pack can say

`prepare` comes first. It receives the file and adds what it knows to `image.told`, in [`src/image/mod.rs`](../src/image/mod.rs). These are facts about the program, in a form that does not depend on the language. The ones used most:

| In `image.told` | What it changes in the C | Used by |
| --- | --- | --- |
| `included` | These functions belong to a library: they keep their name, and their code is not written | Pascal, Go, Rust |
| `silent_library` | The parameters of these functions are found from their code | Pascal, Rust |
| `standard` | These functions are those of the C library, copied into the program: they have the declaration of C | Rust |
| `lengths` | Texts of a known length, by address | Pascal, Go, Rust |
| `written` | Texts that the program stores in another form, such as a length and then the letters | Pascal, Rust |
| `internal` | Data that describes types. It is announced, and its bytes are not shown | Pascal, Go |
| `received`, `returned` | Parameters and results of functions with another convention than C | Go |
| `named` | The first parameters of a function, when only its name tells them | Pascal |
| `joined`, `groups`, and `text` and `list` in `types` | Which parameters and results are the parts of one text or one list: they get one name. With only `text`, they are found from the code | Go, Rust |
| `types` | Structures, functions and variables that the program describes | Go, Rust |
| `short`, `receives` and `frees` in `types` | Structures of the library that have a short name and are worth following from one function to the next, what these functions receive, and which ones give memory back | Rust |
| `origins` | The file and the line of a function | Go, Rust |

The other methods answer questions while the program is read:

| Method | Question | In the example |
| --- | --- | --- |
| `readable` | What is the name for C, and the name as the author wrote it, behind this symbol? | `shop_total`, and `shop.total(titems): longint` |
| `owner` | Which class, or type with methods, has this function? The window lists it there | `shop.TCounter` for `shop.TCounter.next` |
| `find_functions` | Does the start of the program lead to functions that nothing else names? | Finds `main` without symbols |
| `is_invisible` | Did the compiler add this call, with nothing in the source? | `FPC_IOCHECK`, after each `write` |
| `never_returns` | Does the program stop there? | `fpc_do_exit` |
| `is_runtime` | Is this function part of the runtime? | Names that start with `fpc_` |
| `introduction` | What should the reader know first? | Two lines at the top of `program.c` |
| `prototype`, `header` | How is this library function declared? | As in C |
| `named_values`, `named_address` | Which values of these parameters and results have a name, and which addresses are in fact one, such as `HKEY_LOCAL_MACHINE`? | As in C |
| `named_handle` | Which values of a handle have a name, such as `INVALID_HANDLE_VALUE`? | As in C |
| `told_by_first` | Which structure is this one in fact, from the value of its first field? | As in C: a `struct sockaddr` of the kind `AF_INET` is a `struct sockaddr_in` |
| `list_calls` | How to call the work on the lists of the library, which compilers copy into programs: make, add, extend and free | As in C, no name |
| `classes` | What does the program say about its classes: their names, what each one is based on, their virtual methods? | Reads the tables that objects start with, in `tables.rs` |
| `table_words`, `first_methods` | What comes before the methods in these tables, and which methods do all the classes have? | Twelve words, then `destroy` and twelve others |
| `declared_types` | Which class has this method, and what does it receive? | `void*` for the place of a text that is given back, then the parameters |
| `uses_type_libraries` | Do programs of this language take names from the type libraries of other files, such as `.ocx`? Those next to the program are then read, and are in `types` of the image | Not used. Only VB6 does |
| `exceptions`, `outline` | What does the program say about its errors, its windows? | Not used |

A method that replaces the answer of C often needs it too: `RUNTIME.iter().any(…) || CPack.is_runtime(name)`.

.NET programs are different, since they are not machine code. Their packs implement `ManagedPack`, and [`src/packs/csharp`](../src/packs/csharp) is the only one.

## Rules

1. **Say only what is sure.** A missing name is better than a wrong one. When a table has a header, check it; when a text has a length, check what comes after its end.
2. **Expect damaged files.** Addresses and sizes come from the file, and it may be hostile. Read with `read_uint` and `bytes_at`, which refuse what is outside, and add with `checked_add` or `saturating_add`. A size is not a reason to reserve memory.
3. **Never name the language outside the pack.** If the core lacks an idea, add the idea, such as "functions can return two numbers", and let any pack use it.
4. **The same file gives the same result.** Use `BTreeMap` rather than `HashMap` when the order can be seen.

When a pack crashes all the same, the program is shown as plain C, with a warning that names the pack. This protects the user, not the author of the pack: the tests call the pack directly, so they fail.

## Tests

[`tests/packs.rs`](../tests/packs.rs) checks every pack in the same way. Add a program in the language to `samples`: until then, the test fails on GitHub, whose Linux needs the compiler too (`.github/workflows`). It checks that:

- the manifest is complete, and written for this version of the contract;
- the pack claims neither a C program, nor an empty file, nor noise;
- the program of each language is recognised by its own pack, which is surer than all the others;
- every function of the program is written, with names that C accepts;
- two readings give the same C, to the letter.

Two more belong to each language: one that compares the C with the source, as [`tests/pascal.rs`](../tests/pascal.rs) does, and one in [`tests/damaged.rs`](../tests/damaged.rs) that reads hundreds of damaged programs. Aim the damage at the tables that the pack reads: anywhere else, it mostly tests the core.

```
cargo test --test packs --test pascal
BGH_FUZZ_ROUNDS=1000 cargo test --test damaged pascal
```

## Versions of the contract

The trait has a version, `CONTRACT`, which each manifest repeats. A new method with an answer by default changes the second number, and the packs stay as they are. The first number changes when a pack has to be modified.
