# Phase 7: Rust and Go

Phase 7 of the [roadmap](../specification.md#roadmap). Its exit test: both packs ship without a change to the core.

## Starting point

Go and Rust programs are already shown as C, but as if a C compiler had made them. This hides most of what the author wrote:

- **Go** has its own way to call functions: nine registers in another order, no register that a call keeps, and several results at once. Read as C, the parameters are wrong, and 1,111 of the 1,817 functions of a small program are incomplete.
- **Texts** have no zero at the end in either language. Their length is a separate number, and the linker puts them one after the other. One text of a Go program appears as several pages.
- **Names** are there but not used. A Go program keeps the name, the file and the parameters of every function, even without symbols. Rust encodes its names, and keeps the source files and lines of the errors.
- **The library is inside the program.** The author's five functions are lost among thousands.

## Parts, in order

Each part is one pull request, with its own plan below, written before the work starts.

| Part | What it brings |
| --- | --- |
| 1. Go: functions | Recognises Go. Names, files, parameters and results of the functions, texts, and only the author's code instead of the whole library |
| 2. Go: types | Structures, texts, slices and interfaces by name, methods, maps, channels, `go` and `defer` |
| 3. Rust: functions | Recognises Rust. Readable names, crates and files, texts, errors that stop the program, and only the author's code |
| 4. Rust: types | Slices and texts as one value, trait objects and their methods, enumerations such as `Option` and `Result` |
| 5. Guide | How to write a pack, with a small one as an example, and a test that the packs follow the contract |

## Choices for the whole phase

- **Shown as C.** As the specification says. A name keeps its package: `main.total` becomes `main_total`, and the full name is in the comment above.
- **The core learns ideas, not languages.** The exit test asks for no change to the core. Two things that C never does are missing there: calling conventions other than those of the systems, and several results. They are added once, in a form that any pack can fill in. After part 1, the other parts should only add files to `src/packs`, and each exception is written in the results of its part.
- **The author's code first.** The runtime and the standard library are inside every program. Their functions are named and called by name, but their code is not written, as for the libraries that are already recognised.
- **What the program says, first.** The tables of Go come before any guess.

## Part 1 in detail: Go functions

### Goal

```go
func total(items []Item) (int, error)
```

```c
// before
int64_t sub_49cca0(void)

// after
// main.total
// ./shop.go, line 29.
int64_t main_total(int64_t *a1, int64_t a2, int64_t a3, int64_t *result2, int64_t *result3)
```

### Steps

1. **Recognise Go.** The function table (`pclntab`) starts with a known number, followed by a header that can be checked. It is found in any section, since Windows files have no section for it. The build information gives the version of Go and the module.
2. **Function table.** The formats of Go 1.2, 1.16, 1.18 and 1.20, which all later versions use. Each function gets its limits, its name, its file and its first line.
3. **Convention.** A pack can describe its own: the registers of the parameters and of the results, those that always have the same value, and those that a call keeps. Go uses registers since 1.17 on x64 and 1.18 on ARM64. Before, and on x86, everything is on the stack.
4. **Several results.** The first one stays the result of the C function. The others are written at addresses that come last, as C authors do: `total(items, count, room, &error, &data)`. Go does not write down how many there are. Callers show it when they use them; otherwise it is an estimate, from what the function prepares only to return it.
5. **Parameters.** Go keeps the place and the size of each one, to show them when a program crashes. They are used when the code agrees.
6. **Stack.** Every function starts with a test that makes its stack larger, then starts again. The source has no trace of it, so the C has none either.
7. **Texts.** Their length is next to their address in the code and in the data. The text stops there.
8. **Library.** Packages of the standard library are known by their name. Those of other authors are kept, with their package in the name.
9. **Tests.** A program built for Linux and Windows, x64, ARM64 and x86, with and without symbols: names, parameters, results and texts must be those of the source. Damaged tables must never crash.

### Limits accepted in this part

- A text is still an address and a length, a slice an address and two numbers. Part 2 joins them.
- For ARM64, programs of Go before 1.18 pass everything on the stack, in their own way. Their arguments and results are not read.
- Names scrambled on purpose, for instance by `garble`, stay as they are.

### Results of part 1

- **Test program.** Built for Linux and Windows on x64, ARM64 and x86, with Go 1.21 to 1.25 and 1.27, and by hand with Go 1.13 and 1.16. Before 1.27, texts and descriptions of types share the same place, whose limit the program does not give: it is found by reading the descriptions. Without symbols, only the author's functions are written, none is incomplete, and the source goes from 8,454 lines to 257.
- **Real programs.** The author's code of `gofmt` is 98 functions, all complete. The one of the `go` command is 2,691 functions, 9 of them incomplete. Those of Go 1.21 and 1.24 are similar: 6 incomplete of 2,420, and 7 of 2,435.
- **Compared with the truth.** The same `go` command, with its symbols for debuggers, says what each function receives and returns. Without these symbols:

| `go` command, without symbols | Functions compared | Right |
| --- | --- | --- |
| Parameters | 1,764 | 1,764 |
| Number of results in registers | 1,838 | 1,387 (289 have too few, 162 too many) |

  With the symbols, 1,786 of the 1,838 are right, and parameters have the name and the type of the source: `main_total(struct main_Item *items, int64_t items_len, int64_t items_cap, …)`. The symbols leave out the results of some functions.
- **Results on the stack.** They were not planned, but x86 and old versions made no sense without them. They are read on x86, and on x64 before Go 1.17.
- **In the core.** Conventions that a pack describes, several results, routines called in the middle (`duffzero`, `duffcopy`), lengths of texts, and the limits of data. None names a language.
- **C and C++.** No function of the 15 real programs of phase 6 became incomplete.
- **Damaged files.** 900 damaged versions of three builds showed two faults, which are fixed: a function without results on the stack, and functions that overlap in a damaged table.

### Left for part 2

- Names of the types: the code gives the address of their description, which is shown as `g_55e6d0`.
- Results too large for the registers, such as arrays and structures of more than nine words. They are on the stack and not shown.
- Calls through an interface as `s->methods->Name(…)`. They are still addresses read from a table.

## Part 2 in detail: Go types

### Goal

```c
// before
int64_t main_describe(int64_t *a1, int64_t a2, int64_t *result2)
    v1 = ((int64_t (*)())a1[4])(a2);
    ptr1 = runtime_mallocgcTinySC2(8, &g_55e6d0, 1);

// after
int64_t main_describe(struct main_Shape_methods *a1, struct main_Square *a2, int64_t result2)
    str1 = a1->Name(a2, &v1);
    ptr1 = runtime_mallocgcTinySC2(8, type_main_Square, 1);
    ptr1->Side = 2.0;
```

### Steps

1. **Descriptions.** A Go program describes its types for itself, even without symbols: names, sizes, fields, methods. They are read for Go 1.13 to 1.27, on 32 and 64 bits. Each one becomes a C type, and its address gets a name such as `type_main_Square`.
2. **C forms.** A text is `{ text, length }`, a slice `{ array, length, capacity }`, an interface `{ methods, value }`. Maps and channels are named after what they hold, and their content is that of the library, so it is not shown.
3. **Methods.** The description of a method gives its parameters and its results exactly. They replace the estimates of part 1, for the method and for what it calls.
4. **Values made by the runtime.** `new`, `make`, `append` and maps receive the description of the type. What they return gets this type, and the fields their names.
5. **Interfaces.** Each pair of a type and an interface has a table of methods. It is named, for instance `ptr_main_Square_as_main_Shape`, and a call through it has the name of the method.
6. **Functions with variables.** What `go`, `defer` and functions without a name keep is a structure. The function receives it as `outer`, with the types of what it holds.
7. **Tests.** The program of part 1 with the types of its source, on every processor and with every version, and damaged programs.

### Limits accepted in this part

- A text is one value inside a structure, but still an address and a length when it is a parameter, a result or a variable. This is how the program handles it. Joining them would hide the cases where the code uses only one of them.
- `go` and `defer` are still calls to `runtime_newproc` and functions kept in an array. The compiler spreads `defer` over the whole function, and the C would be further from the program, not closer.
- A type that only a function uses, and that is never made nor put in an interface, has no description: the linker leaves it out.

### Results of part 2

- **Test program.** Structures, methods, interfaces, maps, channels and kept variables have the names of the source on x64, ARM64 and x86, with Go 1.21 to 1.25 and 1.27, and by hand with Go 1.13 and 1.16.
- **`go` command, without symbols.** 5 functions of 2,691 are incomplete, 9 before. The number of results is right for 1,607 functions of 1,812, or 89 %, against 75 % before. Of the others, 107 have too few and 98 too many. Parameters are all still right.
- **In the core.** Types that a program describes, functions that make a value of a type given to them, and tables of functions whose results are known. None names a language.
- **C and C++.** No function became incomplete in 19 real programs.
- **Damaged files.** 950 damaged programs, without a crash.

## Part 3 in detail: Rust functions

### Goal

```rust
pub fn find(names: &[String], wanted: &str) -> Option<usize>
```

```c
// before
int64_t _ZN4shop5store4find17h73dbd2ca009bd5fcE(int64_t *a1, int64_t a2)

// after
// shop::store::find
int shop_store_find(int64_t *a1, int64_t *a2, int64_t *result2)
```

### Steps

1. **Recognise Rust.** The errors of the library keep the path of its source, `/rustc/` and the number of the version. Names and functions of the runtime confirm it.
2. **Names.** Both forms are read: the older one, and the one that newer versions use, which has the types. The short name keeps the crate, the type and the function. The full one is in the comment above.
3. **Places.** Each error that can stop the program has a file, a line and a column, even without symbols. They name the functions that have no name, and tell whose code it is: the library, another crate, or the author.
4. **Texts.** As for Go, the length is next to the address. What `println!` and `format!` write is kept in a short form, which is turned back into the text of the author.
5. **Two results.** Rust returns two values in two registers. The second one becomes a parameter at the end, as for Go.
6. **Library.** With names, the crate decides. Without them, the linker puts the library after the author's code, and the library never calls the author by an address: the limit is where the fewest calls go back.
7. **Calls through a table.** Rust calls its library through the table of addresses of the program. These calls become direct.
8. **Tests.** A program built for Linux and Windows, x64, ARM64 and x86, with and without names, with several versions of Rust, and damaged programs.

### Limits accepted in this part

- Texts, slices and lists are still numbers. Part 4 joins them.
- The generic functions of the library are compiled again for each program, next to the author's code. Without names, those that contain no error of their own cannot be told apart.

### Results of part 3

- **Test program.** With its names, the C has the author's 12 functions, instead of 632, and 623 lines instead of 66,469. Without names there are 53 functions on x64 and 71 on ARM64, because of the generic functions. It was read with Rust 1.70, 1.80, 1.95, 1.97 and 1.101. Version 1.101 gives its library other paths, so newer versions may need a look.
- **Whose code it is.** Two real programs were read with their names, then without them:

| Program | Functions of the author | Kept without names | Functions of the library still written |
| --- | --- | --- | --- |
| `ripgrep` | 3,577 | 3,575 | 2,669 |
| `just` | 2,236 | 2,175 | 1,970 |

- **Complete functions.** Of `ripgrep`, 228 of 3,577 are incomplete. Of `typos` for Windows, 189 of 3,052, where 407 of 2,819 were at first. What remains is mostly AVX instructions, and values that the code leaves out on purpose.
- **Found on the way.** Programs that stop at the first error (`panic=abort`) leave small functions out of the table that lists them. They are found by their address in the code and in the data.
- **In the core.** A second result in the registers of the system, texts kept in another form, calls through the table of addresses, and calls that never return: what comes after them is no longer inside an `else`. The last one helps every language. None names a language.
- **C, C++ and Go.** No function became incomplete in 15 real programs, and the `go` command has the same results as before.
- **Damaged files.** 900 damaged versions of three builds, without a crash.

## Part 4 in detail: Rust types

### Goal

```rust
match self {
    Order::Stop => f.write_str("the end"),
    Order::Move(x, y) => write!(f, "moves by {x} and {y}"),
    _ => write!(f, "draws"),
}
```

```c
// before
    if (v2 == 5) {
        core_fmt_Formatter_write_str(a2);
        return;
    }
    if (v2 != 0) {
        func1 = (void *)*(int64_t *)(a2[1] + 24);
        ((int64_t (*)())func1)(*a2, "draws", (int64_t)5);
        return;
    }
    array1[0] = &local1;
    array1[1] = (void *)i32_fmt_165e0;
    array1[2] = &local2;
    array1[3] = (void *)i32_fmt_165e0;
    core_fmt_write(*a2, a2[1], "\tmoves ", array1);

// after
    if (v2 == 5)
        return (bool)core_fmt_Formatter_write_str(f, "the end", 7);
    if (v2 != 0)
        return (bool)f->methods->write_str(f->out, "draws", (int64_t)5);
    return (bool)core_fmt_write(f->out, f->methods, "moves by {} and {}", &local1, &local2);
```

### Steps

1. **Formatted texts.** `println!`, `format!` and `write!` build a table on the stack: the address of each value, and the function that writes it. The values go to the call itself, and the table disappears.
2. **Traits.** The value behind a `dyn Trait` comes with a table: what destroys the value, its size, its alignment, then the methods. The tables are found in the data. With symbols, they and their methods have the names of the source.
3. **The library's own traits.** Every program has `Display` and `Debug`. Their methods receive a `Formatter`, whose fields are found from the code, since they move from one version to another.
4. **`match`.** The compiler knows all the cases of an enumeration, so it leaves out the check that C has before a table of jumps. The table then has no length: it ends where something else starts.
5. **Texts compared as numbers.** A `match` on a text compares 4, 8 or 16 letters at once. The letters are shown in a comment, and comparisons of 16 bytes become two numbers.
6. **Tests.** A second program with a trait, an enumeration and a `match` on texts, on every processor, with and without symbols, and damaged.

### Limits accepted in this part

- `String`, `Vec`, `Option`, `Result` and the types of the author have no structures of their own. The compiler chooses the order of the fields for each type, and the program does not keep it. Slices and texts therefore stay an address and a length, which the first table of this plan wanted to join.
- The case of an enumeration is a number, or a value that the content cannot have, such as `INT64_MIN` for the first letter count of a `String`. The names of the cases are lost.

### Results of part 4

- **Lost code found again.** Without the check that C has, a table of jumps was not understood, and everything behind it was missing. The report did not always say so.

| Program, with its names | Functions at least twice as long as before | Lines they gained | Incomplete functions, before and now |
| --- | --- | --- | --- |
| `ripgrep` | 90 of 3,577 | 30,347 | 228, 250 |
| `typos` | 114 of 1,736 | 66,312 | 220, 254 |
| `just` | 109 of 2,236 | 48,899 | 380, 388 |

- **Why more are incomplete.** Of the 34 that became incomplete in `ripgrep`, 18 were almost empty before: their code is now there, with a few values that are not known. Most of the others have one unknown value. 12 became complete.
- **Methods.** Calls to an address without a name went from 1,367 to 691 in `ripgrep`, from 1,877 to 1,271 in `typos`, and from 2,826 to 1,216 in `just`.
- **Lengths of texts.** In `typos`, 15 texts do not have the length that the call gives, of about 2,700. They were 109 while this part was being written.
- **Test programs.** Read with Rust 1.70, 1.80, 1.95, 1.97 and 1.101.
- **In the core.** Values of formatted texts, tables of methods recognised by their use, tables of jumps without a check, comparisons of 16 bytes, functions called through a register that always holds the same address, and calls through an address that give a number with a fraction. None names a language.
- **C, C++ and Go.** No function became incomplete in 15 real programs, and a few became complete: 12 of 570 in Qt's `assistant.exe`, 3 of 395 in `Qt6Core.dll`. The `go` command has the same results as before.
- **Damaged files.** 600 damaged versions of five builds, without a crash. 20,000 damaged C++ programs showed one fault, older than this part: a table of frames that goes on past the file took 16 seconds, and now takes no time.
- **Symbols that only have names and lines.** Programs made with the Microsoft tools have such a PDB for the library of Rust. It no longer says that its functions receive nothing.

## Part 5 in detail: pack guide

### Goal

Somebody who knows a language can add it by reading one page and one example, and a test tells what they forgot.

```c
// Free Pascal, before
    v1 = P_SHOP_____TOTAL_TITEMS__LONGINT(4391216);
    fpc_write_text_shortstr(0, v2, 4345944);

// after
    v6 = shop_total(shop_items);
    fpc_write_text_shortstr(0, v5, "total ");
```

### Steps

1. **Answers by default.** Twelve methods of `LanguagePack` had no answer by default, and each pack repeated "as in C". Now only the manifest and the detection are required.
2. **An example.** Free Pascal: a real language, not in the list of the specification, whose programs are made on any Linux. Its compiler leaves its version, encodes the names, writes the length of the texts, and puts its library in each program. It is close enough to C to stay small.
3. **A pack that crashes.** The specification asks that the program continues as plain C. The user is told which pack failed.
4. **A test for all packs.** Manifests, detection of its own language before any other, names that C accepts, same result twice.
5. **The guide.** [`docs/packs.md`](../packs.md), from the first look at a program to the tests.

### Limits accepted in this part

- Free Pascal is an example: classes are not described, a list is an address, and texts that a function receives are addresses. Without symbols, its library is not told from the author's code.
- Delphi has other tables and other names. It is not recognised.
- Packs are still compiled into the application. Packs as files need a contract without Rust types, which is better written once several languages have tried this one.

### Results of part 5

- **The example.** A program of 75 lines gave 1,320 functions, almost all of the library. With its names, only the 7 of the author are left. Without them, 157 are, and `main` is found with its texts.
- **Shorter packs.** About 160 lines of the four packs that existed are gone.
- **A gap in the core.** Free Pascal showed that programs which the system always puts at the same address (`-no-pie`, the usual form on Linux until about 2017) lost their texts and variables on x64: `puts((char *)4202500)`. This was true of C too. The eight test programs, made in this form by GCC and Clang at three levels, now give the same results after a new compilation. None of the 48 did before.
- **Exit test of the phase.** Go and Rust needed new ideas in the core, listed in their parts, and no mention of a language. Free Pascal needed none: what changed in the core for it is the correction above.
- **Damaged files.** 1,000 damaged Pascal programs, without a crash.
