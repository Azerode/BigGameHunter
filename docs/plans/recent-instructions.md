# Instructions of recent x64 processors

## The problem

The application reads the instructions that every x64 processor has, up to SSE2, and SSE3. Those that came after were shown as comments, and what they calculate was lost:

```c
/* 0x1a2b: avx */
```

Three kinds of programs have them: those that look at the processor and choose the fastest version of a function (Rust programs, the C library, codecs), those compiled for a processor of less than about ten years (`-march=x86-64-v3`, `/arch:AVX2`), and those that encrypt, with the instructions for AES and SHA.

## What there is to read

| Group | What it does |
| --- | --- |
| SSSE3, SSE4 | moves the bytes of a register, widens numbers, chooses between two values, rounds |
| AVX, AVX2 | the same operations as SSE, on 32 bytes, and with the result in another register than the two values |
| FMA | `a * b + c`, rounded once |
| BMI1, BMI2, `lzcnt`, `movbe` | ordinary numbers: shifts that leave the flags alone, lowest bit, count of zeros |
| AES, SHA, `pclmulqdq`, `crc32` | one step of a known calculation |
| `cpuid`, `xgetbv`, `rdtsc` | asks the processor something |

AVX-512 stays out: it has 32 registers of 64 bytes and a mask on every operation, and compilers only use it when they are asked to.

## The plan

1. **Decoding.** An AVX instruction is written with the name and the operands of the SSE one it comes from, plus a mark: 16 or 32 bytes, and whether it has a third operand. The 32-byte registers are two of 16: the upper half of `ymm3` is the vector register 19, which x64 does not use without AVX-512.
2. **Translation.** Nearly all the operations on 32 bytes are the same operation done twice, on each half. So one AVX instruction becomes one or two SSE ones, after a copy of the first value to the result. Those that cross from one half to the other are translated on their own.
3. **Calculations without a C operator.** A new kind of call, that only depends on its arguments: `bgh_shuffle(…)`, `bgh_crc32(…)`, `fma(…)`. It can be moved, or removed when nothing uses it, like an addition. The C that the application writes contains these functions, so that it still compiles.
4. **Checks.** One test program for each group, that calls each instruction and prints the result, decompiled, compiled again and compared; then the test programs there already, compiled for a processor with AVX2; then Lua, zlib and the Rust programs, to count what is left.
5. **Calls to the system.** Programs without the C library ask Linux directly, with `syscall`, `int 0x80` or `svc 0`. They become `bgh_syscall(SYS_write, 1, a1, v1)`, with the name and the number of values of each call.

## Results

About 200 instructions are read and translated. Compared with `objdump` on the C library, OpenSSL, `ripgrep` and `typos`, none has a wrong name or length.

Functions marked as incomplete:

| Program | Before | After |
| --- | --- | --- |
| Lua, GCC `-O2` for AVX2 | 141 | 0 |
| Lua, GCC `-O3` for AVX2 | 158 | 0 |
| Lua, Clang `-O3` for AVX2 | 124 | 1 |
| zlib, GCC for AVX2 | 42 | 0 |
| zlib, Clang for AVX2 | 39 | 0 |
| `ripgrep` | 49 | 11 |
| `typos` | 67 | 34 |
| `just` | 158 | 44 |

The test programs for each group, built by GCC and Clang at four levels, print the same thing once decompiled and compiled again. Programs built for ordinary processors give the same text as before, in the same time.

The test programs compiled for AVX2 showed two faults that were not about these instructions: the second of two floating-point results was lost, and an array that a loop reads from an address below the whole frame was cut into several.

What is left is in [what is missing](../missing.md): AVX-512, the reads and writes that a mask or a list of indexes chooses, and the instructions that compare texts.
