use std::borrow::Cow;
use std::ops::Range;

mod google;
mod numpy;
mod rst;

use super::super::formats::Formats;
use super::super::parsing::{ParsedLine, indentation};
use super::super::preformatted::PreformattedBlockScanner;
use super::super::sections::{
    SectionBlock, SectionCandidate, SectionItem, SectionKind, render_boundary_after_description,
};

/// Accepts a PEP 257-trimmed docstring body and renders Markdown for sections
/// recognized in supported formats.
pub(super) fn render<'a>(body: &'a str, formats: &Formats<'_>) -> Cow<'a, str> {
    Docstring::parse(body, formats).render_markdown_source()
}

/// A display-oriented parse of a PEP 257-trimmed docstring body.
struct Docstring<'a> {
    source: &'a str,
    blocks: Vec<Block<'a>>,
}

impl<'a> Docstring<'a> {
    /// Parses `source` into blocks for Markdown rendering.
    fn parse(source: &'a str, formats: &Formats<'_>) -> Self {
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

fn parse_blocks<'a>(raw: &'a str, formats: &Formats<'_>) -> Vec<Block<'a>> {
    let mut sections = rst::section_candidates(formats.rst());
    sections.extend(google::section_candidates(formats.google()));
    sections.extend(numpy::section_candidates(formats.numpy()));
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

pub(super) struct SectionItemBuilder {
    display_name: Option<String>,
    ty: Option<String>,
    description_lines: Vec<DescriptionLine>,
}

impl SectionItemBuilder {
    pub(super) fn finish(self, kind: SectionKind) -> SectionItem {
        let description = normalize_description(self.description_lines);
        SectionItem::new(
            kind,
            self.display_name.as_deref(),
            self.ty.as_deref(),
            &description,
        )
    }

    pub(super) fn push_description(&mut self, line: &str) {
        self.description_lines
            .push(DescriptionLine::Source(line.to_string()));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DescriptionLine {
    Normalized(String),
    Source(String),
}

impl DescriptionLine {
    pub(super) fn normalized(line: &str) -> Self {
        Self::Normalized(line.trim().to_string())
    }
}

pub(super) fn parse_named_items(
    kind: SectionKind,
    body: &[ParsedLine<'_>],
    mut parse_item: impl FnMut(&str) -> Option<SectionItemBuilder>,
) -> Option<Vec<SectionItem>> {
    let mut items = Vec::new();
    let mut current: Option<SectionItemBuilder> = None;
    let mut item_indent = None;
    let mut preformatted_blocks = PreformattedBlockScanner::default();

    for line in body {
        if preformatted_blocks.consume_preformatted_line(line.text) {
            let item_indent = item_indent?;
            if !line.text.trim().is_empty() && indentation(line.text) <= item_indent {
                return None;
            }

            let current = current.as_mut()?;
            current.push_description(line.text);
            continue;
        }

        let trimmed = line.text.trim();
        if trimmed.is_empty() {
            if let Some(current) = &mut current {
                current.push_description("");
            }
            continue;
        }

        let line_indent = indentation(line.text);
        if item_indent.is_none_or(|indent| line_indent == indent) {
            if let Some(item) = parse_item(trimmed) {
                if let Some(current) = current.replace(item) {
                    items.push(current.finish(kind));
                }
                item_indent.get_or_insert(line_indent);
                preformatted_blocks.observe_non_preformatted_line(line.text);
                continue;
            }
            if item_indent.is_some() {
                return None;
            }
        }
        if item_indent.is_some_and(|indent| line_indent < indent) {
            return None;
        }

        let current = current.as_mut()?;
        current.push_description(line.text);
        preformatted_blocks.observe_non_preformatted_line(line.text);
    }

    if let Some(current) = current {
        items.push(current.finish(kind));
    }
    (!items.is_empty()).then_some(items)
}

pub(super) fn is_uri_scheme_prefix(ty: &str, description: &str) -> bool {
    if !is_uri_scheme(ty) {
        return false;
    }

    let Some(first) = description.chars().next() else {
        return false;
    };
    if first.is_whitespace() {
        return false;
    }

    matches!(first, '/' | '?' | '#' | '@' | ':')
}

fn is_uri_scheme(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    chars.next().is_some_and(|char| char.is_ascii_alphabetic())
        && chars.all(|char| char.is_ascii_alphanumeric() || matches!(char, '+' | '-' | '.'))
}

pub(super) fn normalize_description(lines: Vec<DescriptionLine>) -> String {
    let dedent = lines
        .iter()
        .filter_map(|line| match line {
            DescriptionLine::Source(line) if !line.trim().is_empty() => Some(indentation(line)),
            DescriptionLine::Normalized(_) | DescriptionLine::Source(_) => None,
        })
        .min()
        .unwrap_or(0);

    let mut description = lines
        .into_iter()
        .map(|line| match line {
            DescriptionLine::Normalized(line) => line,
            DescriptionLine::Source(line) => {
                strip_indentation(&line, dedent).trim_end().to_string()
            }
        })
        .skip_while(String::is_empty)
        .collect::<Vec<_>>();
    while description.last().is_some_and(String::is_empty) {
        description.pop();
    }
    description.join("\n")
}

pub(super) fn strip_indentation(line: &str, width: usize) -> &str {
    let mut indentation_width = 0;
    for (index, char) in line.char_indices() {
        let char_width = match char {
            ' ' => 1,
            '\t' => 8,
            _ => return &line[index..],
        };

        if indentation_width + char_width > width {
            return &line[index..];
        }

        indentation_width += char_width;
        if indentation_width == width {
            return &line[index + char.len_utf8()..];
        }
    }

    ""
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
    fn google_sections_render_markdown_sections() {
        let docstring = "\
Summary.

Args:
    value (str): The value.
        More detail.
    *items: Extra items.

Keyword Args:
    optional (int): Optional value.

Returns:
    bool: Whether validation passed.

Yields:
    int: Next value.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        Summary.

        ## Parameters
        `value` (`str`): The value.
            More detail.
        `*items`: Extra items.

        ## Keyword Arguments
        `optional` (`int`): Optional value.

        ## Returns
        `bool`: Whether validation passed.

        ## Yields
        `int`: Next value.
        ");

        let docstring = "\
Args:
    x, y: Coordinates.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Parameters
        `x, y`: Coordinates.
        ");

        let docstring = "\
Keyword Arguments:
    retries: Retry count.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Keyword Arguments
        `retries`: Retry count.
        ");

        let docstring = "\
Args:
    value: The value.
Additional details.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Parameters
        `value`: The value.
        Additional details.
        ");

        let docstring = "\
Args:
    value: The value.
Methods:
    work: Does work.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Parameters
        `value`: The value.
        Methods:
            work: Does work.
        ");

        let docstring = "\
Returns:
    bool: Whether validation passed.
Additional details.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Returns
        `bool`: Whether validation passed.
        Additional details.
        ");

        let docstring = "\
Returns:
    str | None: Optional value.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Returns
        `str | None`: Optional value.
        ");

        let docstring = "\
Returns:
    One of the known values: foo or bar.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Returns
        One of the known values: foo or bar.
        ");

        let docstring = "\
Returns:
    True if it succeeded.
    False otherwise.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Returns
        True if it succeeded.
        False otherwise.
        ");

        let docstring = "\
Yields:
    The next item.
    Nothing when exhausted.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Yields
        The next item.
        Nothing when exhausted.
        ");

        let docstring = "\
Returns:
    str:Path/to/file.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Returns
        `str`: Path/to/file.
        ");

        let docstring = "\
Returns:
    Path:foo@bar.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Returns
        `Path`: foo@bar.
        ");

        let docstring = "\
Returns:
    https://example.com/path
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Returns
        https://example.com/path
        ");

        let docstring = "\
Yields:
    :obj:`list` of :obj:`str`: Result chunks.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Yields
        `` :obj:`list` of :obj:`str` ``: Result chunks.
        ");

        let docstring = "\
Returns:
    str: Example output.
        ```python
        Args:
            value: still code.
        Returns:
            still code.
        ```
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Returns
        `str`: Example output.

        ```python
        Args:
            value: still code.
        Returns:
            still code.
        ```
        ");

        let docstring = "\
Yields:
    int: Example output.
        Example::
            Args:
                still code.
            Yields:
                still code.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        ## Yields
        `int`: Example output.
            Example::
                Args:
                    still code.
                Yields:
                    still code.
        ");
    }

    #[test]
    fn unsupported_google_sections_stay_raw() {
        let docstring = "\
Summary.

Args:
    Inputs are normalized first.
    value: The value.
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);

        let docstring = "\
Summary.

Examples:
    Args:
        value: demo input.
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);

        let docstring = "\
Summary.

Returns:
    bool: Whether validation passed.

    Examples:
        Use it.
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);

        let docstring = "\
Summary.

Yields:
    int: Next value.

    Examples:
        Use it.
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);

        let docstring = "\
Summary.

Args:
    Inputs are normalized first.
    Args:
        value: demo input.
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);

        let docstring = "\
Summary.

Args:
    value: The value.

    Examples:
        Use it.
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);

        let docstring = "\
Summary.

Returns:
    Examples:
        Use it.
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);

        let docstring = "\
Summary.

Args:
    value: Example.
        ```python

Args:
    nested = 1
        ```
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);
    }

    #[test]
    fn numpy_sections_render_markdown_sections() {
        let docstring = "\
Summary.

Parameters
----------
value, alias : str
    The value.
other
    Another value.

Other Parameters
----------------
kw_only : str, optional
    Less common option.

Returns
-------
    result : bool
        Whether validation passed.

Yields
------
    int
        Next value.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        Summary.

        ## Parameters
        `value, alias` (`str`): The value.
        `other`: Another value.

        ## Other Parameters
        `kw_only` (`str, optional`): Less common option.

        ## Returns
        `result` (`bool`): Whether validation passed.

        ## Yields
        `int`: Next value.
        ");

        let docstring = "\
Summary.

Parameters
----------
value: str
    The value.

Returns
-------
result: bool
    Whether validation passed.

Yields
------
item: int
    Next value.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        Summary.

        ## Parameters
        `value` (`str`): The value.

        ## Returns
        `result` (`bool`): Whether validation passed.

        ## Yields
        `item` (`int`): Next value.
        ");

        let docstring = "\
Summary.

Returns
-------
    :obj:`list` of :obj:`str`
        Primary values.
    list of node-like
        Related nodes.

Yields
------
    :class:`Iterator` of :obj:`str`
        Next labels.
";
        let parsed = parse_docstring(docstring);

        assert_snapshot!(parsed.render_markdown_source(), @"
        Summary.

        ## Returns
        `` :obj:`list` of :obj:`str` ``: Primary values.
        `list of node-like`: Related nodes.

        ## Yields
        `` :class:`Iterator` of :obj:`str` ``: Next labels.
        ");
    }

    #[test]
    fn unsupported_numpy_sections_stay_raw() {
        let docstring = "\
Summary.

Returns
-------
    The created object.
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);

        let docstring = "\
Summary.

Parameters
----------
value : str
    Example:
    ```python
other : str
    ```
other : int
    Real parameter.
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);
    }

    #[test]
    fn indented_sections_stay_raw() {
        let docstring = "\
Summary.

    Args:
        value: The value.

    Parameters
    ----------
    other : str
        Another value.
";
        let parsed = parse_docstring(docstring);

        assert_eq!(parsed.render_markdown_source(), docstring);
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

    fn parse_docstring(raw: &str) -> Docstring<'_> {
        let formats = Formats::parse(raw);
        Docstring::parse(raw, &formats)
    }
}
