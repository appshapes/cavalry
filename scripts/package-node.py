#!/usr/bin/env python3
"""The Node client's package, `@appshapes/cavalry`, packed with the addon inside and
installed as a user installs it (work item 485; clients/node/README.md, "The package").
`scripts/package.sh` runs it after the driver is up, with CAVALRY_DIR set, so `just
package` does, on Linux at the floor (ADR 0178) for every pull request and every commit
on `master`.

The package holds the addon of each platform under `prebuilds/<platform>-<arch>/`, and
`index.js` loads the one for the platform it runs on. The addon links `cavalry-ffi`'s
static library, so it is the one native file. Nothing runs at install: no `node-gyp`, no
compiler, no download. The gate packs the runner's own platform. The release packs both
platforms' addons into the one tarball with `gather` (ADR 0198).

Steps, each a check that fails the gate:

1. Node and npm are on the path, and their versions are printed. The addon is built
   with npm's own node-gyp (`npm run build` in clients/node) against the headers Node
   ships with, so nothing is downloaded, and linked with target/release's static
   library. Its platform is read from its own ELF or Mach-O header
   (`scripts/package-dotnet.py`), and must be the one Node names. On Linux, it must
   need no glibc newer than 2.28 (`scripts/glibc-floor.py`); on macOS, it must load on
   macOS 11 (`otool -l`).
2. The package is packed by `npm pack` from a copy of clients/node's committed files,
   the repository's LICENSE and THIRD-PARTY-NOTICES.txt (ADR 0195), and
   `prebuilds/<platform>-<arch>/cavalry_addon.node`. The
   tarball holds exactly those, and its manifest is the committed one: the ruled name,
   the workspace's version, not private, and no install script.
3. It is installed into a new project outside the checkout, from the tarball alone
   (`npm install --offline`, a cache of its own). npm must record no install script for
   it. The client README's example, with `require("./clients/node")` made
   `require("@appshapes/cavalry")`, is run there against the driver, and must print the
   line the README promises. The addon Node loaded must be the package's own, under
   `node_modules/@appshapes/cavalry/prebuilds/`.
4. The control: the same package without its prebuilds, installed and run the same way.
   It must fail with the client's error that names the places it tried and the
   README's anchor. If it passed, an addon would be reachable by some other path, and
   step 3 would have proven nothing.

`check <tarball>` is steps 3 and 4 on a tarball packed elsewhere, on the platform this runs
on: the release runs it on each platform on the tarball `gather <natives> <directory>`
packed from a natives directory of both platforms' addons (`scripts/natives.py`). The
control is the tarball itself with its addons taken out.

Usage: python3 scripts/package-node.py [gather <natives> <directory> | check <tarball>].
Nothing is published, and nothing comes from a
registry. Python 3.9 standard library and the runner's Node and npm (ADR 0003).
"""

from __future__ import annotations

import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CLIENT = os.path.join(ROOT, "clients", "node")
NAME = "@appshapes/cavalry"
ADDON = "cavalry_addon.node"
BUILT = os.path.join(CLIENT, "build", "Release", ADDON)
HELP = "see clients/node/README.md#the-package"
STEP_SECONDS = 300
# The oldest macOS the package's addon loads on (README, "Where it runs").
MACOS_FLOOR = (11, 0)
# The files of clients/node that the package holds, as package.json's `files` names them,
# and the two npm adds of itself.
COMMITTED = ("package.json", "index.js", "index.d.ts", "README.md")
# The repository's files the package carries: its licence, and the notices of the crates
# its addon is linked from and of Node's N-API headers (ADR 0195).
CARRIED = ("LICENSE", "THIRD-PARTY-NOTICES.txt")
# The runtime identifier a library's header gives (scripts/package-dotnet.py), as Node
# names the platform: `${process.platform}-${process.arch}`.
NODE_PLATFORM = {"linux-x64": "linux-x64", "linux-arm64": "linux-arm64", "osx-arm64": "darwin-arm64",
                 "osx-x64": "darwin-x64"}


def fail(what):
    print(f"package: node: {what}", file=sys.stderr)
    sys.exit(1)


def module(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(ROOT, *path))
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def run(arguments, what, cwd=None, env=None):
    try:
        result = subprocess.run(arguments, cwd=cwd, env=env, capture_output=True, text=True, timeout=STEP_SECONDS)
    except subprocess.TimeoutExpired:
        fail(f"{what} did not finish in {STEP_SECONDS} s: `{' '.join(arguments)}`")
    if result.returncode != 0:
        fail(f"{what} failed, exit {result.returncode}: `{' '.join(arguments)}` printed "
             f"{(result.stdout + result.stderr).strip()!r}")
    return result.stdout


def readme():
    with open(os.path.join(CLIENT, "README.md"), encoding="utf-8") as f:
        return f.read()


def example(text):
    """The README's example program, the body of its `node - <<'JS'` block, and the line
    the README says it prints."""
    program = re.search(r"^node - <<'JS'\n(.*?)^JS$", text, flags=re.M | re.S)
    line = re.search(r"^You will see `([^`]+)`\.$", text, flags=re.M)
    if program is None or line is None:
        fail(f"clients/node/README.md's Example has no `node - <<'JS'` block, or no line \"You will see `...`.\" "
             f"after it; {HELP}")
    body = program.group(1)
    if body.count('require("./clients/node")') != 1:
        fail(f"the README's example does not require \"./clients/node\" once, which the installed program "
             f"replaces with \"{NAME}\"; {HELP}")
    return body.replace('require("./clients/node")', f'require("{NAME}")'), line.group(1)


def members_wanted(platforms):
    """What the tarball must hold, under npm's `package/`, with the addon of each of
    `platforms`, as Node names them."""
    wanted = {f"package/{name}" for name in COMMITTED} | {f"package/{name}" for name in CARRIED}
    return wanted | {f"package/prebuilds/{platform}/{ADDON}" for platform in platforms}


def check_manifest(manifest, version):
    """What the packed package.json must say; the findings, if any."""
    findings = []
    if manifest.get("name") != NAME:
        findings.append(f"its name is {manifest.get('name')!r}, not {NAME!r}, the name the owner ruled")
    if manifest.get("version") != version:
        findings.append(f"its version is {manifest.get('version')!r}, not the workspace's {version!r}")
    if manifest.get("private"):
        findings.append("it is private, which npm refuses to publish")
    scripts = manifest.get("scripts") or {}
    for hook in ("preinstall", "install", "postinstall"):
        if hook in scripts:
            findings.append(f"it has {'an' if hook == 'install' else 'a'} {hook} script, {scripts[hook]!r}: "
                            f"nothing runs at install")
    if manifest.get("gypfile") is not False:
        findings.append("its gypfile is not false, so npm may add `node-gyp rebuild` as its install script")
    if (manifest.get("publishConfig") or {}).get("access") != "public":
        findings.append("its publishConfig.access is not \"public\", which a scoped package needs")
    return findings


def minos(listing):
    """The oldest macOS a Mach-O file loads on, from `otool -l`'s LC_BUILD_VERSION, as a
    tuple; None when the listing names none."""
    found = re.search(r"^\s*minos (\d+)\.(\d+)", listing, flags=re.M)
    return (int(found.group(1)), int(found.group(2))) if found else None


def at_the_floor(addon=None):
    """On Linux, the addon must need no glibc newer than the floor, 2.28, which the README
    promises for the package (ADR 0178): read as scripts/package-jvm.py reads the library,
    with objdump and scripts/glibc-floor.py. On macOS, it must load on macOS 11, which the
    README's table promises and binding.gyp's MACOSX_DEPLOYMENT_TARGET asks for: node-gyp
    takes Node's own, 13.5 for Node 24, when nothing says otherwise. `addon` is the built
    one unless a natives directory's is named; `gather` reads its own platform's this way."""
    addon = addon or BUILT
    if sys.platform == "darwin":
        oldest = minos(run(["otool", "-l", addon], "otool's reading of the addon's load commands"))
        if oldest is None or oldest > MACOS_FLOOR:
            fail(f"{addon} loads on macOS {'.'.join(map(str, oldest)) if oldest else '(no minos found)'} and later, "
                 f"and the package promises macOS {MACOS_FLOOR[0]}: keep MACOSX_DEPLOYMENT_TARGET at 11.0 in "
                 f"clients/generate_node.py's binding.gyp; {HELP}")
        return
    if not sys.platform.startswith("linux"):
        return
    if shutil.which("objdump") is None:
        fail(f"objdump is not installed, and it reads the glibc version the addon needs; install binutils, or "
             f"build at the floor with scripts/floor.sh, whose image has it; {HELP}")
    floor = module("glibc_floor", "scripts", "glibc-floor.py")
    _, versions = floor.read(run(["objdump", "-p", addon], "objdump's reading of the addon's version references"))
    try:
        newest = floor.newest(versions)
    except floor.FloorError as error:
        fail(f"{addon}: {error}")
    if newest is not None and newest > floor.FLOOR:
        fail(f"{addon} needs glibc {newest[0]}.{newest[1]}, and the package promises {floor.FLOOR[0]}.{floor.FLOOR[1]}: "
             f"build it at the floor, `scripts/floor.sh python3 scripts/package-node.py` after "
             f"`scripts/floor.sh cargo build --release -p cavalry-ffi --lib`; "
             f"see docs/how-to/build-a-native-artefact-at-the-floor.md")


def environment(work):
    """npm with a cache of its own and nothing from a registry."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("npm_config_")}
    env["npm_config_cache"] = os.path.join(work, "npm-cache")
    env["npm_config_audit"] = "false"
    env["npm_config_fund"] = "false"
    env["npm_config_update_notifier"] = "false"
    return env


def node_headers():
    """The directory Node was installed in, when it holds Node's own headers, which
    node-gyp then builds against without a download; else None."""
    prefix = os.path.dirname(os.path.dirname(os.path.realpath(shutil.which("node"))))
    return prefix if os.path.isfile(os.path.join(prefix, "include", "node", "node_api.h")) else None


def pack(work, stage, addons, version, env):
    """A tarball packed by npm from the committed files, with each addon of `addons`,
    {rid: path}, under `prebuilds/` as Node names its platform."""
    os.makedirs(stage)
    for name in COMMITTED:
        shutil.copy2(os.path.join(CLIENT, name), stage)
    for name in CARRIED:
        if not os.path.isfile(os.path.join(ROOT, name)):
            fail(f"{name} is not at the repository's root, and the package carries it; "
                 f"{'`python3 scripts/notices.py` writes it (ADR 0195)' if name != 'LICENSE' else 'restore it from git'}")
        shutil.copy2(os.path.join(ROOT, name), stage)
    for rid, addon in addons.items():
        os.makedirs(os.path.join(stage, "prebuilds", NODE_PLATFORM[rid]))
        shutil.copy2(addon, os.path.join(stage, "prebuilds", NODE_PLATFORM[rid], ADDON))
    out = os.path.join(work, "packed-" + os.path.basename(stage))
    os.makedirs(out)
    run(["npm", "pack", "--pack-destination", out, "--loglevel=warn"], "npm pack", cwd=stage, env=env)
    tarballs = [f for f in os.listdir(out) if f.endswith(".tgz")]
    if len(tarballs) != 1:
        fail(f"npm pack left {tarballs} in {out}, not one tarball")
    tarball = os.path.join(out, tarballs[0])
    with tarfile.open(tarball) as archive:
        names = {m.name for m in archive.getmembers() if m.isfile()}
        manifest = json.load(archive.extractfile("package/package.json"))
    wanted = members_wanted(NODE_PLATFORM[rid] for rid in addons)
    if names != wanted:
        fail(f"{os.path.basename(tarball)} holds {sorted(names)}; it must hold {sorted(wanted)} and nothing else")
    findings = check_manifest(manifest, version)
    if findings:
        fail(f"the packed package.json: {'; '.join(findings)}; {HELP}")
    with tarfile.open(tarball) as archive:
        for rid, addon in addons.items():
            with open(addon, "rb") as f:
                if archive.extractfile(f"package/prebuilds/{NODE_PLATFORM[rid]}/{ADDON}").read() != f.read():
                    fail(f"{os.path.basename(tarball)}'s prebuilds/{NODE_PLATFORM[rid]}/{ADDON} is not {addon}")
    return tarball


def without_prebuilds(tarball, directory):
    """A copy of the tarball under the same name with every addon taken out: the control's
    package, made from the package itself."""
    os.makedirs(directory)
    copy = os.path.join(directory, os.path.basename(tarball))
    with tarfile.open(tarball) as source, tarfile.open(copy, "w:gz") as target:
        for member in source.getmembers():
            if not member.name.startswith("package/prebuilds/"):
                target.addfile(member, source.extractfile(member) if member.isfile() else None)
    return copy


def install(work, project, tarball, env):
    """A new project outside the checkout, with the package installed from the tarball."""
    os.makedirs(project)
    with open(os.path.join(project, "package.json"), "w", encoding="utf-8") as f:
        json.dump({"name": "cavalry-package-check", "version": "1.0.0", "private": True}, f)
    run(["npm", "install", "--offline", "--loglevel=warn", tarball], "npm install of the tarball",
        cwd=project, env=env)
    with open(os.path.join(project, "node_modules", ".package-lock.json"), encoding="utf-8") as f:
        entry = json.load(f)["packages"].get(f"node_modules/{NAME}") or {}
    if entry.get("hasInstallScript"):
        fail(f"npm recorded an install script for {NAME}: nothing is to run at install; {HELP}")


def check(tarball, work, env, program, expected):
    """Steps 3 and 4 of the gate, on a tarball packed here or by the release's `gather`,
    on the platform this runs on: installed into a new project as a user installs it, the
    README's example run, the addon loaded the package's own, and the control, the same
    tarball without its addons. The example runs against the driver CAVALRY_DIR names."""
    platform = run(["node", "-p", "process.platform + '-' + process.arch"], "node's platform").strip()
    with tarfile.open(tarball) as archive:
        if f"package/prebuilds/{platform}/{ADDON}" not in archive.getnames():
            fail(f"{os.path.basename(tarball)} holds no prebuilds/{platform}/{ADDON}, the addon of the platform this "
                 f"runs on; it holds {sorted(archive.getnames())}")

    # 3. Installed as a user installs it, and the README's example run.
    project = os.path.join(work, "project")
    install(work, project, tarball, env)
    with open(os.path.join(project, "example.js"), "w", encoding="utf-8") as f:
        f.write(program)
    result = subprocess.run(["node", "example.js"], cwd=project, env=env, capture_output=True, text=True,
                            timeout=STEP_SECONDS)
    if result.returncode != 0 or result.stdout.strip() != expected:
        fail(f"the README's example with the installed package exited {result.returncode} and printed "
             f"{result.stdout!r} and {result.stderr!r}, not {expected!r}")
    loaded = run(["node", "-e", f'require("{NAME}"); console.log(Object.keys(require.cache)'
                  f'.filter((k) => k.endsWith(".node")).join("\\n"))'], "the check of the addon loaded",
                 cwd=project, env=env).split()
    own = os.path.join(project, "node_modules", *NAME.split("/"), "prebuilds", platform, ADDON)
    if [os.path.realpath(p) for p in loaded] != [os.path.realpath(own)]:
        fail(f"Node loaded {loaded}, not the package's own addon, {own}")
    print(f"package: node: installed into a new project outside the checkout from the tarball alone, with no "
          f"install script; the README's example printed `{expected}`; the addon is the package's own, "
          f"prebuilds/{platform}")

    # 4. The control: the package with its addons taken out.
    control = without_prebuilds(tarball, os.path.join(work, "control"))
    bare = os.path.join(work, "bare")
    install(work, bare, control, env)
    with open(os.path.join(bare, "example.js"), "w", encoding="utf-8") as f:
        f.write(program)
    result = subprocess.run(["node", "example.js"], cwd=bare, env=env, capture_output=True, text=True,
                            timeout=STEP_SECONDS)
    for part in (f"cavalry: no addon for {platform}. Tried, in order:", "prebuilds", "build",
                 "clients/node/README.md#the-package"):
        if result.returncode == 0 or part not in result.stderr:
            fail(f"the package without its prebuilds did not fail with the client's error: {part!r} is not in "
                 f"{result.stderr!r} (exit {result.returncode})")
    print("package: node: the same package without its prebuilds fails as it must, with the client's error that "
          "lists the places it tried")


def version_of_workspace():
    with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as f:
        return module("generate_python_package", "clients", "generate_python_package.py").workspace_version(f.read())


def tools():
    for tool in ("node", "npm"):
        if shutil.which(tool) is None:
            fail(f"{tool} is not on the path: install Node 20 or later, whose npm comes with it, and run this again; "
                 f"{HELP}")
    print(f"package: node: Node {run(['node', '--version'], 'node --version').strip()} and npm "
          f"{run(['npm', '--version'], 'npm --version').strip()}, {os.path.realpath(shutil.which('node'))}")


def outside(work):
    work = os.path.realpath(work)
    if os.path.commonpath([work, os.path.realpath(ROOT)]) == os.path.realpath(ROOT):
        fail(f"the temporary directory, {work}, is inside the checkout, where the client's search for a "
             f"checkout's addon would find one; set TMPDIR to a directory outside it and run this again")
    return work


def main():
    arguments = sys.argv[1:]
    natives = module("natives", "scripts", "natives.py")
    if len(arguments) == 3 and arguments[0] == "gather":
        tools()
        try:
            addons = natives.read(arguments[1], "addon", release=True)
        except natives.NativesError as error:
            fail(f"{error}; {HELP}")
        for rid, addon in addons.items():
            if rid.startswith("linux-") == sys.platform.startswith("linux"):
                at_the_floor(addon)
        with tempfile.TemporaryDirectory(prefix="cavalry-package-node-") as work:
            work = outside(work)
            tarball = pack(work, os.path.join(work, "stage"), addons, version_of_workspace(), environment(work))
            os.makedirs(arguments[2], exist_ok=True)
            gathered = os.path.join(arguments[2], os.path.basename(tarball))
            shutil.copyfile(tarball, gathered)
        print(f"package: node: gathered {gathered}, {os.path.getsize(gathered)} bytes, with the addon of "
              f"{', '.join(NODE_PLATFORM[rid] for rid in natives.RELEASE)}; SHA-256 {natives.digest(gathered)}")
        return 0
    if len(arguments) == 2 and arguments[0] == "check":
        tools()
        if not os.environ.get("CAVALRY_DIR"):
            fail(f"CAVALRY_DIR is not set: the example runs against a running driver; {HELP}")
        program, expected = example(readme())
        with tempfile.TemporaryDirectory(prefix="cavalry-package-node-") as work:
            work = outside(work)
            check(os.path.abspath(arguments[1]), work, environment(work), program, expected)
        return 0
    if arguments:
        fail("usage: python3 scripts/package-node.py [gather <natives> <directory> | check <tarball>]")
    tools()
    if not os.environ.get("CAVALRY_DIR"):
        fail(f"CAVALRY_DIR is not set: the example runs against the driver that scripts/package.sh starts; {HELP}")
    version = version_of_workspace()
    program, expected = example(readme())

    with tempfile.TemporaryDirectory(prefix="cavalry-package-node-") as work:
        work = outside(work)
        env = environment(work)

        # 1. The addon, built against the library cargo built.
        headers = node_headers()
        build = ["npm", "run", "build", "--loglevel=warn"] + (["--", f"--nodedir={headers}"] if headers else [])
        run(build, "the addon's build, npm run build in clients/node", cwd=CLIENT, env=env)
        with open(BUILT, "rb") as f:
            head = f.read(64)
        dotnet = module("package_dotnet", "scripts", "package-dotnet.py")
        try:
            rid = dotnet.rid_of(head)
        except dotnet.NotALibrary as e:
            fail(f"{BUILT} is {e}")
        platform = run(["node", "-p", "process.platform + '-' + process.arch"], "node's platform").strip()
        if NODE_PLATFORM.get(rid) != platform:
            fail(f"{BUILT}'s header says {rid}, and this Node runs on {platform}: the addon would sit under a "
                 f"directory Node does not load it from")
        at_the_floor()
        print(f"package: node: built {ADDON} for {platform}, {os.path.getsize(BUILT)} bytes, with npm's own "
              f"node-gyp against {'the headers Node ships with' if headers else 'headers node-gyp fetched'}")

        # 2. The package.
        tarball = pack(work, os.path.join(work, "stage"), {rid: BUILT}, version, env)
        print(f"package: node: packed {os.path.basename(tarball)}, {os.path.getsize(tarball)} bytes, with "
              f"prebuilds/{platform}/{ADDON} inside, and the repository's LICENSE and THIRD-PARTY-NOTICES.txt; its "
              f"manifest is the committed one, {NAME} {version}, with no install script")

        # 3 and 4. What `check` runs.
        check(tarball, work, env, program, expected)
    return 0

if __name__ == "__main__":
    sys.exit(main())
