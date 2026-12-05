// SPDX-License-Identifier: LGPL-2.1-or-later
//! The dock layout of the shell's panes, and how a lost pane comes back.
//!
//! **Responsibility.** Build the default layout (navigators on the left,
//! the graphics window on the right), show or hide one pane, reset the
//! whole layout, and keep the one invariant the shell relies on: the
//! graphics window is always somewhere in the dock.
//!
//! **Why this module exists (field test 2026-11-24, fix F2).** The tester
//! closed the graphics window and the navigators and found no way to get
//! them back. Cause: `egui_dock` 0.22 decides whether a tab has a close
//! button with `TabViewer::is_closeable` (default: yes). The shell
//! overrode the older `closeable`, which 0.22 deprecated and never calls,
//! so every tab had a close button, and nothing could reopen a closed one.
//! The fix:
//!
//! 1. [`is_closeable`]: the graphics window has no close button; the
//!    navigators keep theirs.
//! 2. View › Panes lists every pane with a tick for "open". Clicking an
//!    open pane brings it to the front of its group (it may be hidden
//!    behind another tab); clicking a closed one puts it back where the
//!    default layout keeps it ([`show_pane`], [`hide_pane`]).
//! 3. View › Reset Layout rebuilds the default layout ([`default_layout`]).
//! 4. [`ensure_graphics`] runs every frame and puts the graphics window
//!    back if it has gone by any route, so the part can always be seen.
//!
//! **Data flow.** `Shell` owns the `DockState<Pane>`; the View menu and
//! the per-frame check call into here; `egui_dock` draws the result.
//!
//! **Must never.** Remove the graphics window ([`hide_pane`] refuses it);
//! duplicate a pane (every function checks [`is_open`] first).

use egui_dock::{DockState, NodeIndex};

use crate::shell::Pane;

/// Panes in the order the View › Panes menu lists them.
pub const ALL_PANES: [Pane; 4] = [
    Pane::Graphics,
    Pane::PartNavigator,
    Pane::AssemblyNavigator,
    Pane::Roles,
];

/// Share of the window the navigator column takes in the default layout.
const NAVIGATOR_FRACTION: f32 = 0.2;

/// The navigator panes (everything except the graphics window).
const NAVIGATORS: [Pane; 3] = [Pane::PartNavigator, Pane::AssemblyNavigator, Pane::Roles];

/// Whether `pane` shows a close button on its tab: every pane except the
/// graphics window.
#[must_use]
pub fn is_closeable(pane: Pane) -> bool {
    pane != Pane::Graphics
}

/// The default layout: the three navigators stacked as tabs in a left
/// column, the graphics window filling the rest.
#[must_use]
pub fn default_layout() -> DockState<Pane> {
    let mut dock = DockState::new(vec![Pane::Graphics]);
    // `split_left` places the new leaf (the navigators) on the left of the
    // old one (graphics); the fraction is the left child's share.
    let _ = dock.main_surface_mut().split_left(
        NodeIndex::root(),
        NAVIGATOR_FRACTION,
        NAVIGATORS.to_vec(),
    );
    dock
}

/// Whether `pane` is anywhere in the dock: the main area or a floating
/// window.
#[must_use]
pub fn is_open(dock: &DockState<Pane>, pane: Pane) -> bool {
    dock.find_tab(&pane).is_some()
}

/// Shows `pane`. If it is already open, it becomes the active tab of its
/// group (so the menu also works as "bring to front"). If it is not, it
/// goes back where the default layout puts it:
///
/// - a navigator joins the leaf holding another navigator in the main
///   area, or, if there is none, gets a new left column;
/// - the graphics window gets a new right-hand area, or fills the main
///   area if the main area is empty (every pane was dragged out).
pub fn show_pane(dock: &mut DockState<Pane>, pane: Pane) {
    if let Some(path) = dock.find_tab(&pane) {
        // Already open: only make it the visible tab of its leaf. An error
        // here means the path went stale between the two calls, which
        // cannot happen without another mutation; nothing to undo.
        let _ = dock.set_active_tab(path);
        return;
    }
    if pane == Pane::Graphics {
        let main = dock.main_surface_mut();
        if main.is_empty() {
            main.push_to_first_leaf(Pane::Graphics);
        } else {
            // Navigators remain on the left; graphics takes the right.
            let _ = main.split_right(NodeIndex::root(), NAVIGATOR_FRACTION, vec![Pane::Graphics]);
        }
        return;
    }
    // A navigator: find a sibling navigator in the main area to join.
    let sibling = NAVIGATORS
        .iter()
        .filter(|&&n| n != pane)
        .find_map(|n| dock.find_main_surface_tab(n));
    let main = dock.main_surface_mut();
    if let Some((node, _)) = sibling {
        main.set_focused_node(node);
        main.push_to_focused_leaf(pane);
    } else if main.is_empty() {
        main.push_to_first_leaf(pane);
    } else {
        let _ = main.split_left(NodeIndex::root(), NAVIGATOR_FRACTION, vec![pane]);
    }
}

/// Hides `pane`. Returns `false`, and changes nothing, for the graphics
/// window (it cannot be hidden) or a pane that is not open.
pub fn hide_pane(dock: &mut DockState<Pane>, pane: Pane) -> bool {
    if pane == Pane::Graphics {
        return false;
    }
    match dock.find_tab(&pane) {
        // `remove_tab` also drops an emptied leaf or floating window.
        Some(path) => dock.remove_tab(path).is_some(),
        None => false,
    }
}

/// Puts the graphics window back if it has gone. Returns `true` when it
/// had to (the shell then tells the user on the status line).
pub fn ensure_graphics(dock: &mut DockState<Pane>) -> bool {
    if is_open(dock, Pane::Graphics) {
        return false;
    }
    show_pane(dock, Pane::Graphics);
    true
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Every pane exactly once: the property every operation must keep.
    fn assert_each_pane_once(dock: &DockState<Pane>, expected: &[Pane]) {
        for p in ALL_PANES {
            let n = dock.iter_all_tabs().filter(|(_, t)| **t == p).count();
            let want = usize::from(expected.contains(&p));
            assert_eq!(n, want, "{p:?} appears {n} times, expected {want}");
        }
    }

    /// Removes `pane` from the dock by way of a floating window, the worst
    /// case: whatever route a pane is lost by, it ends up not in the dock.
    fn float_and_close(dock: &mut DockState<Pane>, pane: Pane) {
        let path = dock.find_tab(&pane).unwrap();
        let tab = dock.remove_tab(path).unwrap();
        let window = dock.add_window(vec![tab]);
        dock.remove_surface(window);
        assert!(!is_open(dock, pane));
    }

    #[test]
    fn only_the_graphics_window_has_no_close_button() {
        assert!(!is_closeable(Pane::Graphics));
        for n in NAVIGATORS {
            assert!(is_closeable(n), "{n:?}");
        }
    }

    #[test]
    fn default_layout_has_every_pane_once() {
        assert_each_pane_once(&default_layout(), &ALL_PANES);
    }

    #[test]
    fn a_lost_graphics_window_comes_back_by_itself() {
        let mut dock = default_layout();
        float_and_close(&mut dock, Pane::Graphics);
        assert!(ensure_graphics(&mut dock));
        assert_each_pane_once(&dock, &ALL_PANES);
        // Nothing to do the second time.
        assert!(!ensure_graphics(&mut dock));
    }

    #[test]
    fn graphics_comes_back_even_when_the_main_area_is_empty() {
        let mut dock = default_layout();
        for p in ALL_PANES {
            float_and_close(&mut dock, p);
        }
        assert!(dock.main_surface_mut().is_empty());
        assert!(ensure_graphics(&mut dock));
        assert_each_pane_once(&dock, &[Pane::Graphics]);
    }

    #[test]
    fn each_lost_navigator_can_be_reopened_from_the_menu() {
        for lost in NAVIGATORS {
            let mut dock = default_layout();
            float_and_close(&mut dock, lost);
            show_pane(&mut dock, lost);
            assert_each_pane_once(&dock, &ALL_PANES);
            // It rejoins its siblings rather than getting a column of its own.
            let (node, _) = dock.find_main_surface_tab(&lost).unwrap();
            let sibling = NAVIGATORS.iter().find(|&&n| n != lost).unwrap();
            assert_eq!(dock.find_main_surface_tab(sibling).unwrap().0, node);
        }
    }

    #[test]
    fn all_navigators_lost_get_a_new_left_column() {
        let mut dock = default_layout();
        for n in NAVIGATORS {
            float_and_close(&mut dock, n);
        }
        for n in NAVIGATORS {
            show_pane(&mut dock, n);
        }
        assert_each_pane_once(&dock, &ALL_PANES);
    }

    #[test]
    fn hide_and_show_round_trip_and_graphics_cannot_be_hidden() {
        let mut dock = default_layout();
        assert!(!hide_pane(&mut dock, Pane::Graphics));
        assert!(hide_pane(&mut dock, Pane::Roles));
        assert!(!hide_pane(&mut dock, Pane::Roles), "already hidden");
        assert_each_pane_once(
            &dock,
            &[Pane::Graphics, Pane::PartNavigator, Pane::AssemblyNavigator],
        );
        show_pane(&mut dock, Pane::Roles);
        // Showing an open pane brings it to front without duplicating it.
        show_pane(&mut dock, Pane::Roles);
        assert_each_pane_once(&dock, &ALL_PANES);
    }
}
