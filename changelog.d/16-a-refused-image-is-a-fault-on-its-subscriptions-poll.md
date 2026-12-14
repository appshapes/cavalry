- A subscription is now told when the driver could not make one of its images: its
  next poll returns `Fault::ImageRefused`, `image-refused`, with how many images were
  refused since the poll before and the driver's latest code. Until now the client
  dropped the driver's `error`, and that publisher's messages never reached the
  subscription with nothing said. The subscription's other images and the client go
  on. Code 10 means the driver's 2,048 images or its counters file were full. Remove
  the subscriptions and publications nobody reads, then remove the subscription and
  add it again. In the C ABI the fault is code 123, `CAVALRY_ERR_FAULT_IMAGE_REFUSED`,
  and the ABI is now version 8. The five clients have the code under their own names,
  and a program built against version 7 is refused at its first call. A cluster's
  consensus module passes a refusal over and does not stop its member. A committed
  log ends on a refusal only when its replay's image has still not joined at the
  replay's end or 5 s after the log was opened. It used to end at that moment with no
  fault, or, when another reader on the driver kept its replay playing, never. Its
  polls after that end return 0, even when the replay's image arrives later or fails
  to join. A
  cluster session's connect fails with the fault where it waited for its timeout.
  `spec/client-protocol.md` and `spec/log-buffer.md` now say which event evicts a
  client: a subscriber position out of its bound removes the client and sends `client
  timeout`
  ([ADR 0190](docs/decisions/0190-make-an-image-the-driver-refuses-a-fault-on-its-subscriptions-poll.md)).
