// SPDX-License-Identifier: AGPL-3.0-only
//! Music library search parsing and matching.

pub(crate) const UI_W: f64 = 1024.;
pub(crate) const UI_H: f64 = 768.;

#[derive(Default)]
pub(crate) struct LibrarySearchFields<'a> {
    pub(crate) title: &'a str,
    pub(crate) subtitle: &'a str,
    pub(crate) folder: &'a str,
    pub(crate) composer: &'a str,
    pub(crate) arranger: &'a str,
    pub(crate) copyright: &'a str,
    pub(crate) license: &'a str,
    pub(crate) tags: &'a str,
    pub(crate) smf_text: &'a str,
    pub(crate) famous_by: &'a str,
    pub(crate) group: &'a str,
}

#[cfg(test)]
impl LibrarySearchFields<'_> {
    pub(crate) fn field(&self, name: &str) -> Option<&str> {
        match name.to_ascii_lowercase().as_str() {
            "title" => Some(self.title),
            "subtitle" => Some(self.subtitle),
            "folder" => Some(self.folder),
            "composer" => Some(self.composer),
            "arranger" => Some(self.arranger),
            "copyright" => Some(self.copyright),
            "license" => Some(self.license),
            "tags" => Some(self.tags),
            "famousby" | "madefamousby" => Some(self.famous_by),
            "group" | "groups" => Some(self.group),
            _ => None,
        }
    }
    pub(crate) fn any_field_contains(&self, value: &str) -> bool {
        [
            self.title,
            self.subtitle,
            self.folder,
            self.composer,
            self.arranger,
            self.copyright,
            self.license,
            self.tags,
            self.smf_text,
            self.famous_by,
            self.group,
        ]
        .iter()
        .any(|field| field.to_lowercase().contains(&value.to_lowercase()))
    }
}

#[cfg(test)]
pub(crate) fn search_term_matches(fields: &LibrarySearchFields<'_>, term: &str) -> bool {
    if let Some((field, value)) = term.split_once(':') {
        if let Some(value) = value.strip_prefix('-') {
            return fields
                .field(field)
                .is_some_and(|field| !field.to_lowercase().contains(&value.to_lowercase()));
        }
        return fields
            .field(field)
            .is_some_and(|field| field.to_lowercase().contains(&value.to_lowercase()));
    }
    if let Some(value) = term.strip_prefix('-') {
        return !fields.any_field_contains(value);
    }
    fields.any_field_contains(term)
}

pub(crate) struct SearchTerm {
    pub(crate) field: Option<usize>,
    pub(crate) negative: bool,
    pub(crate) value: String,
}
pub(crate) struct LibraryQuery {
    pub(crate) clauses: Vec<Vec<SearchTerm>>,
    pub(crate) needs_smf: bool,
    pub(crate) needs_proprietary: bool,
    pub(crate) needs_group: bool,
}
impl LibraryQuery {
    pub(crate) fn parse(query: &str) -> Self {
        let (mut needs_smf, mut needs_proprietary, mut needs_group) = (false, false, false);
        let clauses = query
            .split(" OR ")
            .map(|clause| {
                clause
                    .split_whitespace()
                    .map(|term| {
                        // Preserve the metadata planner's pre-existing conservative
                        // treatment of unknown and qualified negation tokens.
                        match term.strip_prefix('-').unwrap_or(term).split_once(':') {
                            Some((field, _)) => {
                                needs_smf |= !(field.eq_ignore_ascii_case("folder")
                                    || field.eq_ignore_ascii_case("title"));
                                needs_proprietary |= !field.eq_ignore_ascii_case("folder");
                            }
                            None => {
                                needs_smf = true;
                                needs_proprietary = true;
                            }
                        }
                        let (field, raw) = if let Some((name, raw)) = term.split_once(':') {
                            (
                                Some(match name.to_ascii_lowercase().as_str() {
                                    "title" => 0,
                                    "subtitle" => 1,
                                    "folder" => 2,
                                    "composer" => 3,
                                    "arranger" => 4,
                                    "copyright" => 5,
                                    "license" => 6,
                                    "tags" => 7,
                                    "famousby" | "madefamousby" => 9,
                                    "group" | "groups" => 10,
                                    _ => usize::MAX,
                                }),
                                raw,
                            )
                        } else {
                            (None, term)
                        };
                        needs_group |= field.is_none_or(|i| i == 10);
                        SearchTerm {
                            field,
                            negative: raw.starts_with('-'),
                            value: raw.strip_prefix('-').unwrap_or(raw).to_lowercase(),
                        }
                    })
                    .collect()
            })
            .collect();
        Self {
            clauses,
            needs_smf,
            needs_proprietary,
            needs_group,
        }
    }
    pub(crate) fn matches(&self, f: &LibrarySearchFields<'_>) -> bool {
        let fields = [
            f.title,
            f.subtitle,
            f.folder,
            f.composer,
            f.arranger,
            f.copyright,
            f.license,
            f.tags,
            f.smf_text,
            f.famous_by,
            f.group,
        ];
        // Reuse the first Unicode normalization for every term that
        // consults that field. Empty/ASCII lowercase fields borrow.
        let lower: [std::cell::OnceCell<std::borrow::Cow<'_, str>>; 11] =
            std::array::from_fn(|_| std::cell::OnceCell::new());
        let contains = |i: usize, value: &str| {
            if value.is_empty() {
                return true;
            }
            lower[i]
                .get_or_init(|| {
                    let field = fields[i];
                    if field.is_ascii() && !field.bytes().any(|b| b.is_ascii_uppercase()) {
                        std::borrow::Cow::Borrowed(field)
                    } else {
                        std::borrow::Cow::Owned(field.to_lowercase())
                    }
                })
                .contains(value)
        };
        self.clauses.iter().any(|c| {
            c.iter().all(|t| match t.field {
                Some(i) if i < fields.len() => contains(i, &t.value) != t.negative,
                Some(_) => false,
                None => (0..fields.len()).any(|i| contains(i, &t.value)) != t.negative,
            })
        })
    }
    pub(crate) fn needs_metadata(&self, proprietary: bool) -> bool {
        if proprietary {
            self.needs_proprietary
        } else {
            self.needs_smf
        }
    }
}
#[cfg(test)]
pub(crate) fn song_matches_search_fields(fields: &LibrarySearchFields<'_>, query: &str) -> bool {
    LibraryQuery::parse(query).matches(fields)
}
