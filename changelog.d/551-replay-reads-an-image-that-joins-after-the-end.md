- `cavalry replay` no longer ends with nothing read when it sees the replay's end before
  the replay's image has joined its subscription, which a short replay did about once
  in three runs of the upgrade gate on CI. It now reads the end before it polls, as
  `CommittedLog` does, and an unread replay's message says whether the image joined
  and went or never joined
  ([Replay a recording](docs/how-to/replay-a-recording.md#when-it-does-not-work)).
