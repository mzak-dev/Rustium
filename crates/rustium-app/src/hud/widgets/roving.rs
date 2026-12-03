//! Roving focus: in a group of controls, the arrow keys move between the available ones and Home / End jump to the
//! ends; Tab leaves the group.

use egui::Key;

/// Where focus goes from `from` among `available` (one flag per item) for `key`, or `None` when the key does not move
/// it. Left/Up step back, Right/Down step forward without wrapping, Home/End pick the first/last available item.
#[must_use]
pub(crate) fn target(from: usize, available: &[bool], key: Key) -> Option<usize> {
    let ok = |i: usize| available.get(i).copied().unwrap_or(false);
    match key {
        Key::ArrowLeft | Key::ArrowUp => (0..from).rev().find(|i| ok(*i)),
        Key::ArrowRight | Key::ArrowDown => (from + 1..available.len()).find(|i| ok(*i)),
        Key::Home => (0..available.len()).find(|i| ok(*i)).filter(|i| *i != from),
        Key::End => (0..available.len()).rev().find(|i| ok(*i)).filter(|i| *i != from),
        _ => None,
    }
}

/// The key that moves focus, if one was pressed this frame (consumed).
pub(crate) fn pressed(ctx: &egui::Context) -> Option<Key> {
    const KEYS: [Key; 6] = [
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::ArrowUp,
        Key::ArrowDown,
        Key::Home,
        Key::End,
    ];
    ctx.input_mut(|input| {
        KEYS.into_iter()
            .find(|key| input.consume_key(egui::Modifiers::NONE, *key))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_skip_unavailable_items_and_stop_at_the_ends() {
        let items = [true, false, true, true];
        assert_eq!(target(0, &items, Key::ArrowRight), Some(2));
        assert_eq!(target(2, &items, Key::ArrowLeft), Some(0));
        assert_eq!(target(0, &items, Key::ArrowLeft), None);
        assert_eq!(target(3, &items, Key::ArrowRight), None);
    }

    #[test]
    fn home_and_end_jump_and_other_keys_do_nothing() {
        let items = [false, true, true, false];
        assert_eq!(target(2, &items, Key::Home), Some(1));
        assert_eq!(target(1, &items, Key::End), Some(2));
        assert_eq!(target(1, &items, Key::Home), None);
        assert_eq!(target(1, &items, Key::Enter), None);
    }
}
