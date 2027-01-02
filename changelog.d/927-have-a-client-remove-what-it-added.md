- A client now removes every publication and subscription that it added and that no handle
  can remove: one closed while the command ring was full, one whose add gave up after the
  response timeout and was registered later, and a publication whose log did not open.
  Before, each stayed with the driver until the client closed. A publication did not end for
  its subscribers, and a subscription stopped its stream for every other reader once the
  window was used ([ADR 0236](docs/decisions/0236-have-a-client-remove-what-it-added-and-no-handle-can-remove.md)).
