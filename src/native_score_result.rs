// SPDX-License-Identifier: AGPL-3.0-only
use std::collections::BTreeMap;
#[derive(Clone, Copy, Debug)]
pub struct ExpectedNote {
    pub start: i64,
    pub end: i64,
    pub pitch: i32,
    pub hand: u8,
}
pub fn sort_prepared<T>(notes: &mut [T], key: impl FnMut(&T) -> (i64, i64, i16, u16)) {
    notes.sort_by_key(key);
}
fn selected(n: &ExpectedNote, mask: u8) -> bool {
    (n.hand == 1 && mask & 2 != 0) || (n.hand == 2 && mask & 1 != 0)
}
pub fn expected_duration(notes: &[ExpectedNote], mask: u8) -> (i64, i64) {
    let mut total = 0i64;
    let mut union = 0i64;
    let mut active: Option<(i64, i64)> = None;
    for n in notes.iter().filter(|n| selected(n, mask)) {
        total = total.saturating_add(n.end.saturating_sub(n.start));
        match active {
            Some((start, end)) if n.start <= end => active = Some((start, end.max(n.end))),
            Some((start, end)) => {
                union = union.saturating_add(end.saturating_sub(start));
                active = Some((n.start, n.end));
            }
            None => active = Some((n.start, n.end)),
        }
    }
    if let Some((start, end)) = active {
        union = union.saturating_add(end.saturating_sub(start));
    }
    (union, total)
}
pub fn score_key(notes: &[ExpectedNote], mask: u8, melody: bool) -> String {
    digest_notes(notes.iter().filter(|n| selected(n, mask)), melody)
}
pub fn track_key(notes: &[ExpectedNote]) -> String {
    digest_notes(notes.iter(), false)
}
fn digest_notes<'a>(notes: impl Iterator<Item = &'a ExpectedNote>, melody: bool) -> String {
    let mut digest = md5::Context::new();
    let mut first = None;
    for n in notes {
        let start = *first.get_or_insert(n.start);
        digest.consume((n.pitch + 1).to_le_bytes());
        digest.consume((n.start.saturating_sub(start) / 200 + 2).to_le_bytes());
        digest.consume((n.end.saturating_sub(start) / 200 + 3).to_le_bytes());
    }
    if melody {
        digest.consume(1234i32.to_le_bytes());
    }
    format!("{:x}", digest.compute())
}
#[derive(Clone, Copy, Debug)]
pub struct Hold {
    pub start: i64,
    pub end: i64,
    pub attack: i64,
    pub release: Option<i64>,
}
#[derive(Clone, Debug)]
pub struct FinalInput {
    pub mode: u8,
    pub settled: f64,
    pub hits: u32,
    pub attempts: u32,
    pub wrong: u32,
    pub events: u32,
    pub expected_union: i64,
    pub expected_total: i64,
    pub elapsed: i64,
    pub length: i64,
}
#[derive(Clone, Debug)]
pub struct FinalResult {
    /// Key of the selected prepared records, not a proof of SMF/role parity.
    pub prepared_key: Option<String>,
    pub credited: i64,
    pub expected_union: i64,
    pub expected_total: i64,
    pub weighted: f64,
    pub score: f64,
    pub published: bool,
    pub overage: i64,
}
pub fn finalize(input: &FinalInput, notes: &[Hold]) -> FinalResult {
    let credited = notes.iter().fold(0i64, |sum, n| {
        sum.saturating_add(crate::praise::credited_us(
            n.start,
            n.end,
            n.attack,
            n.release.unwrap_or(n.end),
        ))
    });
    let mut weighted = input.settled;
    for n in notes
        .iter()
        .filter(|n| n.release.is_none() && n.attack != 0 && n.end != 0)
    {
        weighted += n.end.saturating_sub(n.start) as f64 * 250. / 1_000_000.;
    }
    let mut score = weighted;
    if input.hits > 0 {
        if input.mode == 1 {
            score = if input.expected_total > 0 {
                credited as f64 / ((input.expected_total as f64 / 1_000_000.) * 1_000_000.)
                    * 25.
                    * 100.
            } else {
                0.
            };
            if input.events != 0 && input.expected_union != 0 && input.attempts != 0 {
                score += input.hits.saturating_sub(input.wrong) as f64 / input.attempts as f64
                    * 100.
                    * 75.;
            }
        }
        score = if (0. ..2147483648.).contains(&score) {
            score.trunc()
        } else {
            0.
        };
    }
    FinalResult {
        prepared_key: None,
        credited,
        expected_union: input.expected_union,
        expected_total: input.expected_total,
        weighted,
        score,
        published: input.hits > 0 && score > 0.,
        overage: if input.hits > 0 && input.mode == 1 {
            input.elapsed.saturating_sub(input.length).max(0)
        } else {
            0
        },
    }
}
/// Native writer uses UTC and "%Y-%b-%d %T"; use fixed English month
/// names (the verified fixture convention), independent of Linux locale.
pub fn format_utc(unix_seconds: i64) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = unix_seconds.div_euclid(86_400);
    let seconds = unix_seconds.rem_euclid(86_400);
    // Gregorian civil date from Unix days, with signed era arithmetic.
    let z = days.checked_add(719_468)?;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    if !(0..=9999).contains(&year) {
        return None;
    }
    Some(format!(
        "{year:04}-{}-{day:02} {:02}:{:02}:{:02}",
        MONTHS[(month - 1) as usize],
        seconds / 3600,
        (seconds / 60) % 60,
        seconds % 60
    ))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredScore {
    pub attempts: i32,
    pub hits: i32,
    pub wrong: i32,
    pub events: i32,
    pub best: i32,
    pub speed_integral: i64,
    pub score: i64,
    pub credited: i64,
    pub expected_union: i64,
    pub expected_total: i64,
    pub overage: i64,
    pub practice: bool,
    pub recital: bool,
    pub user: String,
    pub date_time: String,
}
impl StoredScore {
    pub fn fields(&self) -> BTreeMap<String, String> {
        let mut f = BTreeMap::new();
        for (key, v) in [
            ("version", 2),
            ("notes-user-could-have-played", self.attempts as i64),
            ("notes-user-actually-played", self.hits as i64),
            ("stray-notes", self.wrong as i64),
            ("total-notes-user-pressed", self.events as i64),
            ("longest-combo", self.best as i64),
            ("speed-integral", self.speed_integral),
            ("score", self.score),
            ("user-held-time", self.credited),
            ("possible-held-time", self.expected_union),
            ("summed-held-time", self.expected_total),
            ("in-practice-mode", i64::from(self.practice)),
        ] {
            f.insert(key.into(), v.to_string());
        }
        if self.practice {
            f.insert("practice-overage-time".into(), self.overage.to_string());
        }
        if self.recital {
            f.insert("recital".into(), "1".into());
        }
        if !self.user.is_empty() {
            f.insert("user".into(), self.user.clone());
        }
        f.insert("date-time".into(), self.date_time.clone());
        f
    }
}
fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(c),
        }
    }
    out
}
fn stats_xml(rec: &StoredScore) -> String {
    use std::fmt::Write;
    let mut out = String::from("<Stats");
    for (k, v) in rec.fields() {
        write!(out, " {}=\"{}\"", k, escape(&v)).unwrap();
    }
    out.push_str(" />");
    out
}
pub fn serialize(scores: &BTreeMap<String, Vec<StoredScore>>) -> String {
    use std::fmt::Write;
    let mut out =
        String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<SongScoreList version=\"2\">\n");
    for (key, records) in scores {
        writeln!(out, "\t<Config hash=\"{}\" version=\"2\">", escape(key)).unwrap();
        for rec in records {
            writeln!(out, "\t\t{}", stats_xml(rec)).unwrap();
        }
        out.push_str("\t</Config>\n");
    }
    out.push_str("</SongScoreList>\n");
    out
}

/// Append a record without normalizing existing XML attributes, optional
/// fields, whitespace or comments. Only the insertion (or expansion of a
/// self-closing parent) changes existing bytes.
pub fn append_xml(xml: Option<&str>, key: &str, rec: &StoredScore) -> Result<String, &'static str> {
    if key.len() != 32
        || !key
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err("invalid hash");
    }
    if rec.hits <= 0 || rec.score <= 0 {
        return Err("unpublishable score");
    }
    let mut expected = match xml {
        Some(text) => parse(text)?,
        None => BTreeMap::new(),
    };
    expected
        .entry(key.to_owned())
        .or_default()
        .push(rec.clone());
    let out = if let Some(text) = xml {
        let doc = roxmltree::Document::parse(text).map_err(|_| "invalid XML")?;
        let root = doc.root_element();
        let group = root
            .children()
            .find(|n| n.is_element() && n.attribute("hash") == Some(key));
        let (parent, insertion) = if let Some(group) = group {
            (group, format!("\n\t\t{}\n\t", stats_xml(rec)))
        } else {
            (
                root,
                format!(
                    "\n\t<Config hash=\"{key}\" version=\"2\">\n\t\t{}\n\t</Config>\n",
                    stats_xml(rec)
                ),
            )
        };
        let range = parent.range();
        let fragment = &text[range.clone()];
        let mut output = text.to_owned();
        if fragment.ends_with("/>") {
            output.replace_range(
                range.end - 2..range.end,
                &format!(">{insertion}</{}>", parent.tag_name().name()),
            );
        } else {
            let close = fragment.rfind("</").ok_or("missing closing tag")? + range.start;
            output.insert_str(close, &insertion);
        }
        output
    } else {
        serialize(&expected)
    };
    if parse(&out)? != expected {
        return Err("append roundtrip mismatch");
    }
    Ok(out)
}

/// Strict revision-2 reader. Refuse unknown structure or attributes instead
/// of rewriting an unrecognized history. No DTD/entity processing.
pub fn parse(xml: &str) -> Result<BTreeMap<String, Vec<StoredScore>>, &'static str> {
    if xml.len() > 64 * 1024 * 1024 {
        return Err("size limit");
    }
    let doc = roxmltree::Document::parse(xml).map_err(|_| "invalid XML")?;
    let root = doc.root_element();
    if !root.has_tag_name("SongScoreList")
        || root.tag_name().namespace().is_some()
        || root.attribute("version") != Some("2")
        || root.attributes().len() != 1
    {
        return Err("unknown root");
    }
    let mut scores = BTreeMap::new();
    fn children<'a, 'i>(n: roxmltree::Node<'a, 'i>) -> Vec<roxmltree::Node<'a, 'i>> {
        n.children()
            .filter(|n| {
                !n.is_comment() && !n.text().is_some_and(|s| n.is_text() && s.trim().is_empty())
            })
            .collect()
    }
    for group in children(root) {
        if !group.has_tag_name("Config")
            || group.tag_name().namespace().is_some()
            || group.attribute("version") != Some("2")
            || group.attributes().len() != 2
        {
            return Err("unknown config");
        }
        let key = group.attribute("hash").ok_or("missing hash")?;
        if key.len() != 32
            || !key
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err("invalid hash");
        }
        let mut records = Vec::new();
        for n in children(group) {
            if !n.has_tag_name("Stats")
                || n.tag_name().namespace().is_some()
                || !children(n).is_empty()
            {
                return Err("unknown stats");
            }
            let mut attrs = n
                .attributes()
                .map(|a| (a.name(), a.value()))
                .collect::<BTreeMap<_, _>>();
            if n.attributes().any(|a| a.namespace().is_some()) {
                return Err("namespaced attribute");
            }
            if attrs.remove("version") != Some("2") {
                return Err("unknown stats revision");
            }
            fn get<T: std::str::FromStr>(
                m: &mut BTreeMap<&str, &str>,
                k: &str,
            ) -> Result<T, &'static str> {
                m.remove(k)
                    .ok_or("missing value")?
                    .parse()
                    .map_err(|_| "invalid value")
            }
            fn boolean(
                m: &mut BTreeMap<&str, &str>,
                k: &str,
                required: bool,
            ) -> Result<bool, &'static str> {
                match m.remove(k) {
                    Some("0") => Ok(false),
                    Some("1") => Ok(true),
                    None if !required => Ok(false),
                    _ => Err("invalid flag"),
                }
            }
            let practice = boolean(&mut attrs, "in-practice-mode", true)?;
            let recital = boolean(&mut attrs, "recital", false)?;
            let overage = attrs
                .remove("practice-overage-time")
                .map(str::parse)
                .transpose()
                .map_err(|_| "invalid practice-overage-time")?
                .unwrap_or(0);
            let rec = StoredScore {
                attempts: get(&mut attrs, "notes-user-could-have-played")?,
                hits: get(&mut attrs, "notes-user-actually-played")?,
                wrong: get(&mut attrs, "stray-notes")?,
                events: get(&mut attrs, "total-notes-user-pressed")?,
                best: get(&mut attrs, "longest-combo")?,
                speed_integral: get(&mut attrs, "speed-integral")?,
                score: get(&mut attrs, "score")?,
                credited: get(&mut attrs, "user-held-time")?,
                expected_union: get(&mut attrs, "possible-held-time")?,
                expected_total: attrs
                    .remove("summed-held-time")
                    .map(str::parse)
                    .transpose()
                    .map_err(|_| "invalid summed-held-time")?
                    .unwrap_or(0),
                overage,
                practice,
                recital,
                user: attrs.remove("user").unwrap_or("").to_owned(),
                date_time: attrs
                    .remove("date-time")
                    .ok_or("missing date-time")?
                    .to_owned(),
            };
            if !attrs.is_empty() {
                return Err("unknown attribute");
            }
            if [rec.attempts, rec.hits, rec.wrong, rec.events, rec.best]
                .iter()
                .any(|&v| v < 0)
                || [
                    rec.speed_integral,
                    rec.score,
                    rec.credited,
                    rec.expected_union,
                    rec.expected_total,
                    rec.overage,
                ]
                .iter()
                .any(|&v| v < 0)
            {
                return Err("negative score field");
            }
            records.push(rec);
        }
        if scores.insert(key.to_owned(), records).is_some() {
            return Err("duplicate hash");
        }
    }
    Ok(scores)
}
