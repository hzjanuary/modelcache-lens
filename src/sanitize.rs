use std::fmt::Write;

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// Escapes C0/C1 control characters, DEL, and Unicode bidirectional override
/// characters so untrusted filesystem paths and manifest strings cannot inject
/// terminal escape sequences or visually spoof text.
pub fn sanitize_for_terminal(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch.is_control() || is_bidi_control(ch) {
            let code = ch as u32;
            if code <= 0xFF {
                let _ = write!(&mut out, "\\x{code:02x}");
            } else {
                let _ = write!(&mut out, "\\u{{{code:04x}}}");
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Formats a byte count using binary IEC units (B, KiB, MiB, GiB, TiB).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit_idx = 0usize;
    while value >= 1024.0 && unit_idx + 1 < UNITS.len() {
        value /= 1024.0;
        unit_idx += 1;
    }
    format!("{value:.2} {}", UNITS[unit_idx])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_ansi_c0_c1_and_bidi_sequences() {
        let payload = "safe\x1b[31mred\x07\r\n\u{009b}2J\u{202e}gnp.exe";
        let cleaned = sanitize_for_terminal(payload);
        assert_eq!(
            cleaned,
            "safe\\x1b[31mred\\x07\\x0d\\x0a\\x9b2J\\u{202e}gnp.exe"
        );
        assert!(!cleaned
            .chars()
            .any(|c| c.is_control() || is_bidi_control(c)));
    }

    #[test]
    fn preserves_plain_printable_utf8() {
        let text = "models--org--demo/blobs/sha256-abc123.gguf";
        assert_eq!(sanitize_for_terminal(text), text);
    }

    #[test]
    fn formats_byte_sizes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.00 KiB");
        assert_eq!(format_bytes(1024 * 1024 * 3), "3.00 MiB");
    }
}
