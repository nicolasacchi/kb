//! `POST /api/search/words`: asked after a search found nothing or almost
//! nothing. Which of its words is nowhere, and how the question would read with
//! the nearest word that is there. For the page Search and for `kb search`.
//!
//! It only answers. Neither this route nor who asks it searches the other words
//! by itself.
//!
//! What it knows comes from what the asked search looks in, and is never a list
//! of its own: the word index of the corpora, the text of a few rows, and the
//! posts of the boards. What is near is decided by [`kb_core::near_words`]; no
//! model has a part in it. The words travel in the body and are written nowhere.
//!
//! Bounded: eight words are looked up, two are corrected, a corpus is asked at
//! most nine times for six texts of 64 KiB per column, and after [`TIME`] the
//! answer goes out with what is known. A corpus that did not answer means that
//! no word is called missing.
//!
//! The reader Host and the guest Host do not have this route: to them it would
//! be a way to ask for words of texts they are not shown.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::Response;
use axum::response::IntoResponse;
use axum::Json;
use kb_core::config::CorpusKind;
use kb_core::find_words::{Asked, Folded};
use kb_core::near_words::{Lookup, Near, Question, Suggestion};
use kb_core::paths::KbPaths;
use kb_core::storage::lance::{RowFilter, WordAsk, WordIn};
use kb_core::types::KbName;
use serde::{Deserialize, Serialize};

use crate::middleware::error_to_problem_json;
use crate::routes::context::within_deadline;
use crate::routes::search::federation_excluded;
use crate::routes::search_place::{is_atom, Telling};
use crate::routes::slates::list_slugs;
use crate::routes::slates_search::read_board;
use crate::routes::terms::no_store;
use crate::routes::{ask_text, buffered_join, read_ask, refuse_ask, CorpusFut, MAX_ASK_CHARS};
use crate::state::{KbContext, KbHandles};

const SCHEMA: &str = "kb-search-words/1";
const FIELDS: &str = "text, kinds, kb";

/// How long it may take to learn which words are there, and the whole of it.
const LOOK_TIME: Duration = Duration::from_millis(1500);
const TIME: Duration = Duration::from_millis(2500);
/// How many rows are read for one look into the index.
const ROWS: u32 = 6;
/// A shorter word is in nearly every text, or is no word.
const MIN_CHARS: usize = 3;

// What is asked. No `Debug`: the text must not reach a log line by accident.
// (Plain comments: ts-rs would copy doc comments into the generated TS file.)
//
// `kinds`: what was searched; absent, the first four. `corpora`: the search over
// every corpus that names no kind. `kb`: the one corpus that was searched,
// instead of `kinds`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchWordsRequest {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub kinds: Option<Vec<SearchedKind>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub kb: Option<String>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchedKind {
    Documents,
    Conversations,
    Memories,
    Boards,
    Corpora,
}

// `missing`: the words that find nothing even alone, in lower case. Empty when
// something did not answer (`partial`): then nobody knows. `near`: the question
// with the nearest words that are there. It was not searched. `each_found`: the
// words are all there, each by itself.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct SearchWordsReply {
    pub schema: String,
    pub missing: Vec<String>,
    pub near: Option<NearQuestion>,
    pub each_found: bool,
    pub partial: bool,
    pub ms: u64,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct NearQuestion {
    pub text: String,
    pub changed: Vec<ChangedWord>,
}

// `asked` as it was typed, `there` as it is written in what was searched.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct ChangedWord {
    pub asked: String,
    pub there: String,
}

impl From<Suggestion> for NearQuestion {
    fn from(s: Suggestion) -> Self {
        let changed = s.changed.into_iter();
        Self {
            text: s.text,
            changed: changed
                .map(|(asked, there)| ChangedWord { asked, there })
                .collect(),
        }
    }
}

/// `POST /api/search/words`.
pub async fn words(State(state): State<Arc<KbHandles>>, body: Bytes) -> Response<Body> {
    let start = Instant::now();
    let (question, places) = match read(&body) {
        Ok(asked) => asked,
        Err(refused) => return refused,
    };
    let look_until = start + LOOK_TIME;
    let (places, boards) = match places {
        Searched::Corpus(name) => match state.kbs.get(&name) {
            Some(ctx) => (vec![Place::whole(ctx)], false),
            None => {
                return no_store(error_to_problem_json(&kb_core::Error::NotFound(
                    "no such corpus".into(),
                )))
            }
        },
        Searched::Kinds(kinds) => (
            places_of(&state, &kinds, look_until).await,
            kinds.contains(&SearchedKind::Boards),
        ),
    };
    let mut answer = look(&state, question, &places, boards, start).await;
    answer.ms = start.elapsed().as_millis() as u64;
    no_store(Json(answer).into_response())
}

enum Searched {
    Kinds(Vec<SearchedKind>),
    Corpus(KbName),
}

/// The question, checked, and where it was asked. Or the refusal.
#[allow(clippy::result_large_err)]
fn read(body: &[u8]) -> Result<(Question, Searched), Response<Body>> {
    use SearchedKind::*;
    let ask: SearchWordsRequest = read_ask(body, FIELDS)?;
    let text = ask_text(&ask.text, MAX_ASK_CHARS)?;
    let searched = match (ask.kinds, ask.kb) {
        (Some(_), Some(_)) => return Err(refuse_ask("give kinds or kb, not both")),
        (Some(kinds), None) if kinds.is_empty() => {
            return Err(refuse_ask("kinds is empty; leave it out"))
        }
        (Some(kinds), None) => Searched::Kinds(kinds),
        (None, Some(kb)) => {
            Searched::Corpus(KbName::new(&kb).map_err(|_| refuse_ask("kb is not a name"))?)
        }
        (None, None) => Searched::Kinds(vec![Documents, Conversations, Memories, Boards]),
    };
    let mut telling = Telling::new();
    let question = Question::new(&text, |word, around| {
        word.chars().count() >= MIN_CHARS
            && !is_atom(around)
            && telling.as_mut().is_some_and(|t| t.says_something(word))
    });
    Ok((question, searched))
}

/// Rows of one corpus that the asked search looks in.
struct Place<'a> {
    ctx: &'a KbContext,
    rows: RowFilter,
    /// Forgotten rows are not found.
    live: bool,
    /// Conversations: the word index has more of them than their text.
    talk: bool,
}

impl<'a> Place<'a> {
    /// All that a search in this one corpus finds.
    fn whole(ctx: &'a KbContext) -> Self {
        let talk = ctx.kind == CorpusKind::Sessions;
        Self {
            ctx,
            rows: if talk {
                RowFilter::All
            } else {
                RowFilter::Documents
            },
            live: false,
            talk,
        }
    }

    fn ask(&self, terms: &str, letters: u32) -> WordAsk {
        WordAsk {
            terms: terms.to_string(),
            letters,
            same_start: false,
            place: match self.talk {
                true => WordIn::Talk,
                false => WordIn::Text,
            },
            rows: self.rows,
            live: self.live,
            limit: ROWS,
        }
    }

    /// Mark the words that this place has. `false`: it did not answer for all.
    async fn mark(&self, words: &[(usize, String)], there: &[AtomicBool], until: Instant) -> bool {
        let storage = &self.ctx.storage;
        // Where a search forgives one letter by itself, a word that is one
        // letter off is found.
        let letters = u32::from(self.ctx.typo_tolerance);
        let look = async {
            storage.ensure_fts_index().await.ok()?;
            for ((_, word), there) in words.iter().zip(there) {
                // Another corpus has it: that is enough.
                if there.load(Ordering::Relaxed) {
                    continue;
                }
                let ask = WordAsk {
                    place: WordIn::Anywhere,
                    limit: 1,
                    ..self.ask(word, letters)
                };
                if !storage.rows_with_word(ask).await.ok()?.is_empty() {
                    there.store(true, Ordering::Relaxed);
                }
            }
            Some(())
        };
        matches!(within_deadline(Some(until), look).await, Ok(Some(())))
    }

    /// The texts that `lookups` find here, each once. What was forgotten is never
    /// offered, also where the search still finds it.
    async fn texts(&self, lookups: &[Lookup], until: Instant) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut texts = Vec::new();
        for lookup in lookups {
            let ask = WordAsk {
                same_start: lookup.same_start,
                live: true,
                ..self.ask(&lookup.terms, lookup.letters)
            };
            let rows = self.ctx.storage.rows_with_word(ask);
            match within_deadline(Some(until), rows).await {
                Ok(Ok(rows)) => {
                    let new = rows.into_iter().filter(|r| seen.insert(r.id.clone()));
                    texts.extend(new.map(|r| r.text));
                }
                // One word less that could be proposed. Nothing false is said.
                Ok(Err(_)) => {}
                Err(()) => break,
            }
        }
        texts
    }
}

/// The corpora that the page and the command ask for `kinds`.
async fn places_of<'a>(
    state: &'a KbHandles,
    kinds: &[SearchedKind],
    until: Instant,
) -> Vec<Place<'a>> {
    let mut places = Vec::new();
    if kinds.contains(&SearchedKind::Corpora) {
        // On a daemon of one corpus that search is the one in this corpus.
        if state.kbs.len() == 1 {
            return state.kbs.values().map(Place::whole).collect();
        }
        // It finds forgotten memories and the documents of every kind of corpus,
        // no conversation, and the files of the terminal only when they are let in.
        let files = {
            let cfg = state.config.read().await;
            federation_excluded(&cfg, None).map(str::to_owned)
        };
        let corpora = state.kbs.iter();
        let corpora = corpora
            .filter(|(name, _)| files.as_deref() != Some(name.as_str()))
            .collect();
        let rows = RowFilter::Documents;
        let corpora = state.corpora_holding(corpora, rows, Some(until)).await;
        places.extend(corpora.into_iter().map(|(_, ctx, rows)| Place {
            ctx,
            rows,
            live: false,
            talk: false,
        }));
    }
    for (kind, rows) in [
        (SearchedKind::Documents, RowFilter::Documents),
        (SearchedKind::Conversations, RowFilter::Transcripts),
        (SearchedKind::Memories, RowFilter::Documents),
    ] {
        if !kinds.contains(&kind) {
            continue;
        }
        let holds = |ctx: &KbContext| match kind {
            SearchedKind::Documents => {
                matches!(ctx.kind, CorpusKind::Documents | CorpusKind::Files)
            }
            SearchedKind::Memories => ctx.kind == CorpusKind::Memory,
            _ => true,
        };
        let corpora = state.kbs.iter().filter(|(_, ctx)| holds(ctx)).collect();
        let corpora = state.corpora_holding(corpora, rows, Some(until)).await;
        places.extend(corpora.into_iter().map(|(_, ctx, rows)| Place {
            ctx,
            rows,
            live: kind == SearchedKind::Memories,
            talk: kind == SearchedKind::Conversations,
        }));
    }
    places
}

async fn look(
    state: &KbHandles,
    question: Question,
    places: &[Place<'_>],
    boards: bool,
    start: Instant,
) -> SearchWordsReply {
    let mut answer = SearchWordsReply {
        schema: SCHEMA.to_string(),
        missing: Vec::new(),
        near: None,
        each_found: false,
        partial: false,
        ms: 0,
    };
    let wanted: Vec<(usize, String)> = question
        .wanted()
        .into_iter()
        .map(|(i, word)| (i, word.to_string()))
        .collect();
    if wanted.is_empty() {
        return answer;
    }
    let (look_until, until) = (start + LOOK_TIME, start + TIME);
    let there: Vec<AtomicBool> = wanted.iter().map(|_| AtomicBool::new(false)).collect();
    let mut marks: Vec<CorpusFut<'_, bool>> = Vec::new();
    for place in places {
        marks.push(Box::pin(place.mark(&wanted, &there, look_until)));
    }
    let on_boards = async {
        let mut on_boards = OnBoards::new(question.clone());
        if !boards {
            return Some(on_boards);
        }
        let paths = Arc::clone(&state.paths);
        let read = tokio::task::spawn_blocking(move || {
            on_boards.read(&paths, look_until);
            on_boards
        });
        read.await.ok()
    };
    let (marks, on_boards) = tokio::join!(buffered_join(marks, state.fanout_cap), on_boards);
    let mut whole = marks.into_iter().all(|answered| answered);
    let on_boards = on_boards.unwrap_or_else(|| OnBoards {
        whole: false,
        ..OnBoards::new(question.clone())
    });
    whole &= on_boards.whole;

    let missing: Vec<&(usize, String)> = wanted
        .iter()
        .zip(&there)
        .filter(|((i, _), there)| !there.load(Ordering::Relaxed) && !on_boards.has.contains(i))
        .map(|(word, _)| word)
        .collect();
    answer.partial = !whole && !missing.is_empty();
    if whole {
        answer.missing = missing.iter().map(|(_, word)| word.clone()).collect();
    }
    answer.each_found = missing.is_empty() && wanted.len() > 1 && !question.is_cut();

    let missing: Vec<usize> = missing.into_iter().map(|(i, _)| *i).collect();
    let near = on_boards.near;
    if !near.can_suggest(&missing) {
        return answer;
    }
    let mut lookups: Vec<Lookup> = missing.iter().flat_map(|i| question.lookups(*i)).collect();
    lookups.extend(question.joined_lookup());
    let mut futs: Vec<CorpusFut<'_, Vec<String>>> = Vec::new();
    for place in places {
        futs.push(Box::pin(place.texts(&lookups, until)));
    }
    let texts = buffered_join(futs, state.fanout_cap).await;
    let suggestion = tokio::task::spawn_blocking(move || {
        let mut near = near;
        for text in texts.iter().flatten() {
            if Instant::now() >= until {
                break;
            }
            near.read(text, false);
        }
        let mut telling = Telling::new()?;
        near.suggest(&missing, |word| telling.is_kept(word))
    });
    answer.near = suggestion.await.ok().flatten().map(Into::into);
    answer
}

/// What the boards say.
struct OnBoards {
    near: Near,
    /// The numbers of the words they have.
    has: HashSet<usize>,
    asked: Vec<(usize, Asked)>,
    /// All of them were read.
    whole: bool,
}

impl OnBoards {
    fn new(question: Question) -> Self {
        let asked = question.wanted().into_iter();
        Self {
            asked: asked
                .filter_map(|(i, word)| Some((i, Asked::new(word)?)))
                .collect(),
            near: Near::new(question),
            has: HashSet::new(),
            whole: true,
        }
    }

    /// Read every board, the archives too, as the search on boards does. Blocking.
    fn read(&mut self, paths: &KbPaths, until: Instant) {
        let Self {
            near, has, asked, ..
        } = self;
        for slug in list_slugs(paths) {
            if Instant::now() >= until {
                self.whole = false;
                return;
            }
            match read_board(paths, &slug) {
                Ok(Some((board, silent))) => {
                    self.whole &= silent.is_empty();
                    board.each_text(|text| {
                        let folded = Folded::new(text);
                        let new = asked.iter().filter(|(_, word)| word.all_in(&folded));
                        has.extend(new.map(|(i, _)| *i));
                        near.read(text, true);
                    });
                }
                Ok(None) => {}
                Err(_) => self.whole = false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(body: &str) -> Option<u16> {
        read(body.as_bytes()).err().map(|r| r.status().as_u16())
    }

    #[test]
    fn a_question_is_checked_and_an_unknown_choice_is_not_dropped() {
        for taken in [
            r#"{"text": "paint"}"#,
            r#"{"text": "paint", "kinds": ["boards", "documents"]}"#,
            r#"{"text": "paint", "kinds": ["corpora"]}"#,
            r#"{"text": "paint", "kb": "notes"}"#,
        ] {
            assert_eq!(status(taken), None, "{taken}");
        }
        for refused in [
            "",
            r#"{"text": " "}"#,
            r#"{"text": "x", "kinds": []}"#,
            r#"{"text": "x", "kinds": ["files"]}"#,
            r#"{"text": "x", "kinds": ["boards"], "kb": "notes"}"#,
            r#"{"text": "x", "kb": "../notes"}"#,
            r#"{"text": "x", "project": "notes"}"#,
        ] {
            assert_eq!(status(refused), Some(400), "{refused}");
        }
    }

    /// A word that nearly every text has, or that the index does not keep, is
    /// never the one that finds nothing.
    #[test]
    fn only_words_that_say_something_are_looked_for() {
        let words = |text: &str| -> Vec<String> {
            let body = serde_json::json!({ "text": text }).to_string();
            let (question, _) = read(body.as_bytes()).ok().unwrap();
            let words = question.wanted().into_iter();
            words.map(|(_, word)| word.to_string()).collect()
        };
        assert_eq!(words("The paint of the shed"), ["paint", "shed"]);
        assert_eq!(words("la vernice per il capanno"), ["vernice", "capanno"]);
        assert_eq!(words("tag:rust paint"), ["paint"]);
        assert!(words("is it on?").is_empty());
    }
}
