#!/usr/bin/env python3
"""Write spec/vectors/client-protocol.json: the test vectors for spec/client-protocol.md,
version 11.

This script is the spec's reference encoder, independent of the Rust code: it packs
each command's and event's fields with the standard library and nothing else, so an
implementation that agrees with it agrees with the field tables. Run it from the
repository root after changing the vectors below:

    python3 spec/vectors/client-protocol.py

Each vector has a region, `command` or `event`, the record's type id, the message bytes
as hex, and either the fields a conforming implementation decodes or the error it
reports. See spec/README.md, "Conventions".
"""

import json
import struct
from pathlib import Path

MAX_STRING = 4096

# Type ids: spec/client-protocol.md, "Commands" and "Events".
ADD_PUBLICATION, REMOVE_PUBLICATION, ADD_EXCLUSIVE_PUBLICATION = 1, 2, 3
ADD_SUBSCRIPTION, REMOVE_SUBSCRIPTION, CLIENT_KEEPALIVE, CLIENT_CLOSE = 4, 5, 6, 11
ON_ERROR, ON_AVAILABLE_IMAGE, ON_PUBLICATION_READY = 0x0F01, 0x0F02, 0x0F03
ON_OPERATION_SUCCESS, ON_UNAVAILABLE_IMAGE = 0x0F04, 0x0F05
ON_EXCLUSIVE_PUBLICATION_READY, ON_SUBSCRIPTION_READY, ON_CLIENT_TIMEOUT = 0x0F06, 0x0F07, 0x0F0A
# The second ranges, beside version 0's (ADR 0025): commands from 0x0101, events from 0x1001.
START_RECORDING, STOP_RECORDING = 0x0101, 0x0102
ON_RECORDING_READY, ON_RECORDING_STOPPED = 0x1001, 0x1002
# Version 2: the replay commands and events (ADR 0030).
START_REPLAY, STOP_REPLAY = 0x0103, 0x0104
ON_REPLAY_READY, ON_REPLAY_STOPPED = 0x1003, 0x1004
# Version 3: the retention commands, answered with operation success or error (ADR 0031).
TRUNCATE_RECORDING, PURGE_SEGMENTS, PURGE_RECORDING = 0x0105, 0x0106, 0x0107
# Version 5: the destination commands, in the first range (ADR 0053).
# Version 6: no new encoding; start recording arms a recording on a subscription, and a
# publication's channel may name the position keys of spec/udp.md, version 2 (ADR 0059).
ADD_DESTINATION, REMOVE_DESTINATION = 7, 8
# Version 7: a client's counter, in the first ranges (ADR 0062).
ADD_COUNTER, REMOVE_COUNTER = 9, 10
ON_COUNTER_READY, ON_UNAVAILABLE_COUNTER = 0x0F08, 0x0F09
MAX_COUNTER_KEY, MAX_COUNTER_LABEL = 112, 124
# Version 8: a sync of a recording on command, the next id of the second range (ADR 0069).
SYNC_RECORDING = 0x0108
# Version 9: no new encoding; a publication's channel may name ssc of spec/udp.md,
# version 3 (ADR 0098).
# Version 10: no new encoding; a publication's channel may name term-length of
# spec/udp.md, version 4 (ADR 0099).
# The replay's conventions: NULL_POSITION, NULL_LENGTH and the largest i64.
NULL_POSITION, NULL_LENGTH, FOLLOW_LENGTH = -1, -1, 2**63 - 1

# The fields of each type, in order, with their encodings: "q" i64, "i" i32, "s" string,
# "b" bytes, encoded as a string is and given in a vector's fields as hex.
COMMANDS = {
    ADD_PUBLICATION: ("add_publication", (("client_id", "q"), ("correlation_id", "q"),
                                          ("stream_id", "i"), ("channel", "s"))),
    REMOVE_PUBLICATION: ("remove_publication", (("client_id", "q"), ("correlation_id", "q"),
                                                ("registration_id", "q"))),
    ADD_EXCLUSIVE_PUBLICATION: ("add_exclusive_publication",
                                (("client_id", "q"), ("correlation_id", "q"),
                                 ("stream_id", "i"), ("channel", "s"))),
    ADD_SUBSCRIPTION: ("add_subscription", (("client_id", "q"), ("correlation_id", "q"),
                                            ("stream_id", "i"), ("channel", "s"))),
    REMOVE_SUBSCRIPTION: ("remove_subscription", (("client_id", "q"), ("correlation_id", "q"),
                                                  ("registration_id", "q"))),
    CLIENT_KEEPALIVE: ("client_keepalive", (("client_id", "q"), ("correlation_id", "q"))),
    CLIENT_CLOSE: ("client_close", (("client_id", "q"), ("correlation_id", "q"))),
    START_RECORDING: ("start_recording", (("client_id", "q"), ("correlation_id", "q"),
                                          ("stream_id", "i"), ("channel", "s"))),
    STOP_RECORDING: ("stop_recording", (("client_id", "q"), ("correlation_id", "q"),
                                        ("recording_id", "q"))),
    START_REPLAY: ("start_replay", (("client_id", "q"), ("correlation_id", "q"),
                                    ("recording_id", "q"), ("position", "q"), ("length", "q"),
                                    ("replay_stream_id", "i"), ("replay_channel", "s"))),
    STOP_REPLAY: ("stop_replay", (("client_id", "q"), ("correlation_id", "q"),
                                  ("replay_session_id", "q"))),
    TRUNCATE_RECORDING: ("truncate_recording", (("client_id", "q"), ("correlation_id", "q"),
                                                ("recording_id", "q"), ("position", "q"))),
    PURGE_SEGMENTS: ("purge_segments", (("client_id", "q"), ("correlation_id", "q"),
                                        ("recording_id", "q"), ("new_start_position", "q"))),
    PURGE_RECORDING: ("purge_recording", (("client_id", "q"), ("correlation_id", "q"),
                                          ("recording_id", "q"))),
    ADD_DESTINATION: ("add_destination", (("client_id", "q"), ("correlation_id", "q"),
                                          ("registration_id", "q"), ("channel", "s"))),
    REMOVE_DESTINATION: ("remove_destination", (("client_id", "q"), ("correlation_id", "q"),
                                                ("registration_id", "q"), ("channel", "s"))),
    ADD_COUNTER: ("add_counter", (("client_id", "q"), ("correlation_id", "q"),
                                  ("counter_type_id", "i"), ("key", "b"), ("label", "s"))),
    REMOVE_COUNTER: ("remove_counter", (("client_id", "q"), ("correlation_id", "q"),
                                        ("registration_id", "q"))),
    SYNC_RECORDING: ("sync_recording", (("client_id", "q"), ("correlation_id", "q"),
                                        ("recording_id", "q"))),
}
EVENTS = {
    ON_ERROR: ("error", (("offending_correlation_id", "q"), ("error_code", "i"),
                         ("error_message", "s"))),
    ON_AVAILABLE_IMAGE: ("available_image", (("correlation_id", "q"), ("session_id", "i"),
                                             ("stream_id", "i"),
                                             ("subscriber_registration_id", "q"),
                                             ("subscriber_position_counter_id", "i"),
                                             ("log_file_name", "s"), ("source_identity", "s"))),
    ON_PUBLICATION_READY: ("publication_ready", (("correlation_id", "q"), ("registration_id", "q"),
                                                 ("session_id", "i"), ("stream_id", "i"),
                                                 ("publication_limit_counter_id", "i"),
                                                 ("channel_status_indicator_id", "i"),
                                                 ("log_file_name", "s"))),
    ON_OPERATION_SUCCESS: ("operation_success", (("correlation_id", "q"),)),
    ON_UNAVAILABLE_IMAGE: ("unavailable_image", (("correlation_id", "q"),
                                                 ("subscriber_registration_id", "q"),
                                                 ("stream_id", "i"), ("channel", "s"))),
    ON_EXCLUSIVE_PUBLICATION_READY: ("exclusive_publication_ready",
                                     (("correlation_id", "q"), ("registration_id", "q"),
                                      ("session_id", "i"), ("stream_id", "i"),
                                      ("publication_limit_counter_id", "i"),
                                      ("channel_status_indicator_id", "i"),
                                      ("log_file_name", "s"))),
    ON_SUBSCRIPTION_READY: ("subscription_ready", (("correlation_id", "q"),
                                                   ("channel_status_indicator_id", "i"))),
    ON_COUNTER_READY: ("counter_ready", (("correlation_id", "q"), ("counter_id", "i"))),
    ON_UNAVAILABLE_COUNTER: ("unavailable_counter", (("registration_id", "q"), ("counter_id", "i"))),
    ON_CLIENT_TIMEOUT: ("client_timeout", (("client_id", "q"),)),
    ON_RECORDING_READY: ("recording_ready", (("correlation_id", "q"), ("recording_id", "q"),
                                             ("session_id", "i"),
                                             ("recording_position_counter_id", "i"),
                                             ("recording_synced_position_counter_id", "i"))),
    ON_RECORDING_STOPPED: ("recording_stopped", (("recording_id", "q"), ("stop_position", "q"))),
    ON_REPLAY_READY: ("replay_ready", (("correlation_id", "q"), ("replay_session_id", "q"),
                                       ("recording_id", "q"), ("start_position", "q"),
                                       ("session_id", "i"), ("stream_id", "i"))),
    ON_REPLAY_STOPPED: ("replay_stopped", (("replay_session_id", "q"), ("position", "q"),
                                           ("reason", "i"))),
}


def encode_string(s):
    """An i32 length, the UTF-8 bytes, and zero bytes to the next multiple of 4."""
    raw = s.encode("utf-8")
    return struct.pack("<i", len(raw)) + raw + b"\0" * (-len(raw) % 4)


def encode_bytes(raw):
    """A bytes field: an i32 length, the bytes, and zero bytes to the next multiple of 4."""
    return struct.pack("<i", len(raw)) + raw + b"\0" * (-len(raw) % 4)


def encode(layout, fields):
    out = b""
    for name, kind in layout:
        value = fields[name]
        if kind == "s":
            out += encode_string(value)
        elif kind == "b":
            out += encode_bytes(bytes.fromhex(value))
        else:
            out += struct.pack("<" + kind, value)
    return out


def vector(region, type_id, name, fields=None, error=None, raw=None):
    """A vector of the given bytes, `raw`, or of the fields' encoding. A valid vector
    whose bytes are not its fields' encoding, a string's padding that is not zero
    (ADR 0189), carries that encoding as `encoded`."""
    table = COMMANDS if region == "command" else EVENTS
    encoded = None if fields is None else encode(table[type_id][1], fields)
    if raw is None:
        raw = encoded
    v = {"name": name, "region": region, "type": type_id, "bytes": raw.hex()}
    if error is None:
        v["fields"] = dict(fields)
        v["fields"]["name"] = table[type_id][0]
        if raw != encoded:
            v["encoded"] = encoded.hex()
    else:
        v["error"] = error
    return v


def command(type_id, name, **fields):
    return vector("command", type_id, name, fields)


def event(type_id, name, **fields):
    return vector("event", type_id, name, fields)


IPC = "cavalry:ipc"
LOG = "publications/7.logbuffer"
DESTINATION = "cavalry:udp?endpoint=10.0.0.3:40123"
# A client counter keyed by a member id, 2, as an i32: the cluster's are the first
# (ADR 0062). The type id is whatever `counters.toml` gives the counter; decoding does
# not look at it.
MEMBER_KEY = struct.pack("<i", 2).hex()
COUNTER_LABEL = "cluster.commit_position 2"
VECTORS = [
    # Commands, decoded to their fields; the fields encode to the same bytes.
    command(ADD_PUBLICATION, "add-publication", client_id=0, correlation_id=1,
            stream_id=1001, channel=IPC),
    command(ADD_PUBLICATION, "add-publication-extremes", client_id=2**63 - 1,
            correlation_id=2**63 - 1, stream_id=-2**31, channel=IPC),
    command(ADD_PUBLICATION, "add-publication-other-channel", client_id=3, correlation_id=4,
            stream_id=7, channel="cavalry:udp?endpoint=localhost:40123"),
    command(ADD_PUBLICATION, "add-publication-empty-channel", client_id=3, correlation_id=4,
            stream_id=7, channel=""),
    command(ADD_PUBLICATION, "add-publication-longest-channel", client_id=3, correlation_id=5,
            stream_id=7, channel="c" * MAX_STRING),
    command(ADD_EXCLUSIVE_PUBLICATION, "add-exclusive-publication", client_id=0,
            correlation_id=2, stream_id=1001, channel=IPC),
    command(REMOVE_PUBLICATION, "remove-publication", client_id=0, correlation_id=3,
            registration_id=1),
    command(ADD_SUBSCRIPTION, "add-subscription", client_id=5, correlation_id=6,
            stream_id=1001, channel=IPC),
    command(REMOVE_SUBSCRIPTION, "remove-subscription", client_id=5, correlation_id=8,
            registration_id=6),
    command(CLIENT_KEEPALIVE, "client-keepalive", client_id=5, correlation_id=9),
    command(CLIENT_CLOSE, "client-close", client_id=5, correlation_id=10),
    command(START_RECORDING, "start-recording", client_id=5, correlation_id=11, stream_id=1001,
            channel=IPC),
    command(START_RECORDING, "start-recording-other-channel", client_id=5, correlation_id=11,
            stream_id=1001, channel="cavalry:udp?endpoint=localhost:40123"),
    command(STOP_RECORDING, "stop-recording", client_id=5, correlation_id=12, recording_id=0),
    command(STOP_RECORDING, "stop-recording-extremes", client_id=2**63 - 1,
            correlation_id=2**63 - 1, recording_id=2**63 - 1),
    # Version 2: the replay commands, with the conventions for position and length.
    command(START_REPLAY, "start-replay", client_id=5, correlation_id=13, recording_id=0,
            position=4096, length=8192, replay_stream_id=2001, replay_channel=IPC),
    command(START_REPLAY, "start-replay-from-the-start-to-the-extent", client_id=5,
            correlation_id=13, recording_id=0, position=NULL_POSITION, length=NULL_LENGTH,
            replay_stream_id=2001, replay_channel=IPC),
    command(START_REPLAY, "start-replay-follow", client_id=5, correlation_id=13, recording_id=0,
            position=NULL_POSITION, length=FOLLOW_LENGTH, replay_stream_id=2001,
            replay_channel=IPC),
    command(START_REPLAY, "start-replay-zero-length", client_id=5, correlation_id=13,
            recording_id=0, position=0, length=0, replay_stream_id=2001, replay_channel=IPC),
    command(START_REPLAY, "start-replay-extremes", client_id=2**63 - 1, correlation_id=2**63 - 1,
            recording_id=2**63 - 1, position=2**63 - 1, length=2**63 - 1,
            replay_stream_id=-2**31, replay_channel=IPC),
    command(START_REPLAY, "start-replay-other-channel", client_id=5, correlation_id=13,
            recording_id=0, position=NULL_POSITION, length=NULL_LENGTH, replay_stream_id=2001,
            replay_channel="cavalry:udp?endpoint=localhost:40123"),
    command(STOP_REPLAY, "stop-replay", client_id=5, correlation_id=14, replay_session_id=13),
    command(STOP_REPLAY, "stop-replay-extremes", client_id=2**63 - 1, correlation_id=2**63 - 1,
            replay_session_id=2**63 - 1),
    # Version 3: the retention commands.
    command(TRUNCATE_RECORDING, "truncate-recording", client_id=5, correlation_id=15,
            recording_id=0, position=4096),
    command(TRUNCATE_RECORDING, "truncate-recording-to-the-start", client_id=5, correlation_id=15,
            recording_id=0, position=0),
    command(TRUNCATE_RECORDING, "truncate-recording-extremes", client_id=2**63 - 1,
            correlation_id=2**63 - 1, recording_id=2**63 - 1, position=2**63 - 1),
    command(PURGE_SEGMENTS, "purge-segments", client_id=5, correlation_id=16, recording_id=0,
            new_start_position=134217728),
    command(PURGE_SEGMENTS, "purge-segments-extremes", client_id=2**63 - 1,
            correlation_id=2**63 - 1, recording_id=2**63 - 1, new_start_position=2**63 - 1),
    command(PURGE_RECORDING, "purge-recording", client_id=5, correlation_id=17, recording_id=0),
    command(PURGE_RECORDING, "purge-recording-extremes", client_id=2**63 - 1,
            correlation_id=2**63 - 1, recording_id=2**63 - 1),
    # Version 5: the destination commands, each naming a publication's registration and
    # a destination channel.
    command(ADD_DESTINATION, "add-destination", client_id=3, correlation_id=18, registration_id=4,
            channel=DESTINATION),
    command(ADD_DESTINATION, "add-destination-empty-channel", client_id=3, correlation_id=18,
            registration_id=4, channel=""),
    command(ADD_DESTINATION, "add-destination-extremes", client_id=2**63 - 1,
            correlation_id=2**63 - 1, registration_id=2**63 - 1, channel="c" * MAX_STRING),
    command(REMOVE_DESTINATION, "remove-destination", client_id=3, correlation_id=19,
            registration_id=4, channel=DESTINATION),
    # Version 7: a client's counter. The key and the label at their bounds, 112 and 124
    # bytes, decode; one byte more is `counter`, below.
    command(ADD_COUNTER, "add-counter", client_id=3, correlation_id=20, counter_type_id=109,
            key=MEMBER_KEY, label=COUNTER_LABEL),
    command(ADD_COUNTER, "add-counter-empty-key-and-label", client_id=3, correlation_id=20,
            counter_type_id=109, key="", label=""),
    command(ADD_COUNTER, "add-counter-key-and-label-at-their-bounds", client_id=3, correlation_id=20,
            counter_type_id=109, key="ab" * MAX_COUNTER_KEY, label="l" * MAX_COUNTER_LABEL),
    command(ADD_COUNTER, "add-counter-label-of-two-byte-characters", client_id=3, correlation_id=20,
            counter_type_id=109, key=MEMBER_KEY, label="\u00e9" * (MAX_COUNTER_LABEL // 2)),
    command(ADD_COUNTER, "add-counter-extremes", client_id=2**63 - 1, correlation_id=2**63 - 1,
            counter_type_id=-(2**31), key="00ff", label=COUNTER_LABEL),
    command(REMOVE_COUNTER, "remove-counter", client_id=3, correlation_id=21, registration_id=20),
    command(REMOVE_COUNTER, "remove-counter-extremes", client_id=2**63 - 1, correlation_id=2**63 - 1,
            registration_id=2**63 - 1),
    # Version 8: a sync of a recording on command, stop recording's fields.
    command(SYNC_RECORDING, "sync-recording", client_id=5, correlation_id=24, recording_id=0),
    command(SYNC_RECORDING, "sync-recording-extremes", client_id=2**63 - 1,
            correlation_id=2**63 - 1, recording_id=2**63 - 1),
    command(REMOVE_DESTINATION, "remove-destination-extremes", client_id=2**63 - 1,
            correlation_id=2**63 - 1, registration_id=2**63 - 1, channel="c" * MAX_STRING),
    # Events.
    event(ON_ERROR, "error-invalid-channel", offending_correlation_id=4, error_code=1,
          error_message="channel must be cavalry:ipc in this version (client-protocol.md, Error codes)"),
    event(ON_ERROR, "error-empty-message", offending_correlation_id=4, error_code=11,
          error_message=""),
    # A reader passes over a string's padding, and a bytes field's, whatever its bytes,
    # and a writer writes zeros: each of these decodes to the fields of the zero-padded
    # message and encodes to `encoded` (ADR 0189).
    vector("command", ADD_PUBLICATION, "string-padding-not-zero",
           fields={"client_id": 0, "correlation_id": 1, "stream_id": 1001,
                   "channel": IPC},
           raw=struct.pack("<qqii", 0, 1, 1001, 11) + b"cavalry:ipc" + b"\xff"),
    vector("command", ADD_COUNTER, "bytes-padding-not-zero",
           fields={"client_id": 3, "correlation_id": 20, "counter_type_id": 109,
                   "key": "020000", "label": COUNTER_LABEL},
           raw=struct.pack("<qqii", 3, 20, 109, 3) + bytes.fromhex("020000") + b"\xff"
           + encode_string(COUNTER_LABEL)),
    vector("event", ON_ERROR, "event-string-padding-not-zero",
           fields={"offending_correlation_id": 4, "error_code": 1, "error_message": "bad"},
           raw=struct.pack("<qii", 4, 1, 3) + b"bad" + b"\xff"),
    # Three padding bytes, none of them zero: a reader that checks any one of them
    # rejects this vector, where the vectors above have one padding byte each.
    vector("event", ON_ERROR, "event-string-padding-not-zero-in-every-byte",
           fields={"offending_correlation_id": 4, "error_code": 1, "error_message": "b"},
           raw=struct.pack("<qii", 4, 1, 1) + b"b" + b"\xff\xff\xff"),
    event(ON_AVAILABLE_IMAGE, "available-image", correlation_id=7, session_id=-1234567890,
          stream_id=1001, subscriber_registration_id=6, subscriber_position_counter_id=14,
          log_file_name=LOG, source_identity=IPC),
    event(ON_PUBLICATION_READY, "publication-ready", correlation_id=7, registration_id=7,
          session_id=-1234567890, stream_id=1001, publication_limit_counter_id=13,
          channel_status_indicator_id=-1, log_file_name=LOG),
    event(ON_PUBLICATION_READY, "publication-ready-joined", correlation_id=9, registration_id=7,
          session_id=-1234567890, stream_id=1001, publication_limit_counter_id=13,
          channel_status_indicator_id=-1, log_file_name=LOG),
    event(ON_PUBLICATION_READY, "publication-ready-udp", correlation_id=21, registration_id=21,
          session_id=77, stream_id=1001, publication_limit_counter_id=40,
          channel_status_indicator_id=41, log_file_name="publications/21.logbuffer"),
    event(ON_EXCLUSIVE_PUBLICATION_READY, "exclusive-publication-ready", correlation_id=2,
          registration_id=2, session_id=99, stream_id=1001, publication_limit_counter_id=15,
          channel_status_indicator_id=-1, log_file_name="publications/2.logbuffer"),
    event(ON_OPERATION_SUCCESS, "operation-success", correlation_id=3),
    event(ON_UNAVAILABLE_IMAGE, "unavailable-image", correlation_id=7,
          subscriber_registration_id=6, stream_id=1001, channel=IPC),
    event(ON_SUBSCRIPTION_READY, "subscription-ready", correlation_id=6,
          channel_status_indicator_id=-1),
    event(ON_SUBSCRIPTION_READY, "subscription-ready-udp", correlation_id=22,
          channel_status_indicator_id=42),
    event(ON_AVAILABLE_IMAGE, "available-image-udp", correlation_id=23, session_id=77,
          stream_id=1001, subscriber_registration_id=22, subscriber_position_counter_id=43,
          log_file_name="images/23.logbuffer", source_identity="10.0.0.1:40123"),
    event(ON_ERROR, "error-channel-endpoint", offending_correlation_id=22, error_code=4,
          error_message="the endpoint 10.0.0.2:40123 could not be bound: address in use (udp.md, The channel URI)"),
    event(ON_ERROR, "error-unknown-host", offending_correlation_id=22, error_code=9,
          error_message="the host grip-link does not resolve (udp.md, The channel URI)"),
    event(ON_CLIENT_TIMEOUT, "client-timeout", client_id=5),
    event(ON_RECORDING_READY, "recording-ready", correlation_id=11, recording_id=0,
          session_id=-1234567890, recording_position_counter_id=16,
          recording_synced_position_counter_id=17),
    event(ON_RECORDING_STOPPED, "recording-stopped", recording_id=0, stop_position=4096),
    event(ON_RECORDING_STOPPED, "recording-stopped-at-start", recording_id=3, stop_position=0),
    event(ON_ERROR, "error-no-publication-to-record", offending_correlation_id=11, error_code=20,
          error_message="no live publication on stream 1001 and channel cavalry:ipc; add the publication first (client-protocol.md, Error codes)"),
    event(ON_ERROR, "error-unknown-recording", offending_correlation_id=12, error_code=21,
          error_message="recording 7 is not in the catalog (client-protocol.md, Error codes)"),
    event(ON_ERROR, "error-already-recording", offending_correlation_id=11, error_code=22,
          error_message="stream 1001 is already recording 0; stop recording 0 first (client-protocol.md, Error codes)"),
    # Version 2: the replay events, one per stop reason, and the replay's error codes.
    event(ON_REPLAY_READY, "replay-ready", correlation_id=13, replay_session_id=13, recording_id=0,
          start_position=4096, session_id=-1234567891, stream_id=2001),
    event(ON_REPLAY_READY, "replay-ready-at-the-start", correlation_id=13, replay_session_id=13,
          recording_id=0, start_position=0, session_id=99, stream_id=2001),
    event(ON_REPLAY_READY, "replay-ready-extremes", correlation_id=2**63 - 1,
          replay_session_id=2**63 - 1, recording_id=2**63 - 1, start_position=2**63 - 1,
          session_id=-2**31, stream_id=2**31 - 1),
    event(ON_REPLAY_STOPPED, "replay-stopped-ended", replay_session_id=13, position=12288,
          reason=0),
    event(ON_REPLAY_STOPPED, "replay-stopped-by-command", replay_session_id=13, position=8192,
          reason=1),
    event(ON_REPLAY_STOPPED, "replay-stopped-not-connected", replay_session_id=13,
          position=4096, reason=2),
    event(ON_REPLAY_STOPPED, "replay-stopped-failed", replay_session_id=13, position=4160,
          reason=3),
    event(ON_ERROR, "error-unknown-recording-to-replay", offending_correlation_id=13,
          error_code=21,
          error_message="recording 7 is not in the catalog (client-protocol.md, Error codes)"),
    event(ON_ERROR, "error-position-out-of-range", offending_correlation_id=13, error_code=23,
          error_message="position 4100 is not a multiple of 32 from 0 to 12288, the start position and extent of recording 0 (client-protocol.md, Error codes)"),
    # Version 5: the destination commands' answers and refusals.
    event(ON_OPERATION_SUCCESS, "operation-success-destination", correlation_id=18),
    event(ON_ERROR, "error-no-control-address", offending_correlation_id=18, error_code=1,
          error_message="the channel (control): publication 4's channel names no control address; add control=<host>:<port>|control-mode=manual to it (udp.md, The channel URI)"),
    event(ON_ERROR, "error-destination-channel", offending_correlation_id=18, error_code=1,
          error_message="the destination channel (destination): cavalry:ipc names no endpoint; a destination is cavalry:udp?endpoint=<host>:<port> (udp.md, The channel URI)"),
    event(ON_ERROR, "error-unknown-publication-for-destination", offending_correlation_id=18,
          error_code=3,
          error_message="registration 4 is not a publication of this client (client-protocol.md, Error codes)"),
    # Version 7: a client's counter and its refusals.
    event(ON_COUNTER_READY, "counter-ready", correlation_id=20, counter_id=97),
    event(ON_COUNTER_READY, "counter-ready-extremes", correlation_id=2**63 - 1, counter_id=2**31 - 1),
    event(ON_UNAVAILABLE_COUNTER, "unavailable-counter", registration_id=20, counter_id=97),
    event(ON_UNAVAILABLE_COUNTER, "unavailable-counter-extremes", registration_id=2**63 - 1,
          counter_id=2**31 - 1),
    event(ON_OPERATION_SUCCESS, "operation-success-counter", correlation_id=21),
    event(ON_ERROR, "error-unknown-counter", offending_correlation_id=21, error_code=5,
          error_message="registration 20 is not a counter of this client (client-protocol.md, Error codes)"),
    event(ON_ERROR, "error-counter-type-not-a-clients", offending_correlation_id=20, error_code=11,
          error_message="counter type 19 is not one a client adds; add a counter whose scope is client in counters.toml (docs/reference/counters.md)"),
    # Version 8: sync recording's answers, an operation success or the sync's failure.
    event(ON_OPERATION_SUCCESS, "operation-success-sync", correlation_id=24),
    event(ON_ERROR, "error-sync-failed", offending_correlation_id=24, error_code=12,
          error_message="a sync of recording 0 failed, so the recording is given up at the position last synced and recording stopped follows; check the disk the log directory is on (client-protocol.md, Error codes)"),
    # Invalid commands, by the reason a conforming implementation reports, in the order
    # the checks run.
    vector("command", ADD_PUBLICATION, "too-short-before-correlation-id", error="too-short",
           raw=struct.pack("<qi", 0, 1)),
    # The reserved ids, one per range the page names: the first range's past this
    # version's, between the ranges, the second's not yet taken, and above both. Version 7 took 9 and
    # 10, the gap the earlier versions left in the first, and version 8 took 0x0108, so
    # the first of the second's not yet taken is 0x0109.
    vector("command", 12, "unknown-type-first-range-reserved", error="type",
           raw=struct.pack("<qq", 0, 1)),
    vector("command", 0x0100, "unknown-type-between", error="type",
           raw=struct.pack("<qq", 0, 1)),
    vector("command", 0x0109, "unknown-type-cavalry-reserved", error="type",
           raw=struct.pack("<qq", 0, 1)),
    vector("command", 0x0200, "unknown-type-above", error="type",
           raw=struct.pack("<qq", 0, 1)),
    vector("command", ADD_PUBLICATION, "too-short-no-channel", error="too-short",
           raw=struct.pack("<qqi", 0, 1, 1001)),
    vector("command", REMOVE_PUBLICATION, "too-short-no-registration-id", error="too-short",
           raw=struct.pack("<qq", 0, 1)),
    vector("command", START_RECORDING, "start-recording-too-short-no-channel", error="too-short",
           raw=struct.pack("<qqi", 5, 11, 1001)),
    vector("command", STOP_RECORDING, "stop-recording-too-short-no-recording-id",
           error="too-short", raw=struct.pack("<qq", 5, 12)),
    vector("command", START_REPLAY, "start-replay-too-short-no-length", error="too-short",
           raw=struct.pack("<qqqq", 5, 13, 0, -1)),
    vector("command", START_REPLAY, "start-replay-too-short-no-channel", error="too-short",
           raw=struct.pack("<qqqqqi", 5, 13, 0, -1, -1, 2001)),
    vector("command", STOP_REPLAY, "stop-replay-too-short-no-replay-session-id",
           error="too-short", raw=struct.pack("<qq", 5, 14)),
    vector("command", TRUNCATE_RECORDING, "truncate-recording-too-short-no-position",
           error="too-short", raw=struct.pack("<qqq", 5, 15, 0)),
    vector("command", PURGE_SEGMENTS, "purge-segments-too-short-no-position",
           error="too-short", raw=struct.pack("<qqq", 5, 16, 0)),
    vector("command", PURGE_RECORDING, "purge-recording-too-short-no-recording-id",
           error="too-short", raw=struct.pack("<qq", 5, 17)),
    vector("command", ADD_DESTINATION, "add-destination-too-short-no-channel", error="too-short",
           raw=struct.pack("<qqq", 3, 18, 4)),
    vector("command", REMOVE_DESTINATION, "remove-destination-too-short-no-registration-id",
           error="too-short", raw=struct.pack("<qq", 3, 19)),
    vector("command", ADD_COUNTER, "add-counter-too-short-no-key", error="too-short",
           raw=struct.pack("<qqi", 3, 20, 109)),
    vector("command", ADD_COUNTER, "add-counter-too-short-no-label", error="too-short",
           raw=struct.pack("<qqi", 3, 20, 109) + encode_bytes(bytes.fromhex(MEMBER_KEY))),
    vector("command", REMOVE_COUNTER, "remove-counter-too-short-no-registration-id", error="too-short",
           raw=struct.pack("<qq", 3, 21)),
    vector("command", SYNC_RECORDING, "sync-recording-too-short-no-recording-id",
           error="too-short", raw=struct.pack("<qq", 5, 24)),
    vector("command", ADD_PUBLICATION, "string-negative-length", error="string",
           raw=struct.pack("<qqii", 0, 1, 1001, -1)),
    vector("command", ADD_PUBLICATION, "string-over-4096", error="string",
           raw=struct.pack("<qqii", 0, 1, 1001, MAX_STRING + 1) + b"c" * (MAX_STRING + 4)),
    vector("command", ADD_PUBLICATION, "string-runs-past-message", error="string",
           raw=struct.pack("<qqii", 0, 1, 1001, 11) + b"cavalry:ip"),
    vector("command", ADD_PUBLICATION, "string-padding-missing", error="string",
           raw=struct.pack("<qqii", 0, 1, 1001, 11) + b"cavalry:ipc"),
    vector("command", START_RECORDING, "start-recording-string-runs-past-message", error="string",
           raw=struct.pack("<qqii", 5, 11, 1001, 11) + b"cavalry:ip"),
    vector("command", START_REPLAY, "start-replay-string-runs-past-message", error="string",
           raw=struct.pack("<qqqqqii", 5, 13, 0, -1, -1, 2001, 11) + b"cavalry:ip"),
    vector("command", ADD_DESTINATION, "add-destination-string-runs-past-message", error="string",
           raw=struct.pack("<qqqi", 3, 18, 4, 11) + b"cavalry:ud"),
    # A bytes field is checked as a string is.
    vector("command", ADD_COUNTER, "add-counter-key-negative-length", error="string",
           raw=struct.pack("<qqii", 3, 20, 109, -1)),
    vector("command", ADD_COUNTER, "add-counter-key-runs-past-message", error="string",
           raw=struct.pack("<qqii", 3, 20, 109, 4) + b"\x02\0"),
    vector("command", ADD_COUNTER, "add-counter-label-runs-past-message", error="string",
           raw=struct.pack("<qqi", 3, 20, 109) + encode_bytes(bytes.fromhex(MEMBER_KEY))
           + struct.pack("<i", 25) + b"cluster.commit_position"),
    # The counter's own bounds, checked after both fields are whole and before the length.
    vector("command", ADD_COUNTER, "add-counter-key-over-112", error="counter",
           raw=struct.pack("<qqi", 3, 20, 109) + encode_bytes(b"k" * (MAX_COUNTER_KEY + 1))
           + encode_string(COUNTER_LABEL)),
    vector("command", ADD_COUNTER, "add-counter-label-over-124", error="counter",
           raw=struct.pack("<qqi", 3, 20, 109) + encode_bytes(bytes.fromhex(MEMBER_KEY))
           + encode_string("l" * (MAX_COUNTER_LABEL + 1))),
    vector("command", ADD_COUNTER, "add-counter-label-not-utf8", error="counter",
           raw=struct.pack("<qqi", 3, 20, 109) + encode_bytes(bytes.fromhex(MEMBER_KEY))
           + encode_bytes(b"cluster\xff")),
    vector("command", ADD_COUNTER, "add-counter-order-string-before-counter", error="string",
           raw=struct.pack("<qqi", 3, 20, 109) + encode_bytes(b"k" * (MAX_COUNTER_KEY + 1))
           + struct.pack("<i", 25) + b"cluster.commit_position"),
    vector("command", ADD_COUNTER, "add-counter-order-counter-before-length", error="counter",
           raw=struct.pack("<qqi", 3, 20, 109) + encode_bytes(b"k" * (MAX_COUNTER_KEY + 1))
           + encode_string(COUNTER_LABEL) + b"\0\0\0\0"),
    vector("command", ADD_PUBLICATION, "length-trailing-bytes", error="length",
           raw=encode(COMMANDS[ADD_PUBLICATION][1],
                      dict(client_id=0, correlation_id=1, stream_id=1001, channel=IPC)) + b"\0\0\0\0"),
    vector("command", CLIENT_KEEPALIVE, "length-keepalive-trailing", error="length",
           raw=struct.pack("<qqi", 5, 9, 0)),
    vector("command", STOP_RECORDING, "stop-recording-length-trailing", error="length",
           raw=struct.pack("<qqqi", 5, 12, 0, 0)),
    vector("command", START_REPLAY, "start-replay-length-trailing", error="length",
           raw=encode(COMMANDS[START_REPLAY][1],
                      dict(client_id=5, correlation_id=13, recording_id=0, position=-1, length=-1,
                           replay_stream_id=2001, replay_channel=IPC)) + b"\0\0\0\0"),
    vector("command", STOP_REPLAY, "stop-replay-length-trailing", error="length",
           raw=struct.pack("<qqqi", 5, 14, 13, 0)),
    vector("command", TRUNCATE_RECORDING, "truncate-recording-length-trailing", error="length",
           raw=struct.pack("<qqqqi", 5, 15, 0, 4096, 0)),
    vector("command", PURGE_SEGMENTS, "purge-segments-length-trailing", error="length",
           raw=struct.pack("<qqqqi", 5, 16, 0, 134217728, 0)),
    vector("command", PURGE_RECORDING, "purge-recording-length-trailing", error="length",
           raw=struct.pack("<qqqi", 5, 17, 0, 0)),
    vector("command", REMOVE_DESTINATION, "remove-destination-length-trailing", error="length",
           raw=encode(COMMANDS[REMOVE_DESTINATION][1],
                      dict(client_id=3, correlation_id=19, registration_id=4, channel=DESTINATION)) + b"\0\0\0\0"),
    vector("command", ADD_COUNTER, "add-counter-length-trailing", error="length",
           raw=encode(COMMANDS[ADD_COUNTER][1],
                      dict(client_id=3, correlation_id=20, counter_type_id=109, key=MEMBER_KEY,
                           label=COUNTER_LABEL)) + b"\0\0\0\0"),
    vector("command", REMOVE_COUNTER, "remove-counter-length-trailing", error="length",
           raw=struct.pack("<qqqi", 3, 21, 20, 0)),
    vector("command", SYNC_RECORDING, "sync-recording-length-trailing", error="length",
           raw=struct.pack("<qqqi", 5, 24, 0, 0)),
    # Invalid events, the same checks on the client's side.
    vector("event", ON_OPERATION_SUCCESS, "event-too-short", error="too-short",
           raw=struct.pack("<i", 3)),
    vector("event", 0x0F0B, "event-unknown-type", error="type", raw=struct.pack("<q", 3)),
    vector("event", 0x1000, "event-unknown-type-between", error="type", raw=struct.pack("<q", 3)),
    vector("event", 0x1005, "event-unknown-type-cavalry-reserved", error="type",
           raw=struct.pack("<q", 3)),
    vector("event", 0x1100, "event-unknown-type-above", error="type", raw=struct.pack("<q", 3)),
    vector("event", ON_RECORDING_READY, "event-recording-ready-too-short", error="too-short",
           raw=struct.pack("<qqii", 11, 0, -1234567890, 16)),
    vector("event", ON_RECORDING_STOPPED, "event-recording-stopped-length-trailing", error="length",
           raw=struct.pack("<qqi", 0, 4096, 0)),
    vector("event", ON_REPLAY_READY, "event-replay-ready-too-short", error="too-short",
           raw=struct.pack("<qqqqi", 13, 13, 0, 4096, -1234567891)),
    vector("event", ON_REPLAY_STOPPED, "event-replay-stopped-too-short", error="too-short",
           raw=struct.pack("<qq", 13, 12288)),
    vector("event", ON_REPLAY_STOPPED, "event-replay-stopped-length-trailing", error="length",
           raw=struct.pack("<qqii", 13, 12288, 0, 0)),
    vector("event", ON_ERROR, "event-string-runs-past-message", error="string",
           raw=struct.pack("<qii", 4, 1, 8) + b"abc\0"),
    vector("event", ON_COUNTER_READY, "event-counter-ready-too-short", error="too-short",
           raw=struct.pack("<q", 20)),
    vector("event", ON_UNAVAILABLE_COUNTER, "event-unavailable-counter-length-trailing", error="length",
           raw=struct.pack("<qii", 20, 97, 0)),
    vector("event", ON_CLIENT_TIMEOUT, "event-length-trailing", error="length",
           raw=struct.pack("<qi", 5, 0)),
]


def main():
    out = Path(__file__).with_suffix(".json")
    names = [v["name"] for v in VECTORS]
    assert len(names) == len(set(names)), "vector names must be unique"
    out.write_text(json.dumps({"spec": "spec/client-protocol.md", "version": 11,
                               "generated_by": "spec/vectors/client-protocol.py",
                               "vectors": VECTORS}, indent=1) + "\n")
    print(f"wrote {out} ({len(VECTORS)} vectors)")


if __name__ == "__main__":
    main()
