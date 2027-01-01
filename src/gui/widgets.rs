//! Shared launcher controls in logical pixels. Body coordinates exclude the fixed footer.
use super::typography::DisplayText;
use super::*;
pub const WHITE: Color32 = Color32::WHITE;
pub const BLACK: Color32 = Color32::BLACK;
pub const LINE: Color32 = Color32::from_gray(52);
pub fn shade(ui: &egui::Ui, r: Rect, alpha: u8) {
    ui.painter()
        .rect_filled(r, 0., Color32::from_black_alpha(alpha));
}
pub fn text(ui: &egui::Ui, x: f32, y: f32, value: impl AsRef<str>, size: f32, color: Color32) {
    ui.painter().display_text(
        pos2(x, y),
        Align2::LEFT_CENTER,
        value.as_ref(),
        FontId::proportional(size),
        color,
    );
}
pub fn border(ui: &egui::Ui, r: Rect, color: Color32) {
    ui.painter()
        .rect_stroke(r.shrink(0.5), 0., Stroke::new(1_f32, color));
}
pub fn draw_checkmark(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    painter.add(egui::Shape::line(
        vec![
            center + vec2(-0.42 * size, 0.02 * size),
            center + vec2(-0.10 * size, 0.36 * size),
            center + vec2(0.44 * size, -0.34 * size),
        ],
        Stroke::new(2.0_f32, color),
    ));
}
pub fn draw_close_x(painter: &egui::Painter, center: egui::Pos2, half: f32, color: Color32) {
    let stroke = Stroke::new(1.8_f32, color);
    painter.line_segment(
        [center + vec2(-half, -half), center + vec2(half, half)],
        stroke,
    );
    painter.line_segment(
        [center + vec2(half, -half), center + vec2(-half, half)],
        stroke,
    );
}
pub fn draw_pencil(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.4_f32, color);
    let body = vec![
        center + vec2(-4.5, 4.5),
        center + vec2(-4.0, 2.0),
        center + vec2(2.2, -4.2),
        center + vec2(4.2, -2.2),
        center + vec2(-2.0, 4.0),
    ];
    painter.add(egui::Shape::closed_line(body, stroke));
    painter.line_segment(
        [center + vec2(1.0, -3.0), center + vec2(3.0, -1.0)],
        stroke,
    );
}
pub fn icon_button(
    ui: &egui::Ui,
    r: Rect,
    key: impl std::hash::Hash,
    tooltip: &str,
    fg: Color32,
    draw: impl FnOnce(&egui::Painter, egui::Pos2, Color32),
) -> bool {
    let resp = hit(ui, r, key);
    let fill = if resp.hovered() { LINE } else { BLACK };
    ui.painter().rect_filled(r, 0., fill);
    border(ui, r, LINE);
    draw(ui.painter(), r.center(), fg);
    resp.on_hover_text(tooltip).clicked()
}
pub fn hit(ui: &egui::Ui, r: Rect, key: impl std::hash::Hash) -> egui::Response {
    ui.interact(r, ui.id().with(key), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}
pub fn button(ui: &egui::Ui, r: Rect, label: &str, red: bool) -> bool {
    let resp = hit(ui, r, (label, r.left() as i32, r.top() as i32));
    let fill = match (red, resp.hovered()) {
        (true, true) => accent_hover(),
        (true, false) => accent(),
        (false, true) => LINE,
        _ => BLACK,
    };
    ui.painter().rect_filled(r, 0., fill);
    if !red {
        border(ui, r, LINE);
    }
    ui.painter().display_text(
        r.center() - vec2(0., 1.),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(14.),
        WHITE,
    );
    resp.clicked()
}
pub fn input(
    ui: &mut egui::Ui,
    r: Rect,
    value: &mut String,
    hint: &str,
    id: impl std::hash::Hash,
) -> egui::Response {
    ui.painter().rect_filled(r, 0., BLACK);
    let mut child = ui.child_ui_with_id_source(
        r.shrink2(vec2(5., 0.)),
        egui::Layout::left_to_right(egui::Align::Center),
        id,
    );
    let res = child.add(
        egui::TextEdit::singleline(value)
            .frame(false)
            .font(FontId::proportional(14.))
            .desired_width(r.width() - 10.),
    );
    if value.is_empty() && !hint.is_empty() && !res.has_focus() {
        text(
            ui,
            r.left() + if hint.starts_with("Search") { 9. } else { 8. },
            r.center().y + 0.5,
            hint,
            14.,
            Color32::from_gray(132),
        );
    }
    border(ui, r, if res.has_focus() { accent() } else { LINE });
    res
}
pub fn search(ui: &mut egui::Ui, r: Rect, value: &mut String, hint: &str) {
    let res = input(
        ui,
        rect(r.left() + 30., r.top(), r.width() - 30., r.height()),
        value,
        hint,
        hint,
    );
    ui.painter()
        .rect_filled(rect(r.left(), r.top(), 32., r.height()), 0., BLACK);
    icon(
        ui,
        "filter",
        crate::gui::art::get("filter_inactive.png"),
        rect(r.left() + 10., r.center().y - 8., 16., 16.),
        MUTED,
    );
    border(ui, r, LINE);
    if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)) {
        res.request_focus();
    }
}
pub fn check(
    ui: &egui::Ui,
    x: f32,
    y: f32,
    label: &str,
    v: &mut bool,
    id: impl std::hash::Hash,
) -> bool {
    let r = rect(x, y - 9., 16., 18.);
    let response = hit(
        ui,
        rect(
            x,
            y - 11.,
            if label.is_empty() {
                21.
            } else {
                label.len() as f32 * 7. + 28.
            },
            22.,
        ),
        id,
    );
    if response.clicked() {
        *v = !*v;
    }
    shade(ui, r, 155);
    border(ui, r, if response.hovered() { WHITE } else { MUTED });
    if *v {
        ui.painter().add(egui::Shape::line(
            vec![pos2(x + 3., y), pos2(x + 7., y + 5.), pos2(x + 13., y - 5.)],
            Stroke::new(2_f32, WHITE),
        ));
    }
    text(ui, x + 24., y, label, 14., WHITE);
    response.clicked()
}
pub fn toolbar(ui: &mut egui::Ui) -> Rect {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 41.), Sense::hover());
    shade(ui, rect(r.left(), r.top(), r.width(), 40.), 128);
    r
}
pub fn scroll(ui: &mut egui::Ui) {
    let s = &mut ui.spacing_mut().scroll;
    s.floating = true;
    s.bar_width = 6.;
    s.floating_width = 6.;
    s.floating_allocated_width = 0.;
    s.dormant_handle_opacity = 0.7;
}
pub fn link(ui: &egui::Ui, x: f32, y: f32, label: &str, url: &str) {
    let r = ui.painter().display_text(
        pos2(x, y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.),
        accent_link(),
    );
    let resp = hit(ui, r, label);
    ui.painter()
        .hline(r.x_range(), r.bottom(), Stroke::new(1_f32, accent_link()));
    if resp.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}
pub fn json(name: &str) -> serde_json::Value {
    std::fs::read(Settings::appdata_dir().join(name))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
pub fn menu(ui: &mut egui::Ui, key: &str, r: Rect, items: &[&str]) -> Option<usize> {
    menu_enabled(ui, key, r, items, &[])
}
pub fn menu_enabled(
    ui: &mut egui::Ui,
    key: &str,
    r: Rect,
    items: &[&str],
    disabled: &[usize],
) -> Option<usize> {
    menu_with_marks(ui, key, r, items, disabled, &[])
}
pub fn choice_menu(
    ui: &mut egui::Ui,
    marked: &[usize],
    key: &str,
    r: Rect,
    items: &[&str],
) -> Option<usize> {
    menu_with_marks(ui, key, r, items, &[], marked)
}
fn menu_with_marks(
    ui: &mut egui::Ui,
    key: &str,
    r: Rect,
    items: &[&str],
    disabled: &[usize],
    marked: &[usize],
) -> Option<usize> {
    let mut result = None;
    egui::Area::new(egui::Id::new(key))
        .order(egui::Order::Foreground)
        .movable(false)
        .fixed_pos(r.min)
        .show(ui.ctx(), |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let (rect, _) = ui.allocate_exact_size(r.size(), Sense::hover());
            ui.painter().rect_filled(rect, 0., BLACK);
            let height = rect.height() / items.len() as f32;
            for (i, label) in items.iter().enumerate() {
                let row = Rect::from_min_size(
                    rect.min + vec2(0., height * i as f32),
                    vec2(rect.width(), height),
                );
                if disabled.contains(&i) {
                    text(ui, row.left() + 12., row.center().y, label, 14., MUTED);
                    ui.interact(row, ui.id().with(i), Sense::hover())
                        .on_hover_text("Unavailable in this build");
                    continue;
                }
                let res = hit(ui, row, i);
                if res.hovered() {
                    ui.painter().rect_filled(row, 0., LINE);
                }
                if marked.contains(&i) {
                    ui.painter()
                        .circle_filled(pos2(row.left() + 15., row.center().y), 3., WHITE);
                }
                if !marked.is_empty() && i + 2 == items.len() {
                    ui.painter()
                        .hline(row.x_range(), row.top(), Stroke::new(1_f32, LINE));
                }
                text(
                    ui,
                    row.left() + if marked.is_empty() { 12. } else { 33. },
                    row.center().y,
                    label,
                    14.,
                    TEXT,
                );
                if res.clicked() {
                    result = Some(i);
                }
            }
            border(ui, rect, LINE);
        });
    result
}
pub fn dismissed(ui: &egui::Ui, r: Rect) -> bool {
    ui.input(|i| {
        i.key_pressed(egui::Key::Escape)
            || (i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !r.contains(p)))
    })
}
pub fn tab(ui: &egui::Ui, x: f32, width: f32, label: &str, active: bool) -> bool {
    let r = rect(x, 78., width, 40.);
    let resp = hit(ui, r, ("tab", label));
    if active {
        ui.painter()
            .rect_filled(r, 0., Color32::from_rgba_premultiplied(207, 207, 207, 207));
    } else {
        shade(ui, r, if resp.hovered() { 170 } else { 102 });
    }
    ui.painter().display_text(
        r.center()
            - vec2(
                if matches!(label, "FAVORITES" | "RECENT" | "FRIENDS") {
                    0.
                } else {
                    1.
                },
                1.,
            ),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(if label == "ALL PARAMETERS" {
            14.
        } else if matches!(
            label,
            "MODS OPTIONS" | "LAUNCHER OPTIONS" | "BATTLEYE STATUS"
        ) {
            15.
        } else {
            16.
        }),
        if active { BLACK } else { TEXT },
    );
    resp.clicked()
}
