use std::borrow::Cow;
use std::ops::Range;

use super::markdown::MarkdownFence;

/// A parsed section plus the byte range it should replace in the source docstring.
///
/// Format-specific parsers produce candidates; overlapping or invalid
/// candidates are ignored when the final docstring block list is assembled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::docstring) struct SectionCandidate {
    range: Range<usize>,
    block: SectionBlock,
}

impl SectionCandidate {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "used by follow-up structured docstring parsers")
    )]
    pub(in crate::docstring) fn new(range: Range<usize>, block: SectionBlock) -> Self {
        Self { range, block }
    }

    pub(in crate::docstring) fn start(&self) -> usize {
        self.range.start
    }

    pub(in crate::docstring) fn end(&self) -> usize {
        self.range.end
    }

    pub(in crate::docstring) fn into_block(self) -> SectionBlock {
        self.block
    }
}

/// A group of parsed section items ready for Markdown rendering.
///
/// Parser modules create one block for each supported source section or field
/// list, then the docstring renderer places it back into the surrounding raw source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::docstring) struct SectionBlock {
    items: Vec<SectionItem>,
}

impl SectionBlock {
    /// Creates a section block from the items parsed out of one source section.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "used by follow-up structured docstring parsers")
    )]
    pub(in crate::docstring) fn new(items: Vec<SectionItem>) -> Self {
        Self { items }
    }

    pub(in crate::docstring) fn render_markdown_into(&self, output: &mut String) -> Option<&str> {
        let mut last_description = None;
        for &(kind, heading) in SECTION_ORDER {
            if let Some(description) = render_markdown_section(
                output,
                heading,
                self.items.iter().filter(move |item| item.kind == kind),
            ) {
                last_description = Some(description);
            }
        }
        last_description
    }

    #[cfg(test)]
    fn render_markdown(&self) -> String {
        let mut output = String::new();
        self.render_markdown_into(&mut output);
        output
    }
}

/// One display item within a structured docstring section.
///
/// `display_name` and `ty` become the rendered label, while `description`
/// provides the Markdown body after any parser-specific preparation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::docstring) struct SectionItem {
    kind: SectionKind,
    display_name: Option<String>,
    ty: Option<String>,
    description: String,
}

impl SectionItem {
    /// Creates a section item from parser-prepared name, type, and description parts.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "used by follow-up structured docstring parsers")
    )]
    pub(in crate::docstring) fn new(
        kind: SectionKind,
        display_name: Option<&str>,
        ty: Option<&str>,
        description: &str,
    ) -> Self {
        Self {
            kind,
            display_name: display_name.map(str::to_string),
            ty: ty.map(str::to_string),
            description: description.to_string(),
        }
    }

    /// Returns whether the item would render no user-visible Markdown.
    pub(in crate::docstring) fn is_empty(&self) -> bool {
        self.display_name.is_none()
            && self.ty.as_deref().is_none_or(str::is_empty)
            && self.description.is_empty()
    }

    fn render_into(&self, output: &mut String) {
        let mut has_label = false;

        if let Some(name) = self.display_name.as_deref() {
            render_code_span_into(output, name);
            has_label = true;
        }

        if let Some(ty) = self.ty.as_deref()
            && !ty.is_empty()
        {
            if has_label {
                output.push_str(" (");
                render_type_code_span_into(output, ty);
                output.push(')');
            } else {
                render_type_code_span_into(output, ty);
                has_label = true;
            }
        }

        if !self.description.is_empty() {
            let description = self.description.as_str();
            let block_start = description_block_start(description);

            if has_label {
                output.push_str(if block_start == Some(0) {
                    ":\n\n"
                } else {
                    ": "
                });
            }

            if block_start == Some(0) {
                output.push_str(description);
            } else if let Some(block_start) = block_start {
                let before_block = &description[..block_start];
                if has_label {
                    render_inline_description(output, before_block.trim_end_matches('\n'));
                } else {
                    output.push_str(before_block.trim_end_matches('\n'));
                }
                output.push_str("\n\n");
                output.push_str(&description[block_start..]);
            } else if has_label && description.contains('\n') {
                render_inline_description(output, description);
            } else {
                output.push_str(description);
            }
        }
    }
}

/// Canonical docstring sections shared by supported formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::docstring) enum SectionKind {
    Parameters,
    KeywordArguments,
    OtherParameters,
    Attributes,
    Returns,
    Yields,
    Raises,
}

pub(in crate::docstring) fn render_boundary_after_description(
    output: &mut String,
    description: &str,
    following_raw: Option<&str>,
) {
    let state = MarkdownBoundaryState::scan(description);
    if state.open_markdown_fence().is_some() || state.needs_blank_before_next_field() {
        push_missing_blank_boundary(output, following_raw);
    } else if !following_raw.is_some_and(|raw| raw.starts_with('\n')) {
        output.push('\n');
    }
}

fn push_missing_blank_boundary(output: &mut String, following_raw: Option<&str>) {
    if following_raw.is_some_and(|raw| raw.starts_with("\n\n")) {
        return;
    }

    if following_raw.is_some_and(|raw| raw.starts_with('\n')) {
        output.push('\n');
    } else {
        output.push_str("\n\n");
    }
}

const SECTION_ORDER: &[(SectionKind, &str)] = &[
    (SectionKind::Parameters, "Parameters"),
    (SectionKind::KeywordArguments, "Keyword Arguments"),
    (SectionKind::OtherParameters, "Other Parameters"),
    (SectionKind::Attributes, "Attributes"),
    (SectionKind::Returns, "Returns"),
    (SectionKind::Yields, "Yields"),
    (SectionKind::Raises, "Raises"),
];

fn render_markdown_section<'a>(
    output: &mut String,
    heading: &str,
    fields: impl Iterator<Item = &'a SectionItem>,
) -> Option<&'a str> {
    let mut previous_description = None;

    // Render each field into the output with the appropriate spacing between fields.
    for field in fields.filter(|field| !field.is_empty()) {
        if previous_description.is_none() {
            if !output.is_empty() {
                output.push_str("\n\n");
            }

            output.push_str("## ");
            output.push_str(heading);
            output.push('\n');
        }

        if let Some(description) = previous_description {
            render_separator_after_description(output, description);
        }

        field.render_into(output);
        previous_description = Some(field.description.as_str());
    }

    if let Some(description) = previous_description {
        render_section_end_after_description(output, description);
    }

    previous_description
}

fn render_separator_after_description(output: &mut String, description: &str) {
    let state = MarkdownBoundaryState::scan(description);
    if let Some(fence) = state.open_markdown_fence() {
        output.push('\n');
        output.push_str(fence.marker());
        output.push_str("\n\n");
    } else if state.needs_blank_before_next_field() {
        // Add an extra newline to keep the next field out of an open block.
        output.push_str("\n\n");
    } else {
        output.push('\n');
    }
}

fn render_section_end_after_description(output: &mut String, description: &str) {
    let state = MarkdownBoundaryState::scan(description);
    if let Some(fence) = state.open_markdown_fence() {
        output.push('\n');
        output.push_str(fence.marker());
    }
}

/// Tracks Markdown constructs in an already-rendered field description that
/// affect how the next rendered content may be joined.
///
/// This is separate from `PreformattedBlockScanner`, which scans source
/// docstring lines to decide whether format parsers should ignore them.
#[derive(Debug, Default)]
struct MarkdownBoundaryState<'a> {
    markdown_fence: Option<MarkdownFence<'a>>,
    in_doctest: bool,
    // Markdown allows later paragraph lines to lazily continue a list item, so
    // any list item in the trailing block keeps the next field at risk.
    trailing_block_has_markdown_list: bool,
}

impl<'a> MarkdownBoundaryState<'a> {
    fn scan(description: &'a str) -> Self {
        let mut state = Self::default();

        for line in description.lines().map(|line| line.trim_start_matches(' ')) {
            state.consume_line(line);
        }

        state
    }

    fn needs_blank_before_next_field(&self) -> bool {
        self.in_doctest || self.trailing_block_has_markdown_list
    }

    fn open_markdown_fence(&self) -> Option<MarkdownFence<'a>> {
        self.markdown_fence
    }

    fn consume_line(&mut self, line: &'a str) {
        if let Some(fence) = self.markdown_fence {
            if fence.is_closed_by(line) {
                self.markdown_fence = None;
            }
            return;
        }

        if self.in_doctest {
            if line.is_empty() {
                self.in_doctest = false;
                self.trailing_block_has_markdown_list = false;
            }
            return;
        }

        if line.is_empty() {
            self.trailing_block_has_markdown_list = false;
        } else if line.starts_with(">>>") {
            self.in_doctest = true;
            self.trailing_block_has_markdown_list = false;
        } else if let Some(fence) = MarkdownFence::find(line) {
            self.markdown_fence = Some(fence);
            self.trailing_block_has_markdown_list = false;
        } else if starts_with_markdown_list_item(line) {
            self.trailing_block_has_markdown_list = true;
        }
    }
}

fn description_block_start(description: &str) -> Option<usize> {
    let mut offset = 0;

    for line in description.split_inclusive('\n') {
        let line_without_newline = line.strip_suffix('\n').unwrap_or(line);
        if line_starts_block_content(line_without_newline) {
            return Some(offset);
        }

        offset += line.len();
    }

    None
}

fn line_starts_block_content(line: &str) -> bool {
    let line = line.trim_start_matches(' ');
    MarkdownFence::find(line).is_some()
        || line.starts_with(">>>")
        || starts_with_markdown_list_item(line)
}

fn starts_with_markdown_list_item(line: &str) -> bool {
    starts_with_unordered_markdown_list_item(line) || starts_with_ordered_markdown_list_item(line)
}

fn starts_with_unordered_markdown_list_item(line: &str) -> bool {
    matches!(
        line.as_bytes(),
        [b'-' | b'+' | b'*'] | [b'-' | b'+' | b'*', b' ' | b'\t', ..]
    )
}

fn starts_with_ordered_markdown_list_item(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut digit_count = 0;

    for byte in bytes {
        if digit_count < 9 && byte.is_ascii_digit() {
            digit_count += 1;
            continue;
        }

        if digit_count > 0 && matches!(*byte, b'.' | b')') {
            return bytes
                .get(digit_count + 1)
                .is_none_or(|byte| matches!(*byte, b' ' | b'\t'));
        }

        return false;
    }

    false
}

fn render_inline_description(output: &mut String, description: &str) {
    if description.contains('\n') {
        output.push_str(&description.replace('\n', "\n    "));
    } else {
        output.push_str(description);
    }
}

/// Wraps `text` in a Markdown code span and appends it to output.
fn render_code_span_into(output: &mut String, text: &str) {
    // This chooses the number of backticks that we use to delimit the start and
    // end of the inline Markdown code span.
    //
    // The number we pick is one greater than the longest run of consecutive
    // backticks in `text`, which guarantees that we can wrap `text` unambiguously.
    let delimiter_len = text
        .split(|char| char != '`')
        .map(str::len)
        .max()
        .unwrap_or(0)
        + 1;

    output.extend(std::iter::repeat_n('`', delimiter_len));
    if text.starts_with('`') || text.ends_with('`') {
        // Per the CommonMark spec, wrap the contents of the code span in
        // whitespace if those contents start or end with backticks.
        //
        // <https://spec.commonmark.org/0.31.2/#code-spans>
        output.push(' ');
        output.push_str(text);
        output.push(' ');
    } else {
        output.push_str(text);
    }
    output.extend(std::iter::repeat_n('`', delimiter_len));
}

fn render_type_code_span_into(output: &mut String, ty: &str) {
    let normalized = normalize_type_for_code_span(ty);
    render_code_span_into(output, normalized.as_ref());
}

/// Normalizes type text so it fits in a single Markdown code span.
///
/// One-line types are returned unchanged. Multi-line types are trimmed line by
/// line, with empty lines discarded and remaining lines joined by a single
/// space.
///
/// For example:
///
/// ```python
/// dict[str,
///     object]
/// ```
///
/// becomes `dict[str, object]`.
fn normalize_type_for_code_span(ty: &str) -> Cow<'_, str> {
    if !ty.contains('\n') {
        return Cow::Borrowed(ty);
    }

    let mut normalized = String::new();
    for line in ty.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.push_str(line);
    }

    Cow::Owned(normalized)
}

#[cfg(test)]
mod tests {
    use insta::assert_snapshot;

    use super::{SectionBlock, SectionItem, SectionKind};

    #[test]
    fn sections_render_in_canonical_order() {
        let section = SectionBlock::new(vec![
            SectionItem::new(
                SectionKind::Raises,
                Some("ValueError"),
                None,
                "Invalid value.",
            ),
            SectionItem::new(
                SectionKind::Parameters,
                Some("value"),
                Some("str"),
                "The value.",
            ),
            SectionItem::new(
                SectionKind::OtherParameters,
                Some("kw_only"),
                Some("str"),
                "Less common option.",
            ),
            SectionItem::new(
                SectionKind::KeywordArguments,
                Some("limit"),
                Some("int"),
                "Maximum result count.",
            ),
            SectionItem::new(
                SectionKind::Returns,
                None,
                Some("bool"),
                "Whether validation passed.",
            ),
            SectionItem::new(
                SectionKind::Yields,
                None,
                Some("Iterator[int]"),
                "Generated values.",
            ),
            SectionItem::new(
                SectionKind::Attributes,
                Some("cache"),
                Some("dict[str,\n object]"),
                "Cached data.",
            ),
        ]);

        assert_snapshot!(section.render_markdown(), @"
        ## Parameters
        `value` (`str`): The value.

        ## Keyword Arguments
        `limit` (`int`): Maximum result count.

        ## Other Parameters
        `kw_only` (`str`): Less common option.

        ## Attributes
        `cache` (`dict[str, object]`): Cached data.

        ## Returns
        `bool`: Whether validation passed.

        ## Yields
        `Iterator[int]`: Generated values.

        ## Raises
        `ValueError`: Invalid value.
        ");
    }

    #[test]
    fn sections_skip_empty_items() {
        let section = SectionBlock::new(vec![
            SectionItem::new(SectionKind::Parameters, None, None, ""),
            SectionItem::new(SectionKind::Returns, None, Some(""), ""),
        ]);

        assert_eq!(section.render_markdown(), "");
    }

    #[test]
    fn section_items_escape_code_span_labels() {
        let section = SectionBlock::new(vec![SectionItem::new(
            SectionKind::Parameters,
            Some("`value`"),
            None,
            "Escaped label.",
        )]);

        assert_snapshot!(section.render_markdown(), @"
        ## Parameters
        `` `value` ``: Escaped label.
        ");
    }

    #[test]
    fn section_items_close_unterminated_fences() {
        let section = SectionBlock::new(vec![SectionItem::new(
            SectionKind::Parameters,
            Some("example"),
            None,
            "```python\nprint('open')",
        )]);

        assert_snapshot!(section.render_markdown(), @"
        ## Parameters
        `example`:

        ```python
        print('open')
        ```
        ");
    }
}
