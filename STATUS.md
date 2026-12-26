# Project Rust status

This file is the single list of what exists in Project Rust, what is
being built now, and what still has to be made. Work items have names, not
numbers. When something is added, finished or found missing, update this file
in the same pull request. Git history and pull requests record when and how
each change happened.

An item counts as **done** only when its test passes in GitHub Actions (or on
the target PC, where the item says so). An open pull request or a stub does
not count.

## The 1.0 goal

Install Project Rust on the HP Pavilion Gaming Desktop TG01-2260xt and use
it as a normal desktop. Firefox, Discord, Steam and Aim Lab must work. The
kernel implements the Linux system-call ABI, so stock Linux programs run
unmodified. Hardware scope, exclusions and priorities are in
[docs/VISION.md](docs/VISION.md).

## What exists

Each area lists what works today and the test that shows it.

| Area | What works | Proven by |
|---|---|---|
| Boot | UEFI loader reads the kernel, exits boot services and hands over a validated boot information block; the kernel builds its own page tables | `make boot-test` (QEMU + OVMF) |
| Firmware discovery | ACPI (RSDP/XSDT), MADT, FADT, MCFG and a bounded AML inventory; UEFI memory map inventory and usable-memory plan | Rust `cargo test`, boot test |
| CPU and interrupts | GDT, IDT, TSS with IST stacks, exception handling, CPUID discovery, local APIC and timer | boot test counts timer ticks; fault-delivery QEMU tests |
| Memory management | Physical page allocator, cache/PAT policy, direct map, page-table commit and unmap, MMIO registry, address-space build and teardown | Rust `cargo test`, boot test |
| Scheduler | Kernel threads that take turns on each CPU | boot test (two threads alternate output) |
| Multicore | AP startup through the real-mode trampoline, per-CPU state, TLB shootdown; programs run on up to 16 processors at the same time | boot test (all QEMU vCPUs run programs and come online), `make busybox-test` (threads that only end if they run at the same time) |
| User mode | Ring 3 entry, `syscall`/`sysret`, static ELF loading | `make qemu-user-write-return-test`, `make qemu-user-exit-status-test` |
| Storage | NVMe and PCI discovery; ext4 reading on demand; everything that programs change in files and directories is saved through the filesystem's journal, so that a power cut leaves the state before or after a save | `make qemu-ext4-test` starts again from the disk it wrote; `tools/test_ext4_writeback.py` compares random changes and power cuts with `e2fsck` and `debugfs` |
| Linux syscalls | Files, directories, paths, symlinks, `stat` family, memory mapping with `mremap` and `MADV_DONTNEED`, process identity, enough to run a BusyBox shell script | `make busybox-test` |
| Sound | A program plays sound on a USB sound card through ALSA's interface; the card reads the program's buffer directly | `make busybox-test` compares QEMU's recording |
| Terminal | Serial input and output with line editing, echo, termios settings, a controlled session, and waiting `read`, `poll` and `select` | Rust `cargo test`, boot test (`/init` probe) |
| Signals | Sending, handlers, masks, interrupted waits, `SIGCHLD` and terminal signals; page faults and other processor exceptions of a program run its handler or end it, not the kernel | Rust `cargo test`, `make busybox-test` (`trap`, `kill`, `wait` and a program that faults) |
| Debian | An unmodified Debian starts its own `init`, asks for name and password on the serial console and runs commands in the login shell | `make debian-test` |
| Starting programs | `execve` and `execveat` replace the running program: static and PIE ELF files, `PT_INTERP`, nested `#!` scripts, arguments and environment | boot test (`/init` probe), `make busybox-test` |
| Dynamic executables (partial) | Loads a PIE main program and its `PT_INTERP` interpreter, builds the initial stack with `AT_BASE`/`AT_ENTRY` and enters the interpreter, which applies the relocations | boot test (synthetic interpreter fixture) |
| Source code | The kernel crate `kernel/rust`, the UEFI loader `boot/uefi`, the `installer` and the `desktop`, all Rust | `cargo test` in `make check-boot` and `make check-desktop`, boot test |
| CI | Path-selected host checks, native build and QEMU boot tests on every PR; the repository owner reviews and merges validated PRs | GitHub Actions |

## Behavior in detail

The kernel performs pipe and pipe2 creation plus reads and writes. Each
pipe holds 64 KiB, as on Linux, and `F_SETPIPE_SZ` cannot change that. Creation preserves lowest-free descriptor selection, resource
slot allocation, close-on-exec and nonblocking flags. I/O includes EOF/EAGAIN,
wrapped copies, PIPE_BUF atomicity, SIGPIPE process
exit, and EPIPE when the signal is handled or ignored; a handler runs. A pipe made with
`O_DIRECT` keeps each write as a message of its own; `F_SETFL` cannot change that later.
Named pipes (`mkfifo`, `kernel/rust/src/syscall/named_pipes.rs`) work the same way; `open`
waits for the other side. Their files last until a restart, like those of sockets. `mknod`
makes no devices.

The kernel handles utime, utimes, futimesat and utimensat. It validates both
timestamps before updating a snapshot row, samples the clock once for
current times and ctime, and marks changes for the next save.

`chroot` gives a process another root ([docs/PROGRAMS.md](docs/PROGRAMS.md)). A process can have its own view of the files, which it changes with `mount`, `umount2` and `pivot_root`. The kernel validates capability-gated swapon, swapoff and acct requests, plus syslog action/buffer arguments. The capability-gated vhangup syscall revokes the caller's controlling terminal and signals its foreground group. There is no kernel log content yet.

`capget(2)` and `capset(2)` handle the effective, permitted and inheritable sets
with the v3 header: the version-only probe, the mask of capabilities 0–40 and the
rule that capabilities can only be dropped.

The kernel handles open(2), openat(2) and creat(2), including ext4 path and symlink resolution, file and directory permission checks, creation/truncation order, separate directory/file descriptions, and close-on-exec descriptors.
The kernel implements fallocate(2) mode-zero allocation for writable regular files, materializing original rows and extending the bounded snapshot without shrinking existing files.

The process table answers and enforces the PID and session leader rules for
getpgid, getsid, setpgid and setsid. `pidfd_open` works for every process: the
descriptor becomes readable when the process ends, `waitid` and
`pidfd_send_signal` take it, and it never stands for a later process with the
same number. Missing: `pidfd_getfd` from another process, custom siginfo
payloads, and handles for single threads. The CPL3 `/init` probe checks pidfd
creation, close-on-exec, self-signal zero, self-`getfd`, live-target
`process_mrelease` and invalid pidfd arguments.

The kernel implements `process_vm_readv` and `process_vm_writev` within the
calling process. It imports both iovec arrays before copying, checks the
correct read/write permissions for every nonempty range, supports overlapping
self-copies and returns the shorter stream length. Flags, oversized iovec
counts and aggregate lengths return `EINVAL`; non-current PIDs return
`ESRCH`; transfers between processes are not supported yet.

`rseq` registers and unregisters with its alignment and length checks.

A program can leave the users, the processes, the network and the System V semaphores and memory of the
computer for its own, as an ordinary user too ([docs/PROGRAMS.md](docs/PROGRAMS.md)).
`setns` cannot join such a namespace: it returns EINVAL, or EBADF for a closed
descriptor.

`set_robust_list` and `get_robust_list` work for the current task.

The kernel handles `prctl` name and integer buffers, parent-death signal, dumpability,
keep-caps, bounding set queries, timer slack, subreaper,
no-new-privileges and transparent huge page flags. Process reset restores the
initial controls and credential changes read the same keep-caps flag.

With `seccomp`, or `prctl(PR_SET_SECCOMP)`, a program gives up system calls for good.
Its filters (`syscall/seccomp.rs`) look at the number, address and arguments of each
call and let it pass, give it an error, send `SIGSYS`, or end the thread or the
process. New threads, child processes and programs that it starts keep the filters,
and a filter can be put on all threads at once. Without `CAP_SYS_ADMIN` a program first
has to set no-new-privileges. All programs together can have 64 filters with 32,768
steps. Filters cannot pass a call to another program (`SECCOMP_RET_USER_NOTIF`) or to a
debugger, and nothing is logged. With `prctl(PR_SET_SYSCALL_USER_DISPATCH)`
(`syscall/user_dispatch.rs`) a program gets the calls of its own code as `SIGSYS`, which Wine uses for Windows
programs that make the system calls of Windows themselves.

A program that a processor exception ends is named on the serial port, with the place in
its file, the address it used and the number of free pages.

The kernel dispatches getuid/geteuid/getgid/getegid and getresuid/getresgid through
the shared six-word process identity table; getres* validates all output
ranges before copying the three-word ID triplet.

The kernel dispatches setuid/setgid, setreuid/setregid, setresuid/setresgid and
setfsuid/setfsgid through the existing credential transactions, which keep
real/effective/saved/filesystem IDs synchronized and enforce UID capabilities.

The kernel dispatches `reboot`, reading the effective capability snapshot and
updating the shared Ctrl-Alt-Del policy byte. A program with `CAP_SYS_BOOT` can turn
the computer off, stop it or restart it ([docs/POWER.md](docs/POWER.md)). The kernel
first saves all files and shuts the disk down. This works in QEMU
(`make qemu-power-test`), also with Debian's own `poweroff` (`make debian-test`); on the
target PC the desktop's button turns the computer off. The power button does nothing, and the computer cannot sleep.

Programs can lock files against each other (`kernel/rust/src/syscall/locks.rs`):
whole files with `flock`, and ranges of bytes with `fcntl`, for a process or for
an open file. 512 locks can exist at once. A wait in a circle is not found: the
programs then wait until one of them is ended.

`mmap`, `munmap`, `mprotect`, `mremap` and `MADV_DONTNEED` change the
running process's mappings. Mappings can be anonymous or hold a regular file,
at a chosen, hinted or free address, with enforced read, write and execute
rights. Private file mappings keep their inode and offset across descriptor
closure and fork; they can grow or move with `mremap`, and `MADV_DONTNEED`
reloads the original file bytes. A page gets its memory when it is first used, and private file pages are
read then. `MAP_SHARED` mappings alias ext4 snapshot frames for coherent I/O and
writeback, also after the file got longer or shorter. Those that can only be read take no memory
for the whole file until somebody changes it.
Files of `memfd_create`, files in `/dev/shm` and shared memory without a file have pages of their own, only for
the parts that are used. They can be larger than the memory, and grow and shrink while
they are mapped, also with `mremap`.

The kernel dispatches `brk(2)`, derives the initial break from the validated ELF plan, grows the heap past its pre-mapped reserve page by page, zeroes newly exposed bytes, preserves the break on invalid requests, and resets per-process break state.

`arch_prctl` sets and reads the FS base, through which Linux programs find a thread's own
data, and the GS base, which Windows programs use. The exit path restores the original FS
base.

The kernel dispatches both `getgroups` and `setgroups`; it validates the count,
CAP_SETGID, input range and all IDs before replacing the supplementary list.

The kernel dispatches `time`, `times`, `clock_gettime`, `clock_getres`,
`gettimeofday`, `clock_settime`, `settimeofday`, `adjtimex` and
`clock_adjtime`. The shared TSC calibration, boot epoch and timezone
state serve all of them.

nanosleep and clock_nanosleep wait for a TSC deadline. Other processes run during a sleep. A signal handler ends
it with EINTR and the time that was left.

The read-only `adjtimex` and `clock_adjtime` paths validate clock IDs,
capabilities and modes and fill the unsynchronized timex record.

The terminal on the serial port (`syscall/terminal.rs`) reads what is typed,
edits lines, echoes, converts output as the termios settings say, and controls
one session with its foreground group. The capability-gated `vhangup` syscall
sends SIGHUP and SIGCONT to that group's processes, flushes queued input and
releases the terminal so its session leader can reopen it. A read waits for
input unless the descriptor is non-blocking. `poll`, `ppoll`, `select` and `pselect6` wait for
descriptors with a time limit. The built-in device files can change their owner
and mode, which last until the next start.
Pipe `FIONREAD` reports the buffered-byte count; all user buffers are validated
before copy-in or copy-out.

The kernel dispatches sysinfo(2), validates the complete 112-byte user output
before reading kernel state, and supplies TSC uptime, the average load, the number of threads and
page-allocator RAM totals to the record.

The kernel dispatches `uname`, `sethostname` and `setdomainname`, including capability
checks, user-range validation and zero-padding of updated fields.

Random numbers come from RDRAND, or from a bounded mix of TSC values without it.

The NVMe driver uses one I/O queue and writes with Force Unit Access where the
journal needs it. Up to 32 reads, 8 writes and a flush go on while programs run
(`make qemu-save-test` measures that on a slow disk). A program that reads a file
or uses a mapped page holds up the others for at most a quarter of a millisecond
while the disk works.

A new descriptor gets the lowest free number. Pipes, eventfds and open files are
counted by reference. Eventfds support semaphore reads and report counter overflow.

The kernel implements Linux dup, dup2 and dup3 and the fcntl F_DUPFD, F_DUPFD_CLOEXEC, F_GETFD, F_SETFD, F_GETFL and F_SETFL commands. Descriptor type bits, close-on-exec state, shared-resource reference counts and per-description status flags are preserved.

`fsync`, `fdatasync`, `syncfs` and `sync_file_range` all save every change before they return ([docs/EXT4.md](docs/EXT4.md)).

`umask` keeps a mask per process, and file creation applies its 9 permission bits.

The kernel dispatches ioprio_get/ioprio_set to the existing validator using the
current task's kernel-owned priority word.

`fadvise64` and `readahead` check their arguments; the hints have no effect.

Read preserves console EOF and first-byte writable-range validation, and routes eventfd, pipe and regular-file reads. Pipe reads retain zero-count, EOF/EAGAIN, wrapped-copy and head/count behavior; eventfd reads retain eight-byte counter and semaphore semantics. Regular-file reads validate the pinned open description and access mode, clip the writable user range at EOF and read through the shared ext4 snapshot/disk view. `read` advances the shared file offset; `pread64` goes through the same validated ext4 read path using its explicit offset without changing the shared open-description position. Both stamp atime after positive reads. Write routes console, eventfd, pipe and regular-file descriptors. Console writes retain the 4-KiB short-write limit and full-source validation; eventfd and pipe writes retain their counter, PIPE_BUF and SIGPIPE behavior. Regular-file writes validate the writable open description and complete source span, materialize the pinned row, grow within the bounded snapshot, mark the shared inode row dirty and update data times. `write` advances the shared open-description offset; `pwrite64` validates its signed offset and leaves the shared offset unchanged.

`lseek(2)` file offsets are shared by duplicated open descriptions, and directory seeks must land on validated record boundaries.

An unknown system call number returns ENOSYS. The kernel creates files, directories and symlinks and handles link, rename, unlink,
rmdir and their *at forms. Space for the parent and the new inode is reserved
before a name is published. The sync family checks its descriptor and enters the kernel root only for data that can be written.
Calls whose facility does not exist yet, such as
System V queues, extended attributes, kernel modules and new tasks, check
privileges, flags, user memory and descriptors before returning their errno.

Programs share System V memory with `shmget` and `shmat` ([docs/PROGRAMS.md](docs/PROGRAMS.md#system-v-memory)).

Programs can watch files and directories of the disk with `inotify`. Without a
watch, file operations only look at one counter. Missing: news about files that
appear in `/dev` or change in `/sys`, about programs that start, and
`IN_DELETE_SELF` for a deleted file that is still mapped, which comes only when
its inode is used again. A file with several names is reported under one of them.

The kernel handles chmod, fchmod, fchmodat, fchmodat2, chown, lchown, fchown
and fchownat. The shared inode is updated after ownership, capability and
group checks. Actual changes update ctime and record which fields can be
written back to the original ext4 inode.

The kernel handles stat, lstat, fstat, newfstatat and statx. Path queries and
pinned descriptors share the ext4 inode and timestamp snapshot. Console,
pipe and eventfd metadata use their Linux layouts. The output record is
checked in full before copy-out.

The kernel dispatches `chdir(2)` and `fchdir(2)`. Both require search permission
on the destination before changing cwd. The selected directory stays pinned
after the last descriptor closes. Path lookup, fchdir and getdents64 share
the directory descriptor checks.

The kernel dispatches `getdents64(2)` over validated ext4 disk and RAM directories.
It skips deleted records, shares the next visible cookie across duplicates,
and writes whole Linux dirent64 records with zero padding. Positive reads
update atime. Short reads leave the first unreported entry pending.

readlink(2) and readlinkat(2) resolve the final component without following it, reject non-symlinks, validate the output span, return an unterminated target prefix, and update atime after a positive copy.

iopl and ioperm keep argument and port-range validation, the no-op disable paths, and the CAP_SYS_RAWIO check; user port I/O remains unavailable.

`getpriority` and `setpriority` work for threads, process groups and users; the `nice` value
changes how much processor time a thread gets ([docs/PROCESSORS.md](docs/PROCESSORS.md)).

The kernel dispatches access, faccessat and faccessat2 to ext4 inode permission
checks, including real-ID versus filesystem-ID selection, final-symlink policy
and AT_EMPTY_PATH descriptor/current-directory handling.

`mincore` reports which pages have a frame.

`close_range` closes a range or marks it close-on-exec.

The kernel validates and rounds ranges for msync, mlock, munlock, mlock2 and
mincore. Pages never lose their frames, so `mlock` only loads the range, and
munlock has no effect. mlockall only checks its flags and loads nothing. The kernel also handles madvise alignment checks and protection-key validation. Other
`madvise` hints than `MADV_DONTNEED` have no effect, and no protection keys are available.

The kernel owns membarrier validation, supported-command queries and reset of the
private-expedited registration flag for each process.

`sched_rr_get_interval` reports a quantum of zero.

`fork`, `vfork` and the process forms of `clone` create processes
(`kernel/rust/src/process.rs`, [docs/PROGRAMS.md](docs/PROGRAMS.md)). A
child gets its parent's memory, of which a page is copied when one of them writes to it, or borrows it until it ends
after `vfork`, and shares the open files. Up to 1024 threads share the
processors: who has used the least time runs next, so threads that mostly wait go
before those that compute ([docs/PROCESSORS.md](docs/PROCESSORS.md)). `wait4` and `waitid`
collect ended children, children of an ended process go to the first one, and
blocking reads and writes of pipes and eventfds wait for the other side. A blocking
write to a pipe or stream socket ends only when everything is written, or when a
signal, an error or the time limit of the socket stops it; it then returns how much was written.
`sendfile` and `copy_file_range` (`kernel/rust/src/syscall/send_file.rs`) copy from files without the
program, 64 KiB at a time, and let others run after each MiB. `splice` and `tee` (`kernel/rust/src/syscall/splice.rs`)
do the same with pipes, at most 64 KiB for each call; `vmsplice` is missing. Up to
1024 pipes and 2048 eventfds can exist
at once in the whole system. `epoll`
(`kernel/rust/src/syscall/epoll.rs`) watches them, the terminal and other
`epoll` instances, with level, edge and one-shot reports, and also `timerfd`
and `signalfd` (`kernel/rust/src/syscall/event_files.rs`, 64 in all). Up to 256 `epoll`
instances can have 2048 watches together. Unix
sockets (`kernel/rust/src/syscall/sockets.rs`, 1024 in all) work as pairs and
with names, which are abstract (the kernel chooses one if a program gives none) or files that last until a restart. They pass open files (at most 1024 messages with files wait at a time) and tell who sent something. Netlink sockets exist for news
about devices, and for questions and news about the network. The
CPL3 `/init` probe checks separate and shared memory, a pipe wait and exit
status collection. Resource usage is reported as zero.

`timer_create` makes timers (at most 512 for all processes, `syscall/timers.rs`) for the usual clocks and for processor
time. They send a signal with a value to the process or to one of its threads, and `timer_getoverrun` tells how often a timer
ended before the program took its signal.

`rt_sigpending` reports the blocked signals that wait for the caller.

`clone` also creates threads, with the flags that `pthread_create` uses. They
share the memory, open files, working directory, ids and signal handlers of
their process, and each has its own number, registers, thread pointer, signal
mask, alternate stack and name. `exit` ends one thread, clears the word that
`set_tid_address` or `clone` named, wakes a waiter and marks the robust futexes
it holds; `exit_group`, a fatal signal and `execve` end all others
(`process/threads.rs`).

Futexes wait, wake, requeue and wake with an operation, with time limits and
bit sets, also across processes that share the memory. `futex_wait` and
`futex_wake` work alike, `futex_waitv` waits for up to 128 at once, which Proton uses for the
objects of Windows programs, and `futex_requeue` moves waiters.
Locks with priority inheritance (`process/inherit.rs`), which sound servers use, let their
owner run with the highest real-time priority of the threads that wait for it. The thread probe on the
BusyBox disk checks all of this from user mode.

The kernel routes signal calls and exit requests. It validates the targets and permissions of kill, tkill,
tgkill, rt_sigqueueinfo and rt_tgsigqueueinfo, whose value reaches the receiver, and sends signals to processes and groups. A
signal is acted on when its receiver leaves a system call or waits in one: it
is ignored, ends the process or runs a handler on the normal or alternate stack
(`process/signal_frame.rs`), which `rt_sigreturn` leaves with all registers
restored. Waiting calls end with EINTR or start again (`SA_RESTART`).
`rt_sigsuspend`, `ppoll` and `pselect6` use their own mask, and
`rt_sigtimedwait` takes a signal without a handler. An ended child sends
`SIGCHLD`; Ctrl-C, Ctrl-\ and window changes signal the foreground group and
the end of a session leader sends `SIGHUP`. Signals from 32 on wait as often as they were sent, each with its
value (at most 1024 for all processes, `process/signals.rs`). Nothing stops. Process reset clears the action table, mask
and alternate stack. The exit adapter restores a saved FS base, truncates the
exit status to eight bits, and prepares the CPL0 IRET frame; the
kernel-root exit trampoline performs the retained-root switch.

`sched_setaffinity` keeps a thread on some of the processors, and `sched_getaffinity` tells on
which. The first process always runs on the first one.

The kernel dispatches the single-node `mbind`, `set_mempolicy`,
`get_mempolicy`, `set_mempolicy_home_node`, `migrate_pages` and
`move_pages` syscalls. It validates ranges, node masks, capabilities and
page-location arrays; the kernel keeps the policy of the task. Each readable page
reports node zero, each unreadable page reports `-EFAULT`, and a nonzero
target node reports `-ENODEV`.

`personality` keeps a 32-bit value and returns the previous one.

`sched_setscheduler`, `sched_getscheduler`, `sched_setparam` and
`sched_getparam` work for any thread. Real-time threads go before all others. Raising a
priority needs a right or the limits `RLIMIT_RTPRIO` and `RLIMIT_NICE`.

`getcpu` reports the processor and node 0.

A process can change its own limits with `setrlimit` and `prlimit64`, and its children
and programs inherit them. Those for descriptors (1024 at first and at most 4096, as on Linux), for the stack of the next
program (at most 8 MiB) and for priorities count.

`readv` reads from the console, pipes and regular files. Regular-file vector reads preserve the shared open-description offset, per-vector range checks, partial-read results and atime updates; eventfd readv remains unsupported.

Files can be opened for appending (`O_APPEND`): each write goes to the end.

`writev(2)` works for console, pipe and regular-file descriptors. It validates
the complete iovec array and every non-empty source span before any output,
writes console vectors in order, and gathers pipe vectors while preserving
PIPE_BUF atomicity and SIGPIPE behavior. Eventfd
writev remains unsupported. `preadv`, `pwritev`,
`preadv2` and `pwritev2` read and write files at a position. For files, the second forms refuse
every flag but `RWF_HIPRI`, for example the one to wait until the data is on the disk
(`RWF_DSYNC`).

`getrandom` handles the Linux flags, zero counts and partial reads.

Unit tests run the UEFI loader (`boot/uefi/`) against a pretend firmware:
loading, refusing bad files, and stopping the firmware.

`truncate` and `ftruncate` resize files; the next save writes that to the disk.

## Still to build, in order

Each item starts when the one before it is done. Where an item needs
something from a later item, build that piece as part of the current item.

### 1. Debian userland boots to a login shell

The login works. **Test:** `make debian-test` boots a pinned, unmodified Debian
root filesystem under QEMU, logs in on the serial console and checks a shell
command's output ([docs/DEBIAN_TEST.md](docs/DEBIAN_TEST.md)). GitHub Actions
requires it for every change to the kernel.

These parts of a Linux userland are still missing. Later items need most of
them, so each is built with the first item that does:

- **Memory:** All programs together get the largest free range of the computer's memory, without what the kernel keeps for itself. `MAP_SHARED` aliases 4 KiB-block ext4 snapshot frames for
  coherent shared I/O and writeback. The contents of these files
  share up to 256 MiB of memory, and those that are saved and that nobody has open
  make room for others. Of files longer than 32 MiB only the changed parts are there, so they can have up to 512 GiB. Still missing:
  writable shared mappings of files longer than 256 MiB;
  growing a shared mapping of a file on the disk with `mremap`; processes that use the same program or
  library each have their own copy of the pages they use; a program's file can be
  overwritten while it runs, and pages not read yet then have the new contents; those that a private mapping of a file on the disk has read keep the old ones. A process that has more than 288 private file mappings cannot grow
  the others, and `MADV_DONTNEED` keeps their contents.
- **Processes:** `execve` of set-user-ID files with their owner's rights. Only one
  processor at a time is in the kernel for programs, so many system calls at the same time wait for each other. The whole system can
  have 2044 regular files and 256 directories open at once, but no more than
  about 2000 different ones, because it keeps 2048 files' metadata in memory.
- **Signals and terminals:** stopping and continuing processes (job control).
- **`/dev`, `/proc`, `/sys`:** in `/proc` ([docs/SYS.md](docs/SYS.md)) most of `sys`; `/sys` beyond the screen, the sound card,
  input devices and the processors (not how fast they are, `cpufreq`); `mount` for all three.
- **Limits:** those for memory, processor time, file sizes, locked memory, signals and the
  number of processes are kept, but nothing is refused because of them.
- **Files:** extended attributes (no file has any).
- **Threads and futex:** `clone3`, moving waiters to a lock with priority
  inheritance (`FUTEX_CMP_REQUEUE_PI`), `sched_getattr`,
  user and group ids and the priority of a single thread.
- **Reading files:** all programs still wait for the disk when one looks up a name
  or lists a directory that is not in memory, starts a program, changes or shares
  a file for the first time, or passes an unread mapped page to a system call.
- **Saving files** ([docs/EXT4.md](docs/EXT4.md)): a full disk is reported only by
  `fsync` and its relatives, not by `write`; `fsync` saves all files, not only one;
  `/tmp` and `/run` keep their files after a restart, but not their sockets and named pipes.

### 2. Input and display

The USB controller starts, and programs can read keyboards and mice from
`/dev/input/event0` to `event7`. They can be plugged in and pulled out at any
time. Only the first controller is started. A device whose endpoint reports an
error stays unused until it is plugged in again. Missing: the keyboard lights, more than the simple reports (extra keys of the SK-8165 keyboard and
buttons of the AW720M mouse).

Programs can draw through `/dev/dri/card0`: dumb buffers, also shared through
descriptors, the one mode that the firmware set, one plane, page flips and
partial updates (`make busybox-test` looks at the picture). The kernel copies
each picture to the firmware's frame buffer at once. Missing: atomic mode
setting, and a way to tell when the screen is refreshed, so flips can tear and
are not paced. How long a copy takes on the target PC has not been measured
([docs/SCREEN.md](docs/SCREEN.md)).

Programs look up the screen, keyboards and mice in `/sys`
([docs/SYS.md](docs/SYS.md)), and a netlink socket carries news about them, with
filters. Debian's udev service runs and marks input devices as keyboards and mice
for compositors (`make debian-test`). Files can be opened with `O_PATH`,
and `/proc/self/fd/N` leads to an open file.

A keyboard or mouse can be taken away from a program (`EVIOCREVOKE`).

Project Rust's own desktop ([docs/DESKTOP.md](docs/DESKTOP.md)) has windows, a taskbar and a
launcher. It runs as an ordinary user, draws with the processor, and reads mice and keyboards
directly. X programs such as Steam have windows there, too. The launcher can turn the computer off and restart it. `make check-desktop` uses it with test
apps and looks at the pixels, and `make debian-test` uses it in QEMU with real ones.
Missing: drawing with the graphics card, and giving a game's pictures to the screen directly; pictures of windows on
the taskbar.

**Test:** the desktop shows a window. This passes in
QEMU and on the target PC.

### 3. Networking

virtio-net, then the target PC's Realtek RTL8111/8168 (`10ec:8168`); TCP/IP,
sockets, DNS, TLS-capable. No Wi-Fi or Bluetooth.

The network cards of QEMU work, the kernel gets an address with DHCP, and programs
can use UDP and TCP, which is enough for `curl` to download with HTTPS
([docs/NETWORK.md](docs/NETWORK.md), `make debian-test`). The driver for the
target PC's card exists, but only the part that it shares with an older card in
QEMU was tested. On the target PC the card gets an address and downloads a page. Programs can ask
for the card, its address and the routes, and are told when they change. They join groups of
receivers (multicast), with which devices in the network are found. Missing: IPv6.
Programs read back the socket options that they have set
([NETWORK.md](docs/NETWORK.md)).

**Test:** `curl https://example.com` succeeds. This passes in QEMU. On the target PC
Firefox shows YouTube, which uses TLS.

### 4. Firefox

Firefox shows a page from the network in a window of the desktop and runs its script. Both
run as an ordinary user. The programs that show pages are in Firefox's sandbox: they
limit their system calls, and have their own users, network and an empty root. Its
settings and history are saved on the disk. It shows its first page after about a
quarter of a minute on a real processor in GitHub Actions, and after minutes on an emulated one.

**Test:** Firefox loads a page in QEMU (virtio-gpu, software rendering).
`make debian-test` does this. On the target PC Firefox plays videos from YouTube.

### 5. Audio

Programs can play sound on a USB sound card and record its microphone through `/dev/snd`, in the format of
ALSA ([docs/SOUND.md](docs/SOUND.md)). `make busybox-test` compares every frame with
the recording of QEMU's USB sound card, and `make debian-test` does so for Debian's `aplay`.
Both tests also record a USB microphone that they provide themselves, the second one with `arecord`.
A page in Firefox plays its sound through PipeWire.
The udev service knows the sound card. On the target PC a video in Firefox has sound.

Missing: names that one thread gives another (`/proc/self/task/*/comm`); the volume of the
device; and microphones that do not offer 48000 frames a second with 16 bits. There is no
driver for QEMU's virtio-sound, because its USB sound card tests the driver that the
target PC needs.

**Test:** Firefox plays a test tone on QEMU's USB sound card, then on the Pelta.

### 6. Discord

Discord is made with Electron, which contains Chromium. Chromium without a window shows
a page and runs its script, with its whole sandbox: namespaces of users, processes and
the network ([docs/PROGRAMS.md](docs/PROGRAMS.md)) and limited system calls. `make
debian-test` does this with Debian's Chromium.

Discord's own program for Linux updates itself, opens its window and shows the login
screen, drawn by the processor. `make debian-test` does this if Discord's servers answer
([docs/DEBIAN_TEST.md](docs/DEBIAN_TEST.md)). Missing on the way there, without stopping it: the system's D-Bus. When one
of its pages crashes, its crash reporter writes a report ([docs/PROGRAMS.md](docs/PROGRAMS.md)); debuggers cannot control
programs yet. Its
microphone, sound and calls have not been tried.

**Test:** Discord (Electron) reaches its login screen (`make debian-test`).

### 7. GPU acceleration

The kernel starts QEMU's virtio graphics card, and programs draw with it through
`/dev/dri/renderD128` ([docs/GRAPHICS.md](docs/GRAPHICS.md)). `make busybox-test` lets it
fill pictures in the language of its OpenGL and checks every pixel. Debian's Mesa finds the
card and draws with it, and a desktop shows what programs in its windows have drawn, without
a copy (`make debian-test`). Programs also draw with Vulkan: Mesa's Venus driver finds the card,
and `vkcube` turns its cube (`make debian-vulkan-test`). The desktop cannot bring that to the screen yet, because the screen is still
the firmware's and does not take buffers of the card.

For the GTX 1660 SUPER, the core of NVIDIA's open kernel modules is built as a driver of its
own. The kernel loads it with `insmod`, and it starts (`make busybox-test`, where no such card is).
Programs reach it through `/dev/nvidiactl`: NVIDIA's own `nvidia-smi` runs and reports that there is no card.
The driver looks for the card, reads which one it is, and starts it with its firmware when a program opens
`/dev/nvidia0`. On the target PC the card starts, and
`nvidia-smi` shows its memory, temperature and power. There a program also fills a buffer and a picture
with NVIDIA's Vulkan library, and every pixel is right (`make usb-stick`).
The part of NVIDIA's driver that shows pictures on a monitor starts too, behind `/dev/nvidia-modeset`. Whether a program
can show pictures with it on the target PC has not been tried (`make usb-stick` does that).
It can take memory that the card uses too, has timers and work for later, and hears the card's interrupt.
Programs can map its memory, let it use their own, and wait for its news.
Still missing: a desktop that shows its pictures with the card, and NVIDIA's libraries for programs.

**Test:** `vkcube` renders and Mesa reports a hardware device.

### 8. Steam and Proton

Steam and Proton start programs in a container (`bwrap`), which sees other files than the rest
of the system. That works ([docs/PROGRAMS.md](docs/PROGRAMS.md)), also with the container that
Steam brings for its own window ("Steam Runtime 3c"). In it Steam shows its sign-in window,
which `make debian-test` checks on a computer with KVM. Without it QEMU is so slow that Steam gives up on its browser.
Steam also needs 32-bit programs to start games. Those run ([docs/PROGRAMS.md](docs/PROGRAMS.md#32-bit-programs)):
`make busybox-test` checks their system calls, and `make debian-test` runs Debian's `sqlite3` for such
processors. They cannot use sound, controllers or the graphics card directly yet.
Wine, on which Proton is built, runs Windows programs with 64 and 32 bits: it sets up its folders and shows its
Minesweeper, and a program draws with Direct3D 11 through Wine's OpenGL and through Vulkan, drawn by the processor.
`make debian-test` checks this with KVM too.
GE-Proton 11 runs in Steam's container ("Steam Linux Runtime 4"). There a game made with Unity, Daggerfall Unity,
draws its first menu with Direct3D 11. That was tried by hand, without Steam and with the processor drawing, and no test
does it. For that, DXVK must not give up on slow drawing after five seconds.
Missing: signing in, which was not tried, Direct3D with the graphics card, and a game that Steam itself starts.

**Test:** Steam starts and a Proton test game reaches its menu.

### 9. Target PC and installer

Project Rust can start from a USB stick with its disk in memory, and then does not touch the
computer's own ([docs/STARTUP.md](docs/STARTUP.md)). The target PC starts that way, and finds its mouse, keyboard,
microphone and sound at its USB ports. The screen then
shows the messages, and `make usb-stick` makes the files for a stick that tries the graphics card.
`tools/make_install_stick.sh` makes the files for a stick that installs a system. It asks before it erases
the disk, and afterwards the computer starts without the stick. `make qemu-power-test` does this with a small system.
`make system` makes the system for the PC, with the desktop and Firefox ([docs/SYSTEM.md](docs/SYSTEM.md)), and
`make system-test` installs it from a USB stick (`make install-stick`), starts it from the disk and uses it with mouse and
keyboard. It also starts it from a stick that leaves the computer's disk alone (`make desktop-stick`).
Discord and Steam come from their makers when someone starts them for the first time.
Missing: the time zone, newer versions of its programs, and an installation on the target PC, where the desktop
has only run from a stick.

**Test:** Project Rust installs from USB and boots to the desktop on the
HP Pavilion TG01-2260xt.

### 10. 1.0

**Test:** Aim Lab runs on the target PC.

## Known problems

- ext4 metadata reservation does not account for path depth. Syscall-entry
  reclamation keeps only a small fixed reserve, so a deep path or a
  multi-path operation can fill the 2048-row table before the next clean
  boundary.
