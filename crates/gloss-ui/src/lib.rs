#![forbid(unsafe_code)]
//! Pure Rust UI projection and input capture layer for GlossGraph.

pub mod command_palette;
pub mod doc_library;
pub mod gpu;
pub mod help_overlay;
pub mod inspector_pane;
pub mod markdown_view;
pub mod mindmap_pane;
pub mod reader_pane;
pub mod shortcuts;
pub mod text_shaper;
pub mod theme;
pub mod toast;
pub mod view_model;

pub use gpu::{build_page_texture_descriptor, describe_wgpu_adapter, PDF_PAGE_TEXTURE_FORMAT};
pub use markdown_view::{
    render_markdown_blocks, CachedMarkdown, MarkdownRenderCache, MdBlock, MdSpan,
    MARKDOWN_CACHE_CAPACITY,
};
pub use shortcuts::process_global_shortcuts;
pub use text_shaper::{TextMetrics, TextShaper};
pub use theme::{apply_theme, install_cjk_fallback_fonts};
pub use toast::{ToastKind, ToastMessage, ToastState, DEFAULT_TOAST_DURATION_SECS};
pub use view_model::{
    anchor_pulse_intensity, apply_region_move_delta, apply_region_resize_handle,
    build_direction_prefetch_plan, clamp_split_ratio, clamp_to_viewport,
    collect_mindmap_node_sizes, compute_continuous_doc_layout, compute_fit_to_view_camera,
    compute_mindmap_card_body_size, compute_mindmap_image_size, compute_mindmap_node_size,
    compute_mindmap_node_total_size, compute_mindmap_note_box_extra_height,
    compute_reader_page_layout, compute_visible_page_window, eval_cubic_bezier,
    hit_test_marquee_nodes, mindmap_node_pulse_intensity, node_focus_pulse_intensity,
    norm_rect_to_screen, point_to_cubic_bezier_dist_sq, position_popover_outside_rect,
    sample_split_animation, screen_rect_to_norm, screen_to_world, truncate_preview,
    world_to_screen, ActiveBatchDrag, ActiveNodeDrag, ActiveRegionMove, ActiveRegionResize,
    AnchorPulse, CardPoolFilter, CardRegionTexture, ContinuousDocLayout, InspectorTab, KeyPrefix,
    PageLayoutSlot, PageRenderPlanItem, PageTextureView, PendingKeyPrefix, PendingReaderSelection,
    ReaderPageLayout, ReaderRenderPriority, ReaderToolMode, RegionPreview, RegionResizeHandle,
    ScrollDirection, SplitAnimation, UiIntent, UiLocalState, UiViewModel, WorkspaceFocusPane,
    WorkspaceLayoutMode, ANCHOR_PULSE_DURATION_SECS, DEFAULT_PAGE_SIZE_PT, DEFAULT_SPLIT_RATIO,
    DIVIDER_DEBOUNCE_MS, DIVIDER_HIT_WIDTH_PT, KEY_PREFIX_TIMEOUT_MS, MAX_SPLIT_RATIO,
    MIN_READER_PAGE_WIDTH_PT, MIN_SPLIT_RATIO, PAGE_VERTICAL_GAP_PT, PASS2_HIRES_SETTLE_MS,
    READER_BOTTOM_PADDING_PT, READER_HORIZONTAL_MARGIN_PT, REGION_MOVE_COMMIT_THRESHOLD_PT,
    SPLIT_ANIM_DURATION_MS, SUBTILE_ZOOM_THRESHOLD, VIEWPORT_CLAMP_MARGIN,
};

/// Projects `vm` onto the root `egui::Context` and collects user intents for this frame.
///
/// Note: Call this when the root `Ui` is not already borrowed (e.g. inside `Context::run_pass`).
/// If you already hold a root `&mut egui::Ui` (e.g. inside `Context::run_ui` or `eframe::App::ui`),
/// call [`render_workspace_ui`] directly.
#[must_use]
pub fn render_workspace(
    ctx: &egui::Context,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    shaper: &mut TextShaper,
) -> Vec<UiIntent> {
    ctx.root_ui(|ui| render_workspace_ui(ui, vm, local, shaper))
}

/// Projects `vm` into an existing root `egui::Ui` and collects user intents for this frame.
#[must_use]
pub fn render_workspace_ui(
    ui: &mut egui::Ui,
    vm: &UiViewModel<'_>,
    local: &mut UiLocalState,
    shaper: &mut TextShaper,
) -> Vec<UiIntent> {
    let mut intents = Vec::new();
    let ctx = ui.ctx().clone();
    let now_secs = ctx.input(|i| i.time);

    local.sync_selected_card(vm.snapshot, vm.selected_card_id);
    local.sync_focus_pulse(vm.focused_anchor_id, now_secs);
    local.sync_status_toast(vm.status_message, vm.status_undoable, now_secs);
    local
        .selected_node_ids
        .retain(|id| vm.snapshot.mindmap_nodes.contains_key(id));
    if local
        .hoist_root_node_id
        .is_some_and(|id| !vm.snapshot.mindmap_nodes.contains_key(&id))
    {
        local.hoist_root_node_id = None;
    }
    if local
        .inline_edit_node_id
        .is_some_and(|id| !vm.snapshot.mindmap_nodes.contains_key(&id))
    {
        local.inline_edit_node_id = None;
    }
    if let Some(sel_id) = vm
        .selected_node_id
        .filter(|id| vm.snapshot.mindmap_nodes.contains_key(id))
    {
        if local.selected_node_ids.is_empty()
            || (local.selected_node_ids.len() == 1 && !local.selected_node_ids.contains(&sel_id))
        {
            local.selected_node_ids.clear();
            local.selected_node_ids.insert(sel_id);
        }
    }

    if vm.focus_sidebar_card_request != local.last_handled_sidebar_card_focus {
        local.last_handled_sidebar_card_focus = vm.focus_sidebar_card_request;
        if vm.focus_sidebar_card_request.is_some() {
            local.inspector_open = true;
            local.inspector_tab = InspectorTab::CardPool;
            local.card_pool_filter = CardPoolFilter::All;
        }
    }

    shortcuts::process_global_shortcuts(&ctx, vm, local, &mut intents);

    // Detect external files dropped onto the window and emit ImportExternalDocuments
    let dropped_paths: Vec<std::path::PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| !p.as_os_str().is_empty())
            .collect()
    });
    if !dropped_paths.is_empty() {
        intents.push(UiIntent::ImportExternalDocuments(dropped_paths));
    }

    // Ultra-slim <= 32px Chinese top bar
    egui::Panel::top("gloss_top_bar")
        .exact_size(theme::TOP_BAR_HEIGHT)
        .frame(
            egui::Frame::NONE
                .fill(theme::SURFACE_PRIMARY)
                .stroke(egui::Stroke::new(1.0, theme::BORDER_SUBTLE))
                .inner_margin(egui::Margin::symmetric(
                    theme::SPACE_MD as i8,
                    theme::SPACE_XS as i8,
                )),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("GlossGraph")
                        .size(theme::FONT_SUBHEAD)
                        .color(theme::TEXT_PRIMARY)
                        .strong(),
                )
                .on_hover_text(format!("渲染后端：{}", vm.backend_status));

                ui.separator();

                let folder_label = vm.vault_dir_name.map_or_else(
                    || "📁 选择工作文件夹".to_owned(),
                    |name| format!("📁 {}", truncate_preview(name, 16)),
                );
                let folder_tooltip = vm.vault_dir_path.map_or_else(
                    || "选择或切换本地工作文件夹".to_owned(),
                    |path| format!("当前工作文件夹：{path}\n点击切换工作文件夹"),
                );
                if ui
                    .button(folder_label)
                    .on_hover_text(folder_tooltip)
                    .clicked()
                {
                    intents.push(UiIntent::RequestOpenVaultFolderDialog);
                }

                let active_doc = vm
                    .active_doc_id
                    .and_then(|id| vm.snapshot.documents.get(&id));
                let selected_doc_label = active_doc.map_or_else(
                    || "选择文档…".to_owned(),
                    |d| {
                        format!(
                            "[{}] {}",
                            d.format.badge_label(),
                            truncate_preview(&d.title, 18)
                        )
                    },
                );
                let mut sorted_docs: Vec<&gloss_core::Document> =
                    vm.snapshot.documents.values().collect();
                sorted_docs.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)));

                let combo_resp = egui::ComboBox::from_id_salt("top_doc_switcher")
                    .selected_text(selected_doc_label)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        if sorted_docs.is_empty() {
                            ui.label(
                                egui::RichText::new("当前工作文件夹暂无文档")
                                    .size(theme::FONT_CAPTION)
                                    .color(theme::TEXT_TERTIARY),
                            );
                        } else {
                            for doc in &sorted_docs {
                                let selected = vm.active_doc_id == Some(doc.id);
                                let path_ok =
                                    vm.doc_path_exists.get(&doc.id).copied().unwrap_or(true);
                                ui.horizontal(|ui| {
                                    egui::Frame::NONE
                                        .fill(theme::SURFACE_SECONDARY)
                                        .corner_radius(theme::corner_sm())
                                        .stroke(egui::Stroke::new(1.0, theme::BORDER_STRONG))
                                        .inner_margin(egui::Margin::symmetric(
                                            theme::SPACE_XS as i8,
                                            1,
                                        ))
                                        .show(ui, |ui| {
                                            ui.label(
                                                egui::RichText::new(doc.format.badge_label())
                                                    .size(theme::FONT_CAPTION)
                                                    .color(theme::ACCENT)
                                                    .strong(),
                                            );
                                        });
                                    let row_label = match doc
                                        .relative_path
                                        .as_deref()
                                        .filter(|p| p.contains('/'))
                                    {
                                        Some(rel) => format!(
                                            "{} ({})",
                                            truncate_preview(&doc.title, 18),
                                            truncate_preview(rel, 14)
                                        ),
                                        None => truncate_preview(&doc.title, 24),
                                    };
                                    if ui.selectable_label(selected, row_label).clicked()
                                        && !selected
                                    {
                                        intents.push(UiIntent::SelectDocument(doc.id));
                                    }
                                    if !path_ok {
                                        ui.label(
                                            egui::RichText::new("缺失")
                                                .size(theme::FONT_CAPTION)
                                                .color(theme::STATUS_WARNING),
                                        );
                                    }
                                    let del_btn = egui::Button::new(
                                        egui::RichText::new("删除")
                                            .size(theme::FONT_CAPTION)
                                            .color(theme::STATUS_DANGER),
                                    )
                                    .small();
                                    if ui
                                        .add(del_btn)
                                        .on_hover_text("移除文档记录（可选将原文件移入回收目录）")
                                        .clicked()
                                    {
                                        local.doc_library_open = true;
                                        local.pending_delete_doc_id = Some(doc.id);
                                        local.delete_doc_move_to_trash = false;
                                    }
                                });
                            }
                        }
                        ui.separator();
                        if ui.button("文档库管理…").clicked() {
                            local.doc_library_open = true;
                            local.pending_delete_doc_id = None;
                            local.delete_doc_move_to_trash = false;
                        }
                        if ui.button("导入文档 (C-x C-f)").clicked() {
                            intents.push(UiIntent::RequestOpenDocumentDialog);
                        }
                        if let Some(doc) = active_doc {
                            if ui
                                .button("重新定位文档路径…")
                                .on_hover_text(format!("当前路径：{}", doc.file_path))
                                .clicked()
                            {
                                intents.push(UiIntent::RequestRelocateDocumentDialog {
                                    doc_id: doc.id,
                                });
                            }
                        }
                    });
                let dropdown_open = combo_resp.inner.is_some();
                if dropdown_open && !local.pdf_dropdown_was_open {
                    intents.push(UiIntent::RefreshVaultFolder);
                }
                local.pdf_dropdown_was_open = dropdown_open;

                ui.separator();

                // Compact Apple-HIG 3-segment view switcher (文档 | 分栏 | 脑图)
                let now_bar = std::time::Instant::now();
                egui::Frame::NONE
                    .fill(theme::SURFACE_SECONDARY)
                    .corner_radius(theme::corner_sm())
                    .stroke(egui::Stroke::new(1.0, theme::BORDER_SUBTLE))
                    .inner_margin(egui::Margin::symmetric(2, 1))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                        ui.horizontal(|ui| {
                            for (mode, label, tip) in [
                                (
                                    WorkspaceLayoutMode::DocumentOnly,
                                    "文档",
                                    "全屏文档视图 (M-1 / C-x 1)",
                                ),
                                (
                                    WorkspaceLayoutMode::Split,
                                    "分栏",
                                    "左右分栏视图 (M-2 / C-x 2)",
                                ),
                                (
                                    WorkspaceLayoutMode::MindMapOnly,
                                    "脑图",
                                    "全屏脑图视图 (M-3 / C-x 1)",
                                ),
                            ] {
                                let active = local.layout_mode == mode;
                                let mut btn = egui::Button::new(
                                    egui::RichText::new(label).size(theme::FONT_CAPTION).color(
                                        if active {
                                            theme::TEXT_PRIMARY
                                        } else {
                                            theme::TEXT_SECONDARY
                                        },
                                    ),
                                )
                                .corner_radius(theme::corner_sm())
                                .small();
                                if active {
                                    btn = btn
                                        .fill(theme::ACCENT_SOFT)
                                        .stroke(egui::Stroke::new(1.0, theme::ACCENT));
                                } else {
                                    btn = btn.fill(theme::TRANSPARENT).stroke(egui::Stroke::NONE);
                                }
                                if ui.add(btn).on_hover_text(tip).clicked() && !active {
                                    local.transition_layout_mode(mode, now_bar);
                                    ctx.request_repaint();
                                }
                            }
                        });
                    });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let help_resp = ui.add(egui::Button::selectable(local.help_overlay_open, "?"));
                    if help_resp
                        .on_hover_text("快捷键与功能说明 (C-h ? / F1)")
                        .clicked()
                    {
                        local.help_overlay_open = !local.help_overlay_open;
                    }

                    let inspector_resp =
                        ui.add(egui::Button::selectable(local.inspector_open, "检查器"));
                    if inspector_resp
                        .on_hover_text("展开/收起右侧卡片详情与双链抽屉 (C-x 0 / Ctrl+I)")
                        .clicked()
                    {
                        local.inspector_open = !local.inspector_open;
                    }

                    if ui
                        .button("自动排版")
                        .on_hover_text("对脑图森林执行自动树形排版 (C-c r)")
                        .clicked()
                    {
                        intents.push(UiIntent::AutoLayoutMindMap);
                    }

                    if ui
                        .button("命令 M-x")
                        .on_hover_text("打开命令与卡片/双链快搜面板 (M-x / Ctrl+K)")
                        .clicked()
                    {
                        local.command_palette_open = !local.command_palette_open;
                        if local.command_palette_open {
                            local.command_palette_query.clear();
                            local.command_palette_selected_idx = 0;
                        }
                    }

                    if ui
                        .add_enabled(vm.can_redo, egui::Button::new("重做"))
                        .on_hover_text("重做 (C-S-/ / Ctrl+Shift+Z)")
                        .clicked()
                    {
                        intents.push(UiIntent::Redo);
                    }

                    if ui
                        .add_enabled(vm.can_undo, egui::Button::new("撤销"))
                        .on_hover_text("撤销 (C-/ / Ctrl+Z)")
                        .clicked()
                    {
                        intents.push(UiIntent::Undo);
                    }
                });
            });
        });

    // Minimal Apple-HIG single-row open-document tab strip directly below the top bar
    if !vm.open_doc_tabs.is_empty() {
        egui::Panel::top("gloss_doc_tabs_bar")
            .exact_size(theme::TOP_BAR_HEIGHT)
            .frame(
                egui::Frame::NONE
                    .fill(theme::SURFACE_SECONDARY)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER_SUBTLE))
                    .inner_margin(egui::Margin::symmetric(
                        theme::SPACE_SM as i8,
                        theme::SPACE_XS as i8,
                    )),
            )
            .show(ui, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("gloss_open_doc_tabs_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(theme::SPACE_XS, 0.0);
                        ui.horizontal(|ui| {
                            for &doc_id in vm.open_doc_tabs {
                                let Some(doc) = vm.snapshot.documents.get(&doc_id) else {
                                    continue;
                                };
                                let is_active = vm.active_doc_id == Some(doc_id);
                                let tab_fill = if is_active {
                                    theme::SURFACE_PRIMARY
                                } else {
                                    theme::TRANSPARENT
                                };
                                let tab_stroke = if is_active {
                                    egui::Stroke::new(1.0, theme::BORDER_STRONG)
                                } else {
                                    egui::Stroke::new(1.0, theme::BORDER_SUBTLE)
                                };
                                let tab_resp = egui::Frame::NONE
                                    .fill(tab_fill)
                                    .corner_radius(theme::corner_sm())
                                    .stroke(tab_stroke)
                                    .inner_margin(egui::Margin::symmetric(theme::SPACE_SM as i8, 2))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing =
                                            egui::vec2(theme::SPACE_XS, 0.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new(doc.format.badge_label())
                                                    .size(theme::FONT_CAPTION)
                                                    .color(theme::ACCENT)
                                                    .strong(),
                                            );
                                            let title_color = if is_active {
                                                theme::TEXT_PRIMARY
                                            } else {
                                                theme::TEXT_SECONDARY
                                            };
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        egui::RichText::new(truncate_preview(
                                                            &doc.title, 18,
                                                        ))
                                                        .size(theme::FONT_CAPTION)
                                                        .color(title_color),
                                                    )
                                                    .frame(false),
                                                )
                                                .on_hover_text(doc.file_path.as_str())
                                                .clicked()
                                                && !is_active
                                            {
                                                intents.push(UiIntent::SelectDocument(doc_id));
                                            }
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        egui::RichText::new("×")
                                                            .size(theme::FONT_CAPTION)
                                                            .color(theme::TEXT_TERTIARY),
                                                    )
                                                    .frame(false),
                                                )
                                                .on_hover_text(
                                                    "关闭标签并释放内存 (C-x k / Ctrl+W)",
                                                )
                                                .clicked()
                                            {
                                                intents.push(UiIntent::CloseDocumentTab(doc_id));
                                            }
                                        });
                                    });
                                if is_active {
                                    let r = tab_resp.response.rect;
                                    ui.painter().hline(
                                        r.min.x + theme::SPACE_XS..=r.max.x - theme::SPACE_XS,
                                        r.max.y - 1.0,
                                        egui::Stroke::new(2.0, theme::ACCENT),
                                    );
                                }
                            }
                        });
                    });
            });
    }

    // Progressive-disclosure right drawer: ONLY rendered when inspector_open == true
    if local.inspector_open {
        egui::Panel::right("gloss_inspector_pane")
            .resizable(false)
            .exact_size(theme::INSPECTOR_WIDTH)
            .min_size(theme::INSPECTOR_WIDTH)
            .max_size(theme::INSPECTOR_WIDTH)
            .frame(
                egui::Frame::NONE
                    .fill(theme::SURFACE_PRIMARY)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER_SUBTLE))
                    .inner_margin(egui::Margin::same(theme::SPACE_MD as i8)),
            )
            .show(ui, |ui| {
                let inner_max_w = (theme::INSPECTOR_WIDTH - 2.0 * theme::SPACE_MD - 2.0).max(160.0);
                ui.set_min_width(inner_max_w);
                ui.set_max_width(inner_max_w);
                inspector_pane::render_inspector_pane(ui, vm, local, shaper, &mut intents);
            });
    }

    // Controlled two-column split with tri-state fullscreen mode & 220ms Cubic Ease-Out animation
    let frame_now = std::time::Instant::now();
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(theme::SURFACE_CANVAS))
        .show(ui, |ui| {
            let main_rect = ui.available_rect_before_wrap();
            let now = frame_now;
            local.split_ratio = clamp_split_ratio(local.split_ratio);

            // Advance 220ms Cubic Ease-Out layout animation if active
            let mut effective_ratio = if let Some(anim) = local.split_anim {
                let elapsed_ms =
                    now.saturating_duration_since(anim.started_at).as_secs_f32() * 1000.0;
                let (ratio, finished) =
                    sample_split_animation(anim.from, anim.to, elapsed_ms, anim.duration_ms as f32);
                if finished {
                    local.split_anim = None;
                    local.divider_render_pending = true;
                    if local.layout_mode == WorkspaceLayoutMode::Split {
                        local.split_ratio = clamp_split_ratio(anim.to);
                        local.last_split_ratio = local.split_ratio;
                    }
                    anim.to
                } else {
                    ctx.request_repaint();
                    ratio
                }
            } else {
                match local.layout_mode {
                    WorkspaceLayoutMode::Split => local.split_ratio,
                    WorkspaceLayoutMode::DocumentOnly => 1.0,
                    WorkspaceLayoutMode::MindMapOnly => 0.0,
                }
            };

            let show_divider =
                local.layout_mode == WorkspaceLayoutMode::Split && local.split_anim.is_none();

            let (primary_pressed, primary_down, press_origin_opt, latest_pos_opt) =
                ctx.input(|i| {
                    (
                        i.pointer.primary_pressed(),
                        i.pointer.primary_down(),
                        i.pointer.press_origin(),
                        i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()),
                    )
                });

            if show_divider {
                let prev_divider_x = (main_rect.min.x + main_rect.width() * local.split_ratio)
                    .clamp(
                        main_rect.min.x + 1.0,
                        (main_rect.max.x - 1.0).max(main_rect.min.x + 1.0),
                    );
                let prev_hit_rect = egui::Rect::from_center_size(
                    egui::pos2(prev_divider_x, main_rect.center().y),
                    egui::vec2(DIVIDER_HIT_WIDTH_PT, main_rect.height().max(1.0)),
                );

                // Pre-sync divider drag/release state before rendering reader_pane so
                // SyncVisiblePages is suppressed on the very first drag frame and fires on release.
                if local.is_dragging_divider {
                    if !primary_down {
                        local.is_dragging_divider = false;
                    } else if main_rect.width() > 1.0 {
                        if let Some(ptr) = latest_pos_opt {
                            local.split_ratio =
                                clamp_split_ratio((ptr.x - main_rect.min.x) / main_rect.width());
                            local.last_split_ratio = local.split_ratio;
                            local.divider_last_drag_at = Some(now);
                            local.divider_render_pending = true;
                        }
                    }
                } else if primary_down
                    && press_origin_opt.is_some_and(|p| prev_hit_rect.contains(p))
                {
                    if let (Some(origin), Some(curr)) = (press_origin_opt, latest_pos_opt) {
                        if (curr.x - origin.x).abs() >= 1.0 && main_rect.width() > 1.0 {
                            local.split_ratio =
                                clamp_split_ratio((curr.x - main_rect.min.x) / main_rect.width());
                            local.last_split_ratio = local.split_ratio;
                            local.is_dragging_divider = true;
                            local.divider_last_drag_at = Some(now);
                            local.divider_render_pending = true;
                        }
                    }
                }
                effective_ratio = clamp_split_ratio(local.split_ratio);
            } else {
                local.is_dragging_divider = false;
            }

            let clamped_eff = effective_ratio.clamp(0.0, 1.0);
            let show_reader = clamped_eff > 0.005;
            let show_mindmap = clamped_eff < 0.995;

            let divider_x = if show_reader && show_mindmap {
                (main_rect.min.x + main_rect.width() * clamped_eff).clamp(
                    main_rect.min.x + 1.0,
                    (main_rect.max.x - 1.0).max(main_rect.min.x + 1.0),
                )
            } else if show_reader {
                main_rect.max.x
            } else {
                main_rect.min.x
            };

            let reader_rect = if show_reader && !show_mindmap {
                main_rect
            } else {
                egui::Rect::from_min_max(main_rect.min, egui::pos2(divider_x, main_rect.max.y))
            };
            let mindmap_rect = if show_mindmap && !show_reader {
                main_rect
            } else {
                egui::Rect::from_min_max(egui::pos2(divider_x, main_rect.min.y), main_rect.max)
            };

            let hit_rect = egui::Rect::from_center_size(
                egui::pos2(divider_x, main_rect.center().y),
                egui::vec2(DIVIDER_HIT_WIDTH_PT, main_rect.height().max(1.0)),
            );

            // Track active_focus_pane on primary mouse press inside reader or mindmap pane
            if primary_pressed
                && !local.command_palette_open
                && !local.help_overlay_open
                && !local.doc_library_open
            {
                if let Some(pos) = press_origin_opt.or(latest_pos_opt) {
                    let on_divider = show_divider && hit_rect.contains(pos);
                    if !on_divider {
                        if show_reader && reader_rect.contains(pos) {
                            local.active_focus_pane = WorkspaceFocusPane::Document;
                        } else if show_mindmap && mindmap_rect.contains(pos) {
                            local.active_focus_pane = WorkspaceFocusPane::MindMap;
                        }
                    }
                }
            }

            if show_reader {
                let mut reader_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("gloss_reader_split_pane")
                        .max_rect(reader_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                reader_ui.shrink_clip_rect(reader_rect);
                reader_pane::render_reader_pane(&mut reader_ui, vm, local, &mut intents);
            }

            if show_mindmap {
                let mut mindmap_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("gloss_mindmap_split_pane")
                        .max_rect(mindmap_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                mindmap_ui.shrink_clip_rect(mindmap_rect);
                mindmap_pane::render_mindmap_pane(&mut mindmap_ui, vm, local, &mut intents);
            }

            if show_divider {
                // Interact divider AFTER child panes so the 10pt hit rect sits on top in z-order.
                let divider_resp = ui.interact(
                    hit_rect,
                    ui.make_persistent_id("gloss_split_divider"),
                    egui::Sense::click_and_drag(),
                );

                if divider_resp.double_clicked() {
                    local.split_ratio = 0.50;
                    local.last_split_ratio = 0.50;
                    local.is_dragging_divider = false;
                    local.divider_last_drag_at = None;
                    local.divider_render_pending = true;
                } else if divider_resp.dragged_by(egui::PointerButton::Primary) {
                    if main_rect.width() > 1.0 {
                        if let Some(ptr) = divider_resp
                            .interact_pointer_pos()
                            .or_else(|| ctx.pointer_latest_pos())
                        {
                            local.split_ratio =
                                clamp_split_ratio((ptr.x - main_rect.min.x) / main_rect.width());
                            local.last_split_ratio = local.split_ratio;
                        }
                    }
                    local.is_dragging_divider = true;
                    local.divider_last_drag_at = Some(now);
                    local.divider_render_pending = true;
                } else if divider_resp.drag_stopped_by(egui::PointerButton::Primary) {
                    local.is_dragging_divider = false;
                } else if local.is_dragging_divider {
                    let debounce_elapsed = local.divider_last_drag_at.is_some_and(|t| {
                        now.saturating_duration_since(t)
                            >= std::time::Duration::from_millis(DIVIDER_DEBOUNCE_MS)
                    });
                    if !primary_down || debounce_elapsed {
                        local.is_dragging_divider = false;
                    }
                }

                let divider_active =
                    divider_resp.hovered() || divider_resp.dragged() || local.is_dragging_divider;
                if divider_active {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }

                // Crisp 1px visual divider line
                let line_color = if divider_active {
                    theme::ACCENT
                } else {
                    theme::BORDER_SUBTLE
                };
                ui.painter().vline(
                    divider_x,
                    main_rect.y_range(),
                    egui::Stroke::new(1.0, line_color),
                );
            }
        });

    // Floating overlays
    command_palette::render_command_palette(&ctx, vm, local, &mut intents);
    help_overlay::render_help_overlay(&ctx, local);
    doc_library::render_doc_library_overlay(&ctx, vm, local, &mut intents);
    toast::render_toast_overlay(&ctx, &mut local.toast, vm.can_undo, &mut intents);

    // Auto-Bounce Back to Split on cross-pane actions from fullscreen modes
    if local.layout_mode == WorkspaceLayoutMode::DocumentOnly
        && intents.iter().any(|i| {
            matches!(
                i,
                UiIntent::CropRegionExcerpt { .. } | UiIntent::LocateAnchorInMindMap { .. }
            )
        })
    {
        local.transition_layout_mode(WorkspaceLayoutMode::Split, frame_now);
        local.active_focus_pane = WorkspaceFocusPane::MindMap;
        ctx.request_repaint();
    } else if local.layout_mode == WorkspaceLayoutMode::MindMapOnly
        && intents
            .iter()
            .any(|i| matches!(i, UiIntent::JumpToCardSource { .. }))
    {
        local.transition_layout_mode(WorkspaceLayoutMode::Split, frame_now);
        local.active_focus_pane = WorkspaceFocusPane::Document;
        ctx.request_repaint();
    }

    // Minimal bottom-left floating pill echoing active Emacs key prefix (C-x - / C-c - / C-h -)
    if let Some(pending) = local.pending_key_prefix {
        let elapsed_ms = frame_now
            .saturating_duration_since(pending.started_at)
            .as_millis() as u64;
        let remaining_ms = KEY_PREFIX_TIMEOUT_MS.saturating_sub(elapsed_ms).max(1);
        ctx.request_repaint_after(std::time::Duration::from_millis(remaining_ms));

        let viewport = ctx.content_rect();
        let pill_size = egui::vec2(72.0, 26.0);
        let desired = egui::Rect::from_min_size(
            egui::pos2(
                viewport.min.x + VIEWPORT_CLAMP_MARGIN,
                viewport.max.y - pill_size.y - VIEWPORT_CLAMP_MARGIN,
            ),
            pill_size,
        );
        let clamped = clamp_to_viewport(desired, viewport, VIEWPORT_CLAMP_MARGIN);
        let safe_viewport = clamp_to_viewport(viewport, viewport, VIEWPORT_CLAMP_MARGIN);
        egui::Area::new(egui::Id::unique("gloss_emacs_prefix_pill"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .fixed_pos(clamped.min)
            .constrain_to(safe_viewport)
            .show(&ctx, |ui| {
                theme::compact_pill_frame().show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(pending.prefix.label())
                            .size(theme::FONT_CAPTION)
                            .color(theme::ACCENT)
                            .strong(),
                    );
                });
            });
    }

    // Normalize manual AutoLayoutMindMap intents to carry real per-node bounding boxes,
    // and trigger automatic incremental re-layout when an existing node's real size changes.
    let node_sizes = collect_mindmap_node_sizes(vm, local);
    for intent in &mut intents {
        if matches!(intent, UiIntent::AutoLayoutMindMap) {
            *intent = UiIntent::AutoLayoutMindMapWithSizes {
                node_sizes: node_sizes.clone(),
                record_undo: true,
            };
        }
    }

    let mut current_sig: Vec<(gloss_core::MindMapNodeId, u32, u32)> = node_sizes
        .iter()
        .map(|(&id, &(w, h))| (id, w.round().max(0.0) as u32, h.round().max(0.0) as u32))
        .collect();
    current_sig.sort_unstable_by_key(|&(id, _, _)| id);

    if !local.mindmap_size_signature_initialized {
        if !current_sig.is_empty() {
            local.last_mindmap_size_signature = current_sig;
            local.mindmap_size_signature_initialized = true;
        }
    } else if current_sig != local.last_mindmap_size_signature {
        let prev_map: std::collections::HashMap<gloss_core::MindMapNodeId, (u32, u32)> = local
            .last_mindmap_size_signature
            .iter()
            .map(|&(id, w, h)| (id, (w, h)))
            .collect();
        let existing_node_resized = current_sig.iter().any(|&(id, w, h)| {
            prev_map
                .get(&id)
                .is_some_and(|&(prev_w, prev_h)| prev_w != w || prev_h != h)
        });
        local.last_mindmap_size_signature = current_sig;

        let has_manual_layout = intents
            .iter()
            .any(|i| matches!(i, UiIntent::AutoLayoutMindMapWithSizes { .. }));
        if existing_node_resized && !has_manual_layout {
            intents.push(UiIntent::AutoLayoutMindMapWithSizes {
                node_sizes,
                record_undo: false,
            });
        }
    }

    intents
}

#[cfg(test)]
mod tests {
    use gloss_core::{
        AnnotationColor, AnnotationStyle, Command, DocumentFingerprint, DomainEvent,
        MindMapInsertSpec, NormQuad, NormRect, WorkspaceState,
    };
    use gloss_graph::{ForestIndex, LinkIndex};

    use super::*;

    #[test]
    fn headless_workspace_progressive_disclosure_and_in_place_popover_flow() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        apply_theme(&ctx);

        let mut local = UiLocalState::new();
        assert!(
            !local.inspector_open,
            "inspector drawer must be collapsed by default (progressive disclosure)"
        );
        let mut shaper = TextShaper::new();

        // 1. Empty workspace via render_workspace
        let empty_state = WorkspaceState::new();
        let empty_forest = ForestIndex::new();
        let empty_links = LinkIndex::new();
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let empty_vm = UiViewModel {
            snapshot: empty_state.snapshot(),
            forest: &empty_forest,
            link_index: &empty_links,
            active_doc_id: None,
            open_doc_tabs: &[],
            active_page_idx: 0,
            active_page_size_pt: None,
            active_doc_page_sizes_pt: &[],
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &empty_doc_exists,
            vault_dir_name: None,
            vault_dir_path: None,
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: false,
            can_redo: false,
            backend_status: "纯Rust回退",
            status_message: None,
            status_undoable: false,
        };

        let mut empty_intents = Vec::new();
        let out_empty = ctx.run_pass(egui::RawInput::default(), |ctx| {
            empty_intents = render_workspace(ctx, &empty_vm, &mut local, &mut shaper);
        });
        out_empty.drop_without_applying_deltas();
        assert!(empty_intents.is_empty());

        // 2. Populated workspace with PDF doc, text & region anchors, mind map tree, and card links
        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let mut links = LinkIndex::new();

        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "分布式系统精读".to_owned(),
                file_path: "/tmp/test.pdf".to_owned(),
                relative_path: Some("test.pdf".to_owned()),
                format: gloss_core::DocumentFormat::Pdf,
                page_count: 5,
                fingerprint: DocumentFingerprint {
                    file_size: 1024,
                    head_tail_blake3: "abc123".to_owned(),
                },
                now_ms: 100,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let text_ev = state
            .apply(Command::CreateTextExcerpt {
                doc_id,
                page_idx: 0,
                char_start: 0,
                char_end: 12,
                quad_points: vec![NormQuad::from_rect(
                    NormRect::new(0.1, 0.2, 0.3, 0.05).unwrap(),
                )],
                style: AnnotationStyle::Highlight {
                    color: AnnotationColor::Yellow,
                },
                excerpt_text: "核心概念摘要".to_owned(),
                note_markdown: "Markdown 批注内容".to_owned(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 200,
            })
            .unwrap();
        for ev in &text_ev {
            forest.apply_event(ev, state.snapshot());
            links.apply_event(ev);
        }
        let anchor_id = match &text_ev[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            _ => unreachable!(),
        };
        let card_a = match &text_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let node_a = match &text_ev[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let reg_ev = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 0,
                norm_rect: NormRect::new(0.2, 0.4, 0.4, 0.2).unwrap(),
                image_blob_hash: "blobhash_001".to_owned(),
                caption: "架构示意图".to_owned(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: Some(node_a),
                    x: 280.0,
                    y: 0.0,
                }),
                now_ms: 300,
            })
            .unwrap();
        for ev in &reg_ev {
            forest.apply_event(ev, state.snapshot());
            links.apply_event(ev);
        }
        let card_b = match &reg_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        let link_ev = state
            .apply(Command::CreateCardLink {
                source_id: card_a,
                target_id: card_b,
                label: Some("阐释".to_owned()),
                now_ms: 400,
            })
            .unwrap();
        for ev in &link_ev {
            links.apply_event(ev);
        }

        let mut populated_region_tex = std::collections::HashMap::new();
        populated_region_tex.insert(
            card_b,
            CardRegionTexture {
                texture_id: egui::TextureId::User(2),
                size_px: [200, 120],
            },
        );
        let mut populated_doc_exists = std::collections::HashMap::new();
        populated_doc_exists.insert(doc_id, true);
        let mut populated_page_tex = std::collections::HashMap::new();
        populated_page_tex.insert(
            0,
            PageTextureView::new(egui::TextureId::User(1), [520, 720]),
        );
        let populated_page_sizes = [[595.0, 842.0]; 5];

        let populated_vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &populated_page_sizes,
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: Some(PageTextureView::new(egui::TextureId::User(1), [520, 720])),
            active_page_textures: &populated_page_tex,
            active_page_errors: None,
            region_preview: Some(RegionPreview {
                blob_hash: "blobhash_001",
                texture_id: egui::TextureId::User(2),
                size_px: [200, 120],
            }),
            card_region_textures: &populated_region_tex,
            doc_path_exists: &populated_doc_exists,
            vault_dir_name: Some("精读目录"),
            vault_dir_path: Some("/tmp/精读目录"),
            scroll_to_target: None,
            focused_anchor_id: Some(anchor_id),
            selected_card_id: Some(card_b),
            selected_node_id: Some(node_a),
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: state.can_undo(),
            can_redo: state.can_redo(),
            backend_status: "PDFium 已激活",
            status_message: Some("已加载 2 条摘录"),
            status_undoable: true,
        };

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 800.0),
        ));
        let warm_out = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.05),
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
            },
        );
        warm_out.drop_without_applying_deltas();
        assert!(local.toast.current().is_some());
        assert!(local.focus_pulse.is_some());

        // 3. Simulate pointer drag on PDF canvas -> opens In-Place Popover (pending_reader_selection)
        let out_press = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.1),
                events: vec![
                    egui::Event::PointerMoved(egui::pos2(80.0, 140.0)),
                    egui::Event::PointerButton {
                        pos: egui::pos2(80.0, 140.0),
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
            },
        );
        out_press.drop_without_applying_deltas();

        let out_drag = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.2),
                events: vec![egui::Event::PointerMoved(egui::pos2(240.0, 260.0))],
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
            },
        );
        out_drag.drop_without_applying_deltas();

        let mut release_intents = Vec::new();
        let out_release = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.3),
                events: vec![egui::Event::PointerButton {
                    pos: egui::pos2(240.0, 260.0),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                release_intents = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
            },
        );
        out_release.drop_without_applying_deltas();

        assert!(
            local.pending_reader_selection.is_some(),
            "dragging on PDF must open In-Place Contextual Popover instead of blind submit"
        );
        assert!(
            release_intents.is_empty(),
            "releasing selection should await popover choice before emitting excerpt intent"
        );

        // 4. Press 'R' in-place shortcut -> emits CropRegionExcerpt and closes popover
        let mut crop_intents = Vec::new();
        let out_r = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.4),
                events: vec![egui::Event::Key {
                    key: egui::Key::R,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                crop_intents = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
            },
        );
        out_r.drop_without_applying_deltas();

        assert!(local.pending_reader_selection.is_none());
        assert!(
            crop_intents.iter().any(|intent| matches!(
                intent,
                UiIntent::CropRegionExcerpt {
                    doc_id: d,
                    page_idx: 0,
                    add_to_mindmap: true,
                    ..
                } if *d == doc_id
            )),
            "expected CropRegionExcerpt after pressing R on popover, got {crop_intents:?}"
        );

        // 5. Press Cmd/Ctrl+I -> toggles inspector drawer open and renders Chinese inspector
        let out_inspector = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.5),
                events: vec![egui::Event::Key {
                    key: egui::Key::I,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                }],
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &populated_vm, &mut local, &mut shaper);
            },
        );
        out_inspector.drop_without_applying_deltas();
        assert!(local.inspector_open);
    }

    #[test]
    fn help_overlay_and_doc_library_render_headlessly_and_escape_closes_them() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        apply_theme(&ctx);

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "操作系统导论".to_owned(),
                file_path: "/tmp/os.pdf".to_owned(),
                relative_path: Some("os.pdf".to_owned()),
                format: gloss_core::DocumentFormat::Pdf,
                page_count: 12,
                fingerprint: DocumentFingerprint {
                    file_size: 2048,
                    head_tail_blake3: "os_hash".to_owned(),
                },
                now_ms: 100,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let region_tex = std::collections::HashMap::new();
        let mut doc_exists = std::collections::HashMap::new();
        doc_exists.insert(doc_id, false);
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]; 12];

        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &region_tex,
            doc_path_exists: &doc_exists,
            vault_dir_name: Some("操作系统"),
            vault_dir_path: Some("/tmp/操作系统"),
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: false,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 800.0),
        ));
        let mut local = UiLocalState::new();
        let mut shaper = TextShaper::new();

        // F1 opens help overlay
        let out_f1 = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.1),
                events: vec![egui::Event::Key {
                    key: egui::Key::F1,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        out_f1.drop_without_applying_deltas();
        assert!(local.help_overlay_open);

        // Open doc library + pending delete simultaneously; Esc closes help_overlay first
        local.doc_library_open = true;
        local.pending_delete_doc_id = Some(doc_id);

        let out_esc1 = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.2),
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        out_esc1.drop_without_applying_deltas();
        assert!(!local.help_overlay_open);
        assert!(local.doc_library_open);
        assert_eq!(local.pending_delete_doc_id, Some(doc_id));

        // Second Esc clears pending_delete_doc_id; third Esc closes doc_library_open
        let out_esc2 = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.3),
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        out_esc2.drop_without_applying_deltas();
        assert!(local.pending_delete_doc_id.is_none());
        assert!(local.doc_library_open);

        let out_esc3 = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.4),
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        out_esc3.drop_without_applying_deltas();
        assert!(!local.doc_library_open);
    }

    #[test]
    fn mindmap_node_hides_title_when_custom_title_is_none_and_renders_note_box_with_toggle() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        apply_theme(&ctx);

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "编译原理".to_owned(),
                file_path: "/tmp/compiler.pdf".to_owned(),
                relative_path: Some("compiler.pdf".to_owned()),
                format: gloss_core::DocumentFormat::Pdf,
                page_count: 2,
                fingerprint: DocumentFingerprint {
                    file_size: 512,
                    head_tail_blake3: "cmp_hash".to_owned(),
                },
                now_ms: 10,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        // Text excerpt card has custom_title: None and non-empty note_markdown
        let excerpt_ev = state
            .apply(Command::CreateTextExcerpt {
                doc_id,
                page_idx: 0,
                char_start: 0,
                char_end: 10,
                quad_points: vec![NormQuad::from_rect(
                    NormRect::new(0.1, 0.2, 0.3, 0.05).unwrap(),
                )],
                style: AnnotationStyle::Highlight {
                    color: AnnotationColor::Green,
                },
                excerpt_text: "语法分析树与抽象语法树".to_owned(),
                note_markdown: "这是一条多行 Markdown 批注\n用于测试脑图下方批注小框".to_owned(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 40.0,
                    y: 40.0,
                }),
                now_ms: 20,
            })
            .unwrap();
        let card_id = match &excerpt_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let node_id = match &excerpt_ev[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let card = state.snapshot().cards.get(&card_id).unwrap();
        assert!(card.custom_title_trimmed().is_none());
        assert_eq!(card.display_label(), "#1");

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let region_tex = std::collections::HashMap::new();
        let doc_exists = std::collections::HashMap::new();
        let page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]; 2];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &region_tex,
            doc_path_exists: &doc_exists,
            vault_dir_name: Some("编译原理目录"),
            vault_dir_path: Some("/tmp/编译原理目录"),
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: Some(card_id),
            selected_node_id: Some(node_id),
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: true,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 800.0),
        ));
        let mut local = UiLocalState::new();
        let mut shaper = TextShaper::new();
        assert!(
            local.show_node_notes,
            "node notes should be visible by default"
        );

        // Render with note box visible
        let out_visible = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        out_visible.drop_without_applying_deltas();

        // Press Ctrl/Cmd + Shift + N -> toggles show_node_notes to false
        let out_toggle_off = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.2),
                events: vec![egui::Event::Key {
                    key: egui::Key::N,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                }],
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        out_toggle_off.drop_without_applying_deltas();
        assert!(!local.show_node_notes);

        // Press Ctrl/Cmd + Shift + N again -> toggles show_node_notes back to true
        let out_toggle_on = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.3),
                events: vec![egui::Event::Key {
                    key: egui::Key::N,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                }],
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        out_toggle_on.drop_without_applying_deltas();
        assert!(local.show_node_notes);
    }

    #[test]
    fn automatic_incremental_relayout_emits_real_sizes_on_note_toggle_and_region_texture_arrival() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        apply_theme(&ctx);

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "脑图重排测试".to_owned(),
                file_path: "/tmp/relayout.pdf".to_owned(),
                relative_path: Some("relayout.pdf".to_owned()),
                format: gloss_core::DocumentFormat::Pdf,
                page_count: 1,
                fingerprint: DocumentFingerprint {
                    file_size: 256,
                    head_tail_blake3: "relayout_hash".to_owned(),
                },
                now_ms: 10,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let text_ev = state
            .apply(Command::CreateTextExcerpt {
                doc_id,
                page_idx: 0,
                char_start: 0,
                char_end: 8,
                quad_points: vec![NormQuad::from_rect(
                    NormRect::new(0.1, 0.1, 0.3, 0.05).unwrap(),
                )],
                style: AnnotationStyle::Highlight {
                    color: AnnotationColor::Yellow,
                },
                excerpt_text: "带批注的文本摘录".to_owned(),
                note_markdown: "第一行批注\n第二行批注".to_owned(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 20,
            })
            .unwrap();
        let text_node_id = match &text_ev[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let reg_ev = state
            .apply(Command::CreateRegionExcerpt {
                doc_id,
                page_idx: 0,
                norm_rect: NormRect::new(0.2, 0.3, 0.4, 0.3).unwrap(),
                image_blob_hash: "blob_relayout_001".to_owned(),
                caption: String::new(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: Some(text_node_id),
                    x: 280.0,
                    y: 0.0,
                }),
                now_ms: 30,
            })
            .unwrap();
        let reg_card_id = match &reg_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let reg_node_id = match &reg_ev[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = std::collections::HashMap::new();
        let mut populated_region_tex = std::collections::HashMap::new();
        populated_region_tex.insert(
            reg_card_id,
            CardRegionTexture {
                texture_id: egui::TextureId::User(99),
                size_px: [480, 300],
            },
        );
        let doc_exists = std::collections::HashMap::new();
        let page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]];

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 800.0),
        ));
        let mut local = UiLocalState::new();
        let mut shaper = TextShaper::new();

        let vm1 = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &doc_exists,
            vault_dir_name: Some("测试目录"),
            vault_dir_path: Some("/tmp/测试目录"),
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: Some(reg_card_id),
            selected_node_id: Some(text_node_id),
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: true,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        // Frame 1: initializes size signature without firing a layout
        let mut frame1_intents = Vec::new();
        let out1 = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                frame1_intents = render_workspace_ui(ui, &vm1, &mut local, &mut shaper);
            },
        );
        out1.drop_without_applying_deltas();
        assert!(local.mindmap_size_signature_initialized);
        assert!(
            !frame1_intents
                .iter()
                .any(|i| matches!(i, UiIntent::AutoLayoutMindMapWithSizes { .. })),
            "first frame must not overwrite saved positions with an automatic layout"
        );

        // Frame 2: toggle show_node_notes = false -> emits AutoLayoutMindMapWithSizes(record_undo: false)
        local.show_node_notes = false;
        let expected_after_hide = collect_mindmap_node_sizes(&vm1, &local);
        let mut frame2_intents = Vec::new();
        let out2 = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.2),
                ..Default::default()
            },
            |ui| {
                frame2_intents = render_workspace_ui(ui, &vm1, &mut local, &mut shaper);
            },
        );
        out2.drop_without_applying_deltas();
        let relayout_hide = frame2_intents.iter().find_map(|i| match i {
            UiIntent::AutoLayoutMindMapWithSizes {
                node_sizes,
                record_undo,
            } => Some((node_sizes, *record_undo)),
            _ => None,
        });
        let (sizes_hide, undo_hide) =
            relayout_hide.expect("toggling show_node_notes must emit AutoLayoutMindMapWithSizes");
        assert!(
            !undo_hide,
            "automatic incremental re-layout must set record_undo = false"
        );
        assert_eq!(sizes_hide, &expected_after_hide);

        // Frame 3: region texture finishes decoding -> reg_node_id grows -> emits AutoLayoutMindMapWithSizes
        let vm3 = UiViewModel {
            card_region_textures: &populated_region_tex,
            ..vm1
        };
        let expected_after_tex = collect_mindmap_node_sizes(&vm3, &local);
        let mut frame3_intents = Vec::new();
        let out3 = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.3),
                ..Default::default()
            },
            |ui| {
                frame3_intents = render_workspace_ui(ui, &vm3, &mut local, &mut shaper);
            },
        );
        out3.drop_without_applying_deltas();
        let (sizes_tex, undo_tex) = frame3_intents
            .iter()
            .find_map(|i| match i {
                UiIntent::AutoLayoutMindMapWithSizes {
                    node_sizes,
                    record_undo,
                } => Some((node_sizes, *record_undo)),
                _ => None,
            })
            .expect("region texture arrival must emit AutoLayoutMindMapWithSizes");
        assert!(!undo_tex);
        assert_eq!(sizes_tex, &expected_after_tex);
        assert!(
            sizes_tex[&reg_node_id].1 > sizes_hide[&reg_node_id].1,
            "decoded region screenshot must increase node total height"
        );

        // Frame 4: stable frame emits no automatic layout
        let mut frame4_intents = Vec::new();
        let out4 = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.4),
                ..Default::default()
            },
            |ui| {
                frame4_intents = render_workspace_ui(ui, &vm3, &mut local, &mut shaper);
            },
        );
        out4.drop_without_applying_deltas();
        assert!(
            !frame4_intents
                .iter()
                .any(|i| matches!(i, UiIntent::AutoLayoutMindMapWithSizes { .. })),
            "stable frame must not re-emit AutoLayoutMindMapWithSizes"
        );
    }

    #[test]
    fn split_divider_clamps_ratio_resets_on_double_click_and_suppresses_rerender_during_drag() {
        // 1. Ratio clamping helper
        assert!((clamp_split_ratio(0.05) - 0.20).abs() < 1e-6);
        assert!((clamp_split_ratio(0.95) - 0.80).abs() < 1e-6);
        assert!((clamp_split_ratio(0.55) - 0.55).abs() < 1e-6);
        assert!((clamp_split_ratio(f32::NAN) - 0.45).abs() < 1e-6);
        assert!((clamp_split_ratio(f32::INFINITY) - 0.45).abs() < 1e-6);

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        apply_theme(&ctx);

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "分栏拖拽测试".to_owned(),
                file_path: "/tmp/split.pdf".to_owned(),
                relative_path: Some("split.pdf".to_owned()),
                format: gloss_core::DocumentFormat::Pdf,
                page_count: 2,
                fingerprint: DocumentFingerprint {
                    file_size: 512,
                    head_tail_blake3: "split_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let page_sizes = [[595.0, 842.0]; 2];
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &empty_doc_exists,
            vault_dir_name: None,
            vault_dir_path: None,
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: false,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1000.0, 800.0),
        ));
        let mut local = UiLocalState::new();
        let mut shaper = TextShaper::new();

        // Warm-up frame at default split_ratio = 0.45 (divider at x = 450)
        let mut warm_intents = Vec::new();
        let warm = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.1),
                ..Default::default()
            },
            |ui| {
                warm_intents = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        warm.drop_without_applying_deltas();
        assert!(warm_intents
            .iter()
            .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })));

        // Drag divider from x=450 to x=700 -> split_ratio updates to 0.70 and suppresses SyncVisiblePages
        let press = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.2),
                events: vec![
                    egui::Event::PointerMoved(egui::pos2(450.0, 400.0)),
                    egui::Event::PointerButton {
                        pos: egui::pos2(450.0, 400.0),
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                let _ = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        press.drop_without_applying_deltas();

        let mut drag_intents = Vec::new();
        let drag = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.25),
                events: vec![egui::Event::PointerMoved(egui::pos2(700.0, 400.0))],
                ..Default::default()
            },
            |ui| {
                drag_intents = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        drag.drop_without_applying_deltas();
        assert!(local.is_dragging_divider);
        assert!((local.split_ratio - 0.70).abs() < 0.02);
        assert!(
            !drag_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })),
            "active divider drag must suppress SyncVisiblePages to prevent stutter: {drag_intents:?}"
        );

        // Release pointer -> clears is_dragging_divider and fires SyncVisiblePages once at final width
        let mut release_intents = Vec::new();
        let release = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                time: Some(0.30),
                events: vec![egui::Event::PointerButton {
                    pos: egui::pos2(700.0, 400.0),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                release_intents = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
            },
        );
        release.drop_without_applying_deltas();
        assert!(!local.is_dragging_divider);
        assert!(
            release_intents
                .iter()
                .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })),
            "releasing divider must trigger a single crisp SyncVisiblePages re-render"
        );

        // Double-clicking the divider at x=700 resets split_ratio to 0.50
        let divider_pt = egui::pos2(local.split_ratio * 1000.0, 400.0);
        for (idx, t) in [(0, 0.40), (1, 0.42), (2, 0.45), (3, 0.47)] {
            let pressed = idx % 2 == 0;
            let evs = if idx == 0 {
                vec![
                    egui::Event::PointerMoved(divider_pt),
                    egui::Event::PointerButton {
                        pos: divider_pt,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            } else {
                vec![egui::Event::PointerButton {
                    pos: divider_pt,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]
            };
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(t),
                    events: evs,
                    ..Default::default()
                },
                |ui| {
                    let _ = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
                },
            );
            out.drop_without_applying_deltas();
        }
        assert!(
            (local.split_ratio - 0.50).abs() < 1e-4,
            "double-clicking divider must reset split_ratio to 0.50, got {}",
            local.split_ratio
        );
    }

    #[test]
    fn inspector_panel_width_stays_strictly_fixed_across_frames_and_tab_switches() {
        fn find_inspector_panel_rect(
            shapes: &[egui::epaint::ClippedShape],
            viewport_w: f32,
        ) -> Option<egui::Rect> {
            fn walk(shape: &egui::Shape, viewport_w: f32, out: &mut Option<egui::Rect>) {
                match shape {
                    egui::Shape::Rect(r) => {
                        if r.fill == theme::SURFACE_PRIMARY
                            && (r.rect.max.x - viewport_w).abs() <= 2.0
                            && r.rect.height() > 500.0
                        {
                            *out = Some(r.rect);
                        }
                    }
                    egui::Shape::Vec(v) => {
                        for s in v {
                            walk(s, viewport_w, out);
                        }
                    }
                    _ => {}
                }
            }
            let mut found = None;
            for clipped in shapes {
                walk(&clipped.shape, viewport_w, &mut found);
            }
            found
        }

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        apply_theme(&ctx);

        let mut state = WorkspaceState::new();
        let mut forest = ForestIndex::new();
        let mut links = LinkIndex::new();

        let doc1_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "超长学术论文标题_分布式一致性算法与多副本状态机形式化验证深度精读笔记_2026完整修订版".to_owned(),
                file_path: "/vault/research/2026/distributed_systems/consensus/raft_paxos_formal_verification_complete_edition_v3.pdf".to_owned(),
                relative_path: Some(
                    "research/2026/distributed_systems/consensus/raft_paxos_formal_verification_complete_edition_v3.pdf".to_owned(),
                ),
                format: gloss_core::DocumentFormat::Pdf,
                page_count: 128,
                fingerprint: DocumentFingerprint {
                    file_size: 8_388_608,
                    head_tail_blake3: "long_doc_1_hash".to_owned(),
                },
                now_ms: 100,
            })
            .unwrap();
        let doc1_id = match &doc1_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let doc2_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "ExtremelyLongContinuousUnbrokenDocumentTitleWithoutAnySpacesOrBreaksToStressHorizontalOverflowInInspectorPanel_Final_v99".to_owned(),
                file_path: "/vault/archive/deeply/nested/folder/structure/level_1/level_2/level_3/level_4/very_long_filename_without_spaces.pdf".to_owned(),
                relative_path: Some(
                    "archive/deeply/nested/folder/structure/level_1/level_2/level_3/level_4/very_long_filename_without_spaces.pdf".to_owned(),
                ),
                format: gloss_core::DocumentFormat::Markdown,
                page_count: 42,
                fingerprint: DocumentFingerprint {
                    file_size: 4096,
                    head_tail_blake3: "long_doc_2_hash".to_owned(),
                },
                now_ms: 110,
            })
            .unwrap();
        let doc2_id = match &doc2_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };

        let card1_ev = state
            .apply(Command::CreateTextExcerpt {
                doc_id: doc1_id,
                page_idx: 3,
                char_start: 0,
                char_end: 80,
                quad_points: vec![NormQuad::from_rect(
                    NormRect::new(0.1, 0.2, 0.6, 0.08).unwrap(),
                )],
                style: AnnotationStyle::Highlight {
                    color: AnnotationColor::Yellow,
                },
                excerpt_text: "这是一段非常长的学术摘录内容，包含超长连续英文标识SuperLongUnbrokenIdentifierToken_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ以及多句中文论述以验证检查器宽度锁定。".to_owned(),
                note_markdown: "# 批注标题\n\n这里包含长段落批注与 `inline_code_with_very_long_unbroken_identifier_name_for_layout_stress_test`。\n\n- 要点一：验证面板不会逐帧向左膨胀\n- 要点二：验证三个标签页切换保持恒定宽度".to_owned(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 200,
            })
            .unwrap();
        for ev in &card1_ev {
            forest.apply_event(ev, state.snapshot());
            links.apply_event(ev);
        }
        let card1_id = match &card1_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        let card2_ev = state
            .apply(Command::CreateStandaloneCard {
                title_or_excerpt: "另一张超长标题卡片_用于测试卡片池与正反链按钮截断行为_SuperLongCardTitleWithoutSpaces_9876543210".to_owned(),
                note_markdown: "关联卡片批注内容".to_owned(),
                tags: vec!["分布式".to_owned(), "形式化验证".to_owned()],
                mindmap: None,
                now_ms: 210,
            })
            .unwrap();
        for ev in &card2_ev {
            forest.apply_event(ev, state.snapshot());
            links.apply_event(ev);
        }
        let card2_id = match &card2_ev[0] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };

        let link_ev = state
            .apply(Command::CreateCardLink {
                source_id: card1_id,
                target_id: card2_id,
                label: Some("超长双链关系说明标签_引申佐证".to_owned()),
                now_ms: 220,
            })
            .unwrap();
        for ev in &link_ev {
            forest.apply_event(ev, state.snapshot());
            links.apply_event(ev);
        }

        let viewport_w = 1280.0_f32;
        let viewport_h = 800.0_f32;
        let screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(viewport_w, viewport_h),
        ));
        let mut local = UiLocalState::new();
        local.inspector_open = true;
        let mut shaper = TextShaper::new();

        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let empty_page_tex = std::collections::HashMap::new();
        let open_tabs = [doc1_id, doc2_id];
        let tabs_cycle = [
            InspectorTab::Documents,
            InspectorTab::CardPool,
            InspectorTab::Details,
        ];

        let mut baseline_min_x: Option<f32> = None;

        for frame in 0..30usize {
            local.inspector_tab = tabs_cycle[frame % tabs_cycle.len()];
            let active_doc_id = if (frame / 3) % 2 == 0 {
                Some(doc1_id)
            } else {
                Some(doc2_id)
            };
            let selected_card_id = if frame % 2 == 0 {
                Some(card1_id)
            } else {
                Some(card2_id)
            };
            let vm = UiViewModel {
                snapshot: state.snapshot(),
                forest: &forest,
                link_index: &links,
                active_doc_id,
                open_doc_tabs: &open_tabs,
                active_page_idx: 0,
                active_page_size_pt: Some([595.0, 842.0]),
                active_doc_page_sizes_pt: &[[595.0, 842.0]],
                fit_to_width: true,
                zoom: 1.0,
                active_page_texture: None,
                active_page_textures: &empty_page_tex,
                active_page_errors: None,
                region_preview: None,
                card_region_textures: &empty_region_tex,
                doc_path_exists: &empty_doc_exists,
                vault_dir_name: Some("test_vault"),
                vault_dir_path: Some("/vault"),
                scroll_to_target: None,
                focused_anchor_id: None,
                selected_card_id,
                selected_node_id: None,
                focus_mindmap_node_request: None,
                focus_sidebar_card_request: None,
                can_undo: false,
                can_redo: false,
                backend_status: "hayro",
                status_message: None,
                status_undoable: false,
            };

            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect,
                    time: Some(0.1 * (frame as f64 + 1.0)),
                    ..Default::default()
                },
                |ui| {
                    let _ = render_workspace_ui(ui, &vm, &mut local, &mut shaper);
                },
            );
            let panel_rect = find_inspector_panel_rect(&out.shapes, viewport_w);
            out.drop_without_applying_deltas();

            if frame > 0 {
                let rect = panel_rect.unwrap_or_else(|| {
                    panic!("frame {frame}: expected gloss_inspector_pane rect in rendered shapes")
                });
                let expected_min_x = viewport_w - theme::INSPECTOR_WIDTH;
                assert!(
                    (rect.width() - theme::INSPECTOR_WIDTH).abs() <= 1.0,
                    "frame {frame} (tab {:?}): inspector panel width drifted to {} (expected {})",
                    local.inspector_tab,
                    rect.width(),
                    theme::INSPECTOR_WIDTH
                );
                assert!(
                    (rect.min.x - expected_min_x).abs() <= 1.0,
                    "frame {frame} (tab {:?}): inspector panel min.x drifted to {} (expected {})",
                    local.inspector_tab,
                    rect.min.x,
                    expected_min_x
                );
                if let Some(base_x) = baseline_min_x {
                    assert!(
                        (rect.min.x - base_x).abs() <= 0.5,
                        "frame {frame} (tab {:?}): inspector panel left edge drifted from baseline {} to {}",
                        local.inspector_tab,
                        base_x,
                        rect.min.x
                    );
                } else {
                    baseline_min_x = Some(rect.min.x);
                }
            }
        }
    }

    #[test]
    fn split_animation_ease_out_samples_endpoints_and_suppresses_rerender_during_anim() {
        // Verify Cubic Ease-Out formula: e(t) = 1 - (1 - t)^3
        let (r0, done0) = sample_split_animation(0.45, 1.0, 0.0, 220.0);
        assert!((r0 - 0.45).abs() < 1e-6);
        assert!(!done0);

        let (r_mid, done_mid) = sample_split_animation(0.45, 1.0, 110.0, 220.0);
        let expected_mid = 0.45 + (1.0 - 0.45) * (1.0 - 0.5_f32.powi(3)); // 0.45 + 0.55 * 0.875
        assert!((r_mid - expected_mid).abs() < 1e-5);
        assert!(!done_mid);

        let (r_end, done_end) = sample_split_animation(0.45, 1.0, 220.0, 220.0);
        assert!((r_end - 1.0).abs() < 1e-6);
        assert!(done_end);

        // Verify SyncVisiblePages is suppressed during active split_anim, then fires once finished
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        apply_theme(&ctx);

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "动画测试文档".to_owned(),
                file_path: "/tmp/anim.pdf".to_owned(),
                relative_path: Some("anim.pdf".to_owned()),
                format: gloss_core::DocumentFormat::Pdf,
                page_count: 3,
                fingerprint: DocumentFingerprint {
                    file_size: 512,
                    head_tail_blake3: "anim_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };
        let forest = ForestIndex::new();
        let links = LinkIndex::new();
        let page_sizes = [[595.0, 842.0]; 3];
        let empty_page_tex = std::collections::HashMap::new();
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &empty_doc_exists,
            vault_dir_name: None,
            vault_dir_path: None,
            scroll_to_target: None,
            focused_anchor_id: None,
            selected_card_id: None,
            selected_node_id: None,
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: false,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let mut local = UiLocalState::new();
        let mut shaper = TextShaper::new();
        local.transition_layout_mode(WorkspaceLayoutMode::DocumentOnly, std::time::Instant::now());
        assert!(local.split_anim.is_some());

        let mut intents_during = Vec::new();
        let out_during = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ctx| intents_during = render_workspace(ctx, &vm, &mut local, &mut shaper),
        );
        out_during.drop_without_applying_deltas();
        assert!(
            !intents_during
                .iter()
                .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })),
            "SyncVisiblePages must be suppressed while split_anim is active"
        );

        // Simulate animation completion by backdating started_at beyond SPLIT_ANIM_DURATION_MS
        if let Some(anim) = &mut local.split_anim {
            anim.started_at = std::time::Instant::now()
                .checked_sub(std::time::Duration::from_millis(
                    SPLIT_ANIM_DURATION_MS + 50,
                ))
                .unwrap_or_else(std::time::Instant::now);
        }
        let mut intents_after = Vec::new();
        let out_after = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ctx| intents_after = render_workspace(ctx, &vm, &mut local, &mut shaper),
        );
        out_after.drop_without_applying_deltas();
        assert!(
            local.split_anim.is_none(),
            "split_anim must clear once duration elapses"
        );
        assert!(
            intents_after
                .iter()
                .any(|i| matches!(i, UiIntent::SyncVisiblePages { .. })),
            "SyncVisiblePages must fire once animation finishes"
        );
    }

    #[test]
    fn fullscreen_auto_bounces_to_split_on_excerpt_locate_and_jump_to_source() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        apply_theme(&ctx);

        let mut state = WorkspaceState::new();
        let doc_ev = state
            .apply(Command::RegisterDocument {
                doc_id: None,
                title: "回弹测试论文".to_owned(),
                file_path: "/tmp/bounce.pdf".to_owned(),
                relative_path: Some("bounce.pdf".to_owned()),
                format: gloss_core::DocumentFormat::Pdf,
                page_count: 4,
                fingerprint: DocumentFingerprint {
                    file_size: 256,
                    head_tail_blake3: "bounce_hash".to_owned(),
                },
                now_ms: 1,
            })
            .unwrap();
        let doc_id = match &doc_ev[0] {
            DomainEvent::DocumentRegistered(d) => d.id,
            _ => unreachable!(),
        };
        let excerpt_ev = state
            .apply(Command::CreateTextExcerpt {
                doc_id,
                page_idx: 0,
                char_start: 0,
                char_end: 10,
                quad_points: vec![NormQuad::from_rect(
                    NormRect::new(0.1, 0.2, 0.3, 0.05).unwrap(),
                )],
                style: AnnotationStyle::Highlight {
                    color: AnnotationColor::Yellow,
                },
                excerpt_text: "自动回弹摘录".to_owned(),
                note_markdown: String::new(),
                mindmap: Some(MindMapInsertSpec {
                    parent_id: None,
                    x: 0.0,
                    y: 0.0,
                }),
                now_ms: 2,
            })
            .unwrap();
        let anchor_id = match &excerpt_ev[0] {
            DomainEvent::AnchorCreated(a) => a.id,
            _ => unreachable!(),
        };
        let card_id = match &excerpt_ev[1] {
            DomainEvent::CardCreated(c) => c.id,
            _ => unreachable!(),
        };
        let node_id = match &excerpt_ev[2] {
            DomainEvent::MindMapNodeCreated(n) => n.id,
            _ => unreachable!(),
        };

        let forest = ForestIndex::rebuild(state.snapshot());
        let links = LinkIndex::rebuild(state.snapshot());
        let page_sizes = [[595.0, 842.0]; 4];
        let empty_page_tex = std::collections::HashMap::new();
        let empty_region_tex = std::collections::HashMap::new();
        let empty_doc_exists = std::collections::HashMap::new();
        let vm = UiViewModel {
            snapshot: state.snapshot(),
            forest: &forest,
            link_index: &links,
            active_doc_id: Some(doc_id),
            open_doc_tabs: &[doc_id],
            active_page_idx: 0,
            active_page_size_pt: Some([595.0, 842.0]),
            active_doc_page_sizes_pt: &page_sizes,
            fit_to_width: true,
            zoom: 1.0,
            active_page_texture: None,
            active_page_textures: &empty_page_tex,
            active_page_errors: None,
            region_preview: None,
            card_region_textures: &empty_region_tex,
            doc_path_exists: &empty_doc_exists,
            vault_dir_name: None,
            vault_dir_path: None,
            scroll_to_target: None,
            focused_anchor_id: Some(anchor_id),
            selected_card_id: Some(card_id),
            selected_node_id: Some(node_id),
            focus_mindmap_node_request: None,
            focus_sidebar_card_request: None,
            can_undo: false,
            can_redo: false,
            backend_status: "hayro",
            status_message: None,
            status_undoable: false,
        };

        let mut local = UiLocalState::new();
        let mut shaper = TextShaper::new();

        // Case 1: DocumentOnly + pending_reader_selection + press R -> CropRegionExcerpt auto-bounces to Split
        local.layout_mode = WorkspaceLayoutMode::DocumentOnly;
        local.last_split_ratio = 0.42;
        local.pending_reader_selection = Some(PendingReaderSelection {
            doc_id,
            page_idx: 0,
            norm_rect: NormRect::new(0.1, 0.2, 0.2, 0.1).unwrap(),
            anchor_screen_pos: egui::pos2(200.0, 200.0),
        });
        let mut excerpt_intents = Vec::new();
        let out1 = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1200.0, 800.0),
                )),
                events: vec![egui::Event::Key {
                    key: egui::Key::R,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| excerpt_intents = render_workspace(ctx, &vm, &mut local, &mut shaper),
        );
        out1.drop_without_applying_deltas();
        assert!(excerpt_intents
            .iter()
            .any(|i| matches!(i, UiIntent::CropRegionExcerpt { .. })));
        assert_eq!(local.layout_mode, WorkspaceLayoutMode::Split);
        assert_eq!(local.active_focus_pane, WorkspaceFocusPane::MindMap);
        assert!(local.split_anim.is_some());

        // Case 2: DocumentOnly + C-c g -> LocateAnchorInMindMap auto-bounces to Split
        local.layout_mode = WorkspaceLayoutMode::DocumentOnly;
        local.split_anim = None;
        local.active_focus_pane = WorkspaceFocusPane::Document;
        local.selected_anchor_id = Some(anchor_id);
        local.pending_key_prefix = Some(PendingKeyPrefix {
            prefix: KeyPrefix::CtrlC,
            started_at: std::time::Instant::now(),
        });
        let mut locate_intents = Vec::new();
        let out2 = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1200.0, 800.0),
                )),
                events: vec![egui::Event::Key {
                    key: egui::Key::G,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| locate_intents = render_workspace(ctx, &vm, &mut local, &mut shaper),
        );
        out2.drop_without_applying_deltas();
        assert!(locate_intents.contains(&UiIntent::LocateAnchorInMindMap { anchor_id }));
        assert_eq!(local.layout_mode, WorkspaceLayoutMode::Split);
        assert_eq!(local.active_focus_pane, WorkspaceFocusPane::MindMap);
        assert!(local.split_anim.is_some());

        // Case 3: MindMapOnly + C-c g -> JumpToCardSource auto-bounces to Split
        local.layout_mode = WorkspaceLayoutMode::MindMapOnly;
        local.split_anim = None;
        local.active_focus_pane = WorkspaceFocusPane::MindMap;
        local.pending_key_prefix = Some(PendingKeyPrefix {
            prefix: KeyPrefix::CtrlC,
            started_at: std::time::Instant::now(),
        });
        let mut jump_intents = Vec::new();
        let out3 = ctx.run_pass(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1200.0, 800.0),
                )),
                events: vec![egui::Event::Key {
                    key: egui::Key::G,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| jump_intents = render_workspace(ctx, &vm, &mut local, &mut shaper),
        );
        out3.drop_without_applying_deltas();
        assert!(jump_intents.contains(&UiIntent::JumpToCardSource { card_id }));
        assert_eq!(local.layout_mode, WorkspaceLayoutMode::Split);
        assert_eq!(local.active_focus_pane, WorkspaceFocusPane::Document);
        assert!(local.split_anim.is_some());
    }
}
