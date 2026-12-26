# Programs

How the kernel starts programs, and what they get. `kernel/rust/src/elf64/` starts the
first program, `syscall/exec.rs` all others.

## Which files can be started

- ELF for x86-64, and for the 80386 ([32-bit programs](#32-bit-programs)): fixed (`ET_EXEC`) or position-independent (`ET_DYN`). Both
  can name an interpreter (`PT_INTERP`), as Debian's programs do; it must be `ET_DYN`
  itself and must not name another one. The kernel applies no relocations; the
  interpreter does that, as on Linux.
- At most 32 program headers and 16 segments, two of which the kernel needs for the
  first program's stack and heap.
- Segments must lie inside the file and the user half of the addresses, must not overlap
  or share a page, and must not be writable and executable at once. The entry point must
  lie in an executable one.
- Scripts that start with `#!`.

`PT_TLS`, `PT_NOTE`, `PT_GNU_STACK`, `PT_GNU_RELRO` and other headers are ignored.

## The first program

Before `/init`, the kernel runs a small built-in program
(`kernel/rust/fixtures/bootstrap.rs`), which prints `hello` and checks some system
calls. If it fails, the computer halts. Two QEMU tests damage it on purpose; they find
the places to change by address, which its linker script fixes.

Then the kernel starts `/init` from the disk as process 1. It follows links, checks
permissions as for root and passes the arguments `{"/init"}` and the environment
`{"HOME=/", "TERM=linux"}`. Without `/init` the start goes on. If it cannot be started,
the kernel prints `Project Rust: init: /init could not be started; status (hex): ` with
the step in the high digits and the error in the low two:

| Step | What failed |
| --- | --- |
| `0x100` | finding `/init` |
| `0x200` | it is not a file that root may execute |
| `0x300` | taking down the built-in program or getting memory |
| `0x400` | reading the program; from `0x420` the interpreter |
| `0x500`–`0x700` | planning and loading a fixed program |
| `0x800`–`0xA00` | its stack, mapping and final check |
| `0xB00` | the interpreter of a `#!` script |

A script's first line is read as on Linux: the interpreter and one optional argument
from the first 256 bytes. For `/init` the interpreter must be an ELF file. The first program
must be one for x86-64.

## 32-bit programs

Steam needs them for its games. The processor runs their code itself, so they are as fast as
others; only their system calls cost a little more. They get addresses below 4 GiB: position-independent ones start
at `0x56000000`, their interpreter is at `0xF7000000`, `mmap` gives addresses below that, and the
stack ends at `0xFFFFD000`.

They make system calls with `int 0x80`. The calls have other numbers there, and records with
addresses, times or sizes have another form. `syscall/i386.rs` turns each into the call of a 64-bit
program: it copies such records into the other form and back (`i386/layouts.rs`). The copies are in
64 KiB of the program's own memory at `0x7FFFFFFE0000`, which it cannot address, so nothing in the
kernel has to be kept while a call waits. `/proc/PID/maps` does not show them.
A call that the kernel lacks for such a program fails with `ENOSYS`.

A thread finds its own data through GS. `set_thread_area` and `clone` describe where they are, in
one of three entries of the processor's table that belong to the thread (`process/segments.rs`). From
the first such program on, a change of threads also changes the segment registers if they
differ, which takes some tens of nanoseconds.

A handler of a signal finds the `sigframe` or `rt_sigframe` of the 80386
(`process/narrow_frame.rs`). Filters for system calls see the numbers and the architecture of such a program.

Missing: system calls through a vDSO or `SYSENTER` in 32-bit programs, which C libraries do not need; calls for users with 16-bit
numbers; `modify_ldt`; directories read with the old `getdents`; the sound, controller and graphics
devices, whose requests contain addresses; tracing such a program with `ptrace`.

## Programs started by `execve`

`syscall/exec.rs` handles `execve` and `execveat`. It copies the path, arguments and
environment to kernel memory (at most 1024 strings and 64 KiB, otherwise `E2BIG`), reads
the first page of the file, follows up to five `#!` interpreters, and plans the image
with the same parser as `/init`; the program headers must lie in that first page. The
interpreter's path is read from its place, because `patchelf` puts it at the end of the
file. `PT_DYNAMIC` images without an interpreter (static PIE) can be started too.

The new page-table root starts with the kernel's mappings only. Segments are filled
straight from the file, without loading the whole file. Until that root is complete
every error returns to the caller unchanged. Then the process switches to it and its old
memory is freed, or returned to the parent after `vfork`. The root the first process was
loaded into stays registered with the paging code, so only its user pages are freed.

Descriptors marked close-on-exec are closed and caught signals return to their default
action. Identity, working directory, ignored signals, the signal mask and the other
descriptors stay. Set-user-ID bits are ignored.
`/proc/self/exe` starts the running program again.

## Working directory and root

`kernel/rust/src/syscall/places.rs` keeps both for each process. Each is a directory
of the disk or one in `/proc`, `/sys` or `/dev`. `chroot` needs `CAP_SYS_CHROOT` and
changes where absolute paths and absolute links start, and what `..` does not leave.
Below another root than that of the disk, `/proc`, `/sys` and `/dev` do not exist. As on
Linux, the working directory and open directories stay as they are, so a program that
wants to be confined has to change and close them. `getcwd` then writes `(unreachable)`
in front of a path outside of the root.

After `clone` with `CLONE_FS`, two processes share both and the mask for new files, until
one calls `unshare`. A process that shares them is told in the system call that changes
them, so paths cost nothing more. The number of an ended process is not given to a new
one as long as its directory in `/proc` is somebody's working directory or root.

## When a parent ends

The children of a process that ends go to the closest process above it that asked for them
with `prctl(PR_SET_CHILD_SUBREAPER)`, or else to the first one. A thread that asked with
`PR_SET_PDEATHSIG` gets its signal then. Unlike on Linux, this happens when the parent's
whole process ends, not already when the thread ends that started the child.

## System V semaphores

Programs count numbers up and down together, and wait for them, with `semget`, `semop`,
`semtimedop` and `semctl` (`kernel/rust/src/syscall/semaphores.rs`). Steam uses them to see
whether it already runs. All operations of a call happen at once or not at all, and
`SEM_UNDO` takes back what a process did when it ends. There are at most 128 sets with 2048
semaphores together. A thread that waits runs only when the value that it waits for is
there. If several wait for the same one, the first that runs gets it, while Linux goes by
their order. Missing: `IPC_INFO`, `SEM_INFO`, `SEM_STAT` and `/proc/sysvipc`. System V queues
do not exist.

## System V memory

Programs share memory that they find by a key or a number, with `shmget`, `shmat`, `shmdt` and
`shmctl` (`kernel/rust/src/syscall/shared_segments.rs`). Its pages are a file in memory (see below), so
all who attach it use the same frames and nothing is copied. A segment stays after its programs have ended.
A removed one goes when nobody has it attached any more. There are at most 512. Missing: `SHM_STAT`,
`SHM_INFO`, `IPC_INFO` and pages of 2 MiB.

## Private users and networks

With `clone` or `unshare`, a process can leave the users, the processes, the network and the
System V semaphores and memory of the computer for its own, which Linux calls namespaces
(`kernel/rust/src/namespaces.rs`). An ordinary user may do this. A browser hides the
computer this way from the programs that show pages.

- `CLONE_NEWUSER` gives the process every right, but only over its own namespace. It can
  then use `chroot`, but not open the files of others, set the clock or signal other
  users. Its users and groups get their numbers from `/proc/PID/uid_map` and `gid_map`,
  each written once; an ordinary user can only map itself, and first has to write `deny`
  to `setgroups`. Everyone without a number is shown as 65534. The kernel itself always
  stores the numbers of the whole computer.
- `CLONE_NEWNET` gives an empty network: connecting and sending fail with `ENETUNREACH`,
  and ports and abstract socket names are its own. Sockets that were open before, or
  that another program hands over, still belong to their first network. Giving its loopback an
  address through netlink is not supported, so `bwrap --unshare-net` fails.
- `CLONE_NEWNS` gives an own view of the files; see below.
- `CLONE_NEWIPC` gives own System V semaphores and memory, which end with the last process there.
- `CLONE_NEWPID` hides all processes outside (`process/spaces.rs`). With `clone` it is for
  the new process, with `unshare` for the ones that the caller starts next. The first of
  them has the number 1 and gets the orphans. From inside, no signal ends it that it does
  not handle, and from outside only `SIGKILL` does. When it ends, all others there are
  killed, and only then does its parent hear of it. Afterwards nobody can be started
  there (`ENOMEM`).

The kernel itself uses one number for each process. A namespace counts them from its first
process on, so 1 is followed by whichever number is next in the whole computer, and
programs outside pay for this with one comparison in each system call. `/proc` always
shows the processes of the whole computer. Who has ended, or is outside, is process 0
there in `SO_PEERCRED` and `SCM_CREDENTIALS`. There can be 64 such namespaces, 32 of them
in each other.

`/proc/PID/ns` shows which processes share a namespace. Not supported: joining one with
`setns`, host names, clocks and control groups (`EINVAL`), and `unshare`
of a namespace by a process with several threads. There can be 128 namespaces of users,
and a map has at most 5 lines.

## Private views of the files

With `CLONE_NEWNS` a process gets a copy of the list of mounts, which it can change without
others noticing (`kernel/rust/src/mounts.rs`, `kernel/rust/src/syscall/view.rs`). `bwrap`
builds its containers this way. It needs the right `CAP_SYS_ADMIN`, which every user has in its
own `CLONE_NEWUSER`. The programs outside have no such list. The disk is their root, `/proc`,
`/sys` and `/dev` are always there, and `mount` fails with `EPERM`. Their paths cost one comparison
more.

- `mount` shows a file or directory at a second place (`MS_BIND`), moves a mount, changes its
  rules, or mounts a `tmpfs`, `proc` or `sysfs`. A `tmpfs` exists only in memory, among the
  files that are not saved. Its only option is `mode`. `mount_setattr` changes the rules of
  a mount and of those on it together.
- `MS_RDONLY` is kept to. `nosuid`, `nodev` and `noexec` are only shown.
- `umount2` takes a mount away, and with `MNT_DETACH` those on it too. `pivot_root` changes the
  root of all processes with the view that were at the old one.
- With new users, the mounts from before cannot be taken away one by one or get
  weaker rules, as they may hide something.
- What has something mounted on it cannot be removed or renamed (`EBUSY`).

All views together have at most 512 mounts, and one ends with its last process. A descriptor
knows through which mount its file was opened. The rules for a file, and the path of a working
directory, are those of the nearest mount above it. If two show the same directory, that is the outer one, or the later one if neither
is below the other. `mounts` and `mountinfo` in `/proc`
are always about the process that reads them. `stat` and `statfs` do not tell mounts apart.
Not supported: other file systems such as `devpts`, `mqueue` and `overlay` (`ENODEV`), and passing
changes on to other views; the flags for that are accepted.

## Where things are

| Range | Use |
| --- | --- |
| below `0x7E000000`, 8 MiB | the kernel |
| from `0x555540000000` | a position-independent program, or the address in a fixed one |
| after the program | the heap that `brk` grows |
| from `0x7FFD00000000` | the interpreter |
| below `0x7FFF00000000` | `mmap`, from the top down |
| below `0x7FFFF0000000` | the stack, with an unmapped page below it |

Every process has the kernel at the address where the loader put it, because it lies at the same
address as in physical memory. Programs cannot read it, and `mmap` with a fixed address, `munmap`,
`mprotect` and `mremap` leave it alone: where it is, nothing can be mapped. All other addresses below
`0x7FFFFFFFF000` are free for programs. Windows programs depend on some of them, such as
`0x7FFE0000`, so Wine takes the addresses from `0x10000` to `0x68000000`, from `0x7F000000` to
`0x7FFF0000` and from `0x7FFFFE000000` on before anything else.

The first program has 256 KiB for its stack, and programs started by `execve` have 8
MiB, as on Linux, or less if `RLIMIT_STACK` says so, but never less than 1 MiB. Only used
pages take up memory.

## What a program finds on its stack

The same as on Linux: arguments, environment and the auxiliary vector, below them the
texts and 16 random bytes. `AT_ENTRY` is the entry of the program and `AT_BASE` the
place of the interpreter. There is no `AT_MINSIGSTKSZ`.

`AT_SYSINFO_EHDR` leads to a small library of the kernel's ("vDSO", `syscall/vdso.rs`), with
which the C library finds out the time without a system call: `clock_gettime`,
`gettimeofday` and `time`. It is one file in memory that all programs have mapped, two pages with
the code and with what the processor's clock means, and the kernel changes the second page when
somebody sets the time. The processor time of a process or thread is still a system call. The first
program, which `execve` did not start, and 32-bit programs have no such library, and get zero.

## Memory of a program

`mm/user_memory.rs` manages what the running process maps. The page tables hold every
page, its frame and its rights: `mmap` places a mapping in the highest free range below
`0x7FFF00000000`, and the kernel's checks of user pointers read the same entries. A page
without rights keeps a non-present entry with a software bit set, which holds its
address and its frame.

A page gets its frame when it is first used. Until then its entry is not present but
holds the rights, and for a private file mapping or a segment of a program started by
`execve` also the row of the file and the page in it. The page fault
(`AddressSpace::provide`) then takes a zeroed frame or reads the page from the file.
Pages of the same file next to it, up to 16 in an aligned group, are read at the same
time. The first and last page of a segment, which hold file bytes and zeros, are filled
at once, as is the first process's program. A count for each file of its unread pages
keeps the file's row.

An untouched zero mapping needs no page table for the 2 MiB or 1 GiB blocks that it
covers completely: one entry a level or two higher holds the rights of all their pages. The
table is made when a part of the block is used or changed. So a browser can reserve a
terabyte of addresses at once, and mapping a large range takes less time. The price is that
the first use of each 2 MiB also fills a table.

The kernel never causes such a fault: `accessible`, which every system call asks before
it touches user memory, gives all pages of the range their frames first, and for writing
also breaks up shared ones. If there is no memory left or the file cannot be read, the
system call returns `EFAULT` and a program that touches the page gets `SIGBUS`. `mmap`
succeeds without enough free memory, but not for a writable mapping larger than all
memory.

The price is one page fault for each page or group on its first use. A program that must
not wait then can call `mlock`, which loads the range at once.

A file of `memfd_create` or in `/dev/shm` exists only in memory (`mm/user_memory/memory_files.rs`). It has
page tables of its own, where the address is the place in the file, and its frames come
from the same memory as those of processes. A page that nobody has used has no frame and
reads as zeros, so Chromium can make files of 16 GiB and use a few pages of them. The file
and every mapping of a page count as users of its frame. The first use of a page in a
mapping looks it up in the file; pages next to it are mapped with it if they have a frame.
`mmap` with `MAP_SHARED | MAP_ANONYMOUS` makes such a file without a descriptor, so
children share it with their parent. A page beyond the end gives `SIGBUS`, but one that was
mapped before the file became shorter stays mapped and is cleared. A private mapping uses the
file's own frames too, so it shows changes of the file, and a page gets its copy when the program
first writes to it. Wine's programs follow the server's list of windows in this way. A file without
a name or descriptors goes when the last process unmaps it or ends.

A table per process keeps the file and offset of its private file mappings and of the
shared ones of files in memory, up to 288 after joining neighbours. `fork` copies it and `exec` clears it, and it keeps the file's
row while any process has the file mapped, even without a name or descriptor. With it
`mremap` grows such a mapping with the file's next bytes, and after `MADV_DONTNEED` the
pages come from the file again. A private page of a file on the disk is a copy from its first use
on, and later changes of the file do not show in it; on Linux they do until the program writes to the page.
When the table is full, further mappings work but cannot
grow, and `MADV_DONTNEED` keeps their contents.

Frames and new page tables come from one range of the page allocator, the largest that
is free before the first process starts, and at most 16 GiB. All processes share it.
Frames of the first program are not part of it.

## System calls

A program calls the kernel with `SYSCALL`; the number and arguments are in the registers
that Linux uses. `syscall/dispatch.rs` finds the function, and only `rax`, `rcx` and
`r11` change. The kernel checks every address with the page tables before it uses it, so
a bad pointer gives `EFAULT` and not an error in the kernel.

A call that must wait returns before it has changed anything, and is made again once
something has happened. There is no switch inside a system call. Handlers of signals run
when a call returns to the program.

## Several processes

`process.rs` holds the table of up to 1024 threads and processes and decides who runs;
`process/kernel.rs` does the work on the machine. When another one goes on, the kernel
saves the registers, floating-point state, FS and GS bases and the variables of the old one (the
`.bss.process_state` section) and loads those of the next one with its page tables.
The table of descriptors is not copied: its parts of 1024 descriptors have frames of their
own (`kernel/rust/src/syscall/fd_table.rs`), which a process gets when it first needs them.

`fork` copies the page tables, and both processes use the same frames, read-only. A
count for each frame tells how many more users it has. The first write to a shared frame
faults and gets a copy; the last user writes to the frame itself. The entries for kernel
mappings are shared too, so the kernel runs on any process's page tables. Only the first
process's are registered with the paging code, so disk access passes through them. When
the first process ends, all others end with it.

## Looking into another program

Crash reporters stop the threads of a program with `ptrace`, read their registers and
memory and let them go on (`kernel/rust/src/syscall/ptrace.rs`). The right to do so is
that of `/proc/PID/mem` ([SYS.md](SYS.md)), and nobody can look into the first process.
Only one thread runs at a time, so a thread is stopped as soon as it is not chosen any
more. It stays in its system call and does not notice. `wait4` and `waitid` tell of the
stop once. `SIGKILL` ends a stopped thread, and all go on when the one who looks ends.

There are `PTRACE_ATTACH`, `DETACH`, `PEEKTEXT`, `PEEKDATA`, `PEEKUSER` for registers,
`GETREGS`, `GETFPREGS` and `GETREGSET` for both kinds. Everything with which a debugger
controls a program is missing: changes, single steps, and stops at signals or calls.

## Tests

`make qemu-init-test` starts `tools/fixtures/init_probe.rs` as `/init`, directly,
without permission to execute, through a script and with several interpreters.
`make busybox-test` and `make debian-test` run real programs.
