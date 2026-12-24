use crate::windows::{Coverage, Rect, Windows};
use std::io::{Error, ErrorKind, Result};

#[derive(Debug)]
pub struct Block {
    pub bounds: Rect,
    pub text: String,
}

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidData, "Invalid Tesseract TSV output")
}

// Word rows are already in reading order. Use their union to exclude whitespace
// and image regions that Tesseract sometimes includes in its block bounds.
pub fn parse(
    tsv: &str,
    (width, height): (u32, u32),
    windows: &Windows,
    scale: u32,
) -> Result<Vec<Block>> {
    let mut rows = tsv.lines();
    if !rows
        .next()
        .is_some_and(|header| header.starts_with("level\tpage_num\t"))
    {
        return Err(invalid());
    }
    let mut blocks: Vec<Block> = Vec::new();
    let mut group = None;
    let mut has_window = false;
    let mut first = 0;
    let mut lines = Vec::new();
    for row in rows.filter(|row| !row.is_empty()) {
        let fields: [&str; 12] = row
            .splitn(12, '\t')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| invalid())?;
        let [level, page, block, paragraph, line, _, x, y, w, h, _, text] = fields;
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
        let coverage = windows.coverage(bounds);
        if coverage == Coverage::CrossesEdge {
            // A single OCR token spanning windows cannot be safely split from TSV.
            continue;
        }
        has_window |= coverage == Coverage::Inside;
        let id = (page, block);
        let row_id = (paragraph, line);
        if group != Some(id) {
            first = blocks.len();
            group = Some(id);
        }

        // Rows may alternate between windows in one Tesseract block.
        if coverage == Coverage::Inside
            && let Some(index) = (first..blocks.len())
                .rev()
                .find(|&i| windows.coverage(blocks[i].bounds.union(bounds)) == Coverage::Inside)
        {
            let current = &mut blocks[index];
            current.bounds = current.bounds.union(bounds);
            current
                .text
                .push(if lines[index] == row_id { ' ' } else { '\n' });
            current.text.push_str(text);
            lines[index] = row_id;
        } else {
            blocks.push(Block {
                bounds,
                text: text.into(),
            });
            lines.push(row_id);
        }
    }
    if !has_window {
        return Ok(blocks);
    }
    let mut blocks = join_lines(blocks, windows);
    for block in &mut blocks {
        let padded = block.bounds.padded((width, height));
        if windows.coverage(padded) == Coverage::Inside {
            block.bounds = padded;
        }
    }
    Ok(blocks)
}

// Sparse recognition returns each line independently. Keep columns separate
// and only continue a paragraph across a small, left-aligned vertical gap.
fn join_lines(mut lines: Vec<Block>, windows: &Windows) -> Vec<Block> {
    lines.sort_by_key(|line| (line.bounds.y, line.bounds.x));
    let mut groups: Vec<(Block, Rect)> = Vec::new();
    for line in lines {
        let b = line.bounds;
        let previous = groups.iter_mut().rev().find(|(group, last)| {
            let height = last.height.max(b.height);
            let gap = b.y.saturating_sub(last.y + last.height);
            b.y >= last.y + last.height
                && gap <= height
                && height <= 2 * last.height.min(b.height)
                && b.x.abs_diff(group.bounds.x) <= height
                && b.x < last.x + last.width
                && last.x < b.x + b.width
                && windows.coverage(group.bounds.union(b)) == Coverage::Inside
        });
        if let Some((group, last)) = previous {
            group.text.push('\n');
            group.text.push_str(&line.text);
            group.bounds = group.bounds.union(b);
            *last = b;
        } else {
            groups.push((line, b));
        }
    }
    groups.into_iter().map(|(block, _)| block).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(tsv: &str, size: (u32, u32)) -> Result<Vec<Block>> {
        let frame = (0, 0, size.0 as i32, size.1 as i32);
        super::parse(
            tsv,
            size,
            &Windows::project(frame, [frame], size).unwrap(),
            1,
        )
    }
    const HEADER: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n";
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
            (40, 5, 1, "Left"),
            (51, 5, 1, "Right"),
            (40, 20, 2, "A"),
            (51, 20, 2, "B"),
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
        assert_eq!(unknown.len(), 4);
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
}
