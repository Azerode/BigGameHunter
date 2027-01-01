#!/usr/bin/env python3
"""Makes the signature files included in BigGameHunter.

Usage: tools/signatures.py BGH WORK_DIRECTORY

Downloads the libraries from the public Ubuntu archives, then runs
`BGH signatures` on them. Needs dpkg-deb. Only names, sizes and hashes of the
libraries end up in the files.
"""

import glob
import gzip
import hashlib
import itertools
import os
import re
import subprocess
import sys
import urllib.request
import zlib

# Every release since 2014, with the compiler that builds its programs. Each one
# has another version of the GNU C library, from 2.19 to 2.43.
RELEASES = {
    "trusty": "4.8", "xenial": "5", "zesty": "6", "artful": "7", "bionic": "7", "cosmic": "8", "disco": "8",
    "eoan": "9", "focal": "9", "groovy": "10", "hirsute": "10", "impish": "11", "jammy": "11", "kinetic": "12",
    "lunar": "12", "mantic": "13", "noble": "13", "oracular": "14", "plucky": "14", "questing": "15", "resolute": "15",
}
MAIN = "http://archive.ubuntu.com/ubuntu"
PORTS = "http://ports.ubuntu.com/ubuntu-ports"
# Releases that the servers above no longer have.
OLD = "http://old-releases.ubuntu.com/ubuntu"
OVER = ["zesty", "artful", "cosmic", "disco", "eoan", "groovy", "hirsute", "impish", "kinetic", "lunar", "mantic", "oracular"]
C = ["libc.a", "libm.a", "libm-*.a", "libpthread.a", "crt1.o", "crti.o"]
GCC = ["libgcc.a", "libgcc_eh.a", "crtbeginT.o", "crtbegin.o"]
WINDOWS = ["libmingw32.a", "libmingwex.a", "libmsvcrt.a", "libucrt.a", "crt2.o"]

GLIBC = [r"libc6-dev", r"libgcc-[\d.]+-dev"]

# File, name shown to users, places to look at (server, processor, packages),
# libraries in these packages, and directories for other processors.
SETS = [
    ("glibc-x64", "GNU C library", [(MAIN, "amd64", GLIBC)], C + GCC, "/x32/|/32/"),
    # Programs for x86 are often built on x64, with other packages.
    ("glibc-x86", "GNU C library", [
        (MAIN, "i386", GLIBC),
        (MAIN, "amd64", [r"libc6-dev-i386", r"lib32gcc-[\d.]+-dev"]),
    ], C + GCC, "/64/|x32/"),
    ("glibc-arm64", "GNU C library", [
        (PORTS, "arm64", GLIBC),
        (MAIN, "amd64", [r"libc6-dev-arm64-cross", r"libgcc-[\d.]+-dev-arm64-cross"]),
    ], C + GCC, "^$"),
    ("musl-x64", "musl", [(MAIN, "amd64", [r"musl-dev"])], C, "^$"),
    ("musl-x86", "musl", [(MAIN, "i386", [r"musl-dev"])], C, "^$"),
    ("musl-arm64", "musl", [(PORTS, "arm64", [r"musl-dev"])], C, "^$"),
    ("mingw-x64", "MinGW", [(MAIN, "amd64", [r"mingw-w64-x86-64-dev", r"gcc-mingw-w64-x86-64(-win32)?"])],
     WINDOWS + GCC, "-posix/"),
    ("mingw-x86", "MinGW", [(MAIN, "amd64", [r"mingw-w64-i686-dev", r"gcc-mingw-w64-i686(-win32)?"])],
     WINDOWS + GCC, "-posix/"),
]


def fetch(url, path, sha=None):
    if not os.path.exists(path):
        with urllib.request.urlopen(url, timeout=300) as answer:
            data = answer.read()
        if sha and hashlib.sha256(data).hexdigest() != sha:
            sys.exit(f"{url} is damaged")
        with open(path, "wb") as f:
            f.write(data)
    return path


def packages(work, server, release, processor):
    """Name, address and hash of the packages of a release."""
    out = {}
    if release.split("-")[0] in OVER:
        server = OLD
    for part in ["main", "universe"]:
        url = f"{server}/dists/{release}/{part}/binary-{processor}/Packages.gz"
        path = fetch(url, os.path.join(work, f"{release}-{part}-{processor}.gz"))
        for entry in gzip.open(path, "rt", encoding="utf-8").read().split("\n\n"):
            fields = dict(re.findall(r"^(Package|Filename|SHA256): (.*)$", entry, re.M))
            if "Filename" in fields:
                out[fields["Package"]] = (f"{server}/{fields['Filename']}", fields["SHA256"])
    return out


def main():
    bgh, work = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    target = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../src/signatures/included")
    chosen = sys.argv[3:]
    for d in [work, target]:
        os.makedirs(d, exist_ok=True)
    releases = [r + pocket for r in RELEASES for pocket in ["", "-updates"]]
    for file, name, places, libraries, skipped in SETS:
        if chosen and file not in chosen:
            continue
        found = []
        for release, (server, processor, wanted) in itertools.product(releases, places):
            known = packages(work, server, release, processor)
            names = [n for n in known if any(re.fullmatch(p, n) for p in wanted)]
            # The compiler of the release is the one its programs are built with.
            for n in [n for n in names if "gcc-" not in n or "mingw" in n or release_compiler(release) in n]:
                url, sha = known[n]
                package = fetch(url, os.path.join(work, os.path.basename(url)), sha)
                where = package[:-4]
                if not os.path.isdir(where):
                    os.makedirs(where)
                    files = subprocess.Popen(["dpkg-deb", "--fsys-tarfile", package], stdout=subprocess.PIPE)
                    # The rest of the compilers is large, and useless here.
                    subprocess.run(["tar", "-x", "-C", where, "--wildcards", "*.a", "*.o"], stdin=files.stdout, stderr=subprocess.DEVNULL)
                    # Some packages only name others: tar finds nothing to extract.
                    if files.wait() != 0:
                        sys.exit(f"{package} is damaged")
                for library in libraries:
                    found += [f for f in glob.glob(f"{where}/**/{library}", recursive=True)
                              if os.path.isfile(f) and not re.search(skipped, f)]
        found = [f for f in sorted(set(found)) if is_library(f)]
        path = os.path.join(target, file + ".sig")
        subprocess.run([bgh, "signatures", *found, "--name", name, "--out", path, "--force"], check=True)
        data = open(path, "rb").read()
        packed = zlib.compress(data, 9)
        with open(path, "wb") as f:
            f.write(packed)
        print(f"{file}: {len(found)} libraries, {len(data)} bytes, {len(packed)} once compressed")


def is_library(path):
    """Some systems have an empty library, or a text for the linker, under these names."""
    with open(path, "rb") as f:
        start = f.read(100)
    return len(start) == 100 and not start.startswith(b"/*")


def release_compiler(release):
    return f"-{RELEASES[release.split('-')[0]]}-"


if __name__ == "__main__":
    main()
