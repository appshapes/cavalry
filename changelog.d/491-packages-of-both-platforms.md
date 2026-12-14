- The .NET client's pack takes `CavalryNatives`, a directory of each platform's library
  under its runtime identifier, and packs every one of them into `runtimes/`, as a
  release does ([The .NET client](clients/dotnet/README.md)).
- The JVM, .NET and Node package scripts each have `gather <natives> <directory>`, which
  packs one package that holds the Linux and the macOS native files, and every package
  script has `check <package>`, which runs the README's example from that package on this
  platform against a running driver. A release publishes those packages, checked on each
  platform; no release is published yet
  ([ADR 0198](docs/decisions/0198-release-from-a-tag-through-one-approval-and-read-every-registry-before-each-publish.md)).
