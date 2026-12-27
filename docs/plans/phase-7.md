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
