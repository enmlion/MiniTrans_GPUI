use super::{
    Button, ButtonVariants, ChoiceState, Context, Disableable, IntoElement, MiniTrans, Progress,
    SearchableVec, Select, SelectState, Window, div, px,
};
use crate::{cache_generation as generation, cache_storage as storage, explanation_cache as cache};
use gpui::{Animation, AnimationExt, AnyElement, PathPromptOptions, prelude::*};
use gpui_component::{IndexPath, StyledExt, WindowExt, button::ButtonVariant};
use std::{cell::Cell, path::PathBuf, sync::Arc, time::Duration};

pub struct CachePage {
    preset: gpui::Entity<ChoiceState>,
    concurrency: gpui::Entity<ChoiceState>,
    paths: Option<storage::CachePaths>,
    stats: Option<cache::AiCacheStats>,
    custom: bool,
    pub entered: bool,
    busy: bool,
    refreshing: bool,
    relocating: bool,
    notice: String,
    preview: Option<generation::CacheWordPreview>,
    generation: generation::CacheGenerationManager,
    generation_refresh_pending: bool,
    progress_motion: ProgressMotion,
}

#[derive(Default)]
struct ProgressMotion {
    last: Cell<Option<(u32, f32, u64)>>,
}

impl ProgressMotion {
    fn transition(&self, task_id: u32, target: f32) -> (f32, f32, u64, bool) {
        match self.last.get() {
            Some((previous_task, previous_value, sequence)) if previous_task == task_id => {
                if (previous_value - target).abs() < f32::EPSILON {
                    return (target, target, sequence, false);
                }
                let sequence = sequence + 1;
                self.last.set(Some((task_id, target, sequence)));
                (previous_value, target, sequence, true)
            }
            Some((_, _, sequence)) => {
                let sequence = sequence + 1;
                self.last.set(Some((task_id, target, sequence)));
                (0., target, sequence, target > 0.)
            }
            None => {
                self.last.set(Some((task_id, target, 0)));
                (0., target, 0, target > 0.)
            }
        }
    }
}

impl CachePage {
    pub fn relocating(&self) -> bool {
        self.relocating
    }

    pub fn new(window: &mut Window, cx: &mut Context<MiniTrans>) -> Self {
        Self {
            preset: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(vec!["日常常用单词", "高考单词", "四级", "六级"]),
                    Some(IndexPath::new(1)),
                    window,
                    cx,
                )
            }),
            concurrency: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(vec!["1", "2", "3", "4", "5"]),
                    Some(IndexPath::new(2)),
                    window,
                    cx,
                )
            }),
            paths: None,
            stats: None,
            custom: false,
            entered: false,
            busy: false,
            refreshing: false,
            relocating: false,
            notice: String::new(),
            preview: None,
            generation: generation::CacheGenerationManager::default(),
            generation_refresh_pending: false,
            progress_motion: ProgressMotion::default(),
        }
    }
}

enum Operation {
    Refresh,
    GenerationFinished,
    Directory,
    DefaultDirectory,
    OpenDirectory,
    Export,
    Import,
    Clear,
    TextList,
    Preset(&'static str),
}

struct Update {
    paths: storage::CachePaths,
    stats: Result<cache::AiCacheStats, String>,
    custom: bool,
    notice: String,
    preview: Option<generation::CacheWordPreview>,
    relocated: bool,
}

impl Operation {
    fn perform(
        self,
        path: Option<PathBuf>,
        profile: Option<(String, String, String)>,
        existing_preview: Option<generation::CacheWordPreview>,
    ) -> Result<Update, String> {
        let mut preview = None;
        let relocated = matches!(self, Self::Directory | Self::DefaultDirectory);
        let notice = match self {
            Self::Refresh | Self::GenerationFinished => String::new(),
            Self::Directory | Self::DefaultDirectory => {
                storage::set_cache_directory(path.as_deref())?;
                "已切换并迁移缓存。".into()
            }
            Self::OpenDirectory => {
                let paths = storage::paths()?;
                storage::validate_cache_root(&paths.root)?;
                std::process::Command::new("explorer.exe")
                    .arg(paths.root)
                    .spawn()
                    .map_err(|error| format!("无法打开缓存目录：{error}"))?;
                String::new()
            }
            Self::Export => format!(
                "已导出 {} 条 AI 缓存。",
                cache::export_word_cache(path.as_deref().ok_or("未选择导出文件。")?)?
            ),
            Self::Import => {
                let result = cache::import_word_cache_with_profile(
                    path.as_deref().ok_or("未选择缓存文件。")?,
                    profile.as_ref().map(|(mode, direction, target)| {
                        (mode.as_str(), direction.as_str(), target.as_str())
                    }),
                )?;
                format!(
                    "导入完成，新增 {} 条、更新 {} 条、跳过 {} 条。",
                    result.inserted, result.updated, result.skipped
                )
            }
            Self::Clear => {
                cache::clear_ai_cache()?;
                "AI 缓存已清空。".into()
            }
            Self::TextList | Self::Preset(_) => {
                let (mode, direction, target_language) =
                    profile.as_ref().ok_or("未选择 AI 服务。")?;
                let profile = generation::CacheProfile::load(
                    mode,
                    direction.clone(),
                    target_language.clone(),
                )?;
                let loaded = match self {
                    Self::Preset(preset) => generation::preview_ecdict_word_list(preset, &profile)?,
                    _ => generation::preview_word_list(
                        path.as_deref().ok_or("未选择词表。")?,
                        &profile,
                    )?,
                };
                let notice = if loaded.words.is_empty() {
                    if matches!(self, Self::Preset(_)) {
                        "本地 ECDICT 中没有识别到该预设的有效词条。"
                    } else {
                        "词表中没有识别到有效词条。"
                    }
                } else {
                    ""
                };
                preview = Some(loaded);
                notice.into()
            }
        };
        if let (Some(existing), Some((mode, direction, target_language))) =
            (existing_preview, profile)
            && let Ok(profile) = generation::CacheProfile::load(&mode, direction, target_language)
            && let Ok(refreshed) =
                generation::preview_cache_words(existing.words, existing.duplicates, &profile)
        {
            preview = Some(refreshed);
        }
        Ok(Update {
            paths: storage::paths()?,
            stats: cache::ai_cache_stats(),
            custom: storage::has_custom_root(),
            notice,
            preview,
            relocated,
        })
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024. * 1024.))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}

fn heading(title: &'static str, badge: Option<String>, blue: bool) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(div().font_semibold().child(title))
        .children(badge.map(|badge| {
            div()
                .px_2()
                .py_0p5()
                .rounded_full()
                .text_xs()
                .bg(gpui::rgb(if blue { 0xeaf2ff } else { 0xeff3f7 }))
                .text_color(gpui::rgb(if blue { 0x2563eb } else { 0x475569 }))
                .child(badge)
        }))
}

fn description(text: &'static str) -> impl IntoElement {
    div().text_sm().text_color(gpui::rgb(0x64748b)).child(text)
}

fn row() -> gpui::Div {
    div().flex().flex_wrap().items_center().gap_2()
}

fn action(id: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .secondary()
        .label(label)
        .bg(gpui::rgb(0xf0f2f7))
        .text_color(gpui::rgb(0x007aff))
}

fn ai_cache_action(id: &'static str, label: &'static str, busy: bool) -> Button {
    Button::new(id)
        .outline()
        .label(label)
        .disabled(busy)
        .when(!busy, |button| {
            button
                .bg(gpui::rgb(0xffffff))
                .border_color(gpui::rgb(0xd1d1d6))
                .text_color(gpui::rgb(0x1d1d1f))
                .hover(|style| style.bg(gpui::rgb(0xf5f5f7)))
                .active(|style| style.bg(gpui::rgb(0xe9e9ee)))
        })
}

fn danger(id: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .outline()
        .label(label)
        .border_color(gpui::rgb(0xf4b6b4))
        .text_color(gpui::rgb(0xb91c1c))
}

impl MiniTrans {
    fn cache_profile_selection(&self, cx: &Context<Self>) -> (String, String, String) {
        (
            self.api_mode_id(cx).to_string(),
            self.dictionary_cache_direction(cx),
            self.saved_reading.target_language.clone(),
        )
    }

    fn cache_operation(&mut self, operation: Operation, cx: &mut Context<Self>) {
        if self.cache_page.busy {
            return;
        }
        if matches!(
            operation,
            Operation::Directory | Operation::DefaultDirectory | Operation::Clear
        ) && (self.cache_page.generation.active() || self.dictionary_job.is_some())
        {
            return;
        }

        let refreshing = matches!(operation, Operation::Refresh);
        let picker = match operation {
            Operation::Directory | Operation::Import | Operation::TextList => {
                let folders = matches!(operation, Operation::Directory);
                Some(
                    cx.prompt_for_paths(PathPromptOptions {
                        files: !folders,
                        directories: folders,
                        multiple: false,
                        prompt: Some(
                            match operation {
                                Operation::Directory => "选择缓存目录",
                                Operation::Import => "选择缓存 JSON",
                                _ => "选择 .txt 词表",
                            }
                            .into(),
                        ),
                    }),
                )
            }
            _ => None,
        };
        let save = matches!(operation, Operation::Export).then(|| {
            let initial = self
                .cache_page
                .paths
                .as_ref()
                .map(|paths| paths.root.clone())
                .unwrap_or_else(std::env::temp_dir);
            cx.prompt_for_new_path(&initial, Some("minitrans-word-cache.json"))
        });
        let loading_list = matches!(operation, Operation::TextList | Operation::Preset(_));
        let generation_finished = matches!(operation, Operation::GenerationFinished);
        let existing_preview = if matches!(
            operation,
            Operation::Refresh
                | Operation::GenerationFinished
                | Operation::Import
                | Operation::Clear
        ) {
            self.cache_page.preview.clone()
        } else {
            None
        };
        let profile =
            (loading_list || existing_preview.is_some() || matches!(operation, Operation::Import))
                .then(|| self.cache_profile_selection(cx));
        let executor = cx.background_executor().clone();
        self.cache_page.busy = true;
        self.cache_page.refreshing = refreshing;
        self.cache_page.relocating = matches!(
            operation,
            Operation::Directory | Operation::DefaultDirectory
        );
        cx.notify();
        cx.spawn(async move |entity, cx| {
            let result = async {
                let path = if let Some(picker) = picker {
                    let selected = picker
                        .await
                        .map_err(|_| "文件选择器已关闭。".to_string())?
                        .map_err(|error| error.to_string())?;
                    let Some(path) = selected.and_then(|mut paths| paths.pop()) else {
                        return Ok(None);
                    };
                    Some(path)
                } else if let Some(save) = save {
                    let path = save
                        .await
                        .map_err(|_| "文件选择器已关闭。".to_string())?
                        .map_err(|error| error.to_string())?;
                    let Some(mut path) = path else {
                        return Ok(None);
                    };
                    if path.extension().is_none() {
                        path.set_extension("json");
                    }
                    Some(path)
                } else {
                    None
                };
                executor
                    .spawn(
                        async move { operation.perform(path, profile, existing_preview).map(Some) },
                    )
                    .await
            }
            .await;
            let _ = entity.update(cx, |this, cx| {
                let page = &mut this.cache_page;
                page.busy = false;
                page.refreshing = false;
                page.relocating = false;
                match result {
                    Ok(Some(update)) => {
                        page.paths = Some(update.paths);
                        page.custom = update.custom;
                        if !generation_finished {
                            page.notice = update.notice;
                        }
                        match update.stats {
                            Ok(stats) => {
                                this.dictionary_cache_available = true;
                                page.stats = Some(stats);
                            }
                            Err(error) => {
                                this.dictionary_cache_available = false;
                                page.stats = None;
                                page.notice = error;
                            }
                        }
                        if update.preview.is_some() || update.relocated {
                            page.preview = update.preview;
                        }
                        if loading_list {
                            page.generation.clear_finished();
                        }
                        if update.relocated {
                            this.dictionary = crate::dictionary::open_default().ok();
                            this.dictionary_path = this
                                .dictionary
                                .as_ref()
                                .map(|database| database.path().display().to_string())
                                .unwrap_or_else(|| {
                                    crate::dictionary::default_database_path()
                                        .display()
                                        .to_string()
                                });
                        }
                    }
                    Ok(None) => {}
                    Err(error) => page.notice = error,
                }
                if std::mem::take(&mut page.generation_refresh_pending) {
                    this.cache_operation(Operation::GenerationFinished, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_cache_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stats) = self
            .cache_page
            .stats
            .as_ref()
            .filter(|stats| stats.entries > 0)
        else {
            return;
        };
        let description = format!(
            "将删除本机保存的 {} 条 AI 缓存（约 {}），包含词典讲解、划词翻译与句子工具缓存。此操作无法撤销，建议先导出 JSON 备份。",
            stats.entries,
            format_bytes(stats.estimated_bytes),
        );
        let entrance = if self.motion_level == 0 {
            gpui_component::dialog::DialogEntrance::None
        } else {
            gpui_component::dialog::DialogEntrance::FadeScale
        };
        let entity = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            alert
                .confirm()
                .entrance(entrance)
                .centered()
                .title("确认清空 AI 缓存？")
                .description(description.clone())
                .cancel_text("取消")
                .ok_text("确认清空")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let _ =
                        entity.update(cx, |this, cx| this.cache_operation(Operation::Clear, cx));
                    true
                })
        });
    }

    fn start_cache_generation(&mut self, retry: bool, cx: &mut Context<Self>) {
        let page = &self.cache_page;
        if page.busy || page.generation.active() {
            return;
        }
        let words = if retry {
            page.generation.retry_words().map(Arc::new)
        } else {
            page.preview.as_ref().map(|preview| preview.words.clone())
        };
        let Some(words) = words else {
            return;
        };
        let concurrency = page
            .concurrency
            .read(cx)
            .selected_value()
            .and_then(|value| value.parse::<u8>().ok())
            .unwrap_or(3);
        let (mode, direction, target_language) = self.cache_profile_selection(cx);
        let result =
            generation::CacheProfile::load(&mode, direction, target_language).and_then(|profile| {
                self.cache_page
                    .generation
                    .start(profile, words.as_slice(), concurrency)
            });
        let task_id = match result {
            Ok(task_id) => task_id,
            Err(error) => {
                self.cache_page.notice = error;
                cx.notify();
                return;
            }
        };
        self.cache_page.notice = "批量缓存生成已开始。".into();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |entity, cx| {
            let mut previous = None;
            loop {
                executor.timer(Duration::from_millis(150)).await;
                let active = entity.update(cx, |this, cx| {
                    let generation = &this.cache_page.generation;
                    let active = generation.active();
                    let Some(progress) = generation
                        .progress()
                        .filter(|progress| progress.task_id == task_id)
                    else {
                        return false;
                    };
                    if !active {
                        if progress.state == "completed" {
                            this.cache_page.notice = "批量缓存生成已完成。".into();
                        }
                        if this.cache_page.busy {
                            this.cache_page.generation_refresh_pending = true;
                        } else {
                            this.cache_operation(Operation::GenerationFinished, cx);
                        }
                        cx.notify();
                    } else if previous.as_ref() != Some(&progress) {
                        previous = Some(progress);
                        if this.page == 5 {
                            cx.notify();
                        }
                    }
                    active
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_cache_settings(
        &mut self,
        motion_level: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.cache_page.entered {
            self.cache_page.entered = true;
            self.cache_operation(Operation::Refresh, cx);
        }
        let page = &self.cache_page;
        let active = page.generation.active();
        let busy = page.busy;
        let relocation_busy = busy || active || self.dictionary_job.is_some();
        let mode = page.paths.as_ref().map(|paths| {
            match paths.source {
                storage::CacheLocationSource::Custom => "自定义目录",
                storage::CacheLocationSource::Portable => "安装目录（便携）",
                storage::CacheLocationSource::SystemFallback => "系统目录",
            }
            .into()
        });
        let path = page
            .paths
            .as_ref()
            .map(|paths| paths.root.display().to_string())
            .unwrap_or_else(|| {
                if busy {
                    "正在读取实际缓存路径…"
                } else {
                    "缓存路径不可用"
                }
                .into()
            });
        let stats = page
            .stats
            .as_ref()
            .map(|stats| {
                format!(
                    "{} 条 / {}",
                    stats.entries,
                    format_bytes(stats.estimated_bytes)
                )
            })
            .unwrap_or_else(|| {
                if busy {
                    "统计读取中…"
                } else {
                    "统计不可用"
                }
                .into()
            });
        let storage_card = Self::setting_card(
            "",
            "",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(heading("存储位置", mode, false))
                .child(
                    div()
                        .rounded_lg()
                        .border_1()
                        .border_color(gpui::rgb(0xe2e8f0))
                        .bg(gpui::rgb(0xf8fafc))
                        .px_3()
                        .py_2()
                        .text_sm()
                        .font_family("Consolas")
                        .text_color(gpui::rgb(0x334155))
                        .child(path),
                )
                .child(description(
                    "词典与 AI 缓存保存在 dictionary 子目录，TTS 音频保存在 tts 子目录。",
                ))
                .child(
                    row()
                        .child(
                            action("cache-directory", "更改目录")
                                .disabled(relocation_busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cache_operation(Operation::Directory, cx)
                                })),
                        )
                        .child(
                            action("cache-default", "恢复默认")
                                .disabled(relocation_busy || !page.custom)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cache_operation(Operation::DefaultDirectory, cx)
                                })),
                        )
                        .child(
                            Button::new("cache-open")
                                .outline()
                                .label("打开目录")
                                .disabled(busy || page.paths.is_none())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cache_operation(Operation::OpenDirectory, cx)
                                })),
                        ),
                ),
        );
        let ai_card = Self::setting_card("", "", div().flex().flex_col().gap_2()
            .child(heading("AI 缓存", Some(stats), true))
            .child(description("包含词典讲解、划词翻译与句子工具缓存。导出文件仅含缓存表记录，不包含 API Key、请求地址或本机设置。"))
            .child(row().justify_between()
                .child(row()
                    .child(ai_cache_action("cache-export", "导出 JSON", busy)
                        .on_click(cx.listener(|this, _, _, cx| this.cache_operation(Operation::Export, cx))))
                    .child(ai_cache_action("cache-import", "导入并合并", busy)
                        .on_click(cx.listener(|this, _, _, cx| this.cache_operation(Operation::Import, cx))))
                    .child(ai_cache_action("cache-refresh", "刷新统计", busy)
                        .child(if page.refreshing && motion_level != 0 {
                            gpui_component::Icon::new(gpui_kit_assets::IconName::RefreshCw)
                                .with_animation(
                                    "cache-refresh-spin",
                                    Animation::new(Duration::from_millis(720))
                                        .repeat()
                                        .with_max_fps(12.),
                                    |icon, progress| {
                                        icon.rotate(gpui::radians(
                                            progress * 2. * std::f32::consts::PI,
                                        ))
                                    },
                                )
                                .into_any_element()
                        } else {
                            gpui_component::Icon::new(gpui_kit_assets::IconName::RefreshCw)
                                .into_any_element()
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.cache_operation(Operation::Refresh, cx)))))
                .child(danger("cache-clear", "清空 AI 缓存")
                    .disabled(relocation_busy || page.stats.as_ref().is_none_or(|stats| stats.entries == 0))
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_cache_clear(window, cx))))));
        let list_busy = busy || active;
        let batch_card = Self::setting_card("", "", div().flex().flex_col().gap_2()
            .child(heading("批量预生成缓存", None, false))
            .child(description("选择 UTF-8、逗号或换行分隔的 .txt 词表，或从只读 ECDICT 载入内置词表（日常常用 / 高考 / 四级 / 六级）。使用当前 AI 服务按通用词典模式生成，并复用统一缓存 key。"))
            .child(row()
                .child(action("cache-text-list", "选择 .txt 词表").h(px(34.)).min_h(px(34.)).disabled(list_busy)
                    .on_click(cx.listener(|this, _, _, cx| this.cache_operation(Operation::TextList, cx))))
                .child(row()
                    .child(div().flex().items_center().gap_1()
                        .child(description("词表"))
                        .child(Select::new(&page.preset).w(px(132.)).h(px(34.)).disabled(list_busy)))
                    .child(action("cache-load-preset", "载入词表").h(px(34.)).min_h(px(34.)).disabled(list_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let preset = match this.cache_page.preset.read(cx).selected_value().copied() {
                                Some("日常常用单词") => "common",
                                Some("四级") => "cet4",
                                Some("六级") => "cet6",
                                _ => "gk",
                            };
                            this.cache_operation(Operation::Preset(preset), cx);
                        })))))
            .child(div().flex().items_center().gap_1()
                .child(description("并发"))
                .child(Select::new(&page.concurrency).w(px(68.)).h(px(34.)).disabled(active)))
            .children(page.preview.as_ref().map(|preview| div().flex().flex_col().gap_2().p_3()
                .rounded_lg().bg(gpui::rgb(0xf6f8fb)).text_sm()
                .child(div().font_semibold().child(format!("已识别 {} 个词", preview.words.len())))
                .child(format!("跳过 {} 个重复项，其中 {} 个已命中缓存，待生成 {} 个", preview.duplicates, preview.cached, preview.pending))
                .child(format!("预览：{}", if preview.words.is_empty() { "无".into() } else {
                    preview.words.iter().take(10).map(String::as_str).collect::<Vec<_>>().join("、")
                }))
                .child(row().child(Button::new("cache-start").primary().label("开始生成")
                    .disabled(list_busy || preview.pending == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.start_cache_generation(false, cx))))
                    .child(Button::new("cache-clear-preview").outline().label("清空").disabled(list_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cache_page.preview = None;
                            this.cache_page.notice.clear();
                            this.cache_page.generation.clear_finished();
                            cx.notify();
                        })))) ))
            .children(page.generation.progress().map(|progress| {
                self.render_cache_progress(progress, motion_level, cx)
            })));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(storage_card)
            .child(ai_card)
            .child(batch_card)
            .when(!page.notice.is_empty(), |this| {
                this.child(div().text_sm().child(page.notice.clone()))
            })
            .into_any_element()
    }

    fn render_cache_progress(
        &self,
        progress: generation::CacheGenerationProgress,
        motion_level: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let state = progress.state;
        let label = match state {
            "running" => "正在生成",
            "paused" => "已暂停",
            "stopping" => "正在停止",
            "stopped" => "已停止",
            "completed" => "任务完成",
            _ => "任务状态不可用",
        };
        let ratio = 100. * progress.completed as f32 / progress.total.max(1) as f32;
        let (from, to, sequence, animate) = self
            .cache_page
            .progress_motion
            .transition(progress.task_id, ratio);
        let progress_bar = if animate && motion_level != 0 {
            Progress::new(("cache-progress", progress.task_id as usize))
                .value(to)
                .with_animation(
                    format!("cache-progress-motion-{}-{sequence}", progress.task_id),
                    Animation::new(Duration::from_millis(160))
                        .with_easing(|progress| 1. - (1. - progress).powi(3)),
                    move |bar, progress| bar.value(from + (to - from) * progress),
                )
                .into_any_element()
        } else {
            Progress::new(("cache-progress", progress.task_id as usize))
                .value(to)
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(gpui::rgb(0xf6f8fb))
            .text_sm()
            .child(div().font_semibold().child(label))
            .child(format!(
                "{} 总数 / {} 已完成 / {} 跳过（已缓存） / {} 失败",
                progress.total, progress.completed, progress.skipped_cached, progress.failed_count
            ))
            .child(progress_bar)
            .child(format!(
                "当前：{}",
                if progress.current_words.is_empty() {
                    "—".into()
                } else {
                    progress.current_words.join("、")
                }
            ))
            .when(progress.failed_count != 0, |this| {
                this.child(format!(
                    "失败词条：{}{}",
                    progress.failed_preview.join("、"),
                    if progress.failed_count > progress.failed_preview.len() {
                        "…"
                    } else {
                        ""
                    }
                ))
            })
            .child(
                row()
                    .when(matches!(state, "running" | "paused"), |row| {
                        let paused = state == "paused";
                        row.child(
                            action("cache-pause-resume", if paused { "继续" } else { "暂停" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cache_page.generation.control(if paused {
                                        "resume"
                                    } else {
                                        "pause"
                                    });
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("cache-stop").outline().label("停止").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.cache_page.generation.control("stop");
                                    cx.notify();
                                }),
                            ),
                        )
                    })
                    .when(
                        progress.failed_count != 0 && matches!(state, "completed" | "stopped"),
                        |row| {
                            row.child(
                                action("cache-retry", "重试失败项")
                                    .disabled(self.cache_page.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_cache_generation(true, cx)
                                    })),
                            )
                        },
                    ),
            )
    }
}
