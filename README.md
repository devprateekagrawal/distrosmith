<p align="center">
  <img src="assets/icon.png" width="128" alt="DistroSmith icon">
</p>

<h1 align="center">DistroSmith</h1>

<p align="center">
  <b>Try or install Linux without a USB stick, and remove it properly when you're done.</b><br>
  A free, open-source Windows app for dual-booting.
</p>

---

DistroSmith helps at both ends of dual-booting:

| | What it does |
|---|---|
| **1. Install without a USB** | Shrinks a Windows drive a little and turns that space into a bootable Linux live system, made from the `.iso` you downloaded. |
| **2. Uninstall cleanly** | Removes the Linux partition **and** the boot files and boot menu entries it leaves behind, then puts Windows first again. |

## Download

Get `distrosmith.exe` from the [latest release](https://github.com/devprateekagrawal/distrosmith/releases/latest). There is nothing to install.

The app isn't code-signed, so Windows SmartScreen may warn you the first time. You can compare the file with the SHA-256 checksum on the release page, or [build it yourself](#build-from-source).

> **Back up your important files first.** DistroSmith changes partitions and boot settings, and any tool that does this carries some risk. If your drive uses BitLocker or device encryption, save your recovery key too.

## 1. Install Linux without a USB stick

Normally you need a USB stick to start a Linux installer. DistroSmith uses a small part of your hard drive or SSD instead.

It shrinks the drive you choose and creates two temporary partitions:

- **`LIVE_BOOT`** (FAT32): the files your PC needs to start Linux
- **`LIVE_DATA`** (NTFS): the rest of the live system, including files too big for FAT32's 4 GB limit

The ISO's own signed boot files are copied unchanged, so Secure Boot can stay on if your distro supports it.

### How to use it

1. Run DistroSmith as administrator and choose **Try or install it**.
2. Choose your Linux `.iso`, then the Windows drive to shrink.
3. Check the list of exactly what will happen.
4. Type `INSTALL` and select **Create live system**.
5. Restart and open your PC's boot menu (often F12, F11, F9 or Esc), then choose the new Linux boot option.
6. Try Linux, or install it.

**Good to know**

- The live partitions are only for starting Linux. **The installed system needs its own free space**, so shrink a drive further in Windows Disk Management first.
- In the installer, use manual partitioning or "install alongside Windows". **Don't choose "Erase disk"**: it deletes Windows.
- Some PCs don't show internal partitions in their boot menu. If yours doesn't, look for a "boot from file" option in the BIOS.
- When you're finished, choose **Give live system space back** on the first screen. It deletes the temporary partitions and adds **all** unallocated space directly after the drive back to it, including any you set aside there for Linux. If copying fails partway, this happens automatically.

### Which distros work?

It is designed for Ubuntu-style ISOs, which keep their live system in a `casper` folder: Ubuntu, Kubuntu and similar. **Kubuntu has been tested from start to finish, with Secure Boot on.** Other distros are untested and may not boot.

### After Linux is installed

Some Linux apps download as a `.tar.gz` file with no installer. Our companion app, **[Install on Linux](https://github.com/devprateekagrawal/install-on-linux)**, installs them for you and adds Start Menu and desktop icons. It can also turn them into `.deb` packages. It's made for Kubuntu, where you can right-click the file to install it.

## 2. Uninstall Linux cleanly

Many people remove Linux by just deleting its partition. That frees the space, but leaves the rest behind:

| What Linux leaves behind | What can go wrong |
|---|---|
| Its folder on the EFI partition, such as `EFI\ubuntu` | Old boot files stay on your disk |
| Its entry in the PC's boot menu | A dead "ubuntu" option stays in the BIOS |
| Its place at the top of the boot order | The PC can stop at a `grub>` or `grub rescue>` prompt instead of starting Windows |

**DistroSmith handles all of it in one go:**

1. Backs up your Windows boot settings and the Linux boot folder
2. Deletes the Linux boot folder
3. Deletes the Linux boot menu entry
4. Puts Windows Boot Manager first
5. Deletes the Linux partition, if you choose to erase it

### How to use it

1. Run DistroSmith as administrator and choose **Remove it**.
2. Choose your Linux system. Kubuntu and other Ubuntu-based systems usually appear as **Ubuntu**. The matching boot menu entry is selected for you.
3. Choose whether to erase the Linux partition too. **Check its size carefully, because everything on it will be erased.**
4. Check the list of exactly what will happen.
5. Type the folder name it shows, such as `ubuntu`, and select **Remove Linux**.

Afterwards the space is unallocated. If it sits directly after a Windows drive, you can add it with **Extend Volume** in Disk Management.

Already deleted the partition yourself? You can still use DistroSmith to clear the leftover boot files and entry.

## Safety

- **You always see the full plan first**, and what you see is what runs.
- **Nothing changes until you type a confirmation.**
- **Backups come first**, saved in `%USERPROFILE%\DistroSmithBackups\`. They cover boot files and settings, **not** the files on your Linux partition.
- **Important folders are locked:** Windows, the UEFI fallback, and common PC maker folders such as Lenovo, HP, Dell and Insyde.
- **Only known Linux partition types can be deleted.** Type, size and number are checked again at the moment of deletion, so Windows, Recovery and EFI partitions are refused.
- **Demo Mode** lets you explore the app with made-up data.

## Requirements

- Windows 10 or 11, 64-bit, on a UEFI PC
- Administrator rights for real changes
- An NTFS drive with enough free space to shrink, for install prep

The app also compiles for Linux, but that version can't make changes yet.

## Build from source

Install [Rust](https://rustup.rs/), then run:

```powershell
cargo build --release
.\target\release\distrosmith.exe
```

You also need either the Visual Studio C++ Build Tools, or the GNU toolchain with MinGW-w64:

```powershell
rustup default stable-x86_64-pc-windows-gnu
winget install -e --id BrechtSanders.WinLibs.POSIX.UCRT
```

Run the tests with `cargo test`.

<details>
<summary>How the code is organised</summary>

```text
src/
├── main.rs          # Starts the app window
├── app/
│   ├── mod.rs       # Wizard steps, the plan to run and background tasks
│   ├── screens.rs   # What each screen shows (egui/eframe)
│   ├── theme.rs     # Colours, fonts and buttons
│   └── tests.rs     # Clicks through every flow in Demo Mode
├── model.rs         # Shared types and the locked-folder rules
└── backend/
    ├── mod.rs       # Demo Mode, previews and administrator relaunch
    ├── windows.rs   # Real changes: diskpart, mountvol, bcdedit, PowerShell
    ├── windows/
    │   └── disks.rs # Fast, read-only disk scan through the Windows API
    └── linux.rs     # Early Linux support (scanning only)
```

</details>

## Contributing

Bug reports and pull requests are welcome. Reports of which distros and PCs work are especially useful.

## License

[MIT](LICENSE). Provided as is, without warranty.
