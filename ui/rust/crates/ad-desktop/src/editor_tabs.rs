use eframe::egui;
use uuid::Uuid;

pub(super) struct Tab<'a> {
    pub id: Uuid,
    pub title: &'a str,
    pub dirty: bool,
}

pub(super) enum Action {
    Select(Uuid),
    Close(Uuid),
    Dock(Uuid),
    Drop(TabDrop),
}

pub(super) struct TabDrop {
    pub id: Uuid,
    pub attached: bool,
    position: egui::Pos2,
    origin: egui::Rect,
}

#[derive(Debug, PartialEq)]
pub(super) enum Destination {
    TabBar { before: Option<Uuid> },
    NewWindow(egui::Pos2),
}

pub(super) struct Strip {
    bounds: egui::Rect,
    centers: Vec<(Uuid, f32)>,
}

impl TabDrop {
    pub fn destination(&self, strip: Option<&Strip>) -> Option<Destination> {
        let outside_origin = !self.origin.contains(self.position);
        if self.attached || outside_origin {
            if let Some(strip) = strip.filter(|strip| strip.bounds.contains(self.position)) {
                let before = strip
                    .centers
                    .iter()
                    .find(|(id, x)| *id != self.id && *x > self.position.x)
                    .map(|(id, _)| *id);
                return Some(Destination::TabBar { before });
            }
        }
        (self.attached && outside_origin).then_some(Destination::NewWindow(self.position))
    }
}

#[derive(Clone, Copy)]
struct WindowCoordinates {
    client_origin: egui::Pos2,
    outer: egui::Rect,
    scale: f32,
}

impl WindowCoordinates {
    fn read(ctx: &egui::Context) -> Option<Self> {
        let (inner, outer, minimized) = ctx.input(|i| {
            let viewport = i.viewport();
            (viewport.inner_rect, viewport.outer_rect, viewport.minimized)
        });
        let (inner, outer) = (inner?, outer?);
        let scale = ctx.pixels_per_point();
        // Compare both windows in physical screen pixels, including at a DPI boundary.
        if minimized == Some(true)
            || !inner.is_finite()
            || !outer.is_finite()
            || !scale.is_finite()
            || scale <= 0.0
        {
            return None;
        }
        Some(Self {
            client_origin: inner.min * scale,
            outer: egui::Rect::from_min_max(outer.min * scale, outer.max * scale),
            scale,
        })
    }

    fn point(self, local: egui::Pos2) -> egui::Pos2 {
        self.client_origin + local.to_vec2() * self.scale
    }
}

pub(super) fn show(
    ctx: &egui::Context,
    tabs: &[Tab<'_>],
    active: Option<Uuid>,
    attached: bool,
    enabled: bool,
    reveal_active: bool,
) -> (Option<Strip>, Option<Action>) {
    let coordinates = WindowCoordinates::read(ctx);
    let mut action = None;
    let mut centers = Vec::new();
    let mut strip_bounds = None;
    egui::TopBottomPanel::top("editor-tabs").show(ctx, |ui| {
        let strip = egui::ScrollArea::horizontal()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    ui.horizontal(|ui| {
                        if tabs.is_empty() {
                            ui.label("Drop a tab here");
                        }
                        for tab in tabs {
                            let name = tab.title.rsplit(['/', '\\']).next().unwrap_or(tab.title);
                            let label = if tab.dirty {
                                format!("● {name}")
                            } else {
                                name.to_owned()
                            };
                            let selected = active == Some(tab.id);
                            let visuals = ui.visuals();
                            let background = if selected {
                                visuals.selection.bg_fill
                            } else {
                                visuals.widgets.inactive.weak_bg_fill
                            };
                            let border = visuals.widgets.inactive.bg_stroke;
                            let group = egui::Frame::new()
                                .fill(background)
                                .stroke(border)
                                .corner_radius(4)
                                .show(ui, |ui| {
                                    ui.push_id(tab.id, |ui| {
                                        ui.spacing_mut().item_spacing.x = 0.0;
                                        ui.horizontal(|ui| {
                                            let response = ui
                                                .add_sized(
                                                    [
                                                        ui.available_width().clamp(72.0, 180.0),
                                                        ui.spacing().interact_size.y,
                                                    ],
                                                    egui::Button::new(label)
                                                        .frame(false)
                                                        .sense(egui::Sense::click_and_drag())
                                                        .truncate(),
                                                )
                                                .on_hover_text(tab.title)
                                                .on_hover_cursor(egui::CursorIcon::Grab);
                                            if reveal_active && active == Some(tab.id) {
                                                response.scroll_to_me(None);
                                            }
                                            if response.dragged_by(egui::PointerButton::Primary) {
                                                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                                            }
                                            if response
                                                .drag_stopped_by(egui::PointerButton::Primary)
                                            {
                                                if let (Some(coordinates), Some(pos)) =
                                                    (coordinates, response.interact_pointer_pos())
                                                {
                                                    action = Some(Action::Drop(TabDrop {
                                                        id: tab.id,
                                                        attached,
                                                        position: coordinates.point(pos),
                                                        origin: coordinates.outer,
                                                    }));
                                                }
                                            } else if response.clicked() {
                                                action = Some(Action::Select(tab.id));
                                            }
                                            if !attached {
                                                response.context_menu(|ui| {
                                                    if ui.button("Move to editor").clicked() {
                                                        action = Some(Action::Dock(tab.id));
                                                        ui.close();
                                                    }
                                                });
                                            } else if ui
                                                .add_sized(
                                                    [22.0, ui.spacing().interact_size.y],
                                                    egui::Button::new("×").frame(false),
                                                )
                                                .on_hover_text("Close tab")
                                                .clicked()
                                            {
                                                action = Some(Action::Close(tab.id));
                                            }
                                        });
                                    });
                                });
                            if let Some(coordinates) = coordinates {
                                centers.push((
                                    tab.id,
                                    coordinates.point(group.response.rect.center()).x,
                                ));
                            }
                        }
                    });
                });
            });
        if let Some(coordinates) = coordinates.filter(|_| enabled) {
            strip_bounds = Some(egui::Rect::from_min_max(
                coordinates.point(strip.inner_rect.min),
                coordinates.point(strip.inner_rect.max),
            ));
        }
    });
    let strip = strip_bounds.map(|bounds| Strip { bounds, centers });
    (strip, action)
}

pub(super) fn place_new_window(ctx: &egui::Context, drop_position: egui::Pos2) -> bool {
    let Some(coordinates) = WindowCoordinates::read(ctx) else {
        return false;
    };
    let position = drop_position - egui::vec2(24.0, 18.0);
    #[cfg(windows)]
    let position = {
        use windows_sys::Win32::{
            Foundation::POINT,
            Graphics::Gdi::{
                GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
            },
        };
        let monitor = unsafe {
            MonitorFromPoint(
                POINT {
                    x: drop_position.x.round() as i32,
                    y: drop_position.y.round() as i32,
                },
                MONITOR_DEFAULTTONEAREST,
            )
        };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            let min = egui::pos2(info.rcWork.left as f32, info.rcWork.top as f32);
            let max = egui::pos2(info.rcWork.right as f32, info.rcWork.bottom as f32);
            position.clamp(min, (max - coordinates.outer.size()).max(min))
        } else {
            position
        }
    };
    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
        position / coordinates.scale,
    ));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Rect};

    #[test]
    fn primary_drag_reports_a_release_outside_the_viewport() {
        let ctx = egui::Context::default();
        let id = Uuid::from_u128(1);
        let tabs = [Tab {
            id,
            title: "test.txt",
            dirty: false,
        }];
        let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
        let client_origin = egui::vec2(100.0, 50.0);
        let frame = |events| {
            let mut raw = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let viewport = raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            viewport.inner_rect = Some(screen.translate(client_origin));
            viewport.outer_rect = Some(screen.translate(client_origin).expand(4.0));
            viewport.native_pixels_per_point = Some(1.5);
            let mut result = None;
            let _ = ctx.run(raw, |ctx| {
                result = Some(show(ctx, &tabs, Some(id), true, true, false));
            });
            result.unwrap()
        };
        let (strip, _) = frame(vec![]);
        let strip = strip.unwrap();
        let start = pos2(
            strip.bounds.left() / 1.5 - client_origin.x + 30.0,
            strip.bounds.center().y / 1.5 - client_origin.y,
        );
        let outside = pos2(450.0, 90.0);
        let mouse = |pos, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(vec![egui::Event::PointerMoved(start)]);
        assert!(frame(mouse(start, true)).1.is_none());
        assert!(frame(vec![egui::Event::PointerMoved(outside)]).1.is_none());
        let Some(Action::Drop(drop)) = frame(mouse(outside, false)).1 else {
            panic!("drag release did not reach the tab");
        };
        assert_eq!(drop.id, id);
        assert_eq!(
            drop.destination(Some(&strip)),
            Some(Destination::NewWindow((outside + client_origin) * 1.5,))
        );
    }

    #[test]
    fn drop_reorders_detaches_and_docks_using_screen_coordinates() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        let strip = Strip {
            bounds: Rect::from_min_max(pos2(0.0, 20.0), pos2(300.0, 60.0)),
            centers: vec![(a, 56.0), (b, 146.0)],
        };
        let mut drop = TabDrop {
            id: a,
            attached: true,
            position: pos2(184.0, 45.0),
            origin: Rect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 400.0)),
        };
        assert_eq!(
            drop.destination(Some(&strip)),
            Some(Destination::TabBar { before: None })
        );
        drop.position = pos2(20.0, 150.0);
        assert_eq!(drop.destination(Some(&strip)), None);
        drop.position = pos2(520.0, 100.0);
        assert_eq!(
            drop.destination(Some(&strip)),
            Some(Destination::NewWindow(drop.position))
        );

        drop.attached = false;
        drop.origin = Rect::from_min_max(pos2(510.0, 60.0), pos2(800.0, 400.0));
        drop.position = pos2(100.0, 45.0);
        assert_eq!(
            drop.destination(Some(&strip)),
            Some(Destination::TabBar { before: Some(b) })
        );
        drop.origin = Rect::from_min_max(pos2(90.0, 10.0), pos2(440.0, 330.0));
        assert_eq!(drop.destination(Some(&strip)), None);
    }
}
