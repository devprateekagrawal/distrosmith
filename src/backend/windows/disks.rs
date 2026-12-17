//! Reads partitions, drives and the firmware type straight from Windows. Read-only, and far
//! faster than PowerShell. Deleting still goes through the PowerShell checks in the parent.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_NOT_READY, ERROR_NO_MEDIA_IN_DRIVE};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    DRIVE_LAYOUT_INFORMATION_EX, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, IOCTL_STORAGE_GET_DEVICE_NUMBER,
    PARTITION_INFORMATION_EX, PARTITION_STYLE_GPT, STORAGE_DEVICE_NUMBER,
};
use windows_sys::Win32::System::SystemInformation::{
    FirmwareTypeBios, FirmwareTypeUefi, GetFirmwareType,
};
use windows_sys::core::GUID;

use super::to_partition;
use crate::model::{BootMode, DiskPartition, ShrinkableVolume};

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const MAX_DISKS: u32 = 64;

pub fn boot_mode() -> BootMode {
    let mut kind = 0;
    // SAFETY: `kind` is a valid place to write the answer.
    if unsafe { GetFirmwareType(&mut kind) } == 0 {
        return BootMode::Unknown;
    }
    #[allow(non_upper_case_globals)]
    match kind {
        FirmwareTypeUefi => BootMode::Uefi,
        FirmwareTypeBios => BootMode::LegacyBios,
        _ => BootMode::Unknown,
    }
}

/// Every partition, using the same numbers as Get-Partition. An error means a disk could not
/// be read, so the caller should ask PowerShell instead of showing an incomplete list.
pub fn partitions() -> io::Result<Vec<DiskPartition>> {
    let letters: Vec<_> = drive_letters()
        .filter(|(_, kind)| matches!(*kind, DRIVE_FIXED | DRIVE_REMOVABLE))
        .filter_map(|(letter, _)| Some((letter, device_number(letter)?)))
        .collect();

    let mut found = Vec::new();
    for disk in 0..MAX_DISKS {
        let file = match open_device(&format!(r"\\.\PhysicalDrive{disk}")) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let layout = match read_layout(&file) {
            Ok(layout) => layout,
            // An empty card reader.
            Err(e) if is_empty_drive(&e) => continue,
            Err(e) => return Err(e),
        };
        for (number, size, gpt) in layout {
            let letter = letters
                .iter()
                .find(|(_, place)| *place == (disk, number))
                .map(|(letter, _)| format!("{letter}:"));
            let kind = type_name(&gpt);
            found.push(to_partition(disk, number, size, letter, &gpt, kind));
        }
    }
    if found.is_empty() {
        return Err(io::Error::other("no partitions found"));
    }
    Ok(found)
}

/// Windows (NTFS) drives. How far each can shrink is slow to work out, so until that is
/// checked `max_shrink_bytes` is only the free space.
pub fn ntfs_volumes() -> Vec<ShrinkableVolume> {
    drive_letters()
        // The device number leaves out made-up drives, such as ones from `subst`.
        .filter(|(letter, kind)| *kind == DRIVE_FIXED && device_number(*letter).is_some())
        .filter_map(|(letter, _)| ntfs_volume(letter))
        .collect()
}

fn ntfs_volume(letter: char) -> Option<ShrinkableVolume> {
    let root = wide(&format!("{letter}:\\"));
    let mut label = [0u16; 261];
    let mut file_system = [0u16; 261];
    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY: `root` ends in a zero, and every buffer is passed with its real length.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            null_mut(),
            null_mut(),
            null_mut(),
            file_system.as_mut_ptr(),
            file_system.len() as u32,
        ) != 0
            && GetDiskFreeSpaceExW(root.as_ptr(), null_mut(), &mut total, &mut free) != 0
    };
    if !ok || from_wide(&file_system) != "NTFS" {
        return None;
    }
    Some(ShrinkableVolume {
        drive_letter: format!("{letter}:"),
        label: from_wide(&label),
        free_bytes: free,
        total_bytes: total,
        max_shrink_bytes: free,
    })
}

fn drive_letters() -> impl Iterator<Item = (char, u32)> {
    // SAFETY: takes nothing and only returns a bit for each letter in use.
    let used = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(move |(i, _)| used & (1 << i) != 0)
        .map(|(_, letter)| {
            let root = wide(&format!("{letter}:\\"));
            // SAFETY: `root` ends in a zero.
            (letter, unsafe { GetDriveTypeW(root.as_ptr()) })
        })
}

/// The disk and partition number behind a drive letter.
fn device_number(letter: char) -> Option<(u32, u32)> {
    let file = open_device(&format!(r"\\.\{letter}:")).ok()?;
    let mut out = STORAGE_DEVICE_NUMBER::default();
    // SAFETY: `out` is a plain struct and its real size is passed.
    unsafe {
        query(
            &file,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            (&raw mut out).cast(),
            size_of::<STORAGE_DEVICE_NUMBER>(),
        )
    }
    .ok()?;
    Some((out.DeviceNumber, out.PartitionNumber))
}

/// Number, size and GPT type of each partition. The type is empty on MBR disks.
fn read_layout(disk: &File) -> io::Result<Vec<(u32, u64, String)>> {
    // u64 keeps the buffer aligned for the structs. 64 KB holds over 400 partitions.
    let mut buffer = vec![0u64; 8 * 1024];
    let bytes = buffer.len() * size_of::<u64>();
    // SAFETY: the buffer is valid for `bytes` bytes.
    let written = unsafe {
        query(disk, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, buffer.as_mut_ptr().cast(), bytes)?
    };
    let first = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    if written < first {
        return Ok(Vec::new());
    }
    let base = buffer.as_ptr().cast::<u8>();
    // SAFETY: Windows filled in the header, as checked above.
    let count = unsafe { (*base.cast::<DRIVE_LAYOUT_INFORMATION_EX>()).PartitionCount } as usize;
    let count = count.min((written - first) / size_of::<PARTITION_INFORMATION_EX>());

    let mut found = Vec::new();
    for i in 0..count {
        // SAFETY: `count` is limited to the entries Windows wrote, and the buffer is aligned.
        let entry = unsafe { &*base.add(first).cast::<PARTITION_INFORMATION_EX>().add(i) };
        if entry.PartitionNumber == 0 {
            continue; // An unused MBR slot.
        }
        let gpt = if entry.PartitionStyle == PARTITION_STYLE_GPT {
            // SAFETY: the style says which part of the union is filled in.
            guid_text(unsafe { &entry.Anonymous.Gpt.PartitionType })
        } else {
            String::new()
        };
        found.push((entry.PartitionNumber, entry.PartitionLength as u64, gpt));
    }
    Ok(found)
}

/// Opens a disk or drive for questions only: access 0 can't read or write its contents.
fn open_device(path: &str) -> io::Result<File> {
    OpenOptions::new().access_mode(0).share_mode(7).open(path)
}

/// # Safety
/// `out` must be valid for writing `len` bytes.
unsafe fn query(file: &File, code: u32, out: *mut c_void, len: usize) -> io::Result<usize> {
    let mut written = 0;
    // SAFETY: the handle is open, and the caller vouches for `out`.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            code,
            null(),
            0,
            out,
            len as u32,
            &mut written,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(written as usize)
}

fn is_empty_drive(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_NOT_READY | ERROR_NO_MEDIA_IN_DRIVE)
    )
}

fn type_name(gpt: &str) -> &'static str {
    match gpt {
        "" => "MBR",
        super::EFI_GPT_TYPE => "System",
        "e3c9e316-0b5c-4db8-817d-f92df00215ae" => "Reserved",
        "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7" => "Basic",
        "de94bba4-06d1-4d40-a16a-bfd50179d6ac" => "Recovery",
        _ => "Unknown",
    }
}

fn guid_text(g: &GUID) -> String {
    let d = g.data4;
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1, g.data2, g.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
    )
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn from_wide(text: &[u16]) -> String {
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}
