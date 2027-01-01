use std::time::{Duration, Instant};

use gpui::{
    AnyElement, ClipboardItem, Context, Div, IntoElement, Pixels, SharedString, Window, canvas,
    div, point, prelude::*, px, relative, rgb, rgba,
};
use gpui_component::{
    Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    input::Textarea,
    select::Select,
};
use gpui_kit_assets::IconName;

use crate::{
    MiniTrans, SpeechSource, fading_icon, feedback_button, has_chinese_characters, speech_wave,
};

const EDGE: f32 = 14.;
const SELECT_WIDTH: f32 = 116.;
const TRANSLATE_WIDTH: f32 = 72.;
const GAP: f32 = 8.;
const ACTIONS_WIDTH: f32 = 3. * 30. + 2. * 5. + GAP + TRANSLATE_WIDTH;
const RESULT_FONT_SIZE: f32 = 14.;
const WELCOME_FONT_SIZE: f32 = 16.;
const LINE_HEIGHT: f32 = 24.;
const TEXT_PADDING: f32 = 5.;
// XSmall adds 4px per side and the editor reserves 10px for the caret.
const EDITOR_INSETS: f32 = 2. * 4. + 10.;
const MAX_ROWS: usize = 4;

#[derive(Default)]
pub(super) struct ComposerLayout {
    width: Pixels,
    wrapped_rows: usize,
    transition: Option<Transition>,
}

#[derive(Clone, Copy, PartialEq)]
struct Frame {
    expansion: f32,
    input_height: f32,
    welcome: f32,
}

struct Transition {
    started: Instant,
    from: Frame,
    to: Frame,
}

impl Transition {
    fn sample(&self, now: Instant, seconds: f32) -> Frame {
        let elapsed = now.duration_since(self.started).as_secs_f32();
        if self.from == self.to || elapsed >= seconds {
            return self.to;
        }
        // Invert the time axis of the original cubic-bezier(.22, 1, .36, 1).
        let time = elapsed / seconds;
        let (mut low, mut high) = (0., 1.);
        for _ in 0..14 {
            let t = (low + high) * 0.5;
            let x = 3. * (1. - t) * t * (0.22 * (1. - t) + 0.36 * t) + t * t * t;
            if x < time {
                low = t;
            } else {
                high = t;
            }
        }
        let eased = 1. - (1. - low).powi(3);
        let interpolate = |from: f32, to: f32| from + (to - from) * eased;
        Frame {
            expansion: interpolate(self.from.expansion, self.to.expansion),
            input_height: interpolate(self.from.input_height, self.to.input_height),
            welcome: interpolate(self.from.welcome, self.to.welcome),
        }
    }
}

impl ComposerLayout {
    fn exceeds_compact_input(&self, query: &SharedString, window: &Window) -> bool {
        if query.is_empty() {
            return false;
        }
        if query.contains(['\r', '\n']) {
            return true;
        }
        // Compare against the settled compact slot, never the width being animated.
        let available =
            self.width - px(2. * EDGE + SELECT_WIDTH + ACTIONS_WIDTH + 2. * GAP + EDITOR_INSETS);
        let run = window.text_style().to_run(query.len());
        self.width > px(0.)
            && window
                .text_system()
                .shape_line(query.clone(), px(RESULT_FONT_SIZE), &[run], None)
                .width
                > available
    }

    fn expanded_rows(&self, query: &str, font_size: f32, window: &Window, cx: &gpui::App) -> usize {
        if query.is_empty() {
            return 1;
        }
        let lines = query.split('\n').take(MAX_ROWS).count();
        let width = self.width - px(2. * EDGE + EDITOR_INSETS);
        if self.wrapped_rows > 0 || lines == MAX_ROWS || width <= px(0.) {
            return lines.max(self.wrapped_rows);
        }

        // On a paste, aim for the expanded height before the editor reaches full width.
        // Once expanded its display map supplies the actual wrapped row count.
        let mut wrapper = cx
            .text_system()
            .line_wrapper(window.text_style().font(), px(font_size));
        let mut rows = lines;
        for line in query.split('\n') {
            rows += wrapper
                .wrap_line(
                    &[gpui::LineFragment::text(line)],
                    width,
                    gpui::IndentAdjustment::SameIndent,
                )
                .take(MAX_ROWS - rows)
                .count();
            if rows == MAX_ROWS {
                break;
            }
        }
        rows
    }

    fn frame(
        &mut self,
        expanded_rows: usize,
        welcome: bool,
        motion: usize,
        window: &Window,
    ) -> Frame {
        let target = if expanded_rows > 0 {
            Frame {
                expansion: 1.,
                input_height: (expanded_rows as f32 * LINE_HEIGHT + 12.).max(if welcome {
                    48.
                } else {
                    44.
                }),
                welcome: if welcome { 1. } else { 0. },
            }
        } else {
            Frame {
                expansion: 0.,
                input_height: 36.,
                welcome: 0.,
            }
        };
        let now = Instant::now();
        let transition = self.transition.get_or_insert(Transition {
            started: now,
            from: target,
            to: target,
        });
        let duration = match motion {
            0 => 0.,
            1 => 0.18,
            _ => 0.38,
        };
        let current = transition.sample(now, duration);
        if target != transition.to {
            *transition = Transition {
                started: now,
                from: current,
                to: target,
            };
        }
        if duration == 0. {
            transition.from = target;
            return target;
        }
        if current != target {
            window.request_animation_frame();
        }
        current
    }
}

impl MiniTrans {
    fn composer_speech_text<'a>(&'a self, query: &'a str, cx: &Context<Self>) -> &'a str {
        if self.result
            && self.sentence_mode()
            && query.trim() == self.result_query
            && has_chinese_characters(&self.result_query)
        {
            self.sentence_speech_text(cx)
        } else {
            query.trim()
        }
    }

    fn composer_speaker(&self, query: &str, motion: usize, cx: &mut Context<Self>) -> AnyElement {
        let speech_text = self.composer_speech_text(query, cx);
        let active = self.speech_active(speech_text, SpeechSource::Composer);
        let speaker = feedback_button("read-source")
            .ghost()
            .size(px(30.))
            .flex_shrink_0()
            .rounded(px(10.))
            .icon(Icon::new(IconName::Volume2).text_color(rgb(if active {
                0x007aff
            } else {
                0x7b8492
            })))
            .when(active, |button| button.bg(rgba(0x007aff14)))
            .tooltip(if active {
                "停止朗读"
            } else if speech_text != query.trim() {
                "朗读英文译文"
            } else {
                "朗读原文"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                let query = this.query.read(cx).value();
                let text = this.composer_speech_text(&query, cx).to_owned();
                this.toggle_speech(text, SpeechSource::Composer, cx);
            }));
        speech_wave::render(
            speaker,
            "read-source",
            active && self.speech_playing(),
            motion,
        )
    }

    fn composer_actions(
        &self,
        query: &str,
        motion: usize,
        horizontal: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let empty = query.trim().is_empty();
        let button_disabled = empty || matches!(self.ai_status.as_str(), "请求中" | "流式输出中");
        let source_actions = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(5.))
            .when(!empty, |row| {
                row.child(self.composer_speaker(query, motion, cx))
            })
            .child(
                feedback_button("copy-source")
                    .ghost()
                    .size(px(30.))
                    .flex_shrink_0()
                    .rounded(px(10.))
                    .icon(
                        Icon::new(if self.copied {
                            IconName::CopyCheck
                        } else {
                            IconName::Copy
                        })
                        .text_color(gpui::rgb(0x7b8492)),
                    )
                    .tooltip(if self.copied {
                        "已复制原文"
                    } else {
                        "复制原文"
                    })
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let text = this.query.read(cx).value().to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        this.copied = true;
                        if !matches!(this.ai_status.as_str(), "请求中" | "流式输出中") {
                            this.status = "原文已复制".into();
                        }
                        let timer = cx.background_executor().timer(Duration::from_millis(1200));
                        this.dictionary_copy_feedback = Some(cx.spawn(async move |entity, cx| {
                            timer.await;
                            let _ = entity.update(cx, |this, cx| {
                                this.copied = false;
                                cx.notify();
                            });
                        }));
                        cx.notify();
                    })),
            )
            .child(
                feedback_button("clear-query")
                    .ghost()
                    .size(px(30.))
                    .px_0()
                    .flex_shrink_0()
                    .rounded(px(10.))
                    .child(fading_icon(
                        Icon::new(IconName::Eraser)
                            .size(px(16.))
                            .text_color(gpui::rgb(0x7b8492)),
                        format!("clear-query-feedback-{}", self.query_clear_generation),
                        motion,
                        self.query_clearing,
                    ))
                    .tooltip("清空")
                    .disabled(query.is_empty() && !self.result)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_query_with_feedback(window, cx);
                    })),
            );
        let translate_action = Button::new("translate")
            .custom(
                ButtonCustomVariant::new(cx)
                    .color(rgb(0x007aff).into())
                    .foreground(rgb(0xffffff).into())
                    .hover(rgb(0x0066d6).into())
                    .active(rgb(0x005ecb).into()),
            )
            .flex_shrink_0()
            .accessibility_label("翻译")
            .child(div().text_size(px(13.)).font_semibold().child("翻译"))
            .w(px(TRANSLATE_WIDTH))
            .h(px(32.))
            .rounded(px(11.))
            .disabled(button_disabled)
            .when(button_disabled, |button| {
                button.bg(rgb(0xf1f5f9)).text_color(rgb(0x94a3b8))
            })
            // Custom variants tint their resting fill. Use the accent at full opacity here.
            .when(!button_disabled, |button| button.bg(rgb(0x007aff)))
            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)));

        // Only the icon group travels. The primary button stays against the right edge.
        let actions_width = if empty {
            ACTIONS_WIDTH - 35.
        } else {
            ACTIONS_WIDTH
        };
        div()
            .absolute()
            .left(px(EDGE))
            .right(px(EDGE))
            .bottom(px(10.))
            .h(px(32.))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right(px(actions_width))
                    .top(px(1.))
                    .h(px(30.))
                    .child(
                        div()
                            .absolute()
                            .left(relative(1. - horizontal))
                            .child(source_actions),
                    ),
            )
            .child(div().absolute().right_0().child(translate_action))
    }

    pub(super) fn render_dictionary_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self.query.read(cx).value();
        let motion = if cx.reduce_motion() {
            0
        } else {
            self.saved_appearance.motion_level
        };
        let welcome = !self.result;
        let expanded = welcome || self.composer_layout.exceeds_compact_input(&query, window);
        let expanded_rows = if expanded {
            let font_size = if welcome {
                WELCOME_FONT_SIZE
            } else {
                RESULT_FONT_SIZE
            };
            self.composer_layout
                .expanded_rows(&query, font_size, window, cx)
        } else {
            0
        };
        let frame = self
            .composer_layout
            .frame(expanded_rows, welcome, motion, window);
        // Separate the rows before sliding the actions underneath the editor.
        // Sampling the same path in reverse keeps their hit boxes disjoint.
        let vertical = (frame.expansion / 0.6).min(1.);
        let horizontal = ((frame.expansion - 0.6) / 0.4).clamp(0., 1.);
        let inset = 8. + 34. * vertical + 9. * frame.expansion;
        let height = 2. * inset + frame.input_height + 2.;
        // Leave room for device-pixel rounding inside the viewport at fractional scale.
        let text_height = frame.input_height - 2. * TEXT_PADDING;
        let visible_rows = ((text_height / LINE_HEIGHT) as usize).clamp(1, MAX_ROWS);
        self.query.update(cx, |state, cx| {
            state.set_compact_auto_grow(Some(visible_rows), cx)
        });

        let input = Textarea::new(&self.query)
            .xsmall()
            .h(px(frame.input_height))
            .py(px(TEXT_PADDING))
            .text_size(px(
                RESULT_FONT_SIZE + (WELCOME_FONT_SIZE - RESULT_FONT_SIZE) * frame.welcome
            ))
            .line_height(px(LINE_HEIGHT))
            .placeholder_color(rgb(0xaeaeb2))
            .bordered(false)
            .appearance(false)
            .border_0()
            .shadow_none()
            .aria_label("输入单词、短语或句子");

        let view = cx.weak_entity();
        let field = self.query.clone();
        let previous_width = self.composer_layout.width;
        let previous_rows = self.composer_layout.wrapped_rows;
        let measure = canvas(
            move |bounds, window, cx| {
                let width = bounds.size.width;
                // Keep the expanded row count if a collapse is reversed mid-flight.
                let rows = if expanded && frame.expansion == 1. {
                    field.read(cx).display_map().wrap_row_count().min(MAX_ROWS)
                } else if !expanded && frame.expansion == 0. {
                    0
                } else {
                    previous_rows
                };
                if width != previous_width || rows != previous_rows {
                    window.on_next_frame(move |_, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.composer_layout.width = width;
                            this.composer_layout.wrapped_rows = rows;
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        let direction = div()
            .absolute()
            .top(px(11.))
            .left(px(EDGE))
            .w(px(SELECT_WIDTH))
            .h(px(30.))
            .rounded_full()
            .bg(rgb(0xf1f5f9))
            .child(
                Select::new(&self.direction)
                    .w_full()
                    .h(px(30.))
                    .appearance(false)
                    .accessibility_label("翻译方向"),
            );
        let actions = self.composer_actions(&query, motion, horizontal, cx);
        let (card_border, shadow_color, shadow_offset, shadow_blur) = if self.result {
            (0xcbd5e1cc, rgb(0x0f172a).opacity(0.06), 8., 30.)
        } else {
            (0x00000012, rgb(0x000000).opacity(0.025), 1., 2.)
        };
        div()
            .relative()
            .w_full()
            .h(px(height))
            .rounded(px(12. + 6. * frame.welcome))
            .border_1()
            .border_color(rgba(card_border))
            .shadow(vec![gpui::BoxShadow {
                color: shadow_color.into(),
                offset: point(px(0.), px(shadow_offset)),
                blur_radius: px(shadow_blur),
                spread_radius: px(0.),
                inset: false,
            }])
            .bg(rgb(0xffffff))
            .child(direction)
            .child(
                div()
                    .absolute()
                    .top(px(inset))
                    .left(px(EDGE + (SELECT_WIDTH + GAP) * (1. - horizontal)))
                    .right(px(EDGE + (ACTIONS_WIDTH + GAP) * (1. - horizontal)))
                    .h(px(frame.input_height))
                    .child(input),
            )
            .child(actions)
            .child(measure)
            .into_any_element()
    }
}
