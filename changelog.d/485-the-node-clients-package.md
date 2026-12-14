- The Node client is now the npm package `@appshapes/cavalry`, which holds the addon
  already built for Linux on x86-64 (glibc 2.28 or later) and macOS on Apple silicon, so
  installing it runs no compiler and downloads nothing. The client looks for the addon
  first in the package, then in the checkout it sits in, and its error names both
  places. No package is published yet
  ([The package](clients/node/README.md#the-package);
  [ADR 0166](docs/decisions/0166-carry-the-native-library-inside-a-clients-package-and-look-for-it-there-first.md)).
- In a checkout, the Node client's addon is now built with `npm run build` in
  `clients/node`, not `npm install`.
- `just package` also packs the Node client's package, installs it from the tarball
  into a new project outside the checkout, runs the client README's example there, and
  shows that the same package without its addon fails.
