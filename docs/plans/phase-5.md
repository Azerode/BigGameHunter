# Phase 5: C# and VB6

Phase 5 of the [roadmap](../specification.md#roadmap). Its exit test: C# classes and methods, and VB6 event handlers, match the true source on the test set.

## Starting point

The application reads machine code. An ordinary C# program has almost none: it contains an intermediate code, and tables that describe its classes, methods and fields with their names. The application says that such a file is a .NET program, and stops there. A VB6 program is machine code, but its forms and the link between a button and its code are in structures that nothing reads yet.

## Parts, in order

Each part is one pull request, with its own plan below, written before the work starts.

| Part | What it brings |
| --- | --- |
| 1. C# programs | Classes, fields, properties and the code of every method, as C# that compiles again. In the commands and in the window |
| 2. C# as it was written | What the compiler rewrites comes back: `foreach`, `using`, lambdas, `yield`, `async`, initialisers. Names of the local variables from symbols |
| 3. Everything else for C# | Features, behaviours, triggers, export of one feature and bundle for an AI, for .NET programs. Programs published as a single file |
| 4. VB6 forms and events | Forms, controls, modules and classes, with the function that answers each event |
| 5. VB6 code | The functions of the VB6 runtime under clear names, texts, variants and objects |
| 6. Forms for the others | The `Forms` tab and the command `forms` for the windows of C# programs, and for the dialogs and menus of Windows programs |

## Choices for the whole phase

- **An engine of its own for .NET.** The intermediate code keeps the types, so going through the C decompiler would lose them. The two engines only share what they give to the commands and to the window.
- **Nothing to install.** The application reads the tables itself. A .NET compiler is only used by the tests.
- **Compile again as a test.** The C# does not have to compile for readers, but a program that compiles again and prints the same is the best proof that nothing was lost.

## Part 1 in detail: C# programs

### Steps

1. **Tables.** Types, methods, fields, properties, events, attributes and references to other libraries, for programs of .NET Framework, .NET Core and Mono. Everything is checked, since a damaged or hostile file can say anything.
2. **Intermediate code.** Every instruction, with its operands by name. `bgh disasm` shows it.
3. **Expressions.** The code uses a stack. Each value goes back to the place that uses it, only when this does not change the order of what the program does.
4. **Control flow.** `if`, `while`, `do`, `for`, `switch`, `try`, `catch`, `finally`, `&&`, `||` and `?:`. A `goto` remains where nothing else fits.
5. **C#.** Declarations with their attributes and constraints, conversions only where they are needed, texts, characters, enumerations by name.
6. **Commands and window.** `identify`, `functions`, `disasm`, `decompile`, and the window: C# on one side, intermediate code on the other.
7. **Tests.** Programs compiled by the two available compilers, optimised or not, decompiled, compiled again and compared. Damaged files. Libraries of .NET itself, to count what is not recovered.

### Limits accepted in this part

- Classes that the compiler adds for lambdas, `yield` and `async` appear as classes. Part 2 removes them.
- Names of local variables are made from their types.
- Libraries used by the program are not read. The names of the constants of .NET, Windows Forms and WPF are in the application; those of other libraries appear as numbers.
- Names and comments cannot be changed yet, and features are not searched. Part 3 brings them.

### Results of part 1

- **Same behaviour.** Four test programs, which cover control flow, numbers, classes and pointers, were built by the two compilers, optimised or not. Decompiled and compiled again, all of them print exactly the same, without any `goto`.
- **Size.** The 166 libraries of .NET 8, with 115,927 methods, take 5 seconds. None stops the application. 1,522 methods keep a `goto`, and 28 are not complete.
- **Real code.** Twelve of these libraries, about 12 MB of C#, were compiled again. Two give no error and the others 1 to 42, which [the list of what is missing](../missing.md) explains.
- **Constants by name.** The application knows 8,350 enumerations and names of .NET, Windows Forms and WPF, such as `StringComparison.OrdinalIgnoreCase`. They come from the public description of these libraries, with [`examples/dotnet_library.rs`](../../examples/dotnet_library.rs).
- **Damaged files.** 43,000 damaged programs gave a result or an error, never a crash.
- **Commands.** `calls` and `search` work too, which was not planned for this part.

## Part 2 in detail: C# as it was written

The compiler replaces the comfortable forms of the language by longer code, with classes of its own. This part finds them again. Every form follows the same rule: either all of it is recognised, or the long form of part 1 stays, which is always correct.

### Steps

1. **Closures and lambdas.** Variables that a lambda shares with its method are fields of a hidden class. They become variables again, and the lambda goes back where it is used. The same for functions declared inside a method.
2. **`yield` and `async`.** The compiler cuts such a method at each `yield` or `await`, and jumps back with a number. Its blocks are linked again before the search for loops and conditions, so that these come out as in any other method. A `finally` that was moved to a method of its own goes back too.
3. **Statements.** `foreach` over enumerators, arrays and spans, `using`, `lock`.
4. **Values.** Object and collection initialisers, `with`, texts such as `$"{a} to {b}"`, tuples, `out int n`, conversions that the language does by itself for delegates.
5. **Calls.** Extension methods are written after their object, without the types that the compiler can guess.
6. **Names.** Local variables take their name from the symbols (PDB, next to the program or inside it), and from the fields of the hidden classes, which keep them even without symbols.
7. **Tests.** `Modern.cs` and new programs for each form must compile again and print the same, with and without optimisation. The libraries of .NET are compiled again to compare the number of errors with part 1.

### Limits accepted in this part

- Programs built with Mono hide the same things under other names. Lambdas are recognised, `yield` and `async` may stay in the long form.
- `await` inside `catch` and `finally`, and methods that are both `async` and `yield`, stay in a longer form.
- Expression trees and queries written with `from` and `select` appear as calls.

### Results of part 2

- **Same behaviour.** Ten test programs, six more than in part 1, cover all these forms. Built with and without optimisation, and with their symbols, they print exactly the same once decompiled and compiled again, without any `goto`. None of the names or classes of the compiler is left in their C#.
- **Records and anonymous types** are found too, which was not planned.
- **Size.** The 166 libraries of .NET 8 become 110,644 methods instead of 115,927: the others were pieces, and are back in the method they came from. 866 keep a `goto` (1,522 before), and 9 are not complete (28 before).
- **Real code.** Of the twelve libraries compiled again, three give no error, six give 1 to 6, and the others 15, 28 and 74. Most of the 74 are spans in `async` methods, which need a more recent C#.
- **Names.** Checked on programs built for the test, and on three real libraries of 2012 to 2015 with their old PDB files, one of which lists its methods in another order.
- **Window.** The page of a method has the intermediate code of all its pieces, and the list only has the methods that people wrote. Programs where several methods share the same code were refused by the window since part 1. They open now.
- **Damaged files.** More than 80,000 damaged programs were tried. Three errors were found and fixed.

## Part 3 in detail: everything else for C#

Phases 3 and 4 only work on machine code. This part gives them to .NET programs, with the same commands and the same window.

### Steps

1. **One description for both engines.** The search for features only needs a few facts: the functions, the library calls with their constant arguments, the texts and tables with those that use them, and the numbers. Both engines give them in the same form, so the same rules serve twice. The code that the compiler took out of a method counts for this method.
2. **Rules for .NET.** The files `rules.txt` and `behaviours.txt` also name the classes of .NET, such as `System.IO.File`. Functions of Windows that a program calls through `DllImport` follow the rules that exist.
3. **Triggers.** Menus, buttons and other controls of Windows Forms, with their text, their place in the menu and their shortcut; events of WPF; addresses answered by a web program; public methods of a library.
4. **Export of one feature.** The chosen methods, with the methods, fields and types that they need, as C# that compiles. `--depth` stops earlier, and what is left out keeps its first line.
5. **Bundle for an AI.** The same folder as for C, cut between classes rather than between functions.
6. **Projects.** Names of types, methods, fields, properties, parameters and local variables, comments, and features. A method that replaces another one follows its name. In the window as well.
7. **Single files.** A program published as one file contains its libraries. The application opens the main one, lists the others, and can open them too. For a small native starter, it opens the `.dll` next to it.
8. **Words that were forgotten.** `dynamic` and `required`.
9. **Tests.** Programs for the test with forms, a web address and a published file; exported features compiled again; projects that change every kind of name; damaged files.

### Limits accepted in this part

- Texts that the code decrypts are only found in machine code.
- Texts of WPF windows are in a format of their own, which is not read: the control shows its event and its method.
- Types are not changed by a project: the program says them already.

### Results of part 3

- **Features.** The commands `features`, `behaviours` and `triggers` were tried on more than 150 libraries of .NET and on a real Windows Forms program, without a failure.
- **Export.** Eleven test programs, exported from their start with only what it needs, compile again and do the same. Of 48 methods taken from real libraries, 34 compile at once.
- **Projects.** Every name of the eleven programs was changed, with a comment on each. They compile again and do the same. A name that the language, a library or `dynamic` looks for is refused, with the reason.
- **Single files.** Tried on two published programs, one of them compressed, with 169 libraries inside. The C# is the same as from the `.dll`.
- **`dynamic` and `required`.** The code that the compiler adds around each operation disappears, also with `await`. In eight real libraries that use `dynamic`, none is left.
- **Damaged files.** All of this was added to the test on damaged programs. It found one error, now fixed.

## Part 4 in detail: VB6 forms and events

A program made with VB6 keeps tables about its own source: the list of its forms, modules and classes, the content of each form, and a table that gives, for each control, the function that answers each of its events. Without these tables, nothing calls these functions, so the application finds almost no code in such a program. This part reads them.

The format is not documented by its maker. It was studied on 25 real programs with 67 forms, most of them with their source, which says whether what is read is right.

### Steps

1. **A place for it in the core.** A language pack can describe the source of a program: its parts, its forms, and the functions that it knows, with their names. The core does not know which language it is, so that other packs can use the same place.
2. **Project.** Forms, modules, classes and controls made by the author, the functions of each one, and the public names. Where the program starts.
3. **Forms.** The controls, one inside the other, with their properties, and the menus with their shortcuts. Only the standard controls: for the others, their name, their type and their position.
4. **Events.** The place of a function in the table of a control says which event it answers. The number of parameters of the function confirms it. When the event is not known for sure, its number is shown instead of a guess.
5. **Commands and window.** `identify` recognises the language, `functions` and `decompile` have the right functions under names such as `Form1_Command1_Click`, `triggers` lists the menus and the controls with their text, and a new command `forms` shows the forms. In the window as well.
6. **P-Code.** VB6 can also keep the code in a form of its own instead of machine code. The project and the forms are read in the same way, and the application says clearly that the code itself is not read.
7. **Tests.** Programs made by the tests themselves, since VB6 cannot be installed here; damaged files; and, outside the repository, the comparison with the sources of the real programs.

### Limits accepted in this part

- The functions of the VB6 runtime keep their own names, and texts, variants and objects appear as memory. Part 5 is about them.
- Private functions that answer no event have no name in the program. Their name is made from the part that has them.
- Pictures are only announced, with their size.
- VB5, which is almost the same, is not tested.

### Results of part 4

- **Forms.** The 67 forms of the 25 programs are read, with 1,035 controls. For the 54 that have their source, the order of the controls and what contains them are the same, and so are all the 3,098 properties that can be compared.
- **Names of functions.** 770 agree with the sources and none is wrong. Two events of controls made by the project itself only have a number, and twelve members declared `Friend` have no name in the program.
- **Before and after.** In a small real program, the application found 2 functions, both without meaning. It now finds 114, most of them with the name of its form or its module, and 40 menus, buttons and other events that lead to their code.
- **P-Code.** One of the programs is compiled that way. Its forms are shown, with a warning about the code.
- **Damaged files.** 3,000 damaged programs made by the test, and 15,000 made from the real ones outside the repository: no crash, and 12 milliseconds at most to read the tables.

## Part 5 in detail: VB6 code

The functions have the right names since part 4, but their code is hard to read: every access to a control goes through a table of addresses, every text and object is freed by hand, and every call is followed by a test for errors. The source has none of this. One line such as `Picture1.SetFocus` takes eight lines of C.

### Steps

1. **Runtime.** The declaration of the functions of the VB6 runtime: their parameters, where they are passed, and a clear name for those that are only known by a number, such as `MsgBox`.
2. **Stack.** The function that reserves room on the stack for parameters, which loses the stack today and gives `0 /* unknown value */`.
3. **Exits.** VB6 functions end with a small piece of code reached by an address left on the stack. It belongs to the function, and is not a function of its own. The code that starts and ends every function, for errors, disappears.
4. **Objects.** The object behind each call: the form itself, one of its controls, another form, a class of the project, or an object of the runtime such as `App`. The tables of the project and the identifiers in the code say which one. A call through a table becomes `Me->Picture1->SetFocus()`, and a property reads as `Me->txtFile->Text`.
5. **What the compiler adds.** Freeing texts and objects, tests for errors after each call, and the creation of a form at its first use.
6. **Texts and variants.** Constant texts between quotes. A variant built only to be passed to a function appears as its value.
7. **Functions of Windows** declared with `Declare`: called under their name.
8. **Errors.** `On Error GoTo` shows the code that it leads to.
9. **Tests.** The small program made by the tests gets such code. Outside the repository, the calls and texts found are compared with the sources of the real programs.

### Choices

- **The result reads like C, but does not compile.** `Me->txtFile->Text = L"";` is what a reader wants, and C has no properties. It is only used for these programs.
- **The core knows objects, not VB6.** The pack gives the classes, their members, and what the functions of the runtime mean. Another language with objects can do the same.

### Results of part 5

- **Reading.** `Picture1.SetFocus` comes back as `Me->Picture1->SetFocus();`, `Caption = "Total: " & count` as one line, and `Select Case`, `For` and `If` as in the source. The largest program tried, a game, went from 8,900 lines to 3,300.
- **Compared with the sources.** Of the 1,086 texts of four letters or more that the procedures have in the source and that are in the compiled programs, 1,055 are in the code shown. This comparison found two errors, now fixed: a program whose first function was missing, with those that it calls, and `Select Case` with many values for the same code, which programs made with Visual Studio also have.
- **Complete.** Of 1,148 functions in 24 programs, 7 have a value that could not be determined. They say so. In 4 others, the place of the stack is lost after a call to an unknown library.
- **Names.** Two members of objects in three have their name. The others belong to controls and libraries of other makers, which the program only knows by their place.
- **Speed.** All these programs together take 15 seconds, on four processors.
- **Tests.** The program written by the tests has a method with all that the compiler adds, and it comes back line by line as its source.

## Part 6 in detail: forms for the others

The `Forms` tab and the command `forms` only know VB6. C# programs and ordinary Windows programs have windows too: this part shows them in the same way, with the function that answers each event.

### What each kind of program keeps

- **Windows programs in C or C++** describe their dialogs, menus and shortcuts as resources, apart from the code. Each control has a number, and the code that answers a number is found by the search for triggers, since phase 4.
- **Windows Forms** has no description at all: a method, usually `InitializeComponent`, makes each control and sets its properties one by one. The application already follows this method to find the events. Translated programs keep the texts in resources.
- **WPF** describes its windows in files of its own (BAML), a compact form of the XAML that the author wrote. The code only connects the events.

### Steps

1. **Dialogs and menus of Windows.** All the controls of a dialog, with their kind, number, text, position and style, and the menus as trees with their shortcuts. The function that answers each one comes from the triggers.
2. **Windows Forms.** The properties that the code sets, as they were written: texts, positions, sizes, colours, fonts, and named values such as `DockStyle.Fill`. The controls one inside the other.
3. **Resources of .NET.** The format that keeps texts and files inside a program. It gives the texts of translated forms, and contains the windows of WPF.
4. **WPF.** The tree of elements with their names, properties, bindings and events, close to the XAML.
5. **Commands and window.** `bgh forms`, the `Forms` tab, `forms.txt` in the source and in the bundle for an AI, and `search`. The triggers of WPF receive their texts.
6. **Tests.** Dialogs made by the compiler of resources, programs with Windows Forms and with a small window of WPF written by the test, damaged files, and real programs outside the repository.

### Choices

- **The same description for all.** The pages that exist for VB6 are used as they are, so the window, the export and the search need nothing new.
- **What is not known is left out.** A property whose value the code computes is not shown, rather than shown wrong.
- **Pictures are only announced**, as for VB6.

### Results of part 6

- **Dialogs and menus.** The program of the tests, in eight builds (x86 and x64, four levels of optimisation), always gives the same page: two dialogs and a menu of three levels, with the function of each control.
- **Windows Forms.** on the test runner NUnit, 35 windows and controls come back with what is inside, their properties, events and resources. Windows whose base is in another library of the same author are recognised by what they contain.
- **WPF.** All of the 487 files of windows and styles in 27 libraries were read, with 136,000 elements and 253,000 properties. No compiler of XAML works on the machine that runs the tests, so the test writes its own file. The pages were not compared with the original XAML.
- **Triggers.** The menus and buttons of WPF have their texts: `File > Open` instead of `items that call OnOpen`.
- **Damaged files.** Each byte of a WPF file was replaced by five other values, and the file cut at each place. Programs with such windows are part of the damaged programs that the tests try.
- **Not tried** on a real Windows computer, except by the automatic tests.
