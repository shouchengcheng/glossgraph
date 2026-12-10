//! O(1) bidirectional adjacency index for knowledge card semantic links.

use std::collections::HashMap;

use gloss_core::{CardId, CardLink, DomainEvent, LinkId, WorkspaceSnapshot};

/// In-memory bidirectional adjacency index over [`CardLink`]s.
///
/// Maintains outgoing links, incoming links (backlinks), and a direct lookup map
/// by [`LinkId`], keeping all per-card adjacency slices deterministically ordered
/// by [`LinkId`] so incremental updates via [`LinkIndex::apply_event`] remain
/// identical to [`LinkIndex::rebuild`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LinkIndex {
    outgoing: HashMap<CardId, Vec<CardLink>>,
    incoming: HashMap<CardId, Vec<CardLink>>,
    by_id: HashMap<LinkId, CardLink>,
}

impl LinkIndex {
    /// Creates an empty [`LinkIndex`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuilds the full bidirectional link index from a [`WorkspaceSnapshot`].
    #[must_use]
    pub fn rebuild(snapshot: &WorkspaceSnapshot) -> Self {
        let mut index = Self::new();
        for link in snapshot.card_links.values() {
            index.insert_link(link.clone());
        }
        index
    }

    /// Incrementally updates the index in response to a [`DomainEvent`].
    pub fn apply_event(&mut self, event: &DomainEvent) {
        match event {
            DomainEvent::CardLinkCreated(link) => {
                if self.by_id.contains_key(&link.id) {
                    self.remove_link_by_id(link.id);
                }
                self.insert_link(link.clone());
            }
            DomainEvent::CardLinkRemoved(link_id) => {
                self.remove_link_by_id(*link_id);
            }
            DomainEvent::CardRemoved(card_id) => {
                self.remove_links_for_card(*card_id);
            }
            _ => {}
        }
    }

    /// Returns all outgoing links originating from `card_id` in O(1) time.
    #[must_use]
    pub fn outgoing_links(&self, card_id: CardId) -> &[CardLink] {
        self.outgoing.get(&card_id).map_or(&[], Vec::as_slice)
    }

    /// Returns all incoming links (backlinks) targeting `card_id` in O(1) time.
    #[must_use]
    pub fn incoming_links(&self, card_id: CardId) -> &[CardLink] {
        self.incoming.get(&card_id).map_or(&[], Vec::as_slice)
    }

    /// Looks up a link by its [`LinkId`] in O(1) time.
    #[must_use]
    pub fn get(&self, link_id: LinkId) -> Option<&CardLink> {
        self.by_id.get(&link_id)
    }

    /// Returns the number of outgoing links from `card_id` in O(1) time.
    #[must_use]
    pub fn out_degree(&self, card_id: CardId) -> usize {
        self.outgoing.get(&card_id).map_or(0, Vec::len)
    }

    /// Returns the number of incoming links targeting `card_id` in O(1) time.
    #[must_use]
    pub fn in_degree(&self, card_id: CardId) -> usize {
        self.incoming.get(&card_id).map_or(0, Vec::len)
    }

    /// Returns the total number of indexed links.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    /// Returns `true` if no links are indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    fn insert_link(&mut self, link: CardLink) {
        let out_list = self.outgoing.entry(link.source_id).or_default();
        let out_pos = out_list.partition_point(|existing| existing.id < link.id);
        out_list.insert(out_pos, link.clone());

        let in_list = self.incoming.entry(link.target_id).or_default();
        let in_pos = in_list.partition_point(|existing| existing.id < link.id);
        in_list.insert(in_pos, link.clone());

        self.by_id.insert(link.id, link);
    }

    fn remove_link_by_id(&mut self, link_id: LinkId) {
        let Some(link) = self.by_id.remove(&link_id) else {
            return;
        };

        if let Some(out_list) = self.outgoing.get_mut(&link.source_id) {
            out_list.retain(|existing| existing.id != link_id);
            if out_list.is_empty() {
                self.outgoing.remove(&link.source_id);
            }
        }

        if let Some(in_list) = self.incoming.get_mut(&link.target_id) {
            in_list.retain(|existing| existing.id != link_id);
            if in_list.is_empty() {
                self.incoming.remove(&link.target_id);
            }
        }
    }

    fn remove_links_for_card(&mut self, card_id: CardId) {
        if let Some(out_links) = self.outgoing.remove(&card_id) {
            for link in out_links {
                self.by_id.remove(&link.id);
                if let Some(in_list) = self.incoming.get_mut(&link.target_id) {
                    in_list.retain(|existing| existing.id != link.id);
                    if in_list.is_empty() {
                        self.incoming.remove(&link.target_id);
                    }
                }
            }
        }

        if let Some(in_links) = self.incoming.remove(&card_id) {
            for link in in_links {
                self.by_id.remove(&link.id);
                if let Some(out_list) = self.outgoing.get_mut(&link.source_id) {
                    out_list.retain(|existing| existing.id != link.id);
                    if out_list.is_empty() {
                        self.outgoing.remove(&link.source_id);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gloss_core::{Command, WorkspaceState};

    use super::*;

    fn create_card(state: &mut WorkspaceState, title: &str, now_ms: i64) -> CardId {
        let events = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: title.to_string(),
                note_markdown: String::new(),
                tags: Vec::new(),
                mindmap: None,
                now_ms,
            })
            .unwrap();
        match &events[0] {
            DomainEvent::CardCreated(card) => card.id,
            other => panic!("expected CardCreated, got {other:?}"),
        }
    }

    fn apply_and_sync(
        state: &mut WorkspaceState,
        index: &mut LinkIndex,
        cmd: Command,
    ) -> Vec<DomainEvent> {
        let events = state.apply(cmd).unwrap();
        for ev in &events {
            index.apply_event(ev);
        }
        assert_eq!(index, &LinkIndex::rebuild(state.snapshot()));
        events
    }

    #[test]
    fn empty_index_and_o1_bidirectional_queries() {
        let mut state = WorkspaceState::new();
        let empty_index = LinkIndex::new();
        assert!(empty_index.is_empty());
        assert_eq!(empty_index.len(), 0);
        assert_eq!(empty_index, LinkIndex::rebuild(state.snapshot()));

        let c_a = create_card(&mut state, "Card A", 1);
        let c_b = create_card(&mut state, "Card B", 2);
        let c_c = create_card(&mut state, "Card C", 3);
        let c_d = create_card(&mut state, "Card D", 4);

        let ev_ab = state
            .apply(Command::CreateCardLink {
                source_id: c_a,
                target_id: c_b,
                label: Some("supports".to_string()),
                now_ms: 10,
            })
            .unwrap();
        let l_ab = match &ev_ab[0] {
            DomainEvent::CardLinkCreated(l) => l.id,
            _ => unreachable!(),
        };

        let ev_ac = state
            .apply(Command::CreateCardLink {
                source_id: c_a,
                target_id: c_c,
                label: None,
                now_ms: 11,
            })
            .unwrap();
        let l_ac = match &ev_ac[0] {
            DomainEvent::CardLinkCreated(l) => l.id,
            _ => unreachable!(),
        };

        state
            .apply(Command::CreateCardLink {
                source_id: c_b,
                target_id: c_c,
                label: Some("refines".to_string()),
                now_ms: 12,
            })
            .unwrap();
        state
            .apply(Command::CreateCardLink {
                source_id: c_c,
                target_id: c_a,
                label: Some("contrasts".to_string()),
                now_ms: 13,
            })
            .unwrap();

        let index = LinkIndex::rebuild(state.snapshot());
        assert!(!index.is_empty());
        assert_eq!(index.len(), 4);

        assert_eq!(index.out_degree(c_a), 2);
        assert_eq!(index.in_degree(c_a), 1);
        assert_eq!(index.outgoing_links(c_a).len(), 2);
        assert_eq!(index.incoming_links(c_a).len(), 1);
        assert_eq!(index.incoming_links(c_a)[0].source_id, c_c);

        assert_eq!(index.out_degree(c_b), 1);
        assert_eq!(index.in_degree(c_b), 1);
        assert_eq!(index.out_degree(c_c), 1);
        assert_eq!(index.in_degree(c_c), 2);
        assert_eq!(index.out_degree(c_d), 0);
        assert_eq!(index.in_degree(c_d), 0);
        assert!(index.outgoing_links(c_d).is_empty());
        assert!(index.incoming_links(c_d).is_empty());

        let link_ab = index.get(l_ab).unwrap();
        assert_eq!(link_ab.source_id, c_a);
        assert_eq!(link_ab.target_id, c_b);
        assert_eq!(link_ab.label.as_deref(), Some("supports"));
        assert!(index.get(l_ac).is_some());
        assert!(index.get(LinkId::new()).is_none());
    }

    #[test]
    fn incremental_apply_event_matches_rebuild_across_create_remove_undo_redo() {
        let mut state = WorkspaceState::new();
        let mut index = LinkIndex::new();

        let c_a = create_card(&mut state, "A", 1);
        let c_b = create_card(&mut state, "B", 2);
        let c_c = create_card(&mut state, "C", 3);

        let ev1 = apply_and_sync(
            &mut state,
            &mut index,
            Command::CreateCardLink {
                source_id: c_a,
                target_id: c_b,
                label: Some("l1".to_string()),
                now_ms: 10,
            },
        );
        let l1 = match &ev1[0] {
            DomainEvent::CardLinkCreated(l) => l.id,
            _ => unreachable!(),
        };

        let ev2 = apply_and_sync(
            &mut state,
            &mut index,
            Command::CreateCardLink {
                source_id: c_a,
                target_id: c_c,
                label: Some("l2".to_string()),
                now_ms: 11,
            },
        );
        let l2 = match &ev2[0] {
            DomainEvent::CardLinkCreated(l) => l.id,
            _ => unreachable!(),
        };

        apply_and_sync(
            &mut state,
            &mut index,
            Command::CreateCardLink {
                source_id: c_b,
                target_id: c_c,
                label: None,
                now_ms: 12,
            },
        );
        apply_and_sync(
            &mut state,
            &mut index,
            Command::CreateCardLink {
                source_id: c_c,
                target_id: c_a,
                label: None,
                now_ms: 13,
            },
        );

        // Remove l1 and verify remaining links and degrees stay consistent.
        apply_and_sync(
            &mut state,
            &mut index,
            Command::RemoveCardLink { link_id: l1 },
        );
        assert!(index.get(l1).is_none());
        assert_eq!(index.out_degree(c_a), 1);
        assert_eq!(index.in_degree(c_b), 0);

        // Remove l2 so c_a has zero outgoing links.
        apply_and_sync(
            &mut state,
            &mut index,
            Command::RemoveCardLink { link_id: l2 },
        );
        assert_eq!(index.out_degree(c_a), 0);

        // Undo everything step by step, checking exact parity at each step.
        while state.can_undo() {
            apply_and_sync(&mut state, &mut index, Command::Undo);
        }
        assert!(index.is_empty());

        // Redo everything step by step, checking exact parity at each step.
        while state.can_redo() {
            apply_and_sync(&mut state, &mut index, Command::Redo);
        }
        assert_eq!(index.len(), 2);
    }

    #[test]
    fn card_removed_event_cleans_all_incident_links_and_duplicate_create_is_idempotent() {
        let mut index = LinkIndex::new();
        let c1 = CardId::new();
        let c2 = CardId::new();
        let c3 = CardId::new();

        let l12 = CardLink {
            id: LinkId::new(),
            source_id: c1,
            target_id: c2,
            label: Some("1->2".to_string()),
            created_at_ms: 1,
        };
        let l23 = CardLink {
            id: LinkId::new(),
            source_id: c2,
            target_id: c3,
            label: Some("2->3".to_string()),
            created_at_ms: 2,
        };
        let l13 = CardLink {
            id: LinkId::new(),
            source_id: c1,
            target_id: c3,
            label: Some("1->3".to_string()),
            created_at_ms: 3,
        };

        index.apply_event(&DomainEvent::CardLinkCreated(l12.clone()));
        // Re-applying same link id must not duplicate entries.
        index.apply_event(&DomainEvent::CardLinkCreated(l12));
        index.apply_event(&DomainEvent::CardLinkCreated(l23));
        index.apply_event(&DomainEvent::CardLinkCreated(l13.clone()));
        assert_eq!(index.len(), 3);
        assert_eq!(index.out_degree(c1), 2);

        index.apply_event(&DomainEvent::CardRemoved(c2));
        assert_eq!(index.len(), 1);
        assert_eq!(index.out_degree(c2), 0);
        assert_eq!(index.in_degree(c2), 0);
        assert_eq!(index.out_degree(c1), 1);
        assert_eq!(index.in_degree(c3), 1);
        assert_eq!(index.get(l13.id), Some(&l13));
    }
}
