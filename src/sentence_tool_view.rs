use std::sync::Arc;

use gpui::{
    App, BoxShadow, Context, Div, ElementId, Font, FontWeight, HighlightStyle, ImageSource,
    IntoElement, Pixels, StyleRefinement, div, point, prelude::*, px, relative, rems, rgb, rgba,
};
use gpui_base::{MarkdownExtensions, TextView, TextViewStyle};
use gpui_component::{
    Icon, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    spinner::Spinner,
};
use gpui_kit_assets::IconName;

use crate::appearance_motion;
use crate::sentence_tools::{SentenceToolKind, SentenceToolResult, WritingUpgrade};
use crate::settings_store::AppearancePreferences;
use crate::{MiniTrans, SentenceToolPanel, SentenceToolState};

pub(crate) fn action_button(id: &'static str, label: &'static str, cx: &App) -> Button {
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .color(rgb(0xf2f2f7).into())
                .foreground(rgb(0x007aff).into())
                .hover(rgb(0xe5e5ea).into())
                .active(rgb(0xe5e5ea).into()),
        )
        .bg(rgb(0xf2f2f7))
        .h(px(28.))
        .px(px(10.))
        .rounded(px(6.))
        .cursor_pointer()
        .accessibility_label(label)
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
}

pub(crate) fn render(
    panel: &SentenceToolPanel,
    font: Font,
    font_size: Pixels,
    appearance: AppearancePreferences,
    cx: &mut Context<MiniTrans>,
) -> impl IntoElement {
    let kind = panel.kind;
    let close = Button::new("close-sentence-tool")
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(rgb(0x7a828e).into())
                .hover(rgb(0xf1f4f8).into())
                .hover_foreground(rgb(0x2871b9).into()),
        )
        .h(px(22.))
        .px(px(7.))
        .rounded(px(6.))
        .cursor_pointer()
        .accessibility_label(format!("收起{}", kind.title()))
        .child(div().text_size(px(11.)).child("收起"))
        .on_click(cx.listener(|this, _, _, cx| this.close_sentence_tool(cx)));

    let body = match &panel.state {
        SentenceToolState::Loading(_) => loading(kind, appearance.motion_level).into_any_element(),
        SentenceToolState::Error(error) => {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(12.))
                        .line_height(relative(1.5))
                        .text_color(rgb(0x8c4b46))
                        .child(error.clone()),
                )
                .child(action_button("retry-sentence-tool", "重试", cx).on_click(
                    cx.listener(move |this, _, _, cx| this.toggle_sentence_tool(kind, cx)),
                ))
                .into_any_element()
        }
        SentenceToolState::Ready(SentenceToolResult::Grammar(markdown)) => {
            grammar(markdown, font, font_size).into_any_element()
        }
        SentenceToolState::Ready(SentenceToolResult::Upgrade(versions)) => div()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .gap(px(12.))
            .font(font)
            .children(versions.iter().enumerate().map(|(index, version)| {
                upgrade_version(
                    version,
                    index,
                    panel.copied_upgrade == Some(index),
                    font_size,
                    cx,
                )
            }))
            .into_any_element(),
    };

    let card = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(0.))
        .flex_shrink_0()
        .gap(px(8.))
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
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight(650.))
                        .text_color(rgb(0x333339))
                        .child(kind.title().to_owned()),
                )
                .child(close),
        )
        .child(body)
        .into_any_element();

    let id = match kind {
        SentenceToolKind::Grammar => "grammar-tool-card",
        SentenceToolKind::Upgrade => "upgrade-tool-card",
    };
    appearance_motion::subtle_reveal(card, id.into(), appearance.motion_level)
}

fn loading(kind: SentenceToolKind, motion_level: usize) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .py(px(5.))
        .text_size(px(12.))
        .text_color(rgb(0x85858c))
        .when(motion_level != 0, |row| {
            row.child(
                Spinner::new()
                    .with_size(px(14.))
                    .color(rgb(0x007aff).into()),
            )
        })
        .child(match kind {
            SentenceToolKind::Grammar => "正在拆解句子结构…",
            SentenceToolKind::Upgrade => "正在整理升级表达…",
        })
}

fn grammar(markdown: &str, font: Font, font_size: Pixels) -> TextView {
    let style = TextViewStyle::default()
        .with_foreground(rgb(0x3f4854).into())
        .with_paragraph_gap(rems(0.5))
        .with_heading(move |_| {
            StyleRefinement::default()
                .border_l(px(3.))
                .border_color(rgb(0xe58b87))
                .pl(px(10.))
                .text_color(rgb(0x27364a))
                .text_size(font_size + px(1.))
                .line_height(relative(1.45))
                .font_weight(FontWeight::BOLD)
        })
        .with_strong(HighlightStyle {
            color: Some(rgb(0x315c85).into()),
            ..Default::default()
        })
        .with_inline_code_style(StyleRefinement::default().text_color(rgb(0x315c85)))
        .with_list_style(StyleRefinement::default().text_color(rgb(0x77a5d5)));

    markdown_view("sentence-grammar-markdown", markdown, style)
        .font(font)
        .text_size(font_size)
        .line_height(relative(1.75))
}

fn markdown_view(id: impl Into<ElementId>, markdown: &str, style: TextViewStyle) -> TextView {
    let mut table = StyleRefinement::default();
    table.overflow.x = Some(gpui::Overflow::Scroll);
    TextView::markdown(id, unwrap_markdown(markdown).to_owned())
        .markdown_extensions(MarkdownExtensions::default().raw_html(false))
        .link(|_, _| None)
        .on_link_click(|_, _, _, _| {})
        .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
        .style(style.with_table(table))
        .w_full()
        .min_w(px(0.))
}

fn unwrap_markdown(markdown: &str) -> &str {
    let markdown = markdown.trim();
    let Some((opening, tail)) = markdown.split_once('\n') else {
        return markdown;
    };
    let Some((body, closing)) = tail.rsplit_once('\n') else {
        return markdown;
    };
    let opening = opening.trim_end();
    let fence_len = opening.bytes().take_while(|byte| *byte == b'`').count();
    let (fence, language) = opening.split_at(fence_len);
    if fence_len >= 3
        && (language.trim().eq_ignore_ascii_case("markdown")
            || language.trim().eq_ignore_ascii_case("md"))
        && closing.trim() == fence
    {
        body
    } else {
        markdown
    }
}

fn upgrade_version(
    version: &WritingUpgrade,
    index: usize,
    copied: bool,
    font_size: Pixels,
    cx: &mut Context<MiniTrans>,
) -> Div {
    let copy_label = format!(
        "{}写作升级版本 {}",
        if copied { "已复制" } else { "复制" },
        index + 1,
    );
    let copy = Button::new(("copy-sentence-upgrade", index))
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(rgb(0x333339).into())
                .hover(rgb(0xf2f2f7).into())
                .hover_foreground(rgb(0x007aff).into()),
        )
        .w(px(27.))
        .h(px(27.))
        .p_0()
        .flex_shrink_0()
        .rounded(px(6.))
        .cursor_pointer()
        .child(
            Icon::new(if copied {
                IconName::Check
            } else {
                IconName::Copy
            })
            .with_size(px(15.)),
        )
        .accessibility_label(copy_label.clone())
        .tooltip(copy_label)
        .on_click(cx.listener(move |this, _, _, cx| this.copy_sentence_upgrade(index, cx)));

    div()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .when(index != 0, |version| {
            version
                .pt(px(10.))
                .border_t_1()
                .border_color(rgba(0x0000000f))
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    markdown_view(
                        ("sentence-upgrade-label", index),
                        &version.label,
                        TextViewStyle::default().with_foreground(rgb(0x2871b9).into()),
                    )
                    .flex_1()
                    .text_size(px(12.))
                    .font_weight(FontWeight(650.)),
                )
                .child(copy),
        )
        .child(
            markdown_view(
                ("sentence-upgrade-text", index),
                &version.text,
                TextViewStyle::default().with_foreground(rgb(0x27364a).into()),
            )
            .mt(px(2.))
            .mb(px(4.))
            .text_size(font_size)
            .font_weight(FontWeight(550.))
            .line_height(relative(1.6)),
        )
        .child(
            markdown_view(
                ("sentence-upgrade-explanation", index),
                &version.explanation,
                TextViewStyle::default().with_foreground(rgb(0x737782).into()),
            )
            .text_size(font_size - px(2.))
            .line_height(relative(1.6)),
        )
}
