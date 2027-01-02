#!/usr/bin/env python3
"""The generator's tests (ADR 0026): its parse of the committed header equals
`spec/vectors/c-abi.json` each way, the committed Python package is what the parse gives,
a change to the header changes the package, `offer` takes bytes and refuses a `str`,
`load` refuses a library of another ABI version before it touches any other function,
`Header.values()` returns the one frame struct it keeps, `HandlerError` says what to do and
names a heading of the README, and `--check` fails on a package that differs. The same
for the Node package (`NodePackage`): the committed five files are what the parse gives,
a header change changes the addon and the client, the addon wraps every function but the
poll, which is its own `poll` around the one `cavalry_subscription_poll` call, the struct
layout the client reads its `DataView`s by is the layout `ctypes` gives the Python
binding, the trampoline, compiled with `cc` against a stand-in for N-API, counts and
reports every fragment the handler did not see, `HandlerError`'s message and the addon's
Error for such a fragment say what to do and name a heading of the README, and `--check`
fails on a package that differs. `just test` runs this through `test-scripts`. Python 3.9
standard library only. The same for the Go module (`GoPackage`): the committed six
generated files are what the parse gives, a header change changes the constants, every
define is a constant under its Go name with the ABI's name beside it, the shim installs
the exported trampoline around the one poll call, each per-message call keeps its error
in the C call that failed, every call that reads the thread's error holds its OS thread,
every call on the client handle holds the client's mutex, the package tests its
subscription table at the bound and `run.sh` runs that test, `HandlerError`'s message
says what to do and names a heading of the README, the generated files are gofmt's own
and vet clean when `go` is on the path, and `--check` fails on a module that differs. The same for the JVM package (`JvmPackage`): the committed eleven
files are what the parse gives, a header change changes the constants, every define is a
constant under its Java name with the ABI's name beside it, the binding reads
`cavalry_abi_version` before it binds any other function and refuses a header without the
check's names, the offer's handle alone is critical and each subscription makes one upcall
stub bound to its own `onFragment`, a publication's close zeroes the claim struct before
the ABI frees the handle the struct names, a claim's segment is one slice of a private
segment over the address space, `HandlerException`'s message says what to do and names
a heading of the README, the generated files compile under Java 25 with every lint an error
when a `javac` of that release is on the path, and `--check` fails on a package that
differs. The same for the .NET package (`DotnetPackage`): the committed
twelve files are what the parse gives, a header change changes the constants, every define
is a constant under its name with the ABI's name beside it, the binding resolves the library
and reads `cavalry_abi_version` before any other function and refuses a header without the
check's names, every function is a `LibraryImport` with blittable parameters and the one
trampoline is `UnmanagedCallersOnly` whose address the poll passes, `HandlerException`'s
message says what to do and names a heading of the README, the generated project builds
with every warning an error when a .NET 10 SDK is on the path, and `--check` fails on a
package that differs.
"""

import ctypes
import enum
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import generate as gen  # noqa: E402
from book import book_root  # noqa: E402
import generate_dotnet as gen_dotnet  # noqa: E402
import generate_go as gen_go  # noqa: E402
import generate_jvm as gen_jvm  # noqa: E402
import generate_node as gen_node  # noqa: E402
import lint  # noqa: E402

VECTORS = os.path.join(gen.ROOT, "spec", "vectors", "c-abi.json")


def load_package():
    """The committed package, imported as `cavalry` from clients/python; nothing loads the
    library until a test asks."""
    sys.path.insert(0, os.path.join(gen.ROOT, "clients", "python"))
    try:
        import cavalry
    finally:
        sys.path.pop(0)
    return cavalry


def flat(c: str) -> str:
    """A C type or signature with one spacing, so that `void *clientd` and `void * clientd`
    compare equal."""
    return re.sub(r"\s*\*\s*", "*", " ".join(c.split()))


class Parse(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with open(gen.HEADER, encoding="utf-8") as f:
            cls.text = f.read()
        cls.header = gen.parse(cls.text)
        with open(VECTORS, encoding="utf-8") as f:
            cls.vectors = json.load(f)

    def test_the_opaque_types_are_the_vectors(self):
        self.assertEqual(sorted(self.header.opaque), sorted(self.vectors["opaque_types"]))

    def test_the_structs_and_their_fields_are_the_vectors(self):
        parsed = {s.name: [(flat(f.type), f.name) for f in s.fields] for s in self.header.structs}
        expected = {name: [(flat(t), n) for t, n in fields] for name, fields in self.vectors["structs"].items()}
        self.assertEqual(parsed, expected)

    def test_the_fragment_handler_is_the_vectors_typedef(self):
        [cb] = self.header.callbacks
        signature = f"{cb.ret} (*)({', '.join(p.type + ' ' + p.name for p in cb.params)})"
        self.assertEqual(flat(signature), flat(self.vectors["typedefs"][cb.name]))
        self.assertEqual(len(self.header.callbacks), len(self.vectors["typedefs"]))

    def test_the_macros_are_the_vectors(self):
        self.assertEqual(sorted(self.header.macros), sorted(self.vectors["macros"]))

    def test_the_functions_are_the_vectors(self):
        parsed = {fn.name: (flat(fn.ret), [(flat(p.type), p.name) for p in fn.params]) for fn in self.header.functions}
        expected = {fn["name"]: (flat(fn["returns"]), [(flat(t), n) for t, n in fn["params"]])
                    for fn in self.vectors["functions"]}
        self.assertEqual(parsed, expected)
        self.assertEqual(len(self.header.functions), 98)

    def test_the_defines_are_the_vectors(self):
        parsed = {name: gen.python_value(value) for name, value in self.header.defines if name != "CAVALRY_H"}
        self.assertEqual(sorted(parsed), sorted(self.vectors["defines"]))
        for name, value in self.vectors["defines"].items():
            got = eval(parsed[name], {"__builtins__": {}})  # the generator's own text, numbers and one string
            self.assertEqual(got, value, name)


class Package(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with open(gen.HEADER, encoding="utf-8") as f:
            cls.text = f.read()
        cls.header = gen.parse(cls.text)

    def committed(self, name):
        with open(os.path.join(gen.ROOT, "clients", "python", name), encoding="utf-8") as f:
            return f.read()

    def test_the_committed_package_is_what_the_header_gives(self):
        files = gen.write_python(self.header)
        # The client's two modules, and what the package is built from (work item 469; ADR 0166).
        self.assertEqual(sorted(files), ["LICENSE", "THIRD-PARTY-NOTICES.txt", "cavalry/__init__.py", "cavalry/_abi.py",
                                         "cavalry_package.py", "pyproject.toml"])
        for name, content in files.items():
            self.assertEqual(self.committed(name), content, name)

    def test_a_header_change_changes_the_binding(self):
        changed = gen.parse(self.text.replace("#define CAVALRY_MAX_IMAGES 256", "#define CAVALRY_MAX_IMAGES 512"))
        files = gen.write_python(changed)
        self.assertIn("CAVALRY_MAX_IMAGES = 512", files["cavalry/_abi.py"])
        self.assertNotEqual(files["cavalry/_abi.py"], self.committed("cavalry/_abi.py"))

    def test_the_binding_declares_every_function_with_its_types(self):
        abi = gen.write_python(self.header)["cavalry/_abi.py"]
        for fn in self.header.functions:
            self.assertIn(f'"{fn.name}": (', abi)
        self.assertIn("cavalry_fragment_handler_t = CFUNCTYPE(None, c_void_p, c_void_p, c_size_t, c_void_p)", abi)

    def test_the_per_message_functions_are_the_allocation_tests_and_load_through_pydll(self):
        """The eighteen functions `crates/cavalry-ffi/tests/allocations.rs` counts are the ones
        the binding keeps the GIL held across; every other function releases it, so an add
        that waits on the driver does not stop the process's other threads."""
        with open(os.path.join(gen.ROOT, "crates", "cavalry-ffi", "tests", "allocations.rs"), encoding="utf-8") as f:
            doc = "".join(line for line in f if line.startswith("//!"))
        self.assertEqual(sorted(gen.PER_MESSAGE), sorted(set(re.findall(r"`(cavalry_\w+)`", doc))))
        abi = gen.write_python(self.header)["cavalry/_abi.py"]
        self.assertIn("    library = ctypes.CDLL(path)\n", abi)
        self.assertIn("    held = ctypes.PyDLL(path)\n", abi)
        self.assertIn("function = getattr(held if name in PER_MESSAGE else library, name)", abi)
        for name in gen.PER_MESSAGE:
            self.assertIn(f'    "{name}",\n', abi.split("PER_MESSAGE = (", 1)[1].split(")", 1)[0])

    def test_a_publications_close_zeroes_the_claim_struct_before_the_abis_close(self):
        """The claim struct's `publication` field names the handle the close frees, and the
        ABI reads it on a commit, an abort or a reserved value, so `close` zeroes the struct
        before the ABI's close (spec/c-abi.md, "Which claim a struct names"); the runner's
        refusals round makes the three calls after a close, and this check fails without the
        zeroing every time, where a read of the freed handle may answer NO_CLAIM by luck."""
        code = gen.write_python(self.header)["cavalry/__init__.py"]
        publication = code.split("class Publication:", 1)[1].split("\nclass ", 1)[0]
        close = publication.split("    def close(self):\n", 1)[1]
        zeroed = close.index("ctypes.memset(ctypes.addressof(self._claim), 0, ctypes.sizeof(self._claim))")
        freed = close.index("self._abi.cavalry_publication_close(self._handle)")
        self.assertLess(zeroed, freed)
        self.assertLess(close.index("self._release()"), zeroed)

    def test_the_committed_log_reads_the_position_in_its_trampoline_and_keeps_a_refused_close_open(self):
        """The Python committed log (ADR 0070): the trampoline asks the header for the
        entry's position while the pointer is the ABI's, before the handler runs; the open
        returns None for the null handle of a driver with no member; and `close` drops its
        handle only when the ABI freed it, which a call refused from inside the log's own
        handler did not (spec/c-abi.md, "Calls during a claim or a poll")."""
        code = gen.write_python(self.header)["cavalry/__init__.py"]
        log = code.split("class CommittedLog:", 1)[1].split("\ndef abi_version", 1)[0]
        trampoline = log.split("    def _on_fragment(self, clientd, buffer, length, header):\n", 1)[1].split("    def _keep", 1)[0]
        self.assertIn("self._handler(body, self._header, self._abi.cavalry_committed_log_entry_position(header))", trampoline)
        self.assertLess(trampoline.index("self._header._pointer = header"),
                        trampoline.index("cavalry_committed_log_entry_position(header)"))
        self.assertEqual(log.count("self._abi.cavalry_committed_log_poll("), 2)  # the nested refusal and the poll itself
        close = log.split("    def close(self):\n", 1)[1]
        self.assertIn("if error is None or error.code != _abi.CAVALRY_ERR_POLLING:\n            self._handle = None", close)
        # Both reports of a short end, each None unless the ABI answered true.
        for report in ("failed_at", "withdrawn_at"):
            body = log.split(f"    def {report}(self):\n", 1)[1].split("\n    def ", 1)[0]
            self.assertIn(f"self._abi.cavalry_committed_log_{report}(self._handle, ctypes.byref(position))", body)
            self.assertIn("return position.value if ", body)
        # The third report, the lasting read of the image's fault (ADR 0080): the three
        # fields when the ABI answered true, None when it answered false.
        faulted = log.split("    def faulted(self):\n", 1)[1].split("\n    def ", 1)[0]
        self.assertIn("if not self._abi.cavalry_committed_log_faulted(self._handle, ctypes.byref(fault)):\n"
                      "            return None\n"
                      "        return fault.code, fault.session_id, fault.position", faulted)
        # A log whose constants cannot be read is closed, as the Go client closes one it
        # cannot return, after its error is read and before the error is raised.
        opened = log.split("    def __init__(self, abi, handle, client):\n", 1)[1].split("\n    def ", 1)[0]
        read = opened.index('error = _error(abi, "cavalry_committed_log_constants")')
        closed = opened.index("abi.cavalry_committed_log_close(handle, client._handle)")
        self.assertLess(opened.index("abi.cavalry_committed_log_constants(handle, ctypes.byref(constants)) != 0"), read)
        self.assertLess(read, closed)
        self.assertLess(closed, opened.index("raise error"))
        client = code.split("class Client:", 1)[1].split("\nclass ", 1)[0]
        self.assertIn("return CommittedLog(self._abi, handle.value, self) if handle.value else None", client)
        for name in ("cavalry_committed_log_poll", "cavalry_committed_log_entry_position"):
            self.assertIn(name, gen.PER_MESSAGE)

    def test_a_cluster_services_handler_answers_for_its_entry_and_a_failure_aborts_it(self):
        """The Python cluster service (ADR 0124). What the handler returns is its action:
        nothing or CONTINUE makes no call, since the ABI continues by itself, and BREAK and
        ABORT are passed on. A handler that raises, or returns what the ABI refuses as no
        action, has its entry aborted in the trampoline, and `poll` raises `HandlerError`
        once the ABI has returned, with the entries taken before that one as `fragments`.
        The entry handed over is the one struct the service keeps, the third argument is
        the service, and the body's view is released after the call."""
        cavalry = load_package()
        buffer = ctypes.create_string_buffer(b"hello", 5)

        class Abi:
            """A poll that hands over three entries, at positions 100, 200 and 300, as
            the ABI does: an abort leaves its entry and ends the poll, a break takes its
            entry and ends the poll, and a value that is no action is refused and leaves
            the action as it was."""

            def __init__(self):
                self.calls = []

            def cavalry_cluster_entry_values(self, header, values):
                values._obj.position = header * 100
                values._obj.type = cavalry.CAVALRY_CLUSTER_ENTRY_SESSION_MESSAGE
                return 0

            def cavalry_cluster_service_action(self, handle, action):
                self.calls.append(action)
                if action not in (cavalry.ABORT, cavalry.BREAK, cavalry.CONTINUE):
                    return -1
                self.action = action
                return 0

            def cavalry_cluster_service_poll(self, handle, client, trampoline, clientd, fragment_limit):
                taken = 0
                for header in (1, 2, 3):
                    self.action = cavalry.CONTINUE
                    trampoline(None, ctypes.addressof(buffer), 5, header)
                    if self.action == cavalry.ABORT:
                        break
                    taken += 1
                    if self.action == cavalry.BREAK:
                        break
                return taken

        class Client:
            _handle = 1

        abi = Abi()
        service = cavalry.ClusterService(abi, 2, Client())
        handed = []

        def taking(body, entry, service_):
            handed.append((bytes(body), entry.position, entry, service_, body))

        self.assertEqual(service.poll(taking, 16), 3)
        self.assertEqual([(h[0], h[1]) for h in handed], [(b"hello", 100), (b"hello", 200), (b"hello", 300)])
        self.assertTrue(all(h[2] is handed[0][2] and h[3] is service for h in handed))
        with self.assertRaises(ValueError):  # the view was released when its call returned
            bytes(handed[0][4])
        self.assertEqual(abi.calls, [])  # a handler that returns nothing makes no call
        self.assertEqual(service.poll(lambda body, entry, service_: cavalry.CONTINUE, 16), 3)
        self.assertEqual(abi.calls, [])
        self.assertEqual(service.poll(lambda body, entry, service_: cavalry.BREAK, 16), 1)
        self.assertEqual(abi.calls, [cavalry.BREAK])
        del abi.calls[:]
        self.assertEqual(service.poll(lambda body, entry, service_: cavalry.ABORT, 16), 0)
        self.assertEqual(abi.calls, [cavalry.ABORT])

        # A handler that raises on the second entry: aborted there, one entry taken.
        del abi.calls[:]
        cause = ValueError("the handler's own")

        def raising(body, entry, service_):
            if entry.position == 200:
                raise cause

        with self.assertRaises(cavalry.HandlerError) as raised:
            service.poll(raising, 16)
        error = raised.exception
        self.assertEqual((error.fragments, error.raised, error.cluster, error.committed_log), (1, 1, "service", False))
        self.assertIs(error.__cause__, cause)
        self.assertEqual(abi.calls, [cavalry.ABORT])
        self.assertEqual(service.poll(taking, 16), 3)  # nothing of the failure is left for the next poll

        # A handler that returns what is no action: refused by the ABI, then aborted.
        del abi.calls[:]
        with self.assertRaises(cavalry.HandlerError) as raised:
            service.poll(lambda body, entry, service_: 3, 16)
        error = raised.exception
        self.assertEqual((error.fragments, error.raised, error.cluster), (0, 1, "service"))
        self.assertIsInstance(error.__cause__, cavalry.CavalryError)
        self.assertEqual(error.__cause__.code, cavalry.CAVALRY_ERR_CLUSTER_ACTION)
        self.assertIn("the entry handler returned 3, which is no action: return nothing or cavalry.CONTINUE",
                      error.__cause__.message)
        self.assertTrue(error.__cause__.message.endswith(f"see {book_root()}reference/c-abi.html#constants"))
        self.assertEqual(abi.calls, [3, cavalry.ABORT])

        # A handler that returns True, as a call-back that says "handled" does: no
        # action, though True equals 1, the value of ABORT, which ctypes would pass
        # as that. The entry would be aborted at every poll and nothing raised. A
        # value that is no int is not passed to the ABI: the entry is aborted once,
        # and the poll raises with the ABI's code for a value that is no action.
        for value, shown in ((True, "True"), (False, "False"), (2.0, "2.0"), ("continue", "'continue'")):
            del abi.calls[:]
            with self.assertRaises(cavalry.HandlerError) as raised:
                service.poll(lambda body, entry, service_: value, 16)
            error = raised.exception
            self.assertEqual((error.fragments, error.raised, error.cluster), (0, 1, "service"), shown)
            self.assertIsInstance(error.__cause__, cavalry.CavalryError)
            self.assertEqual(error.__cause__.code, cavalry.CAVALRY_ERR_CLUSTER_ACTION)
            self.assertIn(f"the entry handler returned {shown}, which is no action", error.__cause__.message)
            self.assertEqual(abi.calls, [cavalry.ABORT], shown)
        self.assertEqual(service.poll(taking, 16), 3)  # and the next poll takes the entries

        # An int outside int32 is no action either, and is not passed to the ABI, where
        # ctypes would pass its low 32 bits: 2 ** 32 + 2 would be BREAK, which takes the
        # entry and ends the poll, and 2 ** 32 + 1 ABORT, with nothing raised (work item
        # 460). The message shows the value, or its size where Python writes no digits.
        self.assertEqual((ctypes.c_int32(2 ** 32 + cavalry.BREAK).value, ctypes.c_int32(2 ** 32 + cavalry.ABORT).value),
                         (cavalry.BREAK, cavalry.ABORT))
        for value, shown in ((2 ** 32 + cavalry.BREAK, "4294967298"), (2 ** 32 + cavalry.ABORT, "4294967297"),
                             (2 ** 31, "2147483648"), (-(2 ** 31) - 1, "-2147483649"),
                             (10 ** 5000, "an int of 16610 bits")):
            del abi.calls[:]
            with self.assertRaises(cavalry.HandlerError) as raised:
                service.poll(lambda body, entry, service_: value, 16)
            error = raised.exception
            self.assertEqual((error.fragments, error.raised, error.cluster), (0, 1, "service"), shown)
            self.assertIsInstance(error.__cause__, cavalry.CavalryError)
            self.assertEqual(error.__cause__.code, cavalry.CAVALRY_ERR_CLUSTER_ACTION)
            self.assertIn(f"the entry handler returned {shown}, which is no action", error.__cause__.message)
            self.assertEqual(abi.calls, [cavalry.ABORT], shown)
        class Long(int):
            pass

        for value, shown in ((Long(10 ** 5000), "an int of 16610 bits"),
                             ([10 ** 5000], "a list whose text Python does not write")):
            del abi.calls[:]
            with self.assertRaises(cavalry.HandlerError) as raised:
                service.poll(lambda body, entry, service_: value, 16)
            self.assertIn(f"the entry handler returned {shown}, which is no action", raised.exception.__cause__.message)
            self.assertEqual(abi.calls, [cavalry.ABORT], shown)
        for value in (2 ** 31 - 1, -(2 ** 31)):  # the ends of the range are passed, and the ABI refuses them
            del abi.calls[:]
            with self.assertRaises(cavalry.HandlerError):
                service.poll(lambda body, entry, service_: value, 16)
            self.assertEqual(abi.calls, [value, cavalry.ABORT])
        self.assertEqual(service.poll(taking, 16), 3)

        # An exception that is not an `Exception` aborts the entry too, and is raised as itself.
        del abi.calls[:]

        def interrupted(body, entry, service_):
            raise KeyboardInterrupt()

        with self.assertRaises(KeyboardInterrupt):
            service.poll(interrupted, 16)
        self.assertEqual(abi.calls, [cavalry.ABORT])

        # The poll takes no lock, and it is in no `with`: the client's lock is taken by
        # the service's open and close alone (clients/python/README.md, "Threads").
        code = gen.write_python(self.header)["cavalry/__init__.py"]
        source = code.split("class ClusterService:", 1)[1].split("\ndef abi_version", 1)[0]
        poll = source.split("    def poll(self, handler, fragment_limit):\n", 1)[1].split("\n    def ", 1)[0]
        self.assertNotIn("_lock", poll.split('"""', 2)[2])
        self.assertEqual(poll.count("self._abi.cavalry_cluster_service_poll("), 2)  # the nested refusal and the poll itself
        close = source.split("    def close(self):\n", 1)[1]
        self.assertIn("with self._client._lock:", close)
        self.assertIn("if error is None or error.code != _abi.CAVALRY_ERR_POLLING:\n            self._handle = None", close)
        for name in ("cavalry_cluster_service_poll", "cavalry_cluster_entry_values", "cavalry_cluster_service_reply",
                     "cavalry_cluster_service_action"):
            self.assertIn(name, gen.PER_MESSAGE)

    def test_the_images_are_a_refusal_where_the_abi_refuses_them(self):
        """Work item 468. The ABI refuses a subscription's image count, and its image at an
        index, from inside a handler of the subscription's own poll, with the code for a
        call during a poll, and after the subscription's own close, when the client hands
        it a null handle. It answers -1 for the count and no image for the index, which is
        also its answer for an index past the count, and a success clears no error.
        The list read that -1 as a count and returned an empty list, and the image at an
        index was None.
        Now the list and the image at an index are each the refusal the client gives for
        a call the ABI refused: `CavalryError` with the ABI's function, code and message. The image at an
        index asks the count when the ABI hands back no image, and the count's refusal
        is the answer. The count itself still returns -1."""
        cavalry = load_package()

        class Abi:
            """A subscription's ABI: a count the test sets, an image at each index below
            `present` and none past it, and a thread's error with the code for a call
            during a poll and a message of this stand-in's own, with a real anchor."""

            def __init__(self):
                self.count = 2
                self.present = 0
                self.asked = []
                self.counted = 0

            def cavalry_subscription_constants(self, handle, constants):
                constants._obj.channel = b"cavalry:ipc"
                return 0

            def cavalry_subscription_image_count(self, handle):
                self.counted += 1
                return self.count

            def cavalry_subscription_image_at_index(self, handle, index):
                self.asked.append(index)
                return 1000 + index if index < self.present else 0

            def cavalry_image_constants(self, pointer, constants):
                constants._obj.source_identity = b"127.0.0.1:40123"
                constants._obj.session_id = pointer
                return 0

            def cavalry_errcode(self):
                return cavalry.CAVALRY_ERR_POLLING

            def cavalry_errmsg(self):
                return f"refused during a poll; see {book_root()}reference/c-abi.html#calls-during-a-claim-or-a-poll".encode()

        abi = Abi()
        subscription = cavalry.Subscription(abi, 3)
        # Two images that are there: the list asks the count once and each image once,
        # and no count is asked for an image the ABI handed over.
        abi.present = 2
        self.assertEqual([image.session_id for image in subscription.images()], [1000, 1001])
        self.assertEqual((abi.asked, abi.counted), ([0, 1], 1))
        self.assertEqual(subscription.image_at_index(1).session_id, 1001)
        self.assertEqual(abi.counted, 1)
        # No image at an index: the count is asked, and a count from zero means the index
        # is past it, None and no refusal. The stand-in's list then has None entries, which
        # the ABI's own count and images do not give outside a poll.
        self.assertIsNone(subscription.image_at_index(7))
        self.assertEqual(abi.counted, 2)
        abi.present, abi.asked = 0, []
        self.assertEqual(subscription.images(), [None, None])
        self.assertEqual(abi.asked, [0, 1])
        abi.count = 0
        self.assertEqual(subscription.images(), [])
        for refused in (-1, -2):
            for ask, asked in ((subscription.images, []), (lambda: subscription.image_at_index(0), [0])):
                abi.count, abi.asked = refused, []
                self.assertEqual(subscription.image_count(), refused)
                with self.assertRaises(cavalry.CavalryError) as raised:
                    ask()
                error = raised.exception
                self.assertEqual((error.function, error.code),
                                 ("cavalry_subscription_image_count", cavalry.CAVALRY_ERR_POLLING))
                self.assertTrue(error.message.endswith("#calls-during-a-claim-or-a-poll"), error.message)
                self.assertEqual(abi.asked, asked)  # the list asks for no image after the count's refusal

    def test_every_integer_argument_of_a_command_or_an_add_is_refused_outside_its_range(self):
        """Work item 460 (ADR 0162). ctypes passes a Python int that a parameter cannot hold
        as its low bits, another value, with nothing said: a truncate at 2 ** 64 + 5 was a
        truncate at 5. The binding gives every integer parameter of a function that is not
        per-message a checking type made from the header's type and the parameter's name,
        which refuses what the parameter cannot hold before the ABI is called, and passes
        an integer in range exactly: an `int`, a value with an `__index__` as a numpy
        integer has, a member of an `IntEnum`, and a value of the parameter's own ctypes
        type. A `bool` is refused. A per-message function keeps the plain type."""
        load_package()
        abi = sys.modules["cavalry._abi"]
        plain = tuple(getattr(ctypes, name) for name in gen.INTEGER_CTYPES)

        class Indexed:
            def __index__(self):
                return 7

        class Seven(enum.IntEnum):
            SEVEN = 7

        class Liar(int):
            """An `int` whose comparisons say it is in every range."""

            def __le__(self, other):
                return True

            __ge__ = __lt__ = __gt__ = __le__

        class Passes:
            """An object that says what ctypes passes for it, in ctypes' own way."""

            def __init__(self, value):
                self._as_parameter_ = value

        class NoIndex:
            __index__ = None

        class TextIndex:
            def __index__(self):
                return "7"

        expected = [(fn.name, param.name) for fn in self.header.functions if fn.name not in gen.PER_MESSAGE
                    for param in fn.params if gen.ctype(param.type, self.header, function_param=True) in gen.INTEGER_CTYPES]
        self.assertEqual(len(expected), 19)
        checked = []
        for name, (restype, argtypes) in abi.FUNCTIONS.items():
            for argtype in argtypes:
                if name in abi.PER_MESSAGE:
                    self.assertFalse(hasattr(argtype, "parameter"), name)
                    continue
                self.assertNotIn(argtype, plain, f"{name} takes a bare integer")
                if not hasattr(argtype, "parameter"):
                    continue
                checked.append((name, argtype.parameter))
                least, greatest, where = argtype.least, argtype.greatest, (name, argtype.parameter)
                for held in (least, greatest, 0):
                    taken = argtype.from_param(held)
                    self.assertIs(type(taken), argtype.ctype, where)
                    self.assertEqual(taken.value, held, where)
                for like in (Indexed(), Seven.SEVEN, Liar(7)):
                    self.assertEqual(argtype.from_param(like).value, 7, where)
                own = argtype.ctype(7)
                self.assertIs(argtype.from_param(own), own, where)
                self.assertIs(argtype.from_param(Passes(own)), own, where)
                self.assertEqual(argtype.from_param(Passes(7)).value, 7, where)
                # A ctypes value of another type is not the parameter's: ctypes refused
                # one before, and a value of 32 bits is not handed over for 64.
                other = ctypes.c_int64(7) if argtype.ctype is not ctypes.c_int64 else ctypes.c_int32(7)
                for refused in (other, ctypes.c_double(7), Passes(other), NoIndex(), TextIndex()):
                    with self.assertRaises(TypeError) as raised:
                        argtype.from_param(refused)
                    self.assertTrue(str(raised.exception).startswith(f"{argtype.parameter}: an int from {least} to "
                                                                     f"{greatest} expected, "), raised.exception)
                for refused, error in ((least - 1, OverflowError), (greatest + 1, OverflowError),
                                       (2 ** 64 + 5, OverflowError), (-(2 ** 64) - 5, OverflowError),
                                       (10 ** 5000, OverflowError), (Liar(2 ** 64 + 5), OverflowError),
                                       (1.5, TypeError), (7.0, TypeError), (True, TypeError), (False, TypeError),
                                       (None, TypeError), ("7", TypeError), (b"7", TypeError)):
                    with self.assertRaises(error) as raised:
                        argtype.from_param(refused)
                    message = str(raised.exception)
                    # The parameter and its range first, then what was wrong with the value,
                    # then what to do and the section that explains it (CLAUDE.md).
                    self.assertTrue(message.startswith(f"{argtype.parameter}: an int from {least} to {greatest} "
                                                       f"expected, "), message)
                    if error is OverflowError:
                        side = "below" if int.__index__(refused) < least else "above"
                        self.assertIn(f", and the one given is {side} that range; ctypes would pass its low "
                                      f"{8 * ctypes.sizeof(argtype.ctype)} bits, another value. ", message)
                    else:
                        self.assertIn(f", and a {type(refused).__name__} was given. ", message)
                    self.assertTrue(message.endswith("Pass an int in that range. See "
                                                     "clients/python/README.md#what-it-must-never-do"), message)
        self.assertEqual(checked, expected)
        ranges = {argtype.parameter: (argtype.least, argtype.greatest)
                  for name in ("cavalry_truncate_recording", "cavalry_add_subscription",
                               "cavalry_subscription_image_at_index")
                  for argtype in abi.FUNCTIONS[name][1] if hasattr(argtype, "parameter")}
        self.assertEqual(ranges, {"recording_id": (-(2 ** 63), 2 ** 63 - 1), "position": (-(2 ** 63), 2 ** 63 - 1),
                                  "stream_id": (-(2 ** 31), 2 ** 31 - 1),
                                  "index": (0, 2 ** (8 * ctypes.sizeof(ctypes.c_size_t)) - 1)})
        # Through ctypes itself, on a function of the C library that takes one int64: the
        # plain type passes another value, and the checking type refuses, as
        # `ctypes.ArgumentError` with the parameter's name in its text.
        position = abi.FUNCTIONS["cavalry_truncate_recording"][1][2]
        absolute = ctypes.CDLL(None).llabs
        absolute.restype, absolute.argtypes = ctypes.c_int64, [ctypes.c_int64]
        self.assertEqual(absolute(2 ** 64 + 5), 5)
        self.assertEqual(absolute(Indexed()), 7)  # what ctypes did with an integer-like value, and still does
        self.assertEqual(absolute(Passes(-5)), 5)
        absolute.argtypes = [position]
        for held, answer in ((-7, 7), (Indexed(), 7), (Seven.SEVEN, 7), (ctypes.c_int64(-9), 9), (Passes(-5), 5)):
            self.assertEqual(absolute(held), answer)
        for refused in (2 ** 64 + 5, 2 ** 63, -(2 ** 63) - 1, Liar(2 ** 64 + 5), 1.5, True, ctypes.c_int32(7),
                        Passes(2 ** 64 + 5)):
            with self.assertRaises(ctypes.ArgumentError) as raised:
                absolute(refused)
            self.assertIn("position: an int from -9223372036854775808 to 9223372036854775807 expected",
                          str(raised.exception))
        with open(os.path.join(gen.ROOT, "clients", "python", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertIn("what-it-must-never-do", slugs)
        # A scalar that no checking type reads fails the generator: a `bool` parameter.
        with_bool = gen.parse(self.text.replace("int cavalry_stop_replay(cavalry_t *client,",
                                                "int cavalry_stop_replay(cavalry_t *client, bool now,", 1))
        self.assertNotEqual(with_bool.functions, self.header.functions)
        with self.assertRaises(SystemExit) as failed:
            gen.write_python(with_bool)
        self.assertIn("cavalry_stop_replay's now is a bool, which ctypes converts", str(failed.exception))

    def test_a_per_message_functions_integer_is_read_by_the_client_and_the_generator_holds_its_list(self):
        """Work item 460 (ADR 0162), on a message's path, where the binding's types stay
        plain. Each per-message function that takes its caller's integer refuses one its
        parameter cannot hold before the ABI is called, and passes an integer in range as
        the exact `int` it is: a claim's length and each of the four polls' fragment limit
        through `_size`, the reserved value, a reply's session and a timer's id and
        deadline through `_int64`. The generator fails on a list,
        `PER_MESSAGE_INTEGERS`, that the header or the client's text does not bear out."""
        cavalry = load_package()
        size_max = 2 ** (8 * ctypes.sizeof(ctypes.c_size_t)) - 1
        int64 = (-(2 ** 63), 2 ** 63 - 1)

        class Indexed:
            def __index__(self):
                return 7

        class Seven(enum.IntEnum):
            SEVEN = 7

        class Liar(int):
            def __le__(self, other):
                return True

            __ge__ = __lt__ = __gt__ = __le__

        class Passes:
            """An object that says what ctypes passes for it, in ctypes' own way."""

            def __init__(self, value):
                self._as_parameter_ = value

        class NoIndex:
            __index__ = None

        class TextIndex:
            def __index__(self):
                return "7"

        class Abi:
            """Every function of the ABI: a `_constants` call answers 0 and gives its
            struct a channel where it has one, and every other call is recorded and
            answers -1."""

            def __init__(self):
                self.calls = []

            def __getattr__(self, name):
                def call(*arguments):
                    if name.endswith("_constants"):
                        constants = arguments[1]._obj
                        if hasattr(constants, "channel"):
                            constants.channel = b"cavalry:ipc"
                        return 0
                    self.calls.append((name, arguments))
                    return -1
                return call

        class Client:
            _handle = 1
            _lock = threading.Lock()

        abi = Abi()
        publication = cavalry.Publication(abi, 2)
        subscription = cavalry.Subscription(abi, 3)
        log = cavalry.CommittedLog(abi, 4, Client())
        session = cavalry.ClusterSession(abi, 5)
        service = cavalry.ClusterService(abi, 6, Client())

        def handler(*arguments):
            return None

        # (the call with the argument in place, the ABI function, where the argument is among
        # the ABI call's, the parameter's name, its range)
        cases = [
            (lambda v: publication.try_claim(v), "cavalry_publication_try_claim", 1, "length", (0, size_max)),
            (lambda v: publication.set_reserved_value(v), "cavalry_buffer_claim_set_reserved_value", 1, "value", int64),
            (lambda v: subscription.poll(handler, v), "cavalry_subscription_poll", 3, "fragment_limit", (0, size_max)),
            (lambda v: log.poll(handler, v), "cavalry_committed_log_poll", 3, "fragment_limit", (0, size_max)),
            (lambda v: session.poll(handler, v), "cavalry_cluster_session_poll", 3, "fragment_limit", (0, size_max)),
            (lambda v: service.poll(handler, v), "cavalry_cluster_service_poll", 4, "fragment_limit", (0, size_max)),
            (lambda v: service.reply(v, b"m"), "cavalry_cluster_service_reply", 1, "session_id", int64),
            (lambda v: service.schedule_timer(v, 7), "cavalry_cluster_service_schedule_timer", 1, "correlation_id",
             int64),
            (lambda v: service.schedule_timer(7, v), "cavalry_cluster_service_schedule_timer", 2, "deadline", int64),
            (lambda v: service.cancel_timer(v), "cavalry_cluster_service_cancel_timer", 1, "correlation_id", int64),
        ]
        self.assertEqual(sorted({(function, parameter) for _, function, _, parameter, _ in cases}),
                         sorted(key for key, by in gen.PER_MESSAGE_INTEGERS.items() if by in ("_size", "_int64")))
        for call, function, at, parameter, (least, greatest) in cases:
            where = (function, parameter)
            anchor = "a-services-timers" if "timer" in function else "what-it-must-never-do"
            own, other = ((ctypes.c_size_t(7), ctypes.c_int64(7)) if least == 0
                          else (ctypes.c_int64(7), ctypes.c_int32(7)))
            for held in (least, greatest, 7, Indexed(), Seven.SEVEN, Liar(7), own, Passes(7), Passes(own)):
                del abi.calls[:]
                call(held)
                self.assertEqual([name for name, _ in abi.calls], [function], where)
                passed = abi.calls[0][1][at]
                if held is own or (type(held) is Passes and held._as_parameter_ is own):
                    self.assertIs(passed, own, where)  # the parameter's own ctypes type, as it is
                else:
                    self.assertIs(type(passed), int, where)  # the exact int, whatever gave it
                    self.assertEqual(passed, 7 if type(held) is Passes else int.__index__(held.__index__()), where)
            # What ctypes refused before is refused still, with the parameter's name: a
            # ctypes value of another type, and an `__index__` that gives no int.
            for refused in (other, ctypes.c_double(7), Passes(other), Passes(7.0), NoIndex(), TextIndex()):
                del abi.calls[:]
                with self.assertRaises(TypeError) as raised:
                    call(refused)
                self.assertEqual(abi.calls, [], where)
                self.assertTrue(str(raised.exception).startswith(f"{parameter}: an int from {least} to {greatest} "
                                                                 f"expected, "), raised.exception)
                self.assertIn(f"and a {type(refused).__name__} was given. ", str(raised.exception))
            for refused, error in ((least - 1, OverflowError), (greatest + 1, OverflowError),
                                   (2 ** 64 + 5, OverflowError), (10 ** 5000, OverflowError),
                                   (Liar(2 ** 64 + 5), OverflowError), (1.5, TypeError), (7.0, TypeError),
                                   (True, TypeError), (False, TypeError), (None, TypeError), ("7", TypeError)):
                del abi.calls[:]
                with self.assertRaises(error) as raised:
                    call(refused)
                self.assertEqual(abi.calls, [], where)  # nothing reached the ABI
                message = str(raised.exception)
                self.assertTrue(message.startswith(f"{parameter}: an int from {least} to {greatest} expected, "
                                                   f"{'a size_t' if least == 0 else 'an int64'}, and "), message)
                if error is OverflowError:
                    side = "below" if int.__index__(refused) < least else "above"
                    self.assertIn(f"the one given is {side} that range; ctypes would pass ", message)
                else:
                    self.assertIn(f"a {type(refused).__name__} was given. ", message)
                self.assertIn("Pass an int in that range", message)
                self.assertTrue(message.endswith(f"See clients/python/README.md#{anchor}"), message)

        # The generator's list against the header and the client's text.
        gen.check_per_message_integers(self.header, gen.PER_MESSAGE_INTEGERS, gen.PYTHON_CLIENT)
        self.assertEqual(len(gen.PER_MESSAGE_INTEGERS), 14)
        key = ("cavalry_publication_try_claim", "length")
        guard = '            length = _size(length, "length")\n'
        without = {k: v for k, v in gen.PER_MESSAGE_INTEGERS.items() if k != key}
        reply = "self._abi.cavalry_cluster_service_reply(self._handle, session_id, message, len(message))"
        offer = "self._abi.cavalry_publication_offer(self._handle, message, len(message))"
        test = "        if type(length) is not int or not 0 <= length <= _SIZE_MAX:\n"
        for text in (guard, reply, offer, test):
            self.assertEqual(gen.PYTHON_CLIENT.count(text), 1, text)
        listed = gen.PER_MESSAGE_INTEGERS
        for integers, client, said in (
                (without, gen.PYTHON_CLIENT, "does not say who reads cavalry_publication_try_claim's length"),
                ({**listed, ("cavalry_truncate_recording", "position"): "_int64"}, gen.PYTHON_CLIENT,
                 "names cavalry_truncate_recording's position that is no integer parameter of a per-message"),
                ({**listed, ("cavalry_publication_try_claim", "size"): "_size"}, gen.PYTHON_CLIENT,
                 "names cavalry_publication_try_claim's size that is no integer parameter"),
                ({**listed, key: "nobody"}, gen.PYTHON_CLIENT,
                 "says 'nobody' reads cavalry_publication_try_claim's length"),
                # A reader is for its C type: `_int64` would pass a length of -1 on to a size_t.
                ({**listed, key: "_int64"}, gen.PYTHON_CLIENT.replace(guard, '            length = _int64(length, "length")\n'),
                 "says _int64 reads cavalry_publication_try_claim's length, which is a c_size_t: _int64 reads a c_int64"),
                ({**listed, ("cavalry_cluster_service_reply", "session_id"): "_size"}, gen.PYTHON_CLIENT,
                 "says _size reads cavalry_cluster_service_reply's session_id, which is a c_int64"),
                ({**listed, ("cavalry_cluster_service_reply", "session_id"): "the client's own"}, gen.PYTHON_CLIENT,
                 "says the client's own reads cavalry_cluster_service_reply's session_id, which is a c_int64"),
                ({**listed, ("cavalry_cluster_service_action", "action"): "_int64"}, gen.PYTHON_CLIENT,
                 "says _int64 reads cavalry_cluster_service_action's action, which is a c_int"),
                # What the list says is what the function does, for the argument it names.
                ({**listed, key: "the client's own"}, gen.PYTHON_CLIENT,
                 "says the client's own reads cavalry_publication_try_claim's length, and the function"),
                ({**listed, ("cavalry_publication_offer", "length"): "_size"}, gen.PYTHON_CLIENT,
                 "says _size reads cavalry_publication_offer's length, and the function"),
                (listed, gen.PYTHON_CLIENT.replace(guard, "            pass\n"),
                 "says _size reads cavalry_publication_try_claim's length, and the function"),
                (listed, gen.PYTHON_CLIENT.replace(test, "        if type(length) is not int:\n"),
                 "says _size reads cavalry_publication_try_claim's length, and the function"),
                (listed, gen.PYTHON_CLIENT.replace(test, "        if not 0 <= length <= _SIZE_MAX:\n"),
                 "says _size reads cavalry_publication_try_claim's length, and the function"),
                (listed, gen.PYTHON_CLIENT.replace("self._abi.cavalry_publication_try_claim(self._handle, length, ",
                                                   "self._abi.cavalry_publication_try_claim(self._handle, size, "),
                 "says _size reads cavalry_publication_try_claim's length, and the function"),
                (listed, gen.PYTHON_CLIENT.replace("not _INT32_MIN <= action <= _INT32_MAX", "False"),
                 "says the trampoline reads cavalry_cluster_service_action's action, and the function"),
                (listed, gen.PYTHON_CLIENT.replace("self._abi.cavalry_cluster_service_action(self._handle, ABORT)",
                                                   "self._abi.cavalry_cluster_service_action(self._handle, BREAK)"),
                 "says the trampoline reads cavalry_cluster_service_action's action, and the function"),
                (listed, gen.PYTHON_CLIENT.replace(offer, offer.replace("len(message)", "length")),
                 "says the client's own reads cavalry_publication_offer's length, and the function"),
                # A `len` elsewhere in the call does not stand for the argument's own.
                (listed, gen.PYTHON_CLIENT.replace(offer, offer.replace("message, len(message)", "message[:len(message)], length")),
                 "says the client's own reads cavalry_publication_offer's length, and the function"),
                (listed, gen.PYTHON_CLIENT.replace(reply, reply.replace("len(message)", "len(message), 0")),
                 "calls cavalry_cluster_service_reply with 5 arguments, and the header gives it 4")):
            with self.assertRaises(SystemExit) as failed:
                gen.check_per_message_integers(self.header, integers, client)
            self.assertIn(said, str(failed.exception))
        # And `write_python` makes the check: with a line taken out, nothing is written.
        kept = gen.PER_MESSAGE_INTEGERS
        try:
            gen.PER_MESSAGE_INTEGERS = without
            with self.assertRaises(SystemExit):
                gen.write_python(self.header)
        finally:
            gen.PER_MESSAGE_INTEGERS = kept

    def test_a_cluster_services_timer_calls_are_one_abi_call_each_and_return_its_answer(self):
        """The Python cluster service's timers (ADR 0157): `schedule_timer` and
        `cancel_timer` are one ABI call each, with the service's handle, the id and the
        deadline as they were given, any int64, and each returns what the ABI answered,
        a timer code, 0 or -1, raising for none of them. An id or a deadline that is no
        int64 is refused before the ABI is called: ctypes would pass an `int` outside
        the range as its low 64 bits, another timer or another deadline."""
        cavalry = load_package()

        class Abi:
            def __init__(self):
                self.calls = []
                self.answers = [cavalry.CAVALRY_CLUSTER_TIMER_SCHEDULED, cavalry.CAVALRY_CLUSTER_TIMER_REFUSED, -1,
                                0, -1]

            def cavalry_cluster_service_schedule_timer(self, handle, correlation_id, deadline):
                self.calls.append(("schedule", handle, correlation_id, deadline))
                return self.answers.pop(0)

            def cavalry_cluster_service_cancel_timer(self, handle, correlation_id):
                self.calls.append(("cancel", handle, correlation_id))
                return self.answers.pop(0)

        abi = Abi()
        service = cavalry.ClusterService(abi, 2, object())
        most, least = 2 ** 63 - 1, -(2 ** 63)
        self.assertEqual(service.schedule_timer(most, least), cavalry.CAVALRY_CLUSTER_TIMER_SCHEDULED)
        self.assertEqual(service.schedule_timer(0, 1_700_000_000_050), cavalry.CAVALRY_CLUSTER_TIMER_REFUSED)
        self.assertEqual(service.schedule_timer(7, 7), -1)
        self.assertEqual(service.cancel_timer(least), 0)
        self.assertEqual(service.cancel_timer(7), -1)
        self.assertEqual(abi.calls, [("schedule", 2, most, least), ("schedule", 2, 0, 1_700_000_000_050),
                                     ("schedule", 2, 7, 7), ("cancel", 2, least), ("cancel", 2, 7)])
        made = list(abi.calls)
        for refused, error in ((most + 1, OverflowError), (least - 1, OverflowError), (2 ** 64 + 5, OverflowError),
                               (10 ** 5000, OverflowError),  # no digits in the message: Python writes none this long
                               (1.5, TypeError), (7.0, TypeError), ("7", TypeError), (None, TypeError),
                               (True, TypeError), (False, TypeError)):
            for call in (lambda: service.schedule_timer(refused, 7), lambda: service.schedule_timer(7, refused),
                         lambda: service.cancel_timer(refused)):
                with self.assertRaises(error) as raised:
                    call()
                message = str(raised.exception)
                self.assertIn(f": an int from {least} to {most} expected, an int64, and ", message)
                # CLAUDE.md: the message says what to do next and names the anchor that
                # explains it, a heading of the README.
                self.assertIn("Pass an int in that range: for a timer's id, one the program chose, such as "
                              "entry.session_id; for a deadline, the cluster's time in milliseconds, such as "
                              "entry.timestamp + round(seconds * 1000).", message)
                self.assertTrue(message.endswith("See clients/python/README.md#a-services-timers"), message)
        self.assertEqual(abi.calls, made)  # nothing reached the ABI
        with open(os.path.join(gen.ROOT, "clients", "python", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertIn("a-services-timers", slugs)
        # What the reader is for: through ctypes itself such an int is another value.
        self.assertEqual(ctypes.c_int64(most + 1).value, least)
        self.assertEqual(ctypes.c_int64(2 ** 64 + 5).value, 5)

    def test_a_cluster_sessions_poll_hands_every_reply_over_and_raises_after_it(self):
        """The Python cluster session (ADR 0124): the trampoline reads each reply's values
        into the one struct the session keeps before the handler runs, every reply the
        ABI hands over reaches the handler whether or not an earlier call raised, and
        `poll` raises `HandlerError` once the ABI has returned. `closed()` is the reason
        or None, and `close` drops its handle only when the ABI freed it."""
        cavalry = load_package()
        buffer = ctypes.create_string_buffer(b"1:hello", 7)

        class Abi:
            closed = None
            close_code = 0

            def cavalry_cluster_session_constants(self, handle, constants):
                constants._obj.session_id = 7
                constants._obj.max_message_length = 1312
                return 0

            def cavalry_cluster_reply_values(self, header, values):
                values._obj.leadership_term_id = header
                values._obj.timestamp = header * 1000
                return 0

            def cavalry_cluster_session_poll(self, handle, trampoline, clientd, fragment_limit):
                for header in (1, 2, 3):
                    trampoline(None, ctypes.addressof(buffer), 7, header)
                return 3

            def cavalry_cluster_session_offer(self, handle, message, length):
                return 64 + length

            def cavalry_cluster_session_closed(self, handle):
                return self.closed

            def cavalry_cluster_session_close(self, handle):
                return self.close_code

            def cavalry_errcode(self):
                return cavalry.CAVALRY_ERR_POLLING

            def cavalry_errmsg(self):
                return b"refused from inside the handler"

        abi = Abi()
        session = cavalry.ClusterSession(abi, 2)
        self.assertEqual((session.session_id, session.max_message_length), (7, 1312))
        self.assertEqual(session.offer(b"hello"), 69)
        handed = []

        def reading(body, reply):
            handed.append((bytes(body), reply.leadership_term_id, reply.timestamp, reply))
            if reply.leadership_term_id == 2:
                raise ValueError("the reply handler's own")

        with self.assertRaises(cavalry.HandlerError) as raised:
            session.poll(reading, 16)
        error = raised.exception
        self.assertEqual((error.fragments, error.raised, error.cluster, error.committed_log), (3, 1, "session", False))
        self.assertIsInstance(error.__cause__, ValueError)
        self.assertEqual([h[:3] for h in handed], [(b"1:hello", 1, 1000), (b"1:hello", 2, 2000), (b"1:hello", 3, 3000)])
        self.assertTrue(all(h[3] is handed[0][3] for h in handed))
        self.assertEqual(session.poll(lambda body, reply: None, 16), 3)
        self.assertIsNone(session.closed())
        abi.closed = b"TIMEOUT"
        self.assertEqual(session.closed(), "TIMEOUT")
        # A close the ABI refuses from inside the session's own handler leaves the session
        # open; any other answer frees it, and a second close does nothing.
        abi.close_code = -1
        with self.assertRaises(cavalry.CavalryError):
            session.close()
        self.assertEqual(session._handle, 2)
        abi.close_code = 0
        session.close()
        self.assertIsNone(session._handle)
        session.close()
        for name in ("cavalry_cluster_session_offer", "cavalry_cluster_session_poll", "cavalry_cluster_reply_values"):
            self.assertIn(name, gen.PER_MESSAGE)

    def test_offer_takes_bytes_and_refuses_a_str(self):
        """`c_void_p` took a `str` as its `wchar_t` buffer, so `offer("hello")` published
        `h\\0\\0\\0e`; the binding's `c_char_p` refuses it, and every other non-bytes form,
        before the ABI is called. The fragment handler's buffer stays an address."""
        abi = gen.write_python(self.header)["cavalry/_abi.py"]
        self.assertIn('"cavalry_publication_offer": (c_int64, [c_void_p, c_char_p, c_size_t]),', abi)
        _abi = load_package()._abi
        buffer = _abi.FUNCTIONS["cavalry_publication_offer"][1][1]
        self.assertIs(buffer, ctypes.c_char_p)
        for refused in ("hello", bytearray(b"hello"), memoryview(b"hello"), 5):
            with self.assertRaises(TypeError, msg=type(refused).__name__):
                buffer.from_param(refused)
        buffer.from_param(b"hello")
        buffer.from_param(ctypes.create_string_buffer(5))
        # A cluster session's offer and a cluster service's reply take their bytes the
        # same way (ADR 0124).
        self.assertIn('"cavalry_cluster_session_offer": (c_int64, [c_void_p, c_char_p, c_size_t]),', abi)
        self.assertIn('"cavalry_cluster_service_reply": (c_int, [c_void_p, c_int64, c_char_p, c_size_t]),', abi)

    def test_a_header_without_what_the_version_check_reads_fails_to_generate(self):
        for removed, name in (("#define CAVALRY_ERR_ABI_VERSION 135\n", "CAVALRY_ERR_ABI_VERSION"),
                              ("int cavalry_abi_version(void);\n", "cavalry_abi_version")):
            self.assertIn(removed, self.text)
            with self.assertRaises(SystemExit) as raised:
                gen.write_python(gen.parse(self.text.replace(removed, "")))
            self.assertIn(f"{name} is not in the header", str(raised.exception))

    def test_load_checks_the_abi_version_before_any_other_function(self):
        """spec/c-abi.md, "Versions and what a reader rejects": a generated client calls
        `cavalry_abi_version()` when it loads the library, before any other function. A
        library of another version is refused with CavalryError naming both numbers, and
        nothing else of it is touched; a library of the package's version is bound whole,
        `cavalry_abi_version` first."""
        _abi = load_package()._abi

        class Library:
            def __init__(self, version):
                self.touched = []
                self.version = version

            def __getattr__(self, name):
                self.touched.append(name)
                function = (lambda: self.version) if name == "cavalry_abi_version" else (lambda *args: 0)
                setattr(self, name, function)
                return function

        package = _abi.CAVALRY_ABI_VERSION
        for found in (package + 1, package - 1):
            library = Library(found)
            with mock.patch.object(ctypes, "CDLL", lambda path: library), \
                    mock.patch.object(ctypes, "PyDLL", lambda path: self.fail("PyDLL opened before the check")):
                with self.assertRaises(sys.modules["cavalry"].CavalryError) as raised:
                    _abi.load("libcavalry_ffi.so")
            self.assertEqual(library.touched, ["cavalry_abi_version"])
            self.assertEqual(raised.exception.code, _abi.CAVALRY_ERR_ABI_VERSION)
            self.assertEqual(raised.exception.function, "cavalry_abi_version")
            self.assertIn(f"is ABI version {found} and", raised.exception.message)
            self.assertIn(f"from a header of ABI version {package};", raised.exception.message)
            self.assertIn("python3 clients/generate.py python", raised.exception.message)
            # An installed package loads its own library before the variable is read, so the
            # message names what changes the library there (work item 469; ADR 0166).
            for remedy in ("build the package again after `cargo build --release -p cavalry-ffi --lib`",
                           "clients/python/README.md#the-package", "before CAVALRY_FFI_LIBRARY is read",
                           "`Client(library_path=...)`"):
                self.assertIn(remedy, raised.exception.message)
            self.assertIn(f"{book_root()}reference/c-abi.html#versions-and-what-a-reader-rejects", raised.exception.message)
        library, held = Library(package), Library(package)
        with mock.patch.object(ctypes, "CDLL", lambda path: library), mock.patch.object(ctypes, "PyDLL", lambda path: held):
            self.assertIs(_abi.load("libcavalry_ffi.so"), library)
        self.assertEqual(library.touched[0], "cavalry_abi_version")
        self.assertEqual(sorted(library.touched + held.touched), sorted(_abi.FUNCTIONS))
        self.assertEqual(sorted(held.touched), sorted(_abi.PER_MESSAGE))

    def test_header_values_returns_the_one_frame_struct_it_keeps(self):
        """ctypes builds a new object on every read of a struct field, so `values()` keeps
        one over its struct's memory: every call returns it, and it reads what the latest
        `cavalry_header_values` wrote."""
        cavalry = load_package()

        class Abi:
            session_id = 0

            def cavalry_header_values(self, pointer, values):
                if pointer is None:
                    return -1
                self.session_id += 1
                values._obj.frame.session_id = self.session_id  # the struct `byref` points at
                return 0

        header = cavalry.Header(Abi())
        header._pointer = 1
        frame = header.values()
        self.assertIs(header.values(), frame)
        self.assertEqual(frame.session_id, 2)
        self.assertEqual(header.session_id, 3)
        self.assertEqual(frame.session_id, 3)
        header._pointer = None
        self.assertIsNone(header.values())

    def test_handler_errors_message_says_what_to_do_and_names_a_heading_of_the_readme(self):
        """CLAUDE.md: every error message says what to do next and names the docs anchor
        that explains it. The anchor `HandlerError` names is a heading of the README."""
        cavalry = load_package()
        cause = ValueError("message 3")
        for fragments, delivered in ((10, "raised on 1 of the 10 fragment(s) this poll delivered;"),
                                     (-1, "before it stopped on a fault, which Subscription.fault() reads;")):
            message = str(cavalry.HandlerError(fragments, 1, cause))
            self.assertIn(delivered, message)
            self.assertIn(f"Fix the handler: its first exception, {cause!r}, is this error's __cause__", message)
            self.assertTrue(message.endswith("See clients/python/README.md#the-exception"), message)
        # A committed log's poll names its own fault() and its entries: the fault of the
        # log's image is reported once, so the message must not send the reader to a
        # subscription's (clients/python/README.md, "The committed log").
        for entries, delivered in ((1, "the entry handler raised on 1 of the 1 entry this poll delivered;"),
                                   (3, "the entry handler raised on 1 of the 3 entries this poll delivered;"),
                                   (-1, "before it stopped on a fault, which this CommittedLog's fault() reads until "
                                        "its next poll, and its faulted() from then on when the fault is the log's "
                                        "own image's;")):
            message = str(cavalry.HandlerError(entries, 1, cause, committed_log=True))
            self.assertIn(delivered, message)
            self.assertNotIn("Subscription", message)
            self.assertNotIn("fragment", message)
            self.assertIn(f"Fix the handler: its first exception, {cause!r}, is this error's __cause__", message)
            self.assertTrue(message.endswith("See clients/python/README.md#the-exception"), message)
        # A cluster session's poll speaks of replies and names its own fault().
        for replies, delivered in ((1, "the reply handler raised on 1 of the 1 reply this poll handed over;"),
                                   (3, "the reply handler raised on 1 of the 3 replies this poll handed over;"),
                                   (-1, "before it stopped on a fault, which this ClusterSession's fault() reads until "
                                        "its next poll;")):
            message = str(cavalry.HandlerError(replies, 1, cause, cluster="session"))
            self.assertIn(delivered, message)
            self.assertNotIn("Subscription", message)
            self.assertNotIn("fragment", message)
            self.assertIn(f"Fix the handler: its first exception, {cause!r}, is this error's __cause__", message)
            self.assertTrue(message.endswith("See clients/python/README.md#the-exception"), message)
        # A cluster service's poll is the one a handler's failure stops: the message says
        # the entry was aborted and comes again, and never that it is not delivered again.
        for entries, took in ((0, "after the 0 entries this poll took."), (1, "after the 1 entry this poll took."),
                              (-1, "in a poll that also stopped on a fault, which this ClusterService's fault() reads "
                                   "until its next poll.")):
            message = str(cavalry.HandlerError(entries, 1, cause, cluster="service"))
            self.assertIn(f"the entry handler raised, or returned what is no action, {took} Its entry was aborted: "
                          f"it is not taken, the poll ended at it, and the next poll hands it over again.", message)
            self.assertIn(f"Fix the handler: what it did, {cause!r}, is this error's __cause__", message)
            self.assertNotIn("does not deliver", message)
            self.assertTrue(message.endswith("See clients/python/README.md#the-exception"), message)
        code = gen.write_python(self.header)["cavalry/__init__.py"]
        log = code.split("class CommittedLog:", 1)[1].split("\nclass ClusterSession:", 1)[0]
        self.assertIn("raise HandlerError(entries, raised, pending, committed_log=True)", log)
        self.assertIn('raise HandlerError(replies, raised, pending, cluster="session")',
                      code.split("class ClusterSession:", 1)[1].split("\nclass ClusterService:", 1)[0])
        self.assertIn('raise HandlerError(entries, 1, pending, cluster="service")',
                      code.split("class ClusterService:", 1)[1])
        self.assertIn("raise HandlerError(fragments, raised, pending)", code.split("class Subscription:", 1)[1])
        with open(os.path.join(gen.ROOT, "clients", "python", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertIn("the-exception", slugs)

    def test_check_fails_on_a_package_that_differs_and_says_what_to_do(self):
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copytree(os.path.join(gen.ROOT, "clients", "python"), os.path.join(tmp, "clients", "python"))
            os.makedirs(os.path.join(tmp, "crates", "cavalry-ffi", "include"))
            shutil.copy(gen.HEADER, os.path.join(tmp, "crates", "cavalry-ffi", "include", "cavalry.h"))
            root, header = gen.ROOT, gen.HEADER
            gen.ROOT = tmp
            gen.HEADER = os.path.join(tmp, "crates", "cavalry-ffi", "include", "cavalry.h")
            try:
                self.assertEqual(gen.main(["generate.py", "python", "--check"]), 0)
                with open(os.path.join(tmp, "clients", "python", "cavalry", "_abi.py"), "a", encoding="utf-8") as f:
                    f.write("# edited by hand\n")
                import io
                import contextlib
                err = io.StringIO()
                with contextlib.redirect_stderr(err):
                    self.assertEqual(gen.main(["generate.py", "python", "--check"]), 1)
                self.assertIn("differs from what the header gives in cavalry/_abi.py", err.getvalue())
                self.assertIn("python3 clients/generate.py python", err.getvalue())
            finally:
                gen.ROOT, gen.HEADER = root, header


# The generated trampoline and its helpers, from N-API's status names to the trampoline's
# closing brace, compiled against a stand-in for the N-API calls they make: each call is
# recorded by name, and the one at index `fail_at` returns napi_generic_failure. `main` runs
# one fragment with no failure to learn its calls, then the same fragment with each of them
# failing in turn, for a handler that returns and one that throws, and checks what the
# state kept, and after a fragment the handler never saw, what the next one of the same poll
# does; it prints each finding and the clean run's calls, and exits 1 on a finding.
TRAMPOLINE_HARNESS = r'''#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "cavalry.h"

typedef struct napi_env__ *napi_env;
typedef struct napi_value__ *napi_value;
typedef struct napi_ref__ *napi_ref;
typedef struct napi_handle_scope__ *napi_handle_scope;
typedef enum { napi_ok = 0, napi_generic_failure = 9, napi_pending_exception = 10 } napi_status;
typedef enum { napi_uint8_array = 1 } napi_typedarray_type;
typedef void (*napi_finalize)(napi_env env, void *data, void *hint);

#define NAPI_AUTO_LENGTH SIZE_MAX

static const char *calls[64];
static int ncalls, fail_at = -1;
static const napi_status fail_with = napi_generic_failure;
static bool handler_throws, pending;
static int handler_ran, scopes_open, buffers_live;
static size_t handler_argc;
static int64_t position_made;
static bool boolean_made;
static char handles[12];
#define HANDLE(i) ((void *) &handles[i])
#define NULL_VALUE HANDLE(9)
#define TUPLE HANDLE(10)
#define ERROR_VALUE HANDLE(11)

/* What report and failure_error make: each number a value of its own that reads back, the
 * text of the last string, the named properties set and the tuple's elements. */
static int64_t numbers[64];
static int nnumbers;
static char text_made[1024];
static const char *named[16];
static napi_value named_values[16];
static int nnamed;
static napi_value tuple_elements[8];

static napi_value number(int64_t n) {
  int i = nnumbers < 64 ? nnumbers++ : 63;
  numbers[i] = n;
  return (napi_value) &numbers[i];
}
static bool is_number(napi_value v) {
  return (uintptr_t) v >= (uintptr_t) &numbers[0] && (uintptr_t) v < (uintptr_t) &numbers[64];
}
static napi_value property(const char *name) {
  for (int i = 0; i < nnamed; i++) if (strcmp(named[i], name) == 0) return named_values[i];
  return NULL;
}

static napi_status step(const char *name) {
  int at = ncalls;
  if (ncalls < 64) calls[ncalls++] = name;
  return at == fail_at ? fail_with : napi_ok;
}

napi_status napi_open_handle_scope(napi_env env, napi_handle_scope *scope) {
  (void) env;
  napi_status s = step("napi_open_handle_scope");
  if (s == napi_ok) { *scope = HANDLE(0); scopes_open++; }
  return s;
}
napi_status napi_close_handle_scope(napi_env env, napi_handle_scope scope) {
  (void) env; (void) scope;
  scopes_open--;
  return step("napi_close_handle_scope");
}
napi_status napi_create_external_buffer(napi_env env, size_t length, void *data, napi_finalize cb, void *hint,
                                        napi_value *result) {
  (void) env; (void) length; (void) data; (void) cb; (void) hint;
  napi_status s = step("napi_create_external_buffer");
  if (s == napi_ok) { *result = HANDLE(1); buffers_live++; }
  return s;
}
napi_status napi_get_reference_value(napi_env env, napi_ref ref, napi_value *result) {
  (void) env; (void) ref;
  napi_status s = step("napi_get_reference_value");
  if (s == napi_ok) *result = HANDLE(2);
  return s;
}
napi_status napi_create_reference(napi_env env, napi_value value, uint32_t count, napi_ref *result) {
  (void) env; (void) value; (void) count;
  napi_status s = step("napi_create_reference");
  if (s == napi_ok) *result = HANDLE(3);
  return s;
}
napi_status napi_set_element(napi_env env, napi_value object, uint32_t index, napi_value value) {
  (void) env;
  if (object == TUPLE && index < 8) tuple_elements[index] = value;
  return step("napi_set_element");
}
napi_status napi_get_element(napi_env env, napi_value object, uint32_t index, napi_value *result) {
  (void) env; (void) object; (void) index;
  napi_status s = step("napi_get_element");
  if (s == napi_ok) *result = HANDLE(6);
  return s;
}
napi_status napi_create_array_with_length(napi_env env, size_t length, napi_value *result) {
  (void) env; (void) length;
  napi_status s = step("napi_create_array_with_length");
  if (s == napi_ok) *result = TUPLE;
  return s;
}
napi_status napi_create_string_utf8(napi_env env, const char *str, size_t length, napi_value *result) {
  (void) env; (void) length;
  napi_status s = step("napi_create_string_utf8");
  if (s == napi_ok) { snprintf(text_made, sizeof text_made, "%s", str); *result = HANDLE(3); }
  return s;
}
napi_status napi_create_error(napi_env env, napi_value code, napi_value msg, napi_value *result) {
  (void) env; (void) code; (void) msg;
  napi_status s = step("napi_create_error");
  if (s == napi_ok) *result = ERROR_VALUE;
  return s;
}
napi_status napi_set_named_property(napi_env env, napi_value object, const char *utf8name, napi_value value) {
  (void) env;
  if (object == ERROR_VALUE && nnamed < 16) { named[nnamed] = utf8name; named_values[nnamed++] = value; }
  return step("napi_set_named_property");
}
napi_status napi_create_int32(napi_env env, int32_t value, napi_value *result) {
  (void) env;
  napi_status s = step("napi_create_int32");
  if (s == napi_ok) *result = number(value);
  return s;
}
napi_status napi_create_bigint_int64(napi_env env, int64_t value, napi_value *result) {
  (void) env;
  napi_status s = step("napi_create_bigint_int64");
  if (s == napi_ok) *result = number(value);
  return s;
}
napi_status napi_get_boolean(napi_env env, bool value, napi_value *result) {
  (void) env;
  napi_status s = step("napi_get_boolean");
  if (s == napi_ok) { *result = HANDLE(4); boolean_made = value; }
  return s;
}
napi_status napi_get_null(napi_env env, napi_value *result) {
  (void) env;
  napi_status s = step("napi_get_null");
  if (s == napi_ok) *result = NULL_VALUE;
  return s;
}
napi_status napi_create_external(napi_env env, void *data, napi_finalize cb, void *hint, napi_value *result) {
  (void) env; (void) data; (void) cb; (void) hint;
  napi_status s = step("napi_create_external");
  if (s == napi_ok) *result = HANDLE(3);
  return s;
}
napi_status napi_get_undefined(napi_env env, napi_value *result) {
  (void) env;
  napi_status s = step("napi_get_undefined");
  if (s == napi_ok) *result = HANDLE(4);
  return s;
}
napi_status napi_call_function(napi_env env, napi_value recv, napi_value func, size_t argc, const napi_value *argv,
                               napi_value *result) {
  (void) env; (void) recv; (void) func; (void) argv;
  napi_status s = step("napi_call_function");
  if (s != napi_ok) return s;
  handler_ran++;
  handler_argc = argc;
  if (handler_throws) { pending = true; return napi_pending_exception; }
  *result = HANDLE(5);
  return napi_ok;
}
napi_status napi_is_exception_pending(napi_env env, bool *result) {
  (void) env;
  napi_status s = step("napi_is_exception_pending");
  if (s == napi_ok) *result = pending;
  return s;
}
napi_status napi_get_and_clear_last_exception(napi_env env, napi_value *result) {
  (void) env;
  napi_status s = step("napi_get_and_clear_last_exception");
  if (s == napi_ok) { *result = HANDLE(6); pending = false; }
  return s;
}
napi_status napi_get_typedarray_info(napi_env env, napi_value array, napi_typedarray_type *type, size_t *length,
                                     void **data, napi_value *arraybuffer, size_t *offset) {
  (void) env; (void) array; (void) type; (void) length; (void) data; (void) offset;
  napi_status s = step("napi_get_typedarray_info");
  if (s == napi_ok) *arraybuffer = HANDLE(7);
  return s;
}
napi_status napi_detach_arraybuffer(napi_env env, napi_value arraybuffer) {
  (void) env; (void) arraybuffer;
  napi_status s = step("napi_detach_arraybuffer");
  if (s == napi_ok) buffers_live--;
  return s;
}
napi_status napi_create_int64(napi_env env, int64_t value, napi_value *result) {
  (void) env;
  napi_status s = step("napi_create_int64");
  if (s == napi_ok) { *result = number(value); position_made = value; }
  return s;
}
/* The position the ABI gives for the header: 960 for the frame every run hands over, 1056 for
 * the later entry of the same poll that the run after a kept failure hands over. */
int64_t cavalry_committed_log_entry_position(const cavalry_header_t *header) {
  return header == (const cavalry_header_t *) HANDLE(1) ? 960 : 1056;
}
int cavalry_header_values(const cavalry_header_t *header, cavalry_header_values_t *values) {
  (void) header;
  memset(values, 0, sizeof *values);
  values->frame.session_id = 7;
  values->frame.term_offset = 4096;
  return 0;
}

@TRAMPOLINE@

static int failures;
#define EXPECT(cond, ...) do { if (!(cond)) { failures++; printf(__VA_ARGS__); printf("\n"); } } while (0)

static void reset(int at, bool throws) {
  ncalls = 0; fail_at = at; handler_throws = throws; pending = false;
  handler_ran = 0; scopes_open = 0; buffers_live = 0; handler_argc = 0; position_made = -1;
  nnumbers = 0; nnamed = 0; text_made[0] = '\0'; memset(tuple_elements, 0, sizeof tuple_elements);
}

static void fragment(subscription_state_t *s) {
  trampoline(s, (const uint8_t *) "body", 4, (const cavalry_header_t *) HANDLE(1));
}

static void one(int at, bool throws, bool positions) {
  subscription_state_t s;
  memset(&s, 0, sizeof s);
  s.env = (napi_env) HANDLE(0);
  s.positions = positions;
  reset(at, throws);
  fragment(&s);
  const char *failed = at < ncalls ? calls[at] : NULL;
  char where[200];
  snprintf(where, sizeof where, "%s, with %s failing (call %d), the handler %s",
           positions ? "a committed log's entry" : "a subscription's fragment", failed ? failed : "no call", at,
           throws ? "throwing" : "returning");
  /* A committed log's handler is handed three arguments, the third the position the ABI gave
   * for the header; a subscription's two, with no position asked for. */
  if (handler_ran) {
    EXPECT(handler_argc == (positions ? 3u : 2u), "%s: the handler was handed %u argument(s)", where,
           (unsigned) handler_argc);
    EXPECT(position_made == (positions ? 960 : -1), "%s: the position made was %lld", where, (long long) position_made);
  }
  if (handler_ran && !throws) {
    EXPECT(s.raised == 0 && s.undelivered == 0 && s.first == FIRST_NONE,
           "%s: the handler returned, yet the fragment was counted (raised %u, undelivered %u)", where,
           (unsigned) s.raised, (unsigned) s.undelivered);
  } else {
    EXPECT(s.raised + s.undelivered == 1, "%s: the fragment was counted %u time(s) (raised %u, undelivered %u), not once",
           where, (unsigned) (s.raised + s.undelivered), (unsigned) s.raised, (unsigned) s.undelivered);
    EXPECT(s.first != FIRST_NONE, "%s: nothing kept for poll to report", where);
    if (!handler_ran) EXPECT(s.undelivered == 1, "%s: the handler never ran, yet undelivered is %u", where, (unsigned) s.undelivered);
  }
  if (s.first == FIRST_FAILURE) {
    EXPECT(failed != NULL && s.failed != NULL && strstr(s.failed, failed) != NULL,
           "%s: the failure kept says \"%s\", not the call that failed", where, s.failed ? s.failed : "(nothing)");
    EXPECT(s.failed_status == (int) fail_with, "%s: the failure kept has status %d, not %d", where, s.failed_status,
           (int) fail_with);
    EXPECT(s.failed_frame && s.failed_session_id == 7 && s.failed_term_offset == 4096,
           "%s: the failure kept does not name the frame's session and term offset", where);
    /* A committed log's failure names its entry by the position the ABI gave. */
    if (positions) EXPECT(s.failed_position == 960, "%s: the failure kept names position %lld, not 960", where,
                          (long long) s.failed_position);
  }
  /* An entry the handler never saw is where a service opens the log again: the position the
   * ABI gave for it is kept. */
  if (positions && s.undelivered != 0) {
    EXPECT(s.undelivered_at == 960, "%s: the first undelivered entry is kept at position %lld, not 960", where,
           (long long) s.undelivered_at);
  }
  EXPECT(scopes_open == 0, "%s: %d handle scope(s) left open", where, scopes_open);
  if (failed == NULL || (strcmp(failed, "napi_get_typedarray_info") != 0 && strcmp(failed, "napi_detach_arraybuffer") != 0)) {
    EXPECT(buffers_live == 0, "%s: %d body Buffer(s) left attached", where, buffers_live);
  }
  /* A committed log hands its handler no entry of the poll after one the handler never saw,
   * so that a service never applies an entry after a gap: the next entry of the same poll
   * makes no N-API call, does not reach the handler, and is counted as undelivered, with the
   * first entry's position and failure still the ones kept. A subscription's next fragment
   * still reaches the handler. */
  if (s.undelivered != 0) {
    uint32_t undelivered = s.undelivered;
    const char *kept = s.failed;
    reset(-1, false);
    trampoline(&s, (const uint8_t *) "next", 4, (const cavalry_header_t *) HANDLE(2));
    if (positions) {
      EXPECT(handler_ran == 0 && ncalls == 0, "%s, then a later entry of the same poll: the handler ran %d time(s) "
             "and %d N-API call(s) were made", where, handler_ran, ncalls);
      EXPECT(s.undelivered == undelivered + 1, "%s, then a later entry of the same poll: undelivered is %u, not %u",
             where, (unsigned) s.undelivered, (unsigned) (undelivered + 1));
      EXPECT(s.undelivered_at == 960, "%s, then a later entry at 1056: the first undelivered entry is kept at %lld",
             where, (long long) s.undelivered_at);
      EXPECT(s.failed == kept, "%s, then a later entry of the same poll: the failure kept changed", where);
    } else {
      EXPECT(handler_ran == 1 && s.undelivered == undelivered, "%s, then a later fragment of the same poll: the "
             "handler ran %d time(s), undelivered is %u", where, handler_ran, (unsigned) s.undelivered);
    }
  }
}

int main(void) {
  for (int positions = 0; positions < 2; positions++) {
    for (int throws = 0; throws < 2; throws++) {
      subscription_state_t s;
      memset(&s, 0, sizeof s);
      s.positions = positions;
      reset(-1, throws);
      fragment(&s);
      int n = ncalls;
      printf("%s whose handler %s calls:", positions ? "an entry" : "a fragment", throws ? "throws" : "returns");
      for (int i = 0; i < n; i++) printf(" %s", calls[i]);
      printf("\n");
      for (int at = 0; at <= n; at++) one(at, throws, positions);
    }
  }
  /* The first failure of a poll stays its cause: a later fragment's throw is counted only. */
  subscription_state_t s;
  memset(&s, 0, sizeof s);
  reset(0, false);
  fragment(&s);
  reset(-1, true);
  fragment(&s);
  EXPECT(s.undelivered == 1 && s.raised == 1 && s.first == FIRST_FAILURE && s.failed != NULL &&
         strstr(s.failed, "napi_open_handle_scope") != NULL,
         "a fragment kept from the handler, then one whose handler threw: undelivered %u, raised %u, and the cause "
         "is not the first failure", (unsigned) s.undelivered, (unsigned) s.raised);
  /* What poll reports when the runtime kept the poll's first entry from the handler, the body's
   * Buffer refused, and the poll had one more after it. A committed log's report gives the
   * first such entry's position, where the service opens the log again, as the tuple's fifth
   * element; its cause names the entry by that position, as its `position` property too, and
   * says to open the log again there. A subscription's has null there, no `position`, and says
   * polling again does not deliver the fragment. */
  for (int positions = 0; positions < 2; positions++) {
    const char *where = positions ? "a committed log's report" : "a subscription's report";
    memset(&s, 0, sizeof s);
    s.env = (napi_env) HANDLE(0);
    s.positions = positions;
    reset(1, false);
    fragment(&s);
    reset(-1, false);
    trampoline(&s, (const uint8_t *) "next", 4, (const cavalry_header_t *) HANDLE(2));
    reset(-1, false);
    napi_value tuple = report(s.env, &s, 2);
    napi_value at = tuple_elements[4], count = tuple_elements[3], position = property("position");
    printf("%s's cause: %s\n", where, text_made);
    EXPECT(tuple == TUPLE && tuple_elements[2] == ERROR_VALUE, "%s: no tuple with the failure's Error as its cause",
           where);
    EXPECT(is_number(count) && *(int64_t *) count == (positions ? 2 : 1), "%s: undelivered is not %d", where,
           positions ? 2 : 1);
    if (positions) {
      EXPECT(is_number(at) && *(int64_t *) at == 960, "%s: undeliveredAt is not the first entry's position, 960", where);
      EXPECT(position != NULL && is_number(position) && *(int64_t *) position == 960,
             "%s: the cause's position property is not 960", where);
      EXPECT(strstr(text_made, "for the entry at position 960, of session 7 at term offset 4096") != NULL,
             "%s: the cause does not name the entry by its position", where);
      EXPECT(strstr(text_made, "close the log and open a new one at position 960") != NULL,
             "%s: the cause does not say where to open the log again", where);
    } else {
      EXPECT(at == NULL_VALUE, "%s: undeliveredAt is not null", where);
      EXPECT(position == NULL, "%s: the cause has a position property", where);
      EXPECT(strstr(text_made, "for the fragment of session 7 at term offset 4096") != NULL &&
             strstr(text_made, "The ABI consumed the fragment, so polling again does not deliver it") != NULL,
             "%s: the cause does not name the fragment or say that polling again does not deliver it", where);
    }
    EXPECT(strstr(text_made, "See clients/node/README.md#the-exception") != NULL, "%s: the cause names no anchor", where);
    EXPECT(s.first == FIRST_NONE && s.raised == 0 && s.undelivered == 0, "%s: the state was not cleared", where);
  }
  (void) make_bool; (void) make_string; (void) make_external; (void) make_bigint64;
  printf("%d failure(s)\n", failures);
  return failures != 0;
}
'''


# The cluster polls' trampoline and its helpers, from the cluster section's opening comment
# to cluster_report's closing brace, compiled after the subscription's trampoline against
# the same stand-in for N-API, the part of TRAMPOLINE_HARNESS before the generated code, with
# stand-ins for what the cluster section adds: `napi_typeof` and `napi_get_value_double`,
# which say what the handler returned, the ABI's two reads of a header's values, and
# `cavalry_cluster_service_action`, which records every action it is given and takes the
# three the ABI takes. `main` runs one reply and one entry with no failure to learn their
# calls, then each with every call failing in turn, for a handler that returns and one that
# throws; then a service's handler returning each kind of value; then what a poll reports.
CLUSTER_STANDINS = r"""
typedef enum { napi_undefined, napi_null, napi_boolean, napi_number, napi_string, napi_symbol, napi_object,
               napi_function, napi_external, napi_bigint } napi_valuetype;

static napi_valuetype returned_type;
static double returned_number;
static int actions[8];
static int nactions;
static bool values_refused;

napi_status napi_typeof(napi_env env, napi_value value, napi_valuetype *result) {
  (void) env; (void) value;
  napi_status s = step("napi_typeof");
  if (s == napi_ok) *result = returned_type;
  return s;
}
napi_status napi_get_value_double(napi_env env, napi_value value, double *result) {
  (void) env; (void) value;
  napi_status s = step("napi_get_value_double");
  if (s == napi_ok) *result = returned_number;
  return s;
}
/* The entry every run hands over is at position 320, and the later one of the same poll at
 * 416; both of leadership term 5 at the cluster's time 1700000000000. */
int cavalry_cluster_entry_values(const cavalry_header_t *header, cavalry_cluster_entry_values_t *values) {
  if (values_refused) return -1;
  memset(values, 0, sizeof *values);
  values->position = header == (const cavalry_header_t *) HANDLE(1) ? 320 : 416;
  values->leadership_term_id = 5;
  values->timestamp = 1700000000000;
  values->session_id = 7;
  values->type = CAVALRY_CLUSTER_ENTRY_SESSION_MESSAGE;
  values->leader_member_id = -1;
  return 0;
}
int cavalry_cluster_reply_values(const cavalry_header_t *header, cavalry_cluster_reply_values_t *values) {
  (void) header;
  if (values_refused) return -1;
  values->leadership_term_id = 5;
  values->timestamp = 1700000000000;
  return 0;
}
/* As the ABI: the three actions are taken, and any other value is refused. */
int cavalry_cluster_service_action(cavalry_cluster_service_t *service, int32_t action) {
  (void) service;
  if (nactions < 8) actions[nactions++] = action;
  return action == CAVALRY_ACTION_ABORT || action == CAVALRY_ACTION_BREAK || action == CAVALRY_ACTION_CONTINUE ? 0 : -1;
}
"""

CLUSTER_MAIN = r"""
static int failures;
#define EXPECT(cond, ...) do { if (!(cond)) { failures++; printf(__VA_ARGS__); printf("\n"); } } while (0)

static void reset(int at, bool throws) {
  ncalls = 0; fail_at = at; handler_throws = throws; pending = false;
  handler_ran = 0; scopes_open = 0; buffers_live = 0; handler_argc = 0; nactions = 0; boolean_made = false;
  nnumbers = 0; nnamed = 0; text_made[0] = '\0'; memset(tuple_elements, 0, sizeof tuple_elements);
}

/* A state as the addon's poll leaves it for the trampoline: a session's, or a service's with
 * its handle and its JS object. */
static void state(subscription_state_t *s, int cluster) {
  memset(s, 0, sizeof *s);
  s->env = (napi_env) HANDLE(0);
  s->cluster = cluster;
  if (cluster == CLUSTER_SERVICE) {
    s->service = (cavalry_cluster_service_t *) HANDLE(8);
    s->self = (napi_value) HANDLE(8);
  }
}

static void hand(subscription_state_t *s, int header) {
  cluster_trampoline(s, (const uint8_t *) "body", 4, (const cavalry_header_t *) HANDLE(header));
}

static bool aborted_once(void) { return nactions == 1 && actions[0] == CAVALRY_ACTION_ABORT; }

static void one(int at, bool throws, int cluster) {
  bool service = cluster == CLUSTER_SERVICE;
  subscription_state_t s;
  state(&s, cluster);
  returned_type = napi_undefined;
  reset(at, throws);
  hand(&s, 1);
  const char *failed = at >= 0 && at < ncalls ? calls[at] : NULL;
  char where[200];
  snprintf(where, sizeof where, "%s, with %s failing (call %d), the handler %s",
           service ? "a service's entry" : "a session's reply", failed ? failed : "no call", at,
           throws ? "throwing" : "returning");
  /* A service's handler is handed three arguments, the third the service; a session's two. */
  if (handler_ran) {
    EXPECT(handler_argc == (service ? 3u : 2u), "%s: the handler was handed %u argument(s)", where, (unsigned) handler_argc);
  }
  /* A service's handler that returned, whose answer the addon could not read, did not get
   * through: its action is not known. */
  bool unread = service && failed != NULL && strcmp(failed, "napi_typeof") == 0;
  if (handler_ran && !throws && !unread) {
    EXPECT(s.raised == 0 && s.undelivered == 0 && s.first == FIRST_NONE,
           "%s: the handler returned, yet it was counted (raised %u, undelivered %u)", where, (unsigned) s.raised,
           (unsigned) s.undelivered);
    EXPECT(nactions == 0, "%s: the handler returned nothing, yet %d action call(s) were made", where, nactions);
  } else {
    EXPECT(s.raised + s.undelivered == 1, "%s: counted %u time(s) (raised %u, undelivered %u), not once", where,
           (unsigned) (s.raised + s.undelivered), (unsigned) s.raised, (unsigned) s.undelivered);
    EXPECT(s.first != FIRST_NONE, "%s: nothing kept for poll to report", where);
    if (!handler_ran) EXPECT(s.undelivered == 1, "%s: the handler never ran, yet undelivered is %u", where, (unsigned) s.undelivered);
    /* Every way a service's entry does not get through its handler aborts it, once; a
     * session's reply has no action. */
    if (service) {
      EXPECT(aborted_once(), "%s: the entry was not aborted once: %d action call(s), the first %d", where, nactions,
             nactions ? actions[0] : 0);
    } else {
      EXPECT(nactions == 0, "%s: %d action call(s) were made for a reply", where, nactions);
    }
  }
  if (s.first == FIRST_FAILURE) {
    EXPECT(failed != NULL && s.failed != NULL && strstr(s.failed, failed) != NULL,
           "%s: the failure kept says \"%s\", not the call that failed", where, s.failed ? s.failed : "(nothing)");
    EXPECT(s.failed_status == (int) fail_with, "%s: the failure kept has status %d, not %d", where, s.failed_status,
           (int) fail_with);
    EXPECT(s.failed_frame && s.failed_term == 5 &&
           (service ? s.failed_position == 320 : s.failed_timestamp == 1700000000000),
           "%s: the failure kept does not name the %s", where, service ? "entry's position and term" : "reply's term and time");
  }
  EXPECT(scopes_open == 0, "%s: %d handle scope(s) left open", where, scopes_open);
  if (failed == NULL || (strcmp(failed, "napi_get_typedarray_info") != 0 && strcmp(failed, "napi_detach_arraybuffer") != 0)) {
    EXPECT(buffers_live == 0, "%s: %d body Buffer(s) left attached", where, buffers_live);
  }
  /* The ABI ends a service's poll at an abort. Were it to hand over a later entry all the
   * same, that entry makes no N-API call, does not reach the handler, and is aborted too, with
   * the poll's cause as it was: a service never applies an entry after one it did not. A
   * session's later reply still reaches its handler. */
  if (s.first != FIRST_NONE) {
    uint32_t counted = s.raised + s.undelivered;
    const char *kept = s.failed;
    first_t first = s.first;
    reset(-1, false);
    hand(&s, 2);
    if (service) {
      EXPECT(handler_ran == 0 && ncalls == 0, "%s, then a later entry of the same poll: the handler ran %d time(s) and "
             "%d N-API call(s) were made", where, handler_ran, ncalls);
      EXPECT(aborted_once(), "%s, then a later entry of the same poll: it was not aborted unseen", where);
      EXPECT(s.raised + s.undelivered == counted && s.failed == kept && s.first == first,
             "%s, then a later entry of the same poll: what the poll reports changed", where);
    } else {
      EXPECT(handler_ran == 1 && s.raised + s.undelivered == counted, "%s, then a later reply of the same poll: the "
             "handler ran %d time(s), counted %u", where, handler_ran, (unsigned) (s.raised + s.undelivered));
    }
  }
}

/* A service's handler that returns `type`, a number being `number`: the action calls made,
 * in order, and whether the value was no action. */
static void returns(const char *what, napi_valuetype type, double number, int first, int second, bool no_action) {
  subscription_state_t s;
  state(&s, CLUSTER_SERVICE);
  returned_type = type;
  returned_number = number;
  reset(-1, false);
  hand(&s, 1);
  int expected = (first != 0) + (second != 0);
  EXPECT(handler_ran == 1 && nactions == expected && (first == 0 || actions[0] == first) &&
         (second == 0 || actions[1] == second),
         "a handler that returns %s: %d action call(s), %d then %d, not %d, %d then %d", what, nactions,
         nactions > 0 ? actions[0] : 0, nactions > 1 ? actions[1] : 0, expected, first, second);
  if (no_action) {
    EXPECT(s.raised == 1 && s.undelivered == 0 && s.first == FIRST_NO_ACTION,
           "a handler that returns %s: raised %u, undelivered %u, and the value is not kept as no action", what,
           (unsigned) s.raised, (unsigned) s.undelivered);
  } else {
    EXPECT(s.raised == 0 && s.undelivered == 0 && s.first == FIRST_NONE,
           "a handler that returns %s was counted: raised %u, undelivered %u", what, (unsigned) s.raised,
           (unsigned) s.undelivered);
  }
  EXPECT(scopes_open == 0 && buffers_live == 0, "a handler that returns %s: a scope or a body left", what);
}

int main(void) {
  static const int kinds[2] = { CLUSTER_SESSION, CLUSTER_SERVICE };
  for (int k = 0; k < 2; k++) {
    for (int throws = 0; throws < 2; throws++) {
      subscription_state_t s;
      state(&s, kinds[k]);
      returned_type = napi_undefined;
      reset(-1, throws);
      hand(&s, 1);
      int n = ncalls;
      printf("%s whose handler %s calls:", kinds[k] == CLUSTER_SERVICE ? "an entry" : "a reply", throws ? "throws" : "returns");
      for (int i = 0; i < n; i++) printf(" %s", calls[i]);
      printf("\n");
      for (int at = 0; at <= n; at++) one(at, throws, kinds[k]);
    }
  }
  /* What a service's handler returns is its action. Nothing, null and CONTINUE make no call;
   * BREAK and ABORT are passed on, and an ABORT the handler chose is no failure; a whole
   * number the ABI refuses is passed, refused, and then aborted; and what is no whole int32,
   * or no number, is aborted with no call for it. */
  const int abort_ = CAVALRY_ACTION_ABORT, break_ = CAVALRY_ACTION_BREAK;
  returns("nothing", napi_undefined, 0, 0, 0, false);
  returns("null", napi_null, 0, 0, 0, false);
  returns("CONTINUE", napi_number, CAVALRY_ACTION_CONTINUE, 0, 0, false);
  returns("BREAK", napi_number, CAVALRY_ACTION_BREAK, break_, 0, false);
  returns("ABORT", napi_number, CAVALRY_ACTION_ABORT, abort_, 0, false);
  returns("3", napi_number, 3, 3, abort_, true);
  returns("-1", napi_number, -1, -1, abort_, true);
  returns("2.5", napi_number, 2.5, abort_, 0, true);
  returns("NaN", napi_number, strtod("nan", NULL), abort_, 0, true);
  returns("1e12", napi_number, 1e12, abort_, 0, true);
  returns("a string", napi_string, 0, abort_, 0, true);
  returns("true", napi_boolean, 0, abort_, 0, true);
  returns("a promise", napi_object, 0, abort_, 0, true);
  returns("a BigInt", napi_bigint, 0, abort_, 0, true);

  /* What a poll reports. The body's Buffer refused: a service's cause names the entry by its
   * position and its term and says that it comes again, a session's the reply by its term and
   * the cluster's time and says that it does not. */
  subscription_state_t s;
  for (int k = 0; k < 2; k++) {
    bool service = kinds[k] == CLUSTER_SERVICE;
    const char *where = service ? "a cluster service's report" : "a cluster session's report";
    state(&s, kinds[k]);
    returned_type = napi_undefined;
    reset(1, false);
    hand(&s, 1);
    reset(-1, false);
    napi_value tuple = cluster_report(s.env, &s, 0);
    napi_value raised = tuple_elements[1], undelivered = tuple_elements[3];
    napi_value position = property("position"), term = property("leadershipTermId"), time = property("timestamp");
    printf("%s's cause: %s\n", where, text_made);
    EXPECT(tuple == TUPLE && tuple_elements[2] == ERROR_VALUE, "%s: no tuple with the failure's Error as its cause", where);
    EXPECT(is_number(raised) && *(int64_t *) raised == 0 && is_number(undelivered) && *(int64_t *) undelivered == 1,
           "%s: raised is not 0 and undelivered 1", where);
    EXPECT(tuple_elements[4] == HANDLE(4) && !boolean_made, "%s: noAction is not false", where);
    EXPECT(term != NULL && is_number(term) && *(int64_t *) term == 5, "%s: the cause's leadershipTermId is not 5", where);
    if (service) {
      EXPECT(position != NULL && is_number(position) && *(int64_t *) position == 320 && time == NULL,
             "%s: the cause's position is not 320, or it has a timestamp", where);
    } else {
      EXPECT(time != NULL && is_number(time) && *(int64_t *) time == 1700000000000 && position == NULL,
             "%s: the cause's timestamp is not the reply's, or it has a position", where);
    }
    EXPECT(s.first == FIRST_NONE && s.raised == 0 && s.undelivered == 0, "%s: the state was not cleared", where);
  }
  /* A value that is no action, and an exception: `first` is the value kept, element 0 of the
   * holder, and `noAction` says which of the two it is. */
  for (int threw_ = 0; threw_ < 2; threw_++) {
    state(&s, CLUSTER_SERVICE);
    returned_type = napi_number;
    returned_number = 3;
    reset(-1, threw_);
    hand(&s, 1);
    reset(-1, false);
    cluster_report(s.env, &s, 2);
    EXPECT(tuple_elements[2] == HANDLE(6) && is_number(tuple_elements[1]) && *(int64_t *) tuple_elements[1] == 1 &&
           is_number(tuple_elements[0]) && *(int64_t *) tuple_elements[0] == 2,
           "a service's report after its handler %s: not [2, 1, the value kept, ...]", threw_ ? "threw" : "returned 3");
    EXPECT(boolean_made == !threw_, "a service's report after its handler %s: noAction is %d",
           threw_ ? "threw" : "returned 3", (int) boolean_made);
  }
  /* A header whose values the ABI did not give is still reported. */
  values_refused = true;
  state(&s, CLUSTER_SERVICE);
  reset(0, false);
  hand(&s, 1);
  EXPECT(aborted_once() && !s.failed_frame, "an entry whose values the ABI refused was not aborted, or is named");
  reset(-1, false);
  cluster_report(s.env, &s, 0);
  printf("a report with no values' cause: %s\n", text_made);
  values_refused = false;
  (void) make_string; (void) make_external; (void) make_bigint64; (void) trampoline;
  printf("%d failure(s)\n", failures);
  return failures != 0;
}
"""


# A stand-in for the four N-API calls the addon's number readers make, around the readers
# as the generator wrote them (work item 460): a value is a struct of its type and what it
# holds, each call is counted, and a throw is kept, its kind and its message.
READERS_HARNESS = r"""#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef enum { napi_ok, napi_number_expected, napi_bigint_expected } napi_status;
typedef enum { napi_undefined, napi_boolean, napi_number, napi_string, napi_bigint } napi_valuetype;
typedef struct value { napi_valuetype type; double number; int64_t low; bool lossless; } *napi_value;
typedef void *napi_env;

static int doubles, bigints, range_errors, type_errors;
static char thrown[512];

static napi_status napi_get_value_double(napi_env env, napi_value v, double *result) {
  (void) env; doubles++;
  if (v->type != napi_number) return napi_number_expected;
  *result = v->number; return napi_ok;
}
static napi_status napi_get_value_bigint_int64(napi_env env, napi_value v, int64_t *result, bool *lossless) {
  (void) env; bigints++;
  if (v->type != napi_bigint) return napi_bigint_expected;
  *result = v->low; *lossless = v->lossless; return napi_ok;
}
static napi_status napi_throw_range_error(napi_env env, const char *code, const char *message) {
  (void) env; (void) code; range_errors++; snprintf(thrown, sizeof thrown, "%s", message); return napi_ok;
}
static napi_status napi_throw_type_error(napi_env env, const char *code, const char *message) {
  (void) env; (void) code; type_errors++; snprintf(thrown, sizeof thrown, "%s", message); return napi_ok;
}

static bool arg_failed;

@READERS@

static int failures;
enum { TAKEN, RANGE, TYPE };
enum { INT64, TIMER, INT32, SIZE, UINT8 };

static bool ends_with(const char *text, const char *end) {
  size_t n = strlen(text), m = strlen(end);
  return n >= m && strcmp(text + n - m, end) == 0;
}

/* One read: the reader's answer, whether it failed, what it threw and what it asked of N-API. */
static void read_one(const char *what, int reader, struct value v, int expected, int64_t value) {
  doubles = bigints = range_errors = type_errors = 0;
  thrown[0] = 0; arg_failed = false;
  int64_t got = 0;
  const char *name = "@NAME@", *anchor = "see clients/node/README.md#what-it-must-never-do";
  switch (reader) {
    case INT64: got = int64_arg(NULL, &v, name); break;
    case TIMER: got = int64_exact_arg(NULL, &v, name); anchor = "see clients/node/README.md#a-services-timers"; break;
    case INT32: got = int32_arg(NULL, &v, name); break;
    case SIZE: got = (int64_t) size_arg(NULL, &v, name); break;
    default: got = int_arg(NULL, &v, name, 0, UINT8_MAX); break;
  }
  bool ok;
  if (expected == TAKEN) {
    /* A number costs one call, as its conversion did; a BigInt two, the number's call, which says
     * that it is none, and its own. */
    ok = !arg_failed && got == value && range_errors + type_errors == 0 && doubles == 1 &&
         bigints == (v.type == napi_number ? 0 : 1);
  } else {
    /* A narrow reader asks for the number alone; an int64's asks for a BigInt when it is none. */
    int asked = v.type == napi_number || reader == INT32 || reader == UINT8 ? 0 : 1;
    ok = arg_failed && got == 0 && range_errors == (expected == RANGE) && type_errors == (expected == TYPE) &&
         doubles == 1 && bigints == asked && strncmp(thrown, "@NAME@: ", strlen("@NAME@: ")) == 0 &&
         ends_with(thrown, anchor);
  }
  if (!ok) {
    failures++;
    printf("FAILED %s: answered %lld, failed %d, %d range and %d type errors, calls %d %d, thrown: %s\n", what,
           (long long) got, arg_failed, range_errors, type_errors, doubles, bigints, thrown);
  }
}

/* The whole text of the last refusal, for the test to read: one line for each kind. */
static void show(const char *what) { printf("%s: %s\n", what, thrown); }

static struct value number(double d) { struct value v = { napi_number, d, 0, false }; return v; }
static struct value bigint(int64_t low, bool lossless) { struct value v = { napi_bigint, 0, low, lossless }; return v; }
static struct value other(napi_valuetype t) { struct value v = { t, 0, 0, false }; return v; }

int main(void) {
  const double safe = 9007199254740991.0;
  for (int reader = INT64; reader <= TIMER; reader++) {
    read_one("0", reader, number(0), TAKEN, 0);
    read_one("96", reader, number(96), TAKEN, 96);
    read_one("-1", reader, number(-1), TAKEN, -1);
    read_one("the greatest safe integer", reader, number(safe), TAKEN, 9007199254740991LL);
    read_one("the least safe integer", reader, number(-safe), TAKEN, -9007199254740991LL);
    read_one("96.5", reader, number(96.5), RANGE, 0);
    read_one("-0.5", reader, number(-0.5), RANGE, 0);
    read_one("NaN", reader, number(NAN), RANGE, 0);
    read_one("Infinity", reader, number(INFINITY), RANGE, 0);
    read_one("-Infinity", reader, number(-INFINITY), RANGE, 0);
    read_one("2 ** 53", reader, number(safe + 1), RANGE, 0);
    read_one("-(2 ** 53)", reader, number(-safe - 1), RANGE, 0);
    read_one("2 ** 63", reader, number(9223372036854775808.0), RANGE, 0);
    read_one("2 ** 64 + 96", reader, number(18446744073709551616.0), RANGE, 0);
    read_one("1e300", reader, number(1e300), RANGE, 0);
    read_one("-1e300", reader, number(-1e300), RANGE, 0);
    read_one("the greatest int64 as a BigInt", reader, bigint(INT64_MAX, true), TAKEN, INT64_MAX);
    read_one("the least int64 as a BigInt", reader, bigint(INT64_MIN, true), TAKEN, INT64_MIN);
    read_one("a BigInt past int64", reader, bigint(96, false), RANGE, 0);
    read_one("a string", reader, other(napi_string), TYPE, 0);
    read_one("a boolean", reader, other(napi_boolean), TYPE, 0);
    read_one("undefined", reader, other(napi_undefined), TYPE, 0);
  }
  read_one("int32: 1001", INT32, number(1001), TAKEN, 1001);
  read_one("int32: the greatest", INT32, number(2147483647.0), TAKEN, INT32_MAX);
  read_one("int32: the least", INT32, number(-2147483648.0), TAKEN, INT32_MIN);
  read_one("int32: 2 ** 31", INT32, number(2147483648.0), RANGE, 0);
  read_one("int32: -(2 ** 31) - 1", INT32, number(-2147483649.0), RANGE, 0);
  read_one("int32: 2 ** 32 + 1001", INT32, number(4294968297.0), RANGE, 0);
  read_one("int32: 1001.5", INT32, number(1001.5), RANGE, 0);
  read_one("int32: NaN", INT32, number(NAN), RANGE, 0);
  read_one("int32: Infinity", INT32, number(INFINITY), RANGE, 0);
  read_one("int32: a BigInt", INT32, bigint(1001, true), TYPE, 0);
  read_one("int32: a string", INT32, other(napi_string), TYPE, 0);
  read_one("size: 0", SIZE, number(0), TAKEN, 0);
  read_one("size: -0", SIZE, number(-0.0), TAKEN, 0);
  read_one("size: the greatest safe integer", SIZE, number(safe), TAKEN, 9007199254740991LL);
  read_one("size: a BigInt", SIZE, bigint(4096, true), TAKEN, 4096);
  read_one("size: the greatest int64 as a BigInt", SIZE, bigint(INT64_MAX, true), TAKEN, INT64_MAX);
  read_one("size: -1", SIZE, number(-1), RANGE, 0);
  read_one("size: -0.5", SIZE, number(-0.5), RANGE, 0);
  read_one("size: -1 as a BigInt", SIZE, bigint(-1, true), RANGE, 0);
  read_one("size: the least int64 as a BigInt", SIZE, bigint(INT64_MIN, true), RANGE, 0);
  read_one("size: a BigInt past int64", SIZE, bigint(96, false), RANGE, 0);
  read_one("size: 1.5", SIZE, number(1.5), RANGE, 0);
  read_one("size: 2 ** 53", SIZE, number(safe + 1), RANGE, 0);
  read_one("size: NaN", SIZE, number(NAN), RANGE, 0);
  read_one("size: undefined", SIZE, other(napi_undefined), TYPE, 0);
  read_one("uint8: 255", UINT8, number(255), TAKEN, 255);
  read_one("uint8: 256", UINT8, number(256), RANGE, 0);
  read_one("uint8: -1", UINT8, number(-1), RANGE, 0);
  read_one("uint8: a BigInt", UINT8, bigint(7, true), TYPE, 0);
  /* What each kind of refusal says, whole. */
  read_one("", INT64, number(96.5), RANGE, 0); show("an int64's number");
  read_one("", INT64, bigint(96, false), RANGE, 0); show("an int64's BigInt");
  read_one("", INT64, other(napi_string), TYPE, 0); show("an int64's other value");
  read_one("", TIMER, number(96.5), RANGE, 0); show("a timer's number");
  read_one("", SIZE, number(-1), RANGE, 0); show("a count's number");
  read_one("", SIZE, bigint(-1, true), RANGE, 0); show("a count's BigInt");
  read_one("", SIZE, other(napi_string), TYPE, 0); show("a count's other value");
  read_one("", INT32, number(4294968297.0), RANGE, 0); show("an int32's number");
  read_one("", INT32, bigint(1001, true), TYPE, 0); show("an int32's other value");
  printf("%d failure(s)\n", failures);
  return failures != 0;
}
"""


# A stand-in for the N-API calls the addon's reader of bytes makes, around the reader as the
# generator wrote it: a value is what it is, an ArrayBuffer, a typed array of a kind, a
# DataView, null or something else, with its length and its memory. `napi_get_typedarray_info`
# writes the kind only when the value says N-API names it, as a runtime's does for the kinds
# its N-API knows.
BYTES_HARNESS = r"""#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef enum { napi_ok, napi_generic_failure } napi_status;
typedef enum { napi_int8_array, napi_uint8_array, napi_uint8_clamped_array, napi_int16_array, napi_uint16_array,
               napi_int32_array, napi_uint32_array, napi_float32_array, napi_float64_array, napi_bigint64_array,
               napi_biguint64_array } napi_typedarray_type;
enum { NULLISH, ARRAYBUFFER, TYPEDARRAY, DATAVIEW, OTHER };
typedef struct value { int what; int kind; bool named; size_t length; void *data; } *napi_value;
typedef void *napi_env;

static bool arg_failed;
static int type_errors;
static char thrown[512];

static bool is_nullish(napi_env env, napi_value v) { (void) env; return v->what == NULLISH; }
static void type_error(napi_env env, const char *name, const char *wanted) {
  (void) env; type_errors++; snprintf(thrown, sizeof thrown, "%s: %s expected", name, wanted); arg_failed = true;
}
static napi_status napi_throw_type_error(napi_env env, const char *code, const char *message) {
  (void) env; (void) code; type_errors++; snprintf(thrown, sizeof thrown, "%s", message); return napi_ok;
}
static napi_status napi_is_arraybuffer(napi_env env, napi_value v, bool *is) {
  (void) env; *is = v->what == ARRAYBUFFER; return napi_ok;
}
static napi_status napi_is_typedarray(napi_env env, napi_value v, bool *is) {
  (void) env; *is = v->what == TYPEDARRAY; return napi_ok;
}
static napi_status napi_is_dataview(napi_env env, napi_value v, bool *is) {
  (void) env; *is = v->what == DATAVIEW; return napi_ok;
}
static napi_status napi_get_arraybuffer_info(napi_env env, napi_value v, void **data, size_t *length) {
  (void) env; *data = v->data; *length = v->length; return napi_ok;
}
static napi_status napi_get_typedarray_info(napi_env env, napi_value v, napi_typedarray_type *type, size_t *length,
                                            void **data, napi_value *arraybuffer, size_t *offset) {
  (void) env; (void) arraybuffer; (void) offset;
  if (v->named) *type = (napi_typedarray_type) v->kind;
  *length = v->length; *data = v->data;
  return napi_ok;
}
static napi_status napi_get_dataview_info(napi_env env, napi_value v, size_t *length, void **data, napi_value *arraybuffer,
                                          size_t *offset) {
  (void) env; (void) arraybuffer; (void) offset; *length = v->length; *data = v->data; return napi_ok;
}

@BYTES@

static int failures;
static char memory[64];

/* What a reader that began with no kind would find where its kind is: zeros, the first kind. */
static void zero_the_stack(void) { volatile char pad[4096]; memset((void *) pad, 0, sizeof pad); }

static void read_one(const char *what, struct value v, bool taken, size_t bytes) {
  size_t length = 77;
  arg_failed = false; type_errors = 0; thrown[0] = 0;
  zero_the_stack();
  void *data = bytes_arg(NULL, &v, &length, "buffer");
  bool ok = taken ? !arg_failed && type_errors == 0 && length == bytes && data == (v.what == NULLISH ? NULL : memory)
                  : arg_failed && type_errors == 1 && data == NULL;
  if (!ok) {
    failures++;
    printf("FAILED %s: data %p, length %zu, failed %d, %d type errors, thrown: %s\n", what, data, length, arg_failed,
           type_errors, thrown);
  }
}

int main(void) {
  static const size_t widths[] = { 1, 1, 1, 2, 2, 4, 4, 4, 8, 8, 8 };
  for (int kind = 0; kind <= napi_biguint64_array; kind++) {
    for (size_t elements = 0; elements <= 5; elements += 5) {
      struct value v = { TYPEDARRAY, kind, true, elements, memory };
      read_one("a typed array of a kind the addon names", v, true, elements * widths[kind]);
    }
  }
  struct value named = { TYPEDARRAY, napi_biguint64_array + 1, true, 5, memory };
  read_one("a kind N-API names and the addon does not", named, false, 0);
  struct value unnamed = { TYPEDARRAY, 0, false, 5, memory };
  read_one("a kind N-API leaves unwritten", unnamed, false, 0);
  printf("the refusal: %s\n", thrown);
  struct value buffer = { ARRAYBUFFER, 0, false, 40, memory };
  read_one("an ArrayBuffer", buffer, true, 40);
  struct value view = { DATAVIEW, 0, false, 24, memory };
  read_one("a DataView", view, true, 24);
  struct value null = { NULLISH, 0, false, 0, NULL };
  read_one("null", null, true, 0);
  struct value other = { OTHER, 0, false, 0, NULL };
  read_one("a string", other, false, 0);
  if (strcmp(thrown, "buffer: an ArrayBuffer, a Buffer, a typed array, a DataView or null expected") != 0) {
    failures++;
    printf("FAILED a string's message: %s\n", thrown);
  }
  printf("%d failure(s)\n", failures);
  return failures != 0;
}
"""


class NodePackage(unittest.TestCase):
    """The Node package, `clients/node` (clients/node/README.md; ADR 0046, card 206)."""

    FILES = ["binding.gyp", "index.d.ts", "index.js", "package.json", "src/addon.c"]

    @classmethod
    def setUpClass(cls):
        with open(gen.HEADER, encoding="utf-8") as f:
            cls.text = f.read()
        cls.header = gen.parse(cls.text)

    def committed(self, name):
        with open(os.path.join(gen.ROOT, "clients", "node", name), encoding="utf-8") as f:
            return f.read()

    def test_the_committed_package_is_what_the_header_gives(self):
        files = gen_node.write_node(self.header)
        self.assertEqual(sorted(files), self.FILES)
        for name, content in files.items():
            self.assertEqual(self.committed(name), content, name)
        self.assertIs(gen.WRITERS["node"], gen_node.write_node)
        self.assertEqual(gen.LANGUAGES["node"], "node")

    def test_the_committed_log_reads_both_reports_and_closes_a_log_it_cannot_return(self):
        """The Node committed log (ADR 0070): `failedAt` and `withdrawnAt` each answer the
        position the ABI wrote when it answered true and null when it answered false, the
        addon handing both back from one call; and a log whose constants cannot be read is
        closed, as the Go client closes one it cannot return, after its error is read and
        before the error is thrown."""
        files = gen_node.write_node(self.header)
        log = files["index.js"].split("class CommittedLog {", 1)[1].split("\nclass ", 1)[0]
        for report, answered in (("failedAt", "failed"), ("withdrawnAt", "withdrawn")):
            abi = "cavalry_committed_log_" + ("failed_at" if report == "failedAt" else "withdrawn_at")
            body = log.split(f"  {report}() {{\n", 1)[1].split("\n  }", 1)[0]
            self.assertIn(f"const [{answered}, position] = addon.{abi}(this.handle);", body)
            self.assertIn(f"return {answered} ? position : null;", body)
            native = files["src/addon.c"].split(f"static napi_value fn_{abi}(", 1)[1].split("\n}\n", 1)[0]
            self.assertIn("int64_t position = 0;", native)
            self.assertIn(f"bool result = {abi}(log, &position);", native)
            self.assertLess(native.index("napi_set_element(env, tuple, 0, make_bool(env, result));"),
                            native.index("napi_set_element(env, tuple, 1, make_int64(env, position));"))
            self.assertIn(f"  {report}(): number | null;", files["index.d.ts"])
        # The third report, the lasting read of the image's fault (ADR 0080).
        faulted = log.split("  faulted() {\n", 1)[1].split("\n  }", 1)[0]
        self.assertIn("if (!addon.cavalry_committed_log_faulted(this.handle, f.buffer)) return null;", faulted)
        self.assertIn('return { code: f.int32("code"), sessionId: f.int32("session_id"), position: f.int64("position") };',
                      faulted)
        self.assertIn("  faulted(): { code: number; sessionId: number; position: number } | null;", files["index.d.ts"])
        native = files["src/addon.c"].split("static napi_value fn_cavalry_committed_log_faulted(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("bool result = cavalry_committed_log_faulted(log, fault);", native)
        opened = log.split("  constructor(handle, client) {\n", 1)[1].split("\n  }\n", 1)[0]
        read = opened.index('const failed = error("cavalry_committed_log_constants");')
        closed = opened.index("addon.cavalry_committed_log_close(handle, client.handle);")
        self.assertLess(opened.index("if (addon.cavalry_committed_log_constants(handle, c.buffer) !== 0) {"), read)
        self.assertLess(read, closed)
        self.assertLess(closed, opened.index("throw failed;"))

    def test_a_header_change_changes_the_addon_and_the_client(self):
        changed = gen.parse(self.text.replace("#define CAVALRY_MAX_IMAGES 256", "#define CAVALRY_MAX_IMAGES 512"))
        files = gen_node.write_node(changed)
        self.assertIn("  CAVALRY_MAX_IMAGES: 512,", files["index.js"])
        self.assertNotEqual(files["index.js"], self.committed("index.js"))
        changed.functions = [fn for fn in changed.functions if fn.name != "cavalry_version_patch"]
        addon = gen_node.write_node(changed)["src/addon.c"]
        self.assertNotIn("fn_cavalry_version_patch", addon)
        self.assertIn("fn_cavalry_version_minor", addon)

    def test_a_publications_close_zeroes_the_claim_struct_before_the_abis_close(self):
        """As the Python package's close does: the struct zeroed after the Buffer's release
        and before the ABI's close, so a commit, abort or reserved value after the close hands
        the ABI no freed handle (spec/c-abi.md, "Which claim a struct names")."""
        code = gen_node.write_node(self.header)["index.js"]
        close = code.split('closeHandle(this, "cavalry_publication_close")', 1)[0]
        close = close[close.rindex("  close() {"):]
        self.assertLess(close.index("this._release();"), close.index("new Uint8Array(this._claim.buffer).fill(0);"))

    def test_the_addon_wraps_every_function_and_the_poll_is_its_own(self):
        """One N-API function per ABI function, registered under the ABI's name, except the
        four that take the C fragment handler: the addon's `poll` makes the one
        `cavalry_subscription_poll` call with its trampoline and its `committedLogPoll` the
        one `cavalry_committed_log_poll` call with the same trampoline (ADR 0070), and the
        header's fields are read through `headerField`. The third and the fourth, a
        cluster session's poll and a cluster service's, are the addon's
        `clusterSessionPoll` and `clusterServicePoll`, each the one call of its ABI
        function with the cluster polls' trampoline, whose reads of a reply's values and
        an entry's the client reaches through `replyField` and `entryField` (ADR 0124)."""
        addon = gen_node.write_node(self.header)["src/addon.c"]
        self.assertEqual(gen_node.HANDLER_FUNCTIONS, ("cavalry_subscription_poll", "cavalry_committed_log_poll",
                                                      "cavalry_cluster_session_poll", "cavalry_cluster_service_poll"))
        for poll in ("cavalry_cluster_session_poll(session, cluster_trampoline, s, limit)",
                     "cavalry_cluster_service_poll(service, client, cluster_trampoline, s, limit)",
                     "cavalry_committed_log_poll(log, trampoline, s, limit)"):
            self.assertEqual(addon.count(poll), 2, poll)  # the nested refusal and the poll itself
        self.assertEqual(addon.count("cavalry_cluster_session_poll("), 2)
        self.assertEqual(addon.count("cavalry_cluster_service_poll("), 2)
        self.assertEqual(addon.count("cavalry_committed_log_poll("), 2)
        for fn in self.header.functions:
            if fn.name in gen_node.HANDLER_FUNCTIONS:
                self.assertNotIn(f"fn_{fn.name}", addon)
                continue
            self.assertIn(f"static napi_value fn_{fn.name}(napi_env env, napi_callback_info info)", addon)
            self.assertIn(f'{{ "{fn.name}", NULL, fn_{fn.name}, NULL, NULL, NULL, napi_default, NULL }},', addon)
        self.assertEqual(addon.count("cavalry_subscription_poll("), 2)  # the nested refusal and the poll itself
        own = ("registerSubscription", "poll", "registerCommittedLog", "committedLogPoll", "headerField",
               "registerClusterSession", "clusterSessionPoll", "replyField", "registerClusterService",
               "clusterServicePoll", "entryField", "view", "detach", "stringAt", "buffersHeld")
        self.assertEqual(gen_node.OWN_FUNCTIONS, own)
        for name in own:
            self.assertIn(f'{{ "{name}", NULL, fn_{name}, NULL, NULL, NULL, napi_default, NULL }},', addon)
        # The count the generator's docstring, the addon's opening comment and the README give.
        self.assertEqual(len(own), 15)
        self.assertIn("and fifteen of the addon's own", addon)
        self.assertIn("cavalry_header_values(s->current, &s->values)", addon)
        # The values of a reply and of an entry are read once, by the trampoline, before the
        # handler runs (ADR 0124), and nowhere else.
        self.assertEqual(addon.count("cavalry_cluster_reply_values(header, &s->reply)"), 1)
        self.assertEqual(addon.count("cavalry_cluster_entry_values(header, &s->entry)"), 1)
        self.assertEqual(addon.count("&s->reply"), 1)
        self.assertEqual(addon.count("&s->entry"), 1)
        trampoline = addon.split("static void cluster_trampoline(", 1)[1].split("\n}\n", 1)[0]
        self.assertLess(trampoline.index("cavalry_cluster_reply_values(header, &s->reply)"),
                        trampoline.index("napi_open_handle_scope("))

    def test_the_layout_the_client_reads_by_is_the_layout_ctypes_gives(self):
        """index.js reads a struct's fields from a DataView at the offsets `layout` computes
        from the header; the Python binding's ctypes structures are the same header's, laid
        out by the C ABI of this machine, so the two must agree, size and offset."""
        _abi = load_package()._abi
        layout = gen_node.layout(self.header)
        for struct in self.header.structs:
            cls = getattr(_abi, struct.name)
            self.assertEqual(layout[struct.name]["size"], ctypes.sizeof(cls), struct.name)
            for field in struct.fields:
                self.assertEqual(layout[struct.name]["fields"][field.name]["offset"], getattr(cls, field.name).offset,
                                 f"{struct.name}.{field.name}")
        index = gen_node.write_node(self.header)["index.js"]
        self.assertIn(f'"cavalry_buffer_claim_t": {{\n    "size": {layout["cavalry_buffer_claim_t"]["size"]},', index)

    def test_handler_errors_message_says_what_to_do_and_names_a_heading_of_the_readme(self):
        """CLAUDE.md: every error message says what to do next and names the docs anchor
        that explains it. The anchor `HandlerError` names is a heading of the README, and so
        is the one the addon's Error for a fragment N-API kept from the handler names; the
        messages are read from the generated source, since the test does not need Node."""
        files = gen_node.write_node(self.header)
        body = files["index.js"].split("class HandlerError extends Error {", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("fragment(s) this poll delivered", body)
        self.assertIn("before it stopped on a fault, which subscription.fault() reads", body)
        self.assertIn("Fix the handler: its first exception, ${describe(cause)}, is this error's cause", body)
        self.assertIn('const one = session ? "reply" : committedLog ? "entry" : "fragment";', body)
        self.assertIn("never reached the ${one} handler", body)
        self.assertIn("The first failure, ${describe(cause)}, is this ` +\n      `error's cause and says what to do.", body)
        self.assertIn("super(`${what} See clients/node/README.md#the-exception`, { cause });", body)
        # A committed log's poll names its own fault() and its entries: the fault of the
        # log's image is reported once, so the message must not send the reader to a
        # subscription's (clients/node/README.md, "The committed log").
        self.assertIn("which this CommittedLog's fault() reads \" +\n      \"until its next poll, and its faulted() "
                      "from then on when the fault is the log's own image's", body)
        log = files["index.js"].split("class CommittedLog {", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("throw new HandlerError(result[0], result[1], result[2], result[3], true, result[4]);", log)
        subscription = files["index.js"].split("class Subscription {", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("throw new HandlerError(result[0], result[1], result[2], result[3]);", subscription)
        # A committed log's entry the runtime kept from the handler, and every later entry of
        # that poll, did not reach it: the message says where to open the log again, and
        # `undeliveredAt` is that position (clients/node/README.md, "The committed log").
        self.assertIn("close this log and open a new one at position ${undeliveredAt}", body)
        self.assertIn("this.undeliveredAt = undeliveredAt;", body)
        failure = files["src/addon.c"].split("static napi_value failure_error(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("run the client on a Node built", failure)
        self.assertIn('"The ABI consumed the %s, so polling again does not deliver it", one);', failure)
        self.assertIn("close the log and open a new one at position %lld", failure)
        self.assertIn('the entry at position %lld, of session %d at term offset %d', failure)
        self.assertIn('napi_set_named_property(env, error, "position", make_int64(env, s->failed_position));', failure)
        self.assertIn('%s. %s. See "\n           "clients/node/README.md#the-exception"', failure)
        # A cluster session's poll speaks of replies and names its own fault(); a cluster
        # service's says that the entry was aborted and comes again (ADR 0124).
        self.assertIn("`the ${fragments} ${fragments === 1 ? one : many} this poll handed over`", body)
        self.assertIn("which this ClusterSession's fault() reads \" +\n      \"until its next poll\" :", body)
        self.assertIn("Its entry was aborted: it is not taken, ` +\n      `the poll ended at it, and the next poll "
                      "hands it over again. Fix the handler: what it did, ` +\n      `${describe(cause)}, is this "
                      "error's cause; every poll hands the entry over, and throws this, until the ` +\n      "
                      "`handler takes it.`", body)
        self.assertIn("`the runtime kept an entry from the entry handler ${took}.", body)
        self.assertIn("which this ClusterService's fault() reads until its next poll", body)
        self.assertIn('const what = cluster === "service" ? aborted : undelivered === 0 ?', body)
        self.assertIn("this.cluster = cluster;", body)
        no_action = files["index.js"].split("function noAction(value) {", 1)[1].split("\n}\n", 1)[0]
        self.assertIn('new CavalryError("cavalry_cluster_service_action", constants.CAVALRY_ERR_CLUSTER_ACTION,', no_action)
        self.assertIn("`the entry handler returned ${describe(value)}, which is no action: return nothing or "
                      "cavalry.CONTINUE to take ` +", no_action)
        self.assertIn(f"poll; see {book_root()}reference/c-abi.html#constants`);", no_action)
        cluster = files["src/addon.c"].split("static napi_value cluster_failure_error(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("run the client on a Node built", cluster)
        self.assertIn('"the entry at position %lld, of leadership term %lld"', cluster)
        self.assertIn("\"the reply of leadership term %lld, at the cluster's time %lld\"", cluster)
        self.assertIn('%s. %s. See "\n           "clients/node/README.md#the-exception"', cluster)
        with open(os.path.join(gen.ROOT, "clients", "node", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertIn("the-exception", slugs)
        self.assertIn("the-cluster-session", slugs)
        self.assertIn("the-cluster-service", slugs)
        # The section the exact reader's refusals name (ADR 0157).
        self.assertIn("a-services-timers", slugs)

    def test_the_cluster_session_and_the_cluster_service_have_the_shape_adr_0124_gives(self):
        """The Node cluster session and cluster service (ADR 0124), read from the generated
        source, since the test does not need Node; the runner's cluster round runs them. The
        client makes each from the ABI's handle. A session that cannot be returned is
        closed, after its error is read. Each poll is one call of the addon's, and throws
        `HandlerError` after it alone: a session's with `cluster` "session", a service's with
        "service" and, when the addon says the value kept is what the handler returned, a
        `CavalryError` for no action as its cause. The service's poll hands the addon the
        client's handle, which the ABI's poll holds, and the service itself, the handler's
        third argument. A close the ABI refuses from inside a handler keeps the handle. The
        getters of a reply's values and of an entry's read through the addon by index, in
        the order of its two switches. `ABORT`, `BREAK` and `CONTINUE` are the ABI's
        actions."""
        files = gen_node.write_node(self.header)
        index, addon, types = files["index.js"], files["src/addon.c"], files["index.d.ts"]
        client = index.split("class Client {", 1)[1].split("\nclass ", 1)[0]
        self.assertIn("const [code, handle] = addon.cavalry_connect_cluster(this.handle, members, responseChannel);\n"
                      "    check(\"cavalry_connect_cluster\", code);\n    return new ClusterSession(handle);", client)
        self.assertIn("const [code, handle] = addon.cavalry_cluster_service(this.handle);\n"
                      "    check(\"cavalry_cluster_service\", code);\n    return new ClusterService(handle, this);", client)
        session = index.split("class ClusterSession {", 1)[1].split("\nclass ", 1)[0]
        opened = session.split("  constructor(handle) {\n", 1)[1].split("\n  }\n", 1)[0]
        read = opened.index('const failed = error("cavalry_cluster_session_constants");')
        closed = opened.index("addon.cavalry_cluster_session_close(handle);")
        self.assertLess(opened.index("if (addon.cavalry_cluster_session_constants(handle, c.buffer) !== 0) {"), read)
        self.assertLess(read, closed)
        self.assertLess(closed, opened.index("throw failed;"))
        self.assertIn("this._state = addon.registerClusterSession(this._reply);\n    this._reply._state = this._state;",
                      opened)
        self.assertIn("  offer(message) { return addon.cavalry_cluster_session_offer(this.handle, message); }\n", session)
        self.assertIn("    const result = addon.clusterSessionPoll(this._state, this.handle, handler, fragmentLimit);\n"
                      "    if (typeof result === \"number\") return result;\n"
                      "    throw new HandlerError(result[0], result[1], result[2], result[3], false, null, \"session\");",
                      session)
        self.assertIn('    if (this.handle !== null) closeHandle(this, "cavalry_cluster_session_close");', session)
        service = index.split("class ClusterService {", 1)[1].split("\nclass ", 1)[0]
        self.assertIn("this._state = addon.registerClusterService(this._entry);\n    this._entry._state = this._state;",
                      service)
        self.assertIn("  reply(sessionId, message) { return addon.cavalry_cluster_service_reply(this.handle, sessionId, "
                      "message); }\n", service)
        # A service's timers (ADR 0157): one addon call each, with the arguments as given.
        # The addon reads a timer's id and its deadline exactly, as it reads every integer
        # since work item 460: a number that N-API would truncate is another timer or
        # another time.
        self.assertIn("  scheduleTimer(correlationId, deadline) {\n    return "
                      "addon.cavalry_cluster_service_schedule_timer(this.handle, correlationId, deadline);\n  }\n", service)
        self.assertIn("  cancelTimer(correlationId) { return addon.cavalry_cluster_service_cancel_timer(this.handle, "
                      "correlationId); }\n", service)
        schedule = addon.split("static napi_value fn_cavalry_cluster_service_schedule_timer(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn('int64_t correlation_id = (int64_t) int64_exact_arg(env, argv[1], "correlationId");', schedule)
        self.assertIn('int64_t deadline = (int64_t) int64_exact_arg(env, argv[2], "deadline");', schedule)
        cancel = addon.split("static napi_value fn_cavalry_cluster_service_cancel_timer(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn('int64_t correlation_id = (int64_t) int64_exact_arg(env, argv[1], "correlationId");', cancel)
        # Each read comes before the wrapper's ABI call, and a failed one returns before
        # it; and the reader is called from these three places alone, so from no trampoline.
        for wrapper, call in ((schedule, "int result = cavalry_cluster_service_schedule_timer("),
                              (cancel, "int result = cavalry_cluster_service_cancel_timer(")):
            last = wrapper.rindex("int64_exact_arg(env, argv[")
            self.assertLess(last, wrapper.index(call))
            self.assertIn("  if (arg_failed) return NULL;\n", wrapper[last:wrapper.index(call)])
        self.assertEqual(addon.count("int64_exact_arg(env, argv["), 3)
        self.assertEqual(addon.count("int64_exact_arg("), 4)
        # The reader, which every int64 parameter shares since work item 460: a number is
        # cast only inside the range a double carries exactly, each of its three refusals
        # ends with what its caller gave it to say, a timer's with the README's section on
        # timers, and none returns a value.
        timer = addon.split("static int64_t int64_exact_arg(", 1)[1].split("\n}\n", 1)[0]
        self.assertTrue(timer.rstrip().endswith("return int64_read(env, v, name, false, NEXT_TIMER);"), timer)
        self.assertIn('static const char *const NEXT_TIMER = "pass an integer, such as 77 for an id or '
                      'entry.timestamp + 50 for a deadline "\n  "50 ms after the entry, or a BigInt, such as 77n; '
                      'see clients/node/README.md#a-services-timers";', addon)
        reader = addon.split("static int64_t int64_read(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("    if (d >= (count ? 0.0 : -9007199254740991.0) && d <= 9007199254740991.0 && "
                      "(double) (int64_t) d == d) {\n      return (int64_t) d;\n    }\n", reader)
        self.assertIn("  if (napi_get_value_bigint_int64(env, v, &n, &lossless) == napi_ok) {\n"
                      "    if (lossless && (!count || n >= 0)) return n;\n", reader)
        self.assertEqual(len(re.findall(r",\s+next\);", reader)), 3)
        self.assertEqual(reader.count("napi_throw_range_error("), 2)
        self.assertEqual(reader.count("napi_throw_type_error("), 1)
        self.assertTrue(reader.rstrip().endswith("arg_failed = true;\n  return 0;"), reader[-80:])
        self.assertIn("    const result = addon.clusterServicePoll(this._state, this.handle, this._client.handle, handler, "
                      "fragmentLimit, this);\n    if (typeof result === \"number\") return result;\n"
                      "    throw new HandlerError(result[0], result[1], result[4] ? noAction(result[2]) : result[2], "
                      "result[3], false, null, \"service\");", service)
        self.assertNotIn("cavalry_cluster_service_action", index.replace('"cavalry_cluster_service_action"', ""))
        close = service.split("  close() {\n", 1)[1]
        self.assertLess(close.index("if (result !== 0 && addon.cavalry_errcode() === constants.CAVALRY_ERR_POLLING) "
                                    "throw error(\"cavalry_cluster_service_close\");"), close.index("this.handle = null;"))
        for cls, reader, fields in (
                ("ClusterReplyValues", "replyField", ("leadershipTermId", "timestamp")),
                ("ClusterEntryValues", "entryField", ("position", "leadershipTermId", "timestamp", "sessionId", "type",
                                                      "leaderMemberId", "timedOut", "correlationId"))):
            body = index.split(f"class {cls} {{", 1)[1].split("\nclass ", 1)[0]
            for i, field in enumerate(fields):
                self.assertIn(f"  get {field}() {{ return addon.{reader}(this._state, {i}); }}\n", body)
            self.assertEqual(body.count("  get "), len(fields))
        reply = addon.split("static napi_value fn_replyField(", 1)[1].split("\n}\n", 1)[0]
        for i, field in enumerate(("leadership_term_id", "timestamp")):
            self.assertIn(f"      case {i}: return make_int64(env, s->reply.{field});", reply)
        entry = addon.split("static napi_value fn_entryField(", 1)[1].split("\n}\n", 1)[0]
        for i, (field, make) in enumerate((("position", "make_int64"), ("leadership_term_id", "make_int64"),
                                           ("timestamp", "make_int64"), ("session_id", "make_int64"),
                                           ("type", "make_int32"), ("leader_member_id", "make_int32"),
                                           ("timed_out", "make_bool"), ("correlation_id", "make_bigint64"))):
            self.assertIn(f"      case {i}: return {make}(env, s->entry.{field});", entry)
        # Every field of the two structs has its getter: a field the header gains is a
        # getter to add.
        structs = {s.name: [f.name for f in s.fields] for s in self.header.structs}
        self.assertEqual(structs["cavalry_cluster_reply_values_t"], ["leadership_term_id", "timestamp"])
        self.assertEqual(structs["cavalry_cluster_entry_values_t"],
                         ["position", "leadership_term_id", "timestamp", "session_id", "type", "leader_member_id",
                          "timed_out", "correlation_id"])
        # Outside the handler's call, and for another kind of state, a value reads undefined.
        self.assertIn("if (s->current != NULL && s->cluster_values && s->cluster == CLUSTER_SESSION) {", reply)
        self.assertIn("if (s->current != NULL && s->cluster_values && s->cluster == CLUSTER_SERVICE) {", entry)
        poll = addon.split("static napi_value fn_clusterServicePoll(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("s->env = env; s->handler = argv[3]; s->self = argv[5]; s->service = service; s->polling = true;", poll)
        self.assertIn("s->polling = false; s->handler = NULL; s->self = NULL; s->service = NULL;", poll)
        for name in ("ABORT", "BREAK", "CONTINUE"):
            self.assertIn(f"const {name} = constants.CAVALRY_ACTION_{name};", index)
            self.assertIn(f"export const {name}: number;", types)
        exports = index.split("module.exports = {", 1)[1]
        for name in ("ABORT, BREAK, CONTINUE,", "ClusterSession", "ClusterReplyValues", "ClusterService",
                     "ClusterEntryValues"):
            self.assertIn(name, exports)
        self.assertIn("  connectCluster(members: string, responseChannel: string): ClusterSession;", types)
        self.assertIn("  clusterService(): ClusterService;", types)
        self.assertIn("  poll(handler: ReplyHandler, fragmentLimit: number | bigint): number;", types)
        self.assertIn("  poll(handler: ServiceHandler, fragmentLimit: number | bigint): number;", types)
        self.assertIn('  cluster: "session" | "service" | null;', types)

    def test_the_cluster_trampoline_aborts_a_services_entry_that_did_not_get_through_its_handler(self):
        """Invariant 1, for a cluster service and a cluster session in the Node client (ADR
        0124). The generated cluster section is compiled with the runner's `cc` against the
        stand-in for N-API, which fails each call of a reply and of an entry in turn, for a
        handler that returns and one that throws. A session's reply is held as a
        subscription's fragment: one the handler did not return from is counted once, with
        the first failure naming the call that failed and the reply by its term and the
        cluster's time, and a later reply of the poll still reaches the handler. A
        service's entry is held to more: every way it does not get through its handler, a
        throw, an N-API call that failed before the handler ran, or an answer the addon
        could not read, makes exactly one `cavalry_cluster_service_action` call, with
        `CAVALRY_ACTION_ABORT`, and an entry handed over after it in the same poll makes
        no N-API call, does not reach the handler, and is aborted too. What the handler
        returns is its action: nothing, null and CONTINUE make no call, BREAK and ABORT are
        passed on, 3 is passed, refused and aborted, and what is no whole int32 or no
        number, a promise among them, is aborted with no call of its own."""
        cc = shutil.which("cc")
        if cc is None:
            self.skipTest("no C compiler on PATH; the Node client's install needs one, and both CI runners have it")
        addon = gen_node.write_node(self.header)["src/addon.c"]
        code = lint.blank(addon)
        makers = addon.index("static napi_value make_int32(")
        end = lint.block_end(code, addon.index("{", addon.index("static void trampoline(")))
        cluster_start = addon.index("/* A cluster session's poll and a cluster service's (ADR 0124).")
        cluster_end = lint.block_end(code, addon.index("{", addon.index("static napi_value cluster_report(")))
        self.assertLess(end, cluster_start)
        with tempfile.TemporaryDirectory() as tmp:
            source = os.path.join(tmp, "harness.c")
            with open(source, "w", encoding="utf-8") as f:
                f.write(TRAMPOLINE_HARNESS.split("@TRAMPOLINE@", 1)[0] + CLUSTER_STANDINS + addon[makers:end] + "\n\n" +
                        addon[cluster_start:cluster_end] + "\n" + CLUSTER_MAIN)
            binary = os.path.join(tmp, "harness")
            include = os.path.join(gen.ROOT, "crates", "cavalry-ffi", "include")
            built = subprocess.run([cc, "-std=c11", "-Wall", "-Wextra", "-I", include, source, "-o", binary],
                                   capture_output=True, text=True)
            self.assertEqual(built.returncode, 0, built.stderr)
            ran = subprocess.run([binary], capture_output=True, text=True)
        self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
        # What the runtime is asked for, which clients/node/README.md, "The call-back, by
        # construction", records: a reply costs what a subscription's fragment costs, and a
        # service's entry one call more, the type of what its handler returned.
        self.assertIn("a reply whose handler returns calls: napi_open_handle_scope napi_create_external_buffer "
                      "napi_get_reference_value napi_get_undefined napi_call_function napi_get_typedarray_info "
                      "napi_detach_arraybuffer napi_close_handle_scope\n", ran.stdout)
        self.assertIn("an entry whose handler returns calls: napi_open_handle_scope napi_create_external_buffer "
                      "napi_get_reference_value napi_get_undefined napi_call_function napi_typeof "
                      "napi_get_typedarray_info napi_detach_arraybuffer napi_close_handle_scope\n", ran.stdout)
        self.assertIn("a cluster service's report's cause: the addon could not make the body's Buffer "
                      "(napi_create_external_buffer) for the entry at position 320, of leadership term 5: N-API status "
                      "9, napi_generic_failure; the runtime refused a call the addon makes for every reply and every "
                      "entry: call poll on the thread that made the client, on a Node that package.json's engines "
                      "admits. The entry was aborted: the ABI did not take it, the poll ended at it, and the next poll "
                      "hands it over again. See clients/node/README.md#the-exception\n", ran.stdout)
        self.assertIn("a cluster session's report's cause: the addon could not make the body's Buffer "
                      "(napi_create_external_buffer) for the reply of leadership term 5, at the cluster's time "
                      "1700000000000: N-API status 9, napi_generic_failure; the runtime refused a call the addon makes "
                      "for every reply and every entry: call poll on the thread that made the client, on a Node that "
                      "package.json's engines admits. The ABI consumed the reply, so polling again does not deliver it. "
                      "See clients/node/README.md#the-exception\n", ran.stdout)
        self.assertIn("a report with no values' cause: the addon could not open a handle scope (napi_open_handle_scope) "
                      "for an entry whose values the ABI did not give: ", ran.stdout)
        self.assertIn("0 failure(s)", ran.stdout)

    def test_the_trampoline_counts_and_reports_every_fragment_the_handler_did_not_see(self):
        """Invariant 1: the ABI has consumed a fragment before the trampoline runs, so a
        fragment the handler does not see, because N-API refused a step of the call, is
        counted and its failure kept for poll to report, never dropped; a committed log's
        entry is held to the same, with the step that makes its position. The generated
        trampoline and its helpers are compiled with the runner's `cc` against
        TRAMPOLINE_HARNESS, a stand-in for N-API that fails each call of a fragment in turn,
        for a handler that returns and one that throws: a fragment the handler returned from
        is counted nowhere, every other is counted once, in `raised` or `undelivered`, with
        the first failure naming the call that failed, its status and the frame; every handle
        scope opened is closed and every body made is detached; and a later fragment does not
        replace the poll's first failure. A committed log's entry the handler never saw keeps
        the position the ABI gave for it, 960 in the stand-in, and a later entry of the same
        poll makes no N-API call and does not reach the handler, so that a service never
        applies an entry after a gap; a subscription's later fragment still reaches it. The
        harness compiles the addon's `failure_error` and `report` too: a committed log's poll
        reports that first position, and its cause names the entry by its position, as its
        `position` property too, and says to open the log again there."""
        cc = shutil.which("cc")
        if cc is None:
            self.skipTest("no C compiler on PATH; the Node client's install needs one, and both CI runners have it")
        addon = gen_node.write_node(self.header)["src/addon.c"]
        code = lint.blank(addon)
        # The value makers report uses, then the trampoline and its helpers, then the Error a
        # poll reports and the tuple it returns.
        makers = addon.index("static napi_value make_int32(")
        start = addon.index("/* N-API's statuses by number")
        end = lint.block_end(code, addon.index("{", addon.index("static void trampoline(")))
        error_start = addon.index("static napi_value failure_error(")
        error_end = lint.block_end(code, addon.index("{", addon.index("static napi_value report(")))
        with tempfile.TemporaryDirectory() as tmp:
            source = os.path.join(tmp, "harness.c")
            with open(source, "w", encoding="utf-8") as f:
                f.write(TRAMPOLINE_HARNESS.replace("@TRAMPOLINE@", addon[makers:end] + "\n\n" + addon[error_start:error_end]))
            binary = os.path.join(tmp, "harness")
            include = os.path.join(gen.ROOT, "crates", "cavalry-ffi", "include")
            built = subprocess.run([cc, "-std=c11", "-Wall", "-Wextra", "-I", include, source, "-o", binary],
                                   capture_output=True, text=True)
            self.assertEqual(built.returncode, 0, built.stderr)
            ran = subprocess.run([binary], capture_output=True, text=True)
        self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
        # What the runtime is asked for per fragment, which clients/node/README.md, "The
        # call-back, by construction", records: one reference read, the Header's, and none made.
        self.assertIn("a fragment whose handler returns calls: napi_open_handle_scope napi_create_external_buffer "
                      "napi_get_reference_value napi_get_undefined napi_call_function napi_get_typedarray_info "
                      "napi_detach_arraybuffer napi_close_handle_scope\n", ran.stdout)
        # A committed log's entry asks for one thing more, the number its position is handed
        # to the handler as (ADR 0070).
        self.assertIn("an entry whose handler returns calls: napi_open_handle_scope napi_create_external_buffer "
                      "napi_get_reference_value napi_get_undefined napi_create_int64 napi_call_function "
                      "napi_get_typedarray_info napi_detach_arraybuffer napi_close_handle_scope\n", ran.stdout)
        # The cause a service reads when the runtime kept an entry from the handler: the entry
        # by its position, and the position to open the log again at, which is the first such
        # entry's (clients/node/README.md, "The committed log").
        self.assertIn("a committed log's report's cause: the addon could not make the body's Buffer "
                      "(napi_create_external_buffer) for the entry at position 960, of session 7 at term offset 4096: "
                      "N-API status 9, napi_generic_failure; the runtime refused a call the addon makes for every "
                      "fragment: call poll on the thread that made the client, on a Node that package.json's engines "
                      "admits. The ABI consumed the entry, and the handler was handed no entry of this poll from "
                      "position 960 on: close the log and open a new one at position 960. See "
                      "clients/node/README.md#the-exception\n", ran.stdout)
        self.assertIn("a subscription's report's cause: the addon could not make the body's Buffer "
                      "(napi_create_external_buffer) for the fragment of session 7 at term offset 4096: N-API status 9, "
                      "napi_generic_failure; the runtime refused a call the addon makes for every fragment: call poll "
                      "on the thread that made the client, on a Node that package.json's engines admits. The ABI "
                      "consumed the fragment, so polling again does not deliver it. See "
                      "clients/node/README.md#the-exception\n", ran.stdout)
        self.assertIn("0 failure(s)", ran.stdout)

    def test_every_struct_argument_is_checked_for_its_size_and_alignment(self):
        """`module.exports.addon` makes every wrapper public, and the ABI reads and writes a
        whole struct at the address it is given, so a wrapper reads a struct argument with
        struct_arg, which refuses a buffer smaller than the struct or not aligned for it,
        never with bytes_arg alone."""
        addon = gen_node.write_node(self.header)["src/addon.c"]
        structs = {s.name for s in self.header.structs}
        checked = 0
        for fn in self.header.functions:
            for p in fn.params:
                t = " ".join(p.type.split())
                base = t[6:] if t.startswith("const ") else t
                if base.endswith(" *") and base[:-2] in structs:
                    inner = base[:-2]
                    body = addon.split(f"static napi_value fn_{fn.name}(", 1)[1].split("\n}\n", 1)[0]
                    self.assertIn(f"struct_arg(env, argv[", body, fn.name)
                    self.assertIn(f"sizeof({inner}), _Alignof({inner}), \"{p.name}\")", body, fn.name)
                    checked += 1
        self.assertGreaterEqual(checked, 10)
        self.assertNotRegex(addon, r"bytes_arg\(env, argv\[\d+\], NULL,")

    def test_a_poll_makes_no_reference_of_its_own(self):
        """ADR 0046: the client's own code makes no allocation of its own per message. A
        reference is a native object and a V8 global handle, so the addon's poll holds the
        handler's napi_value, valid for the call, and neither the poll nor the trampoline
        and its helpers make or delete a reference."""
        addon = gen_node.write_node(self.header)["src/addon.c"]
        code = lint.blank(addon)
        for name in ("fn_poll", "trampoline", "keep_failure", "undelivered", "threw", "report", "failure_error",
                     "fn_clusterSessionPoll", "fn_clusterServicePoll", "cluster_trampoline", "cluster_keep_failure",
                     "cluster_abort", "cluster_undelivered", "cluster_hold", "cluster_action", "cluster_failure_error",
                     "cluster_report"):
            start = code.index("{", re.search(rf"^static \w+ \*?{name}\(", code, re.M).start())
            body = code[start:lint.block_end(code, start)]
            for made in ("napi_create_reference(", "napi_delete_reference(", "napi_reference_ref(", "napi_reference_unref("):
                self.assertNotIn(made, body, f"{name} calls {made}")
        self.assertIn("s->handler = argv[2];", addon)
        # A cluster service's poll holds the JS service the same way, for the call alone.
        self.assertIn("s->self = argv[5];", addon)

    def test_the_images_are_a_refusal_where_the_abi_refuses_them(self):
        """Work item 468. The ABI refuses a subscription's image count, and its image at an
        index, from inside a handler of the subscription's own poll, with the code for a
        call during a poll, and after the subscription's own close, when the client hands
        it a null handle. It answers -1 for the count and no image for the index, which is
        also its answer for an index past the count, and a success clears no error.
        The list looped up to that -1 and returned an empty array, and the image at an
        index was null.
        Now the list and the image at an index are each the refusal the client gives for
        a call the ABI refused: `CavalryError` for the count's function. The image at an
        index asks the count when the ABI hands back no image, and the count's refusal
        is the answer. The count itself still returns -1."""
        index = gen_node.write_node(self.header)["index.js"]
        self.assertIn("  images() {\n"
                      "    const count = this.imageCount();\n"
                      "    if (count < 0) throw error(\"cavalry_subscription_image_count\");\n"
                      "    const images = [];\n"
                      "    for (let i = 0; i < count; i++) images.push(this.imageAtIndex(i));\n"
                      "    return images;\n"
                      "  }\n", index)
        self.assertIn("  imageAtIndex(index) {\n"
                      "    const pointer = addon.cavalry_subscription_image_at_index(this.handle, index);\n"
                      "    if (pointer !== null) {\n"
                      "      if (this._listing === null) this._listing = {};\n"
                      "      return new Image(pointer, this);\n"
                      "    }\n"
                      "    if (this.imageCount() < 0) throw error(\"cavalry_subscription_image_count\");\n"
                      "    return null;\n"
                      "  }\n", index)
        self.assertIn("  imageCount() { return addon.cavalry_subscription_image_count(this.handle); }\n", index)
        self.assertEqual(index.count("this.imageCount()"), 2)

    def test_the_declarations_say_where_the_three_image_methods_answer_minus_one_or_throw(self):
        """Work item 477. `index.js` says where a subscription's image count answers -1 and
        where its list of images and its image at an index throw, and `index.d.ts`
        declared the three with no comment, so a TypeScript reader, whose editor shows the
        declarations' comments, saw a count, an array and `Image | null` and nothing of a
        refusal. Each declaration now has a doc comment that names both places where the
        ABI refuses the call, a handler of the subscription's own poll and after its own
        close, with the ABI's code for each, and says which of -1 and a `CavalryError`
        the method answers with."""
        types = gen_node.write_node(self.header)["index.d.ts"]
        declared = types.split("export class Subscription {\n", 1)[1].split("\n}\n", 1)[0]
        for declaration, answer in (("  imageCount(): number;\n", "or -1 where the ABI refuses the call"),
                                    ("  imageAtIndex(index: number | bigint): Image | null;\n", "it throws `CavalryError`"),
                                    ("  images(): Image[];\n", "it throws `CavalryError`")):
            self.assertEqual(declared.count(declaration), 1, declaration)
            before = declared.split(declaration, 1)[0]
            self.assertTrue(before.endswith(" */\n"), declaration)
            comment = " ".join(before.rsplit("  /** ", 1)[1].replace("\n   * ", " ").split())
            self.assertIn(answer, comment, declaration)
            self.assertIn("a handler of this subscription's own poll", comment, declaration)
            self.assertIn("after this subscription's own `close()`", comment, declaration)
            self.assertIn("CAVALRY_ERR_POLLING", comment, declaration)
            self.assertIn("CAVALRY_ERR_NULL", comment, declaration)
            self.assertEqual("It does not throw." in comment, declaration.startswith("  imageCount"), declaration)

    def test_every_integer_argument_is_read_exactly_or_refused_before_the_abi_is_called(self):
        """Work item 460. N-API's own conversions change a number that is no integer its
        parameter holds, and say nothing: `napi_get_value_int64` drops a fraction, reads a
        NaN or an infinity as 0 and holds a number past int64 to the nearest int64, and
        `napi_get_value_int32` keeps the low 32 bits, so that a truncate at NaN was a
        truncate at 0. The addon calls neither. Every integer argument of every wrapper
        and of the addon's own functions is read by a reader that takes an integer its
        parameter holds and refuses the rest: a RangeError for a number, and for a BigInt
        where the parameter takes one, and a TypeError for a value of another type, a
        BigInt among them for an int32. Each refusal has the parameter's name, its range
        and the README's section, comes before the wrapper's ABI call, and is followed by
        the wrapper's return. The readers are compiled with the runner's `cc` against a
        stand-in for the N-API calls they make and run over each kind of value: a number
        costs one call, as the conversion it replaces did, and a BigInt two. The types
        admit a BigInt wherever the addon does, and a typed array of a kind the addon
        does not name is refused, since its length in bytes would be a guess."""
        files = gen_node.write_node(self.header)
        addon = files["src/addon.c"]
        for conversion in ("napi_get_value_int64(", "napi_get_value_int32(", "napi_get_value_uint32("):
            self.assertNotIn(conversion, addon)
        readers = {"int": "int32_arg", "int32_t": "int32_arg", "int64_t": "int64_arg", "size_t": "size_arg"}
        read = own = 0
        for fn in self.header.functions:
            wrapper = addon.split(f"static napi_value fn_{fn.name}(", 1)
            if len(wrapper) == 1:
                continue  # a function the package does not wrap one to one, a poll among them
            body = wrapper[1].split("\n}\n", 1)[0]
            for param in fn.params:
                if "*" in param.type or param.type not in readers:
                    self.assertNotIn(param.type, ("uint8_t", "uint16_t", "int8_t"), "the header has a narrow integer "
                                     "now: count its `int_arg` among the reads this test pins, below")
                    continue
                reader = "int64_exact_arg" if (fn.name, param.name) in gen_node.EXACT_INT64 else readers[param.type]
                line = f'{param.type} {param.name} = ({param.type}) {reader}(env, argv['
                if param.type == "size_t" and f"size_t {param.name} = 0; const uint8_t *" in body:
                    # The length of a message: the addon's own, the length of the bytes it
                    # was given, which `bytes_arg` writes; no argument is read for it.
                    self.assertIn(f"bytes_arg(env, argv[", body.split(f"size_t {param.name} = 0; const uint8_t *", 1)[1]
                                  .split("\n", 1)[0])
                    self.assertNotIn(line, body)
                    own += 1
                    continue
                self.assertEqual(body.count(line), 1, f"{fn.name}'s {param.name}")
                at = body.index(line)
                self.assertTrue(body[at:].split("\n", 2)[1] == "  if (arg_failed) return NULL;", (fn.name, param.name))
                self.assertLess(at, body.index(f"{fn.name}("), (fn.name, param.name))
                read += 1
        self.assertGreaterEqual(read, 20)
        self.assertEqual(own, 4)  # a publication's offer, a session's offer, a service's reply and its snapshot
        # Every integer the addon reads from an argument, the hand-written functions' among
        # them, by reader and parameter; and after each, the wrapper returns on a refusal.
        reads = re.findall(r"^.*?\b(int64_arg|int64_exact_arg|int32_arg|size_arg|int_arg)\(env, argv\[\d\], "
                           r"\"(\w+)\"[^\n]*\n([^\n]*)\n", addon, re.M)
        self.assertEqual(sorted({(reader, name): sum(1 for r in reads if r[:2] == (reader, name))
                                 for reader, name, _ in reads}.items()), sorted({
            ("int32_arg", "abiVersion"): 1, ("int32_arg", "action"): 1, ("int32_arg", "index"): 3,
            ("int32_arg", "replayStreamId"): 1, ("int32_arg", "streamId"): 4,
            ("int64_arg", "length"): 1, ("int64_arg", "newStartPosition"): 1, ("int64_arg", "offset"): 1,
            ("int64_arg", "position"): 3, ("int64_arg", "recordingId"): 5, ("int64_arg", "replaySessionId"): 1,
            ("int64_arg", "sessionId"): 1, ("int64_arg", "value"): 1,
            ("int64_exact_arg", "correlationId"): 2, ("int64_exact_arg", "deadline"): 1,
            ("size_arg", "fragmentLimit"): 4, ("size_arg", "index"): 1, ("size_arg", "length"): 1}.items()))
        for reader, name, after in reads:
            self.assertEqual(after, "  if (arg_failed) return NULL;", (reader, name))
        # A refusal names the parameter as the package's method names it, the name the
        # caller wrote (ADR 0164): camel case for the ABI's, and `message` for the bytes
        # the ABI calls `buffer`.
        self.assertEqual(gen_node.said("new_start_position"), "newStartPosition")
        self.assertEqual(gen_node.said("buffer"), "message")
        self.assertEqual(sorted(re.findall(r'bytes_arg\(env, argv\[\d\], &length, "(\w+)"\);', addon)),
                         ["message", "message", "message", "state"])
        # A string's name too: a response channel is `responseChannel`, as `connectCluster`
        # names it. Every string the addon reads is pinned, so no call escapes the pin.
        strings = re.findall(r'string_arg\(env, argv\[\d\], \w+, sizeof \w+, "(\w+)"\);', addon)
        self.assertEqual(sorted(strings), ["channel"] * 7 + ["dir", "members", "responseChannel"])
        self.assertEqual(len(strings), len(re.findall(r"\bstring_arg\(env, argv\[", addon)))
        # No reader of any kind is given a name with an underscore, whatever it is passed
        # between the argument and the name: the length a bytes reader writes, a string's
        # buffer and its size, a struct's size and alignment.
        self.assertNotRegex(addon, r'\b\w+_arg\(env, argv\[\d+\],[^;"]*"[A-Za-z]*_[A-Za-z_]*"')
        self.assertEqual(len(reads), len(re.findall(r"\b(?:int64_arg|int64_exact_arg|int32_arg|size_arg|int_arg)"
                                                    r"\(env, argv\[", addon)))
        # A narrower integer type, which the header has none of today, is read with its
        # own range.
        narrow = gen.parse(self.text.replace("int cavalry_stop_replay(cavalry_t *client,",
                                             "int cavalry_stop_replay(cavalry_t *client, uint8_t a, uint16_t b, int8_t c,", 1))
        wrapper = gen_node.write_node(narrow)["src/addon.c"].split("static napi_value fn_cavalry_stop_replay(", 1)[1]
        for line in ('  uint8_t a = (uint8_t) int_arg(env, argv[1], "a", 0, UINT8_MAX);\n  if (arg_failed) return NULL;\n',
                     '  uint16_t b = (uint16_t) int_arg(env, argv[2], "b", 0, UINT16_MAX);\n  if (arg_failed) return NULL;\n',
                     '  int8_t c = (int8_t) int_arg(env, argv[3], "c", INT8_MIN, INT8_MAX);\n  if (arg_failed) return NULL;\n'):
            self.assertIn(line, wrapper.split("\n}\n", 1)[0])
        # The types: a BigInt wherever the addon reads an int64 or a count, so that the
        # follow length, a BigInt, is a length a replay's types take.
        types = files["index.d.ts"]
        self.assertIn("  CAVALRY_FOLLOW_LENGTH: bigint;\n", types)
        for line in ("  stopRecording(recordingId: number | bigint): void;",
                     "  truncateRecording(recordingId: number | bigint, position: number | bigint): void;",
                     "  purgeSegments(recordingId: number | bigint, newStartPosition: number | bigint): void;",
                     "  purgeRecording(recordingId: number | bigint): void;",
                     "  startReplay(recordingId: number | bigint, position: number | bigint, length: number | bigint, "
                     "replayStreamId: number, channel: string): Replay;",
                     "  stopReplay(replaySessionId: number | bigint): void;",
                     "  committedLog(position: number | bigint): CommittedLog | null;",
                     "  tryClaim(length: number | bigint): number;",
                     "  setReservedValue(value: number | bigint): number;",
                     "  imageAtIndex(index: number | bigint): Image | null;",
                     "  reply(sessionId: number | bigint, message: Buffer | Uint8Array): number;"):
            self.assertEqual(types.count(line + "\n"), 1, line)
        self.assertEqual(types.count("fragmentLimit: number | bigint): number;\n"), 4)
        self.assertNotIn("fragmentLimit: number)", types)
        # A typed array's length in bytes: a width for each kind the addon names, and a
        # refusal of any other, as Float16Array was to the addon when Node added it.
        bytes_arg = addon.split("static void *bytes_arg(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("(t == napi_float64_array || t == napi_bigint64_array || t == napi_biguint64_array) ? 8 : 0;\n"
                      "    if (width == 0) {\n", bytes_arg)
        self.assertIn('"%s: a typed array of a kind this addon does not know the element width of: "', bytes_arg)
        self.assertIn('clients/node/README.md#what-it-must-never-do", name);\n      napi_throw_type_error(env, NULL, '
                      'message);\n      arg_failed = true;\n      if (length) *length = 0;\n      return NULL;\n', bytes_arg)
        for poll in ("fn_poll", "fn_committedLogPoll", "fn_clusterSessionPoll", "fn_clusterServicePoll"):
            body = addon.split(f"static napi_value {poll}(", 1)[1].split("\n}\n", 1)[0]
            self.assertEqual(body.count('size_t limit = size_arg(env, argv['), 1, poll)
        with open(os.path.join(gen.ROOT, "clients", "node", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertLessEqual({"what-it-must-never-do", "a-services-timers"}, slugs)
        # What the tests below cannot see by running the readers: that a count is read as
        # an int64 only where a `size_t` is as wide, and that no other function of the
        # addon reads a number for itself, past the two readers and the trampoline's read
        # of a handler's action.
        self.assertIn("_Static_assert(sizeof(size_t) == sizeof(int64_t), ", addon)
        self.assertEqual(addon.count("napi_get_value_double("), 3)
        for function in ("int64_read", "int_arg", "cluster_action"):
            start = addon.index("{", re.search(rf"^static \w+ {function}\(", addon, re.M).start())
            self.assertEqual(addon[start:lint.block_end(lint.blank(addon), start)].count("napi_get_value_double("), 1,
                             function)
        # The messages are built in buffers on the stack: the readers run under the longest
        # name an integer parameter of the header has, so that a longer one fails here.
        longest = max((param.name for fn in self.header.functions for param in fn.params
                       if "*" not in param.type and param.type in ("int", "int32_t", "int64_t", "size_t")), key=len)
        self.assertEqual(longest, "new_start_position")
        cc = shutil.which("cc")
        if cc is None:
            self.skipTest("no C compiler on PATH; the Node client's install needs one, and both CI runners have it")
        code = lint.blank(addon)
        start = addon.index("/* What a refused integer argument tells the caller to do next")
        end = lint.block_end(code, addon.index("{", addon.index("static int32_t int32_arg(")))
        self.assertLess(addon.index("static size_t size_arg("), end)
        with tempfile.TemporaryDirectory() as tmp:
            source = os.path.join(tmp, "readers.c")
            with open(source, "w", encoding="utf-8") as f:
                f.write(READERS_HARNESS.replace("@READERS@", addon[start:end]).replace("@NAME@", longest))
            binary = os.path.join(tmp, "readers")
            built = subprocess.run([cc, "-std=c11", "-Wall", "-Wextra", source, "-o", binary],
                                   capture_output=True, text=True)
            self.assertEqual(built.returncode, 0, built.stderr)
            self.assertEqual(built.stderr, "")
            ran = subprocess.run([binary], capture_output=True, text=True)
        self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
        # What each kind of refusal says: the parameter, the range it is held to, what was
        # wrong, what to pass, and the README's section. A count's range begins at 0, so
        # no message tells a caller to pass what the same reader refuses.
        never = "see clients/node/README.md#what-it-must-never-do"
        int64 = (f"{longest}: an integer from -(2 ** 53 - 1) to 2 ** 53 - 1 expected, or a BigInt from -(2n ** 63n) "
                 f"to 2n ** 63n - 1n")
        count = f"{longest}: an integer from 0 to 2 ** 53 - 1 expected, or a BigInt from 0n to 2n ** 63n - 1n"
        number = "; a number with a fraction or outside that range would be passed as another value: "
        big = "; a BigInt outside that range would be passed as another value: "
        neither = ", and the value given is neither a number nor a BigInt: "
        pass64 = f"pass an integer or a BigInt in its range; {never}"
        timer = ("pass an integer, such as 77 for an id or entry.timestamp + 50 for a deadline 50 ms after the entry, "
                 "or a BigInt, such as 77n; see clients/node/README.md#a-services-timers")
        int32 = f"{longest}: an integer from -2147483648 to 2147483647 expected"
        self.assertEqual(ran.stdout, "".join(line + "\n" for line in (
            f"an int64's number: {int64}{number}{pass64}",
            f"an int64's BigInt: {int64}{big}{pass64}",
            f"an int64's other value: {int64}{neither}{pass64}",
            f"a timer's number: {int64}{number}{timer}",
            f"a count's number: {count}{number}{pass64}",
            f"a count's BigInt: {count}{big}{pass64}",
            f"a count's other value: {count}{neither}{pass64}",
            f"an int32's number: {int32}{number}pass an integer in that range; {never}",
            f"an int32's other value: {int32}, and the value given is no number: pass an integer in that range; {never}",
            "0 failure(s)")))
        # The kind begins as none, so that a runtime whose N-API leaves it unwritten for a
        # kind it does not name, as Node 24.0 to 24.13 do for Float16Array, is refused
        # too and not read at the width the stack happened to hold.
        self.assertIn("napi_typedarray_type t = (napi_typedarray_type) -1; napi_value ab;", bytes_arg)
        start = addon.index("static void *bytes_arg(")
        end = lint.block_end(code, addon.index("{", start))
        with tempfile.TemporaryDirectory() as tmp:
            source = os.path.join(tmp, "bytes.c")
            with open(source, "w", encoding="utf-8") as f:
                f.write(BYTES_HARNESS.replace("@BYTES@", addon[start:end]))
            binary = os.path.join(tmp, "bytes")
            built = subprocess.run([cc, "-std=c11", "-Wall", "-Wextra", source, "-o", binary],
                                   capture_output=True, text=True)
            self.assertEqual(built.returncode, 0, built.stderr)
            self.assertEqual(built.stderr, "")
            ran = subprocess.run([binary], capture_output=True, text=True)
        self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
        self.assertEqual(ran.stdout, "the refusal: buffer: a typed array of a kind this addon does not know the element "
                         "width of: pass a Uint8Array over the same bytes, new Uint8Array(a.buffer, a.byteOffset, "
                         "a.byteLength); see clients/node/README.md#what-it-must-never-do\n0 failure(s)\n")

    def test_the_reserved_value_is_a_bigint_both_ways(self):
        """Invariant 1: the reserved value is any int64 a publisher sets, so the header's
        field reaches the handler as a BigInt, exact over the whole range, never as a number,
        which N-API rounds beyond 2^53; `setReservedValue` takes a BigInt and refuses one
        outside the int64 range rather than let N-API wrap it; and the types say both."""
        files = gen_node.write_node(self.header)
        addon = files["src/addon.c"]
        index = gen_node.HEADER_FIELDS.index("reserved_value")
        self.assertIn(f"    case {index}: return make_bigint64(env, f->reserved_value);", addon)
        self.assertIn("static napi_value make_bigint64(napi_env env, int64_t n) { napi_value v; "
                      "napi_create_bigint_int64(env, n, &v); return v; }", addon)
        value = addon.split("static int64_t int64_arg(", 1)[1].split("\n}\n", 1)[0]
        self.assertTrue(value.rstrip().endswith("return int64_read(env, v, name, false, NEXT_INT64);"), value)
        reader = addon.split("static int64_t int64_read(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("  if (napi_get_value_bigint_int64(env, v, &n, &lossless) == napi_ok) {\n"
                      "    if (lossless && (!count || n >= 0)) return n;\n", reader)
        self.assertIn("napi_throw_range_error(env, NULL, message);", reader)
        self.assertIn(f"get reservedValue() {{ return addon.headerField(this._state, {index}); }}", files["index.js"])
        self.assertIn("  readonly reservedValue: bigint | undefined;", files["index.d.ts"])
        self.assertIn("  setReservedValue(value: number | bigint): number;", files["index.d.ts"])

    def test_check_fails_on_a_package_that_differs_and_says_what_to_do(self):
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copytree(os.path.join(gen.ROOT, "clients", "node"), os.path.join(tmp, "clients", "node"),
                            ignore=shutil.ignore_patterns("build", "node_modules", "package-lock.json"))
            os.makedirs(os.path.join(tmp, "crates", "cavalry-ffi", "include"))
            shutil.copy(gen.HEADER, os.path.join(tmp, "crates", "cavalry-ffi", "include", "cavalry.h"))
            root, header = gen.ROOT, gen.HEADER
            gen.ROOT = tmp
            gen.HEADER = os.path.join(tmp, "crates", "cavalry-ffi", "include", "cavalry.h")
            try:
                self.assertEqual(gen.main(["generate.py", "node", "--check"]), 0)
                with open(os.path.join(tmp, "clients", "node", "src", "addon.c"), "a", encoding="utf-8") as f:
                    f.write("/* edited by hand */\n")
                import io
                import contextlib
                err = io.StringIO()
                with contextlib.redirect_stderr(err):
                    self.assertEqual(gen.main(["generate.py", "node", "--check"]), 1)
                self.assertIn("differs from what the header gives in src/addon.c", err.getvalue())
                self.assertIn("python3 clients/generate.py node", err.getvalue())
            finally:
                gen.ROOT, gen.HEADER = root, header


# The Go client's shim.c, whole, compiled with the runner's `cc` against a stand-in for the
# ABI's functions it calls and for the Go functions cgo exports, which a header of this
# name declares in a cgo build. The stand-in for `cavalry_cluster_service_poll` hands the
# trampoline three entries as the ABI does: an abort leaves its entry and ends the poll, a
# break takes its entry and ends the poll, and a value that is no action is refused and
# leaves the action as it was. `main` gives the Go side's stand-in the answers of each
# case, and checks the count, the action calls made, what the shim wrote for the Go side
# and the error it kept.
GO_SHIM_EXPORTS = r"""
#include <stddef.h>
#include <stdint.h>
#include "cavalry.h"
void cavalryGoFragment(uintptr_t slot, uint8_t *buffer, size_t length, cavalry_header_t *header);
void cavalryGoEntry(uintptr_t slot, uint8_t *buffer, size_t length, cavalry_header_t *header, int64_t position);
void cavalryGoReply(uintptr_t slot, uint8_t *buffer, size_t length, int64_t leadership_term_id, int64_t timestamp);
int32_t cavalryGoClusterEntry(uintptr_t slot, uint8_t *buffer, size_t length, int64_t position, int64_t leadership_term_id,
                              int64_t timestamp, int64_t session_id, int32_t type, int32_t leader_member_id,
                              int32_t timed_out, int64_t correlation_id);
"""

GO_SHIM_HARNESS = r"""
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include "shim.h"
#include "_cgo_export.h"

static int failures;
#define EXPECT(cond, ...) do { if (!(cond)) { failures++; printf(__VA_ARGS__); printf("\n"); } } while (0)

/* The thread's error, as the ABI keeps it. */
static int errcode;
static char errmsg[128];
int cavalry_errcode(void) { return errcode; }
const char *cavalry_errmsg(void) { return errmsg; }

/* How often the ABI's claim and its four polls were called, and the count the last was given. */
static int counted_calls;
static size_t counted;

/* The ABI's functions shim.c calls whose answers this harness does not script. */
int64_t cavalry_publication_try_claim(cavalry_publication_t *p, size_t n, cavalry_buffer_claim_t *c) { (void) p; (void) c; counted_calls++; counted = n; return 0; }
int cavalry_buffer_claim_set_reserved_value(cavalry_buffer_claim_t *c, int64_t v) { (void) c; (void) v; return 0; }
int64_t cavalry_buffer_claim_commit(cavalry_buffer_claim_t *c) { (void) c; return 0; }
int64_t cavalry_buffer_claim_abort(cavalry_buffer_claim_t *c) { (void) c; return 0; }
int64_t cavalry_publication_offer(cavalry_publication_t *p, const uint8_t *b, size_t n) { (void) p; (void) b; (void) n; return 0; }
int cavalry_subscription_poll(cavalry_subscription_t *s, cavalry_fragment_handler_t h, void *d, size_t n) { (void) s; (void) h; (void) d; counted_calls++; counted = n; return 0; }
int cavalry_committed_log_poll(cavalry_committed_log_t *l, cavalry_fragment_handler_t h, void *d, size_t n) { (void) l; (void) h; (void) d; counted_calls++; counted = n; return 0; }
int64_t cavalry_committed_log_entry_position(const cavalry_header_t *h) { (void) h; return 0; }
void cavalryGoFragment(uintptr_t s, uint8_t *b, size_t n, cavalry_header_t *h) { (void) s; (void) b; (void) n; (void) h; }
void cavalryGoEntry(uintptr_t s, uint8_t *b, size_t n, cavalry_header_t *h, int64_t p) { (void) s; (void) b; (void) n; (void) h; (void) p; }

/* A session: its offer answers what the test set, with the thread's error; its poll hands
 * over two replies, of terms 5 and 6. */
static int64_t offer_answer;
int64_t cavalry_cluster_session_offer(cavalry_cluster_session_t *s, const uint8_t *b, size_t n) {
  (void) s; (void) b; (void) n;
  if (offer_answer == CAVALRY_PUBLICATION_ERROR) { errcode = CAVALRY_ERR_TOO_LONG; snprintf(errmsg, sizeof errmsg, "too long"); }
  return offer_answer;
}
static bool values_refused;
static int reply_at;
int cavalry_cluster_reply_values(const cavalry_header_t *header, cavalry_cluster_reply_values_t *values) {
  (void) header;
  if (values_refused) return -1;
  values->leadership_term_id = 5 + reply_at;
  values->timestamp = 1700000000000 + reply_at;
  return 0;
}
static int session_poll_answer;
int cavalry_cluster_session_poll(cavalry_cluster_session_t *s, cavalry_fragment_handler_t handler, void *clientd, size_t n) {
  (void) s; counted_calls++; counted = n;
  if (session_poll_answer < 0) { errcode = CAVALRY_ERR_POLLING; snprintf(errmsg, sizeof errmsg, "polling"); return -1; }
  for (reply_at = 0; reply_at < 2; reply_at++) handler(clientd, (const uint8_t *) "body", 4, NULL);
  return 2;
}
static int replies_seen;
static uintptr_t reply_slot;
static int64_t reply_terms[2], reply_times[2];
void cavalryGoReply(uintptr_t slot, uint8_t *buffer, size_t length, int64_t term, int64_t timestamp) {
  (void) buffer; (void) length;
  reply_slot = slot;
  if (replies_seen < 2) { reply_terms[replies_seen] = term; reply_times[replies_seen] = timestamp; }
  replies_seen++;
}

/* A service: its reply answers what the test set; its poll hands over up to three entries,
 * at positions 100, 200 and 300, and its action is the ABI's. */
static int reply_answer;
int cavalry_cluster_service_reply(cavalry_cluster_service_t *s, int64_t id, const uint8_t *b, size_t n) {
  (void) s; (void) id; (void) b; (void) n;
  if (reply_answer == CAVALRY_CLUSTER_REPLY_TOO_LONG) { errcode = CAVALRY_ERR_TOO_LONG; snprintf(errmsg, sizeof errmsg, "too long"); }
  if (reply_answer < 0) { errcode = CAVALRY_ERR_CLUSTER_NO_ENTRY; snprintf(errmsg, sizeof errmsg, "no entry"); }
  return reply_answer;
}
/* A service's timers (ADR 0157): what the ABI answers, and the arguments it was given. */
static int timer_answer;
static int64_t timer_id, timer_deadline;
int cavalry_cluster_service_schedule_timer(cavalry_cluster_service_t *s, int64_t id, int64_t deadline) {
  (void) s; timer_id = id; timer_deadline = deadline;
  if (timer_answer < 0) { errcode = CAVALRY_ERR_CLUSTER_NO_ENTRY; snprintf(errmsg, sizeof errmsg, "no entry"); }
  return timer_answer;
}
int cavalry_cluster_service_cancel_timer(cavalry_cluster_service_t *s, int64_t id) {
  (void) s; timer_id = id; timer_deadline = 0;
  if (timer_answer < 0) { errcode = CAVALRY_ERR_CLUSTER_NO_ENTRY; snprintf(errmsg, sizeof errmsg, "no entry"); }
  return timer_answer;
}
static int entry_at;
int cavalry_cluster_entry_values(const cavalry_header_t *header, cavalry_cluster_entry_values_t *values) {
  (void) header;
  if (values_refused) { errcode = CAVALRY_ERR_WRONG_HEADER; snprintf(errmsg, sizeof errmsg, "wrong header"); return -1; }
  memset(values, 0, sizeof *values);
  values->position = 100 * (entry_at + 1);
  values->leadership_term_id = 5;
  values->timestamp = 1700000000000;
  values->session_id = 7;
  values->type = CAVALRY_CLUSTER_ENTRY_SESSION_CLOSE;
  values->leader_member_id = -1;
  values->timed_out = true;
  values->correlation_id = 77;
  return 0;
}
static int32_t actions[8], action;
static int nactions;
static cavalry_cluster_service_t *action_service;
int cavalry_cluster_service_action(cavalry_cluster_service_t *service, int32_t value) {
  action_service = service;
  if (nactions < 8) actions[nactions++] = value;
  if (value != CAVALRY_ACTION_ABORT && value != CAVALRY_ACTION_BREAK && value != CAVALRY_ACTION_CONTINUE) {
    errcode = CAVALRY_ERR_CLUSTER_ACTION;
    snprintf(errmsg, sizeof errmsg, "%d is no action", (int) value);
    return -1;
  }
  action = value;
  return 0;
}
static cavalry_t *poll_client;
int cavalry_cluster_service_poll(cavalry_cluster_service_t *s, cavalry_t *client, cavalry_fragment_handler_t handler,
                                 void *clientd, size_t n) {
  (void) s; counted_calls++; counted = n;
  poll_client = client;
  int taken = 0;
  for (entry_at = 0; entry_at < 3; entry_at++) {
    action = CAVALRY_ACTION_CONTINUE;
    handler(clientd, (const uint8_t *) "body", 4, NULL);
    if (action == CAVALRY_ACTION_ABORT) break;
    taken++;
    if (action == CAVALRY_ACTION_BREAK) break;
  }
  return taken;
}
static int32_t answers[3];
static int entries_seen;
static uintptr_t entry_slot;
static int64_t entry_values[3][5];
static int32_t entry_small[3][3];
int32_t cavalryGoClusterEntry(uintptr_t slot, uint8_t *buffer, size_t length, int64_t position, int64_t term,
                              int64_t timestamp, int64_t session_id, int32_t type, int32_t leader_member_id,
                              int32_t timed_out, int64_t correlation_id) {
  (void) buffer; (void) length;
  entry_slot = slot;
  int at = entries_seen < 3 ? entries_seen : 2;
  entry_values[at][0] = position; entry_values[at][1] = term; entry_values[at][2] = timestamp; entry_values[at][3] = session_id;
  entry_values[at][4] = correlation_id;
  entry_small[at][0] = type; entry_small[at][1] = leader_member_id; entry_small[at][2] = timed_out;
  return answers[entries_seen++ < 3 ? at : 2];
}

/* One poll of a service whose Go side answers a, b and c for the entries it is handed:
 * the count, the entries the Go side saw, the action calls, and whether the shim says an
 * entry was aborted for the ABI's own reason, with the function whose error it kept. */
static void service(const char *what, int32_t a, int32_t b, int32_t c, int count, int seen, const int32_t *calls,
                    int ncalls, int aborted, const char *kept) {
  cavalry_go_error_t error;
  memset(&error, 0, sizeof error);
  answers[0] = a; answers[1] = b; answers[2] = c;
  entries_seen = 0; nactions = 0; errcode = 0; action_service = NULL; poll_client = NULL;
  int flag = -1;
  int got = cavalry_go_cluster_service_poll((cavalry_cluster_service_t *) &answers, (cavalry_t *) &actions, 41, 16, &flag,
                                            &error);
  EXPECT(got == count && entries_seen == seen, "%s: the poll returned %d after %d entries, not %d after %d", what, got,
         entries_seen, count, seen);
  bool same = nactions == ncalls;
  for (int i = 0; same && i < ncalls; i++) same = actions[i] == calls[i];
  EXPECT(same, "%s: %d action call(s), the first %d and the last %d; expected %d", what, nactions,
         nactions ? (int) actions[0] : 0, nactions ? (int) actions[nactions - 1] : 0, ncalls);
  EXPECT(flag == aborted, "%s: the shim wrote aborted %d, not %d", what, flag, aborted);
  EXPECT(strcmp(error.function, kept) == 0 && (kept[0] == '\0') == (error.code == 0),
         "%s: the shim kept the error of \"%s\", code %d; expected \"%s\"", what, error.function, (int) error.code, kept);
  if (seen > 0) EXPECT(entry_slot == 41, "%s: the Go side was handed slot %lu, not the poll's 41", what, (unsigned long) entry_slot);
  if (nactions > 0) EXPECT(action_service == (cavalry_cluster_service_t *) &answers, "%s: the action went to another service", what);
  EXPECT(poll_client == (cavalry_t *) &actions, "%s: the poll was not given the client", what);
}

/* A count the shim is given, by each of the five functions that take one from the caller
 * (ADR 0164): one below zero is refused here, with the client's own code, the ABI function
 * it would have called and a message that says the value, and the ABI is not called; one
 * from zero is passed to the ABI as it is. */
static int64_t count_through(int which, int64_t given, cavalry_go_error_t *kept) {
  int aborted = 7;
  switch (which) {
    case 0: return cavalry_go_try_claim(NULL, given, NULL, kept);
    case 1: return cavalry_go_poll(NULL, 1, given, kept);
    case 2: return cavalry_go_committed_log_poll(NULL, 1, given, kept);
    case 3: return cavalry_go_cluster_session_poll(NULL, 1, given, kept);
    default: {
      int64_t answer = cavalry_go_cluster_service_poll(NULL, NULL, 1, given, &aborted, kept);
      EXPECT(given >= 0 || aborted == 0, "a service's poll that was refused left aborted at %d for a count of %lld",
             aborted, (long long) given);
      return answer;
    }
  }
}

static void counts(void) {
  static const char *const functions[] = { "cavalry_publication_try_claim", "cavalry_subscription_poll",
    "cavalry_committed_log_poll", "cavalry_cluster_session_poll", "cavalry_cluster_service_poll" };
  static const int64_t below[] = { -1, -2147483648LL, INT64_MIN };
  static const int64_t from_zero[] = { 0, 5, 2147483647LL, INT64_MAX };
  char expected[512];
  for (int which = 0; which < 5; which++) {
    const char *parameter = which == 0 ? "length" : "fragmentLimit";
    for (size_t i = 0; i < sizeof below / sizeof below[0]; i++) {
      cavalry_go_error_t kept = { 0, "", "" };
      counted_calls = 0;
      int64_t answer = count_through(which, below[i], &kept);
      snprintf(expected, sizeof expected, "%s: an int from 0 expected, a count or a length, and %lld was given; the ABI "
               "would be passed another count, near 2 ** 64, and was not called. Pass a count that is not below zero. "
               "See clients/go/README.md#what-it-must-never-do", parameter, (long long) below[i]);
      EXPECT(answer == (which == 0 ? CAVALRY_PUBLICATION_ERROR : -1) && counted_calls == 0 &&
             kept.code == CAVALRY_GO_ERR_NEGATIVE && strcmp(kept.function, functions[which]) == 0 &&
             strcmp(kept.message, expected) == 0,
             "%s with %lld: answered %lld after %d ABI calls, kept %d %s: %s", functions[which], (long long) below[i],
             (long long) answer, counted_calls, kept.code, kept.function, kept.message);
    }
    for (size_t i = 0; i < sizeof from_zero / sizeof from_zero[0]; i++) {
      cavalry_go_error_t kept = { 0, "", "" };
      counted_calls = 0; counted = 77; session_poll_answer = 0;
      count_through(which, from_zero[i], &kept);
      EXPECT(counted_calls == 1 && counted == (size_t) from_zero[i] && kept.code != CAVALRY_GO_ERR_NEGATIVE,
             "%s with %lld: %d ABI calls with a count of %zu, kept %d", functions[which], (long long) from_zero[i],
             counted_calls, counted, kept.code);
    }
  }
  EXPECT(CAVALRY_GO_ERR_NEGATIVE < 0, "the client's own code is one the ABI could give");
  replies_seen = 0; /* the session's polls above handed replies over: the rounds below count their own */
}

int main(void) {
  counts();
  const int32_t go_on = CAVALRY_ACTION_CONTINUE, stop = CAVALRY_ACTION_BREAK, leave = CAVALRY_ACTION_ABORT;
  const int32_t stops[] = { stop }, leaves[] = { leave }, refused[] = { 3, leave };
  /* CONTINUE makes no call; BREAK and ABORT are passed on, and an ABORT the Go side chose,
   * its handler's own or its answer for a handler that panicked, is no failure of the
   * shim's; 3 is passed, refused, kept as the ABI's error, and the entry aborted. */
  service("three entries taken", go_on, go_on, go_on, 3, 3, NULL, 0, 0, "");
  service("a break at the second entry", go_on, stop, go_on, 2, 2, stops, 1, 0, "");
  service("an abort at the first entry", leave, go_on, go_on, 0, 1, leaves, 1, 0, "");
  service("a value that is no action at the second entry", go_on, 3, go_on, 1, 2, refused, 2, 1,
          "cavalry_cluster_service_action");
  EXPECT(entry_values[1][0] == 200 && entry_values[1][1] == 5 && entry_values[1][2] == 1700000000000 &&
         entry_values[1][3] == 7 && entry_small[1][0] == CAVALRY_CLUSTER_ENTRY_SESSION_CLOSE && entry_small[1][1] == -1 &&
         entry_small[1][2] == 1 && entry_values[1][4] == 77,
         "the second entry's eight values did not reach the Go side as the ABI gave them");
  /* An entry whose values the ABI does not give is aborted unseen, with the ABI's error. */
  values_refused = true;
  service("an entry whose values the ABI refused", go_on, go_on, go_on, 0, 0, leaves, 1, 1, "cavalry_cluster_entry_values");
  values_refused = false;

  /* The session: each reply's two values reach the Go side, and a poll, an offer and a
   * reply that failed keep the thread's error. */
  cavalry_go_error_t error;
  memset(&error, 0, sizeof error);
  int got = cavalry_go_cluster_session_poll(NULL, 42, 16, &error);
  EXPECT(got == 2 && replies_seen == 2 && reply_slot == 42 && reply_terms[0] == 5 && reply_terms[1] == 6 &&
         reply_times[0] == 1700000000000 && reply_times[1] == 1700000000001 && error.code == 0,
         "a session's poll returned %d after %d replies, of terms %lld and %lld", got, replies_seen,
         (long long) reply_terms[0], (long long) reply_terms[1]);
  session_poll_answer = -1;
  got = cavalry_go_cluster_session_poll(NULL, 42, 16, &error);
  EXPECT(got == -1 && error.code == CAVALRY_ERR_POLLING && strcmp(error.function, "cavalry_cluster_session_poll") == 0,
         "a session's poll that failed kept the error of \"%s\", code %d", error.function, (int) error.code);
  memset(&error, 0, sizeof error);
  offer_answer = 64;
  EXPECT(cavalry_go_cluster_session_offer(NULL, NULL, 0, &error) == 64 && error.code == 0, "an offer that was taken kept an error");
  offer_answer = CAVALRY_PUBLICATION_ERROR;
  EXPECT(cavalry_go_cluster_session_offer(NULL, NULL, 0, &error) == CAVALRY_PUBLICATION_ERROR &&
         error.code == CAVALRY_ERR_TOO_LONG && strcmp(error.function, "cavalry_cluster_session_offer") == 0,
         "an offer that failed kept the error of \"%s\", code %d", error.function, (int) error.code);
  memset(&error, 0, sizeof error);
  reply_answer = CAVALRY_CLUSTER_REPLY_SENT;
  EXPECT(cavalry_go_cluster_service_reply(NULL, 7, NULL, 0, &error) == CAVALRY_CLUSTER_REPLY_SENT && error.code == 0,
         "a reply that was sent kept an error");
  reply_answer = CAVALRY_CLUSTER_REPLY_TOO_LONG;
  EXPECT(cavalry_go_cluster_service_reply(NULL, 7, NULL, 0, &error) == CAVALRY_CLUSTER_REPLY_TOO_LONG &&
         error.code == CAVALRY_ERR_TOO_LONG, "a reply too long kept code %d", (int) error.code);
  reply_answer = -1;
  EXPECT(cavalry_go_cluster_service_reply(NULL, 7, NULL, 0, &error) == -1 && error.code == CAVALRY_ERR_CLUSTER_NO_ENTRY,
         "a reply from outside the handler kept code %d", (int) error.code);
  /* The timers' shims pass the id and the deadline on as they are, the least and the
   * greatest int64 among them, return what the ABI answered, and keep the error of a
   * call that it refused, and of no other. */
  memset(&error, 0, sizeof error);
  timer_answer = CAVALRY_CLUSTER_TIMER_SCHEDULED;
  EXPECT(cavalry_go_cluster_service_schedule_timer(NULL, INT64_MIN, INT64_MAX, &error) == CAVALRY_CLUSTER_TIMER_SCHEDULED &&
         error.code == 0 && timer_id == INT64_MIN && timer_deadline == INT64_MAX,
         "a schedule that was taken kept code %d or passed another id or deadline on", (int) error.code);
  timer_answer = CAVALRY_CLUSTER_TIMER_REFUSED;
  EXPECT(cavalry_go_cluster_service_schedule_timer(NULL, 7, 8, &error) == CAVALRY_CLUSTER_TIMER_REFUSED && error.code == 0 &&
         timer_id == 7 && timer_deadline == 8, "a schedule refused at the bound kept code %d", (int) error.code);
  timer_answer = 0;
  EXPECT(cavalry_go_cluster_service_cancel_timer(NULL, INT64_MAX, &error) == 0 && error.code == 0 && timer_id == INT64_MAX,
         "a cancel kept code %d or passed another id on", (int) error.code);
  timer_answer = -1;
  EXPECT(cavalry_go_cluster_service_schedule_timer(NULL, 7, 8, &error) == -1 && error.code == CAVALRY_ERR_CLUSTER_NO_ENTRY &&
         strcmp(error.function, "cavalry_cluster_service_schedule_timer") == 0,
         "a schedule from outside the handler kept the error of \"%s\", code %d", error.function, (int) error.code);
  memset(&error, 0, sizeof error);
  EXPECT(cavalry_go_cluster_service_cancel_timer(NULL, 7, &error) == -1 && error.code == CAVALRY_ERR_CLUSTER_NO_ENTRY &&
         strcmp(error.function, "cavalry_cluster_service_cancel_timer") == 0,
         "a cancel from outside the handler kept the error of \"%s\", code %d", error.function, (int) error.code);
  printf("%d failure(s)\n", failures);
  return failures != 0;
}
"""


class GoPackage(unittest.TestCase):
    """The Go module, `clients/go` (clients/go/README.md; ADR 0046, card 207)."""

    FILES = ["cavalry.go", "cavalry.h", "cavalry_test.go", "go.mod", "library_darwin_arm64.h",
             "library_linux_amd64.h", "link_checkout.go", "link_darwin_arm64.go", "link_linux_amd64.go",
             "link_other.go", "shim.c", "shim.h", "trampoline.go"]

    @classmethod
    def setUpClass(cls):
        with open(gen.HEADER, encoding="utf-8") as f:
            cls.text = f.read()
        cls.header = gen.parse(cls.text)

    def committed(self, name):
        with open(os.path.join(gen.ROOT, "clients", "go", name), encoding="utf-8") as f:
            return f.read()

    def test_the_module_names_no_path_outside_itself(self):
        # Go fetches the module's directory alone (ADR 0193): the header is its own copy,
        # and only the checkout's link file names target/release.
        files = gen_go.write_go(self.header)
        self.assertEqual(files["cavalry.h"], self.text)
        for name, text in files.items():
            if name != "link_checkout.go":
                self.assertNotIn("../..", text, name)
        self.assertIn("${SRCDIR}/../../target/release/libcavalry_ffi.a", files["link_checkout.go"])
        self.assertTrue(files["link_checkout.go"].startswith("//go:build cavalry_checkout\n"))

    def test_each_platform_links_its_library_through_its_guard(self):
        files = gen_go.write_go(self.header)
        for platform, constraint, system in (("linux_amd64", "linux && !android && amd64", "-lpthread -ldl -lm"),
                                             ("darwin_arm64", "darwin && !ios && arm64",
                                              "-framework CoreFoundation -framework Security")):
            link = files[f"link_{platform}.go"]
            self.assertTrue(link.startswith(f"//go:build !cavalry_checkout && {constraint}\n"), link[:80])
            # The library first, then the system libraries it needs, on the next line:
            # GNU ld with --as-needed drops a shared library no object before it needs.
            self.assertIn(f"#cgo LDFLAGS: ${{SRCDIR}}/lib/{platform}/libcavalry_ffi.a\n#cgo LDFLAGS: {system}\n",
                          link)
            self.assertIn(f'#include "library_{platform}.h"', link)
            guard = files[f"library_{platform}.h"]
            self.assertIn("#error", guard)
            self.assertIn(f"holds no Cavalry library for {platform.replace('_', '/')}", guard)
            self.assertIn("-tags cavalry_checkout", guard)
            self.assertIn("clients/go/README.md#the-module", guard)
        other = files["link_other.go"]
        self.assertTrue(other.startswith("//go:build !cavalry_checkout && !(linux && !android && amd64) && "
                                         "!(darwin && !ios && arm64)\n"), other[:120])
        self.assertIn("#error", other)
        self.assertIn("clients/go/README.md#the-module", other)

    def test_the_link_files_alone_name_the_system_libraries_after_the_library(self):
        """go/build collects a package's `#cgo LDFLAGS` file by file in name order, and
        cavalry.go sorts before link_*.go: a system library named there came before the
        library on the link line, and GNU ld with --as-needed, Ubuntu's default, left out
        libdl, whose `dlsym` the library calls before glibc 2.34 (work item 486's review)."""
        files = gen_go.write_go(self.header)
        for name, text in files.items():
            if not name.startswith("link_"):
                self.assertNotIn("LDFLAGS", text, name)
        self.assertNotIn("LDFLAGS", files["link_other.go"])
        self.assertIn("#cgo LDFLAGS: ${SRCDIR}/../../target/release/libcavalry_ffi.a\n"
                      "#cgo linux LDFLAGS: -lpthread -ldl -lm\n"
                      "#cgo darwin LDFLAGS: -framework CoreFoundation -framework Security\n",
                      files["link_checkout.go"])
        self.assertEqual(gen_go.SYSTEM_LIBRARIES, {"linux": "-lpthread -ldl -lm",
                                                   "darwin": "-framework CoreFoundation -framework Security"})

    def test_go_collects_the_library_before_the_system_libraries_when_go_is_on_the_path(self):
        """The link line's order as Go itself collects it from the committed module, for
        each platform a release holds a library for, with and without the checkout's
        tag. `go list` reads the files and runs no compiler. Without `go`, the check is
        CI's."""
        if shutil.which("go") is None:
            print("generate-test: no go on the path; the link line's order is checked in CI")
            return
        for goos, goarch, system in (("linux", "amd64", "-ldl"), ("darwin", "arm64", "CoreFoundation")):
            for tags, library in (("", f"/lib/{goos}_{goarch}/libcavalry_ffi.a"),
                                  ("-tags=cavalry_checkout", "/target/release/libcavalry_ffi.a")):
                env = dict(os.environ, GOOS=goos, GOARCH=goarch, CGO_ENABLED="1", GOFLAGS=tags, GOWORK="off",
                           GOTOOLCHAIN="local")
                listed = subprocess.run(["go", "list", "-json=CgoLDFLAGS", "."],
                                        cwd=os.path.join(gen.ROOT, "clients", "go"), env=env, capture_output=True,
                                        text=True)
                self.assertEqual(listed.returncode, 0, listed.stderr)
                flags = json.loads(listed.stdout).get("CgoLDFLAGS", [])
                where = f"{goos}/{goarch} {tags or 'with no tag'}: {flags}"
                at = [i for i, flag in enumerate(flags) if flag.endswith("libcavalry_ffi.a")]
                self.assertEqual(len(at), 1, where)
                self.assertTrue(flags[at[0]].endswith(library), where)
                self.assertIn(system, flags, where)
                self.assertLess(at[0], flags.index(system), where)
                self.assertLess(at[0], min(i for i, flag in enumerate(flags) if flag.startswith(("-l", "-framework"))),
                                where)

    def test_the_committed_module_is_what_the_header_gives(self):
        files = gen_go.write_go(self.header)
        self.assertEqual(sorted(files), self.FILES)
        for name, content in files.items():
            self.assertEqual(self.committed(name), content, name)
        self.assertIs(gen.WRITERS["go"], gen_go.write_go)
        self.assertEqual(gen.LANGUAGES["go"], "go")

    def test_a_header_change_changes_the_constants(self):
        changed = gen.parse(self.text.replace("#define CAVALRY_MAX_IMAGES 256", "#define CAVALRY_MAX_IMAGES 512"))
        code = gen_go.write_go(changed)["cavalry.go"]
        self.assertRegex(code, r"MaxImages\s+= 512\s+// CAVALRY_MAX_IMAGES")
        self.assertNotEqual(code, self.committed("cavalry.go"))

    def test_a_publications_close_zeroes_the_claim_struct_before_the_abis_close(self):
        """As the Python package's close does: `p.claim` zeroed beside `p.Claim = nil` and
        before the ABI's close, so Commit, Abort or SetReservedValue after the close hands
        the ABI no freed handle (spec/c-abi.md, "Which claim a struct names")."""
        code = gen_go.write_go(self.header)["cavalry.go"]
        close = code.split("func (p *Publication) Close() error {\n", 1)[1].split("\n}\n", 1)[0]
        zeroed = close.index("p.claim = C.cavalry_buffer_claim_t{}")
        self.assertLess(close.index("p.Claim = nil"), zeroed)
        self.assertLess(zeroed, close.index("C.cavalry_publication_close(p.handle)"))

    def test_the_committed_log_reads_both_reports_and_closes_a_log_it_cannot_return(self):
        """The Go committed log (ADR 0070): `FailedAt` and `WithdrawnAt` each answer the
        position the ABI wrote and true when it answered true, and 0 and false when it
        answered false; and the open closes a log whose constants cannot be read, or that
        the table has no slot for, before it returns the error."""
        code = gen_go.write_go(self.header)["cavalry.go"]
        for report, abi in (("FailedAt", "cavalry_committed_log_failed_at"),
                            ("WithdrawnAt", "cavalry_committed_log_withdrawn_at")):
            body = code.split(f"func (l *CommittedLog) {report}() (int64, bool) {{\n", 1)[1].split("\n}\n", 1)[0]
            self.assertEqual(body, "\tvar position C.int64_t\n"
                                   f"\tif !bool(C.{abi}(l.handle, &position)) {{\n"
                                   "\t\treturn 0, false\n"
                                   "\t}\n"
                                   "\treturn int64(position), true")
        # The third report, the lasting read of the image's fault (ADR 0080).
        faulted = code.split("func (l *CommittedLog) Faulted() (code int32, sessionID int32, position int64, "
                             "faulted bool) {\n", 1)[1].split("\n}\n", 1)[0]
        self.assertEqual(faulted, "\tvar f C.cavalry_fault_t\n"
                                  "\tif !bool(C.cavalry_committed_log_faulted(l.handle, &f)) {\n"
                                  "\t\treturn 0, 0, 0, false\n"
                                  "\t}\n"
                                  "\treturn int32(f.code), int32(f.session_id), int64(f.position), true")
        opened = code.split("func (c *Client) CommittedLog(position int64) (*CommittedLog, error) {\n", 1)[1]
        opened = opened.split("\n}\n", 1)[0]
        constants = opened.index('check("cavalry_committed_log_constants", C.cavalry_committed_log_constants(handle, &k))')
        table = opened.index("if err := register(state); err != nil {")
        closes = [at for at in range(len(opened)) if opened.startswith("C.cavalry_committed_log_close(handle, c.handle)", at)]
        self.assertEqual(len(closes), 2)
        self.assertLess(constants, closes[0])
        self.assertLess(closes[0], table)
        self.assertLess(table, closes[1])

    def test_every_define_is_a_constant_under_its_go_name(self):
        code = gen_go.write_go(self.header)["cavalry.go"]
        for name, _ in self.header.defines:
            if name != "CAVALRY_H":
                self.assertRegex(code, r"\t" + gen_go.go_name(name) + r"\s+= \S.*// " + name + r"\n")
        self.assertEqual(gen_go.go_name("CAVALRY_ABI_VERSION"), "ABIVersion")
        self.assertEqual(gen_go.go_name("CAVALRY_ERR_NOT_UTF8"), "ErrNotUTF8")
        self.assertEqual(gen_go.go_name("CAVALRY_PUBLICATION_BACK_PRESSURED"), "PublicationBackPressured")
        self.assertEqual(gen_go.go_value("INT64_MAX"), "math.MaxInt64")

    def test_no_error_code_of_the_abi_is_below_zero(self):
        """`spec/c-abi.md`, "Error codes", promises that no code of the ABI is below zero,
        so that a client can give a failure of its own a code the ABI never gives (ADR
        0164): the Go client's is -1. The header's codes are held to it here, and the
        ABI's own page says it."""
        codes = {name: int(value) for name, value in self.header.defines if name.startswith("CAVALRY_ERR_")}
        self.assertGreaterEqual(len(codes), 40)
        self.assertEqual(sorted(name for name, code in codes.items() if code < 0), [])
        self.assertEqual(codes["CAVALRY_ERR_NONE"], 0)
        with open(os.path.join(gen.ROOT, "spec", "c-abi.md"), encoding="utf-8") as f:
            self.assertIn("No code is below zero, in this version or a later one.", f.read().replace("\n", " "))
        self.assertIn("#define CAVALRY_GO_ERR_NEGATIVE (-1)\n", gen_go.write_go(self.header)["shim.h"])

    def test_the_images_are_a_refusal_where_the_abi_refuses_them(self):
        """Work item 468. The ABI refuses a subscription's image count, and its image at an
        index, from inside a handler of the subscription's own poll, with the code for a
        call during a poll, and after the subscription's own close, when the client hands
        it a null handle. It answers -1 for the count and no image for the index, which is
        also its answer for an index past the count, and a success clears no error.
        `Images` gave that -1 to `make` as a capacity and panicked, and `ImageAt` returned no
        image and no error.
        Now the list and the image at an index are each the refusal the client gives for
        a call the ABI refused: the ABI's `*Error` for the count's function, read on
        the OS thread the count was asked on, with no slice and no image. The image at an
        index asks the count when the ABI hands back no image, and the count's refusal
        is the answer. The count itself still returns -1."""
        code = gen_go.write_go(self.header)["cavalry.go"]
        body = code.split("func (s *Subscription) Images() ([]*Image, error) {\n", 1)[1].split("\n}\n", 1)[0]
        self.assertTrue(body.startswith("\truntime.LockOSThread()\n"
                                        "\tdefer runtime.UnlockOSThread()\n"
                                        "\tcount := int(C.cavalry_subscription_image_count(s.handle))\n"
                                        "\tif count < 0 {\n"
                                        "\t\treturn nil, lastError(\"cavalry_subscription_image_count\")\n"
                                        "\t}\n"
                                        "\timages := make([]*Image, 0, count)\n"), body)
        self.assertEqual(code.count("make([]*Image, 0, "), 1)
        at = code.split("func (s *Subscription) ImageAt(index int) (*Image, error) {\n", 1)[1].split("\n}\n", 1)[0]
        self.assertLess(at.index("\truntime.LockOSThread()\n"), at.index("C.cavalry_subscription_image_at_index("))
        refusal = ("\tif ptr == nil {\n"
                   "\t\t// The ABI answers a refusal and an index past the count alike, with no image, and a\n"
                   "\t\t// success clears no error: the count is asked, and its refusal is the answer.\n"
                   "\t\tif C.cavalry_subscription_image_count(s.handle) < 0 {\n"
                   "\t\t\treturn nil, lastError(\"cavalry_subscription_image_count\")\n"
                   "\t\t}\n"
                   "\t\treturn nil, nil\n"
                   "\t}\n")
        self.assertIn(refusal, at)
        self.assertEqual(at.count("return nil, nil"), 1)
        self.assertIn("func (s *Subscription) ImageCount() int { return int(C.cavalry_subscription_image_count(s.handle)) }\n",
                      code)

    def test_a_count_below_zero_is_refused_in_the_shim_before_the_abi_is_called(self):
        """Work item 465 (ADR 0164). The ABI takes a count as a size_t, and a Go int below
        zero converted for it is a count near 2 ** 64. The claim's length and each poll's
        fragment limit cross to shim.c as an int64, with no conversion in Go, and the
        shim refuses one below zero before the ABI's call, with the client's own code and
        a message that names the parameter as Go names it and the README's section;
        `ImageAt` refuses in Go. No per-message function of the package converts a count
        to a size_t but for the length of bytes it was given. The compiled shim is driven
        with each count in
        `test_a_cluster_services_trampoline_passes_the_action_on_and_aborts_what_the_abi_refuses`."""
        files = gen_go.write_go(self.header)
        code, shim, header = files["cavalry.go"], files["shim.c"], files["shim.h"]
        # What Go converts to a size_t itself: the length of bytes it was given, and the
        # image's index after its own refusal, below.
        self.assertEqual(re.findall(r"C\.size_t\((\w+)", code), ["len", "index", "len", "len", "len"])
        self.assertEqual(code.count("C.int64_t(length), &p.claim"), 1)
        self.assertEqual(code.count("C.int64_t(fragmentLimit)"), 8)  # each of the four polls calls its shim in two places
        self.assertIn("#define CAVALRY_GO_ERR_NEGATIVE (-1)\n", header)
        self.assertIn("const ErrNegative int32 = C.CAVALRY_GO_ERR_NEGATIVE\n", code)
        for function, parameter, answer, call in (
                ("cavalry_go_try_claim", "length", "CAVALRY_PUBLICATION_ERROR", "cavalry_publication_try_claim(publication, (size_t) length, claim)"),
                ("cavalry_go_poll", "fragment_limit", "-1", "cavalry_subscription_poll(subscription, cavalry_go_trampoline, (void *) index, (size_t) fragment_limit)"),
                ("cavalry_go_committed_log_poll", "fragment_limit", "-1", "cavalry_committed_log_poll(log, cavalry_go_entry_trampoline, (void *) index, (size_t) fragment_limit)"),
                ("cavalry_go_cluster_session_poll", "fragment_limit", "-1", "cavalry_cluster_session_poll(session, cavalry_go_reply_trampoline, (void *) index, (size_t) fragment_limit)"),
                ("cavalry_go_cluster_service_poll", "fragment_limit", "-1", "cavalry_cluster_service_poll(service, client, cavalry_go_service_trampoline, &poll,")):
            body = shim.split(f"{function}(", 1)[1].split("\n}\n", 1)[0]
            self.assertIn(f"int64_t {parameter}", body.split(") {", 1)[0], function)
            refusal = body.index(f"  if ({parameter} < 0) {{\n")
            self.assertIn(f"    return {answer};\n  }}\n", body[refusal:], function)
            self.assertLess(refusal, body.index(call), function)
            self.assertEqual(body.count("cavalry_go_refuse(error, "), 1, function)
        self.assertEqual(shim.count("cavalry_go_refuse("), 6)  # its definition and the five refusals
        self.assertIn('See clients/go/README.md#what-it-must-never-do", parameter, (long long) given);', shim)
        image = code.split("func (s *Subscription) ImageAt(index int) (*Image, error) {", 1)[1].split("\n}\n", 1)[0]
        self.assertLess(image.index("\tif index < 0 {\n\t\treturn nil, &Error{Fn: \"cavalry_subscription_image_at_index\", "
                                    "Code: ErrNegative, "), image.index("C.cavalry_subscription_image_at_index("))
        self.assertIn('"clients/go/README.md#what-it-must-never-do", index)}', image)
        with open(os.path.join(gen.ROOT, "clients", "go", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertIn("what-it-must-never-do", slugs)

    def test_the_shim_installs_the_exported_trampoline_around_the_one_poll(self):
        files = gen_go.write_go(self.header)
        self.assertIn("cavalryGoFragment((uintptr_t) clientd, (uint8_t *) buffer, length, (cavalry_header_t *) header);",
                      files["shim.c"])
        self.assertIn("cavalry_subscription_poll(subscription, cavalry_go_trampoline, (void *) index, (size_t) fragment_limit)",
                      files["shim.c"])
        self.assertEqual(files["shim.c"].count("cavalry_subscription_poll("), 1)
        self.assertIn("//export cavalryGoFragment\n", files["trampoline.go"])
        self.assertIn("C.cavalry_go_poll(s.handle, C.uintptr_t(s.slot), C.int64_t(fragmentLimit), &s.err)", files["cavalry.go"])
        self.assertNotIn("C.cavalry_subscription_poll(", files["cavalry.go"])

    def test_a_committed_logs_trampoline_reads_the_position_in_c(self):
        """A committed log's poll installs a trampoline of its own, which reads the entry's
        position from the header and hands it to `cavalryGoEntry` in the one call back, as
        the Node addon's does: the Go side makes no cgo call for it, which it made once
        for each entry before (clients/go/README.md, "The call-back, by construction")."""
        files = gen_go.write_go(self.header)
        shim = files["shim.c"]
        entry = shim.split("static void cavalry_go_entry_trampoline(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("cavalryGoEntry((uintptr_t) clientd, (uint8_t *) buffer, length, (cavalry_header_t *) header,\n"
                      "                 cavalry_committed_log_entry_position(header));", entry)
        self.assertIn("cavalry_committed_log_poll(log, cavalry_go_entry_trampoline, (void *) index, (size_t) fragment_limit)", shim)
        self.assertEqual(shim.count("cavalry_committed_log_poll("), 1)
        self.assertEqual(shim.count("cavalry_committed_log_entry_position("), 1)
        trampoline = files["trampoline.go"]
        self.assertIn("//export cavalryGoEntry\n", trampoline)
        entered = trampoline.split("func cavalryGoEntry(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("position C.int64_t) {", entered)
        self.assertIn("s.deliverEntry(body, int64(position))", entered)
        self.assertNotRegex(entered, r"C\.cavalry_\w+\(")   # no call back into C: types alone
        code = files["cavalry.go"]
        self.assertNotIn("C.cavalry_committed_log_entry_position(", code)
        delivered = code.split("func (s *Subscription) deliverEntry(body []byte, position int64) {\n", 1)[1].split("\n}\n", 1)[0]
        # No guard for a nil handler or a slot of the other kind: that call panics, the
        # one deferred call recovers and counts it, and the poll reports it.
        self.assertEqual(delivered, "\tdefer s.recovered()\n\ts.entry(body, &s.header, position)")
        fragment = code.split("func (s *Subscription) deliver(body []byte) {\n", 1)[1].split("\n}\n", 1)[0]
        self.assertEqual(fragment, "\tdefer s.recovered()\n\ts.handler(body, &s.header)")
        recovered = code.split("func (s *Subscription) recovered() {\n", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("if r := recover(); r != nil {", recovered)
        self.assertIn("s.raised++", recovered)
        self.assertIn("log.raised != 1 || log.first == nil || subscription.raised != 1", files["cavalry_test.go"])
        for call in ("cavalryGoEntry(0, nil, 0, nil, 96)", "cavalryGoEntry(maxSubscriptions+1, nil, 0, nil, 96)",
                     "cavalryGoFragment(1, nil, 0, nil)"):
            self.assertIn(call, files["cavalry_test.go"])
        for name in ("Subscription.deliverEntry", "cavalryGoEntry"):
            self.assertIn(name, gen_go.PER_MESSAGE_GO)

    def test_each_per_message_call_keeps_its_error_in_the_c_call_that_failed(self):
        """The ABI's error is the calling thread's and Go may run a goroutine's next cgo
        call on another thread (clients/go/README.md, "The thread's error"), so the Go code
        reaches each per-message function through a function of shim.c that copies the
        thread's error into the handle when the call failed, and reads no error itself."""
        files = gen_go.write_go(self.header)
        shim, code = files["shim.c"], files["cavalry.go"]
        calls = {"cavalry_go_try_claim": ("cavalry_publication_try_claim", "position == CAVALRY_PUBLICATION_ERROR"),
                 "cavalry_go_offer": ("cavalry_publication_offer", "position == CAVALRY_PUBLICATION_ERROR"),
                 "cavalry_go_commit": ("cavalry_buffer_claim_commit", "position < 0"),
                 "cavalry_go_abort": ("cavalry_buffer_claim_abort", "position < 0"),
                 "cavalry_go_set_reserved_value": ("cavalry_buffer_claim_set_reserved_value", "result != 0"),
                 "cavalry_go_poll": ("cavalry_subscription_poll", "count < 0")}
        for shim_call, (abi, failed) in calls.items():
            body = shim.split(f" {shim_call}(", 1)[1].split("\n}\n", 1)[0]
            self.assertEqual(body.count(f"{abi}("), 1, shim_call)
            self.assertIn(f"if ({failed}) {{\n    cavalry_go_keep(error, \"{abi}\");\n  }}", body)
            self.assertIn(f"C.{shim_call}(", code)
            self.assertNotIn(f"C.{abi}(", code)
            self.assertIn(f"{shim_call}(", files["shim.h"])
        self.assertIn("error->code = (int32_t) cavalry_errcode();", shim)
        self.assertIn("cavalry_go_copy(error->message, sizeof error->message, cavalry_errmsg());", shim)
        self.assertIn("char message[512];", files["shim.h"])
        for method in ("Publication.TryClaim", "Publication.Offer", "Publication.Commit", "Publication.Abort",
                       "Publication.SetReservedValue", "Subscription.Poll"):
            receiver, name = method.split(".")
            body = code.split(f") {name}(", 1)[1].split("\n}\n", 1)[0]
            self.assertNotIn("cavalry_errcode", body, method)
            self.assertNotIn("Errcode", body, method)
            self.assertIn(f"&{receiver[0].lower()}.err)", body, method)
        # A cluster session's offer and poll, and a cluster service's reply and poll, in the
        # same way (ADR 0124): the session and the service keep the error in their state.
        cluster = {"cavalry_go_cluster_session_offer": ("cavalry_cluster_session_offer",
                                                        "position == CAVALRY_PUBLICATION_ERROR"),
                   "cavalry_go_cluster_session_poll": ("cavalry_cluster_session_poll", "count < 0"),
                   "cavalry_go_cluster_service_reply": ("cavalry_cluster_service_reply",
                                                        "code < 0 || code == CAVALRY_CLUSTER_REPLY_TOO_LONG"),
                   # A service's timers (ADR 0157): -1 alone is a failure; a refusal at the
                   # bound is an answer.
                   "cavalry_go_cluster_service_schedule_timer": ("cavalry_cluster_service_schedule_timer", "code < 0"),
                   "cavalry_go_cluster_service_cancel_timer": ("cavalry_cluster_service_cancel_timer", "code < 0"),
                   "cavalry_go_cluster_service_poll": ("cavalry_cluster_service_poll", "count < 0")}
        for shim_call, (abi, failed) in cluster.items():
            body = shim.split(f" {shim_call}(", 1)[1].split("\n}\n", 1)[0]
            self.assertEqual(body.count(f"{abi}("), 1, shim_call)
            self.assertIn(f"if ({failed}) {{\n    cavalry_go_keep(error, \"{abi}\");\n  }}", body)
            self.assertIn(f"C.{shim_call}(", code)
            self.assertNotIn(f"C.{abi}(", code)
            self.assertIn(f"{shim_call}(", files["shim.h"])
        for signature, kept in (("func (n *ClusterSession) Offer(", "&n.state.err)"),
                                ("func (n *ClusterSession) Poll(", "&s.err)"),
                                ("func (v *ClusterService) Reply(", "&v.state.err)"),
                                ("func (v *ClusterService) ScheduleTimer(", "&v.state.err)"),
                                ("func (v *ClusterService) CancelTimer(", "&v.state.err)"),
                                ("func (v *ClusterService) Poll(", "&s.err)")):
            body = code.split(signature, 1)[1].split("\n}\n", 1)[0]
            self.assertNotIn("cavalry_errcode", body, signature)
            self.assertNotIn("Errcode", body, signature)
            self.assertIn(kept, body, signature)

    def test_a_cluster_services_trampoline_passes_the_action_on_and_aborts_what_the_abi_refuses(self):
        """Invariant 1, for a cluster service in the Go client (ADR 0124). shim.c is compiled
        with the runner's `cc` against GO_SHIM_HARNESS, a stand-in for the ABI and for the
        Go side. The service's trampoline reads the entry's eight values in C and hands
        them to the Go side, and passes the ABI the action the Go side returned:
        CAVALRY_ACTION_CONTINUE makes no call, CAVALRY_ACTION_BREAK takes the entry and ends
        the poll, and CAVALRY_ACTION_ABORT, the handler's own or the Go side's answer for a
        handler that panicked, leaves it. A value the ABI refuses, and an entry whose
        values the ABI does not give, abort the entry: the shim keeps the ABI's error in
        the call that failed and says so through `aborted`, so that the Go Poll returns a
        *HandlerError and the entry is handed over again. The session's trampoline hands
        each reply's two values on."""
        cc = shutil.which("cc")
        if cc is None:
            self.skipTest("no C compiler on PATH; cgo needs one, and both CI runners have it")
        files = gen_go.write_go(self.header)
        with tempfile.TemporaryDirectory() as tmp:
            for name, content in (("shim.c", files["shim.c"]), ("shim.h", files["shim.h"]),
                                  ("_cgo_export.h", GO_SHIM_EXPORTS), ("harness.c", GO_SHIM_HARNESS)):
                with open(os.path.join(tmp, name), "w", encoding="utf-8") as f:
                    f.write(content)
            binary = os.path.join(tmp, "harness")
            include = os.path.join(gen.ROOT, "crates", "cavalry-ffi", "include")
            built = subprocess.run([cc, "-std=c11", "-Wall", "-Wextra", "-I", include, "-I", tmp,
                                    os.path.join(tmp, "shim.c"), os.path.join(tmp, "harness.c"), "-o", binary],
                                   capture_output=True, text=True)
            self.assertEqual(built.returncode, 0, built.stderr)
            self.assertEqual(built.stderr, "", built.stderr)  # the shim compiles with no warning
            ran = subprocess.run([binary], capture_output=True, text=True)
        self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
        self.assertIn("0 failure(s)", ran.stdout)

    def test_the_cluster_session_and_the_cluster_service_have_the_shape_adr_0124_gives(self):
        """The Go cluster session and cluster service (ADR 0124), read from the generated
        source; the package's own test and the runner's cluster round run them. The client
        makes each from the ABI's handle and gives it a slot of the table, and closes a
        handle it cannot return. Each Poll is one call of the shim's and builds its
        *HandlerError after it alone. The function that calls a service's handler answers
        ActionAbort unless the handler returned, so a panic aborts the entry. Neither
        exported function makes a slice of a body of no bytes, since the ABI's address for
        one is 1, which Go's stack copier ends the process on. A close the ABI refuses
        from inside a handler keeps the handle and the slot."""
        files = gen_go.write_go(self.header)
        code, trampoline, shim = files["cavalry.go"], files["trampoline.go"], files["shim.c"]
        opened = code.split("func (c *Client) ConnectCluster(members string, responseChannel string) "
                            "(*ClusterSession, error) {\n", 1)[1].split("\n}\n", 1)[0]
        constants = opened.index('check("cavalry_cluster_session_constants", C.cavalry_cluster_session_constants(handle, &k))')
        table = opened.index("if err := register(state); err != nil {")
        closes = [at for at in range(len(opened)) if opened.startswith("C.cavalry_cluster_session_close(handle)", at)]
        self.assertEqual(len(closes), 2)
        self.assertLess(constants, closes[0])
        self.assertLess(closes[0], table)
        self.assertLess(table, closes[1])
        self.assertIn('full.Fn = "cavalry_connect_cluster"', opened)
        made = code.split("func (c *Client) ClusterService() (*ClusterService, error) {\n", 1)[1].split("\n}\n", 1)[0]
        self.assertLess(made.index("if err := register(state); err != nil {"),
                        made.index("C.cavalry_cluster_service_close(handle, c.handle)"))
        self.assertIn('full.Fn = "cavalry_cluster_service"', made)
        self.assertIn("service := &ClusterService{handle: handle, client: c, state: state}\n\tstate.owner = service", made)
        session = code.split("func (n *ClusterSession) Poll(", 1)[1].split("\n}\n", 1)[0]
        self.assertEqual(session.count("C.cavalry_go_cluster_session_poll("), 2)  # the nested refusal and the poll itself
        self.assertIn('&HandlerError{Fragments: count, Raised: s.raised, Cause: first, Cluster: "session"}', session)
        service = code.split("func (v *ClusterService) Poll(", 1)[1].split("\n}\n", 1)[0]
        # The nested refusal and the poll itself, each with the client's handle, the slot and
        # where the shim writes that it aborted an entry.
        self.assertEqual(service.count("C.cavalry_go_cluster_service_poll(v.handle, v.client.handle, C.uintptr_t(s.slot),\n"), 2)
        self.assertEqual(service.count("C.int64_t(fragmentLimit), &s.aborted, &s.err))"), 2)
        self.assertIn("if s.raised == 0 && s.aborted == 0 {\n\t\treturn count, nil\n\t}", service)
        self.assertIn("\tif s.raised == 0 {\n", service)
        self.assertIn("\t\tcause = keptError(&s.err)\n", service)
        self.assertIn('&HandlerError{Fragments: count, Raised: 1, Cause: cause, Cluster: "service"}', service)
        delivered = code.split("func (s *Subscription) deliverClusterEntry(body []byte) (action int32) {\n", 1)[1]
        self.assertEqual(delivered.split("\n}\n", 1)[0],
                         "\taction = ActionAbort\n\tdefer s.recovered()\n\treturn s.service(body, &s.entryValues, s.owner)")
        replied = code.split("func (s *Subscription) deliverReply(body []byte) {\n", 1)[1].split("\n}\n", 1)[0]
        self.assertEqual(replied, "\tdefer s.recovered()\n\ts.reply(body, &s.replyValues)")
        for exported, call in (("cavalryGoReply", "s.deliverReply(body)"),
                               ("cavalryGoClusterEntry", "return C.int32_t(s.deliverClusterEntry(body))")):
            self.assertIn(f"//export {exported}\n", trampoline)
            body = trampoline.split(f"func {exported}(", 1)[1].split("\n}\n", 1)[0]
            self.assertIn("\tvar body []byte\n\tif length != 0 {\n\t\tbody = unsafe.Slice((*byte)(unsafe.Pointer(buffer)), "
                          "int(length))\n\t}\n", body)
            self.assertIn(call, body)
            self.assertNotRegex(body, r"C\.cavalry_\w+\(")   # no call back into C: types alone
        entry = trampoline.split("func cavalryGoClusterEntry(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("\tif s == nil {\n\t\treturn ActionAbort\n\t}\n", entry)
        for field, value in (("Position", "int64(position)"), ("LeadershipTermID", "int64(leadershipTermID)"),
                             ("Timestamp", "int64(timestamp)"), ("SessionID", "int64(sessionID)"),
                             ("Type", "int32(entryType)"), ("LeaderMemberID", "int32(leaderMemberID)"),
                             ("TimedOut", "timedOut != 0"), ("CorrelationID", "int64(correlationID)")):
            self.assertIn(f"\te.{field} = {value}\n", entry)
        # Every field of the two structs of the header is a field of the Go struct: a field
        # the header gains is one to hand on.
        structs = {s.name: [f.name for f in s.fields] for s in self.header.structs}
        self.assertEqual(structs["cavalry_cluster_reply_values_t"], ["leadership_term_id", "timestamp"])
        self.assertEqual(structs["cavalry_cluster_entry_values_t"],
                         ["position", "leadership_term_id", "timestamp", "session_id", "type", "leader_member_id",
                          "timed_out", "correlation_id"])
        # The values are read in C, once for each reply and each entry, and nowhere else.
        self.assertEqual(shim.count("cavalry_cluster_reply_values("), 1)
        self.assertEqual(shim.count("cavalry_cluster_entry_values("), 1)
        self.assertNotIn("C.cavalry_cluster_reply_values(", code)
        self.assertNotIn("C.cavalry_cluster_entry_values(", code)
        self.assertNotIn("C.cavalry_cluster_service_action(", code)
        for owner, receiver, close in (("ClusterSession", "n", "C.cavalry_cluster_session_close(n.handle)"),
                                       ("ClusterService", "v", "C.cavalry_cluster_service_close(v.handle, v.client.handle)")):
            body = code.split(f"func ({receiver} *{owner}) Close() error {{\n", 1)[1].split("\n}\n", 1)[0]
            refused = body.index("if err.Code == ErrPolling {\n\t\t\treturn err\n\t\t}")
            self.assertLess(body.index(close), refused)
            self.assertLess(refused, body.index(f"{receiver}.handle = nil\n\t\tunregister({receiver}.state)"))
        test = files["cavalry_test.go"]
        self.assertIn("func TestTheClusterTrampolinesHandTheValuesOnAndAbortAnEntryNoHandlerTook(t *testing.T) {", test)
        for name in ("ClusterSession.Offer", "ClusterSession.Poll", "ClusterService.Poll", "ClusterService.Reply",
                     "ClusterService.ScheduleTimer", "ClusterService.CancelTimer",
                     "Subscription.deliverReply", "Subscription.deliverClusterEntry", "cavalryGoReply",
                     "cavalryGoClusterEntry"):
            self.assertIn(name, gen_go.PER_MESSAGE_GO)
        self.assertEqual(sorted(gen_go.PER_MESSAGE_GO), sorted(lint.RULES["go"]["functions"]))

    def test_a_client_close_the_abi_refuses_keeps_the_client_open(self):
        """A cluster service's poll holds its client, so the ABI refuses the client's close
        from inside the service's handler with ErrPolling and frees nothing (spec/c-abi.md,
        "Calls during a claim or a poll"). Client.Close then returns the *Error and keeps
        the handle, as the closes of a subscription, a committed log, a cluster session and
        a cluster service do, so the Go client never forgets a client the ABI keeps open
        (clients/go/README.md, "What it must never do"). Every other failure still forgets
        the handle, since the ABI's close frees it whatever it returns."""
        code = gen_go.write_go(self.header)["cavalry.go"]
        body = code.split("func (c *Client) Close() error {\n", 1)[1].split("\n}\n", 1)[0]
        close = body.index("if result := C.cavalry_close(c.handle); result != 0 {\n")
        read = body.index('err := lastError("cavalry_close")\n')
        refused = body.index("if err.Code == ErrPolling {\n\t\t\treturn err\n\t\t}\n")
        forgotten = body.index("\t\tc.handle = nil\n\t\treturn err\n\t}\n")
        self.assertLess(close, read)
        self.assertLess(read, refused)
        self.assertLess(refused, forgotten)
        self.assertTrue(body.endswith("\tc.handle = nil\n\treturn nil"), body)
        self.assertEqual(body.count("c.handle = nil"), 2)
        doc = code.split("func (c *Client) Close() error {\n", 1)[0].rsplit("\n\n", 1)[1]
        for said in ("Publication, Subscription, Recording, Replay, CommittedLog, ClusterSession and\n// ClusterService",
                     "Subscription, CommittedLog, ClusterSession or ClusterService keeps its slot",
                     "AddSubscription, CommittedLog, ConnectCluster and ClusterService return",
                     "Close then returns the *Error with ErrPolling and keeps the handle"):
            self.assertIn(said, doc)
        with open(os.path.join(gen.ROOT, "clients", "go", "README.md"), encoding="utf-8") as f:
            readme = f.read()
        self.assertIn("`client.Close()`", readme.split("## Example", 1)[0].split("- Never read a refusal as an answer.", 1)[1])

    def test_the_package_tests_the_table_at_its_bound_and_run_sh_runs_them(self):
        """The subscription table is bounded (CLAUDE.md, invariant 3; gate 3: a test at
        capacity), so the module carries a test that fills it and calls the trampoline with
        slots the table does not hold, and conformance/go/run.sh runs it beside go vet. The
        trampoline takes its slot as an integer, never as a pointer, so the test calls it
        with constants and Go's stack copier never meets a small value in a pointer."""
        files = gen_go.write_go(self.header)
        test = files["cavalry_test.go"]
        self.assertIn("func TestTheTableAtItsBound(t *testing.T) {", test)
        self.assertIn("for len(held) < maxSubscriptions {", test)
        self.assertIn("abi.Code != ErrSubscriptionsFull", test)
        self.assertIn('"see clients/go/README.md#threads"', test)
        for call in ("cavalryGoFragment(0, nil, 0, nil)", "cavalryGoFragment(maxSubscriptions+1, nil, 0, nil)",
                     "cavalryGoFragment(1, nil, 0, nil)"):
            self.assertIn(call, test)
        self.assertNotIn('import "C"', test)
        self.assertIn("func cavalryGoFragment(slot C.uintptr_t, buffer *C.uint8_t,", files["trampoline.go"])
        self.assertNotIn("unsafe.Pointer(clientd)", files["trampoline.go"])
        self.assertIn("see clients/go/README.md#threads", files["cavalry.go"])
        with open(os.path.join(gen.ROOT, "conformance", "go", "run.sh"), encoding="utf-8") as f:
            self.assertIn("(cd clients/go && go vet ./... && go build ./... && go test -count=1 ./...)", f.read())

    def test_every_call_on_the_client_handle_holds_the_clients_mutex(self):
        """Goroutines may share a Client (clients/go/README.md, "Threads"): the ABI runs
        one call on a handle at a time, so each method that reaches the client handle
        begins by taking the client's mutex, and none of the per-message functions does."""
        files = gen_go.write_go(self.header)
        code = files["cavalry.go"]
        module = lint.GoModule([("cavalry.go", code), ("trampoline.go", files["trampoline.go"])])
        methods = [label for label, (_, _, body, _, _) in module.functions.items()
                   if label.startswith("Client.") and "c.handle" in body]
        self.assertEqual(sorted(methods), sorted(
            ["Client.IsClosed", "Client.Closed", "Client.Close", "Client.AddPublication", "Client.AddExclusivePublication",
             "Client.AddSubscription", "Client.StartRecording", "Client.StopRecording", "Client.TruncateRecording",
             "Client.PurgeSegments", "Client.PurgeRecording", "Client.StartReplay", "Client.StopReplay",
             "Client.AddDestination", "Client.RemoveDestination", "Client.CommittedLog", "Client.ConnectCluster",
             "Client.ClusterService"]))
        for label in methods:
            body = module.functions[label][2]
            self.assertTrue(body.startswith("{\n\tc.mu.Lock()\n\tdefer c.mu.Unlock()\n"), label)
        self.assertIn("\tmu       sync.Mutex\n\thandle   *C.cavalry_t\n", code)
        for label in lint.RULES["go"]["functions"]:
            self.assertNotIn(".mu.", module.functions[label][2], label)
        # Five functions outside Client reach the client's handle. The closes of a committed
        # log and of a cluster service, and a service's Snapshot and Restore, which wait for
        # the driver (ADR 0149), take the client's mutex. A cluster service's Poll takes
        # none: it is on every entry's path, and a handler that calls its client must reach
        # the ABI, which refuses the call, where a mutex its own poll held would stop the
        # goroutine for ever (ADR 0124, Alternatives). So that client is one goroutine's
        # from ClusterService to the service's Close (clients/go/README.md, "Threads").
        outside = sorted(label for label, (_, _, body, _, _) in module.functions.items()
                         if not label.startswith("Client.") and re.search(r"\bclient\.handle\b", body))
        self.assertEqual(outside, ["ClusterService.Close", "ClusterService.Poll", "ClusterService.Restore",
                                   "ClusterService.Snapshot", "CommittedLog.Close"])
        for label in ("ClusterService.Close", "ClusterService.Restore", "ClusterService.Snapshot",
                      "CommittedLog.Close"):
            self.assertRegex(module.functions[label][2], r"\t\w\.client\.mu\.Lock\(\)\n\tdefer \w\.client\.mu\.Unlock\(\)\n")
        self.assertIn("ClusterService.Poll", lint.RULES["go"]["functions"])

    def test_every_call_that_reads_the_threads_error_holds_its_os_thread(self):
        """The committed module passes lint.py's thread rule, and each function that reads
        the error through check or lastError begins its ABI work under the lock."""
        code = gen_go.write_go(self.header)["cavalry.go"]
        module = lint.GoModule([("cavalry.go", code)])
        self.assertEqual(lint.go_thread_findings("go", module, ["check", "lastError"]), [])
        readers = [label for label, (_, _, body, _, _) in module.functions.items()
                   if label not in ("check", "lastError") and re.search(r"(?<![\w.])(check|lastError)\(", body)]
        self.assertGreaterEqual(len(readers), 20, readers)
        for name in ("NewClient", "Client.Close", "Client.AddSubscription", "Subscription.Close", "Subscription.Fault",
                     "newPublication", "Replay.Close"):
            self.assertIn(name, readers)

    def test_handler_errors_message_says_what_to_do_and_names_a_heading_of_the_readme(self):
        code = gen_go.write_go(self.header)["cavalry.go"]
        body = code.split("func (e *HandlerError) Error() string {", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("fragment(s) this poll delivered", body)
        self.assertIn("before it stopped on a fault, which Subscription.Fault reads", body)
        self.assertIn("Fix the handler: its first panic's value, %v, is this error's Cause", body)
        self.assertIn("See clients/go/README.md#the-panic", body)
        # A committed log's poll names its own Fault and Err and its entries: the fault of
        # the log's image is reported once, so the message must not send the reader to a
        # subscription's (clients/go/README.md, "The committed log").
        self.assertIn('one, many = "entry", "entries"', body)
        self.assertIn("which this CommittedLog's Fault \" +\n\t\t\t\"reads until its next poll and its Err until its next "
                      "failure, and its Faulted from then on when \" +\n\t\t\t\"the fault is the log's own image's", body)
        log = code.split("func (l *CommittedLog) Poll(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("&HandlerError{Fragments: count, Raised: s.raised, Cause: first, CommittedLog: true}", log)
        subscription = code.split("func (s *Subscription) Poll(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("&HandlerError{Fragments: count, Raised: s.raised, Cause: first}", subscription)
        # A cluster session's poll speaks of replies and names its own Fault; a cluster
        # service's says that the entry was aborted and comes again (ADR 0124).
        self.assertIn('one, many = "reply", "replies"', body)
        self.assertIn("which this ClusterSession's Fault \" +\n\t\t\t\"reads until its next poll and its Err until its "
                      "next failure\"", body)
        self.assertIn('if e.Cluster == "service" {', body)
        self.assertIn("Its entry was aborted: \"+\n\t\t\t\"it is not taken, the poll ended at it, and the next poll "
                      "hands it over again. Fix the handler: what it \"+\n\t\t\t\"did, %v, is this error's Cause;", body)
        with open(os.path.join(gen.ROOT, "clients", "go", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertIn("the-panic", slugs)
        self.assertIn("the-cluster-session", slugs)
        self.assertIn("the-cluster-service", slugs)

    def test_the_generated_go_is_gofmts_and_vets_clean_when_go_is_on_the_path(self):
        """gofmt's layout is the generator's own, so the committed files never need a
        formatter; `go vet` compiles the module's cgo against the header, which needs the
        C compiler and no library, with the checkout's link (`-tags cavalry_checkout`, ADR
        0193): without it the module's guard stops the build, as it must on master. Without `go`, as on a machine that builds no client,
        the check is CI's (`just conformance`)."""
        if shutil.which("go") is None or shutil.which("gofmt") is None:
            print("generate-test: no go on the path; gofmt and vet are checked in CI")
            return
        with tempfile.TemporaryDirectory() as tmp:
            for name, content in gen_go.write_go(self.header).items():
                with open(os.path.join(tmp, name), "w", encoding="utf-8") as f:
                    f.write(content)
            listed = subprocess.run(["gofmt", "-l", tmp], capture_output=True, text=True, check=True).stdout
            self.assertEqual(listed.strip(), "", listed)
        vet = subprocess.run(["go", "vet", "-tags", "cavalry_checkout", "./..."], cwd=os.path.join(gen.ROOT, "clients", "go"), capture_output=True, text=True)
        self.assertEqual(vet.returncode, 0, vet.stderr)

    def test_check_fails_on_a_module_that_differs_and_says_what_to_do(self):
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copytree(os.path.join(gen.ROOT, "clients", "go"), os.path.join(tmp, "clients", "go"))
            os.makedirs(os.path.join(tmp, "crates", "cavalry-ffi", "include"))
            shutil.copy(gen.HEADER, os.path.join(tmp, "crates", "cavalry-ffi", "include", "cavalry.h"))
            root, header = gen.ROOT, gen.HEADER
            gen.ROOT = tmp
            gen.HEADER = os.path.join(tmp, "crates", "cavalry-ffi", "include", "cavalry.h")
            try:
                self.assertEqual(gen.main(["generate.py", "go", "--check"]), 0)
                with open(os.path.join(tmp, "clients", "go", "shim.c"), "a", encoding="utf-8") as f:
                    f.write("/* edited by hand */\n")
                import io
                import contextlib
                err = io.StringIO()
                with contextlib.redirect_stderr(err):
                    self.assertEqual(gen.main(["generate.py", "go", "--check"]), 1)
                self.assertIn("differs from what the header gives in shim.c", err.getvalue())
                self.assertIn("python3 clients/generate.py go", err.getvalue())
            finally:
                gen.ROOT, gen.HEADER = root, header



JVM_BASE = "src/com/appshapes/cavalry/"


class JvmPackage(unittest.TestCase):
    """The JVM package, `clients/jvm` (clients/jvm/README.md; ADR 0046, card 208)."""

    BASE = JVM_BASE
    FILES = sorted(list(JVM_BASE + name for name in (
        "Abi.java", "CavalryException.java", "Client.java", "ClusterEntryValues.java", "ClusterReplyValues.java",
        "ClusterService.java", "ClusterSession.java", "CommittedLog.java", "EntryHandler.java",
        "FragmentHandler.java", "HandlerException.java", "Header.java", "Image.java", "Publication.java",
        "Recording.java", "Replay.java", "ReplyHandler.java", "ServiceHandler.java", "Subscription.java")) + ["pom.xml"])

    @classmethod
    def setUpClass(cls):
        with open(gen.HEADER, encoding="utf-8") as f:
            cls.text = f.read()
        cls.header = gen.parse(cls.text)

    def committed(self, name):
        with open(os.path.join(gen.ROOT, "clients", "jvm", name), encoding="utf-8") as f:
            return f.read()

    def test_the_committed_package_is_what_the_header_gives(self):
        files = gen_jvm.write_jvm(self.header)
        self.assertEqual(sorted(files), self.FILES)
        for name, content in files.items():
            self.assertEqual(self.committed(name), content, name)
        self.assertIs(gen.WRITERS["jvm"], gen_jvm.write_jvm)
        self.assertEqual(gen.LANGUAGES["jvm"], "jvm")

    def test_the_committed_log_reads_both_reports_and_closes_a_log_it_cannot_return(self):
        """The JVM committed log (ADR 0070): `failedAt` and `withdrawnAt` each answer the
        position the ABI wrote when it answered true and an empty `OptionalLong` when it
        answered false; and a log whose upcall stub cannot be made or whose constants
        cannot be read is closed, as the Go client closes one it cannot return, with its
        arena, the constants' error read before the close."""
        log = gen_jvm.write_jvm(self.header)[self.BASE + "CommittedLog.java"]
        for report, answered in (("failedAt", "failed"), ("withdrawnAt", "withdrawn")):
            abi = "cavalry_committed_log_" + ("failed_at" if report == "failedAt" else "withdrawn_at")
            body = log.split(f"    public OptionalLong {report}() {{\n", 1)[1].split("\n    }\n", 1)[0]
            self.assertIn("MemorySegment position = scratch.allocate(JAVA_LONG);", body)
            self.assertIn(f"boolean {answered} = (boolean) Abi.{abi}.invokeExact(handle, position);", body)
            self.assertIn(f"return {answered} ? OptionalLong.of(position.get(JAVA_LONG, 0)) : OptionalLong.empty();", body)
            self.assertIn(f'throw Abi.failed("{abi}", t);', body)
        # The third report, the lasting read of the image's fault (ADR 0080).
        faulted = log.split("    public Optional<Subscription.Fault> faulted() {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertIn("boolean faulted = (boolean) Abi.cavalry_committed_log_faulted.invokeExact(handle, f);", faulted)
        self.assertLess(faulted.index("return Optional.empty();"),
                        faulted.index("return Optional.of(new Subscription.Fault(f.get(JAVA_INT, Abi.cavalry_fault_t_code),"))
        self.assertIn('throw Abi.failed("cavalry_committed_log_faulted", t);', faulted)
        self.assertIn("import java.util.Optional;\n", log)
        opened = log.split("    CommittedLog(MemorySegment handle, Client client) {\n", 1)[1].split("\n    }\n", 1)[0]
        # Three ways out, each closing the log before anything is thrown: the stub's two
        # and the constants', where `Abi.failed` throws an Error on and so comes after.
        self.assertEqual(opened.count("abandon();"), 3)
        self.assertNotIn("arena.close();", opened)
        for thrown in ('throw new CavalryException("cavalry_committed_log", 0, "the upcall stub could not be made: " + e);',
                       "throw e;", 'throw Abi.failed("cavalry_committed_log_constants", t);'):
            at = opened.index(thrown)
            self.assertEqual(opened[:at].rstrip().rsplit("\n", 1)[-1].strip(), "abandon();", thrown)
        self.assertIn("} catch (RuntimeException e) {", opened)
        abandon = log.split("    private void abandon() {\n", 1)[1].split("\n    }\n", 1)[0]
        closed = abandon.index("client.closeCommittedLog(handle);")
        self.assertLess(closed, abandon.index("} finally {"))
        self.assertLess(abandon.index("} finally {"), abandon.index("handle = MemorySegment.NULL;"))
        self.assertLess(abandon.index("handle = MemorySegment.NULL;"), abandon.index("arena.close();"))

    def test_a_header_change_changes_the_constants(self):
        changed = gen.parse(self.text.replace("#define CAVALRY_MAX_IMAGES 256", "#define CAVALRY_MAX_IMAGES 512"))
        code = gen_jvm.write_jvm(changed)[self.BASE + "Abi.java"]
        self.assertIn("    public static final int MAX_IMAGES = 512; // CAVALRY_MAX_IMAGES\n", code)
        self.assertNotEqual(code, self.committed(self.BASE + "Abi.java"))

    def test_every_define_is_a_constant_under_its_java_name(self):
        code = gen_jvm.write_jvm(self.header)[self.BASE + "Abi.java"]
        for name, _ in self.header.defines:
            if name != "CAVALRY_H":
                self.assertRegex(code, r"    public static final \w+ " + gen_jvm.java_name(name) + r" = \S.*; // " + name + r"\n")
        self.assertEqual(gen_jvm.java_name("CAVALRY_ERR_POLLING"), "ERR_POLLING")
        self.assertEqual(gen_jvm.java_name("CAVALRY_ABI_VERSION"), "ABI_VERSION")
        self.assertEqual(gen_jvm.java_constant("INT64_MAX"), ("long", "Long.MAX_VALUE"))
        self.assertEqual(gen_jvm.java_constant("(-1)"), ("int", "-1"))

    def test_the_binding_reads_the_abi_version_before_it_binds_any_other_function(self):
        """The static initializer binds `cavalry_abi_version`, calls it and compares, and
        binds every other function after the comparison (spec/c-abi.md, "Versions and what
        a reader rejects"); a header without the check's names cannot be generated."""
        code = gen_jvm.write_jvm(self.header)[self.BASE + "Abi.java"]
        block = code.split("    static {\n", 1)[1].split("\n    }\n", 1)[0]
        first = block.index("cavalry_abi_version = LINKER.downcallHandle(")
        read = block.index("found = (int) cavalry_abi_version.invokeExact();")
        check = block.index("if (found != ABI_VERSION) {")
        self.assertLess(first, read)
        self.assertLess(read, check)
        others = [m.start() for m in re.finditer(r"\n        cavalry_\w+ = LINKER\.downcallHandle\(", block)]
        self.assertEqual(len(others), len(self.header.functions) - 1)
        self.assertTrue(all(check < at for at in others), "a function bound before the version check")
        self.assertIn("ERR_ABI_VERSION", block)
        self.assertIn(f"{book_root()}reference/c-abi.html#versions-and-what-a-reader-rejects", block)
        without = gen.parse(self.text.replace("#define CAVALRY_ABI_VERSION ", "#define CAVALRY_ABI_VERSION_GONE "))
        with self.assertRaises(SystemExit) as refused:
            gen_jvm.write_jvm(without)
        self.assertIn("CAVALRY_ABI_VERSION", str(refused.exception))

    def test_the_offer_alone_is_critical_and_each_subscription_makes_one_upcall_stub(self):
        files = gen_jvm.write_jvm(self.header)
        abi, subscription = files[self.BASE + "Abi.java"], files[self.BASE + "Subscription.java"]
        self.assertRegex(abi, r'cavalry_publication_offer = LINKER\.downcallHandle\(LOOKUP\.findOrThrow\("cavalry_publication_offer"\), '
                              r'FunctionDescriptor\.of\(JAVA_LONG, ADDRESS, ADDRESS, JAVA_LONG\), Linker\.Option\.critical\(true\)\);')
        # A cluster session's offer and a cluster service's reply are critical too (ADR
        # 0124): each is a publication's offer underneath, copies the bytes and returns at
        # once, calls nothing back and blocks on nothing, and takes a message over a byte[]
        # as a publication's offer does. No other function is.
        for name, descriptor in (("cavalry_cluster_session_offer", "JAVA_LONG, ADDRESS, ADDRESS, JAVA_LONG"),
                                 ("cavalry_cluster_service_reply", "JAVA_INT, ADDRESS, JAVA_LONG, ADDRESS, JAVA_LONG")):
            self.assertIn(f'{name} = LINKER.downcallHandle(LOOKUP.findOrThrow("{name}"), '
                          f"FunctionDescriptor.of({descriptor}), Linker.Option.critical(true));", abi)
        self.assertEqual(gen_jvm.CRITICAL, ("cavalry_publication_offer", "cavalry_cluster_session_offer",
                                            "cavalry_cluster_service_reply"))
        self.assertEqual(abi.count("Linker.Option.critical("), 3)
        # A service's timers (ADR 0157) take longs and no bytes, so they are plain
        # downcalls, and each method is one of them with its arguments as given.
        service = files[self.BASE + "ClusterService.java"]
        for name, descriptor, method, call in (
                ("cavalry_cluster_service_schedule_timer", "JAVA_INT, ADDRESS, JAVA_LONG, JAVA_LONG",
                 "    public int scheduleTimer(long correlationId, long deadline) {\n",
                 "return (int) Abi.cavalry_cluster_service_schedule_timer.invokeExact(handle, correlationId, deadline);"),
                ("cavalry_cluster_service_cancel_timer", "JAVA_INT, ADDRESS, JAVA_LONG",
                 "    public int cancelTimer(long correlationId) {\n",
                 "return (int) Abi.cavalry_cluster_service_cancel_timer.invokeExact(handle, correlationId);")):
            self.assertIn(f'{name} = LINKER.downcallHandle(LOOKUP.findOrThrow("{name}"), '
                          f"FunctionDescriptor.of({descriptor}));", abi)
            body = service.split(method, 1)[1].split("\n    }\n", 1)[0]
            self.assertIn(call, body)
            self.assertEqual(body.count("invokeExact("), 1)
            self.assertIn(f'throw Abi.failed("{name}", t);', body)
            self.assertNotIn("Abi.check(", body)
        self.assertEqual(subscription.count("Abi.LINKER.upcallStub("), 1)
        self.assertIn('findVirtual(Subscription.class, "onFragment"', subscription)
        self.assertIn(".bindTo(this)", subscription)
        self.assertEqual(subscription.count("Abi.cavalry_subscription_poll.invokeExact("), 2)  # the refused nested poll and the poll

    def test_a_jvm_client_close_the_abi_refuses_keeps_the_client_open(self):
        """A cluster service's poll holds its client, so the ABI refuses the client's close
        from inside the service's handler with ERR_POLLING and frees nothing (spec/c-abi.md,
        "Calls during a claim or a poll"). `Client.close()` then throws and keeps the
        handle, as the closes of a subscription, a committed log, a cluster session and a
        cluster service do, so the JVM client never forgets a client the ABI keeps open
        (clients/jvm/README.md, "What it must never do"). Every other failure still
        forgets the handle, since the ABI's close frees it whatever it returns."""
        code = gen_jvm.write_jvm(self.header)[self.BASE + "Client.java"]
        close = code.split("    public synchronized void close() {\n", 1)[1].split("\n    }\n", 1)[0]
        called = close.index("result = (int) Abi.cavalry_close.invokeExact(handle);")
        read = close.index('CavalryException error = Abi.lastError("cavalry_close");')
        refused = close.index("if (error.code() == Abi.ERR_POLLING) {\n                throw error;\n            }\n")
        forgotten = close.index("            handle = MemorySegment.NULL;\n            throw error;\n        }\n")
        self.assertLess(called, read)
        self.assertLess(read, refused)
        self.assertLess(refused, forgotten)
        self.assertTrue(close.endswith("        handle = MemorySegment.NULL;"), close)
        self.assertEqual(close.count("handle = MemorySegment.NULL;"), 2)
        # The handle is the one the ABI is called with: it is not forgotten before the call.
        self.assertNotIn("closing", close)
        doc = code.split("    public synchronized void close() {\n", 1)[0].rsplit("\n\n", 1)[1]
        self.assertIn("It then throws the {@link CavalryException} and keeps the handle", doc)
        with open(os.path.join(gen.ROOT, "clients", "jvm", "README.md"), encoding="utf-8") as f:
            readme = f.read()
        self.assertIn("`client.close()`", readme.split("- Never read a refusal as an answer.", 1)[1].split("- Never hand the ABI", 1)[0])

    def test_a_publications_close_zeroes_the_claim_struct_before_the_abi_frees_its_handle(self):
        """The claim struct's `publication` field names the handle the close frees, and the
        ABI reads that field on a commit, an abort or a reserved value, so `close()` zeroes
        the struct before the ABI's close: a claim's call after it hands the ABI a struct
        that names no publication, which it answers with NO_CLAIM without reading a handle
        (spec/c-abi.md, "Which claim a struct names"). The runner's refusals round makes
        those calls; this check fails without the zeroing every time, where a read of the
        freed handle may still answer NO_CLAIM by luck."""
        code = gen_jvm.write_jvm(self.header)[self.BASE + "Publication.java"]
        close = code.split("    public void close() {\n", 1)[1].split("\n    }\n", 1)[0]
        guard = close.index("if (handle.address() == 0) {")
        zeroed = close.index("claimStruct.fill((byte) 0);")
        freed = close.index("Abi.cavalry_publication_close.invokeExact(")
        self.assertLess(guard, zeroed)
        self.assertLess(zeroed, freed)
        for call in ("cavalry_buffer_claim_commit", "cavalry_buffer_claim_abort", "cavalry_buffer_claim_set_reserved_value"):
            self.assertIn("Abi." + call + ".invokeExact(claimStruct", code)

    def test_a_claims_segment_is_one_slice_of_a_private_segment_over_the_address_space(self):
        """`tryClaim` makes the claim's segment with one `asSlice` of the publication's
        private `EVERYTHING`, at the address the ABI filled in read as a `long`, so one
        object per claim. Reading the address as an `ADDRESS` would make a segment of length
        zero first, and the `reinterpret` over it a second (clients/jvm/README.md, "The view
        over a claimed slice"). The segment over the address space is never handed out, so
        the caller sees the claimed bytes alone."""
        code = gen_jvm.write_jvm(self.header)[self.BASE + "Publication.java"]
        self.assertIn("    private static final MemorySegment EVERYTHING = MemorySegment.NULL.reinterpret(Long.MAX_VALUE);\n", code)
        self.assertEqual(code.count("EVERYTHING"), 3)  # the field, the Javadoc of tryClaim, and its one slice
        body = code.split("    public long tryClaim(int length) {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertIn("claim = EVERYTHING.asSlice(claimStruct.get(JAVA_LONG, Abi.cavalry_buffer_claim_t_data),\n"
                      "                    claimStruct.get(JAVA_LONG, Abi.cavalry_buffer_claim_t_length));", body)
        self.assertNotIn("ADDRESS", body)
        self.assertNotIn("reinterpret", body)
        self.assertRegex(gen_jvm.write_jvm(self.header)[self.BASE + "Abi.java"],
                         r"static final long cavalry_buffer_claim_t_length = 8;")  # the 8-byte pointer before it

    def test_handler_exceptions_message_says_what_to_do_and_names_a_heading_of_the_readme(self):
        files = gen_jvm.write_jvm(self.header)
        code = files[self.BASE + "HandlerException.java"]
        self.assertIn("    private HandlerException(int fragments, int raised, Throwable cause, boolean committedLog, "
                      "String cluster) {\n"
                      "        super(describe(fragments, raised, cause, committedLog, cluster), cause);\n", code)
        self.assertIn("    public HandlerException(int fragments, int raised, Throwable cause, boolean committedLog) {\n"
                      "        this(fragments, raised, cause, committedLog, null);\n", code)
        self.assertIn("    public HandlerException(int fragments, int raised, Throwable cause, String cluster) {\n"
                      "        this(fragments, raised, cause, false, cluster);\n", code)
        body = code.split("private static String describe(int fragments, int raised, Throwable cause, boolean committedLog, "
                          "String cluster) {", 1)[1].split("\n    }\n", 1)[0]
        self.assertIn("fragment(s) this poll delivered", body)
        self.assertIn("before it stopped on a fault, which Subscription.fault() reads", body)
        self.assertIn("Fix the handler: its first throwable, ", body)
        self.assertIn("See clients/jvm/README.md#the-exception", body)
        # A committed log's poll names its own fault() and its entries: the fault of the
        # log's image is reported once, so the message must not send the reader to a
        # subscription's (clients/jvm/README.md, "The committed log").
        self.assertIn('String one = session ? "reply" : committedLog ? "entry" : "fragment";', body)
        self.assertIn("which this CommittedLog's fault() reads\"\n                    + \" until its next poll, and its "
                      "faulted() from then on when the fault is the log's own image's\"", body)
        self.assertIn("throw new HandlerException(count, raised, cause, true);", files[self.BASE + "CommittedLog.java"])
        self.assertIn("throw new HandlerException(count, raised, cause);", files[self.BASE + "Subscription.java"])
        # A cluster session's poll speaks of replies and names its own fault(); a cluster
        # service's says that the entry was aborted and comes again (ADR 0124).
        self.assertIn("which this ClusterSession's fault()\"\n                    + \" reads until its next poll\"", body)
        self.assertIn('delivered = "the " + fragments + " " + (fragments == 1 ? one : many) + " this poll handed over";', body)
        self.assertIn('if ("service".equals(cluster)) {', body)
        self.assertIn("Its entry was aborted: it is\"\n                + \" not taken, the poll ended at it, and the next "
                      "poll hands it over again. Fix the handler: what it\"", body)
        self.assertIn("which this ClusterService's fault() reads until its next poll", body)
        self.assertIn('throw new HandlerException(count, raised, cause, "session");', files[self.BASE + "ClusterSession.java"])
        self.assertIn('throw new HandlerException(count, 1, cause, "service");', files[self.BASE + "ClusterService.java"])
        with open(os.path.join(gen.ROOT, "clients", "jvm", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertIn("the-exception", slugs)
        self.assertIn("the-cluster-session", slugs)
        self.assertIn("the-cluster-service", slugs)

    def test_the_cluster_session_and_the_cluster_service_have_the_shape_adr_0124_gives(self):
        """The JVM cluster session and cluster service (ADR 0124), read from the generated
        source; the runner's cluster round runs them. The client makes each from the ABI's
        handle, and a handle no object will hold is closed, with its arena, before anything
        is thrown. Each poll is two calls of its downcall, the refused nested poll and the
        poll, and throws its HandlerException after them alone. Each upcall reads its values
        in a helper with a try of its own, into the one struct its object keeps, and calls
        the handler inside a catch that holds no invokeExact. A service's upcall begins with
        the action ACTION_ABORT, so a handler that threw has its entry aborted; passes the
        ABI what the handler returned unless it is ACTION_CONTINUE; and for a value the ABI
        refuses keeps the thread's code and message, where the call failed, and aborts. The
        service's poll reads the client's handle through the accessor that takes no lock,
        and its close goes through the client's lock. A close the ABI refuses from inside
        a handler keeps the handle and the stub."""
        files = gen_jvm.write_jvm(self.header)
        client = files[self.BASE + "Client.java"]
        self.assertIn("    public synchronized ClusterSession connectCluster(String members, String responseChannel) {\n", client)
        self.assertIn("            return new ClusterSession(out.get(ADDRESS, 0));\n", client)
        self.assertIn("    public synchronized ClusterService clusterService() {\n", client)
        self.assertIn("            return new ClusterService(out.get(ADDRESS, 0), this);\n", client)
        self.assertIn("    MemorySegment handle() {\n        return handle;\n    }\n", client)
        self.assertIn("    synchronized int closeClusterService(MemorySegment service) {\n", client)
        session = files[self.BASE + "ClusterSession.java"]
        opened = session.split("    ClusterSession(MemorySegment handle) {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertEqual(opened.count("abandon();"), 3)
        self.assertNotIn("arena.close();", opened)
        for thrown in ('throw new CavalryException("cavalry_connect_cluster", 0, "the upcall stub could not be made: " + e);',
                       "throw e;", 'throw Abi.failed("cavalry_cluster_session_constants", t);'):
            at = opened.index(thrown)
            self.assertEqual(opened[:at].rstrip().rsplit("\n", 1)[-1].strip(), "abandon();", thrown)
        abandon = session.split("    private void abandon() {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertLess(abandon.index("Abi.cavalry_cluster_session_close.invokeExact(handle);"), abandon.index("} finally {"))
        self.assertLess(abandon.index("handle = MemorySegment.NULL;"), abandon.index("arena.close();"))
        self.assertEqual(session.count("Abi.LINKER.upcallStub("), 1)
        self.assertIn('findVirtual(ClusterSession.class, "onReply"', session)
        self.assertEqual(session.count("Abi.cavalry_cluster_session_poll.invokeExact("), 2)
        self.assertEqual(session.count("Abi.cavalry_cluster_reply_values.invokeExact(frame, values)"), 1)
        upcall = session.split("    void onReply(MemorySegment clientd, MemorySegment buffer, long length, MemorySegment frame) {\n",
                               1)[1].split("\n    }\n", 1)[0]
        self.assertIn("            handler.onReply(body, read(frame) == 0 ? reply : null);\n", upcall)
        self.assertNotIn("invokeExact", upcall)
        service = files[self.BASE + "ClusterService.java"]
        made = service.split("    ClusterService(MemorySegment handle, Client client) {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertEqual(made.count("abandon();"), 2)
        abandon = service.split("    private void abandon() {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertLess(abandon.index("client.closeClusterService(handle);"), abandon.index("} finally {"))
        self.assertEqual(service.count("Abi.LINKER.upcallStub("), 1)
        self.assertIn('findVirtual(ClusterService.class, "onClusterEntry"', service)
        self.assertEqual(service.count("Abi.cavalry_cluster_service_poll.invokeExact(handle, client.handle(), stub, "
                                       "MemorySegment.NULL,"), 2)
        self.assertEqual(service.count("Abi.cavalry_cluster_entry_values.invokeExact(frame, values)"), 1)
        self.assertEqual(service.count("Abi.cavalry_cluster_service_action.invokeExact(handle, action)"), 1)
        upcall = service.split("    void onClusterEntry(MemorySegment clientd, MemorySegment buffer, long length, "
                               "MemorySegment frame) {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertNotIn("invokeExact", upcall)
        began = upcall.index("        int action = Abi.ACTION_ABORT;\n")
        called = upcall.index("            action = handler.onClusterEntry(body, read(frame) == 0 ? entry : null, this);\n")
        passed = upcall.index("        if (action != Abi.ACTION_CONTINUE && act(action) != 0) {\n")
        self.assertLess(began, called)
        self.assertLess(called, passed)
        kept = upcall[passed:]
        self.assertLess(kept.index("refused = true;"), kept.index("refusedCode = Abi.errcode();"))
        self.assertLess(kept.index("refusedMessage = Abi.errmsg();"), kept.index("act(Abi.ACTION_ABORT);"))
        poll = service.split("    public int poll(ServiceHandler handler, int fragmentLimit) {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertIn("        if (raised == 0 && !refused) {\n            return count;\n        }\n", poll)
        self.assertIn('            cause = new CavalryException("cavalry_cluster_service_action", refusedCode, refusedMessage);\n',
                      poll)
        self.assertNotIn("synchronized", service.replace("closeClusterService", ""))
        for owner, close in ((session, "result = (int) Abi.cavalry_cluster_session_close.invokeExact(handle);"),
                             (service, "int result = client.closeClusterService(handle);")):
            body = owner.split("    public void close() {\n", 1)[1].split("\n    }\n", 1)[0]
            refused = body.index("if (error.code() == Abi.ERR_POLLING) {\n                throw error;\n            }")
            self.assertLess(body.index(close), refused)
            self.assertLess(refused, body.index("handle = MemorySegment.NULL;\n            stub = MemorySegment.NULL;\n"
                                                "            arena.close();"))
        # Every field of the two structs of the header has its getter, at the offset the
        # binding gives: a field the header gains is a getter to add.
        structs = {s.name: [f.name for f in s.fields] for s in self.header.structs}
        for cls, struct, getters in (
                ("ClusterReplyValues", "cavalry_cluster_reply_values_t",
                 (("long", "leadershipTermId", "JAVA_LONG"), ("long", "timestamp", "JAVA_LONG"))),
                ("ClusterEntryValues", "cavalry_cluster_entry_values_t",
                 (("long", "position", "JAVA_LONG"), ("long", "leadershipTermId", "JAVA_LONG"),
                  ("long", "timestamp", "JAVA_LONG"), ("long", "sessionId", "JAVA_LONG"), ("int", "type", "JAVA_INT"),
                  ("int", "leaderMemberId", "JAVA_INT"), ("boolean", "timedOut", "JAVA_BOOLEAN"),
                  ("long", "correlationId", "JAVA_LONG")))):
            code = files[self.BASE + cls + ".java"]
            self.assertEqual(len(getters), len(structs[struct]), struct)
            for (java, getter, layout), field in zip(getters, structs[struct]):
                self.assertIn(f"    public {java} {getter}() {{\n        return values.get({layout}, Abi.{struct}_{field});\n"
                              "    }\n", code)
        self.assertIn("    void onReply(MemorySegment body, ClusterReplyValues reply);\n", files[self.BASE + "ReplyHandler.java"])
        self.assertIn("    int onClusterEntry(MemorySegment body, ClusterEntryValues entry, ClusterService service);\n",
                      files[self.BASE + "ServiceHandler.java"])
        self.assertEqual(sorted(gen_jvm.PER_MESSAGE_JVM), sorted(lint.RULES["jvm"]["functions"]))
        self.assertEqual(sorted(os.path.basename(name) for name in lint.RULES["jvm"]["files"]),
                         sorted(os.path.basename(name) for name in files if name.endswith(".java")))

    def test_the_images_are_a_refusal_where_the_abi_refuses_them(self):
        """Work item 468. The ABI refuses a subscription's image count, and its image at an
        index, from inside a handler of the subscription's own poll, with the code for a
        call during a poll, and after the subscription's own close, when the client hands
        it a null handle. It answers -1 for the count and no image for the index, which is
        also its answer for an index past the count, and a success clears no error.
        `images()` gave that -1 to `ArrayList` as a capacity, which threw
        IllegalArgumentException, and `imageAt` returned null.
        Now the list and the image at an index are each the refusal the client gives for
        a call the ABI refused: `CavalryException` for the count's function. The image at an
        index asks the count when the ABI hands back no image, and the count's refusal
        is the answer. The count itself still returns -1."""
        source = gen_jvm.write_jvm(self.header)[self.BASE + "Subscription.java"]
        body = source.split("    public List<Image> images() {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertTrue(body.startswith("        int count = imageCount();\n"
                                        "        if (count < 0) {\n"
                                        "            throw Abi.lastError(\"cavalry_subscription_image_count\");\n"
                                        "        }\n"
                                        "        List<Image> images = new ArrayList<>(count);\n"), body)
        self.assertEqual(source.count("new ArrayList<>("), 1)
        at = source.split("    public Image imageAt(int index) {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertTrue(at.endswith("        if (pointer.address() != 0) {\n"
                                    "            return new Image(pointer, this);\n"
                                    "        }\n"
                                    "        if (imageCount() < 0) {\n"
                                    "            throw Abi.lastError(\"cavalry_subscription_image_count\");\n"
                                    "        }\n"
                                    "        return null;"), at)
        count = source.split("    public int imageCount() {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertIn("            return (int) Abi.cavalry_subscription_image_count.invokeExact(handle);\n", count)
        self.assertNotIn("Math.", count)

    def test_a_count_below_zero_is_refused_before_the_abi_is_called(self):
        """Work item 465 (ADR 0164). The ABI takes a count as a size_t, and a Java int
        below zero cast for it is a count near 2 ** 64. The claim, each of the four polls
        and the image at an index test their int in line, as the method's first statement
        and before its `try`, and call `Abi.negative` for one below zero, which throws
        IllegalArgumentException with the parameter's name as the method names it, the
        range, the value, what to pass and the README's section. No other cast of a name
        to a `long` for the ABI is in the package. The conformance runner makes three of
        the refusals through the built library."""
        files = gen_jvm.write_jvm(self.header)
        source = lambda name: files[f"src/com/appshapes/cavalry/{name}.java"]  # noqa: E731
        abi = source("Abi")
        reader = abi.split("    static void negative(String name, int value) {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertEqual(reader, '        throw new IllegalArgumentException(name + ": an int from 0 to " + Integer.MAX_VALUE + '
                         '" expected, a count or a "\n            + "length, and " + value + " was given; the ABI would be passed '
                         'another count, near 2 ** 64. Pass a count "\n            + "that is not below zero. See '
                         'clients/jvm/README.md#what-it-must-never-do");')
        calls = 0
        for name, signature, parameter in (
                ("Publication", "    public long tryClaim(int length) {\n", "length"),
                ("Subscription", "    public int poll(FragmentHandler handler, int fragmentLimit) {\n", "fragmentLimit"),
                ("CommittedLog", "    public int poll(EntryHandler handler, int fragmentLimit) {\n", "fragmentLimit"),
                ("ClusterSession", "    public int poll(ReplyHandler handler, int fragmentLimit) {\n", "fragmentLimit"),
                ("ClusterService", "    public int poll(ServiceHandler handler, int fragmentLimit) {\n", "fragmentLimit"),
                ("Subscription", "    public Image imageAt(int index) {\n", "index")):
            body = source(name).split(signature, 1)[1].split("\n    }\n", 1)[0]
            self.assertTrue(body.startswith(f'        if ({parameter} < 0) {{\n            Abi.negative("{parameter}", {parameter});\n'
                                            f'        }}\n'), (name, signature))
            self.assertEqual(body.count("Abi.negative("), 1, (name, signature))
            self.assertIn(f"(long) {parameter}", body, (name, signature))
            calls += 1
        casts = sorted(m for name in files if name.endswith(".java") for m in re.findall(r"\(long\) (\w+)[,)]", files[name]))
        self.assertEqual(casts, ["fragmentLimit"] * 8 + ["index", "length"])
        self.assertEqual(sum(files[name].count("Abi.negative(") for name in files if name.endswith(".java")), calls)
        with open(os.path.join(gen.ROOT, "clients", "jvm", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertIn("what-it-must-never-do", slugs)

    def test_the_generated_java_compiles_with_every_lint_an_error_when_javac_25_is_on_the_path(self):
        """The README builds the client with `javac --release 25` and run.sh adds
        `-Xlint:all -Werror`, so the generated files carry no warning; without a javac of
        Java 25 or later on the path, as on a machine that builds no client, the check is
        CI's (`just conformance`)."""
        javac = shutil.which("javac")
        version = subprocess.run([javac, "-version"], capture_output=True, text=True) if javac else None
        found = re.search(r"javac (\d+)", (version.stdout + version.stderr) if version else "")
        if version is None or version.returncode != 0 or found is None or int(found.group(1)) < 25:
            print("generate-test: no javac of Java 25 or later on the path; the compile is checked in CI")
            return
        with tempfile.TemporaryDirectory() as tmp:
            paths = []
            for name, content in gen_jvm.write_jvm(self.header).items():
                path = os.path.join(tmp, name)
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path, "w", encoding="utf-8") as f:
                    f.write(content)
                if name.endswith(".java"):
                    paths.append(path)
            compiled = subprocess.run([javac, "--release", "25", "-Xlint:all", "-Werror", "-d", os.path.join(tmp, "classes")]
                                      + paths, capture_output=True, text=True)
            self.assertEqual(compiled.returncode, 0, compiled.stderr)

    def test_check_fails_on_a_package_that_differs_and_says_what_to_do(self):
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copytree(os.path.join(gen.ROOT, "clients", "jvm"), os.path.join(tmp, "clients", "jvm"),
                            ignore=shutil.ignore_patterns("build"))
            os.makedirs(os.path.join(tmp, "crates", "cavalry-ffi", "include"))
            shutil.copy(gen.HEADER, os.path.join(tmp, "crates", "cavalry-ffi", "include", "cavalry.h"))
            root, header = gen.ROOT, gen.HEADER
            gen.ROOT = tmp
            gen.HEADER = os.path.join(tmp, "crates", "cavalry-ffi", "include", "cavalry.h")
            try:
                self.assertEqual(gen.main(["generate.py", "jvm", "--check"]), 0)
                with open(os.path.join(tmp, "clients", "jvm", self.BASE + "Header.java"), "a", encoding="utf-8") as f:
                    f.write("// edited by hand\n")
                import io
                import contextlib
                err = io.StringIO()
                with contextlib.redirect_stderr(err):
                    self.assertEqual(gen.main(["generate.py", "jvm", "--check"]), 1)
                self.assertIn("differs from what the header gives in " + self.BASE + "Header.java", err.getvalue())
                self.assertIn("python3 clients/generate.py jvm", err.getvalue())
            finally:
                gen.ROOT, gen.HEADER = root, header



class DotnetPackage(unittest.TestCase):
    """The .NET package, `clients/dotnet` (clients/dotnet/README.md; ADR 0046, card 209)."""

    FILES = sorted(["Cavalry.csproj", "Abi.cs", "CavalryException.cs", "Client.cs", "ClusterEntryValues.cs",
                    "ClusterReplyValues.cs", "ClusterService.cs", "ClusterSession.cs", "CommittedLog.cs",
                    "FragmentHandler.cs", "HandlerException.cs", "Header.cs", "Image.cs", "Publication.cs", "Recording.cs",
                    "Replay.cs", "Subscription.cs"])

    @classmethod
    def setUpClass(cls):
        with open(gen.HEADER, encoding="utf-8") as f:
            cls.text = f.read()
        cls.header = gen.parse(cls.text)

    def committed(self, name):
        with open(os.path.join(gen.ROOT, "clients", "dotnet", name), encoding="utf-8") as f:
            return f.read()

    def test_the_committed_package_is_what_the_header_gives(self):
        files = gen_dotnet.write_dotnet(self.header)
        self.assertEqual(sorted(files), self.FILES)
        for name, content in files.items():
            self.assertEqual(self.committed(name), content, name)
        self.assertIs(gen.WRITERS["dotnet"], gen_dotnet.write_dotnet)
        self.assertEqual(gen.LANGUAGES["dotnet"], "dotnet")

    def test_the_committed_log_reads_both_reports_and_closes_a_log_it_cannot_return(self):
        """The .NET committed log (ADR 0070): `FailedAt` and `WithdrawnAt` each answer the
        position the ABI wrote when it answered true and null when it answered false; and
        a log whose constants cannot be read is closed, as the Go client closes one it
        cannot return, before its `GCHandle` is freed and the exception goes on."""
        log = gen_dotnet.write_dotnet(self.header)["CommittedLog.cs"]
        for report, abi in (("FailedAt", "cavalry_committed_log_failed_at"),
                            ("WithdrawnAt", "cavalry_committed_log_withdrawn_at")):
            body = log.split(f"    public long? {report}()\n    {{\n", 1)[1].split("\n    }\n", 1)[0]
            self.assertEqual(body.strip(), f"return Abi.{abi}(handle, out long position) ? position : null;")
        # The third report, the lasting read of the image's fault (ADR 0080).
        faulted = log.split("    public Subscription.Fault? Faulted()\n    {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertLess(faulted.index("if (!Abi.cavalry_committed_log_faulted(handle, ref f))"),
                        faulted.index("return null;"))
        self.assertIn("return new Subscription.Fault(f.code, f.session_id, f.position);", faulted)
        opened = log.split("    internal CommittedLog(nint handle, Client client)\n    {\n", 1)[1].split("\n    }\n", 1)[0]
        caught = opened.split("        catch\n        {\n", 1)[1].split("\n        }\n", 1)[0]
        closed = caught.index("client.CloseCommittedLog(handle);")
        self.assertLess(opened.index('Abi.Check("cavalry_committed_log_constants"'), opened.index("        catch\n"))
        # The close is in a try of its own, so the GCHandle is freed and the constructor's
        # exception goes on whatever the close does.
        self.assertLess(caught.index("            try\n"), closed)
        self.assertLess(closed, caught.index("            catch\n"))
        self.assertLess(caught.index("            catch\n"), caught.index("self.Free();"))
        self.assertLess(caught.index("self.Free();"), caught.index("throw;"))

    def test_a_header_change_changes_the_constants(self):
        changed = gen.parse(self.text.replace("#define CAVALRY_MAX_IMAGES 256", "#define CAVALRY_MAX_IMAGES 512"))
        code = gen_dotnet.write_dotnet(changed)["Abi.cs"]
        self.assertIn("    public const int MAX_IMAGES = 512; // CAVALRY_MAX_IMAGES\n", code)
        self.assertNotEqual(code, self.committed("Abi.cs"))

    def test_every_define_is_a_constant_under_its_name(self):
        code = gen_dotnet.write_dotnet(self.header)["Abi.cs"]
        for name, _ in self.header.defines:
            if name != "CAVALRY_H":
                self.assertRegex(code, r"    public const \w+ " + gen_dotnet.cs_name(name) + r" = \S.*; // " + name + r"\n")
        self.assertEqual(gen_dotnet.cs_name("CAVALRY_ERR_POLLING"), "ERR_POLLING")
        self.assertEqual(gen_dotnet.cs_constant("INT64_MAX"), ("long", "long.MaxValue"))
        self.assertEqual(gen_dotnet.cs_constant("(-1)"), ("int", "-1"))

    def test_the_binding_reads_the_abi_version_before_any_other_function(self):
        """The static constructor resolves the library's path, installs the resolver and checks
        the version, in that order, before any other function can run (spec/c-abi.md,
        "Versions and what a reader rejects"); a header without the check's names cannot be
        generated."""
        code = gen_dotnet.write_dotnet(self.header)["Abi.cs"]
        block = code.split("    static Abi()\n    {\n", 1)[1].split("\n    }\n", 1)[0]
        found = block.index("LibraryPath = FindLibrary();")
        resolver = block.index("NativeLibrary.SetDllImportResolver(")
        check = block.index("CheckAbiVersion(ABI_VERSION);")
        self.assertLess(found, resolver)
        self.assertLess(resolver, check)
        self.assertIn("ERR_ABI_VERSION", code)
        self.assertIn(f"{book_root()}reference/c-abi.html#versions-and-what-a-reader-rejects", code)
        without = gen.parse(self.text.replace("#define CAVALRY_ABI_VERSION ", "#define CAVALRY_ABI_VERSION_GONE "))
        with self.assertRaises(SystemExit) as refused:
            gen_dotnet.write_dotnet(without)
        self.assertIn("CAVALRY_ABI_VERSION", str(refused.exception))

    def test_every_function_is_a_library_import_with_blittable_parameters(self):
        files = gen_dotnet.write_dotnet(self.header)
        abi, subscription = files["Abi.cs"], files["Subscription.cs"]
        self.assertEqual(abi.count("[LibraryImport("), len(self.header.functions))
        for fn in self.header.functions:
            self.assertIn(f" {fn.name}(", abi)
        self.assertIn("internal static partial long cavalry_publication_try_claim(nint publication, nuint length, ref cavalry_buffer_claim_t claim);", abi)
        self.assertIn("internal static partial int cavalry_subscription_poll(nint subscription, " + gen_dotnet.CALLBACK
                      + " handler, nint clientd, nuint fragment_limit);", abi)
        self.assertIn("internal static partial long cavalry_publication_offer(nint publication, byte* buffer, nuint length);", abi)
        self.assertRegex(abi, r"\[LibraryImport\(Library, StringMarshalling = StringMarshalling\.Utf8\)\]\n"
                              r"    internal static partial int cavalry_add_publication\(out nint publication, nint client, string channel, int stream_id\);")
        self.assertIn("[return: MarshalAs(UnmanagedType.U1)]\n    internal static partial bool cavalry_is_closed(nint client);", abi)
        self.assertNotIn("MarshalAs", abi.split("public struct", 1)[1].split("[LibraryImport", 1)[0])  # the structs are blittable
        self.assertEqual(subscription.count("[UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]"), 1)
        self.assertEqual(subscription.count("Abi.cavalry_subscription_poll(handle, &OnFragment, GCHandle.ToIntPtr(self), (nuint) fragmentLimit)"), 2)

    def test_a_dotnet_client_close_the_abi_refuses_keeps_the_client_open(self):
        """A cluster service's poll holds its client, so the ABI refuses the client's close
        from inside the service's handler with ERR_POLLING and frees nothing (spec/c-abi.md,
        "Calls during a claim or a poll"). `Client.Close()` then throws and keeps the
        handle, as the closes of a subscription, a committed log, a cluster session and a
        cluster service do, so the .NET client never forgets a client the ABI keeps open
        (clients/dotnet/README.md, "What it must never do"). Every other failure still
        forgets the handle, since the ABI's close frees it whatever it returns."""
        code = gen_dotnet.write_dotnet(self.header)["Client.cs"]
        close = code.split("    public void Close()\n    {\n", 1)[1].split("\n    }\n", 1)[0]
        called = close.index("int result = Abi.cavalry_close(handle);")
        read = close.index('CavalryException error = Abi.LastError("cavalry_close");')
        refused = close.index("if (error.Code == Abi.ERR_POLLING)\n                {\n                    throw error;\n"
                              "                }\n")
        forgotten = close.index("                handle = 0;\n                throw error;\n            }\n")
        self.assertLess(called, read)
        self.assertLess(read, refused)
        self.assertLess(refused, forgotten)
        self.assertTrue(close.endswith("            handle = 0;\n        }"), close)
        self.assertEqual(close.count("handle = 0;"), 2)
        # The handle is the one the ABI is called with: it is not forgotten before the call.
        self.assertNotIn("closing", close)
        doc = code.split("    public void Close()\n", 1)[0].rsplit("\n\n", 1)[1]
        self.assertIn('It then throws the <see cref="CavalryException"/> and keeps the', doc)
        with open(os.path.join(gen.ROOT, "clients", "dotnet", "README.md"), encoding="utf-8") as f:
            readme = f.read()
        self.assertIn("`client.Close()`", readme.split("- Never read a refusal as an answer.", 1)[1].split("- Never edit a generated", 1)[0])

    def test_the_publications_close_clears_the_claim_struct(self):
        """A close leaves no claim, so the struct's `publication` must not name the freed
        handle: the close clears the struct before the ABI's close, and the claim's calls
        after it answer ERR_NO_CLAIM through the null-publication branch (spec/c-abi.md,
        "Which claim a struct names"); the runner checks the answers, this checks the clear."""
        code = gen_dotnet.write_dotnet(self.header)["Publication.cs"]
        body = code.split("    public void Close()\n    {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertIn("claim = default;", body)
        self.assertLess(body.index("claim = default;"), body.index("Abi.cavalry_publication_close(closing)"))

    def test_handler_exceptions_message_says_what_to_do_and_names_a_heading_of_the_readme(self):
        files = gen_dotnet.write_dotnet(self.header)
        code = files["HandlerException.cs"]
        self.assertIn("    public HandlerException(int fragments, int raised, Exception cause, bool committedLog = false, "
                      "string? cluster = null)\n"
                      "        : base(Describe(fragments, raised, cause, committedLog, cluster), cause)\n", code)
        body = code.split("private static string Describe(int fragments, int raised, Exception cause, bool committedLog, "
                          "string? cluster)", 1)[1].split("\n    }\n", 1)[0]
        self.assertIn("fragment(s) this poll delivered", body)
        self.assertIn("before it stopped on a fault, which Subscription.GetFault() reads", body)
        self.assertIn("    public Fault GetFault()\n", files["Subscription.cs"])
        self.assertIn("Fix the handler: its first exception, ", body)
        self.assertIn("See clients/dotnet/README.md#the-exception", body)
        # A committed log's poll names its own GetFault() and its entries: the fault of the
        # log's image is reported once, so the message must not send the reader to a
        # subscription's (clients/dotnet/README.md, "The committed log").
        self.assertIn('string one = session ? "reply" : committedLog ? "entry" : "fragment";', body)
        self.assertIn("which this CommittedLog's GetFault() reads\"\n                    + \" until its next poll, and its "
                      "Faulted() from then on when the fault is the log's own image's\"", body)
        self.assertIn("    public Subscription.Fault GetFault()\n", files["CommittedLog.cs"])
        self.assertIn("throw new HandlerException(count, raised, cause, committedLog: true);", files["CommittedLog.cs"])
        self.assertIn("throw new HandlerException(count, raised, cause);", files["Subscription.cs"])
        # A cluster session's poll speaks of replies and names its own GetFault(); a cluster
        # service's says that the entry was aborted and comes again (ADR 0124).
        self.assertIn("which this ClusterSession's GetFault()\"\n                    + \" reads until its next poll\"", body)
        self.assertIn('delivered = "the " + fragments + " " + (fragments == 1 ? one : many) + " this poll handed over";', body)
        self.assertIn('if (cluster == "service")', body)
        self.assertIn("Its entry was aborted: it is\"\n                + \" not taken, the poll ended at it, and the next "
                      "poll hands it over again. Fix the handler: what it\"", body)
        self.assertIn("which this ClusterService's GetFault() reads until its next poll", body)
        self.assertIn('throw new HandlerException(count, raised, cause, cluster: "session");', files["ClusterSession.cs"])
        self.assertIn('throw new HandlerException(count, 1, cause, cluster: "service");', files["ClusterService.cs"])
        for owner in ("ClusterSession.cs", "ClusterService.cs"):
            self.assertIn("    public Subscription.Fault GetFault()\n", files[owner])
        with open(os.path.join(gen.ROOT, "clients", "dotnet", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertIn("the-exception", slugs)
        self.assertIn("the-cluster-session", slugs)
        self.assertIn("the-cluster-service", slugs)

    def test_the_cluster_session_and_the_cluster_service_have_the_shape_adr_0124_gives(self):
        """The .NET cluster session and cluster service (ADR 0124), read from the generated
        source; the runner's cluster round runs them. The client makes each from the ABI's
        handle, and a session no object will hold is closed before its constants' error is
        thrown. Each Poll is two calls of its ABI function, the refused nested poll and the
        poll, and throws its HandlerException after them alone. Each trampoline finds its
        object by the GCHandle and calls Deliver, which reads the values into the one
        struct the object keeps and calls the handler inside a catch. A service's Deliver
        begins with the action ACTION_ABORT, so a handler that threw has its entry aborted;
        passes the ABI what the handler returned unless it is ACTION_CONTINUE; and for a
        value the ABI refuses keeps the thread's code and message, where the call failed,
        and aborts. The service's Poll reads the client's handle through the property that
        takes no lock, and its Close goes through the client's lock. A close the ABI
        refuses from inside a handler keeps the handle."""
        files = gen_dotnet.write_dotnet(self.header)
        client = files["Client.cs"]
        self.assertIn("    public ClusterSession ConnectCluster(string members, string responseChannel)\n    {\n"
                      "        lock (gate)\n", client)
        self.assertIn("            return new ClusterSession(session);\n", client)
        self.assertIn("    public ClusterService ClusterService()\n    {\n        lock (gate)\n", client)
        self.assertIn("            return new ClusterService(service, this);\n", client)
        self.assertIn("    internal nint Handle => handle;\n", client)
        self.assertIn("    internal int CloseClusterService(nint service)\n    {\n        lock (gate)\n", client)
        session = files["ClusterSession.cs"]
        opened = session.split("    internal ClusterSession(nint handle)\n", 1)[1].split("\n    }\n", 1)[0]
        failed = opened.index("        catch\n")
        self.assertLess(opened.index('Abi.Check("cavalry_cluster_session_constants", '
                                     "Abi.cavalry_cluster_session_constants(handle, ref k));"), failed)
        closed = opened.index("Abi.cavalry_cluster_session_close(handle);")
        self.assertLess(failed, closed)
        self.assertLess(closed, opened.index("self.Free();"))
        self.assertLess(opened.index("self.Free();"), opened.index("            throw;"))
        self.assertEqual(session.count("Abi.cavalry_cluster_session_poll(handle, &OnReply, GCHandle.ToIntPtr(self), "
                                       "(nuint) fragmentLimit)"), 2)
        self.assertIn("((ClusterSession) GCHandle.FromIntPtr((nint) clientd).Target!).Deliver(buffer, length, frame);", session)
        self.assertEqual(session.count("Abi.cavalry_cluster_reply_values((nint) frame, ref reply.values)"), 1)
        self.assertIn("            handler!(new ReadOnlySpan<byte>(buffer, (int) length), reply);\n", session)
        service = files["ClusterService.cs"]
        self.assertEqual(service.count("Abi.cavalry_cluster_service_poll(handle, client.Handle, &OnClusterEntry, "
                                       "GCHandle.ToIntPtr(self),\n"), 2)
        self.assertIn("((ClusterService) GCHandle.FromIntPtr((nint) clientd).Target!).Deliver(buffer, length, frame);", service)
        self.assertEqual(service.count("Abi.cavalry_cluster_entry_values((nint) frame, ref entry.values)"), 1)
        deliver = service.split("    private void Deliver(byte* buffer, nuint length, void* frame)\n", 1)[1].split("\n    }\n", 1)[0]
        began = deliver.index("        int action = Abi.ACTION_ABORT;\n")
        called = deliver.index("            action = handler!(new ReadOnlySpan<byte>(buffer, (int) length), entry, this);\n")
        passed = deliver.index("        if (action != Abi.ACTION_CONTINUE && Abi.cavalry_cluster_service_action(handle, action) != 0)\n")
        self.assertLess(began, called)
        self.assertLess(called, passed)
        kept = deliver[passed:]
        self.assertLess(kept.index("refused = true;"), kept.index("refusedCode = Abi.Errcode();"))
        self.assertLess(kept.index("refusedMessage = Abi.Errmsg();"),
                        kept.index("Abi.cavalry_cluster_service_action(handle, Abi.ACTION_ABORT);"))
        poll = service.split("    public int Poll(ServiceHandler handler, int fragmentLimit)\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertIn("        if (raised == 0 && !refused)\n        {\n            return count;\n        }\n", poll)
        self.assertIn('first ?? new CavalryException("cavalry_cluster_service_action", refusedCode, refusedMessage ?? "");', poll)
        self.assertNotIn("lock (", service)
        self.assertNotIn("lock (", session)
        for owner, close in ((session, "int result = Abi.cavalry_cluster_session_close(handle);"),
                             (service, "int result = client.CloseClusterService(handle);")):
            body = owner.split("    public void Close()\n", 1)[1].split("\n    }\n", 1)[0]
            refused = body.index("if (error.Code == Abi.ERR_POLLING)\n            {\n                throw error;\n            }")
            self.assertLess(body.index(close), refused)
            self.assertLess(refused, body.index("handle = 0;\n            self.Free();"))
        # Every field of the two structs of the header has its property: a field the header
        # gains is a property to add.
        structs = {s.name: [f.name for f in s.fields] for s in self.header.structs}
        for cls, struct, getters in (
                ("ClusterReplyValues", "cavalry_cluster_reply_values_t",
                 (("long", "LeadershipTermId", "values.leadership_term_id"), ("long", "Timestamp", "values.timestamp"))),
                ("ClusterEntryValues", "cavalry_cluster_entry_values_t",
                 (("long", "Position", "values.position"), ("long", "LeadershipTermId", "values.leadership_term_id"),
                  ("long", "Timestamp", "values.timestamp"), ("long", "SessionId", "values.session_id"),
                  ("int", "Type", "values.type"), ("int", "LeaderMemberId", "values.leader_member_id"),
                  ("bool", "TimedOut", "values.timed_out != 0"),
                  ("long", "CorrelationId", "values.correlation_id")))):
            code = files[cls + ".cs"]
            self.assertEqual(len(getters), len(structs[struct]), struct)
            for (cs, getter, read), field in zip(getters, structs[struct]):
                self.assertIn(f"    public {cs} {getter} => {read};\n", code)
                self.assertIn(field, read)
            self.assertIn(f"    internal Abi.{struct} values;\n", code)
        handlers = files["FragmentHandler.cs"]
        self.assertIn("public delegate void ReplyHandler(ReadOnlySpan<byte> body, ClusterReplyValues reply);\n", handlers)
        self.assertIn("public delegate int ServiceHandler(ReadOnlySpan<byte> body, ClusterEntryValues entry, "
                      "ClusterService service);\n", handlers)
        # A service's timers (ADR 0157): one ABI call each, with the arguments as given.
        service = files["ClusterService.cs"]
        self.assertIn("    public int ScheduleTimer(long correlationId, long deadline)\n    {\n"
                      "        return Abi.cavalry_cluster_service_schedule_timer(handle, correlationId, deadline);\n    }\n",
                      service)
        self.assertIn("    public int CancelTimer(long correlationId)\n    {\n"
                      "        return Abi.cavalry_cluster_service_cancel_timer(handle, correlationId);\n    }\n", service)
        self.assertIn("internal static partial int cavalry_cluster_service_schedule_timer(nint service, long correlation_id, "
                      "long deadline);", files["Abi.cs"])
        self.assertIn("internal static partial int cavalry_cluster_service_cancel_timer(nint service, long correlation_id);",
                      files["Abi.cs"])
        self.assertEqual(sorted(gen_dotnet.PER_MESSAGE_DOTNET), sorted(lint.RULES["dotnet"]["functions"]))
        self.assertEqual(sorted(lint.RULES["dotnet"]["files"]), sorted(name for name in files if name.endswith(".cs")))

    def test_the_images_are_a_refusal_where_the_abi_refuses_them(self):
        """Work item 468. The ABI refuses a subscription's image count, and its image at an
        index, from inside a handler of the subscription's own poll, with the code for a
        call during a poll, and after the subscription's own close, when the client hands
        it a null handle. It answers -1 for the count and no image for the index, which is
        also its answer for an index past the count, and a success clears no error.
        `Images()` gave that -1 to `List` as a capacity, which threw
        ArgumentOutOfRangeException, and `ImageAt` returned null.
        Now the list and the image at an index are each the refusal the client gives for
        a call the ABI refused: `CavalryException` for the count's function. The image at an
        index asks the count when the ABI hands back no image, and the count's refusal
        is the answer. The count itself still returns -1."""
        source = gen_dotnet.write_dotnet(self.header)["Subscription.cs"]
        body = source.split("    public List<Image> Images()\n    {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertTrue(body.startswith("        int count = ImageCount();\n"
                                        "        if (count < 0)\n"
                                        "        {\n"
                                        "            throw Abi.LastError(\"cavalry_subscription_image_count\");\n"
                                        "        }\n"
                                        "        List<Image> images = new(count);\n"), body)
        self.assertEqual(source.count("List<Image> images = new("), 1)
        at = source.split("    public Image? ImageAt(int index)\n    {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertTrue(at.endswith("        if (pointer != 0)\n"
                                    "        {\n"
                                    "            return new Image(pointer, this);\n"
                                    "        }\n"
                                    "        if (ImageCount() < 0)\n"
                                    "        {\n"
                                    "            throw Abi.LastError(\"cavalry_subscription_image_count\");\n"
                                    "        }\n"
                                    "        return null;"), at)
        count = source.split("    public int ImageCount()\n    {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertEqual(count, "        return Abi.cavalry_subscription_image_count(handle);")

    def test_a_count_below_zero_is_refused_before_the_abi_is_called(self):
        """Work item 465 (ADR 0164). The ABI takes a count as a size_t, and a C# int below
        zero cast to nuint for it is a count near 2 ** 64. The claim, each of the four
        polls and the image at an index test their int in line, as the member's first
        statement, and call `Abi.Negative` for one below zero, which throws
        ArgumentOutOfRangeException for the parameter as the member names it, with the
        range, the value, what to pass and the README's section. No other cast of a name
        to `nuint` is in the package. The conformance runner makes three of the refusals
        through the built library."""
        files = gen_dotnet.write_dotnet(self.header)
        abi = files["Abi.cs"]
        reader = abi.split("    internal static void Negative(string name, int value)\n    {\n", 1)[1].split("\n    }\n", 1)[0]
        self.assertEqual(reader, '        throw new ArgumentOutOfRangeException(name, value, name + ": an int from 0 to " + int.MaxValue + '
                         '" expected, a"\n            + " count or a length, and " + value + " was given; the ABI would be passed '
                         'another count, near 2 ** 64."\n            + " Pass a count that is not below zero. See '
                         'clients/dotnet/README.md#what-it-must-never-do");')
        calls = 0
        for name, signature, parameter in (
                ("Publication", "    public long TryClaim(int length)\n    {\n", "length"),
                ("Subscription", "    public int Poll(FragmentHandler handler, int fragmentLimit)\n    {\n", "fragmentLimit"),
                ("CommittedLog", "    public int Poll(EntryHandler handler, int fragmentLimit)\n    {\n", "fragmentLimit"),
                ("ClusterSession", "    public int Poll(ReplyHandler handler, int fragmentLimit)\n    {\n", "fragmentLimit"),
                ("ClusterService", "    public int Poll(ServiceHandler handler, int fragmentLimit)\n    {\n", "fragmentLimit"),
                ("Subscription", "    public Image? ImageAt(int index)\n    {\n", "index")):
            body = files[f"{name}.cs"].split(signature, 1)[1].split("\n    }\n", 1)[0]
            self.assertTrue(body.startswith(f"        if ({parameter} < 0)\n        {{\n            Abi.Negative(nameof({parameter}), "
                                            f"{parameter});\n        }}\n"), (name, signature))
            self.assertEqual(body.count("Abi.Negative("), 1, (name, signature))
            self.assertIn(f"(nuint) {parameter}", body, (name, signature))
            calls += 1
        casts = sorted(m for name in files if name.endswith(".cs") for m in re.findall(r"\(nuint\) (\w+)[,)]", files[name]))
        self.assertEqual(casts, ["fragmentLimit"] * 8 + ["index", "length"])
        self.assertEqual(sum(files[name].count("Abi.Negative(") for name in files if name.endswith(".cs")), calls)
        with open(os.path.join(gen.ROOT, "clients", "dotnet", "README.md"), encoding="utf-8") as f:
            slugs = {re.sub(r"[^a-z0-9 -]", "", line.lstrip("#").strip().lower()).replace(" ", "-")
                     for line in f if line.startswith("#")}
        self.assertIn("what-it-must-never-do", slugs)

    def test_the_generated_project_builds_with_every_warning_an_error_when_dotnet_10_is_on_the_path(self):
        """The README builds the client with `dotnet build`, whose project makes every warning
        an error; without a .NET SDK of release 10 or later on the path, as on a machine that
        builds no client, the check is CI's (`just conformance`)."""
        dotnet = shutil.which("dotnet")
        version = subprocess.run([dotnet, "--version"], capture_output=True, text=True) if dotnet else None
        found = re.match(r"(\d+)\.", version.stdout.strip()) if version and version.returncode == 0 else None
        if found is None or int(found.group(1)) < 10:
            print("generate-test: no .NET SDK of release 10 or later on the path; the build is checked in CI")
            return
        with tempfile.TemporaryDirectory() as tmp:
            for name, content in gen_dotnet.write_dotnet(self.header).items():
                with open(os.path.join(tmp, name), "w", encoding="utf-8") as f:
                    f.write(content)
            env = dict(os.environ, DOTNET_CLI_TELEMETRY_OPTOUT="1", DOTNET_NOLOGO="1", DOTNET_SKIP_FIRST_TIME_EXPERIENCE="1")
            built = subprocess.run([dotnet, "build", "-c", "Release", os.path.join(tmp, "Cavalry.csproj")],
                                   capture_output=True, text=True, env=env)
            self.assertEqual(built.returncode, 0, built.stdout + built.stderr)

    def test_check_fails_on_a_package_that_differs_and_says_what_to_do(self):
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copytree(os.path.join(gen.ROOT, "clients", "dotnet"), os.path.join(tmp, "clients", "dotnet"),
                            ignore=shutil.ignore_patterns("bin", "obj"))
            os.makedirs(os.path.join(tmp, "crates", "cavalry-ffi", "include"))
            shutil.copy(gen.HEADER, os.path.join(tmp, "crates", "cavalry-ffi", "include", "cavalry.h"))
            root, header = gen.ROOT, gen.HEADER
            gen.ROOT = tmp
            gen.HEADER = os.path.join(tmp, "crates", "cavalry-ffi", "include", "cavalry.h")
            try:
                self.assertEqual(gen.main(["generate.py", "dotnet", "--check"]), 0)
                with open(os.path.join(tmp, "clients", "dotnet", "Header.cs"), "a", encoding="utf-8") as f:
                    f.write("// edited by hand\n")
                import io
                import contextlib
                err = io.StringIO()
                with contextlib.redirect_stderr(err):
                    self.assertEqual(gen.main(["generate.py", "dotnet", "--check"]), 1)
                self.assertIn("differs from what the header gives in Header.cs", err.getvalue())
                self.assertIn("python3 clients/generate.py dotnet", err.getvalue())
            finally:
                gen.ROOT, gen.HEADER = root, header


if __name__ == "__main__":
    unittest.main()
