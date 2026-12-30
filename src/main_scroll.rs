use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, Div, ElementId, HitboxBehavior, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, Window, canvas, div, fill, point,
    prelude::*, px, rgba, size,
};
use gpui_component::InteractiveElementExt as _;

#[derive(Default)]
struct ScrollState {
    handle: ScrollHandle,
    grab: Rc<Cell<Option<Pixels>>>,
}

pub fn vertical(
    id: impl Into<ElementId>,
    content: impl IntoElement,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let id = id.into();
    let state = window.use_keyed_state(id.clone(), cx, |_, _| ScrollState::default());
    let scroll = state.read(cx).handle.clone();
    let grab = state.read(cx).grab.clone();
    let viewport = div()
        .id((id.clone(), "viewport"))
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .lock_scroll_axis()
        .track_scroll(&scroll)
        .child(content);

    let scrollbar = canvas(
        {
            let scroll = scroll.clone();
            let grab = grab.clone();
            move |viewport, window, _| {
                // The preceding viewport has already prepainted and updated this handle.
                let max_offset = scroll.max_offset().y;
                let height = viewport.size.height;
                let width = px(6.).min(viewport.size.width);
                if max_offset <= px(0.) || height <= px(0.) || width <= px(0.) {
                    grab.set(None);
                    return None;
                }

                let track = Bounds {
                    origin: point(viewport.right() - width, viewport.top()),
                    size: size(width, height),
                };
                let thumb_height = (height * (height / (height + max_offset)))
                    .max(px(18.))
                    .min(height);
                let progress = (-scroll.offset().y / max_offset).clamp(0., 1.);
                let thumb = Bounds {
                    origin: point(
                        track.left(),
                        track.top() + (height - thumb_height) * progress,
                    ),
                    size: size(width, thumb_height),
                };
                let hitbox = window.insert_hitbox(track, HitboxBehavior::BlockMouseExceptScroll);
                Some((track, thumb, hitbox, max_offset))
            }
        },
        {
            let scroll = scroll.clone();
            move |_, geometry, window, _| {
                let Some((track, thumb, hitbox, max_offset)) = geometry else {
                    return;
                };
                window.paint_quad(fill(thumb, rgba(0x0000002e)).corner_radii(px(3.)));

                let travel = track.size.height - thumb.size.height;
                if travel <= px(0.) {
                    return;
                }

                let view = window.current_view();
                let scroll_to =
                    move |y: Pixels, grab_offset: Pixels, scroll: &ScrollHandle, cx: &mut App| {
                        let progress = ((y - track.top() - grab_offset) / travel).clamp(0., 1.);
                        let mut offset = scroll.offset();
                        offset.y = -max_offset * progress;
                        scroll.set_offset(offset);
                        cx.notify(view);
                    };

                window.on_mouse_event({
                    let scroll = scroll.clone();
                    let grab = grab.clone();
                    move |event: &MouseDownEvent, phase, window, cx| {
                        if phase.bubble()
                            && event.button == MouseButton::Left
                            && hitbox.is_hovered(window)
                        {
                            if thumb.contains(&event.position) {
                                grab.set(Some(event.position.y - thumb.top()));
                            } else {
                                scroll_to(event.position.y, thumb.size.height / 2., &scroll, cx);
                            }
                            cx.stop_propagation();
                        }
                    }
                });
                window.on_mouse_event({
                    let scroll = scroll.clone();
                    let grab = grab.clone();
                    move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase.bubble()
                            && event.pressed_button == Some(MouseButton::Left)
                            && let Some(grab_offset) = grab.get()
                        {
                            scroll_to(event.position.y, grab_offset, &scroll, cx);
                            cx.stop_propagation();
                        }
                    }
                });
                window.on_mouse_event({
                    let scroll = scroll.clone();
                    let grab = grab.clone();
                    move |event: &MouseUpEvent, phase, _, cx| {
                        if phase.bubble()
                            && event.button == MouseButton::Left
                            && let Some(grab_offset) = grab.take()
                        {
                            scroll_to(event.position.y, grab_offset, &scroll, cx);
                            cx.stop_propagation();
                        }
                    }
                });
            }
        },
    )
    .absolute()
    .inset_0();

    div()
        .relative()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .flex()
        .flex_col()
        .child(gpui_base::ScrollBounce::new(
            (id, "bounce"),
            &scroll,
            viewport,
        ))
        .child(scrollbar)
}
