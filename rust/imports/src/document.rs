//! The document an assistant writes about itself when asked to move here: a name, instructions,
//! what it remembers and its skills, each below a heading.

use rakazo_core::js::{self, is_space, trim, trim_end};
use rakazo_core::patterns::Pattern;
use rakazo_core::skills;

use crate::LONGEST_NAME;
use crate::names::Names;
use crate::plan::{Instruction, Memory, Parsed, Reason, Role, Skill, Skipped};
use crate::skill;
use crate::text::{fence, is_word, lines, slug};

const NAMES: [&str; 4] = ["name", "instructions", "memory", "skills"];
const LONGEST_SLUG: usize = 60;

#[derive(Default)]
struct Block<'a> {
    heading: &'a str,
    lines: Vec<&'a str>,
}

/// The sections of [`NAMES`], in that order.
type Sections<'a> = [Option<Block<'a>>; 4];

pub fn is_one(text: &str) -> bool {
    let text = lines(text);
    let sections = sections(&text);
    sections.is_some_and(|[_, found @ ..]| found.iter().any(Option::is_some))
}

pub(crate) fn parse(text: &str) -> Parsed {
    let text = lines(text);
    let [name, instructions, memory, skills] = sections(&text).unwrap_or_default();
    let name = name.map(|name| name.lines.join("\n")).unwrap_or_default();
    let name = trim(trim(&name).split('\n').next().unwrap_or_default());
    let instructions = instructions.and_then(|block| {
        let text = markdown(&block.lines);
        let new = || Instruction::of_file(block.heading, &text, Role::Working);
        (!text.is_empty()).then(new)
    });
    let memory = memory.map(|memory| notes(&memory.lines));
    let (skills, skipped) = skills
        .map(|section| read_skills(&section))
        .unwrap_or_default();
    Parsed {
        name: js::prefix(name, LONGEST_NAME).into(),
        instructions: instructions.into_iter().collect(),
        memory: memory.unwrap_or_default(),
        skills,
        skipped,
        ..Parsed::default()
    }
}

/// Which section this line starts.
fn section(line: &str) -> Option<usize> {
    let title = line
        .strip_prefix('#')
        .filter(|title| title.starts_with(is_space))?;
    NAMES
        .iter()
        .position(|name| name.eq_ignore_ascii_case(trim(title)))
}

/// Without what stands before the document and after the block of code it may be in.
fn sections(text: &str) -> Option<Sections<'_>> {
    let lines: Vec<_> = text.split('\n').collect();
    let start = lines.iter().position(|line| section(line).is_some())?;
    let (before, mut lines) = lines.split_at_checked(start)?;
    let opening = before
        .iter()
        .rev()
        .map(|line| trim(line))
        .find(|line| !line.is_empty());
    let opening = opening.and_then(|line| {
        let (mark, count) = fence(line)?;
        let language = line.get(count..)?.trim_start_matches(is_space);
        let is_language = language
            .chars()
            .all(|letter| is_word(letter) || letter == '-');
        is_language.then_some((mark, count))
    });
    if let Some((mark, least)) = opening {
        let closes = |line: &&str| {
            let line = trim(line);
            fence(line)
                .is_some_and(|(one, count)| one == mark && count >= least && count == line.len())
        };
        let end = lines.iter().rposition(closes);
        lines = end.and_then(|end| lines.get(..end)).unwrap_or(lines);
    }
    let mut sections = Sections::default();
    let mut current = None;
    for (line, is_code) in with_code(lines) {
        if let Some(index) = section(line).filter(|_| !is_code) {
            current = sections.get_mut(index);
            if let Some(section @ None) = current.as_deref_mut() {
                let heading = trim(line.strip_prefix('#').unwrap_or(line));
                *section = Some(Block {
                    heading,
                    lines: Vec::new(),
                });
            }
        } else if let Some(Some(section)) = current.as_deref_mut() {
            section.lines.push(line);
        }
    }
    Some(sections)
}

/// Each line, and whether it belongs to a block of code.
fn with_code<'a>(lines: &[&'a str]) -> Vec<(&'a str, bool)> {
    let mut open: Option<(char, usize)> = None;
    let mark = |line: &'a str| {
        let was_open = open.is_some();
        if let Some((mark, least)) = open {
            let text = line.trim_start_matches(' ');
            let closing = fence(text).filter(|(one, count)| {
                let mut rest = text.chars().skip(*count);
                let is_all = rest.all(|letter| matches!(letter, ' ' | '\t'));
                line.len() - text.len() <= 3 && *one == mark && *count >= least && is_all
            });
            if closing.is_some() {
                open = None;
            }
        } else {
            let text = line.trim_start_matches(is_space);
            let indent = line.chars().take_while(|letter| is_space(*letter)).count();
            open = fence(text).filter(|_| indent <= 3);
        }
        (line, was_open || open.is_some())
    };
    lines.iter().copied().map(mark).collect()
}

/// The title of a line that starts a part of a section.
fn subheading(line: &str) -> Option<&str> {
    let is_break = |letter| matches!(letter, '\u{2028}' | '\u{2029}');
    let text = line.strip_prefix("##")?;
    let title = trim(text);
    if title.is_empty() {
        // The last blank is the title where there is one more before it.
        let (at, last) = text
            .char_indices()
            .rfind(|(_, letter)| !is_break(*letter))?;
        return text.get(at..at + last.len_utf8()).filter(|_| at > 0);
    }
    if !text.starts_with(is_space) {
        return None;
    }
    let stem = title.trim_end_matches('#');
    let short = trim_end(stem);
    let is_closed = stem.len() < title.len() && short.len() < stem.len() && !short.is_empty();
    let title = if is_closed { short } else { title };
    (!title.contains(is_break)).then_some(title)
}

/// The parts of a section. What comes before the first is a part without a title.
fn parts<'a>(lines: &[&'a str]) -> Vec<Block<'a>> {
    let mut parts = Vec::new();
    let mut part = Block::default();
    for (line, is_code) in with_code(lines) {
        if let Some(heading) = subheading(line).filter(|_| !is_code) {
            let next = Block {
                heading,
                lines: Vec::new(),
            };
            parts.push(std::mem::replace(&mut part, next));
        } else {
            part.lines.push(line);
        }
    }
    parts.push(part);
    parts
}

fn notes(lines: &[&str]) -> Vec<Memory> {
    let mut names = Names::default();
    let mut notes = Vec::new();
    for part in parts(lines) {
        let body = markdown(&part.lines);
        if body.is_empty() {
            continue;
        }
        if part.heading.is_empty() {
            names.take("MEMORY.md");
            notes.push(Memory::new("MEMORY.md", "MEMORY.md", "MEMORY.md", body));
            continue;
        }
        let path = names.free(&format!("{}.md", file_name(part.heading)), ".md");
        let content = format!("# {}\n\n{body}", part.heading);
        notes.push(Memory::new(&path, part.heading, &path, content));
    }
    notes
}

fn read_skills(section: &Block<'_>) -> (Vec<Skill>, Vec<Skipped>) {
    static LABEL: Pattern = Pattern::new(r"^\s*(?:[*_]*description[*_]*\s*:\s*)", "i");
    let mut names = Names::default();
    let (mut skills, mut skipped) = (Vec::new(), Vec::new());
    for part in parts(&section.lines).into_iter().skip(1) {
        let text = markdown(&part.lines);
        let (first, rest) = text.split_once('\n').unwrap_or((&text, ""));
        let description = LABEL.without(first);
        let written = skills::write(part.heading, &description, trim(rest), None).ok();
        let read = written.and_then(|content| {
            let id = names.free(&file_name(part.heading), "");
            skill::read(&format!("skills:{id}"), format!("{content}\n"), &[])
        });
        match read {
            Some(skill) => skills.push(skill),
            None => {
                let path = format!("{}/{}", section.heading, part.heading);
                skipped.push(Skipped::new(path, Reason::InvalidSkill));
            }
        }
    }
    (skills, skipped)
}

fn markdown(lines: &[&str]) -> String {
    let text = lines.join("\n");
    match trim(&text) {
        "" => String::new(),
        text => format!("{text}\n"),
    }
}

fn file_name(title: &str) -> String {
    Some(slug(title, LONGEST_SLUG))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "note".into())
}
