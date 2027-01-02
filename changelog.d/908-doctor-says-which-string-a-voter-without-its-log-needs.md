- `cavalry doctor` says which of the two members strings a voter starts with when it loses
  its log directory while a standby's mark is changed. `WARN cluster-leader-standby` is new:
  the voter follows a leader that its own string marks a standby, and could help to elect a
  leader that lacks a committed entry. `WARN cluster-voters` says when such a voter has to
  wait before it starts with the newest string. See [Promote a standby to a
  voter](docs/how-to/promote-a-standby.md).
