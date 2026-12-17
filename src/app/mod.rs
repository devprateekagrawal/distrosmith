//! Wizard state and the logic behind it. The screens themselves are in `screens.rs`.

mod screens;
#[cfg(test)]
mod tests;
mod theme;

use std::collections::BTreeSet;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui;

use crate::backend::{
    demo_scan_report, get_backend, simulate_install_prep, simulate_plan,
    simulate_rollback_install_prep,
};
use crate::model::{
    format_bytes, ActionLog, BootMode, DiskPartition, EfiEntry, InstallPrepPlan, PartitionTarget,
    RemovalPlan, ScanReport, ShrinkableVolume,
};

const DEMO_ISO: &str = "C:\\Users\\you\\Downloads\\kubuntu-24.04-desktop-amd64.iso";
/// The live system's own data partition. It must never be offered as a drive to shrink.
const LIVE_DATA_LABEL: &str = "LIVE_DATA";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Install,
    Remove,
    /// Delete the temporary live partitions and give their space back.
    GiveBack,
}

impl Flow {
    fn steps(self) -> &'static [&'static str] {
        match self {
            Flow::Install => &["Download", "Drive", "Review"],
            Flow::Remove => &["System", "Partition", "Review"],
            Flow::GiveBack => &["Drive", "Review"],
        }
    }

    fn review_step(self) -> usize {
        self.steps().len() - 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Step(Flow, usize),
    Running,
    Result,
}

/// Exactly what the Review screen shows, and exactly what runs once it is confirmed.
#[derive(Debug, Clone)]
enum Job {
    Install(InstallPrepPlan),
    Remove {
        plan: RemovalPlan,
        boot_entry_names: Vec<String>,
        linux_partitions_found: usize,
    },
    GiveBack {
        drive: String,
    },
}

impl Job {
    fn flow(&self) -> Flow {
        match self {
            Job::Install(_) => Flow::Install,
            Job::Remove { .. } => Flow::Remove,
            Job::GiveBack { .. } => Flow::GiveBack,
        }
    }

    fn confirm_word(&self) -> &str {
        match self {
            Job::Install(_) => "INSTALL",
            Job::Remove { plan, .. } => &plan.target_efi_folder,
            Job::GiveBack { .. } => "REMOVE",
        }
    }

    fn steps(&self) -> Vec<String> {
        match self {
            Job::Install(plan) => vec![
                format!(
                    "Shrink {} by {}",
                    plan.source_drive,
                    short_mb(plan.boot_part_mb + plan.data_part_mb)
                ),
                format!(
                    "Create LIVE_BOOT ({}) for the startup files",
                    short_mb(plan.boot_part_mb)
                ),
                format!(
                    "Create LIVE_DATA ({}) for the live system",
                    short_mb(plan.data_part_mb)
                ),
                if plan.copy_full_iso_to_data {
                    "Copy the Linux files, and the .iso itself for offline installing".to_string()
                } else {
                    "Copy the Linux files from the .iso".to_string()
                },
            ],
            Job::Remove {
                plan,
                boot_entry_names,
                ..
            } => {
                let mut steps = vec![
                    "Back up the boot settings and the Linux boot folder".to_string(),
                    format!("Delete the boot folder EFI\\{}", plan.target_efi_folder),
                ];
                for name in boot_entry_names {
                    steps.push(format!("Delete the \"{name}\" boot menu entry"));
                }
                if plan.restore_windows_boot_first {
                    steps.push("Put Windows Boot Manager first".to_string());
                }
                for p in &plan.partitions_to_delete {
                    steps.push(format!(
                        "Erase the {} Linux partition (disk {}, partition {})",
                        short_bytes(p.size_bytes),
                        p.disk_number,
                        p.partition_number
                    ));
                }
                steps
            }
            Job::GiveBack { drive } => vec![
                "Delete the temporary LIVE_BOOT and LIVE_DATA partitions".to_string(),
                format!("Add the unallocated space directly after {drive} back to {drive}"),
            ],
        }
    }

    fn simulate(&self) -> Vec<ActionLog> {
        match self {
            Job::Install(plan) => simulate_install_prep(plan),
            Job::Remove { plan, .. } => simulate_plan(plan),
            Job::GiveBack { drive } => simulate_rollback_install_prep(drive),
        }
    }

    /// Makes real changes to this PC.
    fn execute(&self) -> Vec<ActionLog> {
        let backend = get_backend();
        match self {
            Job::Install(plan) => backend.execute_install_prep(plan, false),
            Job::Remove { plan, .. } => backend.execute_plan(plan, false),
            Job::GiveBack { drive } => backend.rollback_install_prep(drive, false),
        }
    }
}

struct Outcome {
    job: Job,
    logs: Vec<ActionLog>,
    was_demo: bool,
}

impl Outcome {
    fn succeeded(&self) -> bool {
        !self.logs.is_empty() && self.logs.iter().all(|l| l.success)
    }

    fn title(&self) -> &'static str {
        match (self.was_demo, self.succeeded(), &self.job) {
            (true, _, _) => "That's the whole process",
            (_, false, Job::Install(_)) => "The live system wasn't created",
            (_, false, _) => "Not everything finished",
            (_, true, Job::Install(_)) => "Linux is ready to start",
            (_, true, Job::GiveBack { .. }) => "The space is back",
            (_, true, Job::Remove { plan, .. }) if plan.partitions_to_delete.is_empty() => {
                "Booting is cleaned up"
            }
            (_, true, Job::Remove { .. }) => "Linux is gone",
        }
    }

    fn message(&self) -> String {
        if self.was_demo {
            return "This was Demo Mode, so nothing on your PC changed.".to_string();
        }
        if !self.succeeded() {
            return match &self.job {
                Job::Install(_) => {
                    "See below for what stopped it. If temporary partitions were left behind, \
                     give the space back before you try again."
                }
                _ => "See below for what finished and what didn't.",
            }
            .to_string();
        }
        match &self.job {
            Job::Install(_) => "Restart, open your boot menu (often F12, F11, F9 or Esc) and \
                                choose the Linux option. Don't choose \"Erase disk\" in the \
                                installer: it deletes Windows."
                .to_string(),
            Job::GiveBack { drive } => format!("The unallocated space was added to {drive}"),
            Job::Remove {
                plan,
                linux_partitions_found,
                ..
            } => {
                let mut parts = Vec::new();
                if plan.restore_windows_boot_first {
                    parts.push("Windows starts first again.".to_string());
                }
                let freed: u64 = plan.partitions_to_delete.iter().map(|p| p.size_bytes).sum();
                if freed > 0 {
                    parts.push(format!(
                        "{} is now unallocated space. If it sits directly after a Windows drive, \
                         you can add it with Extend Volume in Disk Management.",
                        short_bytes(freed)
                    ));
                } else if *linux_partitions_found > 0 {
                    parts.push("Your Linux partitions were not touched.".to_string());
                }
                parts.join(" ")
            }
        }
    }
}

/// How far drives can shrink takes Windows several seconds, so only the install flow asks.
enum ShrinkCheck {
    NotAsked,
    Running(Receiver<Vec<(String, u64)>>),
    Done,
}

pub struct DistroSmithApp {
    report: ScanReport,
    is_scanning: bool,
    scan_rx: Option<Receiver<ScanReport>>,
    shrink_check: ShrinkCheck,
    task_rx: Option<Receiver<Vec<ActionLog>>>,
    demo_mode: bool,
    screen: Screen,
    notice: Option<String>,
    logo: Option<egui::TextureHandle>,

    iso_path: String,
    source_drive: Option<String>,
    boot_part_mb: u64,
    data_part_mb: u64,
    copy_full_iso_to_data: bool,

    efi_folder: Option<String>,
    firmware_ids: BTreeSet<String>,
    partitions: BTreeSet<PartitionTarget>,
    keep_partitions: bool,
    restore_windows_first: bool,

    job: Option<Job>,
    confirm_text: String,
    outcome: Option<Outcome>,
}

impl DistroSmithApp {
    pub fn new(ctx: &egui::Context) -> Self {
        let mut app = Self::unscanned(ctx);
        app.refresh_scan(ctx);
        app
    }

    fn unscanned(ctx: &egui::Context) -> Self {
        theme::apply(ctx);
        Self {
            report: ScanReport {
                os_name: std::env::consts::OS.to_string(),
                is_admin: false,
                boot_mode: BootMode::Unknown,
                efi_mount_point: None,
                efi_entries: Vec::new(),
                firmware_entries: Vec::new(),
                partitions: Vec::new(),
                shrinkable_volumes: Vec::new(),
                warnings: Vec::new(),
                is_demo: false,
            },
            is_scanning: false,
            scan_rx: None,
            shrink_check: ShrinkCheck::NotAsked,
            task_rx: None,
            demo_mode: false,
            screen: Screen::Home,
            notice: None,
            logo: theme::logo(ctx),
            iso_path: String::new(),
            source_drive: None,
            boot_part_mb: 1536,
            data_part_mb: 8192,
            copy_full_iso_to_data: true,
            efi_folder: None,
            firmware_ids: BTreeSet::new(),
            partitions: BTreeSet::new(),
            keep_partitions: false,
            restore_windows_first: true,
            job: None,
            confirm_text: String::new(),
            outcome: None,
        }
    }

    // ---- Scanning and background work ----

    fn refresh_scan(&mut self, ctx: &egui::Context) {
        if self.demo_mode {
            self.apply_report(demo_scan_report());
            return;
        }
        self.is_scanning = true;
        let (tx, rx) = mpsc::channel();
        self.scan_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(get_backend().scan());
            ctx.request_repaint();
        });
    }

    fn apply_report(&mut self, report: ScanReport) {
        self.shrink_check = if report.is_demo {
            ShrinkCheck::Done
        } else {
            ShrinkCheck::NotAsked
        };
        self.report = report;
        self.is_scanning = false;
        self.scan_rx = None;
        self.clear_choices();
    }

    /// Forget every choice that depended on the previous scan.
    fn clear_choices(&mut self) {
        self.source_drive = None;
        self.efi_folder = None;
        self.firmware_ids.clear();
        self.partitions.clear();
        self.keep_partitions = false;
        self.restore_windows_first = true;
        self.job = None;
        self.confirm_text.clear();
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.scan_rx {
            match rx.try_recv() {
                Ok(report) => self.apply_report(report),
                Err(TryRecvError::Disconnected) => {
                    self.scan_rx = None;
                    self.is_scanning = false;
                    self.notice = Some("The scan stopped unexpectedly. Try scanning again.".into());
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        self.poll_shrink_check(ctx);
        if let Some(rx) = &self.task_rx {
            let logs = match rx.try_recv() {
                Ok(logs) => logs,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => vec![ActionLog {
                    step: "Finish the changes".to_string(),
                    success: false,
                    detail: "The task stopped unexpectedly, so some steps may not have run."
                        .to_string(),
                }],
            };
            self.task_rx = None;
            self.finish(ctx, logs, false);
        }
    }

    /// Starts when the install flow opens, so it is often done before the drive step.
    fn poll_shrink_check(&mut self, ctx: &egui::Context) {
        let limits = match &self.shrink_check {
            ShrinkCheck::Done => return,
            ShrinkCheck::NotAsked => {
                let installing = matches!(self.screen, Screen::Step(Flow::Install, _));
                if installing && self.scan_is_current() && self.report.is_admin {
                    let (tx, rx) = mpsc::channel();
                    self.shrink_check = ShrinkCheck::Running(rx);
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(get_backend().shrink_limits());
                        ctx.request_repaint();
                    });
                }
                return;
            }
            ShrinkCheck::Running(rx) => match rx.try_recv() {
                Ok(limits) => limits,
                Err(TryRecvError::Empty) => return,
                // Free space stays the estimate, and the limit is checked again before shrinking.
                Err(TryRecvError::Disconnected) => Vec::new(),
            },
        };
        self.apply_shrink_limits(&limits);
    }

    fn apply_shrink_limits(&mut self, limits: &[(String, u64)]) {
        for v in &mut self.report.shrinkable_volumes {
            if let Some((_, max)) = limits.iter().find(|(letter, _)| *letter == v.drive_letter) {
                v.max_shrink_bytes = *max;
            }
        }
        self.shrink_check = ShrinkCheck::Done;
        if self.screen == Screen::Step(Flow::Install, 1) {
            self.pick_default_drive();
        }
    }

    fn shrink_limits_known(&self) -> bool {
        matches!(self.shrink_check, ShrinkCheck::Done)
    }

    fn finish(&mut self, ctx: &egui::Context, logs: Vec<ActionLog>, was_demo: bool) {
        if let Some(job) = self.job.take() {
            self.outcome = Some(Outcome {
                job,
                logs,
                was_demo,
            });
            self.screen = Screen::Result;
        }
        // The disk may have changed, so never reuse the old scan.
        self.refresh_scan(ctx);
    }

    // ---- Moving through the wizard ----

    fn set_demo_mode(&mut self, ctx: &egui::Context, on: bool) {
        self.demo_mode = on;
        self.go_home();
        self.refresh_scan(ctx);
    }

    fn go_home(&mut self) {
        self.screen = Screen::Home;
        self.notice = None;
        self.outcome = None;
        self.iso_path.clear();
        self.clear_choices();
    }

    fn start(&mut self, flow: Flow) {
        self.go_home();
        self.screen = Screen::Step(flow, 0);
    }

    fn back(&mut self) {
        match self.screen {
            Screen::Step(flow, step) if step > 0 => {
                self.job = None;
                self.confirm_text.clear();
                self.screen = Screen::Step(flow, step - 1);
            }
            _ => self.go_home(),
        }
    }

    /// The scan on screen is finished and belongs to the current mode.
    fn scan_is_current(&self) -> bool {
        !self.is_scanning && self.report.is_demo == self.demo_mode
    }

    fn can_continue(&self) -> bool {
        let Screen::Step(flow, step) = self.screen else {
            return false;
        };
        if !self.scan_is_current() || !self.report.is_admin {
            return false;
        }
        if step == flow.review_step() {
            return self
                .job
                .as_ref()
                .is_some_and(|job| self.confirm_text.trim() == job.confirm_word());
        }
        match (flow, step) {
            (Flow::Install, 0) => !self.iso_path.is_empty(),
            (Flow::Install, _) => self.shrink_limits_known() && self.chosen_volume().is_some_and(|v| self.fits(v)),
            (Flow::Remove, 0) => self.efi_folder.is_some(),
            (Flow::Remove, _) => {
                self.keep_partitions
                    || !self.partitions.is_empty()
                    || self.linux_partitions().is_empty()
            }
            (Flow::GiveBack, _) => self.chosen_volume().is_some(),
        }
    }

    fn advance(&mut self, ctx: &egui::Context) {
        if !self.can_continue() {
            return;
        }
        let Screen::Step(flow, step) = self.screen else {
            return;
        };
        if step == flow.review_step() {
            self.run(ctx);
            return;
        }
        self.screen = Screen::Step(flow, step + 1);
        if flow == Flow::Install && step == 0 && self.shrink_limits_known() {
            self.pick_default_drive();
        }
        if step + 1 == flow.review_step() {
            self.job = self.build_job(flow);
        }
    }

    fn run(&mut self, ctx: &egui::Context) {
        let Some(job) = self.job.clone() else { return };
        self.confirm_text.clear();
        if self.demo_mode {
            self.finish(ctx, job.simulate(), true);
            return;
        }
        self.screen = Screen::Running;
        let (tx, rx) = mpsc::channel();
        self.task_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let logs = job.execute();
            let _ = tx.send(logs);
            ctx.request_repaint();
        });
    }

    fn build_job(&self, flow: Flow) -> Option<Job> {
        match flow {
            Flow::Install => Some(Job::Install(InstallPrepPlan {
                iso_path: self.iso_path.clone(),
                source_drive: self.source_drive.clone()?,
                boot_part_mb: self.boot_part_mb,
                data_part_mb: self.data_part_mb,
                copy_full_iso_to_data: self.copy_full_iso_to_data,
            })),
            Flow::Remove => self.build_removal(),
            Flow::GiveBack => Some(Job::GiveBack {
                drive: self.source_drive.clone()?,
            }),
        }
    }

    // ---- Install ----

    fn set_iso(&mut self, path: String) {
        self.iso_path = path;
        self.auto_size_data_part();
    }

    fn auto_size_data_part(&mut self) {
        let Ok(meta) = std::fs::metadata(&self.iso_path) else {
            return;
        };
        self.data_part_mb = data_part_mb_for(meta.len(), self.copy_full_iso_to_data);
    }

    fn needed_mb(&self) -> u64 {
        self.boot_part_mb + self.data_part_mb
    }

    fn fits(&self, v: &ShrinkableVolume) -> bool {
        v.max_shrink_bytes >= self.needed_mb() * 1024 * 1024
    }

    fn windows_drives(&self) -> Vec<ShrinkableVolume> {
        self.report
            .shrinkable_volumes
            .iter()
            .filter(|v| !v.label.eq_ignore_ascii_case(LIVE_DATA_LABEL))
            .cloned()
            .collect()
    }

    fn live_system_exists(&self) -> bool {
        self.report
            .shrinkable_volumes
            .iter()
            .any(|v| v.label.eq_ignore_ascii_case(LIVE_DATA_LABEL))
    }

    fn chosen_volume(&self) -> Option<&ShrinkableVolume> {
        let letter = self.source_drive.as_ref()?;
        self.report
            .shrinkable_volumes
            .iter()
            .find(|v| &v.drive_letter == letter)
    }

    /// Prefer a drive other than C: that has room. Otherwise any drive with room.
    fn pick_default_drive(&mut self) {
        let mut drives = self.windows_drives();
        drives.retain(|v| self.fits(v));
        drives.sort_by_key(|v| v.drive_letter.eq_ignore_ascii_case("C:"));
        self.source_drive = drives.first().map(|v| v.drive_letter.clone());
    }

    // ---- Remove ----

    fn removable_systems(&self) -> Vec<EfiEntry> {
        self.report
            .efi_entries
            .iter()
            .filter(|e| !e.is_protected)
            .cloned()
            .collect()
    }

    /// Boot menu entries that belong to this folder, by name or by path.
    fn matching_firmware_ids(&self, folder: &str) -> BTreeSet<String> {
        let needle = folder.to_ascii_lowercase();
        self.report
            .firmware_entries
            .iter()
            .filter(|fw| !fw.is_protected)
            .filter(|fw| {
                fw.description.to_ascii_lowercase().contains(&needle)
                    || fw
                        .path
                        .as_deref()
                        .is_some_and(|p| p.to_ascii_lowercase().contains(&needle))
            })
            .map(|fw| fw.identifier.clone())
            .collect()
    }

    fn select_system(&mut self, entry: &EfiEntry) {
        if entry.is_protected {
            return;
        }
        self.firmware_ids = self.matching_firmware_ids(&entry.folder_name);
        self.efi_folder = Some(entry.folder_name.clone());
        self.partitions.clear();
        self.keep_partitions = false;
    }

    /// Linux partitions for the chosen system, or all of them when none is labelled with it.
    fn linux_partitions(&self) -> Vec<DiskPartition> {
        let all: Vec<_> = self
            .report
            .partitions
            .iter()
            .filter(|p| p.is_linux_candidate)
            .cloned()
            .collect();
        let needle = self
            .efi_folder
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let matched: Vec<_> = all
            .iter()
            .filter(|p| {
                p.os_hint
                    .as_deref()
                    .is_some_and(|h| h.to_ascii_lowercase().contains(&needle))
            })
            .cloned()
            .collect();
        if matched.is_empty() { all } else { matched }
    }

    fn toggle_partition(&mut self, p: &DiskPartition) {
        if !p.is_linux_candidate {
            return;
        }
        let target = target_of(p);
        if !self.partitions.remove(&target) {
            self.partitions.insert(target);
        }
        self.keep_partitions = false;
    }

    fn keep_all_partitions(&mut self) {
        self.partitions.clear();
        self.keep_partitions = true;
    }

    fn build_removal(&self) -> Option<Job> {
        let folder = self.efi_folder.as_ref()?;
        let entry = self
            .report
            .efi_entries
            .iter()
            .find(|e| &e.folder_name == folder && !e.is_protected)?;
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_else(|_| ".".to_string());

        let boot_entries: Vec<_> = self
            .report
            .firmware_entries
            .iter()
            .filter(|fw| !fw.is_protected && self.firmware_ids.contains(&fw.identifier))
            .collect();

        Some(Job::Remove {
            boot_entry_names: boot_entries.iter().map(|f| f.description.clone()).collect(),
            linux_partitions_found: self.linux_partitions().len(),
            plan: RemovalPlan {
                target_efi_folder: entry.folder_name.clone(),
                target_efi_path: entry.path.clone(),
                matching_firmware_ids: boot_entries.iter().map(|f| f.identifier.clone()).collect(),
                partitions_to_delete: self.partitions.iter().cloned().collect(),
                restore_windows_boot_first: self.restore_windows_first,
                backup_dir: format!("{home}\\DistroSmithBackups\\{folder}_{ts}"),
            },
        })
    }
}

impl eframe::App for DistroSmithApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui(ctx);
    }
}

fn target_of(p: &DiskPartition) -> PartitionTarget {
    PartitionTarget {
        disk_number: p.disk_number,
        partition_number: p.partition_number,
        size_bytes: p.size_bytes,
    }
}

/// Space for LIVE_DATA: the files, plus the .iso itself if wanted, rounded up to 512 MB.
fn data_part_mb_for(iso_bytes: u64, copy_full_iso: bool) -> u64 {
    let iso_mb = (iso_bytes / (1024 * 1024)).max(1024);
    let raw_mb = if copy_full_iso {
        iso_mb * 2 + 512
    } else {
        iso_mb + 1024
    };
    (raw_mb.div_ceil(512) * 512).clamp(4096, 32768)
}

/// "60 GB" instead of "60.00 GB", for headings and plain sentences.
fn short_bytes(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let gb = bytes as f64 / GB;
    if gb < 1.0 {
        return format_bytes(bytes);
    }
    let text = format!("{gb:.1}");
    format!("{} GB", text.strip_suffix(".0").unwrap_or(&text))
}

fn short_mb(mb: u64) -> String {
    short_bytes(mb * 1024 * 1024)
}
