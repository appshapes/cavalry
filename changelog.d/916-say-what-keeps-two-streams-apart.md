- The texts of the cluster session now say that each open session needs a response channel
  of its own: two sessions with two clusters on one channel take each other's replies. The
  specification also says what tells two senders apart, and how a program on another host
  sees where a replay's image begins. Before a new cluster starts at the addresses of an
  old one, stop the old one's clients and wait 40 s, as the how-to guides now say
  ([ADR 0230](docs/decisions/0230-give-each-cluster-session-a-response-channel-of-its-own.md)).
