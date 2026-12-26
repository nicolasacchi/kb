//! What of the new documents goes into the book of what is new: `[ebook]
//! new_skip` and `new_only`, and the tag `no-book` of a document.

use super::{BookError, BookErrorKind};
use kb_core::config::{EbookSection, NewRule};
use kb_core::storage::lance::DocSummary;
use kb_ebook::Glob;
use std::collections::BTreeSet;

/// A document with this tag is in no book of what is new, whatever the
/// configuration and the caller say.
const NO_BOOK: &str = "no-book";

/// Why a document stays out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reason {
    Skip,
    Only,
    NoBook,
}

impl Reason {
    fn name(self) -> &'static str {
        match self {
            Self::Skip => "[ebook] new_skip",
            Self::Only => "[ebook] new_only",
            Self::NoBook => "the tag no-book",
        }
    }
}

/// The names of all the reasons in `left_out`, each once.
pub(super) fn reasons(left_out: &[(String, Reason)]) -> String {
    let reasons: BTreeSet<Reason> = left_out.iter().map(|(_, reason)| *reason).collect();
    let names: Vec<&str> = reasons.into_iter().map(Reason::name).collect();
    match names.split_last() {
        Some((last, before)) if !before.is_empty() => format!("{} and {last}", before.join(", ")),
        _ => names.concat(),
    }
}

/// With no rule at all only [`NO_BOOK`] counts.
#[derive(Default)]
pub(super) struct Filter {
    skip: Vec<Rule>,
    only: Vec<Rule>,
}

enum Rule {
    Path { exact: String, glob: Glob },
    Tag(String),
    Category(String),
}

impl Filter {
    /// Validation does not stop a daemon from starting, so a malformed entry
    /// can get here. The book is refused then: without the entry it would hold
    /// what somebody wanted out.
    pub(super) fn of(ebook: &EbookSection) -> Result<Self, BookError> {
        let rules = |key: &str, entries: &[String]| {
            let rule = |entry: &String| {
                Rule::parse(entry).map_err(|why| {
                    BookError::new(BookErrorKind::Conflict, format!("[ebook] {key}: {why}"))
                })
            };
            entries.iter().map(rule).collect::<Result<Vec<_>, _>>()
        };
        Ok(Self {
            skip: rules("new_skip", &ebook.new_skip)?,
            only: rules("new_only", &ebook.new_only)?,
        })
    }

    /// `path` is `<kb>/<path>`.
    pub(super) fn leaves_out(&self, path: &str, doc: &DocSummary) -> Option<Reason> {
        let hit = |rules: &[Rule]| rules.iter().any(|rule| rule.matches(path, doc));
        if doc.tags.iter().any(|tag| tag == NO_BOOK) {
            Some(Reason::NoBook)
        } else if hit(&self.skip) {
            Some(Reason::Skip)
        } else if !self.only.is_empty() && !hit(&self.only) {
            Some(Reason::Only)
        } else {
            None
        }
    }
}

impl Rule {
    fn parse(entry: &str) -> Result<Self, String> {
        Ok(match NewRule::parse(entry)? {
            NewRule::Path(path) => Self::Path {
                exact: path.to_string(),
                glob: Glob::new(path),
            },
            NewRule::Tag(tag) => Self::Tag(tag.to_string()),
            NewRule::Category(category) => Self::Category(category.to_string()),
        })
    }

    fn matches(&self, path: &str, doc: &DocSummary) -> bool {
        match self {
            // As in an `ebook.toml`: a name with a `[` in it can be written as
            // it is.
            Self::Path { exact, glob } => exact == path || glob.matches(path),
            Self::Tag(tag) => doc.tags.contains(tag),
            Self::Category(category) => doc.kb_category.as_ref() == Some(category),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(skip: &[&str], only: &[&str]) -> Filter {
        let entries = |all: &[&str]| all.iter().map(|entry| entry.to_string()).collect();
        Filter::of(&EbookSection {
            new_skip: entries(skip),
            new_only: entries(only),
            ..Default::default()
        })
        .unwrap()
    }

    fn doc(tags: &[&str], category: Option<&str>) -> DocSummary {
        DocSummary {
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            kb_category: category.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn a_document_goes_in_when_only_names_it_and_skip_does_not() {
        let plain = doc(&[], None);
        let draft = doc(&["bozza"], Some("notes"));
        let at = |filter: &Filter, path: &str, doc: &DocSummary| filter.leaves_out(path, doc);

        let all = filter(&[], &[]);
        assert_eq!(at(&all, "libri/a.md", &draft), None);

        let skip = filter(&["libri/**/lavorazione/**", "libri/nota[1].md"], &[]);
        for path in [
            "libri/lavorazione/a.md",
            "libri/faro/lavorazione/x/a.md",
            "libri/nota[1].md",
        ] {
            assert_eq!(at(&skip, path, &plain), Some(Reason::Skip), "{path}");
        }
        for path in ["libri/faro/a.md", "altra/faro/lavorazione/a.md"] {
            assert_eq!(at(&skip, path, &plain), None, "{path}");
        }

        for entry in ["tag:bozza", "category:notes"] {
            let skip = filter(&[entry], &[]);
            assert_eq!(at(&skip, "libri/a.md", &draft), Some(Reason::Skip));
            assert_eq!(at(&skip, "libri/a.md", &plain), None, "{entry}");
            let only = filter(&[], &[entry]);
            assert_eq!(at(&only, "libri/a.md", &draft), None, "{entry}");
            assert_eq!(at(&only, "libri/a.md", &plain), Some(Reason::Only));
        }

        let both = filter(&["tag:bozza"], &["libri/**", "category:notes"]);
        assert_eq!(at(&both, "libri/a.md", &plain), None);
        assert_eq!(at(&both, "libri/a.md", &draft), Some(Reason::Skip));
        assert_eq!(at(&both, "altra/a.md", &plain), Some(Reason::Only));
        let no_book = doc(&["no-book"], None);
        assert_eq!(at(&all, "libri/a.md", &no_book), Some(Reason::NoBook));
    }
}
