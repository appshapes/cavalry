- [Before you stop a member](docs/how-to/run-a-cluster.md#before-you-stop-a-member) says
  what to ask before a voter of a cluster is stopped. A member whose log was cut at its
  end votes like any other, and no sign shows it reliably, so the stop of another member
  can lose a committed entry. The section names what is a reason to suspect such a cut
  and what is none. The steps of an upgrade, of a promotion and of the other pages that
  stop a member link to it.
- Where a member has not heard every voter, `cavalry doctor` says to start those that do not
  run, but none whose log was cut at its end or may have been, and to restart none that runs.
  The refusal that sends a member to a new log directory says the same of a stopped member.
