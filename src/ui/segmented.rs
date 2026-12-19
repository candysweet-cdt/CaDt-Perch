//! 分段单选控件：区服切换与反代的账号选择策略共用。等宽分段，当前项实心主色；
//! 指针点击，或聚焦后用左右键 / Home / End 切换。

use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets,
};
use eframe::egui::{
    FocusDirection, Id, Key, Modifiers, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    pos2, vec2,
};

/// `options` 每项是（可见文案，读屏名称）。返回用户本次改选到的下标；点回当前项、
/// 方向键移到的正是当前项或不可交互时为 `None`，调用方据此不必保存设置。
pub(super) fn show(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    id_salt: &'static str,
    options: &[(&str, String)],
    selected: usize,
    interactive: bool,
) -> Option<usize> {
    let keys: Vec<Id> = (0..options.len())
        .map(|index| ui.make_persistent_id((id_salt, index)))
        .collect();
    let bold = fonts.strong(t::BODY.size);
    let bold_labels: Vec<_> = options
        .iter()
        .map(|(label, _)| {
            ui.painter()
                .layout_no_wrap((*label).to_owned(), bold.clone(), p.on_accent.color32())
        })
        .collect();
    // 段宽按最宽的选中态（粗体）文字定，每段左右各留 16 DIP；42 的下限让两段的区服控件
    // 仍是 148 DIP，最小窗的标题旁也放得下。
    let widest = bold_labels
        .iter()
        .map(|galley| galley.size().x)
        .fold(0.0, f32::max)
        .max(42.0);
    let slot_width = widest + 32.0;
    let (rect, _) = ui.allocate_exact_size(
        vec2(slot_width * options.len() as f32, 36.0),
        Sense::hover(),
    );
    let track = rect.shrink(2.0);
    let painter = ui.painter();
    painter.rect_filled(track, t::RADIUS, p.canvas.color32());
    painter.rect_stroke(
        track,
        t::RADIUS,
        Stroke::new(1.0, p.outline.color32()),
        StrokeKind::Inside,
    );
    let regular = fonts.regular(t::BODY.size);
    let mut choice = None;
    for (i, ((label, name), bold_label)) in options.iter().zip(&bold_labels).enumerate() {
        let slot = Rect::from_min_size(
            pos2(rect.left() + i as f32 * slot_width, rect.top()),
            vec2(slot_width, rect.height()),
        );
        let sense = if interactive {
            Sense::click()
        } else {
            Sense::hover()
        };
        let resp = ui.interact(slot, keys[i], sense);
        let is_selected = i == selected;
        resp.widget_info(|| {
            WidgetInfo::selected(Role::RadioButton, interactive, is_selected, name)
        });
        if ui.is_rect_visible(slot) {
            let body = slot.shrink(4.0);
            let (ink, galley) = if is_selected {
                ui.painter()
                    .rect_filled(body, t::RADIUS - 2, p.accent.color32());
                (p.on_accent.color32(), bold_label.clone())
            } else {
                if interactive && resp.hovered() {
                    ui.painter()
                        .rect_filled(body, t::RADIUS - 2, p.hover.color32());
                }
                (
                    p.text.color32(),
                    ui.painter().layout_no_wrap(
                        (*label).to_owned(),
                        regular.clone(),
                        p.text.color32(),
                    ),
                )
            };
            let size = galley.size();
            ui.painter().galley(
                pos2(
                    body.center().x - size.x / 2.0,
                    body.center().y - size.y / 2.0,
                ),
                galley,
                ink,
            );
            if interactive && widgets::focus_ring(&resp) {
                // 选中段底色就是松针绿，同色焦点环看不见；改用与选中文字同色的环。
                let ring = if is_selected {
                    p.on_accent.color32()
                } else {
                    p.focus.color32()
                };
                ui.painter().rect_stroke(
                    body.shrink(1.0),
                    t::RADIUS - 2,
                    Stroke::new(t::FOCUS_WIDTH, ring),
                    StrokeKind::Inside,
                );
            }
        }
        if !interactive {
            continue;
        }
        if widgets::activated(ui, &resp) {
            resp.request_focus();
            if !is_selected {
                choice = Some(i);
            }
            continue;
        }
        if !resp.has_focus() {
            continue;
        }
        // 左右键循环移到相邻分段，Home / End 跳到首尾；移到哪段就选中哪段。
        // 同时取消 egui 默认的方向键焦点移动，免得焦点跳到旁边的工具按钮上。
        let last = options.len() - 1;
        let target = ui.input_mut(|input| {
            if input.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                Some((i + last) % options.len())
            } else if input.consume_key(Modifiers::NONE, Key::ArrowRight) {
                Some((i + 1) % options.len())
            } else if input.consume_key(Modifiers::NONE, Key::Home) {
                Some(0)
            } else {
                input.consume_key(Modifiers::NONE, Key::End).then_some(last)
            }
        });
        if let Some(next) = target {
            ui.memory_mut(|memory| {
                memory.move_focus(FocusDirection::None);
                memory.request_focus(keys[next]);
            });
            if next != selected {
                choice = Some(next);
            }
        }
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tokens::LIGHT;
    use eframe::egui::{Context, Event, PointerButton, RawInput, Shape};

    fn options() -> Vec<(&'static str, String)> {
        [
            ("balanced", "平均"),
            ("sequential", "逐个"),
            ("priority", "优先级"),
        ]
        .map(|(_, label)| (label, format!("账号选择策略：{label}")))
        .to_vec()
    }

    /// 渲染一帧，返回改选结果与各分段文字的（中心横坐标，宽度）。
    fn frame(
        ctx: &Context,
        events: Vec<Event>,
        options: &[(&str, String)],
        selected: usize,
        interactive: bool,
    ) -> (Option<usize>, Vec<(f32, f32)>) {
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let mut texts = Vec::new();
        let mut choice = None;
        let mut output = ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                choice = show(ui, &LIGHT, fonts, "test", options, selected, interactive);
            },
        );
        output.textures_delta.clear();
        for shape in &output.shapes {
            if let Shape::Text(text) = &shape.shape {
                let width = text.galley.size().x;
                texts.push((text.pos.x + width / 2.0, width));
            }
        }
        (choice, texts)
    }

    /// 在 `index` 那一段的文字中心按下并松开，汇总这几帧里的改选结果。
    /// 命中位置取自绘制结果，绘制与命中共用同一份布局。
    fn click(
        ctx: &Context,
        options: &[(&str, String)],
        index: usize,
        selected: usize,
        interactive: bool,
    ) -> Vec<usize> {
        let (_, texts) = frame(ctx, vec![], options, selected, interactive);
        let pos = pos2(texts[index].0, 18.0);
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut hits = Vec::new();
        for events in [
            vec![],
            vec![Event::PointerMoved(pos), button(true)],
            vec![button(false)],
        ] {
            hits.extend(frame(ctx, events, options, selected, interactive).0);
        }
        hits
    }

    fn key(key: Key) -> Vec<Event> {
        vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]
    }

    #[test]
    fn click_reports_only_a_real_change() {
        let ctx = Context::default();
        let options = options();
        // 点第三段：只报一次改选，且是点中的那一段。
        assert_eq!(click(&ctx, &options, 2, 0, true), [2]);
        // 点回当前项不算改选：免得无谓地保存设置、重启监听。
        assert_eq!(click(&ctx, &options, 0, 0, true), Vec::<usize>::new());
        // 弹层或拖拽进行中时整条控件不可交互。
        assert_eq!(click(&ctx, &options, 1, 0, false), Vec::<usize>::new());
    }

    #[test]
    fn arrow_keys_wrap_and_home_end_reach_the_edges() {
        let ctx = Context::default();
        let options = options();
        // 先点选末项，让焦点落在末段上；随后的帧按新值回显。
        assert_eq!(click(&ctx, &options, 2, 0, true), [2]);
        assert_eq!(
            frame(&ctx, key(Key::ArrowRight), &options, 2, true).0,
            Some(0)
        );
        assert_eq!(
            frame(&ctx, key(Key::ArrowLeft), &options, 0, true).0,
            Some(2)
        );
        assert_eq!(frame(&ctx, key(Key::Home), &options, 2, true).0, Some(0));
        assert_eq!(frame(&ctx, key(Key::End), &options, 0, true).0, Some(2));
        // 不可交互时方向键不产生改选。
        assert_eq!(frame(&ctx, key(Key::ArrowLeft), &options, 2, false).0, None);
    }

    #[test]
    fn slots_stay_equal_and_wide_enough_for_the_longest_label() {
        let ctx = Context::default();
        let long = vec![
            ("短", "短".to_owned()),
            ("很长很长的分段文案", "很长很长的分段文案".to_owned()),
            ("中", "中".to_owned()),
        ];
        for options in [options(), long] {
            let (_, texts) = frame(&ctx, vec![], &options, 1, true);
            let centers: Vec<f32> = texts.iter().map(|(center, _)| *center).collect();
            let slot_width = centers[1] - centers[0];
            assert!((centers[2] - centers[1] - slot_width).abs() < 0.01);
            // 段宽取最宽的文字并左右各留 16 DIP，且不低于 74 DIP。
            let widest = texts.iter().map(|(_, width)| *width).fold(0.0, f32::max);
            assert!(
                (slot_width - (widest + 32.0).max(74.0)).abs() < 0.01,
                "slot_width={slot_width} widest={widest}"
            );
            for (index, ((center, width), (label, _))) in
                texts.into_iter().zip(&options).enumerate()
            {
                // 文字必须完整落在本段 4 DIP 内边距之内，不能压到相邻分段。
                let slot_left = centers[0] - slot_width / 2.0 + index as f32 * slot_width;
                assert!(
                    center - width / 2.0 >= slot_left + 4.0
                        && center + width / 2.0 <= slot_left + slot_width - 4.0,
                    "「{label}」溢出所在分段：center={center} width={width}"
                );
            }
        }
    }
}
