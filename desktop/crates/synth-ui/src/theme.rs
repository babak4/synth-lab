//! Theme tokens and the egui style built from them (ports `src/ui/theme/theme.css` and the spacing
//! and radii of `src/ui/components/components.css`, plan R4.1).
//!
//! Light and dark palettes carry the same token names as the CSS custom properties. [`apply`]
//! installs a style for each into an [`egui::Context`]; egui then follows the OS theme unless the
//! app sets a preference, like the CSS `prefers-color-scheme` rule. Widgets read their colours with
//! [`palette`]. The later Serum-style restyle (plan R9) changes these tokens, not the widgets.

use egui::{
    Color32, Context, CornerRadius, FontFamily, FontId, Margin, Stroke, Style, TextStyle, Theme, Vec2,
};

/// The colour tokens of one theme, named after the CSS custom properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// `--bg`: the window background.
    pub bg: Color32,
    /// `--surface`: panels, sections and text fields.
    pub surface: Color32,
    /// `--surface-2`: buttons and other raised fills.
    pub surface_2: Color32,
    /// `--border`: outlines; at least 3:1 against `bg` and `surface`.
    pub border: Color32,
    /// `--text`.
    pub text: Color32,
    /// `--text-muted`: control labels.
    pub text_muted: Color32,
    /// `--accent`: the value arc, selected segments, links.
    pub accent: Color32,
    /// `--accent-contrast`: text on `accent`.
    pub accent_contrast: Color32,
    /// `--accent-soft`: hover fills.
    pub accent_soft: Color32,
    /// `--focus`: the keyboard focus ring.
    pub focus: Color32,
    /// `--danger`: error messages.
    pub danger: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// The default theme (`:root` in `theme.css`).
#[expect(clippy::unreadable_literal, reason = "hex colours, as written in theme.css")]
pub const LIGHT: Palette = Palette {
    bg: hex(0xf3f0ea),
    surface: hex(0xfffdf9),
    surface_2: hex(0xebe7df),
    border: hex(0x8a8478),
    text: hex(0x1d1b18),
    text_muted: hex(0x55504a),
    accent: hex(0x0b6e6e),
    accent_contrast: hex(0xffffff),
    accent_soft: hex(0xcfe8e6),
    focus: hex(0x1a4fd6),
    danger: hex(0xb3261e),
};

/// The dark theme (`[data-theme='dark']` in `theme.css`).
#[expect(clippy::unreadable_literal, reason = "hex colours, as written in theme.css")]
pub const DARK: Palette = Palette {
    bg: hex(0x14161a),
    surface: hex(0x1e2126),
    surface_2: hex(0x2a2e35),
    border: hex(0x8a909b),
    text: hex(0xecebe8),
    text_muted: hex(0xa9adb4),
    accent: hex(0x4fd1c5),
    accent_contrast: hex(0x0b1f1d),
    accent_soft: hex(0x20413f),
    focus: hex(0x8fb3ff),
    danger: hex(0xff8a80),
};

impl Palette {
    pub const fn of(theme: Theme) -> &'static Palette {
        match theme {
            Theme::Light => &LIGHT,
            Theme::Dark => &DARK,
        }
    }
}

/// Corner radii in points (`--radius` and the smaller ones in `components.css`).
pub mod radius {
    /// Sections and windows (`--radius`).
    pub const LARGE: u8 = 8;
    /// Segmented groups, selects, buttons.
    pub const MEDIUM: u8 = 6;
    /// The numeric readout.
    pub const SMALL: u8 = 4;
}

/// Spacing steps in points, the gaps and paddings used by `components.css`.
pub mod space {
    pub const XS: f32 = 4.0;
    pub const S: f32 = 6.0;
    pub const M: f32 = 8.0;
    pub const L: f32 = 12.0;
}

/// Font sizes in points: body text, control labels and readouts, and error notes.
pub mod font {
    pub const BODY: f32 = 14.0;
    pub const LABEL: f32 = 12.0;
    pub const SMALL: f32 = 11.0;
    pub const HEADING: f32 = 18.0;
}

/// The on-screen keyboard's colours. Its keys are white and black in both themes, so these are
/// fixed, not tokens; a held key's colour stands out from both kinds of key.
pub mod piano_keys {
    use super::{Color32, hex};

    pub const WHITE: Color32 = hex(0x00fd_fdfb);
    pub const BLACK: Color32 = hex(0x001d_1d1d);
    /// The line round each key.
    pub const EDGE: Color32 = hex(0x0055_504a);
    pub const HELD: Color32 = hex(0x000f_8b8b);
    /// Computer-key letters on a held, a white and a black key.
    pub const HELD_LABEL: Color32 = Color32::BLACK;
    pub const WHITE_LABEL: Color32 = hex(0x0044_4444);
    pub const BLACK_LABEL: Color32 = hex(0x00ee_eeee);
    /// The note name on each white C.
    pub const NOTE_NAME: Color32 = hex(0x006b_6b6b);
}

/// Width of the keyboard focus ring (`outline: 3px solid var(--focus)`).
pub const FOCUS_RING_WIDTH: f32 = 3.0;

/// The palette egui is currently drawing with.
pub fn palette(ctx: &Context) -> &'static Palette {
    Palette::of(ctx.theme())
}

/// Installs the light and dark styles into `ctx`. Call once at start-up.
pub fn apply(ctx: &Context) {
    for theme in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(theme, |style| style_with(style, theme));
    }
}

/// Rewrites `style` with the tokens of `theme`.
pub fn style_with(style: &mut Style, theme: Theme) {
    let p = Palette::of(theme);
    let v = &mut style.visuals;
    *v = match theme {
        Theme::Light => egui::Visuals::light(),
        Theme::Dark => egui::Visuals::dark(),
    };
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(radius::LARGE);
    v.menu_corner_radius = CornerRadius::same(radius::MEDIUM);
    v.extreme_bg_color = p.surface;
    v.faint_bg_color = p.surface_2;
    v.hyperlink_color = p.accent;
    // egui's own weak text is the text colour faded, which is not held to any contrast.
    v.weak_text_color = Some(p.text_muted);
    v.error_fg_color = p.danger;
    v.warn_fg_color = p.danger;
    v.selection.bg_fill = p.accent;
    v.selection.stroke = Stroke::new(1.0, p.accent_contrast);
    v.text_cursor.stroke = Stroke::new(2.0, p.text);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    for (state, fill, stroke) in [
        (&mut w.inactive, p.surface_2, p.border),
        (&mut w.hovered, p.accent_soft, p.accent),
        (&mut w.active, p.accent_soft, p.focus),
        (&mut w.open, p.surface_2, p.accent),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, stroke);
        state.fg_stroke = Stroke::new(1.0, p.text);
        state.corner_radius = CornerRadius::same(radius::MEDIUM);
    }

    let s = &mut style.spacing;
    s.item_spacing = Vec2::new(space::M, space::XS);
    s.button_padding = Vec2::new(space::M, space::XS);
    s.window_margin = Margin::same(space::L as i8);
    s.interact_size.y = 20.0;

    style.text_styles = [
        (TextStyle::Heading, FontId::new(font::HEADING, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(font::BODY, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(font::BODY, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(font::SMALL, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(font::LABEL, FontFamily::Monospace)),
    ]
    .into();
}

/// WCAG 2.2 relative luminance of an sRGB colour.
pub fn luminance(c: Color32) -> f64 {
    let channel = |v: u8| {
        let c = f64::from(v) / 255.0;
        if c <= 0.039_28 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// WCAG contrast ratio between two colours, from 1 to 21.
pub fn contrast(a: Color32, b: Color32) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    //! Ports `src/ui/theme/theme.test.ts`.
    use super::*;

    #[test]
    fn text_pairs_meet_aa_in_both_themes() {
        for (name, p) in [("light", LIGHT), ("dark", DARK)] {
            let text = [
                ("text/bg", p.text, p.bg),
                ("text/surface", p.text, p.surface),
                ("text/surface-2", p.text, p.surface_2),
                ("text-muted/surface", p.text_muted, p.surface),
                ("text-muted/bg", p.text_muted, p.bg),
                ("text/accent-soft", p.text, p.accent_soft),
                ("accent/surface", p.accent, p.surface),
                ("accent-contrast/accent", p.accent_contrast, p.accent),
                ("danger/surface", p.danger, p.surface),
            ];
            for (pair, fg, bg) in text {
                assert!(contrast(fg, bg) >= 4.5, "{name} {pair}: {:.2}", contrast(fg, bg));
            }
            let graphical = [
                ("focus/surface", p.focus, p.surface),
                ("focus/bg", p.focus, p.bg),
                ("border/surface", p.border, p.surface),
                ("border/bg", p.border, p.bg),
            ];
            for (pair, fg, bg) in graphical {
                assert!(contrast(fg, bg) >= 3.0, "{name} {pair}: {:.2}", contrast(fg, bg));
            }
        }
    }

    /// WCAG 2.1 SC 1.4.3 for the text the desktop app puts on fills the JS app does not use.
    #[test]
    fn text_meets_aa_on_every_fill_it_is_drawn_on() {
        for (name, p) in [("light", LIGHT), ("dark", DARK)] {
            let fills = [
                ("bg", p.bg),
                ("surface", p.surface),
                ("surface-2", p.surface_2),
                ("accent-soft", p.accent_soft),
            ];
            let text =
                [("text", p.text), ("text-muted", p.text_muted), ("accent", p.accent), ("danger", p.danger)];
            for (fill, bg) in fills {
                for (ink, fg) in text {
                    assert!(contrast(fg, bg) >= 4.5, "{name} {ink}/{fill}: {:.2}", contrast(fg, bg));
                }
            }
            // The lit clip indicator.
            assert!(contrast(p.accent_contrast, p.danger) >= 4.5, "{name} accent-contrast/danger");
        }
    }

    /// WCAG 2.1 SC 1.4.11: the non-text parts that carry state.
    #[test]
    fn state_carrying_parts_meet_three_to_one() {
        for (name, p) in [("light", LIGHT), ("dark", DARK)] {
            let pairs = [
                // The focus ring, on anything it can be drawn over.
                ("focus/bg", p.focus, p.bg),
                ("focus/surface", p.focus, p.surface),
                ("focus/surface-2", p.focus, p.surface_2),
                ("focus/accent-soft", p.focus, p.accent_soft),
                // The knob's value arc and the slider's handle, on their section.
                ("arc/surface", p.accent, p.surface),
                ("arc/bg", p.accent, p.bg),
                // The knob's pointer, on the dial.
                ("pointer/dial", p.text, p.surface_2),
                // A toggle's lamp, lit and hollow, on the pill at rest and under the pointer.
                ("lamp on/surface-2", p.accent, p.surface_2),
                ("lamp on/accent-soft", p.accent, p.accent_soft),
                ("lamp off/surface-2", p.text_muted, p.surface_2),
                ("lamp off/accent-soft", p.text_muted, p.accent_soft),
                // Selected segments, tabs and switch buttons against unselected ones.
                ("selected/surface", p.accent, p.surface),
                ("selected/surface-2", p.accent, p.surface_2),
                // The level meter and its hot colour.
                ("meter/track", p.accent, p.surface_2),
                ("meter hot/track", p.danger, p.surface_2),
            ];
            for (pair, fg, bg) in pairs {
                assert!(contrast(fg, bg) >= 3.0, "{name} {pair}: {:.2}", contrast(fg, bg));
            }
        }
    }

    #[test]
    fn piano_keys_show_their_state_and_their_labels() {
        use piano_keys as k;
        assert!(contrast(k::HELD, k::WHITE) >= 3.0);
        assert!(contrast(k::HELD, k::BLACK) >= 3.0);
        assert!(contrast(k::EDGE, k::WHITE) >= 3.0);
        for (pair, fg, bg) in [
            ("held", k::HELD_LABEL, k::HELD),
            ("white", k::WHITE_LABEL, k::WHITE),
            ("black", k::BLACK_LABEL, k::BLACK),
            ("note name", k::NOTE_NAME, k::WHITE),
        ] {
            assert!(contrast(fg, bg) >= 4.5, "{pair}: {:.2}", contrast(fg, bg));
        }
    }

    #[test]
    fn weak_text_is_the_muted_token() {
        let ctx = Context::default();
        apply(&ctx);
        for (theme, p) in [(Theme::Light, LIGHT), (Theme::Dark, DARK)] {
            assert_eq!(ctx.style_of(theme).visuals.weak_text_color(), p.text_muted);
        }
    }

    #[test]
    fn tokens_match_theme_css() {
        let css = include_str!("../../../../src/ui/theme/theme.css");
        let block = |selector: &str| {
            let start = css.find(selector).expect("selector in theme.css");
            let open = start + css[start..].find('{').unwrap();
            &css[open + 1..open + css[open..].find('}').unwrap()]
        };
        let token = |block: &str, name: &str| {
            let at = block.find(&format!("--{name}:")).expect("token present");
            let hash = at + block[at..].find('#').unwrap();
            hex(u32::from_str_radix(&block[hash + 1..hash + 7], 16).unwrap())
        };
        for (selector, p) in [(":root {", LIGHT), (":root[data-theme='dark']", DARK)] {
            let b = block(selector);
            let expected = [
                ("bg", p.bg),
                ("surface", p.surface),
                ("surface-2", p.surface_2),
                ("border", p.border),
                ("text", p.text),
                ("text-muted", p.text_muted),
                ("accent", p.accent),
                ("accent-contrast", p.accent_contrast),
                ("accent-soft", p.accent_soft),
                ("focus", p.focus),
                ("danger", p.danger),
            ];
            for (name, colour) in expected {
                assert_eq!(token(b, name), colour, "{selector} --{name}");
            }
        }
    }

    #[test]
    fn apply_installs_both_palettes() {
        let ctx = Context::default();
        apply(&ctx);
        assert_eq!(ctx.style_of(Theme::Light).visuals.panel_fill, LIGHT.bg);
        assert_eq!(ctx.style_of(Theme::Dark).visuals.panel_fill, DARK.bg);
        ctx.set_theme(Theme::Dark);
        assert_eq!(palette(&ctx), &DARK);
    }
}
