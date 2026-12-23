//! Takes advertising and tracking out of the text you read. The stored message is never changed:
//! this only affects what is shown, and "Show original" brings everything back.
//!
//! Honest limits: ads are found by how they are labelled (a block marked "advertisement" or
//! "sponsored", ad-network links, tracking parameters). An ad dressed up as ordinary content, or a
//! marketing email that is simply all promotion, can't be told apart from mail you wanted.
//! Remote images, scripts and iframes never load in the first place, so tracking pixels and banner
//! images can't reach anyone's server.

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    /// Ad blocks removed.
    pub ads: usize,
    /// Tracking links, parameters and pixels removed.
    pub trackers: usize,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.ads == 0 && self.trackers == 0
    }
    pub fn add(&mut self, o: Report) {
        self.ads += o.ads;
        self.trackers += o.trackers;
    }
    /// "Removed 2 ads and 5 tracking links", or empty if nothing was removed.
    pub fn summary(&self) -> String {
        let part = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
        match (self.ads, self.trackers) {
            (0, 0) => String::new(),
            (a, 0) => format!("Removed {}", part(a, "ad", "ads")),
            (0, t) => format!("Removed {}", part(t, "tracker", "trackers")),
            (a, t) => format!("Removed {} and {}", part(a, "ad", "ads"), part(t, "tracker", "trackers")),
        }
    }
}

/// Servers whose whole job is showing ads or following people around.
const AD_HOSTS: &[&str] = &[
    "doubleclick.net", "googleadservices.com", "googlesyndication.com", "adservice.google.com", "adsrvr.org", "criteo.com", "criteo.net", "taboola.com", "outbrain.com", "adnxs.com", "amazon-adsystem.com", "pubmatic.com", "rubiconproject.com", "openx.net", "moatads.com", "advertising.com", "adform.net", "smartadserver.com", "casalemedia.com", "bidswitch.net", "2mdn.net", "serving-sys.com", "yieldmo.com", "mgid.com", "revcontent.com", "zemanta.com", "adroll.com", "quantserve.com", "scorecardresearch.com", "bluekai.com", "demdex.net", "everesttech.net", "mathtag.com", "tapad.com", "agkn.com", "rlcdn.com", "exelator.com", "krxd.net", "pixel.facebook.com", "ads.linkedin.com", "ads.twitter.com", "ads.yahoo.com", "analytics.google.com", "google-analytics.com", "mixpanel.com", "segment.io", "hotjar.com", "mouseflow.com",
];

/// Pixel and click-tracking services used by newsletters.
const TRACKER_HOSTS: &[&str] = &["list-manage.com", "mailchimp.com", "sendgrid.net", "mandrillapp.com", "mailgun.org", "sparkpostmail.com", "exacttarget.com", "returnpath.net", "litmus.com", "emltrk.com", "open.convertkit.com", "hubspotemail.net", "hs-analytics.net", "sailthru.com", "customeriomail.com", "bounce.mail"];

const AD_TOKENS: &[&str] = &["ad", "ads", "adv", "advert", "advertisement", "advertising", "adsense", "adslot", "adunit", "sponsor", "sponsors", "sponsored", "googleads", "dfp", "outbrain", "taboola", "promoted"];

const TRACKING_PARAMS: &[&str] = &["fbclid", "gclid", "dclid", "gbraid", "wbraid", "msclkid", "yclid", "mc_eid", "mc_cid", "_hsenc", "_hsmi", "hsctatracking", "igshid", "vero_id", "mkt_tok", "ref_src", "s_cid", "sc_cid", "cmpid", "trk", "trkid", "oly_enc_id", "oly_anon_id", "wickedid", "_ke", "__s", "mibextid", "ttclid", "twclid", "li_fat_id", "spm", "pk_campaign", "pk_kwd", "vgo_ee", "elqtrack", "elqtrackid"];

fn host_in(host: &str, list: &[&str]) -> bool {
    let host = host.to_lowercase();
    list.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let auth = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let host = auth.rsplit('@').next()?.split(':').next()?;
    Some(host.to_lowercase())
}

fn attr_value<'a>(tag: &'a str, lower_tag: &str, name: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(i) = lower_tag[from..].find(name) {
        let at = from + i;
        let before_ok = at == 0 || lower_tag.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = &lower_tag[at + name.len()..];
        if before_ok && rest.starts_with('=') {
            let body = &tag[at + name.len() + 1..];
            let (q, body) = match body.chars().next() {
                Some(c @ ('"' | '\'')) => (c, &body[1..]),
                _ => (' ', body),
            };
            let end = body.find(|c: char| c == q || (q == ' ' && c == '>')).unwrap_or(body.len());
            return Some(&body[..end]);
        }
        from = at + name.len();
    }
    None
}

fn has_ad_token(value: &str) -> bool {
    value.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|t| AD_TOKENS.contains(&t))
}

fn is_ad_tag(tag: &str, lower_tag: &str, name: &str) -> bool {
    if matches!(name, "iframe" | "ins" | "embed" | "object") {
        return true;
    }
    for a in ["class", "id", "aria-label", "title", "data-testid", "data-type"] {
        if attr_value(tag, lower_tag, a).is_some_and(has_ad_token) {
            return true;
        }
    }
    if lower_tag.split_whitespace().skip(1).any(|w| w.starts_with("data-ad") || w.starts_with("data-google-query")) {
        return true;
    }
    if name == "a" {
        if let Some(h) = attr_value(tag, lower_tag, "href").and_then(url_host) {
            return host_in(&h, AD_HOSTS);
        }
    }
    false
}

/// Find where the element opened at `start` (named `name`) ends, counting nested ones.
fn element_end(lower: &str, start: usize, tag_end: usize, name: &str) -> Option<usize> {
    let (open, close) = (format!("<{name}"), format!("</{name}"));
    let mut depth = 1;
    let mut i = tag_end;
    let _ = start;
    while i < lower.len() {
        let next_open = lower[i..].find(&open).map(|p| i + p).filter(|&p| lower[p + open.len()..].starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/'));
        let next_close = lower[i..].find(&close).map(|p| i + p);
        match (next_open, next_close) {
            (Some(o), Some(c)) if o < c => {
                depth += 1;
                i = o + open.len();
            }
            (_, Some(c)) => {
                depth -= 1;
                let end = lower[c..].find('>').map_or(lower.len(), |p| c + p + 1);
                if depth == 0 {
                    return Some(end);
                }
                i = end;
            }
            _ => return None,
        }
    }
    None
}

const BLOCK_TAGS: &[&str] = &["div", "table", "td", "tr", "tbody", "section", "aside", "span", "p", "a", "center", "ins", "iframe", "li", "ul", "figure", "embed", "object", "header", "footer"];

/// Cut ad blocks out of HTML before it is turned into text.
pub fn remove_html_ads(html: &str) -> (String, Report) {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut report = Report::default();
    let mut i = 0;
    while i < html.len() {
        let Some(off) = html[i..].find('<') else {
            out.push_str(&html[i..]);
            break;
        };
        let start = i + off;
        out.push_str(&html[i..start]);
        let tag_end = html[start..].find('>').map_or(html.len(), |p| start + p + 1);
        let tag = &html[start..tag_end];
        let lower_tag = &lower[start..tag_end];
        let name: String = lower_tag[1..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if lower_tag.starts_with("</") || lower_tag.starts_with("<!") {
            out.push_str(tag);
            i = tag_end;
            continue;
        }
        if name == "img" {
            // The image itself never loads. Count the ones that exist only to follow you.
            let tiny = |a: &str| attr_value(tag, lower_tag, a).is_some_and(|v| matches!(v.trim().trim_end_matches("px"), "0" | "1"));
            let src_host = attr_value(tag, lower_tag, "src").and_then(url_host);
            if (tiny("width") && tiny("height")) || src_host.as_deref().is_some_and(|h| host_in(h, AD_HOSTS) || host_in(h, TRACKER_HOSTS)) {
                report.trackers += 1;
            }
        }
        if BLOCK_TAGS.contains(&name.as_str()) && is_ad_tag(tag, lower_tag, &name) {
            let self_closing = lower_tag.ends_with("/>");
            let end = if self_closing { Some(tag_end) } else { element_end(&lower, start, tag_end, &name) };
            match end {
                Some(e) => {
                    report.ads += 1;
                    i = e;
                    continue;
                }
                None => {
                    // No closing tag found: drop only the tag itself.
                    report.ads += 1;
                    i = tag_end;
                    continue;
                }
            }
        }
        out.push_str(tag);
        i = tag_end;
    }
    (out, report)
}

fn is_ad_marker(line: &str) -> bool {
    let l: String = line.trim().trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
    matches!(l.as_str(), "ad" | "ads" | "advert" | "advertisement" | "advertising" | "advertorial" | "sponsored" | "sponsored content" | "sponsored post" | "sponsored link" | "sponsored links" | "promoted" | "promoted content" | "paid content" | "paid partnership" | "partner content" | "paid advertisement")
        || l.starts_with("sponsored by ")
        || l.starts_with("ads by ")
        || l.starts_with("advertisement ")
        || l.starts_with("presented by our sponsor")
        || l.starts_with("a message from our sponsor")
        || l.starts_with("today's sponsor")
        || l.starts_with("this email is sponsored")
}

/// Remove tracking parameters from one URL. Returns the cleaned URL and whether anything was removed.
pub fn clean_url(url: &str) -> (String, bool) {
    let (base, frag) = match url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (url, None),
    };
    let Some((path, query)) = base.split_once('?') else { return (url.to_string(), false) };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|kv| {
            let k = kv.split('=').next().unwrap_or("").to_lowercase();
            !(k.starts_with("utm_") || k.starts_with("mc_") && k != "mc_" || TRACKING_PARAMS.contains(&k.as_str()))
        })
        .collect();
    if kept.len() == query.split('&').count() {
        return (url.to_string(), false);
    }
    let mut out = path.to_string();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    (out, true)
}

fn clean_line_urls(line: &str, report: &mut Report) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find("http") {
        let tail = &rest[i..];
        if !(tail.starts_with("http://") || tail.starts_with("https://")) {
            out.push_str(&rest[..i + 4]);
            rest = &rest[i + 4..];
            continue;
        }
        out.push_str(&rest[..i]);
        let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '>' | '"' | ')' | ']')).unwrap_or(tail.len());
        let (cleaned, changed) = clean_url(&tail[..end]);
        if changed {
            report.trackers += 1;
        }
        out.push_str(&cleaned);
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Clean plain text: marked ad blocks, lines that are only an ad link, tracking parameters.
pub fn clean_text(text: &str) -> (String, Report) {
    let mut report = Report::default();
    let mut out: Vec<String> = Vec::new();
    let mut skipping = 0usize;
    for line in text.lines() {
        if skipping > 0 {
            if line.trim().is_empty() {
                skipping = 0;
            } else {
                skipping -= 1;
                continue;
            }
        }
        if is_ad_marker(line) {
            report.ads += 1;
            skipping = 12; // the ad's own paragraph, up to the next blank line
            continue;
        }
        let t = line.trim();
        if (t.starts_with("http://") || t.starts_with("https://")) && !t.contains(' ') && url_host(t).is_some_and(|h| host_in(&h, AD_HOSTS)) {
            report.ads += 1;
            continue;
        }
        out.push(clean_line_urls(line, &mut report));
    }
    (out.join("\n"), report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marked_ad_blocks_are_cut_out_of_html() {
        let html = r#"<p>Hello Ada</p><div class="content-ad top"><p>Buy now!</p><div>inner</div></div><p>Real news</p><table id="sponsored-links"><tr><td>Deal</td></tr></table><p>Bye</p>"#;
        let (out, r) = remove_html_ads(html);
        assert!(out.contains("Hello Ada") && out.contains("Real news") && out.contains("Bye"), "{out}");
        assert!(!out.contains("Buy now") && !out.contains("inner") && !out.contains("Deal"), "{out}");
        assert_eq!(r.ads, 2);
    }

    #[test]
    fn ad_network_links_iframes_and_pixels_are_removed_or_counted() {
        let html = r#"<a href="https://ad.doubleclick.net/x">Click me</a><iframe src="https://x.example/a"></iframe><img src="https://t.example/p.gif" width="1" height="1"><img src="https://list-manage.com/track/open.php?u=1"><a href="https://example.org/ok">Good link</a>"#;
        let (out, r) = remove_html_ads(html);
        assert!(!out.contains("Click me") && out.contains("Good link"), "{out}");
        assert_eq!((r.ads, r.trackers), (2, 2));
    }

    #[test]
    fn words_that_merely_contain_ad_are_left_alone() {
        let html = r#"<div class="header gradient download shadow"><p>Keep this</p></div><div id="adventure"><p>And this</p></div><div class="headline add-to-cart"><p>And this too</p></div>"#;
        let (out, r) = remove_html_ads(html);
        assert!(out.contains("Keep this") && out.contains("And this too"), "{out}");
        assert_eq!(r.ads, 0);
    }

    #[test]
    fn plain_text_ad_labels_and_their_paragraph_go() {
        let t = "Dear reader,\n\nAdvertisement\nTry SuperWidget today!\nFifty percent off.\n\nHere is your article.\n\nSPONSORED BY Acme\nBuy things\n\nThanks!";
        let (out, r) = clean_text(t);
        assert_eq!(out, "Dear reader,\n\n\nHere is your article.\n\n\nThanks!");
        assert_eq!(r.ads, 2);
        assert_eq!(clean_text("I saw an advertisement for the bank. It was loud.").1.ads, 0, "only a line that is just the label counts");
    }

    #[test]
    fn tracking_parameters_come_off_links_and_real_ones_stay() {
        let (u, changed) = clean_url("https://shop.example/p?id=7&utm_source=news&utm_medium=email&fbclid=abc#top");
        assert_eq!((u.as_str(), changed), ("https://shop.example/p?id=7#top", true));
        assert_eq!(clean_url("https://shop.example/p?utm_source=a").0, "https://shop.example/p");
        assert_eq!(clean_url("https://shop.example/p?q=rust&page=2"), ("https://shop.example/p?q=rust&page=2".into(), false));
        let (out, r) = clean_text("Read https://a.example/x?utm_campaign=z and https://b.example/y?gclid=1&ok=1.");
        assert_eq!(out, "Read https://a.example/x and https://b.example/y?ok=1.");
        assert_eq!(r.trackers, 2);
    }

    #[test]
    fn a_line_that_is_only_an_ad_link_is_removed() {
        let (out, r) = clean_text("Hi\nhttps://googleads.g.doubleclick.net/pagead/x\nBye");
        assert_eq!(out, "Hi\nBye");
        assert_eq!(r.ads, 1);
    }

    #[test]
    fn summary_reads_naturally() {
        assert_eq!(Report { ads: 1, trackers: 0 }.summary(), "Removed 1 ad");
        assert_eq!(Report { ads: 2, trackers: 5 }.summary(), "Removed 2 ads and 5 trackers");
        assert!(Report::default().summary().is_empty());
    }

    #[test]
    fn hostile_html_does_not_panic_or_hang() {
        for h in ["<div class=\"ad\"", "<div class=ad><div class=ad>", "<<<>>>", "<a href=", "<iframe", "</div></div>", &"<div class=\"ad\">".repeat(2000)] {
            let _ = remove_html_ads(h);
        }
        let _ = clean_text(&"http".repeat(10_000));
    }
}
