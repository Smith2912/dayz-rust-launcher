//! Local evidence is never uploaded. A launch by itself is not a successful connection.
use super::*;
use crate::presets::{self, AddonId};
use std::path::Path;

pub(super) fn eligible(r: &Requirements) -> bool {
    !r.verified
        && matches!(r.status, ListStatus::Incomplete | ListStatus::Advertised)
        && !r.items.is_empty()
        && r.minimum.is_some_and(|n| n >= r.items.len())
        && r.items.iter().any(|i| i.id.is_some())
}

pub(super) fn matches_live(r: &Requirements, ids: &[u64]) -> bool {
    eligible(r)
        && ids.len() >= r.items.len()
        && (ids.len() > r.items.len() || r.items.iter().any(|i| i.id.is_none()))
        && valid_ids(ids)
        && (r.status == ListStatus::Advertised || r.minimum == Some(ids.len()))
        && r.items.iter().zip(ids).all(|(item, id)| {
            item.id
                .or_else(|| super::super::metadata::numeric(&item.name))
                .is_none_or(|known| known == *id)
        })
}

pub(super) fn apply(r: &mut Requirements, ids: &[u64], source: &'static str) {
    if matches_live(r, ids) {
        r.status = ListStatus::Suggested {
            source,
            advertised: r.items.len(),
        };
        r.items = listed(ids, &r.items);
    }
}

pub(super) fn saved(row: &ServerRow, kind: &str) -> Option<History> {
    let h: History = read_json(fs::File::open(path(row, kind).ok()?).ok()?).ok()?;
    h.current(row, now()).then_some(h)
}

pub(in crate::gui) fn confirmed_order(row: &ServerRow, req: &Requirements) -> bool {
    saved(row, "joined").is_some_and(|h| {
        req.items
            .iter()
            .map(|m| m.id)
            .eq(h.mods.into_iter().map(Some))
    })
}

pub(in crate::gui) fn record_launch(row: &ServerRow, req: &Requirements) -> Result<()> {
    session::store(&path(row, "launched")?, &History::new(row, req, now())?)?;
    Ok(())
}

pub(in crate::gui) fn last(row: &ServerRow) -> Option<(u64, Vec<u64>)> {
    saved(row, "launched").map(|h| (h.checked, h.mods))
}

pub(in crate::gui) fn confirm(row: &ServerRow, at: u64, ids: &[u64]) -> Result<()> {
    let h = saved(row, "launched").context("Last setup is missing or expired")?;
    ensure!(
        h.checked == at && h.mods == ids,
        "Last setup changed. Reopen discovery."
    );
    session::store(&path(row, "joined")?, &h)?;
    Ok(())
}

fn recent(file: &Path) -> bool {
    fs::metadata(file).is_ok_and(|m| {
        m.is_file()
            && m.modified()
                .and_then(|t| t.elapsed().map_err(std::io::Error::other))
                .is_ok_and(|age| age.as_secs() < WEEK)
    })
}

fn preset(dir: &Path, row: &ServerRow, r: &Requirements) -> Option<Vec<u64>> {
    // Never turn a remote server name into a filesystem path or guess from a generic preset.
    let address = format!("{}_{}", row.ip, row.port);
    let mut found = None;
    for file in fs::read_dir(dir).ok()?.flatten().map(|e| e.path()) {
        if !file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("preset2"))
        {
            continue;
        }
        let Some(name) = file.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !(name == address
            || row
                .display_name()
                .is_some_and(|s| s.eq_ignore_ascii_case(name)))
            || !recent(&file)
            || fs::metadata(&file).ok()?.len() > MAX_BYTES
        {
            continue;
        }
        let ids = presets::load_preset_file(&file)?
            .ids
            .iter()
            .map(|t| match AddonId::parse(t)? {
                AddonId::Steam(id) => Some(id),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        if !matches_live(r, &ids) || found.as_ref().is_some_and(|old| old != &ids) {
            return None;
        }
        found = Some(ids);
    }
    found
}

fn read_head(file: &Path, limit: u64) -> Option<String> {
    let mut buf = Vec::new();
    fs::File::open(file)
        .ok()?
        .take(limit)
        .read_to_end(&mut buf)
        .ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn command_ids(line: &str, row: &ServerRow) -> Option<Vec<u64>> {
    // Only parse numeric IDs in known launch folder formats. Never follow paths in a log.
    // DayZ can cut the quoted executable at the first space (== "C:\Program).
    // Start quote tracking at the first relevant switch instead.
    let start = ["-connect=", "-mod=", "-port="]
        .iter()
        .filter_map(|flag| line.find(flag))
        .min()?;
    let line = &line[start - usize::from(line[..start].ends_with('"'))..];
    if !line.matches('"').count().is_multiple_of(2) {
        return None;
    }
    let mut words = line.split('"').enumerate().flat_map(|(i, part)| {
        if i % 2 == 1 {
            vec![part]
        } else {
            part.split_whitespace().collect()
        }
    });
    let mut host = None;
    let mut port = None;
    let mut mods = None;
    for word in words.by_ref() {
        if let Some(v) = word.strip_prefix("-connect=") {
            let (h, inline_port) = match v.rsplit_once(':') {
                Some((h, p)) => (h, Some(p.parse::<u32>().ok()?)),
                None => (v, None),
            };
            if host.replace(h).is_some() {
                return None;
            }
            if let Some(p) = inline_port {
                if port.replace(p).is_some() {
                    return None;
                }
            }
        } else if let Some(v) = word.strip_prefix("-port=") {
            if port.replace(v.parse::<u32>().ok()?).is_some() {
                return None;
            }
        } else if let Some(v) = word.strip_prefix("-mod=") {
            if mods.replace(v).is_some() {
                return None;
            }
        }
    }
    if host != Some(row.ip.as_str()) || port != Some(row.port) {
        return None;
    }
    mods?
        .trim_end_matches(';')
        .split(';')
        .map(|m| {
            let path = m.replace('/', "\\").to_ascii_lowercase();
            let (dir, name) = path.rsplit_once('\\')?;
            if dir.ends_with(r"workshop\content\221100") {
                name.parse().ok()
            } else if dir.rsplit('\\').next() == Some("!dzbl") && name.starts_with('@') {
                name.rsplit_once('_')?.1.parse().ok()
            } else {
                None
            }
        })
        .collect()
}

fn gameplay(script: &str, map: &str) -> bool {
    if map.is_empty() {
        return false;
    }
    let mut missions = script.lines().filter_map(|l| {
        l.split_once(r"Creating Mission: mpmissions\__cur_mp.")
            .map(|(_, v)| v)
    });
    let Some(first) = missions.next() else {
        return false;
    };
    first
        .split('\\')
        .next()
        .is_some_and(|v| v.eq_ignore_ascii_case(map))
        && missions.next().is_none()
        && first.len() < 256
        && script
            .split_once(r"Creating Mission: mpmissions\__cur_mp.")
            .is_some_and(|(_, after)| {
                after.lines().any(|l| {
                    l.contains("SCRIPT       : [MissionGameplay]")
                        && l.ends_with("synchronized on client.")
                })
            })
}

fn session_logs(dir: &Path, row: &ServerRow, r: &Requirements) -> Option<Vec<u64>> {
    let mut logs: Vec<_> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.starts_with("DayZ_x64_") && n.ends_with(".RPT"))
        })
        .collect();
    logs.sort_unstable();
    for file in logs.iter().rev().take(32) {
        if !recent(file) {
            continue;
        }
        let Some(log) = read_head(file, 32 * 1024) else {
            continue;
        };
        let Some(line) = log
            .lines()
            .take(16)
            .find(|l| l.contains("-connect=") && l.contains("-mod="))
        else {
            continue;
        };
        let Some(ids) = command_ids(line, row) else {
            continue;
        };
        if !matches_live(r, &ids) {
            continue;
        }
        let stamp = file.file_stem()?.to_str()?.strip_prefix("DayZ_x64_")?;
        let script = dir.join(format!("script_{stamp}.log"));
        if recent(&script)
            && read_head(&script, 2 * 1024 * 1024).is_some_and(|s| gameplay(&s, &row.map))
        {
            return Some(ids);
        }
    }
    None
}

pub(super) fn candidate(row: &ServerRow, r: &Requirements) -> Option<(Vec<u64>, &'static str)> {
    let logs = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("DayZ");
    if let Some(ids) = session_logs(&logs, row, r) {
        return Some((ids, "local gameplay logs"));
    }
    // A named preset alone cannot establish a larger total than the server declared.
    if r.status == ListStatus::Incomplete {
        return preset(&presets::presets_folder(), row, r).map(|ids| (ids, "a local preset"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::tests::{req, row};
    use super::*;

    #[test]
    fn exact_prefix_and_total_only() {
        let mut live = req(&[1, 2], 4);
        for ids in [
            &[1, 2, 3][..],
            &[1, 2, 3, 4, 5],
            &[1, 2, 2, 3],
            &[1, 2, 0, 4],
            &[2, 1, 3, 4],
            &[1, 3, 2, 4],
        ] {
            apply(&mut live, ids, "test");
            assert!(!live.ready());
        }
        apply(&mut live, &[1, 2, 3, 4], "test");
        assert!(live.ready());
        assert!(live.items.iter().map(|i| i.id.unwrap()).eq(1..=4));
        for status in [
            ListStatus::Complete,
            ListStatus::HistoryOnly,
            ListStatus::ManifestConflict,
            ListStatus::ManifestUnavailable,
        ] {
            live.status = status;
            assert!(!eligible(&live));
        }
        assert!(!eligible(&req(&[], 4)));
        assert!(matches_live(&req(&[1, 2], 2), &[1, 2, 3]));
    }

    #[test]
    fn missing_slots_accept_exact_history_and_peer_orders_only() {
        let mut live = req(&[10, 20, 30, 40], 4);
        live.status = ListStatus::Incomplete;
        let slots = std::sync::Arc::make_mut(&mut live.items);
        slots[0].id = None;
        slots[0].name = "@10".into();
        slots[2].id = None;
        slots[2].name = "Assets".into();
        for invalid in [
            &[11, 20, 30, 40][..],
            &[10, 40, 30, 20],
            &[10, 20, 20, 40],
            &[10, 20, 30],
            &[10, 20, 30, 40, 50],
        ] {
            assert!(!matches_live(&live, invalid));
        }
        assert!(matches_live(&live, &[10, 20, 30, 40]));
        live.minimum = Some(5);
        assert!(matches_live(&live, &[10, 20, 30, 40, 50]));
        live.minimum = None;
        assert!(!eligible(&live));
    }
    #[test]
    fn local_preset_must_match_server_and_be_unambiguous() {
        let dir =
            std::env::temp_dir().join(format!("dayz-preset-{}-{}", std::process::id(), now()));
        fs::create_dir(&dir).unwrap();
        let live = req(&[1], 2);
        let save = |name: &str, id| {
            presets::save_preset(
                &dir,
                &presets::PresetInfo {
                    name: name.to_string(),
                    last_update: String::new(),
                    ids: vec!["steam:1".into(), format!("steam:{id}")],
                },
            )
            .unwrap()
        };
        save("Other", 2);
        assert!(preset(&dir, &row(), &live).is_none());
        save("192.0.2.1_2302", 2);
        assert_eq!(preset(&dir, &row(), &live), Some(vec![1, 2]));
        save("Test", 3);
        assert!(preset(&dir, &row(), &live).is_none());
        for name in ["Other", "192.0.2.1_2302", "Test"] {
            fs::remove_file(dir.join(format!("{name}.preset2"))).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_launch_or_mission_start_alone_is_not_gameplay() {
        let command = r#"DayZ -connect=192.0.2.1 -port=2302 "-mod=!dzbl\@Some Name_1;C:\Steam\steamapps\workshop\content\221100\2" "#;
        assert_eq!(command_ids(command, &row()), Some(vec![1, 2]));
        assert_eq!(
            command_ids(&command.replace("DayZ", r#"== "C:\Program"#), &row()),
            Some(vec![1, 2])
        );
        for changed in [
            command.replace("2302", "2303"),
            command.replace("_1", "_x"),
            command.replace("192.0.2.1", "192.0.2.10"),
            format!("{command} -mod=Other"),
        ] {
            assert!(command_ids(&changed, &row()).is_none());
        }
        let combined = r#"== "C:\Program "-mod=C:\Steam\steamapps\workshop\content\221100\1;C:\Steam\steamapps\workshop\content\221100\2" -doLogs -connect=192.0.2.1:2302 -world=empty"#;
        assert_eq!(command_ids(combined, &row()), Some(vec![1, 2]));
        for bad in [
            combined.replace("192.0.2.1:2302", "192.0.2.1:2303"),
            combined.replace("192.0.2.1:2302", "192.0.2.1:bad"),
            format!("{combined} -port=2302"),
            format!("{combined} -port=2303"),
        ] {
            assert!(command_ids(&bad, &row()).is_none(), "expected None for {bad}");
        }
        let start = r"Creating Mission: mpmissions\__cur_mp.Livonia\mission.c";
        let play = format!(
            "{start}\nSCRIPT       : [MissionGameplay][Example] Data synchronized on client."
        );
        assert!(!gameplay(start, "Livonia"));
        assert!(gameplay(&play, "Livonia"));
        assert!(!gameplay(&play, "Other"));
        assert!(!gameplay(&format!("{play}\n{start}"), "Livonia"));
    }

    #[test]
    fn session_logs_recovers_verified_gameplay_and_rejects_mismatched_order() {
        let dir = std::env::temp_dir().join(format!(
            "dayz-session-logs-{}-{}",
            std::process::id(),
            now()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let rpt = dir.join("DayZ_x64_2026-12-31_12-00-00.RPT");
        let script = dir.join("script_2026-12-31_12-00-00.log");
        fs::write(
            &rpt,
            "== \"C:\\Program Files (x86)\\Steam\\steamapps\\common\\DayZ\\DayZ_x64.exe\" -connect=192.0.2.1 -port=2302 \"-mod=C:\\Steam\\steamapps\\workshop\\content\\221100\\10;C:\\Steam\\steamapps\\workshop\\content\\221100\\20;C:\\Steam\\steamapps\\workshop\\content\\221100\\30;C:\\Steam\\steamapps\\workshop\\content\\221100\\40\"\n",
        )
        .unwrap();
        fs::write(
            &script,
            "Creating Mission: mpmissions\\__cur_mp.Livonia\\mission.c\nSCRIPT       : [MissionGameplay][Example] Data synchronized on client.\n",
        )
        .unwrap();
        assert_eq!(
            session_logs(&dir, &row(), &req(&[10, 20], 4)),
            Some(vec![10, 20, 30, 40])
        );
        assert!(session_logs(&dir, &row(), &req(&[20, 10], 4)).is_none());
        fs::write(
            &script,
            "Creating Mission: mpmissions\\__cur_mp.Livonia\\mission.c\n",
        )
        .unwrap();
        assert!(session_logs(&dir, &row(), &req(&[10, 20], 4)).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore = "Read-only local RPT and matching gameplay script for a known server"]
    fn paired_gameplay_history() -> Result<()> {
        let name = std::env::var("DAYZ_TEST_SERVER")?;
        let server = crate::gui::browser::ServerList::Community
            .cached_servers()
            .into_iter()
            .find(|r| r.name.as_deref() == Some(&name))
            .context("No server")?;
        let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("DayZ");
        let (file, ids) = if let Ok(explicit) = std::env::var("DAYZ_TEST_RPT") {
            let p = dir.join(explicit);
            let log = read_head(&p, 128 * 1024).context("No local log")?;
            let ids = log
                .lines()
                .find_map(|l| command_ids(l, &server))
                .context("No matching command")?;
            (p, ids)
        } else {
            let mut logs: Vec<_> = fs::read_dir(&dir)?
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|n| n.starts_with("DayZ_x64_") && n.ends_with(".RPT"))
                })
                .collect();
            logs.sort_unstable();
            logs.into_iter()
                .rev()
                .find_map(|p| {
                    let log = read_head(&p, 128 * 1024)?;
                    let ids = log.lines().find_map(|l| command_ids(l, &server))?;
                    Some((p, ids))
                })
                .context("No matching DayZ_x64_*.RPT command line for server")?
        };
        assert!(ids.len() >= 2, "expected at least 2 mods, got {}", ids.len());
        let saved: History = read_json(fs::File::open(path(&server, "verified")?)?)?;
        assert!(saved.current(&server, now()), "verified history does not match cached server");
        assert_eq!(ids.len(), saved.mods.len());
        assert_eq!(
            HashSet::<_>::from_iter(ids.iter()),
            HashSet::<_>::from_iter(saved.mods.iter())
        );
        let half = ids.len() / 2;
        let mut swapped = ids.clone();
        swapped.swap(0, 1);
        assert!(matches_live(&req(&ids[..half], ids.len()), &ids));
        assert!(!matches_live(&req(&swapped[..half], ids.len()), &ids));
        let stamp = file
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("DayZ_x64_"));
        let has_gameplay = stamp
            .map(|st| dir.join(format!("script_{st}.log")))
            .is_some_and(|sc| {
                recent(&sc)
                    && read_head(&sc, 2 * 1024 * 1024).is_some_and(|s| gameplay(&s, &server.map))
            });
        if has_gameplay {
            assert_eq!(
                session_logs(&dir, &server, &req(&ids[..half], ids.len())),
                Some(ids.clone())
            );
            assert!(session_logs(&dir, &server, &req(&swapped[..half], ids.len())).is_none());
            println!(
                "Recovered {} IDs from {} with verified gameplay script; rejected swapped order.",
                ids.len(),
                file.file_name().unwrap_or_default().to_string_lossy()
            );
        } else {
            println!(
                "Real RPT {} matched verified history ({} mods); live script log had no [MissionGameplay] ... synchronized on client. marker.",
                file.file_name().unwrap_or_default().to_string_lossy(),
                ids.len()
            );
        }
        Ok(())
    }
}
