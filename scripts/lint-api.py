#!/usr/bin/env python3
"""Hold what a patch release promises (ADR 0195, "What 0.1.x promises"): against the last
release of the same minor version, no `spec/` page's version moved, the C ABI's among
them, and no public API of a client broke.

    python3 scripts/lint-api.py                  # against the newest v<major>.<minor>.* tag
    python3 scripts/lint-api.py --base <commit>  # against another commit, for a trial
    python3 scripts/lint-api.py --print <client> # a client's public API as this script reads it

The release is read from its tag, with git alone: no network, and no copy of the API in
the tree that a change could edit to pass. A checkout without the tag fails, and is never
taken for a pass.

A client's public API is the set of its public declarations, each on one line with the
type it is in. A declaration of the release that is gone or reads otherwise is a finding.
A new one is not, except where it breaks a program that compiled before: a new member of
an interface, which every implementation would lack, and a new field of a Go struct whose
fields are all exported, which a literal without field names would lack. The reading is
stricter than the languages in one way: a parameter's new name is a finding in each of
them, though Java, Go and TypeScript callers never write it.

The clients are read by their declarations' text, with the tokenizer `clients/lint.py`
has, since they are generated in a few fixed forms; Python's is read with `ast`, and
Node's from `index.d.ts`. Python 3.9 standard library only (ADR 0003).
"""

from __future__ import annotations

import ast
import importlib.util
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def _load(name: str, path: str):
    spec = importlib.util.spec_from_file_location(name, os.path.join(ROOT, path))
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


_lint = _load("clients_lint", "clients/lint.py")
blank, block_end = _lint.blank, _lint.block_end

TYPE = re.compile(r"\b(class|interface|struct|enum|record)\s+(?:struct\s+)?([A-Za-z_]\w*)")


class Surface:
    """A client's public API: each public declaration, and the types a new member of which
    breaks a program."""

    def __init__(self):
        self.declarations: set[str] = set()
        self.closed: set[str] = set()

    def add(self, owner: str, declaration: str) -> None:
        self.declarations.add(f"{owner}: {' '.join(declaration.split())}")


def members(text: str, code: str, start: int, end: int):
    """Each declaration between `start` and `end`: its text, and where its block begins and
    ends, or None. `code` is `text` blanked, so a brace in a string or a comment is none."""
    at, parens, i = start, 0, start
    while i < end:
        c = code[i]
        if c == "(":
            parens += 1
        elif c == ")":
            parens -= 1
        elif c == ";" and parens == 0:
            yield at, i, None
            at = i + 1
        elif c == "{" and parens == 0:
            close = block_end(code, i)
            yield at, i, (i + 1, close - 1)
            i = at = close
            continue
        i += 1


def source_of(text: str, code: str, start: int, end: int) -> str:
    """The text with its comments out and its strings kept."""
    kept = []
    quoted = False
    for i in range(start, end):
        if code[i] in "'\"`":
            quoted = not quoted
        kept.append(text[i] if quoted or code[i] != " " else " ")
    return "".join(kept)


def typed(surface: Surface, text: str, owner: str, language: str) -> None:
    """Java's and C#'s declarations."""
    code = blank(text)

    def read(start: int, end: int, owner: str, interface: bool) -> None:
        for at, stop, block in members(text, code, start, end):
            # C#'s attributes and Java's annotations are not in the declaration.
            whole = source_of(text, code, at, stop)
            line = re.sub(r"^(\s*(\[[^\]]*\]|@\w+(\([^)]*\))?))+", " ", whole).strip()
            if re.match(r"(namespace|using|package|import)\b", line):
                if block:
                    read(*block, owner, False)
                continue
            if not interface and not re.match(r"(public|protected)\b", line):
                continue
            line = re.sub(r"\b(unsafe|partial|synchronized)\s+", "", line)
            head = line.split("(")[0]
            kind = TYPE.search(head)
            if kind and "=" not in head:
                name = kind.group(2)
                inner = f"{owner}.{name}" if owner else name
                surface.add(owner or language, line)
                if kind.group(1) == "interface":
                    surface.closed.add(inner)
                if block:
                    read(*block, inner, kind.group(1) == "interface")
                continue
            owned = owner or language
            if re.search(r"\b(const|static final)\b", head) and "=" in line:
                surface.add(owned, line)
                continue
            arrow = "=>" in line
            line = re.split(r"\s*(?:=>|(?<![=!<>])=(?!=)(?![^(]*\)))", line)[0]
            line = re.sub(r"\)\s*:\s*(this|base)\b.*$", ")", line)
            if language == "dotnet" and "(" not in line and (arrow or block):
                body = code[block[0]:block[1]] if block else ""
                settable = re.search(r"(?<!private )(?<!internal )\b(set|init)\b\s*(;|\{|=>)", body)
                line += " { get; set; }" if settable else " { get; }"
            surface.add(owned, line)

    read(0, len(text), "", False)


def go(surface: Surface, text: str) -> None:
    code = blank(text)
    lines = code.split("\n")
    source = text.split("\n")
    i = 0
    while i < len(lines):
        line = lines[i]
        full = source[i][:len(line.rstrip())] if line.strip() else ""
        method = re.match(r"func \(\w+ (\*?)([A-Z]\w*)\) ([A-Z].*)$", line)
        function = re.match(r"func ([A-Z].*)$", line)
        if method or function:
            signature = (method.group(3) if method else function.group(1))
            signature = signature[:signature.index("{")] if "{" in signature else signature
            owner = f"{method.group(1)}{method.group(2)}" if method else "package"
            surface.add(owner, "func " + signature)
        block = re.match(r"type ([A-Z]\w*) (struct|interface) \{", line)
        if block:
            surface.add("package", f"type {block.group(1)} {block.group(2)}")
            fields = []
            i += 1
            while i < len(lines) and lines[i] != "}":
                if lines[i].strip():
                    fields.append(lines[i].strip())
                i += 1
            shown = [field for field in fields if re.match(r"[A-Z]", field)]
            for field in shown:
                surface.add(block.group(1), field)
            if block.group(2) == "interface" or (shown and len(shown) == len(fields)):
                surface.closed.add(block.group(1))
        elif re.match(r"type [A-Z]", line):
            surface.add("package", line)
        elif re.match(r"(const|var) [A-Z]", line):
            surface.add("package", full)
        elif re.match(r"(const|var) \($", line):
            word = line.split()[0]
            i += 1
            while i < len(lines) and lines[i] != ")":
                if re.match(r"\t[A-Z]", lines[i]):
                    surface.add("package", f"{word} {source[i][:len(lines[i].rstrip())]}")
                i += 1
        i += 1


def node(surface: Surface, text: str) -> None:
    code = blank(text)
    at = 0
    while True:
        found = re.compile(r"^export ", re.M).search(code, at)
        if not found:
            return
        start = found.end()
        brace = re.compile(r"[{;]").search(code, start)
        block = re.match(r"(class|interface|const) (\w+)", code[start:])
        if block and brace and code[brace.start()] == "{":
            end = block_end(code, brace.start())
            surface.add("module", source_of(text, code, start, brace.start()))
            at, depth = brace.end(), 0
            for i in range(brace.end(), end):
                depth += {"{": 1, "(": 1, "}": -1, ")": -1}.get(code[i], 0)
                if code[i] == ";" and depth == 0:
                    surface.add(block.group(2), source_of(text, code, at, i))
                    at = i + 1
            if block.group(1) == "interface":
                surface.closed.add(block.group(2))
            at = end
            continue
        depth, i = 0, start
        while code[i] != ";" or depth:
            depth += {"{": 1, "(": 1, "}": -1, ")": -1}.get(code[i], 0)
            i += 1
        surface.add("module", source_of(text, code, start, i))
        at = i


def python(surface: Surface, text: str) -> None:
    """The module's own names, and each class's methods, properties and the attributes its
    methods set on `self`, without a name that begins with an underscore. A constructor
    that takes the loaded library, `abi`, is the package's own and no program's."""

    def signature(function: ast.FunctionDef) -> str:
        return f"{function.name}({ast.unparse(function.args)})"

    for item in ast.parse(text).body:
        if isinstance(item, ast.FunctionDef) and not item.name.startswith("_"):
            surface.add("cavalry", "def " + signature(item))
        elif isinstance(item, ast.Assign):
            for target in item.targets:
                if isinstance(target, ast.Name) and not target.id.startswith("_"):
                    surface.add("cavalry", f"{target.id} = {ast.unparse(item.value)}")
        elif isinstance(item, ast.ClassDef) and not item.name.startswith("_"):
            surface.add("cavalry", f"class {item.name}({', '.join(ast.unparse(b) for b in item.bases)})")
            for member in item.body:
                if not isinstance(member, ast.FunctionDef):
                    continue
                dunder = re.fullmatch(r"__\w+__", member.name)
                if (dunder or not member.name.startswith("_")) and not (
                        member.name == "__init__" and [a.arg for a in member.args.args][1:2] == ["abi"]):
                    marks = "".join(f"@{ast.unparse(d)} " for d in member.decorator_list)
                    surface.add(item.name, f"{marks}def {signature(member)}")
                for part in ast.walk(member):
                    targets = part.targets if isinstance(part, ast.Assign) else []
                    for target in targets:
                        for leaf in ast.walk(target):
                            if (isinstance(leaf, ast.Attribute) and isinstance(leaf.ctx, ast.Store)
                                    and isinstance(leaf.value, ast.Name) and leaf.value.id == "self"
                                    and not leaf.attr.startswith("_")):
                                surface.add(item.name, f"self.{leaf.attr}")


# Each client's name as its users know it, the files that declare its public API, and what
# reads them.
CLIENTS = {
    "python": ("Python", r"clients/python/cavalry/__init__\.py", python),
    "node": ("Node", r"clients/node/index\.d\.ts", node),
    "go": ("Go", r"clients/go/(?!.*_test\.go$)[^/]+\.go", go),
    "jvm": ("Java", r"clients/jvm/src/.*\.java", lambda s, t: typed(s, t, "", "jvm")),
    "dotnet": (".NET", r"clients/dotnet/[^/]+\.cs", lambda s, t: typed(s, t, "", "dotnet")),
}


class Tree:
    """The repository's files, at a commit or, for None, as they are on disk."""

    def __init__(self, commit: str | None):
        self.commit = commit
        # `--others` too, so that a page not yet added is held as well.
        arguments = (["ls-tree", "-r", "--name-only", commit] if commit
                     else ["ls-files", "--cached", "--others", "--exclude-standard"])
        self.paths = sorted(set(git(*arguments).splitlines()))

    def read(self, path: str) -> str | None:
        if path not in self.paths:
            return None
        if self.commit:
            return git("show", f"{self.commit}:{path}")
        full = os.path.join(ROOT, path)
        if not os.path.exists(full):
            return None
        with open(full, encoding="utf-8") as file:
            return file.read()


def git(*arguments: str) -> str:
    done = subprocess.run(["git", "-C", ROOT, *arguments], capture_output=True, text=True)
    if done.returncode:
        sys.exit(f"lint-api: git {' '.join(arguments)} failed: {done.stderr.strip()}")
    return done.stdout


def surface_of(tree: Tree, client: str) -> Surface:
    name, pattern, read = CLIENTS[client]
    surface = Surface()
    for path in tree.paths:
        if re.fullmatch(pattern, path):
            text = tree.read(path)
            if text is not None:
                read(surface, text)
    if not surface.declarations:
        sys.exit(f"lint-api: no public declaration of the {name} client was found at "
                 f"{tree.commit or 'this tree'}; correct its pattern in scripts/lint-api.py")
    return surface


def name_of(declaration: str) -> str:
    """What a declaration declares, with its owner, to pair a changed one with what it is now."""
    owner, rest = declaration.split(": ", 1)
    before = re.split(r"[(={:;]", rest.replace("@property def", ""))[0].split()
    words = [word for word in before if re.match(r"[A-Za-z_]", word)]
    if rest.startswith(("const ", "var ", "type ")) and owner == "package":
        return f"{owner}: {words[1]}"
    return f"{owner}: {words[0] if owner[:1].isupper() and before and rest[:1].isupper() else words[-1]}"


def compare(base: Surface, now: Surface) -> list[str]:
    found = []
    added = now.declarations - base.declarations
    for gone in sorted(base.declarations - now.declarations):
        instead = sorted(new for new in added if name_of(new) == name_of(gone))
        found.append(f"`{gone}` is gone" if not instead else f"`{gone}` is now `{instead[0]}`")
    for new in sorted(added):
        owner = new.split(": ", 1)[0]
        if owner in base.closed and not any(name_of(new) == name_of(g) for g in base.declarations):
            found.append(f"`{new}` is new, in a type that a program makes or implements itself")
    return found


def page_version(text: str | None) -> str | None:
    found = re.match(r"# .*, version (\d+)\s*$", (text or "").split("\n", 1)[0])
    return found.group(1) if found else None


def pages(base: Tree, now: Tree) -> list[str]:
    found = []
    held = 0
    for path in base.paths:
        if re.fullmatch(r"spec/[^/]+\.md", path):
            was = page_version(base.read(path))
            if was is None:
                continue
            held += 1
            is_now = page_version(now.read(path))
            if is_now != was:
                found.append(f"{path}: version {was} is now {is_now or 'gone, or its first line names none'}")
    if not held:
        sys.exit(f"lint-api: no page of spec/ names a version at {base.commit}; "
                 "correct page_version in scripts/lint-api.py")
    return found


def workspace_version() -> tuple[int, int, int]:
    with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as file:
        found = re.search(r'^\[workspace\.package\][^\[]*?^version\s*=\s*"(\d+)\.(\d+)\.(\d+)', file.read(),
                          re.M | re.S)
    if not found:
        sys.exit("lint-api: Cargo.toml's [workspace.package] has no version")
    return tuple(int(part) for part in found.groups())


def release(version: tuple[int, int, int], tags: list[str], here: list[str]) -> str | None:
    """The newest release of the version's minor among `tags`, or None when `version` is
    the first. A tag at the commit that is read, one of `here`, is the release being cut
    and not one to compare it with. A preflight's tag is no release."""
    major, minor, patch = version
    patches = [int(found.group(1)) for found in
               (re.fullmatch(rf"v{major}\.{minor}\.(\d+)", tag) for tag in tags if tag not in here) if found]
    if patches:
        return f"v{major}.{minor}.{max(patches)}"
    # A later minor version may break the last one's API, so its first release has no
    # base. So does 0.1.0 at its own tag; anywhere else its tag is missing here.
    if patch == 0 and ((major, minor) != (0, 1) or f"v{major}.{minor}.0" in here):
        return None
    sys.exit(f"lint-api: no tag v{major}.{minor}.* but this commit's own is in this checkout, so there is no release "
             "to compare with; run `git fetch --tags origin`, then this again")


def main(argv: list[str]) -> int:
    if len(argv) == 2 and argv[0] == "--print" and argv[1] in CLIENTS:
        print("\n".join(sorted(surface_of(Tree(None), argv[1]).declarations)))
        return 0
    if argv and (len(argv) != 2 or argv[0] != "--base"):
        print(__doc__, file=sys.stderr)
        return 2
    base_name = argv[1] if argv else release(
        workspace_version(), git("tag", "--list").split(), git("tag", "--points-at", "HEAD").split())
    if base_name is None:
        print("lint-api: this tree is the first release of its minor version, which may break the last one's API")
        return 0
    base, now = Tree(base_name), Tree(None)
    found = pages(base, now)
    count = 0
    for client, (name, _, _) in CLIENTS.items():
        was = surface_of(base, client)
        count += len(was.declarations)
        found += [f"the {name} client: {line}" for line in compare(was, surface_of(now, client))]
    if not found:
        print(f"lint-api: the versions of spec/ and {count} public declarations of the {len(CLIENTS)} clients "
              f"are those of {base_name}")
        return 0
    for line in found:
        print(f"lint-api: {line}", file=sys.stderr)
    print(f"lint-api: {len(found)} change(s) since {base_name} that no patch release carries: \"A 0.1.x release moves "
          "the version of no `spec/` page\" and \"breaks no public API of the `cavalry` crate or of a client\" "
          "(docs/decisions/0195-*.md, \"What 0.1.x promises\"). Keep the old declaration beside the new one, or "
          "release the change as the next minor version: raise the workspace's version in Cargo.toml in the same "
          "pull request, after which no patch of the old one is cut from master", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
