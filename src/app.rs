use std::collections::BTreeSet;
use std::sync::mpsc::{self, Receiver};
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui;
use eframe::egui::{Color32, CornerRadius, Margin, RichText, Stroke, Vec2};

use crate::backend::{
    demo_scan_report, get_backend, relaunch_elevated, simulate_install_prep, simulate_plan,
    simulate_rollback_install_prep, SystemBackend,
};
use crate::model::{
    format_bytes, ActionLog, BootMode, EfiEntry, InstallPrepPlan, PartitionTarget, RemovalPlan,
    ScanReport,
};

const BG_WINDOW: Color32 = Color32::from_rgb(17, 19, 24);
const BG_SIDEBAR: Color32 = Color32::from_rgb(22, 25, 32);
const BG_CARD: Color32 = Color32::from_rgb(28, 32, 41);
const BG_ELEVATED: Color32 = Color32::from_rgb(36, 41, 52);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(48, 55, 69);
const ACCENT_BLUE: Color32 = Color32::from_rgb(59, 130, 246);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(240, 244, 250);
const TEXT_MUTED: Color32 = Color32::from_rgb(154, 165, 184);
const STATUS_GREEN: Color32 = Color32::from_rgb(52, 211, 153);
const STATUS_AMBER: Color32 = Color32::from_rgb(251, 191, 36);
const STATUS_RED: Color32 = Color32::from_rgb(248, 113, 113);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    InstallPrep,
    EfiBootloaders,
    FirmwareNvram,
    Partitions,
    CleanupPlan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskTarget {
    InstallPrep,
    CleanupPlan,
}

pub struct DistroSmithApp {
    backend: Box<dyn SystemBackend>,
    report: ScanReport,
    is_scanning: bool,
    scan_rx: Option<Receiver<ScanReport>>,
    busy_message: Option<String>,
    task_rx: Option<Receiver<(TaskTarget, Vec<ActionLog>)>>,
    demo_mode: bool,
    dry_run: bool,
    active_tab: Tab,
    selected_efi_folder: Option<String>,
    selected_firmware_ids: BTreeSet<String>,
    selected_partitions: BTreeSet<PartitionTarget>,
    restore_windows_first: bool,
    confirm_text: String,
    logs: Vec<ActionLog>,
    keep_logs_on_scan: bool,
    iso_path: String,
    selected_source_drive: String,
    boot_part_mb: u64,
    data_part_mb: u64,
    copy_full_iso_to_data: bool,
    install_confirm_text: String,
    install_logs: Vec<ActionLog>,
}

impl DistroSmithApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_modern_theme(&cc.egui_ctx);
        let backend = get_backend();
        let placeholder = ScanReport {
            os_name: std::env::consts::OS.to_string(),
            is_admin: false,
            boot_mode: BootMode::Unknown,
            efi_mount_point: None,
            efi_entries: Vec::new(),
            firmware_entries: Vec::new(),
            partitions: Vec::new(),
            shrinkable_volumes: Vec::new(),
            warnings: vec!["Scanning system drives, EFI, and firmware...".to_string()],
            is_demo: false,
        };
        let mut app = Self {
            backend,
            report: placeholder,
            is_scanning: false,
            scan_rx: None,
            busy_message: None,
            task_rx: None,
            demo_mode: false,
            dry_run: true,
            active_tab: Tab::EfiBootloaders,
            selected_efi_folder: None,
            selected_firmware_ids: BTreeSet::new(),
            selected_partitions: BTreeSet::new(),
            restore_windows_first: true,
            confirm_text: String::new(),
            logs: Vec::new(),
            keep_logs_on_scan: false,
            iso_path: String::new(),
            selected_source_drive: "D:".to_string(),
            boot_part_mb: 1536,
            data_part_mb: 8192,
            copy_full_iso_to_data: true,
            install_confirm_text: String::new(),
            install_logs: Vec::new(),
        };
        app.refresh_scan(&cc.egui_ctx);
        app
    }

    fn apply_report(&mut self, report: ScanReport) {
        self.report = report;
        self.is_scanning = false;
        self.scan_rx = None;
        self.selected_efi_folder = None;
        self.selected_firmware_ids.clear();
        self.selected_partitions.clear();
        self.confirm_text.clear();
        if !std::mem::take(&mut self.keep_logs_on_scan) {
            self.logs.clear();
        }
        if let Some(v) = self.report.shrinkable_volumes.first() {
            if !self
                .report
                .shrinkable_volumes
                .iter()
                .any(|vol| vol.drive_letter == self.selected_source_drive)
            {
                self.selected_source_drive = v.drive_letter.clone();
            }
        }
    }

    fn start_background_task<F>(&mut self, ctx: &egui::Context, target: TaskTarget, msg: &str, job: F)
    where
        F: FnOnce() -> Vec<ActionLog> + Send + 'static,
    {
        self.busy_message = Some(msg.to_string());
        let (tx, rx) = mpsc::channel();
        self.task_rx = Some(rx);
        let ctx_clone = ctx.clone();
        std::thread::spawn(move || {
            let logs = job();
            let _ = tx.send((target, logs));
            ctx_clone.request_repaint();
        });
    }

    fn refresh_scan(&mut self, ctx: &egui::Context) {
        if self.demo_mode {
            self.apply_report(demo_scan_report());
            return;
        }
        self.is_scanning = true;
        let (tx, rx) = mpsc::channel();
        self.scan_rx = Some(rx);
        let ctx_clone = ctx.clone();
        std::thread::spawn(move || {
            let report = get_backend().scan();
            let _ = tx.send(report);
            ctx_clone.request_repaint();
        });
    }

    fn select_efi_entry(&mut self, entry: &EfiEntry) {
        if entry.is_protected {
            return;
        }
        self.selected_efi_folder = Some(entry.folder_name.clone());
        self.selected_firmware_ids.clear();
        self.confirm_text.clear();

        let needle = entry.folder_name.to_ascii_lowercase();
        for fw in &self.report.firmware_entries {
            if fw.is_protected {
                continue;
            }
            let desc_match = fw.description.to_ascii_lowercase().contains(&needle);
            let path_match = fw
                .path
                .as_deref()
                .map(|p| p.to_ascii_lowercase().contains(&needle))
                .unwrap_or(false);
            if desc_match || path_match {
                self.selected_firmware_ids.insert(fw.identifier.clone());
            }
        }
    }

    fn build_plan(&self) -> Option<RemovalPlan> {
        let folder = self.selected_efi_folder.as_ref()?;
        let entry = self
            .report
            .efi_entries
            .iter()
            .find(|e| &e.folder_name == folder)?;

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_else(|_| ".".to_string());
        let backup_dir = format!("{home}\\DistroSmithBackups\\{folder}_{ts}");

        Some(RemovalPlan {
            target_efi_folder: entry.folder_name.clone(),
            target_efi_path: entry.path.clone(),
            matching_firmware_ids: self.selected_firmware_ids.iter().cloned().collect(),
            partitions_to_delete: self.selected_partitions.iter().cloned().collect(),
            restore_windows_boot_first: self.restore_windows_first,
            backup_dir,
        })
    }
}

impl eframe::App for DistroSmithApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(rx) = &self.scan_rx {
            if let Ok(report) = rx.try_recv() {
                self.apply_report(report);
            }
        }
        if let Some(rx) = &self.task_rx {
            if let Ok((target, logs)) = rx.try_recv() {
                self.busy_message = None;
                self.task_rx = None;
                match target {
                    TaskTarget::InstallPrep => self.install_logs = logs,
                    TaskTarget::CleanupPlan => {
                        // The disk has changed, so drop the old plan and rescan.
                        // Keep the log so the user can still see what happened.
                        self.selected_efi_folder = None;
                        self.selected_firmware_ids.clear();
                        self.selected_partitions.clear();
                        self.confirm_text.clear();
                        self.logs = logs;
                        self.keep_logs_on_scan = true;
                        self.refresh_scan(ctx);
                    }
                }
            }
        }
        egui::SidePanel::left("sidebar")
            .resizable(false)
            .exact_width(235.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::same(16))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("DistroSmith")
                        .size(18.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.label(
                    RichText::new("Split-ISO Prep & UEFI Cleaner")
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
                ui.add_space(16.0);

                let nav_items = [
                    (Tab::InstallPrep, "Install Prep (No USB)".to_string()),
                    (
                        Tab::EfiBootloaders,
                        format!("EFI Bootloaders ({})", self.report.efi_entries.len()),
                    ),
                    (
                        Tab::FirmwareNvram,
                        format!("Firmware NVRAM ({})", self.report.firmware_entries.len()),
                    ),
                    (
                        Tab::Partitions,
                        format!(
                            "Disk Partitions ({})",
                            self.report
                                .partitions
                                .iter()
                                .filter(|p| p.is_efi_system || p.is_linux_candidate)
                                .count()
                        ),
                    ),
                    (Tab::CleanupPlan, "Review & Clean".to_string()),
                ];

                for (tab, label) in nav_items {
                    let active = self.active_tab == tab;
                    let fill = if active { ACCENT_BLUE } else { Color32::TRANSPARENT };
                    let text_color = if active { Color32::WHITE } else { TEXT_PRIMARY };
                    let btn = egui::Button::new(RichText::new(label).size(13.5).color(text_color))
                        .fill(fill)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(ui.available_width(), 34.0));
                    if ui.add(btn).clicked() {
                        self.active_tab = tab;
                    }
                    ui.add_space(4.0);
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(4.0);
                    let scan_text = if self.is_scanning {
                        "Scanning..."
                    } else {
                        "Rescan System"
                    };
                    let scan_btn = egui::Button::new(
                        RichText::new(scan_text).strong().color(Color32::WHITE),
                    )
                    .fill(ACCENT_BLUE)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(Vec2::new(ui.available_width(), 34.0));
                    if ui.add_enabled(!self.is_scanning, scan_btn).clicked() {
                        self.refresh_scan(ctx);
                    }

                    ui.add_space(10.0);
                    card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if ui.checkbox(&mut self.demo_mode, "Demo Mode").changed() {
                            self.refresh_scan(ctx);
                        }
                        ui.checkbox(&mut self.dry_run, "Dry Run (Safe)");
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        let (priv_color, priv_label) = if self.is_scanning {
                            (TEXT_MUTED, "Checking privileges...")
                        } else if self.report.is_admin {
                            (STATUS_GREEN, "Elevated / Admin")
                        } else {
                            (STATUS_AMBER, "Standard User")
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("● {priv_label}")).size(12.0).color(priv_color));
                            if !self.is_scanning && !self.report.is_admin {
                                let btn = egui::Button::new(
                                    RichText::new("Relaunch").size(11.0).color(Color32::WHITE),
                                )
                                .fill(ACCENT_BLUE)
                                .corner_radius(CornerRadius::same(5));
                                if ui.add(btn).on_hover_text("Relaunch as Administrator").clicked() {
                                    match relaunch_elevated() {
                                        Ok(()) => {
                                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                            std::process::exit(0);
                                        }
                                        Err(err) => self.report.warnings.push(err),
                                    }
                                }
                            }
                        });
                        ui.label(
                            RichText::new(format!("Boot: {}", self.report.boot_mode))
                                .size(12.0)
                                .color(TEXT_MUTED),
                        );
                        if let Some(efi) = &self.report.efi_mount_point {
                            ui.label(RichText::new(format!("ESP: {efi}")).size(11.5).color(TEXT_MUTED));
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_WINDOW)
                    .inner_margin(Margin::same(22)),
            )
            .show(ctx, |ui| {
                if !self.report.warnings.is_empty() {
                    for warn in &self.report.warnings {
                        egui::Frame::new()
                            .fill(Color32::from_rgb(45, 38, 22))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(120, 92, 30)))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!("⚠  {warn}"))
                                        .size(12.5)
                                        .color(STATUS_AMBER),
                                );
                            });
                        ui.add_space(6.0);
                    }
                    ui.add_space(6.0);
                }

                if let Some(msg) = &self.busy_message {
                    card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(msg).strong().color(ACCENT_BLUE));
                        ui.add_space(4.0);
                        ui.add(egui::ProgressBar::new(0.5).animate(true).text("Working..."));
                    });
                    ui.add_space(8.0);
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }

                egui::ScrollArea::vertical().show(ui, |ui| match self.active_tab {
                    Tab::InstallPrep => self.render_install_prep_tab(ctx, ui),
                    Tab::EfiBootloaders => self.render_efi_tab(ui),
                    Tab::FirmwareNvram => self.render_firmware_tab(ui),
                    Tab::Partitions => self.render_partitions_tab(ui),
                    Tab::CleanupPlan => self.render_cleanup_tab(ctx, ui),
                });
            });
    }
}

impl DistroSmithApp {
    fn auto_size_data_part(&mut self) {
        let Ok(meta) = std::fs::metadata(self.iso_path.trim()) else {
            return;
        };
        let iso_mb = (meta.len() / (1024 * 1024)).max(1024);
        let raw_mb = if self.copy_full_iso_to_data {
            iso_mb * 2 + 512
        } else {
            iso_mb + 1024
        };
        // Round up to nearest 512 MB
        let rounded = ((raw_mb + 511) / 512) * 512;
        self.data_part_mb = rounded.clamp(4096, 32768);
    }

    fn render_install_prep_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        section_header(
            ui,
            "Install Prep (No USB • Secure Boot Compatible)",
            "Safely shrink a Windows drive to create a split FAT32 Live Boot + NTFS Live Data setup from an official Linux ISO.",
        );

        // 1. Select ISO
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("1. Select Official Linux ISO").size(15.0).strong().color(TEXT_PRIMARY));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let edit_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.iso_path)
                        .hint_text("C:\\path\\to\\kubuntu-24.04-desktop-amd64.iso")
                        .desired_width(ui.available_width() - 130.0),
                );
                if edit_resp.changed() {
                    self.auto_size_data_part();
                }
                if ui.button("Browse .iso...").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("ISO Images", &["iso"])
                        .pick_file()
                    {
                        self.iso_path = path.to_string_lossy().to_string();
                        self.auto_size_data_part();
                    }
                }
            });
        });
        ui.add_space(8.0);

        // 2. Select Windows drive to shrink
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("2. Target Windows Drive to Shrink").size(15.0).strong().color(TEXT_PRIMARY));
            ui.add_space(6.0);
            if self.report.shrinkable_volumes.is_empty() {
                ui.label(RichText::new("No NTFS drives detected.").color(TEXT_MUTED));
            } else {
                for v in &self.report.shrinkable_volumes {
                    let selected = self.selected_source_drive == v.drive_letter;
                    let name = if v.label.is_empty() {
                        v.drive_letter.clone()
                    } else {
                        format!("{} ({})", v.drive_letter, v.label)
                    };
                    let label = format!(
                        "{name}  —  {} free / {} total  (Max shrinkable: {})",
                        format_bytes(v.free_bytes),
                        format_bytes(v.total_bytes),
                        format_bytes(v.max_shrink_bytes),
                    );
                    if ui.radio(selected, label).clicked() {
                        self.selected_source_drive = v.drive_letter.clone();
                    }
                }
            }
        });
        ui.add_space(8.0);

        // 3. Split sizes & options
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("3. Split Partition Sizes & Options").size(15.0).strong().color(TEXT_PRIMARY));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("LIVE_BOOT (FAT32, MB):");
                ui.add(egui::Slider::new(&mut self.boot_part_mb, 1024..=4096).step_by(256.0));
            });
            ui.horizontal(|ui| {
                ui.label("LIVE_DATA (NTFS, MB): ");
                ui.add(egui::Slider::new(&mut self.data_part_mb, 4096..=32768).step_by(512.0));
            });
            if ui
                .checkbox(
                    &mut self.copy_full_iso_to_data,
                    "Copy full .iso + mount_cdrom.sh helper to LIVE_DATA (for offline Calamares /cdrom bind-mount)",
                )
                .changed()
            {
                self.auto_size_data_part();
            }
            ui.label(
                RichText::new(format!(
                    "Total space to shrink from {}: {:.2} GB",
                    self.selected_source_drive,
                    (self.boot_part_mb + self.data_part_mb) as f64 / 1024.0
                ))
                .size(12.5)
                .color(STATUS_AMBER),
            );
        });
        ui.add_space(10.0);

        let has_iso = !self.iso_path.trim().is_empty();
        let can_run = if !has_iso && !self.demo_mode {
            ui.label(RichText::new("Select an .iso file above to continue.").color(TEXT_MUTED));
            false
        } else if self.dry_run {
            true
        } else {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("Live mode active. Type 'INSTALL' to confirm shrinking & creating partitions:")
                        .color(STATUS_RED)
                        .strong(),
                );
                ui.add_space(4.0);
                ui.text_edit_singleline(&mut self.install_confirm_text);
            });
            ui.add_space(8.0);
            self.install_confirm_text.trim() == "INSTALL"
        };

        let (btn_label, btn_fill) = if self.dry_run {
            ("Preview Split-ISO Prep (Dry Run)", ACCENT_BLUE)
        } else {
            ("Create Split Live Partitions", Color32::from_rgb(21, 128, 61))
        };

        let is_busy = self.busy_message.is_some();
        ui.horizontal(|ui| {
            let run_btn = egui::Button::new(RichText::new(btn_label).strong().color(Color32::WHITE))
                .fill(btn_fill)
                .corner_radius(CornerRadius::same(8))
                .min_size(Vec2::new(240.0, 36.0));

            if ui.add_enabled(can_run && !is_busy, run_btn).clicked() {
                let plan = InstallPrepPlan {
                    iso_path: if self.iso_path.trim().is_empty() {
                        "C:\\kubuntu-24.04-desktop-amd64.iso".to_string()
                    } else {
                        self.iso_path.clone()
                    },
                    source_drive: self.selected_source_drive.clone(),
                    boot_part_mb: self.boot_part_mb,
                    data_part_mb: self.data_part_mb,
                    copy_full_iso_to_data: self.copy_full_iso_to_data,
                };
                if self.demo_mode || self.dry_run {
                    self.install_logs = if self.demo_mode {
                        simulate_install_prep(&plan)
                    } else {
                        self.backend.execute_install_prep(&plan, true)
                    };
                } else {
                    self.install_logs.clear();
                    self.start_background_task(
                        ctx,
                        TaskTarget::InstallPrep,
                        "Creating split partitions & copying ISO files (this may take 1–2 minutes)...",
                        move || get_backend().execute_install_prep(&plan, false),
                    );
                }
            }

            let rb_label = if self.dry_run {
                "Preview Rollback (Reclaim Space)"
            } else {
                "Rollback LIVE_BOOT/DATA & Extend"
            };
            let rb_btn = egui::Button::new(RichText::new(rb_label).strong().color(Color32::WHITE))
                .fill(Color32::from_rgb(180, 83, 9))
                .corner_radius(CornerRadius::same(8))
                .min_size(Vec2::new(230.0, 36.0));
            if ui
                .add_enabled(!is_busy, rb_btn)
                .on_hover_text("Deletes LIVE_BOOT & LIVE_DATA partitions and extends the selected drive back")
                .clicked()
            {
                let drive = self.selected_source_drive.clone();
                if self.demo_mode || self.dry_run {
                    self.install_logs = if self.demo_mode {
                        simulate_rollback_install_prep(&drive)
                    } else {
                        self.backend.rollback_install_prep(&drive, true)
                    };
                } else {
                    self.install_logs.clear();
                    self.start_background_task(
                        ctx,
                        TaskTarget::InstallPrep,
                        "Rolling back LIVE_BOOT / LIVE_DATA and extending drive...",
                        move || get_backend().rollback_install_prep(&drive, false),
                    );
                }
            }
        });

        if !self.install_logs.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new("Install Prep Log").size(15.0).strong().color(TEXT_PRIMARY));
            ui.add_space(6.0);
            for log in &self.install_logs {
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let (icon, color) = if log.success {
                        ("✔", STATUS_GREEN)
                    } else {
                        ("✖", STATUS_RED)
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{icon} {}", log.step)).strong().color(color));
                        ui.label(RichText::new(&log.detail).color(TEXT_MUTED));
                    });
                });
                ui.add_space(4.0);
            }
        }
    }

    fn render_efi_tab(&mut self, ui: &mut egui::Ui) {
        section_header(
            ui,
            "EFI System Partition Bootloaders",
            "Choose the Linux bootloader folder to remove. Windows, UEFI fallback & PC maker folders are locked.",
        );

        if self.report.efi_entries.is_empty() {
            empty_state(
                ui,
                "No EFI folders detected. Run as Administrator for a live scan, or toggle Demo Mode in the sidebar.",
            );
            return;
        }

        let entries = self.report.efi_entries.clone();
        for entry in &entries {
            let is_selected = self
                .selected_efi_folder
                .as_deref()
                .map(|s| s == entry.folder_name)
                .unwrap_or(false);

            card_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&entry.display_name)
                                    .size(15.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            pill(ui, &entry.folder_name, BG_ELEVATED, TEXT_MUTED);
                            if entry.is_protected {
                                pill(ui, "Protected", Color32::from_rgb(30, 58, 95), Color32::from_rgb(147, 197, 253));
                            } else {
                                pill(ui, "Removable", Color32::from_rgb(65, 32, 36), STATUS_RED);
                            }
                        });
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(format!(
                                "{}  •  {}",
                                entry.path,
                                format_bytes(entry.size_bytes)
                            ))
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );
                        if let Some(reason) = &entry.protection_reason {
                            ui.label(RichText::new(reason).size(11.5).color(Color32::from_rgb(147, 197, 253)));
                        }
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if entry.is_protected {
                            ui.add_enabled(false, egui::Button::new("Locked"));
                        } else if is_selected {
                            let btn = egui::Button::new(RichText::new("Selected →").color(Color32::WHITE))
                                .fill(STATUS_GREEN);
                            if ui.add(btn).clicked() {
                                self.active_tab = Tab::CleanupPlan;
                            }
                        } else if ui.button("Select").clicked() {
                            self.select_efi_entry(entry);
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
    }

    fn render_firmware_tab(&mut self, ui: &mut egui::Ui) {
        section_header(
            ui,
            "UEFI NVRAM Firmware Entries",
            "Firmware entries shown in your BIOS boot menu. Matching entries are auto-selected for cleanup.",
        );

        if self.report.firmware_entries.is_empty() {
            empty_state(
                ui,
                "No NVRAM firmware entries available. Run as Administrator or enable Demo Mode.",
            );
            return;
        }

        for fw in &self.report.firmware_entries {
            card_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut checked = self.selected_firmware_ids.contains(&fw.identifier);
                    ui.add_enabled_ui(!fw.is_protected, |ui| {
                        if ui.checkbox(&mut checked, "").changed() {
                            if checked {
                                self.selected_firmware_ids.insert(fw.identifier.clone());
                            } else {
                                self.selected_firmware_ids.remove(&fw.identifier);
                            }
                        }
                    });

                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&fw.description)
                                    .size(14.5)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            if fw.is_default_order_first {
                                pill(ui, "Current First", Color32::from_rgb(65, 50, 22), STATUS_AMBER);
                            }
                            if fw.is_protected {
                                pill(ui, "Protected", Color32::from_rgb(30, 58, 95), Color32::from_rgb(147, 197, 253));
                            }
                        });
                        ui.label(RichText::new(format!("ID: {}", fw.identifier)).size(12.0).color(TEXT_MUTED));
                        if let Some(path) = &fw.path {
                            ui.label(RichText::new(format!("Path: {path}")).size(12.0).color(TEXT_MUTED));
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
    }

    fn render_partitions_tab(&mut self, ui: &mut egui::Ui) {
        section_header(
            ui,
            "Shared Boot & Target OS Partitions",
            "Windows-only partitions (C:, Recovery, etc.) are hidden. Only the shared EFI boot partition and the selected distro's partition(s) are shown.",
        );

        let Some(selected_os) = self.selected_efi_folder.clone() else {
            empty_state(
                ui,
                "No OS selected yet. Go to 'EFI Bootloaders' and select the distro you want to remove first.",
            );
            return;
        };

        let needle = selected_os.to_ascii_lowercase();
        let has_exact_os_match = self.report.partitions.iter().any(|p| {
            p.is_linux_candidate
                && p.os_hint
                    .as_deref()
                    .map(|h| h.to_ascii_lowercase().contains(&needle))
                    .unwrap_or(false)
        });

        let visible_partitions: Vec<_> = self
            .report
            .partitions
            .iter()
            .filter(|p| {
                if p.is_efi_system {
                    return true;
                }
                if !p.is_linux_candidate {
                    return false;
                }
                if has_exact_os_match {
                    p.os_hint
                        .as_deref()
                        .map(|h| h.to_ascii_lowercase().contains(&needle))
                        .unwrap_or(false)
                } else {
                    true
                }
            })
            .cloned()
            .collect();

        if visible_partitions.is_empty() {
            empty_state(
                ui,
                "No shared EFI or Linux partitions found for the selected OS.",
            );
            return;
        }

        for p in &visible_partitions {
            let target = PartitionTarget {
                disk_number: p.disk_number,
                partition_number: p.partition_number,
                size_bytes: p.size_bytes,
            };
            let mut checked = self.selected_partitions.contains(&target);

            card_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(p.is_linux_candidate, |ui| {
                        if ui.checkbox(&mut checked, "").changed() {
                            if checked {
                                self.selected_partitions.insert(target.clone());
                            } else {
                                self.selected_partitions.remove(&target);
                            }
                        }
                    });

                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Disk {}  •  Partition {}",
                                    p.disk_number, p.partition_number
                                ))
                                .size(14.5)
                                .strong()
                                .color(TEXT_PRIMARY),
                            );
                            pill(ui, &format_bytes(p.size_bytes), BG_ELEVATED, TEXT_PRIMARY);
                            if p.is_efi_system {
                                pill(
                                    ui,
                                    "Shared Boot (Windows + Linux)",
                                    Color32::from_rgb(30, 58, 95),
                                    Color32::from_rgb(147, 197, 253),
                                );
                            } else {
                                pill(
                                    ui,
                                    &format!("Target OS: {selected_os}"),
                                    Color32::from_rgb(65, 50, 22),
                                    STATUS_AMBER,
                                );
                            }
                        });
                        let detail = if p.is_efi_system {
                            format!("Type: {}  •  Protected (holds bootloaders for both OSes)", p.partition_type)
                        } else {
                            format!("Type: {}", p.partition_type)
                        };
                        ui.label(RichText::new(detail).size(12.0).color(TEXT_MUTED));
                    });
                });
            });
            ui.add_space(6.0);
        }
    }

    fn render_cleanup_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        section_header(
            ui,
            "Review & Clean",
            "Verify every action before running. Backups are always created before any live change.",
        );

        let Some(plan) = self.build_plan() else {
            empty_state(
                ui,
                "Select a Linux bootloader in 'EFI Bootloaders' first to generate a cleanup plan.",
            );
            self.render_execution_log(ui);
            return;
        };

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Planned Operations").size(15.0).strong().color(TEXT_PRIMARY));
            ui.add_space(6.0);
            ui.label(format!("1. Backup BCD & EFI folder → {}", plan.backup_dir));
            ui.label(format!("2. Delete EFI folder → {}", plan.target_efi_path));
            if plan.matching_firmware_ids.is_empty() {
                ui.label("3. NVRAM entries → None selected");
            } else {
                ui.label(format!(
                    "3. Delete NVRAM entries → {}",
                    plan.matching_firmware_ids.join(", ")
                ));
            }
            ui.checkbox(
                &mut self.restore_windows_first,
                "4. Set Windows Boot Manager ({bootmgr}) first in firmware boot order",
            );
            if plan.partitions_to_delete.is_empty() {
                ui.label("5. Linux partitions → None selected (boot-only cleanup)");
            } else {
                let list: Vec<String> = plan
                    .partitions_to_delete
                    .iter()
                    .map(|p| format!("Disk {} Part {} ({})", p.disk_number, p.partition_number, format_bytes(p.size_bytes)))
                    .collect();
                ui.colored_label(
                    STATUS_AMBER,
                    format!("5. Delete Linux partitions → {}", list.join(", ")),
                );
            }
        });

        ui.add_space(12.0);

        let can_execute = if self.dry_run {
            true
        } else {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(format!(
                        "Live mode active. Type '{}' to confirm:",
                        plan.target_efi_folder
                    ))
                    .color(STATUS_RED)
                    .strong(),
                );
                ui.add_space(4.0);
                ui.text_edit_singleline(&mut self.confirm_text);
            });
            ui.add_space(8.0);
            self.confirm_text.trim() == plan.target_efi_folder
        };

        let (btn_label, btn_fill) = if self.dry_run {
            ("Run Dry-Run Preview", ACCENT_BLUE)
        } else {
            ("Execute Backup & Removal", Color32::from_rgb(185, 28, 28))
        };

        let is_busy = self.busy_message.is_some();
        let run_btn = egui::Button::new(RichText::new(btn_label).strong().color(Color32::WHITE))
            .fill(btn_fill)
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(220.0, 36.0));

        if ui.add_enabled(can_execute && !is_busy, run_btn).clicked() {
            if self.demo_mode || self.dry_run {
                self.logs = if self.demo_mode {
                    simulate_plan(&plan)
                } else {
                    self.backend.execute_plan(&plan, true)
                };
            } else {
                self.logs.clear();
                self.start_background_task(
                    ctx,
                    TaskTarget::CleanupPlan,
                    "Backing up BCD & EFI, cleaning boot entries and selected partitions...",
                    move || get_backend().execute_plan(&plan, false),
                );
            }
        }

        self.render_execution_log(ui);
    }

    fn render_execution_log(&self, ui: &mut egui::Ui) {
        if !self.logs.is_empty() {
            ui.add_space(14.0);
            ui.label(RichText::new("Execution Log").size(15.0).strong().color(TEXT_PRIMARY));
            ui.add_space(6.0);
            for log in &self.logs {
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let (icon, color) = if log.success {
                        ("✔", STATUS_GREEN)
                    } else {
                        ("✖", STATUS_RED)
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{icon} {}", log.step)).strong().color(color));
                        ui.label(RichText::new(&log.detail).color(TEXT_MUTED));
                    });
                });
                ui.add_space(4.0);
            }
        }
    }
}

fn apply_modern_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(10.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 7.0);
    style.visuals = egui::Visuals::dark();
    style.visuals.window_fill = BG_WINDOW;
    style.visuals.panel_fill = BG_WINDOW;
    style.visuals.widgets.noninteractive.bg_fill = BG_CARD;
    style.visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 56, 72);
    style.visuals.widgets.active.bg_fill = ACCENT_BLUE;
    style.visuals.widgets.inactive.corner_radius = CornerRadius::same(7);
    style.visuals.widgets.hovered.corner_radius = CornerRadius::same(7);
    style.visuals.widgets.active.corner_radius = CornerRadius::same(7);
    ctx.set_style(style);
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
}

fn section_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(20.0).strong().color(TEXT_PRIMARY));
    ui.label(RichText::new(subtitle).size(13.0).color(TEXT_MUTED));
    ui.add_space(12.0);
}

fn empty_state(ui: &mut egui::Ui, msg: &str) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(msg).color(TEXT_MUTED));
    });
}

fn pill(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).strong().color(fg));
        });
}
