//! The `try`, `catch` and `throw` of C++ programs, compared with their source.

mod common;

use common::{compile, compile_visual, installed, makes_visual, scratch};
use std::path::{Path, PathBuf};
use std::process::Command;

fn source(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/exceptions").join(name)
}

/// The C source of a program. It must be correct C, even with these words.
fn decompiled(file: &Path, flags: &[&str]) -> String {
    let out = file.with_extension("src");
    let done = Command::new(env!("CARGO_BIN_EXE_bgh")).args(["decompile", "--out"]).arg(&out).arg(file).output().unwrap();
    assert!(done.status.success(), "{}: {}", file.display(), String::from_utf8_lossy(&done.stderr));
    // The start-up code of MinGW calls functions of Windows: see docs/missing.md.
    let mingw = file.display().to_string().contains("mingw32") || cfg!(windows);
    if let Some(c) = common::compiler().filter(|_| !mingw) {
        compile(c, &[&["-std=gnu17", "-w", "-c"], flags].concat(), &out.join("program.c"), &out.join("program.o")).unwrap();
    }
    std::fs::read_to_string(out.join("program.c")).unwrap()
}

/// The texts are there, one after the other.
fn in_order(file: &Path, part: &str, texts: &[&str]) {
    let mut rest = part;
    for text in texts {
        let Some(at) = rest.find(text) else { panic!("{}: `{text}` is not where it should be in\n{part}", file.display()) };
        rest = &rest[at + text.len()..];
    }
}

/// The code of a function, from a text that it has.
fn body<'a>(source: &'a str, has: &str) -> &'a str {
    source.split("\n}\n").find(|f| f.contains(has)).unwrap_or_else(|| panic!("no function with {has} in\n{source}"))
}

/// Compilers in the way of GCC, with the options for each processor.
fn compilers() -> Vec<(&'static str, &'static [&'static str])> {
    if cfg!(windows) {
        return if installed("g++") { vec![("g++", &[])] } else { Vec::new() };
    }
    let mut out: Vec<(&str, &[&str])> = vec![("g++", &[]), ("clang++", &[]), ("aarch64-linux-gnu-g++", &[]), ("x86_64-w64-mingw32-g++", &[]), ("i686-w64-mingw32-g++", &[])];
    out.retain(|c| installed(c.0));
    if installed("g++") && makes_x86() {
        out.push(("g++", &["-m32"]));
    }
    out
}

/// Whether the library of C++ is there for x86.
fn makes_x86() -> bool {
    let dir = scratch("exceptions-x86");
    let file = dir.join("empty.cpp");
    std::fs::write(&file, "#include <string>\nint main() { return 0; }").unwrap();
    compile("g++", &["-m32"], &file, &dir.join("empty")).is_ok()
}

/// Nothing remains of the functions of the compiler, nor of the parts that only
/// exceptions reach.
fn is_clean(file: &Path, code: &str) {
    for name in ["__cxa_begin_catch", "__cxa_end_catch", "__cxa_rethrow", "_Unwind_Resume", "__cxa_throw(", "_CxxThrowException", ".cold"] {
        let own = code.split("\n}\n").find(|f| f.contains(name) && !f.contains("std_terminate()"));
        assert!(own.is_none(), "{}: {name} in\n{}", file.display(), own.unwrap());
    }
}

#[test]
fn each_catch_has_its_type_and_its_code() {
    let dir = scratch("exceptions");
    for ((compiler, flags), optimise) in compilers().into_iter().flat_map(|c| [(c, "-O0"), (c, "-O2")]) {
        let file = dir.join(format!("{compiler}{}{optimise}.exe", flags.concat()));
        compile(compiler, &[&["-std=c++17", optimise], flags].concat(), &source("errors.cpp"), &file).unwrap();
        let code = decompiled(&file, if compiler.starts_with("aarch64") { &[] } else { flags });
        // Programs made with MinGW have its library inside.
        let own: Vec<&str> = ["check(int)", "several(int)", "stages(int)", "nested(int)", "turns(int)", "until(int)"].iter().map(|n| body(&code, &format!("// {n}\n"))).collect();
        is_clean(&file, &own.join("\n}\n"));
        let has = |i: usize, texts: &[&str]| in_order(&file, own[i], texts);
        has(0, &["throw std_runtime_error(\"bad size\");", "throw 42;", "throw ", "throw \"a text\";"]);
        has(1, &[
            "    try {\n        check(a1);\n",
            "    } catch (struct std_exception *",
            "std_exception_what(",
            "return 1;\n    } catch (int *",
            "return 2;\n    } catch (struct Problem *",
            "->methods->text(",
            "return 3;\n    } catch (...) {\n        puts(\"something else\");\n        return 4;\n    }\n",
        ]);
        // What a variable is worth when each call throws.
        has(2, &["= 0;\n    try {\n        check(0);\n", "= 1;\n        check(a1);\n", "= 2;\n        check(a1 - 1);\n    } catch (...) {\n"]);
        // Clang writes the inside `catch` first, and GCC can call its own twice.
        has(3, &["try {", "check(a1);", "catch (int *", "throw;", "catch (int *"]);
        has(4, &["{\n", "try {\n", "check(", "} catch (...) {\n", "++;\n"]);
        // The whole loop is protected, not each of its turns.
        has(5, &["try {\n", "check(", "} catch (struct std_runtime_error *"]);
        assert_eq!(own[5].matches("check(").count(), 1, "{}: {}", file.display(), own[5]);
    }
}

/// Without any symbol, the types of what is caught still have their names.
#[test]
fn programs_without_symbols_have_their_catches() {
    let dir = scratch("exceptions-stripped");
    for (compiler, flags) in compilers().into_iter().filter(|c| !c.0.contains("mingw") && !cfg!(windows)) {
        let file = dir.join(format!("{compiler}{}", flags.concat()));
        compile(compiler, &[&["-std=c++17", "-O2", "-s"], flags].concat(), &source("errors.cpp"), &file).unwrap();
        let code = decompiled(&file, if compiler.starts_with("aarch64") { &[] } else { flags });
        is_clean(&file, &code);
        in_order(&file, body(&code, "\"something else\""), &["try {\n", "catch (struct std_exception *", "catch (int *", "catch (struct Problem *", "catch (...)"]);
        in_order(&file, body(&code, "\"no room\""), &["try {\n", "operator_new_array(", "catch (struct std_bad_alloc *) {\n        puts(\"no room\");\n"]);
    }
}

/// Each `catch` of Visual C++ is a function: its code comes back in the one
/// around it, with the same variables.
#[test]
fn the_catches_of_visual_c_are_in_their_function() {
    if !makes_visual() {
        return;
    }
    let dir = scratch("exceptions-visual");
    for processor in [["x86_64", "i386:x86-64"], ["i686", "i386"], ["aarch64", "arm64"]] {
        let x86 = processor[0] == "i686";
        if x86 && !common::compiler().is_some_and(common::makes_x86) {
            continue;
        }
        for optimise in ["-O0", "-O2"] {
            let file = dir.join(format!("{}{optimise}.exe", processor[0]));
            compile_visual(processor, &["-fexceptions", "-fcxx-exceptions", optimise], &source("visual.cpp"), &file).unwrap();
            let code = decompiled(&file, if x86 { &["-m32"] } else { &[] });
            is_clean(&file, &code);
            assert!(!code.contains("CxxFrameHandler") && !code.contains("NtCurrentTeb"), "{}:\n{code}", file.display());
            assert!(!code.contains("unknown value"), "{}:\n{code}", file.display());
            in_order(&file, body(&code, "\"checked %d\\n\""), &["throw 42;", "throw ", "throw \"a text\";"]);
            in_order(&file, body(&code, "\"something else\""), &[
                "    try {\n",
                "    } catch (int *",
                "return 2;\n    } catch (struct Problem *",
                if x86 { "->field_4;" } else { "->field_8;" },
                "->methods->method_1(",
                "return 3;\n    } catch (...) {\n        puts(\"something else\");\n        return 4;\n    }\n    return 0;",
            ]);
            in_order(&file, body(&code, "\"inside: %d\\n\""), &["\"outer\"", "try {\n        try {\n", "catch (int *", "\"inside: %d\\n\"", "throw;\n        }\n", "catch (...) {\n        puts(\"outside\");\n", " = 1;\n"]);
            // The loop goes on after the `catch`.
            in_order(&file, body(&code, "        } catch (...) {\n            v"), &["{\n        try {\n", "        } catch (...) {\n            v", "++;\n        }\n"]);
        }
    }
}

/// The compiler of Microsoft for x86 leaves the code of each `catch` inside the
/// function, and changes only one byte of the state.
#[test]
fn functions_that_register_themselves_have_their_catches() {
    if !makes_visual() {
        return;
    }
    let file = scratch("exceptions-registered").join("registered.exe");
    compile_visual(["i686", "i386"], &[], &source("registered.s"), &file).unwrap();
    let code = decompiled(&file, &["-m32"]);
    is_clean(&file, &code);
    for hidden in ["CxxFrameHandler", "NtCurrentTeb", "not set"] {
        assert!(!code.contains(hidden), "{hidden} in\n{code}");
    }
    in_order(&file, body(&code, "\"checked %d\\n\""), &["(int a1)\n", "throw 42;"]);
    in_order(&file, body(&code, "\"something else\""), &["(int a1)\n", "    try {\n", "(a1);\n    } catch (int *", "\"number: %d\\n\"", "return 2;\n    } catch (...) {\n", "return 4;\n    }\n    return 0;"]);
    in_order(&file, body(&code, "        } catch (...) {\n            v"), &["(int a1)\n", "    for (i = 0; i < a1; i++) {\n        try {\n", "(i);\n        } catch (...) {\n", "++;\n        }\n    }\n    return v"]);
}

/// What to do for each call is a list that a damaged file can lead back to
/// itself, wherever it is.
#[test]
fn lists_without_end_are_left() {
    let compiler = if installed("g++") { "g++" } else { return };
    let file = scratch("exceptions-endless").join("errors.exe");
    compile(compiler, &["-std=c++17", "-O1"], &source("errors.cpp"), &file).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    let read = |bytes: &[u8]| {
        let image = bgh::image::Image::load(bytes).unwrap();
        bgh::packs::select(&image).0.exceptions(&image).regions.len()
    };
    let image = bgh::image::Image::load(&bytes).unwrap();
    // The first table of a program is enough: MinGW has its library after it.
    let first = image.protected.iter().map(|p| p.data).min().unwrap();
    let start = &image.bytes_at(first)[..64];
    let at = bytes.windows(64).position(|w| w == start).unwrap();
    assert!(read(&bytes) > 0);
    for i in at..at + 200 {
        let mut damaged = bytes.clone();
        // Cleans, then goes one byte back from its second number: to itself.
        damaged[i..i + 2].copy_from_slice(&[0, 0x7f]);
        read(&damaged);
    }
}
