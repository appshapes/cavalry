# Sourced by each client runner's run.sh: `. conformance/committed-log-round.sh`.
#
# committed_log_round <runner> <round> <cluster directory> <command> [<argument>...]
#
# Runs a client's committed log round, named <round> in what it prints, beside one of
# the three members a runner's run.sh started under <cluster directory> as member-0,
# member-1 and member-2. It asks conformance/log-member.sh for the member and the
# recording that holds that member's log, then runs <command> [<argument>...] with three
# more arguments: the member's driver directory, the member's id and the recording's id.
# <command> may be a shell function of the runner's, since this file is sourced.
#
# The member log-member.sh chooses can change after the choice. A later term that makes
# the member catch up through a replay gives position 0 to another of its recordings
# (ADR 0103), and the round, which opens the log at 0, then finds that recording and
# refuses it: "the log is member <m>'s recording <r2>, not member <m>'s recording <r>".
# Every client's round makes that check before it polls or writes anything, so running
# the round again is safe. A refusal of that shape, naming the chosen member, makes this
# function choose again: at most three rounds in all, so the gate stays bounded.
#
# The round runs again only when the new choice differs from the refused one. A member
# writes its file of its log's recordings before it names a recording, and replaces the
# file whole (spec/cluster.md, "The log's recordings"), and its recording ids only grow.
# So once the member's log has moved, its file never again shows the refused recording
# as its live recording from 0, and log-member.sh cannot choose the same member and
# recording again. When it does, the member's own file still says the refused recording
# holds position 0: the round's open named another recording, which is the client's
# error or the core's, not a moved log, and this function fails at once.
#
# Any other failure of the round fails at once, a refusal that names another member
# among them: the round would have opened a log that is not the chosen member's.
# Returns 0 when a round passes and 1 otherwise, after printing what the members said.
committed_log_round() {
    local runner=$1 round=$2 cluster=$3
    shift 3
    local try chosen member recording said status refused=
    for try in 1 2 3; do
        chosen=$(conformance/log-member.sh "$cluster") || {
            echo "conformance/$runner: no member holds its log in one recording; the members said:" >&2
            cat "$cluster"/member-*.out >&2 || true
            return 1
        }
        read -r member recording <<<"$chosen"
        if [ "$member $recording" = "$refused" ]; then
            echo "conformance/$runner: $round refused member $member's recording $recording, and the member's file of its log's recordings still names that recording as its log at 0, so the log did not move: the round's open named another recording, which is the client's error or the core's (CommittedLog::open, crates/cavalry-client/src/committed_log.rs), not a moved log (conformance/README.md, on log-member.sh); the members said:" >&2
            cat "$cluster"/member-*.out >&2 || true
            return 1
        fi
        echo "conformance/$runner: run $round beside member $member, recording $recording (round $try of at most 3)"
        # The round's standard error is kept, to be read for the refusal below, and printed
        # once the round has ended; its standard output goes through as it is written.
        status=0
        { said=$("$@" "$cluster/member-$member" "$member" "$recording" 2>&1 1>&3 3>&-) || status=$?; } 3>&1
        [ -z "$said" ] || printf '%s\n' "$said" >&2
        [ "$status" -ne 0 ] || return 0
        case $said in
            *"the log is member $member's recording "*", not member $member's recording $recording"*)
                echo "conformance/$runner: $round refused member $member's recording $recording as another of the member's recordings; a later term may have moved the member's log after the choice" >&2
                refused="$member $recording"
                [ "$try" -eq 3 ] || echo "conformance/$runner: choosing again; the same member and recording again would mean the log did not move" >&2
                ;;
            *)
                echo "conformance/$runner: $round failed beside member $member; the members said:" >&2
                cat "$cluster"/member-*.out >&2 || true
                return 1
                ;;
        esac
    done
    echo "conformance/$runner: $round found its member's log moved to another recording in three rounds out of three; the members said:" >&2
    cat "$cluster"/member-*.out >&2 || true
    return 1
}
