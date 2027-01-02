/* The first runner of conformance/ (CLAUDE.md, gate 1; ADR 0051): a C program over
 * crates/cavalry-ffi/include/cavalry.h that runs the ten-minute path's shape against a
 * driver, publish and subscribe over cavalry:ipc and cavalry:udp, record and replay,
 * every message once and in order, and checks what spec/c-abi.md says a reader
 * rejects, and what a subscriber is told when its stream goes without an end.
 * conformance/c/run.sh builds, links and runs it; just conformance runs that.
 * A failed check prints the function and the code, with cavalry_errmsg when the call
 * set the thread's error, and exits 1; every wait is bounded, at WAIT_SECONDS but for an
 * image's going, GOING_SECONDS. */
/* clock_gettime and CLOCK_MONOTONIC are POSIX, not C11: glibc declares them under
 * -std=c11 only with this defined before the first include; macOS does as well. The
 * loopback address is parsed with inet_pton, which POSIX declares, because macOS hides
 * INADDR_LOOPBACK, a BSD name, when _POSIX_C_SOURCE is defined. */
#define _POSIX_C_SOURCE 200809L
#include <arpa/inet.h>
#include <dirent.h>
#include <fcntl.h>
#include <inttypes.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include "cavalry.h"

#define MESSAGES 1000
#define BODY 64
#define STREAM 1001
#define REPLAY_STREAM 2001
#define WAIT_SECONDS 10
/* An image goes a linger of 5 s after its stream ended (spec/client-protocol.md). */
#define GOING_SECONDS 30

/* A wall-clock bound on each wait, in seconds from now. */
static struct timespec deadline(void) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    now.tv_sec += WAIT_SECONDS;
    return now;
}

static int passed(const struct timespec *at) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return now.tv_sec > at->tv_sec || (now.tv_sec == at->tv_sec && now.tv_nsec > at->tv_nsec);
}

static void fail(const char *function) {
    fprintf(stderr, "conformance/c: %s failed with code %d: %s\n", function, cavalry_errcode(),
            cavalry_errmsg());
    exit(1);
}

#define CHECK(call) do { if ((call) != 0) fail(#call); } while (0)

/* What a subscription has received: the next index expected, and the frames'
 * positions computed from the image's constants, for the replay to compare. */
typedef struct {
    const char *name;
    uint64_t next;
    int32_t session_id;
    /* Each frame's term id and offset, kept from the handler; its position is computed
     * once the image's constants are held, since the poll that joins the image reads
     * its first frames before the caller can take them (spec/c-abi.md, "A frame's
     * position"). */
    int32_t term_ids[MESSAGES];
    int32_t term_offsets[MESSAGES];
    int64_t positions[MESSAGES];
    cavalry_subscription_t *subscription;
    int have_constants;
    /* The numeric fields of the frames' image's constants, which may be kept across
     * polls; its source identity is valid only until the next poll ("Lifetimes"), so
     * it is copied out, and the struct's pointer is null. */
    cavalry_image_constants_t constants;
    char source_identity[128];
} receiver_t;

static int64_t frame_position(const cavalry_image_constants_t *c, int32_t term_id,
                              int32_t term_offset) {
    int32_t term_count = (int32_t)((uint32_t)term_id - (uint32_t)c->initial_term_id);
    return ((int64_t)term_count << c->position_bits_to_shift) + term_offset;
}

static void on_fragment(void *clientd, const uint8_t *buffer, size_t length,
                        const cavalry_header_t *header) {
    receiver_t *r = clientd;
    /* Every message has arrived, so this fragment is one of them again, and the arrays
     * hold no room for it. */
    if (r->next >= MESSAGES) {
        fprintf(stderr, "conformance/c: %s: a fragment after all %d messages (once and in "
                "order)\n", r->name, MESSAGES);
        exit(1);
    }
    cavalry_header_values_t values;
    CHECK(cavalry_header_values(header, &values));
    if (length != BODY) {
        fprintf(stderr, "conformance/c: %s: fragment %" PRIu64 " is %zu bytes, not %d\n",
                r->name, r->next, length, BODY);
        exit(1);
    }
    uint64_t index;
    memcpy(&index, buffer, sizeof index);
    if (index != r->next) {
        fprintf(stderr, "conformance/c: %s: expected message %" PRIu64 ", got %" PRIu64
                " (once and in order)\n", r->name, r->next, index);
        exit(1);
    }
    for (size_t i = sizeof index; i < length; i++) {
        if (buffer[i] != (uint8_t)(index + i)) {
            fprintf(stderr, "conformance/c: %s: message %" PRIu64 " byte %zu is wrong\n",
                    r->name, index, i);
            exit(1);
        }
    }
    /* spec/frame.md: a data frame, unfragmented, of the stream, from one session. */
    if (values.frame.type != CAVALRY_FRAME_TYPE_DATA ||
        values.frame.flags != CAVALRY_FLAGS_UNFRAGMENTED || values.frame.version != 0 ||
        values.frame.frame_length != 32 + BODY || values.frame.term_offset % 32 != 0) {
        fprintf(stderr, "conformance/c: %s: message %" PRIu64 " has a header the page forbids\n",
                r->name, index);
        exit(1);
    }
    if (r->next == 0) {
        r->session_id = values.frame.session_id;
        /* A subscription's header carries no position: the committed log's function
         * says so with its own code and never returns a number (spec/c-abi.md, "A
         * frame's position"). */
        if (cavalry_committed_log_entry_position(header) != -1 ||
            cavalry_errcode() != CAVALRY_ERR_NO_POSITION) {
            fprintf(stderr, "conformance/c: %s: a subscription's header gave an entry position\n",
                    r->name);
            exit(1);
        }
    } else if (values.frame.session_id != r->session_id) {
        fprintf(stderr, "conformance/c: %s: the session id changed mid-stream\n", r->name);
        exit(1);
    }
    r->term_ids[index] = values.frame.term_id;
    r->term_offsets[index] = values.frame.term_offset;
    r->next++;
}

/* Takes the constants of the image the frames came from, for the positions, once a poll
 * has delivered a frame: the image is the one whose session id the frames' header
 * carries (spec/c-abi.md, "A frame's position"). The source identity is copied now,
 * while the image pointer is valid, and the struct keeps no pointer to it. */
static void take_constants(receiver_t *r) {
    if (r->have_constants || r->next == 0) return;
    int count = cavalry_subscription_image_count(r->subscription);
    if (count < 0) fail("cavalry_subscription_image_count");
    for (int i = 0; i < count; i++) {
        cavalry_image_t *image = cavalry_subscription_image_at_index(r->subscription, (size_t)i);
        if (image == NULL) fail("cavalry_subscription_image_at_index");
        cavalry_image_constants_t constants;
        CHECK(cavalry_image_constants(image, &constants));
        if (constants.session_id != r->session_id) continue;
        int written = snprintf(r->source_identity, sizeof r->source_identity, "%s",
                               constants.source_identity);
        if (written < 0 || (size_t)written >= sizeof r->source_identity) {
            fprintf(stderr, "conformance/c: %s: the image's source identity is longer than %zu "
                    "bytes\n", r->name, sizeof r->source_identity - 1);
            exit(1);
        }
        constants.source_identity = NULL;
        r->constants = constants;
        r->have_constants = 1;
        return;
    }
}

/* Every frame's position from the image's constants, once all are received. */
static void compute_positions(receiver_t *r) {
    if (!r->have_constants) {
        fprintf(stderr, "conformance/c: %s: no image of session %" PRId32 " after %" PRIu64
                " messages\n", r->name, r->session_id, r->next);
        exit(1);
    }
    for (uint64_t i = 0; i < r->next; i++) {
        r->positions[i] = frame_position(&r->constants, r->term_ids[i], r->term_offsets[i]);
    }
}

/* After the last message, one more poll delivers nothing. A drain stops at the last
 * message, so without it a fragment delivered again after that one would go unseen. */
static void expect_no_more(receiver_t *r) {
    int count = cavalry_subscription_poll(r->subscription, on_fragment, r, 16);
    if (count < 0) fail("cavalry_subscription_poll");
    if (count != 0) {
        fprintf(stderr, "conformance/c: %s: a poll after all %d messages delivered %d more\n",
                r->name, MESSAGES, count);
        exit(1);
    }
}

/* A result code's name (spec/c-abi.md, "Result codes"). */
static const char *result_name(int64_t code) {
    switch (code) {
    case CAVALRY_PUBLICATION_NOT_CONNECTED: return "CAVALRY_PUBLICATION_NOT_CONNECTED";
    case CAVALRY_PUBLICATION_BACK_PRESSURED: return "CAVALRY_PUBLICATION_BACK_PRESSURED";
    case CAVALRY_PUBLICATION_ADMIN_ACTION: return "CAVALRY_PUBLICATION_ADMIN_ACTION";
    case CAVALRY_PUBLICATION_CLOSED: return "CAVALRY_PUBLICATION_CLOSED";
    case CAVALRY_PUBLICATION_MAX_POSITION_EXCEEDED: return "CAVALRY_PUBLICATION_MAX_POSITION_EXCEEDED";
    case CAVALRY_PUBLICATION_ERROR: return "CAVALRY_PUBLICATION_ERROR";
    default: return "not a result code";
    }
}

/* Publishes MESSAGES by claim and commit on the publication while polling every
 * receiver, polls until each has every message, then polls each once more for nothing
 * and computes each one's frame positions: one receiver for a stream to one endpoint,
 * two for a control channel's stream to two destinations (ADR 0053). */
static void publish_and_receive_all(cavalry_publication_t *publication, receiver_t **rs, int n) {
    cavalry_buffer_claim_t claim;
    struct timespec publish_until = deadline();
    receiver_t *r = rs[0];
    for (uint64_t i = 0; i < MESSAGES;) {
        /* The image joins on a poll; take its constants once a frame from it is read. */
        for (int k = 0; k < n; k++) {
            if (cavalry_subscription_poll(rs[k]->subscription, on_fragment, rs[k], 16) < 0)
                fail("cavalry_subscription_poll");
            take_constants(rs[k]);
        }
        int64_t position = cavalry_publication_try_claim(publication, BODY, &claim);
        if (position == CAVALRY_PUBLICATION_ERROR) fail("cavalry_publication_try_claim");
        /* CLOSED and MAX_POSITION_EXCEEDED never clear, and a result code sets no error,
         * so the code itself is the message. */
        if (position == CAVALRY_PUBLICATION_CLOSED ||
            position == CAVALRY_PUBLICATION_MAX_POSITION_EXCEEDED) {
            fprintf(stderr, "conformance/c: %s: cavalry_publication_try_claim returned %s (%" PRId64
                    ") after %" PRIu64 " of %d messages\n", r->name, result_name(position),
                    position, i, MESSAGES);
            exit(1);
        }
        if (position < 0) {
            /* Not connected, back pressured or an admin action: poll and retry, within
             * the bound. */
            if (passed(&publish_until)) {
                fprintf(stderr, "conformance/c: %s: published %" PRIu64 " of %d in %d s; the last "
                        "claim returned %s (%" PRId64 ")\n", r->name, i, MESSAGES, WAIT_SECONDS,
                        result_name(position), position);
                exit(1);
            }
            continue;
        }
        memcpy(claim.data, &i, sizeof i);
        for (size_t b = sizeof i; b < BODY; b++) claim.data[b] = (uint8_t)(i + b);
        if (cavalry_buffer_claim_commit(&claim) != position) fail("cavalry_buffer_claim_commit");
        i++;
    }
    struct timespec until = deadline();
    for (int k = 0; k < n; k++) {
        while (rs[k]->next < MESSAGES) {
            if (cavalry_subscription_poll(rs[k]->subscription, on_fragment, rs[k], 16) < 0)
                fail("cavalry_subscription_poll");
            take_constants(rs[k]);
            if (passed(&until)) {
                fprintf(stderr, "conformance/c: %s: received %" PRIu64 " of %d in %d s\n",
                        rs[k]->name, rs[k]->next, MESSAGES, WAIT_SECONDS);
                exit(1);
            }
        }
    }
    for (int k = 0; k < n; k++) {
        expect_no_more(rs[k]);
        compute_positions(rs[k]);
    }
}

/* Polls until the receiver's subscription holds an image, within the bound. A stream
 * to two destinations is published only once each destination has its image. The
 * publication is connected, and can be claimed on, as soon as one destination's
 * status message arrives; the other destination's image then joins at the position
 * the stream has reached, and what was published before it is never sent to it
 * again (spec/udp.md, "The sender"). So a program that claims at once reads all of
 * the stream at the second destination only when the driver is quicker than it. */
static void await_image(receiver_t *r) {
    struct timespec until = deadline();
    for (;;) {
        if (cavalry_subscription_poll(r->subscription, on_fragment, r, 16) < 0)
            fail("cavalry_subscription_poll");
        int count = cavalry_subscription_image_count(r->subscription);
        if (count < 0) fail("cavalry_subscription_image_count");
        if (count > 0) return;
        if (passed(&until)) {
            fprintf(stderr, "conformance/c: %s: no image in %d s\n", r->name, WAIT_SECONDS);
            exit(1);
        }
    }
}

static void publish_and_receive(cavalry_publication_t *publication, receiver_t *r) {
    receiver_t *rs[1] = {r};
    publish_and_receive_all(publication, rs, 1);
}

/* The most ports one step takes together. */
#define PORTS_TOGETHER 8

/* `count` loopback UDP ports that no socket holds, no two of them the same: every
 * socket is bound before any is closed, so the system cannot give one port twice. A
 * step that needs several ports that must differ takes them in one call. A port taken
 * by one socket, read and released, and then another the same way, can be the same
 * port again: nothing held the first (work item 461, where step 2b's control address
 * and its first destination were both given port 61935). */
static void free_udp_ports(int *ports, int count) {
    int fds[PORTS_TOGETHER];
    if (count < 1 || count > PORTS_TOGETHER) {
        fprintf(stderr, "conformance/c: %d ports asked for together, of at most %d\n",
                count, PORTS_TOGETHER);
        exit(1);
    }
    for (int i = 0; i < count; i++) {
        fds[i] = socket(AF_INET, SOCK_DGRAM, 0);
        if (fds[i] < 0) { perror("socket"); exit(1); }
        struct sockaddr_in address = {0};
        address.sin_family = AF_INET;
        /* The address the channel string names. */
        if (inet_pton(AF_INET, "127.0.0.1", &address.sin_addr) != 1) {
            fprintf(stderr, "conformance/c: inet_pton did not parse 127.0.0.1\n");
            exit(1);
        }
        socklen_t length = sizeof address;
        if (bind(fds[i], (struct sockaddr *)&address, length) < 0 ||
            getsockname(fds[i], (struct sockaddr *)&address, &length) < 0) {
            perror("bind");
            exit(1);
        }
        ports[i] = ntohs(address.sin_port);
    }
    for (int i = 0; i < count; i++) close(fds[i]);
}

static int free_udp_port(void) {
    int port;
    free_udp_ports(&port, 1);
    return port;
}

/* The picker alone, with no driver: `draws` times the three ports of step 2b, and a
 * failure if two of a draw are the same. `run.sh` runs it before the quickstart. */
static int pick_ports(long draws) {
    for (long draw = 0; draw < draws; draw++) {
        int ports[3];
        free_udp_ports(ports, 3);
        if (ports[0] == ports[1] || ports[0] == ports[2] || ports[1] == ports[2]) {
            fprintf(stderr, "conformance/c: draw %ld gave the ports %d, %d and %d: two are the same\n",
                    draw + 1, ports[0], ports[1], ports[2]);
            return 1;
        }
    }
    printf("conformance/c: %ld draws of three ports together, no two of a draw the same\n", draws);
    return 0;
}

/* The logs in a driver's publications/ directory, at most LOGS of them. */
#define LOGS 64
typedef struct {
    char names[LOGS][64];
    int count;
} logs_t;

static void list_logs(const char *directory, logs_t *logs) {
    DIR *listing = opendir(directory);
    if (listing == NULL) { perror(directory); exit(1); }
    logs->count = 0;
    for (struct dirent *entry; (entry = readdir(listing)) != NULL;) {
        if (entry->d_name[0] == '.') continue;
        if (logs->count == LOGS || strlen(entry->d_name) >= sizeof logs->names[0]) {
            fprintf(stderr, "conformance/c: images that go: %s holds over %d logs, or one of a longer name\n",
                    directory, LOGS);
            exit(1);
        }
        strcpy(logs->names[logs->count++], entry->d_name);
    }
    closedir(listing);
}

static int holds_log(const logs_t *logs, const char *name) {
    for (int i = 0; i < logs->count; i++) {
        if (strcmp(logs->names[i], name) == 0) return 1;
    }
    return 0;
}

/* Writes an impossible tail into the log of a publication that is open and still: a term
 * id that fits no term (spec/log-buffer.md, "Tail counters"). The metadata page is the
 * file's last 4,096 bytes; tail counter 0 is the active one while the first term is. The
 * integers are little-endian, as every host Cavalry runs on is. */
static void damage_the_tail(const char *path) {
    int log = open(path, O_RDWR);
    struct stat file;
    if (log < 0 || fstat(log, &file) != 0) { perror(path); exit(1); }
    off_t page = file.st_size - 4096;
    char magic[8];
    int32_t term_count;
    uint64_t tail;
    if (pread(log, magic, 8, page) != 8 || memcmp(magic, "CVLYLOGB", 8) != 0 ||
        pread(log, &term_count, 4, page + 512) != 4 || term_count != 0 ||
        pread(log, &tail, 8, page + 128) != 8) {
        fprintf(stderr, "conformance/c: images that go: %s is not a log in its first term\n", path);
        exit(1);
    }
    tail += UINT64_C(7) << 32;
    if (pwrite(log, &tail, 8, page + 128) != 8) { perror(path); exit(1); }
    close(log);
}

/* What a subscriber of the round has read: each message's first byte, in order. */
typedef struct {
    uint8_t read[4];
    int count;
    int32_t session_id;
} few_t;

static void on_few(void *clientd, const uint8_t *buffer, size_t length, const cavalry_header_t *header) {
    few_t *few = clientd;
    cavalry_header_values_t values;
    CHECK(cavalry_header_values(header, &values));
    if (few->count == 4 || length != BODY) {
        fprintf(stderr, "conformance/c: images that go: message %d, of %zu bytes, was not expected\n",
                few->count, length);
        exit(1);
    }
    few->read[few->count++] = buffer[0];
    few->session_id = values.frame.session_id;
}

/* Offers a message whose every byte is `byte`, retrying a refusal that passes; the
 * position after it. */
static int64_t offer_one(cavalry_publication_t *publication, uint8_t byte) {
    uint8_t body[BODY];
    memset(body, byte, sizeof body);
    struct timespec until = deadline();
    for (;;) {
        int64_t position = cavalry_publication_offer(publication, body, sizeof body);
        if (position >= 0) return position;
        if (position == CAVALRY_PUBLICATION_ERROR) fail("cavalry_publication_offer");
        if (position == CAVALRY_PUBLICATION_CLOSED || passed(&until)) {
            fprintf(stderr, "conformance/c: images that go: cavalry_publication_offer returned %s\n",
                    result_name(position));
            exit(1);
        }
    }
}

/* Polls until `few` holds `count` messages, and no more: the bytes 0, 1 and so on, or
 * `first` alone. */
static void read_few(const char *who, cavalry_subscription_t *subscription, few_t *few, int count,
                     uint8_t first) {
    struct timespec until = deadline();
    while (few->count < count) {
        if (cavalry_subscription_poll(subscription, on_few, few, (size_t)(count - few->count)) < 0)
            fail("cavalry_subscription_poll");
        if (passed(&until)) {
            fprintf(stderr, "conformance/c: images that go: %s read %d of %d in %d s\n", who,
                    few->count, count, WAIT_SECONDS);
            exit(1);
        }
    }
    for (int i = 0; i < count; i++) {
        if (few->read[i] != first + i) {
            fprintf(stderr, "conformance/c: images that go: %s read message %d as number %d\n", who,
                    few->read[i], i);
            exit(1);
        }
    }
}

/* Polls with `limit` until a poll stops on a fault, and holds that it says what the
 * program is to do next: whether everything was read and no end was seen, or messages
 * were left, of which session, and from where. An image that is gone after a poll with no
 * fault was read to its end (spec/client-protocol.md, "An image that goes"): here it was
 * not. */
static void expect_told(const char *who, cavalry_subscription_t *subscription, few_t *few, size_t limit,
                        const char *reason, int32_t session_id, int64_t position) {
    int had = few->count;
    struct timespec until = deadline();
    until.tv_sec += GOING_SECONDS - WAIT_SECONDS;
    while (cavalry_subscription_poll(subscription, on_few, few, limit) >= 0) {
        if (cavalry_subscription_image_count(subscription) == 0) {
            fprintf(stderr, "conformance/c: images that go: %s was told nothing when its image went, as "
                    "of a stream that was read to its end\n", who);
            exit(1);
        }
        if (passed(&until)) {
            fprintf(stderr, "conformance/c: images that go: %s's image did not go in %d s\n", who,
                    GOING_SECONDS);
            exit(1);
        }
        struct timespec idle = {0, 1000000};
        nanosleep(&idle, NULL);
    }
    cavalry_fault_t fault, after;
    CHECK(cavalry_subscription_fault(subscription, &fault));
    const char *was = fault.code == CAVALRY_ERR_FAULT_IMAGE_END_NOT_SEEN ? "all read, no end seen"
                      : fault.code == CAVALRY_ERR_FAULT_IMAGE_UNREAD     ? "messages left unread"
                                                                         : "another fault";
    if (strcmp(was, reason) != 0 || fault.session_id != session_id || fault.position != position) {
        fprintf(stderr, "conformance/c: images that go: %s was told: %s (%d), session %" PRId32
                ", position %" PRId64 "; expected: %s, session %" PRId32 ", position %" PRId64 "\n",
                who, was, fault.code, fault.session_id, fault.position, reason, session_id, position);
        exit(1);
    }
    /* Once: the next poll stops on nothing, and the image is out of the subscription. */
    int again = cavalry_subscription_poll(subscription, on_few, few, limit);
    CHECK(cavalry_subscription_fault(subscription, &after));
    int images = cavalry_subscription_image_count(subscription);
    if (again != 0 || after.code != 0 || images != 0 || few->count != had) {
        fprintf(stderr, "conformance/c: images that go: %s's poll after the fault returned %d with "
                "fault %d, %d image(s) and %d message(s) more; expected none of them\n", who, again,
                after.code, images, few->count - had);
        exit(1);
    }
}

/* What a subscriber is told when its image goes and its stream did not end whole
 * (spec/client-protocol.md, "An image that goes"; work item 929): 125 when it had read
 * every message and no end was seen, 124 when messages were left unread. The round makes
 * both with one damaged tail, since the driver tells no end of such a stream: one
 * subscriber has read all three messages and the other the first alone. */
static void images_that_go(cavalry_t *client) {
    const int32_t stream = STREAM + 9, other_stream = STREAM + 10;
    cavalry_subscription_t *reader = NULL, *behind = NULL, *other_sub = NULL;
    cavalry_publication_t *publication = NULL, *other_pub = NULL;
    char directory[512], path[640];
    static logs_t before, now;
    int length = snprintf(directory, sizeof directory, "%s/publications", cavalry_dir(client));
    if (length < 0 || (size_t)length >= sizeof directory) {
        fprintf(stderr, "conformance/c: images that go: the driver directory's name is too long\n");
        exit(1);
    }
    CHECK(cavalry_add_subscription(&reader, client, "cavalry:ipc", stream));
    CHECK(cavalry_add_subscription(&behind, client, "cavalry:ipc", stream));
    CHECK(cavalry_add_subscription(&other_sub, client, "cavalry:ipc", other_stream));
    CHECK(cavalry_add_publication(&other_pub, client, "cavalry:ipc", other_stream));
    list_logs(directory, &before);
    CHECK(cavalry_add_publication(&publication, client, "cavalry:ipc", stream));
    list_logs(directory, &now);
    int added = 0;
    for (int i = 0; i < now.count; i++) {
        if (holds_log(&before, now.names[i])) continue;
        added++;
        snprintf(path, sizeof path, "%s/%s", directory, now.names[i]);
    }
    if (added != 1) {
        fprintf(stderr, "conformance/c: images that go: adding a publication made %d logs; expected one\n",
                added);
        exit(1);
    }
    int64_t ends[3];
    for (int i = 0; i < 3; i++) ends[i] = offer_one(publication, (uint8_t)i);
    few_t all = {0}, one = {0}, other = {0};
    read_few("the reader", reader, &all, 3, 0);
    read_few("the one behind", behind, &one, 1, 0);

    damage_the_tail(path);
    /* The one behind is asked second and with a limit of 0, which applies what the driver
     * said and reads nothing: a poll that read on would read the two messages it has left. */
    expect_told("the reader", reader, &all, 16, "all read, no end seen", all.session_id, ends[2]);
    expect_told("the one behind", behind, &one, 0, "messages left unread", all.session_id, ends[0]);

    /* The client and its other streams go on. */
    offer_one(other_pub, 9);
    read_few("another stream's subscriber", other_sub, &other, 1, 9);
    CHECK(cavalry_publication_close(publication));
    CHECK(cavalry_subscription_close(reader));
    CHECK(cavalry_subscription_close(behind));
    CHECK(cavalry_publication_close(other_pub));
    CHECK(cavalry_subscription_close(other_sub));
    printf("conformance/c: images that go: after a damaged tail the subscriber that had read all three "
           "messages was told CAVALRY_ERR_FAULT_IMAGE_END_NOT_SEEN at position %" PRId64 ", and the one "
           "that had read one of them CAVALRY_ERR_FAULT_IMAGE_UNREAD at position %" PRId64 ", each once; "
           "another stream of the client went on\n", ends[2], ends[0]);
}

int main(int argc, char **argv) {
    /* A line at a time, so that a failure on stderr follows the lines before it in a
     * CI log, where stdout is a pipe. */
    setvbuf(stdout, NULL, _IOLBF, 0);
    /* `--pick-ports <draws>`: the port picker's own test, and nothing else. */
    if (argc == 3 && strcmp(argv[1], "--pick-ports") == 0) {
        char *end = NULL;
        long draws = strtol(argv[2], &end, 10);
        if (end == argv[2] || *end != '\0' || draws < 1) {
            fprintf(stderr, "conformance/c: --pick-ports takes a count of draws, 1 or more\n");
            return 2;
        }
        return pick_ports(draws);
    }
    if (argc != 1) {
        fprintf(stderr, "usage: %s [--pick-ports <draws>]\n", argv[0]);
        return 2;
    }
    /* What a reader rejects, both ways: another version is refused with the code, and
     * the header's own version is not. */
    cavalry_context_t *context = NULL;
    if (cavalry_context_init_v(&context, CAVALRY_ABI_VERSION + 1) != -1 ||
        cavalry_errcode() != CAVALRY_ERR_ABI_VERSION || context != NULL) {
        fprintf(stderr, "conformance/c: a mismatched ABI version was not refused\n");
        return 1;
    }
    if (cavalry_abi_version() != CAVALRY_ABI_VERSION) {
        fprintf(stderr, "conformance/c: the library's ABI version is %d, the header's %d\n",
                cavalry_abi_version(), CAVALRY_ABI_VERSION);
        return 1;
    }
    CHECK(cavalry_context_init(&context));
    /* The driver directory from the environment, as run.sh set it. */
    cavalry_t *client = NULL;
    CHECK(cavalry_init(&client, context));
    printf("conformance/c: client %" PRId64 " on %s, library %s, ABI version %d\n",
           cavalry_client_id(client), cavalry_dir(client), cavalry_version_full(),
           cavalry_abi_version());

    /* 1. Record the stream, then publish 1,000 messages over cavalry:ipc and read them
     * back, once and in order. */
    cavalry_recording_t *recording = NULL;
    cavalry_subscription_t *ipc_sub = NULL;
    cavalry_publication_t *ipc_pub = NULL;
    CHECK(cavalry_add_subscription(&ipc_sub, client, "cavalry:ipc", STREAM));
    CHECK(cavalry_add_publication(&ipc_pub, client, "cavalry:ipc", STREAM));
    CHECK(cavalry_start_recording(&recording, client, "cavalry:ipc", STREAM));
    cavalry_recording_constants_t rec;
    CHECK(cavalry_recording_constants(recording, &rec));
    static receiver_t ipc = {.name = "cavalry:ipc"};
    ipc.subscription = ipc_sub;
    publish_and_receive(ipc_pub, &ipc);
    int64_t end = cavalry_publication_position(ipc_pub);
    if (end < 0) fail("cavalry_publication_position");
    printf("conformance/c: %d messages over cavalry:ipc by session %" PRId32
           " received once, in order; the stream ends at %" PRId64 "\n", MESSAGES,
           ipc.session_id, end);
    struct timespec sync_until = deadline();
    while (cavalry_recording_synced_position(recording) < end) {
        if (passed(&sync_until)) {
            fprintf(stderr, "conformance/c: the recording synced %" PRId64 " of %" PRId64 " in %d s\n",
                    cavalry_recording_synced_position(recording), end, WAIT_SECONDS);
            return 1;
        }
    }
    CHECK(cavalry_stop_recording(client, rec.recording_id));
    CHECK(cavalry_recording_close(recording));
    CHECK(cavalry_publication_close(ipc_pub));

    /* 2. The same 1,000 over cavalry:udp on the loopback, through the driver's sender
     * and receiver. */
    char udp_channel[64];
    snprintf(udp_channel, sizeof udp_channel, "cavalry:udp?endpoint=127.0.0.1:%d", free_udp_port());
    cavalry_subscription_t *udp_sub = NULL;
    cavalry_publication_t *udp_pub = NULL;
    CHECK(cavalry_add_subscription(&udp_sub, client, udp_channel, STREAM));
    CHECK(cavalry_add_publication(&udp_pub, client, udp_channel, STREAM));
    static receiver_t udp = {.name = "cavalry:udp"};
    udp.subscription = udp_sub;
    publish_and_receive(udp_pub, &udp);
    /* The image's source identity as take_constants copied it, inside its lifetime. */
    printf("conformance/c: %d messages over %s by session %" PRId32
           " received once, in order, from %s\n", MESSAGES, udp_channel, udp.session_id,
           udp.source_identity);
    CHECK(cavalry_publication_close(udp_pub));
    CHECK(cavalry_subscription_close(udp_sub));

    /* 2b. The same 1,000 over a control channel to two destinations, each a subscription
     * on a loopback port of its own, under fc=min: multi-destination cast (ADR 0053),
     * through cavalry_add_destination and cavalry_remove_destination (ADR 0057). */
    char control_channel[96], destination_a[64], destination_b[64];
    /* The three ports together: they must differ, and three separate picks need not. */
    int mdc_ports[3];
    free_udp_ports(mdc_ports, 3);
    snprintf(control_channel, sizeof control_channel,
             "cavalry:udp?control=127.0.0.1:%d|control-mode=manual|fc=min", mdc_ports[0]);
    snprintf(destination_a, sizeof destination_a, "cavalry:udp?endpoint=127.0.0.1:%d", mdc_ports[1]);
    snprintf(destination_b, sizeof destination_b, "cavalry:udp?endpoint=127.0.0.1:%d", mdc_ports[2]);
    cavalry_subscription_t *sub_a = NULL, *sub_b = NULL;
    cavalry_publication_t *mdc_pub = NULL;
    CHECK(cavalry_add_subscription(&sub_a, client, destination_a, STREAM));
    CHECK(cavalry_add_subscription(&sub_b, client, destination_b, STREAM));
    CHECK(cavalry_add_publication(&mdc_pub, client, control_channel, STREAM));
    CHECK(cavalry_add_destination(client, mdc_pub, destination_a));
    CHECK(cavalry_add_destination(client, mdc_pub, destination_b));
    /* A duplicate add and a remove of one never added are success and change nothing;
     * a destination the control address cannot send to is refused when added, code 1
     * (spec/client-protocol.md, "Commands"). */
    CHECK(cavalry_add_destination(client, mdc_pub, destination_a));
    CHECK(cavalry_remove_destination(client, mdc_pub, "cavalry:udp?endpoint=127.0.0.1:1"));
    if (cavalry_add_destination(client, mdc_pub, "cavalry:udp?endpoint=[::1]:40123") != -1 ||
        cavalry_errcode() != 1) {
        fprintf(stderr, "conformance/c: a destination of the other family was not refused with code 1: %s\n",
                cavalry_errmsg());
        return 1;
    }
    static receiver_t mdc_a = {.name = "destination a"}, mdc_b = {.name = "destination b"};
    mdc_a.subscription = sub_a;
    mdc_b.subscription = sub_b;
    receiver_t *both[2] = {&mdc_a, &mdc_b};
    /* Each destination has its image before the first message, so that neither joins
     * the stream after it. */
    await_image(&mdc_a);
    await_image(&mdc_b);
    publish_and_receive_all(mdc_pub, both, 2);
    printf("conformance/c: %d messages over %s to two destinations by session %" PRId32
           " received once, in order, at each\n", MESSAGES, control_channel, mdc_a.session_id);
    CHECK(cavalry_remove_destination(client, mdc_pub, destination_b));
    CHECK(cavalry_publication_close(mdc_pub));
    CHECK(cavalry_subscription_close(sub_a));
    CHECK(cavalry_subscription_close(sub_b));

    /* 3. Replay the recording onto stream 2001: the same checks, each frame at the
     * position the recording holds it at (ADR 0030), and the end reported. */
    cavalry_subscription_t *replay_sub = NULL;
    CHECK(cavalry_add_subscription(&replay_sub, client, "cavalry:ipc", REPLAY_STREAM));
    cavalry_replay_t *replay = NULL;
    CHECK(cavalry_start_replay(&replay, client, rec.recording_id, CAVALRY_NULL_POSITION,
                               CAVALRY_NULL_LENGTH, REPLAY_STREAM, "cavalry:ipc"));
    static receiver_t replayed = {.name = "replay"};
    replayed.subscription = replay_sub;
    int64_t ended_at = CAVALRY_NULL_POSITION;
    int32_t reason = -1;
    struct timespec replay_until = deadline();
    for (;;) {
        if (cavalry_subscription_poll(replay_sub, on_fragment, &replayed, 16) < 0)
            fail("cavalry_subscription_poll");
        take_constants(&replayed);
        if (replayed.next >= MESSAGES && cavalry_replay_ended(replay, &ended_at, &reason)) break;
        if (passed(&replay_until)) {
            /* cavalry_replay_ended refuses a null pointer, so both are passed. */
            if (cavalry_replay_ended(replay, &ended_at, &reason)) {
                fprintf(stderr, "conformance/c: replayed %" PRIu64 " of %d in %d s; the replay "
                        "ended at %" PRId64 " with reason %" PRId32 "\n", replayed.next,
                        MESSAGES, WAIT_SECONDS, ended_at, reason);
            } else {
                fprintf(stderr, "conformance/c: replayed %" PRIu64 " of %d in %d s; the replay "
                        "has not ended, at position %" PRId64 "\n", replayed.next, MESSAGES,
                        WAIT_SECONDS, cavalry_replay_position(replay));
            }
            return 1;
        }
    }
    expect_no_more(&replayed);
    compute_positions(&replayed);
    if (ended_at != end || reason != CAVALRY_REPLAY_STOP_ENDED) {
        fprintf(stderr, "conformance/c: the replay ended at %" PRId64 " with reason %d, not at %"
                PRId64 " with %d\n", ended_at, reason, end, CAVALRY_REPLAY_STOP_ENDED);
        return 1;
    }
    for (int i = 0; i < MESSAGES; i++) {
        if (ipc.positions[i] == CAVALRY_NULL_POSITION || replayed.positions[i] != ipc.positions[i]) {
            fprintf(stderr, "conformance/c: message %d replayed at %" PRId64 ", recorded at %" PRId64 "\n",
                    i, replayed.positions[i], ipc.positions[i]);
            return 1;
        }
    }
    printf("conformance/c: %d messages replayed on stream %d at the positions the recording "
           "holds them, ended at %" PRId64 "\n", MESSAGES, REPLAY_STREAM, ended_at);
    CHECK(cavalry_replay_close(replay));
    CHECK(cavalry_subscription_close(replay_sub));
    CHECK(cavalry_subscription_close(ipc_sub));

    /* 5. The committed log (spec/c-abi.md, version 2). This driver hosts no cluster
     * member, so the open is 0 with a null handle: an answer, not a failure. The read
     * of a log beside a member is cavalry-ffi's own test, tests/committed_log.rs. */
    cavalry_committed_log_t *committed = (cavalry_committed_log_t *) client;
    CHECK(cavalry_committed_log(&committed, client, 0));
    if (committed != NULL) {
        fprintf(stderr, "conformance/c: a driver that hosts no cluster member gave a committed log\n");
        return 1;
    }
    printf("conformance/c: no committed log on a driver that hosts no cluster member, and no "
           "entry position in a subscription's header\n");

    /* 6. What a subscriber is told when its image goes and its stream did not end whole. */
    images_that_go(client);
    CHECK(cavalry_close(client));
    CHECK(cavalry_context_close(context));
    printf("conformance/c: ok\n");
    return 0;
}
