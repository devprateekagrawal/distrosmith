use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn cmd_no_window(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

use serde::Deserialize;

use super::{simulate_install_prep, simulate_plan, simulate_rollback_install_prep, SystemBackend};
use crate::model::{
    friendly_distro_name, is_protected_efi_folder, ActionLog, BootMode, DiskPartition, EfiEntry,
    FirmwareBootEntry, InstallPrepPlan, RemovalPlan, ScanReport, ShrinkableVolume,
};

mod disks;

pub struct WindowsBackend;

impl SystemBackend for WindowsBackend {
    fn scan(&self) -> ScanReport {
        let is_admin = check_is_admin();
        let boot_mode = disks::boot_mode();
        let mut warnings = Vec::new();

        if !is_admin {
            warnings.push(
                "Not running as Administrator: EFI partition & NVRAM firmware scan requires elevation. Run as Administrator for live boot inspection, or enable Demo Mode."
                    .to_string(),
            );
        }

        let partitions = disks::partitions().unwrap_or_else(|_| scan_partitions(&mut warnings));
        let shrinkable_volumes = disks::ntfs_volumes();
        let mut efi_entries = Vec::new();
        let mut firmware_entries = Vec::new();
        let mut efi_mount_point = None;

        if is_admin && boot_mode == BootMode::Uefi {
            if let Some(mount) = MountedEsp::acquire(&mut warnings) {
                let efi_root = mount.efi_root();
                efi_mount_point = Some(efi_root.to_string_lossy().to_string());
                efi_entries = scan_efi_dir(&efi_root, &mut warnings);
            }
            firmware_entries = scan_firmware_bcd(&mut warnings);
        } else if is_admin && boot_mode == BootMode::LegacyBios {
            warnings.push(
                "Legacy BIOS/MBR detected. EFI cleanup does not apply; MBR restoration requires Windows Recovery (bootrec /fixmbr or bootsect)."
                    .to_string(),
            );
        }

        ScanReport {
            os_name: "Windows".to_string(),
            is_admin,
            boot_mode,
            efi_mount_point,
            efi_entries,
            firmware_entries,
            partitions,
            shrinkable_volumes,
            warnings,
            is_demo: false,
        }
    }

    fn shrink_limits(&self) -> Vec<(String, u64)> {
        scan_shrinkable_volumes(&mut Vec::new())
            .into_iter()
            .map(|v| (v.drive_letter, v.max_shrink_bytes))
            .collect()
    }

    fn execute_plan(&self, plan: &RemovalPlan, dry_run: bool) -> Vec<ActionLog> {
        if dry_run {
            return simulate_plan(plan);
        }

        let mut logs = Vec::new();

        if !check_is_admin() {
            logs.push(ActionLog {
                step: "Privilege check".to_string(),
                success: false,
                detail: "Administrator privileges are required to modify EFI and NVRAM."
                    .to_string(),
            });
            return logs;
        }

        let (protected, reason) = is_protected_efi_folder(&plan.target_efi_folder);
        if protected {
            logs.push(ActionLog {
                step: "Safety guardrail".to_string(),
                success: false,
                detail: format!(
                    "Blocked deletion of protected folder '{}': {}",
                    plan.target_efi_folder,
                    reason.unwrap_or_default()
                ),
            });
            return logs;
        }

        let mut mount_warnings = Vec::new();
        let Some(esp) = MountedEsp::acquire(&mut mount_warnings) else {
            logs.push(ActionLog {
                step: "Mount EFI System Partition".to_string(),
                success: false,
                detail: mount_warnings.join("; "),
            });
            return logs;
        };

        let target_dir = esp.efi_root().join(&plan.target_efi_folder);
        if !target_dir.exists() {
            logs.push(ActionLog {
                step: "Locate EFI folder".to_string(),
                success: false,
                detail: format!("Target folder '{}' does not exist.", target_dir.display()),
            });
            return logs;
        }

        // 1. Backup
        let backup_root = PathBuf::from(&plan.backup_dir);
        if let Err(e) = fs::create_dir_all(&backup_root) {
            logs.push(ActionLog {
                step: "Create backup directory".to_string(),
                success: false,
                detail: format!("Failed to create '{}': {e}", backup_root.display()),
            });
            return logs;
        }

        let bcd_backup = backup_root.join("bcd_backup");
        let bcd_export = cmd_no_window("bcdedit")
            .args(["/export", &bcd_backup.to_string_lossy()])
            .output();
        match bcd_export {
            Ok(out) if out.status.success() => {
                logs.push(ActionLog {
                    step: "Backup Windows BCD".to_string(),
                    success: true,
                    detail: format!("Exported BCD to '{}'", bcd_backup.display()),
                });
            }
            Ok(out) => {
                logs.push(ActionLog {
                    step: "Backup Windows BCD".to_string(),
                    success: false,
                    detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
                });
                return logs;
            }
            Err(e) => {
                logs.push(ActionLog {
                    step: "Backup Windows BCD".to_string(),
                    success: false,
                    detail: format!("Failed to run bcdedit /export: {e}"),
                });
                return logs;
            }
        }

        let efi_backup_dest = backup_root.join(&plan.target_efi_folder);
        if let Err(e) = copy_dir_all(&target_dir, &efi_backup_dest) {
            logs.push(ActionLog {
                step: "Backup EFI folder".to_string(),
                success: false,
                detail: format!("Failed to copy '{}': {e}", target_dir.display()),
            });
            return logs;
        }
        logs.push(ActionLog {
            step: "Backup EFI folder".to_string(),
            success: true,
            detail: format!("Copied '{}' to '{}'", target_dir.display(), efi_backup_dest.display()),
        });

        // 2. Delete EFI folder
        match fs::remove_dir_all(&target_dir) {
            Ok(()) => logs.push(ActionLog {
                step: "Remove EFI bootloader folder".to_string(),
                success: true,
                detail: format!("Deleted '{}'", target_dir.display()),
            }),
            Err(e) => {
                logs.push(ActionLog {
                    step: "Remove EFI bootloader folder".to_string(),
                    success: false,
                    detail: format!("Failed to delete '{}': {e}", target_dir.display()),
                });
                return logs;
            }
        }

        // 3. Delete matching NVRAM firmware entries
        for id in &plan.matching_firmware_ids {
            if id.eq_ignore_ascii_case("{bootmgr}") || id.eq_ignore_ascii_case("{fwbootmgr}") {
                logs.push(ActionLog {
                    step: format!("Skip protected entry {id}"),
                    success: false,
                    detail: "Refused to delete Windows Boot Manager entry.".to_string(),
                });
                continue;
            }
            match cmd_no_window("bcdedit").args(["/delete", id]).output() {
                Ok(out) if out.status.success() => logs.push(ActionLog {
                    step: format!("Delete NVRAM entry {id}"),
                    success: true,
                    detail: format!("Removed firmware entry {id}"),
                }),
                Ok(out) => logs.push(ActionLog {
                    step: format!("Delete NVRAM entry {id}"),
                    success: false,
                    detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
                }),
                Err(e) => logs.push(ActionLog {
                    step: format!("Delete NVRAM entry {id}"),
                    success: false,
                    detail: format!("Failed to run bcdedit /delete {id}: {e}"),
                }),
            }
        }

        // 4. Restore Windows Boot Manager first in firmware boot order
        if plan.restore_windows_boot_first {
            match cmd_no_window("bcdedit")
                .args(["/set", "{fwbootmgr}", "displayorder", "{bootmgr}", "/addfirst"])
                .output()
            {
                Ok(out) if out.status.success() => logs.push(ActionLog {
                    step: "Restore Windows Boot Manager priority".to_string(),
                    success: true,
                    detail: "Set {bootmgr} first in firmware displayorder.".to_string(),
                }),
                Ok(out) => logs.push(ActionLog {
                    step: "Restore Windows Boot Manager priority".to_string(),
                    success: false,
                    detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
                }),
                Err(e) => logs.push(ActionLog {
                    step: "Restore Windows Boot Manager priority".to_string(),
                    success: false,
                    detail: format!("Failed to update displayorder: {e}"),
                }),
            }
        }

        // 5. Optional: delete selected Linux candidate partitions
        if !plan.partitions_to_delete.is_empty() {
            let mut verify_warnings = Vec::new();
            let current_parts = scan_partitions(&mut verify_warnings);
            for target in &plan.partitions_to_delete {
                if !is_safe_to_delete(&current_parts, target) {
                    logs.push(ActionLog {
                        step: format!(
                            "Safety check Disk {} Part {}",
                            target.disk_number, target.partition_number
                        ),
                        success: false,
                        detail: "Refused to delete: partition is not a verified unmounted Linux candidate."
                            .to_string(),
                    });
                    continue;
                }

                let cmd = remove_partition_command(target);
                match cmd_no_window("powershell")
                    .args(["-NoProfile", "-Command", &cmd])
                    .output()
                {
                    Ok(out) if out.status.success() => logs.push(ActionLog {
                        step: format!(
                            "Delete Disk {} Partition {}",
                            target.disk_number, target.partition_number
                        ),
                        success: true,
                        detail: "Partition removed (space is now Unallocated in Disk Management)."
                            .to_string(),
                    }),
                    Ok(out) => logs.push(ActionLog {
                        step: format!(
                            "Delete Disk {} Partition {}",
                            target.disk_number, target.partition_number
                        ),
                        success: false,
                        detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
                    }),
                    Err(e) => logs.push(ActionLog {
                        step: format!(
                            "Delete Disk {} Partition {}",
                            target.disk_number, target.partition_number
                        ),
                        success: false,
                        detail: format!("Failed to run Remove-Partition: {e}"),
                    }),
                }
            }
        }

        logs
    }

    fn execute_install_prep(&self, plan: &InstallPrepPlan, dry_run: bool) -> Vec<ActionLog> {
        if dry_run {
            return simulate_install_prep(plan);
        }

        let mut logs = Vec::new();
        if !check_is_admin() {
            logs.push(ActionLog {
                step: "Privilege check".to_string(),
                success: false,
                detail: "Administrator privileges are required to shrink volumes and create partitions."
                    .to_string(),
            });
            return logs;
        }

        let iso = Path::new(&plan.iso_path);
        if !iso.is_file() {
            logs.push(ActionLog {
                step: "Validate ISO".to_string(),
                success: false,
                detail: format!("ISO file not found: '{}'", plan.iso_path),
            });
            return logs;
        }

        let mut warn = Vec::new();
        let volumes = scan_shrinkable_volumes(&mut warn);
        let Some(vol) = volumes
            .iter()
            .find(|v| v.drive_letter.eq_ignore_ascii_case(&plan.source_drive))
        else {
            logs.push(ActionLog {
                step: "Validate target volume".to_string(),
                success: false,
                detail: format!("Volume '{}' not found or not NTFS.", plan.source_drive),
            });
            return logs;
        };

        let total_mb = plan.boot_part_mb + plan.data_part_mb;
        let required_bytes = total_mb * 1024 * 1024;
        if vol.max_shrink_bytes < required_bytes {
            logs.push(ActionLog {
                step: "Shrinkable space check".to_string(),
                success: false,
                detail: format!(
                    "{} can only shrink by {} (you requested {} MB). Pick another drive or reduce partition sizes.",
                    plan.source_drive,
                    crate::model::format_bytes(vol.max_shrink_bytes),
                    total_mb
                ),
            });
            return logs;
        }

        let Some(mounted_iso) = MountedIso::mount(&plan.iso_path, &mut logs) else {
            return logs;
        };

        let free_letters = find_free_drive_letters(2);
        if free_letters.len() < 2 {
            logs.push(ActionLog {
                step: "Assign temporary drive letters".to_string(),
                success: false,
                detail: "Need 2 unused drive letters to format LIVE_BOOT and LIVE_DATA."
                    .to_string(),
            });
            return logs;
        }
        let boot_letter = free_letters[0];
        let data_letter = free_letters[1];
        let vol_letter = plan.source_drive.trim_end_matches(':');

        let diskpart_script = format!(
            "select volume {vol_letter}\nshrink desired={total_mb}\ncreate partition primary size={}\nformat fs=fat32 quick label=\"LIVE_BOOT\"\nassign letter={boot_letter}\nselect volume {vol_letter}\ncreate partition primary size={}\nformat fs=ntfs quick label=\"LIVE_DATA\"\nassign letter={data_letter}\n",
            plan.boot_part_mb, plan.data_part_mb
        );

        let dp_path = std::env::temp_dir().join("distrosmith_prep.txt");
        if let Err(e) = fs::write(&dp_path, &diskpart_script) {
            logs.push(ActionLog {
                step: "Prepare diskpart script".to_string(),
                success: false,
                detail: format!("Failed to write temp script: {e}"),
            });
            return logs;
        }

        let dp_out = cmd_no_window("diskpart")
            .args(["/s", &dp_path.to_string_lossy()])
            .output();
        let _ = fs::remove_file(&dp_path);

        match dp_out {
            Ok(o) if o.status.success() => logs.push(ActionLog {
                step: "Shrink & create LIVE_BOOT + LIVE_DATA".to_string(),
                success: true,
                detail: format!(
                    "Shrunk {} by {} MB and formatted {boot_letter}: (FAT32) + {data_letter}: (NTFS).",
                    plan.source_drive, total_mb
                ),
            }),
            Ok(o) => {
                logs.push(ActionLog {
                    step: "Shrink & create LIVE_BOOT + LIVE_DATA".to_string(),
                    success: false,
                    detail: String::from_utf8_lossy(&o.stdout).trim().to_string(),
                });
                return logs;
            }
            Err(e) => {
                logs.push(ActionLog {
                    step: "Shrink & create LIVE_BOOT + LIVE_DATA".to_string(),
                    success: false,
                    detail: format!("Failed to run diskpart: {e}"),
                });
                return logs;
            }
        }

        let iso_root = PathBuf::from(format!("{}:\\", mounted_iso.letter));
        let boot_root = PathBuf::from(format!("{boot_letter}:\\"));
        let data_root = PathBuf::from(format!("{data_letter}:\\"));

        // Copy boot files to LIVE_BOOT (FAT32): /EFI, /boot, /.disk, and /casper/* except *.squashfs
        for dir_name in ["EFI", "boot", ".disk"] {
            let src = iso_root.join(dir_name);
            if src.exists() {
                if let Err(e) = copy_dir_all(&src, &boot_root.join(dir_name)) {
                    logs.push(ActionLog {
                        step: format!("Copy /{dir_name} to LIVE_BOOT"),
                        success: false,
                        detail: format!("{e}"),
                    });
                    rollback_live_partitions(&plan.source_drive, &mut logs);
                    return logs;
                }
            }
        }
        let iso_casper = iso_root.join("casper");
        if iso_casper.exists() {
            let boot_casper = boot_root.join("casper");
            let _ = fs::create_dir_all(&boot_casper);
            if let Ok(entries) = fs::read_dir(&iso_casper) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.to_ascii_lowercase().ends_with(".squashfs") {
                        continue;
                    }
                    let dst = boot_casper.join(&name);
                    let res = if p.is_dir() {
                        copy_dir_all(&p, &dst)
                    } else {
                        fs::copy(&p, &dst).map(|_| ())
                    };
                    if let Err(e) = res {
                        logs.push(ActionLog {
                            step: format!("Copy /casper/{name} to LIVE_BOOT"),
                            success: false,
                            detail: format!("{e}"),
                        });
                        rollback_live_partitions(&plan.source_drive, &mut logs);
                        return logs;
                    }
                }
            }
        }
        logs.push(ActionLog {
            step: "Populate LIVE_BOOT (FAT32)".to_string(),
            success: true,
            detail: "Copied /EFI, /boot, /.disk, and /casper/* (excluding *.squashfs).".to_string(),
        });

        // Copy everything from ISO root to LIVE_DATA (NTFS) except /EFI and /boot
        match fs::read_dir(&iso_root) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.eq_ignore_ascii_case("efi") || name.eq_ignore_ascii_case("boot") {
                        continue;
                    }
                    let src = entry.path();
                    let dst = data_root.join(&name);
                    let res = if src.is_dir() {
                        copy_dir_all(&src, &dst)
                    } else {
                        fs::copy(&src, &dst).map(|_| ())
                    };
                    if let Err(e) = res {
                        logs.push(ActionLog {
                            step: format!("Copy /{name} to LIVE_DATA"),
                            success: false,
                            detail: format!("{e}"),
                        });
                        rollback_live_partitions(&plan.source_drive, &mut logs);
                        return logs;
                    }
                }
            }
            Err(e) => {
                logs.push(ActionLog {
                    step: "Read ISO root".to_string(),
                    success: false,
                    detail: format!("{e}"),
                });
                rollback_live_partitions(&plan.source_drive, &mut logs);
                return logs;
            }
        }
        logs.push(ActionLog {
            step: "Populate LIVE_DATA (NTFS)".to_string(),
            success: true,
            detail: "Copied all ISO contents (casper, .disk, dists, pool, etc.) except /EFI and /boot."
                .to_string(),
        });

        if plan.copy_full_iso_to_data {
            let iso_filename = iso
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "distro.iso".to_string());
            match fs::copy(iso, data_root.join(&iso_filename)) {
                Ok(_) => {
                    let helper = format!(
                        "#!/bin/bash\nset -e\nsudo mkdir -p /mnt/live_data /mnt/iso\nsudo mount -o ro $(blkid -L LIVE_DATA) /mnt/live_data\nsudo mount -o loop /mnt/live_data/{iso_filename} /mnt/iso\nsudo mount --bind /mnt/iso /cdrom\nls /cdrom\n"
                    );
                    let _ = fs::write(data_root.join("mount_cdrom.sh"), helper);
                    logs.push(ActionLog {
                        step: "Copy full ISO + mount_cdrom.sh".to_string(),
                        success: true,
                        detail: format!("Copied '{iso_filename}' and created mount_cdrom.sh on LIVE_DATA."),
                    });
                }
                Err(e) => {
                    logs.push(ActionLog {
                        step: "Copy full ISO to LIVE_DATA".to_string(),
                        success: false,
                        detail: format!("{e}"),
                    });
                    rollback_live_partitions(&plan.source_drive, &mut logs);
                    return logs;
                }
            }
        }

        // Hide LIVE_BOOT drive letter so Explorer stays clean
        let _ = cmd_no_window("mountvol")
            .args([&format!("{boot_letter}:"), "/D"])
            .output();

        logs
    }

    fn rollback_install_prep(&self, source_drive: &str, dry_run: bool) -> Vec<ActionLog> {
        if dry_run {
            return simulate_rollback_install_prep(source_drive);
        }

        let mut logs = Vec::new();
        if !check_is_admin() {
            logs.push(ActionLog {
                step: "Privilege check".to_string(),
                success: false,
                detail: "Administrator privileges are required to remove partitions and extend drives."
                    .to_string(),
            });
            return logs;
        }
        rollback_live_partitions(source_drive, &mut logs);
        logs
    }
}

fn rollback_live_partitions(source_drive: &str, logs: &mut Vec<ActionLog>) {
    let find_script = "Get-Volume | Where-Object { $_.FileSystemLabel -in @('LIVE_BOOT','LIVE_DATA') } | ForEach-Object { $p = $_ | Get-Partition -ErrorAction SilentlyContinue; if($p){ [PSCustomObject]@{ Label=$_.FileSystemLabel; DiskNumber=$p.DiskNumber; PartitionNumber=$p.PartitionNumber } } } | ConvertTo-Json -Compress";
    let out = cmd_no_window("powershell")
        .args(["-NoProfile", "-Command", find_script])
        .output();

    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct LivePart {
        label: String,
        disk_number: u32,
        partition_number: u32,
    }

    let mut removed_any = false;
    if let Ok(o) = out {
        let raw = String::from_utf8_lossy(&o.stdout).trim().to_string();
        let parts: Vec<LivePart> = if raw.starts_with('[') {
            serde_json::from_str(&raw).unwrap_or_default()
        } else if raw.starts_with('{') {
            serde_json::from_str::<LivePart>(&raw).map(|p| vec![p]).unwrap_or_default()
        } else {
            Vec::new()
        };

        for p in parts {
            let rm_cmd = format!(
                "Remove-Partition -DiskNumber {} -PartitionNumber {} -Confirm:$false",
                p.disk_number, p.partition_number
            );
            match cmd_no_window("powershell")
                .args(["-NoProfile", "-Command", &rm_cmd])
                .output()
            {
                Ok(r) if r.status.success() => {
                    removed_any = true;
                    logs.push(ActionLog {
                        step: format!("Rollback: delete {}", p.label),
                        success: true,
                        detail: format!(
                            "Removed {} (Disk {} Partition {}).",
                            p.label, p.disk_number, p.partition_number
                        ),
                    });
                }
                Ok(r) => logs.push(ActionLog {
                    step: format!("Rollback: delete {}", p.label),
                    success: false,
                    detail: String::from_utf8_lossy(&r.stderr).trim().to_string(),
                }),
                Err(e) => logs.push(ActionLog {
                    step: format!("Rollback: delete {}", p.label),
                    success: false,
                    detail: format!("{e}"),
                }),
            }
        }
    }

    if !removed_any {
        logs.push(ActionLog {
            step: "Rollback: check temporary partitions".to_string(),
            success: true,
            detail: "No LIVE_BOOT or LIVE_DATA partitions found to remove.".to_string(),
        });
    }

    let vol_letter = source_drive.trim_end_matches(':');
    let dp_script = format!("select volume {vol_letter}\nextend\n");
    let dp_path = std::env::temp_dir().join("distrosmith_rollback.txt");
    if fs::write(&dp_path, &dp_script).is_ok() {
        let dp_out = cmd_no_window("diskpart")
            .args(["/s", &dp_path.to_string_lossy()])
            .output();
        let _ = fs::remove_file(&dp_path);
        match dp_out {
            Ok(r) if r.status.success() => logs.push(ActionLog {
                step: format!("Rollback: extend {source_drive}"),
                success: true,
                detail: format!("Merged unallocated space back into {source_drive}."),
            }),
            Ok(r) => logs.push(ActionLog {
                step: format!("Rollback: extend {source_drive}"),
                success: false,
                detail: String::from_utf8_lossy(&r.stdout).trim().to_string(),
            }),
            Err(e) => logs.push(ActionLog {
                step: format!("Rollback: extend {source_drive}"),
                success: false,
                detail: format!("{e}"),
            }),
        }
    }
}

fn check_is_admin() -> bool {
    cmd_no_window("whoami")
        .arg("/groups")
        .output()
        .map(|o| {
            if !o.status.success() {
                return false;
            }
            let text = String::from_utf8_lossy(&o.stdout);
            text.contains("S-1-16-12288") || text.contains("S-1-16-16384")
        })
        .unwrap_or(false)
}

/// GPT types that only Linux uses. Anything else (Windows, Recovery, unknown) is
/// never offered for deletion.
const LINUX_GPT_TYPES: &[&str] = &[
    "0fc63daf-8483-4772-8e79-3d69d8477de4", // filesystem data
    "0657fd6d-a4ab-43c4-84e5-0933c84b4f4f", // swap
    "4f68bce3-e8cd-4db1-96e7-fbcaf984b709", // root (x86-64)
    "933ac7e1-2eb4-4f13-b844-0e14e2aef915", // home
    "bc13c2ff-59e6-4262-a352-b275fd6f7172", // extended boot
    "e6d6d379-f507-44c2-a23c-238f2a3df928", // LVM
    "ca7d7ccb-63ed-4c53-861c-1742536059cc", // LUKS
    "a19d880f-05fc-4d3b-a006-743f0f84911e", // RAID
];
const EFI_GPT_TYPE: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PsPartition {
    disk_number: u32,
    partition_number: u32,
    size: u64,
    letter: String,
    gpt_type: String,
    #[serde(rename = "Type")]
    part_type: String,
}

fn scan_partitions(warnings: &mut Vec<String>) -> Vec<DiskPartition> {
    // Must be Get-Partition: Remove-Partition uses the same numbers. Win32_DiskPartition
    // skips the hidden MSR partition, so its numbers point at the wrong partition.
    let script = "Get-Partition | ForEach-Object { [PSCustomObject]@{ DiskNumber=$_.DiskNumber; PartitionNumber=$_.PartitionNumber; Size=$_.Size; Letter=([string]$_.DriveLetter).Trim([char]0); GptType=[string]$_.GptType; Type=[string]$_.Type } } | ConvertTo-Json -Compress";
    let out = cmd_no_window("powershell")
        .args(["-NoProfile", "-Command", script])
        .output();

    let Ok(output) = out else {
        warnings.push("Failed to run Get-Partition.".to_string());
        return Vec::new();
    };
    if !output.status.success() {
        warnings.push(format!(
            "Get-Partition error: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
        return Vec::new();
    }

    match parse_partitions(&String::from_utf8_lossy(&output.stdout)) {
        Ok(parts) => parts,
        Err(e) => {
            warnings.push(format!("Could not read the partition list: {e}"));
            Vec::new()
        }
    }
}

fn parse_partitions(json: &str) -> Result<Vec<DiskPartition>, serde_json::Error> {
    let raw = json.trim();
    let parsed: Vec<PsPartition> = if raw.is_empty() {
        Vec::new()
    } else if raw.starts_with('[') {
        serde_json::from_str(raw)?
    } else {
        vec![serde_json::from_str(raw)?]
    };

    Ok(parsed
        .into_iter()
        .map(|p| {
            let letter = (!p.letter.is_empty()).then(|| format!("{}:", p.letter));
            to_partition(p.disk_number, p.partition_number, p.size, letter, &p.gpt_type, &p.part_type)
        })
        .collect())
}

/// The one place that decides whether a partition may be offered as Linux.
fn to_partition(
    disk_number: u32,
    partition_number: u32,
    size_bytes: u64,
    drive_letter: Option<String>,
    gpt_type: &str,
    partition_type: &str,
) -> DiskPartition {
    let gpt = gpt_type
        .trim_matches(|c| c == '{' || c == '}')
        .to_ascii_lowercase();
    DiskPartition {
        disk_number,
        partition_number,
        size_bytes,
        is_efi_system: gpt == EFI_GPT_TYPE,
        is_linux_candidate: drive_letter.is_none() && LINUX_GPT_TYPES.contains(&gpt.as_str()),
        drive_letter,
        partition_type: partition_type.to_string(),
        os_hint: None,
    }
}

/// The partition may only be deleted if it is still the same Linux partition the user picked.
fn is_safe_to_delete(current: &[DiskPartition], target: &crate::model::PartitionTarget) -> bool {
    current.iter().any(|p| {
        p.disk_number == target.disk_number
            && p.partition_number == target.partition_number
            && p.size_bytes == target.size_bytes
            && p.is_linux_candidate
            && !p.is_efi_system
            && p.drive_letter.is_none()
    })
}

/// Re-checks type, size and drive letter inside the same command that deletes.
fn remove_partition_command(target: &crate::model::PartitionTarget) -> String {
    let types = LINUX_GPT_TYPES
        .iter()
        .map(|t| format!("'{{{t}}}'"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "$ErrorActionPreference='Stop'; $p = Get-Partition -DiskNumber {} -PartitionNumber {}; if (@({types}) -notcontains $p.GptType -or $p.Size -ne {} -or ([string]$p.DriveLetter).Trim([char]0)) {{ throw 'Partition no longer matches the selected Linux partition.' }}; $p | Remove-Partition -Confirm:$false",
        target.disk_number, target.partition_number, target.size_bytes
    )
}

struct MountedEsp {
    letter: String,
    mounted_by_us: bool,
}

impl MountedEsp {
    fn acquire(warnings: &mut Vec<String>) -> Option<Self> {
        // Pick an unused drive letter from the end of the alphabet
        let candidate = ['Z', 'Y', 'X', 'W', 'V', 'S']
            .into_iter()
            .find(|c| !Path::new(&format!("{c}:\\")).exists());

        let Some(letter_char) = candidate else {
            warnings.push("No free drive letter available to mount the EFI System Partition.".into());
            return None;
        };

        let letter = format!("{letter_char}:");
        let out = cmd_no_window("mountvol").args([&letter, "/S"]).output();
        match out {
            Ok(o) if o.status.success() => Some(Self {
                letter,
                mounted_by_us: true,
            }),
            Ok(o) => {
                warnings.push(format!(
                    "mountvol {letter} /S failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ));
                None
            }
            Err(e) => {
                warnings.push(format!("Failed to execute mountvol: {e}"));
                None
            }
        }
    }

    fn efi_root(&self) -> PathBuf {
        PathBuf::from(format!("{}\\EFI", self.letter))
    }
}

impl Drop for MountedEsp {
    fn drop(&mut self) {
        if self.mounted_by_us {
            let _ = cmd_no_window("mountvol").args([&self.letter, "/D"]).output();
        }
    }
}

fn scan_efi_dir(efi_root: &Path, warnings: &mut Vec<String>) -> Vec<EfiEntry> {
    let mut entries = Vec::new();
    let Ok(read_dir) = fs::read_dir(efi_root) else {
        warnings.push(format!("Could not read EFI directory '{}'", efi_root.display()));
        return entries;
    };

    for item in read_dir.flatten() {
        let path = item.path();
        if !path.is_dir() {
            continue;
        }
        let folder_name = item.file_name().to_string_lossy().to_string();
        let (is_protected, protection_reason) = is_protected_efi_folder(&folder_name);
        let size_bytes = dir_size(&path);
        entries.push(EfiEntry {
            display_name: friendly_distro_name(&folder_name),
            folder_name,
            path: path.to_string_lossy().to_string(),
            size_bytes,
            is_protected,
            protection_reason,
        });
    }

    entries.sort_by(|a, b| a.is_protected.cmp(&b.is_protected).then(a.folder_name.cmp(&b.folder_name)));
    entries
}

fn scan_firmware_bcd(warnings: &mut Vec<String>) -> Vec<FirmwareBootEntry> {
    let out = cmd_no_window("bcdedit").args(["/enum", "firmware"]).output();
    let Ok(output) = out else {
        warnings.push("Failed to run bcdedit /enum firmware.".to_string());
        return Vec::new();
    };
    if !output.status.success() {
        warnings.push(format!(
            "bcdedit /enum firmware error: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&output.stdout);
    parse_bcdedit_firmware(&text)
}

fn parse_bcdedit_firmware(text: &str) -> Vec<FirmwareBootEntry> {
    let mut result = Vec::new();
    let mut current_id: Option<String> = None;
    let mut current_desc: Option<String> = None;
    let mut current_path: Option<String> = None;
    let mut current_device: Option<String> = None;
    let mut first_in_order: Option<String> = None;

    let flush = |id: &mut Option<String>,
                 desc: &mut Option<String>,
                 path: &mut Option<String>,
                 device: &mut Option<String>,
                 out: &mut Vec<FirmwareBootEntry>| {
        if let Some(ident) = id.take() {
            if ident.eq_ignore_ascii_case("{fwbootmgr}") {
                *desc = None;
                *path = None;
                *device = None;
                return;
            }
            let description = desc.take().unwrap_or_else(|| ident.clone());
            let is_protected = ident.eq_ignore_ascii_case("{bootmgr}")
                || description.to_ascii_lowercase().contains("windows boot manager");
            out.push(FirmwareBootEntry {
                identifier: ident,
                description,
                path: path.take(),
                device: device.take(),
                is_protected,
                is_default_order_first: false,
            });
        } else {
            *desc = None;
            *path = None;
            *device = None;
        }
    };

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("---") {
            if trimmed.starts_with("---") {
                flush(
                    &mut current_id,
                    &mut current_desc,
                    &mut current_path,
                    &mut current_device,
                    &mut result,
                );
            }
            continue;
        }

        if let Some((key, val)) = split_bcd_kv(trimmed) {
            match key {
                "identifier" => {
                    flush(
                        &mut current_id,
                        &mut current_desc,
                        &mut current_path,
                        &mut current_device,
                        &mut result,
                    );
                    current_id = Some(val.to_string());
                }
                "description" => current_desc = Some(val.to_string()),
                "path" => current_path = Some(val.to_string()),
                "device" => current_device = Some(val.to_string()),
                "displayorder" => {
                    if first_in_order.is_none() {
                        first_in_order = Some(val.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    flush(
        &mut current_id,
        &mut current_desc,
        &mut current_path,
        &mut current_device,
        &mut result,
    );

    if let Some(first) = first_in_order {
        for entry in &mut result {
            if entry.identifier.eq_ignore_ascii_case(&first) {
                entry.is_default_order_first = true;
            }
        }
    }

    result
}

fn split_bcd_kv(line: &str) -> Option<(&str, &str)> {
    let mut parts = line.splitn(2, char::is_whitespace);
    let key = parts.next()?.trim();
    let val = parts.next()?.trim();
    if key.is_empty() || val.is_empty() {
        None
    } else {
        Some((key, val))
    }
}

fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            let p = entry.path();
            if p.is_dir() {
                dir_size(&p)
            } else {
                entry.metadata().map(|m| m.len()).unwrap_or(0)
            }
        })
        .sum()
}

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &dst.join(entry.file_name()))?;
        } else {
            fs::copy(entry.path(), dst.join(entry.file_name()))?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PsVolume {
    drive_letter: Option<String>,
    file_system_label: Option<String>,
    size_remaining: Option<u64>,
    size: Option<u64>,
    max_shrink_bytes: Option<u64>,
}

fn scan_shrinkable_volumes(warnings: &mut Vec<String>) -> Vec<ShrinkableVolume> {
    let script = "Get-Volume | Where-Object { $_.DriveType -eq 'Fixed' -and $_.FileSystem -eq 'NTFS' -and $_.DriveLetter } | ForEach-Object { $dl = $_.DriveLetter.ToString(); $p = Get-Partition -DriveLetter $dl -ErrorAction SilentlyContinue; $s = if($p){ $p | Get-PartitionSupportedSize -ErrorAction SilentlyContinue } else { $null }; $maxShrink = if($p -and $s -and $p.Size -gt $s.SizeMin){ [uint64]($p.Size - $s.SizeMin) } else { [uint64]$_.SizeRemaining }; [PSCustomObject]@{ DriveLetter=$dl; FileSystemLabel=$_.FileSystemLabel; SizeRemaining=$_.SizeRemaining; Size=$_.Size; MaxShrinkBytes=$maxShrink } } | ConvertTo-Json -Compress";
    let Ok(output) = cmd_no_window("powershell")
        .args(["-NoProfile", "-Command", script])
        .output()
    else {
        warnings.push("Failed to query NTFS volumes.".to_string());
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }

    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() {
        return Vec::new();
    }

    let parsed: Vec<PsVolume> = if raw.starts_with('[') {
        serde_json::from_str(&raw).unwrap_or_default()
    } else if let Ok(single) = serde_json::from_str::<PsVolume>(&raw) {
        vec![single]
    } else {
        Vec::new()
    };

    parsed
        .into_iter()
        .filter_map(|v| {
            let dl = v.drive_letter?.trim().to_string();
            if dl.is_empty() {
                return None;
            }
            let free = v.size_remaining.unwrap_or(0);
            Some(ShrinkableVolume {
                drive_letter: format!("{dl}:"),
                label: v.file_system_label.unwrap_or_default(),
                free_bytes: free,
                total_bytes: v.size.unwrap_or(0),
                max_shrink_bytes: v.max_shrink_bytes.unwrap_or(free),
            })
        })
        .collect()
}

fn find_free_drive_letters(count: usize) -> Vec<char> {
    let mut found = Vec::new();
    for c in ['Z', 'Y', 'X', 'W', 'V', 'U', 'T', 'R', 'Q', 'P', 'O', 'N', 'M'] {
        if !Path::new(&format!("{c}:\\")).exists() {
            found.push(c);
            if found.len() == count {
                break;
            }
        }
    }
    found
}

struct MountedIso {
    iso_path: String,
    letter: String,
}

impl MountedIso {
    fn mount(iso_path: &str, logs: &mut Vec<ActionLog>) -> Option<Self> {
        let escaped = iso_path.replace('\'', "''");
        let script = format!(
            "$img = Mount-DiskImage -ImagePath '{escaped}' -PassThru; ($img | Get-Volume).DriveLetter"
        );
        let out = cmd_no_window("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output();
        match out {
            Ok(o) if o.status.success() => {
                let letter = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if letter.len() == 1 {
                    Some(Self {
                        iso_path: iso_path.to_string(),
                        letter,
                    })
                } else {
                    logs.push(ActionLog {
                        step: "Mount ISO".to_string(),
                        success: false,
                        detail: "Mounted ISO did not expose a drive letter.".to_string(),
                    });
                    None
                }
            }
            Ok(o) => {
                logs.push(ActionLog {
                    step: "Mount ISO".to_string(),
                    success: false,
                    detail: String::from_utf8_lossy(&o.stderr).trim().to_string(),
                });
                None
            }
            Err(e) => {
                logs.push(ActionLog {
                    step: "Mount ISO".to_string(),
                    success: false,
                    detail: format!("Failed to mount ISO: {e}"),
                });
                None
            }
        }
    }
}

impl Drop for MountedIso {
    fn drop(&mut self) {
        let escaped = self.iso_path.replace('\'', "''");
        let script = format!("Dismount-DiskImage -ImagePath '{escaped}' -ErrorAction SilentlyContinue");
        let _ = cmd_no_window("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PartitionTarget;

    // A typical dual-boot disk, including the hidden MSR partition (number 2) that
    // Win32_DiskPartition leaves out.
    const DISK: &str = r#"[
        {"DiskNumber":0,"PartitionNumber":1,"Size":268435456,"Letter":"","GptType":"{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}","Type":"System"},
        {"DiskNumber":0,"PartitionNumber":2,"Size":16777216,"Letter":"","GptType":"{e3c9e316-0b5c-4db8-817d-f92df00215ae}","Type":"Reserved"},
        {"DiskNumber":0,"PartitionNumber":3,"Size":483183820800,"Letter":"C","GptType":"{ebd0a0a2-b9e5-4433-87c0-68b6b72699c7}","Type":"Basic"},
        {"DiskNumber":0,"PartitionNumber":5,"Size":270200000000,"Letter":"E","GptType":"{ebd0a0a2-b9e5-4433-87c0-68b6b72699c7}","Type":"Basic"},
        {"DiskNumber":0,"PartitionNumber":6,"Size":2097152000,"Letter":"","GptType":"{de94bba4-06d1-4d40-a16a-bfd50179d6ac}","Type":"Recovery"},
        {"DiskNumber":0,"PartitionNumber":7,"Size":19338887168,"Letter":"","GptType":"{0FC63DAF-8483-4772-8E79-3D69D8477DE4}","Type":"Unknown"}
    ]"#;

    fn target(partition_number: u32, size_bytes: u64) -> PartitionTarget {
        PartitionTarget { disk_number: 0, partition_number, size_bytes }
    }

    #[test]
    fn only_the_linux_partition_is_offered() {
        let parts = parse_partitions(DISK).unwrap();
        let linux: Vec<_> = parts.iter().filter(|p| p.is_linux_candidate).map(|p| p.partition_number).collect();
        let efi: Vec<_> = parts.iter().filter(|p| p.is_efi_system).map(|p| p.partition_number).collect();
        assert_eq!(linux, [7]);
        assert_eq!(efi, [1]);
    }

    #[test]
    fn refuses_everything_except_the_exact_linux_partition() {
        let parts = parse_partitions(DISK).unwrap();
        for p in &parts {
            let allowed = is_safe_to_delete(&parts, &target(p.partition_number, p.size_bytes));
            assert_eq!(allowed, p.partition_number == 7, "partition {}", p.partition_number);
        }
        assert!(!is_safe_to_delete(&parts, &target(7, 1)), "size changed");
        assert!(!is_safe_to_delete(&parts, &target(5, 19338887168)), "number changed");
    }

    #[test]
    fn handles_one_partition_and_bad_output() {
        let one = r#"{"DiskNumber":1,"PartitionNumber":1,"Size":5,"Letter":"","GptType":"","Type":"Unknown"}"#;
        let parts = parse_partitions(one).unwrap();
        assert_eq!(parts.len(), 1);
        assert!(!parts[0].is_linux_candidate, "unknown types are never Linux");
        assert!(parse_partitions("").unwrap().is_empty());
        assert!(parse_partitions("not json").is_err());
    }

    #[test]
    fn live_scan_never_offers_a_windows_partition() {
        let mut warnings = Vec::new();
        for p in scan_partitions(&mut warnings) {
            println!("{} {} {:?} {} linux={} efi={}", p.disk_number, p.partition_number, p.drive_letter, p.partition_type, p.is_linux_candidate, p.is_efi_system);
            assert!(!(p.is_linux_candidate && (p.drive_letter.is_some() || p.partition_type == "Recovery")));
        }
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    /// The scan must agree with the PowerShell check that runs before a deletion.
    #[test]
    fn fast_scan_matches_powershell() {
        let key = |p: DiskPartition| {
            (
                (p.disk_number, p.partition_number, p.size_bytes, p.drive_letter),
                (p.is_efi_system, p.is_linux_candidate),
            )
        };
        let mut warnings = Vec::new();
        let mut fast: Vec<_> = disks::partitions().unwrap().into_iter().map(key).collect();
        let mut slow: Vec<_> = scan_partitions(&mut warnings).into_iter().map(key).collect();
        fast.sort();
        slow.sort();
        assert_eq!(fast, slow);

        let key = |v: ShrinkableVolume| (v.drive_letter, v.label, v.total_bytes);
        let mut fast: Vec<_> = disks::ntfs_volumes().into_iter().map(key).collect();
        let mut slow: Vec<_> = scan_shrinkable_volumes(&mut warnings).into_iter().map(key).collect();
        fast.sort();
        slow.sort();
        assert_eq!(fast, slow);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn delete_command_rechecks_before_removing() {
        let cmd = remove_partition_command(&target(7, 123));
        assert!(cmd.contains("-DiskNumber 0 -PartitionNumber 7;"));
        assert!(cmd.contains("$p.Size -ne 123"));
        assert!(cmd.contains("'{0fc63daf-8483-4772-8e79-3d69d8477de4}'"));
        assert!(cmd.find("throw").unwrap() < cmd.find("Remove-Partition").unwrap());
    }
}
