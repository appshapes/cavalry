/* The wall clock of one process, stepped (work item 807). `tests/faults/clock.rs`
 * builds this library and starts one member's `cavalry run` and the service beside it
 * with it loaded first, `LD_PRELOAD` on Linux and `DYLD_INSERT_LIBRARIES` on macOS. The
 * two then read `CLOCK_REALTIME` with the seconds added that the file named by
 * CAVALRY_TEST_CLOCK_STEP holds, eight bytes in this machine's order. The file is
 * mapped, so a store into it steps both processes at one moment, as a step of a host's
 * clock does. Every other clock is the host's, untouched, and so is every other
 * process: no test steps a host's own clock.
 *
 * A library that does not load is no error: `ld.so` says a line on standard error and
 * dyld says nothing, and the program runs on the host's clock. So a process that loads
 * this one writes its id and its program's name, a line, to the file named by
 * CAVALRY_TEST_CLOCK_LOADED, and the test reads there that the step reached each process
 * it gave the clock to. The id alone would not do: `setpriv`, which starts a member on
 * Linux, loads the library and then becomes the member with the same id.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

static const int64_t *step;

/* The name of the program that this process runs now, without its directory. */
static const char *program(void) {
#ifdef __APPLE__
    return getprogname();
#else
    static char path[4096];
    ssize_t length = readlink("/proc/self/exe", path, sizeof path - 1);
    if (length < 0) return "unknown";
    path[length] = '\0';
    const char *slash = strrchr(path, '/');
    return slash == NULL ? path : slash + 1;
#endif
}

/* Writes this process's id and its program's name to the file of the processes that loaded
 * the library. */
static void say_loaded(void) {
    const char *path = getenv("CAVALRY_TEST_CLOCK_LOADED");
    if (path == NULL) return;
    char line[512];
    int length = snprintf(line, sizeof line, "%ld %s\n", (long)getpid(), program());
    int file = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0644);
    if (length >= (int)sizeof line || file < 0 || write(file, line, (size_t)length) != length) {
        perror("clock-step: CAVALRY_TEST_CLOCK_LOADED");
        abort();
    }
    close(file);
}

__attribute__((constructor)) static void find_step(void) {
    const char *path = getenv("CAVALRY_TEST_CLOCK_STEP");
    if (path == NULL) return;
    int file = open(path, O_RDONLY | O_CLOEXEC);
    void *map = file < 0 ? MAP_FAILED : mmap(NULL, 8, PROT_READ, MAP_SHARED, file, 0);
    if (map == MAP_FAILED) {
        perror("clock-step: CAVALRY_TEST_CLOCK_STEP");
        abort();
    }
    close(file);
    step = map;
    say_loaded();
}

static int add_step(int result, clockid_t clock, struct timespec *now) {
    if (result == 0 && clock == CLOCK_REALTIME && step != NULL)
        now->tv_sec += (time_t)__atomic_load_n(step, __ATOMIC_ACQUIRE);
    return result;
}

#ifdef __APPLE__
/* dyld does not interpose the calls of the library that interposes. */
static int stepped(clockid_t clock, struct timespec *now) {
    return add_step(clock_gettime(clock, now), clock, now);
}
__attribute__((used, section("__DATA,__interpose"))) static struct {
    const void *with;
    const void *instead_of;
} interpose[] = {{(const void *)stepped, (const void *)clock_gettime}};
#else
typedef int (*reader)(clockid_t, struct timespec *);
static reader host;

/* Before the program starts a thread, and again at a call that comes sooner. */
__attribute__((constructor)) static void find_host(void) {
    if (host == NULL) *(void **)&host = dlsym(RTLD_NEXT, "clock_gettime");
}

int clock_gettime(clockid_t clock, struct timespec *now) {
    find_host();
    return add_step(host(clock, now), clock, now);
}
#endif
