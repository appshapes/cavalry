// The .NET client's version round (spec/client-protocol.md, "Which driver a client works
// with"; ADR 0194): a client meets a driver it cannot work with as an error.
// conformance/version-round.sh starts a driver, writes another version into its counters
// file and runs this program, once for a driver of an older build and once for a client
// of an older build.
//
//     Version <the version written> <the counters file's own version>
//
// The program makes a Client on the driver at CAVALRY_DIR. It expects CavalryException from
// cavalry_init with code ERR_COUNTERS, 109, and the core's words for the side that is older
// and for what to do, and prints the refusal. A failed check prints what failed and exits
// 1. The .NET base library only (ADR 0003).

using System;
using Cavalry;

static class VersionRound
{
    static void Fail(string what)
    {
        Console.Error.WriteLine($"conformance/dotnet: version round: {what}");
        Environment.Exit(1);
    }

    // The core's words for a counters file of version `written` read by a program of
    // version `own` (cavalry-shm, CountersError::Version).
    static string[] ExpectedWords(int written, int own)
    {
        string first = $"version {written}, this program reads version {own}";
        return written < own
            ? new[] { first, "the driver of this directory is of an older build of Cavalry than this program",
                "start them from this program's build, the driver first" }
            : new[] { first, "this program is of an older build of Cavalry than the driver of this directory",
                "start them from the driver's build, the driver first" };
    }

    static int Main(string[] args)
    {
        if (args.Length != 2 || !int.TryParse(args[0], out int written) || !int.TryParse(args[1], out int own)
            || written < 0 || own < 0)
        {
            Fail("usage: Version <the version written> <the counters file's own version>");
            return 1;
        }
        if (written == own)
        {
            Fail($"the version written, {written}, is the file's own: nothing to refuse");
        }
        Client client;
        try
        {
            client = new Client();
        }
        catch (CavalryException error)
        {
            if (error.Code != Abi.ERR_COUNTERS)
            {
                Fail($"{error.Function} failed with error {error.Code}: {error.AbiMessage}; expected "
                    + $"ERR_COUNTERS, {Abi.ERR_COUNTERS}");
            }
            foreach (string words in ExpectedWords(written, own))
            {
                if (!error.AbiMessage.Contains(words, StringComparison.Ordinal))
                {
                    Fail($"{error.Function}'s message does not say \"{words}\": {error.AbiMessage}");
                }
            }
            Console.WriteLine($"conformance/dotnet: version round: a counters file of version {written}: "
                + $"{error.Function} failed with error {error.Code}: {error.AbiMessage}");
            return 0;
        }
        client.Dispose();
        Fail($"a client attached to a driver whose counters file is of version {written}; this client "
            + $"reads version {own}");
        return 1;
    }
}
