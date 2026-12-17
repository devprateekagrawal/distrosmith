use crate::model::{
    ActionLog, BootMode, DiskPartition, EfiEntry, FirmwareBootEntry, InstallPrepPlan, RemovalPlan,
    ScanReport, ShrinkableVolume,
};

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
mod linux;

pub trait SystemBackend {
    fn scan(&self) -> ScanReport;
    /// How far each drive can shrink. Slow, so it is only asked for when installing.
    fn shrink_limits(&self) -> Vec<(String, u64)> {
        Vec::new()
    }
    fn execute_plan(&self, plan: &RemovalPlan, dry_run: bool) -> Vec<ActionLog>;
    fn execute_install_prep(&self, plan: &InstallPrepPlan, dry_run: bool) -> Vec<ActionLog>;
    fn rollback_install_prep(&self, source_drive: &str, dry_run: bool) -> Vec<ActionLog>;
}

pub fn get_backend() -> Box<dyn SystemBackend> {
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsBackend)
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxBackend)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Box::new(UnsupportedBackend)
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
struct UnsupportedBackend;

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
impl SystemBackend for UnsupportedBackend {
    fn scan(&self) -> ScanReport {
        ScanReport {
            os_name: std::env::consts::OS.to_string(),
            is_admin: false,
            boot_mode: BootMode::Unknown,
            efi_mount_point: None,
            efi_entries: Vec::new(),
            firmware_entries: Vec::new(),
            partitions: Vec::new(),
            shrinkable_volumes: Vec::new(),
            warnings: vec!["Unsupported OS for live scanning. Enable Demo Mode to preview.".into()],
            is_demo: false,
        }
    }

    fn execute_plan(&self, plan: &RemovalPlan, _dry_run: bool) -> Vec<ActionLog> {
        simulate_plan(plan)
    }

    fn execute_install_prep(&self, plan: &InstallPrepPlan, _dry_run: bool) -> Vec<ActionLog> {
        simulate_install_prep(plan)
    }

    fn rollback_install_prep(&self, source_drive: &str, _dry_run: bool) -> Vec<ActionLog> {
        simulate_rollback_install_prep(source_drive)
    }
}

pub fn demo_scan_report() -> ScanReport {
    ScanReport {
        os_name: format!("{} (Demo Mode)", std::env::consts::OS),
        is_admin: true,
        boot_mode: BootMode::Uefi,
        efi_mount_point: Some("S:\\EFI".to_string()),
        efi_entries: vec![
            EfiEntry {
                folder_name: "Microsoft".to_string(),
                display_name: "Windows Boot Manager".to_string(),
                path: "S:\\EFI\\Microsoft".to_string(),
                size_bytes: 28_450_120,
                is_protected: true,
                protection_reason: Some(
                    "Windows Boot Manager — required to boot Windows".to_string(),
                ),
            },
            EfiEntry {
                folder_name: "Boot".to_string(),
                display_name: "UEFI Default Fallback".to_string(),
                path: "S:\\EFI\\Boot".to_string(),
                size_bytes: 1_940_210,
                is_protected: true,
                protection_reason: Some(
                    "UEFI fallback bootloader — required by firmware".to_string(),
                ),
            },
            EfiEntry {
                folder_name: "ubuntu".to_string(),
                display_name: "Ubuntu / Ubuntu-based (GRUB)".to_string(),
                path: "S:\\EFI\\ubuntu".to_string(),
                size_bytes: 4_820_992,
                is_protected: false,
                protection_reason: None,
            },
        ],
        firmware_entries: vec![
            FirmwareBootEntry {
                identifier: "{fwbootmgr}".to_string(),
                description: "Windows Boot Manager".to_string(),
                path: Some("\\EFI\\Microsoft\\Boot\\bootmgfw.efi".to_string()),
                device: Some("partition=\\Device\\HarddiskVolume1".to_string()),
                is_protected: true,
                is_default_order_first: false,
            },
            FirmwareBootEntry {
                identifier: "{a1b2c3d4-1111-2222-3333-444455556666}".to_string(),
                description: "ubuntu".to_string(),
                path: Some("\\EFI\\ubuntu\\shimx64.efi".to_string()),
                device: Some("partition=\\Device\\HarddiskVolume1".to_string()),
                is_protected: false,
                is_default_order_first: true,
            },
        ],
        partitions: vec![
            DiskPartition {
                disk_number: 0,
                partition_number: 1,
                size_bytes: 104_857_600,
                drive_letter: None,
                partition_type: "EFI System".to_string(),
                is_efi_system: true,
                is_linux_candidate: false,
                os_hint: None,
            },
            DiskPartition {
                disk_number: 0,
                partition_number: 2,
                size_bytes: 256_000_000_000,
                drive_letter: Some("C:".to_string()),
                partition_type: "Basic (NTFS)".to_string(),
                is_efi_system: false,
                is_linux_candidate: false,
                os_hint: Some("Windows".to_string()),
            },
            DiskPartition {
                disk_number: 0,
                partition_number: 3,
                size_bytes: 64_424_509_440,
                drive_letter: None,
                partition_type: "Linux filesystem (ext4)".to_string(),
                is_efi_system: false,
                is_linux_candidate: true,
                os_hint: Some("ubuntu".to_string()),
            },
        ],
        shrinkable_volumes: vec![
            ShrinkableVolume {
                drive_letter: "D:".to_string(),
                label: "Data".to_string(),
                free_bytes: 60_000_000_000,
                total_bytes: 220_000_000_000,
                max_shrink_bytes: 55_000_000_000,
            },
            ShrinkableVolume {
                drive_letter: "C:".to_string(),
                label: "Windows".to_string(),
                free_bytes: 137_000_000_000,
                total_bytes: 450_000_000_000,
                max_shrink_bytes: 110_000_000_000,
            },
        ],
        warnings: vec![
            "Demo Mode active: showing simulated dual-boot Ubuntu + Windows 11 state."
                .to_string(),
        ],
        is_demo: true,
    }
}

pub fn simulate_plan(plan: &RemovalPlan) -> Vec<ActionLog> {
    let mut logs = vec![
        ActionLog {
            step: "Backup EFI folder & BCD".to_string(),
            success: true,
            detail: format!(
                "[DRY RUN] Would copy '{}' and export BCD to '{}'",
                plan.target_efi_path, plan.backup_dir
            ),
        },
        ActionLog {
            step: "Remove EFI bootloader folder".to_string(),
            success: true,
            detail: format!("[DRY RUN] Would delete '{}'", plan.target_efi_path),
        },
    ];

    if plan.matching_firmware_ids.is_empty() {
        logs.push(ActionLog {
            step: "Clean UEFI NVRAM entries".to_string(),
            success: true,
            detail: "[DRY RUN] No matching NVRAM entries selected.".to_string(),
        });
    } else {
        for id in &plan.matching_firmware_ids {
            logs.push(ActionLog {
                step: format!("Delete NVRAM entry {id}"),
                success: true,
                detail: format!("[DRY RUN] Would run: bcdedit /delete {id}"),
            });
        }
    }

    if plan.restore_windows_boot_first {
        logs.push(ActionLog {
            step: "Restore Windows Boot Manager priority".to_string(),
            success: true,
            detail: "[DRY RUN] Would set {bootmgr} first in {fwbootmgr} displayorder".to_string(),
        });
    }

    if plan.partitions_to_delete.is_empty() {
        logs.push(ActionLog {
            step: "Linux partition cleanup".to_string(),
            success: true,
            detail: "[DRY RUN] No partitions selected for deletion.".to_string(),
        });
    } else {
        for p in &plan.partitions_to_delete {
            logs.push(ActionLog {
                step: format!("Delete Disk {} Partition {}", p.disk_number, p.partition_number),
                success: true,
                detail: format!(
                    "[DRY RUN] Would run: Remove-Partition -DiskNumber {} -PartitionNumber {} -Confirm:$false (frees {})",
                    p.disk_number,
                    p.partition_number,
                    crate::model::format_bytes(p.size_bytes)
                ),
            });
        }
    }

    logs
}

pub fn relaunch_elevated() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("Failed to locate executable: {e}"))?;

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let escaped = exe.to_string_lossy().replace('\'', "''");
        let cmd = format!("Start-Process -FilePath '{escaped}' -Verb RunAs");
        let out = std::process::Command::new("powershell")
            .creation_flags(0x0800_0000)
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &cmd])
            .output()
            .map_err(|e| format!("Failed to launch UAC prompt: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err("Elevation was cancelled or failed.".to_string())
        }
    }

    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("pkexec")
            .arg(&exe)
            .spawn()
            .map_err(|e| format!("Failed to run pkexec: {e}"))?;
        Ok(())
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = exe;
        Err("Elevation relaunch is not supported on this OS.".to_string())
    }
}

pub fn simulate_install_prep(plan: &InstallPrepPlan) -> Vec<ActionLog> {
    let total_mb = plan.boot_part_mb + plan.data_part_mb;
    let mut logs = vec![
        ActionLog {
            step: "Validate ISO & target volume".to_string(),
            success: true,
            detail: format!(
                "[DRY RUN] Would mount '{}' and shrink {} by {} MB",
                plan.iso_path, plan.source_drive, total_mb
            ),
        },
        ActionLog {
            step: "Create LIVE_BOOT (FAT32)".to_string(),
            success: true,
            detail: format!(
                "[DRY RUN] Would create {} MB FAT32 partition and copy /EFI, /boot, /.disk, and /casper/* (except *.squashfs)",
                plan.boot_part_mb
            ),
        },
        ActionLog {
            step: "Create LIVE_DATA (NTFS)".to_string(),
            success: true,
            detail: format!(
                "[DRY RUN] Would create {} MB NTFS partition and copy all ISO contents (casper, .disk, dists, pool, etc.) except /EFI and /boot",
                plan.data_part_mb
            ),
        },
    ];

    if plan.copy_full_iso_to_data {
        logs.push(ActionLog {
            step: "Copy full ISO + bind-mount script".to_string(),
            success: true,
            detail: "[DRY RUN] Would copy .iso to LIVE_DATA and generate mount_cdrom.sh helper".to_string(),
        });
    }

    logs.push(ActionLog {
        step: "Dismount ISO".to_string(),
        success: true,
        detail: "[DRY RUN] Would cleanly dismount the ISO image".to_string(),
    });

    logs
}

pub fn simulate_rollback_install_prep(source_drive: &str) -> Vec<ActionLog> {
    vec![
        ActionLog {
            step: "Find LIVE_BOOT & LIVE_DATA".to_string(),
            success: true,
            detail: "[DRY RUN] Would locate partitions labeled LIVE_BOOT and LIVE_DATA".to_string(),
        },
        ActionLog {
            step: "Delete temporary live partitions".to_string(),
            success: true,
            detail: "[DRY RUN] Would remove LIVE_BOOT and LIVE_DATA partitions".to_string(),
        },
        ActionLog {
            step: format!("Extend {source_drive}"),
            success: true,
            detail: format!("[DRY RUN] Would run diskpart: select volume {} -> extend", source_drive.trim_end_matches(':')),
        },
    ]
}
