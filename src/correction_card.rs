use std::{ops::Range, time::Duration};

use gpui::{
    AnyElement, App, BorderStyle, Bounds, BoxShadow, ClipboardItem, Context, Div, FontWeight,
    HighlightStyle, TextLayout, Window, canvas, div, point, prelude::*, px, quad, relative, rgb,
    rgba, size,
};
use gpui_base::ElementExt as _;
use gpui_component::{
    Icon, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
};
use gpui_kit_assets::IconName;

use crate::{
    MiniTrans, SpeechSource, appearance_motion, dictionary_result_text,
    expression_correction::ExpressionCorrection, feedback_button, speech_wave,
};

pub(super) fn render(
    view: &MiniTrans,
    correction: &ExpressionCorrection,
    cx: &mut Context<MiniTrans>,
) -> AnyElement {
    let text = |id: &'static str, value: &str| {
        dictionary_result_text(
            (id, view.ai_generation),
            value.to_owned(),
            &view.dictionary_result_focus,
        )
    };
    let row = |label: &'static str, body: Div| {
        div()
            .flex()
            .items_start()
            .gap(px(10.))
            .text_size(px(12.))
            .line_height(relative(1.6))
            .text_color(rgb(0x424852))
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(58.))
                    .text_color(rgb(0x858b95))
                    .child(text(label, label)),
            )
            .child(body.flex_1().min_w(px(0.)))
    };

    let original = text("correction-original", &correction.original);
    let original_body = match correction.problematic_range.clone() {
        Some(range) if !range.is_empty() && correction.original.get(range.clone()).is_some() => {
            let original = original.highlights([(
                range.clone(),
                HighlightStyle {
                    color: Some(rgb(0x8a4b08).into()),
                    ..Default::default()
                },
            )]);
            let layout = original.layout().clone();
            div()
                .relative()
                .child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| paint_mark(&layout, &range, window),
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(original)
        }
        _ => div().child(original),
    };

    let card = div()
        .id("correction-card")
        .track_focus(&view.dictionary_result_focus)
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w_full()
        .min_w(px(0.))
        .gap(px(9.))
        .px(px(15.))
        .py(px(13.))
        .rounded(px(16.))
        .border_1()
        .border_color(rgba(0xcbd5e1b3))
        .bg(rgb(0xffffff))
        .shadow(vec![BoxShadow {
            color: rgb(0x0f172a).opacity(0.045).into(),
            offset: point(px(0.), px(5.)),
            blur_radius: px(22.),
            spread_radius: px(0.),
            inset: false,
        }])
        .child(
            div()
                .mb(px(1.))
                .text_size(px(13.))
                .font_weight(FontWeight(650.))
                .text_color(rgb(0x333339))
                .child(text("correction-heading", "表达纠错")),
        )
        .child(row("原句", original_body))
        .child(
            row(
                "建议改为",
                div().child(text("correction-suggestion", &correction.corrected)),
            )
            .child(actions(view, correction, cx)),
        )
        .child(row(
            "说明",
            div().child(text("correction-reason", &correction.reason)),
        ))
        .contain_text_selection("dictionary-correction")
        .into_any_element();

    appearance_motion::subtle_reveal(
        card,
        ("correction-reveal", view.ai_generation).into(),
        view.saved_appearance.motion_level,
    )
}

fn paint_mark(layout: &TextLayout, range: &Range<usize>, window: &mut Window) {
    let origin = layout.bounds().origin;
    let height = layout.line_height();
    let mut line_start = 0;
    let mut y = origin.y;
    for line in layout.line_layouts() {
        if line_start >= range.end {
            break;
        }
        // Each explicit newline consumes one byte. Soft wraps only change the row origin.
        let row_ends = line
            .wrap_boundaries()
            .iter()
            .map(|boundary| line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index)
            .chain([line.len()]);
        let mut row_start = 0;
        for row_end in row_ends {
            let start = range.start.max(line_start + row_start);
            let end = range.end.min(line_start + row_end);
            if start < end {
                let unwrapped = &line.unwrapped_layout;
                let x = origin.x - unwrapped.x_for_index(row_start);
                let left = x + unwrapped.x_for_index(start - line_start);
                let right = x + unwrapped.x_for_index(end - line_start);
                if right > left {
                    window.paint_quad(quad(
                        Bounds::new(
                            point(left - px(2.), y + px(1.)),
                            size(right - left + px(4.), height - px(2.)),
                        ),
                        px(3.),
                        rgb(0xfff0d9),
                        px(0.),
                        gpui::transparent_black(),
                        BorderStyle::Solid,
                    ));
                }
            }
            y += height;
            row_start = row_end;
        }
        line_start += line.len() + 1;
    }
}

fn action_button(id: &'static str, label: &'static str, cx: &App) -> Button {
    feedback_button(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(rgb(0x333339).into())
                .hover(rgb(0xf2f2f7).into())
                .hover_foreground(rgb(0x007aff).into()),
        )
        .size(px(27.))
        .p_0()
        .rounded(px(6.))
        .cursor_pointer()
        .accessibility_label(label)
        .tooltip(label)
}

fn actions(
    view: &MiniTrans,
    correction: &ExpressionCorrection,
    cx: &mut Context<MiniTrans>,
) -> Div {
    let copied = view.correction_copy_feedback.is_some();
    let copy_label = if copied {
        "已复制建议句"
    } else {
        "复制建议句"
    };
    let copy = action_button("copy-correction", copy_label, cx)
        .child(
            Icon::new(if copied {
                IconName::Check
            } else {
                IconName::Copy
            })
            .with_size(px(15.)),
        )
        .on_click(cx.listener(|this, _, _, cx| this.copy_correction(cx)));

    let active = view.speech_active(&correction.corrected, SpeechSource::Correction);
    let read_label = if active {
        "停止朗读建议句"
    } else {
        "朗读建议句"
    };
    let read = action_button("read-correction", read_label, cx)
        .icon(Icon::new(IconName::Volume2).when(active, |icon| icon.text_color(rgb(0x007aff))))
        .when(active, |button| button.bg(rgba(0x007aff14)))
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(correction) = &this.correction {
                this.toggle_speech(correction.corrected.clone(), SpeechSource::Correction, cx);
            }
        }));
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(4.))
        .child(copy)
        .child(speech_wave::render(
            read,
            "read-correction-wave",
            active && view.speech_playing(),
            view.speech_motion_level(),
        ))
}

impl MiniTrans {
    fn copy_correction(&mut self, cx: &mut Context<Self>) {
        let Some(correction) = &self.correction else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(correction.corrected.clone()));
        let timer = cx.background_executor().timer(Duration::from_millis(1200));
        self.correction_copy_feedback = Some(cx.spawn(async move |entity, cx| {
            timer.await;
            let _ = entity.update(cx, |this, cx| {
                this.correction_copy_feedback = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
}
