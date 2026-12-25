### How to read this C#

Programs for .NET keep the names of their types, methods and fields, so most of what you read is what the author wrote. Comments and the names of local variables are lost, unless the program came with its symbols.

| What you see | What it means |
| --- | --- |
| `num`, `text2`, `flag` | A local variable without its name. It is named after its type |
| `throw null;` as a whole method | The method is needed to understand the others, but its code was not asked for |
| `// Not certain: ...` | Something may be missing in the method, and why |
| `goto` | A jump that no loop or test expresses |
| a type in several parts | Large types are cut between two members, and each part repeats their first line |
| names such as `a`, `b`, or that nobody can read | A tool probably hid the names of the program. Give better ones |

The program may come from another language of .NET, such as Visual Basic. The C# does the same.
