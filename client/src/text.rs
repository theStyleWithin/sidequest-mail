//! Turns a stored raw message into safe display text. Mail is never rendered as HTML: remote
//! content cannot load and scripts cannot run, because only plain text is ever shown.
use mailparse::{DispositionType, ParsedMail};

const MAX_BYTES: usize = 256 * 1024;
const MAX_DEPTH: usize = 8;

fn collect(p: &ParsedMail, depth: usize, plain: &mut Option<String>, html: &mut Option<String>) {
    if depth > MAX_DEPTH {
        return;
    }
    if p.subparts.is_empty() {
        if p.get_content_disposition().disposition == DispositionType::Attachment {
            return;
        }
        match p.ctype.mimetype.to_ascii_lowercase().as_str() {
            "text/plain" if plain.is_none() => *plain = p.get_body().ok(),
            "text/html" if html.is_none() => *html = p.get_body().ok(),
            _ => {}
        }
    } else {
        for s in &p.subparts {
            collect(s, depth + 1, plain, html);
        }
    }
}

/// The readable text of a message: the plain-text part if there is one, otherwise the HTML part
/// reduced to text.
pub fn body_text(raw: &[u8]) -> String {
    body_text_with(raw, false).0
}

/// Like [`body_text`], and with `scrub` on, ads and trackers are taken out (see `adblock`). The
/// report says what was removed so the reader can be told.
pub fn body_text_with(raw: &[u8], scrub: bool) -> (String, crate::adblock::Report) {
    let Ok(mail) = mailparse::parse_mail(raw) else {
        return ("(this message could not be read)".to_string(), Default::default());
    };
    let (mut plain, mut html) = (None, None);
    collect(&mail, 0, &mut plain, &mut html);
    let mut report = crate::adblock::Report::default();
    let text = match (plain, html) {
        (Some(p), _) if !p.trim().is_empty() => {
            if scrub {
                let (t, r) = crate::adblock::clean_text(&p);
                report.add(r);
                t
            } else {
                p
            }
        }
        (_, Some(h)) => {
            let h = if scrub {
                let (h, r) = crate::adblock::remove_html_ads(&h);
                report.add(r);
                h
            } else {
                h
            };
            let t = strip_html(&h);
            if scrub {
                let (t, r) = crate::adblock::clean_text(&t);
                report.add(r);
                t
            } else {
                t
            }
        }
        (Some(p), None) => p,
        (None, None) => String::new(),
    };
    (clean(&text), report)
}

/// Characters that can make text read differently from how it is stored: the explicit
/// direction overrides, embeddings and isolates (for example, "invoice\u{202E}fdp.exe" shows as
/// "invoiceexe.pdf"). Plain left-to-right and right-to-left marks are kept.
fn is_spoofing(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}' | '\u{FEFF}')
}

/// A header or name shown on one line: no control or direction-spoofing characters, whitespace
/// collapsed, and cut to `max` characters.
pub fn display_line(s: &str, max: usize) -> String {
    let cleaned: String = s.chars().map(|c| if c.is_control() || is_spoofing(c) { ' ' } else { c }).collect();
    let line = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > max { line.chars().take(max).collect::<String>() + "…" } else { line }
}

fn clean(s: &str) -> String {
    let mut out: String = s.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| *c == '\n' || *c == '\t' || !(c.is_control() || is_spoofing(*c))).collect();
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    let mut out = out.trim().to_string();
    if out.len() > MAX_BYTES {
        let mut cut = MAX_BYTES;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("\n\n[message cut here: too long to show]");
    }
    out
}

fn strip_html(html: &str) -> String {
    let lower = html.to_ascii_lowercase(); // same byte offsets as `html`
    let mut out = String::with_capacity(html.len() / 2);
    let mut i = 0;
    while i < html.len() {
        let Some(off) = html[i..].find('<') else {
            out.push_str(&html[i..]);
            break;
        };
        out.push_str(&html[i..i + off]);
        let start = i + off;
        // Drop whole script and style blocks, contents included.
        let mut skipped = false;
        for tag in ["script", "style"] {
            if lower[start..].starts_with(&format!("<{tag}")) {
                let end_marker = format!("</{tag}");
                let from = lower[start..].find(&end_marker).map_or(html.len(), |p| start + p);
                i = html[from..].find('>').map_or(html.len(), |p| from + p + 1);
                skipped = true;
                break;
            }
        }
        if skipped {
            continue;
        }
        let end = html[start..].find('>').map_or(html.len(), |p| start + p + 1);
        let name: String = lower[start + 1..end].trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if matches!(name.as_str(), "br" | "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote") {
            out.push('\n');
        }
        i = end;
    }
    out.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// One line for the message list.
pub fn preview(text: &str) -> String {
    display_line(text, 140).trim_end_matches('…').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_message() {
        assert_eq!(body_text(b"Subject: x\r\n\r\nHello\r\nthere\r\n"), "Hello\nthere");
    }

    #[test]
    fn multipart_prefers_plain_and_skips_attachments() {
        let m = b"Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: multipart/alternative; boundary=A\r\n\r\n--A\r\nContent-Type: text/plain\r\n\r\nplain version\r\n--A\r\nContent-Type: text/html\r\n\r\n<b>html version</b>\r\n--A--\r\n--B\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=a.txt\r\n\r\nSECRET ATTACHMENT\r\n--B--\r\n";
        let t = body_text(m);
        assert_eq!(t, "plain version");
    }

    #[test]
    fn html_only_is_reduced_to_text_without_scripts_or_remote_content() {
        let m = b"Content-Type: text/html\r\n\r\n<html><style>p{color:red}</style><script>steal()</script><p>Hi &amp; welcome</p><img src=\"https://tracker.example/x.gif\"><div>Line two</div></html>";
        let t = body_text(m);
        assert_eq!(t, "Hi & welcome\n\nLine two");
        assert!(!t.contains("steal") && !t.contains("tracker") && !t.contains("color"));
    }

    #[test]
    fn hostile_input_does_not_panic() {
        for raw in [&b""[..], b"\xff\xfe\x00<<<<", b"Content-Type: multipart/mixed; boundary=\r\n\r\n--", b"Content-Type: text/html\r\n\r\n<script", b"Content-Type: text/html\r\n\r\n<<<>>><"] {
            let _ = body_text(raw);
        }
        assert!(body_text(&vec![b'a'; 2_000_000]).len() < 300_000);
    }

    #[test]
    fn control_characters_are_removed() {
        assert_eq!(body_text(b"\r\nA\x1b[31mB\x07C"), "A[31mBC");
    }

    #[test]
    fn direction_tricks_are_removed_from_bodies_and_headers() {
        assert_eq!(body_text("Content-Type: text/plain; charset=utf-8\r\n\r\ninvoice\u{202E}fdp.exe".as_bytes()), "invoicefdp.exe");
        assert_eq!(display_line("Re: invoice\u{202E}fdp.exe\u{2066}\n\tx", 100), "Re: invoice fdp.exe x");
        assert_eq!(display_line(&"y".repeat(400), 300).chars().count(), 301);
        assert_eq!(display_line("שלום", 10), "שלום", "real right-to-left text is untouched");
    }

    #[test]
    fn preview_is_one_short_line() {
        assert_eq!(preview("a  b\n\nc"), "a b c");
        assert_eq!(preview(&"x".repeat(500)).len(), 140);
    }
}
