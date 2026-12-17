//! What each wizard screen looks like. Decisions and safety checks are in `mod.rs`.

use eframe::egui::{self, vec2, Align, Color32, Layout, Margin, RichText, Ui};

use super::theme::{
    self, big_choice, choice, muted, note, primary_button, quiet_button, semibold, title, BigChoice,
};
use super::{short_bytes, short_mb, DistroSmithApp, Flow, Job, Screen, DEMO_ISO};
use crate::backend::relaunch_elevated;
use crate::model::{format_bytes, is_known_distro_folder, ActionLog, BootMode};

const MAX_WIDTH: f32 = 860.0;

fn accent(flow: Flow) -> Color32 {
    match flow {
        Flow::Install => theme::TEAL,
        Flow::Remove => theme::YELLOW,
        Flow::GiveBack => theme::BLUE,
    }
}

impl DistroSmithApp {
    pub(super) fn ui(&mut self, ctx: &egui::Context) {
        self.poll_background(ctx);

        // Closing now would stop a partition change halfway.
        if self.screen == Screen::Running && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }

        let panel = |top, bottom| {
            egui::Frame::new().fill(theme::GROUND).inner_margin(Margin {
                left: 28,
                right: 28,
                top,
                bottom,
            })
        };
        egui::TopBottomPanel::top("header")
            .frame(panel(16, 8))
            .show_separator_line(false)
            .show(ctx, |ui| column(ui, |ui| self.header(ui)));
        egui::TopBottomPanel::bottom("actions")
            .frame(panel(12, 20))
            .show_separator_line(false)
            .show(ctx, |ui| column(ui, |ui| self.actions(ctx, ui)));
        egui::CentralPanel::default()
            .frame(panel(8, 0))
            .show(ctx, |ui| {
                // A separate scroll position for each screen, so each one starts at the top.
                egui::ScrollArea::vertical()
                    .id_salt(format!("{:?}", self.screen))
                    .auto_shrink([false, false])
                    .show(ui, |ui| column(ui, |ui| self.body(ctx, ui)));
            });
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.set_min_height(44.0);
            if let Some(logo) = &self.logo {
                ui.image((logo.id(), vec2(36.0, 36.0)));
            }
            ui.label(RichText::new("DistroSmith").font(semibold(19.0)));
            if self.demo_mode {
                ui.label(RichText::new("Demo Mode: made-up data").color(theme::YELLOW));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if matches!(self.screen, Screen::Step(..)) && quiet_button(ui, "Start over").clicked()
                {
                    self.go_home();
                }
            });
        });
    }

    fn body(&mut self, ctx: &egui::Context, ui: &mut Ui) {
        match self.screen {
            Screen::Home => self.home(ctx, ui),
            Screen::Running => self.running(ui),
            Screen::Result => self.result(ui),
            Screen::Step(flow, step) => {
                step_indicator(ui, flow, step);
                ui.add_space(12.0);
                if !self.scan_is_current() {
                    title(ui, "Looking at your drives");
                    ui.horizontal(|ui| {
                        ui.spinner();
                        muted(ui, "This usually takes a few seconds.");
                    });
                } else if !self.report.is_admin {
                    self.needs_admin(ctx, ui);
                } else if step == flow.review_step() {
                    self.review(ui);
                } else {
                    match (flow, step) {
                        (Flow::Install, 0) => self.choose_iso(ui),
                        (Flow::Install, _) => self.choose_install_drive(ui),
                        (Flow::Remove, 0) => self.choose_system(ctx, ui),
                        (Flow::Remove, _) => self.choose_partitions(ui),
                        (Flow::GiveBack, _) => self.choose_give_back_drive(ui),
                    }
                }
            }
        }
        ui.add_space(16.0);
    }

    fn actions(&mut self, ctx: &egui::Context, ui: &mut Ui) {
        match self.screen {
            Screen::Home => {
                ui.horizontal_wrapped(|ui| {
                    if quiet_button(ui, "Give live system space back").clicked() {
                        self.start(Flow::GiveBack);
                    }
                    if self.is_scanning {
                        ui.spinner();
                        muted(ui, "Scanning");
                    } else if quiet_button(ui, "Scan again").clicked() {
                        self.notice = None;
                        self.refresh_scan(ctx);
                    }
                    let mut demo = self.demo_mode;
                    if ui
                        .checkbox(&mut demo, "Demo Mode")
                        .on_hover_text("Explore the app with made-up data. Nothing on your PC changes.")
                        .changed()
                    {
                        self.set_demo_mode(ctx, demo);
                    }
                });
            }
            Screen::Step(flow, step) => {
                let review = step == flow.review_step();
                let label = match (review, flow) {
                    (false, _) => "Continue",
                    (_, Flow::Install) => "Create live system",
                    (_, Flow::Remove) => "Remove Linux",
                    (_, Flow::GiveBack) => "Give the space back",
                };
                ui.horizontal(|ui| {
                    if quiet_button(ui, "Back").clicked() {
                        self.back();
                        return;
                    }
                    if primary_button(ui, self.can_continue(), label, accent(flow)).clicked() {
                        self.advance(ctx);
                    }
                });
            }
            Screen::Running => muted(ui, "Keep this window open and don't turn off your PC."),
            Screen::Result => {
                let Some(outcome) = &self.outcome else {
                    self.go_home();
                    return;
                };
                let flow = outcome.job.flow();
                let offer_give_back = flow == Flow::Install && !outcome.succeeded();
                ui.horizontal(|ui| {
                    if offer_give_back && quiet_button(ui, "Give the space back").clicked() {
                        self.start(Flow::GiveBack);
                        return;
                    }
                    if primary_button(ui, true, "Finish", accent(flow)).clicked() {
                        self.go_home();
                    }
                });
            }
        }
    }

    // ---- Screens ----

    fn home(&mut self, ctx: &egui::Context, ui: &mut Ui) {
        ui.add_space(12.0);
        ui.label(RichText::new("What do you want to do with Linux?").font(semibold(34.0)));
        ui.add_space(12.0);

        let gap = 20.0;
        let size = vec2((ui.available_width() - gap) / 2.0, 226.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let install = BigChoice {
                fill: theme::TEAL,
                ink: theme::ON_TEAL,
                plus: true,
                name: "Try or install it",
                detail: "Start Linux from a small piece of your own drive. You don't need a USB stick.",
            };
            let remove = BigChoice {
                fill: theme::YELLOW,
                ink: theme::ON_YELLOW,
                plus: false,
                name: "Remove it",
                detail: "Delete the partition, its boot files and its boot menu entry, then start Windows first again.",
            };
            if big_choice(ui, size, &install) {
                self.start(Flow::Install);
            }
            if big_choice(ui, size, &remove) {
                self.start(Flow::Remove);
            }
        });
        ui.add_space(12.0);
        muted(
            ui,
            "You always see a preview first. Nothing changes until you type a confirmation.",
        );
        ui.add_space(4.0);

        if let Some(text) = self.notice.clone() {
            note(ui, theme::FAILED, |ui| {
                ui.label(text);
            });
        }
        if !self.scan_is_current() {
            return;
        }
        if !self.report.is_admin {
            note(ui, theme::YELLOW, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(44.0);
                    ui.label("Windows only allows these changes as administrator.");
                    self.relaunch_button(ctx, ui);
                });
            });
            return;
        }
        if self.live_system_exists() {
            note(ui, theme::BLUE, |ui| {
                ui.label("A live system is on this PC. When you're finished with it, give its space back.");
            });
        }
        if !self.report.is_demo {
            for warning in &self.report.warnings {
                note(ui, theme::YELLOW, |ui| {
                    ui.label(warning);
                });
            }
        }
    }

    fn relaunch_button(&mut self, ctx: &egui::Context, ui: &mut Ui) {
        if primary_button(ui, true, "Restart as administrator", theme::YELLOW).clicked() {
            match relaunch_elevated() {
                Ok(()) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    std::process::exit(0);
                }
                Err(err) => self.notice = Some(err),
            }
        }
    }

    fn needs_admin(&mut self, ctx: &egui::Context, ui: &mut Ui) {
        title(ui, "Administrator rights are needed");
        muted(
            ui,
            "Windows only shows and changes boot settings for an administrator. DistroSmith will \
             close and open again, and Windows will ask for your permission.",
        );
        ui.add_space(8.0);
        self.relaunch_button(ctx, ui);
        if let Some(text) = self.notice.clone() {
            note(ui, theme::FAILED, |ui| {
                ui.label(text);
            });
        }
    }

    fn choose_iso(&mut self, ui: &mut Ui) {
        title(ui, "Choose your Linux download");
        muted(
            ui,
            "Pick the .iso file. Ubuntu-style downloads work, and Kubuntu has been tested from \
             start to finish.",
        );
        ui.add_space(8.0);
        let picked = !self.iso_path.is_empty();
        let name = if picked {
            file_name(&self.iso_path)
        } else {
            "Browse for an .iso file".to_string()
        };
        let detail = if picked {
            format!("{}\nClick to choose a different file", self.iso_path)
        } else {
            "It's the file you downloaded from the Linux website".to_string()
        };
        if choice(ui, picked, true, theme::TEAL, &name, &detail) {
            if self.demo_mode {
                self.set_iso(DEMO_ISO.to_string());
            } else if let Some(path) = rfd::FileDialog::new()
                .add_filter("Linux ISO", &["iso"])
                .pick_file()
            {
                self.set_iso(path.to_string_lossy().to_string());
            }
        }
    }

    fn choose_install_drive(&mut self, ui: &mut Ui) {
        title(
            ui,
            &format!("Which drive can spare {}?", short_mb(self.needed_mb())),
        );
        muted(
            ui,
            "This space only starts Linux. Installing it needs more free space of its own.",
        );
        ui.add_space(8.0);
        if self.live_system_exists() {
            note(ui, theme::YELLOW, |ui| {
                ui.label("There is already a live system on this PC. Give its space back first, so you don't end up with two.");
            });
        }
        if !self.shrink_limits_known() {
            ui.horizontal(|ui| {
                ui.spinner();
                muted(ui, "Checking how much space each drive can spare. This takes a few seconds.");
            });
            return;
        }
        let drives = self.windows_drives();
        if drives.is_empty() {
            note(ui, theme::YELLOW, |ui| {
                ui.label("No Windows (NTFS) drive was found that can be made smaller.");
            });
        }
        for v in &drives {
            let fits = self.fits(v);
            let detail = if fits {
                format!("{} free", short_bytes(v.free_bytes))
            } else {
                format!(
                    "Windows can only free up {} here",
                    short_bytes(v.max_shrink_bytes)
                )
            };
            let selected = fits && self.source_drive.as_ref() == Some(&v.drive_letter);
            if choice(ui, selected, fits, theme::TEAL, &drive_name(v), &detail) {
                self.source_drive = Some(v.drive_letter.clone());
            }
        }

        ui.collapsing("Advanced: sizes", |ui| {
            ui.spacing_mut().slider_width = 220.0;
            ui.spacing_mut().interact_size.y = 36.0; // As tall as the value box, so they line up.
            ui.add(
                egui::Slider::new(&mut self.boot_part_mb, 1024..=4096)
                    .step_by(256.0)
                    .suffix(" MB")
                    .text("LIVE_BOOT"),
            );
            ui.add(
                egui::Slider::new(&mut self.data_part_mb, 4096..=32768)
                    .step_by(512.0)
                    .suffix(" MB")
                    .text("LIVE_DATA"),
            );
            if ui
                .checkbox(
                    &mut self.copy_full_iso_to_data,
                    "Also copy the .iso itself, which some installers need when offline",
                )
                .changed()
            {
                self.auto_size_data_part();
            }
        });
    }

    fn choose_system(&mut self, ctx: &egui::Context, ui: &mut Ui) {
        let systems = self.removable_systems();
        if systems.is_empty() {
            title(ui, "No Linux boot files were found");
            if self.report.boot_mode == BootMode::LegacyBios {
                muted(
                    ui,
                    "This PC starts in the older BIOS mode. DistroSmith can only clean up UEFI PCs.",
                );
            } else if self.linux_partitions().is_empty() {
                muted(ui, "There is no Linux partition either, so there's nothing to remove.");
            } else {
                muted(
                    ui,
                    "There is still a Linux partition, but no boot files. You can delete that \
                     partition in Windows Disk Management.",
                );
            }
            for warning in &self.report.warnings {
                note(ui, theme::YELLOW, |ui| {
                    ui.label(warning);
                });
            }
            ui.add_space(8.0);
            if quiet_button(ui, "Scan again").clicked() {
                self.refresh_scan(ctx);
            }
            return;
        }

        let all_known = systems
            .iter()
            .all(|e| is_known_distro_folder(&e.folder_name));
        title(
            ui,
            &match (all_known, systems.len()) {
                (true, 1) => "We found one Linux system".to_string(),
                (true, n) => format!("We found {n} Linux systems"),
                (false, _) => "Which one do you want to remove?".to_string(),
            },
        );
        ui.add_space(8.0);
        for entry in &systems {
            let entries = self.matching_firmware_ids(&entry.folder_name).len();
            let leftovers = format!(
                "Boot folder EFI\\{} ({}), {} boot menu {}",
                entry.folder_name,
                format_bytes(entry.size_bytes),
                entries,
                if entries == 1 { "entry" } else { "entries" }
            );
            let detail = if !is_known_distro_folder(&entry.folder_name) {
                format!("{leftovers}\nDistroSmith doesn't recognise this one. Only pick it if you know it belongs to Linux.")
            } else if entry.folder_name.eq_ignore_ascii_case("ubuntu") {
                format!("{leftovers}\nKubuntu and similar systems also appear under this name.")
            } else {
                leftovers
            };
            let selected = self.efi_folder.as_ref() == Some(&entry.folder_name);
            if choice(ui, selected, true, theme::YELLOW, &entry.display_name, &detail) {
                self.select_system(entry);
            }
        }
        muted(
            ui,
            "Windows, recovery and PC maker files are locked, so they aren't listed.",
        );
    }

    fn choose_partitions(&mut self, ui: &mut Ui) {
        let partitions = self.linux_partitions();
        match partitions.as_slice() {
            [] => {
                title(ui, "There is no Linux partition left");
                muted(
                    ui,
                    "Only the leftover boot files and boot menu entry will be removed.",
                );
            }
            [only] => title(
                ui,
                &format!("Also erase the {} partition?", short_bytes(only.size_bytes)),
            ),
            _ => title(ui, "Which Linux partitions should be erased?"),
        }
        if !partitions.is_empty() {
            muted(
                ui,
                "Boot files and the boot menu entry are always removed. Your Linux files are on \
                 the partition and aren't backed up.",
            );
            if partitions.len() > 1 {
                muted(
                    ui,
                    "You can pick more than one. If you have several Linux systems, check the sizes to find the right partition.",
                );
            }
        }
        ui.add_space(8.0);
        for p in &partitions {
            let size = short_bytes(p.size_bytes);
            let name = if partitions.len() == 1 {
                "Yes, erase it".to_string()
            } else {
                format!("Erase {size}")
            };
            let detail = format!(
                "Frees {size} and deletes everything on disk {}, partition {}",
                p.disk_number, p.partition_number
            );
            let selected = self.partitions.contains(&super::target_of(p));
            if choice(ui, selected, true, theme::YELLOW, &name, &detail) {
                self.toggle_partition(p);
            }
        }
        if !partitions.is_empty()
            && choice(
                ui,
                self.keep_partitions,
                true,
                theme::YELLOW,
                "No, only clean up booting",
                "Keeps your Linux files, but Linux won't start anymore",
            )
        {
            self.keep_all_partitions();
        }

        ui.collapsing("Advanced: boot menu", |ui| {
            for fw in self.report.firmware_entries.iter().filter(|f| !f.is_protected) {
                let mut on = self.firmware_ids.contains(&fw.identifier);
                let label = format!("Delete the \"{}\" entry", fw.description);
                if ui
                    .checkbox(&mut on, label)
                    .on_hover_text(fw.path.as_deref().unwrap_or(&fw.identifier))
                    .changed()
                {
                    if on {
                        self.firmware_ids.insert(fw.identifier.clone());
                    } else {
                        self.firmware_ids.remove(&fw.identifier);
                    }
                }
            }
            ui.checkbox(&mut self.restore_windows_first, "Put Windows Boot Manager first");
        });
    }

    fn choose_give_back_drive(&mut self, ui: &mut Ui) {
        title(ui, "Which drive did the space come from?");
        muted(
            ui,
            "The temporary live partitions are deleted, and all unallocated space directly after \
             this drive is added to it. If you set space aside there for Linux, it's included.",
        );
        ui.add_space(8.0);
        for v in &self.windows_drives() {
            let selected = self.source_drive.as_ref() == Some(&v.drive_letter);
            let detail = format!("{} free", short_bytes(v.free_bytes));
            if choice(ui, selected, true, theme::BLUE, &drive_name(v), &detail) {
                self.source_drive = Some(v.drive_letter.clone());
            }
        }
    }

    fn review(&mut self, ui: &mut Ui) {
        let Some(job) = self.job.clone() else {
            title(ui, "Something changed");
            muted(ui, "Go back and choose again.");
            return;
        };
        title(ui, "Here is exactly what will happen");
        ui.add_space(4.0);
        for step in job.steps() {
            plan_row(ui, "Planned", theme::MUTED, &step);
        }
        ui.add_space(8.0);
        match &job {
            Job::Install(plan) => muted(ui, &format!("From {}", plan.iso_path)),
            Job::Remove { plan, .. } => muted(ui, &format!("Backup goes to {}", plan.backup_dir)),
            Job::GiveBack { .. } => {}
        }
        muted(
            ui,
            "Save your important files somewhere else first. If this PC uses BitLocker, have your recovery key ready.",
        );
        ui.add_space(8.0);
        let label = ui
            .horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let label = ui.label("Type");
                ui.label(RichText::new(job.confirm_word()).font(semibold(15.0)));
                ui.label("to make these changes");
                label
            })
            .inner;
        ui.add(
            egui::TextEdit::singleline(&mut self.confirm_text)
                .desired_width(280.0)
                .margin(Margin::symmetric(12, 10)),
        )
        .labelled_by(label.id);
        ui.add_space(8.0);
        ui.collapsing("Technical details", |ui| {
            for log in job.simulate() {
                let detail = log.detail.trim_start_matches("[DRY RUN] ");
                ui.label(RichText::new(format!("{}: {detail}", log.step)).size(13.0));
            }
        });
    }

    fn running(&mut self, ui: &mut Ui) {
        ui.add_space(12.0);
        title(ui, "Making the changes");
        ui.horizontal(|ui| {
            ui.spinner();
            muted(
                ui,
                match self.job.as_ref().map(Job::flow) {
                    Some(Flow::Install) => "Copying the Linux files can take several minutes.",
                    _ => "This usually takes less than a minute.",
                },
            );
        });
        ui.add_space(8.0);
        if let Some(job) = &self.job {
            for step in job.steps() {
                plan_row(ui, "To do", theme::MUTED, &step);
            }
        }
    }

    fn result(&mut self, ui: &mut Ui) {
        let Some(outcome) = &self.outcome else { return };
        ui.add_space(12.0);
        title(ui, outcome.title());
        let color = match (outcome.was_demo, outcome.succeeded()) {
            (true, _) => theme::MUTED,
            (_, true) => theme::DONE,
            (_, false) => theme::FAILED,
        };
        ui.label(RichText::new(outcome.message()).size(17.0).color(color));
        ui.add_space(8.0);
        if outcome.succeeded() {
            let state = if outcome.was_demo { "Demo" } else { "Done" };
            for step in outcome.job.steps() {
                plan_row(ui, state, theme::DONE, &step);
            }
            ui.add_space(8.0);
            ui.collapsing("Technical details", |ui| {
                log_rows(ui, &outcome.logs, outcome.was_demo)
            });
        } else {
            log_rows(ui, &outcome.logs, outcome.was_demo);
        }
    }
}

// ---- Small shared pieces ----

/// Keeps the content readable and centred when the window is wide.
fn column(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let mut rect = ui.available_rect_before_wrap();
    let spare = (rect.width() - MAX_WIDTH).max(0.0);
    rect.min.x += spare / 2.0;
    rect.max.x -= spare / 2.0;
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect), add);
}

fn step_indicator(ui: &mut Ui, flow: Flow, current: usize) {
    ui.horizontal(|ui| {
        ui.set_min_height(22.0);
        for (i, name) in flow.steps().iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
            let dot = if i <= current {
                accent(flow)
            } else {
                theme::BORDER_STRONG
            };
            ui.painter().rect_filled(rect, 3.0, dot);
            let color = if i == current { theme::TEXT } else { theme::MUTED };
            ui.label(RichText::new(*name).color(color));
            ui.add_space(12.0);
        }
    });
}

fn plan_row(ui: &mut Ui, state: &str, color: Color32, text: &str) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(vec2(64.0, 20.0), Layout::left_to_right(Align::Min), |ui| {
            ui.set_min_width(64.0);
            ui.label(RichText::new(state).color(color));
        });
        ui.add(egui::Label::new(text).wrap());
    });
    let y = ui.cursor().top() - 2.0;
    let x = ui.max_rect().x_range();
    ui.painter().hline(x, y, egui::Stroke::new(1.0_f32, theme::BORDER));
    ui.add_space(4.0);
}

/// The full record of what ran. Selectable, so it can be copied into a bug report.
fn log_rows(ui: &mut Ui, logs: &[ActionLog], was_demo: bool) {
    for log in logs {
        let (state, color) = if was_demo {
            ("Demo", theme::DONE)
        } else if log.success {
            ("Done", theme::DONE)
        } else {
            ("Failed", theme::FAILED)
        };
        ui.add(egui::Label::new(RichText::new(format!("{state}: {}", log.step)).color(color)).wrap());
        if !log.detail.is_empty() {
            ui.add(
                egui::Label::new(RichText::new(log.detail.trim_start_matches("[DRY RUN] ")).size(13.0).color(theme::MUTED))
                    .wrap()
                    .selectable(true),
            );
        }
        ui.add_space(4.0);
    }
}

fn drive_name(v: &crate::model::ShrinkableVolume) -> String {
    if v.label.is_empty() {
        v.drive_letter.clone()
    } else {
        format!("{} {}", v.drive_letter, v.label)
    }
}

fn file_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}
