### How to read this C

| What you see | What it means |
| --- | --- |
| `sub_401000`, `v1`, `a1`, `array1` | The original name is lost. The first is a function at this address, then come a variable, a parameter and an array |
| `0 /* unknown value */` | The value could not be found. It often does not matter, for example when it is a parameter that nobody reads |
| `// Incomplete: ...` | Something is missing in this function, and why |
| `// text made here: "..."` | The program decrypts or builds this text while it runs |
| `*(int *)(p + 8)` | Probably a member of a structure, 8 bytes after its start |
| `bgh_rol32` and others | Operations of the processor without a C operator. They are defined at the top of the part |
| `Circle_constructor(p)`, `Circle_destructor(p)`, `Circle_delete(p)` | Functions of a class of C++, which receive their object first. The last one also gives its memory back. The comment above a function has its full name |
| `Circle_method_2`, `Circle_methods` | The virtual method at position 2 of the class, whose name is lost, and the table of all of them |
| `goto` | A jump that no loop or test expresses. It may be a `break` out of several loops, or shared cleaning at the end |

Types are deductions. A `long` can be a pointer, and an `int` can be a yes or no.
