// The Go package's version round (spec/client-protocol.md, "Which driver a client works
// with"; ADR 0194): a client meets a driver it cannot work with as an error.
// conformance/version-round.sh starts a driver, writes another version into its counters
// file and runs this program, once for a driver of an older build and once for a client
// of an older build.
//
//	version <the version written> <the counters file's own version>
//
// The program makes a Client on the driver at CAVALRY_DIR. It expects *cavalry.Error from
// cavalry_init with code ErrCounters, 109, and the core's words for the side that is older
// and for what to do, and prints the refusal. A failed check prints what failed and
// exits 1. Go's standard library only (ADR 0003).
package main

import (
	"errors"
	"fmt"
	"os"
	"strconv"
	"strings"

	cavalry "github.com/appshapes/cavalry/clients/go"
	"github.com/appshapes/cavalry/conformance/go/linked"
)

func fail(format string, args ...any) {
	fmt.Fprintf(os.Stderr, "conformance/go: version round: "+format+"\n", args...)
	os.Exit(1)
}

// expectedWords are the core's words for a counters file of version written read by a
// program of version own (cavalry-shm, CountersError::Version).
func expectedWords(written, own int) []string {
	first := fmt.Sprintf("version %d, this program reads version %d", written, own)
	if written < own {
		return []string{first, "the driver of this directory is of an older build of Cavalry than this program",
			"start them from this program's build, the driver first"}
	}
	return []string{first, "this program is of an older build of Cavalry than the driver of this directory",
		"start them from the driver's build, the driver first"}
}

func main() {
	linked.Check() // linked with the library run.sh has just built, or it stops here
	if len(os.Args) != 3 {
		fail("usage: version <the version written> <the counters file's own version>")
	}
	written, errWritten := strconv.Atoi(os.Args[1])
	own, errOwn := strconv.Atoi(os.Args[2])
	if errWritten != nil || errOwn != nil || written < 0 || own < 0 {
		fail("usage: version <the version written> <the counters file's own version>")
	}
	if written == own {
		fail("the version written, %d, is the file's own: nothing to refuse", written)
	}
	client, err := cavalry.NewClient("")
	if err == nil {
		_ = client.Close()
		fail("a client attached to a driver whose counters file is of version %d; this client reads version %d",
			written, own)
	}
	var refused *cavalry.Error
	if !errors.As(err, &refused) {
		fail("NewClient returned %v, not a *cavalry.Error", err)
	}
	if refused.Code != cavalry.ErrCounters {
		fail("%s failed with error %d: %s; expected ErrCounters, %d", refused.Fn, refused.Code, refused.Message,
			cavalry.ErrCounters)
	}
	for _, words := range expectedWords(written, own) {
		if !strings.Contains(refused.Message, words) {
			fail("%s's message does not say %q: %s", refused.Fn, words, refused.Message)
		}
	}
	fmt.Printf("conformance/go: version round: a counters file of version %d: %s failed with error %d: %s\n",
		written, refused.Fn, refused.Code, refused.Message)
}
