use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BootMode {
    Uefi,
    LegacyBios,
    Unknown,
}

impl std::fmt::Display for BootMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BootMode::Uefi => write!(f, "UEFI"),
            BootMode::LegacyBios => write!(f, "Legacy BIOS / MBR"),
            BootMode::Unknown => write!(f, "Unknown"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EfiEntry {
    pub folder_name: String,
    pub display_name: String,
    pub path: String,
    pub size_bytes: u64,
    pub is_protected: bool,
    pub protection_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirmwareBootEntry {
    pub identifier: String,
    pub description: String,
    pub path: Option<String>,
    pub device: Option<String>,
    pub is_protected: bool,
    pub is_default_order_first: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskPartition {
    pub disk_number: u32,
    pub partition_number: u32,
    pub size_bytes: u64,
    pub drive_letter: Option<String>,
    pub partition_type: String,
    pub is_efi_system: bool,
    pub is_linux_candidate: bool,
    pub os_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShrinkableVolume {
    pub drive_letter: String,
    pub label: String,
    pub free_bytes: u64,
    pub total_bytes: u64,
    pub max_shrink_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct InstallPrepPlan {
    pub iso_path: String,
    pub source_drive: String,
    pub boot_part_mb: u64,
    pub data_part_mb: u64,
    pub copy_full_iso_to_data: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanReport {
    pub os_name: String,
    pub is_admin: bool,
    pub boot_mode: BootMode,
    pub efi_mount_point: Option<String>,
    pub efi_entries: Vec<EfiEntry>,
    pub firmware_entries: Vec<FirmwareBootEntry>,
    pub partitions: Vec<DiskPartition>,
    pub shrinkable_volumes: Vec<ShrinkableVolume>,
    pub warnings: Vec<String>,
    pub is_demo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PartitionTarget {
    pub disk_number: u32,
    pub partition_number: u32,
    pub size_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct RemovalPlan {
    pub target_efi_folder: String,
    pub target_efi_path: String,
    pub matching_firmware_ids: Vec<String>,
    pub partitions_to_delete: Vec<PartitionTarget>,
    pub restore_windows_boot_first: bool,
    pub backup_dir: String,
}

#[derive(Debug, Clone)]
pub struct ActionLog {
    pub step: String,
    pub success: bool,
    pub detail: String,
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// EFI folders created by PC makers and firmware vendors (BIOS updates, recovery,
/// diagnostics). They are not Linux bootloaders, so they must never be removed.
const VENDOR_EFI_FOLDERS: &[&str] = &[
    "acer", "ami", "asus", "dell", "framework", "fujitsu", "gigabyte", "hp", "huawei", "insyde",
    "intel", "lenovo", "lg", "msi", "oem", "phoenix", "razer", "samsung", "sony", "toshiba",
];

pub fn is_protected_efi_folder(name: &str) -> (bool, Option<String>) {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "microsoft" => (
            true,
            Some("Windows Boot Manager — required to boot Windows".to_string()),
        ),
        "boot" => (
            true,
            Some("UEFI fallback bootloader — required by firmware".to_string()),
        ),
        "apple" => (true, Some("System firmware folder".to_string())),
        vendor if VENDOR_EFI_FOLDERS.contains(&vendor) => (
            true,
            Some("PC maker or firmware folder — not a Linux bootloader".to_string()),
        ),
        _ => (false, None),
    }
}

pub fn friendly_distro_name(folder: &str) -> String {
    match folder.to_ascii_lowercase().as_str() {
        "ubuntu" => "Ubuntu / Ubuntu-based (GRUB)".to_string(),
        "debian" => "Debian (GRUB)".to_string(),
        "fedora" => "Fedora (GRUB / shim)".to_string(),
        "arch" => "Arch Linux".to_string(),
        "manjaro" => "Manjaro Linux".to_string(),
        "opensuse" | "opensuse-secureboot" => "openSUSE".to_string(),
        "kali" => "Kali Linux".to_string(),
        "pop" | "systemd" => "Pop!_OS / systemd-boot".to_string(),
        "refind" => "rEFInd Boot Manager".to_string(),
        "microsoft" => "Windows Boot Manager".to_string(),
        "boot" => "UEFI Default Fallback".to_string(),
        other => format!("Bootloader ({other})"),
    }
}

/// False for folders DistroSmith can't name, which may not belong to Linux at all.
pub fn is_known_distro_folder(folder: &str) -> bool {
    !is_protected_efi_folder(folder).0 && !friendly_distro_name(folder).starts_with("Bootloader (")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_windows_and_vendor_folders_in_any_case() {
        for name in ["Microsoft", "Boot", "APPLE", "Insyde", "insyde", "Lenovo", "HP", "Dell", "OEM"] {
            let (protected, reason) = is_protected_efi_folder(name);
            assert!(protected, "{name} should be locked");
            assert!(reason.is_some(), "{name} should explain why it is locked");
        }
    }

    #[test]
    fn linux_folders_stay_removable() {
        for name in ["ubuntu", "debian", "fedora", "arch", "manjaro", "opensuse", "kali", "pop", "systemd", "refind"] {
            assert!(!is_protected_efi_folder(name).0, "{name} should be removable");
            assert!(is_known_distro_folder(name), "{name} should be recognised");
        }
    }
}
