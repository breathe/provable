/* SPDX-License-Identifier: (GPL-2.0-only OR MIT) */
/*
 * A record as the programs in the kernel send it to the daemon. `record.rs` of
 * `provable_observe` reads the same layout, and a test there holds the two to each other.
 */
#ifndef COLLECTOR_H
#define COLLECTOR_H

#define COLLECTOR_FORK 1
#define COLLECTOR_EXEC 2
#define COLLECTOR_EXIT 3
#define COLLECTOR_OPEN 4
#define COLLECTOR_OPEN_FAILED 5
#define COLLECTOR_LOOK 6
#define COLLECTOR_LOOK_FAILED 7
/* Asked for by a name, and how that came out was not seen. */
#define COLLECTOR_OPEN_UNSEEN 8
#define COLLECTOR_LOOK_UNSEEN 9
/* Opened by no name. */
#define COLLECTOR_OPEN_UNNAMED 10
/* One more than the last. */
#define COLLECTOR_KINDS 11

/* Why a record was lost (`dropped`): the ring buffer did not take it; a task asked for a file,
 * and neither how that came out nor its end was seen; or there was no room for the note. */
#define COLLECTOR_LOST_REFUSED 0
#define COLLECTOR_LOST_AFTER 1
#define COLLECTOR_LOST_NO_ROOM 2
#define COLLECTOR_LOSSES 3

/* The most trees watched at once. Each has a number below this, and a set of them is a word
 * with the bit of each number. */
#define COLLECTOR_WATCHES 32

/* The places of a processor's counts of time (`busy`): all of it, and from the second place on
 * each watch's tree, by the watch's number. */
#define COLLECTOR_BUSY_ALL 0
#define COLLECTOR_BUSY_TREES 1
#define COLLECTOR_BUSY_PLACES 33

/* How long a process of the tree has run, when it was first seen to run or to use the
 * network, and how many bytes it had from other machines and gave them. */
struct collector_ran {
	__u64 ns;
	__u64 born_ns;
	__u64 received;
	__u64 sent;
	/* Whose it is: while it lives `followed` says, and this from its end on. */
	__u32 watches;
	__u32 unused;
};

/* What runs on a processor now: since when, which process, and whether it is the
 * processor's idle task. `began_ns` is nothing until the first switch that is seen. */
struct collector_running {
	__u64 began_ns;
	__u32 process;
	__u32 idle;
};

/* The path is whole: the kernel's own, or a walk that arrived at the process's root. */
#define COLLECTOR_WHOLE 1
/* The file is among another's mounts: its path is its name there. */
#define COLLECTOR_ELSEWHERE 2

/* The most bytes of a name or of a path the kernel gave. */
#define COLLECTOR_NAME 4096
/* The most bytes of one part of a path. */
#define COLLECTOR_PART 256
/* The room after the record for a name and a walk. */
#define COLLECTOR_DATA 8192
/* The most steps of a walk from a file to the root. */
#define COLLECTOR_STEPS 128

#define COLLECTOR_AT_FDCWD -100

struct collector_record {
	__u64 ktime_ns;   /* when, by the clock that does not go back */
	__u32 kind;
	__u32 pid;        /* the process, not the thread */
	__u32 other;      /* fork: the process that made it. open: the flags of the open */
	__s32 result;     /* an open that failed: the error, negative */
	__u32 flags;
	__u32 name_bytes; /* a name or a path, with its end */
	__u32 walk_bytes; /* then names from the file up to the root, each with its end */
	__u32 watches;    /* the watches the process is of */
};

#endif
