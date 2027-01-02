- The five clients, Python, Node, Go, Java and .NET, refuse an `Image` that a program kept
  past its subscription's next poll or close, with the client's own error. They read it
  through memory that the library may have freed, which could end the process or give a
  wrong position. Take the image again from the subscription after the poll. In Go,
  `Image.Position` and `Image.IsEndOfStream` return an error beside their value for it. See
  [each client's page](clients/README.md).
