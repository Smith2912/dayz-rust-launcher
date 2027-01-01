//! The news list and expanded articles share one scroll position.
use super::typography::DisplayText;
use super::{widgets::*, *};
use egui::epaint::Shape;

pub(super) fn local_time(iso: &str) -> String {
    let nums: Vec<u16> = iso
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse().ok())
        .take(6)
        .collect();
    if nums.len() != 6 {
        return iso.to_owned();
    }
    let mut t = [nums[0], nums[1], 0, nums[2], nums[3], nums[4], nums[5], 0];
    if iso.ends_with('Z') {
        // SYSTEMTIME is eight consecutive WORDs. A null timezone requests the user's local zone.
        #[link(name = "kernel32")]
        extern "system" {
            fn SystemTimeToTzSpecificLocalTimeEx(
                zone: *const std::ffi::c_void,
                utc: *const u16,
                local: *mut u16,
            ) -> i32;
        }
        let utc = t;
        if unsafe {
            SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), utc.as_ptr(), t.as_mut_ptr())
        } == 0
        {
            t = utc;
        }
    }
    format!(
        "{}/{}/{} {}:{:02}:{:02} {}",
        t[1],
        t[3],
        t[0],
        (t[4] + 11) % 12 + 1,
        t[5],
        t[6],
        if t[4] < 12 { "AM" } else { "PM" }
    )
}

pub(super) fn mod_time(stamp: &str) -> String {
    let Some(ms) = stamp
        .strip_prefix("/Date(")
        .and_then(|s| s.split(['+', '-', ')']).next())
        .and_then(|s| s.parse::<u64>().ok())
    else {
        return stamp.to_owned();
    };
    let Some(ticks) = ms
        .checked_mul(10_000)
        .and_then(|n| n.checked_add(116444736000000000))
    else {
        return "–".into();
    };
    #[link(name = "kernel32")]
    extern "system" {
        fn FileTimeToSystemTime(file: *const u64, utc: *mut u16) -> i32;
    }
    let mut utc = [0u16; 8];
    // FILETIME is two little-endian DWORDs, SYSTEMTIME is eight WORDs.
    if unsafe { FileTimeToSystemTime(&ticks, utc.as_mut_ptr()) } == 0 {
        return "–".into();
    }
    let s = local_time(&format!(
        "{}-{}-{}T{}:{}:{}Z",
        utc[0], utc[1], utc[3], utc[4], utc[5], utc[6]
    ));
    if let Some((time, period)) = s.rsplit_once(' ') {
        if let Some((short, _)) = time.rsplit_once(':') {
            return format!("{short} {period}");
        }
    }
    s
}

pub fn ui(ui: &mut egui::Ui, app: &mut LauncherApp) {
    toolbar(ui);
    icon(
        ui,
        "mark",
        crate::gui::art::get("markallasread.png"),
        rect(242., 126., 28., 28.),
        WHITE,
    );
    text(ui, 276., 140., "Mark all as read", 14., WHITE);
    if hit(ui, rect(236., 120., 154., 40.), "read").clicked() {
        app.session.read_through = app
            .news
            .as_ref()
            .and_then(|cache| cache.posts.iter().map(|p| p.id).max());
        app.save_session();
    }
    let posts = app
        .news
        .as_ref()
        .map(|n| n.posts.as_slice())
        .unwrap_or_default();
    let limit = (app.news_page_idx as usize) * 10;
    let mut fetch = false;
    let area = egui::ScrollArea::vertical().id_source("news-list");
    #[cfg(debug_assertions)]
    let area = super::screenshots::scroll(area, app.captures.as_ref());
    area.show(ui, |ui| {
        if posts.is_empty() {
            if app.news_pending {
                ui.label("Loading news…");
            } else if ui.button("News unavailable · Retry").clicked() {
                fetch = true;
            }
        }
        for post in posts.iter().take(limit) {
            let open = app.news_post.as_ref().is_some_and(|p| p.id == post.id);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 83.), Sense::hover());
            let y = r.top();
            let details = hit(
                ui,
                rect(r.left(), y, r.width() - 60., 82.),
                ("post", post.id),
            );
            let bg = rect(r.left(), y, r.width(), 82.);
            if open || details.hovered() {
                let fill = if details.hovered() { 68 } else { 21 };
                ui.painter().rect_filled(bg, 0., Color32::from_gray(fill));
            } else {
                shade(ui, bg, 128);
            }
            let painter = ui
                .painter()
                .with_clip_rect(rect(246., y, r.width() - 77., 82.));
            for (offset, label, size, color) in [
                (
                    21.,
                    post.title.as_deref().unwrap_or_default(),
                    16.,
                    if app.session.read_through.is_some_and(|id| post.id <= id) {
                        TEXT
                    } else {
                        accent_link()
                    },
                ),
                (
                    42.,
                    post.excerpt.as_deref().unwrap_or_default().trim(),
                    14.,
                    WHITE,
                ),
            ] {
                let single = label.split_whitespace().collect::<Vec<_>>().join(" ");
                let mut shown = single.as_str();
                let mut clipped = String::new();
                if let Some(font) = super::typography::face(&painter, size, false) {
                    let width = r.width() - 79.;
                    if font.width(shown).is_some_and(|w| w > width) {
                        let mut remaining = width - font.width("...").unwrap_or(16.);
                        for ch in single.chars() {
                            remaining -= font.width(ch.encode_utf8(&mut [0; 4])).unwrap_or(size);
                            if remaining < 0. {
                                break;
                            }
                            clipped.push(ch);
                        }
                        clipped.push_str("...");
                        shown = &clipped;
                    }
                }
                painter.display_text(
                    pos2(246., y + offset),
                    Align2::LEFT_CENTER,
                    shown,
                    FontId::proportional(size),
                    color,
                );
            }
            let author = post
                .author
                .as_ref()
                .and_then(|a| a.name.as_deref())
                .unwrap_or("DayZ Team");
            text(
                ui,
                246.,
                y + 61.,
                format!(
                    "reported by {author} on {}",
                    local_time(post.public_date.as_deref().unwrap_or_default())
                ),
                14.,
                Color32::from_gray(132),
            );
            let ext = rect(r.right() - 55., y + 10., 40., 62.);
            border(ui, ext, LINE);
            border(
                ui,
                Rect::from_center_size(ext.center(), vec2(14., 14.)),
                WHITE,
            );
            let c = ext.center();
            let stroke = Stroke::new(1.8_f32, WHITE);
            for (a, b) in [
                ((0., 0.), (8., -8.)),
                ((3., -8.), (8., -8.)),
                ((8., -8.), (8., -3.)),
            ] {
                ui.painter()
                    .line_segment([c + vec2(a.0, a.1), c + vec2(b.0, b.1)], stroke);
            }
            if let Some(url) = post
                .external_url
                .as_deref()
                .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            {
                if hit(ui, ext, ("open", post.id)).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            } else if hit(ui, ext, ("read-inline", post.id))
                .on_hover_text("Read article here")
                .clicked()
            {
                app.news_post = if open { None } else { Some(post.clone()) };
            }
            if details.clicked() {
                app.news_post = if open { None } else { Some(post.clone()) };
            }
            if open {
                let start = ui.cursor().top();
                let shape = ui.painter().add(Shape::Noop);
                let mut article = ui.child_ui_with_id_source(
                    rect(
                        307.,
                        start + 10.,
                        (r.width() - 212.).max(80.),
                        ui.available_height(),
                    ),
                    egui::Layout::top_down(egui::Align::Min),
                    post.id,
                );
                html::render(
                    &mut article,
                    post.content
                        .as_deref()
                        .or(post.excerpt.as_deref())
                        .unwrap_or_default(),
                );
                let (body, _) = ui.allocate_exact_size(
                    vec2(r.width(), article.min_rect().height() + 19.),
                    Sense::hover(),
                );
                ui.painter()
                    .set(shape, Shape::rect_filled(body, 0., Color32::from_gray(51)));
            }
        }
        if posts.len() >= limit {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 35.), Sense::click());
            shade(ui, r, 185);
            ui.painter().display_text(
                r.center(),
                Align2::CENTER_CENTER,
                "LOAD MORE",
                FontId::proportional(14.),
                TEXT,
            );
            if resp.clicked() && !app.news_pending {
                app.news_page_idx += 1;
                fetch = posts.len() <= limit;
            }
        }
    });
    if fetch {
        app.news_pending = true;
        let page = app.news_page_idx;
        let tx = app.tx.clone();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let _ = tx.send(GuiEvent::NewsFetched(news::fetch_news(page)));
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_both_news_author_spellings() {
        for key in ["Author", "author"] {
            let raw = serde_json::json!({"id":4,key:{"name":"Writer"}});
            let post: NewsPost = serde_json::from_value(raw).unwrap();
            assert_eq!(post.author.unwrap().name.as_deref(), Some("Writer"));
        }
    }
    #[test]
    fn dates_have_local_display_and_handle_missing_values() {
        assert_eq!(mod_time("–"), "–");
        assert_eq!(local_time("2026-12-21T00:02:03"), "12/21/2026 12:02:03 AM");
        assert!(!mod_time("/Date(1796082894000-0500)/").contains("Date"));
    }
}
