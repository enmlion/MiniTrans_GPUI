use std::{f32::consts::TAU, time::Duration};

use gpui::{Animation, AnimationExt, AnyElement, IntoElement, Styled, rgb};
use gpui_component::{Icon, button::Button};

const FRAME_COUNT: usize = 18;

// GPUI caches SVGs by content. Reuse a fixed cycle across both windows.
thread_local! {
    static FRAMES: [Icon; FRAME_COUNT] = std::array::from_fn(wave_icon);
}

fn wave_icon(frame: usize) -> Icon {
    let phase = frame as f32 / FRAME_COUNT as f32;
    let bar = |x: u8, offset: f32, base: f32| {
        let radius = base + 2.5 * ((phase - offset) * TAU).cos();
        format!("M{x} {:.2}V{:.2}", 12.0 - radius, 12.0 + radius)
    };
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="{} {} {}" stroke="black" stroke-width="3" stroke-linecap="round"/></svg>"#,
        bar(5, -0.22, 4.5),
        bar(12, 0.0, 6.5),
        bar(19, 0.22, 4.5),
    );
    Icon::default()
        .data(svg.as_bytes())
        .text_color(rgb(0x007aff))
}

fn with_wave(button: Button, progress: f32) -> Button {
    let index = (progress * FRAME_COUNT as f32).round() as usize % FRAME_COUNT;
    FRAMES.with(|frames| button.icon(frames[index].clone()))
}

pub(crate) fn render(
    button: Button,
    id: &'static str,
    playing: bool,
    motion_level: usize,
) -> AnyElement {
    if !playing {
        return button.into_any_element();
    }
    if motion_level == 0 {
        return with_wave(button, 0.0).into_any_element();
    }
    button
        .with_animation(
            (id, 0_usize),
            Animation::new(Duration::from_millis(900))
                .repeat_synced()
                .with_steps(FRAME_COUNT),
            with_wave,
        )
        .into_any_element()
}
