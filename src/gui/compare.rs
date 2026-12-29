//! Side-by-side server comparison helper backed by cached verified/joined snapshots.
use super::ServerRow;
use rustc_hash::FxHashSet;

#[derive(Clone, Debug)]
pub struct CompareEntry {
    pub row: ServerRow,
    pub mod_ids: Vec<u64>,
    pub has_snapshot: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompareDiff {
    pub shared: Vec<u64>,
    pub only_a: Vec<u64>,
    pub only_b: Vec<u64>,
    pub missing_a: Vec<u64>,
    pub missing_b: Vec<u64>,
}

pub fn entry_for(row: ServerRow) -> CompareEntry {
    match super::review::previous_snapshot(&row) {
        Some((mod_ids, _)) => CompareEntry {
            row,
            mod_ids,
            has_snapshot: true,
        },
        None => CompareEntry {
            row,
            mod_ids: Vec::new(),
            has_snapshot: false,
        },
    }
}

pub fn compute_compare(
    a_mods: &[u64],
    b_mods: &[u64],
    installed: &FxHashSet<u64>,
) -> CompareDiff {
    let set_a: FxHashSet<u64> = a_mods.iter().copied().collect();
    let set_b: FxHashSet<u64> = b_mods.iter().copied().collect();
    let mut shared = Vec::new();
    let mut only_a = Vec::new();
    let mut only_b = Vec::new();
    let mut missing_a = Vec::new();
    let mut missing_b = Vec::new();

    for &id in a_mods {
        if set_b.contains(&id) {
            shared.push(id);
        } else {
            only_a.push(id);
        }
        if !installed.contains(&id) {
            missing_a.push(id);
        }
    }
    for &id in b_mods {
        if !set_a.contains(&id) {
            only_b.push(id);
        }
        if !installed.contains(&id) {
            missing_b.push(id);
        }
    }
    CompareDiff {
        shared,
        only_a,
        only_b,
        missing_a,
        missing_b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_compare_splits_shared_unique_and_missing() {
        let a = [10u64, 20, 30];
        let b = [20u64, 30, 40, 50];
        let installed: FxHashSet<u64> = [10u64, 20, 40].into_iter().collect();
        let diff = compute_compare(&a, &b, &installed);
        assert_eq!(diff.shared, vec![20, 30]);
        assert_eq!(diff.only_a, vec![10]);
        assert_eq!(diff.only_b, vec![40, 50]);
        assert_eq!(diff.missing_a, vec![30]);
        assert_eq!(diff.missing_b, vec![30, 50]);
    }
}
