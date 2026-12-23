//! Builds an outgoing message. User text never reaches a header unchecked: a line break in a
//! "To" or "Subject" field would let someone smuggle in extra headers (for example a hidden Bcc).
use crate::dates;
use std::fmt;

#[derive(Debug, PartialEq, Eq)]
pub enum ComposeError {
    /// A header field contained a line break or other control character.
    ControlCharacter(&'static str),
    BadAddress(String),
    NoRecipient,
    TooManyRecipients,
    Random,
}

impl fmt::Display for ComposeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ComposeError::ControlCharacter(field) => write!(f, "the {field} field contains a line break or control character"),
            ComposeError::BadAddress(a) => write!(f, "{a:?} is not a valid email address"),
            ComposeError::NoRecipient => f.write_str("add at least one recipient"),
            ComposeError::TooManyRecipients => f.write_str("too many recipients (limit 20)"),
            ComposeError::Random => f.write_str("could not get randomness for a message id"),
        }
    }
}

impl std::error::Error for ComposeError {}

pub struct Draft<'a> {
    pub from: &'a str,
    /// One or more addresses separated by commas.
    pub to: &'a str,
    pub subject: &'a str,
    pub body: &'a str,
    pub date_ts: i64,
}

fn no_control(s: &str, field: &'static str) -> Result<(), ComposeError> {
    if s.chars().any(|c| c.is_control()) { Err(ComposeError::ControlCharacter(field)) } else { Ok(()) }
}

/// Deliberately strict: one `@`, no spaces or angle brackets, plausible domain. Display names are
/// not accepted here, only bare addresses.
pub fn valid_address(a: &str) -> bool {
    let Some((local, domain)) = a.split_once('@') else { return false };
    a.len() <= 254
        && !local.is_empty()
        && local.len() <= 64
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with(['.', '-'])
        && !domain.ends_with(['.', '-'])
        && !domain.contains("..")
        && a.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '<' | '>' | '(' | ')' | '[' | ']' | '\\' | ',' | ';' | ':' | '"'))
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() { out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char) } else { out.push('=') }
        }
    }
    out
}

/// RFC 2047 encoded words so a non-ASCII subject survives any mail server.
fn encode_subject(s: &str) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    let mut words = Vec::new();
    let mut chunk = String::new();
    for ch in s.chars() {
        if chunk.len() + ch.len_utf8() > 42 {
            words.push(std::mem::take(&mut chunk));
        }
        chunk.push(ch);
    }
    if !chunk.is_empty() {
        words.push(chunk);
    }
    words.iter().map(|w| format!("=?UTF-8?B?{}?=", base64(w.as_bytes()))).collect::<Vec<_>>().join("\r\n ")
}

/// Who sent this, said plainly. Providers weigh mail better when the program announces itself
/// honestly and consistently than when it pretends to be something else.
pub const USER_AGENT: &str = concat!("Sidequest Mail/", env!("CARGO_PKG_VERSION"));

pub fn build(d: &Draft) -> Result<Vec<u8>, ComposeError> {
    assemble(d, true)
}

/// A work-in-progress message for the provider's Drafts folder: the recipient may be empty or
/// half typed, but the headers are still checked so nothing can be injected.
pub fn build_draft(d: &Draft) -> Result<Vec<u8>, ComposeError> {
    assemble(d, false)
}

fn assemble(d: &Draft, strict: bool) -> Result<Vec<u8>, ComposeError> {
    no_control(d.from, "From")?;
    no_control(d.to, "To")?;
    no_control(d.subject, "Subject")?;
    if !valid_address(d.from.trim()) {
        return Err(ComposeError::BadAddress(d.from.to_string()));
    }
    let to: Vec<&str> = d.to.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    if strict {
        if to.is_empty() {
            return Err(ComposeError::NoRecipient);
        }
        if to.len() > 20 {
            return Err(ComposeError::TooManyRecipients);
        }
        if let Some(bad) = to.iter().find(|a| !valid_address(a)) {
            return Err(ComposeError::BadAddress((*bad).to_string()));
        }
    }
    let mut id = [0u8; 12];
    getrandom::getrandom(&mut id).map_err(|_| ComposeError::Random)?;
    let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
    let domain = d.from.trim().split_once('@').map_or("localhost", |(_, dom)| dom);

    let body = d.body.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n");
    let (encoding, body) = if body.is_ascii() {
        ("7bit", body)
    } else {
        let b64 = base64(body.as_bytes());
        ("base64", b64.as_bytes().chunks(76).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join("\r\n"))
    };
    let to_header = if to.is_empty() { String::new() } else { format!("To: {}\r\n", to.join(", ")) };

    let msg = format!(
        "From: {}\r\n{}Subject: {}\r\nDate: {}\r\nMessage-ID: <{}@{}>\r\nUser-Agent: {}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: {}\r\n\r\n{}\r\n",
        d.from.trim(),
        to_header,
        encode_subject(d.subject),
        dates::rfc2822(d.date_ts),
        id,
        domain,
        USER_AGENT,
        encoding,
        body
    );
    Ok(msg.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mailparse::MailHeaderMap;

    fn draft<'a>(to: &'a str, subject: &'a str, body: &'a str) -> Draft<'a> {
        Draft { from: "me@example.org", to, subject, body, date_ts: 1_794_993_240 }
    }

    #[test]
    fn header_injection_is_rejected() {
        assert_eq!(build(&draft("a@b.co\r\nBcc: evil@x.co", "s", "b")), Err(ComposeError::ControlCharacter("To")));
        assert_eq!(build(&draft("a@b.co", "hi\r\nBcc: evil@x.co", "b")), Err(ComposeError::ControlCharacter("Subject")));
        assert_eq!(build(&draft("a@b.co", "hi\nX: y", "b")), Err(ComposeError::ControlCharacter("Subject")));
        assert!(build(&Draft { from: "me@example.org\r\nBcc: x@y.zz", ..draft("a@b.co", "s", "b") }).is_err());
    }

    #[test]
    fn addresses_are_validated() {
        for bad in ["", "plain", "a@b", "@b.co", "a@@b.co", "a b@c.co", "<a@b.co>", "a@b..co", "a@-b.co", "a,b@c.co@d.co"] {
            assert!(!valid_address(bad), "{bad}");
        }
        assert!(valid_address("first.last+tag@sub.example.org"));
        assert_eq!(build(&draft("", "s", "b")), Err(ComposeError::NoRecipient));
        assert!(matches!(build(&draft("nope", "s", "b")), Err(ComposeError::BadAddress(_))));
        let many = vec!["a@b.co"; 21].join(",");
        assert_eq!(build(&draft(&many, "s", "b")), Err(ComposeError::TooManyRecipients));
    }

    #[test]
    fn unicode_round_trips_through_a_real_mime_parser() {
        let raw = build(&draft("a@b.co, c@d.co", "Café ☕ — a very long subject line that must be split into several encoded words", "Héllo wörld\nline two")).unwrap();
        let mail = mailparse::parse_mail(&raw).unwrap();
        assert_eq!(mail.headers.get_first_value("Subject").unwrap(), "Café ☕ — a very long subject line that must be split into several encoded words");
        assert_eq!(mail.headers.get_first_value("To").unwrap(), "a@b.co, c@d.co");
        assert_eq!(mail.get_body().unwrap().trim_end(), "Héllo wörld\r\nline two");
        assert_eq!(mail.headers.get_first_value("Date").unwrap(), "Wed, 18 Nov 2026 09:14:00 +0000");
        // exactly the headers we wrote, nothing smuggled in
        assert_eq!(mail.headers.iter().map(|h| h.get_key()).collect::<Vec<_>>(), ["From", "To", "Subject", "Date", "Message-ID", "User-Agent", "MIME-Version", "Content-Type", "Content-Transfer-Encoding"]);
    }

    #[test]
    fn ascii_message_is_plain_and_message_ids_are_unique() {
        let a = build(&draft("a@b.co", "Hello", "hi")).unwrap();
        let b = build(&draft("a@b.co", "Hello", "hi")).unwrap();
        assert!(String::from_utf8_lossy(&a).contains("Content-Transfer-Encoding: 7bit"));
        assert_ne!(a, b);
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}
