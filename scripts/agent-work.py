#!/usr/bin/env python3
"""Say whether a commit's tree holds work of an app's, the agent on GitHub's or
Dependabot's, that is not on `master` (ADR 0228). Run it before a branch's run on `kip`:
a person reads such work first, whatever name the commit has that brought it there.

    python3 scripts/agent-work.py                 # HEAD of the repository you stand in
    python3 scripts/agent-work.py <commit>
    python3 scripts/agent-work.py <commit> <remote>   # where origin is not GitHub's

The authors of a branch's own commits do not tell: a session can squash the work of
another pull request, or copy it as a patch, into a commit of its own. So this searches by
content, in every pull request there has been and in every branch on origin. It fetches
them with `master` into `refs/agent-work/` of this repository, takes every line that a
commit of an app's added in any of them, and prints those that stand in the commit's tree
and that `master` has not, by commit and file. What `master` had where the commit left it
has landed too, and is left out.

A commit is an app's when `[bot]` stands in the name or the email of its author or of its
committer: an app that amends a person's commit leaves the person as its author.

What it cannot see, so that its silence is a sign and no proof:
- a line that somebody changed after the app wrote it, if only by a space within it;
- a line under 12 characters without its margins, which too many files hold by chance;
- a line that `master` has in any file, which an app put in a new place;
- what an app took away, and where a symbolic link leads;
- work that is on no branch of origin and in no pull request as it stands now: one that
  was pushed over since, or that somebody was handed in another way.

It can also name a line that stands there by chance, or that a person wrote first and an
app moved. Read what it prints.

Exits 0 when it found none, 1 when it found some, 2 when it could not look.

Python 3.9 standard library (ADR 0003).
"""

import subprocess
import sys

SHORTEST = 12
WORK = "refs/agent-work/origin"
PULLS = f"{WORK}/pull"
MASTER = "refs/agent-work/master"
MARK = "\x01commit "


def git(*arguments):
    """What a git command printed. A byte that is not UTF-8 is kept as it is."""
    done = subprocess.run(["git", *arguments], capture_output=True)
    if done.returncode != 0:
        said = done.stderr.decode("utf-8", "replace").strip().split("\n")[0]
        raise RuntimeError(f"git {arguments[0]} failed: {said}")
    return done.stdout.decode("utf-8", "surrogateescape")


def lines_of(tree):
    """Every line of a tree's files that is long enough to tell, without its margins.
    Each option here takes the place of a setting of the user's or of an attribute of a
    file's that would change what is printed, and make the search find nothing."""
    text = git("grep", "-h", "--text", "--no-line-number", "--no-column", "--no-color",
               "--no-heading", "--no-break", "--basic-regexp", "-e", "", tree, "--", ":/")
    return {line.strip() for line in text.split("\n") if len(line.strip()) >= SHORTEST}


def work_of_apps(log, candidates):
    """Reads `git log -p` and gives, for each commit of an app's that added a line of
    `candidates`, its subject and those lines by file."""
    found = {}
    commit, path, in_hunk = None, None, False
    for line in log.split("\n"):
        if line.startswith(MARK):
            sha, name, date, people, subject = line[len(MARK):].split("\x02", 4)
            commit = (sha, name, date, subject) if "[bot]" in people else None
            path, in_hunk = None, False
        elif commit is None:
            continue
        elif line.startswith("diff --git "):
            path, in_hunk = None, False
        elif line.startswith("+++ ") and not in_hunk:
            path = line[4:].split("\t")[0]
            path = path[2:] if path.startswith("b/") else path
        elif line.startswith("@@"):
            in_hunk = True
        elif in_hunk and line.startswith("+") and line[1:].strip() in candidates:
            files = found.setdefault(commit, {})
            kept = files.setdefault(path, [])
            if line[1:].strip() not in kept:
                kept.append(line[1:].strip())
    return found


def look(commit, remote="origin"):
    """The work of apps' in a commit's tree that is not on `master`."""
    tree = git("rev-parse", "--verify", f"{commit}^{{commit}}").strip()
    git("fetch", "--quiet", "--no-tags", remote, f"+refs/heads/master:{MASTER}",
        f"+refs/heads/*:{WORK}/heads/*", f"+refs/pull/*/head:{PULLS}/*")
    if not git("for-each-ref", "--count=1", PULLS).strip():
        raise RuntimeError(f"{remote} gave no pull request: name GitHub's repository as the "
                           "second argument")
    left_master_at = git("merge-base", tree, MASTER).strip()
    candidates = lines_of(tree) - lines_of(MASTER) - lines_of(left_master_at)
    form = f"--format={MARK}%H%x02%an%x02%ad%x02%an %ae %cn %ce%x02%s"
    log = git("log", "-p", "--remerge-diff", "--text", "--no-textconv", "--no-ext-diff",
              "--no-relative", "--encoding=UTF-8", "--no-color",
              "--src-prefix=a/", "--dst-prefix=b/", "--unified=0",
              "--date=short", form, tree, f"--glob={WORK}/*", "--not", MASTER)
    return tree, work_of_apps(log, candidates)


def main(arguments):
    """Looks, prints what it found and gives the exit code."""
    if len(arguments) > 2 or any(a.startswith("-") for a in arguments):
        print("usage: python3 scripts/agent-work.py [<commit> [<remote>]]", file=sys.stderr)
        return 2
    try:
        tree, found = look(*(arguments or ["HEAD"]))
    except (RuntimeError, OSError) as error:
        print(f"agent-work: could not look: {error}", file=sys.stderr)
        print("agent-work: start no run on this. Give a commit that is in this "
              "repository, and as the second argument GitHub's where `origin` is another", file=sys.stderr)
        return 2
    if not found:
        print(f"agent-work: {tree[:8]} holds no line that an app wrote and master has not")
        return 0
    for (sha, name, date, subject), files in sorted(found.items(), key=lambda f: f[0][2]):
        print(f"{sha[:8]} {name} {date} {subject}")
        for path, lines in sorted(files.items(), key=lambda f: str(f[0])):
            print(f"  {path}: {len(lines)} lines, the first: {lines[0][:80]!r}")
    total = len({line for files in found.values() for lines in files.values() for line in lines})
    print(f"agent-work: {tree[:8]} holds {total} lines that an app wrote and master has not, "
          f"from {len(found)} commits: a person reads those before this runs on `kip`, and "
          "the work item says who read which (ADR 0228)")
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
