- A client that was killed inside a command no longer ends every other client of its host.
  The driver gives a client up only once it has read what the client had sent. A call of
  another client can still wait up to 10 s behind such a command and time out.
