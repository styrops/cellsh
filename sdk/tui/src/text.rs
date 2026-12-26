//! Lines of text for the screen.

use ratatui_core::style::{Color, Modifier, Style};
use ratatui_core::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const CODE: Style = Style::new().fg(Color::Cyan);
const QUIET: Style = Style::new().fg(Color::DarkGray);

/// Larger texts are not compared line by line.
const MOST_COMPARED: usize = 4_000_000;

/// How many lines are shown around a change.
const AROUND: usize = 2;

/// Columns that a text takes.
pub fn width(text: &str) -> usize {
    text.width()
}

/// Text that cannot control the terminal, or change the order in which the
/// rest is shown.
pub fn plain(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\t' => shown.push_str("    "),
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => shown.push('\u{fffd}'),
            c if c.is_control() => shown.push('\u{fffd}'),
            c => shown.push(c),
        }
    }
    shown
}

/// Breaks a line where it is too long, between words if it can. The lines
/// that follow begin with so many spaces.
pub fn wrap(line: &Line<'_>, columns: usize, indent: usize) -> Vec<Line<'static>> {
    let columns = columns.max(4);
    let indent = indent.min(columns / 2);
    let mut lines: Vec<Vec<(String, Style)>> = vec![Vec::new()];
    let mut used = 0;
    let mut put = |text: &str, style: Style, breaks: bool| {
        if breaks {
            lines.push(vec![(" ".repeat(indent), Style::new())]);
        }
        let Some(line) = lines.last_mut() else { return };
        match line.last_mut() {
            Some((last, same)) if *same == style => last.push_str(text),
            _ => line.push((text.to_string(), style)),
        }
    };
    // A word can have several styles, as in `**a**b`.
    let mut word: Vec<(String, Style)> = Vec::new();
    let mut space = (String::new(), Style::new());
    let mut finish = |word: &mut Vec<(String, Style)>, space: &mut (String, Style)| {
        let wide: usize = word.iter().map(|(text, _)| width(text)).sum();
        let (gap, gap_style) = std::mem::take(space);
        if used + width(&gap) + wide <= columns {
            put(&gap, gap_style, false);
            used += width(&gap);
        } else if used > indent {
            put("", Style::new(), true);
            used = indent;
        }
        for (text, style) in word.drain(..) {
            for part in text.graphemes(true) {
                let wide = width(part);
                let breaks = used + wide > columns;
                if breaks {
                    used = indent;
                }
                put(part, style, breaks);
                used += wide;
            }
        }
    };
    for span in &line.spans {
        let style = line.style.patch(span.style);
        for part in plain(&span.content).split_word_bounds() {
            if part.chars().all(char::is_whitespace) {
                if !word.is_empty() {
                    finish(&mut word, &mut space);
                }
                space.0.push_str(part);
                space.1 = style;
            } else {
                word.push((part.to_string(), style));
            }
        }
    }
    finish(&mut word, &mut space);
    let line = |parts: Vec<(String, Style)>| {
        Line::from(parts.into_iter().map(|(text, style)| Span::styled(text, style)).collect::<Vec<_>>())
    };
    lines.into_iter().map(line).collect()
}

/// Shows the usual parts of Markdown: headings, lists, tables, code, and bold
/// and italic text.
pub fn markdown(text: &str) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut fence: Option<&str> = None;
    let mut table: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if fence.is_none() && trimmed.len() > 1 && trimmed.starts_with('|') && trimmed.ends_with('|') {
            table.push(trimmed);
            continue;
        }
        lines.extend(show_table(&std::mem::take(&mut table)));
        if let Some(end) = fence {
            if trimmed == end {
                fence = None;
            } else {
                lines.push(Line::styled(format!("  {}", plain(line)), CODE));
            }
            continue;
        }
        if let Some(start) = ["```", "~~~"].into_iter().find(|start| trimmed.starts_with(start)) {
            fence = Some(start);
            continue;
        }
        let title = trimmed.trim_start_matches('#');
        if title.len() < trimmed.len() && trimmed.len() - title.len() <= 6 && title.starts_with(' ') {
            lines.push(Line::from(inline(title.trim(), Style::new().add_modifier(Modifier::BOLD))));
            continue;
        }
        if trimmed.len() >= 3 && ["-", "*", "_"].iter().any(|mark| trimmed.replace(mark, "").is_empty()) {
            lines.push(Line::styled("───", QUIET));
            continue;
        }
        let space = &line[..line.len() - line.trim_start().len()];
        let mut spans = vec![Span::raw(plain(space))];
        let bullet = ["- ", "* ", "+ "].iter().find_map(|mark| trimmed.strip_prefix(mark));
        if let Some(item) = bullet {
            spans.push(Span::raw("• "));
            spans.extend(inline(item, Style::new()));
        } else if let Some(quoted) = trimmed.strip_prefix('>') {
            spans.push(Span::styled("│ ", QUIET));
            spans.extend(inline(quoted.trim_start(), Style::new()));
        } else {
            spans.extend(inline(trimmed, Style::new()));
        }
        lines.push(Line::from(spans));
    }
    lines.extend(show_table(&table));
    lines
}

fn show_table(rows: &[&str]) -> Vec<Line<'static>> {
    let cells = |row: &&str| -> Vec<String> {
        row.trim_matches('|').split('|').map(|cell| cell.trim().to_string()).collect()
    };
    let is_rule = |row: &Vec<String>| {
        row.iter().all(|cell| cell.contains('-') && cell.trim_matches([':', '-']).is_empty())
    };
    let all: Vec<Vec<String>> = rows.iter().map(cells).collect();
    let has_head = all.get(1).is_some_and(is_rule);
    let shown: Vec<Vec<Vec<Span<'static>>>> = all
        .iter()
        .enumerate()
        .filter(|(_, row)| !is_rule(row))
        .map(|(number, row)| {
            let style = if has_head && number == 0 {
                Style::new().add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            row.iter().map(|cell| inline(cell, style)).collect()
        })
        .collect();
    let wide = |cell: &Vec<Span>| cell.iter().map(Span::width).sum::<usize>();
    let count = shown.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..count)
        .map(|at| shown.iter().filter_map(|row| row.get(at)).map(wide).max().unwrap_or(0))
        .collect();
    let line = |row: Vec<Vec<Span<'static>>>| {
        let mut spans = Vec::new();
        for (cell, wanted) in row.into_iter().zip(&widths) {
            let gap = wanted + 2 - wide(&cell);
            spans.extend(cell);
            spans.push(Span::raw(" ".repeat(gap)));
        }
        Line::from(spans)
    };
    shown.into_iter().map(line).collect()
}

/// Bold, italic and code within a line. What has no end is shown as it is.
fn inline(text: &str, style: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut before = String::new();
    let mut rest = text;
    let marks = [
        ("`", style.patch(CODE)),
        ("**", style.add_modifier(Modifier::BOLD)),
        ("__", style.add_modifier(Modifier::BOLD)),
        ("*", style.add_modifier(Modifier::ITALIC)),
    ];
    while let Some(first) = rest.chars().next() {
        let found = marks.iter().find_map(|(mark, style)| {
            let inner = rest.strip_prefix(mark)?;
            let end = inner.find(mark)?;
            let is_text = end > 0 && !inner.starts_with(' ') && !inner[..end].ends_with(' ');
            // Names such as `__init__` are not meant to be bold.
            let is_apart = *mark != "__" || !before.ends_with(char::is_alphanumeric);
            (is_text && is_apart || *mark == "`" && end > 0)
                .then(|| (&inner[..end], *style, end + 2 * mark.len()))
        });
        if let Some((inner, marked, length)) = found {
            if !before.is_empty() {
                spans.push(Span::styled(plain(&std::mem::take(&mut before)), style));
            }
            spans.push(Span::styled(plain(inner), marked));
            rest = &rest[length..];
        } else {
            before.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    if !before.is_empty() {
        spans.push(Span::styled(plain(&before), style));
    }
    spans
}

/// Shows what changed between two texts, with a few lines around it, and
/// counts the lines that were added and removed.
pub fn diff(old: &str, new: &str) -> (Vec<Line<'static>>, usize, usize) {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (a, b) = (&old[start..old.len() - end], &new[start..new.len() - end]);
    // Each line with its mark and its number in the new text.
    let mut all: Vec<(char, usize, &str)> =
        old[..start].iter().enumerate().map(|(at, line)| (' ', at + 1, *line)).collect();
    let (mut i, mut j) = (0, 0);
    if a.len().saturating_mul(b.len()) <= MOST_COMPARED {
        // The most lines that both have from here on.
        let columns = b.len() + 1;
        let mut same = vec![0u32; (a.len() + 1) * columns];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                same[i * columns + j] = if a[i] == b[j] {
                    same[(i + 1) * columns + j + 1] + 1
                } else {
                    same[(i + 1) * columns + j].max(same[i * columns + j + 1])
                };
            }
        }
        while i < a.len() && j < b.len() {
            if a[i] == b[j] {
                all.push((' ', start + j + 1, b[j]));
                (i, j) = (i + 1, j + 1);
            } else if same[(i + 1) * columns + j] >= same[i * columns + j + 1] {
                all.push(('-', start + j + 1, a[i]));
                i += 1;
            } else {
                all.push(('+', start + j + 1, b[j]));
                j += 1;
            }
        }
    }
    all.extend(a[i..].iter().map(|line| ('-', start + j + 1, *line)));
    all.extend(b[j..].iter().enumerate().map(|(at, line)| ('+', start + j + at + 1, *line)));
    let after = new.len() - end;
    all.extend(new[after..].iter().enumerate().map(|(at, line)| (' ', after + at + 1, *line)));

    let count = |mark| all.iter().filter(|(found, _, _)| *found == mark).count();
    let (added, removed) = (count('+'), count('-'));
    let changed: Vec<usize> = (0..all.len()).filter(|at| all[*at].0 != ' ').collect();
    let (mut lines, mut last) = (Vec::new(), None);
    for (at, (mark, number, text)) in all.iter().enumerate() {
        let next = changed.partition_point(|change| change + AROUND < at);
        if changed.get(next).is_none_or(|change| *change > at + AROUND) {
            continue;
        }
        if last.is_some_and(|last| last + 1 < at) {
            lines.push(Line::styled("    ⋯", QUIET));
        }
        last = Some(at);
        let style = match mark {
            '+' => Style::new().fg(Color::Green),
            '-' => Style::new().fg(Color::Red),
            _ => Style::new(),
        };
        let start = Span::styled(format!("{number:>4} "), QUIET);
        lines.push(Line::from(vec![start, Span::styled(format!("{mark} {}", plain(text)), style)]));
    }
    (lines, added, removed)
}

#[cfg(test)]
mod tests {
    use ratatui_core::style::Stylize;

    use super::*;

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn long_lines_break_between_words() {
        let line =
            Line::from(vec![Span::raw("the pump is "), Span::raw("hot").bold(), Span::raw(", so stop")]);
        assert_eq!(texts(&wrap(&line, 14, 2)), ["the pump is", "  hot, so stop"]);
        assert_eq!(texts(&wrap(&Line::raw("abcdefghij"), 4, 0)), ["abcd", "efgh", "ij"]);
        assert_eq!(texts(&wrap(&Line::raw("日本語日本"), 5, 0)), ["日本", "語日", "本"]);
        assert_eq!(texts(&wrap(&Line::raw(""), 5, 0)), [""]);
        assert_eq!(texts(&wrap(&Line::raw("  in"), 9, 0)), ["  in"]);
        for columns in 4..40 {
            let text = "a mix of långa ord, 日本語 and x/very/long/path/without/spaces.txt";
            for line in wrap(&Line::raw(text), columns, 2) {
                assert!(line.width() <= columns, "{columns}: {line}");
            }
        }
    }

    #[test]
    fn markdown_is_shown() {
        let text = "# Pumps\n\n- **one** is `ok`\n  - a * b * c\n```sh\nls **\n```\n| a | bb |\n|---|:--|\n| **ccc** | d |\nend *";
        let lines = markdown(text);
        assert_eq!(
            texts(&lines).iter().map(|line| line.trim_end()).collect::<Vec<_>>(),
            ["Pumps", "", "• one is ok", "  • a * b * c", "  ls **", "a    bb", "ccc  d", "end *"]
        );
        assert!(lines[2].spans[2].style.add_modifier.contains(Modifier::BOLD));
        // A text that is still being written is fine too.
        for end in 0..text.len() {
            markdown(&text[..end]);
        }
    }

    #[test]
    fn a_text_cannot_control_the_terminal() {
        assert_eq!(plain("a\x1b[2J\u{202e}b\r\u{9b}"), "a\u{fffd}[2J\u{fffd}b\u{fffd}\u{fffd}");
    }

    #[test]
    fn a_change_is_shown_with_what_is_around() {
        let old: String = (1..=20).map(|number| format!("line {number}\n")).collect();
        let new = old.replace("line 5\n", "line five\nand more\n").replace("line 15\n", "");
        let (lines, added, removed) = diff(&old, &new);
        assert_eq!((added, removed), (2, 2));
        let expected = [
            "   3   line 3",
            "   4   line 4",
            "   5 - line 5",
            "   5 + line five",
            "   6 + and more",
            "   7   line 6",
            "   8   line 7",
            "    ⋯",
            "  14   line 13",
            "  15   line 14",
            "  16 - line 15",
            "  16   line 16",
            "  17   line 17",
        ];
        assert_eq!(texts(&lines), expected);
        assert_eq!(diff("a\n", "a\n").0.len(), 0);
        assert_eq!(texts(&diff("", "a\n").0), ["   1 + a"]);
    }
}
