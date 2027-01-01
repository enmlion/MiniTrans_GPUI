use std::{
    cell::Cell,
    rc::Rc,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, ClipboardItem, Div, Image, ImageFormat, IntoElement, Pixels, WindowControlArea,
    div, img, prelude::*, px, rgb,
};
use gpui_base::ElementExt as _;
use gpui_component::{
    Icon, Sizable, StyledExt, TitleBar,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    select::Select,
};
use gpui_kit_assets::IconName;

use super::{
    DictionaryCardEntry, MiniTrans, SpeechSource, dictionary_result_text, main_scroll, mini_window,
    query_in_progress_status, set_window_always_on_top, single_line, tray,
};

const EMPTY_HEIGHT: Pixels = px(mini_window::MIN_HEIGHT);
const MAX_HEIGHT: Pixels = px(mini_window::MAX_HEIGHT);
const TITLE_HEIGHT: Pixels = px(36.);
const FOOTER_HEIGHT: Pixels = px(40.);
const WHITE: u32 = 0xffffff;
const SURFACE: u32 = 0xfbfbfd;
const TEXT: u32 = 0x1d1d1f;
const MUTED: u32 = 0x64646b;
const ACCENT: u32 = 0x007aff;
const BORDER: u32 = 0xe5e5ea;

static BRAND_ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../assets/tray-icon.png").to_vec(),
    ))
});

fn mini_button(id: &'static str, label: &'static str, icon: IconName, color: u32) -> Button {
    Button::new(id)
        .ghost()
        .size(px(26.))
        .px_0()
        .rounded(px(6.))
        .icon(Icon::new(icon).size(px(15.)).text_color(rgb(color)))
        .accessibility_label(label)
        .tooltip(label)
        .hover(|style| style.bg(rgb(0xeff3f8)))
}

impl MiniTrans {
    pub(super) fn render_main_titlebar(&self, cx: &mut gpui::Context<Self>) -> AnyElement {
        TitleBar::new()
            .bg(rgb(SURFACE))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(12.)).child("MiniTrans"))
                    .child(
                        div().occlude().pr(px(3.)).child(
                            mini_button("enter-mini-mode", "简洁模式", IconName::Minimize2, MUTED)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.enter_mini_mode(window, cx);
                                })),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn enter_mini_mode(&mut self, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        let draft = single_line(&self.query.read(cx).value());
        self.direction
            .update(cx, |direction, cx| direction.dismiss(window, cx));
        let input = cx.new(|cx| InputState::new(window, cx).default_value(draft));
        cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if this.mini_mode.as_ref() != Some(&input) {
                return;
            }
            match event {
                InputEvent::PressEnter {
                    shift: false,
                    secondary: false,
                } => this.submit_mini(cx),
                InputEvent::Change => {
                    let input = input.read(cx);
                    if this.result && !input.is_composing() && input.value().trim().is_empty() {
                        this.reset_search();
                    }
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();
        self.mini_mode = Some(input.clone());
        mini_window::enter(window, cx);
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn leave_mini_mode(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(input) = self.mini_mode.take() else {
            return;
        };
        let draft = input.read(cx).value();
        if draft.as_ref() != single_line(&self.query.read(cx).value()) {
            self.query
                .update(cx, |state, cx| state.set_value(draft, window, cx));
        }
        self.direction
            .update(cx, |direction, cx| direction.dismiss(window, cx));
        mini_window::leave(window, cx);
        if self.page == 0 {
            self.query.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    fn mini_titlebar(&self, cx: &mut gpui::Context<Self>) -> Div {
        let pin_label = if self.pinned {
            "取消置顶"
        } else {
            "置顶窗口"
        };
        div()
            .h(TITLE_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(12.))
            .pr(px(6.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .bg(rgb(SURFACE))
            .child(
                div()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(img(BRAND_ICON.clone()).size(px(16.)))
                    .child(div().text_size(px(13.)).font_semibold().child("MiniTrans")),
            )
            .child(
                div().w(px(93.)).h(px(23.)).flex_none().child(
                    Select::new(&self.direction)
                        .xsmall()
                        .appearance(false)
                        .w_full()
                        .h_full()
                        .menu_width(px(98.))
                        .menu_max_h(px(61.))
                        .accessibility_label("翻译方向"),
                ),
            )
            .child(
                div()
                    .h_full()
                    .flex_1()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                mini_button(
                    "mini-pin",
                    pin_label,
                    IconName::Pin,
                    if self.pinned { ACCENT } else { MUTED },
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    let pinned = !this.pinned;
                    if set_window_always_on_top(window, pinned) {
                        this.pinned = pinned;
                        cx.notify();
                    }
                })),
            )
            .child(
                mini_button("mini-restore", "还原主窗口", IconName::Square, MUTED)
                    .on_click(cx.listener(|this, _, window, cx| this.leave_mini_mode(window, cx))),
            )
            .child(
                mini_button("mini-close", "关闭", IconName::X, MUTED).on_click(|_, window, _| {
                    if tray::is_installed() && !tray::is_quitting() {
                        tray::hide(window);
                    } else {
                        window.remove_window();
                    }
                }),
            )
    }

    fn mini_speaker(&self, id: &'static str, text: String, cx: &mut gpui::Context<Self>) -> Button {
        let active = self.speech_active(&text, SpeechSource::Dictionary);
        mini_button(
            id,
            if active { "停止朗读" } else { "朗读" },
            IconName::Volume2,
            if active { ACCENT } else { MUTED },
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_speech(text.clone(), SpeechSource::Dictionary, cx);
        }))
    }

    fn mini_word_body(
        &self,
        entry: DictionaryCardEntry,
        cx: &mut gpui::Context<Self>,
    ) -> (Div, String, String) {
        let word = entry.word.clone();
        if entry.source_chinese.is_some() {
            return (
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w(px(0.))
                            .text_size(px(16.))
                            .text_color(rgb(ACCENT))
                            .child(word.clone()),
                    )
                    .child(self.mini_speaker("mini-candidate-speak", word.clone(), cx)),
                word.clone(),
                word,
            );
        }

        let definitions = entry.definitions(&self.ai_text);
        let forms = entry.word_forms();
        let mut copy = vec![word.clone()];
        copy.extend(definitions.iter().map(|(pos, meaning)| {
            if pos.is_empty() {
                meaning.clone()
            } else {
                format!("{pos} {meaning}")
            }
        }));
        if !forms.is_empty() {
            copy.push(forms.join("    "));
        }
        let phonetic = entry.phonetic.trim().trim_matches('/');
        let body = div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(div().text_size(px(18.)).font_semibold().child(word.clone()))
                    .child(self.mini_speaker("mini-headword-speak", word.clone(), cx))
                    .when(!matches!(phonetic, "" | "-" | "—"), |row| {
                        row.child(div().text_color(rgb(MUTED)).child(format!("/{phonetic}/")))
                    }),
            )
            .children(definitions.into_iter().map(|(pos, meaning)| {
                div()
                    .flex()
                    .gap_2()
                    .when(!pos.is_empty(), |row| {
                        row.child(
                            div()
                                .min_w(px(38.))
                                .flex_none()
                                .text_color(rgb(MUTED))
                                .child(pos),
                        )
                    })
                    .child(div().flex_1().min_w(px(0.)).child(meaning))
            }))
            .when(!forms.is_empty(), |body| {
                body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(12.))
                        .gap_y(px(4.))
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .children(forms.into_iter().map(|form| div().child(form))),
                )
            });
        (body, word, copy.join("\n"))
    }

    pub(super) fn render_mini_mode(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let input = self.mini_mode.as_ref().expect("Mini Mode input").clone();
        let input_id = input.entity_id();
        let height = window
            .use_keyed_state(("mini-height", input_id), cx, |_, _| {
                Rc::new(Cell::new(EMPTY_HEIGHT))
            })
            .read(cx)
            .clone();
        let draft = input.read(cx).value();
        let show_result = self.result
            && !draft.trim().is_empty()
            && draft.trim() == single_line(&self.result_query);
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .text_color(rgb(TEXT))
            .bg(rgb(WHITE))
            .child(self.mini_titlebar(cx))
            .child(
                div()
                    .h(EMPTY_HEIGHT - TITLE_HEIGHT)
                    .flex_none()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .w_full()
                            .h(px(42.))
                            .flex()
                            .items_center()
                            .pr(px(3.))
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .child(
                                Input::new(&input)
                                    .w_full()
                                    .h_full()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .appearance(false)
                                    .focus_bordered(false)
                                    .text_size(px(17.))
                                    .aria_label("输入文本"),
                            )
                            .child(
                                mini_button("mini-search", "查询", IconName::Search, ACCENT)
                                    .on_click(cx.listener(|this, _, _, cx| this.submit_mini(cx))),
                            ),
                    ),
            );

        let entity = cx.entity().downgrade();
        let request_height = move |wanted: Pixels, window: &mut gpui::Window| {
            if height.replace(wanted) == wanted {
                return;
            }
            let entity = entity.clone();
            let height = height.clone();
            window.on_next_frame(move |window, cx| {
                if height.get() == wanted
                    && entity.upgrade().is_some_and(|this| {
                        this.read(cx)
                            .mini_mode
                            .as_ref()
                            .is_some_and(|input| input.entity_id() == input_id)
                    })
                {
                    mini_window::resize(window, cx, wanted);
                }
            });
        };

        if !show_result {
            request_height(EMPTY_HEIGHT, window);
            return root.into_any_element();
        }

        let has_sentence = self.sentence_mode() && !self.ai_text.trim().is_empty();
        let (body, actions) = if has_sentence {
            let translation = self.ai_text.clone();
            (
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child("译文"),
                    )
                    .child(
                        div()
                            .id("mini-sentence-result-focus")
                            .track_focus(&self.dictionary_result_focus)
                            .text_size(px(15.))
                            .cursor_text()
                            .child(dictionary_result_text(
                                ("mini-sentence-translation", self.ai_generation),
                                translation.clone(),
                                &self.dictionary_result_focus,
                            ))
                            .contain_text_selection("mini-sentence-result"),
                    ),
                Some((translation.clone(), translation)),
            )
        } else if let Some(entry) = self.mini_dictionary_entry(cx) {
            let (body, speak, copy) = self.mini_word_body(entry, cx);
            (body, Some((speak, copy)))
        } else {
            let message = match self.ai_status.as_str() {
                "请求中" | "流式输出中" => query_in_progress_status(self.result_kind, true),
                _ if self.status.is_empty() => "暂无结果",
                _ => &self.status,
            };
            (div().text_color(rgb(MUTED)).child(message.to_owned()), None)
        };

        let content = div()
            .flex_none()
            .w_full()
            .on_children_prepainted(move |children, window, _| {
                if let Some(bounds) = children.first() {
                    request_height(
                        (EMPTY_HEIGHT + FOOTER_HEIGHT + bounds.size.height)
                            .ceil()
                            .min(MAX_HEIGHT),
                        window,
                    );
                }
            })
            .child(
                body.w_full()
                    .min_w(px(0.))
                    .px(px(15.))
                    .pt(px(3.))
                    .pb(px(5.))
                    .text_size(px(14.)),
            );

        let link = if self.sentence_mode() {
            "进入翻译页面"
        } else {
            "更多释义"
        };
        let mut footer = div()
            .h(FOOTER_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.))
            .px(px(10.));
        if let Some((speak, copy)) = actions {
            footer = footer.child(self.mini_speaker("mini-result-speak", speak, cx));
            let can_copy = !has_sentence || self.ai_status == "已完成";
            footer = footer.when(can_copy, |footer| {
                let generation = self.ai_generation;
                let copy_feedback = has_sentence.then(|| {
                    window.use_keyed_state(("mini-sentence-copy", generation), cx, |_, _| {
                        None::<Instant>
                    })
                });
                let copied = copy_feedback
                    .as_ref()
                    .is_some_and(|feedback| feedback.read(cx).is_some());
                footer.child(
                    mini_button(
                        "mini-result-copy",
                        if copied { "已复制" } else { "复制" },
                        if copied {
                            IconName::CopyCheck
                        } else {
                            IconName::Copy
                        },
                        if copied { ACCENT } else { MUTED },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if has_sentence
                            && (this.ai_generation != generation || this.ai_status != "已完成")
                        {
                            return;
                        }
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        if let Some(feedback) = &copy_feedback {
                            let copied_at = Instant::now();
                            feedback.update(cx, |state, _| *state = Some(copied_at));
                            let feedback = feedback.downgrade();
                            let timer = cx.background_executor().timer(Duration::from_millis(1300));
                            cx.spawn(async move |view, cx| {
                                timer.await;
                                let _ = view.update(cx, |_, cx| {
                                    let Some(feedback) = feedback.upgrade() else {
                                        return;
                                    };
                                    if *feedback.read(cx) == Some(copied_at) {
                                        feedback.update(cx, |state, _| *state = None);
                                        cx.notify();
                                    }
                                });
                            })
                            .detach();
                            cx.notify();
                        }
                    })),
                )
            });
        }
        footer = footer
            .child(div().flex_1())
            .when(self.result_kind.is_some(), |footer| {
                footer.child(
                    Button::new("mini-more")
                        .ghost()
                        .rounded(px(6.))
                        .h(px(26.))
                        .px(px(5.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .text_size(px(12.))
                                .text_color(rgb(ACCENT))
                                .child(link)
                                .child(Icon::new(IconName::ChevronRight).size(px(13.))),
                        )
                        .accessibility_label(link)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.page != 0 {
                                this.navigate_to(0, window, cx);
                            }
                            this.leave_mini_mode(window, cx);
                        })),
                )
            });
        root = root
            .child(main_scroll::vertical(
                ("mini-results", self.ai_generation),
                content,
                window,
                cx,
            ))
            .child(footer);
        root.into_any_element()
    }
}
