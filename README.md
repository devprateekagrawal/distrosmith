# DistroSmith

**DistroSmith** is an open-source, Rust-powered desktop utility for dual-booting and cleanly managing Linux distributions alongside Windows—without needing a USB stick and **without disabling Secure Boot** (as long as your distro's `.iso` supports Secure Boot).

> **Tested & Verified:** Tested end-to-end with **Kubuntu** (split-ISO no-USB boot and installation with Secure Boot enabled).

It solves two common dual-boot problems:
1. **No-USB Split-ISO Install Prep:** Safely shrinks an NTFS Windows drive to create a **FAT32 `LIVE_BOOT`** + **NTFS `LIVE_DATA`** split setup from an official Linux `.iso` (solving FAT32's 4 GB file-size limit while keeping Microsoft-signed `shimx64.efi` intact so Secure Boot can stay **ON** for any Secure Boot–compatible distro).
2. **Clean Distro Uninstaller:** Removes leftover `\EFI\<distro>\` folders, cleans stale UEFI NVRAM firmware boot entries, restores `Windows Boot Manager` (`{bootmgr}`) priority, and optionally deletes unmounted Linux partitions—after backing up your BCD and EFI files first.

---

## Features

- **Install Prep (No USB • Secure Boot Compatible)**
  - Native `.iso` file picker (`rfd`) with automatic `LIVE_DATA` size calculation (`2× ISO size + 512 MB` when copying the full `.iso` for offline `/cdrom` bind-mounting, or `ISO size + 1,024 MB` otherwise).
  - Displays each NTFS drive's exact **Max shrinkable** space (`Get-PartitionSupportedSize`) before running `diskpart`.
  - **`LIVE_BOOT` (FAT32):** Copies `/EFI`, `/boot`, `/.disk`, and `/casper/*` (excluding `*.squashfs`), then hides the `LIVE_BOOT` drive letter from File Explorer.
  - **`LIVE_DATA` (NTFS):** Copies all ISO root contents (`casper`, `.disk`, `dists`, `pool`, `preseed`, `md5sum.txt`, etc.) except `/EFI` and `/boot`, plus an optional full `.iso` copy and `mount_cdrom.sh` helper.
  - **Automatic & Manual Rollback:** If any copy step fails after creating `LIVE_BOOT` / `LIVE_DATA`, DistroSmith automatically deletes both temporary partitions and extends your source drive back. A manual **Rollback LIVE_BOOT/DATA & Extend** button is also available anytime.
- **Clean UEFI & Partition Uninstaller**
  - Scans the EFI System Partition (`mountvol`) and UEFI NVRAM (`bcdedit /enum firmware`) in the background so the UI never freezes.
  - Hard-locks protected system folders (`Microsoft`, `Boot`, `Apple`) and `{bootmgr}` so Windows cannot be broken.
  - Filters **Disk Partitions** to hide Windows-only drives (`C:`, Recovery, MSR) and show only the **Shared Boot (EFI)** partition and target OS Linux partition(s).
  - Creates automatic backups of Windows BCD (`bcdedit /export`) and the target `\EFI\<distro>\` folder in `%USERPROFILE%\DistroSmithBackups\` before live deletion.
- **Built-in Safety Controls**
  - **Dry Run (Safe)** enabled by default—previews every action without modifying disks, EFI, or NVRAM.
  - **Demo Mode** to test the full workflow on simulated data.
  - **Typed confirmation** (`INSTALL` or the target distro folder name) required for all live writes.
  - One-click **Relaunch** button to elevate via Windows UAC when opened as a standard user.

---

## Architecture & How It Works

```text
src/
├── main.rs              # Window entry point (windows_subsystem = "windows")
├── model.rs             # Shared data types, protected-folder rules, plan structs
├── app.rs               # Modern dark egui/eframe UI + background worker threads
└── backend/
    ├── mod.rs           # SystemBackend trait, Demo Mode, Dry-Run simulator, UAC relaunch
    ├── windows.rs       # Windows implementation (WMI/CIM, diskpart, mountvol, bcdedit, Mount-DiskImage)
    └── linux.rs         # Linux implementation foundation (/boot/efi/EFI, efibootmgr)
```

### Under the Hood (Windows)
1. **Privilege & Firmware Detection:** Checks Windows integrity level SIDs (`S-1-16-12288` / `S-1-16-16384`) via `whoami /groups` and detects UEFI vs. Legacy BIOS via `PEFirmwareType` / `Confirm-SecureBootUEFI`.
2. **Fast Disk & Volume Inspection:** Queries `Win32_DiskPartition` via `Get-CimInstance` and NTFS shrink limits via `Get-PartitionSupportedSize` on a background thread (`CREATE_NO_WINDOW` on all child processes).
3. **EFI & NVRAM Inspection:** Temporarily mounts the EFI System Partition to an unused drive letter (`mountvol <letter> /S`) via an RAII `MountedEsp` guard (always unmounts on drop) and parses `bcdedit /enum firmware`.
4. **Split-ISO Preparation:** Mounts the `.iso` via `Mount-DiskImage` (auto-dismounted via RAII `MountedIso` guard), shrinks the chosen NTFS volume via `diskpart`, formats `LIVE_BOOT` (FAT32) and `LIVE_DATA` (NTFS), and copies files cleanly.

---

## Building from Source

### Windows (GNU Toolchain + MinGW-w64)
1. Install [Rust](https://rustup.rs/) and the GNU toolchain:
   ```powershell
   rustup toolchain install stable-x86_64-pc-windows-gnu
   rustup default stable-x86_64-pc-windows-gnu
   ```
2. Install MinGW-w64 (provides `dlltool.exe`, `as.exe`, `gcc.exe`):
   ```powershell
   winget install -e --id BrechtSanders.WinLibs.POSIX.UCRT
   ```
3. Build and run:
   ```powershell
   cargo build --release
   .\target\release\distrosmith.exe
   ```

*(Alternatively, with Visual Studio C++ Build Tools installed, `stable-x86_64-pc-windows-msvc` builds with `cargo build --release`.)*

### Linux (Phase 2 Backend)
```bash
cargo build --release
```
*(Requires standard X11/Wayland development libraries for `eframe`.)*

---

## Disclaimer
Modifying disk partitions, EFI bootloaders, and UEFI NVRAM entries carries inherent risk. Always keep **Dry Run (Safe)** enabled to review planned operations first, verify backups in `%USERPROFILE%\DistroSmithBackups\`, and ensure important data is backed up before shrinking or deleting partitions.

## License
Licensed under the [MIT License](LICENSE).
