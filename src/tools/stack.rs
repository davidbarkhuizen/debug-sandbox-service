//! Where a Python program was when its time was over. At `SIGABRT`, Python writes
//! the stack of each thread among its errors, by `faulthandler`.

const BEGIN: &str = "Fatal Python error: Aborted\n";

/// The most lines that are kept, and the most characters of each.
const LINES: usize = 50;
const LONGEST: usize = 300;

/// Takes the last such text out of the errors, and gives its frames, the newest
/// first for each thread: `MainThread: shop/cart.py:31 in next_page`. A program
/// can write such a text itself, so it is no more trusted than the rest. Frames
/// in files under one of the paths in `hidden` are left out.
pub fn take(errors: &[u8], hidden: &[&str]) -> Option<(Vec<String>, Vec<u8>)> {
    let begin = errors
        .windows(BEGIN.len())
        .rposition(|text| text == BEGIN.as_bytes())?;
    // The program can have been in the middle of a line, which then stays.
    let text = String::from_utf8_lossy(&errors[begin..]).into_owned();
    let (mut frames, mut thread, mut size) = (Vec::new(), String::new(), 0);
    for line in text.split_inclusive('\n') {
        let whole = line.trim_end();
        let is_part = size == 0
            || whole.is_empty()
            || [
                "Thread 0x",
                "Current thread",
                "  File ",
                "  Binary file ",
                "  <",
                "  ...",
                "Extension modules: ",
            ]
            .iter()
            .any(|known| whole.starts_with(known));
        if !is_part {
            break;
        }
        size += line.len();
        if let Some(name) = thread_name(whole) {
            thread = name;
        } else if let Some(frame) = frame(whole)
            && frames.len() < LINES
            && !hidden.iter().any(|path| frame.starts_with(path))
        {
            let line = format!("{thread}: {frame}");
            frames.push(line.chars().take(LONGEST).collect());
        }
    }
    let mut rest = errors[..begin].to_vec();
    rest.extend_from_slice(&text.as_bytes()[size..]);
    Some((frames, rest))
}

/// From `Thread 0x00007f01fb9ff6c0 [helper] (most recent call first):`.
fn thread_name(line: &str) -> Option<String> {
    let line = line.strip_suffix(" (most recent call first):")?;
    let rest = line
        .strip_prefix("Current thread 0x")
        .or_else(|| line.strip_prefix("Thread 0x"))?;
    Some(match rest.split_once(" [") {
        // The first thread has the name of the program.
        Some((_, name)) if name.starts_with("python3") => "MainThread".to_owned(),
        Some((_, name)) => name.trim_end_matches(']').to_owned(),
        None => format!("thread 0x{rest}"),
    })
}

/// From `  File "/work/shop/cart.py", line 31 in next_page`.
fn frame(line: &str) -> Option<String> {
    let rest = line.strip_prefix("  File \"")?;
    let (path, rest) = rest.rsplit_once("\", line ")?;
    let (number, function) = rest.split_once(" in ")?;
    let path = path.strip_prefix("/work/").unwrap_or(path);
    Some(format!("{path}:{number} in {function}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "\
Fatal Python error: Aborted

Thread 0x00007f01fb9ff6c0 [helper] (most recent call first):
  File \"/work/shop/pages.py\", line 3 in go
  File \"/usr/lib/python3.14/threading.py\", line 1024 in run

Current thread 0x00007f01fc5af140 [python3] (most recent call first):
  File \"/work/main.py\", line 8 in <module>

Current thread's C stack trace (most recent call first):
  Binary file \"python3\", at _Py_DumpStack+0x4a [0x47728a]
  <truncated rest of calls>

Extension modules: numpy._core._multiarray_umath (total: 1)
";

    #[test]
    fn the_stack_is_taken_out_of_the_errors() {
        let wanted = [
            "helper: shop/pages.py:3 in go",
            "helper: /usr/lib/python3.14/threading.py:1024 in run",
            "MainThread: main.py:8 in <module>",
        ];
        for (before, after) in [("", ""), ("a\nb", "c\n"), (DUMP, "")] {
            let errors = format!("{before}{DUMP}{after}");
            let (frames, rest) = take(errors.as_bytes(), &[]).expect("a stack");
            assert_eq!(frames, wanted);
            assert_eq!(String::from_utf8_lossy(&rest), format!("{before}{after}"));
        }
        let (frames, rest) = take(DUMP.as_bytes(), &["/usr/lib/"]).expect("a stack");
        assert_eq!(frames, [wanted[0], wanted[2]]);
        assert!(rest.is_empty());
        assert_eq!(take(b"Fatal Python error: Segmentation fault\n", &[]), None);
        assert_eq!(take(b"", &[]), None);
        assert_eq!(take(&BEGIN.as_bytes()[1..], &[]), None);
    }

    #[test]
    fn a_hostile_stack_is_cut() {
        let long = format!("  File \"/work/{}\", line 1 in a\n", "x".repeat(10_000));
        let text = format!("{BEGIN}{}", long.repeat(200));
        let (frames, rest) = take(text.as_bytes(), &[]).expect("a stack");
        assert_eq!((frames.len(), rest.len()), (LINES, 0));
        assert!(frames.iter().all(|line| line.chars().count() <= LONGEST));
        // Half of a dump, and bytes that are no text.
        let half = [BEGIN.as_bytes(), b"Thread 0x12\n  File \"\xff"].concat();
        assert_eq!(take(&half, &[]).map(|(frames, _)| frames), Some(vec![]));
    }
}
