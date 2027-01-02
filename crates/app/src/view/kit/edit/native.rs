// SPDX-License-Identifier: GPL-3.0-or-later
// Native input follows soyjxck/gpui, crates/gpui/examples/input.rs (Apache-2.0).

use super::*;

fn byte_at(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (index, ch) in text.char_indices() {
        if seen >= units {
            return index;
        }
        seen += ch.len_utf16();
    }
    text.len()
}

impl Editor {
    fn bytes(&self, range: Range<usize>) -> Range<usize> {
        let start = byte_at(&self.text, range.start);
        start..byte_at(&self.text, range.end).max(start)
    }

    fn units(&self, byte: usize) -> usize {
        self.text.get(..byte).unwrap_or(&self.text).encode_utf16().count()
    }

    fn utf16(&self, range: Range<usize>) -> Range<usize> {
        self.units(range.start)..self.units(range.end)
    }

    fn insert(
        &mut self,
        range: Option<Range<usize>>,
        value: &str,
        composing: bool,
        selected: Option<Range<usize>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.enabled {
            return;
        }
        let range = range.map(|r| self.bytes(r)).or_else(|| self.marked.clone()).unwrap_or_else(|| self.selection());
        let value = value.replace(['\r', '\n', '\t'], " ");
        let start = range.start;
        self.text.replace_range(range, &value);
        self.committed = false;
        self.remember(window);
        let end = start + value.len();
        self.marked = (composing && !value.is_empty()).then_some(start..end);
        if let Some(selected) = selected {
            // The IME selection is relative to the composed text.
            self.anchor = start + byte_at(&value, selected.start);
            self.caret = start + byte_at(&value, selected.end);
        } else {
            self.caret = end;
            self.anchor = end;
        }
        if !composing && let Binding::Text(send) = &self.binding {
            send(self.text.clone());
        }
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn shape(&self, window: &Window, selected: Option<Range<usize>>, accent: Rgba) -> ShapedLine {
        let style = window.text_style();
        let normal = TextRun {
            len: self.text.len(),
            font: style.font(),
            color: style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut runs = Vec::with_capacity(3);
        if let Some(span) = self.marked.clone().or(selected).filter(|span| !span.is_empty()) {
            let mut middle = normal.clone();
            middle.len = span.len();
            if self.marked.is_some() {
                middle.underline = Some(UnderlineStyle { color: Some(normal.color), thickness: px(1.), wavy: false });
            } else {
                middle.color = accent.into();
            }
            if span.start > 0 {
                runs.push(TextRun { len: span.start, ..normal.clone() });
            }
            runs.push(middle);
            if span.end < self.text.len() {
                runs.push(TextRun { len: self.text.len() - span.end, ..normal });
            }
        } else {
            runs.push(normal);
        }
        let size = if self.binding.numeric().is_some() { 16. } else { 14. };
        window.text_system().shape_line(self.text.clone().into(), px(size), &runs, None)
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.bytes(range);
        *actual = Some(self.utf16(range.clone()));
        self.text.get(range).map(str::to_owned)
    }

    fn selected_text_range(&mut self, ignore_disabled: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        (self.enabled || ignore_disabled)
            .then(|| UTF16Selection { range: self.utf16(self.selection()), reversed: self.caret < self.anchor })
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.bytes(range);
        self.anchor = range.start;
        self.move_to(range.end, true, window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|r| self.utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.marked.take().is_some()
            && self.enabled
            && let Binding::Text(send) = &self.binding
        {
            send(self.text.clone());
        }
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.insert(range, value, false, None, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        value: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert(range, value, true, selected, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.bytes(range);
        // Input methods can ask for geometry after a change but before repaint.
        let fresh;
        let line = if let Some(line) = &self.layout
            && line.text.as_ref() == self.text
        {
            line
        } else {
            fresh = self.shape(window, None, rgb(0));
            &fresh
        };
        Some(Bounds::from_corners(
            point(bounds.left() - self.scroll + line.x_for_index(range.start), bounds.top()),
            point(bounds.left() - self.scroll + line.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range, bounds, window, cx).into_iter().collect()
    }

    fn character_index_for_point(&mut self, pos: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.units(self.hit(pos)))
    }
}

pub(super) fn paint(state: &Entity<Editor>, bounds: Bounds<Pixels>, c: Colors, window: &mut Window, cx: &mut App) {
    let editor = state.read(cx);
    let focused = editor.enabled && editor.focus.is_focused(window);
    if editor.enabled {
        window.handle_input(&editor.focus, ElementInputHandler::new(bounds, state.clone()), cx);
    }
    let selection = editor.selection();
    let line = editor.shape(window, focused.then_some(selection.clone()), c.on_accent);
    let cursor = line.x_for_index(editor.caret);
    let width = (bounds.size.width - px(2.)).max(px(0.));
    let scroll = if focused { editor.scroll.min(cursor).max(cursor - width).min((line.width - width).max(px(0.))) } else { px(0.) };
    let origin = point(bounds.left() - scroll, bounds.top());
    if focused && editor.marked.is_none() && !selection.is_empty() {
        window.paint_quad(fill(
            Bounds::from_corners(
                point(origin.x + line.x_for_index(selection.start), bounds.top()),
                point(origin.x + line.x_for_index(selection.end), bounds.bottom()),
            ),
            c.accent,
        ));
    }
    let _ = line.paint(origin, bounds.size.height, TextAlign::Left, None, window, cx);
    if focused && selection.is_empty() {
        window.paint_quad(fill(Bounds::new(point(origin.x + cursor, origin.y + px(2.)), size(px(1.5), px(18.))), c.ink));
    }
    state.update(cx, |editor, _| {
        editor.origin = origin;
        editor.scroll = scroll;
        editor.layout = Some(line);
    });
}
