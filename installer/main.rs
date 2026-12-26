//! Installs Project Rust: `installer DISK EFI SYSTEM` replaces everything on DISK, a device or a
//! file, with two partitions, after a question that has to be answered with ERASE. The first gets
//! the files of the directory EFI, with which the firmware starts the computer. The second gets the
//! system's files: SYSTEM is an ext4 file system, compressed with gzip, which then grows to the size
//! of the partition. The programs `zcat` and `resize2fs` do this.

mod fat;
mod keyboard;
mod layout;
#[path = "../kernel/rust/src/bus/partitions.rs"]
mod partitions;

use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};

const SECTOR: u64 = 512;
const ANSWER: &str = "ERASE";
const PART: u64 = 1 << 20;

fn read_directory(path: &Path) -> Result<Vec<(String, fat::Entry)>, Box<dyn Error>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| "a file name is not Unicode")?;
        let contents = if entry.file_type()?.is_dir() {
            fat::Entry::Directory(read_directory(&entry.path())?)
        } else {
            fat::Entry::File(fs::read(entry.path())?)
        };
        entries.push((name, contents));
    }
    entries.sort_by(|(one, _), (other, _)| one.cmp(other));
    Ok(entries)
}

/// A random number that names something, as RFC 9562 wants it (version 4).
fn random_name() -> std::io::Result<[u8; 16]> {
    let mut name = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut name)?;
    // The table stores the first three parts with their last byte first.
    name[7] = name[7] & 0x0F | 0x40;
    name[8] = name[8] & 0x3F | 0x80;
    Ok(name)
}

/// Whether the person at the computer wants to lose everything on this disk.
fn may_erase(bytes: u64) -> std::io::Result<bool> {
    // Someone may type as soon as the question appears.
    let keys = keyboard::Keys::new()?;
    println!("\nProject Rust will be installed on this computer's disk ({} GB).", bytes / 1_000_000_000);
    println!("Everything on this disk will be deleted, also Windows and all files, and cannot be brought back.");
    print!("Type {ANSWER} and press Enter to install. Anything else changes nothing: ");
    std::io::stdout().flush()?;
    Ok(keys.line()? == ANSWER)
}

/// Unpack the system's file system to its partition.
fn copy(disk: &mut File, system: &str, place: partitions::Partition) -> Result<(), Box<dyn Error>> {
    let mut unpacker = Command::new("zcat").arg(system).stdout(Stdio::piped()).spawn()?;
    let mut unpacked = unpacker.stdout.take().ok_or("zcat has no output")?;
    disk.seek(SeekFrom::Start(place.first * SECTOR))?;
    let (mut part, mut done) = (Vec::new(), 0);
    loop {
        part.clear();
        // Large writes, because each one waits for the disk.
        if (&mut unpacked).take(PART).read_to_end(&mut part)? == 0 {
            break;
        }
        done += part.len() as u64;
        if done > place.sectors * SECTOR {
            return Err("the disk is too small for the system".into());
        }
        disk.write_all(&part)?;
        if done % (PART << 8) == 0 {
            // Otherwise the disk would store all of it at the end, without any news.
            disk.sync_all()?;
            println!("Copied {} MB", done >> 20);
        }
    }
    if done == 0 || !unpacker.wait()?.success() {
        return Err("the system's files are damaged".into());
    }
    Ok(disk.sync_all()?)
}

fn install() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [path, files, system_files] = arguments.as_slice() else { return Err("usage: installer DISK EFI SYSTEM".into()) };
    let files = [("EFI".to_string(), fat::Entry::Directory(read_directory(Path::new(files))?))];
    let names = [random_name()?, random_name()?, random_name()?];
    let mut disk = OpenOptions::new().read(true).write(true).open(path)?;
    let bytes = disk.seek(SeekFrom::End(0))?;
    let sectors = bytes / SECTOR;
    let table = layout::table(sectors, |number| names[usize::from(number)]).ok_or("the disk is too small")?;
    let system = layout::system(sectors).ok_or("the disk is too small")?;
    if !may_erase(bytes)? {
        return Err("nothing was changed".into());
    }

    // The old tables go first and the new ones come last, so a disk on which this was
    // interrupted does not look like one that can be used.
    let put = |disk: &mut File, bytes: [&[u8]; 2]| {
        for (sector, bytes) in [0, table.end_first].into_iter().zip(bytes) {
            disk.seek(SeekFrom::Start(sector * SECTOR))?;
            disk.write_all(bytes)?;
        }
        disk.sync_all()
    };
    put(&mut disk, [&vec![0; table.start.len()], &vec![0; table.end.len()]])?;
    let [number, ..] = names[0].as_chunks().0 else { unreachable!("a name has 16 bytes") };
    if !fat::write(&mut disk, layout::START_FIRST, layout::START_SECTORS, &files, *number)? {
        return Err("the files do not fit on the first partition".into());
    }
    copy(&mut disk, system_files, system)?;
    let place = format!("{path}?offset={}", system.first * SECTOR);
    // The kernel clears each place for an inode when it uses it, so nobody has to do it now.
    let grown = Command::new("resize2fs").env("RESIZE2FS_FORCE_LAZY_ITABLE_INIT", "1")
        .args([place, format!("{}s", system.sectors)]).status()?;
    if !grown.success() {
        return Err("the file system could not grow to the size of the disk".into());
    }
    put(&mut disk, [&table.start, &table.end])?;
    // The kernel will look in the same way.
    let mut page = [0; 4096];
    disk.seek(SeekFrom::Start(0))?;
    disk.read_exact(&mut page)?;
    if partitions::find(&page, sectors) != Some(system) {
        return Err("the disk did not keep its new table".into());
    }
    println!("Project Rust is installed.");
    Ok(())
}

fn main() -> std::process::ExitCode {
    match install() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Not installed: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
