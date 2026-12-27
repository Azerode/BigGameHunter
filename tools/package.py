#!/usr/bin/env python3
"""Makes the archive that people download, from a compiled program.

Usage: tools/package.py BINARY TARGET OUT_DIRECTORY [--no-window]

The archive has the program, a short notice, the licence of BigGameHunter, and
those of the libraries that are inside the program. TARGET is the name that Rust
gives to the system, such as x86_64-pc-windows-msvc. Needs Cargo, with the
libraries already downloaded: compiling the program does it.
"""

import argparse
import io
import json
import os
import re
import subprocess
import sys
import tarfile
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LICENCE_FILE = re.compile(r"(licen[cs]e|copying|copyright|notice|unlicense|ofl|ufl)|.*\.txt$", re.I)
APACHE = "Apache License"

NOTICE = """\
BigGameHunter {version}
{line}

Turns compiled programs into C that people can read, and .NET programs into C#.
It only reads the programs that it opens, and never runs them.

{start}

  {command} --help                      all the commands
  {command} decompile FILE --out DIR    write the source of a program into a folder

Nothing has to be installed. To remove BigGameHunter, delete this folder.

{limits}

Guide and source: https://github.com/Azerode/BigGameHunter
Licence: LICENSE.txt. Libraries inside the program: THIRD-PARTY.txt,
and THIRD-PARTY-RUST.html for the standard library of Rust.
"""

WINDOWS = {
    "start": "Open bgh.exe, or drop a program on it.\n\nFrom a command prompt:",
    "limits": """\
Windows can say that it does not know this program, because it is not signed.
SHA256SUMS.txt, on the page of the download, tells whether the file is intact.

On Windows, the part that reads a program is not yet cut off from files and from
the network. Study harmful programs in a virtual machine.""",
}
LINUX = {
    "start": "Start ./bgh, or `./bgh FILE` to open a program.\n\nFrom a terminal:",
    "limits": """\
The window needs a desktop with OpenGL, and a system with the GNU C library 2.35
or later: Ubuntu 22.04, Debian 12, Fedora 36. On others, take the archive whose
name ends with command-line.""",
}
COMMAND_LINE = {
    "start": "This version has no window, and runs on any Linux for x64.",
    "limits": "Another archive has the window.",
}


def cargo(*args):
    return subprocess.run(["cargo", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def libraries(target, features):
    """The packages whose code is inside the program."""
    tree = cargo("tree", "--locked", "--target", target, "-e", "normal", "--prefix", "none", "-f", "{p}", *features)
    inside = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    known = json.loads(cargo("metadata", "--locked", "--format-version", "1"))["packages"]
    found = [p for p in known if (p["name"], "v" + p["version"]) in inside and p["source"]]
    return sorted(found, key=lambda p: (p["name"], p["version"]))


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read().replace("\r\n", "\n").strip()


def texts(directory):
    """The licences in the folder of a package, and in the one of its fonts."""
    out = []
    for folder in [directory, os.path.join(directory, "fonts")]:
        if os.path.isdir(folder):
            names = sorted(n for n in os.listdir(folder) if LICENCE_FILE.match(n))
            paths = [os.path.join(folder, n) for n in names]
            out += [read(p) for p in paths if os.path.isfile(p)]
    return out


def rust_documents():
    root = subprocess.run(["rustc", "--print", "sysroot"], check=True, capture_output=True, text=True).stdout.strip()
    return os.path.join(root, "share", "doc", "rust")


def third_party(target, features):
    """The licences of everything that is inside the program, each text once."""
    users = {}
    without = []
    for p in libraries(target, features):
        name = f"{p['name']} {p['version']} ({p['license']}), {p['repository'] or 'https://crates.io/crates/' + p['name']}"
        found = texts(os.path.dirname(p["manifest_path"]))
        for text in found:
            users.setdefault(text, []).append(name)
        # Fonts have their own licences, next to them.
        if not any(APACHE in t or "Permission is hereby granted" in t for t in found) or p["name"] == "epaint_default_fonts":
            without.append((name, p["license"]))
    apache = read(os.path.join(rust_documents(), "licenses", "Apache-2.0.txt"))
    for name, licence in without:
        if "Apache-2.0" in licence:
            users.setdefault(apache, []).append(name)
        elif not any(name in names for names in users.values()):
            sys.exit(f"no licence text for {name}")
    if "musl" in target:
        users.setdefault(MUSL, []).append("The C library musl (MIT), https://musl.libc.org")
    parts = ["These libraries are inside bgh. Each text is the licence of those above it."]
    for text, names in users.items():
        parts.append("=" * 80 + "\n" + "\n".join(names) + "\n" + "=" * 80 + "\n\n" + text)
    return "\n\n".join(parts) + "\n"


MUSL = """\
Copyright © 2005-2020 Rich Felker, et al.

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("binary")
    p.add_argument("target")
    p.add_argument("out")
    p.add_argument("--no-window", action="store_true")
    a = p.parse_args()
    version = json.loads(cargo("metadata", "--no-deps", "--format-version", "1"))["packages"][0]["version"]
    windows = "windows" in a.target
    system = "windows" if windows else "linux"
    name = f"BigGameHunter-{version}-{system}-x64" + ("-command-line" if a.no_window else "")
    about = COMMAND_LINE if a.no_window else WINDOWS if windows else LINUX
    title = f"BigGameHunter {version}"
    notice = NOTICE.format(version=version, line="=" * len(title), command="bgh" if windows else "./bgh", **about)
    features = ["--no-default-features"] if a.no_window else []
    files = {
        "README.txt": notice,
        "LICENSE.txt": read(os.path.join(ROOT, "LICENSE")) + "\n",
        "THIRD-PARTY.txt": third_party(a.target, features),
        "THIRD-PARTY-RUST.html": read(os.path.join(rust_documents(), "COPYRIGHT-library.html")) + "\n",
    }
    newline = "\r\n" if windows else "\n"
    contents = {n: t.replace("\n", newline).encode() for n, t in files.items()}
    with open(a.binary, "rb") as f:
        contents = {"bgh.exe" if windows else "bgh": f.read(), **contents}
    os.makedirs(a.out, exist_ok=True)
    archive = os.path.join(a.out, name + (".zip" if windows else ".tar.gz"))
    if windows:
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z:
            for n, data in contents.items():
                z.writestr(f"{name}/{n}", data)
    else:
        with tarfile.open(archive, "w:gz") as t:
            for n, data in contents.items():
                info = tarfile.TarInfo(f"{name}/{n}")
                info.size = len(data)
                info.mode = 0o755 if n == "bgh" else 0o644
                t.addfile(info, io.BytesIO(data))
    print(archive)


main()
