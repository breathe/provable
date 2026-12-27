// SPDX-License-Identifier: (GPL-2.0-only OR MIT)
//
// What the collector runs in the kernel: it follows process trees and sends what their
// processes start and open to the daemon, through one ring buffer.
//
// - A map (`followed`) holds the processes of the trees. A process made by one in the map
//   is put in it as it is made, here, so following never waits on the daemon and does not
//   depend on the ring buffer: a record that is dropped loses a line, never the tree.
// - Each tree is followed for a watch, and one tree may be inside another: a run that is
//   watched may itself start one that is. A process therefore has a set of watches, which
//   it gives to those it makes. A record is sent once, with the set, and the daemon gives it
//   to each.
// - A record that does not fit in the ring buffer is counted (`dropped`), and the daemon
//   says so (`lost`).
// - The path of a file that was opened is the kernel's own (`bpf_d_path`), taken at the
//   open. Where there is no file (an open that failed), and where that helper is not allowed
//   (at a function's start), the path is walked here from the entry to the process's root, one name to a step, and the daemon puts the names together.
//
// The kernel can take a processor from a task half way through a program that follows a
// function to its end (`fexit`), and in newer kernels one at a tracepoint. Until the task has
// a processor again, the kernel passes over that program for every other task on that one. A
// program at a function's start (`kprobe`) is not taken off its processor, so it is not
// passed over. What must not be missed is therefore seen at a start: that a process is made,
// what it runs, that it ends, and that a file is asked for. How the asking came out is known
// only at its end; one whose end was passed over is written as it was asked for, with a note
// made at its start (`notes`).
//
// The structures below name only the fields read. Their places are found in the running
// kernel's type information when the programs are loaded (CO-RE), so one build serves
// every kernel that has the fields.

#include <linux/bpf.h>
#include <linux/ptrace.h>
#include <bpf/bpf_helpers.h>
#include <bpf/bpf_tracing.h>
#include <bpf/bpf_core_read.h>

#include "collector.h"

#pragma clang attribute push(__attribute__((preserve_access_index)), apply_to = record)
struct qstr {
	const unsigned char *name;
};
struct dentry {
	struct dentry *d_parent;
	struct qstr d_name;
};
struct vfsmount {
	struct dentry *mnt_root;
};
struct mnt_namespace;
struct mount {
	struct mount *mnt_parent;
	struct dentry *mnt_mountpoint;
	struct vfsmount mnt;
	struct mnt_namespace *mnt_ns;
};
struct nsproxy {
	struct mnt_namespace *mnt_ns;
};
struct path {
	struct vfsmount *mnt;
	struct dentry *dentry;
};
struct fs_struct {
	struct path root;
	struct path pwd;
};
struct file {
	struct path f_path;
	unsigned int f_flags;
};
struct fdtable {
	unsigned int max_fds;
	struct file **fd;
};
struct files_struct {
	struct fdtable *fdt;
};
typedef struct {
	int counter;
} atomic_t;
struct signal_struct {
	atomic_t live;
};
struct task_struct {
	int pid;
	int tgid;
	struct fs_struct *fs;
	struct files_struct *files;
	struct signal_struct *signal;
	struct nsproxy *nsproxy;
};
struct linux_binprm {
	struct file *file;
	const char *filename;
};
struct open_flags {
	int open_flag;
};
struct in6_addr {
	union {
		__u8 u6_addr8[16];
	} in6_u;
};
struct sock_common {
	__be32 skc_daddr;
	unsigned short skc_family;
	struct in6_addr skc_v6_daddr;
};
struct sock {
	struct sock_common __sk_common;
};
struct socket {
	struct sock *sk;
};
struct msghdr {
	void *msg_name;
	int msg_namelen;
};
#pragma clang attribute pop

char LICENSE[] SEC("license") = "Dual MIT/GPL";

// The processes of the trees, by process id as the first process namespace has it, each with
// the set of watches it is followed for, which is never empty.
struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 262144);
	__type(key, __u32);
	__type(value, __u32);
} followed SEC(".maps");

// Its size is set by the daemon when it loads this.
struct {
	__uint(type, BPF_MAP_TYPE_RINGBUF);
	__uint(max_entries, 1 << 24);
} events SEC(".maps");

// How many records were lost, by why (COLLECTOR_LOST_*). The daemon reads it where it lies in
// memory: while the kernel answers a call that reads a map, it passes over every program at
// a function's start on that processor, and the daemon asks for this many times a second.
struct {
	__uint(type, BPF_MAP_TYPE_ARRAY);
	__uint(map_flags, BPF_F_MMAPABLE);
	__uint(max_entries, COLLECTOR_LOSSES);
	__type(key, __u32);
	__type(value, __u64);
} dropped SEC(".maps");

struct scratch {
	struct collector_record record;
	char data[COLLECTOR_DATA];
};

// A file a task has asked for by a name, until how that came out is sent. `name` is the
// kernel's own copy of the name, which it lets go of (`putname`) when the asking is over: a
// note that is still here then is of one whose end was passed over.
struct note {
	__u64 name;
	__u32 kind;
	__u32 flags;
	__s32 dfd;
	// Whether a file was opened that has a place among someone's mounts.
	__u32 placed;
};

// By task: the process and the thread.
struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 262144);
	__type(key, __u64);
	__type(value, struct note);
} notes SEC(".maps");

// Where a record is made before it is sent: too large for a program's stack. Each kind has a
// place of its own on each processor. A program can lose its processor half way to a task
// that starts another of these programs there, which would write over what the first had
// made. The same program is not started there again until the first is through. So two
// programs may make records of one kind only if neither can lose its processor.
struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(max_entries, COLLECTOR_KINDS);
	__type(key, __u32);
	__type(value, struct scratch);
} scratches SEC(".maps");

// How long each process of the tree has run on a processor since the watch began, as far
// as the last time one of its tasks left a processor, and what it moved over the network. A
// process stays here after its end until the daemon has read it.
struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 262144);
	__type(key, __u32);
	__type(value, struct collector_ran);
} ran SEC(".maps");

// For each processor: how long anything but its idle task ran on it (COLLECTOR_BUSY_ALL), and
// how long each watch's tree did (from COLLECTOR_BUSY_TREES on), in nanoseconds.
struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(max_entries, COLLECTOR_BUSY_PLACES);
	__type(key, __u32);
	__type(value, __u64);
} busy SEC(".maps");

// For each processor: what runs on it now, and since when. The daemon adds that stretch
// to the counts when it reads them, so a task that holds a processor for a long time is
// counted while it does and not only once it has left.
struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(max_entries, 1);
	__type(key, __u32);
	__type(value, struct collector_running);
} since SEC(".maps");

static __always_inline __u32 this_process(void)
{
	return bpf_get_current_pid_tgid() >> 32;
}

// The watches a process is followed for: none for one that is of no tree.
static __always_inline __u32 watches_of(__u32 process)
{
	__u32 *watches = bpf_map_lookup_elem(&followed, &process);

	return watches ? *watches : 0;
}

static __always_inline struct scratch *start(__u32 kind, __u32 process, __u32 watches)
{
	struct scratch *s = bpf_map_lookup_elem(&scratches, &kind);

	if (!s)
		return 0;
	s->record.ktime_ns = bpf_ktime_get_ns();
	s->record.kind = kind;
	s->record.pid = process;
	s->record.other = 0;
	s->record.result = 0;
	s->record.flags = 0;
	s->record.name_bytes = 0;
	s->record.walk_bytes = 0;
	s->record.watches = watches;
	return s;
}

// How often a record is offered to the ring buffer. A kernel may refuse one with room to
// spare: since 6.15 it waits for the buffer's lock a quarter of a second at most, which a
// virtual machine's processor can lose to a busy host while it holds that lock.
#define OFFERS 3

static __always_inline void one_lost(__u32 why)
{
	__u64 *count = bpf_map_lookup_elem(&dropped, &why);

	if (count)
		__sync_fetch_and_add(count, 1);
}

static __always_inline void send(struct scratch *s)
{
	__u32 bytes = sizeof(s->record) + s->record.name_bytes + s->record.walk_bytes;

	if (bytes > sizeof(*s))
		bytes = sizeof(*s);
	for (int offer = 0; offer < OFFERS; offer++) {
		if (!bpf_ringbuf_output(&events, s, bytes, 0))
			return;
	}
	one_lost(COLLECTOR_LOST_REFUSED);
}

// A walk from a file up to a process's root, one step to a call: where it is, where it
// ends, and how far it has written.
struct walking {
	struct dentry *dentry;
	struct vfsmount *mnt;
	struct path root;
	__u32 kind;
	__u32 at;
	__u32 whole;
};

// One step of a walk: 1 when it is over. The kernel checks this once, whatever the number
// of steps, which a loop written out here would not allow.
static long walk_step(__u64 step, void *given)
{
	struct walking *w = given;
	struct dentry *dentry = w->dentry;
	struct vfsmount *mnt = w->mnt;
	struct dentry *mount_root;
	struct dentry *parent;
	struct scratch *s;
	__u32 kind = w->kind;
	__u32 at = w->at;
	long wrote;

	if (dentry == w->root.dentry && mnt == w->root.mnt) {
		w->whole = 1;
		return 1;
	}
	mount_root = BPF_CORE_READ(mnt, mnt_root);
	if (dentry == mount_root) {
		// The top of a mount: go on from where it is mounted.
		struct mount *mount = (void *)mnt - bpf_core_field_offset(struct mount, mnt);
		struct mount *above = BPF_CORE_READ(mount, mnt_parent);

		if (above == mount)
			return 1;
		w->dentry = BPF_CORE_READ(mount, mnt_mountpoint);
		w->mnt = (void *)above + bpf_core_field_offset(struct mount, mnt);
		return 0;
	}
	parent = BPF_CORE_READ(dentry, d_parent);
	if (dentry == parent)
		return 1;
	s = bpf_map_lookup_elem(&scratches, &kind);
	if (!s || at > COLLECTOR_DATA - COLLECTOR_PART)
		return 1;
	wrote = bpf_probe_read_kernel_str(&s->data[at], COLLECTOR_PART, BPF_CORE_READ(dentry, d_name.name));
	if (wrote <= 0)
		return 1;
	w->at = at + wrote;
	w->dentry = parent;
	return 0;
}

// Walk from `from` up to the root of `task`, writing each name with its end after what
// the record already holds. COLLECTOR_WHOLE is set only when the walk arrives at the
// process's root: one that runs out of steps or of room, or that arrives at the root of
// the mounts without meeting the process's root, leaves a path that is not whole.
static __always_inline void walk(struct scratch *s, struct task_struct *task, struct path *from)
{
	struct walking w = {};
	__u32 began = s->record.name_bytes;

	if (began > COLLECTOR_NAME)
		return;
	if (BPF_CORE_READ_INTO(&w.root, task, fs, root))
		return;
	w.dentry = from->dentry;
	w.mnt = from->mnt;
	w.kind = s->record.kind;
	w.at = began;
	bpf_loop(COLLECTOR_STEPS, walk_step, &w, 0);
	if (w.at < began || w.at > COLLECTOR_DATA)
		return;
	if (w.whole)
		s->record.flags |= COLLECTOR_WHOLE;
	s->record.walk_bytes = w.at - began;
}

// A task is made, and has not run yet: `wake_up_new_task`, which the one that made it calls.
SEC("kprobe")
int BPF_KPROBE(on_fork, struct task_struct *child)
{
	__u32 from = this_process();
	__u32 made = BPF_CORE_READ(child, tgid);
	__u32 watches;
	struct scratch *s;

	// A new thread of a process is not a new process.
	if (BPF_CORE_READ(child, pid) != made)
		return 0;
	// A number that a process of the tree had before, and whose time the daemon has not
	// yet taken away, starts from nothing: the time is not the new process's.
	bpf_map_delete_elem(&ran, &made);
	watches = watches_of(from);
	if (!watches)
		return 0;
	bpf_map_update_elem(&followed, &made, &watches, BPF_ANY);
	s = start(COLLECTOR_FORK, made, watches);
	if (!s)
		return 0;
	s->record.other = from;
	send(s);
	return 0;
}

// A process has become another program: `security_bprm_committed_creds`, once there is no way
// back to what it ran before.
SEC("kprobe")
int BPF_KPROBE(on_exec, struct linux_binprm *bprm)
{
	__u32 process = this_process();
	__u32 watches = watches_of(process);
	struct task_struct *task = (struct task_struct *)bpf_get_current_task();
	struct scratch *s;
	struct file *file;
	struct path path;
	long wrote;

	if (!watches)
		return 0;
	s = start(COLLECTOR_EXEC, process, watches);
	if (!s)
		return 0;
	// The name as the process gave it, and the file the kernel opened for it.
	wrote = bpf_probe_read_kernel_str(s->data, COLLECTOR_NAME, BPF_CORE_READ(bprm, filename));
	if (wrote > 0)
		s->record.name_bytes = wrote;
	file = BPF_CORE_READ(bprm, file);
	if (file && !BPF_CORE_READ_INTO(&path, file, f_path))
		walk(s, task, &path);
	send(s);
	return 0;
}

// A task has closed its files and ends: `exit_fs`, which nothing else calls.
SEC("kprobe")
int BPF_KPROBE(on_exit, struct task_struct *task)
{
	__u64 id = bpf_get_current_pid_tgid();
	__u32 process = id >> 32;
	__u32 watches = watches_of(process);
	struct collector_ran *of;
	struct scratch *s;

	if (!watches)
		return 0;
	// The kernel let go of a name elsewhere than in the task that asked by it.
	if (!bpf_map_delete_elem(&notes, &id))
		one_lost(COLLECTOR_LOST_AFTER);
	// A thread's end is the process's end when no thread of it is left.
	if (BPF_CORE_READ(task, signal, live.counter) != 0)
		return 0;
	// Whose its time is stays known after it: said before it is taken from the others, so
	// that whoever does not find it there finds it here.
	of = bpf_map_lookup_elem(&ran, &process);
	if (of)
		of->watches = watches;
	bpf_map_delete_elem(&followed, &process);
	s = start(COLLECTOR_EXIT, process, watches);
	if (!s)
		return 0;
	send(s);
	return 0;
}

// One task leaves a processor and another takes it. The time since the last switch on
// this processor is the leaving task's: counted for the processor when the task is not
// its idle one, and for the task's process and each tree it is of when it is of any.
// Attached only for a watch that asked what the tree uses: it runs at every switch on the
// machine, whoever's.
SEC("tp_btf/sched_switch")
int BPF_PROG(on_switch, int preempt, struct task_struct *prev, struct task_struct *next)
{
	__u64 now = bpf_ktime_get_ns();
	__u32 zero = 0, all = COLLECTOR_BUSY_ALL, tree, watches;
	__u32 process = prev->tgid;
	struct collector_running *running;
	struct collector_ran *of, new = {};
	__u64 *count, spent;
	int watch;

	running = bpf_map_lookup_elem(&since, &zero);
	if (!running)
		return 0;
	spent = running->began_ns ? now - running->began_ns : 0;
	running->began_ns = now;
	running->process = next->tgid;
	running->idle = next->pid == 0;
	if (!spent || prev->pid == 0)
		return 0;
	count = bpf_map_lookup_elem(&busy, &all);
	if (count)
		*count += spent;
	// A process that ended is no longer followed and still has its last moments to
	// leave the processor: it is of the tree as long as its time is kept.
	watches = watches_of(process);
	of = bpf_map_lookup_elem(&ran, &process);
	if (!of) {
		if (!watches)
			return 0;
		new.born_ns = now - spent;
		new.watches = watches;
		bpf_map_update_elem(&ran, &process, &new, BPF_NOEXIST);
		of = bpf_map_lookup_elem(&ran, &process);
		if (!of)
			return 0;
	}
	if (!watches)
		watches = of->watches;
	// Threads of one process run on several processors at once.
	__sync_fetch_and_add(&of->ns, spent);
	for (watch = 0; watch < COLLECTOR_WATCHES && watches; watch++, watches >>= 1) {
		if (!(watches & 1))
			continue;
		tree = COLLECTOR_BUSY_TREES + watch;
		count = bpf_map_lookup_elem(&busy, &tree);
		if (count)
			*count += spent;
	}
	return 0;
}

#define AF_INET 2
#define AF_INET6 10
#define MSG_PEEK 0x2
#define MSG_ERRQUEUE 0x2000

// Whether an address is this machine's own loopback: 127.0.0.0/8, ::1, or the first written
// as an address of the second kind (::ffff:127.0.0.0/104).
static __always_inline int loopback(const __u8 *address, int family)
{
	int at;

	if (family == AF_INET)
		return address[0] == 127;
	for (at = 0; at < 10; at++)
		if (address[at])
			return 0;
	if (address[10] == 0xff && address[11] == 0xff)
		return address[12] == 127;
	return !address[10] && !address[11] && !address[12] && !address[13] && !address[14] && address[15] == 1;
}

// Whether what was sent or received was to or from this machine's loopback: by the address
// given with the message, which a socket that is not connected has, or else by the one the
// socket is connected to. Where neither says, it is not taken to be.
static __always_inline int stayed(struct socket *sock, struct msghdr *msg)
{
	struct sock *sk = BPF_CORE_READ(sock, sk);
	void *name = BPF_CORE_READ(msg, msg_name);
	__u8 address[16] = {};
	__u16 family = 0;

	// A `struct sockaddr` as a program writes it: the family, and the address 4 bytes in
	// (AF_INET) or 8 (AF_INET6).
	if (name && BPF_CORE_READ(msg, msg_namelen) > 0) {
		bpf_probe_read_kernel(&family, sizeof(family), name);
		if (family == AF_INET)
			bpf_probe_read_kernel(address, 4, name + 4);
		else if (family == AF_INET6)
			bpf_probe_read_kernel(address, 16, name + 8);
		else
			return 0;
		return loopback(address, family);
	}
	family = BPF_CORE_READ(sk, __sk_common.skc_family);
	if (family == AF_INET)
		bpf_core_read(address, 4, &sk->__sk_common.skc_daddr);
	else
		bpf_core_read(address, 16, &sk->__sk_common.skc_v6_daddr);
	return loopback(address, family);
}

// Bytes a process gave to a socket of the internet's kinds, or took from one: what the
// program sent and was sent, without what the protocol adds or sends again. Attached only for
// a watch that asked what the tree uses.
static __always_inline int moved(struct socket *sock, struct msghdr *msg, int bytes, int out)
{
	__u32 process = this_process();
	__u32 watches = watches_of(process);
	struct collector_ran *of, new = {};

	if (bytes <= 0 || !watches || stayed(sock, msg))
		return 0;
	of = bpf_map_lookup_elem(&ran, &process);
	if (!of) {
		new.born_ns = bpf_ktime_get_ns();
		new.watches = watches;
		bpf_map_update_elem(&ran, &process, &new, BPF_NOEXIST);
		of = bpf_map_lookup_elem(&ran, &process);
		if (!of)
			return 0;
	}
	__sync_fetch_and_add(out ? &of->sent : &of->received, bytes);
	return 0;
}

SEC("fexit/inet_sendmsg")
int BPF_PROG(on_send, struct socket *sock, struct msghdr *msg, unsigned long size, int bytes)
{
	return moved(sock, msg, bytes, 1);
}

SEC("fexit/inet6_sendmsg")
int BPF_PROG(on_send_6, struct socket *sock, struct msghdr *msg, unsigned long size, int bytes)
{
	return moved(sock, msg, bytes, 1);
}

// What is only looked at is received by a later call, and what is read of the errors is
// what was sent.
SEC("fexit/inet_recvmsg")
int BPF_PROG(on_receive, struct socket *sock, struct msghdr *msg, unsigned long size, int flags, int bytes)
{
	return flags & (MSG_PEEK | MSG_ERRQUEUE) ? 0 : moved(sock, msg, bytes, 0);
}

SEC("fexit/inet6_recvmsg")
int BPF_PROG(on_receive_6, struct socket *sock, struct msghdr *msg, unsigned long size, int flags, int bytes)
{
	return flags & (MSG_PEEK | MSG_ERRQUEUE) ? 0 : moved(sock, msg, bytes, 0);
}

// Where a mount is, for a process: among the mounts the process has (PLACED), among
// another's (ELSEWHERE), or among none (NOWHERE). A filesystem made of others, as an
// overlay is, opens the file underneath through a mount of its own that is among none:
// that is the same open seen a second time, from below, and its path is no path the
// process could use.
#define NOWHERE 0
#define PLACED 1
#define ELSEWHERE 2

static __always_inline int where(struct task_struct *task, struct vfsmount *mnt)
{
	struct mount *mount = (void *)mnt - bpf_core_field_offset(struct mount, mnt);
	struct mnt_namespace *among = BPF_CORE_READ(mount, mnt_ns);

	if (!among || (unsigned long)among >= (unsigned long)-4095)
		return NOWHERE;
	return among == BPF_CORE_READ(task, nsproxy, mnt_ns) ? PLACED : ELSEWHERE;
}

static __always_inline int asked(__u32 kind, int dfd, void *pathname, __u32 flags, long result);

// Write what a task asked for whose outcome was passed over, while the name is there.
static __always_inline void unseen(struct note *note)
{
	asked(note->kind == COLLECTOR_LOOK_UNSEEN ? COLLECTOR_LOOK_UNSEEN : COLLECTOR_OPEN_UNSEEN, note->dfd,
	      (void *)note->name, note->flags, 0);
}

// A task begins to ask for a file by a name.
static __always_inline int asks(__u32 kind, int dfd, void *name, __u32 flags)
{
	__u64 id = bpf_get_current_pid_tgid();
	struct note note = { .name = (unsigned long)name, .kind = kind, .flags = flags, .dfd = dfd };
	struct note *before;

	if (!watches_of(id >> 32))
		return 0;
	// One asked for before it, whose name the kernel still holds: a program that is started
	// keeps its name while what it is run with is opened.
	before = bpf_map_lookup_elem(&notes, &id);
	if (before)
		unseen(before);
	if (bpf_map_update_elem(&notes, &id, &note, BPF_ANY))
		one_lost(COLLECTOR_LOST_NO_ROOM);
	return 0;
}

// `do_file_open`, or `do_filp_open` in kernels before it.
SEC("kprobe")
int BPF_KPROBE(on_open_asked, int dfd, void *name, const struct open_flags *op)
{
	return asks(COLLECTOR_OPEN_UNSEEN, dfd, name, BPF_CORE_READ(op, open_flag));
}

// `filename_lookup`.
SEC("kprobe")
int BPF_KPROBE(on_look_asked, int dfd, void *name)
{
	return asks(COLLECTOR_LOOK_UNSEEN, dfd, name, 0);
}

// How it came out was sent, or is nothing to send.
static __always_inline void came_out(void)
{
	__u64 id = bpf_get_current_pid_tgid();

	bpf_map_delete_elem(&notes, &id);
}

// A file is about to be opened: `security_file_open`. One by no name, as by a handle, is sent
// here; of one by a name it is noted that there is an outcome to see.
SEC("kprobe")
int BPF_KPROBE(on_open_begun, struct file *file)
{
	__u64 id = bpf_get_current_pid_tgid();
	__u32 watches = watches_of(id >> 32);
	struct task_struct *task;
	struct scratch *s;
	struct note *note;
	struct path path;
	int placed;

	if (!watches)
		return 0;
	task = (struct task_struct *)bpf_get_current_task();
	if (BPF_CORE_READ_INTO(&path, file, f_path))
		return 0;
	placed = where(task, path.mnt);
	// The open underneath one that is seen too, or of what has no place at all, as a pipe.
	if (placed == NOWHERE)
		return 0;
	note = bpf_map_lookup_elem(&notes, &id);
	if (note) {
		note->placed = 1;
		return 0;
	}
	s = start(COLLECTOR_OPEN_UNNAMED, id >> 32, watches);
	if (!s)
		return 0;
	s->record.other = BPF_CORE_READ(file, f_flags);
	walk(s, task, &path);
	if (placed != PLACED) {
		s->record.flags &= ~COLLECTOR_WHOLE;
		s->record.flags |= COLLECTOR_ELSEWHERE;
	}
	send(s);
	return 0;
}

// Every file that is opened passes here, however it was asked for.
SEC("fexit/security_file_open")
int BPF_PROG(on_open, struct file *file, int refused)
{
	__u64 id = bpf_get_current_pid_tgid();
	__u32 process = id >> 32;
	__u32 watches = watches_of(process);
	struct task_struct *task;
	struct scratch *s;
	int placed;
	long wrote;

	if (refused || !watches)
		return 0;
	// One with no note was sent as it began.
	if (!bpf_map_lookup_elem(&notes, &id))
		return 0;
	task = (struct task_struct *)bpf_get_current_task();
	placed = where(task, file->f_path.mnt);
	if (placed == NOWHERE)
		return 0;
	s = start(COLLECTOR_OPEN, process, watches);
	if (!s)
		return 0;
	s->record.other = file->f_flags;
	wrote = bpf_d_path(&file->f_path, s->data, COLLECTOR_NAME);
	if (wrote > 0 && wrote <= COLLECTOR_NAME) {
		s->record.name_bytes = wrote;
		// A file among another's mounts has a path there, which is not one here.
		if (placed == PLACED)
			s->record.flags |= COLLECTOR_WHOLE;
		else
			s->record.flags |= COLLECTOR_ELSEWHERE;
	} else {
		struct path path;

		if (!BPF_CORE_READ_INTO(&path, file, f_path))
			walk(s, task, &path);
	}
	send(s);
	came_out();
	return 0;
}

// A file that was asked for and not found, or not opened, or whose outcome was not seen: the
// name as it was asked for, and the folder it was asked from. The kernel has no file to give
// the path of: a link along the name is not followed here.
static __always_inline int asked(__u32 kind, int dfd, void *pathname, __u32 flags, long result)
{
	__u32 process = this_process();
	__u32 watches = watches_of(process);
	struct task_struct *task;
	struct scratch *s;
	const char *name = 0;
	struct path path;
	long wrote;

	if (!watches)
		return 0;
	s = start(kind, process, watches);
	if (!s)
		return 0;
	s->record.result = result;
	s->record.other = flags;
	// The name is the first thing a `struct filename` holds, in every kernel.
	bpf_probe_read_kernel(&name, sizeof(name), pathname);
	wrote = bpf_probe_read_kernel_str(s->data, COLLECTOR_NAME, name);
	if (wrote <= 0) {
		send(s);
		return 0;
	}
	s->record.name_bytes = wrote;
	if (s->data[0] == '/') {
		send(s);
		return 0;
	}
	task = (struct task_struct *)bpf_get_current_task();
	if (dfd == COLLECTOR_AT_FDCWD) {
		if (!BPF_CORE_READ_INTO(&path, task, fs, pwd))
			walk(s, task, &path);
	} else if (dfd >= 0) {
		struct fdtable *table = BPF_CORE_READ(task, files, fdt);
		struct file **files = BPF_CORE_READ(table, fd);
		struct file *folder = 0;

		if ((unsigned int)dfd < BPF_CORE_READ(table, max_fds))
			bpf_probe_read_kernel(&folder, sizeof(folder), &files[dfd]);
		if (folder && !BPF_CORE_READ_INTO(&path, folder, f_path))
			walk(s, task, &path);
	}
	send(s);
	return 0;
}

// The kernel lets go of a name (`putname`). When how it came out was passed over, the note is
// still there, and the name, and the folder it was asked from.
SEC("kprobe")
int BPF_KPROBE(on_unseen, void *name)
{
	__u64 id = bpf_get_current_pid_tgid();
	struct note *note = bpf_map_lookup_elem(&notes, &id);

	if (!note || note->name != (unsigned long)name)
		return 0;
	unseen(note);
	came_out();
	return 0;
}

#define O_PATH 010000000

static __always_inline int open_failed(int dfd, void *pathname, const struct open_flags *op, long result)
{
	__u32 flags = BPF_CORE_READ(op, open_flag);

	if ((unsigned long)result < (unsigned long)-4095) {
		// `on_open` said how it came out, or was passed over and the note is left; but of
		// what is opened to be named only, or has no place, there is nothing it says.
		__u64 id = bpf_get_current_pid_tgid();
		struct note *note = bpf_map_lookup_elem(&notes, &id);

		if (note && (!note->placed || flags & O_PATH))
			came_out();
		return 0;
	}
	asked(COLLECTOR_OPEN_FAILED, dfd, pathname, flags, result);
	came_out();
	return 0;
}

// The function every open goes through, under the name each kernel gives it.
SEC("fexit/do_file_open")
int BPF_PROG(on_open_failed, int dfd, void *pathname, const struct open_flags *op, long result)
{
	return open_failed(dfd, pathname, op, result);
}

SEC("fexit/do_filp_open")
int BPF_PROG(on_open_failed_before, int dfd, void *pathname, const struct open_flags *op, long result)
{
	return open_failed(dfd, pathname, op, result);
}

// A file asked about by its name and not opened: whether it is there, what it is, where a
// link leads. Every such question passes here. One that found the file has the file, which
// is walked to the process's root; one that did not has the name as it was asked.
SEC("fexit/filename_lookup")
int BPF_PROG(on_look, int dfd, void *pathname, unsigned int flags, struct path *found, struct path *root,
	     int result)
{
	__u32 process = this_process();
	__u32 watches = watches_of(process);
	struct task_struct *task;
	struct scratch *s;
	struct path path;

	if (result) {
		asked(COLLECTOR_LOOK_FAILED, dfd, pathname, 0, result);
		came_out();
		return 0;
	}
	if (!watches)
		return 0;
	s = start(COLLECTOR_LOOK, process, watches);
	if (!s)
		return 0;
	task = (struct task_struct *)bpf_get_current_task();
	if (!bpf_probe_read_kernel(&path, sizeof(path), found)) {
		walk(s, task, &path);
		// A file among another's mounts has a path there, which is not one here.
		if (where(task, path.mnt) != PLACED) {
			s->record.flags &= ~COLLECTOR_WHOLE;
			s->record.flags |= COLLECTOR_ELSEWHERE;
		}
	}
	send(s);
	came_out();
	return 0;
}
