//! Pure workspace tag collection and mind-map card tag-filtering helpers.

use std::collections::BTreeSet;

use gloss_core::{Card, WorkspaceSnapshot};

/// Collects all non-empty, trimmed tags across every card in `snapshot`,
/// deduplicated and sorted deterministically in lexicographical order.
#[must_use]
pub fn collect_workspace_tags(snapshot: &WorkspaceSnapshot) -> Vec<String> {
    let mut tags = BTreeSet::new();
    for card in snapshot.cards.values() {
        for tag in &card.tags {
            let trimmed = tag.trim();
            if !trimmed.is_empty() {
                tags.insert(trimmed.to_owned());
            }
        }
    }
    tags.into_iter().collect()
}

/// Returns `true` if `card` should be highlighted under `active_tags`.
///
/// - When `active_tags` is empty (no active filter), always returns `true`.
/// - When `active_tags` is non-empty, uses OR semantics: returns `true` if and
///   only if at least one trimmed tag on `card` is present in `active_tags`.
#[must_use]
pub fn card_matches_tag_filter(card: &Card, active_tags: &BTreeSet<String>) -> bool {
    if active_tags.is_empty() {
        return true;
    }
    card.tags.iter().any(|t| active_tags.contains(t.trim()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use gloss_core::{CardId, Command, DomainEvent, WorkspaceState};

    use super::*;

    fn create_card_with_tags(state: &mut WorkspaceState, tags: Vec<&str>, now_ms: i64) -> CardId {
        let events = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: format!("Card {now_ms}"),
                note_markdown: String::new(),
                tags: tags.into_iter().map(str::to_owned).collect(),
                mindmap: None,
                now_ms,
            })
            .expect("create standalone card");
        match &events[0] {
            DomainEvent::CardCreated(card) => card.id,
            other => panic!("expected CardCreated, got {other:?}"),
        }
    }

    #[test]
    fn collect_workspace_tags_deduplicates_trims_ignores_empty_and_sorts_deterministically() {
        let mut state = WorkspaceState::new();
        assert!(collect_workspace_tags(state.snapshot()).is_empty());

        create_card_with_tags(
            &mut state,
            vec!["  rust  ", "graph", "", "   ", "\t\n", "alpha"],
            1,
        );
        create_card_with_tags(
            &mut state,
            vec!["rust", "  alpha", "beta ", "graph\t", ""],
            2,
        );
        create_card_with_tags(&mut state, vec!["核心概念", "  核心概念  "], 3);

        let tags = collect_workspace_tags(state.snapshot());
        assert_eq!(tags, vec!["alpha", "beta", "graph", "rust", "核心概念"]);
    }

    #[test]
    fn card_matches_tag_filter_handles_empty_single_multi_and_untagged_cards() {
        let mut state = WorkspaceState::new();
        let card_rust_graph = create_card_with_tags(&mut state, vec![" rust ", "graph"], 1);
        let card_ui = create_card_with_tags(&mut state, vec!["ui"], 2);
        let card_untagged = create_card_with_tags(&mut state, vec![], 3);
        let card_blank_tags = create_card_with_tags(&mut state, vec!["", "   "], 4);

        let snap = state.snapshot();
        let c_rust_graph = &snap.cards[&card_rust_graph];
        let c_ui = &snap.cards[&card_ui];
        let c_untagged = &snap.cards[&card_untagged];
        let c_blank = &snap.cards[&card_blank_tags];

        // Empty filter -> matches every card (including untagged).
        let empty = BTreeSet::new();
        assert!(card_matches_tag_filter(c_rust_graph, &empty));
        assert!(card_matches_tag_filter(c_ui, &empty));
        assert!(card_matches_tag_filter(c_untagged, &empty));
        assert!(card_matches_tag_filter(c_blank, &empty));

        // Single-tag filter -> matches trimmed tag, rejects non-matching & untagged.
        let rust_only: BTreeSet<String> = ["rust".to_owned()].into_iter().collect();
        assert!(card_matches_tag_filter(c_rust_graph, &rust_only));
        assert!(!card_matches_tag_filter(c_ui, &rust_only));
        assert!(!card_matches_tag_filter(c_untagged, &rust_only));
        assert!(!card_matches_tag_filter(c_blank, &rust_only));

        // Multi-tag filter -> OR semantics.
        let rust_or_ui: BTreeSet<String> =
            ["rust".to_owned(), "ui".to_owned()].into_iter().collect();
        assert!(card_matches_tag_filter(c_rust_graph, &rust_or_ui));
        assert!(card_matches_tag_filter(c_ui, &rust_or_ui));
        assert!(!card_matches_tag_filter(c_untagged, &rust_or_ui));
        assert!(!card_matches_tag_filter(c_blank, &rust_or_ui));

        // Non-existent tag -> rejects all cards.
        let missing: BTreeSet<String> = ["nonexistent".to_owned()].into_iter().collect();
        assert!(!card_matches_tag_filter(c_rust_graph, &missing));
        assert!(!card_matches_tag_filter(c_ui, &missing));
        assert!(!card_matches_tag_filter(c_untagged, &missing));
        assert!(!card_matches_tag_filter(c_blank, &missing));
    }
}
