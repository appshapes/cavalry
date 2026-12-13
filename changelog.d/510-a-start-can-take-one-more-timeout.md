- [Run a cluster of three members](docs/how-to/run-a-cluster.md) now says that about
  1 start in 100 takes one leader heartbeat timeout more, about 11 s. An election after
  a lost leader can take about 21 s in place of 11 s. In both, a follower handed a log
  image of a term its leader gave up waits out the timeout and then elects again, and
  nothing is lost. The fix follows the beta
  ([ADR 0187](docs/decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md);
  work item 510).
