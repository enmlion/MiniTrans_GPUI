#[cfg(windows)]
mod windows {
    use std::{
        cell::{Cell, RefCell},
        collections::BTreeSet,
        ops::Range,
        rc::Rc,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    use gpui::{
        App, AppContext, AsyncApp, BorderStyle, Bounds, ClipboardItem, Context, Entity,
        FocusHandle, Global, HighlightStyle, InteractiveElement, KeyDownEvent, MouseButton,
        MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render,
        ScrollHandle, SharedString, StyledText, TextLayout, Window, WindowBackgroundAppearance,
        WindowBounds, WindowControlArea, WindowHandle, WindowKind, WindowOptions, canvas, div,
        point, prelude::*, px, quad, rgb, rgba, size,
    };
    use gpui_component::{
        Disableable, Icon, IndexPath, InteractiveElementExt, Root, Sizable,
        button::{Button, ButtonVariants},
        scroll::Scrollbar,
        select::{SearchableVec, Select, SelectEvent, SelectState},
    };
    use gpui_kit_assets::IconName;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use tokio::sync::mpsc;
    use windows_sys::Win32::{
        Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SetLastError, WPARAM},
        Graphics::{
            Dwm::{
                DWMNCRP_DISABLED, DWMNCRP_ENABLED, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
                DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
                DWMWCP_ROUND, DwmSetWindowAttribute,
            },
            Gdi::{
                GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
                MonitorFromPoint,
            },
        },
        UI::Input::KeyboardAndMouse::ReleaseCapture,
        UI::{
            HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowRect, HTCAPTION,
                HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, MA_NOACTIVATE, PostMessageW, SW_HIDE,
                SW_RESTORE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
                ShowWindow, WM_EXITSIZEMOVE, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEACTIVATE,
                WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_NCMBUTTONDOWN, WM_NCRBUTTONDOWN,
                WM_NCXBUTTONDOWN, WM_RBUTTONDOWN, WM_XBUTTONDOWN, WS_BORDER, WS_CAPTION,
                WS_EX_APPWINDOW, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE,
                WS_EX_STATICEDGE, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE, WS_POPUP, WS_THICKFRAME,
            },
        },
    };

    use crate::{
        MiniTrans, appearance_motion, lookup_counts, reading_typography,
        selection::{self, SelectionEvent},
        selection_translation::{self, TranslationResult},
        settings_store::AppearancePreferences,
        speech_wave,
    };

    const TOOLBAR_SHADOW_BLUR: f32 = 4.;
    const TOOLBAR_SHADOW_OFFSET: f32 = 2.;
    // GPUI paints the blur tail up to three blur radii beyond the shadow bounds.
    const TOOLBAR_SHADOW_INSET: f32 = TOOLBAR_SHADOW_BLUR * 3. + TOOLBAR_SHADOW_OFFSET + 1.;
    const TOOLBAR_WIDTH: f32 = 192. + 2. * TOOLBAR_SHADOW_INSET;
    const TOOLBAR_HEIGHT: f32 = 36. + 2. * TOOLBAR_SHADOW_INSET;
    const TRANSLATOR_WIDTH: f32 = 392.;
    const TRANSLATOR_RADIUS: f32 = 12.;
    const TRANSLATOR_CHROME: f32 = 163.;
    const TRANSLATOR_MIN_RESULT: f32 = 162.;
    const TRANSLATOR_MAX_HEIGHT: f32 = 560.;
    const BLUE: u32 = 0x007aff;
    const DIVIDER: u32 = 0xe9eaee;
    thread_local! {
        static OWN_WINDOW_EVENTS: RefCell<Option<mpsc::WeakUnboundedSender<SelectionEvent>>> =
            const { RefCell::new(None) };
    }

    // The labels and choices match LANGUAGE_OPTIONS in the legacy App.
    const LANGUAGES: [(&str, &str); 6] = [
        ("zh-CN", "中文（简体）"),
        ("en", "英语"),
        ("ja", "日语"),
        ("ko", "韩语"),
        ("fr", "法语"),
        ("de", "德语"),
    ];

    type LanguageSelect = SelectState<SearchableVec<&'static str>>;

    #[derive(Clone)]
    struct Selection {
        text: String,
        anchor: POINT,
    }

    impl Selection {
        fn into_trimmed(mut self) -> Option<Self> {
            let text = self.text.trim();
            if text.is_empty() {
                return None;
            }
            if text.len() != self.text.len() {
                self.text = text.to_owned();
            }
            Some(self)
        }
    }

    struct SelectionWindows {
        toolbar: WindowHandle<Toolbar>,
        translator: WindowHandle<Translator>,
    }

    impl Global for SelectionWindows {}

    pub(crate) fn install(
        main: WindowHandle<Root>,
        view: Entity<MiniTrans>,
        enabled: bool,
        cx: &mut App,
    ) -> Result<(), String> {
        let (send, mut events) = mpsc::unbounded_channel();
        let main_id = gpui::AnyWindowHandle::from(main).window_id();
        cx.on_window_closed(move |cx, closed| {
            if closed == main_id {
                selection::set_enabled(false);
                cx.quit();
            }
        })
        .detach();
        main.update(cx, |_, window, _| hwnd(window))
            .map_err(|err| err.to_string())??;

        cx.set_global(SelectionEnabled(enabled));
        selection::set_enabled(enabled);

        let translator_view = view.clone();
        let translator = cx.open_window(
            popup_options(
                TRANSLATOR_WIDTH,
                TRANSLATOR_CHROME + TRANSLATOR_MIN_RESULT,
                true,
                cx,
            ),
            move |window, cx| cx.new(|cx| Translator::new(translator_view, window, cx)),
        );
        cx.spawn(async move |cx: &mut AsyncApp| {
            let mut opened_translator = None;
            let mut opened_toolbar = None;
            let setup = async {
                let translator = translator.await.map_err(|err| err.to_string())?;
                opened_translator = Some(gpui::AnyWindowHandle::from(translator));
                let translator_hwnd = translator
                    .update(cx, |_, window, _| hwnd(window))
                    .map_err(|err| err.to_string())??;
                configure_window(translator_hwnd, false)?;
                let toolbar = cx.update(|cx| {
                    cx.open_window(
                        popup_options(TOOLBAR_WIDTH, TOOLBAR_HEIGHT, false, cx),
                        move |window, cx| {
                            cx.new(|cx| Toolbar::new(main, view, translator, window, cx))
                        },
                    )
                });
                let toolbar = toolbar.await.map_err(|err| err.to_string())?;
                opened_toolbar = Some(gpui::AnyWindowHandle::from(toolbar));
                let toolbar_hwnd = toolbar
                    .update(cx, |_, window, _| hwnd(window))
                    .map_err(|err| err.to_string())??;
                configure_window(toolbar_hwnd, true)?;
                let main_hwnd = main
                    .update(cx, |_, window, _| hwnd(window))
                    .map_err(|err| err.to_string())??;
                if unsafe { SetWindowSubclass(main_hwnd, Some(dismiss_on_click), 1, 0) } == 0 {
                    return Err("无法监听主窗口外部点击。".into());
                }
                if let Err(error) = selection::install(send.clone()) {
                    unsafe { RemoveWindowSubclass(main_hwnd, Some(dismiss_on_click), 1) };
                    return Err(error);
                }
                OWN_WINDOW_EVENTS.with(|events| *events.borrow_mut() = Some(send.downgrade()));
                drop(send);

                cx.update(|cx| {
                    cx.set_global(SelectionWindows {
                        toolbar,
                        translator,
                    });
                });
                Ok::<_, String>((toolbar, translator))
            }
            .await;
            let (toolbar, translator) = match setup {
                Ok(windows) => windows,
                Err(error) => {
                    for window in [opened_toolbar, opened_translator].into_iter().flatten() {
                        let _ = window.update(cx, |_, window, _| window.remove_window());
                    }
                    eprintln!("初始化划词功能失败：{error}");
                    return;
                }
            };

            while let Some(event) = events.recv().await {
                cx.update(|cx| match event {
                    SelectionEvent::Dismiss => {
                        let _ = toolbar.update(cx, |view, window, cx| view.hide(window, cx));
                    }
                    SelectionEvent::Escape => {
                        let _ = toolbar.update(cx, |view, window, cx| view.hide(window, cx));
                        let _ = translator.update(cx, |view, window, cx| {
                            if !view.pinned {
                                view.hide(window, cx);
                            }
                        });
                    }
                    SelectionEvent::Selected { text, x, y } => {
                        if cx.global::<SelectionEnabled>().0 {
                            let _ = toolbar.update(cx, |view, window, cx| {
                                view.show(
                                    Selection {
                                        text,
                                        anchor: POINT { x, y },
                                    },
                                    window,
                                    cx,
                                );
                            });
                        }
                    }
                });
            }
        })
        .detach();
        Ok(())
    }

    struct SelectionEnabled(bool);

    impl Global for SelectionEnabled {}

    pub(crate) fn set_enabled(enabled: bool, cx: &mut App) {
        cx.set_global(SelectionEnabled(enabled));
        selection::set_enabled(enabled);
        if !enabled {
            cx.defer(|cx| {
                if !cx.global::<SelectionEnabled>().0
                    && let Some(windows) = cx.try_global::<SelectionWindows>()
                {
                    let (toolbar, translator) = (windows.toolbar, windows.translator);
                    let _ = toolbar.update(cx, |view, window, cx| view.hide(window, cx));
                    let _ = translator.update(cx, |view, window, cx| view.hide(window, cx));
                }
            });
        }
    }

    fn popup_options(width: f32, height: f32, movable: bool, cx: &App) -> WindowOptions {
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(width), px(height)),
                cx,
            ))),
            titlebar: None,
            focus: false,
            show: false,
            kind: WindowKind::PopUp,
            is_movable: movable,
            is_resizable: false,
            is_minimizable: false,
            // The Windows DirectComposition swap chain composites GPUI's
            // transparent clear and antialiased edges with premultiplied alpha.
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        }
    }

    struct Toolbar {
        main: WindowHandle<Root>,
        main_view: Entity<MiniTrans>,
        translator: WindowHandle<Translator>,
        selected: Option<Selection>,
        visible: Rc<Cell<bool>>,
        copied: bool,
        copy_generation: u64,
    }

    impl Toolbar {
        fn new(
            main: WindowHandle<Root>,
            main_view: Entity<MiniTrans>,
            translator: WindowHandle<Translator>,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> Self {
            let view = cx.weak_entity();
            window.on_window_should_close(cx, move |window, cx| {
                let _ = view.update(cx, |view, cx| view.hide(window, cx));
                false
            });
            Self {
                main,
                main_view,
                translator,
                selected: None,
                visible: Rc::new(Cell::new(false)),
                copied: false,
                copy_generation: 0,
            }
        }

        fn show(&mut self, selected: Selection, window: &mut Window, cx: &mut Context<Self>) {
            let Some(selected) = selected.into_trimmed() else {
                return;
            };
            let anchor = selected.anchor;
            self.copy_generation = self.copy_generation.wrapping_add(1);
            self.copied = false;
            self.selected = Some(selected);
            self.visible.set(true);
            let visible = self.visible.clone();
            with_native_window(window, cx, move |hwnd| {
                if visible.get() {
                    place_near_selection(hwnd, anchor, TOOLBAR_WIDTH, TOOLBAR_HEIGHT, true, true);
                }
            });
            cx.notify();
        }

        fn hide(&mut self, window: &Window, cx: &mut Context<Self>) {
            self.copy_generation = self.copy_generation.wrapping_add(1);
            self.copied = false;
            self.selected = None;
            if self.visible.replace(false) {
                let visible = self.visible.clone();
                with_native_window(window, cx, move |hwnd| {
                    if !visible.get() {
                        unsafe { ShowWindow(hwnd, SW_HIDE) };
                    }
                });
                cx.notify();
            }
        }

        fn translate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            if let Some(selected) = self.selected.take() {
                self.hide(window, cx);
                let _ = self.translator.update(cx, |view, window, cx| {
                    view.show(selected, window, cx);
                });
            }
        }

        fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            if let Some(selected) = self.selected.take() {
                cx.write_to_clipboard(ClipboardItem::new_string(selected.text));
                self.copied = true;
                self.copy_generation = self.copy_generation.wrapping_add(1);
                let generation = self.copy_generation;
                let timer = cx
                    .background_executor()
                    .timer(std::time::Duration::from_millis(1300));
                cx.spawn_in(window, async move |entity, cx| {
                    timer.await;
                    let _ = entity.update_in(cx, |view, window, cx| {
                        if view.copy_generation == generation {
                            view.hide(window, cx);
                        }
                    });
                })
                .detach();
                cx.notify();
            }
        }

        fn expand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            if let Some(selected) = self.selected.take() {
                self.hide(window, cx);
                let main_view = self.main_view.clone();
                let _ = self.main.update(cx, |_, window, cx| {
                    with_native_window(window, cx, |hwnd| unsafe {
                        if IsIconic(hwnd) != 0 {
                            ShowWindow(hwnd, SW_RESTORE);
                        } else {
                            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        }
                        SetForegroundWindow(hwnd);
                    });
                    main_view.update(cx, |view, cx| {
                        view.open_selection_in_dictionary(selected.text, window, cx);
                    });
                });
            }
        }
    }

    impl Render for Toolbar {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let translate = toolbar_button("selection-translate", IconName::Languages)
                .label("翻译")
                .on_click(cx.listener(|view, _, window, cx| view.translate(window, cx)));
            let copy = toolbar_button(
                "selection-copy",
                if self.copied {
                    IconName::Check
                } else {
                    IconName::Copy
                },
            )
            .label(if self.copied { "已复制" } else { "复制" })
            .on_click(cx.listener(|view, _, window, cx| view.copy(window, cx)));
            let expand = toolbar_button("selection-expand", IconName::Maximize2)
                .tooltip("在主窗口展开")
                .on_click(cx.listener(|view, _, window, cx| view.expand(window, cx)));

            div().size_full().p(px(TOOLBAR_SHADOW_INSET)).child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.))
                    .bg(rgb(0xffffff))
                    .rounded_full()
                    .shadow(vec![
                        gpui::BoxShadow::new(
                            px(0.),
                            px(TOOLBAR_SHADOW_OFFSET),
                            rgba(0x151d3120).into(),
                        )
                        .blur_radius(px(TOOLBAR_SHADOW_BLUR)),
                    ])
                    .child(translate)
                    .child(copy)
                    .child(div().w(px(1.)).h(px(15.)).bg(rgb(DIVIDER)))
                    .child(expand),
            )
        }
    }

    fn toolbar_button(id: &'static str, icon: IconName) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .text_color(rgb(0x485264))
            .hover(|style| style.bg(rgb(0xf2f5f9)))
            .active(|style| style.bg(rgb(0xe9eef5)))
            .icon(Icon::new(icon).text_color(rgb(BLUE)).size(px(16.)))
    }

    struct Translator {
        main_view: Entity<MiniTrans>,
        language: Entity<LanguageSelect>,
        target: usize,
        manual_language: bool,
        appearance: AppearancePreferences,
        selected: Option<Selection>,
        sentence_selection: bool,
        lookup_generation: u64,
        lookup_count: Option<u32>,
        visible: Rc<Cell<bool>>,
        pinned: bool,
        generation: u64,
        request: Option<Arc<AtomicBool>>,
        translation: String,
        result_text: TranslationText,
        result_selection: TranslationSelection,
        result_focus: FocusHandle,
        error: Option<String>,
        cached: bool,
        copied: bool,
        copy_generation: u64,
        scroll: ScrollHandle,
        source_scroll: ScrollHandle,
        measured_height: Rc<Cell<Pixels>>,
    }

    enum TranslationEvent {
        Delta(String),
        Done(Result<TranslationResult, String>),
    }

    impl Drop for Translator {
        fn drop(&mut self) {
            self.cancel_request();
        }
    }

    impl Translator {
        fn new(main_view: Entity<MiniTrans>, window: &mut Window, cx: &mut Context<Self>) -> Self {
            let language = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(
                        LANGUAGES
                            .iter()
                            .map(|(_, label)| *label)
                            .collect::<Vec<_>>(),
                    ),
                    Some(IndexPath::new(0)),
                    window,
                    cx,
                )
            });
            let result_focus = cx.focus_handle();
            cx.on_blur(&result_focus, window, |view, _, _| {
                view.result_selection.end_drag();
            })
            .detach();
            cx.observe(&main_view, |_, _, cx| cx.notify()).detach();
            cx.subscribe_in(
                &language,
                window,
                |view, _, event: &SelectEvent<SearchableVec<&'static str>>, window, cx| {
                    if let SelectEvent::Confirm(Some(label)) = event
                        && let Some(target) = LANGUAGES.iter().position(|(_, name)| name == label)
                        && LANGUAGES[target].0 != LANGUAGES[view.target].0
                    {
                        let target_code = LANGUAGES[target].0;
                        view.target = target;
                        view.manual_language = true;
                        view.start_translation_for_target(false, target_code, window, cx);
                    }
                },
            )
            .detach();
            cx.observe_window_activation(window, |view, window, cx| {
                if !window.is_window_active() {
                    view.result_selection.end_drag();
                    if !view.pinned {
                        view.hide(window, cx);
                    }
                }
            })
            .detach();
            let view = cx.weak_entity();
            window.on_window_should_close(cx, move |window, cx| {
                let _ = view.update(cx, |view, cx| view.hide(window, cx));
                false
            });
            Self {
                main_view,
                language,
                target: 0,
                manual_language: false,
                appearance: AppearancePreferences::default(),
                selected: None,
                sentence_selection: false,
                lookup_generation: 0,
                lookup_count: None,
                visible: Rc::new(Cell::new(false)),
                pinned: false,
                generation: 0,
                request: None,
                translation: String::new(),
                result_text: TranslationText::default(),
                result_selection: TranslationSelection::default(),
                result_focus,
                error: None,
                cached: false,
                copied: false,
                copy_generation: 0,
                scroll: ScrollHandle::new(),
                source_scroll: ScrollHandle::new(),
                measured_height: Rc::new(Cell::new(px(0.))),
            }
        }

        fn show(&mut self, selected: Selection, window: &mut Window, cx: &mut Context<Self>) {
            let Some(selected) = selected.into_trimmed() else {
                return;
            };
            let (appearance, _) = self.main_view.read(cx).selection_popup_preferences(cx);
            self.appearance = appearance;
            if !self.manual_language {
                self.target = preferred_language(&selected.text);
                self.language.update(cx, |select, cx| {
                    select.set_selected_index(Some(IndexPath::new(self.target)), window, cx);
                });
            }
            let anchor = selected.anchor;
            self.source_scroll.set_offset(point(px(0.), px(0.)));
            self.sentence_selection = is_popup_sentence(&selected.text);
            // A refresh or language change keeps the same selection.
            self.lookup_generation = self.lookup_generation.wrapping_add(1);
            self.lookup_count = None;
            self.selected = Some(selected);
            self.visible.set(true);
            self.start_translation(false, window, cx);
            let pinned = self.pinned;
            let visible = self.visible.clone();
            with_native_window(window, cx, move |hwnd| {
                if visible.get() {
                    place_near_selection(
                        hwnd,
                        anchor,
                        TRANSLATOR_WIDTH,
                        TRANSLATOR_CHROME + TRANSLATOR_MIN_RESULT,
                        false,
                        pinned,
                    );
                }
            });
        }

        fn cancel_request(&mut self) {
            if let Some(request) = self.request.take() {
                request.store(true, Ordering::Release);
            }
        }

        fn hide(&mut self, window: &Window, cx: &mut Context<Self>) {
            if !self.visible.replace(false) {
                return;
            }
            self.cancel_request();
            self.selected = None;
            self.result_selection = TranslationSelection::default();
            self.main_view
                .update(cx, |view, cx| view.stop_selection_speech(cx));
            let visible = self.visible.clone();
            with_native_window(window, cx, move |hwnd| {
                if !visible.get() {
                    unsafe { ShowWindow(hwnd, SW_HIDE) };
                }
            });
            cx.notify();
        }

        fn start_translation(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
            self.start_translation_for_target(force, LANGUAGES[self.target].0, window, cx);
        }

        fn start_translation_for_target(
            &mut self,
            force: bool,
            target: &'static str,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let Some(selection) = self.selected.as_ref() else {
                return;
            };
            let text = selection.text.clone();
            self.cancel_request();
            self.main_view
                .update(cx, |view, cx| view.stop_selection_speech(cx));
            let cancelled = Arc::new(AtomicBool::new(false));
            self.request = Some(cancelled.clone());
            self.generation = self.generation.wrapping_add(1);
            let generation = self.generation;
            self.error = None;
            self.translation.clear();
            self.result_text = TranslationText::default();
            self.result_selection = TranslationSelection::default();
            self.cached = false;
            self.copied = false;
            self.copy_generation = self.copy_generation.wrapping_add(1);
            self.scroll.set_offset(point(px(0.), px(0.)));
            self.measured_height.set(px(0.));
            cx.notify();

            let (send, mut events) = mpsc::unbounded_channel();
            cx.background_executor()
                .spawn(async move {
                    let done = selection_translation::translate(
                        &text,
                        target,
                        force,
                        &cancelled,
                        |delta| {
                            if !cancelled.load(Ordering::Acquire) {
                                let _ = send.send(TranslationEvent::Delta(delta));
                            }
                        },
                    );
                    let _ = send.send(TranslationEvent::Done(done));
                })
                .detach();

            cx.spawn_in(window, async move |view, cx| {
                while let Some(event) = events.recv().await {
                    let keep_receiving = view
                        .update(cx, |view, cx| {
                            if !view.visible.get() || view.generation != generation {
                                return false;
                            }
                            let keep_receiving = match event {
                                TranslationEvent::Delta(delta) => {
                                    view.translation.push_str(&delta);
                                    view.update_result_text();
                                    true
                                }
                                TranslationEvent::Done(result) => {
                                    view.request = None;
                                    match result {
                                        Ok(result) => {
                                            view.translation = result.text;
                                            view.update_result_text();
                                            view.cached = result.cached;
                                        }
                                        Err(error) => view.error = Some(error),
                                    }
                                    false
                                }
                            };
                            view.record_lookup(cx);
                            cx.notify();
                            keep_receiving
                        })
                        .unwrap_or(false);
                    if !keep_receiving {
                        break;
                    }
                }
            })
            .detach();
        }

        fn record_lookup(&mut self, cx: &mut Context<Self>) {
            if self.sentence_selection
                || self.lookup_count.is_some()
                || self.error.is_some()
                || !self.result_text.plain.chars().any(char::is_alphanumeric)
            {
                return;
            }
            let Some(selection) = &self.selected else {
                return;
            };
            // Reserve this lookup before the next streaming delta can arrive.
            self.lookup_count = Some(0);
            let generation = self.lookup_generation;
            let task = lookup_counts::record(&selection.text, cx);
            cx.spawn(async move |view, cx| {
                let count = task.await;
                let _ = view.update(cx, |view, cx| {
                    if view.visible.get() && view.lookup_generation == generation {
                        view.lookup_count = Some(count);
                        if count >= 2 {
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        }

        fn toggle_pin(&mut self, window: &Window, cx: &mut Context<Self>) {
            let pinned = !self.pinned;
            self.pinned = pinned;
            with_native_window(window, cx, move |hwnd| {
                set_topmost(hwnd, pinned);
            });
            cx.notify();
        }

        fn speak(&mut self, cx: &mut Context<Self>) {
            if let Some(selection) = &self.selected {
                self.main_view.update(cx, |view, cx| {
                    view.play_selection_speech(selection.text.clone(), cx);
                });
            }
        }

        fn copy_result(&mut self, window: &Window, cx: &mut Context<Self>) {
            if !self.translation.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(self.translation.clone()));
                self.copied = true;
                self.copy_generation = self.copy_generation.wrapping_add(1);
                let generation = self.copy_generation;
                let timer = cx
                    .background_executor()
                    .timer(std::time::Duration::from_millis(1300));
                cx.spawn_in(window, async move |entity, cx| {
                    timer.await;
                    let _ = entity.update_in(cx, |view, _, cx| {
                        if view.copy_generation == generation {
                            view.copied = false;
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
            }
        }

        fn update_result_text(&mut self) {
            let text = if self.sentence_selection {
                TranslationText::from_sentence(&self.translation)
            } else {
                let chinese_word = self
                    .selected
                    .as_ref()
                    .is_some_and(|selection| contains_han(&selection.text));
                TranslationText::from_word_markdown(&self.translation, chinese_word)
            };
            let end = self.result_selection.range().end;
            if text.plain.get(..end) != self.result_text.plain.get(..end) {
                self.result_selection = TranslationSelection::default();
            }
            self.result_text = text;
        }

        fn result_shortcuts(
            &mut self,
            event: &KeyDownEvent,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let modifiers = event.keystroke.modifiers;
            if !self.result_focus.is_focused(window)
                || !modifiers.control
                || modifiers.alt
                || modifiers.shift
                || modifiers.platform
            {
                return;
            }
            match event.keystroke.key.as_str() {
                "a" => {
                    self.result_selection.end_drag();
                    self.result_selection.anchor_index = 0;
                    self.result_selection.focus_index = self.result_text.plain.len();
                    cx.notify();
                }
                "c" => {
                    let range = self.result_selection.range();
                    if !range.is_empty()
                        && let Some(text) = self.result_text.plain.get(range)
                    {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                    }
                }
                _ => return,
            }
            window.prevent_default();
            cx.stop_propagation();
        }

        fn render_result(
            &self,
            line_height: Pixels,
            cx: &mut Context<Self>,
        ) -> gpui::AnyElement {
            let selection = self.result_selection.range();
            let mut content = div()
                .relative()
                .w_full()
                .flex()
                .flex_col()
                .gap_y(px(5.))
                .cursor_text()
                .track_focus(&self.result_focus)
                .on_key_down(cx.listener(Self::result_shortcuts));
            let mut layouts = Vec::with_capacity(self.result_text.lines.len());
            for line in &self.result_text.lines {
                let (element, layout) = line.render(line_height, &selection, self.sentence_selection);
                content = content.child(element);
                layouts.push(layout);
            }

            let layouts = Rc::new(layouts);
            content = content.on_mouse_down(MouseButton::Left, {
                let layouts = layouts.clone();
                cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                    let index = translation_index(&layouts, event.position, true);
                    let word = (event.click_count == 2)
                        .then(|| {
                            let inside = translation_index(&layouts, event.position, false);
                            translation_word_range(&view.result_text.plain, inside)
                        })
                        .flatten();
                    view.result_selection
                        .begin_drag(index, word, event.modifiers.shift);
                    cx.notify();
                })
            });
            let view = cx.weak_entity();
            content
                .child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            window.on_mouse_event({
                                let view = view.clone();
                                let layouts = layouts.clone();
                                move |event: &MouseMoveEvent, phase, _, cx| {
                                    if phase.capture() {
                                        let _ = view.update(cx, |view, cx| {
                                            if view.result_selection.left_down
                                                && view.result_selection.drag_to(translation_index(
                                                    &layouts,
                                                    event.position,
                                                    true,
                                                ))
                                            {
                                                cx.notify();
                                            }
                                        });
                                    }
                                }
                            });
                            window.on_mouse_event({
                                let view = view.clone();
                                let layouts = layouts.clone();
                                move |event: &MouseUpEvent, phase, _, cx| {
                                    if phase.capture() && event.button == MouseButton::Left {
                                        let _ = view.update(cx, |view, cx| {
                                            if view.result_selection.left_down {
                                                let index = translation_index(
                                                    &layouts,
                                                    event.position,
                                                    true,
                                                );
                                                if view.result_selection.drag_to(index) {
                                                    cx.notify();
                                                }
                                                view.result_selection.end_drag();
                                            }
                                        });
                                    }
                                }
                            });
                            window.on_mouse_event({
                                let view = view.clone();
                                move |_: &MouseExitEvent, phase, _, cx| {
                                    if phase.capture() {
                                        let _ = view.update(cx, |view, _| {
                                            view.result_selection.end_drag();
                                        });
                                    }
                                }
                            });
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .into_any_element()
        }
    }

    impl Render for Translator {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (font, font_size) = reading_typography(self.appearance, cx);
            let text_color = rgb(0x1d1d1f);
            let source = self
                .selected
                .as_ref()
                .map(|item| item.text.clone())
                .unwrap_or_default();
            let sentence_selection = self.sentence_selection;
            let chinese_word = !sentence_selection && contains_han(&source);
            let main_view = self.main_view.read(cx);
            let speech_active = main_view.selection_speech_active(&source);
            let speech_playing = speech_active && main_view.speech_playing();
            let speech_motion = main_view.speech_motion_level();
            let busy = self.request.is_some();
            let line_height = font_size * 1.53;
            let result = if self.translation.is_empty() && busy {
                appearance_motion::loading(
                    self.appearance.loading_style,
                    self.appearance.motion_level,
                    "selection-loading".into(),
                )
            } else {
                self.render_result(line_height, cx)
            };

            let measured_height = self.measured_height.clone();
            let visible = self.visible.clone();
            let measure = canvas(
                |bounds, _, _| bounds.size.height,
                move |_, measured, window, cx| {
                    if visible.get() && measured_height.replace(measured) != measured {
                        let desired_height = (f32::from(measured) + TRANSLATOR_CHROME).clamp(
                            TRANSLATOR_CHROME + TRANSLATOR_MIN_RESULT,
                            TRANSLATOR_MAX_HEIGHT,
                        );
                        let latest_height = measured_height.clone();
                        with_native_window(window, cx, move |hwnd| {
                            if visible.get() && latest_height.get() == measured {
                                resize_to_content(hwnd, desired_height);
                            }
                        });
                    }
                },
            )
            .absolute()
            .inset_0();

            let header = div()
                .h(px(42.))
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .px(px(12.))
                .relative()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(Icon::new(IconName::Languages).size(px(16.)))
                        .child("翻译")
                        .window_control_area(WindowControlArea::Drag),
                )
                .child(
                    div()
                        .absolute()
                        .left(gpui::relative(0.5))
                        .ml(px(-40.))
                        .top(px(9.))
                        .w(px(80.))
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(gpui::CursorStyle::OpenHand)
                        .child(div().w(px(28.)).h(px(3.)).rounded_full().bg(rgb(0xd1d1d6)))
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            begin_native_window_move(window, cx);
                        })
                        .window_control_area(WindowControlArea::Drag),
                )
                .child(
                    footer_button(
                        "selection-pin",
                        if self.pinned {
                            IconName::Pin
                        } else {
                            IconName::PinOff
                        },
                        if self.pinned {
                            "取消置顶"
                        } else {
                            "置顶窗口"
                        },
                    )
                    .when(self.pinned, |button| button.text_color(rgb(BLUE)))
                    .on_click(cx.listener(|view, _, window, cx| view.toggle_pin(window, cx))),
                );

            let source_row = div()
                .flex()
                .flex_col()
                .gap_y(px(5.))
                .flex_none()
                .px(px(15.))
                .py(px(if sentence_selection { 8. } else { 5. }))
                .id("selection-source-scroll")
                .track_scroll(&self.source_scroll)
                .max_h(px(88.))
                .overflow_y_scroll()
                .when(sentence_selection, |row| {
                    row.mx(px(12.)).rounded(px(10.)).bg(rgb(0xf5f5f7))
                })
                .child(
                    div()
                        .flex_none()
                        .text_size(px(if sentence_selection || chinese_word {
                            12.
                        } else {
                            21.
                        }))
                        .line_height(px(if sentence_selection { 19. } else { 27. }))
                        .text_color(rgb(if sentence_selection || chinese_word {
                            0x6e6e73
                        } else {
                            0x1d1d1f
                        }))
                        .when(!sentence_selection && !chinese_word, |word| {
                            word.font_weight(gpui::FontWeight::SEMIBOLD)
                        })
                        .child(source),
                )
                .when(!sentence_selection, |row| {
                    row.when_some(self.result_text.part_of_speech.clone(), |row, pos| {
                        row.w_full().min_w_0().child(
                            div()
                                .flex_none()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x(px(8.))
                                .gap_y(px(2.))
                                .line_height(px(14.))
                                .when(!pos.is_empty(), |meta| {
                                    meta.child(
                                        div()
                                            .max_w_full()
                                            .min_w_0()
                                            .whitespace_normal()
                                            .line_clamp(2)
                                            .text_ellipsis()
                                            .rounded(px(8.))
                                            .bg(rgb(0xf2f2f7))
                                            .px(px(7.))
                                            .py(px(1.))
                                            .text_size(px(11.))
                                            .text_color(rgb(0x6e6e73))
                                            .child(pos),
                                    )
                                })
                                .when_some(self.result_text.phonetic.clone(), |meta, phonetic| {
                                    meta.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(0x86868b))
                                            .child(phonetic),
                                    )
                                }),
                        )
                    })
                    .when(self.result_text.part_of_speech.is_none(), |row| {
                        row.when_some(self.result_text.phonetic.clone(), |row, phonetic| {
                            row.child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.))
                                    .text_color(rgb(0x86868b))
                                    .child(phonetic),
                            )
                        })
                    })
                });

            let language_row = div()
                .h(px(42.))
                .w_full()
                .flex_none()
                .flex_shrink_0()
                .border_b_1()
                .border_color(rgb(DIVIDER))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div().flex_1().min_w(px(0.)).flex().items_center().child(
                        div()
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .rounded(px(7.))
                            .px(px(9.))
                            .bg(rgb(0xf2f2f7))
                            .text_color(rgb(0x646a75))
                            .text_size(px(12.))
                            .child("自动检测"),
                    ),
                )
                .child(
                    div()
                        .w(px(24.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .pl(px(8.))
                        .text_color(rgb(0x86868b))
                        .child(Icon::new(IconName::ArrowRight).size(px(16.))),
                )
                .child(
                    div().flex_1().min_w(px(0.)).flex().items_center().child(
                        Select::new(&self.language)
                            .flex_1()
                            .small()
                            .menu_max_h(px(130.))
                            .accessibility_label("目标语言"),
                    ),
                );

            let scroll = div()
                .id("selection-result-scroll")
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .track_scroll(&self.scroll)
                .overflow_x_hidden()
                .overflow_y_scroll()
                .lock_scroll_axis()
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .w_full()
                        .px(px(12.))
                        .pt(px(11.))
                        .pb(px(14.))
                        .font(font)
                        .text_size(font_size)
                        .line_height(line_height)
                        .text_color(text_color)
                        .child(result)
                        .when_some(self.error.clone(), |this, error| {
                            this.child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(rgb(0xa02c26))
                                    .child(error),
                            )
                        })
                        .child(measure),
                );
            let result_row = div()
                .relative()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .child(scroll)
                .child(Scrollbar::vertical(&self.scroll));

            let footer = div()
                .h(px(48.))
                .flex_none()
                .flex_shrink_0()
                .border_t_1()
                .border_color(rgb(0xececf0))
                .px(px(12.))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .min_w_0()
                        .when(self.cached, |this| {
                            this.child(
                                div()
                                    .rounded_full()
                                    .bg(rgb(0xf2f2f7))
                                    .px(px(7.))
                                    .py(px(2.))
                                    .text_size(px(10.))
                                    .text_color(rgb(0x6e6e73))
                                    .child("已缓存"),
                            )
                        })
                        .when_some(self.lookup_count.filter(|&count| count >= 2), |row, count| {
                            row.child(lookup_counts::badge(count))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(3.))
                        .child(speech_wave::render(
                            footer_button("selection-read", IconName::Volume2, "朗读原文")
                                .disabled(self.selected.is_none())
                                .when(speech_active, |button| {
                                    button.bg(rgba(0x007aff14)).text_color(rgb(0x007aff)).hover(
                                        |style| {
                                            style.bg(rgba(0x007aff14)).text_color(rgb(0x007aff))
                                        },
                                    )
                                })
                                .on_click(cx.listener(|view, _, _, cx| view.speak(cx))),
                            "selection-read-wave",
                            speech_playing,
                            speech_motion,
                        ))
                        .child(
                            footer_button(
                                "selection-copy-result",
                                if self.copied {
                                    IconName::Check
                                } else {
                                    IconName::Copy
                                },
                                if self.copied {
                                    "已复制"
                                } else {
                                    "复制译文"
                                },
                            )
                            .disabled(self.translation.is_empty())
                            .on_click(
                                cx.listener(|view, _, window, cx| view.copy_result(window, cx)),
                            ),
                        )
                        .child(
                            translator_refresh_button(busy, self.appearance.motion_level)
                                .disabled(busy || self.selected.is_none())
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.start_translation(true, window, cx)
                                })),
                        ),
                );

            let _ = window;
            div()
                .size_full()
                .flex()
                .flex_col()
                .min_h(px(0.))
                .bg(rgb(0xffffff))
                .text_color(text_color)
                .rounded(px(TRANSLATOR_RADIUS))
                .overflow_hidden()
                .child(header)
                .child(source_row)
                .child(language_row)
                .child(result_row)
                .child(footer)
        }
    }

    fn contains_han(source: &str) -> bool {
        source
            .chars()
            .any(|ch| matches!(ch as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff))
    }

    // Keep the display mode aligned with selection_translation::is_sentence_selection.
    fn is_popup_sentence(source: &str) -> bool {
        let han_count = source
            .chars()
            .filter(|ch| matches!(*ch as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff))
            .count();
        if han_count >= 8
            || (han_count >= 4 && source.contains(['，', '。', '！', '？', '；', '：', '、']))
        {
            return true;
        }
        if source.contains(['.', '!', '?', '。', '！', '？', '；'])
            && source
                .split(|ch: char| !ch.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .take(2)
                .count()
                == 2
        {
            return true;
        }
        let normalized = source
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if matches!(
            normalized.as_str(),
            "a lot of"
                | "as well as"
                | "according to"
                | "because of"
                | "by the way"
                | "in front of"
                | "look forward to"
                | "once upon a time"
                | "out of date"
                | "take care of"
                | "the day before"
        ) {
            return false;
        }
        let mut words = 0;
        let mut previous_letter = false;
        let mut chars = normalized.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch.is_ascii_lowercase() {
                words += usize::from(!previous_letter);
                previous_letter = true;
            } else {
                previous_letter = previous_letter
                    && matches!(ch, '\'' | '’' | '-')
                    && chars.peek().is_some_and(char::is_ascii_lowercase);
            }
        }
        words >= 3
    }

    fn nonempty_text(line: &str) -> Option<String> {
        let value = line.trim();
        (!value.is_empty()).then(|| value.to_owned())
    }

    fn append_phonetic(phonetic: &mut Option<String>, value: &str) {
        let Some(value) = nonempty_text(value) else {
            return;
        };
        match phonetic {
            Some(existing) => {
                existing.push_str("   ");
                existing.push_str(&value);
            }
            None => *phonetic = Some(value),
        }
    }

    fn footer_button(id: &'static str, icon: IconName, label: &'static str) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .w(px(27.))
            .h(px(27.))
            .text_color(rgb(0x86868b))
            .hover(|style| style.bg(rgb(0xf2f2f7)).text_color(rgb(0x1d1d1f)))
            .active(|style| style.bg(rgb(0xe5e5ea)).text_color(rgb(0x007aff)))
            .icon(Icon::new(icon).size(px(15.)))
            .tooltip(label)
    }

    fn translator_refresh_button(busy: bool, motion_level: usize) -> Button {
        footer_button("selection-refresh", IconName::RotateCw, "重新翻译")
            .loading(busy && motion_level != 0)
    }

    #[derive(Default)]
    struct TranslationSelection {
        left_down: bool,
        anchor_index: usize,
        focus_index: usize,
        pressed_word: Option<Range<usize>>,
    }

    impl TranslationSelection {
        fn range(&self) -> Range<usize> {
            self.anchor_index.min(self.focus_index)..self.anchor_index.max(self.focus_index)
        }

        fn begin_drag(&mut self, index: usize, word: Option<Range<usize>>, extend: bool) {
            self.left_down = true;
            self.pressed_word = word;
            if let Some(word) = &self.pressed_word {
                self.anchor_index = word.start;
                self.focus_index = word.end;
            } else {
                if !extend {
                    self.anchor_index = index;
                }
                self.focus_index = index;
            }
        }

        fn drag_to(&mut self, index: usize) -> bool {
            let previous = self.range();
            if let Some(word) = &self.pressed_word {
                if index < word.start {
                    self.anchor_index = word.end;
                    self.focus_index = index;
                } else {
                    self.anchor_index = word.start;
                    self.focus_index = word.end.max(index);
                }
            } else {
                self.focus_index = index;
            }
            self.range() != previous
        }

        fn end_drag(&mut self) {
            self.left_down = false;
            self.pressed_word = None;
        }
    }

    #[derive(Default)]
    struct TranslationText {
        plain: String,
        lines: Vec<TranslationLine>,
        part_of_speech: Option<String>,
        phonetic: Option<String>,
    }

    impl TranslationText {
        fn from_sentence(text: &str) -> Self {
            let mut result = Self {
                plain: text.to_owned(),
                ..Self::default()
            };
            let mut start = 0;
            for line in text.split('\n') {
                // Keep original byte offsets for selection even across CRLF and blank lines.
                let body = line.strip_suffix('\r').unwrap_or(line);
                result.lines.push(TranslationLine {
                    start,
                    text_start: start,
                    text: body.to_owned().into(),
                    emphasis: Vec::new(),
                    marked_ranges: Vec::new(),
                    kind: TranslationLineKind::Body,
                    headword: false,
                });
                start += line.len() + 1;
            }
            result
        }

        fn from_word_markdown(markdown: &str, chinese_word: bool) -> Self {
            let mut result = Self::default();
            for source_line in markdown.lines() {
                let mut line =
                    TranslationLine::from_markdown(source_line, result.plain.len(), chinese_word);
                match line.kind {
                    TranslationLineKind::PartOfSpeech => {
                        result.part_of_speech = nonempty_text(&line.text);
                        continue;
                    }
                    TranslationLineKind::Phonetic => {
                        append_phonetic(&mut result.phonetic, &line.text);
                        continue;
                    }
                    TranslationLineKind::UkPhonetic => {
                        append_phonetic(&mut result.phonetic, &format!("英 {}", line.text));
                        continue;
                    }
                    TranslationLineKind::UsPhonetic => {
                        append_phonetic(&mut result.phonetic, &format!("美 {}", line.text));
                        continue;
                    }
                    _ => {}
                }
                if line.text.trim().is_empty() {
                    continue;
                }
                if !result.lines.is_empty() {
                    result.plain.push('\n');
                }
                line.start = result.plain.len();
                line.text_start = line.start;
                result.plain.push_str(&line.text);
                result.lines.push(line);
            }
            result
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum TranslationLineKind {
        Body,
        Section,
        PartOfSpeech,
        Phonetic,
        UkPhonetic,
        UsPhonetic,
        ListItem,
        Example,
    }

    struct TranslationLine {
        start: usize,
        text_start: usize,
        text: SharedString,
        emphasis: Vec<(Range<usize>, HighlightStyle)>,
        marked_ranges: Vec<Range<usize>>,
        kind: TranslationLineKind,
        headword: bool,
    }

    #[derive(Default)]
    struct TranslationInline {
        text: String,
        emphasis: Vec<(Range<usize>, HighlightStyle)>,
        marked_ranges: Vec<Range<usize>>,
    }

    impl TranslationInline {
        fn append_markdown(&mut self, mut source: &str, style: HighlightStyle) {
            while let Some((offset, delimiter)) = ["***", "**", "__", "==", "*"]
                .into_iter()
                .filter_map(|delimiter| {
                    translation_delimiter(source, delimiter).map(|offset| (offset, delimiter))
                })
                .min_by_key(|(offset, _)| *offset)
            {
                self.append_text(&source[..offset], style);
                let contents = &source[offset + delimiter.len()..];
                if let Some(end) = translation_delimiter(contents, delimiter).filter(|end| *end > 0)
                {
                    let mut nested_style = style;
                    match delimiter {
                        "***" => {
                            nested_style.font_weight = Some(gpui::FontWeight::BOLD);
                            nested_style.font_style = Some(gpui::FontStyle::Italic);
                        }
                        "**" | "__" => nested_style.font_weight = Some(gpui::FontWeight::BOLD),
                        "==" => {
                            nested_style.color = Some(rgb(0x007aff).into());
                            nested_style.font_weight = Some(gpui::FontWeight::SEMIBOLD);
                        }
                        _ => nested_style.font_style = Some(gpui::FontStyle::Italic),
                    }
                    self.append_markdown(&contents[..end], nested_style);
                    source = &contents[end + delimiter.len()..];
                } else {
                    self.append_text(delimiter, style);
                    source = contents;
                }
            }
            self.append_text(source, style);
        }

        fn append_text(&mut self, text: &str, style: HighlightStyle) {
            let start = self.text.len();
            self.text.push_str(text);
            if !text.is_empty() && style != HighlightStyle::default() {
                self.emphasis.push((start..self.text.len(), style));
            }
        }
    }

    fn translation_delimiter(source: &str, delimiter: &str) -> Option<usize> {
        if delimiter == "*" {
            return source.match_indices('*').find_map(|(index, _)| {
                (source.as_bytes().get(index + 1) != Some(&b'*') && !source[..index].ends_with('*'))
                    .then_some(index)
            });
        }
        source.find(delimiter)
    }

    fn is_word_headword(text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() || text.ends_with(['.', '。', '!', '！', '?', '？', ';', '；']) {
            return false;
        }
        let normalized = format!(" {} ", text.to_ascii_lowercase());
        if [
            " means ",
            " refers to ",
            " is a ",
            " is an ",
            " is the ",
            " is to ",
        ]
        .iter()
        .any(|phrase| normalized.contains(phrase))
        {
            return false;
        }
        let words = text
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>();
        (1..=4).contains(&words.len())
            && words.iter().all(|word| {
                word.bytes()
                    .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'-' | b'\''))
            })
    }

    fn highlight_core_meaning(inline: &mut TranslationInline) {
        let text = inline.text.as_str();
        let quoted = [
            ('“', '”'),
            ('「', '」'),
            ('『', '』'),
            ('‘', '’'),
            ('"', '"'),
        ]
        .into_iter()
        .find_map(|(opening, closing)| {
            let start = text.find(opening)? + opening.len_utf8();
            let end = text[start..].find(closing)? + start;
            (start < end).then_some(start..end)
        });
        let core = quoted.or_else(|| {
            let end = text.find(['；', ';'])?;
            let range = 0..end;
            let content = text[range.clone()].trim();
            (!content.is_empty() && content.chars().count() <= 24).then_some(range)
        });
        if let Some(range) = core {
            let mut style = HighlightStyle::default();
            style.color = Some(rgb(0x007aff).into());
            style.font_weight = Some(gpui::FontWeight::SEMIBOLD);
            inline.emphasis.push((range, style));
        }
    }

    fn normalize_translation_highlights(
        text: &str,
        highlights: &[(Range<usize>, HighlightStyle)],
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        // GPUI builds byte-length runs in input order. Overlapping ranges would
        // count some bytes twice and can split a character during shaping.
        let mut boundaries = Vec::new();
        for (priority, (range, _)) in highlights.iter().enumerate() {
            if !range.is_empty() && text.get(range.clone()).is_some() {
                boundaries.push((range.start, priority, true));
                boundaries.push((range.end, priority, false));
            }
        }
        boundaries.sort_unstable_by_key(|&(offset, _, _)| offset);

        let mut active = BTreeSet::new();
        let mut previous = 0;
        let mut normalized = Vec::new();
        for (offset, priority, starts) in boundaries {
            if previous < offset
                && let Some(&latest) = active.last()
            {
                let (_, style) = highlights[latest];
                normalized.push((previous..offset, style));
            }
            if starts {
                active.insert(priority);
            } else {
                active.remove(&priority);
            }
            previous = offset;
        }
        normalized
    }

    #[cfg(test)]
    #[test]
    fn sentence_preserves_dictionary_labels_and_selection_offsets() {
        assert!(is_popup_sentence("I love you"));
        assert!(!is_popup_sentence("look  forward to"));
        let text = "词性：名词。\r\n\r\n  1. 音标：示例\n**例句**：中文";
        let sentence = TranslationText::from_sentence(text);
        assert_eq!(sentence.plain, text);
        assert_eq!(sentence.lines.len(), 4);
        for (line, expected) in sentence.lines.iter().zip(text.lines()) {
            assert_eq!(&line.text[..], expected);
            let range = line.text_start..line.text_start + line.text.len();
            assert_eq!(&text[range], expected);
        }

        let word = TranslationText::from_word_markdown("词性：n.\n音标：/test/\n释义：测试", false);
        assert_eq!(word.part_of_speech.as_deref(), Some("n."));
        assert_eq!(word.phonetic.as_deref(), Some("/test/"));
        assert_eq!(word.plain, "测试");
    }

    #[cfg(test)]
    #[test]
    fn translation_highlights_keep_utf8_run_boundaries_when_styles_overlap() {
        let line = TranslationLine::from_markdown("**“是否”a** 中文尾", 0, false);
        let mut run_end = 0;
        let mut highlighted_text = Vec::new();
        for (range, style) in &line.emphasis {
            assert!(range.start >= run_end);
            assert!(line.text.is_char_boundary(range.start));
            assert!(line.text.is_char_boundary(range.end));
            highlighted_text.push((&line.text[range.clone()], style.font_weight));
            run_end = range.end;
        }
        assert_eq!(
            highlighted_text,
            [
                ("“", Some(gpui::FontWeight::BOLD)),
                ("是否", Some(gpui::FontWeight::SEMIBOLD)),
                ("”a", Some(gpui::FontWeight::BOLD)),
            ],
        );
    }

    impl TranslationLine {
        fn from_markdown(line: &str, start: usize, chinese_word: bool) -> Self {
            let raw_trimmed = line.trim_start();
            let is_section = raw_trimmed.starts_with("### ") || raw_trimmed.starts_with("## ");
            let trimmed = raw_trimmed
                .strip_prefix("### ")
                .or_else(|| raw_trimmed.strip_prefix("## "))
                .unwrap_or(raw_trimmed);
            let (is_list_item, list_body) = translation_list_item(trimmed);
            let (kind, body) = if is_section {
                (TranslationLineKind::Section, trimmed)
            } else if let Some(value) = strip_markdown_label(list_body, "词性") {
                (TranslationLineKind::PartOfSpeech, value)
            } else if let Some(value) = strip_markdown_label(list_body, "音标") {
                (TranslationLineKind::Phonetic, value)
            } else if let Some(value) = strip_markdown_label(list_body, "英式音标") {
                (TranslationLineKind::UkPhonetic, value)
            } else if let Some(value) = strip_markdown_label(list_body, "美式音标") {
                (TranslationLineKind::UsPhonetic, value)
            } else if let Some(value) = strip_markdown_label(list_body, "释义") {
                (TranslationLineKind::Body, value)
            } else if let Some(value) = strip_markdown_label(list_body, "常见搭配") {
                (
                    TranslationLineKind::Section,
                    if value.is_empty() {
                        "常见搭配"
                    } else {
                        value
                    },
                )
            } else if let Some(value) = strip_markdown_label(list_body, "例句") {
                (TranslationLineKind::Example, value)
            } else if is_list_item {
                (TranslationLineKind::ListItem, list_body)
            } else {
                (TranslationLineKind::Body, list_body)
            };
            let mut inline = TranslationInline::default();
            inline.append_markdown(body, HighlightStyle::default());
            let headword = chinese_word
                && kind == TranslationLineKind::Body
                && is_word_headword(inline.text.trim());
            if !chinese_word && kind == TranslationLineKind::Body {
                highlight_core_meaning(&mut inline);
            }
            if kind == TranslationLineKind::Example {
                let example_translation_start =
                    inline.text.find("（").or_else(|| inline.text.find(" ("));
                if let Some(index) = example_translation_start {
                    let index = if inline.text[index..].starts_with(" (") {
                        index + 1
                    } else {
                        index
                    };
                    let mut style = HighlightStyle::default();
                    style.color = Some(rgb(0x6e6e73).into());
                    inline.emphasis.push((index..inline.text.len(), style));
                }
            }
            let emphasis = normalize_translation_highlights(&inline.text, &inline.emphasis);
            Self {
                start,
                text_start: start,
                text: inline.text.into(),
                emphasis,
                marked_ranges: inline.marked_ranges,
                kind,
                headword,
            }
        }

        fn render(
            &self,
            line_height: Pixels,
            selection: &Range<usize>,
            sentence_selection: bool,
        ) -> (gpui::AnyElement, TranslationLineLayout) {
            let row = div()
                .flex()
                .items_start()
                .when(self.kind == TranslationLineKind::Section, |row| {
                    row.mt(px(7.))
                        .mb(px(1.))
                        .pb(px(4.))
                        .border_b_1()
                        .border_color(rgb(0xe5e5ea))
                        .text_color(rgb(0x86868b))
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .when(self.kind == TranslationLineKind::ListItem, |row| {
                    row.ml(px(6.)).text_color(rgb(0x1d1d1f))
                })
                .when(self.kind == TranslationLineKind::Example, |row| {
                    row.ml(px(5.))
                        .pl(px(9.))
                        .py(px(2.))
                        .border_l_2()
                        .border_color(rgb(0xd1d1d6))
                        .text_color(rgb(0x1d1d1f))
                })
                .when(
                    sentence_selection && self.kind == TranslationLineKind::Body,
                    |row| row.text_color(rgb(0x1d1d1f)),
                );
            let text = if self.text.is_empty() {
                StyledText::new(" ")
            } else {
                StyledText::new(self.text.clone()).with_highlights(self.emphasis.clone())
            };
            let text_layout = text.layout().clone();
            let highlight = translation_background(
                &text_layout,
                self.marked_ranges.clone(),
                shift_selection(selection, self.text_start, self.text.len()),
            );
            let content = div()
                .relative()
                .w_full()
                .min_w(px(0.))
                .text_size(px(if sentence_selection {
                    15.
                } else if self.headword {
                    20.
                } else {
                    13.
                }))
                .when(self.headword, |line| {
                    line.font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .line_height(if sentence_selection {
                    px(24.)
                } else {
                    line_height * 1.1
                })
                .children(highlight)
                .child(text);
            let content = if self.kind == TranslationLineKind::Example {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_y(px(2.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(0x86868b))
                            .child("例句"),
                    )
                    .child(content)
            } else {
                content
            };
            let row = row.child(content);
            let layout = TranslationLineLayout {
                start: self.start,
                text_start: self.text_start,
                text_len: self.text.len(),
                text: text_layout,
            };
            (row.into_any_element(), layout)
        }
    }

    fn translation_list_item(line: &str) -> (bool, &str) {
        if let Some(text) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("+ "))
        {
            return (true, text);
        }
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=9).contains(&digits)
            && let Some(text) = line[digits..]
                .strip_prefix(". ")
                .or_else(|| line[digits..].strip_prefix(") "))
        {
            return (true, text);
        }
        (false, line)
    }

    fn strip_markdown_label<'a>(line: &'a str, label: &str) -> Option<&'a str> {
        let after_label = line
            .strip_prefix("**")
            .and_then(|line| line.strip_prefix(label))
            .and_then(|line| line.strip_prefix("**"))
            .or_else(|| line.strip_prefix(label))?;
        after_label
            .strip_prefix('：')
            .or_else(|| after_label.strip_prefix(':'))
            .map(str::trim)
    }

    struct TranslationLineLayout {
        start: usize,
        text_start: usize,
        text_len: usize,
        text: TextLayout,
    }

    fn translation_index(
        lines: &[TranslationLineLayout],
        position: Point<Pixels>,
        nearest: bool,
    ) -> usize {
        for line in lines {
            let bounds = line.text.bounds();
            if position.y < bounds.top() {
                return line.start;
            }
            if position.y >= bounds.bottom() {
                continue;
            }
            return line.text_start + text_index(&line.text, position, nearest).min(line.text_len);
        }
        lines
            .last()
            .map_or(0, |line| line.text_start + line.text_len)
    }

    fn text_index(layout: &TextLayout, position: Point<Pixels>, nearest: bool) -> usize {
        let index = if nearest {
            layout.line_layouts().first().map_or(Ok(0), |line| {
                line.closest_index_for_position(
                    position - layout.bounds().origin,
                    layout.line_height(),
                )
            })
        } else {
            layout.index_for_position(position)
        };
        match index {
            Ok(index) | Err(index) => index,
        }
    }

    fn translation_word_range(text: &str, index: usize) -> Option<Range<usize>> {
        let index = if index == text.len() {
            text.char_indices().next_back()?.0
        } else {
            index
        };
        let character = text.get(index..)?.chars().next()?;
        if matches!(character, '\r' | '\n') {
            return None;
        }
        let end = index + character.len_utf8();
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        if !is_word(character) {
            return Some(index..end);
        }
        let start = text[..index]
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_word(*c))
            .last()
            .map_or(index, |(i, _)| i);
        let end = text[end..]
            .chars()
            .take_while(|c| is_word(*c))
            .fold(end, |index, c| index + c.len_utf8());
        Some(start..end)
    }

    fn shift_selection(range: &Range<usize>, start: usize, len: usize) -> Range<usize> {
        range.start.saturating_sub(start).min(len)..range.end.saturating_sub(start).min(len)
    }

    fn translation_background(
        layout: &TextLayout,
        marked: Vec<Range<usize>>,
        selected: Range<usize>,
    ) -> Option<gpui::AnyElement> {
        if marked.is_empty() && selected.is_empty() {
            return None;
        }
        let layout = layout.clone();
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    if let Some(line) = layout.line_layouts().first() {
                        let bounds = layout.bounds();
                        let line_height = layout.line_height();
                        paint_translation_ranges(
                            window,
                            bounds,
                            line,
                            line_height,
                            &marked,
                            rgb(0xe8f3ff),
                            px(4.),
                        );
                        paint_translation_ranges(
                            window,
                            bounds,
                            line,
                            line_height,
                            std::slice::from_ref(&selected),
                            rgb(0xa8cfff),
                            px(2.),
                        );
                    }
                },
            )
            .absolute()
            .inset_0()
            .into_any_element(),
        )
    }

    fn paint_translation_ranges(
        window: &mut Window,
        bounds: Bounds<Pixels>,
        line: &gpui::WrappedLineLayout,
        line_height: Pixels,
        ranges: &[Range<usize>],
        background: gpui::Rgba,
        radius: Pixels,
    ) {
        let mut row_start = 0;
        let endings = line
            .wrap_boundaries()
            .iter()
            .map(|boundary| line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index)
            .chain([line.len()]);
        for (row, row_end) in endings.enumerate() {
            let row_end_x = line
                .position_for_index(row_end, line_height)
                .map_or(px(0.), |p| p.x);
            for range in ranges {
                let start = range.start.max(row_start);
                let end = range.end.min(row_end);
                if start >= end {
                    continue;
                }
                let left = if start == row_start {
                    px(0.)
                } else {
                    line.position_for_index(start, line_height)
                        .map_or(px(0.), |p| p.x)
                };
                let right = if end == row_end {
                    row_end_x
                } else {
                    line.position_for_index(end, line_height)
                        .map_or(row_end_x, |p| p.x)
                };
                if right > left {
                    window.paint_quad(quad(
                        Bounds::new(
                            bounds.origin + point(left, line_height * row as f32 + px(1.)),
                            size(right - left, (line_height - px(2.)).max(px(1.))),
                        ),
                        radius,
                        background,
                        px(0.),
                        gpui::transparent_black(),
                        BorderStyle::Solid,
                    ));
                }
            }
            row_start = row_end;
        }
    }

    fn preferred_language(source: &str) -> usize {
        if source
            .chars()
            .any(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{ac00}'..='\u{d7af}'))
        {
            return 0;
        }
        let han = source
            .chars()
            .filter(|c| {
                matches!(c,
            '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
            })
            .count();
        let letters = source.chars().filter(|c| c.is_alphabetic()).count().max(1);
        usize::from(han * 10 >= letters * 3)
    }

    fn hwnd(window: &Window) -> Result<HWND, String> {
        match HasWindowHandle::window_handle(window)
            .map_err(|error| error.to_string())?
            .as_raw()
        {
            RawWindowHandle::Win32(handle) => Ok(handle.hwnd.get() as HWND),
            _ => Err("无法获取划词窗口的 Win32 句柄。".into()),
        }
    }

    // WM_SIZE and WM_SHOWWINDOW enter GPUI synchronously. Schedule native calls
    // outside any App or Window borrow so those notifications can run normally.
    fn with_native_window(window: &Window, cx: &App, operation: impl FnOnce(HWND) + 'static) {
        let mut window = window.to_async(cx);
        cx.foreground_executor()
            .spawn(async move {
                if let Ok(Ok(handle)) = window.update(|window, _| hwnd(window))
                    && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(handle) } != 0
                {
                    operation(handle);
                }
            })
            .detach();
    }

    // GPUI 0.3 leaves Window::start_window_move as a platform no-op on
    // Windows. Re-enter the standard non-client drag path after the current
    // mouse message has been dispatched so the transparent popup moves with
    // the pointer and keeps its final position.
    fn begin_native_window_move(window: &Window, cx: &App) {
        with_native_window(window, cx, |hwnd| unsafe {
            ReleaseCapture();
            PostMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
        });
    }

    fn configure_window(hwnd: HWND, toolbar: bool) -> Result<(), String> {
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let style = (style | WS_POPUP) & !(WS_BORDER | WS_CAPTION | WS_THICKFRAME);
        let mut extended = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        extended = (extended | WS_EX_TOOLWINDOW)
            & !(WS_EX_APPWINDOW
                | WS_EX_CLIENTEDGE
                | WS_EX_DLGMODALFRAME
                | WS_EX_STATICEDGE
                | WS_EX_WINDOWEDGE);
        if toolbar {
            extended |= WS_EX_NOACTIVATE;
        }
        let ncrendering_policy = if toolbar {
            DWMNCRP_DISABLED
        } else {
            DWMNCRP_ENABLED
        };
        let corner_preference = if toolbar {
            DWMWCP_DONOTROUND
        } else {
            DWMWCP_ROUND
        };
        unsafe {
            for (index, value) in [(GWL_STYLE, style), (GWL_EXSTYLE, extended)] {
                SetLastError(0);
                if SetWindowLongPtrW(hwnd, index, value as isize) == 0 && GetLastError() != 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
            }
            // Let the translator use native rounded corners while GPUI clips
            // its white surface to the same radius. Windows 10 may ignore the
            // border color and corner preference attributes.
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                (&DWMWA_COLOR_NONE as *const u32).cast(),
                size_of::<u32>() as u32,
            );
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY as u32,
                (&ncrendering_policy as *const i32).cast(),
                size_of::<i32>() as u32,
            );
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&corner_preference as *const i32).cast(),
                size_of::<i32>() as u32,
            );
            if SetWindowPos(
                hwnd,
                if toolbar {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                },
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            ) == 0
            {
                return Err(std::io::Error::last_os_error().to_string());
            }
            if SetWindowSubclass(hwnd, Some(popup_subclass), 1, usize::from(toolbar)) == 0 {
                return Err("无法配置划词窗口消息处理。".into());
            }
            if !toolbar && SetWindowSubclass(hwnd, Some(dismiss_on_click), 1, 0) == 0 {
                return Err("无法监听翻译弹窗外部点击。".into());
            }
        }
        Ok(())
    }

    unsafe extern "system" fn dismiss_on_click(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        subclass: usize,
        _: usize,
    ) -> LRESULT {
        if message == WM_NCDESTROY {
            unsafe { RemoveWindowSubclass(hwnd, Some(dismiss_on_click), subclass) };
        }
        // The selection worker ignores this process. Dismiss the toolbar when a
        // click lands in one of our other windows without disturbing its input.
        if matches!(
            message,
            WM_LBUTTONDOWN
                | WM_MBUTTONDOWN
                | WM_RBUTTONDOWN
                | WM_XBUTTONDOWN
                | WM_NCLBUTTONDOWN
                | WM_NCMBUTTONDOWN
                | WM_NCRBUTTONDOWN
                | WM_NCXBUTTONDOWN
        ) {
            let _ = OWN_WINDOW_EVENTS.try_with(|events| {
                let sender = events
                    .try_borrow()
                    .ok()
                    .and_then(|events| events.as_ref()?.upgrade());
                if let Some(sender) = sender {
                    let _ = sender.send(SelectionEvent::Dismiss);
                }
            });
        }
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    unsafe extern "system" fn popup_subclass(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        subclass: usize,
        toolbar: usize,
    ) -> LRESULT {
        if message == WM_NCDESTROY {
            unsafe { RemoveWindowSubclass(hwnd, Some(popup_subclass), subclass) };
        }
        if toolbar != 0 && message == WM_MOUSEACTIVATE {
            return MA_NOACTIVATE as LRESULT;
        }
        let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        if toolbar == 0 && message == WM_EXITSIZEMOVE {
            clamp_existing_window(hwnd);
        }
        result
    }

    fn set_topmost(hwnd: HWND, topmost: bool) {
        unsafe {
            SetWindowPos(
                hwnd,
                if topmost {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    struct WorkArea {
        rect: RECT,
        scale: f32,
    }

    impl WorkArea {
        fn nearest(anchor: POINT, hwnd: HWND) -> Option<Self> {
            let monitor = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
            if monitor.is_null() {
                return None;
            }
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
                return None;
            }
            let (mut x, mut y) = (96, 96);
            if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) } < 0 {
                x = unsafe { GetDpiForWindow(hwnd) }.max(96);
            }
            Some(Self {
                rect: info.rcWork,
                scale: x as f32 / 96.,
            })
        }
    }

    // Port of the legacy 12 logical pixel work-area margin, applied in desktop
    // physical coordinates. Clip the dimensions before clamping the origin.
    fn clamp_window_to_work_area(origin: POINT, width: i32, height: i32, area: &WorkArea) -> RECT {
        let margin = (12. * area.scale).round() as i32;
        let min_x = area.rect.left.saturating_add(margin);
        let min_y = area.rect.top.saturating_add(margin);
        let right = area
            .rect
            .right
            .saturating_sub(margin)
            .max(min_x.saturating_add(1));
        let bottom = area
            .rect
            .bottom
            .saturating_sub(margin)
            .max(min_y.saturating_add(1));
        let width = width.clamp(1, right.saturating_sub(min_x));
        let height = height.clamp(1, bottom.saturating_sub(min_y));
        let x = origin.x.clamp(min_x, right.saturating_sub(width));
        let y = origin.y.clamp(min_y, bottom.saturating_sub(height));
        RECT {
            left: x,
            top: y,
            right: x.saturating_add(width),
            bottom: y.saturating_add(height),
        }
    }

    fn place_near_selection(
        hwnd: HWND,
        anchor: POINT,
        width: f32,
        height: f32,
        toolbar: bool,
        topmost: bool,
    ) {
        let Some(area) = WorkArea::nearest(anchor, hwnd) else {
            return;
        };
        let width = (width * area.scale).round() as i32;
        let height = (height * area.scale).round() as i32;
        let gap = (8. * area.scale).round() as i32;
        let inset = if toolbar {
            (TOOLBAR_SHADOW_INSET * area.scale).round() as i32
        } else {
            0
        };
        // Keep the gap measured to the capsule and clamp the full shadow surface.
        let above = anchor.y.saturating_sub(height - inset).saturating_sub(gap);
        let top_margin = (12. * area.scale).round() as i32;
        let y = if toolbar && above >= area.rect.top.saturating_add(top_margin) {
            above
        } else {
            anchor.y.saturating_add(gap).saturating_sub(inset)
        };
        let rect = clamp_window_to_work_area(
            POINT {
                x: anchor.x.saturating_add(gap).saturating_sub(inset),
                y,
            },
            width,
            height,
            &area,
        );
        if set_rect(
            hwnd,
            rect,
            if topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            },
            SWP_NOACTIVATE,
        ) {
            unsafe {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                InvalidateRect(hwnd, std::ptr::null(), 0);
                if !toolbar {
                    SetForegroundWindow(hwnd);
                }
            }
        }
    }

    fn resize_to_content(hwnd: HWND, height: f32) {
        let mut current = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut current) } == 0 {
            return;
        }
        let origin = POINT {
            x: current.left,
            y: current.top,
        };
        if let Some(area) = WorkArea::nearest(origin, hwnd) {
            let width = (TRANSLATOR_WIDTH * area.scale).round() as i32;
            let height = (height * area.scale).round() as i32;
            let target = clamp_window_to_work_area(origin, width, height, &area);
            if (current.left, current.top, current.right, current.bottom)
                != (target.left, target.top, target.right, target.bottom)
            {
                set_rect(
                    hwnd,
                    target,
                    std::ptr::null_mut(),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }

    fn clamp_existing_window(hwnd: HWND) {
        let mut current = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut current) } == 0 {
            return;
        }
        let width = current.right.saturating_sub(current.left);
        let height = current.bottom.saturating_sub(current.top);
        let center = POINT {
            x: current.left.saturating_add(width / 2),
            y: current.top.saturating_add(height / 2),
        };
        let origin = POINT {
            x: current.left,
            y: current.top,
        };
        if let Some(area) = WorkArea::nearest(center, hwnd) {
            let target = clamp_window_to_work_area(origin, width, height, &area);
            set_rect(
                hwnd,
                target,
                std::ptr::null_mut(),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn set_rect(hwnd: HWND, rect: RECT, top: HWND, flags: u32) -> bool {
        unsafe {
            SetWindowPos(
                hwnd,
                top,
                rect.left,
                rect.top,
                rect.right.saturating_sub(rect.left),
                rect.bottom.saturating_sub(rect.top),
                flags,
            ) != 0
        }
    }
}

#[cfg(windows)]
pub(crate) use windows::{install, set_enabled};

#[cfg(not(windows))]
pub(crate) fn install(
    _: gpui::WindowHandle<gpui_component::Root>,
    _: gpui::Entity<crate::MiniTrans>,
    _: bool,
    _: &mut gpui::App,
) -> Result<(), String> {
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn set_enabled(_: bool, _: &mut gpui::App) {}
