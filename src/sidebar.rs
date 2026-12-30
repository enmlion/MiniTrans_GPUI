use std::time::{Duration, Instant};

use gpui::{
    App, BoxShadow, ClickEvent, Context, Div, ElementId, FocusHandle, FontWeight, Role, Window,
    div, hsla, prelude::*, px, rgb,
};
use gpui_component::{Icon, tooltip::Tooltip};

use crate::{MiniTrans, PAGES, settings_store};

const BRAND_ICON: &[u8] = include_bytes!("../assets/sidebar/settings-2.svg");
const COLLAPSE_ICON: &[u8] = include_bytes!("../assets/sidebar/panel-left-close.svg");
const EXPAND_ICON: &[u8] = include_bytes!("../assets/sidebar/panel-left-open.svg");
const PAGE_ICONS: [&[u8]; PAGES.len()] = [
    include_bytes!("../assets/sidebar/book-open.svg"),
    include_bytes!("../assets/sidebar/languages.svg"),
    include_bytes!("../assets/sidebar/message-square-text.svg"),
    include_bytes!("../assets/sidebar/sliders-horizontal.svg"),
    include_bytes!("../assets/sidebar/sparkles.svg"),
    include_bytes!("../assets/sidebar/database.svg"),
];
const WIDTH_TRANSITION: Duration = Duration::from_millis(180);

pub(super) struct SidebarState {
    toggle_focus: FocusHandle,
    page_focus: [FocusHandle; PAGES.len()],
    animation: Option<(Instant, f32)>,
}

impl SidebarState {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            toggle_focus: cx.focus_handle(),
            page_focus: std::array::from_fn(|_| cx.focus_handle()),
            animation: None,
        }
    }

    fn openness(&self, collapsed: bool, now: Instant) -> f32 {
        let target = if collapsed { 0. } else { 1. };
        let Some((started, from)) = self.animation else {
            return target;
        };
        let time =
            (now.duration_since(started).as_secs_f32() / WIDTH_TRANSITION.as_secs_f32()).min(1.);
        let ease = 1. - (1. - time).powi(3);
        from + (target - from) * ease
    }
}

impl MiniTrans {
    pub(super) fn render_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let viewport_width = window.viewport_size().width;
        let (width, padding) = if viewport_width <= px(700.) {
            (px(156.), px(7.))
        } else if viewport_width <= px(720.) {
            (px(156.), px(8.))
        } else {
            (px(168.), px(10.))
        };

        let now = Instant::now();
        if self.sidebar.animation.is_some_and(|(started, _)| {
            cx.reduce_motion()
                || self.motion_level == 0
                || now.duration_since(started) >= WIDTH_TRANSITION
        }) {
            self.sidebar.animation = None;
        }
        let openness = self.sidebar.openness(self.collapsed, now);
        if self.sidebar.animation.is_some() {
            window.request_animation_frame();
        }

        // Keep the inner geometry settled while the outer element clips to its animated width.
        let rail = div()
            .flex_shrink_0()
            .h_full()
            .w(width * openness)
            .overflow_hidden();
        if self.collapsed && self.sidebar.animation.is_none() {
            return rail;
        }

        let brand = div()
            .flex()
            .items_center()
            .gap(px(3.))
            .pt(px(2.))
            .pb(px(16.))
            .child(
                div()
                    .size(px(22.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.))
                    .bg(rgb(0xe3efff))
                    .text_color(rgb(0x007aff))
                    .child(icon(BRAND_ICON, 20.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(13.))
                    .line_height(px(15.6))
                    .font_weight(FontWeight(650.))
                    .text_color(rgb(0x1d1d1f))
                    .child("MiniTrans"),
            )
            .child(self.sidebar_button("collapse-sidebar", false, cx));

        rail.child(
            div()
                .w(width)
                .h_full()
                .flex()
                .flex_col()
                .px(padding)
                .py(px(16.))
                .bg(rgb(0xf0f0f2))
                .border_r_1()
                .border_color(hsla(0., 0., 0., 0.06))
                .opacity(openness)
                .when(cfg!(target_os = "windows"), |this| {
                    this.font_family("Microsoft YaHei UI")
                })
                .child(brand)
                .child(self.sidebar_navigation(window, cx)),
        )
    }

    fn sidebar_navigation(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused_page = self
            .sidebar
            .page_focus
            .iter()
            .position(|focus| focus.is_focused(window));
        let tab_stop = focused_page.unwrap_or(self.page);
        let interactive = !self.collapsed;
        div()
            .id("settings-sidebar-navigation")
            .flex()
            .flex_col()
            .gap(px(4.))
            .when(interactive, |this| {
                this.role(Role::TabList).aria_label("设置分类")
            })
            .children(
                PAGES
                    .iter()
                    .zip(PAGE_ICONS)
                    .enumerate()
                    .map(|(index, (&label, source))| {
                        let selected = self.page == index;
                        div()
                            .id(("sidebar-page", index))
                            .w_full()
                            .h(px(44.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .px(px(10.))
                            .gap(px(9.))
                            .rounded(px(9.))
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .whitespace_nowrap()
                            .text_color(rgb(if selected { 0x007aff } else { 0x5d5d62 }))
                            .when(selected, |row| {
                                row.bg(rgb(0xffffff))
                                    .font_weight(FontWeight(600.))
                                    .shadow(vec![selection_shadow()])
                            })
                            .when(interactive, |row| {
                                let focus = &self.sidebar.page_focus[index];
                                row.role(Role::Tab)
                                    .aria_label(label)
                                    .aria_selected(selected)
                                    .track_focus(focus)
                                    .tab_index(0)
                                    .tab_stop(index == tab_stop)
                                    .cursor_pointer()
                                    .focus_visible(move |style| {
                                        let mut shadows = Vec::new();
                                        if selected {
                                            shadows.push(selection_shadow());
                                        }
                                        shadows.push(focus_shadow());
                                        style.shadow(shadows)
                                    })
                                    .when(!selected, |row| {
                                        row.hover(|style| {
                                            style
                                                .bg(hsla(0., 0., 0., 0.045))
                                                .text_color(rgb(0x1d1d1f))
                                        })
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.navigate_to(index, window, cx);
                                    }))
                                    .on_key_down(cx.listener(
                                        move |this, event: &gpui::KeyDownEvent, window, cx| {
                                            if event.keystroke.modifiers.modified()
                                                || window.default_prevented()
                                            {
                                                return;
                                            }
                                            let last = PAGES.len() - 1;
                                            let target = match event.keystroke.key.as_str() {
                                                "up" => index.saturating_sub(1),
                                                "down" => (index + 1).min(last),
                                                "home" => 0,
                                                "end" => last,
                                                _ => return,
                                            };
                                            window.prevent_default();
                                            cx.stop_propagation();
                                            this.sidebar.page_focus[target].focus(window, cx);
                                            cx.notify();
                                        },
                                    ))
                            })
                            .child(icon(source, 19.))
                            .child(label)
                    }),
            )
    }

    pub(super) fn sidebar_button(
        &self,
        id: impl Into<ElementId>,
        expand: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (label, source, size) = if expand {
            ("展开侧边栏", EXPAND_ICON, 30.)
        } else {
            ("收起侧边栏", COLLAPSE_ICON, 28.)
        };
        div()
            .id(id)
            .size(px(size))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .border_1()
            .border_color(hsla(0., 0., 0., 0.))
            .text_color(rgb(0x667085))
            .child(icon(source, 18.))
            .when(expand == self.collapsed, |button| {
                button
                    .role(Role::Button)
                    .aria_label(label)
                    .aria_expanded(!expand)
                    .track_focus(&self.sidebar.toggle_focus)
                    .tab_index(0)
                    .cursor_pointer()
                    .hover(|style| {
                        style
                            .bg(rgb(0xeef5ff))
                            .text_color(rgb(0x007aff))
                            .border_color(blue(0.12))
                    })
                    .focus_visible(|style| style.shadow(vec![focus_shadow()]))
                    .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.collapsed != expand {
                            return;
                        }
                        let now = Instant::now();
                        let from = this.sidebar.openness(this.collapsed, now);
                        this.collapsed = !expand;
                        this.sidebar.animation =
                            (!cx.reduce_motion() && this.motion_level != 0).then_some((now, from));
                        // A failed write leaves the current window usable.
                        let _ = settings_store::save_sidebar_collapsed(this.collapsed);
                        cx.notify();
                    }))
            })
    }
}

fn icon(source: &[u8], size: f32) -> Icon {
    Icon::default().data(source).size(px(size))
}

fn blue(opacity: f32) -> gpui::Hsla {
    gpui::Hsla::from(rgb(0x007aff)).opacity(opacity)
}

fn selection_shadow() -> BoxShadow {
    BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.11)).blur_radius(px(3.))
}

fn focus_shadow() -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), blue(0.55)).spread_radius(px(2.))
}
