//! Right pane: card details, immutable excerpt snapshot, region preview, notes/tags, and bidirectional links.

use gloss_core::AnchorPayload;

use crate::text_shaper::TextShaper;
use crate::view_model::{truncate_preview, UiIntent, UiLocalState, UiViewModel};

/// Renders the card inspector & bidirectional links pane and appends user intents to `intents`.
pub fn render_inspector_pane(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    shaper: &mut TextShaper,
    intents: &mut Vec<UiIntent>,
) {
    local.sync_selected_card(vm.snapshot, vm.selected_card_id);

    ui.heading("Card Inspector");
    ui.separator();

    let Some(card) = vm
        .selected_card_id
        .and_then(|id| vm.snapshot.cards.get(&id))
    else {
        ui.label("No card selected.");
        ui.add_space(6.0);
        ui.small("Select an annotation in the PDF reader, click a mind map node, or choose a card below:");
        ui.separator();
        ui.label(format!(
            "Workspace: {} docs | {} cards | {} map nodes | {} links",
            vm.snapshot.documents.len(),
            vm.snapshot.cards.len(),
            vm.snapshot.mindmap_nodes.len(),
            vm.snapshot.card_links.len()
        ));
        if !vm.snapshot.cards.is_empty() {
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt("inspector_card_list_empty")
                .show(ui, |ui| {
                    for card in vm.snapshot.cards.values() {
                        let preview = truncate_preview(&card.excerpt_text, 34);
                        let label = if preview.is_empty() {
                            format!("Card {}", truncate_preview(&card.id.to_string(), 8))
                        } else {
                            preview
                        };
                        if ui.button(label).clicked() {
                            intents.push(UiIntent::SelectCard(card.id));
                        }
                    }
                });
        }
        return;
    };

    egui::ScrollArea::vertical()
        .id_salt("inspector_card_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Read-only source excerpt snapshot
            ui.group(|ui| {
                ui.label(egui::RichText::new("Source Excerpt (Immutable)").strong());
                if card.excerpt_text.trim().is_empty() {
                    ui.small("(Empty excerpt)");
                } else {
                    ui.label(&card.excerpt_text);
                }
            });

            ui.add_space(4.0);

            // Anchor metadata + Jump to Source + Region crop thumbnail
            if let Some(anchor) = card.anchor_id.and_then(|aid| vm.snapshot.anchors.get(&aid)) {
                let doc_title = vm
                    .snapshot
                    .documents
                    .get(&anchor.doc_id)
                    .map_or("Unknown document", |d| d.title.as_str());

                ui.group(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "Source: {} — Page {}",
                            truncate_preview(doc_title, 24),
                            anchor.page_idx + 1
                        ));
                        if ui.button("Jump to Source").clicked() {
                            intents.push(UiIntent::JumpToCardSource { card_id: card.id });
                        }
                    });

                    if let AnchorPayload::Region {
                        image_blob_hash, ..
                    } = &anchor.payload
                    {
                        if let Some(preview) = vm.region_preview {
                            if preview.blob_hash == image_blob_hash {
                                let tex = egui::load::SizedTexture::new(
                                    preview.texture_id,
                                    egui::vec2(
                                        preview.size_px[0].max(1) as f32,
                                        preview.size_px[1].max(1) as f32,
                                    ),
                                );
                                let max_w = ui.available_width().max(64.0);
                                ui.add(
                                    egui::Image::from_texture(tex)
                                        .max_size(egui::vec2(max_w, 180.0)),
                                );
                            } else {
                                ui.small(format!(
                                    "Region snapshot ({})",
                                    truncate_preview(image_blob_hash, 16)
                                ));
                            }
                        } else {
                            ui.small(format!(
                                "Region snapshot ({})",
                                truncate_preview(image_blob_hash, 16)
                            ));
                        }
                    }
                });
            } else {
                ui.small("Standalone card (not anchored to a PDF excerpt).");
            }

            // Mind map membership action
            let map_nodes: Vec<_> = vm
                .snapshot
                .mindmap_nodes
                .values()
                .filter(|n| n.card_id == card.id)
                .collect();
            if map_nodes.is_empty() {
                if ui.button("Add to Mind Map").clicked() {
                    intents.push(UiIntent::AddCardToMindMap {
                        card_id: card.id,
                        parent_id: vm.selected_node_id,
                    });
                }
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.small(format!("On Mind Map ({} node(s))", map_nodes.len()));
                    if let Some(node) = map_nodes.first() {
                        if vm.selected_node_id != Some(node.id)
                            && ui.small_button("Focus Node").clicked()
                        {
                            intents.push(UiIntent::SelectMindMapNode(node.id));
                        }
                    }
                });
            }

            ui.separator();

            // Editable Markdown note + live TextShaper metrics
            ui.label(egui::RichText::new("Markdown Note").strong());
            ui.add(
                egui::TextEdit::multiline(&mut local.note_draft)
                    .desired_rows(5)
                    .desired_width(f32::INFINITY)
                    .hint_text("Write Markdown notes..."),
            );
            let wrap_width = ui.available_width().max(120.0);
            let shaped = shaper.measure_wrapped_text(&local.note_draft, 13.0, 18.0, wrap_width);
            ui.horizontal(|ui| {
                ui.small(format!(
                    "{} lines | {:.0}x{:.0}px",
                    shaped.line_count, shaped.width, shaped.height
                ));
                if ui
                    .add_enabled(
                        local.note_draft != card.note_markdown,
                        egui::Button::new("Save Note"),
                    )
                    .clicked()
                {
                    intents.push(UiIntent::UpdateCardNote {
                        card_id: card.id,
                        note_markdown: local.note_draft.clone(),
                    });
                }
            });

            ui.separator();

            // Editable comma-separated tags
            ui.label(egui::RichText::new("Tags (comma-separated)").strong());
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut local.tags_draft)
                        .desired_width((ui.available_width() - 78.0).max(60.0))
                        .hint_text("tag1, tag2"),
                );
                if ui.button("Save Tags").clicked() {
                    let tags = local
                        .tags_draft
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    intents.push(UiIntent::UpdateCardTags {
                        card_id: card.id,
                        tags,
                    });
                }
            });

            ui.separator();

            // Bidirectional Links Panel
            ui.label(egui::RichText::new("Bidirectional Links").strong());

            let outgoing = vm.link_index.outgoing_links(card.id);
            ui.label(format!("Outgoing Links ({})", outgoing.len()));
            if outgoing.is_empty() {
                ui.small("No outgoing links.");
            } else {
                for link in outgoing {
                    let target_title = vm.snapshot.cards.get(&link.target_id).map_or_else(
                        || "(Missing card)".to_owned(),
                        |c| truncate_preview(&c.excerpt_text, 24),
                    );
                    let display = match &link.label {
                        Some(lbl) if !lbl.trim().is_empty() => {
                            format!("[{}] -> {}", truncate_preview(lbl, 12), target_title)
                        }
                        _ => format!("-> {target_title}"),
                    };
                    ui.horizontal(|ui| {
                        if ui.button(display).clicked() {
                            intents.push(UiIntent::SelectCard(link.target_id));
                        }
                        if ui.small_button("x").clicked() {
                            intents.push(UiIntent::RemoveCardLink { link_id: link.id });
                        }
                    });
                }
            }

            ui.add_space(4.0);

            let incoming = vm.link_index.incoming_links(card.id);
            ui.label(format!("Backlinks ({})", incoming.len()));
            if incoming.is_empty() {
                ui.small("No incoming backlinks.");
            } else {
                for link in incoming {
                    let source_title = vm.snapshot.cards.get(&link.source_id).map_or_else(
                        || "(Missing card)".to_owned(),
                        |c| truncate_preview(&c.excerpt_text, 24),
                    );
                    let display = match &link.label {
                        Some(lbl) if !lbl.trim().is_empty() => {
                            format!("{} -[{}]->", source_title, truncate_preview(lbl, 12))
                        }
                        _ => format!("{source_title} ->"),
                    };
                    ui.horizontal(|ui| {
                        if ui.button(display).clicked() {
                            intents.push(UiIntent::SelectCard(link.source_id));
                        }
                        if ui.small_button("x").clicked() {
                            intents.push(UiIntent::RemoveCardLink { link_id: link.id });
                        }
                    });
                }
            }

            ui.add_space(6.0);

            // Create Link form (target card dropdown excluding self)
            if local
                .link_target_card_id
                .is_some_and(|tid| tid == card.id || !vm.snapshot.cards.contains_key(&tid))
            {
                local.link_target_card_id = None;
            }

            ui.group(|ui| {
                ui.label("Create Link");
                let target_preview = local
                    .link_target_card_id
                    .and_then(|tid| vm.snapshot.cards.get(&tid))
                    .map_or_else(
                        || "Select target card...".to_owned(),
                        |c| truncate_preview(&c.excerpt_text, 26),
                    );
                egui::ComboBox::from_id_salt(("inspector_link_target", card.id))
                    .selected_text(target_preview)
                    .width(ui.available_width().max(120.0))
                    .show_ui(ui, |ui| {
                        for candidate in vm.snapshot.cards.values() {
                            if candidate.id == card.id {
                                continue;
                            }
                            let selected = local.link_target_card_id == Some(candidate.id);
                            let label = truncate_preview(&candidate.excerpt_text, 32);
                            let shown = if label.is_empty() {
                                format!("Card {}", truncate_preview(&candidate.id.to_string(), 8))
                            } else {
                                label
                            };
                            if ui.selectable_label(selected, shown).clicked() {
                                local.link_target_card_id = Some(candidate.id);
                            }
                        }
                    });

                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut local.link_label_draft)
                            .desired_width((ui.available_width() - 80.0).max(60.0))
                            .hint_text("Link label (optional)"),
                    );
                    let can_add = local
                        .link_target_card_id
                        .is_some_and(|tid| tid != card.id && vm.snapshot.cards.contains_key(&tid));
                    if ui
                        .add_enabled(can_add, egui::Button::new("Add Link"))
                        .clicked()
                    {
                        if let Some(target_id) = local.link_target_card_id {
                            let trimmed = local.link_label_draft.trim();
                            let label = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_owned())
                            };
                            intents.push(UiIntent::CreateCardLink {
                                source_id: card.id,
                                target_id,
                                label,
                            });
                            local.link_label_draft.clear();
                        }
                    }
                });
            });
        });
}
