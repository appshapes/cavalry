- A subscription is told when an image goes before its stream was read to its end. A
  poll returns `Fault::Image` with the reason `unread` or `end-not-seen`, and the
  position. Until now it was silent. A loop that ends at any fault now ends when a
  publisher's host goes: take `Fault::Image` as a report and poll on. The C ABI is at
  version 9, with the codes 124 and 125, and the five clients have them
  ([ADR 0220](docs/decisions/0220-tell-a-subscription-when-an-image-goes-before-its-stream-was-read-to-its-end.md)).
