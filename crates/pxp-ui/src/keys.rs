// SPDX-License-Identifier: LGPL-2.1-or-later
//! Keyboard chords and the remappable shortcut table.
//!
//! A chord is written `Ctrl+Shift+D`: modifiers in the fixed order Ctrl,
//! Alt, Shift, then one key. The table starts from each command's default
//! shortcut (its `CommandSpec`), applies customer-default overrides
//! (`shortcut.<command id> = <chord>`, empty to remove), and reports
//! conflicts instead of letting the last one silently win.

use std::collections::BTreeMap;

/// A key chord.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Chord {
    /// Ctrl (Cmd on macOS) held.
    pub ctrl: bool,
    /// Alt held.
    pub alt: bool,
    /// Shift held.
    pub shift: bool,
    /// The key's name, as written in chords (`M`, `F8`, `Home`).
    pub key: String,
}

impl Chord {
    /// Parses `Ctrl+Shift+D` (case-insensitive modifiers; `Cmd` = Ctrl).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut c = Self {
            ctrl: false,
            alt: false,
            shift: false,
            key: String::new(),
        };
        let parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let (key, mods) = parts.split_last()?;
        for m in mods {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" => c.ctrl = true,
                "alt" | "option" => c.alt = true,
                "shift" => c.shift = true,
                _ => return None,
            }
        }
        if key.is_empty() {
            return None;
        }
        // Single letters are stored upper-case so `ctrl+m` = `Ctrl+M`.
        c.key = if key.chars().count() == 1 {
            key.to_ascii_uppercase()
        } else {
            (*key).to_owned()
        };
        Some(c)
    }
}

impl std::fmt::Display for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        f.write_str(&self.key)
    }
}

/// The chords one key press can stand for, tried in order until one is
/// bound (fix F1, field test 2026-11-24: Ctrl+Alt+M did nothing on
/// Windows 10).
///
/// egui reports each press with a *logical* key (what the keyboard layout
/// makes of it) and, when the platform knows it, a *physical* key (the key
/// cap position on a US layout). The two differ exactly where shortcuts go
/// wrong:
///
/// - On Windows, Ctrl+Alt is the same as `AltGr`. With Ctrl+Alt held the
///   layout may turn M into another character (`µ` on German layouts) or
///   into nothing, so the logical key is no longer `M`.
/// - On non-Latin layouts the logical key is a letter the shortcut table
///   does not use.
///
/// Returning the logical chord first keeps layout-aware shortcuts working
/// (a Dvorak user's Ctrl+F stays on the F label); the physical chord is
/// the fallback that rescues the cases above. The two are equal for an
/// ordinary press, so only one chord comes back then.
#[must_use]
pub fn chords_for_press(
    logical: &str,
    physical: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
) -> Vec<Chord> {
    let make = |key: &str| Chord {
        ctrl,
        alt,
        shift,
        key: key.to_owned(),
    };
    let mut out = vec![make(logical)];
    if let Some(p) = physical
        && p != logical
    {
        out.push(make(p));
    }
    out
}

/// The last keyboard events the shell received, for Help › Keyboard Log.
///
/// When a shortcut does nothing, this answers the first question: did the
/// key press reach PXP at all? If no line appears for it, something
/// outside PXP took the chord (a global hotkey of another program or of
/// the graphics driver's utility, for instance), and the fix is to free
/// it there or remap the command in Customer Defaults
/// (`shortcut.<command id> = <chord>`). If a line appears, it shows the
/// key and modifiers as egui saw them and which command, if any, ran.
#[derive(Debug, Clone, Default)]
pub struct KeyLog {
    lines: std::collections::VecDeque<String>,
}

impl KeyLog {
    /// Lines kept; older lines are dropped first.
    pub const CAPACITY: usize = 60;

    /// Appends one line.
    pub fn push(&mut self, line: String) {
        if self.lines.len() == Self::CAPACITY {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    /// The lines, oldest first.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(String::as_str)
    }

    /// Everything as one text, for the Copy button.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::new();
        for l in &self.lines {
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    /// Forgets every line.
    pub fn clear(&mut self) {
        self.lines.clear();
    }
}

/// Command shortcuts after overrides.
#[derive(Debug, Clone, Default)]
pub struct ShortcutMap {
    by_chord: BTreeMap<Chord, String>,
    /// (chord, the command kept, the command that lost), in the order found.
    pub conflicts: Vec<(Chord, String, String)>,
    /// Override values that are not chords.
    pub invalid: Vec<(String, String)>,
}

impl ShortcutMap {
    /// Builds the map: `defaults` are (command id, chord) from the
    /// commands; `overrides` from customer defaults (an empty chord
    /// removes the command's shortcut).
    #[must_use]
    pub fn build(defaults: &[(String, String)], overrides: &[(String, String)]) -> Self {
        let mut chosen: BTreeMap<String, Option<Chord>> = BTreeMap::new();
        let mut map = Self::default();
        for (id, text) in defaults {
            chosen.insert(id.clone(), Chord::parse(text));
        }
        for (id, text) in overrides {
            if text.trim().is_empty() {
                chosen.insert(id.clone(), None);
            } else if let Some(c) = Chord::parse(text) {
                chosen.insert(id.clone(), Some(c));
            } else {
                map.invalid.push((id.clone(), text.clone()));
            }
        }
        // Overridden commands claim their chord first, so a remap moves a
        // shortcut away from a default holder rather than losing to it.
        let overridden: Vec<&String> = overrides.iter().map(|(id, _)| id).collect();
        let mut order: Vec<(&String, &Option<Chord>)> = chosen.iter().collect();
        order.sort_by_key(|(id, _)| !overridden.contains(id));
        for (id, chord) in order {
            let Some(c) = chord else { continue };
            if let Some(holder) = map.by_chord.get(c) {
                map.conflicts.push((c.clone(), holder.clone(), id.clone()));
            } else {
                map.by_chord.insert(c.clone(), id.clone());
            }
        }
        map
    }

    /// The command bound to a chord.
    #[must_use]
    pub fn command(&self, chord: &Chord) -> Option<&str> {
        self.by_chord.get(chord).map(String::as_str)
    }

    /// The chord bound to a command (for tooltips and the Command Finder).
    #[must_use]
    pub fn chord_of(&self, id: &str) -> Option<&Chord> {
        self.by_chord
            .iter()
            .find(|(_, c)| c.as_str() == id)
            .map(|(k, _)| k)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_press_whose_layout_changed_the_key_falls_back_to_the_physical_key() {
        // Ctrl+Alt+M on a German layout on Windows: Ctrl+Alt is AltGr, and
        // AltGr+M is the micro sign, so the logical key is not M.
        let c = chords_for_press("µ", Some("M"), true, true, false);
        assert_eq!(c.len(), 2);
        assert_eq!(c[1].to_string(), "Ctrl+Alt+M");
        assert_eq!(Some(&c[1]), Chord::parse("Ctrl+Alt+M").as_ref());
        // An ordinary press gives one chord.
        let c = chords_for_press("M", Some("M"), true, true, false);
        assert_eq!(c, vec![Chord::parse("Ctrl+Alt+M").unwrap()]);
        // No physical key known: the logical chord alone.
        assert_eq!(chords_for_press("F8", None, false, false, false).len(), 1);
    }

    #[test]
    fn the_registry_chord_is_found_through_the_fallback() {
        let s = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        let m = ShortcutMap::build(&[s("app.switch.pxp.manufacturing", "Ctrl+Alt+M")], &[]);
        let found = chords_for_press("µ", Some("M"), true, true, false)
            .iter()
            .find_map(|c| m.command(c).map(str::to_owned));
        assert_eq!(found.as_deref(), Some("app.switch.pxp.manufacturing"));
    }

    #[test]
    fn the_key_log_keeps_the_newest_lines() {
        let mut log = KeyLog::default();
        for i in 0..(KeyLog::CAPACITY + 5) {
            log.push(format!("line {i}"));
        }
        assert_eq!(log.lines().count(), KeyLog::CAPACITY);
        assert_eq!(log.lines().next(), Some("line 5"));
        assert!(
            log.text()
                .ends_with(&format!("line {}\n", KeyLog::CAPACITY + 4))
        );
        log.clear();
        assert_eq!(log.lines().count(), 0);
    }

    #[test]
    fn chords_parse_and_print_canonically() {
        let c = Chord::parse("shift+ctrl+d").unwrap();
        assert_eq!(c.to_string(), "Ctrl+Shift+D");
        assert_eq!(Chord::parse("Cmd+M"), Chord::parse("Ctrl+M"));
        assert_eq!(Chord::parse("F8").unwrap().to_string(), "F8");
        assert!(Chord::parse("Hyper+X").is_none());
        assert!(Chord::parse("Ctrl+").is_none());
    }

    #[test]
    fn overrides_move_shortcuts_and_conflicts_are_reported() {
        let s = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        let defaults = [
            s("app.modeling", "Ctrl+M"),
            s("modeling.block", ""),
            s("modeling.extrude", "X"),
        ];
        // Give Block the X key: Extrude loses it, and the conflict is listed.
        let m = ShortcutMap::build(
            &defaults,
            &[
                s("modeling.block", "x"),
                s("modeling.sketch", "Ctrl+Hyper+Q"),
            ],
        );
        assert_eq!(
            m.command(&Chord::parse("X").unwrap()),
            Some("modeling.block")
        );
        assert_eq!(m.conflicts.len(), 1);
        assert_eq!(m.conflicts[0].2, "modeling.extrude");
        assert_eq!(m.invalid.len(), 1);
        assert_eq!(m.chord_of("app.modeling").unwrap().to_string(), "Ctrl+M");
        // An empty override removes a shortcut.
        let m = ShortcutMap::build(&defaults, &[s("app.modeling", "")]);
        assert!(m.command(&Chord::parse("Ctrl+M").unwrap()).is_none());
    }
}
