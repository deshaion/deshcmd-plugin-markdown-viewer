use deshcmd_viewer_sdk::{Block, Failure, Output, Request, TextRun, Viewer, abi, export_viewer};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use std::{fs::File, io::Read};

const SOURCE_BYTES: u64 = 512 * 1024;
const PREFETCH_BYTES: u64 = 64 * 1024;
// Math extensions are negotiated with the host while the SDK pin predates them.
const DOCUMENT_MATH: u64 = 1 << 10;
const INLINE_MATH: u32 = 1 << 13;
const DISPLAY_MATH: u32 = 1 << 14;

const READING_STYLE: &str = r#"{
    "version": 1,
    "background": [57,57,57],
    "foreground": [238,238,238],
    "monospace": true,
    "font_size": 14,
    "margins": [12,8],
    "heading_percent": [120,112,106,100,100,100],
    "heading_colors": [[244,151,178],[241,185,139],[241,185,139],
                       [241,185,139],[241,185,139],[241,185,139]],
    "strong": [244,151,178],
    "code": [164,211,153],
    "shade_code": false,
    "link": [139,188,225],
    "destination": [198,198,198],
    "quote": [153,189,184],
    "divider": [139,139,139],
    "space_lists": true
}"#;

struct Markdown;

impl Viewer for Markdown {
    const ID: &'static str = "dev.deshhub.deshcmd.markdown";
    const VIEWS: u64 = abi::DOCUMENT;
    const PREFETCH: bool = true;
    const CONCURRENT: bool = true;

    fn prepare(request: &Request<'_>, output: &mut Output<'_>) -> Result<(), Failure> {
        render(request, output, SOURCE_BYTES, Failure::Limit)
    }

    fn prefetch(request: &Request<'_>, output: &mut Output<'_>) -> Result<(), Failure> {
        render(request, output, PREFETCH_BYTES, Failure::Skip)
    }
}

fn check_cancelled(request: &Request<'_>) -> Result<(), Failure> {
    if request.cancelled() {
        return Err(Failure::Cancelled);
    }
    Ok(())
}

fn read_source(request: &Request<'_>, limit: u64, too_large: Failure) -> Result<Vec<u8>, Failure> {
    let path = request.path()?;
    if !path.metadata().map_err(|_| Failure::Error)?.is_file() {
        return Err(Failure::Unsupported);
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // A replacement FIFO must not block the reader between metadata and open.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| Failure::Error)?;
    let metadata = file.metadata().map_err(|_| Failure::Error)?;
    if !metadata.is_file() {
        return Err(Failure::Unsupported);
    }
    if metadata.len() > limit {
        return Err(too_large);
    }

    let mut file = file.take(limit + 1);
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let mut chunk = [0; 8192];
    loop {
        check_cancelled(request)?;
        let count = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Failure::Error),
        };
        bytes.extend_from_slice(&chunk[..count]);
    }
    if bytes.len() as u64 > limit {
        return Err(too_large);
    }
    Ok(bytes)
}

fn render(
    request: &Request<'_>,
    output: &mut Output<'_>,
    limit: u64,
    too_large: Failure,
) -> Result<(), Failure> {
    let bytes = read_source(request, limit, too_large)?;
    if bytes.contains(&0) {
        return Err(Failure::Unsupported);
    }
    let source = std::str::from_utf8(&bytes).map_err(|_| Failure::Unsupported)?;
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut budget = request.max_bytes();
    if request.views() & abi::DOCUMENT_PRESENTATION != 0 {
        let cost = document_cost(READING_STYLE, 1);
        budget = budget.checked_sub(cost).ok_or(too_large)?;
        output.document_style(READING_STYLE)?;
    }
    let mut emitted = false;
    parse(
        source,
        request.views(),
        || check_cancelled(request),
        |kind, text, runs| {
            let cost = document_cost(text, runs.len());
            budget = budget.checked_sub(cost).ok_or(too_large)?;
            output.styled_block(kind, text, runs)?;
            emitted = true;
            Ok(())
        },
    )?;
    if !emitted {
        if budget < document_cost("", 0) {
            return Err(too_large);
        }
        output.block(Block::Paragraph, "")?;
    }
    Ok(())
}

fn document_cost(text: &str, runs: usize) -> u64 {
    abi::DOCUMENT_BLOCK_BYTES + text.len() as u64 + (runs * size_of::<TextRun>()) as u64
}

fn parse(
    source: &str,
    views: u64,
    check: impl Fn() -> Result<(), Failure>,
    mut emit: impl FnMut(Block, &str, &[TextRun]) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let decorations = views & abi::DOCUMENT_DECORATIONS != 0;
    let mut block = PendingBlock {
        decorations,
        ..PendingBlock::default()
    };
    let mut table = Table::default();
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut styles = Vec::new();
    let mut links = Vec::new();
    let mut image: Option<(usize, pulldown_cmark::CowStr<'_>, String)> = None;
    check()?;
    let parser = Parser::new_ext(
        source,
        Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_TABLES
            | Options::ENABLE_MATH
            | Options::ENABLE_WIKILINKS,
    );
    let mut literal_range = None;
    for (event, range) in parser.into_offset_iter() {
        check()?;
        if let Some(literal) = &literal_range {
            if literal == &range && matches!(event, Event::End(TagEnd::Image | TagEnd::Link)) {
                literal_range = None;
            }
            continue;
        }
        // Preserve ordinary wiki links and non-image embeds as literal text.
        if image.is_none() {
            match &event {
                Event::Start(Tag::Image {
                    link_type: LinkType::WikiLink { .. },
                    dest_url,
                    ..
                }) if views & abi::DOCUMENT_IMAGES != 0
                    && table.widths.is_empty()
                    && dest_url.rsplit_once('.').is_some_and(|(_, ext)| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "png"
                                | "jpg"
                                | "jpeg"
                                | "gif"
                                | "webp"
                                | "bmp"
                                | "ico"
                                | "tif"
                                | "tiff"
                        )
                    }) =>
                {
                    block.flush(&mut emit)?;
                    image = Some((1, format!("wiki:{dest_url}").into(), String::new()));
                    continue;
                }
                Event::Start(
                    Tag::Image {
                        link_type: LinkType::WikiLink { .. },
                        ..
                    }
                    | Tag::Link {
                        link_type: LinkType::WikiLink { .. },
                        ..
                    },
                ) => {
                    literal_range = Some(range.clone());
                    block.append(&source[range], style_flags(&styles))?;
                    continue;
                }
                _ => {}
            }
        }
        if let Some((depth, destination, alt)) = &mut image {
            match event {
                Event::Start(Tag::Image { .. }) => *depth += 1,
                Event::End(TagEnd::Image) if *depth == 1 => {
                    alt.push('\0');
                    alt.push_str(destination);
                    let run = TextRun {
                        start: 0,
                        end: alt.len() as u32,
                        styles: abi::IMAGE,
                    };
                    emit(Block::Paragraph, alt, &[run])?;
                    image = None;
                }
                Event::End(TagEnd::Image) => *depth -= 1,
                Event::Text(text) | Event::Code(text) | Event::InlineHtml(text) => {
                    alt.push_str(&text)
                }
                Event::InlineMath(text) => alt.push_str(&format!("${text}$")),
                Event::DisplayMath(text) => alt.push_str(&format!("$${text}$$")),
                Event::SoftBreak | Event::HardBreak => alt.push(' '),
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(Tag::Image { dest_url, .. })
                if views & abi::DOCUMENT_IMAGES != 0 && table.widths.is_empty() =>
            {
                block.flush(&mut emit)?;
                image = Some((1, dest_url, String::new()));
            }
            Event::Start(Tag::Heading { level, .. }) => {
                block.flush(&mut emit)?;
                block.kind = Some(Block::Heading);
                if decorations {
                    block.heading_style = (level as u32) << abi::HEADING_LEVEL_SHIFT;
                }
                block.append(&"######"[..level as usize], 0)?;
                block.append(" ", 0)?;
            }
            Event::Start(Tag::BlockQuote(_)) => {
                block.flush(&mut emit)?;
                block.quote_depth += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                block.flush(&mut emit)?;
                block.quote_depth -= 1;
            }
            Event::Start(Tag::CodeBlock(_)) => {
                block.flush(&mut emit)?;
                block.kind = Some(Block::Code);
            }
            Event::Start(Tag::List(first)) => {
                block.flush(&mut emit)?;
                lists.push(first);
            }
            Event::Start(Tag::Item) => {
                block.kind = Some(Block::ListLine);
                for _ in 1..lists.len() {
                    block.append("    ", 0)?;
                }
                if let Some(Some(next)) = lists.last_mut() {
                    block.append(&format!("{next}. "), 0)?;
                    *next += 1;
                } else {
                    block.append("• ", 0)?;
                }
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::End(TagEnd::CodeBlock) => {
                if block.text.ends_with('\n') {
                    block.text.pop();
                    if let Some(last) = block.runs.last_mut() {
                        last.end = last.end.min(block.text.len() as u32);
                        if last.start == last.end {
                            block.runs.pop();
                        }
                    }
                }
                block.flush(&mut emit)?;
            }
            Event::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::HtmlBlock | TagEnd::Item,
            ) => {
                block.flush(&mut emit)?;
            }
            Event::Start(Tag::Emphasis) => styles.push(style_flags(&styles) | abi::EMPHASIS),
            Event::Start(Tag::Strong) => styles.push(style_flags(&styles) | abi::STRONG),
            Event::Start(Tag::Strikethrough) => {
                styles.push(style_flags(&styles) | abi::STRIKETHROUGH);
            }
            Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough) => {
                styles.pop();
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => {
                let explicit = !matches!(link_type, LinkType::Autolink | LinkType::Email);
                links.push(explicit.then_some(dest_url));
                styles.push(style_flags(&styles) | if decorations { abi::LINK } else { 0 });
            }
            Event::End(TagEnd::Link) => {
                styles.pop();
                if let Some(Some(destination)) = links.pop() {
                    block.append(" (", 0)?;
                    let target_style = if views & abi::DOCUMENT_LINKS != 0 {
                        abi::LINK_TARGET
                    } else {
                        0
                    };
                    block.append(&destination, target_style)?;
                    block.append(")", 0)?;
                }
            }
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                block.append(&text, style_flags(&styles))?;
            }
            Event::Code(text) => block.append(&text, style_flags(&styles) | abi::INLINE_CODE)?,
            Event::InlineMath(text) => {
                let math = if views & DOCUMENT_MATH != 0 {
                    INLINE_MATH
                } else {
                    0
                };
                block.append(&format!("${text}$"), style_flags(&styles) | math)?;
            }
            Event::DisplayMath(text) => {
                let text = format!("$${text}$$");
                if views & DOCUMENT_MATH != 0
                    && matches!(block.kind, None | Some(Block::ListLine))
                    && table.widths.is_empty()
                    && styles.is_empty()
                {
                    block.flush(&mut emit)?;
                    let run = TextRun {
                        start: 0,
                        end: text.len() as u32,
                        styles: DISPLAY_MATH,
                    };
                    emit(Block::Paragraph, &text, &[run])?;
                } else {
                    block.append(&text, style_flags(&styles))?;
                }
            }
            Event::SoftBreak => block.append(" ", style_flags(&styles))?,
            Event::HardBreak => block.append("\n", style_flags(&styles))?,
            Event::Start(Tag::Table(columns)) => {
                block.flush(&mut emit)?;
                table.widths.resize(columns.len(), 0);
            }
            Event::End(TagEnd::Table) => {
                if decorations {
                    table.align(&mut block);
                }
                table = Table::default();
                block.flush(&mut emit)?;
            }
            Event::Start(Tag::TableHead) => {
                styles.push(style_flags(&styles) | abi::STRONG);
            }
            Event::End(TagEnd::TableHead) => {
                styles.pop();
                block.append(" |", 0)?;
            }
            Event::Start(Tag::TableRow) => block.append("\n", 0)?,
            Event::Start(Tag::TableCell) => {
                let separator = if block.text.is_empty() || block.text.ends_with('\n') {
                    "| "
                } else {
                    " | "
                };
                block.append(separator, 0)?;
                table.start = block.text.len();
            }
            Event::End(TagEnd::TableCell) if decorations => {
                table.finish_cell(&block.text);
            }
            Event::End(TagEnd::TableRow) => block.append(" |", 0)?,
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                block.append(marker, 0)?;
            }
            Event::Rule => {
                block.flush(&mut emit)?;
                block.append("----------------", if decorations { abi::RULE } else { 0 })?;
                block.flush(&mut emit)?;
            }
            // Image alt text arrives as ordinary inline events. No resources are loaded.
            _ => {}
        }
    }
    check()?;
    block.flush(&mut emit)
}

fn style_flags(styles: &[u32]) -> u32 {
    styles.last().copied().unwrap_or(0)
}

// Keep parser cell boundaries so escaped pipes and inline styles count as
// rendered text. The document host uses a fixed-width font for Markdown.
#[derive(Default)]
struct Table {
    start: usize,
    widths: Vec<usize>,
    cells: Vec<(usize, usize)>,
}

impl Table {
    fn finish_cell(&mut self, text: &str) {
        let width = text[self.start..].chars().count();
        let column = self.cells.len() % self.widths.len();
        self.widths[column] = self.widths[column].max(width);
        self.cells.push((text.len(), width));
    }

    fn align(&self, block: &mut PendingBlock) {
        // Avoid multiplying a single unusually wide cell across a large table.
        let padding = self
            .cells
            .iter()
            .zip(self.widths.iter().cycle())
            .map(|(&(end, width), &max)| (end, max - width));
        let extra = padding.clone().map(|(_, spaces)| spaces).sum::<usize>();
        if extra == 0 || extra > SOURCE_BYTES as usize - block.text.len() {
            return;
        }
        let mut text = String::with_capacity(block.text.len() + extra);
        let mut copied = 0;
        // Runs are sorted and may span several cells in quoted tables.
        let mut boundaries = padding.clone().peekable();
        let mut shift = 0;
        for run in &mut block.runs {
            while let Some((_, spaces)) = boundaries.next_if(|&(end, _)| end <= run.start as usize)
            {
                shift += spaces as u32;
            }
            run.start += shift;
            while let Some((_, spaces)) = boundaries.next_if(|&(end, _)| end < run.end as usize) {
                shift += spaces as u32;
            }
            run.end += shift;
        }
        for (end, spaces) in padding {
            text.push_str(&block.text[copied..end]);
            text.extend(std::iter::repeat_n(' ', spaces));
            copied = end;
        }
        text.push_str(&block.text[copied..]);
        block.text = text;
    }
}

#[derive(Default)]
struct PendingBlock {
    kind: Option<Block>,
    text: String,
    runs: Vec<TextRun>,
    decorations: bool,
    heading_style: u32,
    quote_depth: usize,
}

impl PendingBlock {
    fn append(&mut self, text: &str, styles: u32) -> Result<(), Failure> {
        if self.text.is_empty() && !text.is_empty() && self.kind.is_none() && self.quote_depth > 0 {
            // Put the marker in the selectable text so it survives copying and older hosts.
            self.text.push_str(&"> ".repeat(self.quote_depth));
        }
        let styles = styles
            | self.heading_style
            | if self.decorations && self.quote_depth > 0 {
                abi::QUOTE
            } else {
                0
            };
        let start = self.text.len();
        let end = start + text.len();
        // A reference destination may be repeated many times in a single block.
        if end > SOURCE_BYTES as usize {
            return Err(Failure::Limit);
        }
        self.text.push_str(text);
        if styles != 0 && start != end {
            if let Some(last) = self.runs.last_mut()
                && last.end as usize == start
                && last.styles == styles
                && styles & INLINE_MATH == 0
            {
                last.end = end as u32;
            } else {
                self.runs.push(TextRun {
                    start: start as u32,
                    end: end as u32,
                    styles,
                });
            }
        }
        Ok(())
    }

    fn flush(
        &mut self,
        emit: &mut impl FnMut(Block, &str, &[TextRun]) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        let kind = self.kind.take();
        self.heading_style = 0;
        if kind.is_some() || !self.text.is_empty() {
            emit(kind.unwrap_or(Block::Paragraph), &self.text, &self.runs)?;
            self.text.clear();
            self.runs.clear();
        }
        Ok(())
    }
}

export_viewer!(Markdown);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_math_after_list_text_gets_its_own_paragraph() {
        let mut blocks = Vec::new();
        parse(
            "- Example\n$$x^2$$\n- Next",
            DOCUMENT_MATH,
            || Ok(()),
            |kind, text, runs| {
                blocks.push((
                    kind as u32,
                    text.to_owned(),
                    runs.first().map(|run| run.styles),
                ));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].1.trim_end(), "• Example");
        assert_eq!(
            blocks[1],
            (
                Block::Paragraph as u32,
                "$$x^2$$".into(),
                Some(DISPLAY_MATH)
            )
        );
        assert_eq!(blocks[2].1, "• Next");
    }

    #[test]
    fn marks_math_runs_for_capable_hosts_and_preserves_literal_code() {
        let source = "Café $x^2$ and `$y$`.\n\n$$\\frac{1}{2}$$";
        let render = |views| {
            let mut blocks = Vec::new();
            parse(
                source,
                views,
                || Ok(()),
                |_, text, runs| {
                    let math = runs
                        .iter()
                        .filter(|run| run.styles & (INLINE_MATH | DISPLAY_MATH) != 0)
                        .map(|run| {
                            (
                                text[run.start as usize..run.end as usize].to_owned(),
                                run.styles,
                            )
                        })
                        .collect::<Vec<_>>();
                    blocks.push((text.to_owned(), math));
                    Ok(())
                },
            )
            .unwrap();
            blocks
        };
        let rich = render(DOCUMENT_MATH);
        assert_eq!(rich[0].1, [("$x^2$".into(), INLINE_MATH)]);
        assert_eq!(rich[1].1, [("$$\\frac{1}{2}$$".into(), DISPLAY_MATH)]);
        assert_eq!(
            render(0),
            rich.into_iter()
                .map(|(text, _)| (text, Vec::new()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn keeps_inline_destinations_copyable_and_marks_explicit_targets_for_new_hosts() {
        let source = "[**Café** guide](docs/a%20b.md) and <https://example.com/>";
        let render = |views| {
            let mut output = None;
            parse(
                source,
                views,
                || Ok(()),
                |_, text, runs| {
                    output = Some((
                        text.to_owned(),
                        runs.iter()
                            .filter(|run| run.styles & abi::LINK_TARGET != 0)
                            .map(|run| text[run.start as usize..run.end as usize].to_owned())
                            .collect::<Vec<_>>(),
                    ));
                    Ok(())
                },
            )
            .unwrap();
            output.unwrap()
        };
        let (text, targets) = render(abi::DOCUMENT_DECORATIONS | abi::DOCUMENT_LINKS);
        assert_eq!(text, "Café guide (docs/a%20b.md) and https://example.com/");
        assert_eq!(targets, ["docs/a%20b.md"]);
        assert_eq!(render(abi::DOCUMENT_DECORATIONS), (text, Vec::new()));
    }

    #[test]
    fn literal_wiki_links_preserve_paragraph_boundaries() {
        let mut blocks = Vec::new();
        parse(
            "[[Note]]\n\n![[file.pdf]]\n\nafter",
            abi::DOCUMENT_IMAGES,
            || Ok(()),
            |_, text, _| {
                blocks.push(text.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(blocks, ["[[Note]]", "![[file.pdf]]", "after"]);
    }

    #[test]
    fn wiki_embeds_preserve_regular_links_and_code() {
        let mut blocks = Vec::new();
        parse(
            "[[Note]] `![[code.png]]` ![[chart.png]] and ![[photo.jpg|caption]]",
            abi::DOCUMENT_IMAGES,
            || Ok(()),
            |_, text, _| {
                blocks.push(text.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            blocks,
            [
                "[[Note]] ![[code.png]] ",
                "chart.png\0wiki:chart.png",
                " and ",
                "caption\0wiki:photo.jpg"
            ]
        );
    }

    #[test]
    fn emits_image_metadata_only_for_capable_hosts() {
        let source = "Before ![**Café**](<images/a b.png>) after.\n\n![](empty.png)";
        let render = |views| {
            let mut blocks = Vec::new();
            parse(
                source,
                views,
                || Ok(()),
                |_, text, runs| {
                    blocks.push((text.to_owned(), runs.first().map(|run| run.styles)));
                    Ok(())
                },
            )
            .unwrap();
            blocks
        };
        assert_eq!(render(0)[0].0, "Before Café after.");
        let rich = render(abi::DOCUMENT_IMAGES);
        assert_eq!(rich[0].0, "Before ");
        assert_eq!(rich[1], ("Café\0images/a b.png".into(), Some(abi::IMAGE)));
        assert_eq!(rich[2].0, " after.");
        assert_eq!(rich[3], ("\0empty.png".into(), Some(abi::IMAGE)));
    }

    #[test]
    fn structural_markers_use_glyphs_available_in_plain_text_fonts() {
        let mut blocks = Vec::new();
        parse(
            "> Quote\n\n---\n\n| One | Two |\n| --- | --- |",
            0,
            || Ok(()),
            |_, text, _| {
                blocks.push(text.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(blocks, ["> Quote", "----------------", "| One | Two |"]);
    }

    #[test]
    fn quoted_table_keeps_utf8_style_boundaries_after_padding() {
        let source = "> | A | B |\n> | --- | --- |\n> | Longer | Café |\n> | Z | é |";
        parse(
            source,
            abi::DOCUMENT_DECORATIONS,
            || Ok(()),
            |_, text, runs| {
                assert_eq!(&text[runs[2].start as usize..runs[2].end as usize], " | ");
                assert!(text[runs.last().unwrap().start as usize..].starts_with(" |\n| Longer"));
                assert!(
                    runs.iter()
                        .all(|run| text.get(run.start as usize..run.end as usize).is_some())
                );
                Ok(())
            },
        )
        .unwrap();
    }

    #[test]
    fn aligns_rendered_cells_without_moving_styles_onto_padding() {
        let source = "| Element | Example |\n| --- | --- |\n| Emphasis | **strong** text |\n| Café | `a\\|b` |";
        parse(source, abi::DOCUMENT_DECORATIONS, || Ok(()), |_, text, runs| {
            assert_eq!(text, "| Element  | Example     |\n| Emphasis | strong text |\n| Café     | a|b         |");
            let styled: Vec<_> = runs.iter().map(|run| &text[run.start as usize..run.end as usize]).collect();
            assert_eq!(styled, ["Element", "Example", "strong", "a|b"]);
            Ok(())
        }).unwrap();
    }

    #[test]
    fn keeps_table_rows_and_task_markers_selectable() {
        let source = "| Name | State |\n| --- | --- |\n| Café | `new` |\n\n- [x] Done\n- [ ] Open";
        let mut blocks = Vec::new();
        parse(
            source,
            0,
            || Ok(()),
            |_, text, _| {
                blocks.push(text.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            blocks,
            [
                "| Name | State |\n| Café | new |",
                "• [x] Done",
                "• [ ] Open"
            ]
        );
    }

    #[test]
    fn heading_markers_follow_parsed_levels_and_preserve_link_ranges() {
        let source = "Title\n===\n\nSubtitle\n---\n\n### Three\n#### Four\n##### Five\n###### [Café](notes.md)\n\nBody";
        let mut lines = Vec::new();
        parse(
            source,
            abi::DOCUMENT_DECORATIONS | abi::DOCUMENT_LINKS,
            || Ok(()),
            |_, text, runs| {
                lines.push(text.to_owned());
                for run in runs {
                    let span = &text[run.start as usize..run.end as usize];
                    if run.styles & abi::LINK != 0 {
                        assert_eq!(span, "Café");
                    }
                    if run.styles & abi::LINK_TARGET != 0 {
                        assert_eq!(span, "notes.md");
                    }
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            lines,
            [
                "# Title",
                "## Subtitle",
                "### Three",
                "#### Four",
                "##### Five",
                "###### Café (notes.md)",
                "Body"
            ]
        );
    }

    #[test]
    fn decorates_document_elements_when_the_host_supports_them() {
        let source = "# Café\n\n### Details\n\n> [**link**](https://example.com) and `code`\n\n---";
        for decorations in [true, false] {
            let mut blocks = Vec::new();
            parse(
                source,
                if decorations {
                    abi::DOCUMENT_DECORATIONS
                } else {
                    0
                },
                || Ok(()),
                |kind, text, runs| {
                    let runs = runs
                        .iter()
                        .map(|run| (&text[run.start as usize..run.end as usize], run.styles))
                        .map(|(text, styles)| (text.to_owned(), styles))
                        .collect::<Vec<_>>();
                    blocks.push((kind, text.to_owned(), runs));
                    Ok(())
                },
            )
            .unwrap();

            let heading = |level: u32| {
                if decorations {
                    level << abi::HEADING_LEVEL_SHIFT
                } else {
                    0
                }
            };
            for (index, (text, level)) in
                [("# Café", 1), ("### Details", 3)].into_iter().enumerate()
            {
                assert_eq!(blocks[index].1, text);
                assert_eq!(
                    blocks[index].2.first().map_or(0, |run| run.1),
                    heading(level)
                );
            }
            assert_eq!(blocks[2].1, "> link (https://example.com) and code");
            assert!(blocks[2].2.iter().any(|(text, styles)| {
                text == "link"
                    && *styles
                        == abi::STRONG
                            | if decorations {
                                abi::LINK | abi::QUOTE
                            } else {
                                0
                            }
            }));
            assert!(blocks[2].2.iter().any(|(text, styles)| {
                text == "code"
                    && *styles == abi::INLINE_CODE | if decorations { abi::QUOTE } else { 0 }
            }));
            assert_eq!(
                blocks[3].2.first().map_or(0, |run| run.1),
                if decorations { abi::RULE } else { 0 }
            );
        }
    }
}
