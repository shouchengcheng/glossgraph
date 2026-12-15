//! Centered floating shortcut & feature cheat-sheet overlay (`C-h ?` / `F1`).

use crate::theme;
use crate::view_model::{clamp_to_viewport, UiLocalState, VIEWPORT_CLAMP_MARGIN};

const GLOBAL_ITEMS: &[(&str, &str)] = &[
    ("M-x（兼容 Ctrl/Cmd+K）", "打开 / 关闭命令与卡片快搜面板"),
    (
        "C-g（兼容 Esc）",
        "万能取消（前缀 / 浮层 / 编辑态 / 选区 / 专注模式）",
    ),
    ("C-/（兼容 Ctrl/Cmd+Z）", "撤销（支持彻底删除原子撤销）"),
    ("C-S-/（兼容 Ctrl/Cmd+Shift+Z）", "重做"),
    ("C-h ? / F1", "打开 / 关闭本快捷键速查面板"),
];

const WINDOW_VIEW_ITEMS: &[(&str, &str)] = &[
    ("C-x 1", "当前焦点面板（文档或脑图）动画全屏"),
    ("C-x 2 / C-x 3", "动画恢复左右分栏"),
    ("C-x o", "切换文档 / 脑图焦点（全屏态自动切回分栏）"),
    ("C-x 0", "切换右侧检查器显示 / 隐藏"),
    ("M-1 / M-2 / M-3", "动画直达 全屏文档 / 左右分栏 / 全屏脑图"),
];

const DOCUMENT_ITEMS: &[(&str, &str)] = &[
    ("C-x C-f", "导入文档至当前工作文件夹"),
    ("C-x b", "打开命令面板快速切换文档"),
    ("C-x k", "关闭当前文档标签并释放 CPU/GPU 内存"),
    ("C-x → / C-x ←", "切换下一个 / 上一个已打开文档标签"),
    ("Ctrl/Cmd + 1 ~ 9", "直达第 1 ~ 9 个已打开文档标签"),
    ("R / Enter", "选区后一键区域截图并加入脑图"),
];

const NAVIGATION_ITEMS: &[(&str, &str)] = &[
    ("C-v / M-v", "文档下一页 / 上一页（兼容 PgDn / PgUp）"),
    ("M-< / M->", "文档首页 / 末页（兼容 Home / End）"),
    (
        "C-n / C-p / C-f / C-b",
        "命令面板上下选择 / 脑图节点下、上、右、左漫游",
    ),
    ("方向键 ↑ ↓ ← →", "在可见脑图节点间切换焦点"),
    ("C-l", "脑图一键居中适图"),
    ("Ctrl/Cmd + 0", "文档适宽 100% & 脑图自适应全图"),
];

const MINDMAP_ITEMS: &[(&str, &str)] = &[
    (
        "C-c g",
        "双向回溯（文档选中摘录框 -> 定位脑图；脑图卡片 -> 回溯原文）",
    ),
    ("C-c f", "切换当前分支专注模式（Hoist）"),
    ("C-c l", "切换跨分支双链虚线显隐"),
    ("C-c a", "切换全局脑图卡片批注小框显隐"),
    ("C-c r", "脑图自适应包围盒自动排版"),
    ("C-c k", "从脑图移出当前选中节点（Shift+Delete 级联移出）"),
    (
        "Tab / Enter / F2",
        "新建子节点 / 新建同级节点 / 重命名节点或详情标题",
    ),
    ("1 ~ 5 / Space", "设置 5 组语义色 / 短按折叠展开子树"),
    (
        "底部「标签」过滤",
        "按工作区标签多选高亮筛选脑图卡片（100% vs 20% 强对比）",
    ),
];

const MOUSE_ITEMS: &[(&str, &str)] = &[
    (
        "拖拽框选 PDF",
        "弹出区域截图浮层（全屏文档截图自动回弹分栏）",
    ),
    ("拖拽截图框 8 控制柄", "实时调整区域截图范围并异步重裁"),
    (
        "拖拽已选中截图框内部",
        "保持宽高平移截图框（C-g / Esc 取消回滚）",
    ),
    ("Ctrl/Cmd + 滚轮", "平滑缩放 PDF 页面或脑图画布"),
    ("Space + 拖拽", "平移脑图画布"),
    ("空白处框选 / Shift+点击", "框选或加选多个脑图节点"),
    ("Shift + 拖拽节点", "拖至目标节点松手，合并卡片与原文锚点"),
    ("Alt + 拖拽节点", "拖至另一节点松手，建立跨分支双向链接"),
    ("双击中缝分割线", "恢复 50% / 50% 对称分栏"),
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
    let target_w = (safe_viewport.width() - theme::SPACE_XL).clamp(320.0, 780.0);
    let area_id = egui::Id::unique("gloss_help_overlay");
    let est_h = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(540.0, |r| r.height())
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
                            egui::RichText::new("Emacs 风格快捷键与功能说明")
                                .size(theme::FONT_TITLE)
                                .color(theme::TEXT_PRIMARY)
                                .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button("×")
                                .on_hover_text("关闭说明面板 (C-g / Esc)")
                                .clicked()
                            {
                                local.help_overlay_open = false;
                            }
                            ui.label(
                                egui::RichText::new("按 C-g / Esc 或点击外部关闭")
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
                        .auto_shrink([false, false])
                        .max_height(max_scroll_h)
                        .show(ui, |ui| {
                            let use_two_cols = ui.available_width() >= 520.0;
                            if use_two_cols {
                                ui.columns(2, |cols| {
                                    cols[0].vertical(|ui| {
                                        render_group(ui, "全局", GLOBAL_ITEMS);
                                        ui.add_space(theme::SPACE_SM);
                                        render_group(ui, "窗口与视图", WINDOW_VIEW_ITEMS);
                                        ui.add_space(theme::SPACE_SM);
                                        render_group(ui, "文档", DOCUMENT_ITEMS);
                                    });
                                    cols[1].vertical(|ui| {
                                        render_group(ui, "导航", NAVIGATION_ITEMS);
                                        ui.add_space(theme::SPACE_SM);
                                        render_group(ui, "脑图", MINDMAP_ITEMS);
                                        ui.add_space(theme::SPACE_SM);
                                        render_group(ui, "鼠标交互", MOUSE_ITEMS);
                                    });
                                });
                            } else {
                                render_group(ui, "全局", GLOBAL_ITEMS);
                                ui.add_space(theme::SPACE_SM);
                                render_group(ui, "窗口与视图", WINDOW_VIEW_ITEMS);
                                ui.add_space(theme::SPACE_SM);
                                render_group(ui, "文档", DOCUMENT_ITEMS);
                                ui.add_space(theme::SPACE_SM);
                                render_group(ui, "导航", NAVIGATION_ITEMS);
                                ui.add_space(theme::SPACE_SM);
                                render_group(ui, "脑图", MINDMAP_ITEMS);
                                ui.add_space(theme::SPACE_SM);
                                render_group(ui, "鼠标交互", MOUSE_ITEMS);
                            }
                        });
                });
            });
        });

    if area_resp.response.clicked_elsewhere() {
        local.help_overlay_open = false;
    }
}
