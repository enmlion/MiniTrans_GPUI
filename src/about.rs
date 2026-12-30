use std::{
    collections::HashSet,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use gpui::{Div, Image, ImageFormat, div, img, prelude::*, px, rgb};
use gpui_component::{Disableable, Icon, StyledExt};
use gpui_kit_assets::IconName;

use crate::{
    MiniTrans, feedback_button, tray,
    update_check::{self, NoteLine, ReleaseNote, UpdateState},
    update_install,
};

const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
static APP_ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Ico,
        include_bytes!("../assets/minitrans.ico").to_vec(),
    ))
});

pub(super) fn app_icon(size: f32) -> gpui::Img {
    img(Arc::clone(&APP_ICON)).size(px(size))
}

pub(super) enum InstallState {
    Idle,
    Downloading(String),
    Launching,
    Failed(&'static str),
}

impl InstallState {
    fn busy(&self) -> bool {
        matches!(self, Self::Downloading(_) | Self::Launching)
    }
}

enum HistoryStatus {
    Idle,
    Loading,
    Ready,
    Failed,
}

pub(super) struct ReleaseHistory {
    status: HistoryStatus,
    notes: Vec<ReleaseNote>,
    expanded: HashSet<String>,
}

impl Default for ReleaseHistory {
    fn default() -> Self {
        Self {
            status: HistoryStatus::Idle,
            notes: Vec::new(),
            expanded: HashSet::from([VERSION.to_owned()]),
        }
    }
}

fn note_line(line: &NoteLine) -> Div {
    let row = div().min_w_0().flex_shrink_0().whitespace_normal();
    match line {
        NoteLine::Heading(text) => row
            .pt_1()
            .font_semibold()
            .text_color(rgb(0x1d1d1f))
            .child(text.clone()),
        NoteLine::Paragraph(text) => row.child(text.clone()),
        NoteLine::Bullet { text, nested } => row
            .flex()
            .gap_2()
            .when(*nested, |row| row.pl_4())
            .child(if *nested { "◦" } else { "•" })
            .child(div().flex_1().min_w_0().child(text.clone())),
    }
}

impl MiniTrans {
    pub(super) fn ensure_release_history(&mut self, cx: &mut Context<Self>) {
        if matches!(self.release_history.status, HistoryStatus::Idle) {
            self.load_release_history(false, cx);
        }
    }

    fn load_release_history(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        self.release_history.status = HistoryStatus::Loading;
        let task = cx
            .background_executor()
            .spawn(async move { update_check::release_history(force_refresh) });
        cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                let history = &mut this.release_history;
                history.status = if result.refresh_failed {
                    HistoryStatus::Failed
                } else {
                    HistoryStatus::Ready
                };
                if !result.refresh_failed || history.notes.is_empty() {
                    history.notes = result.notes;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_check_disabled(&self) -> bool {
        matches!(
            self.update_state,
            UpdateState::Checking | UpdateState::Unconfigured
        ) || matches!(self.release_history.status, HistoryStatus::Loading)
            || self.install_state.busy()
    }

    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_check_disabled() {
            return;
        }
        self.update_state = UpdateState::Checking;
        self.install_state = InstallState::Idle;
        self.load_release_history(true, cx);
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async { update_check::check() });
        cx.spawn(async move |entity, cx| {
            let state = task.await;
            let _ = entity.update(cx, |this, cx| {
                this.update_state = state;
                cx.notify();
            });
        })
        .detach();
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        if self.install_state.busy() || tray::is_quitting() {
            return;
        }
        let UpdateState::Available {
            installer: Some(asset),
            ..
        } = &self.update_state
        else {
            return;
        };
        let asset = asset.clone();
        self.install_state = InstallState::Downloading("正在下载安装包…".into());
        cx.notify();

        let (progress, mut updates) = tokio::sync::mpsc::channel(1);
        let executor = cx.background_executor().clone();
        let download = executor.spawn(async move {
            let mut last = Instant::now();
            update_check::download_installer(&asset, |bytes, total| {
                if last.elapsed() >= Duration::from_millis(150) {
                    let _ = progress.try_send((bytes, total));
                    last = Instant::now();
                }
            })
        });
        cx.spawn(async move |entity, cx| {
            while let Some((bytes, total)) = updates.recv().await {
                let message = match total.filter(|size| *size > 0) {
                    Some(size) => format!("正在下载安装包… {}%", bytes.saturating_mul(100) / size),
                    None => format!("正在下载安装包… {:.1} MiB", bytes as f64 / 1_048_576.),
                };
                if entity
                    .update(cx, |this, cx| {
                        this.install_state = InstallState::Downloading(message);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = match download.await {
                Ok(installer) => {
                    if tray::is_quitting()
                        || entity
                            .update(cx, |this, cx| {
                                this.install_state = InstallState::Launching;
                                cx.notify();
                            })
                            .is_err()
                    {
                        return;
                    }
                    executor
                        .spawn(async move {
                            if tray::is_quitting() {
                                return Ok(());
                            }
                            update_install::launch(installer)
                        })
                        .await
                }
                Err(message) => Err(message),
            };
            if let Err(message) = result {
                let _ = entity.update(cx, |this, cx| {
                    this.install_state = InstallState::Failed(message);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn update_actions(&self, url: String, can_install: bool, cx: &Context<Self>) -> Div {
        let primary = |id| {
            feedback_button(id)
                .rounded_md()
                .bg(rgb(0x007aff))
                .text_color(rgb(0xffffff))
                .hover(|style| style.bg(rgb(0x006ee6)).text_color(rgb(0xffffff)))
        };
        let manual = if can_install {
            feedback_button("about-download")
                .outline()
                .rounded_md()
                .text_color(rgb(0x007aff))
        } else {
            primary("about-download")
        };
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .when(can_install, |row| {
                row.child(
                    primary("about-install")
                        .label(match self.install_state {
                            InstallState::Idle => "立即更新",
                            InstallState::Downloading(_) => "下载中…",
                            InstallState::Launching => "正在启动安装…",
                            InstallState::Failed(_) => "重试更新",
                        })
                        .disabled(self.install_state.busy())
                        .on_click(cx.listener(|this, _, _, cx| this.install_update(cx))),
                )
            })
            .child(
                manual
                    .label("前往下载")
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            )
    }

    fn update_status(&self, cx: &Context<Self>) -> Option<Div> {
        let status = div().text_sm().text_color(rgb(0x6e6e73));
        Some(match &self.update_state {
            UpdateState::Idle | UpdateState::Checking => return None,
            UpdateState::Current => status.child(format!("当前已是最新版本 {VERSION}")),
            UpdateState::Failed => status.child("暂时无法检查更新，请稍后重试。"),
            UpdateState::Unconfigured => status.child("尚未配置更新地址。"),
            UpdateState::Available {
                version,
                summary,
                url,
                installer,
            } => status
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .font_semibold()
                                .text_color(rgb(0x1d1d1f))
                                .child(format!("发现新版本 v{version}")),
                        )
                        .child(self.update_actions(url.clone(), installer.is_some(), cx)),
                )
                .map(|row| match &self.install_state {
                    InstallState::Downloading(message) => row.child(message.clone()),
                    InstallState::Failed(message) => row.child(*message),
                    _ => row,
                })
                .when(!summary.is_empty(), |row| row.child(summary.clone())),
        })
    }

    fn release_row(&self, note: &ReleaseNote, cx: &Context<Self>) -> Div {
        let version = note.version.clone();
        let expanded = self.release_history.expanded.contains(&version);
        let header = div()
            .id(gpui::ElementId::from(format!("release-{version}")))
            .flex()
            .items_center()
            .gap_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0xf5f5f7)))
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(16.))
                .text_color(rgb(0x6e6e73)),
            )
            .child(div().min_w_0().font_medium().child(version.clone()))
            .when(version == VERSION, |row| {
                row.child(div().text_xs().text_color(rgb(0x007aff)).child("当前版本"))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let versions = &mut this.release_history.expanded;
                if !versions.remove(&version) {
                    versions.insert(version.clone());
                }
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .min_w_0()
            .gap_1()
            .child(header)
            .when(expanded, |row| {
                row.child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap_1()
                        .pl_6()
                        .text_sm()
                        .text_color(rgb(0x515154))
                        .when(note.lines.is_empty(), |body| {
                            body.child("该版本暂无发布说明。")
                        })
                        .children(note.lines.iter().map(note_line)),
                )
            })
    }

    fn render_release_history(&self, cx: &Context<Self>) -> Div {
        let mut history = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_2()
            .child(div().font_semibold().child("更新内容"));
        let status = div().text_sm().text_color(rgb(0x6e6e73));
        history = match self.release_history.status {
            HistoryStatus::Loading => history.child(status.child("正在加载发布说明…")),
            HistoryStatus::Failed => history.child(status.child(
                if matches!(self.update_state, UpdateState::Unconfigured) {
                    "暂时无法刷新发布说明。"
                } else if !self.release_history.notes.is_empty() {
                    "刷新失败，正在显示本地缓存。请点击「检查更新」重试。"
                } else {
                    "暂时无法刷新发布说明，请点击「检查更新」重试。"
                },
            )),
            HistoryStatus::Ready if self.release_history.notes.is_empty() => {
                history.child(status.child("暂无正式发布的版本。"))
            }
            HistoryStatus::Idle | HistoryStatus::Ready => history,
        };
        for note in &self.release_history.notes {
            history = history
                .child(Self::settings_separator())
                .child(self.release_row(note, cx));
        }
        history.when_some(update_check::releases_url(), |history, url| {
            history.child(
                div().flex().pt_1().child(
                    div()
                        .id("about-all-releases")
                        .text_xs()
                        .text_color(rgb(0x9ca3af))
                        .cursor_pointer()
                        .hover(|style| style.text_color(rgb(0x007aff)))
                        .child("在 GitHub 上查看全部历史版本 ↗")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                ),
            )
        })
    }

    pub(super) fn render_about(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let checking = matches!(self.update_state, UpdateState::Checking);
        let version = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(app_icon(56.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xl().font_semibold().child("MiniTrans"))
                            .child(div().text_sm().text_color(rgb(0x6e6e73)).child(VERSION)),
                    ),
            )
            .child(
                feedback_button("about-check")
                    .outline()
                    .rounded_md()
                    .text_color(rgb(0x007aff))
                    .label(if checking {
                        "正在检查…"
                    } else {
                        "检查更新"
                    })
                    .disabled(self.update_check_disabled())
                    .on_click(cx.listener(|this, _, _, cx| this.check_for_updates(cx))),
            );
        let overview = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(version)
            .when_some(self.update_status(cx), |card, status| {
                card.child(Self::settings_separator()).child(status)
            });

        div()
            .flex()
            .flex_col()
            .gap_3()
            .text_color(rgb(0x1d1d1f))
            .child(Self::setting_card("", "", overview))
            .child(Self::setting_card("", "", self.render_release_history(cx)))
    }
}
