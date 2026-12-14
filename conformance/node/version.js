#!/usr/bin/env node
/*
 * The Node client's version round (spec/client-protocol.md, "Which driver a client works
 * with"; ADR 0194): a client meets a driver it cannot work with as an error.
 * conformance/version-round.sh starts a driver, writes another version into its counters
 * file and runs this program, once for a driver of an older build and once for a client of
 * an older build.
 *
 *     version.js <the version written> <the counters file's own version>
 *
 * The program makes a `cavalry.Client` on the driver at CAVALRY_DIR. It expects
 * `cavalry.CavalryError` from `cavalry_init` with code CAVALRY_ERR_COUNTERS, 109, and the
 * core's words for the side that is older and for what to do, and prints the refusal. A
 * failed check prints what failed and exits 1. Node's standard library only (ADR 0003).
 */
"use strict";

const path = require("path");

const cavalry = require(path.join(__dirname, "..", "..", "clients", "node"));
const { constants } = cavalry;

function fail(what) {
  process.stderr.write(`conformance/node: version round: ${what}\n`);
  process.exit(1);
}

// The core's words for a counters file of version `written` read by a program of version
// `own` (cavalry-shm, `CountersError::Version`).
function expectedWords(written, own) {
  const first = `version ${written}, this program reads version ${own}`;
  if (written < own) {
    return [first, "the driver of this directory is of an older build of Cavalry than this program",
      "start them from this program's build, the driver first"];
  }
  return [first, "this program is of an older build of Cavalry than the driver of this directory",
    "start them from the driver's build, the driver first"];
}

function main() {
  const args = process.argv.slice(2);
  if (args.length !== 2 || !args.every((arg) => /^[0-9]+$/.test(arg))) {
    fail("usage: version.js <the version written> <the counters file's own version>");
  }
  const [written, own] = args.map(Number);
  if (written === own) {
    fail(`the version written, ${written}, is the file's own: nothing to refuse`);
  }
  let client;
  try {
    client = new cavalry.Client();
  } catch (error) {
    if (!(error instanceof cavalry.CavalryError)) {
      fail(`the client threw ${error}, not a CavalryError`);
    }
    if (error.code !== constants.CAVALRY_ERR_COUNTERS) {
      fail(`${error.fn} failed with error ${error.code}: ${error.abiMessage}; expected ` +
        `CAVALRY_ERR_COUNTERS, ${constants.CAVALRY_ERR_COUNTERS}`);
    }
    for (const words of expectedWords(written, own)) {
      if (!error.abiMessage.includes(words)) {
        fail(`${error.fn}'s message does not say "${words}": ${error.abiMessage}`);
      }
    }
    process.stdout.write(`conformance/node: version round: a counters file of version ${written}: ` +
      `${error.fn} failed with error ${error.code}: ${error.abiMessage}\n`);
    return;
  }
  client.close();
  fail(`a client attached to a driver whose counters file is of version ${written}; this ` +
    `client reads version ${own}`);
}

main();
