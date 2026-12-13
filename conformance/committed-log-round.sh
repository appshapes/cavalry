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
# Every client's round makes that check first, before it reads or writes anything, so
# running the round again is safe. A refusal of that shape, naming the chosen member,
# makes this function choose again: at most three rounds in all, so the gate stays
# bounded. Any other failure of the round fails at once, a refusal that names another
# member among them: the round would have opened a log that is not the chosen member's.
# Returns 0 when a round passes and 1 otherwise, after printing what the members said.
committed_log_round() {
    local runner=$1 round=$2 cluster=$3
    shift 3
    local try chosen member recording said status
    for try in 1 2 3; do
        chosen=$(conformance/log-member.sh "$cluster") || {
            echo "conformance/$runner: no member holds its log in one recording; the members said:" >&2
            cat "$cluster"/member-*.out >&2 || true
            return 1
        }
        read -r member recording <<<"$chosen"
        echo "conformance/$runner: run $round beside member $member, recording $recording (round $try of at most 3)"
        # The round's standard error is kept, to be read for the refusal below, and printed
        # once the round has ended; its standard output goes through as it is written.
        status=0
        { said=$("$@" "$cluster/member-$member" "$member" "$recording" 2>&1 1>&3 3>&-) || status=$?; } 3>&1
        [ -z "$said" ] || printf '%s\n' "$said" >&2
        [ "$status" -ne 0 ] || return 0
        case $said in
            *"the log is member $member's recording "*", not member $member's recording $recording"*)
                echo "conformance/$runner: member $member gave position 0 to another of its recordings after the choice, so $round refused recording $recording" >&2
                [ "$try" -eq 3 ] || echo "conformance/$runner: choosing again" >&2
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
