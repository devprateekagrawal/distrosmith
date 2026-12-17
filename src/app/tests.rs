//! Clicks through the real screens in Demo Mode. No test here can change this PC:
//! only `Job::execute` makes real changes, and it is never reached in Demo Mode.

use eframe::egui::{self, accesskit::Role};
use egui_kittest::{kittest::Queryable, Harness};

use super::*;

fn demo() -> Harness<'static, DistroSmithApp> {
    demo_with(|_| {})
}

/// Demo Mode with a changed scan. Build it up front, because finishing rescans.
fn demo_with(change: impl FnOnce(&mut ScanReport)) -> Harness<'static, DistroSmithApp> {
    let ctx = egui::Context::default();
    let mut app = DistroSmithApp::unscanned(&ctx);
    app.demo_mode = true;
    let mut report = demo_scan_report();
    change(&mut report);
    app.apply_report(report);

    let mut styled = false;
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 620.0))
        .build_state(
            move |ctx, app: &mut DistroSmithApp| {
                // Fonts are per context, so set them on the test's own one.
                if !styled {
                    theme::apply(ctx);
                    styled = true;
                    return;
                }
                app.ui(ctx);
            },
            app,
        );
    h.run_steps(3);
    h
}

fn click(h: &mut Harness<'_, DistroSmithApp>, label: &str) {
    h.get_by_role_and_label(Role::Button, label).click();
    h.run_steps(3);
}

fn type_word(h: &mut Harness<'_, DistroSmithApp>, word: &str) {
    h.state_mut().confirm_text.clear();
    h.get_by_role(Role::TextInput).focus();
    h.run_steps(2);
    h.get_by_role(Role::TextInput).type_text(word);
    h.run_steps(2);
    assert_eq!(h.state().confirm_text, word);
}

fn screen(h: &Harness<'_, DistroSmithApp>) -> Screen {
    h.state().screen
}

#[test]
fn install_flow_from_start_to_finish() {
    let mut h = demo();
    click(&mut h, "Try or install it");
    click(&mut h, "Continue");
    assert_eq!(screen(&h), Screen::Step(Flow::Install, 0), "needs an .iso first");

    click(&mut h, "Browse for an .iso file");
    click(&mut h, "Continue");
    h.get_by_label("Which drive can spare 9.5 GB?");
    assert_eq!(h.state().source_drive.as_deref(), Some("D:"));
    click(&mut h, "C: Windows");
    click(&mut h, "Continue");

    h.get_by_label("Shrink C: by 9.5 GB");
    type_word(&mut h, "install");
    click(&mut h, "Create live system");
    assert_eq!(screen(&h), Screen::Step(Flow::Install, 2), "wrong word");

    type_word(&mut h, "INSTALL");
    click(&mut h, "Create live system");
    assert_eq!(screen(&h), Screen::Result);
    h.get_by_label("This was Demo Mode, so nothing on your PC changed.");
    click(&mut h, "Finish");
    assert_eq!(screen(&h), Screen::Home);
}

#[test]
fn remove_flow_from_start_to_finish() {
    let mut h = demo();
    click(&mut h, "Remove it");
    h.get_by_label("We found one Linux system");
    assert!(h.query_by_label("Windows Boot Manager").is_none(), "locked");
    click(&mut h, "Continue");
    assert_eq!(screen(&h), Screen::Step(Flow::Remove, 0), "needs a choice");

    click(&mut h, "Ubuntu / Ubuntu-based (GRUB)");
    click(&mut h, "Continue");
    h.get_by_label("Also erase the 60 GB partition?");
    click(&mut h, "Continue");
    assert_eq!(screen(&h), Screen::Step(Flow::Remove, 1), "never erases by default");

    click(&mut h, "Yes, erase it");
    click(&mut h, "Continue");
    h.get_by_label("Delete the \"ubuntu\" boot menu entry");
    h.get_by_label("Erase the 60 GB Linux partition (disk 0, partition 3)");

    type_word(&mut h, "ubuntu");
    click(&mut h, "Remove Linux");
    assert_eq!(screen(&h), Screen::Result);
    assert!(h.state().efi_folder.is_none(), "choices are cleared afterwards");
}

#[test]
fn keeping_the_partition_never_plans_an_erase() {
    let mut h = demo();
    click(&mut h, "Remove it");
    click(&mut h, "Ubuntu / Ubuntu-based (GRUB)");
    click(&mut h, "Continue");
    click(&mut h, "Yes, erase it");
    click(&mut h, "No, only clean up booting");
    click(&mut h, "Continue");
    let Some(Job::Remove { plan, .. }) = &h.state().job else {
        panic!("expected a removal plan");
    };
    assert!(plan.partitions_to_delete.is_empty());
    assert!(plan.restore_windows_boot_first);
}

#[test]
fn going_back_drops_the_plan_and_the_typed_word() {
    let mut h = demo();
    click(&mut h, "Give live system space back");
    click(&mut h, "D: Data");
    click(&mut h, "Continue");
    type_word(&mut h, "REMOVE");
    click(&mut h, "Back");
    assert!(h.state().job.is_none());
    assert!(h.state().confirm_text.is_empty());
}

#[test]
fn give_space_back_from_start_to_finish() {
    let mut h = demo();
    click(&mut h, "Give live system space back");
    click(&mut h, "D: Data");
    click(&mut h, "Continue");
    type_word(&mut h, "REMOVE");
    click(&mut h, "Give the space back");
    assert_eq!(screen(&h), Screen::Result);
}

#[test]
fn drives_without_room_and_the_live_system_itself_are_not_usable() {
    let mut h = demo_with(|r| {
        r.shrinkable_volumes[0].max_shrink_bytes = 2 * 1024 * 1024 * 1024;
        let mut live = r.shrinkable_volumes[0].clone();
        live.drive_letter = "L:".to_string();
        live.label = "LIVE_DATA".to_string();
        live.max_shrink_bytes = u64::MAX;
        r.shrinkable_volumes.insert(0, live);
    });
    click(&mut h, "Try or install it");
    click(&mut h, "Browse for an .iso file");
    click(&mut h, "Continue");
    assert_eq!(h.state().source_drive.as_deref(), Some("C:"));
    assert!(h.query_by_label("L: LIVE_DATA").is_none());
    h.get_by_label("Windows can only free up 2 GB here");
}

#[test]
fn several_partitions_are_never_preselected() {
    let mut h = demo_with(|r| {
        let mut second = r.partitions[2].clone();
        second.partition_number = 4;
        second.size_bytes = 8 * 1024 * 1024 * 1024;
        r.partitions.push(second);
    });
    click(&mut h, "Remove it");
    click(&mut h, "Ubuntu / Ubuntu-based (GRUB)");
    click(&mut h, "Continue");
    assert!(!h.state().can_continue());
    click(&mut h, "Erase 8 GB");
    let picked: Vec<_> = h.state().partitions.iter().collect();
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].partition_number, 4);
}

#[test]
fn handles_no_partition_and_no_linux() {
    let mut h = demo_with(|r| r.partitions.retain(|p| !p.is_linux_candidate));
    click(&mut h, "Remove it");
    click(&mut h, "Ubuntu / Ubuntu-based (GRUB)");
    click(&mut h, "Continue");
    h.get_by_label("There is no Linux partition left");
    assert!(h.state().can_continue());

    let mut h = demo_with(|r| r.efi_entries.retain(|e| e.is_protected));
    click(&mut h, "Remove it");
    h.get_by_label("No Linux boot files were found");
    assert!(!h.state().can_continue());
}

#[test]
fn unrecognised_folders_are_not_called_linux() {
    let mut h = demo_with(|r| {
        r.efi_entries[2].folder_name = "mystery".to_string();
        r.efi_entries[2].display_name = "Bootloader (mystery)".to_string();
    });
    click(&mut h, "Remove it");
    h.get_by_label("Which one do you want to remove?");
}

#[test]
fn stops_without_admin_or_with_a_scan_from_the_other_mode() {
    let mut h = demo_with(|r| r.is_admin = false);
    click(&mut h, "Remove it");
    h.get_by_label("Administrator rights are needed");

    let mut h = demo();
    click(&mut h, "Remove it");
    click(&mut h, "Ubuntu / Ubuntu-based (GRUB)");
    assert!(h.state().can_continue());
    // Demo data is still loaded, but the app is in live mode: it must not go on.
    h.state_mut().demo_mode = false;
    assert!(!h.state().can_continue());
}

#[test]
fn a_failed_step_is_never_reported_as_success() {
    let log = |success| ActionLog {
        step: "Step".to_string(),
        success,
        detail: String::new(),
    };
    let mut outcome = Outcome {
        job: Job::GiveBack {
            drive: "D:".to_string(),
        },
        logs: vec![log(true), log(false)],
        was_demo: false,
    };
    assert_eq!(outcome.title(), "Not everything finished");
    outcome.logs.clear();
    assert!(!outcome.succeeded(), "no log means nothing is known to have worked");
    outcome.logs.push(log(true));
    assert_eq!(outcome.title(), "The space is back");
}

#[test]
fn sizes_follow_the_download() {
    let gb = 1024 * 1024 * 1024;
    assert_eq!(data_part_mb_for(4 * gb, true), 8704);
    assert_eq!(data_part_mb_for(4 * gb, false), 5120);
    assert_eq!(data_part_mb_for(0, false), 4096);
    assert_eq!(short_mb(9728), "9.5 GB");
    assert_eq!(short_bytes(60 * gb), "60 GB");
}

#[test]
fn drive_step_waits_for_the_shrink_check() {
    let mut h = demo();
    let (_tx, rx) = mpsc::channel();
    h.state_mut().shrink_check = ShrinkCheck::Running(rx);
    click(&mut h, "Try or install it");
    click(&mut h, "Browse for an .iso file");
    click(&mut h, "Continue");
    assert_eq!(screen(&h), Screen::Step(Flow::Install, 1));
    assert!(h.state().source_drive.is_none());
    assert!(h.query_by_role_and_label(Role::Button, "D: Data").is_none(), "no drives yet");
    click(&mut h, "Continue");
    assert_eq!(screen(&h), Screen::Step(Flow::Install, 1));

    // D: has plenty of free space, but Windows can't shrink it enough.
    h.state_mut().apply_shrink_limits(&[("D:".into(), 1024)]);
    h.run_steps(3);
    assert_eq!(h.state().source_drive.as_deref(), Some("C:"));
    click(&mut h, "Continue");
    assert_eq!(screen(&h), Screen::Step(Flow::Install, 2));
}

#[test]
fn only_installing_asks_for_the_shrink_check() {
    let mut h = demo();
    h.state_mut().shrink_check = ShrinkCheck::NotAsked;
    click(&mut h, "Remove it");
    assert!(matches!(h.state().shrink_check, ShrinkCheck::NotAsked));
}
