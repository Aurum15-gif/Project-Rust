//! `kernel_elf64_build_plan(RDI=image, RSI=size, RDX=load plan)
//! -> EAX=ELF64_STATUS_*`: parse and validate an x86-64 `ET_EXEC` or `ET_DYN`
//! image into a byte-range `ELF64_LOAD_PLAN`.
//!
//! Accepted images are ELF64, little-endian, current-version x86-64 with
//! System V or GNU `EI_OSABI` and no `e_flags`. `PT_LOAD` segments must be
//! readable, not both writable and executable, `p_align`-congruent, inside
//! the image and lower-half user space, and must not overlap; the entry must
//! lie in an executable one. `ET_DYN` images get a deterministic load bias at
//! or above `DYN_LOAD_BASE` that keeps every `p_align`. They and images with a
//! `PT_INTERP`, which needs a clean absolute path, need a `PT_DYNAMIC`. One
//! `PT_LOAD` maps its bytes. `PT_TLS` and other headers are ignored. The same goes for
//! 32-bit images for the 80386, whose addresses are lower; the plan says which it is.
//!
//! The plan is published (`flags` = valid) only on success. On a parse
//! failure the fields written so far stay, but `segment_count` and `flags`
//! are zero; an image shorter than an ELF header clears the whole plan.

use super::plan::{
    Addresses, LoadPlan, LoadSegment, DYN_MAX_ALIGNMENT, EHDR_SIZE, ET_DYN, ET_EXEC,
    MAX_LOAD_SEGMENTS, PAGE_MASK, PAGE_SIZE, PF_R, PF_W, PF_X, PHDR32_SIZE, PHDR_SIZE, PLAN_FLAG_VALID,
    STATUS_BOUNDS, STATUS_CAPACITY, STATUS_INVALID, STATUS_OK, STATUS_UNSUPPORTED,
    USER_MIN_ADDRESS,
};

/// Lowest page for a relocated `ET_DYN` image. Windows programs need the addresses below
/// 4 GiB, and Wine makes sure that it gets them.
pub const DYN_LOAD_BASE: u64 = 0x5555_4000_0000;
pub const MAX_PHDRS: u64 = 32;
pub const MAX_INTERPRETER_BYTES: u64 = 4096;
const OSABI_SYSV: u8 = 0;
const OSABI_GNU: u8 = 3;
const EM_X86_64: u16 = 62;
const EM_386: u16 = 3;
const EV_CURRENT: u32 = 1;
const EHDR32_SIZE: u64 = 52;
const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;

const EHDR_TYPE: usize = 16;
const EHDR_MACHINE: usize = 18;
const EHDR_VERSION: usize = 20;
const EHDR_CLASS: usize = 4;
const CLASS_32: u8 = 1;
const CLASS_64: u8 = 2;

type Status = Result<(), u32>;

fn bytes<const N: usize>(image: &[u8], offset: usize) -> Result<[u8; N], u32> {
    image
        .get(offset..)
        .and_then(|rest| rest.get(..N))
        .and_then(|slice| <[u8; N]>::try_from(slice).ok())
        .ok_or(STATUS_BOUNDS)
}
fn u16_at(image: &[u8], offset: usize) -> Result<u16, u32> {
    bytes::<2>(image, offset).map(u16::from_le_bytes)
}
fn u32_at(image: &[u8], offset: usize) -> Result<u32, u32> {
    bytes::<4>(image, offset).map(u32::from_le_bytes)
}
fn u64_at(image: &[u8], offset: usize) -> Result<u64, u32> {
    bytes::<8>(image, offset).map(u64::from_le_bytes)
}

/// What the ELF header of either class says besides its first fields.
#[derive(Clone, Copy)]
pub struct Header {
    pub is_narrow: bool,
    entry: u64,
    /// The program headers: where they are, their number and the size of one.
    pub table: u64,
    pub count: u16,
    pub entry_size: u64,
    flags: u32,
    /// The sizes that the header states for itself and a program header.
    sizes: [u16; 2],
}

/// Read the ELF header at the start of `image`.
pub fn header(image: &[u8]) -> Result<Header, u32> {
    let is_narrow = image.get(EHDR_CLASS) == Some(&CLASS_32);
    let sizes = |at: usize| Ok::<_, u32>([u16_at(image, at)?, u16_at(image, at + 2)?]);
    Ok(if is_narrow {
        Header {
            is_narrow, entry: u32_at(image, 24)?.into(), table: u32_at(image, 28)?.into(), flags: u32_at(image, 36)?,
            sizes: sizes(40)?, count: u16_at(image, 44)?, entry_size: PHDR32_SIZE,
        }
    } else {
        Header {
            is_narrow, entry: u64_at(image, 24)?, table: u64_at(image, 32)?, flags: u32_at(image, 48)?,
            sizes: sizes(52)?, count: u16_at(image, 56)?, entry_size: PHDR_SIZE,
        }
    })
}

/// One program header.
#[derive(Clone, Copy)]
struct Phdr {
    kind: u32,
    flags: u32,
    offset: u64,
    vaddr: u64,
    filesz: u64,
    memsz: u64,
    align: u64,
}

fn phdr(image: &[u8], elf: &Header, index: usize) -> Result<Phdr, u32> {
    let at = index
        .checked_mul(elf.entry_size as usize)
        .and_then(|offset| offset.checked_add(usize::try_from(elf.table).ok()?))
        .ok_or(STATUS_BOUNDS)?;
    let field = |offset: usize| at.checked_add(offset).ok_or(STATUS_BOUNDS);
    if elf.is_narrow {
        let word = |offset: usize| u32_at(image, field(offset)?).map(u64::from);
        return Ok(Phdr {
            kind: u32_at(image, at)?,
            offset: word(4)?,
            vaddr: word(8)?,
            filesz: word(16)?,
            memsz: word(20)?,
            flags: u32_at(image, field(24)?)?,
            align: word(28)?,
        });
    }
    Ok(Phdr {
        kind: u32_at(image, at)?,
        flags: u32_at(image, field(4)?)?,
        offset: u64_at(image, field(8)?)?,
        vaddr: u64_at(image, field(16)?)?,
        filesz: u64_at(image, field(32)?)?,
        memsz: u64_at(image, field(40)?)?,
        align: u64_at(image, field(48)?)?,
    })
}

/// `[offset, offset + size)` lies inside the image.
fn file_range(offset: u64, size: u64, image_size: u64) -> Status {
    if offset > image_size || !offset.checked_add(size).is_some_and(|end| end <= image_size) {
        return Err(STATUS_BOUNDS);
    }
    Ok(())
}

fn identification(image: &[u8]) -> Status {
    let ident = bytes::<9>(image, 0)?;
    if ident[..4] != [0x7F, b'E', b'L', b'F']
        || !matches!(ident[EHDR_CLASS], CLASS_32 | CLASS_64)
        || ident[5] != 1 // ELFDATA2LSB
        || ident[6] != 1 // EI_VERSION
        // Static glibc marks executables that use IFUNC symbols as GNU;
        // Linux ignores the byte for both.
        || (ident[7] != OSABI_SYSV && ident[7] != OSABI_GNU)
        || ident[8] != 0
    {
        return Err(STATUS_INVALID);
    }
    Ok(())
}

/// The `ET_DYN` load bias: the lowest `PT_LOAD` page moves to the first
/// `DYN_LOAD_BASE`-or-above address aligned to the largest `p_align`.
fn dynamic_load_bias(image: &[u8], elf: &Header) -> Result<u64, u32> {
    let mut lowest = u64::MAX;
    let mut alignment = PAGE_SIZE;
    for index in 0..usize::from(elf.count) {
        let header = phdr(image, elf, index)?;
        if header.kind != PT_LOAD {
            continue;
        }
        lowest = lowest.min(header.vaddr & !PAGE_MASK);
        if header.align > 1 {
            if !header.align.is_power_of_two() {
                return Err(STATUS_INVALID);
            }
            if header.align > DYN_MAX_ALIGNMENT {
                return Err(STATUS_CAPACITY);
            }
            alignment = alignment.max(header.align);
        }
    }
    let mask = alignment - 1;
    if lowest == u64::MAX || lowest & mask != 0 {
        return Err(STATUS_INVALID);
    }
    let base = Addresses::of(elf.is_narrow.into()).image;
    let placed = base.checked_add(mask).ok_or(STATUS_CAPACITY)? & !mask;
    let bias = placed.checked_sub(lowest).ok_or(STATUS_INVALID)?;
    if bias & mask != 0 {
        return Err(STATUS_INVALID);
    }
    Ok(bias)
}

/// Whether `path`, the bytes of a `PT_INTERP`, is absolute and ends with its only
/// NUL, and no component is `.` or `..`.
pub fn is_interpreter_path(path: &[u8]) -> bool {
    let [b'/', components @ .., 0] = path else { return false };
    components.split(|&byte| byte == b'/').all(|name| {
        !matches!(name, [b'.'] | [b'.', b'.']) && name.iter().all(|&byte| byte != 0)
    })
}

fn interpreter(image_size: u64, plan: &mut LoadPlan, header: &Phdr) -> Status {
    let size = header.filesz;
    if plan.interpreter_size != 0 || !(2..=MAX_INTERPRETER_BYTES).contains(&size) || size != header.memsz {
        return Err(STATUS_INVALID);
    }
    file_range(header.offset, size, image_size)?;
    plan.interpreter_offset = header.offset;
    plan.interpreter_size = size;
    Ok(())
}

fn dynamic(plan: &mut LoadPlan, header: &Phdr, image_size: u64) -> Status {
    let size = header.filesz;
    if plan.dynamic_size != 0 || size == 0 || size != header.memsz || size & if plan.is_narrow != 0 { 7 } else { 15 } != 0 {
        return Err(STATUS_INVALID);
    }
    file_range(header.offset, size, image_size)?;
    let address = header.vaddr.checked_add(plan.load_bias).ok_or(STATUS_INVALID)?;
    let limit = Addresses::of(plan.is_narrow).limit;
    if address < USER_MIN_ADDRESS
        || !address.checked_add(header.memsz).is_some_and(|end| end <= limit)
    {
        return Err(STATUS_INVALID);
    }
    plan.dynamic_offset = header.offset;
    plan.dynamic_size = size;
    plan.dynamic_virtual_address = address;
    Ok(())
}

/// Validate and append one `PT_LOAD`; returns whether it holds the entry.
fn load(plan: &mut LoadPlan, header: &Phdr, accepted: usize, image_size: u64) -> Result<bool, u32> {
    if accepted >= MAX_LOAD_SEGMENTS {
        return Err(STATUS_CAPACITY);
    }
    let flags = header.flags;
    if flags & !(PF_R | PF_W | PF_X) != 0 || flags & PF_R == 0 || flags & (PF_W | PF_X) == PF_W | PF_X {
        return Err(STATUS_INVALID);
    }
    // File-backed bytes must fit both the declared memory extent and image.
    if header.memsz == 0 || header.filesz > header.memsz {
        return Err(STATUS_INVALID);
    }
    file_range(header.offset, header.filesz, image_size)?;
    // p_align is 0/1 or a power of two, with p_offset and the original
    // p_vaddr congruent before the ET_DYN load bias is applied.
    if header.align > 1
        && (!header.align.is_power_of_two() || (header.offset ^ header.vaddr) & (header.align - 1) != 0)
    {
        return Err(STATUS_INVALID);
    }
    if plan.image_type == ET_DYN && (header.offset ^ header.vaddr) & PAGE_MASK != 0 {
        return Err(STATUS_INVALID);
    }
    let start = header.vaddr.checked_add(plan.load_bias).ok_or(STATUS_INVALID)?;
    let limit = Addresses::of(plan.is_narrow).limit;
    if !(USER_MIN_ADDRESS..limit).contains(&start) {
        return Err(STATUS_INVALID);
    }
    let end = start
        .checked_add(header.memsz)
        .filter(|&end| end <= limit)
        .ok_or(STATUS_INVALID)?;
    // Reject overlapping memory intervals rather than merging permissions.
    for prior in plan.segments.get(..accepted).unwrap_or(&[]) {
        let prior_end = prior.virtual_address.checked_add(prior.memory_size).ok_or(STATUS_INVALID)?;
        if start < prior_end && prior.virtual_address < end {
            return Err(STATUS_INVALID);
        }
    }
    let holds_entry = flags & PF_X != 0 && (start..end).contains(&plan.entry_point);
    let slot = plan.segments.get_mut(accepted).ok_or(STATUS_CAPACITY)?;
    *slot = LoadSegment {
        file_offset: header.offset,
        virtual_address: start,
        file_size: header.filesz,
        memory_size: header.memsz,
        flags,
        reserved: 0,
        alignment: header.align,
    };
    Ok(holds_entry)
}

/// `PT_DYNAMIC` (and `PT_INTERP`) bytes must be file-backed by one
/// `PT_LOAD`; `PT_DYNAMIC` also at the matching rebased address.
fn metadata_covered(plan: &LoadPlan, segments: &[LoadSegment]) -> Status {
    let mut dynamic_covered = false;
    let mut interpreter_covered = false;
    for segment in segments {
        let file_end = |start: u64, size: u64| start.checked_add(size).ok_or(STATUS_INVALID);
        if plan.dynamic_offset >= segment.file_offset
            && file_end(plan.dynamic_offset, plan.dynamic_size)?
                <= file_end(segment.file_offset, segment.file_size)?
            && plan.dynamic_virtual_address >= segment.virtual_address
            && file_end(plan.dynamic_virtual_address, plan.dynamic_size)?
                <= file_end(segment.virtual_address, segment.memory_size)?
            && plan.dynamic_virtual_address - segment.virtual_address
                == plan.dynamic_offset - segment.file_offset
        {
            dynamic_covered = true;
        }
        if plan.interpreter_size != 0
            && plan.interpreter_offset >= segment.file_offset
            && file_end(plan.interpreter_offset, plan.interpreter_size)?
                <= file_end(segment.file_offset, segment.file_size)?
        {
            interpreter_covered = true;
        }
    }
    if !dynamic_covered || (plan.interpreter_size != 0 && !interpreter_covered) {
        return Err(STATUS_INVALID);
    }
    Ok(())
}

/// Parse `image`, the start of a file of `image_size` bytes, into `plan`,
/// which starts zeroed.
fn parse(image: &[u8], image_size: u64, plan: &mut LoadPlan) -> Status {
    identification(image)?;
    let image_type = u32::from(u16_at(image, EHDR_TYPE)?);
    if image_type != ET_EXEC && image_type != ET_DYN {
        return Err(STATUS_UNSUPPORTED);
    }
    plan.image_type = image_type;
    let elf = header(image)?;
    plan.is_narrow = elf.is_narrow.into();
    if u16_at(image, EHDR_MACHINE)? != if elf.is_narrow { EM_386 } else { EM_X86_64 } {
        return Err(STATUS_UNSUPPORTED);
    }
    if u32_at(image, EHDR_VERSION)? != EV_CURRENT {
        return Err(STATUS_INVALID);
    }
    if elf.flags != 0 {
        return Err(STATUS_UNSUPPORTED);
    }
    let size = if elf.is_narrow { EHDR32_SIZE } else { EHDR_SIZE };
    if elf.sizes.map(u64::from) != [size, elf.entry_size] {
        return Err(STATUS_INVALID);
    }
    let count = u64::from(elf.count);
    if count == 0 {
        return Err(STATUS_INVALID);
    }
    if count > MAX_PHDRS {
        return Err(STATUS_CAPACITY);
    }
    if elf.table < size {
        return Err(STATUS_INVALID);
    }
    file_range(elf.table, count * elf.entry_size, image_size)?;

    if image_type == ET_DYN {
        plan.load_bias = dynamic_load_bias(image, &elf)?;
    }
    let entry = elf.entry.checked_add(plan.load_bias).ok_or(STATUS_INVALID)?;
    if !(USER_MIN_ADDRESS..Addresses::of(plan.is_narrow).limit).contains(&entry) {
        return Err(STATUS_INVALID);
    }
    plan.entry_point = entry;

    let mut accepted = 0usize;
    let mut entry_covered = false;
    for index in 0..usize::from(elf.count) {
        let header = phdr(image, &elf, index)?;
        match header.kind {
            PT_LOAD => {
                entry_covered |= load(plan, &header, accepted, image_size)?;
                accepted += 1;
            }
            PT_DYNAMIC => dynamic(plan, &header, image_size)?,
            PT_INTERP => interpreter(image_size, plan, &header)?,
            // PT_TLS only describes the thread-local template inside a load
            // segment; libc installs the thread pointer itself.
            _ => {}
        }
    }
    if accepted == 0 || !entry_covered {
        return Err(STATUS_INVALID);
    }
    if image_type == ET_DYN || plan.interpreter_size != 0 || plan.dynamic_size != 0 {
        if plan.dynamic_size == 0 {
            return Err(STATUS_UNSUPPORTED);
        }
        let segments = plan.segments.get(..accepted).ok_or(STATUS_CAPACITY)?;
        metadata_covered(plan, segments)?;
    }
    plan.segment_count = accepted as u32;
    plan.image_size = image_size;
    Ok(())
}

/// Build `plan` from `image`; see the module documentation.
pub fn build_plan(image: &[u8], plan: &mut LoadPlan) -> u32 {
    build(plan, |plan| {
        parse(image, image.len() as u64, plan)?;
        let path = image.get(plan.interpreter_offset as usize..)
            .and_then(|rest| rest.get(..plan.interpreter_size as usize)).ok_or(STATUS_BOUNDS)?;
        if path.is_empty() || is_interpreter_path(path) { Ok(()) } else { Err(STATUS_INVALID) }
    })
}

/// Build `plan` from the first bytes of a file of `image_size` bytes. They must
/// include the program headers. The caller reads the interpreter's path, which can
/// be anywhere in the file, and checks it with [`is_interpreter_path`].
pub fn build_plan_from_head(image: &[u8], image_size: u64, plan: &mut LoadPlan) -> u32 {
    build(plan, |plan| parse(image, image_size, plan))
}

fn build(plan: &mut LoadPlan, parse: impl FnOnce(&mut LoadPlan) -> Status) -> u32 {
    *plan = LoadPlan::default();
    match parse(plan) {
        Ok(()) => {
            plan.flags = PLAN_FLAG_VALID;
            STATUS_OK
        }
        Err(status) => {
            plan.segment_count = 0;
            plan.flags = 0;
            status
        }
    }
}

/// See the module documentation.
///
/// # Safety
/// A nonzero `image` holds `size` readable bytes; a nonzero `plan` is a
/// writable load plan.
pub unsafe extern "sysv64" fn kernel_elf64_build_plan(image: *const u8, size: u64, plan: *mut LoadPlan) -> u32 {
    // Validate both extents before touching the plan.
    if image.is_null() || plan.is_null() || plan as u64 & 15 != 0 {
        return STATUS_INVALID;
    }
    let Some(plan_end) = (plan as u64).checked_add(core::mem::size_of::<LoadPlan>() as u64) else {
        return STATUS_INVALID;
    };
    let Some(image_end) = (image as u64).checked_add(size) else {
        return STATUS_BOUNDS;
    };
    if (image as u64) < plan_end && (plan as u64) < image_end {
        return STATUS_INVALID;
    }
    let Ok(length) = usize::try_from(size) else {
        return STATUS_BOUNDS;
    };
    // SAFETY: an aligned, writable plan disjoint from the image.
    let plan = unsafe { &mut *plan };
    if size < EHDR_SIZE {
        // Invalidate a previously published plan.
        *plan = LoadPlan::default();
        return STATUS_BOUNDS;
    }
    // SAFETY: the caller's readable image of `size` bytes.
    let image = unsafe { core::slice::from_raw_parts(image, length) };
    build_plan(image, plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Header {
        kind: u32,
        flags: u32,
        offset: u64,
        vaddr: u64,
        filesz: u64,
        memsz: u64,
        align: u64,
    }

    fn load_header(flags: u32, offset: u64, vaddr: u64, filesz: u64, memsz: u64) -> Header {
        Header { kind: PT_LOAD, flags, offset, vaddr, filesz, memsz, align: 0x1000 }
    }

    fn image(image_type: u16, entry: u64, headers: &[Header], size: usize) -> Vec<u8> {
        let mut out = vec![0u8; size];
        out[..9].copy_from_slice(&[0x7F, b'E', b'L', b'F', 2, 1, 1, 0, 0]);
        out[16..18].copy_from_slice(&image_type.to_le_bytes());
        out[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
        out[20..24].copy_from_slice(&1u32.to_le_bytes());
        out[24..32].copy_from_slice(&entry.to_le_bytes());
        out[32..40].copy_from_slice(&64u64.to_le_bytes());
        out[52..54].copy_from_slice(&64u16.to_le_bytes());
        out[54..56].copy_from_slice(&56u16.to_le_bytes());
        out[56..58].copy_from_slice(&(headers.len() as u16).to_le_bytes());
        for (index, header) in headers.iter().enumerate() {
            let at = 64 + index * 56;
            out[at..at + 4].copy_from_slice(&header.kind.to_le_bytes());
            out[at + 4..at + 8].copy_from_slice(&header.flags.to_le_bytes());
            for (field, value) in [(8, header.offset), (16, header.vaddr), (32, header.filesz), (40, header.memsz), (48, header.align)] {
                out[at + field..at + field + 8].copy_from_slice(&value.to_le_bytes());
            }
        }
        out
    }

    fn static_image() -> Vec<u8> {
        image(2, 0x40_0080, &[
            load_header(PF_R | PF_X, 0, 0x40_0000, 0x200, 0x200),
            load_header(PF_R | PF_W, 0x1000, 0x40_1000, 0x10, 0x800),
            Header { kind: 7, flags: PF_R, offset: 0x1000, vaddr: 0x40_1000, filesz: 8, memsz: 16, align: 8 },
        ], 0x1100)
    }

    const INTERP: &[u8] = b"/lib64/ld-linux-x86-64.so.2\0";

    fn pie_image(path: &[u8]) -> Vec<u8> {
        let mut out = image(3, 0x180, &[
            load_header(PF_R | PF_X, 0, 0, 0x400, 0x400),
            Header { kind: PT_INTERP, flags: PF_R, offset: 0x300, vaddr: 0x300, filesz: path.len() as u64, memsz: path.len() as u64, align: 1 },
            load_header(PF_R | PF_W, 0x1000, 0x1000, 0x100, 0x2000),
            Header { kind: PT_DYNAMIC, flags: PF_R | PF_W, offset: 0x1000, vaddr: 0x1000, filesz: 0x40, memsz: 0x40, align: 8 },
        ], 0x1100);
        out[0x300..0x300 + path.len()].copy_from_slice(path);
        out
    }

    fn parse_into(bytes: &[u8]) -> (u32, LoadPlan) {
        let mut plan = LoadPlan::default();
        let status = unsafe { kernel_elf64_build_plan(bytes.as_ptr(), bytes.len() as u64, &mut plan) };
        (status, plan)
    }

    #[test]
    fn static_executables_keep_their_addresses() {
        let (status, plan) = parse_into(&static_image());
        assert_eq!(status, STATUS_OK);
        assert_eq!((plan.flags, plan.image_type, plan.segment_count), (PLAN_FLAG_VALID, ET_EXEC, 2));
        assert_eq!((plan.image_size, plan.entry_point, plan.load_bias), (0x1100, 0x40_0080, 0));
        assert_eq!(plan.segments[1], LoadSegment {
            file_offset: 0x1000, virtual_address: 0x40_1000, file_size: 0x10, memory_size: 0x800,
            flags: PF_R | PF_W, reserved: 0, alignment: 0x1000,
        });
        assert_eq!(plan.segments[2], LoadSegment::default(), "PT_TLS maps nothing");
        let mut gnu = static_image();
        gnu[7] = 3;
        assert_eq!(parse_into(&gnu).0, STATUS_OK, "GNU EI_OSABI");
    }

    #[test]
    fn position_independent_images_are_rebased_with_their_metadata() {
        let (status, plan) = parse_into(&pie_image(INTERP));
        assert_eq!(status, STATUS_OK);
        assert_eq!((plan.image_type, plan.load_bias, plan.entry_point), (ET_DYN, DYN_LOAD_BASE, DYN_LOAD_BASE + 0x180));
        assert_eq!((plan.interpreter_offset, plan.interpreter_size), (0x300, INTERP.len() as u64));
        assert_eq!((plan.dynamic_offset, plan.dynamic_size, plan.dynamic_virtual_address), (0x1000, 0x40, DYN_LOAD_BASE + 0x1000));
        assert_eq!(plan.segments[1].virtual_address, DYN_LOAD_BASE + 0x1000);
    }

    #[test]
    fn large_alignment_moves_the_bias_up() {
        let mut bytes = pie_image(INTERP);
        // p_align 2 MiB on the first PT_LOAD.
        bytes[64 + 48..64 + 56].copy_from_slice(&0x20_0000u64.to_le_bytes());
        let (status, plan) = parse_into(&bytes);
        assert_eq!(status, STATUS_OK);
        assert_eq!(plan.load_bias, DYN_LOAD_BASE);
        bytes[64 + 48..64 + 56].copy_from_slice(&0x8000_0000u64.to_le_bytes());
        assert_eq!(parse_into(&bytes).0, STATUS_CAPACITY);
        bytes[64 + 48..64 + 56].copy_from_slice(&0x3000u64.to_le_bytes());
        assert_eq!(parse_into(&bytes).0, STATUS_INVALID);
    }

    #[test]
    fn interpreter_paths_must_be_clean_absolute_paths() {
        for bad in [&b"lib/ld.so\0"[..], b"/lib/../ld.so\0", b"/lib/./ld.so\0", b"/lib/ld\0so\0", b"/lib/ld.so/", b"/.\0", b"/..\0"] {
            let (status, plan) = parse_into(&pie_image(bad));
            assert_eq!(status, STATUS_INVALID, "{:?}", core::str::from_utf8(bad));
            assert_eq!((plan.flags, plan.segment_count), (0, 0));
        }
        for good in [&b"/\0"[..], b"//lib//ld.so\0", b"/lib/.ld\0", b"/lib/.../ld\0", b"/lib/\0"] {
            assert_eq!(parse_into(&pie_image(good)).0, STATUS_OK, "{:?}", core::str::from_utf8(good));
        }
    }

    #[test]
    fn the_interpreters_path_can_lie_behind_the_first_part_of_the_file() {
        // `patchelf` moves it to the end.
        let bytes = pie_image(INTERP);
        let (mut whole, mut head) = (LoadPlan::default(), LoadPlan::default());
        assert_eq!(build_plan(&bytes, &mut whole), STATUS_OK);
        assert_eq!(build_plan_from_head(&bytes[..0x300], bytes.len() as u64, &mut head), STATUS_OK);
        assert_eq!(head, whole);
        // Even so it is in the file.
        assert_eq!(build_plan_from_head(&bytes[..0x300], 0x310, &mut head), STATUS_BOUNDS);
    }

    fn narrow_image(image_type: u16, entry: u32, headers: &[Header]) -> Vec<u8> {
        let mut out = vec![0u8; 0x1100];
        out[..7].copy_from_slice(&[0x7F, b'E', b'L', b'F', 1, 1, 1]);
        let halves = [image_type, 3, 1, 0, entry as u16, (entry >> 16) as u16, 52, 0, 0, 0, 0, 0, 52, 32, headers.len() as u16];
        out[16..46].copy_from_slice(&halves.map(u16::to_le_bytes).concat());
        for (index, header) in headers.iter().enumerate() {
            let address = header.vaddr as u32;
            let words = [
                header.kind, header.offset as u32, address, address, header.filesz as u32, header.memsz as u32,
                header.flags, header.align as u32,
            ];
            out[52 + 32 * index..84 + 32 * index].copy_from_slice(&words.map(u32::to_le_bytes).concat());
        }
        out
    }

    #[test]
    fn a_32_bit_program_becomes_the_same_plan() {
        let headers = [
            load_header(PF_R | PF_X, 0, 0x40_0000, 0x200, 0x200), load_header(PF_R | PF_W, 0x1000, 0x40_1000, 0x10, 0x800),
        ];
        let (status, wide) = parse_into(&image(2, 0x40_0080, &headers, 0x1100));
        assert_eq!(status, STATUS_OK);
        let (status, narrow) = parse_into(&narrow_image(2, 0x40_0080, &headers));
        assert_eq!(status, STATUS_OK);
        assert_eq!((wide.is_narrow, narrow.is_narrow), (0, 1));
        assert_eq!((narrow.entry_point, &narrow.segments), (wide.entry_point, &wide.segments));
        // One that can be anywhere comes below 4 GiB, and none can reach further.
        let part = |kind, offset, size| Header { kind, flags: PF_R, offset, vaddr: offset, filesz: size, memsz: size, align: 4 };
        let mut movable = narrow_image(3, 0x180, &[
            load_header(PF_R | PF_X, 0, 0, 0x400, 0x400), part(PT_INTERP, 0x300, 19), part(PT_DYNAMIC, 0x200, 0x40),
        ]);
        movable[0x300..0x313].copy_from_slice(b"/lib/ld-linux.so.2\0");
        let (status, moved) = parse_into(&movable);
        assert_eq!((status, moved.entry_point), (STATUS_OK, 0x5600_0180));
        let high = [load_header(PF_R | PF_X, 0, 0xFFFF_F000, 0x200, 0x200)];
        assert_ne!(parse_into(&narrow_image(2, 0xFFFF_F080, &high)).0, STATUS_OK);
    }

    #[test]
    fn rejections_report_their_status() {
        let check = |edit: &dyn Fn(&mut Vec<u8>), expected: u32| {
            let mut bytes = static_image();
            edit(&mut bytes);
            let (status, plan) = parse_into(&bytes);
            assert_eq!(status, expected);
            assert_eq!((plan.flags, plan.segment_count), (0, 0));
        };
        check(&|b| b[0] = 0, STATUS_INVALID);
        check(&|b| b[4] = 1, STATUS_UNSUPPORTED); // 32 bits, but not for the 80386
        check(&|b| b[4] = 3, STATUS_INVALID);
        check(&|b| b[7] = 9, STATUS_INVALID);
        check(&|b| b[16] = 1, STATUS_UNSUPPORTED); // ET_REL
        check(&|b| b[18] = 3, STATUS_UNSUPPORTED); // EM_386
        check(&|b| b[48] = 1, STATUS_UNSUPPORTED); // e_flags
        check(&|b| b[54] = 32, STATUS_INVALID); // e_phentsize
        check(&|b| { b[56] = 0; }, STATUS_INVALID);
        check(&|b| { b[56] = 33; }, STATUS_CAPACITY);
        check(&|b| { b[32] = 0x20; }, STATUS_INVALID); // table inside the header
        check(&|b| { b[33] = 0x11; }, STATUS_BOUNDS); // table past the image
        check(&|b| { b[24] = 0; b[25] = 0x11; b[26] = 0x40; }, STATUS_INVALID); // entry in the RW segment
        check(&|b| { b[64 + 4] = (PF_R | PF_W | PF_X) as u8; }, STATUS_INVALID); // W^X
        check(&|b| { b[120 + 41] = 0; b[120 + 40] = 0; }, STATUS_INVALID); // memsz zero
        check(&|b| { b[120 + 9] = 0x11; }, STATUS_BOUNDS); // p_offset past the image
        check(&|b| { b[120 + 17] = 0x01; b[120 + 18] = 0x40; b[120 + 9] = 0x01; }, STATUS_INVALID); // overlap
        check(&|b| { b[120 + 16] = 0x10; }, STATUS_INVALID); // not congruent
        check(&|b| { b[64 + 40..64 + 48].copy_from_slice(&u64::MAX.to_le_bytes()); }, STATUS_INVALID);
    }

    #[test]
    fn dynamic_images_need_mapped_dynamic_and_interpreter_bytes() {
        let check = |edit: &dyn Fn(&mut Vec<u8>), expected: u32| {
            let mut bytes = pie_image(INTERP);
            edit(&mut bytes);
            assert_eq!(parse_into(&bytes).0, expected);
        };
        let dynamic = 64 + 3 * 56;
        let interp = 64 + 56;
        check(&|b| b[dynamic] = 0, STATUS_UNSUPPORTED); // no PT_DYNAMIC
        check(&|b| { b[dynamic + 32] = 0x48; b[dynamic + 40] = 0x48; }, STATUS_INVALID); // size not a multiple of 16
        check(&|b| { b[dynamic + 8..dynamic + 16].copy_from_slice(&0x1100u64.to_le_bytes()); }, STATUS_BOUNDS);
        // PT_DYNAMIC bytes beyond the file-backed part of their PT_LOAD.
        check(&|b| { b[64 + 2 * 56 + 32] = 0x20; b[64 + 2 * 56 + 33] = 0; }, STATUS_INVALID);
        // Bytes at a different rebased address than its file offset implies.
        check(&|b| b[dynamic + 16] = 0x20, STATUS_INVALID);
        // A second PT_INTERP or PT_DYNAMIC.
        check(&|b| { b[64 + 2 * 56] = PT_INTERP as u8; }, STATUS_INVALID);
        // Interpreter bytes outside every PT_LOAD's file bytes.
        check(&|b| { b[interp + 8..interp + 10].copy_from_slice(&0x500u16.to_le_bytes()); b[0x500] = b'/'; }, STATUS_INVALID);
        // PT_INTERP at a fixed address, first without a PT_DYNAMIC.
        let mut exec = image(2, 0x40_0080, &[
            load_header(PF_R | PF_X, 0, 0x40_0000, 0x400, 0x400),
            Header { kind: PT_INTERP, flags: PF_R, offset: 0x300, vaddr: 0x40_0300, filesz: INTERP.len() as u64, memsz: INTERP.len() as u64, align: 1 },
        ], 0x400);
        exec[0x300..0x300 + INTERP.len()].copy_from_slice(INTERP);
        assert_eq!(parse_into(&exec).0, STATUS_UNSUPPORTED);
        let mut exec = image(2, 0x40_0080, &[
            load_header(PF_R | PF_X, 0, 0x40_0000, 0x400, 0x400),
            Header { kind: PT_INTERP, flags: PF_R, offset: 0x300, vaddr: 0x40_0300, filesz: INTERP.len() as u64, memsz: INTERP.len() as u64, align: 1 },
            Header { kind: PT_DYNAMIC, flags: PF_R, offset: 0x380, vaddr: 0x40_0380, filesz: 0x20, memsz: 0x20, align: 8 },
        ], 0x400);
        exec[0x300..0x300 + INTERP.len()].copy_from_slice(INTERP);
        let (status, plan) = parse_into(&exec);
        assert_eq!((status, plan.load_bias, plan.entry_point), (STATUS_OK, 0, 0x40_0080));
        assert_eq!((plan.interpreter_offset, plan.dynamic_virtual_address), (0x300, 0x40_0380));
    }

    #[test]
    fn export_preflight() {
        let bytes = static_image();
        let mut plan = LoadPlan { flags: 1, segment_count: 3, ..LoadPlan::default() };
        let status = unsafe { kernel_elf64_build_plan(bytes.as_ptr(), 63, &mut plan) };
        assert_eq!(status, STATUS_BOUNDS);
        assert_eq!(plan, LoadPlan::default(), "a short image clears the plan");
        plan.flags = 1;
        let null = unsafe { kernel_elf64_build_plan(core::ptr::null(), 64, &mut plan) };
        assert_eq!(null, STATUS_INVALID);
        let wrap = unsafe { kernel_elf64_build_plan(bytes.as_ptr(), u64::MAX, &mut plan) };
        assert_eq!(wrap, STATUS_BOUNDS);
        assert_eq!(plan.flags, 1, "preflight failures leave the plan");
        let mut storage = [LoadPlan::default(); 2];
        let base = storage.as_mut_ptr();
        let overlapping = unsafe { kernel_elf64_build_plan(base.cast::<u8>(), 2048, base.add(1)) };
        assert_eq!(overlapping, STATUS_INVALID);
    }
}
