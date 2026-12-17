use std::fs;
use std::path::Path;
use std::process::Command;

use super::{simulate_install_prep, simulate_plan, simulate_rollback_install_prep, SystemBackend};
use crate::model::{
    friendly_distro_name, is_protected_efi_folder, ActionLog, BootMode, EfiEntry,
    FirmwareBootEntry, InstallPrepPlan, RemovalPlan, ScanReport,
};

pub struct LinuxBackend;

impl SystemBackend for LinuxBackend {
    fn scan(&self) -> ScanReport {
        let is_admin = unsafe_is_root();
        let efi_sys_exists = Path::new("/sys/firmware/efi").exists();
        let boot_mode = if efi_sys_exists {
            BootMode::Uefi
        } else {
            BootMode::LegacyBios
        };

        let mut warnings = Vec::new();
        if !is_admin {
            warnings.push(
                "Not running as root (sudo). Some EFI/NVRAM operations require root privileges."
                    .to_string(),
            );
        }

        let efi_root = Path::new("/boot/efi/EFI");
        let mut efi_entries = Vec::new();
        let efi_mount_point = if efi_root.exists() {
            if let Ok(rd) = fs::read_dir(efi_root) {
                for item in rd.flatten() {
                    let p = item.path();
                    if p.is_dir() {
                        let name = item.file_name().to_string_lossy().to_string();
                        let (is_protected, protection_reason) = is_protected_efi_folder(&name);
                        efi_entries.push(EfiEntry {
                            display_name: friendly_distro_name(&name),
                            folder_name: name,
                            path: p.to_string_lossy().to_string(),
                            size_bytes: 0,
                            is_protected,
                            protection_reason,
                        });
                    }
                }
            }
            Some(efi_root.to_string_lossy().to_string())
        } else {
            None
        };

        let firmware_entries = scan_efibootmgr(&mut warnings);

        ScanReport {
            os_name: "Linux".to_string(),
            is_admin,
            boot_mode,
            efi_mount_point,
            efi_entries,
            firmware_entries,
            partitions: Vec::new(),
            shrinkable_volumes: Vec::new(),
            warnings,
            is_demo: false,
        }
    }

    fn execute_plan(&self, plan: &RemovalPlan, dry_run: bool) -> Vec<ActionLog> {
        if dry_run {
            return simulate_plan(plan);
        }
        vec![ActionLog {
            step: "Linux live execution".to_string(),
            success: false,
            detail: "Linux execution backend is planned for Phase 2 (use Dry Run to preview)."
                .to_string(),
        }]
    }

    fn execute_install_prep(&self, plan: &InstallPrepPlan, dry_run: bool) -> Vec<ActionLog> {
        if dry_run {
            return simulate_install_prep(plan);
        }
        vec![ActionLog {
            step: "Linux install prep".to_string(),
            success: false,
            detail: "Install Prep is a Windows-to-Linux helper (use Dry Run to preview)."
                .to_string(),
        }]
    }

    fn rollback_install_prep(&self, source_drive: &str, dry_run: bool) -> Vec<ActionLog> {
        if dry_run {
            return simulate_rollback_install_prep(source_drive);
        }
        vec![ActionLog {
            step: "Linux install prep rollback".to_string(),
            success: false,
            detail: "Rollback is a Windows-to-Linux helper (use Dry Run to preview).".to_string(),
        }]
    }
}

fn unsafe_is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}

fn scan_efibootmgr(warnings: &mut Vec<String>) -> Vec<FirmwareBootEntry> {
    let Ok(out) = Command::new("efibootmgr").output() else {
        warnings.push("efibootmgr not found on PATH.".to_string());
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut entries = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Boot") {
            if rest.len() >= 5 && rest.as_bytes()[4] == b'*' {
                let id = rest[..4].to_string();
                let desc = rest[5..].trim().to_string();
                let is_protected = desc.to_ascii_lowercase().contains("windows");
                entries.push(FirmwareBootEntry {
                    identifier: format!("Boot{id}"),
                    description: desc,
                    path: None,
                    device: None,
                    is_protected,
                    is_default_order_first: false,
                });
            }
        }
    }
    entries
}
