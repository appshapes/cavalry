- The Go client now builds with `go get github.com/appshapes/cavalry/clients/go` and no
  checkout beside it, from a release's version on: a release's tag of the module holds
  the static library for Linux on x86-64 (glibc 2.28 or later) and macOS on Apple
  silicon, and the program needs Go and a C compiler alone. No tag is pushed yet
  ([The module](clients/go/README.md#the-module);
  [ADR 0193](docs/decisions/0193-hold-the-go-modules-static-libraries-in-its-release-tags-commit.md)).
- In a checkout, every `go` command for the Go client now takes `-tags
  cavalry_checkout`, which links the library `cargo` built. Without it, a guard stops
  the build with a message that names the README.
- `just package` also makes a release's tagged commit of the Go module on `HEAD`, never
  pushed to origin, and builds the client README's example from that commit's module
  alone; it shows that the module without its library fails to link.
