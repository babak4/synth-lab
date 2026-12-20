//! Keyboard model of the piano roll's editing (ports `src/core/piano-roll/edit-keys.ts`, plan T5.3b).
//! A key press plus a little context becomes an [`EditAction`], or `None` to let the view keys (arrows
//! scroll, + and - zoom) have it.
//!
//! - Selection present: Up/Down transpose by 1 (Shift: 12); Left/Right nudge by the grid step (Shift: a beat).
//! - Cursor active: Up/Down move the cursor by a pitch (Shift: an octave); Left/Right by the grid step
//!   (Shift: a beat).
//! - Neither: arrows scroll the view.
//! - Enter: with no cursor, start keyboard entry; with a cursor, add a note there or toggle the note there.
//! - Delete or Backspace: delete the selection (or, with only a cursor, the note under it).
//! - Ctrl/Cmd+A select all, Ctrl/Cmd+D duplicate, Ctrl/Cmd+C, X, V copy, cut, paste at the playhead.
//! - Esc: deselect, then leave keyboard entry.
//!
//! Keys arrive as [`KeyPress`] from `super::input`, with DOM `KeyboardEvent.key` names.

use super::input::KeyPress;

/// What the piano roll knows when a key arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EditKeyContext {
    pub has_selection: bool,
    pub cursor_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditAction {
    Transpose {
        semitones: i32,
    },
    /// `direction` is -1 or 1; `big` nudges by a beat instead of the grid step.
    Nudge {
        direction: i32,
        big: bool,
    },
    /// Move the keyboard-entry cursor; `big` makes a step a beat.
    Cursor {
        d_pitch: i32,
        d_steps: i32,
        big: bool,
    },
    Enter,
    Delete,
    SelectAll,
    Deselect,
    Duplicate,
    Copy,
    Cut,
    Paste,
}

pub fn interpret_edit_key(e: &KeyPress<'_>, ctx: EditKeyContext) -> Option<EditAction> {
    let m = e.mods;
    let modifier = m.ctrl || m.meta;
    if modifier && !m.alt {
        // Shift+Ctrl+Z and friends belong to the app.
        if m.shift {
            return None;
        }
        return match e.key.to_ascii_lowercase().as_str() {
            "a" => Some(EditAction::SelectAll),
            "d" => Some(EditAction::Duplicate),
            "c" => Some(EditAction::Copy),
            "x" => Some(EditAction::Cut),
            "v" => Some(EditAction::Paste),
            _ => None,
        };
    }
    if modifier || m.alt {
        return None;
    }

    let something = ctx.has_selection || ctx.cursor_active;
    match e.key {
        "Enter" => Some(EditAction::Enter),
        "Delete" | "Backspace" => something.then_some(EditAction::Delete),
        "Escape" => something.then_some(EditAction::Deselect),
        "ArrowUp" | "ArrowDown" => {
            let sign = if e.key == "ArrowUp" { 1 } else { -1 };
            let amount = if m.shift { 12 } else { 1 } * sign;
            if ctx.has_selection {
                Some(EditAction::Transpose { semitones: amount })
            } else {
                ctx.cursor_active.then_some(EditAction::Cursor { d_pitch: amount, d_steps: 0, big: false })
            }
        }
        "ArrowLeft" | "ArrowRight" => {
            let direction = if e.key == "ArrowRight" { 1 } else { -1 };
            if ctx.has_selection {
                Some(EditAction::Nudge { direction, big: m.shift })
            } else {
                ctx.cursor_active.then_some(EditAction::Cursor {
                    d_pitch: 0,
                    d_steps: direction,
                    big: m.shift,
                })
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::input::{Modifiers, interpret_key};
    use super::super::viewport::Size;
    use super::EditAction as A;
    use super::*;

    const NONE: EditKeyContext = EditKeyContext { has_selection: false, cursor_active: false };
    const SEL: EditKeyContext = EditKeyContext { has_selection: true, cursor_active: false };
    const CUR: EditKeyContext = EditKeyContext { has_selection: false, cursor_active: true };
    const PLAIN: Modifiers = Modifiers { ctrl: false, meta: false, shift: false, alt: false };
    const SHIFT: Modifiers = Modifiers { shift: true, ..PLAIN };
    const CTRL: Modifiers = Modifiers { ctrl: true, ..PLAIN };
    const META: Modifiers = Modifiers { meta: true, ..PLAIN };

    fn with(key: &str, mods: Modifiers, ctx: EditKeyContext) -> Option<EditAction> {
        interpret_edit_key(&KeyPress { key, mods }, ctx)
    }
    fn plain(key: &str, ctx: EditKeyContext) -> Option<EditAction> {
        with(key, PLAIN, ctx)
    }

    #[test]
    fn with_a_selection_up_down_transpose_shift_by_an_octave() {
        assert_eq!(plain("ArrowUp", SEL), Some(A::Transpose { semitones: 1 }));
        assert_eq!(plain("ArrowDown", SEL), Some(A::Transpose { semitones: -1 }));
        assert_eq!(with("ArrowUp", SHIFT, SEL), Some(A::Transpose { semitones: 12 }));
        assert_eq!(with("ArrowDown", SHIFT, SEL), Some(A::Transpose { semitones: -12 }));
    }

    #[test]
    fn with_a_selection_left_right_nudge() {
        assert_eq!(plain("ArrowRight", SEL), Some(A::Nudge { direction: 1, big: false }));
        assert_eq!(with("ArrowLeft", SHIFT, SEL), Some(A::Nudge { direction: -1, big: true }));
    }

    #[test]
    fn a_selection_wins_over_the_cursor() {
        let both = EditKeyContext { has_selection: true, cursor_active: true };
        assert_eq!(plain("ArrowUp", both), Some(A::Transpose { semitones: 1 }));
    }

    #[test]
    fn with_only_a_cursor_arrows_move_the_cursor() {
        let cursor = |d_pitch, d_steps, big| Some(A::Cursor { d_pitch, d_steps, big });
        assert_eq!(plain("ArrowUp", CUR), cursor(1, 0, false));
        assert_eq!(with("ArrowDown", SHIFT, CUR), cursor(-12, 0, false));
        assert_eq!(plain("ArrowLeft", CUR), cursor(0, -1, false));
        assert_eq!(with("ArrowRight", SHIFT, CUR), cursor(0, 1, true));
    }

    #[test]
    fn with_neither_arrows_are_left_to_the_view_which_scrolls() {
        for k in ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"] {
            assert_eq!(plain(k, NONE), None);
            assert!(interpret_key(&KeyPress { key: k, mods: PLAIN }, Size::new(800.0, 400.0)).is_some());
        }
    }

    #[test]
    fn alt_arrow_is_not_ours() {
        assert_eq!(with("ArrowLeft", Modifiers { alt: true, ..PLAIN }, SEL), None);
    }

    #[test]
    fn delete_and_backspace_need_a_selection_or_cursor() {
        assert_eq!(plain("Delete", SEL), Some(A::Delete));
        assert_eq!(plain("Backspace", CUR), Some(A::Delete));
        assert_eq!(plain("Backspace", NONE), None);
    }

    #[test]
    fn ctrl_or_cmd_letters() {
        for m in [CTRL, META] {
            assert_eq!(with("a", m, NONE), Some(A::SelectAll));
            assert_eq!(with("d", m, SEL), Some(A::Duplicate));
            assert_eq!(with("D", m, SEL), Some(A::Duplicate));
            assert_eq!(with("c", m, SEL), Some(A::Copy));
            assert_eq!(with("x", m, SEL), Some(A::Cut));
            assert_eq!(with("v", m, NONE), Some(A::Paste));
        }
    }

    #[test]
    fn plain_letters_and_undo_chords_are_not_ours() {
        let ctrl_shift = Modifiers { shift: true, ..CTRL };
        assert_eq!(plain("d", SEL), None);
        assert_eq!(with("z", CTRL, SEL), None);
        assert_eq!(with("z", ctrl_shift, SEL), None);
        assert_eq!(with("a", ctrl_shift, SEL), None);
    }

    #[test]
    fn enter_always_acts_escape_only_with_something_to_leave() {
        assert_eq!(plain("Enter", NONE), Some(A::Enter));
        assert_eq!(plain("Escape", SEL), Some(A::Deselect));
        assert_eq!(plain("Escape", CUR), Some(A::Deselect));
        assert_eq!(plain("Escape", NONE), None);
    }

    #[test]
    fn view_keys_fall_through() {
        for k in ["f", "+", "-", "[", "]", "PageUp"] {
            assert_eq!(plain(k, SEL), None);
        }
    }
}
