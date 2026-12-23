//! Spoofing and scam checks. For each message it asks: who does this claim to be, is that true,
//! and does anything in it look like the usual tricks (look-alike domains, forged senders, links that
//! go somewhere else than they say, "verify your account" pressure, dangerous attachments).
//!
//! Honest limits: this is a set of strong heuristics plus the sender checks (SPF, DKIM, DMARC) that
//! your own mail provider already ran and wrote into the message. It catches the common scams. It
//! can't prove a message is safe, and a clever new trick can slip past. When in doubt, don't click:
//! go to the company's own website by typing it yourself.
use crate::brands::{BRANDS, Brand};
use mailparse::{DispositionType, MailAddr, MailHeaderMap, ParsedMail};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Nothing wrong found. This is *not* a promise the message is safe.
    Normal,
    /// A known company's real domain, and the sender checks passed.
    Verified,
    Suspicious,
    Scam,
}

impl Level {
    /// Stored with the message so the list can show a warning without re-checking.
    pub fn code(self) -> i64 {
        match self {
            Level::Normal => 0,
            Level::Verified => 1,
            Level::Suspicious => 2,
            Level::Scam => 3,
        }
    }
    pub fn from_code(c: i64) -> Level {
        match c {
            1 => Level::Verified,
            2 => Level::Suspicious,
            3 => Level::Scam,
            _ => Level::Normal,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub level: Level,
    /// The company the message claims to be from, if any.
    pub claims: Option<&'static str>,
    /// Plain-language findings, most important first. Empty for Normal.
    pub reasons: Vec<String>,
}

impl Verdict {
    pub fn headline(&self) -> String {
        match (self.level, self.claims) {
            (Level::Verified, Some(c)) => format!("Verified: this really came from {c}"),
            (Level::Verified, None) => "Verified sender".into(),
            (Level::Suspicious, Some(c)) => format!("Be careful: this may not really be from {c}"),
            (Level::Suspicious, None) => "Be careful: this message looks suspicious".into(),
            (Level::Scam, Some(c)) => format!("Likely scam: pretending to be {c}"),
            (Level::Scam, None) => "Likely scam".into(),
            (Level::Normal, _) => String::new(),
        }
    }
}

// ---- text helpers ---------------------------------------------------------------------------

/// Letters and digits that people confuse, reduced to one plain form, so "paypa1", "pаypal" (with a
/// Cyrillic a) and "paypal" compare equal.
pub fn skeleton(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        let m = match c {
            '0' | 'о' | 'ο' | 'օ' | 'ö' | 'ò' | 'ó' | 'ô' | 'õ' => 'o',
            '1' | 'і' | 'ӏ' | 'ı' | 'ǀ' | '|' => 'l',
            '3' | 'е' | 'ε' | 'è' | 'é' | 'ê' | 'ë' => 'e',
            '4' | 'а' | 'α' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | '@' => 'a',
            '5' | '$' | 'ѕ' => 's',
            'р' | 'ρ' => 'p',
            'с' | 'ç' => 'c',
            'х' => 'x',
            'у' | 'ý' | 'ÿ' => 'y',
            'ј' => 'j',
            'һ' => 'h',
            'ԁ' => 'd',
            'ɡ' => 'g',
            'ν' => 'v',
            'τ' => 't',
            'ι' | 'ì' | 'í' | 'î' | 'ï' => 'i',
            'κ' => 'k',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            c if c.is_alphanumeric() => c,
            _ => continue,
        };
        out.push(m);
    }
    out.replace("rn", "m").replace("vv", "w").replace("cl", "d")
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    prev[b.len()]
}

const TWO_PART_SUFFIXES: &[&str] = &[
    "co.uk", "org.uk", "ac.uk", "gov.uk", "me.uk", "com.au", "net.au", "org.au", "co.nz", "co.jp", "co.kr", "co.in", "co.za", "com.br", "com.mx", "com.cn", "com.tr", "com.sg", "com.hk", "com.ar", "com.co", "com.ua", "com.pl",
];

/// The part of a host you can actually register: `mail.paypal.com` -> `paypal.com`.
pub fn registrable(host: &str) -> String {
    let host = host.trim_end_matches('.').to_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() <= 2 {
        return host;
    }
    let last2 = labels[labels.len() - 2..].join(".");
    let take = if TWO_PART_SUFFIXES.contains(&last2.as_str()) { 3 } else { 2 };
    labels[labels.len().saturating_sub(take)..].join(".")
}

fn label_of(reg: &str) -> &str {
    reg.split('.').next().unwrap_or(reg)
}

fn is_legit(host: &str, brand: &Brand) -> bool {
    let reg = registrable(host);
    brand.domains.iter().any(|d| *d == reg || host == *d || host.ends_with(&format!(".{d}")))
}

fn brand_for_domain(host: &str) -> Option<&'static Brand> {
    BRANDS.iter().find(|b| is_legit(host, b))
}

const FREEMAIL: &[&str] = &["gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "yahoo.com", "ymail.com", "aol.com", "icloud.com", "me.com", "proton.me", "protonmail.com", "pm.me", "gmx.com", "gmx.net", "mail.com", "zoho.com", "yandex.com", "mail.ru"];

/// Real services whose names contain a big brand's (so they are not look-alikes).
const NEUTRAL: &[&str] = &["amazonaws.com", "amazonses.com", "googleusercontent.com", "googleapis.com", "googlegroups.com", "googlecode.com", "applebees.com", "pineapple.com", "microsoftonline.us"];

const SCAM_WORDS: &[&str] = &["support", "security", "secure", "login", "signin", "verify", "verification", "service", "services", "help", "billing", "account", "accounts", "alert", "alerts", "update", "online", "team", "care", "center", "centre", "notify", "notification", "official", "confirm", "auth", "wallet", "pay", "payment", "id", "customer", "resolution", "recovery", "unlock", "refund", "claim", "mail"];

#[derive(Debug, PartialEq, Eq)]
enum Lookalike {
    /// Same letters once look-alike characters are mapped (pаypal.com with a Cyrillic а, paypa1.com).
    Homoglyph,
    /// One letter off (paypall.com).
    Typo,
    /// The brand's name plus a scam-style word (paypal-security.com), or its name on another ending (paypal.net).
    NameOnOtherDomain,
}

fn lookalike(host: &str, brand: &Brand) -> Option<Lookalike> {
    let reg = registrable(host);
    if is_legit(host, brand) || NEUTRAL.contains(&reg.as_str()) {
        return None;
    }
    let label = label_of(&reg).to_string();
    for d in brand.domains {
        let bl = label_of(d);
        if bl.len() < 5 {
            continue; // t.co, x.com, me.com, td.com: too short to tell a copy from a different site
        }
        let (sk, bsk) = (skeleton(&label), skeleton(bl));
        if label == bl {
            return Some(Lookalike::NameOnOtherDomain);
        }
        if sk == bsk {
            return Some(Lookalike::Homoglyph);
        }
        if bl.len() >= 5 && edit_distance(&sk, &bsk) <= 1 {
            return Some(Lookalike::Typo);
        }
    }
    if !brand.strict {
        for w in brand.words {
            if w.len() < 5 {
                continue;
            }
            let wsk = skeleton(w);
            let parts: Vec<String> = label.split('-').map(skeleton).collect();
            if parts.len() > 1 && parts.contains(&wsk) {
                return Some(Lookalike::NameOnOtherDomain);
            }
            let l = skeleton(&label);
            for sw in SCAM_WORDS {
                let s = skeleton(sw);
                if l == format!("{wsk}{s}") || l == format!("{s}{wsk}") {
                    return Some(Lookalike::NameOnOtherDomain);
                }
            }
        }
    }
    None
}

fn has_non_ascii(s: &str) -> bool {
    !s.is_ascii()
}

fn is_punycode(host: &str) -> bool {
    host.split('.').any(|l| l.starts_with("xn--"))
}

// ---- authentication results -----------------------------------------------------------------

#[derive(Debug, Default)]
struct Auth {
    present: bool,
    spf: Option<String>,
    dkim: Option<String>,
    dmarc: Option<String>,
    header_from: Option<String>,
    dkim_d: Option<String>,
}

/// Read the sender checks written by *your* mail provider. Only the top (newest) header is used:
/// that is the one added by the server that received the message, not anything the sender wrote.
fn parse_auth(mail: &ParsedMail) -> Auth {
    let mut a = Auth::default();
    if let Some(h) = mail.headers.get_first_value("Authentication-Results") {
        a.present = true;
        for seg in h.split(';').skip(1) {
            let seg = seg.trim();
            let mut words = seg.split_whitespace();
            let Some(first) = words.next() else { continue };
            let Some((method, result)) = first.split_once('=') else { continue };
            let result = result.to_lowercase();
            match method.to_lowercase().as_str() {
                "spf" if a.spf.is_none() => a.spf = Some(result),
                "dkim" if a.dkim.is_none() => {
                    a.dkim = Some(result);
                    for w in seg.split_whitespace() {
                        if let Some(d) = w.strip_prefix("header.d=") {
                            a.dkim_d = Some(d.trim_matches(|c| c == ';' || c == '"').to_lowercase());
                        } else if let Some(i) = w.strip_prefix("header.i=@") {
                            a.dkim_d.get_or_insert(i.trim_matches(|c| c == ';' || c == '"').to_lowercase());
                        }
                    }
                }
                "dmarc" if a.dmarc.is_none() => {
                    a.dmarc = Some(result);
                    a.header_from = seg.split_whitespace().find_map(|w| w.strip_prefix("header.from=")).map(|d| d.trim_matches(|c| c == ';' || c == '"').to_lowercase());
                }
                _ => {}
            }
        }
    } else if let Some(h) = mail.headers.get_first_value("Received-SPF") {
        a.present = true;
        a.spf = h.split_whitespace().next().map(str::to_lowercase);
    }
    a
}

// ---- bodies, links and attachments -------------------------------------------------------------

#[derive(Debug)]
struct Link {
    host: String,
    userinfo: bool,
    /// For `<a href=X>shows Y</a>`: the host the visible text claims.
    shown_host: Option<String>,
}

fn parse_url(s: &str) -> Option<(String, bool)> {
    let rest = s.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let auth = &rest[..end];
    let userinfo = auth.contains('@');
    let hostport = auth.rsplit('@').next().unwrap_or(auth);
    let host = if let Some(stripped) = hostport.strip_prefix('[') { stripped.split(']').next().unwrap_or("").to_string() } else { hostport.split(':').next().unwrap_or("").to_string() };
    let host = host.trim_end_matches('.').to_lowercase();
    (!host.is_empty()).then_some((host, userinfo))
}

fn looks_like_host(w: &str) -> bool {
    let w = w.trim_matches(|c: char| !c.is_alphanumeric());
    let Some((_, tld)) = w.rsplit_once('.') else { return false };
    tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()) && w.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-') && !w.starts_with('.')
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let i = lower.find(&format!("{name}="))? + name.len() + 1;
    let rest = &tag[i..];
    let (q, body) = match rest.chars().next()? {
        c @ ('"' | '\'') => (c, &rest[1..]),
        _ => (' ', rest),
    };
    let end = body.find(|c: char| c == q || (q == ' ' && c == '>')).unwrap_or(body.len());
    Some(&body[..end])
}

fn collect_links(plain: &[String], html: &[String]) -> Vec<Link> {
    let mut links = Vec::new();
    for text in plain.iter().chain(html.iter()) {
        let mut rest = text.as_str();
        while let Some(i) = rest.find("://") {
            let start = rest[..i].char_indices().rev().find(|(_, c)| !c.is_ascii_alphabetic()).map_or(0, |(p, c)| p + c.len_utf8());
            let tail = &rest[start..];
            let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']')).unwrap_or(tail.len());
            if let Some((host, userinfo)) = parse_url(&tail[..end]) {
                links.push(Link { host, userinfo, shown_host: None });
            }
            rest = &rest[(start + end).min(rest.len())..];
            if rest.is_empty() {
                break;
            }
        }
    }
    // Anchors: the visible words versus where the link really goes.
    for h in html {
        let lower = h.to_ascii_lowercase();
        let mut from = 0;
        while let Some(i) = lower[from..].find("<a ") {
            let start = from + i;
            let Some(tag_end) = lower[start..].find('>') else { break };
            let tag = &h[start..start + tag_end];
            let after = start + tag_end + 1;
            let close = lower[after..].find("</a").map_or(h.len(), |c| after + c);
            if let Some((host, userinfo)) = attr(tag, "href").and_then(parse_url) {
                let shown = strip_tags(&h[after..close]);
                let shown_host = shown.split_whitespace().find_map(|w| {
                    if w.contains("://") { parse_url(w).map(|u| u.0) } else if looks_like_host(w) { Some(w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()) } else { None }
                });
                links.push(Link { host, userinfo, shown_host });
            }
            from = close.max(start + 1);
        }
    }
    links
}

const SHORTENERS: &[&str] = &["bit.ly", "tinyurl.com", "t.co", "goo.gl", "ow.ly", "is.gd", "buff.ly", "rebrand.ly", "cutt.ly", "shorturl.at", "tiny.cc", "rb.gy", "t.ly", "s.id"];
const RISKY_EXT: &[&str] = &["exe", "scr", "bat", "cmd", "com", "pif", "js", "jse", "vbs", "vbe", "wsf", "msi", "jar", "lnk", "iso", "img", "hta", "ps1", "dll", "apk"];
const LURE_EXT: &[&str] = &["html", "htm", "shtml", "svg", "docm", "xlsm", "pptm", "xlam", "one", "chm"];

fn collect_parts(p: &ParsedMail, depth: usize, plain: &mut Vec<String>, html: &mut Vec<String>, files: &mut Vec<String>) {
    if depth > 8 {
        return;
    }
    if p.subparts.is_empty() {
        let disp = p.get_content_disposition();
        let name = disp.params.get("filename").cloned().or_else(|| p.ctype.params.get("name").cloned());
        if let Some(n) = name {
            files.push(n);
        }
        if disp.disposition != DispositionType::Attachment {
            let take = |b: Result<String, _>| b.ok().map(|s| s.chars().take(1_000_000).collect::<String>());
            match p.ctype.mimetype.to_ascii_lowercase().as_str() {
                "text/plain" => plain.extend(take(p.get_body())),
                "text/html" => html.extend(take(p.get_body())),
                _ => {}
            }
        }
    } else {
        for s in &p.subparts {
            collect_parts(s, depth + 1, plain, html, files);
        }
    }
}

fn phrases(text: &str, list: &[&str]) -> bool {
    list.iter().any(|p| text.contains(p))
}

fn has_phone(text: &str) -> bool {
    let (mut digits, mut run) = (0, 0);
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits += 1;
            run += 1;
        } else if matches!(c, ' ' | '-' | '(' | ')' | '+' | '.') && run > 0 {
            run += 1;
            if run > 20 {
                (digits, run) = (0, 0);
            }
        } else {
            if digits >= 10 {
                return true;
            }
            (digits, run) = (0, 0);
        }
    }
    digits >= 10
}

// ---- the check -----------------------------------------------------------------------------------

struct Findings {
    score: i32,
    critical: bool,
    reasons: Vec<(i32, String)>,
}

impl Findings {
    fn add(&mut self, points: i32, text: impl Into<String>) {
        self.score += points;
        self.reasons.push((points, text.into()));
    }
    fn critical(&mut self, points: i32, text: impl Into<String>) {
        self.critical = true;
        self.add(points, text);
    }
}

/// Does the sender's name contain the brand as a word, even spaced out ("P a y P a l") or glued to
/// a scam-style word ("PayPalSupport")? A brand buried inside another word ("Pineapple") is not it.
fn name_has_word(words: &[String], brand_word: &str) -> bool {
    let wsk = skeleton(brand_word);
    if wsk.len() < 4 {
        return false;
    }
    let sks: Vec<String> = words.iter().map(|w| skeleton(w)).collect();
    for i in 0..sks.len() {
        let mut joined = String::new();
        for sk in sks.iter().skip(i).take(6) {
            joined.push_str(sk);
            if joined == wsk {
                return true;
            }
            if joined.len() > wsk.len() {
                break;
            }
        }
        let one = &sks[i];
        if let Some(rest) = one.strip_prefix(&wsk).or_else(|| one.strip_suffix(&wsk))
            && SCAM_WORDS.iter().any(|w| skeleton(w) == rest) {
                return true;
            }
    }
    false
}

/// Check one raw message.
pub fn check(raw: &[u8]) -> Verdict {
    let raw = &raw[..raw.len().min(4 * 1024 * 1024)];
    let normal = Verdict { level: Level::Normal, claims: None, reasons: vec![] };
    let Ok(mail) = mailparse::parse_mail(raw) else { return normal };
    let mut f = Findings { score: 0, critical: false, reasons: vec![] };

    // Who is it from?
    let (display, addr) = match mail.headers.get_first_value("From").and_then(|v| mailparse::addrparse(&v).ok()).and_then(|l| l.first().cloned()) {
        Some(MailAddr::Single(s)) => (s.display_name.unwrap_or_default(), s.addr),
        _ => (String::new(), String::new()),
    };
    let domain = addr.rsplit_once('@').map(|(_, d)| d.trim_end_matches('.').to_lowercase()).unwrap_or_default();
    let from_reg = registrable(&domain);
    let freemail = FREEMAIL.contains(&from_reg.as_str());
    let auth = parse_auth(&mail);
    let subject = mail.headers.get_first_value("Subject").unwrap_or_default();

    let mut plain = vec![];
    let mut html = vec![];
    let mut files = vec![];
    collect_parts(&mail, 0, &mut plain, &mut html, &mut files);
    let body_lower = format!("{} {}", plain.join(" "), html.iter().map(|h| strip_tags(h)).collect::<Vec<_>>().join(" ")).to_lowercase();
    let subject_lower = subject.to_lowercase();

    // Which company does it claim to be?
    let display_words: Vec<String> = display.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
    let mut claimed: Option<&'static Brand> = None;
    let mut claim_source = "";
    for br in BRANDS {
        let hit = br.words.iter().any(|w| {
            if br.strict {
                // Whole name only: "Visa", "Visa Support", never "Visa appointment reminder".
                let rest: Vec<&String> = display_words.iter().filter(|x| x.as_str() != *w).collect();
                display_words.iter().any(|x| x == w) && rest.len() <= 2 && rest.iter().all(|x| SCAM_WORDS.contains(&x.as_str()) || ["team", "inc", "no", "reply", "noreply", "do", "not", "the", "of", "america", "us"].contains(&x.as_str()))
            } else {
                name_has_word(&display_words, w)
            }
        });
        if hit {
            claimed = Some(br);
            claim_source = "name";
            break;
        }
    }
    let by_domain = brand_for_domain(&domain);
    if claimed.is_none()
        && let Some(b) = by_domain {
            claimed = Some(b);
            claim_source = "domain";
        }
    if claimed.is_none() {
        for br in BRANDS {
            if lookalike(&domain, br).is_some() {
                claimed = Some(br);
                claim_source = "lookalike";
                break;
            }
        }
    }

    // 1. Name versus address.
    let domain_is_legit = claimed.is_some_and(|b| is_legit(&domain, b));
    if let Some(b) = claimed
        && !domain_is_legit {
            match lookalike(&domain, b) {
                Some(Lookalike::Homoglyph) => f.critical(6, format!("The sender's domain ({domain}) uses look-alike characters to imitate {}.", b.name)),
                Some(Lookalike::Typo) => f.critical(5, format!("The sender's domain ({domain}) is one letter off from {}'s real domain.", b.name)),
                Some(Lookalike::NameOnOtherDomain) => f.add(5, format!("The sender's domain ({domain}) borrows {}'s name but is not one of its domains.", b.name)),
                None if claim_source == "name" => {
                    let from_where = if freemail { format!("a free personal email address ({domain})") } else { domain.clone() };
                    f.add(if freemail { 6 } else { 4 }, format!("The sender's name says {}, but it was sent from {from_where}, which is not a {} domain.", b.name, b.name));
                }
                None => {}
            }
        }
    if display.contains('@') {
        let shown = display.split(|c: char| c.is_whitespace() || c == '<' || c == '>').find(|w| w.contains('@')).unwrap_or("");
        if !shown.is_empty() && !shown.eq_ignore_ascii_case(&addr) {
            f.add(4, format!("The sender's name shows one address ({shown}) but the message really came from {addr}."));
        }
    }
    if is_punycode(&domain) || has_non_ascii(&domain) {
        f.add(3, format!("The sender's domain ({domain}) contains look-alike or foreign characters."));
    }
    if has_non_ascii(addr.split('@').next().unwrap_or("")) {
        f.add(1, "The sender's address uses unusual characters.");
    }

    // 2. Sender checks done by your mail provider.
    let dmarc_fail = auth.dmarc.as_deref().is_some_and(|r| r == "fail");
    let spf_fail = auth.spf.as_deref().is_some_and(|r| r == "fail");
    if dmarc_fail || spf_fail || auth.dkim.as_deref() == Some("fail") {
        let what: Vec<&str> = [(dmarc_fail, "DMARC"), (spf_fail, "SPF"), (auth.dkim.as_deref() == Some("fail"), "DKIM")].iter().filter(|(b, _)| *b).map(|(_, n)| *n).collect();
        if domain_is_legit && claimed.is_some() {
            f.critical(7, format!("Forged sender: it says it is from {domain}, but that company's own sender checks ({}) failed.", what.join(", ")));
        } else {
            f.add(if dmarc_fail || spf_fail { 3 } else { 2 }, format!("The sender checks failed ({}), so the sender address may be forged.", what.join(", ")));
        }
    } else if auth.spf.as_deref() == Some("softfail") {
        f.add(1, "The sender's server was not fully authorised to send for that domain (SPF soft fail).");
    }
    let dmarc_pass = auth.dmarc.as_deref() == Some("pass") && auth.header_from.as_deref().is_none_or(|h| registrable(h) == from_reg);
    let dkim_pass_aligned = auth.dkim.as_deref() == Some("pass") && auth.dkim_d.as_deref().is_some_and(|d| registrable(d) == from_reg);

    // 3. Where replies go.
    if let Some(rt) = mail.headers.get_first_value("Reply-To").and_then(|v| mailparse::addrparse(&v).ok()).and_then(|l| l.first().cloned())
        && let MailAddr::Single(s) = rt {
            let rd = s.addr.rsplit_once('@').map(|(_, d)| d.to_lowercase()).unwrap_or_default();
            if !rd.is_empty() && registrable(&rd) != from_reg {
                let free = FREEMAIL.contains(&registrable(&rd).as_str());
                if claimed.is_some() && (free || !domain_is_legit) {
                    f.add(3, format!("Replies would go to {rd}, not to the company it claims to be."));
                } else if free && !freemail {
                    f.add(2, format!("It comes from a company address, but replies go to a free personal address ({rd})."));
                } else if claimed.is_some() {
                    f.add(1, format!("Replies would go to a different domain ({rd})."));
                }
            }
        }

    // 4. Links.
    let links = collect_links(&plain, &html);
    let mut link_points = 0;
    let mut seen = std::collections::HashSet::new();
    for l in &links {
        if !seen.insert((l.host.clone(), l.shown_host.clone())) {
            continue;
        }
        let reg = registrable(&l.host);
        if l.userinfo {
            f.critical(5, format!("A link hides its real destination ({}) behind a fake address before an @ sign.", l.host));
        }
        if l.host.parse::<std::net::IpAddr>().is_ok() {
            f.add(3, format!("A link goes to a raw IP address ({}) instead of a website name.", l.host));
        } else if is_punycode(&l.host) || has_non_ascii(&l.host) {
            f.add(3, format!("A link goes to {}, which uses look-alike characters.", l.host));
        }
        if let Some(shown) = &l.shown_host
            && let Some(sb) = brand_for_domain(shown)
                && !is_legit(&l.host, sb) {
                    f.critical(6, format!("A link says it goes to {shown} but really goes to {}.", l.host));
                    continue;
                }
        for br in BRANDS {
            if is_legit(&l.host, br) {
                continue;
            }
            // paypal.com.evil.net: the real name used as bait in front of someone else's domain.
            if br.domains.iter().any(|d| l.host.contains(&format!("{d}."))) {
                f.critical(5, format!("A link to {} dresses up as {} but belongs to {reg}.", l.host, br.name));
            } else if let Some(k) = lookalike(&l.host, br) {
                let why = match k {
                    Lookalike::Homoglyph => "uses look-alike characters to imitate",
                    Lookalike::Typo => "is a one-letter misspelling of",
                    Lookalike::NameOnOtherDomain => "borrows the name of",
                };
                f.add(4, format!("A link goes to {}, which {why} {}.", l.host, br.name));
            }
        }
        if SHORTENERS.contains(&reg.as_str()) {
            link_points += if claimed.is_some() && !domain_is_legit { 2 } else { 1 };
        } else if let Some(b) = claimed
            && !domain_is_legit && brand_for_domain(&l.host).is_none() && !NEUTRAL.contains(&reg.as_str()) && (claim_source == "name" || claim_source == "lookalike") && reg != from_reg {
                link_points += 1;
                let _ = b;
            }
    }
    if link_points > 0 {
        let b = claimed.map_or("the company it claims", |b| b.name);
        f.add(link_points.min(3), format!("Links in this message don't go to {b}'s own website (or are shortened links that hide where they go)."));
    }

    // 5. What it asks you to do.
    let recovery = phrases(&body_lower, &["seed phrase", "recovery phrase", "secret recovery", "private key", "12-word", "24-word", "12 words", "24 words", "wallet phrase"]);
    if recovery {
        f.critical(6, "It asks for a wallet recovery phrase or private key. No real company will ever ask for that.");
    }
    let urgency = phrases(&body_lower, &["within 24 hours", "within 48 hours", "immediately", "act now", "urgent", "final notice", "last warning", "has been suspended", "will be suspended", "will be closed", "will be terminated", "has been locked", "limited access", "unusual activity", "unauthorized", "unusual sign", "expires today", "failure to"]);
    let credential = phrases(&body_lower, &["verify your account", "verify your identity", "confirm your account", "confirm your identity", "confirm your password", "update your payment", "update your billing", "re-enter your", "enter your password", "sign in to your account", "log in to your account", "security check", "validate your", "reactivate your"]);
    let money = phrases(&body_lower, &["gift card", "wire transfer", "bitcoin", "western union", "moneygram", "payment failed", "payment declined", "invoice attached", "tax refund", "you have won", "lottery", "inheritance", "processing fee", "your refund"]);
    let secrecy = phrases(&body_lower, &["do not tell", "don't tell anyone", "keep this confidential", "do not share this with"]);
    let pressure = [urgency, credential, money, secrecy].iter().filter(|b| **b).count() as i32;
    let sender_unproven = !(dmarc_pass || dkim_pass_aligned) || !domain_is_legit;
    if pressure > 0 && sender_unproven {
        let mut what = vec![];
        if urgency {
            what.push("a threat or deadline");
        }
        if credential {
            what.push("a request to verify or sign in");
        }
        if money {
            what.push("money, gift cards or a refund");
        }
        if secrecy {
            what.push("secrecy");
        }
        f.add(pressure.min(3) + i32::from(claimed.is_some() && !domain_is_legit), format!("The wording pushes you to act: {}.", what.join(", ")));
    }
    if claimed.is_some() && !domain_is_legit && has_phone(&body_lower) && (money || urgency || phrases(&body_lower, &["call us", "call this number", "customer support", "helpline", "toll free", "toll-free"])) {
        f.add(2, "It asks you to phone a number. Scammers use fake support numbers to take control of computers and accounts.");
    }
    if let Some(b) = claimed {
        let mentioned = BRANDS.iter().filter(|x| !std::ptr::eq(*x, b)).count() > 0; // keep the scan simple and cheap
        let _ = mentioned;
    }
    // A message that never claimed a name in the sender line, but is all about a company.
    if claimed.is_none() && (credential || recovery || money) {
        for br in BRANDS.iter().filter(|b| !b.strict) {
            if br.words.iter().any(|w| w.len() >= 5 && (subject_lower.contains(w) || body_lower.matches(w).count() >= 2)) && !br.domains.iter().any(|d| domain == *d || domain.ends_with(&format!(".{d}"))) {
                f.add(3, format!("It talks about {} and asks you to act, but it was not sent from {}.", br.name, br.name));
                claimed = Some(br);
                break;
            }
        }
    }

    // 6. Attachments.
    for name in &files {
        let lower = name.to_lowercase();
        let parts: Vec<&str> = lower.split('.').collect();
        let ext = parts.last().copied().unwrap_or("");
        let doubled = parts.len() >= 3 && ["pdf", "doc", "docx", "xls", "xlsx", "jpg", "png", "txt"].contains(&parts[parts.len() - 2]) && (RISKY_EXT.contains(&ext) || LURE_EXT.contains(&ext));
        if doubled || RISKY_EXT.contains(&ext) {
            f.critical(5, format!("The attachment \"{}\" is a program or script, not a document. Don't open it.", crate::text::display_line(name, 60)));
        } else if LURE_EXT.contains(&ext) {
            f.add(if claimed.is_some() { 4 } else { 2 }, format!("The attachment \"{}\" can run code or show a fake login page when opened.", crate::text::display_line(name, 60)));
        }
    }

    // Verdict.
    let claims = claimed.map(|b| b.name);
    f.reasons.sort_by(|a, b| b.0.cmp(&a.0));
    let reasons: Vec<String> = f.reasons.into_iter().map(|(_, t)| t).collect();
    let level = if f.critical && f.score >= 6 || f.score >= 8 {
        Level::Scam
    } else if f.score >= 3 || f.critical {
        Level::Suspicious
    } else if domain_is_legit && claimed.is_some() && (dmarc_pass || dkim_pass_aligned) {
        Level::Verified
    } else {
        Level::Normal
    };
    let reasons = if level == Level::Normal || level == Level::Verified { vec![] } else { reasons };
    Verdict { level, claims: if level == Level::Normal { None } else { claims }, reasons }
}

/// Version of the checking rules; see [`backfill`].
const RULES: &str = "1";

/// Check messages that have no verdict yet, a few hundred at a time so the window never freezes.
/// Returns how many are still waiting.
pub fn backfill(conn: &rusqlite::Connection, batch: usize) -> rusqlite::Result<usize> {
    // When the rules improve (bump RULES), every stored verdict is dropped and worked out again.
    let have: Option<String> = conn.query_row("SELECT value FROM settings WHERE key='risk_rules'", [], |r| r.get(0)).ok();
    if have.as_deref() != Some(RULES) {
        conn.execute("UPDATE messages SET risk = -1", [])?;
        conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES ('risk_rules', ?1)", [RULES])?;
    }
    let rows: Vec<(i64, Vec<u8>)> = {
        let mut st = conn.prepare("SELECT id, raw_mime FROM messages WHERE risk < 0 ORDER BY id DESC LIMIT ?1")?;
        
        st.query_map([batch as i64], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    for (id, raw) in &rows {
        conn.execute("UPDATE messages SET risk = ?1 WHERE id = ?2", rusqlite::params![check(raw).level.code(), id])?;
    }
    conn.query_row("SELECT COUNT(*) FROM messages WHERE risk < 0", [], |r| r.get::<_, i64>(0)).map(|n| n as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(headers: &str, body: &str) -> Vec<u8> {
        format!("{headers}\r\nSubject: Hello\r\nDate: Wed, 18 Nov 2026 09:14:00 +0000\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n").into_bytes()
    }

    const PASS: &str = "Authentication-Results: mx.example.net; dkim=pass header.d=paypal.com; spf=pass smtp.mailfrom=paypal.com; dmarc=pass (p=REJECT) header.from=paypal.com\r\n";

    #[test]
    fn the_real_thing_is_verified() {
        let v = check(&mail(&format!("{PASS}From: PayPal <service@paypal.com>"), "Your receipt is attached to your account."));
        assert_eq!((v.level, v.claims), (Level::Verified, Some("PayPal")), "{v:?}");
        assert!(v.headline().contains("really came from PayPal"));
    }

    #[test]
    fn a_legit_looking_address_that_fails_the_sender_checks_is_a_forgery() {
        let h = "Authentication-Results: mx.example.net; spf=fail smtp.mailfrom=evil.example; dkim=none; dmarc=fail header.from=paypal.com\r\nFrom: PayPal <service@paypal.com>";
        let v = check(&mail(h, "Please log in to your account."));
        assert_eq!(v.level, Level::Scam, "{v:?}");
        assert!(v.reasons[0].contains("Forged sender"), "{:?}", v.reasons);
    }

    #[test]
    fn display_name_says_a_company_but_the_address_is_someone_elses() {
        let v = check(&mail("From: \"PayPal Security Team\" <help.desk7781@gmail.com>", "Your account has been suspended. Verify your account within 24 hours: https://paypal-secure-login.example.net/verify"));
        assert_eq!(v.level, Level::Scam, "{v:?}");
        assert_eq!(v.claims, Some("PayPal"));
        assert!(v.reasons.iter().any(|r| r.contains("free personal email")), "{:?}", v.reasons);
    }

    #[test]
    fn look_alike_domains_are_caught() {
        for d in ["paypa1.com", "paypall.com", "paypal-security.com", "secure-paypal.net", "paypal.net", "pаypal.com", "xn--pypal-4ve.com"] {
            let v = check(&mail(&format!("From: Billing <billing@{d}>"), "Please update your payment details."));
            assert!(v.level == Level::Scam || v.level == Level::Suspicious, "{d}: {v:?}");
            assert_eq!(v.claims, Some("PayPal").filter(|_| !d.starts_with("xn--")).or(v.claims), "{d}");
        }
        for d in ["amaz0n.com", "arnazon.com", "amazon-support.com", "micr0soft.com", "rnicrosoft.com", "netflix-billing.com", "app1e.com"] {
            let v = check(&mail(&format!("From: Orders <orders@{d}>"), "Your order."));
            assert!(v.level != Level::Normal, "{d}: {v:?}");
        }
    }

    #[test]
    fn real_companies_and_neutral_names_are_not_flagged() {
        for (from, auth) in [("Amazon.com <ship-confirm@amazon.com>", ""), ("AWS Notifications <no-reply@sns.amazonaws.com>", ""), ("Pineapple Fan Club <hi@pineapple.com>", ""), ("Ada Lovelace <ada@example.org>", ""), ("Mum <mum@gmail.com>", ""), ("GitHub <noreply@github.com>", "")] {
            let v = check(&mail(&format!("{auth}From: {from}"), "Hi there, here is the thing you asked about."));
            assert!(matches!(v.level, Level::Normal | Level::Verified), "{from}: {v:?}");
        }
        // A sentence with a common word is not a brand claim.
        let v = check(&mail("From: \"Visa appointment reminder\" <clinic@example.org>", "See you Tuesday."));
        assert_eq!(v.level, Level::Normal, "{v:?}");
        let v = check(&mail("From: \"Target Marketing Group\" <hello@example.org>", "Hello."));
        assert_eq!(v.level, Level::Normal, "{v:?}");
    }

    #[test]
    fn a_link_that_says_one_place_and_goes_another_is_caught() {
        let raw = "From: Alerts <alerts@example.org>\r\nSubject: Check this\r\nMIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Sign in at <a href=\"https://evil-login.example.net/p\">https://www.paypal.com/signin</a></p>";
        let v = check(raw.as_bytes());
        assert_eq!(v.level, Level::Scam, "{v:?}");
        assert!(v.reasons.iter().any(|r| r.contains("says it goes to")), "{:?}", v.reasons);
    }

    #[test]
    fn link_tricks_are_caught() {
        let body = "Go to https://paypal.com@evil.example.net/login now";
        assert!(check(&mail("From: Hi <hi@example.org>", body)).reasons.iter().any(|r| r.contains("@ sign")));
        let v = check(&mail("From: Hi <hi@example.org>", "Open https://paypal.com.account-verify.example.net/x"));
        assert!(v.reasons.iter().any(|r| r.contains("dresses up as PayPal")), "{v:?}");
        let v = check(&mail("From: Hi <hi@example.org>", "Open http://192.168.4.4/login"));
        assert!(v.reasons.iter().any(|r| r.contains("IP address")));
    }

    #[test]
    fn crypto_recovery_phrase_requests_are_always_flagged() {
        let v = check(&mail("From: Ledger Support <support@ledger-help.example.net>", "To restore access, enter your 24 words recovery phrase here."));
        assert_eq!(v.level, Level::Scam, "{v:?}");
    }

    #[test]
    fn dangerous_attachments_are_flagged() {
        let raw = "From: Invoices <inv@example.org>\r\nSubject: Invoice\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n--B\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"invoice.pdf.exe\"\r\n\r\nMZ\r\n--B--\r\n";
        let v = check(raw.as_bytes());
        assert_ne!(v.level, Level::Normal);
        assert!(v.reasons.iter().any(|r| r.contains("invoice.pdf.exe")));
    }

    #[test]
    fn callback_scams_with_a_brand_and_a_phone_number_are_flagged() {
        let v = check(&mail("From: Geek Squad <billing@mail-order7.example.net>", "Your invoice attached: $499.99 renewal. If you did not authorize this call us at +1 (888) 555-0142 immediately."));
        assert!(v.level == Level::Scam || v.level == Level::Suspicious, "{v:?}");
        assert!(v.reasons.iter().any(|r| r.contains("phone")), "{:?}", v.reasons);
    }

    #[test]
    fn ordinary_mail_is_left_alone() {
        for body in ["Lunch on Friday? I'll bring the maps.", "Here are the notes from Tuesday.\r\n\r\nSee https://example.org/notes"] {
            assert_eq!(check(&mail("From: Grace <grace@example.org>", body)).level, Level::Normal);
        }
        assert_eq!(check(b"").level, Level::Normal);
        assert_eq!(check(b"\xff\xfe garbage").level, Level::Normal);
    }

    #[test]
    fn sender_checks_written_by_the_sender_lower_down_are_ignored() {
        // The topmost header is the receiving server's. A forged "pass" further down must not count.
        let h = "Authentication-Results: mx.example.net; dmarc=fail header.from=paypal.com; spf=fail\r\nAuthentication-Results: forged; dmarc=pass header.from=paypal.com\r\nFrom: PayPal <service@paypal.com>";
        assert_eq!(check(&mail(h, "Hi")).level, Level::Scam);
    }

    #[test]
    fn short_brand_domains_do_not_cause_false_alarms() {
        let raw = "From: Daily Brief <news@dailybrief.example>\r\nSubject: Read\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hi</p><img src=\"https://t.example/p.gif\"><a href=\"https://x.org/a\">a</a> <a href=\"https://me.net/b\">b</a>";
        assert_eq!(check(raw.as_bytes()).level, Level::Normal);
    }

    #[test]
    fn helpers() {
        assert_eq!(registrable("mail.paypal.com"), "paypal.com");
        assert_eq!(registrable("shop.amazon.co.uk"), "amazon.co.uk");
        assert_eq!(skeleton("PаyPa1"), skeleton("paypal"));
        assert_eq!(edit_distance("paypall", "paypal"), 1);
        assert!(has_phone("call 1-800-555-0100 now") && !has_phone("order 12345 ships soon"));
        assert_eq!(parse_url("https://user:pw@Example.COM:8080/a?b").unwrap(), ("example.com".to_string(), true));
        assert_eq!(Level::from_code(Level::Scam.code()), Level::Scam);
    }
}

#[cfg(test)]
mod robustness {
    /// Damaged and hostile messages must never panic or hang any of the readers.
    #[test]
    fn mutated_messages_never_panic_or_hang() {
        let seeds: [&[u8]; 4] = [
            b"Authentication-Results: mx; dmarc=pass header.from=paypal.com\r\nFrom: \"PayPal\" <a@paypal.com>\r\nTo: b@c.d\r\nSubject: =?UTF-8?B?SGk=?=\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nhello https://x.example/a?utm_source=1\r\n--B\r\nContent-Type: text/html\r\n\r\n<div class=\"ad\"><a href=\"https://paypal.com@evil.example/x\">https://paypal.com</a></div><iframe src=x>\r\n--B--\r\n",
            b"From: a@b.c\r\nContent-Type: text/html; charset=utf-7\r\n\r\n<<<div class=ad><div class=ad><a href=\"\r\n",
            b"Content-Type: multipart/mixed; boundary=\"\"\r\n\r\n--\r\n--",
            "From: =?utf-8?q?=E2=80=AEevil?= <x@xn--pypal-4ve.com>\r\nSubject: \u{202e}gnp.exe\r\n\r\nbody\u{2066}".as_bytes(),
        ];
        let mut seed = 0x9E3779B97F4A7C15u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let started = std::time::Instant::now();
        for _ in 0..1200 {
            let mut m = seeds[next(seeds.len())].to_vec();
            for _ in 0..next(8) {
                match next(4) {
                    0 if !m.is_empty() => {
                        let i = next(m.len());
                        m[i] = next(256) as u8;
                    }
                    1 if !m.is_empty() => {
                        let i = next(m.len());
                        m.remove(i);
                    }
                    2 => {
                        let i = next(m.len() + 1);
                        m.insert(i, next(256) as u8);
                    }
                    _ => m.truncate(next(m.len() + 1)),
                }
            }
            let _ = super::check(&m);
            let _ = crate::text::body_text_with(&m, true);
            let _ = crate::text::body_text_with(&m, false);
            let _ = crate::mirror::headers(&m);
        }
        assert!(started.elapsed().as_secs() < 60, "too slow: {:?}", started.elapsed());
    }
}
