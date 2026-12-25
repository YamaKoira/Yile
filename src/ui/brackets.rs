//! Typing { or [ in a name box also puts the } or ] after the cursor. Typing the closing one yourself steps over it,
//! and Backspace right after opening takes both away.

use eframe::egui::{self, Context, Event, Key, Modifiers};

fn closing(c: char) -> Option<char> {
    match c {
        '{' => Some('}'),
        '[' => Some(']'),
        _ => None,
    }
}

fn press(key: Key) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
}

/// Call right before the box with this id is shown. `open`: how many closing brackets were put in and not yet typed.
pub fn pair(ctx: &Context, id: egui::Id, text: &str, open: &mut u32) {
    if !ctx.memory(|m| m.has_focus(id)) {
        return;
    }
    let Some(range) = egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range()) else { return };
    let (a, b) = (range.primary.index.min(range.secondary.index), range.primary.index.max(range.secondary.index));
    ctx.input_mut(|i| {
        if i.events.iter().any(|e| matches!(e, Event::Text(_) | Event::Key { key: Key::Backspace, pressed: true, .. })) {
            i.events = pair_events(std::mem::take(&mut i.events), text, (a.into(), b.into()), open);
        }
    });
}

/// `sel`: the selected characters (start and end are the same: just the cursor).
fn pair_events(events: Vec<Event>, text: &str, sel: (usize, usize), open: &mut u32) -> Vec<Event> {
    let mut before: Vec<char> = text.chars().take(sel.0).collect();
    // What follows the cursor, nearest last.
    let mut after: Vec<char> = text.chars().skip(sel.1).collect();
    after.reverse();
    let mut selected = sel.0 != sel.1;
    // Off once something else moves the cursor in this same frame.
    let mut sure = true;
    let mut out = Vec::with_capacity(events.len() + 1);
    for e in events {
        match &e {
            Event::Text(t) if sure => {
                let mut cs = t.chars();
                let one = cs.next().filter(|_| cs.next().is_none());
                let next = after.last().copied();
                if let Some(close) = one.and_then(closing).filter(|_| next.is_none_or(|n| matches!(n, '.' | ' ' | '}' | ']' | ')'))) {
                    before.push(one.unwrap());
                    after.push(close);
                    *open += 1;
                    out.push(Event::Text(format!("{t}{close}")));
                    out.push(press(Key::ArrowLeft));
                } else if *open > 0 && !selected && one.is_some() && one == next && matches!(one, Some('}' | ']')) {
                    before.push(after.pop().unwrap());
                    *open -= 1;
                    out.push(press(Key::ArrowRight));
                } else {
                    before.extend(t.chars());
                    out.push(e);
                }
                selected = false;
            }
            Event::Key { key: Key::Backspace, pressed: true, modifiers, .. } if sure && modifiers.is_none() => {
                if !selected {
                    let gone = before.pop();
                    if *open > 0 && gone.and_then(closing).is_some_and(|c| after.last() == Some(&c)) {
                        after.pop();
                        *open -= 1;
                        out.push(press(Key::Delete));
                    }
                }
                selected = false;
                out.push(e);
            }
            Event::Key { key, pressed: true, modifiers, .. } => {
                let moves = matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End | Key::Delete | Key::Backspace | Key::Enter | Key::Tab);
                // (AltGr, which { and [ need on many keyboards, comes in as Ctrl+Alt.)
                if moves || (modifiers.command && !modifiers.alt) {
                    sure = false;
                }
                out.push(e);
            }
            Event::Paste(_) | Event::Cut | Event::PointerButton { .. } | Event::Ime(_) => {
                sure = false;
                out.push(e);
            }
            _ => out.push(e),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types into a real text box, one frame per entry ("\u{8}" is Backspace). `|` marks the cursor in the answer.
    fn typed(start: &str, select: (usize, usize), frames: &[&[&str]]) -> String {
        let ctx = Context::default();
        let id = egui::Id::new("name");
        let (mut text, mut open) = (start.to_owned(), 0);
        let mut frame = |events: Vec<Event>, text: &mut String| {
            let mut out = ctx.run_ui(egui::RawInput { events, focused: true, ..Default::default() }, |ui| {
                pair(ui.ctx(), id, text, &mut open);
                ui.add(egui::TextEdit::singleline(text).id(id)).request_focus();
            });
            out.textures_delta.clear();
        };
        frame(vec![], &mut text);
        frame(vec![], &mut text);
        let mut st = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(select.0), egui::text::CCursor::new(select.1))));
        st.store(&ctx, id);
        for keys in frames {
            let ev = keys.iter().map(|k| if *k == "\u{8}" { press(Key::Backspace) } else { Event::Text(k.to_string()) }).collect();
            frame(ev, &mut text);
        }
        let at: usize = egui::TextEdit::load_state(&ctx, id).unwrap().cursor.char_range().unwrap().primary.index.into();
        let mut cs: Vec<char> = text.chars().collect();
        cs.insert(at, '|');
        cs.into_iter().collect()
    }

    #[test]
    fn brackets_come_in_pairs() {
        // Naming something new: the whole name is selected, and gets replaced.
        assert_eq!(typed("New folder", (0, 10), &[&["{"]]), "{|}");
        assert_eq!(typed("New folder", (0, 10), &[&["["], &["a"], &["]"], &[" b"]]), "[a] b|");
        // A new file: only the part before the extension is selected.
        assert_eq!(typed("Text Document.txt", (0, 13), &[&["["]]), "[|].txt");
        // Typed so fast that it all lands in one frame.
        assert_eq!(typed("New folder", (0, 10), &[&["{", "x", "}", "y"]]), "{x}y|");
        // Nested.
        assert_eq!(typed("", (0, 0), &[&["{"], &["["], &["a"], &["]"], &["}"]]), "{[a]}|");
        // Backspace takes the empty pair away.
        assert_eq!(typed("a", (1, 1), &[&["{"], &["\u{8}"]]), "a|");
        assert_eq!(typed("", (0, 0), &[&["{"], &["b"], &["\u{8}"]]), "{|}");
    }

    #[test]
    fn existing_names_are_left_alone() {
        // In front of a word: just the bracket.
        assert_eq!(typed("word", (0, 0), &[&["{"]]), "{|word");
        // A closing bracket that was already there isn't stepped over or taken away.
        assert_eq!(typed("a]", (1, 1), &[&["]"]]), "a]|]");
        assert_eq!(typed("[]", (1, 1), &[&["\u{8}"]]), "|]");
    }
}
