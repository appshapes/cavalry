# Security

How to report a vulnerability in Cavalry: a flaw that lets someone read, change or
stop what they should not.

## Report it privately

Do not open an issue. Anyone can read an issue.

1. Open https://github.com/appshapes/cavalry/security/advisories/new, which is the
   repository's **Security** tab, then **Report a vulnerability**. You need a GitHub
   account.
2. Say what the flaw lets someone do, and how. Include:
   - the version of each part you ran: `cavalry --version` for the driver, and the
     client's version
     ([Report a problem](docs/how-to/report-a-problem.md), step 1, has the command
     for each client);
   - the platform: the operating system and its version, and the CPU;
   - the steps or the program that shows the flaw, as small as you can make them.
3. Submit it. Only you and the repository's maintainers can read the report. The
   maintainers answer in the report itself, and you can add to it there.

## What is not a vulnerability in 0.1.0

Cavalry 0.1.0 states these as limits, in the README's list "What 0.1.0 does not
have" ([README](README.md)):

- The transport is neither encrypted nor authenticated. A process that reaches a
  host's UDP port can send to a subscriber there, and one on the network path can
  read what a publication sends.
- The driver makes its directory and files with the modes the user's umask leaves.
  Under the common umask 022, every user of a Linux host can read every stream in
  `/dev/shm/cavalry-<user>`.

A report that shows one of these doing more than the README says is a
vulnerability. Report it as above.

## Any other problem

A bug that is not a vulnerability goes in a public issue:
[Report a problem](docs/how-to/report-a-problem.md) says what to put in it.
