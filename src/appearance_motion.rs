use std::{panic::Location, sync::OnceLock, time::Duration};

use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, ContentMask, Div, Element, ElementId, Font,
    FontFallbacks, GlobalElementId, Hsla, InspectorElementId, InteractiveElement, IntoElement,
    LayoutId, ParentElement, Pixels, Styled, Window, div, font, linear_color_stop, linear_gradient,
    point, px, relative, rgb, size,
};
use gpui_component::StyledExt;

const SYSTEM_UI: &str = ".SystemUIFont";
const FONT_STACKS: [&[&str]; 6] = [
    &[
        "HarmonyOS Sans SC",
        "HarmonyOS Sans",
        "Microsoft YaHei UI",
        SYSTEM_UI,
    ],
    &[SYSTEM_UI, "Microsoft YaHei UI"],
    &["Microsoft YaHei UI", "Microsoft YaHei", SYSTEM_UI],
    &[
        "PingFang SC",
        "Noto Sans SC",
        "Microsoft YaHei UI",
        SYSTEM_UI,
    ],
    &[
        "Georgia",
        "Noto Serif SC",
        "SimSun",
        "Times New Roman",
        SYSTEM_UI,
    ],
    &[
        "Cascadia Code",
        "Consolas",
        "Microsoft YaHei UI",
        "Courier New",
        SYSTEM_UI,
    ],
];

pub fn reading_font(family: usize, cx: &App) -> Font {
    static FONTS: OnceLock<[Font; FONT_STACKS.len()]> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        #[cfg(target_os = "windows")]
        register_harmony(cx);
        let installed = cx.text_system().all_font_names();
        FONT_STACKS.map(|stack| {
            let mut available = stack.iter().filter_map(|&family| {
                if family == SYSTEM_UI {
                    Some(SYSTEM_UI)
                } else {
                    installed.iter().find_map(|name| {
                        (name.eq_ignore_ascii_case(family)
                            || localized_family(family) == Some(name.as_str()))
                        .then_some(name.as_str())
                    })
                }
            });
            let mut font = font(available.next().unwrap_or(SYSTEM_UI).to_owned());
            let fallbacks: Vec<_> = available
                .filter(|name| *name != SYSTEM_UI)
                .map(str::to_owned)
                .collect();
            if !fallbacks.is_empty() {
                font.fallbacks = Some(FontFallbacks::from_fonts(fallbacks));
            }
            font
        })
    });
    fonts.get(family).unwrap_or(&fonts[0]).clone()
}

fn localized_family(family: &str) -> Option<&'static str> {
    match family {
        "Microsoft YaHei UI" => Some("微软雅黑 UI"),
        "Microsoft YaHei" => Some("微软雅黑"),
        "PingFang SC" => Some("苹方-简"),
        "Noto Sans SC" => Some("思源黑体"),
        "Noto Serif SC" => Some("思源宋体"),
        "SimSun" => Some("宋体"),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
fn register_harmony(cx: &App) {
    use std::{borrow::Cow, path::PathBuf};

    // DirectWrite's in-memory loader borrows these buffers for its custom collection.
    static HARMONY_DATA: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    let fonts = HARMONY_DATA.get_or_init(|| {
        let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") else {
            return Vec::new();
        };
        let font_dir = PathBuf::from(local_app_data).join("Microsoft/Windows/Fonts");
        [
            "HarmonyOS_Sans_SC_Regular.ttf",
            "HarmonyOS_Sans_SC_Bold.ttf",
        ]
        .into_iter()
        .filter_map(|name| std::fs::read(font_dir.join(name)).ok())
        .collect()
    });
    if !fonts.is_empty() {
        let _ = cx.text_system().add_fonts(
            fonts
                .iter()
                .map(|data| Cow::Borrowed(data.as_slice()))
                .collect(),
        );
    }
}

#[derive(Clone, Copy)]
struct MotionProfile {
    reveal_ms: [u64; 5],
    scramble_frame_ms: u64,
    decode_ms: u64,
    glide_ms: u64,
    shimmer_ms: u64,
    dots_ms: u64,
    label_ms: u64,
    gentle: bool,
}

impl MotionProfile {
    // The old stylesheet sets independent timings for each effect and level.
    fn for_level(level: usize) -> Option<Self> {
        let profile = match level {
            0 => return None,
            1 => Self {
                reveal_ms: [430, 380, 560, 430, 390],
                scramble_frame_ms: 45,
                decode_ms: 2400,
                glide_ms: 3200,
                shimmer_ms: 4200,
                dots_ms: 2800,
                label_ms: 2400,
                gentle: true,
            },
            3 => Self {
                reveal_ms: [650, 550, 800, 550, 500],
                scramble_frame_ms: 60,
                decode_ms: 900,
                glide_ms: 1600,
                shimmer_ms: 1300,
                dots_ms: 700,
                label_ms: 1300,
                gentle: false,
            },
            _ => Self {
                reveal_ms: [570, 480, 700, 500, 450],
                scramble_frame_ms: 50,
                decode_ms: 1100,
                glide_ms: 1600,
                shimmer_ms: 2000,
                dots_ms: 900,
                label_ms: 2000,
                gentle: false,
            },
        };
        Some(profile)
    }

    fn reveal_duration(self, style: usize) -> Duration {
        Duration::from_millis(
            self.reveal_ms
                .get(style)
                .copied()
                .unwrap_or(self.reveal_ms[0]),
        )
    }
}

/// Keeps the original layout while clipping or moving the painted content.
struct RevealRegion {
    content: AnyElement,
    visible_fraction: f32,
    offset_y: Pixels,
}

impl Element for RevealRegion {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.content.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_element_offset(point(px(0.), self.offset_y), |window| {
            self.content.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = (self.visible_fraction < 1.).then(|| ContentMask {
            bounds: Bounds {
                origin: bounds.origin,
                size: size(
                    bounds.size.width * self.visible_fraction,
                    bounds.size.height,
                ),
            },
        });
        window.with_content_mask(mask, |window| self.content.paint(window, cx));
    }
}

fn spring_pop(progress: f32) -> f32 {
    let remaining = progress - 1.;
    1. + 2.70158 * remaining.powi(3) + 1.70158 * remaining.powi(2)
}

pub fn reveal(
    content: AnyElement,
    id: ElementId,
    style: usize,
    motion: usize,
    preview: bool,
) -> AnyElement {
    let Some(profile) = MotionProfile::for_level(motion) else {
        return content;
    };
    let animation = Animation::new(profile.reveal_duration(style))
        .with_easing(|progress| 1. - (1. - progress).powi(3));
    RevealRegion {
        content: div().child(content).into_any_element(),
        visible_fraction: 1.,
        offset_y: px(0.),
    }
    .with_animation(id, animation, move |mut region, progress| {
        let (opacity, shift) = match style {
            1 => (0.45 + 0.55 * progress, 0.),
            2 => {
                region.visible_fraction = progress;
                (0.4 + 0.6 * progress, 0.)
            }
            3 => (
                0.45 + 0.55 * progress,
                if preview { 14. } else { 7. } * (1. - progress),
            ),
            4 => (0.5 + 0.5 * progress, 4. * (1. - spring_pop(progress))),
            _ => (progress, if preview { 6. } else { 2. } * (1. - progress)),
        };
        region.offset_y = px(shift);
        region.content = div()
            .opacity(opacity)
            .child(region.content)
            .into_any_element();
        region
    })
    .into_any_element()
}

/// Fades and lifts newly mounted interaction content.
pub fn subtle_reveal(content: AnyElement, id: ElementId, motion: usize) -> AnyElement {
    lift_reveal(content, id, motion, Duration::from_millis(130), false, 0.65)
}

/// Fades and lifts the main page while passing its full size to the page content.
pub fn page_reveal(content: AnyElement, id: ElementId, motion: usize) -> AnyElement {
    lift_reveal(content, id, motion, Duration::from_millis(130), true, 0.65)
}

/// Transitions a dictionary state change without exposing a fully transparent frame.
/// The longer settle keeps the welcome and result layouts from snapping against each other.
pub fn state_reveal(
    content: AnyElement,
    id: ElementId,
    motion: usize,
    fill: bool,
    start_opacity: f32,
) -> AnyElement {
    lift_reveal(
        content,
        id,
        motion,
        Duration::from_millis(180),
        fill,
        start_opacity,
    )
}

fn lift_reveal(
    content: AnyElement,
    id: ElementId,
    motion: usize,
    duration: Duration,
    fill: bool,
    start_opacity: f32,
) -> AnyElement {
    if MotionProfile::for_level(motion).is_none() {
        return content;
    }

    RevealRegion {
        content: if fill {
            content
        } else {
            div().child(content).into_any_element()
        },
        visible_fraction: 1.,
        offset_y: px(4.),
    }
    .with_animation(
        id,
        Animation::new(duration).with_easing(|progress| 1. - (1. - progress).powi(3)),
        move |mut region, progress| {
            region.offset_y = px(4. * (1. - progress));
            let layer = div().opacity(start_opacity + (1. - start_opacity) * progress);
            let layer = if fill {
                // A percentage-height child needs a definite height at the opacity layer.
                layer.size_full().min_h(px(0.)).flex().flex_col()
            } else {
                layer
            };
            region.content = layer.child(region.content).into_any_element();
            region
        },
    )
    .into_any_element()
}

fn is_han(glyph: char) -> bool {
    matches!(glyph, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

fn scramble_progress(text: &str, progress: f32, frame: usize) -> String {
    const HAN_GLYPHS: [char; 12] = [
        '山', '水', '木', '星', '月', '雨', '光', '雲', '風', '川', '舟', '石',
    ];
    let settled = (text.chars().count() as f32 * progress) as usize;
    text.chars()
        .enumerate()
        .map(|(index, glyph)| {
            if index < settled {
                return glyph;
            }
            let phase = index + frame;
            // Replace Han with full-width Han glyphs so Chinese preview text also decodes.
            match glyph {
                '0'..='9' => {
                    char::from(b'0' + (glyph as usize - b'0' as usize + phase % 9 + 1) as u8 % 10)
                }
                'a'..='z' => {
                    char::from(b'a' + (glyph as usize - b'a' as usize + phase % 25 + 1) as u8 % 26)
                }
                'A'..='Z' => {
                    char::from(b'A' + (glyph as usize - b'A' as usize + phase % 25 + 1) as u8 % 26)
                }
                glyph if is_han(glyph) => {
                    let slot = (glyph as usize + phase) % HAN_GLYPHS.len();
                    if HAN_GLYPHS[slot] == glyph {
                        HAN_GLYPHS[(slot + 1) % HAN_GLYPHS.len()]
                    } else {
                        HAN_GLYPHS[slot]
                    }
                }
                _ => glyph,
            }
        })
        .collect()
}

pub fn scramble_reveal(
    content: AnyElement,
    text: &str,
    id: ElementId,
    motion: usize,
    color: Hsla,
) -> AnyElement {
    let Some(profile) = MotionProfile::for_level(motion) else {
        return content;
    };
    if !text
        .chars()
        .any(|glyph| glyph.is_ascii_alphanumeric() || is_han(glyph))
    {
        return reveal(content, id, 1, motion, false);
    }
    let text = text.to_owned();
    let duration = profile.reveal_duration(1);
    let steps = (duration.as_millis() as usize).div_ceil(profile.scramble_frame_ms as usize);
    div()
        .child(content)
        .with_animation(
            id,
            Animation::new(duration).with_steps(steps),
            move |element, progress| {
                if progress >= 1. {
                    return element;
                }
                let frame = (progress * steps as f32).round() as usize;
                div()
                    .relative()
                    .child(element.opacity(progress.powi(3)))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .overflow_hidden()
                            .text_color(color)
                            .opacity(1. - progress.powi(3))
                            .child(scramble_progress(&text, progress, frame)),
                    )
            },
        )
        .into_any_element()
}

fn loader_label() -> Div {
    div()
        .text_size(px(13.))
        .text_color(rgb(0x85868b))
        .child("正在翻译…")
}

fn loader_animation(millis: u64) -> Animation {
    Animation::new(Duration::from_millis(millis))
        .repeat()
        .with_max_fps(24.)
}

fn wave(phase: f32) -> f32 {
    (1. - (phase * std::f32::consts::TAU).cos()) * 0.5
}

fn animated_loader_label(profile: MotionProfile) -> impl IntoElement {
    loader_label().with_animation(
        "translation-loading-label",
        loader_animation(profile.label_ms),
        move |label, phase| label.opacity(0.58 + 0.42 * wave(phase)),
    )
}

fn loader_dots(profile: MotionProfile, bubble: bool) -> impl IntoElement {
    let diameter = if bubble { 5. } else { 4. };
    div()
        .flex()
        .items_center()
        .gap(px(if bubble { 4. } else { 3. }))
        .with_animation(
            "translation-loading-dots",
            loader_animation(profile.dots_ms),
            move |dots, phase| {
                dots.children((0..3).map(|index| {
                    let phase =
                        (phase - index as f32 * 120. / profile.dots_ms as f32).rem_euclid(1.);
                    let pulse = if profile.gentle {
                        wave(phase)
                    } else if phase < 0.6 {
                        wave(phase / 0.6)
                    } else {
                        0.
                    };
                    let lift = if profile.gentle { 0. } else { pulse * 4. };
                    div()
                        .relative()
                        .bottom(px(lift))
                        .w(px(diameter))
                        .h(px(diameter))
                        .rounded_full()
                        .bg(rgb(0x9699a1))
                        .opacity(0.55 + 0.45 * pulse)
                }))
            },
        )
}

fn skeleton(profile: MotionProfile) -> impl IntoElement {
    div().flex().flex_col().gap(px(4.)).w_full().with_animation(
        "translation-loading-skeleton",
        loader_animation(profile.shimmer_ms),
        move |skeleton, phase| {
            skeleton.children([0.85, 0.55].into_iter().enumerate().map(|(index, width)| {
                let phase =
                    (phase - index as f32 * 220. / profile.shimmer_ms as f32).rem_euclid(1.);
                let progress = (phase / 0.55).min(1.);
                let left = -1.1 + 2.2 * progress;
                div()
                    .relative()
                    .w(relative(width))
                    .h(px(10.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(rgb(0xeceef2))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(relative(left))
                            .w(relative(0.75))
                            .bg(linear_gradient(
                                90.,
                                linear_color_stop(gpui::rgba(0xffffff00), 0.),
                                linear_color_stop(gpui::rgba(0xffffffe6), 1.),
                            )),
                    )
            }))
        },
    )
}

fn decode_loader(profile: MotionProfile) -> Div {
    const GLYPHS: [&str; 5] = ["文", "A", "あ", "한", "α"];
    let glyph = div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(25.))
        .h(px(25.))
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(0xdce8fa))
        .bg(rgb(0xf4f8ff))
        .text_color(rgb(0x007aff))
        .text_size(px(14.))
        .font_semibold()
        .with_animation(
            "translation-loading-glyph",
            loader_animation(profile.decode_ms),
            move |glyph, phase| {
                let (index, opacity, lift) = if profile.gentle {
                    (0, 0.58 + 0.42 * wave(phase), 0.)
                } else {
                    let slot = phase * GLYPHS.len() as f32;
                    let progress = (slot.fract() - 0.85).max(0.) / 0.15;
                    (
                        slot.floor() as usize % GLYPHS.len(),
                        1. - progress,
                        3. * progress,
                    )
                };
                glyph.child(
                    div()
                        .relative()
                        .bottom(px(lift))
                        .opacity(opacity)
                        .child(GLYPHS[index]),
                )
            },
        );
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(5.))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(glyph)
                .child(animated_loader_label(profile))
                .child(loader_dots(profile, false)),
        )
        .child(skeleton(profile))
}

fn glide_loader(profile: MotionProfile) -> Div {
    let glide = div()
        .relative()
        .flex()
        .items_center()
        .gap(px(3.))
        .children(
            [3., 4., 5.]
                .into_iter()
                .enumerate()
                .map(|(index, diameter)| {
                    div()
                        .w(px(diameter))
                        .h(px(diameter))
                        .rounded_full()
                        .bg(rgb(0x75aef4))
                        .opacity(0.28 + index as f32 * 0.22)
                }),
        )
        .child(
            div()
                .text_size(px(20.))
                .text_color(rgb(0x007aff))
                .child("➤"),
        )
        .with_animation(
            "translation-loading-glide",
            loader_animation(profile.glide_ms),
            move |glide, phase| {
                let phase = wave(phase);
                let lift = if profile.gentle { 2. } else { 4. } * phase;
                glide.top(px(1. - lift))
            },
        );
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(glide)
        .child(animated_loader_label(profile))
}

pub fn loading(style: usize, motion: usize, id: ElementId) -> AnyElement {
    let canvas = div()
        .id(id)
        .flex()
        .flex_col()
        .justify_center()
        .w_full()
        .min_h(px(56.));
    let Some(profile) = MotionProfile::for_level(motion) else {
        return canvas.child(loader_label()).into_any_element();
    };
    let content = match style {
        0 => decode_loader(profile),
        1 => glide_loader(profile),
        3 => div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(48.))
                    .h(px(30.))
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(0xe1e3e8))
                    .bg(rgb(0xf1f2f5))
                    .child(loader_dots(profile, true)),
            )
            .child(animated_loader_label(profile)),
        _ => div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .child(animated_loader_label(profile))
            .child(skeleton(profile)),
    };
    canvas.child(content).into_any_element()
}
