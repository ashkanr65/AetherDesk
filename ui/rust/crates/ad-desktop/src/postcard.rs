use std::time::{Duration, Instant};

use eframe::egui::{self, Color32};

use crate::ui_icons::{self, Icon};

const PAPER: Color32 = Color32::from_rgb(243, 231, 210);
const INK: Color32 = Color32::from_rgb(48, 40, 31);
const POSTMARK: Color32 = Color32::from_rgb(113, 81, 50);
const ALARM: Color32 = Color32::from_rgb(113, 46, 38);
const WARNING_DURATION: Duration = Duration::from_millis(850);
const COUNTDOWN_SECONDS: u8 = 10;

#[derive(Default)]
pub struct Postcard {
    shield_clicks: u8,
    started: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Scene {
    Warning,
    Countdown(u8),
    Calculator,
}

fn scene(elapsed: Duration) -> (Scene, Option<Duration>) {
    let Some(countdown_elapsed) = elapsed.checked_sub(WARNING_DURATION) else {
        return (Scene::Warning, Some(WARNING_DURATION - elapsed));
    };
    let completed_seconds = countdown_elapsed.as_secs();
    if completed_seconds >= u64::from(COUNTDOWN_SECONDS) {
        return (Scene::Calculator, None);
    }

    let next_tick = Duration::from_secs(completed_seconds + 1);
    (
        Scene::Countdown(COUNTDOWN_SECONDS - completed_seconds as u8),
        Some(next_tick - countdown_elapsed),
    )
}

impl Postcard {
    pub fn click_shield(&mut self) {
        if self.started.is_none() {
            self.shield_clicks += 1;
            if self.shield_clicks == 5 {
                self.shield_clicks = 0;
                self.started = Some(Instant::now());
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        let Some(started) = self.started else { return };
        let (scene, next) = scene(started.elapsed());
        if let Some(next) = next {
            ctx.request_repaint_after(next);
        }

        let viewport = ctx.content_rect().shrink(8.0);
        if viewport.width() < 140.0 || viewport.height() < 75.0 {
            return;
        }

        let id = egui::Id::new("postcards-from-remote");
        let margin = 10.0;
        let width = (viewport.width() - 2.0 * margin).min(400.0);
        let dialog = egui::Modal::new(id)
            .area(
                egui::Modal::default_area(id)
                    .default_size(egui::vec2(width + 2.0 * margin, 230.0))
                    .constrain_to(viewport),
            )
            .frame(egui::Frame::popup(&ctx.style()).inner_margin(margin))
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.heading("Postcards from the Other Computer");

                // Size the paper independently of egui's previous modal size.
                // Keep the controls outside the scroll area at small window sizes.
                let spacing = ui.spacing();
                let button_height = spacing.interact_size.y.max(
                    ui.text_style_height(&egui::TextStyle::Button) + 2.0 * spacing.button_padding.y,
                );
                let paper_height = (viewport.height()
                    - ui.min_size().y
                    - button_height
                    - 2.0 * spacing.item_spacing.y
                    - 2.0 * margin
                    - 4.0)
                    .clamp(0.0, 168.0);
                if paper_height > 0.0 {
                    egui::ScrollArea::vertical()
                        .max_height(paper_height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Frame::new()
                                .fill(PAPER)
                                .corner_radius(4)
                                .inner_margin(12.0)
                                .show(ui, |ui| draw_paper(ui, scene));
                        });
                }

                ui.horizontal(|ui| {
                    let close = ui.button("Close");
                    crate::dialog::focus_on_open(ui, &close);
                    let replay =
                        scene == Scene::Calculator && ui.button("Replay postcard").clicked();
                    (close.clicked(), replay)
                })
                .inner
            });
        let (close, replay) = dialog.inner;
        if close || dialog.should_close() {
            self.started = None;
        } else if replay {
            self.started = Some(Instant::now());
            ctx.request_repaint();
        }
    }
}

fn draw_paper(ui: &mut egui::Ui, scene: Scene) {
    ui.set_width(ui.available_width());
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 36.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let (stamp, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
            ui.painter().rect(
                stamp,
                3,
                Color32::from_rgb(229, 213, 185),
                egui::Stroke::new(1.0_f32, POSTMARK),
                egui::StrokeKind::Inside,
            );
            ui_icons::draw(ui.painter(), stamp.shrink(8.0), Icon::Send, POSTMARK);
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("FROM THE REMOTE DESKTOP")
                        .small()
                        .color(POSTMARK),
                );
                ui.label(egui::RichText::new("Dear Local,").color(INK));
            });
        },
    );
    ui.separator();
    match scene {
        Scene::Warning => draw_warning(ui, None),
        Scene::Countdown(seconds) => draw_warning(ui, Some(seconds)),
        Scene::Calculator => draw_reveal(ui),
    }
}

fn draw_warning(ui: &mut egui::Ui, seconds: Option<u8>) {
    egui::Frame::new()
        .fill(Color32::from_rgb(231, 199, 175))
        .corner_radius(3)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Some(seconds) = seconds {
                    ui.label(
                        egui::RichText::new(seconds.to_string())
                            .monospace()
                            .size(30.0)
                            .color(ALARM),
                    );
                }
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new("CPU overclock warning")
                            .strong()
                            .color(ALARM),
                    );
                    ui.label(
                        egui::RichText::new(
                            "All cores are entering Emergency Turbo Mode. The fans are preparing for takeoff.",
                        )
                        .color(INK),
                    );
                });
            });
        });
}

fn draw_reveal(ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        egui::Frame::new()
            .fill(Color32::from_rgb(36, 35, 30))
            .corner_radius(4)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Calculator").small().color(PAPER));
                    ui.label(
                        egui::RichText::new("2 + 2 = 4")
                            .monospace()
                            .size(22.0)
                            .color(PAPER),
                    );
                });
            });
        ui.vertical(|ui| {
            ui.label(egui::RichText::new("I opened Calculator. Worth it.").color(INK));
            ui.label(egui::RichText::new("— Remote").color(POSTMARK));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_shield_clicks_start_the_postcard() {
        let mut postcard = Postcard::default();
        for _ in 0..4 {
            postcard.click_shield();
            assert!(postcard.started.is_none());
        }
        postcard.click_shield();
        let opened = postcard.started.expect("fifth click opens the postcard");
        postcard.click_shield();
        assert_eq!(postcard.started, Some(opened));

        postcard.started = None;
        postcard.click_shield();
        assert!(postcard.started.is_none());
    }

    #[test]
    fn warning_and_countdown_precede_the_calculator() {
        let ms = Duration::from_millis;
        assert_eq!(scene(ms(0)), (Scene::Warning, Some(ms(850))));
        assert_eq!(scene(ms(849)), (Scene::Warning, Some(ms(1))));

        for seconds in (1..=10).rev() {
            let start = 850 + u64::from(10 - seconds) * 1_000;
            let expected = Scene::Countdown(seconds);
            assert_eq!(scene(ms(start)), (expected, Some(ms(1_000))));
            assert_eq!(scene(ms(start + 999)), (expected, Some(ms(1))));
        }

        assert_eq!(scene(ms(10_850)), (Scene::Calculator, None));
    }

    #[test]
    fn postcard_fits_and_stays_interactive_after_fifth_click() {
        for (size, font) in [
            (egui::vec2(1000.0, 590.0), 14.0),
            (egui::vec2(270.0, 180.0), 22.0),
        ] {
            let ctx = egui::Context::default();
            ctx.style_mut(|style| {
                for kind in [
                    egui::TextStyle::Body,
                    egui::TextStyle::Button,
                    egui::TextStyle::Heading,
                ] {
                    style
                        .text_styles
                        .insert(kind, egui::FontId::proportional(font));
                }
            });
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut postcard = Postcard::default();
            let shield = egui::pos2(13.0, 15.0);
            let mut time = 0.0;
            let mut frame = |postcard: &mut Postcard, events| {
                time += 1.0 / 60.0;
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::TopBottomPanel::top("toolbar")
                            .exact_height(47.0)
                            .show(ctx, |ui| {
                                let (_, shield) = ui.allocate_exact_size(
                                    egui::vec2(26.0, 30.0),
                                    egui::Sense::CLICK,
                                );
                                if shield.clicked_by(egui::PointerButton::Primary) {
                                    postcard.click_shield();
                                }
                            });
                        egui::CentralPanel::default().show(ctx, |ui| {
                            ui.label("Workspace");
                        });
                        postcard.show(ctx);
                    },
                );
                let close = output.shapes.iter().find_map(|clipped| {
                    let egui::epaint::Shape::Text(text) = &clipped.shape else {
                        return None;
                    };
                    let pos = text.visual_bounding_rect().center();
                    (text.galley.text() == "Close" && clipped.clip_rect.contains(pos))
                        .then_some(pos)
                });
                (
                    ctx.memory(|memory| memory.area_rect("postcards-from-remote")),
                    close,
                )
            };
            let mouse = |pos, pressed| {
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            };

            frame(&mut postcard, vec![]);
            for click in 1..=5 {
                frame(&mut postcard, mouse(shield, true));
                let (dialog, _) = frame(&mut postcard, mouse(shield, false));
                assert_eq!(dialog.is_some(), click == 5);
            }

            // Every scene must fit across repeated layout and hit-test passes,
            // including the larger content and controls after the reveal.
            for elapsed in [0, 900, 1900, 9_900, 10_900] {
                postcard.started = Some(Instant::now() - Duration::from_millis(elapsed));
                for pass in 0..6 {
                    let pointer = screen.center() + egui::vec2(0.0, pass as f32 * 7.0);
                    let bounds = frame(&mut postcard, vec![egui::Event::PointerMoved(pointer)])
                        .0
                        .expect("postcard stays visible");
                    assert!(
                        bounds.is_finite()
                            && screen.contains_rect(bounds)
                            && bounds.width() <= 424.0
                            && bounds.height() <= 250.0,
                        "postcard escaped its bounds at {elapsed} ms on {screen:?}: {bounds:?}"
                    );
                }
            }

            let (_, close) = frame(&mut postcard, vec![]);
            let close = close.expect("Close remains visible");
            frame(&mut postcard, mouse(close, true));
            frame(&mut postcard, mouse(close, false));
            assert!(postcard.started.is_none(), "Close dismisses the postcard");
        }
    }
}
