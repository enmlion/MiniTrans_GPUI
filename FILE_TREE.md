```text
MiniTrans_GPUI/
├── .gitignore
├── assets/
│   ├── minitrans.ico
│   ├── sidebar/
│   │   ├── book-open.svg
│   │   ├── database.svg
│   │   ├── languages.svg
│   │   ├── LICENSE
│   │   ├── message-square-text.svg
│   │   ├── panel-left-close.svg
│   │   ├── panel-left-open.svg
│   │   ├── settings-2.svg
│   │   ├── sliders-horizontal.svg
│   │   └── sparkles.svg
│   ├── tray-icon.ico
│   └── tray-icon.png
├── build.rs
├── Cargo.lock
├── Cargo.toml
├── FILE_TREE.md
├── installer/
│   └── minitrans.iss
├── README.md
├── src/
│   ├── about.rs
│   ├── appearance_motion.rs
│   ├── cache_generation.rs
│   ├── cache_page.rs
│   ├── cache_storage.rs
│   ├── correction_card.rs
│   ├── dictionary.rs
│   ├── dictionary_composer.rs
│   ├── dictionary_manager.rs
│   ├── explanation_cache.rs
│   ├── expression_correction.rs
│   ├── lookup_counts.rs
│   ├── main.rs
│   ├── main_scroll.rs
│   ├── main_window_icon.rs
│   ├── mini_mode.rs
│   ├── mini_window.rs
│   ├── model_client.rs
│   ├── query_routing.rs
│   ├── selection.rs
│   ├── selection_translation.rs
│   ├── selection_windows.rs
│   ├── sentence_tools.rs
│   ├── sentence_tool_view.rs
│   ├── settings_store.rs
│   ├── sidebar.rs
│   ├── single_instance.rs
│   ├── speech_playback.rs
│   ├── speech_wave.rs
│   ├── tray.rs
│   ├── tts.rs
│   ├── update_check/
│   │   └── download.rs
│   ├── update_check.rs
│   └── update_install.rs
├── TECHNICAL.md
└── vendor/
    ├── gpui-base/
    │   ├── Cargo.toml
    │   ├── LICENSE-APACHE
    │   ├── README.md
    │   └── src/
    │       ├── a11y_cache.rs
    │       ├── a11y_disabled.rs
    │       ├── accordion.rs
    │       ├── actions.rs
    │       ├── alert_dialog.rs
    │       ├── animation.rs
    │       ├── async_util.rs
    │       ├── auto_scroll.rs
    │       ├── avatar.rs
    │       ├── beyond_window.rs
    │       ├── button.rs
    │       ├── calendar.rs
    │       ├── checkbox.rs
    │       ├── collapsible.rs
    │       ├── color_picker.rs
    │       ├── combobox.rs
    │       ├── component_traits.rs
    │       ├── date_picker.rs
    │       ├── dialog.rs
    │       ├── dock/
    │       │   ├── active.rs
    │       │   ├── dock_area.rs
    │       │   ├── dock_placement.rs
    │       │   ├── drag.rs
    │       │   ├── fixtures/
    │       │   │   ├── bare_tab_panel_root.json
    │       │   │   ├── layout.json
    │       │   │   ├── legacy_empty_stack_panel.json
    │       │   │   ├── legacy_empty_tab_group.json
    │       │   │   ├── nested_splits.json
    │       │   │   ├── placeholder_wrapped_empty_stack.json
    │       │   │   ├── unregistered_panel.json
    │       │   │   └── zero_size_sentinel.json
    │       │   ├── layout/
    │       │   │   ├── builder.rs
    │       │   │   ├── edit.rs
    │       │   │   ├── mod.rs
    │       │   │   ├── node.rs
    │       │   │   ├── normalize.rs
    │       │   │   └── tree.rs
    │       │   ├── mod.rs
    │       │   ├── panel.rs
    │       │   ├── registry.rs
    │       │   ├── state.rs
    │       │   ├── state_convert.rs
    │       │   ├── tab_group.rs
    │       │   └── test_support.rs
    │       ├── element_ext.rs
    │       ├── event.rs
    │       ├── focus_trap.rs
    │       ├── geometry.rs
    │       ├── global_state.rs
    │       ├── grid_layout/
    │       │   ├── grid_layout.rs
    │       │   ├── layout.rs
    │       │   ├── mod.rs
    │       │   └── state.rs
    │       ├── history.rs
    │       ├── hover_card.rs
    │       ├── index_path.rs
    │       ├── input/
    │       │   ├── base/
    │       │   │   ├── a11y_text.rs
    │       │   │   ├── blink_cursor.rs
    │       │   │   ├── change.rs
    │       │   │   ├── cursor.rs
    │       │   │   ├── diagnostic_tests.rs
    │       │   │   ├── element.rs
    │       │   │   ├── inline_tokens.rs
    │       │   │   ├── kind.rs
    │       │   │   ├── layout.rs
    │       │   │   ├── long_lines.rs
    │       │   │   ├── mask_pattern.rs
    │       │   │   ├── mod.rs
    │       │   │   ├── mode.rs
    │       │   │   ├── movement.rs
    │       │   │   ├── native.rs
    │       │   │   ├── rope_ext.rs
    │       │   │   ├── selection.rs
    │       │   │   ├── spelling.rs
    │       │   │   ├── state.rs
    │       │   │   ├── tab_stops.rs
    │       │   │   ├── token_presentation.rs
    │       │   │   ├── touch.rs
    │       │   │   └── undo_manager.rs
    │       │   ├── editor/
    │       │   │   ├── auto_close.rs
    │       │   │   ├── decorations.rs
    │       │   │   ├── diagnostics.rs
    │       │   │   ├── display_map/
    │       │   │   │   ├── bidi_caret.rs
    │       │   │   │   ├── cell_index.rs
    │       │   │   │   ├── display_map.rs
    │       │   │   │   ├── folding.rs
    │       │   │   │   ├── fold_map.rs
    │       │   │   │   ├── inline_line.rs
    │       │   │   │   ├── mod.rs
    │       │   │   │   ├── README.md
    │       │   │   │   ├── spacer_map.rs
    │       │   │   │   ├── text_wrapper/
    │       │   │   │   │   ├── char_widths/
    │       │   │   │   │   │   └── tests.rs
    │       │   │   │   │   ├── char_widths.rs
    │       │   │   │   │   ├── measurements.rs
    │       │   │   │   │   ├── monospace/
    │       │   │   │   │   │   └── tests.rs
    │       │   │   │   │   ├── monospace.rs
    │       │   │   │   │   ├── wrap_width/
    │       │   │   │   │   │   └── tests.rs
    │       │   │   │   │   └── wrap_width.rs
    │       │   │   │   ├── text_wrapper.rs
    │       │   │   │   └── wrap_map.rs
    │       │   │   ├── highlighting.rs
    │       │   │   ├── indent.rs
    │       │   │   ├── indent_guides.rs
    │       │   │   ├── language.rs
    │       │   │   ├── language_config.rs
    │       │   │   ├── line_decorations.rs
    │       │   │   ├── lsp/
    │       │   │   │   ├── code_actions.rs
    │       │   │   │   ├── completions.rs
    │       │   │   │   ├── definitions.rs
    │       │   │   │   ├── document_colors.rs
    │       │   │   │   ├── hover.rs
    │       │   │   │   ├── inlay_hints.rs
    │       │   │   │   ├── mod.rs
    │       │   │   │   ├── overlay.rs
    │       │   │   │   ├── pointer_modifiers.rs
    │       │   │   │   └── semantic_tokens.rs
    │       │   │   ├── mod.rs
    │       │   │   ├── search.rs
    │       │   │   └── spacers.rs
    │       │   ├── input/
    │       │   │   └── mod.rs
    │       │   ├── mod.rs
    │       │   ├── README.md
    │       │   ├── scrollbar_presentation.rs
    │       │   ├── task_window.rs
    │       │   └── textarea/
    │       │       └── mod.rs
    │       ├── layout_direction.rs
    │       ├── lib.rs
    │       ├── link.rs
    │       ├── list_settings.rs
    │       ├── macos_accessibility.rs
    │       ├── measure.rs
    │       ├── motion/
    │       │   ├── easing.rs
    │       │   ├── keyframes.rs
    │       │   ├── presence.rs
    │       │   ├── reveal.rs
    │       │   ├── sequence.rs
    │       │   ├── stagger.rs
    │       │   └── timing.rs
    │       ├── motion.rs
    │       ├── nav_stack.rs
    │       ├── number_input.rs
    │       ├── observe.rs
    │       ├── otp_input.rs
    │       ├── overscroll.rs
    │       ├── pagination.rs
    │       ├── plot/
    │       │   ├── appear.rs
    │       │   ├── axis.rs
    │       │   ├── element.rs
    │       │   ├── grid.rs
    │       │   ├── hover.rs
    │       │   ├── label.rs
    │       │   ├── mod.rs
    │       │   ├── path_cache.rs
    │       │   ├── scale/
    │       │   │   ├── band.rs
    │       │   │   ├── linear.rs
    │       │   │   ├── ordinal.rs
    │       │   │   ├── point.rs
    │       │   │   └── sealed.rs
    │       │   ├── scale.rs
    │       │   ├── shape/
    │       │   │   ├── arc.rs
    │       │   │   ├── area.rs
    │       │   │   ├── bar.rs
    │       │   │   ├── line.rs
    │       │   │   ├── pie.rs
    │       │   │   ├── radial_line.rs
    │       │   │   ├── sankey.rs
    │       │   │   └── stack.rs
    │       │   └── shape.rs
    │       ├── popover.rs
    │       ├── popup.rs
    │       ├── positioner.rs
    │       ├── progress.rs
    │       ├── questionnaire/
    │       │   ├── control.rs
    │       │   ├── keyboard.rs
    │       │   ├── mod.rs
    │       │   ├── state.rs
    │       │   └── types.rs
    │       ├── radio.rs
    │       ├── radio_group.rs
    │       ├── reduce_motion.rs
    │       ├── resizable/
    │       │   ├── mod.rs
    │       │   ├── panel.rs
    │       │   └── resize_handle.rs
    │       ├── reveal_tab_focus.rs
    │       ├── root.rs
    │       ├── scrollable_mask.rs
    │       ├── scrollbar.rs
    │       ├── scroll_bounce.rs
    │       ├── select.rs
    │       ├── selectable_text.rs
    │       ├── selection/
    │       │   ├── mod.rs
    │       │   └── range_set.rs
    │       ├── sheet.rs
    │       ├── slider.rs
    │       ├── state_style.rs
    │       ├── styled.rs
    │       ├── switch.rs
    │       ├── table.rs
    │       ├── tabs.rs
    │       ├── test_support.rs
    │       ├── text/
    │       │   ├── block_surface_tests.rs
    │       │   ├── caret.rs
    │       │   ├── document.rs
    │       │   ├── editor_host.rs
    │       │   ├── editor_seam.rs
    │       │   ├── format/
    │       │   │   ├── html.rs
    │       │   │   ├── html5minify/
    │       │   │   │   └── mod.rs
    │       │   │   ├── markdown.rs
    │       │   │   └── mod.rs
    │       │   ├── hit_test.rs
    │       │   ├── inline/
    │       │   │   └── selection_paint.rs
    │       │   ├── inline.rs
    │       │   ├── inline_element.rs
    │       │   ├── inline_flow.rs
    │       │   ├── inline_object.rs
    │       │   ├── inline_virtual_tests.rs
    │       │   ├── markdown_ext.rs
    │       │   ├── mod.rs
    │       │   ├── node.rs
    │       │   ├── range_highlight.rs
    │       │   ├── selection.rs
    │       │   ├── selection_adapter.rs
    │       │   ├── state.rs
    │       │   ├── stream_fade.rs
    │       │   ├── style.rs
    │       │   ├── text_view.rs
    │       │   └── utils.rs
    │       ├── text_boundary.rs
    │       ├── text_selection.rs
    │       ├── theme.rs
    │       ├── theme_tokens.rs
    │       ├── time_field.rs
    │       ├── toast.rs
    │       ├── toggle.rs
    │       ├── toggle_group.rs
    │       ├── toolbar.rs
    │       ├── tooltip.rs
    │       ├── touch_selection.rs
    │       ├── tree.rs
    │       ├── undo_history.rs
    │       ├── value_mapping.rs
    │       └── virtual_list.rs
    ├── gpui_renderer_d3d11/
    │   ├── build.rs
    │   ├── Cargo.toml
    │   ├── LICENSE-APACHE
    │   └── src/
    │       ├── directx_atlas.rs
    │       ├── directx_devices.rs
    │       ├── directx_renderer.rs
    │       ├── gpui_renderer_d3d11.rs
    │       └── shaders.hlsl
    └── gpui-component/
        ├── .cargo-ok
        ├── .cargo_vcs_info.json
        ├── build.rs
        ├── Cargo.lock
        ├── Cargo.toml
        ├── Cargo.toml.orig
        ├── LICENSE-APACHE
        ├── locales/
        │   └── ui.yml
        ├── README.md
        ├── src/
        │   ├── accordion.rs
        │   ├── alert.rs
        │   ├── attachment.rs
        │   ├── avatar/
        │   │   ├── avatar.rs
        │   │   ├── avatar_group.rs
        │   │   └── mod.rs
        │   ├── badge.rs
        │   ├── beyond_window.rs
        │   ├── breadcrumb.rs
        │   ├── bubble.rs
        │   ├── button/
        │   │   ├── button.rs
        │   │   ├── button_group.rs
        │   │   ├── button_icon.rs
        │   │   ├── dropdown_button.rs
        │   │   ├── mod.rs
        │   │   └── toggle.rs
        │   ├── carousel/
        │   │   ├── carousel.rs
        │   │   ├── mod.rs
        │   │   ├── scroll_mask.rs
        │   │   └── state.rs
        │   ├── chart/
        │   │   ├── area_chart.rs
        │   │   ├── bar_chart.rs
        │   │   ├── candlestick_chart.rs
        │   │   ├── line_chart.rs
        │   │   ├── mod.rs
        │   │   ├── pie_chart.rs
        │   │   ├── radar_chart.rs
        │   │   └── sankey_chart.rs
        │   ├── checkbox.rs
        │   ├── clipboard.rs
        │   ├── collapsible.rs
        │   ├── color_picker.rs
        │   ├── combobox.rs
        │   ├── command/
        │   │   ├── command.rs
        │   │   ├── item.rs
        │   │   ├── mod.rs
        │   │   └── state.rs
        │   ├── component_traits.rs
        │   ├── description_list.rs
        │   ├── dialog/
        │   │   ├── alert_dialog.rs
        │   │   ├── content.rs
        │   │   ├── description.rs
        │   │   ├── dialog.rs
        │   │   ├── dispatch_anchor.rs
        │   │   ├── entrance.rs
        │   │   ├── footer.rs
        │   │   ├── header.rs
        │   │   ├── mod.rs
        │   │   └── title.rs
        │   ├── diff/
        │   │   ├── conflict.rs
        │   │   ├── copy_tests.rs
        │   │   ├── decoration.rs
        │   │   ├── decoration_tests.rs
        │   │   ├── document.rs
        │   │   ├── header_tests.rs
        │   │   ├── mod.rs
        │   │   ├── newline_tests.rs
        │   │   ├── parser.rs
        │   │   ├── parser_tests.rs
        │   │   ├── pointer_tests.rs
        │   │   ├── presentation.rs
        │   │   ├── review_tests.rs
        │   │   ├── scroll_tests.rs
        │   │   ├── selection.rs
        │   │   ├── selection_tests.rs
        │   │   ├── state.rs
        │   │   └── tests.rs
        │   ├── dock/
        │   │   ├── dock.rs
        │   │   ├── invalid_panel.rs
        │   │   ├── mod.rs
        │   │   ├── panel.rs
        │   │   ├── tab_panel.rs
        │   │   └── test_support.rs
        │   ├── element_ext.rs
        │   ├── empty.rs
        │   ├── form/
        │   │   ├── field.rs
        │   │   ├── form.rs
        │   │   ├── mod.rs
        │   │   └── tests.rs
        │   ├── global_state.rs
        │   ├── grid_layout.rs
        │   ├── group_box.rs
        │   ├── highlighter/
        │   │   ├── diagnostic_styles.rs
        │   │   ├── highlighter.rs
        │   │   ├── input_adapter.rs
        │   │   ├── languages/
        │   │   │   ├── go/
        │   │   │   │   └── highlights.scm
        │   │   │   ├── html/
        │   │   │   │   ├── highlights.scm
        │   │   │   │   └── injections.scm
        │   │   │   ├── javascript/
        │   │   │   │   ├── highlights.scm
        │   │   │   │   └── injections.scm
        │   │   │   ├── json/
        │   │   │   │   └── highlights.scm
        │   │   │   ├── kotlin/
        │   │   │   │   └── highlights.scm
        │   │   │   ├── lua/
        │   │   │   │   └── highlights.scm
        │   │   │   ├── markdown/
        │   │   │   │   ├── highlights.scm
        │   │   │   │   └── injections.scm
        │   │   │   ├── markdown_inline/
        │   │   │   │   └── highlights.scm
        │   │   │   ├── php/
        │   │   │   │   └── injections.scm
        │   │   │   ├── proto/
        │   │   │   │   └── highlights.scm
        │   │   │   ├── rust/
        │   │   │   │   ├── highlights.scm
        │   │   │   │   ├── injections.scm
        │   │   │   │   └── README.md
        │   │   │   ├── typescript/
        │   │   │   │   └── highlights.scm
        │   │   │   └── zig/
        │   │   │       ├── highlights.scm
        │   │   │       └── injections.scm
        │   │   ├── languages.rs
        │   │   ├── language_name.rs
        │   │   ├── mod.rs
        │   │   ├── registry.rs
        │   │   ├── syntect_backend.rs
        │   │   └── wasm_stub.rs
        │   ├── history.rs
        │   ├── hover_card.rs
        │   ├── icon.rs
        │   ├── index_path.rs
        │   ├── input/
        │   │   ├── clear_button.rs
        │   │   ├── content_type.rs
        │   │   ├── editor.rs
        │   │   ├── group/
        │   │   │   ├── button_element.rs
        │   │   │   └── tests.rs
        │   │   ├── group.rs
        │   │   ├── gutter_style.rs
        │   │   ├── input.rs
        │   │   ├── language_config.rs
        │   │   ├── list_popup.rs
        │   │   ├── mod.rs
        │   │   ├── number_input.rs
        │   │   ├── otp_input.rs
        │   │   ├── overlay.rs
        │   │   ├── popovers/
        │   │   │   ├── caret_anchored.rs
        │   │   │   ├── code_action_menu.rs
        │   │   │   ├── completion_menu.rs
        │   │   │   ├── diagnostic_popover.rs
        │   │   │   ├── hover_popover.rs
        │   │   │   └── mod.rs
        │   │   ├── search.rs
        │   │   ├── state.rs
        │   │   ├── syntax_context.rs
        │   │   ├── textarea.rs
        │   │   └── token.rs
        │   ├── inspector.rs
        │   ├── kbd.rs
        │   ├── label.rs
        │   ├── lib.rs
        │   ├── link.rs
        │   ├── list/
        │   │   ├── cache.rs
        │   │   ├── delegate.rs
        │   │   ├── list.rs
        │   │   ├── list_item.rs
        │   │   ├── loading.rs
        │   │   ├── mod.rs
        │   │   └── separator_item.rs
        │   ├── live_region.rs
        │   ├── marker.rs
        │   ├── menu/
        │   │   ├── app_menu_bar.rs
        │   │   ├── context_menu.rs
        │   │   ├── dropdown_menu.rs
        │   │   ├── menu_item.rs
        │   │   ├── mod.rs
        │   │   └── popup_menu.rs
        │   ├── message.rs
        │   ├── message_scroller.rs
        │   ├── native_menu/
        │   │   ├── fallback.rs
        │   │   ├── macos.rs
        │   │   ├── mod.rs
        │   │   └── windows.rs
        │   ├── notification.rs
        │   ├── pagination.rs
        │   ├── plot/
        │   │   ├── mod.rs
        │   │   └── tooltip.rs
        │   ├── popover.rs
        │   ├── progress/
        │   │   ├── mod.rs
        │   │   ├── progress.rs
        │   │   └── progress_circle.rs
        │   ├── questionnaire/
        │   │   ├── components.rs
        │   │   └── mod.rs
        │   ├── radio.rs
        │   ├── rating.rs
        │   ├── resizable.rs
        │   ├── root.rs
        │   ├── scroll/
        │   │   ├── mod.rs
        │   │   └── scrollable.rs
        │   ├── searchable_list/
        │   │   ├── adapter.rs
        │   │   ├── change.rs
        │   │   ├── delegate.rs
        │   │   ├── item.rs
        │   │   ├── state.rs
        │   │   └── vec.rs
        │   ├── searchable_list.rs
        │   ├── select.rs
        │   ├── separator.rs
        │   ├── setting/
        │   │   ├── fields/
        │   │   │   ├── bool.rs
        │   │   │   ├── dropdown.rs
        │   │   │   ├── element.rs
        │   │   │   ├── mod.rs
        │   │   │   ├── number.rs
        │   │   │   └── string.rs
        │   │   ├── group.rs
        │   │   ├── item.rs
        │   │   ├── mod.rs
        │   │   ├── page.rs
        │   │   ├── reveal.rs
        │   │   ├── settings.rs
        │   │   └── tests.rs
        │   ├── sheet.rs
        │   ├── shimmer.rs
        │   ├── sidebar/
        │   │   ├── footer.rs
        │   │   ├── group.rs
        │   │   ├── header.rs
        │   │   ├── menu.rs
        │   │   └── mod.rs
        │   ├── sizing.rs
        │   ├── skeleton.rs
        │   ├── slider.rs
        │   ├── speech/
        │   │   ├── button.rs
        │   │   ├── indicator.rs
        │   │   ├── level.rs
        │   │   ├── microphone.rs
        │   │   ├── mod.rs
        │   │   ├── recognizer.rs
        │   │   ├── state.rs
        │   │   ├── surface.rs
        │   │   ├── system/
        │   │   │   ├── macos.rs
        │   │   │   ├── mod.rs
        │   │   │   ├── unsupported.rs
        │   │   │   └── winrt.rs
        │   │   └── waveform.rs
        │   ├── spinner.rs
        │   ├── status_bar.rs
        │   ├── stepper/
        │   │   ├── item.rs
        │   │   ├── mod.rs
        │   │   ├── stepper.rs
        │   │   ├── tests.rs
        │   │   └── trigger.rs
        │   ├── styled.rs
        │   ├── switch.rs
        │   ├── tab/
        │   │   ├── mod.rs
        │   │   ├── tab.rs
        │   │   └── tab_bar.rs
        │   ├── table/
        │   │   ├── column.rs
        │   │   ├── data_table.rs
        │   │   ├── delegate.rs
        │   │   ├── loading.rs
        │   │   ├── mod.rs
        │   │   ├── state.rs
        │   │   ├── stripe_fill.rs
        │   │   └── table.rs
        │   ├── tag.rs
        │   ├── text/
        │   │   ├── compat.rs
        │   │   ├── frontmatter.rs
        │   │   ├── mod.rs
        │   │   ├── style.rs
        │   │   └── window_selection.rs
        │   ├── theme/
        │   │   ├── color.rs
        │   │   ├── default-colors.json
        │   │   ├── default-theme.json
        │   │   ├── mod.rs
        │   │   ├── mono_font.rs
        │   │   ├── motion.rs
        │   │   ├── registry.rs
        │   │   ├── schema.rs
        │   │   ├── system_font.rs
        │   │   └── theme_color.rs
        │   ├── time/
        │   │   ├── calendar.rs
        │   │   ├── date_picker.rs
        │   │   ├── mod.rs
        │   │   └── time_field.rs
        │   ├── title_bar.rs
        │   ├── toolbar.rs
        │   ├── tooltip.rs
        │   ├── touch_selection/
        │   │   ├── edit_menu.rs
        │   │   ├── handle.rs
        │   │   ├── mod.rs
        │   │   └── window_overlay.rs
        │   ├── tree.rs
        │   ├── virtual_list.rs
        │   ├── window_border.rs
        │   └── window_ext.rs
        └── tests/
            ├── alert_a11y.rs
            ├── candlestick_bench.rs
            ├── combobox_editor_semantics.rs
            ├── command_bench.rs
            ├── integration/
            │   ├── accent_fill_rows.rs
            │   ├── base_compat.rs
            │   ├── controlled_change_callbacks.rs
            │   ├── legacy_button_compat.rs
            │   ├── legacy_controls_compat.rs
            │   ├── legacy_language_config_compat.rs
            │   ├── main.rs
            │   ├── table_dump_range.rs
            │   ├── table_fit_column.rs
            │   └── theme_compat.rs
            └── table_bench.rs
```
