#!/usr/bin/env python3
"""The tests of scripts/lint-api.py: each client's own files as they are in the tree, with
one thing changed, against the same files unchanged. A change that breaks a program is a
finding that names it, and an addition that breaks none is not. Python 3.9 standard
library only (ADR 0003).
"""

import importlib.util
import os
import re
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("lint_api", os.path.join(HERE, "lint-api.py"))
lint_api = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lint_api)


class Changed:
    """The tree on disk with one text in the place of another, in every file it is in."""

    commit = "a made-up commit"

    def __init__(self, was="", now="", only=r".*"):
        self.tree = lint_api.Tree(None)
        self.paths = self.tree.paths
        self.was, self.now, self.only = was, now, only
        self.changed = 0

    def read(self, path):
        text = self.tree.read(path)
        if text is None or not self.was or not re.fullmatch(self.only, path):
            return text
        self.changed += text.count(self.was)
        return text.replace(self.was, self.now)


def findings(client, was, now):
    tree = Changed(was, now, lint_api.CLIENTS[client][1])
    found = lint_api.compare(lint_api.surface_of(Changed(), client), lint_api.surface_of(tree, client))
    assert tree.changed, f"{was!r} is not in the {client} client: correct this test"
    return found


# For each client: a parameter more, a name gone, and a constant's or a field's other
# value or type; then additions that break no program.
BREAKS = {
    "python": [
        ("def add_publication(self, channel, stream_id):", "def add_publication(self, channel, stream_id, mtu):",
         "def add_publication(self, channel, stream_id, mtu)"),
        ("    def images(self):", "    def _images(self):", "`Subscription: def images(self)` is gone"),
        ("self.max_payload_length =", "self._max_payload_length =", "`Publication: self.max_payload_length` is gone"),
        ("def version():", "def version(short):", "def version(short)"),
    ],
    "node": [
        ("addPublication(channel: string, streamId: number)", "addPublication(channel: string, streamId: bigint)",
         "addPublication(channel: string, streamId: bigint)"),
        ("  images(): Image[];\n", "", "`Subscription: images(): Image[]` is gone"),
        ("  CAVALRY_ERR_CLOSED: number;\n", "", "`constants: CAVALRY_ERR_CLOSED: number` is gone"),
        ('cluster: "session" | "service" | null', 'cluster: "session" | null', 'cluster: "session" | null'),
        ("export function version(): string;\n", "", "`module: function version(): string` is gone"),
    ],
    "go": [
        ("AddPublication(channel string, streamID int32)", "AddPublication(channel string, streamID int64)",
         "func AddPublication(channel string, streamID int64)"),
        ("func (s *Subscription) Images()", "func (s *Subscription) images()",
         "`*Subscription: func Images() ([]*Image, error)` is gone"),
        ("type EntryHandler func(body []byte, header *Header, position int64)",
         "type EntryHandler func(body []byte, header *Header)", "type EntryHandler func(body []byte, header *Header)`"),
        ("	FrameLength   int32\n", "	FrameLength   int64\n", "`Frame: FrameLength int64`"),
        ("	FrameLength   int32\n", "	FrameLength   int32\n	Extra int32\n",
         "`Frame: Extra int32` is new, in a type that a program makes"),
        ("	MaxImages                         = 256 ", "	MaxImages                         = 128 ",
         "const MaxImages = 128"),
    ],
    "jvm": [
        ("addPublication(String channel, int streamId)", "addPublication(String channel, long streamId)",
         "addPublication(String channel, long streamId)"),
        ("public List<Image> images()", "List<Image> images()", "`Subscription: public List<Image> images()` is gone"),
        ("    int onClusterEntry(", "    void reset();\n    int onClusterEntry(",
         "`ServiceHandler: void reset()` is new, in a type that a program makes or implements"),
        ("public record Fault(int code, int sessionId, long position)", "public record Fault(int code, int sessionId)",
         "public record Fault(int code, int sessionId)"),
        ("int MAX_IMAGES = 256;", "int MAX_IMAGES = 128;", "MAX_IMAGES = 128"),
    ],
    "dotnet": [
        ("AddPublication(string channel, int streamId)", "AddPublication(string channel, long streamId)",
         "AddPublication(string channel, long streamId)"),
        ("public List<Image> Images()", "internal List<Image> Images()",
         "`Subscription: public List<Image> Images()` is gone"),
        ("public delegate void EntryHandler(ReadOnlySpan<byte> body, Header header, long position);",
         "public delegate void EntryHandler(ReadOnlySpan<byte> body, Header header);",
         "public delegate void EntryHandler(ReadOnlySpan<byte> body, Header header)`"),
        ("public readonly record struct Fault(int Code, int SessionId, long Position);",
         "public readonly record struct Fault(int Code, int SessionId);", "Fault(int Code, int SessionId)`"),
        ("public string Channel => channel;", "public long Channel => channel;", "public long Channel { get; }"),
        ("int MAX_IMAGES = 256;", "int MAX_IMAGES = 128;", "MAX_IMAGES = 128"),
    ],
}
ADDITIONS = {
    "python": ("    def images(self):", "    def newest(self):\n        pass\n\n    def images(self):"),
    "node": ("  images(): Image[];\n", "  images(): Image[];\n  newest(): Image | null;\n"),
    "go": ("func (s *Subscription) Images()", "func (s *Subscription) Newest() int { return 0 }\n\n"
                                                "func (s *Subscription) Images()"),
    "jvm": ("    public List<Image> images()", "    public int newest() {\n        return 0;\n    }\n\n"
                                               "    public List<Image> images()"),
    "dotnet": ("    public List<Image> Images()", "    public int Newest() => 0;\n\n    public List<Image> Images()"),
}
# What a program does not see: a body, a comment, and how a getter is written.
SAME = {
    "python": ('def version():', 'def _helper():\n    pass\n\n\ndef version():'),
    "node": ("export function version(): string;", "/** export function gone(): void; */\n"
                                                    "export function version(): string;"),
    "go": ("func (s *Subscription) Images()", "// Images is the images. func Gone()\n"
                                               "func (s *Subscription) Images()"),
    "jvm": ("    public synchronized void close() {", "    /* public int gone(); */\n    public void close() {"),
    "dotnet": ("public string Channel => channel;", "public string Channel { get { return channel; } }"),
}


class Clients(unittest.TestCase):
    def test_a_break_in_each_client_is_a_finding_that_names_it(self):
        for client, breaks in BREAKS.items():
            for was, now, said in breaks:
                with self.subTest(client=client, now=now):
                    found = findings(client, was, now)
                    self.assertTrue(any(said in line for line in found), f"{said!r} is in none of {found}")

    def test_an_addition_that_breaks_no_program_passes(self):
        for client, (was, now) in ADDITIONS.items():
            with self.subTest(client=client):
                self.assertEqual(findings(client, was, now), [])
                before = lint_api.surface_of(Changed(), client).declarations
                after = lint_api.surface_of(Changed(was, now, lint_api.CLIENTS[client][1]), client).declarations
                self.assertEqual(len(after - before), 1, "the addition was read, and passed")

    def test_what_a_program_does_not_see_changes_nothing(self):
        for client, (was, now) in SAME.items():
            with self.subTest(client=client):
                self.assertEqual(findings(client, was, now), [])

    def test_every_public_word_of_a_class_is_read(self):
        """A count by another reading: each line of the Java and C# sources that begins
        with `public` declares one thing, and the script reads as many."""
        for client in ("jvm", "dotnet"):
            lines = []
            for path in Changed().paths:
                if re.fullmatch(lint_api.CLIENTS[client][1], path):
                    code = lint_api.blank(lint_api.Tree(None).read(path))
                    lines += [line for line in code.split("\n") if re.match(r"\s*public\b", line)]
            read = [d for d in lint_api.surface_of(Changed(), client).declarations if re.search(r": .*\bpublic\b", d)]
            self.assertEqual(len(read), len(lines), client)


class Pages(unittest.TestCase):
    def test_a_moved_version_of_a_page_is_a_finding(self):
        for was, now, said in (
            ("# The durable log, version 6", "# The durable log, version 7",
             "spec/durable-log.md: version 6 is now 7"),
            ("# C ABI, version 8", "# C ABI, version 9", "spec/c-abi.md: version 8 is now 9"),
            ("# UDP transport, version 4", "# UDP transport",
             "spec/udp.md: version 4 is now gone, or its first line names none"),
        ):
            tree = Changed(was, now, r"spec/.*")
            self.assertEqual(lint_api.pages(Changed(), tree), [said])

    def test_the_ten_pages_are_held(self):
        held = [path for path in Changed().paths
                if re.fullmatch(r"spec/[^/]+\.md", path) and lint_api.page_version(Changed().read(path))]
        self.assertEqual(len(held), 10, held)


class Release(unittest.TestCase):
    def test_the_release_compared_with(self):
        tags = ["v0.1.0", "v0.1.0-preflight.3", "v0.1.2", "v0.1.10", "v0.2.0", "clients/go/v0.1.11"]
        for version, here, base in (
            ((0, 1, 10), [], "v0.1.10"),
            ((0, 1, 0), [], "v0.1.10"),
            # The commit a release is cut from is not held to itself.
            ((0, 1, 10), ["v0.1.10"], "v0.1.2"),
            ((0, 2, 0), [], "v0.2.0"),
            ((0, 2, 0), ["v0.2.0"], None),
            ((0, 3, 0), [], None),
        ):
            with self.subTest(version=version, here=here):
                self.assertEqual(lint_api.release(version, tags, here), base)
        self.assertIsNone(lint_api.release((0, 1, 0), ["v0.1.0"], ["v0.1.0"]))

    def test_a_checkout_without_the_tags_fails_and_says_what_to_do(self):
        for version, tags in (((0, 1, 0), []), ((0, 1, 1), ["v0.1.1-preflight.1"]), ((0, 2, 3), ["v0.1.0"])):
            with self.subTest(version=version), self.assertRaises(SystemExit) as stopped:
                lint_api.release(version, tags, [])
            self.assertIn("git fetch --tags origin", str(stopped.exception))


if __name__ == "__main__":
    unittest.main()
