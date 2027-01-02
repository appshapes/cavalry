- The position of a replay, `Replay::position` in Rust and its like in the C ABI and the
  five clients, is never the value of another counter. A replay that had ended could
  report one while its client had not yet read that it ended, more than 1 s after the end,
  as in a process that was stopped for a while. Until the client has read the end, the call
  returns the last position it read from the replay's own counter.
