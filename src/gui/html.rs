//! HTML -> egui renderer. The Rust counterpart of the launcher's
//! `HtmlToXamlConverter`: news posts arrive as HTML (`<p>`, `<strong>`, `<a href>`,
//! `<em>`, `<ul>/<li>`, `<h1..6>`, `<br>`, `<img>`, `<span style=...>`); we parse them
//! into blocks of styled inline spans and paint each block as a wrapped `LayoutJob`
//! whose sections carry per-span font/colour/italic/underline. Links are hit-tested
//! per-glyph (via `Glyph::section_index`) and opened in the default browser.

use eframe::egui;

use crate::gui::{accent_link, TEXT};

/// Inline formatting inherited down the tree.
#[derive(Clone, Default)]
struct Style {
    bold: bool,
    italic: bool,
    link: Option<String>,
    color: Option<egui::Color32>,
    size: Option<f32>,
}

#[derive(Clone)]
struct Span {
    text: String,
    style: Style,
}

enum Block {
    Para(Vec<Span>),
    Heading(u8, Vec<Span>),
    Bullet(Vec<Span>),
    Image { src: String, alt: String },
    Hr,
}

// ---------------------------------------------------------------- parsing

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            let mut ent = String::new();
            let mut numeric = false;
            let mut hex = false;
            for e in chars.by_ref() {
                if e == ';' {
                    break;
                }
                if e == '#' {
                    numeric = true;
                    continue;
                }
                if numeric && (e == 'x' || e == 'X') && ent.is_empty() {
                    hex = true;
                    continue;
                }
                ent.push(e);
            }
            let decoded = match (numeric, ent.as_str()) {
                (true, _) => {
                    let cp = if hex {
                        u32::from_str_radix(&ent, 16).ok()
                    } else {
                        ent.parse::<u32>().ok()
                    };
                    cp.and_then(char::from_u32).map(|c| c.to_string())
                }
                (false, "amp") => Some("&".into()),
                (false, "lt") => Some("<".into()),
                (false, "gt") => Some(">".into()),
                (false, "quot") => Some("\"".into()),
                (false, "apos") => Some("'".into()),
                (false, "nbsp") => Some(" ".into()),
                _ => None,
            };
            match decoded {
                Some(d) => out.push_str(&d),
                None => {
                    out.push('&');
                    out.push_str(&ent);
                    out.push(';');
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_color(v: &str) -> Option<egui::Color32> {
    let v = v.trim().trim_start_matches('#');
    if !v.is_ascii() {
        return None;
    }
    match v.len() {
        3 => {
            let r = u8::from_str_radix(&v[0..1].repeat(2), 16).ok()?;
            let g = u8::from_str_radix(&v[1..2].repeat(2), 16).ok()?;
            let b = u8::from_str_radix(&v[2..3].repeat(2), 16).ok()?;
            Some(egui::Color32::from_rgb(r, g, b))
        }
        6 => {
            let r = u8::from_str_radix(&v[0..2], 16).ok()?;
            let g = u8::from_str_radix(&v[2..4], 16).ok()?;
            let b = u8::from_str_radix(&v[4..6], 16).ok()?;
            Some(egui::Color32::from_rgb(r, g, b))
        }
        _ => None,
    }
}

fn parse_style_attr(style: &str) -> Style {
    let mut s = Style::default();
    for decl in style.split(';') {
        let (k, v) = match decl.split_once(':') {
            Some(kv) => kv,
            None => continue,
        };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        match k.as_str() {
            "color" => s.color = parse_color(v),
            "font-size" => {
                if let Ok(num) = v
                    .trim_end_matches("px")
                    .trim_end_matches("pt")
                    .parse::<f32>()
                {
                    s.size = Some(num);
                } else if let Some(pct) = v.strip_suffix('%') {
                    if let Ok(n) = pct.parse::<f32>() {
                        s.size = Some(12.5 * n / 100.0);
                    }
                }
            }
            "font-weight" => {
                s.bold = v == "bold" || v.parse::<u32>().map(|n| n >= 600).unwrap_or(false)
            }
            _ => {}
        }
    }
    s
}

/// Parse news HTML into blocks.
fn parse(html: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = vec![];
    let mut spans: Vec<Span> = vec![];
    let mut stack: Vec<Style> = vec![Style::default()];
    let mut cur = Style::default();
    let mut text_buf = String::new();
    let mut block_kind: u8 = 0; // 0=none,1=para,2=heading,3=bullet
    let mut heading_level: u8 = 2;
    let mut list_depth: u8 = 0;

    let mut in_tag = false;
    let mut tag = String::new();

    macro_rules! flush_text {
        () => {
            if !text_buf.is_empty() {
                let t = decode_entities(&text_buf);
                if !t.is_empty() {
                    spans.push(Span {
                        text: t,
                        style: cur.clone(),
                    });
                }
                text_buf.clear();
            }
        };
    }
    macro_rules! flush_block {
        () => {
            flush_text!();
            if !spans.is_empty() {
                let b = match block_kind {
                    2 => Block::Heading(heading_level, std::mem::take(&mut spans)),
                    3 => Block::Bullet(std::mem::take(&mut spans)),
                    _ => Block::Para(std::mem::take(&mut spans)),
                };
                blocks.push(b);
            }
            spans.clear();
        };
    }

    for c in html.chars() {
        if in_tag {
            if c == '>' {
                in_tag = false;
                let t = tag.clone();
                tag.clear();
                let t_lower = t.to_ascii_lowercase();
                // The delimiter characters are consumed by the scanner.
                let closing = t_lower.starts_with('/');
                let name: String = t_lower
                    .trim_start_matches('/')
                    .chars()
                    .take_while(|ch| ch.is_ascii_alphanumeric())
                    .collect();

                flush_text!();

                match name.as_str() {
                    "br" => spans.push(Span {
                        text: "\n".into(),
                        style: cur.clone(),
                    }),
                    "hr" => {
                        flush_block!();
                        blocks.push(Block::Hr);
                        block_kind = 0;
                    }
                    "img" => {
                        flush_block!();
                        let src = extract_attr(&t, "src").unwrap_or_default();
                        let alt = extract_attr(&t, "alt").unwrap_or_default();
                        blocks.push(Block::Image { src, alt });
                        block_kind = 0;
                    }
                    "p" | "div" | "blockquote" | "section" | "article" => {
                        if closing {
                            flush_block!();
                            block_kind = 0;
                            stack = vec![Style::default()];
                            cur = Style::default();
                        } else {
                            flush_block!();
                            // Articles commonly use <li><p>...</p></li>.
                            block_kind = if list_depth > 0 { 3 } else { 1 };
                        }
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        if closing {
                            flush_block!();
                            block_kind = 0;
                        } else {
                            flush_block!();
                            block_kind = 2;
                            heading_level = name[1..].parse().unwrap_or(2);
                        }
                    }
                    "ul" | "ol" => {
                        if closing {
                            list_depth = list_depth.saturating_sub(1);
                            if list_depth == 0 {
                                block_kind = 0;
                            }
                        } else {
                            list_depth += 1;
                            flush_block!();
                            block_kind = 3;
                        }
                    }
                    "li" => {
                        if closing {
                            flush_block!();
                        } else {
                            flush_block!();
                            block_kind = 3;
                        }
                    }
                    "strong" | "b" => {
                        if closing {
                            if let Some(p) = stack.pop() {
                                cur = p;
                            }
                        } else {
                            stack.push(cur.clone());
                            cur.bold = true;
                        }
                    }
                    "em" | "i" => {
                        if closing {
                            if let Some(p) = stack.pop() {
                                cur = p;
                            }
                        } else {
                            stack.push(cur.clone());
                            cur.italic = true;
                        }
                    }
                    "a" => {
                        if closing {
                            if let Some(p) = stack.pop() {
                                cur = p;
                            }
                        } else {
                            stack.push(cur.clone());
                            cur.link = extract_attr(&t, "href");
                        }
                    }
                    "span" | "font" => {
                        if closing {
                            if let Some(p) = stack.pop() {
                                cur = p;
                            }
                        } else {
                            stack.push(cur.clone());
                            if let Some(st) = extract_attr(&t, "style") {
                                let parsed = parse_style_attr(&st);
                                if parsed.color.is_some() {
                                    cur.color = parsed.color;
                                }
                                if parsed.size.is_some() {
                                    cur.size = parsed.size;
                                }
                                if parsed.bold {
                                    cur.bold = true;
                                }
                            }
                            if name == "font" {
                                if let Some(c) = extract_attr(&t, "color") {
                                    if let Some(col) = parse_color(&c) {
                                        cur.color = Some(col);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            } else {
                tag.push(c);
            }
        } else if c == '<' {
            in_tag = true;
            tag.clear();
        } else {
            text_buf.push(c);
        }
    }
    flush_block!();
    blocks
}

/// Extract an attribute value from a raw tag, preserving original case.
fn extract_attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let name_l = name.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(pos) = lower[search_from..].find(&name_l) {
        let abs = search_from + pos;
        let before_ok = abs == 0 || matches!(tag.as_bytes()[abs - 1], b' ' | b'\t' | b'\n' | b'\r');
        let after = &lower[abs + name_l.len()..];
        let after_t = after.trim_start();
        if before_ok && after_t.starts_with('=') {
            // value in the ORIGINAL tag at the same offset
            let vstart = abs + name_l.len() + after.len() - after_t.len() + 1;
            let rest = &tag[vstart..];
            let rest = rest.trim_start();
            if let Some(q) = rest.strip_prefix('"') {
                if let Some(end) = q.find('"') {
                    return Some(q[..end].to_string());
                }
            }
            if let Some(q) = rest.strip_prefix('\'') {
                if let Some(end) = q.find('\'') {
                    return Some(q[..end].to_string());
                }
            }
            let end = rest
                .find(|c: char| c.is_whitespace() || c == '>')
                .unwrap_or(rest.len());
            return Some(rest[..end].to_string());
        }
        search_from = abs + name_l.len();
    }
    None
}

// ---------------------------------------------------------------- rendering

fn open_url(url: &str) {
    if (!url.starts_with("https://") && !url.starts_with("http://"))
        || url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return;
    }
    let _ = std::process::Command::new("rundll32")
        .args(["url,OpenURL", url])
        .spawn();
}

fn format_for(style: &Style, base_size: f32) -> egui::text::TextFormat {
    let size = style.size.unwrap_or(base_size);
    let color = style.color.unwrap_or(if style.link.is_some() {
        accent_link()
    } else if style.bold {
        egui::Color32::from_rgb(235, 235, 235)
    } else {
        egui::Color32::from_gray(203)
    });
    egui::text::TextFormat {
        line_height: Some(26.0),
        font_id: if style.bold {
            egui::FontId::new(size, egui::FontFamily::Name("bold".into()))
        } else {
            egui::FontId::proportional(size)
        },
        color,
        italics: style.italic,
        underline: if style.link.is_some() {
            egui::Stroke::new(1.0_f32, accent_link())
        } else {
            egui::Stroke::NONE
        },
        ..Default::default()
    }
}

fn spans_of(block: &Block) -> (Vec<Span>, f32) {
    match block {
        Block::Para(s) => (s.clone(), 14.0),
        Block::Heading(level, s) => (s.clone(), if *level == 1 { 18.0 } else { 16.0 }),
        Block::Bullet(s) => (s.clone(), 14.0),
        _ => (vec![], 12.5),
    }
}

/// Compose regular news paragraphs on the Windows pixel grid. Explicit breaks,
/// other scripts and mixed sizes fall back to the full egui layout engine.
fn display_paragraph(
    painter: &egui::Painter,
    origin: egui::Pos2,
    width: f32,
    spans: &[Span],
    links: &mut Vec<(egui::Rect, String)>,
) -> Option<f32> {
    if spans.iter().any(|s| s.text == "\n") {
        // Avoid painting half a paragraph before falling back for a later span.
        for span in spans.iter().filter(|s| s.text != "\n") {
            if span.style.size.is_some() || span.style.italic || span.text.contains('\n') {
                return None;
            }
            let face = super::typography::face(painter, 14., span.style.bold)?;
            for word in span.text.split_whitespace() {
                if face.width(word)? > width {
                    return None;
                }
            }
        }
        let mut height = 0.;
        for line in spans.split(|s| s.text == "\n") {
            let at = origin + egui::vec2(0., height);
            height += display_paragraph(painter, at, width, line, links).unwrap_or(26.);
        }
        return Some(height);
    }
    let regular = super::typography::face(painter, 14., false)?;
    let bold = super::typography::face(painter, 14., true)?;
    let space = regular.width(" ")?;
    let mut words: Vec<(String, usize, f32, bool)> = Vec::new();
    let mut gap = false;
    for (idx, span) in spans.iter().enumerate() {
        if span.style.italic || span.style.size.is_some() || span.text.contains('\n') {
            return None;
        }
        let font = if span.style.bold { &bold } else { &regular };
        for token in span.text.split_inclusive(char::is_whitespace) {
            let word = token.trim_end();
            if !word.is_empty() {
                let dx = font.width(word)?;
                if dx > width {
                    return None;
                }
                words.push((word.into(), idx, dx, gap));
            }
            gap = token.len() != word.len();
        }
    }
    if words.is_empty() {
        return None;
    }
    let mut first = 0;
    let mut y = origin.y + 1.;
    while first < words.len() {
        let (mut end, mut used, mut gaps) = (first, 0., 0);
        while end < words.len() {
            let start = end;
            let mut w = words[end].2;
            let mut next = end + 1;
            while next < words.len() && !words[next].3 {
                w += words[next].2;
                next += 1;
            }
            let pad = if start == first { 0. } else { space };
            if used + pad + w > width && end > first {
                break;
            }
            if start != first {
                gaps += 1;
            }
            used += pad + w;
            end = next;
        }
        let extra = if end < words.len() && gaps > 0 {
            (width - used) / gaps as f32
        } else {
            0.
        };
        let mut x = origin.x;
        for (i, (word, idx, advance, has_gap)) in words[first..end].iter().enumerate() {
            if i != 0 && *has_gap {
                x += space + extra;
            }
            let style = &spans[*idx].style;
            let color = style.color.unwrap_or(if style.link.is_some() {
                accent_link()
            } else {
                egui::Color32::from_gray(204)
            });
            let font = if style.bold { &bold } else { &regular };
            font.draw(painter, egui::pos2(x, y + 11.), word, color);
            if let Some(url) = &style.link {
                let r = egui::Rect::from_min_size(egui::pos2(x, y - 1.), egui::vec2(*advance, 16.));
                painter.hline(r.x_range(), y + 12., egui::Stroke::new(1_f32, color));
                links.push((r, url.clone()));
            }
            x += advance;
        }
        first = end;
        y += 26.;
    }
    Some(y - origin.y - 1.)
}

/// Render news HTML into `ui`, returning clickable link rects.
pub fn render(ui: &mut egui::Ui, html: &str) {
    let blocks = parse(html);
    let width = ui.available_width();
    let painter = ui.painter();
    let x = ui.cursor().min.x;
    let mut y = ui.cursor().min.y;
    let mut links: Vec<(egui::Rect, String)> = vec![];

    for block in &blocks {
        match block {
            Block::Hr => {
                painter.hline(
                    x..=(x + width),
                    y + 4.0,
                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(50, 50, 50)),
                );
                y += 12.0;
            }
            Block::Image { src, alt } => {
                let h = 90.0;
                painter.rect_filled(
                    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(width, h)),
                    2.0,
                    egui::Color32::from_rgb(22, 24, 22),
                );
                painter.text(
                    egui::pos2(x + width / 2.0, y + h / 2.0),
                    egui::Align2::CENTER_CENTER,
                    if alt.is_empty() { "[image]" } else { alt },
                    egui::FontId::proportional(10.0),
                    crate::gui::MUTED,
                );
                y += h + 8.0;
                let _ = src;
            }
            b => {
                let (spans, base) = spans_of(b);
                if spans.is_empty() {
                    continue;
                }
                if matches!(b, Block::Bullet(_)) {
                    if let Some(height) = display_paragraph(
                        painter,
                        egui::pos2(x + 52., y),
                        width - 52.,
                        &spans,
                        &mut links,
                    ) {
                        painter.circle_filled(
                            egui::pos2(x + 36., y + 6.),
                            1.75,
                            egui::Color32::LIGHT_GRAY,
                        );
                        y += height;
                        continue;
                    }
                }
                if matches!(b, Block::Para(_)) {
                    if let Some(height) =
                        display_paragraph(painter, egui::pos2(x, y), width, &spans, &mut links)
                    {
                        y += height + 26.;
                        continue;
                    }
                }
                let mut job = egui::text::LayoutJob::default();
                let mut link_secs: Vec<(u32, String)> = vec![];
                let bullet = matches!(b, Block::Bullet(_));
                for (idx, span) in spans.iter().enumerate() {
                    let mut text = span.text.clone();
                    if bullet && idx == 0 {
                        text = format!("• {}", text);
                    }
                    job.append(&text, 0.0, format_for(&span.style, base));
                    if let Some(u) = &span.style.link {
                        link_secs.push((idx as u32, u.clone()));
                    }
                }
                job.justify = matches!(b, Block::Para(_));
                job.wrap = egui::text::TextWrapping {
                    max_width: width,
                    ..Default::default()
                };
                if job.text.trim().is_empty() {
                    continue;
                }
                let galley = painter.layout_job(job);
                painter.galley(egui::pos2(x, y), galley.clone(), TEXT);
                for (si, url) in link_secs {
                    let mut minx = f32::MAX;
                    let mut miny = f32::MAX;
                    let mut maxx = f32::MIN;
                    let mut maxy = f32::MIN;
                    for row in galley.rows.iter() {
                        for g in row.glyphs.iter() {
                            if g.section_index == si {
                                minx = minx.min(g.pos.x);
                                miny = miny.min(g.pos.y - g.ascent);
                                maxx = maxx.max(g.pos.x + g.size.x);
                                maxy = maxy.max(g.pos.y + g.size.y * 0.25);
                            }
                        }
                    }
                    if maxx > minx && maxy > miny {
                        links.push((
                            egui::Rect::from_min_max(
                                egui::pos2(x + minx, y + miny),
                                egui::pos2(x + maxx, y + maxy),
                            ),
                            url,
                        ));
                    }
                }
                y += galley.rect.height()
                    + if matches!(b, Block::Heading(_, _)) {
                        10.0
                    } else {
                        26.0
                    };
            }
        }
    }

    let total =
        egui::Rect::from_min_max(egui::pos2(x, ui.cursor().min.y), egui::pos2(x + width, y));
    ui.advance_cursor_after_rect(total);

    // link click handling
    let resp = ui.interact(total, ui.id().with("html_links"), egui::Sense::click());
    if resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            for (r, url) in links.iter() {
                if r.contains(pos) {
                    open_url(url);
                    break;
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_news_html() {
        let html = "<p>Dear Survivors,</p><p>We are thrilled that <strong>the DayZ Badlands expansion has arrived!</strong></p><p>Get it on <a href=\"https://example.com\"><strong>Steam</strong></a>!</p>";
        let blocks = parse(html);
        assert_eq!(
            blocks.len(),
            3,
            "expected 3 paragraphs, got {:?}",
            blocks.len()
        );
        match &blocks[1] {
            Block::Para(spans) => {
                assert!(spans.iter().any(|s| s.style.bold), "strong span missing");
                assert!(spans.iter().any(|s| s.text.contains("Badlands")));
            }
            _ => panic!("expected para"),
        }
        match &blocks[2] {
            Block::Para(spans) => {
                assert!(
                    spans
                        .iter()
                        .any(|s| s.style.link.as_deref() == Some("https://example.com")),
                    "link missing"
                );
                assert!(spans
                    .iter()
                    .any(|s| s.style.bold && s.text.contains("Steam")));
            }
            _ => panic!("expected para"),
        }
    }

    #[test]
    fn inline_styles_end_and_unicode_survives() {
        let blocks = parse(
            r#"<p>Before <em>caf??</em> after <a href="https://example.com">link</a>!</p><p>Next</p>"#,
        );
        let Block::Para(first) = &blocks[0] else {
            panic!("expected paragraph")
        };
        assert_eq!(first[1].text, "caf??");
        assert!(first[1].style.italic);
        assert!(!first[2].style.italic);
        assert!(first[3].style.link.is_some());
        assert!(first[4].style.link.is_none());
        let Block::Para(next) = &blocks[1] else {
            panic!("expected paragraph")
        };
        assert!(!next[0].style.italic);
        assert!(next[0].style.link.is_none());
    }

    #[test]
    fn decodes_entities() {
        assert_eq!(
            decode_entities("a &amp; b &#65; &lt;x&gt; &quot;q&quot;"),
            "a & b A <x> \"q\""
        );
    }

    #[test]
    fn preserves_list_items_wrapped_in_paragraphs() {
        let blocks = parse("<ul><li><p>one</p></li><li><p><b>two</b></p></li></ul><p>after</p>");
        assert!(matches!(
            &blocks[..],
            [Block::Bullet(_), Block::Bullet(_), Block::Para(_)]
        ));
    }
    #[test]
    fn parses_heading_and_list() {
        let html = "<h2>Title</h2><ul><li>one</li><li>two</li></ul>";
        let blocks = parse(html);
        assert!(matches!(blocks[0], Block::Heading(2, _)));
        assert!(matches!(blocks[1], Block::Bullet(_)));
        assert!(matches!(blocks[2], Block::Bullet(_)));
    }
}
