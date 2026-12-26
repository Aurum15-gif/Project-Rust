//! The computer's NVMe disk in a start whose own disk is in memory. The controller stays as it
//! is until a program opens the disk. Commands go to queue 1 as for the other disk, with pages of
//! their own, and nothing is cached. All functions need the kernel's page root.

use super::*;

/// How often to look for an answer, which is about two minutes. A disk that stores gigabytes at the end of a
/// long copy can need many seconds, and only the program that prepares the disk waits for it.
const PATIENCE: u32 = u32::MAX;

static mut PAGES: Dma = Dma::EMPTY;
static mut QUEUE: Queue = Queue::new();
/// As `WRITE_PAGES`.
static mut WRITES_HERE: WritePages = WritePages([[0; 4096]; WRITES]);
/// How many sectors the disk has, or zero before the controller has started.
static mut SECTORS: u64 = 0;

fn queue() -> &'static mut Queue {
    // SAFETY: system calls run one at a time, and each use ends before the next one.
    unsafe { &mut *address!(QUEUE, *mut Queue) }
}

fn registers() -> u64 {
    field!(nvme_info_record, PciNvmeInfo).bar0_physical
}

fn device() -> Device {
    Device::uncached_io(registers(), addr_of_mut!(PAGES))
}

/// Whether there is such a disk.
pub fn is_there() -> bool {
    ext4_device_registers() == IN_MEMORY && field!(nvme_mapping_status, u32) == 1
}

pub fn sectors() -> u64 {
    field!(SECTORS, u64)
}

/// Start the controller, unless it runs. Says whether the disk can be used.
pub fn start() -> bool {
    if !is_there() {
        return false;
    }
    if sectors() != 0 {
        return true;
    }
    let bar = registers();
    // SAFETY: aligned registers in the mapped first page.
    let (capabilities, version) = unsafe {
        ((bar as *const u64).read_volatile(), ((bar + 8) as *const u32).read_volatile())
    };
    if !start::usable(capabilities, version) {
        return false;
    }
    *queue() = Queue::new();
    let Some(sectors) = start_controller(bar, addr_of_mut!(PAGES)) else { return false };
    // SAFETY: as for the queue.
    unsafe { address!(SECTORS, *mut u64).write(sectors) };
    true
}

/// Read at most eight sectors. Says where they are until the next call.
pub fn read(lba: u64, nlb: u32) -> Option<*const u8> {
    // What is on its way to the disk is not there yet.
    queue().finish_writes(&mut device(), PATIENCE);
    // SAFETY: this is only the address of the page.
    let page = unsafe { addr_of!(PAGES.data) };
    let request = Request { op: Operation::Read, page: page as u64, lba, nlb };
    (queue().transfer(&mut device(), request, PATIENCE) == 0).then_some(page.cast())
}

/// A page for new contents of these sectors, which holds the old ones if they are `needed`.
/// `write` then takes its number.
pub fn page(lba: u64, nlb: u32, needed: bool) -> Option<(usize, *mut u8)> {
    let place = queue().place(&mut device(), lba, nlb, false, PATIENCE)?;
    let page = address!(WRITES_HERE) + place as u64 * 4096;
    let request = Request { op: Operation::Read, page, lba, nlb };
    (!needed || queue().transfer(&mut device(), request, PATIENCE) == 0).then_some((place, page as *mut u8))
}

/// Begin to write such a page. `store` tells whether it worked.
pub fn write(place: usize, lba: u64, nlb: u32) -> bool {
    let page = address!(WRITES_HERE) + place as u64 * 4096;
    queue().start_write(&mut device(), place, Request { op: Operation::Write, page, lba, nlb }) == 0
}

/// Wait until the disk has stored everything. Says whether all writes since the start have worked.
pub fn store() -> bool {
    let mut io = device();
    if queue().finish_writes(&mut io, PATIENCE) != 0 || queue().start_flush(&mut io) != 0 {
        return false;
    }
    for _ in 0..PATIENCE {
        if let Some(status) = queue().flushed(&mut io) {
            return status == 0;
        }
        core::hint::spin_loop();
    }
    false
}

/// As `super::shut_down`.
pub(super) fn shut_down() {
    if sectors() != 0 {
        queue().finish_writes(&mut device(), PATIENCE);
        shut_down_controller(Device::admin(registers(), addr_of_mut!(PAGES)));
    }
}
