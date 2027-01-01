### How to read this C

| What you see | What it means |
| --- | --- |
| `sub_401000`, `v1`, `a1`, `array1` | The original name is lost. The first is a function at this address, then come a variable, a parameter and an array |
| `0 /* not set */` | The function receives something that its caller did not prepare, so it does not read it in this case |
| `0 /* unknown value */` | The value could not be found. It often does not matter, for example when it is a parameter that nobody reads |
| `// Incomplete: ...` | Something is missing in this function, and why |
| `// text made here: "..."` | The program decrypts or builds this text while it runs |
| `*(int *)(p + 8)` | Probably a member of a structure, 8 bytes after its start |
| `bgh_rol32` and others | Operations of the processor without a C operator. They are defined at the top of the part |
| `Circle_constructor(p)`, `Circle_destructor(p)`, `Circle_delete(p)` | Functions of a class of C++, which receive their object first. The last one also gives its memory back. The comment above a function has its full name |
| `Circle_method_2`, `Circle_methods` | The virtual method at position 2 of the class, whose name is lost, and the table of all of them |
| `shape->methods->method_2(shape)` | A virtual call: the function depends on the class of the object. `struct Shape_table` lists the methods, and the `Classes` tab tells which classes replace them |
| `this->field_12` | A field of the object of the method, 12 bytes after its start. Fields of the base classes come first, in the same structure |
| `struct std_string text1` | A text of the C++ library, on the stack of the function. `text1.text` is its characters and `text1.length` their number. `stream` is a file or a text being written |
| `std_operator_shift_left(&std_cout, "total ")` | `std::cout << "total "`. `program.h` has the full name of each function of the library |
| `try { … } catch (struct Problem *ptr1) { … }` | What C++ does when something is thrown inside the `try`. `ptr1` is the address of what was thrown, and `catch (...)` takes everything. C has no exceptions: `program.h` only lets a compiler accept these words |
| `throw std_runtime_error("bad size");`, `throw;` | Leaves the function for the nearest `catch` that takes this type. Without anything, it throws again what the `catch` received |
| `main_total(items, 2, 2, &result2, &result3)` | A Go function with several results: the first one is returned, and the others are written at the addresses that come last. `NULL` stands for a result that nobody uses. A text is an address and a length, and a slice an address, a length and a capacity |
| `runtime_makemap_small()`, `runtime_chansend1(c, &v)` | What Go does behind `make(map…)`, `c <- v`, `go` and `defer`. `runtime` is its own library |
| `shape->Area(value)` | A Go method called through an interface. An interface is two values: the table of the methods, and the value they work on. `ptr_main_Square_as_main_Shape` is the table of `*main.Square` for `main.Shape` |
| `type_main_Square` | The description of a Go type, which the program gives to the functions that make a value of this type |
| `outer->X0` | A variable that a Go function without a name, or started with `go` or `defer`, uses from the function around it |
| `shop_Square_area(this)` | A Rust function: the crate, the type and its method. The comment above has the full name, `<shop::Square as shop::Shape>::area`. `drop_Vec_Item` gives back what a `Vec<Item>` holds |
| `shop_1b4a0`, `// shop.rs, around line 88.` | A Rust function in a program without names: the file, the address, and the first line where an error can stop the program |
| `core_panicking_panic_bounds_check(a1, 3, at_shop_88)` | Rust stops the program, here because `a1` is not a position in a list of 3. `at_shop_88` is the place in the source: `shop.rs`, line 88 |
| `find(list, count, &result2)` in Rust | A function with two results. An `Option` is often one that says if there is something, and the thing in `result2` |
| `std_io_stdio__print("total {}\n", &local1)` | `println!("total {n}")`. The addresses of the values come after the text. Programs made before Rust 1.93 have a table instead |
| `f->methods->write_str(f->out, "draws", 5)` | What `write!(f, "draws")` does in Rust. `f` is the `Formatter`: where the text goes, and the methods for it |
| `ptr1->method2(value)`, `struct shop_Shape_methods` | A method of a Rust trait, called through a table. With names, the table is `shop_Square_as_shop_Shape` for `Square` as a `Shape`. `drop`, `size` and `alignment` come before the methods. Without names, `trait_methods` is any trait, and `method2` the second method |
| `write_all(out, "done")`, `str name` | A text of Rust is one value: `name.text` is its address and `name.length` its length. `text(p, n)` makes one from both. A slice of bytes looks the same |
| `((trait_methods *)a2)->method1(a1)` | A method of a trait whose name is not known: `a1` is the object, and `a2` the table of its methods |
| `bgh_trap()` | The program stops there at once. Compilers write it where the code can never go |
| `rust_main` | The `main` of the author in a Rust program without names. The `main` of C only starts the library |
| `*(int *)a1 == 0x6b6f6f62 /* "book" */` | A text compared as a number, 2, 4 or 8 letters at once. The comment has the letters |
| `bgh_signs(low, high)` | One bit for each of 16 bytes, set when the byte is negative. Tables such as `HashMap` look at 16 places at once this way |
| `shop_TCounter_next(ptr1, 2)`, `// shop.TCounter.next(longint): longint` | A Pascal function: the program or the unit, the class and the method. The program only has capitals, so names are in small letters, except those of classes |
| `zoo_TDog_create((struct zoo_TDog *)zoo_TDog_class, 1, "Rex", 3)` | A new object in Pascal, `TDog.create('Rex', 3)`: the constructor receives the class in place of the object, and 1 to ask for its memory |
| `fpc_write_text_shortstr(0, v1, "total ")` | A part of `write('total ', …)` in Pascal. `fpc_` starts the functions of its runtime |
| `goto` | A jump that no loop or test expresses. It may be a `break` out of several loops, or shared cleaning at the end |

Types are deductions. A `long` can be a pointer, and an `int` can be a yes or no.
