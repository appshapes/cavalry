- The .NET client now has a package a program adds: `AppShapes.Cavalry`, a NuGet
  package that holds the shared library under `runtimes/<rid>/native/`, so a program
  that uses it needs no checkout and no Rust toolchain. `dotnet pack
  clients/dotnet/Cavalry.csproj` with `-p:CavalryNativeLibrary=<path>` and
  `-p:CavalryRid=<rid>` builds it from a checkout with nothing from a package registry.
  No package is published yet
  ([The package](clients/dotnet/README.md#the-package);
  [ADR 0166](docs/decisions/0166-carry-the-native-library-inside-a-clients-package-and-look-for-it-there-first.md)).
- The .NET client now looks for the shared library first in the directories the
  runtime lists for native libraries, where a restored package puts it, then at
  `CAVALRY_FFI_LIBRARY`, then in the checkout it sits in. A `CAVALRY_FFI_LIBRARY` that
  is a path with no file at it is now the client's error, not a failure of the loader.
  The error for a library that is found nowhere names every path that was tried and
  what to do.
- `just package` also packs the .NET client's package, restores it from a folder into
  a new project outside the checkout and runs the client README's example there, then
  shows that the same package without its library fails. On Linux it runs at the
  floor, glibc 2.28, with the host's .NET SDK.
