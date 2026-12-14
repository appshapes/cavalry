// The JVM client's version round (spec/client-protocol.md, "Which driver a client works
// with"; ADR 0194): a client meets a driver it cannot work with as an error.
// conformance/version-round.sh starts a driver, writes another version into its counters
// file and runs this program, once for a driver of an older build and once for a client
// of an older build.
//
//     VersionRound <the version written> <the counters file's own version>
//
// The program makes a Client on the driver at CAVALRY_DIR. It expects CavalryException from
// cavalry_init with code ERR_COUNTERS, 109, and the core's words for the side that is older
// and for what to do, and prints the refusal. A failed check prints what failed and exits
// 1. The JDK only (ADR 0003).

import com.appshapes.cavalry.Abi;
import com.appshapes.cavalry.CavalryException;
import com.appshapes.cavalry.Client;

public final class VersionRound {
    private VersionRound() {}

    private static void fail(String what) {
        System.err.println("conformance/jvm: version round: " + what);
        System.exit(1);
    }

    /** The core's words for a counters file of version {@code written} read by a program of
     * version {@code own} (cavalry-shm, {@code CountersError::Version}). */
    private static String[] expectedWords(int written, int own) {
        String first = "version " + written + ", this program reads version " + own;
        if (written < own) {
            return new String[] {first,
                "the driver of this directory is of an older build of Cavalry than this program",
                "start them from this program's build, the driver first"};
        }
        return new String[] {first,
            "this program is of an older build of Cavalry than the driver of this directory",
            "start them from the driver's build, the driver first"};
    }

    public static void main(String[] args) {
        if (args.length != 2 || !args[0].matches("[0-9]+") || !args[1].matches("[0-9]+")) {
            fail("usage: VersionRound <the version written> <the counters file's own version>");
            return;
        }
        int written = Integer.parseInt(args[0]);
        int own = Integer.parseInt(args[1]);
        if (written == own) {
            fail("the version written, " + written + ", is the file's own: nothing to refuse");
        }
        Client client;
        try {
            client = new Client();
        } catch (CavalryException error) {
            if (error.code() != Abi.ERR_COUNTERS) {
                fail(error.function() + " failed with error " + error.code() + ": " + error.abiMessage()
                    + "; expected ERR_COUNTERS, " + Abi.ERR_COUNTERS);
            }
            for (String words : expectedWords(written, own)) {
                if (!error.abiMessage().contains(words)) {
                    fail(error.function() + "'s message does not say \"" + words + "\": " + error.abiMessage());
                }
            }
            System.out.println("conformance/jvm: version round: a counters file of version " + written + ": "
                + error.function() + " failed with error " + error.code() + ": " + error.abiMessage());
            return;
        }
        client.close();
        fail("a client attached to a driver whose counters file is of version " + written
            + "; this client reads version " + own);
    }
}
