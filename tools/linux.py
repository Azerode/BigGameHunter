#!/usr/bin/env python3
"""Makes src/packs/c/linux.txt: the functions of the GNU C library and their
structures, such as `struct stat`.

Usage: tools/linux.py > src/packs/c/linux.txt

Needs GCC for x64, x86 and ARM64. Reads the headers that come with the library,
and keeps the functions that it has for programs. Those of library.txt, written
by hand, only give their structures. A function whose types are not the same on
all systems, or that receives a structure by value, is left out.

The structures come first, in the form that tools/structures.py explains. A size
or a place that is not the same everywhere is given for x64, x86 and ARM64, and a
structure whose fields are not the same has the lines `=64`, `=32` and `=a64`.
Each header is then a line that starts with `#`, before the structures that it
declares, after a `+`, and its functions.
"""

import re
import subprocess
import sys
import tempfile

import structures
from structures import ROOT, Reader, Symbols

TARGETS = {"64": ("gcc", "objdump"), "32": ("gcc -m32 -idirafter /usr/include/x86_64-linux-gnu", "objdump"), "a64": ("aarch64-linux-gnu-gcc", "aarch64-linux-gnu-objdump")}
FIRST = "#define _GNU_SOURCE\n"
# For other systems or for the library itself, and those that change the others.
LEFT = re.compile(r"(bits|asm|asm-generic|gnu|linux|rpc|protocols|scsi|finclude|drm|mtd|rdma|sound|video|xen|misc|nfs|cxl|regulator)/|tgmath|complex|regexp|thread_db|fts\.h|sys/(vm86|perm|io|reg|debugreg|ucontext)\.h")
# Names for the numbers that the C pack reads.
KNOWN = {"size_t", "ssize_t", "time_t", "off_t", "off64_t", "pid_t", "uid_t", "gid_t", "mode_t", "socklen_t", "clock_t", "wchar_t"}
# Programs include the first one, which includes the second.
SAME = {"sys/poll.h": "poll.h", "sys/syslog.h": "syslog.h"}
# Where programs find the structures that several headers use.
HOMES = {
    "time.h": "struct~timespec struct~tm struct~itimerspec", "sys/time.h": "struct~timeval struct~itimerval", "signal.h": "sigset_t siginfo_t sigval_t sigevent_t stack_t struct~sigaction",
    "pthread.h": "pthread_attr_t pthread_mutex_t", "sched.h": "cpu_set_t struct~sched_param", "sys/select.h": "fd_set", "wchar.h": "mbstate_t", "sys/uio.h": "struct~iovec", "sys/un.h": "struct~sockaddr_un",
    "sys/socket.h": "struct~sockaddr struct~sockaddr_storage struct~msghdr struct~cmsghdr", "netinet/in.h": "struct~in_addr struct~in6_addr struct~sockaddr_in struct~sockaddr_in6",
    "sys/stat.h": "struct~stat struct~stat64", "dirent.h": "struct~dirent struct~dirent64", "sys/resource.h": "struct~rusage struct~rlimit struct~rlimit64", "ucontext.h": "ucontext_t", "sys/ioctl.h": "struct~winsize",
}
# Parts whose fields have a macro of their own: programs write `a.sa_handler`.
PARTS = {"__sigaction_handler", "_sifields", "_kill", "_timer", "_rt", "_sigchld", "_sigfault", "_sigpoll", "_sigsys", "_sigev_un"}
# Used in place of another one, so that no function receives them.
OTHERS = ["struct sockaddr_un"]
# What programs never look inside.
HIDDEN = {"_IO_FILE": "FILE", "__dirstream": "DIR", "__locale_struct": "void", "__jmp_buf_tag": "void", "re_dfa_t": "void", "__va_list_tag": "void", "__va_list": "void"}
# Parameters that accept the addresses of all kinds of networks.
NETWORK = {"__SOCKADDR_ARG", "__CONST_SOCKADDR_ARG"}


class LinuxSymbols(Symbols):
    def __init__(self, tool, file):
        super().__init__(tool, file)
        # The public name of a structure, when there is one.
        for e in self.all.values():
            if e.tag == "typedef" and (to := self.to(e)) and not e.said["name"].startswith("__"):
                to, _ = self.bare(to)
                if to is not None and to.at in self.named and self.named[to.at].startswith("__"):
                    self.named[to.at] = e.said["name"]

    def name(self, record):
        tag = record.said.get("name", "")
        # The headers say `struct stat`, and a name without `struct` for the others.
        if tag and not record.at in self.named and "declaration" not in record.said and record.inside:
            return ("struct " if record.tag == "structure_type" else "union ") + tag
        return super().name(record)


class LinuxReader(Reader):
    """Numbers are `s8` or `u4`, until the systems are compared."""

    def type(self, entry, outer, part):
        under, names = self.symbols.bare(entry)
        if NETWORK & set(names):
            return "struct sockaddr *"
        names = [n.removeprefix("__") for n in names]
        if "va_list" in names or "gnuc_va_list" in names:
            return "void *"
        if known := [n for n in names if n in KNOWN]:
            return known[0]
        if under is None:
            return "void"
        if under.tag == "base_type":
            name, size = under.said["name"], under.number("byte_size")
            if name in ("char", "signed char", "unsigned char", "float", "double", "long double"):
                return name.removeprefix("signed ")
            return f"{'u' if 'unsigned' in name or name == '_Bool' else 's'}{size}" if size <= 8 and "loat" not in name and "complex" not in name else None
        if under.tag == "enumeration_type":
            return f"s{under.number('byte_size')}"
        if under.tag in ("structure_type", "union_type") and under.said.get("name") in HIDDEN:
            return HIDDEN[under.said["name"]]
        if under.tag == "pointer_type":
            to, _ = self.symbols.bare(self.symbols.to(under))
            if to is not None and to.tag == "subroutine_type":
                return "callback"
            if to is not None and to.tag in ("structure_type", "union_type") and to.said.get("name") not in HIDDEN and not self.symbols.name(to):
                return "void *"
            inner = self.type(self.symbols.to(under), outer, part)
            if inner is None or inner in ("unsigned char", "u1") or "[" in inner or "callback" in inner:
                inner = "void"
            return inner + ("*" if inner.endswith("*") else " *")
        return super().type(entry, outer, part)

    def read(self):
        super().read()
        for name, (union, size, fields, tag) in self.records.items():
            self.records[name] = (union, size, [("" if f[0] in PARTS else f[0], *f[1:]) for f in fields], tag)

    def prototype(self, name):
        pointer, _ = self.symbols.bare(self.symbols.to(self.symbols.variables[name]))
        function, _ = self.symbols.bare(self.symbols.to(pointer))
        out = [self.value(function)]
        for p in function.inside:
            if p.tag == "formal_parameter":
                out.append(self.value(p))
            elif p.tag == "unspecified_parameters":
                out.append("...")
        return out

    def value(self, entry):
        to, names = self.symbols.bare(self.symbols.to(entry))
        if to is not None and to.tag in ("structure_type", "union_type") and not {*NETWORK, "__gnuc_va_list", "va_list"} & set(names):
            # A small one is received as a number.
            small = entry.tag == "formal_parameter" and to.tag == "structure_type" and to.number("byte_size") == 4
            return "u4" if small else None
        return self.type(self.symbols.to(entry), "", 0)


NUMBERS = {
    ("s8", "s4", "s8"): "long", ("u8", "u4", "u8"): "unsigned long", ("s8",) * 3: "long long", ("u8",) * 3: "unsigned long long",
    ("s4",) * 3: "int", ("u4",) * 3: "unsigned int", ("s2",) * 3: "short", ("u2",) * 3: "unsigned short", ("s1",) * 3: "char", ("u1",) * 3: "unsigned char",
}


def one(types):
    """A type of all the systems, or None."""
    if None in types:
        return None
    ends = [re.fullmatch(r"([su]\d)?(.*)", t) for t in types]
    if len({e[2] for e in ends}) != 1:
        return None
    numbers = tuple(e[1] for e in ends)
    if numbers == (None,) * 3:
        return types[0]
    return NUMBERS[numbers] + ends[0][2] if numbers in NUMBERS else None


def same(values):
    return str(values[0]) if len(set(values)) == 1 else "/".join(map(str, values))


def written(name, found):
    """The lines of a structure, from one description for each system."""
    def line(sign, size, fields):
        tag = next(r for r in found if r)[3]
        own = f"={tag}" if tag and " " not in name and tag != name else ""
        return f"{sign} {name.replace(' ', '~')}{own} {size}" + "".join(f"; {n} {at} {t}" for n, at, t in fields)

    if all(found) and len({tuple((f[0], f[2]) for f in r[2]) for r in found}) == 1:
        fields = [(f[0][0], same([x[1] for x in f]) + f[0][2], one([x[3] for x in f])) for f in zip(*(r[2] for r in found))]
        if all(f[2] for f in fields):
            return [line("|" if found[0][0] else "=", same([r[1] for r in found]), fields)]
    # `long` has the size of each system, but the numbers here are exact.
    def exact(t):
        return one([t] * 3) or "void"
    return [line(("|" if r[0] else "=") + system, r[1], [(f[0], f"{f[1]}{f[2]}", exact(f[3])) for f in r[2]]) for system, r in zip(TARGETS, found) if r]


def run(command, source):
    return subprocess.run(command, input=source, capture_output=True, text=True, env={**structures.os.environ, "LC_ALL": "C"})


def headers():
    files = subprocess.run(["dpkg", "-L", "libc6-dev"], capture_output=True, text=True).stdout.split("\n")
    names = [re.sub(r"^/usr/include/(x86_64-linux-gnu/)?", "", f) for f in files if f.endswith(".h")]
    names = [n for n in sorted(names) if not LEFT.match(n)]
    good = lambda n: all(run([*gcc.split(), "-w", "-fsyntax-only", "-x", "c", "-"], f"{FIRST}#include <{n}>\n").returncode == 0 for gcc, _ in TARGETS.values())
    return [n for n in names if good(n)]


def declared(names):
    """The header that programs include for each function."""
    text = run(["gcc", "-E", "-x", "c", "-"], FIRST + "".join(f"#include <{n}>\n" for n in names)).stdout
    out, path = {}, []
    for line in text.split("\n"):
        if mark := re.match(r'# \d+ "([^"]*)"(.*)', line):
            name = re.sub(r"^.*/include/(x86_64-linux-gnu/)?", "", mark[1])
            if " 1" in mark[2]:
                path.append(name)
            elif " 2" in mark[2] and path:
                path.pop()
            continue
        header = next((SAME.get(h, h) for h in reversed(path) if h in names), None)
        for word in re.findall(r"\b([a-zA-Z_]\w*)\s*\(", line) if header else []:
            out.setdefault(word, header)
    return out


def exported():
    out = set()
    for library in ("libc.so.6", "libm.so.6", "libresolv.so.2", "libcrypt.so.1"):
        text = run(["nm", "-D", "--defined-only", f"/lib/x86_64-linux-gnu/{library}"], "").stdout
        out |= {re.sub(r"@.*", "", l.split()[-1]) for l in text.split("\n") if re.search(r" [TWi] ", l)}
    return out


def compiled(gcc, names, functions, folder):
    """Compiles pointers to the functions, leaving out those that fail."""
    while True:
        source = FIRST + "".join(f"#include <{h}>\n" for h in names) + '#line 1 "list"\n' + "".join(f"__typeof__(&{f}) place_{f};\n" for f in functions)
        source += "".join(f"{o} other_{i};\n" for i, o in enumerate(OTHERS))
        out = tempfile.mkstemp(dir=folder)[1]
        done = run([*gcc.split(), "-w", "-g", "-gdwarf-5", "-fno-eliminate-unused-debug-types", "-fmax-errors=0", "-c", "-x", "c", "-", "-o", out], source)
        if done.returncode == 0:
            return out, functions
        wrong = {int(n) - 1 for n in re.findall(r"^list:(\d+):.*error", done.stderr, re.M)}
        if not wrong:
            sys.exit(done.stderr[:2000])
        functions = [f for i, f in enumerate(functions) if i not in wrong]


def homes(uses, readers):
    """The structures that each header declares. `uses` are the headers of the
    functions that receive each one. Those inside another come with it."""
    out = {n.replace("~", " "): h for h, names in HOMES.items() for n in names.split()}
    for name, headers in sorted(uses.items()):
        out.setdefault(name, max(sorted(set(headers)), key=headers.count))
    records = {}
    for r in readers:
        for name, found in r.records.items():
            records.setdefault(name, []).extend(found[2])
    todo = [n for n in out if n in records]
    for name in todo:
        for field in records[name]:
            inner = re.split(r" ?[*\[]", field[3] or "")[0]
            if inner in records and inner not in out:
                out[inner] = out[name]
                todo.append(inner)
    return {h: sorted(n for n in out if out[n] == h and n in records) for h in out.values()}


def by_hand():
    return {re.split(r"[ *]", l.split("(")[0])[-1] for l in open(f"{ROOT}/src/packs/c/library.txt") if "(" in l}


def main():
    names = headers()
    places = declared(names)
    functions = sorted(exported() & places.keys())
    readers = []
    with tempfile.TemporaryDirectory() as folder:
        for gcc, tool in TARGETS.values():
            file, functions = compiled(gcc, names, functions, folder)
            readers.append((tool, file))
        readers = [LinuxReader(LinuxSymbols(tool, file)) for tool, file in readers]
    mine, lists, left, uses = by_hand(), {}, [], {}
    for f in functions:
        types = [one(t) for t in zip(*(r.prototype(f) for r in readers))]
        if None in types or "long double" in types[1:]:
            left.append(f)
            continue
        for t in types:
            uses.setdefault(t.rstrip(" *"), []).append(places[f])
        if f not in mine:
            result = types[0] + ("" if types[0].endswith("*") else " ")
            lists.setdefault(places[f], []).append(f"{result}{f}({', '.join(types[1:]) or 'void'})")
    for r in readers:
        for e in r.symbols.all.values():
            if e.tag == "variable" and e.said.get("name", "").startswith("other_"):
                r.type(r.symbols.to(e), "", 0)
        r.read()
    print("The functions of the GNU C library and their structures, written by tools/linux.py.")
    for name in sorted({n for r in readers for n in r.records}):
        print(*written(name, [r.records.get(name) for r in readers]), sep="\n")
    declares = homes(uses, readers)
    for header in sorted({*lists, *declares}):
        own = [f"+ {' '.join(n.replace(' ', '~') for n in declares[header])}"] if declares.get(header) else []
        print(f"# {header}", *own, *lists.get(header, []), sep="\n")
    print(f"{sum(map(len, lists.values()))} functions, left out: {' '.join(left)}", file=sys.stderr)


if __name__ == "__main__":
    main()
