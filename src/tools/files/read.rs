//! `read_file`: whole text files, numbered line pages, UTF-8 byte pages, and
//! image input.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::{Value, json};

use super::{MAX_PAGE_BYTES, check_canceled, number, open_read};
use crate::tools::{ToolEntry, ToolImpl, ToolOutcome, str_arg};

/// Largest text file `read_file` returns whole; it stays under the 60,000
/// character tool-result cap. Larger files return a numbered first page.
const FULL_READ_BYTES: usize = 56 * 1024;
const DEFAULT_LINE_COUNT: u64 = 400;
const MAX_LINE_COUNT: u64 = 2_000;
const BYTE_PAGE_BYTES: u64 = 16 * 1024;
/// The advertised arguments, then the older names for `offset` and `limit`
/// that resumed sessions still use.
const ARGUMENTS: [&str; 6] = [
    "path",
    "offset",
    "limit",
    "byte_offset",
    "start_line",
    "line_count",
];

pub(super) fn entry() -> ToolEntry {
    ToolEntry::new(crate::provider::ToolSpec {
            name: "read_file".into(),
            description: "Read a UTF-8 text file or a PNG, JPEG, GIF, or WebP image. Text over 56 KiB returns a numbered first page; read part of a file by line with offset and limit.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path (absolute or relative to cwd)"},
                    "offset": {"type": "integer", "minimum": 1, "description": "First line, from 1; continue with returned next_offset."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": MAX_LINE_COUNT, "description": "Number of lines; default 400."},
                    "byte_offset": {"type": "integer", "minimum": 0, "description": "Start at this byte instead, only when a result says to."}
                },
                "required": ["path"]
            }),
        }, ToolImpl::ReadFile)
}

/// The part of a file one call asks for.
#[derive(Debug, PartialEq, Eq)]
enum Span {
    Whole,
    Lines { start: u64, count: u64 },
    Bytes { offset: u64, lines: Option<u64> },
}

/// Reads the paging arguments. `offset` and `limit` always count lines, which
/// is what models mean by them; only `byte_offset` counts bytes. A name this
/// tool does not have is refused, because ignoring it returned whole files to
/// calls that wanted a few lines.
fn span(args: &Value) -> Result<Span, String> {
    let known = |key: &String| ARGUMENTS.contains(&key.as_str());
    if args.as_object().is_some_and(|args| !args.keys().all(known)) {
        return Err(
            "read_file takes only path, offset, limit, and byte_offset. To read part of a file, \
             set offset to its first line and limit to the number of lines."
                .into(),
        );
    }
    let given = |key: &str, min: u64| {
        args.get(key)
            .map(|_| number(args, key, min, min, u64::MAX))
            .transpose()
    };
    let start = given("start_line", 0)?.or(given("offset", 0)?);
    let count = given("line_count", 1)?.or(given("limit", 1)?);
    // Some models fill in every argument, so a zero or first-line value next
    // to a real position is not a choice between the two.
    match (start, given("byte_offset", 0)?) {
        (Some(start), Some(byte)) if start > 1 && byte > 0 => {
            Err("use either offset (a line) or byte_offset, not both".into())
        }
        (start, Some(offset)) if offset > 0 || start.is_none() => Ok(Span::Bytes {
            offset,
            lines: count,
        }),
        (None, None) if count.is_none() => Ok(Span::Whole),
        (start, _) => Ok(Span::Lines {
            start: start.unwrap_or(1).max(1),
            count: count.unwrap_or(DEFAULT_LINE_COUNT).min(MAX_LINE_COUNT),
        }),
    }
}

pub(in crate::tools) fn read_file_for_model(
    args: &Value,
    work_dir: &Path,
    supports_images: bool,
) -> ToolOutcome {
    let span = match span(args) {
        Ok(span) => span,
        Err(error) => return ToolOutcome::error(error),
    };
    let path = match str_arg(args, "path") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let file = match open_for_read(&work_dir.join(path)) {
        Ok(file) => file,
        Err(e) => return ToolOutcome::error(format!("cannot read {path}: {e}")),
    };
    let page = match span {
        Span::Whole => return read_bounded_file(path, file, supports_images),
        Span::Lines { start, count } => line_page_text(BufReader::new(file), start, count),
        Span::Bytes { offset, lines } => byte_page_text(file, offset, lines, BYTE_PAGE_BYTES),
    };
    match page {
        Ok(text) => ToolOutcome::ok(text),
        Err(error) => ToolOutcome::error(format!("cannot read {path}: {error}")),
    }
}

/// Up to `size` bytes from `offset`, ending at a character boundary and after
/// at most `lines` lines.
fn byte_page_text(
    mut file: File,
    offset: u64,
    lines: Option<u64>,
    size: u64,
) -> Result<String, String> {
    check_canceled()?;
    let total = file.metadata().map_err(|error| error.to_string())?.len();
    if offset > total {
        return Err(format!(
            "byte_offset {offset} is beyond the file length {total}"
        ));
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(size)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    check_canceled()?;
    let mut text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() && offset + (bytes.len() as u64) < total => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).map_err(|error| error.to_string())?
        }
        Err(_) => {
            return Err(
                "byte pages require UTF-8 text and a byte_offset at a character boundary".into(),
            );
        }
    };
    if text.is_empty() && offset < total {
        return Err("the file changed while reading; read it again from the start".into());
    }
    if let Some(last) = lines.and_then(|lines| usize::try_from(lines - 1).ok())
        && let Some((newline, _)) = text.match_indices('\n').nth(last)
    {
        text = &text[..=newline];
    }
    let end = offset + text.len() as u64;
    let continuation = if end < total {
        format!("next_byte_offset={end}")
    } else {
        "EOF".into()
    };
    Ok(format!(
        "bytes from {offset} of {total}; {continuation}\n\n{text}"
    ))
}

fn open_for_read(path: &Path) -> std::io::Result<File> {
    // Symlinks are followed; special files are rejected by their metadata.
    let file = open_read(path, true)?;
    let metadata = file.metadata()?;
    if metadata.is_dir() {
        return Err(std::io::Error::other("it is a directory"));
    }
    if !metadata.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

struct LinePage {
    text: String,
    first: u64,
    last: u64,
    next: Option<u64>,
    /// Byte offset where a truncated final line continues.
    cut: Option<u64>,
}

fn line_page_text(reader: impl BufRead, start: u64, count: u64) -> Result<String, String> {
    let page = read_line_page(reader, start, count)?;
    let mut header = if page.last < page.first {
        "empty file".to_string()
    } else {
        format!("lines {}-{}", page.first, page.last)
    };
    if let Some(offset) = page.cut {
        header.push_str(&format!(
            "; line {} exceeds the page, continue it with byte_offset={offset}",
            page.last
        ));
    }
    match page.next {
        Some(next) => header.push_str(&format!("; next_offset={next}")),
        None => header.push_str("; EOF"),
    }
    Ok(format!("{header}\n\n{}", page.text))
}

fn read_line_page(mut reader: impl BufRead, start: u64, count: u64) -> Result<LinePage, String> {
    let past_end = |lines: u64| {
        format!("offset counts lines, and {start} is past the end of the file ({lines} lines)")
    };
    let mut line = 1;
    let mut offset = 0;
    let mut at_line_start = true;
    while line < start {
        check_canceled()?;
        let chunk = reader.fill_buf().map_err(|error| error.to_string())?;
        if chunk.is_empty() {
            return Err(past_end(if at_line_start { line - 1 } else { line }));
        }
        let (used, newline) = match chunk.iter().position(|&byte| byte == b'\n') {
            Some(index) => (index + 1, true),
            None => (chunk.len(), false),
        };
        reader.consume(used);
        offset += used as u64;
        at_line_start = newline;
        if newline {
            line += 1;
        }
    }

    let mut page = LinePage {
        text: String::new(),
        first: start,
        last: start - 1,
        next: None,
        cut: None,
    };
    let mut bytes = Vec::new();
    loop {
        check_canceled()?;
        if page.last - (start - 1) == count {
            if !reader
                .fill_buf()
                .map_err(|error| error.to_string())?
                .is_empty()
            {
                page.next = Some(page.last + 1);
            }
            break;
        }
        let number = page.last + 1;
        let prefix = format!("{number}\t");
        let budget = MAX_PAGE_BYTES.saturating_sub(page.text.len() + prefix.len());
        bytes.clear();
        let (used, complete) = read_line_prefix(&mut reader, &mut bytes, budget)?;
        if !complete && page.last >= start {
            page.next = Some(number);
            break;
        }
        if used == 0 {
            break;
        }
        let content = if complete {
            let content = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
            let content = content.strip_suffix(b"\r").unwrap_or(content);
            std::str::from_utf8(content).map_err(|_| format!("line {number} is not valid UTF-8"))?
        } else {
            match std::str::from_utf8(&bytes) {
                Ok(text) => text,
                Err(error) if error.error_len().is_none() => {
                    std::str::from_utf8(&bytes[..error.valid_up_to()])
                        .map_err(|error| error.to_string())?
                }
                Err(_) => return Err(format!("line {number} is not valid UTF-8")),
            }
        };
        page.text.push_str(&prefix);
        page.text.push_str(content);
        page.text.push('\n');
        page.last = number;
        if !complete {
            page.cut = Some(offset + content.len() as u64);
            page.next = Some(number + 1);
            break;
        }
        offset += used as u64;
    }
    if page.last < page.first && start > 1 {
        return Err(past_end(start - 1));
    }
    Ok(page)
}

/// Appends one line, including its newline, unless its content exceeds
/// `budget`; then only the first `budget` bytes are read. Returns the bytes
/// consumed and whether the whole line fit.
fn read_line_prefix(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
    budget: usize,
) -> Result<(usize, bool), String> {
    let mut consumed = 0;
    loop {
        let chunk = reader.fill_buf().map_err(|error| error.to_string())?;
        if chunk.is_empty() {
            return Ok((consumed, true));
        }
        let (take, newline) = match chunk.iter().position(|&byte| byte == b'\n') {
            Some(index) => (index + 1, true),
            None => (chunk.len(), false),
        };
        let room = budget.saturating_sub(line.len());
        if take - usize::from(newline) > room {
            line.extend_from_slice(&chunk[..room]);
            reader.consume(room);
            return Ok((consumed + room, false));
        }
        line.extend_from_slice(&chunk[..take]);
        reader.consume(take);
        consumed += take;
        if newline {
            return Ok((consumed, true));
        }
    }
}

fn read_bounded_file(path: &str, mut reader: impl Read, supports_images: bool) -> ToolOutcome {
    const IMAGE_SIGNATURE_BYTES: usize = 12;
    let mut prefix = Vec::with_capacity(IMAGE_SIGNATURE_BYTES);
    if let Err(error) = reader.by_ref().take(12).read_to_end(&mut prefix) {
        return ToolOutcome::error(format!("cannot read {path}: {error}"));
    }
    let media_type = crate::image::media_type(&prefix);
    let reader = std::io::Cursor::new(prefix).chain(reader);
    let Some(media_type) = media_type else {
        return read_bounded_utf8(path, reader);
    };
    if !supports_images {
        return ToolOutcome::error("the selected model does not accept image input");
    }

    let mut bytes = Vec::new();
    if let Err(error) = reader
        .take(crate::image::MAX_IMAGE_BYTES.saturating_add(1) as u64)
        .read_to_end(&mut bytes)
    {
        return ToolOutcome::error(format!("cannot read {path}: {error}"));
    }
    if bytes.len() > crate::image::MAX_IMAGE_BYTES {
        return ToolOutcome::error(format!(
            "{path} exceeds the {}-byte image limit",
            crate::image::MAX_IMAGE_BYTES
        ));
    }
    let size = bytes.len();
    ToolOutcome::image(
        format!("read {media_type} image from {path} ({size} bytes)"),
        crate::image::encode(media_type, &bytes),
    )
}

fn read_bounded_utf8(path: &str, mut reader: impl Read) -> ToolOutcome {
    let mut bytes = Vec::new();
    if let Err(error) = reader
        .by_ref()
        .take(FULL_READ_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
    {
        return ToolOutcome::error(format!("cannot read {path}: {error}"));
    }
    if bytes.len() <= FULL_READ_BYTES {
        return match String::from_utf8(bytes) {
            Ok(text) => ToolOutcome::ok(text),
            Err(_) => ToolOutcome::error(format!("{path} is not valid UTF-8 (binary file?)")),
        };
    }
    let reader = BufReader::new(std::io::Cursor::new(bytes).chain(reader));
    match line_page_text(reader, 1, DEFAULT_LINE_COUNT) {
        Ok(page) => ToolOutcome::ok(format!(
            "File too large to read at once; continue with offset.\n{page}"
        )),
        Err(error) => ToolOutcome::error(format!("cannot read {path}: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{TestDir, temp_path};
    use super::*;

    // The fixtures use absolute paths, so the working directory is unused.
    fn read_file_for_model(args: &Value, supports_images: bool) -> ToolOutcome {
        super::read_file_for_model(args, Path::new(""), supports_images)
    }

    /// One byte page of `size` bytes, as its header and its text.
    fn byte_page(path: &Path, offset: u64, size: u64) -> Result<(String, String), String> {
        let file = open_for_read(path).map_err(|error| error.to_string())?;
        let page = byte_page_text(file, offset, None, size)?;
        let (header, text) = page.split_once("\n\n").expect("header and text");
        Ok((header.to_string(), text.to_string()))
    }

    #[test]
    fn large_text_reads_return_a_numbered_first_page() {
        let root = TestDir::new();
        let text = (1..=10_000)
            .map(|line| format!("line {line}\n"))
            .collect::<String>();
        assert!(text.len() > FULL_READ_BYTES);
        let path = root.write("large.txt", &text);

        let out = read_file_for_model(&json!({"path": path}), false);

        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.starts_with("File too large to read at once"));
        assert!(
            out.content
                .contains("lines 1-400; next_offset=401\n\n1\tline 1\n")
        );
        assert!(out.content.ends_with("400\tline 400\n"));
        let small = root.write("small.txt", "plain\ntext\n");
        let whole = read_file_for_model(&json!({"path": small}), false);
        assert_eq!(whole.content, "plain\ntext\n");
    }

    #[test]
    fn offset_and_limit_count_lines_under_every_name() {
        let lines = |start, count| Ok(Span::Lines { start, count });
        assert_eq!(span(&json!({"path": "a"})), Ok(Span::Whole));
        assert_eq!(span(&json!({"offset": 40, "limit": 120})), lines(40, 120));
        assert_eq!(span(&json!({"offset": 40})), lines(40, DEFAULT_LINE_COUNT));
        assert_eq!(span(&json!({"limit": 5})), lines(1, 5));
        // Zero is a common way to say the start of the file.
        assert_eq!(span(&json!({"offset": 0, "limit": 80})), lines(1, 80));
        // A byte-sized limit is not an error, only more lines than one page.
        let byte_sized = span(&json!({"offset": 0, "limit": 16384}));
        assert_eq!(byte_sized, lines(1, MAX_LINE_COUNT));
        // Models often send integers as text.
        assert_eq!(
            span(&json!({"offset": "40", "limit": " 45 "})),
            lines(40, 45)
        );

        // The older names still work, alone and mixed, and win over the new.
        let older = span(&json!({"start_line": 10, "line_count": 5}));
        assert_eq!(older, lines(10, 5));
        assert_eq!(span(&json!({"start_line": 10, "limit": 5})), lines(10, 5));
        assert_eq!(span(&json!({"offset": 7, "line_count": 3})), lines(7, 3));
        let both = json!({"start_line": 2, "offset": 900, "line_count": 4, "limit": 900});
        assert_eq!(span(&both), lines(2, 4));
    }

    #[test]
    fn only_byte_offset_reads_bytes() {
        let bytes = |offset, lines| Ok(Span::Bytes { offset, lines });
        assert_eq!(span(&json!({"byte_offset": 0})), bytes(0, None));
        assert_eq!(span(&json!({"byte_offset": 900})), bytes(900, None));
        // `limit` counts lines here too.
        assert_eq!(
            span(&json!({"byte_offset": 9, "limit": 2})),
            bytes(9, Some(2))
        );
        // Filled-in defaults do not compete with the position that was meant.
        let filled = span(&json!({"offset": 1, "byte_offset": 900}));
        assert_eq!(filled, bytes(900, None));
        let filled = span(&json!({"offset": 40, "limit": 9, "byte_offset": 0}));
        assert_eq!(
            filled,
            Ok(Span::Lines {
                start: 40,
                count: 9
            })
        );
        let both = span(&json!({"offset": 40, "byte_offset": 900})).expect_err("two positions");
        assert!(both.contains("not both"), "{both}");
    }

    #[test]
    fn unusable_arguments_are_refused_instead_of_reading_the_whole_file() {
        let root = TestDir::new();
        let path = root.write("lines.txt", "one\ntwo\n");
        for args in [
            json!({"path": path, "range": [40, 75]}),
            json!({"file_path": path}),
        ] {
            let out = read_file_for_model(&args, false);
            assert!(out.is_error, "{}", out.content);
            assert!(out.content.contains("path, offset, limit, and byte_offset"));
        }
        for args in [
            json!({"offset": "forty"}),
            json!({"offset": -5}),
            json!({"limit": 0}),
            json!({"offset": 1.5}),
        ] {
            let error = span(&args).expect_err("not a position");
            assert!(error.contains("must be an integer of at least"), "{error}");
        }
    }

    #[test]
    fn every_advertised_argument_is_accepted() {
        let entry = entry();
        let properties = entry.spec.input_schema["properties"]
            .as_object()
            .expect("properties");
        assert_eq!(properties.len(), 4);
        for name in properties.keys() {
            assert!(ARGUMENTS.contains(&name.as_str()), "{name}");
        }
    }

    #[test]
    fn line_range_reads_are_numbered_and_report_the_next_line() {
        let root = TestDir::new();
        let text = (1..=10)
            .map(|line| format!("line {line}\r\n"))
            .collect::<String>();
        let path = root.write("lines.txt", &text);
        let read = |args: Value| read_file_for_model(&args, false);

        let middle = read(json!({"path": path, "start_line": 3, "line_count": 2}));
        assert_eq!(
            middle.content,
            "lines 3-4; next_offset=5\n\n3\tline 3\n4\tline 4\n"
        );
        let same = read(json!({"path": path, "offset": 3, "limit": 2}));
        assert_eq!(same.content, middle.content);
        let tail = read(json!({"path": path, "start_line": 9}));
        assert_eq!(tail.content, "lines 9-10; EOF\n\n9\tline 9\n10\tline 10\n");
        let past = read(json!({"path": path, "start_line": 11}));
        assert!(past.is_error);
        assert!(past.content.contains("past the end of the file (10 lines)"));
        let mixed = read(json!({"path": path, "start_line": 9, "offset": 0, "limit": 1}));
        assert_eq!(mixed.content, "lines 9-9; next_offset=10\n\n9\tline 9\n");
        let empty = root.write("empty.txt", "");
        assert_eq!(
            read(json!({"path": empty, "start_line": 1})).content,
            "empty file; EOF\n\n"
        );
    }

    #[test]
    fn line_pages_split_at_the_byte_budget_without_losing_lines() {
        let root = TestDir::new();
        let lines = (1..=2_000)
            .map(|line| format!("{line:04} {}", "x".repeat(60)))
            .collect::<Vec<_>>();
        let path = root.write("wide.txt", lines.join("\n") + "\n");
        let mut start = 1;
        let mut seen = Vec::new();
        loop {
            let out = read_file_for_model(
                &json!({"path": path, "offset": start, "limit": 2000}),
                false,
            );
            assert!(!out.is_error, "{}", out.content);
            assert!(out.content.len() <= MAX_PAGE_BYTES + 128);
            let (header, body) = out.content.split_once("\n\n").expect("header");
            for row in body.lines() {
                let (_, text) = row.split_once('\t').expect("numbered row");
                seen.push(text.to_string());
            }
            match header.rsplit_once("next_offset=") {
                Some((_, next)) => start = next.parse().expect("next line"),
                None => break,
            }
        }
        assert_eq!(seen, lines);
    }

    #[test]
    fn overlong_lines_point_to_byte_paging() {
        let root = TestDir::new();
        let text = format!("{}\nnext\n", "é".repeat(MAX_PAGE_BYTES));
        let path = root.write("long.txt", &text);
        let out = read_file_for_model(&json!({"path": path, "offset": 1}), false);
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("; next_offset=2\n"));
        let offset = out
            .content
            .split_once("byte_offset=")
            .and_then(|(_, rest)| rest.split(';').next())
            .and_then(|offset| offset.parse::<usize>().ok())
            .expect("continuation offset");
        let shown = out.content.split_once("\n\n1\t").expect("row").1;
        assert_eq!(shown.trim_end_matches('\n').len(), offset);
        // The result names the argument that continues the line.
        let rest = read_file_for_model(&json!({"path": path, "byte_offset": offset}), false);
        assert!(!rest.is_error, "{}", rest.content);
        let (header, rest) = rest.content.split_once("\n\n").expect("header and text");
        assert!(header.contains("; next_byte_offset="), "{header}");
        assert!(text[offset..].starts_with(rest));
    }

    #[cfg(unix)]
    #[test]
    fn plain_reads_reject_fifos_without_blocking() {
        let root = TestDir::new();
        let fifo = root.0.join("fifo");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .expect("mkfifo")
                .success()
        );
        let out = read_file_for_model(&json!({"path": fifo}), false);
        assert!(out.is_error);
        assert!(out.content.contains("not a regular file"));
        assert!(read_file_for_model(&json!({"path": fifo, "byte_offset": 0}), false).is_error);
    }

    #[cfg(windows)]
    #[test]
    fn plain_reads_reject_devices_without_blocking() {
        for name in ["CON", "NUL", "aux.txt"] {
            let out = read_file_for_model(&json!({"path": name}), false);
            assert!(out.is_error, "{name}");
            assert!(out.content.contains("device"), "{}", out.content);
            assert!(read_file_for_model(&json!({"path": name, "byte_offset": 0}), false).is_error);
        }
    }

    #[test]
    fn plain_reads_reject_directories() {
        let root = TestDir::new();
        let dir = read_file_for_model(&json!({"path": root.0}), false);
        assert!(dir.is_error);
        assert!(dir.content.contains("directory"));
    }

    #[test]
    fn read_file_bounds_streams_without_relying_on_metadata() {
        let out = read_bounded_utf8("endless", std::io::repeat(b'a'));

        assert!(!out.is_error, "{}", out.content);
        assert!(
            out.content
                .contains("line 1 exceeds the page, continue it with byte_offset=")
        );
        assert!(out.content.len() < MAX_PAGE_BYTES + 256);
    }

    #[test]
    fn read_file_keeps_non_images_at_the_text_read_limit() {
        struct CountingRepeat(std::rc::Rc<std::cell::Cell<usize>>);

        impl Read for CountingRepeat {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                buffer.fill(b'a');
                self.0.set(self.0.get().saturating_add(buffer.len()));
                Ok(buffer.len())
            }
        }

        let bytes_read = std::rc::Rc::new(std::cell::Cell::new(0));
        let out = read_bounded_file("endless", CountingRepeat(bytes_read.clone()), false);

        assert!(!out.is_error, "{}", out.content);
        assert_eq!(
            bytes_read.get(),
            FULL_READ_BYTES + 1,
            "text detection must not read up to the larger image limit"
        );
    }

    #[test]
    fn read_file_returns_images_only_for_capable_models() -> std::io::Result<()> {
        let path = temp_path("read-image.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\npayload")?;
        let args = json!({"path": path.to_string_lossy()});

        let supported = read_file_for_model(&args, true);
        assert!(!supported.is_error, "{}", supported.content);
        assert_eq!(supported.images.len(), 1);
        assert_eq!(supported.images[0].media_type, "image/png");

        let unsupported = read_file_for_model(&args, false);
        assert!(unsupported.is_error);
        assert!(unsupported.images.is_empty());
        let _ = std::fs::remove_file(path);
        Ok(())
    }

    #[test]
    fn byte_pages_are_readable_text_and_stop_after_limit_lines() {
        let root = TestDir::new();
        let path = root.write("src/example.rs", "fn one() {}\nfn two() {}\n");
        let read = |args: Value| read_file_for_model(&args, false).content;
        assert_eq!(
            read(json!({"path": path, "byte_offset": 3})),
            "bytes from 3 of 24; EOF\n\none() {}\nfn two() {}\n"
        );
        assert_eq!(
            read(json!({"path": path, "byte_offset": 3, "limit": 1})),
            "bytes from 3 of 24; next_byte_offset=12\n\none() {}\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn every_kind_of_read_follows_a_symlink() {
        let root = TestDir::new();
        let target = root.write("target.txt", "one\ntwo\n");
        let link = root.0.join("link.txt");
        std::os::unix::fs::symlink(target, &link).expect("symlink");
        for args in [
            json!({"path": link}),
            json!({"path": link, "offset": 1}),
            json!({"path": link, "byte_offset": 0}),
        ] {
            let out = read_file_for_model(&args, false);
            assert!(!out.is_error, "{args}: {}", out.content);
            assert!(out.content.contains("two\n"), "{args}: {}", out.content);
        }
    }

    #[test]
    fn utf8_pages_round_trip_without_gaps_even_on_long_lines() {
        let root = TestDir::new();
        let text = "aé🦀\n".repeat(100);
        let path = root.write("report", &text);
        let mut offset = 0;
        let mut output = String::new();
        loop {
            let (header, page) = byte_page(&path, offset, 5).expect("page");
            output.push_str(&page);
            match header.rsplit_once("next_byte_offset=") {
                Some((_, next)) => {
                    let next = next.parse().expect("next offset");
                    assert!(next > offset);
                    offset = next;
                }
                None => break,
            }
        }
        assert_eq!(output, text);
        assert!(byte_page(&path, 2, 5).is_err());
        assert!(byte_page(&path, text.len() as u64 + 1, 5).is_err());
        let (header, rest) = byte_page(&path, text.len() as u64, 5).expect("EOF");
        assert!(header.ends_with("; EOF"), "{header}");
        assert_eq!(rest, "");
    }

    #[test]
    fn paged_output_preserves_text_and_stays_below_the_output_cap() {
        let root = TestDir::new();
        let path = root.write("controls", "\0".repeat(BYTE_PAGE_BYTES as usize));
        let outcome = read_file_for_model(&json!({"path": path, "byte_offset": 0}), false);
        assert!(!outcome.is_error, "{}", outcome.content);
        let mut content = outcome.content;
        crate::tools::registry::truncate_result(&mut content);
        let (header, body) = content.split_once("\n\n").expect("page header and body");
        assert!(header.ends_with("EOF"));
        assert_eq!(body, "\0".repeat(BYTE_PAGE_BYTES as usize));
    }
}
