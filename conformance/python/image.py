#!/usr/bin/env python3
"""The Python client's image round (spec/c-abi.md, "Lifetimes"; work item 922): an `Image`
a program kept past its subscription's next poll or close is refused. The view behind it
belongs to the subscription: its close frees it, and a list of other images than the last
one, which only a poll makes, frees the views and makes them again. A read through the kept address is a read of freed memory, which shows
nothing for sure, so this round does not make one: in the place of the library's two
reads of an image it puts functions that count their calls, and asks whether the client
called them. A refusal is the client's own `CavalryError`, with `CAVALRY_ERR_NULL` and the
name of the read, and no call.

The client attaches to the driver at CAVALRY_DIR. A failed check prints each case that
failed and exits 1; each wait is bounded at 10 s. Python 3.9 standard library only (ADR
0003).
"""

import os
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "clients", "python"))
import cavalry  # noqa: E402

CHANNEL = "cavalry:ipc"
STREAM = 9220
WAIT_SECONDS = 10.0
# What the counting functions answer: no position a stream of this round could have.
POSITION = 922_000_000_064


def fail(what):
    print(f"conformance/python: image round: {what}", file=sys.stderr)
    sys.exit(1)


def wait_for_images(subscription, count):
    """Polls until the subscription holds `count` images. It asks for the count alone,
    which makes no view again."""
    until = time.monotonic() + WAIT_SECONDS
    while subscription.image_count() != count:
        subscription.poll(lambda body, header: None, 0)
        if time.monotonic() > until:
            fail(f"the subscription holds {subscription.image_count()} images after {WAIT_SECONDS:.0f} s; "
                 f"expected {count}")
        time.sleep(0.001)


def main():
    abi = cavalry.library()
    calls = []

    def position(pointer):
        calls.append("cavalry_image_position")
        return POSITION

    def is_end_of_stream(pointer):
        calls.append("cavalry_image_is_end_of_stream")
        return True

    reads = {"position()": lambda image: image.position(),
             "is_end_of_stream": lambda image: image.is_end_of_stream}
    functions = {"position()": "cavalry_image_position", "is_end_of_stream": "cavalry_image_is_end_of_stream"}

    def read(image, name):
        """What one read of `image` gave, and the calls into the library it made."""
        del calls[:]
        try:
            gave = reads[name](image)
        except cavalry.CavalryError as error:
            gave = error
        return gave, list(calls)

    def refused(name, gave, made):
        """Whether a read was the client's own refusal and called nothing."""
        return not made and isinstance(gave, cavalry.CavalryError) and gave.function == functions[name] \
            and gave.code == cavalry.CAVALRY_ERR_NULL and gave.message.startswith("the image was taken before ")

    client = cavalry.Client()
    first = client.add_exclusive_publication(CHANNEL, STREAM)
    subscription = client.add_subscription(CHANNEL, STREAM)
    wait_for_images(subscription, 1)

    library = abi.cavalry_image_position, abi.cavalry_image_is_end_of_stream
    abi.cavalry_image_position, abi.cavalry_image_is_end_of_stream = position, is_end_of_stream
    wrong = []
    try:
        # The control: an image of the last list, its subscription open, is read by one
        # call each, so the counting functions are the ones the client calls.
        kept = subscription.images()[0]
        for name, expected in (("position()", POSITION), ("is_end_of_stream", True)):
            gave, made = read(kept, name)
            if gave != expected or len(made) != 1:
                fail(f"the control: {name} of an image just listed gave {gave!r} with the calls {made}; "
                     f"expected {expected} by one call")
        constants = kept.session_id, kept.source_identity

        # A poll alone: the image is gone for the client, since the next list may free it.
        subscription.poll(lambda body, header: None, 0)
        for name in reads:
            gave, made = read(kept, name)
            if not refused(name, gave, made):
                wrong.append(f"after a poll, {name} of an image taken before it gave {gave!r} with the calls {made}")

        # A second publication joins, and the subscription gives a list of two images.
        second = client.add_exclusive_publication(CHANNEL, STREAM)
        wait_for_images(subscription, 2)
        listed = subscription.images()
        if len(listed) != 2:
            fail(f"the subscription lists {len(listed)} images; expected 2")
        for name in reads:
            gave, made = read(kept, name)
            if not refused(name, gave, made):
                wrong.append(f"after a new list, {name} of an image of the list before gave {gave!r} "
                             f"with the calls {made}")

        # The subscription closes.
        subscription.close()
        for name in reads:
            gave, made = read(listed[0], name)
            if not refused(name, gave, made):
                wrong.append(f"after the subscription's close, {name} of an image it had listed gave {gave!r} "
                             f"with the calls {made}")
        if (kept.session_id, kept.source_identity) != constants:
            wrong.append("the constants of a kept image changed")
    finally:
        abi.cavalry_image_position, abi.cavalry_image_is_end_of_stream = library

    second.close()
    first.close()
    client.close()
    if wrong:
        fail("a kept image was read through an address that its subscription may have given back; expected a "
             "CavalryError with CAVALRY_ERR_NULL and no call:\n  " + "\n  ".join(wrong))
    print("conformance/python: image round: a kept image was refused with CavalryError, with no call into the "
          "library, after a poll, after a new list and after its subscription's close")
    print("conformance/python: image round ok")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except cavalry.CavalryError as error:
        fail(f"{error.function} failed with error {error.code}: {error.message}")
