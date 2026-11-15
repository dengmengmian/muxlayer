use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub struct RawLine {
    pub offset: u64,
    pub len: u64,
    pub text: String,
    pub utf8: bool,
}

pub struct StreamEnd {
    pub next_offset: u64,
    pub held_tail: bool,
}

/// 从 `start` 起按行读。完整行（以换行结束）立刻交给回调。
/// 文件末尾没有换行的残留默认挂起，下次从同一偏移再试。
/// `accept_tail` 只在文件指纹没变、上次已经挂起过时打开：这时把残留当成写完的一行。
pub fn stream_jsonl(
    path: &Path,
    start: u64,
    accept_tail: bool,
    mut on_line: impl FnMut(RawLine),
) -> Result<StreamEnd, String> {
    let mut file = File::open(path).map_err(|err| err.to_string())?;
    let file_len = file.metadata().map_err(|err| err.to_string())?.len();
    if start > file_len {
        return Ok(StreamEnd {
            next_offset: 0,
            held_tail: false,
        });
    }
    file.seek(SeekFrom::Start(start))
        .map_err(|err| err.to_string())?;
    let mut pending: Vec<u8> = Vec::new();
    let mut consumed = start;
    let mut buf = [0_u8; 8192];
    loop {
        let read = file.read(&mut buf).map_err(|err| err.to_string())?;
        if read == 0 {
            break;
        }
        pending.extend_from_slice(&buf[..read]);
        while let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
            let line = pending.drain(..=newline).collect::<Vec<_>>();
            let len = line.len() as u64;
            emit(consumed, &line, &mut on_line);
            consumed += len;
        }
    }
    if pending.is_empty() {
        return Ok(StreamEnd {
            next_offset: consumed,
            held_tail: false,
        });
    }
    if accept_tail {
        emit(consumed, &pending, &mut on_line);
        return Ok(StreamEnd {
            next_offset: consumed + pending.len() as u64,
            held_tail: false,
        });
    }
    Ok(StreamEnd {
        next_offset: consumed,
        held_tail: true,
    })
}

/// 只读文件开头的若干完整行，用来区分「末尾追加」和「整文件被换掉」。
/// 读到 `max_lines` 或 1MiB 就停，不把大历史全部读进内存。
pub fn first_lines(path: &Path, max_lines: usize) -> Vec<String> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return Vec::new(),
    };
    let mut pending = Vec::new();
    let mut buf = [0_u8; 8192];
    let mut lines = Vec::new();
    loop {
        if lines.len() >= max_lines || pending.len() > 1024 * 1024 {
            break;
        }
        let read = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(read) => read,
            Err(_) => break,
        };
        pending.extend_from_slice(&buf[..read]);
        while lines.len() < max_lines {
            let Some(newline) = pending.iter().position(|byte| *byte == b'\n') else {
                break;
            };
            let raw: Vec<u8> = pending.drain(..=newline).collect();
            let without_newline = raw.strip_suffix(b"\n").unwrap_or(&raw);
            let without_cr = without_newline
                .strip_suffix(b"\r")
                .unwrap_or(without_newline);
            if let Ok(text) = String::from_utf8(without_cr.to_vec()) {
                if !text.trim().is_empty() {
                    lines.push(text);
                }
            }
        }
    }
    lines
}

fn emit(offset: u64, bytes: &[u8], on_line: &mut impl FnMut(RawLine)) {
    let len = bytes.len() as u64;
    let without_newline = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let without_cr = without_newline
        .strip_suffix(b"\r")
        .unwrap_or(without_newline);
    match String::from_utf8(without_cr.to_vec()) {
        Ok(text) => on_line(RawLine {
            offset,
            len,
            text,
            utf8: true,
        }),
        Err(_) => on_line(RawLine {
            offset,
            len,
            text: String::new(),
            utf8: false,
        }),
    }
}

pub fn read_span(path: &Path, offset: u64, len: u64) -> Result<String, String> {
    if len > 8 * 1024 * 1024 {
        return Err("history line exceeds 8MiB".into());
    }
    let mut file = File::open(path).map_err(|err| err.to_string())?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|err| err.to_string())?;
    let mut buf = vec![0_u8; len as usize];
    file.read_exact(&mut buf).map_err(|err| err.to_string())?;
    let without_newline = buf.strip_suffix(b"\n").unwrap_or(&buf);
    let without_cr = without_newline
        .strip_suffix(b"\r")
        .unwrap_or(without_newline);
    String::from_utf8(without_cr.to_vec()).map_err(|_| "history line is not utf-8".into())
}

/// 指纹没变时，才把没有换行的尾行当成已经写完的一行。
/// 不是合法 JSON 的残留继续挂起，不记成坏行。
pub fn completed_tail(path: &Path, offset: u64) -> Option<RawLine> {
    let file_len = std::fs::metadata(path).ok()?.len();
    if file_len <= offset {
        return None;
    }
    let len = file_len - offset;
    if len > 8 * 1024 * 1024 {
        return None;
    }
    let text = read_span(path, offset, len).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() || serde_json::from_str::<serde_json::Value>(trimmed).is_err() {
        return None;
    }
    Some(RawLine {
        offset,
        len,
        text,
        utf8: true,
    })
}
