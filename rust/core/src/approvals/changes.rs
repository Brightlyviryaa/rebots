//! How a change of a bot's instructions is shown to the person who allows it. Mirrors
//! `packages/core/src/bots/instruction-diff.ts`.

use crate::js::trim;

/// Stands where a secret was taken out of a text.
const REDACTED: &str = "[redacted]";
/// How many unchanged lines are shown around a change.
const AROUND: usize = 2;
/// Past this many removed and added lines, everything that is not shared is shown as replaced.
const MOST_CHANGED: i64 = 500;

#[derive(Clone, Copy, PartialEq)]
enum Sign {
    Same,
    Removed,
    Added,
}

#[derive(Clone, Copy)]
struct Line<'a> {
    sign: Sign,
    text: &'a str,
}

impl Line<'_> {
    fn shown(&self) -> String {
        let sign = match self.sign {
            Sign::Same => ' ',
            Sign::Removed => '-',
            Sign::Added => '+',
        };
        format!("{sign} {}", self.text)
    }
}

fn all<'a>(sign: Sign, texts: &[&'a str]) -> impl Iterator<Item = Line<'a>> {
    texts.iter().map(move |&text| Line { sign, text })
}

/// Whether a line stayed. What was taken out of one may be a real secret on one side and the same
/// text typed out on the other, so such a line never counts as unchanged.
fn stayed(before: Option<&&str>, after: Option<&&str>) -> bool {
    before.is_some_and(|line| after == Some(line) && !line.contains(REDACTED))
}

fn at<'l, 'a>(lines: &'l [&'a str], index: i64) -> Option<&'l &'a str> {
    lines.get(usize::try_from(index).ok()?)
}

/// How far into the text before the best way with so many changed lines gets, on each of the
/// diagonals such a way can end on.
struct Round {
    changed: i64,
    reached: Vec<i64>,
}

impl Round {
    fn on(&self, diagonal: i64) -> i64 {
        let index = usize::try_from((diagonal + self.changed) / 2).ok();
        let reached = index.and_then(|index| self.reached.get(index));
        reached.copied().unwrap_or_default()
    }

    /// Whether the best way with one more change that ends on the diagonal last added a line.
    fn adds(&self, diagonal: i64) -> bool {
        let changed = self.changed + 1;
        diagonal == -changed || diagonal != changed && self.on(diagonal - 1) < self.on(diagonal + 1)
    }
}

/// The fewest removed and added lines between two texts (Myers' algorithm), so that the work grows
/// with how much changed. Nothing when that is too much.
fn shortest<'a>(before: &[&'a str], after: &[&'a str]) -> Option<Vec<Line<'a>>> {
    let (ends, ends_after) = (count(before), count(after));
    let mut rounds: Vec<Round> = Vec::new();
    for changed in 0..=MOST_CHANGED.min(ends + ends_after) {
        let mut reached = Vec::new();
        let mut diagonal = -changed;
        while diagonal <= changed {
            let mut x = match rounds.last() {
                None => 0,
                Some(last) if last.adds(diagonal) => last.on(diagonal + 1),
                Some(last) => last.on(diagonal - 1) + 1,
            };
            while stayed(at(before, x), at(after, x - diagonal)) {
                x += 1;
            }
            reached.push(x);
            if x >= ends && x - diagonal >= ends_after {
                return Some(walk_back(before, after, &rounds));
            }
            diagonal += 2;
        }
        rounds.push(Round { changed, reached });
    }
    None
}

fn count(lines: &[&str]) -> i64 {
    i64::try_from(lines.len()).unwrap_or(i64::MAX / 2)
}

/// The lines of the way that `rounds` led to, from its end to its start and then turned around.
fn walk_back<'a>(before: &[&'a str], after: &[&'a str], rounds: &[Round]) -> Vec<Line<'a>> {
    let mut lines = Vec::new();
    let (mut x, mut y) = (count(before), count(after));
    let keep = |x: &mut i64, y: &mut i64, to: (i64, i64), lines: &mut Vec<Line<'a>>| {
        while *x > to.0 && *y > to.1 {
            (*x, *y) = (*x - 1, *y - 1);
            let kept = at(before, *x).map(|&text| Line {
                sign: Sign::Same,
                text,
            });
            lines.extend(kept);
        }
    };
    for last in rounds.iter().rev() {
        let diagonal = x - y;
        if last.adds(diagonal) {
            let from = last.on(diagonal + 1);
            keep(&mut x, &mut y, (from, from - diagonal), &mut lines);
            y -= 1;
            lines.extend(at(after, y).map(|&text| Line {
                sign: Sign::Added,
                text,
            }));
        } else {
            let from = last.on(diagonal - 1);
            keep(&mut x, &mut y, (from + 1, from - diagonal + 1), &mut lines);
            x -= 1;
            lines.extend(at(before, x).map(|&text| Line {
                sign: Sign::Removed,
                text,
            }));
        }
    }
    keep(&mut x, &mut y, (0, 0), &mut lines);
    lines.reverse();
    lines
}

/// Puts what was removed before what was added wherever lines changed, as a reader expects.
fn removed_first(lines: Vec<Line<'_>>) -> Vec<Line<'_>> {
    let mut sorted = Vec::with_capacity(lines.len());
    for run in lines.chunk_by(|one, next| (one.sign == Sign::Same) == (next.sign == Sign::Same)) {
        sorted.extend(run.iter().filter(|line| line.sign != Sign::Added));
        sorted.extend(run.iter().filter(|line| line.sign == Sign::Added));
    }
    sorted
}

fn compared<'a>(before: &[&'a str], after: &[&'a str]) -> Vec<Line<'a>> {
    let pairs = before.iter().zip(after);
    let head = pairs.take_while(|(one, other)| stayed(Some(one), Some(other)));
    let head = head.count();
    let (kept, before) = before.split_at_checked(head).unwrap_or((before, &[]));
    let after = after.get(head..).unwrap_or_default();
    let pairs = before.iter().rev().zip(after.iter().rev());
    let tail = pairs.take_while(|(one, other)| stayed(Some(one), Some(other)));
    let tail = tail.count();
    let (before, tail) = before
        .split_at_checked(before.len() - tail)
        .unwrap_or((before, &[]));
    let after = after.get(..after.len() - tail.len()).unwrap_or_default();
    let middle = shortest(before, after).unwrap_or_else(|| {
        let removed = all(Sign::Removed, before);
        removed.chain(all(Sign::Added, after)).collect()
    });
    let mut lines: Vec<_> = all(Sign::Same, kept).collect();
    lines.extend(removed_first(middle));
    lines.extend(all(Sign::Same, tail));
    lines
}

fn lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<_> = text.split('\n').collect();
    // The last one was ended by no line break, so a carriage return is part of it.
    if let Some((_, ended)) = lines.split_last_mut() {
        for line in ended {
            *line = line.strip_suffix('\r').unwrap_or(line);
        }
    }
    lines
}

/// The changed lines, each with a few unchanged ones around it, and how many are left out between
/// them. Every removed line is shown, so nobody allows dropping a rule without seeing it.
pub fn shown(before: &str, after: &str) -> String {
    if trim(before).is_empty() {
        return after.to_owned();
    }
    let lines = compared(&lines(before), &lines(after));
    let changed: Vec<_> = lines.iter().map(|line| line.sign != Sign::Same).collect();
    let nothing = !changed.contains(&true);
    let is_near = |index: usize| {
        let around = index.saturating_sub(AROUND)..(index + AROUND + 1).min(changed.len());
        nothing || changed.get(around).is_some_and(|near| near.contains(&true))
    };
    let mut shown = Vec::new();
    let mut hidden = Vec::new();
    // One unchanged line takes no more room than saying so.
    let leave_out = |hidden: &mut Vec<String>, shown: &mut Vec<String>| match hidden.len() {
        0 | 1 => shown.append(hidden),
        count => {
            hidden.clear();
            shown.push(format!("… {count} unchanged lines"));
        }
    };
    for (index, line) in lines.iter().enumerate() {
        if is_near(index) {
            leave_out(&mut hidden, &mut shown);
            shown.push(line.shown());
        } else {
            hidden.push(line.shown());
        }
    }
    leave_out(&mut hidden, &mut shown);
    shown.join("\n")
}
