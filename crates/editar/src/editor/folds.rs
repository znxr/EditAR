use std::{ops::Range, sync::Arc};

use ropey::Rope;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Region {
    pub header: usize,
    pub end: usize,
    pub level: usize,
}

#[derive(Clone, Default)]
pub struct Hidden(Arc<Vec<(Range<usize>, usize)>>);

impl Hidden {
    pub fn new(mut ranges: Vec<Range<usize>>) -> Self {
        ranges.retain(|range| !range.is_empty());
        ranges.sort_by_key(|range| range.start);
        let mut merged: Vec<(Range<usize>, usize)> = Vec::new();
        for range in ranges {
            match merged.last_mut() {
                Some((last, _)) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push((range, 0)),
            }
        }
        let mut before = 0;
        for (range, count) in &mut merged {
            *count = before;
            before += range.len();
        }
        Self(Arc::new(merged))
    }

    fn at(&self, line: usize) -> Option<&(Range<usize>, usize)> {
        self.0[..self.0.partition_point(|(range, _)| range.start <= line)].last()
    }

    pub fn containing(&self, line: usize) -> Option<Range<usize>> {
        self.at(line)
            .map(|(range, _)| range.clone())
            .filter(|range| range.contains(&line))
    }

    pub fn total(&self) -> usize {
        self.0
            .last()
            .map_or(0, |(range, before)| before + range.len())
    }

    pub fn row(&self, line: usize) -> usize {
        match self.at(line) {
            Some((range, before)) if range.contains(&line) => {
                (range.start - before).saturating_sub(1)
            }
            Some((range, before)) => line - before - range.len(),
            None => line,
        }
    }

    pub fn line(&self, row: usize) -> usize {
        let ix = self
            .0
            .partition_point(|(range, before)| range.start - before <= row);
        row + ix
            .checked_sub(1)
            .map_or(0, |ix| self.0[ix].1 + self.0[ix].0.len())
    }
}

fn indent(rope: &Rope, line: usize) -> Option<usize> {
    let mut width = 0;
    for c in rope.line(line).chars() {
        match c {
            ' ' => width += 1,
            '\t' => width += 4,
            '\n' | '\r' => return None,
            _ => return Some(width),
        }
    }
    None
}

fn opens_alone(rope: &Rope, line: usize) -> bool {
    rope.line(line)
        .chars()
        .filter(|c| !c.is_whitespace())
        .eq(['{'])
}

pub fn regions(rope: &Rope) -> Vec<Region> {
    let mut out: Vec<Region> = Vec::new();
    let mut open: Vec<(usize, usize, Option<usize>)> = Vec::new();
    let mut previous: Option<(usize, usize)> = None;
    for line in 0..rope.len_lines() {
        let Some(width) = indent(rope, line) else {
            continue;
        };
        if let Some((last, depth)) = previous {
            while open.last().is_some_and(|(_, inner, _)| *inner >= width) {
                if let Some((_, _, Some(ix))) = open.pop() {
                    out[ix].end = last;
                }
            }
            if width > depth {
                let before = (0..last)
                    .rev()
                    .take(3)
                    .find_map(|line| indent(rope, line).map(|width| (line, width)));
                let header = match before {
                    Some((above, width)) if width == depth && opens_alone(rope, last) => above,
                    _ => last,
                };
                let level = open.len() + 1;
                out.push(Region {
                    header,
                    end: line,
                    level,
                });
                open.push((header, depth, Some(out.len() - 1)));
            }
        }
        previous = Some((line, width));
    }
    if let Some((last, _)) = previous {
        for (_, _, ix) in open {
            if let Some(ix) = ix {
                out[ix].end = last;
            }
        }
    }
    out
}

pub fn foldable(rope: &Rope, line: usize) -> bool {
    let Some(width) = indent(rope, line) else {
        return false;
    };
    let mut after = (line + 1..rope.len_lines())
        .take(30)
        .filter_map(|line| indent(rope, line).map(|width| (line, width)));
    let Some((next, inner)) = after.next() else {
        return false;
    };
    let wrapped = inner == width
        && opens_alone(rope, next)
        && after.next().is_some_and(|(_, inner)| inner > width);
    let claimed = opens_alone(rope, line)
        && (0..line)
            .rev()
            .take(3)
            .find_map(|line| indent(rope, line))
            .is_some_and(|above| above == width);
    wrapped || (inner > width && !claimed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "class A\n{\n    public function x()\n    {\n        if (a) {\n            b();\n        }\n\n    }\n\n    public $y = [\n        1,\n    ];\n}\n";

    #[test]
    fn nested_regions() {
        let rope = Rope::from_str(TEXT);
        let found: Vec<_> = regions(&rope)
            .iter()
            .map(|region| (region.header, region.end, region.level))
            .collect();
        assert_eq!(found, [(0, 12, 1), (2, 6, 2), (4, 5, 3), (10, 11, 2)]);
        for line in 0..rope.len_lines() {
            assert_eq!(
                foldable(&rope, line),
                found.iter().any(|region| region.0 == line),
                "line {line}"
            );
        }
    }

    #[test]
    fn rows_skip_hidden_lines() {
        let hidden = Hidden::new(vec![3..6, 10..12, 4..5]);
        assert_eq!(hidden.total(), 5);
        for line in (0..3).chain(6..10).chain(12..20) {
            assert_eq!(hidden.line(hidden.row(line)), line);
        }
        assert_eq!(
            (hidden.row(2), hidden.row(4), hidden.row(6), hidden.row(12)),
            (2, 2, 3, 7)
        );
        assert_eq!(hidden.containing(11), Some(10..12));
        assert_eq!(hidden.containing(12), None);
        let top = Hidden::new(std::iter::once(1..4).collect());
        assert_eq!((top.row(1), top.line(1)), (0, 4));
    }
}
