//! Repair zero-ID records using live Steam metadata. A folder name alone
//! never authorizes a subscription, and a title search alone proves nothing.
use super::{sources, ListStatus, Requirements};
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc,
    time::{Duration, Instant},
};
use steamworks::{
    AppIDs, AppId, Client, FileType, PublishedFileId, PublishedFileVisibility, QueryHandle,
    SteamId, UGCType, UserList, UserListOrder,
};

const DAYZ: AppId = AppId(221100);

pub(super) fn numeric(name: &str) -> Option<u64> {
    let name = title(name);
    if !name.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    name.parse().ok().filter(|&id| id != 0 && id != u64::MAX)
}

fn title(name: &str) -> &str {
    name.trim().strip_prefix('@').unwrap_or(name.trim()).trim()
}

#[derive(Clone)]
struct Item {
    id: u64,
    name: String,
    publisher: SteamId,
}
type Catalog = HashMap<u64, Item>;

fn request(query: QueryHandle) -> mpsc::Receiver<(u32, u32, Vec<Item>)> {
    let (tx, rx) = mpsc::channel();
    query.set_allow_cached_response(0).fetch(move |reply| {
        let Ok(page) = reply else { return };
        if page.was_cached() {
            return;
        }
        let mut items = Vec::new();
        for i in 0..page.returned_results() {
            let Some(row) = page.get(i) else { continue };
            if row.consumer_app_id == Some(DAYZ)
                && !row.banned
                && row.time_updated != 0
                && matches!(
                    row.visibility,
                    PublishedFileVisibility::Public | PublishedFileVisibility::Unlisted
                )
                && row.file_type == FileType::Community
                && !row.title.trim().is_empty()
                && row.owner.raw() != 0
                && !matches!(row.published_file_id.0, 0 | u64::MAX)
            {
                items.push(Item {
                    id: row.published_file_id.0,
                    name: row.title,
                    publisher: row.owner,
                });
            }
        }
        let _ = tx.send((page.total_results(), page.returned_results(), items));
    });
    rx
}

fn details(client: &Client, ids: &HashSet<u64>, deadline: Instant) -> Catalog {
    let ugc = client.ugc();
    let ids: Vec<_> = ids.iter().copied().map(PublishedFileId).collect();
    let requests: Vec<_> = ids
        .chunks(50)
        .filter_map(|chunk| ugc.query_items(chunk.to_vec()).ok().map(request))
        .collect();
    let mut result = Catalog::new();
    for pending in requests {
        if let Ok((_, _, rows)) =
            pending.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            result.extend(rows.into_iter().map(|item| (item.id, item)));
        }
    }
    result
}

// Require two independently identified entries in the same named family.
// This avoids global text searches, unrelated publishers and lookalike titles.
fn related(a: &str, b: &str) -> bool {
    title(a)
        .chars()
        .zip(title(b).chars())
        .take_while(|(x, y)| x.eq_ignore_ascii_case(y))
        .filter(|(x, _)| x.is_alphanumeric())
        .count()
        >= 6
}

fn publisher(raw: &Requirements, known: &Catalog, name: &str) -> Option<SteamId> {
    let mut counts = HashMap::new();
    for anchor in raw.items.iter().filter_map(|m| known.get(&m.id?)) {
        if related(&anchor.name, name) {
            *counts.entry(anchor.publisher).or_insert(0) += 1;
        }
    }
    let mut matches = counts.into_iter().filter(|(_, n)| *n >= 2);
    let (owner, _) = matches.next()?;
    matches.next().is_none().then_some(owner)
}

fn publications(client: &Client, owner: SteamId, deadline: Instant) -> Option<Vec<Item>> {
    let ugc = client.ugc();
    let mut rows = Vec::new();
    let mut total = None;
    let mut page = 1;
    while Instant::now() < deadline {
        let query = ugc
            .query_user(
                owner.account_id(),
                UserList::Published,
                UGCType::Items,
                UserListOrder::TitleAsc,
                AppIDs::ConsumerAppId(DAYZ),
                page,
            )
            .ok()?;
        let (count, returned, items) = request(query)
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()?;
        // Never assume a title is unique on a partial, changing or invalid page.
        if *total.get_or_insert(count) != count
            || returned == 0
            || items.len() != returned as usize
            || items.iter().any(|m| m.publisher != owner)
        {
            return None;
        }
        rows.extend(items);
        if rows.len() >= count as usize {
            return (rows.len() == count as usize
                && rows.iter().map(|m| m.id).collect::<HashSet<_>>().len() == rows.len())
            .then_some(rows);
        }
        page += 1;
    }
    None
}

fn unique_title<'a>(items: &'a [Item], name: &str) -> Option<&'a Item> {
    let mut hits = items
        .iter()
        .filter(|item| title(&item.name).eq_ignore_ascii_case(title(name)));
    let hit = hits.next()?;
    hits.next().is_none().then_some(hit)
}

#[cfg(test)]
pub(super) fn audit_items(client: &Client, req: &Requirements) -> Vec<(u64, String)> {
    let ids = req.items.iter().filter_map(|m| m.id).collect();
    let mut live = details(client, &ids, Instant::now() + Duration::from_secs(6));
    req.items
        .iter()
        .filter_map(|m| {
            let item = live.remove(&m.id?)?;
            Some((item.id, item.name))
        })
        .collect()
}

pub(super) fn finish(client: &Client, raw: &Requirements, proposed: Requirements) -> Requirements {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut wanted = HashSet::new();
    let mut names = Vec::new();
    for (index, m) in raw.items.iter().enumerate().filter(|(_, m)| m.id.is_none()) {
        if let Some(id) = numeric(&m.name).or(proposed.items[index].id) {
            wanted.insert(id);
        } else {
            names.push(&m.name);
        }
    }
    // Validate the entire proposed order in the same batched Steam round trip.
    // Even a nonzero ID supplied by the server may no longer be available.
    wanted.extend(proposed.items.iter().filter_map(|m| m.id));
    let mut known = details(client, &wanted, deadline);
    let mut catalogs = HashMap::new();
    let mut discovered = HashMap::new();
    for name in names {
        let Some(owner) = publisher(raw, &known, name) else {
            continue;
        };
        let items = catalogs
            .entry(owner)
            .or_insert_with(|| publications(client, owner, deadline));
        if let Some(item) = items.as_deref().and_then(|items| unique_title(items, name)) {
            discovered.insert(item.id, item.clone());
        }
    }
    // Re-read selected publications by ID before presenting them.
    if !discovered.is_empty() {
        for (id, m) in details(client, &discovered.keys().copied().collect(), deadline) {
            if discovered
                .get(&id)
                .is_some_and(|prev| prev.publisher == m.publisher && prev.name == m.name)
            {
                known.insert(id, m);
            }
        }
    }
    apply(raw, proposed, &known, &discovered)
}

fn apply(
    raw: &Requirements,
    proposed: Requirements,
    known: &Catalog,
    discovered: &Catalog,
) -> Requirements {
    let mut out = raw.clone();
    let mut used: HashSet<_> = raw.items.iter().filter_map(|m| m.id).collect();
    let mut items = raw.items.to_vec();
    let suggestion = proposed.ready();
    if suggestion
        && (proposed.items.len() < items.len()
            || raw
                .items
                .iter()
                .zip(proposed.items.iter())
                .any(|(a, b)| a.id.is_some() && a.id != b.id))
    {
        return out;
    }
    for (pos, m) in items.iter_mut().enumerate().filter(|(_, m)| m.id.is_none()) {
        let hinted = numeric(&m.name);
        let proposed_id = proposed.items.get(pos).and_then(|m| m.id);
        let Some(id) = hinted.or(proposed_id).or_else(|| {
            discovered
                .values()
                .find(|item| title(&item.name).eq_ignore_ascii_case(title(&m.name)))
                .map(|item| item.id)
        }) else {
            continue;
        };
        let Some(item) = known.get(&id) else { continue };
        if proposed_id.is_some_and(|other| other != id)
            || !used.insert(id)
            || (hinted.is_none() && !title(&item.name).eq_ignore_ascii_case(title(&m.name)))
        {
            return out;
        }
        m.id = Some(id);
        m.name = format!("{}  [ID {}]", item.name, id);
    }
    if items.iter().all(|m| m.id.is_some()) {
        if suggestion {
            items.extend_from_slice(&proposed.items[items.len()..]);
        }
        let ids: Vec<_> = items.iter().filter_map(|m| m.id).collect();
        if raw.minimum == Some(items.len()) && ids.len() == items.len() && sources::valid_ids(&ids)
        {
            let source = match proposed.status {
                ListStatus::Manifest { .. } => "owner manifest and Steam",
                ListStatus::Recovered { .. } => "history and Steam",
                ListStatus::Suggested { source, .. } => source,
                _ => "Steam Workshop",
            };
            let mut unavailable = ids
                .iter()
                .enumerate()
                .filter(|(_, id)| !known.contains_key(id));
            out.status = if let Some((first, _)) = unavailable.next() {
                ListStatus::SteamUnavailable {
                    first,
                    count: 1 + unavailable.count(),
                }
            } else {
                ListStatus::Suggested {
                    source,
                    advertised: raw.items.len(),
                }
            };
        }
    }
    out.items = items.into();
    out
}

#[cfg(test)]
mod tests {
    use super::super::Required;
    use super::*;

    fn raw() -> Requirements {
        Requirements {
            items: [
                (Some(11), "Example-One"),
                (None, "Example-Assets"),
                (Some(33), "Example-Two"),
                (None, "@44"),
            ]
            .map(|(id, name)| Required {
                id,
                name: name.to_owned(),
                local_path: None,
            })
            .into(),
            minimum: Some(4),
            verified: false,
            overflow: true,
            status: ListStatus::Incomplete,
            card: None,
            diff: None,
        }
    }
    fn item(id: u64, name: &str) -> Item {
        Item {
            id,
            name: name.to_owned(),
            publisher: SteamId::from_raw(123),
        }
    }

    #[test]
    fn numeric_folders_need_exact_digits_and_live_metadata() {
        assert_eq!(numeric(" @1646187754 "), Some(1646187754));
        assert_eq!(numeric("3848859479"), Some(3848859479));
        for s in [
            "",
            "@",
            "0",
            "@0",
            "+45",
            "@-45",
            "@@45",
            "18446744073709551615",
            "mod 45",
            "@45abc",
        ] {
            assert_eq!(numeric(s), None);
        }
        let r = raw();
        let mut known = Catalog::from([(44, item(44, "Code Lock"))]);
        let found = Catalog::from([(22, item(22, "Example-Assets"))]);
        let partial = apply(&r, r.clone(), &known, &found);
        assert_eq!(partial.items[3].id, Some(44));
        assert!(!partial.ready());
        known.extend(found.clone());
        let blocked = apply(&r, r.clone(), &known, &found);
        assert_eq!(
            blocked.status,
            ListStatus::SteamUnavailable { first: 0, count: 2 }
        );
        assert!(!blocked.ready());
        assert_eq!(blocked.items[1].id, Some(22));
        known.insert(11, item(11, "Example-One"));
        known.insert(33, item(33, "Example-Two"));
        let complete = apply(&r, r.clone(), &known, &found);
        assert!(complete.ready() && matches!(complete.status, ListStatus::Suggested { .. }));
        assert!(complete
            .items
            .iter()
            .filter_map(|i| i.id)
            .eq([11, 22, 33, 44]));
        let mut cut = r.clone();
        cut.minimum = Some(5);
        assert!(!apply(&cut, cut.clone(), &known, &found).ready());
    }

    #[test]
    fn publisher_and_exact_title_must_be_unambiguous() {
        let r = raw();
        let mut anchors = Catalog::from([(11, item(11, "Example-One"))]);
        assert_eq!(publisher(&r, &anchors, "Example-Assets"), None);
        anchors.insert(33, item(33, "Example-Two"));
        assert_eq!(
            publisher(&r, &anchors, "Example-Assets"),
            Some(SteamId::from_raw(123))
        );
        assert_eq!(publisher(&r, &anchors, "Other-Assets"), None);
        anchors.get_mut(&33).unwrap().publisher = SteamId::from_raw(456);
        assert_eq!(publisher(&r, &anchors, "Example-Assets"), None);
        let rows = [item(22, "Example-Assets"), item(55, "Example-Assets")];
        assert!(unique_title(&rows, "Example-Assets").is_none());
        assert!(unique_title(&rows[..1], "Example").is_none());
        assert_eq!(unique_title(&rows[..1], "@example-assets").unwrap().id, 22);
    }

    #[test]
    fn suggested_positions_need_matching_steam_identity() {
        let r = raw();
        let mut proposal = r.clone();
        let items = std::sync::Arc::make_mut(&mut proposal.items);
        items[1].id = Some(22);
        items[3].id = Some(44);
        proposal.status = ListStatus::Recovered { advertised: 4 };
        let mut known = Catalog::from([(44, item(44, "Code Lock")), (22, item(22, "Wrong title"))]);
        assert!(!apply(&r, proposal.clone(), &known, &Catalog::new()).ready());
        known.insert(22, item(22, "Example-Assets"));
        known.insert(11, item(11, "Example-One"));
        known.insert(33, item(33, "Example-Two"));
        let repaired = apply(&r, proposal.clone(), &known, &Catalog::new());
        assert!(repaired.ready() && matches!(repaired.status, ListStatus::Suggested { .. }));
        std::sync::Arc::make_mut(&mut proposal.items).swap(0, 2);
        assert!(!apply(&r, proposal, &known, &Catalog::new()).ready());
    }
}
