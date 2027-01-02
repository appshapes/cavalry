"""The JVM writer of clients/generate.py: `write_jvm(header)` returns the files of
`clients/jvm`, every one generated from the committed header (clients/README.md; ADR 0046,
card 208), except `example/Example.java`, the README's program, which is written by hand.

The library reaches the shared library through Java's foreign function and memory API
(`java.lang.foreign`, final since Java 22; the library takes Java 25, the long-term
release that holds it), so it has no dependency, no JNI and no build tool: `javac` and
`java` are the whole toolchain. `Abi.java` is the binding: the header's defines as
constants, a `StructLayout` per struct with the padding C's alignment gives it and a
constant per field offset, a downcall `MethodHandle` per function with its
`FunctionDescriptor` from the parameters' C types, bound in a static initializer that
first reads `cavalry_abi_version` and refuses a library of another version, and the
helpers the client's own code shares, `check`, `lastError`, `failed`, `string` and
`findLibrary`. The other files are the client's own code: `CavalryException`,
`HandlerException`, `FragmentHandler`, `EntryHandler`, `ReplyHandler`, `ServiceHandler`,
`Client`, `Publication`, `Subscription`, `CommittedLog`, `ClusterSession`,
`ClusterReplyValues`, `ClusterService`, `ClusterEntryValues`, `Header`,
`Image`, `Recording` and `Replay`, one public class per file as Java asks. The fragment
handler is reached through an upcall stub each subscription makes once from a method
handle bound to itself, so the ABI's `clientd` goes unused; a committed log, a cluster
session and a cluster service each make theirs in the same way, and a cluster service's
upcall passes the ABI the action its handler returned (ADR 0124). Python 3.9 standard
library only.
"""

from __future__ import annotations

import re

from generate_node import SCALARS, layout
from book import with_book

PACKAGE = "com.appshapes.cavalry"
JAVA_RELEASE = 25
JAVA_LAYOUT = {"int": "JAVA_INT", "int8_t": "JAVA_BYTE", "uint8_t": "JAVA_BYTE", "uint16_t": "JAVA_SHORT",
               "int32_t": "JAVA_INT", "int64_t": "JAVA_LONG", "size_t": "JAVA_LONG", "bool": "JAVA_BOOLEAN"}
JAVA_TYPE = {"int": "int", "int8_t": "byte", "uint8_t": "byte", "uint16_t": "short", "int32_t": "int",
             "int64_t": "long", "size_t": "long", "bool": "boolean", "void": "void"}
C_LIMITS = {"INT64_MAX": ("long", "Long.MAX_VALUE"), "INT64_MIN": ("long", "Long.MIN_VALUE"),
            "INT32_MAX": ("int", "Integer.MAX_VALUE"), "INT32_MIN": ("int", "Integer.MIN_VALUE"),
            "UINT8_MAX": ("int", "255"), "UINT16_MAX": ("int", "65535")}
# The functions bound with Linker.Option.critical, which lets a heap segment, a byte[]'s,
# cross the boundary while the call pins it: the ABI copies the bytes and returns at once,
# calls nothing back and blocks on nothing. A cluster session's offer and a cluster
# service's reply are a publication's offer underneath, and take a message the same way.
CRITICAL = ("cavalry_publication_offer", "cavalry_cluster_session_offer", "cavalry_cluster_service_reply")
# The per-message methods of the generated Java, which clients/lint.py reads.
PER_MESSAGE_JVM = ("Publication.tryClaim", "Publication.setReservedValue", "Publication.commit", "Publication.abort",
                   "Publication.offer", "Subscription.poll", "Subscription.onFragment", "CommittedLog.poll",
                   "CommittedLog.onEntry",
                   # A cluster session and a cluster service (ADR 0124), and the schedule and
                   # the cancel of a service's timer (ADR 0157).
                   "ClusterSession.offer", "ClusterSession.poll", "ClusterSession.onReply", "ClusterService.poll",
                   "ClusterService.reply", "ClusterService.scheduleTimer", "ClusterService.cancelTimer",
                   "ClusterService.onClusterEntry", "ClusterReplyValues.leadershipTermId",
                   "ClusterReplyValues.timestamp", "ClusterEntryValues.position",
                   "ClusterEntryValues.leadershipTermId", "ClusterEntryValues.timestamp",
                   "ClusterEntryValues.sessionId", "ClusterEntryValues.type", "ClusterEntryValues.leaderMemberId",
                   "ClusterEntryValues.timedOut", "ClusterEntryValues.correlationId", "Header.frameLength",
                   "Header.version", "Header.flags", "Header.type", "Header.termOffset", "Header.sessionId",
                   "Header.streamId", "Header.termId", "Header.reservedValue")


def java_name(define: str) -> str:
    """`CAVALRY_ERR_POLLING` as `ERR_POLLING`: the ABI's name without the prefix."""
    return define[len("CAVALRY_"):] if define.startswith("CAVALRY_") else define


def java_constant(value: str) -> tuple[str, str]:
    """(type, literal) for a define's value."""
    if value in C_LIMITS:
        return C_LIMITS[value]
    if value.startswith('"'):
        return "String", value
    if re.fullmatch(r"-?\d+", value) or re.fullmatch(r"0x[0-9a-fA-F]+", value):
        return "int", value
    if re.fullmatch(r"\(?-?\d+\)?", value):
        return "int", value.strip("()")
    raise SystemExit(f"generate_jvm: cannot read the define's value {value!r}")


def value_layout(ctype: str, header) -> str:
    t = " ".join(ctype.split())
    if t.endswith("*") or t in [cb.name for cb in header.callbacks]:
        return "ADDRESS"
    if t in JAVA_LAYOUT:
        return JAVA_LAYOUT[t]
    raise SystemExit(f"generate_jvm: no layout for {t!r}")


def java_type(ctype: str, header) -> str:
    t = " ".join(ctype.split())
    if t.endswith("*") or t in [cb.name for cb in header.callbacks]:
        return "MemorySegment"
    if t in JAVA_TYPE:
        return JAVA_TYPE[t]
    raise SystemExit(f"generate_jvm: no Java type for {t!r}")


def struct_layouts(header) -> tuple[str, str]:
    """The `StructLayout` constants, nested structs first, with the padding C's alignment
    gives each, and a `long` constant per field offset."""
    lay = layout(header)
    done: list[str] = []
    lines = []
    offsets = []

    def one(name):
        if name in done:
            return
        struct = next(s for s in header.structs if s.name == name)
        parts = []
        cur = 0
        for f in struct.fields:
            field = lay[name]["fields"][f.name]
            if field["kind"] == "pointer":
                part, size = "ADDRESS", 8
            elif isinstance(field["kind"], tuple):
                inner = field["kind"][1]
                one(inner)
                part, size = inner, lay[inner]["size"]
            else:
                part, size = JAVA_LAYOUT[field["kind"]], SCALARS[field["kind"]][0]
            if field["offset"] > cur:
                parts.append(f"MemoryLayout.paddingLayout({field['offset'] - cur})")
            parts.append(f'{part}.withName("{f.name}")')
            cur = field["offset"] + size
            offsets.append(f"    static final long {name}_{f.name} = {field['offset']};")
        if lay[name]["size"] > cur:
            parts.append(f"MemoryLayout.paddingLayout({lay[name]['size'] - cur})")
        lines.append(f"    static final StructLayout {name} = MemoryLayout.structLayout(\n        "
                     + ",\n        ".join(parts) + ");")
        done.append(name)

    for s in header.structs:
        one(s.name)
    return "\n".join(lines), "\n".join(offsets)


def handles(header) -> tuple[str, str]:
    """The `static final MethodHandle` fields and their bindings, `cavalry_abi_version` first,
    bound before the version check, and every other function after it."""
    fields = []
    bindings = []
    for fn in header.functions:
        fields.append(f"    static final MethodHandle {fn.name};")
        ret = " ".join(fn.ret.split())
        args = ", ".join(value_layout(p.type, header) for p in fn.params)
        if ret == "void":
            descriptor = f"FunctionDescriptor.ofVoid({args})"
        else:
            descriptor = f"FunctionDescriptor.of({value_layout(ret, header)}{', ' + args if args else ''})"
        options = ", Linker.Option.critical(true)" if fn.name in CRITICAL else ""
        bindings.append(f'        {fn.name} = LINKER.downcallHandle(LOOKUP.findOrThrow("{fn.name}"), {descriptor}{options});')
    version = next(b for b in bindings if "cavalry_abi_version" in b)
    others = "\n".join(b for b in bindings if b is not version)
    return "\n".join(fields), version + "\n@VERSION_CHECK@\n" + others


def write_jvm(header) -> dict[str, str]:
    defines = [(n, v) for n, v in header.defines if n != "CAVALRY_H"]
    if "CAVALRY_ABI_VERSION" not in dict(defines):
        raise SystemExit("generate_jvm: the header has no CAVALRY_ABI_VERSION, which the version check reads")
    constants = "\n".join(f"    public static final {java_constant(v)[0]} {java_name(n)} = {java_constant(v)[1]}; // {n}"
                          for n, v in defines)
    layouts, offsets = struct_layouts(header)
    fields, bindings = handles(header)
    bindings = bindings.replace("@VERSION_CHECK@", VERSION_CHECK)
    abi = (ABI.replace("@CONSTANTS@", constants).replace("@LAYOUTS@", layouts).replace("@OFFSETS@", offsets)
           .replace("@HANDLE_FIELDS@", fields).replace("@BINDINGS@", bindings).replace("@RELEASE@", str(JAVA_RELEASE)))
    abi = with_book(abi)
    base = f"src/{PACKAGE.replace('.', '/')}/"
    return {
        "pom.xml": POM.replace("@VERSION@", package_version()).replace("@RELEASE@", str(JAVA_RELEASE)),
        base + "Abi.java": abi,
        base + "CavalryException.java": CAVALRY_EXCEPTION,
        base + "HandlerException.java": HANDLER_EXCEPTION,
        base + "FragmentHandler.java": FRAGMENT_HANDLER,
        base + "EntryHandler.java": ENTRY_HANDLER,
        base + "ReplyHandler.java": REPLY_HANDLER,
        base + "ServiceHandler.java": SERVICE_HANDLER,
        base + "Client.java": CLIENT,
        base + "Publication.java": PUBLICATION,
        base + "Subscription.java": SUBSCRIPTION,
        base + "CommittedLog.java": COMMITTED_LOG,
        base + "ClusterSession.java": CLUSTER_SESSION,
        base + "ClusterReplyValues.java": CLUSTER_REPLY_VALUES,
        base + "ClusterService.java": CLUSTER_SERVICE,
        base + "ClusterEntryValues.java": CLUSTER_ENTRY_VALUES,
        base + "Header.java": HEADER,
        base + "Image.java": IMAGE,
        base + "Recording.java": RECORDING,
        base + "Replay.java": REPLAY,
    }


def package_version() -> str:
    """The workspace's version, which every client is released at, read from the root
    `Cargo.toml` as the Python package's is (`generate_python_package.workspace_version`)."""
    import os
    from generate_python_package import ROOT, workspace_version
    with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as f:
        return workspace_version(f.read())


# The jar's manifest for Maven (work item 484; ADR 0166; clients/jvm/README.md, "The
# package"): the coordinates ruled on work item 369, the licence, and nothing to build
# with, since the JDK's javac and jar build the jar. scripts/package-jvm.py puts it in the
# jar under META-INF/maven/, where Maven's own jars carry theirs.
POM = """<?xml version="1.0" encoding="UTF-8"?>
<!-- Generated by clients/generate.py jvm; do not edit by hand, `just lint` regenerates and
     compares (clients/README.md; clients/jvm/README.md). The coordinates and the licence of
     the jar com.appshapes:cavalry, which holds the client's classes and the native library;
     the JDK's javac and jar build it (scripts/package-jvm.py), and it has no dependency. -->
<project xmlns="http://maven.apache.org/POM/4.0.0"
         xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
         xsi:schemaLocation="http://maven.apache.org/POM/4.0.0 https://maven.apache.org/xsd/maven-4.0.0.xsd">
  <modelVersion>4.0.0</modelVersion>
  <groupId>com.appshapes</groupId>
  <artifactId>cavalry</artifactId>
  <version>@VERSION@</version>
  <packaging>jar</packaging>
  <name>Cavalry</name>
  <description>The JVM client of Cavalry, a brokerless, low-latency message transport: java.lang.foreign over its C ABI, with the native library inside.</description>
  <url>https://github.com/appshapes/cavalry</url>
  <licenses>
    <license>
      <name>Apache-2.0</name>
      <url>https://www.apache.org/licenses/LICENSE-2.0</url>
      <distribution>repo</distribution>
    </license>
  </licenses>
  <developers>
    <developer>
      <name>AppShapes</name>
      <organization>AppShapes</organization>
      <organizationUrl>https://github.com/appshapes</organizationUrl>
    </developer>
  </developers>
  <scm>
    <connection>scm:git:https://github.com/appshapes/cavalry.git</connection>
    <url>https://github.com/appshapes/cavalry</url>
  </scm>
  <properties>
    <maven.compiler.release>@RELEASE@</maven.compiler.release>
    <project.build.sourceEncoding>UTF-8</project.build.sourceEncoding>
  </properties>
</project>
"""

HEADING = """// Generated by clients/generate.py jvm from crates/cavalry-ffi/include/cavalry.h; do not
// edit by hand, `just lint` regenerates and compares (clients/README.md; clients/jvm/README.md).
package com.appshapes.cavalry;
"""

VERSION_CHECK = """        int found;
        try {
            found = (int) cavalry_abi_version.invokeExact();
        } catch (Throwable t) {
            throw new CavalryException("cavalry_abi_version", 0, "the call failed before any other was bound: " + t);
        }
        if (found != ABI_VERSION) {
            throw new CavalryException("cavalry_abi_version", ERR_ABI_VERSION, "the library at " + LIBRARY
                + " is ABI version " + found + " and this package was generated from a header of ABI version "
                + ABI_VERSION + "; build the library from the same checkout (cargo build --release -p cavalry-ffi"
                + " --lib) or regenerate the package from the library's header with python3 clients/generate.py jvm;"
                + " see @BOOK@reference/c-abi.html#versions-and-what-a-reader-rejects");
        }"""

ABI = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.Linker;
import java.lang.foreign.MemoryLayout;
import java.lang.foreign.MemorySegment;
import java.lang.foreign.StructLayout;
import java.lang.foreign.SymbolLookup;
import java.io.IOException;
import java.io.InputStream;
import java.lang.invoke.MethodHandle;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_BOOLEAN;
import static java.lang.foreign.ValueLayout.JAVA_BYTE;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;
import static java.lang.foreign.ValueLayout.JAVA_SHORT;

/**
 * The binding over the C ABI of spec/c-abi.md (clients/jvm/README.md): the header's
 * constants under the ABI's names without their prefix, a layout per struct, a downcall
 * handle per function, and the helpers the client's own code shares. Loading this class
 * finds the shared library ({@link #findLibrary}), reads {@code cavalry_abi_version}
 * before it binds any other function, and refuses a library of another ABI version with a
 * {@link CavalryException} that names both numbers. Java @RELEASE@. The restricted methods of the
 * API, which {@code --enable-native-access} admits at run time, are the binding's whole point,
 * so their compile-time warning is suppressed here and in the two classes that reinterpret a
 * segment or make an upcall stub.
 */
@SuppressWarnings("restricted")
public final class Abi {
    private Abi() {
    }

@CONSTANTS@

@LAYOUTS@

@OFFSETS@

    static final Linker LINKER = Linker.nativeLinker();
    static final Arena ARENA = Arena.global();
    static final Path LIBRARY = findLibrary();
    static final SymbolLookup LOOKUP = load(LIBRARY);

@HANDLE_FIELDS@

    static {
@BINDINGS@
    }

    /** The prefix of the directory a copy of the jar's library is made in, under
     * {@code java.io.tmpdir}: {@code cavalry-ffi-<pid>-<random>}. */
    static final String COPY_PREFIX = "cavalry-ffi-";

    /** This process's copy of the jar's library, made once and removed once it is loaded. */
    private static Path copied;

    /** The path the library was loaded from. For the library the jar holds, this is the
     * copy {@link #findLibrary} made, which is removed once it is loaded: the loaded library
     * stays mapped, and the name is gone. */
    public static Path library() {
        return LIBRARY;
    }

    /** The platform this JVM runs on, as the jar names its directories of libraries:
     * {@code linux-x64}, {@code linux-arm64}, {@code osx-x64} or {@code osx-arm64}, the
     * runtime identifiers .NET uses; null for another. */
    static String platform() {
        String os = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
        String arch = System.getProperty("os.arch", "").toLowerCase(Locale.ROOT);
        String system = os.contains("mac") ? "osx" : os.contains("linux") ? "linux" : null;
        String machine = arch.equals("amd64") || arch.equals("x86_64") ? "x64"
            : arch.equals("aarch64") || arch.equals("arm64") ? "arm64" : null;
        return system == null || machine == null ? null : system + "-" + machine;
    }

    /** The shared library, from the first of three places that holds one (ADR 0166;
     * clients/jvm/README.md, "The package"). The jar's own, at
     * {@code com/appshapes/cavalry/native/<platform>/libcavalry_ffi}, which is copied out to
     * a new directory of this process's under {@code java.io.tmpdir}, since the JVM loads a
     * library from a file and not from inside a jar; so a program that depends on the jar
     * loads the library it was built with whatever the environment says. Then
     * {@code CAVALRY_FFI_LIBRARY}, when it is set: a path, or a bare name with no directory
     * in it, which the system loader finds. Then {@code target/release/libcavalry_ffi} of the
     * checkout these classes sit in, which {@code cargo build --release -p cavalry-ffi --lib}
     * writes, found by walking up from the directory they were loaded from. When none holds
     * one, the error names every place it tried. */
    public static Path findLibrary() {
        String suffix = System.getProperty("os.name", "").toLowerCase(Locale.ROOT).contains("mac") ? ".dylib" : ".so";
        String name = "libcavalry_ffi" + suffix;
        String platform = platform();
        String resource = platform == null ? null : "native/" + platform + "/" + name;
        if (resource != null && Abi.class.getResource(resource) != null) {
            return copyOut(resource, name);
        }
        String set = System.getenv("CAVALRY_FFI_LIBRARY");
        if (set != null && !set.isEmpty()) {
            Path path = Paths.get(set);
            if (Files.isRegularFile(path) || path.getParent() == null) {
                return path;
            }
            throw new CavalryException("findLibrary", 0, "CAVALRY_FFI_LIBRARY is set to " + set + ", and no file is"
                + " there; the classes are not in a jar that holds a library for this platform. Set"
                + " CAVALRY_FFI_LIBRARY to the path of " + name + ", or unset it to load the one of the checkout"
                + " these classes sit in; see clients/jvm/README.md#the-package");
        }
        List<String> tried = new ArrayList<>();
        Path here;
        try {
            here = Paths.get(Abi.class.getProtectionDomain().getCodeSource().getLocation().toURI()).toAbsolutePath();
        } catch (Exception e) {
            here = Paths.get("").toAbsolutePath();
        }
        for (int up = 0; up < 8 && here != null; up++) {
            Path candidate = here.resolve("target").resolve("release").resolve(name);
            if (Files.exists(candidate)) {
                return candidate;
            }
            tried.add(candidate.toString());
            here = here.getParent();
        }
        throw new CavalryException("findLibrary", 0, name + " was not found. Tried, in order: "
            + (resource == null ? "no library of the jar's, since it holds none for os.name "
                + System.getProperty("os.name") + " and os.arch " + System.getProperty("os.arch")
                : "com/appshapes/cavalry/" + resource + " among these classes, where the jar com.appshapes:cavalry"
                + " holds it")
            + "; CAVALRY_FFI_LIBRARY, which is not set; and a checkout's build, at " + String.join(", ", tried)
            + ". Depend on the jar built for this platform, or build the library with"
            + " `cargo build --release -p cavalry-ffi --lib` in the checkout, or set CAVALRY_FFI_LIBRARY to its path;"
            + " see clients/jvm/README.md#the-package");
    }

    /** The jar's library copied out to a new directory of this process's own,
     * {@code cavalry-ffi-<pid>-<random>} under {@code java.io.tmpdir}, which only this user
     * may read or write, so no other user can put a file there before it is loaded. A
     * process makes one, and removes it once it is loaded ({@link #load}), or at once when
     * the copy itself fails; a later call returns the same path. Only a
     * process killed between the copy and the load leaves its directory, one file, for the
     * system's cleaner of temporary files: nothing here removes what another process made. */
    static synchronized Path copyOut(String resource, String name) {
        if (copied != null) {
            // Made once: once loaded, its name is removed and this stays the path it was loaded from.
            return copied;
        }
        Path temp = Paths.get(System.getProperty("java.io.tmpdir"));
        Path copy = null;
        try {
            Path directory = Files.createTempDirectory(temp, COPY_PREFIX + ProcessHandle.current().pid() + "-");
            copy = directory.resolve(name);
            try (InputStream in = Abi.class.getResourceAsStream(resource)) {
                Files.copy(in, copy);
            }
            copied = copy;
            return copy;
        } catch (IOException e) {
            if (copy != null) {
                remove(copy);
            }
            throw new CavalryException("findLibrary", 0, "the library the jar holds could not be copied out to a"
                + " new directory under " + temp + " for the JVM to load (" + e + "); start Java with"
                + " -Djava.io.tmpdir=<a directory this user may write and load code from>; see"
                + " clients/jvm/README.md#the-package");
        }
    }

    /** Removes this process's copy, the one file by its name and then its directory,
     * never recursively and never anything another process made. A step that fails leaves
     * the rest, for the system's cleaner of temporary files. */
    static void remove(Path copy) {
        try {
            Files.deleteIfExists(copy);
            Files.deleteIfExists(copy.getParent());
        } catch (IOException | RuntimeException e) {
            // Left for the system's cleaner of temporary files.
        }
    }

    /** Loads the library at {@code library}; a copy of the jar's is removed once it is
     * loaded, or once it could not be. A copy that cannot be loaded is most often in a
     * directory on a filesystem mounted {@code noexec}, which forbids loading code from it,
     * and the error says so and what to do. */
    static SymbolLookup load(Path library) {
        boolean copy = library.equals(copied);
        try {
            // A file is opened as it is, a name in the working directory included (ADR 0166:
            // a value that names a file behaves as before). A bare name that is no file
            // here is the system loader's to find.
            return library.getParent() == null && !Files.isRegularFile(library)
                ? SymbolLookup.libraryLookup(library.toString(), ARENA)
                : SymbolLookup.libraryLookup(library, ARENA);
        } catch (IllegalArgumentException e) {
            if (copy) {
                throw new CavalryException("findLibrary", 0, "the library the jar holds was copied to " + library
                    + " and could not be loaded (" + e.getMessage() + "): the usual cause is a directory on a"
                    + " filesystem mounted noexec, which forbids loading code from it, as java.io.tmpdir is on"
                    + " some hosts. Start Java with -Djava.io.tmpdir=<a directory that allows execution>; see"
                    + " clients/jvm/README.md#the-package");
            }
            throw e;
        } finally {
            if (copy) {
                remove(library);
            }
        }
    }

    /** The ABI's error code of this thread's last failed call ({@code cavalry_errcode}): what a
     * result code below zero, such as {@link #PUBLICATION_ERROR}, or a poll's -1 stands for. */
    public static int errcode() {
        try {
            return (int) cavalry_errcode.invokeExact();
        } catch (Throwable t) {
            throw failed("cavalry_errcode", t);
        }
    }

    /** The message of this thread's last failed call ({@code cavalry_errmsg}), or "". */
    public static String errmsg() {
        try {
            String message = string((MemorySegment) cavalry_errmsg.invokeExact());
            return message == null ? "" : message;
        } catch (Throwable t) {
            throw failed("cavalry_errmsg", t);
        }
    }

    /** The ABI version of the library this package loaded ({@code cavalry_abi_version}). */
    public static int libraryAbiVersion() {
        try {
            return (int) cavalry_abi_version.invokeExact();
        } catch (Throwable t) {
            throw failed("cavalry_abi_version", t);
        }
    }

    /** The library's own version, as {@code cavalry_version_full} gives it. */
    public static String version() {
        try {
            return string((MemorySegment) cavalry_version_full.invokeExact());
        } catch (Throwable t) {
            throw failed("cavalry_version_full", t);
        }
    }

    /** The check this class makes when it loads, with {@link #ABI_VERSION}: the library must be of
     * the ABI version the package was generated from, else a {@link CavalryException} with
     * {@link #ERR_ABI_VERSION} that names both numbers. */
    public static void checkAbiVersion(int expected) {
        int found = libraryAbiVersion();
        if (found != expected) {
            throw new CavalryException("cavalry_abi_version", ERR_ABI_VERSION, "the library at " + LIBRARY
                + " is ABI version " + found + " and this package was generated from a header of ABI version "
                + expected + "; build the library from the same checkout (cargo build --release -p cavalry-ffi"
                + " --lib) or regenerate the package from the library's header with python3 clients/generate.py jvm;"
                + " see @BOOK@reference/c-abi.html#versions-and-what-a-reader-rejects");
        }
    }

    /** The exception for a call that failed: the ABI's code and message. */
    static CavalryException lastError(String fn) {
        return new CavalryException(fn, errcode(), errmsg());
    }

    /** Throws {@link #lastError} when a call's result is not 0. */
    static void check(String fn, int result) {
        if (result != 0) {
            throw lastError(fn);
        }
    }

    /** The reader of a count or a length a caller gave, for a value below zero: it throws,
     * before the ABI is called. The ABI takes a count as a {@code size_t}, and a negative
     * {@code int} cast for it is a count near 2 ** 64: a claim of that many bytes, or a poll
     * with no limit, for a caller that asked for neither. A function tests its argument in
     * line and calls this only for a value below zero, so a count in range costs no call
     * (ADR 0164). */
    static void negative(String name, int value) {
        throw new IllegalArgumentException(name + ": an int from 0 to " + Integer.MAX_VALUE + " expected, a count or a "
            + "length, and " + value + " was given; the ABI would be passed another count, near 2 ** 64. Pass a count "
            + "that is not below zero. See clients/jvm/README.md#what-it-must-never-do");
    }

    /** What a {@code catch (Throwable)} around {@code invokeExact} rethrows: the exception as it
     * is when it is this package's own, else a {@link CavalryException} naming the call, which
     * a handle that was bound cannot raise at run time. */
    static RuntimeException failed(String fn, Throwable t) {
        if (t instanceof RuntimeException e) {
            return e;
        }
        if (t instanceof Error e) {
            throw e;
        }
        return new CavalryException(fn, 0, "the downcall failed: " + t);
    }

    /** The C string at a pointer the ABI returned, copied, or null for NULL. */
    static String string(MemorySegment pointer) {
        if (pointer == null || pointer.address() == 0) {
            return null;
        }
        return pointer.reinterpret(Integer.MAX_VALUE).getString(0);
    }
}
'''

CAVALRY_EXCEPTION = HEADING + r'''
/**
 * A call that is not a message failed: {@link #function()} is the ABI function, and
 * {@link #code()} and {@link #abiMessage()} are the ABI's ({@code cavalry_errcode},
 * {@code cavalry_errmsg}), the message naming what to do next and its docs anchor.
 */
public final class CavalryException extends RuntimeException {
    private static final long serialVersionUID = 1L;
    private final String function;
    private final int code;
    private final String abiMessage;

    public CavalryException(String function, int code, String abiMessage) {
        super(function + ": " + abiMessage + " (error " + code + ")");
        this.function = function;
        this.code = code;
        this.abiMessage = abiMessage;
    }

    public String function() {
        return function;
    }

    public int code() {
        return code;
    }

    public String abiMessage() {
        return abiMessage;
    }
}
'''

HANDLER_EXCEPTION = HEADING + r'''
/**
 * The handler threw during a poll, a subscription's fragment handler or, when
 * {@link #committedLog()} is true, a committed log's entry handler, or, when
 * {@link #cluster()} is "session", a cluster session's reply handler: {@link #fragments()} is
 * the count the poll returned once the ABI was done, of fragments, of entries or of replies,
 * or -1 when
 * the poll also stopped on a fault, which the {@code fault()} of the object that was polled
 * reads until its next poll; {@link #raised()} how many handler calls threw, and
 * {@link #getCause()} the first throwable, kept as thrown.
 *
 * <p>A cluster service's entry handler, {@link #cluster()} "service", is the one whose
 * failure stops its poll. The entry whose handler threw, or returned what is no action, was
 * aborted: it is not taken, the poll ended at it, and the next poll hands it over again.
 * {@link #fragments()} is then the count of entries the poll took before that entry,
 * {@link #raised()} is 1, and {@link #getCause()} is what the handler threw, or a
 * {@link CavalryException} with {@link Abi#ERR_CLUSTER_ACTION} and the ABI's message for
 * the value the handler returned.
 */
public final class HandlerException extends RuntimeException {
    private static final long serialVersionUID = 1L;
    private final int fragments;
    private final int raised;
    private final boolean committedLog;
    private final String cluster;

    public HandlerException(int fragments, int raised, Throwable cause) {
        this(fragments, raised, cause, false, null);
    }

    public HandlerException(int fragments, int raised, Throwable cause, boolean committedLog) {
        this(fragments, raised, cause, committedLog, null);
    }

    /** A cluster session's poll, {@code cluster} "session", or a cluster service's,
     * "service". */
    public HandlerException(int fragments, int raised, Throwable cause, String cluster) {
        this(fragments, raised, cause, false, cluster);
    }

    private HandlerException(int fragments, int raised, Throwable cause, boolean committedLog, String cluster) {
        super(describe(fragments, raised, cause, committedLog, cluster), cause);
        this.fragments = fragments;
        this.raised = raised;
        this.committedLog = committedLog;
        this.cluster = cluster;
    }

    /** The message: what the handler threw on, the fragments of a subscription's poll, the
     * entries of a committed log's or the replies of a cluster session's, and what to do. The
     * fault of a committed log's own image
     * is reported by one poll (clients/jvm/README.md, "The committed log"), so its message
     * names the log's own {@code fault()}. A cluster service's says that its entry was
     * aborted and comes again (clients/jvm/README.md, "The cluster service"). */
    private static String describe(int fragments, int raised, Throwable cause, boolean committedLog, String cluster) {
        if ("service".equals(cluster)) {
            String took = fragments < 0
                ? "in a poll that also stopped on a fault, which this ClusterService's fault() reads until its next poll"
                : "after the " + fragments + " " + (fragments == 1 ? "entry" : "entries") + " this poll took";
            return "the entry handler threw, or returned what is no action, " + took + ". Its entry was aborted: it is"
                + " not taken, the poll ended at it, and the next poll hands it over again. Fix the handler: what it"
                + " did, " + cause + ", is this exception's cause; every poll hands the entry over, and throws this,"
                + " until the handler takes it. See clients/jvm/README.md#the-exception";
        }
        boolean session = "session".equals(cluster);
        String one = session ? "reply" : committedLog ? "entry" : "fragment";
        String many = session ? "replies" : committedLog ? "entries" : "fragments";
        String delivered;
        if (fragments < 0) {
            delivered = session
                ? "the replies this poll handed over before it stopped on a fault, which this ClusterSession's fault()"
                    + " reads until its next poll"
                : committedLog
                ? "the entries this poll delivered before it stopped on a fault, which this CommittedLog's fault() reads"
                    + " until its next poll, and its faulted() from then on when the fault is the log's own image's"
                : "the fragments this poll delivered before it stopped on a fault, which Subscription.fault() reads";
        } else if (session) {
            delivered = "the " + fragments + " " + (fragments == 1 ? one : many) + " this poll handed over";
        } else if (committedLog) {
            delivered = "the " + fragments + " " + (fragments == 1 ? one : many) + " this poll delivered";
        } else {
            delivered = "the " + fragments + " fragment(s) this poll delivered";
        }
        return "the " + one + " handler threw on " + raised + " of " + delivered
            + "; every " + one + " reached the handler once, in order. Fix the handler: its first throwable, " + cause
            + ", is this exception's cause; polling again does not deliver these " + many + " again."
            + " See clients/jvm/README.md#the-exception";
    }

    public int fragments() {
        return fragments;
    }

    public int raised() {
        return raised;
    }

    /** Whether the poll was a committed log's, whose {@code fault()} then reads its fault. */
    public boolean committedLog() {
        return committedLog;
    }

    /** "session" when the poll was a cluster session's, "service" when it was a cluster
     * service's, whose entry was aborted and comes again, and null for a subscription's and
     * a committed log's. */
    public String cluster() {
        return cluster;
    }
}
'''

FRAGMENT_HANDLER = HEADING + r'''
import java.lang.foreign.MemorySegment;

/**
 * Receives each fragment a poll delivers: {@code body} is a segment into the log, valid for
 * the call, and {@code header} the frame's header, valid for the call.
 */
@FunctionalInterface
public interface FragmentHandler {
    void onFragment(MemorySegment body, Header header);
}
'''

ENTRY_HANDLER = HEADING + r'''
import java.lang.foreign.MemorySegment;

/**
 * Receives each entry a committed log's poll delivers: {@code body} and {@code header} as a
 * fragment's, and {@code position} the entry's position in the log.
 */
@FunctionalInterface
public interface EntryHandler {
    void onEntry(MemorySegment body, Header header, long position);
}
'''

REPLY_HANDLER = HEADING + r'''
import java.lang.foreign.MemorySegment;

/**
 * Receives each reply a cluster session's poll hands over: {@code body} is the reply's
 * payload, a segment into the log, valid for the call, and {@code reply} the reply's
 * values.
 */
@FunctionalInterface
public interface ReplyHandler {
    void onReply(MemorySegment body, ClusterReplyValues reply);
}
'''

SERVICE_HANDLER = HEADING + r'''
import java.lang.foreign.MemorySegment;

/**
 * Receives each committed entry a cluster service's poll hands over: {@code body} is a
 * session message's payload, a segment into the log, valid for the call, and of no bytes
 * for every other entry; {@code entry} is the entry's values; and {@code service} is the
 * service that was polled, for its {@link ClusterService#reply},
 * {@link ClusterService#scheduleTimer} and {@link ClusterService#cancelTimer}. What it returns is the
 * entry's action: {@link Abi#ACTION_CONTINUE} takes the entry and the poll goes on,
 * {@link Abi#ACTION_BREAK} takes it and ends the poll, and {@link Abi#ACTION_ABORT} leaves
 * it, ends the poll, and has the next poll hand it over again.
 */
@FunctionalInterface
public interface ServiceHandler {
    int onClusterEntry(MemorySegment body, ClusterEntryValues entry, ClusterService service);
}
'''

CLIENT = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;

import static java.lang.foreign.ValueLayout.ADDRESS;

/**
 * A client of one driver: {@code cavalry_init} over a context with this package's ABI
 * version. Every method that reaches the client's handle is {@code synchronized}, so
 * threads may share a client: an add, a command or a close holds the lock for its one
 * ABI call, which waits on the driver for up to 10 s, and the lock is never on a message's
 * path (clients/jvm/README.md, "Threads"). {@link #close()} is idempotent, and the client
 * is an {@link AutoCloseable} for try-with-resources.
 */
public final class Client implements AutoCloseable {
    private MemorySegment handle;
    private final String dir;
    private final long clientId;

    /** The driver at {@code CAVALRY_DIR}, or at its default directory. */
    public Client() {
        this(null);
    }

    /** The driver at {@code dir}, or, for null, at {@code CAVALRY_DIR} or the default directory:
     * {@code cavalry_context_init_v} with this package's ABI version, then {@code cavalry_init}. */
    public Client(String dir) {
        Abi.checkAbiVersion(Abi.ABI_VERSION);
        MemorySegment client;
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment out = arena.allocate(ADDRESS);
            Abi.check("cavalry_context_init_v", (int) Abi.cavalry_context_init_v.invokeExact(out, Abi.ABI_VERSION));
            MemorySegment context = out.get(ADDRESS, 0);
            try {
                if (dir != null) {
                    Abi.check("cavalry_context_set_dir",
                        (int) Abi.cavalry_context_set_dir.invokeExact(context, arena.allocateFrom(dir)));
                }
                Abi.check("cavalry_init", (int) Abi.cavalry_init.invokeExact(out, context));
                client = out.get(ADDRESS, 0);
            } finally {
                int ignored = (int) Abi.cavalry_context_close.invokeExact(context);
            }
            this.handle = client;
            this.dir = Abi.string((MemorySegment) Abi.cavalry_dir.invokeExact(client));
            this.clientId = (long) Abi.cavalry_client_id.invokeExact(client);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_init", t);
        }
    }

    /** The driver's directory. */
    public String dir() {
        return dir;
    }

    /** The id the driver gave this client. */
    public long clientId() {
        return clientId;
    }

    /** Whether the client is closed, by {@link #close()} or by the driver. */
    public synchronized boolean isClosed() {
        if (handle.address() == 0) {
            return true;
        }
        try {
            return (boolean) Abi.cavalry_is_closed.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_is_closed", t);
        }
    }

    /** 0 while open, else why the client closed, {@code Abi.CLOSED_*}. */
    public synchronized int closed() {
        if (handle.address() == 0) {
            return Abi.CLOSED_BY_USER;
        }
        try {
            return (int) Abi.cavalry_closed.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_closed", t);
        }
    }

    /** Closes the client and every handle it made. Idempotent. The handle is forgotten
     * whatever the ABI returns, but for one close: a close from inside the handler of a
     * cluster service whose poll holds this client, which the ABI refuses with
     * {@link Abi#ERR_POLLING} and which frees nothing (spec/c-abi.md, "Calls during a claim
     * or a poll"). It then throws the {@link CavalryException} and keeps the handle: the
     * client stays open, and the service's next poll and a close after the poll has
     * returned use it. */
    @Override
    public synchronized void close() {
        if (handle.address() == 0) {
            return;
        }
        int result;
        try {
            result = (int) Abi.cavalry_close.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_close", t);
        }
        if (result != 0) {
            CavalryException error = Abi.lastError("cavalry_close");
            if (error.code() == Abi.ERR_POLLING) {
                throw error;
            }
            handle = MemorySegment.NULL;
            throw error;
        }
        handle = MemorySegment.NULL;
    }

    /** One add through the client's handle, under the lock of the public method that calls it. */
    private MemorySegment add(String fn, java.lang.invoke.MethodHandle function, String channel, int streamId) {
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment out = arena.allocate(ADDRESS);
            Abi.check(fn, (int) function.invokeExact(out, handle, arena.allocateFrom(channel), streamId));
            return out.get(ADDRESS, 0);
        } catch (Throwable t) {
            throw Abi.failed(fn, t);
        }
    }

    /** Adds a publication on the channel and stream, waiting on the driver for up to 10 s. */
    public synchronized Publication addPublication(String channel, int streamId) {
        return new Publication(add("cavalry_add_publication", Abi.cavalry_add_publication, channel, streamId));
    }

    /** Adds a publication of its own session on the channel and stream. */
    public synchronized Publication addExclusivePublication(String channel, int streamId) {
        return new Publication(add("cavalry_add_exclusive_publication", Abi.cavalry_add_exclusive_publication, channel,
            streamId));
    }

    /** Adds a subscription on the channel and stream. */
    public synchronized Subscription addSubscription(String channel, int streamId) {
        return new Subscription(add("cavalry_add_subscription", Abi.cavalry_add_subscription, channel, streamId));
    }

    /** Starts recording the live publication on the channel and stream. */
    public synchronized Recording startRecording(String channel, int streamId) {
        return new Recording(add("cavalry_start_recording", Abi.cavalry_start_recording, channel, streamId));
    }

    /** Adds the destination channel, {@code cavalry:udp?endpoint=<host>:<port>}, to the
     *  publication's control channel, answered by the driver (ADR 0053). */
    public synchronized void addDestination(Publication publication, String channel) {
        destination("cavalry_add_destination", Abi.cavalry_add_destination, publication, channel);
    }

    /** Removes the destination channel, as it was added; one not there is removed by nothing. */
    public synchronized void removeDestination(Publication publication, String channel) {
        destination("cavalry_remove_destination", Abi.cavalry_remove_destination, publication, channel);
    }

    private void destination(String fn, java.lang.invoke.MethodHandle function, Publication publication, String channel) {
        try (Arena arena = Arena.ofConfined()) {
            Abi.check(fn, (int) function.invokeExact(handle, publication.handle(), arena.allocateFrom(channel)));
        } catch (Throwable t) {
            throw Abi.failed(fn, t);
        }
    }

    /** Stops the recording. */
    public synchronized void stopRecording(long recordingId) {
        try {
            Abi.check("cavalry_stop_recording", (int) Abi.cavalry_stop_recording.invokeExact(handle, recordingId));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_stop_recording", t);
        }
    }

    /** Truncates the recording to the position. */
    public synchronized void truncateRecording(long recordingId, long position) {
        try {
            Abi.check("cavalry_truncate_recording",
                (int) Abi.cavalry_truncate_recording.invokeExact(handle, recordingId, position));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_truncate_recording", t);
        }
    }

    /** Purges the recording's segments before the new start position. */
    public synchronized void purgeSegments(long recordingId, long newStartPosition) {
        try {
            Abi.check("cavalry_purge_segments",
                (int) Abi.cavalry_purge_segments.invokeExact(handle, recordingId, newStartPosition));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_purge_segments", t);
        }
    }

    /** Purges the recording. */
    public synchronized void purgeRecording(long recordingId) {
        try {
            Abi.check("cavalry_purge_recording", (int) Abi.cavalry_purge_recording.invokeExact(handle, recordingId));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_purge_recording", t);
        }
    }

    /** Replays {@code length} bytes of the recording from {@code position} onto the replay stream
     * of the channel; {@link Abi#NULL_POSITION} and {@link Abi#NULL_LENGTH} replay all of it. */
    public synchronized Replay startReplay(long recordingId, long position, long length, int replayStreamId, String channel) {
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment out = arena.allocate(ADDRESS);
            Abi.check("cavalry_start_replay", (int) Abi.cavalry_start_replay.invokeExact(out, handle, recordingId,
                position, length, replayStreamId, arena.allocateFrom(channel)));
            return new Replay(out.get(ADDRESS, 0));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_start_replay", t);
        }
    }

    /** Stops the replay session. */
    public synchronized void stopReplay(long replaySessionId) {
        try {
            Abi.check("cavalry_stop_replay", (int) Abi.cavalry_stop_replay.invokeExact(handle, replaySessionId));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_stop_replay", t);
        }
    }

    /** Opens the committed log of the cluster member on this client's driver at
     * {@code position}, 0 or the {@link CommittedLog#position()} an earlier log reached. Null
     * while the driver hosts no member that has a recording of its log, so a service started
     * before its member asks again (spec/cluster.md, "The service"; spec/c-abi.md,
     * "Functions", committed log). */
    public synchronized CommittedLog committedLog(long position) {
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment out = arena.allocate(ADDRESS);
            Abi.check("cavalry_committed_log", (int) Abi.cavalry_committed_log.invokeExact(out, handle, position));
            MemorySegment log = out.get(ADDRESS, 0);
            return log.address() == 0 ? null : new CommittedLog(log, this);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_committed_log", t);
        }
    }

    /** A committed log's close, under the client's lock: the ABI's result, with the thread's
     * error for the caller to read. After this client's own close the handle is null, and
     * the ABI frees the log and leaves the replay to the driver. */
    synchronized int closeCommittedLog(MemorySegment log) {
        try {
            return (int) Abi.cavalry_committed_log_close.invokeExact(log, handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_committed_log_close", t);
        }
    }

    /** Opens a session with a cluster: {@code members} is the members string the cluster's
     * members were started with, and {@code responseChannel} a channel of this host for the
     * cluster's answers, {@code cavalry:udp?endpoint=<host>:<port>}. Give each open session
     * a response channel of its own: two sessions with two clusters on one channel take each
     * other's replies, and nothing refuses the second (ADR 0230). The call returns once
     * the leader has opened the session, and waits for that for 20 s at most beyond its
     * adds, holding the client's lock as an add does. Its {@link CavalryException} has
     * {@link Abi#ERR_CLUSTER_MEMBERS}, {@link Abi#ERR_CLUSTER_REFUSED},
     * {@link Abi#ERR_CLUSTER_VERSION} or {@link Abi#ERR_CLUSTER_CONNECT_TIMEOUT}, a fault's
     * code, or the client's or the driver's (spec/cluster.md, "Sessions"; spec/c-abi.md,
     * "Functions", cluster session; ADR 0122). */
    public synchronized ClusterSession connectCluster(String members, String responseChannel) {
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment out = arena.allocate(ADDRESS);
            Abi.check("cavalry_connect_cluster", (int) Abi.cavalry_connect_cluster.invokeExact(out, handle,
                arena.allocateFrom(members), arena.allocateFrom(responseChannel)));
            return new ClusterSession(out.get(ADDRESS, 0));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_connect_cluster", t);
        }
    }

    /** Makes a cluster's service beside the member on this client's driver. It sends
     * nothing: the service's first poll opens the member's log. The service's poll and its
     * close are calls on this client. The poll is on every entry's path and takes no lock,
     * so from here until the service's close this client is used by the thread that polls
     * the service and by no other: give the program's other threads a {@code Client} of
     * their own (spec/cluster.md, "The service"; spec/c-abi.md, "Functions", cluster
     * service, and "Threads"; ADR 0123; ADR 0124). */
    public synchronized ClusterService clusterService() {
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment out = arena.allocate(ADDRESS);
            Abi.check("cavalry_cluster_service", (int) Abi.cavalry_cluster_service.invokeExact(out, handle));
            return new ClusterService(out.get(ADDRESS, 0), this);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service", t);
        }
    }

    /** The client's handle, for a cluster service's poll, which is a call on the client as
     * well as on the service and takes no lock: null after this client's own close, which
     * the ABI's poll then refuses. */
    MemorySegment handle() {
        return handle;
    }

    /** A cluster service's close, under the client's lock, as a committed log's: the ABI's
     * result, with the thread's error for the caller to read. After this client's own close
     * the handle is null, and the ABI frees the service and leaves what it held to the
     * driver. */
    synchronized int closeClusterService(MemorySegment service) {
        try {
            return (int) Abi.cavalry_cluster_service_close.invokeExact(service, handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_close", t);
        }
    }

    /** A service's snapshot: a call on this client, which the service's snapshot writes its
     * recording with, so under this client's lock; the ABI's result, with the thread's
     * error for the caller to read. */
    synchronized int snapshotClusterService(MemorySegment service, MemorySegment state, long length) {
        try {
            return (int) Abi.cavalry_cluster_service_snapshot.invokeExact(service, handle, state, length);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_snapshot", t);
        }
    }

    /** A service's start from its member's snapshot: a call on this client, under its lock;
     * the ABI's restored code, with the thread's error for the caller to read, and the
     * state's address and its length written through the two segments. */
    synchronized int restoreClusterService(MemorySegment service, MemorySegment state, MemorySegment length) {
        try {
            return (int) Abi.cavalry_cluster_service_restore.invokeExact(service, handle, state, length);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_restore", t);
        }
    }
}
'''

PUBLICATION = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_BOOLEAN;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/**
 * A publication: {@link #tryClaim} and {@link #offer} return the position after the frame or
 * a code below zero, never throwing; {@link #claim()} is the segment over the bytes the last
 * {@code tryClaim} reserved, from the one {@code cavalry_buffer_claim_t} this publication
 * keeps, set to null by {@link #commit}, {@link #abort} and {@link #close}.
 */
@SuppressWarnings("restricted")
public final class Publication implements AutoCloseable {
    /** The address space as one segment, made once and never handed out: a claim's segment is
     * the slice of it at the address the ABI filled in, one {@code asSlice} and so one object
     * per claim, and the caller sees the claimed bytes alone (clients/jvm/README.md, "The view
     * over a claimed slice"). */
    private static final MemorySegment EVERYTHING = MemorySegment.NULL.reinterpret(Long.MAX_VALUE);

    private MemorySegment handle;

    /** The handle, for the client's own commands that name this publication. */
    MemorySegment handle() {
        return handle;
    }
    private final MemorySegment claimStruct = Arena.ofAuto().allocate(Abi.cavalry_buffer_claim_t);
    private MemorySegment claim;
    private final String channel;
    private final long registrationId;
    private final int sessionId;
    private final int streamId;
    private final long maxPayloadLength;
    private final long maxMessageLength;
    private final boolean exclusive;

    Publication(MemorySegment handle) {
        this.handle = handle;
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment k = arena.allocate(Abi.cavalry_publication_constants_t);
            Abi.check("cavalry_publication_constants", (int) Abi.cavalry_publication_constants.invokeExact(handle, k));
            channel = Abi.string(k.get(ADDRESS, Abi.cavalry_publication_constants_t_channel));
            registrationId = k.get(JAVA_LONG, Abi.cavalry_publication_constants_t_registration_id);
            sessionId = k.get(JAVA_INT, Abi.cavalry_publication_constants_t_session_id);
            streamId = k.get(JAVA_INT, Abi.cavalry_publication_constants_t_stream_id);
            maxPayloadLength = k.get(JAVA_LONG, Abi.cavalry_publication_constants_t_max_payload_length);
            maxMessageLength = k.get(JAVA_LONG, Abi.cavalry_publication_constants_t_max_message_length);
            exclusive = k.get(JAVA_BOOLEAN, Abi.cavalry_publication_constants_t_is_exclusive);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_publication_constants", t);
        }
    }

    public String channel() {
        return channel;
    }

    public long registrationId() {
        return registrationId;
    }

    public int sessionId() {
        return sessionId;
    }

    public int streamId() {
        return streamId;
    }

    public long maxPayloadLength() {
        return maxPayloadLength;
    }

    public long maxMessageLength() {
        return maxMessageLength;
    }

    public boolean isExclusive() {
        return exclusive;
    }

    /** Claims {@code length} bytes: the position after the frame, with {@link #claim()} the
     * writable segment over them, or a result code below zero, which leaves the claim as it
     * was. One ABI call; the segment is the client's one object per sent message, a slice of
     * {@code EVERYTHING} at the claim's address read as a {@code long}, since reading it as
     * an {@code ADDRESS} would make a segment of length zero first (a pointer field is 8
     * bytes in every layout of this package). A {@code length} below zero throws
     * {@link IllegalArgumentException} before the ABI is called (README, "What it must never
     * do"). */
    public long tryClaim(int length) {
        if (length < 0) {
            Abi.negative("length", length);
        }
        try {
            long position = (long) Abi.cavalry_publication_try_claim.invokeExact(handle, (long) length, claimStruct);
            if (position >= 0) {
                claim = EVERYTHING.asSlice(claimStruct.get(JAVA_LONG, Abi.cavalry_buffer_claim_t_data),
                    claimStruct.get(JAVA_LONG, Abi.cavalry_buffer_claim_t_length));
            }
            return position;
        } catch (Throwable t) {
            throw Abi.failed("cavalry_publication_try_claim", t);
        }
    }

    /** The writable segment over the claimed bytes, valid until the commit or abort, or null. */
    public MemorySegment claim() {
        return claim;
    }

    /** Commits the claim: the position after the frame, or -1. */
    public long commit() {
        claim = null;
        try {
            return (long) Abi.cavalry_buffer_claim_commit.invokeExact(claimStruct);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_buffer_claim_commit", t);
        }
    }

    /** Aborts the claim, leaving padding: the position after the frame, or -1. */
    public long abort() {
        claim = null;
        try {
            return (long) Abi.cavalry_buffer_claim_abort.invokeExact(claimStruct);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_buffer_claim_abort", t);
        }
    }

    /** Sets the claimed frame's reserved value, any long: 0, or -1. */
    public int setReservedValue(long value) {
        try {
            return (int) Abi.cavalry_buffer_claim_set_reserved_value.invokeExact(claimStruct, value);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_buffer_claim_set_reserved_value", t);
        }
    }

    /** Publishes the message, a native segment or a heap one over an array: the position after
     * it, or a code below zero. The ABI copies the bytes before it returns. */
    public long offer(MemorySegment message) {
        try {
            return (long) Abi.cavalry_publication_offer.invokeExact(handle, message, message.byteSize());
        } catch (Throwable t) {
            throw Abi.failed("cavalry_publication_offer", t);
        }
    }

    /** The publication's position, or {@link Abi#NULL_POSITION}. */
    public long position() {
        try {
            return (long) Abi.cavalry_publication_position.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_publication_position", t);
        }
    }

    /** The position the publication may publish up to. */
    public long positionLimit() {
        try {
            return (long) Abi.cavalry_publication_position_limit.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_publication_position_limit", t);
        }
    }

    /** Whether a subscriber is connected. */
    public boolean isConnected() {
        try {
            return (boolean) Abi.cavalry_publication_is_connected.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_publication_is_connected", t);
        }
    }

    /** Whether the publication is closed. */
    public boolean isClosed() {
        if (handle.address() == 0) {
            return true;
        }
        try {
            return (boolean) Abi.cavalry_publication_is_closed.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_publication_is_closed", t);
        }
    }

    /** Closes the publication, aborting an outstanding claim. Idempotent; the handle is
     * forgotten whatever the ABI returns, and a call after it hands the ABI a null handle,
     * which it refuses with {@link Abi#ERR_NULL} ({@link Abi#PUBLICATION_ERROR} from
     * {@link #tryClaim} and {@link #offer}; the claim's calls answer -1 with
     * {@link Abi#ERR_NO_CLAIM}, since the close left no claim). The claim struct is zeroed
     * first: its {@code publication} field names this handle, which the close frees, and
     * the ABI reads that field on a commit, an abort or a reserved value, so a struct left
     * as the last claim filled it would hand the ABI freed memory (spec/c-abi.md, "Which
     * claim a struct names"). A zeroed struct names no publication, and the ABI answers
     * it without reading a handle. */
    @Override
    public void close() {
        if (handle.address() == 0) {
            return;
        }
        claim = null;
        claimStruct.fill((byte) 0);
        MemorySegment closing = handle;
        handle = MemorySegment.NULL;
        try {
            Abi.check("cavalry_publication_close", (int) Abi.cavalry_publication_close.invokeExact(closing));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_publication_close", t);
        }
    }
}
'''

SUBSCRIPTION = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.MemorySegment;
import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.MethodType;
import java.util.ArrayList;
import java.util.List;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/**
 * A subscription: {@link #poll} calls the handler for each fragment and returns the count,
 * throwing a {@link HandlerException} once the ABI has returned when a handler call threw,
 * every later fragment still having reached the handler. The handler is reached through an
 * upcall stub this subscription makes once from a method handle bound to itself.
 */
@SuppressWarnings("restricted")
public final class Subscription implements AutoCloseable {
    /** What the last poll stopped on: the code (0 for none), the session and the position. */
    public record Fault(int code, int sessionId, long position) {
    }

    private MemorySegment handle;
    private final Arena arena = Arena.ofShared();
    private MemorySegment stub;
    private final Header header;
    private FragmentHandler handler;
    private boolean polling;
    private long listing;
    private int raised;
    private Throwable first;
    private final String channel;
    private final long registrationId;
    private final int streamId;

    Subscription(MemorySegment handle) {
        this.handle = handle;
        this.header = new Header(arena);
        try {
            MethodHandle target = MethodHandles.lookup().findVirtual(Subscription.class, "onFragment",
                MethodType.methodType(void.class, MemorySegment.class, MemorySegment.class, long.class,
                    MemorySegment.class)).bindTo(this);
            stub = Abi.LINKER.upcallStub(target, FunctionDescriptor.ofVoid(ADDRESS, ADDRESS, JAVA_LONG, ADDRESS), arena);
        } catch (ReflectiveOperationException e) {
            arena.close();
            throw new CavalryException("cavalry_add_subscription", 0, "the upcall stub could not be made: " + e);
        }
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment k = scratch.allocate(Abi.cavalry_subscription_constants_t);
            Abi.check("cavalry_subscription_constants", (int) Abi.cavalry_subscription_constants.invokeExact(handle, k));
            channel = Abi.string(k.get(ADDRESS, Abi.cavalry_subscription_constants_t_channel));
            registrationId = k.get(JAVA_LONG, Abi.cavalry_subscription_constants_t_registration_id);
            streamId = k.get(JAVA_INT, Abi.cavalry_subscription_constants_t_stream_id);
        } catch (Throwable t) {
            arena.close();
            throw Abi.failed("cavalry_subscription_constants", t);
        }
    }

    public String channel() {
        return channel;
    }

    public long registrationId() {
        return registrationId;
    }

    public int streamId() {
        return streamId;
    }

    /** Delivers up to {@code fragmentLimit} fragments to the handler: one ABI call, the count it
     * returned (or -1, with {@link Abi#errcode()} saying why: {@link Abi#ERR_POLLING} for a poll
     * from inside a handler of this subscription, which the ABI refuses and which touches
     * nothing here), and a {@link HandlerException} when a handler call threw. A
     * {@code fragmentLimit} below zero throws {@link IllegalArgumentException} before the
     * ABI is called. */
    public int poll(FragmentHandler handler, int fragmentLimit) {
        if (fragmentLimit < 0) {
            Abi.negative("fragmentLimit", fragmentLimit);
        }
        if (polling) {
            try {
                return (int) Abi.cavalry_subscription_poll.invokeExact(handle, stub, MemorySegment.NULL, (long) fragmentLimit);
            } catch (Throwable t) {
                throw Abi.failed("cavalry_subscription_poll", t);
            }
        }
        listing++;
        this.handler = handler;
        polling = true;
        raised = 0;
        first = null;
        int count;
        try {
            count = (int) Abi.cavalry_subscription_poll.invokeExact(handle, stub, MemorySegment.NULL, (long) fragmentLimit);
        } catch (Throwable t) {
            polling = false;
            this.handler = null;
            throw Abi.failed("cavalry_subscription_poll", t);
        }
        polling = false;
        this.handler = null;
        if (raised == 0) {
            return count;
        }
        Throwable cause = first;
        first = null;
        throw new HandlerException(count, raised, cause);
    }

    /** The upcall the ABI reaches through the stub, once per fragment: the body as a segment
     * over the log's bytes, no copy, the subscription's one {@link Header} pointed at the
     * frame, and the handler called inside a catch that keeps its first throwable and counts
     * every one, so that no throwable unwinds through the ABI's frames and every fragment
     * of the poll reaches the handler (clients/jvm/README.md, "The exception"). */
    void onFragment(MemorySegment clientd, MemorySegment buffer, long length, MemorySegment frame) {
        MemorySegment body = buffer.reinterpret(length);
        header.set(frame);
        try {
            handler.onFragment(body, header);
        } catch (Throwable t) {
            raised++;
            if (first == null) {
                first = t;
            }
        } finally {
            header.clear();
        }
    }

    /** What the last poll stopped on. */
    public Fault fault() {
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment f = scratch.allocate(Abi.cavalry_fault_t);
            Abi.check("cavalry_subscription_fault", (int) Abi.cavalry_subscription_fault.invokeExact(handle, f));
            return new Fault(f.get(JAVA_INT, Abi.cavalry_fault_t_code), f.get(JAVA_INT, Abi.cavalry_fault_t_session_id),
                f.get(JAVA_LONG, Abi.cavalry_fault_t_position));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_subscription_fault", t);
        }
    }

    /** The count of polls and closes, which an image was taken under: an image that was taken
     * under another is refused ({@link Image}). */
    long listing() {
        return listing;
    }

    /** How many images the subscription has, or -1 where the ABI refuses the call: from
     * inside a handler of this subscription's own poll, with {@link Abi#ERR_POLLING} as
     * the thread's error, and after this subscription's own {@code close()}, with
     * {@link Abi#ERR_NULL}. */
    public int imageCount() {
        try {
            return (int) Abi.cavalry_subscription_image_count.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_subscription_image_count", t);
        }
    }

    /** The image at the index, with its constants copied now, or null for an index past the
     * count; valid until the next poll or close. An {@code index} below zero throws
     * {@link IllegalArgumentException} before the ABI is called. Where the ABI refuses the
     * call, from inside a handler of this subscription's own poll or after this
     * subscription's own {@code close()}, it throws {@link CavalryException}, as
     * {@link #images()} does: the ABI answers a refusal and an index past the count alike,
     * and a success clears no error, so the count is asked, and its refusal is the
     * answer. */
    public Image imageAt(int index) {
        if (index < 0) {
            Abi.negative("index", index);
        }
        MemorySegment pointer;
        try {
            pointer = (MemorySegment) Abi.cavalry_subscription_image_at_index.invokeExact(handle, (long) index);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_subscription_image_at_index", t);
        }
        if (pointer.address() != 0) {
            return new Image(pointer, this);
        }
        if (imageCount() < 0) {
            throw Abi.lastError("cavalry_subscription_image_count");
        }
        return null;
    }

    /** Every image, good until the next poll or close. Where the ABI refuses the count,
     * from inside a handler of this subscription's own poll or after this subscription's
     * own {@code close()}, it throws {@link CavalryException} with the ABI's code,
     * {@link Abi#ERR_POLLING} or {@link Abi#ERR_NULL}: a refusal is no empty list (README,
     * "What it must never do"). */
    public List<Image> images() {
        int count = imageCount();
        if (count < 0) {
            throw Abi.lastError("cavalry_subscription_image_count");
        }
        List<Image> images = new ArrayList<>(count);
        for (int i = 0; i < count; i++) {
            Image image = imageAt(i);
            if (image != null) {
                images.add(image);
            }
        }
        return images;
    }

    /** Whether a publisher is connected. */
    public boolean isConnected() {
        try {
            return (boolean) Abi.cavalry_subscription_is_connected.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_subscription_is_connected", t);
        }
    }

    /** Whether the subscription is closed. */
    public boolean isClosed() {
        if (handle.address() == 0) {
            return true;
        }
        try {
            return (boolean) Abi.cavalry_subscription_is_closed.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_subscription_is_closed", t);
        }
    }

    /** Closes the subscription and frees its upcall stub. Idempotent. A close from inside a
     * handler of this subscription's own poll is refused by the ABI with
     * {@link Abi#ERR_POLLING} and leaves the subscription open (spec/c-abi.md, "Calls during a
     * claim or a poll"): it then throws the {@link CavalryException} and keeps the handle and
     * the stub. After a close, {@link #poll} hands the ABI a null handle and a null stub, and
     * the ABI answers -1 with {@link Abi#ERR_NULL}. */
    @Override
    public void close() {
        if (handle.address() == 0) {
            return;
        }
        listing++;
        int result;
        try {
            result = (int) Abi.cavalry_subscription_close.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_subscription_close", t);
        }
        if (result != 0) {
            CavalryException error = Abi.lastError("cavalry_subscription_close");
            if (error.code() == Abi.ERR_POLLING) {
                throw error;
            }
            handle = MemorySegment.NULL;
            stub = MemorySegment.NULL;
            arena.close();
            throw error;
        }
        handle = MemorySegment.NULL;
        stub = MemorySegment.NULL;
        arena.close();
    }
}
'''

COMMITTED_LOG = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.MemorySegment;
import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.MethodType;
import java.util.Optional;
import java.util.OptionalLong;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/**
 * A service's read of a cluster's committed log, beside the member on the client's driver
 * (spec/cluster.md, "The service"): {@link #poll} calls the handler for each entry a quorum
 * has committed, in order and none at or past the member's commit position, with the entry's
 * position in the log, and returns the count, or the ABI's -1 when the poll stopped on a
 * fault, which {@link #fault()} reads until the next poll, throwing a
 * {@link HandlerException} once the ABI has returned when a handler call threw; the entry
 * was delivered and is not delivered again. {@link #position()} is the position after the
 * last entry delivered: where a service opens the log again. {@link #isEnded()} says when
 * to stop reading and what tells a whole end from a short one. The handler is reached
 * through an upcall stub this log makes once from a method handle bound to itself.
 */
@SuppressWarnings("restricted")
public final class CommittedLog implements AutoCloseable {
    private MemorySegment handle;
    private final Client client;
    private final Arena arena = Arena.ofShared();
    private MemorySegment stub;
    private final Header header;
    private EntryHandler handler;
    private boolean polling;
    private int raised;
    private Throwable first;
    private final int memberId;
    private final long recordingId;

    CommittedLog(MemorySegment handle, Client client) {
        this.handle = handle;
        this.client = client;
        this.header = new Header(arena);
        try {
            MethodHandle target = MethodHandles.lookup().findVirtual(CommittedLog.class, "onEntry",
                MethodType.methodType(void.class, MemorySegment.class, MemorySegment.class, long.class,
                    MemorySegment.class)).bindTo(this);
            stub = Abi.LINKER.upcallStub(target, FunctionDescriptor.ofVoid(ADDRESS, ADDRESS, JAVA_LONG, ADDRESS), arena);
        } catch (ReflectiveOperationException e) {
            abandon();
            throw new CavalryException("cavalry_committed_log", 0, "the upcall stub could not be made: " + e);
        } catch (RuntimeException e) {
            // The linker's own refusals, an IllegalCallerException among them.
            abandon();
            throw e;
        }
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment k = scratch.allocate(Abi.cavalry_committed_log_constants_t);
            Abi.check("cavalry_committed_log_constants", (int) Abi.cavalry_committed_log_constants.invokeExact(handle, k));
            memberId = k.get(JAVA_INT, Abi.cavalry_committed_log_constants_t_member_id);
            recordingId = k.get(JAVA_LONG, Abi.cavalry_committed_log_constants_t_recording_id);
        } catch (Throwable t) {
            // The log is closed first, whatever was thrown, an Error included, which
            // `Abi.failed` throws on. A CavalryException already holds the constants'
            // error, read when it was made, before this close set the thread's own.
            abandon();
            throw Abi.failed("cavalry_committed_log_constants", t);
        }
    }

    /** Closes a log this constructor cannot return: the log is open and no object will hold
     * it, so it is closed here, as the Go client closes one it cannot return, and the
     * arena with it. What the close answers is not the failure to report. */
    private void abandon() {
        try {
            client.closeCommittedLog(handle);
        } catch (RuntimeException ignored) {
            // The constructor's own failure is the one to report.
        } finally {
            handle = MemorySegment.NULL;
            arena.close();
        }
    }

    /** The id of the member whose log this is. */
    public int memberId() {
        return memberId;
    }

    /** The id of the member's recording of the log that this handle replays. */
    public long recordingId() {
        return recordingId;
    }

    /** Delivers up to {@code fragmentLimit} entries to the handler: one ABI call, the count it
     * returned (or -1, with {@link Abi#errcode()} saying why: a fault, which {@link #fault()}
     * reads until the next poll, or {@link Abi#ERR_POLLING} for a poll from inside a handler
     * of this log, which the ABI refuses and which touches nothing here), and a
     * {@link HandlerException} when a handler call threw, whose {@code fragments()} is that
     * count, -1 included. A fault code of {@link Abi#ERR_FAULT_IMAGE},
     * {@link Abi#ERR_FAULT_IMAGES_FULL} or {@link Abi#ERR_FAULT_IMAGE_REFUSED} is the one
     * report that the replay's image failed a check, could not join, or may have been
     * refused before it joined: the log is ended short of its entries, and the next poll
     * returns 0 and clears the fault here; {@link #faulted()} keeps it. An entry
     * whose handler call threw was delivered and is not delivered again:
     * {@link #position()} is past it, and past every entry this poll delivered after it. A
     * {@code fragmentLimit} below zero throws {@link IllegalArgumentException} before the
     * ABI is called. */
    public int poll(EntryHandler handler, int fragmentLimit) {
        if (fragmentLimit < 0) {
            Abi.negative("fragmentLimit", fragmentLimit);
        }
        if (polling) {
            try {
                return (int) Abi.cavalry_committed_log_poll.invokeExact(handle, stub, MemorySegment.NULL, (long) fragmentLimit);
            } catch (Throwable t) {
                throw Abi.failed("cavalry_committed_log_poll", t);
            }
        }
        this.handler = handler;
        polling = true;
        raised = 0;
        first = null;
        int count;
        try {
            count = (int) Abi.cavalry_committed_log_poll.invokeExact(handle, stub, MemorySegment.NULL, (long) fragmentLimit);
        } catch (Throwable t) {
            polling = false;
            this.handler = null;
            throw Abi.failed("cavalry_committed_log_poll", t);
        }
        polling = false;
        this.handler = null;
        if (raised == 0) {
            return count;
        }
        Throwable cause = first;
        first = null;
        throw new HandlerException(count, raised, cause, true);
    }

    /** The upcall the ABI reaches through the stub, once per entry: the body as a segment over
     * the log's bytes, no copy, the log's one {@link Header} pointed at the frame, the entry's
     * position, which the ABI gives for the header its own poll handed over, and the handler
     * called inside a catch that keeps its first throwable and counts every one, so that no
     * throwable unwinds through the ABI's frames and every entry of the poll reaches the
     * handler (clients/jvm/README.md, "The exception"). */
    void onEntry(MemorySegment clientd, MemorySegment buffer, long length, MemorySegment frame) {
        MemorySegment body = buffer.reinterpret(length);
        header.set(frame);
        try {
            handler.onEntry(body, header, entryPosition(frame));
        } catch (Throwable t) {
            raised++;
            if (first == null) {
                first = t;
            }
        } finally {
            header.clear();
        }
    }

    /** The entry's position in the log, from the header the poll handed over. The downcall
     * has a try of its own, so that the catch around the handler's call in
     * {@link #onEntry} holds no {@code invokeExact} and stays the one that counts what the
     * handler threw. */
    private static long entryPosition(MemorySegment frame) {
        try {
            return (long) Abi.cavalry_committed_log_entry_position.invokeExact(frame);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_committed_log_entry_position", t);
        }
    }

    /** What the last poll stopped on; its code is 0 when the last poll returned a count. A
     * poll that returns a count clears it, so read it after a poll that returned -1 and
     * before the next. */
    public Subscription.Fault fault() {
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment f = scratch.allocate(Abi.cavalry_fault_t);
            Abi.check("cavalry_committed_log_fault", (int) Abi.cavalry_committed_log_fault.invokeExact(handle, f));
            return new Subscription.Fault(f.get(JAVA_INT, Abi.cavalry_fault_t_code),
                f.get(JAVA_INT, Abi.cavalry_fault_t_session_id), f.get(JAVA_LONG, Abi.cavalry_fault_t_position));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_committed_log_fault", t);
        }
    }

    /** The position after the last entry delivered, or the position the log was opened at
     * before the first; -1 from inside a handler of this log's own poll. */
    public long position() {
        try {
            return (long) Abi.cavalry_committed_log_position.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_committed_log_position", t);
        }
    }

    /** The bound of the last poll: the highest commit position taken from the member's
     * counter, 0 before the first poll. */
    public long commitPosition() {
        try {
            return (long) Abi.cavalry_committed_log_commit_position.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_committed_log_commit_position", t);
        }
    }

    /** Whether this log has come to its end: no poll will deliver another entry. Stop reading
     * when it is true, not when a poll returns 0. The log delivered every entry it was owed
     * only when its three reports are all empty: {@link #failedAt()},
     * {@link #withdrawnAt()} and {@link #faulted()}. In every case what the log delivered
     * ends at {@link #position()}, where a service opens the log again. */
    public boolean isEnded() {
        try {
            return (boolean) Abi.cavalry_committed_log_is_ended.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_committed_log_is_ended", t);
        }
    }

    /** The position after the last frame the driver's replay of the member's recording played
     * before it failed, or empty for a log that is live, that ended because its member
     * closed or left the recording, or that ended whole at the stop of a recording below
     * the member's live one. No entry from that position on is delivered. The entries
     * below it may still be on their way when this first is a position, so read it once
     * {@link #isEnded()} is true. They have all been delivered by then unless the driver
     * withdrew the replay first, which it does 5 s after a replay ends, one that failed
     * included: {@link #withdrawnAt()} is then a position below this one, and the entries
     * from there on, those below this position among them, were not delivered either. What
     * the log delivered ends at {@link #position()}. */
    public OptionalLong failedAt() {
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment position = scratch.allocate(JAVA_LONG);
            boolean failed = (boolean) Abi.cavalry_committed_log_failed_at.invokeExact(handle, position);
            return failed ? OptionalLong.of(position.get(JAVA_LONG, 0)) : OptionalLong.empty();
        } catch (Throwable t) {
            throw Abi.failed("cavalry_committed_log_failed_at", t);
        }
    }

    /** The position at which the entries this log was not given begin, when the driver
     * withdrew the replay before the polls had read it to its end, or empty. The driver keeps
     * a replay 5 s after it ends and then withdraws it, read or not: a service that did not
     * poll for that long after its member closed or left the log, or whose handler took that
     * long, ends so, and so does a log on a recording below the member's live one while the
     * member's commit position stays below that recording's stop for that long. The entries
     * from that position on were played and not delivered. A replay that failed is withdrawn
     * in the same way: {@link #failedAt()} is then a position too, and this one is the lower.
     * Read it once {@link #isEnded()} is true. */
    public OptionalLong withdrawnAt() {
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment position = scratch.allocate(JAVA_LONG);
            boolean withdrawn = (boolean) Abi.cavalry_committed_log_withdrawn_at.invokeExact(handle, position);
            return withdrawn ? OptionalLong.of(position.get(JAVA_LONG, 0)) : OptionalLong.empty();
        } catch (Throwable t) {
            throw Abi.failed("cavalry_committed_log_withdrawn_at", t);
        }
    }

    /** The fault of the log's own image, the replay's, or empty for a log whose image has not
     * faulted. Its code is {@link Abi#ERR_FAULT_IMAGE} when a frame of the image failed a
     * check, with the reader's position, or when the image was gone before this client read
     * it, with {@link Abi#NULL_POSITION}; it is {@link Abi#ERR_FAULT_IMAGES_FULL} when the
     * image could not join, and {@link Abi#ERR_FAULT_IMAGE_REFUSED}, with session 0, when
     * the driver refused an image of the log's subscription and the log then ended, at the replay's end or 5 s
     * after the open, with its image never joined: the refused image may have been that
     * one. The poll that meets the fault returns -1 once, {@link #fault()} answers it until the next poll, and this answers it from that poll on, for as long as
     * the log is held: a service that did not keep the poll's answer reads it here, once
     * {@link #isEnded()} is true, and tells this end from a whole one. No entry from the
     * fault on was delivered. {@link #withdrawnAt()} is empty for such a log, and
     * {@link #failedAt()} is a position only when the driver's replay failed as well.
     * From inside a
     * handler of this log's own poll the ABI refuses the call with {@link Abi#ERR_POLLING},
     * and this is empty, a refusal and not an answer. */
    public Optional<Subscription.Fault> faulted() {
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment f = scratch.allocate(Abi.cavalry_fault_t);
            boolean faulted = (boolean) Abi.cavalry_committed_log_faulted.invokeExact(handle, f);
            if (!faulted) {
                return Optional.empty();
            }
            return Optional.of(new Subscription.Fault(f.get(JAVA_INT, Abi.cavalry_fault_t_code),
                f.get(JAVA_INT, Abi.cavalry_fault_t_session_id), f.get(JAVA_LONG, Abi.cavalry_fault_t_position)));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_committed_log_faulted", t);
        }
    }

    /** Stops the replay through the client and frees the handle and its upcall stub.
     * Idempotent. After the client's own close it frees the handle alone, and the driver ends
     * the replay by itself. The handle is freed whatever the ABI answers. When the ABI could
     * not stop the replay, through a client that the driver or a timeout closed or within the
     * response timeout, this throws the {@link CavalryException} after the handle and the
     * stub are freed: the log is closed, a second close does nothing, and the driver ends the
     * replay by itself. The one exception is a close from inside a handler of this log's own
     * poll, which the ABI refuses with {@link Abi#ERR_POLLING} and which leaves the log open
     * (spec/c-abi.md, "Calls during a claim or a poll"): it then throws the
     * {@link CavalryException} and keeps the handle and the stub. */
    @Override
    public void close() {
        if (handle.address() == 0) {
            return;
        }
        int result = client.closeCommittedLog(handle);
        if (result != 0) {
            CavalryException error = Abi.lastError("cavalry_committed_log_close");
            if (error.code() == Abi.ERR_POLLING) {
                throw error;
            }
            handle = MemorySegment.NULL;
            stub = MemorySegment.NULL;
            arena.close();
            throw error;
        }
        handle = MemorySegment.NULL;
        stub = MemorySegment.NULL;
        arena.close();
    }
}
'''

CLUSTER_SESSION = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.MemorySegment;
import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.MethodType;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/**
 * A client's session with a cluster, made by {@link Client#connectCluster}
 * (spec/cluster.md, "Sessions"): {@link #offer} sends the leader a message of one frame and
 * returns the position after it or a result code below zero, never throwing for a code;
 * {@link #poll} calls the handler for each reply that is not stale, with the reply's
 * values, and returns the count, throwing a {@link HandlerException} once the ABI has
 * returned when a handler call threw. The poll is the session's duty cycle too: it sends
 * the keepalive, follows a new leader, and closes the session when the cluster says so, so
 * call it at least every 500 ms. A message taken is on its way to the leader and not
 * committed, and a reply is no delivery: a program that needs an answer offers again when
 * none comes. The handler is reached through an upcall stub this session makes once from a
 * method handle bound to itself.
 */
@SuppressWarnings("restricted")
public final class ClusterSession implements AutoCloseable {
    private MemorySegment handle;
    private final Arena arena = Arena.ofShared();
    private MemorySegment stub;
    private final MemorySegment values;
    private final ClusterReplyValues reply;
    private ReplyHandler handler;
    private boolean polling;
    private int raised;
    private Throwable first;
    private final long sessionId;
    private final long maxMessageLength;

    ClusterSession(MemorySegment handle) {
        this.handle = handle;
        this.values = arena.allocate(Abi.cavalry_cluster_reply_values_t);
        this.reply = new ClusterReplyValues(values);
        try {
            MethodHandle target = MethodHandles.lookup().findVirtual(ClusterSession.class, "onReply",
                MethodType.methodType(void.class, MemorySegment.class, MemorySegment.class, long.class,
                    MemorySegment.class)).bindTo(this);
            stub = Abi.LINKER.upcallStub(target, FunctionDescriptor.ofVoid(ADDRESS, ADDRESS, JAVA_LONG, ADDRESS), arena);
        } catch (ReflectiveOperationException e) {
            abandon();
            throw new CavalryException("cavalry_connect_cluster", 0, "the upcall stub could not be made: " + e);
        } catch (RuntimeException e) {
            // The linker's own refusals, an IllegalCallerException among them.
            abandon();
            throw e;
        }
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment k = scratch.allocate(Abi.cavalry_cluster_session_constants_t);
            Abi.check("cavalry_cluster_session_constants",
                (int) Abi.cavalry_cluster_session_constants.invokeExact(handle, k));
            sessionId = k.get(JAVA_LONG, Abi.cavalry_cluster_session_constants_t_session_id);
            maxMessageLength = k.get(JAVA_LONG, Abi.cavalry_cluster_session_constants_t_max_message_length);
        } catch (Throwable t) {
            // The session is closed first, whatever was thrown. A CavalryException already
            // holds the constants' error, read when it was made, before this close set the
            // thread's own.
            abandon();
            throw Abi.failed("cavalry_cluster_session_constants", t);
        }
    }

    /** Closes a session this constructor cannot return: the session is open and no object
     * will hold it, so it is closed here, as a committed log that cannot be returned is,
     * and the arena with it. What the close answers is not the failure to report. */
    private void abandon() {
        try {
            int ignored = (int) Abi.cavalry_cluster_session_close.invokeExact(handle);
        } catch (Throwable ignored) {
            // The constructor's own failure is the one to report.
        } finally {
            handle = MemorySegment.NULL;
            arena.close();
        }
    }

    /** The id the leader gave the session. */
    public long sessionId() {
        return sessionId;
    }

    /** The longest message {@link #offer} takes: what one frame carries. */
    public long maxMessageLength() {
        return maxMessageLength;
    }

    /** Offers the leader the message, a native segment or a heap one over an array: the
     * position after it on the session's publication to the leader, or a code below zero.
     * {@link Abi#PUBLICATION_ERROR} with {@link Abi#ERR_TOO_LONG} as {@link Abi#errcode()} is
     * a message longer than {@link #maxMessageLength()}, and {@link Abi#PUBLICATION_CLOSED} a
     * session that is closed, for the reason {@link #closed()} gives, or whose client is.
     * From inside this session's own handler the ABI refuses the call with
     * {@link Abi#PUBLICATION_ERROR} and {@link Abi#ERR_POLLING}: keep what the answer needs
     * and offer after the poll has returned. One ABI call, which copies the bytes before it
     * returns. */
    public long offer(MemorySegment message) {
        try {
            return (long) Abi.cavalry_cluster_session_offer.invokeExact(handle, message, message.byteSize());
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_session_offer", t);
        }
    }

    /** Reads up to {@code fragmentLimit} fragments of the response channel and hands the
     * handler each reply that is not stale: one ABI call, the count of replies it handed
     * over (or -1, with {@link Abi#errcode()} saying why: a fault, which {@link #fault()}
     * reads until the next poll, or {@link Abi#ERR_POLLING} for a poll from inside a
     * handler of this session, which the ABI refuses and which touches nothing here), and
     * a {@link HandlerException} when a handler call threw, whose {@code cluster()} is
     * "session". A stale reply, one of a leadership term below that of a reply this session
     * has handed over, is passed over and counted in {@link #staleReplies()}, and is not in
     * the count. Every reply the ABI hands over reaches the handler, whether or not an
     * earlier call threw. A
     * {@code fragmentLimit} below zero throws {@link IllegalArgumentException} before the
     * ABI is called. */
    public int poll(ReplyHandler handler, int fragmentLimit) {
        if (fragmentLimit < 0) {
            Abi.negative("fragmentLimit", fragmentLimit);
        }
        if (polling) {
            try {
                return (int) Abi.cavalry_cluster_session_poll.invokeExact(handle, stub, MemorySegment.NULL, (long) fragmentLimit);
            } catch (Throwable t) {
                throw Abi.failed("cavalry_cluster_session_poll", t);
            }
        }
        this.handler = handler;
        polling = true;
        raised = 0;
        first = null;
        int count;
        try {
            count = (int) Abi.cavalry_cluster_session_poll.invokeExact(handle, stub, MemorySegment.NULL, (long) fragmentLimit);
        } catch (Throwable t) {
            polling = false;
            this.handler = null;
            throw Abi.failed("cavalry_cluster_session_poll", t);
        }
        polling = false;
        this.handler = null;
        if (raised == 0) {
            return count;
        }
        Throwable cause = first;
        first = null;
        throw new HandlerException(count, raised, cause, "session");
    }

    /** The upcall the ABI reaches through the stub, once per reply: the body as a segment over
     * the log's bytes, no copy, the reply's values read into the one struct this session
     * keeps, and the handler called inside a catch that keeps its first throwable and
     * counts every one, so that no throwable unwinds through the ABI's frames and every
     * reply of the poll reaches the handler (clients/jvm/README.md, "The exception"). The
     * handler is handed null in the values' place if the ABI refuses the header, which on
     * the header its own poll handed over it cannot. */
    void onReply(MemorySegment clientd, MemorySegment buffer, long length, MemorySegment frame) {
        MemorySegment body = buffer.reinterpret(length);
        try {
            handler.onReply(body, read(frame) == 0 ? reply : null);
        } catch (Throwable t) {
            raised++;
            if (first == null) {
                first = t;
            }
        }
    }

    /** Reads the reply's values from the header the poll handed over into this session's
     * one struct: the ABI's result. The downcall has a try of its own, so that the catch
     * around the handler's call in {@link #onReply} holds no {@code invokeExact} and stays
     * the one that counts what the handler threw. */
    private int read(MemorySegment frame) {
        try {
            return (int) Abi.cavalry_cluster_reply_values.invokeExact(frame, values);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_reply_values", t);
        }
    }

    /** What the last poll stopped on; its code is 0 when the last poll returned a count. */
    public Subscription.Fault fault() {
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment f = scratch.allocate(Abi.cavalry_fault_t);
            Abi.check("cavalry_cluster_session_fault", (int) Abi.cavalry_cluster_session_fault.invokeExact(handle, f));
            return new Subscription.Fault(f.get(JAVA_INT, Abi.cavalry_fault_t_code),
                f.get(JAVA_INT, Abi.cavalry_fault_t_session_id), f.get(JAVA_LONG, Abi.cavalry_fault_t_position));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_session_fault", t);
        }
    }

    /** The leadership term the session sends with: the term of the leader that opened it, or
     * of the last new leader event; -1 from inside this session's own handler, which has
     * each reply's own term. */
    public long leadershipTermId() {
        try {
            return (long) Abi.cavalry_cluster_session_leadership_term_id.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_session_leadership_term_id", t);
        }
    }

    /** The id of the member the session sends to: the leader, as the cluster last said; -1
     * from inside this session's own handler. */
    public int leaderMemberId() {
        try {
            return (int) Abi.cavalry_cluster_session_leader_member_id.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_session_leader_member_id", t);
        }
    }

    /** How many stale replies this session's polls have passed over: the value of its counter
     * {@code cluster.replies_stale}; -1 from inside this session's own handler. */
    public long staleReplies() {
        try {
            return (long) Abi.cavalry_cluster_session_stale_replies.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_session_stale_replies", t);
        }
    }

    /** Why the session is closed, or null while it is open: "TIMEOUT" when the leader closed
     * it for hearing nothing from it for the session timeout, "NO LEADER" when its leader
     * was lost and no member took its place, or the detail of the cluster's closed event. A
     * poll is what closes a session, so the answer changes only across one. From inside
     * this session's own handler the ABI refuses the call with {@link Abi#ERR_POLLING},
     * and this is null, a refusal and not an answer; it is null too once {@link #close()}
     * has freed the session. */
    public String closed() {
        try {
            return Abi.string((MemorySegment) Abi.cavalry_cluster_session_closed.invokeExact(handle));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_session_closed", t);
        }
    }

    /** Offers the leader a session close for at most 500 ms, unless the session is closed
     * already, then closes the session's publications, its subscription and its counter and
     * frees the handle and its upcall stub. Idempotent. Close a session before its client.
     * The handle is freed whatever the ABI answers, so when the ABI's close failed this
     * throws the {@link CavalryException} after the handle and the stub are freed. The one
     * exception is a close from inside this session's own handler, which the ABI refuses
     * with {@link Abi#ERR_POLLING} (spec/c-abi.md, "Calls during a claim or a poll"): it
     * then throws the {@link CavalryException}, sends nothing, and keeps the handle and
     * the stub. */
    @Override
    public void close() {
        if (handle.address() == 0) {
            return;
        }
        int result;
        try {
            result = (int) Abi.cavalry_cluster_session_close.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_session_close", t);
        }
        if (result != 0) {
            CavalryException error = Abi.lastError("cavalry_cluster_session_close");
            if (error.code() == Abi.ERR_POLLING) {
                throw error;
            }
            handle = MemorySegment.NULL;
            stub = MemorySegment.NULL;
            arena.close();
            throw error;
        }
        handle = MemorySegment.NULL;
        stub = MemorySegment.NULL;
        arena.close();
    }
}
'''

CLUSTER_REPLY_VALUES = HEADING + r'''
import java.lang.foreign.MemorySegment;

import static java.lang.foreign.ValueLayout.JAVA_LONG;

/**
 * What a reply carries beside its payload, as {@code cavalry_cluster_reply_values} reads it.
 * It is the one object a cluster session keeps, over the one struct the session's upcall
 * fills for each reply before the handler runs, so copy a value out to keep it. It reads
 * for as long as its session is open.
 */
public final class ClusterReplyValues {
    private final MemorySegment values;

    ClusterReplyValues(MemorySegment values) {
        this.values = values;
    }

    /** The leadership term of the entry the reply answers. */
    public long leadershipTermId() {
        return values.get(JAVA_LONG, Abi.cavalry_cluster_reply_values_t_leadership_term_id);
    }

    /** The cluster's time when its leader appended that entry, in milliseconds since
     * 1970-01-01T00:00:00Z. */
    public long timestamp() {
        return values.get(JAVA_LONG, Abi.cavalry_cluster_reply_values_t_timestamp);
    }
}
'''

CLUSTER_SERVICE = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.MemorySegment;
import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.MethodType;
import java.util.OptionalLong;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_BYTE;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/**
 * A cluster's service beside the member on the client's driver, made by
 * {@link Client#clusterService} (spec/cluster.md, "The service" and "Replies"):
 * {@link #poll} calls the handler for each entry a quorum has committed, in order, with
 * the entry's values and this service, and what the handler returns is the entry's action.
 * A handler that throws, or returns what is no action, has its entry aborted, and
 * {@code poll} throws a {@link HandlerException} once the ABI has returned: an entry is
 * taken only by a handler that finished with it. {@link #reply} answers a session from
 * inside the handler, and {@link #scheduleTimer} and {@link #cancelTimer} are the program's
 * timers there: a timer that is due is handed to the handler as an entry of the type
 * {@link Abi#CLUSTER_ENTRY_TIMER}, once, at one position beside every member. The handler is reached through an upcall stub this service makes
 * once from a method handle bound to itself.
 */
@SuppressWarnings("restricted")
public final class ClusterService implements AutoCloseable {
    private MemorySegment handle;
    private final Client client;
    private final Arena arena = Arena.ofShared();
    private MemorySegment stub;
    private final MemorySegment values;
    private final ClusterEntryValues entry;
    private ServiceHandler handler;
    private boolean polling;
    private int raised;
    private Throwable first;
    private boolean refused;
    private int refusedCode;
    private String refusedMessage;

    ClusterService(MemorySegment handle, Client client) {
        this.handle = handle;
        this.client = client;
        this.values = arena.allocate(Abi.cavalry_cluster_entry_values_t);
        this.entry = new ClusterEntryValues(values);
        try {
            MethodHandle target = MethodHandles.lookup().findVirtual(ClusterService.class, "onClusterEntry",
                MethodType.methodType(void.class, MemorySegment.class, MemorySegment.class, long.class,
                    MemorySegment.class)).bindTo(this);
            stub = Abi.LINKER.upcallStub(target, FunctionDescriptor.ofVoid(ADDRESS, ADDRESS, JAVA_LONG, ADDRESS), arena);
        } catch (ReflectiveOperationException e) {
            abandon();
            throw new CavalryException("cavalry_cluster_service", 0, "the upcall stub could not be made: " + e);
        } catch (RuntimeException e) {
            // The linker's own refusals, an IllegalCallerException among them.
            abandon();
            throw e;
        }
    }

    /** Closes a service this constructor cannot return: the service is made and no object
     * will hold it, so it is closed here, as a committed log that cannot be returned is,
     * and the arena with it. What the close answers is not the failure to report. */
    private void abandon() {
        try {
            client.closeClusterService(handle);
        } catch (RuntimeException ignored) {
            // The constructor's own failure is the one to report.
        } finally {
            handle = MemorySegment.NULL;
            arena.close();
        }
    }

    /** Sends the message, from inside the handler, to the session with {@code sessionId},
     * with the leadership term id and the cluster's time of the entry being handled, and
     * returns what became of the reply, {@code Abi.CLUSTER_REPLY_*}, never throwing for a
     * code. {@code _SENT}: it is on its way, or an earlier handling of the same entry sent
     * it. {@code _NOT_ANSWERING}: this service does not answer the entry; its member did
     * not lead the entry's term, or the entry is history. {@code _RETRY}: the session's
     * response channel did not take it now; return {@link Abi#ACTION_ABORT}, and the next
     * poll hands the entry over again. {@code _DROPPED}: it is lost, and counted in
     * {@code cluster.replies_dropped}. {@code _NO_SESSION}: no session with that id is open
     * in the log at this entry. {@code _TOO_LONG}: it is longer than one frame carries, with
     * {@link Abi#ERR_TOO_LONG} as {@link Abi#errcode()}. Reply first, then change the
     * service's state, since an aborted entry is handed over again. From outside the
     * handler it is -1, with {@link Abi#ERR_CLUSTER_NO_ENTRY}. The message is a native
     * segment or a heap one over an array. One ABI call, which allocates nothing and waits
     * for nothing. */
    public int reply(long sessionId, MemorySegment message) {
        try {
            return (int) Abi.cavalry_cluster_service_reply.invokeExact(handle, sessionId, message, message.byteSize());
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_reply", t);
        }
    }

    /** Schedules, from inside the handler, the timer {@code correlationId}, any {@code long}
     * the program chooses, for {@code deadline} in the cluster's time, the clock of an
     * entry's {@code timestamp()}, in milliseconds, and returns what became of the schedule,
     * never throwing for a code. {@link Abi#CLUSTER_TIMER_SCHEDULED}: the timer is pending
     * with that deadline, a new one or one that was pending, whose deadline this sets.
     * {@link Abi#CLUSTER_TIMER_REFUSED}: the service holds its 1,024 pending timers and the
     * id is none of them, and nothing changed; a program with more deadlines than that
     * keeps them in its own state and schedules one timer for the earliest. When the
     * deadline has come the handler is handed an entry whose {@code type()} is
     * {@link Abi#CLUSTER_ENTRY_TIMER} and whose {@code correlationId()} is this id: once, at
     * one position beside every member, never before its deadline and never after its
     * cancel. A deadline at or before the entry's time is due at once. A handler that
     * returns {@link Abi#ACTION_ABORT}, or throws, is handed its entry again with every
     * timer as it was before that handling. A program schedules its first timer only once
     * every member of its cluster, with the service beside it, runs version 2 of the
     * cluster protocol or a later one, and from that entry on no member is stepped back to
     * version 1: a service of version 1 hands its program no timer, so the two would compute two states from one
     * log. From outside the handler it is -1, with {@link Abi#ERR_CLUSTER_NO_ENTRY} as
     * {@link Abi#errcode()}. One ABI call, which allocates nothing and waits for nothing:
     * the service tells its member after the handler has taken the entry, in
     * {@link #poll}. */
    public int scheduleTimer(long correlationId, long deadline) {
        try {
            return (int) Abi.cavalry_cluster_service_schedule_timer.invokeExact(handle, correlationId, deadline);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_schedule_timer", t);
        }
    }

    /** Makes, from inside the handler, the timer {@code correlationId} pending no more: its
     * event, where the log holds one, is handed to no program. A timer that is not pending
     * is no error. It returns 0, and -1 with {@link Abi#ERR_CLUSTER_NO_ENTRY} from outside
     * the handler. One ABI call, which allocates nothing and waits for nothing. */
    public int cancelTimer(long correlationId) {
        try {
            return (int) Abi.cavalry_cluster_service_cancel_timer.invokeExact(handle, correlationId);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_cancel_timer", t);
        }
    }

    /** Hands up to {@code fragmentLimit} committed entries to the handler: one ABI call, the
     * count of entries the service took, 0 while the driver, one that runs, hosts no member
     * that has a log yet (or -1, with {@link Abi#errcode()} saying why: a fault, which
     * {@link #fault()} reads until the next poll; {@link Abi#ERR_CLOSED} for a client that
     * its driver closed, as when the member's driver has stopped, which {@code fault()}
     * reads too and every poll after it answers again, so that a program's loop ends on it;
     * or, with {@code fault()} left as it was, {@link Abi#ERR_NULL} for a poll after the
     * program's own {@link Client#close}, which freed the client, and
     * {@link Abi#ERR_POLLING} for a poll from inside a handler of this service, which the
     * ABI refuses and which touches nothing here). A timer event whose timer is not pending, or not yet due, is taken and handed
     * to no handler, so the count may be more than the handler was called. The
     * poll is the service's duty cycle: it opens the member's log, follows the log's
     * sessions, and holds a publication to each open session while the service answers.
     * Those are commands sent with the service's client, at a session's opening, where a
     * term's leader changes and at a recording's end, and the poll waits for the driver's
     * answer to each; none is sent for a session message. Six more are sent in the poll
     * that first opens the member's log, before that poll's entries: its five counters
     * and its publication to its member. Telling the member of a timer then sends no
     * command, the program's first timer included. That poll returns -1 with the
     * driver's refusal of one of the six, after the entries its handler took are taken,
     * and the service asks again at its first poll a second later. After its entries a
     * poll tells the member
     * what each
     * taken entry changed, and every pending timer again each second, by offers that wait
     * for nothing. The poll takes no lock, and it
     * is a call on the client: no other thread uses the service's client
     * ({@link Client#clusterService}). When the handler threw, or returned what is no
     * action, its entry was aborted and this throws a {@link HandlerException} whose
     * {@code cluster()} is "service": its {@code fragments()} is the count of entries taken
     * before that entry, and its cause what the handler threw, or a
     * {@link CavalryException} with {@link Abi#ERR_CLUSTER_ACTION} and the ABI's message
     * for the value the handler returned. The next poll hands the aborted entry over
     * again. A
     * {@code fragmentLimit} below zero throws {@link IllegalArgumentException} before the
     * ABI is called. */
    public int poll(ServiceHandler handler, int fragmentLimit) {
        if (fragmentLimit < 0) {
            Abi.negative("fragmentLimit", fragmentLimit);
        }
        if (polling) {
            try {
                return (int) Abi.cavalry_cluster_service_poll.invokeExact(handle, client.handle(), stub, MemorySegment.NULL,
                    (long) fragmentLimit);
            } catch (Throwable t) {
                throw Abi.failed("cavalry_cluster_service_poll", t);
            }
        }
        this.handler = handler;
        polling = true;
        raised = 0;
        first = null;
        refused = false;
        int count;
        try {
            count = (int) Abi.cavalry_cluster_service_poll.invokeExact(handle, client.handle(), stub, MemorySegment.NULL,
                (long) fragmentLimit);
        } catch (Throwable t) {
            polling = false;
            this.handler = null;
            throw Abi.failed("cavalry_cluster_service_poll", t);
        }
        polling = false;
        this.handler = null;
        if (raised == 0 && !refused) {
            return count;
        }
        Throwable cause = first;
        first = null;
        if (cause == null) {
            // The ABI refused what the handler returned: its error, read in the upcall when
            // the call failed.
            cause = new CavalryException("cavalry_cluster_service_action", refusedCode, refusedMessage);
        }
        refused = false;
        refusedMessage = null;
        throw new HandlerException(count, 1, cause, "service");
    }

    /** The upcall the ABI reaches through the stub, once per entry: the body as a segment over
     * the log's bytes, no copy, and of no bytes for an entry that is no session's message;
     * the entry's values read into the one struct this service keeps; and the handler
     * called inside a catch that keeps what it threw, so that no throwable unwinds through
     * the ABI's frames. What the handler returned is the entry's action, passed to the ABI
     * unless it is {@link Abi#ACTION_CONTINUE}, which is what the ABI does with no call. A
     * handler that threw has its entry aborted, and so has one whose action the ABI
     * refused, whose error is kept here, in the thread that made the call, for
     * {@link #poll} to throw: the ABI ends the poll at an abort with the entry not taken,
     * so that a service never passes an entry its handler did not finish
     * (clients/jvm/README.md, "The cluster service"). The handler is handed null in the
     * values' place if the ABI refuses the header, which on the header its own poll handed
     * over it cannot. */
    void onClusterEntry(MemorySegment clientd, MemorySegment buffer, long length, MemorySegment frame) {
        MemorySegment body = buffer.reinterpret(length);
        int action = Abi.ACTION_ABORT;
        try {
            action = handler.onClusterEntry(body, read(frame) == 0 ? entry : null, this);
        } catch (Throwable t) {
            raised++;
            if (first == null) {
                first = t;
            }
        }
        if (action != Abi.ACTION_CONTINUE && act(action) != 0) {
            refused = true;
            refusedCode = Abi.errcode();
            refusedMessage = Abi.errmsg();
            act(Abi.ACTION_ABORT);
        }
    }

    /** Reads the entry's values from the header the poll handed over into this service's
     * one struct: the ABI's result. The downcall has a try of its own, so that the catch
     * around the handler's call in {@link #onClusterEntry} holds no {@code invokeExact} and
     * stays the one that keeps what the handler threw. */
    private int read(MemorySegment frame) {
        try {
            return (int) Abi.cavalry_cluster_entry_values.invokeExact(frame, values);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_entry_values", t);
        }
    }

    /** Says what the handler does with the entry it was handed: the ABI's result, -1 for a
     * value that is no action. */
    private int act(int action) {
        try {
            return (int) Abi.cavalry_cluster_service_action.invokeExact(handle, action);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_action", t);
        }
    }

    /** What the last poll stopped on; its code is 0 when the last poll returned a count. The
     * code is a fault's, {@link Abi#ERR_CLUSTER_ENTRY} with the position of a committed
     * entry that is no entry of this version's cluster protocol, or the client's or the
     * driver's. */
    public Subscription.Fault fault() {
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment f = scratch.allocate(Abi.cavalry_fault_t);
            Abi.check("cavalry_cluster_service_fault", (int) Abi.cavalry_cluster_service_fault.invokeExact(handle, f));
            return new Subscription.Fault(f.get(JAVA_INT, Abi.cavalry_fault_t_code),
                f.get(JAVA_INT, Abi.cavalry_fault_t_session_id), f.get(JAVA_LONG, Abi.cavalry_fault_t_position));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_fault", t);
        }
    }

    /** The position after the last entry the handler took, 0 before the first: how far the
     * service has applied the log; -1 from inside this service's own handler, which has
     * each entry's own position. */
    public long position() {
        try {
            return (long) Abi.cavalry_cluster_service_position.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_position", t);
        }
    }

    /** Whether the service answered the last entry it read: its member led that entry's term
     * and, as the entry was read, led it still, and the entry was not history. False from
     * inside this service's own handler, a refusal and not an answer: there, what
     * {@link #reply} returns says whether the service answers the entry. */
    public boolean answers() {
        try {
            return (boolean) Abi.cavalry_cluster_service_answers.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_answers", t);
        }
    }

    /** How many sessions the log holds open, as far as the service has read: 10 at most; -1
     * from inside this service's own handler. */
    public int sessions() {
        try {
            return (int) Abi.cavalry_cluster_service_sessions.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_sessions", t);
        }
    }

    /** The log position of the snapshot the leader asked for, when the last entry of the
     * last poll was {@link Abi#CLUSTER_ENTRY_SNAPSHOT} and the handler took it: the position
     * after that entry, which {@link #position} is then. Empty otherwise, and from the next
     * poll on. Empty too from inside this service's own handler, where the ABI refuses the
     * read with {@link Abi#ERR_POLLING}: the entry's type says that the poll ends after it
     * (spec/c-abi.md, "A service's snapshot and its start"; ADR 0149). */
    public OptionalLong snapshotDue() {
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment position = scratch.allocate(JAVA_LONG);
            boolean due = (boolean) Abi.cavalry_cluster_service_snapshot_due.invokeExact(handle, position);
            return due ? OptionalLong.of(position.get(JAVA_LONG, 0)) : OptionalLong.empty();
        } catch (Throwable t) {
            throw Abi.failed("cavalry_cluster_service_snapshot_due", t);
        }
    }

    /** Takes a snapshot of the program's state: the program's own bytes, in which the
     * service reads nothing, 1 GiB at the most. Call it after a poll that ended at the
     * leader's request, while {@link #snapshotDue} gives a position, and before the next
     * poll. The service writes a recording through its member's driver and tells the
     * member, which lists the snapshot; the call copies the array to native memory for its
     * run and waits for the driver, a second at the most for each step of its own and the
     * response timeout, 10 s, for an add or a command that a driver does not answer, under the
     * client's lock. True when the snapshot was written and the member was told; false when nothing
     * was written because the member lists a snapshot of a service at or past this position
     * already. Throws {@link CavalryException}: {@link Abi#ERR_CLUSTER_NO_SNAPSHOT_DUE}
     * where none is due, {@link Abi#ERR_CLUSTER_SNAPSHOT_TOO_LONG} for a state over 1 GiB,
     * {@link Abi#ERR_CLUSTER_SNAPSHOT_FAILED} when a step made no progress, with the step in
     * the message, {@link Abi#ERR_POLLING} from inside a handler of this service or of one
     * whose poll holds the client, or the client's or the driver's code. After an exception
     * the service is as it was and the snapshot is still due: call again, or poll on. */
    public boolean snapshot(byte[] state) {
        int result;
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment bytes = state.length == 0 ? MemorySegment.NULL : scratch.allocateFrom(JAVA_BYTE, state);
            result = client.snapshotClusterService(handle, bytes, state.length);
        }
        if (result < 0) {
            throw Abi.lastError("cavalry_cluster_service_snapshot");
        }
        return result == 1;
    }

    /** Starts the service from the newest snapshot of a service that its member lists,
     * before the service's first poll. With {@link Abi#CLUSTER_RESTORED_STATE}, the state
     * is the program's state as the program gave it to {@link #snapshot}, a copy the caller
     * owns; the service holds the sessions that were open at the snapshot's position,
     * {@link #position} is that position, and the next poll hands over the entry after it.
     * With {@link Abi#CLUSTER_RESTORED_FROM_START}, the state is null: the member lists no
     * snapshot of a service, or the one it lists could not be taken, and the polls read
     * the log from position 0. With {@link Abi#CLUSTER_RESTORED_NO_MEMBER}, the state is
     * null: the driver hosts no member that has a log yet, and the program calls again
     * before its first poll. A program that never calls it reads the log from position 0
     * at every start. The call waits for the driver to play the snapshot's recording back,
     * under the client's lock. Throws {@link CavalryException}:
     * {@link Abi#ERR_CLUSTER_RESTORE_TOO_LATE} once a poll has opened the member's log or a
     * call has answered a state or the log's start, {@link Abi#ERR_POLLING} from inside a
     * handler, or the client's or the driver's code, after which the service has not
     * started and the program calls again. */
    public Restored restore() {
        int restored;
        byte[] state = null;
        try (Arena scratch = Arena.ofConfined()) {
            MemorySegment bytes = scratch.allocate(ADDRESS);
            MemorySegment length = scratch.allocate(JAVA_LONG);
            restored = client.restoreClusterService(handle, bytes, length);
            if (restored == Abi.CLUSTER_RESTORED_STATE) {
                // The bytes are the handle's until the service's next poll or its close
                // (spec/c-abi.md, "Lifetimes"): copied here, before either.
                long count = length.get(JAVA_LONG, 0);
                state = count == 0 ? new byte[0] : bytes.get(ADDRESS, 0).reinterpret(count).toArray(JAVA_BYTE);
            }
        }
        if (restored <= 0) {
            throw Abi.lastError("cavalry_cluster_service_restore");
        }
        return new Restored(restored, state);
    }

    /** What {@link #restore} found for a service to start from.
     *
     * @param restored one of {@code Abi.CLUSTER_RESTORED_*}
     * @param state the program's state for {@link Abi#CLUSTER_RESTORED_STATE}, a copy the
     *     caller owns, and null for the two other codes */
    public record Restored(int restored, byte[] state) {
    }

    /** Closes the service's publications and its counter, stops its read of the log and
     * frees the handle and its upcall stub. Idempotent. Close a service before its client;
     * after the client's own close it frees the handle alone, and the driver ends what the
     * service held by itself. The handle is freed whatever the ABI answers, so when the
     * ABI's close failed this throws the {@link CavalryException} after the handle and the
     * stub are freed. The one exception is a close from inside this service's own handler,
     * or from inside the handler of another service whose poll holds the client, which the
     * ABI refuses with {@link Abi#ERR_POLLING} (spec/c-abi.md, "Calls during a claim or a
     * poll"): it then throws the {@link CavalryException} and keeps the handle and the
     * stub. */
    @Override
    public void close() {
        if (handle.address() == 0) {
            return;
        }
        int result = client.closeClusterService(handle);
        if (result != 0) {
            CavalryException error = Abi.lastError("cavalry_cluster_service_close");
            if (error.code() == Abi.ERR_POLLING) {
                throw error;
            }
            handle = MemorySegment.NULL;
            stub = MemorySegment.NULL;
            arena.close();
            throw error;
        }
        handle = MemorySegment.NULL;
        stub = MemorySegment.NULL;
        arena.close();
    }
}
'''

CLUSTER_ENTRY_VALUES = HEADING + r'''
import java.lang.foreign.MemorySegment;

import static java.lang.foreign.ValueLayout.JAVA_BOOLEAN;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/**
 * One committed entry as {@code cavalry_cluster_entry_values} reads it. It is the one
 * object a cluster service keeps, over the one struct the service's upcall fills for each
 * entry before the handler runs, so copy a value out to keep it. It reads for as long as
 * its service is open.
 */
public final class ClusterEntryValues {
    private final MemorySegment values;

    ClusterEntryValues(MemorySegment values) {
        this.values = values;
    }

    /** The position in the log at which the entry begins. */
    public long position() {
        return values.get(JAVA_LONG, Abi.cavalry_cluster_entry_values_t_position);
    }

    /** The leadership term the entry was appended in. */
    public long leadershipTermId() {
        return values.get(JAVA_LONG, Abi.cavalry_cluster_entry_values_t_leadership_term_id);
    }

    /** The cluster's time when its leader appended the entry, in milliseconds since
     * 1970-01-01T00:00:00Z: the one clock a service reads, so that every member's service
     * reaches the same state. */
    public long timestamp() {
        return values.get(JAVA_LONG, Abi.cavalry_cluster_entry_values_t_timestamp);
    }

    /** The session of a session's message, open or close, and -1 for every other entry. */
    public long sessionId() {
        return values.get(JAVA_LONG, Abi.cavalry_cluster_entry_values_t_session_id);
    }

    /** What the entry is, {@code Abi.CLUSTER_ENTRY_*}. */
    public int type() {
        return values.get(JAVA_INT, Abi.cavalry_cluster_entry_values_t_type);
    }

    /** The member that leads the term a new leadership term event begins, and -1 for every
     * other entry. */
    public int leaderMemberId() {
        return values.get(JAVA_INT, Abi.cavalry_cluster_entry_values_t_leader_member_id);
    }

    /** Whether the leader closed the session of a session close event for the session
     * timeout. */
    public boolean timedOut() {
        return values.get(JAVA_BOOLEAN, Abi.cavalry_cluster_entry_values_t_timed_out);
    }

    /** The id of the timer that is handed over, for an entry whose type is
     * {@code Abi.CLUSTER_ENTRY_TIMER}, and 0 for every other entry, where it says
     * nothing. */
    public long correlationId() {
        return values.get(JAVA_LONG, Abi.cavalry_cluster_entry_values_t_correlation_id);
    }
}
'''

HEADER = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;

import static java.lang.foreign.ValueLayout.JAVA_BYTE;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;
import static java.lang.foreign.ValueLayout.JAVA_SHORT;

/**
 * The frame header a poll hands the handler, valid for the call: each getter reads the field
 * from the one {@code cavalry_header_values_t} the subscription keeps, which the first getter
 * of a fragment fills through {@code cavalry_header_values}; outside the handler call every
 * getter throws {@link IllegalStateException}.
 */
public final class Header {
    private final MemorySegment values;
    private MemorySegment pointer;
    private boolean read;

    Header(Arena arena) {
        values = arena.allocate(Abi.cavalry_header_values_t);
    }

    void set(MemorySegment frame) {
        pointer = frame;
        read = false;
    }

    void clear() {
        pointer = null;
    }

    /** The guard every getter runs: the header must be inside its handler call, and the
     * struct is read once per fragment. */
    private void ensure() {
        if (pointer == null) {
            throw new IllegalStateException("the header is valid inside the handler call alone; read its fields"
                + " there and keep the values; see clients/jvm/README.md#the-call-back-by-construction");
        }
        if (!read) {
            try {
                Abi.check("cavalry_header_values", (int) Abi.cavalry_header_values.invokeExact(pointer, values));
            } catch (Throwable t) {
                throw Abi.failed("cavalry_header_values", t);
            }
            read = true;
        }
    }

    public int frameLength() {
        ensure();
        return values.get(JAVA_INT, Abi.cavalry_header_values_t_frame + Abi.cavalry_header_values_frame_t_frame_length);
    }

    public int version() {
        ensure();
        return values.get(JAVA_BYTE, Abi.cavalry_header_values_t_frame + Abi.cavalry_header_values_frame_t_version);
    }

    public int flags() {
        ensure();
        return values.get(JAVA_BYTE, Abi.cavalry_header_values_t_frame + Abi.cavalry_header_values_frame_t_flags) & 0xff;
    }

    public int type() {
        ensure();
        return values.get(JAVA_SHORT, Abi.cavalry_header_values_t_frame + Abi.cavalry_header_values_frame_t_type) & 0xffff;
    }

    public int termOffset() {
        ensure();
        return values.get(JAVA_INT, Abi.cavalry_header_values_t_frame + Abi.cavalry_header_values_frame_t_term_offset);
    }

    public int sessionId() {
        ensure();
        return values.get(JAVA_INT, Abi.cavalry_header_values_t_frame + Abi.cavalry_header_values_frame_t_session_id);
    }

    public int streamId() {
        ensure();
        return values.get(JAVA_INT, Abi.cavalry_header_values_t_frame + Abi.cavalry_header_values_frame_t_stream_id);
    }

    public int termId() {
        ensure();
        return values.get(JAVA_INT, Abi.cavalry_header_values_t_frame + Abi.cavalry_header_values_frame_t_term_id);
    }

    public long reservedValue() {
        ensure();
        return values.get(JAVA_LONG, Abi.cavalry_header_values_t_frame + Abi.cavalry_header_values_frame_t_reserved_value);
    }
}
'''

IMAGE = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/** One of a subscription's images, good until the subscription's next poll or close. After that
 * {@link #position()} and {@link #isEndOfStream()} throw {@link CavalryException} with
 * {@link Abi#ERR_NULL}, before the ABI is called, since the library may have freed what they
 * read: take the image again after the poll. The constants are this object's own copy and stay
 * readable (clients/jvm/README.md, "What it must never do"). */
public final class Image {
    private final MemorySegment pointer;
    private final Subscription subscription;
    private final long listing;
    private final String sourceIdentity;
    private final long correlationId;
    private final long positionBitsToShift;
    private final int sessionId;
    private final int initialTermId;

    Image(MemorySegment pointer, Subscription subscription) {
        this.pointer = pointer;
        this.subscription = subscription;
        this.listing = subscription.listing();
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment k = arena.allocate(Abi.cavalry_image_constants_t);
            Abi.check("cavalry_image_constants", (int) Abi.cavalry_image_constants.invokeExact(pointer, k));
            sourceIdentity = Abi.string(k.get(ADDRESS, Abi.cavalry_image_constants_t_source_identity));
            correlationId = k.get(JAVA_LONG, Abi.cavalry_image_constants_t_correlation_id);
            positionBitsToShift = k.get(JAVA_LONG, Abi.cavalry_image_constants_t_position_bits_to_shift);
            sessionId = k.get(JAVA_INT, Abi.cavalry_image_constants_t_session_id);
            initialTermId = k.get(JAVA_INT, Abi.cavalry_image_constants_t_initial_term_id);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_image_constants", t);
        }
    }

    public String sourceIdentity() {
        return sourceIdentity;
    }

    public long correlationId() {
        return correlationId;
    }

    public long positionBitsToShift() {
        return positionBitsToShift;
    }

    public int sessionId() {
        return sessionId;
    }

    public int initialTermId() {
        return initialTermId;
    }

    private void refuseKept(String fn) {
        if (subscription.listing() != listing) {
            throw new CavalryException(fn, Abi.ERR_NULL, "the image was taken before its subscription's last poll or "
                + "close, and is good only until then; take it again from the subscription after the poll. See "
                + "clients/jvm/README.md#what-it-must-never-do");
        }
    }

    /** The image's position. */
    public long position() {
        refuseKept("cavalry_image_position");
        try {
            return (long) Abi.cavalry_image_position.invokeExact(pointer);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_image_position", t);
        }
    }

    /** Whether the image's publisher has ended the stream. */
    public boolean isEndOfStream() {
        refuseKept("cavalry_image_is_end_of_stream");
        try {
            return (boolean) Abi.cavalry_image_is_end_of_stream.invokeExact(pointer);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_image_is_end_of_stream", t);
        }
    }
}
'''

RECORDING = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/** A recording the driver makes; {@link #close()} frees the handle and stops nothing. */
public final class Recording implements AutoCloseable {
    private MemorySegment handle;
    private final String channel;
    private final long recordingId;
    private final int sessionId;
    private final int streamId;

    Recording(MemorySegment handle) {
        this.handle = handle;
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment k = arena.allocate(Abi.cavalry_recording_constants_t);
            Abi.check("cavalry_recording_constants", (int) Abi.cavalry_recording_constants.invokeExact(handle, k));
            channel = Abi.string(k.get(ADDRESS, Abi.cavalry_recording_constants_t_channel));
            recordingId = k.get(JAVA_LONG, Abi.cavalry_recording_constants_t_recording_id);
            sessionId = k.get(JAVA_INT, Abi.cavalry_recording_constants_t_session_id);
            streamId = k.get(JAVA_INT, Abi.cavalry_recording_constants_t_stream_id);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_recording_constants", t);
        }
    }

    public String channel() {
        return channel;
    }

    public long recordingId() {
        return recordingId;
    }

    public int sessionId() {
        return sessionId;
    }

    public int streamId() {
        return streamId;
    }

    /** The recording's position. */
    public long position() {
        try {
            return (long) Abi.cavalry_recording_position.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_recording_position", t);
        }
    }

    /** The position the recording has synced to disk. */
    public long syncedPosition() {
        try {
            return (long) Abi.cavalry_recording_synced_position.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_recording_synced_position", t);
        }
    }

    /** Frees the handle; the recording goes on until {@link Client#stopRecording}. */
    @Override
    public void close() {
        if (handle.address() == 0) {
            return;
        }
        MemorySegment closing = handle;
        handle = MemorySegment.NULL;
        try {
            Abi.check("cavalry_recording_close", (int) Abi.cavalry_recording_close.invokeExact(closing));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_recording_close", t);
        }
    }
}
'''

REPLAY = HEADING + r'''
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/** A replay the driver plays. */
public final class Replay implements AutoCloseable {
    /** Whether the replay has ended, at which position and why ({@code Abi.REPLAY_STOP_*}). */
    public record End(boolean ended, long position, int reason) {
    }

    private MemorySegment handle;
    private final String channel;
    private final long replaySessionId;
    private final long recordingId;
    private final long startPosition;
    private final int sessionId;
    private final int streamId;

    Replay(MemorySegment handle) {
        this.handle = handle;
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment k = arena.allocate(Abi.cavalry_replay_constants_t);
            Abi.check("cavalry_replay_constants", (int) Abi.cavalry_replay_constants.invokeExact(handle, k));
            channel = Abi.string(k.get(ADDRESS, Abi.cavalry_replay_constants_t_channel));
            replaySessionId = k.get(JAVA_LONG, Abi.cavalry_replay_constants_t_replay_session_id);
            recordingId = k.get(JAVA_LONG, Abi.cavalry_replay_constants_t_recording_id);
            startPosition = k.get(JAVA_LONG, Abi.cavalry_replay_constants_t_start_position);
            sessionId = k.get(JAVA_INT, Abi.cavalry_replay_constants_t_session_id);
            streamId = k.get(JAVA_INT, Abi.cavalry_replay_constants_t_stream_id);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_replay_constants", t);
        }
    }

    public String channel() {
        return channel;
    }

    public long replaySessionId() {
        return replaySessionId;
    }

    public long recordingId() {
        return recordingId;
    }

    public long startPosition() {
        return startPosition;
    }

    public int sessionId() {
        return sessionId;
    }

    public int streamId() {
        return streamId;
    }

    /** The replay's position. */
    public long position() {
        try {
            return (long) Abi.cavalry_replay_position.invokeExact(handle);
        } catch (Throwable t) {
            throw Abi.failed("cavalry_replay_position", t);
        }
    }

    /** Whether the replay has ended, where and why. */
    public End ended() {
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment position = arena.allocate(JAVA_LONG);
            MemorySegment reason = arena.allocate(JAVA_INT);
            boolean ended = (boolean) Abi.cavalry_replay_ended.invokeExact(handle, position, reason);
            return new End(ended, position.get(JAVA_LONG, 0), reason.get(JAVA_INT, 0));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_replay_ended", t);
        }
    }

    /** Frees the handle; the replay goes on until {@link Client#stopReplay} or its end. */
    @Override
    public void close() {
        if (handle.address() == 0) {
            return;
        }
        MemorySegment closing = handle;
        handle = MemorySegment.NULL;
        try {
            Abi.check("cavalry_replay_close", (int) Abi.cavalry_replay_close.invokeExact(closing));
        } catch (Throwable t) {
            throw Abi.failed("cavalry_replay_close", t);
        }
    }
}
'''
