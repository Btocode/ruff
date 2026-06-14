use std::borrow::Cow;
use std::ops::Range;

mod rst;

use super::super::formats::Formats;
use super::super::sections::{SectionBlock, SectionCandidate, render_boundary_after_description};

/// Accepts a PEP 257-trimmed docstring body and renders Markdown for sections
/// recognized in supported formats.
pub(super) fn render<'a>(body: &'a str, formats: &Formats) -> Cow<'a, str> {
    Docstring::parse(body, formats).render_markdown_source()
}

/// A display-oriented parse of a PEP 257-trimmed docstring body.
struct Docstring<'a> {
    source: &'a str,
    blocks: Vec<Block<'a>>,
}

impl<'a> Docstring<'a> {
    /// Parses `source` into blocks for Markdown rendering.
    fn parse(source: &'a str, formats: &Formats) -> Self {
        let blocks = parse_blocks(source, formats);
        Self { source, blocks }
    }

    /// Renders the parsed docstring as Markdown source, borrowing `source` when unchanged.
    fn render_markdown_source(&self) -> Cow<'a, str> {
        if self.blocks.is_empty()
            || matches!(
                self.blocks.as_slice(),
                [Block::Raw(raw)] if *raw == self.source
            )
        {
            return Cow::Borrowed(self.source);
        }

        let mut output = String::new();
        for (index, block) in self.blocks.iter().enumerate() {
            match block {
                Block::Raw(raw) => output.push_str(raw),
                Block::Section(section) => {
                    let mut rendered_section = String::new();
                    let last_description = section.render_markdown_into(&mut rendered_section);
                    output.push_str(&rendered_section);
                    if let Some(description) = last_description
                        && let Some(next) = self.blocks.get(index + 1)
                    {
                        render_boundary_after_description(&mut output, description, next.as_raw());
                    }
                }
            }
        }

        Cow::Owned(output)
    }
}

/// A contiguous part of the original docstring.
///
/// Raw blocks are copied through unchanged; section blocks are rendered into
/// canonical Markdown sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Block<'a> {
    /// Source text that should be preserved exactly.
    Raw(&'a str),
    /// A portion of the docstring should be rendered structurally.
    Section(SectionBlock),
}

impl Block<'_> {
    fn as_raw(&self) -> Option<&str> {
        match self {
            Self::Raw(raw) => Some(raw),
            Self::Section(_) => None,
        }
    }
}

fn parse_blocks<'a>(raw: &'a str, formats: &Formats) -> Vec<Block<'a>> {
    let mut sections = rst::section_candidates(formats.rst());
    sections.sort_by_key(SectionCandidate::start);
    let mut blocks = Vec::new();
    let mut rendered_through = 0;

    for section in sections {
        let start = section.start();
        let end = section.end();

        if start < rendered_through {
            continue;
        }

        if !push_raw_block(&mut blocks, raw, rendered_through..start) {
            return Vec::new();
        }
        rendered_through = end;
        blocks.push(Block::Section(section.into_block()));
    }

    if !blocks.is_empty() && !push_raw_block(&mut blocks, raw, rendered_through..raw.len()) {
        return Vec::new();
    }

    blocks
}

fn push_raw_block<'a>(blocks: &mut Vec<Block<'a>>, raw: &'a str, range: Range<usize>) -> bool {
    if range.is_empty() {
        return true;
    }

    let Some(raw) = raw.get(range) else {
        return false;
    };
    blocks.push(Block::Raw(raw));
    true
}

#[cfg(test)]
mod tests {
    use insta::assert_snapshot;

    use super::{Block, Docstring};
    use crate::docstring::formats::Formats;
    use crate::docstring::sections::{SectionBlock, SectionItem, SectionKind};

    #[test]
    fn raw_docstring_renders_borrowed() {
        let docstring = "Summary.\n\nDetails.";
        let formats = Formats::parse(docstring);
        let parsed = Docstring::parse(docstring, &formats);

        assert_eq!(parsed.render_markdown_source(), docstring);

        let parsed = Docstring {
            source: docstring,
            blocks: vec![Block::Raw(&docstring[.."Summary.".len()])],
        };

        assert_eq!(parsed.render_markdown_source(), "Summary.");
    }

    #[test]
    fn section_blocks_separate_following_raw_after_markdown_lists() {
        let parsed = Docstring {
            source: ":param value:\n    - First option.\nAfter.",
            blocks: vec![
                Block::Section(SectionBlock::new(vec![SectionItem::new(
                    SectionKind::Parameters,
                    Some("value"),
                    None,
                    "- First option.",
                )])),
                Block::Raw("After."),
            ],
        };

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Parameters
        `value`:

        - First option.

        After.
        ");
    }

    #[test]
    fn section_blocks_separate_following_raw_after_unclosed_fences() {
        let parsed = Docstring {
            source: ":param value:\n    ```python\n    value = 1\nAfter.",
            blocks: vec![
                Block::Section(SectionBlock::new(vec![SectionItem::new(
                    SectionKind::Parameters,
                    Some("value"),
                    None,
                    "```python\nvalue = 1",
                )])),
                Block::Raw("After."),
            ],
        };

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Parameters
        `value`:

        ```python
        value = 1
        ```

        After.
        ");
    }
}
