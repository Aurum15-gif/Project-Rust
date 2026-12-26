//! Linux `execve` and `execveat`: replace the running process's program.
//!
//! The new address space is complete before the old one is given up, so an
//! error leaves the caller running. `#!` scripts start their interpreter, and
//! a dynamic program starts in its ELF interpreter.

use crate::elf64::plan::{LoadSegment, PAGE_MASK, PAGE_SIZE};

const ENOENT: i64 = -2;
const E2BIG: i64 = -7;

/// Arguments and environment together.
const STRINGS: usize = 1024;
const STRING_BYTES: usize = 65536;

/// The strings of a new program, in kernel memory: the arguments, then the
/// environment.
pub struct Strings {
    pointers: [u64; STRINGS],
    count: usize,
    used: usize,
    bytes: [u8; STRING_BYTES],
}

impl Strings {
    pub const EMPTY: Self =
        Self { pointers: [0; STRINGS], count: 0, used: 0, bytes: [0; STRING_BYTES] };

    fn clear(&mut self) {
        self.count = 0;
        self.used = 0;
    }

    /// Store a string made of what `next` returns before a zero byte; the
    /// result is its address.
    fn store(&mut self, mut next: impl FnMut(u64) -> Result<u8, i64>) -> Result<u64, i64> {
        let start = self.used;
        let rest = self.bytes.get_mut(start..).ok_or(E2BIG)?;
        let address = rest.as_ptr() as u64;
        for (index, to) in rest.iter_mut().enumerate() {
            *to = next(index as u64)?;
            if *to == 0 {
                self.used = start + index + 1;
                return Ok(address);
            }
        }
        Err(E2BIG)
    }

    fn store_bytes(&mut self, string: &[u8]) -> Result<u64, i64> {
        self.store(|index| Ok(string.get(index as usize).copied().unwrap_or(0)))
    }

    fn push(&mut self, address: u64) -> Result<(), i64> {
        *self.pointers.get_mut(self.count).ok_or(E2BIG)? = address;
        self.count += 1;
        Ok(())
    }

    /// Put a script's interpreter, its optional argument and the script's path
    /// in place of the first argument. Returns how many arguments were added.
    fn run_script(&mut self, interpreter: u64, argument: Option<u64>, script: u64) -> Result<u32, i64> {
        let added = 1 + usize::from(argument.is_some());
        if self.count == 0 || self.count + added > STRINGS {
            return Err(E2BIG);
        }
        for index in (1..self.count).rev() {
            let moved = self.pointers.get(index).copied().ok_or(E2BIG)?;
            *self.pointers.get_mut(index + added).ok_or(E2BIG)? = moved;
        }
        self.count += added;
        let new = [Some(interpreter), argument, Some(script)];
        for (to, from) in self.pointers.iter_mut().zip(new.into_iter().flatten()) {
            *to = from;
        }
        Ok(added as u32)
    }
}

/// The part of a page that comes from the file: the file offset, the number of
/// bytes, and where they start in the page. `page` is an address.
fn file_part(segment: &LoadSegment, page: u64) -> Option<(u64, u64, u64)> {
    let file_end = segment.virtual_address.checked_add(segment.file_size)?;
    let start = page.max(segment.virtual_address);
    let end = page.checked_add(PAGE_SIZE)?.min(file_end);
    let count = end.checked_sub(start).filter(|&count| count != 0)?;
    let offset = segment.file_offset.checked_add(start - segment.virtual_address)?;
    Some((offset, count, start - page))
}

/// The pages a segment covers.
fn pages(segment: &LoadSegment) -> Option<(u64, u64)> {
    let end = segment.virtual_address.checked_add(segment.memory_size)?;
    Some((segment.virtual_address & !PAGE_MASK, end.checked_add(PAGE_MASK)? & !PAGE_MASK))
}

/// The bytes of `buffer` from `start` to the next zero byte.
fn string_at(buffer: &[u8], start: usize) -> Result<&[u8], i64> {
    let rest = buffer.get(start..).ok_or(ENOENT)?;
    let length = rest.iter().position(|&byte| byte == 0).ok_or(ENOENT)?;
    rest.get(..length).ok_or(ENOENT)
}

#[cfg(target_os = "none")]
pub(super) use kernel::{execute, Outcome};
#[cfg(target_os = "none")]
pub(crate) use kernel::note_program;

#[cfg(target_os = "none")]
mod kernel {
    use super::*;
    use super::super::{
        arch_prctl, brk, ext4_path, fd_table, i386, membarrier, nr, own_files, plan_query, prctl, read_ext4,
        rlimit, robust_list, rseq, set_tid_address, sigaltstack, signal_state, IrqFrame,
    };
    use crate::cpu::user_descriptors::{USER32_CS_SELECTOR, USER_CS_SELECTOR};
    use crate::cpu_info::CpuInfo;
    use crate::elf64::interpreter::{placement_delta, rebase};
    use crate::elf64::linux_stack::{plan_stack, texts, write_stack, ExecArgs};
    use crate::elf64::parse::{build_plan_from_head, header, is_interpreter_path};
    use crate::elf64::plan::{
        page_round_up, LoadPlan, ProcessLayout, PF_R, PF_W, PF_X, STATUS_OK,
    };
    use crate::elf64::plan_query::{interpreter_plan_is_acceptable, phdr_address};
    use crate::elf64::reserves::append_process_reserves;
    use crate::elf64::script::parse_bytes;
    use crate::mm::user_memory::{kernel as memory, Access, Error};
    use super::super::{credentials, getrandom::kernel_word};
    use crate::namespaces;
    use crate::process::kernel as process;
    use super::super::mapping::Records;

    const ENOEXEC: i64 = -8;
    const ENOMEM: i64 = -12;
    const EACCES: i64 = -13;
    const EFAULT: i64 = -14;
    const EINVAL: i64 = -22;
    const ELOOP: i64 = -40;
    const ELIBBAD: i64 = -80;

    const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
    const AT_EMPTY_PATH: u64 = 0x1000;
    /// How many scripts may be interpreters of each other.
    const SCRIPT_DEPTH: u32 = 5;
    /// The status of a process that ended by `SIGKILL`.
    const KILLED: u64 = 128 + 9;

    pub enum Outcome {
        Started,
        /// The old program is gone and the new one could not start.
        Lost,
    }

    static mut NEW_STRINGS: Strings = Strings::EMPTY;

    use crate::storage::{
        cpu_info_record, kernel_user_heap_base, kernel_user_heap_limit, kernel_user_stack_bytes,
    };
    use crate::syscall::mapping::{kernel_user_mmap_base, kernel_user_mmap_limit};

    /// A page of kernel memory, freed at the end of its scope.
    struct Page(u64);

    impl Page {
        fn new() -> Result<Self, i64> {
            match memory::zero_frame() {
                0 => Err(ENOMEM),
                frame => Ok(Self(frame)),
            }
        }

        fn address(&self) -> u64 {
            memory::alias(self.0)
        }

        fn bytes(&self) -> &[u8; PAGE_SIZE as usize] {
            // SAFETY: a whole frame that only this value uses.
            unsafe { &*(self.address() as *const [u8; PAGE_SIZE as usize]) }
        }
    }

    impl Drop for Page {
        fn drop(&mut self) {
            memory::free_frame(self.0);
        }
    }

    /// An address space under construction, freed unless it is used.
    struct Space(u64);

    impl Drop for Space {
        fn drop(&mut self) {
            if self.0 != 0 {
                memory::free_space(self.0);
            }
        }
    }

    /// An executable file and its first page.
    struct File {
        row: u64,
        size: u64,
        head: Page,
    }

    impl File {
        fn open(row: u64) -> Result<Self, i64> {
            // SAFETY: the row was resolved during this system call.
            let size = unsafe { ext4_path::executable_size(row) }?;
            let head = Page::new()?;
            let count = size.min(PAGE_SIZE);
            if count != 0 {
                // SAFETY: the row is pinned; the page holds `count` bytes.
                unsafe { read_ext4::read_exact(row, 0, count, head.address()) }?;
            }
            Ok(Self { row, size, head })
        }

        fn open_path(path: &[u8]) -> Result<Self, i64> {
            // SAFETY: the running system call owns the namespace.
            Self::open(unsafe { ext4_path::resolve_kernel(path, ext4_path::AT_FDCWD, true) }?)
        }

        fn start(&self) -> &[u8] {
            self.head.bytes().get(..self.size.min(PAGE_SIZE) as usize).unwrap_or(&[])
        }

        fn plan(&self, plan: &mut LoadPlan) -> Result<(), i64> {
            match build_plan_from_head(self.start(), self.size, plan) {
                STATUS_OK => Ok(()),
                _ => Err(ENOEXEC),
            }
        }

        /// The path of the interpreter that `plan`, the plan of this file, names.
        fn interpreter(&self, plan: &LoadPlan) -> Result<Page, i64> {
            let path = Page::new()?;
            let size = plan.interpreter_size;
            if size > PAGE_SIZE {
                return Err(ENOEXEC);
            }
            // SAFETY: the row is pinned; the page holds `size` bytes.
            unsafe { read_ext4::read_exact(self.row, plan.interpreter_offset, size, path.address()) }?;
            let is_valid = path.bytes().get(..size as usize).is_some_and(is_interpreter_path);
            if is_valid { Ok(path) } else { Err(ENOEXEC) }
        }
    }

    fn user_string(strings: &mut Strings, address: u64) -> Result<u64, i64> {
        let mut readable = 0;
        strings.store(|index| {
            let from = address.checked_add(index).ok_or(EFAULT)?;
            if readable == 0 {
                readable = plan_query::user_readable_span(from);
                if readable == 0 {
                    return Err(EFAULT);
                }
            }
            readable -= 1;
            // SAFETY: this byte lies in the range just found readable.
            Ok(unsafe { (from as *const u8).read_volatile() })
        })
    }

    /// Copy a zero-terminated array of strings; returns their number.
    fn user_strings(strings: &mut Strings, array: u64, is_narrow: bool) -> Result<u32, i64> {
        if array == 0 {
            return Ok(0);
        }
        for index in 0.. {
            let size = if is_narrow { 4 } else { 8 };
            let entry = array.checked_add(index * size).ok_or(EFAULT)?;
            if plan_query::kernel_user_range_readable(entry, size) == 0 {
                return Err(EFAULT);
            }
            // SAFETY: checked above; the array may be unaligned.
            let string = unsafe {
                if is_narrow { (entry as *const u32).read_unaligned().into() } else { (entry as *const u64).read_unaligned() }
            };
            if string == 0 {
                return Ok(index as u32);
            }
            let string = user_string(strings, string)?;
            strings.push(string)?;
        }
        Err(E2BIG)
    }

    /// The bytes of a stored string.
    fn stored(strings: &Strings, address: u64) -> Result<&[u8], i64> {
        let start = address.checked_sub(strings.bytes.as_ptr() as u64).ok_or(ENOENT)?;
        string_at(&strings.bytes, start as usize)
    }

    fn map(root: u64, plan: &LoadPlan, file: &File) -> Result<(), i64> {
        let segments = plan.segments.get(..plan.segment_count as usize).ok_or(ENOEXEC)?;
        let index = super::super::ext4_user::mapping_index(file.row).ok_or(ENOEXEC)?;
        for segment in segments {
            let (start, end) = pages(segment).ok_or(ENOEXEC)?;
            let access = Access {
                read: segment.flags & PF_R != 0,
                write: segment.flags & PF_W != 0,
                execute: segment.flags & PF_X != 0,
            };
            memory::with_current(|space| {
                space.root = root;
                if !space.is_free(start, end) {
                    return Err(ENOEXEC); // Two segments share a page.
                }
                let offset = space.memory.alias(0);
                for page in (start..end).step_by(PAGE_SIZE as usize) {
                    let next = page + PAGE_SIZE;
                    let Some(part) = file_part(segment, page) else {
                        // Nor does a later page of the segment come from the file.
                        space.map_zero(page, end, access).map_err(|_| ENOMEM)?;
                        break;
                    };
                    match part {
                        (from, PAGE_SIZE, 0) if from % PAGE_SIZE == 0 => {
                            space.map_later(page, next, access, Some((index, from / PAGE_SIZE)))
                        }
                        // SAFETY: the row is pinned, and the frame is a new one,
                        // seen through the direct map.
                        (from, count, at) => space.map(page, next, access, false, |_, frame| unsafe {
                            read_ext4::read_exact(file.row, from, count, (frame + at).wrapping_add(offset))
                        }),
                    }.map_err(|error| match error {
                        Error::Fill(error) => error,
                        _ => ENOMEM,
                    })?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Note where the parts of the program's file, or of its interpreter's, are.
    fn note(records: &mut Records, row: u64, segments: &[LoadSegment]) {
        let Some(file) = super::super::ext4_user::mapping_index(row) else { return };
        for segment in segments.iter().filter(|segment| segment.file_size != 0) {
            let start = segment.virtual_address & !(PAGE_SIZE - 1);
            let end = page_round_up(segment.virtual_address.saturating_add(segment.file_size));
            let before = segment.virtual_address - start;
            if let (Some(end), Some(offset)) = (end, segment.file_offset.checked_sub(before)) {
                records.add(start, end, file, offset);
            }
        }
    }

    /// Note what the running process runs now: the file, the interpreter's, and
    /// their segments, which have their final addresses.
    ///
    /// # Safety
    /// The strings of `args` are readable kernel strings, and the rows are
    /// those of complete files.
    pub(crate) unsafe fn note_program(
        program: (u64, &[LoadSegment]), interpreter: Option<(u64, &[LoadSegment])>,
        args: &ExecArgs, stack_top: u64,
    ) {
        let Some(records) = process::records() else { return };
        let Some(file) = super::super::ext4_user::mapping_index(program.0) else { return };
        records.start_program(file);
        // SAFETY: guaranteed by the caller.
        [records.arguments, records.environment, records.vector] = unsafe { texts(args, stack_top) };
        for (row, segments) in core::iter::once(program).chain(interpreter) {
            // The rows must not be used for other files while the process runs.
            read_ext4::mark_private_mapping(row);
            note(records, row, segments);
        }
        // The program before may have had the last mappings of some.
        crate::mm::user_memory::memory_files::kernel::free_closed();
    }

    fn random() -> [u8; 16] {
        let (low, high) = (kernel_word(), kernel_word());
        (u128::from(high) << 64 | u128::from(low)).to_le_bytes()
    }

    /// Run the program named in `frame`. An error leaves the process as it was.
    pub fn execute(frame: &mut IrqFrame) -> Result<Outcome, i64> {
        let (dirfd, path, arguments, environment, flags) = match frame.rax {
            nr::EXECVE => (ext4_path::AT_FDCWD, frame.rdi, frame.rsi, frame.rdx, 0),
            _ => (frame.rdi as i32, frame.rsi, frame.rdx, frame.r10, frame.r8 & 0xffff_ffff),
        };
        if flags & !(AT_SYMLINK_NOFOLLOW | AT_EMPTY_PATH) != 0 {
            return Err(EINVAL);
        }
        // SAFETY: system calls run one at a time, and none is nested.
        let strings = unsafe { &mut *(address!(NEW_STRINGS, *mut Strings)) };
        strings.clear();
        let name = user_string(strings, path)?;
        let row = if stored(strings, name)?.is_empty() && flags & AT_EMPTY_PATH != 0 {
            // SAFETY: the running system call owns its descriptors.
            unsafe { ext4_path::metadata_target(dirfd, 0, true, true) }?.ok_or(EACCES)?
        } else {
            let follow = flags & AT_SYMLINK_NOFOLLOW == 0;
            match own_files::lookup(dirfd, path).filter(|_| follow) {
                // Programs start themselves again as `/proc/self/exe`.
                Some(found) => match found? {
                    own_files::Target::Disk(row) => row,
                    _ => return Err(EACCES),
                },
                // SAFETY: the running system call owns the namespace.
                None => unsafe { ext4_path::resolve_kernel(stored(strings, name)?, dirfd, follow) }?,
            }
        };
        let mut file = File::open(row)?;
        let mut argc = user_strings(strings, arguments, i386::is_narrow(frame))?;
        if argc == 0 {
            // Programs expect a first argument, so Linux adds an empty one.
            let empty = strings.store_bytes(&[])?;
            strings.push(empty)?;
            argc = 1;
        }
        let envc = user_strings(strings, environment, i386::is_narrow(frame))?;

        let mut script = name;
        let mut depth = 0;
        while let (Some(line), text) = parse_bytes(file.start()).map_err(|_| ENOEXEC)? {
            depth += 1;
            if depth > SCRIPT_DEPTH {
                return Err(ELOOP);
            }
            let interpreter = strings.store_bytes(string_at(&text, line.interpreter)?)?;
            let argument = match line.argument {
                Some(start) => Some(strings.store_bytes(string_at(&text, start)?)?),
                None => None,
            };
            argc += strings.run_script(interpreter, argument, script)?;
            script = interpreter;
            file = File::open_path(stored(strings, interpreter)?)?;
        }

        // The plans would take a large part of the kernel stack.
        let records = Page::new()?;
        // SAFETY: a zeroed page of this function's own, large enough for two
        // plans, for which zeroes are valid.
        let [plan, library_plan] = unsafe { &mut *(records.address() as *mut [LoadPlan; 2]) };
        file.plan(plan)?;
        let elf = header(file.start()).map_err(|_| ENOEXEC)?;
        let image = plan.segments.get(..plan.segment_count as usize).ok_or(ENOEXEC)?;
        let phdr = phdr_address(elf.table, elf.count, elf.entry_size, image);
        let mut start = plan.entry_point;
        let mut interpreter = None;
        if plan.interpreter_size != 0 {
            let path = file.interpreter(plan)?;
            let library = File::open_path(string_at(path.bytes(), 0)?)?;
            library.plan(library_plan).map_err(|_| ELIBBAD)?;
            if !interpreter_plan_is_acceptable(plan, library_plan) {
                return Err(ELIBBAD);
            }
            let delta = placement_delta(plan, library_plan).ok_or(ELIBBAD)?;
            rebase(library_plan, delta);
            start = library_plan.entry_point;
            interpreter = Some(library);
        }
        let mut layout = ProcessLayout::default();
        if append_process_reserves(plan, &mut layout) != STATUS_OK {
            return Err(ENOEXEC);
        }
        if let Some(stack) = plan.segments.get_mut(layout.stack_segment_index as usize) {
            let bytes = rlimit::new_stack();
            layout.stack_base = layout.stack_top - bytes;
            (stack.virtual_address, stack.memory_size) = (layout.stack_base, bytes);
        }

        let mut space = Space(memory::with_current(|space| space.without_user_pages()).map_err(|_| ENOMEM)?);
        map(space.0, plan, &file)?;
        if let Some(library) = &interpreter {
            map(space.0, library_plan, library)?;
        }
        let is_narrow = plan.is_narrow != 0;
        if is_narrow {
            let access = Access { read: true, write: true, execute: false };
            memory::with_current(|own| {
                own.root = space.0;
                own.map_zero(i386::COPIES, i386::COPIES_END, access)
            }).map_err(|_| ENOMEM)?;
        }

        // SAFETY: a resident record that does not change any more.
        let hwcap = unsafe {
            core::ptr::addr_of!((*(address!(cpu_info_record, *const CpuInfo))).leaf1_edx).read_volatile()
        };
        let [user, effective_user, _, group, effective_group, _] = namespaces::shown_ids(credentials::ids());
        let pointers = strings.pointers.as_ptr() as u64;
        let mut args = ExecArgs {
            stack_segment_index: 0, argc, envc, is_narrow: plan.is_narrow,
            argv: pointers, envp: pointers + u64::from(argc) * 8, execfn: name,
            entry: plan.entry_point, phdr, phnum: u64::from(elf.count),
            interp_base: library_plan.load_bias,
            hwcap: u64::from(hwcap), vdso: 0,
            uid: user, euid: effective_user, gid: group, egid: effective_group, random: random(),
        };
        // SAFETY: every pointer leads to a string in kernel memory.
        let stack = unsafe { plan_stack(&args, layout.stack_base, layout.stack_top) }
            .map_err(|_| E2BIG)?;
        let area = Page::new()?;
        process::records().ok_or(ENOMEM)?;

        // From here on the old program is gone.
        let root = core::mem::take(&mut space.0);
        // SAFETY: the new root is complete, and nothing below reads the old
        // program's memory.
        unsafe { process::replace_memory(root) };
        let path = stored(strings, name).unwrap_or(&[]);
        start_state(path.rsplit(|&byte| byte == b'/').next().unwrap_or(path), &layout);
        process::start_segments(is_narrow);
        let image = plan.segments.get(..layout.image_segment_count as usize).unwrap_or(&[]);
        let library = interpreter.as_ref().map(|library| {
            (library.row, library_plan.segments.get(..library_plan.segment_count as usize).unwrap_or(&[]))
        });
        // SAFETY: the strings are still there, and this call found the rows. The
        // other page is a zeroed one of this function's own.
        unsafe {
            note_program((file.row, image), library, &args, layout.stack_top);
            process::reset_floating_point(area.address());
        }
        read_ext4::accessed(file.row);
        if !is_narrow {
            args.vdso = super::super::vdso::attach();
        }
        let start_of_stack = stack.start();
        let is_ready = memory::accessible(start_of_stack, layout.stack_top - start_of_stack, true);
        // SAFETY: this part of the new stack is present, writable and zeroed.
        let Some(Ok(rsp)) = is_ready.then(|| unsafe { write_stack(&args, &stack) }) else {
            frame.rdi = KILLED;
            return Ok(Outcome::Lost);
        };
        const INTERRUPTS: u64 = 1 << 9;
        *frame = IrqFrame {
            vector: frame.vector, error: frame.error, cs: if is_narrow { USER32_CS_SELECTOR } else { USER_CS_SELECTOR }.into(),
            ss: frame.ss,
            rflags: frame.rflags & INTERRUPTS | 2, rip: start, rsp, ..IrqFrame::default()
        };
        Ok(Outcome::Started)
    }

    /// Reset what belongs to the program and not to the process.
    fn start_state(name: &[u8], layout: &ProcessLayout) {
        const CLOSE_ON_EXEC: u32 = 0x80;
        let mut first = 0;
        while let Some(fd) = fd_table::next_open(first) {
            if fd_table::kernel_user_fd_state_impl(fd) & CLOSE_ON_EXEC != 0 {
                fd_table::kernel_user_fd_release_impl(fd);
            }
            first = fd + 1;
        }
        signal_state::forget_handlers();
        sigaltstack::reset();
        membarrier::reset();
        rseq::reset();
        super::super::user_dispatch::reset();
        robust_list::kernel_user_set_robust_list(0, 24);
        set_tid_address::replace(0);
        arch_prctl::current_arch_prctl(arch_prctl::ARCH_SET_FS, 0);
        arch_prctl::current_arch_prctl(arch_prctl::ARCH_SET_GS, 0);
        prctl::start_program(name);
        credentials::start_program(process::has_no_new_privs());
        brk::start_program(layout.heap_base);
        for (word, value) in [
            (address!(kernel_user_heap_base), layout.heap_base),
            (address!(kernel_user_heap_limit), layout.heap_limit),
            (address!(kernel_user_mmap_base), layout.mmap_base),
            (address!(kernel_user_mmap_limit), layout.mmap_limit),
            (address!(kernel_user_stack_bytes), layout.stack_top - layout.stack_base),
        ] {
            // SAFETY: the running process's own words.
            unsafe { (word as *mut u64).write_volatile(value) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(strings: &Strings) -> Vec<String> {
        strings.pointers[..strings.count].iter().map(|&address| {
            let start = (address - strings.bytes.as_ptr() as u64) as usize;
            String::from_utf8(string_at(&strings.bytes, start).unwrap().to_vec()).unwrap()
        }).collect()
    }

    fn strings(names: &[&str]) -> Box<Strings> {
        let mut strings = Box::new(Strings::EMPTY);
        for name in names {
            let address = strings.store_bytes(name.as_bytes()).unwrap();
            strings.push(address).unwrap();
        }
        strings
    }

    #[test]
    fn a_script_becomes_an_argument_of_its_interpreter() {
        let mut strings = strings(&["tool", "x", "HOME=/"]);
        let script = strings.store_bytes(b"/bin/tool").unwrap();
        let shell = strings.store_bytes(b"/bin/sh").unwrap();
        let option = strings.store_bytes(b"-e").unwrap();
        assert_eq!(strings.run_script(shell, Some(option), script), Ok(2));
        assert_eq!(list(&strings), ["/bin/sh", "-e", "/bin/tool", "x", "HOME=/"]);
        assert_eq!(strings.run_script(option, None, shell), Ok(1));
        assert_eq!(list(&strings), ["-e", "/bin/sh", "-e", "/bin/tool", "x", "HOME=/"]);
    }

    #[test]
    fn too_many_or_too_long_strings_are_refused() {
        let mut strings = strings(&["a"]);
        let first = strings.pointers[0];
        while strings.count < STRINGS {
            strings.push(first).unwrap();
        }
        assert_eq!(strings.push(first), Err(E2BIG));
        assert_eq!(strings.run_script(first, None, first), Err(E2BIG));
        let used = strings.used;
        assert_eq!(strings.store(|_| Ok(b'x')), Err(E2BIG));
        assert_eq!(strings.store(|_| Err(-14)), Err(-14));
        assert_eq!(strings.used, used);
        strings.clear();
        assert!(list(&strings).is_empty());
    }

    #[test]
    fn a_segment_fills_only_its_own_bytes_from_the_file() {
        let segment = LoadSegment {
            file_offset: 0x2f10, virtual_address: 0x40_3f10, file_size: 0x1200,
            memory_size: 0x3000, ..LoadSegment::default()
        };
        assert_eq!(pages(&segment), Some((0x40_3000, 0x40_7000)));
        assert_eq!(file_part(&segment, 0x40_3000), Some((0x2f10, 0xf0, 0xf10)));
        assert_eq!(file_part(&segment, 0x40_4000), Some((0x3000, 0x1000, 0)));
        assert_eq!(file_part(&segment, 0x40_5000), Some((0x4000, 0x110, 0)));
        assert_eq!(file_part(&segment, 0x40_6000), None);
    }
}
