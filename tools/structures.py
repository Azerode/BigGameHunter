#!/usr/bin/env python3
"""Makes src/packs/c/structures.txt: the structures that the functions of Windows
receive, such as the `RECT` of `GetWindowRect`.

Usage: tools/structures.py > src/packs/c/structures.txt

Needs MinGW-w64 for x64 and x86. The functions are those of library.txt and
windows.txt. GCC describes their parameters and the structures in the debugging
symbols of a small library, which is then read as text.

Each structure is one line: `=`, its name, its size, and the fields: a name, the
place and a type, which takes the rest. The name can be followed by the one that
comes after `struct`, as in `RECT=tagRECT`. `|` in place of `=` is a union. A size or
a place is given twice, as in `16/12`, when it is not the same on x86, and a
structure whose fields are not the same has two lines, `=64` and `=32`. A field
without a name is a part whose fields belong to the outer structure. Bits have
`:first:count` after the place.
Each function is one line: its name, then the position of a parameter, from 1, or
0 for the result, and its structure. Several stars lead to its address.
"""

import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TARGETS = {64: "x86_64-w64-mingw32", 32: "i686-w64-mingw32"}
FIRST = "#define _WIN32_WINNT 0x0A00\n#define WINVER 0x0A00\n#define PSAPI_VERSION 1\n#include <winsock2.h>\n#include <windows.h>\n"
# For other systems.
OTHERS = {"arpa/inet.h", "dlfcn.h", "sys/mman.h", "sys/socket.h", "sys/time.h", "unistd.h", "string.h", "stdio.h", "stdlib.h", "glib-object.h"}
# Each one declares in its own way what another header has.
ALONE = {"winhttp.h"}
NUMBERS = {
    "char": "char", "signed char": "char", "unsigned char": "unsigned char", "_Bool": "unsigned char", "short int": "short",
    "short unsigned int": "unsigned short", "int": "int", "long int": "int", "unsigned int": "DWORD", "long unsigned int": "DWORD",
    "long long int": "long long", "long long unsigned int": "unsigned long long", "float": "float", "double": "double",
}


def functions():
    """The functions that have an unknown address among their types, by header."""
    out, header, seen = {}, "", set()
    for file in ("library.txt", "windows.txt"):
        for line in open(f"{ROOT}/src/packs/c/{file}"):
            line = line.strip()
            if line.startswith("# "):
                header = line[2:]
            elif "(" in line and header not in OTHERS:
                name = re.split(r"[ *]", line.split("(")[0])[-1]
                if "void *" in line and name not in seen:
                    seen.add(name)
                    out.setdefault(header, []).append((name, line))
    return out


def library(compiler, headers, names, folder):
    """Compiles pointers to the functions, leaving out those that fail."""
    source, out = f"{folder}/{compiler}.c", f"{folder}/{compiler}.dll"
    while True:
        with open(source, "w") as f:
            f.write(FIRST + "".join(f"#include <{h}>\n" for h in headers) + "#line 1 \"list\"\n")
            f.writelines(f"__typeof__(&{n}) place_{n};\n" for n in names)
        command = [f"{compiler}-gcc", "-w", "-g", "-gdwarf-5", "-fno-eliminate-unused-debug-types", "-fmax-errors=0", "-shared", "-nostdlib", "-Wl,--entry=0", source, "-o", out]
        done = subprocess.run(command, capture_output=True, text=True, env={**os.environ, "LC_ALL": "C"})
        if done.returncode == 0:
            return out, names
        wrong = {int(n) - 1 for n in re.findall(r"^list:(\d+):.*error", done.stderr, re.M)}
        if not wrong:
            sys.exit(done.stderr[:2000])
        names = [n for i, n in enumerate(names) if i not in wrong]


def group(headers, names):
    """Reads some headers for both systems: what reads each, and the functions."""
    with tempfile.TemporaryDirectory() as folder:
        readers = {}
        for bits, compiler in TARGETS.items():
            file, names = library(compiler, headers, names, folder)
            readers[bits] = Reader(Symbols(compiler, file))
    return readers, names


def is_handle(record):
    """Whether programs never look inside."""
    first = record.inside[0].said.get("name") if record.inside else None
    return bool(re.fullmatch(r"H\w*__|\w+HANDLE__", record.said.get("name", ""))) or first == "unused"


class Entry:
    __slots__ = ("tag", "said", "inside", "at")

    def __init__(self, at, tag):
        self.at, self.tag, self.said, self.inside = at, tag, {}, []

    def number(self, name):
        found = re.search(r"-?0x[0-9a-f]+|-?\d+", self.said.get(name, ""))
        return int(found.group(0), 0) if found else None


class Symbols:
    def __init__(self, compiler, file):
        self.all, self.variables, self.named = {}, {}, {}
        process = subprocess.Popen([f"{compiler}-objdump", "--dwarf=info", file], stdout=subprocess.PIPE, text=True, errors="replace")
        path, entry = [], None
        for line in process.stdout:
            if head := re.match(r" <([0-9a-f]+)><([0-9a-f]+)>: Abbrev Number: \d+ \((\w+)\)", line):
                depth = int(head[1], 16)
                entry = Entry(int(head[2], 16), head[3][7:])
                self.all[entry.at] = entry
                del path[depth:]
                if path:
                    path[-1].inside.append(entry)
                path.append(entry)
            elif entry is not None and (said := re.match(r"\s+<[0-9a-f]+>\s+DW_AT_(\w+)\s*:\s*(.*)", line)):
                entry.said[said[1]] = re.sub(r"^\(.*?\):\s*", "", said[2]).strip()
        for e in self.all.values():
            if e.tag == "variable" and e.said.get("name", "").startswith("place_"):
                self.variables[e.said["name"][6:]] = e
            elif e.tag == "typedef" and (to := self.to(e)) and to.tag in ("structure_type", "union_type"):
                self.named.setdefault(to.at, e.said["name"])

    def to(self, entry):
        found = re.match(r"<0x([0-9a-f]+)>", entry.said.get("type", "")) if entry else None
        return self.all.get(int(found[1], 16)) if found else None

    def bare(self, entry):
        """The type under the names, and these names."""
        names = []
        while entry and entry.tag in ("typedef", "const_type", "volatile_type", "restrict_type"):
            if entry.tag == "typedef":
                names.append(entry.said["name"])
            entry = self.to(entry)
        return entry, names

    def name(self, record):
        """The name that C uses for a structure. None for a handle or an
        interface, which lead to nothing useful."""
        tag = record.said.get("name", "")
        first = record.inside[0].said.get("name") if record.inside else None
        if "declaration" in record.said or not record.inside or is_handle(record) or first == "lpVtbl":
            return None
        if record.at in self.named:
            return self.named[record.at]
        return ("struct " if record.tag == "structure_type" else "union ") + tag if tag else None


class Reader:
    """Writes types as the C pack reads them."""

    def __init__(self, symbols):
        self.symbols, self.records, self.wanted = symbols, {}, []

    def type(self, entry, outer, part):
        entry, names = self.symbols.bare(entry)
        if entry is None:
            return "void"
        if entry.tag == "base_type":
            if {"wchar_t", "WCHAR"} & set(names):
                return "wchar_t"
            return "BOOL" if {"BOOL", "WINBOOL"} & set(names) else NUMBERS.get(entry.said["name"])
        if entry.tag == "enumeration_type":
            return {1: "unsigned char", 2: "unsigned short"}.get(entry.number("byte_size"), "int")
        if entry.tag == "pointer_type":
            to, under = self.symbols.bare(self.symbols.to(entry))
            if to is not None and to.tag == "subroutine_type":
                return "callback"
            if {"HANDLE", "HINTERNET"} & set(names) or to is not None and is_handle(to):
                return "HANDLE"
            if to is not None and to.tag in ("structure_type", "union_type") and not self.symbols.name(to):
                return "void *"
            inner = self.type(self.symbols.to(entry), outer, part)
            # Bytes, most often of anything, and arrays.
            if inner is None or inner == "unsigned char" or "[" in inner:
                inner = "void"
            return inner + ("*" if inner.endswith("*") else " *")
        if entry.tag == "array_type":
            inner = self.type(self.symbols.to(entry), outer, part)
            counts = [e.number("upper_bound") for e in entry.inside if e.tag == "subrange_type"]
            counts = [e.number("count") if c is None else c + 1 for c, e in zip(counts, entry.inside)]
            return inner and inner + "".join(f"[{c or 0}]" for c in counts)
        if entry.tag in ("structure_type", "union_type"):
            name = self.symbols.name(entry)
            if name is None and not entry.said.get("name"):
                # Its name comes from its place.
                name = f"{outer}.{part}"
            if name and name not in self.records:
                self.records[name] = None
                self.wanted.append((name, entry))
            return name
        return None

    def read(self):
        while self.wanted:
            name, entry = self.wanted.pop()
            fields = []
            for i, f in enumerate(e for e in entry.inside if e.tag == "member"):
                place = f.number("data_member_location") or 0
                bits = ""
                if (count := f.number("bit_size")) is not None:
                    first, size = f.number("data_bit_offset"), 8 * (self.symbols.bare(self.symbols.to(f))[0].number("byte_size") or 4)
                    place, bits = first // size * size // 8, f":{first % size}:{count}"
                fields.append((f.said.get("name", ""), place, bits, self.type(self.symbols.to(f), name, i)))
            self.records[name] = (entry.tag == "union_type", entry.number("byte_size") or 0, fields, entry.said.get("name", ""))

    def function(self, name):
        """The structures of a function, by position."""
        pointer, _ = self.symbols.bare(self.symbols.to(self.symbols.variables[name]))
        function, _ = self.symbols.bare(self.symbols.to(pointer))
        out = {}
        for i, p in enumerate([function, *(e for e in function.inside if e.tag == "formal_parameter")]):
            entry, stars = self.symbols.to(p), 0
            while (bare := self.symbols.bare(entry)[0]) is not None and bare.tag == "pointer_type":
                entry, stars = self.symbols.to(bare), stars + 1
            if stars and bare is not None and bare.tag in ("structure_type", "union_type") and self.symbols.name(bare):
                out[i] = self.type(bare, "", 0) + "*" * (stars - 1)
        return out


def one(wide, narrow):
    """A type of both systems, or None."""
    if wide == narrow:
        return wide
    return {("unsigned long long", "DWORD"): "size_t", ("long long", "int"): "ssize_t"}.get((wide, narrow))


def twice(wide, narrow):
    return str(wide) if wide == narrow else f"{wide}/{narrow}"


def written(name, wide, narrow):
    """The lines of a structure."""
    def line(sign, size, fields):
        # No name has a space.
        tag = (wide or narrow)[3]
        own = f"={tag}" if tag and " " not in name and tag != name else ""
        return f"{sign} {name.replace(' ', '~')}{own} {size}" + "".join(f"; {n} {at} {t}" for n, at, t in fields)

    both = wide and narrow and wide[0] == narrow[0] and [f[0] for f in wide[2]] == [f[0] for f in narrow[2]]
    if both:
        fields = [(w[0], twice(w[1], n[1]) + w[2], w[2] == n[2] and one(w[3], n[3])) for w, n in zip(wide[2], narrow[2])]
        if all(f[2] for f in fields):
            return [line("|" if wide[0] else "=", twice(wide[1], narrow[1]), fields)]
    return [line(("|" if r[0] else "=") + bits, r[1], [(f[0], f"{f[1]}{f[2]}", f[3] or "void") for f in r[2]]) for bits, r in (("64", wide), ("32", narrow)) if r]


def main():
    sections = functions()
    groups = [[h for h in sections if h != "windows.h" and h not in ALONE], *([h] for h in sections if h in ALONE)]
    uses, records = {}, {}
    for headers in groups:
        names = [n for h in headers + ["windows.h"] * (headers == groups[0]) for n, _ in sections[h]]
        readers, names = group(headers, names)
        for name in names:
            wide, narrow = (readers[b].function(name) for b in (64, 32))
            uses[name] = {i: t for i, t in wide.items() if narrow.get(i) == t}
        for r in readers.values():
            r.read()
        for name in {*readers[64].records, *readers[32].records}:
            records.setdefault(name, [readers[b].records.get(name) for b in (64, 32)])
    print("The structures of the functions of Windows, written by tools/structures.py.")
    for name, (wide, narrow) in sorted(records.items()):
        print(*written(name, wide, narrow), sep="\n")
    count = 0
    for header, list_ in sections.items():
        found = [(n, uses[n]) for n, _ in list_ if uses.get(n)]
        if found:
            count += len(found)
            print(f"# {header}")
            print(*(n + "".join(f" {i}:{t.replace(' ', '~')}" for i, t in sorted(u.items())) for n, u in found), sep="\n")
    print(f"{len(records)} structures, {count} functions", file=sys.stderr)


if __name__ == "__main__":
    main()
