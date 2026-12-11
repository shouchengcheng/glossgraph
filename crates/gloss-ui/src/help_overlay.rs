//! Centered floating shortcut & feature cheat-sheet overlay (`F1` / `Shift+?`).

use crate::theme;
use crate::view_model::{clamp_to_viewport, UiLocalState, VIEWPORT_CLAMP_MARGIN};

const READER_ITEMS: &[(&str, &str)] = &[
    ("拖拽框选 PDF", "弹出就地摘录浮层（高亮 / 下划线 / 截图）"),
    ("H / U / R", "选区后一键高亮、下划线或区域截图"),
    ("[ / ] 或 PgUp / PgDn", "上一页 / 下一页"),
    ("Home / End", "快速跳转至文档首页 / 末页"),
    ("Ctrl/Cmd + 滚轮", "平滑缩放 PDF 页面"),
    ("拖拽截图框 8 控制柄", "实时调整区域截图范围并异步重裁"),
    ("点击已选截图框色点", "5 色双向同步 PDF 边框与脑图卡片"),
];

const LINK_COLOR_ITEMS: &[(&str, &str)] = &[
    ("1 ~ 5", "为选中卡片设置 5 组语义色（同步 PDF 批注）"),
    ("Shift + 拖拽节点", "拖至目标节点松手，合并卡片与原文锚点"),
    ("Alt + 拖拽节点", "拖至另一节点松手，建立跨分支双向链接"),
    ("Ctrl/Cmd + L", "切换脑图跨分支双链虚线显隐"),
    ("点击双链虚线", "平滑居中跳转至关联的另一端节点"),
    ("Cmd/Ctrl + K → Shift+Enter", "在命令面板中快速建立双向链接"),
];

const MINDMAP_ITEMS: &[(&str, &str)] = &[
    (
        "左键拖拽节点",
        "自由调整节点坐标（修改父子关系请使用微胶囊「重挂」「脱离」或快捷键）",
    ),
    ("Ctrl/Cmd + Shift + N", "一键显隐所有脑图卡片批注框"),
    (
        "空白处左键框选 / Shift+点击",
        "框选或加选多个节点，批量成组/改色/移出",
    ),
    ("Tab / Enter / F2", "新建子节点 / 新建同级节点 / 就地重命名"),
    ("Space（短按 / 按住拖拽）", "折叠展开子树 / 平移画布"),
    ("Ctrl/Cmd + G", "将选中节点收纳为新分组"),
    (
        "Ctrl/Cmd + Shift + F / D",
        "专注当前分支子树 / 脱离为根节点",
    ),
    (
        "Delete / Shift+Delete",
        "移出节点（保留卡片）/ 级联移出子树",
    ),
];

const GLOBAL_ITEMS: &[(&str, &str)] = &[
    ("Ctrl/Cmd + O", "导入 / 打开本地文档"),
    ("Ctrl + Tab / Shift+Tab", "顺 / 逆序循环切换已打开文档标签"),
    ("Ctrl/Cmd + 1 ~ 9", "快速切换第 1 ~ 9 个已打开文档标签"),
    ("Ctrl/Cmd + W", "关闭当前文档标签并立即释放内存缓存"),
    ("Ctrl/Cmd + K", "打开命令与文档/卡片模糊快搜面板"),
    ("Ctrl/Cmd + I", "展开/收起右侧「文档 / 卡片 / 详情」抽屉"),
    ("G", "从当前卡片/节点一键回溯原文页帧"),
    ("方向键 ↑ ↓ ← →", "在可见脑图节点间切换焦点"),
    ("Ctrl/Cmd + 0", "文档适宽 & 脑图自适应全图"),
    (
        "Ctrl/Cmd + Z / Shift+Z",
        "撤销 / 重做（支持彻底删除原子撤销）",
    ),
    ("F1 或 Shift + ?", "打开/关闭本快捷键速查面板"),
    ("Esc", "逐层关闭浮层、退出专注或取消编辑"),
];

fn render_group(ui: &mut egui::Ui, title: &str, items: &[(&str, &str)]) {
    theme::card_group_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            egui::RichText::new(title)
                .size(theme::FONT_SUBHEAD)
                .color(theme::TEXT_PRIMARY)
                .strong(),
        );
        ui.add_space(theme::SPACE_XS);
        ui.add(egui::Separator::default().horizontal());
        ui.add_space(theme::SPACE_XS);

        for &(shortcut, desc) in items {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(shortcut)
                        .size(theme::FONT_CAPTION)
                        .color(theme::ACCENT)
                        .strong(),
                );
                ui.label(
                    egui::RichText::new(desc)
                        .size(theme::FONT_CAPTION)
                        .color(theme::TEXT_SECONDARY),
                );
            });
            ui.add_space(theme::SPACE_XS * 0.5);
        }
    });
}

/// Renders the centered Chinese shortcut & feature cheat-sheet overlay when `local.help_overlay_open` is `true`.
pub fn render_help_overlay(ctx: &egui::Context, local: &mut UiLocalState) {
    if !local.help_overlay_open {
        return;
    }

    let viewport = ctx.content_rect();
    let safe_viewport = clamp_to_viewport(viewport, viewport, VIEWPORT_CLAMP_MARGIN);
    let target_w = (safe_viewport.width() - theme::SPACE_XL).clamp(320.0, 760.0);
    let area_id = egui::Id::unique("gloss_help_overlay");
    let est_h = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(520.0, |r| r.height())
        .min(safe_viewport.height());

    let desired = egui::Rect::from_min_size(
        egui::pos2(
            viewport.center().x - target_w * 0.5,
            viewport.center().y - est_h * 0.5,
        ),
        egui::vec2(target_w, est_h),
    );
    let clamped = clamp_to_viewport(desired, viewport, VIEWPORT_CLAMP_MARGIN);

    let area_resp = egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(clamped.min)
        .constrain_to(safe_viewport)
        .show(ctx, |ui| {
            ui.set_width(clamped.width());
            theme::floating_pill_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width((clamped.width() - theme::SPACE_XL).max(240.0));

                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("快捷键与功能说明")
                                .size(theme::FONT_TITLE)
                                .color(theme::TEXT_PRIMARY)
                                .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button("×")
                                .on_hover_text("关闭说明面板 (Esc)")
                                .clicked()
                            {
                                local.help_overlay_open = false;
                            }
                            ui.label(
                                egui::RichText::new("按 Esc 或点击外部关闭")
                                    .size(theme::FONT_CAPTION)
                                    .color(theme::TEXT_TERTIARY),
                            );
                        });
                    });

                    ui.add_space(theme::SPACE_XS);
                    ui.add(egui::Separator::default().horizontal());
                    ui.add_space(theme::SPACE_SM);

                    let max_scroll_h = (safe_viewport.height() - 96.0).clamp(160.0, 560.0);
                    egui::ScrollArea::vertical()
                        .id_salt("gloss_help_overlay_scroll")
                        .max_height(max_scroll_h)
                        .show(ui, |ui| {
                            let use_two_cols = ui.available_width() >= 520.0;
                            if use_two_cols {
                                ui.columns(2, |cols| {
                                    cols[0].vertical(|ui| {
                                        render_group(ui, "文档阅读与摘录", READER_ITEMS);
                                        ui.add_space(theme::SPACE_SM);
                                        render_group(ui, "卡片合并、颜色与双链", LINK_COLOR_ITEMS);
                                    });
                                    cols[1].vertical(|ui| {
                                        render_group(ui, "脑图操作与多选", MINDMAP_ITEMS);
                                        ui.add_space(theme::SPACE_SM);
                                        render_group(ui, "导航与全局", GLOBAL_ITEMS);
                                    });
                                });
                            } else {
                                render_group(ui, "文档阅读与摘录", READER_ITEMS);
                                ui.add_space(theme::SPACE_SM);
                                render_group(ui, "脑图操作与多选", MINDMAP_ITEMS);
                                ui.add_space(theme::SPACE_SM);
                                render_group(ui, "卡片合并、颜色与双链", LINK_COLOR_ITEMS);
                                ui.add_space(theme::SPACE_SM);
                                render_group(ui, "导航与全局", GLOBAL_ITEMS);
                            }
                        });
                });
            });
        });

    if area_resp.response.clicked_elsewhere() {
        local.help_overlay_open = false;
    }
}
