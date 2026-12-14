- The JVM client now has a jar a program depends on: `com.appshapes:cavalry`, which
  holds the shared library beside the client's classes, so a program that uses it needs
  no checkout and no Rust toolchain. `python3 scripts/package-jvm.py build
  target/package` builds it from a checkout with the JDK's `javac` and `jar` alone, and
  the jar carries a generated `pom.xml`. No jar is published yet
  ([The package](clients/jvm/README.md#the-package);
  [ADR 0166](docs/decisions/0166-carry-the-native-library-inside-a-clients-package-and-look-for-it-there-first.md)).
- The JVM client now looks for the shared library first in its own jar, then at
  `CAVALRY_FFI_LIBRARY`, then in the checkout it sits in. It copies the jar's library to
  a new directory of its own under `java.io.tmpdir` and removes the copy as soon as it
  is loaded. A `java.io.tmpdir` on a filesystem mounted `noexec` is refused with an error
  that says to give another. A `CAVALRY_FFI_LIBRARY` that is a path with no file at it is
  now the client's error. The error for a library that is found nowhere names every
  place that was tried and what to do. `Abi.library()` returns the path it loaded.
- `just package` also builds the JVM client's jar, runs the client README's example
  with the jar alone on the class path outside the checkout, and shows that the same jar
  without its library fails.
