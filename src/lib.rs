use deshcmd_viewer_sdk::{Block, Failure, Output, Request, TextRun, Viewer, abi, export_viewer};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use std::{fs::File, io::Read};

const SOURCE_BYTES: u64 = 512 * 1024;
const PREFETCH_BYTES: u64 = 64 * 1024;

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
    let mut emitted = false;
    parse(
        source,
        || check_cancelled(request),
        |kind, text, runs| {
            let cost = abi::DOCUMENT_BLOCK_BYTES + text.len() as u64 + size_of_val(runs) as u64;
            budget = budget.checked_sub(cost).ok_or(too_large)?;
            output.styled_block(kind, text, runs)?;
            emitted = true;
            Ok(())
        },
    )?;
    if !emitted {
        output.block(Block::Paragraph, "")?;
    }
    Ok(())
}

fn parse(
    source: &str,
    check: impl Fn() -> Result<(), Failure>,
    mut emit: impl FnMut(Block, &str, &[TextRun]) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let mut block = PendingBlock::default();
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut styles = Vec::new();
    let mut links = Vec::new();
    check()?;
    let parser = Parser::new_ext(source, Options::ENABLE_STRIKETHROUGH);
    for event in parser {
        check()?;
        match event {
            Event::Start(Tag::Heading { .. }) => {
                block.flush(&mut emit)?;
                block.kind = Some(Block::Heading);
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
            }
            Event::End(TagEnd::Link) => {
                if let Some(Some(destination)) = links.pop() {
                    block.append(" (", 0)?;
                    block.append(&destination, 0)?;
                    block.append(")", 0)?;
                }
            }
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                block.append(&text, style_flags(&styles))?;
            }
            Event::Code(text) => block.append(&text, style_flags(&styles) | abi::INLINE_CODE)?,
            Event::SoftBreak => block.append(" ", style_flags(&styles))?,
            Event::HardBreak => block.append("\n", style_flags(&styles))?,
            Event::Rule => {
                block.flush(&mut emit)?;
                emit(Block::Paragraph, "────", &[])?;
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

#[derive(Default)]
struct PendingBlock {
    kind: Option<Block>,
    text: String,
    runs: Vec<TextRun>,
}

impl PendingBlock {
    fn append(&mut self, text: &str, styles: u32) -> Result<(), Failure> {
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
        if kind.is_some() || !self.text.is_empty() {
            emit(kind.unwrap_or(Block::Paragraph), &self.text, &self.runs)?;
            self.text.clear();
            self.runs.clear();
        }
        Ok(())
    }
}

export_viewer!(Markdown);
