"""Offline static checks for Dreaming's portable x64 candidate. No extraction or execution."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import stat
import struct
import sys
from zipfile import BadZipFile, ZIP_DEFLATED, ZipFile


EXE, LOADER, SUMS = "Dreaming.exe", "WebView2Loader.dll", "SHA256SUMS.txt"
MEMBERS = {EXE, LOADER, SUMS, "BAT-DAU.txt", "LICENSE.txt", "THIRD-PARTY-NOTICES.txt", "TRADEMARK.md"}
ASSETS = ("index.html", "app.css", "boot.js", "dreaming_web.js", "dreaming_web_bg.wasm")
# Verified against desktop/Cargo.lock -> webview2-com-sys 0.39.1 -> x64/WebView2Loader.dll.
LOADER_HASH = "86545b66cdb0603bc26b626fb9ad610cb6e71f28d468f5ea66df23b03dda96d5"
# Normal imports, not evidence about dynamically loaded runtime components.
IMPORTS = {name + ".dll" for name in """
advapi32 api-ms-win-core-synch-l1-2-0 api-ms-win-core-winrt-error-l1-1-0
bcryptprimitives combase comctl32 dwmapi gdi32 imm32 kernel32 msimg32 msvcrt
ntdll ole32 oleaut32 propsys rpcrt4 shell32 shlwapi user32 userenv webview2loader ws2_32
""".split()}


class CheckFailed(ValueError):
    """Only application-owned, display-safe failure descriptions."""


def require(ok, message):
    if not ok:
        raise CheckFailed(message)


def digest(blob):
    return hashlib.sha256(blob).hexdigest()


def imports(blob, dll):
    """Read just the normal DLL name table of the expected AMD64 PE32+ build."""
    def number(offset, fmt="<I"):
        return struct.unpack_from(fmt, blob, offset)[0]

    pe = number(0x3C)
    require(blob[:2] == b"MZ" and blob[pe:pe+4] == b"PE\0\0", "Missing PE")
    machine, count = struct.unpack_from("<HH", blob, pe + 4)
    size, flags = struct.unpack_from("<HH", blob, pe + 20)
    opt = pe + 24
    require(machine == 0x8664 and number(opt, "<H") == 0x20B, "Not AMD64 PE32+")
    require(bool(flags & 0x2000) == dll and (dll or number(opt + 68, "<H") == 2),
            "Expected GUI application and separate loader DLL")
    require(0 < count <= 96 and size >= 128 and number(opt + 108) >= 2, "Invalid PE directories")

    def offset(rva, length):
        for idx in range(count):
            start, raw_size, raw = struct.unpack_from("<III", blob, opt + size + idx * 40 + 12)
            if 0 <= rva - start <= raw_size - length and raw + raw_size <= len(blob):
                return raw + rva - start
        raise CheckFailed("Import data outside section")

    table, length = struct.unpack_from("<II", blob, opt + 120)
    entries = set()
    for i in range(min(length // 20, 256)):
        pos = offset(table + i * 20, 20)
        if not any(blob[pos:pos+20]):
            return entries
        name = offset(number(pos + 12), 1)
        end = blob.find(b"\0", name, name + 128)
        require(end > name, "Bad DLL name")
        entries.add(blob[name:end].decode("ascii").lower())
    raise CheckFailed("Unterminated import table")


def ui_digest(hashes):
    require(set(hashes) == set(ASSETS), "Unexpected UI manifest")
    lines = "".join(f"{hashes[name]}  {name}\n" for name in sorted(ASSETS))
    return digest(lines.encode("ascii"))


def audit(archive, sha, revision, assets, ui_sha, private_roots):
    require(re.fullmatch("[a-f0-9]{40}", revision), "Use full release revision")
    require(digest(archive) == sha, "Archive digest mismatch")
    with ZipFile(io.BytesIO(archive)) as package:
        require(sorted(package.namelist()) == sorted(MEMBERS), "Unexpected archive layout")
        for item in package.infolist():
            require(0 < item.file_size <= 96 << 20 and item.compress_type == ZIP_DEFLATED
                    and stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG), "Unexpected package member")
        files = {name: package.read(name) for name in MEMBERS}
    manifest = files[SUMS].decode("ascii").splitlines()
    require(sorted(manifest) == sorted(f"{digest(body)}  {name}" for name, body in files.items()
                                       if name != SUMS), "File manifest mismatch")
    commit = "https://github.com/cocastsu-spec/Dreaming-harness/commit/" + revision
    require(commit in files["BAT-DAU.txt"].decode("utf-8-sig"), "Release revision mismatch")
    require(digest(files[LOADER]) == LOADER_HASH, "Wrong WebView2 loader")
    require(imports(files[LOADER], True) == {"kernel32.dll"}, "Unexpected loader imports")
    names = imports(files[EXE], False)
    require(names == IMPORTS, "Application imports changed; review dependencies")
    # Membership alone accepts a truncated reference. Bind all five inputs
    # first to the complete independent browser capture, not to the ZIP.
    require(ui_digest({name: digest(data) for name, data in assets.items()}) == ui_sha,
            "Reference assets differ from the approved browser manifest")
    for key in ASSETS:
        require(assets[key] and assets[key] in files[EXE], f"Embedded UI differs: {key}")
    require(private_roots and all(s.strip() for s in private_roots), "Provide build location markers")
    for root in private_roots:
        for value in {root, root.replace("\\", "/"), root.replace("/", "\\")}:
            for encoding in ("utf-8", "utf-16le"):
                marker = value.encode(encoding)
                require(not any(marker in body for body in files.values()),
                        "Private build location present; remap source paths before packaging")
    return dict(verdict="PASS_STATIC_ONLY", revision=revision, archiveSha256=sha,
                exeSha256=digest(files[EXE]), uiManifestSha256=ui_sha,
                wasmSha256=digest(assets["dreaming_web_bg.wasm"]),
                imports=sorted(names), windowsRuntime="NOT_RUN")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--ui-sha256", required=True)
    parser.add_argument("--dist", required=True, type=Path)
    parser.add_argument("--private-root", required=True, action="append")
    args = parser.parse_args()
    expected = f"Dreaming-Windows-x64-{args.revision[:8]}-candidate.zip"
    require(args.package.name == expected and args.package.is_file() and not args.package.is_symlink()
            and args.package.stat().st_size <= 128 << 20, "Expected Dreaming candidate ZIP")
    assets = {}
    require(args.dist.is_dir() and not args.dist.is_symlink(), "Expected trusted release UI folder")
    for name in ASSETS:
        path = args.dist / name
        require(path.is_file() and not path.is_symlink() and path.stat().st_size <= 16 << 20,
                "Expected release UI assets")
        assets[name] = path.read_bytes()
    result = audit(args.package.read_bytes(), args.sha256, args.revision, assets, args.ui_sha256, args.private_root)
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except CheckFailed as exc:
        sys.exit(f"FAIL_STATIC: {exc}")
    except (BadZipFile, OSError, RuntimeError, UnicodeError, struct.error, ValueError):
        sys.exit("FAIL_STATIC: unreadable or malformed package")
