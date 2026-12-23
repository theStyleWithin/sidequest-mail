//! The welcome-screen quote: picked once when the app starts and kept for the session, like a
//! loading-screen tip. The author's own sayings and the person's own quotes come up more often.
//! The mechanism and the lines come from the author's other project; the author's own sayings are credited to Sidequest Mail.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Shown when quotes are off, or every kind is switched off.
pub const FALLBACK: &str = "Let’s make some art";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cat {
    Fun,
    Deep,
    Edgy,
    Famous,
    Mine,
    Custom,
}

/// Category, storage key, label shown in settings.
pub const CATS: [(Cat, &str, &str); 6] = [
    (Cat::Fun, "fun", "Playful and funny"),
    (Cat::Deep, "deep", "Meaningful and thoughtful"),
    (Cat::Edgy, "edgy", "Edgy"),
    (Cat::Famous, "famous", "Well-known lines (with credit)"),
    (Cat::Mine, "mine", "Sayings coined by the author of Sidequest Mail"),
    (Cat::Custom, "custom", "My own quotes"),
];

/// The author's own sayings, shown more often. 
pub const MINE: &[(&str, &str)] = &[
    ("This is the world we live in, and the world we didn’t ask for.", "coined by the author of Sidequest Mail"),
    ("Just because you look the part, dress the part, can do the part, act the part, does not mean you “mentally” are the part.", "coined by the author of Sidequest Mail"),
    ("Some people are babies in adult bodies wearing black business suits.", "coined by the author of Sidequest Mail"),
    ("Price of existing, ain’t it? You’re born into this world and become a profit margin for it.", "coined by the author of Sidequest Mail"),
];

/// (text, credit, category). Credit is empty for unsigned lines.
pub const OTHERS: &[(&str, &str, Cat)] = &[
    ("You know what people really love to see? Watching a hero fail, die trying.", "Green Goblin", Cat::Edgy),
    ("With great power comes great responsibility.", "Uncle Ben", Cat::Famous),
    ("Let’s make some art.", "", Cat::Fun),
    ("Your first draft is allowed to be terrible. That is what second drafts are for.", "", Cat::Deep),
    ("Nobody ever finished a masterpiece by waiting to feel ready.", "", Cat::Deep),
    ("Ctrl+Z is the closest thing humanity has to a time machine. Use it generously.", "", Cat::Fun),
    ("The pixel you are agonising over is, statistically, not the one anybody will notice.", "", Cat::Fun),
    ("Somewhere a very patient computer is rendering your bad idea. Be kind to it.", "", Cat::Fun),
    ("Done is better than perfect, but perfect is better than “I’ll fix it in post”.", "", Cat::Fun),
    ("Every great artist was once a person who stared at a blank canvas and pressed on anyway.", "", Cat::Deep),
    ("Coffee is not a personality, but it does make the video export feel shorter.", "", Cat::Fun),
    ("If it works on the first try, be suspicious.", "", Cat::Fun),
    ("You are not behind. You are on a different timeline with better snacks.", "", Cat::Fun),
    ("Make something weird today. The world has enough beige.", "", Cat::Fun),
    ("Save early, save often, and name your files like you love your future self.", "", Cat::Fun),
    ("The best tool is the one that gets out of your way.", "", Cat::Deep),
    ("Be gentle with yourself. You are running on a brain that also has to remember passwords.", "", Cat::Deep),
    ("Taste is a muscle. Make a lot of things and it gets stronger.", "", Cat::Deep),
    ("Just because you can doesn’t mean you should.", "the author of Sidequest Mail’s mom’s favorite quote", Cat::Deep),
    ("Deleting the layer you love is the hardest and most useful edit there is.", "", Cat::Deep),
    ("Your art does not need an audience to be real. But a cat helps.", "", Cat::Fun),
    ("Be the kind of person your dog thinks you are, and your draft folder thinks you will become.", "", Cat::Fun),
    ("Everything is a rough sketch until you decide to stop.", "", Cat::Deep),
    ("Offline, private, and nobody’s product. Make whatever you want.", "", Cat::Fun),
    ("The universe is under no obligation to make sense. Your design, however, is.", "", Cat::Deep),
    ("Kindness is cheap to give and absurdly expensive to fake.", "", Cat::Deep),
    ("You can’t please everyone. Please the person you were when you started drawing.", "", Cat::Deep),
    ("Some bugs are features that have not met their audience yet.", "", Cat::Fun),
    ("Be careful who you take advice from. A map drawn by someone who has never left home is still a map.", "", Cat::Edgy),
    ("A calm mind makes cleaner lines.", "", Cat::Deep),
    ("Cats do not need undo. They push it off the table and call it a day.", "", Cat::Fun),
    ("Rest is part of the work. The pencil needs sharpening too.", "", Cat::Deep),
    ("Courage is making the first mark on the clean page.", "", Cat::Deep),
    ("Anyone can follow a tutorial. Nobody else can follow your weird idea.", "", Cat::Edgy),
    ("Hustle culture is just anxiety with a LinkedIn account.", "", Cat::Edgy),
    ("Your inner critic has zero qualifications and a lot of confidence.", "", Cat::Edgy),
    ("Not everything needs to be monetised. Some things are just yours.", "", Cat::Edgy),
    ("Opinions are free, and you are getting what you paid for.", "", Cat::Edgy),
    ("Nobody is coming to save your project. Good thing you are already here.", "", Cat::Edgy),
];

const MAX_CUSTOM: usize = 200;
const MAX_TEXT: usize = 300;
const MAX_BY: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Custom {
    pub t: String,
    #[serde(default)]
    pub by: String,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuoteConfig {
    #[serde(default = "yes")]
    pub on: bool,
    /// Missing keys mean "on".
    #[serde(default)]
    pub cats: BTreeMap<String, bool>,
    #[serde(default)]
    pub custom: Vec<Custom>,
}

impl Default for QuoteConfig {
    fn default() -> Self {
        QuoteConfig { on: true, cats: BTreeMap::new(), custom: Vec::new() }
    }
}

fn clean(s: &str, max: usize) -> String {
    s.chars().filter_map(|c| if c.is_whitespace() { Some(' ') } else if c.is_control() { None } else { Some(c) }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

impl QuoteConfig {
    pub fn enabled(&self, key: &str) -> bool {
        self.cats.get(key).copied().unwrap_or(true)
    }

    pub fn set_enabled(&mut self, key: &str, on: bool) {
        self.cats.insert(key.to_string(), on);
    }

    /// Drop anything damaged or over the limits, so a hand-edited or corrupt file can't cause trouble.
    pub fn sanitize(&mut self) {
        self.cats.retain(|k, _| CATS.iter().any(|(_, key, _)| key == k));
        for q in &mut self.custom {
            q.t = clean(&q.t, MAX_TEXT);
            q.by = clean(&q.by, MAX_BY);
        }
        self.custom.retain(|q| !q.t.is_empty());
        self.custom.truncate(MAX_CUSTOM);
    }

    /// Add the person's own quote. Returns false when the limit is reached or the text is empty.
    pub fn add_custom(&mut self, text: &str, by: &str) -> bool {
        let t = clean(text, MAX_TEXT);
        if t.is_empty() || self.custom.len() >= MAX_CUSTOM {
            return false;
        }
        self.custom.push(Custom { t, by: clean(by, MAX_BY) });
        self.set_enabled("custom", true);
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quote {
    pub text: String,
    pub by: String,
}

pub fn count(cfg: &QuoteConfig, cat: Cat) -> usize {
    match cat {
        Cat::Mine => MINE.len(),
        Cat::Custom => cfg.custom.len(),
        c => OTHERS.iter().filter(|q| q.2 == c).count(),
    }
}

/// True when at least one quote could be shown with the current settings.
pub fn any_available(cfg: &QuoteConfig) -> bool {
    cfg.on && CATS.iter().any(|(c, key, _)| cfg.enabled(key) && count(cfg, *c) > 0)
}

/// Pick a quote. `last` is the previous one, which is avoided when possible. `rnd` returns
/// numbers in [0, 1). `None` means "show the fallback line".
pub fn pick(cfg: &QuoteConfig, last: &str, rnd: &mut dyn FnMut() -> f64) -> Option<Quote> {
    let key_of = |c: Cat| CATS.iter().find(|x| x.0 == c).map_or("", |x| x.1);
    let rest: Vec<Quote> = OTHERS.iter().filter(|q| cfg.enabled(key_of(q.2))).map(|q| Quote { text: q.0.into(), by: q.1.into() }).collect();
    let mine: Vec<Quote> = if cfg.enabled("mine") { MINE.iter().map(|q| Quote { text: q.0.into(), by: q.1.into() }).collect() } else { vec![] };
    let custom: Vec<Quote> = if cfg.enabled("custom") { cfg.custom.iter().map(|q| Quote { text: q.t.clone(), by: q.by.clone() }).collect() } else { vec![] };
    if !cfg.on || rest.len() + mine.len() + custom.len() == 0 {
        return None;
    }
    let mut chosen = None;
    for _ in 0..8 {
        let r = rnd();
        // The author's and the person's own lines show more often: 30% each when they exist.
        let mut list = &rest;
        if !custom.is_empty() && r < 0.3 {
            list = &custom;
        } else if !mine.is_empty() && r < if custom.is_empty() { 0.3 } else { 0.6 } {
            list = &mine;
        }
        if list.is_empty() {
            list = [&rest, &mine, &custom].into_iter().find(|l| !l.is_empty()).expect("one list is non-empty");
        }
        let q = &list[((rnd() * list.len() as f64) as usize).min(list.len() - 1)];
        chosen = Some(q.clone());
        if q.text != last {
            break;
        }
    }
    chosen
}

/// A random number in [0, 1) from the operating system.
pub fn os_random() -> f64 {
    let mut b = [0u8; 8];
    if getrandom::getrandom(&mut b).is_err() {
        return 0.5;
    }
    (u64::from_le_bytes(b) >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(v: Vec<f64>) -> impl FnMut() -> f64 {
        let mut i = 0;
        move || {
            let x = v[i % v.len()];
            i += 1;
            x
        }
    }

    #[test]
    fn picks_from_enabled_categories_only() {
        let mut cfg = QuoteConfig::default();
        for k in ["fun", "deep", "famous", "mine"] {
            cfg.set_enabled(k, false);
        }
        for i in 0..200 {
            let mut r = seq(vec![(i as f64 * 0.37) % 1.0, (i as f64 * 0.11) % 1.0]);
            let q = pick(&cfg, "", &mut r).unwrap();
            let (_, _, cat) = OTHERS.iter().find(|o| o.0 == q.text).unwrap();
            assert_eq!(*cat, Cat::Edgy);
        }
    }

    #[test]
    fn off_or_everything_disabled_gives_the_fallback() {
        let mut cfg = QuoteConfig { on: false, ..Default::default() };
        assert!(pick(&cfg, "", &mut seq(vec![0.5])).is_none());
        cfg.on = true;
        for (_, k, _) in CATS {
            cfg.set_enabled(k, false);
        }
        assert!(pick(&cfg, "", &mut seq(vec![0.5])).is_none());
        assert!(!any_available(&cfg));
    }

    #[test]
    fn does_not_repeat_the_last_quote_when_it_can_help_it() {
        let cfg = QuoteConfig::default();
        let first = pick(&cfg, "", &mut seq(vec![0.9, 0.0])).unwrap();
        // the same random numbers would give the same quote; the retry must move on
        let mut r = seq(vec![0.9, 0.0, 0.9, 0.5]);
        let second = pick(&cfg, &first.text, &mut r).unwrap();
        assert_ne!(first.text, second.text);
    }

    #[test]
    fn own_quotes_come_up_about_thirty_percent_of_the_time() {
        let mut cfg = QuoteConfig::default();
        assert!(cfg.add_custom("  My   own\tline ", "me"));
        let mut hits = 0;
        for _ in 0..2000 {
            if pick(&cfg, "", &mut os_random).unwrap().text == "My own line" {
                hits += 1;
            }
        }
        assert!((450..750).contains(&hits), "{hits} of 2000");
    }

    #[test]
    fn custom_quotes_are_cleaned_and_limited() {
        let mut cfg = QuoteConfig::default();
        assert!(!cfg.add_custom("   \n ", "x"));
        assert!(cfg.add_custom(&"a\u{7}b".repeat(500), &"w".repeat(200)));
        assert_eq!(cfg.custom[0].t.chars().count(), 300);
        assert_eq!(cfg.custom[0].by.chars().count(), 60);
        assert!(!cfg.custom[0].t.contains('\u{7}'));
        for _ in 0..300 {
            cfg.add_custom("x", "");
        }
        assert_eq!(cfg.custom.len(), 200);
    }

    #[test]
    fn sanitize_repairs_damaged_config() {
        let mut cfg: QuoteConfig = serde_json::from_str(r#"{"cats":{"fun":false,"bogus":true},"custom":[{"t":"ok","by":"a"},{"t":"   "},{"t":"\u0001x"}]}"#).unwrap();
        cfg.sanitize();
        assert!(cfg.on, "defaults to on");
        assert!(!cfg.enabled("fun") && cfg.enabled("deep"));
        assert!(!cfg.cats.contains_key("bogus"));
        assert_eq!(cfg.custom.iter().map(|q| q.t.as_str()).collect::<Vec<_>>(), ["ok", "x"]);
    }

    #[test]
    fn every_builtin_quote_is_reasonable() {
        for (t, _, _) in OTHERS {
            assert!(!t.is_empty() && t.chars().count() <= 160 && !t.contains('\n'), "{t}");
        }
        let mut seen = std::collections::HashSet::new();
        assert!(OTHERS.iter().all(|q| seen.insert(q.0)), "duplicates");
    }
}
