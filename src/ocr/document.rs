// SPDX-License-Identifier: GPL-3.0-or-later

use crate::windows::{Coverage, Rect, Windows};
use std::{
    io::{Error, ErrorKind, Result},
    ops::Range,
};

#[derive(Debug)]
pub(crate) struct Block {
    bounds: Rect,
    text: String,
    symbols: Vec<Symbol>,
}

#[derive(Debug)]
struct Symbol {
    bounds: Rect,
    bytes: Range<usize>,
}

// Word rows are already in reading order. Use their union to exclude whitespace
// and image regions that Tesseract sometimes includes in its block bounds.
pub(super) fn parse(
    tsv: &str,
    (width, height): (u32, u32),
    windows: &Windows,
    scale: u32,
) -> Result<Vec<Block>> {
    let mut rows = tsv.lines();
    // Both engines append makebox records after the TSV in recognition order.
    let mut boxes = tsv
        .lines()
        .skip_while(|row| row.contains('\t') || row.is_empty());
    if !rows
        .next()
        .is_some_and(|header| header.starts_with("level\tpage_num\t"))
    {
        return Err(invalid());
    }
    let mut blocks: Vec<Block> = Vec::new();
    let mut group = None;
    let mut first = 0;
    for row in rows.filter(|row| !row.is_empty()) {
        if !row.contains('\t') {
            if row.split_whitespace().count() != 6 {
                return Err(invalid());
            }
            break;
        }
        let fields: [&str; 12] = row
            .splitn(12, '\t')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| invalid())?;
        let [level, page, block, para, line, word, x, y, w, h, _, text] = fields;
        if level != "5" || text.trim().is_empty() {
            continue;
        }
        let number = |field: &str| field.parse::<u32>().map_err(|_| invalid());
        let bounds = Rect {
            x: number(x)?,
            y: number(y)?,
            width: number(w)?,
            height: number(h)?,
        };
        if bounds.width == 0
            || bounds.height == 0
            || bounds.width > (width * scale).saturating_sub(bounds.x)
            || bounds.height > (height * scale).saturating_sub(bounds.y)
        {
            return Err(invalid());
        }

        // Round the leading edges down and trailing edges up in screenshot pixels.
        let bounds = Rect {
            x: bounds.x / scale,
            y: bounds.y / scale,
            width: (bounds.x + bounds.width).div_ceil(scale) - bounds.x / scale,
            height: (bounds.y + bounds.height).div_ceil(scale) - bounds.y / scale,
        };
        let token = token(bounds, text, &mut boxes, scale);
        let coverage = windows.coverage(bounds);
        if coverage == Coverage::CrossesEdge {
            // A single OCR token spanning windows cannot be safely split from TSV.
            continue;
        }
        let id = (page, block, para, line);
        if group != Some(id) {
            first = blocks.len();
            group = Some(id);
        }

        // Words may alternate between known windows. Without geometry,
        // only extend the most recent line across a word-sized gap.
        let previous = (first..blocks.len()).rev().find(|&i| {
            let line = blocks[i].bounds;
            match windows.coverage(line.union(bounds)) {
                Coverage::Inside => true,
                Coverage::Unknown => {
                    word != "1"
                        && i + 1 == blocks.len()
                        && bounds.x >= line.x
                        && bounds.x.saturating_sub(line.x + line.width)
                            <= line.height.max(bounds.height)
                }
                Coverage::CrossesEdge => false,
            }
        });
        if let Some(index) = previous {
            let current = &mut blocks[index];
            current.bounds = current.bounds.union(bounds);
            current.append(&token, ' ');
        } else {
            blocks.push(token);
        }
    }
    blocks.sort_by_key(|b| (b.bounds.y, b.bounds.x));
    let mut blocks = join_lines(blocks, windows);
    let bounds: Vec<_> = blocks.iter().map(|b| b.bounds).collect();
    for block in &mut blocks {
        block.bounds = block.bounds.padded((width, height), &bounds, windows);
    }
    Ok(blocks)
}

impl Block {
    pub(crate) fn bounds(&self) -> Rect {
        self.bounds
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    // Return a boundary between symbols, independent of UTF-8 byte lengths.
    pub(crate) fn caret(&self, (x, y): (f64, f64)) -> usize {
        let Some((i, symbol)) = self.symbols.iter().enumerate().min_by_key(|(_, s)| {
            let b = s.bounds;
            let dx = x - (b.x as f64 + b.width as f64 / 2.);
            let dy = y - (b.y as f64 + b.height as f64 / 2.);
            (dy.abs() as u32, dx.abs() as u32)
        }) else {
            return 0;
        };
        let b = symbol.bounds;
        i + usize::from(x >= b.x as f64 + b.width as f64 / 2.)
    }

    pub(crate) fn selected(&self, range: Range<usize>) -> &str {
        let symbols = &self.symbols[range];
        match (symbols.first(), symbols.last()) {
            (Some(first), Some(last)) => &self.text[first.bytes.start..last.bytes.end],
            _ => "",
        }
    }

    pub(crate) fn highlights(&self, range: Range<usize>) -> impl Iterator<Item = Rect> + '_ {
        self.symbols[range]
            .chunk_by(|a, b| !self.text[a.bytes.end..b.bytes.start].contains('\n'))
            .map(|row| row.iter().fold(row[0].bounds, |r, s| r.union(s.bounds)))
    }
}

fn token<'a>(
    bounds: Rect,
    text: &str,
    boxes: &mut impl Iterator<Item = &'a str>,
    scale: u32,
) -> Block {
    let mut block = Block::new(bounds, text);
    let count = text.chars().count() as u64;
    let edge = |i: usize| bounds.x + (bounds.width as u64 * i as u64 / count) as u32;
    let mut end = 0;
    for (i, (start, ch)) in text.char_indices().enumerate() {
        if start < end || ch.is_whitespace() {
            continue;
        }
        let (bounds, len) = boxes
            .next()
            .and_then(|row| symbol_box(row, &text[start..], bounds, scale))
            .unwrap_or_else(|| {
                // Older helpers only emit TSV. Estimate positions inside this token.
                let x = edge(i);
                (
                    Rect {
                        x,
                        width: (edge(i + 1) - x).max(1),
                        ..bounds
                    },
                    ch.len_utf8(),
                )
            });
        end = start + len;
        block.symbols.push(Symbol {
            bounds,
            bytes: start..end,
        });
    }
    block
}

// Keep the original fragments until grouping is complete. A new fragment
// can bridge existing groups or expand a rectangle over another one.
fn join_lines(lines: Vec<Block>, windows: &Windows) -> Vec<Block> {
    let mut groups: Vec<(Rect, Vec<Block>)> = Vec::new();
    for line in lines {
        let mut bounds = line.bounds;
        let mut parts = vec![line];
        while let Some(i) = groups.iter().position(|(other, earlier)| {
            let marker = list_marker(earlier, bounds);
            if !(marker || bounds.near(*other)) || starts_item(earlier, &parts) {
                return false;
            }
            match windows.coverage(bounds.union(*other)) {
                Coverage::Inside => true,
                Coverage::Unknown => {
                    marker || earlier.iter().any(|line| same_column(line.bounds, bounds))
                }
                Coverage::CrossesEdge => false,
            }
        }) {
            let (other, mut earlier) = groups.swap_remove(i);
            bounds = bounds.union(other);
            earlier.append(&mut parts);
            parts = earlier;
        }
        groups.push((bounds, parts));
    }
    groups.sort_by_key(|(b, _)| (b.y, b.x));
    groups
        .into_iter()
        .map(|(bounds, parts)| reading_order(bounds, parts))
        .collect()
}

fn reading_order(bounds: Rect, mut parts: Vec<Block>) -> Block {
    parts.sort_by_key(|p| (p.bounds.y, p.bounds.x));
    let mut block = Block::new(bounds, "");
    let mut rest = parts.as_mut_slice();
    while let Some(first) = rest.first() {
        let top = first.bounds;
        // Slight differences in baseline are common even within a single row.
        let count = rest
            .iter()
            .take_while(|p| {
                let overlap = (top.y + top.height).saturating_sub(p.bounds.y);
                overlap * 2 >= top.height.min(p.bounds.height)
            })
            .count();
        let (row, remaining) = rest.split_at_mut(count);
        row.sort_by_key(|p| p.bounds.x);
        let line = row.iter().fold(top, |b, p| b.union(p.bounds));
        let first = block.symbols.len();
        for (i, part) in row.iter().enumerate() {
            block.append(part, if i == 0 { '\n' } else { ' ' });
        }
        for symbol in &mut block.symbols[first..] {
            symbol.bounds.y = line.y;
            symbol.bounds.height = line.height;
        }
        rest = remaining;
    }
    block
}

// A bullet or number may be separated from its title by an icon.
fn list_marker(parts: &[Block], title: Rect) -> bool {
    let [marker] = parts else { return false };
    let b = marker.bounds;
    b.width <= 2 * b.height
        && title.width >= 4 * b.height
        && title.x >= b.x + b.width
        && title.x - (b.x + b.width) <= (5 * b.height / 2).min(60)
        && b.y.abs_diff(title.y) <= b.height / 2
        && !marker.text.chars().any(char::is_alphabetic)
}

// A larger line returning to the margin after an indented caption or a
// wider gap starts another item, even if their padded outlines touch.
fn starts_item(previous: &[Block], following: &[Block]) -> bool {
    if previous.len() < 2 {
        return false;
    }
    let last = previous.iter().max_by_key(|p| p.bounds.y).unwrap().bounds;
    let next = first_row(following);
    let gap = next.y.saturating_sub(last.y + last.height);
    if gap == 0 {
        return false;
    }
    let first = first_row(previous);
    let indent = last.x.saturating_sub(first.x);
    (indent >= last.height || gap > last.height / 2)
        && next.x <= first.x + first.height
        && last.height * 6 <= first.height * 5
        && last.height < next.height
}

// When no window owns either line, require a shared column. A narrow
// gutter between two panes should never be enough to merge them.
fn same_column(a: Rect, b: Rect) -> bool {
    let overlap = (a.x + a.width)
        .min(b.x + b.width)
        .saturating_sub(a.x.max(b.x));
    let height = a.height.min(b.height);
    a.near(b)
        && overlap >= a.width.min(b.width).div_ceil(2)
        && (a.x.abs_diff(b.x) <= 3 * height
            || (a.x + a.width / 2).abs_diff(b.x + b.width / 2) <= height)
}

// Include detached list markers when measuring the first row.
fn first_row(parts: &[Block]) -> Rect {
    let top = parts.iter().min_by_key(|p| p.bounds.y).unwrap().bounds;
    parts
        .iter()
        .map(|p| p.bounds)
        .filter(|b| b.y < top.y + top.height / 2)
        .fold(top, Rect::union)
}

impl Block {
    #[cfg(test)]
    pub(crate) fn for_test(x: u32, y: u32, width: u32, height: u32, text: &str) -> Self {
        Self::new(
            Rect {
                x,
                y,
                width,
                height,
            },
            text,
        )
    }

    fn new(bounds: Rect, text: &str) -> Self {
        Self {
            bounds,
            text: text.into(),
            symbols: Vec::new(),
        }
    }

    fn append(&mut self, other: &Self, separator: char) {
        if !self.text.is_empty() {
            self.text.push(separator);
        }
        let offset = self.text.len();
        self.symbols.extend(other.symbols.iter().map(|s| Symbol {
            bounds: s.bounds,
            bytes: s.bytes.start + offset..s.bytes.end + offset,
        }));
        self.text.push_str(&other.text);
    }
}

// Use the parent line for vertical hit testing. Individual letter heights
// vary enough to make dragging across a row unreliable.
fn symbol_box(row: &str, remaining: &str, bounds: Rect, scale: u32) -> Option<(Rect, usize)> {
    let mut fields = row.split_whitespace();
    let label = fields.next()?;
    let x = (fields.next()?.parse::<u32>().ok()? / scale).max(bounds.x);
    let right = fields
        .nth(1)?
        .parse::<u32>()
        .ok()?
        .div_ceil(scale)
        .min(bounds.x + bounds.width);
    if x >= right || !remaining.starts_with(label) {
        return None;
    }
    Some((
        Rect {
            x,
            width: right - x,
            ..bounds
        },
        label.len(),
    ))
}

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidData, "Invalid OCR TSV output")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n";

    #[test]
    fn scaled_boxes_keep_multi_codepoint_symbols_intact() {
        let rows = format!(
            "{HEADER}5\t1\t1\t1\t1\t1\t20\t20\t80\t40\t95\tWe\u{301}i\nW 20 20 66 60 0\ne\u{301} 66 20 90 60 0\ni 90 20 100 60 0"
        );
        let block = super::parse(&rows, (100, 40), &Windows::default(), 2)
            .unwrap()
            .pop()
            .unwrap();
        let range = block.caret((33., 20.))..block.caret((45., 20.));
        assert_eq!(block.selected(range.clone()), "e\u{301}");
        assert_eq!(block.highlights(range).next().unwrap().width, 12);
    }

    #[test]
    fn retains_lines_and_word_bounds() {
        let rows = "5\t1\t1\t1\t1\t1\t5\t2\t4\t3\t95\tCode\n5\t1\t1\t1\t1\t2\t10\t2\t6\t3\t99\t827491\n5\t1\t1\t1\t2\t1\t4\t6\t3\t2\t95\tExpires\n5\t1\t2\t1\t1\t1\t30\t9\t3\t2\t90\tNext";
        let blocks = parse(&format!("{HEADER}{rows}"), (40, 15)).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "Code 827491\nExpires");
        assert!(blocks[0].bounds.contains((4., 2.)));
        assert!(!blocks[0].bounds.contains((21., 13.)));
        assert!(parse(&format!("{HEADER}{rows}"), (10, 10)).is_err());
    }

    #[test]
    fn repeated_headlines_keep_their_own_captions_and_separate_outlines() {
        // Two adjacent items from a 4K browser capture, in detector order.
        let mut rows = HEADER.to_owned();
        for (id, x, y, w, h, text) in [
            (1, 386, 1762, 666, 33, "second caption"),
            (2, 298, 1713, 440, 54, "second title"),
            (3, 386, 1671, 517, 33, "first caption"),
            (4, 298, 1622, 776, 54, "first title"),
        ] {
            rows.push_str(&format!(
                "5\t1\t{id}\t1\t1\t1\t{x}\t{y}\t{w}\t{h}\t-1\t{text}\n"
            ));
        }
        let blocks = parse(&rows, (3840, 2160)).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "first title\nfirst caption");
        assert_eq!(blocks[1].text, "second title\nsecond caption");
        assert!(!blocks[0].bounds.intersects(blocks[1].bounds));
    }

    #[test]
    fn detached_number_belongs_to_the_following_headline() {
        let mut rows = HEADER.to_owned();
        for (id, x, y, w, h, text) in [
            (1, 392, 1000, 1181, 32, "Title"),
            (2, 391, 1043, 652, 22, "Caption"),
            (3, 307, 1087, 34, 24, "10"),
            (4, 391, 1091, 681, 32, "Next"),
            (5, 391, 1134, 547, 22, "Details"),
        ] {
            rows.push_str(&format!(
                "5\t1\t{id}\t1\t1\t1\t{x}\t{y}\t{w}\t{h}\t95\t{text}\n"
            ));
        }
        let blocks = parse(&rows, (3840, 2160)).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1].text, "10 Next\nDetails");
    }

    #[test]
    fn overlapping_lines_and_a_late_bridge_form_one_ordered_block() {
        let mut rows = HEADER.to_owned();
        // The right fragment is higher. A middle fragment connects both sides.
        for (id, x, y, width, text) in [
            (1, 85, 10, 28, "right"),
            (2, 10, 11, 25, "left"),
            (3, 55, 12, 10, "middle"),
            (4, 32, 23, 50, "indented"),
            (5, 36, 49, 36, "below"),
            (6, 155, 10, 40, "column"),
        ] {
            rows.push_str(&format!(
                "5\t1\t{id}\t1\t1\t1\t{x}\t{y}\t{width}\t14\t95\t{text}\n"
            ));
        }
        let blocks = parse(&rows, (200, 100)).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "left middle right\nindented\nbelow");
        assert_eq!(blocks[1].text, "column");
        assert_eq!(
            blocks[0].bounds,
            Rect {
                x: 5,
                y: 5,
                width: 113,
                height: 63
            }
        );
    }

    #[test]
    fn touching_outlines_merge_unless_a_window_intervenes() {
        let desktop = (0, 0, 100, 50);
        let rows = format!(
            "{HEADER}5\t1\t1\t1\t1\t1\t10\t10\t20\t6\t95\tone\n5\t1\t2\t1\t1\t1\t40\t10\t20\t6\t95\ttwo"
        );
        let blocks = parse(&rows, (100, 50)).unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text, "one two");

        let layout = Windows::project(desktop, [(34, 0, 2, 50), desktop], (100, 50))
            .unwrap()
            .stacked();
        let blocks = super::parse(&rows, (100, 50), &layout, 1).unwrap();
        assert_eq!(blocks.len(), 2);
    }

    #[test]
    fn scaled_sparse_lines_join_only_within_a_window() {
        let layout = Windows::project(
            (0, 0, 100, 60),
            [(0, 0, 100, 30), (0, 30, 100, 30)],
            (100, 60),
        )
        .unwrap();
        let mut rows = HEADER.to_owned();
        for (id, x, y, text) in [
            (1, 21, 15, "One"),
            (2, 110, 15, "Column"),
            (3, 21, 39, "Two"),
            (4, 21, 63, "Below"),
        ] {
            rows.push_str(&format!(
                "5\t1\t{id}\t1\t1\t1\t{x}\t{y}\t40\t16\t95\t{text}\n"
            ));
        }
        let blocks = super::parse(&rows, (100, 60), &layout, 2).unwrap();
        assert_eq!(
            blocks.iter().map(|b| b.text.as_str()).collect::<Vec<_>>(),
            ["One\nTwo", "Column", "Below"]
        );
        // Padding would cross the window edge, so these are the raw word bounds.
        assert_eq!(
            blocks[0].bounds,
            Rect {
                x: 10,
                y: 7,
                width: 21,
                height: 21
            }
        );
    }

    #[test]
    fn interleaved_lines_stay_in_their_own_windows() {
        let layout = Windows::project(
            (0, 0, 100, 50),
            [(0, 0, 50, 50), (50, 0, 50, 50)],
            (100, 50),
        )
        .unwrap();
        let mut rows = HEADER.to_owned();
        for (x, y, line, text) in [
            (51, 20, 2, "B"),
            (51, 5, 1, "Right"),
            (40, 20, 2, "A"),
            (40, 5, 1, "Left"),
        ] {
            rows.push_str(&format!(
                "5\t1\t1\t1\t{line}\t1\t{x}\t{y}\t8\t8\t90\t{text}\n"
            ));
        }
        let blocks = super::parse(&rows, (100, 50), &layout, 1).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "Left\nA");
        assert_eq!(blocks[1].text, "Right\nB");
        assert!(
            blocks
                .iter()
                .all(|b| layout.coverage(b.bounds) == Coverage::Inside)
        );
        let unknown = super::parse(&rows, (100, 50), &Windows::default(), 1).unwrap();
        assert!(
            unknown
                .iter()
                .map(|b| b.text.as_str())
                .eq(["Left\nA", "Right\nB"])
        );
    }

    #[test]
    fn missing_layout_groups_paragraphs_and_preserves_selection() {
        let rows = format!(
            "{HEADER}5\t1\t1\t1\t1\t1\t10\t10\t40\t12\t90\tCode\n\
            5\t1\t1\t1\t1\t2\t55\t10\t60\t12\t90\t827491\n\
            5\t1\t1\t1\t1\t3\t145\t10\t50\t12\t90\tOther\n\
            5\t1\t2\t1\t1\t1\t10\t28\t70\t12\t90\tExpires\n\
            5\t1\t3\t1\t1\t1\t15\t46\t50\t12\t90\ttoday\n\
            5\t1\t4\t1\t1\t1\t10\t90\t40\t12\t90\tNext"
        );
        let blocks = super::parse(&rows, (220, 120), &Windows::default(), 1).unwrap();
        assert_eq!(blocks.len(), 3);
        let paragraph = &blocks[0];
        assert_eq!(paragraph.text, "Code 827491\nExpires\ntoday");
        assert_eq!(
            paragraph.selected(paragraph.caret((55., 16.))..paragraph.caret((80., 34.))),
            "827491\nExpires"
        );
        assert_eq!(blocks[1].text, "Other");
        assert_eq!(blocks[2].text, "Next");
    }

    #[test]
    fn never_joins_across_an_occluding_window() {
        let desktop = (0, 0, 100, 50);
        let layout = Windows::project(desktop, [(40, 0, 20, 50), desktop], (100, 50))
            .unwrap()
            .stacked();
        let mut rows = HEADER.to_owned();
        for (x, text) in [
            (10, "Left"),
            (35, "straddling"),
            (45, "Front"),
            (80, "Right"),
        ] {
            rows.push_str(&format!("5\t1\t1\t1\t1\t1\t{x}\t10\t10\t8\t90\t{text}\n"));
        }
        let blocks = super::parse(&rows, (100, 50), &layout, 1).unwrap();
        assert_eq!(
            blocks.iter().map(|b| b.text.as_str()).collect::<Vec<_>>(),
            ["Left", "Front", "Right"]
        );
    }

    #[test]
    fn empty_and_invalid_are_distinct() {
        assert!(parse(HEADER, (1, 1)).unwrap().is_empty());
        assert!(parse("invalid", (1, 1)).is_err());
        assert!(parse(&format!("{HEADER}5\t1"), (1, 1)).is_err());
    }

    fn parse(tsv: &str, size: (u32, u32)) -> Result<Vec<Block>> {
        let frame = (0, 0, size.0 as i32, size.1 as i32);
        super::parse(
            tsv,
            size,
            &Windows::project(frame, [frame], size).unwrap(),
            1,
        )
    }
}
