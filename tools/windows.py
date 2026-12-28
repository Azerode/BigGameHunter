#!/usr/bin/env python3
"""Makes src/packs/c/windows.txt: the declarations of the functions of Windows.

Usage: tools/windows.py > src/packs/c/windows.txt

Reads the headers of MinGW-w64 with Clang, for x64 and x86. A function is kept
when src/decompile/stdcall.txt knows that a library of Windows has it, and when
both give the same size to its parameters. Types are written with the few names
that BigGameHunter knows: every handle is a HANDLE, and structures are `void *`.
Those of src/packs/c/library.txt, written by hand, are left out.
"""

import concurrent.futures
import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
INCLUDE = "/usr/x86_64-w64-mingw32/include"
TARGETS = ("x86_64-w64-mingw32", "i686-w64-mingw32")
FIRST = "#include <winsock2.h>\n#include <windows.h>\n"

# Other declarations, for Windows 95.
OLD = ("svrapi.h",)
# Included by `windows.h` only when nothing asked for the older ones.
NETWORK = ("winsock2.h",)

INTEGERS = {
    "char": "char", "signed char": "char", "unsigned char": "unsigned char", "bool": "unsigned char", "wchar_t": "wchar_t",
    "short": "short", "unsigned short": "unsigned short", "int": "int", "long": "int", "unsigned int": "DWORD",
    "unsigned long": "DWORD", "long long": "long long", "unsigned long long": "unsigned long long",
}


def clang(target, source, *options):
    command = ["clang", f"--target={target}", "-x", "c++", "-D_WIN32_WINNT=0x0A00", "-DWINVER=0x0A00", "-DPSAPI_VERSION=1", "-D__X86INTRIN_H", "-D__IMMINTRIN_H", "-ferror-limit=0", "-w", "-fsyntax-only", *options, "-"]
    process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    process.stdin.write(source)
    process.stdin.close()
    return process


KINDS = ("FunctionDecl", "TypedefDecl", "EnumDecl")


def declarations(target, source):
    """The functions, names of types and enumerations of the source: the file and
    the description of each. The whole description is hundreds of megabytes, so
    it is read line by line."""
    process = clang(target, source, "-Xclang", "-ast-dump=json")
    file, place, before, held, end = "", None, "", None, ""
    for line in process.stdout:
        text = line.strip()
        # A file is only given when it is not the one of the declaration before.
        if text.startswith('"file": ') and not before.startswith('"includedFrom"'):
            file = json.loads(text[8:].rstrip(","))
            if held is not None and place is None:
                place = file
        if held is None and text.startswith('"kind": "') and text[9:-2] in KINDS:
            indent = len(line) - len(line.lstrip()) - 2
            held, place, end = ["{", line], None, " " * indent + "}"
            started = file
        elif held is not None:
            held.append(line)
            if text.startswith('"range"') and place is None:
                place = started
            if line.rstrip().rstrip(",") == end:
                held[-1] = "}"
                yield os.path.basename(place or started), json.loads("".join(held))
                held = None
        before = text
    process.wait()


def resolve(said, meanings):
    """What a type is once the names given to other types are replaced, and the
    names that were met on the way."""
    met = []
    while True:
        said = re.sub(r"\b(volatile|__unaligned|__restrict|struct|class|union)\b", "", said).replace("&", "*")
        said = re.sub(r"\[\d*\]", "*", said)
        if "(" in said:
            return said, met
        base = re.sub(r"\bconst\b|\*", "", said).strip()
        if base not in meanings or base in met:
            return said.strip(), met
        met.append(base)
        meaning = meanings[base]
        if "(" in meaning:
            return meaning + "*" * said.count("*"), met
        const = "const " if re.match(r"\s*const\b", said) and "*" not in meaning else ""
        said = f"{const}{meaning}{'*' * said.count('*')}"


def translate(said, wide_meanings, narrow_meanings):
    """The name of a type, from what it is on x64 and on x86. None for those that
    have no equivalent, such as structures given by value."""
    wide, met = resolve(said, wide_meanings)
    narrow, _ = resolve(said, narrow_meanings)
    if "(" in wide:
        return "void *" if wide.endswith("**") else "callback"
    stars = wide.count("*")
    const = "const " if stars and wide.startswith("const ") else ""
    base, small = (re.sub(r"\bconst\b|\*", "", t).strip() for t in (wide, narrow))
    opaque = re.fullmatch(r"H\w*__|\w*HANDLE__", base) or stars and any(n in ("HANDLE", "HINTERNET") for n in met)
    if opaque and stars:
        return "HANDLE" + (" " + "*" * (stars - 1) if stars > 1 else "")
    if base in ("void", "float", "double"):
        name = base
    elif base in INTEGERS:
        name = INTEGERS[base]
        if base != small and small in INTEGERS:
            name = "size_t" if base.startswith("unsigned") else "ssize_t"
            # Those of the encryption functions are numbers.
            if any(n.startswith(("HCRYPT", "NCRYPT_")) for n in met):
                name = "HANDLE"
        elif "WINBOOL" in met or "BOOL" in met:
            name = "BOOL"
    elif base.startswith("enum "):
        name = "int"
    elif stars:
        # A structure, or an interface.
        return f"{const}void *" if stars == 1 else "void **"
    else:
        return None
    # Bytes, most often of anything.
    if name == "unsigned char" and stars == 1:
        name = "void"
    return f"{const}{name}" + (" " + "*" * stars if stars else "")


def size(name):
    """Bytes on the stack of x86."""
    return 8 if name in ("double", "long long", "unsigned long long") else 0 if name == "void" else 4


def known():
    """Bytes of parameters of the functions of the libraries."""
    out = {}
    for line in open(f"{ROOT}/src/decompile/stdcall.txt"):
        if not line.startswith("#"):
            count, *names = line.split()
            for name in names:
                for full in [name[:-1] + "A", name[:-1] + "W"] if name.endswith("*") else [name]:
                    out[full] = int(count)
    return out


def written():
    """The functions that src/packs/c/library.txt already has."""
    lines = open(f"{ROOT}/src/packs/c/library.txt").read().splitlines()
    return {re.split(r"[ *]", line.split("(")[0])[-1] for line in lines}


def usable(header):
    """Whether a header can be read alone, after the main ones."""
    process = clang(TARGETS[0], FIRST + f"#include <{header}>\n")
    return process.wait() == 0


def read(sources):
    target, source, names = sources
    found, meanings = {}, {}
    for file, d in declarations(target, source):
        name, kind = d.get("name"), d["kind"]
        if kind == "EnumDecl" and name:
            meanings.setdefault(name, f"enum {name}")
        elif kind == "TypedefDecl":
            said = d["type"]["qualType"]
            # `typedef enum { … } NAME` has no other name.
            meanings[name] = f"enum {name}" if said.startswith("enum ") else said
        elif kind == "FunctionDecl" and name in names:
            found.setdefault(name, (file, d))
    return found, meanings


def parameters(d):
    return [p["type"]["qualType"] for p in d.get("inner", []) if p["kind"] == "ParmVarDecl"]


def main():
    names = known()
    declares = re.compile(r"\b(WINAPI|STDAPI|STDAPICALLTYPE|APIENTRY|PASCAL|NTAPI|WSAAPI|__stdcall|\w+API_?)\b")
    headers = sorted(f for f in os.listdir(INCLUDE) if f.endswith(".h") and f not in OLD and declares.search(open(f"{INCLUDE}/{f}", errors="replace").read()))
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        headers = [h for h, good in zip(headers, pool.map(usable, headers)) if good]
    groups = [""] + ["".join(f"#include <{h}>\n" for h in headers[i::3]) for i in range(3)]
    with concurrent.futures.ProcessPoolExecutor(4) as pool:
        read_all = list(pool.map(read, [(t, FIRST + g, names) for g in groups for t in TARGETS]))
    sections, refused, done = {}, {}, written()
    for (wide, wide_meanings), (narrow, narrow_meanings) in zip(read_all[::2], read_all[1::2]):
        for name in set(wide) & set(narrow) - done:
            done.add(name)
            file, d = wide[name]
            file = "windows.h" if name in read_all[0][0] and file not in NETWORK else file
            said = [d["type"]["qualType"].split("(")[0].strip(), *parameters(d)]
            result, *types = [translate(t, wide_meanings, narrow_meanings) for t in said]
            if result is None or None in types or d.get("variadic"):
                refused[name] = f"type: {said}"
            elif sum(size(t) for t in types) != names[name]:
                refused[name] = f"size {names[name]}: {types}"
            else:
                space = "" if result.endswith("*") else " "
                sections.setdefault(file, []).append(f"{result}{space}{name}({', '.join(types) or 'void'})")
    # A part of another header, which cannot be included alone.
    sections.setdefault("dbghelp.h", []).extend(sections.pop("_dbg_common.h", []))
    for file in sorted(sections, key=lambda f: (f != "windows.h", f)):
        print(f"# {file}", *sorted(sections[file]), sep="\n")
    print(f"{len(headers)} headers, {len(done)} functions, {len(refused)} left out", file=sys.stderr)
    for name in sorted(refused):
        print(f"  {name}: {refused[name]}", file=sys.stderr)


if __name__ == "__main__":
    main()
