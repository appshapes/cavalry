#!/usr/bin/env node
"use strict";
/**
 * The Node client's conformance runner (clients/README.md; ADR 0046, card 206): the
 * ten-minute path's shape through `clients/node`, as `conformance/python/quickstart.py` runs
 * it through `clients/python`. It checks that a package of another ABI version fails when it
 * loads the addon. Against a driver at `CAVALRY_DIR` it checks the ABI version both ways,
 * records stream 1001 on `cavalry:ipc`, publishes 1,000 messages of 64 bytes by claim and
 * commit, each carrying its index and a pattern, and reads them back through the fragment
 * handler once and in order, with the header's type, flags, version, frame length, term
 * offset and session id checked against spec/frame.md; waits for the recording to sync to
 * the stream's end and stops it; checks where a handler's exception goes, that `offer`
 * refuses what is not bytes and that a view or a header kept past its call reads as empty,
 * on stream 1003 (`edges`); checks that a reserved value beyond 2^53 reaches the handler
 * exactly, as a BigInt, on stream 1005 (`reservedValues`); does the same 1,000 over
 * `cavalry:udp` on the loopback; and
 * replays the recording onto stream 2001, each frame at the position the recording holds it
 * at, with the end reported; and checks what a subscriber is told when its stream goes
 * without an end, on stream 1010 (`imagesThatGo`). Every wait is bounded, at 10 s but for an
 * image's going, and a wait that runs out says
 * how far it got. It exits 1 with the function, the code and `cavalry_errmsg` when a call
 * failed, or with the code's name when a result code did.
 *
 * Then the report, printed and not gated, from two rounds that check one thing between
 * them. The latency round (`latency`): 100,000 messages over `cavalry:ipc` on stream 1004,
 * one at a time on this thread, each carrying the publisher's `process.hrtime.bigint()` from
 * before its commit, which the handler subtracts from the clock it reads first; the one-way
 * p50, p99, p99.99 and max, nearest rank, so ten samples lie above the p99.99. The
 * allocation round (`allocations`), last, on a turn of the event loop of its own: 10,000
 * messages on stream 1002 whose handler only counts and whose publisher copies one
 * constant, with V8's sampling heap profiler on for this round alone (`inspector`'s
 * `HeapProfiler`, the objects a collection freed included): the bytes allocated per message
 * on this side of the boundary, the client's code and the runtime's together, an unbiased
 * estimate from the samples; when `--expose-gc` is on, the bytes V8's heap kept per message
 * after a full collection; and the runtime's native side, `cavalry.buffersHeld()` and
 * `process.memoryUsage()`'s `external`, `arrayBuffers` and `rss`, before the round, after
 * it, after the collection and after one more turn of the event loop. Then, on the same
 * stream, a duty cycle of ten turns of 1,000 messages each, which fails if the Buffers Node
 * holds ever exceed two turns' worth: the rule clients/node/README.md, "The runtime's
 * queue", gives a program, that a loop lets the event loop turn. That README lists what a
 * message makes by construction. Node's standard library only (ADR 0003).
 */

const dgram = require("dgram");
const fs = require("fs");
const inspector = require("inspector");
const os = require("os");
const path = require("path");

const ROOT = path.join(__dirname, "..", "..");
const CLIENT = path.join(ROOT, "clients", "node");
const cavalry = require(CLIENT);
const { addon, constants } = cavalry;

const MESSAGES = 1000;
const LATENCY_MESSAGES = 100000;
const ALLOCATION_MESSAGES = 10000;
const DUTY_TURNS = 10;
const DUTY_BATCH = 1000;
const BODY = 64;
const STREAM = 1001;
const REPLAY_STREAM = 2001;
const WAIT_MS = 10000;
// An image goes a linger of 5 s after its stream ended (spec/client-protocol.md).
const GOING_MS = 30000;
const CODE_NAMES = new Map([
  [cavalry.NOT_CONNECTED, "NOT_CONNECTED"], [cavalry.BACK_PRESSURED, "BACK_PRESSURED"],
  [cavalry.ADMIN_ACTION, "ADMIN_ACTION"], [cavalry.CLOSED, "CLOSED"],
  [cavalry.MAX_POSITION_EXCEEDED, "MAX_POSITION_EXCEEDED"], [cavalry.ERROR, "ERROR"],
]);

function fail(what) {
  process.stderr.write(`conformance/node: ${what}\n`);
  process.exit(1);
}

function say(what) {
  process.stdout.write(`conformance/node: ${what}\n`);
}

function deadline() {
  return Date.now() + WAIT_MS;
}

function codeName(code) {
  return CODE_NAMES.has(code) ? CODE_NAMES.get(code) : String(code);
}

function errmsg() {
  return addon.cavalry_errmsg() || "";
}

function same(a, b) {
  return a.length === b.length && a.every((value, index) => value === b[index]);
}

function range(n, from = 0) {
  return Array.from({ length: n - from }, (_, i) => from + i);
}

/** What a subscription has received: the next index expected, and the frames' term ids
 * and offsets kept from the handler for the positions. */
class Receiver {
  constructor(name, subscription) {
    this.name = name;
    this.subscription = subscription;
    this.next = 0;
    this.sessionId = null;
    this.termIds = [];
    this.termOffsets = [];
    this.positions = [];
    this.constants = null;
    this.onFragment = this.onFragment.bind(this);
  }

  onFragment(body, header) {
    if (this.next >= MESSAGES) fail(`${this.name}: a fragment after all ${MESSAGES} messages`);
    const index = Number(body.readBigUInt64LE(0));
    if (index !== this.next) fail(`${this.name}: expected message ${this.next}, got ${index}`);
    if (body.length !== BODY) fail(`${this.name}: message ${index} has ${body.length} bytes, not ${BODY}`);
    for (let b = 8; b < BODY; b++) {
      if (body[b] !== ((index + b) & 0xff)) {
        fail(`${this.name}: message ${index} byte ${b} is ${body[b]}, not ${(index + b) & 0xff}`);
      }
    }
    const type = header.type;
    if (type === undefined) fail(`${this.name}: cavalry_header_values refused message ${index}'s header inside the handler`);
    // The header against spec/frame.md: a data frame, unfragmented, version 0, the body
    // plus the 32-byte header, aligned to 32 in its term.
    const { flags, version, frameLength, termOffset } = header;
    if (type !== constants.CAVALRY_FRAME_TYPE_DATA || flags !== constants.CAVALRY_FLAGS_UNFRAGMENTED || version !== 0
        || frameLength !== 32 + BODY || termOffset % 32 !== 0) {
      fail(`${this.name}: message ${index}'s header reads type ${type}, flags ${flags}, version ${version}, frame ` +
           `length ${frameLength}, term offset ${termOffset}`);
    }
    if (this.sessionId === null) {
      this.sessionId = header.sessionId;
    } else if (header.sessionId !== this.sessionId) {
      fail(`${this.name}: message ${index} from session ${header.sessionId}, the stream's is ${this.sessionId}`);
    }
    this.termIds.push(header.termId);
    this.termOffsets.push(termOffset);
    this.next += 1;
  }

  /** The constants of the image the frames came from, once a poll has read one, for the
   * positions (spec/c-abi.md, "A frame's position"); the string is copied now. */
  takeConstants() {
    if (this.constants !== null || this.sessionId === null) return;
    for (const image of this.subscription.images()) {
      if (image.sessionId === this.sessionId) {
        this.constants = image;
        return;
      }
    }
  }

  computePositions() {
    if (this.constants === null) fail(`${this.name}: no image carried session ${this.sessionId} after ${this.next} messages`);
    const c = this.constants;
    for (let i = 0; i < this.termIds.length; i++) {
      const termCount = (this.termIds[i] - c.initialTermId) | 0; // 32-bit two's complement
      this.positions.push(termCount * 2 ** c.positionBitsToShift + this.termOffsets[i]);
    }
  }

  expectNoMore() {
    const count = this.subscription.poll(this.onFragment, 16);
    if (count !== 0) fail(`${this.name}: ${count} more fragment(s) after all ${MESSAGES} messages`);
  }
}

/** A claim refused with `position`, below zero: fail at once on a code that does not pass,
 * ERROR with the ABI's error, CLOSED or MAX_POSITION_EXCEEDED, or once the round's 10 s have
 * passed, saying how far the round got; else return, to claim again. */
function refused(name, position, sent, until, total = MESSAGES) {
  if (position === cavalry.ERROR) {
    throw new cavalry.CavalryError("cavalry_publication_try_claim", addon.cavalry_errcode(), errmsg());
  }
  if (position === cavalry.CLOSED || position === cavalry.MAX_POSITION_EXCEEDED) {
    fail(`${name}: tryClaim returned ${codeName(position)} (${position}) after ${sent} of ${total} messages`);
  }
  if (Date.now() > until) {
    fail(`${name}: published ${sent} of ${total} in ${WAIT_MS / 1000} s; the last claim returned ` +
         `${codeName(position)} (${position})`);
  }
}

/** One poll of up to 16 fragments: the count, or a failure with the subscription's fault,
 * saying how far the round got. */
function pollOrFail(name, subscription, handler, received, total = MESSAGES) {
  const count = subscription.poll(handler, 16);
  if (count < 0) {
    const fault = subscription.fault();
    fail(`${name}: poll stopped on fault ${fault.code} of session ${fault.sessionId} at position ${fault.position} ` +
         `after ${received} of ${total} messages; ${errmsg()}`);
  }
  return count;
}

function writeMessage(claim, i) {
  claim.writeBigUInt64LE(BigInt(i), 0);
  for (let b = 8; b < BODY; b++) claim[b] = (i + b) & 0xff;
}

function publishAndReceive(publication, receiver) {
  let until = deadline();
  let i = 0;
  while (i < MESSAGES) {
    // The image joins on a poll; take its constants once a frame from it is read.
    pollOrFail(receiver.name, receiver.subscription, receiver.onFragment, receiver.next);
    receiver.takeConstants();
    const position = publication.tryClaim(BODY);
    if (position < 0) {
      refused(receiver.name, position, i, until);
      continue;
    }
    writeMessage(publication.claim, i);
    if (publication.commit() !== position) fail(`${receiver.name}: commit did not return the claim's position ${position}`);
    i += 1;
  }
  until = deadline();
  while (receiver.next < MESSAGES) {
    pollOrFail(receiver.name, receiver.subscription, receiver.onFragment, receiver.next);
    receiver.takeConstants();
    if (Date.now() > until) fail(`${receiver.name}: received ${receiver.next} of ${MESSAGES} in ${WAIT_MS / 1000} s`);
  }
  receiver.expectNoMore();
  receiver.computePositions();
}

/** Offer `message`, retrying a refusal that passes, NOT_CONNECTED, BACK_PRESSURED or
 * ADMIN_ACTION, for up to 10 s; the position. */
function offerOrFail(name, publication, message, sent) {
  const until = deadline();
  for (;;) {
    const position = publication.offer(message);
    if (position >= 0) return position;
    if (position === cavalry.CLOSED || position === cavalry.MAX_POSITION_EXCEEDED || position === cavalry.ERROR
        || Date.now() > until) {
      fail(`${name}: offer returned ${codeName(position)} (${position}) after ${sent} messages`);
    }
  }
}

function message(i) {
  const m = Buffer.alloc(BODY);
  m.writeBigUInt64LE(BigInt(i), 0);
  return m;
}

function indexOf(body) {
  return Number(body.readBigUInt64LE(0));
}

/** The client's edges, on stream 1003. Where a handler's exception goes
 * (clients/node/README.md, "The exception"): ten messages offered, then one poll of ten
 * whose handler throws on message 3. The ABI's poll consumes all ten, so every one must
 * reach the handler, once and in order, and poll must throw HandlerError with `fragments`
 * 10, `raised` 1 and the Error as its cause. Then a poll whose handler throws an Error on
 * one message and a string on the next: HandlerError with `raised` 2 and the Error, the
 * first, as its cause; and the reverse, a string and then an Error, with the string as
 * thrown as its cause. Then what `offer` refuses: a string, a number, a plain object and an
 * array are refused with TypeError and nothing is published. Then the lifetimes: a claim's
 * Buffer kept past its commit, and a body and a header kept past their handler call, read
 * as empty. Then the refusals of spec/c-abi.md, "Calls during a claim or a poll", which
 * leave the wrapper as they found it: a poll from inside a handler of its own subscription,
 * a second claim with one outstanding, a close from inside a handler of its own
 * subscription, which leaves the subscription open to poll and to close after the poll, and
 * a close with a claim outstanding, which releases its Buffer. */
function edges(client) {
  let name = "handler exceptions";
  const subscription = client.addSubscription("cavalry:ipc", STREAM + 2);
  const publication = client.addPublication("cavalry:ipc", STREAM + 2);
  const seen = [];
  const unexpected = () => fail(`${name}: a fragment the test did not expect, after ${seen}`);

  // A subscription takes its image on a poll, once the client's conductor has handed it
  // over, which is after the driver made it: a publication can accept an offer before
  // the subscription holds the image, and a poll then delivers nothing (cards 223, 233
  // and 235). So wait for the image first. Nothing is offered yet, so these polls deliver
  // nothing, and the one poll of ten below reads every message.
  let until = deadline();
  while (subscription.imageCount() === 0) {
    subscription.poll(unexpected, 10);
    if (Date.now() > until) fail(`${name}: the subscription held no image after ${WAIT_MS / 1000} s`);
  }
  for (let i = 0; i < 10; i++) offerOrFail(name, publication, message(i), i);

  const throwsOn3 = (body) => {
    const index = indexOf(body);
    seen.push(index);
    if (index === 3) throw new Error("message 3");
  };
  let error = null;
  try {
    subscription.poll(throwsOn3, 10);
  } catch (thrown) {
    error = thrown;
  }
  if (error === null) fail(`${name}: a handler that threw on message 3 did not make poll throw HandlerError; it saw ${seen}`);
  if (!(error instanceof cavalry.HandlerError) || !same(seen, range(10)) || error.fragments !== 10 || error.raised !== 1
      || error.undelivered !== 0 || !(error.cause instanceof Error) || error.cause.message !== "message 3") {
    fail(`${name}: the handler saw ${seen}; poll threw ${error} with fragments ${error.fragments}, raised ` +
         `${error.raised}, undelivered ${error.undelivered}, cause ${error.cause}; expected messages 0 to 9 once and in ` +
         `order, HandlerError, 10, 1, 0 and the Error`);
  }
  if (!error.message.includes("Fix the handler") || !error.message.endsWith("See clients/node/README.md#the-exception")) {
    fail(`${name}: HandlerError's message does not say what to do and where it is explained: ${error.message}`);
  }

  offerOrFail(name, publication, message(10), 10);
  offerOrFail(name, publication, message(11), 11);
  const throwsTwice = (body) => {
    const index = indexOf(body);
    seen.push(index);
    if (index === 10) throw new Error("message 10");
    throw "message 11"; // eslint-disable-line no-throw-literal
  };
  error = null;
  try {
    subscription.poll(throwsTwice, 10);
  } catch (thrown) {
    error = thrown;
  }
  if (!(error instanceof cavalry.HandlerError) || !same(seen, range(12)) || error.fragments !== 2 || error.raised !== 2
      || !(error.cause instanceof Error) || error.cause.message !== "message 10") {
    fail(`${name}: poll threw ${error} and the handler saw ${seen}; expected HandlerError with fragments 2, raised 2 ` +
         `and the first Error as its cause, and messages 0 to 11`);
  }

  // The reverse order: a string first, then an Error. The string, a value N-API cannot hold
  // a reference to at this version, must stay the cause, as thrown.
  offerOrFail(name, publication, message(12), 12);
  offerOrFail(name, publication, message(13), 13);
  const throwsStringFirst = (body) => {
    const index = indexOf(body);
    seen.push(index);
    if (index === 12) throw "message 12"; // eslint-disable-line no-throw-literal
    throw new Error("message 13");
  };
  error = null;
  try {
    subscription.poll(throwsStringFirst, 10);
  } catch (thrown) {
    error = thrown;
  }
  if (!(error instanceof cavalry.HandlerError) || !same(seen, range(14)) || error.fragments !== 2 || error.raised !== 2
      || error.undelivered !== 0 || error.cause !== "message 12") {
    fail(`${name}: poll threw ${error} with cause ${typeof (error && error.cause)} ${error && error.cause}, and the ` +
         `handler saw ${seen}; expected HandlerError with fragments 2, raised 2 and the string "message 12", the first ` +
         `thrown, as its cause, and messages 0 to 13`);
  }
  if (subscription.poll(unexpected, 10) !== 0) fail(`${name}: a fragment after all 14 messages`);
  say(`${name}: a handler that threw on message 3 of a poll of 10 saw all 10 once, in order, and poll threw ` +
      `HandlerError (fragments 10, raised 1, the Error as its cause); a handler that threw an Error and then a string ` +
      `in one poll made poll throw HandlerError with raised 2 and the Error as its cause; one that threw a string and ` +
      `then an Error, raised 2 and the string as its cause`);

  // What offer refuses: anything that is not an ArrayBuffer, a Buffer, a typed array or a
  // DataView, which the addon refuses before the ABI sees it.
  name = "offer";
  for (const notBytes of ["hello", 5, { length: 5 }, [1, 2, 3]]) {
    let position;
    try {
      position = publication.offer(notBytes);
    } catch (thrown) {
      if (thrown instanceof TypeError) continue;
      fail(`${name}: refused ${JSON.stringify(notBytes)} with ${thrown}, not a TypeError`);
    }
    fail(`${name}: took ${JSON.stringify(notBytes)} and returned ${position}; it takes bytes only`);
  }
  if (subscription.poll(unexpected, 10) !== 0) fail(`${name}: a refused offer published a fragment`);
  // A struct argument smaller than its struct, or misaligned for it, through the addon's
  // public wrappers: refused with RangeError before the ABI reads or writes past it.
  const struct = new ArrayBuffer(64);
  for (const [what, call] of [
    ["an 8-byte constants struct", () => addon.cavalry_publication_constants(publication.handle, new ArrayBuffer(8))],
    ["an 8-byte claim struct", () => addon.cavalry_buffer_claim_commit(new ArrayBuffer(8))],
    ["a claim struct at an odd address", () => addon.cavalry_buffer_claim_abort(new DataView(struct, 1, 40))],
  ]) {
    try {
      call();
    } catch (thrown) {
      if (thrown instanceof RangeError) continue;
      fail(`${name}: ${what} was refused with ${thrown}, not a RangeError`);
    }
    fail(`${name}: ${what} reached the ABI; the addon must refuse a struct argument smaller than the struct or ` +
         `misaligned for it`);
  }
  say(`${name}: a string, a number, an object and an array were refused with TypeError and nothing was published; ` +
      `struct arguments smaller than their struct or misaligned for it were refused with RangeError`);

  // A Buffer or a header kept past its call, on purpose: the claim's Buffer is detached by
  // its commit, the body's by the trampoline once the handler has returned, so each reads
  // as empty below, a write to it throws, and nothing reaches the log.
  name = "lifetimes";
  until = deadline();
  let position;
  for (;;) {
    position = publication.tryClaim(BODY);
    if (position >= 0) break;
    refused(name, position, 14, until);
  }
  const view = publication.claim;
  view.writeBigUInt64LE(14n, 0);
  publication.commit();
  if (view.length !== 0) fail(`${name}: a claim's Buffer still has ${view.length} bytes after its commit`);
  try {
    view.writeUInt32LE(1, 0);
    fail(`${name}: a claim's Buffer written after its commit`);
  } catch (thrown) {
    if (!(thrown instanceof RangeError)) fail(`${name}: a write to a committed claim's Buffer threw ${thrown}, not a RangeError`);
  }
  const kept = [];
  const keeps = (body, header) => kept.push([body, header, header.sessionId, header.sessionId]);
  until = deadline();
  while (kept.length === 0) {
    pollOrFail(name, subscription, keeps, 0, 1);
    if (Date.now() > until) fail(`${name}: message 14 did not arrive in ${WAIT_MS / 1000} s`);
  }
  const [body, header, sessionId, again] = kept[0];
  if (typeof sessionId !== "number" || sessionId !== again) {
    fail(`${name}: two reads of header.sessionId in one handler call gave ${sessionId} and ${again}; expected the ` +
         `one number the addon reads once per fragment`);
  }
  if (body.length !== 0 || body[0] !== undefined) fail(`${name}: a body read after its handler call has ${body.length} bytes`);
  if (header.sessionId !== undefined || header.frameLength !== undefined) {
    fail(`${name}: a header read after its handler call gave session ${header.sessionId}, frame length ${header.frameLength}`);
  }
  say(`${name}: a claim's Buffer read as empty after its commit and a write to it threw RangeError, a body read as ` +
      `empty after its handler call, a header read after the call gave undefined, and header.sessionId gave the ` +
      `one number on each read`);

  // Calls the ABI refuses during a poll or a claim leave the wrapper as they found it
  // (spec/c-abi.md, "Calls during a claim or a poll").
  name = "refusals";
  for (let i = 15; i < 18; i++) offerOrFail(name, publication, message(i), i);
  const outer = [];
  const nested = [];
  const nestedHandler = () => fail(`${name}: a poll from inside a handler of the same subscription delivered a fragment`);
  // The subscription's images, asked for from inside its own handler, after the poll from
  // inside it, so that the thread's last error is that poll's: the ABI refuses the count
  // there, and the list and the image at an index are each that refusal, with the count's
  // own message, and no empty array and no null (work item 468).
  const listed = [];
  const outerHandler = (fragment) => {
    outer.push(indexOf(fragment));
    nested.push([subscription.poll(nestedHandler, 10), addon.cavalry_errcode()]);
    for (const ask of [() => subscription.images(), () => subscription.imageAtIndex(0)]) {
      try {
        const answered = ask(); // asked before the count, whose own refusal would set the same error
        listed.push([subscription.imageCount(), `answered ${JSON.stringify(answered)}`, 0, false]);
      } catch (refusedList) {
        listed.push([subscription.imageCount(), refusedList.fn, refusedList.code,
          String(refusedList.message).includes("cavalry_subscription_image_count refused (polling)")]);
      }
    }
  };
  until = deadline();
  while (outer.length < 3) {
    pollOrFail(name, subscription, outerHandler, outer.length, 3);
    if (Date.now() > until) fail(`${name}: received messages ${outer} of 15 to 17 in ${WAIT_MS / 1000} s`);
  }
  if (!same(outer, [15, 16, 17]) || nested.length !== 3
      || !nested.every(([result, code]) => result === -1 && code === constants.CAVALRY_ERR_POLLING)) {
    fail(`${name}: the outer handler saw ${outer} and the polls from inside it returned (result, code) ` +
         `${JSON.stringify(nested)}; expected messages 15 to 17, and -1 with CAVALRY_ERR_POLLING ` +
         `(${constants.CAVALRY_ERR_POLLING}) each time`);
  }
  if (listed.length !== 6 || !listed.every(([count, fn, code, own]) => count === -1 &&
      fn === "cavalry_subscription_image_count" && code === constants.CAVALRY_ERR_POLLING && own)) {
    fail(`${name}: the image count, the list of images and the image at index 0, asked for from inside the handler, ` +
         `gave ${JSON.stringify(listed)}; expected -1 and a CavalryError of cavalry_subscription_image_count with ` +
         `CAVALRY_ERR_POLLING and that call's own message, twice in each of the three handler calls`);
  }
  if (subscription.images().length !== subscription.imageCount() || subscription.imageCount() < 1 ||
      subscription.imageAtIndex(0) === null || subscription.imageAtIndex(subscription.imageCount()) !== null) {
    fail(`${name}: after the poll the subscription lists ${subscription.images().length} images and counts ` +
         `${subscription.imageCount()}, with an image at index 0 and none past the count expected`);
  }
  const keptImage = subscription.imageAtIndex(0);
  goodImage(name, "an image just taken", keptImage);

  until = deadline();
  for (;;) {
    position = publication.tryClaim(BODY);
    if (position >= 0) break;
    refused(name, position, 18, until);
  }
  const first = publication.claim;
  first.writeBigUInt64LE(18n, 0);
  const secondClaim = publication.tryClaim(BODY);
  const code = addon.cavalry_errcode();
  if (secondClaim !== cavalry.ERROR || code !== constants.CAVALRY_ERR_CLAIM_OUTSTANDING || publication.claim !== first) {
    fail(`${name}: a tryClaim with a claim outstanding returned ${codeName(secondClaim)} with error ${code}, and claim ` +
         `is ${publication.claim}; expected ERROR with CAVALRY_ERR_CLAIM_OUTSTANDING and the outstanding claim's Buffer`);
  }
  if (publication.commit() !== position || publication.claim !== null) {
    fail(`${name}: the outstanding claim's commit did not return its position ${position} and release its Buffer`);
  }
  if (first.length !== 0) fail(`${name}: a claim's Buffer still has ${first.length} bytes after its commit, past a refused second claim`);
  const received = [];
  const index = (fragment) => received.push(indexOf(fragment));
  until = deadline();
  while (received.length === 0) {
    pollOrFail(name, subscription, index, 18, 19);
    if (Date.now() > until) fail(`${name}: message 18 did not arrive in ${WAIT_MS / 1000} s`);
  }
  if (!same(received, [18])) fail(`${name}: received ${received} for the claim committed past a refused one; expected message 18`);

  // A close from inside a handler of the subscription's own poll: the ABI refuses it with -1
  // and CAVALRY_ERR_POLLING and the subscription stays open, so the wrapper throws
  // CavalryError in the handler and keeps its handle. poll throws HandlerError with that
  // error as its cause, the next message still arrives, and a close after the poll closes it.
  offerOrFail(name, publication, message(19), 19);
  offerOrFail(name, publication, message(20), 20);
  const closing = [];
  const closesInside = (fragment) => {
    closing.push(indexOf(fragment));
    if (closing.length === 1) subscription.close();
  };
  let refusedClose = null;
  until = deadline();
  while (closing.length === 0) {
    try {
      pollOrFail(name, subscription, closesInside, 19, 21);
    } catch (thrown) {
      refusedClose = thrown;
    }
    if (Date.now() > until) fail(`${name}: message 19 did not arrive in ${WAIT_MS / 1000} s`);
  }
  const closeCause = refusedClose === null ? null : refusedClose.cause;
  if (!(refusedClose instanceof cavalry.HandlerError) || refusedClose.raised !== 1 || refusedClose.undelivered !== 0
      || !(closeCause instanceof cavalry.CavalryError) || closeCause.fn !== "cavalry_subscription_close"
      || closeCause.code !== constants.CAVALRY_ERR_POLLING) {
    fail(`${name}: a close from inside the handler made poll throw ${refusedClose} with cause ${closeCause}; expected ` +
         `HandlerError with raised 1 and, as its cause, CavalryError of cavalry_subscription_close with ` +
         `CAVALRY_ERR_POLLING (${constants.CAVALRY_ERR_POLLING})`);
  }
  if (subscription.handle === null || subscription.isClosed) {
    fail(`${name}: a close the ABI refused from inside the handler left the handle ${subscription.handle} and isClosed ` +
         `${subscription.isClosed}; expected the subscription open, as the ABI leaves it`);
  }
  until = deadline();
  while (closing.length < 2) {
    pollOrFail(name, subscription, closesInside, 19 + closing.length, 21);
    if (Date.now() > until) fail(`${name}: message 20 did not arrive after the refused close in ${WAIT_MS / 1000} s`);
  }
  if (!same(closing, [19, 20])) fail(`${name}: received ${closing} around the refused close; expected messages 19 and 20`);

  until = deadline();
  for (;;) {
    position = publication.tryClaim(BODY);
    if (position >= 0) break;
    refused(name, position, 21, until);
  }
  const outstanding = publication.claim;
  publication.close();
  if (publication.claim !== null) fail(`${name}: the publication's close left claim ${publication.claim}`);
  if (outstanding.length !== 0) fail(`${name}: a claim's Buffer still has ${outstanding.length} bytes after its publication's close`);
  // The close zeroed the claim struct: the claim's calls after it hand the ABI a struct
  // that names no publication, each -1 with CAVALRY_ERR_NO_CLAIM, and no read of the
  // handle the close freed (spec/c-abi.md, "Which claim a struct names").
  const afterClose = [];
  afterClose.push(["commit", publication.commit(), addon.cavalry_errcode()]);
  afterClose.push(["abort", publication.abort(), addon.cavalry_errcode()]);
  afterClose.push(["setReservedValue", publication.setReservedValue(1n), addon.cavalry_errcode()]);
  for (const [call, result, code] of afterClose) {
    if (result !== -1 || code !== constants.CAVALRY_ERR_NO_CLAIM) {
      fail(`${name}: ${call} after the publication's close returned ${result} with error ${code}; expected -1 with ` +
           `CAVALRY_ERR_NO_CLAIM (${constants.CAVALRY_ERR_NO_CLAIM}), since the close zeroed the claim struct`);
    }
  }
  pollOrFail(name, subscription, unexpected, 21, 21); // the close aborted the claim: padding, never a fragment
  // An image is good until its subscription's next poll or close (spec/c-abi.md, "Lifetimes";
  // work item 922): the polls since ended the one kept above, and the close ends the last.
  const lastImage = subscription.imageAtIndex(0);
  goodImage(name, "an image taken after the polls", lastImage);
  refusedImage(name, "after the polls and a new list", keptImage);
  subscription.close();
  if (subscription.handle !== null) fail(`${name}: the close after the poll left the handle ${subscription.handle}`);
  refusedImage(name, "after the subscription's close", lastImage);
  // After its own close the wrapper hands the ABI a null handle, the other place where the
  // ABI refuses a subscription's images: the count is -1, and the list and the image at an
  // index each throw that refusal, CAVALRY_ERR_NULL, with no empty array and no null (work
  // item 468; a runner asks since work item 477).
  const closed = [subscription.imageCount()];
  for (const ask of [() => subscription.images(), () => subscription.imageAtIndex(0)]) {
    try {
      closed.push(`answered ${JSON.stringify(ask())}`);
    } catch (refusedClosed) {
      closed.push(`${refusedClosed.fn} ${refusedClosed.code}`);
    }
  }
  const refusedClosed = `cavalry_subscription_image_count ${constants.CAVALRY_ERR_NULL}`;
  if (closed.length !== 3 || closed[0] !== -1 || closed[1] !== refusedClosed || closed[2] !== refusedClosed) {
    fail(`${name}: after the subscription's close its image count, its list of images and its image at an index ` +
         `gave ${JSON.stringify(closed)}; expected -1, and a CavalryError of cavalry_subscription_image_count with ` +
         `CAVALRY_ERR_NULL (${constants.CAVALRY_ERR_NULL}) for each of the other two`);
  }
  say(`${name}: a poll from inside a handler of its own subscription returned -1 with CAVALRY_ERR_POLLING, the ` +
      `image count there was -1 and the list of images and the image at an index each threw CavalryError with ` +
      `that code, and the ` +
      `outer handler saw messages 15 to 17; a tryClaim with a claim outstanding returned ERROR with ` +
      `CAVALRY_ERR_CLAIM_OUTSTANDING, claim stayed the first Buffer and its commit released it; a close from inside a ` +
      `handler of its own subscription was refused with CAVALRY_ERR_POLLING, poll threw HandlerError with that ` +
      `CavalryError as its cause, the subscription stayed open, message 20 still arrived and the close after the poll ` +
      `closed it; a close with a claim outstanding released its Buffer; after the subscription's close its image ` +
      `count was -1 and the list of images and the image at an index each threw CavalryError with CAVALRY_ERR_NULL; an ` +
      `image kept past a poll and a new list, and one kept past the close, threw CavalryError with CAVALRY_ERR_NULL ` +
      `and the client's own words for both of its reads`);
}

/** Both reads of an image that is good: each answers. */
function goodImage(name, what, image) {
  const [position, ended] = [image.position(), image.isEndOfStream];
  if (!(position >= 0) || typeof ended !== "boolean") {
    fail(`${name}: ${what} is at ${position} and isEndOfStream is ${ended}; expected a position and a boolean`);
  }
}

/** Both reads of an image that was kept too long: each throws the client's own CavalryError,
 * whose words are not the library's, so the library was not called. */
function refusedImage(name, when, image) {
  for (const [fn, read] of [["cavalry_image_position", () => image.position()],
                            ["cavalry_image_is_end_of_stream", () => image.isEndOfStream]]) {
    let gave;
    try {
      gave = `answered ${read()}`;
    } catch (refusal) {
      if (refusal instanceof cavalry.CavalryError && refusal.fn === fn && refusal.code === constants.CAVALRY_ERR_NULL &&
          refusal.abiMessage.startsWith("the image was taken before ")) continue;
      gave = `threw ${refusal}`;
    }
    fail(`${name}: ${fn} of a kept image, ${when}, ${gave}; expected the client's CavalryError with CAVALRY_ERR_NULL`);
  }
}

/** The reserved value, on stream 1005: any int64 a publisher sets reaches the handler
 * exactly, as the field of a delivered frame must (spec/c-abi.md,
 * `cavalry_header_values_frame_t`), beyond the 2^53 a number holds. Two claims, each with
 * its index in the body: the first sets `2n ** 62n + 1n`, the second `-(2n ** 63n)`, the
 * int64's least. The handler must read each as the BigInt set, `===`. Then a BigInt outside
 * the int64 range, `2n ** 63n`, is refused with RangeError before the ABI sees it, and the
 * claim it was meant for is aborted, which leaves padding and no fragment. */
function reservedValues(client) {
  const name = "reserved value";
  const subscription = client.addSubscription("cavalry:ipc", STREAM + 4);
  const publication = client.addPublication("cavalry:ipc", STREAM + 4);
  const values = [2n ** 62n + 1n, -(2n ** 63n)];
  const received = [];
  const onFragment = (body, header) => received.push([indexOf(body), header.reservedValue]);
  const claim = (sent) => {
    const until = deadline();
    for (;;) {
      pollOrFail(name, subscription, onFragment, received.length, values.length); // the image joins on a poll
      const position = publication.tryClaim(BODY);
      if (position >= 0) return position;
      refused(name, position, sent, until, values.length);
    }
  };
  for (let i = 0; i < values.length; i++) {
    const position = claim(i);
    publication.claim.writeBigUInt64LE(BigInt(i), 0);
    const set = publication.setReservedValue(values[i]);
    if (set !== 0) {
      fail(`${name}: setReservedValue(${values[i]}n) returned ${set} with error ${addon.cavalry_errcode()}: ${errmsg()}`);
    }
    if (publication.commit() !== position) fail(`${name}: commit did not return the claim's position ${position}`);
  }
  const until = deadline();
  while (received.length < values.length) {
    pollOrFail(name, subscription, onFragment, received.length, values.length);
    if (Date.now() > until) fail(`${name}: received ${received.length} of ${values.length} in ${WAIT_MS / 1000} s`);
  }
  for (let i = 0; i < values.length; i++) {
    const [index, value] = received[i];
    if (index !== i || typeof value !== "bigint" || value !== values[i]) {
      fail(`${name}: message ${index} carried reservedValue ${String(value)} (${typeof value}); expected message ${i} ` +
           `with the BigInt ${values[i]}n its publisher set, exactly`);
    }
  }

  const outOfRange = 2n ** 63n;
  const position = claim(values.length);
  let refusal = null;
  try {
    publication.setReservedValue(outOfRange);
  } catch (thrown) {
    refusal = thrown;
  }
  if (!(refusal instanceof RangeError)) {
    fail(`${name}: setReservedValue(${outOfRange}n), outside the int64 range, ${refusal === null ? "was taken" : `threw ${refusal}`}; ` +
         `expected a RangeError before the ABI sees it`);
  }
  if (publication.abort() !== position) fail(`${name}: the abort did not return the claim's position ${position}`);
  if (subscription.poll(onFragment, 10) !== 0 || received.length !== values.length) {
    fail(`${name}: an aborted claim delivered a fragment`);
  }
  publication.close();
  subscription.close();
  say(`${name}: the handler read ${values.map((v) => `${v}n`).join(" and ")} as the BigInts their publisher set, ` +
      `exactly; setReservedValue(${outOfRange}n), outside the int64 range, was refused with RangeError`);
}

/** The latency round, for the report: 100,000 messages over cavalry:ipc on stream 1004, one
 * at a time on this thread. The publisher writes `process.hrtime.bigint()` into the claim
 * just before its commit; the handler reads the clock first and keeps the difference. The
 * profiler is off, and the round does not return to the event loop. {latencies, held}: the
 * latencies, in arrival order, and the Buffers the round left Node holding at its end. */
function latency(client) {
  const name = "the latency round";
  const subscription = client.addSubscription("cavalry:ipc", STREAM + 3);
  const publication = client.addPublication("cavalry:ipc", STREAM + 3);
  const heldBefore = cavalry.buffersHeld();
  const latencies = new Float64Array(LATENCY_MESSAGES);
  let received = 0;
  const onFragment = (body) => {
    const now = process.hrtime.bigint();
    latencies[received] = Number(now - body.readBigUInt64LE(0));
    received += 1;
  };
  let until = deadline();
  for (let i = 0; i < LATENCY_MESSAGES; i++) {
    for (;;) {
      const position = publication.tryClaim(BODY);
      if (position >= 0) break;
      refused(name, position, i, until, LATENCY_MESSAGES);
      pollOrFail(name, subscription, onFragment, received, LATENCY_MESSAGES); // the image joins on a poll
    }
    publication.claim.writeBigUInt64LE(process.hrtime.bigint(), 0);
    publication.commit();
    while (received <= i) {
      pollOrFail(name, subscription, onFragment, received, LATENCY_MESSAGES);
      if (Date.now() > until) {
        fail(`${name}: received ${received} of ${LATENCY_MESSAGES}; message ${i} did not arrive in ${WAIT_MS / 1000} s`);
      }
    }
    until = deadline(); // 10 s for each message, outside the interval it measures
  }
  if (subscription.poll(onFragment, 16) !== 0) fail(`${name}: a fragment after all ${LATENCY_MESSAGES} messages`);
  const held = cavalry.buffersHeld() - heldBefore;
  publication.close();
  subscription.close();
  return { latencies, held };
}

/** The allocation round, for the report: 10,000 messages over cavalry:ipc on stream 1002
 * whose handler only counts and whose publisher copies one constant, so that the checks'
 * objects are not in the count, with V8's sampling heap profiler on for this round alone,
 * the objects a collection freed included, and a full collection before and after when
 * `--expose-gc` is on. main runs it last, on a turn of the event loop of its own, so that
 * the runtime's queue of native frees the earlier rounds filled has drained. The counts
 * are read in this order, so that the profile, the large object the profiler returns, is
 * not in the kept count: the collection, `process.memoryUsage()` (`before`), the profiler
 * on; the round; `process.memoryUsage()` (`after`), the collection, `process.memoryUsage()`
 * (`collected`), the profiler off; then one turn of the event loop (`setImmediate`), the
 * collection, and `process.memoryUsage()` (`turned`). Each reading carries
 * `cavalry.buffersHeld()` too. V8's profiler and `heapUsed` count V8's heap; Node frees
 * what it allocates natively for each external Buffer only when its event loop turns
 * (clients/node/README.md, "The runtime's queue"), which `buffersHeld` counts exactly and
 * `external`, `arrayBuffers` and `rss` show as far as each can. Then dutyCycle on the same
 * stream. Calls `done` with {measured, sampledBytes, before, after, collected, turned,
 * duty}, `collected` null and the collections skipped without --expose-gc. */
function allocations(client, done) {
  const name = "the allocation round";
  const subscription = client.addSubscription("cavalry:ipc", STREAM + 1);
  const publication = client.addPublication("cavalry:ipc", STREAM + 1);
  let received = 0;
  const count = () => { received += 1; };
  const constant = Buffer.from(range(BODY));
  let until = deadline();
  for (;;) {
    pollOrFail(name, subscription, count, received, ALLOCATION_MESSAGES);
    const position = publication.tryClaim(BODY);
    if (position >= 0) break;
    refused(name, position, 0, until, ALLOCATION_MESSAGES);
  }
  constant.copy(publication.claim);
  publication.commit();
  let sent = 1;
  pollOrFail(name, subscription, count, received, ALLOCATION_MESSAGES);

  const session = new inspector.Session();
  session.connect();
  const post = (method, params) => {
    let out = null;
    session.post(method, params, (error, result) => {
      if (error) fail(`${name}: ${method}: ${error.message}`);
      out = result === undefined ? {} : result;
    });
    if (out === null) fail(`${name}: ${method} did not answer within the call`);
    return out;
  };
  const collect = typeof global.gc === "function" ? global.gc : null;
  if (collect) collect();
  const before = reading();
  post("HeapProfiler.startSampling", { samplingInterval: 64, includeObjectsCollectedByMajorGC: true,
                                       includeObjectsCollectedByMinorGC: true });
  const receivedBefore = received;
  until = deadline();
  while (sent < ALLOCATION_MESSAGES) {
    const position = publication.tryClaim(BODY);
    if (position >= 0) {
      constant.copy(publication.claim);
      publication.commit();
      sent += 1;
    } else {
      refused(name, position, sent, until, ALLOCATION_MESSAGES);
    }
    pollOrFail(name, subscription, count, received, ALLOCATION_MESSAGES);
  }
  while (received < ALLOCATION_MESSAGES) {
    pollOrFail(name, subscription, count, received, ALLOCATION_MESSAGES);
    if (Date.now() > until) fail(`${name}: received ${received} of ${ALLOCATION_MESSAGES} in ${WAIT_MS / 1000} s`);
  }
  const after = reading();
  let collected = null;
  if (collect) {
    collect();
    collected = reading();
  }
  const { profile } = post("HeapProfiler.stopSampling"); // last: the profile it returns is a large object
  session.disconnect();

  const measured = ALLOCATION_MESSAGES - receivedBefore;
  let sampledBytes = 0;
  const walk = (node) => {
    sampledBytes += node.selfSize;
    for (const child of node.children) walk(child);
  };
  walk(profile.head);
  if (subscription.poll(count, 16) !== 0) fail(`${name}: a fragment after all ${ALLOCATION_MESSAGES} messages`);
  setImmediate(guarded(() => {
    if (collect) collect();
    const turned = reading();
    dutyCycle(subscription, publication, (duty) => {
      publication.close();
      subscription.close();
      done({ measured, sampledBytes, before, after, collected, turned, duty });
    });
  }));
}

/** `process.memoryUsage()` and, as `held`, `cavalry.buffersHeld()`: the Buffers, received
 * bodies and claims' views, whose native objects Node has not freed yet. */
function reading() {
  return { ...process.memoryUsage(), held: cavalry.buffersHeld() };
}

/** The rule of clients/node/README.md, "The runtime's queue", shown on the allocation
 * round's stream: DUTY_TURNS turns of the event loop, each sending and receiving
 * DUTY_BATCH messages and then returning to the loop with `setImmediate`, as a program's
 * duty cycle would. The Buffers Node holds are read at the start and at the end of each
 * turn. The round fails if they ever exceed two turns' worth, 4 × DUTY_BATCH, which a loop
 * whose turns freed nothing would pass by its third turn. Calls `done` with {turns, batch,
 * atStart, atEnd}. */
function dutyCycle(subscription, publication, done) {
  const name = "the runtime's queue";
  const total = DUTY_TURNS * DUTY_BATCH;
  const atStart = [];
  const atEnd = [];
  let sent = 0;
  let received = 0;
  const count = () => { received += 1; };
  const turn = guarded(() => {
    atStart.push(cavalry.buffersHeld());
    const until = deadline();
    const target = sent + DUTY_BATCH;
    while (sent < target) {
      const position = publication.tryClaim(BODY);
      if (position >= 0) {
        publication.claim.fill(7);
        publication.commit();
        sent += 1;
      } else {
        refused(name, position, sent, until, total);
      }
      pollOrFail(name, subscription, count, received, total);
    }
    while (received < sent) {
      pollOrFail(name, subscription, count, received, total);
      if (Date.now() > until) fail(`${name}: received ${received} of ${sent} in ${WAIT_MS / 1000} s`);
    }
    atEnd.push(cavalry.buffersHeld());
    if (atStart.length < DUTY_TURNS) {
      setImmediate(turn);
      return;
    }
    const most = Math.max(...atStart, ...atEnd);
    if (most > 4 * DUTY_BATCH) {
      fail(`${name}: a loop that returned to the event loop after each ${withCommas(DUTY_BATCH)} messages held ` +
           `${withCommas(most)} Buffers, more than two turns' worth (${withCommas(4 * DUTY_BATCH)}): at the start of ` +
           `its ${DUTY_TURNS} turns ${atStart.join(", ")}, at their end ${atEnd.join(", ")}; Node did not free them ` +
           `when its event loop turned (clients/node/README.md, "The runtime's queue")`);
    }
    done({ turns: DUTY_TURNS, batch: DUTY_BATCH, atStart, atEnd });
  });
  setImmediate(turn);
}

/** The nearest-rank percentile `parts / whole` of sorted values: the smallest value with at
 * least that share of the values at or below it, and how many values lie above it. */
function percentile(sorted, parts, whole) {
  const rank = Math.max(1, Math.ceil(sorted.length * parts / whole));
  return [sorted[rank - 1], sorted.length - rank];
}

function withCommas(n) {
  return Math.round(n).toLocaleString("en-US");
}

/** The load-time check (spec/c-abi.md, "Versions and what a reader rejects"): a package whose
 * ABI_VERSION is not the library's fails when it is required, before any other function,
 * with CavalryError naming both numbers. The package is the committed index.js with its
 * version one higher, required from a directory of its own whose build/Release holds a
 * link to the checkout's addon, where the copy's loadAddon looks, as
 * conformance/python/quickstart.py patches `_abi.CAVALRY_ABI_VERSION`. */
function refusedAtLoad() {
  const version = cavalry.ABI_VERSION;
  const source = fs.readFileSync(path.join(CLIENT, "index.js"), "utf8");
  const checkouts = 'path.join(__dirname, "build", "Release", name)';
  const bumped = source
    .replace(/^const ABI_VERSION = (\d+);$/m, (_, found) => `const ABI_VERSION = ${Number(found) + 1};`);
  if (bumped === source || !bumped.includes(`const ABI_VERSION = ${version + 1};`) || !bumped.includes(checkouts)) {
    fail("could not make a package of the next ABI version from clients/node/index.js; keep its `const ABI_VERSION` " +
         "line and loadAddon's search of build/Release beside it as the generator writes them, so this check can " +
         "find them");
  }
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "cavalry-node-abi-"));
  let refusal = null;
  try {
    fs.writeFileSync(path.join(dir, "index.js"), bumped);
    fs.mkdirSync(path.join(dir, "build", "Release"), { recursive: true });
    fs.symlinkSync(path.join(CLIENT, "build", "Release", "cavalry_addon.node"),
                   path.join(dir, "build", "Release", "cavalry_addon.node"));
    try {
      require(path.join(dir, "index.js"));
    } catch (thrown) {
      refusal = thrown;
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
  if (refusal === null) fail(`a package of ABI version ${version + 1} loaded a library of version ${version}`);
  if (refusal.name !== "CavalryError" || refusal.code !== constants.CAVALRY_ERR_ABI_VERSION
      || !refusal.message.includes(`is ABI version ${version} and`)
      || !refusal.message.includes(`from a header of ABI version ${version + 1};`)) {
    fail(`a package of ABI version ${version + 1} was refused with ${refusal}; expected CavalryError with ` +
         `CAVALRY_ERR_ABI_VERSION naming both versions`);
  }
  say(`ABI version: a package of version ${version + 1} was refused when required: ${refusal.message}`);
}

function freeUdpPort(callback) {
  const socket = dgram.createSocket("udp4");
  socket.bind(0, "127.0.0.1", () => {
    const { port } = socket.address();
    socket.close(() => callback(port));
  });
}

/** The faults a poll stops on, as spec/vectors/c-abi.json gives their codes: the
 * package maps each, 123, an image the driver could not make, among them (ADR 0190). */
function faultCodes() {
  const defines = JSON.parse(fs.readFileSync(path.join(ROOT, "spec", "vectors", "c-abi.json"), "utf8")).defines;
  const names = ["CAVALRY_ERR_FAULT_IMAGE", "CAVALRY_ERR_FAULT_IMAGES_FULL", "CAVALRY_ERR_FAULT_CLOSED",
                 "CAVALRY_ERR_FAULT_IMAGE_REFUSED", "CAVALRY_ERR_FAULT_IMAGE_UNREAD",
                 "CAVALRY_ERR_FAULT_IMAGE_END_NOT_SEEN"];
  for (const name of names) {
    if (constants[name] !== defines[name]) {
      fail(`${name} is ${constants[name]} in the package and ${defines[name]} in spec/vectors/c-abi.json`);
    }
  }
  say(`fault codes: ${names.map((name) => defines[name]).join(", ")}, as spec/vectors/c-abi.json gives them`);
}

/** Writes an impossible tail into the log of a publication that is open and still: a term id
 * that fits no term (spec/log-buffer.md, "Tail counters"). The metadata page is the file's
 * last 4,096 bytes; tail counter 0 is the active one while the first term is. */
function damageTheTail(file) {
  const log = fs.openSync(file, "r+");
  const page = fs.fstatSync(log).size - 4096;
  const [magic, termCount, tail] = [Buffer.alloc(8), Buffer.alloc(4), Buffer.alloc(8)];
  fs.readSync(log, magic, 0, 8, page);
  fs.readSync(log, termCount, 0, 4, page + 512);
  if (magic.toString("latin1") !== "CVLYLOGB" || termCount.readInt32LE(0) !== 0) {
    fail(`images that go: ${file} has the magic ${magic.toString("hex")} and the active term count ` +
         `${termCount.readInt32LE(0)}; expected a log in its first term`);
  }
  fs.readSync(log, tail, 0, 8, page + 128);
  tail.writeBigUInt64LE(BigInt.asUintN(64, tail.readBigUInt64LE(0) + (7n << 32n)), 0);
  fs.writeSync(log, tail, 0, 8, page + 128);
  fs.closeSync(log);
}

/** Polls with `limit` until a poll stops on a fault, and returns what the subscriber was
 * told, in the words a program acts on. An image that is gone after a poll with no fault was
 * read to its end (spec/client-protocol.md, "An image that goes"): here it was not. */
function told(who, subscription, limit) {
  const unexpected = (body) => fail(`images that go: ${who} was handed a message of ${body.length} bytes; expected none`);
  const until = Date.now() + GOING_MS;
  while (subscription.poll(unexpected, limit) >= 0) {
    if (subscription.imageCount() === 0) {
      fail(`images that go: ${who} was told nothing when its image went, as of a stream that was read to its end`);
    }
    if (Date.now() > until) fail(`images that go: ${who}'s image did not go in ${GOING_MS / 1000} s`);
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 1);
  }
  const fault = subscription.fault();
  const reason = fault.code === constants.CAVALRY_ERR_FAULT_IMAGE_END_NOT_SEEN ? "all read, no end seen" :
    fault.code === constants.CAVALRY_ERR_FAULT_IMAGE_UNREAD ? "messages left unread" : `fault ${fault.code}`;
  // Once: the next poll stops on nothing, and the image is out of the subscription.
  const [again, after, images] = [subscription.poll(unexpected, limit), subscription.fault(), subscription.imageCount()];
  if (again !== 0 || after.code !== 0 || images !== 0) {
    fail(`images that go: ${who}'s poll after the fault returned ${again} with fault ${after.code} and ${images} ` +
         `image(s); expected 0, no fault and no image`);
  }
  return `${reason}, session ${fault.sessionId}, position ${fault.position}`;
}

/** What a subscriber is told when its image goes and its stream did not end whole
 * (spec/client-protocol.md, "An image that goes"; work item 929): 125 when it had read every
 * message and no end was seen, 124 when messages were left unread. The round makes both with
 * one damaged tail, since the driver tells no end of such a stream: one subscriber has read
 * all three messages and the other the first alone. */
function imagesThatGo(client) {
  const name = "images that go";
  const publications = path.join(client.dir, "publications");
  const reader = client.addSubscription("cavalry:ipc", STREAM + 9);
  const behind = client.addSubscription("cavalry:ipc", STREAM + 9);
  const otherSub = client.addSubscription("cavalry:ipc", STREAM + 10);
  const otherPub = client.addPublication("cavalry:ipc", STREAM + 10);
  const before = new Set(fs.readdirSync(publications));
  const publication = client.addPublication("cavalry:ipc", STREAM + 9);
  const logs = fs.readdirSync(publications).filter((file) => !before.has(file));
  if (logs.length !== 1) fail(`${name}: adding a publication made ${JSON.stringify(logs)}; expected one log`);
  const ends = range(3).map((i) => offerOrFail(name, publication, message(i), i));
  let sessionId;
  const read = (who, subscription, expected) => {
    const got = [];
    const until = deadline();
    while (got.length < expected.length) {
      const count = subscription.poll((body, header) => {
        got.push(indexOf(body));
        sessionId = header.sessionId;
      }, expected.length - got.length);
      if (count < 0) fail(`${name}: ${who}'s poll stopped on fault ${subscription.fault().code}: ${errmsg()}`);
      if (Date.now() > until) fail(`${name}: ${who} read ${got.length} of ${expected.length} in ${WAIT_MS / 1000} s`);
    }
    if (!same(got, expected)) fail(`${name}: ${who} read ${JSON.stringify(got)}; expected ${JSON.stringify(expected)}`);
  };
  read("the one behind", behind, [0]);
  read("the reader", reader, [0, 1, 2]);

  damageTheTail(path.join(publications, logs[0]));
  // The one behind is asked second and with a limit of 0, which applies what the driver said
  // and reads nothing: a poll that read on would read the two messages it has left.
  for (const [who, subscription, limit, expected] of [
    ["the reader", reader, 16, `all read, no end seen, session ${sessionId}, position ${ends[2]}`],
    ["the one behind", behind, 0, `messages left unread, session ${sessionId}, position ${ends[0]}`]]) {
    const was = told(who, subscription, limit);
    if (was !== expected) fail(`${name}: ${who} was told: ${was}; expected: ${expected}`);
  }

  // The client and its other streams go on.
  offerOrFail(name, otherPub, message(9), 0);
  read("another stream's subscriber", otherSub, [9]);
  for (const handle of [publication, reader, behind, otherPub, otherSub]) handle.close();
  say(`${name}: after a damaged tail the subscriber that had read all three messages was told ` +
      `CAVALRY_ERR_FAULT_IMAGE_END_NOT_SEEN at position ${ends[2]}, and the one that had read one of them ` +
      `CAVALRY_ERR_FAULT_IMAGE_UNREAD at position ${ends[0]}, each once; another stream of the client went on`);
}

function main(udpPort) {
  refusedAtLoad();
  faultCodes();

  // What a reader rejects, both ways: another version is refused with the code, and the
  // package's own version is not.
  const [mismatch, context] = addon.cavalry_context_init_v(cavalry.ABI_VERSION + 1);
  if (mismatch === 0 || addon.cavalry_errcode() !== constants.CAVALRY_ERR_ABI_VERSION) {
    if (context !== null) addon.cavalry_context_close(context);
    fail("a mismatched ABI version was not refused with CAVALRY_ERR_ABI_VERSION");
  }
  if (cavalry.abiVersion() !== cavalry.ABI_VERSION) {
    fail(`the library's ABI version is ${cavalry.abiVersion()}, the package's ${cavalry.ABI_VERSION}`);
  }

  const client = new cavalry.Client();
  let latencies;
  try {
    say(`client ${client.clientId} on ${client.dir}, library ${cavalry.version()}, ABI version ${cavalry.abiVersion()}`);

    // 1. Record the stream, then publish 1,000 messages over cavalry:ipc and read them
    // back, once and in order.
    const ipcSub = client.addSubscription("cavalry:ipc", STREAM);
    const ipcPub = client.addPublication("cavalry:ipc", STREAM);
    const recording = client.startRecording("cavalry:ipc", STREAM); // the publication first: it records a live one
    const ipc = new Receiver("cavalry:ipc", ipcSub);
    publishAndReceive(ipcPub, ipc);
    const end = ipcPub.position();
    say(`${MESSAGES} messages over cavalry:ipc by session ${ipc.sessionId} received once, in order; the stream ends at ${end}`);
    let until = deadline();
    while (recording.syncedPosition() < end) {
      if (Date.now() > until) fail(`the recording synced ${recording.syncedPosition()} of ${end} in ${WAIT_MS / 1000} s`);
    }
    client.stopRecording(recording.recordingId);
    const recordingId = recording.recordingId;
    recording.close();

    // A number that is no integer its parameter holds never reaches the ABI (work item 460;
    // clients/node/README.md, "What it must never do"). N-API's own conversions would read a
    // NaN or an infinity as 0, drop a fraction, hold a number past int64 to the nearest int64
    // and keep the low 32 bits of a stream id: the truncate at NaN would cut the stopped
    // recording to nothing and the one at 96.5 after its first frame, and the replay of step
    // 3, which reads all of it at its positions, would end there. Each call is refused with
    // the parameter's name, what to pass and the README's section.
    let refusals = 0;
    for (const [what, parameter, kind, call] of [
      ["a truncate at NaN", "position", RangeError, () => client.truncateRecording(recordingId, NaN)],
      ["a truncate at 96.5", "position", RangeError, () => client.truncateRecording(recordingId, 96.5)],
      ["a truncate at 2 ** 64 + 96", "position", RangeError, () => client.truncateRecording(recordingId, 2 ** 64 + 96)],
      ["a truncate at a BigInt past int64", "position", RangeError,
        () => client.truncateRecording(recordingId, 2n ** 64n + 96n)],
      ["a truncate at a string", "position", TypeError, () => client.truncateRecording(recordingId, "96")],
      ["a purge of the segments below Infinity", "newStartPosition", RangeError,
        () => client.purgeSegments(recordingId, Infinity)],
      ["a purge of recording NaN", "recordingId", RangeError, () => client.purgeRecording(NaN)],
      ["a purge of a recording whose id has a fraction", "recordingId", RangeError,
        () => client.purgeRecording(recordingId + 0.5)],
      ["a subscription to stream 2 ** 32 + its id", "streamId", RangeError,
        () => client.addSubscription("cavalry:ipc", 2 ** 32 + STREAM)],
      ["a subscription to a stream id with a fraction", "streamId", RangeError,
        () => client.addSubscription("cavalry:ipc", STREAM + 0.5)],
      ["a subscription to a stream id that is a BigInt", "streamId", TypeError,
        () => client.addSubscription("cavalry:ipc", BigInt(STREAM))],
      ["a poll with a fragment limit of 1.5", "fragmentLimit", RangeError, () => ipcSub.poll(() => {}, 1.5)],
      ["a poll with a fragment limit below zero", "fragmentLimit", RangeError, () => ipcSub.poll(() => {}, -1)],
      ["a claim of NaN bytes", "length", RangeError, () => ipcPub.tryClaim(NaN)],
      ["a claim of a length below zero", "length", RangeError, () => ipcPub.tryClaim(-1)],
      ["a poll with a BigInt fragment limit below zero", "fragmentLimit", RangeError, () => ipcSub.poll(() => {}, -1n)],
      // A typed array of a kind the addon does not name: its length in bytes would be a
      // guess, and for a Float16Array the guess was four times its bytes. Node has it from 24.
      ...(typeof Float16Array === "function"
        ? [["an offer of a Float16Array", "message", TypeError, () => ipcPub.offer(new Float16Array(5))]] : [])]) {
      let answered;
      try {
        answered = call();
      } catch (refused) {
        if (!(refused instanceof kind) || !refused.message.startsWith(`${parameter}: `) ||
            !refused.message.endsWith("see clients/node/README.md#what-it-must-never-do")) {
          fail(`${what} was refused with ${refused}, not with a ${kind.name} that names ${parameter} and the ` +
               `README's section`);
        }
        refusals++;
        continue;
      }
      fail(`${what} was not refused before the ABI was called: it answered ${answered}`);
    }
    // The ends of a range are in it: a stream id at each end of int32 is added, and closed.
    // And a count may be a BigInt: every message was read, so the poll takes nothing.
    for (const streamId of [2 ** 31 - 1, -(2 ** 31)]) client.addSubscription("cavalry:ipc", streamId).close();
    const taken = ipcSub.poll(() => fail("a poll after every message was read handed a fragment over"), 1n);
    if (taken !== 0) fail(`a poll with a fragment limit of 1n returned ${taken}, not 0`);
    ipcPub.close();
    say(`${refusals} calls refused before the ABI was called, each with its parameter's name: truncates, purges and ` +
        "adds whose position, recording id or stream id is a number its parameter does not hold, a BigInt past " +
        "int64, a string and a BigInt for a stream id, polls and claims with a count that is no integer from 0" +
        (typeof Float16Array === "function" ? ", and an offer of a Float16Array" : "") +
        "; a stream id at each end of int32 was added, and a poll took a BigInt for its fragment limit");

    edges(client);
    reservedValues(client);

    // The report's latency round, which checks nothing else; its allocation round runs last.
    const round = latency(client);
    latencies = { sorted: round.latencies.sort(), held: round.held };

    // 2. The same 1,000 over cavalry:udp on the loopback.
    const udpChannel = `cavalry:udp?endpoint=127.0.0.1:${udpPort}`;
    const udpSub = client.addSubscription(udpChannel, STREAM);
    const udpPub = client.addPublication(udpChannel, STREAM);
    const udp = new Receiver(udpChannel, udpSub);
    publishAndReceive(udpPub, udp);
    say(`${MESSAGES} messages over ${udpChannel} by session ${udp.sessionId} received once, in order, from ` +
        `${udp.constants.sourceIdentity}`);
    udpPub.close();
    udpSub.close();

    // 3. Replay the recording onto stream 2001: the same checks, each frame at the
    // position the recording holds it at (ADR 0030), and the end reported.
    const replaySub = client.addSubscription("cavalry:ipc", REPLAY_STREAM);
    const replay = client.startReplay(recordingId, constants.CAVALRY_NULL_POSITION, constants.CAVALRY_NULL_LENGTH,
                                      REPLAY_STREAM, "cavalry:ipc");
    const replayed = new Receiver("replay", replaySub);
    until = deadline();
    let endedAt;
    let reason;
    for (;;) {
      pollOrFail("replay", replaySub, replayed.onFragment, replayed.next);
      replayed.takeConstants();
      const state = replay.ended();
      endedAt = state.position;
      reason = state.reason;
      if (replayed.next >= MESSAGES && state.ended) break;
      if (Date.now() > until) {
        if (state.ended) {
          fail(`replayed ${replayed.next} of ${MESSAGES} in ${WAIT_MS / 1000} s; the replay ended at ${endedAt} with reason ${reason}`);
        }
        fail(`replayed ${replayed.next} of ${MESSAGES} in ${WAIT_MS / 1000} s; the replay has not ended, at position ${replay.position()}`);
      }
    }
    replayed.expectNoMore();
    replayed.computePositions();
    if (endedAt !== end || reason !== constants.CAVALRY_REPLAY_STOP_ENDED) {
      fail(`the replay ended at ${endedAt} with reason ${reason}, not at ${end} with ${constants.CAVALRY_REPLAY_STOP_ENDED}`);
    }
    for (let i = 0; i < MESSAGES; i++) {
      if (replayed.positions[i] !== ipc.positions[i]) {
        fail(`message ${i} replayed at ${replayed.positions[i]}, recorded at ${ipc.positions[i]}`);
      }
    }
    say(`${MESSAGES} messages replayed on stream ${REPLAY_STREAM} at the positions the recording holds them, ended at ${endedAt}`);
    replay.close();
    replaySub.close();
    ipcSub.close();

    // This driver hosts no cluster member, so it has no committed log to open: null, and no
    // error (spec/c-abi.md, version 2). The log beside a member is
    // conformance/node/committed_log.js's round.
    if (client.committedLog(0) !== null) fail("a driver that hosts no cluster member gave a committed log");
    say("no committed log on a driver that hosts no cluster member");

    imagesThatGo(client);
  } catch (thrown) {
    client.close();
    throw thrown;
  }

  // The allocation round, on a turn of the event loop of its own: the earlier rounds'
  // messages left the native frees of their external Buffers queued for the turn.
  setImmediate(guarded(() => allocations(client, (allocation) => {
    stateFreed(client, () => {
      client.close();
      report(latencies, allocation);
      say("ok");
    });
  })));
}

/** A closed subscription's state goes with it: the addon's state holds the subscription's
 * Header by a weak reference, so once the program drops a closed Subscription, a collection
 * frees the Header and the external that holds the state, whose finalizer frees the state
 * (clients/node/README.md, "The call-back, by construction"). A subscription on stream 1006
 * is added, closed and dropped, with a WeakRef to its Header and to its state. After a turn
 * of the event loop, which ends a WeakRef's hold on its target, and a full collection, both
 * must be gone. Needs --expose-gc, which run.sh passes. */
function stateFreed(client, done) {
  const name = "a subscription's state";
  const collect = typeof global.gc === "function" ? global.gc : null;
  if (collect === null) {
    say(`${name}: not checked; run with --expose-gc`);
    done();
    return;
  }
  let subscription = client.addSubscription("cavalry:ipc", STREAM + 5);
  const header = new WeakRef(subscription._header);
  const state = new WeakRef(subscription._state);
  subscription.close();
  subscription = null;
  setImmediate(guarded(() => {
    collect();
    const held = [["Header", header], ["state", state]].filter(([, ref]) => ref.deref() !== undefined);
    if (held.length > 0) {
      fail(`${name}: a subscription closed and dropped still had its ${held.map(([what]) => what).join(" and ")} ` +
           `after a turn of the event loop and a full collection; something the addon keeps roots the Header, and ` +
           `with it the state`);
    }
    say(`${name}: a subscription closed and dropped had its Header and its state freed by a full collection`);
    done();
  }));
}

/** The report, which nothing gates but the duty cycle's bound: the laptop's or the
 * runner's cost of this side of the boundary (clients/node/README.md, "The runtime's side
 * of the boundary"). `latencies` is {sorted, held}, `allocation` what allocations gives. */
function report(latencies, allocation) {
  const { sorted, held } = latencies;
  const [p50] = percentile(sorted, 50, 100);
  const [p99] = percentile(sorted, 99, 100);
  const [p9999, above] = percentile(sorted, 9999, 10000);
  say(`report: one-way latency over ${withCommas(sorted.length)} cavalry:ipc messages, one at a time on one thread, ` +
      `the profiler off, nearest rank: p50 ${withCommas(p50)} ns, p99 ${withCommas(p99)} ns, p99.99 ${withCommas(p9999)} ns ` +
      `(${above} samples above it), max ${withCommas(sorted[sorted.length - 1])} ns; the round, which did not return to ` +
      `the event loop, left ${withCommas(held)} Buffers held at its end`);
  const { measured, sampledBytes, before, after, collected, turned, duty } = allocation;
  const perMessage = (key, at) => {
    const bytes = (at[key] - before[key]) / measured;
    return `${bytes >= 0 ? "+" : ""}${bytes.toFixed(1)}`;
  };
  const kept = collected === null ? "the bytes kept after a collection not read, run with --expose-gc" :
    `${((collected.heapUsed - before.heapUsed) / measured).toFixed(1)} bytes of V8's heap kept per message after a full collection ` +
    `(process.memoryUsage().heapUsed ${withCommas(before.heapUsed)} before, ${withCommas(after.heapUsed)} after the ` +
    `round, ${withCommas(collected.heapUsed)} after the collection, nothing read between)`;
  say(`report: allocations per message, this side of the boundary, over ${withCommas(measured)} messages whose handler ` +
      `counts and whose publisher copies a constant: ${(sampledBytes / measured).toFixed(1)} bytes allocated (V8's ` +
      `sampling heap profiler at 64 bytes, an unbiased estimate, the objects a collection freed included); ${kept}`);
  const readings = [["after the round", after], ["after a full collection", collected],
                    ["after one turn of the event loop and a collection", turned]].filter(([, at]) => at !== null);
  const native = ["external", "arrayBuffers", "rss"].map((key) =>
    `${key} ${withCommas(before[key])} bytes before, then ` +
    readings.map(([when, at]) => `${withCommas(at[key])} ${when} (${perMessage(key, at)} per message)`).join(", "));
  say(`report: the runtime's native side over the same ${withCommas(measured)} messages, which V8's profiler does not ` +
      `see: the Buffers Node had not freed (cavalry.buffersHeld()) ${withCommas(before.held)} before, then ` +
      `${readings.map(([when, at]) => `${withCommas(at.held)} ${when}`).join(", ")}; process.memoryUsage() ` +
      `${native.join("; ")}`);
  say(`report: the runtime's queue: a loop that returned to the event loop after each ${withCommas(duty.batch)} ` +
      `messages held ${duty.atStart.join(", ")} Buffers at the start of its ${duty.turns} turns and ` +
      `${duty.atEnd.join(", ")} at their end, at most ${withCommas(Math.max(...duty.atStart, ...duty.atEnd))}; the ` +
      `round above, which did not return to the loop for ${withCommas(measured)} messages, held ${withCommas(after.held)}`);
}

/** `fn`, with the runner's report of what it throws: the function, the code and the ABI's
 * message for CavalryError, the message for HandlerError, anything else as Node reports it. */
function guarded(fn) {
  return (...args) => {
    try {
      fn(...args);
    } catch (thrown) {
      if (thrown instanceof cavalry.CavalryError) fail(`${thrown.fn} failed with error ${thrown.code}: ${thrown.abiMessage}`);
      if (thrown instanceof cavalry.HandlerError) fail(`a poll threw HandlerError: ${thrown.message}`);
      throw thrown;
    }
  };
}

freeUdpPort(guarded(main));
