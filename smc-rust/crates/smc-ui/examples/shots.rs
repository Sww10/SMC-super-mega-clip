//! cargo run -p smc-ui --example shots -- <output folder> [folder with clips]
//!
//! Opens the real window with throw-away settings, walks through every page and the whole Welcome
//! Setup, saves a picture (.ppm) of each, and checks that the choices reached the settings file.

use std::path::PathBuf;
use std::time::Duration;

use slint::ComponentHandle;
use smc_ui::{App, Ask, Kind, Library, LinkRow, Prefs, Setup, Sharing, Usage};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().ok_or("output folder?")?);
    std::fs::create_dir_all(&out)?;
    let file = out.join("settings.json");
    let _ = std::fs::remove_file(&file);

    smc_ui::choose_renderer()?;
    let app = App::new(file.clone())?;
    let clips = args.next().map_or(out.join("Clips"), PathBuf::from);
    let mut step = 0;
    let timer = slint::Timer::default();
    let a = app.clone();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(900), move || {
        let ui = &a.ui;
        let setup = ui.global::<Setup>();
        let shot = |name: &str| {
            let b = ui.window().take_snapshot().expect("snapshot");
            let mut ppm = format!("P6\n{} {}\n255\n", b.width(), b.height()).into_bytes();
            b.as_slice().iter().for_each(|p| ppm.extend([p.r, p.g, p.b]));
            std::fs::write(out.join(format!("{name}.ppm")), ppm).expect("write picture");
        };
        match step {
            0..=4 => {
                assert!(setup.get_open(), "a fresh start shows Welcome Setup");
                shot(&format!("setup{step}"));
                match step {
                    0 => setup.invoke_pick_theme(3),
                    1 => setup.set_quality(0),
                    2 => setup.set_length(4),
                    _ => {}
                }
                if step < 4 {
                    setup.set_step(step + 1);
                } else {
                    a.set_clips_folder(clips.clone());
                    setup.invoke_finish();
                    assert!(!setup.get_open(), "Finish closes it");
                    a.toast(Kind::Problem, "This is a problem", "and this says more about it");
                }
            }
            5 => {
                shot("sidebar");
                ui.invoke_go(0);
            }
            6..=9 => {} // pictures of the clips are being made
            10 => {
                shot("gallery");
                let l = ui.global::<Library>();
                l.invoke_switch_selecting();
                l.invoke_open(0);
                l.invoke_delete_selected();
            }
            11 => {
                shot("gallery-ask");
                ui.global::<Ask>().set_open(false);
                ui.global::<Library>().invoke_switch_selecting();
                ui.global::<Library>().invoke_menu(1, 900.0, 500.0);
            }
            12 => {
                shot("gallery-menu");
                ui.set_menu_for(-1);
                ui.invoke_go(1);
            }
            13 => {
                shot("capture");
                let p = ui.global::<Prefs>();
                p.invoke_pick_preset(1);
                p.invoke_volume(0, 40);
                p.invoke_volume_done();
                p.invoke_add_button();
                p.invoke_set_time(11, "1:10".into());
                p.invoke_open_tab(0);
            }
            14..=18 => {
                shot(&format!("settings{}", step - 14));
                ui.global::<Prefs>().invoke_open_tab((step - 13).min(4));
                if step == 18 {
                    ui.invoke_go(2);
                }
            }
            19 => {
                shot("share");
                let s = ui.global::<Sharing>();
                s.invoke_pick_service(1);
                s.invoke_type_webhook("https://example.com/".into());
                s.set_busy(true);
                s.set_doing("Hades II.mp4".into());
                s.set_step("GoFile · 81.2 MB".into());
                s.set_part(0.43);
                s.set_links(slint::ModelRc::new(slint::VecModel::from(vec![
                    LinkRow { name: "Hades II.mp4".into(), sub: "GoFile · Dec 12 · 09:40 PM".into(), link: "https://gofile.io/d/abc".into(), can_remove: true },
                    LinkRow { name: "Rocket League.mp4".into(), sub: "Discord channel · Dec 12 · 09:41 PM".into(), link: "".into(), can_remove: true },
                ])));
            }
            20 => {
                shot("share-busy");
                ui.invoke_go(3);
            }
            21 => {
                shot("stats");
                ui.global::<Usage>().invoke_pick_range(1);
                ui.global::<Usage>().set_cleaning(true);
            }
            22 => {
                shot("stats30");
                ui.invoke_go(-1);
            }
            23 => shot("closed"),
            _ => ui.invoke_close_window(),
        }
        step += 1;
    });
    app.run(false)?;
    let s = smc_store::Settings::load(&file).settings;
    assert_eq!((s.theme_id.as_str(), s.quality_preset.as_str()), (smc_core::theme::themes()[3].id, "balanced"));
    assert_eq!((s.audio_levels[2].percent, s.replay_slots[1].seconds), (40, 70));
    assert_eq!((s.share_service.as_str(), s.discord_webhook.as_str()), ("catbox", ""), "a wrong webhook is refused");
    assert_eq!((s.replay_seconds, s.setup_completed), (601, true));
    println!("all pages shown, choices saved");
    Ok(())
}
